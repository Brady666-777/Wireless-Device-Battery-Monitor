//! Win32 / GDI helpers (fonts, colours, background polling, autostart).
use std::ffi::c_void;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, GetTextExtentPoint32W, HDC, HFONT,
    HGDIOBJ, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};
use windows::core::{HSTRING, PCWSTR};

use crate::device::DeviceStatus;
use crate::util;

/// Windows "apps / taskbar use light theme" setting.
pub fn light_theme(value: &str) -> bool {
    let mut v: u32 = 0;
    let mut size = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            &HSTRING::from(value),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    r.is_ok() && v != 0
}

pub fn taskbar_is_light() -> bool {
    light_theme("SystemUsesLightTheme")
}

pub fn apps_are_light() -> bool {
    light_theme("AppsUseLightTheme")
}

pub const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

pub fn split(c: COLORREF) -> (u8, u8, u8) {
    (c.0 as u8, (c.0 >> 8) as u8, (c.0 >> 16) as u8)
}

/// Green lightning bolt: the device is charging.
pub fn charging_color(light: bool) -> COLORREF {
    if light { rgb(16, 124, 16) } else { rgb(108, 203, 95) }
}

/// Blue lightning bolt: charged to 100% while still on power.
pub fn full_color(light: bool) -> COLORREF {
    if light { rgb(0, 120, 212) } else { rgb(96, 205, 255) }
}

/// Red: at or below the device's warning level.
pub fn low_color(light: bool) -> COLORREF {
    if light { rgb(196, 30, 40) } else { rgb(255, 90, 90) }
}

/// "Colour by level": red, the caution yellow of Windows (darker on a light taskbar, to stay
/// readable) or the charging green.
pub fn band_color(b: crate::settings::LevelBand, light: bool) -> COLORREF {
    use crate::settings::LevelBand::*;
    match b {
        Low => low_color(light),
        Mid if light => rgb(157, 93, 0),
        Mid => rgb(252, 225, 0),
        High => charging_color(light),
    }
}

/// Bolt colour for a device on power, None when it runs on battery.
pub fn bolt_color(s: &DeviceStatus, light: bool) -> Option<COLORREF> {
    if s.shows_full() {
        Some(full_color(light))
    } else if s.shows_charging() {
        Some(charging_color(light))
    } else {
        None
    }
}

/// Colour of a battery level: red when low (per-device `threshold`), green while charging, blue
/// when full, grey for cached levels, otherwise `normal`.
pub fn level_color(s: &DeviceStatus, light: bool, normal: COLORREF, threshold: i32) -> COLORREF {
    if s.awaiting_report || s.asleep || !s.connected {
        return if light { rgb(140, 140, 140) } else { rgb(130, 130, 130) };
    }
    if let Some(c) = bolt_color(s, light) {
        return c;
    }
    if crate::settings::is_low(s, threshold) {
        return low_color(light);
    }
    normal
}

pub fn font(height: i32, weight: i32, face: &str) -> HFONT {
    unsafe {
        CreateFontW(-height, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, &HSTRING::from(face))
    }
}

pub fn text_width(dc: HDC, text: &str) -> i32 {
    let w: Vec<u16> = text.encode_utf16().collect();
    let mut sz = SIZE::default();
    unsafe {
        let _ = GetTextExtentPoint32W(dc, &w, &mut sz);
    }
    sz.cx
}

/// Draws `text` with DrawTextW into `rc`.
pub fn draw_text(dc: HDC, text: &str, rc: &mut RECT, flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT) {
    let mut w: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        DrawTextW(dc, &mut w, rc, flags | DT_NOPREFIX);
    }
}

/// Renders a square tray icon: the level number (or `?`) in `color`, with a thin level bar below.
/// GDI text has no alpha, so it is drawn white-on-black and the luminance becomes the alpha.
pub fn number_icon(text: &str, color: COLORREF, level: i32, size: i32, light: bool) -> Option<HICON> {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return None;
        };
        let old = SelectObject(dc, HGDIOBJ(bmp.0));
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (size * size) as usize);
        px.fill(0);

        // Leave room for the level bar at the bottom.
        let bar_h = (size / 8).max(2);
        let text_h = size - bar_h - 1;
        let mut height = text_h + size / 6;
        let mut f = font(height, 700, "Segoe UI");
        let mut prev = SelectObject(dc, HGDIOBJ(f.0));
        while height > 6 && text_width(dc, text) > size {
            SelectObject(dc, prev);
            let _ = DeleteObject(HGDIOBJ(f.0));
            height -= 1;
            f = font(height, 700, "Segoe UI");
            prev = SelectObject(dc, HGDIOBJ(f.0));
        }
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, rgb(255, 255, 255));
        let mut rc = RECT { left: -2, top: -1, right: size + 2, bottom: text_h };
        draw_text(dc, text, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        SelectObject(dc, prev);
        let _ = DeleteObject(HGDIOBJ(f.0));

        let (r, g, b) = split(color);
        for p in px.iter_mut() {
            let a = (*p & 0xFF).max((*p >> 8) & 0xFF).max((*p >> 16) & 0xFF);
            *p = premul(r, g, b, a as u8);
        }
        // Level bar: faint track plus a filled part.
        if level >= 0 {
            let track = if light { (0u8, 0u8, 0u8, 70u8) } else { (255, 255, 255, 70) };
            let fill_w = ((size - 2) * level.clamp(0, 100) + 50) / 100;
            for y in size - bar_h..size {
                for x in 1..size - 1 {
                    px[(y * size + x) as usize] = if x - 1 < fill_w.max(1) { premul(r, g, b, 255) } else { premul(track.0, track.1, track.2, track.3) };
                }
            }
        }
        SelectObject(dc, old);
        let _ = DeleteDC(dc);

        let mask = CreateBitmap(size, size, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), hbmColor: bmp, hbmMask: mask, ..Default::default() };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteObject(HGDIOBJ(mask.0));
        icon
    }
}

fn premul(r: u8, g: u8, b: u8, a: u8) -> u32 {
    let m = |c: u8| (c as u32 * a as u32 / 255) & 0xFF;
    (a as u32) << 24 | m(r) << 16 | m(g) << 8 | m(b)
}

// ---- dark / light menus and tooltips --------------------------------------------------------

type SetPreferredAppMode = unsafe extern "system" fn(i32) -> i32;
type FlushMenuThemes = unsafe extern "system" fn();
type AllowDarkModeForWindow = unsafe extern "system" fn(HWND, i32) -> i32;

struct UxTheme {
    set_mode: Option<SetPreferredAppMode>,
    flush: Option<FlushMenuThemes>,
    allow_window: Option<AllowDarkModeForWindow>,
}

/// uxtheme.dll's unnamed exports (ordinals 133, 135, 136) that Explorer itself uses for dark
/// context menus (Windows 10 1903 and later). Missing ones are simply skipped.
fn uxtheme() -> &'static UxTheme {
    static UX: std::sync::OnceLock<UxTheme> = std::sync::OnceLock::new();
    UX.get_or_init(|| unsafe {
        use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
        let Ok(m) = LoadLibraryExW(windows::core::w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else {
            return UxTheme { set_mode: None, flush: None, allow_window: None };
        };
        let ord = |n: usize| GetProcAddress(m, windows::core::PCSTR(n as *const u8));
        UxTheme {
            allow_window: ord(133).map(|f| std::mem::transmute::<_, AllowDarkModeForWindow>(f)),
            set_mode: ord(135).map(|f| std::mem::transmute::<_, SetPreferredAppMode>(f)),
            flush: ord(136).map(|f| std::mem::transmute::<_, FlushMenuThemes>(f)),
        }
    })
}

