//! BatteryHub Taskbar. Runs in the background (the installer can add it to autostart)
//! and draws "🎧 25%  🖱 32%" straight onto the taskbar, left of the notification area, so no
//! hovering is needed. Levels reload every minute. Left click does nothing; right click opens the
//! menu (warning levels, refresh options, exit). When the taskbar cannot host the strip (vertical
//! taskbar, unknown Explorer layout) it falls back to one notification-area icon per device.
#![windows_subsystem = "windows"]

#[path = "taskbar/tray_space.rs"]
mod tray_space;
#[path = "taskbar/bar_space.rs"]
mod bar_space;
use bar_space::{child_x, flipped, from_bar, mirrored, on_screen, point_on, rect_on, side_name, to_bar};
#[path = "taskbar/menu_session.rs"]
mod menu_session;
#[path = "taskbar/sections.rs"]
mod sections;
#[path = "taskbar/preferences.rs"]
mod panel_settings;
#[path = "taskbar/cards.rs"]
mod cards;
#[path = "taskbar/float.rs"]
mod float;
#[path = "taskbar/addon_host.rs"]
mod addon_host;
#[path = "taskbar/drawn.rs"]
mod drawn;
#[path = "taskbar/text_row.rs"]
mod text_row;
#[path = "taskbar/one_version.rs"]
mod one_version;
#[path = "taskbar/official.rs"]
mod official;
/// The noise control on the card of Sony headphones.
#[path = "taskbar/noise.rs"]
mod noise;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::rc::Rc;
use std::time::{Duration, Instant};

use batteryhub::alerts::{self, PlaybackError};
use batteryhub::cardfx::{BlurScratch, CardBg, CardContent, DpiHit, Layer, compose_card, rounded_corner_coverage};
use batteryhub::device::{AWAITING_REPORT_LABEL, DpiState, Missing, READING_PREFIX};
use batteryhub::dashboard::{MouseSetting, MouseSettingReading, MouseSettingRequest};
use batteryhub::i18n::{n_, tr, trf};
use batteryhub::settings;
use batteryhub::stats::fmt_hours;
use batteryhub::ui::{self, rgb, split};
use batteryhub::{DeviceKind, DeviceStatus};
use windows::Win32::Foundation::{COLORREF, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, SetProcessWorkingSetSize};
use windows::Win32::UI::Controls::{
    TOOLTIPS_CLASSW, TTF_ABSOLUTE, TTF_TRACK, TTM_ADDTOOLW, TTM_GETBUBBLESIZE, TTM_SETMAXTIPWIDTH, TTM_TRACKACTIVATE, TTM_TRACKPOSITION, TTM_UPDATETIPTEXTW, TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW,
};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_HOVER, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

const WM_POLL_DONE: u32 = WM_APP + 2;
const WM_TRAY: u32 = WM_APP + 3;
const WM_QUICK_DONE: u32 = WM_APP + 4;
const WM_UPDATE_CHECKED: u32 = WM_APP + 5;
const WM_UPDATE_DOWNLOADED: u32 = WM_APP + 6;
/// The automatic check's own process ended: its exit code (see update_check_code).
const WM_AUTO_CHECKED: u32 = WM_APP + 11;
const WM_SHOW_UPDATED: u32 = WM_APP + 7;
/// tray_probe found where a secondary taskbar's notification area begins.
const WM_TRAY_PROBED: u32 = WM_APP + 8;
/// A pair of same-named connections was found: ask once whether to join them.
const WM_SAME_NAME_PROMPT: u32 = WM_APP + 10;

/// How often a popup widget is drawn again in case Windows lost its image.
const REDRAW_EVERY: std::time::Duration = std::time::Duration::from_millis(2_900);
/// A widget drawn as rings for lack of room stays so at least this long.
const REGROW_AFTER: std::time::Duration = std::time::Duration::from_secs(3);

/// Opens the menu a notification-area icon asked for (see WM_TRAY).
const WM_TRAY_MENU: u32 = WM_APP + 32;
/// A widget changed between its own style and rings for lack of room: draw it again.
const WM_RESQUEEZE: u32 = WM_APP + 31;
/// Another window came to the front: copies over a full-screen window step aside at once.
const WM_FOREGROUND: u32 = WM_APP + 20;
/// A background write of the history finished (wparam: 1 = written).
const WM_HISTORY_SAVED: u32 = WM_APP + 9;
/// A background DPI write (switch a stage, or change its value) finished.
const WM_DPI_DONE: u32 = WM_APP + 33;
// +34 belongs to menu_session::WM_REFRESH_MENU, +35 to the Rapoo listener.
const WM_DPI_WRITE_DONE: u32 = WM_APP + 37;
/// What a Sony pair answered or told about its noise control (noise::Answer).
const WM_NOISE_DONE: u32 = WM_APP + 38;
const WM_MOUSE_SETTING_DONE: u32 = WM_APP + 36;
/// A background listener received the first reading or a level/charging change.
const WM_RAPOO_PUSH: u32 = WM_APP + 35;
/// The foreground input method changed (input_method.rs's fast watcher).
const WM_INPUT_METHOD: u32 = WM_APP + 42;

thread_local! {
    /// The dashboard whose action is running: it owns the dialogs that action opens, so they show
    /// with it on the screen and its taskbar button, not behind a hidden window.
    static ACTION_OWNER: std::cell::Cell<Option<HWND>> = const { std::cell::Cell::new(None) };
}

/// The window to own a dialog: the dashboard that asked for it, else the hidden main window.
fn dialog_owner(main: HWND) -> HWND {
    ACTION_OWNER.with(|o| o.get()).filter(|h| unsafe { IsWindow(Some(*h)).as_bool() }).unwrap_or(main)
}
// Not exported by the windows crate's WindowsAndMessaging module.
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_MOUSEHOVER: u32 = 0x02A1;
const TIMER_POLL: usize = 1;
const TIMER_PLACE: usize = 2;
const TIMER_DEVCHANGE: usize = 3;
const TIMER_BTWATCH: usize = 4;
const TIMER_QUICK: usize = 5;
const TIMER_AUTO_UPDATE: usize = 6;
/// "Update finished" message shortly after the first start of an updated version.
const TIMER_UPDATED: usize = 7;
/// Frames of the hover card's fade / slide (~60 per second while it runs).
const TIMER_CARD: usize = 20;
/// Removes the low-battery notification's temporary icon.
const TIMER_NOTIFY: usize = 21;
/// While the mouse is off the strip with the card open: is it on the card, or gone?
const TIMER_AWAY: usize = 22;
/// Devices sliding to their new places on the strip.
const TIMER_SLIDE: usize = 23;
/// Frames of a strip popping in as it appears on a monitor, or out as it leaves one.
const TIMER_MIRROR_IN: usize = 24;
/// The taskbar's items checked again soon after a window opens or closes (its task button comes
/// or goes): LEFT_PROBES times beside the icons, once next to the clock.
const TIMER_LEFT_PROBE: usize = 26;
/// Frames of the charging animation (green light passing over charging devices).
const TIMER_CHARGE: usize = 27;
const TIMER_BADGE: usize = 28;
/// Frames of the ring's charging plug / unplug animation.
const TIMER_RING_CHARGE: usize = 29;
const TIMER_VIBRATION: usize = 30;
/// The hover card's relative measurement time is about to change.
const TIMER_CARD_AGE: usize = 32;
/// The last place of the mouse after steps of a drag were skipped (MOVE_EVERY).
const TIMER_MOVE: usize = 33;
/// A dragged widget takes at most one step in this time: a gaming mouse reports every ms, and
/// answering each report left no time for the other widgets' animation.
const MOVE_EVERY: std::time::Duration = std::time::Duration::from_millis(7);
/// Only armed while a widget card or its short tooltip is on screen.
const TIMER_TRAY_OVERFLOW: usize = 35;
/// The card of Sony headphones stayed open: read their noise mode.
const TIMER_NOISE: usize = 34;
/// The widgets have popped out: the program ends.
const TIMER_EXIT: usize = 36;
/// The first read of the batteries: once the widget is on screen, not in the same moment.
const TIMER_FIRST_POLL: usize = 37;
/// Private memory the widget may keep resident; more is handed back to Windows at the next look.
const KEEP_RESIDENT: usize = 1280 * 1024;
/// The same while a widget off the taskbar is animated, looked at every two seconds: what it does
/// not draw with goes, and the rest comes back too seldom to cost anything.
const KEEP_DRAWING: usize = 3 << 20;
/// Not more often: memory handed back and used again at once costs page faults and CPU spikes
/// (every 10 ms about 12,000 faults a second). With this and `KEEP_RESIDENT` the figure stays
/// around 1 MB, with short peaks near 3 MB.
const MEMORY_LOOK: std::time::Duration = std::time::Duration::from_millis(200);
const CHARGE_FRAME_MS: u32 = 40;
/// Length of the show / hide animation of the connection badges.
const BADGE_MS: f32 = 220.0;
/// How long the top of the ring moves aside for the charging bolt (and back on unplug).
const RING_CHARGE_MS: f32 = 1000.0;
/// Fraction of the ring removed at the top while it is on power.
const RING_GAP: f32 = 0.2;
/// One pass of the charging animation over a device.
const CHARGE_SWEEP_MS: f32 = 1800.0;
const LEFT_PROBES: u8 = 4;
/// Checks of the taskbar's items after its icons were aligned anew: Explorer moves them (and the
/// weather button) over a second or two.
const ALIGN_PROBES: u8 = 12;
/// How old the taskbar's items may be when checking room for the widget: next to the icons they
/// move all the time; next to the clock only a window opening or closing changes the room (the
/// shell hook marks the answer stale then), so this is only a fallback.
const ROOM_LEFT_AGE: std::time::Duration = std::time::Duration::from_secs(2);
const ROOM_AGE: std::time::Duration = std::time::Duration::from_secs(60);
/// Length of that glide.
const GLIDE_MS: f32 = 260.0;
/// Length of that pop-in.
const MIRROR_IN_MS_ON: f32 = 320.0;
/// Whether the widgets pop in and out (the menu's "Animate the widgets").
static WIDGET_ANIMATIONS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
const ID_WIDGET_ANIMATIONS: usize = 29_850;
const ID_FREE_WITH_CTRL: usize = 29_851;
const ID_BACKGROUND_FPS: usize = 29_852;
const ID_INPUT_METHOD: usize = 29_853;
/// Frames per second of the animations while BatteryHub has no focus, at most: 15, 30, 60 or 120
/// (120: what the add-on is set to; a widget never has the focus).
static BACKGROUND_FPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(120);

/// Milliseconds a frame takes at least while another program has the focus (none otherwise).
fn background_frame_ms() -> u32 {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    if pid == std::process::id() { 0 } else { 1000 / BACKGROUND_FPS.load(std::sync::atomic::Ordering::Relaxed).max(1) }
}

/// Windows slows the timers of a program without focus (about 10 frames a second): asked not to.
fn keep_timers_fast() {
    use windows::Win32::System::Threading::{GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetProcessInformation};
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: 0,
    };
    unsafe {
        let _ = SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, (&state as *const PROCESS_POWER_THROTTLING_STATE).cast(), size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32);
    }
}
/// With Ctrl held, a widget taken off the taskbar goes where it is let go: no snapping, no
/// pull to the taskbar or to another widget (the menu's "Hold Ctrl to move a widget freely").
static FREE_WITH_CTRL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

fn free_now() -> bool {
    FREE_WITH_CTRL.load(std::sync::atomic::Ordering::Relaxed) && ctrl_down()
}

/// How long a widget takes to pop in or out: with the animations off, no time at all.
fn mirror_in_ms() -> f32 {
    if WIDGET_ANIMATIONS.load(std::sync::atomic::Ordering::Relaxed) { MIRROR_IN_MS_ON } else { 1.0 }
}
/// How long a device takes to slide to its new place (ms).
const SLIDE_MS: f32 = 220.0;
/// An item appearing on the strip first opens its space (the others move aside), then pops in;
/// one leaving pops out, then its space closes. Durations in ms.
const SPACE_MS: f32 = 200.0;
const POP_MS: f32 = 260.0;
/// Items appearing together pop in one after another, this far apart (ms).
const STAGGER_MS: u64 = 70;
/// Key of the "no devices found" glyph on the strip.
const NONE_KEY: &str = "\u{0}none";
/// "Rising level means charging": a phone whose level stays the same this long is not charging.
const RISE_FLAT: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// The refresh glyph's item while a refresh started from the menu runs.
const REFRESH_KEY: &str = "\u{0}refresh";

/// An item appearing on or leaving the strip.
struct Presence {
    leaving: bool,
    /// When it started (later than now while it waits for its turn).
    at: Instant,
}

impl Presence {
    /// (share of its width it takes 0-1, how far it has popped in 0-1, finished).
    fn frame(&self) -> (f32, f32, bool) {
        let t = self.at.elapsed().as_secs_f32() * 1000.0;
        let ease = |v: f32| {
            let v = v.clamp(0.0, 1.0);
            v * v * (3.0 - 2.0 * v)
        };
        if self.leaving {
            (1.0 - ease((t - POP_MS) / SPACE_MS), 1.0 - (t / POP_MS).clamp(0.0, 1.0), t >= POP_MS + SPACE_MS)
        } else {
            (ease(t / SPACE_MS), ((t - SPACE_MS) / POP_MS).clamp(0.0, 1.0), t >= SPACE_MS + POP_MS)
        }
    }

    /// Turns around halfway (a device that comes back while leaving, or goes while appearing),
    /// from about where it is now.
    fn turn(&mut self, leaving: bool) {
        if self.leaving == leaving {
            return;
        }
        let (f, p, _) = self.frame();
        let t = match (leaving, p > 0.0) {
            (true, true) => POP_MS * (1.0 - p),
            (true, false) => POP_MS + SPACE_MS * (1.0 - f),
            (false, true) => SPACE_MS + POP_MS * p,
            (false, false) => SPACE_MS * f,
        };
        self.leaving = leaving;
        self.at = Instant::now().checked_sub(std::time::Duration::from_secs_f32(t / 1000.0)).unwrap_or_else(Instant::now);
    }
}

/// How long a level on a widget takes to reach a new value (ms).
const LEVEL_MS: f32 = 450.0;

/// A value shown on the widgets and the one before it, since `at`.
struct Change<T> {
    from: T,
    to: T,
    /// It went up.
    up: bool,
    at: Instant,
}

impl<T: PartialEq> Change<T> {
    /// How far it has got, eased (0 to 1).
    fn progress(&self, now: Instant) -> f32 {
        let p = (now.saturating_duration_since(self.at).as_secs_f32() * 1000.0 / LEVEL_MS).min(1.0);
        p * p * (3.0 - 2.0 * p)
    }

    fn going(&self, now: Instant) -> bool {
        self.from != self.to && self.progress(now) < 1.0
    }
}

/// No device's value is moving, or stopped so lately that its last frame may still be to draw.
fn only_sensors_move<T: PartialEq>(changes: &HashMap<String, Change<T>>, now: Instant) -> bool {
    changes.iter().all(|(key, c)| {
        key.starts_with(READING_PREFIX) || c.from == c.to || now.saturating_duration_since(c.at).as_secs_f32() * 1000.0 > LEVEL_MS + 100.0
    })
}

/// The ring's filled share on its way to `level` (0 to 1): it grows or shrinks to a new value.
fn ring_step(rings: &mut HashMap<String, Change<f32>>, key: &str, level: f32, now: Instant) -> f32 {
    let c = rings.entry(key.to_string()).or_insert(Change { from: level, to: level, up: false, at: now });
    if c.to != level {
        // From where it is now, also part-way through the last change.
        c.from += (c.to - c.from) * c.progress(now);
        c.to = level;
        c.at = now;
    }
    c.from + (c.to - c.from) * c.progress(now)
}

/// One item on the strip this frame.
#[derive(Clone)]
struct Item {
    key: String,
    /// The device (None for the "no devices found" glyph).
    dev: Option<DeviceStatus>,
    /// Its place among the visible devices (hit-testing); None while it leaves.
    vis: Option<usize>,
    /// Share of its width it takes, and how far it has popped in.
    f: f32,
    p: f32,
}
/// Notification-area id of the low-battery notification (device icons use hashes of their keys).
// Temporary notification icons use the high bit, outside the device icon ID range.
const NOTIFY_UID: u32 = 0x8000_0000;
/// The app's own notification-area icon, shown while no device is and the empty-strip icon is off.
const APP_UID: u32 = 0x5BA8;
const CARD_SHOW_MS: f32 = 160.0;
const CARD_HIDE_MS: f32 = 110.0;
/// How long the mouse may be off both the strip and the card before the card closes.
const CARD_AWAY_MS: u128 = 300;
/// Old and new card blending when the mouse moves to another device (like the taskbar's previews).
const CARD_CROSS_MS: f32 = 130.0;
/// Strongest blur of the card's content during its animations (px at 100 % scaling).
const BLUR_MAX: f32 = 6.0;
/// Automatic update check this long after start-up; when the network is not up yet (e.g. right
/// at sign-in) it is tried again every AUTO_UPDATE_RETRY_MS, at most AUTO_UPDATE_RETRIES times.
const AUTO_UPDATE_DELAY_MS: u32 = 2_000;
const AUTO_UPDATE_RETRY_MS: u32 = 15_000;
const AUTO_UPDATE_RETRIES: u32 = 8;
/// The right-click menu is open or being built: the strip shows no hover card, and — more
/// importantly — must not pop out, hide or move while it owns the menu. A transient "no room"
/// answer used to hide the owner, which dismissed the menu and left the widget seemingly dead
/// until the next placement tick put it back.
static MENU_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Guards `MENU_OPEN` for the whole life of one menu: ignores a second right-click while a menu is
/// already up (nested menus also confused the owner-drawn menu style) and always clears the flag,
/// even if opening the menu returns early.
/// A window right-clicked while a menu was open: that menu closes and this one's opens after it.
static MENU_WANTED: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

fn menu_later(from: HWND) {
    MENU_WANTED.store(from.0 as isize, std::sync::atomic::Ordering::SeqCst);
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::EndMenu();
    }
}

/// After a menu: the one asked for meanwhile.
fn menu_wanted_now() {
    let h = MENU_WANTED.swap(0, std::sync::atomic::Ordering::SeqCst);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), WM_RBUTTONUP, WPARAM(0), LPARAM(0));
        }
    }
}

struct MenuGuard;

impl MenuGuard {
    fn enter() -> Option<Self> {
        (!MENU_OPEN.swap(true, std::sync::atomic::Ordering::SeqCst)).then_some(Self)
    }
}

impl Drop for MenuGuard {
    fn drop(&mut self) {
        MENU_OPEN.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

static AUTO_UPDATE_TRIES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// How often receivers whose device is off or asleep are checked again.
const QUICK_MS: u32 = 10_000;
const DPI_PANEL_MS: u32 = 1_000;
const WM_DEVICECHANGE_MSG: u32 = 0x0219;
const DBT_DEVNODES_CHANGED: usize = 0x0007;
const DBT_DEVICEARRIVAL: usize = 0x8000;
const DBT_DEVICEREMOVECOMPLETE: usize = 0x8004;
/// Seconds the strip may be impossible to place before falling back to notification-area icons.
const FALLBACK_AFTER_TICKS: u32 = 3;
/// Ticks with room again before the notification-area icons go back to the widget.
const CROWDED_CONFIRM_TICKS: u32 = 3;
/// Ticks without room before the widget gives way to notification-area icons: Windows' own tray
/// indicators come and go for several seconds, which must not switch modes and back (#609).
const CROWDED_ENTER_TICKS: u32 = 15;
/// A shown widget without room stays that long (following the notification area) before it hides.
const NO_ROOM_GRACE: std::time::Duration = std::time::Duration::from_secs(10);
/// Seconds without room before a notification says so: Windows' own indicators (microphone,
/// location) take the space for a short while.
const ROOM_SAID_TICKS: u32 = 30;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const PBT_APMSUSPEND: usize = 0x0004;
/// Battery refresh intervals offered in the menu, in minutes.
const INTERVALS: [(u32, &str); 5] = [(1, n_("1 minute")), (5, n_("5 minutes")), (10, n_("10 minutes")), (30, n_("30 minutes")), (60, n_("1 hour"))];
/// 30..34: menu ids 10 / 11 belong to ID_ICONS_MODE / ID_VERSIONS (issue #171).
const ID_INTERVAL_BASE: usize = 30;
const ID_ON_CHANGE: usize = 20;
const MIN_GRACE_SEC: u64 = 150;
const ID_EXIT: usize = 1;
/// The add-ons' own actions in the menu, by their index in `addons::ACTIONS`.
/// What the add-ons offer to change from the menu (their manifests' settings), 16 for each add-on.
const ID_ADDON_OPTION: usize = 29_000;
const ID_ADDON_ACTION: usize = 29_900;
/// "Add-on settings" at the bottom of every add-on's submenu: one id for each add-on, in the order listed.
const ID_ADDON_SETTINGS: usize = 29_950;
const ID_REFRESH_DEVICES: usize = 2;
const ID_REFRESH_LEVELS: usize = 3;
const ID_REFRESH_WIDGETS: usize = 23;
const ID_CHECK_UPDATES: usize = 4;
const ID_REQUEST: usize = 5;
const ID_FEEDBACK: usize = 21;
const ID_HIDE_SIGN: usize = 22;
const ID_AUTOSTART: usize = 6;
const ID_AUTO_UPDATE: usize = 7;
const ID_BACKGROUND: usize = 8;
const ID_SILENT_UPDATE: usize = 9;
const ID_ICONS_MODE: usize = 10;
const ID_VERSIONS: usize = 11;
const ID_DASHBOARD: usize = 12;
const ID_PREFERENCES: usize = 19;
const ID_COMPACT: usize = 13;
const _: () = assert!(ID_INTERVAL_BASE > ID_ON_CHANGE && ID_INTERVAL_BASE + INTERVALS.len() <= ID_MONITOR_ALL, "menu ids overlap");
/// "Show widget on": all monitors, main monitor only, or ID_MONITOR_FIRST + i for one other monitor.
const ID_MONITOR_ALL: usize = 40;
const ID_MONITOR_MAIN: usize = 41;
const ID_MONITOR_FIRST: usize = 42;
const ID_MONITOR_GONE: usize = 73;
/// "Position on the taskbar": ID_POSITION_FIRST + i for POSITION_OFFSETS[i].
const ID_POSITION_FIRST: usize = 80;
const ID_POSITION_CUSTOM: usize = 95;
/// 10 px further left / right (any value, not only the listed ones).
const ID_POSITION_LEFT: usize = 96;
const ID_POSITION_RIGHT: usize = 97;
/// "Widget position": next to the clock (right) or next to the taskbar icons (left).
const ID_SIDE_RIGHT: usize = 98;
const ID_SIDE_LEFT: usize = 99;
/// "Widget position: next to the icons": right after the task buttons, wherever they are.
const ID_SIDE_ICONS: usize = 118;
/// "Widget position: Before the icons" (centred taskbar icons only).
const ID_SIDE_BEFORE: usize = 119;
/// "Position on the taskbar: Change position": the widget follows the mouse until a click.
const ID_POSITION_MOVE: usize = 211;
/// "Mirror other widgets": every taskbar's widget alike, or each with its own place and order.
const ID_MIRRORING: usize = 212;
/// "Lock device positions": no dragging or moving the devices on the strip.
const ID_LOCK_ORDER: usize = 213;
/// "Charging animation" and "Ring style".
const ID_CHARGE_ANIM: usize = 214;
const ID_RING: usize = 215;
/// "Show connection icons": a small dongle / Bluetooth / Wi-Fi badge next to each device.
const ID_CONNECTION_ICONS: usize = 216;
/// "Colour by level": levels and ring arcs green / yellow / red.
const ID_LEVEL_COLORS: usize = 218;
/// Where an add-on's widgets can stand.
const SENSOR_SIDES: [(u32, &str); 4] = [(SIDE_RIGHT, n_("Right")), (SIDE_ICONS, n_("Next to the icons")), (SIDE_LEFT, n_("Left")), (SIDE_BEFORE, n_("Before the icons"))];
/// "PlayStation battery over Bluetooth": off unless chosen (drivers/playstation.rs, #906).
const ID_PS_BLUETOOTH: usize = 219;
const ID_SOUND_TOGGLE: usize = 220;
const ID_NOTIFY_FULL: usize = 280;
/// "Disconnect idle controllers": menu ids from here on, one per `idle_pads::CHOICES`.
const ID_IDLE_PADS_FIRST: usize = 281;
const ID_BEDTIME: usize = 290;
const ID_BEDTIME_BELOW_FIRST: usize = 291;
const BEDTIME_BELOW: [u32; 6] = [20, 30, 40, 50, 60, 70];
const ID_BEDTIME_FROM_FIRST: usize = 300;
/// Hours the evening reminder can start at.
const BEDTIME_FROM: [u32; 8] = [16, 17, 18, 19, 20, 21, 22, 23];
const ID_RESET_POSITIONS: usize = 310;
const ID_BEDTIME_NOT_GAMES: usize = 311;
const ID_BEDTIME_NOT_VIDEOS: usize = 312;
const ID_BEDTIME_TEST: usize = 313;
/// "Move several at once": one item per widget of `link_names`, the ticked ones in `LinkedSlots`.
const ID_LINK_FIRST: usize = 61_500;
const ID_LINK_END: usize = 61_600;
const ID_UNLINK_ALL: usize = 325;
/// Where the ticked ones go: a side of the taskbar, or after them wherever the next click is.
const ID_MOVE_TICKED_FIRST: usize = 326;
const MOVE_TICKED: [(Option<u32>, &str); 5] = [
    (Some(SIDE_RIGHT), n_("Right")),
    (Some(SIDE_ICONS), n_("Next to the icons")),
    (Some(SIDE_LEFT), n_("Left")),
    (Some(SIDE_BEFORE), n_("Before the icons")),
    (None, n_("Where I click")),
];
const ID_SOUND_IMPORT: usize = 221;
const ID_SOUND_TEST: usize = 222;
const ID_SOUND_RESET: usize = 223;
const ID_SHOW_BAR: usize = 224;
const ID_SHOW_PERCENT: usize = 225;
const ID_CAPTIONS: usize = 226;
const ID_FLOAT_FULLSCREEN: usize = 61_082;
const ID_FLOAT_MONITORS: usize = 61_083;
const TEXT_SIZES: [(u32, &str); 5] = [
    (12, n_("Small (12 px)")),
    (13, n_("Normal (13 px)")),
    (14, n_("Medium (14 px)")),
    (15, n_("Large (15 px)")),
    (16, n_("Extra large (16 px)")),
];
const TEXT_SIZE_DEFAULT: u32 = 13;
const ID_TEXT_SIZE_FIRST: usize = 230;
const ID_TEXT_BOLD: usize = 236;
const ID_PAUSE_IN_GAMES: usize = 250;
/// "Try to read unknown devices" (experimental).
const ID_TRY_UNKNOWN: usize = 259;
/// "Mouse DPI on the hover card".
const ID_MOUSE_DPI: usize = 252;
/// How long to keep the last known battery level of a sleeping/disconnected device, in hours (0 = driver default).
const KEEP_LEVEL_HOURS: [(u32, &str); 6] = [
    (0, n_("Driver default")),
    (1, n_("1 hour")),
    (6, n_("6 hours")),
    (24, n_("24 hours")),
    (48, n_("48 hours")),
    (168, n_("7 days")),
];
const KEEP_LEVEL_DEFAULT_HOURS: u32 = 0;
const ID_KEEP_LEVEL_BASE: usize = 260;

/// Widget positions (registry WidgetLeft): next to the clock, at the left end, right after the
/// taskbar icons, right before them (centred icons), or where it was put with the mouse.
const SIDE_RIGHT: u32 = 0;
const SIDE_LEFT: u32 = 1;
const SIDE_ICONS: u32 = 2;
const SIDE_BEFORE: u32 = 3;
const SIDE_FREE: u32 = 4;
/// "Help": the GitHub page and ID_HELP_RELEASE_FIRST + i for the latest releases.
const ID_HELP_GITHUB: usize = 200;
const ID_HELP_RELEASE_FIRST: usize = 201;
const HELP_RELEASES: usize = 5;
const ID_HELP_DISCORD: usize = 207;
/// The project's Discord server (a permanent invite).
const DISCORD_URL: &str = "https://discord.gg/aVp2E7a9tb";
/// "BatteryHub is free and will stay free": opens the page for a tip.
const ID_HELP_FREE: usize = 208;
const SUPPORT_URL: &str = "https://ferloom.lol/donate";
const SITE_URL: &str = "https://ferloom.lol/batteryhub";
const DEVICES_URL: &str = "https://ferloom.lol/batteryhub/devices-list";
/// The settings' links to those two.
const ID_SITE: usize = 61_088;
const ID_SITE_DEVICES: usize = 61_089;
/// "Show the icon when no device is connected".
const ID_SHOW_EMPTY: usize = 210;
/// "Grey hover card": the card keeps its own grey instead of taking the taskbar's colour (#850).
const ID_GREY_CARD: usize = 217;
const POSITION_MAX: u32 = 1000;
const POSITION_OFFSETS: [u32; 11] = [0, 20, 40, 60, 80, 100, 120, 140, 160, 180, 200];
/// "Height on the taskbar": ID_HEIGHT_FIRST + i for HEIGHT_OFFSETS[i] (px, + = down).
const ID_HEIGHT_FIRST: usize = 100;
const ID_HEIGHT_CUSTOM: usize = 115;
const ID_HEIGHT_UP: usize = 116;
const ID_HEIGHT_DOWN: usize = 117;
const HEIGHT_MAX: i32 = 40;
const HEIGHT_OFFSETS: [i32; 7] = [-15, -10, -5, 0, 5, 10, 15];
/// "Language": Windows' language, create a new one, open the folder, or ID_LANG_FIRST + i.
const ID_LANG_AUTO: usize = 120;
/// The "Modify DPI" item of a DPI chip's right-click menu.
const ID_DPI_EDIT: usize = 119;
const ID_LANG_NEW: usize = 121;
const ID_LANG_FOLDER: usize = 122;
const ID_LANG_FIRST: usize = 130;
const ID_LANG_LAST: usize = 199;
const _: () = assert!(
    ID_POSITION_RIGHT < ID_HEIGHT_FIRST && ID_HEIGHT_DOWN < ID_DPI_EDIT && ID_DPI_EDIT < ID_LANG_AUTO && ID_HEIGHT_CUSTOM < ID_LANG_AUTO && ID_LANG_LAST < settings::MENU_BASE,
    "menu ids overlap"
);

pub const MAIN_CLASS: windows::core::PCWSTR = w!("BatteryHub.Taskbar.Main");
const STRIP_CLASS: windows::core::PCWSTR = w!("BatteryHub.Taskbar.Strip");
const SETTINGS_KEY: &str = batteryhub::install::TASKBAR.settings_key;
const OVERFLOW_NOTICE_SHOWN: &str = "TaskbarOverflowNoticeShown";
/// Folder name of this edition's data (%LOCALAPPDATA%\BatteryHub\Taskbar).
const EDITION: &str = batteryhub::install::TASKBAR.short;

/// BH_PROFILE (measurements only): time spent on the hover card, written to the debug log
/// (%TEMP%h2.log, with BH_DEBUG) each time the card closes.
mod prof {
    use std::sync::atomic::{AtomicU64, Ordering};
    pub static FRAMES: AtomicU64 = AtomicU64::new(0);
    pub static COMPOSE_US: AtomicU64 = AtomicU64::new(0);
    pub static PRESENT_US: AtomicU64 = AtomicU64::new(0);
    pub static RENDERS: AtomicU64 = AtomicU64::new(0);
    pub static RENDER_US: AtomicU64 = AtomicU64::new(0);
    pub fn add(c: &AtomicU64, v: u64) {
        c.fetch_add(v, Ordering::Relaxed);
    }
    pub fn report() {
        if std::env::var_os("BH_PROFILE").is_none() {
            return;
        }
        let g = |c: &AtomicU64| c.load(Ordering::Relaxed);
        let f = g(&FRAMES).max(1);
        super::dbg_log(&format!(
            "card profile: {} frames, compose {} us/frame, present {} us/frame, {} renders ({} us each)",
            g(&FRAMES),
            g(&COMPOSE_US) / f,
            g(&PRESENT_US) / f,
            g(&RENDERS),
            g(&RENDER_US) / g(&RENDERS).max(1)
        ));
    }
}

/// BH_DEMO (diagnostics and measurements only): two made-up devices on the strip, so the hover
/// card can be tried and measured without devices at hand. They are never written to the history.
fn demo_devices() -> Vec<DeviceStatus> {
    if std::env::var_os("BH_DEMO").is_none() {
        return Vec::new();
    }
    let dev = |key: &str, name: &str, kind: DeviceKind, percent: i32, charging: bool| DeviceStatus {
        key: key.into(),
        name: name.into(),
        via: "Demo (BH_DEMO)".into(),
        kind,
        percent,
        charging,
        ..Default::default()
    };
    vec![dev("demo:headset", "Demo headset", DeviceKind::Headset, 38, true), dev("demo:mouse", "Demo mouse with a longer name", DeviceKind::Mouse, 64, false)]
}

/// A dashboard window is open (it shows the history file, so that is kept current).
fn dashboard_open() -> bool {
    batteryhub::dashboard::any_open()
}

fn history_path() -> std::path::PathBuf {
    // Tests run App code that saves: never over the user's own measurements.
    if cfg!(test) {
        return std::env::temp_dir().join(format!("batteryhub-test-history-{}.bin", std::process::id()));
    }
    batteryhub::history::History::path(EDITION)
}

fn voice_data_dir() -> std::path::PathBuf {
    batteryhub::util::data_dir(EDITION)
}

/// A notification-area icon to show: device key, text in the icon, colour, level, tooltip.
/// Starts the key of a notification-area icon that stands for a widget of an add-on.
const SENSOR_TRAY: &str = "widget:";

type TrayIcon = (String, String, COLORREF, i32, String);

struct Tracked {
    status: DeviceStatus,
    seen: Instant,
    /// The name the device reports (status.name is the user's name for it, if it has one).
    reported: String,
}

impl Tracked {
    fn keep_after_missed_read(&mut self, present: bool, kept: bool, keep_hours: u32) -> bool {
        let age = self.seen.elapsed().as_secs();
        let status = &mut self.status;
        let missing = batteryhub::device::missing_device(status.hw, present, status.grace_sec, age, MIN_GRACE_SEC);
        let retained = retain_asleep_on_disconnect(status.hw, present, age, keep_hours, status.is_system(), status.key.starts_with("demo:"));
        status.awaiting_report = missing == Missing::Asleep && status.retry_on_silent_read && !status.asleep;
        if status.awaiting_report {
            return true;
        }
        match missing {
            Missing::Remove if !kept && !retained => false,
            Missing::Remove | Missing::Asleep => {
                status.asleep = true;
                true
            }
            Missing::Keep => true,
        }
    }
}

/// Ring power states, in the order the bolt colour moves through them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RingPower {
    Off,
    Charging,
    Full,
}

/// One ring animation: the state it came from, the state it is going to, and when it started.
#[derive(Clone, Copy)]
struct RingAnim {
    at: Instant,
    from: RingPower,
    to: RingPower,
}

/// Blend two COLORREFs (stored as 0x00BBGGRR) channel by channel.
fn mix_color(a: COLORREF, b: COLORREF, t: f32) -> COLORREF {
    let (ar, ag, ab) = split(a);
    let (br, bg, bb) = split(b);
    let mix = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8 };
    rgb(mix(ar, br), mix(ag, bg), mix(ab, bb))
}

struct DpiWriteResult {
    key: String,
    hw: (u16, u16),
    dpi: Option<DpiState>,
    missing_saved_stages: bool,
    requester: usize,
    requester_pid: u32,
    ticket: u32,
}

struct MouseSettingResult {
    setting: MouseSetting,
    reading: MouseSettingReading,
    key: String,
    hw: HardwareId,
    requester: usize,
    requester_pid: u32,
    ticket: u32,
}

type HardwareId = (u16, u16);

struct QuickReadResult {
    batteries: Option<(Vec<HardwareId>, Vec<DeviceStatus>)>,
    dpi: Vec<(String, HardwareId, DpiState)>,
}

#[derive(Default)]
struct App {
    main: HWND,
    strip: HWND,
    taskbar: HWND,
    devices: BTreeMap<String, Tracked>,
    order: Vec<String>,
    polling: bool,
    regular_quick_at: Option<Instant>,
    /// DPI confirmed while a poll was in flight, whose older snapshot may arrive next.
    dpi_confirmed_during_poll: HashSet<String>,
    loaded: bool,
    /// A refresh started from the menu: show the ↻ indicator until it finishes.
    manual: bool,
    /// "Refresh devices": forget every known device (no grace period) on the next result.
    forget: bool,
    /// Devices whose status line is saved for the dashboard this session: (name, kind, via).
    known_saved: HashMap<String, (String, u8, String)>,
    /// Whether the devices were enumerated at least once (the first read always enumerates).
    scanned: bool,
    /// The next poll was triggered by a device connecting / disconnecting: devices that are gone
    /// and have no sleep grace period disappear at once instead of after MIN_GRACE_SEC.
    devchange: bool,
    /// The main taskbar's widget: its render, hit ranges and animations.
    mv: View,
    /// The copies on other monitors (and the hidden ones kept ready), each rendered for its own
    /// taskbar: keyed by strip window.
    views: HashMap<isize, View>,
    /// Fonts for the other monitors' DPI scales (the main one's are `fonts`).
    fonts_more: Vec<Fonts>,
    /// Icon fonts of the ring style, per DPI scale.
    ring_fonts: Vec<(f32, HFONT)>,
    /// Strip the device being dragged belongs to.
    drag_on: HWND,
    /// Widget position (SIDE_*) and, for SIDE_FREE, its left edge (px at 100 %, from the
    /// taskbar's left end).
    side: u32,
    free_x: i32,
    /// "Mirror other widgets" (default on): every taskbar's widget has the main one's place and
    /// order. Off: each has its own (App.views[..].lay).
    mirroring: bool,
    /// "Lock device positions": the devices can't be dragged or moved.
    lock_order: bool,
    /// "Charging animation": a green light passes over charging devices (since charge_t0).
    charge_anim: bool,
    /// "Grey hover card" (#850).
    grey_card: bool,
    charge_t0: ChargeClock,
    /// "Colour by level": levels and ring arcs green / yellow / red (settings::LevelBand).
    level_colors: bool,
    /// "Ring style": each device as its icon inside a ring filled to its level.
    ring: bool,
    /// "Show battery percentage" turned off without the ring style.
    percent_off: bool,
    /// "Show battery percentage" turned on in the ring style.
    ring_percent: bool,
    /// Show battery level bar beside the icon/ring.
    show_bar: bool,
    /// "Captions for devices of the same kind" turned off.
    captions_off: bool,
    /// Strip percentage text size in logical pixels; 0 = `TEXT_SIZE_DEFAULT`.
    text_size: u32,
    /// Bold strip percentage text.
    text_bold: bool,
    /// The "%" sign left off the levels on the taskbar (just the number).
    hide_sign: bool,
    /// Ring power transitions: from which bolt colour to which, including 100% (blue) and unplug.
    ring_charge: HashMap<String, RingAnim>,
    /// Show a small connection badge (dongle, Bluetooth, Wi-Fi, cable) next to each device.
    connection_icons: bool,
    /// Toggling the badges: when it started and whether they are appearing (else disappearing).
    badge_at: Option<(Instant, bool)>,
    /// "Change position" running: (strip, where the mouse holds it, its layout before).
    moving: Option<(HWND, i32, Layout)>,
    /// Strip the right-click menu was opened on (its widget's settings are the ones changed).
    menu_on: HWND,
    /// Copies that lost their room during placement: they pop out (place_mirror_at).
    pop_out: RefCell<Vec<HWND>>,
    /// Consecutive ticks each taskbar has been short, before saying so (#609).
    short_ticks: HashMap<isize, u32>,
    overflow_notice_shown: bool,
    last_place: (RECT, RECT, i32),
    /// Main strip uses a topmost popup owned by `Shell_TrayWnd` (e.g. when Start11's SDTaskbar
    /// sits inside `Shell_TrayWnd` and fights child-window Z-order).
    strip_popup: bool,
    /// Main taskbar's notification area, to notice when it changes (see tray_probe).
    main_tray: RECT,
    /// Every copy on another monitor knows its place: the strips appear on all taskbars together.
    mirrors_ready: bool,
    /// Strips popping in or out (strip, start, leaving): copies on other monitors, and the main
    /// strip when the widget moves to or from another monitor. A copy that left is destroyed, the
    /// main strip hidden, once it has popped out.
    mirror_in: Vec<(HWND, Instant, bool)>,
    /// Hidden copies kept ready on taskbars that don't show the widget (taskbar, strip). A window
    /// created at the moment it is needed loses its first updates (its pop-in stalled, or it
    /// stayed blank), so a copy is made ahead of time and reused when the widget comes back.
    parked: Vec<(HWND, HWND)>,
    /// Hover tooltip (tracking tooltip owned by the main window) and what it shows right now.
    tip: HWND,
    /// Hover card (device, level, last 24 hours) and the levels it charts.
    card: HWND,
    card_anim: CardAnim,
    /// Rendered card contents of the last two devices shown (moving back and forth between two
    /// devices reuses them instead of drawing the text and chart again).
    card_cache: Vec<Rc<CardContent>>,
    /// The card's bitmap, kept while the card is open (one allocation, not one per frame).
    card_surface: Option<Surface>,
    /// The colour of the card being shown: what a picture behind the card is covered with.
    card_scrim: COLORREF,
    /// Scratch buffers of the card's blur, kept while the card is open.
    blur_scratch: BlurScratch,
    /// Minute picked on the card's chart with the mouse (device key, time): its level and change
    /// are shown above the chart.
    card_scrub: Option<(String, u64)>,
    /// Where the mouse was when it last picked that time.
    card_scrub_at: (i32, i32),
    /// The DPI chip under the mouse (drawn highlighted).
    card_dpi_hover: Option<usize>,
    /// The dashboard's theme, read whenever a card opens: the cards wear it.
    card_theme: Option<batteryhub::gui::Theme>,
    /// Off (only in tests that want a still picture), the noise control jumps.
    card_motion: bool,
    /// The noise control on the card of Sony headphones, and its tooltip.
    card_noise: noise::Noise,
    noise_tip: HWND,
    noise_tip_surface: Option<Surface>,
    /// The card of Sony headphones without its noise control (device key, signature, drawing): a frame of
    /// the control's moves is painted over it.
    card_noise_base: Option<(String, u64, Rc<cards::Rendered>)>,
    /// The control's clock (None: now); the recordings and tests set it.
    noise_clock: Option<Instant>,
    /// Tests draw cards at a chosen scale.
    #[cfg(test)]
    test_scale: Option<f32>,
    /// The chip menu or the in-place DPI editor is open: the card must not fade out then.
    card_menu: bool,
    /// Since when the mouse is on neither the strip nor the card: the card closes shortly after,
    /// so the mouse can move from the strip onto it.
    card_away: Option<Instant>,
    /// A card opened by a click: (device key, strip). Another click or the menu closes it; the
    /// mouse leaving both the strip and the card closes it only in the "Away" mode (#439).
    card_pinned: Option<(String, HWND)>,
    /// Which of the two ways above the pinned card uses (the default is "click elsewhere").
    card_dismiss: settings::CardDismiss,
    /// Mouse hook while a "click elsewhere" card is open.
    click_hook: Option<HHOOK>,
    /// The left button moved far enough to be a drag, not a click.
    drag_moved: bool,
    /// Fonts of the strip and the card for the current DPI scale.
    fonts: Option<Fonts>,
    history: batteryhub::history::History,
    history_writer: batteryhub::history::HistoryWriter,
    /// Last time the history was written.
    history_saved: Option<Instant>,
    history_pruned: Option<Instant>,
    tip_for: Option<usize>,
    /// The device whose card or tooltip waits for the mouse to rest on it ("Hover delay", #1198).
    hover_waiting: Option<usize>,
    /// Whether the only input Windows saw came from our own reads (#1244).
    quiet: batteryhub::quiet::InputWatch,
    tracking: bool,
    taskbar_created: u32,
    use_tray_space: bool,
    tray_space: tray_space::Reservation,
    /// (taskbar client height, DPI, light theme) the strip was last rendered for; a change (e.g.
    /// after leaving full screen, a DPI or theme change) triggers a fresh render.
    painted_for: (i32, u32, bool),
    /// Notification-area icons instead of the strip (the taskbar cannot host it right now).
    fallback: bool,
    /// The taskbar is on the left or right edge: the strip is a column (icon over level, devices
    /// stacked) above the notification area, and hit ranges are along y.
    vertical: bool,
    /// Consecutive seconds the strip could not be placed.
    fail_ticks: u32,
    /// Fallback icons: device key -> (icon id, icon handle).
    tray: BTreeMap<String, (u32, HICON)>,
    /// Last Bluetooth connection signature (connect / disconnect detection).
    bt_sig: u64,
    /// A device change arrived while a read was running: read again as soon as it finishes.
    pending_change: bool,
    /// A read was left out while a game was full screen: read once when it no longer is.
    poll_skipped: bool,
    /// Receivers / cables (vid, pid) whose device reported "off" in the last read.
    offline_hw: HashSet<(u16, u16)>,
    /// An identified HS5 dongle can be shown before the headset's first battery report.
    offline_hs5: Option<DeviceStatus>,
    /// Light taskbar theme and the optional extra gap (TaskbarOffset), read once and again only
    /// when Windows reports a settings change - not from the registry every second.
    light: bool,
    offset: u32,
    /// Up / down shift of the widget in px (TaskbarOffsetY, + = down).
    offset_y: i32,
    /// The height shift gliding to offset_y: (shift it started from, when).
    y_glide: Option<(f32, Instant)>,
    /// Widgets on their way to a new place, or after the mouse.
    glides: RefCell<Vec<Glide>>,
    /// Checks of the taskbar's left end left after a window opened or closed.
    left_probes: u8,
    /// The taskbar icons' alignment last seen (centred), to look at the items again when it changes.
    centred: Option<bool>,
    /// Per taskbar: whether the widget fits there without covering a task button (false: hidden
    /// there). Taskbars missing here have room as far as known.
    rooms: RefCell<HashMap<isize, bool>>,
    /// No taskbar the widget is shown on has room: the levels are notification-area icons.
    crowded: bool,
    /// Consecutive ticks with the opposite room answer, before switching modes (#609).
    crowded_ticks: u32,
    /// Since when the main widget has had no room.
    no_room_since: Option<Instant>,
    /// Devices whose last reading dropped to 0 % at once, not yet confirmed (see doubt_zero).
    zero_once: HashSet<String>,
    /// Phones with "Rising level means charging": (last level, charging as worked out, when the
    /// level last changed).
    rising: HashMap<String, (i32, bool, Instant)>,
    /// "SHELLHOOK" message: windows opening and closing.
    shell_msg: u32,
    /// Copies of the strip on the taskbars of other monitors ("Show widget on"): (taskbar, strip).
    mirrors: Vec<(HWND, HWND)>,
    /// Strip the tooltip belongs to (the main strip or a mirror).
    tip_on: HWND,
    /// Strip under the mouse: drawn with the taskbar's hover plate.
    hovered: HWND,
    hover_item: Option<usize>,
    /// "Show widget on": "all", "main" or the id of one other monitor (cached setting).
    choice: String,
    /// The widget is shown only on another monitor: the main taskbar's strip is hidden.
    primary_hidden: bool,
    /// Plate behind the widget for transparent taskbars (cached setting).
    background: bool,
    /// "Show as notification-area icons": Windows places and orders the icons (no strip).
    icons_mode: bool,
    /// "Widget position: left": next to the taskbar icons instead of the clock (horizontal taskbars).
    align_left: bool,
    /// With align_left: right after the last task button (also centred ones), not at the left end.
    after_icons: bool,
    /// What the devices' widget is held by (AFTER_ICONS, BEFORE_ICONS).
    dock: u32,
    /// "Show the icon when no device is connected" turned off: nothing on the strip then, and the
    /// app's own notification-area icon (APP_UID) holds the menu.
    hide_empty: bool,
    /// Foreground input method indicator (input_method.rs).
    show_input_method: bool,
    input_method: Option<batteryhub::input_method::InputMethodReading>,
    /// Levels sliding to a new value: the digits (device -> text) and the rings (device -> share).
    digits: HashMap<String, Change<String>>,
    rings: HashMap<String, Change<f32>>,
    digit_values: HashMap<String, i32>,
    /// The sensors' widgets, one per taskbar that shows them: (taskbar, popup).
    sensor_strips: Vec<(HWND, HWND)>,
    /// Their places (registry key -> layout), read once.
    sensor_lays: RefCell<HashMap<String, Layout>>,
    /// The places of the devices that are away, per taskbar, and when they were read (`ghost_free_xs`).
    ghosts: RefCell<HashMap<isize, (Instant, Vec<i32>)>>,
    /// The device each of the other `sensor_strips` shows ("Each device as its own widget").
    device_strips: HashMap<isize, String>,
    split_devices: bool,
    /// The device that stays in the devices' widget then, remembered so that another one
    /// disconnecting does not make it (and the widget's place) change hands.
    split_home: Option<String>,
    /// Which sensor each of `sensor_strips` shows.
    sensor_kinds: HashMap<isize, drawn::Slot>,
    /// A single-item widget held with the left button: (strip, screen x of the press).
    pull: Option<(HWND, i32)>,
    /// The widgets moving along with the dragged one: (strip, px from its left edge).
    moving_mates: Vec<(HWND, i32)>,
    /// When the last step of the drag was taken.
    moved_at: Option<Instant>,
    /// While moving: every widget shown on that taskbar as it was before: (strip, left, width, layout).
    moving_from: Vec<(HWND, i32, i32, Layout)>,
    /// While moving: the left edge of the dragged widget (client x), where the mouse holds it. Its
    /// layout already says where it goes when let go.
    moving_x: i32,
    /// While moving: where it goes when let go, as of the last step.
    moving_slot: Option<i32>,
    /// The taskbar a widget is being moved on: the places there are its own until it is let go.
    moving_on: Option<HWND>,
    /// Devices no shown widget has: left out of the strip's list altogether.
    pool_hidden: HashSet<String>,
    app_icon: Option<HICON>,
    compact: bool,
    /// Version the setup just updated from (shown once in "Update finished").
    updated_from: Option<String>,
    /// Names chosen with "Rename device" (device key -> name).
    names: std::collections::HashMap<String, String>,
    /// Connections joined into one device (#644): secondary key -> key that keeps the readings.
    merged: std::collections::HashMap<String, String>,
    /// Same-named pair found in the latest read, waiting for the one-time offer on the UI thread.
    duplicate_prompt: Option<(String, String)>,
    /// The devices' own settings as last read, and whether a frame of a level on its way is being
    /// drawn: only those frames use them as kept (nothing changes a setting in between).
    dev_looks: HashMap<String, DevLook>,
    level_frame: bool,
    /// When each popup widget was last drawn again just in case (see place_widget).
    redrawn: HashMap<isize, Instant>,
    /// Widgets drawn in the ring style (narrower) because their own style has no room, each with
    /// the moment it became so.
    squeezed: RefCell<HashMap<isize, Instant>>,
    /// Widgets that just changed between the two: they pop in once drawn (WM_RESQUEEZE).
    resqueezed: RefCell<Vec<HWND>>,
    /// Sensor widgets whose place had no room: they stand by the clock instead of vanishing, until
    /// their place is changed.
    /// Widgets with no room where they were put, and how far they have fallen: 1 by the clock, 2 on
    /// the left, 3 by the icons, 4 into the notification area.
    fell_right: RefCell<HashMap<isize, u8>>,
    /// The widgets shown as notification-area icons now.
    sensor_tray: RefCell<HashSet<isize>>,
    /// Width a squeezed widget would have in the style the user chose.
    full_w: HashMap<isize, i32>,
    /// (strip's screen x, tries) to have a segmented taskbar take the strip in (#850).
    segment_tries: (i32, u32),
    /// The notification area's left edge and when it was last there (`hold_tray_edge`).
    tray_edge: RefCell<Option<(i32, Instant)>>,
    /// Keys of the devices with "Keep on the taskbar when disconnected".
    kept: HashSet<String>,
    /// Hours to keep the last known battery level of a sleeping/disconnected device (0 = driver default).
    keep_hours: u32,
    /// Keys of the devices with "Show on the taskbar" turned off.
    hidden: HashSet<String>,
    /// Notification latch and the devices waiting for the shared tray notification icon.
    low_battery: alerts::Notifications,
    low_queue: VecDeque<String>,
    full_alerts: alerts::FullAlerts,
    full_queue: VecDeque<String>,
    bedtime_alerts: alerts::BedtimeAlerts,
    notify_full: bool,
    vibrations: alerts::Vibrations,
    voice_alerts: alerts::VoiceAlerts,
    voice_enabled: bool,
    alerts_suspended: bool,
    poll_alerts_valid: bool,
    /// Icon of the low-battery notification while it is shown.
    notify_icon: Option<HICON>,
    notify_uid: u32,
    /// Registered message: a device was renamed.
    names_msg: u32,
    /// Device order chosen by the user (dragged on the strip, or "Move left / right").
    saved_order: Vec<String>,
    /// Key of the device being dragged along the strip (left button held).
    drag: Option<String>,
    /// While dragging: the mouse along the strip, and where in the device it was grabbed.
    drag_at: i32,
    grab: i32,
    /// The order changed since the last render: devices slide from where they were drawn (handed
    /// to every widget at its next render).
    reordered: bool,
    /// When each device was last written as seen, and when unseen devices were last forgotten.
    seen_saved: std::collections::HashMap<String, u64>,
    forgot_at: u64,
    /// Items appearing on or leaving the strip, and the items of the last render (with the
    /// device as it was, so one that left can still pop out).
    presence: std::collections::HashMap<String, Presence>,
    shown: Vec<(String, Option<DeviceStatus>)>,
}

/// A device's own settings that drawing it needs (each a registry read).
#[derive(Clone)]
struct DevLook {
    threshold: i32,
    red_icon: bool,
    glow: bool,
    color: settings::IconColor,
    icon: Option<String>,
    buds: settings::BudsStyle,
}

/// One taskbar's widget: what it shows, where its devices are, and how they move. Every taskbar's
/// widget is rendered on its own, for that taskbar's DPI, height and orientation (a copy of the
/// main one's pixels came out at the wrong scale on a monitor with other scaling).
#[derive(Default)]
struct View {
    items: Vec<Item>,
    ring_width: Option<i32>,
    /// The last render (premultiplied), and the same on the hover plate.
    px: Vec<u32>,
    lit: Vec<u32>,
    size: SIZE,
    /// Ranges of the devices along the strip (x, or y on a vertical taskbar): (from, to, device index).
    hits: Vec<(i32, i32, usize)>,
    /// Where each device starts along the strip in the last render: its place, and where it was
    /// drawn (moving devices are drawn away from their place).
    starts: HashMap<String, i32>,
    drawn_at: HashMap<String, f32>,
    /// Devices sliding to a new place: distance still to go when it started, and when.
    slides: HashMap<String, (f32, Instant)>,
    /// The order changed since this widget's last render.
    reordered: bool,
    /// Length of the strip in the last render (width, or height on a vertical taskbar).
    strip_len: i32,
    /// DPI scale and orientation it was rendered for.
    scale: f32,
    vertical: bool,
    /// Its own place and order ("Mirror other widgets" off); None: the main widget's.
    lay: Option<Layout>,
    /// A sensors' widget: its items appearing or leaving, and those of its last render (the
    /// devices' widgets share the app's).
    shown: Vec<(String, Option<DeviceStatus>)>,
    presence: HashMap<String, Presence>,
    /// It has nothing to show: it is on its way out or hidden, and takes no room from the others.
    gone: bool,
}

/// Where a widget sits on its taskbar and in which order it shows the devices.
#[derive(Clone, Default, PartialEq)]
struct Layout {
    side: u32,
    /// Gap left of the notification area (px at 100 %), with SIDE_RIGHT.
    offset: u32,
    /// Up / down shift (px at 100 %, + = down).
    offset_y: i32,
    /// SIDE_FREE: left edge (px at 100 %) from the taskbar's left end.
    free_x: i32,
    /// The sensors' widget, dropped next to the devices' one (DOCK_*): it moves along with it.
    dock: u32,
    /// Saved device order.
    order: Vec<String>,
    /// Its own look, used with "Mirror other widgets" off.
    look: Look,
}

/// What a widget shows and how: the settings each taskbar has for itself with "Mirror other
/// widgets" off.
#[derive(Clone, Default, PartialEq, Debug)]
struct Look {
    ring: bool,
    compact: bool,
    background: bool,
    badges: bool,
    charge_anim: bool,
    /// "Colour by level".
    level_colors: bool,
    percent_off: bool,
    ring_percent: bool,
    show_bar: bool,
    /// Devices and sensors with "Show on the taskbar" turned off.
    hidden: HashSet<String>,
}

/// The registry names of a look's switches.
const LOOK_VALUES: [&str; 9] =
    ["WidgetStyle", "CompactWidget", "WidgetBackground", "ConnectionIcons", "ChargingAnimation", "LevelColors", "HidePercent", "RingPercent", "ShowBar"];

impl Look {
    /// "Show battery percentage" as the style in use has it.
    fn percent(&self) -> bool {
        if self.ring { self.ring_percent } else { !self.percent_off }
    }

    fn switches(&self) -> [bool; 9] {
        [self.ring, self.compact, self.background, self.badges, self.charge_anim, self.level_colors, self.percent_off, self.ring_percent, self.show_bar]
    }

    fn from_switches([ring, compact, background, badges, charge_anim, level_colors, percent_off, ring_percent, show_bar]: [bool; 9], hidden: HashSet<String>) -> Look {
        Look { ring, compact, background, badges, charge_anim, level_colors, percent_off, ring_percent, show_bar, hidden }
    }
}

/// The look saved for a widget under `key`; what it has not saved is the main widget's (`base`).
fn load_look(key: &str, base: &Look) -> Look {
    let main = base.switches();
    let switches = std::array::from_fn(|i| batteryhub::util::reg_get_dword(key, LOOK_VALUES[i]).map_or(main[i], |v| v != 0));
    let mut hidden = base.hidden.clone();
    for (device, hide) in settings::hidden_overrides(key) {
        if hide {
            hidden.insert(device);
        } else {
            hidden.remove(&device);
        }
    }
    Look::from_switches(switches, hidden)
}

/// Saves a widget's own look. Every device hidden in it or in the main widget (`also`) gets its
/// own value, so a later change of the main widget leaves this one as it is.
fn save_look(key: &str, look: &Look, also: &HashSet<String>) {
    if let Some(k) = batteryhub::install::create(batteryhub::install::HKCU, key) {
        for (name, on) in LOOK_VALUES.iter().zip(look.switches()) {
            k.set_dword(name, on as u32);
        }
    }
    for device in look.hidden.union(also) {
        settings::set_hidden_override(key, device, look.hidden.contains(device));
    }
}

/// Registry key of the widget on the monitor of taskbar `bar` (its own layout).
fn widget_key(bar: HWND) -> String {
    format!("{SETTINGS_KEY}\\Widgets\\{}", monitor_id(bar).replace(['\\', '/'], "#"))
}

/// The own layout saved for the widget on `bar`'s monitor, if there is one; `base` is the main
/// widget's look.
fn load_layout(bar: HWND, base: &Look) -> Option<Layout> {
    load_layout_at(&widget_key(bar), base)
}

/// The add-on that keeps where the widget saved under `key` is (one of its widgets), and the
/// widget's path.
fn place_owner(key: &str) -> Option<(String, &str)> {
    let path = key.strip_prefix(SETTINGS_KEY)?.trim_start_matches('\\');
    let (_, name) = path.rsplit_once("\\Sensors\\").or_else(|| path.strip_prefix("Sensors\\").map(|n| ("", n)))?;
    Some((batteryhub::addons::store::owner_of(name)?, path))
}

/// A number of a widget's place: from the add-on's file for an add-on's widget, else (and before
/// the add-on has it) from BatteryHub's settings.
fn place_value(key: &str, name: &str) -> Option<u32> {
    use batteryhub::addons::store;
    place_owner(key).and_then(|(id, path)| store::get(&id, &store::place_key(path, name))).and_then(|v| v.parse().ok()).or_else(|| batteryhub::util::reg_get_dword(key, name))
}

/// The place and order saved under the registry key `key`.
fn load_layout_at(key: &str, base: &Look) -> Option<Layout> {
    let side = place_value(key, "WidgetLeft")?;
    Some(Layout {
        side,
        offset: place_value(key, "TaskbarOffset").unwrap_or(0),
        offset_y: place_value(key, "TaskbarOffsetY").unwrap_or(0) as i32,
        free_x: place_value(key, "WidgetFreeX").unwrap_or(0) as i32,
        dock: place_value(key, "WidgetDock").unwrap_or(0),
        order: settings::order(key),
        look: load_look(key, base),
    })
}

fn save_layout(key: &str, lay: &Layout) {
    // An add-on's widget: the add-on keeps where it is.
    if let Some((id, path)) = place_owner(key) {
        use batteryhub::addons::store;
        let values = [("WidgetLeft", lay.side), ("TaskbarOffset", lay.offset), ("TaskbarOffsetY", lay.offset_y as u32), ("WidgetFreeX", lay.free_x as u32), ("WidgetDock", lay.dock)];
        if values.iter().all(|(name, v)| store::set_number(&id, &store::place_key(path, name), *v)) {
            return;
        }
    }
    if let Some(k) = batteryhub::install::create(batteryhub::install::HKCU, key) {
        k.set_dword("WidgetLeft", lay.side);
        k.set_dword("TaskbarOffset", lay.offset);
        k.set_dword("TaskbarOffsetY", lay.offset_y as u32);
        k.set_dword("WidgetFreeX", lay.free_x as u32);
        k.set_dword("WidgetDock", lay.dock);
    }
}

/// Windows 11 taskbar icons are centred (Settings > Personalization > Taskbar > Taskbar
/// behaviors > Taskbar alignment; centred unless set to left).
fn taskbar_centred() -> bool {
    thread_local!(static SEEN: LastSeen = const { Cell::new(None) });
    recently(&SEEN, || batteryhub::util::reg_get_dword(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced", "TaskbarAl").is_none_or(|v| v != 0))
}

/// A taskbar setting and when it was read.
type LastSeen = Cell<Option<(Instant, bool)>>;
/// Shorter than the placement tick, so every tick reads anew.
const SEEN_FRESH: std::time::Duration = std::time::Duration::from_millis(900);

/// The placement tick asks for the taskbar's settings several times over (a registry read, or a
/// question to Explorer): read once, then answered from `cell` for SEEN_FRESH.
fn recently(cell: &'static std::thread::LocalKey<LastSeen>, read: impl FnOnce() -> bool) -> bool {
    if let Some((at, value)) = cell.get()
        && at.elapsed() < SEEN_FRESH
    {
        return value;
    }
    let value = read();
    cell.set(Some((Instant::now(), value)));
    value
}

/// Start of the charging animation's clock.
struct ChargeClock(Instant);

impl Default for ChargeClock {
    fn default() -> Self {
        ChargeClock(Instant::now())
    }
}

impl std::ops::Deref for ChargeClock {
    type Target = Instant;
    fn deref(&self) -> &Instant {
        &self.0
    }
}

/// What a widget is rendered for: its taskbar's DPI scale, orientation, and height (horizontal)
/// or width (vertical).
#[derive(Clone, Copy)]
struct Target {
    s: f32,
    vertical: bool,
    extent: i32,
    /// Up / down shift drawn now (px at 100 %).
    shift_y: f32,
}

/// The render `px` on the taskbar's hover plate: a rounded, slightly lighter (dark taskbar) or
/// darker (light taskbar) rectangle behind the content, like the taskbar's own buttons.
fn lit_pixels(view: &View, item: Option<usize>, light: bool) -> Vec<u32> {
    let Some(&(start, end, _)) = view.hits.iter().find(|h| Some(h.2) == item) else { return Vec::new() };
    let stride = view.size.cx;
    let limit = if view.vertical { view.size.cy } else { stride };
    let start = start.clamp(0, limit);
    let extent = end.clamp(start, limit) - start;
    if extent == 0 { return Vec::new() }
    let (w, h) = if view.vertical { (stride, extent) } else { (extent, view.size.cy) };
    if w <= 0 || h <= 0 { return Vec::new() }
    let s = view.scale;
    let mut plate = Canvas { w, h, px: vec![0; (w * h).max(0) as usize] };
    let (color, alpha) = if light { (rgb(0, 0, 0), 14) } else { (rgb(255, 255, 255), 21) };
    plate.round_rect((4.0 * s).round() as i32, (4.0 * s).round() as i32, color, alpha);
    let mut pixels = view.px.clone();
    for (y, row) in plate.px.chunks_exact(w as usize).enumerate() {
        let offset = if view.vertical { (start as usize + y) * stride as usize } else { y * stride as usize + start as usize };
        for (dest, &p) in pixels[offset..offset + row.len()].iter_mut().zip(row) {
            let c = *dest;
            // Content over the plate, both premultiplied.
            let inv = 255 - (c >> 24);
            let ch = |sh: u32| (((c >> sh) & 0xFF) + ((p >> sh) & 0xFF) * inv / 255).min(255);
            *dest = ch(24) << 24 | ch(16) << 16 | ch(8) << 8 | ch(0);
        }
    }
    pixels
}

thread_local! {
    static APP: RefCell<App> = RefCell::new(App::default());
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().map(|mut a| f(&mut a)))
}

/// The time picked on the card's chart for a mouse at `t`: the nearest whole hour (local time)
/// within 12 hours of now, or now itself.
fn snap_hour(t: f64, now: u64) -> u64 {
    let l = batteryhub::dashboard::local(now);
    let base = now - (l.minute as u64 * 60 + l.second as u64);
    let (lo, hi) = (now.saturating_sub(12 * 3600), now + 12 * 3600);
    (-13i64..=13)
        .map(|k| (base as i64 + k * 3600) as u64)
        .filter(|h| (lo..=hi).contains(h))
        .chain(std::iter::once(now))
        .min_by(|a, b| (*a as f64 - t).abs().total_cmp(&(*b as f64 - t).abs()))
        .unwrap_or(now)
}

/// The time picked on the card's chart for a mouse at `t`: the nearest whole minute within 12
/// hours of `now`.
fn snap_minute(t: f64, now: u64) -> u64 {
    let minute = (t / 60.0).round() as u64 * 60;
    minute.clamp(now.saturating_sub(12 * 3600), now + 12 * 3600)
}

/// A change of level for the card: "−2%", "+5%", "−0.4%" (tenths below 1 %, with the language's
/// decimal separator), "±0%".
fn fmt_change(d: f64) -> String {
    let a = d.abs();
    if a < 0.05 {
        return "±0%".into(); // rounds to 0.0
    }
    let num = if a < 0.95 { batteryhub::i18n::decimal(a, 1) } else { format!("{a:.0}") };
    if d < 0.0 { format!("−{num}%") } else { format!("+{num}%") }
}

// ---- drawing -----------------------------------------------------------------------------------

/// Premultiplied BGRA canvas.
struct Canvas {
    w: i32,
    h: i32,
    px: Vec<u32>,
}

impl Canvas {
    /// Filled rounded rectangle [x0, x1) x [y0, y1) with anti-aliased corners.
    #[allow(clippy::too_many_arguments)]
    fn fill_rrect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, radius: i32, c: COLORREF, a: u32) {
        let r = radius.max(0).min((x1 - x0) / 2).min((y1 - y0) / 2);
        for y in y0..y1 {
            let edge_y = (y - y0).min(y1 - 1 - y);
            for x in x0..x1 {
                let edge_x = (x - x0).min(x1 - 1 - x);
                let coverage = rounded_corner_coverage(edge_x, edge_y, r);
                self.blend(x, y, c, a * coverage / 256);
            }
        }
    }

    /// Text mask at (x, y).
    fn draw(&mut self, m: &Mask, x: i32, y: i32, c: COLORREF, alpha: u32) {
        for yy in 0..m.h {
            for xx in 0..m.w {
                let a = m.a[(yy * m.w + xx) as usize] as u32 * alpha / 255;
                self.blend(x + xx, y + yy, c, a);
            }
        }
    }

    /// Fills the canvas with a rounded rectangle, `inset` from the top and bottom edge.
    fn round_rect(&mut self, inset: i32, radius: i32, c: COLORREF, a: u32) {
        let (w, h, r) = (self.w, self.h, radius.max(1));
        for y in inset..h - inset {
            for x in 0..w {
                let dx = if x < r {
                    r - x
                } else if x >= w - r {
                    x - (w - r - 1)
                } else {
                    0
                };
                let dy = if y < inset + r {
                    inset + r - y
                } else if y >= h - inset - r {
                    y - (h - inset - r - 1)
                } else {
                    0
                };
                if dx * dx + dy * dy <= r * r {
                    self.blend(x, y, c, a);
                }
            }
        }
    }

    /// Draws a user's full-colour icon: premultiplied ARGB pixels, source-over with `alpha`.
    fn draw_rgba(&mut self, px: &[u32], w: i32, x: i32, y: i32, alpha: u32) {
        if w <= 0 || alpha == 0 {
            return;
        }
        let h = (px.len() / w as usize) as i32;
        for yy in 0..h {
            for xx in 0..w {
                let s = px[(yy * w + xx) as usize];
                let sa = ((s >> 24) & 0xFF) * alpha / 255;
                if sa == 0 {
                    continue;
                }
                let (dx, dy) = (x + xx, y + yy);
                if dx < 0 || dy < 0 || dx >= self.w || dy >= self.h {
                    continue;
                }
                let d = &mut self.px[(dy * self.w + dx) as usize];
                let inv = 255 - sa;
                let ch = |shift: u32| ((s >> shift) & 0xFF) as u32 * alpha / 255;
                let (r, g, b) = (
                    ch(16) + ((*d >> 16) & 0xFF) * inv / 255,
                    ch(8) + ((*d >> 8) & 0xFF) * inv / 255,
                    ch(0) + (*d & 0xFF) * inv / 255,
                );
                let na = sa + ((*d >> 24) & 0xFF) * inv / 255;
                *d = na << 24 | r << 16 | g << 8 | b;
            }
        }
    }

    fn blend(&mut self, x: i32, y: i32, c: COLORREF, a: u32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || a == 0 {
            return;
        }
        let (r, g, b) = split(c);
        let d = &mut self.px[(y * self.w + x) as usize];
        let inv = 255 - a;
        let ch = |src: u8, shift: u32| ((src as u32 * a + ((*d >> shift) & 0xFF) * inv) / 255) & 0xFF;
        let na = (a + ((*d >> 24) & 0xFF) * inv / 255).min(255);
        *d = na << 24 | ch(r, 16) << 16 | ch(g, 8) << 8 | ch(b, 0);
    }
}

/// The bitmap a window's pixels go to the screen through, kept between frames.
struct Blit {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Blit {
    unsafe fn new(screen: HDC, w: i32, h: i32) -> Option<Self> {
        unsafe {
            let dc = CreateCompatibleDC(Some(screen));
            let bmi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            Some(Self { dc, bmp, old: SelectObject(dc, HGDIOBJ(bmp.0)), bits: bits.cast(), w, h })
        }
    }
}

impl Drop for Blit {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bmp.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

thread_local! {
    /// One for each window drawn lately, the newest last, with the opacity and place it was sent at: its bits
    /// are what the window shows.
    static SURFACES: RefCell<Vec<(isize, u8, Option<POINT>, Blit)>> = const { RefCell::new(Vec::new()) };
    /// Pictures of past frames, for the next ones: a new big block costs a page fault per 4 KB.
    static SPARE: RefCell<Vec<Vec<u32>>> = const { RefCell::new(Vec::new()) };
}

/// The part of a picture `w` px wide that differs between `old` and `new`; None: nothing does.
fn changed_part(old: &[u32], new: &[u32], w: usize) -> Option<RECT> {
    let rows = || old.chunks_exact(w).zip(new.chunks_exact(w));
    let top = rows().position(|(a, b)| a != b)?;
    let bottom = rows().rposition(|(a, b)| a != b)? + 1;
    let (mut left, mut right) = (w, 0);
    for (a, b) in rows().take(bottom).skip(top) {
        left = a[..left].iter().zip(b).position(|(a, b)| a != b).unwrap_or(left);
        right += a[right..].iter().zip(&b[right..]).rposition(|(a, b)| a != b).map_or(0, |i| i + 1);
    }
    Some(RECT { left: left as i32, top: top as i32, right: right as i32, bottom: bottom as i32 })
}

/// The block given back before that fits `n` pixels best, or a new one.
fn spare(n: usize) -> Vec<u32> {
    let best = |all: &mut Vec<Vec<u32>>| {
        let fit = all.iter().enumerate().filter(|(_, v)| (n..=n * 2).contains(&v.capacity())).min_by_key(|(_, v)| v.capacity())?.0;
        Some(all.swap_remove(fit))
    };
    SPARE.with_borrow_mut(best).unwrap_or_else(|| Vec::with_capacity(n))
}

/// `n` pixels of 0, in a block given back before if one fits.
fn blank(n: usize) -> Vec<u32> {
    let mut v = spare(n);
    v.clear();
    v.resize(n, 0);
    v
}

/// A copy of `px`, as `blank`.
fn copy_of(px: &[u32]) -> Vec<u32> {
    let mut v = spare(px.len());
    v.clear();
    v.extend_from_slice(px);
    v
}

/// A picture that is not needed any more.
fn give_back(v: Vec<u32>) {
    if float::animating() && v.capacity() >= 4096 {
        SPARE.with_borrow_mut(|all| {
            // As many as one frame takes; more would only lie there.
            if all.len() >= 6 {
                all.remove(0);
            }
            all.push(v);
        });
    }
}

/// Ink coverage of `text`, cropped to the drawn pixels. Same technique as the original widget:
/// ClearType text, white on black (black on white for a light taskbar), coverage = RGB average.
#[derive(Clone)]
struct Mask {
    w: i32,
    h: i32,
    a: Vec<u8>,
}

/// Reserve the width of the digits currently displayed, and of two where there is one: the widgets
/// beside it do not move each time a load goes from 9 % to 10 %. The text stays against the icon.
fn sensor_mask(m: Mask, label: &str, font: HFONT, light: bool) -> Mask {
    let mut sample: String = label.chars().map(|c| if c.is_ascii_digit() { '8' } else { c }).collect();
    if sample.matches('8').count() == 1 {
        sample = sample.replace('8', "88");
    }
    let template = mask(&sample, font, light);
    let (w, h) = (m.w.max(template.w), m.h.max(template.h));
    if (w, h) == (m.w, m.h) {
        return m;
    }
    let mut a = vec![0; (w * h) as usize];
    let y = (h - m.h) / 2;
    for row in 0..m.h {
        let from = (row * m.w) as usize;
        let to = ((y + row) * w) as usize;
        a[to..to + m.w as usize].copy_from_slice(&m.a[from..from + m.w as usize]);
    }
    Mask { w, h, a }
}

/// A level's text on its way to a new one, `p` (0 to 1) of the way: the columns that change slide
/// out (up when the value went up) while the new ones come in from the other side; the rest stays.
/// Both are aligned on their right end, where the "%" is; a column that only one of them has slides too.
fn slide_mask(old: &Mask, new: &Mask, up: bool, p: f32) -> Mask {
    // As wide as the wider of the two, so that a digit that goes (the 1 of 100 %) slides out with
    // the rest instead of vanishing at the first frame and leaving "00" to roll into "99".
    let (w, h) = (new.w.max(old.w), new.h);
    let at = |m: &Mask, x: i32, y: i32| {
        let x = x - (w - m.w);
        if (0..m.w).contains(&x) && (0..m.h).contains(&y) { m.a[(y * m.w + x) as usize] } else { 0 }
    };
    let p = p.clamp(0.0, 1.0);
    let gone = (p * h as f32).round() as i32;
    let dir = if up { 1 } else { -1 };
    let mut a = vec![0u8; (w * h).max(0) as usize];
    for x in 0..w {
        let same = (0..h).all(|y| at(old, x, y) == at(new, x, y));
        for y in 0..h {
            a[(y * w + x) as usize] = if same {
                at(new, x, y)
            } else {
                let out = at(old, x, y + dir * gone) as f32 * (1.0 - p);
                let in_ = at(new, x, y - dir * (h - gone)) as f32 * p;
                (out + in_).round().min(255.0) as u8
            };
        }
    }
    // The width eases from the old to the new one, so what stands beside the text does not jump by a
    // digit when the animation ends; the digit that goes (or comes) is cut off as it does.
    let eased = p * p * (3.0 - 2.0 * p);
    let now = (old.w as f32 + (new.w - old.w) as f32 * eased).round() as i32;
    let cut = (w - now).clamp(0, w - 1);
    if cut == 0 {
        return Mask { w, h, a };
    }
    let keep = w - cut;
    let trimmed = (0..h).flat_map(|y| (cut..w).map(move |x| (x, y))).map(|(x, y)| a[(y * w + x) as usize]).collect();
    Mask { w: keep, h, a: trimmed }
}

thread_local! {
    /// Drawn texts and sensor icons by (font, dark, text), and their size in bytes: an animation
    /// draws the same ones frame after frame. Emptied when fonts are deleted (Windows hands their
    /// handles out again) and when full.
    static MASKS: RefCell<(HashMap<(isize, bool, String), Mask>, usize)> = RefCell::default();
}

const MASK_CACHE_BYTES: usize = 64 * 1024;

fn cached_mask(key: (isize, bool, String), draw: impl FnOnce() -> Mask) -> Mask {
    if let Some(m) = MASKS.with(|c| c.borrow().0.get(&key).cloned()) {
        return m;
    }
    let m = draw();
    // Large ones (the card's big texts) are drawn rarely: not kept.
    if !m.a.is_empty() && m.a.len() <= MASK_CACHE_BYTES / 16 {
        MASKS.with(|c| {
            let c = &mut *c.borrow_mut();
            if c.1 + m.a.len() > MASK_CACHE_BYTES {
                *c = Default::default();
            }
            c.1 += m.a.len();
            c.0.insert(key, m.clone());
        });
    }
    m
}

fn forget_masks() {
    // Not there any more while the thread ends.
    let _ = MASKS.try_with(|c| *c.borrow_mut() = Default::default());
}

/// `text` in `font` as coverage values.
fn mask(text: &str, font: HFONT, dark_on_light: bool) -> Mask {
    cached_mask((font.0 as isize, dark_on_light, text.into()), || draw_mask(text, font, dark_on_light, false))
}

/// `text` as coverage values cut to its width but as tall as the font's line, so that texts of one
/// font share their baseline (the cards line up texts of different fonts by it).
fn line_mask(text: &str, font: HFONT, dark_on_light: bool) -> Mask {
    cached_mask((font.0 as isize, dark_on_light, format!("\u{1}{text}")), || draw_mask(text, font, dark_on_light, true))
}

fn draw_mask(text: &str, font: HFONT, dark_on_light: bool, whole_line: bool) -> Mask {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let old_f = SelectObject(dc, HGDIOBJ(font.0));
        let wtext: Vec<u16> = text.encode_utf16().collect();
        let mut sz = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &wtext, &mut sz);
        let (w, h) = (sz.cx + 8, sz.cy + 8);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let mut out = Mask { w: 0, h: 0, a: Vec::new() };
        if let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            let old_b = SelectObject(dc, HGDIOBJ(bmp.0));
            let px = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
            px.fill(if dark_on_light { 0xFFFF_FFFF } else { 0 });
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, if dark_on_light { rgb(0, 0, 0) } else { rgb(255, 255, 255) });
            let _ = TextOutW(dc, 4, 4, &wtext);
            let _ = GdiFlush();
            let cover = |v: u32| -> u8 {
                let c = ((v & 0xFF) + ((v >> 8) & 0xFF) + ((v >> 16) & 0xFF)) / 3;
                (if dark_on_light { 255 - c } else { c }) as u8
            };
            let (mut x0, mut y0, mut x1, mut y1) = (w, h, -1, -1);
            for y in 0..h {
                for x in 0..w {
                    if cover(px[(y * w + x) as usize]) != 0 {
                        x0 = x0.min(x);
                        x1 = x1.max(x);
                        y0 = y0.min(y);
                        y1 = y1.max(y);
                    }
                }
            }
            if whole_line {
                // The line's own height from its top, whatever the ink reaches.
                (y0, y1) = (4, (4 + sz.cy - 1).max(y1));
                if x1 < 0 {
                    out.h = sz.cy;
                }
            }
            if x1 >= 0 {
                out.w = x1 - x0 + 1;
                out.h = y1 - y0 + 1;
                out.a = Vec::with_capacity((out.w * out.h) as usize);
                for y in 0..out.h {
                    for x in 0..out.w {
                        out.a.push(cover(px[((y0 + y) * w + x0 + x) as usize]));
                    }
                }
            }
            SelectObject(dc, old_b);
            let _ = DeleteObject(HGDIOBJ(bmp.0));
        }
        SelectObject(dc, old_f);
        let _ = DeleteDC(dc);
        out
    }
}

/// Creates a ClearType font, falling back when the preferred face is not installed (GDI would
/// otherwise silently substitute another face).
fn make_font(px: i32, weight: i32, face: &str, fallback: &str, fallback_px: i32) -> HFONT {
    for (f, size) in [(face, px), (fallback, if fallback_px > 0 { fallback_px } else { px })] {
        unsafe {
            let h = CreateFontW(
                -size,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                &windows::core::HSTRING::from(f),
            );
            if f == fallback {
                return h;
            }
            let dc = CreateCompatibleDC(None);
            let o = SelectObject(dc, HGDIOBJ(h.0));
            let mut got = [0u16; 64];
            GetTextFaceW(dc, Some(&mut got));
            SelectObject(dc, o);
            let _ = DeleteDC(dc);
            if batteryhub::util::from_wide(&got).eq_ignore_ascii_case(f) {
                return h;
            }
            let _ = DeleteObject(HGDIOBJ(h.0));
        }
    }
    unreachable!()
}

/// Earbuds icon (drawn, no font has one): two buds outlined, `h` px tall. A bud that is not
/// reported (in its case, or off) is grey, like a sleeping device.
fn buds_mask(h: i32, left_on: bool, right_on: bool) -> Mask {
    let n = h.max(8);
    Mask { w: n, h: n, a: batteryhub::gui::earbuds_icon(n, left_on, right_on) }
}

/// A premultiplied BGRA image (w x h) scaled by `k` around its centre, box-blurred with radius
/// `blur` (twice, close to a Gaussian) and faded to `fade`: one frame of a copy popping in.
fn pop_pixels(src: &[u32], w: usize, h: usize, k: f32, blur: usize, fade: f32) -> Vec<u32> {
    pop_pixels_by(src, w, h, (k, k), blur, fade)
}

/// pop_pixels with a scale of its own for each direction.
fn pop_pixels_by(src: &[u32], w: usize, h: usize, (kx, ky): (f32, f32), blur: usize, fade: f32) -> Vec<u32> {
    if src.len() != w * h || w == 0 || h == 0 {
        return copy_of(src);
    }
    // Every frame of a moving widget goes through here: whole numbers, and nothing done that
    // changes nothing (it took most of a 15 ms frame in floats).
    let f = (fade.clamp(0.0, 1.0) * 256.0).round() as u32;
    let scaled = (kx - 1.0).abs().max((ky - 1.0).abs()) > 0.0005;
    let mut out: Vec<u32> = if !scaled {
        copy_of(src)
    } else {
        // Where each column and row comes from, and how far between two pixels (0..256).
        let from = |n: usize, k: f32| -> Vec<(i32, u32)> {
            let c = n as f32 / 2.0;
            (0..n)
                .map(|i| {
                    let v = c + (i as f32 + 0.5 - c) / k - 0.5;
                    (v.floor() as i32, ((v - v.floor()) * 256.0) as u32)
                })
                .collect()
        };
        let (xs, ys) = (from(w, kx), from(h, ky));
        // One empty pixel on each side stands for all that lies outside.
        let place = |x: i32| (x + 1).clamp(0, w as i32 + 1) as usize;
        let xs: Vec<(usize, usize, u32)> = xs.iter().map(|&(x, e)| (place(x), place(x + 1), e)).collect();
        let empty = vec![0u32; w];
        let line = |y: i32| if y < 0 || y >= h as i32 { &empty[..] } else { &src[y as usize * w..][..w] };
        let mut row = vec![0u32; w + 2];
        let mut out = blank(w * h);
        for (to, &(y, e)) in out.chunks_exact_mut(w).zip(&ys) {
            for ((v, a), b) in row[1..=w].iter_mut().zip(line(y)).zip(line(y + 1)) {
                *v = float::mix(*a, *b, e);
            }
            for (p, &(a, b, e)) in to.iter_mut().zip(&xs) {
                *p = float::mix(row[a], row[b], e);
            }
        }
        out
    };
    if blur > 0 {
        // A box blur twice each way, each pass a running sum: as quick for a big radius as a small.
        // The four channels are summed side by side in one number, 16 bits each.
        let r = blur.min(128);
        let share = 65536 / (2 * r as u32 + 1) + 1;
        let wide = |v: u32| (v & 0x00FF_00FF) as u64 | ((v >> 8 & 0x00FF_00FF) as u64) << 32;
        let mean = |sum: u64| {
            let ch = |at: u32| ((sum >> at) as u32 & 0xFFFF) * share >> 16;
            ch(0) | ch(32) << 8 | ch(16) << 16 | ch(48) << 24
        };
        let mut was = vec![0u32; w];
        for line in out.chunks_exact_mut(w).filter(|l| l.iter().any(|&p| p != 0)) {
            for _ in 0..2 {
                was.copy_from_slice(line);
                let mut sum: u64 = was.iter().take(r + 1).map(|&v| wide(v)).sum();
                for (i, p) in line.iter_mut().enumerate() {
                    *p = mean(sum);
                    sum += was.get(i + r + 1).map_or(0, |&v| wide(v));
                    sum -= i.checked_sub(r).map_or(0, |i| wide(was[i]));
                }
            }
        }
        // Down the columns, all of them at once, line by line.
        let mut before = copy_of(&out);
        for turn in 0..2 {
            if turn > 0 {
                before.copy_from_slice(&out);
            }
            let mut sums = vec![0u64; w];
            for line in before.chunks_exact(w).take(r + 1) {
                sums.iter_mut().zip(line).for_each(|(s, &v)| *s += wide(v));
            }
            for (y, line) in out.chunks_exact_mut(w).enumerate() {
                line.iter_mut().zip(&sums).for_each(|(p, &s)| *p = mean(s));
                if y + r + 1 < h {
                    sums.iter_mut().zip(&before[(y + r + 1) * w..]).for_each(|(s, &v)| *s += wide(v));
                }
                if y >= r {
                    sums.iter_mut().zip(&before[(y - r) * w..]).for_each(|(s, &v)| *s -= wide(v));
                }
            }
        }
        give_back(before);
    }
    if f < 256 {
        for p in &mut out {
            *p = float::mix(0, *p, f);
        }
    }
    out
}

/// `top` over `bottom` with `gap` px between, both centred.
fn stack_masks(top: &Mask, bottom: &Mask, gap: i32) -> Mask {
    let w = top.w.max(bottom.w);
    let h = top.h + gap + bottom.h;
    let mut a = vec![0u8; (w * h) as usize];
    for (m, y0) in [(top, 0), (bottom, top.h + gap)] {
        let x0 = (w - m.w) / 2;
        for y in 0..m.h {
            let src = &m.a[(y * m.w) as usize..((y + 1) * m.w) as usize];
            let at = ((y0 + y) * w + x0) as usize;
            a[at..at + m.w as usize].copy_from_slice(src);
        }
    }
    Mask { w, h, a }
}

/// Bilinear scaling of a mask by `k`.
fn scale_mask(m: &Mask, k: f32) -> Mask {
    let w = ((m.w as f32 * k).round() as i32).max(1);
    let h = ((m.h as f32 * k).round() as i32).max(1);
    let at = |x: i32, y: i32| if x < 0 || y < 0 || x >= m.w || y >= m.h { 0.0 } else { m.a[(y * m.w + x) as usize] as f32 };
    let mut a = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        let sy = (y as f32 + 0.5) / k - 0.5;
        let (y0, fy) = (sy.floor() as i32, sy - sy.floor());
        for x in 0..w {
            let sx = (x as f32 + 0.5) / k - 0.5;
            let (x0, fx) = (sx.floor() as i32, sx - sx.floor());
            let top = at(x0, y0) * (1.0 - fx) + at(x0 + 1, y0) * fx;
            let bottom = at(x0, y0 + 1) * (1.0 - fx) + at(x0 + 1, y0 + 1) * fx;
            a.push((top * (1.0 - fy) + bottom * fy).round().clamp(0.0, 255.0) as u8);
        }
    }
    Mask { w, h, a }
}

/// A solid lightning bolt. The font glyph is only an outline and all but disappears at the size
/// of a taskbar badge, so the shape is drawn from a polygon instead (3x3 subsamples per pixel).
fn bolt_mask(size: i32) -> Mask {
    let n = size.max(1);
    let pts: [(f32, f32); 7] = [(0.58, 0.0), (0.08, 0.56), (0.44, 0.56), (0.22, 1.0), (0.96, 0.40), (0.58, 0.40), (0.82, 0.0)];
    let inside = |px: f32, py: f32| {
        let mut hit = false;
        let mut j = pts.len() - 1;
        for i in 0..pts.len() {
            let ((xi, yi), (xj, yj)) = (pts[i], pts[j]);
            if (yi > py) != (yj > py) {
                let at = (xj - xi) * (py - yi) / (yj - yi) + xi;
                if px < at {
                    hit = !hit;
                }
            }
            j = i;
        }
        hit
    };
    let mut a = vec![0u8; (n * n) as usize];
    for y in 0..n {
        for x in 0..n {
            let mut hits = 0u32;
            for sy in 0..3 {
                for sx in 0..3 {
                    let px = (x as f32 + (sx as f32 + 0.5) / 3.0) / n as f32;
                    let py = (y as f32 + (sy as f32 + 0.5) / 3.0) / n as f32;
                    if inside(px, py) {
                        hits += 1;
                    }
                }
            }
            a[(y * n + x) as usize] = (hits * 255 / 9) as u8;
        }
    }
    Mask { w: n, h: n, a }
}

/// Draws a piece of an item popping in (`p` 0 to 1) or out (1 to 0): it grows from half its size
/// around the item's centre `c` with a small overshoot, fades in, and is blurred while it moves
/// (strongest at the start), like the strip's other motion.
#[allow(clippy::too_many_arguments)]
fn draw_popping(cv: &mut Canvas, m: &Mask, at: (i32, i32), c: (f32, f32), p: f32, s: f32, color: COLORREF, alpha: u32) {
    if p <= 0.0 {
        return;
    }
    let (c1, c3) = (1.70158f32, 2.70158f32);
    let back = 1.0 + c3 * (p - 1.0).powi(3) + c1 * (p - 1.0).powi(2);
    let k = (0.5 + 0.5 * back).max(0.05);
    let sm = scale_mask(m, k);
    let blur = ((1.0 - p) * (1.0 - p) * 4.0 * s).round() as i32;
    let sm = if blur > 0 { blur_mask(&blur_mask(&sm, blur, true), blur, false) } else { sm };
    // Where the piece's centre goes, scaled towards the item's centre.
    let (mx, my) = (at.0 as f32 + m.w as f32 / 2.0, at.1 as f32 + m.h as f32 / 2.0);
    let (nx, ny) = (c.0 + (mx - c.0) * k, c.1 + (my - c.1) * k);
    let fade = p * p * (3.0 - 2.0 * p);
    cv.draw(&sm, (nx - sm.w as f32 / 2.0).round() as i32, (ny - sm.h as f32 / 2.0).round() as i32, color, (alpha as f32 * fade).round() as u32);
}

/// Box blur (twice, close to a Gaussian) of a mask along x or y; the result is 2 * r larger on
/// that axis.
fn blur_mask(m: &Mask, r: i32, horizontal: bool) -> Mask {
    let (w, h) = if horizontal { (m.w + 2 * r, m.h) } else { (m.w, m.h + 2 * r) };
    let mut a = vec![0u32; (w * h) as usize];
    for y in 0..m.h {
        for x in 0..m.w {
            let (tx, ty) = if horizontal { (x + r, y) } else { (x, y + r) };
            a[(ty * w + tx) as usize] = m.a[(y * m.w + x) as usize] as u32;
        }
    }
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    let at = |line: i32, i: i32| if horizontal { (line * w + i) as usize } else { (i * w + line) as usize };
    let mut tmp = vec![0u32; len as usize];
    for _ in 0..2 {
        for line in 0..lines {
            for i in 0..len {
                tmp[i as usize] = a[at(line, i)];
            }
            for i in 0..len {
                let (lo, hi) = ((i - r).max(0), (i + r).min(len - 1));
                let sum: u32 = (lo..=hi).map(|j| tmp[j as usize]).sum();
                a[at(line, i)] = sum / (2 * r + 1) as u32;
            }
        }
    }
    Mask { w, h, a: a.into_iter().map(|v| v.min(255) as u8).collect() }
}

/// Segoe Fluent Icons glyphs used for the small connection icons (E702 is the Bluetooth logo;
/// E71E would show a magnifying glass).
const GLYPH_WIFI: char = '\u{E701}';
const GLYPH_BLUETOOTH: char = '\u{E702}';
const GLYPH_USB: char = '\u{E88E}';
const GLYPH_HID: char = '\u{E772}';

/// Which single icon stands for the link. LIGHTSPEED is a Logitech transport rather than a Windows
/// connection: it gets the Wi-Fi icon with a small bolt on it. Cable and Bluetooth still win when
/// that is how the device is actually read.
fn connection_badge(via: &str, name: &str, vid: Option<u16>) -> Option<(char, bool)> {
    let v = via.to_ascii_lowercase();
    let n = name.to_ascii_lowercase();
    let icon = if v.contains("bluetooth") {
        (GLYPH_BLUETOOTH, false)
    } else if v.contains("wi-fi") || v.contains("wifi") {
        (GLYPH_WIFI, false)
    } else if v.contains("usb") {
        (GLYPH_USB, false)
    } else if v.contains("hid") {
        (GLYPH_HID, false)
    } else if n.contains("lightspeed") || v.contains("logitech") || vid == Some(0x046D) {
        (GLYPH_WIFI, true)
    } else if v.contains("2.4") {
        (GLYPH_WIFI, false)
    } else {
        return None;
    };
    Some(icon)
}

/// `top` over `base` at `(x, y)`, taking the stronger alpha of the two.
fn overlay_mask(base: &Mask, top: &Mask, x: i32, y: i32) -> Mask {
    let mut a = base.a.clone();
    for yy in 0..top.h {
        for xx in 0..top.w {
            let (tx, ty) = (x + xx, y + yy);
            if tx < 0 || ty < 0 || tx >= base.w || ty >= base.h {
                continue;
            }
            let i = (ty * base.w + tx) as usize;
            a[i] = a[i].max(top.a[(yy * top.w + xx) as usize]);
        }
    }
    Mask { w: base.w, h: base.h, a }
}

/// The mark of the connection a device is read by.
fn badge_mask(via: &str, name: &str, vid: Option<u16>, icon_font: HFONT, light: bool) -> Option<Mask> {
    let (glyph, bolt) = connection_badge(via, name, vid)?;
    let mut m = mask(&glyph.to_string(), icon_font, light);
    if bolt {
        // Dim the Wi-Fi arcs so the solid bolt is unmistakably the foreground mark.
        for a in &mut m.a {
            *a = (*a as f32 * 0.45).round() as u8;
        }
        let b = bolt_mask((m.h as f32 * 0.95).round() as i32);
        m = overlay_mask(&m, &b, (m.w - b.w) / 2, (m.h - b.h) / 2);
    }
    Some(m).filter(|m| m.a.iter().any(|&a| a > 0))
}

/// Opacity / pop of a badge `ms` after the toggle: eased, and mirrored when hiding.
fn badge_progress(ms: f32, showing: bool) -> f32 {
    let p = (ms / BADGE_MS).clamp(0.0, 1.0);
    let eased = p * p * (3.0 - 2.0 * p);
    if showing { eased } else { 1.0 - eased }
}

/// A device's own ICO / PNG on the strip (#476), in place of the built-in glyph.
fn custom_piece(dev: Option<usize>, path: Option<&str>, max: i32, color: COLORREF, alpha: u32, gap_after: i32) -> Option<Piece> {
    let sprite = batteryhub::custom_icon::load(path?, max.max(1) as u32)?;
    Some(rgba_piece(dev, sprite, color, alpha, gap_after))
}

/// A full-colour piece. Its mask is the image's shape and `color` the colour of its glow.
fn rgba_piece(dev: Option<usize>, sprite: batteryhub::custom_icon::Sprite, color: COLORREF, alpha: u32, gap_after: i32) -> Piece {
    let m = Mask { w: sprite.w, h: sprite.h, a: sprite.px.iter().map(|&p| (p >> 24) as u8).collect() };
    let mut p = Piece::new(dev, m, color, alpha, gap_after);
    p.rgba = Some(sprite.px);
    p
}

/// Premultiplied ARGB pixels of a tinted mask, for composing a custom icon into a ring (#476).
fn rgba_mask(m: &Mask, color: COLORREF, alpha: u32) -> Vec<u32> {
    let (r, g, b) = ((color.0 & 0xFF) as u32, ((color.0 >> 8) & 0xFF) as u32, ((color.0 >> 16) & 0xFF) as u32);
    m.a.iter()
        .map(|&a| {
            let a = a as u32 * alpha / 255;
            a << 24 | (r * a / 255) << 16 | (g * a / 255) << 8 | b * a / 255
        })
        .collect()
}

/// Source-over of premultiplied ARGB pixels at `(x, y)` into a `w`-wide canvas.
fn overlay_rgba(base: &mut [u32], w: i32, src: &[u32], sw: i32, x: i32, y: i32) {
    if sw <= 0 {
        return;
    }
    let sh = (src.len() / sw as usize) as i32;
    for yy in 0..sh {
        for xx in 0..sw {
            let s = src[(yy * sw + xx) as usize];
            let sa = (s >> 24) & 0xFF;
            if sa == 0 {
                continue;
            }
            let (dx, dy) = (x + xx, y + yy);
            if dx < 0 || dy < 0 || dx >= w || dy * w + dx >= base.len() as i32 {
                continue;
            }
            let d = &mut base[(dy * w + dx) as usize];
            let inv = 255 - sa;
            let ch = |shift: u32| (s >> shift) & 0xFF;
            let (r, g, b) = (
                ch(16) + ((*d >> 16) & 0xFF) * inv / 255,
                ch(8) + ((*d >> 8) & 0xFF) * inv / 255,
                ch(0) + (*d & 0xFF) * inv / 255,
            );
            let na = sa + ((*d >> 24) & 0xFF) * inv / 255;
            *d = na << 24 | r << 16 | g << 8 | b;
        }
    }
}

/// The pixels of a ring with a user's icon in its middle, fully opaque: the piece's own alpha
/// dims them once (asleep devices).
fn compose_ring(base: &Mask, arc: &Mask, sprite: &batteryhub::custom_icon::Sprite, base_color: COLORREF, arc_color: COLORREF) -> Vec<u32> {
    let d = base.w;
    let mut px = rgba_mask(base, base_color, 255);
    overlay_rgba(&mut px, d, &rgba_mask(arc, arc_color, 255), d, 0, 0);
    overlay_rgba(&mut px, d, &sprite.px, sprite.w, (d - sprite.w) / 2, (d - sprite.h) / 2);
    px
}

/// The middle of a ring around a user's icon: the icon's cell places the ring, and nothing of it is
/// painted, so the image's clear pixels stay clear (#967).
fn ring_centre(w: i32, h: i32) -> Mask {
    Mask { w, h, a: vec![0; (w * h).max(0) as usize] }
}

/// A user's icon inside the battery ring (#476), composed into one full-colour piece.
fn custom_ring_piece(dev: Option<usize>, path: Option<&str>, d: i32, thick: f32, frac: f32, gap: f32, base_mul: f32, bolt_open: f32, base_color: COLORREF, arc_color: COLORREF, alpha: u32, gap_after: i32) -> Option<Piece> {
    let sprite = batteryhub::custom_icon::load(path?, (d / 2).max(1) as u32)?;
    let center = ring_centre(sprite.w, sprite.h);
    let (base, mut arc) = ring_masks_with(&center, d, thick, frac, gap, base_mul);
    if bolt_open > 0.0 {
        let bolt = ring_bolt_mask(&center, d, thick, gap, bolt_open);
        for (v, a) in arc.a.iter_mut().zip(&bolt.a) {
            *v = (*v).max(*a);
        }
    }
    let px = compose_ring(&base, &arc, &sprite, base_color, arc_color);
    let m = Mask { w: d, h: d, a: vec![255; (d * d) as usize] };
    let mut p = Piece::new(dev, m, COLORREF(0), alpha, gap_after);
    p.rgba = Some(px);
    Some(p)
}

/// The icon of an add-on's device (`alt`: of its second state), drawn by the add-on, else the
/// character it said.
fn said_icon(d: &DeviceStatus, said: &addon_host::Said, alt: bool, font: HFONT, light: bool) -> Mask {
    let n = mask(&DeviceKind::Mouse.glyph().to_string(), font, light).h.max(8);
    let first = said.icon.map_or('\u{E8D6}', |i| i.0);
    let glyph = if alt { said.alt_icon.unwrap_or(first) } else { first };
    drawn::icon(drawn::slot_of(d), if alt { drawn::BARE } else { drawn::ICON }, n).unwrap_or_else(|| mask(&glyph.to_string(), font, light))
}

/// The icon of an add-on's reading, as tall as the mouse glyph: the one it draws, else the one its
/// manifest names. `view`: `drawn::BARE` where the reading's label stands beside it.
fn reading_icon(d: &DeviceStatus, view: u32, font: HFONT, light: bool) -> Mask {
    let n = mask(&DeviceKind::Mouse.glyph().to_string(), font, light).h.max(8);
    let slot = drawn::slot_of(d);
    drawn::icon(slot, view, n).unwrap_or_else(|| mask(&drawn::glyph(slot).to_string(), font, light))
}

fn device_icon(d: &DeviceStatus, font: HFONT, light: bool) -> Mask {
    if d.kind == DeviceKind::InputMethod {
        return mask(&DeviceKind::Keyboard.glyph().to_string(), font, light);
    }
    if d.is_system() {
        return reading_icon(d, drawn::ICON, font, light);
    }
    if d.kind != DeviceKind::Earbuds {
        return mask(&d.kind.glyph().to_string(), font, light);
    }
    let g = mask(&DeviceKind::Headset.glyph().to_string(), font, light);
    let (l, r) = d.buds.map(|b| (b.left >= 0, b.right >= 0)).unwrap_or((true, true));
    // Rows with ink in the headset glyph: the earbuds take the same top and bottom.
    let ink: Vec<i32> = (0..g.h).filter(|&y| (0..g.w).any(|x| g.a[(y * g.w + x) as usize] > 60)).collect();
    let (Some(&top), Some(&bottom)) = (ink.first(), ink.last()) else { return buds_mask(g.h, l, r) };
    let (ink_top, ink_bottom) = batteryhub::gui::EARBUDS_INK;
    let n = (((bottom - top + 1) as f32) / (ink_bottom - ink_top)).round() as i32;
    let b = buds_mask(n, l, r);
    let dy = top - (ink_top * n as f32).round() as i32;
    let mut a = vec![0u8; (b.w * g.h) as usize];
    for y in 0..b.h {
        let ty = y + dy;
        if (0..g.h).contains(&ty) {
            a[(ty * b.w) as usize..((ty + 1) * b.w) as usize].copy_from_slice(&b.a[(y * b.w) as usize..((y + 1) * b.w) as usize]);
        }
    }
    Mask { w: b.w, h: g.h, a }
}

struct Piece {
    /// Index of the device this piece belongs to (for hover hit-testing), None for others.
    dev: Option<usize>,
    m: Mask,
    color: COLORREF,
    alpha: u32,
    gap_after: i32,
    /// Part of the piece drawn in another colour (same size as `m`, drawn at the same place):
    /// earbuds whose two buds are coloured apart, or a ring's filled part.
    second: Option<(Mask, COLORREF)>,
    /// Drawn with a soft glow in its colour ("Glowing icon").
    glow: bool,
    /// A user-chosen full-colour icon instead of a tinted mask (#476).
    rgba: Option<Vec<u32>>,
    /// A device drawn as one picture (an earbuds layout): the compact style leaves it as it is.
    whole: bool,
    /// The connection's mark on a corner of the ring: what it is, where in the piece, how strong.
    badge: Option<(Mask, i32, i32, u32)>,
}

/// A part of such a picture: mask, x, y (from the picture's middle line), colour, strength 0..255.
type BudsLayer = (Mask, i32, i32, COLORREF, u32);

/// One bud of the drawn earbuds icon (they are mirror images, side by side), without the blank
/// columns around it.
/// Earbuds with both buds read, as a single battery at the lower of the two levels.
fn lowest_bud(d: &DeviceStatus) -> Option<DeviceStatus> {
    let b = d.buds.filter(|b| d.kind == DeviceKind::Earbuds && b.left >= 0 && b.right >= 0)?;
    Some(DeviceStatus { percent: b.left.min(b.right), buds: None, ..d.clone() })
}

fn half_mask(m: &Mask, right: bool) -> Mask {
    let (from, to) = if right { (m.w / 2, m.w) } else { (0, m.w / 2) };
    let inked = |x: i32| (0..m.h).any(|y| m.a[(y * m.w + x) as usize] > 0);
    let x0 = (from..to).find(|&x| inked(x)).unwrap_or(from);
    let x1 = (from..to).rev().find(|&x| inked(x)).map_or(to, |x| x + 1);
    let w = (x1 - x0).max(1);
    let a = (0..m.h).flat_map(|y| (x0..x0 + w).map(move |x| (x, y))).map(|(x, y)| m.a[(y * m.w + x.min(m.w - 1)) as usize]).collect();
    Mask { w, h: m.h, a }
}

/// The caption of every item whose kind another item shares (the add-ons' readings have none).
fn item_captions(items: &[Item]) -> HashMap<usize, String> {
    let mut kinds: Vec<(DeviceKind, Vec<(usize, &str)>)> = Vec::new();
    for (i, d) in items.iter().enumerate().filter_map(|(i, it)| it.dev.as_ref().map(|d| (i, d))).filter(|(_, d)| !d.is_system()) {
        match kinds.iter_mut().find(|k| k.0 == d.kind) {
            Some(k) => k.1.push((i, &d.name)),
            None => kinds.push((d.kind, vec![(i, &d.name)])),
        }
    }
    kinds
        .iter()
        .filter(|k| k.1.len() > 1)
        .flat_map(|k| {
            let names: Vec<&str> = k.1.iter().map(|n| n.1).collect();
            k.1.iter().map(|n| n.0).zip(settings::captions(&names)).collect::<Vec<_>>()
        })
        .collect()
}

/// `text` in the lower right corner of `icon`, the icon cleared 1 px around it so both stay readable
/// on any taskbar. As tall as the icon; wider only for a caption wider than it.
fn captioned(icon: &Mask, text: &Mask) -> Mask {
    let (w, h) = (icon.w.max(text.w), icon.h.max(text.h));
    let mut a = vec![0u8; (w * h) as usize];
    for y in 0..icon.h {
        let from = (y * icon.w) as usize;
        let to = (y * w) as usize;
        a[to..to + icon.w as usize].copy_from_slice(&icon.a[from..from + icon.w as usize]);
    }
    // Under the lowest drawn row of the icon, not of its font cell.
    let bottom = (0..icon.h).rev().find(|&y| (0..icon.w).any(|x| icon.a[(y * icon.w + x) as usize] > 60)).map_or(h, |y| y + 1);
    let (x0, y0) = (w - text.w, (bottom + 1).min(h) - text.h);
    let y0 = y0.max(0);
    for y in (y0 - 1).max(0)..(y0 + text.h + 1).min(h) {
        for x in (x0 - 1).max(0)..w {
            a[(y * w + x) as usize] = 0;
        }
    }
    for y in 0..text.h {
        for x in 0..text.w {
            a[((y0 + y) * w + x0 + x) as usize] = text.a[(y * text.w + x) as usize];
        }
    }
    Mask { w, h, a }
}

/// One line of a reading: behind a drawn arrow where it starts with one, the value right-aligned
/// in `room` so the strip stays put while the figures change.
fn reading_row(line: &str, icon_px: i32, text_font: HFONT, light: bool, room: i32) -> Mask {
    let value = line.trim_start_matches(['\u{2193}', '\u{2191}', ' ']);
    let icon = match line.chars().next() {
        Some(c @ ('\u{2191}' | '\u{2193}')) => Mask { w: icon_px, h: icon_px, a: arrow(c == '\u{2191}', icon_px) },
        _ => Mask { w: 0, h: 0, a: Vec::new() },
    };
    let text = mask(value, text_font, light);
    let (gap, value_w) = ((icon.w > 0) as i32, room.max(text.w));
    let (w, h) = (icon.w + gap + value_w, icon.h.max(text.h));
    let mut a = vec![0u8; (w * h) as usize];
    for (m, x0) in [(&icon, 0), (&text, icon.w + gap + value_w - text.w)] {
        let y0 = (h - m.h) / 2;
        for y in 0..m.h {
            let at = ((y0 + y) * w + x0) as usize;
            a[at..at + m.w as usize].copy_from_slice(&m.a[(y * m.w) as usize..((y + 1) * m.w) as usize]);
        }
    }
    Mask { w, h, a }
}

/// An arrow up or down: a thin shaft with a triangular head, `n` x `n` coverage values.
fn arrow(up: bool, n: i32) -> Vec<u8> {
    const SUB: i32 = 4;
    let line = (1.25 / n as f32).max(0.075);
    let painted = |x: f32, y: f32| {
        // Drawn downwards; up is the same, upside down.
        let y = if up { 1.0 - y } else { y };
        ((x - 0.5).abs() < line / 2.0 && (0.08..0.7).contains(&y)) || ((0.64..0.94).contains(&y) && (x - 0.5).abs() < (0.94 - y) * 0.75)
    };
    let at = |p: i32, s: i32| (p as f32 + (s as f32 + 0.5) / SUB as f32) / n as f32;
    let cover = |px: i32, py: i32| (0..SUB * SUB).filter(|s| painted(at(px, s % SUB), at(py, s / SUB))).count() as i32;
    (0..n * n).map(|i| (cover(i % n, i / n) * 255 / (SUB * SUB)) as u8).collect()
}

/// A reading of several lines, centred as one block. Every part keeps a fixed place and width
/// (`room`: the widest values it can have), so changing figures never move the strip or its
/// neighbours. `height` = the height of the other items in the compact style, filled out.
fn reading_lines(r: &drawn::Reading, text_font: HFONT, light: bool, height: Option<i32>) -> Mask {
    let room: Vec<Mask> = r.room.iter().map(|t| mask(t, text_font, light)).collect();
    let (room_w, icon_px) = (room.iter().map(|m| m.w).max().unwrap_or(0), mask("8", text_font, light).h.max(6));
    let rows: Vec<Mask> = r.text.lines().map(|l| reading_row(l, icon_px, text_font, light, room_w)).collect();
    let gap = height.map_or(2, |h| ((h - rows.iter().map(|m| m.h).sum::<i32>()) / (rows.len() as i32 - 1).max(1)).max(2));
    rows.into_iter().reduce(|all, m| stack_masks(&all, &m, gap)).unwrap_or(Mask { w: 0, h: 0, a: Vec::new() })
}

/// A battery bar of `n` segments, as many of them full as `percent` reaches (a level of 1 to 25 % of
/// 4 steps fills one).
fn segmented_bar(w: i32, h: i32, n: i32, percent: i32, dim: COLORREF, full: COLORREF) -> Vec<BudsLayer> {
    let gap = (h / 2).max(2);
    let seg = ((w - gap * (n - 1)) / n).max(h);
    let lit = (percent.clamp(0, 100) * n + 99) / 100;
    (0..n).map(|k| (bar_mask(seg, h), k * (seg + gap), 0, if k < lit { full } else { dim }, if k < lit { 255 } else { 75 })).collect()
}

/// A battery bar with rounded ends.
fn bar_mask(w: i32, h: i32) -> Mask {
    let (w, h) = (w.max(1), h.max(1));
    let r = h as f32 / 2.0;
    let a = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let dx = px - px.clamp(r, (w as f32 - r).max(r));
            ((r - dx.hypot(py - r) + 0.5).clamp(0.0, 1.0) * 255.0) as u8
        })
        .collect();
    Mask { w, h, a }
}

impl Piece {
    /// Puts the connection's mark on the lower right corner of the ring (`d` wide) this piece begins
    /// with, which is cleared around it. It takes no room of its own: the widget is as wide with it
    /// as without. `shown` 0..1 while it comes or goes.
    fn with_badge(mut self, m: Mask, d: i32, shown: f32, s: f32) -> Piece {
        let out = (2.0 * s).round() as i32;
        let (bx, by) = (d + out - m.w, d + out - m.h);
        let (cx, cy, r) = (bx as f32 + m.w as f32 / 2.0, by as f32 + m.h as f32 / 2.0, m.w.max(m.h) as f32 / 2.0 + 1.5 * s);
        let width = self.m.w.max(1);
        let kept = |i: usize| {
            let (px, py) = (i as i32 % width, i as i32 / width);
            1.0 - shown * (r - (px as f32 + 0.5 - cx).hypot(py as f32 + 0.5 - cy) + 0.5).clamp(0.0, 1.0)
        };
        for m in [Some(&mut self.m), self.second.as_mut().map(|m| &mut m.0)].into_iter().flatten() {
            m.a.iter_mut().enumerate().for_each(|(i, a)| *a = (*a as f32 * kept(i)).round() as u8);
        }
        for (i, p) in self.rgba.iter_mut().flatten().enumerate() {
            let k = kept(i);
            *p = (0..4).fold(0, |v, c| v | ((((*p >> (8 * c)) & 0xFF) as f32 * k).round() as u32) << (8 * c));
        }
        self.badge = Some((m, bx, by, (self.alpha as f32 * shown).round() as u32));
        self
    }

    fn new(dev: Option<usize>, m: Mask, color: COLORREF, alpha: u32, gap_after: i32) -> Self {
        Piece { dev, m, color, alpha, gap_after, second: None, glow: false, rgba: None, whole: false, badge: None }
    }

    /// Several coloured masks as one picture.
    fn block(dev: Option<usize>, layers: &[BudsLayer], alpha: u32, gap_after: i32) -> Self {
        let w = layers.iter().map(|l| l.1 + l.0.w).max().unwrap_or(1).max(1);
        let top = layers.iter().map(|l| l.2).min().unwrap_or(0);
        let h = (layers.iter().map(|l| l.2 + l.0.h).max().unwrap_or(1) - top).max(1);
        let mut cv = Canvas { w, h, px: vec![0; (w * h) as usize] };
        for (m, x, y, color, strength) in layers {
            cv.draw(m, *x, y - top, *color, *strength);
        }
        let a = cv.px.iter().map(|p| (p >> 24) as u8).collect();
        Piece { rgba: Some(cv.px), whole: true, ..Piece::new(dev, Mask { w, h, a }, COLORREF(0), alpha, gap_after) }
    }

    /// The piece's masks with their colours.
    fn layers(&self) -> impl Iterator<Item = (&Mask, COLORREF)> {
        std::iter::once((&self.m, self.color)).chain(self.second.as_ref().map(|(m, c)| (m, *c)))
    }

    /// The same piece in two colours: `first` before column (or row) `at`, `second` from it on.
    fn split(dev: Option<usize>, m: Mask, at: i32, rows: bool, colors: (COLORREF, COLORREF), alpha: u32, gap_after: i32) -> Self {
        if colors.0 == colors.1 {
            return Piece::new(dev, m, colors.0, alpha, gap_after);
        }
        let (a, b) = split_mask(&m, at, rows);
        Piece { dev, m: a, color: colors.0, alpha, gap_after, second: Some((b, colors.1)), glow: false, rgba: None, whole: false, badge: None }
    }
}

/// Ring style: a `d` square with the ring (only the part above `percent`, faint) and `icon` in its
/// middle, and a second with the ring's part filled clockwise from the top up to `percent`.
#[cfg(test)]
fn ring_masks(icon: &Mask, d: i32, thick: f32, percent: i32) -> (Mask, Mask) {
    ring_masks_with(icon, d, thick, percent.clamp(0, 100) as f32 / 100.0, 0.0, 1.0)
}

/// The icon stays on whole pixels (placed by its ink, since glyphs sit off-centre in their font
/// cell); the ring is centred on that same ink to a fraction of a pixel. Shared with the bolt so
/// both land on the same centre.
fn ring_geometry(icon: &Mask, d: i32) -> (f32, f32, i32, i32) {
    let (mut x0, mut y0, mut x1, mut y1) = (icon.w, icon.h, -1, -1);
    for yy in 0..icon.h {
        for xx in 0..icon.w {
            if icon.a[(yy * icon.w + xx) as usize] > 8 {
                (x0, y0, x1, y1) = (x0.min(xx), y0.min(yy), x1.max(xx), y1.max(yy));
            }
        }
    }
    let half = d as f32 / 2.0;
    let (mx, my) = if x1 >= x0 { ((x0 + x1 + 1) as f32 / 2.0, (y0 + y1 + 1) as f32 / 2.0) } else { (icon.w as f32 / 2.0, icon.h as f32 / 2.0) };
    let (ox, oy) = ((half - mx).round() as i32, (half - my).round() as i32);
    (ox as f32 + mx, oy as f32 + my, ox, oy)
}

/// A card opened by hover always closes when the mouse leaves. A clicked card does too, unless its
/// setting asks for the Control Center behaviour (it then waits for a click elsewhere).
fn closes_when_away(pinned: bool, mode: settings::CardDismiss) -> bool {
    !pinned || mode == settings::CardDismiss::Away
}

/// Explorer keeps the flyout window around when closed. In particular a
/// XAML island can have WS_VISIBLE while the compositor has cloaked it.
fn tray_overflow_open() -> bool {
    unsafe {
        for class in [w!("TopLevelWindowForOverflowXamlIsland"), w!("NotifyIconOverflowWindow")] {
            let mut after = None;
            while let Ok(hwnd) = FindWindowExW(None, after, class, None) {
                if hwnd.0.is_null() || after == Some(hwnd) {
                    break;
                }
                after = Some(hwnd);
                let mut bounds = RECT::default();
                if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || GetWindowRect(hwnd, &mut bounds).is_err()
                    || bounds.right <= bounds.left || bounds.bottom <= bounds.top || MonitorFromRect(&bounds, MONITOR_DEFAULTTONULL).0.is_null()
                {
                    continue;
                }
                if !is_cloaked(hwnd) {
                    return true;
                }
            }
        }
    }
    false
}

/// Map a battery level onto the part of the circle that is still visible after the top `gap` is
/// opened: 87% means 87% of the *remaining* ring, not 87% of the whole circle.
fn ring_fill_fraction(level: f32, gap: f32) -> f32 {
    let gap = gap.clamp(0.0, 0.5);
    gap / 2.0 + level.clamp(0.0, 1.0) * (1.0 - gap)
}

/// The same ring, with `frac` of the circle filled and `gap` (a fraction of the circle, centred on
/// the top) removed. The ends of the *filled* arc get round caps, so opening it looks like the arc
/// is being pushed apart rather than cut off. `base_mul` fades the faint unfilled remainder out
/// while on power, so a 30% device does not keep looking like a whole circle.
fn ring_masks_with(icon: &Mask, d: i32, thick: f32, frac: f32, gap: f32, base_mul: f32) -> (Mask, Mask) {
    let n = (d * d).max(0) as usize;
    let (mut base, mut arc) = (vec![0u8; n], vec![0u8; n]);
    let (cx, cy, ox, oy) = ring_geometry(icon, d);
    // Every ring the same size; half a pixel of room for its centre to move.
    let half = d as f32 / 2.0;
    let ro = half - 1.0;
    let ri = ro - thick;
    let frac = frac.clamp(0.0, 1.0);
    let gap = gap.clamp(0.0, 0.5);
    for y in 0..d {
        for x in 0..d {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let r = (dx * dx + dy * dy).sqrt();
            let cover = (ro - r + 0.5).clamp(0.0, 1.0) * (r - ri + 0.5).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            // 0 at the top, growing clockwise.
            let mut turn = dx.atan2(-dy) / std::f32::consts::TAU;
            if turn < 0.0 {
                turn += 1.0;
            }
            if gap > 0.0 && (turn < gap / 2.0 || turn > 1.0 - gap / 2.0) {
                continue; // the top segment moves aside
            }
            let i = (y * d + x) as usize;
            if turn <= frac && frac > 0.0 {
                arc[i] = (cover * 255.0) as u8;
            } else {
                base[i] = (cover * 255.0 * 0.28 * base_mul.clamp(0.0, 1.0)) as u8;
            }
        }
    }
    if gap > 0.0 && frac > gap / 2.0 {
        // Round caps only where the filled arc actually begins and ends. A cap at the left end of
        // the gap would put bright pixels on the unfilled side of a 30% ring.
        let (rm, cap) = ((ro + ri) / 2.0, (thick / 2.0).max(0.5));
        let last = frac.min(1.0 - gap / 2.0);
        for turn in [gap / 2.0, last] {
            let a = turn * std::f32::consts::TAU;
            let (ex, ey) = (cx + a.sin() * rm, cy - a.cos() * rm);
            for y in 0..d {
                for x in 0..d {
                    let dist = ((x as f32 + 0.5 - ex).powi(2) + (y as f32 + 0.5 - ey).powi(2)).sqrt();
                    let cover = (cap - dist + 0.5).clamp(0.0, 1.0);
                    if cover > 0.0 {
                        let i = (y * d + x) as usize;
                        arc[i] = arc[i].max((cover * 255.0) as u8);
                    }
                }
            }
        }
    }
    for yy in 0..icon.h {
        for xx in 0..icon.w {
            let (tx, ty) = (ox + xx, oy + yy);
            if (0..d).contains(&tx) && (0..d).contains(&ty) {
                let i = (ty * d + tx) as usize;
                base[i] = base[i].max(icon.a[(yy * icon.w + xx) as usize]);
            }
        }
    }
    (Mask { w: d, h: d, a: base }, Mask { w: d, h: d, a: arc })
}

/// The solid charging bolt in the gap at the top of a ring. It uses the ring's own centre and the
/// same angle as the removed arc, so it lands exactly in the opening; `open` fades it in / out.
fn ring_bolt_mask(icon: &Mask, d: i32, thick: f32, gap: f32, open: f32) -> Mask {
    let size = ((d as f32 * 0.30).round() as i32).max(5);
    let drawn = bolt_mask(size);
    // The bolt is slanted, so its font-free polygon is not centred in its cell. Crop to the ink
    // and centre *that*, otherwise it looks shifted to one side of the gap.
    let (mut bx0, mut by0, mut bx1, mut by1) = (size, size, -1, -1);
    for y in 0..size {
        for x in 0..size {
            if drawn.a[(y * size + x) as usize] > 8 {
                (bx0, by0, bx1, by1) = (bx0.min(x), by0.min(y), bx1.max(x), by1.max(y));
            }
        }
    }
    let raw = if bx1 >= bx0 {
        let (w, h) = (bx1 - bx0 + 1, by1 - by0 + 1);
        let mut a = Vec::with_capacity((w * h) as usize);
        for y in by0..=by1 {
            a.extend_from_slice(&drawn.a[(y * size + bx0) as usize..=(y * size + bx1) as usize]);
        }
        Mask { w, h, a }
    } else {
        return Mask { w: d, h: d, a: vec![0; (d * d).max(0) as usize] };
    };
    let mut a = vec![0u8; (d * d).max(0) as usize];
    let (cx, cy, _, _) = ring_geometry(icon, d);
    let rm = (d as f32 / 2.0 - 1.0) - thick / 2.0;
    // Middle of the removed segment, then centre the bolt's ink there on x and y.
    let gy = cy - rm * (gap * std::f32::consts::PI).cos() - (d as f32 * 0.07).round() - 1.0;
    let x0 = (cx - raw.w as f32 / 2.0).round() as i32;
    // One pixel above the cell is allowed: the top of the bolt is its thinnest tip, so clipping
    // that row is what actually lifts the visible bolt by 1 px at 100% DPI (where a plain 0 clamp
    // kept it pinned to the top edge).
    let y0 = (gy - raw.h as f32 / 2.0).round().clamp(-1.0, (d - raw.h) as f32) as i32;
    for yy in 0..raw.h {
        for xx in 0..raw.w {
            let (tx, ty) = (x0 + xx, y0 + yy);
            if tx < 0 || ty < 0 || tx >= d || ty >= d {
                continue;
            }
            a[(ty * d + tx) as usize] = (raw.a[(yy * raw.w + xx) as usize] as f32 * open).round().clamp(0.0, 255.0) as u8;
        }
    }
    Mask { w: d, h: d, a }
}

/// The soft glow around a piece ("Glowing icon"): `m` blurred both ways by `r` and made brighter.
/// It is `2 r` wider and higher than `m`.
fn glow_mask(m: &Mask, r: i32) -> Mask {
    let g = blur_mask(&blur_mask(m, r, true), r, false);
    Mask { w: g.w, h: g.h, a: g.a.into_iter().map(|v| (v as u32 * 2).min(255) as u8).collect() }
}

/// Charging animation: a band of `color` light passing over `from..to` (along x, or y when
/// `vertical`) of what is drawn in `cv`, `t` (0 to 1) of the way.
fn charge_sweep(cv: &mut Canvas, from: i32, to: i32, vertical: bool, color: COLORREF, t: f32) {
    let band = ((to - from) as f32 * 0.35).max(6.0);
    let pos = from as f32 - band + (to - from) as f32 * t + 2.0 * band * t;
    let (r, g, b) = split(color);
    let (w, h) = (cv.w, cv.h);
    for y in 0..h {
        for x in 0..w {
            let along = if vertical { y } else { x };
            if along < from || along >= to {
                continue;
            }
            let d = (along as f32 + 0.5 - pos) / band;
            let f = (-d * d).exp() * 0.85;
            if f < 0.02 {
                continue;
            }
            let p = &mut cv.px[(y * w + x) as usize];
            let a = (*p >> 24) & 0xFF;
            if a < 8 {
                continue;
            }
            let mix = |cur: u32, tint: u8| ((cur as f32) * (1.0 - f) + (tint as u32 * a / 255) as f32 * f).round().min(a as f32) as u32;
            *p = a << 24 | mix((*p >> 16) & 0xFF, r) << 16 | mix((*p >> 8) & 0xFF, g) << 8 | mix(*p & 0xFF, b);
        }
    }
}

/// Two masks of `m`'s size: the ink before column (or row) `at`, and the ink from it on.
fn split_mask(m: &Mask, at: i32, rows: bool) -> (Mask, Mask) {
    let mut a = m.a.clone();
    let mut b = m.a.clone();
    for y in 0..m.h {
        for x in 0..m.w {
            let i = (y * m.w + x) as usize;
            if (if rows { y } else { x }) < at {
                b[i] = 0;
            } else {
                a[i] = 0;
            }
        }
    }
    (Mask { w: m.w, h: m.h, a }, Mask { w: m.w, h: m.h, a: b })
}

/// Every font the strip and the card draw with, for one DPI scale (creating a font and checking
/// its face costs a device context each time, so they are made once, not per render).
struct Fonts {
    scale: f32,
    text_size: u32,
    text_bold: bool,
    icons: HFONT,
    bolt: HFONT,
    text: HFONT,
    /// A reading of several lines: the strip's text a little smaller, so the block stays in proportion.
    speed: HFONT,
    badge: HFONT,
    caption: HFONT,
    badge_icon: HFONT,
    card_icon: HFONT,
    /// The card: name, big level, small labels, the first line beside the level, bold labels
    /// (DPI, chips) and a reading of several lines.
    card_name: HFONT,
    card_big: HFONT,
    card_small: HFONT,
    card_meta: HFONT,
    card_small_b: HFONT,
    card_speed: HFONT,
}

impl Fonts {
    fn new(s: f32, text_size: u32, text_bold: bool) -> Self {
        let px = |v: f32| (v * s).round() as i32;
        let size = if text_size == 0 { TEXT_SIZE_DEFAULT } else { text_size };
        let weight = if text_bold { 700 } else { 400 };
        let fallback_px = px(size.saturating_sub(1).max(8) as f32);
        Fonts {
            scale: s,
            text_size,
            text_bold,
            icons: make_font(px(16.0), 400, "Segoe Fluent Icons", "Segoe MDL2 Assets", 0),
            bolt: make_font(px(11.0), 400, "Segoe Fluent Icons", "Segoe MDL2 Assets", 0),
            text: make_font(px(size as f32), weight, "Segoe UI Variable Text", "Segoe UI", fallback_px),
            speed: make_font(px(size as f32 * 0.8), weight, "Segoe UI Variable Text", "Segoe UI", px(size as f32 * 0.8)),
            badge: make_font(px(9.0), 600, "Segoe UI Variable Text", "Segoe UI", px(8.0)),
            caption: make_font(px(8.0), 700, "Segoe UI Variable Small", "Segoe UI", px(8.0)),
            badge_icon: make_font(px(10.0), 400, "Segoe Fluent Icons", "Segoe MDL2 Assets", 0),
            card_icon: make_font(px(16.0), 400, "Segoe Fluent Icons", "Segoe MDL2 Assets", 0),
            card_name: make_font(px(13.5), 600, "Segoe UI Variable Text", "Segoe UI", 0),
            card_big: make_font(px(31.0), 600, "Segoe UI Variable Display", "Segoe UI", 0),
            card_small: make_font(px(11.5), 400, "Segoe UI Variable Text", "Segoe UI", 0),
            card_meta: make_font(px(12.5), 400, "Segoe UI Variable Text", "Segoe UI", 0),
            card_small_b: make_font(px(11.5), 600, "Segoe UI Variable Text", "Segoe UI", 0),
            card_speed: make_font(px(22.0), 600, "Segoe UI Variable Display", "Segoe UI", 0),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        forget_masks();
        for f in [self.icons, self.bolt, self.text, self.speed, self.badge, self.caption, self.badge_icon, self.card_icon, self.card_name, self.card_big, self.card_small, self.card_meta, self.card_small_b, self.card_speed] {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(f.0));
            }
        }
    }
}

impl App {
    /// Creates the fonts for the current DPI scale when there are none yet or the scale changed.
    fn ensure_fonts(&mut self) {
        let s = self.scale();
        if self.fonts.as_ref().map(|f| (f.scale, f.text_size, f.text_bold)) != Some((s, self.text_size, self.text_bold)) {
            self.fonts = Some(Fonts::new(s, self.text_size, self.text_bold));
        }
    }

    /// Device `i` of the strip (connected devices in strip order), without copying the list.
    fn visible_at(&self, i: usize) -> Option<&DeviceStatus> {
        let off = self.split_off();
        self.order
            .iter()
            .filter_map(|k| self.devices.get(k))
            .map(|t| &t.status)
            .filter(|s| s.connected && !self.pool_hidden.contains(&s.key) && !off.contains(&s.key))
            .nth(i)
    }

    fn scale(&self) -> f32 {
        #[cfg(test)]
        if let Some(s) = self.test_scale {
            return s;
        }
        let dpi = unsafe { GetDpiForWindow(self.taskbar) };
        if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
    }

    /// `strip` is being dragged, alone or in the ticked block.
    fn follows_mouse(&self, strip: HWND) -> bool {
        self.moving.as_ref().is_some_and(|m| m.0 == strip) || self.moving_mates.iter().any(|m| m.0 == strip)
    }

    /// With "Each device as its own widget", the devices that have one of `sensor_strips`: all
    /// shown but `split_home`. Not on a vertical taskbar, where widgets cannot be dragged.
    /// The device of the devices' widget has just gone and is popping out.
    fn home_leaving(&self) -> bool {
        self.split_devices && self.mv.size.cx > 1 && self.split_home.as_ref().is_some_and(|h| self.presence.get(h).is_some_and(|p| p.leaving))
    }

    /// The device `key` has, or had until it went away, a widget of its own: it pops out there.
    fn stands_alone(&self, key: &str) -> bool {
        self.split_devices && !self.vertical && self.split_home.as_deref().is_some_and(|h| h != key)
    }

    fn split_off(&self) -> Vec<String> {
        let mut off = float::out_devices();
        off.extend(self.split_docked());
        off
    }

    /// The devices that stand on the taskbar as a widget of their own: every shown one but the
    /// one that stays in the devices' widget (`split_home`), and those taken off the taskbar.
    fn split_docked(&self) -> Vec<String> {
        if !self.split_devices || self.vertical {
            return Vec::new();
        }
        let out = float::out_devices();
        self.visible().into_iter().map(|s| s.key).filter(|k| self.split_home.as_ref().is_some_and(|h| h != k) && !out.contains(k)).collect()
    }

    /// The first time: the last device stays (beside the clock the others stand left of it, as before).
    fn choose_split_home(&mut self) {
        if self.split_devices
            && self.split_home.is_none()
            && let Some(last) = self.visible().pop()
        {
            batteryhub::util::reg_set_string(SETTINGS_KEY, "SplitHome", &last.key);
            self.split_home = Some(last.key);
        }
    }

    /// Connected devices shown on the taskbar ("Show on the taskbar" not turned off).
    fn visible(&self) -> Vec<DeviceStatus> {
        self.connected().into_iter().filter(|s| !self.hidden.contains(&s.key)).collect()
    }

    /// Every connected device, hidden ones too (the right-click menu lists them all).
    fn connected(&self) -> Vec<DeviceStatus> {
        self.order.iter().filter_map(|k| self.devices.get(k)).map(|t| t.status.clone()).filter(|s| s.connected).collect()
    }

    /// Renders the strip and hands it to the layered window.
    fn paint(&mut self) {
        self.choose_split_home();
        if self.badge_at.is_some_and(|(at, _)| at.elapsed().as_secs_f32() * 1000.0 >= BADGE_MS) {
            self.badge_at = None;
        }
        if self.crowded && !self.fallback {
            self.sync_tray();
        }
        if self.fallback {
            self.sync_tray();
            // Nothing is drawn: the animation frames stop once their time is up.
            self.sync_ring_charge_timer();
            return;
        }
        if self.strip.0.is_null() {
            return;
        }
        self.painted_for = self.render_target();
        // What no shown widget has is left out; each widget then leaves out its own hidden ones.
        let mut hidden = (!self.primary_hidden).then(|| self.hidden.clone());
        for (_, strip) in self.mirrors.clone() {
            let own = if self.own_layout(strip) { self.layout_of(strip).look.hidden } else { self.hidden.clone() };
            hidden = Some(match hidden {
                Some(h) => h.intersection(&own).cloned().collect(),
                None => own,
            });
        }
        self.pool_hidden = hidden.unwrap_or_else(|| self.hidden.clone());
        let devices: Vec<DeviceStatus> = self.connected().into_iter().filter(|s| !self.pool_hidden.contains(&s.key)).collect();
        let items = self.strip_items(&devices);
        if std::mem::take(&mut self.reordered) {
            self.mv.reordered = true;
            for v in self.views.values_mut() {
                v.reordered = true;
            }
        }
        // The main taskbar's widget.
        let target = self.bar_target(self.taskbar);
        let mut mv = std::mem::take(&mut self.mv);
        let before = mv.size;
        let list = self.widget_items(&items, &self.hidden);
        self.render(&mut mv, list, target, self.strip);
        let resized = before != mv.size;
        self.mv = mv;
        if !self.popping(self.strip) {
            self.push(self.strip);
        }
        // Every copy on another monitor: rendered for its own taskbar.
        let copies: Vec<(HWND, HWND)> = self.mirrors.iter().chain(self.parked.iter()).copied().collect();
        let sensors = self.sensor_strips.clone();
        self.views.retain(|k, _| copies.iter().chain(sensors.iter()).any(|c| c.1.0 as isize == *k));
        let mut grown = Vec::new();
        for (bar, strip) in copies {
            let key = strip.0 as isize;
            let own = self.own_layout(strip);
            let mut v = self.views.remove(&key).unwrap_or_default();
            let before = v.size;
            let mut target = self.bar_target(bar);
            if own {
                // Its own place and order ("Mirror other widgets" off).
                if v.lay.is_none() {
                    v.lay = Some(load_layout(bar, &self.main_look()).unwrap_or_else(|| self.main_layout()));
                }
                let lay = v.lay.clone().unwrap_or_default();
                target.shift_y = lay.offset_y as f32;
                let mut order = self.order.clone();
                settings::apply_order(&mut order, &lay.order);
                let mut list = self.widget_items(&items, &lay.look.hidden);
                list.sort_by_key(|it| order.iter().position(|k| *k == it.key).unwrap_or(usize::MAX));
                self.with_look(&lay.look, |a| a.render(&mut v, list, target, strip));
            } else {
                v.lay = None;
                let list = self.widget_items(&items, &self.hidden);
                self.render(&mut v, list, target, strip);
            }
            let resized = before != v.size;
            self.views.insert(key, v);
            // A new size: its placement below gives it the image together with its new place.
            if resized && self.mirrors.iter().any(|m| m.1 == strip) {
                grown.push(strip);
            } else if !self.popping(strip) {
                self.push(strip);
            }
        }
        self.paint_sensors();
        self.sync_slide_timer();
        self.sync_charge_timer();
        self.prune_ring_charge();
        self.sync_ring_charge_timer();
        self.sync_badge_timer();
        let animating = self.drag.is_some() || self.sliding() || !self.presence.is_empty() || self.y_glide.is_some() || self.charging_shown() || self.ring_charge_animating() || self.levels_changing() || self.appearing() || self.badge_at.is_some();
        if resized {
            self.ghosts.borrow_mut().clear();
        }
        if resized || !animating {
            self.last_place.2 = -1; // force a reposition with the new width
            self.place();
        }
        // The copies keep their left edge when their width changes: move them too, so their right
        // edge stays next to the clock (not only at the next timer tick).
        for i in 0..self.mirrors.len() {
            if !animating || grown.contains(&self.mirrors[i].1) {
                self.place_mirror_at(i);
            }
        }
        // A devices' widget that changed size moves the sensors' one beside it at once.
        // (Not while its last device pops out: they would twitch after it, then close up.)
        if (resized || !grown.is_empty()) && self.drag.is_none() && !self.home_leaving() {
            self.place_sensors();
        }
    }

    /// The items of one widget: all but its hidden devices, and the "no devices found" glyph
    /// when that leaves none.
    fn widget_items(&self, items: &[Item], hidden: &HashSet<String>) -> Vec<Item> {
        let off = self.split_off();
        let mut list: Vec<Item> = items.iter().filter(|it| it.dev.is_none() || (!hidden.contains(&it.key) && !off.contains(&it.key) && !(it.vis.is_none() && self.stands_alone(&it.key)))).cloned().collect();
        // The hit ranges count the devices of this widget (visible_at): not those with their own widget.
        let apart: Vec<usize> = items.iter().filter(|it| off.contains(&it.key)).filter_map(|it| it.vis).collect();
        renumber_without(&mut list, &apart);
        if apart.is_empty() && self.loaded && !self.hide_empty && list.iter().all(|it| it.dev.is_none() && it.key != NONE_KEY) {
            list.insert(0, Item { key: NONE_KEY.into(), dev: None, vis: None, f: 1.0, p: 1.0 });
        }
        list
    }

    /// What the add-ons show now, with the names the user gave their readings.
    fn readings(&self) -> Vec<DeviceStatus> {
        let mut all = drawn::readings();
        if self.show_input_method
            && let Some(reading) = &self.input_method
        {
            all.push(batteryhub::input_method::status(reading));
        }
        for d in all.iter_mut().filter(|d| d.is_system()) {
            if let Some(name) = self.names.get(&d.key) {
                d.name.clone_from(name);
            }
        }
        all
    }

    /// The add-ons' widgets on `bar`, in its order.
    fn sensor_list(&self, bar: HWND) -> Vec<DeviceStatus> {
        let look = self.look_for_bar(bar);
        let mut list = self.readings();
        list.retain(|d| !look.hidden.contains(&d.key));
        list.extend(addon_host::reading());
        list.extend(addon_host::devices_on_their_own().into_iter().filter(|d| !look.hidden.contains(&d.key)));
        sensor_rows(list, &self.sensor_layout(bar).order)
    }

    /// The readings of the sensor widget `strip`.
    fn sensor_list_of(&self, strip: HWND) -> Vec<DeviceStatus> {
        if let Some(key) = self.device_strips.get(&(strip.0 as isize)) {
            let hidden = self.look_for_bar(self.bar_of(strip)).hidden;
            return self.visible().into_iter().filter(|s| &s.key == key && !hidden.contains(key)).collect();
        }
        let slot = self.sensor_kinds.get(&(strip.0 as isize));
        self.sensor_list(self.bar_of(strip)).into_iter().filter(|s| Some(&drawn::slot_of(s)) == slot).collect()
    }

    /// Device `i` of the widget in `strip` (its hit ranges count that way).
    fn strip_device(&self, strip: HWND, i: usize) -> Option<DeviceStatus> {
        if self.is_sensor(strip) { self.sensor_list_of(strip).into_iter().nth(i) } else { self.visible_at(i).cloned() }
    }

    /// Renders the sensors' widgets, each for its own taskbar and in that taskbar's look.
    fn paint_sensors(&mut self) {
        let mut grown = false;
        let mut leaving: Vec<HWND> = Vec::new();
        for (bar, strip) in self.sensor_strips.clone() {
            // A widget switched off in "My taskbar" has nothing to show, so it pops out and stays out.
            let want = if float::switched_off(self, strip) { Vec::new() } else { self.sensor_list_of(strip) }.into_iter().map(|d| (d.key.clone(), Some(d))).collect::<Vec<_>>();
            let key = strip.0 as isize;
            let mut v = self.views.remove(&key).unwrap_or_default();
            let went = want.is_empty() && !v.gone && v.size.cx > 0;
            v.gone = want.is_empty();
            let before = v.size;
            let shown = v.px.clone();
            let items = arrive_and_leave(&mut v.shown, &mut v.presence, want);
            // What an add-on draws whole pops out like the others when it is switched off.
            let slot = self.sensor_kinds.get(&key).copied();
            let own = slot.is_some_and(whole);
            let goes = items.is_empty() && own && !v.px.is_empty() && unsafe { IsWindowVisible(strip).as_bool() };
            if goes {
                if !self.leaving(strip) {
                    leaving.push(strip);
                }
            } else if items.is_empty() {
                // Turned off or all hidden: the last one has popped out.
                v.px.clear();
                v.hits.clear();
                v.size = SIZE::default();
                if unsafe { IsWindowVisible(strip).as_bool() } {
                    if self.tip_on == strip {
                        self.hide_tip();
                    }
                    unsafe {
                        let _ = ShowWindow(strip, SW_HIDE);
                    }
                }
            } else {
                let mut target = self.bar_target(bar);
                target.shift_y = self.layout_of(strip).offset_y as f32;
                let look = self.look_for_bar(bar);
                let h = target.extent.clamp((24.0 * target.s).round() as i32, (64.0 * target.s).round() as i32);
                let drawn = match slot.filter(|_| !target.vertical) {
                    Some(addon_host::KEY) => Some(text_row::text_picture(&addon_host::other_texts(), h, target.s, self.light)),
                    Some(slot) if drawn::draws(slot) => drawn::picture(slot, row_of(h, target.s, self.light), &[]).map(|p| (p.px, p.w)),
                    _ => None,
                };
                match drawn {
                    Some((px, w)) => {
                        (v.px, v.size, v.scale, v.vertical) = (px, SIZE { cx: w, cy: h }, target.s, false);
                        v.hits = vec![(0, w, 0)];
                        v.lit = Vec::new();
                        v.items = items;
                        v.presence.clear();
                    }
                    None => self.with_look(&look, |a| a.render(&mut v, items, target, strip)),
                }
            }
            let resized = before != v.size;
            grown |= resized || went;
            if went {
                self.room_again();
            }
            let same = shown == v.px;
            self.views.insert(key, v);
            // A new size: its placement gives it the image together with its new place.
            if !resized && !self.popping(strip) {
                if !same {
                    self.push(strip);
                }
            } else if !resized && self.drag.is_none() {
                self.place_widget(bar, strip);
            }
        }
        for strip in leaving {
            self.start_pop(strip, true);
        }
        // One that changed its width: those beside it make room at once, not at the next tick.
        if grown && self.drag.is_none() {
            self.place();
            for i in 0..self.mirrors.len() {
                self.place_mirror_at(i);
            }
            self.place_sensors();
        }
        self.next_drawn();
        self.sync_slide_timer();
        self.sync_ring_charge_timer();
    }

    /// A widget left: those that had found no room look for their own place again.
    fn room_again(&self) {
        self.fell_right.borrow_mut().clear();
        self.sensor_tray.borrow_mut().clear();
    }

    /// The rows on the taskbars that their add-ons draw, as far as they are seen now.
    fn drawn_rows(&self) -> Vec<(HWND, drawn::Slot)> {
        let mut all: Vec<(HWND, drawn::Slot)> = self.sensor_strips.iter().filter_map(|m| Some((m.1, *self.sensor_kinds.get(&(m.1.0 as isize))?))).filter(|m| drawn::draws(m.1)).collect();
        all.retain(|&(strip, _)| self.view(strip).is_some_and(|v| v.size.cx > 1 && !v.vertical) && !float::is_out(self, strip) && unsafe { IsWindowVisible(strip).as_bool() });
        all
    }

    /// Asks for the next frame when the first of them is due.
    fn next_drawn(&self) {
        drawn::next_frame(self.drawn_rows().iter().filter_map(|m| drawn::due(m.1, drawn::ROW)).min());
    }

    /// The next frame of the rows that are due or whose add-on (`stale`) says they changed.
    fn paint_drawn(&mut self, stale: &[&str]) {
        // Two taskbars of one size show the same picture.
        let mut done: Vec<(drawn::Slot, i32, f32, Vec<u32>, i32)> = Vec::new();
        let mut resized = false;
        let soon = Instant::now() + Duration::from_millis(2);
        let rows: Vec<_> = self.drawn_rows().into_iter().filter(|m| drawn::owner(m.1).is_some_and(|id| stale.contains(&id)) || drawn::due(m.1, drawn::ROW).is_some_and(|d| d <= soon)).collect();
        for (strip, slot) in rows {
            if self.popping(strip) {
                continue;
            }
            let Some((h, s)) = self.view(strip).map(|v| (v.size.cy, v.scale)) else { continue };
            let at = match done.iter().position(|d| (d.0, d.1, d.2) == (slot, h, s)) {
                Some(i) => i,
                None => {
                    let Some(p) = drawn::picture(slot, row_of(h, s, self.light), &[]) else { continue };
                    done.push((slot, h, s, p.px, p.w));
                    done.len() - 1
                }
            };
            let Some(v) = self.views.get_mut(&(strip.0 as isize)) else { continue };
            if done[at].4 != v.size.cx {
                resized = true;
            } else if v.px != done[at].3 {
                v.px.copy_from_slice(&done[at].3);
                self.push(strip);
            }
        }
        done.into_iter().for_each(|d| give_back(d.3));
        if resized {
            self.paint_sensors();
        } else {
            self.next_drawn();
        }
    }

    /// Some sensor is appearing or leaving.
    fn appearing(&self) -> bool {
        self.views.values().any(|v| !v.presence.is_empty())
    }

    /// Keeps a sensors' widget on every taskbar that shows the sensors.
    fn sync_sensor_strips(&mut self) {
        if MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let mut bars: Vec<HWND> = Vec::new();
        if !self.fallback && !self.strip.0.is_null() {
            if !self.primary_hidden {
                bars.push(self.taskbar);
            }
            bars.extend(self.mirrors.iter().map(|m| m.0));
            // One turned off stays until its sensors have popped out.
            bars.retain(|&b| {
                self.split_devices || self.show_input_method || !drawn::readings().is_empty() || addon_host::reading().is_some() || !addon_host::devices_on_their_own().is_empty() || self.sensor_strips.iter().any(|m| m.0 == b && self.view(m.1).is_some_and(|v| !v.shown.is_empty()))
            });
        }
        // On the main taskbar a child of it, like the devices' widget: it goes behind a game with
        // the taskbar and comes back with it. As a window of its own it flashed over the game and
        // stayed away when the taskbar came up. A segmented taskbar would cut a child off. On the
        // others only while they hide themselves, like the devices' copies there.
        let (taskbar, popup, hides) = (self.taskbar, self.strip_popup, taskbar_autohides());
        let child = |bar: HWND| (if bar == taskbar { !popup } else { hides }) && !segmented(bar);
        let split = self.split_docked();
        let monitors = sections::Monitors::now();
        let mut slots = drawn::slots();
        if self.show_input_method && !slots.contains(&batteryhub::input_method::SLOT) {
            slots.push(batteryhub::input_method::SLOT);
        }
        let main_bar = self.taskbar;
        let wanted = |bar: HWND, choice: &str| match choice {
            "all" => true,
            "main" => bar == main_bar,
            id => monitor_id(bar) == id,
        };
        let device_wanted = |bar: HWND, key: &str| sections::device_monitor(key).is_none_or(|m| wanted(bar, &m));
        for (bar, strip) in std::mem::take(&mut self.sensor_strips) {
            let key = strip.0 as isize;
            let gone = self.device_strips.get(&key).is_some_and(|k| !split.contains(k) || !device_wanted(bar, k)) || self.sensor_kinds.get(&key).is_some_and(|slot| !slots.contains(slot) || !wanted(bar, monitors.of(slot)));
            if !gone && bars.contains(&bar) && (strip_on(bar, strip, child(bar)) || (strip_on(bar, strip, true) && slid_away(bar))) {
                self.sensor_strips.push((bar, strip));
            } else if gone && bars.contains(&bar) && unsafe { IsWindowVisible(strip).as_bool() } && self.view(strip).is_some_and(|v| v.size.cx > 1 && !v.px.is_empty()) {
                // Switched off, or not for this monitor any more: it pops out, then its window goes
                // (mirror_in_step).
                if self.tip_on == strip || self.card_pinned.as_ref().is_some_and(|p| p.1 == strip) {
                    self.hide_tip();
                }
                self.glides.borrow_mut().retain(|g| g.strip != strip);
                self.start_pop(strip, true);
                self.sensor_kinds.remove(&key);
                self.device_strips.remove(&key);
                self.squeezed.borrow_mut().remove(&key);
                self.room_again();
            } else {
                self.drop_sensor_strip(strip);
            }
        }
        // One widget per sensor, so each has a place of its own; one without a reading is hidden.
        let mut added = false;
        for &bar in &bars {
            for key in &split {
                if !self.sensor_strips.iter().any(|m| m.0 == bar && self.device_strips.get(&(m.1.0 as isize)) == Some(key))
                    && device_wanted(bar, key)
                    && let Some(strip) = (if child(bar) { create_strip(bar) } else { create_copy(bar) })
                {
                    self.sensor_strips.push((bar, strip));
                    self.device_strips.insert(strip.0 as isize, key.clone());
                    added = true;
                }
            }
        }
        for bar in bars {
            for &kind in &slots {
                if wanted(bar, monitors.of(kind))
                    && !self.sensor_strips.iter().any(|m| m.0 == bar && self.sensor_kinds.get(&(m.1.0 as isize)) == Some(&kind))
                    && let Some(strip) = (if child(bar) { create_strip(bar) } else { create_copy(bar) })
                {
                    self.sensor_strips.push((bar, strip));
                    self.sensor_kinds.insert(strip.0 as isize, kind);
                    added = true;
                }
            }
        }
        if added {
            self.paint_sensors();
        }
        self.place_sensors();
    }

    /// Places the sensors' widgets.
    fn place_sensors(&mut self) {
        for (bar, strip) in self.sensor_strips.clone() {
            self.place_widget(bar, strip);
        }
    }

    fn drop_sensor_strip(&mut self, strip: HWND) {
        if self.tip_on == strip || self.card_pinned.as_ref().is_some_and(|p| p.1 == strip) {
            self.hide_tip();
        }
        self.mirror_in.retain(|(h, _, _)| *h != strip);
        self.glides.borrow_mut().retain(|g| g.strip != strip);
        self.views.remove(&(strip.0 as isize));
        self.sensor_kinds.remove(&(strip.0 as isize));
        self.device_strips.remove(&(strip.0 as isize));
        self.squeezed.borrow_mut().remove(&(strip.0 as isize));
        self.room_again();
        if is_our_strip(strip) {
            unsafe {
                let _ = DestroyWindow(strip);
            }
        }
    }

    /// DPI scale, orientation and size of the taskbar `bar` (what its widget is rendered for).
    fn bar_target(&self, bar: HWND) -> Target {
        let dpi = unsafe { GetDpiForWindow(bar) };
        let s = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let mut c = RECT::default();
        unsafe {
            let _ = GetClientRect(bar, &mut c);
        }
        let (w, h) = (c.right - c.left, c.bottom - c.top);
        let vertical = if bar == self.taskbar { self.vertical } else { h > w };
        Target { s, vertical, extent: if vertical { w } else { h }, shift_y: self.shown_offset_y() }
    }

    /// The fonts of the strip (icons, bolt, text, connection icon, and the smaller speeds' text)
    /// for DPI scale `s`.
    fn strip_fonts(&mut self, s: f32) -> (HFONT, HFONT, HFONT, HFONT, HFONT, HFONT) {
        let all = |f: &Fonts| (f.icons, f.bolt, f.text, f.badge_icon, f.caption, f.speed);
        if s == self.scale() {
            self.ensure_fonts();
            return self.fonts.as_ref().map(all).unwrap_or_default();
        }
        self.fonts_more.retain(|f| f.text_size == self.text_size && f.text_bold == self.text_bold);
        if !self.fonts_more.iter().any(|f| f.scale == s) {
            if self.fonts_more.len() >= 4 {
                self.fonts_more.remove(0);
            }
            self.fonts_more.push(Fonts::new(s, self.text_size, self.text_bold));
        }
        self.fonts_more.iter().find(|f| f.scale == s).map(all).unwrap_or_default()
    }

    /// Icon font of the ring style for DPI scale `s` (kept per scale).
    fn ring_font(&mut self, s: f32) -> HFONT {
        if let Some(&(_, f)) = self.ring_fonts.iter().find(|(k, _)| *k == s) {
            return f;
        }
        let f = make_font((13.0 * s).round() as i32, 400, "Segoe Fluent Icons", "Segoe MDL2 Assets", 0);
        self.ring_fonts.push((s, f));
        f
    }

    /// The mask of the level `text` (of the value `value`), its changed digits sliding in.
    fn level_mask(&mut self, id: &str, text: &str, value: i32, font: HFONT, light: bool) -> Mask {
        let text = if self.hide_sign { text.replace('%', "") } else { text.to_string() };
        let text = text.as_str();
        let now = Instant::now();
        let c = self.digits.entry(id.to_string()).or_insert_with(|| Change { from: text.into(), to: text.into(), up: false, at: now });
        // The value is kept beside the text: whether it went up.
        let last = self.digit_values.insert(id.to_string(), value).unwrap_or(value);
        if c.to != text {
            c.up = value >= last;
            c.from = std::mem::replace(&mut c.to, text.into());
            c.at = now;
        }
        let new = mask(text, font, light);
        if !c.going(now) {
            return new;
        }
        let (from, up, p) = (c.from.clone(), c.up, c.progress(now));
        slide_mask(&mask(&from, font, light), &new, up, p)
    }

    /// Some level is still on its way to a new value.
    fn levels_changing(&self) -> bool {
        let now = Instant::now();
        self.digits.values().any(|c| c.going(now)) || self.rings.values().any(|c| c.going(now))
    }

    /// No device's level or ring is on its way.
    fn only_sensors_moving(&self) -> bool {
        let now = Instant::now();
        self.ring_charge.is_empty() && only_sensors_move(&self.digits, now) && only_sensors_move(&self.rings, now)
    }

    /// Ms until the parts `keys` of a window off the taskbar look different by themselves: at once
    /// while an icon, a level or a ring is on its way, slower for the charging light.
    fn next_change(&self, keys: &[String]) -> Option<u32> {
        let now = Instant::now();
        let on_its_way = |all: bool| {
            if all { self.levels_changing() } else { !only_sensors_move(&self.digits, now) || !only_sensors_move(&self.rings, now) }
        };
        let of_device = |k: &String| k == "devices" || k.starts_with("dev:");
        let coming = || self.sliding() || !self.presence.is_empty() || self.appearing();
        let changes = |k: &String| if of_device(k) { on_its_way(false) || self.ring_charge_animating() || self.badge_at.is_some() || coming() } else { on_its_way(true) || coming() };
        let mut own = keys.iter().filter(|k| !drawn::draws(k));
        if own.clone().any(changes) {
            return Some(16);
        }
        let charges = |k: &String| match k.strip_prefix("dev:") {
            Some(key) => self.devices.get(key).is_some_and(|t| t.status.shows_charging()),
            None => k == "devices" && self.charging_shown(),
        };
        (self.charge_anim && own.any(charges)).then_some(CHARGE_FRAME_MS)
    }

    /// One frame of levels on their way. The sensors change every two seconds: while only theirs
    /// are moving, only their widgets are drawn again.
    fn paint_levels(&mut self) {
        self.level_frame = true;
        if self.only_sensors_moving() {
            self.paint_sensors();
        } else {
            self.paint();
        }
        self.level_frame = false;
    }

    fn dev_look(&mut self, key: &str) -> DevLook {
        if self.level_frame
            && let Some(l) = self.dev_looks.get(key)
        {
            return l.clone();
        }
        let l = DevLook {
            threshold: settings::threshold(SETTINGS_KEY, key),
            red_icon: settings::red_icon(SETTINGS_KEY, key),
            glow: settings::glow(SETTINGS_KEY, key),
            color: settings::icon_color(SETTINGS_KEY, key),
            icon: settings::icon_file(SETTINGS_KEY, key),
            buds: settings::buds_style(SETTINGS_KEY, key),
        };
        self.dev_looks.insert(key.to_string(), l.clone());
        l
    }

    /// The pieces of every item (icon, level, bolt) drawn for DPI scale `s`.
    /// Earbuds with both buds out in a layout of the device menu: the layers of their one picture.
    /// `colors` = (normal, icon's own); `low` per bud. In ring style: a ring for each bud.
    fn buds_layers(
        &mut self,
        d: &DeviceStatus,
        style: settings::BudsStyle,
        low: (bool, bool),
        band: [Option<COLORREF>; 2],
        own: COLORREF,
        s: f32,
    ) -> Vec<BudsLayer> {
        use settings::BudsStyle;
        let Some(b) = d.buds else { return Vec::new() };
        let px = |v: f32| (v * s).round() as i32;
        let light = self.light;
        let fg = if light { rgb(0, 0, 0) } else { rgb(255, 255, 255) };
        let red = ui::low_color(light);
        let (icons, _, text, _, _, _) = self.strip_fonts(s);
        // In ring style "apart" is a ring for each bud; the bar layouts look as they are named.
        let ring = self.ring && style == BudsStyle::Apart;
        let font = if ring { self.ring_font(s) } else { icons };
        let full = device_icon(d, font, light);
        let sides = [("L", b.left, b.left_charging, low.0), ("R", b.right, b.right_charging, low.1)];
        // "Colour by level" decides when it is on; otherwise red when low.
        let level_tint = |n: usize, low: bool, normal: COLORREF| band[n].unwrap_or(if low { red } else { normal });
        let bar_color = |n: usize, level: i32, low: bool| {
            if let Some(c) = band[n] {
                c
            } else if low {
                red
            } else if level <= 30 {
                if light { rgb(190, 130, 0) } else { rgb(255, 205, 60) }
            } else {
                ui::charging_color(light)
            }
        };
        let mut out: Vec<BudsLayer> = Vec::new();
        let mut x = 0;
        if ring {
            for (n, &(name, level, charging, low)) in sides.iter().enumerate() {
                let dpx = px(28.0);
                let fill = ring_step(&mut self.rings, &format!("{}/{name}", d.key), level as f32 / 100.0, Instant::now());
                let (base, arc) = ring_masks_with(&half_mask(&full, n == 1), dpx, (2.5 * s).max(2.0), ring_fill_fraction(fill, 0.0), 0.0, 1.0);
                let arc_color = if charging { ui::charging_color(light) } else { level_tint(n, low, own) };
                out.push((base, x, -dpx / 2, if low { red } else { own }, 255));
                out.push((arc, x, -dpx / 2, arc_color, 255));
                x += dpx + px(3.0);
                if self.ring_percent {
                    let m = self.level_mask(&format!("{}/{name}", d.key), &format!("{level}%"), level, text, light);
                    let w = m.w;
                    out.push((m.clone(), x, -m.h / 2, level_tint(n, low, fg), 255));
                    x += w + px(5.0);
                }
            }
            return out;
        }
        if style == BudsStyle::Lines {
            let icon_color = if low.0 || low.1 { red } else { own };
            out.push((full.clone(), 0, -full.h / 2, icon_color, 255));
            x = full.w + px(5.0);
            let letters = sides.map(|l| mask(&tr(l.0), text, light));
            let levels = sides.map(|l| self.level_mask(&format!("{}/{}n", d.key, l.0), &l.1.to_string(), l.1, text, light));
            let (letter_w, level_w) = (letters[0].w.max(letters[1].w), levels[0].w.max(levels[1].w));
            let row = letters.iter().chain(&levels).map(|m| m.h).max().unwrap_or(0);
            let (bar_x, bar_w, bar_h) = (x + letter_w + px(5.0), px(24.0), px(3.0).max(2));
            for (n, ((letter, level_text), &(_, level, _, low))) in letters.into_iter().zip(levels).zip(&sides).enumerate() {
                let middle = if n == 0 { -(row / 2 + px(1.0)) } else { row - row / 2 + px(1.0) };
                let level_x = bar_x + bar_w + px(5.0) + level_w - level_text.w;
                out.push((letter.clone(), x, middle - letter.h / 2, fg, 170));
                out.push((bar_mask(bar_w, bar_h), bar_x, middle - bar_h / 2, fg, 70));
                out.push((bar_mask((bar_w * level / 100).max(bar_h), bar_h), bar_x, middle - bar_h / 2, bar_color(n, level, low), 255));
                out.push((level_text.clone(), level_x, middle - level_text.h / 2, level_tint(n, low, fg), 255));
            }
            return out;
        }
        for (n, &(name, level, _, low)) in sides.iter().enumerate() {
            let icon = half_mask(&full, n == 1);
            let icon_w = icon.w;
            out.push((icon, x, -full.h / 2, if low { red } else { own }, 255));
            x += icon_w + px(3.0);
            let m = self.level_mask(&format!("{}/{name}", d.key), &format!("{level}%"), level, text, light);
            let (w, h) = (m.w, m.h);
            if style == BudsStyle::Bars {
                let (bar_h, gap) = (px(3.0).max(2), px(3.0));
                let top = -(h + gap + bar_h) / 2;
                out.push((m, x, top, level_tint(n, low, fg), 255));
                out.push((bar_mask(w, bar_h), x, top + h + gap, fg, 70));
                out.push((bar_mask((w * level / 100).max(bar_h), bar_h), x, top + h + gap, bar_color(n, level, low), 255));
            } else {
                out.push((m, x, -h / 2, level_tint(n, low, fg), 255));
            }
            x += w + px(8.0);
        }
        out
    }

    fn pieces(&mut self, items: &[Item], s: f32, vertical: bool) -> Vec<Piece> {
        let px = |v: f32| (v * s).round() as i32;
        let light = self.light;
        // Same colours, fonts and spacing as the original C++ widget.
        let fg = if light { rgb(0, 0, 0) } else { rgb(255, 255, 255) };
        let red = ui::low_color(light);
        let (icons, bolt, text, badge_icon_font, caption_font, speed_font) = self.strip_fonts(s);
        // Two devices of one kind look alike: each gets a few letters of its name (#1026). Not in the
        // ring style, where there is no room inside the ring, nor on a vertical taskbar.
        let captions = if self.captions_off || self.ring || vertical { HashMap::new() } else { item_captions(items) };
        // The drops are drawn for a short while after the menu toggle even when they are being
        // turned off, so they fade out instead of vanishing in one frame. A fade never scales or
        // blurs the tiny mark (which made it disappear in earlier builds).
        let badge_step = self.badge_at.map(|(at, showing)| badge_progress(at.elapsed().as_secs_f32() * 1000.0, showing));
        let badge_fade = if self.connection_icons {
            badge_step.unwrap_or(1.0)
        } else {
            badge_step.unwrap_or(0.0)
        };
        // Ring style: the icon a size between the strip's icons and the bolt, to fit inside the ring.
        let ring_font = if self.ring { self.ring_font(s) } else { bolt };
        let mut pieces: Vec<Piece> = Vec::new();
        for (i, it) in items.iter().enumerate() {
            let Some(d) = &it.dev else {
                if it.key == REFRESH_KEY {
                    // Refresh started from the menu: a small refresh glyph until it finishes.
                    pieces.push(Piece::new(Some(i), mask("\u{E72C}", bolt, light), fg, 170, 0));
                } else {
                    // Battery-unknown glyph, so there is always something to right-click.
                    pieces.push(Piece::new(Some(i), mask("\u{E996}", icons, light), fg, 110, 0));
                }
                continue;
            };
            // "One percentage": earbuds are drawn as one device at the lower level (#881).
            let kept = self.dev_look(&d.key);
            let lowest = lowest_bud(d).filter(|_| kept.buds == settings::BudsStyle::Lowest);
            let d = lowest.as_ref().unwrap_or(d);
            let alpha = if d.asleep || d.awaiting_report { 120 } else { 255 };
            // Red at or below this device's own warning level (right-click menu, default 15%);
            // earbuds by each bud's own level. The icon too when the device's menu asks for it.
            // An add-on's reading is no battery: its percent is a load, never "low".
            let threshold = kept.threshold;
            let low = !d.is_system() && settings::is_low(d, threshold);
            let buds_low = settings::buds_low(d, threshold);
            let red_icon = kept.red_icon;
            let tint = |on: bool| if on { red } else { fg };
            // "Colour by level": a level (and a ring's arc) in its band's colour; the icon keeps its own.
            let bands = self.level_colors && !d.is_system();
            let band_tint = |band: Option<settings::LevelBand>, low: bool| match band.filter(|_| bands) {
                Some(b) => ui::band_color(b, light),
                None => tint(low),
            };
            // The icon in its own colour (menu: Icon colour), red over it when asked for.
            let own = settings::icon_rgb(kept.color, d.vid).map(|(r, g, b)| rgb(r, g, b)).unwrap_or(fg);
            let icon_tint = |on: bool| if red_icon && on { red } else { own };
            // Lightning bolt on power: green while charging, blue once it reached 100%.
            let bolt_color = ui::bolt_color(d, light);
            let mark = bolt_color.is_some();
            let glow = kept.glow;
            // On a corner of the ring, with no room of its own; beside the level in the other styles,
            // where its room goes at once, so that what stands beside the widget closes up with it.
            let mut badge = (badge_fade > 0.0 && (self.ring || self.connection_icons)).then(|| badge_mask(&d.via, &d.name, d.hw.map(|h| h.0), badge_icon_font, light)).flatten();
            let beside = (alpha as f32 * badge_fade * 0.65).round() as u32;
            // Earbuds in a layout of their own (device menu). A vertical taskbar is too narrow.
            let style = if vertical || d.kind != DeviceKind::Earbuds { Default::default() } else { kept.buds };
            if style != settings::BudsStyle::Together && d.percent >= 0 && d.buds.is_some_and(|b| b.left >= 0 && b.right >= 0) {
                let (l, r) = settings::bud_bands(d, threshold).filter(|_| bands).unwrap_or_default();
                let band = [l, r].map(|b| b.map(|b| ui::band_color(b, light)));
                let layers = self.buds_layers(d, style, buds_low.unwrap_or((low, low)), band, own, s);
                let gap = if self.ring { px(4.0) } else if mark || badge.is_some() { px(2.0) } else { 0 };
                let mut piece = Piece::block(Some(i), &layers, alpha, gap);
                if self.ring
                    && let Some(b) = badge.take()
                {
                    // On its first ring.
                    piece = piece.with_badge(b, px(28.0), badge_fade, s);
                }
                pieces.push(piece);
                if let Some(b) = badge {
                    pieces.push(Piece::new(Some(i), b, fg, beside, px(2.0)));
                }
                // In ring style a charging bud's ring is already green.
                if let Some(c) = bolt_color.filter(|_| !self.ring) {
                    pieces.push(Piece::new(Some(i), mask("\u{E945}", bolt, light), c, alpha, 0));
                }
                continue;
            }
            if d.kind == DeviceKind::InputMethod {
                let icon_gap = if vertical { px(2.0) } else { px(4.0) };
                let mut icon = match custom_piece(Some(i), kept.icon.as_deref(), px(24.0), own, alpha, icon_gap) {
                    Some(p) => p,
                    None => Piece::new(Some(i), device_icon(d, icons, light), own, alpha, icon_gap),
                };
                icon.glow = glow;
                pieces.push(icon);
                pieces.push(Piece::new(Some(i), mask(&d.level(), text, light), fg, alpha, 0));
                continue;
            }
            if let Some(r) = drawn::reading(&d.key).filter(|r| r.percent.is_none()) {
                if r.text.contains('\n') {
                    // One picture of its own, so the compact style leaves it as it is; there the
                    // block is as tall as the other items' icon and level lines together. A vertical
                    // taskbar has the compact style's two lines everywhere, so it reuses it.
                    let compact = (vertical || self.compact) && !self.ring && !self.show_bar && !self.percent_off && items.len() > 1;
                    let font = if compact { text } else { speed_font };
                    let height = compact.then(|| {
                        let icon_h = mask(&DeviceKind::Mouse.glyph().to_string(), icons, light).h.max(8);
                        icon_h + 1 + mask("88%", text, light).h
                    });
                    let mut piece = Piece::new(Some(i), reading_lines(&r, font, light, height), own, alpha, 0);
                    piece.whole = true;
                    pieces.push(piece);
                    continue;
                }
                let value = sensor_mask(self.level_mask(&d.key, &r.text, r.fill.unwrap_or(0), text, light), &r.text, text, light);
                let Some(fill) = r.fill.filter(|_| self.ring) else {
                    let mut icon_piece = match custom_piece(Some(i), kept.icon.as_deref(), px(24.0), own, alpha, px(5.0)) {
                        Some(p) => p,
                        None => Piece::new(Some(i), device_icon(d, icons, light), own, alpha, px(5.0)),
                    };
                    icon_piece.glow = glow;
                    pieces.push(icon_piece);
                    pieces.push(Piece::new(Some(i), value, tint(r.hot), alpha, 0));
                    continue;
                };
                // In ring style the ring shows how far it is; the reading and its label stand beside it.
                let color = if r.hot { red } else { own };
                let view = if r.label.is_empty() { drawn::ICON } else { drawn::BARE };
                let (base, arc) = ring_masks_with(&reading_icon(d, view, ring_font, light), px(28.0), (2.5 * s).max(2.0), fill as f32 / 100.0, 0.0, 1.0);
                let mut p = Piece::new(Some(i), base, icon_tint(r.hot), alpha, px(4.0));
                p.second = Some((arc, color));
                p.glow = glow;
                pieces.push(p);
                let label = (!r.label.is_empty()).then(|| mask(&r.label, caption_font, light));
                let beside = match (r.beside, label) {
                    (true, Some(label)) => Some(stack_masks(&value, &label, px(2.0))),
                    (true, None) => Some(value),
                    (false, label) => label,
                };
                pieces.extend(beside.map(|m| Piece::new(Some(i), m, color, alpha, 0)));
                continue;
            }
            if let Some(said) = addon_host::device_said(&d.key) {
                // An add-on's device. Its second state fades the icon over to the red, other one; in
                // ring style the ring around it empties, and fills again on the way back.
                let t = ring_step(&mut self.rings, &d.key, said.alt as u8 as f32, Instant::now());
                let own = said.icon.and_then(|i| i.1).map_or(own, |c| rgb((c >> 16) as u8, (c >> 8) as u8, c as u8));
                let mix = |shift: u32| ((((own.0 >> shift) & 0xFF) as f32 * (1.0 - t) + ((red.0 >> shift) & 0xFF) as f32 * t).round() as u32) << shift;
                let color = windows::Win32::Foundation::COLORREF(mix(0) | mix(8) | mix(16));
                // Both glyphs in one box: the other one may be wider, and the widget would jump.
                let font = if self.ring { ring_font } else { icons };
                let [on, off] = [false, true].map(|alt| said_icon(d, &said, alt, font, light));
                let (bw, bh) = (on.w.max(off.w), on.h.max(off.h));
                let from = if t < 0.5 { on } else { off };
                let mut icon = Mask { w: bw, h: bh, a: vec![0; (bw * bh) as usize] };
                for y in 0..from.h {
                    let (to, at) = (((y + (bh - from.h) / 2) * bw + (bw - from.w) / 2) as usize, (y * from.w) as usize);
                    icon.a[to..to + from.w as usize].copy_from_slice(&from.a[at..at + from.w as usize]);
                }
                if said.alt_icon.is_some() {
                    let shown = (1.0 - 2.0 * t).abs();
                    for a in &mut icon.a {
                        *a = (*a as f32 * shown).round() as u8;
                    }
                }
                let volume_text = said.fill.filter(|_| !self.percent_off && !self.ring);
                let mut p = if self.ring {
                    let volume = said.fill.map_or(1.0, |v| v as f32 / 100.0);
                    let fill = ring_step(&mut self.rings, &format!("{}/volume", d.key), volume, Instant::now());
                    let (base, arc) = ring_masks_with(&icon, px(28.0), (2.5 * s).max(2.0), fill * (1.0 - t), 0.0, 1.0);
                    let mut p = Piece::new(Some(i), base, color, alpha, px(4.0));
                    p.second = Some((arc, color));
                    p
                } else {
                    Piece::new(Some(i), icon, color, alpha, px(if volume_text.is_some() { 5.0 } else { 2.0 }))
                };
                p.glow = glow;
                pieces.push(p);
                // The value beside it when the widget shows percentages.
                if !self.ring && let Some(v) = volume_text {
                    let m = self.level_mask(&format!("{}/volume", d.key), &format!("{v}%"), v, text, light);
                    pieces.push(Piece::new(Some(i), m, if t > 0.5 { color } else { fg }, alpha, 0));
                }
                continue;
            }
            let is_sys = d.is_system();
            let show_bar = self.show_bar && !is_sys;
            // A level that is unknown is said with its "?", never by an empty bar or ring alone.
            let show_pct = if self.ring { self.ring_percent } else { !self.percent_off || is_sys } || (d.percent < 0 && (self.ring || show_bar))
                // "One percentage" is a layout about the number: shown in ring style too.
                || lowest.is_some();
            let has_right = show_pct || show_bar;
            if self.ring && d.percent < 0 {
                // Ring style without a level: faint ring alone reads as 0%, so "?" (or bar) follows.
                let dpx = px(28.0);
                let thick = (2.5 * s).max(2.0);
                let ring_gap_after = if has_right { px(4.0) } else { 0 };
                let icon = device_icon(d, ring_font, light);
                let p = custom_ring_piece(Some(i), kept.icon.as_deref(), dpx, thick, 0.0, 0.0, 1.0, 0.0, own, own, alpha, ring_gap_after)
                    .unwrap_or_else(|| {
                        let (base, _) = ring_masks_with(&icon, dpx, thick, 0.0, 0.0, 1.0);
                        let mut p = Piece::new(Some(i), base, own, alpha, ring_gap_after);
                        p.glow = glow;
                        p
                    });
                pieces.push(p);
            } else if self.ring {
                // Ring style: the icon inside a ring filled clockwise to the level. On power the
                // top segment moves aside (with round ends), the unfilled remainder fades away and
                // a bolt takes the gap; unplugging plays the same animation backwards.
                let on_power = d.shows_charging() || d.shows_full();
                let now = Instant::now();
                let (open, fill, animating) = self.ring_charge_state(&d.key, on_power, d.percent, now);
                let base_color = match settings::level_band(d, threshold).filter(|_| bands) {
                    Some(b) => ui::band_color(b, light),
                    None if low => red,
                    None => own,
                };
                // Green while charging, blue at 100%, and a blue -> normal fade on unplug.
                let ring_color = self.ring_color(&d.key, d, light, base_color, now, animating);
                if !animating {
                    self.ring_charge.remove(&d.key);
                }
                let dpx = px(28.0);
                let thick = (2.5 * s).max(2.0);
                let gap = RING_GAP * open;
                let ring_gap_after = if has_right { px(if show_bar { 6.0 } else { 5.0 }) } else { px(4.0) };
                let fill = ring_step(&mut self.rings, &d.key, fill, now);
                let draw_frac = ring_fill_fraction(fill, gap);
                let icon = device_icon(d, ring_font, light);
                let p = custom_ring_piece(Some(i), kept.icon.as_deref(), dpx, thick, draw_frac, gap, 1.0, open, icon_tint(low), ring_color, alpha, ring_gap_after)
                    .unwrap_or_else(|| {
                        let (base, mut arc) = ring_masks_with(&icon, dpx, thick, draw_frac, gap, 1.0);
                        if open > 0.0 {
                            let bolt = ring_bolt_mask(&icon, dpx, thick, gap, open);
                            for (v, a) in arc.a.iter_mut().zip(&bolt.a) {
                                *v = (*v).max(*a);
                            }
                        }
                        let mut p = Piece::new(Some(i), base, icon_tint(low), alpha, ring_gap_after);
                        p.second = Some((arc, ring_color));
                        p.glow = glow;
                        p
                    });
                pieces.push(p);
            } else {
                let icon_gap = if has_right { px(if show_bar { 6.0 } else { 5.0 }) } else if mark || badge.is_some() { px(2.0) } else { 0 };
                let mut icon_piece = match custom_piece(Some(i), kept.icon.as_deref(), px(24.0), icon_tint(low), alpha, icon_gap) {
                    Some(p) => p,
                    None => {
                        let mut icon = device_icon(d, icons, light);
                        if let Some(c) = captions.get(&i) {
                            icon = captioned(&icon, &mask(c, caption_font, light));
                        }
                        match buds_low {
                            // Each bud of the drawn earbuds in its own colour (left bud in the left half).
                            Some((l, r)) if d.kind == DeviceKind::Earbuds => {
                                let half = icon.w / 2;
                                Piece::split(Some(i), icon, half, false, (icon_tint(l), icon_tint(r)), alpha, icon_gap)
                            }
                            _ => Piece::new(Some(i), icon, icon_tint(low), alpha, icon_gap),
                        }
                    }
                };
                icon_piece.glow = glow;
                pieces.push(icon_piece);
            }
            let trailing_bolt = bolt_color.filter(|_| !self.ring);
            if self.ring
                && let Some(b) = badge.take()
                && let Some(ring) = pieces.pop()
            {
                pieces.push(ring.with_badge(b, px(28.0), badge_fade, s));
            }
            let gap = if trailing_bolt.is_some() || badge.is_some() { px(2.0) } else { 0 };
            let both = d.buds.filter(|b| d.percent >= 0 && b.left >= 0 && b.right >= 0);
            let bar_color = if d.is_full() {
                ui::full_color(light)
            } else if d.is_charging() {
                ui::charging_color(light)
            } else {
                band_tint(settings::level_band(d, threshold), low)
            };
            if show_pct && show_bar {
                let (m, text_color) = match both {
                    Some(b) => {
                        let t = format!("{}% {}%", b.left, b.right);
                        let c = band_tint(settings::level_band(d, threshold), low);
                        (self.level_mask(&d.key, &t, b.left + b.right, text, light), c)
                    }
                    None => {
                        let t = d.level();
                        let c = band_tint(settings::level_band(d, threshold), low);
                        let m = if d.percent < 0 { mask(&t, text, light) } else { sensor_mask(self.level_mask(&d.key, &t, d.percent, text, light), &t, text, light) };
                        (m, c)
                    }
                };
                let bar_w = m.w.max(px(if vertical { 28.0 } else { 40.0 }));
                let bar_h = px(3.0).max(2);
                let vgap = px(if vertical { 3.0 } else { 6.0 }).max(3);
                let text_x = (bar_w - m.w) / 2;
                let bar_y = m.h + vgap;
                let mut layers = vec![(m, text_x, 0, text_color, 255), (bar_mask(bar_w, bar_h), 0, bar_y, fg, 75)];
                if d.percent > 0 {
                    let fill_w = (bar_w * d.percent.clamp(0, 100) / 100).max(bar_h);
                    layers.push((bar_mask(fill_w, bar_h), 0, bar_y, bar_color, 255));
                }
                pieces.push(Piece::block(Some(i), &layers, alpha, gap));
            } else if show_pct {
                let piece = match both {
                    // Earbuds with both buds out: each bud's own level, each red on its own. On a
                    // vertical taskbar the two don't fit side by side: left over right.
                    Some(b) => {
                        let (l, r) = buds_low.unwrap_or((low, low));
                        let (lb, rb) = settings::bud_bands(d, threshold).unwrap_or((None, None));
                        let colors = (band_tint(lb, l), band_tint(rb, r));
                        let ml = self.level_mask(&format!("{}/L", d.key), &format!("{}%", b.left), b.left, text, light);
                        let mr = self.level_mask(&format!("{}/R", d.key), &format!("{}%", b.right), b.right, text, light);
                        if vertical {
                            let at = ml.h;
                            Piece::split(Some(i), stack_masks(&ml, &mr, px(1.0)), at, true, colors, alpha, gap)
                        } else {
                            let m = self.level_mask(&d.key, &format!("{}% {}%", b.left, b.right), b.left + b.right, text, light);
                            let at = ml.w + (m.w - ml.w - mr.w).max(0) / 2;
                            Piece::split(Some(i), m, at, false, colors, alpha, gap)
                        }
                    }
                    None => {
                        let color = band_tint(settings::level_band(d, threshold), low);
                        let t = d.level();
                        // The same width for a level of one digit as of two: no jump at 9 %, 10 %.
                        let level = if d.percent < 0 { mask(&t, text, light) } else { sensor_mask(self.level_mask(&d.key, &t, d.percent, text, light), &t, text, light) };
                        Piece::new(Some(i), level, color, alpha, gap)
                    }
                };
                pieces.push(piece);
            } else if show_bar {
                let bar_w = px(if vertical { 28.0 } else { 38.0 });
                let bar_h = px(4.0).max(3);
                let mut layers = if d.levels > 1 {
                    // A device that says its level in steps: one segment for each.
                    segmented_bar(bar_w, bar_h, d.levels as i32, d.percent, fg, bar_color)
                } else {
                    vec![(bar_mask(bar_w, bar_h), 0, 0, fg, 75)]
                };
                if d.percent > 0 && d.levels <= 1 {
                    let fill_w = (bar_w * d.percent.clamp(0, 100) / 100).max(bar_h);
                    layers.push((bar_mask(fill_w, bar_h), 0, 0, bar_color, 255));
                }
                pieces.push(Piece::block(Some(i), &layers, alpha, gap));
            }
            if let Some(b) = badge {
                pieces.push(Piece::new(Some(i), b, fg, beside, if trailing_bolt.is_some() { px(2.0) } else { 0 }));
            }
            if let Some(c) = trailing_bolt {
                pieces.push(Piece::new(Some(i), mask("\u{E945}", bolt, light), c, alpha, 0));
            }
        }
        pieces
    }

    /// Renders one widget for `t` into `v` (pixels, size, hit ranges, animations). `strip` is its
    /// window (the device held by the mouse is drawn there only).
    fn render(&mut self, v: &mut View, items: Vec<Item>, t: Target, strip: HWND) {
        let drag_here = self.drag.is_some() && strip == self.drag_on;
        let key = strip.0 as isize;
        let (own_ring, own_ring_percent, own_show_bar) = (self.ring, self.ring_percent, self.show_bar);
        let known = self.level_frame && self.full_w.contains_key(&key) && self.levels_changing();
        if !(own_ring && !own_ring_percent && !own_show_bar) && !t.vertical && self.squeezed.borrow().contains_key(&key) {
            // How wide it would be as chosen (it goes back to that as soon as that fits).
            if !known {
                let pieces = self.pieces(&items, t.s, false);
                let full = self.render_row(None, &pieces, &items, t.extent, t.s, t.shift_y, false, self.row_padding(strip));
                self.full_w.insert(key, full);
            }
            self.ring = true;
            self.ring_percent = false;
            self.show_bar = false;
        }
        let pieces = self.pieces(&items, t.s, t.vertical);
        if t.vertical {
            let w = t.extent.clamp((32.0 * t.s).round() as i32, (160.0 * t.s).round() as i32);
            self.render_column(v, &pieces, &items, w, t.s, drag_here);
        } else {
            self.render_row(Some(v), &pieces, &items, t.extent, t.s, t.shift_y, drag_here, self.row_padding(strip));
        }
        self.ring = own_ring;
        self.ring_percent = own_ring_percent;
        self.show_bar = own_show_bar;
        v.scale = t.s;
        v.vertical = t.vertical;
        v.lit = if strip == self.hovered { lit_pixels(v, self.hover_item, self.light) } else { Vec::new() };
        v.items = items;
        v.ring_width = None;
    }

    /// Measure the rings for this frame before deciding whether to display them.
    fn ring_width(&mut self, strip: HWND, bar: HWND, look: Look) -> Option<i32> {
        let view = self.view_mut(strip)?;
        if view.ring_width.is_some() {
            return view.ring_width;
        }
        let items = std::mem::take(&mut view.items);
        let t = self.bar_target(bar);
        let rings = Look { ring: true, ring_percent: false, show_bar: false, ..look };
        let width = self.with_look(&rings, |a| {
            let pieces = a.pieces(&items, t.s, false);
            a.render_row(None, &pieces, &items, t.extent, t.s, t.shift_y, false, a.row_padding(strip))
        });
        let view = self.view_mut(strip)?;
        view.items = items;
        view.ring_width = Some(width);
        Some(width)
    }

    /// Space at both ends of a horizontal strip.
    fn row_padding(&self, strip: HWND) -> f32 {
        // Explorer already supplies space on either side of a centered notification-area strip.
        if self.use_tray_space && strip == self.strip { 4.0 } else { 8.0 }
    }

    /// Whether the widget fits at client `left`, `top` of `bar`, or is waiting for a room check.
    #[allow(clippy::too_many_arguments)]
    fn fits_at(&self, bar: HWND, br: RECT, left: i32, top: i32, w: i32, right: i32, lay: &Layout, shown: bool) -> Option<bool> {
        let mut x0 = POINT { x: left, y: top };
        from_bar(bar, &mut x0);
        if x0.x + w > right {
            return Some(false);
        }
        // Put there with the mouse: stays there.
        if lay.side == SIDE_FREE {
            return Some(true);
        }
        let age = if lay.side != SIDE_RIGHT { ROOM_LEFT_AGE } else { ROOM_AGE };
        batteryhub::tray_probe::room(bar, br, x0.x, x0.x + w, self.main, WM_TRAY_PROBED, age, shown)
    }

    /// Whether the widget in `strip` fits in the user's style or as rings.
    #[allow(clippy::too_many_arguments)]
    fn room_or_squeeze(&mut self, strip: HWND, bar: HWND, br: RECT, left: i32, top: i32, w: i32, right: i32, s: f32, lay: &Layout) -> Option<bool> {
        let key = strip.0 as isize;
        let squeezed = self.squeezed.borrow().contains_key(&key);
        let shown = unsafe { IsWindowVisible(strip).as_bool() };
        let fits = self.fits_at(bar, br, left, top, w, right, lay, shown)?;
        let lk = self.look_for_bar(bar);
        let (now, room) = squeeze_step(!(lk.ring && !lk.ring_percent && !lk.show_bar), squeezed, fits, || {
            if !squeezed {
                if self.is_sensor(strip) {
                    return Some(true);
                }
                let width = self.ring_width(strip, bar, lk)?;
                let left = self.spot_left(strip, bar, br, right, width, s, lay)?;
                return self.fits_at(bar, br, left, top, width, right, lay, shown);
            }
            // Should "fits as rings" and "fits as chosen" ever disagree, it changes at most once in
            // REGROW_AFTER instead of redrawing itself in a loop.
            if self.squeezed.borrow().get(&key).is_some_and(|since| since.elapsed() < REGROW_AFTER) {
                return Some(false);
            }
            let &full = self.full_w.get(&key)?;
            // `shown` false: only a real answer lets it grow again.
            let left = self.spot_left(strip, bar, br, right, full, s, lay)?;
            self.fits_at(bar, br, left, top, full, right, lay, false)
        })?;
        if now != squeezed {
            dbg_log(&format!("widget {key:X}: drawn as rings for lack of room: {now}"));
            if now {
                self.squeezed.borrow_mut().insert(key, Instant::now());
            } else {
                self.squeezed.borrow_mut().remove(&key);
            }
            self.resqueezed.borrow_mut().push(strip);
            unsafe {
                let _ = PostMessageW(Some(self.main), WM_RESQUEEZE, WPARAM(0), LPARAM(0));
            }
        }
        Some(room)
    }

    /// Horizontal taskbar: the devices side by side, `bar_h` high.
    #[allow(clippy::too_many_arguments)]
    fn render_row(&mut self, v: Option<&mut View>, pieces: &[Piece], items: &[Item], bar_h: i32, s: f32, shift_y: f32, drag_here: bool, padding: f32) -> i32 {
        let px = |x: f32| (x * s).round() as i32;
        let light = self.light;
        let h = bar_h.clamp(px(24.0), px(64.0));
        let fg = if light { rgb(0, 0, 0) } else { rgb(255, 255, 255) };
        // The padding comes and goes with the first item and the last one.
        let fmax = items.iter().map(|it| it.f).fold(0.0, f32::max);
        let pad = px(padding) as f32 * fmax;
        let dev_gap = px(14.0) as f32;
        // Lay out: each item at its full width, taking only its share of it (the ones after it
        // follow at once), so a device appearing makes room before it pops in.
        let n = items.len();
        let compact = self.compact && !self.ring && !self.show_bar && !self.percent_off && pieces.iter().all(|p| p.whole || p.m.h * 2 + px(1.0) <= h);
        let mut xs = vec![0i32; pieces.len()];
        let mut ys = vec![None; pieces.len()];
        let mut ranges: Vec<(i32, i32)> = vec![(0, 0); n];
        // Compact: icons and levels differ in height; every device gets the same two lines.
        let (icon_h, row_h) = compact_lines(&pieces.iter().map(|p| (p.dev, if p.whole { 0 } else { p.m.h })).collect::<Vec<_>>());
        let mut x = pad;
        let mut k = 0;
        for i in 0..n {
            if i > 0 {
                x += dev_gap * items[i - 1].f.min(items[i].f);
            }
            let start = x.round() as i32;
            let mut cx = 0;
            let first = k;
            while k < pieces.len() && pieces[k].dev == Some(i) {
                xs[k] = start + cx;
                cx += pieces[k].m.w + if pieces.get(k + 1).is_some_and(|q| q.dev == Some(i)) { pieces[k].gap_after } else { 0 };
                k += 1;
            }
            if compact && k > first + 1 && !pieces[first].whole {
                let icon = &pieces[first];
                let row_start = icon.m.w + icon.gap_after;
                let row_w = cx - row_start;
                // Compact layout puts the small pieces under the icon: keep a connection mark
                // clear of the ring there too.
                let gap = if self.ring { px(10.0) } else { px(1.0) };
                let y = (h - icon_h - gap - row_h) / 2;
                cx = icon.m.w.max(row_w);
                xs[first] = start + (cx - icon.m.w) / 2;
                ys[first] = Some(y + (icon_h - icon.m.h) / 2);
                for j in first + 1..k {
                    xs[j] += (cx - row_w) / 2 - row_start;
                    ys[j] = Some(y + icon_h + gap + (row_h - pieces[j].m.h) / 2);
                }
            }
            ranges[i] = (start, start + cx);
            x += cx as f32 * items[i].f;
        }
        for xk in xs.iter_mut().skip(k) {
            x += px(10.0) as f32 * fmax.min(if n > 0 { 1.0 } else { 0.0 });
            *xk = x.round() as i32;
            x += pieces[k].m.w as f32;
        }
        let w = ((x + pad).round() as i32).max(1);
        let Some(v) = v else { return w };
        // Alpha 1 everywhere: fully transparent pixels of a layered window let clicks fall through.
        let mut cv = Canvas { w, h, px: vec![0x0100_0000; (w * h) as usize] };
        if self.background {
            // Rounded plate in the taskbar's own colour: keeps the text readable on a transparent
            // or restyled taskbar (e.g. TranslucentTB, Windhawk's Taskbar Styler).
            let plate = theme_plate(light);
            cv.round_rect(px(4.0), px(6.0), plate, 235);
        }
        // Each visible device owns its pieces plus half of the gap around them.
        v.hits.clear();
        for (i, it) in items.iter().enumerate() {
            if let Some(vi) = it.vis {
                let from = v.hits.last().map(|h| h.1).unwrap_or(0);
                v.hits.push((from, ranges[i].1 + (dev_gap / 2.0) as i32, vi));
            }
        }
        let keys: Vec<String> = items.iter().map(|it| it.key.clone()).collect();
        let moves = self.motion(v, &keys, &ranges, w, s, drag_here);
        // The dragged device last, over the others.
        let held = |p: &Piece| p.dev.is_some_and(|i| moves[i].2 < 255);
        for pass in [false, true] {
            for ((p, &x), &y) in pieces.iter().zip(&xs).zip(&ys) {
                if held(p) != pass {
                    continue;
                }
                let (off, blur, alpha) = p.dev.map(|i| moves[i]).unwrap_or((0, 0, 255));
                let y0 = (y.unwrap_or((h - p.m.h) / 2) + px(shift_y)).clamp(0, (h - p.m.h).max(0));
                if let Some((m, bx, by, a)) = &p.badge {
                    let there = p.dev.map_or(1.0, |i| items[i].p.clamp(0.0, 1.0));
                    cv.draw(m, x + off + bx, y0 + by, fg, a * alpha / 255 * (there * 255.0) as u32 / 255);
                }
                if p.glow && p.dev.is_some_and(|i| items[i].p >= 1.0) {
                    let r = px(3.0).max(1);
                    cv.draw(&glow_mask(&p.m, r), x + off - r, y0 - r, p.color, p.alpha * alpha / 255);
                }
                if let Some(rgba) = &p.rgba {
                    cv.draw_rgba(rgba, p.m.w, x + off, y0, p.alpha * alpha / 255);
                    continue;
                }
                for (m, color) in p.layers() {
                    if let Some(i) = p.dev
                        && items[i].p < 1.0
                    {
                        let c = ((ranges[i].0 + ranges[i].1) as f32 / 2.0 + off as f32, h as f32 / 2.0);
                        draw_popping(&mut cv, m, (x + off, y0), c, items[i].p, s, color, p.alpha * alpha / 255);
                    } else if blur > 0 {
                        let b = blur_mask(m, blur, true);
                        cv.draw(&b, x + off - blur, y0, color, p.alpha * alpha / 255);
                    } else {
                        cv.draw(m, x + off, y0, color, p.alpha * alpha / 255);
                    }
                }
            }
        }
        if let Some(last) = v.hits.last_mut() {
            last.1 = w;
        }
        self.charge_light(&mut cv, items, &ranges, &moves, false);
        v.size = SIZE { cx: w, cy: h };
        v.px = cv.px;
        w
    }

    /// "Charging animation": the light passing over every charging device that is fully shown.
    fn charge_light(&self, cv: &mut Canvas, items: &[Item], ranges: &[(i32, i32)], moves: &[(i32, i32, u32)], vertical: bool) {
        if !self.charge_anim {
            return;
        }
        let t = (self.charge_t0.elapsed().as_secs_f32() * 1000.0 % CHARGE_SWEEP_MS) / CHARGE_SWEEP_MS;
        for (i, it) in items.iter().enumerate() {
            if let Some(d) = &it.dev
                && d.shows_charging()
                && it.p >= 1.0
            {
                let off = moves.get(i).map_or(0, |m| m.0);
                charge_sweep(cv, ranges[i].0 + off, ranges[i].1 + off, vertical, ui::charging_color(self.light), t);
            }
        }
    }

    /// TIMER_BADGE runs for one pop of the connection badges, after the menu toggle.
    fn sync_badge_timer(&self) {
        unsafe {
            if self.badge_at.is_some() {
                SetTimer(Some(self.main), TIMER_BADGE, 15, None);
            } else {
                let _ = KillTimer(Some(self.main), TIMER_BADGE);
            }
        }
    }

    /// Starts the ring's animation when the new read `s` changes the device's power state.
    fn track_ring_power(&mut self, s: &DeviceStatus, now: Instant) {
        if s.percent < 0 {
            // No level, no gauge: nothing to animate.
            self.ring_charge.remove(&s.key);
            return;
        }
        let was = self.devices.get(&s.key).map(|t| Self::ring_power(&t.status)).unwrap_or(RingPower::Off);
        let now_power = Self::ring_power(s);
        if was != now_power {
            let from = self.ring_charge.get(&s.key).map(|a| a.to).unwrap_or(was);
            self.ring_charge.insert(s.key.clone(), RingAnim { at: now, from, to: now_power });
        }
    }

    /// Colour of the ring and the bolt in its gap while on power.
    fn ring_power_color(d: &DeviceStatus, light: bool) -> COLORREF {
        ui::bolt_color(d, light).unwrap_or_else(|| ui::charging_color(light))
    }

    fn ring_power(d: &DeviceStatus) -> RingPower {
        if d.shows_full() {
            RingPower::Full
        } else if d.shows_charging() {
            RingPower::Charging
        } else {
            RingPower::Off
        }
    }

    fn ring_anim_color(state: RingPower, light: bool, base: COLORREF) -> COLORREF {
        match state {
            RingPower::Off => base,
            RingPower::Charging => ui::charging_color(light),
            RingPower::Full => ui::full_color(light),
        }
    }

    /// Ring colour during a transition. From 100% on unplug it goes straight from blue to the
    /// normal icon colour; charging green is only an endpoint when it actually was the start state.
    fn ring_color(&self, key: &str, d: &DeviceStatus, light: bool, base: COLORREF, now: Instant, animating: bool) -> COLORREF {
        let Some(a) = self.ring_charge.get(key).filter(|_| animating) else {
            return if Self::ring_power(d) == RingPower::Off { base } else { Self::ring_power_color(d, light) };
        };
        let p = (now.saturating_duration_since(a.at).as_secs_f32() * 1000.0 / RING_CHARGE_MS).clamp(0.0, 1.0);
        let eased = p * p * (3.0 - 2.0 * p);
        mix_color(Self::ring_anim_color(a.from, light, base), Self::ring_anim_color(a.to, light, base), eased)
    }

    /// `(open, fill, animating)` for a ring: `open` 0..1 moves the top segment aside and fades in
    /// the bolt. `fill` is always the reported level — the gap does not turn 95% into 100%.
    fn ring_charge_state(&self, key: &str, on_power: bool, percent: i32, now: Instant) -> (f32, f32, bool) {
        let actual = (percent.clamp(0, 100) as f32) / 100.0;
        match self.ring_charge.get(key) {
            None => (if on_power { 1.0 } else { 0.0 }, actual, false),
            Some(a) => {
                let p = (now.saturating_duration_since(a.at).as_secs_f32() * 1000.0 / RING_CHARGE_MS).clamp(0.0, 1.0);
                let eased = p * p * (3.0 - 2.0 * p);
                // Only plugging / unplugging moves the arc. Charging -> full is a colour-only fade.
                let open = match (a.from, a.to) {
                    (RingPower::Off, RingPower::Off) => 0.0,
                    (RingPower::Off, _) => eased,
                    (_, RingPower::Off) => 1.0 - eased,
                    _ => 1.0,
                };
                (open, actual, p < 1.0)
            }
        }
    }

    fn prune_ring_charge(&mut self) {
        let now = Instant::now();
        self.ring_charge.retain(|_, a| now.saturating_duration_since(a.at).as_secs_f32() * 1000.0 < RING_CHARGE_MS);
    }

    fn ring_charge_animating(&self) -> bool {
        let now = Instant::now();
        self.ring_charge.values().any(|a| now.saturating_duration_since(a.at).as_secs_f32() * 1000.0 < RING_CHARGE_MS)
    }

    fn sync_ring_charge_timer(&self) {
        unsafe {
            if self.ring_charge_animating() || self.levels_changing() {
                // A third of the frames when only the sensors move: they do so every two seconds.
                let ms = if self.only_sensors_moving() { 45 } else { 15 };
                SetTimer(Some(self.main), TIMER_RING_CHARGE, ms, None);
            } else {
                let _ = KillTimer(Some(self.main), TIMER_RING_CHARGE);
            }
        }
    }

    /// The charging animation runs while it is on and some shown device is charging.
    fn charging_shown(&self) -> bool {
        let anim = self.charge_anim || self.views.values().any(|v| v.lay.as_ref().is_some_and(|l| l.look.charge_anim));
        anim && !self.fallback && self.connected().iter().any(|d| !self.pool_hidden.contains(&d.key) && d.shows_charging())
    }

    fn sync_charge_timer(&self) {
        unsafe {
            if self.charging_shown() {
                SetTimer(Some(self.main), TIMER_CHARGE, CHARGE_FRAME_MS, None);
            } else {
                let _ = KillTimer(Some(self.main), TIMER_CHARGE);
            }
        }
    }

    /// Vertical taskbar: each device as its icon over its level (the bolt beside the level when it
    /// fits), devices stacked, as wide as the taskbar. Hit ranges are rows (y).
    fn render_column(&mut self, v: &mut View, pieces: &[Piece], items: &[Item], w: i32, s: f32, drag_here: bool) {
        let light = self.light;
        let fg = if light { rgb(0, 0, 0) } else { rgb(255, 255, 255) };
        let px = |x: f32| (x * s).round() as i32;
        let sizes: Vec<(Option<usize>, i32, i32)> = pieces.iter().map(|p| (p.dev, p.m.w, p.m.h)).collect();
        let (pad, dev_gap) = (px(8.0), px(12.0));
        let (placed, full_h, rows) = column_layout(&sizes, w, pad, px(2.0), dev_gap, px(2.0));
        let n = items.len();
        let mut ranges: Vec<(i32, i32)> = vec![(i32::MAX, 0); n];
        for (p, &(_, y, show)) in pieces.iter().zip(&placed) {
            if let (Some(i), true) = (p.dev, show) {
                ranges[i] = (ranges[i].0.min(y), ranges[i].1.max(y + p.m.h));
            }
        }
        // What each item gives back of its height while it appears or leaves: the items below it
        // move up by what the ones above gave back (the column stays on the notification area).
        let fmax = items.iter().map(|it| it.f).fold(0.0, f32::max);
        let mut gone = (1.0 - fmax) * pad as f32;
        let mut shift = vec![0i32; n];
        for i in 0..n {
            shift[i] = gone.round() as i32;
            gone += (1.0 - items[i].f) * (ranges[i].1 - ranges[i].0).max(0) as f32;
            if i + 1 < n {
                gone += (1.0 - items[i].f.min(items[i + 1].f)) * dev_gap as f32;
            }
        }
        let tail = gone.round() as i32;
        let h = (full_h - tail - ((1.0 - fmax) * pad as f32).round() as i32).max(1);
        for (i, r) in ranges.iter_mut().enumerate() {
            *r = (r.0 - shift[i], r.1 - shift[i]);
        }
        let ys: Vec<i32> = pieces.iter().zip(&placed).map(|(p, &(_, y, _))| y - p.dev.map(|i| shift[i]).unwrap_or(tail)).collect();
        let mut hits: Vec<(i32, i32, usize)> = rows.iter().filter_map(|&(a, b, i)| items[i].vis.map(|vi| (a - shift[i], b - shift[i], vi))).collect();
        if let Some(first) = hits.first_mut() {
            first.0 = 0;
        }
        if let Some(last) = hits.last_mut() {
            last.1 = h;
        }
        let mut cv = Canvas { w, h, px: vec![0x0100_0000; (w * h) as usize] };
        if self.background {
            let plate = theme_plate(light);
            cv.round_rect(0, px(6.0), plate, 235);
        }
        let keys: Vec<String> = items.iter().map(|it| it.key.clone()).collect();
        let moves = self.motion(v, &keys, &ranges, h, s, drag_here);
        let held = |p: &Piece| p.dev.is_some_and(|i| moves[i].2 < 255);
        for pass in [false, true] {
            for ((p, &(x, _, show)), &y) in pieces.iter().zip(&placed).zip(&ys) {
                if !show || held(p) != pass {
                    continue;
                }
                let (off, blur, alpha) = p.dev.map(|i| moves[i]).unwrap_or((0, 0, 255));
                if let Some((m, bx, by, a)) = &p.badge {
                    let there = p.dev.map_or(1.0, |i| items[i].p.clamp(0.0, 1.0));
                    cv.draw(m, x + bx, y + off + by, fg, a * alpha / 255 * (there * 255.0) as u32 / 255);
                }
                if p.glow && p.dev.is_some_and(|i| items[i].p >= 1.0) {
                    let r = px(3.0).max(1);
                    cv.draw(&glow_mask(&p.m, r), x - r, y + off - r, p.color, p.alpha * alpha / 255);
                }
                if let Some(rgba) = &p.rgba {
                    cv.draw_rgba(rgba, p.m.w, x, y + off, p.alpha * alpha / 255);
                    continue;
                }
                for (m, color) in p.layers() {
                    if let Some(i) = p.dev
                        && items[i].p < 1.0
                    {
                        let c = (w as f32 / 2.0, (ranges[i].0 + ranges[i].1) as f32 / 2.0 + off as f32);
                        draw_popping(&mut cv, m, (x, y + off), c, items[i].p, s, color, p.alpha * alpha / 255);
                    } else if blur > 0 {
                        cv.draw(&blur_mask(m, blur, false), x, y + off - blur, color, p.alpha * alpha / 255);
                    } else {
                        cv.draw(m, x, y + off, color, p.alpha * alpha / 255);
                    }
                }
            }
        }
        self.charge_light(&mut cv, items, &ranges, &moves, true);
        v.hits = hits;
        v.size = SIZE { cx: w, cy: h };
        v.px = cv.px;
    }

    /// The widget of `strip` (the main taskbar's or a copy's).
    fn view(&self, strip: HWND) -> Option<&View> {
        if strip == self.strip { Some(&self.mv) } else { self.views.get(&(strip.0 as isize)) }
    }

    fn view_mut(&mut self, strip: HWND) -> Option<&mut View> {
        if strip == self.strip { Some(&mut self.mv) } else { self.views.get_mut(&(strip.0 as isize)) }
    }

    /// Whether `strip` is drawn for a vertical taskbar.
    fn strip_vertical(&self, strip: HWND) -> bool {
        self.view(strip).map_or(self.vertical, |v| v.vertical)
    }

    /// The main widget's place and order (every widget's with "Mirror other widgets" on).
    fn main_layout(&self) -> Layout {
        Layout { side: self.side, offset: self.offset, offset_y: self.offset_y, free_x: self.free_x, dock: self.dock, order: self.saved_order.clone(), look: self.main_look() }
    }

    fn main_look(&self) -> Look {
        Look {
            ring: self.ring,
            compact: self.compact,
            background: self.background,
            badges: self.connection_icons,
            charge_anim: self.charge_anim,
            level_colors: self.level_colors,
            percent_off: self.percent_off,
            ring_percent: self.ring_percent,
            show_bar: self.show_bar,
            hidden: self.hidden.clone(),
        }
    }

    /// Whether the widgets of `bar` keep settings of their own.
    fn own_bar(&self, bar: HWND) -> bool {
        !self.mirroring && bar != self.taskbar
    }

    /// The device widget (a copy) on the taskbar `bar` of another monitor.
    fn widget_strip(&self, bar: HWND) -> Option<HWND> {
        self.mirrors.iter().chain(self.parked.iter()).find(|m| m.0 == bar).map(|m| m.1)
    }

    /// The look of the widgets on the taskbar `bar`.
    fn look_for_bar(&self, bar: HWND) -> Look {
        match self.widget_strip(bar) {
            Some(w) if self.own_bar(bar) => self.layout_of(w).look,
            _ => self.main_look(),
        }
    }

    /// Changes the look of the widget the menu was opened on (every widget's while they mirror
    /// the main one). `device` is the one whose "Show on the taskbar" changes, if any.
    fn set_look(&mut self, strip: HWND, device: Option<&str>, f: impl FnOnce(&mut Look)) {
        self.keeping_rows(|a| a.change_look(strip, device, f));
    }

    fn change_look(&mut self, strip: HWND, device: Option<&str>, f: impl FnOnce(&mut Look)) {
        let bar = self.bar_of(strip);
        let also: HashSet<String> = self.hidden.iter().cloned().chain(device.map(str::to_string)).collect();
        match self.widget_strip(bar) {
            Some(w) if self.own_bar(bar) => {
                let mut lay = self.layout_of(w);
                f(&mut lay.look);
                save_layout(&widget_key(bar), &lay);
                settings::set_order(&widget_key(bar), &lay.order);
                save_look(&widget_key(bar), &lay.look, &also);
                if let Some(v) = self.view_mut(w) {
                    v.lay = Some(lay);
                }
            }
            _ => {
                // The other widgets keep what they show: written down before the main one changes.
                if !self.mirroring {
                    let copies: Vec<(HWND, HWND)> = self.mirrors.iter().chain(self.parked.iter()).copied().collect();
                    for (bar, w) in copies {
                        let lay = self.layout_of(w);
                        save_layout(&widget_key(bar), &lay);
                        settings::set_order(&widget_key(bar), &lay.order);
                        save_look(&widget_key(bar), &lay.look, &also);
                        if let Some(v) = self.view_mut(w) {
                            v.lay = Some(lay);
                        }
                    }
                }
                let mut look = self.main_look();
                f(&mut look);
                for (name, (on, was)) in LOOK_VALUES.iter().zip(look.switches().into_iter().zip(self.main_look().switches())) {
                    if on != was {
                        save_dword(name, on as u32);
                    }
                }
                if let Some(device) = device {
                    settings::set_hidden(SETTINGS_KEY, device, look.hidden.contains(device));
                }
                self.apply_look(&look);
                self.hidden = look.hidden;
            }
        }
        self.card_cache.clear();
        self.last_place = Default::default();
        self.paint();
        self.tick();
    }

    /// A new style pops in on every widget it changed (the menu was opened on `strip`): all of
    /// them while they mirror the main one, else those of its taskbar.
    fn pop_changed(&mut self, strip: HWND) {
        let bar = self.bar_of(strip);
        let widgets: Vec<(HWND, HWND)> =
            std::iter::once((self.taskbar, self.strip)).chain(self.mirrors.iter().chain(&self.sensor_strips).copied()).collect();
        for (b, w) in widgets {
            if (self.mirroring || b == bar) && !w.0.is_null() && unsafe { IsWindowVisible(w).as_bool() } {
                self.start_pop(w, false);
            }
        }
    }

    fn apply_look(&mut self, look: &Look) {
        self.ring = look.ring;
        self.compact = look.compact;
        self.background = look.background;
        self.connection_icons = look.badges;
        self.charge_anim = look.charge_anim;
        self.level_colors = look.level_colors;
        self.percent_off = look.percent_off;
        self.ring_percent = look.ring_percent;
        self.show_bar = look.show_bar;
    }

    /// Draws with the look of one widget, the main one's put back afterwards.
    fn with_look<T>(&mut self, look: &Look, draw: impl FnOnce(&mut App) -> T) -> T {
        let main = self.main_look();
        self.apply_look(look);
        let result = draw(self);
        self.apply_look(&main);
        result
    }

    fn set_text_style(&mut self, size: u32, bold: bool) {
        self.text_size = size;
        self.text_bold = bold;
        save_dword("TextSize", size);
        save_dword("TextBold", bold as u32);
        self.fonts = None;
        self.fonts_more.clear();
        self.last_place = Default::default();
        self.paint();
        self.tick();
    }

    /// `strip` is a sensors' widget.
    fn is_sensor(&self, strip: HWND) -> bool {
        self.sensor_strips.iter().any(|m| m.1 == strip)
    }

    /// Registry key of the place of the sensors' widget on `bar`.
    fn sensor_key(&self, bar: HWND) -> String {
        if self.own_bar(bar) { format!("{}\\Sensors", widget_key(bar)) } else { format!("{SETTINGS_KEY}\\Sensors") }
    }

    /// Place and order of the sensors' widget on `bar` (next to the clock until moved).
    fn sensor_layout(&self, bar: HWND) -> Layout {
        let key = self.sensor_key(bar);
        if let Some(lay) = self.sensor_lays.borrow().get(&key) {
            return lay.clone();
        }
        let lay = load_layout_at(&key, &self.main_look()).unwrap_or_default();
        self.sensor_lays.borrow_mut().insert(key, lay.clone());
        lay
    }

    /// Registry key of the place of the sensor widget `strip`.
    /// The `free_x` of the device widget `strip` with the places of the devices that are away closed.
    fn closed_free_x_of(&self, strip: HWND, own: i32) -> i32 {
        let bar = self.bar_of(strip);
        let mut present: Vec<(i32, i32)> = Vec::new();
        let mut me = None;
        let widgets = std::iter::once((self.taskbar, self.strip)).chain(self.mirrors.iter().chain(&self.sensor_strips).copied()).filter(|m| m.0 == bar).map(|m| m.1);
        for h in widgets {
            let (Some(v), lay) = (self.view(h), self.saved_layout_of(h)) else { continue };
            if h != strip && (v.gone || float::is_out(self, h)) || v.size.cx <= 1 || lay.side != SIDE_FREE || lay.dock != 0 {
                continue;
            }
            if h == strip {
                me = Some(present.len());
            }
            present.push((lay.free_x, (v.size.cx as f32 / v.scale.max(0.1)).round() as i32));
        }
        let Some(me) = me else { return own };
        closed_free_x(me, &present, &self.ghost_free_xs(bar), SNAP as i32)
    }

    /// Whether the device `key` is on a widget now, also while it pops out.
    fn on_a_widget(&self, key: &str) -> bool {
        self.visible().iter().any(|s| s.key == key)
            // (In a widget of 1 px nothing is left to pop out.)
            || !self.stands_alone(key) && !(self.split_devices && self.mv.size.cx <= 1) && (self.presence.contains_key(key) || self.shown.iter().any(|s| s.0 == key))
            || self.views.values().any(|v| v.presence.contains_key(key) || v.shown.iter().any(|s| s.0 == key))
    }

    /// The `free_x` the devices that are away had on `bar` (the saved ones), when put by hand.
    fn ghost_free_xs(&self, bar: HWND) -> Vec<i32> {
        let at = bar.0 as isize;
        if let Some((when, list)) = self.ghosts.borrow().get(&at)
            && when.elapsed() < SEEN_FRESH
        {
            return list.clone();
        }
        let look = self.main_look();
        // Every device known, also those not connected for long (the order lists the present ones).
        let mut keys: Vec<String> = self.order.clone();
        keys.extend(settings::known(SETTINGS_KEY).into_iter().map(|k| k.0));
        keys.extend(self.split_home.clone());
        keys.sort();
        keys.dedup();
        let list: Vec<i32> = keys
            .iter()
            .filter(|k| !self.on_a_widget(k))
            .filter_map(|k| {
                if self.split_home.as_deref() == Some(k.as_str()) && (bar == self.taskbar || self.mirroring) {
                    return Some(self.main_layout());
                }
                load_layout_at(&format!("{}\\dev-{}", self.sensor_key(bar), k.replace('\\', "_")), &look)
            })
            .filter(|l| l.side == SIDE_FREE && l.dock == 0)
            .map(|l| l.free_x)
            .collect();
        self.ghosts.borrow_mut().insert(at, (Instant::now(), list.clone()));
        list
    }

    fn sensor_strip_key(&self, strip: HWND) -> String {
        let name = self.sensor_kinds.get(&(strip.0 as isize)).copied().unwrap_or_default();
        let name = self.device_strips.get(&(strip.0 as isize)).map_or_else(|| name.to_string(), |k| format!("dev-{}", k.replace('\\', "_")));
        format!("{}\\{name}", self.sensor_key(self.bar_of(strip)))
    }

    /// Place of the sensor widget `strip`: its own, or the sensors' shared one until moved.
    fn sensor_strip_layout(&self, strip: HWND) -> Layout {
        let key = self.sensor_strip_key(strip);
        if let Some(lay) = self.sensor_lays.borrow().get(&key) {
            let mut lay = lay.clone();
            self.fall(strip, &mut lay);
            return lay;
        }
        // A device's widget stays with the devices' one until moved, a sensor's with the sensors.
        // (A device of an add-on that is shown on its own is a widget like the others.)
        let device = self.device_strips.get(&(strip.0 as isize)).is_some_and(|k| !k.starts_with("addon:"));
        let shared = if device { self.main_layout() } else { self.sensor_layout(self.bar_of(strip)) };
        let lay = load_layout_at(&key, &self.main_look()).map(|mut l| {
            l.order = shared.order.clone();
            l
        });
        if device && lay.is_none() {
            return shared;
        }
        // A widget never placed stands against the clock, whatever the others were moved to.
        let mut lay = lay.unwrap_or_else(|| if device { shared.clone() } else { Layout { side: SIDE_RIGHT, offset: 0, offset_y: 0, free_x: 0, dock: 0, ..shared } });
        self.sensor_lays.borrow_mut().insert(key, lay.clone());
        self.fall(strip, &mut lay);
        lay
    }

    /// Where a widget that found no room has fallen to.
    fn fall(&self, strip: HWND, lay: &mut Layout) {
        let side = match self.fell_right.borrow().get(&(strip.0 as isize)) {
            Some(1) | Some(4) => SIDE_RIGHT,
            Some(2) => SIDE_LEFT,
            Some(3) => SIDE_ICONS,
            _ => return,
        };
        (lay.side, lay.offset, lay.free_x, lay.dock) = (side, 0, 0, 0);
    }

    /// `strip` is a copy with its own place and order ("Mirror other widgets" off).
    fn own_layout(&self, strip: HWND) -> bool {
        !self.mirroring && strip != self.strip && self.mirrors.iter().chain(self.parked.iter()).any(|m| m.1 == strip)
    }

    /// Place and order of the widget in `strip`. A device's widget put against the clock by hand
    /// slides into the place of a device that is away (the saved places stay as they were).
    fn layout_of(&self, strip: HWND) -> Layout {
        let mut lay = self.saved_layout_of(strip);
        // Not while a widget is dragged: the place it is given then is the one it is drawn at, or
        // it jumped between that and the closed-up one from frame to frame (it flickered).
        if self.moving.is_none() && self.split_devices && lay.side == SIDE_FREE {
            lay.free_x = self.closed_free_x_of(strip, lay.free_x);
        }
        lay
    }

    fn saved_layout_of(&self, strip: HWND) -> Layout {
        if self.is_sensor(strip) {
            return self.sensor_strip_layout(strip);
        }
        if self.own_layout(strip)
            && let Some(lay) = self.view(strip).and_then(|v| v.lay.clone())
        {
            return lay;
        }
        if self.own_layout(strip) {
            return load_layout(self.bar_of(strip), &self.main_look()).unwrap_or_else(|| self.main_layout());
        }
        self.main_layout()
    }

    /// Taskbar of `strip` (the main one for the main strip or an unknown window).
    fn bar_of(&self, strip: HWND) -> HWND {
        self.mirrors.iter().chain(self.parked.iter()).chain(self.sensor_strips.iter()).find(|m| m.1 == strip).map_or(self.taskbar, |m| m.0)
    }

    /// Changes the place and order of the widget in `strip` (every widget's while they mirror the
    /// main one), saved when `save`, and moves the widgets there.
    fn change_layout(&mut self, strip: HWND, save: bool, f: impl FnOnce(&mut Layout)) {
        self.note_layout(strip, save, f);
        self.last_place = Default::default();
        self.paint();
        self.place();
        self.sync_mirrors();
    }

    /// change_layout without showing it yet.
    fn note_layout(&mut self, strip: HWND, save: bool, f: impl FnOnce(&mut Layout)) {
        // One that stands elsewhere for lack of room: what the user set is changed, not that.
        self.fell_right.borrow_mut().remove(&(strip.0 as isize));
        let before = self.layout_of(strip);
        let mut lay = before.clone();
        f(&mut lay);
        if self.is_sensor(strip) {
            self.sensor_tray.borrow_mut().remove(&(strip.0 as isize));
            let key = self.sensor_strip_key(strip);
            let reorder = lay.order != before.order;
            if save {
                save_layout(&key, &lay);
                // The order of the readings is one for all sensor widgets.
                if reorder {
                    settings::set_order(&self.sensor_key(self.bar_of(strip)), &lay.order);
                    self.sensor_lays.borrow_mut().clear();
                }
            }
            self.sensor_lays.borrow_mut().insert(key, lay.clone());
            if let Some(v) = self.view_mut(strip) {
                v.reordered |= reorder;
            }
        } else if self.own_layout(strip) {
            let bar = self.bar_of(strip);
            if save {
                save_layout(&widget_key(bar), &lay);
                settings::set_order(&widget_key(bar), &lay.order);
            }
            let reorder = lay.order != before.order;
            if let Some(v) = self.view_mut(strip) {
                v.lay = Some(lay.clone());
                v.reordered |= reorder;
            }
        } else {
            if save {
                save_dword("WidgetLeft", lay.side);
                save_dword("WidgetFreeX", lay.free_x as u32);
                save_dword("WidgetDock", lay.dock);
                for (name, v) in [("TaskbarOffset", lay.offset), ("TaskbarOffsetY", lay.offset_y as u32)] {
                    if v == 0 {
                        batteryhub::util::reg_delete_value(SETTINGS_KEY, name);
                    } else {
                        save_dword(name, v);
                    }
                }
            }
            if lay.offset_y != self.offset_y {
                self.y_glide = Some((self.shown_offset_y(), Instant::now()));
                float::pace(self.main.0 as isize, Some(0));
            }
            self.side = lay.side;
            self.align_left = lay.side != SIDE_RIGHT;
            self.after_icons = lay.side == SIDE_ICONS;
            self.offset = lay.offset;
            self.offset_y = lay.offset_y;
            (self.free_x, self.dock) = (lay.free_x, lay.dock);
        }
        if lay.side != before.side {
            // A new place: the taskbar's items are checked again at once (not a minute-old answer).
            batteryhub::tray_probe::left_refresh_soon();
        }
    }

    /// Every widget back to its first place, next to the clock.
    fn reset_positions(&mut self) {
        // The sensors: one place for all again, theirs forgotten.
        for (bar, strip) in self.sensor_strips.clone() {
            save_layout(&self.sensor_key(bar), &Layout::default());
            batteryhub::util::reg_delete_value(&self.sensor_strip_key(strip), "WidgetLeft");
        }
        self.sensor_lays.borrow_mut().clear();
        self.fell_right.borrow_mut().clear();
        self.sensor_tray.borrow_mut().clear();
        let strips: Vec<HWND> = std::iter::once(self.strip).chain(self.mirrors.iter().chain(&self.parked).map(|m| m.1)).collect();
        for strip in strips {
            self.change_layout(strip, true, |l| {
                (l.side, l.offset, l.offset_y, l.free_x, l.dock) = (SIDE_RIGHT, 0, 0, 0, 0);
            });
        }
        self.place_sensors();
    }

    /// The ticked widgets on `bar` that are shown, from left to right.
    fn ticked_widgets(&self, bar: HWND) -> Vec<HWND> {
        let ticked = linked();
        let on = |h: HWND| ticked.iter().any(|t| t == self.sensor_kinds.get(&(h.0 as isize)).copied().unwrap_or(DEVICES));
        let mut list: Vec<(i32, HWND)> = std::iter::once((self.taskbar, self.strip))
            .chain(self.mirrors.iter().chain(&self.sensor_strips).copied())
            .filter(|&(b, h)| b == bar && on(h) && self.view(h).is_some_and(|v| v.size.cx > 0))
            .filter_map(|(_, h)| self.widget_rect(bar, h).map(|r| (r.0, h)))
            .collect();
        list.sort_by_key(|m| m.0);
        list.into_iter().map(|m| m.1).collect()
    }

    /// The ticked widgets on the taskbar of `strip` go to `side`, or (None) follow the mouse side
    /// by side until a click puts them down.
    fn move_ticked(&mut self, strip: HWND, side: Option<u32>) {
        let list = self.ticked_widgets(self.bar_of(strip));
        let Some(side) = side else {
            let Some(&first) = list.first() else { return };
            let mut at = 0;
            let mates: Vec<(HWND, i32)> = list
                .iter()
                .map(|&h| {
                    let x = at;
                    at += self.view(h).map_or(0, |v| v.size.cx);
                    (h, x)
                })
                .skip(1)
                .collect();
            self.begin_move(first);
            if self.moving.is_some() {
                self.moving_mates = mates;
                // Again, now as one block (each step starts from where they all were).
                self.move_step();
            }
            return;
        };
        for h in list {
            self.change_layout(h, true, |l| (l.side, l.dock) = (side, 0));
        }
        self.place_sensors();
    }

    /// "Change position": the widget in `strip` follows the mouse along its taskbar until a click.
    fn begin_move(&mut self, strip: HWND) {
        let strip = if self.view(strip).is_some() { strip } else { self.strip };
        if strip.0.is_null() || self.strip_vertical(strip) {
            return;
        }
        let before = self.layout_of(strip);
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let bar = self.bar_of(strip);
        let (rc, pt) = (rect_on(bar, strip), point_on(bar, pt));
        // Held where the mouse is on it, or by its middle (the menu was elsewhere).
        let grab = if pt.x >= rc.left && pt.x < rc.right { pt.x - rc.left } else { (rc.right - rc.left) / 2 };
        self.moving_mates.clear();
        self.moving_slot = None;
        self.moving = Some((strip, grab, before));
        self.moving_on = Some(bar);
        self.moving_from = std::iter::once((self.taskbar, self.strip))
            .chain(self.mirrors.iter().chain(&self.sensor_strips).copied())
            // A widget hidden for lack of room (its size stays) takes none, so it is not counted.
            .filter(|&(b, h)| b == bar && !float::is_out(self, h) && (h == strip || unsafe { IsWindowVisible(h).as_bool() }) && self.view(h).is_some_and(|v| v.size.cx > 0))
            .filter_map(|(_, h)| self.widget_rect(bar, h).map(|r| (h, r.0, r.2 - r.0, self.layout_of(h))))
            .collect();
        // The devices' widget is one of the widgets too: another dragged to its place pushes it
        // aside, so it stops being a wall (it stays where it is until then).
        let devices = std::iter::once((self.taskbar, self.strip)).chain(self.mirrors.iter().copied()).find(|m| m.0 == bar).map(|m| m.1);
        let row: Vec<(HWND, i32, i32)> = self.moving_from.iter().map(|f| (f.0, f.1, f.2)).collect();
        let saved = self.free_xs(bar, &row);
        if let Some(d) = devices.filter(|&d| d != strip)
            && let Some((f, (free_x, dock))) = self.moving_from.iter_mut().zip(saved).find(|(f, _)| f.0 == d && f.3.side != SIDE_FREE)
        {
            (f.3.side, f.3.free_x, f.3.dock) = (SIDE_FREE, free_x, dock);
            self.note_layout(d, true, |l| (l.side, l.free_x, l.dock) = (SIDE_FREE, free_x, dock));
        }
        self.hide_tip();
        unsafe {
            windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(strip);
        }
        self.move_step();
    }

    /// The mouse moved while a widget is being dragged: a step, at most one per MOVE_EVERY.
    fn move_tick(&mut self) {
        let early = self.moved_at.is_some_and(|at| at.elapsed() < MOVE_EVERY);
        unsafe {
            if early && self.moving.is_some() {
                SetTimer(Some(self.main), TIMER_MOVE, 10, None);
                return;
            }
            let _ = KillTimer(Some(self.main), TIMER_MOVE);
        }
        if self.moving.is_none() {
            return;
        }
        self.move_step();
        // Timers wait while the mouse keeps moving: the others' animation goes on from here.
        if !self.glides.borrow().is_empty() {
            self.glide_step();
        }
        self.moved_at = Some(Instant::now());
    }

    /// While moving: the widget (or the ticked block) follows the mouse and every other widget,
    /// the devices' one like the sensors' ones, steps aside from where it was (`arrange`).
    fn move_step(&mut self) {
        let Some((strip, grab, _)) = self.moving.clone() else { return };
        let bar = self.bar_of(strip);
        let s = self.view(strip).map_or(1.0, |v| v.scale);
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        if float::detach(self, strip, pt) {
            return;
        }
        let pt = point_on(bar, pt);
        let (br, right) = self.bar_span(bar);
        let mut p = POINT { x: pt.x - grab, y: pt.y };
        let mut end = POINT { x: right, y: pt.y };
        to_bar(bar, &mut p);
        to_bar(bar, &mut end);
        let mut block = vec![(strip, 0)];
        block.extend(self.moving_mates.iter().copied());
        let width = |h: HWND| self.view(h).map_or(0, |v| v.size.cx);
        let wide = block.iter().map(|&(h, at)| at + width(h)).max().unwrap_or(0);
        let gap = (END_GAP * s) as i32;
        let at = p.x.clamp(gap, (end.x - wide - gap / 3).max(gap));
        let (mine, others): (Vec<_>, Vec<_>) = self.moving_from.iter().partition(|f| block.iter().any(|b| b.0 == f.0));
        let spans = |list: &[&(HWND, i32, i32, Layout)]| list.iter().map(|f| (f.1, f.2)).collect::<Vec<_>>();
        let (slot, spots) = arrange(at, wide, &spans(&mine), &spans(&others), &with_ends(self.icon_spans(bar, br), end.x, gap), end.x, (SNAP * s) as i32, self.moving_slot);
        let mut to: Vec<(HWND, i32, i32)> = block.iter().map(|&(h, off)| (h, slot + off, width(h))).collect();
        to.extend(others.iter().zip(&spots).map(|(f, &x)| (f.0, x, f.2)));
        self.moving_x = at;
        self.moving_slot = Some(slot);
        // The dragged one where the mouse is, the others (gliding) where they go for it.
        let mut shown: Vec<(HWND, i32)> = others.iter().zip(&spots).map(|(f, &x)| (f.0, x)).collect();
        shown.extend(block.iter().map(|&(h, off)| (h, at + off)));
        let mut changed = false;
        for (h, x, w) in to {
            let x = hand_free_x(x, w, end.x, s);
            let mut lay = self.layout_of(h);
            if (lay.side, lay.free_x, lay.dock) == (SIDE_FREE, x, 0) {
                continue;
            }
            changed = true;
            (lay.side, lay.free_x, lay.dock) = (SIDE_FREE, x, 0);
            // Only noted here: drawing and saving wait until it is let go (end_move).
            if self.is_sensor(h) {
                let key = self.sensor_strip_key(h);
                self.sensor_lays.borrow_mut().insert(key, lay);
            } else if self.own_layout(h) {
                if let Some(v) = self.view_mut(h) {
                    v.lay = Some(lay);
                }
            } else {
                (self.side, self.align_left, self.after_icons, self.free_x, self.dock) = (SIDE_FREE, true, false, x, 0);
            }
        }
        // Only the windows of this taskbar move; the copies on the others follow when let go.
        for (h, x) in shown {
            let mine = self.follows_mouse(h);
            if !mine && !changed {
                continue;
            }
            let (Some(at), Some(size)) = (self.widget_rect(bar, h), self.view(h).map(|v| v.size)) else { continue };
            if h == self.strip && !self.strip_popup {
                self.move_strip(x, at.1);
            } else {
                self.show_mirror_at(bar, h, x, at.1, size);
            }
            // Above those that just moved.
            if mine && changed {
                unsafe {
                    let top = if is_child(h) { HWND_TOP } else { HWND_TOPMOST };
                    let _ = SetWindowPos(h, Some(top), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }
        }
    }

    fn end_move(&mut self, keep: bool) {
        let Some((strip, _, _)) = self.moving.take() else { return };
        unsafe {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
        }
        let bar = self.bar_of(strip);
        self.moving_mates.clear();
        let all = std::mem::take(&mut self.moving_from);
        self.moved_at = None;
        // Let go over the icons: the nearest free place, and that is where it stays.
        let (br, right) = self.bar_span(bar);
        let mut end = POINT { x: right, y: br.top };
        to_bar(bar, &mut end);
        let spots = self.hand_spots(bar, br, right, None);
        self.moving_on = None;
        // Those without room too when this taskbar follows the main one: their place is still this
        // taskbar's, and it is the main one's that is kept.
        let places: Vec<(HWND, i32, i32)> = all
            .iter()
            .filter_map(|f| {
                let spot = spots.iter().find(|m| m.0 == f.0)?;
                let lay = self.layout_of(f.0);
                Some((f.0, spot.1.or_else(|| self.follows_main(bar).then(|| hand_x(lay.free_x, spot.2, end.x, self.bar_target(bar).s)))?, spot.2))
            })
            .collect();
        let saved = self.free_xs(bar, &places);
        // Only those that went somewhere, and what they stand beside now, get another place: one
        // that others pushed aside for a moment keeps the place the user gave it.
        let near = (SNAP * bar_scale(bar) * 2.5) as i32;
        let mut row: Vec<(i32, i32, HWND)> = places.iter().map(|p| (p.1, p.1 + p.2, p.0)).collect();
        row.sort_by_key(|r| r.0);
        let went = |r: &(i32, i32, HWND)| r.2 == strip || all.iter().any(|f| f.0 == r.2 && (f.1 - r.0).abs() > 1);
        let stay: Vec<HWND> = row.chunk_by(|a, b| b.0 - a.1 <= near).filter(|r| !r.iter().any(went)).flatten().map(|r| r.2).collect();
        for (h, _, _, before) in &all {
            let mut now = if keep && !stay.contains(h) { self.layout_of(*h) } else { before.clone() };
            if keep && !stay.contains(h) && let Some(i) = places.iter().position(|m| m.0 == *h) {
                (now.free_x, now.dock) = saved[i];
            }
            let old = (before.side, before.free_x, before.dock);
            if self.is_sensor(*h) || (now.side, now.free_x, now.dock) != old || !keep {
                self.note_layout(*h, true, |l| *l = now);
            }
        }
        if keep {
            // The readings take the order their widgets now stand in (used by the side choices).
            let list = self.sensor_list(bar);
            let mut places: Vec<(i32, HWND)> = spots.iter().filter(|f| self.is_sensor(f.0)).filter_map(|f| f.1.map(|x| (x, f.0))).collect();
            places.sort_by_key(|p| p.0);
            let mut order: Vec<String> = places
                .iter()
                .flat_map(|p| {
                    let kind = self.sensor_kinds.get(&(p.1.0 as isize));
                    list.iter().filter(move |d| Some(&drawn::slot_of(d)) == kind).map(|d| d.key.clone())
                })
                .collect();
            order.extend(list.iter().filter(|d| !order.contains(&d.key)).map(|d| d.key.clone()).collect::<Vec<_>>());
            if list.iter().map(|d| &d.key).ne(order.iter()) {
                settings::set_order(&self.sensor_key(bar), &order);
                self.sensor_lays.borrow_mut().clear();
            }
        }
        // Once for all of them, on every taskbar: nothing is drawn differently, only placed.
        self.last_place = Default::default();
        self.place();
        self.sync_mirrors();
        batteryhub::dashboard::preferences::changed();
    }

    /// Left edge (client x of `bar`) of a widget `w` wide on the horizontal taskbar `bar` (screen
    /// rectangle `br`, notification area from screen x `right`) with layout `lay`. None while
    /// the taskbar's items are not known yet (WM_TRAY_PROBED places it once they are).
    #[allow(clippy::too_many_arguments)]
    fn widget_left(&self, bar: HWND, br: RECT, right: i32, w: i32, s: f32, lay: &Layout) -> Option<i32> {
        let to_client = |x: i32| {
            let mut p = POINT { x, y: br.top };
            to_bar(bar, &mut p);
            p.x
        };
        let gap = (6.0 * s) as i32;
        // Before the icons needs centred icons: at the left end otherwise.
        let side = if lay.side == SIDE_BEFORE && !taskbar_centred() { SIDE_LEFT } else { lay.side };
        let exclude = || screen_spans(bar, &foreign_widgets(bar));
        use batteryhub::tray_probe as tp;
        Some(match side {
            SIDE_LEFT => to_client(tp::left_content_end(bar, br, self.main, WM_TRAY_PROBED)?) + gap,
            SIDE_ICONS => to_client(tp::icons_end(bar, br, right, &exclude(), self.main, WM_TRAY_PROBED)?) + gap,
            SIDE_BEFORE => (to_client(tp::icons_start(bar, br, right, &exclude(), self.main, WM_TRAY_PROBED)?) - w - gap).max(0),
            // Never against the ends: the same small gap as when moved there.
            SIDE_FREE => {
                let gap = (END_GAP * s) as i32;
                held_x(lay.free_x, lay.dock, w, (&with_ends(self.icon_spans(bar, br), to_client(right), gap), to_client(right)), s).clamp(gap, (to_client(right) - w - gap / 3).max(gap))
            }
            _ => {
                let mut left = to_client(right) - w - (2.0 * s) as i32;
                // Optional extra gap (DPI-independent px), e.g. to sit next to another taskbar widget.
                if lay.offset > 0 {
                    left -= (lay.offset as f32 * s) as i32;
                }
                // Other programs' widgets in the taskbar, and the taskbar's own items next to the
                // notification area (the weather button when the icons are on the left): sit left
                // of them instead of on top, but never over the task buttons.
                let pad = (4.0 * s) as i32;
                let mut others = foreign_widgets(bar);
                let mut floor = 0;
                if let Some((items, end)) = tp::items_and_buttons_end(bar, br, self.main, WM_TRAY_PROBED, ROOM_AGE, taskbar_centred()) {
                    others.extend(items.iter().map(|&(a, b)| (to_client(a), to_client(b))));
                    floor = to_client(end) + pad;
                }
                clear_spot(left, w, pad, &others, floor)
            }
        })
    }

    /// The notification area's left edge to place every widget of `bar` by. Windows 10's taskbar:
    /// following every reflow made the strip and the task buttons push each other back and forth
    /// while a tray icon blinks (#1223).
    fn held_tray_left(&self, bar: HWND, left: i32) -> i32 {
        if bar != self.taskbar || self.strip_popup {
            return left;
        }
        hold_tray_edge(&mut self.tray_edge.borrow_mut(), left, Instant::now())
    }

    /// Taskbar rectangle (screen) and the screen x its widgets end at.
    fn bar_span(&self, bar: HWND) -> (RECT, i32) {
        let mut br = RECT::default();
        unsafe {
            let _ = GetWindowRect(bar, &mut br);
            let Ok(tray) = FindWindowExW(Some(bar), None, w!("TrayNotifyWnd"), None) else {
                // A copy's taskbar has no such window: where its clock starts, as place_mirror does.
                let right = match batteryhub::tray_probe::tray_left(bar, br, self.main, WM_TRAY_PROBED) {
                    batteryhub::tray_probe::TrayEdge::Known(x) => x,
                    _ => br.right - (130.0 * GetDpiForWindow(bar).max(96) as f32 / 96.0) as i32,
                };
                return (br, right);
            };
            let tr = rect_on(bar, tray);
            (br, tray_start(bar, self.held_tray_left(bar, tr.left)))
        }
    }

    /// What widgets put by hand keep off on `bar`: its icons and other programs' widgets (client x).
    fn icon_spans(&self, bar: HWND, br: RECT) -> Vec<(i32, i32)> {
        let to_client = |x: i32| {
            let mut p = POINT { x, y: br.top };
            to_bar(bar, &mut p);
            p.x
        };
        let mut spans = foreign_widgets(bar);
        if let Some((items, _)) = batteryhub::tray_probe::items_and_buttons_end(bar, br, self.main, WM_TRAY_PROBED, ROOM_LEFT_AGE, taskbar_centred()) {
            spans.extend(items.iter().map(|&(a, b)| (to_client(a), to_client(b))));
        }
        spans
    }

    fn icons_known(&self, bar: HWND) -> bool {
        let br = self.bar_span(bar).0;
        batteryhub::tray_probe::items_and_buttons_end(bar, br, self.main, WM_TRAY_PROBED, ROOM_LEFT_AGE, taskbar_centred()).is_some()
    }

    /// Whether the widgets of `bar` stand as on the main taskbar, by its size and icons.
    fn follows_main(&self, bar: HWND) -> bool {
        self.mirroring && bar != self.taskbar && !self.vertical
    }

    /// What widgets put by hand keep off on `bar` (its ends too), and where it ends (client x).
    fn room_on(&self, bar: HWND) -> (Vec<(i32, i32)>, i32) {
        let (br, right) = self.bar_span(bar);
        let mut end = POINT { x: right, y: br.top };
        to_bar(bar, &mut end);
        (with_ends(self.icon_spans(bar, br), end.x, (END_GAP * bar_scale(bar)) as i32), end.x)
    }

    /// Places (left, width) of widgets on the taskbar `from` as they are on `to`.
    fn carried_to(&self, from: HWND, to: HWND, items: &[(i32, i32)]) -> Vec<i32> {
        let ((a, a_end), (b, b_end)) = (self.room_on(from), self.room_on(to));
        let k = self.bar_target(to).s / self.bar_target(from).s;
        let widths: Vec<i32> = items.iter().map(|i| (i.1 as f32 * k).round() as i32).collect();
        carried(items, (&a, a_end), &widths, (&b, b_end), (SNAP * bar_scale(from)) as i32)
    }

    /// The `free_x` and `dock` to keep for widgets now at `spots` (window, left, width) of `bar`: the main
    /// taskbar's when this one follows it.
    fn free_xs(&self, bar: HWND, spots: &[(HWND, i32, i32)]) -> Vec<(i32, u32)> {
        let mut items: Vec<(i32, i32)> = spots.iter().map(|m| (m.1, m.2)).collect();
        let on = if self.follows_main(bar) { self.taskbar } else { bar };
        let ((walls, end), s) = (self.room_on(on), self.bar_target(on).s);
        if on != bar {
            let k = s / self.bar_target(bar).s;
            items = self.carried_to(bar, on, &items).into_iter().zip(&items).map(|(x, i)| (x, (i.1 as f32 * k).round() as i32)).collect();
        }
        held_by(&items, &walls, end, s)
    }

    /// Where every widget put somewhere by hand on `bar` stands, the devices' one like the
    /// others: (strip, left edge or None without room, width), client x. As near its own place as
    /// the taskbar's icons and the other widgets leave it. The dragged ones are just where the
    /// mouse is. `size`: a width to use instead of the drawn one.
    fn hand_spots(&self, bar: HWND, br: RECT, right: i32, size: Option<(HWND, i32)>) -> Vec<(HWND, Option<i32>, i32)> {
        let to_client = |x: i32| {
            let mut p = POINT { x, y: br.top };
            to_bar(bar, &mut p);
            p.x
        };
        let end = to_client(right);
        let devices = std::iter::once((self.taskbar, self.strip)).chain(self.mirrors.iter().copied()).find(|m| m.0 == bar).map(|m| m.1);
        // The devices' widget first, then the devices' own ones, then the readings.
        let mut strips: Vec<HWND> = self.sensor_strips.iter().filter(|m| m.0 == bar).map(|m| m.1).collect();
        let slots = drawn::slots();
        strips.sort_by_cached_key(|&h| match self.sensor_kinds.get(&(h.0 as isize)) {
            None => (0, self.sensor_order(h)),
            Some(slot) => (1, slots.iter().position(|k| k == slot).unwrap_or(usize::MAX)),
        });
        let width = |h: HWND| size.filter(|m| m.0 == h).map_or_else(|| self.view(h).map_or(0, |v| v.size.cx), |m| m.1);
        let scale = |h: HWND| self.view(h).map_or(1.0, |v| v.scale);
        // On a taskbar that follows the main one: first where they are there, then carried over.
        let main = (self.follows_main(bar) && self.moving_on != Some(bar)).then(|| (self.room_on(self.taskbar).1, self.bar_target(self.taskbar).s));
        let width_there = |h: HWND| main.map_or(width(h), |m| (width(h) as f32 * m.1 / scale(h)).round() as i32);
        let walls = if main.is_some() { self.room_on(self.taskbar).0 } else { with_ends(self.icon_spans(bar, br), end, (END_GAP * bar_scale(bar)) as i32) };
        let px = |h: HWND, lay: &Layout| {
            let (end, s) = main.unwrap_or((end, scale(h)));
            held_x(lay.free_x, lay.dock, width_there(h), (&walls, end), s)
        };
        let mut free: Vec<(HWND, i32, i32)> = Vec::new();
        let mut blocks: Vec<(i32, i32)> = Vec::new();
        let mut dragged: Vec<(HWND, Option<i32>, i32)> = Vec::new();
        for h in devices.into_iter().chain(strips) {
            let (lay, w) = (self.layout_of(h), width(h));
            // (The devices' widget is 1 px wide while each of them has its own.)
            if w <= if size.is_some_and(|m| m.0 == h) { 0 } else { 1 } || float::is_out(self, h) || self.view(h).is_some_and(|v| v.gone) {
                continue;
            }
            if lay.side != SIDE_FREE {
                if Some(h) == devices {
                    blocks.extend(self.device_widget_on(bar).map(|(from, _, to, _)| (from, to)));
                }
                continue;
            }
            // Saved by an earlier version as "beside the devices' widget".
            let beside = devices.and_then(|d| match lay.dock {
                DOCK_BEFORE => Some(px(d, &self.layout_of(d)) - width_there(h)),
                DOCK_AFTER => Some(px(d, &self.layout_of(d)) + width_there(d)),
                _ => None,
            });
            if self.follows_mouse(h) {
                let at = self.moving_mates.iter().find(|m| m.0 == h).map_or(0, |m| m.1);
                dragged.push((h, Some(self.moving_x + at), w));
            } else {
                free.push((h, beside.unwrap_or_else(|| px(h, &lay)), w));
            }
        }
        blocks.extend(self.icon_spans(bar, br));
        // The small gap at both ends, the same as while moving: not against the edge once let go.
        let blocks = with_ends(blocks, end, (END_GAP * bar_scale(bar)) as i32);
        let snap = (SNAP * bar_scale(bar)) as i32;
        let mut there: Vec<(i32, i32)> = free.iter().map(|f| (f.1, width_there(f.0))).collect();
        let spots = if main.is_some() {
            // As they stand there, which is closer together than the saved places when those overlap
            // or leave a few px.
            let (walls, main_end) = self.room_on(self.taskbar);
            let near = (SNAP * bar_scale(self.taskbar)) as i32;
            // Those there that are switched off here leave no hole.
            let here: Vec<_> = free.iter().map(|f| f.0).chain(dragged.iter().map(|d| d.0)).filter_map(|h| float::name_of(self, h)).collect();
            let off: Vec<(i32, i32)> = self
                .widgets_on(self.taskbar)
                .into_iter()
                .filter(|m| self.layout_of(m.0).side == SIDE_FREE && float::name_of(self, m.0).is_some_and(|n| !here.contains(&n)))
                .map(|m| (m.1, m.2))
                .collect();
            let carry = |there: &mut Vec<(i32, i32)>, width: &dyn Fn(&(HWND, i32, i32)) -> i32| -> Vec<(i32, i32)> {
                let stand = settle(there, &walls, main_end, near);
                for (t, x) in there.iter_mut().zip(stand) {
                    t.0 = x.unwrap_or(t.0);
                }
                without(there, &off, main_end, (24.0 * bar_scale(self.taskbar)) as i32);
                self.carried_to(self.taskbar, bar, there).into_iter().zip(&free).map(|(x, f)| (x, width(f))).collect()
            };
            // Which gap each goes to is decided as if all were as wide as they get.
            let full = |f: &(HWND, i32, i32)| widest(f.0, f.2);
            let mut most: Vec<(i32, i32)> = free.iter().map(|f| {
                let lay = self.layout_of(f.0);
                let w = (full(f) as f32 * main.map_or(1.0, |m| m.1) / scale(f.0)).round() as i32;
                (if matches!(lay.dock, DOCK_BEFORE | DOCK_AFTER) { f.1 } else { main.map_or(f.1, |m| held_x(lay.free_x, lay.dock, w, (&walls, m.0), m.1)) }, w)
            }).collect();
            let plan = carry(&mut most, &full);
            let wants = carry(&mut there, &|f| f.2);
            rows_closed(&there, near, &wants, settle_as(&plan, &wants, &blocks, end, snap), end)
        } else {
            settle(&there, &blocks, end, snap)
        };
        dragged.extend(free.iter().zip(spots).map(|(f, x)| (f.0, x, f.2)));
        dragged
    }

    /// Where the widget in `strip` goes on `bar` when it is `w` wide: widget_left; the sensors'
    /// widgets also keep clear of the devices' one and of each other.
    #[allow(clippy::too_many_arguments)]
    fn spot_left(&self, strip: HWND, bar: HWND, br: RECT, right: i32, w: i32, s: f32, lay: &Layout) -> Option<i32> {
        // Held by the icons, which are not known yet: placed once they are.
        if lay.side == SIDE_FREE && matches!(lay.dock, AFTER_ICONS | BEFORE_ICONS) && !self.icons_known(if self.follows_main(bar) { self.taskbar } else { bar }) {
            return None;
        }
        let hand = self.hand_spots(bar, br, right, Some((strip, w)));
        if lay.side == SIDE_FREE
            && let Some(spot) = hand.iter().find(|h| h.0 == strip)
        {
            // No room left: past the end, where fits_at says so and the widget hides.
            let mut end = POINT { x: right, y: br.top };
            to_bar(bar, &mut end);
            return Some(spot.1.unwrap_or(end.x));
        }
        if !self.is_sensor(strip) {
            return self.widget_left(bar, br, right, w, s, lay);
        }
        let gap = (4.0 * s) as i32;
        let mut end = POINT { x: right, y: br.top };
        to_bar(bar, &mut end);
        let devices = self.device_widget_on(bar).map(|(from, _, to, _)| (from, to));
        // Those beside the clock or the icons are placed in the same order every time, whoever
        // asks, from their layouts and widths alone, clear of those put somewhere by hand.
        let mut row: Vec<(i32, HWND, i32, Layout)> = self
            .sensor_strips
            .iter()
            .filter(|m| m.0 == bar && (m.1 == strip || self.view(m.1).is_some_and(|v| !v.gone)))
            .filter_map(|&(_, h)| {
                let lay = if h == strip { lay.clone() } else { self.layout_of(h) };
                let w = if h == strip { w } else { self.view(h)?.size.cx };
                // Placed from the end, the later readings come first, so CPU stays leftmost.
                let order = self.sensor_order(h) as i32;
                (w > 0 && lay.side != SIDE_FREE).then_some((if gives_way_leftwards(&lay) { -order } else { order }, h, w, lay))
            })
            .collect();
        row.sort_by_key(|r| r.0);
        let mut taken: Vec<(i32, i32)> = devices.into_iter().collect();
        taken.extend(hand.iter().filter_map(|&(h, x, w)| x.map(|x| (h, x, w))).filter(|f| self.is_sensor(f.0)).map(|(_, x, w)| (x, x + w)));
        for (_, h, w, lay) in row {
            let Some(mut left) = self.widget_left(bar, br, right, w, s, &lay) else { continue };
            if let Some(d) = devices {
                left = clear_of_devices(left, w, d, gap, &lay, end.x);
            }
            let spot = free_spot(left, w, &taken, 0, end.x - w, Some(gives_way_leftwards(&lay)));
            if h == strip {
                // No room left: past the end, where fits_at says so and the widget hides.
                return Some(spot.unwrap_or(end.x));
            }
            if let Some(left) = spot {
                taken.push((left, left + w));
            }
        }
        self.widget_left(bar, br, right, w, s, lay)
    }

    /// The place of the sensor widget `strip` in the order of the readings.
    fn sensor_order(&self, strip: HWND) -> usize {
        // The devices' own widgets after the sensors, so they stand next to the devices' one.
        if let Some(key) = self.device_strips.get(&(strip.0 as isize)) {
            return 10 + self.order.iter().position(|k| k == key).unwrap_or(0);
        }
        let kind = self.sensor_kinds.get(&(strip.0 as isize));
        let order = self.sensor_list(self.bar_of(strip));
        order.iter().position(|s| Some(&drawn::slot_of(s)) == kind).unwrap_or(order.len())
    }

    /// Some widget has a device sliding to a new place.
    fn sliding(&self) -> bool {
        !self.mv.slides.is_empty() || self.views.values().any(|v| !v.slides.is_empty())
    }

    /// TIMER_SLIDE runs while devices slide, appear or leave on any widget.
    fn sync_slide_timer(&self) {
        unsafe {
            if !self.sliding() && self.presence.is_empty() && !self.appearing() {
                let _ = KillTimer(Some(self.main), TIMER_SLIDE);
            } else {
                SetTimer(Some(self.main), TIMER_SLIDE, 15, None);
            }
        }
    }

    /// Shows or removes the hover plate when the mouse enters or leaves a strip.
    fn set_hovered(&mut self, on: HWND, item: Option<usize>) {
        if on == self.hovered && item == self.hover_item {
            return;
        }
        self.hover_item = item;
        let old = std::mem::replace(&mut self.hovered, on);
        let light = self.light;
        if !on.0.is_null()
            && let Some(v) = self.view_mut(on)
        {
            v.lit = lit_pixels(v, item, light);
        }
        for strip in [old, on] {
            if !strip.0.is_null() && is_our_strip(strip) {
                self.push(strip);
            }
        }
    }

    /// push(), with the compositor made to draw the window again: sent a step fainter first, so the
    /// image differs from what it holds.
    fn refresh(&self, strip: HWND) {
        let Some(v) = self.view(strip) else { return };
        let px = if strip == self.hovered && v.lit.len() == v.px.len() { &v.lit } else { &v.px };
        self.push_alpha(strip, px, v.size, None, 254);
        self.push(strip);
    }

    /// Hands the last render to a strip window (the main strip or a mirror).
    fn push(&self, strip: HWND) {
        let Some(v) = self.view(strip) else { return };
        let px = if strip == self.hovered && v.lit.len() == v.px.len() { &v.lit } else { &v.px };
        self.push_px_at(strip, px, v.size, None);
    }



    /// Like push_px, and moves the window to `at` (screen) in the same step: a copy that changes
    /// size and place shows the new image in the new place at once, never for a frame in between.
    fn push_px_at(&self, strip: HWND, px: &[u32], size: SIZE, at: Option<POINT>) {
        self.push_alpha(strip, px, size, at, 255);
    }

    /// push_px_at at the window opacity `alpha`.
    fn push_alpha(&self, strip: HWND, px: &[u32], size: SIZE, at: Option<POINT>, alpha: u8) {
        let (w, h) = (size.cx, size.cy);
        if strip.0.is_null() || px.len() != (w * h) as usize {
            return;
        }
        unsafe {
            let screen = GetDC(None);
            SURFACES.with_borrow_mut(|all| {
                let id = strip.0 as isize;
                let kept = all.iter().position(|k| k.0 == id).map(|i| all.remove(i)).filter(|k| (k.3.w, k.3.h) == (w, h));
                // Windows takes over only what changed since the last frame.
                let mut part = None;
                let surface = match kept {
                    Some((_, before, there, k)) => {
                        let bits = std::slice::from_raw_parts_mut(k.bits, px.len());
                        if before == alpha && there == at {
                            part = changed_part(bits, px, w as usize);
                            if part.is_none() {
                                all.push((id, alpha, at, k));
                                return;
                            }
                        }
                        Some(k)
                    }
                    None => Blit::new(screen, w, h),
                };
                let Some(k) = surface else { return };
                std::ptr::copy_nonoverlapping(px.as_ptr(), k.bits, px.len());
                let src = POINT::default();
                let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
                let info = UPDATELAYEREDWINDOWINFO {
                    cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                    hdcDst: screen,
                    pptDst: at.as_ref().map_or(std::ptr::null(), |p| p),
                    psize: &size,
                    hdcSrc: k.dc,
                    pptSrc: &src,
                    pblend: &bf,
                    dwFlags: ULW_ALPHA,
                    prcDirty: part.as_ref().map_or(std::ptr::null(), |p| p),
                    ..Default::default()
                };
                let sent = UpdateLayeredWindowIndirect(strip, &info).as_bool();
                let _ = GdiFlush();
                // Kept for the next frame only while there is one soon.
                if !float::animating() {
                    all.clear();
                } else if sent {
                    if all.len() >= 8 {
                        all.remove(0);
                    }
                    all.push((id, alpha, at, k));
                }
            });
            ReleaseDC(None, screen);
        }
    }

    // ---- taskbar placement ---------------------------------------------------------------------

    /// What the strip has to be rendered for right now: taskbar height, DPI and theme.
    fn render_target(&self) -> (i32, u32, bool) {
        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(self.taskbar, &mut client);
            ((client.right - client.left) << 12 | (client.bottom - client.top), GetDpiForWindow(self.taskbar), self.light)
        }
    }

    /// Creates the strip as a child of the taskbar (again, after Explorer restarted). Returns false
    /// when the taskbar cannot host it right now: no taskbar / notification area (Explorer is
    /// restarting or uses an unknown layout), or a vertical taskbar.
    fn ensure_strip(&mut self) -> bool {
        unsafe {
            // The strip is only valid while it still is a window and a child of a live taskbar; a
            // handle that outlived Explorer can be reused by an unrelated window.
            let alive = !self.strip.0.is_null()
                && IsWindow(Some(self.strip)).as_bool()
                && IsWindow(Some(self.taskbar)).as_bool()
                && has_sdtaskbar(self.taskbar) == self.strip_popup
                && if self.strip_popup {
                    GetWindow(self.strip, GW_OWNER).is_ok_and(|p| p == self.taskbar)
                } else {
                    GetParent(self.strip).is_ok_and(|p| p == self.taskbar)
                };
            if alive && MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
                // Don't tear down the menu's owner because of a momentary layout change.
                return true;
            }
            if !alive {
                if is_our_strip(self.strip) {
                    let _ = DestroyWindow(self.strip);
                }
                self.strip = HWND::default();
                self.strip_popup = false;
                let Ok(taskbar) = FindWindowW(w!("Shell_TrayWnd"), None) else {
                    dbg_log("no Shell_TrayWnd");
                    return false;
                };
                if FindWindowExW(Some(taskbar), None, w!("TrayNotifyWnd"), None).is_err() {
                    dbg_log("no TrayNotifyWnd");
                    return false;
                }
                self.taskbar = taskbar;
            }
            let mut bar = RECT::default();
            let _ = GetWindowRect(self.taskbar, &mut bar);
            let vertical = bar.bottom - bar.top > bar.right - bar.left;
            if vertical != self.vertical {
                // Turned between horizontal and vertical: lay the strip out again.
                self.vertical = vertical;
                self.painted_for = Default::default();
                self.last_place = Default::default();
            }
            if alive {
                return true;
            }
            let popup = has_sdtaskbar(self.taskbar);
            let Some(strip) = (if popup { create_copy(self.taskbar) } else { create_strip(self.taskbar) }) else {
                return false;
            };
            dbg_log(&format!("strip created {:?} parent {:?} popup {}", strip, self.taskbar, popup));
            self.strip = strip;
            self.strip_popup = popup;
            self.last_place = Default::default();
            // Shown only on another monitor: the new main strip stays hidden from the start (no
            // flash on the main taskbar before the first sync hides it).
            self.primary_hidden = self.chosen_bars().1;
        }
        if !self.fallback {
            self.paint();
        }
        true
    }

    /// Destroys any other strip window of this process on the taskbar (only `self.strip` may exist).
    fn remove_orphan_strips(&self) {
        unsafe {
            let mut after: Option<HWND> = None;
            while let Ok(h) = FindWindowExW(Some(self.taskbar), after, STRIP_CLASS, None) {
                if h.0.is_null() {
                    break;
                }
                after = Some(h);
                if h != self.strip && !self.is_sensor(h) && is_our_strip(h) {
                    dbg_log(&format!("removing orphaned strip {h:?}"));
                    let _ = DestroyWindow(h);
                }
            }
        }
    }

    /// Switches between the taskbar strip and notification-area icons.
    fn set_fallback(&mut self, on: bool) {
        if self.fallback == on {
            return;
        }
        dbg_log(&format!("fallback to notification-area icons: {on}"));
        self.fallback = on;
        // Recomputed by the next tick (sync_crowded) once the strip is back.
        self.crowded = false;
        self.crowded_ticks = 0;
        self.short_ticks.clear();
        if on {
            self.hide_tip();
            self.drop_mirrors();
            if !self.strip.0.is_null() {
                unsafe {
                    let _ = ShowWindow(self.strip, SW_HIDE);
                }
            }
            self.sync_tray();
        } else {
            self.remove_tray();
            self.last_place = Default::default();
            self.paint();
        }
    }

    /// One tick of the 1 s placement timer: keep the strip in place, or fall back.
    fn tick(&mut self) {
        batteryhub::addons::journal::tidy();
        self.bedtime_step();
        if !self.use_tray_space || self.icons_mode || self.primary_hidden || self.vertical {
            self.tray_space.clear(self.main);
        }
        if std::env::var_os("BH_FORCE_FALLBACK").is_some() {
            return;
        }
        // Icons aligned anew: the weather button and the task buttons move with no window opening
        // or closing, so look at the taskbar's items again while they move.
        if alignment_changed(&mut self.centred, taskbar_centred()) && !self.vertical && !self.fallback {
            batteryhub::tray_probe::left_refresh_soon();
            self.left_probes = ALIGN_PROBES;
            unsafe {
                SetTimer(Some(self.main), TIMER_LEFT_PROBE, 200, None);
            }
        }
        if self.icons_mode {
            // Notification-area icons by choice: Windows owns their place and order.
            if !self.fallback {
                self.set_fallback(true);
            }
            return;
        }
        if self.ensure_strip() {
            self.remove_orphan_strips();
            self.fail_ticks = 0;
            if self.fallback {
                self.set_fallback(false);
            }
            // Re-render when the taskbar changed height, DPI or theme since the last render
            // (e.g. after leaving a full-screen game).
            if self.render_target() != self.painted_for {
                self.paint();
            } else {
                self.place();
            }
            self.sync_mirrors();
            self.sync_crowded();
            self.sync_app_icon();
            self.keep_reveal_edges();
        } else {
            self.fail_ticks += 1;
            if self.fail_ticks >= FALLBACK_AFTER_TICKS {
                self.set_fallback(true);
            }
        }
    }

    /// Every widget leaves an auto-hiding taskbar's screen edge to the taskbar.
    fn keep_reveal_edges(&self) {
        let hides = taskbar_autohides();
        for &(bar, strip) in std::iter::once(&(self.taskbar, self.strip)).chain(&self.mirrors).chain(&self.parked).chain(&self.sensor_strips) {
            if !strip.0.is_null() {
                keep_reveal_edge(bar, strip, hides);
            }
        }
    }

    /// Drops the last room answer for `bar`. A placement that could not be decided (UI Automation
    /// still pending, taskbar hidden by a game, copy not rendered yet...) must not leave an old
    /// "no room" behind for this tick to announce.
    fn forget_room(&self, bar: HWND) {
        self.rooms.borrow_mut().remove(&(bar.0 as isize));
    }

    /// No taskbar the widget is shown on has room beside its task buttons: the levels move to
    /// notification-area icons (said once in a notification) until one has room again.
    fn sync_crowded(&mut self) {
        // A mode switch while the menu is up would hide the strip that owns it (#609, menu).
        if MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let mut bars: Vec<isize> = self.mirrors.iter().map(|m| m.0.0 as isize).collect();
        if !self.primary_hidden {
            bars.push(self.taskbar.0 as isize);
        }
        let crowded = {
            let rooms = self.rooms.borrow();
            !bars.is_empty() && bars.iter().all(|b| rooms.get(b) == Some(&false))
        };
        if let Some(bar) = self.overflow_notice_due(&bars) {
            if crowded {
                self.notify_overflow(&tr("Not enough room on the taskbar"), &tr("The battery levels are shown as notification-area icons until there is room again. You can also move the widget: right-click it → Widget position."));
            } else {
                let label = monitor_label(HWND(bar as *mut c_void));
                dbg_log(&format!("not enough room on {label}"));
                self.notify_overflow(&trf("Not enough room on the taskbar of {monitor}", &[("monitor", &label)]), &tr(SHORT_ROOM_TEXT));
            }
        }
        if crowded == self.crowded {
            self.crowded_ticks = 0;
            return;
        }
        self.crowded_ticks += 1;
        if self.crowded_ticks < if crowded { CROWDED_ENTER_TICKS } else { CROWDED_CONFIRM_TICKS } {
            return;
        }
        self.crowded_ticks = 0;
        self.crowded = crowded;
        dbg_log(&format!("not enough room on the taskbar: {crowded}"));
        if crowded {
            self.sync_tray();
        } else if !self.fallback {
            self.remove_tray();
        }
    }

    fn overflow_notice_due(&mut self, bars: &[isize]) -> Option<isize> {
        if self.overflow_notice_shown {
            return None;
        }
        let rooms = self.rooms.borrow();
        let short: HashSet<isize> = bars.iter().filter(|b| rooms.get(b) == Some(&false)).copied().collect();
        self.short_ticks.retain(|b, _| short.contains(b));
        short.iter().filter_map(|b| {
            let n = self.short_ticks.entry(*b).or_insert(0);
            *n += 1;
            (*n == ROOM_SAID_TICKS).then_some(*b)
        }).min()
    }

    // ---- other monitors ("Show widget on") -----------------------------------------------------

    /// Keeps one copy of the strip on the taskbar of each extra monitor the user chose (left to
    /// right), next to that taskbar's clock. Taskbars of other monitors exist only when Windows
    /// shows the taskbar on all displays.
    fn sync_mirrors(&mut self) {
        // A menu opened on a copy owns that strip too: keep the copies as they are until it closes.
        if MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        if self.fallback || self.strip.0.is_null() {
            self.drop_mirrors();
            self.mirrors_ready = true;
            return;
        }
        let (bars, hide_primary) = self.chosen_bars();
        self.set_primary_hidden(hide_primary);
        // The notification bell or a longer date moves every taskbar's clock: check the Windows 11
        // secondary taskbars again when the main taskbar's notification area changes.
        if !bars.is_empty() {
            unsafe {
                if let Ok(tray) = FindWindowExW(Some(self.taskbar), None, w!("TrayNotifyWnd"), None) {
                    let mut tr = RECT::default();
                    let _ = GetWindowRect(tray, &mut tr);
                    if tr != self.main_tray {
                        self.main_tray = tr;
                        batteryhub::tray_probe::taskbars_changed();
                    }
                }
            }
        }
        // Drop copies whose taskbar is gone or no longer wanted.
        let sensors = self.sensor_strips.clone();
        let all_bars = secondary_taskbars();
        // A taskbar that hides itself moves its children with its animation; a popup over it came up
        // late and lingered (#901, PR #902).
        let hides = taskbar_autohides();
        let child = |bar: HWND| hides && !segmented(bar);
        let usable = |bar: HWND, strip: HWND| strip_on(bar, strip, child(bar)) || (strip_on(bar, strip, true) && slid_away(bar));
        let create = |bar: HWND| if child(bar) { create_strip(bar) } else { create_copy(bar) };
        let mut keep = Vec::new();
        for (bar, strip) in std::mem::take(&mut self.mirrors) {
            if bars.contains(&bar) && usable(bar, strip) {
                keep.push((bar, strip));
            } else if all_bars.contains(&bar) && usable(bar, strip) {
                // No longer wanted on that monitor: pops out, then waits hidden for its return.
                if unsafe { IsWindowVisible(strip).as_bool() } {
                    self.start_pop(strip, true);
                }
                self.parked.push((bar, strip));
            } else if is_our_strip(strip) {
                unsafe {
                    let _ = DestroyWindow(strip);
                }
            }
        }
        self.mirrors = keep;
        // Parked copies whose taskbar is gone go too.
        for (bar, strip) in std::mem::take(&mut self.parked) {
            if all_bars.contains(&bar) && usable(bar, strip) {
                self.parked.push((bar, strip));
            } else if is_our_strip(strip) {
                self.mirror_in.retain(|(h, _, _)| *h != strip);
                unsafe {
                    let _ = DestroyWindow(strip);
                }
            }
        }
        let mut added = false;
        for bar in bars {
            if self.mirrors.iter().any(|m| m.0 == bar) {
                continue;
            }
            // A parked copy comes back (it pops in when place_mirror_at shows it).
            let strip = match self.parked.iter().position(|m| m.0 == bar) {
                Some(i) => self.parked.remove(i).1,
                None => {
                    let Some(strip) = create(bar) else { continue };
                    dbg_log(&format!("mirror strip {strip:?} on {bar:?}"));
                    strip
                }
            };
            self.mirrors.push((bar, strip));
            added = true;
        }
        // Every other taskbar gets a hidden copy ready, so the widget can appear there smoothly.
        for bar in all_bars {
            if self.mirrors.iter().any(|m| m.0 == bar) || self.parked.iter().any(|m| m.0 == bar) {
                continue;
            }
            if let Some(strip) = create(bar) {
                dbg_log(&format!("parked strip {strip:?} on {bar:?}"));
                self.parked.push((bar, strip));
                added = true;
            }
        }
        if added {
            self.paint(); // their own render, for their own taskbars
        }
        // Stray copies (e.g. left by an Explorer restart): our popups not in either list.
        {
            unsafe {
                let mut after: Option<HWND> = None;
                while let Ok(h) = FindWindowExW(None, after, STRIP_CLASS, None) {
                    if h.0.is_null() {
                        break;
                    }
                    after = Some(h);
                    if h != self.strip
                        && !self.mirrors.iter().any(|m| m.1 == h)
                        && !self.parked.iter().any(|m| m.1 == h)
                        && !sensors.iter().any(|m| m.1 == h)
                        && !self.sensor_strips.iter().any(|m| m.1 == h)
                        && !self.popping(h)
                        && is_our_strip(h)
                    {
                        let _ = DestroyWindow(h);
                    }
                }
            }
        }
        let mut pending = false;
        for i in 0..self.mirrors.len() {
            pending |= self.place_mirror_at(i);
        }
        self.sync_sensor_strips();
        // The main strip waits for the copies, so all taskbars show the widget at the same moment.
        let was_ready = self.mirrors_ready;
        self.mirrors_ready = !pending;
        if self.mirrors_ready && !was_ready {
            self.last_place = Default::default();
            self.place();
        }
    }

    /// Taskbars of other monitors that show a copy of the widget, and whether the main taskbar's
    /// strip is hidden (the widget is shown only on one other monitor that is connected).
    fn chosen_bars(&self) -> (Vec<HWND>, bool) {
        let others = secondary_taskbars();
        match self.choice.as_str() {
            "all" => (others, false),
            "main" => (Vec::new(), false),
            id => {
                let ids: Vec<String> = others.iter().map(|b| monitor_id(*b)).collect();
                match find_monitor(&monitor_id(self.taskbar), &ids, id) {
                    Some(SelectedMonitor::Other(i)) => (vec![others[i]], true),
                    Some(SelectedMonitor::Main) | None => (Vec::new(), false),
                }
            }
        }
    }

    /// Hides the main taskbar's strip while the widget is shown only on another monitor.
    fn set_primary_hidden(&mut self, hide: bool) {
        if self.strip.0.is_null() {
            self.primary_hidden = hide;
            return;
        }
        unsafe {
            if hide {
                if IsWindowVisible(self.strip).as_bool() && !self.primary_hidden {
                    // Leaving the main taskbar for another monitor: pops out, then hides.
                    self.start_pop(self.strip, true);
                } else if IsWindowVisible(self.strip).as_bool() && !self.popping(self.strip) {
                    let _ = ShowWindow(self.strip, SW_HIDE);
                }
                if !self.primary_hidden {
                    self.hide_tip();
                    // Windows 10 layout: give the task buttons their full width back.
                    if let (Ok(rebar), Ok(tray)) =
                        (FindWindowExW(Some(self.taskbar), None, w!("ReBarWindow32"), None), FindWindowExW(Some(self.taskbar), None, w!("TrayNotifyWnd"), None))
                    {
                        let (rr, tr) = (rect_on(self.taskbar, rebar), rect_on(self.taskbar, tray));
                        let mut tl = POINT { x: rr.left, y: rr.top };
                        let mut tp = POINT { x: tray_start(self.taskbar, tr.left), y: tr.top };
                        to_bar(self.taskbar, &mut tl);
                        to_bar(self.taskbar, &mut tp);
                        if tp.x > tl.x {
                            let _ = MoveWindow(rebar, child_x(self.taskbar, tl.x, tp.x - tl.x), tl.y, tp.x - tl.x, rr.bottom - rr.top, true);
                        }
                    }
                }
            } else if self.primary_hidden {
                self.last_place = Default::default();
                self.primary_hidden = false;
                let was = IsWindowVisible(self.strip).as_bool() && !self.popping(self.strip);
                self.place();
                if !was && IsWindowVisible(self.strip).as_bool() {
                    self.start_pop(self.strip, false);
                }
            }
        }
        self.primary_hidden = hide;
    }

    fn drop_mirrors(&mut self) {
        for (_, strip) in std::mem::take(&mut self.sensor_strips) {
            self.drop_sensor_strip(strip);
        }
        self.set_primary_hidden(false);
        let mut all = std::mem::take(&mut self.mirrors);
        all.append(&mut self.parked);
        // One still popping out is in no other list.
        all.extend(self.mirror_in.iter().filter(|m| m.0 != self.strip && !all.iter().any(|a| a.1 == m.0)).map(|m| (HWND::default(), m.0)).collect::<Vec<_>>());
        self.mirror_in.retain(|(h, _, _)| *h == self.strip);
        for (_, strip) in all {
            if is_our_strip(strip) {
                unsafe {
                    let _ = DestroyWindow(strip);
                }
            }
        }
    }

    /// Places copy `i`; when that shows it (new, or hidden until now) it pops in with fresh content.
    fn place_mirror_at(&mut self, i: usize) -> bool {
        let (bar, strip) = self.mirrors[i];
        self.place_widget(bar, strip)
    }

    /// Places the popup widget `strip` on `bar` (a copy, or the sensors' widget).
    fn place_widget(&mut self, bar: HWND, strip: HWND) -> bool {
        let was = unsafe { IsWindowVisible(strip).as_bool() };
        if was && MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
            return true; // its menu is open: never pop it out now
        }
        // Shown on a taskbar that is hidden or sliding: it stays as it is (see slid_away).
        if is_child(strip) && unsafe { GetWindowLongW(strip, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0 } && slid_away(bar) {
            return false;
        }
        // Switched off, drawn whole by its add-on: it pops out where it is (see paint_sensors).
        if self.view(strip).is_some_and(|v| v.gone) && self.sensor_kinds.get(&(strip.0 as isize)).is_some_and(|k| whole(k)) {
            return false;
        }
        let stage = |a: &Self| a.fell_right.borrow().get(&(strip.0 as isize)).copied();
        let mut before = stage(self);
        let mut pending = self.place_mirror(bar, strip);
        // No room there: the next places are tried at once.
        while pending && stage(self) != before {
            before = stage(self);
            pending = self.place_mirror(bar, strip);
        }
        let out = std::mem::take(&mut *self.pop_out.borrow_mut());
        if out.contains(&strip) {
            // No room on its taskbar any more: pops out, then hides.
            if !self.leaving(strip) {
                self.start_pop(strip, true);
            }
            return pending;
        }
        if pending {
            return true;
        }
        if self.leaving(strip) && unsafe { IsWindowVisible(strip).as_bool() } {
            // Room again while it was popping out: it turns around.
            self.start_pop(strip, false);
        } else if !was && unsafe { IsWindowVisible(strip).as_bool() } {
            self.start_pop(strip, false);
        } else if !self.popping(strip) && unsafe { IsWindowVisible(strip).as_bool() } {
            // A copy could stay invisible until the mouse went over it: its taskbar came to lie
            // above it, or what it showed got lost on the way to the screen (an unchanged image
            // sent again does not always help). Every tick it is put back on top, and every
            // REDRAW_EVERY redrawn.
            raise_over(bar, strip);
            if self.redrawn.get(&(strip.0 as isize)).is_none_or(|at| at.elapsed() >= REDRAW_EVERY) {
                self.redrawn.insert(strip.0 as isize, Instant::now());
                self.refresh(strip);
            }
        }
        pending
    }

    /// Every widget on the taskbars pops out (the program is ending). False when none shows.
    fn pop_all_out(&mut self) -> bool {
        let shown: Vec<HWND> = std::iter::once(self.strip)
            .chain(self.mirrors.iter().map(|m| m.1))
            .chain(self.sensor_strips.iter().map(|m| m.1))
            .filter(|&s| !s.0.is_null() && !float::is_out(self, s) && unsafe { IsWindowVisible(s).as_bool() } && self.view(s).is_some_and(|v| v.size.cx > 1))
            .collect();
        for &s in &shown {
            self.start_pop(s, true);
        }
        !shown.is_empty()
    }

    /// A strip is popping out.
    fn leaving(&self, strip: HWND) -> bool {
        self.mirror_in.iter().any(|(h, _, l)| *h == strip && *l)
    }

    /// A strip is popping in or out (its frames come from TIMER_MIRROR_IN).
    fn popping(&self, strip: HWND) -> bool {
        self.mirror_in.iter().any(|(h, _, _)| *h == strip)
    }

    /// Starts `strip` popping in, or out (`leaving`). A strip turning around part-way continues
    /// from where it is.
    fn start_pop(&mut self, strip: HWND, leaving: bool) {
        let now = Instant::now();
        let t0 = match self.mirror_in.iter().position(|(h, _, _)| *h == strip) {
            Some(i) => {
                let (_, t, was_leaving) = self.mirror_in.remove(i);
                let done = (t.elapsed().as_secs_f32() * 1000.0 / mirror_in_ms()).min(1.0);
                if was_leaving == leaving {
                    t
                } else {
                    now - std::time::Duration::from_secs_f32((1.0 - done) * mirror_in_ms() / 1000.0)
                }
            }
            None => now,
        };
        self.mirror_in.push((strip, t0, leaving));
        let p = (t0.elapsed().as_secs_f32() * 1000.0 / mirror_in_ms()).min(1.0);
        self.mirror_in_frame(strip, if leaving { 1.0 - p } else { p });
        unsafe {
            SetTimer(Some(self.main), TIMER_MIRROR_IN, 15, None);
        }
    }

    /// One frame of a copy popping in (`p` 0 to 1): it grows from 60 % around its centre with a
    /// small overshoot, fades in and is blurred while it moves, like the devices on the strip.
    fn mirror_in_frame(&self, strip: HWND, p: f32) {
        let Some(v) = self.view(strip) else { return };
        if p <= 0.0 {
            self.push_px_at(strip, &vec![0; v.px.len()], v.size, None);
            return;
        }
        if p >= 1.0 {
            self.push(strip);
            return;
        }
        let (c1, c3) = (1.70158f32, 2.70158f32);
        let back = 1.0 + c3 * (p - 1.0).powi(3) + c1 * (p - 1.0).powi(2);
        let k = (0.6 + 0.4 * back).max(0.05);
        let blur = ((1.0 - p) * (1.0 - p) * 4.0 * v.scale).round() as usize;
        let fade = p * p * (3.0 - 2.0 * p);
        let px = pop_pixels(&v.px, v.size.cx as usize, v.size.cy as usize, k, blur, fade);
        self.push_px_at(strip, &px, v.size, None);
    }

    /// TIMER_MIRROR_IN: advances the strips popping in or out; a copy that has popped out is
    /// destroyed, the main strip hidden. Stops when none is left.
    fn mirror_in_step(&mut self) {
        let list = std::mem::take(&mut self.mirror_in);
        let mut left = false;
        for (strip, t0, leaving) in list {
            let p = (t0.elapsed().as_secs_f32() * 1000.0 / mirror_in_ms()).min(1.0);
            self.mirror_in_frame(strip, if leaving { 1.0 - p } else { p });
            if p < 1.0 {
                self.mirror_in.push((strip, t0, leaving));
            } else if leaving {
                unsafe {
                    // The main strip, a parked copy and a copy hidden for lack of room wait hidden.
                    if strip == self.strip || self.parked.iter().chain(self.sensor_strips.iter()).any(|m| m.1 == strip) || self.mirrors.iter().any(|m| m.1 == strip) {
                        let _ = ShowWindow(strip, SW_HIDE);
                        self.push(strip); // full content again for its next appearance
                    } else if is_our_strip(strip) {
                        self.views.remove(&(strip.0 as isize));
                        let _ = DestroyWindow(strip);
                        left = true;
                    }
                }
            }
        }
        // Those beside it close up now, not at the next tick.
        if left && self.drag.is_none() {
            self.ghosts.borrow_mut().clear();
            self.last_place = Default::default();
            self.place();
            for i in 0..self.mirrors.len() {
                self.place_mirror_at(i);
            }
            self.place_sensors();
        }
        if self.mirror_in.is_empty() {
            unsafe {
                let _ = KillTimer(Some(self.main), TIMER_MIRROR_IN);
            }
        }
    }

    /// Places a copy just left of the secondary taskbar's clock (Windows 10 / ExplorerPatcher
    /// layout), or, when there is no clock window (Windows 11 draws it itself), just left of the
    /// first notification-area item that UI Automation reports (see tray_probe).
    /// Returns true while waiting for a check of the copy's place or available room.
    fn place_mirror(&mut self, bar: HWND, strip: HWND) -> bool {
        if float::is_out(self, strip) {
            if unsafe { IsWindowVisible(strip).as_bool() } {
                // Pulled off the main taskbar, it leaves the others with an animation; there the
                // widget itself goes on in its own window.
                if bar == self.taskbar {
                    unsafe {
                        let _ = ShowWindow(strip, SW_HIDE);
                    }
                } else {
                    self.pop_out.borrow_mut().push(strip);
                }
            }
            return false;
        }
        let sensor = self.is_sensor(strip);
        // The sensors' widget says nothing about the devices' room.
        let forget = |a: &Self| {
            if !sensor {
                a.forget_room(bar);
            }
        };
        unsafe {
            // A copy is a topmost window of its own: it must not stay over a full-screen game or
            // video on that monitor (the taskbar itself goes behind those).
            if !is_child(strip) && fullscreen_over(bar) {
                forget(self);
                if IsWindowVisible(strip).as_bool() {
                    let _ = ShowWindow(strip, SW_HIDE);
                }
                return false;
            }
            let mut br = RECT::default();
            let _ = GetWindowRect(bar, &mut br);
            let dpi = GetDpiForWindow(bar);
            let s = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
            // Its own render: its own size, for its own taskbar's orientation.
            let Some(size) = self.view(strip).filter(|v| v.size.cx > 0).map(|v| v.size) else {
                forget(self);
                return true;
            };
            if br.bottom - br.top > br.right - br.left {
                // A vertical taskbar (left / right): like the main one, just above its clock and
                // centred across its width.
                if !self.strip_vertical(strip) {
                    forget(self);
                    return true; // rendered for a horizontal one: drawn again first
                }
                dbg_log(&format!("mirror: vertical bar {bar:?} rect {},{},{},{} main vertical {}", br.left, br.top, br.right, br.bottom, self.vertical));
                let bottom = match FindWindowExW(Some(bar), None, w!("ClockButton"), None) {
                    Ok(clock) if !clock.0.is_null() && IsWindowVisible(clock).as_bool() => {
                        let mut cr = RECT::default();
                        let _ = GetWindowRect(clock, &mut cr);
                        cr.top
                    }
                    // Windows 11 (with a vertical-taskbar mod) draws the clock itself: ask UI
                    // Automation where its notification-area items start, as for horizontal ones.
                    _ => match batteryhub::tray_probe::tray_left(bar, br, self.main, WM_TRAY_PROBED) {
                        batteryhub::tray_probe::TrayEdge::Known(y) => y,
                        batteryhub::tray_probe::TrayEdge::Pending => {
                            forget(self);
                            return true;
                        }
                        batteryhub::tray_probe::TrayEdge::Unknown => br.bottom - (130.0 * s) as i32,
                    },
                };
                let mut p = POINT { x: br.left, y: bottom };
                to_bar(bar, &mut p);
                let mut top = p.y - size.cy - (2.0 * s) as i32;
                // The sensors' widget goes above the devices' one.
                if sensor {
                    let gap = (4.0 * s) as i32;
                    if let Some((_, above, _, _)) = self.device_widget_on(bar) {
                        top = top.min(above - size.cy - gap);
                    }
                    // Stacked above it: the later readings, so CPU is the highest.
                    let mine = self.sensor_order(strip);
                    for &(_, other) in self.sensor_strips.iter().filter(|m| m.0 == bar) {
                        if self.sensor_order(other) > mine && let Some(v) = self.view(other).filter(|v| v.size.cy > 0) {
                            top -= v.size.cy + gap;
                        }
                    }
                }
                let gap = self.layout_of(strip).offset;
                if gap > 0 {
                    top -= (gap as f32 * s) as i32;
                }
                let mut client = RECT::default();
                let _ = GetClientRect(bar, &mut client);
                let left = ((client.right - size.cx) / 2).max(0);
                forget(self);
                self.show_mirror_at(bar, strip, left, top.max(0), size);
                return false;
            }
            // StartAllBack draws its own notification area: the clock may not be a separate
            // child window there, but TrayNotifyWnd is (#612). Its left edge is where the tray
            // starts, so the widget must stay to the left of it.
            let mut tray_rect = RECT::default();
            let has_tray = FindWindowExW(Some(bar), None, w!("TrayNotifyWnd"), None).is_ok_and(|tray| {
                tray_rect = rect_on(bar, tray);
                IsWindowVisible(tray).as_bool()
                    && tray_rect.left > br.left
                    && tray_rect.left < br.right
                    && tray_rect.right > tray_rect.left
                    && tray_rect.top < br.bottom
                    && tray_rect.bottom > br.top
            });
            let right = if has_tray {
                tray_start(bar, self.held_tray_left(bar, tray_rect.left))
            } else {
                match FindWindowExW(Some(bar), None, w!("ClockButton"), None) {
                    Ok(clock) if !clock.0.is_null() && IsWindowVisible(clock).as_bool() => {
                        rect_on(bar, clock).left
                    }
                    // Windows 11 draws this taskbar's clock itself: ask UI Automation where its
                    // notification-area items start (cached; an estimate until the first answer).
                    _ => match batteryhub::tray_probe::tray_left(bar, br, self.main, WM_TRAY_PROBED) {
                        batteryhub::tray_probe::TrayEdge::Known(x) => x,
                        // Not known yet (well under a second): stay hidden rather than show the copy in
                        // the wrong place; WM_TRAY_PROBED places it as soon as the answer is there.
                        batteryhub::tray_probe::TrayEdge::Pending => {
                            forget(self);
                            return true;
                        }
                        batteryhub::tray_probe::TrayEdge::Unknown => br.right - (130.0 * s) as i32,
                    },
                }
            };
            let lay = self.layout_of(strip);
            let Some(left) = self.spot_left(strip, bar, br, right, size.cx, s, &lay) else {
                forget(self);
                return true;
            };
            let mut client = RECT::default();
            let _ = GetClientRect(bar, &mut client);
            let top = ((client.bottom - size.cy) / 2).max(0);
            // Narrow the task buttons so they never slide under the copy.
            let buttons = if bar == self.taskbar { w!("ReBarWindow32") } else { w!("WorkerW") };
            if (bar != self.taskbar || lay.side == SIDE_RIGHT)
                && let Ok(worker) = FindWindowExW(Some(bar), None, buttons, None)
            {
                let wr = rect_on(bar, worker);
                let mut tl = POINT { x: wr.left, y: wr.top };
                to_bar(bar, &mut tl);
                if tl.x + (wr.right - wr.left) > left && left > tl.x {
                    let _ = MoveWindow(worker, child_x(bar, tl.x, left - tl.x), tl.y, left - tl.x, wr.bottom - wr.top, true);
                }
            }
            // Not enough room beside this taskbar's task buttons: rings, else hidden (see tick).
            let Some(room) = self.room_or_squeeze(strip, bar, br, left, top, size.cx, right, s, &lay) else {
                return true;
            };
            if !sensor {
                self.rooms.borrow_mut().insert(bar.0 as isize, room);
            }
            // No room where it was put: it stands by the clock rather than vanishes.
            // The next place to try: by the clock, left, by the icons, and last the notification area.
            let fallen = self.fell_right.borrow().get(&(strip.0 as isize)).copied().unwrap_or(0);
            let last = if self.device_strips.get(&(strip.0 as isize)).is_some_and(|k| !k.starts_with("addon:")) { 1 } else { 4 };
            if !room && sensor && fallen < last {
                self.fell_right.borrow_mut().insert(strip.0 as isize, fallen + 1);
                return true;
            }
            if !room && sensor && float::jump_out(self, bar, strip, left) {
                return false;
            }
            if !room {
                if sensor && fallen == 4 {
                    self.sensor_tray.borrow_mut().insert(strip.0 as isize);
                } else if sensor && fallen == last {
                    // A device's: its own place is tried again at the next tick.
                    self.fell_right.borrow_mut().remove(&(strip.0 as isize));
                }
                self.glides.borrow_mut().retain(|g| g.strip != strip);
                // Pops out (place_mirror_at starts it), then hides.
                if IsWindowVisible(strip).as_bool() {
                    self.pop_out.borrow_mut().push(strip);
                }
                return false;
            }
            self.show_mirror_at(bar, strip, left, top, size);
        }
        false
    }

    /// Where the devices' widget shows on `bar`: (left, top, right, bottom), client coordinates.
    fn device_widget_on(&self, bar: HWND) -> Option<(i32, i32, i32, i32)> {
        let strip = if bar == self.taskbar { self.strip } else { self.mirrors.iter().find(|m| m.0 == bar)?.1 };
        self.widget_rect(bar, strip)
    }

    /// Where the shown widget `strip` is on `bar` (left, top, right, bottom), or is gliding to.
    fn widget_rect(&self, bar: HWND, strip: HWND) -> Option<(i32, i32, i32, i32)> {
        unsafe {
            if strip.0.is_null() || !IsWindowVisible(strip).as_bool() {
                return None;
            }
            let r = rect_on(bar, strip);
            let (mut a, mut b) = (POINT { x: r.left, y: r.top }, POINT { x: r.right, y: r.bottom });
            to_bar(bar, &mut a);
            to_bar(bar, &mut b);
            // Gliding somewhere: where it will be, so what keeps beside it moves along.
            let to = self.glides.borrow().iter().find(|g| g.strip == strip && !self.leaving(strip)).map(|g| {
                let mut to = g.to;
                // A popup's target is in screen coordinates, a child's already in the bar's.
                let w = r.right - r.left;
                if is_child(strip) {
                    to.x = child_x(bar, to.x, w);
                } else {
                    to.x = flipped(bar, RECT { left: to.x, right: to.x + w, ..r }).left;
                    to_bar(bar, &mut to);
                }
                to
            });
            let (dx, dy) = to.map_or((0, 0), |to| (to.x - a.x, to.y - a.y));
            Some((a.x + dx, a.y + dy, b.x + dx, b.y + dy))
        }
    }

    /// Moves a copy to `left`, `top` (client coordinates of its taskbar) unless it is already there.
    /// Moving or resizing a layered child window can drop what it shows until its next update
    /// (it stayed blank until the mouse went over it), so it gets its image again after a move.
    fn show_mirror_at(&self, bar: HWND, strip: HWND, left: i32, top: i32, size: SIZE) {
        unsafe {
            let mut cur = RECT::default();
            let _ = GetWindowRect(strip, &mut cur);
            let mut cp = POINT { x: rect_on(bar, strip).left, y: cur.top };
            to_bar(bar, &mut cp);
            let hidden = !IsWindowVisible(strip).as_bool();
            let same = cp.x == left && cp.y == top && cur.right - cur.left == size.cx && cur.bottom - cur.top == size.cy;
            if is_child(strip) {
                // Shown, same size, only a new place: it glides there, like the main strip.
                let same_size = cur.right - cur.left == size.cx && cur.bottom - cur.top == size.cy;
                let to = POINT { x: child_x(bar, left, size.cx), y: top };
                let from = POINT { x: child_x(bar, cp.x, cur.right - cur.left), y: cp.y };
                if !hidden && same_size && !self.popping(strip) && !segmented(bar) && self.glide_to(strip, from, to, bar_scale(bar)) {
                    let _ = SetWindowPos(strip, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                    return;
                }
                self.glides.borrow_mut().retain(|g| g.strip != strip);
                if hidden || !same || covered_by_others(strip) {
                    let _ = SetWindowPos(strip, Some(HWND_TOP), to.x, top, size.cx, size.cy, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                    if !self.popping(strip) {
                        self.push(strip);
                    }
                }
                return;
            }
            if hidden || !same {
                // A popup: screen coordinates, above the (topmost) taskbar.
                let sp = on_screen(bar, left, top, size.cx);
                // Shown, same size, only a new place: it glides there (glide_step), like the main strip.
                let same_size = cur.right - cur.left == size.cx && cur.bottom - cur.top == size.cy;
                let from = POINT { x: cur.left, y: cur.top };
                if !hidden && same_size && !self.popping(strip) && self.glide_to(strip, from, sp, bar_scale(bar)) {
                    return;
                }
                self.glides.borrow_mut().retain(|g| g.strip != strip);
                if !hidden && same_size && self.follows_mouse(strip) {
                    let _ = SetWindowPos(strip, None, sp.x, sp.y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                } else if self.popping(strip) {
                    let _ = SetWindowPos(strip, Some(HWND_TOPMOST), sp.x, sp.y, size.cx, size.cy, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                } else {
                    // New image, size and place in one step, then shown (on top) if it was hidden.
                    let Some(v) = self.view(strip) else { return };
                    let px = if strip == self.hovered && v.lit.len() == v.px.len() { &v.lit } else { &v.px };
                    self.push_px_at(strip, px, v.size, Some(sp));
                    if hidden {
                        let _ = SetWindowPos(strip, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
                    }
                }
            }
        }
    }

    // ---- notification-area fallback ------------------------------------------------------------

    fn tray_data(&self, uid: u32) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.main, uID: uid, ..Default::default() }
    }

    /// One icon per device with its level drawn in it; the tooltip is the same as on the strip.
    fn sync_tray(&mut self) {
        let light = self.light;
        let normal = if light { rgb(20, 20, 20) } else { rgb(255, 255, 255) };
        let size = unsafe { windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CXSMICON, windows::Win32::UI::HiDpi::GetDpiForSystem()) };
        let devices = self.visible();
        let mut wanted: Vec<TrayIcon> = devices
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let th = settings::threshold(SETTINGS_KEY, &d.key);
                let text = if d.percent >= 0 { d.percent.to_string() } else { "?".into() };
                (d.key.clone(), text, ui::level_color(d, light, normal, th), d.percent, self.tip_text(i))
            })
            .collect();
        if wanted.is_empty() {
            wanted.push(("\u{0}none".into(), "-".into(), normal, -1, tr("BatteryHub: no devices found")));
        }
        let keep: HashSet<String> = wanted.iter().map(|w| w.0.clone()).collect();
        let stale: Vec<String> = self.tray.keys().filter(|k| !keep.contains(*k) && !k.starts_with(SENSOR_TRAY)).cloned().collect();
        for k in stale {
            self.remove_tray_icon(&k);
        }
        for (key, text, color, level, tip) in wanted {
            let Some(icon) = ui::number_icon(&text, color, level, size, light) else {
                continue;
            };
            // The id comes from the device key, so a device keeps its icon id across restarts and
            // Windows remembers per device whether it is shown on the taskbar or hidden.
            let uid = match self.tray.get(&key) {
                Some((u, _)) => *u,
                None => tray_uid(&key, self.tray.values().map(|v| v.0).collect()),
            };
            let mut d = self.tray_data(uid);
            d.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP;
            d.uCallbackMessage = WM_TRAY;
            d.hIcon = icon;
            ui::fill_wide(&mut d.szTip, &tip);
            unsafe {
                let known = self.tray.contains_key(&key);
                if !known || !Shell_NotifyIconW(NIM_MODIFY, &d).as_bool() {
                    let _ = Shell_NotifyIconW(NIM_ADD, &d);
                }
            }
            if let Some((_, old)) = self.tray.insert(key, (uid, icon)) {
                unsafe {
                    let _ = DestroyIcon(old);
                }
            }
        }
    }

    /// The widgets that found no room on any taskbar show as notification-area icons, with their
    /// reading in them.
    fn sync_sensor_tray(&mut self) {
        if self.sensor_tray.borrow().is_empty() && !self.tray.keys().any(|k| k.starts_with(SENSOR_TRAY)) {
            return;
        }
        let light = self.light;
        let normal = if light { rgb(20, 20, 20) } else { rgb(255, 255, 255) };
        let size = unsafe { windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CXSMICON, windows::Win32::UI::HiDpi::GetDpiForSystem()) };
        let readings = drawn::readings();
        let mut wanted: Vec<(String, String, String)> = Vec::new();
        for h in self.sensor_tray.borrow().iter() {
            let Some(slot) = self.sensor_kinds.get(h) else { continue };
            let Some(d) = readings.iter().find(|d| drawn::slot_of(d) == *slot) else { continue };
            let text = if d.percent >= 0 { d.percent.to_string() } else { d.level_text.split_whitespace().next().unwrap_or("-").to_string() };
            wanted.push((format!("{SENSOR_TRAY}{slot}"), text, d.name.clone()));
        }
        let keep: HashSet<&String> = wanted.iter().map(|w| &w.0).collect();
        let stale: Vec<String> = self.tray.keys().filter(|k| k.starts_with(SENSOR_TRAY) && !keep.contains(k)).cloned().collect();
        for k in stale {
            self.remove_tray_icon(&k);
        }
        for (key, text, tip) in wanted {
            let Some(icon) = ui::number_icon(&text, normal, -1, size, light) else { continue };
            let uid = match self.tray.get(&key) {
                Some((u, _)) => *u,
                None => tray_uid(&key, self.tray.values().map(|v| v.0).collect()),
            };
            let mut d = self.tray_data(uid);
            d.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP;
            d.uCallbackMessage = WM_TRAY;
            d.hIcon = icon;
            ui::fill_wide(&mut d.szTip, &tip);
            unsafe {
                if !self.tray.contains_key(&key) || !Shell_NotifyIconW(NIM_MODIFY, &d).as_bool() {
                    let _ = Shell_NotifyIconW(NIM_ADD, &d);
                }
            }
            if let Some((_, old)) = self.tray.insert(key, (uid, icon)) {
                unsafe {
                    let _ = DestroyIcon(old);
                }
            }
        }
    }

    fn remove_tray_icon(&mut self, key: &str) {
        if let Some((uid, icon)) = self.tray.remove(key) {
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &self.tray_data(uid));
                let _ = DestroyIcon(icon);
            }
        }
    }

    /// The app's own notification-area icon: shown while the strip has nothing to show because the
    /// empty-strip icon is turned off, so the menu stays a right-click away.
    fn sync_app_icon(&mut self) {
        let want = self.hide_empty && self.loaded && !self.fallback && self.visible().is_empty();
        unsafe {
            match (want, self.app_icon) {
                (true, None) => {
                    let size = windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CXSMICON, windows::Win32::UI::HiDpi::GetDpiForSystem());
                    let hinst = GetModuleHandleW(None).unwrap_or_default();
                    let Ok(h) = LoadImageW(Some(hinst.into()), windows::core::PCWSTR(1 as _), IMAGE_ICON, size, size, LR_DEFAULTCOLOR) else { return };
                    let icon = HICON(h.0);
                    let mut d = self.tray_data(APP_UID);
                    d.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP;
                    d.uCallbackMessage = WM_TRAY;
                    d.hIcon = icon;
                    ui::fill_wide(&mut d.szTip, &tr("BatteryHub: no devices found"));
                    if !Shell_NotifyIconW(NIM_MODIFY, &d).as_bool() {
                        let _ = Shell_NotifyIconW(NIM_ADD, &d);
                    }
                    self.app_icon = Some(icon);
                }
                (false, Some(icon)) => {
                    let _ = Shell_NotifyIconW(NIM_DELETE, &self.tray_data(APP_UID));
                    let _ = DestroyIcon(icon);
                    self.app_icon = None;
                }
                _ => {}
            }
        }
    }

    fn remove_tray(&mut self) {
        let keys: Vec<String> = self.tray.keys().cloned().collect();
        for k in keys {
            self.remove_tray_icon(&k);
        }
    }

    /// Keeps the strip just left of the notification area (checked every second, like the original).
    fn place(&mut self) {
        // The strip owns the open menu; hiding, popping or moving it now dismisses the menu and
        // leaves the widget apparently off until the next placement tick brings it back.
        if MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        float::sync(self);
        self.sync_sensor_tray();
        if float::is_out(self, self.strip) {
            unsafe {
                if IsWindowVisible(self.strip).as_bool() {
                    let _ = ShowWindow(self.strip, SW_HIDE);
                }
            }
            return;
        }
        // Waiting for the copies only before the widget first appears (so every taskbar shows it at
        // the same moment): a shown widget keeps following its place while a copy's is not known
        // yet (it moved only on the other monitor after a position change).
        if self.strip.0.is_null() || self.primary_hidden || (!self.mirrors_ready && unsafe { !IsWindowVisible(self.strip).as_bool() }) {
            self.forget_room(self.taskbar);
            return;
        }
        unsafe {
            if self.strip_popup && (fullscreen_over(self.taskbar) || !IsWindowVisible(self.taskbar).as_bool()) {
                self.forget_room(self.taskbar);
                if IsWindowVisible(self.strip).as_bool() {
                    let _ = ShowWindow(self.strip, SW_HIDE);
                }
                return;
            }
            let Ok(tray) = FindWindowExW(Some(self.taskbar), None, w!("TrayNotifyWnd"), None) else {
                self.forget_room(self.taskbar);
                return;
            };
            let mut tr = rect_on(self.taskbar, tray);
            let mut bar = RECT::default();
            let _ = GetWindowRect(self.taskbar, &mut bar);
            // At sign-in Explorer may not have laid the notification area out yet: a 0x0 rectangle
            // at x = 0 put the strip off screen (#1107). Wait for the answer of UI Automation; a
            // notification area that stays 0x0 all session (#1155) is placed where it says the
            // tray items start, else 130 px from the right end like the copies.
            if tr.right <= tr.left || tr.bottom <= tr.top {
                let left = match batteryhub::tray_probe::tray_left(self.taskbar, bar, self.main, WM_TRAY_PROBED) {
                    batteryhub::tray_probe::TrayEdge::Known(x) => x,
                    batteryhub::tray_probe::TrayEdge::Pending => {
                        self.forget_room(self.taskbar);
                        return;
                    }
                    batteryhub::tray_probe::TrayEdge::Unknown => (if self.vertical { bar.bottom } else { bar.right }) - (130.0 * self.scale()) as i32,
                };
                // Known / estimated edge: x on a horizontal taskbar, y on a vertical one.
                tr = if self.vertical { RECT { top: left, ..bar } } else { RECT { left, ..bar } };
            }
            if self.vertical {
                // Above the notification area, centred across the taskbar's width.
                let mut p = POINT { x: bar.left, y: tr.top };
                to_bar(self.taskbar, &mut p);
                let mut client = RECT::default();
                let _ = GetClientRect(self.taskbar, &mut client);
                let mut top = p.y - self.mv.size.cy - (2.0 * self.scale()) as i32;
                if self.offset > 0 {
                    top -= (self.offset as f32 * self.scale()) as i32;
                }
                let top = top.max(0);
                let left = ((client.right - self.mv.size.cx) / 2).max(0);
                self.forget_room(self.taskbar);
                self.place_strip_at(left, top, (tr, bar, top));
                return;
            }
            // Placed as soon as UI Automation has told where the taskbar's items are.
            let lay = self.main_layout();
            let dock = if self.use_tray_space && !self.icons_mode {
                self.tray_space.left(self.main, self.taskbar, tr, self.mv.size.cx)
            } else {
                None
            };
            tr.left = self.held_tray_left(self.taskbar, tr.left);
            let right = tray_start(self.taskbar, tr.left);
            let Some(left) = dock.or_else(|| self.spot_left(self.strip, self.taskbar, bar, right, self.mv.size.cx, self.scale(), &lay)) else {
                self.forget_room(self.taskbar);
                return;
            };
            let mut client = RECT::default();
            let _ = GetClientRect(self.taskbar, &mut client);
            let top = ((client.bottom - self.mv.size.cy) / 2).max(0);

            // Windows 10 / ExplorerPatcher taskbar: narrow the task buttons so they never slide under us.
            if let Ok(rebar) = FindWindowExW(Some(self.taskbar), None, w!("ReBarWindow32"), None).map_err(|_| ()).and_then(|r| if self.align_left { Err(()) } else { Ok(r) }) {
                let rr = rect_on(self.taskbar, rebar);
                let mut tl = POINT { x: rr.left, y: rr.top };
                to_bar(self.taskbar, &mut tl);
                if tl.x + (rr.right - rr.left) > left && left > tl.x {
                    let _ = MoveWindow(rebar, child_x(self.taskbar, tl.x, left - tl.x), tl.y, left - tl.x, rr.bottom - rr.top, true);
                }
            }
            // Not enough room beside the task buttons: rings, else hidden here (see tick).
            let room = if dock.is_some() {
                Some(true)
            } else {
                self.room_or_squeeze(self.strip, self.taskbar, bar, left, top, self.mv.size.cx, right, self.scale(), &lay)
            };
            let Some(room) = room else { return };
            self.rooms.borrow_mut().insert(self.taskbar.0 as isize, room);
            if room {
                self.no_room_since = None;
            } else {
                let since = *self.no_room_since.get_or_insert_with(Instant::now);
                let shown = IsWindowVisible(self.strip).as_bool() && !self.leaving(self.strip);
                if !(shown && since.elapsed() < NO_ROOM_GRACE) {
                    self.glides.borrow_mut().retain(|g| g.strip != self.strip);
                    self.last_place = Default::default();
                    // Pops out (the same animation as everywhere else), then hides.
                    if shown {
                        self.hide_tip();
                        self.start_pop(self.strip, true);
                    }
                    return;
                }
            }
            // Room again: one popping out turns around; a hidden one pops in once shown.
            let strip = self.strip;
            if self.leaving(strip) {
                self.start_pop(strip, false);
            }
            let was = IsWindowVisible(strip).as_bool();
            self.place_strip_at(left, top, (tr, bar, left));
            self.refresh_segments();
            if !was && IsWindowVisible(strip).as_bool() && !self.popping(strip) {
                self.start_pop(strip, false);
            }
        }
    }

    /// A taskbar split into segments (StartAllBack, "up to three segments") shows only its window
    /// region, worked out when its windows move; the strip moves after the notification area did,
    /// so its outer device stayed cut off (#850). While part of the strip is outside the region,
    /// the task buttons' window is resized by a pixel and back to have it worked out again.
    /// shortcut: relies on the taskbar redoing its segments then; if a version does not, the region
    /// itself would have to be widened.
    fn refresh_segments(&mut self) {
        if self.strip_popup || !segmented(self.taskbar) || mirrored(self.taskbar) {
            return;
        }
        let Some(region) = window_region(self.taskbar) else { return };
        unsafe {
            let (mut s, mut b) = (RECT::default(), RECT::default());
            let _ = GetWindowRect(self.strip, &mut s);
            let _ = GetWindowRect(self.taskbar, &mut b);
            let own = CreateRectRgn(s.left - b.left, s.top - b.top, s.right - b.left, s.bottom - b.top);
            let out = CombineRgn(Some(own), Some(own), Some(region.0), RGN_DIFF);
            let _ = DeleteObject(HGDIOBJ(own.0));
            // A few tries per place: a region that never takes the strip in is left alone.
            if out == NULLREGION {
                self.segment_tries = (s.left, 0);
                return;
            }
            if self.segment_tries.0 != s.left {
                self.segment_tries = (s.left, 0);
            }
            if self.segment_tries.1 >= 3 {
                return;
            }
            self.segment_tries.1 += 1;
            let Ok(rebar) = FindWindowExW(Some(self.taskbar), None, w!("ReBarWindow32"), None) else { return };
            let mut r = RECT::default();
            let _ = GetWindowRect(rebar, &mut r);
            let mut at = POINT { x: r.left, y: r.top };
            to_bar(self.taskbar, &mut at);
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            dbg_log("strip outside the taskbar's region: segments worked out again");
            let _ = MoveWindow(rebar, at.x, at.y, (w - 1).max(0), h, true);
            let _ = MoveWindow(rebar, at.x, at.y, w, h, true);
        }
    }

    fn place_strip_at(&mut self, left: i32, top: i32, key: (RECT, RECT, i32)) {
        unsafe {
            if self.strip_popup {
                let sp = on_screen(self.taskbar, left, top, self.mv.size.cx);
                let hidden = !IsWindowVisible(self.strip).as_bool();
                let mut cur = RECT::default();
                let _ = GetWindowRect(self.strip, &mut cur);
                let moved = cur.left != sp.x || cur.top != sp.y || cur.right - cur.left != self.mv.size.cx || cur.bottom - cur.top != self.mv.size.cy;
                if !hidden && !moved && self.last_place == key {
                    return;
                }
                self.last_place = key;
                self.glides.borrow_mut().retain(|g| g.strip != self.strip);
                if self.popping(self.strip) {
                    let _ = SetWindowPos(self.strip, Some(HWND_TOPMOST), sp.x, sp.y, self.mv.size.cx, self.mv.size.cy, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                } else {
                    let px = if self.strip == self.hovered && self.mv.lit.len() == self.mv.px.len() { &self.mv.lit } else { &self.mv.px };
                    self.push_px_at(self.strip, px, self.mv.size, Some(sp));
                    if hidden {
                        let _ = SetWindowPos(self.strip, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
                    }
                }
                return;
            }
            let covered = covered_by_others(self.strip) || !IsWindowVisible(self.strip).as_bool();
            if !covered && self.last_place == key {
                return;
            }
            self.last_place = key;
            self.move_strip(left, top);
        }
    }

    /// Puts the strip at `left`, `top` (taskbar client coordinates), on top of the taskbar's own
    /// windows. A visible strip of the same size glides there (from where it is, also part-way
    /// through a glide) instead of jumping; a new size or a hidden strip is placed right away.
    fn move_strip(&mut self, left: i32, top: i32) {
        let to = POINT { x: child_x(self.taskbar, left, self.mv.size.cx), y: top };
        unsafe {
            let cur = rect_on(self.taskbar, self.strip);
            let mut from = POINT { x: cur.left, y: cur.top };
            to_bar(self.taskbar, &mut from);
            from.x = child_x(self.taskbar, from.x, cur.right - cur.left);
            let same_size = cur.right - cur.left == self.mv.size.cx && cur.bottom - cur.top == self.mv.size.cy;
            let visible = IsWindowVisible(self.strip).as_bool();
            let raise = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            // A segmented taskbar: no glide, it looks at where the strip is when its windows move.
            if visible && same_size && !segmented(self.taskbar) && self.glide_to(self.strip, from, to, self.scale()) {
                let _ = SetWindowPos(self.strip, Some(HWND_TOP), 0, 0, 0, 0, raise);
                return;
            }
            self.glides.borrow_mut().retain(|g| g.strip != self.strip);
            let _ = SetWindowPos(self.strip, Some(HWND_TOP), to.x, top, self.mv.size.cx, self.mv.size.cy, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }

    /// The height shift drawn now (px before scaling): offset_y, or on its way there.
    fn shown_offset_y(&self) -> f32 {
        match self.y_glide {
            Some((from, t0)) => from + (self.offset_y as f32 - from) * glide_ease(t0),
            None => self.offset_y as f32,
        }
    }

    /// `strip`, seen at `from`, is on its way to `to` (or stays on it, from where it is and as fast
    /// as it goes); false when that is not worth it and it is just put there.
    fn glide_to(&self, strip: HWND, from: POINT, to: POINT, s: f32) -> bool {
        let mut glides = self.glides.borrow_mut();
        if let Some(g) = glides.iter_mut().find(|g| g.strip == strip) {
            g.to = to;
        } else if self.follows_mouse(strip) || far_enough(from, to, s) {
            glides.push(Glide { strip, to, vis: (from.x as f32, from.y as f32), speed: (0.0, 0.0), at: Instant::now() });
        } else {
            return false;
        }
        float::pace(self.main.0 as isize, Some(0));
        true
    }

    /// One frame of the widgets moving and / or the height shift changing, at the screen's rate.
    fn glide_step(&mut self) {
        let mut glides = std::mem::take(&mut *self.glides.borrow_mut());
        glides.retain_mut(|g| {
            let strip = g.strip;
            if (strip != self.strip && !self.mirrors.iter().chain(&self.sensor_strips).any(|m| m.1 == strip)) || unsafe { !IsWindowVisible(strip).as_bool() } {
                return false;
            }
            let ms = g.at.elapsed().as_millis() as u64;
            g.at += std::time::Duration::from_millis(ms);
            // The one in the hand keeps closer to the mouse than the others to their places.
            let held = self.follows_mouse(strip);
            for _ in 0..ms.min(96) * if held { 2 } else { 1 } {
                (g.vis, g.speed) = float::spring(g.vis, g.speed, g.to);
            }
            let there = (g.to.x as f32 - g.vis.0).abs().max((g.to.y as f32 - g.vis.1).abs()) < 0.6 && g.speed.0.abs() + g.speed.1.abs() < 0.5;
            let at = if there { g.to } else { POINT { x: g.vis.0.round() as i32, y: g.vis.1.round() as i32 } };
            // Its image again once it is there: a move can drop it (see show_mirror_at).
            if there && !is_child(strip) && let Some(v) = self.view(strip) {
                let px = if strip == self.hovered && v.lit.len() == v.px.len() { &v.lit } else { &v.px };
                self.push_px_at(strip, px, v.size, Some(at));
            } else {
                unsafe {
                    let _ = SetWindowPos(strip, None, at.x, at.y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                }
                if there {
                    self.push(strip);
                }
            }
            !there
        });
        self.glides.borrow_mut().extend(glides);
        if let Some((_, t0)) = self.y_glide {
            if glide_ease(t0) >= 1.0 {
                self.y_glide = None;
            }
            self.paint();
        }
        if self.y_glide.is_none() && self.glides.borrow().is_empty() {
            float::pace(self.main.0 as isize, None);
        }
    }

    // ---- hover card ----------------------------------------------------------------------------

    /// Records the levels of this read in the 7-day history (one point per change of level or
    /// charging state, or every 10 minutes), drops what is older than 7 days, and saves it on a
    /// worker thread at most every 10 minutes (right away while a dashboard shows it).
    fn record_history(&mut self, fresh: &[DeviceStatus]) {
        let now = batteryhub::history::now_secs();
        let gap = batteryhub::history::gap_limit(refresh_minutes());
        for s in fresh {
            if s.has_live_state() && s.percent >= 0 && self.seen_saved.contains_key(&s.key) && !settings::battery_only(SETTINGS_KEY, &s.key) {
                self.history.record(&s.key, now, s.percent, s.charging, s.is_full(), gap);
                if let Some(b) = s.buds {
                    for (side, level, charging) in [("L", b.left, b.left_charging), ("R", b.right, b.right_charging)] {
                        if level >= 0 {
                            self.history.record(&format!("{}#{side}", s.key), now, level, charging, false, gap);
                        }
                    }
                }
            }
        }
        if self.history_pruned.is_none_or(|last| last.elapsed().as_secs() >= 60) {
            self.history.prune(now);
            self.history_pruned = Some(Instant::now());
        }
        self.finish_history_save();
        let live = dashboard_open();
        if live {
            // The dashboard reads the file: give it the latest reading too.
            self.history.flush();
        }
        let due = self.history_saved.is_none_or(|t| t.elapsed().as_secs() >= batteryhub::history::STEP_SECS);
        if self.history.is_dirty() && (due || live) {
            let main = self.main.0 as usize;
            let started = self.history_writer.start(&mut self.history, history_path(), move || unsafe {
                let _ = PostMessageW(Some(HWND(main as *mut c_void)), WM_HISTORY_SAVED, WPARAM(0), LPARAM(0));
            });
            if started {
                self.history_saved = Some(Instant::now());
            }
        }
    }

    /// Stores what is kept in memory and writes the history now (exit, sign-out, sleep).
    fn save_history_now(&mut self) {
        if let Err(e) = self.history_writer.save_now(&mut self.history, &history_path()) {
            self.history_saved = None;
            dbg_log(&format!("cannot save battery history: {e}"));
        }
    }

    fn finish_history_save(&mut self) {
        if let Some(result) = self.history_writer.finish_ready(&mut self.history) {
            match result {
                Ok(()) => batteryhub::dashboard::notify_history_changed(),
                Err(e) => {
                    self.history_saved = None;
                    dbg_log(&format!("cannot save battery history: {e}"));
                }
            }
        }
    }

    /// What the card of `d` shows: when this changes, the card is drawn again. The minute is part
    /// of it, so the chart's time axis moves on while the mouse rests on a device. The look (theme,
    /// colours, threshold, picture) is part of it too: the next opening shows a change at once.
    fn card_signature(&self, d: &DeviceStatus, now: u64, age: Option<&str>) -> u64 {
        let h = self.history.points(&d.key);
        let last = self.history.latest(&d.key).map(|p| (p.t, p.level, p.flags));
        let text = format!(
            "{:?}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{:?}|{:?}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
            card_opts(&d.key),
            d.key,
            d.name,
            d.percent,
            d.level_text,
            d.charging,
            d.full,
            d.asleep,
            d.via,
            self.card_look(d).key(),
            self.scale().to_bits(),
            last,
            h.len(),
            now / 60,
            self.card_scrub.as_ref().filter(|(k, _)| *k == d.key).map(|(_, t)| t),
            d.buds,
            d.dock_percent,
            // The buds' own charts.
            ["#L", "#R"].map(|side| self.history.latest(&format!("{}{side}", d.key)).map(|p| (p.t, p.level, p.flags))),
            card_dpi(d),
            self.card_dpi_hover
        );
        let reading = if d.kind == DeviceKind::InputMethod {
            let detail = self.input_method.as_ref().map(|r| r.detail.as_str()).unwrap_or("");
            batteryhub::util::fnv1a(&format!("{}|{detail}", d.level_text)) as u64
        } else if d.is_system() {
            drawn::said_so_far()
        } else {
            0
        };
        let threshold = if d.is_system() { 0 } else { settings::threshold(SETTINGS_KEY, &d.key) };
        let picture = settings::card_bg_file(SETTINGS_KEY, &d.key).map(|path| (path, settings::card_bg_dim(SETTINGS_KEY, &d.key)));
        batteryhub::util::fnv1a(&format!(
            "{text}|{reading}|{age:?}|{}|{}|{}|{threshold}|{picture:?}|{}",
            d.is_charging_estimated(),
            d.awaiting_report,
            self.card_scrim.0,
            d.connected
        )) as u64
    }

    /// The card's content for `d`: from the cache when nothing changed, else drawn again.
    fn card_content(&mut self, d: &DeviceStatus) -> (Rc<CardContent>, Option<u32>) {
        let now = batteryhub::history::now_secs();
        let measured = d.measured_at.map(|at| card_measurement_age(at, now));
        let age = measured.as_ref().map(|(label, _)| label.as_str());
        let next = measured.as_ref().map(|(_, next)| *next);
        let base_sig = self.card_signature(d, now, age);
        // The noise control is painted over the card drawn without it: its moves do not draw
        // the text and the chart again.
        let view = self.noise_shown(d).then(|| self.noise_view(d));
        let sig = match &view {
            Some(v) => batteryhub::util::fnv1a(&format!("{base_sig}|{v:?}")) as u64,
            None => base_sig,
        };
        if let Some(c) = self.card_cache.iter().find(|c| c.key == d.key && c.sig == sig) {
            return (c.clone(), next);
        }
        let t0 = Instant::now();
        let base = match &self.card_noise_base {
            Some((k, s, r)) if view.is_some() && *k == d.key && *s == base_sig => r.clone(),
            _ => {
                let mut r = self.render_card_base(d, now, age);
                if let Some(path) = settings::card_bg_file(SETTINGS_KEY, &d.key) {
                    if !card_background(&path, r.w, r.h, cards::card_radius(self.scale()), self.card_scrim, settings::card_bg_dim(SETTINGS_KEY, &d.key), &mut r.px) {
                        dbg_log(&format!("card picture not readable: {path}"));
                    }
                }
                let r = Rc::new(r);
                if view.is_some() {
                    self.card_noise_base = Some((d.key.clone(), base_sig, r.clone()));
                }
                r
            }
        };
        let r = match &view {
            Some(v) => self.paint_noise(&base, d, v),
            None => (*base).clone(),
        };
        let (w, h, px) = (r.w, r.h, r.px);
        prof::add(&prof::RENDERS, 1);
        prof::add(&prof::RENDER_US, t0.elapsed().as_micros() as u64);
        let c = Rc::new(CardContent { sig, key: d.key.clone(), w, h, px, half: std::cell::OnceCell::new(), dpi_hits: r.dpi_hits, chart: r.chart, noise: r.noise_hits });
        self.card_cache.retain(|o| o.key != d.key);
        self.card_cache.insert(0, c.clone());
        self.card_cache.truncate(2);
        (c, next)
    }

    /// Shows the card for device `i` above (or below) its part of `strip`.
    fn show_card(&mut self, i: usize, strip: HWND, from: i32, to: i32) {
        let Some(d) = self.strip_device(strip, i) else { return };
        float::card_taken();
        self.show_card_of(d, strip, from, to);
    }

    /// The card of `d`, beside the part `from`..`to` of the window `strip` (a widget, on or off
    /// the taskbar).
    fn show_card_of(&mut self, d: DeviceStatus, strip: HWND, from: i32, to: i32) {
        if self.card.0.is_null() {
            self.card = create_card(self.main);
        }
        if self.card.0.is_null() {
            return;
        }
        // The dashboard's theme as it is now: a change shows on the next card.
        self.card_theme = Some(menu_theme());
        self.card_motion = true;
        let opening = !(self.card_anim.visible && self.card_anim.showing && self.card_anim.content.as_ref().is_some_and(|c| c.key == d.key));
        self.noise_sync(&d, opening);
        let look = self.card_look(&d);
        self.card_scrim = look.bg;
        let (content, next) = self.card_content(&d);
        let (w, h) = (content.w, content.h);
        unsafe {
            if let Some(seconds) = next {
                SetTimer(Some(self.main), TIMER_CARD_AGE, seconds * 1000, None);
            } else {
                let _ = KillTimer(Some(self.main), TIMER_CARD_AGE);
            }
            let mut rc = RECT::default();
            let _ = GetWindowRect(strip, &mut rc);
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(strip, MONITOR_DEFAULTTONEAREST), &mut mi);
            let gap = (8.0 * self.scale()) as i32;
            let work = mi.rcWork;
            let vertical = self.strip_vertical(strip);
            let (x, y, slide) = if vertical {
                // Beside the taskbar, level with the hovered device (no slide: it fades in).
                let mid = (mi.rcMonitor.left + mi.rcMonitor.right) / 2;
                let x = if rc.left < mid { rc.right + gap } else { rc.left - w - gap };
                let y = (rc.top + (from + to) / 2 - h / 2).clamp(work.top + gap, (work.bottom - h - gap).max(work.top));
                // Slides 10 px sideways, away from the taskbar.
                (x, y, (10.0 * self.scale()) as i32 * if x > rc.left { -1 } else { 1 })
            } else {
                let x = (rc.left + (from + to) / 2 - w / 2).clamp(work.left + gap, (work.right - w - gap).max(work.left));
                let y = if rc.top - h - gap >= work.top { rc.top - h - gap } else { rc.bottom + gap };
                // Slides 10 px towards its place: up when above the taskbar, down when below it.
                (x, y, (10.0 * self.scale()) as i32 * if y < rc.top { 1 } else { -1 })
            };
            let was_shown = self.begin_card(content, &d.key, (x, y, slide), vertical, &look);
            let _ = SetWindowPos(self.card, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            if !was_shown {
                SetTimer(Some(self.main), TIMER_TRAY_OVERFLOW, 80, None);
            }
        }
        // A tooltip of the noise control follows the card.
        self.noise_tip_refresh();
    }

    /// The card's animation towards `content` at (x, y) with its slide: a fade-in, a switch from
    /// the card on screen, or new values in place. True when a card was already on screen.
    fn begin_card(&mut self, content: Rc<CardContent>, key: &str, (x, y, slide): (i32, i32, i32), vertical: bool, look: &cards::CardLook) -> bool {
        let h = content.h;
        let timer = |main: HWND| unsafe {
            if !main.0.is_null() {
                SetTimer(Some(main), TIMER_CARD, 15, None);
            }
        };
        {
            let was_shown = self.card_anim.visible && self.card_anim.showing;
            self.card_dpi_hover = None;
            let old_key = self.card_anim.content.as_ref().map(|c| c.key.clone());
            let same = was_shown && old_key.as_deref() == Some(key);
            let old = std::mem::take(&mut self.card_anim);
            // Already open on another device: blend the old card into the new one. A switch while
            // another is still running starts from what is on screen now (no jump back), and the
            // card that is more visible at that moment is the one that fades out.
            // An add-on's device says something else (muted, another volume): the words fade over in
            // place. A fade that is already running goes on, towards the new words.
            let changed = same && old.at.is_none() && addon_host::is_device_key(key) && old.content.as_ref().is_some_and(|c| c.sig != content.sig);
            let prev = match (&old.content, was_shown && (!same || changed)) {
                (Some(c), true) => {
                    let outgoing = match (&old.prev, old.at) {
                        (Some((_, _, p)), Some(at)) if at.elapsed().as_secs_f32() * 1000.0 < CARD_CROSS_MS * 0.5 => p.clone(),
                        _ => c.clone(),
                    };
                    let (dx, dw) = if old.drawn.1 > 0 { old.drawn } else { (old.x, c.w) };
                    Some((dx, dw, outgoing))
                }
                _ if same => old.prev.clone(),
                _ => None,
            };
            let crossing = was_shown && (!same || changed) && prev.is_some();
            let prev_y = if old.drawn.1 > 0 { old.drawn_y } else { old.y };
            let prev_h = if old.drawn_h > 0 { old.drawn_h } else { old.content.as_ref().map_or(h, |c| c.h) };
            let (bg, border) = (look.bg, look.border);
            let radius = cards::card_radius(self.scale());
            let scale = self.scale();
            self.card_anim =
                CardAnim {
                at: old.at,
                showing: true,
                visible: true,
                x,
                y,
                slide,
                content: Some(content),
                prev,
                drawn: old.drawn,
                vertical,
                prev_y,
                drawn_y: old.drawn_y,
                prev_h,
                drawn_h: old.drawn_h,
                bg,
                border,
                radius,
                scale,
            };
            if crossing {
                self.card_anim.at = Some(Instant::now());
                timer(self.main);
            } else if same && self.card_anim.at.is_none() {
                // Same device, new values that cannot be blended: swap the content at once.
                self.card_frame(1.0);
            } else if was_shown && !same {
                // Another device whose card has another height (e.g. earbuds with two charts):
                // no cross-fade between those, so the new card takes over at once. Before, it
                // kept showing the old device, or picked up the old card's half-done animation.
                self.card_anim.at = None;
                self.card_frame(1.0);
            } else {
                if !was_shown {
                    self.card_anim.at = Some(Instant::now());
                    self.card_frame(0.0);
                }
                timer(self.main);
            }
            was_shown
        }
    }

    fn point_in_window(hwnd: HWND, pt: POINT) -> bool {
        if hwnd.0.is_null() {
            return false;
        }
        unsafe {
            let mut rc = RECT::default();
            IsWindowVisible(hwnd).as_bool() && GetWindowRect(hwnd, &mut rc).is_ok() && PtInRect(&rc, pt).as_bool()
        }
    }

    fn strip_windows(&self) -> impl Iterator<Item = HWND> + '_ {
        std::iter::once(self.strip)
            .chain(self.mirrors.iter().chain(&self.parked).chain(&self.sensor_strips).map(|m| m.1))
    }

    /// A low-level hook is only needed while a clicked card is waiting for an outside click. It is
    /// installed on this thread, which already has the message loop the hook call needs.
    fn watch_outside_click(&mut self) {
        if self.click_hook.is_some() {
            return;
        }
        unsafe {
            if let Ok(hook) = SetWindowsHookExW(WH_MOUSE_LL, Some(click_hook_proc), None, 0) {
                self.click_hook = Some(hook);
            }
        }
    }

    fn stop_watching_clicks(&mut self) {
        if let Some(hook) = self.click_hook.take() {
            unsafe {
                let _ = UnhookWindowsHookEx(hook);
            }
        }
    }

    /// A click outside the card (in another program, on the desktop, on another taskbar button)
    /// closes it, like Windows 11's Control Center. Clicks on the card (chart scrubbing, its menu)
    /// and on our strips (where click_device handles the toggle) are left alone.
    fn outside_click(&mut self, pt: POINT) {
        if self.card_pinned.is_none()
            || self.card_dismiss != settings::CardDismiss::OutsideClick
            || self.card_menu
            || batteryhub::dpi_inline::is_open()
        {
            return;
        }
        if Self::point_in_window(self.card, pt) || self.strip_windows().any(|s| Self::point_in_window(s, pt)) {
            return;
        }
        dbg_log("click outside the card");
        self.hide_tip();
    }

    /// The mouse left the strip. An open card stays while the mouse moves onto it (the gap
    /// between the two is crossed in a moment); TIMER_AWAY then watches where it is.
    fn leave_strip(&mut self) {
        self.tracking = false;
        addon_host::wheel_for(None, None);
        // The mouse is off the strip: drop the highlight. A hover card (and a clicked card in the
        // "mouse leaves" mode) gets the away timer; the default clicked card waits for a click.
        self.set_hovered(HWND::default(), None);
        if !self.card.0.is_null() && self.card_anim.visible && self.card_anim.showing {
            if closes_when_away(self.card_pinned.is_some(), self.card_dismiss) {
                self.card_away = Some(Instant::now());
                unsafe {
                    SetTimer(Some(self.main), TIMER_AWAY, 50, None);
                }
            }
        } else {
            self.hide_tip();
        }
    }

    /// TIMER_AWAY: keeps the card while the mouse is on it, and closes it once the mouse has been
    /// on neither the card nor the strip for a moment.
    fn away_step(&mut self) {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            self.away_step_at(unsafe { WindowFromPoint(pt) }, Instant::now());
        }
    }

    fn away_step_at(&mut self, under: HWND, now: Instant) {
        // A clicked card in the default mode is not bound to the mouse at all; a chip menu
        // or the in-place DPI editor keeps it open as well, wherever the mouse is.
        if !closes_when_away(self.card_pinned.is_some(), self.card_dismiss)
            || self.card_menu
            || batteryhub::dpi_inline::is_open()
        {
            self.card_away = None;
            return;
        }
        // WindowFromPoint skips hidden windows, including an auto-hidden strip.
        if self.card_anim.showing && !under.0.is_null()
            && (under == self.card || self.strip_windows().any(|strip| under == strip) || float::has_card(under))
        {
            self.card_away = None;
            return;
        }
        self.set_card_scrub(None);
        let since = *self.card_away.get_or_insert(now);
        if now.duration_since(since).as_millis() >= CARD_AWAY_MS {
            self.hide_tip();
        }
    }

    /// Mouse on the card: the hour under it on the chart (whole hours, or now) is shown.
    fn card_mouse(&mut self) {
        let Some(content) = self.card_anim.content.clone() else { return };
        if !self.card_anim.showing || self.card_anim.prev.is_some() {
            return;
        }
        self.card_away = None;
        // An add-on's card has no hours to pick.
        if content.key.starts_with(READING_PREFIX) {
            return;
        }
        let (mut pt, mut rc) = (POINT::default(), RECT::default());
        unsafe {
            if GetCursorPos(&mut pt).is_err() || GetWindowRect(self.card, &mut rc).is_err() {
                return;
            }
        }
        let (cx, cy) = (pt.x - rc.left, pt.y - rc.top);
        // A move that went nowhere (a redraw can send one) must not undo the wheel's steps.
        if self.card_scrub.is_some() && self.card_scrub_at == (cx, cy) {
            return;
        }
        self.card_scrub_at = (cx, cy);
        // Over the noise control: its highlight and tooltip, nothing else.
        let spot = Self::noise_spot(&content, cx, cy);
        self.set_noise_hover(spot);
        if spot.is_some() {
            self.set_card_dpi_hover(None);
            self.set_card_scrub(None);
            return;
        }
        // Over a DPI chip: highlight it, and leave the chart's hour alone.
        let slot = content.dpi_hits.iter().find(|h| cx >= h.x0 && cx <= h.x1 && cy >= h.y0 && cy <= h.y1).map(|h| h.stage);
        self.set_card_dpi_hover(slot);
        if slot.is_some() {
            return;
        }
        // The chart's own edges, as it was drawn (none without a chart).
        let pad = (16.0 * self.card_anim.scale).round() as i32;
        let pick = content.chart.filter(|&[x0, top, x1, bottom]| cy >= top - pad && cy <= bottom + pad && cx >= x0 - pad / 2 && cx <= x1 + pad / 2).map(|[x0, _, x1, _]| {
            let axis = cards::TimeAxis { x0, x1, now: batteryhub::history::now_secs() };
            (content.key.clone(), axis.pick(cx))
        });
        self.set_card_scrub(pick);
    }

    /// The wheel over the card's chart: the picked time moves a minute (the chart is only a few
    /// minutes to a pixel).
    fn card_wheel(&mut self, up: bool) {
        let Some((key, t)) = self.card_scrub.clone() else { return };
        let now = batteryhub::history::now_secs();
        let t = if up { t + 60 } else { t - 60 };
        self.set_card_scrub(Some((key, snap_minute(t as f64, now))));
    }

    fn set_card_scrub(&mut self, pick: Option<(String, u64)>) {
        if self.card_scrub == pick {
            return;
        }
        self.card_scrub = pick;
        // Draws the card again with (or without) the hour, in place.
        let Some(key) = self.card_anim.content.as_ref().map(|c| c.key.clone()) else { return };
        let Some(d) = self.devices.get(&key).map(|t| t.status.clone()) else { return };
        let (content, _) = self.card_content(&d);
        if self.card_anim.content.as_ref().is_some_and(|c| c.w == content.w && c.h == content.h) {
            self.card_anim.content = Some(content);
            if self.card_anim.at.is_none() {
                self.card_frame(1.0);
            }
        }
    }

    /// The DPI chip under the mouse changes: draws the card again with that chip highlighted.
    fn set_card_dpi_hover(&mut self, hover: Option<usize>) {
        if self.card_dpi_hover == hover {
            return;
        }
        self.card_dpi_hover = hover;
        let Some(key) = self.card_anim.content.as_ref().map(|c| c.key.clone()) else { return };
        let Some(d) = self.devices.get(&key).map(|t| t.status.clone()) else { return };
        let (content, _) = self.card_content(&d);
        if self.card_anim.content.as_ref().is_some_and(|c| c.w == content.w && c.h == content.h) {
            self.card_anim.content = Some(content);
            if self.card_anim.at.is_none() {
                self.card_frame(1.0);
            }
        }
    }

    /// The DPI chip under the mouse right now (for the hand cursor).
    fn card_dpi_cursor(&self) -> bool {
        let Some(content) = self.card_anim.content.clone() else { return false };
        if !self.card_anim.showing {
            return false;
        }
        if content.noise.is_some() {
            return self.noise_hand(self.card_noise.hover);
        }
        if content.dpi_hits.is_empty() {
            return false;
        }
        self.card_dpi_slot(&content).is_some()
    }

    /// The chip under the mouse: (stage, its DPI).
    fn card_dpi_slot(&self, content: &CardContent) -> Option<(usize, u16)> {
        let (mut pt, mut rc) = (POINT::default(), RECT::default());
        unsafe {
            if GetCursorPos(&mut pt).is_err() || GetWindowRect(self.card, &mut rc).is_err() {
                return None;
            }
        }
        let (cx, cy) = (pt.x - rc.left, pt.y - rc.top);
        let stage = content.dpi_hits.iter().find(|h| cx >= h.x0 && cx <= h.x1 && cy >= h.y0 && cy <= h.y1)?.stage;
        let dpi = card_dpi(&self.devices.get(&content.key)?.status)?;
        let value = dpi.stages.get(stage)?.1;
        Some((stage, value))
    }

    /// Left click on a DPI chip: the mouse switches to that stage.
    fn card_click(&mut self) {
        let Some(content) = self.card_anim.content.clone() else { return };
        if content.noise.is_some() {
            // The noise control takes its own clicks; elsewhere on this card nothing is clicked.
            if !self.card_anim.showing || self.card_anim.prev.is_some() {
                return;
            }
            let (mut pt, mut rc) = (POINT::default(), RECT::default());
            unsafe {
                if GetCursorPos(&mut pt).is_err() || GetWindowRect(self.card, &mut rc).is_err() {
                    return;
                }
            }
            if let Some(spot) = Self::noise_spot(&content, pt.x - rc.left, pt.y - rc.top) {
                self.noise_click(spot);
            }
            return;
        }
        let Some((slot, value)) = self.card_dpi_slot(&content) else { return };
        let Some(d) = self.devices.get(&content.key) else { return };
        let Some(dpi) = d.status.live_mouse_dpi() else { return };
        if let Some(hw @ (0x046D, _)) = d.status.hw {
            if d.status.mouse.is_none() {
                if dpi.active == slot || batteryhub::drivers::razer::BUSY.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                let key = content.key.clone();
                batteryhub::window_results::spawn(self.main, WM_DPI_DONE, move || {
                    let result = batteryhub::drivers::logitech::set_dpi(&key, value);
                    batteryhub::drivers::razer::BUSY.store(false, std::sync::atomic::Ordering::Relaxed);
                    (key, hw, result)
                });
                return;
            }
            if d.status.mouse.as_ref().is_some_and(|caps| caps.dpi_stages_max == 0) {
                self.start_dpi_change(&content.key, 1, Some(value));
                return;
            }
        }
        let Some(&(token, _)) = dpi.stages.get(slot) else { return };
        self.start_dpi_stage(&content.key, token);
    }

    /// Starts the same read/write/read operation for the hover card or the dashboard.
    fn start_dpi_stage(&self, key: &str, token: u8) -> bool {
        self.start_dpi_change(key, token, None)
    }

    fn start_dpi_change(&self, key: &str, token: u8, value: Option<u16>) -> bool {
        let Some(status) = self.devices.get(key).map(|d| &d.status) else { return false };
        let other_mouse = batteryhub::drivers::mouse::handled_here(status);
        let Some(hw) = status.hw else { return false };
        if !other_mouse && hw.0 != 0x1532 {
            return false;
        }
        let Some(dpi) = status.live_mouse_dpi() else { return false };
        let stage_count = dpi.stages.len();
        let can_change = match value {
            None => dpi.can_select_stage(token),
            Some(value) => dpi.stages.iter().any(|&(stage, old)| stage == token && old != value),
        };
        if !can_change {
            return false;
        }
        let Some(target) = batteryhub::window_results::target(self.main) else { return false };
        if batteryhub::drivers::razer::BUSY.swap(true, std::sync::atomic::Ordering::Relaxed) {
            return false;
        }
        let key = key.to_owned();
        std::thread::spawn(move || {
            let dpi = if other_mouse {
                match value {
                    None => batteryhub::drivers::mouse::select_dpi_stage(&key, hw, token),
                    Some(value) => batteryhub::drivers::mouse::change_dpi(
                        &key,
                        hw,
                        stage_count,
                        batteryhub::drivers::razer::DpiDashboardChange::SetValue { token, value },
                    ),
                }
            } else {
                match value {
                    None => batteryhub::drivers::razer::set_dpi_stage_by_token(hw.0, hw.1, token),
                    Some(value) => batteryhub::drivers::razer::set_dpi_value_by_token(hw.0, hw.1, token, value),
                }
            };
            target.post(WM_DPI_DONE, (key, hw, dpi));
            batteryhub::drivers::razer::BUSY.store(false, std::sync::atomic::Ordering::Relaxed);
        });
        true
    }

    fn start_dpi_write(&self, key: &str, count: usize, requester: HWND, ticket: u32, change: batteryhub::drivers::razer::DpiDashboardChange) -> bool {
        use batteryhub::drivers::razer::{BUSY, DpiDashboardChange, DpiModeResult, change_dashboard_dpi, change_dashboard_dpi_mode};
        let Some(status) = self.devices.get(key).map(|d| &d.status) else { return false };
        let Some(hw) = status.hw else { return false };
        if !status.live_mouse_dpi().is_some_and(|dpi| dpi.stages.len() == count && batteryhub::drivers::mouse::dpi_change_allowed(status, change, dpi)) {
            return false;
        }
        let other_mouse = batteryhub::drivers::mouse::handled_here(status);
        let Some(target) = batteryhub::window_results::target(self.main) else { return false };
        let mut requester_pid = 0;
        unsafe { GetWindowThreadProcessId(requester, Some(&mut requester_pid)) };
        if requester_pid == 0 || BUSY.swap(true, std::sync::atomic::Ordering::Relaxed) {
            return false;
        }
        let requester = requester.0 as usize;
        let key = key.to_owned();
        std::thread::spawn(move || {
            let (dpi, missing_saved_stages) = if other_mouse {
                (batteryhub::drivers::mouse::change_dpi(&key, hw, count, change), false)
            } else if let DpiDashboardChange::Mode(mode) = change {
                match change_dashboard_dpi_mode(hw, count, mode) {
                    DpiModeResult::Confirmed(dpi) => (Some(dpi), false),
                    DpiModeResult::MissingSavedStages => (None, true),
                    DpiModeResult::Unconfirmed => (None, false),
                }
            } else {
                (change_dashboard_dpi(hw, count, change), false)
            };
            target.post(WM_DPI_WRITE_DONE, DpiWriteResult { key, hw, dpi, missing_saved_stages, requester, requester_pid, ticket });
            BUSY.store(false, std::sync::atomic::Ordering::Relaxed);
        });
        true
    }

    fn start_mouse_setting_request(&self, requester: HWND, request: MouseSettingRequest<'_>) -> bool {
        use batteryhub::drivers::mouse::mouse_profile;
        use batteryhub::drivers::razer::{
            LiftOffReading, change_lift_off_pair, change_lift_off_single, viper_v2_pro_auto_sleep, viper_v2_pro_low_battery_threshold, viper_v2_pro_polling_rate,
        };
        let MouseSettingRequest { setting, ticket, hw, requested, key } = request;
        let Some(status) = self.devices.get(key).map(|d| &d.status) else { return false };
        let options = setting.options(mouse_profile(status, false));
        if !status.connected || status.asleep || status.hw != Some(hw) || options.is_empty()
            || requested.is_some_and(|value| !options.contains(&value)) || !batteryhub::dashboard::shows_device(requester, key)
        {
            return false;
        }
        let Some(target) = batteryhub::window_results::target(self.main) else { return false };
        let mut requester_pid = 0;
        unsafe { GetWindowThreadProcessId(requester, Some(&mut requester_pid)) };
        if requester_pid == 0 {
            return false;
        }
        let requester = requester.0 as usize;
        let key = key.to_owned();
        let other_mouse = batteryhub::drivers::mouse::handled_here(status);
        std::thread::spawn(move || {
            let reading = match setting {
                // Other mice offer only the settings their driver found.
                MouseSetting::PollingRate if other_mouse => {
                    batteryhub::drivers::mouse::polling_rate(&key, hw, requested).map_or(MouseSettingReading::Failed, MouseSettingReading::Confirmed)
                }
                MouseSetting::HostControl if other_mouse => {
                    batteryhub::drivers::mouse::host_control(&key, hw, requested).map_or(MouseSettingReading::Failed, MouseSettingReading::Confirmed)
                }
                MouseSetting::LiftOff if other_mouse => {
                    batteryhub::drivers::mouse::lift_off(&key, hw, requested).map_or(MouseSettingReading::Failed, MouseSettingReading::Confirmed)
                }
                MouseSetting::AutoSleep if other_mouse => {
                    batteryhub::drivers::mouse::auto_sleep(&key, hw, requested).map_or(MouseSettingReading::Failed, MouseSettingReading::Confirmed)
                }
                MouseSetting::LowBatteryThreshold if other_mouse => {
                    batteryhub::drivers::mouse::low_battery_threshold(&key, hw, requested).map_or(MouseSettingReading::Failed, MouseSettingReading::Confirmed)
                }
                _ if other_mouse => MouseSettingReading::Failed,
                MouseSetting::HostControl => MouseSettingReading::Failed,
                MouseSetting::PollingRate if batteryhub::drivers::razer::is_viper_v4_pro(hw) => {
                    batteryhub::drivers::razer::viper_v4_pro_polling_rate(hw, requested).map_or(MouseSettingReading::Failed, MouseSettingReading::Confirmed)
                }
                MouseSetting::AutoSleep if batteryhub::drivers::razer::is_viper_v4_pro(hw) => {
                    batteryhub::drivers::razer::viper_v4_pro_auto_sleep(hw, requested).map_or(MouseSettingReading::Failed, MouseSettingReading::Confirmed)
                }
                _ if batteryhub::drivers::razer::is_viper_v4_pro(hw) => MouseSettingReading::Failed,
                MouseSetting::PollingRate => viper_v2_pro_polling_rate(requested).map_or(MouseSettingReading::Failed, MouseSettingReading::Confirmed),
                MouseSetting::AutoSleep => viper_v2_pro_auto_sleep(requested).map_or(MouseSettingReading::Failed, MouseSettingReading::Confirmed),
                MouseSetting::LowBatteryThreshold => {
                    viper_v2_pro_low_battery_threshold(requested).map_or(MouseSettingReading::Failed, MouseSettingReading::Confirmed)
                }
                MouseSetting::LiftOff => match change_lift_off_single(hw, requested) {
                    Some(LiftOffReading::ModeUnknown) => MouseSettingReading::ModeUnknown,
                    Some(LiftOffReading::Confirmed(value)) => MouseSettingReading::Confirmed(value),
                    Some(LiftOffReading::WriteUnconfirmed(failure)) => MouseSettingReading::LiftOffUnconfirmed(failure),
                    None => MouseSettingReading::Failed,
                },
                MouseSetting::LiftOffPair => change_lift_off_pair(hw, requested).map_or(MouseSettingReading::Failed, MouseSettingReading::Confirmed),
            };
            target.post(WM_MOUSE_SETTING_DONE, MouseSettingResult { setting, reading, key, hw, requester, requester_pid, ticket });
        });
        true
    }

    /// Right click on a DPI chip: prepares the chip target and sets `card_menu = true` so the
    /// modal menu can run outside the `APP` borrow (keeping polling and other messages alive).
    fn begin_card_dpi_menu(&mut self) -> Option<(HWND, u16, u16, batteryhub::dpi_inline::Target, u16, String, RECT)> {
        let content = self.card_anim.content.clone()?;
        let (slot, value) = self.card_dpi_slot(&content)?;
        let d = self.devices.get(&content.key)?;
        let (vid, pid) = d.status.hw?;
        let hit = content.dpi_hits.iter().find(|h| h.stage == slot)?;
        let (mut pt, mut rc) = (POINT::default(), RECT::default());
        unsafe {
            if GetCursorPos(&mut pt).is_err() || GetWindowRect(self.card, &mut rc).is_err() {
                return None;
            }
        }
        let anchor = RECT { left: rc.left + hit.x0, top: rc.top + hit.y0, right: rc.left + hit.x1, bottom: rc.top + hit.y1 };
        let target = if batteryhub::drivers::mouse::handled_here(&d.status) {
            let dpi = d.status.live_mouse_dpi()?;
            let index = if d.status.mouse.as_ref().is_some_and(|caps| caps.dpi_stages_max == 0) { 0 } else { slot };
            let &(token, _) = dpi.stages.get(index)?;
            batteryhub::dpi_inline::Target::Profile { token, count: dpi.stages.len() }
        } else {
            batteryhub::dpi_inline::Target::Chip(slot)
        };
        // The card must stay while the menu is open and while the editor has the keyboard.
        self.card_menu = true;
        Some((self.main, vid, pid, target, value, content.key.clone(), anchor))
    }

    /// A DPI write finished: the device shows the stages the mouse reports now.
    fn on_dpi_done(&mut self, key: String, hw: (u16, u16), dpi: Option<DpiState>) -> bool {
        let Some(dpi) = dpi else { return false };
        let Some(t) = self.devices.get_mut(&key).filter(|t| t.status.hw == Some(hw)) else { return false };
        t.status.dpi = Some(dpi);
        if self.polling {
            self.dpi_confirmed_during_poll.insert(key.clone());
        }
        if self.card_anim.content.as_ref().map(|c| c.key.as_str()) != Some(key.as_str()) {
            return true;
        }
        let d = t.status.clone();
        let (content, _) = self.card_content(&d);
        if self.card_anim.content.as_ref().is_some_and(|c| c.w == content.w && c.h == content.h) {
            self.card_anim.content = Some(content);
            if self.card_anim.at.is_none() {
                self.card_frame(1.0);
            }
        }
        true
    }

    /// Fades the card out (then hides it).
    fn hide_card(&mut self) {
        // The in-place DPI editor sits on the card: it stays until that one is done.
        if batteryhub::dpi_inline::is_open() {
            return;
        }
        if self.card.0.is_null() || !self.card_anim.visible || !self.card_anim.showing {
            return;
        }
        // A switch that is still running ends where it is: the fade-out starts from that frame.
        if self.card_anim.prev.take().is_some() {
            self.card_frame(1.0);
        }
        self.card_dpi_hover = None;
        self.noise_close();
        self.card_anim.showing = false;
        self.card_anim.at = Some(Instant::now());
        unsafe {
            let _ = KillTimer(Some(self.main), TIMER_CARD_AGE);
            SetTimer(Some(self.main), TIMER_CARD, 15, None);
        }
    }

    /// One animation frame: `t` 0..1 of the running fade-in (with a short rise), fade-out, or
    /// switch between devices (background glides and stretches, contents cross-fade). Drawn
    /// straight into the card's bitmap: no allocation per frame.
    fn card_frame(&mut self, t: f32) {
        if self.card.0.is_null() {
            return;
        }
        let Some((pos, size, bgc, layers, alpha, wide)) = self.frame_parts(t) else { return };
        let surface = match self.card_surface.take() {
            Some(s) if s.w >= size.cx && s.h >= size.cy => Some(s),
            // A quarter more than needed now: switching between neighbouring devices (the usual
            // case) then reuses the bitmap.
            _ => Surface::new(size.cx + wide / 4, size.cy),
        };
        let Some(mut surface) = surface else { return };
        let stride = surface.w as usize;
        let dst = surface.pixels();
        let t0 = Instant::now();
        compose_card(dst, stride, size.cx, size.cy, &bgc, &layers, &mut self.blur_scratch);
        let t1 = Instant::now();
        surface.present(self.card, pos, size, alpha);
        prof::add(&prof::FRAMES, 1);
        prof::add(&prof::COMPOSE_US, (t1 - t0).as_micros() as u64);
        prof::add(&prof::PRESENT_US, t1.elapsed().as_micros() as u64);
        self.card_surface = Some(surface);
    }

    /// One frame of the card without the window: where it goes on the screen, its size, its
    /// background, the content layers, the window's opacity and the content's width. Remembers
    /// what was drawn (the next switch starts there). The recordings use it too.
    fn frame_parts(&mut self, t: f32) -> Option<(POINT, SIZE, CardBg, Vec<Layer>, u8, i32)> {
        let content = self.card_anim.content.clone()?;
        let t = t.clamp(0.0, 1.0);
        let a = &self.card_anim;
        let (bg, border, radius, scale) = (a.bg, a.border, a.radius, a.scale);
        let h = content.h;
        let (pos, size, bx, bw, layers, alpha): (POINT, SIZE, i32, i32, Vec<Layer>, u8);
        let (drawn_y, bh): (i32, i32);
        if let (true, Some((ox, ow, old))) = (a.showing, &a.prev) {
            // Ease in-out, like the taskbar's window previews moving between buttons.
            let e = if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 };
            let lerp = |p: i32, q: i32| p + ((q - p) as f32 * e).round() as i32;
            let (cx, cw) = (lerp(*ox, a.x), lerp(*ow, content.w));
            // Old content blurs away while the new one comes into focus.
            let (ro, rn) = ((BLUR_MAX * e * scale).round() as i32, (BLUR_MAX * (1.0 - e) * scale).round() as i32);
            // Height and top glide together: above the taskbar the bottom edge stays put, beside
            // a vertical one the card stays centred on the device it moves to.
            let (cy, ch) = (lerp(a.prev_y, a.y), lerp(a.prev_h, h).max(1));
            if a.vertical {
                // Devices are above one another: the whole card glides to the new one.
                pos = POINT { x: cx, y: cy };
                size = SIZE { cx: cw, cy: ch };
                (bx, bw) = (0, cw);
            } else {
                let (ux0, ux1) = (a.x.min(*ox), (a.x + content.w).max(ox + ow));
                pos = POINT { x: ux0, y: cy };
                size = SIZE { cx: ux1 - ux0, cy: ch };
                (bx, bw) = (cx - ux0, cw);
            }
            (drawn_y, bh) = (cy, ch);
            // Of one device only what changed is seen to change: the rest neither blurs nor dims.
            layers = if old.key == content.key { vec![(Rc::new(old.towards(&content, e)), 1.0, 0)] } else { vec![(old.clone(), 1.0 - e, ro), (content.clone(), e, rn)] };
            alpha = 255;
            self.card_anim.drawn = (cx, cw);
        } else {
            let ease = 1.0 - (1.0 - t).powi(3); // ease-out cubic, like Windows 11 flyouts
            let (fade, dy) = if a.showing { (ease, a.slide as f32 * (1.0 - ease)) } else { (1.0 - t, 0.0) };
            // Comes into focus while appearing, goes slightly out of focus while disappearing.
            let r = if a.showing { BLUR_MAX * (1.0 - ease) } else { BLUR_MAX * 0.6 * t };
            let d = dy.round() as i32;
            (drawn_y, bh) = (a.y, h);
            pos = if a.vertical { POINT { x: a.x + d, y: a.y } } else { POINT { x: a.x, y: a.y + d } };
            size = SIZE { cx: content.w, cy: h };
            (bx, bw) = (0, content.w);
            layers = vec![(content.clone(), 1.0, (r * scale).round() as i32)];
            alpha = (fade * 255.0).round() as u8;
            self.card_anim.drawn = (a.x, content.w);
        }
        self.card_anim.drawn_y = drawn_y;
        self.card_anim.drawn_h = bh;
        let bgc = CardBg { bx, bw, h: bh, radius, bg, border };
        Some((pos, size, bgc, layers, alpha, content.w))
    }

    /// TIMER_CARD: advances the card's animation; stops the timer (and hides) when done.
    fn card_step(&mut self) {
        // The noise control's moves share this timer.
        let noise = self.noise_frame();
        let Some(at) = self.card_anim.at else {
            if !noise {
                unsafe {
                    let _ = KillTimer(Some(self.main), TIMER_CARD);
                }
            }
            return;
        };
        let total = match (self.card_anim.showing, self.card_anim.prev.is_some()) {
            (true, true) => CARD_CROSS_MS,
            (true, false) => CARD_SHOW_MS,
            _ => CARD_HIDE_MS,
        };
        let t = at.elapsed().as_secs_f32() * 1000.0 / total;
        self.card_frame(t);
        if t >= 1.0 {
            self.card_anim.at = None;
            if self.card_anim.prev.take().is_some() {
                self.card_frame(1.0); // end of a cross-fade: only the new card, at its own size
            }
            if !noise {
                unsafe { let _ = KillTimer(Some(self.main), TIMER_CARD); }
            }
            if !self.card_anim.showing {
                self.finish_card();
            }
        }
    }

    fn finish_card(&mut self) {
        unsafe {
            let _ = ShowWindow(self.card, SW_HIDE);
        }
        prof::report();
        self.noise_close();
        self.card_noise_base = None;
        self.card_anim = CardAnim::default();
        self.card_surface = None;
        self.blur_scratch = BlurScratch::default();
        self.card_cache.clear();
    }

    fn popup_visible(&self) -> bool {
        self.card_anim.visible || (!self.tip.0.is_null() && unsafe { IsWindowVisible(self.tip) }.as_bool())
    }

    /// Also dismiss pinned cards. Forget the last hit so hovering the same
    /// device works again as soon as the flyout closes.
    fn suppress_for_tray(&mut self, open: bool) -> bool {
        if !open {
            return false;
        }
        if self.tip_for.is_none() && self.card_pinned.is_none() && !self.popup_visible() {
            return true;
        }
        if self.card_anim.visible {
            // End even a cross-fade immediately so it cannot cover Explorer.
            unsafe {
                let _ = KillTimer(Some(self.main), TIMER_CARD);
                let _ = KillTimer(Some(self.main), TIMER_CARD_AGE);
            }
            self.card_dpi_hover = None;
            self.finish_card();
        }
        self.hide_tip();
        unsafe { let _ = KillTimer(Some(self.main), TIMER_TRAY_OVERFLOW); }
        true
    }

    fn check_tray_overflow(&mut self) {
        if self.popup_visible() {
            self.suppress_for_tray(tray_overflow_open());
        } else {
            unsafe { let _ = KillTimer(Some(self.main), TIMER_TRAY_OVERFLOW); }
        }
    }

    // ---- hover tooltip -------------------------------------------------------------------------

    fn create_tooltip(&mut self) {
        unsafe {
            let Ok(tip) = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                TOOLTIPS_CLASSW,
                None,
                WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX),
                0,
                0,
                0,
                0,
                Some(self.main),
                None,
                GetModuleHandleW(None).ok().map(|m| m.into()),
                None,
            ) else {
                return;
            };
            let mut ti = tool_info(self.main, &mut [0u16]);
            SendMessageW(tip, TTM_ADDTOOLW, None, Some(LPARAM(&mut ti as *mut _ as isize)));
            SendMessageW(tip, TTM_SETMAXTIPWIDTH, None, Some(LPARAM(480)));
            self.tip = tip;
        }
    }

    /// The tooltip of notification-area icon `i`.
    fn tip_text(&self, i: usize) -> String {
        self.visible().get(i).map_or_else(|| tr("BatteryHub: no devices found"), |d| tip_of(d))
    }

    /// Mouse at (x, y) on a strip: the device under it (along x, or along y on a vertical taskbar).
    fn hover(&mut self, on: HWND, x: i32, y: i32) {
        self.hover_at(on, x, y, false);
    }

    /// The mouse rested on a device for its "Hover delay": open what was waiting for it (#1198).
    fn hover_settled(&mut self, on: HWND, x: i32, y: i32) {
        self.hover_at(on, x, y, true);
    }

    /// `settled`: Windows' hover time ran out with the mouse still on the strip.
    fn hover_at(&mut self, on: HWND, x: i32, y: i32, settled: bool) {
        // While a widget is dragged another one passing under the mouse makes Windows report that
        // the mouse left: its card opened then and the drag lagged behind the mouse.
        if MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) || self.moving.is_some() {
            return;
        }
        let vertical = self.strip_vertical(on);
        if self.drag.is_some() {
            if !vertical && float::pull_device(self, on) {
                return;
            }
            // Pulled up or down off the widget: the widget itself comes along (and can leave the taskbar).
            let (mut pt, mut r) = (POINT::default(), RECT::default());
            let off = !vertical
                && ctrl_down()
                && unsafe { GetCursorPos(&mut pt).is_ok() && GetWindowRect(on, &mut r).is_ok() }
                && (pt.y < r.top - 16 || pt.y >= r.bottom + 16);
            if off {
                self.drag = None;
                self.drag_moved = true;
                self.pull = Some((on, pt.x));
                self.begin_move(on);
                return;
            }
            self.drag_to(if vertical { y } else { x });
            return;
        }
        let x = if vertical { y } else { x };
        let hit = self.view(on).and_then(|v| v.hits.iter().find(|h| x >= h.0 && x < h.1).map(|h| (h.2, h.0, h.1)));
        let device = hit.and_then(|h| self.strip_device(on, h.0)).map(|d| d.key);
        let slot = self.sensor_kinds.get(&(on.0 as isize)).copied();
        addon_host::wheel_for(device.as_deref(), slot.and_then(drawn::owner));
        // What an add-on draws whole has its own buttons and words: no highlight, no card over it.
        if slot.is_some_and(whole) {
            self.set_hovered(HWND::default(), None);
            return;
        }
        let under = hit.and_then(|h| self.strip_device(on, h.0));
        let mode = under.as_ref().map_or(settings::CardOpen::HoverCard, |d| settings::card_open(SETTINGS_KEY, &d.key));
        // How long the mouse must rest before this device's card or tooltip opens (#1198).
        let delay = under.as_ref().map_or(0, |d| settings::card_delay(SETTINGS_KEY, &d.key));
        self.card_away = None;
        // A clicked card in mouse-leave mode keeps its timer across strip visits. Auto-hide can
        // move the strip away without a corresponding WM_MOUSELEAVE.
        if self.card_pinned.is_some() {
            self.set_hovered(HWND::default(), None);
            return;
        }
        unsafe {
            let _ = KillTimer(Some(self.main), TIMER_AWAY);
        }
        // The hover highlight (like Windows' own taskbar buttons) in every mode, "Nothing" included.
        self.set_hovered(on, hit.map(|(index, _, _)| index));
        if self.tip.0.is_null() {
            return;
        }
        if on != self.tip_on {
            self.tip_on = on;
            self.tracking = false;
            self.tip_for = None;
            self.hover_waiting = None;
        }
        unsafe {
            if !self.tracking {
                // TME_HOVER only where a card waits for the mouse: elsewhere it would open at once.
                let flags = if delay > 0 { TME_LEAVE | TME_HOVER } else { TME_LEAVE };
                let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: flags, hwndTrack: on, dwHoverTime: delay };
                self.tracking = TrackMouseEvent(&mut tme).is_ok();
            } else if delay > 0 && !settled {
                // Moving the mouse cancels Windows' hover time: ask for it again where it is now.
                let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_HOVER, hwndTrack: on, dwHoverTime: delay };
                let _ = TrackMouseEvent(&mut tme);
            }
            let key = hit.map(|h| h.0).unwrap_or(usize::MAX);
            if settled {
                // Only a device whose card was waiting for the rest of the mouse opens now.
                if self.hover_waiting.take() != Some(key) {
                    return;
                }
            } else if self.tip_for == Some(key) {
                return;
            } else {
                self.tip_for = Some(key);
                // A card or tooltip with a "Hover delay": WM_MOUSEHOVER opens it (#1198).
                if hit.is_some() && delay > 0 && matches!(mode, settings::CardOpen::HoverCard | settings::CardOpen::HoverTip) {
                    self.hover_waiting = Some(key);
                    return;
                }
                self.hover_waiting = None;
            }
            if hit.is_some() && matches!(mode, settings::CardOpen::HoverCard | settings::CardOpen::HoverTip)
                && self.suppress_for_tray(tray_overflow_open())
            {
                return;
            }
            // The card (name, level, last 24 hours) above the hovered device, or the short
            // tooltip, or nothing (the device's "On hover" setting); nothing between devices.
            match (hit, mode) {
                (Some((i, from, to)), settings::CardOpen::HoverCard) => {
                    self.tooltip_off();
                    self.show_card(i, on, from, to)
                }
                (Some((i, from, to)), settings::CardOpen::HoverTip) => {
                    self.hide_card();
                    self.tooltip_on(i, on, from, to);
                }
                _ => {
                    self.tooltip_off();
                    self.hide_card()
                }
            }
        }
    }

    /// A click on a device with "Card on click": open its card and keep it there (#439).
    fn click_device(&mut self, strip: HWND, x: i32, y: i32) {
        if MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) || self.moving.is_some() {
            return;
        }
        let pos = if self.strip_vertical(strip) { y } else { x };
        let hit = self.view(strip).and_then(|v| v.hits.iter().find(|h| pos >= h.0 && pos < h.1).map(|h| (h.2, h.0, h.1)));
        let Some((i, from, to)) = hit else {
            if self.card_pinned.is_some() {
                self.hide_tip();
            }
            return;
        };
        let slot = self.sensor_kinds.get(&(strip.0 as isize)).copied();
        if slot == Some(addon_host::KEY) {
            if let Some(id) = self.view(strip).and_then(|v| text_row::text_at(&addon_host::other_texts(), x, v.scale)) && !addon_host::too_soon(&id) {
                addon_host::send_to(&id, "click");
            }
            return;
        }
        if let Some(slot) = slot.filter(|s| drawn::draws(s)) {
            if let Some((w, s)) = self.view(strip).map(|v| (v.size.cx, v.scale)) {
                drawn::press(slot, drawn::ROW, (x, y), w, s);
            }
            return;
        }
        let Some(key) = self.strip_device(strip, i).map(|d| d.key) else { return };
        if addon_host::device_click(&key) {
            return;
        }
        let on = settings::card_open(SETTINGS_KEY, &key) == settings::CardOpen::Click;
        dbg_log(&format!("click: {key} card_on_click={on}"));
        if !on {
            // Clicking a device that does not use a click card is still an interaction elsewhere.
            if self.card_pinned.is_some() {
                self.hide_tip();
            }
            return;
        }
        if addon_host::too_soon(&key) {
            return;
        }
        // By key: the device's place changes when others appear or leave.
        if self.card_pinned.as_ref().is_some_and(|(k, s)| *k == key && *s == strip) {
            self.hide_tip();
            return;
        }
        if self.suppress_for_tray(tray_overflow_open()) {
            return;
        }
        self.tooltip_off();
        self.show_card(i, strip, from, to);
        self.card_pinned = Some((key.clone(), strip));
        self.watch_card_dismissal(settings::card_dismiss(SETTINGS_KEY, &key));
        // The click card is independent of hover: no highlighted strip under the pinned card.
        self.set_hovered(HWND::default(), None);
    }

    fn watch_card_dismissal(&mut self, mode: settings::CardDismiss) {
        self.card_dismiss = mode;
        self.card_away = None;
        if mode == settings::CardDismiss::OutsideClick {
            unsafe {
                let _ = KillTimer(Some(self.main), TIMER_AWAY);
            }
            self.watch_outside_click();
        } else {
            self.stop_watching_clicks();
            unsafe {
                SetTimer(Some(self.main), TIMER_AWAY, 50, None);
            }
        }
    }

    /// The short tooltip ("Mouse: 80% (charging)") above (or beside) device `i` of `strip`.
    fn tooltip_on(&mut self, i: usize, strip: HWND, from: i32, to: i32) {
        unsafe {
            ui::set_tooltip_theme(self.tip, !self.light);
            let text = self.strip_device(strip, i).map_or_else(|| tr("BatteryHub: no devices found"), |d| tip_of(&d));
            let mut text: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            let mut ti = tool_info(self.main, &mut text);
            SendMessageW(self.tip, TTM_UPDATETIPTEXTW, None, Some(LPARAM(&mut ti as *mut _ as isize)));
            SendMessageW(self.tip, TTM_TRACKACTIVATE, Some(WPARAM(1)), Some(LPARAM(&mut ti as *mut _ as isize)));
            SetTimer(Some(self.main), TIMER_TRAY_OVERFLOW, 80, None);
            let size = SendMessageW(self.tip, TTM_GETBUBBLESIZE, None, Some(LPARAM(&mut ti as *mut _ as isize))).0;
            let (tw, th) = ((size & 0xFFFF) as i32, ((size >> 16) & 0xFFFF) as i32);
            let mut rc = RECT::default();
            let _ = GetWindowRect(strip, &mut rc);
            let gap = (4.0 * self.scale()) as i32;
            let (cx, cy) = if self.strip_vertical(strip) {
                let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromWindow(strip, MONITOR_DEFAULTTONEAREST), &mut mi);
                let left_side = rc.left < (mi.rcMonitor.left + mi.rcMonitor.right) / 2;
                (if left_side { rc.right + gap } else { rc.left - tw - gap }, rc.top + (from + to) / 2 - th / 2)
            } else {
                let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromWindow(strip, MONITOR_DEFAULTTONEAREST), &mut mi);
                let above = rc.top - th - gap >= mi.rcMonitor.top;
                (rc.left + (from + to) / 2 - tw / 2, if above { rc.top - th - gap } else { rc.bottom + gap })
            };
            let pos = ((cy as u32 & 0xFFFF) << 16) | (cx as u32 & 0xFFFF);
            SendMessageW(self.tip, TTM_TRACKPOSITION, None, Some(LPARAM(pos as isize)));
        }
    }

    fn tooltip_off(&mut self) {
        if !self.tip.0.is_null() {
            unsafe {
                let mut ti = tool_info(self.main, &mut [0u16]);
                SendMessageW(self.tip, TTM_TRACKACTIVATE, Some(WPARAM(0)), Some(LPARAM(&mut ti as *mut _ as isize)));
            }
        }
    }

    fn hide_tip(&mut self) {
        self.set_hovered(HWND::default(), None);
        self.card_pinned = None;
        self.card_away = None;
        self.card_scrub = None;
        self.stop_watching_clicks();
        unsafe {
            let _ = KillTimer(Some(self.main), TIMER_AWAY);
        }
        self.hide_card();
        self.tracking = false;
        self.tip_for = None;
        self.hover_waiting = None;
        if !self.tip.0.is_null() {
            unsafe {
                let mut ti = tool_info(self.main, &mut [0u16]);
                SendMessageW(self.tip, TTM_TRACKACTIVATE, Some(WPARAM(0)), Some(LPARAM(&mut ti as *mut _ as isize)));
            }
        }
    }

    /// After a menu closes, re-arm the strip under the cursor. `hide_tip` clears tracking, and if
    /// the mouse has not moved since the right-click no MOUSEMOVE comes to do it: the widget then
    /// looks dead until the pointer is nudged.
    fn after_menu(&mut self) {
        // The user is at the PC, whatever the idle timer said before (#1244).
        self.wake_reads();
        let mut pt = POINT::default();
        if !unsafe { GetCursorPos(&mut pt) }.is_ok() {
            return;
        }
        let strips: Vec<HWND> = std::iter::once(self.strip)
            .chain(self.mirrors.iter().chain(&self.parked).chain(&self.sensor_strips).map(|m| m.1))
            .collect();
        for strip in strips {
            if strip.0.is_null() || !unsafe { IsWindow(Some(strip)) }.as_bool() {
                continue;
            }
            let mut rc = RECT::default();
            if unsafe { GetWindowRect(strip, &mut rc) }.is_ok() && unsafe { PtInRect(&rc, pt) }.as_bool() {
                let mut at = pt;
                let _ = unsafe { ScreenToClient(strip, &mut at) };
                self.hover(strip, at.x, at.y);
                break;
            }
        }
    }

    // ---- polling -------------------------------------------------------------------------------

    fn start_poll(&mut self) {
        if self.polling {
            // A read (full or quick) is running: if this one is for a device change, do it right
            // after, instead of losing it.
            if self.devchange || self.forget {
                self.pending_change = true;
            }
            return;
        }
        self.polling = true;
        self.poll_alerts_valid = !self.alerts_suspended;
        // Enumerate the devices again only when something may have changed; a periodic read
        // reuses the device list (and still notices added / removed HID devices).
        let rescan = !self.scanned || self.devchange || self.forget;
        self.scanned = true;
        dbg_log(&format!("poll started (device change: {}, rescan: {rescan}, interval: {} min)", self.devchange, refresh_minutes()));
        if let Some((now, _)) = input_clock() {
            self.quiet.read_started(now);
        }
        ui::poll_async(self.main, WM_POLL_DONE, rescan);
    }

    /// True when the caller must not start a read now: a game is full screen (#1036), or it just
    /// left and the one full read that makes up for the skipped ones starts here.
    fn game_pause(&mut self, paused: bool) -> bool {
        if paused {
            self.poll_skipped = true;
            return true;
        }
        let skipped = std::mem::take(&mut self.poll_skipped);
        if skipped && self.polling {
            self.pending_change = true;
        } else if skipped {
            self.start_poll();
        }
        skipped
    }

    /// Hardware whose state can change without a Windows device notification.
    fn quick_hardware(&self) -> HashSet<(u16, u16)> {
        let mut ids = self.offline_hw.clone();
        ids.extend(self.devices.values().filter_map(|t| {
            let s = &t.status;
            let hw = s.hw?;
            (s.asleep
                || s.awaiting_report
                || matches!(s.kind, DeviceKind::Headset | DeviceKind::Earbuds)
                || batteryhub::drivers::mchose_modern::is_receiver(hw.0, hw.1)
                || batteryhub::drivers::rapoo::is_live_listener(hw.0, hw.1))
                .then_some(hw)
        }));
        // Their answers reset Windows' idle timer: while nobody is at the PC, leave them alone or it
        // never turns the display off or sleeps (#1244).
        if batteryhub::device::is_quiet() {
            ids.retain(|hw| !batteryhub::device::answers_as_input(hw.0, hw.1));
        }
        ids
    }

    /// One quick reader for battery checks and DPI changes in visible mouse panels.
    fn start_quick(&mut self) {
        if self.polling {
            return;
        }
        let now = Instant::now();
        let regular_at = self.regular_quick_at.get_or_insert(now);
        let regular = now.duration_since(*regular_at) >= Duration::from_millis(u64::from(QUICK_MS));
        if regular {
            *regular_at = now;
        }
        let battery_check = regular && refresh_on_change();
        // MCHOSE mice keep using their receiver on a charging dock. Ask for status here too,
        // instead of waiting for the full battery refresh interval (one minute by default).
        let ids = if battery_check { self.quick_hardware() } else { HashSet::new() };
        // AirPods only broadcast their state: listen for a moment so a bud taken out of the case
        // (or put back) shows within seconds.
        let airpods = battery_check && self.devices.keys().any(|k| k.starts_with("airpods:"));
        let watched = if batteryhub::drivers::razer::BUSY.load(std::sync::atomic::Ordering::Relaxed) {
            Vec::new()
        } else {
            let keys = batteryhub::dashboard::watched_dpi_device_keys();
            self.devices
                .values()
                .filter_map(|tracked| {
                    let status = &tracked.status;
                    let hw = status.hw?;
                    let key = batteryhub::util::fnv1a(&status.key) as usize | 1;
                    (hw.0 == 0x1532 && keys.contains(&key) && !ids.contains(&hw) && status.connected && !status.asleep
                        && batteryhub::drivers::razer::mouse_profile(status, false).dpi.is_some()).then(|| (status.key.clone(), hw))
                })
                .collect()
        };
        if ids.is_empty() && !airpods && watched.is_empty() {
            return;
        }
        self.polling = true;
        self.poll_alerts_valid = !self.alerts_suspended;
        let ids: Vec<(u16, u16)> = ids.into_iter().collect();
        if !ids.is_empty() || airpods {
            dbg_log(&format!("quick read of {ids:04X?}{}", if airpods { " + AirPods" } else { "" }));
        }
        if let Some((now, _)) = input_clock() {
            self.quiet.read_started(now);
        }
        batteryhub::window_results::spawn(self.main, WM_QUICK_DONE, move || {
            let dpi = watched
                .into_iter()
                .filter_map(|(key, hw)| batteryhub::drivers::razer::read_dpi(hw.0, hw.1).map(|dpi| (key, hw, dpi)))
                .collect();
            let batteries = (!ids.is_empty() || airpods).then(|| {
                let mut out = if ids.is_empty() { Vec::new() } else { batteryhub::device::poll_hardware(&ids) };
                if airpods {
                    out.extend(batteryhub::device::poll_airpods());
                }
                (ids, out)
            });
            QuickReadResult { batteries, dpi }
        });
    }

    fn apply_dpi_reads(&mut self, readings: Vec<(String, HardwareId, DpiState)>) -> bool {
        let mut dpi_changed = false;
        for (key, hw, dpi) in readings {
            if self.dpi_confirmed_during_poll.contains(&key) {
                continue;
            }
            if let Some(tracked) = self.devices.get_mut(&key).filter(|t| t.status.hw == Some(hw) && t.status.connected && !t.status.asleep)
                && tracked.status.live_mouse_dpi() != Some(&dpi)
            {
                tracked.status.dpi = Some(dpi);
                dpi_changed = true;
            }
        }
        dpi_changed
    }

    fn on_quick_read(&mut self, result: QuickReadResult) {
        let dpi_changed = self.apply_dpi_reads(result.dpi);
        if let Some((ids, devices)) = result.batteries {
            self.on_quick_result(devices, &ids);
        } else {
            self.polling = false;
            self.dpi_confirmed_during_poll.clear();
            if dpi_changed {
                self.send_to_dashboards();
            }
            if std::mem::take(&mut self.pending_change) {
                self.devchange = true;
                self.start_poll();
            }
        }
    }

    /// Reads of joined connections become one logical device under the canonical key (#644).
    /// One reading wins; levels are never averaged, and only one point per poll reaches the history.
    fn canonicalize(&self, fresh: &mut Vec<DeviceStatus>) {
        if self.merged.is_empty() {
            return;
        }
        let roots: HashSet<String> = self.merged.values().cloned().collect();
        for s in fresh.iter_mut() {
            s.key = settings::resolve_merged(&self.merged, &s.key);
        }
        // Prefer a live reading with a level, then power, over an asleep / unknown one.
        let rank = |s: &DeviceStatus| -> (u8, u8) {
            let live = if s.has_live_state() && s.percent >= 0 { 2 } else if s.connected { 1 } else { 0 };
            (live, u8::from(s.charging || s.full))
        };
        let mut best: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for (i, s) in fresh.iter().enumerate() {
            if !roots.contains(&s.key) {
                continue;
            }
            match best.get(&s.key) {
                Some(&j) if rank(&fresh[j]) >= rank(s) => {}
                _ => {
                    best.insert(s.key.clone(), i);
                }
            }
        }
        if best.is_empty() {
            return;
        }
        let keep: HashSet<usize> = best.into_values().collect();
        let mut out = Vec::with_capacity(keep.len());
        for (i, s) in std::mem::take(fresh).into_iter().enumerate() {
            if !roots.contains(&s.key) || keep.contains(&i) {
                out.push(s);
            }
        }
        *fresh = out;
    }

    /// A quick read sees only some connections of a joined device (#644): one that is off, asleep
    /// or without a level must not replace a connection it did not read. When the connection shown
    /// goes off itself, a full read looks for the others right after.
    fn keep_other_connections(&mut self, fresh: &mut Vec<DeviceStatus>) {
        let mut lost = false;
        fresh.retain(|s| {
            if !self.merged.values().any(|t| *t == s.key) {
                return true;
            }
            let Some(shown) = self.devices.get(&s.key).map(|t| &t.status) else { return true };
            if shown.hw == s.hw {
                lost |= !s.connected;
                return true;
            }
            s.has_live_state() && s.percent >= 0
        });
        self.pending_change |= lost;
    }

    /// Merges a quick read: only devices behind the receivers in `ids` are updated or removed.
    fn on_quick_result(&mut self, mut fresh: Vec<DeviceStatus>, ids: &[(u16, u16)]) {
        self.polling = false;
        apply_legacy_receiver_keys(&mut fresh);
        self.canonicalize(&mut fresh);
        self.keep_other_connections(&mut fresh);
        let keys: HashSet<String> = fresh.iter().map(|s| s.key.clone()).collect();
        self.devices.retain(|k, t| {
            if self.merged.contains_key(k) {
                return false; // a joined connection is now part of its target (#644)
            }
            let Some(hw) = t.status.hw else { return true };
            if !ids.contains(&hw) || keys.contains(k) {
                return true;
            }
            let present = batteryhub::device::hid_device_present(&t.status);
            t.keep_after_missed_read(present, self.kept.contains(k), self.keep_hours)
        });
        for id in ids {
            self.offline_hw.remove(id);
        }
        if self.offline_hs5.as_ref().and_then(|s| s.hw).is_some_and(|hw| ids.contains(&hw)) {
            self.offline_hs5 = None;
        }
        self.merge(fresh);
        if std::mem::take(&mut self.pending_change) {
            self.devchange = true;
            self.start_poll();
        }
    }

    fn on_live_push(&mut self, status: DeviceStatus) {
        let mut fresh = vec![status];
        apply_legacy_receiver_keys(&mut fresh);
        self.canonicalize(&mut fresh);
        self.keep_other_connections(&mut fresh);
        self.merge(fresh);
    }

    /// Adds / updates the devices of a read; devices reporting "off" are removed and their
    /// receiver is remembered for quick checks.
    fn merge(&mut self, mut fresh: Vec<DeviceStatus>) {
        for s in &mut fresh {
            if s.connected && s.percent < 0 && s.hw.is_some_and(|(v, p)| batteryhub::drivers::rapoo::is_live_listener(v, p)) {
                if let Some(prev) = self.devices.get(&s.key).map(|t| &t.status).filter(|prev| prev.percent >= 0) {
                    s.percent = prev.percent;
                    s.charging = prev.charging;
                    s.full = prev.full;
                    s.measured_at = prev.measured_at;
                    s.awaiting_report = prev.awaiting_report;
                } else if let Some(pt) = self.history.latest(&s.key) {
                    s.percent = i32::from(pt.level);
                    s.charging = pt.charging();
                    s.full = pt.full();
                    s.measured_at = Some(pt.t);
                    s.awaiting_report = true;
                }
            }
        }
        self.doubt_zero(&mut fresh);
        self.remember_devices(&fresh);
        self.record_history(&fresh);
        let now = Instant::now();
        let check_alerts = self.poll_alerts_valid && !self.alerts_suspended;
        let confirmed_dpi = std::mem::take(&mut self.dpi_confirmed_during_poll);
        for mut s in fresh {
            if !self.order.contains(&s.key) {
                self.order.push(s.key.clone());
                settings::apply_order(&mut self.order, &self.saved_order);
                self.reordered = true;
            }
            if !s.connected {
                if let Some(hw) = s.hw {
                    self.offline_hw.insert(hw);
                }
                if s.key == batteryhub::drivers::atk_n9v2::HS5_KEY {
                    self.offline_hs5 = Some(s.clone());
                }
                match self.devices.get_mut(&s.key) {
                    // Kept on the taskbar or within the retention time: dimmed, with the level it had.
                    Some(t)
                        if self.kept.contains(&s.key)
                            || retain_asleep_on_disconnect(
                                t.status.hw,
                                t.status.hw.is_none_or(|_| batteryhub::device::hid_device_present(&t.status)),
                                t.seen.elapsed().as_secs(),
                                self.keep_hours,
                                t.status.is_system(),
                                s.key.starts_with("demo:"),
                            ) =>
                    {
                        t.status.asleep = true;
                        t.status.awaiting_report = false;
                    }
                    _ => {
                        self.devices.remove(&s.key);
                    }
                }
                continue;
            }
            if s.asleep && s.measured_at.is_none() {
                s.measured_at = self.devices.get(&s.key).and_then(|t| t.status.measured_at);
            }
            if s.dpi.is_some() && settings::dpi_hidden(SETTINGS_KEY).contains(&s.key) {
                s.dpi = None;
            }
            if !s.asleep && confirmed_dpi.contains(&s.key) && let Some(t) = self.devices.get(&s.key).filter(|t| t.status.hw == s.hw) {
                s.dpi.clone_from(&t.status.dpi);
            }
            let reported = std::mem::take(&mut s.name);
            s.name = self.names.get(&s.key).cloned().unwrap_or_else(|| reported.clone());
            // Ring style: a change of power state animates the bolt colour too — green -> blue at
            // 100%, and blue -> the normal icon colour on unplug (never a detour back through green).
            if self.ring || self.views.values().any(|v| v.lay.as_ref().is_some_and(|l| l.look.ring)) {
                self.track_ring_power(&s, now);
            }
            if check_alerts {
                let prefs = settings::battery_alerts(SETTINGS_KEY, &s.key);
                // A first reading of 0 % (a headset before its first report) is no warning: it must
                // be seen twice.
                let unsure = s.percent == 0 && self.devices.get(&s.key).is_none_or(|t| t.status.percent != 0);
                if !unsure && self.low_battery.check(&s, prefs) && !self.low_queue.contains(&s.key) {
                    self.low_queue.push_back(s.key.clone());
                }
                if self.voice_enabled && self.voice_alerts.observe(&s).is_some() {
                    alerts::play_low_battery_sound(&voice_data_dir());
                }
                if self.full_alerts.check(&s) && self.notify_full {
                    self.full_queue.push_back(s.key.clone());
                }
                self.vibrations.read(&s, prefs, now);
            }
            self.devices.insert(s.key.clone(), Tracked { status: s, seen: now, reported });
        }
        self.order.retain(|k| self.devices.contains_key(k));
        self.vibrations.retain_live(|key| {
            let s = &self.devices.get(key)?.status;
            if s.connected && !s.asleep { s.vibration_product() } else { None }
        });
        self.schedule_vibration_poll();
        self.show_next_low();
        self.paint();
        // A device that came or left: on every taskbar at once, not at its next tick.
        self.sync_sensor_strips();
        self.refresh_open_card(false);
        self.send_to_dashboards();
    }

    /// Every device keeps its place: one seen for the first time goes to the far left (saved).
    /// Devices are dated as seen (at most hourly), and those not seen for 7 days are forgotten.
    fn remember_devices(&mut self, fresh: &[DeviceStatus]) {
        let now = batteryhub::history::now_secs();
        let mut connected: Vec<_> = fresh.iter().filter(|s| s.connected && !s.key.starts_with("demo:")).collect();
        connected.retain(|s| {
            if self.seen_saved.contains_key(&s.key) {
                return true;
            }
            if settings::register_device(SETTINGS_KEY, &s.key, s.kind, now, self.history.latest(&s.key).is_some()) {
                self.seen_saved.insert(s.key.clone(), now);
                return true;
            }
            false
        });
        let new: Vec<String> = connected.iter().filter(|s| !self.saved_order.contains(&s.key)).map(|s| s.key.clone()).collect();
        if !new.is_empty() {
            self.saved_order = settings::with_new_first(&self.saved_order, &new);
            settings::set_order(SETTINGS_KEY, &self.saved_order);
            dbg_log(&format!("new devices placed first: {new:?}"));
        }
        // The dashboard lists every device with saved history, also the ones not here now.
        for &s in &connected {
            let reported = self.devices.get(&s.key).map(|t| t.reported.clone()).unwrap_or_else(|| s.name.clone());
            let saved = DeviceStatus { connected: false, percent: -1, measured_at: None, awaiting_report: false, ..s.clone() };
            let line = batteryhub::dashboard::encode_status(&saved, &reported);
            let sig = (s.name.clone(), s.kind as u8, s.via.clone());
            if self.known_saved.get(&s.key) != Some(&sig) && settings::set_known(SETTINGS_KEY, &s.key, &line) {
                self.known_saved.insert(s.key.clone(), sig);
            }
        }
        let due: Vec<String> = connected.into_iter().filter(|s| now.saturating_sub(self.seen_saved[&s.key]) >= 3600).map(|s| s.key.clone()).collect();
        if !due.is_empty() && settings::mark_seen(SETTINGS_KEY, &due, now) {
            for k in due {
                self.seen_saved.insert(k, now);
            }
        }
        if now.saturating_sub(self.forgot_at) >= 3600 {
            self.forgot_at = now;
            if self.history.recover(&history_path()).is_err() {
                return;
            }
            let gone = settings::forget_unseen(SETTINGS_KEY, now);
            if !gone.is_empty() {
                dbg_log(&format!("forgot devices not seen for 7 days: {gone:?}"));
                for k in &gone {
                    self.known_saved.remove(k);
                    self.seen_saved.remove(k);
                    self.history.remove(k);
                    self.low_battery.forget(k);
                    self.vibrations.forget(k);
                }
                self.history.mark_dirty();
                self.saved_order = settings::order(SETTINGS_KEY);
                self.names = settings::names(SETTINGS_KEY);
                self.merged = settings::merged_targets(SETTINGS_KEY);
                self.hidden = settings::hidden(SETTINGS_KEY);
            }
        }
    }

    /// The widgets shown on `bar` from left to right: (window, left, width), client x.
    fn widgets_on(&self, bar: HWND) -> Vec<(HWND, i32, i32)> {
        let mut list: Vec<(HWND, i32, i32)> = std::iter::once((self.taskbar, self.strip))
            .chain(self.mirrors.iter().chain(&self.sensor_strips).copied())
            .filter(|&(b, h)| b == bar && unsafe { IsWindowVisible(h).as_bool() } && self.view(h).is_some_and(|v| v.size.cx > 1 && !v.vertical))
            .filter_map(|(_, h)| self.widget_rect(bar, h).map(|r| (h, r.0, r.2 - r.0)))
            .collect();
        list.sort_by_key(|m| m.1);
        list
    }

    /// A widget here is of an add-on that is not there or not switched on any more.
    fn lost_an_add_on(&self) -> bool {
        let (slots, ids) = (drawn::slots(), batteryhub::addons::ids());
        let on = |id: &str| ids.iter().any(|i| i == id) && batteryhub::addons::is_on(id);
        self.sensor_kinds.values().any(|k| !slots.contains(k)) || self.device_strips.values().any(|k| k.strip_prefix("addon:").is_some_and(|id| !on(id)))
    }

    /// Runs `change`, which may make widgets wider or narrower, and puts the ones placed by hand
    /// that stood side by side back side by side.
    pub(crate) fn keeping_rows(&mut self, change: impl FnOnce(&mut Self)) {
        let mut bars = vec![self.taskbar];
        // A taskbar that follows the main one has no places of its own to keep.
        bars.extend(self.mirrors.iter().map(|m| m.0).filter(|&b| !self.follows_main(b)));
        let before: Vec<_> = bars.iter().map(|&b| (b, self.widgets_on(b))).collect();
        change(self);
        self.paint_sensors();
        let mut moved = false;
        for (bar, was) in before {
            let (_, right) = self.bar_span(bar);
            let mut end = POINT { x: right, y: 0 };
            to_bar(bar, &mut end);
            // A widget that is gone leaves no gap: the ones that stood beside it close up.
            let widths: Vec<i32> = was.iter().map(|m| if unsafe { IsWindowVisible(m.0) }.as_bool() && self.view(m.0).is_some_and(|v| !v.gone) { self.view(m.0).map_or(m.2, |v| v.size.cx) } else { 0 }).collect();
            let s = bar_scale(bar);
            let old: Vec<(i32, i32)> = was.iter().map(|m| (m.1, m.2)).collect();
            let new = repacked(&old, &widths, end.x, (24.0 * s) as i32);
            let held: Vec<(HWND, i32, i32)> = was.iter().zip(new.iter().zip(&widths)).filter(|m| *m.1.1 > 0).map(|(m, (&x, &w))| (m.0, x, w)).collect();
            let saved: HashMap<isize, (i32, u32)> = held.iter().map(|m| m.0.0 as isize).zip(self.free_xs(bar, &held)).collect();
            for ((h, left, w), (x, now)) in was.iter().zip(new.into_iter().zip(widths.iter().copied())) {
                if now == 0 || (x, now) == (*left, *w) || self.layout_of(*h).side != SIDE_FREE {
                    continue;
                }
                let Some(&place) = saved.get(&(h.0 as isize)) else { continue };
                self.note_layout(*h, true, |l| (l.free_x, l.dock) = place);
                moved = true;
            }
        }
        if moved {
            self.last_place = Default::default();
            self.place();
            self.place_sensors();
            self.sync_mirrors();
        }
    }

    /// "Move left / right" in a device's settings: a place inside its widget, or, at the widget's
    /// end, the whole widget trades places with the one beside it.
    /// Whether `move_item` would do something, back and on.
    fn can_move(&self, d: &DeviceStatus) -> (bool, bool) {
        if drawn::owner(drawn::slot_of(d)).map_or(self.lock_order, sections::locked) {
            return (false, false);
        }
        let widgets = self.widgets_on(self.bar_of(self.menu_on));
        let keys_of = |h: HWND| -> Vec<String> { self.view(h).map(|v| v.hits.iter().filter_map(|x| self.strip_device(h, x.2).map(|s| s.key)).collect()).unwrap_or_default() };
        let found = widgets
            .iter()
            .position(|m| keys_of(m.0).contains(&d.key))
            .or_else(|| widgets.iter().position(|m| self.sensor_kinds.get(&(m.0.0 as isize)) == Some(&drawn::slot_of(d))));
        let Some(at) = found else { return (false, false) };
        let keys = keys_of(widgets[at].0);
        let i = keys.iter().position(|k| *k == d.key);
        (i.is_some_and(|i| i > 0) || at > 0, i.is_some_and(|i| i + 1 < keys.len()) || at + 1 < widgets.len())
    }

    fn move_item(&mut self, d: &DeviceStatus, on: bool) {
        if drawn::owner(drawn::slot_of(d)).map_or(self.lock_order, sections::locked) {
            return;
        }
        let bar = self.bar_of(self.menu_on);
        let widgets = self.widgets_on(bar);
        let keys_of = |a: &Self, h: HWND| -> Vec<String> {
            a.view(h).map(|v| v.hits.iter().filter_map(|x| a.strip_device(h, x.2).map(|s| s.key)).collect()).unwrap_or_default()
        };
        let found = widgets
            .iter()
            .enumerate()
            .find(|(_, m)| keys_of(self, m.0).contains(&d.key))
            .or_else(|| widgets.iter().enumerate().find(|(_, m)| self.sensor_kinds.get(&(m.0.0 as isize)) == Some(&drawn::slot_of(d))));
        let Some((at, &(strip, ..))) = found else { return };
        let keys = keys_of(self, strip);
        if let Some(i) = keys.iter().position(|k| *k == d.key)
            && let Some(other) = keys.get(if on { i + 1 } else { i.wrapping_sub(1) }).cloned()
        {
            let drag_on = std::mem::replace(&mut self.drag_on, strip);
            self.move_device(&d.key, &other);
            self.drag_on = drag_on;
            self.send_to_dashboards();
            return;
        }
        let other = if on { at + 1 } else { at.wrapping_sub(1) };
        if other >= widgets.len() {
            return;
        }
        let mut spots: Vec<(HWND, i32, i32)> = widgets.clone();
        let (l, r) = (at.min(other), at.max(other));
        let (a, b) = (spots[l], spots[r]);
        let gap = (b.1 - a.1 - a.2).max(0);
        spots[l] = (b.0, a.1, b.2);
        spots[r] = (a.0, a.1 + b.2 + gap, a.2);
        // All of them where they are now, or the ones placed by themselves would reflow.
        let saved = self.free_xs(bar, &spots);
        for ((h, ..), (free, dock)) in spots.into_iter().zip(saved) {
            self.note_layout(h, true, |l| (l.side, l.free_x, l.dock) = (SIDE_FREE, free, dock));
        }
        self.last_place = Default::default();
        self.paint();
        self.place();
        self.place_sensors();
        self.sync_mirrors();
    }

    /// A dashboard can also move an offline tile. Resolve both keys again in
    /// the taskbar process, where device order and the position lock are owned.
    fn move_dashboard_device(&mut self, from: &str, to: &str) -> bool {
        if self.lock_order || from == to || self.drag.is_some() {
            return false;
        }
        let current: Vec<_> = self.dashboard_devices().into_iter().map(|(s, _)| s.key).collect();
        if !current.iter().any(|k| k == from) || !current.iter().any(|k| k == to) {
            return false;
        }
        let order = settings::moved(&current, &self.saved_order, from, to);
        if !settings::set_order(SETTINGS_KEY, &order) {
            return false;
        }
        self.saved_order = order;
        settings::apply_order(&mut self.order, &self.saved_order);
        self.reordered = true;
        self.card_cache.clear();
        self.paint();
        self.send_to_dashboards();
        true
    }

    /// While dragging: `a` takes the place of `b`, the devices between shift by one (saved).
    fn move_device(&mut self, a: &str, b: &str) {
        if self.is_sensor(self.drag_on) {
            let keys: Vec<String> = self.sensor_list_of(self.drag_on).into_iter().map(|s| s.key).collect();
            let order = settings::moved(&keys, &self.layout_of(self.drag_on).order, a, b);
            self.change_layout(self.drag_on, true, |l| l.order = order);
            return;
        }
        if self.own_layout(self.drag_on) {
            let mut cur = self.order.clone();
            let lay = self.layout_of(self.drag_on);
            settings::apply_order(&mut cur, &lay.order);
            let order = settings::moved(&cur, &lay.order, a, b);
            self.change_layout(self.drag_on, true, |l| l.order = order);
            return;
        }
        self.saved_order = settings::moved(&self.order, &self.saved_order, a, b);
        settings::set_order(SETTINGS_KEY, &self.saved_order);
        settings::apply_order(&mut self.order, &self.saved_order);
        self.reordered = true;
        self.card_cache.clear();
        self.paint();
    }

    /// The items on the strip this frame, in order: the visible devices, the "no devices found"
    /// glyph once the first read found none (nothing before the first read), and the items that
    /// are leaving, at their old place. Starts the appear / leave animations.
    fn strip_items(&mut self, devices: &[DeviceStatus]) -> Vec<Item> {
        let mut want: Vec<(String, Option<DeviceStatus>)> = devices.iter().map(|d| (d.key.clone(), Some(d.clone()))).collect();
        if self.loaded && devices.is_empty() && !self.hide_empty {
            want.push((NONE_KEY.into(), None));
        }
        if self.manual && self.polling {
            want.push((REFRESH_KEY.into(), None));
        }
        arrive_and_leave(&mut self.shown, &mut self.presence, want)
    }

    /// Where each device is drawn along the strip this frame: (offset from its place, blur radius,
    /// opacity 0-255). The dragged device follows the mouse; devices that changed places slide
    /// from where they were drawn, blurred while they move, like the card's contents.
    fn motion(&self, v: &mut View, keys: &[String], ranges: &[(i32, i32)], len: i32, s: f32, drag_here: bool) -> Vec<(i32, i32, u32)> {
        let now = Instant::now();
        let held = |k: &str| drag_here && self.drag.as_deref() == Some(k);
        if std::mem::take(&mut v.reordered) {
            for (k, r) in keys.iter().zip(ranges) {
                if held(k) {
                    continue;
                }
                if let Some(&was) = v.drawn_at.get(k) {
                    // Positions are kept from the end of the strip (it is anchored there).
                    let d = (len as f32 - was) - r.0 as f32;
                    if d.abs() >= 1.0 {
                        v.slides.insert(k.clone(), (d, now));
                    }
                }
            }
        }
        v.slides.retain(|_, (_, t0)| (t0.elapsed().as_secs_f32() * 1000.0) < SLIDE_MS);
        let mut out = Vec::with_capacity(keys.len());
        v.starts.clear();
        let before = std::mem::take(&mut v.drawn_at);
        v.strip_len = len;
        for (k, r) in keys.iter().zip(ranges) {
            let (off, blur, alpha) = if held(k) {
                // Held by the mouse, kept on the strip.
                let want = self.drag_at - self.grab;
                let at = want.clamp(0, (len - (r.1 - r.0)).max(0));
                (at - r.0, 0, 200)
            } else if let Some((d, t0)) = v.slides.get(k) {
                let p: f32 = (t0.elapsed().as_secs_f32() * 1000.0 / SLIDE_MS).clamp(0.0, 1.0);
                let left = (1.0f32 - p).powi(3); // ease-out: what is left of the way
                let off = (d * left).round() as i32;
                // Blur with the speed: strongest at the start, gone when it settles.
                let blur = ((1.0 - p) * (1.0 - p) * 3.0 * s).round() as i32;
                (off, blur.min((d.abs() / 4.0) as i32), 255)
            } else if !self.presence.is_empty()
                && let Some(&was) = before.get(k)
            {
                // Moved aside by a device appearing or leaving: blurred with its speed.
                let moved = (was - (len - r.0) as f32).abs();
                (0, ((moved / 2.0).round() as i32).min((3.0 * s).round() as i32), 255)
            } else {
                (0, 0, 255)
            };
            v.starts.insert(k.clone(), r.0);
            v.drawn_at.insert(k.clone(), (len - (r.0 + off)) as f32);
            out.push((off, blur, alpha));
        }
        out
    }

    fn strip_locked(&self, strip: HWND) -> bool {
        sections::owner(self, strip).map_or(self.lock_order, |id| sections::locked(&id))
    }

    /// Left button down on a strip: the device under the mouse can be dragged to another place.
    fn start_drag(&mut self, strip: HWND, x: i32, y: i32) {
        self.drag_moved = false;
        self.pull = None;
        if self.strip_locked(strip) {
            return;
        }
        let Some(v) = self.view(strip) else { return };
        // One thing on the widget has no other place on it: dragging it moves the widget.
        if v.hits.len() == 1 && !v.vertical {
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
                windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(strip);
            }
            self.pull = Some((strip, pt.x));
            return;
        }
        let x = if v.vertical { y } else { x };
        let Some(i) = v.hits.iter().find(|h| x >= h.0 && x < h.1).map(|h| h.2) else { return };
        let Some(key) = self.strip_device(strip, i).map(|d| d.key) else { return };
        let Some(v) = self.view(strip) else { return };
        let start = v.starts.get(&key).copied().unwrap_or(x);
        self.drag_at = x;
        self.grab = x - start;
        self.drag = Some(key);
        self.drag_on = strip;
        unsafe {
            windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(strip);
        }
    }

    /// While dragging: the device moves to the place under the mouse.
    /// A single-item widget pressed and moved far enough: it follows the mouse until let go.
    fn pull_step(&mut self) {
        let Some((strip, from)) = self.pull else { return };
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let mut r = RECT::default();
        let off = unsafe { GetWindowRect(strip, &mut r).is_ok() } && (pt.y < r.top || pt.y >= r.bottom);
        if off || (pt.x - from).abs() >= unsafe { GetSystemMetrics(SM_CXDRAG) } {
            self.drag_moved = true;
            // `pull` stays: letting go ends this move (the menu's ends with a click).
            self.begin_move(strip);
        }
    }

    fn drag_to(&mut self, x: i32) {
        let Some(key) = self.drag.clone() else { return };
        if x == self.drag_at {
            return;
        }
        self.drag_moved = true;
        self.drag_at = x;
        self.hide_tip();
        let on = self.drag_on;
        // Dragged out of its widget: the whole widget goes with the mouse, past the other ones.
        if let Some(v) = self.view(on)
            && !v.vertical
            && ctrl_down()
            && leaves_widget(x, v.size.cx, (12.0 * v.scale) as i32)
        {
            // A quick drag can jump over the devices still in the way: it takes the end place first.
            let end = if x < 0 { v.hits.first() } else { v.hits.last() };
            if let Some(last) = end.and_then(|h| self.strip_device(on, h.2)).map(|d| d.key)
                && last != key
            {
                self.move_device(&key, &last);
                return;
            }
            self.drag = None;
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
            }
            self.pull = Some((on, pt.x));
            self.begin_move(on);
            return;
        }
        let hits = self.view(self.drag_on).map(|v| v.hits.clone()).unwrap_or_default();
        let hit = hits.iter().find(|h| x >= h.0 && x < h.1).copied();
        let mine = hits.iter().position(|h| self.strip_device(on, h.2).is_some_and(|d| d.key == key));
        if let (Some((from, to, i)), Some(j)) = (hit, mine)
            && let Some(other) = self.strip_device(on, i).map(|d| d.key)
            && other != key
        {
            // Past the middle of the other device: it makes room (no flicker between two of
            // different widths).
            let mid = (from + to) / 2;
            let k = hits.iter().position(|h| h.2 == i).unwrap_or(j);
            if (k > j && x >= mid) || (k < j && x <= mid) {
                self.move_device(&key, &other);
                return;
            }
        }
        self.paint();
    }

    fn end_drag(&mut self) {
        if let Some(key) = self.drag.take() {
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
            }
            // Let go: the device slides into its place.
            let on = self.drag_on;
            if let Some(v) = self.view_mut(on)
                && let (Some(&from_end), Some(&place)) = (v.drawn_at.get(&key), v.starts.get(&key))
            {
                let d = (v.strip_len as f32 - from_end) - place as f32;
                if d.abs() >= 1.0 {
                    v.slides.insert(key, (d, Instant::now()));
                }
            }
            self.paint();
            self.send_to_dashboards();
        }
    }

    fn edit_history(&mut self, edit: impl FnOnce(&mut batteryhub::history::History)) -> std::io::Result<()> {
        commit_history_edit(&mut self.history, &mut self.history_writer, &history_path(), edit)
            .inspect_err(|e| dbg_log(&format!("cannot change battery history: {e}")))?;
        self.card_cache.clear();
        batteryhub::dashboard::notify_history_changed();
        Ok(())
    }

    /// Deletes every measurement of a device; it is measured again from the next reading.
    fn reset_history(&mut self, key: &str) -> std::io::Result<()> {
        let connections = settings::connection_keys(&self.merged, key);
        self.edit_history(|h| { h.remove_connections(&connections); })
    }

    /// A level that drops to 0 % at once from more than a few percent is a misread more often than
    /// an empty battery (e.g. a headset's status report while it wakes up: 64 %, 0 %, 64 % three
    /// seconds later): it is shown and recorded only when the next reading says 0 % too; until then
    /// the level before it stays.
    fn doubt_zero(&mut self, fresh: &mut [DeviceStatus]) {
        for s in fresh.iter_mut() {
            // Flydigi's bottom step is a valid 0% and can be a 20-point jump on the Vader.
            if !s.connected || s.percent != 0 || s.hw.is_some_and(|(vid, pid)| batteryhub::drivers::flydigi::supports(vid, pid)) {
                self.zero_once.remove(&s.key);
                continue;
            }
            let before = self.devices.get(&s.key).map(|t| t.status.percent).unwrap_or(-1);
            if before > 5 && self.zero_once.insert(s.key.clone()) {
                s.percent = before;
                s.measured_at = self.devices.get(&s.key).and_then(|t| t.status.measured_at);
            } else {
                self.zero_once.remove(&s.key);
            }
        }
    }

    /// Phones with "Rising level means charging" (experimental): a level above the last one marks
    /// the phone as charging until a level below the last one (e.g. 15 % saved, then 21 %:
    /// charging, until 82 % is followed by 81 %). A level that stays the same keeps it charging
    /// (Windows may just not report a new level), but not for longer than RISE_FLAT. The first
    /// level compared is the last one saved.
    fn infer_charging(&mut self, fresh: &mut [DeviceStatus]) {
        for s in fresh.iter_mut() {
            if s.kind != DeviceKind::Phone || s.percent < 0 || !s.connected || !settings::rise_charging(SETTINGS_KEY, &s.key) {
                continue;
            }
            let saved = self.history.latest(&s.key).map(|p| p.level as i32);
            let st = self.rising.entry(s.key.clone()).or_insert((saved.unwrap_or(s.percent), false, Instant::now()));
            if s.percent > st.0 {
                st.1 = true;
                st.2 = Instant::now();
            } else if s.percent < st.0 {
                st.1 = false;
                st.2 = Instant::now();
            } else if st.2.elapsed() >= RISE_FLAT {
                st.1 = false;
            }
            st.0 = s.percent;
            if st.1 && !s.charging {
                s.charging = true;
                s.full = s.percent >= 100;
            }
        }
    }

    /// "Delete device" in the dashboard: forgets a disconnected device altogether (measurements,
    /// settings and its entry). A device that is connected right now is left alone.
    fn delete_device(&mut self, key: &str) -> bool {
        let connections = settings::connection_keys(&self.merged, key);
        // One kept on the taskbar while it is away counts as connected and asleep.
        if connections.iter().any(|k| self.devices.get(k).is_some_and(|t| t.status.connected && !t.status.asleep)) {
            return false;
        }
        if self.reset_history(key).is_err() {
            return false;
        }
        settings::forget_device(SETTINGS_KEY, key);
        self.order.retain(|k| !connections.contains(k));
        for k in &connections {
            self.devices.remove(k);
            self.kept.remove(k);
            self.known_saved.remove(k);
            self.seen_saved.remove(k);
            self.low_battery.forget(k);
            self.vibrations.forget(k);
        }
        self.saved_order = settings::order(SETTINGS_KEY);
        self.names = settings::names(SETTINGS_KEY);
        self.merged = settings::merged_targets(SETTINGS_KEY);
        self.hidden = settings::hidden(SETTINGS_KEY);
        self.paint();
        self.send_to_dashboards();
        dbg_log(&format!("device {key} deleted"));
        true
    }

    /// Devices kept on the taskbar that are not there at start-up: shown dimmed with their last
    /// saved level until they are read.
    fn seed_kept(&mut self) {
        for (key, line) in settings::known(SETTINGS_KEY) {
            if !self.kept.contains(&key) || self.devices.contains_key(&key) || self.merged.contains_key(&key) {
                continue;
            }
            let Some((mut s, reported)) = batteryhub::dashboard::decode_status(&line) else { continue };
            s.key = key.clone();
            s.name = self.names.get(&key).cloned().unwrap_or_else(|| reported.clone());
            s.percent = self.history.latest(&key).map_or(-1, |p| p.level as i32);
            (s.connected, s.asleep, s.charging, s.full) = (true, true, false, false);
            self.order.push(key.clone());
            self.devices.insert(key, Tracked { status: s, seen: Instant::now(), reported });
        }
        settings::apply_order(&mut self.order, &self.saved_order);
    }

    /// What the widget showed last time, with its last recorded levels, until the first read is
    /// done: that read asks every driver in turn and can take ten seconds. A device that is gone
    /// by now leaves with it, like any device that stops answering.
    fn seed_last_shown(&mut self) {
        let Some(last) = batteryhub::util::reg_get_string(SETTINGS_KEY, "LastShown") else { return };
        let known = settings::known(SETTINGS_KEY);
        for key in last.lines() {
            if self.devices.contains_key(key) || self.merged.contains_key(key) {
                continue;
            }
            let Some((_, line)) = known.iter().find(|k| k.0 == key) else { continue };
            let Some((mut s, reported)) = batteryhub::dashboard::decode_status(line) else { continue };
            let Some(point) = self.history.latest(key) else { continue };
            s.key = key.to_owned();
            s.name = self.names.get(key).cloned().unwrap_or_else(|| reported.clone());
            s.percent = point.level as i32;
            (s.connected, s.asleep, s.charging, s.full) = (true, false, false, false);
            self.order.push(key.to_owned());
            self.devices.insert(key.to_owned(), Tracked { status: s, seen: Instant::now(), reported });
        }
        settings::apply_order(&mut self.order, &self.saved_order);
    }

    /// The add-ons' devices among the devices, while they are on and attached to them.
    fn sync_addon_devices(&mut self) {
        let want = addon_host::devices_with_devices();
        let mut changed: Vec<String> = Vec::new();
        for s in &want {
            match self.devices.get_mut(&s.key) {
                Some(t) if t.status.level_text != s.level_text || t.status.name != s.name => {
                    t.status = s.clone();
                    changed.push(s.key.clone());
                }
                Some(_) => {}
                None => {
                    self.order.push(s.key.clone());
                    self.devices.insert(s.key.clone(), Tracked { reported: s.name.clone(), status: s.clone(), seen: Instant::now() });
                    settings::apply_order(&mut self.order, &self.saved_order);
                    changed.push(s.key.clone());
                }
            }
        }
        let gone: Vec<String> = self.devices.keys().filter(|k| addon_host::is_device_key(k) && !want.iter().any(|w| &w.key == *k)).cloned().collect();
        for key in &gone {
            self.devices.remove(key);
            self.order.retain(|k| k != key);
        }
        if changed.is_empty() && gone.is_empty() {
            return;
        }
        self.card_cache.clear();
        self.last_place = Default::default();
        self.paint();
        self.place();
        // A card that is open over one of them says the new state at once.
        if self.card_anim.content.as_ref().is_some_and(|c| changed.contains(&c.key)) {
            self.refresh_open_card(false);
            float::refresh_hover(self);
        }
    }

    fn note_last_shown(&self) {
        let keys: Vec<String> = self.connected().into_iter().filter(|s| !s.asleep && !s.key.starts_with("demo:") && !s.key.starts_with("addon:")).map(|s| s.key).collect();
        let keys = keys.join("\n");
        if batteryhub::util::reg_get_string(SETTINGS_KEY, "LastShown").as_deref() != Some(keys.as_str()) {
            batteryhub::util::reg_set_string(SETTINGS_KEY, "LastShown", &keys);
        }
    }

    /// Fresh readings for open dashboards (they show the live level and state).
    fn send_to_dashboards(&self) {
        if batteryhub::dashboard::any_open() {
            batteryhub::dashboard::send_statuses(self.main, self.dashboard_devices());
        }
    }

    /// The saved order includes disconnected devices with history, and
    /// separated connections which can be joined once more (#818).
    fn dashboard_devices(&self) -> Vec<(DeviceStatus, String)> {
        let mut list: Vec<(DeviceStatus, String)> =
            self.order.iter().filter(|k| !k.starts_with("addon:")).filter_map(|k| self.devices.get(k)).map(|t| (t.status.clone(), t.reported.clone())).collect();
        for (key, line) in settings::known(SETTINGS_KEY) {
            if list.iter().any(|(s, _)| s.key == key) {
                continue;
            }
            let last = self.history.latest(&key);
            if last.is_none() && !settings::was_separated(SETTINGS_KEY, &key) {
                continue;
            }
            let Some((mut s, reported)) = batteryhub::dashboard::decode_status(&line) else { continue };
            s.key = key;
            if let Some(n) = self.names.get(&s.key) {
                s.name = n.clone();
            }
            s.connected = false;
            s.percent = last.map_or(-1, |p| p.level as i32);
            s.charging = false;
            list.push((s, reported));
        }
        // Prefer live data and saved history. Do not persist a placeholder or create a tray icon.
        if let Some(s) = &self.offline_hs5
            && !list.iter().any(|(known, _)| known.key == s.key)
        {
            let mut shown = s.clone();
            if let Some(name) = self.names.get(&s.key) {
                shown.name = name.clone();
            }
            list.push((shown, s.name.clone()));
        }
        list.sort_by_key(|(s, _)| self.saved_order.iter().position(|k| *k == s.key).unwrap_or(usize::MAX));
        list
    }

    /// Names chosen with "Rename device" were changed: show them everywhere.
    fn reload_names(&mut self) {
        self.names = settings::names(SETTINGS_KEY);
        for (k, t) in self.devices.iter_mut() {
            t.status.name = self.names.get(k).cloned().unwrap_or_else(|| t.reported.clone());
        }
        self.card_cache.clear();
        self.paint();
        self.send_to_dashboards();
    }

    /// At the repeat deadline, get a fresh reading even if the regular interval is longer.
    fn schedule_vibration_poll(&self) {
        unsafe {
            let _ = KillTimer(Some(self.main), TIMER_VIBRATION);
            if let Some(due) = self.vibrations.next_deadline() {
                let ms = due.saturating_duration_since(Instant::now()).as_millis().clamp(1, u32::MAX as u128) as u32;
                SetTimer(Some(self.main), TIMER_VIBRATION, ms, None);
            }
        }
    }

    fn poll_for_vibration(&mut self, paused: bool) {
        if self.game_pause(paused) {
            return;
        }
        unsafe {
            if self.polling {
                SetTimer(Some(self.main), TIMER_VIBRATION, 1000, None);
            } else {
                self.start_poll();
            }
        }
    }

    fn stop_alerts(&mut self) {
        self.alerts_suspended = true;
        self.poll_alerts_valid = false;
        self.vibrations.shutdown();
        self.schedule_vibration_poll();
        for key in self.low_queue.drain(..) {
            self.low_battery.forget(&key);
        }
    }

    fn notification_data(&mut self) -> NOTIFYICONDATAW {
        self.notify_uid = self.notify_uid.wrapping_add(1) | NOTIFY_UID;
        self.tray_data(self.notify_uid)
    }

    /// Shows a Windows notification (a balloon of a temporary notification-area icon, which
    /// Windows 10 / 11 show as a toast). The icon is removed when the notification is gone.
    fn notify_low(&mut self, name: &str, level: i32) -> bool {
        let Some(icon) = app_icon() else { return false };
        let mut d = self.notification_data();
        d.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_INFO;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = icon;
        d.dwInfoFlags = NIIF_WARNING;
        ui::fill_wide(&mut d.szTip, &format!("{name}: {level}%"));
        ui::fill_wide(&mut d.szInfoTitle, &trf("{name}: battery at {level}%", &[("name", name), ("level", &level.to_string())]));
        ui::fill_wide(&mut d.szInfo, &tr("Charge it soon. To change this warning, open Battery alerts in the device menu."));
        unsafe {
            if !Shell_NotifyIconW(NIM_ADD, &d).as_bool() {
                let _ = DestroyIcon(icon);
                return false;
            }
            self.notify_icon = Some(icon);
            SetTimer(Some(self.main), TIMER_NOTIFY, 60_000, None);
        }
        dbg_log(&format!("low-battery notification: {name} {level}%"));
        true
    }

    fn show_next_low(&mut self) {
        if self.alerts_suspended || self.notify_icon.is_some() {
            return;
        }
        while let Some(key) = self.low_queue.pop_front() {
            let Some(t) = self.devices.get(&key) else {
                self.low_battery.forget(&key);
                continue;
            };
            let prefs = settings::battery_alerts(SETTINGS_KEY, &key);
            let s = &t.status;
            if !prefs.notify || s.asleep || !settings::is_low(s, prefs.notify_threshold as i32) {
                self.low_battery.forget(&key);
                continue;
            }
            let (name, percent) = (s.name.clone(), s.percent);
            if self.notify_low(&name, percent) {
                break;
            }
            self.low_battery.forget(&key);
        }
        while self.notify_icon.is_none() {
            let Some(key) = self.full_queue.pop_front() else { break };
            let Some(name) = self.devices.get(&key).map(|t| t.status.name.clone()) else { continue };
            self.notify_charged(&name);
        }
    }

    /// In the evening: says once which device to charge before bed, at a moment when the user is
    /// at the computer and neither playing nor watching.
    fn bedtime_step(&mut self) {
        // Not in the first seconds: the widget comes first.
        static STARTED: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
        if !bedtime_on() || self.notify_icon.is_some() || STARTED.elapsed() < std::time::Duration::from_secs(20) {
            return;
        }
        let hour = batteryhub::dashboard::local(batteryhub::history::now_secs()).hour as u32;
        if !self.bedtime_alerts.evening(hour, bedtime_from()) {
            return;
        }
        let below = bedtime_below() as i32;
        let Some((key, name, percent)) = self
            .devices
            .values()
            .map(|t| &t.status)
            .find(|s| !self.hidden.contains(&s.key) && self.bedtime_alerts.due(s, below))
            .map(|s| (s.key.clone(), s.name.clone(), s.percent))
        else {
            return;
        };
        if !free_to_be_told() {
            return;
        }
        self.bedtime_alerts.reminded(&key);
        self.notify_bedtime(&name, percent);
    }

    /// The evening reminder as it looks, now, about the device with the lowest level.
    fn test_reminder(&mut self) {
        let Some((name, percent)) = self
            .devices
            .values()
            .map(|t| &t.status)
            .filter(|s| !s.is_system() && (0..=100).contains(&s.percent))
            .min_by_key(|s| s.percent)
            .map(|s| (s.name.clone(), s.percent))
            // No device with a level right now: the test still shows what it looks like.
            .or_else(|| Some(("BatteryHub".to_owned(), 15)))
        else {
            return;
        };
        self.end_notify();
        self.notify_bedtime(&name, percent);
    }

    fn notify_bedtime(&mut self, name: &str, percent: i32) {
        batteryhub::applog::line(&format!("evening reminder: {name} {percent}%"));
        self.notify_info(&trf("Charge {name} before bed", &[("name", name)]), &trf("{percent}% left.", &[("percent", &percent.to_string())]));
    }

    /// The same kind of notification for a device that has finished charging.
    fn notify_charged(&mut self, name: &str) {
        self.notify_info(&trf("{name} is fully charged", &[("name", name)]), &tr("You can unplug it."));
    }

    /// A notification with BatteryHub's icon.
    fn notify_info(&mut self, title: &str, text: &str) {
        let Some(icon) = app_icon() else { return };
        let mut d = self.notification_data();
        d.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_INFO;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = icon;
        d.dwInfoFlags = NIIF_INFO;
        ui::fill_wide(&mut d.szTip, title);
        ui::fill_wide(&mut d.szInfoTitle, title);
        ui::fill_wide(&mut d.szInfo, text);
        dbg_log(&format!("notification: {title}"));
        unsafe {
            if !Shell_NotifyIconW(NIM_ADD, &d).as_bool() {
                let _ = DestroyIcon(icon);
                return;
            }
            self.notify_icon = Some(icon);
            SetTimer(Some(self.main), TIMER_NOTIFY, 60_000, None);
        }
    }

    /// Shows the first overflow hint and remembers it after Windows accepts the notification.
    fn notify_overflow(&mut self, title: &str, text: &str) {
        let Some(icon) = app_icon() else { return };
        self.end_notify();
        let mut d = self.notification_data();
        d.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_INFO;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = icon;
        d.dwInfoFlags = NIIF_INFO;
        ui::fill_wide(&mut d.szTip, "BatteryHub");
        ui::fill_wide(&mut d.szInfoTitle, title);
        ui::fill_wide(&mut d.szInfo, text);
        unsafe {
            if !Shell_NotifyIconW(NIM_ADD, &d).as_bool() {
                let _ = DestroyIcon(icon);
                self.show_next_low();
                return;
            }
            self.notify_icon = Some(icon);
            SetTimer(Some(self.main), TIMER_NOTIFY, 60_000, None);
        }
        self.overflow_notice_shown = true;
        self.short_ticks.clear();
        save_dword(OVERFLOW_NOTICE_SHOWN, 1);
    }

    /// Removes the temporary notification icon.
    fn end_notify(&mut self) {
        if let Some(icon) = self.notify_icon.take() {
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &self.tray_data(self.notify_uid));
                let _ = DestroyIcon(icon);
                let _ = KillTimer(Some(self.main), TIMER_NOTIFY);
            }
        }
    }

    /// Someone is at the PC: read again the devices left alone because their answers reset the
    /// idle timer (#1244).
    fn wake_reads(&mut self) {
        if self.quiet.settled() {
            dbg_log("the user is back: reading the devices that answer as input again");
            self.quiet.resume();
        }
        batteryhub::device::set_quiet(false);
    }

    /// Menu refresh: `devices` = full rescan that drops devices that are gone right away;
    /// otherwise only the battery levels are read again (devices keep their grace period).
    fn manual_refresh(&mut self, devices: bool) {
        self.wake_reads();
        self.forget |= devices;
        self.manual = true;
        self.start_poll();
        self.paint(); // shows the ↻ indicator
    }

    fn on_result(&mut self, mut fresh: Vec<DeviceStatus>) {
        apply_legacy_receiver_keys(&mut fresh);
        fresh.extend(demo_devices());
        fresh.extend(addon_host::devices_with_devices());
        self.infer_charging(&mut fresh);
        self.canonicalize(&mut fresh);
        self.polling = false;
        self.loaded = true;
        self.manual = false;
        self.devchange = false;
        if std::mem::take(&mut self.forget) {
            self.devices.retain(|k, _| self.kept.contains(k));
            self.order.retain(|k| self.kept.contains(k));
        }
        let keys: HashSet<String> = fresh.iter().map(|s| s.key.clone()).collect();
        // A device missing from this read:
        //  * read through a receiver / cable that is gone (unplugged): removed at once;
        //  * read through hardware that is still there: keep the last value for its grace
        //    period. Silence can mean sleep or, for passive reports, a read to retry;
        //  * Bluetooth / BLE / XInput devices are only reported while connected, so missing
        //    means disconnected: removed at once.
        self.devices.retain(|k, t| {
            if self.merged.contains_key(k) {
                return false; // a joined connection is now part of its target (#644)
            }
            if keys.contains(k) {
                return true;
            }
            let present = batteryhub::device::hid_device_present(&t.status);
            t.keep_after_missed_read(present, self.kept.contains(k), self.keep_hours)
        });
        self.offline_hw.clear();
        self.offline_hs5 = None;
        self.vibrations.clear_deadlines();
        // The log notes each device that appears or changes (connection, level, charging).
        for s in &fresh {
            let state = (s.connected, s.percent, s.charging);
            let was = self.devices.get(&s.key).map(|t| (t.status.connected, t.status.percent, t.status.charging));
            // One that is off and not shown is no news: a sleeping mouse wrote this line at every read.
            if was != Some(state) && (was.is_some() || s.connected) {
                batteryhub::applog::line(&format!("device {} [{}]: connected {}, {}%, charging {}", s.name, s.key, s.connected, s.percent, s.charging));
            }
        }
        self.merge(fresh);
        self.note_last_shown();
        let live: HashSet<String> = self.devices.keys().cloned().collect();
        self.ring_charge.retain(|k, _| live.contains(k));
        if std::mem::take(&mut self.pending_change) {
            self.devchange = true;
            self.start_poll();
        }
        if let Some(pair) = self.find_duplicate_pair() {
            self.duplicate_prompt = Some(pair);
            let _ = unsafe { PostMessageW(Some(self.main), WM_SAME_NAME_PROMPT, WPARAM(0), LPARAM(0)) };
        }
    }

    /// Finds two connections the user sees under the same name: both live, or one live and one of
    /// another kind that is off now (#818). One offer per pair is kept in
    /// the registry, so a declined (or accepted) offer never comes back after a restart.
    fn find_duplicate_pair(&self) -> Option<(String, String)> {
        if !settings::same_name_prompt(SETTINGS_KEY) {
            return None;
        }
        // Name -> keys; key -> (live, kind of connection).
        let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut links: HashMap<String, (bool, String)> = HashMap::new();
        for (s, _) in self.dashboard_devices() {
            let live = s.connected && !s.asleep;
            if (s.connected && s.asleep) || s.key.starts_with("demo:") || settings::is_merged(&self.merged, &s.key) {
                continue;
            }
            let name = s.name.trim();
            if !name.is_empty() {
                groups.entry(name.to_lowercase()).or_default().push(s.key.clone());
                links.insert(s.key.clone(), (live, s.via.clone()));
            }
        }
        groups.values().find_map(|keys| {
            first_unasked_pair(keys, |a, b| {
                let receiver = |key: &str| self.devices.get(key).and_then(|t| t.status.receiver.as_ref());
                let same_receiver_family = receiver(a).zip(receiver(b)).is_some_and(|(a, b)| a.legacy_key == b.legacy_key);
                same_receiver_family || !same_device_pair(&links[a], &links[b]) || settings::duplicate_prompt_asked(SETTINGS_KEY, a, b)
            })
        })
    }
}

fn apply_legacy_receiver_keys(fresh: &mut [DeviceStatus]) {
    for status in fresh {
        if let Some(receiver) = &status.receiver
            && settings::uses_legacy_receiver_key(SETTINGS_KEY, receiver.legacy_key, &status.key, receiver.only_receiver)
        {
            status.key = receiver.legacy_key.into();
        }
    }
}

/// The items of a widget that should show `want` and showed `shown` last time: what is new
/// appears, what is gone pops out where it was.
fn arrive_and_leave(shown: &mut Vec<(String, Option<DeviceStatus>)>, presence: &mut HashMap<String, Presence>, want: Vec<(String, Option<DeviceStatus>)>) -> Vec<Item> {
    let old = std::mem::take(shown);
    // Gone since the last render: pops out.
    for (k, _) in &old {
        if !want.iter().any(|w| &w.0 == k) {
            presence.entry(k.clone()).or_insert(Presence { leaving: true, at: Instant::now() }).turn(true);
        }
    }
    // New: waits until what leaves has popped out, then appears, one after another.
    let wait = presence
        .values()
        .filter(|p| p.leaving)
        .map(|p| (POP_MS - p.at.elapsed().as_secs_f32() * 1000.0).max(0.0) as u64)
        .max()
        .unwrap_or(0);
    let mut n = 0;
    for (k, _) in &want {
        if let Some(p) = presence.get_mut(k) {
            p.turn(false);
        } else if !old.iter().any(|o| &o.0 == k) {
            let at = Instant::now() + std::time::Duration::from_millis(wait + n * STAGGER_MS);
            presence.insert(k.clone(), Presence { leaving: false, at });
            n += 1;
        }
    }
    // Leaving items stay where they were: after the item before them in the last render.
    let mut list: Vec<(String, Option<DeviceStatus>, bool)> = want.into_iter().map(|(k, d)| (k, d, true)).collect();
    for (j, (k, d)) in old.iter().enumerate() {
        if list.iter().any(|l| &l.0 == k) || !presence.get(k).is_some_and(|p| p.leaving) {
            continue;
        }
        let at = old[..j].iter().rev().find_map(|(before, _)| list.iter().position(|l| &l.0 == before)).map(|i| i + 1).unwrap_or(0);
        list.insert(at, (k.clone(), d.clone(), false));
    }
    let mut out = Vec::with_capacity(list.len());
    let mut vis = 0;
    for (key, dev, live) in list {
        let (f, p, done) = presence.get(&key).map(|p| p.frame()).unwrap_or((1.0, 1.0, false));
        if done {
            presence.remove(&key);
            if !live {
                continue;
            }
        }
        let v = (live && dev.is_some()).then(|| {
            vis += 1;
            vis - 1
        });
        shown.push((key.clone(), dev.clone()));
        out.push(Item { key, dev, vis: v, f: if done { 1.0 } else { f }, p: if done { 1.0 } else { p } });
    }
    out
}

/// Whether two same-named connections (live, kind of connection) can be one device worth asking
/// about: both live, or one live and the other of another kind (two units of the same model on
/// the same kind of connection, one of them off, are left alone).
fn same_device_pair(a: &(bool, String), b: &(bool, String)) -> bool {
    (a.0 && b.0) || ((a.0 || b.0) && a.1 != b.1)
}

/// First pair of same-named connections whose offer has not been made yet (oldest keys first).
fn first_unasked_pair(keys: &[String], asked: impl Fn(&str, &str) -> bool) -> Option<(String, String)> {
    for i in 0..keys.len() {
        for j in i + 1..keys.len() {
            let (a, b) = if keys[i] <= keys[j] { (&keys[i], &keys[j]) } else { (&keys[j], &keys[i]) };
            if !asked(a, b) {
                return Some((a.clone(), b.clone()));
            }
        }
    }
    None
}

impl App {
    /// An add-on's readings changed: their widgets and an open card of theirs are drawn again.
    fn on_readings(&mut self) {
        self.paint_sensors();
        self.refresh_open_card(true);
    }

    /// A foreground input-method update arrived from input_method.rs's fast watcher.
    fn on_input_method(&mut self, reading: batteryhub::input_method::InputMethodReading) {
        if !self.show_input_method {
            return;
        }
        let first = self.input_method.is_none();
        self.input_method = Some(reading);
        self.paint_sensors();
        if first {
            self.sync_sensor_strips();
        }
        self.refresh_open_card(true);
    }

    /// Redraws the open card at its current device's position after a read or a change in age.
    fn refresh_open_card(&mut self, sensor: bool) {
        let Some(key) = self.card_anim.content.as_ref().map(|c| c.key.clone()) else { return };
        if !self.card_anim.visible || !self.card_anim.showing || sensor != key.starts_with(READING_PREFIX) {
            return;
        }
        if self.suppress_for_tray(tray_overflow_open()) {
            return;
        }
        let strip = self.card_pinned.as_ref().map_or(self.tip_on, |p| p.1);
        if self.sensor_kinds.contains_key(&(strip.0 as isize)) != sensor {
            return;
        }
        let hit = self.view(strip).and_then(|v| v.hits.iter().find(|h| self.strip_device(strip, h.2).is_some_and(|d| d.key == key)).copied());
        if let Some((from, to, i)) = hit {
            self.show_card(i, strip, from, to);
        } else if sensor && drawn::reading(&key).is_none() {
            self.hide_tip();
        }
    }
}

impl App {
    /// Re-reads the taskbar theme and TaskbarOffset (start-up and WM_SETTINGCHANGE only).
    fn refresh_settings(&mut self) {
        self.overflow_notice_shown |= batteryhub::util::reg_get_dword(SETTINGS_KEY, OVERFLOW_NOTICE_SHOWN) == Some(1);
        settings::forget_obsolete_merges(SETTINGS_KEY);
        self.light = ui::taskbar_is_light();
        WIDGET_ANIMATIONS.store(batteryhub::util::reg_get_dword(SETTINGS_KEY, "WidgetAnimations").is_none_or(|v| v != 0), std::sync::atomic::Ordering::Relaxed);
        BACKGROUND_FPS.store(batteryhub::util::reg_get_dword(SETTINGS_KEY, "BackgroundFps").filter(|v| [15, 30, 60, 120].contains(v)).unwrap_or(120), std::sync::atomic::Ordering::Relaxed);
        FREE_WITH_CTRL.store(batteryhub::util::reg_get_dword(SETTINGS_KEY, "FreeWithCtrl").is_none_or(|v| v != 0), std::sync::atomic::Ordering::Relaxed);
        self.offset = batteryhub::util::reg_get_dword(SETTINGS_KEY, "TaskbarOffset").unwrap_or(0);
        let side = batteryhub::util::reg_get_dword(SETTINGS_KEY, "WidgetLeft").unwrap_or(0);
        self.side = side.min(SIDE_FREE);
        self.align_left = side != SIDE_RIGHT;
        self.after_icons = side == SIDE_ICONS;
        self.free_x = batteryhub::util::reg_get_dword(SETTINGS_KEY, "WidgetFreeX").unwrap_or(0) as i32;
        self.dock = batteryhub::util::reg_get_dword(SETTINGS_KEY, "WidgetDock").unwrap_or(0);
        self.mirroring = batteryhub::util::reg_get_dword(SETTINGS_KEY, "MirrorWidgets").is_none_or(|v| v != 0);
        self.lock_order = batteryhub::util::reg_get_dword(SETTINGS_KEY, "LockDeviceOrder").unwrap_or(0) != 0;
        self.charge_anim = batteryhub::util::reg_get_dword(SETTINGS_KEY, "ChargingAnimation").unwrap_or(0) != 0;
        self.grey_card = batteryhub::util::reg_get_dword(SETTINGS_KEY, "GreyCard").unwrap_or(0) != 0;
        self.captions_off = batteryhub::util::reg_get_dword(SETTINGS_KEY, "HideCaptions").unwrap_or(0) != 0;
        self.level_colors = batteryhub::util::reg_get_dword(SETTINGS_KEY, "LevelColors").unwrap_or(0) != 0;
        self.ring = batteryhub::util::reg_get_dword(SETTINGS_KEY, "WidgetStyle").unwrap_or(0) == 1;
        self.percent_off = batteryhub::util::reg_get_dword(SETTINGS_KEY, "HidePercent").unwrap_or(0) != 0;
        self.ring_percent = batteryhub::util::reg_get_dword(SETTINGS_KEY, "RingPercent").unwrap_or(0) != 0;
        self.show_bar = batteryhub::util::reg_get_dword(SETTINGS_KEY, "ShowBar").unwrap_or(0) != 0;
        self.text_size = batteryhub::util::reg_get_dword(SETTINGS_KEY, "TextSize").filter(|&v| (10..=20).contains(&v)).unwrap_or(TEXT_SIZE_DEFAULT);
        self.text_bold = batteryhub::util::reg_get_dword(SETTINGS_KEY, "TextBold").unwrap_or(0) != 0;
        self.hide_sign = batteryhub::util::reg_get_dword(SETTINGS_KEY, "HideSign").unwrap_or(0) != 0;
        self.connection_icons = batteryhub::util::reg_get_dword(SETTINGS_KEY, "ConnectionIcons").unwrap_or(0) != 0;
        self.voice_enabled = batteryhub::util::reg_get_dword(SETTINGS_KEY, "LowBatterySound").unwrap_or(0) != 0;
        self.notify_full = batteryhub::util::reg_get_dword(SETTINGS_KEY, "NotifyFullCharge").unwrap_or(0) != 0;
        batteryhub::idle_pads::set(idle_pad_minutes());
        self.keep_hours = keep_level_hours();
        settings::ORDER_LOCKED.store(self.lock_order, std::sync::atomic::Ordering::Relaxed);
        self.hide_empty = batteryhub::util::reg_get_dword(SETTINGS_KEY, "HideWhenEmpty").unwrap_or(0) != 0;
        self.show_input_method = batteryhub::util::reg_get_dword(SETTINGS_KEY, "InputMethod").unwrap_or(0) != 0;
        batteryhub::input_method::set_enabled(self.show_input_method && !self.icons_mode);
        // Each device is a widget of its own on the taskbar (but one, which keeps the devices' widget).
        self.split_devices = batteryhub::util::reg_get_dword(SETTINGS_KEY, "SplitDevices").unwrap_or(1) != 0;
        self.split_home = batteryhub::util::reg_get_string(SETTINGS_KEY, "SplitHome").filter(|k| !k.is_empty());
        self.offset_y = batteryhub::util::reg_get_dword(SETTINGS_KEY, "TaskbarOffsetY").unwrap_or(0) as i32;
        self.background = batteryhub::util::reg_get_dword(SETTINGS_KEY, "WidgetBackground").unwrap_or(0) != 0;
        self.icons_mode = batteryhub::util::reg_get_dword(SETTINGS_KEY, "NotificationIcons").unwrap_or(0) != 0;
        self.use_tray_space = batteryhub::util::reg_get_dword(SETTINGS_KEY, "WidgetInsideTray").unwrap_or(0) != 0;
        self.compact = batteryhub::util::reg_get_dword(SETTINGS_KEY, "CompactWidget").unwrap_or(0) != 0;
        self.choice = widget_choice();
    }
}

// ---- check for updates ---------------------------------------------------------------------

/// A check or download is running (the menu item is greyed out meanwhile).
static UPDATE_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const UPDATE_TITLE: &str = n_("BatteryHub - Check for updates");

/// The check (or the download) is over: open settings say "Check for updates..." again.
fn update_done() {
    UPDATE_BUSY.store(false, std::sync::atomic::Ordering::Relaxed);
    batteryhub::dashboard::preferences::changed();
}

/// The running check was started automatically: only "a new update is available" is shown.
static UPDATE_SILENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The running download is a silent install: no message boxes, the setup runs without a window.
static UPDATE_QUIET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn check_for_updates(main: HWND, silent: bool) {
    if UPDATE_BUSY.swap(true, std::sync::atomic::Ordering::Relaxed) {
        // Asked for by hand while the automatic one runs: its answer is shown.
        if !silent {
            UPDATE_SILENT.store(false, std::sync::atomic::Ordering::Relaxed);
        }
        return;
    }
    UPDATE_SILENT.store(silent, std::sync::atomic::Ordering::Relaxed);
    batteryhub::window_results::spawn(main, WM_UPDATE_CHECKED, batteryhub::update::check);
}

fn retry_auto_update(main: HWND) {
    if AUTO_UPDATE_TRIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < AUTO_UPDATE_RETRIES {
        unsafe {
            SetTimer(Some(main), TIMER_AUTO_UPDATE, AUTO_UPDATE_RETRY_MS, None);
        }
    }
}

/// The exit code of `--update-check`: 0 nothing newer, 2 a newer version, 1 no answer.
fn update_check_code(check: &batteryhub::update::Check) -> i32 {
    use batteryhub::update::Check;
    match check {
        Check::UpToDate { .. } => 0,
        Check::Available(_) => 2,
        Check::Failed(_) => 1,
    }
}

/// The automatic check, asked by a process of its own: the network libraries load into this one only
/// when there is a version to download.
fn auto_check(main: HWND) {
    batteryhub::window_results::spawn(main, WM_AUTO_CHECKED, || {
        let exe = std::env::current_exe().ok()?;
        std::process::Command::new(exe).arg("--update-check").status().ok()?.code()
    });
}

fn idle_pad_minutes() -> u32 {
    batteryhub::util::reg_get_dword(SETTINGS_KEY, "IdlePadMinutes").unwrap_or(0)
}

fn message(owner: HWND, text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe {
        let _ = SetForegroundWindow(owner);
        MessageBoxW(Some(owner), &windows::core::HSTRING::from(text), &windows::core::HSTRING::from(tr(UPDATE_TITLE)), style | MB_SETFOREGROUND | MB_TOPMOST)
    }
}

fn on_update_checked(main: HWND, check: batteryhub::update::Check) {
    use batteryhub::install::{label_of, version_label};
    use batteryhub::update::Check;
    let silent = UPDATE_SILENT.swap(false, std::sync::atomic::Ordering::Relaxed);
    if silent && !matches!(check, Check::Available(_)) {
        update_done();
        if matches!(check, Check::Failed(_)) {
            retry_auto_update(main);
        }
        return;
    }
    match check {
        Check::UpToDate { latest } => {
            update_done();
            message(
                main,
                &trf(
                    "No new updates.\n\nYou have the latest version ({current}).\nLatest release on GitHub: {latest}.",
                    &[("current", &version_label()), ("latest", &label_of(&latest))],
                ),
                MB_OK | MB_ICONINFORMATION,
            );
        }
        Check::Failed(e) => {
            update_done();
            message(
                main,
                &trf(
                    "Could not check for updates:\n{error}\n\nNew versions are also on GitHub:\n{url}",
                    &[("error", &e.to_string()), ("url", &format!("https://github.com/{}/releases", batteryhub::update::REPO))],
                ),
                MB_OK | MB_ICONWARNING,
            );
        }
        // Automatic check with "Install updates silently": download and install, show nothing.
        Check::Available(r) if silent && silent_install() => {
            UPDATE_QUIET.store(true, std::sync::atomic::Ordering::Relaxed);
            batteryhub::window_results::spawn(main, WM_UPDATE_DOWNLOADED, move || batteryhub::update::download(&r));
        }
        Check::Available(r) => {
            let text = trf(
                "A new update is available:\n\n        {current}  ->  {new}\n\nDo you want to update now?\n\nThe setup is downloaded from GitHub, checked against the release's SHA-256 checksum and started; it keeps your settings and autostart.",
                &[("current", &version_label()), ("new", &label_of(&r.version))],
            );
            if message(main, &text, MB_YESNO | MB_ICONQUESTION) == IDYES {
                batteryhub::window_results::spawn(main, WM_UPDATE_DOWNLOADED, move || batteryhub::update::download(&r));
            } else {
                update_done();
            }
        }
    }
}

fn on_update_downloaded(main: HWND, result: Result<batteryhub::update::Verified, String>) {
    update_done();
    if UPDATE_QUIET.swap(false, std::sync::atomic::Ordering::Relaxed) {
        // No console window and no "Update finished" box afterwards. A failed download or start
        // is not shown either; the next start tries again.
        if let Ok(setup) = result {
            let _ = setup.start(&["/update", "/S", "/nonotify"], true);
        }
        return;
    }
    match result {
        // The setup closes this program (and starts the new version) itself.
        Ok(setup) => {
            let path = setup.path().to_path_buf();
            if let Err(e) = setup.start(&["/update"], false) {
                message(
                    main,
                    &trf("Could not start the setup:\n{error}\n\n{path}", &[("error", &e.to_string()), ("path", &path.display().to_string())]),
                    MB_OK | MB_ICONWARNING,
                );
            }
        }
        Err(e) => {
            message(
                main,
                &trf("The update could not be downloaded:\n{error}", &[("error", &e.to_string())]),
                MB_OK | MB_ICONWARNING,
            );
        }
    }
}

/// "Install another version...": the setup kept next to the program opens on its version list
/// (any release, also an older one; verified like an update).
/// Opens an approved public page in the default browser.
fn open_url(url: &str) {
    if !url.starts_with("https://github.com/") && ![DISCORD_URL, SUPPORT_URL, SITE_URL, DEVICES_URL].contains(&url) {
        return;
    }
    unsafe {
        let _ = windows::Win32::UI::Shell::ShellExecuteW(None, w!("open"), &windows::core::HSTRING::from(url), None, None, SW_SHOWNORMAL);
    }
}

/// The Help menu's list of releases in the settings: "version page" per line, newest first.
const RELEASES_VALUE: &str = "RecentReleases";

/// `--releases`: asks GitHub for the latest releases and stores them.
fn fetch_releases() {
    match batteryhub::update::list_releases() {
        Ok(found) => {
            let lines: Vec<String> =
                found.into_iter().filter(|r| !r.prerelease).take(HELP_RELEASES).map(|r| format!("{} {}", r.version, r.page_url)).collect();
            dbg_log(&format!("recent releases: {} loaded", lines.len()));
            batteryhub::util::reg_set_string(SETTINGS_KEY, RELEASES_VALUE, &lines.join("\n"));
        }
        Err(e) => dbg_log(&format!("recent releases: {e}")),
    }
}

/// The stored lines as (version, page); only pages of this repository's releases are taken.
fn parse_releases(text: &str) -> Vec<(String, String)> {
    let pages = format!("https://github.com/{}/releases/", batteryhub::update::REPO);
    text.lines()
        .filter_map(|line| line.split_once(' '))
        .filter(|(_, page)| page.starts_with(&pages))
        .map(|(version, page)| (version.to_string(), page.to_string()))
        .collect()
}

/// The latest releases (version, page), newest first, for the Help menu: the stored list. It is
/// refreshed at start and at most once an hour (when the menu opens) by a short-lived process, so
/// the network libraries (about 1 MB of memory) are not loaded into this one for it.
fn recent_releases() -> Vec<(String, String)> {
    static ASKED: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
    let list = parse_releases(&batteryhub::util::reg_get_string(SETTINGS_KEY, RELEASES_VALUE).unwrap_or_default());
    let again = std::time::Duration::from_secs(if list.is_empty() { 60 } else { 3600 });
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    if asked.is_none_or(|at| at.elapsed() > again) {
        *asked = Some(Instant::now());
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).arg("--releases").spawn();
        }
    }
    list
}

fn open_version_list(main: HWND) {
    let setup = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("BatteryHub-Setup.exe")));
    match setup {
        Some(s) if s.exists() => {
            let _ = std::process::Command::new(s).arg("/versions").spawn();
        }
        _ => {
            message(
                main,
                &format!(
                    "The setup is not next to this program (it is kept there by an installation).

All versions are on GitHub:
https://github.com/{}/releases",
                    batteryhub::update::REPO
                ),
                MB_OK | MB_ICONINFORMATION,
            );
        }
    }
}

/// The first start after installing: the dashboard opens once with a short welcome tour, after
/// the first read of the devices.
static WELCOME_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A start that finds a history file is an old installation: no tour for it.
fn init_welcome() {
    if batteryhub::util::reg_get_dword(SETTINGS_KEY, "WelcomeShown").is_some() {
        return;
    }
    if batteryhub::history::History::path(EDITION).exists() {
        save_dword("WelcomeShown", 1);
    } else {
        WELCOME_PENDING.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The first time a PlayStation controller is connected over Bluetooth: asks once whether to read
/// its battery, with what that costs (drivers/playstation.rs).
fn offer_ps_bluetooth_once() {
    const ASKED: &str = "PlayStationBluetoothAsked";
    let pad = with_app(|a| a.devices.values().any(|t| t.status.connected && t.status.vid == 0x054C && t.status.via == "Bluetooth")).unwrap_or(false);
    if !pad || ps_bluetooth() || batteryhub::util::reg_get_dword(SETTINGS_KEY, ASKED).is_some() {
        return;
    }
    save_dword(ASKED, 1);
    let text = tr("A PlayStation controller is connected over Bluetooth. Windows shows its battery only after BatteryHub switches the controller to full reports.\n\nWarning: some games then stop seeing the controller until you turn it off and on again.\n\nTurn on PlayStation battery over Bluetooth? You can change this later in Settings > System.");
    let title = tr("PlayStation controller");
    // On its own thread: the widget keeps running while the question waits for an answer.
    std::thread::spawn(move || {
        let answer = unsafe {
            MessageBoxW(None, &windows::core::HSTRING::from(text), &windows::core::HSTRING::from(title), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2)
        };
        if answer == IDYES {
            save_dword(batteryhub::drivers::playstation::BT_FULL_VALUE, 1);
        }
    });
}

fn show_welcome_once() {
    if !WELCOME_PENDING.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let list = with_app(|a| a.dashboard_devices()).unwrap_or_default();
    let (status, reported) = list.iter().find(|(s, _)| s.connected).or(list.first()).cloned().unwrap_or_else(|| {
        (DeviceStatus { key: "settings:empty".into(), name: "BatteryHub".into(), ..Default::default() }, "BatteryHub".into())
    });
    WELCOME_PENDING.store(false, std::sync::atomic::Ordering::Relaxed);
    save_dword("WelcomeShown", 1);
    batteryhub::dashboard::open_welcome(&status, &reported);
}

fn trim_memory() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// The private memory resident now ("Memory" in Task Manager); None where Windows does not count it
/// (before Windows 11 and Windows 10 22H2).
fn private_resident() -> Option<usize> {
    let mut m = PROCESS_MEMORY_COUNTERS_EX2 { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut m).cast(), m.cb) }.as_bool().then_some(m.PrivateWorkingSetSize)
}

/// Keeps the memory in use low from the first moment, on a thread of its own so that it also does
/// while the others are busy: whatever a read, a redraw or the start needed goes back to Windows
/// within a moment (a page used again comes back from its standby list, without the disk). Where the
/// figure is not counted, everything is handed back every ten seconds.
fn watch_memory() {
    let _ = std::thread::Builder::new().name("memory".into()).stack_size(64 * 1024).spawn(|| loop {
        match private_resident() {
            Some(bytes) => {
                // A widget that is drawn all the time needs its pages: taken away they come back one by
                // one at the next frame, which cost more than drawing it.
                let drawing = float::animating();
                if bytes > if drawing { KEEP_DRAWING } else { KEEP_RESIDENT } {
                    trim_memory();
                }
                // One that stands still is looked at four times a second all the same.
                let wait = if drawing { 10 } else if float::any() { 10 } else { 1 };
                std::thread::sleep(MEMORY_LOOK * wait);
            }
            None => {
                std::thread::sleep(std::time::Duration::from_secs(10));
                trim_memory();
            }
        }
    });
}

/// Battery refresh interval in minutes (menu choice, default 1 minute).
/// The language chosen in the menu: a language code, or "" for Windows' language.
fn language_choice() -> String {
    batteryhub::util::reg_get_string(SETTINGS_KEY, "Language").unwrap_or_default()
}

/// Switches the language ("" = Windows' language), saves the choice and redraws.
fn set_language(code: &str) {
    if code.is_empty() {
        batteryhub::util::reg_delete_value(SETTINGS_KEY, "Language");
    } else {
        batteryhub::util::reg_set_string(SETTINGS_KEY, "Language", code);
    }
    batteryhub::i18n::set_language(code);
    addon_host::tell_language();
    with_app(|a| {
        a.hide_tip();
        a.reload_names();
    });
}

fn refresh_minutes() -> u32 {
    batteryhub::util::reg_get_dword(SETTINGS_KEY, "RefreshMinutes").filter(|m| INTERVALS.iter().any(|(v, _)| v == m)).unwrap_or(1)
}

fn keep_level_hours() -> u32 {
    batteryhub::util::reg_get_dword(SETTINGS_KEY, "KeepLastLevelHours")
        .filter(|h| KEEP_LEVEL_HOURS.iter().any(|(v, _)| v == h))
        .unwrap_or(KEEP_LEVEL_DEFAULT_HOURS)
}

fn retain_asleep_on_disconnect(
    hw: Option<(u16, u16)>,
    hw_present: bool,
    age_sec: u64,
    keep_hours: u32,
    is_system: bool,
    is_demo: bool,
) -> bool {
    if keep_hours == 0 || is_system || is_demo || (hw.is_some() && !hw_present) {
        return false;
    }
    age_sec < u64::from(keep_hours) * 3600
}

/// Refresh when a device connects or disconnects (default on). Read from the registry once and
/// cached (it is checked every few seconds); the menu updates the cache when it is toggled.
static ON_CHANGE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(2); // 2 = not read yet

fn ps_bluetooth() -> bool {
    batteryhub::util::reg_get_dword(SETTINGS_KEY, batteryhub::drivers::playstation::BT_FULL_VALUE) == Some(1)
}

fn refresh_on_change() -> bool {
    use std::sync::atomic::Ordering;
    match ON_CHANGE.load(Ordering::Relaxed) {
        2 => {
            let on = batteryhub::util::reg_get_dword(SETTINGS_KEY, "RefreshOnDeviceChange").unwrap_or(1) != 0;
            ON_CHANGE.store(on as u8, Ordering::Relaxed);
            on
        }
        v => v != 0,
    }
}

/// The evening charging reminder (off by default).
fn bedtime_on() -> bool {
    batteryhub::util::reg_get_dword(SETTINGS_KEY, "BedtimeReminder").unwrap_or(0) != 0
}

fn bedtime_below() -> u32 {
    batteryhub::util::reg_get_dword(SETTINGS_KEY, "BedtimeBelow").filter(|v| BEDTIME_BELOW.contains(v)).unwrap_or(30)
}

fn bedtime_from() -> u32 {
    batteryhub::util::reg_get_dword(SETTINGS_KEY, "BedtimeFrom").filter(|v| BEDTIME_FROM.contains(v)).unwrap_or(20)
}

/// Browsers and video players: full screen they are being watched, not played.
const VIDEO_APPS: [&str; 15] = [
    "chrome.exe", "msedge.exe", "firefox.exe", "opera.exe", "brave.exe", "vivaldi.exe", "librewolf.exe",
    "vlc.exe", "mpv.exe", "mpc-hc.exe", "mpc-hc64.exe", "potplayermini64.exe", "wmplayer.exe",
    "microsoft.media.player.exe", "applicationframehost.exe",
];

/// File name (lower case) of the program whose window is in front.
fn front_program() -> String {
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    let mut path = [0u16; 520];
    let mut len = path.len() as u32;
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, windows::core::PWSTR(path.as_mut_ptr()), &mut len).is_ok();
        let _ = windows::Win32::Foundation::CloseHandle(process);
        if !ok {
            return String::new();
        }
    }
    let path = String::from_utf16_lossy(&path[..len as usize]).to_lowercase();
    path.rsplit('\\').next().unwrap_or_default().to_string()
}

/// What is going on: (playing, watching). Playing is a full-screen program that is no browser or
/// video player; watching is any program keeping the display on, as players and browsers do while
/// a video runs (a voice call does not).
fn playing_or_watching() -> (bool, bool) {
    use windows::Win32::System::Power::{CallNtPowerInformation, ES_DISPLAY_REQUIRED, SystemExecutionState};
    let playing = full_screen_app_running() && !VIDEO_APPS.contains(&front_program().as_str());
    let mut state = 0u32;
    let asked = unsafe { CallNtPowerInformation(SystemExecutionState, None, 0, Some((&mut state as *mut u32).cast()), size_of::<u32>() as u32) };
    (playing, !playing && asked.is_ok() && state & ES_DISPLAY_REQUIRED.0 != 0)
}

/// BatteryHub's own icon for a notification (the level in it would say nothing more than the text).
fn app_icon() -> Option<HICON> {
    unsafe {
        let size = windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CXSMICON, windows::Win32::UI::HiDpi::GetDpiForSystem());
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        LoadImageW(Some(hinst.into()), windows::core::PCWSTR(1 as _), IMAGE_ICON, size, size, LR_DEFAULTCOLOR).ok().map(|h| HICON(h.0))
    }
}

/// `GetTickCount` and `GetLastInputInfo().dwTime`, both on the same millisecond clock.
fn input_clock() -> Option<(u64, u64)> {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe { GetLastInputInfo(&mut info) }.as_bool().then(|| (u64::from(unsafe { GetTickCount() }), u64::from(info.dwTime)))
}

/// A good moment for a reminder: someone at the keyboard or mouse in the last five minutes, and
/// not playing or watching, unless the user wants to be told then too.
fn free_to_be_told() -> bool {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let (playing, watching) = playing_or_watching();
    if (playing && bedtime_quiet("BedtimeNotInGames")) || (watching && bedtime_quiet("BedtimeNotInVideos")) {
        return false;
    }
    let mut input = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // A video watched on purpose has nobody touching anything.
    watching || unsafe { GetLastInputInfo(&mut input).as_bool() && GetTickCount().wrapping_sub(input.dwTime) < 5 * 60 * 1000 }
}

/// "Not while playing" / "Not while watching": both on until turned off.
fn bedtime_quiet(name: &str) -> bool {
    batteryhub::util::reg_get_dword(SETTINGS_KEY, name).unwrap_or(1) != 0
}

/// No battery reads while a full-screen game is in focus: they make some games stutter (#1036).
/// Off by default.
fn pause_in_games() -> bool {
    batteryhub::util::reg_get_dword(SETTINGS_KEY, "PauseInGames").unwrap_or(0) != 0
}

fn paused_for_game() -> bool {
    pause_in_games() && game_in_front()
}

/// Windows says a full-screen program is running (also while its taskbar is summoned over it).
fn full_screen_app_running() -> bool {
    use windows::Win32::UI::Shell::{QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_BUSY || s == QUNS_RUNNING_D3D_FULL_SCREEN)
}

/// Makes `window` the foreground window even when another program (a game) holds the focus:
/// attaches to that program's input thread for the call.
unsafe fn take_foreground(window: HWND) {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    unsafe {
        let front = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let me = GetCurrentThreadId();
        let attached = front != 0 && front != me && AttachThreadInput(me, front, true).as_bool();
        let _ = SetForegroundWindow(window);
        if attached {
            let _ = AttachThreadInput(me, front, false);
        }
    }
}

/// The window in focus is full screen (exclusive or borderless): Windows says a full-screen program
/// is running, and the foreground window covers its whole monitor (so not while another window
/// has the focus, e.g. on a second monitor).
fn game_in_front() -> bool {
    unsafe {
        if !full_screen_app_running() {
            return false;
        }
        let front = GetForegroundWindow();
        let mut window = RECT::default();
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetWindowRect(front, &mut window).is_ok()
            && GetMonitorInfoW(MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST), &mut info).as_bool()
            && covers(window, info.rcMonitor)
            && !only_an_overlay(front)
    }
}

/// `window` reaches every edge of `screen`.
fn covers(window: RECT, screen: RECT) -> bool {
    window.left <= screen.left && window.top <= screen.top && window.right >= screen.right && window.bottom >= screen.bottom
}

/// Check for updates when BatteryHub starts (default off).
fn auto_update() -> bool {
    batteryhub::util::reg_get_dword(SETTINGS_KEY, "AutoCheckUpdates").unwrap_or(0) != 0
}

/// With the automatic check: install a new version in the background without asking (default off).
fn silent_install() -> bool {
    batteryhub::util::reg_get_dword(SETTINGS_KEY, "SilentUpdates").unwrap_or(0) != 0
}

/// How long the notification area must stay narrower before the strip moves back to the right.
const TRAY_EDGE_HOLD: std::time::Duration = std::time::Duration::from_secs(3);

/// The notification area's left edge to place by: a wider area (`left` further left) counts at once,
/// a narrower one only after it lasted, so a blinking icon leaves the strip where it is.
fn hold_tray_edge(held: &mut Option<(i32, Instant)>, left: i32, now: Instant) -> i32 {
    match *held {
        Some((x, seen)) if left > x && now.duration_since(seen) < TRAY_EDGE_HOLD => x,
        _ => {
            *held = Some((left, now));
            left
        }
    }
}

fn autostart_name() -> &'static str {
    batteryhub::install::TASKBAR.run_value.unwrap_or("BatteryHub Taskbar")
}

/// This exe is set to "Run this program as an administrator", which keeps Windows from starting it
/// at sign-in (issue #1171).
fn autostart_blocked() -> bool {
    batteryhub::install::marked_run_as_admin(std::path::Path::new(&ui::exe_path()))
}

const AUTOSTART_BLOCKED_LABEL: &str = n_("Automatically start with Windows (blocked: runs as administrator)");
const AUTOSTART_BLOCKED_NOTICE: &str = n_("BatteryHub cannot start with Windows right now.\n\nIt is set to \"Run this program as an administrator\". Windows does not start such programs when you sign in, so the autostart entry is skipped.\n\nBatteryHub does not need administrator rights. To fix this, right-click batteryhub-taskbar.exe, open Properties > Compatibility, untick \"Run this program as an administrator\" (also under \"Change settings for all users\"), and click OK.");

const TRY_UNKNOWN_WARNING: &str = n_("This is experimental.\n\nBatteryHub will send battery queries to wireless devices it does not know, when they look like a protocol several brands share. Only read queries are sent, but a device that speaks another protocol could react badly: show a wrong level, stay awake, or in rare cases need to be replugged.\n\nDevices that stay silent are asked less and less often, and controllers and bootloaders are never asked.\n\nTurn it on?");

/// Says why autostart cannot work while the exe is marked to run as administrator.
fn admin_autostart_notice() {
    unsafe {
        MessageBoxW(
            None,
            &windows::core::HSTRING::from(tr(AUTOSTART_BLOCKED_NOTICE)),
            &windows::core::HSTRING::from(tr("Automatically start with Windows")),
            MB_OK | MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST,
        );
    }
}

fn save_dword(name: &str, value: u32) {
    batteryhub::applog::info("settings", &format!("{name} = {value}"));
    if let Some(k) = batteryhub::install::create(batteryhub::install::HKCU, SETTINGS_KEY) {
        k.set_dword(name, value);
    }
}

/// A full-screen window (game, video) is in front on the monitor of taskbar `bar`. Explorer
/// itself decides that: it takes such a monitor's taskbar out of the topmost band (it goes behind
/// the game), so the copy follows the taskbar. Guessing from the window's size hid it wrongly for
/// borderless windows that cover a monitor without being full-screen apps (e.g. Wallpaper Engine).
fn fullscreen_over(bar: HWND) -> bool {
    let behind = unsafe { GetWindowLongW(bar, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 == 0 } && !shell_summoned();
    really_full_screen(bar.0 as isize, behind && !only_an_overlay(bar))
}

/// What covers the monitor of `bar` lets every click through: another program's overlay (screen
/// drawing, recording), which sends the taskbar behind it as a full-screen program does.
fn only_an_overlay(bar: HWND) -> bool {
    unsafe extern "system" fn each(window: HWND, list: LPARAM) -> windows::core::BOOL {
        unsafe {
            let (screen, found) = &mut *(list.0 as *mut (RECT, Option<bool>));
            let mut r = RECT::default();
            if !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() || GetWindowRect(window, &mut r).is_err() || !covers(r, *screen) || is_desktop(window) || is_cloaked(window) {
                return true.into();
            }
            *found = Some(GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0 != 0);
            (*found == Some(true)).into() // under an overlay there can still be a game
        }
    }
    unsafe {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(MonitorFromWindow(bar, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
            return false;
        }
        let mut list = (info.rcMonitor, None);
        let _ = EnumWindows(Some(each), LPARAM(&mut list as *mut _ as isize));
        list.1 == Some(true)
    }
}

/// The desktop's own windows cover every monitor and say nothing.
fn is_desktop(window: HWND) -> bool {
    let mut class = [0u16; 16];
    let n = unsafe { GetClassNameW(window, &mut class) } as usize;
    matches!(String::from_utf16_lossy(&class[..n]).as_str(), "Progman" | "WorkerW")
}

fn is_cloaked(window: HWND) -> bool {
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    let mut cloaked = 0u32;
    let _ = unsafe { DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), size_of::<u32>() as u32) };
    cloaked != 0
}

thread_local! {
    /// Since when each window's monitor has looked taken by a full-screen program.
    static FULL_SINCE: RefCell<HashMap<isize, Instant>> = RefCell::new(HashMap::new());
}

/// `looks`: the monitor of `window` looks taken by a full-screen program. "Show desktop" (Win+D)
/// looks so for a moment too, and the widgets went away and came back: unless Windows itself says
/// that such a program runs, it has to last.
fn really_full_screen(window: isize, looks: bool) -> bool {
    FULL_SINCE.with_borrow_mut(|all| {
        if !looks {
            all.remove(&window);
            return false;
        }
        let since = *all.entry(window).or_insert_with(Instant::now);
        full_screen_lasts(since.elapsed(), full_screen_app_running())
    })
}

fn full_screen_lasts(looked: std::time::Duration, said: bool) -> bool {
    said || looked.as_millis() >= 700
}

/// The user pressed the Windows key over a game: the taskbar is shown above it, but Explorer does
/// not make it topmost then, so the widget would stay hidden (and unclickable) while the Start
/// menu or the taskbar has the focus.
fn shell_summoned() -> bool {
    const SHELL: [&str; 5] = ["explorer.exe", "startmenuexperiencehost.exe", "searchhost.exe", "shellexperiencehost.exe", "searchapp.exe"];
    full_screen_app_running() && SHELL.contains(&front_program().as_str())
}

/// EVENT_SYSTEM_FOREGROUND: tells the main window, which places the copies again.
unsafe extern "system" fn foreground_changed(
    _hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    unsafe {
        if let Ok(main) = FindWindowW(MAIN_CLASS, None) {
            let _ = PostMessageW(Some(main), WM_FOREGROUND, WPARAM(0), LPARAM(0));
        }
    }
}

/// `r` reaches outside `screen`.
fn off_screen(r: RECT, screen: RECT) -> bool {
    r.left < screen.left || r.top < screen.top || r.right > screen.right || r.bottom > screen.bottom
}

/// A taskbar that hides itself is hidden or on its way: partly off its monitor. What looks wrong
/// about it then (its buttons, its region, its room) says nothing about where the widgets belong,
/// and its child widgets move with it by themselves. Acting on it took the copies on other monitors
/// away, so they came back after the taskbar had slid up (#901).
fn slid_away(bar: HWND) -> bool {
    if !taskbar_autohides() {
        return false;
    }
    unsafe {
        let mut r = RECT::default();
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetWindowRect(bar, &mut r).is_ok() && GetMonitorInfoW(MonitorFromWindow(bar, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() && off_screen(r, mi.rcMonitor)
    }
}

/// `strip` is still a widget of ours on `bar`, of the wanted kind: a child of it, or a popup it owns.
fn strip_on(bar: HWND, strip: HWND, child: bool) -> bool {
    // GetParent gives a child's parent and a popup's owner.
    is_our_strip(strip) && is_child(strip) == child && unsafe { GetParent(strip).is_ok_and(|p| p == bar) }
}

/// What an auto-hiding taskbar leaves at the screen's edge, with some to spare (px at 100 %).
const REVEAL_EDGE: f32 = 4.0;

/// The part of a widget (`strip`) to keep on a taskbar that hides itself, in the widget's own
/// coordinates; None when it all stays. `k` px along both long edges of the taskbar `bar` are cut
/// off: one of them is all that stays on screen while it is hidden, and the pointer there must reach
/// the taskbar, or the widget showed its card and the taskbar did not come up (#905).
fn reveal_clip(strip: RECT, bar: RECT, k: i32) -> Option<RECT> {
    let whole = RECT { left: 0, top: 0, right: strip.right - strip.left, bottom: strip.bottom - strip.top };
    let mut keep = whole;
    if bar.right - bar.left >= bar.bottom - bar.top {
        keep.top = (bar.top + k - strip.top).clamp(0, whole.bottom);
        keep.bottom = (bar.bottom - k - strip.top).clamp(keep.top, whole.bottom);
    } else {
        keep.left = (bar.left + k - strip.left).clamp(0, whole.right);
        keep.right = (bar.right - k - strip.left).clamp(keep.left, whole.right);
    }
    (keep != whole).then_some(keep)
}

/// Gives `strip` the window region reveal_clip asks for (none when the taskbar stays put).
fn keep_reveal_edge(bar: HWND, strip: HWND, autohide: bool) {
    unsafe {
        let (mut s, mut b) = (RECT::default(), RECT::default());
        if GetWindowRect(strip, &mut s).is_err() || GetWindowRect(bar, &mut b).is_err() {
            return;
        }
        let dpi = GetDpiForWindow(bar);
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let want = autohide.then(|| reveal_clip(s, b, (REVEAL_EDGE * scale).ceil() as i32)).flatten();
        let mut now = RECT::default();
        let have = (GetWindowRgnBox(strip, &mut now) != RGN_ERROR).then_some(now);
        if want != have {
            // The window owns the region from here on.
            let region = want.map(|r| CreateRectRgn(r.left, r.top, r.right, r.bottom));
            SetWindowRgn(strip, region, true);
        }
    }
}

/// `h` is a child window (a widget inside its taskbar), not a popup over it.
fn is_child(h: HWND) -> bool {
    unsafe { GetWindowLongW(h, GWL_STYLE) as u32 & WS_CHILD.0 != 0 }
}

/// Some window of the taskbar lies above the child `strip` (our other widget there does not
/// count: the two would keep raising themselves over each other).
fn covered_by_others(strip: HWND) -> bool {
    let mut at = strip;
    for _ in 0..50 {
        match unsafe { GetWindow(at, GW_HWNDPREV) } {
            Ok(above) if above.0.is_null() => return false,
            Ok(above) if is_our_strip(above) => at = above,
            Ok(_) => return true,
            Err(_) => return false,
        }
    }
    true
}

/// Puts the popup `strip` back on top when its taskbar `bar` lies above it.
fn raise_over(bar: HWND, strip: HWND) {
    unsafe {
        let mut at = strip;
        // The windows above the strip (topmost windows only, so the walk is short).
        for _ in 0..200 {
            match GetWindow(at, GW_HWNDPREV) {
                Ok(above) if above == bar => {
                    let _ = SetWindowPos(strip, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                    return;
                }
                Ok(above) if !above.0.is_null() => at = above,
                _ => return,
            }
        }
    }
}

/// Creates a (hidden) copy for another monitor's taskbar: a topmost popup owned by that taskbar,
/// not a child of it. Windows 11 composes child windows of the secondary taskbars late (their
/// animations stuttered, and a new copy could stay blank), top-level windows on time.
fn create_copy(taskbar: HWND) -> Option<HWND> {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let r = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            STRIP_CLASS,
            w!(""),
            WS_POPUP,
            0,
            0,
            1,
            1,
            Some(taskbar),
            None,
            Some(hinst.into()),
            None,
        );
        if r.is_err() {
            dbg_log(&format!("CreateWindowExW (copy) failed: {:?}", windows::Win32::Foundation::GetLastError()));
        }
        r.ok()
    }
}

/// Stardock Start11's enhanced taskbar sits inside `Shell_TrayWnd` as `SDTaskbar` and fights
/// child-window Z-order; a topmost popup owned by `Shell_TrayWnd` stays cleanly above it.
fn has_sdtaskbar(bar: HWND) -> bool {
    unsafe {
        let mut after: Option<HWND> = None;
        while let Ok(h) = FindWindowExW(Some(bar), after, w!("#32770"), None) {
            if h.0.is_null() {
                break;
            }
            after = Some(h);
            let mut txt = [0u16; 32];
            let n = GetWindowTextW(h, &mut txt) as usize;
            if batteryhub::util::from_wide(&txt[..n]) == "SDTaskbar" {
                return true;
            }
        }
        false
    }
}

/// Creates a (hidden) strip window as a child of a taskbar.
fn create_strip(taskbar: HWND) -> Option<HWND> {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let r = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE,
            STRIP_CLASS,
            w!(""),
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            Some(taskbar),
            None,
            Some(hinst.into()),
            None,
        );
        if r.is_err() {
            dbg_log(&format!("CreateWindowExW failed: {:?}", windows::Win32::Foundation::GetLastError()));
        }
        // A right-to-left taskbar hands its layout on: the widget would be drawn and clicked mirrored.
        if let Ok(h) = r {
            SetWindowLongW(h, GWL_EXSTYLE, GetWindowLongW(h, GWL_EXSTYLE) & !(WS_EX_LAYOUTRTL.0 as i32));
        }
        r.ok()
    }
}

/// Taskbars of the other monitors, left to right.
fn secondary_taskbars() -> Vec<HWND> {
    let mut out: Vec<(i32, i32, HWND)> = Vec::new();
    unsafe {
        let mut after: Option<HWND> = None;
        while let Ok(h) = FindWindowExW(None, after, w!("Shell_SecondaryTrayWnd"), None) {
            if h.0.is_null() {
                break;
            }
            after = Some(h);
            if !IsWindowVisible(h).as_bool() && !slid_away(h) {
                continue;
            }
            let mut r = RECT::default();
            let _ = GetWindowRect(h, &mut r);
            out.push((r.left, r.top, h));
        }
    }
    out.sort_by_key(|o| (o.0, o.1));
    out.into_iter().map(|o| o.2).collect()
}

/// "Show widget on": "all", "main" (default) or the id of one other monitor. v1.2 stored a number
/// of monitors instead (1 = main only, more = all).
fn widget_choice() -> String {
    if let Some(v) = batteryhub::util::reg_get_string(SETTINGS_KEY, "WidgetMonitor").filter(|v| !v.is_empty()) {
        return v;
    }
    match batteryhub::util::reg_get_dword(SETTINGS_KEY, "WidgetMonitors") {
        Some(n) if n >= 2 => "all".into(),
        _ => "main".into(),
    }
}

fn monitor_info(bar: HWND) -> Option<MONITORINFOEXW> {
    unsafe {
        let mon = MonitorFromWindow(bar, MONITOR_DEFAULTTONULL);
        if mon.is_invalid() {
            return None;
        }
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        GetMonitorInfoW(mon, &mut mi.monitorInfo as *mut MONITORINFO).as_bool().then_some(mi)
    }
}

/// The lasting identity of the monitor of taskbar `bar`.
fn monitor_id(bar: HWND) -> String {
    monitor_info(bar).map(|mi| batteryhub::util::monitor_id(&batteryhub::util::from_wide(&mi.szDevice))).unwrap_or_default()
}

/// "Display 2 (left)": the number Windows gives the display and where it is next to the main one.
fn monitor_label(bar: HWND) -> String {
    let Some(mi) = monitor_info(bar) else { return tr("Other monitor") };
    let device = batteryhub::util::from_wide(&mi.szDevice);
    let mut label = match device.find("DISPLAY") {
        Some(i) => trf("Display {number}", &[("number", &device[i + 7..])]),
        None => tr("Other monitor"),
    };
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut pm = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(mon, &mut pm).as_bool() {
            let (m, p) = (mi.monitorInfo.rcMonitor, pm.rcMonitor);
            let dx = (m.left + m.right - p.left - p.right) / 2;
            let dy = (m.top + m.bottom - p.top - p.bottom) / 2;
            let side = if dx.abs() >= dy.abs() {
                if dx < 0 { n_("{display} (left)") } else { n_("{display} (right)") }
            } else if dy < 0 {
                n_("{display} (above)")
            } else {
                n_("{display} (below)")
            };
            label = trf(side, &[("display", &label)]);
        }
    }
    label
}

/// The model part of a monitor id ("AUO7EAD" in \\?\DISPLAY#AUO7EAD#4&...#{...}).
fn monitor_model(id: &str) -> &str {
    let Some(a) = id.find("DISPLAY#").map(|a| a + 8) else { return "" };
    id[a..].find('#').map(|b| &id[a..a + b]).unwrap_or("")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelectedMonitor {
    Main,
    Other(usize),
}

/// The chosen monitor, or None when it is not connected. A saved id that
/// matches none exactly still matches the only connected monitor of the same model (a laptop
/// panel's id changes when a MUX switch moves it to the other GPU).
fn find_monitor(primary: &str, others: &[String], choice: &str) -> Option<SelectedMonitor> {
    let monitors = std::iter::once((SelectedMonitor::Main, primary))
        .chain(others.iter().enumerate().map(|(i, id)| (SelectedMonitor::Other(i), id.as_str())));
    if let Some((monitor, _)) = monitors.clone().find(|(_, id)| *id == choice) {
        return Some(monitor);
    }
    let model = monitor_model(choice);
    if model.is_empty() {
        return None;
    }
    let mut same = monitors.filter(|(_, id)| monitor_model(id) == model);
    let (monitor, _) = same.next()?;
    same.next().is_none().then_some(monitor)
}

/// A strip window created by this process (a handle that outlived Explorer may have been reused by
/// someone else's window, which must never be destroyed).
/// Notification-area icon id for a device: stable (from its key), never 0, and different from the
/// ids already in use (a hash clash moves to the next free id).
fn tray_uid(key: &str, used: Vec<u32>) -> u32 {
    let mut uid = (batteryhub::util::fnv1a(key) & 0x7FFF_FFFF).max(1);
    while used.contains(&uid) {
        uid = uid.wrapping_add(1).max(1);
    }
    uid
}

fn is_our_strip(h: HWND) -> bool {
    unsafe {
        if h.0.is_null() || !IsWindow(Some(h)).as_bool() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let mut class = [0u16; 64];
        let n = GetClassNameW(h, &mut class) as usize;
        pid == std::process::id() && String::from_utf16_lossy(&class[..n]) == "BatteryHub.Taskbar.Strip"
    }
}

/// "BatteryHub is free": shown once after a new installation.
fn free_notice() {
    let text = tr(FREE_NOTICE);
    unsafe {
        MessageBoxW(
            None,
            &windows::core::HSTRING::from(text),
            &windows::core::HSTRING::from(tr("BatteryHub is free")),
            MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND | MB_TOPMOST,
        );
    }
}

/// Once after a new installation, after the notice that BatteryHub is free: whether new versions
/// install themselves. Yes turns on the automatic check and the silent install (the same two
/// options as in the widget menu).
fn silent_update_question() {
    let text = tr(SILENT_UPDATE_QUESTION);
    let yes = unsafe {
        MessageBoxW(
            None,
            &windows::core::HSTRING::from(text),
            &windows::core::HSTRING::from(tr("Install updates silently")),
            MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST,
        )
    } == IDYES;
    if yes {
        save_dword("AutoCheckUpdates", 1);
        save_dword("SilentUpdates", 1);
    }
}

const SILENT_UPDATE_QUESTION: &str = n_("Should BatteryHub install new versions by itself?\n\nWhen it starts and finds a new version, it downloads it from GitHub, checks its SHA-256 checksum and installs it in the background, without asking. Your settings and autostart are kept.\n\nYou can change this any time in the widget menu (Settings).");

const FREE_NOTICE: &str = n_("BatteryHub is free and will always stay free.\n\nNobody should ever pay for it. If you paid someone for BatteryHub, you were scammed: ask them for a refund.\n\nThe only official place to get it is the GitHub page: github.com/ferloom/Wireless-Device-Battery-Monitor\n\nMade with love by ferloom.");

/// The label and seconds until it changes. The units match the dashboard's relative times.
fn card_measurement_age(at: u64, now: u64) -> (String, u32) {
    let elapsed = now.saturating_sub(at);
    if elapsed < 90 {
        return (tr("just now"), (90 - elapsed) as u32);
    }
    let (unit, step) = if elapsed < 3600 {
        (n_("min"), 60)
    } else if elapsed < 48 * 3600 {
        (n_("h"), 3600)
    } else {
        (n_("d"), 86_400)
    };
    let age = trf("{time} ago", &[("time", &format!("{} {}", elapsed / step, tr(unit)))]);
    (trf("measured {age}", &[("age", &age)]), (step - elapsed % step) as u32)
}

/// Puts the user's picture behind the card's content (`px`, w x h, premultiplied ARGB): the picture
/// fills the card (centred, cropped), the card's own colour `scrim` lies over it at `dim` percent
/// so the text stays readable, and the content is drawn on top. The one-pixel border and the
/// rounded corners are left to the card's frame. False when the picture cannot be read.
fn card_background(path: &str, w: i32, h: i32, radius: i32, scrim: COLORREF, dim: u32, px: &mut [u32]) -> bool {
    if w < 3 || h < 3 || px.len() < (w * h) as usize {
        return false;
    }
    let Some(img) = batteryhub::custom_icon::load(path, (2 * w.max(h)).clamp(64, 2048) as u32) else { return false };
    blend_background(&img, w, h, radius, scrim, dim, px);
    true
}

fn blend_background(img: &batteryhub::custom_icon::Sprite, w: i32, h: i32, radius: i32, scrim: COLORREF, dim: u32, px: &mut [u32]) {
    let (sw, sh) = (img.w as f32, img.h as f32);
    // Cover: the smaller side fills the card, the other is cropped around the centre.
    let k = (w as f32 / sw).max(h as f32 / sh);
    let (ox, oy) = ((sw * k - w as f32) / 2.0, (sh * k - h as f32) / 2.0);
    let chan = |p: u32| [(p >> 24) as f32, ((p >> 16) & 255) as f32, ((p >> 8) & 255) as f32, (p & 255) as f32];
    let sample = |x: i32, y: i32| chan(img.px[(y.clamp(0, img.h - 1) * img.w + x.clamp(0, img.w - 1)) as usize]);
    let (sr, sg, sb) = ((scrim.0 & 255) as f32, ((scrim.0 >> 8) & 255) as f32, ((scrim.0 >> 16) & 255) as f32);
    let dim = dim.min(100) as f32 / 100.0;
    let inner_r = (radius - 1).max(1);
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            let (ex, ey) = ((x - 1).min(w - 2 - x), (y - 1).min(h - 2 - y));
            if ex < 0 || ey < 0 {
                px[i] = 0; // the card's border
                continue;
            }
            let coverage = rounded_corner_coverage(ex, ey, inner_r) as f32 / 256.0;
            if coverage <= 0.0 {
                px[i] = 0;
                continue;
            }
            let (fx, fy) = ((x as f32 + 0.5 + ox) / k - 0.5, (y as f32 + 0.5 + oy) / k - 0.5);
            let (x0, y0) = (fx.floor() as i32, fy.floor() as i32);
            let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
            let (a, b, c, d) = (sample(x0, y0), sample(x0 + 1, y0), sample(x0, y0 + 1), sample(x0 + 1, y0 + 1));
            let mix = |n: usize| (a[n] * (1.0 - tx) + b[n] * tx) * (1.0 - ty) + (c[n] * (1.0 - tx) + d[n] * tx) * ty;
            let (ia, ir, ig, ib) = (mix(0), mix(1), mix(2), mix(3));
            // The picture over the card's colour, then the card's colour over that at `dim`.
            let rest = (255.0 - ia) / 255.0;
            let over = |ch: f32, base: f32| (ch + base * rest) * (1.0 - dim) + base * dim;
            let (r, g, bl) = (over(ir, sr), over(ig, sg), over(ib, sb));
            // The content (premultiplied) over that.
            let t = px[i];
            let keep = 1.0 - (t >> 24) as f32 / 255.0;
            let out = |content: u32, base: f32| ((content as f32 + base * keep) * coverage).round().clamp(0.0, 255.0) as u32;
            let alpha = (255.0 * coverage).round() as u32;
            px[i] = alpha << 24 | out((t >> 16) & 255, r) << 16 | out((t >> 8) & 255, g) << 8 | out(t & 255, bl);
        }
    }
}

/// The hover card can hide DPI independently of the open configuration panel.
fn card_dpi(status: &DeviceStatus) -> Option<std::borrow::Cow<'_, DpiState>> {
    let dpi = status.live_mouse_dpi()?;
    if matches!(status.hw, Some((0x1532 | 0x046D, _))) && !batteryhub::drivers::razer::dpi_shown() {
        return None;
    }
    // Presets on a host-controlled Logitech mouse are shortcuts, never onboard stages.
    if matches!(status.hw, Some((0x046D, _)))
        && status.mouse.as_ref().is_some_and(|caps| caps.dpi_stages_max == 0 && caps.dpi_writable)
        && let Some(chips) = batteryhub::drivers::logitech::card_presets(&status.key, dpi.value()?)
    {
        return Some(std::borrow::Cow::Owned(chips));
    }
    Some(std::borrow::Cow::Borrowed(dpi))
}

/// What the card of a device holds: (battery chart, time left). "Battery only" turns both off.
fn card_opts(key: &str) -> (bool, bool) {
    if settings::battery_only(SETTINGS_KEY, key) {
        return (false, false);
    }
    (settings::card_chart(SETTINGS_KEY, key), settings::card_time(SETTINGS_KEY, key))
}

fn tool_info(owner: HWND, text: &mut [u16]) -> TTTOOLINFOW {
    TTTOOLINFOW {
        cbSize: size_of::<TTTOOLINFOW>() as u32,
        uFlags: TTF_TRACK | TTF_ABSOLUTE,
        hwnd: owner,
        uId: 1,
        lpszText: windows::core::PWSTR(text.as_mut_ptr()),
        ..Default::default()
    }
}

fn dbg_log(msg: &str) {
    if std::env::var_os("BH_DEBUG").is_some() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("bh2.log")) {
            let _ = writeln!(f, "{msg}");
        }
    }
}

/// The right-click menu (strip and fallback icons): per-device warning levels, refresh options, exit.
/// The taskbar is set to hide automatically.
fn taskbar_autohides() -> bool {
    use windows::Win32::UI::Shell::{ABM_GETSTATE, APPBARDATA, SHAppBarMessage};
    thread_local!(static SEEN: LastSeen = const { Cell::new(None) });
    recently(&SEEN, || {
        let mut abd = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
        unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) & 0x1 != 0 } // ABS_AUTOHIDE
    })
}

/// Window that owns the context menu. A right-click on the widget inside a taskbar gives the menu to
/// that widget (a child of the taskbar): the taskbar then is the active window and stays shown while
/// the menu is open, also when it hides itself automatically (it hid and took the menu along when our
/// own window owned it). A copy on another monitor (a window of its own) owns its menu only while the
/// taskbars hide automatically; everything else (tray icon, card) uses our hidden main window.
/// `from` is the window that was right-clicked; the cursor position alone missed the widget where its
/// pixels are transparent.
unsafe fn menu_owner(main: HWND, from: Option<HWND>) -> HWND {
    unsafe {
        let hides = taskbar_autohides();
        let owner = match from {
            Some(h) if !h.0.is_null() && IsWindow(Some(h)).as_bool() => {
                if is_child(h) || hides { h } else { main }
            }
            _ => main,
        };
        dbg_log(&format!("menu: from {from:?} autohide {hides} owner {owner:?} main {main:?}"));
        owner
    }
}

/// Windows' colour dialog, starting at `current`; None when cancelled.
unsafe fn choose_color(owner: HWND, current: Option<(u8, u8, u8)>) -> Option<(u8, u8, u8)> {
    use windows::Win32::UI::Controls::Dialogs::{CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW};
    static CUSTOM: std::sync::Mutex<[u32; 16]> = std::sync::Mutex::new([0x00FF_FFFF; 16]);
    let mut custom = CUSTOM.lock().unwrap_or_else(|e| e.into_inner()).map(COLORREF);
    let mut cc = CHOOSECOLORW {
        lStructSize: size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: owner,
        rgbResult: current.map(|(r, g, b)| rgb(r, g, b)).unwrap_or(COLORREF(0x00FF_FFFF)),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_FULLOPEN | CC_RGBINIT,
        ..Default::default()
    };
    let ok = unsafe { ChooseColorW(&mut cc) }.as_bool();
    *CUSTOM.lock().unwrap_or_else(|e| e.into_inner()) = custom.map(|c| c.0);
    let c = cc.rgbResult.0;
    ok.then_some(((c & 0xFF) as u8, (c >> 8 & 0xFF) as u8, (c >> 16 & 0xFF) as u8))
}

/// Windows' file dialog for a device's own icon (#476); None when cancelled.
unsafe fn choose_icon(owner: HWND, title: &str) -> Option<String> {
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::UI::Controls::Dialogs::{
        OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW, GetOpenFileNameW,
    };
    let filter: Vec<u16> = format!("{}\0*.ico;*.png;*.bmp;*.gif;*.jpg;*.jpeg\0{}\0*.*\0\0", tr("Icon and image files"), tr("All files"))
        .encode_utf16().collect();
    let title: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
    let mut file = vec![0u16; 32768];
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR::from_raw(filter.as_ptr()),
        lpstrFile: PWSTR::from_raw(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrTitle: PCWSTR::from_raw(title.as_ptr()),
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_HIDEREADONLY | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut ofn) }.as_bool() {
        return None;
    }
    let n = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    let path = String::from_utf16_lossy(&file[..n]);
    (!path.is_empty()).then_some(path)
}

/// Windows' file dialog for selecting a low-battery alert `.wav` file; None when cancelled.
unsafe fn choose_sound(owner: HWND) -> Option<String> {
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    let filter: Vec<u16> = format!("{}\0*.wav\0{}\0*.*\0\0", tr("WAV audio (*.wav)"), tr("All files")).encode_utf16().collect();
    let title: Vec<u16> = tr("Import sound file (.wav)...").encode_utf16().chain(Some(0)).collect();
    let mut file = vec![0u16; 32768];
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR::from_raw(filter.as_ptr()),
        lpstrFile: PWSTR::from_raw(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrTitle: PCWSTR::from_raw(title.as_ptr()),
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_HIDEREADONLY | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut ofn) }.as_bool() {
        return None;
    }
    let n = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    let path = String::from_utf16_lossy(&file[..n]);
    (!path.is_empty()).then_some(path)
}

/// The widget's background: the chosen theme of the taskbar's mode, so its text stays readable.
fn theme_plate(light: bool) -> COLORREF {
    let look = settings::dashboard_look(SETTINGS_KEY);
    let p = batteryhub::palettes::find(if light { look.light } else { look.dark }, !light);
    p.map_or(if light { rgb(243, 243, 243) } else { rgb(32, 32, 32) }, |p| batteryhub::gui::colour(p.tile))
}

/// Read the dashboard theme whenever a menu or card opens.
fn menu_theme() -> batteryhub::gui::Theme {
    batteryhub::gui::Theme::of(settings::dashboard_look(SETTINGS_KEY).palette(ui::apps_are_light()))
}

/// A menu floats over other windows: at the theme's window background a dark one is too dark.
fn menu_surface(t: batteryhub::gui::Theme) -> batteryhub::gui::Theme {
    if !t.dark {
        return t;
    }
    let lift = |c| batteryhub::gui::mix(c, t.text, 0.11);
    batteryhub::gui::Theme { bg: lift(t.bg), button_hover: lift(t.button_hover), stroke: lift(t.stroke), ..t }
}

/// The right-click menu of one DPI chip: just "Modify DPI". True when it was chosen.
unsafe fn show_dpi_menu(owner: HWND) -> bool {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return false };
        let _ = AppendMenuW(menu, MF_STRING, ID_DPI_EDIT, &windows::core::HSTRING::from(tr("Modify DPI")));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mut icons = ui::MenuIcons::owner_drawn();
        icons.set(menu, ID_DPI_EDIT as u32, false, ui::glyph::RENAME);
        let modern = ui::ModernMenu::apply(menu, &icons, owner, menu_surface(menu_theme()));
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTBUTTON, pt.x, pt.y, None, owner, None);
        drop(modern);
        let _ = DestroyMenu(menu);
        cmd.0 as usize == ID_DPI_EDIT
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuContinuation {
    Close,
    Restore,
    Update,
}

/// Decides whether the command can run inside the native menu loop or needs to end tracking.
fn menu_continuation(id: usize, devices: &[DeviceStatus]) -> MenuContinuation {
    use MenuContinuation::{Close, Restore, Update};
    use settings::{DeviceAction, ProfileAction};
    if float::is_group_id(id) {
        return Close;
    }
    if let Some((_, action)) = settings::decode_profile_menu_id(id) {
        return match action {
            ProfileAction::ChooseColor | ProfileAction::BatteryAlerts => Restore,
            _ => Update,
        };
    }
    if id >= settings::MERGE_ID_BASE {
        return Close;
    }
    if let Some((device_index, action)) = settings::decode_menu_id(id) {
        return match action {
            DeviceAction::CardOpen(_) | DeviceAction::CardDismiss(_) | DeviceAction::SaveProfile(_)
            | DeviceAction::ToggleCardChart | DeviceAction::ToggleCardTime | DeviceAction::ToggleGlow
            | DeviceAction::ToggleRedIcon | DeviceAction::ToggleRiseCharging | DeviceAction::ToggleDpi | DeviceAction::IconColor(_)
            | DeviceAction::Threshold(_) | DeviceAction::Buds(_) | DeviceAction::ToggleShown
            | DeviceAction::ToggleSameNamePrompt | DeviceAction::ResetIcon | DeviceAction::ResetCardBackground
            | DeviceAction::CardBgDim(_) | DeviceAction::CardDelay(_) => Update,
            DeviceAction::ToggleBatteryOnly
                if devices.get(device_index).is_some_and(|d| settings::battery_only(SETTINGS_KEY, &d.key)) => Update,
            DeviceAction::ToggleKeep | DeviceAction::ResetName => Restore,
            _ => Close,
        };
    }
    match id {
        ID_AUTO_UPDATE if auto_update() => Update,
        ID_SILENT_UPDATE if silent_install() => Update,
        ID_BACKGROUND | ID_COMPACT | ID_SHOW_EMPTY | ID_INPUT_METHOD | ID_LOCK_ORDER | ID_CHARGE_ANIM
        | ID_RING | ID_CONNECTION_ICONS | ID_LEVEL_COLORS | ID_GREY_CARD | ID_SHOW_BAR | ID_SHOW_PERCENT
        | ID_CAPTIONS | ID_TEXT_BOLD | ID_HIDE_SIGN | ID_AUTOSTART | ID_ON_CHANGE | ID_PAUSE_IN_GAMES | ID_TRY_UNKNOWN | ID_MOUSE_DPI
        | ID_SOUND_TOGGLE | ID_NOTIFY_FULL | ID_SOUND_TEST | ID_BEDTIME | ID_BEDTIME_TEST | ID_BEDTIME_NOT_GAMES | ID_BEDTIME_NOT_VIDEOS | ID_UNLINK_ALL | ID_SOUND_RESET => Update,
        id if (ID_TEXT_SIZE_FIRST..ID_TEXT_SIZE_FIRST + TEXT_SIZES.len()).contains(&id)
            || (ID_INTERVAL_BASE..ID_INTERVAL_BASE + INTERVALS.len()).contains(&id)
            || (ID_KEEP_LEVEL_BASE..ID_KEEP_LEVEL_BASE + KEEP_LEVEL_HOURS.len()).contains(&id)
            || (ID_IDLE_PADS_FIRST..ID_IDLE_PADS_FIRST + batteryhub::idle_pads::CHOICES.len()).contains(&id)
            || (ID_BEDTIME_BELOW_FIRST..ID_BEDTIME_BELOW_FIRST + BEDTIME_BELOW.len()).contains(&id)
            || (ID_LINK_FIRST..ID_LINK_END).contains(&id)
            || (ID_BEDTIME_FROM_FIRST..ID_BEDTIME_FROM_FIRST + BEDTIME_FROM.len()).contains(&id) => Update,
        ID_MIRRORING | ID_PS_BLUETOOTH
        | ID_POSITION_LEFT | ID_POSITION_RIGHT
        | ID_HEIGHT_UP | ID_HEIGHT_DOWN | ID_LANG_AUTO => Restore,
        id if (ID_HEIGHT_FIRST..ID_HEIGHT_FIRST + HEIGHT_OFFSETS.len()).contains(&id)
            || (ID_POSITION_FIRST..ID_POSITION_FIRST + POSITION_OFFSETS.len()).contains(&id)
            || (ID_LANG_FIRST..=ID_LANG_LAST).contains(&id) => Restore,
        _ => Close,
    }
}

struct MenuEntries {
    target: HWND,
    look: Look,
    mirroring: bool,
    offset: u32,
    offset_y: i32,
    others: Vec<(String, String)>,
    languages: Vec<(String, String)>,
    default_previews: Vec<Option<settings::NewDeviceDefaults>>,
}

unsafe fn show_menu(from: Option<HWND>) {
    // A menu keeps its owner in place across settings changes and restoration.
    if float::menu_up() {
        if let Some(f) = from {
            menu_later(f);
        }
        return;
    }
    let Some(guard) = MenuGuard::enter() else {
        if let Some(f) = from {
            menu_later(f);
        }
        return;
    };
    let mut guard = Some(guard);
    let mut bookmark = None;
    let mut origin = POINT::default();
    let _ = unsafe { GetCursorPos(&mut origin) };
    loop {
        bookmark = unsafe { show_menu_once(from, &mut guard, origin, bookmark, None) };
        if bookmark.is_none() {
            break;
        }
    }
    drop(guard);
    menu_wanted_now();
}

unsafe fn show_menu_once(
    from: Option<HWND>,
    guard: &mut Option<MenuGuard>,
    origin: POINT,
    bookmark: Option<menu_session::Bookmark>,
    panel: Option<(HWND, u32)>,
) -> Option<menu_session::Bookmark> {
    unsafe {
        use std::rc::Rc;

        let (main, taskbar, devices) = with_app(|a| {
            if panel.is_none() { a.hide_tip(); }
            a.menu_on = from.filter(|h| a.view(*h).is_some()).unwrap_or(a.strip);
            // The devices, then the add-ons' readings.
            let bar = a.bar_of(a.menu_on);
            // An add-on's own device has its add-on submenu below, not one here.
            let mut devices: Vec<DeviceStatus> = a.connected().into_iter().filter(|d| !d.key.starts_with("addon:")).collect();
            let mut readings: Vec<DeviceStatus> = a.readings().into_iter().filter(DeviceStatus::is_system).collect();
            // A widget an add-on draws itself (a player) has no reading: it is listed too, with a dash.
            let drawn_only: Vec<DeviceStatus> = a.readings().into_iter().filter(|d| d.kind == DeviceKind::Speaker && !readings.iter().any(|r| r.key == d.key)).collect();
            readings.extend(drawn_only.into_iter().map(|d| DeviceStatus { kind: DeviceKind::Reading, level_text: "\u{2014}".into(), ..d }));
            devices.extend(sensor_rows(readings, &a.sensor_layout(bar).order));
            let movable: Vec<_> = devices.iter().map(|d| (d.key.clone(), a.can_move(d))).map(|(k, (b, o))| (k, b, o)).collect();
            *settings::MOVABLE.lock().unwrap_or_else(|e| e.into_inner()) = movable;
            (a.main, a.taskbar, devices)
        })
        .unwrap_or_default();
        // Known connections that are off now: they can be joined too (#818).
        let off: Vec<DeviceStatus> = with_app(|a| {
            a.dashboard_devices().into_iter().map(|d| d.0).filter(|d| !d.connected && !a.devices.contains_key(&d.key)).collect()
        })
        .unwrap_or_default();
        let devices = Rc::new(devices);
        let off = Rc::new(off);
        let menu_devices = Rc::clone(&devices);
        let menu_off = Rc::clone(&off);
        let populate = Rc::new(move |menu: HMENU, icons: &mut ui::MenuIcons| {
            let devices = menu_devices.as_slice();
            let off = menu_off.as_slice();
            let (renamed, hidden, vertical) = with_app(|a| {
                let renamed = a.names.keys().cloned().collect();
                let hidden = a.look_for_bar(a.bar_of(a.menu_on)).hidden;
                (renamed, hidden, a.vertical)
            }).unwrap_or_default();
            ui::MenuIcons::check_or_icon(menu);
            // On a loose widget: its own rows first (lock, split, return, copy...).
            float::append_group_items(menu, icons);
            // The dashboard at once (it opens on the first device; the others are a click away).
            let _ = AppendMenuW(menu, MF_STRING, ID_DASHBOARD, &windows::core::HSTRING::from(tr("Dashboard...")));
            icons.set(menu, ID_DASHBOARD as u32, false, ui::glyph::DASHBOARD);
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
            // One submenu per device: dashboard, history, statistics, rename and its warnings.
            let default_previews = settings::append_device_menus(menu, devices, off, SETTINGS_KEY, &renamed, &hidden, vertical, icons);
            if !devices.is_empty() {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
            }
            // A section for every add-on that has something to do from here.
            let mut sections = false;
            // BatteryHub makes every add-on's submenu: what the add-on offers, then, always last,
            // "Add-on settings".
            for (index, (id, name)) in addon_menu_list().into_iter().enumerate() {
                use batteryhub::addons;
                let Ok(sub) = CreatePopupMenu() else { continue };
                let mut offered = false;
                for (n, a) in addons::actions().iter().enumerate().filter(|a| a.1.addon == id) {
                    let _ = AppendMenuW(sub, MF_STRING, ID_ADDON_ACTION + n, &windows::core::HSTRING::from(tr(&a.name)));
                    offered = true;
                }
                // What can be changed from here, as the add-on's manifest lists it: BatteryHub makes the items.
                let manifest = addons::widget::manifest(&id);
                for (k, set) in manifest.iter().flat_map(|m| m.settings.iter()).enumerate().filter(|(k, s)| *k < 16 && s.kind != "choose") {
                    let (text, on) = match set.kind.as_str() {
                        "toggle" => (tr(&set.name), addons::option(&id, &set.key, set.default != 0)),
                        "cycle" => (format!("{}: {}", tr(&set.name), set.shown(addons::setting(&id, &set.key, set.default))), false),
                        _ => (format!("{}: {}", tr(&set.name), ["Off", "Ctrl", "Shift", "Alt"][addons::scroll_choice(&id, &set.key, set.default) as usize]), false),
                    };
                    let _ = AppendMenuW(sub, MF_STRING | if on { MF_CHECKED } else { MF_UNCHECKED }, ID_ADDON_OPTION + index * 16 + k, &windows::core::HSTRING::from(text));
                    offered = true;
                }
                if offered {
                    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                }
                let _ = AppendMenuW(sub, MF_STRING, ID_ADDON_SETTINGS + index, &windows::core::HSTRING::from(tr("Add-on settings")));
                if !sections {
                    sections = true;
                    let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, &windows::core::HSTRING::from(tr("Add-ons")));
                }
                let n = GetMenuItemCount(Some(menu));
                let _ = AppendMenuW(menu, MF_STRING | MF_POPUP, sub.0 as usize, &windows::core::HSTRING::from(name));
                let glyph = addons::about(&id).and_then(|a| a.0.chars().next()).unwrap_or(ui::glyph::SETTINGS);
                icons.set(menu, n as u32, true, glyph);
            }
            if sections {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
            }
            let _ = AppendMenuW(menu, MF_STRING, ID_REFRESH_DEVICES, &windows::core::HSTRING::from(tr("Refresh devices")));
            icons.set(menu, ID_REFRESH_DEVICES as u32, false, ui::glyph::SYNC);
            let _ = AppendMenuW(menu, MF_STRING, ID_REFRESH_LEVELS, &windows::core::HSTRING::from(tr("Refresh battery levels")));
            icons.set(menu, ID_REFRESH_LEVELS as u32, false, ui::glyph::REFRESH);
            let _ = AppendMenuW(menu, MF_STRING, ID_REFRESH_WIDGETS, &windows::core::HSTRING::from(tr("Refresh widgets")));
            icons.set(menu, ID_REFRESH_WIDGETS as u32, false, ui::glyph::REFRESH);
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
            let check = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
            // Look of the widget: plate behind it, position, and which monitors show it.
            let (choice, icons_mode, hide_empty, vertical_bar, look, voice_enabled, text_size, text_bold) =
                with_app(|a| (a.choice.clone(), a.icons_mode, a.hide_empty, a.vertical, a.look_for_bar(a.bar_of(a.menu_on)), a.voice_enabled, a.text_size, a.text_bold)).unwrap_or_default();
            let (background, compact) = (look.background, look.compact);
            let hide_sign = with_app(|a| a.hide_sign).unwrap_or(false);
            // The settings of the widget the menu was opened on (its own with "Mirror other widgets" off).
            let (target, lay, mirroring, lock_order) =
                with_app(|a| (a.menu_on, a.layout_of(a.menu_on), a.mirroring, a.lock_order)).unwrap_or_default();
            let (offset, offset_y, align_left) = (lay.offset, lay.offset_y, lay.side != SIDE_RIGHT);
            let others: Vec<(String, String)> =
                secondary_taskbars().into_iter().take(ID_MONITOR_GONE - ID_MONITOR_FIRST).map(|b| (monitor_id(b), monitor_label(b))).collect();
            let languages = batteryhub::i18n::available();
            // Widget: how and where the strip looks (#520).
            if panel.is_some() && let Ok(widget) = CreatePopupMenu() {
                ui::MenuIcons::check_or_icon(widget);
                let _ = AppendMenuW(
                    widget,
                    MF_STRING | check(!hide_empty),
                    ID_SHOW_EMPTY,
                    &windows::core::HSTRING::from(tr("Show the icon when no device is connected")),
                );
                icons.set(widget, ID_SHOW_EMPTY as u32, false, ui::glyph::NO_BATTERY);
                let show_input_method = with_app(|a| a.show_input_method).unwrap_or(false);
                let _ = AppendMenuW(
                    widget,
                    MF_STRING | check(show_input_method),
                    ID_INPUT_METHOD,
                    &windows::core::HSTRING::from(tr("Show input method status")),
                );
                icons.set(widget, ID_INPUT_METHOD as u32, false, DeviceKind::InputMethod.glyph());
                let _ = AppendMenuW(
                    widget,
                    MF_STRING | check(WIDGET_ANIMATIONS.load(std::sync::atomic::Ordering::Relaxed)),
                    ID_WIDGET_ANIMATIONS,
                    &windows::core::HSTRING::from(tr("Animate the widgets")),
                );
                icons.set(widget, ID_WIDGET_ANIMATIONS as u32, false, ui::glyph::SETTINGS);
                let _ = AppendMenuW(
                    widget,
                    MF_STRING | check(FREE_WITH_CTRL.load(std::sync::atomic::Ordering::Relaxed)),
                    ID_FREE_WITH_CTRL,
                    &windows::core::HSTRING::from(tr("Hold Ctrl to move a widget freely, without snapping")),
                );
                icons.set(widget, ID_FREE_WITH_CTRL as u32, false, ui::glyph::SETTINGS);
                let _ = AppendMenuW(
                    widget,
                    MF_STRING,
                    ID_BACKGROUND_FPS,
                    &windows::core::HSTRING::from(batteryhub::i18n::trf("Animation speed without focus: {n} FPS (click to change)", &[("n", &BACKGROUND_FPS.load(std::sync::atomic::Ordering::Relaxed).to_string())])),
                );
                icons.set(widget, ID_BACKGROUND_FPS as u32, false, ui::glyph::SETTINGS);
                let _ = AppendMenuW(
                    widget,
                    MF_STRING | check(icons_mode),
                    ID_ICONS_MODE,
                    &windows::core::HSTRING::from(tr("Show as notification-area icons (Windows arranges them)")),
                );
                icons.set(widget, ID_ICONS_MODE as u32, false, ui::glyph::TRAY);
                let _ = AppendMenuW(
                    widget,
                    MF_STRING | check(background),
                    ID_BACKGROUND,
                    &windows::core::HSTRING::from(tr("Background behind taskbar text (for translucent taskbars)")),
                );
                icons.set(widget, ID_BACKGROUND as u32, false, ui::glyph::PICTURE);
                let grey_card = batteryhub::util::reg_get_dword(SETTINGS_KEY, "GreyCard").unwrap_or(0) != 0;
                let _ = AppendMenuW(
                    widget,
                    MF_STRING | check(grey_card),
                    ID_GREY_CARD,
                    &windows::core::HSTRING::from(tr("Grey hover card (instead of the taskbar's colour)")),
                );
                icons.set(widget, ID_GREY_CARD as u32, false, ui::glyph::PICTURE);
                // Widget position: next to the clock or next to the taskbar icons (horizontal taskbars).
                if let Ok(sub) = CreatePopupMenu() {
                    let _ = AppendMenuW(sub, MF_STRING, ID_SIDE_RIGHT, &windows::core::HSTRING::from(side_name("Right")));
                    let left_ok = if vertical_bar { MF_GRAYED } else { MF_ENABLED };
                    let _ = AppendMenuW(sub, MF_STRING | left_ok, ID_SIDE_ICONS, &windows::core::HSTRING::from(tr("Next to the icons")));
                    let _ = AppendMenuW(sub, MF_STRING | left_ok, ID_SIDE_LEFT, &windows::core::HSTRING::from(side_name("Left")));
                    // Right before the taskbar icons: only when they are centred.
                    let before_ok = if vertical_bar || !taskbar_centred() { MF_GRAYED } else { MF_ENABLED };
                    let _ = AppendMenuW(sub, MF_STRING | before_ok, ID_SIDE_BEFORE, &windows::core::HSTRING::from(tr("Before the icons")));
                    let on = match side_of(&lay) {
                        _ if vertical_bar => Some(ID_SIDE_RIGHT),
                        SIDE_LEFT => Some(ID_SIDE_LEFT),
                        SIDE_ICONS => Some(ID_SIDE_ICONS),
                        SIDE_BEFORE => Some(ID_SIDE_BEFORE),
                        SIDE_FREE => None,
                        _ => Some(ID_SIDE_RIGHT),
                    };
                    match on {
                        Some(on) => {
                            let _ = CheckMenuRadioItem(sub, ID_SIDE_RIGHT as u32, ID_SIDE_BEFORE as u32, on as u32, MF_BYCOMMAND.0);
                        }
                        None => {
                            // Put somewhere with the mouse ("Position on the taskbar > Change position").
                            let _ = AppendMenuW(sub, MF_STRING | MF_GRAYED | MF_CHECKED, 0, &windows::core::HSTRING::from(tr("Where you moved it")));
                        }
                    }
                    let n = GetMenuItemCount(Some(widget));
                    let _ = AppendMenuW(widget, MF_STRING | MF_POPUP, sub.0 as usize, &windows::core::HSTRING::from(tr("Widget position")));
                    icons.set(widget, n as u32, true, ui::glyph::SETTINGS);
                }
                let compact_usable = !look.ring && !look.show_bar && !look.percent_off && !vertical_bar;
                let _ = AppendMenuW(
                    widget,
                    MF_STRING | check(compact) | if compact_usable { MF_ENABLED } else { MF_GRAYED },
                    ID_COMPACT,
                    &windows::core::HSTRING::from(tr("Icons above percentages (narrower)")),
                );
                icons.set(widget, ID_COMPACT as u32, false, ui::glyph::SHRINK);
                if let Ok(sub) = CreatePopupMenu() {
                    let mut checked = ID_POSITION_CUSTOM;
                    for (i, px) in POSITION_OFFSETS.iter().enumerate() {
                        let label = if *px == 0 { tr("Next to the notification area") } else { trf("{px} px to the left", &[("px", &px.to_string())]) };
                        let grey = if align_left && !vertical_bar { MF_GRAYED } else { MF_ENABLED };
                        let _ = AppendMenuW(sub, MF_STRING | grey, ID_POSITION_FIRST + i, &windows::core::HSTRING::from(label));
                        if *px == offset {
                            checked = ID_POSITION_FIRST + i;
                        }
                    }
                    if checked == ID_POSITION_CUSTOM {
                        // Set with the 10 px steps (or by hand in the registry, TaskbarOffset).
                        let label = trf("Custom: {px} px to the left", &[("px", &offset.to_string())]);
                        let _ = AppendMenuW(sub, MF_STRING | MF_GRAYED, ID_POSITION_CUSTOM, &windows::core::HSTRING::from(label));
                    }
                    let _ = CheckMenuRadioItem(sub, ID_POSITION_FIRST as u32, ID_POSITION_CUSTOM as u32, checked as u32, MF_BYCOMMAND.0);
                    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                    let step = |on: bool| if on && !(align_left && !vertical_bar) { MF_STRING } else { MF_STRING | MF_GRAYED };
                    let _ = AppendMenuW(sub, step(offset < POSITION_MAX), ID_POSITION_LEFT, &windows::core::HSTRING::from(tr("Move 10 px left")));
                    icons.set(sub, ID_POSITION_LEFT as u32, false, ui::glyph::LEFT);
                    let _ = AppendMenuW(sub, step(offset > 0), ID_POSITION_RIGHT, &windows::core::HSTRING::from(tr("Move 10 px right")));
                    icons.set(sub, ID_POSITION_RIGHT as u32, false, ui::glyph::RIGHT);
                    // Anywhere along the taskbar: the widget follows the mouse, a click puts it down.
                    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                    let _ = AppendMenuW(
                        sub,
                        MF_STRING | if vertical_bar { MF_GRAYED } else { MF_ENABLED },
                        ID_POSITION_MOVE,
                        &windows::core::HSTRING::from(tr("Change position (move it, then click)")),
                    );
                    icons.set(sub, ID_POSITION_MOVE as u32, false, ui::glyph::SETTINGS);
                    let n = GetMenuItemCount(Some(widget));
                    let _ = AppendMenuW(widget, MF_STRING | MF_POPUP, sub.0 as usize, &windows::core::HSTRING::from(tr("Position on the taskbar")));
                    icons.set(widget, n as u32, true, '\u{E8AB}');
                }
                if let Ok(sub) = CreatePopupMenu() {
                    let mut checked = ID_HEIGHT_CUSTOM;
                    for (i, px) in HEIGHT_OFFSETS.iter().enumerate() {
                        let label = match *px {
                            0 => tr("Centred"),
                            p if p < 0 => trf("{px} px up", &[("px", &(-p).to_string())]),
                            p => trf("{px} px down", &[("px", &p.to_string())]),
                        };
                        let _ = AppendMenuW(sub, MF_STRING, ID_HEIGHT_FIRST + i, &windows::core::HSTRING::from(label));
                        if *px == offset_y {
                            checked = ID_HEIGHT_FIRST + i;
                        }
                    }
                    if checked == ID_HEIGHT_CUSTOM {
                        let label = if offset_y < 0 {
                            trf("Custom: {px} px up", &[("px", &(-offset_y).to_string())])
                        } else {
                            trf("Custom: {px} px down", &[("px", &offset_y.to_string())])
                        };
                        let _ = AppendMenuW(sub, MF_STRING | MF_GRAYED, ID_HEIGHT_CUSTOM, &windows::core::HSTRING::from(label));
                    }
                    let _ = CheckMenuRadioItem(sub, ID_HEIGHT_FIRST as u32, ID_HEIGHT_CUSTOM as u32, checked as u32, MF_BYCOMMAND.0);
                    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                    let step = |on: bool| if on { MF_STRING } else { MF_STRING | MF_GRAYED };
                    let _ = AppendMenuW(sub, step(offset_y > -HEIGHT_MAX), ID_HEIGHT_UP, &windows::core::HSTRING::from(tr("Move 10 px up")));
                    icons.set(sub, ID_HEIGHT_UP as u32, false, ui::glyph::UP);
                    let _ = AppendMenuW(sub, step(offset_y < HEIGHT_MAX), ID_HEIGHT_DOWN, &windows::core::HSTRING::from(tr("Move 10 px down")));
                    icons.set(sub, ID_HEIGHT_DOWN as u32, false, ui::glyph::DOWN);
                    let n = GetMenuItemCount(Some(widget));
                    let _ = AppendMenuW(widget, MF_STRING | MF_POPUP, sub.0 as usize, &windows::core::HSTRING::from(tr("Height on the taskbar")));
                    icons.set(widget, n as u32, true, '\u{E8CB}');
                }
                // With more than one monitor: all of them, the main one only, or one other monitor only.
                if !others.is_empty()
                    && let Ok(sub) = CreatePopupMenu()
                {
                    let _ = AppendMenuW(sub, MF_STRING, ID_MONITOR_ALL, &windows::core::HSTRING::from(tr("All monitors")));
                    let _ = AppendMenuW(sub, MF_STRING, ID_MONITOR_MAIN, &windows::core::HSTRING::from(tr("Main monitor only")));
                    let ids: Vec<String> = others.iter().map(|o| o.0.clone()).collect();
                    let checked = match choice.as_str() {
                        "all" => ID_MONITOR_ALL,
                        "main" => ID_MONITOR_MAIN,
                        id => match find_monitor(&monitor_id(taskbar), &ids, id) {
                            Some(SelectedMonitor::Main) => ID_MONITOR_MAIN,
                            Some(SelectedMonitor::Other(i)) => ID_MONITOR_FIRST + i,
                            None => ID_MONITOR_GONE,
                        },
                    };
                    for (i, (_, label)) in others.iter().enumerate() {
                        let _ = AppendMenuW(sub, MF_STRING, ID_MONITOR_FIRST + i, &windows::core::HSTRING::from(trf("{monitor} only", &[("monitor", label)])));
                    }
                    if checked == ID_MONITOR_GONE {
                        let _ = AppendMenuW(
                            sub,
                            MF_STRING | MF_GRAYED,
                            ID_MONITOR_GONE,
                            &windows::core::HSTRING::from(tr("Chosen monitor (not connected, shown on main)")),
                        );
                    }
                    let _ = CheckMenuRadioItem(sub, ID_MONITOR_ALL as u32, ID_MONITOR_GONE as u32, checked as u32, MF_BYCOMMAND.0);
                    let n = GetMenuItemCount(Some(widget));
                    let _ = AppendMenuW(widget, MF_STRING | MF_POPUP, sub.0 as usize, &windows::core::HSTRING::from(tr("Show widget on")));
                    icons.set(widget, n as u32, true, ui::glyph::MONITOR);
                    let _ = AppendMenuW(widget, MF_STRING | check(mirroring), ID_MIRRORING, &windows::core::HSTRING::from(tr("Mirror other widgets")));
                    icons.set(widget, ID_MIRRORING as u32, false, ui::glyph::COPY);
                    let _ = AppendMenuW(widget, MF_STRING | check(float::devices_everywhere()), ID_FLOAT_MONITORS, &windows::core::HSTRING::from(tr(float::EVERYWHERE_LABEL)));
                    icons.set(widget, ID_FLOAT_MONITORS as u32, false, ui::glyph::MONITOR);
                }
                let _ = AppendMenuW(widget, MF_STRING | check(lock_order), ID_LOCK_ORDER, &windows::core::HSTRING::from(tr("Lock device positions")));
                let _ = AppendMenuW(widget, MF_STRING | check(float::hide_in_fullscreen()), ID_FLOAT_FULLSCREEN, &windows::core::HSTRING::from(tr(float::FULLSCREEN_LABEL)));
                icons.set(widget, ID_FLOAT_FULLSCREEN as u32, false, '\u{E740}');
                icons.set(widget, ID_LOCK_ORDER as u32, false, ui::glyph::LOCK);
                if let Ok(sub) = CreatePopupMenu() {
                    ui::MenuIcons::check_or_icon(sub);
                    let ticked = linked();
                    for (n, (slot, name)) in link_names().iter().enumerate() {
                        let _ = AppendMenuW(sub, MF_STRING | check(ticked.iter().any(|t| t == slot)), ID_LINK_FIRST + n, &windows::core::HSTRING::from(name));
                    }
                    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                    let grey = if ticked.is_empty() { MF_GRAYED } else { MF_ENABLED };
                    let _ = AppendMenuW(sub, MF_STRING | grey, ID_UNLINK_ALL, &windows::core::HSTRING::from(tr("Untick all")));
                    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                    let _ = AppendMenuW(sub, MF_STRING | MF_GRAYED, 0, &windows::core::HSTRING::from(tr("Move the ticked ones to:")));
                    for (n, (side, label)) in MOVE_TICKED.iter().enumerate() {
                        // As in "Position": only on a horizontal taskbar, "before" with centred icons.
                        let ok = !ticked.is_empty() && !vertical_bar && (*side != Some(SIDE_BEFORE) || taskbar_centred());
                        let _ = AppendMenuW(sub, MF_STRING | if ok { MF_ENABLED } else { MF_GRAYED }, ID_MOVE_TICKED_FIRST + n, &windows::core::HSTRING::from(side_name(label)));
                    }
                    let n = GetMenuItemCount(Some(widget));
                    let _ = AppendMenuW(widget, MF_STRING | MF_POPUP, sub.0 as usize, &windows::core::HSTRING::from(tr("Move several at once")));
                    icons.set(widget, n as u32, true, ui::glyph::SYNC);
                }
                icons.set(widget, ID_LOCK_ORDER as u32, false, ui::glyph::LOCK);
                let _ = AppendMenuW(widget, MF_STRING, ID_RESET_POSITIONS, &windows::core::HSTRING::from(tr("Reset widget positions")));
                icons.set(widget, ID_RESET_POSITIONS as u32, false, ui::glyph::RESET);
                let (charge_anim, ring, connection_icons, show_bar, show_percent) = (look.charge_anim, look.ring, look.badges, look.show_bar, look.percent());
                let _ = AppendMenuW(widget, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                let _ = AppendMenuW(widget, MF_STRING | check(ring), ID_RING, &windows::core::HSTRING::from(tr("Ring style (icon inside a ring filled to the level)")));
                icons.set(widget, ID_RING as u32, false, ui::glyph::RING);
                let _ = AppendMenuW(widget, MF_STRING | check(show_bar), ID_SHOW_BAR, &windows::core::HSTRING::from(tr("Show battery bar")));
                icons.set(widget, ID_SHOW_BAR as u32, false, ui::glyph::STATISTICS);
                let _ = AppendMenuW(widget, MF_STRING | check(show_percent), ID_SHOW_PERCENT, &windows::core::HSTRING::from(tr("Show battery percentage")));
                icons.set(widget, ID_SHOW_PERCENT as u32, false, ui::glyph::VIEW);
                if let Ok(sub) = CreatePopupMenu() {
                    ui::MenuIcons::check_or_icon(sub);
                    let mut checked = None;
                    for (idx, (sz, label)) in TEXT_SIZES.iter().enumerate() {
                        let id = ID_TEXT_SIZE_FIRST + idx;
                        let _ = AppendMenuW(sub, MF_STRING, id, &windows::core::HSTRING::from(tr(label)));
                        if *sz == if text_size == 0 { TEXT_SIZE_DEFAULT } else { text_size } {
                            checked = Some(id as u32);
                        }
                    }
                    if let Some(id) = checked {
                        let _ = CheckMenuRadioItem(sub, ID_TEXT_SIZE_FIRST as u32, (ID_TEXT_SIZE_FIRST + TEXT_SIZES.len() - 1) as u32, id, MF_BYCOMMAND.0);
                    }
                    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                    let _ = AppendMenuW(sub, MF_STRING | check(text_bold), ID_TEXT_BOLD, &windows::core::HSTRING::from(tr("Bold percentage text")));
                    icons.set(sub, ID_TEXT_BOLD as u32, false, '\u{E8DD}');
                    let _ = AppendMenuW(sub, MF_STRING | check(hide_sign), ID_HIDE_SIGN, &windows::core::HSTRING::from(tr("Hide the % sign")));
                    let n = GetMenuItemCount(Some(widget));
                    let _ = AppendMenuW(widget, MF_STRING | MF_POPUP, sub.0 as usize, &windows::core::HSTRING::from(tr("Percentage text size")));
                    icons.set(widget, n as u32, true, ui::glyph::SETTINGS);
                }
                let _ = AppendMenuW(widget, MF_STRING | check(charge_anim), ID_CHARGE_ANIM, &windows::core::HSTRING::from(tr("Charging animation")));
                icons.set(widget, ID_CHARGE_ANIM as u32, false, ui::glyph::BOLT);
                let _ = AppendMenuW(widget, MF_STRING | check(look.level_colors), ID_LEVEL_COLORS, &windows::core::HSTRING::from(tr("Colour by level (green, yellow, red)")));
                icons.set(widget, ID_LEVEL_COLORS as u32, false, ui::glyph::COLOR);
                let _ = AppendMenuW(widget, MF_STRING | check(connection_icons), ID_CONNECTION_ICONS, &windows::core::HSTRING::from(tr("Show connection icons")));
                icons.set(widget, ID_CONNECTION_ICONS as u32, false, ui::glyph::WIFI);
                let captions = with_app(|a| !a.captions_off).unwrap_or(true);
                let _ = AppendMenuW(widget, MF_STRING | check(captions), ID_CAPTIONS, &windows::core::HSTRING::from(tr("Captions for devices of the same kind")));
                icons.set(widget, ID_CAPTIONS as u32, false, '\u{E8A1}');
                let n = GetMenuItemCount(Some(menu));
                let _ = AppendMenuW(menu, MF_STRING | MF_POPUP, widget.0 as usize, &windows::core::HSTRING::from(tr("Widget")));
                icons.set(menu, n as u32, true, ui::glyph::VIEW);
            }
            // Settings: reading, language, autostart and updates.
            if panel.is_some() && let Ok(settings_menu) = CreatePopupMenu() {
                ui::MenuIcons::check_or_icon(settings_menu);
                // How often the battery levels are read, and whether a device change triggers a read.
                if let Ok(sub) = CreatePopupMenu() {
                    let current = refresh_minutes();
                    for (j, (m, label)) in INTERVALS.iter().enumerate() {
                        let check = if *m == current { MF_CHECKED } else { MF_UNCHECKED };
                        let _ = AppendMenuW(sub, MF_STRING | check, ID_INTERVAL_BASE + j, &windows::core::HSTRING::from(tr(label)));
                    }
                    let n = GetMenuItemCount(Some(settings_menu));
                    let _ = AppendMenuW(settings_menu, MF_STRING | MF_POPUP, sub.0 as usize, &windows::core::HSTRING::from(tr("Refresh battery every")));
                    icons.set(settings_menu, n as u32, true, ui::glyph::HISTORY);
                }
                if let Ok(sub) = CreatePopupMenu() {
                    let current = keep_level_hours();
                    for (j, (hours, label)) in KEEP_LEVEL_HOURS.iter().enumerate() {
                        let check = if *hours == current { MF_CHECKED } else { MF_UNCHECKED };
                        let _ = AppendMenuW(sub, MF_STRING | check, ID_KEEP_LEVEL_BASE + j, &windows::core::HSTRING::from(tr(label)));
                    }
                    let n = GetMenuItemCount(Some(settings_menu));
                    let _ = AppendMenuW(settings_menu, MF_STRING | MF_POPUP, sub.0 as usize, &windows::core::HSTRING::from(tr("Keep last level for")));
                    icons.set(settings_menu, n as u32, true, ui::glyph::HISTORY);
                }
                let on_change = if refresh_on_change() { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(settings_menu, MF_STRING | on_change, ID_ON_CHANGE, &windows::core::HSTRING::from(tr("Refresh when a device connects or disconnects")));
                icons.set(settings_menu, ID_ON_CHANGE as u32, false, ui::glyph::USB);
                let _ = AppendMenuW(settings_menu, MF_STRING | check(pause_in_games()), ID_PAUSE_IN_GAMES, &windows::core::HSTRING::from(tr("Pause battery reads while a game is full screen")));
                icons.set(settings_menu, ID_PAUSE_IN_GAMES as u32, false, ui::glyph::SILENT);
                let _ = AppendMenuW(settings_menu, MF_STRING | check(batteryhub::drivers::razer::dpi_shown()), ID_MOUSE_DPI, &windows::core::HSTRING::from(tr("Mouse DPI on the hover card (Razer, Logitech)")));
                icons.set(settings_menu, ID_MOUSE_DPI as u32, false, ui::glyph::TOUCH);
                let _ = AppendMenuW(
                    settings_menu,
                    MF_STRING | check(ps_bluetooth()),
                    ID_PS_BLUETOOTH,
                    &windows::core::HSTRING::from(tr("PlayStation battery over Bluetooth (some games then ignore the controller)")),
                );
                icons.set(settings_menu, ID_PS_BLUETOOTH as u32, false, ui::glyph::WIFI);
                let _ = AppendMenuW(settings_menu, MF_STRING | check(batteryhub::drivers::autodetect::enabled()), ID_TRY_UNKNOWN, &windows::core::HSTRING::from(tr("Try to read unknown devices (experimental)")));
                icons.set(settings_menu, ID_TRY_UNKNOWN as u32, false, ui::glyph::USB);
                if let Ok(sub) = CreatePopupMenu() {
                    let chosen = idle_pad_minutes();
                    for (n, minutes) in batteryhub::idle_pads::CHOICES.into_iter().enumerate() {
                        let label = match minutes {
                            0 => tr("Never"),
                            10 => tr("10 minutes"),
                            30 => tr("30 minutes"),
                            60 => tr("1 hour"),
                            _ => tr("15 minutes"),
                        };
                        let _ = AppendMenuW(sub, MF_STRING | check(minutes == chosen), ID_IDLE_PADS_FIRST + n, &windows::core::HSTRING::from(label));
                    }
                    let _ = AppendMenuW(settings_menu, MF_STRING | MF_POPUP, sub.0 as usize, &windows::core::HSTRING::from(tr("Disconnect idle Bluetooth controllers")));
                }
                let notify_full = with_app(|a| a.notify_full).unwrap_or_default();
                let _ = AppendMenuW(settings_menu, MF_STRING | check(notify_full), ID_NOTIFY_FULL, &windows::core::HSTRING::from(tr("Notify when fully charged")));
                if let Ok(sub) = CreatePopupMenu() {
                    ui::MenuIcons::check_or_icon(sub);
                    let _ = AppendMenuW(sub, MF_STRING | check(bedtime_on()), ID_BEDTIME, &windows::core::HSTRING::from(tr("Remind me to charge")));
                    let _ = AppendMenuW(sub, MF_STRING | check(bedtime_quiet("BedtimeNotInGames")), ID_BEDTIME_NOT_GAMES, &windows::core::HSTRING::from(tr("Not while playing")));
                    let _ = AppendMenuW(sub, MF_STRING | check(bedtime_quiet("BedtimeNotInVideos")), ID_BEDTIME_NOT_VIDEOS, &windows::core::HSTRING::from(tr("Not while watching a video")));
                    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                    for (title, choices, chosen, first, unit) in [
                        (tr("When below"), &BEDTIME_BELOW[..], bedtime_below(), ID_BEDTIME_BELOW_FIRST, "%"),
                        (tr("From this hour"), &BEDTIME_FROM[..], bedtime_from(), ID_BEDTIME_FROM_FIRST, ":00"),
                    ] {
                        if let Ok(values) = CreatePopupMenu() {
                            for (n, &value) in choices.iter().enumerate() {
                                let _ = AppendMenuW(values, MF_STRING | check(value == chosen), first + n, &windows::core::HSTRING::from(format!("{value}{unit}")));
                            }
                            let _ = AppendMenuW(sub, MF_STRING | MF_POPUP, values.0 as usize, &windows::core::HSTRING::from(title));
                        }
                    }
                    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                    let _ = AppendMenuW(sub, MF_STRING, ID_BEDTIME_TEST, &windows::core::HSTRING::from(tr("Show a test reminder")));
                    icons.set(sub, ID_BEDTIME_TEST as u32, false, ui::glyph::BELL);
                    let n = GetMenuItemCount(Some(settings_menu));
                    let _ = AppendMenuW(settings_menu, MF_STRING | MF_POPUP, sub.0 as usize, &windows::core::HSTRING::from(tr("Evening charging reminder")));
                    icons.set(settings_menu, n as u32, true, ui::glyph::BOLT);
                }
                if let Ok(sub) = CreatePopupMenu() {
                    ui::MenuIcons::check_or_icon(sub);
                    let _ = AppendMenuW(sub, MF_STRING | check(voice_enabled), ID_SOUND_TOGGLE, &windows::core::HSTRING::from(tr("Enable (20% / 10%)")));
                    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                    let data_dir = voice_data_dir();
                    let has_custom = alerts::custom_sound_path(&data_dir).is_file();
                    let current_label = if has_custom {
                        let name = batteryhub::util::reg_get_string(SETTINGS_KEY, "LowBatterySoundName")
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "low-battery.wav".into());
                        trf("Current: {name}", &[("name", &name)])
                    } else {
                        tr("Current: Windows default sound")
                    };
                    let _ = AppendMenuW(sub, MF_STRING | MF_GRAYED, 0, &windows::core::HSTRING::from(current_label));
                    let _ = AppendMenuW(sub, MF_STRING, ID_SOUND_IMPORT, &windows::core::HSTRING::from(tr("Import sound file (.wav)...")));
                    let _ = AppendMenuW(sub, MF_STRING, ID_SOUND_TEST, &windows::core::HSTRING::from(tr("Test sound")));
                    let _ = AppendMenuW(sub, MF_STRING | if has_custom { MF_ENABLED } else { MF_GRAYED }, ID_SOUND_RESET, &windows::core::HSTRING::from(tr("Reset to Windows default")));
                    let n = GetMenuItemCount(Some(settings_menu));
                    let _ = AppendMenuW(settings_menu, MF_STRING | MF_POPUP, sub.0 as usize, &windows::core::HSTRING::from(tr("Low-battery sound")));
                    icons.set(settings_menu, n as u32, true, ui::glyph::BELL);
                }
                let _ = AppendMenuW(settings_menu, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                settings::append_device_profiles(settings_menu, SETTINGS_KEY, icons);
                let _ = AppendMenuW(settings_menu, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                // Language: Windows' language, every built-in and user language, and a new one.
                if let Ok(sub) = CreatePopupMenu() {
                    ui::MenuIcons::check_or_icon(sub);
                    let chosen = language_choice();
                    // Names the language it resolves to: Windows' display language, not its region format.
                    let codes: Vec<String> = languages.iter().map(|(c, _)| c.clone()).collect();
                    let auto = batteryhub::i18n::pick(&batteryhub::i18n::windows_language(), &codes);
                    let auto_name = languages.iter().find(|(c, _)| c.eq_ignore_ascii_case(&auto)).map_or(auto.as_str(), |(_, n)| n.as_str());
                    let auto_label = format!("{} ({auto_name})", tr("Windows language"));
                    let _ = AppendMenuW(sub, MF_STRING | check(chosen.is_empty()), ID_LANG_AUTO, &windows::core::HSTRING::from(auto_label));
                    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                    for (i, (code, name)) in languages.iter().enumerate().take(ID_LANG_LAST - ID_LANG_FIRST + 1) {
                        let on = chosen.eq_ignore_ascii_case(code);
                        let _ = AppendMenuW(sub, MF_STRING | check(on), ID_LANG_FIRST + i, &windows::core::HSTRING::from(name.as_str()));
                    }
                    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                    let _ = AppendMenuW(sub, MF_STRING, ID_LANG_NEW, &windows::core::HSTRING::from(tr("Create your own language...")));
                    icons.set(sub, ID_LANG_NEW as u32, false, ui::glyph::ADD);
                    let _ = AppendMenuW(sub, MF_STRING, ID_LANG_FOLDER, &windows::core::HSTRING::from(tr("Open the languages folder")));
                    icons.set(sub, ID_LANG_FOLDER as u32, false, ui::glyph::FOLDER);
                    let n = GetMenuItemCount(Some(settings_menu));
                    let _ = AppendMenuW(settings_menu, MF_STRING | MF_POPUP, sub.0 as usize, &windows::core::HSTRING::from(tr("Language")));
                    icons.set(settings_menu, n as u32, true, ui::glyph::LANGUAGE);
                }
                let _ = AppendMenuW(settings_menu, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                let _ = AppendMenuW(
                    settings_menu,
                    MF_STRING | check(ui::autostart_enabled(autostart_name())),
                    ID_AUTOSTART,
                    &windows::core::HSTRING::from(if ui::autostart_enabled(autostart_name()) && autostart_blocked() { tr(AUTOSTART_BLOCKED_LABEL) } else { tr("Automatically start with Windows") }),
                );
                icons.set(settings_menu, ID_AUTOSTART as u32, false, ui::glyph::POWER);
                let _ = AppendMenuW(settings_menu, MF_STRING | check(auto_update()), ID_AUTO_UPDATE, &windows::core::HSTRING::from(tr("Automatically check for updates")));
                icons.set(settings_menu, ID_AUTO_UPDATE as u32, false, ui::glyph::SYNC);
                let _ = AppendMenuW(
                    settings_menu,
                    MF_STRING
                        | check(silent_install())
                        | if auto_update() { MF_ENABLED } else { MF_GRAYED },
                    ID_SILENT_UPDATE,
                    &windows::core::HSTRING::from(tr("Install updates silently")),
                );
                icons.set(settings_menu, ID_SILENT_UPDATE as u32, false, ui::glyph::SILENT);
                let n = GetMenuItemCount(Some(menu));
                let _ = AppendMenuW(menu, MF_STRING | MF_POPUP, settings_menu.0 as usize, &windows::core::HSTRING::from(tr("Settings")));
                icons.set(menu, n as u32, true, ui::glyph::SETTINGS);
            }
            if panel.is_none() {
                panel_settings::quick_actions(menu, icons);
                let _ = AppendMenuW(menu, MF_STRING, ID_PREFERENCES, &windows::core::HSTRING::from(tr("Settings")));
                icons.set(menu, ID_PREFERENCES as u32, false, ui::glyph::SETTINGS);
            }
            // Help: updates, other versions, device requests, the project's pages and the latest
            // releases (their pages; loaded in the background).
            if let Ok(sub) = CreatePopupMenu() {
                ui::MenuIcons::check_or_icon(sub);
                let busy = UPDATE_BUSY.load(std::sync::atomic::Ordering::Relaxed);
                let label = if busy { tr("Checking for updates...") } else { tr("Check for updates...") };
                let _ = AppendMenuW(sub, MF_STRING | if busy { MF_GRAYED } else { MF_ENABLED }, ID_CHECK_UPDATES, &windows::core::HSTRING::from(label));
                icons.set(sub, ID_CHECK_UPDATES as u32, false, ui::glyph::DOWNLOAD);
                let _ = AppendMenuW(sub, MF_STRING, ID_VERSIONS, &windows::core::HSTRING::from(tr("Install another version...")));
                icons.set(sub, ID_VERSIONS as u32, false, ui::glyph::HISTORY);
                let _ = AppendMenuW(sub, MF_STRING, ID_REQUEST, &windows::core::HSTRING::from(tr("Request support for a device...")));
                icons.set(sub, ID_REQUEST as u32, false, ui::glyph::MAIL);
                let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                let _ = AppendMenuW(sub, MF_STRING, ID_FEEDBACK, &windows::core::HSTRING::from(tr("Send feedback...")));
                icons.set(sub, ID_FEEDBACK as u32, false, ui::glyph::CHAT);
                let _ = AppendMenuW(sub, MF_STRING, ID_HELP_GITHUB, &windows::core::HSTRING::from(tr("Go to the GitHub page")));
                icons.set(sub, ID_HELP_GITHUB as u32, false, ui::glyph::INFO);
                let _ = AppendMenuW(sub, MF_STRING, ID_HELP_DISCORD, &windows::core::HSTRING::from(tr("Join the Discord server")));
                icons.set(sub, ID_HELP_DISCORD as u32, false, ui::glyph::CHAT);
                let _ = AppendMenuW(sub, MF_STRING, ID_HELP_FREE, &windows::core::HSTRING::from(format!("{}  ♥", tr("BatteryHub is free and will stay free"))));
                icons.set(sub, ID_HELP_FREE as u32, false, ui::glyph::HEART);
                let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                let _ = AppendMenuW(sub, MF_STRING | MF_GRAYED, 0, &windows::core::HSTRING::from(tr("Recent updates")));
                let releases = recent_releases();
                if releases.is_empty() {
                    let _ = AppendMenuW(sub, MF_STRING | MF_GRAYED, 0, &windows::core::HSTRING::from(tr("Loading...")));
                }
                for (i, (version, _)) in releases.iter().enumerate().take(HELP_RELEASES) {
                    let current = batteryhub::install::version_cmp(version, batteryhub::install::VERSION).is_eq();
                    let label = if current { format!("v{version}  ✓") } else { format!("v{version}") };
                    let _ = AppendMenuW(sub, MF_STRING, ID_HELP_RELEASE_FIRST + i, &windows::core::HSTRING::from(label));
                }
                let n = GetMenuItemCount(Some(menu));
                let _ = AppendMenuW(menu, MF_STRING | MF_POPUP, sub.0 as usize, &windows::core::HSTRING::from(tr("Help")));
                icons.set(menu, n as u32, true, ui::glyph::INFO);
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, ID_EXIT, &windows::core::HSTRING::from(tr("Exit")));
            icons.set(menu, ID_EXIT as u32, false, ui::glyph::EXIT);
            MenuEntries { target, look, mirroring, offset, offset_y, others, languages, default_previews }
        });
        let command_devices = Rc::clone(&devices);
        let command_off = Rc::clone(&off);
        let run_command = Rc::new(move |cmd, entries: &MenuEntries| {
            let devices = command_devices.as_slice();
            let off = command_off.as_slice();
            let MenuEntries { target, look: _, mirroring, offset, offset_y, others, languages, default_previews } = entries;
            let (target, mirroring, offset, offset_y) = (*target, *mirroring, *offset, *offset_y);
            if float::group_command(cmd) || sections::command(cmd, others) {
                return;
            }
            match cmd {
                ID_EXIT => {
                    batteryhub::dashboard::close_all();
                    // The widgets pop out first, then the program ends.
                    if with_app(|a| a.pop_all_out()).unwrap_or(false) {
                        SetTimer(Some(main), TIMER_EXIT, 340, None);
                    } else {
                        let _ = DestroyWindow(main);
                    }
                }
                id if (ID_ADDON_OPTION..ID_ADDON_OPTION + 800).contains(&id) => {
                    use batteryhub::addons;
                    let (index, k) = ((id - ID_ADDON_OPTION) / 16, (id - ID_ADDON_OPTION) % 16);
                    if let Some((addon, _)) = addon_menu_list().into_iter().nth(index)
                        && let Some(set) = addons::widget::manifest(&addon).and_then(|m| m.settings.into_iter().nth(k))
                    {
                        match set.kind.as_str() {
                            // The add-on keeps it: it is asked to, and reads its file again.
                            "toggle" => drop(addons::set_option(&addon, &set.key, !addons::option(&addon, &set.key, set.default != 0))),
                            "cycle" => {
                                let now = addons::setting(&addon, &set.key, set.default);
                                let next = set.values.iter().position(|&v| v == now).map_or(0, |p| (p + 1) % set.values.len());
                                if let Some(&v) = set.values.get(next) {
                                    addons::set_setting(&addon, &set.key, v);
                                }
                            }
                            "wheel" => drop(addons::set_setting(&addon, &set.key, (addons::scroll_choice(&addon, &set.key, set.default) + 1) % 4)),
                            _ => {}
                        }
                    }
                }
                id if (ID_ADDON_SETTINGS..ID_ADDON_SETTINGS + 50).contains(&id) => {
                    if let Some((addon, _)) = addon_menu_list().into_iter().nth(id - ID_ADDON_SETTINGS) {
                        batteryhub::dashboard::open_addon_settings(&addon);
                    }
                }
                id if (ID_ADDON_ACTION..ID_ADDON_ACTION + 50).contains(&id) => {
                    if let Some(a) = batteryhub::addons::actions().get(id - ID_ADDON_ACTION) {
                        addon_host::send_to(&a.addon, &a.command);
                    }
                }
                ID_PREFERENCES => panel_settings::open(target, None),
                id if panel_settings::DEVICE_LINKS.contains(&id) => {
                    if let Some(device) = devices.get(id - panel_settings::DEVICE_LINKS.start) {
                        panel_settings::open(target, Some(device));
                    }
                }
                ID_REFRESH_DEVICES => {
                    with_app(|a| a.manual_refresh(true));
                }
                ID_DASHBOARD => {
                    if let Some((first, _)) = with_app(|a| a.dashboard_devices().into_iter().next()).flatten() {
                        device_action(&first, settings::DeviceAction::Dashboard(0), None);
                    } else {
                        let empty = DeviceStatus { key: "settings:empty".into(), name: "BatteryHub".into(), connected: false, ..Default::default() };
                        batteryhub::dashboard::open(&empty, &empty.name, 0);
                    }
                }
                ID_REFRESH_LEVELS => {
                    with_app(|a| a.manual_refresh(false));
                }
                ID_REFRESH_WIDGETS => {
                    // Every widget looks for its place again, as if the taskbar had just started.
                    with_app(|a| {
                        a.room_again();
                        a.rooms.borrow_mut().clear();
                        drawn::changed();
                        a.place();
                    });
                }
                ID_CHECK_UPDATES => check_for_updates(main, false),
                ID_VERSIONS => open_version_list(main),
                ID_ICONS_MODE => {
                    let on = with_app(|a| {
                        a.icons_mode = !a.icons_mode;
                        save_dword("NotificationIcons", a.icons_mode as u32);
                        batteryhub::input_method::set_enabled(a.show_input_method && !a.icons_mode);
                        if a.icons_mode {
                            a.set_fallback(true);
                        } else {
                            a.set_fallback(false);
                            a.tick();
                        }
                        a.icons_mode
                    })
                    .unwrap_or(false);
                    if on {
                        message(
                            main,
                            &tr(
                                "BatteryHub now shows one notification-area icon per device, with its level drawn in the icon.\n\nWindows places these icons like any other: drag them to reorder, or move them in or out of the hidden-icons area. If you don't see them, open Settings > Personalization > Taskbar > Other system tray icons and turn BatteryHub on.",
                            ),
                            MB_OK | MB_ICONINFORMATION,
                        );
                    }
                }
                ID_SIDE_RIGHT | ID_SIDE_LEFT | ID_SIDE_ICONS | ID_SIDE_BEFORE => {
                    let side = match cmd {
                        ID_SIDE_LEFT => SIDE_LEFT,
                        ID_SIDE_ICONS => SIDE_ICONS,
                        ID_SIDE_BEFORE => SIDE_BEFORE,
                        _ => SIDE_RIGHT,
                    };
                    with_app(|a| a.change_layout(target, true, |l| l.side = side));
                }
                ID_POSITION_MOVE => {
                    with_app(|a| a.begin_move(target));
                }
                ID_RING => {
                    with_app(|a| {
                        a.set_look(target, None, |l| l.ring = !l.ring);
                        a.pop_changed(target);
                    });
                }
                ID_SHOW_BAR => {
                    with_app(|a| {
                        a.set_look(target, None, |l| l.show_bar = !l.show_bar);
                        a.pop_changed(target);
                    });
                }
                ID_SHOW_PERCENT => {
                    with_app(|a| {
                        a.set_look(target, None, |l| if l.ring { l.ring_percent = !l.ring_percent } else { l.percent_off = !l.percent_off });
                        a.pop_changed(target);
                    });
                }
                id if (ID_TEXT_SIZE_FIRST..ID_TEXT_SIZE_FIRST + TEXT_SIZES.len()).contains(&id) => {
                    let sz = TEXT_SIZES[id - ID_TEXT_SIZE_FIRST].0;
                    with_app(|a| a.keeping_rows(|a| a.set_text_style(sz, a.text_bold)));
                }
                ID_TEXT_BOLD => {
                    with_app(|a| a.keeping_rows(|a| a.set_text_style(a.text_size, !a.text_bold)));
                }
                ID_HIDE_SIGN => {
                    with_app(|a| {
                        a.keeping_rows(|a| {
                            a.hide_sign = !a.hide_sign;
                            save_dword("HideSign", a.hide_sign as u32);
                            a.digits.clear();
                            a.last_place = Default::default();
                            a.paint();
                        });
                    });
                }
                ID_CHARGE_ANIM => {
                    with_app(|a| a.set_look(target, None, |l| l.charge_anim = !l.charge_anim));
                }
                ID_CAPTIONS => {
                    with_app(|a| {
                        a.keeping_rows(|a| {
                            a.captions_off = !a.captions_off;
                            save_dword("HideCaptions", a.captions_off as u32);
                            a.paint();
                            a.tick();
                        })
                    });
                }
                ID_LEVEL_COLORS => {
                    with_app(|a| a.set_look(target, None, |l| l.level_colors = !l.level_colors));
                }
                ID_CONNECTION_ICONS => {
                    with_app(|a| {
                        let on = !a.look_for_bar(a.bar_of(target)).badges;
                        // Same pop in both directions: appearing and disappearing.
                        a.badge_at = Some((Instant::now(), on));
                        a.set_look(target, None, |l| l.badges = on);
                    });
                }
                ID_LOCK_ORDER => {
                    with_app(|a| {
                        a.lock_order = !a.lock_order;
                        save_dword("LockDeviceOrder", a.lock_order as u32);
                        settings::ORDER_LOCKED.store(a.lock_order, std::sync::atomic::Ordering::Relaxed);
                    });
                }
                ID_MIRRORING => {
                    let on = !mirroring;
                    message(
                        main,
                        &tr(if on { MIRROR_ON_TEXT } else { MIRROR_OFF_TEXT }),
                        MB_OK | MB_ICONINFORMATION,
                    );
                    with_app(|a| {
                        // Turning it off: every copy starts from the main widget's place and order.
                        if !on {
                            let lay = a.main_layout();
                            let bars: Vec<HWND> = a.mirrors.iter().chain(a.parked.iter()).map(|m| m.0).collect();
                            for bar in bars {
                                if load_layout(bar, &lay.look).is_none() {
                                    let key = widget_key(bar);
                                    save_layout(&key, &lay);
                                    settings::set_order(&key, &lay.order);
                                }
                            }
                        }
                        a.mirroring = on;
                        save_dword("MirrorWidgets", on as u32);
                        a.sensor_lays.borrow_mut().clear();
                        for v in a.views.values_mut() {
                            v.lay = None;
                            v.reordered = true;
                        }
                        a.last_place = Default::default();
                        a.paint();
                        a.sync_mirrors();
                    });
                }
                ID_WIDGET_ANIMATIONS => {
                    let on = !WIDGET_ANIMATIONS.load(std::sync::atomic::Ordering::Relaxed);
                    WIDGET_ANIMATIONS.store(on, std::sync::atomic::Ordering::Relaxed);
                    save_dword("WidgetAnimations", on as u32);
                }
                ID_BACKGROUND_FPS => {
                    let next = match BACKGROUND_FPS.load(std::sync::atomic::Ordering::Relaxed) {
                        15 => 30,
                        30 => 60,
                        60 => 120,
                        _ => 15,
                    };
                    BACKGROUND_FPS.store(next, std::sync::atomic::Ordering::Relaxed);
                    save_dword("BackgroundFps", next);
                }
                ID_FREE_WITH_CTRL => {
                    let on = !FREE_WITH_CTRL.load(std::sync::atomic::Ordering::Relaxed);
                    FREE_WITH_CTRL.store(on, std::sync::atomic::Ordering::Relaxed);
                    save_dword("FreeWithCtrl", on as u32);
                }
                ID_SHOW_EMPTY => {
                    with_app(|a| {
                        a.hide_empty = !a.hide_empty;
                        save_dword("HideWhenEmpty", a.hide_empty as u32);
                        a.paint();
                        a.sync_app_icon();
                    });
                }
                ID_INPUT_METHOD => {
                    with_app(|a| {
                        a.show_input_method = !a.show_input_method;
                        save_dword("InputMethod", a.show_input_method as u32);
                        if !a.show_input_method {
                            a.input_method = None;
                        }
                        batteryhub::input_method::set_enabled(a.show_input_method && !a.icons_mode);
                        a.sync_sensor_strips();
                        a.paint_sensors();
                    });
                }
                ID_HELP_GITHUB => open_url(&format!("https://github.com/{}", batteryhub::update::REPO)),
                ID_HELP_DISCORD => open_url(DISCORD_URL),
                ID_HELP_FREE => open_url(SUPPORT_URL),
                ID_SITE => open_url(SITE_URL),
                ID_SITE_DEVICES => open_url(DEVICES_URL),
                id if (ID_HELP_RELEASE_FIRST..ID_HELP_RELEASE_FIRST + HELP_RELEASES).contains(&id) => {
                    if let Some((_, url)) = recent_releases().get(id - ID_HELP_RELEASE_FIRST) {
                        open_url(url);
                    }
                }
                ID_COMPACT => {
                    with_app(|a| {
                        a.set_look(target, None, |l| l.compact = !l.compact);
                        a.pop_changed(target);
                    });
                }
                ID_GREY_CARD => {
                    with_app(|a| {
                        a.grey_card = !a.grey_card;
                        save_dword("GreyCard", a.grey_card as u32);
                        a.card_cache.clear();
                    });
                }
                ID_BACKGROUND => {
                    with_app(|a| a.set_look(target, None, |l| l.background = !l.background));
                }
                ID_FLOAT_FULLSCREEN => float::toggle_hide_in_fullscreen(),
                ID_FLOAT_MONITORS => {
                    float::toggle_devices_everywhere();
                    with_app(|a| float::sync(a));
                }
                id if (ID_POSITION_FIRST..ID_POSITION_FIRST + POSITION_OFFSETS.len()).contains(&id) => {
                    with_app(|a| a.change_layout(target, true, |l| l.offset = POSITION_OFFSETS[id - ID_POSITION_FIRST]));
                }
                ID_POSITION_LEFT => {
                    with_app(|a| a.change_layout(target, true, |l| l.offset = (offset + 10).min(POSITION_MAX)));
                }
                ID_POSITION_RIGHT => {
                    with_app(|a| a.change_layout(target, true, |l| l.offset = offset.saturating_sub(10)));
                }
                id if (ID_HEIGHT_FIRST..ID_HEIGHT_FIRST + HEIGHT_OFFSETS.len()).contains(&id) => {
                    with_app(|a| a.change_layout(target, true, |l| l.offset_y = HEIGHT_OFFSETS[id - ID_HEIGHT_FIRST]));
                }
                ID_HEIGHT_UP => {
                    with_app(|a| a.change_layout(target, true, |l| l.offset_y = (offset_y - 10).max(-HEIGHT_MAX)));
                }
                ID_HEIGHT_DOWN => {
                    with_app(|a| a.change_layout(target, true, |l| l.offset_y = (offset_y + 10).min(HEIGHT_MAX)));
                }
                id if id == ID_MONITOR_ALL || id == ID_MONITOR_MAIN || (ID_MONITOR_FIRST..ID_MONITOR_FIRST + others.len()).contains(&id) => {
                    let v = match id {
                        ID_MONITOR_ALL => "all".to_string(),
                        ID_MONITOR_MAIN => "main".to_string(),
                        i => others[i - ID_MONITOR_FIRST].0.clone(),
                    };
                    batteryhub::util::reg_set_string(SETTINGS_KEY, "WidgetMonitor", &v);
                    with_app(|a| {
                        a.choice = v;
                        a.sync_mirrors();
                    });
                }
                ID_AUTO_UPDATE => {
                    let on = !auto_update();
                    save_dword("AutoCheckUpdates", on as u32);
                    if on {
                        message(
                            main,
                            &tr(
                                "Automatic update check is on.\n\nBatteryHub looks for a new version only when it starts (at sign-in or when you start it), not while it runs. When there is one, it asks you whether to update (or, with \"Install updates silently\", installs it in the background).",
                            ),
                            MB_OK | MB_ICONINFORMATION,
                        );
                    }
                }
                ID_SILENT_UPDATE => {
                    let on = !silent_install();
                    save_dword("SilentUpdates", on as u32);
                    if on {
                        message(
                            main,
                            &tr(
                                "Silent updates are on.\n\nWhen BatteryHub starts and finds a new version, it downloads it from GitHub, checks its SHA-256 checksum and installs it in the background, without asking and without showing anything. Your settings and autostart are kept.",
                            ),
                            MB_OK | MB_ICONINFORMATION,
                        );
                    }
                }
                ID_REQUEST | ID_FEEDBACK => {
                    let first = with_app(|a| a.dashboard_devices().into_iter().next()).flatten();
                    use batteryhub::dashboard::preferences as page;
                    page::open_at(target, if cmd == ID_FEEDBACK { page::OPEN_FEEDBACK } else { page::OPEN_REQUEST }, first);
                }
                ID_LANG_AUTO => set_language(""),
                id if (ID_LANG_FIRST..=ID_LANG_LAST).contains(&id) => {
                    if let Some((code, _)) = languages.get(id - ID_LANG_FIRST) {
                        set_language(code);
                    }
                }
                ID_LANG_NEW => match batteryhub::i18n::create_template() {
                    Ok(path) => {
                        let _ = std::process::Command::new("notepad.exe").arg(&path).spawn();
                        message(
                            main,
                            &trf(
                                "A new language file was created:\n{path}\n\nIt lists every text of BatteryHub. Write the translation after the equals sign on each line, set @code and @name at the top, save it, and then pick it in the Language menu. Texts you leave out stay in English.",
                                &[("path", &path.display().to_string())],
                            ),
                            MB_OK | MB_ICONINFORMATION,
                        );
                    }
                    Err(e) => {
                        message(main, &trf("Could not create the language file:\n{error}", &[("error", &e.to_string())]), MB_OK | MB_ICONWARNING);
                    }
                },
                ID_LANG_FOLDER => {
                    let dir = batteryhub::i18n::user_dir();
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
                }
                ID_AUTOSTART => {
                    let on = !ui::autostart_enabled(autostart_name());
                    ui::set_autostart(autostart_name(), on);
                    if on {
                        // A "disabled" state left in Task Manager would keep it from starting.
                        batteryhub::util::reg_delete_value(batteryhub::install::STARTUP_APPROVED_KEY, autostart_name());
                        if autostart_blocked() {
                            std::thread::spawn(admin_autostart_notice);
                        }
                    }
                }
                ID_ON_CHANGE => {
                    save_dword("RefreshOnDeviceChange", !refresh_on_change() as u32);
                    ON_CHANGE.store(2, std::sync::atomic::Ordering::Relaxed);
                }
                ID_PAUSE_IN_GAMES => save_dword("PauseInGames", !pause_in_games() as u32),
                ID_TRY_UNKNOWN => {
                    let on = !batteryhub::drivers::autodetect::enabled();
                    // The warning comes first: a frame meant for another protocol can upset a device.
                    let agreed = !on
                        || {
                            MessageBoxW(
                                None,
                                &windows::core::HSTRING::from(tr(TRY_UNKNOWN_WARNING)),
                                &windows::core::HSTRING::from(tr("Try to read unknown devices (experimental)")),
                                MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST,
                            ) == IDYES
                        };
                    if agreed {
                        save_dword(batteryhub::drivers::autodetect::VALUE, on as u32);
                        if on {
                            with_app(|a| a.manual_refresh(true));
                        }
                    }
                }
                ID_MOUSE_DPI => {
                    let on = !batteryhub::drivers::razer::dpi_shown();
                    save_dword(batteryhub::drivers::razer::DPI_VALUE, on as u32);
                    with_app(|a| {
                        if !on {
                            for t in a.devices.values_mut() {
                                if t.status.mouse.is_none() && matches!(t.status.hw, Some((0x1532 | 0x046D, _))) {
                                    t.status.dpi = None;
                                }
                            }
                        }
                        a.start_poll();
                    });
                }
                ID_PS_BLUETOOTH => {
                    save_dword(batteryhub::drivers::playstation::BT_FULL_VALUE, !ps_bluetooth() as u32);
                    with_app(|a| a.start_poll());
                }
                ID_BEDTIME => {
                    save_dword("BedtimeReminder", !bedtime_on() as u32);
                    // Turned on again, it may remind again the same evening.
                    with_app(|a| a.bedtime_alerts = alerts::BedtimeAlerts::default());
                }
                id if (ID_BEDTIME_BELOW_FIRST..ID_BEDTIME_BELOW_FIRST + BEDTIME_BELOW.len()).contains(&id) => {
                    save_dword("BedtimeBelow", BEDTIME_BELOW[id - ID_BEDTIME_BELOW_FIRST]);
                }
                id if (ID_BEDTIME_FROM_FIRST..ID_BEDTIME_FROM_FIRST + BEDTIME_FROM.len()).contains(&id) => {
                    save_dword("BedtimeFrom", BEDTIME_FROM[id - ID_BEDTIME_FROM_FIRST]);
                }
                ID_BEDTIME_TEST => {
                    with_app(|a| a.test_reminder());
                }
                ID_BEDTIME_NOT_GAMES => save_dword("BedtimeNotInGames", !bedtime_quiet("BedtimeNotInGames") as u32),
                ID_BEDTIME_NOT_VIDEOS => save_dword("BedtimeNotInVideos", !bedtime_quiet("BedtimeNotInVideos") as u32),
                id if (ID_LINK_FIRST..ID_LINK_END).contains(&id) => {
                    if let Some((slot, _)) = link_names().get(id - ID_LINK_FIRST) {
                        let mut ticked = linked();
                        if !ticked.iter().any(|t| t == slot) {
                            ticked.push((*slot).to_owned());
                        } else {
                            ticked.retain(|t| t != slot);
                        }
                        batteryhub::util::reg_set_string(SETTINGS_KEY, "LinkedSlots", &ticked.join(";"));
                    }
                }
                ID_UNLINK_ALL => drop(batteryhub::util::reg_set_string(SETTINGS_KEY, "LinkedSlots", "")),
                id if (ID_MOVE_TICKED_FIRST..ID_MOVE_TICKED_FIRST + MOVE_TICKED.len()).contains(&id) => {
                    with_app(|a| a.move_ticked(target, MOVE_TICKED[id - ID_MOVE_TICKED_FIRST].0));
                }
                ID_RESET_POSITIONS => {
                    with_app(|a| a.reset_positions());
                }
                ID_NOTIFY_FULL => {
                    with_app(|a| {
                        a.notify_full = !a.notify_full;
                        a.full_queue.clear();
                        save_dword("NotifyFullCharge", a.notify_full as u32);
                    });
                }
                id if (ID_IDLE_PADS_FIRST..ID_IDLE_PADS_FIRST + batteryhub::idle_pads::CHOICES.len()).contains(&id) => {
                    let minutes = batteryhub::idle_pads::CHOICES[id - ID_IDLE_PADS_FIRST];
                    save_dword("IdlePadMinutes", minutes);
                    batteryhub::idle_pads::set(minutes);
                }
                ID_SOUND_TOGGLE => {
                    let on = with_app(|a| {
                        a.voice_enabled = !a.voice_enabled;
                        if !a.voice_enabled {
                            a.voice_alerts = alerts::VoiceAlerts::default();
                        }
                        a.voice_enabled
                    })
                    .unwrap_or(false);
                    save_dword("LowBatterySound", on as u32);
                }
                ID_SOUND_IMPORT => {
                    if let Some(path) = choose_sound(main) {
                        match alerts::import_low_battery_sound(std::path::Path::new(&path), &voice_data_dir()) {
                            Ok(name) => {
                                batteryhub::util::reg_set_string(SETTINGS_KEY, "LowBatterySoundName", &name);
                                alerts::play_low_battery_sound(&voice_data_dir());
                            }
                            Err(_) => {
                                let msg = windows::core::HSTRING::from(tr("Could not import the sound file. Choose a valid .wav file."));
                                let cap = windows::core::HSTRING::from(tr("Low-battery sound"));
                                let _ = MessageBoxW(Some(main), &msg, &cap, MB_OK | MB_ICONWARNING);
                            }
                        }
                    }
                }
                ID_SOUND_TEST => {
                    alerts::play_low_battery_sound(&voice_data_dir());
                }
                ID_SOUND_RESET => {
                    if alerts::reset_low_battery_sound(&voice_data_dir()).is_ok() {
                        batteryhub::util::reg_delete_value(SETTINGS_KEY, "LowBatterySoundName");
                    }
                }
                id if (ID_INTERVAL_BASE..ID_INTERVAL_BASE + INTERVALS.len()).contains(&id) => {
                    let minutes = INTERVALS[id - ID_INTERVAL_BASE].0;
                    save_dword("RefreshMinutes", minutes);
                    SetTimer(Some(main), TIMER_POLL, minutes * 60_000, None);
                }
                id if (ID_KEEP_LEVEL_BASE..ID_KEEP_LEVEL_BASE + KEEP_LEVEL_HOURS.len()).contains(&id) => {
                    let hours = KEEP_LEVEL_HOURS[id - ID_KEEP_LEVEL_BASE].0;
                    save_dword("KeepLastLevelHours", hours);
                    with_app(|a| a.keep_hours = hours);
                }
                id if settings::decode_profile_menu_id(id).is_some() => {
                    if let Some((profile, action)) = settings::decode_profile_menu_id(id) {
                        edit_device_profile(main, profile, action);
                    }
                }
                id if id >= settings::MERGE_ID_BASE => {
                    if let Some((dev, target)) = settings::decode_merge_id(id)
                        && let (Some(a), Some(b)) = (devices.get(dev), devices.iter().chain(off.iter()).nth(target))
                    {
                        // The menu hides Join on joined devices; a stale command must not rejoin
                        // them either. Only Separate is offered until they are apart again.
                        let merged = settings::merged_targets(SETTINGS_KEY);
                        if !settings::is_merged(&merged, &a.key) && !settings::is_merged(&merged, &b.key) {
                            join_devices(a, b);
                        }
                    }
                }
                id => {
                    if let Some((dev, action)) = settings::decode_menu_id(id)
                        && let Some(d) = devices.get(dev)
                    {
                        device_action(d, action, default_previews[dev]);
                    }
                }
            }
        });
        if let Some((requester, token)) = panel {
            let menu = CreatePopupMenu().ok()?;
            let mut glyphs = ui::MenuIcons::owner_drawn();
            let entries = populate(menu, &mut glyphs);
            let model = panel_settings::model(menu, &glyphs, &entries, &devices, &off);
            let _ = DestroyMenu(menu);
            if token == 0 {
                batteryhub::dashboard::preferences::deliver(main, requester, &model);
            } else if let Some(cmd) = model.resolve(token) {
                if !panel_settings::preset(cmd, &entries) {
                    run_command(cmd, &entries);
                }
            }
            return None;
        }
        let theme = menu_surface(menu_theme());
        let mut icons = ui::MenuIcons::new(main, theme.dark);
        if let Ok(menu) = CreatePopupMenu() {
            let entries = Rc::new(RefCell::new(populate(menu, &mut icons)));
            // With an auto-hiding taskbar the menu belongs to the strip under the cursor (a child of
            // the taskbar): the taskbar then stays the active window and stays shown while the menu
            // is open. Owned by our own window instead, the taskbar hid as soon as the mouse left it
            // for the menu, and took the menu with it.
            let mut owner = menu_owner(main, from);
            // The window to activate: the taskbar itself for the strip inside it (a child window can't
            // be the foreground window). With nothing active, StartAllBack's auto-hide hid the
            // taskbar as soon as the mouse left it for the menu and activated its own edge window,
            // which closed the menu.
            let root = GetAncestor(owner, GA_ROOT);
            let active = if root.0.is_null() { owner } else { root };
            // Over a full-screen game the taskbar is only summoned: Explorer hides it again as soon
            // as the game is active, and the menu went with it (the click only refreshed the card).
            // Our own window owns the menu then, and takes the focus from the game's thread.
            let over_game = full_screen_app_running();
            if over_game {
                owner = main;
                take_foreground(main);
            } else {
                let _ = SetForegroundWindow(active);
            }
            if !over_game && active != main && GetForegroundWindow() != active {
                // Not allowed to activate the taskbar: our own window then, so the menu stays open
                // even if the taskbar hides.
                owner = main;
                let _ = SetForegroundWindow(main);
            }
            dbg_log(&format!("menu: active {active:?} foreground {:?} owner {owner:?}", GetForegroundWindow()));
            let modern = Rc::new(ui::ModernMenu::apply(menu, &icons, owner, theme));
            let update = Rc::new({
                let (devices, populate, run_command, entries, modern) =
                    (Rc::clone(&devices), Rc::clone(&populate), Rc::clone(&run_command), Rc::clone(&entries), Rc::clone(&modern));
                move |command: Option<usize>, ancestors: &[HMENU]| {
                    if command.is_some_and(|id| menu_continuation(id, &devices) != MenuContinuation::Update) {
                        return None;
                    }
                    let fresh = CreatePopupMenu().ok()?;
                    if let Some(id) = command {
                        run_command(id, &entries.borrow());
                    }
                    let mut glyphs = ui::MenuIcons::owner_drawn();
                    entries.replace(populate(fresh, &mut glyphs));
                    let refreshed = modern.refresh(menu, fresh, &glyphs, ancestors);
                    let _ = DestroyMenu(fresh);
                    Some(refreshed)
                }
            });
            let (cmd, reopen) = menu_session::track(menu, owner, origin, bookmark, update);
            let bookmark = reopen.or_else(|| {
                (!matches!(cmd, ID_AUTO_UPDATE | ID_SILENT_UPDATE) && menu_continuation(cmd, &devices) != MenuContinuation::Close)
                    .then(|| menu_session::Bookmark::for_submenu(menu, cmd)).flatten()
            });
            drop(modern);
            let _ = PostMessageW(Some(main), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            if bookmark.is_none() {
                drop(guard.take());
                with_app(|a| {
                    a.hide_tip();
                    a.after_menu();
                });
            }
            // The widgets do not move under an open menu (see `place`). Between this menu and the
            // reopened one there is none, so a step or a new sensor widget shows at once.
            let between = bookmark.is_some() && settings::decode_menu_id(cmd).is_none() && settings::decode_profile_menu_id(cmd).is_none();
            if between {
                MENU_OPEN.store(false, std::sync::atomic::Ordering::SeqCst);
            }
            run_command(cmd, &entries.borrow());
            if between {
                // Glides keep running while the next menu is open: its loop delivers the timer.
                with_app(|a| {
                    a.sync_sensor_strips();
                    a.place();
                });
                MENU_OPEN.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            return bookmark;
        }
        None
    }
}


/// A copy of a window's region, deleted when dropped.
struct Region(HRGN);

impl Drop for Region {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.0.0));
        }
    }
}

/// Parts of the window `h` are cut away by its region. An ordinary Windows 11 taskbar has a region
/// too, covering all of it.
fn segmented(h: HWND) -> bool {
    let Some(region) = window_region(h) else { return false };
    unsafe {
        let mut r = RECT::default();
        let _ = GetWindowRect(h, &mut r);
        let whole = Region(CreateRectRgn(0, 0, r.right - r.left, r.bottom - r.top));
        CombineRgn(Some(whole.0), Some(whole.0), Some(region.0), RGN_DIFF) != NULLREGION
    }
}

/// The window region of `h`; None when it has none.
fn window_region(h: HWND) -> Option<Region> {
    unsafe {
        let r = Region(CreateRectRgn(0, 0, 0, 0));
        (GetWindowRgn(h, r.0) != RGN_ERROR).then_some(r)
    }
}

/// Progress of a glide that started at `t0`, eased out (0 to 1).
fn glide_ease(t0: Instant) -> f32 {
    let p = (t0.elapsed().as_secs_f32() * 1000.0 / GLIDE_MS).min(1.0);
    1.0 - (1.0 - p).powi(3)
}


/// "Reset measurements": asks first, then deletes the device's history.
const SHORT_ROOM_TEXT: &str = n_(
    "The widget is hidden on that taskbar until there is room again. You can also move it: right-click it → Widget position."
);
const MIRROR_ON_TEXT: &str = n_("Mirror other widgets is on.\n\nThe widgets on all your taskbars now look and behave the same: moving the widget, changing its position or height, or dragging a device to another place on one taskbar changes every taskbar alike. Each widget is still drawn for its own monitor (its own scaling and resolution).");
const MIRROR_OFF_TEXT: &str = n_("Mirror other widgets is off.\n\nEach taskbar's widget is now on its own: right-click the widget on a monitor to change its position and height there, and drag its devices into an order of its own. What you set on one taskbar no longer changes the others. Each widget starts where it is now.");

const BATTERY_ONLY_QUESTION: &str = n_(
    "Use Battery only for {name}?\n\nIts battery history and statistics are deleted, and from now on nothing is recorded or worked out for it: only its level is shown. This cannot be undone."
);

/// Stage explicit edits until the complete history is available and the writer has saved them.
fn commit_history_edit(
    history: &mut batteryhub::history::History,
    writer: &mut batteryhub::history::HistoryWriter,
    path: &std::path::Path,
    edit: impl FnOnce(&mut batteryhub::history::History),
) -> std::io::Result<()> {
    history.recover(path)?;
    let mut updated = history.clone();
    edit(&mut updated);
    writer.save_now(&mut updated, path)?;
    *history = updated;
    Ok(())
}

fn menu_history_edit(edit: impl FnOnce(&mut App) -> std::io::Result<()>) -> bool {
    let Some((main, result)) = with_app(|a| (a.main, edit(a))) else { return false };
    if let Err(error) = result {
        batteryhub::dashboard::show_history_error(main, &error);
        return false;
    }
    true
}

fn edit_device_profile(owner: HWND, profile: settings::DeviceProfile, action: settings::ProfileAction) {
    use settings::ProfileAction;
    let action = match action {
        ProfileAction::ChooseColor => {
            let current = profile.current(SETTINGS_KEY).custom_rgb();
            let Some((r, g, b)) = (unsafe { choose_color(owner, current) }) else { return };
            ProfileAction::SetColor(settings::IconColor::Rgb(r, g, b))
        }
        ProfileAction::BatteryAlerts => {
            let prefs = profile.current(SETTINGS_KEY).notifications();
            batteryhub::alerts_dialog::edit_notifications(owner, &profile.label(), prefs, &|prefs| {
                profile.set_notifications(SETTINGS_KEY, prefs)
            });
            return;
        }
        action => action,
    };
    if !profile.edit(SETTINGS_KEY, action) {
        show_profile_write_error(owner);
    }
}

fn show_profile_write_error(owner: HWND) {
    let error = std::io::Error::from_raw_os_error(windows::Win32::Foundation::ERROR_CANTWRITE.0 as i32);
    unsafe {
        MessageBoxW(
            Some(owner),
            &windows::core::HSTRING::from(error.to_string()),
            &windows::core::HSTRING::from(tr(settings::NEW_DEVICE_PROFILES)),
            MB_OK | MB_ICONERROR,
        )
    };
}
fn confirm_reset(main: HWND, d: &DeviceStatus) {
    let text = batteryhub::dashboard::reset_question(&d.name);
    let answer = unsafe {
        MessageBoxW(
            Some(main),
            &windows::core::HSTRING::from(text),
            &windows::core::HSTRING::from(tr("Reset measurements")),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_SETFOREGROUND,
        )
    };
    if answer == IDYES {
        menu_history_edit(|a| a.reset_history(&d.key));
    }
}

/// An item of a device's submenu was chosen.
/// Drops a device's custom icon and redraws every widget (#476). Also used when the dashboard's
/// "Use the built-in icon" button asks for it over WM_COPYDATA.
fn reset_icon(key: &str) {
    if let Some(old) = settings::icon_file(SETTINGS_KEY, key) {
        batteryhub::custom_icon::forget(&old);
    }
    settings::clear_icon_file(SETTINGS_KEY, key);
    with_app(|a| {
        a.card_cache.clear();
        a.paint();
    });
}

fn device_action(
    d: &DeviceStatus,
    action: settings::DeviceAction,
    defaults: Option<settings::NewDeviceDefaults>,
) {
    use settings::DeviceAction;
    let reported = with_app(|a| a.devices.get(&d.key).map(|t| t.reported.clone())).flatten().unwrap_or_else(|| d.name.clone());
    match action {
        DeviceAction::Dashboard(tab) => {
            // The dashboard reads the history file: write the latest readings first.
            let live = with_app(|a| {
                a.save_history_now();
                a.send_to_dashboards();
                a.devices.get(&d.key).map(|t| t.status.clone())
            })
            .flatten();
            batteryhub::dashboard::open(live.as_ref().unwrap_or(d), &reported, tab);
        }
        DeviceAction::Rename => batteryhub::rename::open(d, &reported),
        DeviceAction::ResetName => {
            settings::set_name(SETTINGS_KEY, &d.key, None);
            with_app(|a| a.reload_names());
        }
        DeviceAction::ToggleShown => {
            with_app(|a| {
                a.hide_tip();
                let strip = a.menu_on;
                let hide = !a.look_for_bar(a.bar_of(strip)).hidden.contains(&d.key);
                a.set_look(strip, Some(&d.key), |l| {
                    if hide {
                        l.hidden.insert(d.key.clone());
                    } else {
                        l.hidden.remove(&d.key);
                    }
                });
            });
        }
        DeviceAction::ToggleDpi => {
            let hide = !settings::dpi_hidden(SETTINGS_KEY).contains(&d.key);
            settings::set_dpi_hidden(SETTINGS_KEY, &d.key, hide);
            with_app(|a| {
                if hide && let Some(t) = a.devices.get_mut(&d.key) {
                    t.status.dpi = None;
                }
                // Shown again with the next read.
                a.start_poll();
            });
        }
        DeviceAction::ToggleKeep => {
            with_app(|a| {
                let keep = !a.kept.contains(&d.key);
                settings::set_kept(SETTINGS_KEY, &d.key, keep);
                a.kept = settings::kept(SETTINGS_KEY);
                if !keep {
                    // Read again: one that is not there leaves the strip.
                    a.manual_refresh(true);
                }
            });
        }
        DeviceAction::CardOpen(mode) => {
            settings::set_card_open(SETTINGS_KEY, &d.key, mode);
            with_app(|a| a.hide_tip());
        }
        DeviceAction::CardDelay(ms) => {
            settings::set_card_delay(SETTINGS_KEY, &d.key, ms);
            dbg_log(&format!("menu: {} card_delay={ms} ms", d.key));
            with_app(|a| a.hide_tip());
        }
        DeviceAction::SaveProfile(profile) => {
            if let (Some(owner), Some(defaults)) = (with_app(|a| a.main), defaults)
                && !profile.toggle_saved(SETTINGS_KEY, defaults)
            {
                show_profile_write_error(owner);
            }
        }
        DeviceAction::CardDismiss(mode) => {
            settings::set_card_dismiss(SETTINGS_KEY, &d.key, mode);
            dbg_log(&format!("menu: {} card_dismiss={mode:?}", d.key));
            with_app(|a| a.hide_tip());
        }
        DeviceAction::ToggleCardChart => {
            settings::set_card_chart(SETTINGS_KEY, &d.key, !settings::card_chart(SETTINGS_KEY, &d.key));
            with_app(|a| a.card_cache.clear());
        }
        DeviceAction::ToggleCardTime => {
            settings::set_card_time(SETTINGS_KEY, &d.key, !settings::card_time(SETTINGS_KEY, &d.key));
            with_app(|a| a.card_cache.clear());
        }
        DeviceAction::ToggleBatteryOnly => {
            let on = !settings::battery_only(SETTINGS_KEY, &d.key);
            // Turning it on deletes what was measured: asked first.
            if on {
                let Some(main) = with_app(|a| a.main) else { return };
                let answer = unsafe {
                    MessageBoxW(
                        Some(main),
                        &windows::core::HSTRING::from(trf(BATTERY_ONLY_QUESTION, &[("name", &d.name)])),
                        &windows::core::HSTRING::from(tr("Battery only")),
                        MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_SETFOREGROUND,
                    )
                };
                if answer != IDYES || !menu_history_edit(|a| a.reset_history(&d.key)) {
                    return;
                }
            }
            settings::set_battery_only(SETTINGS_KEY, &d.key, on);
            with_app(|a| a.card_cache.clear());
        }
        DeviceAction::ToggleGlow => {
            settings::set_glow(SETTINGS_KEY, &d.key, !settings::glow(SETTINGS_KEY, &d.key));
            with_app(|a| a.paint());
        }
        DeviceAction::ToggleRiseCharging => {
            settings::set_rise_charging(SETTINGS_KEY, &d.key, !settings::rise_charging(SETTINGS_KEY, &d.key));
            with_app(|a| {
                a.rising.remove(&d.key);
                a.card_cache.clear();
            });
        }
        DeviceAction::BatteryAlerts => {
            let Some(main) = with_app(|a| a.main).map(dialog_owner) else { return };
            let saved = batteryhub::alerts_dialog::show(main, d, SETTINGS_KEY, &|pattern| {
                with_app(|a| {
                    let product = d.vibration_product().ok_or(PlaybackError::Unmatched)?;
                    let live = a.devices.get(&d.key).is_some_and(|t| t.status.connected && !t.status.asleep && t.status.vibration_product() == Some(product));
                    if !live || a.alerts_suspended {
                        return Err(PlaybackError::Unmatched);
                    }
                    a.vibrations.start(&d.key, product, pattern, true)
                })
                .unwrap_or(Err(PlaybackError::Device))
            });
            with_app(|a| {
                a.vibrations.cancel_key(&d.key, true);
                if saved {
                    a.vibrations.cancel_key(&d.key, false);
                    a.pending_change |= a.polling;
                    a.start_poll();
                }
            });
        }
        DeviceAction::IconColor(c) => {
            settings::set_icon_color(SETTINGS_KEY, &d.key, c);
            with_app(|a| {
                a.card_cache.clear();
                a.paint();
            });
        }
        DeviceAction::CustomColor => {
            let Some(main) = with_app(|a| a.main) else { return };
            let current = settings::icon_rgb(settings::icon_color(SETTINGS_KEY, &d.key), d.vid);
            if let Some((r, g, b)) = unsafe { choose_color(main, current) } {
                settings::set_icon_color(SETTINGS_KEY, &d.key, settings::IconColor::Rgb(r, g, b));
                with_app(|a| {
                    a.card_cache.clear();
                    a.paint();
                });
            }
        }
        DeviceAction::Buds(style) => {
            settings::set_buds_style(SETTINGS_KEY, &d.key, style);
            with_app(|a| a.paint());
        }
        DeviceAction::ToggleRedIcon => {
            settings::set_red_icon(SETTINGS_KEY, &d.key, !settings::red_icon(SETTINGS_KEY, &d.key));
            with_app(|a| {
                a.card_cache.clear();
                a.paint();
            });
        }
        DeviceAction::Threshold(level) => {
            settings::set_threshold(SETTINGS_KEY, &d.key, level);
            with_app(|a| {
                a.card_cache.clear();
                a.paint();
            });
        }
        DeviceAction::Move(on) => {
            with_app(|a| a.move_item(d, on));
        }
        DeviceAction::Unmerge => separate_device(&d.key),
        DeviceAction::ToggleSameNamePrompt => {
            settings::set_same_name_prompt(SETTINGS_KEY, !settings::same_name_prompt(SETTINGS_KEY));
            with_app(|a| a.paint());
        }
        DeviceAction::CustomIcon => {
            let Some(main) = with_app(|a| a.main).map(dialog_owner) else { return };
            let Some(path) = (unsafe { choose_icon(main, &tr("Custom icon...")) }) else { return };
            batteryhub::custom_icon::forget(&path); // the file may have changed since it failed
            if batteryhub::custom_icon::load(&path, 64).is_none() {
                message(main, &tr("The file could not be read as an image."), MB_ICONWARNING);
                return;
            }
            if let Some(old) = settings::icon_file(SETTINGS_KEY, &d.key) {
                batteryhub::custom_icon::forget(&old);
            }
            settings::set_icon_file(SETTINGS_KEY, &d.key, &path);
            with_app(|a| {
                a.card_cache.clear();
                a.paint();
            });
        }
        DeviceAction::ResetIcon => reset_icon(&d.key),
        DeviceAction::CardBackground => {
            let Some(main) = with_app(|a| a.main).map(dialog_owner) else { return };
            let Some(path) = (unsafe { choose_icon(main, &tr("Card background...")) }) else { return };
            batteryhub::custom_icon::forget(&path); // the file may have changed since it failed
            if batteryhub::custom_icon::load(&path, 64).is_none() {
                message(main, &tr("The file could not be read as an image."), MB_ICONWARNING);
                return;
            }
            if let Some(old) = settings::card_bg_file(SETTINGS_KEY, &d.key) {
                batteryhub::custom_icon::forget(&old);
            }
            settings::set_card_bg_file(SETTINGS_KEY, &d.key, &path);
            with_app(|a| {
                a.card_cache.clear();
                a.paint();
            });
        }
        DeviceAction::ResetCardBackground => {
            if let Some(old) = settings::card_bg_file(SETTINGS_KEY, &d.key) {
                batteryhub::custom_icon::forget(&old);
            }
            settings::clear_card_bg_file(SETTINGS_KEY, &d.key);
            with_app(|a| {
                a.card_cache.clear();
                a.paint();
            });
        }
        DeviceAction::CardBgDim(percent) => {
            settings::set_card_bg_dim(SETTINGS_KEY, &d.key, percent);
            with_app(|a| {
                a.card_cache.clear();
                a.paint();
            });
        }
        DeviceAction::ResetHistory => {
            if let Some(main) = with_app(|a| a.main) {
                confirm_reset(main, d);
            }
        }
    }
}

/// Joins two connections of one physical device into one logical device (#644). The second one
/// keeps its key, history and settings; the first one's readings and settings are moved under it.
fn join_devices(from: &DeviceStatus, to: &DeviceStatus) {
    let Some(main) = with_app(|a| a.main) else { return };
    let mut question = trf(
        "Join \"{a}\" and \"{b}\" as one device?\n\nTheir battery history and settings are combined under \"{b}\". Both connections then show one device. They can be separated again from the device menu, which brings back their battery history from before the join.",
        &[("a", &from.name), ("b", &to.name)],
    );
    // A mouse joined into a keyboard by mistake was easy to do (#818).
    if from.kind != to.kind && ![from.kind, to.kind].contains(&DeviceKind::Other) {
        question = format!("{}\n\n{question}", tr("These are different kinds of device. Join them only if they are two connections of one device."));
    }
    let answer = unsafe {
        MessageBoxW(
            Some(main),
            &windows::core::HSTRING::from(question),
            &windows::core::HSTRING::from(tr("Join with another connection")),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_SETFOREGROUND,
        )
    };
    if answer == IDYES {
        if perform_join(from, to) && !to.connected {
            // Read again: the live connection now shows under the one that is off.
            with_app(|a| a.manual_refresh(true));
        }
    }
}

/// The one-time offer found by a poll. It is marked as made before the question, so a "No", a
/// closed dialog or a crash afterwards cannot bring it back. `join_devices` then asks the same
/// question a user gets from the menu, without a second confirmation.
fn on_same_name_prompt() {
    let Some((a, b)) = with_app(|app| app.duplicate_prompt.take()).flatten() else {
        return;
    };
    settings::mark_duplicate_prompt_asked(SETTINGS_KEY, &a, &b);
    let Some(list) = with_app(|app| app.dashboard_devices()) else { return };
    let find = |key: &str| list.iter().find(|d| d.0.key == key).map(|d| d.0.clone());
    if let (Some(x), Some(y)) = (find(&a), find(&b)) {
        // The live connection is joined into the one that is off, whichever key sorts first.
        let (from, to) = if y.connected && !x.connected { (y, x) } else { (x, y) };
        join_devices(&from, &to);
    }
}

fn perform_join(from: &DeviceStatus, to: &DeviceStatus) -> bool {
    let first_join = !settings::merged_targets(SETTINGS_KEY).values().any(|t| *t == to.key);
    if !menu_history_edit(|a| a.edit_history(|h| {
        // Both as they were, for a separation; the kept one from before its first join only.
        if first_join {
            h.keep_before_join(&to.key);
        }
        h.keep_before_join(&from.key);
        h.merge_series(&from.key, &to.key, batteryhub::history::gap_limit(refresh_minutes()));
    })) {
        return false;
    }
    settings::move_device_settings(SETTINGS_KEY, &from.key, &to.key);
    settings::set_merged(SETTINGS_KEY, &from.key, &to.key);
    settings::clear_separated(SETTINGS_KEY, &from.key);
    settings::clear_separated(SETTINGS_KEY, &to.key);
    reload_after_merge();
    true
}

/// Undoes a join (#644). The menu entry is on the kept device, so clear every connection joined into
/// it. Both connections get an invisible "already separated" mark, their settings come back, and so do
/// their measurements from before the join; those taken since are dropped (a chart spanning the
/// joined and separated readings is nonsense).
fn separate_device(key: &str) {
    let map = settings::merged_targets(SETTINGS_KEY);
    let mut keys = settings::merged_members(&map, key);
    if keys.is_empty() {
        return; // the hidden mark already stopped a repeated separation
    }
    if !keys.iter().any(|k| k == key) {
        keys.push(key.to_string());
    }
    if !menu_history_edit(|a| a.edit_history(|h| {
        for key in &keys {
            h.back_to_before_join(key);
        }
    })) {
        return;
    }
    for member in &keys {
        settings::clear_merged(SETTINGS_KEY, member);
        if let Some(target) = map.get(member) {
            settings::restore_device_settings(SETTINGS_KEY, member, target);
        }
    }
    settings::mark_separated(SETTINGS_KEY, &keys);
    reload_after_merge();
    // The joined connection was removed from the strip while merged. Read again right away so both
    // devices appear at once instead of waiting for the next interval.
    with_app(|a| a.manual_refresh(true));
}

fn reload_after_merge() {
    with_app(|a| {
        // Joining and separating change what is saved about a connection: write it again.
        a.known_saved.clear();
        a.merged = settings::merged_targets(SETTINGS_KEY);
        a.names = settings::names(SETTINGS_KEY);
        a.hidden = settings::hidden(SETTINGS_KEY);
        a.saved_order = settings::order(SETTINGS_KEY);
        a.card_cache.clear();
        a.paint();
        a.send_to_dashboards();
    });
}

// ---- window procedures -------------------------------------------------------------------------

/// Windows of the taskbar itself (Windows 10 / 11 / ExplorerPatcher), never treated as widgets.
const TASKBAR_PARTS: [&str; 16] = [
    "Start",
    "TrayNotifyWnd",
    "ReBarWindow32",
    "MSTaskSwWClass",
    "MSTaskListWClass",
    "TrayDummySearchControl",
    "Windows.UI.Composition.DesktopWindowContentBridge",
    "Windows.UI.Core.CoreWindow",
    "Windows.UI.Input.InputSite.WindowClass",
    "WorkerW",
    "ClockButton",
    "TrayClockWClass",
    "TrayButton",
    "TrayShowDesktopButtonWClass",
    "SIBTrayButton",
    "BatteryHub.Taskbar.Strip",
];

/// Screen x where the room left of the notification area (from `tray_left`) ends: Windows 10 puts
/// "News and interests" there, in a window of its own (#962), whose class depends on the build
/// (DynamicContent1 is the search highlights button, elsewhere on the taskbar).
/// shortcut: the two classes other tools know of; not tried on Windows 10 here.
fn tray_start(bar: HWND, tray_left: i32) -> i32 {
    for class in [w!("ShellFeedsTaskbarViewWindow"), w!("DynamicContent2")] {
        unsafe {
            if let Ok(feeds) = FindWindowExW(Some(bar), None, class, None)
                && IsWindowVisible(feeds).as_bool()
                && let r = rect_on(bar, feeds)
                && r.right > r.left
                && r.left < tray_left
            {
                return r.left;
            }
        }
    }
    tray_left
}

/// x ranges (client coordinates of `bar`) of other programs' windows embedded in the taskbar,
/// such as network or CPU meters: direct child windows that are not part of the taskbar.
/// Spans in `bar`'s client x as screen x.
fn screen_spans(bar: HWND, spans: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let mut p = POINT::default();
    from_bar(bar, &mut p);
    spans.iter().map(|&(a, b)| (a + p.x, b + p.x)).collect()
}

fn foreign_widgets(bar: HWND) -> Vec<(i32, i32)> {
    thread_local! {
        /// Every widget that is placed asks, many in the same moment: a tenth of a second old is new.
        static SEEN: std::cell::RefCell<HashMap<isize, (Instant, Vec<(i32, i32)>)>> = Default::default();
    }
    let id = bar.0 as isize;
    if let Some(known) = SEEN.with_borrow(|s| s.get(&id).filter(|k| k.0.elapsed().as_millis() < 100).map(|k| k.1.clone())) {
        return known;
    }
    let found = look_for_foreign_widgets(bar);
    SEEN.with_borrow_mut(|s| {
        s.retain(|_, k| k.0.elapsed().as_secs() < 60);
        s.insert(id, (Instant::now(), found.clone()));
    });
    found
}

fn look_for_foreign_widgets(bar: HWND) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    unsafe {
        let mut br = RECT::default();
        let _ = GetClientRect(bar, &mut br);
        let mut after: Option<HWND> = None;
        while let Ok(h) = FindWindowExW(Some(bar), after, None, None) {
            if h.0.is_null() {
                break;
            }
            after = Some(h);
            if !IsWindowVisible(h).as_bool() {
                continue;
            }
            let mut cls = [0u16; 128];
            let n = GetClassNameW(h, &mut cls);
            let name = String::from_utf16_lossy(&cls[..n.max(0) as usize]);
            if TASKBAR_PARTS.contains(&name.as_str()) {
                continue;
            }
            let r = rect_on(bar, h);
            let mut tl = POINT { x: r.left, y: r.top };
            to_bar(bar, &mut tl);
            let w = r.right - r.left;
            // Skip empty and taskbar-wide windows (hosts, not widgets).
            if w <= 0 || r.bottom <= r.top || w * 2 > br.right - br.left {
                continue;
            }
            out.push((tl.x, tl.x + w));
        }
    }
    out
}

/// Compact widget, from the pieces (device, height): the tallest icon (a device's first piece)
/// and the tallest piece under one, over the devices that have both. Used by every device, so all
/// levels sit on one line (#845, #821).
fn compact_lines(pieces: &[(Option<usize>, i32)]) -> (i32, i32) {
    let (mut icon, mut row) = (0, 0);
    for (k, &(dev, h)) in pieces.iter().enumerate() {
        if dev.is_none() {
            continue;
        }
        let first = k == 0 || pieces[k - 1].0 != dev;
        if !first {
            row = row.max(h);
        } else if pieces.get(k + 1).is_some_and(|q| q.0 == dev) {
            icon = icon.max(h);
        }
    }
    (icon, row)
}

/// A horizontal widget's room: `fits` as it is drawn now, `other_fits` in the other style.
/// Returns (drawn as rings from now on, there is room), or None while checking whether rings fit.
fn squeeze_step(can_squeeze: bool, squeezed: bool, fits: bool, other_fits: impl FnOnce() -> Option<bool>) -> Option<(bool, bool)> {
    match (can_squeeze, squeezed) {
        (false, _) => Some((false, fits)),
        (true, false) if fits => Some((false, true)),
        (true, false) => {
            let rings_fit = other_fits()?;
            Some((rings_fit, rings_fit))
        }
        (true, true) if other_fits() == Some(true) => Some((false, true)),
        (true, true) => Some((true, fits)),
    }
}

/// Joins the visible readings for one processor. Each source keeps its own key and history. In ring
/// style they stay apart: the load has its ring, the temperature a ring of its own.
/// Reading of a whole widget drawn by an add-on, or by the text add-ons together.
fn whole(slot: drawn::Slot) -> bool {
    slot == addon_host::KEY || drawn::draws(slot)
}

/// What is asked of an add-on for its row on the taskbar.
fn row_of(h: i32, scale: f32, light: bool) -> batteryhub::addons::draw::Ask {
    batteryhub::addons::draw::Ask { view: drawn::ROW, h, scale, light, room: 0 }
}

/// What the devices' widget is called among the add-ons' ones.
const DEVICES: &str = "devices";

/// The widgets "Move several at once" lists, and those ticked there.
fn link_names() -> Vec<(drawn::Slot, String)> {
    std::iter::once((DEVICES, tr(n_("Devices")))).chain(drawn::names()).take(ID_LINK_END - ID_LINK_FIRST).collect()
}

fn linked() -> Vec<String> {
    batteryhub::util::reg_get_string(SETTINGS_KEY, "LinkedSlots").unwrap_or_default().split(';').filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

fn sensor_rows(mut readings: Vec<DeviceStatus>, order: &[String]) -> Vec<DeviceStatus> {
    let slots = drawn::slots();
    readings.sort_by_cached_key(|s| {
        let slot = drawn::slot_of(s);
        order.iter().position(|key| *key == s.key).unwrap_or_else(|| order.len() + slots.iter().position(|k| *k == slot).unwrap_or(slots.len()))
    });
    readings
}

/// Text shown when hovering a device, short: "PRO 2 LIGHTSPEED: 96%" (+ charging / asleep).
fn tip_of(d: &DeviceStatus) -> String {
    let level = d.level();
    let numeric = level.ends_with('%');
    let state = if d.awaiting_report {
        format!(" ({})", tr(AWAITING_REPORT_LABEL))
    } else if d.asleep {
        format!(" ({})", tr("asleep"))
    } else if d.shows_full() && numeric {
        format!(" ({})", tr("full"))
    } else if (d.charging || d.is_charging_estimated()) && numeric {
        format!(" ({})", tr("charging"))
    } else {
        String::new()
    };
    format!("{}: {level}{state}", d.name)
}

/// `left` of a widget `w` wide moved clear of the span `other`: before it when widgets are placed
/// from the right end, else after it; unchanged when they don't overlap.
fn beside(left: i32, w: i32, other: (i32, i32), gap: i32, from_right: bool) -> i32 {
    if left + w + gap <= other.0 || left >= other.1 + gap {
        left
    } else if from_right {
        (other.0 - gap - w).max(0)
    } else {
        other.1 + gap
    }
}

/// Before the devices' widget (left of it), or after it.
const DOCK_BEFORE: u32 = 1;
const DOCK_AFTER: u32 = 2;

/// Put by hand against the icons, right of them or left of them (SIDE_FREE): `free_x` counts from
/// there, so the widget goes along when programs open and close.
const AFTER_ICONS: u32 = 3;
const BEFORE_ICONS: u32 = 4;

/// The stretches of a taskbar wide enough for a widget: slivers between two icons are not.
fn stretches(blocks: &[(i32, i32)], end: i32) -> Vec<(i32, i32)> {
    gaps(blocks, end).into_iter().filter(|g| g.1 - g.0 >= 24).collect()
}

/// The x of a widget `w` wide put somewhere by hand (see `held_by`).
fn held_x(free_x: i32, dock: u32, w: i32, (blocks, end): (&[(i32, i32)], i32), s: f32) -> i32 {
    let px = (free_x as f32 * s).round() as i32;
    match dock {
        AFTER_ICONS => stretches(blocks, end).last().map_or(end, |g| g.0) + px,
        BEFORE_ICONS => (stretches(blocks, end).first().map_or(0, |g| g.1) - w - px).max(0),
        _ => hand_x(free_x, w, end, s),
    }
}

/// What holds each of the widgets at `items` (left, width) of a taskbar where they were let go:
/// their `free_x` and `dock`. Those side by side are held together. Against the clock they keep to
/// it, against the icons to those; anywhere else they stay just there, whatever changes.
fn held_by(items: &[(i32, i32)], blocks: &[(i32, i32)], end: i32, s: f32) -> Vec<(i32, u32)> {
    let near = (SNAP * s * 2.5) as i32;
    let px = |v: i32| (v.max(0) as f32 / s).round() as i32;
    let open = stretches(blocks, end);
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| items[i].0);
    let mut out = vec![(0, 0); items.len()];
    for row in order.chunk_by(|&a, &b| items[b].0 - items[a].0 - items[a].1 <= near) {
        let (from, last) = (items[row[0]].0, items[row[row.len() - 1]]);
        let (to, mid) = (last.0 + last.1, (from + last.0 + last.1) / 2);
        let at = open.iter().position(|g| (g.0..=g.1).contains(&mid));
        let (first, clock) = (at == Some(0), at.is_some_and(|i| i + 1 == open.len() && end - open[i].1 <= near));
        let g = at.map_or((0, end), |i| open[i]);
        for &i in row {
            let (x, w) = items[i];
            out[i] = if clock && g.1 - to <= near {
                (-1 - px(end - x - w), 0)
            } else if clock && g.0 > near && from - g.0 <= near {
                (px(x - g.0), AFTER_ICONS)
            } else if first && !clock && g.1 - to <= near {
                (px(g.1 - x - w), BEFORE_ICONS)
            } else {
                (px(x), 0)
            };
        }
    }
    out
}

#[cfg(test)]
#[test]
fn a_widget_let_go_is_held_by_what_it_stands_at() {
    let (end, s) = (1700, 1.0);
    let icons = |from: i32, to: i32| with_ends(vec![(from, to)], end, 6);
    let bar = icons(700, 1000);
    let at = |x: i32| {
        let held = held_by(&[(x, 100)], &bar, end, s)[0];
        // Where it was let go is where it stays.
        assert_eq!(held_x(held.0, held.1, 100, (&bar, end), s), x);
        held
    };
    assert_eq!((at(1598), at(1000), at(600)), ((-3, 0), (0, AFTER_ICONS), (0, BEFORE_ICONS)));
    // In the open, right or left of the middle, it is held by nothing.
    assert_eq!((at(1300), at(300), at(6)), ((1300, 0), (300, 0), (6, 0)));
    // Programs opened: only those at the icons go along.
    let more = icons(600, 1100);
    let then = |x: i32| {
        let h = at(x);
        held_x(h.0, h.1, 100, (&more, end), s)
    };
    assert_eq!((then(1000), then(600), then(1300), then(1598)), (1100, 500, 1300, 1598));
    // A row is held as one, by the one of it that touches something.
    assert_eq!(held_by(&[(1000, 50), (1050, 60)], &bar, end, s), [(0, AFTER_ICONS), (50, AFTER_ICONS)]);
    assert_eq!(held_by(&[(1598, 100), (1500, 98)], &bar, end, s), [(-3, 0), (-103, 0)]);
}

/// The side the settings name for a widget put by hand.
fn side_of(lay: &Layout) -> u32 {
    match (lay.side, lay.dock, lay.free_x) {
        (SIDE_FREE, AFTER_ICONS, _) => SIDE_ICONS,
        (SIDE_FREE, BEFORE_ICONS, _) => SIDE_BEFORE,
        (SIDE_FREE, _, -12..0) => SIDE_RIGHT,
        (SIDE_FREE, _, 0..12) => SIDE_LEFT,
        (side, ..) => side,
    }
}

/// A sensor widget placed by `lay` makes room for others to its left: those at the right end,
/// before the icons or before the devices' widget.
fn gives_way_leftwards(lay: &Layout) -> bool {
    matches!(lay.side, SIDE_RIGHT | SIDE_BEFORE) || (lay.side == SIDE_FREE && lay.dock == DOCK_BEFORE)
}

/// The spot nearest to `want` where a widget `w` wide stands `gap` clear of all `taken` spans and
/// no further than `max`; None when there is none. With `leftwards`, only that way from `want`:
/// a widget beside the taskbar icons must not give way onto them.
fn free_spot(want: i32, w: i32, taken: &[(i32, i32)], gap: i32, max: i32, leftwards: Option<bool>) -> Option<i32> {
    let clear = |x: i32| taken.iter().all(|&(a, b)| x + w + gap <= a || x >= b + gap);
    std::iter::once(want)
        .chain(taken.iter().flat_map(|&(a, b)| [a - gap - w, b + gap]))
        .filter(|&x| x >= 0 && x <= max && clear(x) && leftwards.is_none_or(|l| if l { x <= want } else { x >= want }))
        .min_by_key(|x| (x - want).abs())
}

/// A widget of the taskbar on its way to `to` (client coordinates of the taskbar for a child
/// window, else the screen's): where it is seen and how fast it goes, so a new target on the way
/// bends its path instead of starting over.
struct Glide {
    strip: HWND,
    to: POINT,
    vis: (f32, f32),
    speed: (f32, f32),
    at: Instant,
}

/// Whether a move is worth a glide. A neighbour whose digits got wider pushes a widget a few px:
/// gliding there, it stood on that neighbour until it arrived.
fn far_enough(from: POINT, to: POINT, s: f32) -> bool {
    (from.x - to.x).abs().max((from.y - to.y).abs()) as f32 > 12.0 * s
}

fn bar_scale(bar: HWND) -> f32 {
    unsafe { GetDpiForWindow(bar) }.max(96) as f32 / 96.0
}

/// Widgets closer than this (px before scaling) to each other or to the end of their gap join it.
const SNAP: f32 = 10.0;
/// The small gap between the first or last widget and the end of the taskbar (dips).
const END_GAP: f32 = 6.0;

/// `blocks` and the small gap at both ends of a taskbar `end` wide: nothing is put or snapped there.
fn with_ends(mut blocks: Vec<(i32, i32)>, end: i32, gap: i32) -> Vec<(i32, i32)> {
    // The gap is wide where widgets meet the icons and the left end; at the notification area it is narrow.
    blocks.extend([(0, gap), (end - gap / 3, end)]);
    blocks
}

/// The stretches between 0 and `end` that `blocks` leave free.
fn gaps(blocks: &[(i32, i32)], end: i32) -> Vec<(i32, i32)> {
    let mut blocks = blocks.to_vec();
    blocks.sort_unstable();
    let (mut out, mut from) = (Vec::new(), 0);
    for (a, b) in blocks.into_iter().chain([(end, end)]) {
        if a.min(end) > from {
            out.push((from, a.min(end)));
        }
        from = from.max(b);
    }
    out
}

/// Widgets at `items` (left, width) of one taskbar, on another one of another width or with other
/// icons, where they are `widths` wide: in the same stretch (before the icons, after them), as far
/// along it, those side by side (up to `near` apart) still side by side. A taskbar is what its
/// icons take and where it ends.
fn carried(items: &[(i32, i32)], (from, from_end): (&[(i32, i32)], i32), widths: &[i32], (to, to_end): (&[(i32, i32)], i32), near: i32) -> Vec<i32> {
    // Slivers between two icons are no place for a widget.
    let wide = |blocks: &[(i32, i32)], end: i32| gaps(blocks, end).into_iter().filter(|g| g.1 - g.0 >= 24).collect::<Vec<_>>();
    let (a, b) = (wide(from, from_end), wide(to, to_end));
    let mut out: Vec<i32> = items.iter().map(|i| i.0).collect();
    if a.is_empty() || b.is_empty() {
        return out;
    }
    let nearest = |list: &[(i32, i32)], x: i32| (0..list.len()).min_by_key(|&i| (x.clamp(list[i].0, list[i].1) - x).abs()).unwrap_or(0);
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| 2 * items[i].0 + items[i].1);
    let home = |i: usize| nearest(&a, items[i].0 + items[i].1 / 2);
    let mut floor: Vec<i32> = b.iter().map(|g| g.0).collect();
    for row in order.chunk_by(|&i, &k| home(i) == home(k) && items[k].0 - items[i].0 - items[i].1 <= near) {
        let (g, left) = (home(row[0]), items[row[0]].0);
        let last = items[row[row.len() - 1]];
        let wide = last.0 + last.1 - left;
        let there = match g {
            _ if a.len() == b.len() => g,
            _ if a.len() == 1 || b.len() == 1 => nearest(&b, ((left + wide / 2) as i64 * to_end as i64 / from_end.max(1) as i64) as i32),
            0 => 0,
            g if g + 1 == a.len() => b.len() - 1,
            g => g.min(b.len() - 1),
        };
        // Between the two ends of the stretch: 0 against its start, 1 against its end.
        let along = ((left - a[g].0) as f32 / (a[g].1 - a[g].0 - wide).max(1) as f32).clamp(0.0, 1.0);
        let gap = |n: usize| if n == 0 { 0 } else { (items[row[n]].0 - items[row[n - 1]].0 - items[row[n - 1]].1).max(0) };
        let now: i32 = (0..row.len()).map(|n| gap(n) + widths[row[n]]).sum();
        let mut x = (b[there].0 + ((b[there].1 - b[there].0 - now).max(0) as f32 * along).round() as i32).max(floor[there]);
        for (n, &i) in row.iter().enumerate() {
            x += gap(n);
            out[i] = x;
            x += widths[i];
        }
        floor[there] = x;
    }
    out
}

/// Widgets side by side on one taskbar (`there`, up to `near` apart) that stand apart on another
/// (`at`), as one between them went elsewhere for lack of room: they close up, towards the nearer
/// end. `items`: their widths on it.
fn rows_closed(there: &[(i32, i32)], near: i32, items: &[(i32, i32)], mut at: Vec<Option<i32>>, end: i32) -> Vec<Option<i32>> {
    let mut order: Vec<usize> = (0..there.len()).collect();
    order.sort_by_key(|&i| there[i].0);
    let mut row = vec![0; there.len()];
    for p in order.windows(2) {
        row[p[1]] = row[p[0]] + (there[p[1]].0 - there[p[0]].0 - there[p[0]].1 > near) as usize;
    }
    let mut shown: Vec<(i32, usize)> = at.iter().enumerate().filter_map(|(i, x)| x.map(|x| (x, i))).collect();
    shown.sort_unstable();
    let width = |i: usize| items[i].1;
    // Further apart than one widget: the icons are between them, or they were never beside.
    let widest = items.iter().map(|i| i.1).max().unwrap_or(0);
    for run in shown.chunk_by(|a, b| row[a.1] == row[b.1] && b.0 - a.0 - width(a.1) < widest) {
        let (from, to) = (run[0].0, run[run.len() - 1].0 + width(run[run.len() - 1].1));
        let mut x = if from + to > end { to - run.iter().map(|r| width(r.1)).sum::<i32>() } else { from };
        for r in run {
            at[r.1] = Some(x);
            x += width(r.1);
        }
    }
    at
}

/// The x of a widget `w` wide put somewhere by hand: `free_x` (px before scaling) counts from the
/// taskbar's left end, or when negative -1 - the space right of it up to `end`, so a widget by the
/// clock stays there when the notification area grows and on a monitor of another width.
/// A drag at `x` has left a widget `len` wide by more than `slack`.
/// A device is dragged alone; with Ctrl its whole widget comes along.
fn ctrl_down() -> bool {
    (unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x11) }) < 0
}

fn leaves_widget(x: i32, len: i32, slack: i32) -> bool {
    x < -slack || x > len + slack
}

/// New left edges of widgets that were at `old` (left, width; left to right) and are now `widths`
/// wide: those closer than `near` stay a row with their gaps, which keeps the end it is nearer to.
fn repacked(old: &[(i32, i32)], widths: &[i32], end: i32, near: i32) -> Vec<i32> {
    let mut out: Vec<i32> = old.iter().map(|o| o.0).collect();
    let mut from = 0;
    while from < old.len() {
        let mut to = from + 1;
        while to < old.len() && old[to].0 - old[to - 1].0 - old[to - 1].1 <= near {
            to += 1;
        }
        let (left, right) = (old[from].0, old[to - 1].0 + old[to - 1].1);
        // The gap before each; one that is gone takes its gap with it.
        let first = (from..to).find(|&i| widths[i] > 0);
        let gap = |i: usize| if widths[i] > 0 && Some(i) != first { (old[i].0 - old[i - 1].0 - old[i - 1].1).max(0) } else { 0 };
        let total = (from..to).map(|i| widths[i] + gap(i)).sum::<i32>();
        let mut x = if left + right > end { right - total } else { left };
        for i in from..to {
            x += gap(i);
            out[i] = x;
            x += widths[i];
        }
        from = to;
    }
    out
}

/// `items` (left, width) moved together where the ones in `off` stood beside them.
fn without(items: &mut [(i32, i32)], off: &[(i32, i32)], end: i32, near: i32) {
    if off.is_empty() {
        return;
    }
    let mut all: Vec<((i32, i32), Option<usize>)> = items.iter().copied().enumerate().map(|(i, m)| (m, Some(i))).chain(off.iter().map(|&m| (m, None))).collect();
    all.sort_by_key(|m| m.0.0);
    let old: Vec<(i32, i32)> = all.iter().map(|m| m.0).collect();
    let widths: Vec<i32> = all.iter().map(|m| if m.1.is_some() { m.0.1 } else { 0 }).collect();
    for (x, (_, i)) in repacked(&old, &widths, end, near).into_iter().zip(all) {
        if let Some(i) = i {
            items[i].0 = x;
        }
    }
}

#[cfg(test)]
#[test]
fn a_widget_off_on_one_monitor_leaves_no_hole_there() {
    let mut row = [(306, 40), (900, 60)];
    without(&mut row, &[(6, 296)], 1000, 24);
    assert_eq!(row, [(6, 40), (900, 60)]);
    without(&mut row, &[], 1000, 24);
    assert_eq!(row, [(6, 40), (900, 60)]);
}

#[cfg(test)]
#[test]
fn widgets_side_by_side_stay_so_when_they_change_width() {
    // Two against the clock shrink towards it, one far away on the left stays.
    assert_eq!(repacked(&[(100, 50), (800, 100), (904, 96)], &[30, 40, 36], 1000, 24), [100, 920, 964]);
    // One switched off leaves neither its place nor a second gap: towards the end they are nearer to.
    assert_eq!(repacked(&[(6, 50), (60, 40), (104, 30)], &[0, 40, 30], 1000, 24)[1..], [6, 50]);
    assert_eq!(repacked(&[(6, 50), (60, 40), (104, 30)], &[50, 0, 30], 1000, 24), [6, 56, 60]);
    assert_eq!(repacked(&[(900, 40), (944, 50)], &[40, 0], 1000, 24)[0], 954);
    assert!(leaves_widget(-20, 100, 12) && leaves_widget(120, 100, 12) && !leaves_widget(105, 100, 12));
}

fn hand_x(free_x: i32, w: i32, end: i32, s: f32) -> i32 {
    if free_x < 0 { end - w - ((-1 - free_x) as f32 * s).round() as i32 } else { (free_x as f32 * s).round() as i32 }
}

/// The `free_x` of a widget at `x`: from the end it is nearer to.
fn hand_free_x(x: i32, w: i32, end: i32, s: f32) -> i32 {
    let px = |v: i32| (v.max(0) as f32 / s).round() as i32;
    if 2 * x + w > end { -1 - px(end - x - w) } else { px(x) }
}

/// Where a block `w` wide dragged to `at` goes when let go, and where the `others` (left, width)
/// go for it. `was`: the dragged widgets' places before. Widgets that touch are a row: inside its
/// own row the dragged one only changes places, the row stays where it is; leaving it, the row
/// closes; put into another row, that one opens just enough, away from the nearer end. Elsewhere
/// it stays where it is let go, never on `blocks` (the taskbar's icons). `now`, the place it had a
/// moment ago, is left only for one clearly nearer, so a trembling hand does not swap to and fro.
#[allow(clippy::too_many_arguments)]
fn arrange(at: i32, w: i32, was: &[(i32, i32)], others: &[(i32, i32)], blocks: &[(i32, i32)], end: i32, snap: i32, now: Option<i32>) -> (i32, Vec<i32>) {
    // Further than rows close by themselves, so nothing moves once it is let go.
    let pull = snap * 5 / 2;
    let off = |slot: i32| (slot - at).abs() - if now == Some(slot) { snap } else { 0 };
    let mid = at + w / 2;
    let mut x: Vec<i32> = others.iter().map(|o| o.0).collect();
    let mut all: Vec<(i32, i32, Option<usize>)> = others.iter().enumerate().map(|(i, o)| (o.0, o.0 + o.1, Some(i))).collect();
    all.extend(was.iter().map(|o| (o.0, o.0 + o.1, None)));
    all.sort_unstable_by_key(|a| (a.0, a.1));
    for row in all.chunk_by(|a, b| b.0 - a.1 <= snap) {
        let mine = row.iter().filter(|r| r.2.is_none()).count();
        let rest: Vec<usize> = row.iter().filter_map(|r| r.2).collect();
        if mine == 0 || rest.is_empty() {
            continue;
        }
        let (from, to) = (row[0].0, row[row.len() - 1].1);
        let width: i32 = rest.iter().map(|&i| others[i].1).sum();
        if mine == was.len() && mid >= from && mid <= to {
            // A row at the right end keeps that end.
            let mut left = if end - to <= snap { to - width - w } else { from }.max(0);
            let mut best = (i32::MAX, 0, 0);
            let mut slot = left;
            for k in 0..=rest.len() {
                best = best.min((off(slot), k, slot));
                slot += rest.get(k).map_or(0, |&i| others[i].1);
            }
            for (k, &i) in rest.iter().enumerate() {
                if k == best.1 {
                    left += w;
                }
                x[i] = left;
                left += others[i].1;
            }
            return (best.2, x);
        }
        let mut left = if mid < from { to - width } else { from };
        for &i in &rest {
            x[i] = left;
            left += others[i].1;
        }
    }
    let inside = |g: &(i32, i32)| {
        let mut v: Vec<usize> = (0..others.len()).filter(|&i| (g.0..g.1).contains(&(x[i] + others[i].1 / 2))).collect();
        v.sort_by_key(|&i| x[i]);
        v
    };
    let nearest = gaps(blocks, end)
        .into_iter()
        .map(|g| (g, inside(&g)))
        .filter(|(g, v)| g.1 - g.0 - v.iter().map(|&i| others[i].1).sum::<i32>() >= w)
        .min_by_key(|(g, _)| (at.clamp(g.0, g.1 - w) - at).abs() - if now.is_some_and(|n| (g.0..g.1).contains(&n)) { snap } else { 0 });
    let Some(((from, to), order)) = nearest else {
        // No room anywhere: everything as it was.
        return (was.iter().map(|o| o.0).min().unwrap_or(at), others.iter().map(|o| o.0).collect());
    };
    let right = |i: usize| x[i] + others[i].1;
    // (how far from the mouse, pushes others, place in the order, x, pushes to the right)
    let mut best = (i32::MAX, true, 0, 0, false);
    for k in 0..=order.len() {
        let (a, b) = (if k > 0 { right(order[k - 1]) } else { from }, order.get(k).map_or(to, |&i| x[i]));
        let spot = if b - a >= w {
            let spot = at.clamp(a, b - w);
            let spot = if spot - a <= pull { a } else if b - w - spot <= pull { b - w } else { spot };
            (off(spot), false, k, spot, false)
        } else {
            // The row around this place, from its first widget to the end of its last.
            let first = (1..k).rev().take_while(|&j| x[order[j]] - right(order[j - 1]) <= snap).last().map_or(k, |j| j);
            let start = if k == 0 { from } else { x[order[first - 1]] };
            let last = (k + 1..order.len()).take_while(|&j| x[order[j]] - right(order[j - 1]) <= snap).last().unwrap_or(k);
            let stop = order.get(last).map_or(to, |&i| right(i));
            let rightwards = start - from <= to - stop;
            let spot = if rightwards { a } else { b - w };
            (off(spot), true, k, spot, rightwards)
        };
        best = best.min(spot);
    }
    let (_, _, k, spot, rightwards) = best;
    // The dragged one as the last item, with the others of its gap in order.
    let me = others.len();
    let mut items = others.to_vec();
    items.push((spot, w));
    x.push(spot);
    let mut order = order;
    order.insert(k, me);
    if rightwards {
        for j in k + 1..order.len() {
            x[order[j]] = x[order[j]].max(x[order[j - 1]] + items[order[j - 1]].1);
        }
    } else {
        for j in (0..k).rev() {
            x[order[j]] = x[order[j]].min(x[order[j + 1]] - items[order[j]].1);
        }
    }
    line_up(&order, &items, &mut x, from, to);
    close_up(&order, &items, &mut x, from, to, pull);
    let slot = x[me];
    x.truncate(me);
    (slot, x)
}

/// The devices numbered `apart` are not on this widget: the others close up their numbers.
fn renumber_without(list: &mut [Item], apart: &[usize]) {
    for it in list {
        it.vis = it.vis.map(|v| v - apart.iter().filter(|&&a| a < v).count());
    }
}

/// Device widgets put by hand (`present`: free_x and width, unscaled), where one that stood against
/// them is away (`ghosts`: its free_x): they slide into its place, and those touching them with
/// them. A widget is held by the end of the taskbar it is nearer to: a negative free_x counts from
/// the clock (-1 - px), the others from the left end. The free_x of `present[me]`.
fn closed_free_x(me: usize, present: &[(i32, i32)], ghosts: &[i32], snap: i32) -> i32 {
    let right = present[me].0 < 0;
    let dist = |f: i32| if right { -1 - f } else { f };
    let mut order: Vec<usize> = (0..present.len()).filter(|&i| (present[i].0 < 0) == right).collect();
    order.sort_by_key(|&i| dist(present[i].0));
    let (mut shift, mut prev_end) = (0, None::<i32>);
    for i in order {
        let (f, w) = present[i];
        let d = dist(f);
        let beside = |at: i32| prev_end.is_some_and(|e| at - e <= snap);
        // Over every one that is away between this widget and the one before it.
        let mut at = d;
        while !beside(at)
            && let Some(g) = ghosts.iter().filter(|&&g| (g < 0) == right).map(|&g| dist(g)).filter(|&g| g < at && at - g <= w + snap && prev_end.is_none_or(|e| g >= e - snap)).max()
        {
            at = g;
        }
        shift = d - at + if beside(at) { shift } else { 0 };
        if i == me {
            return if right { f + shift } else { f - shift };
        }
        prev_end = Some(d + w);
    }
    present[me].0
}

/// Moves the widgets of `order` (left to right) no further than needed, so that none overlaps the
/// one before it and all are between `from` and `to`.
fn line_up(order: &[usize], items: &[(i32, i32)], x: &mut [i32], from: i32, to: i32) {
    let mut floor = from;
    for &i in order {
        x[i] = x[i].max(floor);
        floor = x[i] + items[i].1;
    }
    let mut ceiling = to;
    for &i in order.iter().rev() {
        x[i] = x[i].min(ceiling - items[i].1);
        ceiling = x[i];
    }
}

/// Widgets of `order` up to `snap` apart, or from an end of their gap (`from`, `to`), close that
/// space: rounding and another scaling leave a few px between them.
fn close_up(order: &[usize], items: &[(i32, i32)], x: &mut [i32], from: i32, to: i32, snap: i32) {
    let mut edge = to;
    for &i in order.iter().rev() {
        if edge - x[i] - items[i].1 <= snap {
            x[i] = edge - items[i].1;
        }
        edge = x[i];
    }
    edge = from;
    for &i in order {
        if x[i] - edge <= snap {
            x[i] = edge;
        }
        edge = x[i] + items[i].1;
    }
}

/// Where widgets that want to be at `items` (left, width; the most important first) stand between
/// 0 and `end` clear of `blocks` and of each other: each in the nearest gap that still has room
/// for it, in the order they wanted. None: no gap has.
fn settle(items: &[(i32, i32)], blocks: &[(i32, i32)], end: i32, snap: i32) -> Vec<Option<i32>> {
    settle_as(items, items, blocks, end, snap)
}

/// `settle`, with the gaps and the order chosen by `plan`: the same widgets as wide as they get, so
/// a level with a digit more or less does not send them from one gap to another.
fn settle_as(plan: &[(i32, i32)], items: &[(i32, i32)], blocks: &[(i32, i32)], end: i32, snap: i32) -> Vec<Option<i32>> {
    // (from, to, widgets in it)
    let mut gaps: Vec<(i32, i32, Vec<usize>)> = gaps(blocks, end).into_iter().map(|(a, b)| (a, b, Vec::new())).collect();
    for (i, &(want, w)) in plan.iter().enumerate() {
        let room = |g: &(i32, i32, Vec<usize>)| g.1 - g.0 - g.2.iter().map(|&k| plan[k].1).sum::<i32>() >= w;
        if let Some(g) = gaps.iter_mut().filter(|g| room(g)).min_by_key(|g| (want.clamp(g.0, g.1 - w) - want).abs()) {
            g.2.push(i);
        }
    }
    let mut x: Vec<i32> = items.iter().map(|i| i.0).collect();
    let mut out = vec![None; items.len()];
    for (from, to, mut inside) in gaps {
        inside.sort_by_key(|&i| 2 * plan[i].0 + plan[i].1);
        line_up(&inside, items, &mut x, from, to);
        close_up(&inside, items, &mut x, from, to, snap);
        for i in inside {
            out[i] = Some(x[i]);
        }
    }
    out
}

/// The widest the widget `h` has been lately (`w` now): forgotten once it is much narrower, as when
/// a device left it.
fn widest(h: HWND, w: i32) -> i32 {
    thread_local! {
        static SEEN: RefCell<HashMap<isize, i32>> = RefCell::new(HashMap::new());
    }
    SEEN.with_borrow_mut(|all| {
        let most = all.entry(h.0 as isize).or_insert(w);
        if w > *most || 3 * w < 2 * *most {
            *most = w;
        }
        *most
    })
}

/// `left` of the sensors' widget (`w` wide, placed by `lay`) with the devices' widget at
/// `devices`: beside it when docked there (before it when there is no room left of `end`, the
/// notification area), else only moved when they would overlap.
fn clear_of_devices(left: i32, w: i32, devices: (i32, i32), gap: i32, lay: &Layout, end: i32) -> i32 {
    let before = (devices.0 - gap - w).max(0);
    match (lay.side == SIDE_FREE, lay.dock) {
        (true, DOCK_BEFORE) => before,
        (true, DOCK_AFTER) if devices.1 + gap + w <= end => devices.1 + gap,
        (true, DOCK_AFTER) => before,
        // Moved by hand: it gives way to the side it is on.
        (true, _) => beside(left, w, devices, gap, 2 * left + w < devices.0 + devices.1),
        (false, _) => beside(left, w, devices, gap, lay.side == SIDE_RIGHT),
    }
}

/// Placed pieces (x, y, shown), total height, device rows (from, to, device).
type ColumnLayout = (Vec<(i32, i32, bool)>, i32, Vec<(i32, i32, usize)>);

/// Lays out strip pieces (device, width, height) as a column `w` wide: per device its first
/// piece (the icon) on one line and the rest (level, bolt) centred on the next; a piece that does
/// not fit beside the level is left out. Pieces of no device get a line of their own. Returns
/// (x, y, shown) per piece, the total height, and the y range of each device (from, to, device).
fn column_layout(pieces: &[(Option<usize>, i32, i32)], w: i32, pad: i32, line_gap: i32, dev_gap: i32, piece_gap: i32) -> ColumnLayout {
    let mut out = vec![(0, 0, false); pieces.len()];
    let mut hits: Vec<(i32, i32, usize)> = Vec::new();
    let mut y = pad;
    let mut i = 0;
    while i < pieces.len() {
        let dev = pieces[i].0;
        let mut j = i + 1;
        while dev.is_some() && j < pieces.len() && pieces[j].0 == dev {
            j += 1;
        }
        let start = y;
        // First line: the icon.
        let (_, iw, ih) = pieces[i];
        out[i] = ((w - iw) / 2, y, true);
        y += ih;
        // Second line: the level and what fits beside it.
        if j > i + 1 {
            y += line_gap;
            let mut line_w = 0;
            let mut last = i + 1;
            #[allow(clippy::needless_range_loop)]
            for k in i + 1..j {
                let add = pieces[k].1 + if k > i + 1 { piece_gap } else { 0 };
                if k > i + 1 && line_w + add > w - 2 {
                    break;
                }
                line_w += add;
                last = k;
            }
            let line_h = (i + 1..=last).map(|k| pieces[k].2).max().unwrap_or(0);
            let mut x = (w - line_w) / 2;
            for k in i + 1..=last {
                out[k] = (x, y + (line_h - pieces[k].2) / 2, true);
                x += pieces[k].1 + piece_gap;
            }
            y += line_h;
        }
        if let Some(d) = dev {
            hits.push((start - dev_gap / 2, y + dev_gap / 2, d));
        }
        i = j;
        if i < pieces.len() {
            y += dev_gap;
        }
    }
    let h = y + pad;
    if let Some(first) = hits.first_mut() {
        first.0 = 0;
    }
    if let Some(last) = hits.last_mut() {
        last.1 = h;
    }
    (out, h, hits)
}

/// Whether the taskbar icons' alignment (`centred`) differs from the one seen before (`last`,
/// updated); the first look only learns it.
fn alignment_changed(last: &mut Option<bool>, centred: bool) -> bool {
    let changed = last.is_some_and(|l| l != centred);
    *last = Some(centred);
    changed
}

/// Where a strip `w` wide that would start at `left` sits clear of `others` (`gap` px from them):
/// moved left past whatever is in its way, but never left of `floor` (the end of the task
/// buttons). When it would have to go further, it stays at `left` and the room check finds no room.
fn clear_spot(left: i32, w: i32, gap: i32, others: &[(i32, i32)], floor: i32) -> i32 {
    let at = shift_left_of(left, w, gap, others);
    if at < floor { left } else { at }
}

/// Moves a strip of width `w` that would start at `left` further left until it overlaps none
/// of `others`, keeping `gap` px between them.
fn shift_left_of(mut left: i32, w: i32, gap: i32, others: &[(i32, i32)]) -> i32 {
    for _ in 0..16 {
        match others.iter().filter(|(a, b)| *a < left + w && *b > left).map(|(a, _)| *a).min() {
            Some(a) => left = a - gap - w,
            None => break,
        }
    }
    left
}

/// The hover card's animation: what it shows, where it ends up, and how far it slides.
#[derive(Default)]
struct CardAnim {
    /// Start of the running fade, None when it is at rest.
    at: Option<Instant>,
    /// Fading in (true) or out.
    showing: bool,
    /// On screen (or fading out).
    visible: bool,
    x: i32,
    y: i32,
    slide: i32,
    content: Option<Rc<CardContent>>,
    /// While switching devices: where the background started (x, width) and the previous card's
    /// content, fading out as the background glides to the new card.
    prev: Option<(i32, i32, Rc<CardContent>)>,
    /// Background drawn in the last frame (screen x, width): the next switch starts there.
    drawn: (i32, i32),
    /// Vertical taskbar: the card sits beside it, switches glide up / down (from `prev_y`, the
    /// screen y drawn when the switch started) and it slides in sideways.
    vertical: bool,
    prev_y: i32,
    drawn_y: i32,
    /// Height drawn when the switch started, and in the last frame: cards of different height
    /// (earbuds have two charts) glide from one height to the other.
    prev_h: i32,
    drawn_h: i32,
    bg: COLORREF,
    border: COLORREF,
    radius: i32,
    /// DPI scale of the monitor the card is on.
    scale: f32,
}

/// The card's bitmap and memory DC, kept while the card is open.
struct Surface {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Surface {
    fn new(w: i32, h: i32) -> Option<Self> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            match CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bmp) if !bits.is_null() => {
                    let old = SelectObject(dc, HGDIOBJ(bmp.0));
                    Some(Surface { dc, bmp, old, bits: bits.cast(), w, h })
                }
                _ => {
                    let _ = DeleteDC(dc);
                    None
                }
            }
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }

    /// Shows the top-left `size` of the bitmap at `pt` (screen coordinates) with opacity `alpha`.
    fn present(&self, hwnd: HWND, pt: POINT, size: SIZE, alpha: u8) {
        unsafe {
            let _ = GdiFlush();
            let src = POINT::default();
            let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = UpdateLayeredWindow(hwnd, None, Some(&pt), Some(&size), Some(self.dc), Some(&src), COLORREF(0), Some(&bf), ULW_ALPHA);
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bmp.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

const CARD_CLASS: windows::core::PCWSTR = w!("BatteryHub.Taskbar.Card");

/// The hover card: a layered, topmost popup owned by the main window. It takes the mouse (to pick
/// an hour on its chart) but is never activated.
fn create_card(owner: HWND) -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            CARD_CLASS,
            w!(""),
            WS_POPUP,
            0,
            0,
            1,
            1,
            Some(owner),
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default()
    }
}

/// The add-ons that are on, as the menu lists them: (id, name). The settings tell the
/// same order when a click comes back.
fn addon_menu_list() -> Vec<(String, String)> {
    use batteryhub::addons;
    let official = addons::OFFICIAL.iter().filter(|o| addons::installed(o.id) && addons::is_on(o.id)).filter_map(|o| Some((o.id.to_owned(), addons::about(o.id)?.1)));
    let others = addons::list().into_iter().filter(|a| addons::is_on(&a.id)).map(|a| (a.id, tr(&a.name)));
    official.chain(others).take(50).collect()
}

extern "system" fn card_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            // The "Modify DPI" menu belongs to the card.
            WM_MEASUREITEM | WM_DRAWITEM => LRESULT(handle_menu_message(hwnd, msg, wp, lp) as isize),
            WM_MOUSEMOVE => {
                with_app(|a| a.card_mouse());
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                with_app(|a| a.card_wheel((wp.0 >> 16) as u16 as i16 > 0));
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                with_app(|a| a.set_noise_hover(None));
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                // A click on the card ends an open in-place editor first (cancel), then a chip
                // switches the mouse to its stage.
                batteryhub::dpi_inline::close();
                with_app(|a| a.card_click());
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                // On a DPI chip: its "Modify DPI" menu; anywhere else the window's menu.
                batteryhub::dpi_inline::close();
                if let Some((main, vid, pid, target, value, key, anchor)) = with_app(|a| a.begin_card_dpi_menu()).flatten() {
                    let chosen = show_dpi_menu(main);
                    with_app(|a| a.card_menu = false);
                    if chosen {
                        batteryhub::dpi_inline::open(main, WM_DPI_DONE, vid, pid, target, value, key, anchor);
                    }
                } else {
                    show_menu(None);
                }
                LRESULT(0)
            }
            WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
                let hand = with_app(|a| a.card_dpi_cursor()).unwrap_or(false);
                SetCursor(LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).ok());
                LRESULT(1)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// WH_MOUSE_LL runs on the thread that installed it, from its message loop, so it can safely use
/// `with_app`. It is installed only while a card is waiting for an outside click.
extern "system" fn click_hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 && (wp.0 as u32 == WM_LBUTTONDOWN || wp.0 as u32 == WM_RBUTTONDOWN) {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() {
                with_app(|a| a.outside_click(pt));
            }
        }
        CallNextHookEx(None, code, wp, lp)
    }
}

/// Only for synchronous, same-thread owner-draw callbacks delivered by Win32.
///
/// # Safety
/// After the context checks, the caller relies on Win32 to supply an initialized structure
/// of the corresponding message type for the duration of the callback.
unsafe fn handle_menu_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
    use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODT_MENU};
    if wp.0 != 0 || lp.0 == 0 || !ui::owns_modern_menu(hwnd) || unsafe { InSendMessageEx(None) } != ISMEX_NOSEND {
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
            if let Some((width, height)) = ui::measure_menu_item(hwnd, data.itemData) {
                data.itemWidth = width;
                data.itemHeight = height;
                return true;
            }
            false
        }
        WM_DRAWITEM => {
            let ptr = lp.0 as *const DRAWITEMSTRUCT;
            if !ptr.is_aligned() {
                return false;
            }
            let item = unsafe { &*ptr };
            let opacity = menu_session::check_opacity(hwnd, HMENU(item.hwndItem.0), item.itemID);
            ui::draw_menu_item(hwnd, item, opacity)
        }
        _ => false,
    }
}

extern "system" fn strip_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            // The context menu is owned by the strip with an auto-hiding taskbar (menu_owner).
            WM_MENUSELECT => {
                menu_session::selection_changed(hwnd, wp, lp);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_INITMENUPOPUP => {
                menu_session::popup_opened(hwnd, wp);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            menu_session::WM_REFRESH_MENU => {
                menu_session::refresh_pending(hwnd);
                LRESULT(0)
            }
            WM_UNINITMENUPOPUP => {
                menu_session::popup_closed(hwnd, wp);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_MENUCHAR => menu_session::select_row(hwnd, wp, lp).unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp)),
            WM_MEASUREITEM | WM_DRAWITEM => LRESULT(handle_menu_message(hwnd, msg, wp, lp) as isize),
            WM_MOUSEMOVE => {
                with_app(|a| {
                    if a.moving.is_some() {
                        a.move_tick();
                    } else if a.pull.is_some() {
                        a.pull_step();
                    } else {
                        a.hover(hwnd, (lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                    }
                });
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                // Re-ordering or redrawing the strip can report a leave while the mouse is still
                // on it: then keep the card and track again, otherwise close it.
                let mut pt = POINT::default();
                let mut rc = RECT::default();
                let still_over = GetCursorPos(&mut pt).is_ok() && GetWindowRect(hwnd, &mut rc).is_ok() && PtInRect(&rc, pt).as_bool();
                if still_over {
                    with_app(|a| {
                        a.tracking = false;
                        let mut c = pt;
                        let _ = ScreenToClient(hwnd, &mut c);
                        a.tip_for = None;
                        a.hover(hwnd, c.x, c.y);
                    });
                } else {
                    with_app(|a| a.leave_strip());
                }
                LRESULT(0)
            }
            WM_MOUSEHOVER => {
                // The device's "Hover delay" ran out with the mouse still on it (#1198).
                with_app(|a| {
                    a.hover_settled(hwnd, (lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                });
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                // Right-click while moving: back to where it was.
                if with_app(|a| a.moving.is_some()).unwrap_or(false) {
                    with_app(|a| a.end_move(false));
                    return LRESULT(0);
                }
                with_app(|a| a.end_drag());
                if with_app(|a| a.sensor_kinds.get(&(hwnd.0 as isize)).is_some_and(|s| drawn::draws(s))) == Some(true) && float::drawn_menu(hwnd) {
                    return LRESULT(0);
                }
                show_menu(Some(hwnd));
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                with_app(|a| {
                    if a.moving.is_some() {
                        a.end_move(true);
                        a.drag_moved = true; // placing the widget is not a click on a device
                    } else {
                        a.start_drag(hwnd, (lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                    }
                });
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                with_app(|a| {
                    let moved = a.drag_moved;
                    if a.pull.take().is_some() {
                        if a.moving.is_some() {
                            a.end_move(true);
                        } else {
                            let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
                        }
                    }
                    a.end_drag();
                    if !moved {
                        a.click_device(hwnd, x, y);
                    }
                });
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                with_app(|a| {
                    a.drag = None;
                    a.pull = None;
                    a.drag_moved = true;
                    a.end_move(true);
                });
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let used = with_app(|a| {
                    let (mut pt, v) = (POINT { x: lp.0 as i16 as i32, y: (lp.0 >> 16) as i16 as i32 }, a.strip_vertical(hwnd));
                    let _ = ScreenToClient(hwnd, &mut pt);
                    let pos = if v { pt.y } else { pt.x };
                    let hit = a.view(hwnd).and_then(|v| v.hits.iter().find(|h| pos >= h.0 && pos < h.1).map(|h| h.2));
                    hit.and_then(|i| a.strip_device(hwnd, i)).map(|d| d.key)
                });
                if let Some(Some(key)) = used && addon_host::device_wheel(&key, (wp.0 >> 16) as u16 as i16 > 0) {
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => {
                batteryhub::window_results::open(hwnd);
                keep_timers_fast();
                batteryhub::addons::store::set_sender(addon_host::send_to);
                drawn::start(hwnd);
                batteryhub::input_method::init(hwnd, WM_INPUT_METHOD);
                LRESULT(0)
            }
            WM_POLL_DONE => {
                let Some(devices) = batteryhub::window_results::take(hwnd, msg, wp) else { return LRESULT(0) };
                with_app(|a| a.on_result(devices));
                show_welcome_once();
                offer_ps_bluetooth_once();
                LRESULT(0)
            }
            WM_SAME_NAME_PROMPT => {
                on_same_name_prompt();
                LRESULT(0)
            }
            WM_RESQUEEZE => {
                // To rings for lack of room, or back: pops in like the menu's switch.
                with_app(|a| {
                    a.paint();
                    let changed = std::mem::take(&mut *a.resqueezed.borrow_mut());
                    for strip in changed {
                        if IsWindowVisible(strip).as_bool() {
                            a.start_pop(strip, false);
                        }
                    }
                });
                LRESULT(0)
            }
            drawn::WM_FRAME => {
                let stale = drawn::take_stale();
                drawn::forget(&stale);
                with_app(|a| {
                    a.paint_drawn(&stale);
                    // The open card's picture came from an add-on in a process of its own.
                    let key = a.card_anim.content.as_ref().map(|c| c.key.clone());
                    if key.is_some_and(|k| drawn::owner_of_reading(&k).is_some_and(|id| stale.contains(&id))) {
                        a.refresh_open_card(true);
                    }
                });
                float::wake(&stale);
                LRESULT(0)
            }
            drawn::WM_CHANGED => {
                with_app(|a| {
                    if addon_host::LAYOUTS.swap(false, std::sync::atomic::Ordering::Relaxed) {
                        a.sensor_lays.borrow_mut().clear();
                    }
                    let changed = |a: &mut App| {
                        a.sync_addon_devices();
                        drawn::forget_icons();
                        a.sync_sensor_strips();
                        a.paint_sensors();
                        a.place();
                        a.place_sensors();
                    };
                    // An add-on that was switched off or uninstalled leaves no gap either.
                    if a.lost_an_add_on() { a.keeping_rows(changed) } else { changed(a) }
                });
                float::wake_own();
                // A reading that came or went has a row in the settings.
                batteryhub::dashboard::preferences::changed();
                LRESULT(0)
            }
            drawn::WM_READ => {
                with_app(App::on_readings);
                LRESULT(0)
            }
            WM_INPUT_METHOD => {
                if let Some(reading) = batteryhub::window_results::take::<batteryhub::input_method::InputMethodReading>(hwnd, msg, wp) {
                    with_app(|a| a.on_input_method(reading));
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_TRAY_OVERFLOW => {
                with_app(|a| a.check_tray_overflow());
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_CARD => {
                with_app(|a| a.card_step());
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_NOISE => {
                with_app(|a| a.noise_read_due());
                LRESULT(0)
            }
            WM_NOISE_DONE => {
                if let Some(answer) = batteryhub::window_results::take::<noise::Answer>(hwnd, msg, wp) {
                    with_app(|a| a.on_noise_answer(answer));
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_CARD_AGE => {
                let _ = KillTimer(Some(hwnd), TIMER_CARD_AGE);
                with_app(|a| a.refresh_open_card(false));
                LRESULT(0)
            }
            WM_TIMER => {
                if wp.0 == TIMER_PLACE {
                    one_version::watch(hwnd);
                    with_app(|a| float::settle_off(a));
                }
                with_app(|a| match wp.0 {
                    TIMER_POLL => {
                        if !a.game_pause(paused_for_game()) {
                            a.start_poll();
                        }
                    }
                    TIMER_DEVCHANGE => {
                        let _ = KillTimer(Some(hwnd), TIMER_DEVCHANGE);
                        a.devchange = true;
                        if !a.game_pause(paused_for_game()) {
                            a.start_poll();
                        }
                    }
                    TIMER_QUICK => {
                        // Was the last idle reset our own read or the user? Decide before reading
                        // again, so a PC whose only "input" is BatteryHub's may sleep (#1244).
                        if let Some((_, last_input)) = input_clock() {
                            let settled = a.quiet.settle(last_input);
                            batteryhub::device::set_quiet(settled);
                        }
                        if !a.game_pause(paused_for_game()) {
                            a.start_quick();
                        }
                    }
                    TIMER_VIBRATION => {
                        let _ = KillTimer(Some(hwnd), TIMER_VIBRATION);
                        if a.vibrations.next_deadline().is_some() {
                            a.poll_for_vibration(paused_for_game());
                        }
                    }
                    TIMER_NOTIFY => {
                        a.end_notify();
                        a.show_next_low();
                    }
                    TIMER_AWAY => a.away_step(),
                    TIMER_SLIDE | TIMER_CHARGE | TIMER_BADGE => a.paint(),
                    TIMER_RING_CHARGE => a.paint_levels(),
                    TIMER_MIRROR_IN => a.mirror_in_step(),
                    TIMER_EXIT => {
                        let _ = KillTimer(Some(a.main), TIMER_EXIT);
                        let _ = DestroyWindow(a.main);
                    }
                    TIMER_MOVE => a.move_tick(),
                    TIMER_LEFT_PROBE => {
                        a.left_probes = a.left_probes.saturating_sub(1);
                        if a.left_probes == 0 {
                            let _ = KillTimer(Some(hwnd), TIMER_LEFT_PROBE);
                        }
                        batteryhub::tray_probe::left_refresh_soon();
                        a.place();
                        for i in 0..a.mirrors.len() {
                            a.place_mirror_at(i);
                        }
                        for (bar, strip) in a.sensor_strips.clone() {
                            a.place_widget(bar, strip);
                        }
                    }
                    TIMER_UPDATED => {
                        let _ = KillTimer(Some(hwnd), TIMER_UPDATED);
                        if let Some(old) = a.updated_from.take() {
                            let text = trf(
                                "Update finished.\n\nBatteryHub was updated:  {old}  ->  {new}\n\nYour settings and autostart were kept.",
                                &[("old", &batteryhub::install::label_of(&old)), ("new", &batteryhub::install::version_label())],
                            );
                            batteryhub::window_results::spawn(hwnd, WM_SHOW_UPDATED, move || text);
                        }
                    }
                    TIMER_FIRST_POLL => {
                        let _ = KillTimer(Some(hwnd), TIMER_FIRST_POLL);
                        a.start_poll();
                    }
                    TIMER_AUTO_UPDATE => {
                        let _ = KillTimer(Some(hwnd), TIMER_AUTO_UPDATE);
                        auto_check(hwnd);
                    }
                    TIMER_BTWATCH => {
                        // Bluetooth connect / disconnect does not add or remove device nodes, so
                        // Windows sends no device-change message for it: compare a signature.
                        if refresh_on_change() && !paused_for_game() {
                            let sig = batteryhub::drivers::bluetooth::connection_signature();
                            if sig != a.bt_sig {
                                a.bt_sig = sig;
                                SetTimer(Some(hwnd), TIMER_DEVCHANGE, 1500, None);
                            }
                        }
                    }
                    _ => a.tick(),
                });
                LRESULT(0)
            }
            // A device was plugged in / removed (USB receiver, cable, Bluetooth link) or the PC woke
            // up: read again once things settle, if the user left that option on.
            // A device was plugged in or removed (HID interface arrival / removal, or any device
            // node change): read again once things settle, if the user left that option on.
            WM_DEVICECHANGE_MSG if matches!(wp.0, DBT_DEVNODES_CHANGED | DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE) => {
                if wp.0 == DBT_DEVICEREMOVECOMPLETE {
                    with_app(|a| a.vibrations.cancel_active());
                }
                batteryhub::drivers::bluetooth::forget_paired(); // paired devices are device nodes
                if refresh_on_change() {
                    SetTimer(Some(hwnd), TIMER_DEVCHANGE, 1500, None);
                }
                LRESULT(1)
            }
            WM_QUICK_DONE => {
                let Some(result) = batteryhub::window_results::take(hwnd, msg, wp) else { return LRESULT(0) };
                with_app(|a| a.on_quick_read(result));
                LRESULT(0)
            }
            WM_DPI_DONE => {
                if let Some((key, hw, dpi)) = batteryhub::window_results::take(hwnd, msg, wp) {
                    with_app(|a| {
                        if a.on_dpi_done(key, hw, dpi) {
                            a.send_to_dashboards();
                        }
                    });
                }
                LRESULT(0)
            }
            WM_DPI_WRITE_DONE => {
                let Some(DpiWriteResult { key, hw, dpi, missing_saved_stages, requester, requester_pid, ticket }) = batteryhub::window_results::take(hwnd, msg, wp) else {
                    return LRESULT(0);
                };
                let outcome = with_app(|a| {
                    if missing_saved_stages && a.devices.get(&key).is_some_and(|d| d.status.hw == Some(hw)) {
                        return batteryhub::dashboard::DPI_WRITE_NEEDS_STAGE;
                    }
                    let confirmed = a.on_dpi_done(key, hw, dpi);
                    if confirmed {
                        a.send_to_dashboards();
                    }
                    isize::from(confirmed)
                })
                .unwrap_or_default();
                // The dashboard may have been closed before the receiver answered.
                let requester = HWND(requester as *mut _);
                let mut pid = 0;
                GetWindowThreadProcessId(requester, Some(&mut pid));
                if pid == requester_pid {
                    let _ = PostMessageW(Some(requester), batteryhub::dashboard::WM_DASH_DPI_WRITE_DONE, WPARAM(ticket as usize), LPARAM(outcome));
                }
                LRESULT(0)
            }
            WM_MOUSE_SETTING_DONE => {
                if let Some(MouseSettingResult { setting, reading, key, hw, requester, requester_pid, ticket }) = batteryhub::window_results::take(hwnd, msg, wp) {
                    let requester = HWND(requester as *mut _);
                    let mut pid = 0;
                    GetWindowThreadProcessId(requester, Some(&mut pid));
                    if pid == requester_pid && batteryhub::dashboard::shows_device(requester, &key) {
                        let still_live = with_app(|a| a.devices.get(&key).is_some_and(|d| d.status.hw == Some(hw) && d.status.connected && !d.status.asleep))
                            .unwrap_or(false);
                        let value = if still_live { reading } else { MouseSettingReading::Failed };
                        // Who controls the mouse decides what it lets the tab change: keep the
                        // tray's copy in step, so the next DPI or rate write is not refused.
                        if setting == MouseSetting::HostControl
                            && let MouseSettingReading::Confirmed(v) = value
                        {
                            with_app(|a| {
                                if let Some(caps) = a.devices.get_mut(&key).and_then(|d| d.status.mouse.as_mut()) {
                                    batteryhub::drivers::mouse::apply_host_control(caps, v == batteryhub::drivers::mouse::CONTROL_APP);
                                }
                            });
                        }
                        let _ = PostMessageW(Some(requester), setting.done_message(), WPARAM(ticket as usize), LPARAM(value.encode()));
                    }
                }
                LRESULT(0)
            }
            WM_RAPOO_PUSH => {
                if let Some(status) = batteryhub::drivers::rapoo::cached_mt760() {
                    with_app(|a| a.on_live_push(status));
                }
                LRESULT(0)
            }
            WM_FOREGROUND => {
                float::front_changed();
                with_app(|a| {
                    if a.show_input_method {
                        batteryhub::input_method::wake();
                    }
                    a.check_tray_overflow();
                    if a.poll_skipped {
                        a.game_pause(paused_for_game());
                    }
                    if a.strip_popup {
                        a.place();
                    }
                    if !a.mirrors.is_empty() || !a.sensor_strips.is_empty() {
                        a.sync_mirrors();
                    }
                });
                LRESULT(0)
            }
            float::WM_PACE => {
                with_app(|a| a.glide_step());
                float::paced(hwnd.0 as isize);
                LRESULT(0)
            }
            WM_TRAY_PROBED => {
                with_app(|a| {
                    if a.align_left {
                        a.place();
                    }
                    a.sync_mirrors();
                });
                LRESULT(0)
            }
            WM_SHOW_UPDATED => {
                // Shown outside the timer handler, so the app is not borrowed while the box is open.
                if let Some(text) = batteryhub::window_results::take::<String>(hwnd, msg, wp) {
                    message(hwnd, &text, MB_OK | MB_ICONINFORMATION);
                }
                LRESULT(0)
            }
            WM_AUTO_CHECKED => {
                let Some(code) = batteryhub::window_results::take::<Option<i32>>(hwnd, msg, wp) else { return LRESULT(0) };
                match code {
                    Some(0) => {}
                    Some(2) => check_for_updates(hwnd, true),
                    _ => retry_auto_update(hwnd),
                }
                LRESULT(0)
            }
            WM_UPDATE_CHECKED => {
                if let Some(check) = batteryhub::window_results::take(hwnd, msg, wp) {
                    on_update_checked(hwnd, check);
                }
                LRESULT(0)
            }
            WM_UPDATE_DOWNLOADED => {
                if let Some(result) = batteryhub::window_results::take(hwnd, msg, wp) {
                    on_update_downloaded(hwnd, result);
                }
                LRESULT(0)
            }
            WM_TRAY if wp.0 as u32 & 0xF000_0000 == NOTIFY_UID => {
                // The low-battery notification closed or was clicked: its icon goes.
                const NIN_BALLOONHIDE: u32 = 0x403;
                const NIN_BALLOONTIMEOUT: u32 = 0x404;
                const NIN_BALLOONUSERCLICK: u32 = 0x405;
                if matches!((lp.0 & 0xFFFF) as u32, NIN_BALLOONHIDE | NIN_BALLOONTIMEOUT | NIN_BALLOONUSERCLICK) {
                    with_app(|a| {
                        if wp.0 as u32 == a.notify_uid {
                            a.end_notify();
                            a.show_next_low();
                        }
                    });
                }
                LRESULT(0)
            }
            WM_TRAY => {
                // Explorer *sends* this one. A menu opened inside it has its drawing messages
                // refused as sent ones by the owner-draw handler and comes up empty, so it is
                // opened once this message is done.
                if matches!((lp.0 & 0xFFFF) as u32, WM_RBUTTONUP | WM_CONTEXTMENU) {
                    let _ = PostMessageW(Some(hwnd), WM_TRAY_MENU, WPARAM(0), LPARAM(0));
                }
                LRESULT(0)
            }
            WM_TRAY_MENU => {
                show_menu(None);
                LRESULT(0)
            }
            batteryhub::dashboard::preferences::REQUEST => {
                panel_settings::respond(HWND(wp.0 as *mut _), HWND(lp.0 as *mut _));
                LRESULT(0)
            }
            WM_MENUSELECT => {
                menu_session::selection_changed(hwnd, wp, lp);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_INITMENUPOPUP => {
                menu_session::popup_opened(hwnd, wp);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            menu_session::WM_REFRESH_MENU => {
                menu_session::refresh_pending(hwnd);
                LRESULT(0)
            }
            WM_UNINITMENUPOPUP => {
                menu_session::popup_closed(hwnd, wp);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_MENUCHAR => menu_session::select_row(hwnd, wp, lp).unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp)),
            WM_MEASUREITEM | WM_DRAWITEM => LRESULT(handle_menu_message(hwnd, msg, wp, lp) as isize),
            WM_COPYDATA => {
                // Requests from a dashboard. Hardware commands always resolve against live devices.
                let cds = &*(lp.0 as *const windows::Win32::System::DataExchange::COPYDATASTRUCT);
                if cds.dwData == batteryhub::dashboard::COPY_ADDON_SET && !cds.lpData.is_null() {
                    let data = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    // A change for an add-on to keep: it goes to the add-on, which writes its own file.
                    let sent = batteryhub::dashboard::decode_addon_set(data).is_some_and(|(id, line)| addon_host::send_to(&id, &line));
                    return LRESULT(sent as isize);
                } else if cds.dwData == batteryhub::dashboard::COPY_MOVE_DEVICE && !cds.lpData.is_null() {
                    let data = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    let moved = batteryhub::dashboard::decode_device_move(data)
                        .is_some_and(|(from, to)| with_app(|a| a.move_dashboard_device(from, to)).unwrap_or(false));
                    return LRESULT(moved as isize);
                } else if cds.dwData == batteryhub::dashboard::COPY_RESET && !cds.lpData.is_null() {
                    let key = String::from_utf8_lossy(std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize)).to_string();
                    let reset = with_app(|a| a.reset_history(&key).is_ok()).unwrap_or(false);
                    return LRESULT(reset as isize);
                } else if cds.dwData == batteryhub::dashboard::COPY_DELETE && !cds.lpData.is_null() {
                    let key = String::from_utf8_lossy(std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize)).to_string();
                    let deleted = with_app(|a| a.delete_device(&key)).unwrap_or(false);
                    return LRESULT(if deleted { batteryhub::dashboard::COPY_DELETED as isize } else { 0 });
                } else if cds.dwData == batteryhub::dashboard::COPY_RESET_ICON && !cds.lpData.is_null() {
                    let key = String::from_utf8_lossy(std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize)).to_string();
                    reset_icon(&key);
                } else if cds.dwData == batteryhub::dashboard::COPY_DPI_STAGE && !cds.lpData.is_null() {
                    let data = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    let started = batteryhub::dashboard::decode_dpi_stage_request(data)
                        .is_some_and(|(key, token)| with_app(|a| a.start_dpi_stage(key, token)).unwrap_or(false));
                    return LRESULT(started as isize);
                } else if cds.dwData == batteryhub::dashboard::COPY_DPI_VALUE && !cds.lpData.is_null() {
                    let data = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    let started = batteryhub::dashboard::decode_dpi_value_request(data)
                        .is_some_and(|(key, token, value)| with_app(|a| a.start_dpi_change(key, token, Some(value))).unwrap_or(false));
                    return LRESULT(started as isize);
                } else if cds.dwData == batteryhub::dashboard::COPY_DPI_WRITE && !cds.lpData.is_null() {
                    let data = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    let started = batteryhub::dashboard::decode_dpi_write_request(data).is_some_and(|(key, ticket, count, change)| {
                        with_app(|a| a.start_dpi_write(key, count, HWND(wp.0 as *mut _), ticket, change)).unwrap_or(false)
                    });
                    return LRESULT(if started { batteryhub::dashboard::COPY_DPI_WRITE_STARTED as isize } else { 0 });
                } else if cds.dwData == batteryhub::dashboard::COPY_MOUSE_SETTING && !cds.lpData.is_null() {
                    let data = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    let started = batteryhub::dashboard::decode_mouse_setting_request(data).is_some_and(|request| {
                        with_app(|a| a.start_mouse_setting_request(HWND(wp.0 as *mut _), request)).unwrap_or(false)
                    });
                    return LRESULT(if started { batteryhub::dashboard::COPY_MOUSE_SETTING_STARTED as isize } else { 0 });
                } else if cds.dwData == batteryhub::dashboard::COPY_SOUND && !cds.lpData.is_null() {
                    let data = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    let started = batteryhub::drivers::sony_mdr::owner::Request::decode(data)
                        .is_some_and(|request| with_app(|a| a.noise_for_dashboard(HWND(wp.0 as *mut _), request)).unwrap_or(false));
                    return LRESULT(if started { batteryhub::dashboard::COPY_SOUND_STARTED as isize } else { 0 });
                } else if cds.dwData == batteryhub::dashboard::COPY_SONY_REPORT && !cds.lpData.is_null() && cds.cbData <= 1024 {
                    let data = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    if let Ok(key) = std::str::from_utf8(data)
                        && batteryhub::dashboard::shows_device(HWND(wp.0 as *mut _), key)
                        && with_app(|a| a.devices.get(key).is_some_and(|t| t.status.sony || t.status.noise.is_some())).unwrap_or(false)
                        && batteryhub::dashboard::copy_sony_report(hwnd, key)
                    {
                        return LRESULT(batteryhub::dashboard::COPY_SOUND_STARTED as isize);
                    }
                    return LRESULT(0);
                } else if cds.dwData == batteryhub::dashboard::COPY_SOUND_ABILITY && !cds.lpData.is_null() {
                    use batteryhub::drivers::sony_mdr::{noise::Error, owner};
                    let data = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    let caps = std::str::from_utf8(data).ok().and_then(owner::caps);
                    return LRESULT(owner::Reply { result: Err(Error::Unavailable), caps }.pack() as isize);
                } else if cds.dwData == batteryhub::dashboard::widget_overview::COPY_WIDGETS && !cds.lpData.is_null() && cds.cbData <= 256 {
                    let data = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    if let Ok(text) = std::str::from_utf8(data) {
                        with_app(|a| float::command(a, text));
                    }
                } else if cds.dwData == batteryhub::dashboard::COPY_HELLO {
                    // A dashboard just opened: it gets every device right away (its device bar).
                    with_app(|a| a.send_to_dashboards());
                }
                LRESULT(1)
            }
            WM_HISTORY_SAVED => {
                with_app(|a| a.finish_history_save());
                LRESULT(0)
            }
            // Sign-out, restart or shutdown: write the history before the process is ended.
            WM_ENDSESSION if wp.0 != 0 => {
                with_app(|a| {
                    a.stop_alerts();
                    a.save_history_now();
                });
                LRESULT(0)
            }
            WM_POWERBROADCAST if wp.0 == PBT_APMSUSPEND => {
                with_app(|a| {
                    a.stop_alerts();
                    a.save_history_now();
                });
                LRESULT(1)
            }
            WM_POWERBROADCAST if wp.0 == PBT_APMRESUMEAUTOMATIC => {
                with_app(|a| a.alerts_suspended = false);
                if refresh_on_change() {
                    SetTimer(Some(hwnd), TIMER_DEVCHANGE, 5000, None);
                }
                LRESULT(1)
            }
            WM_TIMECHANGE => {
                batteryhub::dashboard::time_zone_changed();
                with_app(|a| {
                    a.card_cache.clear();
                    a.refresh_open_card(false);
                });
                LRESULT(0)
            }
            WM_SETTINGCHANGE | WM_DISPLAYCHANGE => {
                with_app(|a| {
                    a.refresh_settings(); // light/dark taskbar
                    a.paint(); // or DPI changed
                });
                LRESULT(0)
            }
            WM_DESTROY => {
                batteryhub::window_results::close(hwnd);
                batteryhub::input_method::set_enabled(false);
                with_app(|a| {
                    a.stop_alerts();
                    a.save_history_now();
                    a.end_notify();
                    a.tray_space.clear(a.main);
                    if !a.strip.0.is_null() {
                        let _ = DestroyWindow(a.strip);
                    }
                    a.remove_tray();
                    if let Some(icon) = a.app_icon.take() {
                        let _ = Shell_NotifyIconW(NIM_DELETE, &a.tray_data(APP_UID));
                        let _ = DestroyIcon(icon);
                    }
                    for (_, f) in a.ring_fonts.drain(..) {
                        let _ = DeleteObject(HGDIOBJ(f.0));
                    }
                });
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => {
                let (tc, nm, sh) = with_app(|a| (a.taskbar_created, a.names_msg, a.shell_msg)).unwrap_or((0, 0, 0));
                if sh != 0 && msg == sh {
                    // A window opened or closed: its task button comes or goes, so with the widget
                    // next to the taskbar icons, look again soon (the button animates in).
                    let code = (wp.0 & 0x7FFF) as u32;
                    if code == HSHELL_WINDOWCREATED || code == HSHELL_WINDOWDESTROYED {
                        with_app(|a| {
                            if !a.vertical && !a.fallback {
                                // A widget beside the icons follows them, so it looks several
                                // times. Next to the clock the buttons matter only if they reach
                                // it: one look, once the new one has animated in.
                                let follows = std::iter::once(a.strip)
                                    .chain(a.mirrors.iter().chain(&a.sensor_strips).map(|m| m.1))
                                    .any(|strip| a.layout_of(strip).side != SIDE_RIGHT);
                                let (looks, every) = if follows { (LEFT_PROBES, 200) } else { (1, 900) };
                                a.left_probes = looks;
                                SetTimer(Some(hwnd), TIMER_LEFT_PROBE, every, None);
                            }
                        });
                    }
                    return LRESULT(0);
                }
                if nm != 0 && msg == nm {
                    with_app(|a| a.reload_names());
                    return LRESULT(0);
                }
                if tc != 0 && msg == tc {
                    // Explorer restarted. The 1 s timer may already have put a new strip on the new
                    // taskbar, so the strip is not thrown away blindly (that left a second, orphaned
                    // strip behind): tick() keeps a live one and recreates a dead one. Fallback
                    // icons have to be added again.
                    with_app(|a| {
                        a.last_place = Default::default();
                        a.painted_for = Default::default();
                        for (_, icon) in std::mem::take(&mut a.tray).into_values() {
                            let _ = DestroyIcon(icon);
                        }
                        if let Some(icon) = a.app_icon.take() {
                            let _ = DestroyIcon(icon);
                        }
                        a.tray_space = Default::default();
                        a.tick();
                        if a.fallback {
                            a.sync_tray();
                        }
                        a.sync_app_icon();
                    });
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
    }
}

fn main() {
    #[cfg(debug_assertions)]
    batteryhub::util::settings_of_a_test();
    unsafe {
        // What an add-on does with administrator rights (src/addons/admin.rs).
        if let Some(args) = batteryhub::addons::admin::asked() {
            std::process::exit(batteryhub::addons::admin::run(&args));
        }
        // `--addon <id>`: an official add-on in isolation, started by the running BatteryHub.
        if std::env::args().nth(1).as_deref() == Some("--addon") {
            official::serve(&std::env::args().nth(2).unwrap_or_default());
            return;
        }
        // On the taskbar the add-ons bring their texts when they start, after the devices' widget is
        // there (`addon_host::start`): loading them takes as much as all the rest.
        batteryhub::i18n::WITH_ADDONS.store(std::env::args().len() > 1, std::sync::atomic::Ordering::Relaxed);
        batteryhub::i18n::set_language(&language_choice());
        // `--report`: only the "Request support for a device" window (also while BatteryHub runs).
        if std::env::args().any(|a| a == "--report" || a == "--feedback") {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            batteryhub::report_window::run_standalone();
            return;
        }
        // `--releases`: the Help menu's list, fetched in a process that ends right after.
        if std::env::args().any(|a| a == "--releases") {
            fetch_releases();
            return;
        }
        // `--update-check`: the automatic check, in a process that ends right after.
        if std::env::args().any(|a| a == "--update-check") {
            std::process::exit(update_check_code(&batteryhub::update::check()));
        }
        // `--listen VID:PID`: diagnostic recording of a device's HID reports (see listen.rs).
        let args: Vec<String> = std::env::args().collect();
        // `--dashboard <tab> <device>` / `--rename <device>`: windows opened from the device menu,
        // each in its own short-lived process.
        if args.get(1).is_some_and(|a| a == "--keyboard") {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            batteryhub::dashboard::run_keyboard();
            return;
        }
        // Open only the headphone dashboard, even when a taskbar instance is already running.
        if args.get(1).is_some_and(|a| a == "--headphones") {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            if let Some(mut status) = batteryhub::drivers::sony_mdr::owner::single_pair() {
                status.noise = batteryhub::dashboard::noise_ability(&status.key);
                let line = batteryhub::dashboard::encode_live_status(&status, &status.name);
                batteryhub::dashboard::run_standalone(&["3".into(), line]);
            } else {
                let msg = windows::core::HSTRING::from(tr("Connect one pair of Sony headphones via Bluetooth and try again."));
                let _ = MessageBoxW(None, &msg, w!("BatteryHub"), MB_OK | MB_ICONINFORMATION);
            }
            return;
        }
        if let Some(i) = args.iter().position(|a| a == "--dashboard") {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            batteryhub::dashboard::run_standalone(&args[i + 1..]);
            return;
        }
        if let Some(i) = args.iter().position(|a| a == "--rename") {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            batteryhub::rename::run_standalone(&args[i + 1..]);
            return;
        }
        if let Some(i) = args.iter().position(|a| a == "--listen") {
            batteryhub::listen::run(args.get(i + 1).map(|s| s.as_str()));
            return;
        }
        // One instance only (diagnostic runs with BH_DEBUG may start a second one for testing).
        // GetLastError must be read right after CreateMutexW: reading an environment variable that
        // is not set overwrites it (ERROR_ENVVAR_NOT_FOUND), which used to let every copy start.
        let _mutex = CreateMutexW(None, true, w!("Local\\BatteryHub.Taskbar"));
        let already_running = GetLastError() == ERROR_ALREADY_EXISTS;
        let second_ok = std::env::var_os("BH_DEBUG").is_some() || std::env::var_os("BH_SECOND_INSTANCE").is_some();
        if already_running && !second_ok {
            return;
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if !one_version::settle() {
            return;
        }
        batteryhub::applog::init();
        init_welcome();
        watch_memory();

        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let arrow = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        for (class, proc_) in
            [(MAIN_CLASS, main_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT), (STRIP_CLASS, strip_proc), (CARD_CLASS, card_proc)]
        {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: hinst.into(),
                hCursor: arrow,
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
        let Ok(main) = CreateWindowExW(WS_EX_TOOLWINDOW, MAIN_CLASS, w!("BatteryHub Taskbar"), WS_POPUP, 0, 0, 0, 0, None, None, Some(hinst.into()), None)
        else {
            return;
        };
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        // Arrival / removal of any HID device (USB receivers, cables, Bluetooth HID links) is
        // reported to this window even though it is hidden.
        let mut filter = DEV_BROADCAST_DEVICEINTERFACE_W {
            dbcc_size: size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
            dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
            dbcc_classguid: windows::Win32::Devices::HumanInterfaceDevice::HidD_GetHidGuid(),
            ..Default::default()
        };
        let _ = RegisterDeviceNotificationW(HANDLE(main.0), &mut filter as *mut _ as *const c_void, DEVICE_NOTIFY_WINDOW_HANDLE);
        with_app(|a| {
            a.main = main;
            a.taskbar_created = taskbar_created;
            if RegisterShellHookWindow(main).as_bool() {
                a.shell_msg = RegisterWindowMessageW(w!("SHELLHOOK"));
            }
            a.refresh_settings();
            a.create_tooltip();
            a.history = batteryhub::history::History::load(EDITION, SETTINGS_KEY);
            a.names = settings::names(SETTINGS_KEY);
            a.merged = settings::merged_targets(SETTINGS_KEY);
            a.hidden = settings::hidden(SETTINGS_KEY);
            a.saved_order = settings::order(SETTINGS_KEY);
            a.names_msg = batteryhub::rename::names_changed_message();
            a.kept = settings::kept(SETTINGS_KEY);
            a.seed_kept();
            a.seed_last_shown();
            // The only owner of every Sony pair's channel: answers and changes come to this window.
            batteryhub::drivers::sony_mdr::owner::log_to(batteryhub::drivers::sony_mdr::timing::path(EDITION));
            if let Some(target) = batteryhub::window_results::target(main) {
                use batteryhub::drivers::sony_mdr::owner::{Reply, on_seen};
                on_seen(move |key, reading| {
                    let reply = Reply { result: Ok(*reading), caps: None };
                    target.post(WM_NOISE_DONE, noise::Answer { key: key.to_string(), reply, to: noise::For::Nobody });
                });
            }
            let push_hwnd = main.0 as isize;
            batteryhub::drivers::rapoo::on_push(move || {
                let _ = PostMessageW(Some(HWND(push_hwnd as *mut c_void)), WM_RAPOO_PUSH, WPARAM(0), LPARAM(0));
            });
            // BH_FORCE_FALLBACK (diagnostics): start with notification-area icons. Otherwise the
            // fallback is decided by tick() after FALLBACK_AFTER_TICKS, so a taskbar that is not
            // ready yet at sign-in does not make icons flash up for a second.
            if std::env::var_os("BH_FORCE_FALLBACK").is_some() || a.icons_mode {
                a.set_fallback(true);
            } else if a.ensure_strip() {
                // Copies for other monitors right away (not at the first timer tick), so the
                // widget appears on all taskbars together as soon as their places are known.
                a.sync_mirrors();
            }
            a.bt_sig = batteryhub::drivers::bluetooth::connection_signature();
        });
        SetTimer(Some(main), TIMER_FIRST_POLL, 600, None);
        SetTimer(Some(main), TIMER_POLL, refresh_minutes() * 60_000, None);
        SetTimer(Some(main), TIMER_PLACE, 1000, None);
        // Copies hide over full-screen windows at once, not only at the next placement tick.
        let _ = windows::Win32::UI::Accessibility::SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(foreground_changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        SetTimer(Some(main), TIMER_BTWATCH, 3000, None);
        SetTimer(Some(main), TIMER_QUICK, DPI_PANEL_MS, None);
        if auto_update() {
            SetTimer(Some(main), TIMER_AUTO_UPDATE, AUTO_UPDATE_DELAY_MS, None);
        }
        // The Help menu's latest releases, asked for soon, so they are there the first time the
        // menu opens (not "Loading..."). It starts a process: not while everything else starts.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(8));
            recent_releases();
        });
        // Started by the setup after a new installation: say once that BatteryHub is free (people
        // were found selling it). Its own thread, so the strip keeps working while it is open.
        if batteryhub::util::reg_get_string(SETTINGS_KEY, "FreeNotice").is_some() {
            batteryhub::util::reg_delete_value(SETTINGS_KEY, "FreeNotice");
            std::thread::spawn(|| {
                free_notice();
                silent_update_question();
            });
        }
        // Autostart is on but cannot work (marked to run as administrator): say so once, as the
        // user had to start BatteryHub by hand to see it.
        if ui::autostart_enabled(autostart_name())
            && autostart_blocked()
            && batteryhub::util::reg_get_dword(SETTINGS_KEY, "AdminAutostartNotice").is_none()
        {
            save_dword("AdminAutostartNotice", 1);
            std::thread::spawn(admin_autostart_notice);
        }
        // Started by the setup after an update: say so once.
        if let Some(old) = batteryhub::util::reg_get_string(SETTINGS_KEY, "UpdatedFrom") {
            batteryhub::util::reg_delete_value(SETTINGS_KEY, "UpdatedFrom");
            if batteryhub::install::label_of(&old) != batteryhub::install::version_label() {
                with_app(|a| a.updated_from = Some(old));
                SetTimer(Some(main), TIMER_UPDATED, 2000, None);
            }
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            // Tab / Enter / Esc in the "Request support for a device" window.
            if batteryhub::report_window::pre_translate(&msg) {
                continue;
            }
            // Enter saves / Esc closes the in-place DPI editor.
            if batteryhub::dpi_inline::pre_translate(&msg) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        with_app(|a| a.stop_watching_clicks());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_blurred_dot_spreads_evenly() {
        let (w, h) = (31, 21);
        let mut img = vec![0u32; w * h];
        for i in 0..9 {
            img[(9 + i / 3) * w + 14 + i % 3] = 0xFF80_FF40;
        }
        let out = super::pop_pixels(&img, w, h, 1.0, 2, 1.0);
        for y in 0..h {
            for x in 0..w {
                assert_eq!(out[y * w + x], out[(h - 1 - y) * w + w - 1 - x], "{x} {y}");
            }
        }
        // The middle has the most of it, all channels in their places; far away there is nothing.
        let mid = out[10 * w + 15];
        let ch = |i: u32| mid >> (8 * i) & 0xFF;
        assert!(ch(3) > 40 && ch(3) == ch(1) && ch(2).abs_diff(ch(3) / 2) <= 2 && ch(0).abs_diff(ch(3) / 4) <= 2, "{mid:08X}");
        assert_eq!((out[0], out[10 * w + 2]), (0, 0));
        // Made smaller: its edge pulls in, nothing comes from outside.
        let full = vec![0xFFFF_FFFFu32; w * h];
        let small = super::pop_pixels(&full, w, h, 0.5, 0, 1.0);
        assert_eq!((small[0], small[10 * w + 15]), (0, 0xFFFF_FFFF));
    }

    #[test]
    fn a_popped_picture_keeps_its_colours() {
        use super::pop_pixels;
        let (w, h) = (40, 30);
        let img = vec![0xFF20_4080u32; w * h];
        assert_eq!(pop_pixels(&img, w, h, 1.0, 0, 1.0), img);
        // Scaled up, blurred or both: the middle is still the same colour.
        for (k, blur) in [(1.1, 0), (0.9, 0), (1.0, 3), (1.05, 2)] {
            let out = pop_pixels(&img, w, h, k, blur, 1.0);
            let mid = out[15 * w + 20];
            for i in 0..4 {
                let (a, b) = ((mid >> (8 * i)) & 0xFF, (img[0] >> (8 * i)) & 0xFF);
                assert!(a.abs_diff(b) <= 1, "k {k} blur {blur}: {mid:08X}");
            }
        }
        // Faded to half: every channel halves.
        assert_eq!(pop_pixels(&img, w, h, 1.0, 0, 0.5)[0], 0x8010_2040);
        // Shrunk: the corners become clear.
        assert_eq!(pop_pixels(&img, w, h, 0.8, 0, 1.0)[0], 0);
    }

    #[test]
    fn a_dragged_widget_changes_places_and_rows_stay_closed() {
        use super::arrange;
        let icons = [(400, 600)];
        // Four in a row at the left end; the first one dragged.
        let was = [(0, 44)];
        let rest = [(44, 44), (88, 44), (132, 58)];
        let at = |x| arrange(x, 44, &was, &rest, &icons, 1000, 10, None);
        assert_eq!(at(0), (0, vec![44, 88, 132]));
        // Half a place on: they swap, the row stays where it was without a hole.
        assert_eq!(at(21), (0, vec![44, 88, 132]));
        assert_eq!(at(30), (44, vec![0, 88, 132]));
        assert_eq!(at(150), (146, vec![0, 44, 88]));
        // Near the middle of two places it keeps the one it has.
        let held = |x, now| arrange(x, 44, &was, &rest, &icons, 1000, 10, Some(now)).0;
        assert_eq!((held(21, 0), held(24, 0), held(24, 44), held(21, 44)), (0, 0, 44, 44));
        assert_eq!((held(30, 0), held(14, 44)), (44, 0));
        // Away from it: it stays where it is let go and the row closes.
        assert_eq!(at(250), (250, vec![0, 44, 88]));
        // Close to the icons: it joins them.
        assert_eq!(at(350), (356, vec![0, 44, 88]));
        // Over the icons: the nearer side of them.
        assert_eq!(at(440), (356, vec![0, 44, 88]));
        assert_eq!(at(540), (600, vec![0, 44, 88]));
        // Into a row by the clock: it opens towards the free side.
        let clock = [(912, 44), (956, 44)];
        assert_eq!(arrange(930, 44, &was, &clock, &icons, 1000, 10, None), (912, vec![868, 956]));
        assert_eq!(arrange(990, 44, &was, &clock, &icons, 1000, 10, None), (956, vec![868, 912]));
        // Out of that row to the left: the rest stays at the clock.
        assert_eq!(arrange(700, 44, &[(956, 44)], &[(868, 44), (912, 44)], &icons, 1000, 10, None), (700, vec![912, 956]));
        // No room anywhere: nothing moves.
        assert_eq!(arrange(50, 80, &[(300, 80)], &[(0, 60)], &[(100, 990)], 1000, 10, None), (300, vec![0]));
    }

    /// Whatever is dragged wherever: no two overlap, none is on the icons, and placed again
    /// from what was saved they stand where they were shown.
    #[test]
    fn dragging_never_leaves_widgets_on_each_other_or_the_icons() {
        use super::{arrange, hand_free_x, hand_x, settle};
        let mut seed = 7u32;
        let mut next = |n: i32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            ((seed >> 8) % n as u32) as i32
        };
        for s in [1.0, 1.25, 1.5, 2.0] {
            let px = |v: i32| (v as f32 * s).round() as i32;
            let (end, snap) = (px(1600), px(10));
            let icons = [(px(500), px(760)), (px(760), px(1100))];
            let mut w: Vec<(i32, i32)> = (0..7).map(|i| (px(50 * i), px(44 + i * 3))).collect();
            for step in 0..3000 {
                let i = next(7) as usize;
                let others: Vec<(i32, i32)> = w.iter().enumerate().filter(|o| o.0 != i).map(|o| *o.1).collect();
                let (slot, rest) = arrange(next(end - w[i].1), w[i].1, &[w[i]], &others, &icons, end, snap, None);
                let mut rest = rest.into_iter();
                let new: Vec<(i32, i32)> = (0..7).map(|k| (if k == i { slot } else { rest.next().unwrap() }, w[k].1)).collect();
                let mut sorted = new.clone();
                sorted.sort_unstable();
                assert!(sorted[0].0 >= 0 && sorted[6].0 + sorted[6].1 <= end, "{s} {step}: {w:?} -> {new:?}");
                assert!(sorted.windows(2).all(|p| p[0].0 + p[0].1 <= p[1].0), "{s} {step}: {w:?} -> {new:?}");
                assert!(new.iter().all(|&(x, n)| icons.iter().all(|b| x + n <= b.0 || x >= b.1)), "{s} {step}: {w:?} -> {new:?}");
                // Saved and placed from what was saved.
                let saved: Vec<(i32, i32)> = new.iter().map(|&(x, n)| (hand_x(hand_free_x(x, n, end, s), n, end, s), n)).collect();
                let placed: Vec<i32> = settle(&saved, &icons, end, snap).into_iter().map(|x| x.unwrap()).collect();
                // (Rounded to within `snap` of its neighbour a row may still close up.)
                assert!(placed.iter().zip(&new).all(|(a, b)| (a - b.0).abs() <= snap + 2), "{s} {step}: {new:?} placed {placed:?}");
                w = placed.into_iter().zip(&new).map(|(x, n)| (x, n.1)).collect();
            }
        }
    }

    /// With a device on a widget of its own, the one left on this widget is its number 0 (the card
    /// and the highlight look it up that way), not the second of all.
    #[test]
    fn the_device_left_on_the_widget_is_number_zero() {
        use super::{Item, renumber_without};
        let item = |vis| Item { key: String::new(), dev: None, vis, f: 1.0, p: 1.0 };
        let mut list = vec![item(Some(1)), item(None), item(Some(2))];
        renumber_without(&mut list, &[0]);
        assert_eq!(list.iter().map(|i| i.vis).collect::<Vec<_>>(), vec![Some(0), None, Some(1)]);
    }

    /// The device widget by the clock is away: those standing against it slide into its place,
    /// a widget standing apart stays, and without a device away nothing moves.
    #[test]
    fn widgets_close_over_a_device_that_is_away() {
        use super::closed_free_x;
        assert_eq!(closed_free_x(0, &[(-45, 44)], &[-1], 10), -1);
        let two = [(-45, 44), (-89, 44)];
        assert_eq!((closed_free_x(0, &two, &[-1], 10), closed_free_x(1, &two, &[-1], 10)), (-1, -45));
        assert_eq!(closed_free_x(0, &[(-200, 44)], &[-1], 10), -200);
        assert_eq!(closed_free_x(0, &[(-45, 44)], &[], 10), -45);
        // Held by the left end: the ones further from it slide towards it; the right ones are not mixed in.
        let left = [(44, 44), (88, 44)];
        assert_eq!((closed_free_x(0, &left, &[0], 10), closed_free_x(1, &left, &[0], 10)), (0, 44));
        assert_eq!(closed_free_x(0, &[(44, 44), (-45, 44)], &[0], 10), 0);
        assert_eq!(closed_free_x(1, &[(44, 44), (-45, 44)], &[0], 10), -45);
        // Two away side by side, or with a widget between them: no gap is left.
        assert_eq!(closed_free_x(0, &[(-135, 44)], &[-91, -47], 10), -47);
        let apart = [(-47, 44), (-135, 44), (-179, 44)];
        assert_eq!([0, 1, 2].map(|i| closed_free_x(i, &apart, &[-3, -91], 10)), [-3, -47, -91]);
    }

    /// A hand trembling by 2 px, wherever it is, does not send the others to and fro.
    #[test]
    fn a_trembling_hand_does_not_shake_the_others() {
        use super::arrange;
        let icons = [(500, 1100)];
        for row in [&[0, 44, 88, 132][..], &[200, 244, 288, 332], &[1410, 1454, 1498, 1542], &[0, 44, 1460, 1556], &[1150, 1194, 1300, 1344]] {
            let w = |i: usize| if i == 1 { 58 } else { 44 };
            let mut at = row[0];
            let row: Vec<(i32, i32)> = (0..4).map(|i| (if i == 0 || row[i] - row[i - 1] > 44 { at = row[i]; at } else { at += w(i - 1); at }, w(i))).collect();
            for i in 0..4 {
                let others: Vec<(i32, i32)> = (0..4).filter(|&k| k != i).map(|k| row[k]).collect();
                for x in 0..1600 - w(i) - 2 {
                    let mut now = None;
                    let mut seen: Vec<(bool, Vec<i32>)> = Vec::new();
                    for k in 0..8 {
                        let (slot, rest) = arrange(x + k % 2 * 2, w(i), &[row[i]], &others, &icons, 1600, 10, now);
                        now = Some(slot);
                        seen.push((k % 2 == 0, rest));
                    }
                    assert!(seen[2..].windows(2).all(|p| p[0].1 == p[1].1), "{row:?} {i} at {x}: {:?}", &seen[2..4]);
                }
            }
        }
    }

    #[test]
    fn a_widget_by_the_clock_stays_by_the_clock() {
        use super::{hand_free_x, hand_x};
        let saved = hand_free_x(856, 44, 1000, 1.0);
        assert_eq!(hand_x(saved, 44, 1000, 1.0), 856);
        // The notification area grew; a narrower taskbar; the widget got wider; twice the scaling.
        assert_eq!(hand_x(saved, 44, 940, 1.0), 796);
        assert_eq!(hand_x(saved, 60, 1000, 1.0), 840);
        assert_eq!(hand_x(saved, 88, 2000, 2.0), 1712);
        // Near the left end it counts from there, like places saved by earlier versions.
        assert_eq!(hand_free_x(100, 44, 1000, 1.0), 100);
        assert_eq!(hand_free_x(956, 44, 1000, 1.0), -1);
    }

    #[test]
    fn a_level_of_one_digit_is_as_wide_as_one_of_two() {
        let f = make_font(13, 400, "Segoe UI Variable Text", "Segoe UI", 0);
        let wide = |t: &str| sensor_mask(mask(t, f, false), t, f, false).w;
        assert_eq!(wide("9%"), wide("10%"));
        assert_eq!(wide("1%"), wide("47%"));
    }

    #[test]
    fn a_taskbar_of_another_width_has_the_widgets_in_the_same_places() {
        use super::carried;
        // 1920 wide and 1080 wide, the icons in the middle of both.
        let (big, small) = ([(0, 6), (700, 1200), (1594, 1600)], [(0, 6), (350, 600), (794, 800)]);
        let there = |items: &[(i32, i32)], widths: &[i32]| carried(items, (&big, 1600), widths, (&small, 800), 10);
        // Half way between the left end and the icons; a row against the clock; one at the left end.
        let (mid, row) = ((6 + (694 - 60) / 2, 60), [(1474, 60), (1534, 60)]);
        assert_eq!(there(&[mid], &[60]), [6 + (344 - 60) / 2]);
        assert_eq!(there(&row, &[60, 60]), [674, 734]);
        assert_eq!(there(&[(6, 50)], &[50]), [6]);
        // And back: the same places, within a pixel of rounding each way.
        for x in (6..640).chain(1200..1534) {
            let one = there(&[(x, 60)], &[60])[0];
            assert!(!(350 - 59..600).contains(&one), "{x} is on the icons at {one}");
            let back = carried(&[(one, 60)], (&small, 800), &[60], (&big, 1600), 10)[0];
            assert!((back - x).abs() <= 2, "{x} {one} {back}");
        }
        // The same taskbar twice: nothing moves. Another scaling: twice as wide, still side by side.
        assert_eq!(carried(&[mid, row[0], row[1]], (&big, 1600), &[60; 3], (&big, 1600), 10), [mid.0, 1474, 1534]);
        assert_eq!(there(&row, &[120, 120]), [600, 720]);
        // The icons of one are not known yet: still the side it was on.
        assert!(carried(&[(1474, 60)], (&big, 1600), &[60], (&[(0, 6), (794, 800)], 800), 10)[0] > 400);
    }

    #[test]
    fn a_digit_more_or_less_does_not_move_widgets_to_another_gap() {
        use super::{settle, settle_as};
        // Three by the clock, where there is room for all of them only while they are narrow.
        let blocks = [(0, 6), (300, 820), (1000, 1080)];
        let at = |w: [i32; 3]| [(830, w[0]), (890, w[1]), (950, w[2])];
        let wide = at([70, 70, 70]);
        let spots: Vec<_> = [[55, 62, 55], [62, 55, 70], [70, 70, 70], [55, 55, 55]].map(|w| settle_as(&wide, &at(w), &blocks, 1080, 10)).into();
        let sides = |s: &Vec<Option<i32>>| s.iter().map(|x| x.map(|x| x > 300)).collect::<Vec<_>>();
        assert!(spots.iter().all(|s| sides(s) == sides(&spots[0])), "{spots:?}");
        assert_ne!(sides(&settle(&at([55, 55, 55]), &blocks, 1080, 10)), sides(&spots[0]));
    }

    #[test]
    fn a_row_that_lost_a_widget_for_lack_of_room_closes_up() {
        use super::{carried, rows_closed, settle};
        // Six by the clock on a wide taskbar; on the narrow one only three fit there.
        let (big, small) = ([(0, 6), (700, 1200), (1914, 1920)], [(0, 6), (330, 780), (994, 1000)]);
        let there: Vec<(i32, i32)> = (0..6).map(|i| (1554 + i * 60, 60)).collect();
        let wants: Vec<(i32, i32)> = carried(&there, (&big, 1920), &[60; 6], (&small, 1000), 10).into_iter().map(|x| (x, 60)).collect();
        let at = rows_closed(&there, 10, &wants, settle(&wants, &small, 1000, 10), 1000);
        let mut x: Vec<i32> = at.into_iter().map(|x| x.expect("room")).collect();
        x.sort_unstable();
        assert!(x.windows(2).all(|p| p[1] - p[0] == 60 || p[0] < 330 && p[1] >= 780), "{x:?}");
        assert!(x.iter().all(|&x| x >= 6 && x + 60 <= 994 && (x + 60 <= 330 || x >= 780)), "{x:?}");
        // Two that stand apart on purpose are left alone.
        assert_eq!(rows_closed(&[(10, 60), (200, 60)], 10, &[(10, 60), (90, 60)], vec![Some(10), Some(90)], 1000), [Some(10), Some(90)]);
    }

    #[test]
    fn an_overlay_is_not_a_full_screen_but_a_window_under_it_is() {
        use super::*;
        let screen = unsafe {
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            assert!(GetMonitorInfoW(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY), &mut info).as_bool());
            info.rcMonitor
        };
        // Fully see-through windows: nobody sees the test.
        let window = |ex| unsafe {
            let w = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | ex, w!("STATIC"), None, WS_POPUP, screen.left, screen.top, screen.right - screen.left, screen.bottom - screen.top, None, None, None, None).unwrap();
            let _ = SetLayeredWindowAttributes(w, COLORREF(0), 0, LWA_ALPHA);
            let _ = ShowWindow(w, SW_SHOWNOACTIVATE);
            w
        };
        let game = window(WINDOW_EX_STYLE(0));
        let overlay = window(WS_EX_TRANSPARENT);
        assert!(!only_an_overlay(game));
        unsafe { DestroyWindow(game) }.unwrap();
        assert!(only_an_overlay(overlay));
        unsafe { DestroyWindow(overlay) }.unwrap();
    }

    #[test]
    fn show_desktop_is_not_a_full_screen() {
        use super::full_screen_lasts;
        let ms = std::time::Duration::from_millis;
        assert!(!full_screen_lasts(ms(0), false) && !full_screen_lasts(ms(400), false));
        assert!(full_screen_lasts(ms(0), true) && full_screen_lasts(ms(1000), false));
    }

    #[test]
    fn widgets_put_by_hand_keep_off_the_icons() {
        use super::settle;
        let icons = [(400, 450), (450, 600)];
        // Out of the way: where they were put. On the icons: the nearer side of them.
        assert_eq!(settle(&[(100, 50), (700, 80)], &icons, 1000, 10), [Some(100), Some(700)]);
        assert_eq!(settle(&[(580, 80)], &icons, 1000, 10), [Some(600)]);
        assert_eq!(settle(&[(390, 80)], &icons, 1000, 10), [Some(320)]);
        // Pushed onto a neighbour, that one moves on and the order stays.
        assert_eq!(settle(&[(580, 80), (640, 50)], &icons, 1000, 10), [Some(600), Some(680)]);
        // A full gap: the less important one goes to the other side, then nowhere.
        assert_eq!(settle(&[(600, 80), (620, 80)], &icons, 700, 10), [Some(600), Some(320)]);
        assert_eq!(settle(&[(600, 80), (620, 80)], &[(0, 600)], 700, 10), [Some(600), None]);
        // Two wanting the same place stand side by side.
        assert_eq!(settle(&[(600, 80), (600, 80)], &icons, 1000, 10), [Some(600), Some(680)]);
    }

    #[test]
    fn a_blinking_tray_icon_does_not_move_the_strip() {
        let (mut held, start) = (None, Instant::now());
        let at = |ms| start + std::time::Duration::from_millis(ms);
        assert_eq!(hold_tray_edge(&mut held, 1568, at(0)), 1568);
        // Blinking: wider, narrower, wider.
        assert_eq!(hold_tray_edge(&mut held, 1544, at(500)), 1544);
        assert_eq!(hold_tray_edge(&mut held, 1568, at(1000)), 1544);
        assert_eq!(hold_tray_edge(&mut held, 1544, at(1500)), 1544);
        // Stayed narrower: followed.
        assert_eq!(hold_tray_edge(&mut held, 1568, at(4600)), 1568);
    }

    #[test]
    fn a_history_change_waits_for_the_original_file_and_a_successful_save() {
        use batteryhub::history::{History, HistoryWriter, gap_limit, now_secs};
        use std::{fs, os::windows::fs::OpenOptionsExt};

        let edition = format!("Test-history-edit-{}", std::process::id());
        let path = History::path(&edition);
        let now = now_secs();
        let mut original = History::default();
        original.record("mouse", now, 80, false, false, gap_limit(1));
        original.save_to(&path).unwrap();
        let lock = || fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        let guard = lock();
        let mut history = History::load(&edition, r"Software\BatteryHubTestUnused");
        let mut writer = HistoryWriter::default();
        assert!(super::commit_history_edit(&mut history, &mut writer, &path, |_| panic!("edit ran while original file was unavailable")).is_err());
        drop(guard);
        history.recover(&path).unwrap();

        let guard = lock();
        let remove = |h: &mut History| { h.remove("mouse"); };
        assert!(super::commit_history_edit(&mut history, &mut writer, &path, remove).is_err());
        assert_eq!(history.latest("mouse").unwrap().level, 80);
        drop(guard);
        super::commit_history_edit(&mut history, &mut writer, &path, remove).unwrap();
        let saved = History::decode(&fs::read(&path).unwrap());
        fs::remove_file(&path).unwrap();
        fs::remove_dir(path.parent().unwrap()).unwrap();
        assert!(history.latest("mouse").is_none() && saved.latest("mouse").is_none());
    }

    #[test]
    fn hover_plate_stays_in_the_device_hit_range() {
        for vertical in [false, true] {
            let (w, h) = if vertical { (24, 64) } else { (64, 24) };
            let view = View {
                size: SIZE { cx: w, cy: h },
                px: vec![0; (w * h) as usize],
                hits: vec![(0, 32, 0), (32, 64, 1)],
                scale: 1.0, vertical, ..Default::default()
            };
            for index in [0, 1] {
                let pixels = lit_pixels(&view, Some(index), false);
                assert!(pixels.iter().any(|&p| p != 0));
                for (i, &p) in pixels.iter().enumerate() {
                    let coordinate = if vertical { i / w as usize } else { i % w as usize };
                    if coordinate / 32 != index { assert_eq!(p, 0); }
                }
            }
            assert!(lit_pixels(&view, None, false).is_empty());
        }
    }

    #[test]
    fn only_a_window_that_covers_its_monitor_counts_as_full_screen() {
        let screen = super::RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        assert!(super::covers(screen, screen));
        assert!(super::covers(super::RECT { left: -8, top: -8, right: 1928, bottom: 1088 }, screen));
        assert!(!super::covers(super::RECT { bottom: 1032, ..screen }, screen));
    }

    use super::*;

    #[test]
    fn a_seen_overflow_hint_is_not_scheduled_on_another_monitor() {
        let mut app = App::default();
        app.rooms.borrow_mut().extend([(1, false), (2, false)]);
        app.short_ticks.insert(1, ROOM_SAID_TICKS - 1);
        assert_eq!(app.overflow_notice_due(&[1, 2]), Some(1));
        app.overflow_notice_shown = true;
        app.short_ticks.insert(2, ROOM_SAID_TICKS - 1);
        assert_eq!(app.overflow_notice_due(&[1, 2]), None);
    }

    #[test]
    fn stored_releases() {
        let page = format!("https://github.com/{}/releases/tag/v2.2", batteryhub::update::REPO);
        let text = format!("2.2 {page}\n2.1 https://example.com/x\nnonsense\n");
        assert_eq!(parse_releases(&text), [("2.2".to_string(), page)]);
        assert!(parse_releases("").is_empty());
    }

    #[test]
    fn monitor_choice_uses_stable_identity() {
        let ids = [r"\\?\DISPLAY#AUO7EAD#4&123456#0&0#{monitor}".to_string(), r"\\?\DISPLAY#GSM5C7A#5&abcdef#0&0#{monitor}".to_string()];
        let primary = r"\\.\DISPLAY1";
        assert_eq!(find_monitor(primary, &ids, &ids[1]), Some(SelectedMonitor::Other(1)));
        // A MUX switch can change the instance part while the laptop panel keeps its model.
        assert_eq!(find_monitor(primary, &ids, r"\\?\DISPLAY#AUO7EAD#9&new-instance#0&0#{monitor}"), Some(SelectedMonitor::Other(0)));
        assert_eq!(find_monitor(primary, &ids, r"\\?\DISPLAY#UNKNOWN#4&123456#0&0#{monitor}"), None);
        assert_eq!(find_monitor(primary, &ids, r"\\.\DISPLAY9"), None);

        let fallback = [r"\\.\DISPLAY2".to_string()];
        assert_eq!(find_monitor(primary, &fallback, r"\\.\DISPLAY2"), Some(SelectedMonitor::Other(0)));
        let twins = [ids[0].clone(), r"\\?\DISPLAY#AUO7EAD#8&another-panel#0&0#{monitor}".to_string()];
        assert_eq!(find_monitor(primary, &twins, r"\\?\DISPLAY#AUO7EAD#9&new-instance#0&0#{monitor}"), None);
    }

    #[test]
    fn monitor_choice_follows_the_selected_display_when_it_becomes_primary() {
        let selected = r"\\?\DISPLAY#AUO7EAD#1&panel#{monitor}";
        let twin = r"\\?\DISPLAY#AUO7EAD#2&panel#{monitor}".to_string();
        let stale = r"\\?\DISPLAY#AUO7EAD#old&panel#{monitor}";
        let others = [twin];
        assert_eq!(find_monitor(selected, &others, selected), Some(SelectedMonitor::Main));
        assert_eq!(find_monitor(selected, &others, &others[0]), Some(SelectedMonitor::Other(0)));
        assert_eq!(find_monitor(selected, &others, stale), None);
        assert_eq!(find_monitor(selected, &[], stale), Some(SelectedMonitor::Main));
    }

    #[test]
    fn a_hidden_taskbar_reaches_outside_its_monitor() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        let screen = r(-1080, -441, 0, 1479);
        assert!(!off_screen(r(-1080, 1431, 0, 1479), screen)); // shown
        assert!(off_screen(r(-1080, 1450, 0, 1498), screen)); // sliding
        assert!(off_screen(r(-1080, 1477, 0, 1525), screen)); // hidden, 2 px left
    }

    #[test]
    fn hidden_taskbar_edge_is_left_free() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        // A bottom taskbar, shown and tucked away: the same rows of a full-height widget go.
        for y in [1032, 1078] {
            assert_eq!(reveal_clip(r(1500, y, 1600, y + 48), r(0, y, 1920, y + 48), 4), Some(r(0, 4, 100, 44)));
        }
        // A widget clear of both edges stays whole.
        assert_eq!(reveal_clip(r(1500, 1040, 1600, 1072), r(0, 1032, 1920, 1080), 4), None);
        // A vertical taskbar: the columns at its sides.
        assert_eq!(reveal_clip(r(0, 900, 62, 950), r(0, 0, 62, 1080), 4), Some(r(4, 0, 58, 50)));
    }

    #[test]
    fn same_name_offer_is_made_once_per_pair() {
        let keys = vec!["b".to_string(), "a".to_string(), "c".to_string()];
        assert_eq!(first_unasked_pair(&keys, |_, _| false), Some(("a".into(), "b".into())));
        assert_eq!(
            first_unasked_pair(&keys, |a, b| a == "a" && b == "b"),
            Some(("b".into(), "c".into()))
        );
        assert_eq!(first_unasked_pair(&keys, |_, _| true), None);
        assert_eq!(first_unasked_pair(&keys[..1], |_, _| false), None);
    }

    #[test]
    fn a_moving_device_level_repaints_every_widget() {
        let t0 = Instant::now();
        let mut rings = HashMap::new();
        ring_step(&mut rings, "sys:cpu", 0.1, t0);
        ring_step(&mut rings, "sys:cpu", 0.5, t0);
        ring_step(&mut rings, "mouse", 0.9, t0);
        assert!(only_sensors_move(&rings, t0));
        ring_step(&mut rings, "mouse", 0.8, t0);
        assert!(!only_sensors_move(&rings, t0));
        assert!(only_sensors_move(&rings, t0 + std::time::Duration::from_secs(1)));
    }

    #[test]
    fn a_changing_level_slides_only_what_changed() {
        // Two columns, two rows: the first column stays, the second one changes.
        let old = Mask { w: 2, h: 2, a: vec![9, 0, 9, 200] };
        let new = Mask { w: 2, h: 2, a: vec![9, 100, 9, 0] };
        assert_eq!(slide_mask(&old, &new, true, 0.0).a, old.a);
        assert_eq!(slide_mask(&old, &new, true, 1.0).a, new.a);
        // Half-way up: the old ink a row higher, the new one coming from below.
        assert_eq!(slide_mask(&old, &new, true, 0.5).a, vec![9, 100, 9, 50]);
        assert_eq!(slide_mask(&old, &new, false, 0.5).a, vec![9, 0, 9, 0]);
        // 100 -> 99: the 1 is still there at the start, and goes out of the first column with the rest.
        let (wide, narrow) = (Mask { w: 3, h: 2, a: vec![200, 9, 9, 200, 9, 9] }, Mask { w: 2, h: 2, a: vec![9, 9, 9, 9] });
        let start = slide_mask(&wide, &narrow, false, 0.0);
        assert_eq!((start.w, start.a), (3, wide.a.clone()));
        let half = slide_mask(&wide, &narrow, false, 0.5);
        assert!(half.a[0] > 0 && half.a[0] < 200 || half.a[3] > 0, "{:?}", half.a);
        let end = slide_mask(&wide, &narrow, false, 1.0);
        // It ends as wide as the new one, the width having eased down to it on the way.
        assert_eq!((end.w, end.a), (2, narrow.a.clone()));

        let (mut rings, t0) = (HashMap::new(), Instant::now());
        assert_eq!(ring_step(&mut rings, "a", 0.5, t0), 0.5);
        assert_eq!(ring_step(&mut rings, "a", 0.9, t0), 0.5);
        let done = t0 + std::time::Duration::from_secs(1);
        assert_eq!(ring_step(&mut rings, "a", 0.9, done), 0.9);
        assert!(!rings["a"].going(done));
    }

    #[test]
    fn a_docked_widget_follows_the_devices() {
        let free = |dock| Layout { side: SIDE_FREE, dock, ..Default::default() };
        // The devices' widget grew or shrank: the docked one stays next to it.
        // The nearest clear spot, either side of what is there; a free one stays put.
        // No room: nothing, and the widget hides.
        assert_eq!(free_spot(200, 100, &[(200, 260)], 0, 250, Some(false)), None);
        assert_eq!(free_spot(10, 50, &[(200, 300)], 4, 450, None), Some(10));
        assert_eq!(free_spot(180, 50, &[(200, 300)], 4, 450, None), Some(146));
        assert_eq!(free_spot(280, 50, &[(200, 300)], 4, 450, None), Some(304));
        assert_eq!(free_spot(200, 50, &[(200, 260), (140, 196)], 4, 450, None), Some(264));
        assert_eq!(free_spot(430, 50, &[(420, 500)], 4, 450, None), Some(366));
        // Next to the icons all want one spot: they line up to the right, even a narrow one.
        assert_eq!(free_spot(200, 40, &[(200, 260)], 4, 450, Some(false)), Some(264));
        assert_eq!(free_spot(200, 40, &[(200, 260)], 4, 450, Some(true)), Some(156));
        assert_eq!(clear_of_devices(100, 90, (150, 300), 4, &free(DOCK_BEFORE), 500), 56);
        assert_eq!(clear_of_devices(100, 90, (250, 300), 4, &free(DOCK_BEFORE), 500), 156);
        assert_eq!(clear_of_devices(100, 90, (200, 260), 4, &free(DOCK_AFTER), 500), 264);
        assert_eq!(clear_of_devices(100, 90, (300, 480), 4, &free(DOCK_AFTER), 500), 206);
        // Put elsewhere: only moved out of the way.
        assert_eq!(clear_of_devices(10, 90, (200, 300), 4, &free(0), 500), 10);
        assert_eq!(clear_of_devices(150, 90, (200, 300), 4, &free(0), 500), 106);
        assert_eq!(clear_of_devices(280, 90, (200, 300), 4, &free(0), 500), 304);
    }

    #[test]
    fn sensors_keep_clear_of_the_devices() {
        // Right side: left of the device widget; left side: right of it; apart: unchanged.
        assert_eq!(beside(900, 100, (880, 1000), 4, true), 776);
        assert_eq!(beside(6, 100, (6, 200), 4, false), 204);
        assert_eq!(beside(500, 100, (880, 1000), 4, true), 500);
    }

    #[test]
    fn hover_card_progress_bar_and_dpi_chips_have_antialiased_edges() {
        let (w, color) = (56, rgb(16, 125, 16));
        for (h, radius) in [(6, 3), (26, 5), (9, 5), (39, 8)] {
            let mut canvas = Canvas { w, h, px: vec![0; (w * h) as usize] };
            canvas.fill_rrect(0, 0, w, h, radius, color, 255);
            assert!(canvas.px.iter().any(|p| (1..255).contains(&(p >> 24))), "size {w} x {h}");
            for row in canvas.px.chunks_exact(w as usize) {
                assert_eq!(row[w as usize / 2], batteryhub::cardfx::premul(color, 255));
                assert!(row.iter().eq(row.iter().rev()));
            }
        }
    }

    #[test]
    fn hover_card_history_marker_has_antialiased_edges() {
        let mut canvas = Canvas { w: 13, h: 13, px: vec![0; 13 * 13] };
        canvas.dot(6.5, 6.5, 4.0, rgb(0, 102, 179), 1.0);
        assert!(canvas.px.iter().any(|p| (1..255).contains(&(p >> 24))));
        assert_eq!(canvas.px[6 * 13 + 6] >> 24, 255);
        assert!(canvas.px.iter().eq(canvas.px.iter().rev()));
    }

    #[test]
    fn rings_are_tried_before_giving_up() {
        let never = || panic!("not asked");
        // Fits as chosen; otherwise only switch to rings if their measured width fits.
        assert_eq!(squeeze_step(true, false, true, never), Some((false, true)));
        assert_eq!(squeeze_step(true, false, false, || Some(true)), Some((true, true)));
        assert_eq!(squeeze_step(true, false, false, || Some(false)), Some((false, false)));
        assert_eq!(squeeze_step(true, false, false, || None), None);
        // As rings: fits or not; back as chosen once that fits.
        assert_eq!(squeeze_step(true, true, true, || Some(false)), Some((true, true)));
        assert_eq!(squeeze_step(true, true, false, || Some(false)), Some((true, false)));
        assert_eq!(squeeze_step(true, true, true, || Some(true)), Some((false, true)));
        assert_eq!(squeeze_step(true, true, true, || None), Some((true, true)));
        // Ring style already chosen: nothing narrower to try.
        assert_eq!(squeeze_step(false, false, false, never), Some((false, false)));
    }

    #[test]
    fn compact_levels_share_one_line() {
        // A mouse (tall icon) and a charging keyboard (short icon, a bolt beside its level).
        let pieces = [(Some(0), 20), (Some(0), 9), (Some(1), 12), (Some(1), 9), (Some(1), 13), (None, 30)];
        assert_eq!(compact_lines(&pieces), (20, 13));
        assert_eq!(compact_lines(&[(Some(0), 28)]), (0, 0));
    }

    #[test]
    fn card_measurement_age_advances_until_a_fresh_reading() {
        let captured = 1_795_300_000;
        for (elapsed, text, next) in [
            (0, "just now", 90),
            (89, "just now", 1),
            (90, "measured 1 min ago", 30),
            (4 * 60 + 5, "measured 4 min ago", 55),
            (3599, "measured 59 min ago", 1),
            (3600, "measured 1 h ago", 3600),
            (2 * 3600, "measured 2 h ago", 3600),
            (48 * 3600 - 1, "measured 47 h ago", 1),
            (48 * 3600, "measured 2 d ago", 86_400),
        ] {
            assert_eq!(card_measurement_age(captured, captured + elapsed), (text.into(), next));
        }
        let awake = captured + 3600;
        assert_eq!(card_measurement_age(awake, awake), ("just now".into(), 90));
        assert_eq!(card_measurement_age(captured, captured - 60), ("just now".into(), 90));
    }

    #[test]
    fn card_measurement_fits_the_free_space_beside_the_level() {
        for scale in [1.0, 1.5, 2.0] {
            let px = |v: f32| (v * scale).round() as i32;
            let f = Fonts::new(scale, TEXT_SIZE_DEFAULT, false);
            let level = mask("100%", f.card_big, true);
            let room = px(324.0) - 2 * px(16.0) - level.w - px(12.0);
            for text in ["измерено 59 мин назад", "vor 59 Min. gemessen", "виміряно 59 хв тому"] {
                let full = cards::line(text, f.card_small, true);
                let shown = cards::fit_line(text, f.card_small, true, room);
                assert_eq!(shown.m.w, full.m.w);
                assert!(shown.m.w <= room);

                let narrow = room / 2;
                let shortened = cards::fit_line(text, f.card_small, true, narrow);
                assert!(shortened.m.w <= narrow);
                assert!(shortened.m.w < full.m.w);
                // Lines of one font keep one height, so they share a baseline.
                assert_eq!(shortened.m.h, full.m.h);
            }
        }
    }

    #[test]
    fn a_connection_that_is_off_pairs_only_with_another_kind() {
        let c = |live, via: &str| (live, via.to_string());
        assert!(same_device_pair(&c(true, "USB"), &c(true, "USB")));
        assert!(same_device_pair(&c(true, "Bluetooth"), &c(false, "2.4 GHz receiver")));
        assert!(!same_device_pair(&c(true, "Bluetooth"), &c(false, "Bluetooth")));
        assert!(!same_device_pair(&c(false, "Bluetooth"), &c(false, "USB")));
    }

    #[test]
    fn stale_room_answer_is_forgotten_when_placement_is_skipped() {
        let app = App::default();
        app.rooms.borrow_mut().insert(42, false);
        app.forget_room(HWND(42 as *mut _));
        assert!(app.rooms.borrow().is_empty());
    }

    #[test]
    fn tray_overflow_blocks_popups_and_rearms_the_same_device() {
        let owner = unsafe {
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_POPUP, 0, 0, 0, 0, None, None, None, None)
        }.unwrap();
        let mut app = App { main: owner, card: owner, ..Default::default() };
        for (card, pinned) in [(true, false), (true, true), (false, false)] {
            app.tip_for = Some(3);
            app.tracking = true;
            app.card_pinned = pinned.then(|| ("device".into(), owner));
            app.card_anim.visible = card;
            app.card_anim.showing = card;
            app.card_anim.at = card.then(Instant::now);
            unsafe {
                SetTimer(Some(owner), TIMER_TRAY_OVERFLOW, 80, None);
                if card {
                    SetTimer(Some(owner), TIMER_CARD, 15, None);
                    SetTimer(Some(owner), TIMER_CARD_AGE, 1000, None);
                }
            }
            assert!(!app.suppress_for_tray(false));
            assert_eq!(app.tip_for, Some(3));
            assert_eq!(app.card_pinned.is_some(), pinned);
            assert!(app.suppress_for_tray(true));
            assert!(!app.card_anim.visible && !app.card_anim.showing && app.card_anim.at.is_none());
            assert!(app.tip_for.is_none() && !app.tracking && app.card_pinned.is_none());
            for id in [TIMER_CARD, TIMER_CARD_AGE, TIMER_TRAY_OVERFLOW] {
                assert!(unsafe { KillTimer(Some(owner), id) }.is_err());
            }
            assert!(app.suppress_for_tray(true));
            assert!(!app.suppress_for_tray(false));
        }
        unsafe { DestroyWindow(owner) }.unwrap();
    }

    #[test]
    fn clicked_card_waits_for_a_click_by_default() {
        use settings::CardDismiss::{Away, OutsideClick};
        assert!(closes_when_away(false, OutsideClick)); // a hover card always follows the mouse
        assert!(closes_when_away(true, Away));
        assert!(!closes_when_away(true, OutsideClick));
    }

    #[test]
    fn clicked_away_card_survives_strip_reentry_and_closes_without_a_leave_message() {
        use std::time::Duration;

        let owner = unsafe {
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_POPUP, 0, 0, 0, 0, None, None, None, None)
        }.unwrap();
        let mut app = App { main: owner, card: owner, ..Default::default() };
        let strip = HWND(1 as *mut _);
        app.strip = strip;
        app.card_pinned = Some(("test:clicked-card".into(), strip));
        app.card_anim.visible = true;
        app.card_anim.showing = true;
        app.watch_card_dismissal(settings::CardDismiss::Away);

        let now = Instant::now();
        let delay = Duration::from_millis(CARD_AWAY_MS as u64);
        let elsewhere = HWND::default();
        app.away_step_at(elsewhere, now);
        app.hover(strip, 0, 0);
        app.away_step_at(strip, now + delay);
        app.away_step_at(owner, now + delay * 2);
        let stayed_open = app.card_anim.showing && app.card_away.is_none();
        let timer_survived_reentry = unsafe { KillTimer(Some(owner), TIMER_AWAY) }.is_ok();
        // The taskbar may vanish without delivering WM_MOUSELEAVE to the strip.
        app.away_step_at(elsewhere, now + delay * 3);
        let stayed_open_during_grace = app.card_anim.showing;
        app.away_step_at(elsewhere, now + delay * 4);
        let dismissed = !app.card_anim.showing && app.card_pinned.is_none();
        unsafe { DestroyWindow(owner) }.unwrap();
        assert!(stayed_open);
        assert!(timer_survived_reentry);
        assert!(stayed_open_during_grace);
        assert!(dismissed);
    }

    #[test]
    fn ring_and_bolt_turn_blue_once_full() {
        let dev = |percent, charging, full| DeviceStatus { percent, charging, full, ..Default::default() };
        for light in [false, true] {
            assert_eq!(App::ring_power_color(&dev(62, true, false), light), ui::charging_color(light));
            assert_eq!(App::ring_power_color(&dev(100, true, false), light), ui::full_color(light));
            assert_eq!(App::ring_power_color(&dev(100, true, true), light), ui::full_color(light));
        }
    }

    #[test]
    fn ring_colour_animates_charging_to_full_and_full_straight_to_normal() {
        let light = false;
        let base = rgb(255, 255, 255);
        let t0 = Instant::now();
        let half = t0 + std::time::Duration::from_millis(500);
        let mut app = App::default();
        let d = DeviceStatus { connected: true, percent: 100, charging: false, ..Default::default() };

        // Unplug from 100%: blue -> white, with no green stop on the way.
        app.ring_charge.insert("k".into(), RingAnim { at: t0, from: RingPower::Full, to: RingPower::Off });
        assert_eq!(app.ring_color("k", &d, light, base, t0, true), ui::full_color(light));
        let mid = app.ring_color("k", &d, light, base, half, true);
        let (r, _, b) = split(mid);
        assert!(b > 200 && r > 100, "expected a blue-to-white blend, got {mid:?}");
        assert_ne!(mid, ui::charging_color(light));
        let (open, _, animating) = app.ring_charge_state("k", false, 100, half);
        assert!(animating && open > 0.0 && open < 1.0);

        // Reaching 100% while still on power only fades green -> blue; the arc stays open.
        app.ring_charge.insert("k".into(), RingAnim { at: t0, from: RingPower::Charging, to: RingPower::Full });
        let (open, _, animating) = app.ring_charge_state("k", true, 100, half);
        assert!(animating);
        assert_eq!(open, 1.0);
        let mid = app.ring_color("k", &d, light, base, half, true);
        let (_, g, b) = split(mid);
        assert!(g > 150 && b > 150);
    }

    #[test]
    fn vertical_taskbar_column() {
        // Two devices (icon, level, bolt) and one (icon, level) in a 48 px wide column.
        let pieces = [(Some(0), 16, 16), (Some(0), 26, 14), (Some(0), 8, 11), (Some(1), 16, 16), (Some(1), 30, 14)];
        let (pos, h, hits) = column_layout(&pieces, 48, 8, 2, 12, 2);
        assert_eq!(pos[0], (16, 8, true)); // icon centred on its own line
        assert_eq!(pos[1].1, 8 + 16 + 2); // level on the next line
        assert!(pos[2].2 && pos[2].0 >= pos[1].0 + 26); // bolt beside the level (fits)
        assert!(pos.iter().all(|p| p.0 >= 0 && p.0 < 48));
        assert_eq!(hits.len(), 2);
        assert_eq!((hits[0].0, hits[1].1), (0, h)); // the rows cover the whole column
        assert_eq!(hits[0].1, hits[1].0); // and touch each other
        assert!(pos[3].1 > pos[1].1 + 14); // second device below the first
        // Too narrow for the bolt: it is left out instead of overflowing.
        let (pos, _, _) = column_layout(&pieces[..3], 32, 8, 2, 12, 2);
        assert!(!pos[2].2);
        // The "no devices" glyph alone.
        let (pos, h, hits) = column_layout(&[(None, 16, 16)], 40, 8, 2, 12, 2);
        assert_eq!((pos[0], h, hits.len()), ((12, 8, true), 32, 0));
    }

    #[test]
    fn connection_badges_are_icons_only() {
        let mark = |via: &str, name: &str, vid: Option<u16>| connection_badge(via, name, vid);
        assert_eq!(mark("Bluetooth LE", "PRO 2 LIGHTSPEED", Some(0x046D)), Some((GLYPH_BLUETOOTH, false)));
        assert_eq!(mark("Wi-Fi (2.4 GHz)", "Headset", None), Some((GLYPH_WIFI, false)));
        assert_eq!(mark("2.4 GHz receiver", "Headset", None), Some((GLYPH_WIFI, false)));
        assert_eq!(mark("USB cable", "PRO 2 LIGHTSPEED", Some(0x046D)), Some((GLYPH_USB, false)));
        assert_eq!(mark("HID", "Controller", None), Some((GLYPH_HID, false)));
        assert_eq!(mark("2.4 GHz receiver", "PRO 2 LIGHTSPEED", Some(0x046D)), Some((GLYPH_WIFI, true)));
        assert_eq!(mark("2.4 GHz receiver", "My mouse", Some(0x046D)), Some((GLYPH_WIFI, true))); // renamed too
        assert_eq!(mark("Logitech receiver", "G Pro", None), Some((GLYPH_WIFI, true)));
        assert_eq!(mark("something else", "Headset", None), None);
        let icon_font = make_font(10, 400, "Segoe Fluent Icons", "Segoe MDL2 Assets", 0);
        if !icon_font.0.is_null() {
            let wifi = mask(&GLYPH_WIFI.to_string(), icon_font, false);
            let bolt = bolt_mask((wifi.h as f32 * 0.9).round() as i32);
            let m = overlay_mask(&wifi, &bolt, (wifi.w - bolt.w) / 2, (wifi.h - bolt.h) / 2);
            unsafe {
                let _ = DeleteObject(HGDIOBJ(icon_font.0));
            }
            assert_eq!((m.w, m.h), (wifi.w, wifi.h)); // one icon, no extra line of text
            assert!(m.a.iter().any(|&a| a >= 200));
        }
    }

    #[test]
    fn ring_gap_opens_with_round_caps() {
        let icon = Mask { w: 1, h: 1, a: vec![255] };
        let (_, closed) = ring_masks(&icon, 28, 2.5, 100);
        let (_, open) = ring_masks_with(&icon, 28, 2.5, 1.0, RING_GAP, 1.0);
        assert_eq!(open.a.len(), 28 * 28);
        assert!(closed.a[2 * 28 + 14] > 128); // the top of the ring is there when closed
        assert_eq!(open.a[2 * 28 + 14], 0); // and gone when open
        assert!(open.a[14 * 28 + 26] > 128); // the rest stays fully charged
        assert!(open.a[5 * 28 + 21] > 0); // the end of the arc is rounded into the gap
    }

    #[test]
    fn ring_bolt_sits_in_the_top_gap() {
        let icon = Mask { w: 1, h: 1, a: vec![255] };
        let (base, open) = ring_masks_with(&icon, 28, 2.5, ring_fill_fraction(0.95, RING_GAP), RING_GAP, 1.0);
        assert!(base.a.iter().any(|&a| a > 0 && a < 128)); // the unfilled remainder stays faint but visible
        let bolt = ring_bolt_mask(&icon, 28, 2.5, RING_GAP, 1.0);
        let (mut x0, mut y0, mut x1, mut y1) = (28i32, 28i32, -1i32, -1i32);
        for y in 0..28 {
            for x in 0..28 {
                if bolt.a[y * 28 + x] > 8 {
                    (x0, y0, x1, y1) = (x0.min(x as i32), y0.min(y as i32), x1.max(x as i32), y1.max(y as i32));
                }
            }
        }
        assert!(x1 >= x0 && y1 >= y0);
        assert!(((x0 + x1 + 1) - 28).abs() <= 1); // centred on the ring's vertical axis
        assert!(y1 <= 6); // lifted 1 px into the top gap; the thinnest tip is clipped
        assert!(y1 < 10); // up in the top gap, not over the device icon in the middle
        assert_eq!(open.a[2 * 28 + 14], 0); // the top arc is gone
        assert!(open.a[14 * 28 + 25] > 128); // 95% still fills the rest of the ring
    }

    #[test]
    fn ring_at_30_percent_has_no_stray_cap_on_the_left() {
        let icon = Mask { w: 1, h: 1, a: vec![255] };
        let (_, arc) = ring_masks_with(&icon, 28, 2.5, ring_fill_fraction(0.30, RING_GAP), RING_GAP, 1.0);
        assert_eq!(arc.a[5 * 28 + 8], 0); // no bright pixels on the unfilled, left side
        assert!(arc.a[5 * 28 + 21] > 128); // the filled arc starts with a round cap
        assert!(arc.a[21 * 28 + 24] > 0); // and ends at 30% of the visible ring
    }

    #[test]
    fn ring_level_is_spread_over_the_visible_arc() {
        // With a 20% gap at the top, only 80% of the circle remains. 87% must fill 87% of that,
        // not 87% of the whole circle (which would cover 96% of what can be seen).
        let f = ring_fill_fraction(0.87, RING_GAP);
        assert!((f - (0.1 + 0.87 * 0.8)).abs() < 0.001);
        assert!((ring_fill_fraction(1.0, RING_GAP) - 0.9).abs() < 0.001);
        assert!((ring_fill_fraction(0.0, RING_GAP) - 0.1).abs() < 0.001);
        let icon = Mask { w: 1, h: 1, a: vec![255] };
        let (_, arc) = ring_masks_with(&icon, 28, 2.5, f, RING_GAP, 1.0);
        assert!(arc.a[14 * 28 + 25] > 128); // right-hand side is filled
        assert_eq!(arc.a[6 * 28 + 7], 0); // the left end is not: it reads as 87%, not 100%
    }

    /// A speaker on the strip at `percent`.
    fn speaker(percent: i32) -> DeviceStatus {
        DeviceStatus { key: "test:speaker".into(), name: "Speaker".into(), via: "Bluetooth".into(), kind: DeviceKind::Speaker, percent, ..Default::default() }
    }

    /// The strip's pieces for one device at 100 % scale.
    fn pieces_of(app: &mut App, d: DeviceStatus) -> Vec<Piece> {
        let item = Item { key: d.key.clone(), dev: Some(d), vis: Some(0), f: 1.0, p: 1.0 };
        app.pieces(&[item], 1.0, false)
    }

    #[test]
    fn one_percentage_is_the_lower_bud() {
        let buds = batteryhub::device::Buds { left: 90, right: 20, ..Default::default() };
        let d = DeviceStatus { kind: DeviceKind::Earbuds, percent: 55, buds: Some(buds), ..Default::default() };
        let one = lowest_bud(&d).unwrap();
        assert_eq!((one.percent, one.buds), (20, None));
        assert!(lowest_bud(&DeviceStatus { buds: Some(batteryhub::device::Buds { right: -1, ..buds }), ..d.clone() }).is_none());
        assert!(lowest_bud(&DeviceStatus { kind: DeviceKind::Mouse, ..d }).is_none());
    }

    #[test]
    fn earbuds_layouts_are_one_picture_that_fits_the_taskbar() {
        use settings::BudsStyle;
        let buds = batteryhub::device::Buds { left: 90, right: 20, left_charging: false, right_charging: false, case: None };
        let d = DeviceStatus { key: "test:buds".into(), kind: DeviceKind::Earbuds, percent: 20, buds: Some(buds), ..Default::default() };
        for ring in [false, true] {
            let mut app = App { ring, ..Default::default() };
            for (style, _) in &BudsStyle::ALL[1..] {
                let layers = app.buds_layers(&d, *style, (false, true), [None; 2], rgb(255, 255, 255), 1.0);
                let p = Piece::block(Some(0), &layers, 255, 0);
                assert!(p.whole && p.m.w > p.m.h && p.m.h <= 40, "{style:?} ring {ring}: {}x{}", p.m.w, p.m.h);
                if ring && *style == BudsStyle::Apart {
                    assert_eq!((p.m.w, p.m.h), (28 + 3 + 28, 28));
                }
            }
        }
        // Every layout of the menu looks its own in ring style too.
        let mut app = App { ring: true, ..Default::default() };
        let mut seen: Vec<Vec<u8>> = Vec::new();
        for (style, _) in &BudsStyle::ALL[1..4] {
            let layers = app.buds_layers(&d, *style, (false, true), [None; 2], rgb(255, 255, 255), 1.0);
            let a = Piece::block(Some(0), &layers, 255, 0).m.a;
            assert!(!seen.contains(&a), "{style:?}");
            seen.push(a);
        }
        let bare = Piece::block(Some(0), &app.buds_layers(&d, BudsStyle::Apart, (false, true), [None; 2], rgb(255, 255, 255), 1.0), 255, 0).m.w;
        app.ring_percent = true;
        assert!(Piece::block(Some(0), &app.buds_layers(&d, BudsStyle::Apart, (false, true), [None; 2], rgb(255, 255, 255), 1.0), 255, 0).m.w > bare);
        let icon = buds_mask(32, true, true);
        let (l, r) = (half_mask(&icon, false), half_mask(&icon, true));
        assert!(l.w > 4 && l.w <= 16 && (l.w - r.w).abs() <= 1);
    }

    #[test]
    fn level_colours_paint_the_number() {
        use settings::LevelBand::*;
        let white = rgb(255, 255, 255);
        let mut app = App::default();
        // Off (the default): as before.
        assert_eq!(pieces_of(&mut app, speaker(50))[1].color, white);
        app.level_colors = true;
        assert_eq!(pieces_of(&mut app, speaker(50))[1].color, ui::band_color(High, false));
        assert_eq!(pieces_of(&mut app, speaker(25))[1].color, ui::band_color(Mid, false));
        assert_eq!(pieces_of(&mut app, speaker(10))[1].color, ui::band_color(Low, false));
        // The icon keeps its colour.
        assert_eq!(pieces_of(&mut app, speaker(25))[0].color, white);
        // On power: the normal colour, and the green bolt.
        let p = pieces_of(&mut app, DeviceStatus { charging: true, ..speaker(25) });
        assert_eq!(p[1].color, white);
        assert_eq!(p.last().unwrap().color, ui::charging_color(false));
    }

    #[test]
    fn level_colours_paint_the_ring_arc_only() {
        let mut app = App { ring: true, level_colors: true, ..Default::default() };
        let p = pieces_of(&mut app, speaker(25));
        assert_eq!(p[0].second.as_ref().unwrap().1, ui::band_color(settings::LevelBand::Mid, false));
        assert_eq!(p[0].color, rgb(255, 255, 255));
        // On power the arc stays green.
        let p = pieces_of(&mut app, DeviceStatus { charging: true, ..speaker(25) });
        assert_eq!(p[0].second.as_ref().unwrap().1, ui::charging_color(false));
    }

    #[test]
    fn level_colours_give_each_bud_its_own() {
        use settings::LevelBand::*;
        let mut app = App { level_colors: true, ..Default::default() };
        let buds = batteryhub::device::Buds { left: 50, right: 10, ..Default::default() };
        let d = DeviceStatus { kind: DeviceKind::Earbuds, buds: Some(buds), ..speaker(10) };
        let p = pieces_of(&mut app, d);
        assert_eq!(p[1].color, ui::band_color(High, false));
        assert_eq!(p[1].second.as_ref().unwrap().1, ui::band_color(Low, false));
    }

    #[test]
    fn a_look_keeps_its_switches_in_order() {
        let look = Look { compact: true, level_colors: true, show_bar: true, ..Default::default() };
        assert_eq!(look.switches(), [false, true, false, false, false, true, false, false, true]);
        assert_eq!(Look::from_switches(look.switches(), HashSet::new()), look);
    }

    #[test]
    fn a_reading_keeps_its_place_as_the_figures_change() {
        let r = |text: &str| drawn::Reading { text: text.into(), room: vec!["888M/s".into(), "88.8M/s".into()], ..Default::default() };
        let mut app = App::default();
        let (_, _, text, _, _, speed) = app.strip_fonts(1.0);
        for font in [text, speed] {
            let size = |t: &str| (reading_lines(&r(t), font, false, None).w, reading_lines(&r(t), font, false, None).h);
            assert_eq!(size("\u{2191} 0B/s\n\u{2193} 1K/s"), size("\u{2191} 88.1M/s\n\u{2193} 888M/s"));
            assert!(reading_lines(&r("\u{2191} 1\n\u{2193} 2"), font, false, Some(60)).h >= 60);
        }
        assert_ne!(arrow(true, 12), arrow(false, 12));
    }

    #[test]
    fn level_colours_leave_the_readings_alone() {
        let mut app = App { level_colors: true, ..Default::default() };
        let cpu = DeviceStatus { kind: DeviceKind::Reading, ..speaker(90) };
        assert_eq!(pieces_of(&mut app, cpu)[1].color, rgb(255, 255, 255));
    }

    #[test]
    fn ring_style_marks_an_unknown_level() {
        let mut app = App { ring: true, ..Default::default() };
        // On power too: still no bolt, arc or power colour.
        let on_power = DeviceStatus { charging: true, ..speaker(-1) };
        for d in [speaker(-1), on_power] {
            let p = pieces_of(&mut app, d);
            assert_eq!(p.len(), 2); // the ring and the "?", no bolt
            assert_eq!((p[0].m.w, p[0].m.h), (28, 28));
            let top = p[0].m.a[2 * 28 + 14];
            assert!(top > 0 && top < 128); // a closed, faint ring
            assert!(p[0].second.is_none()); // with nothing filled
            assert_eq!(p[0].color, rgb(255, 255, 255));
            let (_, _, text, _, _, _) = app.strip_fonts(1.0);
            let q = mask("?", text, false);
            assert!(q.a.iter().any(|&a| a > 0));
            assert_eq!(p[1].m.a, q.a);
        }
        // A coarse level is shown instead of the "?".
        let p = pieces_of(&mut app, DeviceStatus { level_text: "Low".into(), ..speaker(-1) });
        let (_, _, text, _, _, _) = app.strip_fonts(1.0);
        assert_eq!(p[1].m.a, mask("Low", text, false).a);
    }

    #[test]
    fn the_connection_mark_moves_nothing() {
        let buds = batteryhub::device::Buds { left: 50, right: 60, ..Default::default() };
        let earbuds = DeviceStatus { kind: DeviceKind::Earbuds, buds: Some(buds), ..speaker(50) };
        let sizes = |p: &[Piece]| p.iter().map(|p| (p.m.w, p.m.h, p.gap_after)).collect::<Vec<_>>();
        for d in [speaker(-1), speaker(60), DeviceStatus { charging: true, ..speaker(60) }, earbuds] {
            let d = DeviceStatus { via: "Bluetooth".into(), ..d };
            for ring_percent in [false, true] {
                let mut app = App { ring: true, ring_percent, ..Default::default() };
                let plain = pieces_of(&mut app, d.clone());
                app.connection_icons = true;
                let marked = pieces_of(&mut app, d.clone());
                assert_eq!(sizes(&plain), sizes(&marked));
                assert!(plain[0].badge.is_none() && marked[0].badge.is_some());
            }
            // Beside the level it takes room, given back the moment it is switched off, not once
            // it has faded: what stands beside the widget is moved up to it only then.
            let mut app = App::default();
            let plain = sizes(&pieces_of(&mut app, d.clone()));
            app.connection_icons = true;
            assert_eq!(pieces_of(&mut app, d.clone()).len(), plain.len() + 1);
            app.connection_icons = false;
            app.badge_at = Some((Instant::now(), false));
            assert_eq!(sizes(&pieces_of(&mut app, d)), plain);
        }
    }

    #[test]
    fn ring_style_fills_a_speaker_with_a_level() {
        let mut app = App { ring: true, ..Default::default() };
        for percent in [60, 100] {
            let p = pieces_of(&mut app, speaker(percent));
            assert_eq!(p.len(), 1);
            let (arc, _) = p[0].second.as_ref().unwrap();
            assert!(arc.a[14 * 28 + 25] > 128);
        }
    }

    #[test]
    fn only_devices_sharing_a_kind_get_a_caption() {
        let item = |d: DeviceStatus| Item { key: d.key.clone(), dev: Some(d), vis: Some(0), f: 1.0, p: 1.0 };
        let named = |name: &str, kind| DeviceStatus { name: name.into(), kind, ..speaker(50) };
        let items = [item(named("Viper V2", DeviceKind::Mouse)), item(named("Speaker", DeviceKind::Speaker)), item(named("Viper V3", DeviceKind::Mouse))];
        let c = item_captions(&items);
        assert_eq!((c.len(), c[&0].as_str(), c[&2].as_str()), (2, "V2", "V3"));
        let icon = Mask { w: 4, h: 4, a: vec![255; 16] };
        let m = captioned(&icon, &Mask { w: 2, h: 2, a: vec![9; 4] });
        assert_eq!((m.w, m.h, m.a[0], m.a[15], m.a[5]), (4, 4, 255, 9, 0));
    }

    #[test]
    fn ring_bar_and_percent_compose_all_combinations() {
        let charging = DeviceStatus { charging: true, ..speaker(55) };
        let cases = [
            (false, true, false, 2),
            (true, false, false, 1),
            (true, true, false, 2),
            (false, true, true, 2),
            (false, false, true, 2),
            (true, true, true, 2),
            (true, false, true, 2),
            (false, false, false, 1),
        ];
        for (ring, show_percent, show_bar, expected_non_charging) in cases {
            let mut app = App { ring, percent_off: !show_percent, ring_percent: show_percent, show_bar, ..Default::default() };
            let p = pieces_of(&mut app, speaker(55));
            assert_eq!(p.len(), expected_non_charging, "ring={ring} pct={show_percent} bar={show_bar}");
            let mut view = View::default();
            let item = Item { key: "test:speaker".into(), dev: Some(speaker(55)), vis: Some(0), f: 1.0, p: 1.0 };
            app.render_row(Some(&mut view), &p, &[item], 48, 1.0, 0.0, false, 8.0);
            assert!(view.size.cx > 0 && view.size.cy == 48);

            let pc = pieces_of(&mut app, charging.clone());
            let expected_charging = if ring { expected_non_charging } else { expected_non_charging + 1 };
            assert_eq!(pc.len(), expected_charging, "charging ring={ring} pct={show_percent} bar={show_bar}");
        }
        let mut stacked = App { show_bar: true, ..Default::default() };
        let mut plain = App::default();
        assert!(pieces_of(&mut stacked, speaker(55))[1].m.h > pieces_of(&mut plain, speaker(55))[1].m.h);
    }

    #[test]
    fn unknown_level_without_ring_style_is_icon_and_question_mark() {
        let mut app = App::default();
        let p = pieces_of(&mut app, speaker(-1));
        assert_eq!(p.len(), 2);
        let (icons, _, text, _, _, _) = app.strip_fonts(1.0);
        assert_eq!(p[0].m.a, device_icon(&speaker(-1), icons, false).a);
        assert_eq!(p[1].m.a, mask("?", text, false).a);
    }

    #[test]
    fn quick_dpi_updates_the_active_stage_without_replacing_battery_status() {
        let hw = (0x1532, 0x00A6);
        let key = "razer:00a6";
        let old = DpiState { active: 0, stages: vec![(1, 800), (2, 500)] };
        let fresh = DpiState { active: 1, ..old.clone() };
        let status = DeviceStatus { key: key.into(), hw: Some(hw), dpi: Some(old.clone()), connected: true, percent: 73, ..Default::default() };
        let mut app = App::default();
        app.devices.insert(key.into(), Tracked { status, seen: Instant::now(), reported: String::new() });
        assert!(app.apply_dpi_reads(vec![(key.into(), hw, fresh.clone())]));
        assert_eq!(app.devices[key].status.dpi, Some(fresh.clone()));
        assert_eq!(app.devices[key].status.percent, 73);
        app.dpi_confirmed_during_poll.insert(key.into());
        assert!(!app.apply_dpi_reads(vec![(key.into(), hw, old)]));
        assert_eq!(app.devices[key].status.dpi, Some(fresh));
    }

    #[test]
    fn vibration_poll_waits_for_game_exit_and_manual_refresh_can_still_request_a_read() {
        // A read already in flight lets us observe follow-up requests without querying hardware.
        let mut app = App { polling: true, ..Default::default() };
        app.poll_for_vibration(true);
        assert!(app.poll_skipped);
        assert!(!app.pending_change);

        assert!(app.game_pause(false));
        assert!(std::mem::take(&mut app.pending_change));
        assert!(!app.game_pause(false));
        assert!(!app.pending_change);

        app.poll_for_vibration(true);
        app.manual_refresh(true);
        assert!(app.manual && app.forget && app.pending_change);
    }

    #[test]
    fn hs5_dongle_is_visible_even_before_the_first_measurement() {
        let mut app = App { forgot_at: batteryhub::history::now_secs(), ..Default::default() };
        let hw = (0x10D6, 0xB011);
        let key = batteryhub::drivers::atk_n9v2::HS5_KEY;
        let off = DeviceStatus {
            key: key.into(), name: "Dark Project HS5 V2".into(), hw: Some(hw),
            connected: false, kind: DeviceKind::Headset, ..Default::default()
        };
        app.on_quick_result(vec![off], &[hw]);
        assert!(app.quick_hardware().contains(&hw));
        assert!(!app.devices.contains_key(key));
        app.on_quick_result(vec![], &[(0x1234, 0x5678)]);
        let list = app.dashboard_devices();
        let (shown, _) = list.iter().find(|(s, _)| s.key == key).unwrap();
        assert!(!shown.connected);
        assert!(shown.percent < 0);
        app.on_quick_result(vec![], &[hw]);
        assert!(app.offline_hs5.is_none());
        assert!(!app.quick_hardware().contains(&hw));
    }

    #[test]
    fn quick_reads_watch_mchose_dock_charging_without_polling_every_mouse() {
        let mut app = App::default();
        let mut add = |key: &str, kind, hw, asleep| {
            app.devices.insert(key.into(), Tracked {
                status: DeviceStatus { key: key.into(), kind, hw, asleep, percent: 72, ..Default::default() },
                seen: Instant::now(), reported: String::new(),
            });
        };
        add("a7", DeviceKind::Mouse, Some((0x3837, 0x1018)), false);
        add("mt760", DeviceKind::Mouse, Some((0x24AE, 0x1870)), false);
        add("other", DeviceKind::Mouse, Some((0x1234, 0x5678)), false);
        add("same-pid-other-vendor", DeviceKind::Mouse, Some((0x1234, 0x1018)), false);
        add("headset", DeviceKind::Headset, Some((0x0951, 0x173F)), false);
        add("sleeping", DeviceKind::Mouse, Some((0x1234, 0x0001)), true);
        add("bluetooth", DeviceKind::Mouse, None, false);
        app.offline_hw.insert((0x1234, 0x0002));
        let expected: HashSet<_> = [(0x3837, 0x1018), (0x24AE, 0x1870), (0x0951, 0x173F), (0x1234, 0x0001), (0x1234, 0x0002)].into();
        assert_eq!(app.quick_hardware(), expected);
        // Plugging in and unplugging changes the same receiver's status, not its eligibility.
        app.devices.get_mut("a7").unwrap().status.charging = true;
        assert_eq!(app.quick_hardware(), expected);
    }

    #[test]
    fn a_missed_push_report_keeps_the_last_measurement_and_retries() {
        let mut app = App { forgot_at: batteryhub::history::now_secs(), ..Default::default() };
        let hw = (0x24AE, 0x1464);
        let key = "demo:rapoo";
        let seen = Instant::now();
        let reading = DeviceStatus {
            key: key.into(),
            kind: DeviceKind::Mouse,
            hw: Some(hw),
            percent: 74,
            measured_at: Some(42),
            grace_sec: 1800,
            retry_on_silent_read: true,
            ..Default::default()
        };
        app.devices.insert(key.into(), Tracked { status: reading.clone(), seen, reported: String::new() });
        assert!(app.quick_hardware().is_empty());

        let tracked = app.devices.get_mut(key).unwrap();
        assert!(tracked.keep_after_missed_read(true, false, 0));
        assert!(!tracked.status.asleep);
        assert!(tracked.status.awaiting_report);
        assert!(!tracked.status.has_live_state());
        assert_eq!((tracked.status.percent, tracked.status.measured_at, tracked.seen), (74, Some(42), seen));
        assert!(tip_of(&tracked.status).contains(&tr(AWAITING_REPORT_LABEL)));
        assert_eq!(app.quick_hardware(), HashSet::from([hw]));

        let next = DeviceStatus { percent: 73, measured_at: Some(43), ..reading };
        app.on_quick_result(vec![next], &[hw]);
        let tracked = app.devices.get_mut(key).unwrap();
        assert_eq!((tracked.status.percent, tracked.status.measured_at), (73, Some(43)));
        assert!(tracked.status.has_live_state());
        assert!(!tracked.keep_after_missed_read(false, false, 0));
        assert!(app.quick_hardware().is_empty());
    }

    #[test]
    fn only_the_changed_part_is_sent() {
        let old = vec![0u32; 5 * 4];
        assert_eq!(changed_part(&old, &old, 5), None);
        let mut new = old.clone();
        new[5 + 3] = 1;
        new[2 * 5 + 1] = 1;
        assert_eq!(changed_part(&old, &new, 5), Some(RECT { left: 1, top: 1, right: 4, bottom: 3 }));
        new[0] = 1;
        new[19] = 1;
        assert_eq!(changed_part(&old, &new, 5), Some(RECT { left: 0, top: 0, right: 5, bottom: 4 }));
    }

    #[test]
    fn passive_listener_hydrates_from_history_and_updates_on_live_push() {
        let mut app = App { forgot_at: batteryhub::history::now_secs(), ..Default::default() };
        let hw = (0x24AE, 0x1870);
        let key = "rapoo:1870";
        app.history.record(key, 100, 85, false, false, 960);

        let initial = DeviceStatus { key: key.into(), name: "Rapoo MT760".into(), kind: DeviceKind::Mouse, hw: Some(hw), grace_sec: 1800, percent: -1, ..Default::default() };
        app.merge(vec![initial.clone()]);
        let tracked = app.devices.get(key).unwrap();
        assert_eq!((tracked.status.percent, tracked.status.awaiting_report, tracked.status.measured_at), (85, true, Some(100)));

        let live = DeviceStatus { percent: 84, measured_at: Some(120), ..initial.clone() };
        app.on_live_push(live);
        let tracked = app.devices.get(key).unwrap();
        assert_eq!((tracked.status.percent, tracked.status.awaiting_report, tracked.status.measured_at), (84, false, Some(120)));

        app.merge(vec![initial]);
        let tracked = app.devices.get(key).unwrap();
        assert_eq!((tracked.status.percent, tracked.status.awaiting_report, tracked.status.measured_at), (84, false, Some(120)));
    }

    #[test]
    fn a_quick_read_keeps_the_other_connection_of_a_joined_device() {
        let receiver = Some((1, 2));
        let reading = |hw, connected, percent| DeviceStatus { key: "bt".into(), hw, connected, percent, ..Default::default() };
        let mut app = App { merged: [("usb".to_string(), "bt".to_string())].into(), ..Default::default() };
        let show = |app: &mut App, s: DeviceStatus| {
            app.devices.insert("bt".into(), Tracked { status: s, seen: Instant::now(), reported: String::new() });
        };
        let quick = |app: &mut App, s: DeviceStatus| {
            let mut fresh = vec![s];
            app.keep_other_connections(&mut fresh);
            fresh.len()
        };
        // Shown over Bluetooth: the receiver that is off says nothing about it.
        show(&mut app, reading(None, true, 50));
        assert_eq!(quick(&mut app, reading(receiver, false, -1)), 0);
        assert_eq!(quick(&mut app, reading(receiver, true, -1)), 0);
        assert_eq!(quick(&mut app, reading(receiver, true, 60)), 1);
        assert!(!app.pending_change);
        // Shown through the receiver: it counts, and going off asks for a full read.
        show(&mut app, reading(receiver, true, 60));
        assert_eq!(quick(&mut app, reading(receiver, false, -1)), 1);
        assert!(app.pending_change);
    }

    #[test]
    fn a_card_picture_is_covered_by_the_card_colour_and_keeps_the_border_and_the_text() {
        use batteryhub::custom_icon::Sprite;
        let (w, h) = (60, 40);
        let red = Sprite { w: 2, h: 2, px: vec![0xFFFF_0000; 4] };
        let mut px = vec![0u32; (w * h) as usize];
        let text = 0xFF00_FF00; // an opaque green pixel of the content
        px[(20 * w + 30) as usize] = text;
        blend_background(&red, w, h, 8, rgb(0, 0, 0), 50, &mut px);
        let at = |x: i32, y: i32| px[(y * w + x) as usize];
        // Half red, half the card's black, fully opaque.
        let mid = at(10, 10);
        assert_eq!(mid >> 24, 255);
        assert!(((mid >> 16) & 255).abs_diff(128) <= 1 && (mid >> 8) & 255 == 0 && mid & 255 == 0, "{mid:08X}");
        // The content stays on top, the one-pixel border and the outer corner are left to the frame.
        assert_eq!(at(30, 20), text);
        assert_eq!(at(0, 20), 0);
        assert_eq!(at(w - 1, 20), 0);
        assert_eq!(at(20, 0), 0);
        assert_eq!(at(1, 1) >> 24, 0);
        // Full dimming hides the picture, none shows it as it is.
        let mut covered = vec![0u32; (w * h) as usize];
        blend_background(&red, w, h, 8, rgb(0, 0, 0), 100, &mut covered);
        assert_eq!(covered[(10 * w + 10) as usize], 0xFF00_0000);
        let mut bare = vec![0u32; (w * h) as usize];
        blend_background(&red, w, h, 8, rgb(0, 0, 0), 0, &mut bare);
        assert_eq!(bare[(10 * w + 10) as usize], 0xFFFF_0000);
    }

    #[test]
    fn a_custom_icon_keeps_its_shape_and_is_dimmed_once() {
        use batteryhub::custom_icon::Sprite;
        // One opaque pixel, one clear one.
        let sprite = Sprite { w: 2, h: 1, px: vec![0xFFFF_0000, 0] };
        let p = rgba_piece(None, sprite.clone(), rgb(255, 255, 255), 120, 0);
        assert_eq!(p.m.a, [255, 0]); // the glow follows the image, not its square
        assert_eq!((p.color, p.alpha), (rgb(255, 255, 255), 120));
        let (base, arc) = ring_masks_with(&ring_centre(2, 1), 28, 2.5, 1.0, 0.0, 1.0);
        let px = compose_ring(&base, &arc, &sprite, rgb(255, 255, 255), rgb(0, 255, 0));
        assert_eq!(px[14 * 28 + 25], 0xFF00_FF00); // the filled ring, fully opaque
        // The 2 x 1 image sits at (13, 13): its clear pixel shows nothing behind it (#967).
        assert_eq!((px[13 * 28 + 13], px[13 * 28 + 14]), (0xFFFF_0000, 0));
    }

    #[test]
    fn unknown_level_starts_no_ring_animation() {
        let mut app = App { ring: true, ..Default::default() };
        let charging = |percent| DeviceStatus { charging: true, ..speaker(percent) };
        app.track_ring_power(&charging(-1), Instant::now());
        assert!(app.ring_charge.is_empty());
        app.track_ring_power(&charging(50), Instant::now());
        assert_eq!(app.ring_charge.len(), 1);
        // The level gets lost while an animation runs: it is dropped.
        app.track_ring_power(&charging(-1), Instant::now());
        assert!(app.ring_charge.is_empty());
    }

    #[test]
    fn badge_toggle_animates_in_both_directions() {
        assert_eq!(badge_progress(0.0, true), 0.0);
        assert_eq!(badge_progress(BADGE_MS, true), 1.0);
        assert_eq!(badge_progress(0.0, false), 1.0);
        assert_eq!(badge_progress(BADGE_MS, false), 0.0);
        assert!((badge_progress(BADGE_MS / 2.0, true) - 0.5).abs() < 0.001);
        assert!((badge_progress(BADGE_MS / 2.0, false) - 0.5).abs() < 0.001);
        assert_eq!(badge_progress(BADGE_MS * 2.0, true), 1.0);
    }

    #[test]
    fn widgets_push_the_strip_left() {
        // Free spot: unchanged.
        assert_eq!(shift_left_of(1500, 100, 4, &[(1300, 1400)]), 1500);
        // Overlaps a meter at 1550..1650: moves left of it.
        assert_eq!(shift_left_of(1560, 100, 4, &[(1550, 1650)]), 1446);
        // Two widgets side by side: ends left of both.
        assert_eq!(shift_left_of(1560, 100, 4, &[(1550, 1650), (1400, 1500)]), 1296);
    }

    /// A Windows 11 taskbar with its icons on the left (Start, task view, 12 task buttons up to
    /// `buttons_end`) and the weather button next to the notification area, which starts at 1598:
    /// the items UI Automation reported on such a taskbar, the weather button's parts included.
    fn left_aligned_bar(buttons_end: i32) -> Vec<(i32, i32)> {
        let mut v: Vec<(i32, i32)> = (0..buttons_end / 44).map(|i| (i * 44, i * 44 + 44)).collect();
        v.extend([(1434, 1586), (1442, 1578), (1442, 1578), (1445, 1469), (1477, 1502), (1477, 1523)]);
        v
    }

    #[test]
    fn taskbar_items_push_the_strip_left_of_them() {
        // 179 px wide, 2 px from the notification area: over the weather button (1434..1586).
        // Plenty of room between the task buttons (to 616) and it: sits right left of it.
        assert_eq!(clear_spot(1417, 179, 4, &left_aligned_bar(616), 616 + 4), 1434 - 4 - 179);
    }

    #[test]
    fn a_free_spot_is_kept() {
        assert_eq!(clear_spot(1200, 179, 4, &left_aligned_bar(616), 616 + 4), 1200);
    }

    #[test]
    fn the_strip_never_jumps_over_the_task_buttons() {
        // The task buttons reach 1320: left of the weather button there are only 114 px. Moving
        // further would put it among or before the task buttons, so it stays (no room there).
        assert_eq!(clear_spot(1417, 179, 4, &left_aligned_bar(1320), 1320 + 4), 1417);
    }

    #[test]
    fn a_new_taskbar_alignment_is_noticed_once() {
        let mut last = None;
        // The first look only learns it.
        assert!(!alignment_changed(&mut last, true));
        assert!(!alignment_changed(&mut last, true));
        // Centred -> left, then left -> centred.
        assert!(alignment_changed(&mut last, false));
        assert!(!alignment_changed(&mut last, false));
        assert!(alignment_changed(&mut last, true));
    }

    #[test]
    fn the_strip_never_jumps_over_centred_task_buttons() {
        // Centred Windows 11 taskbar: the weather button at the left end, 22 centred items up to
        // 1440. The strip next to the clock (1417..1596) overlaps them: it stays (rings next).
        let mut items = vec![(12, 160)];
        items.extend((0..22).map(|i| (472 + i * 44, 516 + i * 44)));
        let floor = batteryhub::tray_probe::task_buttons_end(&items, 0, 48, true) + 4;
        assert_eq!(clear_spot(1417, 179, 4, &items, floor), 1417);
        // The rings (128 px, from 1468) are clear of them as they are.
        assert_eq!(clear_spot(1468, 128, 4, &items, floor), 1468);
    }

    #[test]
    fn the_narrower_ring_style_fits_where_the_full_one_does_not() {
        // Task buttons to 1276: the 158 px left of the weather button are too few for 179 px,
        // enough for the 128 px rings.
        assert_eq!(clear_spot(1417, 179, 4, &left_aligned_bar(1276), 1276 + 4), 1417);
        assert_eq!(clear_spot(1598 - 128 - 2, 128, 4, &left_aligned_bar(1276), 1276 + 4), 1434 - 4 - 128);
    }

    #[test]
    fn earbuds_icon_greys_the_bud_that_is_not_reported() {
        let both = buds_mask(32, true, true);
        let right_only = buds_mask(32, false, true);
        let sum = |m: &Mask, left: bool| -> u32 {
            (0..m.h).flat_map(|y| (0..m.w).map(move |x| (x, y))).filter(|(x, _)| (x * 2 < m.w) == left).map(|(x, y)| m.a[(y * m.w + x) as usize] as u32).sum()
        };
        assert!(sum(&both, true) > 1000 && sum(&both, false) > 1000);
        assert_eq!(sum(&right_only, false), sum(&both, false));
        assert!(sum(&right_only, true) * 2 < sum(&both, true));
        if let Some(path) = std::env::var_os("BH_DUMP_BUDS") {
            // Big preview for a look: both buds over the right one alone.
            let m = buds_mask(96, true, true);
            let r = buds_mask(96, false, true);
            let mut out = format!(
                "P2
{} {}
255
",
                m.w,
                m.h * 2
            );
            for a in m.a.iter().chain(r.a.iter()) {
                out.push_str(&format!("{} ", 255 - a));
            }
            std::fs::write(path, out).unwrap();
        }
    }

    #[test]
    fn drawn_texts_are_kept_until_the_fonts_go() {
        let fonts = Fonts::new(1.0, TEXT_SIZE_DEFAULT, false);
        let (mut drawn, key) = (0, (fonts.text.0 as isize, false, "42%".to_string()));
        for _ in 0..3 {
            let m = cached_mask(key.clone(), || {
                drawn += 1;
                draw_mask("42%", fonts.text, false, false)
            });
            assert_eq!(m.a, mask("42%", fonts.text, false).a);
        }
        assert_eq!(drawn, 1);
        // The cache never grows past its limit.
        for i in 0..2000 {
            mask(&format!("{i}%"), fonts.text, false);
        }
        MASKS.with(|c| assert!(c.borrow().1 <= MASK_CACHE_BYTES));
        drop(fonts);
        MASKS.with(|c| assert!(c.borrow().0.is_empty()));
    }

    #[test]
    fn keep_last_level_duration_covers_sleep_and_disconnects() {
        let rx = Some((0x373B, 0x11D9));
        // Sleeping 2.4 GHz mouse on a plugged receiver stays retained for 24h, expires at 24h.
        assert!(retain_asleep_on_disconnect(rx, true, 23 * 3600, 24, false, false));
        assert!(!retain_asleep_on_disconnect(rx, true, 24 * 3600, 24, false, false));
        // Unplugged USB receiver/cable is still removed immediately.
        assert!(!retain_asleep_on_disconnect(rx, false, 10, 24, false, false));
        // Bluetooth/BLE devices without a USB receiver stay retained for the configured duration.
        assert!(retain_asleep_on_disconnect(None, false, 47 * 3600, 48, false, false));
        assert!(retain_asleep_on_disconnect(None, false, 6 * 86_400, 168, false, false));
        // Driver default (0), the add-ons' readings, and demo devices are never retained here.
        assert!(!retain_asleep_on_disconnect(None, false, 10, 0, false, false));
        assert!(!retain_asleep_on_disconnect(None, false, 10, 24, true, false));
        assert!(!retain_asleep_on_disconnect(None, false, 10, 24, false, true));
    }
}
