//! Foreground input-method status watcher: detects keyboard layout and cross-process IME
//! conversion mode with low latency and formats Windows taskbar-style labels (e.g. `中拼`, `英拼`,
//! `ENG`).
#![cfg(windows)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Globalization::{GetLocaleInfoW, LOCALE_SNAME};
use windows::Win32::UI::Input::Ime::{
    IME_CMODE_FULLSHAPE, IME_CMODE_KATAKANA, IME_CMODE_NATIVE, IME_CMODE_NOCONVERSION, IME_CONVERSION_MODE, ImmGetDefaultIMEWnd, ImmIsIME,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GUITHREADINFO, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, SMTO_ABORTIFHUNG, SMTO_BLOCK,
    SendMessageTimeoutW, WM_IME_CONTROL,
};
use windows::core::BOOL;

use crate::window_results::{self, WindowTarget};

/// How often the foreground input method is checked between foreground-change notifications.
pub const INPUT_INTERVAL_MS: u64 = 80;

static TARGET: Mutex<Option<(WindowTarget, u32)>> = Mutex::new(None);
static ENABLED: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
static WAKE: (Mutex<u64>, Condvar) = (Mutex::new(0), Condvar::new());

/// Remembers where input-method updates are posted. Call once at start-up.
pub fn init(hwnd: HWND, msg: u32) {
    *TARGET.lock().unwrap() = window_results::target(hwnd).map(|target| (target, msg));
}

/// Wakes the input-method watcher so a foreground change is read immediately.
pub fn wake() {
    let (lock, cv) = &WAKE;
    let mut seq = lock.lock().unwrap();
    *seq = seq.wrapping_add(1);
    cv.notify_all();
}

/// Turns foreground input-method monitoring on or off.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::SeqCst);
    if on
        && let Some((target, msg)) = *TARGET.lock().unwrap()
        && !RUNNING.swap(true, Ordering::SeqCst)
    {
        std::thread::spawn(move || input_loop(target, msg));
    }
    wake();
}

/// Keys and taskbar slot used by the foreground input-method widget.
pub const KEY: &str = "sys:input-method";
pub const SLOT: &str = "ime";

/// Builds the taskbar status entry for an input-method reading.
pub fn status(reading: &InputMethodReading) -> crate::device::DeviceStatus {
    crate::device::DeviceStatus {
        key: KEY.into(),
        name: crate::i18n::tr("Input method"),
        kind: crate::device::DeviceKind::InputMethod,
        percent: -1,
        level_text: reading.label.clone(),
        connected: true,
        ..Default::default()
    }
}

fn enabled() -> bool {
    ENABLED.load(Ordering::SeqCst)
}