/// Makes the process's popup menus dark or light (to match the taskbar they open from).
pub fn set_menu_theme(owner: HWND, dark: bool) {
    let ux = uxtheme();
    unsafe {
        if let Some(f) = ux.allow_window {
            f(owner, dark as i32);
        }
        if let Some(f) = ux.set_mode {
            f(if dark { 2 } else { 3 }); // ForceDark / ForceLight
        }
        if let Some(f) = ux.flush {
            f();
        }
    }
}

/// Dark or light tooltip (the "DarkMode_Explorer" theme class Explorer uses).
pub fn set_tooltip_theme(tip: HWND, dark: bool) {
    unsafe {
        let theme = if dark { windows::core::w!("DarkMode_Explorer") } else { windows::core::w!("Explorer") };
        let _ = windows::Win32::UI::Controls::SetWindowTheme(tip, theme, PCWSTR::null());
    }
}

// ---- background polling ------------------------------------------------------------------------

/// Runs a device poll on a worker thread and posts a result ticket.
pub fn poll_async(hwnd: HWND, msg: u32, rescan: bool) {
    crate::window_results::spawn(hwnd, msg, move || crate::device::poll_devices(rescan));
}

/// Runs a custom battery read on a worker thread and posts a result ticket.
pub fn run_async(hwnd: HWND, msg: u32, read: impl FnOnce() -> Vec<DeviceStatus> + Send + 'static) {
    crate::window_results::spawn(hwnd, msg, read);
}

// ---- autostart ---------------------------------------------------------------------------------

use crate::install::RUN_KEY;

