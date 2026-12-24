//! Device dashboard: one window per device with its level, charging state, connection, the
//! battery history of the last 7 days (charts with charging marked), charge / discharge sessions
//! and statistics. Opened from the device's right-click menu.
//!
//! It runs as its own short-lived process (`batteryhub-taskbar.exe --dashboard <tab> <device>`),
//! so the taskbar program keeps its small footprint and gets back nothing to free when it closes.
//! It reads the history file; the taskbar program sends it fresh readings (WM_COPYDATA) and tells
//! it when the history file was written. Painting happens only when something changed, the
//! timer runs only while an animation runs, and the hover crosshair redraws just the chart.
#[path = "actions.rs"]
mod actions;
#[path = "app_settings.rs"]
mod app_settings;
#[path = "preferences.rs"]
pub mod preferences;
#[path = "widget_overview.rs"]
pub mod widget_overview;
#[path = "addons_page.rs"]
mod addons_page;
#[path = "battery_panel.rs"]
mod battery_panel;
#[path = "charts.rs"]
mod charts;
#[path = "choices.rs"]
mod choices;
#[path = "controls.rs"]
mod controls;
#[path = "device_tiles.rs"]
mod device_tiles;
#[path = "focus.rs"]
mod focus;
#[path = "headphones.rs"]
mod headphones;
#[path = "history_panel.rs"]
mod history_panel;
#[path = "keyboard.rs"]
mod keyboard;
#[path = "lab.rs"]
mod lab;
#[path = "keys.rs"]
mod keys;
#[path = "motion.rs"]
mod motion;
#[path = "sleep_slider.rs"]
mod sleep_slider;
#[path = "tuning.rs"]
mod tuning;
#[path = "mouse_panel.rs"]
mod mouse_panel;
#[path = "wave75.rs"]
mod wave75;

pub(crate) fn keyboard_configurable(status: &DeviceStatus) -> bool {
    !keyboard::tools(&status.key) && keyboard::supported(status)
}

pub fn run_keyboard() {
    let d = DeviceStatus { name: tr("Keyboard"), kind: DeviceKind::Keyboard, key: keyboard::TOOLS.into(), ..Default::default() };
    run_standalone(&["3".into(), encode_status(&d, &d.name)]);
}

use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::c_void;
use std::fmt::Write as _;
use std::path::Path;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{EM_LIMITTEXT, EM_SETSEL};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, GetKeyState, IsWindowEnabled, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::device::{AWAITING_REPORT_LABEL, DeviceKind, DeviceStatus, DpiState};
use crate::drivers::razer::{DpiDashboardChange, DpiLimits, DpiMode, DpiOptions, LEGACY_DPI_RANGE, LiftOffMode, LiftOffWriteFailure, MAX_DPI_STAGES, MouseProfile, VIPER_V2_PRO_RECEIVER, valid_auto_sleep_timeout, valid_low_battery_threshold, viper_v2_pro_other_connection};
use crate::drivers::mouse::mouse_profile;
use crate::gui::{self, Buffer, Face, Fonts, Hits, Theme, Tween, rect};
use crate::history::{self, Point};
use crate::i18n::{n_, tr, trf};
use crate::stats::{self, Stats, fmt_hours, fmt_rate};

pub const CLASS: PCWSTR = w!("BatteryHub.Dashboard");
/// Posted by the taskbar program: the history file was written (read it again).
pub const WM_DASH_RELOAD: u32 = WM_APP + 30;
/// Posted by the taskbar program: show tab `wparam` and come to the front.
pub const WM_DASH_TAB: u32 = WM_APP + 31;
/// The numbers from here on are the add-ons' settings pages (`addons_page::tab_of`).
pub const ADDON_TABS: usize = 200;
/// Completes a dashboard DPI write (ticket in wparam, success in lparam).
pub const WM_DASH_DPI_WRITE_DONE: u32 = WM_APP + 32;
/// Multiple stages were requested, but this mouse has no previous table saved.
pub const DPI_WRITE_NEEDS_STAGE: isize = 2;
/// Completes a polling rate request (ticket in wparam, confirmed Hz or zero in lparam).
pub const WM_DASH_POLLING_RATE_DONE: u32 = WM_APP + 35;
const WM_SEND_MOUSE_SETTING_REQUEST: u32 = WM_APP + 36;
pub const WM_DASH_LIFT_OFF_DONE: u32 = WM_APP + 37;
const WM_DASH_AUTO_SLEEP_DONE: u32 = WM_APP + 38;
const WM_DASH_LOW_BATTERY_THRESHOLD_DONE: u32 = WM_APP + 39;
const WM_DASH_LIFT_OFF_PAIR_DONE: u32 = WM_APP + 40;
const WM_DASH_HOST_CONTROL_DONE: u32 = WM_APP + 41;
/// From another dashboard: the app settings were changed there.
const WM_DASH_LOOK: u32 = WM_APP + 42;
/// Something unfolded in the panel: the window may have to become higher.
const WM_DASH_ROOM: u32 = WM_APP + 43;
/// Sends the request of the headphones tab (ticket in wparam), outside of any borrow of the window.
const WM_DASH_SOUND_SEND: u32 = WM_APP + 44;
/// Completes a request of the headphones tab (ticket in wparam, a packed Reply in lparam).
pub const WM_DASH_SOUND_DONE: u32 = WM_APP + 45;
/// A Sony pair is in another mode (fnv1a of its key | 1 in wparam, a packed Reply in lparam).
const WM_DASH_SOUND_SEEN: u32 = WM_APP + 46;
/// A standalone window read the charge (percent in wparam, charging in lparam).
const WM_DASH_SOUND_CHARGE: u32 = WM_APP + 47;
/// From a thread of this window's: what it fetched is there. InvalidateRect alone would only put the
/// last picture on screen again.
const WM_DASH_REDRAW: u32 = WM_APP + 48;
const COPY_STATUSES: usize = 1;
/// To the taskbar program: delete the measurements of the device whose key is the data.
pub const COPY_RESET: usize = 2;
/// To the taskbar program: a dashboard opened, send it every device now.
pub const COPY_HELLO: usize = 3;
/// To the taskbar program: forget the (disconnected) device whose key is the data: its
/// measurements, settings and entry.
pub const COPY_DELETE: usize = 4;
/// Explicit acknowledgement of deletion. Older taskbar builds returned 1 even when refusing it.
pub const COPY_DELETED: usize = 2;
/// To the taskbar program: remove the device's custom icon and use the built-in one again.
pub const COPY_RESET_ICON: usize = 5;
/// To the taskbar program: the selected DPI stage token followed by the device key.
pub const COPY_DPI_STAGE: usize = 6;
/// To the taskbar program: a DPI stage token, a little-endian value, and the device key.
pub const COPY_DPI_VALUE: usize = 7;
/// To the taskbar: a ticket, old stage count, operation, token, DPI value, and device key.
pub const COPY_DPI_WRITE: usize = 9;
pub const COPY_DPI_WRITE_STARTED: usize = 2;
/// To the taskbar: setting, ticket, USB IDs, requested value (zero for a read), and device key.
pub const COPY_MOUSE_SETTING: usize = 11;
pub const COPY_MOUSE_SETTING_STARTED: usize = 2;
/// Move one dashboard device to another's position, by stable key.
pub const COPY_MOVE_DEVICE: usize = 12;
/// To the taskbar: "id\x1fkey\x1fvalue", a change for the add-on `id` to keep in its own file.
/// 1: the add-on runs and was sent it.
pub const COPY_ADDON_SET: usize = 40;

pub fn encode_addon_set(id: &str, line: &str) -> Vec<u8> {
    format!("{id}\u{1f}{line}").into_bytes()
}

pub fn decode_addon_set(data: &[u8]) -> Option<(String, String)> {
    let text = std::str::from_utf8(data).ok()?;
    let (id, line) = text.split_once('\u{1f}')?;
    Some((id.to_owned(), line.to_owned()))
}

/// The dashboard's way to an add-on: through the taskbar program, which runs it.
fn addon_by_taskbar(id: &str, line: &str) -> bool {
    taskbar_window().is_some_and(|main| request_taskbar(main, HWND::default(), COPY_ADDON_SET, &encode_addon_set(id, line)) == Some(1))
}
/// To the taskbar: read or set the noise control of a Sony pair (sony_mdr::owner::Request). It owns
/// the pair's only channel and answers with WM_DASH_SOUND_DONE.
pub const COPY_SOUND: usize = 13;
pub const COPY_SOUND_STARTED: usize = 2;
/// To the taskbar: what can the Sony pair whose key is the data do (a packed Reply, 0: not known).
pub const COPY_SOUND_ABILITY: usize = 14;
pub const COPY_SONY_REPORT: usize = 15;

/// Called only after checking the requesting dashboard and the selected pair.
pub fn copy_sony_report(hwnd: HWND, key: &str) -> bool {
    gui::copy_to_clipboard(hwnd, &crate::drivers::sony_mdr::owner::report(key))
}

pub fn decode_device_move(data: &[u8]) -> Option<(&str, &str)> {
    let (a, b) = std::str::from_utf8(data).ok()?.split_once(SEP)?;
    (!a.is_empty() && !b.is_empty() && a != b && !b.contains(SEP) && !data.contains(&0)).then_some((a, b))
}
/// The taskbar program's hidden main window.
const TASKBAR_CLASS: PCWSTR = w!("BatteryHub.Taskbar.Main");
const ID_TOUR_NEXT: u32 = 990_001;
const ID_TOUR_BACK: u32 = 990_002;
const ID_TOUR_CLOSE: u32 = 990_003;
const ID_TOUR_OPEN: u32 = 990_004;
const ID_TOUR_CHANGE: u32 = 990_005;
const ID_TOUR_RETURN: u32 = 990_006;
/// The steps that ask for a change of a setting: only these have the "Change it" button.
const TOUR_CHANGES: std::ops::RangeInclusive<usize> = 3..=5;

/// A number that changes when any of BatteryHub's saved settings does (the tour waits for it).
fn settings_fingerprint() -> u64 {
    fingerprint(crate::install::TASKBAR.settings_key)
}

fn fingerprint(root_key: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW};
    fn walk(key: HKEY, depth: u32, h: &mut std::collections::hash_map::DefaultHasher) {
        use windows::core::PWSTR;
        let mut data = vec![0u8; 16384];
        for i in 0.. {
            let (mut name, mut n, mut m, mut kind) = ([0u16; 256], 256u32, data.len() as u32, 0u32);
            match unsafe { RegEnumValueW(key, i, Some(PWSTR(name.as_mut_ptr())), &mut n, None, Some(&mut kind), Some(data.as_mut_ptr()), Some(&mut m)) } {
                ERROR_SUCCESS => {}
                ERROR_MORE_DATA => continue, // too long to be a setting: the ones after it still count
                _ => break,
            }
            // What the program writes by itself is not the user's change.
            let own = String::from_utf16_lossy(&name[..n as usize]);
            if ["FloatingWidgets", "LastShown", "SplitHome", "RecentReleases"].contains(&own.as_str()) {
                continue;
            }
            (&name[..n as usize], kind, &data[..m as usize]).hash(h);
        }
        if depth == 0 {
            return;
        }
        for i in 0.. {
            let (mut name, mut n) = ([0u16; 256], 256u32);
            if unsafe { RegEnumKeyExW(key, i, Some(PWSTR(name.as_mut_ptr())), &mut n, None, None, None, None) }.0 != 0 {
                break;
            }
            let mut sub = HKEY::default();
            if unsafe { RegOpenKeyExW(key, windows::core::PCWSTR(name.as_ptr()), None, KEY_READ, &mut sub) }.0 == 0 {
                walk(sub, depth - 1, h);
                unsafe {
                    let _ = RegCloseKey(sub);
                }
            }
        }
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut root = HKEY::default();
    let path: Vec<u16> = root_key.encode_utf16().chain([0]).collect();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, windows::core::PCWSTR(path.as_ptr()), None, KEY_READ, &mut root) }.0 == 0 {
        walk(root, 3, &mut h);
        unsafe {
            let _ = RegCloseKey(root);
        }
    }
    h.finish()
}
/// The welcome tour: glyph, title and text of each step.
const TOUR: [(char, &str, &str); 8] = [
    ('\u{E83F}', n_("Welcome to BatteryHub"), n_("The batteries of your wireless devices, always in view. A quick tour shows you the most useful settings.")),
    (crate::ui::glyph::DASHBOARD_MDL2, n_("Your devices"), n_("Every device has a tile at the top of this window. Click a tile to see its battery, history and settings.")),
    (crate::ui::glyph::HISTORY, n_("Hover and right-click"), n_("Point at a device on the taskbar to see a card with the details. Right-click the widget for the menu and Settings.")),
    ('\u{E790}', n_("Pick a theme"), n_("Open Settings (the gear at the bottom left), then Appearance, and click a colour. Example: Snow is white, Onyx is black, Gray is grey.")),
    ('\u{E7F4}', n_("Change how the widget looks"), n_("Settings > Widget: choose numbers, a ring or a bar, and the text size. Example: want only the icon and a ring? Pick the ring style.")),
    ('\u{EA8F}', n_("Never run out of battery"), n_("Settings > My devices > your device: set the warning level and alerts. Example: set 15% and your mouse turns red before it dies.")),
    ('\u{E950}', n_("More widgets: add-ons"), n_("Open Add-ons in this window: each one adds widgets of its own to the taskbar, and you can move them anywhere on the screen.")),
    (crate::ui::glyph::SETTINGS, n_("That's it"), n_("Something missing or broken? Right-click the widget, then Help > Send feedback. You can open this tour again with Quick tour.")),
];
/// Rises past 1 a little before settling: for things that land.
fn ease_out_back(t: f32) -> f32 {
    let (c1, t) = (1.701_58_f32, t.clamp(0.0, 1.0) - 1.0);
    1.0 + (c1 + 1.0) * t.powi(3) + c1 * t.powi(2)
}

/// A repeatable pseudo-random number in 0..1 for particle `i` (`salt` tells its properties apart).
fn rnd(i: u32, salt: u32) -> f32 {
    let mut x = i.wrapping_mul(0x9E37_79B1) ^ salt.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x % 10_000) as f32 / 10_000.0
}

/// Opens the dashboard of `s` with the welcome tour on top (the first start after installing).
pub fn open_welcome(s: &DeviceStatus, reported: &str) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--dashboard").arg("0").arg(encode_live_status(s, reported)).arg("welcome").spawn();
    }
}

const TIMER_ANIM: usize = 1;
const TIMER_LIFT_OFF_REFRESH: usize = 2;
/// (3 and 4 belong to headphones and keyboards.) "Diagnostics copied." goes away after a moment.
const TIMER_COPIED: usize = 5;
const COPIED_MS: u32 = 2300;
const LIFT_OFF_REFRESH_MS: u32 = 2000;
const KEY_PROP: PCWSTR = w!("BatteryHub.DeviceKey");
const DPI_VIEW_PROP: PCWSTR = w!("BatteryHub.DpiView");
const SETTINGS_KEY: &str = crate::install::TASKBAR.settings_key;
const EDITION: &str = crate::install::TASKBAR.short;

/// The sections, by the numbers `--dashboard` and WM_DASH_TAB carry. 2 was the Statistics tab:
/// its figures belong to Battery now.
const BATTERY_TAB: usize = 0;
const HISTORY_TAB: usize = 1;
const FORMER_STATISTICS_TAB: usize = 2;
/// Configure (the settings of a mouse, keyboard or headphones).
pub const MOUSE_TAB: u8 = 3;
const SECTIONS: [(usize, &str, char); 3] =
    [(BATTERY_TAB, n_("Battery"), '\u{E83F}'), (HISTORY_TAB, n_("History"), '\u{E81C}'), (MOUSE_TAB as usize, n_("Configure"), '\u{E9E9}')];
/// The periods of the History section.
const RANGES: [(&str, u64); 4] =
    [(n_("24 hours"), 24 * 3600), (n_("3 days"), 3 * 24 * 3600), (n_("7 days"), 7 * 24 * 3600), (n_("30 days"), 30 * 24 * 3600)];
const ID_TAB: u32 = 1; // + section number
const ID_RANGE: u32 = 10; // + range
const ID_RENAME: u32 = 20;
/// + chart (two charts for earbuds: left and right bud).
const ID_CHART: u32 = 30;
const ID_RESET: u32 = 25;
const ID_DELETE: u32 = 26;
const ID_RESET_ICON: u32 = 27;
const ID_DPI_ADD: u32 = 28;
const ID_POLLING_RATE: u32 = 40; // + option index
const ID_LIFT_OFF: u32 = 50; // + option index
const ID_AUTO_SLEEP: u32 = 60;
const ID_SLEEP_TRACK: u32 = 70;
const ID_SLEEP_NEVER: u32 = 29;
const ID_LOW_BATTERY_THRESHOLD: u32 = 61;
const ID_DPI_SINGLE: u32 = 62;
const ID_DPI_MULTIPLE: u32 = 63;
const ID_LIFT_SEPARATE_MODE: u32 = 65;
const ID_LIFT_HEIGHT: u32 = 66;
const ID_LANDING_HEIGHT: u32 = 67;
const ID_DIAGNOSTICS: u32 = 68;
const ID_COPY_DIAGNOSTICS: u32 = 69;
const ID_DELETE_DEVICE: u32 = 64;
const ID_MINIMIZE: u32 = 90;
const ID_CLOSE: u32 = 91;
const ID_METHOD: u32 = 92;
/// The lists of the sessions on power and on battery.
const ID_SESSIONS: u32 = 93;
const ID_SESSIONS_USE: u32 = ID_SESSIONS + 1;
/// The program's name under the navigation: opens the app settings.
const ID_SETTINGS: u32 = 95;
/// "−" and "+" beside the DPI value.
const ID_DPI_LESS: u32 = 96;
const ID_DPI_MORE: u32 = 97;
const ID_HOST_CONTROL: u32 = 80; // + option index (mouse profile / BatteryHub)
/// + the device's DPI stage token (a u8).
const ID_DPI_STAGE: u32 = 100;
/// + the device's DPI stage token (a u8).
const ID_DPI_VALUE: u32 = ID_DPI_STAGE + u8::MAX as u32 + 1;
/// + the device's DPI stage token (a u8).
const ID_DPI_REMOVE: u32 = ID_DPI_VALUE + u8::MAX as u32 + 1;
/// + the device's DPI stage token (a u8).
const ID_DPI_SLIDER: u32 = ID_DPI_REMOVE + u8::MAX as u32 + 1;
/// + device in the device bar.
const ID_DEVICE: u32 = ID_DPI_SLIDER + u8::MAX as u32 + 1;
/// + row in the open list of sessions: pointed at, not clicked.
const ID_SESSION_ROW: u32 = 10_000;
/// The app settings: what lies around them, their own surface, and their controls.
const ID_PREFS_SHIELD: u32 = 11_000;
const ID_PREFS_BODY: u32 = 11_001;
const ID_PREFS_CLOSE: u32 = 11_002;
const ID_PREFS_SYSTEM: u32 = 11_003;
const ID_PREFS_DARK: u32 = 11_004;
const ID_PREFS_LIGHT: u32 = 11_005;
const ID_PREFS_THEME: u32 = 11_006;
const ID_PREFS_SCALE: u32 = 11_007;
const ID_PREFS_ANIMATIONS: u32 = 11_008;
/// + the theme's place in `palettes::PALETTES`
const ID_PREFS_TILE: u32 = 11_150;
/// Question marks that explain a setting while they are pointed at.
const ID_HELP_CUTOFF: u32 = 11_100;
const ID_HELP_DPI: u32 = 11_101;
const ID_HELP_RATE: u32 = 11_102;
const ID_HELP_LOD: u32 = 11_103;
const ID_HELP_SLEEP: u32 = 11_104;
const ID_HELP_DELAY: u32 = 11_105;
const ID_HELP_SYNC: u32 = 11_106;
const ID_HELP_RIPPLE: u32 = 11_107;
const ID_HELP_ANGLE: u32 = 11_108;
const ID_HELP_MODE: u32 = 11_109;
/// An open list: what lies around it, and + row.
const ID_CHOICE_SHIELD: u32 = 11_900;
const ID_CHOICE: u32 = 12_000;
/// The panel's corner radius and its margin left and right of the content.
const PANEL_RADIUS: f32 = 26.0;
const PANEL_PAD: f32 = 28.0;
/// What scrolls in the panel stays this far from its edge, clear of the rounded corners.
const PANEL_INSET: f32 = 9.0;

/// The sections `status` has: Configure only when there is something to set.
fn sections_for(status: &DeviceStatus) -> &'static [(usize, &'static str, char)] {
    let configurable = status.kind == DeviceKind::Mouse || status.dpi.is_some() || keyboard::supported(status) || headphones::supported(status);
    if configurable { &SECTIONS } else { &SECTIONS[..2] }
}

/// The noise control of Sony headphones (the dashboard's and the hover card's): what the pair itself
/// told it can do counts, not its name.
pub fn has_noise_control(status: &DeviceStatus) -> bool {
    headphones::supported(status) && status.noise.is_some_and(|c| c.switchable())
}

/// What the Sony pair `key` can do: from the taskbar program, which owns the pair's channel, or
/// asked here when that does not run.
pub fn noise_ability(key: &str) -> Option<crate::drivers::sony_mdr::noise::Caps> {
    use crate::drivers::sony_mdr::owner::{self, Reply};
    if let Some(main) = taskbar_window() {
        return request_taskbar(main, HWND::default(), COPY_SOUND_ABILITY, key.as_bytes()).and_then(|v| Reply::unpack(v as u32).caps);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    owner::request(key, None, None, move |reply| {
        let _ = tx.send(reply);
    });
    rx.recv_timeout(std::time::Duration::from_secs(15)).ok()?.caps
}

/// Tells open dashboards the mode the pair `key` is in now.
pub fn send_noise(key: &str, reading: &crate::drivers::sony_mdr::noise::Reading) {
    let packed = crate::drivers::sony_mdr::owner::Reply { result: Ok(*reading), caps: None }.pack();
    for h in dashboards() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_DASH_SOUND_SEEN, WPARAM(crate::util::fnv1a(key) as usize | 1), LPARAM(packed as isize));
        }
    }
}

fn has_section(status: &DeviceStatus, tab: usize) -> bool {
    sections_for(status).iter().any(|section| section.0 == tab)
}

/// The section after `tab`, around the end.
fn next_tab(status: &DeviceStatus, tab: usize) -> usize {
    let sections = sections_for(status);
    let at = sections.iter().position(|section| section.0 == tab).map_or(0, |i| i + 1);
    sections[at % sections.len()].0
}

/// Pixels per unit of the design: it is measured at 100 % and shown at the user's `scale` percent,
/// times the scale of Windows.
fn ui_scale(dpi: u32, scale: u32) -> f32 {
    dpi.max(96) as f32 / 96.0 * scale as f32 / 100.0
}

/// Where the parts of the window below the header go (client px).
struct Shell {
    nav: RECT,
    footer: RECT,
    panel: RECT,
}

impl Shell {
    const HEADER_TOP: f32 = 21.0;
    const HEADER_HEIGHT: f32 = 30.0;
    const DEVICES_TOP: f32 = 64.0;
    const NAV_ITEM: f32 = 44.0;
    const NAV_GAP: f32 = 5.0;
    const ABOVE_PANEL: f32 = 24.0;

    /// Height of the window without the devices and the panel, in the design's units.
    fn around_panel() -> f32 {
        Self::DEVICES_TOP + Self::ABOVE_PANEL + 28.6
    }

    /// Margin left and right, and below the panel.
    fn side(w: i32, s: f32) -> i32 {
        ((w as f32 * 0.027).clamp(16.0 * s, 27.6 * s) + s).round() as i32
    }

    /// `above`: the bottom of what is drawn over the panel (the devices); `full`: no navigation.
    fn new(w: i32, h: i32, s: f32, above: i32, full: bool) -> Self {
        let px = |v: f32| (v * s).round() as i32;
        let side = Self::side(w, s);
        let top = above + px(Self::ABOVE_PANEL);
        let bottom = (h - side).max(top);
        let nav_w = (w as f32 * 0.195).clamp(144.0 * s, 194.0 * s).round() as i32;
        let gap = (w as f32 * 0.026).clamp(16.0 * s, 27.0 * s).round() as i32;
        let left = if full { side } else { side + nav_w + gap };
        Shell {
            nav: rect(side, top + px(3.0), nav_w, px(3.0 * Self::NAV_ITEM + 2.0 * Self::NAV_GAP)),
            footer: rect(side, bottom - px(54.0), nav_w, px(54.0)),
            panel: RECT { left, top, right: (w - side).max(left), bottom },
        }
    }
}

/// WM_NCHITTEST of a window without a system caption: the free part of the header moves it,
/// everything else belongs to the window's own controls. The window has one size, so no edges.
fn frame_hit(x: i32, y: i32, drag: RECT) -> u32 {
    if x >= drag.left && x < drag.right && y >= drag.top && y < drag.bottom { HTCAPTION } else { HTCLIENT }
}

fn dpi_reported_on(status: &DeviceStatus) -> Option<(u16, u16)> {
    status.live_mouse_dpi()?;
    status.hw
}

/// The Device information grid, sized to its translated labels and the available client width.
struct InfoGrid {
    columns: usize,
    cell_width: i32,
    label_width: i32,
    gap: i32,
}

impl InfoGrid {
    fn new(width: i32, label_width: i32, gap: i32, min_value_width: i32) -> Self {
        let columns = (width / (label_width + 2 * gap + min_value_width)).clamp(1, 3);
        let cell_width = width.max(0) / columns;
        let gap = gap.min(cell_width / 4);
        let value_room = min_value_width.min(cell_width / 2);
        let label_width = label_width.min((cell_width - 2 * gap - value_room).max(0));
        Self { columns: columns as usize, cell_width, label_width, gap }
    }

    fn text_rects(&self, x: i32, y: i32, height: i32) -> (RECT, RECT) {
        let value_offset = self.label_width + self.gap;
        let value_width = self.cell_width - value_offset - self.gap;
        (rect(x, y, self.label_width, height), rect(x + value_offset, y, value_width, height))
    }
}

// ---- status passed between the processes -------------------------------------------------------

const SEP: char = '\u{1F}';

/// A device status line without live DPI, also used for the persistent Known cache.
pub fn encode_status(s: &DeviceStatus, reported: &str) -> String {
    let clean = |t: &str| t.replace([SEP, '\n'], " ");
    let kind = s.kind as u8;
    let hw = s.hw.map(|(v, p)| format!("{v:04X}:{p:04X}")).unwrap_or_default();
    let buds = s.buds.map(|b| format!("{},{},{},{}", b.left, b.left_charging as u8, b.right, b.right_charging as u8)).unwrap_or_default();
    [
        clean(&s.key),
        clean(&s.name),
        clean(reported),
        clean(&s.via),
        kind.to_string(),
        s.percent.to_string(),
        clean(&s.detail),
        clean(&s.level_text),
        (s.charging as u8).to_string(),
        (s.full as u8).to_string(),
        (s.asleep as u8).to_string(),
        (s.connected as u8).to_string(),
        s.millivolts.to_string(),
        hw,
        buds,
        s.dock_percent.map(|p| p.to_string()).unwrap_or_default(),
        (s.is_charging_estimated() as u8).to_string(),
        (s.awaiting_report as u8).to_string(),
        s.measured_at.map(|at| at.to_string()).unwrap_or_default(),
    ]
    .join(&SEP.to_string())
}

/// Dashboard messages can append live DPI, mouse settings and the noise control's abilities to the
/// existing status fields.
pub fn encode_live_status(s: &DeviceStatus, reported: &str) -> String {
    let mut line = encode_status(s, reported);
    if let Some(dpi) = &s.dpi {
        let _ = write!(line, "{SEP}{}", dpi.active);
        for (token, value) in &dpi.stages {
            let _ = write!(line, ",{token}:{value}");
        }
    } else if s.mouse.is_some() || s.noise.is_some() || s.sony {
        line.push(SEP); // no DPI read: an empty DPI field before the next ones
    }
    if let Some(caps) = &s.mouse {
        let _ = write!(line, "{SEP}{}", crate::drivers::mouse::encode_caps(caps));
    } else if s.noise.is_some() || s.sony {
        line.push(SEP);
    }
    if let Some(caps) = s.noise {
        let _ = write!(line, "{SEP}{}", caps.encode());
    } else if s.sony {
        let _ = write!(line, "{SEP}sony");
    }
    line
}

fn decode_dpi(raw: &str) -> Option<DpiState> {
    let (active, stages) = raw.split_once(',')?;
    let active = active.parse().ok()?;
    let stages = stages
        .split(',')
        .map(|stage| {
            let (token, value) = stage.split_once(':')?;
            Some((token.parse().ok()?, value.parse().ok()?))
        })
        .collect::<Option<Vec<_>>>()?;
    let dpi = DpiState { active, stages };
    dpi.value().map(|_| dpi)
}

/// Reads a cached status or a dashboard message: (status, reported name).
pub fn decode_status(line: &str) -> Option<(DeviceStatus, String)> {
    let f: Vec<&str> = line.split(SEP).collect();
    if f.len() < 14 || f[0].is_empty() {
        return None;
    }
    let kind = match f[4].parse::<u8>().ok()? {
        1 => DeviceKind::Mouse,
        2 => DeviceKind::Headset,
        3 => DeviceKind::Keyboard,
        4 => DeviceKind::Gamepad,
        5 => DeviceKind::Phone,
        6 => DeviceKind::Microphone,
        7 => DeviceKind::Earbuds,
        8 => DeviceKind::Speaker,
        _ => DeviceKind::Other,
    };
    let hw = f[13].split_once(':').and_then(|(v, p)| Some((u16::from_str_radix(v, 16).ok()?, u16::from_str_radix(p, 16).ok()?)));
    let buds = f.get(14).and_then(|b| {
        let v: Vec<i32> = b.split(',').filter_map(|x| x.parse().ok()).collect();
        (v.len() == 4).then(|| crate::device::Buds { left: v[0], left_charging: v[1] == 1, right: v[2], right_charging: v[3] == 1, case: None })
    });
    // Older fork messages put live DPI and mouse capabilities immediately after field 16.
    // In v2.9 the next two fields hold the cached-reading flag and measurement time.
    let has_measurement = matches!(f.get(17), Some(&"0" | &"1"));
    let live_start = if has_measurement { 19 } else { 17 };
    let s = DeviceStatus {
        key: f[0].into(),
        buds,
        dock_percent: f.get(15).and_then(|p| p.parse().ok()),
        name: f[1].into(),
        via: f[3].into(),
        kind,
        percent: f[5].parse().unwrap_or(-1),
        detail: f[6].into(),
        level_text: f[7].into(),
        charging: f[8] == "1",
        charging_estimated: f.get(16) == Some(&"1"),
        awaiting_report: f.get(17) == Some(&"1"),
        measured_at: f.get(18).filter(|_| has_measurement).and_then(|at| at.parse().ok()),
        full: f[9] == "1",
        asleep: f[10] == "1",
        connected: f[11] == "1",
        millivolts: f[12].parse().unwrap_or(0),
        hw,
        dpi: f.get(live_start).and_then(|raw| decode_dpi(raw)),
        mouse: f.get(live_start + 1).and_then(|raw| crate::drivers::mouse::decode_caps(raw)),
        sony: f.get(live_start + 2).is_some_and(|field| *field == "sony" || field.starts_with("V1,") || field.starts_with("V2,")),
        noise: f.get(live_start + 2).and_then(|raw| crate::drivers::sony_mdr::noise::Caps::decode(raw)),
        ..Default::default()
    };
    Some((s, f[2].to_string()))
}

/// The question asked before a device's measurements are deleted.
pub fn reset_question(name: &str) -> String {
    trf(
        "Delete all measurements of {name}?\n\nIts battery history, charging and discharge sessions and statistics are deleted, and BatteryHub starts measuring it again from now. This cannot be undone.",
        &[("name", name)],
    )
}

/// The question asked before a disconnected device is deleted.
pub fn delete_question(name: &str) -> String {
    trf(
        "Delete {name}?\n\nIts battery history, statistics and settings are deleted and BatteryHub forgets the device. If it connects again, it shows up as a new device. This cannot be undone.",
        &[("name", name)],
    )
}

/// Forgets a device: through the taskbar program (it owns the history and the device list), or in
/// the history file and the settings when it does not run.
fn delete_device(from: HWND, key: &str) -> std::io::Result<()> {
    if let Some(main) = taskbar_window() {
        return request_history_change(main, from, COPY_DELETE, key);
    }
    remove_saved_measurements(&history::History::path(EDITION), SETTINGS_KEY, key)?;
    crate::settings::forget_device(SETTINGS_KEY, key);
    Ok(())
}

/// Removes a device's custom icon. The taskbar program owns the setting and its image cache, so
/// it is asked first; this process only drops its own copy of the image.
fn reset_icon(from: HWND, key: &str) {
    let old = crate::settings::icon_file(SETTINGS_KEY, key);
    if let Some(path) = &old {
        crate::custom_icon::forget(path);
    }
    if !send_to_taskbar(from, COPY_RESET_ICON, key.as_bytes()) {
        crate::settings::clear_icon_file(SETTINGS_KEY, key);
    }
}

fn taskbar_window() -> Option<HWND> {
    unsafe { FindWindowW(TASKBAR_CLASS, None).ok().filter(|h| !h.0.is_null()) }
}

fn send_to_taskbar(from: HWND, kind: usize, data: &[u8]) -> bool {
    let Some(main) = taskbar_window() else { return false };
    request_taskbar(main, from, kind, data).is_some()
}

fn request_dpi_stage(from: HWND, key: &str, token: u8) {
    let mut data = vec![token];
    data.extend_from_slice(key.as_bytes());
    send_to_taskbar(from, COPY_DPI_STAGE, &data);
}

pub fn decode_dpi_stage_request(data: &[u8]) -> Option<(&str, u8)> {
    let (&token, key) = data.split_first()?;
    let key = std::str::from_utf8(key).ok()?;
    (!key.is_empty()).then_some((key, token))
}

pub fn decode_dpi_value_request(data: &[u8]) -> Option<(&str, u8, u16)> {
    let &[token, low, high, ref key @ ..] = data else { return None };
    let value = u16::from_le_bytes([low, high]);
    let key = std::str::from_utf8(key).ok()?;
    (!key.is_empty() && LEGACY_DPI_RANGE.contains(&value)).then_some((key, token, value))
}

fn request_dpi_write(from: HWND, key: &str, ticket: u32, count: u8, change: DpiDashboardChange) -> bool {
    let Some(main) = taskbar_window() else { return false };
    let (operation, token, value) = match change {
        DpiDashboardChange::SetValue { token, value } => (0, token, value),
        DpiDashboardChange::Add(value) => (1, 0, value),
        DpiDashboardChange::Remove(token) => (2, token, 0),
        DpiDashboardChange::Mode(DpiMode::Single) => (3, 0, 0),
        DpiDashboardChange::Mode(DpiMode::Multiple) => (4, 0, 0),
    };
    let mut data = ticket.to_le_bytes().to_vec();
    data.extend_from_slice(&[count, operation, token]);
    data.extend_from_slice(&value.to_le_bytes());
    data.extend_from_slice(key.as_bytes());
    request_taskbar(main, from, COPY_DPI_WRITE, &data) == Some(COPY_DPI_WRITE_STARTED)
}

