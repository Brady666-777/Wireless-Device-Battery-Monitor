//! The system sensors of the CPU / GPU / RAM widget: load, memory in use, temperatures, network
//! speed and foreground input-method status.
//!
//! Everything is read without a kernel driver and without new dependencies:
//!  * CPU load: `GetSystemTimes` between two reads (kernel time includes idle);
//!  * RAM: `GlobalMemoryStatusEx` (percentage, total and available bytes);
//!  * GPU load: the engines' running times from the graphics kernel (D3DKMTQueryStatistics), the
//!    figures Task Manager shows, for any maker's card.
//!  * GPU temperature: the graphics kernel's figure for the card, the one Task Manager shows, for
//!    NVIDIA and AMD cards. No vendor library is loaded, nvml.dll included: it is no longer
//!    a dependency (because it took some 20 MB of memory with every reading);
//!  * CPU temperature: from a monitoring tool that is running (cputemp.rs);
//!  * network speed: the byte counters of the network cards (`GetIfTable2`) between two reads.
//!
//! A background thread reads the sensors every INTERVAL_MS and posts them to the taskbar window,
//! which draws them in a widget of their own: they are never battery devices.
#![cfg(windows)]

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTER_PERFDATA, D3DKMT_ADAPTERADDRESS, D3DKMT_ADAPTERINFO, D3DKMT_CLOSEADAPTER, D3DKMT_ENUMADAPTERS2, D3DKMT_QUERYADAPTERINFO, D3DKMT_QUERYSTATISTICS,
    D3DKMT_QUERYSTATISTICS_ADAPTER, D3DKMT_QUERYSTATISTICS_NODE, D3DKMT_QUERYSTATISTICS_QUERY_NODE, D3DKMT_QUERYSTATISTICS_QUERY_SEGMENT, D3DKMT_QUERYSTATISTICS_SEGMENT, D3DKMTCloseAdapter, D3DKMTEnumAdapters2,
    D3DKMTQueryAdapterInfo, D3DKMTQueryStatistics, KMTQAITYPE_ADAPTERADDRESS, KMTQAITYPE_ADAPTERPERFDATA, KMTQUERYADAPTERINFOTYPE,
};
use windows::Win32::Devices::DeviceAndDriverInstallation::{CM_Get_DevNode_PropertyW, CR_SUCCESS, GUID_DEVCLASS_DISPLAY};
use windows::Win32::Devices::Properties::{DEVPKEY_Device_Address, DEVPKEY_Device_BusNumber, DEVPKEY_Device_PowerData, DEVPROP_TYPE_BINARY, DEVPROPTYPE};
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, WPARAM};
use windows::Win32::Globalization::{GetLocaleInfoW, LOCALE_SNAME};
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::System::Power::{CM_POWER_DATA, PowerDeviceD0};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::UI::Input::Ime::{
    IME_CMODE_FULLSHAPE, IME_CMODE_KATAKANA, IME_CMODE_NATIVE, IME_CMODE_NOCONVERSION, IME_CONVERSION_MODE, ImmGetDefaultIMEWnd, ImmIsIME,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GUITHREADINFO, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, SMTO_ABORTIFHUNG, SMTO_BLOCK,
    SendMessageTimeoutW, WM_IME_CONTROL,
};
use windows::core::BOOL;

use crate::device::{DeviceKind, DeviceStatus};
use crate::drivers::sdi::DevSet;
use crate::i18n::{n_, tr};
use crate::window_results::{self, WindowTarget};

/// Keys of the sensors start with this: their settings are kept like a device's.
// No NUL in it: the keys are saved as registry value names.
pub const SYS_PREFIX: &str = "sys:";
/// How often the sensors are read.
pub const INTERVAL_MS: u64 = 2000;
/// How often the foreground input method is checked between foreground-change notifications.
pub const INPUT_INTERVAL_MS: u64 = 80;
/// Readings kept for the hover card: the last five minutes.
const LOG_WINDOW: Duration = Duration::from_secs(5 * 60);
pub const LOG_LEN: usize = (LOG_WINDOW.as_millis() as u64 / INTERVAL_MS) as usize;
/// From this temperature (°C) on, the reading is drawn in the warning colour.
pub const HOT_C: i32 = 80;
pub const CPU_TEMPERATURE_LABEL: &str = n_("CPU temperature");
pub const GPU_TEMPERATURE_LABEL: &str = n_("GPU temperature");

/// The window the readings go to and the messages they arrive as (set once at start-up).
static TARGET: Mutex<Option<(WindowTarget, u32, u32)>> = Mutex::new(None);
static ENABLED: Mutex<Sources> = Mutex::new(Sources { loads: false, cpu_temp: false, gpu_temp: false, net: false, input: false });
static RUNNING: AtomicBool = AtomicBool::new(false);
static INPUT_RUNNING: AtomicBool = AtomicBool::new(false);
static INPUT_WAKE: (Mutex<u64>, Condvar) = (Mutex::new(0), Condvar::new());

/// Remembers where the readings go. Call once at start-up.
pub fn init(hwnd: HWND, sys_msg: u32, input_msg: u32) {
    *TARGET.lock().unwrap() = window_results::target(hwnd).map(|target| (target, sys_msg, input_msg));
}

/// Wakes the input-method watcher so a foreground change is read immediately.
pub fn wake_input() {
    let (lock, cv) = &INPUT_WAKE;
    let mut seq = lock.lock().unwrap();
    *seq = seq.wrapping_add(1);
    cv.notify_all();
}

/// One reading of a sensor.
pub struct Sensor {
    /// Name, kind and current reading.
    pub status: DeviceStatus,
    /// RAM: bytes in use and in the machine.
    pub memory: Option<(u64, u64)>,
    /// Network: the latest interval of receive and transmit counters.
    pub net: Option<NetworkSample>,
    /// Input method: localized layout and IME name shown on the hover card.
    pub input_detail: Option<String>,
}