fn input_loop(target: WindowTarget, msg: u32) {
    let mut last_sent: Option<InputMethodReading> = None;
    let (lock, cv) = &WAKE;
    loop {
        if !enabled() {
            RUNNING.store(false, Ordering::SeqCst);
            if enabled() && !RUNNING.swap(true, Ordering::SeqCst) {
                continue;
            }
            return;
        }
        let wake_before = *lock.lock().unwrap();
        if let Some(reading) = read_input_method(last_sent.is_some())
            && last_sent.as_ref() != Some(&reading)
        {
            last_sent = Some(reading.clone());
            target.post(msg, reading);
        }
        let guard = lock.lock().unwrap();
        if *guard != wake_before {
            continue;
        }
        let _ = cv.wait_timeout(guard, Duration::from_millis(INPUT_INTERVAL_MS));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputMethodReading {
    pub label: String,
    pub detail: String,
}


const LANG_CHINESE: u16 = 0x04;
const LANG_JAPANESE: u16 = 0x11;
const LANG_KOREAN: u16 = 0x12;

// Numeric Win32 constants used for locale lookup and cross-process WM_IME_CONTROL queries.
const LOCALE_SISO639LANGNAME2: u32 = 0x0067;
const LOCALE_SLOCALIZEDDISPLAYNAME: u32 = 0x0002;
const IMC_GETCONVERSIONMODE: usize = 0x0001;
const IMC_GETOPENSTATUS: usize = 0x0005;
const IME_QUERY_TIMEOUT_MS: u32 = 50;

const TSF_KEYBOARD_CATEGORY: &str = "{34745C63-B2F0-4784-8B67-5E12C8701A31}";
const CLSID_MS_PINYIN: &str = "{81D4E9C9-1D3B-41BC-9E6C-4B40BF79E35E}";
const CLSID_MS_WUBI: &str = "{6A498709-E00B-4C45-A018-8F9E4081AE40}";
const CLSID_MS_BOPOMOFO: &str = "{B115690A-EA02-48D5-A231-E3578D2FDF80}";
const CLSID_MS_CHT_TABLE: &str = "{531FDEBF-9B4C-4A43-A2AA-960E8FCDC732}";
const PROFILE_MS_CHANGJIE: &str = "{4BDF9F03-C7D3-11D4-B2AB-0080C882687E}";
const PROFILE_MS_QUICK: &str = "{6024B45F-5C54-11D4-B921-0080C882687E}";
const GUID_NULL: &str = "{00000000-0000-0000-0000-000000000000}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChineseIme {
    Pinyin,
    Wubi,
    Bopomofo,
    ChangJie,
    Quick,
    PlainKeyboard,
    Other,
}

impl ChineseIme {
    fn badge(self) -> &'static str {
        match self {
            Self::Pinyin => "拼",
            Self::Wubi => "五",
            Self::Bopomofo => "注",
            Self::ChangJie => "倉",
            Self::Quick => "速",
            Self::PlainKeyboard | Self::Other => "",
        }
    }

    fn display_name(self) -> Option<&'static str> {
        match self {
            Self::Pinyin => Some("Microsoft Pinyin"),
            Self::Wubi => Some("Microsoft Wubi"),
            Self::Bopomofo => Some("Microsoft Bopomofo"),
            Self::ChangJie => Some("Microsoft ChangJie"),
            Self::Quick => Some("Microsoft Quick"),
            Self::PlainKeyboard | Self::Other => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImeMode {
    Known { open: bool, conversion: IME_CONVERSION_MODE },
    Unknown,
}

fn is_ime_native(open: bool, conv: IME_CONVERSION_MODE) -> bool {
    open && conv.contains(IME_CMODE_NATIVE) && !conv.contains(IME_CMODE_NOCONVERSION)
}

fn chinese_ime_from_tip(clsid: Option<&str>, profile: Option<&str>, lang_id: u16, device_id: u16, legacy_ime: bool) -> ChineseIme {
    if device_id != lang_id && !legacy_ime {
        return ChineseIme::PlainKeyboard;
    }
    if let Some(id) = clsid.map(str::trim).filter(|s| !s.is_empty()) {
        if id.eq_ignore_ascii_case(CLSID_MS_PINYIN) {
            return ChineseIme::Pinyin;
        }
        if id.eq_ignore_ascii_case(CLSID_MS_WUBI) {
            return ChineseIme::Wubi;
        }
        if id.eq_ignore_ascii_case(CLSID_MS_BOPOMOFO) {
            return ChineseIme::Bopomofo;
        }
        if id.eq_ignore_ascii_case(CLSID_MS_CHT_TABLE) {
            if let Some(p) = profile.map(str::trim) {
                if p.eq_ignore_ascii_case(PROFILE_MS_CHANGJIE) {
                    return ChineseIme::ChangJie;
                }
                if p.eq_ignore_ascii_case(PROFILE_MS_QUICK) {
                    return ChineseIme::Quick;
                }
            }
            return ChineseIme::Other;
        }
        if id.eq_ignore_ascii_case(GUID_NULL) {
            return ChineseIme::PlainKeyboard;
        }
        return ChineseIme::Other;
    }
    if matches!(lang_id, 0x0804 | 0x1004) && device_id == lang_id {
        ChineseIme::Pinyin
    } else {
        ChineseIme::Other
    }
}

fn format_input_method_label(
    primary_lang: u16,
    iso3: &str,
    locale_name: &str,
    chinese_ime: Option<ChineseIme>,
    ime_active: bool,
    mode: ImeMode,
) -> String {
    match primary_lang {
        LANG_CHINESE if ime_active => {
            let ime = chinese_ime.unwrap_or(ChineseIme::Other);
            if ime == ChineseIme::PlainKeyboard {
                return "中文".into();
            }
            let badge = ime.badge();
            match mode {
                ImeMode::Known { open, conversion } => {
                    let prefix = if is_ime_native(open, conversion) { "中" } else { "英" };
                    format!("{prefix}{badge}")
                }
                ImeMode::Unknown => {
                    if badge.is_empty() {
                        "中".into()
                    } else {
                        badge.into()
                    }
                }
            }
        }
        LANG_CHINESE => "中文".into(),
        LANG_JAPANESE if ime_active => match mode {
            ImeMode::Known { open, conversion } => {
                if !is_ime_native(open, conversion) {
                    "AJ".into()
                } else if conversion.contains(IME_CMODE_KATAKANA) {
                    if conversion.contains(IME_CMODE_FULLSHAPE) { "アJ".into() } else { "ｱJ".into() }
                } else {
                    "あJ".into()
                }
            }
            ImeMode::Unknown => "JPN".into(),
        },
        LANG_KOREAN if ime_active => match mode {
            ImeMode::Known { open, conversion } => {
                if is_ime_native(open, conversion) {
                    "가한".into()
                } else {
                    "A한".into()
                }
            }
            ImeMode::Unknown => "KOR".into(),
        },
        _ => {
            if !iso3.is_empty() {
                iso3.to_uppercase()
            } else {
                locale_name.split('-').next().unwrap_or(locale_name).to_uppercase()
            }
        }
    }
}

fn is_transient_shell_class(class: &str) -> bool {
    matches!(
        class,
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland"
    )
}

fn window_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len > 0 { String::from_utf16_lossy(&buf[..len as usize]) } else { String::new() }
}

fn find_uwp_child(frame: HWND, frame_pid: u32) -> Option<(HWND, u32)> {
    struct Search {
        frame_pid: u32,
        core: Option<(HWND, u32)>,
        fallback: Option<(HWND, u32)>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let state = &mut *(lparam.0 as *mut Search);
            let mut pid = 0u32;
            let tid = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if tid != 0 && pid != state.frame_pid {
                if window_class_name(hwnd) == "Windows.UI.Core.CoreWindow" {
                    state.core = Some((hwnd, tid));
                    return false.into();
                }
                if state.fallback.is_none() {
                    state.fallback = Some((hwnd, tid));
                }
            }
            true.into()
        }
    }
    let mut search = Search { frame_pid, core: None, fallback: None };
    unsafe {
        let _ = EnumChildWindows(Some(frame), Some(visit), LPARAM(&raw mut search as isize));
    }
    search.core.or(search.fallback)
}