pub fn exe_path() -> String {
    let mut buf = [0u16; 1024];
    let n = unsafe { windows::Win32::System::LibraryLoader::GetModuleFileNameW(None, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

pub fn autostart_enabled(name: &str) -> bool {
    crate::install::autostart_enabled(name, std::path::Path::new(&exe_path()))
}

pub fn set_autostart(name: &str, on: bool) {
    if on {
        util::reg_set_string(RUN_KEY, name, &format!("\"{}\"", exe_path()));
    } else {
        util::reg_delete_value(RUN_KEY, name);
    }
}

pub fn wstr(s: &str) -> HSTRING {
    HSTRING::from(s)
}

pub fn pcw(h: &HSTRING) -> PCWSTR {
    PCWSTR(h.as_ptr())
}

/// Copies `s` into a fixed UTF-16 buffer (truncating), as NOTIFYICONDATAW wants.
pub fn fill_wide<const N: usize>(dst: &mut [u16; N], s: &str) {
    dst.fill(0);
    for (i, c) in s.encode_utf16().take(N - 1).enumerate() {
        dst[i] = c;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(percent: i32, charging: bool, full: bool) -> DeviceStatus {
        DeviceStatus { percent, charging, full, ..Default::default() }
    }

    #[test]
    fn band_colours() {
        use crate::settings::LevelBand::*;
        assert_eq!(band_color(Low, false), low_color(false));
        assert_eq!(band_color(Low, true), low_color(true));
        assert_eq!(band_color(High, false), charging_color(false));
        assert_eq!(band_color(High, true), charging_color(true));
        assert_eq!(band_color(Mid, false), rgb(252, 225, 0));
        assert_eq!(band_color(Mid, true), rgb(157, 93, 0));
    }

    #[test]
    fn bolt_is_green_while_charging_and_blue_when_full() {
        for light in [false, true] {
            assert_eq!(bolt_color(&dev(40, true, false), light), Some(charging_color(light)));
            assert_eq!(bolt_color(&dev(99, true, false), light), Some(charging_color(light)));
            assert_eq!(bolt_color(&dev(100, true, false), light), Some(full_color(light)));
            assert_eq!(bolt_color(&dev(100, true, true), light), Some(full_color(light)));
            assert_eq!(bolt_color(&dev(-1, false, true), light), Some(full_color(light)));
            assert_eq!(bolt_color(&dev(80, false, false), light), None);
            let estimated = DeviceStatus { charging_estimated: true, ..dev(80, false, false) };
            assert_eq!(bolt_color(&estimated, light), Some(charging_color(light)));
            assert_eq!(bolt_color(&DeviceStatus { percent: 100, ..estimated.clone() }, light), Some(full_color(light)));
            assert_eq!(bolt_color(&DeviceStatus { asleep: true, ..estimated }, light), None);
        }
    }

    #[test]
    fn red_only_at_or_below_the_chosen_level_and_never_while_charging() {
        let normal = rgb(1, 2, 3);
        assert_eq!(level_color(&dev(30, false, false), false, normal, 30), low_color(false));
        assert_eq!(level_color(&dev(31, false, false), false, normal, 30), normal);
        assert_eq!(level_color(&dev(10, true, false), false, normal, 30), charging_color(false));
        assert_eq!(level_color(&dev(50, false, false), false, normal, 50), low_color(false));
    }
}

// ---- menu icons --------------------------------------------------------------------------------

/// Country flags for the Language menu, drawn pixel by pixel (Windows has no flag glyphs: the
/// emoji flags show as two letters). A flag is a private-use character after `glyph::EARBUDS`.
const FLAG_BASE: u32 = 0xF0010;
use crate::i18n::FLAGS;

/// The menu icon standing for the flag of the language `code`.
pub fn flag_glyph(code: &str) -> Option<char> {
    FLAGS.iter().position(|(c, _)| c.eq_ignore_ascii_case(code)).and_then(|i| char::from_u32(FLAG_BASE + i as u32))
}

/// Colour (0xRRGGBB) of the flag of the language `code` at (u, v), both 0..1.
pub fn flag_color(code: &str, u: f32, v: f32) -> Option<u32> {
    let (_, country) = FLAGS.iter().find(|(c, _)| c.eq_ignore_ascii_case(code))?;
    Some(flag_rgb(country, u, v))
}

fn flag_index(g: Option<char>) -> Option<usize> {
    let i = (g? as u32).checked_sub(FLAG_BASE)? as usize;
    (i < FLAGS.len()).then_some(i)
}

/// Colour (0xRRGGBB) of the flag of `country` at (u, v), both 0..1 on a 3:2 flag.
fn flag_rgb(country: &str, u: f32, v: f32) -> u32 {
    let c = |r: u32, g: u32, b: u32| r << 16 | g << 8 | b;
    let (white, black) = (c(255, 255, 255), c(0, 0, 0));
    let (x, y) = (u * 1.5, v);
    let stripes = |t: f32, cols: &[(f32, u32)]| {
        let total: f32 = cols.iter().map(|k| k.0).sum();
        let mut at = 0.0;
        for (w, col) in cols {
            at += w / total;
            if t < at {
                return *col;
            }
        }
        cols[cols.len() - 1].1
    };
    let disc = |cx: f32, cy: f32, r: f32| (x - cx).powi(2) + (y - cy).powi(2) < r * r;
    // A five-point star pointing up.
    let star = |cx: f32, cy: f32, r: f32| {
        let (dx, dy) = (x - cx, y - cy);
        let d = (dx * dx + dy * dy).sqrt();
        if d > r {
            return false;
        }
        let sector = std::f32::consts::TAU / 5.0;
        let mut a = (dy.atan2(dx) + std::f32::consts::FRAC_PI_2).rem_euclid(sector);
        if a > sector / 2.0 {
            a = sector - a;
        }
        let ri = r * 0.382;
        let (ex, ey) = (ri * (sector / 2.0).cos() - r, ri * (sector / 2.0).sin());
        ex * (d * a.sin()) - ey * (d * a.cos() - r) >= 0.0
    };
    match country {
        "PL" => stripes(v, &[(1.0, white), (1.0, c(220, 20, 60))]),
        "DE" => stripes(v, &[(1.0, black), (1.0, c(221, 0, 0)), (1.0, c(255, 206, 0))]),
        "FR" => stripes(u, &[(1.0, c(0, 85, 164)), (1.0, white), (1.0, c(239, 65, 53))]),
        "IT" => stripes(u, &[(1.0, c(0, 146, 70)), (1.0, white), (1.0, c(206, 43, 55))]),
        "NL" => stripes(v, &[(1.0, c(174, 28, 40)), (1.0, white), (1.0, c(33, 70, 139))]),
        "RU" => stripes(v, &[(1.0, white), (1.0, c(0, 57, 166)), (1.0, c(213, 43, 30))]),
        "UA" => stripes(v, &[(1.0, c(0, 87, 183)), (1.0, c(255, 215, 0))]),
        "HU" => stripes(v, &[(1.0, c(205, 42, 62)), (1.0, white), (1.0, c(67, 111, 77))]),
        "RO" => stripes(u, &[(1.0, c(0, 43, 127)), (1.0, c(252, 209, 22)), (1.0, c(206, 17, 38))]),
        "ID" => stripes(v, &[(1.0, c(206, 17, 38)), (1.0, white)]),
        "ES" => stripes(v, &[(1.0, c(170, 21, 27)), (2.0, c(241, 191, 0)), (1.0, c(170, 21, 27))]),
        "TH" => stripes(v, &[(1.0, c(165, 25, 49)), (1.0, white), (2.0, c(45, 42, 74)), (1.0, white), (1.0, c(165, 25, 49))]),
        "SE" => {
            if (0.40..0.60).contains(&v) || (0.40..0.57).contains(&u) { c(254, 204, 2) } else { c(0, 106, 167) }
        }
        "CZ" => {
            if x < 0.75 * (1.0 - (2.0 * y - 1.0).abs()) { c(17, 69, 126) } else { stripes(v, &[(1.0, white), (1.0, c(215, 20, 26))]) }
        }
        "TR" => {
            if star(0.97, 0.5, 0.12) || (disc(0.6, 0.5, 0.25) && !disc(0.68, 0.5, 0.2)) { white } else { c(227, 10, 23) }
        }
        "VN" => if star(0.75, 0.52, 0.3) { c(255, 255, 0) } else { c(218, 37, 29) },
        "CN" => if star(0.3, 0.3, 0.2) { c(255, 222, 0) } else { c(222, 41, 16) },
        "TW" => {
            if x < 0.75 && y < 0.5 { if disc(0.375, 0.25, 0.13) { white } else { c(0, 0, 149) } } else { c(254, 0, 0) }
        }
        "JP" => if disc(0.75, 0.5, 0.3) { c(188, 0, 45) } else { white },
        "KR" => {
            if disc(0.75, 0.5, 0.25) { if y < 0.5 { c(205, 46, 58) } else { c(0, 71, 160) } } else { white }
        }
        "BD" => if disc(0.68, 0.5, 0.3) { c(244, 42, 65) } else { c(0, 106, 78) },
        "BR" => {
            if disc(0.75, 0.5, 0.2) { c(0, 39, 118) } else if (x - 0.75).abs() / 0.65 + (y - 0.5).abs() / 0.43 < 1.0 { c(254, 223, 0) } else { c(0, 155, 58) }
        }
        "GB" => {
            let (d1, d2) = (0.832 * (v - u).abs(), 0.832 * (u + v - 1.0).abs());
            let (cx, cy) = ((u - 0.5).abs() * 1.5, (v - 0.5).abs());
            if cx < 0.09 || cy < 0.09 {
                c(200, 16, 46)
            } else if cx < 0.16 || cy < 0.16 {
                white
            } else if d1.min(d2) < 0.045 {
                c(200, 16, 46)
            } else if d1.min(d2) < 0.1 {
                white
            } else {
                c(1, 33, 105)
            }
        }
        _ => c(128, 128, 128),
    }
}

/// Segoe Fluent Icons code points used in the menus (one icon set, the one Windows 11 uses).
pub mod glyph {
    /// Menu rows with one of these icons are drawn red: removing, or putting back.
    pub const DANGER: [char; 2] = ['\u{E74D}', '\u{E7A7}'];
    /// Not a font glyph: stands for the drawn earbuds icon (crate::gui::earbuds_icon).
    pub const EARBUDS: char = '\u{F0000}';
    pub const DASHBOARD: char = '\u{F246}';
    /// Segoe MDL2 Assets (Windows 10) has no dashboard glyph: four tiles instead.
    pub const DASHBOARD_MDL2: char = '\u{E80A}';
    pub const HISTORY: char = '\u{E81C}';
    pub const STATISTICS: char = '\u{E9D2}';
    pub const RENAME: char = '\u{E8AC}';
    pub const RESET: char = '\u{E7A7}';
    pub const WARNING: char = '\u{E7BA}';
    pub const BELL: char = '\u{EA8F}';
    pub const REFRESH: char = '\u{E72C}';
    pub const SYNC: char = '\u{E895}';
    pub const SETTINGS: char = '\u{E713}';
    pub const MONITOR: char = '\u{E7F4}';
    pub const POWER: char = '\u{E7E8}';
    pub const DOWNLOAD: char = '\u{E896}';
    pub const MAIL: char = '\u{E715}';
    pub const EXIT: char = '\u{E8BB}';
    pub const INFO: char = '\u{E946}';
    pub const LANGUAGE: char = '\u{E774}';
    pub const VIEW: char = '\u{E890}';
    pub const LEFT: char = '\u{E76B}';
    pub const RIGHT: char = '\u{E76C}';
    pub const UP: char = '\u{E70E}';
    pub const DOWN: char = '\u{E70D}';
    pub const DELETE: char = '\u{E74D}';
    pub const CHECK: char = '\u{E73E}';
    pub const COLOR: char = '\u{E790}';
    pub const PIN: char = '\u{E718}';
    pub const LOCK: char = '\u{E72E}';
    pub const BOLT: char = '\u{E945}';
    pub const RING: char = '\u{EA3A}';
    pub const COPY: char = '\u{E8C8}';
    pub const WIFI: char = '\u{E701}';
    pub const PICTURE: char = '\u{E91B}';
    pub const SHRINK: char = '\u{E73F}';
    pub const CHIP: char = '\u{E950}';
    pub const SHIELD: char = '\u{EA18}';
    pub const TRAY: char = '\u{E90E}';
    pub const NO_BATTERY: char = '\u{E996}';
    pub const USB: char = '\u{E88E}';
    pub const SILENT: char = '\u{E74F}';
    pub const ADD: char = '\u{E710}';
    pub const FOLDER: char = '\u{E8B7}';
    pub const CHAT: char = '\u{E8BD}';
    pub const HEART: char = '\u{EB51}';
    pub const CLOCK: char = '\u{E823}';
    pub const TOUCH: char = '\u{E7C9}';
    pub const GLOW: char = '\u{E706}';
}

/// Whether Segoe Fluent Icons is installed (Windows 11); otherwise Segoe MDL2 Assets is used.
pub fn has_fluent_icons() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| unsafe {
        use windows::Win32::Graphics::Gdi::GetTextFaceW;
        let f = font(16, 400, "Segoe Fluent Icons");
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, HGDIOBJ(f.0));
        let mut face = [0u16; 64];
        GetTextFaceW(dc, Some(&mut face));
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(HGDIOBJ(f.0));
        util::from_wide(&face).eq_ignore_ascii_case("Segoe Fluent Icons")
    })
}

pub fn icon_font_face() -> &'static str {
    if has_fluent_icons() { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" }
}

/// A glyph as a 32-bit premultiplied bitmap of `size` px for a menu item (white on dark menus,
/// black on light ones). The caller deletes it after the menu closed.
pub fn glyph_bitmap(g: char, size: i32, dark: bool) -> Option<windows::Win32::Graphics::Gdi::HBITMAP> {
    if flag_index(Some(g)).is_some() {
        return None;
    }
    let g = if g == glyph::DASHBOARD && !has_fluent_icons() { glyph::DASHBOARD_MDL2 } else { g };
    unsafe {
        let dc = CreateCompatibleDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return None;
        };
        let f = font(size, 400, icon_font_face());
        let old_b = SelectObject(dc, HGDIOBJ(bmp.0));
        let old_f = SelectObject(dc, HGDIOBJ(f.0));
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (size * size) as usize);
        px.fill(0);
        if g == glyph::EARBUDS {
            let (r, gg, b) = if dark { (255, 255, 255) } else { (0, 0, 0) };
            let a = crate::gui::earbuds_icon(size, true, true);
            for (p, a) in px.iter_mut().zip(a) {
                *p = premul(r, gg, b, a);
            }
            SelectObject(dc, old_f);
            SelectObject(dc, old_b);
            let _ = DeleteObject(HGDIOBJ(f.0));
            let _ = DeleteDC(dc);
            return Some(bmp);
        }
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, rgb(255, 255, 255));
        let mut rc = RECT { left: 0, top: 0, right: size, bottom: size };
        draw_text(dc, &g.to_string(), &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        let _ = windows::Win32::Graphics::Gdi::GdiFlush();
        let (r, gg, b) = if dark { (255, 255, 255) } else { (0, 0, 0) };
        for p in px.iter_mut() {
            let a = (((*p & 0xFF) + ((*p >> 8) & 0xFF) + ((*p >> 16) & 0xFF)) / 3) as u8;
            *p = premul(r, gg, b, a);
        }
        SelectObject(dc, old_f);
        SelectObject(dc, old_b);
        let _ = DeleteObject(HGDIOBJ(f.0));
        let _ = DeleteDC(dc);
        Some(bmp)
    }
}