pub fn decode_dpi_write_request(data: &[u8]) -> Option<(&str, u32, usize, DpiDashboardChange)> {
    let &[a, b, c, d, count, operation, token, lo, hi, ref key @ ..] = data else { return None };
    let ticket = u32::from_le_bytes([a, b, c, d]);
    let count = usize::from(count);
    let key = std::str::from_utf8(key).ok()?;
    let value = u16::from_le_bytes([lo, hi]);
    // Transport bound only. The tray checks the connected model's own limits before dispatch.
    let limit = match key {
        "mchose:1020" | "om:mchose:5253:1020" => crate::drivers::openmouse::mchose::A7_STAGES,
        _ => MAX_DPI_STAGES,
    };
    let change = match operation {
        0 if value != 0 => DpiDashboardChange::SetValue { token, value },
        1 if count < limit && value != 0 => DpiDashboardChange::Add(value),
        2 if count > 1 => DpiDashboardChange::Remove(token),
        3 if count > 1 && token == 0 && value == 0 => DpiDashboardChange::Mode(DpiMode::Single),
        4 if count == 1 && token == 0 && value == 0 => DpiDashboardChange::Mode(DpiMode::Multiple),
        _ => return None,
    };
    (ticket != 0 && !key.is_empty() && (1..=limit).contains(&count)).then_some((key, ticket, count, change))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MouseSetting {
    PollingRate,
    LiftOff,
    AutoSleep,
    LowBatteryThreshold,
    LiftOffPair,
    /// Who sets DPI and polling rate: the mouse's onboard profile or this app (non-Razer mice).
    HostControl,
}

impl MouseSetting {
    fn decode(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::PollingRate),
            1 => Some(Self::LiftOff),
            2 => Some(Self::AutoSleep),
            3 => Some(Self::LowBatteryThreshold),
            4 => Some(Self::LiftOffPair),
            5 => Some(Self::HostControl),
            _ => None,
        }
    }

    pub fn options(self, profile: MouseProfile) -> &'static [u16] {
        match self {
            Self::PollingRate => profile.polling_rates,
            Self::LiftOff => profile.lift_off_levels,
            Self::AutoSleep => profile.auto_sleep_timeouts,
            Self::LowBatteryThreshold => profile.low_battery_thresholds,
            Self::LiftOffPair => profile.lift_off_pairs,
            Self::HostControl => profile.host_control,
        }
    }

    pub fn done_message(self) -> u32 {
        match self {
            Self::PollingRate => WM_DASH_POLLING_RATE_DONE,
            Self::LiftOff => WM_DASH_LIFT_OFF_DONE,
            Self::AutoSleep => WM_DASH_AUTO_SLEEP_DONE,
            Self::LowBatteryThreshold => WM_DASH_LOW_BATTERY_THRESHOLD_DONE,
            Self::LiftOffPair => WM_DASH_LIFT_OFF_PAIR_DONE,
            Self::HostControl => WM_DASH_HOST_CONTROL_DONE,
        }
    }
}

fn auto_sleep_label(seconds: u16) -> String {
    if seconds == crate::drivers::openmouse::bytech::NEVER_SLEEP { return tr("Never"); }
    if seconds.is_multiple_of(60) {
        format!("{} {}", seconds / 60, tr("min"))
    } else {
        format!("{seconds} {}", tr("sec"))
    }
}

fn mouse_setting_label(setting: MouseSetting, value: u16) -> String {
    match (setting, value) {
        (MouseSetting::PollingRate, hz) => format!("{hz} {}", tr("Hz")),
        (MouseSetting::LiftOff, 1) => tr("Low"),
        (MouseSetting::LiftOff, 2) => tr("Medium"),
        (MouseSetting::LiftOff, 3) => tr("High"),
        (MouseSetting::AutoSleep, seconds) => auto_sleep_label(seconds),
        (MouseSetting::LowBatteryThreshold, percent) => format!("{percent}%"),
        (MouseSetting::HostControl, crate::drivers::mouse::CONTROL_MOUSE) => tr("Mouse profile"),
        (MouseSetting::HostControl, crate::drivers::mouse::CONTROL_APP) => "BatteryHub".to_owned(),
        _ => value.to_string(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseSettingReading {
    Failed,
    ModeUnknown,
    Confirmed(u16),
    LiftOffUnconfirmed(LiftOffWriteFailure),
}

// Negative result codes carry failed-write diagnostics. For readback, the low
// two bits are the 0B/85 level (zero if unavailable) and the remaining bits
// contain the 0B/8B payload plus one (zero if unavailable).
const LIFT_OFF_READBACK_BASE: isize = -5;
const LIFT_OFF_READBACK_MIN: isize = LIFT_OFF_READBACK_BASE - ((u16::MAX as isize + 1) << 2) - 3;

impl MouseSettingReading {
    pub fn encode(self) -> isize {
        match self {
            Self::Failed => 0,
            Self::ModeUnknown => -1,
            Self::Confirmed(value) => value as isize,
            Self::LiftOffUnconfirmed(failure) => match failure {
                LiftOffWriteFailure::InitialRead => -2,
                LiftOffWriteFailure::ModeCommand => -3,
                LiftOffWriteFailure::LevelCommand => -4,
                LiftOffWriteFailure::Readback { stored, single_response } => {
                    let stored = stored.filter(|level| (1..=3).contains(level)).unwrap_or(0) as isize;
                    let single = single_response.map_or(0, |response| response as isize + 1);
                    LIFT_OFF_READBACK_BASE - (single << 2) - stored
                }
            },
        }
    }

    fn decode(value: isize) -> Self {
        match value {
            -1 => Self::ModeUnknown,
            -2 => Self::LiftOffUnconfirmed(LiftOffWriteFailure::InitialRead),
            -3 => Self::LiftOffUnconfirmed(LiftOffWriteFailure::ModeCommand),
            -4 => Self::LiftOffUnconfirmed(LiftOffWriteFailure::LevelCommand),
            LIFT_OFF_READBACK_MIN..=LIFT_OFF_READBACK_BASE => {
                let packed = (LIFT_OFF_READBACK_BASE - value) as u32;
                let level = (packed & 3) as u16;
                let stored = (level != 0).then_some(level);
                let single_response = (packed >> 2).checked_sub(1).map(|response| response as u16);
                Self::LiftOffUnconfirmed(LiftOffWriteFailure::Readback { stored, single_response })
            }
            1..=65535 => Self::Confirmed(value as u16),
            _ => Self::Failed,
        }
    }
}

fn lift_off_write_error(failure: LiftOffWriteFailure) -> String {
    let detail = match failure {
        LiftOffWriteFailure::InitialRead => format!("0B/8B · {}", tr("Could not read the lift-off height.")),
        LiftOffWriteFailure::ModeCommand => "0B/03".to_owned(),
        LiftOffWriteFailure::LevelCommand => "0B/03 ✓ → 0B/0B".to_owned(),
        LiftOffWriteFailure::Readback { stored, single_response } => {
            let result = stored.map_or_else(|| tr("Could not read"), |level| mouse_setting_label(MouseSetting::LiftOff, level));
            let single = single_response.map_or_else(|| tr("Could not read"), |response| {
                let [hi, lo] = response.to_be_bytes();
                format!("{hi:02X} {lo:02X}")
            });
            format!("0B/03 ✓ → 0B/0B ✓ → 0B/85 · {result} · 0B/8B · {single}")
        }
    };
    format!("{} · {detail}", tr("Write not confirmed"))
}

#[derive(Debug, PartialEq, Eq)]
pub struct MouseSettingRequest<'a> {
    pub setting: MouseSetting,
    pub ticket: u32,
    pub hw: (u16, u16),
    pub requested: Option<u16>,
    pub key: &'a str,
}

impl MouseSettingRequest<'_> {
    fn encode(&self) -> Vec<u8> {
        let mut data = vec![self.setting as u8];
        data.extend_from_slice(&self.ticket.to_le_bytes());
        data.extend_from_slice(&self.hw.0.to_le_bytes());
        data.extend_from_slice(&self.hw.1.to_le_bytes());
        data.extend_from_slice(&self.requested.unwrap_or_default().to_le_bytes());
        data.extend_from_slice(self.key.as_bytes());
        data
    }
}

pub fn decode_mouse_setting_request(data: &[u8]) -> Option<MouseSettingRequest<'_>> {
    let &[setting, a, b, c, d, v_lo, v_hi, p_lo, p_hi, lo, hi, ref key @ ..] = data else { return None };
    let ticket = u32::from_le_bytes([a, b, c, d]);
    let value = u16::from_le_bytes([lo, hi]);
    let key = std::str::from_utf8(key).ok()?;
    (ticket != 0 && !key.is_empty()).then_some(MouseSettingRequest {
        setting: MouseSetting::decode(setting)?,
        ticket,
        hw: (u16::from_le_bytes([v_lo, v_hi]), u16::from_le_bytes([p_lo, p_hi])),
        requested: (value != 0).then_some(value),
        key,
    })
}

fn request_taskbar(main: HWND, from: HWND, kind: usize, data: &[u8]) -> Option<usize> {
    let cds = COPYDATASTRUCT { dwData: kind, cbData: data.len() as u32, lpData: data.as_ptr() as *mut c_void };
    let mut result = 0;
    let sent = unsafe { SendMessageTimeoutW(main, WM_COPYDATA, WPARAM(from.0 as usize), LPARAM(&cds as *const _ as isize), SMTO_ABORTIFHUNG, 2000, Some(&mut result)).0 };
    (sent != 0).then_some(result)
}

/// Deletes a device's measurements: through the taskbar program (it owns the history), or in the
/// file itself when it does not run.
fn reset_measurements(from: HWND, key: &str) -> std::io::Result<()> {
    if let Some(main) = taskbar_window() {
        return request_history_change(main, from, COPY_RESET, key);
    }
    remove_saved_measurements(&history::History::path(EDITION), SETTINGS_KEY, key)
}

fn request_history_change(main: HWND, from: HWND, kind: usize, key: &str) -> std::io::Result<()> {
    let acknowledgement = if kind == COPY_DELETE { COPY_DELETED } else { 1 };
    if request_taskbar(main, from, kind, key.as_bytes()) == Some(acknowledgement) {
        return Ok(());
    }
    // The operation may have been refused or the taskbar may have timed out.
    Err(std::io::Error::from_raw_os_error(windows::Win32::Foundation::ERROR_RETRY.0 as i32))
}

pub fn show_history_error(from: HWND, error: &std::io::Error) {
    unsafe {
        MessageBoxW(
            Some(from),
            &HSTRING::from(error.to_string()),
            &HSTRING::from(tr("Battery history")),
            MB_OK | MB_ICONWARNING,
        );
    }
}

fn remove_saved_measurements(path: &Path, settings_key: &str, key: &str) -> std::io::Result<()> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut h = history::History::decode(&bytes);
    let connections = crate::settings::connection_keys(&crate::settings::merged_targets(settings_key), key);
    if h.remove_connections(&connections) {
        h.save_to(path)?;
    }
    Ok(())
}

/// The user's own icon for a device, decoded at the requested size (#476). The dashboard is a
/// separate process, so it reads the same registry setting the taskbar program uses.
fn custom_icon(key: &str, size: i32) -> Option<crate::custom_icon::Sprite> {
    let path = crate::settings::icon_file(SETTINGS_KEY, key)?;
    crate::custom_icon::load(&path, size.max(1) as u32)
}

/// Earbuds icon: two buds (head and stem) centred on (cx, cy), `size` px tall; a bud that is not
/// reported is faint.
#[allow(clippy::too_many_arguments)]
fn draw_buds(b: &mut Buffer, cx: f32, cy: f32, size: f32, c: COLORREF, left: bool, right: bool) {
    let n = size.round() as i32;
    let a = crate::gui::earbuds_icon(n, left, right);
    let (top, bottom) = crate::gui::EARBUDS_INK;
    let y = cy - n as f32 * (top + bottom) / 2.0;
    b.mask((cx - n as f32 / 2.0).round() as i32, y.round() as i32, n, &a, c);
}

/// Outline icons the icon font has no thin version of, as lines in a 24 x 24 square.
const BATTERY_ICON: [&[(f32, f32)]; 5] = [
    &[(4.0, 6.0), (16.0, 6.0), (17.4, 6.6), (18.0, 8.0), (18.0, 16.0), (17.4, 17.4), (16.0, 18.0), (4.0, 18.0), (2.6, 17.4), (2.0, 16.0), (2.0, 8.0), (2.6, 6.6), (4.0, 6.0)],
    &[(6.0, 10.0), (6.0, 14.0)],
    &[(10.0, 10.0), (10.0, 14.0)],
    &[(14.0, 10.0), (14.0, 14.0)],
    &[(22.0, 10.0), (22.0, 14.0)],
];
/// The program's sign: a battery with a bolt in its middle.
const CHARGING_BATTERY_ICON: [&[(f32, f32)]; 4] = [
    &[(11.0, 7.0), (8.0, 12.0), (12.0, 12.0), (9.0, 17.0)],
    &[(5.1, 18.0), (4.0, 18.0), (2.6, 17.4), (2.0, 16.0), (2.0, 8.0), (2.6, 6.6), (4.0, 6.0), (6.9, 6.0)],
    &[(14.9, 6.0), (16.0, 6.0), (17.4, 6.6), (18.0, 8.0), (18.0, 16.0), (17.4, 17.4), (16.0, 18.0), (13.1, 18.0)],
    &[(22.0, 10.0), (22.0, 14.0)],
];

/// Draws such an icon `size` px square from (x, y), its lines `width` wide in the 24 x 24 square.
#[allow(clippy::too_many_arguments)]
fn draw_outline(b: &mut Buffer, icon: &[&[(f32, f32)]], x: f32, y: f32, size: f32, width: f32, c: COLORREF) {
    let k = size / 24.0;
    for p in icon.iter().flat_map(|points| points.windows(2)) {
        b.line(x + p[0].0 * k, y + p[0].1 * k, x + p[1].0 * k, y + p[1].1 * k, (width * k).max(1.0), c, 1.0);
    }
}

// ---- used by the taskbar program ---------------------------------------------------------------

fn dashboards() -> Vec<HWND> {
    let mut out = Vec::new();
    unsafe {
        let mut after: Option<HWND> = None;
        while let Ok(h) = FindWindowExW(None, after, CLASS, None) {
            if h.0.is_null() {
                break;
            }
            after = Some(h);
            out.push(h);
        }
    }
    out
}

/// Device keys for visible panels whose Mouse tab is open.
pub fn watched_dpi_device_keys() -> Vec<usize> {
    dashboards()
        .into_iter()
        .filter_map(|hwnd| unsafe {
            let key = GetPropW(hwnd, KEY_PROP).0 as usize;
            (key != 0 && !GetPropW(hwnd, DPI_VIEW_PROP).0.is_null() && IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool()).then_some(key)
        })
        .collect()
}

pub fn any_open() -> bool {
    unsafe { FindWindowW(CLASS, None).is_ok_and(|h| !h.0.is_null()) }
}

pub fn shows_device(hwnd: HWND, key: &str) -> bool {
    let id = crate::util::fnv1a(key) as usize | 1;
    unsafe { GetPropW(hwnd, KEY_PROP).0 as usize == id }
}

/// BatteryHub is quitting: its dashboard goes with it.
pub fn close_all() {
    for h in dashboards() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn notify_history_changed() {
    for h in dashboards() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_DASH_RELOAD, WPARAM(0), LPARAM(0));
        }
    }
}

type StatusSnapshot = (usize, Vec<(DeviceStatus, String)>);

struct StatusDelivery {
    running: bool,
    latest: Option<StatusSnapshot>,
}

static STATUS_DELIVERY: std::sync::Mutex<StatusDelivery> = std::sync::Mutex::new(StatusDelivery { running: false, latest: None });

/// Queues the latest snapshot without waiting for another process's windows.
pub fn send_statuses(from: HWND, list: Vec<(DeviceStatus, String)>) {
    let mut delivery = STATUS_DELIVERY.lock().unwrap_or_else(|e| e.into_inner());
    delivery.latest = Some((from.0 as usize, list));
    if delivery.running { return; }
    delivery.running = true;
    std::thread::spawn(|| loop {
        let snapshot = {
            let mut delivery = STATUS_DELIVERY.lock().unwrap_or_else(|e| e.into_inner());
            let Some(snapshot) = delivery.latest.take() else {
                delivery.running = false;
                return;
            };
            snapshot
        };
        deliver_statuses(snapshot);
    });
}

fn deliver_statuses((from, list): StatusSnapshot) {
    let all = dashboards();
    if all.is_empty() {
        return;
    }
    let text = list.iter().map(|(s, r)| encode_live_status(s, r)).collect::<Vec<_>>().join("\n");
    let bytes = text.into_bytes();
    let cds = COPYDATASTRUCT { dwData: COPY_STATUSES, cbData: bytes.len() as u32, lpData: bytes.as_ptr() as *mut c_void };
    for h in all {
        unsafe {
            // A dashboard that hangs must not stall the taskbar: time out after 200 ms.
            let _ = SendMessageTimeoutW(h, WM_COPYDATA, WPARAM(from), LPARAM(&cds as *const _ as isize), SMTO_ABORTIFHUNG, 200, None);
        }
    }
}

/// Opens the dashboard of `s` on `tab`, or brings its open dashboard to the front on that tab.
pub fn open(s: &DeviceStatus, reported: &str, tab: u8) {
    open_tab(s, reported, tab as usize)
}

/// The settings of the add-on `id`, in the dashboard.
pub fn open_addon_settings(id: &str) {
    let empty = DeviceStatus { key: "settings:empty".into(), name: "BatteryHub".into(), connected: false, ..Default::default() };
    open_tab(&empty, &empty.name, ADDON_TABS + addons_page::tab_of(id));
}

fn open_tab(s: &DeviceStatus, reported: &str, tab: usize) {
    let id = crate::util::fnv1a(&s.key) as usize | 1;
    for h in dashboards() {
        unsafe {
            if GetPropW(h, KEY_PROP).0 as usize == id {
                let mut pid = 0u32;
                GetWindowThreadProcessId(h, Some(&mut pid));
                let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
                let _ = PostMessageW(Some(h), WM_DASH_TAB, WPARAM(tab as usize), LPARAM(0));
                return;
            }
        }
    }
    // One dashboard at a time: the open one goes to this device, just like clicking its tile.
    {
        for h in dashboards() {
            unsafe {
                let mut pid = 0;
                GetWindowThreadProcessId(h, Some(&mut pid));
                let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
                let mut selected = 0;
                let _ = SendMessageTimeoutW(h, WM_DASH_TAB, WPARAM(tab as usize), LPARAM(id as isize), SMTO_ABORTIFHUNG, 300, Some(&mut selected));
                if selected == 1 {
                    return;
                }
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--dashboard").arg(tab.to_string()).arg(encode_live_status(s, reported)).spawn();
    }
}

// ---- local time --------------------------------------------------------------------------------

/// Local wall-clock time of a unix time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Local {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    /// 0 = Sunday.
    pub weekday: u16,
}

type ZoneCache = std::sync::Mutex<Option<(std::time::Instant, windows::Win32::System::Time::DYNAMIC_TIME_ZONE_INFORMATION)>>;
static TZ: ZoneCache = std::sync::Mutex::new(None);

/// The time zone set in Windows now, re-read at most once a minute (and at once after
/// `time_zone_changed`), so moving to another zone or a DST switch shows without a restart.
fn time_zone() -> Option<windows::Win32::System::Time::DYNAMIC_TIME_ZONE_INFORMATION> {
    use windows::Win32::System::Time::{DYNAMIC_TIME_ZONE_INFORMATION, GetDynamicTimeZoneInformation, TIME_ZONE_ID_INVALID};
    let mut g = TZ.lock().ok()?;
    if let Some((at, tz)) = g.as_ref()
        && at.elapsed().as_secs() < 60
    {
        return Some(*tz);
    }
    let mut tz = DYNAMIC_TIME_ZONE_INFORMATION::default();
    if unsafe { GetDynamicTimeZoneInformation(&mut tz) } == TIME_ZONE_ID_INVALID {
        *g = None;
        return None;
    }
    *g = Some((std::time::Instant::now(), tz));
    Some(tz)
}

/// Windows' time or time zone changed (WM_TIMECHANGE): the next conversion reads the zone again.
pub fn time_zone_changed() {
    if let Ok(mut g) = TZ.lock() {
        *g = None;
    }
}

/// Local date and time of `t`. Every time is stored in UTC (Unix seconds): only showing it turns it
/// into the zone Windows is set to now, with that zone's daylight-saving rules for `t`'s year, so
/// readings stay right after moving to another country or a DST switch.
pub fn local(t: u64) -> Local {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime, SystemTimeToTzSpecificLocalTimeEx};
    let ft_val = (t + 11_644_473_600) * 10_000_000;
    let ft = FILETIME { dwLowDateTime: ft_val as u32, dwHighDateTime: (ft_val >> 32) as u32 };
    let (mut utc, mut loc) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let ok = FileTimeToSystemTime(&ft, &mut utc).is_ok()
            && match time_zone() {
                Some(tz) => SystemTimeToTzSpecificLocalTimeEx(Some(&tz), &utc, &mut loc).is_ok(),
                None => SystemTimeToTzSpecificLocalTime(None, &utc, &mut loc).is_ok(),
            };
        if !ok {
            loc = utc;
        }
    }
    Local { year: loc.wYear, month: loc.wMonth, day: loc.wDay, hour: loc.wHour, minute: loc.wMinute, second: loc.wSecond, weekday: loc.wDayOfWeek }
}

/// Unix time of the local midnight that starts the day of `t`.
pub fn local_midnight(t: u64) -> u64 {
    let l = local(t);
    t - (l.hour as u64 * 3600 + l.minute as u64 * 60 + l.second as u64)
}

const DAYS: [&str; 7] = [n_("Sun"), n_("Mon"), n_("Tue"), n_("Wed"), n_("Thu"), n_("Fri"), n_("Sat")];

/// "14:02" today, "Tue 14:02" within a week, else "Nov 17 14:02".
pub fn fmt_when(t: u64, now: u64) -> String {
    let l = local(t);
    if local_midnight(t) == local_midnight(now) {
        format!("{:02}:{:02}", l.hour, l.minute)
    } else if now.saturating_sub(t) < 6 * 86_400 {
        format!("{} {:02}:{:02}", tr(DAYS[l.weekday as usize % 7]), l.hour, l.minute)
    } else {
        format!("{} {:02}:{:02}", fmt_day(t), l.hour, l.minute)
    }
}

/// "12 Dec", in the language's order.
fn fmt_day(t: u64) -> String {
    const MONTHS: [&str; 12] =
        [n_("Jan"), n_("Feb"), n_("Mar"), n_("Apr"), n_("May"), n_("Jun"), n_("Jul"), n_("Aug"), n_("Sep"), n_("Oct"), n_("Nov"), n_("Dec")];
    let l = local(t);
    trf("{month} {day}", &[("month", &tr(MONTHS[(l.month as usize).clamp(1, 12) - 1])), ("day", &l.day.to_string())])
}

/// "5 min ago", "3 h ago", "2 d ago".
pub fn fmt_ago(t: u64, now: u64) -> String {
    let s = now.saturating_sub(t);
    if s < 90 {
        tr("just now")
    } else if s < 3600 {
        trf("{time} ago", &[("time", &format!("{} {}", s / 60, tr("min")))])
    } else if s < 48 * 3600 {
        trf("{time} ago", &[("time", &format!("{} {}", s / 3600, tr("h")))])
    } else {
        trf("{time} ago", &[("time", &format!("{} {}", s / 86_400, tr("d")))])
    }
}

// ---- the window --------------------------------------------------------------------------------

struct PendingDpiWrite {
    ticket: u32,
    key: String,
    hw: Option<(u16, u16)>,
    before: DpiState,
    slider_preview: Option<(u8, u16)>,
}

#[derive(Clone, Copy)]
struct DpiTrack {
    left: i32,
    right: i32,
    options: DpiOptions,
}

impl DpiTrack {
    fn new(r: RECT, inset: i32, options: DpiOptions) -> Self {
        Self { left: r.left + inset, right: r.right - inset, options }
    }

    fn segments(self) -> [(u16, u16, f32, f32); 2] {
        let DpiLimits { min, max, .. } = self.options.limits;
        if let Some((end, percent)) = self.options.fine_range {
            let split = f32::from(percent) / 100.0;
            [(min, end, 0.0, split), (end, max, split, 1.0)]
        } else {
            [(min, max, 0.0, 1.0); 2]
        }
    }

    fn x_at(self, value: u16) -> i32 {
        let [lower, upper] = self.segments();
        let (min, max, start, end) = if value <= lower.1 { lower } else { upper };
        let fraction = start + (end - start) * f32::from(value.clamp(min, max) - min) / f32::from(max - min);
        self.left + (fraction * (self.right - self.left) as f32).round() as i32
    }

    fn value_at(self, x: i32) -> u16 {
        let [lower, upper] = self.segments();
        let fraction = ((x - self.left) as f32 / (self.right - self.left) as f32).clamp(0.0, 1.0);
        let (min, max, start, end) = if fraction <= lower.3 { lower } else { upper };
        let offset = f32::from(min - self.options.limits.min) + (fraction - start) * f32::from(max - min) / (end - start);
        let step = self.options.limits.step;
        self.options.limits.min + (offset / f32::from(step)).round() as u16 * step
    }
}

struct DpiDrag {
    token: u8,
    track: DpiTrack,
    original: u16,
    value: u16,
    thumb_grab: Option<(i32, i32)>,
}

impl DpiDrag {
    fn new(token: u8, track: DpiTrack, original: u16, x: i32, grab_radius: i32) -> Self {
        let offset = x - track.x_at(original);
        // Nearby steps should remain clickable even when they are inside the thumb's radius.
        let thumb_grab = (offset.abs() <= grab_radius && track.value_at(x) == track.value_at(track.x_at(original))).then_some((x, offset));
        let mut drag = Self { token, track, original, value: original, thumb_grab };
        drag.move_to(x);
        drag
    }

    fn move_to(&mut self, x: i32) -> bool {
        let value = match self.thumb_grab {
            Some((start, _)) if x == start => self.original,
            Some((_, offset)) if x > self.track.left && x < self.track.right => self.track.value_at(x - offset),
            _ => self.track.value_at(x),
        };
        let changed = value != self.value;
        self.value = value;
        changed
    }

    fn change(&self) -> Option<DpiDashboardChange> {
        (self.value != self.original).then_some(DpiDashboardChange::SetValue { token: self.token, value: self.value })
    }
}

#[derive(Default)]
enum DpiSliderInteraction {
    #[default]
    Idle,
    Dragging(DpiDrag),
    Canceled,
}

fn lift_off_axis_value(pair: u16, id: u32) -> u8 {
    pair.to_be_bytes()[usize::from(id == ID_LANDING_HEIGHT)]
}

fn lift_off_axis_bounds(options: &[u16], id: u32) -> Option<(u8, u8)> {
    let values = options.iter().map(|&pair| lift_off_axis_value(pair, id));
    Some((values.clone().min()?, values.max()?))
}

fn lift_off_choices(options: &[u16], current: u16, id: u32) -> Vec<u16> {
    let [lift, landing] = current.to_be_bytes();
    let mut choices: Vec<_> = options.iter().copied().filter(|pair| {
        let [next_lift, next_landing] = pair.to_be_bytes();
        if id == ID_LANDING_HEIGHT {
            next_lift == lift && next_landing < lift
        } else {
            next_landing <= landing && next_landing < next_lift
        }
    }).collect();
    // Keep the landing height when possible. If the lift is lowered below it,
    // preview the highest allowed landing height together with the new lift.
    choices.sort_unstable_by_key(|&pair| (lift_off_axis_value(pair, id), std::cmp::Reverse(pair)));
    choices.dedup_by_key(|pair| lift_off_axis_value(*pair, id));
    choices
}

struct LiftOffDrag {
    id: u32,
    bounds: RECT,
    choices: Vec<u16>,
    range: (u8, u8),
    before: u16,
    preview: u16,
}

impl LiftOffDrag {
    fn update(&mut self, x: i32) -> bool {
        let width = i64::from(self.bounds.right - self.bounds.left);
        let offset = i64::from(x.clamp(self.bounds.left, self.bounds.right) - self.bounds.left);
        let (min, max) = self.range;
        let value = min + ((offset * i64::from(max - min) + width / 2) / width) as u8;
        let preview = self.choices.iter().copied().min_by_key(|&pair| lift_off_axis_value(pair, self.id).abs_diff(value)).unwrap_or(self.before);
        let changed = self.preview != preview;
        self.preview = preview;
        changed
    }
}

#[derive(Default)]
enum LiftOffSliderInteraction {
    #[default]
    Idle,
    Dragging(LiftOffDrag),
    Canceled,
}

#[derive(Default)]
struct MouseSettingView {
    device: Option<(String, (u16, u16))>,
    options: &'static [u16],
    available: bool,
    confirmed: Option<u16>,
    pending: Option<(u32, Option<u16>)>,
    refresh_ticket: Option<u32>,
    refresh_failed: bool,
    ticket: u32,
    failed: bool,
    lift_off_write_failure: Option<LiftOffWriteFailure>,
}

impl MouseSettingView {
    fn select_device(&mut self, device: Option<(&str, (u16, u16))>, options: &'static [u16], reread: bool) -> Option<u32> {
        if self.device.as_ref().map(|(key, hw)| (key.as_str(), *hw)) != device || self.options != options {
            self.device = device.map(|(key, hw)| (key.to_owned(), hw));
            self.options = options;
            self.pending = None;
            self.refresh_ticket = None;
        } else if !reread || self.pending.is_some() {
            return None;
        }
        self.available = false;
        self.confirmed = None;
        self.failed = false;
        self.refresh_failed = false;
        self.lift_off_write_failure = None;
        self.begin(None)
    }

    fn begin(&mut self, requested: Option<u16>) -> Option<u32> {
        self.begin_request(requested, false)
    }

    fn begin_request(&mut self, requested: Option<u16>, allow_current_value: bool) -> Option<u32> {
        self.device.as_ref()?;
        if self.pending.is_some()
            || requested.is_some_and(|value| !self.available || (!allow_current_value && self.confirmed == Some(value)) || !self.options.contains(&value))
        {
            return None;
        }
        self.ticket = self.ticket.wrapping_add(1).max(1);
        self.pending = Some((self.ticket, requested));
        self.refresh_ticket = None;
        self.refresh_failed = false;
        self.failed = false;
        self.lift_off_write_failure = None;
        Some(self.ticket)
    }

    fn begin_lift_off_refresh(&mut self) -> Option<u32> {
        self.device.as_ref()?;
        if self.pending.is_some() || self.refresh_ticket.is_some() {
            return None;
        }
        self.ticket = self.ticket.wrapping_add(1).max(1);
        self.refresh_ticket = Some(self.ticket);
        Some(self.ticket)
    }

    fn finish_lift_off_refresh(&mut self, reading: MouseSettingReading) -> bool {
        self.refresh_ticket = None;
        let before = (self.confirmed, self.available, self.failed, self.refresh_failed);
        let level = match reading {
            MouseSettingReading::Confirmed(level) if self.options.contains(&level) => Some(level),
            MouseSettingReading::ModeUnknown => None,
            _ => {
                self.refresh_failed = true;
                return !before.3;
            }
        };
        self.confirmed = level;
        self.available = true;
        self.refresh_failed = false;
        // Keep the details of an explicit write failure available for copying.
        if self.lift_off_write_failure.is_none() {
            self.failed = false;
        }
        before != (self.confirmed, self.available, self.failed, self.refresh_failed)
    }

    fn finish(&mut self, setting: MouseSetting, ticket: u32, reading: MouseSettingReading) -> bool {
        let Some((pending, requested)) = self.pending else { return false };
        if ticket != pending {
            return false;
        }
        self.pending = None;
        let valid_readback = |value| {
            self.options.contains(&value)
                || (requested.is_none() && !self.options.is_empty() && match setting {
                    MouseSetting::AutoSleep => valid_auto_sleep_timeout(value),
                    MouseSetting::LowBatteryThreshold => valid_low_battery_threshold(value),
                    _ => false,
                })
        };
        match reading {
            MouseSettingReading::Confirmed(value) if requested.is_none_or(|requested| requested == value) && valid_readback(value) => {
                self.confirmed = Some(value);
                self.available = true;
            }
            MouseSettingReading::ModeUnknown if setting == MouseSetting::LiftOff && requested.is_none() => {
                self.confirmed = None;
                self.available = true;
            }
            _ => {
                self.failed = true;
                if setting == MouseSetting::LiftOff {
                    self.confirmed = None;
                    if let MouseSettingReading::LiftOffUnconfirmed(failure) = reading && requested.is_some() {
                        self.lift_off_write_failure = Some(failure);
                    }
                }
            }
        }
        true
    }
}

struct DiagnosticRow {
    label: String,
    value: String,
    error: bool,
}

fn diagnostic_label(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty() && !value.contains(['\\', '/']) && !value.chars().any(char::is_control)).then_some(value)
}

impl DiagnosticRow {
    fn info(label: String, value: String) -> Self {
        Self { label, value, error: false }
    }

    fn setting(label: String, supported: bool, confirmed: Option<String>, reading: bool, write_failed: bool) -> Self {
        let (mut value, read_failed) = if !supported {
            (tr("Not supported by this profile"), false)
        } else if let Some(confirmed) = confirmed {
            (format!("{} · {confirmed}", tr("Read")), false)
        } else if reading {
            (tr("Loading..."), false)
        } else {
            (tr("Could not read"), true)
        };
        if write_failed {
            value.push_str(" · ");
            value.push_str(&tr("Write not confirmed"));
        }
        Self { label, value, error: read_failed || write_failed }
    }

    fn from_view(label: String, supported: bool, setting: MouseSetting, view: &MouseSettingView) -> Self {
        let value = view.confirmed.map(|value| mouse_setting_label(setting, value));
        Self::setting(label, supported, value, view.pending.is_some_and(|(_, set)| set.is_none()), supported && view.available && view.failed)
    }
}

struct Dash {
    hwnd: HWND,
    /// The theme of the user's look; its accent is the shown device's colour.
    theme: Theme,
    look: crate::settings::DashboardLook,
    /// The background as last painted, with the theme it belongs to.
    backdrop: Option<(&'static str, COLORREF, Buffer)>,
    s: f32,
    fonts: Fonts,
    settings_open: bool,
    overview: widget_overview::State,
    addons_open: bool,
    lab: Option<Box<lab::Lab>>,
    prefs: preferences::State,
    choice: Option<choices::Choice>,
    scale_drag: Option<app_settings::ScaleDrag>,
    /// Where the window goes next: it is moved when nothing else uses this state.
    move_to: Option<RECT>,
    /// Everything except the hover crosshair; repainted only when `dirty`.
    base: Option<Buffer>,
    dirty: bool,
    /// The chart area with the crosshair, while the mouse is over the chart.
    overlay: Option<Buffer>,
    status: DeviceStatus,
    reported: String,
    /// Current and previously seen devices (status, reported name), in the order of their tiles.
    /// Empty only when BatteryHub knows none; `status` is one of them otherwise.
    devices: Vec<(DeviceStatus, String)>,
    strip: device_tiles::Strip,
    series: Vec<Point>,
    /// Earbuds: each bud's own history (empty otherwise).
    series_l: Vec<Point>,
    series_r: Vec<Point>,
    stats: Stats,
    tab: usize,
    /// History: the chosen period and the opened list (Some(true): sessions on power).
    range: usize,
    sessions_open: Option<bool>,
    /// The chart drawing itself in from the left.
    reveal: Tween,
    /// The welcome tour: the step shown (None: no tour), when it opened, when the step began.
    tour: Option<usize>,
    tour_started: std::time::Instant,
    tour_at: std::time::Instant,
    tour_exit: Option<std::time::Instant>,
    tour_prev: Option<usize>,
    tour_dir: i32,
    tour_done: bool,
    /// The tour waits for the user to change a setting: (the step, the settings as they were, when
    /// they were last looked at). And when the change was seen: "Excellent!", then the next step.
    tour_wait: Option<(usize, u64, std::time::Instant)>,
    tour_ok: Option<std::time::Instant>,
    /// The window as it looks under the tour, so the tour's frames do not redraw it.
    under: Option<Vec<u32>>,
    /// Where the working panel lies in the window, and the buffer its section is drawn into.
    panel: RECT,
    body: Option<Buffer>,
    /// Height of what `render_scrolled` drew last, and of the panel of a mouse for its settings.
    content_height: i32,
    fitted_height: Option<i32>,
    /// How high the panel can be in this window.
    panel_room: i32,
    /// The free part of the header, which moves the window.
    drag: RECT,
    /// Width of the text in the footer.
    footer_room: i32,
    hits: Hits,
    hover: Option<u32>,
    tracking: bool,
    /// The charts' plot areas (px), time ranges and series (0 device, 1 left bud, 2 right bud).
    charts: Vec<(RECT, u64, u64, u8)>,
    mouse: Option<POINT>,
    sound: headphones::Panel,
    tuning: tuning::Panel,
    keyboard: keyboard::Panel,
    /// The keyboard as it was drawn last, and the field its functions are searched with.
    picture: Option<(keys::Seal, Buffer)>,
    /// The same keys with their light on.
    lit_picture: Option<(keys::Seal, Buffer)>,
    motion: motion::Motion,
    /// The control the keyboard is on, whether that shows, and the one Enter was pressed on.
    focus: Option<u32>,
    focus_shown: bool,
    activated: Option<u32>,
    /// Every area of the scrolled content, also out of view: id, top and bottom in the visible part.
    motion_content: Vec<(u32, i32, i32)>,
    search_edit: Option<HWND>,
    scroll_body: Option<Buffer>,
    panel_scroll: i32,
    panel_scroll_max: i32,
    diagnostics_expanded: bool,
    /// "How these figures are made" is open.
    method_open: bool,
    /// Scroll to what was just opened with the next painting.
    panel_reveal: bool,
    diagnostics_copied: Option<bool>,
    /// The field that edits a stage's value, with the stage's token.
    dpi_editor: Option<(HWND, u8)>,
    dpi_slider: DpiSliderInteraction,
    dpi_slider_focus: Option<u8>,
    dpi_input_invalid: bool,
    dpi_write_ticket: u32,
    pending_dpi_write: Option<PendingDpiWrite>,
    known_dpi_connections: HashSet<(u16, u16)>,
    polling_rate: MouseSettingView,
    host_control: MouseSettingView,
    lift_off: MouseSettingView,
    lift_off_refresh_timer: bool,
    lift_off_pair: MouseSettingView,
    lift_off_slider: LiftOffSliderInteraction,
    lift_off_editor: LiftOffMode,
    confirmed_lift_off_mode: Option<LiftOffMode>,
    sleep_slider: sleep_slider::SleepSlider,
    auto_sleep: MouseSettingView,
    low_battery_threshold: MouseSettingView,
    dpi_write_error: Option<String>,
    dpi_needs_second_stage: bool,
}

thread_local! {
    static DASH: RefCell<Option<Dash>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Dash) -> R) -> Option<R> {
    DASH.with(|d| d.try_borrow_mut().ok().and_then(|mut d| d.as_mut().map(f)))
}