impl Sensor {
    pub fn default_name(&self) -> String {
        match (self.status.kind, self.status.temp) {
            (DeviceKind::Cpu, Some(_)) => tr(CPU_TEMPERATURE_LABEL),
            (DeviceKind::Gpu, Some(_)) => tr(GPU_TEMPERATURE_LABEL),
            (kind, _) => tr(kind.label_en()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sources {
    pub loads: bool,
    pub cpu_temp: bool,
    pub gpu_temp: bool,
    pub net: bool,
    pub input: bool,
}

impl Sources {
    pub fn system_any(self) -> bool {
        self.loads || self.cpu_temp || self.gpu_temp || self.net
    }

    pub fn any(self) -> bool {
        self.system_any() || self.input
    }
}

fn enabled() -> Sources {
    *ENABLED.lock().unwrap()
}

/// Selects the sources to read and starts the sensor and input-method threads when needed.
pub fn set_enabled(sources: Sources) {
    *ENABLED.lock().unwrap() = sources;
    if let Some((target, sys_msg, input_msg)) = *TARGET.lock().unwrap() {
        if sources.system_any() && !RUNNING.swap(true, Ordering::SeqCst) {
            std::thread::spawn(move || read_loop(target, sys_msg));
        }
        if sources.input && !INPUT_RUNNING.swap(true, Ordering::SeqCst) {
            std::thread::spawn(move || input_loop(target, input_msg));
        }
    }
    wake_input();
}

fn read_loop(target: WindowTarget, msg: u32) {
    // (busy, total) 100 ns ticks of the last read, for the load between two reads.
    let mut cpu_prev: Option<(u64, u64)> = None;
    let mut gpu = Gpu::default();
    let mut gpu_temp = GpuTemperature::default();
    // Bytes received and sent by the last read, and when.
    let mut net_prev = None;
    // The loads are counted between two reads. Prime them so the first result includes the loads.
    if enabled().loads {
        cpu_load(&mut cpu_prev);
        gpu.sample(false);
    }
    if enabled().net {
        network_speed(&mut net_prev);
    }
    loop {
        std::thread::sleep(Duration::from_millis(INTERVAL_MS));
        let sources = enabled();
        if !sources.system_any() {
            RUNNING.store(false, Ordering::SeqCst);
            crate::cpuhelper::want(false, false);
            // Turned on again while we were leaving: whoever claims RUNNING keeps going.
            if enabled().system_any() && !RUNNING.swap(true, Ordering::SeqCst) {
                continue;
            }
            return;
        }
        let mut items = Vec::with_capacity(5);
        if sources.gpu_temp {
            gpu_temp.refresh_cards();
        } else {
            gpu_temp = GpuTemperature::default();
        }
        let track_gpu = sources.gpu_temp && gpu_temp.awake();
        let (gpu_load, active) = if sources.loads || track_gpu {
            gpu.sample(track_gpu)
        } else {
            gpu = Gpu::default();
            (None, Vec::new())
        };

        if sources.loads {
            if let Some(percent) = cpu_load(&mut cpu_prev) {
                items.push(Sensor { status: sensor("cpu", DeviceKind::Cpu, percent), memory: None, net: None, input_detail: None });
            }
            if let Some((percent, used, total)) = memory_load() {
                items.push(Sensor { status: sensor("ram", DeviceKind::Memory, percent), memory: Some((used, total)), net: None, input_detail: None });
            }
            if let Some(percent) = gpu_load {
                items.push(Sensor { status: sensor("gpu", DeviceKind::Gpu, percent), memory: gpu_memory(), net: None, input_detail: None });
            }
        } else {
            cpu_prev = None;
        }

        let celsius = sources.cpu_temp.then(crate::cputemp::read).flatten();
        crate::cpuhelper::want(sources.cpu_temp, celsius.is_some());
        items.extend(temperature_sensor(DeviceKind::Cpu, celsius));
        if track_gpu {
            items.extend(temperature_sensor(DeviceKind::Gpu, gpu_temp.sample(&active)));
        }

        if !sources.net {
            net_prev = None;
        } else if let Some(sample) = network_speed(&mut net_prev) {
            items.push(network_sensor(sample));
        }

        target.post(msg, items);
    }
}

fn input_loop(target: WindowTarget, msg: u32) {
    let mut last_sent: Option<InputMethodReading> = None;
    let (lock, cv) = &INPUT_WAKE;
    loop {
        if !enabled().input {
            INPUT_RUNNING.store(false, Ordering::SeqCst);
            if enabled().input && !INPUT_RUNNING.swap(true, Ordering::SeqCst) {
                continue;
            }
            return;
        }
        let wake_before = *lock.lock().unwrap();
        if let Some(reading) = read_input_method(last_sent.is_some())
            && last_sent.as_ref() != Some(&reading)
        {
            last_sent = Some(reading.clone());
            target.post(msg, input_method_sensor(reading));
        }
        let guard = lock.lock().unwrap();
        if *guard != wake_before {
            continue;
        }
        let _ = cv.wait_timeout(guard, Duration::from_millis(INPUT_INTERVAL_MS));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct InputMethodReading {
    label: String,
    detail: String,
}

fn input_method_sensor(reading: InputMethodReading) -> Sensor {
    let status = DeviceStatus {
        key: format!("{SYS_PREFIX}input-method"),
        name: tr("Input method"),
        kind: DeviceKind::InputMethod,
        percent: -1,
        level_text: reading.label,
        connected: true,
        ..Default::default()
    };
    let input_detail = (!reading.detail.is_empty()).then_some(reading.detail);
    Sensor { status, memory: None, net: None, input_detail }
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

fn sensor(key: &str, kind: DeviceKind, percent: i32) -> DeviceStatus {
    DeviceStatus { key: format!("{SYS_PREFIX}{key}"), name: kind.label_en().into(), kind, percent, connected: true, ..Default::default() }
}

/// The separate history key of each temperature source, including when the taskbar combines it with load.
pub fn temperature_key(kind: DeviceKind) -> Option<&'static str> {
    match kind {
        DeviceKind::Cpu => Some("sys:cpu-temp"),
        DeviceKind::Gpu => Some("sys:gpu-temp"),
        _ => None,
    }
}

fn temperature_sensor(kind: DeviceKind, celsius: Option<i32>) -> Option<Sensor> {
    let status = DeviceStatus {
        key: temperature_key(kind)?.into(), name: kind.label_en().into(), kind, temp: Some(celsius?), ..Default::default()
    };
    Some(Sensor { status, memory: None, net: None, input_detail: None })
}

// ---- CPU and RAM -------------------------------------------------------------------------------

/// CPU load in percent since the previous read (None on the first one).
fn cpu_load(prev: &mut Option<(u64, u64)>) -> Option<i32> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe {
        if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_err() {
            return None;
        }
    }
    // Kernel time includes idle, so busy = kernel + user - idle.
    let i = filetime(&idle);
    let (k, u) = (filetime(&kernel), filetime(&user));
    let total = k.saturating_add(u);
    let busy = total.saturating_sub(i);
    let Some((prev_busy, prev_total)) = *prev else {
        *prev = Some((busy, total));
        return None;
    };
    *prev = Some((busy, total));
    let (db, dt) = (busy.saturating_sub(prev_busy) as f64, total.saturating_sub(prev_total) as f64);
    (dt > 0.0).then(|| (db / dt * 100.0).round().clamp(0.0, 100.0) as i32)
}

fn filetime(t: &FILETIME) -> u64 {
    ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64
}

/// RAM load in percent (Windows counts it for us), bytes in use and in the machine.
fn memory_load() -> Option<(i32, u64, u64)> {
    let mut ms = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut ms).ok()? };
    Some((ms.dwMemoryLoad.min(100) as i32, ms.ullTotalPhys.saturating_sub(ms.ullAvailPhys), ms.ullTotalPhys))
}

// ---- network ----------------------------------------------------------------------------------

type NetworkCounters = BTreeMap<u64, (u64, u64)>;

/// Bytes received and sent by each network card since it started. Only real cards that
/// are up: a VPN or a virtual adapter carries the same bytes once more.
fn network_bytes() -> Option<NetworkCounters> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    unsafe {
        if GetIfTable2(&mut table).0 != 0 || table.is_null() {
            return None;
        }
        let rows = std::slice::from_raw_parts((&raw const (*table).Table).cast::<MIB_IF_ROW2>(), (*table).NumEntries as usize);
        let counters = rows
            .iter()
            // Bit 0: a hardware interface; bit 1: a filter on top of one.
            .filter(|r| r.InterfaceAndOperStatusFlags._bitfield & 0b11 == 1 && r.OperStatus == IfOperStatusUp)
            .map(|r| (r.InterfaceLuid.Value, (r.InOctets, r.OutOctets)))
            .collect();
        FreeMibTable(table.cast());
        Some(counters)
    }
}

fn network_delta(before: &NetworkCounters, after: &NetworkCounters) -> (u64, u64) {
    // A new adapter needs a baseline. A disappearing or reset counter contributes no bytes.
    after.iter().filter_map(|(id, new)| before.get(id).map(|old| (old, new))).fold((0u64, 0u64), |(down, up), (old, new)| {
        (down.saturating_add(new.0.saturating_sub(old.0)), up.saturating_add(new.1.saturating_sub(old.1)))
    })
}

/// Bytes transferred since the previous read (None while taking a fresh baseline).
fn network_speed(prev: &mut Option<(NetworkCounters, Instant)>) -> Option<NetworkSample> {
    let Some(counters) = network_bytes() else {
        *prev = None;
        return None;
    };
    let now = Instant::now();
    let (before, started) = prev.replace((counters, now))?;
    let (after, _) = prev.as_ref()?;
    NetworkSample::new(started, now, network_delta(&before, after))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetworkSample {
    start: Instant,
    end: Instant,
    bytes: (u64, u64),
    rate: (u64, u64),
}

impl NetworkSample {
    fn new(start: Instant, end: Instant, bytes: (u64, u64)) -> Option<Self> {
        let secs = end.saturating_duration_since(start).as_secs_f64();
        let per_second = |bytes: u64| (bytes as f64 / secs).round() as u64;
        (secs > 0.0).then(|| Self { start, end, bytes, rate: (per_second(bytes.0), per_second(bytes.1)) })
    }
}

#[derive(Default)]
pub struct NetworkHistory(VecDeque<NetworkSample>);

impl NetworkHistory {
    pub fn record(&mut self, sample: NetworkSample) {
        // Keep complete measured intervals. Do not apportion bytes in the interval that straddles
        // the start of the window or report an interval longer than the window after a sleep.
        self.expire(sample.end);
        if sample.end.saturating_duration_since(sample.start) <= LOG_WINDOW {
            self.0.push_back(sample);
        }
        if self.0.len() > LOG_LEN {
            self.0.pop_front();
        }
    }

    pub fn expire(&mut self, now: Instant) {
        while self.0.front().is_some_and(|old| now.saturating_duration_since(old.start) > LOG_WINDOW) {
            self.0.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn rates(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.0.iter().map(|sample| sample.rate)
    }

    pub fn total(&self) -> Option<(u64, u64)> {
        let mut samples = self.0.iter();
        let first = samples.next()?.bytes;
        Some(samples.fold(first, |(down, up), sample| (down.saturating_add(sample.bytes.0), up.saturating_add(sample.bytes.1))))
    }
}

pub fn traffic_text(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let units = ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    let exponent = ((bytes.ilog2() / 10) as usize).min(units.len());
    let value = bytes as f64 / (1u64 << (exponent * 10)) as f64;
    format!("{} {}", crate::i18n::decimal(value, 1), units[exponent - 1])
}

/// "0B/s", "55.0K/s", "949K/s", "1.2M/s", "112M/s", "5.0G/s": the unit alone, with "/s" after it
/// and one decimal while the figure is below 100.
pub fn speed_text(bytes: u64) -> String {
    let (kb, mb, gb) = (bytes as f64 / 1024.0, bytes as f64 / (1024.0 * 1024.0), bytes as f64 / (1024.0 * 1024.0 * 1024.0));
    let (value, unit) = if bytes < 1024 {
        return format!("{bytes}B/s");
    } else if kb < 999.5 {
        (kb, "K")
    } else if mb < 999.5 {
        (mb, "M")
    } else {
        (gb, "G")
    };
    if value < 99.95 {
        format!("{}{unit}/s", crate::i18n::decimal(value, 1))
    } else {
        format!("{value:.0}{unit}/s")
    }
}

/// Between the two speeds of the network sensor's reading.
pub const SPEED_GAP: &str = "  ";

fn network_sensor(sample: NetworkSample) -> Sensor {
    let (down, up) = sample.rate;
    let level_text = format!("\u{2193} {}{SPEED_GAP}\u{2191} {}", speed_text(down), speed_text(up));
    Sensor { status: DeviceStatus { level_text, ..sensor("net", DeviceKind::Network, -1) }, memory: None, net: Some(sample), input_detail: None }
}

// ---- graphics processors -----------------------------------------------------------------------

/// (adapter, engine, running time in 100 ns) of every engine of every graphics card.
type EngineTimes = Vec<(u64, u32, i64)>;
type PciAddress = (u32, u32, u32);
type CardAddresses = Vec<(u64, PciAddress)>;

/// Every this many reads (30 s) the engines that never ran are asked again: each question can cost
/// a graphics driver half a millisecond.
// shortcut: an engine used for the first time shows up to 30 s late; ask more often if that is missed.
const ASK_ALL_EVERY: u32 = 15;

/// Load as Task Manager counts it: the busiest engine of any adapter. No vendor library: NVIDIA's
/// nvml.dll alone took some 20 MB of memory.
#[derive(Default)]
struct Gpu {
    last: Option<(Instant, EngineTimes)>,
    reads: u32,
}

impl Gpu {
    /// Load since the previous read, and adapters with work in the latest reporting interval.
    fn sample(&mut self, track_activity: bool) -> (Option<i32>, Vec<PciAddress>) {
        let all = self.reads.is_multiple_of(ASK_ALL_EVERY);
        self.reads = self.reads.wrapping_add(1);
        let before = self.last.as_ref().filter(|_| !all).map(|(_, times)| times);
        let now = Instant::now();
        let (times, cards) = engine_times(before);
        let mut active = Vec::new();
        let load = self.last.as_ref().and_then(|(at, before)| {
            busiest(before, &times, now.duration_since(*at), |adapter| {
                if track_activity
                    && let Some((_, pci)) = cards.iter().find(|(id, _)| *id == adapter)
                    && !active.contains(pci)
                {
                    active.push(*pci);
                }
            })
        });
        self.last = Some((now, times));
        (load, active)
    }
}

/// The share of `elapsed` the busiest engine ran, in percent.
fn busiest(before: &EngineTimes, after: &EngineTimes, elapsed: Duration, mut on_activity: impl FnMut(u64)) -> Option<i32> {
    let ticks = elapsed.as_nanos() as f64 / 100.0;
    after
        .iter()
        .filter_map(|&(adapter, engine, time)| {
            let &(.., was) = before.iter().find(|&&(a, e, _)| (a, e) == (adapter, engine))?;
            // Had never run at the last read: its time says nothing about this interval yet.
            let ran = if was == 0 { 0 } else { (time - was).max(0) };
            if ran > 0 {
                on_activity(adapter);
            }
            (ticks > 0.0).then(|| ((ran as f64 / ticks * 100.0).round() as i32).min(100))
        })
        .max()
}

/// Asks the graphics kernel about the opened adapter; `answer` is the structure `kind` fills.
fn query_adapter<T>(adapter: u32, kind: KMTQUERYADAPTERINFOTYPE, answer: &mut T) -> bool {
    let mut ask = D3DKMT_QUERYADAPTERINFO { hAdapter: adapter, Type: kind, pPrivateDriverData: std::ptr::from_mut(answer).cast(), PrivateDriverDataSize: size_of::<T>() as u32 };
    unsafe { D3DKMTQueryAdapterInfo(&mut ask) }.is_ok()
}

fn dedicated_memory(segments: impl IntoIterator<Item = (u64, u32, u64, u64)>) -> Option<(u64, u64)> {
    let mut adapters = BTreeMap::<u64, (u64, u64)>::new();
    for (id, aperture, total, used) in segments {
        if aperture == 0 && total > 0 {
            let item = adapters.entry(id).or_default();
            item.0 = item.0.checked_add(used)?;
            item.1 = item.1.checked_add(total)?;
        }
    }
    adapters.into_values().filter(|&(used, total)| used <= total).max_by_key(|&(_, total)| total)
}

/// Kernel-wide resident local video memory on the discrete adapter with the largest capacity.
fn gpu_memory() -> Option<(u64, u64)> {
    let mut adapters = [D3DKMT_ADAPTERINFO::default(); 16];
    let mut list = D3DKMT_ENUMADAPTERS2 { NumAdapters: adapters.len() as u32, pAdapters: adapters.as_mut_ptr() };
    unsafe { D3DKMTEnumAdapters2(&mut list) }.ok().ok()?;
    let mut segments = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for a in adapters.iter().take((list.NumAdapters as usize).min(adapters.len())) {
        let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: a.hAdapter }) };
        let id = (a.AdapterLuid.HighPart as u64) << 32 | u64::from(a.AdapterLuid.LowPart);
        if !seen.insert(id) {
            continue;
        }
        let mut q = D3DKMT_QUERYSTATISTICS { Type: D3DKMT_QUERYSTATISTICS_ADAPTER, AdapterLuid: a.AdapterLuid, ..Default::default() };
        if unsafe { D3DKMTQueryStatistics(&mut q) }.is_err() {
            continue;
        }
        let count = unsafe { q.QueryResult.AdapterInformation.NbSegments };
        let mut local = Vec::new();
        for segment in 0..count.min(128) {
            let mut q = D3DKMT_QUERYSTATISTICS { Type: D3DKMT_QUERYSTATISTICS_SEGMENT, AdapterLuid: a.AdapterLuid, ..Default::default() };
            q.Anonymous.QuerySegment = D3DKMT_QUERYSTATISTICS_QUERY_SEGMENT { SegmentId: segment };
            if unsafe { D3DKMTQueryStatistics(&mut q) }.is_err() {
                local.clear();
                break;
            }
            let info = unsafe { q.QueryResult.SegmentInformation };
            local.push((id, info.Aperture, info.CommitLimit, info.BytesResident));
        }
        segments.extend(local);
    }
    dedicated_memory(segments)
}

/// The running times now. An engine that had never run in `before` is not asked: it stays at 0.
fn engine_times(before: Option<&EngineTimes>) -> (EngineTimes, CardAddresses) {
    let mut out = Vec::new();
    let mut cards = Vec::new();
    let mut adapters = [D3DKMT_ADAPTERINFO::default(); 16];
    let mut list = D3DKMT_ENUMADAPTERS2 { NumAdapters: adapters.len() as u32, pAdapters: adapters.as_mut_ptr() };
    if unsafe { D3DKMTEnumAdapters2(&mut list) }.is_err() {
        return (out, cards);
    }
    // One card can be listed several times (virtual displays): its engines are asked once.
    for a in adapters.iter().take(list.NumAdapters as usize) {
        let mut address = D3DKMT_ADAPTERADDRESS::default();
        let placed = query_adapter(a.hAdapter, KMTQAITYPE_ADAPTERADDRESS, &mut address);
        // The handle the enumeration opened is closed at once: only the id is needed from here on.
        let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: a.hAdapter }) };
        let id = (a.AdapterLuid.HighPart as u64) << 32 | u64::from(a.AdapterLuid.LowPart);
        if placed {
            let card = (address.BusNumber, address.DeviceNumber, address.FunctionNumber);
            if cards.iter().any(|(_, pci)| *pci == card) {
                continue;
            }
            cards.push((id, card));
        }
        let mut q = D3DKMT_QUERYSTATISTICS { Type: D3DKMT_QUERYSTATISTICS_ADAPTER, AdapterLuid: a.AdapterLuid, ..Default::default() };
        if unsafe { D3DKMTQueryStatistics(&raw mut q) }.is_err() {
            continue;
        }
        let engines = unsafe { q.QueryResult.AdapterInformation.NodeCount };
        for engine in 0..engines.min(64) {
            if before.is_some_and(|b| b.contains(&(id, engine, 0))) {
                out.push((id, engine, 0));
                continue;
            }
            let mut q = D3DKMT_QUERYSTATISTICS { Type: D3DKMT_QUERYSTATISTICS_NODE, AdapterLuid: a.AdapterLuid, ..Default::default() };
            q.Anonymous.QueryNode = D3DKMT_QUERYSTATISTICS_QUERY_NODE { NodeId: engine };
            if unsafe { D3DKMTQueryStatistics(&raw mut q) }.is_ok() {
                out.push((id, engine, unsafe { q.QueryResult.NodeInformation.GlobalInformation.RunningTime }));
            }
        }
    }
    (out, cards)
}