mod menu_reading;
#[cfg(test)]
mod menu_tests;
pub(crate) use menu_reading::MenuReading;

/// Icons of one popup menu and its submenus: set while building, deleted on drop (after
/// TrackPopupMenu returned).
pub struct MenuIcons {
    size: i32,
    dark: bool,
    bitmaps: Vec<windows::Win32::Graphics::Gdi::HBITMAP>,
    /// (menu, item, by position, glyph): the icons again, for ModernMenu.
    glyphs: Vec<(usize, u32, bool, char)>,
    // Popup IDs and disabled headers are not unique. Use their position within each HMENU.
    readings: std::collections::BTreeMap<(usize, u32), MenuReading>,
}

impl MenuIcons {
    pub fn new(owner: HWND, dark: bool) -> Self {
        use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
        use windows::Win32::UI::WindowsAndMessaging::SM_CXSMICON;
        let dpi = unsafe { GetDpiForWindow(owner) }.max(96);
        let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) }.max(16);
        MenuIcons { size, dark, bitmaps: Vec::new(), glyphs: Vec::new(), readings: Default::default() }
    }

    pub(crate) fn reading(&mut self, menu: windows::Win32::UI::WindowsAndMessaging::HMENU, pos: u32, reading: MenuReading) {
        self.readings.insert((menu.0 as usize, pos), reading);
    }

    /// Call after deleting a row: what was recorded by position moves up with the rows below it.
    pub fn row_deleted(&mut self, menu: windows::Win32::UI::WindowsAndMessaging::HMENU, pos: u32) {
        let m = menu.0 as usize;
        self.glyphs.retain(|(mm, item, by_pos, _)| !(*mm == m && *by_pos && *item == pos));
        for (_, item, ..) in self.glyphs.iter_mut().filter(|(mm, item, by_pos, _)| *mm == m && *by_pos && *item > pos) {
            *item -= 1;
        }
        self.readings.remove(&(m, pos));
        let below: Vec<u32> = self.readings.range((m, pos)..=(m, u32::MAX)).map(|(&(_, p), _)| p).collect();
        for p in below {
            if let Some(reading) = self.readings.remove(&(m, p)) {
                self.readings.insert((m, p - 1), reading);
            }
        }
    }

    /// Records icons for menu rows that will be drawn by ModernMenu.
    pub fn owner_drawn() -> Self {
        Self { size: 0, dark: false, bitmaps: Vec::new(), glyphs: Vec::new(), readings: Default::default() }
    }

    /// Gives menu item `item` (a command id, or a position when `by_pos`) the icon `g`.
    pub fn set(&mut self, menu: windows::Win32::UI::WindowsAndMessaging::HMENU, item: u32, by_pos: bool, g: char) {
        self.glyphs.push((menu.0 as usize, item, by_pos, g));
        if self.size == 0 {
            return;
        }
        use windows::Win32::UI::WindowsAndMessaging::{MENUITEMINFOW, MIIM_BITMAP, SetMenuItemInfoW};
        let Some(bmp) = glyph_bitmap(g, self.size, self.dark) else { return };
        let mii = MENUITEMINFOW { cbSize: size_of::<MENUITEMINFOW>() as u32, fMask: MIIM_BITMAP, hbmpItem: bmp, ..Default::default() };
        unsafe {
            let _ = SetMenuItemInfoW(menu, item, by_pos, &mii);
        }
        self.bitmaps.push(bmp);
    }

    /// The icon given to the item at `pos` (command id `id`) of `menu`.
    pub fn glyph_of(&self, menu: windows::Win32::UI::WindowsAndMessaging::HMENU, pos: u32, id: u32) -> Option<char> {
        let m = menu.0 as usize;
        self.glyphs.iter().rev().find(|(mm, item, by_pos, _)| *mm == m && if *by_pos { *item == pos } else { *item == id && id != 0 }).map(|g| g.3)
    }

    /// A checked item shows its check mark instead of its icon (no overlap in the gutter).
    pub fn check_or_icon(menu: windows::Win32::UI::WindowsAndMessaging::HMENU) {
        use windows::Win32::UI::WindowsAndMessaging::{MENUINFO, MIM_STYLE, MNS_CHECKORBMP, SetMenuInfo};
        let mi = MENUINFO { cbSize: size_of::<MENUINFO>() as u32, fMask: MIM_STYLE, dwStyle: MNS_CHECKORBMP, ..Default::default() };
        unsafe {
            let _ = SetMenuInfo(menu, &mi);
        }
    }
}

impl Drop for MenuIcons {
    fn drop(&mut self) {
        for b in self.bitmaps.drain(..) {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(b.0));
            }
        }
    }
}

// ---- Dashboard-themed popup menus -------------------------------------------------------------

/// What an owner-drawn menu item shows.
struct MenuItemData {
    menu: usize,
    text: String,
    reading: Option<MenuReading>,
    glyph: Option<char>,
    popup: bool,
    separator: bool,
    radio: bool,
}

/// Colours, sizes and fonts of the open menu (one menu is open at a time).
struct MenuStyle {
    owner: HWND,
    items: std::collections::BTreeMap<usize, MenuItemData>,
    s: f32,
    font: HFONT,
    icons: HFONT,
    chevron: HFONT,
    theme: crate::gui::Theme,
    dropdown_width: Option<i32>,
}