impl Dash {
    fn new(hwnd: HWND, status: DeviceStatus, reported: String, theme: Theme, s: f32, tab: usize) -> Self {
        let tab = if has_section(&status, tab) { tab } else { BATTERY_TAB };
        let known_dpi_connections = dpi_reported_on(&status).into_iter().collect();
        Self {
            hwnd,
            theme,
            look: Default::default(),
            backdrop: None,
            s,
            fonts: Fonts::default(),
            settings_open: false,
            overview: Default::default(),
            addons_open: false,
            lab: None,
            prefs: Default::default(),
            choice: None,
            scale_drag: None,
            move_to: None,
            base: None,
            dirty: true,
            overlay: None,
            devices: vec![(status.clone(), reported.clone())],
            strip: Default::default(),
            status,
            reported,
            series: Vec::new(),
            series_l: Vec::new(),
            series_r: Vec::new(),
            stats: Stats::default(),
            tab,
            range: 1,
            sessions_open: None,
            reveal: Tween::new(0.0),
            tour: None,
            tour_started: std::time::Instant::now(),
            tour_at: std::time::Instant::now(),
            tour_exit: None,
            tour_prev: None,
            tour_dir: 1,
            tour_done: false,
            tour_wait: None,
            tour_ok: None,
            under: None,
            panel: RECT::default(),
            body: None,
            content_height: 0,
            fitted_height: None,
            panel_room: 0,
            drag: RECT::default(),
            footer_room: 0,
            hits: Hits::default(),
            hover: None,
            tracking: false,
            charts: Vec::new(),
            mouse: None,
            sound: headphones::Panel::default(),
            tuning: tuning::Panel::default(),
            keyboard: keyboard::Panel::default(),
            picture: None,
            lit_picture: None,
            motion: Default::default(),
            focus: None,
            focus_shown: false,
            activated: None,
            motion_content: Vec::new(),
            search_edit: None,
            scroll_body: None,
            panel_scroll: 0,
            panel_scroll_max: 0,
            diagnostics_expanded: false,
            method_open: false,
            panel_reveal: false,
            diagnostics_copied: None,
            dpi_editor: None,
            dpi_slider: DpiSliderInteraction::Idle,
            dpi_slider_focus: None,
            dpi_input_invalid: false,
            dpi_write_ticket: 0,
            pending_dpi_write: None,
            known_dpi_connections,
            polling_rate: MouseSettingView::default(),
            host_control: MouseSettingView::default(),
            lift_off: MouseSettingView::default(),
            lift_off_refresh_timer: false,
            lift_off_pair: MouseSettingView::default(),
            lift_off_slider: LiftOffSliderInteraction::Idle,
            lift_off_editor: LiftOffMode::Single,
            confirmed_lift_off_mode: None,
            sleep_slider: Default::default(),
            auto_sleep: MouseSettingView::default(),
            low_battery_threshold: MouseSettingView::default(),
            dpi_write_error: None,
            dpi_needs_second_stage: false,
        }
    }

    fn px(&self, v: f32) -> i32 {
        (v * self.s).round() as i32
    }

    fn load_history(&mut self) {
        // (Tests have no window and never read the user's file.)
        let path = (!self.hwnd.0.is_null()).then(|| history::History::path(EDITION));
        let h = path.and_then(|path| std::fs::read(path).ok()).map(|b| history::History::decode(&b)).unwrap_or_default();
        // Of the other devices only what their tiles show is kept.
        self.load_days(&h);
        self.series = h.series(&self.status.key);
        self.series_l = h.series(&format!("{}#L", self.status.key));
        self.series_r = h.series(&format!("{}#R", self.status.key));
        self.recompute();
    }

    fn recompute(&mut self) {
        let current = self.status.has_live_state().then_some((self.status.percent, self.status.charging && !self.status.is_full()));
        self.stats = stats::compute(&self.series, current);
        self.dirty = true;
    }

    /// Something has changed: the next painting shows it, and what is on screen turns into that.
    fn invalidate(&mut self) {
        self.dirty = true;
        self.motion.soft = true;
        if !self.hwnd.0.is_null() {
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
        }
    }

    fn set_tab(&mut self, tab: usize) {
        // 200 and up: an add-on's settings (the taskbar's menu asks for them).
        if tab >= ADDON_TABS {
            addons_page::show(self, tab - ADDON_TABS);
            return;
        }
        if keyboard::tools(&self.status.key) && tab != 3 { return; }
        let tab = if tab == FORMER_STATISTICS_TAB { BATTERY_TAB } else { tab };
        if tab == self.tab {
            self.sync_device_settings(true);
            return;
        }
        if !has_section(&self.status, tab) {
            return;
        }
        self.cancel_mouse_slider();
        self.dpi_slider_focus = None;
        self.close_dpi_edit();
        self.hits.clear();
        self.hover = None;
        self.tab = tab;
        self.sessions_open = None;
        self.panel_scroll = 0;
        self.panel_scroll_max = 0;
        self.diagnostics_expanded = false;
        self.panel_reveal = false;
        self.diagnostics_copied = None;
        self.dpi_needs_second_stage = false;
        self.lift_off_editor = LiftOffMode::Single;
        self.confirmed_lift_off_mode = None;
        self.update_dpi_watch();
        self.sync_device_settings(false);
        self.reveal = Tween::new(1.0);
        self.invalidate();
    }

    fn replace_status(&mut self, status: DeviceStatus, reported: String) {
        let changed_connection = self.status.key != status.key || self.status.hw != status.hw;
        if changed_connection || !status.has_live_state() {
            self.cancel_lift_off_slider();
            self.cancel_sleep();
        }
        if changed_connection {
            self.sleep_slider.resume = None;
            // A list of the other mouse's values; the list of themes may stay.
            if self.choice.as_ref().is_some_and(|choice| choice.chosen != choices::Chosen::Theme) {
                self.choice = None;
            }
            self.hits.clear();
            self.hover = None;
            self.dpi_write_error = None;
            self.panel_scroll = 0;
            self.diagnostics_copied = None;
            self.lift_off_editor = LiftOffMode::Single;
        }
        let stage_count = |s: &DeviceStatus| s.live_mouse_dpi().map(|dpi| dpi.stages.len());
        if changed_connection || stage_count(&status) != stage_count(&self.status) {
            self.dpi_slider_focus = None;
        }
        if changed_connection || status.has_live_state() != self.status.has_live_state() {
            self.confirmed_lift_off_mode = None;
        }
        if changed_connection || status.live_mouse_dpi().is_none_or(|dpi| dpi.stages.len() != 1) {
            self.dpi_needs_second_stage = false;
        }
        if matches!(self.dpi_slider, DpiSliderInteraction::Dragging(_))
            && (changed_connection || self.status.live_mouse_dpi() != status.live_mouse_dpi())
        {
            self.cancel_dpi_slider();
        }
        if let Some((_, token)) = self.dpi_editor {
            // The field belongs to the active stage and goes when another one becomes it.
            let active = |s: &DeviceStatus| s.live_mouse_dpi().and_then(|dpi| dpi.stages.get(dpi.active)).map(|stage| stage.0);
            if changed_connection || active(&status) != Some(token) {
                self.close_dpi_edit();
            }
        }
        self.known_dpi_connections.extend(dpi_reported_on(&status));
        self.status = status;
        self.reported = reported;
        if !has_section(&self.status, self.tab) {
            self.tab = BATTERY_TAB;
        }
        self.update_dpi_watch();
        self.sync_device_settings(false);
    }

    fn mouse_profile(&self) -> MouseProfile {
        mouse_profile(&self.status, self.status.hw.is_some_and(|hw| self.known_dpi_connections.contains(&hw)))
    }