// ---- GPU temperatures --------------------------------------------------------------------------

#[derive(Default)]
struct GpuTemperature {
    cards: Vec<(u32, PciAddress)>,
    until_scan: u32,
}

impl GpuTemperature {
    fn refresh_cards(&mut self) {
        if self.until_scan == 0 {
            self.cards = gpu_cards().unwrap_or_default();
            self.until_scan = ASK_ALL_EVERY;
        }
        self.until_scan -= 1;
    }

    fn awake(&self) -> bool {
        !self.cards.is_empty() && self.cards.iter().all(|&(node, _)| card_awake(node))
    }

    fn sample(&mut self, active: &[PciAddress]) -> Option<i32> {
        kernel_temperature(temperature_targets(&self.cards, active, card_awake)?)
    }
}

/// PCI vendor ids whose cards the graphics kernel reports a temperature for: NVIDIA and AMD.
const TEMPERATURE_VENDORS: [&str; 2] = [r"PCI\VEN_10DE&", r"PCI\VEN_1002&"];

/// Whether a display device belongs to a card whose driver may report a temperature.
fn temperature_card(instance_id: &str) -> bool {
    TEMPERATURE_VENDORS.iter().any(|&vendor| instance_id.get(..vendor.len()).is_some_and(|prefix| prefix.eq_ignore_ascii_case(vendor)))
}