thread_local! {
    static MENU_STYLE: std::cell::RefCell<Option<MenuStyle>> = const { std::cell::RefCell::new(None) };
    static NEXT_MENU_ITEM: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A popup menu (and its submenus) drawn with the dashboard palette: taller rows,
/// Fluent icons, a rounded highlight, check marks in the icon column and a chevron for
/// submenus. Built over a normal menu, so keyboard use and submenus stay Windows' own. Keep it
/// until TrackPopupMenu returned; it frees its fonts and brush on drop.
pub struct ModernMenu {
    /// Rounds the corners of the menu windows (#32768) while this menu is open.
    hook: Option<windows::Win32::UI::WindowsAndMessaging::HHOOK>,
    brush: windows::Win32::Graphics::Gdi::HBRUSH,
}

#[derive(Default)]
pub struct MenuRefresh {
    pub changed: Vec<windows::Win32::UI::WindowsAndMessaging::HMENU>,
    pub deferred: bool,
}

impl ModernMenu {
    pub fn apply(menu: windows::Win32::UI::WindowsAndMessaging::HMENU, icons: &MenuIcons, owner: HWND, theme: crate::gui::Theme) -> Self {
        set_menu_theme(owner, theme.dark);
        Self::apply_style(menu, Some(icons), owner, theme, None, Self::scale(owner))
    }

    fn scale(owner: HWND) -> f32 {
        unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(owner) }.max(96) as f32 / 96.0
    }

    pub(crate) fn apply_dropdown(menu: windows::Win32::UI::WindowsAndMessaging::HMENU, owner: HWND, theme: crate::gui::Theme, width: i32) -> Self {
        Self::apply_style(menu, None, owner, theme, Some(width), Self::scale(owner))
    }

    fn apply_style(
        menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
        icons: Option<&MenuIcons>,
        owner: HWND,
        theme: crate::gui::Theme,
        dropdown_width: Option<i32>,
        s: f32,
    ) -> Self {
        use windows::Win32::Graphics::Gdi::{CLEARTYPE_QUALITY, CreateSolidBrush};
        use windows::Win32::UI::WindowsAndMessaging::{MENUINFO, MIM_APPLYTOSUBMENUS, MIM_BACKGROUND, SetMenuInfo};
        let px = |v: f32| (v * s).round() as i32;
        let face = crate::gui::text_face(false);
        let size = if dropdown_width.is_some() { 12.0 } else { 13.0 };
        let text_font = unsafe {
            CreateFontW(-px(size), 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, &HSTRING::from(face))
        };
        let style = MenuStyle {
            owner,
            items: std::collections::BTreeMap::new(),
            s,
            font: text_font,
            icons: font(px(14.0), 400, icon_font_face()),
            chevron: font(px(8.0), 400, icon_font_face()),
            theme,
            dropdown_width,
        };
        MENU_STYLE.with(|m| {
            if let Some(old) = m.borrow_mut().replace(style) {
                free_style(old);
            }
        });
        let brush = unsafe { CreateSolidBrush(theme.bg) };
        let mi = MENUINFO { cbSize: size_of::<MENUINFO>() as u32, fMask: MIM_BACKGROUND | MIM_APPLYTOSUBMENUS, hbrBack: brush, ..Default::default() };
        unsafe {
            let _ = SetMenuInfo(menu, &mi);
        }
        let hook = unsafe {
            windows::Win32::UI::WindowsAndMessaging::SetWindowsHookExW(
                windows::Win32::UI::WindowsAndMessaging::WH_CALLWNDPROC,
                Some(round_menu_windows),
                None,
                windows::Win32::System::Threading::GetCurrentThreadId(),
            )
            .ok()
        };
        Self::convert(menu, icons);
        ModernMenu { hook, brush }
    }

    /// Keeps the visible menu handles and updates their rows from a fresh menu tree.
    pub fn refresh(
        &self,
        menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
        fresh: windows::Win32::UI::WindowsAndMessaging::HMENU,
        icons: &MenuIcons,
        ancestors: &[windows::Win32::UI::WindowsAndMessaging::HMENU],
    ) -> windows::core::Result<MenuRefresh> {
        let mut result = MenuRefresh::default();
        self.refresh_rows(menu, fresh, icons, ancestors, &mut result)?;
        Ok(result)
    }

    fn refresh_rows(
        &self,
        menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
        fresh: windows::Win32::UI::WindowsAndMessaging::HMENU,
        icons: &MenuIcons,
        ancestors: &[windows::Win32::UI::WindowsAndMessaging::HMENU],
        result: &mut MenuRefresh,
    ) -> windows::core::Result<()> {
        use windows::Win32::UI::WindowsAndMessaging::*;
        // Windows can dismiss an open child during layout changes to its parent.
        let defer_layout = ancestors.contains(&menu);
        unsafe {
            let old_count = GetMenuItemCount(Some(menu)).max(0) as u32;
            let new_count = GetMenuItemCount(Some(fresh)).max(0) as u32;
            let mut prefix = 0;
            let mut redraw = false;
            while prefix < old_count.min(new_count) {
                let mut old = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_ID | MIIM_FTYPE | MIIM_STATE | MIIM_DATA | MIIM_SUBMENU,
                    ..Default::default()
                };
                GetMenuItemInfoW(menu, prefix, true, &mut old)?;
                let mut buffer = [0u16; 512];
                let mut new = Self::menu_row(fresh, prefix, &mut buffer)?;
                let both_popups = !old.hSubMenu.0.is_null() && !new.hSubMenu.0.is_null();
                if old.hSubMenu.0.is_null() != new.hSubMenu.0.is_null()
                    || (old.fType.0 & MFT_SEPARATOR.0) != (new.fType.0 & MFT_SEPARATOR.0)
                    || (!both_popups && old.wID != new.wID)
                {
                    break;
                }
                let raw = util::from_wide(&buffer[..(new.cch as usize).min(buffer.len())]);
                let (text, reading) = Self::drawn_row(Some(icons), fresh, prefix, raw);
                let glyph = icons.glyph_of(fresh, prefix, new.wID);
                let (text_changed, glyph_changed) = MENU_STYLE.with(|style| {
                    let mut style = style.borrow_mut();
                    let Some(item) = style.as_mut().and_then(|s| s.items.get_mut(&old.dwItemData)) else {
                        return (false, false);
                    };
                    // The value column takes part in the layout just as the label does.
                    let text_changed = item.text != text || item.reading != reading;
                    let glyph_changed = item.glyph != glyph;
                    if !defer_layout {
                        item.text = text;
                        item.reading = reading;
                    }
                    item.glyph = glyph;
                    item.radio = new.fType.0 & MFT_RADIOCHECK.0 != 0;
                    (text_changed, glyph_changed)
                });
                new.fMask = MENU_ITEM_MASK(0);
                new.fType |= MFT_OWNERDRAW;
                if old.fType != new.fType {
                    new.fMask |= MIIM_FTYPE;
                }
                new.fState.0 |= old.fState.0 & MFS_HILITE.0;
                if old.fState != new.fState {
                    new.fMask |= MIIM_STATE;
                }
                if text_changed {
                    if defer_layout {
                        result.deferred = true;
                    } else {
                        new.fMask |= MIIM_STRING;
                    }
                }
                if new.fMask.0 != 0 {
                    SetMenuItemInfoW(menu, prefix, true, &new)?;
                    redraw = true;
                }
                redraw |= glyph_changed;
                if both_popups {
                    self.refresh_rows(old.hSubMenu, new.hSubMenu, icons, ancestors, result)?;
                }
                prefix += 1;
            }

            if defer_layout {
                result.deferred |= prefix != old_count || prefix != new_count;
                if redraw {
                    result.changed.push(menu);
                }
                return Ok(());
            }
            // In-place layout recalculation keeps the existing window and its ancestor menus.
            // Replace only the suffix so the active row and preceding submenus keep their handles.
            for index in (prefix..old_count).rev() {
                Self::forget_row(menu, index);
                DeleteMenu(menu, index, MF_BYPOSITION)?;
                redraw = true;
            }
            for index in (prefix..new_count).rev() {
                let mut buffer = [0u16; 512];
                let mut row = Self::menu_row(fresh, index, &mut buffer)?;
                let child = row.hSubMenu;
                if !child.0.is_null() {
                    let mi = MENUINFO { cbSize: size_of::<MENUINFO>() as u32, fMask: MIM_BACKGROUND | MIM_APPLYTOSUBMENUS, hbrBack: self.brush, ..Default::default() };
                    SetMenuInfo(child, &mi)?;
                    Self::convert(child, Some(icons));
                }
                let raw = util::from_wide(&buffer[..(row.cch as usize).min(buffer.len())]);
                let (text, reading) = Self::drawn_row(Some(icons), fresh, index, raw);
                let glyph = icons.glyph_of(fresh, index, row.wID);
                row.dwItemData = Self::register_row(menu, &row, text, reading, glyph);
                row.fType |= MFT_OWNERDRAW;
                row.fMask |= MIIM_DATA;
                InsertMenuItemW(menu, prefix, true, &row)?;
                // RemoveMenu transfers submenu ownership without destroying the submenu.
                if let Err(error) = RemoveMenu(fresh, index, MF_BYPOSITION) {
                    let _ = RemoveMenu(menu, prefix, MF_BYPOSITION);
                    return Err(error);
                }
                redraw = true;
            }
            if redraw {
                result.changed.push(menu);
            }
        }
        Ok(())
    }

    pub fn menu_row(
        menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
        pos: u32,
        buffer: &mut [u16],
    ) -> windows::core::Result<windows::Win32::UI::WindowsAndMessaging::MENUITEMINFOW> {
        use windows::Win32::UI::WindowsAndMessaging::*;
        let mut row = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_ID | MIIM_FTYPE | MIIM_STATE | MIIM_STRING | MIIM_SUBMENU,
            dwTypeData: windows::core::PWSTR(buffer.as_mut_ptr()),
            cch: buffer.len() as u32 - 1,
            ..Default::default()
        };
        unsafe { GetMenuItemInfoW(menu, pos, true, &mut row)?; }
        Ok(row)
    }

    fn forget_row(menu: windows::Win32::UI::WindowsAndMessaging::HMENU, pos: u32) {
        use windows::Win32::UI::WindowsAndMessaging::*;
        let mut row = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_DATA | MIIM_SUBMENU,
            ..Default::default()
        };
        if unsafe { GetMenuItemInfoW(menu, pos, true, &mut row) }.is_ok() {
            MENU_STYLE.with(|style| {
                if let Some(s) = style.borrow_mut().as_mut() {
                    s.items.remove(&row.dwItemData);
                }
            });
            if !row.hSubMenu.0.is_null() {
                for index in 0..unsafe { GetMenuItemCount(Some(row.hSubMenu)) }.max(0) as u32 {
                    Self::forget_row(row.hSubMenu, index);
                }
            }
        }
    }

    /// What a row draws: its own text, or the device's name with its reading in a column beside
    /// it. The text in the native menu stays whole, for choosing a row by its first letter.
    fn drawn_row(
        icons: Option<&MenuIcons>,
        menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
        pos: u32,
        raw: String,
    ) -> (String, Option<MenuReading>) {
        let reading = icons.and_then(|i| i.readings.get(&(menu.0 as usize, pos))).cloned();
        (reading.as_ref().map_or(raw, |r| r.name.clone()), reading)
    }

    fn register_row(
        menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
        row: &windows::Win32::UI::WindowsAndMessaging::MENUITEMINFOW,
        text: String,
        reading: Option<MenuReading>,
        glyph: Option<char>,
    ) -> usize {
        use windows::Win32::UI::WindowsAndMessaging::*;
        let id = NEXT_MENU_ITEM.with(|next| {
            let id = next.get().checked_add(1).expect("menu item IDs exhausted");
            next.set(id);
            id
        });
        let data = MenuItemData {
            menu: menu.0 as usize,
            text,
            reading,
            glyph,
            popup: !row.hSubMenu.0.is_null(),
            separator: row.fType.0 & MFT_SEPARATOR.0 != 0,
            radio: row.fType.0 & MFT_RADIOCHECK.0 != 0,
        };
        MENU_STYLE.with(|style| {
            if let Some(style) = style.borrow_mut().as_mut() {
                style.items.insert(id, data);
            }
        });
        id
    }

    fn convert(menu: windows::Win32::UI::WindowsAndMessaging::HMENU, icons: Option<&MenuIcons>) {
        use windows::Win32::UI::WindowsAndMessaging::*;
        let n = unsafe { GetMenuItemCount(Some(menu)) };
        for pos in 0..n.max(0) as u32 {
            let mut buf = [0u16; 512];
            let Ok(mii) = Self::menu_row(menu, pos, &mut buf) else { continue };
            let raw = util::from_wide(&buf[..(mii.cch as usize).min(buf.len())]);
            let (text, reading) = Self::drawn_row(icons, menu, pos, raw);
            let glyph = icons.and_then(|icons| icons.glyph_of(menu, pos, mii.wID));
            let id = Self::register_row(menu, &mii, text, reading, glyph);
            let set = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_DATA | MIIM_BITMAP,
                fType: MENU_ITEM_TYPE(mii.fType.0 | MFT_OWNERDRAW.0),
                dwItemData: id,
                hbmpItem: windows::Win32::Graphics::Gdi::HBITMAP::default(),
                ..Default::default()
            };
            unsafe {
                let _ = SetMenuItemInfoW(menu, pos, true, &set);
            }
            if !mii.hSubMenu.0.is_null() {
                Self::convert(mii.hSubMenu, icons);
            }
        }
    }
}