fn locale_string(locale: u32, lc_type: u32) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetLocaleInfoW(locale, lc_type, Some(&mut buf)) };
    if len > 1 { String::from_utf16_lossy(&buf[..len as usize - 1]) } else { String::new() }
}

fn active_chinese_ime(lang_id: u16, device_id: u16, legacy_ime: bool) -> ChineseIme {
    let subkey = format!(r"Software\Microsoft\CTF\Assemblies\0x{lang_id:08X}\{TSF_KEYBOARD_CATEGORY}");
    let clsid = crate::util::reg_get_string(&subkey, "Default");
    let profile = crate::util::reg_get_string(&subkey, "Profile");
    chinese_ime_from_tip(clsid.as_deref(), profile.as_deref(), lang_id, device_id, legacy_ime)
}

fn send_ime_control(ime_wnd: HWND, cmd: usize) -> Option<usize> {
    let mut result = 0usize;
    let ok = unsafe {
        SendMessageTimeoutW(
            ime_wnd,
            WM_IME_CONTROL,
            WPARAM(cmd),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            IME_QUERY_TIMEOUT_MS,
            Some(&mut result),
        )
    };
    (ok.0 != 0).then_some(result)
}

fn query_ime_mode(candidates: &[HWND]) -> ImeMode {
    let mut seen = [0usize; 3];
    let mut seen_len = 0usize;
    for &wnd in candidates {
        if wnd.0.is_null() {
            continue;
        }
        let raw = wnd.0 as usize;
        if seen[..seen_len].contains(&raw) {
            continue;
        }
        if seen_len < seen.len() {
            seen[seen_len] = raw;
            seen_len += 1;
        }
        let ime_wnd = unsafe { ImmGetDefaultIMEWnd(wnd) };
        if ime_wnd.0.is_null() {
            continue;
        }
        let open = send_ime_control(ime_wnd, IMC_GETOPENSTATUS);
        let conv = send_ime_control(ime_wnd, IMC_GETCONVERSIONMODE);
        match (open, conv) {
            (Some(o), Some(c)) => return ImeMode::Known { open: o != 0, conversion: IME_CONVERSION_MODE(c as u32) },
            (None, Some(c)) => return ImeMode::Known { open: true, conversion: IME_CONVERSION_MODE(c as u32) },
            (Some(o), None) => {
                let conversion = if o != 0 { IME_CMODE_NATIVE } else { IME_CONVERSION_MODE(0) };
                return ImeMode::Known { open: o != 0, conversion };
            }
            (None, None) => {}
        }
    }
    ImeMode::Unknown
}