fn gpu_cards() -> Option<Vec<(u32, PciAddress)>> {
    let set = DevSet::present_class(&GUID_DEVCLASS_DISPLAY)?;
    let (nodes, complete) = set.nodes_with_status();
    if !complete {
        return None;
    }
    nodes
        .iter()
        .filter(|n| temperature_card(&n.instance_id))
        .map(|n| {
            let bus = n.u32(&DEVPKEY_Device_BusNumber)?;
            let address = n.u32(&DEVPKEY_Device_Address)?;
            Some((n.data.DevInst, (bus, address >> 16, address & 0xFFFF)))
        })
        .collect()
}

fn card_awake(node: u32) -> bool {
    // Windows keeps this PnP property. Asking for it does not open the graphics device.
    let mut power = CM_POWER_DATA::default();
    let mut size = size_of::<CM_POWER_DATA>() as u32;
    let mut kind = DEVPROPTYPE::default();
    let status = unsafe { CM_Get_DevNode_PropertyW(node, &DEVPKEY_Device_PowerData, &mut kind, Some((&raw mut power).cast()), &mut size, 0) };
    status == CR_SUCCESS && kind == DEVPROP_TYPE_BINARY && size == size_of::<CM_POWER_DATA>() as u32 && power.PD_MostRecentPowerState == PowerDeviceD0
}