/// WH_CALLWNDPROC hook: a menu window being created gets Windows 11's rounded corners.
unsafe extern "system" fn round_menu_windows(code: i32, wp: WPARAM, lp: LPARAM) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{CWPSTRUCT, CallNextHookEx, GetClassNameW, HHOOK, WM_CREATE};
    unsafe {
        if code >= 0 {
            let m = &*(lp.0 as *const CWPSTRUCT);
            if m.message == WM_CREATE {
                let mut class = [0u16; 16];
                let n = GetClassNameW(m.hwnd, &mut class) as usize;
                if &class[..n] == "#32768".encode_utf16().collect::<Vec<u16>>().as_slice() {
                    let round: i32 = 2; // DWMWCP_ROUND
                    let _ = windows::Win32::Graphics::Dwm::DwmSetWindowAttribute(
                        m.hwnd,
                        windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(33),
                        &round as *const i32 as *const c_void,
                        4,
                    );
                }
            }
        }
        CallNextHookEx(Some(HHOOK::default()), code, wp, lp)
    }
}

fn free_style(st: MenuStyle) {
    unsafe {
        for f in [st.font, st.icons, st.chevron] {
            let _ = DeleteObject(HGDIOBJ(f.0));
        }
    }
}

impl Drop for ModernMenu {
    fn drop(&mut self) {
        if let Some(h) = self.hook.take() {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::UnhookWindowsHookEx(h);
            }
        }
        MENU_STYLE.with(|m| {
            if let Some(st) = m.borrow_mut().take() {
                free_style(st);
            }
        });
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.brush.0));
        }
    }
}

/// Whether this is the owner of the active owner-drawn menu.
pub fn owns_modern_menu(owner: HWND) -> bool {
    MENU_STYLE.with(|m| m.borrow().as_ref().is_some_and(|style| style.owner == owner))
}