fn read_input_method(has_previous: bool) -> Option<InputMethodReading> {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return None;
        }
        let mut fg_pid = 0u32;
        let fg_tid = GetWindowThreadProcessId(fg, Some(&mut fg_pid));
        if fg_tid == 0 {
            return None;
        }
        let fg_class = window_class_name(fg);
        if has_previous && (fg_pid == std::process::id() || is_transient_shell_class(&fg_class)) {
            return None;
        }
        let (target_wnd, target_tid) = if fg_class == "ApplicationFrameWindow" {
            find_uwp_child(fg, fg_pid).unwrap_or((fg, fg_tid))
        } else {
            (fg, fg_tid)
        };
        let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let focus_wnd = if GetGUIThreadInfo(target_tid, &mut info).is_ok() {
            if !info.hwndFocus.0.is_null() {
                info.hwndFocus
            } else if !info.hwndActive.0.is_null() {
                info.hwndActive
            } else {
                target_wnd
            }
        } else {
            target_wnd
        };
        let focus_tid = match GetWindowThreadProcessId(focus_wnd, None) {
            0 => target_tid,
            tid => tid,
        };
        let mut hkl = GetKeyboardLayout(focus_tid);
        if hkl.0.is_null() && focus_tid != target_tid {
            hkl = GetKeyboardLayout(target_tid);
        }
        if hkl.0.is_null() {
            return None;
        }
        let lang_id = (hkl.0 as usize & 0xFFFF) as u16;
        let device_id = ((hkl.0 as usize >> 16) & 0xFFFF) as u16;
        let primary_lang = lang_id & 0x03FF;
        let legacy_ime = ImmIsIME(hkl).as_bool();

        let locale_id = u32::from(lang_id);
        let iso3 = locale_string(locale_id, LOCALE_SISO639LANGNAME2).to_uppercase();
        let locale_name = locale_string(locale_id, LOCALE_SNAME).to_uppercase();
        if iso3.is_empty() && locale_name.is_empty() {
            return None;
        }
        let display_name = locale_string(locale_id, LOCALE_SLOCALIZEDDISPLAYNAME);

        let chinese_ime = (primary_lang == LANG_CHINESE).then(|| active_chinese_ime(lang_id, device_id, legacy_ime));
        let ime_active = match primary_lang {
            LANG_CHINESE => chinese_ime != Some(ChineseIme::PlainKeyboard),
            LANG_JAPANESE | LANG_KOREAN => legacy_ime || device_id == lang_id,
            _ => legacy_ime,
        };
        let mode = if ime_active { query_ime_mode(&[focus_wnd, target_wnd, fg]) } else { ImeMode::Unknown };
        let label = format_input_method_label(primary_lang, &iso3, &locale_name, chinese_ime, ime_active, mode);
        let detail = match (display_name.is_empty(), chinese_ime.and_then(ChineseIme::display_name)) {
            (false, Some(ime_name)) => format!("{display_name} · {ime_name}"),
            (false, None) => display_name,
            (true, Some(ime_name)) => ime_name.into(),
            (true, None) => locale_name,
        };
        Some(InputMethodReading { label, detail })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ime_native_requires_open_native_without_noconversion() {
        let symbol = IME_CONVERSION_MODE(0x0400);
        let native_symbol = IME_CMODE_NATIVE | symbol;
        assert!(is_ime_native(true, IME_CMODE_NATIVE));
        assert!(is_ime_native(true, native_symbol));
        assert!(!is_ime_native(false, native_symbol));
        assert!(!is_ime_native(true, symbol));
        assert!(!is_ime_native(true, IME_CONVERSION_MODE(0)));
        assert!(!is_ime_native(true, IME_CMODE_NATIVE | IME_CMODE_NOCONVERSION));
    }

    #[test]
    fn chinese_ime_tip_identifies_windows_imes() {
        assert_eq!(chinese_ime_from_tip(Some("{81d4e9c9-1d3b-41bc-9e6c-4b40bf79e35e}"), None, 0x0804, 0x0804, false), ChineseIme::Pinyin);
        assert_eq!(chinese_ime_from_tip(Some(CLSID_MS_WUBI), None, 0x0804, 0x0804, false), ChineseIme::Wubi);
        assert_eq!(chinese_ime_from_tip(Some(CLSID_MS_BOPOMOFO), None, 0x0404, 0x0404, false), ChineseIme::Bopomofo);
        assert_eq!(chinese_ime_from_tip(Some(CLSID_MS_CHT_TABLE), Some(PROFILE_MS_CHANGJIE), 0x0404, 0x0404, false), ChineseIme::ChangJie);
        assert_eq!(chinese_ime_from_tip(Some(CLSID_MS_CHT_TABLE), Some(PROFILE_MS_QUICK), 0x0404, 0x0404, false), ChineseIme::Quick);
        assert_eq!(chinese_ime_from_tip(Some(GUID_NULL), None, 0x0804, 0x0804, false), ChineseIme::PlainKeyboard);
        assert_eq!(chinese_ime_from_tip(Some("{12345678-1234-1234-1234-1234567890AB}"), None, 0x0804, 0x0804, false), ChineseIme::Other);
        assert_eq!(chinese_ime_from_tip(Some(CLSID_MS_PINYIN), None, 0x0804, 0x0409, false), ChineseIme::PlainKeyboard);
        assert_eq!(chinese_ime_from_tip(None, None, 0x0804, 0x0804, false), ChineseIme::Pinyin);
    }

    #[test]
    fn input_method_labels_match_windows_indicator() {
        let native = ImeMode::Known { open: true, conversion: IME_CMODE_NATIVE | IME_CONVERSION_MODE(0x0400) };
        let alpha = ImeMode::Known { open: true, conversion: IME_CONVERSION_MODE(0) };
        let closed = ImeMode::Known { open: false, conversion: IME_CMODE_NATIVE | IME_CONVERSION_MODE(0x0400) };
        let kata_full = ImeMode::Known { open: true, conversion: IME_CMODE_NATIVE | IME_CMODE_KATAKANA | IME_CMODE_FULLSHAPE };
        let kata_half = ImeMode::Known { open: true, conversion: IME_CMODE_NATIVE | IME_CMODE_KATAKANA };

        assert_eq!(format_input_method_label(LANG_CHINESE, "ZHO", "ZH-CN", Some(ChineseIme::Pinyin), true, native), "中拼");
        assert_eq!(format_input_method_label(LANG_CHINESE, "ZHO", "ZH-CN", Some(ChineseIme::Pinyin), true, alpha), "英拼");
        assert_eq!(format_input_method_label(LANG_CHINESE, "ZHO", "ZH-CN", Some(ChineseIme::Pinyin), true, closed), "英拼");
        assert_eq!(format_input_method_label(LANG_CHINESE, "ZHO", "ZH-CN", Some(ChineseIme::Pinyin), true, ImeMode::Unknown), "拼");
        assert_eq!(format_input_method_label(LANG_CHINESE, "ZHO", "ZH-CN", Some(ChineseIme::Wubi), true, native), "中五");
        assert_eq!(format_input_method_label(LANG_CHINESE, "ZHO", "ZH-CN", Some(ChineseIme::Wubi), true, alpha), "英五");
        assert_eq!(format_input_method_label(LANG_CHINESE, "ZHO", "ZH-CN", Some(ChineseIme::Wubi), true, ImeMode::Unknown), "五");
        assert_eq!(format_input_method_label(LANG_CHINESE, "ZHO", "ZH-CN", Some(ChineseIme::Other), true, native), "中");
        assert_eq!(format_input_method_label(LANG_CHINESE, "ZHO", "ZH-CN", Some(ChineseIme::Other), true, alpha), "英");
        assert_eq!(format_input_method_label(LANG_CHINESE, "ZHO", "ZH-CN", Some(ChineseIme::PlainKeyboard), false, ImeMode::Unknown), "中文");
        assert_eq!(format_input_method_label(LANG_CHINESE, "ZHO", "ZH-TW", Some(ChineseIme::Bopomofo), true, native), "中注");
        assert_eq!(format_input_method_label(LANG_CHINESE, "ZHO", "ZH-TW", Some(ChineseIme::ChangJie), true, alpha), "英倉");
        assert_eq!(format_input_method_label(LANG_CHINESE, "ZHO", "ZH-HK", Some(ChineseIme::Quick), true, native), "中速");

        assert_eq!(format_input_method_label(LANG_JAPANESE, "JPN", "JA-JP", None, true, native), "あJ");
        assert_eq!(format_input_method_label(LANG_JAPANESE, "JPN", "JA-JP", None, true, kata_full), "アJ");
        assert_eq!(format_input_method_label(LANG_JAPANESE, "JPN", "JA-JP", None, true, kata_half), "ｱJ");
        assert_eq!(format_input_method_label(LANG_JAPANESE, "JPN", "JA-JP", None, true, alpha), "AJ");
        assert_eq!(format_input_method_label(LANG_JAPANESE, "JPN", "JA-JP", None, true, ImeMode::Unknown), "JPN");

        assert_eq!(format_input_method_label(LANG_KOREAN, "KOR", "KO-KR", None, true, native), "가한");
        assert_eq!(format_input_method_label(LANG_KOREAN, "KOR", "KO-KR", None, true, alpha), "A한");
        assert_eq!(format_input_method_label(LANG_KOREAN, "KOR", "KO-KR", None, true, ImeMode::Unknown), "KOR");

        assert_eq!(format_input_method_label(0x09, "eng", "EN-US", None, false, ImeMode::Unknown), "ENG");
        assert_eq!(format_input_method_label(0x0C, "fra", "FR-FR", None, false, ImeMode::Unknown), "FRA");
        assert_eq!(format_input_method_label(0x07, "", "DE-DE", None, false, ImeMode::Unknown), "DE");

    }
}