fn temperature_targets<'a>(
    cards: &'a [(u32, PciAddress)],
    active: &'a [PciAddress],
    awake: impl Fn(u32) -> bool,
) -> Option<impl Iterator<Item = (u32, PciAddress)> + 'a> {
    let targets = cards.iter().copied().filter(|(_, pci)| active.contains(pci));
    // An SLI handle lookup can attach a second GPU. Skip the poll if any card's state is unknown or asleep.
    if !targets.clone().any(|_| true) || !cards.iter().all(|&(node, _)| awake(node)) {
        return None;
    }
    Some(targets)
}

/// The hottest of the `targets` in whole °C, as the graphics kernel reports it.
fn kernel_temperature(targets: impl Iterator<Item = (u32, PciAddress)>) -> Option<i32> {
    let wanted: Vec<PciAddress> = targets.filter(|&(node, _)| card_awake(node)).map(|(_, pci)| pci).collect();
    let mut adapters = [D3DKMT_ADAPTERINFO::default(); 16];
    let mut list = D3DKMT_ENUMADAPTERS2 { NumAdapters: adapters.len() as u32, pAdapters: adapters.as_mut_ptr() };
    if unsafe { D3DKMTEnumAdapters2(&mut list) }.is_err() {
        return None;
    }
    let mut hottest = None;
    for a in adapters.iter().take(list.NumAdapters as usize) {
        let mut address = D3DKMT_ADAPTERADDRESS::default();
        if query_adapter(a.hAdapter, KMTQAITYPE_ADAPTERADDRESS, &mut address) && wanted.contains(&(address.BusNumber, address.DeviceNumber, address.FunctionNumber)) {
            let mut data = D3DKMT_ADAPTER_PERFDATA::default();
            if query_adapter(a.hAdapter, KMTQAITYPE_ADAPTERPERFDATA, &mut data) {
                hottest = hottest.max(deci_celsius(data.Temperature));
            }
        }
        let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: a.hAdapter }) };
    }
    hottest
}