/// Handles synchronous, same-thread owner-draw notifications delivered by Win32.
///
/// # Safety
/// After the context checks, Win32 must supply an initialized structure for the callback.
pub unsafe fn handle_modern_menu_message(owner: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
    use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODT_MENU};
    use windows::Win32::UI::WindowsAndMessaging::{ISMEX_NOSEND, InSendMessageEx, WM_DRAWITEM, WM_MEASUREITEM};
    if wp.0 != 0 || lp.0 == 0 || !owns_modern_menu(owner) || unsafe { InSendMessageEx(None) } != ISMEX_NOSEND {
        return false;
    }
    match msg {
        WM_MEASUREITEM => {
            let ptr = lp.0 as *mut MEASUREITEMSTRUCT;
            if !ptr.is_aligned() {
                return false;
            }
            let data = unsafe { &mut *ptr };
            if data.CtlType != ODT_MENU {
                return false;
            }
            let Some((width, height)) = measure_menu_item(owner, data.itemData) else { return false };
            data.itemWidth = width;
            data.itemHeight = height;
            true
        }
        WM_DRAWITEM => {
            let ptr = lp.0 as *const DRAWITEMSTRUCT;
            ptr.is_aligned() && draw_menu_item(owner, unsafe { &*ptr }, 1.0)
        }
        _ => false,
    }
}

fn menu_item_size(
    items: &std::collections::BTreeMap<usize, MenuItemData>,
    id: usize,
    scale: f32,
    dropdown_width: Option<i32>,
    mut text_width: impl FnMut(&str) -> (i32, i32),
) -> Option<(u32, u32)> {
    let item = items.get(&id)?;
    let px = |v: f32| (v * scale).round() as i32;
    if item.separator {
        return Some((px(16.0) as u32, px(7.0) as u32));
    }
    let (width, check) = text_width(&item.text);
    // Windows adds the check-mark column itself.
    let width = if let Some(anchor_width) = dropdown_width {
        (width + px(38.0)).max(anchor_width) - check
    } else {
        let content = if let Some(reading) = &item.reading {
            let column = reading.width(scale, text_width(&reading.value).0);
            width.min(px(220.0)) + px(16.0) + column
        } else {
            width
        };
        (px(34.0) + content + px(30.0) - check).max(px(120.0))
    };
    let height = if dropdown_width.is_some() { 24.0 } else { 32.0 };
    Some((width.max(1) as u32, px(height) as u32))
}

#[cfg(test)]
#[test]
fn menu_measurement_requires_a_registered_item() {
    let item = MenuItemData { menu: 1, reading: None, text: "Settings".into(), glyph: None, popup: false, separator: false, radio: false };
    let separator = MenuItemData { menu: 1, reading: None, text: String::new(), glyph: None, popup: false, separator: true, radio: false };
    let items = std::collections::BTreeMap::from([(10, item), (20, separator)]);
    assert_eq!(menu_item_size(&items, 30, 1.0, None, |_| panic!("unknown item")), None);
    assert_eq!(menu_item_size(&items, 20, 1.5, None, |_| panic!("separator has no text")), Some((24, 11)));
    assert_eq!(
        menu_item_size(&items, 10, 1.0, None, |text| {
            assert_eq!(text, "Settings");
            (80, 16)
        }),
        Some((128, 32)),
    );
    assert_eq!(menu_item_size(&items, 10, 1.0, Some(104), |_| (42, 16)), Some((88, 24)));
    assert_eq!(menu_item_size(&items, 10, 1.0, Some(104), |_| (90, 16)), Some((112, 24)));
}

#[cfg(test)]
#[test]
fn dropdown_uses_panel_colors_and_draws_the_selected_dot_on_the_right() {
    use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_CHECKED, ODT_MENU};
    use windows::Win32::UI::WindowsAndMessaging::{AppendMenuW, CreatePopupMenu, DestroyMenu, GetMenuItemInfoW, MENUITEMINFOW, MF_STRING, MIIM_DATA};

    for theme in [crate::gui::Theme::dark(), crate::gui::Theme::light()] {
        let owner = HWND::default();
        let menu = unsafe { CreatePopupMenu() }.unwrap();
        unsafe { AppendMenuW(menu, MF_STRING, 1, &HSTRING::from("2 min")) }.unwrap();
        let dropdown = ModernMenu::apply_dropdown(menu, owner, theme, 104);
        let mut item = MENUITEMINFOW { cbSize: size_of::<MENUITEMINFOW>() as u32, fMask: MIIM_DATA, ..Default::default() };
        unsafe { GetMenuItemInfoW(menu, 1, false, &mut item) }.unwrap();
        let mut plain = crate::gui::Buffer::new(104, 24).unwrap();
        let mut selected = crate::gui::Buffer::new(104, 24).unwrap();
        let mut draw = DRAWITEMSTRUCT {
            CtlType: ODT_MENU,
            hwndItem: HWND(menu.0),
            hDC: plain.dc,
            rcItem: crate::gui::rect(0, 0, 104, 24),
            itemData: item.dwItemData,
            ..Default::default()
        };
        assert!(draw_menu_item(owner, &draw, 1.0));
        draw.hDC = selected.dc;
        draw.itemState = ODS_CHECKED;
        assert!(draw_menu_item(owner, &draw, 1.0));
        unsafe { let _ = windows::Win32::Graphics::Gdi::GdiFlush(); }
        let (r, g, b) = split(theme.bg);
        assert_eq!(plain.px()[0] & 0xFFFFFF, u32::from_be_bytes([0, r, g, b]));
        let changed: Vec<_> = plain.px().iter().zip(selected.px()).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i % 104).collect();
        assert!(!changed.is_empty());
        assert!(changed.iter().all(|x| (79..95).contains(x)));
        unsafe { DestroyMenu(menu) }.unwrap();
        drop(dropdown);
    }
}

#[cfg(test)]
#[test]
fn live_menu_keeps_open_children_and_defers_their_parents_layout() {
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;
    unsafe {
        let menu = CreatePopupMenu().unwrap();
        let child = CreatePopupMenu().unwrap();
        AppendMenuW(child, MF_STRING, 1, w!("Detailed")).unwrap();
        AppendMenuW(menu, MF_POPUP, child.0 as usize, w!("On hover")).unwrap();

        let fresh = CreatePopupMenu().unwrap();
        let fresh_child = CreatePopupMenu().unwrap();
        let close = CreatePopupMenu().unwrap();
        AppendMenuW(fresh_child, MF_STRING | MF_CHECKED, 1, w!("Detailed")).unwrap();
        AppendMenuW(fresh, MF_POPUP | MF_CHECKED, fresh_child.0 as usize, w!("On hover")).unwrap();
        AppendMenuW(close, MF_STRING, 2, w!("When the mouse leaves")).unwrap();
        AppendMenuW(fresh, MF_POPUP, close.0 as usize, w!("Close the card")).unwrap();

        let icons = MenuIcons::owner_drawn();
        let modern = ModernMenu::apply(menu, &icons, HWND::default(), crate::gui::Theme::onyx());
        let result = modern.refresh(menu, fresh, &icons, &[menu]).unwrap();
        assert!(result.deferred);
        assert_eq!(GetSubMenu(menu, 0), child);
        assert_eq!(GetMenuItemCount(Some(menu)), 1);
        assert_eq!(GetMenuState(child, 1, MF_BYCOMMAND) & MF_CHECKED.0, MF_CHECKED.0);

        let result = modern.refresh(menu, fresh, &icons, &[]).unwrap();
        assert!(!result.deferred);
        DestroyMenu(fresh).unwrap();
        assert_eq!(GetSubMenu(menu, 0), child);
        assert_eq!(GetMenuItemCount(Some(menu)), 2);
        assert_eq!(GetSubMenu(menu, 1), close);
        assert_eq!(GetMenuItemID(close, 0), 2);
        drop(modern);
        DestroyMenu(menu).unwrap();
    }
}