    fn sync_device_settings(&mut self, reread: bool) {
        self.sync_tuning(reread);
        self.sync_keyboard(reread);
        self.sync_sound(reread);
        let live = self.mouse_tab_active() && self.status.has_live_state();
        if !live || (reread && self.lift_off.pending.is_none() && self.lift_off_pair.pending.is_none()) {
            self.confirmed_lift_off_mode = None;
        }
        let profile = self.mouse_profile();
        let watch_lift_off = live && self.status.hw == Some(VIPER_V2_PRO_RECEIVER) && !profile.lift_off_levels.is_empty();
        if watch_lift_off != self.lift_off_refresh_timer && !self.hwnd.0.is_null() {
            if watch_lift_off {
                self.lift_off_refresh_timer = unsafe { SetTimer(Some(self.hwnd), TIMER_LIFT_OFF_REFRESH, LIFT_OFF_REFRESH_MS, None) } != 0;
            } else {
                let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_LIFT_OFF_REFRESH) };
                self.lift_off_refresh_timer = false;
            }
        }
        let mut requested = false;
        for (setting, view) in [
            (MouseSetting::HostControl, &mut self.host_control),
            (MouseSetting::PollingRate, &mut self.polling_rate),
            (MouseSetting::LiftOff, &mut self.lift_off),
            (MouseSetting::LiftOffPair, &mut self.lift_off_pair),
            (MouseSetting::AutoSleep, &mut self.auto_sleep),
            (MouseSetting::LowBatteryThreshold, &mut self.low_battery_threshold),
        ] {
            let options = setting.options(profile);
            let device = self.status.hw.filter(|_| live && !options.is_empty()).map(|hw| (self.status.key.as_str(), hw));
            // Other mice: a first read the mouse did not answer (asleep) is asked again with the next
            // status, instead of leaving the buttons off until the tab is reopened.
            let retry = crate::drivers::mouse::handled_here(&self.status) && view.failed && !view.available;
            if let Some(ticket) = view.select_device(device, options, reread || retry) {
                requested = true;
                // A live status can arrive in a synchronous WM_COPYDATA from the taskbar.
                // Send our own request after returning to the dashboard's message loop.
                if !post_mouse_setting_request(self.hwnd, setting, ticket) {
                    view.finish(setting, ticket, MouseSettingReading::Failed);
                }
            }
        }
        if requested {
            self.invalidate();
        }
    }

    /// The switch read or set who controls the mouse: DPI and polling rate unlock (or lock) at
    /// once, not at the next status update.
    fn host_control_known(&mut self) {
        let app = self.host_control.confirmed.map(|v| v == crate::drivers::mouse::CONTROL_APP);
        if let (Some(app), Some(caps)) = (app, self.status.mouse.as_mut()) {
            crate::drivers::mouse::apply_host_control(caps, app);
        }
        self.sync_device_settings(false);
        self.invalidate();
    }

    fn refresh_lift_off(&mut self) {
        if !self.lift_off_refresh_timer
            || unsafe { IsIconic(self.hwnd).as_bool() || !IsWindowVisible(self.hwnd).as_bool() || !IsWindowEnabled(self.hwnd).as_bool() }
        {
            return;
        }
        if let Some(ticket) = self.lift_off.begin_lift_off_refresh()
            && !post_mouse_setting_request(self.hwnd, MouseSetting::LiftOff, ticket)
            && self.lift_off.finish_lift_off_refresh(MouseSettingReading::Failed)
        {
            self.invalidate();
        }
    }

    fn queue_mouse_setting_write(&mut self, setting: MouseSetting, value: u16, allow_mode_change: bool) {
        if matches!(setting, MouseSetting::LiftOff | MouseSetting::LiftOffPair)
            && [&self.lift_off, &self.lift_off_pair].into_iter().any(|view| view.pending.is_some_and(|(_, set)| set.is_some()))
        {
            return;
        }
        let view = match setting {
            MouseSetting::PollingRate => &mut self.polling_rate,
            MouseSetting::LiftOff => &mut self.lift_off,
            MouseSetting::LiftOffPair => &mut self.lift_off_pair,
            MouseSetting::AutoSleep => &mut self.auto_sleep,
            MouseSetting::LowBatteryThreshold => &mut self.low_battery_threshold,
            MouseSetting::HostControl => &mut self.host_control,
        };
        if setting == MouseSetting::LiftOff && view.confirmed.is_none() && !allow_mode_change {
            return;
        }
        let allow_current_value = setting == MouseSetting::LiftOffPair && self.confirmed_lift_off_mode != Some(LiftOffMode::Separate);
        let Some(ticket) = view.begin_request(Some(value), allow_current_value) else { return };
        if !post_mouse_setting_request(self.hwnd, setting, ticket) {
            view.finish(setting, ticket, MouseSettingReading::Failed);
        }
        self.invalidate();
    }

    fn mouse_tab_active(&self) -> bool {
        self.tab == MOUSE_TAB as usize && !self.sound_tab_active() && !self.keyboard_tab_active()
    }

    fn update_dpi_watch(&self) {
        if self.hwnd.0.is_null() {
            return;
        }
        unsafe {
            if self.mouse_tab_active() {
                let _ = SetPropW(self.hwnd, DPI_VIEW_PROP, Some(windows::Win32::Foundation::HANDLE(1_usize as *mut c_void)));
            } else {
                let _ = RemovePropW(self.hwnd, DPI_VIEW_PROP);
            }
        }
    }

    fn select_device(&mut self, i: usize) -> bool {
        let Some((status, reported)) = self.devices.get(i).cloned() else { return false };
        if status.key == self.status.key {
            return false;
        }
        self.replace_status(status, reported);
        self.hits.clear();
        self.hover = None;
        true
    }

    fn dpi_stage_device(&self, token: u8) -> Option<&str> {
        let dpi = self.editable_dpi()?;
        dpi.can_select_stage(token).then_some(&self.status.key)
    }

    fn editable_dpi(&self) -> Option<&DpiState> {
        if !self.mouse_tab_active() || !self.mouse_profile().dpi.is_some_and(|dpi| dpi.editable) || self.pending_dpi_write_for_device().is_some() {
            return None;
        }
        self.status.live_mouse_dpi()
    }

    fn pending_dpi_write_for_device(&self) -> Option<&PendingDpiWrite> {
        self.pending_dpi_write.as_ref().filter(|pending| pending.key == self.status.key && pending.hw == self.status.hw)
    }

    fn begin_dpi_write(&mut self, change: DpiDashboardChange, slider_preview: Option<(u8, u16)>) -> Option<(u32, String, u8)> {
        if self.pending_dpi_write.is_some() {
            return None;
        }
        let before = self.editable_dpi()?.clone();
        let count = before.stages.len();
        if !crate::drivers::mouse::dpi_change_allowed(&self.status, change, &before) {
            return None;
        }
        self.dpi_write_ticket = self.dpi_write_ticket.wrapping_add(1).max(1);
        let key = self.status.key.clone();
        self.pending_dpi_write = Some(PendingDpiWrite { ticket: self.dpi_write_ticket, key: key.clone(), hw: self.status.hw, before, slider_preview });
        self.dpi_write_error = None;
        Some((self.dpi_write_ticket, key, count as u8))
    }

    fn finish_dpi_write(&mut self, ticket: u32, success: bool) -> bool {
        if self.pending_dpi_write.as_ref().is_none_or(|pending| pending.ticket != ticket) {
            return false;
        }
        let pending = self.pending_dpi_write.take().unwrap();
        if !success {
            if self.status.key == pending.key && self.status.hw == pending.hw && self.status.connected && !self.status.asleep {
                self.status.dpi = Some(pending.before.clone());
            }
            if let Some((status, _)) = self.devices.iter_mut().find(|(status, _)| status.key == pending.key && status.hw == pending.hw && status.connected && !status.asleep) {
                status.dpi = Some(pending.before);
            }
            if self.status.key == pending.key && self.status.hw == pending.hw {
                self.dpi_write_error = Some(pending.key);
            }
        }
        true
    }

    fn finish_dpi_mode_without_saved_stages(&mut self, ticket: u32) -> bool {
        let current = self.pending_dpi_write_for_device().is_some_and(|pending| pending.ticket == ticket);
        if !self.finish_dpi_write(ticket, true) {
            return false;
        }
        if current && self.editable_dpi().is_some_and(|dpi| dpi.stages.len() == 1) {
            self.dpi_needs_second_stage = true;
        }
        true
    }

    fn dpi_value(&self, token: u8) -> Option<u16> {
        self.editable_dpi()?.stages.iter().find(|stage| stage.0 == token).map(|stage| stage.1)
    }

    fn start_dpi_slider(&mut self, x: i32, y: i32) -> bool {
        if matches!(self.dpi_slider, DpiSliderInteraction::Dragging(_)) {
            return true;
        }
        self.dpi_slider = DpiSliderInteraction::Idle;
        if self.dpi_slider_focus.take().is_some() {
            self.invalidate();
        }
        let Some(id) = self.hits.at(x, y).filter(|id| (ID_DPI_SLIDER..ID_DEVICE).contains(id)) else { return false };
        let token = (id - ID_DPI_SLIDER) as u8;
        let Some(original) = self.dpi_value(token) else { return false };
        let Some(r) = self.hits.rect_of(id) else { return false };
        let Some(options) = self.mouse_profile().dpi else { return false };
        let track = DpiTrack::new(r, self.px(8.0), options);
        if track.left >= track.right {
            return false;
        }
        self.close_dpi_edit();
        self.dpi_write_error = None;
        self.dpi_slider_focus = Some(token);
        self.dpi_slider = DpiSliderInteraction::Dragging(DpiDrag::new(token, track, original, x, self.px(9.0)));
        self.invalidate();
        true
    }

    fn step_dpi_slider(&self, increase: bool) -> Option<DpiDashboardChange> {
        if matches!(self.dpi_slider, DpiSliderInteraction::Dragging(_)) {
            return None;
        }
        let token = self.dpi_slider_focus?;
        let current = self.dpi_value(token)?;
        let value = self.mouse_profile().dpi?.limits.adjacent(current, increase);
        (value != current).then_some(DpiDashboardChange::SetValue { token, value })
    }

    fn move_dpi_slider(&mut self, x: i32) -> bool {
        let DpiSliderInteraction::Dragging(drag) = &mut self.dpi_slider else { return false };
        if drag.move_to(x) {
            self.invalidate();
        }
        true
    }

    fn release_dpi_slider(&mut self, x: i32) -> DpiSliderInteraction {
        let mut interaction = std::mem::take(&mut self.dpi_slider);
        if let DpiSliderInteraction::Dragging(drag) = &mut interaction {
            drag.move_to(x);
            self.invalidate();
        }
        interaction
    }

    fn cancel_dpi_slider(&mut self) -> bool {
        if !matches!(self.dpi_slider, DpiSliderInteraction::Dragging(_)) {
            return false;
        }
        // Consume this gesture's button-up even if it ends over another control.
        self.dpi_slider = DpiSliderInteraction::Canceled;
        self.invalidate();
        unsafe {
            if !self.hwnd.0.is_null() && GetCapture() == self.hwnd {
                let _ = ReleaseCapture();
            }
        }
        true
    }

    fn start_lift_off_slider(&mut self, x: i32, y: i32) -> bool {
        if matches!(self.lift_off_slider, LiftOffSliderInteraction::Dragging(_)) {
            return true;
        }
        self.lift_off_slider = LiftOffSliderInteraction::Idle;
        let Some(id @ (ID_LIFT_HEIGHT | ID_LANDING_HEIGHT)) = self.hits.at(x, y) else { return false };
        let Some(mut bounds) = self.hits.rect_of(id) else { return false };
        let Some(before) = self.lift_off_pair.confirmed else { return false };
        let choices = lift_off_choices(self.lift_off_pair.options, before, id);
        let Some(range) = lift_off_axis_bounds(self.lift_off_pair.options, id) else { return false };
        bounds.left += self.px(8.0);
        bounds.right -= self.px(8.0);
        if choices.len() < 2 || bounds.left >= bounds.right || self.lift_off_pair.pending.is_some() {
            return false;
        }
        self.close_dpi_edit();
        let mut drag = LiftOffDrag { id, bounds, choices, range, before, preview: before };
        drag.update(x);
        self.lift_off_slider = LiftOffSliderInteraction::Dragging(drag);
        self.invalidate();
        true
    }

    fn move_lift_off_slider(&mut self, x: i32) -> bool {
        let LiftOffSliderInteraction::Dragging(drag) = &mut self.lift_off_slider else { return false };
        if drag.update(x) {
            self.invalidate();
        }
        true
    }

    fn release_lift_off_slider(&mut self, x: i32) -> LiftOffSliderInteraction {
        let mut interaction = std::mem::take(&mut self.lift_off_slider);
        if let LiftOffSliderInteraction::Dragging(drag) = &mut interaction {
            drag.update(x);
            self.invalidate();
        }
        interaction
    }

    /// The arrow keys on one of the two heights: the next one the mouse has.
    fn step_lift_off(&mut self, id: u32, up: bool) {
        let Some(before) = self.lift_off_pair.confirmed.filter(|_| self.lift_off_pair.pending.is_none()) else { return };
        let choices = lift_off_choices(self.lift_off_pair.options, before, id);
        let now = lift_off_axis_value(before, id);
        let next = if up {
            choices.iter().find(|pair| lift_off_axis_value(**pair, id) > now)
        } else {
            choices.iter().rev().find(|pair| lift_off_axis_value(**pair, id) < now)
        };
        if let Some(&pair) = next {
            self.queue_mouse_setting_write(MouseSetting::LiftOffPair, pair, false);
        }
    }

    fn cancel_lift_off_slider(&mut self) -> bool {
        if !matches!(self.lift_off_slider, LiftOffSliderInteraction::Dragging(_)) {
            return false;
        }
        self.lift_off_slider = LiftOffSliderInteraction::Canceled;
        self.invalidate();
        unsafe {
            if !self.hwnd.0.is_null() && GetCapture() == self.hwnd {
                let _ = ReleaseCapture();
            }
        }
        true
    }

    fn cancel_mouse_slider(&mut self) -> bool {
        self.cancel_sleep() || self.cancel_dpi_slider() || self.cancel_lift_off_slider() || self.cancel_light()
    }

    fn displayed_dpi(&self, token: u8, confirmed: u16) -> u16 {
        if let DpiSliderInteraction::Dragging(drag) = &self.dpi_slider && drag.token == token {
            return drag.value;
        }
        self.pending_dpi_write_for_device()
            .and_then(|pending| pending.slider_preview)
            .filter(|&(stage, _)| stage == token)
            .map_or(confirmed, |(_, preview)| preview)
    }

    fn prepare_dpi_edit(&mut self, token: u8) -> Option<HWND> {
        let (r, value) = (self.hits.rect_of(ID_DPI_VALUE + u32::from(token))?, self.dpi_value(token)?.to_string());
        let inset = self.px(1.0);
        let height = self.px(21.0);
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let edit = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("EDIT"),
                &HSTRING::from(value),
                WS_CHILD | WINDOW_STYLE((ES_NUMBER | ES_AUTOHSCROLL | ES_CENTER) as u32),
                r.left + inset,
                r.top + (r.bottom - r.top - height) / 2,
                r.right - r.left - 2 * inset,
                height,
                Some(self.hwnd),
                None,
                Some(hinst.into()),
                None,
            )
            .ok()?;
            self.dpi_editor = Some((edit, token));
            self.dpi_input_invalid = false;
            self.dpi_write_error = None;
            let font = self.fonts.get(self.px(14.0), 600, Face::Text);
            SendMessageW(edit, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(0)));
            SendMessageW(edit, EM_LIMITTEXT, Some(WPARAM(5)), None);
            self.invalidate();
            Some(edit)
        }
    }

    fn close_dpi_edit(&mut self) {
        if let Some((edit, _)) = self.dpi_editor.take() {
            self.dpi_input_invalid = false;
            let _ = unsafe { DestroyWindow(edit) };
            self.invalidate();
        }
    }

    fn update_statuses(&mut self, text: &str) {
        if keyboard::tools(&self.status.key) { return; }
        let before = self.devices.len();
        self.devices = text.lines().filter_map(decode_status).collect();
        if self.devices.len() != before {
            self.show_selected_tile();
        }
        self.known_dpi_connections.extend(self.devices.iter().filter_map(|(status, _)| dpi_reported_on(status)));
        let current = self.devices.iter().find(|(s, _)| s.key == self.status.key);
        if current.is_none_or(|(status, _)| !status.connected || status.asleep)
            && let Some(other_hw) = self.status.hw.and_then(viper_v2_pro_other_connection)
            && !self.reported.is_empty()
            && let Some(i) = self.devices.iter().position(|(status, reported)| {
                status.key != self.status.key && status.connected && !status.asleep && reported == &self.reported
                    && (status.hw == self.status.hw || status.hw == Some(other_hw))
            })
        {
            self.switch_device(i);
        } else if let Some((status, reported)) = current.cloned() {
            self.replace_status(status, reported);
        } else if !self.devices.is_empty() {
            // The shown device is gone: the first one that is there takes its place.
            let next = self.devices.iter().position(|(status, _)| status.connected).unwrap_or(0);
            self.switch_device(next);
        } else {
            self.cancel_mouse_slider();
            self.close_dpi_edit();
            self.replace_status(DeviceStatus { connected: false, percent: -1, ..Default::default() }, String::new());
            set_key_prop(self.hwnd, "");
            self.load_history();
        }
    }

    /// Shows another device (its tile was clicked, or the shown one is gone).
    fn switch_device(&mut self, i: usize) {
        if !self.select_device(i) {
            return;
        }
        set_title(self.hwnd, &self.status.name);
        set_key_prop(self.hwnd, &self.status.key);
        self.show_selected_tile();
        self.load_history();
        self.reveal = Tween::new(1.0);
        self.invalidate();
    }

    fn series_of(&self, which: u8) -> &[Point] {
        match which {
            1 => &self.series_l,
            2 => &self.series_r,
            _ => &self.series,
        }
    }

    /// Earbuds with each bud's history: two charts instead of one.
    fn two_charts(&self) -> bool {
        self.status.kind == DeviceKind::Earbuds && (!self.series_l.is_empty() || !self.series_r.is_empty())
    }

    /// The tour is moving: opening, a step changing, closing, or its lights still drifting.
    fn tour_busy(&self) -> bool {
        self.tour.is_some() && (self.tour_wait.is_some() || self.tour_ok.is_some() || self.tour_exit.is_some() || self.tour_started.elapsed().as_secs_f32() < 6.2 || self.tour_at.elapsed().as_secs_f32() < 0.6)
    }

    /// Something with a life of its own is on screen: the holiday animation, or the tour's first
    /// seconds and each step's slide.
    fn tour_go(&mut self, step: usize) {
        if step >= TOUR.len() {
            return;
        }
        self.tour_prev = self.tour.filter(|&old| old != step && self.tour_exit.is_none());
        self.tour_dir = if self.tour_prev.is_some_and(|old| step < old) { -1 } else { 1 };
        self.tour_exit = None;
        self.tour_done = false;
        self.tour = Some(step);
        self.tour_at = std::time::Instant::now();
        if self.tour_prev.is_none() {
            self.tour_started = self.tour_at;
        }
        self.start_anim();
        self.invalidate();
    }

    /// Closes the tour: the card fades out (and bursts into sparks after the last step).
    fn tour_finish(&mut self, celebrate: bool) {
        if self.tour.is_some() && self.tour_exit.is_none() {
            self.tour_exit = Some(std::time::Instant::now());
            self.tour_done = celebrate;
        }
        self.start_anim();
        self.invalidate();
    }

    /// The welcome tour: a card over the dimmed window, one step at a time, with soft lights
    /// rising behind it. The card fades and settles as one piece; each step's icon, title and text
    /// come in one after another, sliding the way the tour goes. Finishing bursts into sparks.
    /// While it is open it takes every click.
    fn tour_card(&mut self, b: &mut Buffer) {
        let Some(step) = self.tour else { return };
        let t = self.theme;
        let (w, h) = b.size();
        let since = self.tour_started.elapsed().as_secs_f32();
        let mut leaving = 0.0;
        if let Some(at) = self.tour_exit {
            leaving = (at.elapsed().as_secs_f32() / 0.45).min(1.0);
        }
        let fade_in = gui::ease_out((since / 0.4).min(1.0));
        let alpha = fade_in * (1.0 - gui::ease_out(leaving));
        b.rrect(0.0, 0.0, w as f32, h as f32, 0.0, t.bg, 0.72 * alpha);
        // Lights drifting up, calming down after a few seconds.
        let calm = (1.0 - (since - 4.0) / 2.0).clamp(0.0, 1.0);
        for i in 0..16u32 {
            let speed = (22.0 + rnd(i, 2) * 40.0) * self.s;
            let y = h as f32 - (since * speed + rnd(i, 5) * h as f32) % (h as f32 + 30.0) + 10.0;
            let x = rnd(i, 1) * w as f32 + (since * 0.6 + rnd(i, 4) * 6.28).sin() * 16.0 * self.s;
            let r = (3.0 + rnd(i, 3) * 6.0) * self.s;
            b.circle(x, y, r, t.accent, 0.22 * calm * alpha);
        }
        // The card settles from below with a small overshoot, and sinks a little when it leaves.
        let (cw, ch) = (self.px(520.0).min(w - self.px(24.0)), self.px(340.0));
        let rise = (1.0 - ease_out_back((since / 0.55).min(1.0))) * 34.0 + gui::ease_out(leaving) * 22.0;
        let r = rect((w - cw) / 2, (h - ch) / 2 + (rise * self.s) as i32, cw, ch);
        // What is behind the card, to blend it over as a whole.
        let behind: Vec<u32> = if alpha < 1.0 { b.px().to_vec() } else { Vec::new() };
        let bounds = rect(r.left - self.px(8.0), r.top - self.px(8.0), cw + self.px(16.0), ch + self.px(16.0));
        b.card(r.left as f32, r.top as f32, cw as f32, ch as f32, self.px(16.0) as f32, t.card, gui::mix(t.stroke, t.accent, 0.35));
        self.hits.clear();
        let u = self.tour_at.elapsed().as_secs_f32();
        let first = self.tour_prev.is_none();
        let age = if first { since } else { u };
        let dir = self.tour_dir as f32;
        let slide = 34.0 * self.s;
        // One element of the step: `delay` after the step began, it slides in from the side the
        // tour is heading to; the previous step slides away the other way meanwhile.
        let part = |delay: f32| {
            let k = gui::ease_out(((age - delay) / 0.38).clamp(0.0, 1.0));
            (k, ((1.0 - k) * slide * dir) as i32)
        };
        let cx = r.left + cw / 2;
        let ring = self.px(34.0) as f32;
        let cy = (r.top + self.px(70.0)) as f32;
        let (glyph, title, body) = if self.tour_ok.is_some() { (crate::ui::glyph::CHECK, n_("Excellent!"), n_("That's it, on to the next step.")) } else { TOUR[step] };
        let tf = self.fonts.get(self.px(24.0), 600, Face::Display);
        let bf = self.fonts.get(self.px(14.0), 400, Face::Text);
        let gf = self.fonts.get(self.px(30.0), 400, Face::Icons);
        let draw = |me: &mut Self, b: &mut Buffer, glyph: char, title: &str, body: &str, parts: [(f32, i32); 3]| {
            let (ik, idx) = parts[0];
            // The icon grows into place.
            let rr = ring * (0.7 + 0.3 * ease_out_back(ik));
            b.circle((cx + idx) as f32, cy, rr, gui::mix(t.card, t.accent, 0.16 * ik), 1.0);
            b.text(&glyph.to_string(), gf, gui::mix(t.card, t.accent, ik), rect(cx + idx - me.px(34.0), cy as i32 - me.px(34.0), me.px(68.0), me.px(68.0)), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            let (tk, tdx) = parts[1];
            b.text(title, tf, gui::mix(t.card, t.text, tk), rect(r.left + tdx + me.px(24.0), r.top + me.px(122.0), cw - me.px(48.0), me.px(36.0)), DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            let (bk, bdx) = parts[2];
            b.text(body, bf, gui::mix(t.card, t.dim, bk), rect(r.left + bdx + me.px(48.0), r.top + me.px(166.0), cw - me.px(96.0), me.px(80.0)), DT_CENTER | DT_WORDBREAK);
        };
        if let Some(old) = self.tour_prev.filter(|_| u < 0.3) {
            // The step just left: fades and slides out the opposite way.
            let k = gui::ease_out((u / 0.25).min(1.0));
            let off = (-dir * k * slide) as i32;
            let (og, ot, ob) = TOUR[old];
            let fade = 1.0 - k;
            draw(self, b, og, &tr(ot), &tr(ob), [(fade, off), (fade, off), (fade, off)]);
        }
        draw(self, b, glyph, &tr(title), &tr(body), [part(0.0), part(0.07), part(0.14)]);
        // Dots: the current step is a longer pill in the accent colour, gliding as it changes.
        let dots = TOUR.len() as i32;
        let (dw, dg) = (self.px(8.0), self.px(8.0));
        let long = self.px(22.0);
        let total = (dots - 1) * (dw + dg) + long;
        let mut x = r.left + (cw - total) / 2;
        let glide = gui::ease_out((u / 0.3).min(1.0));
        for n in 0..dots {
            let wd = if n as usize == step {
                dw + ((long - dw) as f32 * glide) as i32
            } else if Some(n as usize) == self.tour_prev && u < 0.3 {
                long - ((long - dw) as f32 * glide) as i32
            } else {
                dw
            };
            let on = n as usize == step;
            b.rrect(x as f32, (r.top + self.px(262.0)) as f32, wd as f32, dw as f32, dw as f32 / 2.0, if on { t.accent } else { t.track }, 1.0);
            x += wd + dg;
        }
        let (bw, bh) = (self.px(110.0), self.px(34.0));
        let by = r.bottom - bh - self.px(20.0);
        let last = step + 1 == TOUR.len();
        let next = rect(r.right - bw - self.px(24.0), by, bw, bh);
        gui::button(b, &mut self.fonts, &t, self.s, next, &tr(if last { n_("Start") } else { n_("Next") }), true, (self.hover == Some(ID_TOUR_NEXT)) as u8 as f32, true);
        self.hits.add(next, ID_TOUR_NEXT);
        if TOUR_CHANGES.contains(&step) && self.tour_ok.is_none() {
            let change = rect(r.left + (cw - bw) / 2, by, bw, bh);
            gui::button(b, &mut self.fonts, &t, self.s, change, &tr("Change it"), false, (self.hover == Some(ID_TOUR_CHANGE)) as u8 as f32, true);
            self.hits.add(change, ID_TOUR_CHANGE);
        }
        if step > 0 {
            let back = rect(r.left + self.px(24.0), by, bw, bh);
            gui::button(b, &mut self.fonts, &t, self.s, back, &tr("Back"), false, (self.hover == Some(ID_TOUR_BACK)) as u8 as f32, true);
            self.hits.add(back, ID_TOUR_BACK);
        }
        let close = rect(r.right - self.px(90.0), r.top + self.px(12.0), self.px(80.0), self.px(28.0));
        let sf = self.fonts.get(self.px(13.0), 400, Face::Text);
        b.text(&tr("Close"), sf, if self.hover == Some(ID_TOUR_CLOSE) { t.text } else { t.faint }, close, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        self.hits.add(close, ID_TOUR_CLOSE);
        // The whole card blended over what was behind it.
        if alpha < 1.0 {
            let (x0, x1) = (bounds.left.max(0) as usize, (bounds.right.min(w)).max(0) as usize);
            let (y0, y1) = (bounds.top.max(0) as usize, (bounds.bottom.min(h)).max(0) as usize);
            let px = b.px();
            let wu = w as usize;
            let k = (alpha.clamp(0.0, 1.0) * 256.0) as u32;
            for yy in y0..y1 {
                for xx in x0..x1 {
                    let (o, n) = (behind[yy * wu + xx], px[yy * wu + xx]);
                    let mixc = |sh: u32| (((o >> sh) & 0xFF) * (256 - k) + ((n >> sh) & 0xFF) * k) >> 8;
                    px[yy * wu + xx] = (mixc(16) << 16) | (mixc(8) << 8) | mixc(0);
                }
            }
        }
        if self.tour_exit.is_some() {
            self.hits.clear();
            if self.tour_done {
                // Finishing with Start: sparks fly out from the card.
                let out = gui::ease_out(leaving);
                for i in 0..36u32 {
                    let ang = rnd(i, 1) * std::f32::consts::TAU;
                    let dist = (60.0 + rnd(i, 2) * 220.0) * out * self.s;
                    let rad = (2.0 + rnd(i, 3) * 4.0) * self.s * (1.0 - leaving);
                    b.circle(cx as f32 + ang.cos() * dist, (r.top + ch / 2) as f32 + ang.sin() * dist, rad, t.accent, 0.9 * (1.0 - leaving));
                }
            }
        }
    }

    /// While the tour waits for a change: what to do, in a small card at the window's corner.
    fn tour_corner(&mut self, b: &mut Buffer) {
        let Some(step) = self.tour else { return };
        let t = self.theme;
        let (w, h) = b.size();
        let (cw, ch) = (self.px(300.0), self.px(120.0));
        // It glides in from the right edge.
        let k = gui::ease_out((self.tour_at.elapsed().as_secs_f32() / 0.35).min(1.0));
        let r = rect(w - cw - self.px(20.0) + ((1.0 - k) * self.px(40.0) as f32) as i32, h - ch - self.px(20.0), cw, ch);
        b.card(r.left as f32, r.top as f32, cw as f32, ch as f32, self.px(14.0) as f32, t.card, gui::mix(t.stroke, t.accent, 0.5));
        let (glyph, title, body) = TOUR[step];
        let tf = self.fonts.get(self.px(14.0), 600, Face::Text);
        let bf = self.fonts.get(self.px(12.0), 400, Face::Text);
        let gf = self.fonts.get(self.px(18.0), 400, Face::Icons);
        b.text(&glyph.to_string(), gf, t.accent, rect(r.left + self.px(14.0), r.top + self.px(10.0), self.px(26.0), self.px(26.0)), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        b.text(&tr(title), tf, t.text, rect(r.left + self.px(46.0), r.top + self.px(10.0), cw - self.px(60.0), self.px(26.0)), DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        b.text(&tr(body), bf, t.dim, rect(r.left + self.px(14.0), r.top + self.px(40.0), cw - self.px(28.0), self.px(48.0)), DT_LEFT | DT_WORDBREAK);
        let back = rect(r.right - self.px(150.0) - self.px(12.0), r.bottom - self.px(34.0), self.px(150.0), self.px(26.0));
        gui::button(b, &mut self.fonts, &t, self.s, back, &tr("Back to the tour"), false, (self.hover == Some(ID_TOUR_RETURN)) as u8 as f32, true);
        self.hits.add(back, ID_TOUR_RETURN);
    }

    /// One frame of the tour; true while it still moves.
    fn tour_step(&mut self) -> bool {
        if let Some((step, was, at)) = self.tour_wait
            && at.elapsed().as_millis() >= 400
        {
            if settings_fingerprint() != was {
                (self.tour_wait, self.tour_ok) = (None, Some(std::time::Instant::now()));
                self.tour_go(step);
            } else {
                self.tour_wait = Some((step, was, std::time::Instant::now()));
            }
        }
        if let (Some(at), Some(step)) = (self.tour_ok, self.tour)
            && at.elapsed().as_secs_f32() >= 1.5
        {
            self.tour_ok = None;
            if step + 1 < TOUR.len() {
                self.tour_go(step + 1);
            }
        }
        let busy = self.tour_busy();
        if busy {
            self.dirty = true;
        }
        busy
    }

    fn start_anim(&self) {
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_ANIM, 15, None);
        }
    }

    fn client(&self) -> (i32, i32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        (rc.right - rc.left, rc.bottom - rc.top)
    }

    // ---- painting --------------------------------------------------------------------------

    fn render(&mut self) {
        // Minimized it is a title bar's size: nothing is laid out for that, or the window would come
        // back with room for tiles in many rows.
        if unsafe { IsIconic(self.hwnd) }.as_bool() {
            return;
        }
        let (w, h) = self.client();
        self.step_scroll();
        let kept = self.keep_shown((w, h));
        if self.base.as_ref().is_none_or(|b| b.size() != (w, h)) {
            self.base = Buffer::new(w, h);
            self.overlay = None;
        }
        let Some(mut b) = self.base.take() else { return };
        // Ended here and not while drawing the card: the whole window is painted again, with its hit areas.
        if self.tour_exit.is_some_and(|at| at.elapsed().as_secs_f32() >= 0.45) {
            (self.tour, self.tour_exit) = (None, None);
        }
        if self.tour_wait.is_some() && self.tour_exit.is_none() {
            // Waiting for the change: the window is as usual, the tour is a small card in the corner.
            self.under = None;
            self.paint(&mut b, w, h);
            self.tour_corner(&mut b);
            self.base = Some(b);
            self.dirty = false;
            return;
        }
        if let Some(under) = self.under.as_ref().filter(|u| self.tour.is_some() && u.len() == b.px().len()) {
            b.px().copy_from_slice(under);
            self.hits.clear();
            self.tour_card(&mut b);
            self.base = Some(b);
            self.dirty = false;
            return;
        }
        self.under = None;
        self.paint(&mut b, w, h);
        if self.tour.is_some() {
            self.under = Some(b.px().to_vec());
            self.tour_card(&mut b);
            self.base = Some(b);
            self.dirty = false;
            return;
        }
        // What was clicked lies under the pointer still, or something else does now.
        if self.hover.is_none()
            && let Some(id) = self.mouse.and_then(|m| self.hits.at(m.x, m.y)).filter(|id| focus::is_button(*id))
        {
            self.hover = Some(id);
            self.paint(&mut b, w, h);
        }
        self.base = Some(b);
        self.dirty = false;
        self.follow_shown(kept);
        self.place_search();
        self.start_breathing();
    }

    /// The whole window: header, devices, navigation and the working panel.
    fn paint(&mut self, b: &mut Buffer, w: i32, h: i32) {
        self.hits.clear();
        self.charts.clear();
        self.keyboard.fold.step();
        self.keyboard.lit_at = None;
        self.motion_content.clear();
        (self.motion.knobs, self.motion.settings) = Default::default();
        let shown = self.devices.iter().position(|(s, _)| s.key == self.status.key).unwrap_or(0);
        self.theme = self.theme.for_device(shown);
        self.paint_backdrop(b, w, h);
        let side = Shell::side(w, self.s);
        self.window_head(b, side, w);
        if self.settings_open {
            if self.lab.is_some() { self.draw_lab(b, w, h); } else { self.draw_preferences(b, w, h); }
            self.draw_choice(b, w, h);
            return;
        }
        if self.overview.open {
            self.draw_overview(b, w, h);
            return;
        }
        if self.addons_open {
            self.draw_addons(b, w, h);
            // The Components tab's lists open over it.
            self.draw_choice(b, w, h);
            return;
        }
        // The keyboard tools window has no devices and no other section.
        let tools = keyboard::tools(&self.status.key);
        let above = if tools {
            self.px(Shell::HEADER_TOP + Shell::HEADER_HEIGHT)
        } else {
            let top = self.px(Shell::DEVICES_TOP);
            self.draw_devices(b, side, top, w - 2 * side)
        };
        let shell = Shell::new(w, h, self.s, above, tools);
        if !tools {
            self.navigation(b, shell.nav);
            self.footer(b, shell.footer);
            let link = rect(shell.footer.left + self.px(12.0), shell.footer.top - self.px(28.0), shell.footer.right - shell.footer.left - self.px(12.0), self.px(22.0));
            if link.top > shell.nav.bottom {
                let f = self.fonts.get(self.px(12.0), 400, Face::Text);
                b.text(&tr("Quick tour"), f, if self.hover == Some(ID_TOUR_OPEN) { self.theme.text } else { self.theme.dim }, link, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
                self.hits.add(link, ID_TOUR_OPEN);
            }
        }
        self.draw_panel(b, shell.panel);
        // Over everything else, the topmost last.
        if self.choice.is_none() {
            self.device_tooltip(b, side, w);
            self.draw_help(b, w);
        }
        self.draw_choice(b, w, h);
    }

    /// The window's background, drawn anew only for another theme or size.
    fn paint_backdrop(&mut self, b: &mut Buffer, w: i32, h: i32) {
        let t = &self.theme;
        if self.backdrop.as_ref().is_none_or(|(name, bg, back)| (*name, *bg, back.size()) != (t.name, t.bg, (w, h))) {
            self.backdrop = Buffer::new(w, h).map(|mut back| {
                back.backdrop(t);
                (t.name, t.bg, back)
            });
        }
        self.backdrop_at(b, 0, 0);
    }

    /// Fills `b`, which belongs at (x, y) in the window, with the background there.
    fn backdrop_at(&self, b: &mut Buffer, x: i32, y: i32) {
        match &self.backdrop {
            Some((_, _, back)) => b.take_from(back, x, y),
            None => b.clear(self.theme.bg),
        }
    }

    /// The window's header: title, the period the devices are shown for, minimize and close.
    fn window_head(&mut self, b: &mut Buffer, side: i32, w: i32) {
        let t = self.theme;
        let tools = keyboard::tools(&self.status.key);
        let (top, h) = (self.px(Shell::HEADER_TOP), self.px(Shell::HEADER_HEIGHT));
        let line = DT_VCENTER | DT_SINGLELINE;
        let bw = self.px(34.0);
        let close = rect(w - side - bw, top, bw, h);
        let minimize = rect(close.left - self.px(2.0) - bw, top, bw, h);
        let gf = self.fonts.get(self.px(11.0), 400, Face::Icons);
        for (id, r, icon, fill, over) in [
            (ID_MINIMIZE, minimize, '\u{E921}', t.button, t.text),
            (ID_CLOSE, close, '\u{E8BB}', crate::ui::rgb(0xC4, 0x2B, 0x1C), crate::ui::rgb(255, 255, 255)),
        ] {
            let hover = self.hover == Some(id);
            if hover {
                b.rrect(r.left as f32, r.top as f32, bw as f32, h as f32, 8.0 * self.s, fill, 1.0);
            }
            b.text(&icon.to_string(), gf, if hover { over } else { t.dim }, r, DT_CENTER | line);
            self.hits.add(r, id);
        }
        let one = self.px(1.0).max(1);
        let divider = minimize.left - self.px(8.0) - one;
        let mut free_right = divider;
        if self.settings_open || self.overview.open || self.addons_open {
            let id = if self.settings_open { ID_PREFS_CLOSE } else if self.addons_open { addons_page::CLOSE } else { widget_overview::CLOSE };
            let f = self.fonts.get(self.px(14.0), 600, Face::Text);
            let label = tr("My devices");
            let back = rect(side, top, self.px(30.0) + b.measure(&label, f).cx, h);
            let c = if self.hover == Some(id) { t.hot } else { t.dim };
            b.text("\u{E72B}", gf, c, rect(side, top, self.px(20.0), h), DT_CENTER | line);
            b.text(&label, f, c, RECT { left: side + self.px(26.0), ..back }, DT_LEFT | line);
            self.hits.add(back, id);
            b.text("\u{E76C}", gf, t.faint, rect(back.right, top, self.px(32.0), h), DT_CENTER | line);
            let x = back.right + self.px(34.0);
            let section = if self.overview.open { tr("My taskbar") } else if self.addons_open { tr("Add-ons") } else if self.lab.is_some() { tr("Tests") } else { tr("Settings") };
            b.text(&section, f, t.text, rect(x, top, (divider - x).max(0), h), DT_LEFT | DT_END_ELLIPSIS | line);
            self.drag = rect(back.right, 0, (divider - back.right).max(0), top + h);
            return;
        }
        if !tools {
            b.fill(divider, top + (h - self.px(16.0)) / 2, one, self.px(16.0), t.stroke);
            let f = self.fonts.get(self.px(12.0), 400, Face::Text);
            let cf = self.fonts.get(self.px(14.0), 400, Face::Icons);
            let label = tr("Last 24 hours");
            let lw = b.measure(&label, f).cx + 1;
            let x = divider - self.px(13.0) - lw;
            b.text(&label, f, t.dim, rect(x, top, lw, h), DT_LEFT | line);
            free_right = x - self.px(20.0);
            b.text("\u{E823}", cf, t.dim, rect(free_right, top, self.px(14.0), h), DT_CENTER | line);
            free_right = self.lab_button(b, free_right, top, h);
            free_right = self.head_button(b, free_right, top, h, addons_page::OPEN, "\u{EA86}", n_("Add-ons"));
            free_right = self.head_button(b, free_right, top, h, widget_overview::OPEN, "\u{E7F4}", n_("My taskbar"));
        }
        let tf = self.fonts.get(self.px(17.0), 600, Face::Text);
        let title = if tools { self.status.name.clone() } else { tr("My devices") };
        let tw = b.measure(&title, tf).cx.min((free_right - side).max(0));
        b.text(&title, tf, t.text, rect(side, top, tw + 1, h), DT_LEFT | DT_END_ELLIPSIS | line);
        let left = side + tw + self.px(6.0);
        self.drag = RECT { left, top: 0, right: (free_right - self.px(6.0)).max(left), bottom: top + h };
    }

    /// Battery, History and Configure on the left of the panel.
    fn navigation(&mut self, b: &mut Buffer, area: RECT) {
        let t = self.theme;
        let (w, h) = (area.right - area.left, self.px(Shell::NAV_ITEM));
        let f = self.fonts.get(self.px(14.0), 600, Face::Text);
        let gf = self.fonts.get(self.px(17.0), 400, Face::Icons);
        for (i, &(tab, name, icon)) in sections_for(&self.status).iter().enumerate() {
            let r = rect(area.left, area.top + i as i32 * self.px(Shell::NAV_ITEM + Shell::NAV_GAP), w, h);
            let id = ID_TAB + tab as u32;
            let (fill, c) = if tab == self.tab {
                (Some(if t.dark { gui::mix(t.bg, t.accent, 0.11) } else { gui::mix(t.panel, t.accent, 0.09) }), t.accent)
            } else if self.hover == Some(id) {
                (Some(t.button), t.text)
            } else {
                (None, t.dim)
            };
            if let Some(fill) = fill {
                b.rrect(r.left as f32, r.top as f32, w as f32, h as f32, 11.0 * self.s, fill, 1.0);
            }
            let icon_r = rect(r.left + self.px(14.0), r.top, self.px(18.0), h);
            if tab == BATTERY_TAB {
                let size = self.px(18.0);
                draw_outline(b, &BATTERY_ICON, icon_r.left as f32, (r.top + (h - size) / 2) as f32, size as f32, 1.75, c);
            } else {
                b.text(&icon.to_string(), gf, c, icon_r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            let x = icon_r.right + self.px(11.0);
            b.text(&tr(name), f, c, rect(x, r.top, r.right - x, h), DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            self.hits.add(r, id);
        }
    }

    /// The program's name under the navigation: the whole of it opens the app settings.
    fn footer(&mut self, b: &mut Buffer, r: RECT) {
        let t = self.theme;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let hover = self.hover == Some(ID_SETTINGS);
        if self.settings_open || hover {
            let fill = if self.settings_open { gui::mix(t.bg, t.hot, 0.11) } else { t.button };
            b.rrect(r.left as f32, r.top as f32, w as f32, h as f32, 11.0 * self.s, fill, 1.0);
        }
        self.hits.add(r, ID_SETTINGS);
        let icon = self.px(26.0);
        let x = r.left + self.px(12.0);
        draw_outline(b, &CHARGING_BATTERY_ICON, x as f32, (r.top + (h - icon) / 2) as f32, icon as f32, 2.1, t.hot);
        let gear = rect(r.right - self.px(30.0), r.top, self.px(18.0), h);
        let gf = self.fonts.get(self.px(17.0), 400, Face::Icons);
        let c = if self.settings_open { t.hot } else if hover { t.text } else { t.dim };
        b.text("\u{E713}", gf, c, gear, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        let x = x + icon + self.px(10.0);
        let room = gear.left - self.px(4.0) - x;
        self.footer_room = room;
        let (nf, sf) = (self.fonts.get(self.px(15.0), 600, Face::Text), self.fonts.get(self.px(12.0), 400, Face::Text));
        let flags = DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS;
        let middle = r.top + h / 2;
        b.text("BatteryHub", nf, t.text, rect(x, middle - self.px(19.0), room, self.px(20.0)), flags);
        b.text(&tr("Always free"), sf, t.dim, rect(x, middle + self.px(1.0), room, self.px(18.0)), flags);
    }

    /// The working panel: the section draws in the panel's own coordinates into its own buffer,
    /// and its hit areas and charts are then moved to where the panel lies in the window.
    fn draw_panel(&mut self, b: &mut Buffer, whole: RECT) {
        let mut area = whole;
        if self.tab == HISTORY_TAB && !self.devices.is_empty() {
            area.bottom = area.bottom.min(area.top + self.history_height());
        }
        self.panel_room = whole.bottom - whole.top;
        let fitted = (self.mouse_tab_active() || self.keyboard_tab_active()) && !self.devices.is_empty();
        // What unfolds changes the height in every painting: known before, it is drawn only once.
        let grown = self.keyboard.fold.grown();
        self.fitted_height = self.fitted_height.map(|height| height + grown);
        if let Some(height) = self.fitted_height.filter(|_| fitted) {
            area.bottom = area.bottom.min(area.top + height);
        }
        self.panel = area;
        let (w, h) = (area.right - area.left, area.bottom - area.top);
        if w <= 0 || h <= 0 {
            return;
        }
        if self.body.as_ref().is_none_or(|body| body.size() != (w, h)) {
            self.body = Buffer::new(w, h);
        }
        let Some(mut body) = self.body.take() else { return };
        let t = self.theme;
        self.backdrop_at(&mut body, area.left, area.top);
        body.card(0.0, 0.0, w as f32, h as f32, PANEL_RADIUS * self.s, t.panel, t.stroke);
        let window_hits = std::mem::take(&mut self.hits);
        let window_mouse = self.mouse;
        self.mouse = window_mouse.map(|m| POINT { x: m.x - area.left, y: m.y - area.top });

        let (pad, y) = (self.px(PANEL_PAD), self.px(22.0));
        match self.tab {
            _ if self.devices.is_empty() => self.draw_no_devices(&mut body, w, h),
            BATTERY_TAB => {
                let (top, below) = (self.px(PANEL_INSET), self.px(battery_panel::BELOW));
                self.render_scrolled(&mut body, pad, top, below, Self::battery_tab);
            }
            HISTORY_TAB => self.history_tab(&mut body, pad, w),
            _ if self.keyboard_tab_active() => {
                let top = self.px(PANEL_INSET);
                self.render_scrolled(&mut body, pad, top, self.px(10.0), Self::keyboard_tab);
            }
            _ if self.sound_tab_active() => self.draw_sound(&mut body, pad, y, w),
            _ => self.render_mouse_body(&mut body, pad, self.px(PANEL_INSET)),
        }

        self.mouse = window_mouse;
        if fitted {
            let height = (self.content_height + 2 * self.px(PANEL_INSET)).max(self.px(397.0));
            if self.fitted_height != Some(height) {
                // Other settings than last time: once more at the right height.
                self.fitted_height = Some(height);
                self.hits = window_hits;
                self.charts.clear();
                self.body = Some(body);
                return self.draw_panel(b, whole);
            }
        }
        for (plot, ..) in &mut self.charts {
            *plot = gui::offset(*plot, area.left, area.top);
        }
        let panel_hits = std::mem::replace(&mut self.hits, window_hits);
        self.hits.append_at(panel_hits, area.left, area.top);
        unsafe {
            let _ = BitBlt(b.dc, area.left, area.top, w, h, Some(body.dc), 0, 0, SRCCOPY);
        }
        self.body = Some(body);
    }

    /// Updates the pointer and returns whether hover feedback requires repainting the base buffer.
    fn update_pointer(&mut self, mouse: Option<POINT>) -> bool {
        let previous_hover = self.hover;
        let previous_mouse = self.mouse;
        let hit = mouse.and_then(|m| self.hits.at(m.x, m.y));
        self.hover = hit;
        self.mouse = mouse;
        let chart_entry_or_exit = (hit.is_none() && is_chart(previous_hover)) || (previous_hover.is_none() && is_chart(hit));
        if hit == Some(headphones::LEVEL) && mouse.map(|p| p.x) != previous_mouse.map(|p| p.x) { return true; }
        if hit != previous_hover && (mouse.is_none() || !chart_entry_or_exit) {
            return true;
        }
        // A status update can move a tile under the stationary pointer. The tooltip is painted
        // against the latest layout, so use that same layout for the previous pointer position.
        let previous_hit = previous_mouse.and_then(|m| self.hits.at(m.x, m.y));
        self.device_tooltip_target(previous_hit) != self.device_tooltip_target(hit)
    }

    fn render_mouse_body(&mut self, b: &mut Buffer, pad: i32, top: i32) {
        // The margin above the first setting scrolls away with it.
        self.render_scrolled(b, pad, top, self.px(10.0), |d, b, pad, y, w| d.mouse_tab(b, pad, y + d.px(22.0 - PANEL_INSET), w));
    }

    /// Draws a section that can be higher than the panel: `draw` gets the buffer of the visible
    /// part, the margin, the y to start at and the width, and returns where it ended; `below` is
    /// left free after it. The rest of the window stays where it is.
    fn render_scrolled(&mut self, b: &mut Buffer, pad: i32, top: i32, below: i32, draw: fn(&mut Dash, &mut Buffer, i32, i32, i32) -> i32) {
        let (w, h) = b.size();
        let inset = self.px(PANEL_INSET);
        let height = h - top - inset;
        if height <= 0 {
            self.panel_scroll_max = 0;
            return;
        }
        if self.scroll_body.as_ref().is_none_or(|body| body.size() != (w, height)) {
            self.scroll_body = Buffer::new(w, height);
        }
        let Some(mut body) = self.scroll_body.take() else { return };
        let mut header_hits = std::mem::take(&mut self.hits);
        // Charts above the scrolling part stay as they are.
        let mut charts = std::mem::take(&mut self.charts);
        let reveal = std::mem::take(&mut self.panel_reveal);
        loop {
            self.hits.clear();
            self.charts.clear();
            body.clear(self.theme.panel);
            let end = draw(self, &mut body, pad, -self.panel_scroll, w);
            self.content_height = end + self.panel_scroll + below;
            self.panel_scroll_max = (self.content_height - height).max(0);
            let scroll = if reveal {
                let opened = if self.mouse_tab_active() { ID_DIAGNOSTICS } else { ID_METHOD };
                let heading = self.hits.rect_of(opened).map_or(0, |r| r.top + self.panel_scroll);
                let target = heading.min(self.panel_scroll_max);
                if self.look.animations && !self.hwnd.0.is_null() {
                    self.glide_panel(target);
                    self.panel_scroll.min(self.panel_scroll_max)
                } else {
                    target
                }
            } else {
                self.panel_scroll.min(self.panel_scroll_max)
            };
            if self.panel_scroll == scroll {
                break;
            }
            self.close_dpi_edit();
            self.panel_scroll = scroll;
        }
        self.motion_content = self.hits.iter().map(|(r, id)| (id, r.top, r.bottom)).collect();
        header_hits.append_viewport(std::mem::take(&mut self.hits), top, height);
        self.hits = header_hits;
        charts.extend(self.charts.drain(..).map(|(plot, from, to, which)| (gui::offset(plot, 0, top), from, to, which)));
        self.charts = charts;
        unsafe {
            let _ = BitBlt(b.dc, inset, top, w - 2 * inset, height, Some(body.dc), inset, 0, SRCCOPY);
        }
        self.scroll_body = Some(body);
    }

    fn scroll_panel(&mut self, target: i32) {
        self.motion.scroll = None;
        let target = target.clamp(0, self.panel_scroll_max);
        if target == self.panel_scroll {
            return;
        }
        self.cancel_mouse_slider();
        self.close_dpi_edit();
        self.dpi_slider_focus = None;
        self.panel_scroll = target;
        self.hits.clear();
        self.hover = None;
        self.invalidate();
    }

    fn toggle_diagnostics(&mut self) {
        self.diagnostics_expanded = !self.diagnostics_expanded;
        self.panel_reveal = self.diagnostics_expanded;
        self.diagnostics_copied = None;
        self.hits.clear();
        self.hover = None;
        self.invalidate();
    }

    fn diagnostic_rows(&self, profile: MouseProfile) -> Vec<DiagnosticRow> {
        // Use the product model, never the friendly alias, device key, serial or raw details.
        let model = profile.model.or_else(|| diagnostic_label(&self.reported)).map(str::to_owned).unwrap_or_else(|| tr("Unknown device"));
        let hw = self.status.hw.map(|(vid, pid)| format!("{vid:04X}:{pid:04X}")).unwrap_or_else(|| tr("Unknown"));
        let connection = profile.connection.or_else(|| diagnostic_label(&self.status.via)).map(tr).unwrap_or_else(|| tr("Unknown"));
        let dpi = self.pending_dpi_write_for_device().map(|pending| &pending.before).or_else(|| self.status.live_mouse_dpi());
        let dpi = dpi.and_then(|dpi| {
            let active = dpi.value()?;
            let values = dpi.stages.iter().map(|(_, dpi)| dpi.to_string()).collect::<Vec<_>>().join(" / ");
            Some(format!("{active} {} ({values})", tr("DPI")))
        });
        let [single, separate] = profile.lift_off_modes();
        let lift_off = if let Some(failure) = self.lift_off.lift_off_write_failure {
            DiagnosticRow { label: tr("Sensor lift-off"), value: lift_off_write_error(failure), error: true }
        } else if self.lift_off.refresh_failed {
            DiagnosticRow { label: tr("Sensor lift-off"), value: tr("Could not read"), error: true }
        } else if profile.lift_off_write_unconfirmed && self.lift_off.confirmed.is_none() {
            DiagnosticRow { label: tr("Sensor lift-off"), value: tr("Write not confirmed"), error: true }
        } else {
            let confirmed = if separate && (!single || self.confirmed_lift_off_mode == Some(LiftOffMode::Separate)) {
                self.lift_off_pair.confirmed.map(|pair| {
                    let [lift, landing] = pair.to_be_bytes();
                    format!("{} {lift} / {} {landing}", tr("Lift-off height"), tr("Landing height"))
                })
            } else {
                self.lift_off.confirmed.map(|value| mouse_setting_label(MouseSetting::LiftOff, value))
            };
            let reading = [&self.lift_off, &self.lift_off_pair].into_iter().any(|view| view.pending.is_some_and(|(_, set)| set.is_none()));
            let write_failed = (single && self.lift_off.available && self.lift_off.failed)
                || (separate && self.lift_off_pair.available && self.lift_off_pair.failed);
            DiagnosticRow::setting(tr("Sensor lift-off"), single || separate, confirmed, reading, write_failed)
        };
        // Other mice list only the settings they have (Razer keeps every row, as before).
        let supported = [
            true,
            true,
            true,
            true,
            profile.dpi.is_some(),
            !profile.polling_rates.is_empty(),
            single || separate,
            !profile.auto_sleep_timeouts.is_empty(),
            !profile.low_battery_thresholds.is_empty(),
        ];
        let only_supported = crate::drivers::mouse::handled_here(&self.status);
        let rows = [
            DiagnosticRow::info(tr("Model"), model),
            DiagnosticRow::info("VID/PID".into(), hw),
            DiagnosticRow::info(tr("Connection"), connection),
            DiagnosticRow::info(tr("Build version"), crate::install::build_text()),
            DiagnosticRow::setting(tr("DPI"), profile.dpi.is_some(), dpi, false, self.dpi_write_error.as_ref() == Some(&self.status.key)),
            DiagnosticRow::from_view(tr("Polling rate"), !profile.polling_rates.is_empty(), MouseSetting::PollingRate, &self.polling_rate),
            lift_off,
            DiagnosticRow::from_view(tr("Auto sleep"), !profile.auto_sleep_timeouts.is_empty(), MouseSetting::AutoSleep, &self.auto_sleep),
            DiagnosticRow::from_view(tr("Low battery threshold"), !profile.low_battery_thresholds.is_empty(), MouseSetting::LowBatteryThreshold, &self.low_battery_threshold),
        ];
        // A mouse that sleeps or is gone did not fail to answer: it was not asked.
        let away = if !self.status.connected { Some(tr("Disconnected")) } else { self.status.asleep.then(|| tr("Asleep")) };
        let unknown = [tr("Could not read"), tr("Write not confirmed")];
        rows.into_iter()
            .zip(supported)
            .filter(|(_, ok)| *ok || !only_supported)
            .map(|(row, _)| match &away {
                Some(away) if row.error && unknown.contains(&row.value) => DiagnosticRow::info(row.label, away.clone()),
                _ => row,
            })
            .collect()
    }

    fn diagnostic_summary(&self) -> String {
        let mut summary = format!("BatteryHub · {}\n", tr("Diagnostics"));
        let rows = if self.mouse_tab_active() { self.diagnostic_rows(self.mouse_profile()) } else { self.device_diagnostic_rows() };
        for row in rows {
            let _ = writeln!(summary, "{}: {}", row.label, row.value);
        }
        summary
    }

    /// What "Copy diagnostics" says about a device without a Configure tab.
    fn device_diagnostic_rows(&self) -> Vec<DiagnosticRow> {
        let d = &self.status;
        let known = |value: Option<String>| value.unwrap_or_else(|| tr("Unknown"));
        let driver = d.key.split_once(':').map(|k| k.0.to_owned()).filter(|k| !k.is_empty());
        let mut rows = vec![
            DiagnosticRow::info(tr("Model"), diagnostic_label(&self.reported).map(str::to_owned).unwrap_or_else(|| tr("Unknown device"))),
            DiagnosticRow::info("VID/PID".into(), known(d.hw.map(|(vid, pid)| format!("{vid:04X}:{pid:04X}")))),
            DiagnosticRow::info(tr("Connection"), known(diagnostic_label(&d.via).map(tr))),
            DiagnosticRow::info(tr("Build version"), crate::install::build_text()),
            DiagnosticRow::info("Source".into(), known(driver)),
            DiagnosticRow::info(tr("Battery"), known((d.percent >= 0).then(|| format!("{}%", d.percent)))),
        ];
        rows.push(DiagnosticRow::info("State".into(), format!("connected={} asleep={} charging={} full={} waiting={}", d.connected, d.asleep, d.charging, d.full, d.awaiting_report)));
        rows
    }

    /// Time left: on battery from the average rate; while charging, the time to full.
    fn time_left(&self) -> (Option<String>, String) {
        let st = &self.stats;
        let d = &self.status;
        if !d.connected {
            return (None, tr("The device is not connected."));
        }
        if d.awaiting_report {
            return (None, tr(AWAITING_REPORT_LABEL));
        }
        if d.is_full() {
            return (Some(tr("Full")), tr("On power and fully charged."));
        }
        // The average when there is one; before that an early estimate from what was measured so
        // far, said as such.
        let early = |e: &stats::Estimate, text: &str| trf(text, &[("time", &fmt_hours(e.secs as f64 / 3600.0)), ("rate", &fmt_rate(e.rate))]);
        if d.charging {
            return match st.time_left(d.percent, true) {
                Some((h, e)) if !e.early => (Some(fmt_hours(h)), tr("Until full, at the average charge rate.")),
                Some((h, e)) => {
                    (Some(fmt_hours(h)), early(&e, n_("Early estimate at {rate}, from {time} of measured charging. It gets more exact over time.")))
                }
                None => (None, tr("Charging. The time to full needs a measured charge first.")),
            };
        }
        match st.time_left(d.percent, false) {
            Some((h, e)) if !e.early => {
                let rate = fmt_rate(e.rate);
                let note = match st.spread {
                    Some((slow, fast)) => {
                        let at = |rate: f64| fmt_hours(f64::from(d.percent) / rate);
                        trf("Use varies a lot: between {short} and {long}, at {rate} on average.", &[("short", &at(fast)), ("long", &at(slow)), ("rate", &rate)])
                    }
                    None => trf("On battery, at {rate} (average).", &[("rate", &rate)]),
                };
                (Some(fmt_hours(h)), note)
            }
            Some((h, e)) => {
                (Some(fmt_hours(h)), early(&e, n_("Early estimate at {rate}, from {time} of measured use on battery. It gets more exact over time.")))
            }
            None => (None, tr("Shown from the first 1% drop measured on battery.")),
        }
    }

    fn counted_discharges(&self) -> (usize, u64) {
        let v: Vec<_> = self.stats.discharges.iter().filter(|s| stats::counts_discharge(s)).collect();
        (v.len(), v.iter().map(|s| s.secs()).sum())
    }

    fn counted_charges(&self) -> usize {
        self.stats.charges.iter().filter(|s| stats::counts_charge(s)).count()
    }

    fn info_rows(&self, now: u64) -> Vec<(String, String)> {
        let d = &self.status;
        let mut rows: Vec<(&str, String)> = vec![
            (n_("Type"), d.kind.label()),
            (n_("Connection"), if d.via.is_empty() { "-".into() } else { tr(&d.via) }),
            (n_("Hardware ID"), d.hw.map(|(v, p)| format!("{v:04X}:{p:04X}")).unwrap_or_else(|| "-".into())),
            (n_("Readings stored"), trf("{count} (30 days)", &[("count", &self.stats.readings.to_string())])),
            (n_("History since"), self.stats.first_reading.map(|t| fmt_when(t, now)).unwrap_or_else(|| "-".into())),
            (n_("Device key"), d.key.clone()),
        ];
        if !d.detail.is_empty() {
            rows.insert(2, (n_("Details"), shown_detail(&d.detail)));
        }
        if let Some(levels) = d.buds.filter(|_| d.connected).and_then(|buds| buds.levels()) {
            rows.insert(2, (n_("Battery"), levels));
        }
        if let Some(dock) = d.dock_text() {
            rows.insert(2, (n_("Dock battery"), dock));
        }
        if d.millivolts > 0 {
            rows.insert(2, (n_("Battery voltage"), format!("{} mV", d.millivolts)));
        }
        rows.into_iter().map(|(label, value)| (tr(label), value)).collect()
    }

}

fn state_label(d: &DeviceStatus) -> &'static str {
    if !d.connected {
        n_("Disconnected")
    } else if d.asleep {
        n_("Asleep")
    } else if d.awaiting_report {
        AWAITING_REPORT_LABEL
    } else if d.shows_full() {
        n_("Fully charged")
    } else if d.charging || d.is_charging_estimated() {
        n_("Charging")
    } else if d.percent < 0 && d.level_text.is_empty() {
        n_("No reading")
    } else {
        n_("On battery")
    }
}

fn hover_id(d: &Dash) -> Option<u32> {
    d.hover
}

/// The hit id is one of the charts.
fn is_chart(id: Option<u32>) -> bool {
    id.is_some_and(|i| (ID_CHART..ID_CHART + 3).contains(&i))
}

fn set_key_prop(hwnd: HWND, key: &str) {
    let id = crate::util::fnv1a(key) as usize | 1;
    unsafe {
        let _ = SetPropW(hwnd, KEY_PROP, Some(windows::Win32::Foundation::HANDLE(id as *mut c_void)));
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                with(|d| {
                    if d.dirty || d.redrawing() || d.base.is_none() {
                        d.render();
                    } else if d.strip.moving_tiles() {
                        d.redraw_tiles();
                    }
                    d.present(hdc);
                    if d.mouse.is_some() && is_chart(hover_id(d)) {
                        d.paint_overlay(hdc);
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                // Outside `with`: creating the form's window sends messages back here.
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                crate::report_window::embed(hwnd, with(|d| d.embedded_form(rc.right, rc.bottom)).flatten());
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            // The window draws its own header: the client area covers the system caption and frame.
            WM_NCCALCSIZE => LRESULT(0),
            WM_NCACTIVATE => DefWindowProcW(hwnd, msg, wp, LPARAM(-1)),
            WM_NCHITTEST => {
                let mut p = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
                let _ = ScreenToClient(hwnd, &mut p);
                let drag = with(|d| d.drag).unwrap_or_default();
                LRESULT(frame_hit(p.x, p.y, drag) as isize)
            }
            // Always a normal window: never maximized, whoever asks for it.
            WM_NCLBUTTONDBLCLK => LRESULT(0),
            WM_SYSCOMMAND if (wp.0 & 0xFFF0) as u32 == SC_MAXIMIZE => LRESULT(0),
            WM_INPUT => {
                with(|d| d.lab_input(lp));
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_INPUT_DEVICE_CHANGE => {
                with(|d| d.lab_devices_changed());
                LRESULT(0)
            }
            WM_TIMER if wp.0 == lab::TIMER => {
                with(|d| d.lab_tick());
                LRESULT(0)
            }
            WM_TIMER if wp.0 == device_tiles::TIMER_SCROLL => {
                with(|d| d.scroll_dragged_tile());
                LRESULT(0)
            }
            WM_TIMER if wp.0 == widget_overview::TIMER => {
                // The widgets move by themselves: the picture follows them while it is shown.
                // Only while it is the page on screen: a minimized window or another page draws nothing.
                let open = with(|d| {
                    let shown = d.overview.open && !d.settings_open && !d.addons_open;
                    // Not invalidate(): that makes the next picture follow the last one as a transition.
                    if shown && !IsIconic(hwnd).as_bool() {
                        d.dirty = true;
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    shown
                });
                if open != Some(true) {
                    let _ = KillTimer(Some(hwnd), widget_overview::TIMER);
                } else {
                    // Behind another window it is hardly looked at; a drag draws by itself.
                    SetTimer(Some(hwnd), widget_overview::TIMER, if GetForegroundWindow() == hwnd { 33 } else { 200 }, None);
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_ANIM => {
                let still = with(|d| d.step_motion() | d.tour_step() | d.thanks_step()).unwrap_or(false);
                let _ = InvalidateRect(Some(hwnd), None, false);
                if !still {
                    let _ = KillTimer(Some(hwnd), TIMER_ANIM);
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == tuning::TIMER => {
                with(|d| d.poll_tuning());
                LRESULT(0)
            }
            WM_TIMER if wp.0 == keyboard::TIMER => {
                with(|d| d.poll_keyboard());
                LRESULT(0)
            }
            WM_TIMER if wp.0 == keyboard::TIMER_BREATH => {
                match with(|d| d.breathe()) {
                    Some(keyboard::Breath::Moved(r)) => {
                        let _ = InvalidateRect(Some(hwnd), Some(&r), false);
                    }
                    Some(keyboard::Breath::Over) => {
                        let _ = KillTimer(Some(hwnd), keyboard::TIMER_BREATH);
                    }
                    Some(keyboard::Breath::Held) | None => {}
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == headphones::TIMER => {
                with(|d| d.lose_sound());
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_COPIED => {
                let _ = KillTimer(Some(hwnd), TIMER_COPIED);
                with(|d| {
                    d.diagnostics_copied = None;
                    d.sound.copied = None;
                    d.invalidate();
                });
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_LIFT_OFF_REFRESH => {
                with(|d| d.refresh_lift_off());
                LRESULT(0)
            }
            WM_MOUSEMOVE if with(|d| d.overview_drag((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)) == Some(true) => LRESULT(0),
            WM_MOUSEMOVE => {
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                with(|d| {
                    if d.move_tile(x, y) || d.move_scale(x) || d.move_sleep(x) || d.move_dpi_slider(x) || d.move_lift_off_slider(x) || d.move_light(x) {
                        SetCursor(LoadCursorW(None, IDC_HAND).ok());
                        return;
                    }
                    if !d.tracking {
                        let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                        d.tracking = TrackMouseEvent(&mut tme).is_ok();
                    }
                    let was = d.hover;
                    let redraw = d.update_pointer(Some(POINT { x, y }));
                    let h = d.hover;
                    d.release_press_off(h);
                    if redraw {
                        d.invalidate();
                    } else if is_chart(h) || is_chart(was) {
                        // Only the crosshair moved: base stays, the chart area is drawn again.
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    let cursor = match h {
                        Some(id) if (ID_DPI_VALUE..ID_DPI_REMOVE).contains(&id) => IDC_IBEAM,
                        Some(ID_PREFS_SHIELD | ID_PREFS_BODY | ID_CHOICE_SHIELD) => IDC_ARROW,
                        Some(ID_HELP_CUTOFF..=ID_HELP_MODE) => IDC_HELP,
                        Some(id) if !is_chart(Some(id)) && !(ID_SESSION_ROW..ID_PREFS_SHIELD).contains(&id) => IDC_HAND,
                        _ => IDC_ARROW,
                    };
                    SetCursor(LoadCursorW(None, cursor).ok());
                });
                LRESULT(0)
            }
            0x02A3 /* WM_MOUSELEAVE */ => {
                with(|d| {
                    d.tracking = false;
                    d.release_press();
                    if d.update_pointer(None) {
                        d.invalidate();
                    }
                });
                LRESULT(0)
            }
            WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT && HWND(wp.0 as *mut _) == hwnd => LRESULT(1),
            WM_MOUSEWHEEL => {
                let mut p = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
                let _ = ScreenToClient(hwnd, &mut p);
                with(|d| d.wheel(p, i32::from((wp.0 >> 16) as i16)));
                LRESULT(0)
            }
            WM_CONTEXTMENU if with(|d| d.lab.is_some()).unwrap_or(false) => LRESULT(0),
            WM_CONTEXTMENU => {
                // -1: opened with the keyboard, for the selected device.
                let at = (lp.0 as i32 != -1).then(|| POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 });
                if device_tiles::open_menu(hwnd, at) { LRESULT(0) } else { DefWindowProcW(hwnd, msg, wp, lp) }
            }
            WM_LBUTTONDOWN => {
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                if with(|d| d.overview_press(x, y)) == Some(true) {
                    SetCapture(hwnd);
                    return LRESULT(0);
                }
                with(|d| {
                    d.focus_clicked(x, y);
                    d.press_at(x, y);
                });
                if with(|d| d.start_sleep(x, y) || d.start_tile(x, y) || d.start_scale(x, y) || d.start_dpi_slider(x, y) || d.start_lift_off_slider(x, y) || d.start_light(x, y)).unwrap_or(false) {
                    let _ = SetFocus(Some(hwnd));
                    SetCapture(hwnd);
                    if GetCapture() != hwnd {
                        with(|d| {
                            d.cancel_tile();
                            d.scale_drag = None;
                            d.cancel_mouse_slider()
                        });
                    }
                    LRESULT(0)
                } else {
                    DefWindowProcW(hwnd, msg, wp, lp)
                }
            }
            WM_LBUTTONUP => {
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                if let Some(command) = with(|d| d.overview_release()).flatten() {
                    if GetCapture() == hwnd {
                        let _ = ReleaseCapture();
                    }
                    if let Some(command) = command
                        && let Some(main) = taskbar_window()
                    {
                        let _ = request_taskbar(main, hwnd, widget_overview::COPY_WIDGETS, command.as_bytes());
                    }
                    return LRESULT(0);
                }
                with(|d| d.release_press());
                if let Some(drop) = with(|d| d.drop_tile(x, y)).flatten() {
                    if GetCapture() == hwnd {
                        let _ = ReleaseCapture();
                    }
                    match drop {
                        device_tiles::TileDrop::Select(i) => {
                            with(|d| {
                                d.close_dpi_edit();
                                d.switch_device(i);
                            });
                        }
                        device_tiles::TileDrop::Move(from, to) => {
                            // Send only on release. The tray persists the order and
                            // sends the same device list back to all open panels.
                            if let Some(main) = taskbar_window()
                                && request_taskbar(main, hwnd, COPY_MOVE_DEVICE, format!("{from}{SEP}{to}").as_bytes()) == Some(1)
                            {
                                with(|d| d.accepted_tile_move(&from, &to));
                            }
                        }
                        device_tiles::TileDrop::Cancel => {}
                    }
                    return LRESULT(0);
                }
                if with(|d| d.release_scale(x)).unwrap_or(false) {
                    if GetCapture() == hwnd {
                        let _ = ReleaseCapture();
                    }
                    move_window(hwnd);
                    return LRESULT(0);
                }
                if with(|d| d.release_sleep(x)).unwrap_or(false) {
                    if GetCapture() == hwnd { let _ = ReleaseCapture(); }
                    return LRESULT(0);
                }
                match with(|d| d.release_dpi_slider(x)).unwrap_or_default() {
                    DpiSliderInteraction::Dragging(drag) => {
                        if GetCapture() == hwnd {
                            let _ = ReleaseCapture();
                        }
                        if let Some(change) = drag.change() {
                            submit_dpi_write(hwnd, change, Some((drag.token, drag.value)));
                        }
                        return LRESULT(0);
                    }
                    DpiSliderInteraction::Canceled => return LRESULT(0),
                    DpiSliderInteraction::Idle => {}
                }
                match with(|d| d.release_lift_off_slider(x)).unwrap_or_default() {
                    LiftOffSliderInteraction::Dragging(drag) => {
                        if GetCapture() == hwnd {
                            let _ = ReleaseCapture();
                        }
                        with(|d| {
                            if d.lift_off_pair.confirmed == Some(drag.before) {
                                d.queue_mouse_setting_write(MouseSetting::LiftOffPair, drag.preview, false);
                            }
                        });
                        return LRESULT(0);
                    }
                    LiftOffSliderInteraction::Canceled => return LRESULT(0),
                    LiftOffSliderInteraction::Idle => {}
                }
                if with(|d| d.release_light(x)).unwrap_or(false) {
                    if GetCapture() == hwnd {
                        let _ = ReleaseCapture();
                    }
                    return LRESULT(0);
                }
                let hit = with(|d| {
                    d.close_dpi_edit();
                    // Enter on the focused control is a click on it, wherever the pointer is.
                    match d.activated.take() {
                        Some(id) => d.hits.rect_of(id).map(|_| id),
                        None => d.hits.at(x, y),
                    }
                })
                .flatten();
                match hit {
                    Some(id) if addons_page::owns(id) => addons_page::click(hwnd, id),
                    Some(id) if widget_overview::owns(id) => {
                        with(|d| d.overview_click(id));
                    }
                    Some(ID_TOUR_OPEN) => {
                        with(|d| d.tour_go(0));
                    }
                    Some(ID_TOUR_NEXT) => {
                        with(|d| match d.tour {
                            Some(n) if n + 1 < TOUR.len() => d.tour_go(n + 1),
                            _ => d.tour_finish(true),
                        });
                    }
                    Some(ID_TOUR_BACK) => {
                        with(|d| d.tour_go(d.tour.unwrap_or(0).saturating_sub(1)));
                    }
                    Some(ID_TOUR_CHANGE) => {
                        with(|d| {
                            if let Some(step) = d.tour {
                                d.tour_wait = Some((step, settings_fingerprint(), std::time::Instant::now()));
                                d.tour_at = std::time::Instant::now();
                                if !d.settings_open {
                                    d.toggle_settings();
                                }
                                d.under = None;
                                d.start_anim();
                                d.invalidate();
                            }
                        });
                    }
                    Some(ID_TOUR_RETURN) => {
                        with(|d| {
                            d.tour_wait = None;
                            d.under = None;
                            d.invalidate();
                        });
                    }
                    Some(ID_TOUR_CLOSE) => {
                        with(|d| d.tour_finish(false));
                    }
                    Some(ID_SLEEP_NEVER) => { with(|d| d.toggle_never()); }
                    Some(ID_HELP_CUTOFF..=ID_HELP_MODE) => {}
                    Some(ID_MINIMIZE) => {
                        let _ = ShowWindow(hwnd, SW_MINIMIZE);
                    }
                    Some(ID_CLOSE) => {
                        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                    Some(id) if (ID_TAB..=ID_TAB + u32::from(MOUSE_TAB)).contains(&id) => {
                        with(|d| d.set_tab((id - ID_TAB) as usize));
                    }
                    Some(id) if (ID_RANGE..ID_RANGE + RANGES.len() as u32).contains(&id) => {
                        with(|d| d.choose_period((id - ID_RANGE) as usize));
                    }
                    Some(id @ (ID_SESSIONS | ID_SESSIONS_USE)) => {
                        with(|d| d.toggle_sessions(id == ID_SESSIONS));
                    }
                    Some(id) if id == ID_SETTINGS || (ID_PREFS_SHIELD..keyboard::FIRST_ID).contains(&id) => {
                        with(|d| d.settings_click(id));
                        move_window(hwnd);
                    }
                    Some(id) if tuning::ACTIONS.contains(&id) || tuning::MODES.contains(&id) => with(|d| d.tuning_click(id)).unwrap_or(()),
                    Some(keyboard::COPY) => {
                        if let Some(report) = with(|d| d.keyboard_diagnostics()).flatten() {
                            let copied = gui::copy_to_clipboard(hwnd, &report);
                            with(|d| d.keyboard_copied(copied));
                        }
                    }
                    Some(id @ (keyboard::SAVE_JSON | keyboard::OPEN_VIA | keyboard::WOBKEY)) => {
                        if let Some(notice) = keyboard::via_action(hwnd, id) {
                            with(|d| {
                                d.keyboard.notice = notice;
                                d.invalidate();
                            });
                        }
                    }
                    Some(keyboard::FIND) => keyboard::show_key_search(),
                    Some(id) if keyboard::ACTIONS.contains(&id) => {
                        with(|d| d.keyboard_click(id));
                    }
                    Some(headphones::REPORT) => {
                        if let Some(key) = with(|d| d.sound_tab_active().then(|| d.status.key.clone())).flatten() {
                            let copied = if let Some(main) = taskbar_window() {
                                request_taskbar(main, hwnd, COPY_SONY_REPORT, key.as_bytes()) == Some(COPY_SOUND_STARTED)
                            } else {
                                copy_sony_report(hwnd, &key)
                            };
                            with(|d| {
                                if d.status.key == key {
                                    d.sound.copied = Some((key, copied));
                                    d.invalidate();
                                }
                            });
                            SetTimer(Some(hwnd), TIMER_COPIED, COPIED_MS, None);
                        }
                    }
                    Some(id) if headphones::ACTIONS.contains(&id) => {
                        with(|d| d.sound_click(id, x));
                    }
                    Some(ID_DPI_ADD) => {
                        if let Some(change) = with(|d| d.added_stage()).flatten() {
                            submit_dpi_write(hwnd, change, None);
                        }
                    }
                    Some(id @ (ID_DPI_LESS | ID_DPI_MORE)) => {
                        if let Some((change, shown)) = with(|d| d.nudged_dpi(id == ID_DPI_MORE)).flatten() {
                            submit_dpi_write(hwnd, change, Some(shown));
                        }
                    }
                    Some(ID_METHOD) => {
                        with(|d| d.toggle_method());
                    }
                    Some(ID_DIAGNOSTICS) => {
                        with(|d| d.toggle_diagnostics());
                    }
                    Some(ID_COPY_DIAGNOSTICS) => {
                        if let Some(summary) = with(|d| d.diagnostic_summary()) {
                            let copied = gui::copy_to_clipboard(hwnd, &summary);
                            with(|d| {
                                d.diagnostics_copied = Some(copied);
                                d.invalidate();
                            });
                            if copied {
                                SetTimer(Some(hwnd), TIMER_COPIED, COPIED_MS, None);
                            }
                        }
                    }
                    Some(ID_DELETE_DEVICE) => {
                        if let Some(status) = with(|d| d.status.clone()) {
                            device_tiles::delete_asked(hwnd, &status);
                        }
                    }
                    Some(ID_DPI_SINGLE) => {
                        submit_dpi_write(hwnd, DpiDashboardChange::Mode(DpiMode::Single), None);
                    }
                    Some(ID_DPI_MULTIPLE) => {
                        submit_dpi_write(hwnd, DpiDashboardChange::Mode(DpiMode::Multiple), None);
                    }
                    Some(ID_LIFT_SEPARATE_MODE) => {
                        with(|d| {
                            d.lift_off_editor = if d.lift_off_editor == LiftOffMode::Single { LiftOffMode::Separate } else { LiftOffMode::Single };
                            d.hits.clear();
                            d.hover = None;
                            d.invalidate();
                        });
                    }
                    Some(id) if (ID_POLLING_RATE..ID_LIFT_OFF).contains(&id) => {
                        with(|d| {
                            if let Some(&hz) = d.polling_rate.options.get((id - ID_POLLING_RATE) as usize) {
                                d.queue_mouse_setting_write(MouseSetting::PollingRate, hz, false);
                            }
                        });
                    }
                    Some(id) if (ID_LIFT_OFF..ID_AUTO_SLEEP).contains(&id) => {
                        choose_lift_off(hwnd, (id - ID_LIFT_OFF) as usize);
                    }
                    Some(id) if (ID_HOST_CONTROL..ID_HOST_CONTROL + 2).contains(&id) => {
                        with(|d| {
                            if let Some(&value) = d.host_control.options.get((id - ID_HOST_CONTROL) as usize) {
                                d.queue_mouse_setting_write(MouseSetting::HostControl, value, false);
                            }
                        });
                    }
                    Some(ID_AUTO_SLEEP) => {
                        with(|d| d.open_setting_list(MouseSetting::AutoSleep));
                    }
                    Some(ID_LOW_BATTERY_THRESHOLD) => {
                        with(|d| d.open_setting_list(MouseSetting::LowBatteryThreshold));
                    }
                    Some(id) if (ID_DPI_STAGE..ID_DPI_VALUE).contains(&id) => {
                        let token = (id - ID_DPI_STAGE) as u8;
                        if let Some(key) = with(|d| d.dpi_stage_device(token).map(str::to_owned)).flatten() {
                            request_dpi_stage(hwnd, &key, token);
                        }
                    }
                    Some(id) if (ID_DPI_VALUE..ID_DPI_REMOVE).contains(&id) => {
                        show_dpi_editor((id - ID_DPI_VALUE) as u8);
                    }
                    Some(id) if (ID_DPI_REMOVE..ID_DPI_SLIDER).contains(&id) => {
                        submit_dpi_write(hwnd, DpiDashboardChange::Remove((id - ID_DPI_REMOVE) as u8), None);
                    }
                    Some(id) if id >= ID_DEVICE => {
                        with(|d| {
                            if let Some(i) = d.device_at(id) {
                                d.switch_device(i);
                            }
                        });
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_CANCELMODE | WM_CAPTURECHANGED => {
                with(|d| {
                    d.cancel_tile();
                    if d.scale_drag.take().is_some() {
                        d.invalidate();
                    }
                    d.cancel_mouse_slider()
                });
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN if addons_page::waiting() => {
                addons_page::key(wp.0 as u16);
                with(|d| d.invalidate());
                LRESULT(0)
            }
            WM_KEYUP | WM_SYSKEYUP | WM_SYSKEYDOWN => {
                with(|d| d.key_test(lp, msg == WM_SYSKEYDOWN));
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_KEYDOWN if with(|d| d.lab_key(wp.0 as u16, lp)).unwrap_or(false) => LRESULT(0),
            // What is open over the window takes the keys first.
            WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 && with(|d| d.cancel_tile() || d.close_topmost()).unwrap_or(false) => {
                if GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
                LRESULT(0)
            }
            WM_KEYDOWN if with(|d| d.settings_open || d.addons_open || d.choice.is_some()).unwrap_or(false) => {
                let listed = with(|d| {
                    if (d.settings_open || d.addons_open) && d.choice.is_none() {
                        let by = match VIRTUAL_KEY(wp.0 as u16) {
                            VK_HOME => -i32::MAX,
                            VK_END => i32::MAX,
                            VK_NEXT => d.px(280.0),
                            VK_PRIOR => -d.px(280.0),
                            _ => 0,
                        };
                        if by != 0 { d.preference_scroll(by); return true; }
                    }
                    let listed = d.choice.is_some() && wp.0 as u16 != VK_TAB.0;
                    if !listed {
                        d.close_choice();
                    } else if let Some(i) = d.choice_key(wp.0 as u16) {
                        d.choose(i);
                    }
                    listed
                });
                move_window(hwnd);
                if listed == Some(false) {
                    navigate(hwnd, wp.0 as u16, lp);
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if with(|d| d.key_test(lp, true)).unwrap_or(false) || navigate(hwnd, wp.0 as u16, lp) { return LRESULT(0); }
                match wp.0 as u16 {
                    key if key == VK_ESCAPE.0 && !with(|d| d.cancel_mouse_slider()).unwrap_or(false) => {
                        let _ = DestroyWindow(hwnd);
                    }
                    key if key == VK_HOME.0 || key == VK_END.0 => {
                        with(|d| d.glide_panel(if key == VK_END.0 { i32::MAX } else { 0 }));
                    }
                    key if key == VK_PRIOR.0 || key == VK_NEXT.0 => {
                        with(|d| {
                            let page = d.scroll_body.as_ref().map_or(0, |body| body.size().1 / 2);
                            d.scroll_panel(d.panel_scroll + if key == VK_NEXT.0 { page } else { -page });
                        });
                    }
                    key if [VK_LEFT.0, VK_RIGHT.0, VK_UP.0, VK_DOWN.0].contains(&key) => {
                        let increase = key == VK_RIGHT.0 || key == VK_UP.0;
                        if let Some(change) = with(|d| d.step_dpi_slider(increase)).flatten() {
                            submit_dpi_write(hwnd, change, None);
                        }
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_CTLCOLOREDIT => {
                // EDIT may request its colors synchronously while a dashboard update is borrowed.
                // Use the panel palette even then, rather than the system's white edit background.
                let theme = with(|d| d.theme).unwrap_or_else(|| Theme::of(crate::settings::dashboard_look(SETTINGS_KEY).palette(crate::ui::apps_are_light())));
                let hdc = HDC(wp.0 as *mut _);
                SetTextColor(hdc, theme.text);
                SetBkColor(hdc, theme.deep);
                SetDCBrushColor(hdc, theme.deep);
                LRESULT(GetStockObject(DC_BRUSH).0 as isize)
            }
            WM_MEASUREITEM | WM_DRAWITEM if crate::ui::handle_modern_menu_message(hwnd, msg, wp, lp) => LRESULT(1),
            WM_SETFOCUS => {
                with(|d| d.lab_focus(true));
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_KILLFOCUS => {
                with(|d| { d.lab_focus(false); d.release_test_keys(); });
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => {
                with(|d| {
                    d.lab_focus(false);
                    d.release_test_keys();
                    d.close_choice();
                    d.cancel_mouse_slider();
                    d.close_dpi_edit();
                });
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            preferences::OPEN => {
                if with(|d| keyboard::tools(&d.status.key)).unwrap_or(true) { return LRESULT(0); }
                if IsIconic(hwnd).as_bool() { let _ = ShowWindow(hwnd, SW_RESTORE); }
                let _ = SetForegroundWindow(hwnd);
                with(|d| d.open_preferences(HWND(wp.0 as *mut _), lp.0 as u32));
                LRESULT(1)
            }
            WM_TIMER if wp.0 == preferences::TIMER_RETRY => {
                with(|d| d.retry_preferences());
                LRESULT(0)
            }
            preferences::CHANGED => {
                with(|d| d.refresh_preferences());
                LRESULT(0)
            }
            preferences::TAKE => LRESULT(with(|d| std::mem::take(&mut d.prefs.request)).unwrap_or(0) as isize),
            WM_COPYDATA => {
                let cds = &*(lp.0 as *const COPYDATASTRUCT);
                if cds.dwData == preferences::COPY && !cds.lpData.is_null() && cds.cbData <= 4_194_304
                    && taskbar_window().is_some_and(|main| main.0 as usize == wp.0)
                {
                    let bytes = std::slice::from_raw_parts(cds.lpData.cast(), cds.cbData as usize);
                    with(|d| d.receive_preferences(bytes));
                    return LRESULT(1);
                }
                if cds.dwData == COPY_STATUSES {
                    // The taskbar program runs: every Sony channel is its own from now on.
                    crate::drivers::sony_mdr::owner::close();
                    // No data: BatteryHub knows no device.
                    let bytes = if cds.lpData.is_null() { &[][..] } else { std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize) };
                    let text = String::from_utf8_lossy(bytes).to_string();
                    let room = with(|d| {
                        d.update_statuses(&text);
                        set_title(hwnd, &d.status.name);
                        if d.misses_a_day() { d.load_history() } else { d.recompute() }
                        d.invalidate();
                        d.window_for_devices()
                    });
                    if let Some(r) = room.flatten() {
                        let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                }
                LRESULT(1)
            }
            WM_DASH_RELOAD => {
                with(|d| {
                    d.load_history();
                    d.invalidate();
                });
                LRESULT(0)
            }
            WM_DASH_DPI_WRITE_DONE => {
                with(|d| {
                    let finished = if lp.0 == DPI_WRITE_NEEDS_STAGE {
                        d.finish_dpi_mode_without_saved_stages(wp.0 as u32)
                    } else {
                        d.finish_dpi_write(wp.0 as u32, lp.0 == 1)
                    };
                    if finished {
                        d.invalidate();
                    }
                });
                LRESULT(0)
            }
            WM_ACTIVATE => {
                with(|d| { d.lab_focus(true); d.sound_returned(); });
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_DASH_SOUND_SEND => {
                headphones::send_request(hwnd, wp.0 as u32);
                LRESULT(0)
            }
            WM_DASH_SOUND_DONE => {
                with(|d| d.finish_sound(wp.0 as u32, crate::drivers::sony_mdr::owner::Reply::unpack(lp.0 as u32)));
                LRESULT(0)
            }
            WM_DASH_SOUND_SEEN => {
                with(|d| d.sound_seen(wp.0, crate::drivers::sony_mdr::owner::Reply::unpack(lp.0 as u32)));
                LRESULT(0)
            }
            WM_DASH_SOUND_CHARGE => {
                with(|d| {
                    (d.status.percent, d.status.charging) = (wp.0 as i32, lp.0 == 1);
                    d.invalidate();
                });
                LRESULT(0)
            }
            WM_SEND_MOUSE_SETTING_REQUEST => {
                if let Some(setting) = MouseSetting::decode(lp.0 as u8) {
                    send_mouse_setting_request(hwnd, setting, wp.0 as u32);
                }
                LRESULT(0)
            }
            WM_DASH_POLLING_RATE_DONE | WM_DASH_LIFT_OFF_DONE | WM_DASH_AUTO_SLEEP_DONE | WM_DASH_LOW_BATTERY_THRESHOLD_DONE | WM_DASH_LIFT_OFF_PAIR_DONE
            | WM_DASH_HOST_CONTROL_DONE => {
                let setting = match msg {
                    WM_DASH_HOST_CONTROL_DONE => MouseSetting::HostControl,
                    WM_DASH_POLLING_RATE_DONE => MouseSetting::PollingRate,
                    WM_DASH_LIFT_OFF_DONE => MouseSetting::LiftOff,
                    WM_DASH_AUTO_SLEEP_DONE => MouseSetting::AutoSleep,
                    WM_DASH_LOW_BATTERY_THRESHOLD_DONE => MouseSetting::LowBatteryThreshold,
                    _ => MouseSetting::LiftOffPair,
                };
                finish_mouse_setting_request(setting, wp.0 as u32, MouseSettingReading::decode(lp.0));
                LRESULT(0)
            }
            WM_DASH_TAB => {
                // An add-on's settings need no device: the open dashboard shows them whatever it is on.
                if lp.0 != 0 && wp.0 < ADDON_TABS {
                    let selected = with(|d| {
                        if keyboard::tools(&d.status.key) || d.dpi_editor.is_some() || d.pending_dpi_write.is_some() {
                            return false;
                        }
                        let Some(i) = d.devices.iter().position(|(s, _)| {
                            s.connected && (crate::util::fnv1a(&s.key) as usize | 1) == lp.0 as usize
                        }) else { return false };
                        d.switch_device(i);
                        true
                    });
                    if selected != Some(true) {
                        return LRESULT(0);
                    }
                }
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
                with(|d| {
                    if d.settings_open { d.toggle_settings(); }
                    d.set_tab(wp.0);
                });
                LRESULT(isize::from(lp.0 != 0))
            }
            WM_TIMECHANGE => {
                // Clock or time zone changed: times are shown in the new zone.
                time_zone_changed();
                with(|d| d.invalidate());
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                // Windows switched between light and dark apps.
                with(|d| d.refresh_theme());
                LRESULT(0)
            }
            WM_COMMAND if (wp.0 >> 16) as u32 == EN_CHANGE && lp.0 != 0 => {
                keyboard::search_changed(HWND(lp.0 as *mut _));
                LRESULT(0)
            }
            WM_DASH_ROOM => {
                if let Some(r) = with(|d| d.window_for_fold()).flatten() {
                    let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                    // The larger window takes longer to paint once: not at the cost of the movement.
                    let _ = UpdateWindow(hwnd);
                    with(|d| d.keyboard.fold.resume());
                }
                LRESULT(0)
            }
            WM_DASH_REDRAW => {
                with(|d| d.invalidate());
                LRESULT(0)
            }
            WM_DASH_LOOK => {
                with(|d| d.show_look(crate::settings::dashboard_look(SETTINGS_KEY)));
                move_window(hwnd);
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                with(|d| {
                    d.cancel_mouse_slider();
                    d.close_dpi_edit();
                    d.s = ui_scale((wp.0 & 0xFFFF) as u32, d.look.scale);
                    d.fonts.clear();
                    d.base = None;
                    d.dirty = true;
                });
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                LRESULT(0)
            }
            WM_DISPLAYCHANGE => {
                keep_reachable(hwnd);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_SIZE => {
                if wp.0 as u32 == SIZE_MAXIMIZED {
                    let _ = PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(SC_RESTORE as usize), LPARAM(0));
                }
                with(|d| {
                    d.cancel_mouse_slider();
                    d.close_dpi_edit();
                    d.dirty = true;
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_GETMINMAXINFO => {
                let mmi = &mut *(lp.0 as *mut MINMAXINFO);
                let s = ui_scale(GetDpiForWindow(hwnd), with(|d| d.look.scale).unwrap_or(*crate::settings::SCALES.start()));
                let (min_w, min_h) = match with(|d| (!keyboard::tools(&d.status.key)).then_some(d.strip.height)).flatten() {
                    Some(devices) => (960.0, Shell::around_panel() + devices as f32 / s + 460.0),
                    None => (820.0, 560.0),
                };
                // Never more than the screen has.
                let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
                let room = (mi.rcWork.bottom - mi.rcWork.top).max(1);
                mmi.ptMinTrackSize = POINT { x: (min_w * s).round() as i32, y: ((min_h * s).round() as i32).min(room) };
                LRESULT(0)
            }
            WM_DESTROY => {
                with(|d| d.close_lab());
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// Tab, arrows, Enter and the space bar: they move the focus and work what it is on; Ctrl+Tab goes to
/// the next section. False when the key is for something else.
fn navigate(hwnd: HWND, key: u16, lp: LPARAM) -> bool {
    let down = |key: VIRTUAL_KEY| unsafe { GetKeyState(i32::from(key.0)) } < 0;
    if key == VK_TAB.0 && down(VK_CONTROL) {
        with(|d| {
            if !d.settings_open {
                d.set_tab(next_tab(&d.status, d.tab));
            }
        });
        return true;
    }
    match with(|d| d.nav_key(key, down(VK_SHIFT))).unwrap_or(focus::Nav::No) {
        focus::Nav::No => return false,
        focus::Nav::Done => {}
        // Once, however long the key is held.
        focus::Nav::Press if lp.0 >> 30 & 1 == 0 => {
            with(|d| d.activated = d.focus);
            let _ = unsafe { PostMessageW(Some(hwnd), WM_LBUTTONUP, WPARAM(0), LPARAM(0)) };
        }
        focus::Nav::Press => {}
        focus::Nav::Step(up) => {
            if let Some(change) = with(|d| d.step_slider(up)).flatten() {
                submit_dpi_write(hwnd, change, None);
            }
            move_window(hwnd);
        }
    }
    true
}

/// Moves the window where a change of its scale wants it.
fn move_window(hwnd: HWND) {
    if let Some(r) = with(|d| d.move_to.take()).flatten() {
        unsafe {
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

/// After a monitor went away: brings the window back when its close button is on no screen.
fn keep_reachable(hwnd: HWND) {
    unsafe {
        let mut r = RECT::default();
        if IsIconic(hwnd).as_bool() || GetWindowRect(hwnd, &mut r).is_err() {
            return;
        }
        let inset = (40.0 * ui_scale(GetDpiForWindow(hwnd), with(|d| d.look.scale).unwrap_or(100))) as i32;
        if !MonitorFromPoint(POINT { x: r.right - inset, y: r.top + inset }, MONITOR_DEFAULTTONULL).is_invalid() {
            return;
        }
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
            let work = mi.rcWork;
            let x = r.left.min(work.right - (r.right - r.left)).max(work.left);
            let y = r.top.min(work.bottom - (r.bottom - r.top)).max(work.top);
            let _ = SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

fn set_title(hwnd: HWND, name: &str) {
    unsafe {
        let title = if name.is_empty() { "BatteryHub".into() } else { format!("{name} - BatteryHub") };
        let _ = SetWindowTextW(hwnd, &HSTRING::from(title));
    }
}

fn select_dpi_edit_text(edit: HWND) {
    unsafe { SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1))) };
}

fn show_dpi_editor(token: u8) {
    let Some(edit) = with(|d| d.prepare_dpi_edit(token)).flatten() else { return };
    // Let synchronous paint and focus messages see the fully initialized dashboard and palette.
    unsafe {
        let _ = ShowWindow(edit, SW_SHOW);
        let _ = SetFocus(Some(edit));
    }
    select_dpi_edit_text(edit);
}

fn submit_dpi_write(hwnd: HWND, change: DpiDashboardChange, slider_preview: Option<(u8, u16)>) {
    let request = with(|d| {
        let request = d.begin_dpi_write(change, slider_preview)?;
        d.close_dpi_edit();
        d.invalidate();
        Some(request)
    })
    .flatten();
    if let Some((ticket, key, count)) = request && !request_dpi_write(hwnd, &key, ticket, count, change) {
        with(|d| {
            if d.finish_dpi_write(ticket, false) {
                d.invalidate();
            }
        });
    }
}

fn post_mouse_setting_request(hwnd: HWND, setting: MouseSetting, ticket: u32) -> bool {
    hwnd.0.is_null()
        || unsafe { PostMessageW(Some(hwnd), WM_SEND_MOUSE_SETTING_REQUEST, WPARAM(ticket as usize), LPARAM(setting as isize)) }.is_ok()
}

fn send_mouse_setting_request(hwnd: HWND, setting: MouseSetting, ticket: u32) {
    let data = with(|d| {
        let view = match setting {
            MouseSetting::PollingRate => &d.polling_rate,
            MouseSetting::LiftOff => &d.lift_off,
            MouseSetting::LiftOffPair => &d.lift_off_pair,
            MouseSetting::AutoSleep => &d.auto_sleep,
            MouseSetting::LowBatteryThreshold => &d.low_battery_threshold,
            MouseSetting::HostControl => &d.host_control,
        };
        let requested = if view.refresh_ticket == Some(ticket) {
            None
        } else {
            view.pending.filter(|&(pending, _)| pending == ticket)?.1
        };
        let (key, hw) = view.device.as_ref()?;
        Some(MouseSettingRequest { setting, ticket, hw: *hw, requested, key }.encode())
    })
    .flatten();
    let Some(data) = data else { return };
    let started = taskbar_window()
        .and_then(|main| request_taskbar(main, hwnd, COPY_MOUSE_SETTING, &data))
        == Some(COPY_MOUSE_SETTING_STARTED);
    if !started {
        finish_mouse_setting_request(setting, ticket, MouseSettingReading::Failed);
    }
}

fn finish_mouse_setting_request(setting: MouseSetting, ticket: u32, reading: MouseSettingReading) {
    with(|d| {
        let view = match setting {
            MouseSetting::PollingRate => &mut d.polling_rate,
            MouseSetting::LiftOff => &mut d.lift_off,
            MouseSetting::LiftOffPair => &mut d.lift_off_pair,
            MouseSetting::AutoSleep => &mut d.auto_sleep,
            MouseSetting::LowBatteryThreshold => &mut d.low_battery_threshold,
            MouseSetting::HostControl => &mut d.host_control,
        };
        if setting == MouseSetting::LiftOff && view.refresh_ticket == Some(ticket) {
            if view.finish_lift_off_refresh(reading) {
                if !view.refresh_failed {
                    d.confirmed_lift_off_mode = view.confirmed.map(|_| LiftOffMode::Single);
                }
                d.invalidate();
            }
            return;
        }
        let is_write = view.pending.is_some_and(|(_, requested)| requested.is_some());
        if view.finish(setting, ticket, reading) {
            if setting == MouseSetting::HostControl {
                d.host_control_known();
                return;
            }
            if is_write && matches!(setting, MouseSetting::LiftOff | MouseSetting::LiftOffPair) {
                d.confirmed_lift_off_mode = if view.failed {
                    None
                } else if setting == MouseSetting::LiftOff {
                    Some(LiftOffMode::Single)
                } else {
                    d.lift_off.confirmed = None;
                    Some(LiftOffMode::Separate)
                };
            }
            d.invalidate();
        }
    });
}

fn choose_lift_off(hwnd: HWND, option: usize) {
    let choice = with(|d| {
        let view = &d.lift_off;
        let value = *view.options.get(option)?;
        let device = view.device.clone()?;
        (view.available && view.pending.is_none() && view.confirmed != Some(value))
            .then_some((value, device, view.ticket, view.confirmed.is_none()))
    }).flatten();
    let Some((value, device, ticket, confirm_mode)) = choice else { return };
    if confirm_mode {
        let answer = unsafe {
            MessageBoxW(
                Some(hwnd),
                &HSTRING::from(tr("Use one lift-off height? This switches the mouse out of separate lift-off and landing mode if it is active.")),
                &HSTRING::from(tr("Sensor lift-off")),
                MB_OKCANCEL | MB_ICONQUESTION | MB_DEFBUTTON2,
            )
        };
        if answer != IDOK {
            return;
        }
    }
    // The device or connection can change while the confirmation dialog is open.
    with(|d| {
        if d.lift_off.device.as_ref() == Some(&device) && d.lift_off.ticket == ticket {
            d.queue_mouse_setting_write(MouseSetting::LiftOff, value, confirm_mode);
        }
    });
}

fn parse_dpi_edit_value(text: &str, limits: DpiLimits) -> Option<u16> {
    text.trim().parse().ok().filter(|&value| limits.accepts(value))
}

fn pre_translate_dpi_edit(msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN {
        return false;
    }
    let Some((hwnd, token, limits)) = with(|d| {
        let (_, token) = d.dpi_editor.filter(|(edit, _)| *edit == msg.hwnd)?;
        Some((d.hwnd, token, d.mouse_profile().dpi?.limits))
    }).flatten() else { return false };
    match msg.wParam.0 as u16 {
        key if key == VK_ESCAPE.0 => {
            with(|d| d.close_dpi_edit());
        }
        key if key == VK_TAB.0 => {
            with(|d| {
                d.close_dpi_edit();
                d.focus_on(ID_DPI_VALUE + u32::from(token));
            });
            navigate(hwnd, key, msg.lParam);
        }
        key if key == VK_RETURN.0 || key == VK_UP.0 || key == VK_DOWN.0 => {
            let mut buf = [0; 6];
            let n = unsafe { GetWindowTextW(msg.hwnd, &mut buf) }.max(0) as usize;
            let text = String::from_utf16_lossy(&buf[..n]);
            if key != VK_RETURN.0 {
                let value = if text.is_empty() { Some(limits.min) } else { text.parse().ok().map(|v| limits.adjacent(v, key == VK_UP.0)) };
                if let Some(value) = value {
                    let _ = unsafe { SetWindowTextW(msg.hwnd, &HSTRING::from(value.to_string())) };
                    select_dpi_edit_text(msg.hwnd);
                    with(|d| {
                        d.dpi_input_invalid = false;
                        d.invalidate();
                    });
                }
                return true;
            }
            if let Ok(value) = text.trim().parse::<u16>()
                && with(|d| d.dpi_value(token)).flatten() == Some(value)
            {
                // A previously stored value can be off the current editing grid.
                with(|d| d.close_dpi_edit());
                return true;
            }
            let Some(value) = parse_dpi_edit_value(&text, limits) else {
                with(|d| {
                    d.dpi_input_invalid = true;
                    d.invalidate();
                });
                select_dpi_edit_text(msg.hwnd);
                return true;
            };
            submit_dpi_write(hwnd, DpiDashboardChange::SetValue { token, value }, Some((token, value)));
        }
        _ => return false,
    }
    true
}

/// `--dashboard <tab> <device>`: runs the dashboard window until it is closed.
/// Only one dashboard runs. True when another one does: it is brought to the front instead.
fn another_is_open() -> bool {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    unsafe {
        // Held until this process ends. GetLastError is read right after it, before anything else.
        let _held = windows::Win32::System::Threading::CreateMutexW(None, false, w!("Local\\BatteryHub.Dashboard"));
        if GetLastError() != ERROR_ALREADY_EXISTS || std::env::var_os("BH_DEBUG").is_some() {
            return false;
        }
        // It may still be starting; one that shows no window after this is not in the way.
        for _ in 0..10 {
            if let Some(h) = FindWindowW(CLASS, None).ok().filter(|h| !h.0.is_null()) {
                if IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                }
                let _ = SetForegroundWindow(h);
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        false
    }
}

pub fn run_standalone(args: &[String]) {
    let tab: usize = args.first().and_then(|t| t.parse().ok()).unwrap_or(0);
    let Some((status, reported)) = args.get(1).and_then(|s| decode_status(s)) else { return };
    if another_is_open() {
        return;
    }
    crate::addons::store::set_sender(addon_by_taskbar);
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(Some(hinst.into()), PCWSTR(std::ptr::without_provenance(1)) /* MAKEINTRESOURCE(1) */).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        // Centred on the monitor under the mouse, at the design's size. It opens with one device
        // and makes room for the others as soon as the taskbar program has sent them.
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let _ = windows::Win32::UI::HiDpi::GetDpiForMonitor(mon, windows::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let look = crate::settings::dashboard_look(SETTINGS_KEY);
        let s = ui_scale(dpi_x, look.scale);
        let work = mi.rcWork;
        let width = if keyboard::tools(&status.key) { 900.0 } else { 1024.0 };
        let w = ((width * s) as i32).min(work.right - work.left);
        let devices = device_tiles::grid(1, w - 2 * Shell::side(w, s), s).view;
        let height = if keyboard::tools(&status.key) { (690.0 * s) as i32 } else { (Shell::around_panel() * s) as i32 + battery_panel::usual_height(s) + devices };
        let h = height.min(work.bottom - work.top);
        let (x, y) = (work.left + (work.right - work.left - w) / 2, work.top + (work.bottom - work.top - h) / 2);
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS,
            &HSTRING::from(format!("{} - BatteryHub", status.name)),
            WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinst.into()),
            None,
        ) else {
            return;
        };
        set_key_prop(hwnd, &status.key);
        let _ = DeleteMenu(GetSystemMenu(hwnd, false), SC_MAXIMIZE, MF_BYCOMMAND);
        let theme = Theme::of(look.palette(crate::ui::apps_are_light()));
        gui::style_borderless(hwnd, &theme);
        let s = ui_scale(GetDpiForWindow(hwnd), look.scale);
        let mut d = Dash::new(hwnd, status, reported, theme, s, if tab >= ADDON_TABS { BATTERY_TAB } else { tab });
        if tab >= ADDON_TABS {
            addons_page::show(&mut d, tab - ADDON_TABS);
        }
        d.look = look;
        d.strip.height = devices;
        d.update_dpi_watch();
        d.load_history();
        d.reveal_again();
        if args.get(2).is_some_and(|a| a == "welcome") {
            d.tour_go(0);
        }
        DASH.with(|c| *c.borrow_mut() = Some(d));
        if args.get(2).is_some_and(|v| v == "--preferences") {
            let target = args.get(3).and_then(|v| v.parse::<usize>().ok()).unwrap_or_default();
            let filter = args.get(4).and_then(|v| v.parse().ok()).unwrap_or_default();
            with(|d| d.open_preferences(HWND(target as *mut _), filter));
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        SetTimer(Some(hwnd), TIMER_ANIM, 15, None);
        // Every device for the device bar (the taskbar program answers with WM_COPYDATA).
        if !with(|d| keyboard::tools(&d.status.key)).unwrap_or(false) {
            send_to_taskbar(hwnd, COPY_HELLO, &[]);
        }
        with(|d| d.sync_device_settings(false));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if pre_translate_dpi_edit(&msg) || keyboard::pre_translate_search(&msg) || crate::report_window::pre_translate(&msg) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = RemovePropW(hwnd, KEY_PROP);
        let _ = RemovePropW(hwnd, DPI_VIEW_PROP);
    }
}

/// Drivers write their detail texts in English; the words are translated where they are shown.
fn shown_detail(detail: &str) -> String {
    const WHOLE: [&str; 3] = [n_("fully charged"), n_("charging"), n_("on power")];
    if WHOLE.contains(&detail) {
        return tr(detail);
    }
    detail.replace("case ", &format!("{} ", tr("case"))).replace(", level ", &format!(", {} ", tr("level")))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_long_saved_value_hides_nothing() {
        let key = "Software\\BatteryHubUnitTest-long-value";
        let long = "device;".repeat(400);
        assert!(crate::util::reg_set_string(key, "A", &long) && crate::util::reg_set_string(key, "B", "1"));
        assert_eq!(crate::util::reg_get_string(key, "A").as_deref(), Some(long.as_str()));
        let mut seen = vec![fingerprint(key)];
        crate::util::reg_set_string(key, "B", "2");
        seen.push(fingerprint(key));
        // Even one longer than any setting only leaves itself out.
        crate::util::reg_set_string(key, "A", &long.repeat(5));
        seen.push(fingerprint(key));
        crate::util::reg_set_string(key, "B", "3");
        seen.push(fingerprint(key));
        crate::install::delete_tree(crate::install::HKCU, "Software\\BatteryHubUnitTest-long-value");
        assert!((0..4).all(|i| !seen[i + 1..].contains(&seen[i])), "{seen:?}");
    }

    /// The taskbar program tells a dashboard's request by this number alone: two alike and one of
    /// them is never answered (it was "My taskbar" not switching anything).
    #[test]
    fn no_two_requests_to_the_taskbar_share_a_number() {
        let mut all = vec![
            COPY_RESET, COPY_HELLO, COPY_DELETE, COPY_RESET_ICON, COPY_DPI_STAGE, COPY_DPI_VALUE, COPY_DPI_WRITE, COPY_MOUSE_SETTING, COPY_MOVE_DEVICE, COPY_ADDON_SET,
            COPY_SOUND, COPY_SOUND_ABILITY, COPY_SONY_REPORT, widget_overview::COPY_WIDGETS,
        ];
        all.sort_unstable();
        assert!(all.windows(2).all(|w| w[0] != w[1]), "{all:?}");
    }

    use super::*;

    #[test]
    fn resetting_joined_measurements_on_disk_clears_backups_for_every_connection_and_bud() {
        let settings_key = format!(r"Software\BatteryHubTest-reset-joined-{}", std::process::id());
        let path = std::env::temp_dir().join(format!("bh-reset-joined-{}.bin", std::process::id()));
        let mut h = history::History::default();
        let keys = ["receiver", "cable", "bluetooth"];
        let gap = history::gap_limit(1);
        for (i, key) in keys.iter().enumerate() {
            for suffix in ["", "#L", "#R"] {
                h.record(&format!("{key}{suffix}"), 100 + i as u64, 75, false, false, gap);
            }
            h.keep_before_join(key);
        }
        for member in &keys[1..] {
            assert!(h.merge_series(member, "receiver", gap));
            assert!(crate::settings::set_merged(&settings_key, member, "receiver"));
        }
        h.record("cable-extra#L", 105, 33, false, false, gap);
        h.save_to(&path).unwrap();
        remove_saved_measurements(&path, &settings_key, "receiver").unwrap();

        let mut saved = history::History::decode(&std::fs::read(&path).unwrap());
        std::fs::remove_file(path).unwrap();
        assert!(crate::install::delete_tree(crate::install::HKCU, &settings_key));
        for key in keys {
            saved.back_to_before_join(key);
        }
        assert_eq!(saved.keys().count(), 1);
        assert_eq!(saved.latest("cable-extra#L").unwrap().level, 33);
    }

    #[test]
    fn sections_are_battery_history_and_configure_when_there_is_something_to_set() {
        let of = |kind| DeviceStatus { key: "k".into(), kind, ..Default::default() };
        let tabs = |s: &DeviceStatus| sections_for(s).iter().map(|section| section.0).collect::<Vec<_>>();
        assert_eq!(tabs(&of(DeviceKind::Headset)), [BATTERY_TAB, HISTORY_TAB]);
        assert_eq!(tabs(&of(DeviceKind::Mouse)), [BATTERY_TAB, HISTORY_TAB, MOUSE_TAB as usize]);
        // A keyboard that is only known by its battery has nothing to set; a Wave 75 has.
        assert_eq!(tabs(&of(DeviceKind::Keyboard)), [BATTERY_TAB, HISTORY_TAB]);
        assert_eq!(tabs(&DeviceStatus { hw: Some(wave75::WAVE), ..of(DeviceKind::Keyboard) }), [BATTERY_TAB, HISTORY_TAB, MOUSE_TAB as usize]);
        assert_eq!(tabs(&DeviceStatus { key: "via:36b0:3009".into(), ..of(DeviceKind::Keyboard) }), [BATTERY_TAB, HISTORY_TAB, MOUSE_TAB as usize]);
        // The tray menu still asks for the former Statistics tab (2): its figures belong to Battery.
        let mut d = Dash::new(HWND::default(), of(DeviceKind::Mouse), String::new(), Theme::dark(), 1.0, 2);
        assert_eq!(d.tab, BATTERY_TAB);
        d.set_tab(MOUSE_TAB as usize);
        assert_eq!(d.tab, MOUSE_TAB as usize);
        d.set_tab(2);
        assert_eq!(d.tab, BATTERY_TAB);
        let mut headset = Dash::new(HWND::default(), of(DeviceKind::Headset), String::new(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        assert_eq!(headset.tab, BATTERY_TAB);
        headset.set_tab(MOUSE_TAB as usize);
        assert_eq!(headset.tab, BATTERY_TAB);
        assert_eq!(next_tab(&headset.status, HISTORY_TAB), BATTERY_TAB);
        assert_eq!(next_tab(&d.status, HISTORY_TAB), MOUSE_TAB as usize);
    }

    #[test]
    fn shell_matches_the_design_measurements() {
        // spec/metrics.json, "battery": [x, y, width, height] at 100 %.
        let near = |r: RECT, [x, y, w, h]: [f32; 4], s: f32| {
            for (got, want) in [(r.left, x), (r.top, y), (r.right - r.left, w), (r.bottom - r.top, h)] {
                assert!((got as f32 - want * s).abs() <= 1.6, "{r:?} is not {:?}", [x, y, w, h].map(|v| v * s));
            }
        };
        for s in [0.85, 1.0, 1.25] {
            let px = |v: f32| (v * s).round() as i32;
            let shell = Shell::new(px(1024.0), px(778.7), s, px(210.6), false);
            near(shell.nav, [28.6, 237.6, 194.0, 141.6], s);
            near(shell.footer, [28.6, 696.1, 194.0, 54.0], s);
            near(shell.panel, [249.3, 234.6, 746.1, 515.5], s);
        }
        // Without a device list (the keyboard tools window) the panel takes the whole width.
        let tools = Shell::new(900, 690, 1.0, 51, true);
        assert_eq!((tools.panel.left, tools.panel.right), (Shell::side(900, 1.0), 900 - Shell::side(900, 1.0)));
    }

    /// Pictures of the window with made-up devices, for looking at the layout without any device:
    /// `cargo test --release --lib -- --ignored paint_previews`, written to target/previews.
    #[test]
    #[ignore = "writes pictures"]
    fn paint_previews() {
        let device = |key: &str, name: &str, kind, percent| DeviceStatus {
            key: key.into(), name: name.into(), kind, percent, connected: true, via: "Razer receiver".into(), ..Default::default()
        };
        let mouse = DeviceStatus {
            hw: Some((0x1532, 0x00A6)),
            dpi: Some(DpiState { active: 1, stages: vec![(1, 400), (2, 800), (3, 1600), (4, 3200)] }),
            ..device("razer:00a6", "Razer Viper V2 Pro", DeviceKind::Mouse, 30)
        };
        let others = [
            device("kb", "Studio 75", DeviceKind::Keyboard, 84),
            device("pad", "GameSir Cyclone 2", DeviceKind::Gamepad, 62),
            device("hs", "Arctis Nova 7", DeviceKind::Headset, 48),
            device("buds", "Pixel Buds Pro", DeviceKind::Earbuds, 76),
        ];
        let now = history::now_secs();
        std::fs::create_dir_all("target/previews").unwrap();
        let save = |name: String, d: &mut Dash, w: i32, h: i32| {
            let mut b = Buffer::new(w, h).unwrap();
            d.paint(&mut b, w, h);
            let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
            ppm.extend(b.px().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
            std::fs::write(format!("target/previews/{name}.ppm"), ppm).unwrap();
        };
        // Made-up readings every 400 s: down from `from`, the last ones on power when charging.
        let readings = |from: i32, drop: i32, charging: bool| -> Vec<Point> {
            (0..216_i32)
                .map(|i| {
                    let down = from - drop * i.min(180) / 216 - i32::from(i % 50 > 30);
                    let up = if charging { (i - 180).max(0) * 3 / 4 } else { -(i - 180).max(0) / 8 };
                    let on_power = charging && i > 180;
                    Point { t: now - (216 - i as u64) * 400, level: (down + up).clamp(0, 100) as u8, flags: u8::from(on_power) * history::CHARGING }
                })
                .collect()
        };
        let more = [
            device("xbox", "Xbox Wireless", DeviceKind::Gamepad, 45),
            device("phone", "Pixel 9", DeviceKind::Phone, 57),
            device("mic", "Wireless microphone with a long name", DeviceKind::Microphone, 12),
            device("speaker", "Speaker", DeviceKind::Speaker, -1),
        ];
        for (look, theme) in [("onyx", Theme::onyx()), ("pearl", Theme::pearl())] {
            for count in [0_usize, 1, 4, 5, 7, 12, 20] {
                let s = 0.85;
                let mut list = vec![mouse.clone()];
                list.extend(others.iter().chain(&more).cycle().take(count.saturating_sub(1)).enumerate().map(|(i, o)| DeviceStatus {
                    key: format!("{} {i}", o.key),
                    charging: o.kind == DeviceKind::Gamepad,
                    connected: i != 3,
                    ..o.clone()
                }));
                let mut d = Dash::new(HWND::default(), mouse.clone(), String::new(), theme, s, BATTERY_TAB);
                let mut h = history::History::default();
                for status in &list {
                    for p in readings(status.percent.max(20) + 24, 24, status.charging) {
                        h.record(&status.key, p.t, i32::from(p.level), p.charging(), false, 3600);
                    }
                }
                let sent = list.iter().take(count).map(|s| encode_live_status(s, "")).collect::<Vec<_>>().join("\n");
                d.update_statuses(&sent);
                d.load_days(&h);
                d.series = h.series(&mouse.key);
                d.reveal = Tween::new(1.0);
                d.recompute();
                let w = (1024.0 * s).round() as i32;
                let strip = device_tiles::grid(count, w - 2 * Shell::side(w, s), s).view;
                save(format!("{look}-devices-{count}"), &mut d, w, (Shell::around_panel() * s) as i32 + battery_panel::usual_height(s) + strip);
            }
        }
        // The states of the Battery section, in the language with the longest texts here.
        crate::i18n::set_language("uk");
        let charge = |level: i32| readings(level, 24, true);
        let gaps = || -> Vec<Point> {
            let cut = |i: usize| (40..70).contains(&i) || (120..170).contains(&i);
            let start = |i: usize| i == 0 || i == 70 || i == 170;
            let keep = readings(54, 24, false).into_iter().enumerate().filter(|(i, _)| !cut(*i));
            keep.map(|(i, p)| Point { flags: if start(i) { history::START } else { 0 }, ..p }).collect()
        };
        let buds = crate::device::Buds { left: 80, right: 62, left_charging: false, right_charging: false, case: None };
        for (name, status, series, open) in [
            ("usual", mouse.clone(), readings(54, 24, false), false),
            ("gaps", mouse.clone(), gaps(), false),
            ("method", mouse.clone(), gaps(), true),
            ("empty", mouse.clone(), Vec::new(), false),
            ("charging", DeviceStatus { charging: true, ..device("pad", "GameSir Cyclone 2", DeviceKind::Gamepad, 62) }, charge(60), false),
            ("off", DeviceStatus { connected: false, ..device("hs", "Arctis Nova 7", DeviceKind::Headset, 48) }, readings(72, 24, false), false),
            ("buds", DeviceStatus { buds: Some(buds), ..device("buds", "Pixel Buds Pro", DeviceKind::Earbuds, 62) }, readings(80, 18, false), false),
        ] {
            let mut d = Dash::new(HWND::default(), status.clone(), String::new(), Theme::onyx(), 0.85, BATTERY_TAB);
            d.devices.extend(others.iter().filter(|o| o.key != status.key).map(|o| (o.clone(), String::new())));
            d.devices.truncate(5);
            d.series = series;
            if name == "buds" {
                d.series_l = readings(98, 18, false);
                d.series_r = readings(80, 18, false);
            }
            d.reveal = Tween::new(1.0);
            d.recompute();
            if open {
                d.toggle_method();
            }
            let strip = device_tiles::grid(5, 870 - 2 * Shell::side(870, 0.85), 0.85).view;
            save(format!("battery-{name}"), &mut d, 870, (Shell::around_panel() * 0.85) as i32 + battery_panel::usual_height(0.85) + strip);
        }
        // Pointing at the chart: at a reading, at both ends and into a gap.
        let week: Vec<Point> = {
            let (mut level, mut out) = (90.0_f64, Vec::<Point>::new());
            for i in 0..7 * 24 * 6_u64 - 20 {
                let (t, hour) = (now - 7 * 86_400 + i * 600 + 12_000, i / 6);
                if hour % 24 < 7 || hour % 31 == 12 {
                    continue;
                }
                let charging = hour % 50 >= 20 && hour % 50 < 23;
                level = (level + if charging { 4.0 } else { -0.3 }).clamp(5.0, 100.0);
                let start = out.last().is_none_or(|p| t - p.t > 600);
                out.push(Point { t, level: level as u8, flags: u8::from(charging) * history::CHARGING | u8::from(start) * history::START });
            }
            out
        };
        for (tab, name, at) in [
            (BATTERY_TAB, "reading", 0.22),
            (BATTERY_TAB, "first", 0.0),
            (BATTERY_TAB, "last", 1.0),
            (BATTERY_TAB, "gap", 0.4),
            (HISTORY_TAB, "week-power", 0.435),
            (HISTORY_TAB, "week-first", 0.0),
            (HISTORY_TAB, "week-last", 1.0),
            (HISTORY_TAB, "week-gap", 0.47),
        ] {
            let mut d = Dash::new(HWND::default(), mouse.clone(), String::new(), Theme::onyx(), 0.85, tab);
            d.series = if tab == HISTORY_TAB { week.clone() } else { gaps() };
            d.range = 2;
            d.reveal = Tween::new(1.0);
            d.recompute();
            let (w, h) = (870, 720);
            let mut b = Buffer::new(w, h).unwrap();
            d.paint(&mut b, w, h);
            let (plot, ..) = d.charts[0];
            d.update_pointer(Some(POINT { x: plot.left + ((plot.right - plot.left - 1) as f32 * at) as i32, y: plot.top + 20 }));
            assert_eq!(d.hover, Some(ID_CHART));
            let mut shown = Buffer::new(w, h).unwrap();
            shown.copy_from(&mut b);
            d.base = Some(b);
            d.paint_overlay(shown.dc);
            let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
            ppm.extend(shown.px().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
            std::fs::write(format!("target/previews/hover-{name}.ppm"), ppm).unwrap();
        }
        // History: every period, the open lists, and little or nothing measured.
        let one = || vec![Point { t: now - 30_000, level: 62, flags: history::START }];
        for (name, series, range, open, theme) in [
            ("24h", week.clone(), 0, None, Theme::onyx()),
            ("3d", week.clone(), 1, None, Theme::onyx()),
            ("7d", week.clone(), 2, Some(false), Theme::onyx()),
            ("30d", week.clone(), 3, Some(true), Theme::onyx()),
            ("light", week.clone(), 1, Some(false), Theme::pearl()),
            ("one", one(), 0, Some(false), Theme::onyx()),
            ("none", Vec::new(), 3, Some(true), Theme::onyx()),
            ("hint", week.iter().filter(|p| p.t < now - 5 * 86_400).copied().collect(), 1, Some(false), Theme::onyx()),
            ("row", week.clone(), 2, Some(false), Theme::onyx()),
            ("row-power", week.clone(), 2, Some(true), Theme::onyx()),
        ] {
            let mut d = Dash::new(HWND::default(), mouse.clone(), String::new(), theme, 0.85, HISTORY_TAB);
            d.devices.extend(others.iter().map(|o| (o.clone(), String::new())));
            d.series = series;
            d.recompute();
            d.choose_period(range);
            d.sessions_open = open;
            d.reveal = Tween::new(1.0);
            if name.starts_with("row") {
                d.hover = Some(ID_SESSION_ROW + 1);
            }
            save(format!("history-{name}"), &mut d, 870, 700);
        }
        // The app settings, with the list open in both modes, and every theme.
        for (name, dark, list, scale) in [("settings", true, false, 0.85), ("settings-list", true, true, 0.85), ("settings-light", false, true, 0.85), ("settings-125", true, true, 1.25)] {
            let mut d = Dash::new(HWND::default(), mouse.clone(), String::new(), if dark { Theme::onyx() } else { Theme::pearl() }, scale, BATTERY_TAB);
            d.look.appearance = if dark { crate::settings::Appearance::Dark } else { crate::settings::Appearance::Light };
            d.devices.extend(others.iter().map(|o| (o.clone(), String::new())));
            d.series = readings(54, 24, false);
            d.reveal = Tween::new(1.0);
            d.recompute();
            let (w, h) = ((1024.0 * scale) as i32, (826.0 * scale) as i32);
            d.toggle_settings();
            d.prefs.page = preferences::APPEARANCE;
            let mut first = Buffer::new(w, h).unwrap();
            d.paint(&mut first, w, h);
            if list {
                d.settings_click(ID_PREFS_THEME);
            }
            save(format!("look-{name}"), &mut d, w, h);
        }
        for p in &crate::palettes::PALETTES {
            let mut d = Dash::new(HWND::default(), mouse.clone(), String::new(), Theme::of(p), 0.85, BATTERY_TAB);
            let mut h = history::History::default();
            let mut list = vec![mouse.clone()];
            list.extend(others.iter().map(|o| DeviceStatus { charging: o.kind == DeviceKind::Gamepad, ..o.clone() }));
            for status in &list {
                for p in readings(status.percent + 24, 24, status.charging) {
                    h.record(&status.key, p.t, i32::from(p.level), p.charging(), false, 3600);
                }
            }
            d.devices = list.into_iter().map(|s| (s, String::new())).collect();
            d.load_days(&h);
            d.series = h.series(&mouse.key);
            d.reveal = Tween::new(1.0);
            d.recompute();
            save(format!("theme-{}-{}", if p.dark { "dark" } else { "light" }, p.name), &mut d, 870, 702);
        }
        // Configure for mice: several stages, one, separate thresholds, an error, a short list, asleep.
        let caps = crate::device::MouseCaps {
            family: "logitech-hidpp".into(), model: "PRO X SUPERLIGHT".into(), connection: "Logitech receiver".into(), dpi: Some((100, 25_600, 50)),
            dpi_writable: true, dpi_stages_max: 5, polling_rates: vec![125, 250, 500, 1000, 2000, 4000, 8000], polling_writable: true, ..Default::default()
        };
        let logitech = DeviceStatus {
            hw: Some((0x046D, 0xC547)), mouse: Some(caps),
            dpi: Some(DpiState { active: 1, stages: vec![(1, 400), (2, 800), (3, 1600), (4, 3200), (5, 6400)] }),
            ..device("logi", "Logitech G PRO X SUPERLIGHT", DeviceKind::Mouse, 75)
        };
        let one = DeviceStatus { dpi: Some(DpiState { active: 0, stages: vec![(1, 800)] }), ..mouse.clone() };
        let pairs: &'static [u16] = Box::leak((2..=26_u16).flat_map(|lift| (1..lift).map(move |landing| lift << 8 | landing)).collect());
        keyboard::tests::paint_previews(&others, &mut |name, d, w, h| save(name, d, w, h));
        for (name, status, theme, s) in [
            ("stages", mouse.clone(), Theme::onyx(), 0.85),
            ("list", mouse.clone(), Theme::onyx(), 0.85),
            ("diagnostics", mouse.clone(), Theme::onyx(), 0.85),
            ("report", logitech.clone(), Theme::onyx(), 0.85),
            ("one", one, Theme::onyx(), 0.85),
            ("cutoff", mouse.clone(), Theme::onyx(), 0.85),
            ("error", mouse.clone(), Theme::onyx(), 0.85),
            ("logitech", logitech, Theme::onyx(), 0.85),
            ("asleep", DeviceStatus { asleep: true, ..mouse.clone() }, Theme::onyx(), 0.85),
            ("light", mouse.clone(), Theme::pearl(), 0.85),
            ("neon", mouse.clone(), Theme::of(crate::palettes::find("Neon", true).unwrap()), 1.25),
        ] {
            let mut d = Dash::new(HWND::default(), status.clone(), String::new(), theme, s, MOUSE_TAB as usize);
            d.devices.extend(others.iter().map(|o| (o.clone(), String::new())));
            d.sync_device_settings(false);
            for (setting, value) in [(MouseSetting::PollingRate, 1000), (MouseSetting::LiftOff, 2), (MouseSetting::AutoSleep, 120), (MouseSetting::LowBatteryThreshold, 20)] {
                let view = match setting {
                    MouseSetting::PollingRate => &mut d.polling_rate,
                    MouseSetting::LiftOff => &mut d.lift_off,
                    MouseSetting::AutoSleep => &mut d.auto_sleep,
                    _ => &mut d.low_battery_threshold,
                };
                if let Some((ticket, None)) = view.pending {
                    view.finish(setting, ticket, MouseSettingReading::Confirmed(value));
                }
            }
            if name == "error" {
                let (change, shown) = d.nudged_dpi(true).unwrap();
                let (ticket, ..) = d.begin_dpi_write(change, Some(shown)).unwrap();
                d.finish_dpi_write(ticket, false);
                let ticket = d.polling_rate.begin(Some(500)).unwrap();
                d.polling_rate.finish(MouseSetting::PollingRate, ticket, MouseSettingReading::Failed);
            }
            let (w, h) = ((1024.0 * s) as i32, (843.0 * s) as i32);
            if name == "cutoff" {
                // No mouse here has both modes open to it yet: drawn for a profile that has.
                d.lift_off_pair.confirmed = Some(17 << 8 | 7);
                d.lift_off_pair.available = true;
                d.lift_off_editor = LiftOffMode::Separate;
                d.confirmed_lift_off_mode = Some(LiftOffMode::Separate);
                let profile = MouseProfile { lift_off_pairs: pairs, ..d.mouse_profile() };
                let mut b = Buffer::new((746.0 * s) as i32, (420.0 * s) as i32).unwrap();
                b.clear(d.theme.panel);
                let (bw, bh) = b.size();
                for _ in 0..2 {
                    d.hits.clear();
                    b.clear(d.theme.panel);
                    d.mouse_tab_for_profile(&mut b, (28.0 * s) as i32, (22.0 * s) as i32, bw, profile);
                    d.draw_help(&mut b, bw);
                    d.hover = Some(ID_HELP_CUTOFF);
                }
                let mut ppm = format!("P6 {bw} {bh} 255\n").into_bytes();
                ppm.extend(b.px().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
                std::fs::write("target/previews/mouse-cutoff.ppm", ppm).unwrap();
                continue;
            }
            let mut first = Buffer::new(w, h).unwrap();
            d.paint(&mut first, w, h);
            match name {
                "list" => d.open_setting_list(MouseSetting::AutoSleep),
                "diagnostics" | "report" => {
                    d.toggle_diagnostics();
                    d.diagnostics_copied = (name == "report").then_some(true);
                }
                _ => {}
            }
            save(format!("mouse-{name}"), &mut d, w, h);
        }
        crate::i18n::set_language("en");
        for (look, theme, s) in [("onyx-085", Theme::onyx(), 0.85_f32), ("pearl-085", Theme::pearl(), 0.85), ("onyx-125", Theme::onyx(), 1.25)] {
            for tab in [BATTERY_TAB, HISTORY_TAB, MOUSE_TAB as usize] {
                let mut d = Dash::new(HWND::default(), mouse.clone(), String::new(), theme, s, tab);
                d.devices.extend(others.iter().map(|o| (o.clone(), String::new())));
                d.series = (0..200_u64).map(|i| Point { t: now - (200 - i) * 400, level: 54 - (i * 24 / 200) as u8, flags: 0 }).collect();
                d.reveal = Tween::new(1.0);
                d.recompute();
                save(format!("{look}-{tab}"), &mut d, (1024.0 * s).round() as i32, (779.0 * s).round() as i32);
            }
        }
    }

    #[test]
    fn navigation_and_footer_texts_fit_in_every_language() {
        let status = DeviceStatus { key: "m".into(), kind: DeviceKind::Mouse, ..Default::default() };
        for s in [0.85_f32, 1.0, 1.5] {
            let (w, h) = ((1024.0 * s).round() as i32, (779.0 * s).round() as i32);
            let mut d = Dash::new(HWND::default(), status.clone(), String::new(), Theme::onyx(), s, 0);
            let mut b = Buffer::new(w, h).unwrap();
            d.paint(&mut b, w, h);
            let nav = d.hits.rect_of(ID_TAB).unwrap();
            let nav_room = nav.right - nav.left - d.px(43.0) - d.px(8.0);
            let (nf, sf) = (d.fonts.get(d.px(14.0), 600, Face::Text), d.fonts.get(d.px(12.0), 400, Face::Text));
            for (code, source) in crate::i18n::BUILT_IN {
                let texts = crate::i18n::parse(source).texts;
                for name in ["Battery", "History", "Configure"] {
                    assert!(b.measure(&texts[name], nf).cx <= nav_room, "{code}: {name} at {s}");
                }
                assert!(b.measure(&texts["Always free"], sf).cx <= d.footer_room, "{code}: Always free at {s}");
            }
        }
    }

    #[test]
    fn only_the_free_part_of_the_header_drags_the_window() {
        let drag = rect(130, 0, 600, 52);
        let hit = |x, y| frame_hit(x, y, drag);
        assert_eq!(hit(400, 30), HTCAPTION);
        for (x, y) in [(60, 30), (760, 30), (830, 30), (400, 60), (400, 400)] {
            assert_eq!(hit(x, y), HTCLIENT, "{x},{y}");
        }
        // No edge resizes the window.
        assert_eq!((hit(400, 660), hit(2, 300), hit(868, 300), hit(868, 660)), (HTCLIENT, HTCLIENT, HTCLIENT, HTCLIENT));
    }

    #[test]
    fn every_section_draws_inside_the_panel_next_to_the_navigation() {
        let status = DeviceStatus {
            key: "razer:00a6".into(), name: "Razer Viper V2 Pro".into(), kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00A6)), connected: true, percent: 30,
            dpi: Some(DpiState { active: 0, stages: vec![(1, 800), (2, 1600)] }),
            ..Default::default()
        };
        for s in [0.85_f32, 1.0, 1.5] {
            let (w, h) = ((1024.0 * s).round() as i32, (779.0 * s).round() as i32);
            for tab in [BATTERY_TAB, HISTORY_TAB, MOUSE_TAB as usize] {
                let mut d = Dash::new(HWND::default(), status.clone(), String::new(), Theme::onyx(), s, tab);
                d.series = vec![Point { t: history::now_secs() - 3600, level: 40, flags: history::START }];
                let mut b = Buffer::new(w, h).unwrap();
                d.paint(&mut b, w, h);
                let panel = d.panel;
                assert!(panel.left > w / 5 && panel.right < w && panel.bottom < h);
                let inside = |r: RECT| r.left >= panel.left && r.right <= panel.right && r.top >= panel.top && r.bottom <= panel.bottom;
                // The window's own controls are outside the panel, everything else inside it.
                for id in [ID_MINIMIZE, ID_CLOSE, ID_TAB, ID_TAB + 1, ID_TAB + MOUSE_TAB as u32] {
                    let r = d.hits.rect_of(id).unwrap();
                    assert!(r.right <= panel.left || r.bottom <= panel.top, "{id}: {r:?}");
                }
                assert!(d.hits.rect_of(ID_TAB + 2).is_none());
                assert!(d.hits.rect_of(ID_DEVICE).unwrap().bottom <= panel.top);
                let section_control = [ID_CHART, ID_CHART, ID_DPI_SLIDER + 1][if tab == MOUSE_TAB as usize { 2 } else { tab }];
                assert!(inside(d.hits.rect_of(section_control).unwrap()), "tab {tab} at {s}");
                assert!(d.charts.iter().all(|(plot, ..)| inside(*plot)));
                // The free part of the header lies between the title and the window buttons.
                assert!(d.drag.left > d.px(60.0) && d.drag.right <= d.hits.rect_of(ID_MINIMIZE).unwrap().left);
                // The panel's frame survives what the sections draw into it.
                let edge = gui::pixel(d.theme.stroke);
                let (mid_x, mid_y) = ((panel.left + panel.right) / 2, (panel.top + panel.bottom) / 2);
                let px = b.px();
                for (x, y) in [(mid_x, panel.top), (mid_x, panel.bottom - 1), (panel.left, mid_y), (panel.right - 1, mid_y)] {
                    let off = (px[(y * w + x) as usize] & 0xFF).abs_diff(edge & 0xFF); // blending rounds by one
                    assert!(off <= 1, "frame at {x},{y}, tab {tab}, scale {s}");
                }
            }
        }
    }

    #[test]
    fn device_information_fits_builtin_translations_at_narrow_widths() {
        let labels = ["Type", "Connection", "Battery voltage", "Dock battery", "Details", "Hardware ID", "Readings stored", "History since", "Device key"];
        let mut b = Buffer::new(1, 1).unwrap();
        let mut fonts = Fonts::default();
        for (code, source) in crate::i18n::BUILT_IN {
            let lang = crate::i18n::parse(source);
            let readings = crate::i18n::fill(&lang.texts["{count} (30 days)"], &[("count", "19")]);
            for scale in [1.0, 1.5, 2.0] {
                let px = |v: f32| (v * scale).round() as i32;
                let lf = fonts.get(px(12.0), 400, Face::Text);
                let vf = fonts.get(px(13.0), 400, Face::Text);
                let label_width = labels.iter().map(|label| b.measure(&lang.texts[*label], lf).cx).max().unwrap() + px(2.0);
                let value_width = [readings.as_str(), "evision:5088"].into_iter().map(|text| b.measure(text, vf).cx).max().unwrap();
                for client_width in [800.0, 640.0] {
                    let width = px(client_width) - 2 * px(28.0) - 2 * px(16.0);
                    let grid = InfoGrid::new(width, label_width, px(8.0), px(84.0));
                    if *code == "en" && client_width == 800.0 {
                        assert_eq!(grid.columns, 3);
                    }
                    for col in 0..grid.columns {
                        let x = col as i32 * grid.cell_width;
                        let (label, value) = grid.text_rects(x, 0, px(20.0));
                        assert!(label.right - label.left >= label_width, "{code} at {client_width} × {scale}");
                        assert!(value.left >= label.right + px(8.0));
                        assert!(value.right - value.left >= value_width, "{code} at {client_width} × {scale}");
                        assert!(value.right + px(8.0) <= x + grid.cell_width);
                        assert!(value.right <= width);
                    }
                }
            }
        }
    }

    #[test]
    fn device_information_reserves_value_space_for_an_oversized_label() {
        let grid = InfoGrid::new(200, 300, 8, 84);
        assert_eq!(grid.columns, 1);
        let (label, value) = grid.text_rects(0, 0, 20);
        assert_eq!(label.right + 8, value.left);
        assert_eq!(value.right - value.left, 84);
        assert_eq!(value.right, 192);
    }

    #[test]
    fn status_round_trip() {
        let s = DeviceStatus {
            key: "logi:unit:ABC".into(),
            name: "Office \"mouse\"".into(),
            via: "2.4 GHz receiver".into(),
            kind: DeviceKind::Mouse,
            percent: 42,
            detail: "L 80%, R 75%".into(),
            charging: true,
            millivolts: 3900,
            hw: Some((0x046D, 0xC547)),
            ..Default::default()
        };
        let (d, reported) = decode_status(&encode_status(&s, "PRO 2 LIGHTSPEED")).unwrap();
        assert_eq!(reported, "PRO 2 LIGHTSPEED");
        assert_eq!((d.key, d.name, d.kind, d.percent, d.charging, d.hw, d.millivolts), (s.key, s.name, s.kind, 42, true, s.hw, 3900));
        assert!(decode_status("").is_none());
        assert!(decode_status("a\u{1F}b").is_none());
    }

    #[test]
    fn live_mouse_status_round_trips_with_and_without_dpi() {
        let mut status = DeviceStatus {
            key: "razer:mouse".into(),
            kind: DeviceKind::Mouse,
            percent: 42,
            connected: true,
            dpi: Some(DpiState { active: 1, stages: vec![(3, 400), (12, 1600), (7, 3200)] }),
            ..Default::default()
        };
        let cached = encode_status(&status, "Razer mouse");
        let message = encode_live_status(&status, "Razer mouse");
        let (live, reported) = decode_status(&message).unwrap();
        let mut previous = message.split(SEP).collect::<Vec<_>>();
        previous.drain(17..19);
        assert_eq!(decode_status(&previous.join(&SEP.to_string())).unwrap().0.dpi, status.dpi);
        assert_eq!(live.dpi, status.dpi);
        assert_eq!(live.live_mouse_dpi().and_then(DpiState::value), Some(1600));
        assert_eq!((live.key.as_str(), live.percent, reported.as_str()), (status.key.as_str(), 42, "Razer mouse"));

        status.dpi = None;
        let without_dpi = encode_live_status(&status, "Razer mouse");
        assert_eq!(without_dpi, cached);
        assert_eq!(decode_status(&without_dpi).unwrap().0.dpi, None);
    }

    #[test]
    fn old_status_records_without_dpi_still_decode() {
        // Oldest supported status layout: it ends at the USB hardware ID.
        let old = ["razer:mouse", "Mouse", "Razer mouse", "Razer receiver", "1", "61", "", "", "0", "0", "0", "1", "0", "1532:00AF"].join(&SEP.to_string());
        let (status, reported) = decode_status(&old).unwrap();
        assert_eq!((status.kind, status.percent, status.hw, reported.as_str()), (DeviceKind::Mouse, 61, Some((0x1532, 0x00AF)), "Razer mouse"));
        assert_eq!(status.dpi, None);
    }

    #[test]
    fn invalid_dpi_does_not_discard_battery_status() {
        let status = DeviceStatus { key: "razer:mouse".into(), percent: 61, ..Default::default() };
        let cached = encode_status(&status, "Razer mouse");
        for raw in ["", "2,7:800", "0,7:800,invalid", "0,7:not-a-number"] {
            let (decoded, _) = decode_status(&format!("{cached}{SEP}{raw}")).unwrap();
            assert_eq!(decoded.percent, 61);
            assert_eq!(decoded.dpi, None);
        }
    }

    #[test]
    fn selecting_another_device_uses_its_own_dpi() {
        let mouse = |key: &str, value: Option<u16>| DeviceStatus {
            key: key.into(),
            kind: DeviceKind::Mouse,
            connected: true,
            dpi: value.map(|value| DpiState { active: 0, stages: vec![(1, value)] }),
            ..Default::default()
        };
        let first = mouse("first", Some(800));
        let mut d = Dash::new(HWND::default(), first, String::new(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        let second = DeviceStatus { kind: DeviceKind::Other, ..mouse("second", Some(1600)) };
        d.devices.push((second, String::new()));
        d.devices.push((mouse("unreported", None), String::new()));
        d.devices.push((DeviceStatus { key: "headset".into(), kind: DeviceKind::Headset, ..Default::default() }, String::new()));

        assert_eq!(d.status.live_mouse_dpi().and_then(DpiState::value), Some(800));
        assert!(d.select_device(1));
        assert_eq!(d.status.live_mouse_dpi().and_then(DpiState::value), Some(1600));
        assert_eq!(d.tab, MOUSE_TAB as usize);
        assert!(d.select_device(2));
        assert_eq!(d.tab, MOUSE_TAB as usize);
        assert_eq!(d.status.dpi, None);
        assert!(d.select_device(3));
        assert_eq!(d.tab, 0);
        assert_eq!(d.status.dpi, None);
    }

    #[test]
    fn status_updates_replace_and_clear_selected_dpi() {
        let mut status = DeviceStatus { key: "selected".into(), kind: DeviceKind::Mouse, connected: true, ..Default::default() };
        let mut d = Dash::new(HWND::default(), status.clone(), String::new(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        status.dpi = Some(DpiState { active: 0, stages: vec![(4, 800), (5, 1200)] });
        d.update_statuses(&encode_live_status(&status, ""));
        assert_eq!(d.status.live_mouse_dpi().and_then(DpiState::value), Some(800));

        status.dpi.as_mut().unwrap().active = 1;
        d.update_statuses(&encode_live_status(&status, ""));
        assert_eq!(d.status.live_mouse_dpi().and_then(DpiState::value), Some(1200));

        let mut no_dpi = status.clone();
        no_dpi.dpi = None;
        d.update_statuses(&encode_live_status(&no_dpi, ""));
        assert_eq!(d.status.dpi, None);

        d.update_statuses(&encode_live_status(&status, ""));
        status.key = "other".into();
        d.update_statuses(&encode_live_status(&status, ""));
        assert_eq!(d.status.key, "other", "the shown device is gone, the other one takes its place");
        assert_eq!(d.status.live_mouse_dpi().and_then(DpiState::value), Some(1200));
    }

    #[test]
    fn dpi_rows_separate_selection_and_editing_and_wait_for_confirmed_status() {
        let mut status = DeviceStatus {
            key: "razer:mouse".into(),
            kind: DeviceKind::Mouse,
            connected: true,
            hw: Some((0x1532, 0x00AF)),
            dpi: Some(DpiState { active: 0, stages: vec![(3, 800), (12, 500)] }),
            ..Default::default()
        };
        let mut d = Dash::new(HWND::default(), status.clone(), String::new(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        let mut buf = Buffer::new(480, 120).unwrap();
        d.mouse_tab(&mut buf, 20, 0, 480);
        let has = |d: &Dash, id: u32| d.hits.rect_of(id).is_some();
        assert!(!has(&d, ID_DPI_STAGE + 3) && has(&d, ID_DPI_STAGE + 12), "the other stage can be chosen");
        assert!(has(&d, ID_DPI_SLIDER + 3) && has(&d, ID_DPI_VALUE + 3), "the active one can be changed");
        assert!(!has(&d, ID_DPI_SLIDER + 12) && !has(&d, ID_DPI_VALUE + 12));
        assert_eq!(d.dpi_stage_device(12), Some("razer:mouse"));
        assert_eq!(d.dpi_stage_device(3), None);
        assert_eq!(d.dpi_value(12), Some(500));
        assert_eq!(d.status.live_mouse_dpi().and_then(DpiState::value), Some(800));

        let reported = status.dpi.as_mut().unwrap();
        reported.active = 1;
        reported.stages[1].1 = 600;
        d.update_statuses(&encode_live_status(&status, ""));
        assert_eq!(d.status.live_mouse_dpi().and_then(DpiState::value), Some(600));
        assert_eq!(d.dpi_value(12), Some(600));
        assert_eq!(d.dpi_stage_device(12), None);
        d.devices.push((DeviceStatus { key: "other".into(), ..status }, String::new()));
        assert!(d.select_device(1));
        assert!(!has(&d, ID_DPI_SLIDER + 3) && !has(&d, ID_DPI_STAGE + 12));
        assert_eq!(d.dpi_stage_device(3), Some("other"));
    }

    #[test]
    fn dpi_profiles_share_slider_editor_and_write_limits() {
        let dpi = DpiState { active: 0, stages: vec![(1, 500)] };
        for (hw, limits) in [
            ((0x1532, 0x00A6), DpiLimits { min: 100, max: 30_000, step: 50 }),
            ((0x1532, 0x00AF), DpiLimits { min: 100, max: 20_000, step: 1 }),
        ] {
            let status = DeviceStatus { kind: DeviceKind::Mouse, hw: Some(hw), ..Default::default() };
            let options = mouse_profile(&status, true).dpi.unwrap();
            assert_eq!(options.limits, limits);
            let track = DpiTrack { left: 100, right: 500, options };
            assert_eq!(track.value_at(20), limits.min);
            assert_eq!(track.value_at(520), limits.max);
            assert_eq!(track.x_at(limits.min), 100);
            assert_eq!(track.x_at(limits.max), 500);
            assert!((100..=500).all(|x| limits.accepts(track.value_at(x))));
            assert_eq!(limits.adjacent(limits.min, true), limits.min + limits.step);
            assert_eq!(limits.adjacent(limits.min, false), limits.min);
            assert_eq!(limits.adjacent(limits.max, true), limits.max);
            assert_eq!(limits.adjacent(limits.max, false), limits.max - limits.step);
            for value in [limits.min - 1, limits.min, limits.min + limits.step, 501, limits.max, limits.max + 1] {
                let expected = (limits.min..=limits.max).contains(&value) && (value != 501 || limits.step == 1);
                assert_eq!(DpiDashboardChange::SetValue { token: 1, value }.allowed(hw, &dpi), expected);
                assert_eq!(parse_dpi_edit_value(&value.to_string(), limits), expected.then_some(value));
            }
        }
    }

    #[test]
    fn viper_dpi_slider_gives_low_steps_separate_click_targets() {
        let status = DeviceStatus {
            key: "razer:00a6".into(),
            kind: DeviceKind::Mouse,
            connected: true,
            hw: Some((0x1532, 0x00A6)),
            dpi: Some(DpiState { active: 0, stages: vec![(1, 500), (2, 800)] }),
            ..Default::default()
        };
        let mut d = Dash::new(HWND::default(), status, String::new(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        let mut buf = Buffer::new(480, 300).unwrap();
        for count in [2, 1] {
            d.status.dpi.as_mut().unwrap().stages.truncate(count);
            d.hits.clear();
            d.mouse_tab(&mut buf, 20, 0, 480);
            let r = d.hits.rect_of(ID_DPI_SLIDER + 1).unwrap();
            let track = DpiTrack::new(r, 8, d.mouse_profile().dpi.unwrap());
            assert_eq!(track.x_at(3200), track.left + ((track.right - track.left) as f32 * 0.7).round() as i32);
            let low_steps = [500, 550, 600].map(|value| track.x_at(value));
            assert!(low_steps.windows(2).all(|xs| xs[1] - xs[0] >= 2));
            assert_eq!(low_steps.map(|x| track.value_at(x)), [500, 550, 600]);
            assert!(d.start_dpi_slider(low_steps[1], r.top + 10));
            assert_eq!(d.displayed_dpi(1, 500), 550);
            assert!(d.step_dpi_slider(true).is_none());
            let DpiSliderInteraction::Dragging(click) = d.release_dpi_slider(low_steps[1]) else { panic!("expected a completed click") };
            let next_step = Some(DpiDashboardChange::SetValue { token: 1, value: 550 });
            assert_eq!(click.change(), next_step);
            assert_eq!(d.step_dpi_slider(true), next_step);
            assert_eq!(d.step_dpi_slider(false), Some(DpiDashboardChange::SetValue { token: 1, value: 450 }));
        }
    }

    #[test]
    fn dpi_slider_a_stationary_thumb_keeps_the_exact_value() {
        let status = DeviceStatus { kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00A6)), ..Default::default() };
        let options = mouse_profile(&status, true).dpi.unwrap();
        let track = DpiTrack { left: 100, right: 500, options };
        let x = track.x_at(825);
        let mut drag = DpiDrag::new(1, track, 825, x, 9);
        assert_eq!(drag.change(), None);
        assert!(drag.move_to(400));
        assert!(options.limits.accepts(drag.value));
        assert_eq!(options.limits.adjacent(825, true), 850);
        assert_eq!(options.limits.adjacent(825, false), 800);
        assert!(drag.move_to(x));
        assert_eq!(drag.change(), None);
    }

    #[test]
    fn dpi_slider_previews_only_its_row_and_reverts_after_a_failed_write() {
        let status = DeviceStatus {
            key: "razer:00a6".into(),
            kind: DeviceKind::Mouse,
            connected: true,
            hw: Some((0x1532, 0x00A6)),
            dpi: Some(DpiState { active: 1, stages: vec![(1, 800), (2, 500)] }),
            ..Default::default()
        };
        let mut d = Dash::new(HWND::default(), status, String::new(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        let mut buf = Buffer::new(640, 300).unwrap();
        d.mouse_tab(&mut buf, 20, 0, 640);
        let r = d.hits.rect_of(ID_DPI_SLIDER + 2).unwrap();
        let track = DpiTrack::new(r, 8, d.mouse_profile().dpi.unwrap());
        assert!(d.start_dpi_slider(track.x_at(500), (r.top + r.bottom) / 2));
        assert!(d.move_dpi_slider(track.right + 30));
        assert_eq!(d.displayed_dpi(2, 500), 30_000);
        assert_eq!(d.displayed_dpi(1, 800), 800);
        assert_eq!(d.dpi_value(2), Some(500));
        assert!(d.pending_dpi_write.is_none());

        let DpiSliderInteraction::Dragging(drag) = d.release_dpi_slider(track.right + 30) else { panic!("expected a completed drag") };
        let change = drag.change().unwrap();
        assert_eq!(change, DpiDashboardChange::SetValue { token: 2, value: 30_000 });
        assert!(matches!(d.release_dpi_slider(track.right), DpiSliderInteraction::Idle));
        let (ticket, _, _) = d.begin_dpi_write(change, Some((drag.token, drag.value))).unwrap();
        assert_eq!(d.displayed_dpi(2, 500), 30_000);
        assert_eq!(d.status.live_mouse_dpi().unwrap().active, 1);
        assert!(d.finish_dpi_write(ticket, false));
        assert_eq!(d.displayed_dpi(2, 500), 500);
        assert_eq!(d.dpi_write_error.as_deref(), Some("razer:00a6"));

        let (ticket, _, _) = d.begin_dpi_write(change, Some((2, 30_000))).unwrap();
        let mut readback = d.status.clone();
        readback.dpi.as_mut().unwrap().stages[1].1 = 30_000;
        d.update_statuses(&encode_live_status(&readback, ""));
        assert!(d.finish_dpi_write(ticket, true));
        assert_eq!(d.status.live_mouse_dpi().unwrap().stages, [(1, 800), (2, 30_000)]);
        assert_eq!(d.status.live_mouse_dpi().unwrap().active, 1);
    }

    #[test]
    fn dpi_slider_ignores_a_stale_release_after_the_table_changes() {
        let mut status = DeviceStatus {
            key: "razer:00a6".into(),
            kind: DeviceKind::Mouse,
            connected: true,
            hw: Some((0x1532, 0x00A6)),
            dpi: Some(DpiState { active: 1, stages: vec![(1, 800), (2, 500)] }),
            ..Default::default()
        };
        let mut d = Dash::new(HWND::default(), status.clone(), String::new(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        let mut buf = Buffer::new(480, 300).unwrap();
        d.mouse_tab(&mut buf, 20, 0, 480);
        let r = d.hits.rect_of(ID_DPI_SLIDER + 2).unwrap();
        assert!(d.start_dpi_slider(r.left + 40, r.top + 10));

        // The same table again leaves the hand on the slider.
        d.update_statuses(&encode_live_status(&status, ""));
        assert!(matches!(d.dpi_slider, DpiSliderInteraction::Dragging(_)));
        status.dpi.as_mut().unwrap().stages[1].1 = 600;
        d.update_statuses(&encode_live_status(&status, ""));
        assert!(matches!(d.release_dpi_slider(r.right), DpiSliderInteraction::Canceled));
        assert!(d.pending_dpi_write.is_none());
        assert_eq!(d.displayed_dpi(2, 600), 600);

        // So does another stage becoming the active one: the slider shows that one now.
        d.hits.clear();
        d.mouse_tab(&mut buf, 20, 0, 480);
        assert!(d.start_dpi_slider(r.left + 40, r.top + 10));
        status.dpi.as_mut().unwrap().active = 0;
        d.update_statuses(&encode_live_status(&status, ""));
        assert!(matches!(d.release_dpi_slider(r.right), DpiSliderInteraction::Canceled));
    }

    #[test]
    fn mouse_setting_requests_preserve_operation_and_connection() {
        for (setting, requested) in [
            (MouseSetting::PollingRate, None),
            (MouseSetting::PollingRate, Some(500)),
            (MouseSetting::LiftOff, Some(2)),
            (MouseSetting::AutoSleep, Some(300)),
            (MouseSetting::LowBatteryThreshold, None),
            (MouseSetting::LowBatteryThreshold, Some(30)),
        ] {
            let request = MouseSettingRequest { setting, ticket: 5, hw: (0x1532, 0x00A6), requested, key: "razer:00a6" };
            let mut data = request.encode();
            assert_eq!(decode_mouse_setting_request(&data), Some(request));
            data[0] = 9;
            assert_eq!(decode_mouse_setting_request(&data), None);
        }
        let invalid = MouseSettingRequest { setting: MouseSetting::LiftOff, ticket: 0, hw: (0x1532, 0x00A6), requested: None, key: "razer:00a6" };
        assert_eq!(decode_mouse_setting_request(&invalid.encode()), None);
        assert_eq!(decode_mouse_setting_request(&[0; 11]), None);
        assert_eq!(MouseSettingReading::decode(MouseSettingReading::ModeUnknown.encode()), MouseSettingReading::ModeUnknown);
    }

    #[test]
    fn polling_rate_below_dpi_uses_only_confirmed_values_for_the_selected_receiver() {
        let status = DeviceStatus {
            key: "razer:00a6".into(),
            kind: DeviceKind::Mouse,
            connected: true,
            hw: Some((0x1532, 0x00A6)),
            dpi: Some(DpiState { active: 0, stages: vec![(1, 800), (2, 500)] }),
            ..Default::default()
        };
        let mut d = Dash::new(HWND::default(), status.clone(), String::new(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        use MouseSetting::PollingRate;
        use MouseSettingReading::Confirmed;
        d.sync_device_settings(false);
        let (read, None) = d.polling_rate.pending.unwrap() else { panic!("expected an initial read") };
        assert_eq!(d.polling_rate.confirmed, None);
        assert_eq!(d.polling_rate.begin(Some(500)), None);
        assert!(d.polling_rate.finish(PollingRate, read, Confirmed(1000)));

        let mut buf = Buffer::new(640, 380).unwrap();
        d.mouse_tab(&mut buf, 20, 0, 640);
        let add = d.hits.rect_of(ID_DPI_ADD).unwrap();
        assert!(d.hits.rect_of(ID_POLLING_RATE).unwrap().top > add.bottom);
        assert!(d.hits.rect_of(ID_POLLING_RATE + 1).is_some());
        assert!(d.hits.rect_of(ID_POLLING_RATE + 2).is_none());
        assert_eq!(d.polling_rate.begin(Some(2000)), None);
        let write = d.polling_rate.begin(Some(500)).unwrap();
        assert_eq!(d.polling_rate.confirmed, Some(1000));
        assert!(d.polling_rate.finish(PollingRate, write, Confirmed(125)));
        assert!(d.polling_rate.failed);
        assert_eq!(d.polling_rate.confirmed, Some(1000));
        let write = d.polling_rate.begin(Some(500)).unwrap();
        assert!(d.polling_rate.finish(PollingRate, write, Confirmed(500)));
        assert_eq!(d.polling_rate.confirmed, Some(500));

        let stale_write = d.polling_rate.begin(Some(125)).unwrap();
        d.devices.push((DeviceStatus { key: "razer:00a5".into(), hw: Some((0x1532, 0x00A5)), ..status.clone() }, String::new()));
        assert!(d.select_device(1));
        assert_eq!(d.polling_rate.confirmed, None);
        assert!(d.polling_rate.pending.is_none());
        assert!(!d.polling_rate.finish(PollingRate, stale_write, Confirmed(125)));
        assert!(d.select_device(0));
        let (fresh_read, None) = d.polling_rate.pending.unwrap() else { panic!("expected a new read") };
        assert!(!d.polling_rate.finish(PollingRate, stale_write, Confirmed(125)));
        assert!(d.polling_rate.finish(PollingRate, fresh_read, Confirmed(125)));
        d.replace_status(DeviceStatus { asleep: true, ..status.clone() }, String::new());
        assert_eq!(d.polling_rate.confirmed, None);
        d.replace_status(status, String::new());
        assert!(d.polling_rate.pending.is_some());
    }

    #[test]
    fn lift_off_requires_explicit_mode_change_and_matching_readback() {
        use MouseSetting::LiftOff;
        use MouseSettingReading::{Confirmed, Failed, ModeUnknown};
        let status = DeviceStatus { key: "razer:00a6".into(), kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00A6)), ..Default::default() };
        let mut d = Dash::new(HWND::default(), status, String::new(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        d.sync_device_settings(false);
        let (read, None) = d.lift_off.pending.unwrap() else { panic!("opening must only read") };
        assert!(d.lift_off.finish(LiftOff, read, ModeUnknown));
        assert!(d.lift_off.available);
        assert_eq!(d.lift_off.confirmed, None);
        d.queue_mouse_setting_write(LiftOff, 2, false);
        assert!(d.lift_off.pending.is_none());
        d.queue_mouse_setting_write(LiftOff, 2, true);
        let (write, Some(2)) = d.lift_off.pending.unwrap() else { panic!("expected an explicitly confirmed write") };
        assert!(d.lift_off.finish(LiftOff, write, Confirmed(1)));
        assert!(d.lift_off.failed);
        assert_eq!(d.lift_off.confirmed, None);

        d.queue_mouse_setting_write(LiftOff, 3, true);
        let (write, Some(3)) = d.lift_off.pending.unwrap() else { panic!("expected a retry") };
        assert_eq!(d.lift_off.confirmed, None);
        assert!(d.lift_off.finish(LiftOff, write, Confirmed(3)));
        assert_eq!(d.lift_off.confirmed, Some(3));
        d.queue_mouse_setting_write(LiftOff, 2, false);
        let (write, Some(2)) = d.lift_off.pending.unwrap() else { panic!("mode was already confirmed") };
        assert!(d.lift_off.finish(LiftOff, write, Failed));
        assert_eq!(d.lift_off.confirmed, None);

        assert!(d.lift_off.select_device(Some(("razer:00a6", (0x1532, 0x00A6))), &[1, 2, 3], true).is_some());
        let (read, None) = d.lift_off.pending.unwrap() else { panic!("reopening must only read") };
        assert!(d.lift_off.finish(LiftOff, read, Failed));
        assert!(d.lift_off.failed && !d.lift_off.available);
    }

    #[test]
    fn lift_off_refresh_tracks_external_levels_without_taking_over_writes() {
        use MouseSetting::LiftOff;
        use MouseSettingReading::{Confirmed, Failed, ModeUnknown};
        let mut view = MouseSettingView::default();
        let read = view.select_device(Some(("viper", VIPER_V2_PRO_RECEIVER)), &[1, 2, 3], false).unwrap();
        assert!(view.finish(LiftOff, read, Confirmed(2)));
        let refresh = view.begin_lift_off_refresh().unwrap();
        assert!(view.pending.is_none());
        assert!(view.begin_lift_off_refresh().is_none());
        assert!(view.finish_lift_off_refresh(Confirmed(3)));
        assert_eq!(view.confirmed, Some(3));
        assert!(view.begin_lift_off_refresh().is_some());
        assert!(view.finish_lift_off_refresh(Failed));
        assert_eq!(view.confirmed, Some(3));
        assert!(view.refresh_failed);
        assert!(view.begin_lift_off_refresh().is_some());
        assert!(view.finish_lift_off_refresh(ModeUnknown));
        assert_eq!(view.confirmed, None);
        assert!(view.begin_lift_off_refresh().is_some());
        let write = view.begin(Some(1)).unwrap();
        assert!(view.refresh_ticket.is_none());
        assert!(view.begin_lift_off_refresh().is_none());
        assert_ne!(refresh, write);
        assert!(view.finish(LiftOff, write, Confirmed(1)));
        assert_eq!(view.confirmed, Some(1));
    }

    #[test]
    fn auto_sleep_keeps_the_last_confirmed_timeout_until_matching_readback() {
        use MouseSetting::AutoSleep;
        use MouseSettingReading::{Confirmed, Failed};
        let status = DeviceStatus { key: "razer:00a6".into(), kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00A6)), ..Default::default() };
        let mut d = Dash::new(HWND::default(), status, String::new(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        d.sync_device_settings(false);
        let (read, None) = d.auto_sleep.pending.unwrap() else { panic!("opening must only read") };
        assert!(d.auto_sleep.finish(AutoSleep, read, Confirmed(600)));
        assert_eq!(d.auto_sleep.options.len(), 15);
        assert_eq!((d.auto_sleep.options.first(), d.auto_sleep.options.last()), (Some(&60), Some(&900)));
        assert!(d.auto_sleep.begin(Some(0)).is_none());
        assert!(d.auto_sleep.begin(Some(901)).is_none());
        assert!(d.auto_sleep.begin(Some(90)).is_none());
        let write = d.auto_sleep.begin(Some(300)).unwrap();
        assert_eq!(d.auto_sleep.confirmed, Some(600));
        assert!(d.auto_sleep.finish(AutoSleep, write, Confirmed(120)));
        assert_eq!(d.auto_sleep.confirmed, Some(600));
        assert!(d.auto_sleep.failed);

        let write = d.auto_sleep.begin(Some(300)).unwrap();
        assert!(d.auto_sleep.finish(AutoSleep, write, Confirmed(300)));
        assert_eq!(d.auto_sleep.confirmed, Some(300));
        assert!(!d.auto_sleep.failed);

        d.sync_device_settings(true);
        let (read, None) = d.auto_sleep.pending.unwrap() else { panic!("reopening must only read") };
        assert!(d.auto_sleep.finish(AutoSleep, read, Confirmed(90)));
        assert_eq!(d.auto_sleep.confirmed, Some(90));
        assert!(!d.auto_sleep.options.contains(&90));

        d.sync_device_settings(true);
        let read = d.auto_sleep.pending.unwrap().0;
        assert!(d.auto_sleep.finish(AutoSleep, read, Failed));
        assert!(d.auto_sleep.failed && !d.auto_sleep.available);
        assert!(d.auto_sleep.confirmed.is_none());
    }

    #[test]
    fn low_battery_threshold_is_below_auto_sleep_and_waits_for_matching_readback() {
        use MouseSetting::LowBatteryThreshold;
        use MouseSettingReading::Confirmed;
        let stock = DeviceStatus { key: "razer:00a6".into(), kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00A6)), ..Default::default() };
        let mut d = Dash::new(HWND::default(), stock.clone(), String::new(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        d.sync_device_settings(false);
        let (read, None) = d.low_battery_threshold.pending.unwrap() else { panic!("opening must only read") };
        assert!(d.low_battery_threshold.finish(LowBatteryThreshold, read, Confirmed(23)));
        assert!(!d.low_battery_threshold.options.contains(&23));
        let sleep_read = d.auto_sleep.pending.unwrap().0;
        assert!(d.auto_sleep.finish(MouseSetting::AutoSleep, sleep_read, Confirmed(600)));
        let mut b = Buffer::new(480, 440).unwrap();
        d.mouse_tab(&mut b, 20, 10, 480);
        assert!(d.hits.rect_of(ID_LOW_BATTERY_THRESHOLD).unwrap().top > d.hits.rect_of(ID_AUTO_SLEEP).unwrap().bottom);

        assert!(d.low_battery_threshold.begin(Some(0)).is_none());
        assert!(d.low_battery_threshold.begin(Some(101)).is_none());
        let write = d.low_battery_threshold.begin(Some(30)).unwrap();
        assert_eq!(d.low_battery_threshold.confirmed, Some(23));
        assert!(d.low_battery_threshold.finish(LowBatteryThreshold, write, Confirmed(20)));
        assert_eq!(d.low_battery_threshold.confirmed, Some(23));
        assert!(d.low_battery_threshold.failed);
        let write = d.low_battery_threshold.begin(Some(30)).unwrap();
        assert!(d.low_battery_threshold.finish(LowBatteryThreshold, write, Confirmed(30)));
        assert_eq!(d.low_battery_threshold.confirmed, Some(30));

        let stale_write = d.low_battery_threshold.begin(Some(20)).unwrap();
        d.replace_status(DeviceStatus { hw: Some((0x1532, 0x00A5)), ..stock }, String::new());
        assert!(d.mouse_profile().low_battery_thresholds.is_empty());
        assert!(!d.low_battery_threshold.finish(LowBatteryThreshold, stale_write, Confirmed(20)));
        d.mouse_tab(&mut b, 20, 10, 480);
        assert!(d.hits.rect_of(ID_LOW_BATTERY_THRESHOLD).is_none());
    }

    #[test]
    fn mouse_page_reflows_for_the_active_device_and_connection() {
        let stock = DeviceStatus {
            key: "razer:00a6".into(), kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00A6)),
            dpi: Some(DpiState { active: 0, stages: vec![(1, 800), (2, 500)] }), ..Default::default()
        };
        let reported = "Razer Viper V2 Pro".to_owned();
        let mut d = Dash::new(HWND::default(), stock.clone(), reported.clone(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        d.sync_device_settings(false);
        let (lift_read, None) = d.lift_off.pending.unwrap() else { panic!("opening must only read lift-off") };
        assert!(d.lift_off.finish(MouseSetting::LiftOff, lift_read, MouseSettingReading::ModeUnknown));
        let read = d.auto_sleep.pending.unwrap().0;
        d.auto_sleep.finish(MouseSetting::AutoSleep, read, MouseSettingReading::Confirmed(600));
        let poll = d.polling_rate.pending.unwrap().0;
        d.polling_rate.finish(MouseSetting::PollingRate, poll, MouseSettingReading::Confirmed(1000));
        let mut b = Buffer::new(480, 440).unwrap();
        let stock_bottom = d.mouse_tab(&mut b, 20, 10, 480);
        assert_eq!(d.mouse_profile().polling_rates, [125, 500, 1000]);
        assert_eq!(d.mouse_profile().lift_off_levels, [1, 2, 3]);
        assert!(d.mouse_profile().lift_off_write_unconfirmed);
        let polling = d.hits.rect_of(ID_POLLING_RATE).unwrap();
        assert!(d.hits.rect_of(ID_AUTO_SLEEP).unwrap().top > polling.bottom);
        assert!(d.hits.rect_of(ID_LIFT_OFF).is_some());
        let stale_write = d.auto_sleep.begin(Some(300)).unwrap();

        let wired = DeviceStatus { hw: Some((0x1532, 0x00A5)), ..stock.clone() };
        d.update_statuses(&encode_live_status(&wired, &reported));
        assert_eq!(d.status.key, stock.key);
        assert_eq!(d.status.hw, wired.hw);
        assert!(d.hits.rect_of(ID_LIFT_OFF).is_none());
        assert!(d.polling_rate.pending.is_none() && d.auto_sleep.pending.is_none());
        assert!(!d.auto_sleep.finish(MouseSetting::AutoSleep, stale_write, MouseSettingReading::Confirmed(300)));
        let wired_bottom = d.mouse_tab(&mut b, 20, 10, 480);
        assert!(wired_bottom < stock_bottom);
        assert!(d.hits.rect_of(ID_DPI_ADD).is_some());
        assert!(d.hits.rect_of(ID_POLLING_RATE).is_none());
        assert!(d.hits.rect_of(ID_AUTO_SLEEP).is_none());

        let separate_cable = DeviceStatus { key: "razer:00a5".into(), dpi: None, ..wired };
        d.update_statuses(&encode_live_status(&separate_cable, &reported));
        assert_eq!(d.status.key, separate_cable.key);
        assert!(d.mouse_profile().dpi.is_some());
        assert!(d.status.live_mouse_dpi().is_none());
        assert!(d.mouse_tab(&mut b, 20, 10, 480) > 10);
        assert!(d.hits.rect_of(ID_DPI_ADD).is_none());

        let other_dongle = DeviceStatus { key: "razer:00b3".into(), hw: Some((0x1532, 0x00B3)), ..separate_cable };
        d.devices.push((other_dongle, String::new()));
        assert!(d.select_device(d.devices.len() - 1));
        assert_eq!(d.mouse_profile(), MouseProfile::default());
        assert!(d.mouse_tab(&mut b, 20, 10, 480) > 10);
        assert_eq!(d.hits.rect_of(ID_DIAGNOSTICS).unwrap().top, 10);
        assert!(d.hits.rect_of(ID_LIFT_OFF).is_none());
    }

    fn logitech_mouse(dpi_writable: bool, polling_writable: bool) -> DeviceStatus {
        DeviceStatus {
            key: "logi:unit:409FAAAA".into(),
            name: "Logitech G PRO X SUPERLIGHT 2".into(),
            via: "Logitech receiver".into(),
            kind: DeviceKind::Mouse,
            percent: 80,
            hw: Some((0x046D, 0xC54D)),
            dpi: Some(DpiState { active: 0, stages: vec![(1, 1600)] }),
            mouse: Some(crate::device::MouseCaps {
                family: "logitech-hidpp".into(),
                model: "Logitech G PRO X SUPERLIGHT 2".into(),
                connection: "Logitech receiver".into(),
                dpi: Some((100, 32000, 50)),
                dpi_writable,
                polling_rates: vec![125, 250, 500, 1000, 2000, 4000, 8000],
                polling_writable,
                host_control: None,
                dpi_stages_max: 0,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn logitech_mouse_tab_shows_only_its_settings() {
        let status = logitech_mouse(true, true);
        let mut d = Dash::new(HWND::default(), status.clone(), "PRO X SUPERLIGHT 2".into(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        // The status line carries the settings to the dashboard process.
        d.update_statuses(&encode_live_status(&status, "PRO X SUPERLIGHT 2"));
        assert_eq!(d.status.mouse, status.mouse);
        let no_dpi = DeviceStatus { dpi: None, ..status.clone() };
        let (back, _) = decode_status(&encode_live_status(&no_dpi, "")).unwrap();
        assert_eq!((back.dpi, back.mouse), (None, no_dpi.mouse.clone()));
        d.sync_device_settings(false);
        let read = d.polling_rate.pending.unwrap().0;
        assert!(d.polling_rate.finish(MouseSetting::PollingRate, read, MouseSettingReading::Confirmed(1000)));
        // Razer-only settings are never asked for.
        assert!(d.lift_off.pending.is_none() && d.auto_sleep.pending.is_none() && d.low_battery_threshold.pending.is_none());
        let mut b = Buffer::new(480, 560).unwrap();
        assert!(d.mouse_tab(&mut b, 20, 10, 480) > 10);
        for i in [0, 1, 2, 4, 5, 6] {
            assert!(d.hits.rect_of(ID_POLLING_RATE + i).is_some(), "rate {i}");
        }
        assert!(d.hits.rect_of(ID_POLLING_RATE + 3).is_none()); // 1000 Hz: the current one
        assert!(d.hits.rect_of(ID_POLLING_RATE + 7).is_none());
        // Seven rates do not fit one 480 px row: they wrap, none narrower than its label.
        let first = d.hits.rect_of(ID_POLLING_RATE).unwrap();
        let last = d.hits.rect_of(ID_POLLING_RATE + 6).unwrap();
        assert!(last.top > first.bottom);
        let font = d.fonts.get(d.px(12.0), 600, Face::Text);
        let widest = b.measure(&mouse_setting_label(MouseSetting::PollingRate, 8000), font).cx;
        assert!(first.right - first.left >= widest + d.px(18.0));
        assert!(d.hits.rect_of(ID_LIFT_OFF).is_none() && d.hits.rect_of(ID_AUTO_SLEEP).is_none());
        assert!(d.hits.rect_of(ID_DPI_ADD).is_none()); // one live DPI value, no stages to add
        // The DPI can be set on the mouse's own grid only.
        assert!(d.begin_dpi_write(DpiDashboardChange::SetValue { token: 1, value: 1625 }, None).is_none());
        let (ticket, key, count) = d.begin_dpi_write(DpiDashboardChange::SetValue { token: 1, value: 3200 }, None).unwrap();
        assert_eq!((key.as_str(), count), ("logi:unit:409FAAAA", 1));
        assert!(d.finish_dpi_write(ticket, false));
        let report = d.diagnostic_summary();
        assert!(report.contains("Model: Logitech G PRO X SUPERLIGHT 2") && report.contains("Connection: Logitech receiver"));
        assert!(report.contains("VID/PID: 046D:C54D") && report.contains("Read · 1000 Hz"));
    }

    #[test]
    fn logitech_levels_from_the_profile_look_like_razer() {
        // A PRO X SUPERLIGHT whose profile format is writable: levels and rate live in the mouse.
        let mut status = logitech_mouse(true, true);
        let caps = status.mouse.as_mut().unwrap();
        caps.dpi_stages_max = 5;
        caps.dpi = Some((100, 25600, 50));
        caps.polling_rates = vec![125, 250, 500, 1000];
        status.dpi = Some(DpiState { active: 0, stages: vec![(1, 800), (2, 1600)] });
        let mut d = Dash::new(HWND::default(), status.clone(), "PRO X SUPERLIGHT".into(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        d.update_statuses(&encode_live_status(&status, "PRO X SUPERLIGHT"));
        assert_eq!(d.status.mouse.as_ref().unwrap().dpi_stages_max, 5);
        d.sync_device_settings(false);
        assert!(d.host_control.pending.is_none()); // no switch: nothing to read
        let read = d.polling_rate.pending.unwrap().0;
        assert!(d.polling_rate.finish(MouseSetting::PollingRate, read, MouseSettingReading::Confirmed(1000)));
        let mut b = Buffer::new(480, 640).unwrap();
        d.mouse_tab(&mut b, 20, 10, 480);
        assert!(d.hits.rect_of(ID_DPI_ADD).is_some()); // "+ Add stage"
        assert!(d.hits.rect_of(ID_DPI_REMOVE + 1).is_some()); // a bin for the active level
        assert!(d.hits.rect_of(ID_DPI_SINGLE).is_none()); // no Razer-only mode switch
        assert!(d.hits.rect_of(ID_HOST_CONTROL).is_none() && d.hits.rect_of(ID_HOST_CONTROL + 1).is_none());
        assert!(d.hits.rect_of(ID_POLLING_RATE).is_some());
        assert!(d.begin_dpi_write(DpiDashboardChange::Add(3200), None).is_some());
        // Diagnostics: only what this mouse has.
        let labels: Vec<String> = d.diagnostic_rows(d.mouse_profile()).into_iter().map(|r| r.label).collect();
        assert_eq!(labels, ["Model", "VID/PID", "Connection", "Build version", "DPI", "Polling rate"]);
        assert!(d.diagnostic_summary().contains("800 DPI (800 / 1600)"));
    }

    #[test]
    fn logitech_control_switch_unlocks_dpi_and_rate() {
        let mut status = logitech_mouse(false, false);
        status.mouse.as_mut().unwrap().host_control = Some(false);
        let mut d = Dash::new(HWND::default(), status, "PRO X SUPERLIGHT".into(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        d.sync_device_settings(false);
        let read = d.host_control.pending.unwrap().0;
        assert!(d.polling_rate.pending.is_none());
        assert!(d.host_control.finish(MouseSetting::HostControl, read, MouseSettingReading::Confirmed(1)));
        d.host_control_known();
        let mut b = Buffer::new(480, 640).unwrap();
        d.mouse_tab(&mut b, 20, 10, 480);
        assert!(d.hits.rect_of(ID_HOST_CONTROL).is_none()); // "Mouse profile" is the current one
        let to_app = d.hits.rect_of(ID_HOST_CONTROL + 1).unwrap();
        assert!(d.hits.rect_of(ID_POLLING_RATE).is_none());
        assert!(d.begin_dpi_write(DpiDashboardChange::SetValue { token: 1, value: 3200 }, None).is_none());
        // The user picks BatteryHub; the mouse confirms.
        d.queue_mouse_setting_write(MouseSetting::HostControl, 2, false);
        let write = d.host_control.pending.unwrap().0;
        assert_eq!(d.host_control.pending.unwrap().1, Some(2));
        assert!(d.host_control.finish(MouseSetting::HostControl, write, MouseSettingReading::Confirmed(2)));
        d.host_control_known();
        assert_eq!(d.status.mouse.as_ref().unwrap().host_control, Some(true));
        let read = d.polling_rate.pending.unwrap().0; // the rate is read now that it can be set
        assert!(d.polling_rate.finish(MouseSetting::PollingRate, read, MouseSettingReading::Confirmed(1000)));
        d.hits.clear();
        let bottom = d.mouse_tab(&mut b, 20, 10, 480);
        assert!(d.hits.rect_of(ID_HOST_CONTROL).is_some() && d.hits.rect_of(ID_HOST_CONTROL + 1).is_none());
        assert!(d.hits.rect_of(ID_POLLING_RATE).is_some());
        assert!(d.hits.rect_of(ID_POLLING_RATE).unwrap().top > to_app.bottom); // the switch comes first
        assert!(bottom > to_app.bottom);
        assert!(d.begin_dpi_write(DpiDashboardChange::SetValue { token: 1, value: 3200 }, None).is_some());
    }

    #[test]
    fn a_failed_first_read_is_asked_again_for_other_mice() {
        // The PRO X SUPERLIGHT asleep: the polling rate read failed and its buttons stayed off.
        let status = logitech_mouse(true, true);
        let mut d = Dash::new(HWND::default(), status.clone(), "PRO X SUPERLIGHT".into(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        d.sync_device_settings(false);
        let read = d.polling_rate.pending.unwrap().0;
        assert!(d.polling_rate.finish(MouseSetting::PollingRate, read, MouseSettingReading::Failed));
        assert!(!d.polling_rate.available && d.polling_rate.pending.is_none());
        d.update_statuses(&encode_live_status(&status, "PRO X SUPERLIGHT")); // the next status
        let again = d.polling_rate.pending.expect("asked again").0;
        assert!(d.polling_rate.finish(MouseSetting::PollingRate, again, MouseSettingReading::Confirmed(1000)));
        assert!(d.polling_rate.available);
        // Razer keeps its behaviour: no automatic second read.
        let viper = DeviceStatus { key: "razer:00a6".into(), kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00A6)), dpi: Some(DpiState { active: 0, stages: vec![(1, 800)] }), ..Default::default() };
        let mut r = Dash::new(HWND::default(), viper.clone(), "Razer Viper V2 Pro".into(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        r.sync_device_settings(false);
        let read = r.polling_rate.pending.unwrap().0;
        assert!(r.polling_rate.finish(MouseSetting::PollingRate, read, MouseSettingReading::Failed));
        r.update_statuses(&encode_live_status(&viper, "Razer Viper V2 Pro"));
        assert!(r.polling_rate.pending.is_none());
    }

    #[test]
    fn bytech_mouse_tab_like_viper() {
        // EWEADN S9 on its receiver (Bytech family): levels, rates, lift-off Low/High, auto sleep.
        let status = DeviceStatus {
            key: "eweadn:1026".into(),
            name: "EWEADN wireless mouse".into(),
            via: "2.4 GHz receiver".into(),
            kind: DeviceKind::Mouse,
            percent: 45,
            hw: Some((0x372E, 0x1026)),
            dpi: Some(DpiState { active: 1, stages: vec![(1, 400), (2, 800), (3, 1600), (4, 3200)] }),
            mouse: Some(crate::device::MouseCaps {
                family: "bytech".into(),
                model: "EWEADN wireless mouse".into(),
                connection: "2.4 GHz receiver".into(),
                dpi: Some((50, 42_000, 50)),
                dpi_writable: true,
                dpi_stages_max: 5,
                polling_rates: vec![125, 250, 500, 1000, 2000, 4000, 8000],
                polling_writable: true,
                lift_off_levels: vec![1, 3],
                auto_sleep_timeouts: vec![60, 120, 180, 300, 600, 900, 1800],
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut d = Dash::new(HWND::default(), status.clone(), "EWEADN wireless mouse".into(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        d.update_statuses(&encode_live_status(&status, "EWEADN wireless mouse"));
        assert_eq!(d.status.mouse, status.mouse); // carried to the dashboard process
        d.sync_device_settings(false);
        for (setting, value) in [(MouseSetting::PollingRate, 1000), (MouseSetting::LiftOff, 1), (MouseSetting::AutoSleep, 60)] {
            let view = match setting {
                MouseSetting::PollingRate => &mut d.polling_rate,
                MouseSetting::LiftOff => &mut d.lift_off,
                _ => &mut d.auto_sleep,
            };
            let read = view.pending.unwrap_or_else(|| panic!("{setting:?} read")).0;
            assert!(view.finish(setting, read, MouseSettingReading::Confirmed(value)));
        }
        assert!(d.low_battery_threshold.pending.is_none()); // not on this mouse
        let mut b = Buffer::new(480, 900).unwrap();
        d.mouse_tab(&mut b, 20, 10, 480);
        assert!(d.hits.rect_of(ID_DPI_ADD).is_some() && d.hits.rect_of(ID_DPI_REMOVE + 2).is_some());
        assert!(d.hits.rect_of(ID_POLLING_RATE).is_some());
        assert!(d.hits.rect_of(ID_LIFT_OFF + 1).is_some()); // "High" (Low is the current one)
        assert!(d.hits.rect_of(ID_AUTO_SLEEP).is_some());
        assert!(d.hits.rect_of(ID_LOW_BATTERY_THRESHOLD).is_none());
        let labels: Vec<String> = d.diagnostic_rows(d.mouse_profile()).into_iter().map(|r| r.label).collect();
        assert_eq!(labels, ["Model", "VID/PID", "Connection", "Build version", "DPI", "Polling rate", "Sensor lift-off", "Auto sleep"]);
        let ticket = d.lift_off.begin(Some(3)).unwrap();
        assert!(d.lift_off.finish(MouseSetting::LiftOff, ticket, MouseSettingReading::Failed));
        d.hits.clear();
        d.mouse_tab(&mut b, 20, 10, 480);
        assert!(d.hits.rect_of(ID_LIFT_OFF + 1).is_some(), "a missed confirmation must not remove S9 controls");
        assert!(d.begin_dpi_write(DpiDashboardChange::SetValue { token: 4, value: 4000 }, None).is_some());
    }

    #[test]
    fn logitech_mouse_in_onboard_mode_is_read_only() {
        let status = logitech_mouse(false, false);
        let mut d = Dash::new(HWND::default(), status, "PRO X SUPERLIGHT 2".into(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        d.sync_device_settings(false);
        assert!(d.polling_rate.pending.is_none()); // no polling control to read
        let mut b = Buffer::new(480, 560).unwrap();
        assert!(d.mouse_tab(&mut b, 20, 10, 480) > 10);
        assert!(d.hits.rect_of(ID_POLLING_RATE).is_none());
        assert!(d.mouse_profile().dpi.is_some_and(|dpi| !dpi.editable));
        assert_eq!(d.status.live_mouse_dpi().and_then(DpiState::value), Some(1600)); // still shown
        assert!(d.begin_dpi_write(DpiDashboardChange::SetValue { token: 1, value: 3200 }, None).is_none());
    }

    #[test]
    fn mouse_diagnostics_reuse_readbacks_and_export_only_the_current_profile() {
        let stock = DeviceStatus {
            key: "razer:private-serial-1234".into(),
            name: "private alias".into(),
            via: "Razer receiver".into(),
            detail: r"C:\private\mouse.txt".into(),
            kind: DeviceKind::Mouse,
            hw: Some((0x1532, 0x00A6)),
            dpi: Some(DpiState { active: 0, stages: vec![(1, 800), (2, 500)] }),
            ..Default::default()
        };
        let mut d = Dash::new(HWND::default(), stock.clone(), "Razer Viper V2 Pro".into(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        d.sync_device_settings(false);
        let read = d.polling_rate.pending.unwrap().0;
        assert!(d.polling_rate.finish(MouseSetting::PollingRate, read, MouseSettingReading::Confirmed(1000)));
        let read = d.auto_sleep.pending.unwrap().0;
        assert!(d.auto_sleep.finish(MouseSetting::AutoSleep, read, MouseSettingReading::Failed));
        let pending_threshold = d.low_battery_threshold.pending;
        assert!(pending_threshold.is_some());
        let (lift_read, None) = d.lift_off.pending.unwrap() else { panic!("opening must only read lift-off") };
        assert!(d.lift_off.finish(MouseSetting::LiftOff, lift_read, MouseSettingReading::ModeUnknown));
        assert!(d.lift_off_pair.pending.is_none());

        let rows = d.diagnostic_rows(d.mouse_profile());
        assert_eq!(rows[4].value, "Read · 800 DPI (800 / 500)");
        assert_eq!(rows[5].value, "Read · 1000 Hz");
        assert_eq!(rows[6].value, "Write not confirmed");
        assert!(rows[6].error);
        assert_eq!(rows[7].value, "Could not read");
        assert!(rows[7].error);
        assert_eq!(rows[8].value, "Loading...");
        let report = d.diagnostic_summary();
        assert!(report.contains("Model: Razer Viper V2 Pro") && report.contains("VID/PID: 1532:00A6"));
        assert!(report.contains("Connection: Razer receiver") && report.contains(crate::install::VERSION));
        assert!(report.contains("Sensor lift-off: Write not confirmed") && report.contains("Auto sleep: Could not read"));
        assert!(!report.contains("private") && !report.contains(".txt"));
        assert_eq!(d.low_battery_threshold.pending, pending_threshold);
        assert!(d.lift_off.pending.is_none() && d.lift_off_pair.pending.is_none());

        let write = d.polling_rate.begin(Some(500)).unwrap();
        assert!(d.polling_rate.finish(MouseSetting::PollingRate, write, MouseSettingReading::Failed));
        assert!(d.diagnostic_summary().contains("Read · 1000 Hz · Write not confirmed"));
        let edit = DpiDashboardChange::SetValue { token: 1, value: 900 };
        let (ticket, _, _) = d.begin_dpi_write(edit, Some((1, 900))).unwrap();
        assert!(!d.diagnostic_summary().contains("900 DPI"));
        assert!(d.finish_dpi_write(ticket, false));
        assert!(d.diagnostic_summary().contains("800 DPI (800 / 500) · Write not confirmed"));

        let cable = DeviceStatus { hw: Some((0x1532, 0x00A5)), dpi: None, ..stock };
        d.replace_status(cable, "Razer Viper V2 Pro".into());
        let report = d.diagnostic_summary();
        assert!(report.contains("VID/PID: 1532:00A5") && report.contains("Connection: USB cable"));
        assert!(report.contains("DPI: Could not read") && report.contains("Polling rate: Not supported by this profile"));
        assert!(report.contains("Sensor lift-off: Not supported by this profile"));
        assert!(!report.contains("1000 Hz") && !report.contains("Write not confirmed"));
    }

    #[test]
    fn mouse_diagnostics_start_collapsed_and_both_controls_are_reachable_in_the_viewport() {
        let stock = DeviceStatus {
            key: "razer:00a6".into(), kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00A6)),
            dpi: Some(DpiState { active: 0, stages: vec![(1, 800), (2, 500), (3, 1000), (4, 1600), (5, 3200)] }),
            ..Default::default()
        };
        let mut d = Dash::new(HWND::default(), stock, String::new(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        let mut b = Buffer::new(480, 360).unwrap();
        d.render_mouse_body(&mut b, 20, 100);
        assert!(!d.diagnostics_expanded && d.panel_scroll_max > 0);
        assert!(d.hits.rect_of(ID_DIAGNOSTICS).is_none());
        d.scroll_panel(d.panel_scroll_max);
        d.render_mouse_body(&mut b, 20, 100);
        assert!(d.hits.rect_of(ID_DIAGNOSTICS).is_some());
        assert!(d.hits.rect_of(ID_COPY_DIAGNOSTICS).is_none());
        assert!(d.hits.rect_of(ID_DPI_SLIDER + 1).is_none());

        d.toggle_diagnostics();
        d.render_mouse_body(&mut b, 20, 100);
        assert!(d.hits.rect_of(ID_DIAGNOSTICS).is_some());
        d.scroll_panel(d.panel_scroll_max);
        d.render_mouse_body(&mut b, 20, 100);
        let copy = d.hits.rect_of(ID_COPY_DIAGNOSTICS).unwrap();
        assert!(copy.top >= 100 && copy.bottom <= 360);
        assert!(d.lift_off.pending.is_none());
    }

    #[test]
    fn dpi_stage_request_decodes_device_key_and_token() {
        assert_eq!(decode_dpi_stage_request(b"\x00razer:00af"), Some(("razer:00af", 0)));
        assert_eq!(decode_dpi_stage_request(b"\x01"), None);
        assert_eq!(decode_dpi_stage_request(b"\x07\xff"), None);
    }

    #[test]
    fn dpi_value_request_and_editor_reject_invalid_values() {
        assert_eq!(decode_dpi_value_request(b"\x07\x58\x02razer:00af"), Some(("razer:00af", 7, 600)));
        assert_eq!(decode_dpi_value_request(b"\x07\x63\x00razer:00af"), None);
        assert_eq!(decode_dpi_value_request(b"\x07\x58\x02"), None);
        assert_eq!(decode_dpi_value_request(b"\x07\x58"), None);
        let status = DeviceStatus { kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00AF)), ..Default::default() };
        let limits = mouse_profile(&status, true).dpi.unwrap().limits;
        for invalid in ["99", "20001", "", "600 DPI"] {
            assert_eq!(parse_dpi_edit_value(invalid, limits), None);
        }
    }

    #[test]
    fn dpi_write_waits_for_confirmation_and_restores_the_list_on_failure() {
        let mut status = DeviceStatus {
            key: "razer:00a6".into(),
            kind: DeviceKind::Mouse,
            connected: true,
            hw: Some((0x1532, 0x00A6)),
            dpi: Some(DpiState { active: 0, stages: vec![(1, 800), (2, 500)] }),
            ..Default::default()
        };
        let mut d = Dash::new(HWND::default(), status.clone(), String::new(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        let mut buf = Buffer::new(480, 300).unwrap();
        d.mouse_tab(&mut buf, 20, 0, 480);
        assert!(d.hits.rect_of(ID_DPI_ADD).is_some());
        assert!(d.hits.rect_of(ID_DPI_REMOVE + 1).is_some());

        let change = DpiDashboardChange::Add(1200);
        let (ticket, key, count) = d.begin_dpi_write(change, None).unwrap();
        assert_eq!((key.as_str(), count), ("razer:00a6", 2));
        assert!(d.begin_dpi_write(change, None).is_none());
        status.dpi.as_mut().unwrap().stages.push((3, 1200));
        d.update_statuses(&encode_live_status(&status, ""));
        d.hits.clear();
        d.mouse_tab(&mut buf, 20, 0, 480);
        assert!(d.hits.rect_of(ID_DPI_ADD).is_none());
        assert_eq!(d.pending_dpi_write_for_device().unwrap().before.stages.len(), 2);
        assert!(!d.finish_dpi_write(ticket + 1, true));
        assert!(d.finish_dpi_write(ticket, false));
        assert_eq!(d.status.dpi.as_ref().unwrap().stages, [(1, 800), (2, 500)]);
        assert_eq!(d.dpi_write_error.as_deref(), Some("razer:00a6"));

        let (ticket, _, _) = d.begin_dpi_write(change, None).unwrap();
        d.update_statuses(&encode_live_status(&status, ""));
        assert!(d.finish_dpi_write(ticket, true));
        assert_eq!(d.status.dpi.as_ref().unwrap().stages.len(), 3);
        assert_eq!(d.dpi_write_error, None);

        d.status.hw = Some((0x1532, 0x00C1));
        assert!(d.begin_dpi_write(change, None).is_none());
        d.status.hw = Some((0x1532, 0x00A5));
        d.status.dpi.as_mut().unwrap().stages.extend([(4, 1600), (5, 3200)]);
        assert!(d.begin_dpi_write(change, None).is_none());
        d.status.dpi.as_mut().unwrap().stages.truncate(1);
        assert!(d.begin_dpi_write(DpiDashboardChange::Remove(1), None).is_none());
    }

    #[test]
    fn dpi_write_request_validates_the_operation_and_stage_count() {
        assert_eq!(decode_dpi_write_request(b"\x05\x00\x00\x00\x04\x01\x00\xB0\x04razer:00a6"), Some(("razer:00a6", 5, 4, DpiDashboardChange::Add(1200))));
        assert_eq!(decode_dpi_write_request(b"\x05\x00\x00\x00\x01\x00\x01\x30\x75razer:00a6"), Some(("razer:00a6", 5, 1, DpiDashboardChange::SetValue { token: 1, value: 30_000 })));
        assert_eq!(decode_dpi_write_request(b"\x05\x00\x00\x00\x02\x02\x01\x00\x00razer:00a6"), Some(("razer:00a6", 5, 2, DpiDashboardChange::Remove(1))));
        assert_eq!(decode_dpi_write_request(b"\x05\x00\x00\x00\x02\x03\x00\x00\x00razer:00a6"), Some(("razer:00a6", 5, 2, DpiDashboardChange::Mode(DpiMode::Single))));
        assert_eq!(decode_dpi_write_request(b"\x05\x00\x00\x00\x01\x04\x00\x00\x00razer:00a6"), Some(("razer:00a6", 5, 1, DpiDashboardChange::Mode(DpiMode::Multiple))));
        assert_eq!(decode_dpi_write_request(b"\x05\x00\x00\x00\x01\x03\x00\x00\x00razer:00a6"), None);
        assert_eq!(decode_dpi_write_request(b"\x05\x00\x00\x00\x05\x01\x00\xB0\x04razer:00a6"), None);
        assert_eq!(decode_dpi_write_request(b"\x05\x00\x00\x00\x01\x02\x01\x00\x00razer:00a6"), None);
        assert_eq!(decode_dpi_write_request(b"\x05\x00\x00\x00\x01\x00\x01\x00\x00razer:00a6"), None);
        assert_eq!(decode_dpi_write_request(b"\x05\x00\x00\x00\x01\x00\x01\xB0\x04"), None);
        assert_eq!(decode_dpi_write_request(b"\x00\x00\x00\x00\x01\x00\x01\xB0\x04razer:00a6"), None);
    }

    #[test]
    fn dpi_mode_controls_follow_the_profile_and_confirmed_stage_count() {
        let mut status = DeviceStatus {
            key: "razer:00a6".into(), kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00A6)),
            dpi: Some(DpiState { active: 1, stages: vec![(1, 800), (2, 500)] }), ..Default::default()
        };
        let mut d = Dash::new(HWND::default(), status.clone(), String::new(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        let mut b = Buffer::new(680, 500).unwrap();
        d.mouse_tab(&mut b, 20, 10, 680);
        assert!(d.hits.rect_of(ID_DPI_SINGLE).is_some());
        assert!(d.hits.rect_of(ID_DPI_MULTIPLE).is_none());
        assert!(d.hits.rect_of(ID_DPI_ADD).is_some());

        let (ticket, _, _) = d.begin_dpi_write(DpiDashboardChange::Mode(DpiMode::Single), None).unwrap();
        assert_eq!(d.pending_dpi_write_for_device().unwrap().before.stages.len(), 2);
        status.dpi = Some(DpiState { active: 0, stages: vec![(1, 500)] });
        d.replace_status(status.clone(), String::new());
        assert!(d.finish_dpi_write(ticket, true));
        d.hits.clear();
        d.mouse_tab(&mut b, 20, 10, 680);
        assert!(d.hits.rect_of(ID_DPI_MULTIPLE).is_some());
        assert!(d.hits.rect_of(ID_DPI_SLIDER + 1).is_some());
        assert!(d.hits.rect_of(ID_DPI_VALUE + 1).is_some());
        assert!(d.hits.rect_of(ID_DPI_ADD).is_none());

        let (ticket, _, _) = d.begin_dpi_write(DpiDashboardChange::Mode(DpiMode::Multiple), None).unwrap();
        assert!(d.finish_dpi_mode_without_saved_stages(ticket));
        d.hits.clear();
        d.mouse_tab(&mut b, 20, 10, 680);
        assert!(d.hits.rect_of(ID_DPI_ADD).is_some());
        assert_eq!(DpiMode::from_dpi(d.status.live_mouse_dpi().unwrap()), DpiMode::Single);

        status.hw = Some((0x1532, 0x00A5));
        d.replace_status(status, String::new());
        d.mouse_tab(&mut b, 20, 10, 680);
        assert!(d.hits.rect_of(ID_DPI_SINGLE).is_none());
        assert!(d.hits.rect_of(ID_DPI_MULTIPLE).is_none());
        assert!(d.hits.rect_of(ID_DPI_SLIDER + 1).is_some());
    }

    #[test]
    fn lift_off_renders_profile_modes_without_queuing_a_write() {
        let status = DeviceStatus { key: "razer:00a6".into(), kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00A6)), ..Default::default() };
        let stock = mouse_profile(&status, false);
        assert_eq!(stock.lift_off_modes(), [true, false]);
        assert!(stock.lift_off_write_unconfirmed);
        let mut d = Dash::new(HWND::default(), status, String::new(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        d.sync_device_settings(false);
        let (read, None) = d.lift_off.pending.unwrap() else { panic!("the stock receiver must only read on open") };
        assert!(d.lift_off.finish(MouseSetting::LiftOff, read, MouseSettingReading::ModeUnknown));
        assert!(d.lift_off_pair.pending.is_none());
        let mut b = Buffer::new(680, 300).unwrap();
        let pairs = &[0x0502, 0x0503, 0x0603];
        for (profile, editor, selector, single, separate) in [
            (MouseProfile::default(), LiftOffMode::Single, false, false, false),
            (MouseProfile { lift_off_levels: &[1, 2, 3], ..Default::default() }, LiftOffMode::Single, false, true, false),
            (MouseProfile { lift_off_pairs: pairs, ..Default::default() }, LiftOffMode::Single, false, false, true),
            (MouseProfile { lift_off_levels: &[1, 2, 3], lift_off_pairs: pairs, ..Default::default() }, LiftOffMode::Single, true, true, false),
            (MouseProfile { lift_off_levels: &[1, 2, 3], lift_off_pairs: pairs, ..Default::default() }, LiftOffMode::Separate, true, false, true),
        ] {
            d.hits.clear();
            d.lift_off.available = true;
            d.lift_off_pair.confirmed = Some(0x0503);
            d.lift_off_editor = editor;
            let bottom = d.mouse_tab_for_profile(&mut b, 20, 10, 680, profile);
            assert_eq!(bottom > 10, single || separate);
            assert_eq!(d.hits.rect_of(ID_LIFT_SEPARATE_MODE).is_some(), selector);
            assert_eq!(d.hits.rect_of(ID_LIFT_OFF).is_some(), single);
            assert_eq!(d.hits.rect_of(ID_LIFT_HEIGHT).is_some(), separate);
            assert_eq!(d.hits.rect_of(ID_LANDING_HEIGHT).is_some(), separate);
            assert!(d.lift_off.pending.is_none() && d.lift_off_pair.pending.is_none());
        }
        d.hits.clear();
        d.lift_off.failed = true;
        d.lift_off_editor = LiftOffMode::Single;
        let both = MouseProfile { lift_off_levels: &[1, 2, 3], lift_off_pairs: pairs, ..Default::default() };
        d.mouse_tab_for_profile(&mut b, 20, 10, 680, both);
        assert!(d.hits.rect_of(ID_LIFT_SEPARATE_MODE).is_none());
        assert!(d.hits.rect_of(ID_LIFT_HEIGHT).is_some());

        d.hits.clear();
        d.mouse_tab_for_profile(&mut b, 20, 10, 680, stock);
        assert!((0..3).all(|offset| d.hits.rect_of(ID_LIFT_OFF + offset).is_some()));
        assert!(d.hits.rect_of(ID_LIFT_HEIGHT).is_none());
    }

    #[test]
    fn what_a_thread_fetched_is_drawn_and_not_the_last_picture_again() {
        let mut d = Dash::new(HWND::default(), DeviceStatus::default(), String::new(), Theme::dark(), 1.0, BATTERY_TAB);
        d.dirty = false;
        DASH.with(|w| *w.borrow_mut() = Some(d));
        wndproc(HWND::default(), WM_DASH_REDRAW, WPARAM(0), LPARAM(0));
        let drawn = DASH.with(|w| w.borrow_mut().take()).unwrap().dirty;
        assert!(drawn);
        for page in [include_str!("addons_page.rs"), include_str!("preferences.rs")] {
            assert!(page.contains("WM_DASH_REDRAW") && !page.contains("InvalidateRect("));
        }
    }

    #[test]
    fn lift_off_sliders_preview_a_valid_pair_and_keep_writes_until_release() {
        let pairs = &[0x0201, 0x0401, 0x0403, 0x0503, 0x0504, 0x0604];
        let status = DeviceStatus { kind: DeviceKind::Mouse, ..Default::default() };
        let mut d = Dash::new(HWND::default(), status, String::new(), Theme::dark(), 1.0, MOUSE_TAB as usize);
        d.lift_off_pair.options = pairs;
        d.lift_off_pair.confirmed = Some(0x0504);
        let mut b = Buffer::new(520, 290).unwrap();
        d.lift_off_pair_section(&mut b, 20, 10, 520, pairs);
        let lift = d.hits.rect_of(ID_LIFT_HEIGHT).unwrap();
        let landing = d.hits.rect_of(ID_LANDING_HEIGHT).unwrap();
        assert_eq!((lift.left, lift.right), (landing.left, landing.right));
        assert!(lift.bottom < landing.top);
        assert_eq!(lift_off_choices(pairs, 0x0504, ID_LIFT_HEIGHT), [0x0201, 0x0403, 0x0504, 0x0604]);
        assert_eq!(lift_off_choices(pairs, 0x0504, ID_LANDING_HEIGHT), [0x0503, 0x0504]);
        assert_eq!(lift_off_choices(pairs, 0x0201, ID_LANDING_HEIGHT), [0x0201]);
        assert!(d.start_lift_off_slider(lift.right - 1, lift.top + 1));
        assert!(d.move_lift_off_slider(lift.left - 10));
        assert_eq!(d.lift_off_pair.confirmed, Some(0x0504));
        assert!(d.lift_off_pair.pending.is_none());
        let LiftOffSliderInteraction::Dragging(drag) = d.release_lift_off_slider(lift.left - 10) else { panic!("expected a completed drag") };
        assert_eq!(drag.preview, 0x0201);
        assert!(d.start_lift_off_slider(lift.left, lift.top + 1));
        assert!(d.cancel_lift_off_slider());
        assert!(matches!(d.release_lift_off_slider(lift.right), LiftOffSliderInteraction::Canceled));
    }

    #[test]
    fn charge_estimate_round_trips_as_a_separate_optional_field() {
        let s = DeviceStatus { key: "g435:0acb".into(), percent: 100, charging_estimated: true, ..Default::default() };
        let line = encode_status(&s, "");
        let d = decode_status(&line).unwrap().0;
        assert!(d.is_charging_estimated());
        assert!(!d.is_charging());
        assert!(!d.is_full());
        assert!(d.shows_full());

        let old = line.split(SEP).take(16).collect::<Vec<_>>().join(&SEP.to_string());
        assert!(!decode_status(&old).unwrap().0.is_charging_estimated());
        let asleep = DeviceStatus { asleep: true, ..s };
        assert!(!decode_status(&encode_status(&asleep, "")).unwrap().0.is_charging_estimated());
    }

    #[test]
    fn cached_reading_and_measurement_time_round_trip() {
        let s = DeviceStatus {
            key: "rapoo:1464".into(),
            percent: 71,
            charging: true,
            awaiting_report: true,
            measured_at: Some(42),
            ..Default::default()
        };
        let line = encode_status(&s, "");
        let d = decode_status(&line).unwrap().0;
        assert_eq!((d.percent, d.awaiting_report, d.measured_at), (71, true, Some(42)));
        assert!(!d.shows_charging());
        let old = line.split(SEP).take(17).collect::<Vec<_>>().join(&SEP.to_string());
        let d = decode_status(&old).unwrap().0;
        assert_eq!((d.percent, d.awaiting_report, d.measured_at), (71, false, None));
    }

    #[test]
    fn local_time_from_utc() {
        // Stored times are UTC; the local midnight of a time is at 00:00 local and not after it.
        for t in [1_795_300_000u64, 1_800_000_000, 1_811_111_111] {
            let m = local_midnight(t);
            assert!(m <= t && t - m < 86_400 + 3600);
            assert_eq!((local(m).hour, local(m).minute), (0, 0));
            assert_eq!(local(t).day, local(m).day);
        }
        let before = local(1_795_300_000).hour;
        time_zone_changed(); // read again: same results
        assert_eq!(local(1_795_300_000).hour, before);
    }

    #[test]
    fn time_texts() {
        let now = 1_795_300_000;
        assert_eq!(fmt_ago(now - 30, now), "just now");
        assert_eq!(fmt_ago(now - 600, now), "10 min ago");
        assert_eq!(fmt_ago(now - 5 * 3600, now), "5 h ago");
        assert_eq!(fmt_ago(now - 3 * 86_400, now), "3 d ago");
        let m = local_midnight(now);
        assert!(m <= now && now - m < 86_400 + 3600);
        let l = local(m);
        assert_eq!((l.hour, l.minute, l.second), (0, 0, 0));
        assert_eq!(fmt_when(m + 3600 * 14 + 120, m + 3600 * 15), "14:02");
    }

    #[test]
    fn buds_round_trip() {
        let s = DeviceStatus {
            key: "airpods:2014:AirPods Pro".into(),
            name: "AirPods Pro".into(),
            kind: DeviceKind::Earbuds,
            percent: 40,
            buds: Some(crate::device::Buds { left: -1, right: 40, left_charging: false, right_charging: true, case: None }),
            ..Default::default()
        };
        let (d, _) = decode_status(&encode_status(&s, "")).unwrap();
        assert_eq!((d.kind, d.buds), (DeviceKind::Earbuds, s.buds));
        // An older line without the buds field still reads.
        let line = encode_status(&s, "");
        let old: Vec<&str> = line.split(SEP).take(14).collect();
        assert_eq!(decode_status(&old.join(&SEP.to_string())).unwrap().0.buds, None);
    }
}