/// Tenths of a degree as whole °C; 0 means the driver gives none.
fn deci_celsius(value: u32) -> Option<i32> {
    (10..=1500).contains(&value).then(|| (value as i32 + 5) / 10)
}

// ---- icons -------------------------------------------------------------------------------------

/// Whether the point (0..1, 0..1) is ink in the icon of `kind`: a processor with its pins, a
/// graphics card with its fan, a memory stick with its chips.
fn ink(kind: DeviceKind, thermometer: bool, x: f32, y: f32, line: f32) -> bool {
    let inside = |x0: f32, y0: f32, x1: f32, y1: f32| x >= x0 && x < x1 && y >= y0 && y < y1;
    let frame = |x0: f32, y0: f32, x1: f32, y1: f32| inside(x0, y0, x1, y1) && !inside(x0 + line, y0 + line, x1 - line, y1 - line);
    if thermometer {
        // A thermometer: a tube with its mercury, a filled bulb and two scale marks. Every
        // temperature wears it, so it is not taken for the load of the same part.
        let d = ((x - 0.4).powi(2) + (y - 0.77).powi(2)).sqrt();
        return d < 0.21
            || frame(0.25, 0.04, 0.55, 0.62)
            || inside(0.4 - line / 2.0, 0.34, 0.4 + line / 2.0, 0.62)
            || inside(0.66, 0.14, 0.9, 0.14 + line)
            || inside(0.66, 0.3, 0.82, 0.3 + line)
            || inside(0.66, 0.46, 0.9, 0.46 + line);
    }
    match kind {
        DeviceKind::Network => {
            // Two arrows, one down and one up.
            let head = |cx: f32, tip: f32, up: bool| {
                let from = if up { y - tip } else { tip - y };
                (0.0..0.3).contains(&from) && (x - cx).abs() < from * 0.75
            };
            inside(0.28 - line / 2.0, 0.08, 0.28 + line / 2.0, 0.7) || head(0.28, 0.94, false) || inside(0.72 - line / 2.0, 0.3, 0.72 + line / 2.0, 0.92) || head(0.72, 0.06, true)
        }
        DeviceKind::Cpu => {
            let pin = [0.32, 0.5, 0.68].iter().any(|&p: &f32| {
                let on = |v: f32| (v - p).abs() < line / 2.0;
                (on(x) && (inside(0.0, 0.04, 1.0, 0.2) || inside(0.0, 0.8, 1.0, 0.96))) || (on(y) && (inside(0.04, 0.0, 0.2, 1.0) || inside(0.8, 0.0, 0.96, 1.0)))
            });
            pin || frame(0.18, 0.18, 0.82, 0.82) || inside(0.38, 0.38, 0.62, 0.62)
        }
        DeviceKind::Gpu => {
            let d = ((x - 0.6).powi(2) + (y - 0.48).powi(2)).sqrt();
            inside(0.02, 0.16, 0.02 + line, 0.9) || frame(0.02, 0.24, 0.98, 0.74) || (d < 0.18 && d > 0.18 - line) || inside(0.2, 0.74, 0.54, 0.86)
        }
        _ => {
            let chip = [0.16f32, 0.42, 0.68].iter().any(|&a| inside(a, 0.38, a + 0.16, 0.58));
            let teeth = inside(0.1, 0.73, 0.44, 0.85) || inside(0.56, 0.73, 0.9, 0.85);
            frame(0.02, 0.26, 0.98, 0.74) || chip || teeth
        }
    }
}

