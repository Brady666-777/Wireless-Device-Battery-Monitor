//! Device dashboard: one window per device with its level, charging state, connection, the
//! battery history of the last 7 days (charts with charging marked), charge / discharge sessions
//! and statistics. Opened from the device's right-click menu.
//!
//! It runs as its own short-lived process (`batteryhub-taskbar.exe --dashboard <tab> <device>`),
//! so the taskbar program keeps its small footprint and gets back nothing to free when it closes.
//! It reads the history file; the taskbar program sends it fresh readings (WM_COPYDATA) and tells
//! it when the history file was written. Painting happens only when something changed, the
//! timer runs only while an animation runs, and the hover crosshair redraws just the chart.
use std::cell::RefCell;
use std::ffi::c_void;
use std::path::Path;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_TAB};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::device::{AWAITING_REPORT_LABEL, DeviceKind, DeviceStatus};
use crate::gui::{self, Buffer, Face, Fonts, Hits, Theme, Tween, rect};
use crate::history::{self, Point};
use crate::i18n::{n_, tr, trf};
use crate::stats::{self, Stats, fmt_hours, fmt_rate};

pub const CLASS: PCWSTR = w!("BatteryHub.Dashboard");
/// Posted by the taskbar program: the history file was written (read it again).
pub const WM_DASH_RELOAD: u32 = WM_APP + 30;
/// Posted by the taskbar program: show tab `wparam` and come to the front.
pub const WM_DASH_TAB: u32 = WM_APP + 31;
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
/// To the taskbar program: run a device menu item. The data is the device key, a unit separator
/// (U+001F) and the item number (the Settings tab's controls).
pub const COPY_ACTION: usize = 6;
/// The taskbar program's hidden main window.
const TASKBAR_CLASS: PCWSTR = w!("BatteryHub.Taskbar.Main");
const TIMER_ANIM: usize = 1;
const KEY_PROP: PCWSTR = w!("BatteryHub.DeviceKey");
const SETTINGS_KEY: &str = crate::install::TASKBAR.settings_key;
const EDITION: &str = crate::install::TASKBAR.short;

const TABS: [&str; 4] = [n_("Overview"), n_("History"), n_("Statistics"), n_("Settings")];
const RANGES: [(&str, u64); 3] = [(n_("24 hours"), 24 * 3600), (n_("3 days"), 3 * 24 * 3600), (n_("7 days"), 7 * 24 * 3600)];
const ID_TAB: u32 = 1; // + tab
const ID_RANGE: u32 = 10; // + range
const ID_RENAME: u32 = 20;
/// + chart (two charts for earbuds: left and right bud).
const ID_CHART: u32 = 30;
const ID_RESET: u32 = 25;
const ID_DELETE: u32 = 26;
const ID_RESET_ICON: u32 = 27;
/// + device in the device bar.
/// Width of the navigation on the left (px at 100 %).
const SIDEBAR: f32 = 190.0;
const ID_TOUR_NEXT: u32 = 71;
const ID_TOUR_BACK: u32 = 72;
const ID_TOUR_CLOSE: u32 = 73;
const ID_TOUR_OPEN: u32 = 74;
/// The welcome tour: glyph, title and text of each step.
const TOUR: [(char, &str, &str); 4] = [
    ('\u{E83F}', n_("Welcome to BatteryHub"), n_("The batteries of your wireless devices, always in view. A quick tour takes half a minute.")),
    (crate::ui::glyph::DASHBOARD_MDL2, n_("Your devices"), n_("Every device with a battery sits on the taskbar. Pick one with the chips at the top of this window.")),
    (crate::ui::glyph::HISTORY, n_("Hover and right-click"), n_("Hover over a device on the taskbar for a card with the details. Right-click it for a short menu.")),
    (crate::ui::glyph::SETTINGS, n_("Everything else is here"), n_("History, statistics and every setting of a device are in this window. Each setting says what it does.")),
];
const ID_DEVICE: u32 = 100;
const ID_CARD: u32 = 200; // + card
/// + index into `Dash::items`: a control of the Settings tab.
const ID_SETTING: u32 = 10_000;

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

/// One device's status (and the name it reports itself, when the user renamed it) as one line.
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

/// Reads a line of `encode_status`: (status, reported name).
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
        measured_at: f.get(18).and_then(|at| at.parse().ok()),
        full: f[9] == "1",
        asleep: f[10] == "1",
        connected: f[11] == "1",
        millivolts: f[12].parse().unwrap_or(0),
        hw,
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

pub fn any_open() -> bool {
    unsafe { FindWindowW(CLASS, None).is_ok_and(|h| !h.0.is_null()) }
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
    let text: String = list.iter().map(|(s, r)| encode_status(s, r)).collect::<Vec<_>>().join("\n");
    let bytes = text.into_bytes();
    let cds = COPYDATASTRUCT { dwData: COPY_STATUSES, cbData: bytes.len() as u32, lpData: bytes.as_ptr() as *mut c_void };
    for h in all {
        unsafe {
            // A dashboard that hangs must not stall the taskbar: time out after 200 ms.
            let _ = SendMessageTimeoutW(h, WM_COPYDATA, WPARAM(from), LPARAM(&cds as *const _ as isize), SMTO_ABORTIFHUNG, 200, None);
        }
    }
}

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
        let _ = std::process::Command::new(exe).arg("--dashboard").arg("0").arg(encode_status(s, reported)).arg("welcome").spawn();
    }
}

/// Opens the dashboard of `s` on `tab`, or brings its open dashboard to the front on that tab.
pub fn open(s: &DeviceStatus, reported: &str, tab: u8) {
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
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--dashboard").arg(tab.to_string()).arg(encode_status(s, reported)).spawn();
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
        const MONTHS: [&str; 12] =
            [n_("Jan"), n_("Feb"), n_("Mar"), n_("Apr"), n_("May"), n_("Jun"), n_("Jul"), n_("Aug"), n_("Sep"), n_("Oct"), n_("Nov"), n_("Dec")];
        let date = trf("{month} {day}", &[("month", &tr(MONTHS[(l.month as usize).clamp(1, 12) - 1])), ("day", &l.day.to_string())]);
        format!("{date} {:02}:{:02}", l.hour, l.minute)
    }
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

struct Dash {
    hwnd: HWND,
    theme: Theme,
    s: f32,
    fonts: Fonts,
    /// Everything except the hover crosshair; repainted only when `dirty`.
    base: Option<Buffer>,
    dirty: bool,
    /// The chart area with the crosshair, while the mouse is over the chart.
    overlay: Option<Buffer>,
    status: DeviceStatus,
    reported: String,
    /// Current and previously seen devices (status, reported name), in strip order.
    devices: Vec<(DeviceStatus, String)>,
    series: Vec<Point>,
    /// Earbuds: each bud's own history (empty otherwise).
    series_l: Vec<Point>,
    series_r: Vec<Point>,
    stats: Stats,
    tab: usize,
    range: usize,
    /// x of the tab underline, and the chart drawing itself in from the left.
    underline: Tween,
    underline_w: Tween,
    reveal: Tween,
    /// The header's ring, number and bar filling up: only when the window opens or the device changes.
    intro: Tween,
    /// The "B" of the name lit by a click on the name (since when), and the holiday animation's start.
    /// The welcome tour: the step shown (None: no tour), when the tour opened, when the step began.
    tour: Option<usize>,
    tour_started: std::time::Instant,
    tour_at: std::time::Instant,
    /// The tour is closing: since when (it fades out before it is gone).
    tour_exit: Option<std::time::Instant>,
    /// The step before this one and the way the tour is going (1 forward, -1 back); the tour ended with Start.
    tour_prev: Option<usize>,
    tour_dir: i32,
    tour_done: bool,
    /// The window as it looks under the tour, kept so the tour's frames do not redraw it.
    under: Option<Vec<u32>>,
    hits: Hits,
    hover: Option<u32>,
    tracking: bool,
    /// The charts' plot areas (px), time ranges and series (0 device, 1 left bud, 2 right bud).
    charts: Vec<(RECT, u64, u64, u8)>,
    mouse: Option<POINT>,
    /// Settings tab: how far it is scrolled (px) and the menu item of every control, by hit id.
    scroll: i32,
    items: Vec<usize>,
    max_scroll: i32,
    /// The switches of the Settings tab, by menu item: 0 off .. 1 on, moving when one is clicked.
    toggles: std::collections::HashMap<usize, Tween>,
}

thread_local! {
    static DASH: RefCell<Option<Dash>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Dash) -> R) -> Option<R> {
    DASH.with(|d| d.try_borrow_mut().ok().and_then(|mut d| d.as_mut().map(f)))
}

impl Dash {
    fn new(hwnd: HWND, status: DeviceStatus, reported: String, theme: Theme, s: f32, tab: usize) -> Self {
        Self {
            hwnd,
            theme,
            s,
            fonts: Fonts::default(),
            base: None,
            dirty: true,
            overlay: None,
            devices: vec![(status.clone(), reported.clone())],
            status,
            reported,
            series: Vec::new(),
            series_l: Vec::new(),
            series_r: Vec::new(),
            stats: Stats::default(),
            tab,
            range: 1,
            underline: Tween::new(0.0),
            underline_w: Tween::new(0.0),
            reveal: Tween::new(0.0),
            intro: Tween::new(0.0),
            tour: None,
            tour_started: std::time::Instant::now(),
            tour_at: std::time::Instant::now(),
            tour_exit: None,
            tour_prev: None,
            tour_dir: 1,
            tour_done: false,
            under: None,
            hits: Hits::default(),
            hover: None,
            tracking: false,
            charts: Vec::new(),
            mouse: None,
            scroll: 0,
            items: Vec::new(),
            max_scroll: 0,
            toggles: Default::default(),
        }
    }

    fn px(&self, v: f32) -> i32 {
        (v * self.s).round() as i32
    }