/// Measures an item registered on the active owner-drawn menu.
///
/// ```compile_fail,E0308
/// use batteryhub::ui::measure_menu_item;
/// use windows::Win32::Foundation::{HWND, LPARAM};
/// measure_menu_item(HWND::default(), LPARAM(0));
/// ```
pub fn measure_menu_item(owner: HWND, id: usize) -> Option<(u32, u32)> {
    MENU_STYLE.with(|m| {
        let m = m.borrow();
        let style = m.as_ref().filter(|style| style.owner == owner)?;
        menu_item_size(&style.items, id, style.s, style.dropdown_width, |text| unsafe {
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, HGDIOBJ(style.font.0));
            let width = text_width(dc, text);
            SelectObject(dc, old);
            let _ = DeleteDC(dc);
            let check = windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_CXMENUCHECK);
            (width, check)
        })
    })
}

/// Draws an item registered on the active owner-drawn menu.
pub fn draw_menu_item(owner: HWND, dis: &windows::Win32::UI::Controls::DRAWITEMSTRUCT, check_opacity: f32) -> bool {
    use windows::Win32::Graphics::Gdi::{BitBlt, ExcludeClipRect, SRCCOPY};
    use windows::Win32::UI::Controls::{ODS_CHECKED, ODS_DISABLED, ODS_GRAYED, ODS_SELECTED, ODT_MENU};
    if dis.CtlType != ODT_MENU || dis.hDC.is_invalid() {
        return false;
    }
    MENU_STYLE.with(|m| {
        let m = m.borrow();
        let Some(st) = m.as_ref().filter(|style| style.owner == owner) else { return false };
        let Some(item) = st.items.get(&dis.itemData).filter(|item| item.menu == dis.hwndItem.0 as usize) else { return false };
        let px = |v: f32| (v * st.s).round() as i32;
        let rc = dis.rcItem;
        let (Some(w), Some(h)) = (rc.right.checked_sub(rc.left), rc.bottom.checked_sub(rc.top)) else { return false };
        if w <= 0 || h <= 0 {
            return true;
        }
        let disabled = dis.itemState.0 & (ODS_DISABLED.0 | ODS_GRAYED.0) != 0;
        let selected = dis.itemState.0 & ODS_SELECTED.0 != 0 && !disabled && !item.separator;
        let checked = dis.itemState.0 & ODS_CHECKED.0 != 0;
        let Some(mut buffer) = crate::gui::Buffer::new(w, h) else { return false };
        let dc = buffer.dc;
        let t = st.theme;
        let dropdown = st.dropdown_width.is_some();
        buffer.clear(t.bg);
        if item.separator {
            let inset = px(if dropdown { 1.0 } else { 12.0 });
            buffer.fill(inset, h / 2, w - inset * 2, 1, t.stroke);
        } else if selected {
            let (x, y) = (px(4.0), px(1.0));
            let radius = if dropdown { 4.0 } else { 6.0 };
            buffer.rrect(x as f32, y as f32, (w - 2 * x) as f32, (h - 2 * y) as f32, radius * st.s, t.button_hover, 1.0);
        }
        unsafe {
            if !item.separator {
                SetBkMode(dc, TRANSPARENT);
                // What takes something away or puts it back where it came from is red.
                let danger = !disabled && item.glyph.is_some_and(|g| glyph::DANGER.contains(&g));
                let fg = if disabled { t.faint } else if danger { crate::gui::colour(0xE5484D) } else { t.text };
                let radio = item.radio || dropdown;
                let mark = if checked { Some(if radio { '•' } else { glyph::CHECK }) } else { item.glyph };
                let n = px(16.0);
                if checked && radio && !dropdown {
                    buffer.circle(px(17.0) as f32, h as f32 / 2.0, 3.0 * st.s, if disabled { fg } else { t.accent }, 1.0);
                } else if let Some(i) = flag_index(mark) {
                    let (fw, fh) = (px(16.0), px(11.0));
                    let (x0, y0) = (px(9.0), (h - fh) / 2);
                    let pix = buffer.px();
                    for fy in 0..fh {
                        for fx in 0..fw {
                            let (x, y) = (x0 + fx, y0 + fy);
                            if x >= 0 && x < w && y >= 0 && y < h {
                                pix[(y * w + x) as usize] = flag_rgb(FLAGS[i].1, (fx as f32 + 0.5) / fw as f32, (fy as f32 + 0.5) / fh as f32);
                            }
                        }
                    }
                } else if mark == Some(glyph::EARBUDS) {
                    buffer.mask(px(9.0), (h - n) / 2, n, &crate::gui::earbuds_icon(n, true, true), fg);
                } else if let Some(g) = mark {
                    let g = if g == glyph::DASHBOARD && !has_fluent_icons() { glyph::DASHBOARD_MDL2 } else { g };
                    let color = if checked && !disabled && !dropdown { t.accent } else { fg };
                    let color = if checked && !radio && check_opacity < 1.0 {
                        crate::gui::mix(if selected { t.button_hover } else { t.bg }, color, check_opacity)
                    } else {
                        color
                    };
                    let font = if checked && radio { st.font } else { st.icons };
                    let left = if dropdown { w - px(25.0) } else { px(9.0) };
                    let r = RECT { left, top: 0, right: left + px(16.0), bottom: h };
                    buffer.text(&g.to_string(), font, color, r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                }
                let right = if let Some(reading) = &item.reading {
                    // TrackPopupMenu can give us one pixel less than SM_CXMENUCHECK predicts.
                    // Let the label use 2 px of the measured 16 px gap before adding an ellipsis.
                    reading.draw(&mut buffer, st, w - px(30.0), disabled) - px(14.0)
                } else {
                    w - px(22.0)
                };
                let left = if dropdown { px(10.0) } else { px(34.0) };
                if right > left {
                    let r = RECT { left, top: 0, right, bottom: h };
                    buffer.text(&item.text, st.font, fg, r, DT_VCENTER | DT_SINGLELINE | windows::Win32::Graphics::Gdi::DT_END_ELLIPSIS);
                }
                if item.popup {
                    let color = if disabled || dropdown || !t.dark { fg } else { t.dim };
                    let r = RECT { left: w - px(22.0), top: 0, right: w - px(9.0), bottom: h };
                    buffer.text(&glyph::RIGHT.to_string(), st.chevron, color, r, windows::Win32::Graphics::Gdi::DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
                }
            }
            let _ = windows::Win32::Graphics::Gdi::GdiFlush();
            let _ = BitBlt(dis.hDC, rc.left, rc.top, w, h, Some(dc), 0, 0, SRCCOPY);
            // Keeps Windows from drawing its own submenu arrow over ours.
            ExcludeClipRect(dis.hDC, rc.left, rc.top, rc.right, rc.bottom);
        }
        true
    })
}

#[cfg(test)]
mod flag_tests {
    use super::*;

    #[test]
    fn every_built_in_language_has_a_flag_with_more_than_one_colour() {
        for (code, country) in FLAGS {
            assert_eq!(flag_index(flag_glyph(code)).map(|i| FLAGS[i].1), Some(country));
            let colours: std::collections::HashSet<u32> = (0..11).flat_map(|y| (0..16).map(move |x| flag_rgb(country, (x as f32 + 0.5) / 16.0, (y as f32 + 0.5) / 11.0))).collect();
            assert!(colours.len() >= 2, "{country}");
        }
        assert_eq!(flag_glyph("xx"), None);
    }
}