/// The drawn icon of a sensor, `n` x `n` coverage values.
pub fn icon(kind: DeviceKind, thermometer: bool, n: i32) -> Vec<u8> {
    const SUB: i32 = 4;
    let line = (1.25 / n as f32).max(0.075);
    let mut out = Vec::with_capacity((n * n) as usize);
    for py in 0..n {
        for px in 0..n {
            let mut hit = 0;
            for sy in 0..SUB {
                for sx in 0..SUB {
                    let at = |p: i32, s: i32| (p as f32 + (s as f32 + 0.5) / SUB as f32) / n as f32;
                    hit += ink(kind, thermometer, at(px, sx), at(py, sy), line) as i32;
                }
            }
            out.push((hit * 255 / (SUB * SUB)) as u8);
        }
    }
    out
}

/// One arrow (down or up) in the style of the network icon: a thin shaft with a triangular head,
/// `n` x `n` coverage values.
pub fn arrow(up: bool, n: i32) -> Vec<u8> {
    const SUB: i32 = 4;
    let line = (1.25 / n as f32).max(0.075);
    let painted = |x: f32, y: f32| {
        let inside = |x0: f32, y0: f32, x1: f32, y1: f32| x >= x0 && x < x1 && y >= y0 && y < y1;
        let shaft = if up { inside(0.5 - line / 2.0, 0.3, 0.5 + line / 2.0, 0.92) } else { inside(0.5 - line / 2.0, 0.08, 0.5 + line / 2.0, 0.7) };
        let head = if up { (0.06..0.36).contains(&y) && (x - 0.5).abs() < (y - 0.06) * 0.75 } else { (0.64..0.94).contains(&y) && (x - 0.5).abs() < (0.94 - y) * 0.75 };
        shaft || head
    };
    let mut out = Vec::with_capacity((n * n) as usize);
    for py in 0..n {
        for px in 0..n {
            let mut hit = 0;
            for sy in 0..SUB {
                for sx in 0..SUB {
                    let at = |p: i32, s: i32| (p as f32 + (s as f32 + 0.5) / SUB as f32) / n as f32;
                    hit += painted(at(px, sx), at(py, sy)) as i32;
                }
            }
            out.push((hit * 255 / (SUB * SUB)) as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn sources_distinguish_system_polling_from_input_watcher() {
        let none = Sources::default();
        assert!(!none.system_any() && !none.any());
        let input_only = Sources { input: true, ..Sources::default() };
        assert!(!input_only.system_any() && input_only.any());
        let net_only = Sources { net: true, ..Sources::default() };
        assert!(net_only.system_any() && net_only.any());
    }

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

        let sensor = input_method_sensor(InputMethodReading { label: "中拼".into(), detail: "中文(简体，中国) · Microsoft Pinyin".into() });
        assert_eq!(sensor.status.kind, DeviceKind::InputMethod);
        assert_eq!(sensor.status.level(), "中拼");
        assert_eq!(sensor.input_detail.as_deref(), Some("中文(简体，中国) · Microsoft Pinyin"));
    }

    #[test]
    fn tenths_of_a_degree_round_and_nothing_is_not_a_temperature() {
        assert_eq!((super::deci_celsius(513), super::deci_celsius(515), super::deci_celsius(0), super::deci_celsius(60000)), (Some(51), Some(52), None, None));
    }

    use super::*;

    #[test]
    fn a_temperature_has_a_thermometer_for_an_icon() {
        let (plain, thermometer) = (icon(DeviceKind::Cpu, false, 24), icon(DeviceKind::Cpu, true, 24));
        assert_ne!(plain, thermometer);
        assert!(thermometer.iter().filter(|&&a| a > 127).count() > 40);
    }

    #[test]
    fn each_speed_arrow_has_its_head_on_its_own_end() {
        let (down, up) = (arrow(false, 24), arrow(true, 24));
        let row = |a: &[u8], y: usize| (0..24).filter(|&x| a[y * 24 + x] > 0).count();
        // Down is wide near the bottom and narrow at the top; up the other way round.
        assert!(row(&down, 16) > row(&down, 4));
        assert!(row(&up, 8) > row(&up, 20));
    }

    #[test]
    fn busiest_engine() {
        let second = Duration::from_secs(1); // 10 000 000 ticks
        let before = vec![(1, 0, 1_000), (1, 1, 1), (2, 0, 500)];
        let after = vec![(1, 0, 2_501_000), (1, 1, 7_000_001), (2, 0, 400), (3, 0, 9_000_000)];
        let mut active = Vec::new();
        assert_eq!(busiest(&before, &after, second, |id| active.push(id)), Some(70));
        assert_eq!(active, [1, 1]); // the new adapter waits for a second read
        assert_eq!(busiest(&before, &vec![(1, 1, 90_000_000)], second, |_| {}), Some(100));
        assert_eq!(busiest(&Vec::new(), &after, second, |_| {}), None);
        // Asked again after never having run: not everything since it began counts as this second.
        assert_eq!(busiest(&vec![(1, 1, 0)], &after, second, |_| panic!("no recent work")), Some(0));
    }

    #[test]
    fn nvidia_temperature_requires_recent_work_and_a_powered_device() {
        let nvidia = (1, 0, 0);
        let other = (0, 2, 0);
        let cards = [(42, nvidia)];
        assert!(temperature_targets(&cards, &[], |_| panic!("no active work")).is_none());
        assert!(temperature_targets(&cards, &[other], |_| panic!("only another adapter is active")).is_none());
        assert!(temperature_targets(&cards, &[nvidia], |_| false).is_none());
        let more_cards = [(42, nvidia), (43, (2, 0, 0))];
        assert!(temperature_targets(&more_cards, &[nvidia], |node| node == 42).is_none());
        let work = [other, nvidia];
        assert_eq!(temperature_targets(&cards, &work, |node| node == 42).unwrap().collect::<Vec<_>>(), [(42, nvidia)]);
    }

    #[test]
    fn only_nvidia_and_amd_cards_are_read_for_temperature() {
        assert!(temperature_card(r"PCI\VEN_10DE&DEV_2504&SUBSYS_00000000&REV_A1\4&1A2B3C4D&0&0008"));
        assert!(temperature_card(r"PCI\VEN_1002&DEV_73FF&SUBSYS_651C1EFE&REV_C7\6&150B64E6&0&00000008"));
        // Intel's graphics adapter is not read: no driver reports its temperature through this path yet.
        assert!(!temperature_card(r"PCI\VEN_8086&DEV_4650&SUBSYS_00000000&REV_02\3&11583659&0&00"));
    }

    #[test]
    fn amd_temperature_requires_recent_work_and_a_powered_device() {
        let amd = (3, 0, 0);
        let other = (0, 2, 0);
        let cards = [(84, amd)];
        assert!(temperature_targets(&cards, &[], |_| panic!("no active work")).is_none());
        assert!(temperature_targets(&cards, &[other], |_| panic!("only another adapter is active")).is_none());
        assert!(temperature_targets(&cards, &[amd], |_| false).is_none());
        let work = [other, amd];
        assert_eq!(temperature_targets(&cards, &work, |node| node == 84).unwrap().collect::<Vec<_>>(), [(84, amd)]);
    }

    #[test]
    fn every_sensor_has_its_own_icon() {
        let icons = [DeviceKind::Cpu, DeviceKind::Gpu, DeviceKind::Memory].map(|k| icon(k, false, 16));
        for i in &icons {
            assert_eq!(i.len(), 256);
            let inked = i.iter().filter(|&&a| a > 100).count();
            assert!((30..200).contains(&inked), "{inked}");
        }
        assert!(icons[0] != icons[1] && icons[1] != icons[2] && icons[0] != icons[2]);
    }

    #[test]
    fn absent_temperature_does_not_create_a_sensor() {
        assert!(temperature_sensor(DeviceKind::Gpu, None).is_none());
        let gpu = temperature_sensor(DeviceKind::Gpu, Some(51)).unwrap();
        assert_eq!(gpu.status.key, "sys:gpu-temp");
        assert_eq!(gpu.status.level(), "51 °C");
    }

    #[test]
    fn network_speed_is_counted_between_two_reads() {
        assert_eq!([0, 971_776, 1_258_291, 117_440_512].map(speed_text), ["0B/s", "949K/s", "1.2M/s", "112M/s"]);
        assert_eq!(speed_text(5_368_709_120), "5.0G/s");
        // Below 100 the figure keeps one decimal, at or above it none.
        assert_eq!(speed_text(56_320), "55.0K/s");
        assert_eq!(speed_text(104_857_600), "100M/s");
        let mut prev = None;
        assert!(network_speed(&mut prev).is_none() && prev.is_some());
        let now = Instant::now();
        prev = Some((BTreeMap::new(), now - Duration::from_secs(1)));
        assert_eq!(network_speed(&mut prev).map(|sample| sample.rate), Some((0, 0)));
        let sample = NetworkSample::new(now, now + Duration::from_secs(1), (1024, 512)).unwrap();
        assert!(network_sensor(sample).status.is_system());
        assert_eq!(network_sensor(sample).net, Some(sample));
    }

    #[test]
    fn memory_is_read() {
        let (percent, used, total) = memory_load().unwrap();
        assert!((0..=100).contains(&percent) && used > 0 && used <= total);
    }

    #[test]
    fn gpu_memory_uses_the_largest_dedicated_adapter() {
        let segments = [(1, 0, 8_000, 2_000), (1, 1, 20_000, 10_000), (2, 0, 16_000, 6_000)];
        assert_eq!(dedicated_memory(segments), Some((6_000, 16_000)));
        assert_eq!(dedicated_memory([(1, 1, 2_000, 500)]), None);
        assert_eq!(dedicated_memory([(1, 0, 100, 101)]), None);
    }

    #[test]
    fn traffic_counts_only_deltas_from_the_same_adapters() {
        let old = [(1, (100, 500)), (2, (1_000, 2_000)), (3, (30, 50))].into();
        let new = [(1, (140, 450)), (3, (40, 60)), (4, (9_000, 8_000))].into();
        assert_eq!(network_delta(&old, &new), (50, 10));
    }

    #[test]
    fn traffic_expires_by_elapsed_time_and_does_not_integrate_rounded_rates() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut history = NetworkHistory::default();
        history.record(NetworkSample::new(at(0), at(2), (11, 9)).unwrap());
        history.record(NetworkSample::new(at(2), at(7), (7, 13)).unwrap());
        assert_eq!(history.total(), Some((18, 22)));
        assert_eq!(history.rates().collect::<Vec<_>>(), [(6, 5), (1, 3)]);
        history.record(NetworkSample::new(at(300), at(301), (2, 3)).unwrap());
        assert_eq!(history.total(), Some((9, 16)));
        history.expire(at(303)); // no new sample arrived
        assert_eq!(history.total(), Some((2, 3)));
        history.clear();
        assert_eq!(history.total(), None);
    }
}