    fn load_history(&mut self) {
        let h = std::fs::read(history::History::path(EDITION)).map(|b| history::History::decode(&b)).unwrap_or_default();
        // Only this device's points are kept.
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

    fn invalidate(&mut self) {
        self.dirty = true;
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn animating(&self) -> bool {
        self.underline.running() || self.underline_w.running() || self.reveal.running() || self.intro.running() || self.toggles.values().any(|t| t.running()) || self.tour_busy()
    }

    /// The tour is moving: opening, a step changing, closing, or its lights still drifting.
    fn tour_busy(&self) -> bool {
        self.tour.is_some() && (self.tour_exit.is_some() || self.tour_started.elapsed().as_secs_f32() < 6.2 || self.tour_at.elapsed().as_secs_f32() < 0.6)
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

    fn set_tab(&mut self, tab: usize) {
        if tab == self.tab || tab >= TABS.len() {
            return;
        }
        self.tab = tab;
        self.scroll = 0;
        self.toggles.clear();
        self.reveal = Tween::new(0.0);
        self.reveal.go(1.0, 450.0);
        self.start_anim();
        self.invalidate();
    }

    /// Shows another device (clicked in the device bar).
    fn switch_device(&mut self, i: usize) {
        let Some((s, reported)) = self.devices.get(i).cloned() else { return };
        if s.key == self.status.key {
            return;
        }
        self.status = s;
        self.toggles.clear();
        self.reported = reported;
        set_title(self.hwnd, &self.status.name);
        set_key_prop(self.hwnd, &self.status.key);
        self.load_history();
        self.reveal = Tween::new(0.0);
        self.reveal.go(1.0, 450.0);
        self.intro = Tween::new(0.0);
        self.intro.go(1.0, 700.0);
        self.start_anim();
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
        let (w, h) = self.client();
        if self.base.as_ref().is_none_or(|b| b.size() != (w, h)) {
            self.base = Buffer::new(w, h);
            self.overlay = None;
        }
        let Some(mut b) = self.base.take() else { return };
        self.hits.clear();
        if let Some(under) = self.under.as_ref().filter(|u| self.tour.is_some() && u.len() == b.px().len()) {
            b.px().copy_from_slice(under);
            self.tour_card(&mut b);
            self.base = Some(b);
            self.dirty = false;
            return;
        }
        self.under = None;
        let t = self.theme;
        b.clear(t.bg);
        // The content is laid out as a window `side` wider than the real one, with a margin of
        // `side` + 28 px on both sides: its right edge ends up 28 px from the real edge.
        let side = self.px(SIDEBAR);
        let (pad, w) = (side + self.px(28.0), w + side);
        self.charts.clear();
        self.sidebar(&mut b, side, h);
        let top = self.device_bar(&mut b, pad, w);
        let y = self.header(&mut b, pad, top, w);
        match self.tab {
            0 => self.overview(&mut b, pad, y, w, h),
            1 => self.history_tab(&mut b, pad, y, w, h),
            3 => self.settings_tab(&mut b, pad, y, w, h),
            _ => self.stats_tab(&mut b, pad, y, w, h),
        }
        self.device_tooltip(&mut b, pad, w);
        if self.tour.is_some() {
            self.under = Some(b.px().to_vec());
        }
        self.tour_card(&mut b);
        self.base = Some(b);
        self.dirty = false;
    }

    /// Every device as a chip, with separate styles for the selected and disconnected devices.
    /// Returns the y where the header starts.
    fn device_bar(&mut self, b: &mut Buffer, pad: i32, w: i32) -> i32 {
        let t = self.theme;
        let (y, h) = (self.px(14.0), self.px(34.0));
        let f = self.fonts.get(self.px(13.0), 400, Face::Text);
        let fsel = self.fonts.get(self.px(13.0), 600, Face::Text);
        let gf = self.fonts.get(self.px(15.0), 400, Face::Icons);
        let offline_color = if t.dark { crate::ui::rgb(230, 179, 101) } else { t.orange };
        let mut list: Vec<_> = self.devices.iter().map(|(s, _)| s).collect();
        if !list.iter().any(|s| s.key == self.status.key) {
            list.push(&self.status);
        }
        let marker_room = self.px(18.0);
        let name_width = list.iter().map(|s| b.measure(s.name.trim(), fsel).cx).max().unwrap_or(0);
        let cw = (name_width + self.px(46.0) + marker_room).min(self.px(144.0)).min(w - 2 * pad);
        let label_room = cw - self.px(40.0) - marker_room;
        // Every device, in as many rows as they need.
        let (mut x, mut y) = (pad, y);
        for (i, s) in list.iter().enumerate() {
            let sel = s.key == self.status.key;
            let offline = !s.connected;
            if x + cw > w - pad && x > pad {
                x = pad;
                y += h + self.px(8.0);
            }
            let fill = if sel {
                gui::mix(t.card, t.accent, 0.22)
            } else if self.hover == Some(ID_DEVICE + i as u32) {
                t.card_hover
            } else {
                t.card
            };
            let stroke = if sel {
                gui::mix(t.stroke, t.accent, 0.6)
            } else if offline {
                gui::mix(t.stroke, offline_color, if t.dark { 0.41 } else { 0.6 })
            } else {
                t.stroke
            };
            b.card(x as f32, y as f32, cw as f32, h as f32, (h / 2) as f32, fill, stroke);
            let ic = if sel { t.accent } else { t.dim };
            let icon_r = rect(x + self.px(10.0), y, self.px(22.0), h);
            if s.kind == DeviceKind::Earbuds {
                let (l, r) = s.buds.map(|bb| (bb.left >= 0, bb.right >= 0)).unwrap_or((true, true));
                draw_buds(b, (icon_r.left + self.px(11.0)) as f32, (y + h / 2) as f32, self.px(17.0) as f32, ic, l, r);
            } else if let Some(sp) = custom_icon(&s.key, icon_r.right - icon_r.left) {
                b.rgba(&sp.px, sp.w, icon_r.left + ((icon_r.right - icon_r.left - sp.w) / 2), y + ((h - sp.h) / 2), 1.0);
            } else {
                b.text(&s.kind.glyph().to_string(), gf, ic, icon_r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            let c = if !s.has_live_state() {
                t.faint
            } else if sel {
                t.text
            } else {
                t.dim
            };
            let label = s.name.trim();
            if !label.is_empty() && label_room > 0 {
                b.text(label, if sel { fsel } else { f }, c, rect(x + self.px(34.0), y, label_room, h), DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            }
            if offline {
                let (cx, cy) = ((x + cw - self.px(14.0)) as f32, y as f32 + h as f32 / 2.0);
                let r = 4.5 * self.s;
                let d = r * std::f32::consts::FRAC_1_SQRT_2;
                b.arc(cx, cy, r, self.s, 1.0, offline_color, 1.0);
                b.line(cx - d, cy + d, cx + d, cy - d, self.s, offline_color, 1.0);
            }
            if list.len() > 1 {
                self.hits.add(rect(x, y, cw, h), ID_DEVICE + i as u32);
            }
            x += cw + self.px(8.0);
        }
        y + h + self.px(24.0)
    }

    fn device_tooltip_target(&self, hit: Option<u32>) -> Option<u32> {
        let id = hit?;
        let i = id.checked_sub(ID_DEVICE)?;
        let (s, _) = self.devices.get(i as usize)?;
        (!s.connected && s.key != self.status.key).then_some(id)
    }

    fn device_tooltip(&mut self, b: &mut Buffer, pad: i32, w: i32) {
        let hit = self.mouse.and_then(|m| self.hits.at(m.x, m.y));
        let Some(id) = self.device_tooltip_target(hit) else { return };
        let Some(chip) = self.hits.rect_of(id) else { return };
        let label = tr("Disconnected");
        let f = self.fonts.get(self.px(12.0), 400, Face::Text);
        let size = b.measure(&label, f);
        let (width, height) = (size.cx + self.px(16.0), size.cy + self.px(8.0));
        let (x, y) = (chip.left.min(w - pad - width), chip.bottom + self.px(4.0));
        let t = self.theme;
        b.card(x as f32, y as f32, width as f32, height as f32, 4.0 * self.s, t.card_hover, t.stroke);
        b.text(&label, f, t.text, rect(x, y, width, height), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }

    /// Updates the pointer and returns whether hover feedback requires repainting the base buffer.
    fn update_pointer(&mut self, mouse: Option<POINT>) -> bool {
        let previous_hover = self.hover;
        let previous_mouse = self.mouse;
        let hit = mouse.and_then(|m| self.hits.at(m.x, m.y));
        self.hover = hit;
        self.mouse = mouse;
        let chart_entry_or_exit = (hit.is_none() && is_chart(previous_hover)) || (previous_hover.is_none() && is_chart(hit));
        if hit != previous_hover && (mouse.is_none() || !chart_entry_or_exit) {
            return true;
        }
        // A status update can move a chip under the stationary pointer. The tooltip is painted
        // against the latest layout, so use that same layout for the previous pointer position.
        let previous_hit = previous_mouse.and_then(|m| self.hits.at(m.x, m.y));
        self.device_tooltip_target(previous_hit) != self.device_tooltip_target(hit)
    }

    fn header(&mut self, b: &mut Buffer, pad: i32, top: i32, w: i32) -> i32 {
        let t = self.theme;
        let d = self.status.clone();
        let low = crate::settings::is_low(&d, crate::settings::threshold(SETTINGS_KEY, &d.key));
        let threshold = crate::settings::threshold(SETTINGS_KEY, &d.key);
        let level_colour = |percent: i32, charging: bool| {
            if d.awaiting_report {
                t.faint
            } else if charging {
                t.blue
            } else if percent <= threshold {
                t.red
            } else {
                t.green
            }
        };
        // The header sits on a softly tinted card; its ring and number fill up as the page opens.
        let grow = gui::ease_out(self.intro.value());
        // Its edges line up with the cards below; the content sits inside by `inset`.
        let inset = self.px(16.0);
        let (cl, ct) = (pad, top - self.px(12.0));
        let pad = pad + inset;
        b.card(cl as f32, ct as f32, (w - 2 * cl) as f32, (self.px(if self.status.measured_at.is_some() && d.awaiting_report { 114.0 } else { 100.0 })) as f32, self.px(12.0) as f32, gui::mix(t.card, t.accent, 0.05), gui::mix(t.stroke, t.accent, 0.25));
        // Device glyph in a tinted circle, ringed by its battery level.
        let r = self.px(30.0) as f32;
        let (cx, cy) = (pad as f32 + r, top as f32 + r);
        let ring_t = self.px(4.0) as f32;
        b.circle(cx, cy, r - ring_t - self.px(3.0) as f32, gui::mix(t.card, t.accent, 0.18), 1.0);
        b.arc(cx, cy, r - ring_t / 2.0, ring_t, 1.0, t.track, 1.0);
        if d.connected && d.percent > 0 {
            b.arc(cx, cy, r - ring_t / 2.0, ring_t, d.percent.min(100) as f32 / 100.0 * grow, level_colour(d.percent, d.charging || d.is_charging_estimated()), 1.0);
        }
        if d.kind == DeviceKind::Earbuds {
            let (l, rr) = d.buds.map(|bb| (bb.left >= 0, bb.right >= 0)).unwrap_or((true, true));
            draw_buds(b, cx, cy, self.px(30.0) as f32, t.accent, l, rr);
        } else if let Some(sp) = custom_icon(&d.key, (2.0 * r).round() as i32) {
            let box_r = rect(pad, top, 2 * r as i32, 2 * r as i32);
            b.rgba(
                &sp.px,
                sp.w,
                box_r.left + ((box_r.right - box_r.left - sp.w) / 2),
                box_r.top + ((box_r.bottom - box_r.top - sp.h) / 2),
                1.0,
            );
        } else {
            let gf = self.fonts.get(self.px(22.0), 400, Face::Icons);
            b.text(&d.kind.glyph().to_string(), gf, t.accent, rect(pad, top, 2 * r as i32, 2 * r as i32), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
        let x = pad + 2 * r as i32 + self.px(18.0);
        // Right side: the level and the state.
        let right = w - pad;
        let big = self.fonts.get(self.px(34.0), 600, Face::Display);
        let mut level = d.level();
        if level == format!("{}%", d.percent) && d.percent > 0 {
            level = format!("{}%", (d.percent as f32 * grow).round() as i32);
        }
        let lw = b.measure(&level, big).cx;
        let level_c = if !d.connected || d.awaiting_report {
            t.faint
        } else if low {
            t.red
        } else {
            t.text
        };
        b.text(&level, big, level_c, rect(right - lw, top - self.px(4.0), lw, self.px(44.0)), DT_RIGHT | DT_SINGLELINE);
        let (state, state_c) = state_label(&d, &t);
        let small = self.fonts.get(self.px(13.0), 400, Face::Text);
        let sw = b.measure(&state, small).cx;
        let chip_w = (sw + self.px(20.0)).min((right - x - self.px(100.0)).max(self.px(80.0)));
        let chip_y = top + self.px(42.0);
        b.rrect((right - chip_w) as f32, chip_y as f32, chip_w as f32, self.px(22.0) as f32, self.px(11.0) as f32, gui::mix(t.card, state_c, 0.18), 1.0);
        b.text(&state, small, state_c, rect(right - chip_w, chip_y, chip_w, self.px(22.0)), DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        // Level bar under the number; earbuds get one per bud, with its side and level.
        let bar_w = self.px(150.0).max(lw);
        let bar_y = chip_y + self.px(32.0);
        let bars: Vec<(String, i32, bool)> = match d.buds.filter(|_| d.connected) {
            Some(bb) => vec![(tr("L"), bb.left, bb.left_charging), (tr("R"), bb.right, bb.right_charging)],
            None => vec![(String::new(), if d.connected { d.percent } else { -1 }, d.charging || d.is_charging_estimated())],
        };
        let bf = self.fonts.get(self.px(11.0), 600, Face::Text);
        for (i, (label, percent, charging)) in bars.iter().enumerate() {
            let by = bar_y + i as i32 * self.px(14.0) - if label.is_empty() { 0 } else { self.px(4.0) };
            let bx = right - bar_w;
            let mut bw = bar_w;
            if !label.is_empty() {
                // The side on the left of the bar, its level on the right.
                let lv = if *percent >= 0 { format!("{percent}%") } else { "-".into() };
                let (lab_w, val_w) = (self.px(16.0), self.px(38.0));
                let row = |y: i32, x: i32, w: i32| rect(x, y - self.px(5.0), w, self.px(16.0));
                b.text(label, bf, t.dim, row(by, bx - lab_w, lab_w), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
                bw -= val_w;
                b.text(&lv, bf, if *percent >= 0 { t.dim } else { t.faint }, row(by, bx + bw, val_w), DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            }
            let c = if low && label.is_empty() { t.red } else { level_colour(*percent, *charging) };
            let level = (*percent).clamp(0, 100) as f32 * gui::ease_out(self.intro.value());
            if label.is_empty() {
                // Ten segments that light up one after another; the last one is lit by its share.
                let (gap, sh) = (self.px(4.0), self.px(10.0));
                let sw = (bw - 9 * gap) as f32 / 10.0;
                for n in 0..10 {
                    let x = bx as f32 + n as f32 * (sw + gap as f32);
                    let lit = ((level - n as f32 * 10.0) / 10.0).clamp(0.0, 1.0);
                    b.rrect(x, (by - self.px(2.0)) as f32, sw, sh as f32, self.px(3.0) as f32, t.track, 1.0);
                    if lit > 0.0 {
                        b.rrect(x, (by - self.px(2.0)) as f32, sw, sh as f32, self.px(3.0) as f32, c, lit);
                    }
                }
            } else {
                b.rrect(bx as f32, by as f32, bw as f32, self.px(6.0) as f32, self.px(3.0) as f32, t.track, 1.0);
                if *percent > 0 {
                    let fill = (bw as f32 * level / 100.0).max(self.px(6.0) as f32);
                    b.rrect(bx as f32, by as f32, fill, self.px(6.0) as f32, self.px(3.0) as f32, c, 1.0);
                }
            }
        }
        let measured = d.measured_at.filter(|_| d.awaiting_report);
        if let Some(at) = measured {
            let age = fmt_ago(at, history::now_secs());
            let label = trf("measured {age}", &[("age", &age)]);
            let room = bar_w.max(chip_w);
            b.text(&label, small, t.dim, rect(right - room, bar_y + self.px(11.0), room, self.px(18.0)), DT_RIGHT | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        // Name, then what and how it is connected.
        let name_room = right - bar_w.max(chip_w) - self.px(24.0) - x;
        let nf = self.fonts.get(self.px(26.0), 600, Face::Display);
        b.text(&d.name, nf, t.text, rect(x, top - self.px(2.0), name_room, self.px(36.0)), DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
        let mut sub = format!("{} · {}", d.kind.label(), if d.via.is_empty() { tr("Connected") } else { tr(&d.via) });
        if !self.reported.is_empty() && self.reported != d.name {
            sub = format!("{sub} · {}", trf("reports itself as \"{name}\"", &[("name", &self.reported)]));
        }
        let sf = self.fonts.get(self.px(14.0), 400, Face::Text);
        b.text(&sub, sf, t.dim, rect(x, top + self.px(36.0), name_room, self.px(20.0)), DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
        // "Rename" as a small text button.
        let rf = self.fonts.get(self.px(13.0), 400, Face::Text);
        let label = tr("Rename...");
        let rw = b.measure(&label, rf).cx + self.px(16.0);
        let rr = rect(x - self.px(8.0), top + self.px(60.0), rw, self.px(24.0));
        if self.hover == Some(ID_RENAME) {
            b.rrect(rr.left as f32, rr.top as f32, rw as f32, self.px(24.0) as f32, self.px(4.0) as f32, t.button_hover, 1.0);
        }
        b.text(&label, rf, t.accent, rr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        self.hits.add(rr, ID_RENAME);
        // "Reset measurements" beside it (asks first).
        let label = tr("Reset measurements...");
        let zw = b.measure(&label, rf).cx + self.px(16.0);
        let zr = rect(rr.right + self.px(4.0), rr.top, zw, self.px(24.0));
        if self.hover == Some(ID_RESET) {
            b.rrect(zr.left as f32, zr.top as f32, zw as f32, self.px(24.0) as f32, self.px(4.0) as f32, t.button_hover, 1.0);
        }
        b.text(&label, rf, t.red, zr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        self.hits.add(zr, ID_RESET);
        let mut next = zr.right + self.px(4.0);
        // A custom icon can be removed here as well as in the device menu (#476).
        if crate::settings::icon_file(SETTINGS_KEY, &d.key).is_some() {
            let label = tr("Use the built-in icon");
            let iw = b.measure(&label, rf).cx + self.px(16.0);
            let ir = rect(next, rr.top, iw, self.px(24.0));
            // Left out when the window is too narrow for it.
            if ir.right <= w - pad {
                if self.hover == Some(ID_RESET_ICON) {
                    b.rrect(ir.left as f32, ir.top as f32, iw as f32, self.px(24.0) as f32, self.px(4.0) as f32, t.button_hover, 1.0);
                }
                b.text(&label, rf, t.accent, ir, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                self.hits.add(ir, ID_RESET_ICON);
                next = ir.right + self.px(4.0);
            }
        }
        // A disconnected device can be deleted altogether (asks first).
        if !d.connected {
            let label = tr("Delete device...");
            let dw = b.measure(&label, rf).cx + self.px(16.0);
            let dr = rect(next, rr.top, dw, self.px(24.0));
            if self.hover == Some(ID_DELETE) {
                b.rrect(dr.left as f32, dr.top as f32, dw as f32, self.px(24.0) as f32, self.px(4.0) as f32, t.button_hover, 1.0);
            }
            b.text(&label, rf, t.red, dr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            self.hits.add(dr, ID_DELETE);
        }
        top + self.px(if measured.is_some() { 124.0 } else { 108.0 })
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
            if leaving >= 1.0 {
                self.tour = None;
                self.tour_exit = None;
                return;
            }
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
        let (glyph, title, body) = TOUR[step];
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

    /// The navigation on the left: a pill that glides to the selected page, and the brand on top.
    fn sidebar(&mut self, b: &mut Buffer, side: i32, h: i32) {
        let t = self.theme;
        b.fill(0, 0, side, h, gui::mix(t.bg, t.card, 0.55));
        b.fill(side - self.px(1.0).max(1), 0, self.px(1.0).max(1), h, t.stroke);
        let brand = self.fonts.get(self.px(15.0), 600, Face::Display);
        b.text("BatteryHub", brand, t.text, rect(self.px(22.0), self.px(22.0), side - self.px(30.0), self.px(28.0)), DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        let small = self.fonts.get(self.px(12.0), 400, Face::Text);
        let link = rect(self.px(22.0), h - self.px(40.0), side - self.px(34.0), self.px(24.0));
        b.text(&tr("Quick tour"), small, if self.hover == Some(ID_TOUR_OPEN) { t.accent } else { t.dim }, link, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        self.hits.add(link, ID_TOUR_OPEN);
        let (f, fsel) = (self.fonts.get(self.px(14.0), 400, Face::Text), self.fonts.get(self.px(14.0), 600, Face::Text));
        let gf = self.fonts.get(self.px(16.0), 400, Face::Icons);
        let glyphs = [crate::ui::glyph::DASHBOARD_MDL2, crate::ui::glyph::HISTORY, crate::ui::glyph::STATISTICS, crate::ui::glyph::SETTINGS];
        let (margin, item_h, step) = (self.px(12.0), self.px(42.0), self.px(46.0));
        let first = self.px(72.0);
        // The pill glides to the selected page (the tab underline's tweens hold its y and are
        // started on the first paint).
        let target = (first + self.tab as i32 * step) as f32;
        if (self.underline.to - target).abs() > 0.5 {
            if self.underline.to == 0.0 {
                self.underline = Tween::new(target);
            } else {
                self.underline.go(target, 220.0);
            }
        }
        let (pill_x, pill_w) = (margin as f32, (side - 2 * margin) as f32);
        b.rrect(pill_x, self.underline.value(), pill_w, item_h as f32, self.px(9.0) as f32, gui::mix(t.bg, t.accent, 0.2), 1.0);
        b.rrect(pill_x + self.px(1.0) as f32, self.underline.value() + item_h as f32 * 0.25, self.px(3.0) as f32, item_h as f32 * 0.5, self.px(1.5) as f32, t.accent, 1.0);
        for (i, name) in TABS.iter().enumerate() {
            let sel = i == self.tab;
            let r = rect(margin, first + i as i32 * step, side - 2 * margin, item_h);
            if self.hover == Some(ID_TAB + i as u32) && !sel {
                b.rrect(r.left as f32, r.top as f32, (r.right - r.left) as f32, item_h as f32, self.px(9.0) as f32, t.button_hover, 1.0);
            }
            b.text(&glyphs[i].to_string(), gf, if sel { t.accent } else { t.dim }, rect(r.left + self.px(14.0), r.top, self.px(24.0), item_h), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            b.text(&tr(name), if sel { fsel } else { f }, if sel { t.text } else { t.dim }, rect(r.left + self.px(48.0), r.top, r.right - r.left - self.px(54.0), item_h), DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            self.hits.add(r, ID_TAB + i as u32);
        }
    }

    /// A statistic card: icon, title, value (or "not enough data") and an explanation.
    #[allow(clippy::too_many_arguments)]
    fn stat_card(&mut self, b: &mut Buffer, r: RECT, icon: char, title: &str, value: Option<String>, note: &str, index: usize) {
        // The cards rise and fade in one after another, and the border warms up under the pointer.
        let k = gui::ease_out((self.reveal.value() * 1.8 - index as f32 * 0.18).clamp(0.0, 1.0));
        let r = RECT { top: r.top + ((1.0 - k) * self.px(14.0) as f32) as i32, bottom: r.bottom + ((1.0 - k) * self.px(14.0) as f32) as i32, ..r };
        let id = ID_CARD + index as u32;
        self.hits.add(r, id);
        let want = if self.hover == Some(id) { 1.0 } else { 0.0 };
        let lift = self.toggles.entry(id as usize).or_insert_with(|| Tween::new(0.0));
        if lift.to != want {
            lift.go(want, 180.0);
            self.start_anim();
        }
        let lift = self.toggles[&(id as usize)].value();
        let base = self.theme;
        let fade = |c| gui::mix(base.bg, c, k);
        let t = Theme {
            card: fade(gui::mix(base.card, base.button_hover, lift * 0.5)),
            stroke: fade(gui::mix(base.stroke, base.accent, lift * 0.7)),
            accent: fade(base.accent),
            text: fade(base.text),
            dim: fade(base.dim),
            faint: fade(base.faint),
            ..base
        };
        b.card(r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, self.px(8.0) as f32, t.card, t.stroke);
        let p = self.px(16.0);
        // The icon on a small tinted tile, the title beside it.
        let tile = self.px(26.0);
        let tile_y = r.top + p - self.px(3.0);
        b.rrect((r.left + p) as f32, tile_y as f32, tile as f32, tile as f32, self.px(6.0) as f32, gui::mix(t.card, t.accent, 0.16), 1.0);
        let gf = self.fonts.get(self.px(14.0), 400, Face::Icons);
        b.text(&icon.to_string(), gf, t.accent, rect(r.left + p, tile_y, tile, tile), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        let tf = self.fonts.get(self.px(13.0), 400, Face::Text);
        let tx = r.left + p + tile + self.px(10.0);
        b.text(title, tf, t.dim, rect(tx, tile_y, r.right - p - tx, tile), DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        // No value yet: a dash; the note below says what it needs.
        let f = self.fonts.get(self.px(24.0), 600, Face::Display);
        let (text, c) = match &value {
            Some(v) => (v.clone(), t.text),
            None => ("\u{2014}".to_string(), t.faint),
        };
        b.text(
            &text,
            f,
            c,
            rect(r.left + p, r.top + p + self.px(28.0), r.right - r.left - 2 * p, self.px(32.0)),
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
        let nf = self.fonts.get(self.px(12.0), 400, Face::Text);
        b.text(
            note,
            nf,
            t.faint,
            rect(r.left + p, r.top + p + self.px(62.0), r.right - r.left - 2 * p, r.bottom - r.top - p - self.px(62.0) - self.px(8.0)),
            DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS,
        );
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
            Some((h, e)) if !e.early => (Some(fmt_hours(h)), trf("On battery, at {rate} (average).", &[("rate", &fmt_rate(e.rate))])),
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

    fn overview(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32, h: i32) {
        let now = history::now_secs();
        let gap = self.px(12.0);
        let card_h = self.px(118.0);
        let cw = (w - 2 * pad - 3 * gap) / 4;
        let (tl, tl_note) = self.time_left();
        let (n, secs) = self.counted_discharges();
        let st = self.stats.clone();
        let cards: [(char, String, Option<String>, String); 4] = [
            ('\u{E916}', tr("Time left"), tl, tl_note),
            (
                '\u{E83F}',
                tr("Battery life"),
                st.battery_life_h.map(fmt_hours),
                if n > 0 {
                    trf(
                        "Full to empty. Measured on battery: {time}, sessions: {count}.",
                        &[("time", &fmt_hours(secs as f64 / 3600.0)), ("count", &n.to_string())],
                    )
                } else {
                    tr("Full to empty at the average rate.")
                },
            ),
            ('\u{E9D2}', tr("Discharge rate"), st.discharge_rate.map(fmt_rate), tr("Average drop while on battery.")),
            (
                '\u{E945}',
                tr("Last charged"),
                if self.status.charging && !self.status.awaiting_report { Some(tr("Now")) } else { st.last_charged.map(|t| fmt_ago(t, now)) },
                st.last_charged
                    .map(|t| trf("Charge ended {when}.", &[("when", &fmt_when(t, now))]))
                    .unwrap_or_else(|| tr("No charge recorded in the last 7 days.")),
            ),
        ];
        for (i, (icon, title, value, note)) in cards.into_iter().enumerate() {
            let r = rect(pad + i as i32 * (cw + gap), y, cw, card_h);
            self.stat_card(b, r, icon, &title, value, &note, i);
        }
        let y = y + card_h + gap;
        // Info card at the bottom, the chart fills the rest.
        let info = self.info_rows(now);
        let lf = self.fonts.get(self.px(12.0), 400, Face::Text);
        let label_width = info.iter().map(|(label, _)| b.measure(label, lf).cx).max().unwrap_or(0) + self.px(2.0);
        let grid = InfoGrid::new(w - 2 * pad - 2 * self.px(16.0), label_width, self.px(8.0), self.px(84.0));
        let extra_rows = info.len().div_ceil(grid.columns).saturating_sub(3) as i32;
        let info_h = self.px(118.0) + extra_rows * self.px(26.0);
        let chart_h = (h - y - info_h - gap - self.px(24.0)).max(self.px(160.0));
        if self.two_charts() {
            // Earbuds: one chart per bud.
            let half = (w - 2 * pad - gap) / 2;
            self.chart_card(b, rect(pad, y, half, chart_h), &tr("Left bud, last 24 hours"), 24 * 3600, false, 1);
            self.chart_card(b, rect(pad + half + gap, y, half, chart_h), &tr("Right bud, last 24 hours"), 24 * 3600, false, 2);
        } else {
            self.chart_card(b, rect(pad, y, w - 2 * pad, chart_h), &tr("Last 24 hours"), 24 * 3600, false, 0);
        }
        self.info_card(b, rect(pad, y + chart_h + gap, w - 2 * pad, info_h), &info, &grid);
    }

    /// Every setting of the device that is not in its menu: what it does, and the control. Grouped
    /// under headings, one rounded panel per group with a thin line between rows. Scrolls with the
    /// mouse wheel.
    fn settings_tab(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32, h: i32) {
        let t = self.theme;
        let rows = crate::settings::device_setting_rows(SETTINGS_KEY, &self.status);
        let (base_h, head_h, group_gap) = (self.px(72.0), self.px(34.0), self.px(10.0));
        let bottom = h - self.px(20.0);
        let panel_w = w - 2 * pad;
        let (inner, seg_pad) = (self.px(18.0), self.px(14.0));
        let tile = self.px(32.0);
        let text_x = pad + inner + tile + self.px(14.0);
        let csel = self.fonts.get(self.px(13.0), 600, Face::Text);
        let cf = self.fonts.get(self.px(13.0), 400, Face::Text);
        let tf = self.fonts.get(self.px(14.0), 600, Face::Text);
        let nf = self.fonts.get(self.px(12.0), 400, Face::Text);
        let hf = self.fonts.get(self.px(12.0), 600, Face::Text);
        let gf = self.fonts.get(self.px(15.0), 400, Face::Icons);
        // Layout in tab coordinates: (row height, natural width of its choices, stacked, first of its group).
        let mut layout = Vec::new();
        for (n, row) in rows.iter().enumerate() {
            let natural = match &row.control {
                crate::settings::Control::Choice(c) => c.iter().map(|(_, l, _)| b.measure(l, csel).cx + 2 * seg_pad).sum(),
                _ => 0,
            };
            let stacked = natural > panel_w * 11 / 20;
            let first = n == 0 || rows[n - 1].group != row.group;
            layout.push((base_h + if stacked { self.px(44.0) } else { 0 }, natural, stacked, first));
        }
        let total: i32 = layout.iter().map(|(h, _, _, first)| h + if *first { head_h + group_gap } else { 0 }).sum::<i32>() + group_gap;
        self.max_scroll = (total - (bottom - y)).max(0);
        self.scroll = self.scroll.min(self.max_scroll);
        // The rows may pass over the header while scrolled: keep what is above and below them.
        let (width, height) = b.size();
        let (above, below) = ((y * width) as usize, (bottom.max(0) * width) as usize);
        let saved: Vec<u32> = b.px().to_vec();
        self.items.clear();
        let mut at = y - self.scroll;
        let mut panel_top = at;
        for (n, row) in rows.iter().enumerate() {
            let (row_h, natural_w, stacked, first) = layout[n];
            if first {
                at += head_h;
                b.text(&row.group, hf, t.dim, rect(pad + self.px(4.0), at - head_h, panel_w, head_h - self.px(4.0)), DT_LEFT | DT_BOTTOM | DT_SINGLELINE);
                panel_top = at;
                // The panel behind this group's rows.
                let rows_h: i32 = rows.iter().enumerate().skip(n).take_while(|(_, o)| o.group == row.group).map(|(i, _)| layout[i].0).sum();
                b.card(pad as f32, at as f32, panel_w as f32, rows_h as f32, self.px(10.0) as f32, t.card, t.stroke);
            } else {
                b.fill(text_x, at, panel_w - (text_x - pad) - inner, self.px(1.0).max(1), gui::mix(t.card, t.text, 0.09));
            }
            let top = at;
            at += row_h;
            if top + row_h >= y && top <= bottom {
                let right = pad + panel_w - inner;
                let tile_y = if stacked { top + self.px(20.0) } else { top + (row_h - tile) / 2 };
                b.rrect((pad + inner) as f32, tile_y as f32, tile as f32, tile as f32, self.px(8.0) as f32, gui::mix(t.card, t.accent, 0.16), 1.0);
                b.text(&row.glyph.to_string(), gf, t.accent, rect(pad + inner, tile_y, tile, tile), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                let control_w = match &row.control {
                    crate::settings::Control::Toggle { .. } => self.px(44.0),
                    crate::settings::Control::Button { label, .. } => b.measure(label, cf).cx + 2 * seg_pad,
                    crate::settings::Control::Choice(_) => natural_w,
                }
                .min(if stacked { right - text_x } else { panel_w * 11 / 20 });
                let ch = self.px(30.0);
                let cx0 = if stacked { text_x } else { right - control_w };
                let cy = if stacked { top + row_h - ch - self.px(12.0) } else { top + (row_h - ch) / 2 };
                match &row.control {
                    crate::settings::Control::Toggle { item, on } => {
                        let id = self.item_id(*item);
                        let (tw, th) = (self.px(40.0), self.px(20.0));
                        let ty = top + (row_h - th) / 2;
                        // Slides between the two ends; the first paint shows the state as it is.
                        let slide = self.toggles.entry(*item).or_insert_with(|| Tween::new(*on as u8 as f32));
                        slide.go(*on as u8 as f32, 180.0);
                        let (k, moving) = (slide.value(), slide.running());
                        if moving {
                            self.start_anim();
                        }
                        let off = gui::mix(t.card, t.text, if self.hover == Some(id) { 0.3 } else { 0.2 });
                        b.rrect((right - tw) as f32, ty as f32, tw as f32, th as f32, th as f32 / 2.0, gui::mix(off, t.accent, k), 1.0);
                        // The knob stretches a little while it moves.
                        let r = th as f32 / 2.0 - self.px(4.0) as f32 + self.px(1.0) as f32 * (k * (1.0 - k) * 4.0);
                        let (x0, x1) = ((right - tw + self.px(10.0)) as f32, (right - self.px(10.0)) as f32);
                        b.circle(x0 + (x1 - x0) * k, ty as f32 + th as f32 / 2.0, r, gui::mix(t.dim, t.on_accent, k), 1.0);
                        self.add_hit(rect(right - tw, ty, tw, th), id, y, bottom);
                    }
                    crate::settings::Control::Button { item, label, enabled } => {
                        let id = self.item_id(*item);
                        let r = rect(cx0, cy, control_w, ch);
                        gui::button(b, &mut self.fonts, &t, self.s, r, label, false, if self.hover == Some(id) { 1.0 } else { 0.0 }, *enabled);
                        if *enabled {
                            self.add_hit(r, id, y, bottom);
                        }
                    }
                    crate::settings::Control::Choice(choices) => {
                        b.rrect(cx0 as f32, cy as f32, control_w as f32, ch as f32, self.px(8.0) as f32, gui::mix(t.card, t.bg, 0.6), 1.0);
                        let mut x = cx0;
                        for (item, label, selected) in choices {
                            let id = self.item_id(*item);
                            let sw = (b.measure(label, csel).cx + 2 * seg_pad) * control_w / natural_w.max(1);
                            let r = rect(x, cy, sw.max(1), ch);
                            let inset = self.px(2.0);
                            let seg = (x + inset) as f32;
                            if *selected {
                                b.rrect(seg, (cy + inset) as f32, (sw - 2 * inset) as f32, (ch - 2 * inset) as f32, self.px(6.0) as f32, gui::mix(t.card, t.accent, 0.3), 1.0);
                            } else if self.hover == Some(id) {
                                b.rrect(seg, (cy + inset) as f32, (sw - 2 * inset) as f32, (ch - 2 * inset) as f32, self.px(6.0) as f32, t.button_hover, 1.0);
                            }
                            b.text(label, if *selected { csel } else { cf }, if *selected { t.text } else { t.dim }, r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                            self.add_hit(r, id, y, bottom);
                            x += sw;
                        }
                    }
                }
                let tw = if stacked { right - text_x } else { cx0 - self.px(24.0) - text_x };
                let ty = if stacked { top + self.px(14.0) } else { top + self.px(14.0) };
                b.text(&row.title, tf, t.text, rect(text_x, ty, tw, self.px(22.0)), DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                b.text(&row.note, nf, t.faint, rect(text_x, ty + self.px(23.0), tw, if stacked { self.px(36.0) } else { row_h - self.px(40.0) }), DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS);
            }
            let last = n + 1 == rows.len() || rows[n + 1].group != row.group;
            if last {
                at += group_gap;
                let _ = panel_top;
            }
        }
        // Put back the header and the margin the rows were drawn over.
        let px = b.px();
        px[..above].copy_from_slice(&saved[..above]);
        px[below..(height * width) as usize].copy_from_slice(&saved[below..]);
    }

    /// The hit id of a Settings control for menu item `item`.
    fn item_id(&mut self, item: usize) -> u32 {
        self.items.push(item);
        ID_SETTING + self.items.len() as u32 - 1
    }

    /// A hit area clipped to the part of the tab that is shown.
    fn add_hit(&mut self, r: RECT, id: u32, top: i32, bottom: i32) {
        let r = RECT { top: r.top.max(top), bottom: r.bottom.min(bottom), ..r };
        if r.bottom > r.top {
            self.hits.add(r, id);
        }
    }

    fn info_rows(&self, now: u64) -> Vec<(String, String)> {
        let d = &self.status;
        let mut rows: Vec<(&str, String)> = vec![
            (n_("Type"), d.kind.label()),
            (n_("Connection"), if d.via.is_empty() { "-".into() } else { tr(&d.via) }),
            (n_("Hardware ID"), d.hw.map(|(v, p)| format!("{v:04X}:{p:04X}")).unwrap_or_else(|| "-".into())),
            (n_("Readings stored"), trf("{count} (7 days)", &[("count", &self.stats.readings.to_string())])),
            (n_("History since"), self.stats.first_reading.map(|t| fmt_when(t, now)).unwrap_or_else(|| "-".into())),
            (n_("Device key"), d.key.clone()),
        ];
        if !d.detail.is_empty() {
            rows.insert(2, (n_("Details"), shown_detail(&d.detail)));
        }
        if let Some(dock) = d.dock_text() {
            rows.insert(2, (n_("Dock battery"), dock));
        }
        if d.millivolts > 0 {
            rows.insert(2, (n_("Battery voltage"), format!("{} mV", d.millivolts)));
        }
        rows.into_iter().map(|(label, value)| (tr(label), value)).collect()
    }

    fn info_card(&mut self, b: &mut Buffer, r: RECT, rows: &[(String, String)], grid: &InfoGrid) {
        self.info_card_body(b, r, rows, grid);
        self.veil(b, r, 4);
    }

    fn info_card_body(&mut self, b: &mut Buffer, r: RECT, rows: &[(String, String)], grid: &InfoGrid) {
        let t = self.theme;
        b.card(r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, self.px(8.0) as f32, t.card, t.stroke);
        let p = self.px(16.0);
        let hf = self.fonts.get(self.px(14.0), 600, Face::Text);
        b.text(&tr("Device information"), hf, t.text, rect(r.left + p, r.top + p - self.px(2.0), self.px(300.0), self.px(20.0)), DT_LEFT | DT_SINGLELINE);
        let lf = self.fonts.get(self.px(12.0), 400, Face::Text);
        let vf = self.fonts.get(self.px(13.0), 400, Face::Text);
        let flags = DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
        for (i, (label, value)) in rows.iter().enumerate() {
            let cx = r.left + p + (i % grid.columns) as i32 * grid.cell_width;
            let cy = r.top + p + (1 + i / grid.columns) as i32 * self.px(26.0);
            let (label_rect, value_rect) = grid.text_rects(cx, cy, self.px(20.0));
            b.text(label, lf, t.faint, label_rect, flags);
            b.text(value, vf, t.text, value_rect, flags);
        }
    }

    fn history_tab(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32, h: i32) {
        let t = self.theme;
        let gap = self.px(12.0);
        // Range selector.
        let f = self.fonts.get(self.px(13.0), 400, Face::Text);
        let mut x = pad;
        let rh = self.px(28.0);
        let widths: Vec<i32> = RANGES.iter().map(|(n, _)| b.measure(&tr(n), f).cx + self.px(24.0)).collect();
        let total: i32 = widths.iter().sum();
        b.card(x as f32, y as f32, total as f32, rh as f32, self.px(6.0) as f32, t.card, t.stroke);
        for (i, (name, _)) in RANGES.iter().enumerate() {
            let r = rect(x, y, widths[i], rh);
            if i == self.range {
                b.rrect(
                    (x + self.px(3.0)) as f32,
                    (y + self.px(3.0)) as f32,
                    (widths[i] - self.px(6.0)) as f32,
                    (rh - self.px(6.0)) as f32,
                    self.px(4.0) as f32,
                    gui::mix(t.card, t.accent, 0.25),
                    1.0,
                );
            } else if self.hover == Some(ID_RANGE + i as u32) {
                b.rrect(
                    (x + self.px(3.0)) as f32,
                    (y + self.px(3.0)) as f32,
                    (widths[i] - self.px(6.0)) as f32,
                    (rh - self.px(6.0)) as f32,
                    self.px(4.0) as f32,
                    t.card_hover,
                    1.0,
                );
            }
            b.text(&tr(name), f, if i == self.range { t.text } else { t.dim }, r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            self.hits.add(r, ID_RANGE + i as u32);
            x += widths[i];
        }
        let y = y + rh + gap;
        let lists_h = self.px(210.0);
        let chart_h = (h - y - lists_h - gap - self.px(24.0)).max(self.px(200.0));
        let (label, span) = RANGES[self.range];
        if self.two_charts() {
            let half = (chart_h - gap) / 2;
            self.chart_card(b, rect(pad, y, w - 2 * pad, half), &trf("Left bud, last {range}", &[("range", &tr(label))]), span, true, 1);
            self.chart_card(
                b,
                rect(pad, y + half + gap, w - 2 * pad, chart_h - half - gap),
                &trf("Right bud, last {range}", &[("range", &tr(label))]),
                span,
                true,
                2,
            );
        } else {
            self.chart_card(b, rect(pad, y, w - 2 * pad, chart_h), &trf("Battery level, last {range}", &[("range", &tr(label))]), span, true, 0);
        }
        let y = y + chart_h + gap;
        let half = (w - 2 * pad - gap) / 2;
        self.sessions_card(b, rect(pad, y, half, lists_h), true);
        self.sessions_card(b, rect(pad + half + gap, y, half, lists_h), false);
    }

    fn sessions_card(&mut self, b: &mut Buffer, r: RECT, charging: bool) {
        self.sessions_card_body(b, r, charging);
        self.veil(b, r, 3);
    }

    /// Fades a block in while the page opens: a layer of the background colour that thins out.
    /// Blocks further down start later.
    fn veil(&self, b: &mut Buffer, r: RECT, index: usize) {
        let k = gui::ease_out((self.reveal.value() * 1.8 - index as f32 * 0.18).clamp(0.0, 1.0));
        if k < 1.0 {
            b.rrect(r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, 0.0, self.theme.bg, 1.0 - k);
        }
    }

    fn sessions_card_body(&mut self, b: &mut Buffer, r: RECT, charging: bool) {
        let t = self.theme;
        let now = history::now_secs();
        b.card(r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, self.px(8.0) as f32, t.card, t.stroke);
        let p = self.px(16.0);
        let hf = self.fonts.get(self.px(14.0), 600, Face::Text);
        let gf = self.fonts.get(self.px(14.0), 400, Face::Icons);
        let (icon, title, c) = if charging { ('\u{E945}', tr("Charging history"), t.blue) } else { ('\u{E83F}', tr("Discharge history"), t.green) };
        b.text(&icon.to_string(), gf, c, rect(r.left + p, r.top + p, self.px(20.0), self.px(20.0)), DT_LEFT | DT_SINGLELINE);
        b.text(&title, hf, t.text, rect(r.left + p + self.px(24.0), r.top + p - self.px(1.0), self.px(300.0), self.px(20.0)), DT_LEFT | DT_SINGLELINE);
        let list: Vec<stats::Session> = if charging {
            self.stats.charges.iter().rev().filter(|s| s.to > s.from || s.completed).copied().collect()
        } else {
            self.stats.discharges.iter().rev().filter(|s| s.from > s.to).copied().collect()
        };
        let lf = self.fonts.get(self.px(13.0), 400, Face::Text);
        let row_h = self.px(26.0);
        let mut yy = r.top + p + self.px(30.0);
        if list.is_empty() {
            let msg = if charging { tr("No charging recorded in the last 7 days.") } else { tr("No time on battery recorded yet.") };
            b.text(&msg, lf, t.faint, rect(r.left + p, yy, r.right - r.left - 2 * p, row_h), DT_LEFT | DT_SINGLELINE | DT_VCENTER);
            return;
        }
        let inner = r.right - r.left - 2 * p;
        for s in list.iter() {
            if yy + row_h > r.bottom - p / 2 {
                break;
            }
            let when = if charging { fmt_when(s.start, now) } else { format!("{} - {}", fmt_when(s.start, now), fmt_when(s.end, now)) };
            let levels = format!("{}% → {}%", s.from, s.to);
            let tail = if charging {
                format!("{}{}", fmt_hours(s.secs() as f64 / 3600.0), if s.completed { format!(" · {}", tr("full")) } else { String::new() })
            } else {
                format!("{} · {}", fmt_hours(s.secs() as f64 / 3600.0), fmt_rate(-s.rate()))
            };
            let c1 = inner * 46 / 100;
            let c2 = inner * 22 / 100;
            b.text(&when, lf, t.dim, rect(r.left + p, yy, c1, row_h), DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
            b.text(&levels, lf, t.text, rect(r.left + p + c1, yy, c2, row_h), DT_LEFT | DT_SINGLELINE | DT_VCENTER);
            b.text(&tail, lf, t.faint, rect(r.left + p + c1 + c2, yy, inner - c1 - c2, row_h), DT_RIGHT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
            yy += row_h;
            if yy + row_h <= r.bottom - p / 2 {
                b.fill(r.left + p, yy - 1, inner, 1, t.stroke);
            }
        }
    }

    fn stats_tab(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32, h: i32) {
        let now = history::now_secs();
        let gap = self.px(12.0);
        let cw = (w - 2 * pad - 2 * gap) / 3;
        let card_h = self.px(132.0);
        let st = self.stats.clone();
        let (n, secs) = self.counted_discharges();
        let nc = self.counted_charges();
        let (tl, tl_note) = self.time_left();
        let cards: [(char, String, Option<String>, String); 6] = [
            (
                '\u{E83F}',
                tr("Average battery life"),
                st.battery_life_h.map(fmt_hours),
                match st.battery_life_h {
                    Some(_) => trf(
                        "Full to empty at the average rate. Measured on battery: {time}, sessions: {count}.",
                        &[("time", &fmt_hours(secs as f64 / 3600.0)), ("count", &n.to_string())],
                    ),
                    None => tr("Needs at least an hour of measured use on battery, with a drop of 5% or more."),
                },
            ),
            ('\u{E916}', tr("Estimated time left"), tl, tl_note),
            (
                '\u{E9D2}',
                tr("Average discharge rate"),
                st.discharge_rate.map(fmt_rate),
                tr("Percent lost per hour of use on battery. Gaps in monitoring are left out."),
            ),
            (
                '\u{E945}',
                tr("Average charge rate"),
                st.charge_rate.map(fmt_rate),
                match nc {
                    0 => tr("Needs a measured charge of 5% or more."),
                    n => trf("Percent gained per hour. Charging sessions: {count}.", &[("count", &n.to_string())]),
                },
            ),
            ('\u{E81C}', tr("Full charge (0 → 100%)"), st.full_charge_h.map(fmt_hours), tr("Estimated from the average charge rate.")),
            (
                '\u{E823}',
                tr("Average charging session"),
                st.avg_charge_session_h.map(fmt_hours),
                st.last_charged
                    .map(|t| trf("Last charge ended {when}.", &[("when", &fmt_when(t, now))]))
                    .unwrap_or_else(|| tr("No charge recorded in the last 7 days.")),
            ),
        ];
        for (i, (icon, title, value, note)) in cards.into_iter().enumerate() {
            let r = rect(pad + (i as i32 % 3) * (cw + gap), y + (i as i32 / 3) * (card_h + gap), cw, card_h);
            self.stat_card(b, r, icon, &title, value, &note, i);
        }
        // Monitoring summary.
        let t = self.theme;
        let y = y + 2 * (card_h + gap);
        let r = rect(pad, y, w - 2 * pad, (h - y - self.px(24.0)).clamp(self.px(90.0), self.px(150.0)));
        b.card(r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, self.px(8.0) as f32, t.card, t.stroke);
        let p = self.px(16.0);
        let hf = self.fonts.get(self.px(14.0), 600, Face::Text);
        b.text(
            &tr("How these figures are made"),
            hf,
            t.text,
            rect(r.left + p, r.top + p - self.px(2.0), r.right - r.left - 2 * p, self.px(20.0)),
            DT_LEFT | DT_SINGLELINE,
        );
        let nf = self.fonts.get(self.px(13.0), 400, Face::Text);
        let (readings, time) = (st.readings.to_string(), fmt_hours(st.monitored_secs as f64 / 3600.0));
        let first = match st.first_reading {
            Some(t) => trf("{count} readings over {time} of monitoring since {when}.", &[("count", &readings), ("time", &time), ("when", &fmt_when(t, now))]),
            None => trf("{count} readings over {time} of monitoring.", &[("count", &readings), ("time", &time)]),
        };
        let text = format!(
            "{first} {}",
            tr(
                "Only measured stretches count: time when BatteryHub was not running, the PC was off or the device was disconnected is left out, and nothing is filled in between readings. Sessions shorter than 30 minutes on battery or 5 minutes on power, or charges under 5%, are not used for averages."
            )
        );
        b.text(
            &text,
            nf,
            t.dim,
            rect(r.left + p, r.top + p + self.px(26.0), r.right - r.left - 2 * p, r.bottom - r.top - p - self.px(30.0)),
            DT_LEFT | DT_WORDBREAK,
        );
    }

    /// Card with a smooth chart of the level over `span` seconds up to now: green on battery, blue
    /// while charging (with a band behind it), nothing where there was no reading.
    #[allow(clippy::too_many_arguments)]
    fn chart_card(&mut self, b: &mut Buffer, r: RECT, title: &str, span: u64, markers: bool, which: u8) {
        self.chart_card_body(b, r, title, span, markers, which);
        self.veil(b, r, 3);
    }

    fn chart_card_body(&mut self, b: &mut Buffer, r: RECT, title: &str, span: u64, markers: bool, which: u8) {
        let t = self.theme;
        b.card(r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, self.px(8.0) as f32, t.card, t.stroke);
        let p = self.px(16.0);
        let hf = self.fonts.get(self.px(14.0), 600, Face::Text);
        b.text(title, hf, t.text, rect(r.left + p, r.top + p - self.px(2.0), r.right - r.left - 2 * p, self.px(20.0)), DT_LEFT | DT_SINGLELINE);
        // Legend on the right of the title.
        let lf = self.fonts.get(self.px(12.0), 400, Face::Text);
        let mut lx = r.right - p;
        let title_w = b.measure(title, hf).cx;
        for (label, c) in [(tr("Charging"), t.blue), (tr("On battery"), t.green)] {
            if lx - b.measure(&label, lf).cx - self.px(30.0) < r.left + p + title_w {
                break;
            }
            let lw = b.measure(&label, lf).cx;
            lx -= lw;
            b.text(&label, lf, t.dim, rect(lx, r.top + p - self.px(1.0), lw + 2, self.px(18.0)), DT_LEFT | DT_SINGLELINE);
            lx -= self.px(14.0);
            b.rrect(lx as f32, (r.top + p + self.px(4.0)) as f32, self.px(10.0) as f32, self.px(10.0) as f32, self.px(3.0) as f32, c, 1.0);
            lx -= self.px(16.0);
        }
        let axis_w = self.px(40.0);
        let plot = RECT { left: r.left + p + axis_w, top: r.top + p + self.px(34.0), right: r.right - p, bottom: r.bottom - p - self.px(22.0) };
        if plot.right - plot.left < 50 || plot.bottom - plot.top < 40 {
            return;
        }
        let now = history::now_secs();
        let from = now - span;
        self.charts.push((plot, from, now, which));
        self.hits.add(plot, ID_CHART + self.charts.len() as u32 - 1);
        let (x0, x1, y0, y1) = (plot.left as f32, plot.right as f32, plot.top as f32, plot.bottom as f32);
        let to_x = |tt: u64| x0 + (x1 - x0) * (tt.saturating_sub(from) as f32 / span as f32).clamp(0.0, 1.0);
        let to_y = |l: f64| y1 - (y1 - y0) * l as f32 / 100.0;
        // Grid: 0, 50, 100 % with labels.
        let af = self.fonts.get(self.px(11.0), 400, Face::Text);
        for l in [0u8, 25, 50, 75, 100] {
            let y = to_y(f64::from(l)).round() as i32;
            let c = if l % 50 == 0 { t.stroke } else { gui::mix(t.card, t.stroke, 0.5) };
            b.fill(plot.left, y, plot.right - plot.left, 1, c);
            if l % 50 == 0 {
                b.text(
                    &format!("{l}%"),
                    af,
                    t.faint,
                    rect(r.left + p, y - self.px(8.0), axis_w - self.px(8.0), self.px(16.0)),
                    DT_RIGHT | DT_SINGLELINE | DT_VCENTER,
                );
            }
        }
        // Time axis: every 6 h for a day, else local midnights.
        let mut ticks: Vec<(u64, String)> = Vec::new();
        if span <= 24 * 3600 {
            let mut tt = local_midnight(from);
            while tt <= now {
                if tt >= from {
                    let l = local(tt);
                    ticks.push((tt, format!("{:02}:00", l.hour)));
                }
                tt += 6 * 3600;
            }
        } else {
            let mut tt = local_midnight(from) + 86_400;
            while tt <= now {
                // Days are not always 24 h long (daylight saving): find the real midnight.
                let m = local_midnight(tt + 3 * 3600);
                ticks.push((m, tr(DAYS[local(m).weekday as usize % 7])));
                tt = m + 86_400;
            }
        }
        for (tt, label) in &ticks {
            let x = to_x(*tt).round() as i32;
            let mut yy = plot.top;
            while yy < plot.bottom {
                b.fill(x, yy, 1, self.px(2.0).max(1), t.stroke);
                yy += self.px(5.0).max(3);
            }
            let lw = b.measure(label, af).cx;
            b.text(label, af, t.faint, rect(x - lw / 2, plot.bottom + self.px(5.0), lw + 2, self.px(16.0)), DT_LEFT | DT_SINGLELINE);
        }
        // Data, drawn in from the left while `reveal` runs.
        let limit = x0 + (x1 - x0) * gui::ease_out(self.reveal.value());
        let segs = history::segments(self.series_of(which), from, now);
        let lw = (2.0 * self.s).max(1.5);
        if segs.is_empty() {
            let mf = self.fonts.get(self.px(13.0), 400, Face::Text);
            b.text(&tr("No readings in this period yet."), mf, t.faint, plot, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
        for seg in &segs {
            // A smooth curve like the sensor charts'; the newest reading is drawn up to its time.
            let line = history::curve(seg);
            for (i, &(a, ya)) in line.iter().enumerate() {
                let xa = to_x(a.t);
                if xa > limit {
                    break;
                }
                let c = if a.charging() { t.blue } else { t.green };
                if let Some(&(n, yn)) = line.get(i + 1) {
                    let (full, ya, yn) = (to_x(n.t), to_y(ya), to_y(yn));
                    let xb = full.min(limit);
                    let height = |x: f32| ya + (yn - ya) * ((x - xa) / (full - xa).max(0.001)).clamp(0.0, 1.0);
                    if a.charging() && xb > xa {
                        b.rrect(xa, y0, xb - xa, y1 - y0, 0.0, c, 0.10);
                    }
                    let nc = if n.charging() { t.blue } else { t.green };
                    for col in xa.round() as i32..xb.round() as i32 {
                        b.column_fade(col, height(col as f32 + 0.5), y1, nc, 0.22);
                    }
                    b.line(xa, ya, xb.max(xa), height(xb), lw, nc, 1.0);
                }
                // Charge start / end markers.
                if markers && i > 0 && a.charging() != line[i - 1].0.charging() {
                    b.circle(xa, to_y(ya), 4.0 * self.s, t.card, 1.0);
                    b.circle(xa, to_y(ya), 3.0 * self.s, t.blue, 1.0);
                }
            }
            if let Some(&(last, y)) = line.last()
                && to_x(last.t) <= limit
            {
                let c = if last.charging() { t.blue } else { t.green };
                b.circle(to_x(last.t), to_y(y), 3.5 * self.s, c, 1.0);
            }
        }
    }

    // ---- hover crosshair -------------------------------------------------------------------

    /// Level shown at time `tt`, from the readings (None in a gap or after the last reading).
    fn level_at(&self, which: u8, tt: u64) -> Option<Point> {
        let segs = history::segments(self.series_of(which), tt.saturating_sub(8 * 86_400), history::now_secs());
        for seg in segs {
            let (Some(first), Some(last)) = (seg.first(), seg.last()) else { continue };
            if tt < first.t || tt > last.t + 90 {
                continue;
            }
            return seg.iter().rev().find(|p| p.t <= tt).copied();
        }
        None
    }

    /// Draws the chart area with the crosshair into the overlay and shows it.
    fn paint_overlay(&mut self, hdc: HDC) {
        let Some(i) = self.hover.and_then(|h| h.checked_sub(ID_CHART)) else { return };
        let (Some(&(plot, from, to, which)), Some(m)) = (self.charts.get(i as usize), self.mouse) else { return };
        let t = self.theme;
        let pad = self.px(150.0);
        // The area covers the plot plus room for the label box.
        let area = RECT { left: (plot.left - pad).max(0), top: plot.top - self.px(4.0), right: plot.right + self.px(4.0), bottom: plot.bottom + self.px(4.0) };
        let (aw, ah) = (area.right - area.left, area.bottom - area.top);
        if self.overlay.as_ref().is_none_or(|o| o.size() != (aw, ah)) {
            self.overlay = Buffer::new(aw, ah);
        }
        let x = m.x.clamp(plot.left, plot.right);
        let tt = from + ((x - plot.left) as f64 / (plot.right - plot.left) as f64 * (to - from) as f64) as u64;
        let (ox, oy) = (x - area.left, plot.top - area.top);
        let ph = plot.bottom - plot.top;
        let (text, dot) = match self.level_at(which, tt) {
            Some(p) => {
                let on_curve = history::segments(self.series_of(which), from, to)
                    .iter()
                    .find_map(|seg| history::curve_at(&history::curve(seg), tt))
                    .unwrap_or(f64::from(p.level));
                let y = plot.bottom - (ph as f32 * on_curve as f32 / 100.0) as i32;
                (
                    format!("{}  ·  {}%  ·  {}", fmt_when(tt, history::now_secs()), p.level, if p.charging() { tr("charging") } else { tr("on battery") }),
                    Some((y, p.charging())),
                )
            }
            None => (format!("{}  ·  {}", fmt_when(tt, history::now_secs()), tr("no reading")), None),
        };
        let f = self.fonts.get((12.0 * self.s).round() as i32, 400, Face::Text);
        let (Some(o), Some(base)) = (self.overlay.as_mut(), self.base.as_ref()) else { return };
        unsafe {
            let _ = BitBlt(o.dc, 0, 0, aw, ah, Some(base.dc), area.left, area.top, SRCCOPY);
        }
        o.fill(ox, oy, 1, ph, t.dim);
        if let Some((y, chg)) = dot {
            o.circle(ox as f32 + 0.5, (y - area.top) as f32, 5.0 * self.s, t.card, 1.0);
            o.circle(ox as f32 + 0.5, (y - area.top) as f32, 3.5 * self.s, if chg { t.blue } else { t.green }, 1.0);
        }
        let sz = o.measure(&text, f);
        let (bw, bh) = (sz.cx + (20.0 * self.s) as i32, sz.cy + (10.0 * self.s) as i32);
        let mut bx = ox + (10.0 * self.s) as i32;
        if bx + bw > aw {
            bx = ox - bw - (10.0 * self.s) as i32;
        }
        let by = oy + (6.0 * self.s) as i32;
        o.card(bx as f32, by as f32, bw as f32, bh as f32, 4.0 * self.s, t.card_hover, t.stroke);
        o.text(&text, f, t.text, rect(bx, by, bw, bh), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        unsafe {
            let _ = BitBlt(hdc, area.left, area.top, aw, ah, Some(o.dc), 0, 0, SRCCOPY);
        }
    }
}

fn state_label(d: &DeviceStatus, t: &Theme) -> (String, COLORREF) {
    let (s, c) = state_label_en(d, t);
    (tr(s), c)
}

fn state_label_en(d: &DeviceStatus, t: &Theme) -> (&'static str, COLORREF) {
    if !d.connected {
        (n_("Disconnected"), t.faint)
    } else if d.asleep {
        (n_("Asleep"), t.faint)
    } else if d.awaiting_report {
        (AWAITING_REPORT_LABEL, t.faint)
    } else if d.shows_full() {
        (n_("Fully charged"), t.green)
    } else if d.charging || d.is_charging_estimated() {
        (n_("Charging"), t.blue)
    } else {
        (n_("On battery"), t.dim)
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
                    if d.dirty || d.animating() || d.base.is_none() {
                        d.render();
                    }
                    if let Some(b) = &d.base {
                        b.blit(hdc);
                    }
                    if d.mouse.is_some() && is_chart(hover_id(d)) {
                        d.paint_overlay(hdc);
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_TIMER if wp.0 == TIMER_ANIM => {
                let still = with(|d| {
                    d.dirty = true;
                    d.animating()
                })
                .unwrap_or(false);
                let _ = InvalidateRect(Some(hwnd), None, false);
                if !still {
                    let _ = KillTimer(Some(hwnd), TIMER_ANIM);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                with(|d| {
                    if !d.tracking {
                        let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                        d.tracking = TrackMouseEvent(&mut tme).is_ok();
                    }
                    let was = d.hover;
                    let redraw = d.update_pointer(Some(POINT { x, y }));
                    let h = d.hover;
                    if redraw {
                        d.invalidate();
                    } else if is_chart(h) || is_chart(was) {
                        // Only the crosshair moved: base stays, the chart area is drawn again.
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    let cursor = if h.is_some_and(|i| !is_chart(Some(i))) { IDC_HAND } else { IDC_ARROW };
                    SetCursor(LoadCursorW(None, cursor).ok());
                });
                LRESULT(0)
            }
            0x02A3 /* WM_MOUSELEAVE */ => {
                with(|d| {
                    d.tracking = false;
                    if d.update_pointer(None) {
                        d.invalidate();
                    }
                });
                LRESULT(0)
            }
            WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => LRESULT(1),
            WM_LBUTTONUP => {
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                let hit = with(|d| d.hits.at(x, y)).flatten();
                match hit {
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
                        with(|d| {
                            let back = d.tour.unwrap_or(0).saturating_sub(1);
                            d.tour_go(back);
                        });
                    }
                    Some(ID_TOUR_CLOSE) => {
                        with(|d| d.tour_finish(false));
                    }
                    Some(id) if (ID_TAB..ID_TAB + TABS.len() as u32).contains(&id) => {
                        with(|d| d.set_tab((id - ID_TAB) as usize));
                    }
                    Some(id) if (ID_RANGE..ID_RANGE + 3).contains(&id) => {
                        with(|d| {
                            if d.range != (id - ID_RANGE) as usize {
                                d.range = (id - ID_RANGE) as usize;
                                d.reveal = Tween::new(0.0);
                                d.reveal.go(1.0, 450.0);
                                d.start_anim();
                                d.invalidate();
                            }
                        });
                    }
                    Some(ID_RENAME) => {
                        if let Some((s, reported)) = with(|d| (d.status.clone(), d.reported.clone())) {
                            crate::rename::open(&s, &reported);
                        }
                    }
                    Some(ID_RESET) => {
                        // Asked outside `with`: the message box runs its own message loop.
                        if let Some(s) = with(|d| d.status.clone()) {
                            let answer = MessageBoxW(
                                Some(hwnd),
                                &HSTRING::from(reset_question(&s.name)),
                                &HSTRING::from(tr("Reset measurements")),
                                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
                            );
                            if answer == IDYES {
                                if let Err(error) = reset_measurements(hwnd, &s.key) {
                                    show_history_error(hwnd, &error);
                                } else {
                                    with(|d| {
                                        d.load_history();
                                        d.invalidate();
                                    });
                                }
                            }
                        }
                    }
                    Some(ID_RESET_ICON) => {
                        if let Some(s) = with(|d| d.status.clone()) {
                            reset_icon(hwnd, &s.key);
                            with(|d| d.invalidate());
                        }
                    }
                    Some(ID_DELETE) => {
                        // Asked outside `with`: the message box runs its own message loop.
                        if let Some(s) = with(|d| d.status.clone()).filter(|s| !s.connected) {
                            let answer = MessageBoxW(
                                Some(hwnd),
                                &HSTRING::from(delete_question(&s.name)),
                                &HSTRING::from(tr("Delete device")),
                                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
                            );
                            if answer == IDYES {
                                if let Err(error) = delete_device(hwnd, &s.key) {
                                    show_history_error(hwnd, &error);
                                    return LRESULT(0);
                                }
                                // Another device, or close when it was the only one.
                                let next = with(|d| {
                                    d.devices.retain(|(o, _)| o.key != s.key);
                                    (!d.devices.is_empty()).then_some(0)
                                })
                                .flatten();
                                match next {
                                    Some(i) => {
                                        with(|d| d.switch_device(i));
                                    }
                                    None => {
                                        let _ = DestroyWindow(hwnd);
                                    }
                                }
                            }
                        }
                    }
                    Some(id) if id >= ID_SETTING => {
                        if let Some((key, item)) = with(|d| d.items.get((id - ID_SETTING) as usize).map(|i| (d.status.key.clone(), *i))).flatten() {
                            send_to_taskbar(hwnd, COPY_ACTION, format!("{key}\u{1F}{item}").as_bytes());
                            with(|d| d.invalidate());
                        }
                    }
                    Some(id) if id >= ID_DEVICE => {
                        with(|d| d.switch_device((id - ID_DEVICE) as usize));
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
                with(|d| {
                    if d.tab == 3 {
                        let step = d.px(60.0) * delta / 120;
                        let to = (d.scroll - step).clamp(0, d.max_scroll);
                        if to != d.scroll {
                            d.scroll = to;
                            d.invalidate();
                        }
                    }
                });
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if wp.0 == VK_ESCAPE.0 as usize {
                    let _ = DestroyWindow(hwnd);
                } else if wp.0 == VK_TAB.0 as usize {
                    with(|d| d.set_tab((d.tab + 1) % TABS.len()));
                }
                LRESULT(0)
            }
            WM_COPYDATA => {
                let cds = &*(lp.0 as *const COPYDATASTRUCT);
                if cds.dwData == COPY_STATUSES && !cds.lpData.is_null() {
                    let bytes = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    let text = String::from_utf8_lossy(bytes).to_string();
                    with(|d| {
                        d.under = None;
                        d.devices = text.lines().filter_map(decode_status).collect();
                        let fresh = d.devices.iter().find(|(s, _)| s.key == d.status.key).cloned();
                        match fresh {
                            Some((s, reported)) => {
                                d.status = s;
                                d.reported = reported;
                            }
                            None => d.status.connected = false,
                        }
                        set_title(hwnd, &d.status.name);
                        d.recompute();
                        d.invalidate();
                    });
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
            WM_DASH_TAB => {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
                with(|d| d.set_tab(wp.0.min(3)));
                LRESULT(0)
            }
            WM_TIMECHANGE => {
                // Clock or time zone changed: times are shown in the new zone.
                time_zone_changed();
                with(|d| d.invalidate());
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                with(|d| d.under = None);
                with(|d| {
                    let t = Theme::current();
                    if t.dark != d.theme.dark {
                        d.theme = t;
                        gui::style_frame(hwnd, &t);
                        d.invalidate();
                    }
                });
                LRESULT(0)
            }
            WM_DPICHANGED => {
                with(|d| d.under = None);
                let r = &*(lp.0 as *const RECT);
                with(|d| {
                    d.s = (wp.0 & 0xFFFF) as f32 / 96.0;
                    d.fonts.clear();
                    d.underline = Tween::new(0.0);
                    d.base = None;
                    d.dirty = true;
                });
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                LRESULT(0)
            }
            WM_SIZE => {
                with(|d| d.under = None);
                with(|d| {
                    d.underline = Tween::new(0.0);
                    d.dirty = true;
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_GETMINMAXINFO => {
                let mmi = &mut *(lp.0 as *mut MINMAXINFO);
                let s = GetDpiForWindow(hwnd).max(96) as i32;
                mmi.ptMinTrackSize = POINT { x: 820 * s / 96, y: 770 * s / 96 };
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn set_title(hwnd: HWND, name: &str) {
    unsafe {
        let _ = SetWindowTextW(hwnd, &HSTRING::from(format!("{name} - BatteryHub")));
    }
}

/// `--dashboard <tab> <device>`: runs the dashboard window until it is closed.
pub fn run_standalone(args: &[String]) {
    let tab: usize = args.first().and_then(|t| t.parse().ok()).unwrap_or(0).min(3);
    let Some((status, reported)) = args.get(1).and_then(|s| decode_status(s)) else { return };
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
        // Centred on the monitor under the mouse, 900 x 760 at 100 %.
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let _ = windows::Win32::UI::HiDpi::GetDpiForMonitor(mon, windows::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let s = dpi_x as f32 / 96.0;
        let work = mi.rcWork;
        let (w, h) = (((1100.0 * s) as i32).min(work.right - work.left), ((830.0 * s) as i32).min(work.bottom - work.top));
        let (x, y) = (work.left + (work.right - work.left - w) / 2, work.top + (work.bottom - work.top - h) / 2);
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS,
            &HSTRING::from(format!("{} - BatteryHub", status.name)),
            WS_OVERLAPPEDWINDOW,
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
        let theme = Theme::current();
        gui::style_frame(hwnd, &theme);
        let s = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        let mut d = Dash::new(hwnd, status, reported, theme, s, tab);
        d.load_history();
        d.reveal.go(1.0, 550.0);
        d.intro.go(1.0, 700.0);
        if args.get(2).is_some_and(|a| a == "welcome") {
            d.tour_go(0);
        }
        DASH.with(|c| *c.borrow_mut() = Some(d));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        SetTimer(Some(hwnd), TIMER_ANIM, 15, None);
        // Every device for the device bar (the taskbar program answers with WM_COPYDATA).
        send_to_taskbar(hwnd, COPY_HELLO, &[]);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = RemovePropW(hwnd, KEY_PROP);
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
    fn tooltip_is_erased_when_the_pointer_leaves_a_chip_that_expanded_under_it() {
        let (pad, width) = (28, 400);
        let theme = Theme::dark();
        for destination in [Some(POINT { x: width - pad, y: 0 }), None] {
            let selected = DeviceStatus { key: "selected".into(), name: "M1".into(), connected: true, ..Default::default() };
            let other = DeviceStatus { key: "other".into(), name: "Pad".into(), connected: true, ..Default::default() };
            let mut d = Dash::new(HWND::default(), selected, String::new(), theme, 1.0, 0);
            d.devices.push((other, String::new()));
            let mut b = Buffer::new(width, 140).unwrap();
            d.device_bar(&mut b, pad, width);
            let connected = d.hits.rect_of(ID_DEVICE + 1).unwrap();
            let stationary_pointer = POINT { x: connected.right + 4, y: connected.top + 17 };
            assert!(!d.update_pointer(Some(stationary_pointer)));
            assert_eq!(d.hover, None);

            d.devices[1].0.connected = false;
            d.devices[1].0.name = "Wireless gamepad".into();
            d.hits.clear();
            b.clear(theme.bg);
            d.device_bar(&mut b, pad, width);
            let without_tooltip = b.px().to_vec();
            d.device_tooltip(&mut b, pad, width);
            assert!(&*b.px() != without_tooltip.as_slice(), "the chip expanded under the stationary pointer");

            assert!(d.update_pointer(destination), "leaving the chip must repaint even when the cached hover was empty");
            b.px().copy_from_slice(&without_tooltip);
            d.device_tooltip(&mut b, pad, width);
            assert!(&*b.px() == without_tooltip.as_slice(), "the tooltip is gone after repainting");
        }
    }

    #[test]
    fn device_chips_share_width_and_keep_the_offline_marker_when_selected() {
        let status = |key: &str, name: &str, connected, asleep| DeviceStatus {
            key: key.into(),
            name: name.into(),
            kind: DeviceKind::Mouse,
            connected,
            asleep,
            ..Default::default()
        };
        for (theme, scale) in [(Theme::dark(), 1.0), (Theme::light(), 1.5)] {
            let mut d = Dash::new(HWND::default(), status("selected", "Mouse device", false, false), String::new(), theme, scale, 0);
            d.devices.push((status("sleeping", "Mouse", true, true), String::new()));
            d.devices.push((status("offline", "Pad", false, false), String::new()));
            let pad = d.px(28.0);
            let width = d.px(280.0);
            let mut b = Buffer::new(width, d.px(160.0)).unwrap();
            let draw = |d: &mut Dash, b: &mut Buffer| {
                d.hits.clear();
                b.clear(theme.bg);
                d.device_bar(b, pad, width);
                [ID_DEVICE, ID_DEVICE + 1, ID_DEVICE + 2].map(|id| d.hits.rect_of(id).unwrap())
            };
            let [selected, sleeping, offline] = draw(&mut d, &mut b);
            let chip_width = |r: RECT| r.right - r.left;
            assert_eq!(chip_width(selected), chip_width(offline));
            assert_eq!(chip_width(offline), chip_width(sleeping));
            assert_eq!(offline.left, pad);
            assert!(offline.top > sleeping.top && offline.right <= width - pad);
            let marker = POINT { x: offline.right - d.px(14.0), y: offline.top + d.px(17.0) };
            assert_eq!(d.hits.at(marker.x, marker.y), Some(ID_DEVICE + 2));
            let without_tooltip = b.px().to_vec();
            d.mouse = Some(marker);
            d.device_tooltip(&mut b, pad, width);
            assert!(&*b.px() != without_tooltip.as_slice(), "hovering a disconnected chip shows its tooltip");

            d.status = d.devices[2].0.clone();
            let [previously_selected, still_sleeping, now_selected] = draw(&mut d, &mut b);
            assert_eq!([previously_selected, still_sleeping, now_selected], [selected, sleeping, offline]);
            let selected_fill = gui::pixel(gui::mix(theme.card, theme.accent, 0.22));
            assert_ne!(b.px()[(marker.y * width + marker.x) as usize], selected_fill, "the selected chip still shows the offline marker");
            let without_tooltip = b.px().to_vec();
            d.mouse = Some(POINT { x: now_selected.left + d.px(14.0), y: now_selected.top + d.px(17.0) });
            d.device_tooltip(&mut b, pad, width);
            assert!(&*b.px() == without_tooltip.as_slice(), "hovering the selected chip leaves the buffer unchanged");

            d.devices[0].0.connected = true;
            assert_eq!(draw(&mut d, &mut b), [selected, sleeping, offline]);
        }
    }

    #[test]
    fn device_chip_labels_use_the_available_pixel_width() {
        let theme = Theme::dark();
        let names = ["AirPods Pro", "Wireless controller with a long name"];
        let mut d = Dash::new(HWND::default(), DeviceStatus { key: "selected".into(), ..Default::default() }, String::new(), theme, 1.0, 0);
        for name in names {
            d.devices.push((DeviceStatus { key: name.into(), name: name.into(), connected: true, ..Default::default() }, String::new()));
        }
        let width = 540;
        let mut actual = Buffer::new(width, 100).unwrap();
        let mut expected = Buffer::new(width, 100).unwrap();
        d.device_bar(&mut actual, 28, width);
        let font = d.fonts.get(13, 400, Face::Text);
        for (i, name) in names.iter().enumerate() {
            let chip = d.hits.rect_of(ID_DEVICE + 1 + i as u32).unwrap();
            let label = RECT { left: chip.left + 34, right: chip.right - 24, top: chip.top, bottom: chip.bottom };
            assert_eq!(actual.measure(name, font).cx > label.right - label.left, i == 1);
            expected.clear(theme.card);
            let ellipsis = if i == 1 { DT_END_ELLIPSIS } else { DRAW_TEXT_FORMAT::default() };
            expected.text(name, font, theme.dim, label, DT_LEFT | DT_VCENTER | DT_SINGLELINE | ellipsis);
            for y in label.top + 6..label.bottom - 6 {
                let range = (y * width + label.left) as usize..(y * width + label.right) as usize;
                assert_eq!(actual.px()[range.clone()], expected.px()[range], "{name}, row {y}");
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
            let readings = crate::i18n::fill(&lang.texts["{count} (7 days)"], &[("count", "19")]);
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
