//! Widgets pulled off the taskbar. A widget dragged away from the taskbar is shown in a small
//! always-on-top window of its own, on a plate; dragged back onto the taskbar (or "Return to the
//! taskbar" in its menu) it flies home. The widget itself keeps being rendered as usual: this only
//! shows its picture elsewhere and keeps the taskbar from placing it. One device can come loose on
//! its own (key "dev:<device>"), and loose widgets dropped on each other share one window.
use super::*;
use std::cell::{Cell, RefCell};

const VALUE: &str = "FloatingWidgets";
const CLASS: windows::core::PCWSTR = w!("BatteryHubFloat");
/// How far off the taskbar a dragged widget comes loose (px at 100 %).
const LOOSE: f32 = 36.0;
const OUT_MS: f32 = 320.0;
const HOME_MS: f32 = 420.0;
/// Room around the picture in its window, for the shadow and the lift while it is carried (px at 100 %).
const ROOM: f32 = 18.0;
const MORPH_MS: f32 = 340.0;
/// A menu of ours is open: the windows do not put themselves back on top of it.
static MENU_UP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(super) const FULLSCREEN_LABEL: &str = batteryhub::i18n::n_("Hide floating widgets in full screen");

pub(super) fn hide_in_fullscreen() -> bool {
    batteryhub::util::reg_get_dword(SETTINGS_KEY, "FloatHideFullscreen").unwrap_or(1) != 0
}

pub(super) fn toggle_hide_in_fullscreen() {
    save_dword("FloatHideFullscreen", !hide_in_fullscreen() as u32);
}

pub(super) const EVERYWHERE_LABEL: &str = batteryhub::i18n::n_("Show on all monitors");

/// The devices' widgets off the taskbar have a copy on every monitor.
pub(super) fn devices_everywhere() -> bool {
    batteryhub::util::reg_get_dword(SETTINGS_KEY, "FloatAllMonitors").unwrap_or(0) != 0
}

pub(super) fn toggle_devices_everywhere() {
    save_dword("FloatAllMonitors", !devices_everywhere() as u32);
}

/// A game, a video or anything else fills the whole monitor `hwnd` is on, in front.
fn fullscreen_there(hwnd: HWND) -> bool {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    unsafe {
        let front = GetForegroundWindow();
        let mut class = [0u16; 64];
        let n = GetClassNameW(front, &mut class).max(0) as usize;
        if front.0.is_null() {
            return false;
        }
        // The shell's own surfaces (a taskbar thumbnail, Task View) can cover a monitor too.
        let (mut owner, mut shell) = (0u32, 0u32);
        GetWindowThreadProcessId(front, Some(&mut owner));
        GetWindowThreadProcessId(GetShellWindow(), Some(&mut shell));
        if owner == shell && shell != 0 {
            return false;
        }
        if matches!(String::from_utf16_lossy(&class[..n]).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "BatteryHubFloat") {
            return false;
        }
        let monitor = MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST);
        let (mut r, mut info) = (RECT::default(), MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() });
        if monitor != MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) || GetWindowRect(front, &mut r).is_err() || !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return false;
        }
        // A maximised window covers a monitor that has no taskbar: that is not full screen.
        let framed = GetWindowLongW(front, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
        if IsZoomed(front).as_bool() && (framed || info.rcWork == info.rcMonitor) {
            return false;
        }
        covers(r, info.rcMonitor) && !only_an_overlay(hwnd)
    }
}

/// The widget at `hwnd` is to make room for something in full screen: looked at ten times a second
/// at most, a frame is drawn far more often.
fn full_screen_at(hwnd: HWND) -> bool {
    thread_local! {
        static SEEN: RefCell<HashMap<isize, (bool, Instant)>> = RefCell::default();
    }
    let h = hwnd.0 as isize;
    if let Some(v) = SEEN.with_borrow(|s| s.get(&h).filter(|s| s.1.elapsed().as_millis() < 100).map(|s| s.0)) {
        return v;
    }
    let v = hide_in_fullscreen() && really_full_screen(h, fullscreen_there(hwnd));
    SEEN.with_borrow_mut(|s| s.insert(h, (v, Instant::now())));
    v
}

/// `a` with `e` 256ths of `b`, all four channels.
pub(super) fn mix(a: u32, b: u32, e: u32) -> u32 {
    const M: u32 = 0x00FF_00FF;
    let low = ((a & M) * (256 - e) + (b & M) * e + 0x0080_0080) >> 8 & M;
    low | ((a >> 8 & M) * (256 - e) + (b >> 8 & M) * e + 0x0080_0080) & !M
}

/// `img` stretched to `tw` x `th`. Whole numbers only: this runs at every frame of a change.
fn stretched(img: &[u32], w: i32, h: i32, tw: i32, th: i32) -> Vec<u32> {
    if (w, h) == (tw, th) {
        return img.to_vec();
    }
    // For each place of the new size: the two pixels it lies between, and how near the second is.
    let between = |n: i32, of: i32| -> Vec<(usize, usize, u32)> {
        (0..n)
            .map(|i| {
                let at = (i as f32 + 0.5) * of as f32 / n as f32 - 0.5;
                let first = at.floor();
                ((first as i32).clamp(0, of - 1) as usize, (first as i32 + 1).clamp(0, of - 1) as usize, ((at - first) * 256.0).round() as u32)
            })
            .collect()
    };
    let (columns, wide) = (between(tw, w), w as usize);
    let mut out = Vec::with_capacity((tw * th) as usize);
    let mut row = vec![0u32; wide];
    for (y0, y1, e) in between(th, h) {
        for ((v, a), b) in row.iter_mut().zip(&img[y0 * wide..][..wide]).zip(&img[y1 * wide..][..wide]) {
            *v = mix(*a, *b, e);
        }
        out.extend(columns.iter().map(|&(x0, x1, e)| mix(row[x0], row[x1], e)));
    }
    out
}

/// One frame of `old` turning into `new`, `p` 0 to 1: the size goes over, the pictures cross-fade.
/// `pin`: none, both pictures are stretched to the size between (a new look); else both keep their
/// pixels and lie at that share of the room left (a widget joined or taken away: what stays where
/// it was does not move, the rest fades in or out).
fn morphed(old: (&[u32], i32, i32), new: (&[u32], i32, i32), p: f32, pin: Option<(f32, f32)>) -> (Vec<u32>, i32, i32) {
    let e = p * p * (3.0 - 2.0 * p);
    let lerp = |a: i32, b: i32| (a as f32 + (b - a) as f32 * e).round().max(1.0) as i32;
    let (w, h) = (lerp(old.1, new.1), lerp(old.2, new.2));
    let laid = |img: &[u32], iw: i32, ih: i32| match pin {
        None => stretched(img, iw, ih, w, h),
        Some((fx, fy)) => {
            let mut out = vec![0u32; (w * h) as usize];
            let (dx, dy) = (((w - iw) as f32 * fx).round() as i32, ((h - ih) as f32 * fy).round() as i32);
            for y in 0.max(-dy)..ih.min(h - dy) {
                for x in 0.max(-dx)..iw.min(w - dx) {
                    out[((y + dy) * w + x + dx) as usize] = img[(y * iw + x) as usize];
                }
            }
            out
        }
    };
    let (a, b) = (laid(old.0, old.1, old.2), laid(new.0, new.1, new.2));
    let e = (e * 256.0).round() as u32;
    let out = a.iter().zip(&b).map(|(&a, &b)| mix(a, b, e)).collect();
    (out, w, h)
}

#[derive(Clone, Copy)]
enum Anim {
    Out(Instant),
    /// Flying to a place on the taskbar (screen): since when, from where, to where.
    Home(Instant, POINT, POINT),
}

struct Float {
    /// The widgets in this window, in the order they joined it.
    keys: Vec<String>,
    /// Where each widget is in the picture as last drawn (same order as far as they are shown).
    parts: Vec<(String, RECT)>,
    locked: bool,
    /// Where it is drawn: it follows `at` smoothly. And how far it is lifted, 0..1.
    vis: (f32, f32),
    lift: f32,
    /// The widget being dragged to another place in this window.
    sorting: Option<String>,
    /// Where in that widget the mouse took it: the widget stays under the mouse while it is moved.
    sort_grab: POINT,
    /// When the widgets' slides last moved on: they ease by the clock, not by the frame.
    slid: Instant,
    /// The widget held last within the window: drawn over the others it passes.
    front: Option<String>,
    /// 1 with the card that has a back of its own on top, 0 below (between while they change places; negative: not
    /// known yet). The one on top has the grip.
    card_top: f32,
    /// How much wider the plate still is than what it holds: it closes up after one was taken out.
    extra: f32,
    /// The window this one was just pulled out of: no wall and nothing to join until well away.
    torn: Option<isize>,
    /// The order it was last drawn in, and how far each widget still is from its new place.
    drawn: Vec<String>,
    slide: HashMap<String, (f32, f32)>,
    /// When its width changes: which side stays (0 left, 1 middle, 2 right) and that line's x on
    /// the screen (twice the middle's, for 1).
    anchor: Option<(i32, i32)>,
    /// How much of the grip is out: it slides away when the window is locked.
    grip: f32,
    /// How much of the window is shown: it fades away under something full screen and when
    /// its widgets are switched off.
    fade: f32,
    /// Twice the middle of the picture on the screen: held while the grip slides.
    centre: Option<(i32, i32, bool)>,
    /// While the grip slides: the window's right edge, which stays (the widgets themselves do not move).
    right: Option<i32>,
    size: (i32, i32),
    /// Since when it wobbles from snapping, and whether it snapped sideways.
    jelly: Option<(Instant, bool)>,
    /// The spring it follows its place on: speed, and when it last moved on.
    speed: (f32, f32),
    moved: Instant,
    /// How far the light of two that are about to join is out, 0..1.
    glow: f32,
    /// Counts up with every window opened or let go: of two that lie on each other the later one gives way.
    placed: u64,
    /// The place, size and number of widgets its copies on the other monitors were last placed by.
    told: (POINT, (i32, i32), usize),
    /// What the add-ons that draw in it said of their looks (`looks`), the last picture, and the one
    /// being changed from.
    look: u64,
    last: Option<(Vec<u32>, i32, i32)>,
    morph: Option<(Instant, Vec<u32>, i32, i32, Option<(f32, f32)>)>,
    at: POINT,
    hwnd: isize,
    anim: Option<Anim>,
    /// Following the mouse: where it is held, and whether a button holds it (else a click drops it).
    drag: Option<(POINT, bool)>,
    /// A copy of a widget that is on the taskbar or loose elsewhere: a widget of its own that goes
    /// away when removed and never takes the original's place.
    copy: bool,
    /// A copy that BatteryHub keeps on another monitor, for a widget shown on all of them (the
    /// widget's window and the monitor's number): never saved.
    auto: Option<(isize, usize)>,
    /// Where on the screen the widget was before it was pulled off the taskbar: it returns there.
    origin: Option<POINT>,
}

impl Float {
    fn new(keys: Vec<String>, at: POINT) -> Self {
        Float { keys, parts: Vec::new(), locked: false, vis: (at.x as f32, at.y as f32), lift: 0.0, sorting: None, sort_grab: POINT::default(), slid: Instant::now(), front: None, card_top: -1.0, extra: 0.0, torn: None, drawn: Vec::new(), slide: HashMap::new(), anchor: None, grip: 1.0, fade: 1.0, centre: None, right: None, jelly: None, size: (0, 0), speed: (0.0, 0.0), moved: Instant::now(), glow: 0.0, placed: next_place_number(), told: Default::default(), look: 0, last: None, morph: None, at, hwnd: 0, anim: None, drag: None, copy: false, auto: None, origin: None }
    }
}

fn next_place_number() -> u64 {
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

thread_local! {
    static FLOATS: RefCell<Option<Vec<Float>>> = const { RefCell::new(None) };
}

/// Never called with a Win32 call inside `f`: those can run the window procedure again.
fn floats<R>(f: impl FnOnce(&mut Vec<Float>) -> R) -> R {
    FLOATS.with(|all| {
        let mut all = all.borrow_mut();
        let all = all.get_or_insert_with(load);
        let out = f(all);
        ANY.store(!all.is_empty(), std::sync::atomic::Ordering::Relaxed);
        out
    })
}

/// The windows off the taskbar: each add-on keeps those of its widgets (`floats` in its file),
/// BatteryHub the rest. One BatteryHub still has from before is taken when the add-on has none.
/// Some widget of BatteryHub's own is off the taskbar, or (`all`) any is.
pub(super) fn some_out(all: bool) -> bool {
    floats(|l| l.iter().any(|f| !f.copy && f.keys.iter().any(|k| all || sections::owner_of(k).is_none())))
}

fn load() -> Vec<Float> {
    let mut all: Vec<Float> = batteryhub::addons::ids().iter().flat_map(|id| parse(&batteryhub::addons::store::text(id, FLOATS_KEY))).collect();
    for f in parse(&batteryhub::util::reg_get_string(SETTINGS_KEY, VALUE).unwrap_or_default()) {
        if !all.iter().any(|a| a.keys.iter().any(|k| f.keys.contains(k))) {
            all.push(f);
        }
    }
    all
}

const FLOATS_KEY: &str = "floats";

/// Who keeps a window off the taskbar: the add-on of its first widget, or BatteryHub (None).
fn keeper(f: &Float) -> Option<String> {
    f.keys.first().and_then(|k| batteryhub::addons::store::owner_of(k))
}

fn parse(saved: &str) -> Vec<Float> {
    let one = |part: &str| {
        let (keys, at) = part.rsplit_once('=')?;
        let mut at = at.split(',');
        let (x, y) = (at.next()?.parse().ok()?, at.next()?.parse().ok()?);
        let mut f = Float::new(keys.split('\u{1f}').filter(|k| !k.is_empty()).map(str::to_owned).collect(), POINT { x, y });
        for flag in at {
            match flag {
                // Its grip is in already: sliding in, it would move the widget a little each start.
                "locked" => (f.locked, f.grip) = (true, 0.0),
                "copy" => f.copy = true,
                _ => {}
            }
        }
        f.fade = 0.0;
        Some(f)
    };
    // A window with nothing in it (left by an older version) is not brought back.
    saved.split(';').filter_map(one).filter(|f| !f.keys.is_empty()).collect()
}

fn written(list: &[Float]) -> String {
    let one = |f: &Float| format!("{}={},{}{}", f.keys.join("\u{1f}"), f.at.x, f.at.y, if f.locked { ",locked" } else { "" }) + if f.copy { ",copy" } else { "" };
    list.iter().filter(|f| f.auto.is_none()).map(one).collect::<Vec<_>>().join(";")
}

fn save() {
    // A window with nothing left in it is not kept (nor written down as an empty name).
    let empty: Vec<isize> = floats(|l| {
        let gone = l.iter().filter(|f| f.keys.is_empty()).map(|f| f.hwnd).collect();
        l.retain(|f| !f.keys.is_empty());
        gone
    });
    for h in empty.into_iter().filter(|&h| h != 0) {
        unsafe {
            let _ = DestroyWindow(HWND(h as *mut _));
        }
    }
    // The tests' windows are not the user's.
    if cfg!(test) {
        return;
    }
    // Each add-on is asked to keep its own; what it cannot take (it is off) stays with BatteryHub.
    let (mut own, theirs) = floats(|l| {
        let ids = batteryhub::addons::ids();
        let of = |id: Option<&str>| -> Vec<String> { l.iter().filter(|f| keeper(f).filter(|k| ids.contains(k)).as_deref() == id).map(|f| written(std::slice::from_ref(f))).collect() };
        (of(None), ids.iter().map(|id| (id.clone(), of(Some(id)))).collect::<Vec<_>>())
    });
    for (id, list) in theirs {
        if !batteryhub::addons::store::set(&id, FLOATS_KEY, &list.join(";")) {
            own.extend(list);
        }
    }
    let text = own.join(";");
    batteryhub::applog::info("widgets", &format!("layout of the widgets off the taskbar kept by BatteryHub: {}", if text.is_empty() { "none" } else { &text }));
    batteryhub::util::reg_set_string(SETTINGS_KEY, VALUE, &text);
    batteryhub::dashboard::preferences::changed();
}

/// The name a widget of the main taskbar is remembered by.
fn key_of(a: &App, strip: HWND) -> Option<&'static str> {
    if strip.0.is_null() {
        return None;
    }
    if strip == a.strip {
        return Some("devices");
    }
    if let Some(device) = a.device_strips.get(&(strip.0 as isize)).filter(|_| a.sensor_strips.contains(&(a.taskbar, strip))) {
        return Some(drawn::interned(&format!("dev:{device}")));
    }
    a.sensor_kinds.get(&(strip.0 as isize)).filter(|_| a.sensor_strips.contains(&(a.taskbar, strip))).copied()
}

fn strip_of(a: &App, key: &str) -> Option<HWND> {
    std::iter::once(a.strip).chain(a.sensor_strips.iter().map(|m| m.1)).find(|&h| key_of(a, h) == Some(key))
}

/// `strip` takes no place on its taskbar and is not shown there: it is pulled off the taskbar, or
/// switched off in the dashboard.
pub(super) fn is_out(a: &App, strip: HWND) -> bool {
    // By name: a widget pulled off is gone from every monitor's taskbar, not just the main one.
    name_of(a, strip).is_some_and(|k| floats(|l| l.iter().any(|f| !f.copy && f.keys.iter().any(|x| x == k)))) || switched_off(a, strip) || emptied(a, strip)
}

/// The devices' widget with each of its devices elsewhere (their own widgets, off the taskbar):
/// nothing is left in it, so it is not left behind as an empty picture.
fn emptied(a: &App, strip: HWND) -> bool {
    if strip != a.strip || !a.split_devices || a.vertical {
        return false;
    }
    // Its own device has just gone: not before it has popped out.
    if a.home_leaving() {
        return false;
    }
    let (shown, off) = (a.visible(), a.split_off());
    !shown.is_empty() && shown.iter().all(|d| off.contains(&d.key))
}

/// The way out of `q` for the widget at `r`: the smallest move (right, left, down, up) that frees it.
fn way_out(r: RECT, q: RECT) -> Option<(i32, i32)> {
    if r.left >= q.right || r.right <= q.left || r.top >= q.bottom || r.bottom <= q.top {
        return None;
    }
    [(q.right - r.left, 0), (q.left - r.right, 0), (0, q.bottom - r.top), (0, q.top - r.bottom)].into_iter().min_by_key(|d| d.0.abs() + d.1.abs())
}

/// Two widgets never lie on each other: one that is not held and finds another on it steps aside
/// (a copy, a widget that grew, one dropped on another): the one that was put there last. What
/// stood there before stays where it is, and `clones` places its own.
fn separate(h: isize) {
    floats(|l| {
        let Some(mine) = l.iter().find(|f| f.hwnd == h && f.auto.is_none()).map(|f| f.placed) else { return };
        let others: Vec<RECT> = l
            .iter()
            // The one in the hand is not stepped away from: it may be on its way to join this one.
            .filter(|o| o.placed < mine && o.auto.is_none() && o.hwnd != 0 && o.size.0 > 0 && o.drag.is_none() && !matches!(o.anim, Some(Anim::Home(..))) && unsafe { IsWindowVisible(HWND(o.hwnd as *mut _)).as_bool() })
            .map(|o| RECT { left: o.at.x - APART, top: o.at.y - APART, right: o.at.x + o.size.0 + APART, bottom: o.at.y + o.size.1 + APART })
            .collect();
        // While one is in the hand the others stand still: it is placed against them.
        if l.iter().any(|f| f.drag.is_some()) {
            return;
        }
        let Some(me) = l.iter_mut().find(|f| f.hwnd == h) else { return };
        if me.drag.is_some() || me.size.0 == 0 || matches!(me.anim, Some(Anim::Home(..))) {
            return;
        }
        let mut at = me.at;
        for q in others {
            let r = RECT { left: at.x, top: at.y, right: at.x + me.size.0, bottom: at.y + me.size.1 };
            if let Some((dx, dy)) = way_out(r, q) {
                (at.x, at.y) = (at.x + dx, at.y + dy);
            }
        }
        let m = monitor_rect(at);
        at.x = at.x.clamp(m.left, (m.right - me.size.0).max(m.left));
        at.y = at.y.clamp(m.top, (m.bottom - me.size.1).max(m.top));
        me.at = at;
    });
}

/// What the widget in `strip` is called, on whichever taskbar.
pub(super) fn name_of(a: &App, strip: HWND) -> Option<&'static str> {
    if strip.0.is_null() {
        return None;
    }
    if let Some(device) = a.device_strips.get(&(strip.0 as isize)) {
        return Some(drawn::interned(&format!("dev:{device}")));
    }
    if strip == a.strip || a.mirrors.iter().chain(&a.parked).any(|m| m.1 == strip) {
        return Some("devices");
    }
    a.sensor_kinds.get(&(strip.0 as isize)).copied()
}

thread_local! {
    static OFF: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

pub(super) fn off() -> Vec<String> {
    use batteryhub::dashboard::widget_overview::OFF_VALUE;
    OFF.with(|o| o.borrow_mut().get_or_insert_with(|| batteryhub::util::reg_get_string(SETTINGS_KEY, OFF_VALUE).unwrap_or_default().split(';').filter(|e| !e.is_empty()).map(str::to_owned).collect()).clone())
}

fn set_off(list: Vec<String>) {
    batteryhub::util::reg_set_string(SETTINGS_KEY, batteryhub::dashboard::widget_overview::OFF_VALUE, &list.join(";"));
    OFF.with(|o| *o.borrow_mut() = Some(list));
}

/// The monitor of the taskbar `bar`, as the dashboard names it: its top left corner.
fn monitor_of(bar: HWND) -> String {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = unsafe { GetMonitorInfoW(MonitorFromWindow(bar, MONITOR_DEFAULTTONEAREST), &mut info) };
    format!("{},{}", info.rcMonitor.left, info.rcMonitor.top)
}

/// Switched off in the dashboard: the widget is not on the bar, whatever its sensors say.
pub(super) fn switched_off(a: &App, strip: HWND) -> bool {
    let list = off();
    if list.is_empty() {
        return false;
    }
    let Some(key) = name_of(a, strip) else { return false };
    let here = monitor_of(a.bar_of(strip));
    list.iter().filter_map(|e| e.split_once('@')).any(|(k, at)| k == key && (at == "*" || at == here))
}

/// What of `keys` is switched on for the monitor that the window at `at` is mostly on.
fn on_here(a: &App, keys: &[String], at: POINT, size: (i32, i32)) -> Vec<String> {
    let list = off();
    let m = monitor_rect(POINT { x: at.x + size.0 / 2, y: at.y + size.1 / 2 });
    let here = format!("{},{}", m.left, m.top);
    let bar = std::iter::once(a.taskbar).chain(a.mirrors.iter().map(|m| m.0)).find(|&b| monitor_of(b) == here).unwrap_or(a.taskbar);
    let shown = |key: &&String| match key.strip_prefix("dev:") {
        Some(device) => !a.look_for_bar(bar).hidden.contains(device),
        None => !list.iter().filter_map(|e| e.split_once('@')).any(|(k, at)| k == *key && (at == "*" || at == here)),
    };
    keys.iter().filter(shown).cloned().collect()
}

/// `key` is switched off on each of `monitors`: that is off, everywhere.
fn off_on_all(list: &[String], key: &str, monitors: &[String]) -> bool {
    list.contains(&format!("{key}@*")) || monitors.iter().all(|m| list.contains(&format!("{key}@{m}")))
}

/// The switched-off list after `key` is shown or hidden in `scope` ("*" or one of `monitors`).
fn switched(mut list: Vec<String>, key: &str, scope: &str, show: bool, monitors: &[String]) -> Vec<String> {
    let all = format!("{key}@*");
    if scope == "*" {
        list.retain(|e| e.split_once('@').is_none_or(|(k, _)| k != key));
        if !show {
            list.push(all);
        }
    } else if show {
        if list.contains(&all) {
            list.retain(|e| *e != all);
            list.extend(monitors.iter().filter(|m| *m != scope).map(|m| format!("{key}@{m}")));
        }
        list.retain(|e| *e != format!("{key}@{scope}"));
    } else if !list.contains(&all) && !list.contains(&format!("{key}@{scope}")) {
        list.push(format!("{key}@{scope}"));
    }
    list
}

/// What the dashboard's "My taskbar" page asks for: "show|key|scope|0/1", "side|key|scope|side"
/// or "preset|number".
pub(super) fn command(a: &mut App, text: &str) {
    let parts: Vec<&str> = text.split('|').collect();
    let strips = |a: &App| -> Vec<HWND> { std::iter::once(a.strip).chain(a.mirrors.iter().map(|m| m.1)).chain(a.sensor_strips.iter().map(|m| m.1)).collect() };
    let mut sides: Vec<(HWND, u32)> = Vec::new();
    match parts.as_slice() {
        ["show", key, scope, show] => {
            let show = *show == "1";
            if show {
                drawn::turned_on((*key).to_owned());
            }
            if let Some(device) = key.strip_prefix("dev:").map(str::to_owned).or_else(|| batteryhub::dashboard::widget_overview::device_of(key)) {
                // A device of the devices' widget: shown or hidden like one, in the look of each taskbar.
                let mut on = vec![a.strip];
                if !a.mirroring {
                    on.extend(a.mirrors.iter().map(|m| m.1));
                    on.retain(|&h| *scope == "*" || monitor_of(a.bar_of(h)) == *scope);
                }
                for strip in on {
                    a.set_look(strip, Some(&device), |l| {
                        if show { l.hidden.remove(&device) } else { l.hidden.insert(device.clone()) };
                    });
                }
                a.sync_sensor_strips();
                return;
            }
            let monitors: Vec<String> = std::iter::once(a.taskbar).chain(a.mirrors.iter().map(|m| m.0)).map(monitor_of).collect();
            let mut list = off();
            match drawn::switch_of(key) {
                // Everywhere: the add-on itself knows, and reads nothing for a widget nobody sees.
                Some((id, setting)) if *scope == "*" => {
                    batteryhub::addons::store::set(id, &setting, if show { "1" } else { "0" });
                    list = switched(list, key, scope, true, &monitors);
                }
                // Here only, and it was nowhere.
                Some((id, setting)) if show && !batteryhub::addons::store::flag(id, &setting, false) => {
                    batteryhub::addons::store::set(id, &setting, "1");
                    list = switched(switched(list, key, "*", false, &monitors), key, scope, true, &monitors);
                }
                own => {
                    list = switched(list, key, scope, show, &monitors);
                    // The last monitor it was on: the add-on need not read for it any more.
                    if let Some((id, setting)) = own
                        && off_on_all(&list, key, &monitors)
                    {
                        batteryhub::addons::store::set(id, &setting, "0");
                        list = switched(list, key, "*", true, &monitors);
                    }
                }
            }
            set_off(list);
            drawn::look_at_switches();
        }
        ["move", key, scope, step] => {
            let Ok(step) = step.parse::<isize>() else { return };
            let mut bars: Vec<HWND> = std::iter::once(a.taskbar).chain(a.mirrors.iter().filter(|_| !a.mirroring || *scope != "*").map(|m| m.0)).collect();
            bars.retain(|&b| *scope == "*" || monitor_of(b) == *scope);
            if bars.is_empty() {
                bars.push(a.taskbar);
            }
            for bar in bars {
                move_on(a, bar, key, To::Step(step));
            }
        }
        ["drop", key, x, y] => {
            let (Ok(x), Ok(y)) = (x.parse::<i32>(), y.parse::<i32>()) else { return };
            let bar = strips(a).into_iter().filter(|&h| name_of(a, h) == Some(*key)).map(|h| a.bar_of(h)).find(|&b| {
                let mut r = RECT::default();
                unsafe { GetWindowRect(b, &mut r).is_ok() && x >= r.left && x < r.right && y >= r.top && y < r.bottom }
            });
            let Some(bar) = bar else { return };
            move_on(a, bar, key, To::At(x));
        }
        ["pop", key, x, y] => {
            // Clicked in the dashboard's picture: the widget at that spot shows itself.
            let (Ok(x), Ok(y)) = (x.parse::<i32>(), y.parse::<i32>()) else { return };
            let at = POINT { x, y };
            let loose = floats(|l| {
                let f = l.iter_mut().find(|f| f.hwnd != 0 && f.keys.join("+") == *key)?;
                f.anim = Some(Anim::Out(Instant::now()));
                Some(f.hwnd)
            });
            if let Some(h) = loose {
                unsafe {
                    SetTimer(Some(HWND(h as *mut _)), 1, 15, None);
                }
            } else if let Some(strip) = strips(a).into_iter().find(|&h| {
                let mut r = RECT::default();
                name_of(a, h) == Some(*key) && unsafe { IsWindowVisible(h).as_bool() && GetWindowRect(h, &mut r).is_ok() && PtInRect(&r, at).as_bool() }
            }) {
                a.mirror_in.retain(|m| m.0 != strip);
                a.start_pop(strip, false);
            }
            return;
        }
        ["preset", n] => {
            let pick = |key: &str| match (*n, key) {
                ("1", _) => SIDE_LEFT,
                ("2", k) if k == "devices" || drawn::draws(k) => SIDE_RIGHT,
                ("2", _) => SIDE_LEFT,
                ("3", "devices") => SIDE_ICONS,
                ("3", _) => SIDE_BEFORE,
                _ => SIDE_RIGHT,
            };
            sides = strips(a).into_iter().filter_map(|h| Some((h, pick(name_of(a, h)?)))).collect();
            floats(|l| l.iter_mut().for_each(|f| f.keys.clear()));
            send_home(&[]);
        }
        _ => return,
    }
    let hides = matches!(parts.as_slice(), ["show", .., "0"]);
    let apply = move |a: &mut App| {
        for (strip, side) in sides {
            a.note_layout(strip, true, |l| (l.side, l.offset, l.dock) = (side, 0, 0));
        }
        a.last_place = Default::default();
        a.reordered = true;
        a.sync_sensor_strips();
        a.paint();
        a.paint_sensors();
        a.place();
        a.sync_mirrors();
        a.place_sensors();
    };
    if hides {
        a.keeping_rows(apply);
    } else {
        apply(a);
    }
}

/// Where the dashboard wants a widget: a place further along, or around this screen x.
enum To {
    Step(isize),
    At(i32),
}

/// Where the left edge of a widget at `me` (left, width) is asked to go to get past `n`.
fn step_past(me: (i32, i32), n: (i32, i32), step: isize, snap: i32) -> i32 {
    match (step < 0, if step < 0 { me.0 - n.0 - n.1 } else { n.0 - me.0 - me.1 } <= snap) {
        (true, true) => n.0,
        (true, false) => n.0 - me.1,
        (false, true) => n.0 + n.1 - me.1,
        (false, false) => n.0 + n.1,
    }
}

/// Where an arrow takes the widget at `me`: past its neighbour, or first to a free end of the
/// taskbar or a side of the icons when one comes before that. None: it is as far as it goes.
fn next_place(me: (i32, i32), others: &[(i32, i32)], icons: &[(i32, i32)], end: i32, step: isize, snap: i32, gap: i32) -> Option<i32> {
    let (x, w) = me;
    let ahead = |l: i32| if step < 0 { x - l } else { l - x };
    // The ends of the taskbar keep a small gap: a widget does not touch them.
    let mut stops = vec![gap, end - w - gap];
    for b in icons {
        stops.extend([b.0 - w, b.0 + b.1]);
    }
    stops.retain(|&l| l >= gap && l <= end - w - gap && ahead(l) > snap && !others.iter().chain(icons).any(|o| l < o.0 + o.1 && l + w > o.0));
    let stop = stops.into_iter().min_by_key(|&l| ahead(l));
    let next = others.iter().filter(|o| (o.0 < x) == (step < 0)).min_by_key(|o| (o.0 - x).abs()).map(|&o| step_past(me, o, step, snap));
    match (next, stop) {
        (Some(n), Some(p)) => Some(if ahead(p) < ahead(n) { p } else { n }),
        (n, p) => n.or(p),
    }
}

/// Moves the widget `key` on the taskbar `bar` by the same rules as dragging it there with the
/// mouse (`arrange`), and saves where everything stands then.
fn move_on(a: &mut App, bar: HWND, key: &str, to: To) {
    if a.moving.is_some() {
        return;
    }
    let row: Vec<(HWND, i32, i32)> = a.widgets_on(bar).into_iter().filter(|m| !is_out(a, m.0)).collect();
    let Some(from) = row.iter().position(|r| name_of(a, r.0) == Some(key)) else { return };
    let (strip, x, w) = row[from];
    let s = a.view(strip).map_or(1.0, |v| v.scale);
    let snap = (SNAP * s) as i32;
    let (br, right) = a.bar_span(bar);
    let mut end = POINT { x: right, y: br.top };
    to_bar(bar, &mut end);
    let at = match to {
        To::Step(step) => {
            let step = if mirrored(bar) { -step } else { step };
            let spans: Vec<(i32, i32)> = row.iter().filter(|r| r.0 != strip).map(|r| (r.1, r.2)).collect();
            let Some(to) = next_place((x, w), &spans, &a.icon_spans(bar, br), end.x, step, snap, (END_GAP * s) as i32) else { return };
            to
        }
        To::At(screen) => {
            let mut p = point_on(bar, POINT { x: screen, y: br.top });
            to_bar(bar, &mut p);
            p.x - w / 2
        }
    };
    let others: Vec<(HWND, i32, i32)> = row.iter().filter(|r| r.0 != strip).copied().collect();
    let spans: Vec<(i32, i32)> = others.iter().map(|o| (o.1, o.2)).collect();
    let (slot, spots) = arrange(at.clamp((END_GAP * s) as i32, (end.x - w - (END_GAP * s) as i32).max(0)), w, &[(x, w)], &spans, &with_ends(a.icon_spans(bar, br), end.x, (END_GAP * s) as i32), end.x, snap, None);
    // All of them stay where this puts them: one placed by itself would move for the others.
    // The others stay where they are unless the widget lands on them: an arrow moves one widget,
    // not the whole row to the other end of the taskbar.
    let all: Vec<(HWND, i32, i32)> = std::iter::once((strip, slot, w))
        .chain(others.iter().zip(spots).map(|(o, x)| (o.0, if o.1 < slot + w && o.1 + o.2 > slot { x } else { o.1 }, o.2)))
        .collect();
    let saved = a.free_xs(bar, &all);
    for ((h, ..), (free_x, dock)) in all.into_iter().zip(saved) {
        a.note_layout(h, true, |l| (l.side, l.free_x, l.offset, l.dock) = (SIDE_FREE, free_x, 0, dock));
    }
}

/// Takes `keys` out of their loose windows without a flight, and drops windows left empty.
fn send_home(keys: &[&str]) {
    let gone: Vec<isize> = floats(|l| {
        for f in l.iter_mut() {
            f.keys.retain(|k| !keys.contains(&k.as_str()) && !(keys.contains(&"devices") && k.starts_with("dev:")));
        }
        let gone = l.iter().filter(|f| f.keys.is_empty()).map(|f| f.hwnd).collect();
        l.retain(|f| !f.keys.is_empty());
        gone
    });
    for h in gone.into_iter().filter(|&h| h != 0) {
        unsafe {
            let _ = DestroyWindow(HWND(h as *mut _));
        }
    }
    save();
}

/// Names the widgets' windows, for the dashboard's picture of where they are.
fn label(a: &App) {
    thread_local! {
        static SAID: RefCell<HashMap<isize, String>> = RefCell::new(HashMap::new());
    }
    let mut names: Vec<(isize, String)> = std::iter::once(a.strip)
        .chain(a.mirrors.iter().map(|m| m.1))
        .chain(a.sensor_strips.iter().map(|m| m.1))
        .filter_map(|h| Some((h.0 as isize, name_of(a, h)?.to_owned())))
        .collect();
    names.extend(floats(|l| l.iter().filter(|f| f.hwnd != 0).map(|f| (f.hwnd, f.keys.join("+"))).collect::<Vec<_>>()));
    for (h, name) in names {
        if SAID.with(|s| s.borrow_mut().insert(h, name.clone())).as_ref() != Some(&name) {
            let text = windows::core::HSTRING::from(format!("{}{name}", batteryhub::dashboard::widget_overview::LABEL));
            unsafe {
                let _ = SetWindowTextW(HWND(h as *mut _), &text);
            }
        }
    }
}

/// A widget just switched on that finds no room on the taskbar comes out of it, into a window of its
/// own over the place it wanted (`left`, in `bar`). False when it was not just switched on.
pub(super) fn jump_out(a: &mut App, bar: HWND, strip: HWND, left: i32) -> bool {
    let Some(key) = key_of(a, strip).filter(|k| bar == a.taskbar && drawn::take_turned_on(k)) else { return false };
    let Some((size, s)) = a.view(strip).filter(|v| v.size.cx > 1 && !v.vertical).map(|v| (v.size, v.scale)) else { return false };
    let mut br = RECT::default();
    if unsafe { GetWindowRect(bar, &mut br) }.is_err() {
        return false;
    }
    let from = POINT { x: on_screen(bar, left, 0, size.cx).x.min(br.right - size.cx).max(br.left), y: br.top };
    let area = work_area(from);
    let gap = (16.0 * s) as i32;
    let above = br.top > area.top;
    let to = POINT { x: from.x.min(area.right - size.cx - gap).max(area.left + gap), y: if above { br.top - size.cy - gap } else { br.bottom + gap } };
    let others: Vec<RECT> = floats(|l| l.iter().filter(|f| f.size.0 > 0).map(|f| RECT { left: f.at.x, top: f.at.y, right: f.at.x + f.size.0, bottom: f.at.y + f.size.1 }).collect());
    let to = keep_apart(to, (size.cx, size.cy), &others);
    floats(|l| {
        let mut f = Float::new(vec![key.to_owned()], to);
        // It starts in the taskbar: its spring takes it to its place.
        (f.vis, f.anim, f.origin) = ((from.x as f32, from.y as f32), Some(Anim::Out(Instant::now())), Some(from));
        l.push(f);
    });
    a.fell_right.borrow_mut().remove(&(strip.0 as isize));
    save();
    sync(a);
    true
}

/// The devices that are off the taskbar on their own.
pub(super) fn out_devices() -> Vec<String> {
    floats(|l| l.iter().flat_map(|f| f.keys.iter().filter_map(|k| k.strip_prefix("dev:").map(str::to_owned))).collect())
}

/// A widget switched off on every monitor one by one, before that counted as off: its add-on's
/// switch goes off, so that switching it on starts it (and asks what it has to ask).
pub(super) fn settle_off(a: &App) {
    let mut list = off();
    if list.is_empty() {
        return;
    }
    let monitors: Vec<String> = std::iter::once(a.taskbar).chain(a.mirrors.iter().map(|m| m.0)).map(monitor_of).collect();
    // With one monitor connected the list may speak of another that is away.
    if monitors.len() < 2 {
        return;
    }
    let keys: Vec<String> = list.iter().filter_map(|e| Some(e.split_once('@')?.0.to_owned())).collect();
    for key in keys {
        if off_on_all(&list, &key, &monitors)
            && let Some((id, setting)) = drawn::switch_of(&key)
            && batteryhub::addons::store::set(id, &setting, "0")
        {
            list = switched(list, &key, "*", true, &monitors);
        }
    }
    if list != off() {
        set_off(list);
        drawn::look_at_switches();
    }
}

/// Opens the windows of the widgets that are off the taskbar (at start, after sign-in, split apart).
pub(super) fn sync(a: &App) {
    clones(a);
    label(a);
    while floats(|l| l.iter().any(|f| f.hwnd == 0)) {
        let Some(hwnd) = create() else { return };
        floats(|l| {
            if let Some(f) = l.iter_mut().find(|f| f.hwnd == 0) {
                f.hwnd = hwnd.0 as isize;
            }
        });
        unsafe {
            SetTimer(Some(hwnd), 1, 15, None);
        }
    }
}

/// Where a window of `size` goes in `to` for one of `was` at `at` in `from`: each way by the room
/// left beside it, so one at an edge or in the middle is there on every monitor, whatever its size.
fn carried_over(at: POINT, was: (i32, i32), from: RECT, to: RECT, size: (i32, i32)) -> POINT {
    let axis = |v: i32, len: i32, from: (i32, i32), to: (i32, i32), own: i32| {
        let room = |r: (i32, i32), len: i32| (r.1 - r.0 - 2 * SNAP_EDGE - len).max(0) as f32;
        let along = ((v - from.0 - SNAP_EDGE) as f32 / room(from, len).max(1.0)).clamp(0.0, 1.0);
        to.0 + SNAP_EDGE + (along * room(to, own)).round() as i32
    };
    POINT { x: axis(at.x, was.0, (from.left, from.right), (to.left, to.right), size.0), y: axis(at.y, was.1, (from.top, from.bottom), (to.top, to.bottom), size.1) }
}

/// The windows of `rects` that stand together, up to TOGETHER apart.
fn together(rects: &[RECT]) -> Vec<Vec<usize>> {
    let near = |a: &RECT, b: &RECT| a.left - b.right <= TOGETHER && b.left - a.right <= TOGETHER && a.top - b.bottom <= TOGETHER && b.top - a.bottom <= TOGETHER;
    let mut out: Vec<Vec<usize>> = Vec::new();
    for (i, r) in rects.iter().enumerate() {
        let mut mine = vec![i];
        out.retain_mut(|set| {
            let joins = set.iter().any(|&k| near(r, &rects[k]));
            if joins {
                mine.append(set);
            }
            !joins
        });
        mine.sort_unstable();
        out.push(mine);
    }
    out.sort_unstable();
    out
}

/// Windows that stand together at `was` in `from` go to `to` as one: arranged as they are, those
/// that are `sizes` there (without the grip) closing up. The block and each one's place in it.
fn as_one(was: &[RECT], sizes: &[(i32, i32)], from: RECT, to: RECT) -> (RECT, Vec<POINT>) {
    let corner = POINT { x: was.iter().map(|r| r.left).min().unwrap_or(0), y: was.iter().map(|r| r.top).min().unwrap_or(0) };
    let far = (was.iter().map(|r| r.right).max().unwrap_or(0) - corner.x, was.iter().map(|r| r.bottom).max().unwrap_or(0) - corner.y);
    let place = |i: usize| {
        let me = was[i];
        let (mut x, mut y) = (me.left - corner.x, me.top - corner.y);
        for (r, size) in was.iter().zip(sizes) {
            if r.right <= me.left && r.top < me.bottom && r.bottom > me.top {
                x -= r.right - r.left - size.0;
            }
            if r.bottom <= me.top && r.left < me.right && r.right > me.left {
                y -= r.bottom - r.top - size.1;
            }
        }
        POINT { x, y }
    };
    let at: Vec<POINT> = (0..was.len()).map(place).collect();
    let size = (at.iter().zip(sizes).map(|(p, s)| p.x + s.0).max().unwrap_or(0), at.iter().zip(sizes).map(|(p, s)| p.y + s.1).max().unwrap_or(0));
    let c = carried_over(corner, far, from, to, size);
    (RECT { left: c.x, top: c.y, right: c.x + size.0, bottom: c.y + size.1 }, at)
}

/// The spot (see `sections::SPOT`) of a widget of `size` at `at`, when it is in one.
fn spot_of(at: POINT, size: (i32, i32), area: RECT) -> Option<usize> {
    let row = if (at.y - area.top - SNAP_EDGE).abs() <= 2 { 0 } else if (area.bottom - SNAP_EDGE - at.y - size.1).abs() <= 2 { 3 } else { return None };
    snapped_zone(at, size, area).map(|z| row + z.0 as usize)
}

fn at_spot(spot: usize, size: (i32, i32), area: RECT) -> POINT {
    let x = [area.left + SNAP_EDGE, (area.left + area.right - size.0) / 2, area.right - SNAP_EDGE - size.0][spot % 3];
    POINT { x, y: if spot < 3 { area.top + SNAP_EDGE } else { area.bottom - SNAP_EDGE - size.1 } }
}

/// The windows with a widget that is `mine`: the user's own, not the copies.
fn windows_of(mine: impl Fn(&str) -> bool) -> Vec<isize> {
    floats(|l| l.iter().filter(|f| f.auto.is_none() && !f.copy && f.hwnd != 0 && f.keys.iter().any(|k| mine(k))).map(|f| f.hwnd).collect())
}

/// The spot of each window with a widget that is `mine`.
pub(super) fn spots_of(mine: impl Fn(&str) -> bool) -> Vec<Option<usize>> {
    let all = windows_of(mine);
    floats(|l| l.iter().filter(|f| all.contains(&f.hwnd)).map(|f| spot_of(f.at, f.size, work_area(f.at))).collect())
}

/// They go to `spot` of the monitor each is on, beside what is there already.
pub(super) fn put_all(spot: usize, mine: impl Fn(&str) -> bool) {
    for h in windows_of(mine) {
        floats(|l| {
            let others: Vec<RECT> = l.iter().filter(|f| f.hwnd != h && f.auto.is_none() && f.size.0 > 0).map(|f| RECT { left: f.at.x - APART, top: f.at.y - APART, right: f.at.x + f.size.0 + APART, bottom: f.at.y + f.size.1 + APART }).collect();
            let Some(f) = l.iter_mut().find(|f| f.hwnd == h && f.size.0 > 0) else { return };
            f.at = keep_apart(at_spot(spot, f.size, work_area(f.at)), f.size, &others);
            (f.centre, f.right, f.anchor, f.placed) = (None, None, None, next_place_number());
        });
        unsafe {
            SetTimer(Some(HWND(h as *mut _)), 1, 15, None);
        }
    }
    save();
}

/// They fly back to the taskbar; what they were joined to stays.
pub(super) fn return_all(mine: impl Fn(&str) -> bool) {
    for h in windows_of(&mine) {
        let hwnd = HWND(h as *mut _);
        let parts = floats(|l| l.iter().find(|f| f.hwnd == h).map(|f| f.parts.clone())).unwrap_or_default();
        if parts.iter().all(|p| mine(&p.0)) {
            pick(hwnd, MENU_HOME);
            continue;
        }
        for (key, r) in parts.into_iter().filter(|p| mine(&p.0)) {
            home_one(hwnd, &key, POINT { x: r.left, y: r.top });
        }
    }
}

/// The loose widgets that are to be on all monitors (`sections::floats_everywhere`, or
/// `devices_everywhere` for what BatteryHub itself shows) have a copy on each other monitor, where
/// the original is in proportion; the copies go when that stops being so. What BatteryHub itself
/// shows goes with the add-on's widget it was joined to.
fn clones(a: &App) {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    let rect_of = |bar: HWND| {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = unsafe { GetMonitorInfoW(MonitorFromWindow(bar, MONITOR_DEFAULTTONEAREST), &mut info) };
        info.rcMonitor
    };
    let monitors: Vec<RECT> = std::iter::once(a.taskbar).chain(a.mirrors.iter().map(|m| m.0)).map(rect_of).collect();
    let everywhere = |keys: &[String]| {
        let owners: Vec<_> = keys.iter().filter_map(|k| sections::owner_of(k)).collect();
        monitors.len() > 1 && if owners.is_empty() { devices_everywhere() } else { owners.iter().all(|id| sections::floats_everywhere(id)) }
    };
    let wanted: Vec<((isize, usize), Vec<String>, POINT, bool)> = floats(|l| {
        let mut out = Vec::new();
        // What the user put on a monitor stays; the copies go round it.
        let around = |at: POINT, size: (i32, i32)| RECT { left: at.x - APART, top: at.y - APART, right: at.x + size.0 + APART, bottom: at.y + size.1 + APART };
        let mut placed: Vec<RECT> = l.iter().filter(|f| f.auto.is_none() && f.size.0 > 0 && f.fade > 0.0).map(|f| around(f.at, f.size)).collect();
        let mine: Vec<&Float> = l.iter().filter(|f| f.auto.is_none() && !f.copy && f.hwnd != 0 && f.size.0 > 0 && everywhere(&f.keys)).collect();
        for (own, m) in monitors.iter().enumerate() {
            // By its middle, so it is on the monitor most of it is on.
            let here: Vec<&Float> = mine
                .iter()
                .copied()
                .filter(|f| {
                    let r = monitor_rect(POINT { x: f.at.x + f.size.0 / 2, y: f.at.y + f.size.1 / 2 });
                    (r.left, r.top) == (m.left, m.top)
                })
                .collect();
            let rects: Vec<RECT> = here.iter().map(|f| RECT { left: f.at.x, top: f.at.y, right: f.at.x + f.size.0, bottom: f.at.y + f.size.1 }).collect();
            let from = work_area(POINT { x: m.left, y: m.top });
            for (i, m) in monitors.iter().enumerate().filter(|(i, _)| *i != own) {
                let to = work_area(POINT { x: m.left, y: m.top });
                let size = |k: usize| l.iter().find(|c| c.auto == Some((here[k].hwnd, i)) && c.size.0 > 0).map_or(here[k].size, |c| c.size);
                for set in together(&rects) {
                    let block = |set: &[usize]| as_one(&set.iter().map(|&k| rects[k]).collect::<Vec<_>>(), &set.iter().map(|&k| size(k)).collect::<Vec<_>>(), from, to);
                    let all = block(&set).0;
                    // Too wide for a smaller monitor as one: each for itself.
                    let fits = all.right - all.left <= to.right - to.left - 2 * SNAP_EDGE && all.bottom - all.top <= to.bottom - to.top - 2 * SNAP_EDGE;
                    for part in if fits { vec![set] } else { set.into_iter().map(|k| vec![k]).collect() } {
                        let (r, places) = block(&part);
                        let wide = (r.right - r.left, r.bottom - r.top);
                        // Closer together on a smaller monitor, still not on each other.
                        let at = keep_apart(POINT { x: r.left, y: r.top }, wide, &placed);
                        for (&k, p) in part.iter().zip(places) {
                            out.push(((here[k].hwnd, i), here[k].keys.clone(), POINT { x: at.x + p.x, y: at.y + p.y }, here[k].locked));
                        }
                        placed.push(around(at, wide));
                    }
                }
            }
        }
        out
    });
    let gone: Vec<isize> = floats(|l| {
        let kept = |f: &Float| f.auto.is_none_or(|k| wanted.iter().any(|w| w.0 == k));
        let gone = l.iter().filter(|f| !kept(f)).map(|f| f.hwnd).collect();
        l.retain(kept);
        gone
    });
    for h in gone.into_iter().filter(|&h| h != 0) {
        unsafe {
            let _ = DestroyWindow(HWND(h as *mut _));
        }
    }
    // With the grip the original has: the same picture serves both, the add-on draws it once.
    for (id, keys, at, locked) in wanted {
        if floats(|l| l.iter_mut().filter(|f| f.auto == Some(id)).map(|f| (f.keys.clone_from(&keys), f.at = at, f.locked = locked)).count()) > 0 {
            continue;
        }
        let Some(new) = create() else { continue };
        floats(|l| {
            let mut c = Float::new(keys, at);
            (c.hwnd, c.copy, c.locked, c.grip, c.auto, c.anim) = (new.0 as isize, true, locked, if locked { 0.0 } else { 1.0 }, Some(id), Some(Anim::Out(Instant::now())));
            l.push(c);
        });
        unsafe {
            let _ = ShowWindow(new, SW_SHOWNOACTIVATE);
            SetTimer(Some(new), 1, 15, None);
        }
    }
}

fn create() -> Option<HWND> {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc_),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let ex = WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        CreateWindowExW(ex, CLASS, w!(""), WS_POPUP, 0, 0, 1, 1, None, None, Some(hinst.into()), None).ok()
    }
}

fn loose(a: &App, pt: POINT, s: f32) -> bool {
    let mut br = RECT::default();
    let _ = unsafe { GetWindowRect(a.taskbar, &mut br) };
    let far = (LOOSE * s) as i32;
    pt.y < br.top - far || pt.y >= br.bottom + far
}

/// A new window for `key`, following the mouse from `pt`: until the button is let go when it was
/// `dragged` there (it may be up by now, after a quick pull), until a click when sent by the menu.
fn take(a: &mut App, hwnd: HWND, key: String, size: SIZE, pt: POINT, dragged: bool) {
    let grab = POINT { x: size.cx / 2, y: size.cy / 2 };
    let at = POINT { x: pt.x - grab.x, y: pt.y - grab.y };
    floats(|l| {
        for f in l.iter_mut().filter(|f| !f.copy) {
            f.keys.retain(|k| *k != key);
        }
        l.retain(|f| !f.keys.is_empty());
        l.push(Float { hwnd: hwnd.0 as isize, anim: Some(Anim::Out(Instant::now())), drag: Some((grab, dragged)), ..Float::new(vec![key], at) });
    });
    save();
    a.last_place = Default::default();
    draw(a, hwnd);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(Some(hwnd), 1, 15, None);
        windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(hwnd);
    }
}

/// Called while `strip` follows the mouse along the taskbar: once the mouse is well off the
/// taskbar, the widget comes loose and goes on following it in its own window. True if it did.
pub(super) fn detach(a: &mut App, strip: HWND, pt: POINT) -> bool {
    let Some(key) = key_of(a, strip) else { return false };
    let Some((size, s)) = a.view(strip).filter(|v| v.size.cx > 1 && !v.vertical).map(|v| (v.size, v.scale)) else { return false };
    if !a.moving_mates.is_empty() || a.bar_of(strip) != a.taskbar || !loose(a, pt, s) {
        return false;
    }
    let Some(hwnd) = create() else { return false };
    let mut from = RECT::default();
    let _ = unsafe { GetWindowRect(strip, &mut from) };
    let before = a.moving_from.clone();
    // The move along the taskbar is called off: everything there goes back to where it was.
    a.drag = None;
    let dragged = a.pull.take().is_some();
    a.drag_moved = true;
    a.end_move(false);
    close_gap(a, strip, &before);
    unsafe {
        let _ = ShowWindow(strip, SW_HIDE);
    }
    take(a, hwnd, key.to_owned(), size, pt, dragged);
    floats(|l| l.iter_mut().filter(|f| f.hwnd == hwnd.0 as isize).for_each(|f| f.origin = Some(POINT { x: from.left, y: from.top })));
    a.place();
    a.place_sensors();
    // What stayed behind on the taskbar is redrawn at once, not at the next hover.
    a.paint_sensors();
    a.sync_sensor_strips();
    draw(a, hwnd);
    true
}

/// A device dragged within its widget: well off the taskbar it comes loose on its own, and the
/// others close up. True while the mouse is off the widget (no reordering then).
pub(super) fn pull_device(a: &mut App, on: HWND) -> bool {
    let Some(key) = a.drag.clone() else { return false };
    let devices = (on == a.strip || a.mirrors.iter().any(|m| m.1 == on)) && !ctrl_down();
    let Some(s) = a.view(on).filter(|v| devices && v.hits.len() > 1).map(|v| v.scale) else { return false };
    if !a.visible().iter().any(|d| d.key == key) {
        return false;
    }
    let (mut pt, mut r) = (POINT::default(), RECT::default());
    if unsafe { GetCursorPos(&mut pt).is_err() || GetWindowRect(on, &mut r).is_err() } {
        return false;
    }
    if !loose(a, pt, s) {
        let off = pt.y < r.top - 16 || pt.y >= r.bottom + 16;
        a.drag_moved |= off;
        return off;
    }
    let Some(hwnd) = create() else { return false };
    let size = device_picture(a, &key).map_or(SIZE { cx: 60, cy: 48 }, |p| SIZE { cx: p.1, cy: p.2 });
    a.drag = None;
    a.drag_moved = true;
    a.hide_tip();
    take(a, hwnd, format!("dev:{key}"), size, pt, true);
    a.reordered = true;
    a.paint();
    a.place();
    true
}

/// Where the neighbours of a widget that left go, so no hole stays: those that touched it from
/// the right move left (near the left end of the taskbar), or those from the left move right
/// (near the clock). `spans` are (left, width) of the others; the answer is (index, new left).
fn closed(spans: &[(i32, i32)], gone: (i32, i32), end: i32, touch: i32) -> Vec<(usize, i32)> {
    let leftwards = gone.0 + gone.1 / 2 < end / 2;
    let mut order: Vec<usize> = (0..spans.len()).filter(|&i| if leftwards { spans[i].0 > gone.0 } else { spans[i].0 < gone.0 }).collect();
    order.sort_by_key(|&i| if leftwards { spans[i].0 } else { -spans[i].0 });
    let mut out: Vec<(usize, i32)> = Vec::new();
    let mut edge = if leftwards { gone.0 + gone.1 } else { gone.0 };
    let mut shift = 0;
    for i in order {
        let (x, w) = spans[i];
        let apart = if leftwards { x - edge } else { edge - (x + w) };
        if apart > touch {
            break;
        }
        if out.is_empty() {
            shift = gone.1 + apart.max(0);
        }
        out.push((i, if leftwards { x - shift } else { x + shift }));
        edge = if leftwards { x + w } else { x };
    }
    out
}

fn close_gap(a: &mut App, strip: HWND, before: &[(HWND, i32, i32, Layout)]) {
    let Some(gone) = before.iter().find(|f| f.0 == strip).map(|f| (f.1, f.2)) else { return };
    let bar = a.bar_of(strip);
    let (br, right) = a.bar_span(bar);
    let mut end = POINT { x: right, y: br.top };
    to_bar(bar, &mut end);
    let others: Vec<&(HWND, i32, i32, Layout)> = before.iter().filter(|f| f.0 != strip && f.3.side == SIDE_FREE).collect();
    let s = a.view(strip).map_or(1.0, |v| v.scale);
    let spans: Vec<(i32, i32)> = others.iter().map(|f| (f.1, f.2)).collect();
    let moved = closed(&spans, gone, end.x, (16.0 * s) as i32);
    let mut spots: Vec<(HWND, i32, i32)> = others.iter().map(|f| (f.0, f.1, f.2)).collect();
    moved.iter().for_each(|&(i, x)| spots[i].1 = x);
    let saved = a.free_xs(bar, &spots);
    for (i, _) in moved {
        a.note_layout(spots[i].0, true, |l| (l.side, l.free_x, l.dock) = (SIDE_FREE, saved[i].0, saved[i].1));
    }
}

/// One device's widget drawn on its own: pixels, width, height.
fn device_picture(a: &mut App, key: &str) -> Option<(Vec<u32>, i32, i32)> {
    let d = a.devices.get(key).map(|t| t.status.clone()).filter(|d| d.connected)?;
    let mut v = View::default();
    let target = a.bar_target(a.taskbar);
    let items = vec![Item { key: d.key.clone(), dev: Some(d), vis: Some(0), f: 1.0, p: 1.0 }];
    a.render(&mut v, items, Target { shift_y: 0.0, vertical: false, ..target }, HWND(usize::MAX as *mut _));
    (v.size.cx > 1 && v.px.len() == (v.size.cx * v.size.cy) as usize).then_some((v.px, v.size.cx, v.size.cy))
}

/// The bare plate a widget `w` wide lies on (`pad` px of it on each side): premultiplied pixels and
/// the whole width.
fn bare_plate(w: i32, h: i32, s: f32, light: bool) -> (Vec<u32>, i32, i32) {
    let pad = (8.0 * s) as i32;
    let pw = w + 2 * pad;
    let r = 12.0 * s;
    let (grey, alpha, edge) = if light { (0xF3u32, 0.94f32, 0xC8u32) } else { (0x20, 0.90, 0x4A) };
    let shade = |c: u32, a: f32| ((255.0 * a).round() as u32) << 24 | (c as f32 * a).round() as u32 * 0x0001_0101;
    let mut out = blank((pw * h) as usize);
    out.fill(shade(grey, alpha));
    // Only the rim is not plain: the corners' rows whole ends, elsewhere two pixels.
    let round = r.ceil() as i32;
    for y in 0..h {
        let corner = y < round || y >= h - round;
        let rim = if y < 2 || y >= h - 2 { pw } else if corner { round } else { 2 };
        for x in (0..rim.min(pw)).chain((pw - rim).max(rim.min(pw))..pw) {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let dx = (r - fx).max(fx - (pw as f32 - r)).max(0.0);
            let dy = (r - fy).max(fy - (h as f32 - r)).max(0.0);
            let inside = if dx == 0.0 || dy == 0.0 { fx.min(pw as f32 - fx).min(fy).min(h as f32 - fy) } else { r - dx.hypot(dy) };
            let a = (inside + 0.5).clamp(0.0, 1.0) * alpha;
            out[(y * pw + x) as usize] = shade(if inside < 1.0 { edge } else { grey }, a);
        }
    }
    (out, pw, pad)
}

fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

/// How the widgets of a window stand while they change places (see the fields of Float).
#[derive(Clone, Default)]
struct Pose {
    front: Option<String>,
    card_top: f32,
    extra: i32,
}

/// `v` (premultiplied) laid over `under`.
fn over(v: u32, under: u32) -> u32 {
    let keep = 255 - (v >> 24);
    if keep == 0 || under == 0 {
        return v;
    }
    (0..4).fold(0, |all, i| all | (((v >> (8 * i)) & 0xFF) + ((under >> (8 * i)) & 0xFF) * keep / 255).min(255) << (8 * i))
}

/// Which of a window's layers `key` is in: one an add-on draws is a layer of its own; all others
/// are side by side on one plate. The layers lie one under the other.
fn layer(key: &str) -> &str {
    if drawn::draws(key) { key } else { "" }
}

/// The layers of `keys`, from the top: in the order of the first widget of each.
fn layers<'a>(keys: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut out = Vec::new();
    for l in keys.map(layer) {
        if !out.contains(&l) {
            out.push(l);
        }
    }
    out
}

/// What the add-ons that draw `keys` say of their looks: a change of it blends the old picture
/// into the new one.
fn looks(keys: &[String]) -> u64 {
    keys.iter().filter(|k| drawn::draws(k)).fold(0, |all, k| all.rotate_left(7) ^ drawn::look(k, drawn::CARD))
}

/// More than one layer: the window keeps its middle when its width changes.
fn stacked(parts: &[(String, RECT)]) -> bool {
    layers(parts.iter().map(|p| p.0.as_str())).len() > 1
}

type Drawn = (Vec<u32>, i32, i32, Vec<(String, RECT)>);

/// The room of the grip left of a widget, `share` of it out.
fn grip_room(s: f32, share: f32) -> i32 {
    ((14.0 * s) as i32 as f32 * share).round() as i32
}

/// The three dots a window is carried by, in the room left of what it holds (`left` px in).
fn grip_dots(px: &mut [u32], w: i32, h: i32, left: i32, s: f32, share: f32, light: bool) {
    let (full, grip) = ((14.0 * s) as i32, grip_room(s, share));
    if grip <= 0 {
        return;
    }
    let d = (2.5 * s).round().max(2.0) as i32;
    let strength = (0x90 as f32 * share) as u32;
    let grey = if light { 0 } else { strength };
    let dot = strength << 24 | grey << 16 | grey << 8 | grey;
    for n in 0..3 {
        let top = h / 2 + (n - 1) * 3 * d - d / 2;
        for y in top..top + d {
            let from = (full - d) / 2 - (full - grip);
            for x in from.max(0)..(from + d).min(w - left) {
                let p = &mut px[(y * w + left + x) as usize];
                *p = over(dot, *p);
            }
        }
    }
}

/// Widgets side by side on one plate, with `share` of the grip out.
fn row_on_plate(row: &mut Vec<(String, Vec<u32>, i32, i32)>, share: f32, s: f32, light: bool, slide: &HashMap<String, (f32, f32)>, pose: &Pose, extra: i32) -> Drawn {
    let aside = |key: &str| slide.get(key).map_or(0, |d| d.0.round() as i32);
    let grip = grip_room(s, share);
    let (w, h) = (grip + row.iter().map(|p| p.2).sum::<i32>() + extra, row.iter().map(|p| p.3).max().unwrap_or((40.0 * s) as i32));
    let (mut px, all, pad) = bare_plate(w, h, s, light);
    let mut x = grip;
    let mut places = Vec::new();
    for (_, _, pw, _) in row.iter() {
        places.push(x);
        x += pw;
    }
    // The one in the hand is drawn over the others, on a plate of its own while it is moved.
    let mut order: Vec<usize> = (0..row.len()).collect();
    order.sort_by_key(|&i| Some(&row[i].0) == pose.front.as_ref());
    for &i in &order {
        let (key, part, pw, ph) = &row[i];
        let at = pad + (places[i] + aside(key)).clamp(0, (w - pw).max(0));
        if row.len() > 1 && Some(key) == pose.front.as_ref() && aside(key) != 0 {
            // As bright as it is far, so it comes and goes softly.
            let k = (aside(key).abs() as f32 / (10.0 * s)).min(1.0);
            let (r, edge) = (9.0 * s, (3.0 * s) as i32);
            let grey = if light { 0xFFu32 } else { 0x36 };
            for y in edge..h - edge {
                for x in 0..*pw {
                    let (dx, dy) = ((r - x as f32 - 0.5).max(x as f32 + 0.5 - (*pw as f32 - r)).max(0.0), (r - (y - edge) as f32 - 0.5).max((y - edge) as f32 + 0.5 - ((h - 2 * edge) as f32 - r)).max(0.0));
                    let cover = (r - dx.hypot(dy) + 0.5).clamp(0.0, 1.0) * k;
                    let ch = (grey as f32 * cover).round() as u32;
                    let p = &mut px[(y * all + at + x) as usize];
                    *p = over(((255.0 * cover).round() as u32) << 24 | ch << 16 | ch << 8 | ch, *p);
                }
            }
        }
        for y in 0..*ph {
            for xx in 0..*pw {
                let v = part[(y * pw + xx) as usize];
                // Alpha 1 and black is a widget's empty pixel.
                if v > 0x0100_0000 {
                    let p = &mut px[((y + (h - ph) / 2) * all + at + xx) as usize];
                    *p = over(v, *p);
                }
            }
        }
    }
    let parts = row.iter().zip(&places).map(|((key, _, pw, _), x)| (key.clone(), RECT { left: x + pad, top: 0, right: x + pad + pw, bottom: h })).collect();
    grip_dots(&mut px, all, h, pad, s, share, light);
    row.drain(..).for_each(|p| give_back(p.1));
    (px, all, h, parts)
}

/// Everything a window shows: each card an add-on draws, and the other widgets (side by side on
/// one plate), one under the other in the order of the widgets. The one on top has the grip to
/// carry the window by. Pixels, width, height, and where each widget is.
fn picture(a: &mut App, keys: &[String], out: f32, slide: &HashMap<String, (f32, f32)>, pose: &Pose) -> Option<Drawn> {
    let s = a.bar_target(a.taskbar).s;
    let mut row: Vec<(String, Vec<u32>, i32, i32)> = Vec::new();
    let switched = self::off();
    let on: Vec<&String> = keys
        .iter()
        .filter(|key| {
            let kind = if key.starts_with("dev:") { "devices" } else { key.as_str() };
            !switched.iter().any(|e| e.split_once('@') == Some((kind, "*")))
        })
        .collect();
    for &key in on.iter().filter(|k| !drawn::draws(k)) {
        let part = match key.strip_prefix("dev:") {
            Some(device) => device_picture(a, device),
            None => strip_of(a, key).and_then(|strip| a.view(strip).filter(|v| v.size.cx > 1 && v.px.len() == (v.size.cx * v.size.cy) as usize).map(|v| (copy_of(&v.px), v.size.cx, v.size.cy))),
        };
        row.extend(part.map(|(px, w, h)| (key.clone(), px, w, h)));
    }
    let cards: Vec<&String> = on.into_iter().filter(|k| drawn::draws(k) && drawn::shown(k)).collect();
    // One grip for a window, on the widget that is on top; it goes over as they change places.
    let with_back = cards.iter().find(|k| drawn::backed(k)).map(|k| k.as_str());
    let alone = row.is_empty() && cards.len() == 1;
    let on_back = if alone { out } else { out * pose.card_top.max(0.0) };
    let mut rest = if with_back.is_some() { out - on_back } else { out };
    let mut pile: Vec<Drawn> = Vec::new();
    for l in layers(keys.iter().map(String::as_str)) {
        if l.is_empty() {
            if !row.is_empty() {
                pile.push(row_on_plate(&mut row, std::mem::take(&mut rest), s, a.light, slide, pose, pose.extra));
            }
            continue;
        }
        if !cards.iter().any(|k| *k == l) {
            continue;
        }
        let share = if with_back == Some(l) { on_back } else { 0.0 };
        let room = grip_room(s, share);
        let Some(p) = drawn::picture(l, batteryhub::addons::draw::Ask { view: drawn::CARD, h: 0, scale: s, light: a.light, room }, &[]) else { continue };
        if p.backed {
            let (mut px, w, h) = (p.px, p.w, p.h);
            grip_dots(&mut px, w, h, 0, s, share, false);
            pile.push((px, w, h, vec![(l.to_owned(), RECT { left: room, top: 0, right: w, bottom: h })]));
        } else {
            pile.push(row_on_plate(&mut vec![(l.to_owned(), p.px, p.w, p.h)], std::mem::take(&mut rest), s, a.light, slide, pose, 0));
        }
    }
    if pile.len() < 2 {
        return pile.pop();
    }
    Some(piled(pile, (6.0 * s) as i32, slide, pose.front.as_deref()))
}

/// The layers one under the other, `gap` px apart, each in the middle.
fn piled(pile: Vec<Drawn>, gap: i32, slide: &HashMap<String, (f32, f32)>, front: Option<&str>) -> Drawn {
    let w = pile.iter().map(|l| l.1).max().unwrap_or(0);
    let h = pile.iter().map(|l| l.2 + gap).sum::<i32>() - gap;
    let mut px = blank((w * h) as usize);
    let mut tops = Vec::new();
    let mut y = 0;
    for (i, layer) in pile.iter().enumerate() {
        tops.push(y);
        y += layer.2;
        // The gap between two is the window's too (alpha 1, unseen): the mouse does not fall
        // through it to what is behind.
        if let Some(next) = pile.get(i + 1) {
            let gw = layer.1.min(next.1);
            for y in y..y + gap {
                px[(y * w + (w - gw) / 2) as usize..][..gw as usize].fill(0x0100_0000);
            }
        }
        y += gap;
    }
    // Each is where its own slide has it: the one in the hand follows the mouse and lies over the
    // others, which go over to their new places by themselves.
    let mut order: Vec<usize> = (0..pile.len()).collect();
    order.sort_by_key(|&i| pile[i].3.iter().any(|p| Some(p.0.as_str()) == front));
    for i in order {
        let (part, pw, ph, parts) = &pile[i];
        let down = parts.iter().filter_map(|p| slide.get(&p.0)).map(|d| d.1.round() as i32).max_by_key(|d| d.abs()).unwrap_or(0);
        let y0 = (tops[i] + down).clamp(0, h - ph);
        for y in 0..*ph {
            let to = &mut px[((y + y0) * w + (w - pw) / 2) as usize..][..*pw as usize];
            for (p, &v) in to.iter_mut().zip(&part[(y * pw) as usize..]) {
                if v != 0 {
                    *p = if *p == 0x0100_0000 { v } else { over(v, *p) };
                }
            }
        }
    }
    let mut parts = Vec::new();
    for ((part, pw, _, its), top) in pile.into_iter().zip(tops) {
        let left = (w - pw) / 2;
        parts.extend(its.into_iter().map(|(key, r)| (key, RECT { left: r.left + left, top: r.top + top, right: r.right + left, bottom: r.bottom + top })));
        give_back(part);
    }
    (px, w, h, parts)
}

/// The picture with room around it, lifted off the screen by `lift`: a little larger, with a shadow.
fn lifted(img: &[u32], w: i32, h: i32, m: i32, lift: f32, s: f32, form: (f32, f32)) -> (Vec<u32>, i32, i32) {
    let (fw, fh) = (w + 2 * m, h + 2 * m);
    let mut out = blank((fw * fh) as usize);
    for y in 0..h {
        out[((y + m) * fw + m) as usize..((y + m) * fw + m + w) as usize].copy_from_slice(&img[(y * w) as usize..((y + 1) * w) as usize]);
    }
    let big = 1.0 + 0.035 * lift;
    if lift >= 0.01 || (form.0 - 1.0).abs() + (form.1 - 1.0).abs() > 0.004 {
        let flat = std::mem::take(&mut out);
        out = pop_pixels_by(&flat, fw as usize, fh as usize, (big * form.0, big * form.1), 0, 1.0);
        give_back(flat);
    }
    if lift < 0.01 {
        return (out, fw, fh);
    }
    let (r, soft, drop) = (14.0 * s, 13.0 * s, 4.0 * s * lift);
    let (hx, hy) = (w as f32 / 2.0, h as f32 / 2.0);
    for y in 0..fh {
        for x in 0..fw {
            let p = &mut out[(y * fw + x) as usize];
            let above = *p >> 24;
            if above == 255 {
                continue;
            }
            let (qx, qy) = ((x as f32 + 0.5 - m as f32 - hx).abs() - hx + r, (y as f32 + 0.5 - m as f32 - hy - drop).abs() - hy + r);
            let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
            let k = (1.0 - dist / soft).clamp(0.0, 1.0);
            let shade = (k * k * 105.0 * lift) as u32 * (255 - above) / 255;
            *p = (*p & 0xFF_FFFF) | (above + shade) << 24;
        }
    }
    (out, fw, fh)
}

/// The devices' widget is one picture on the taskbar. Off it, each device is a part of its own,
/// so one can be pulled away from the others.
fn expand(a: &App, h: isize) {
    if !floats(|l| l.iter().any(|f| f.hwnd == h && f.keys.iter().any(|k| k == "devices"))) {
        return;
    }
    let shown: Vec<String> = a.visible().into_iter().map(|d| d.key).collect();
    if shown.len() < 2 && !a.split_devices {
        return;
    }
    // Those with a widget of their own on the taskbar stay there: only what was in this one comes.
    let out = a.split_off();
    let fresh: Vec<String> = shown.iter().filter(|k| !out.contains(k)).map(|k| format!("dev:{k}")).collect();
    if fresh.is_empty() {
        return;
    }
    let did = floats(|l| {
        let Some(f) = l.iter_mut().find(|f| f.hwnd == h && f.drag.is_none() && f.anim.is_none()) else { return false };
        let Some(i) = f.keys.iter().position(|k| k == "devices") else { return false };
        f.keys.splice(i..=i, fresh);
        !f.keys.is_empty()
    });
    if did {
        save();
    }
}

thread_local! {
    /// When each window was last drawn, and when a slow frame was last written down.
    static FRAMES: RefCell<(HashMap<isize, (Instant, u32)>, Option<Instant>)> = RefCell::new((HashMap::new(), None));
}

/// A frame that took long to draw, or came late while it should run smoothly (another frame
/// every 15 ms), goes to the log with where the time went: at most one line in 5 s.
fn slow_frame(h: isize, keys: &[String], next: u32, picture: std::time::Duration, effects: std::time::Duration, all: std::time::Duration) {
    FRAMES.with_borrow_mut(|(last, said)| {
        let now = Instant::now();
        // Late only when the frame before asked for this one at once: a widget that stood still is not slow.
        let (gap, asked) = last.insert(h, (now, next)).map(|(t, asked)| (now.duration_since(t).as_millis(), asked)).unwrap_or((0, u32::MAX));
        let late = asked <= 15 && gap > 45 && gap < 1000;
        if (all.as_millis() < 12 && !late) || said.is_some_and(|t| t.elapsed().as_secs() < 5) {
            return;
        }
        *said = Some(now);
        batteryhub::applog::warn(
            "widgets",
            &format!("slow frame of {}: {} ms (picture {} ms, effects {} ms, to the screen {} ms), {} ms after the one before", keys.join("+"), all.as_millis(), picture.as_millis(), (effects - picture).as_millis(), (all - effects).as_millis(), gap),
        );
    });
}

/// What the part `key` of a window shows, for its hover card.
fn status_of(a: &App, key: &str) -> Option<DeviceStatus> {
    match key.strip_prefix("dev:") {
        Some(device) => a.devices.get(device).map(|t| t.status.clone()).filter(|d| d.connected),
        None if key == "devices" => a.visible().first().cloned(),
        None if key == addon_host::KEY || drawn::draws(key) => None,
        None => a.sensor_list_of(strip_of(a, key)?).into_iter().next(),
    }
}

thread_local! {
    /// The part of a window the mouse is on, while its card is up.
    static HOVERED: RefCell<Option<(isize, String)>> = const { RefCell::new(None) };
    /// The mouse went down on an add-on's device: a click if it comes up in the same place.
    static PRESSED: std::cell::Cell<Option<(isize, i32, i32)>> = const { std::cell::Cell::new(None) };
}

fn hover_part(hwnd: HWND, pt: POINT) {
    let h = hwnd.0 as isize;
    let part = floats(|l| {
        let f = l.iter().find(|f| f.hwnd == h && f.drag.is_none() && f.sorting.is_none() && f.anim.is_none())?;
        let here = POINT { x: pt.x - f.at.x, y: pt.y - f.at.y };
        f.parts.iter().find(|p| unsafe { PtInRect(&p.1, here) }.as_bool()).map(|p| (p.clone(), f.at))
    });
    let now = part.as_ref().map(|p| (h, p.0.0.clone()));
    addon_host::wheel_for(device_under(h, pt).as_deref(), part.as_ref().and_then(|p| drawn::owner(&p.0.0)));
    if HOVERED.with_borrow(|was| *was == now) {
        return;
    }
    HOVERED.set(now);
    unsafe {
        let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
        let _ = TrackMouseEvent(&mut tme);
    }
    with_app(|a| match part.and_then(|((key, r), at)| Some((status_of(a, &key)?, r, at))) {
        Some((d, r, at)) if settings::card_open(SETTINGS_KEY, &d.key) != settings::CardOpen::Nothing => {
            let mut win = RECT::default();
            let _ = unsafe { GetWindowRect(hwnd, &mut win) };
            let x = at.x - win.left;
            a.tip_for = None; // the taskbar's widget opens its card again when the mouse comes back
            a.show_card_of(d, hwnd, x + r.left, x + r.right);
        }
        _ => a.hide_card(),
    });
}

/// A widget on the taskbar shows the card now: the leave this window still gets must not close it.
pub(super) fn card_taken() {
    HOVERED.set(None);
}

/// The card is about a part of this window, with the mouse on it.
pub(super) fn has_card(window: HWND) -> bool {
    HOVERED.with_borrow(|on| on.as_ref().is_some_and(|o| o.0 == window.0 as isize))
}

fn unhover() {
    addon_host::wheel_target(String::new());
    if HOVERED.take().is_some() {
        with_app(|a| a.hide_card());
    }
}

/// The open card of a part is drawn again, for what has changed under the mouse.
pub(super) fn refresh_hover(a: &mut App) {
    let Some((h, key)) = HOVERED.with_borrow(Clone::clone) else { return };
    let part = floats(|l| l.iter().find(|f| f.hwnd == h).and_then(|f| Some((f.parts.iter().find(|p| p.0 == key)?.1, f.at))));
    if let (Some((r, at)), Some(d)) = (part, status_of(a, &key)) {
        let hwnd = HWND(h as *mut _);
        let mut win = RECT::default();
        let _ = unsafe { GetWindowRect(hwnd, &mut win) };
        a.show_card_of(d, hwnd, at.x - win.left + r.left, at.x - win.left + r.right);
    }
}

fn press_device(h: isize, pt: POINT) {
    PRESSED.set(device_under(h, pt).map(|_| (h, pt.x, pt.y)));
}

/// The key of the add-on's device at `pt` on the widget window `h`, when that is what is there.
fn device_under(h: isize, pt: POINT) -> Option<String> {
    let part = floats(|l| {
        let f = l.iter().find(|f| f.hwnd == h)?;
        let here = POINT { x: pt.x - f.at.x, y: pt.y - f.at.y };
        f.parts.iter().find(|p| unsafe { PtInRect(&p.1, here) }.as_bool()).map(|p| p.0.clone())
    });
    match part.as_deref() {
        Some("devices") => with_app(|a| match a.visible().as_slice() {
            [d] if addon_host::is_device_key(&d.key) => Some(d.key.clone()),
            _ => None,
        })
        .flatten(),
        Some(key) => key.strip_prefix("dev:").filter(|k| addon_host::is_device_key(k)).map(str::to_owned),
        None => None,
    }
}

fn release_device(h: isize, pt: POINT) {
    if let Some((was, x, y)) = PRESSED.take()
        && was == h
        && (pt.x - x).abs() + (pt.y - y).abs() < 6
    {
        if let Some(key) = device_under(h, pt) {
            addon_host::device_click(&key);
        }
    }
}

/// Draws one frame of the window. Returns false once it has flown home.
/// A widget of a window went or came (switched off, nothing to show): what the rest holds on to, as
/// `Float::centre` (its middle, and the edge the card an add-on draws, or the first that stays, is at), and where
/// the old picture and the new one lie in each other (`morphed`). None: the same widgets as before.
fn held_by(before: &[(String, RECT)], now: &[(String, RECT)], at: POINT, size: (i32, i32)) -> Option<((i32, i32, bool), (f32, f32))> {
    let was = |key: &str| before.iter().find(|p| p.0 == key).map(|p| p.1);
    if before.len() == now.len() && now.iter().all(|p| was(&p.0).is_some()) {
        return None;
    }
    let both = |p: &&(String, RECT)| was(&p.0).is_some();
    let stays = now.iter().filter(both).find(|p| drawn::draws(&p.0)).or(now.iter().find(both))?;
    // What was over it went, or something came over it: its lower edge stays.
    let low = was(&stays.0)?.top != stays.1.top;
    Some(((2 * at.x + size.0, if low { at.y + size.1 } else { at.y }, low), (0.5, if low { 1.0 } else { 0.0 })))
}

/// How far a window goes (right, down) after one of its widgets was taken out, so that the rest stays
/// where it was on the screen: the card an add-on draws, or else the first one left.
fn left_by(before: &[(String, RECT)], now: &[(String, RECT)]) -> (i32, i32) {
    let stays = now.iter().find(|p| drawn::draws(&p.0)).or(now.first());
    let was = stays.and_then(|p| before.iter().find(|b| b.0 == p.0));
    stays.zip(was).map_or((0, 0), |(is, was)| (was.1.left - is.1.left, was.1.top - is.1.top))
}

fn draw(a: &mut App, hwnd: HWND) -> bool {
    let h = hwnd.0 as isize;
    let started = Instant::now();
    expand(a, h);
    separate(h);
    let Some((keys, mut anim, out, mut slide, reordered, before, mut pose, dt)) = floats(|l| {
        let f = l.iter_mut().find(|f| f.hwnd == h)?;
        let target = if f.locked { 0.0 } else { 1.0 };
        if f.grip != target && f.centre.is_none() && f.size != (0, 0) && f.drag.is_none() && snapped_zone(f.at, f.size, work_area(f.at)).is_none() {
            // Sideways the right edge stays (the grip is on the left: the widgets themselves do not move); up and down by the edge it is nearer to the screen's.
            let area = work_area(f.at);
            let low = 2 * f.at.y + f.size.1 > area.top + area.bottom;
            f.right = Some(f.at.x + f.size.0);
            f.centre = Some((2 * f.at.x + f.size.0, if low { f.at.y + f.size.1 } else { f.at.y }, low));
        }
        // Everything that eases goes by the clock, at any frame rate.
        let dt = f.slid.elapsed().as_secs_f32().min(0.025) * 1000.0 / 15.0;
        f.slid = Instant::now();
        f.grip += (target - f.grip) * (1.0 - 0.75f32.powf(dt));
        if (target - f.grip).abs() < 0.02 {
            f.grip = target;
        }
        let top = if f.keys.first().is_some_and(|k| drawn::draws(k) && drawn::backed(k)) { 1.0 } else { 0.0 };
        f.card_top = if f.card_top < 0.0 || (top - f.card_top).abs() < 0.02 { top } else { f.card_top + (top - f.card_top) * (1.0 - 0.8f32.powf(dt)) };
        let k = 0.8f32.powf(dt);
        f.extra = if f.extra < 1.0 { 0.0 } else { f.extra * k };
        for d in f.slide.values_mut() {
            *d = (d.0 * k, d.1 * k);
        }
        f.slide.retain(|_, d| d.0.abs() + d.1.abs() >= 1.0);
        // The widget being moved within the window is where the mouse holds it.
        if let Some(key) = &f.sorting
            && let Some((_, r)) = f.parts.iter().find(|p| &p.0 == key)
        {
            let mut c = POINT::default();
            let _ = unsafe { GetCursorPos(&mut c) };
            let d = ((c.x - f.at.x - f.sort_grab.x - r.left) as f32, (c.y - f.at.y - f.sort_grab.y - r.top) as f32);
            f.slide.insert(key.clone(), if d.0.abs() + d.1.abs() < 1.0 { (0.0, 0.0) } else { d });
        }
        // The same widgets in another order, or the same but one taken out: the rest slide.
        let reordered = f.drawn != f.keys && (f.drawn.len() == f.keys.len() && f.drawn.iter().all(|k| f.keys.contains(k)) || f.drawn.len() > f.keys.len() && f.keys.iter().all(|k| f.drawn.contains(k)));
        f.drawn = f.keys.clone();
        Some((f.keys.clone(), f.anim, f.grip, f.slide.clone(), reordered, f.parts.clone(), Pose { front: f.front.clone(), card_top: f.card_top, extra: f.extra.round() as i32 }, dt))
    }) else {
        return false;
    };
    let carried = floats(|l| l.iter().any(|f| f.hwnd == h && f.drag.is_some()));
    let away = !carried && !matches!(anim, Some(Anim::Home(..))) && full_screen_at(hwnd);
    let seen = floats(|l| l.iter().find(|f| f.hwnd == h).map(|f| (f.at, f.size))).map_or_else(|| keys.clone(), |(at, size)| on_here(a, &keys, at, size));
    let mut drawn = picture(a, &seen, out, &slide, &pose);
    let pictured = started.elapsed();
    let gone = drawn.is_none() && !matches!(anim, Some(Anim::Home(..)));
    if gone {
        // Switched off: it leaves with the last picture it had.
        drawn = floats(|l| l.iter().find(|f| f.hwnd == h).and_then(|f| f.last.clone().map(|(px, w, ht)| (px, w, ht, f.parts.clone()))));
    }
    let target = if away || gone { 0.0 } else { 1.0 };
    let fade = floats(|l| {
        let f = l.iter_mut().find(|f| f.hwnd == h)?;
        // Back after it was away (a full screen closed, switched on again): it pops in.
        if f.fade <= 0.0 && target > 0.0 && f.anim.is_none() {
            f.fade = 1.0;
            f.anim = Some(Anim::Out(Instant::now()));
            anim = f.anim;
        }
        // Quick both ways, and from where it is: switched on again half way, it turns around.
        // One switched off is seen leaving; for a full screen it is just out of the way.
        f.fade += (target - f.fade) * (1.0 - if gone { 0.84f32 } else if target < f.fade { 0.62 } else { 0.7 }.powf(dt));
        if (target - f.fade).abs() < 0.015 {
            f.fade = target;
        }
        Some(f.fade)
    })
    .unwrap_or(1.0);
    if fade <= 0.0 {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
            pace(h, None);
            SetTimer(Some(hwnd), 1, 400, None);
        }
        return true;
    }
    if reordered && let Some((.., parts)) = &drawn {
        let (now, w) = (parts.clone(), drawn.as_ref().map_or(0, |d| d.1));
        let place = |list: &[(String, RECT)], key: &str| list.iter().find(|p| p.0 == key).map(|p| p.1);
        // One was taken out: what is left stays where it is, only the hole closes.
        let mut moved = (0, 0);
        if before.len() > now.len() {
            moved = left_by(&before, &now);
            if !stacked(&before) && moved == (0, 0) {
                floats(|l| l.iter_mut().filter(|f| f.hwnd == h).for_each(|f| f.extra = (f.size.0 - w).max(0) as f32));
            }
        }
        // Each widget starts from where it is seen (its place plus what is left of its slide) and
        // slides to where it is now: a change in the middle of a slide does not jump.
        for (key, is) in &now {
            if let Some(was) = place(&before, key) {
                let left = slide.get(key).copied().unwrap_or((0.0, 0.0));
                let d = ((was.left - is.left - moved.0) as f32 + left.0, (was.top - is.top - moved.1) as f32 + left.1);
                if d != (0.0, 0.0) {
                    slide.insert(key.clone(), d);
                }
            }
        }
        floats(|l| {
            for f in l.iter_mut().filter(|f| f.hwnd == h) {
                f.slide = slide.clone();
                pose.extra = f.extra.round() as i32;
                if before.len() > now.len() {
                    f.at = POINT { x: f.at.x + moved.0, y: f.at.y + moved.1 };
                    f.vis = (f.vis.0 + moved.0 as f32, f.vis.1 + moved.1 as f32);
                    (f.last, f.morph, f.size) = (None, None, (0, 0));
                }
            }
        });
        drawn = picture(a, &seen, out, &slide, &pose);
    }
    if let Some(Anim::Home(t0, _, to)) = anim
        && (drawn.is_none() || t0.elapsed().as_secs_f32() * 1000.0 >= HOME_MS)
    {
        let copy = floats(|l| l.iter().any(|f| f.hwnd == h && f.copy));
        floats(|l| l.retain(|f| f.hwnd != h));
        save();
        // A copy has no place on the taskbar: it only goes.
        if !copy {
            landed(a, &keys, to);
        }
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return false;
    }
    let Some((mut img, mut w, mut ht, parts)) = drawn else {
        // Nothing to show for now (disconnected, switched off): it waits.
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
            pace(h, None);
            SetTimer(Some(hwnd), 1, 500, None);
        }
        return true;
    };
    let morph = floats(|l| {
        let f = l.iter_mut().find(|f| f.hwnd == h)?;
        // One went or came by itself: the rest stays where it is, nothing is stretched.
        if f.size.0 != 0
            && f.drag.is_none()
            && f.sorting.is_none()
            && f.last.is_some()
            && let Some((centre, mut pin)) = held_by(&f.parts, &parts, f.at, f.size)
        {
            match snapped_zone(f.at, f.size, work_area(f.at)) {
                // A row at the screen's edge stays at it.
                Some((zone @ (0 | 2), _)) if !stacked(&parts) && !stacked(&f.parts) => pin.0 = zone as f32 / 2.0,
                _ => (f.centre, f.right) = (Some(centre), None),
            }
            f.look = looks(&f.keys);
            f.morph = f.last.take().map(|(px, ow, oh)| (Instant::now(), px, ow, oh, Some(pin)));
        }
        let look = looks(&f.keys);
        if f.look != look {
            f.look = look;
            f.morph = f.last.take().filter(|_| look != 0).map(|(px, ow, oh)| (Instant::now(), px, ow, oh, None));
        }
        if f.morph.as_ref().is_some_and(|m| m.0.elapsed().as_secs_f32() * 1000.0 >= MORPH_MS) {
            f.morph = None;
        }
        f.morph.clone()
    });
    let morphing = morph.is_some();
    // Another look of an add-on (another song): a picture that changes, nothing that moves.
    let look_only = morph.as_ref().is_some_and(|m| m.4.is_none());
    let mut resave = false;
    let mut form = (1.0f32, 1.0f32);
    if let Some((t0, old, ow, oh, pin)) = morph {
        (img, w, ht) = morphed((&old, ow, oh), (&img, w, ht), (t0.elapsed().as_secs_f32() * 1000.0 / MORPH_MS).min(1.0), pin);
    }
    let Some((vis, lift, moving, told, grew)) = floats(|l| {
        let f = l.iter_mut().find(|f| f.hwnd == h)?;
        f.parts = parts;
        let set = f.auto.map(|_| (f.at, f.vis));
        // A widget at a snapped place stays exactly there when its width changes (a level with
        // another number of digits, the grip's dots coming or going).
        if f.size.0 != 0 && f.size.0 != w && f.drag.is_none() && f.anchor.is_none() && f.centre.is_none() {
            // One under the other: the middle stays, so the layers that did not change do not move.
            // The odd pixel goes left and comes back: it does not wander off with every change.
            let middle = stacked(&f.parts).then_some((1, 2 * f.at.x + f.size.0 + w.rem_euclid(2)));
            f.anchor = snapped_zone(f.at, f.size, work_area(f.at)).or(middle);
        }
        // Taller or shorter (the buttons hide): the edge nearer to the screen's stays.
        if f.size.1 != 0 && f.size.1 != ht && f.drag.is_none() && f.centre.is_none() {
            let area = work_area(f.at);
            if 2 * f.at.y + f.size.1 > area.top + area.bottom {
                f.at.y += f.size.1 - ht;
                f.vis.1 = f.at.y as f32;
                resave = true;
            }
        }
        f.size = (w, ht);
        if let Some((zone, line)) = f.anchor.take()
            && f.drag.is_none()
        {
            let x = match zone {
                0 => line,
                2 => line - w,
                _ => (line - w).div_euclid(2),
            };
            if x != f.at.x {
                f.at.x = x;
                f.vis.0 = x as f32;
                resave = true;
            }
        }
        if let Some(c) = f.centre {
            if f.drag.is_none() {
                f.at = POINT { x: f.right.map_or((c.0 - w).div_euclid(2), |r| r - w), y: if c.2 { c.1 - ht } else { c.1 } };
                f.vis = (f.at.x as f32, f.at.y as f32);
            }
            if f.drag.is_some() || !morphing && f.grip == if f.locked { 0.0 } else { 1.0 } {
                (f.centre, f.right) = (None, None);
                resave = true;
            }
        }
        // Grown by a digit or a button, it does not reach past the screen.
        if f.drag.is_none() && f.size.0 > 0 && f.anim.is_none() {
            let m = inside_monitor(f.at);
            let x = f.at.x.clamp(m.left, (m.right - w).max(m.left));
            let y = f.at.y.clamp(m.top, (m.bottom - ht).max(m.top));
            if (x, y) != (f.at.x, f.at.y) {
                f.at = POINT { x, y };
                f.vis = (x as f32, y as f32);
                resave = true;
            }
        }
        // A copy on another monitor stands where `clones` puts it, by the original's place.
        if let Some(set) = set {
            ((f.at, f.vis), f.centre, f.right) = (set, None, None);
            resave = false;
        }
        let now = (f.at, f.size, f.keys.len());
        let grew = f.told.1 != f.size;
        let told = f.drag.is_none() && std::mem::replace(&mut f.told, now) != now;
        let busy = morphing && !look_only || !f.slide.is_empty() || f.extra > 0.0 || f.card_top.fract() > 0.0 || f.grip != if f.locked { 0.0 } else { 1.0 };
        let held = f.drag.is_some() || f.sorting.is_some();
        f.lift += (if f.drag.is_some() { 1.0 } else { 0.0 } - f.lift) * (1.0 - 0.72f32.powf(dt));
        // A soft spring, by the clock: mouse moves draw between the timer's frames.
        let steps = f.moved.elapsed().as_millis() as u64;
        f.moved += std::time::Duration::from_millis(steps);
        let steps = steps.min(96);
        for _ in 0..steps {
            (f.vis, f.speed) = spring(f.vis, f.speed, f.at);
        }
        let settled = (f.at.x as f32 - f.vis.0).abs() < 0.6 && (f.at.y as f32 - f.vis.1).abs() < 0.6 && f.speed.0.abs() + f.speed.1.abs() < 0.5;
        if settled {
            (f.vis, f.speed) = ((f.at.x as f32, f.at.y as f32), (0.0, 0.0));
        }
        if !held && f.lift < 0.01 {
            f.lift = 0.0;
        }
        if f.jelly.is_some_and(|j| j.0.elapsed().as_secs_f32() > 0.9) {
            f.jelly = None;
        }
        form = shape(f.speed, f.jelly.map(|j| (j.0.elapsed().as_secs_f32(), j.1)));
        Some((f.vis, f.lift, held || busy || !settled || f.lift > 0.0 || f.jelly.is_some(), told, grew))
    }) else {
        return false;
    };
    if told {
        clones(a);
    }
    // One that changed its size is in its new place at once, one that was moved glides there.
    let Some(vis) = floats(|l| {
        let f = l.iter_mut().find(|f| f.hwnd == h)?;
        if grew && f.auto.is_some() {
            (f.vis, f.speed) = ((f.at.x as f32, f.at.y as f32), (0.0, 0.0));
            return Some(f.vis);
        }
        Some(vis)
    }) else {
        return false;
    };
    if resave {
        save();
    }
    let s = a.bar_target(a.taskbar).s;
    let m = (ROOM * s) as i32;
    let flat = img;
    let (mut img, fw, fh) = lifted(&flat, w, ht, m, lift, s, form);
    // What is on screen now: a change that comes while this one runs starts from it, not from nothing.
    if let Some((old, ..)) = floats(|l| l.iter_mut().find(|f| f.hwnd == h).and_then(|f| f.last.replace((flat, w, ht)))) {
        give_back(old);
    }
    let (aim_from, aim_to) = AIM.get();
    let aimed = aim_to != 0 && (h == aim_to || h == aim_from);
    let glow = floats(|l| {
        let f = l.iter_mut().find(|f| f.hwnd == h)?;
        let to = if aimed { 1.0 } else { 0.0 };
        f.glow += (to - f.glow) * (1.0 - 0.8f32.powf(dt));
        if (to - f.glow).abs() < 0.01 {
            f.glow = to;
        }
        Some(f.glow)
    })
    .unwrap_or(0.0);
    if glow > 0.0 {
        // The one in the hand gets a little smaller, the one it joins comes to meet it.
        img = pop_pixels(&img, fw as usize, fh as usize, 1.0 + if carried { -0.04 } else { 0.025 } * glow, 0, if carried { 1.0 - 0.15 * glow } else { 1.0 });
        halo(&mut img, fw, fh, s, glow, clock_secs());
    }
    let aimed = aimed || glow > 0.0;
    let mut pos = POINT { x: vis.0.round() as i32, y: vis.1.round() as i32 };
    // When an add-on's picture changes by itself. What the user moves or sees change (it asks for
    // the next one as soon as can be) runs at full speed; only a steady animation keeps to the
    // slower rate while another program has the focus.
    let wait = keys.iter().filter(|k| drawn::draws(k) && drawn::shown(k)).filter_map(|k| drawn::wait(k, drawn::CARD)).min();
    let wait = wait.into_iter().chain(a.next_change(&seen)).min();
    let moving = moving || wait.is_some_and(|w| w <= 15);
    let mut next = if moving || aimed || fade != target { 15 } else { wait.map_or(250, |w| w.min(250)) };
    // 60 pictures a second are enough for it: a fast screen would ask for two or three times that.
    if look_only {
        next = next.min(16);
    }
    if next >= 15 && !(moving || fade != target) && next < 250 {
        next = next.max(background_frame_ms());
    }
    // Frames of 15 ms need a clock that ticks as fast; it is slowed again when all is still.
    fine_clock(next < 40);
    if fade < 1.0 {
        let e = ease(fade);
        img = pop_pixels(&img, fw as usize, fh as usize, 0.86 + 0.14 * e, ((1.0 - e) * 6.0 * s).round() as usize, e);
    }
    // Carried over the taskbar: it already looks like what it will become there (smaller, lighter).
    let over_bar = carried && !free_now() && {
        let (mut br, mut c) = (RECT::default(), POINT::default());
        unsafe { GetWindowRect(a.taskbar, &mut br).is_ok() && windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut c).is_ok() && PtInRect(&br, c).as_bool() }
    };
    // Half a second from the mouse coming onto the taskbar to the widget being in its mode.
    let dock = DOCK.with_borrow_mut(|d| {
        let v = d.entry(h).or_insert((0.0, Instant::now()));
        let dt = v.1.elapsed().as_secs_f32().min(0.1);
        v.1 = Instant::now();
        v.0 = if over_bar { (v.0 + dt / 0.5).min(1.0) } else { (v.0 - dt / 0.25).max(0.0) };
        v.0
    });
    if dock > 0.0 {
        let e = ease(dock);
        img = pop_pixels(&img, fw as usize, fh as usize, 1.0 - 0.16 * e, 0, 1.0 - 0.3 * e);
        // It settles into the row of the taskbar: down to the bar's middle line.
        let mut br = RECT::default();
        if unsafe { GetWindowRect(a.taskbar, &mut br).is_ok() } {
            let to = (br.top + br.bottom) / 2 - fh / 2;
            pos.y += ((to - pos.y) as f32 * 0.6 * e) as i32;
        }
        if dock < 1.0 || over_bar {
            next = next.min(15);
        }
    }
    match anim {
        Some(Anim::Out(t0)) => {
            let p = (t0.elapsed().as_secs_f32() * 1000.0 / OUT_MS).min(1.0);
            let back = 1.0 + 2.70158 * (p - 1.0).powi(3) + 1.70158 * (p - 1.0).powi(2);
            let blur = ((1.0 - p) * (1.0 - p) * 6.0 * s).round() as usize;
            img = pop_pixels(&img, fw as usize, fh as usize, 0.55 + 0.45 * back.min(1.0), blur, ease(p));
            // It stays where it is: 60 frames a second are enough (15 is every frame of the screen).
            next = 16;
            if p >= 1.0 {
                floats(|l| l.iter_mut().filter(|f| f.hwnd == h).for_each(|f| f.anim = None));
            }
        }
        Some(Anim::Home(t0, from, to)) => {
            let p = (t0.elapsed().as_secs_f32() * 1000.0 / HOME_MS).min(1.0);
            let e = ease(p);
            pos = POINT { x: from.x + ((to.x - from.x) as f32 * e) as i32, y: from.y + ((to.y - from.y) as f32 * e) as i32 };
            // Most blurred half-way, gone by the time it arrives.
            let blur = ((p * std::f32::consts::PI).sin() * 9.0 * s).round() as usize;
            img = pop_pixels(&img, fw as usize, fh as usize, 1.0 - 0.22 * e, blur, 1.0 - p * p * p);
            next = 15;
        }
        None => {}
    }
    // A widget that stands still and shows the same is left alone; once a second it is put above
    // the other windows again. While it moves, what changed is found as it is sent.
    let (fresh, raise) = PUSHED.with_borrow_mut(|all| {
        use std::hash::{Hash, Hasher};
        let shown = unsafe { IsWindowVisible(hwnd) }.as_bool();
        let last = all.entry(h).or_insert((0, Instant::now()));
        let mut fresh = !shown || next < 40;
        if next >= 40 {
            let mut hash = std::hash::DefaultHasher::new();
            (&img, fw, fh, pos.x, pos.y, m).hash(&mut hash);
            fresh |= std::mem::replace(&mut last.0, hash.finish()) != hash.finish();
        } else {
            last.0 = 0;
        }
        let raise = !shown || last.1.elapsed().as_millis() >= 1000 || FRONT.get().is_some_and(|t| t.elapsed().as_millis() < 1500);
        if raise {
            last.1 = Instant::now();
        }
        (fresh, raise)
    });
    let effects = started.elapsed();
    if fresh {
        a.push_px_at(hwnd, &img, SIZE { cx: fw, cy: fh }, Some(POINT { x: pos.x - m, y: pos.y - m }));
    }
    give_back(img);
    slow_frame(h, &keys, next, pictured, effects, started.elapsed());
    unsafe {
        if raise {
            // Minimised by another program: with no button on the taskbar nobody could bring it back.
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            let mut mine = RECT::default();
            let _ = GetWindowRect(hwnd, &mut mine);
            // Behind a menu (this program's or another's) that is over the widget, still above the
            // programs: one clicked to close the menu covered it.
            let _ = SetWindowPos(hwnd, Some(menu_over(&mine).unwrap_or(HWND_TOPMOST)), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        pace(h, (next < 40).then_some(if next == 15 { 0 } else { next }));
        let soon = !PACED.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
        if ANIMATING.swap(soon, std::sync::atomic::Ordering::Relaxed) && !soon {
            // All is still: the spare pictures go.
            SPARE.with_borrow_mut(Vec::clear);
        }
        SetTimer(Some(hwnd), 1, if next < 40 { 250 } else { next }, None);
    }
    true
}

thread_local! {
    /// When another window came to the front.
    static FRONT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Another window came to the front. The desktop ("Show desktop", Win+D) lays itself over the
/// widgets: they go back on top at once, and at every frame for a moment.
pub(super) fn front_changed() {
    FRONT.set(Some(Instant::now()));
    for h in floats(|l| l.iter().filter(|f| f.hwnd != 0).map(|f| f.hwnd).collect::<Vec<_>>()) {
        let h = HWND(h as *mut _);
        let mut r = RECT::default();
        unsafe {
            if IsWindowVisible(h).as_bool() && GetWindowRect(h, &mut r).is_ok() && menu_over(&r).is_none() {
                let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }
}

/// Whether there is a widget off the taskbar.
pub(super) fn any() -> bool {
    ANY.load(std::sync::atomic::Ordering::Relaxed)
}

static ANY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether some widget off the taskbar is drawn many times a second now.
pub(super) fn animating() -> bool {
    ANIMATING.load(std::sync::atomic::Ordering::Relaxed)
}

static ANIMATING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The windows that are drawn again soon: (window, ms between two frames (0: every frame of the
/// screen), when it was last asked to, whether that frame is still to be drawn).
static PACED: std::sync::Mutex<Vec<(isize, u32, Instant, bool)>> = std::sync::Mutex::new(Vec::new());
static PACE: std::sync::Condvar = std::sync::Condvar::new();
pub(super) const WM_PACE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 60;

/// Draws window `h` every `ms` from now on (0: at the rate of the screen; None: no more). A timer
/// of Windows comes every 15 ms at best and waits for everything else; this goes by the screen.
pub(super) fn pace(h: isize, ms: Option<u32>) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    let mut all = PACED.lock().unwrap_or_else(|e| e.into_inner());
    let at = all.iter().position(|p| p.0 == h);
    match (ms, at) {
        (None, Some(i)) => drop(all.swap_remove(i)),
        (None, None) => return,
        (Some(ms), Some(i)) => all[i].1 = ms,
        (Some(ms), None) => all.push((h, ms, Instant::now(), false)),
    }
    drop(all);
    STARTED.call_once(|| drop(std::thread::Builder::new().name("frames".into()).spawn(pace_loop)));
    PACE.notify_one();
}

/// The widgets of these add-ons have another picture now: their windows are drawn at once.
pub(super) fn wake(ids: &[&str]) {
    for h in floats(|l| l.iter().filter(|f| f.hwnd != 0 && f.keys.iter().any(|k| drawn::draws(k) && drawn::owner(k).is_some_and(|id| ids.contains(&id)))).map(|f| f.hwnd).collect::<Vec<_>>()) {
        pace(h, Some(0));
    }
}

/// An add-on's device or reading says something else (muted by a click): the windows BatteryHub
/// draws itself show it at once, and go on by themselves while it changes.
pub(super) fn wake_own() {
    for h in floats(|l| l.iter().filter(|f| f.hwnd != 0 && f.keys.iter().any(|k| !drawn::draws(k))).map(|f| f.hwnd).collect::<Vec<_>>()) {
        pace(h, Some(0));
    }
}

/// The frame asked for was drawn: only then another is asked for, so the mouse is never kept waiting.
pub(super) fn paced(h: isize) {
    PACED.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().filter(|p| p.0 == h).for_each(|p| p.3 = false);
}

fn pace_loop() {
    let mut all = PACED.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        while all.is_empty() {
            all = PACE.wait(all).unwrap_or_else(|e| e.into_inner());
        }
        let now = Instant::now();
        all.retain_mut(|p| {
            let every = std::time::Duration::from_millis(p.1 as u64);
            if p.3 || now.duration_since(p.2) < every {
                return true;
            }
            // On from when it was due, so the rate is kept; far behind, from now.
            p.2 = if now.duration_since(p.2) < every * 2 { p.2 + every } else { now };
            p.3 = true;
            unsafe { PostMessageW(Some(HWND(p.0 as *mut _)), WM_PACE, WPARAM(0), LPARAM(0)) }.is_ok()
        });
        if all.iter().any(|p| p.1 == 0) {
            drop(all);
            let _ = unsafe { windows::Win32::Graphics::Dwm::DwmFlush() };
            // With the screen off it does not wait.
            if now.elapsed().as_millis() < 1 {
                std::thread::sleep(std::time::Duration::from_millis(4));
            }
            all = PACED.lock().unwrap_or_else(|e| e.into_inner());
        } else {
            let due = all.iter().map(|p| std::time::Duration::from_millis(p.1 as u64).saturating_sub(p.2.elapsed())).min().unwrap_or_default();
            all = PACE.wait_timeout(all, due.max(std::time::Duration::from_millis(1))).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

/// Asks for a 1 ms timer (or gives it back): without it a 15 ms timer fires every 15.6 or 31 ms.
fn fine_clock(on: bool) {
    static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ON.swap(on, std::sync::atomic::Ordering::Relaxed) != on {
        unsafe {
            if on {
                windows::Win32::Media::timeBeginPeriod(1);
            } else {
                windows::Win32::Media::timeEndPeriod(1);
            }
        }
    }
}

/// The lowest popup menu (any program's) that is open over `r`.
fn menu_over(r: &RECT) -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::FindWindowExW;
    let (mut prev, mut lowest) = (None, None);
    while let Ok(m) = unsafe { FindWindowExW(None, prev, w!("#32768"), None) } {
        let mut b = RECT::default();
        if unsafe { IsWindowVisible(m).as_bool() && GetWindowRect(m, &mut b).is_ok() } && b.left < r.right && b.right > r.left && b.top < r.bottom && b.bottom > r.top {
            lowest = Some(m);
        }
        prev = Some(m);
    }
    lowest
}

thread_local! {
    /// Per widget window: how far it has turned into its taskbar look while carried over the bar.
    static DOCK: std::cell::RefCell<HashMap<isize, (f32, Instant)>> = Default::default();
}

thread_local! {
    /// Per widget window: what it was last drawn with, and when it was last put on top.
    static PUSHED: std::cell::RefCell<HashMap<isize, (u64, Instant)>> = Default::default();
}

/// The widgets are back: they take the place on the taskbar they flew to (a device goes back
/// into the devices' widget).
fn landed(a: &mut App, keys: &[String], to: POINT) {
    let bar = a.taskbar;
    let (br, right) = a.bar_span(bar);
    let wide: i32 = keys.iter().filter_map(|k| a.view(strip_of(a, k)?)).map(|v| v.size.cx).sum();
    let (mut p, mut end) = (POINT { x: flipped(bar, RECT { left: to.x, right: to.x + wide, ..br }).left, y: br.top }, POINT { x: right, y: br.top });
    to_bar(bar, &mut p);
    to_bar(bar, &mut end);
    for key in keys {
        let Some(strip) = strip_of(a, key) else { continue };
        let w = a.view(strip).map_or(0, |v| v.size.cx);
        // With those there already: beside them it is held by what they are.
        let mut spots: Vec<(HWND, i32, i32)> = a.widgets_on(bar).into_iter().filter(|m| m.0 != strip).collect();
        spots.push((strip, p.x.clamp(0, (end.x - w).max(0)), w));
        let Some((free_x, dock)) = a.free_xs(bar, &spots).pop() else { continue };
        a.note_layout(strip, true, |l| (l.side, l.free_x, l.dock) = (SIDE_FREE, free_x, dock));
        p.x += w;
    }
    a.last_place = Default::default();
    a.reordered = true;
    a.paint();
    a.paint_sensors();
    a.place();
    a.place_sensors();
}

fn fly_home(hwnd: HWND, to: POINT) {
    let h = hwnd.0 as isize;
    floats(|l| {
        for f in l.iter_mut().filter(|f| f.hwnd == h) {
            (f.drag, f.anim) = (None, Some(Anim::Home(Instant::now(), f.at, to)));
        }
    });
    unsafe {
        SetTimer(Some(hwnd), 1, 15, None);
    }
}

/// Let go: over the taskbar it flies home, over another loose widget it joins that one, anywhere
/// else it stays.
fn drop_here(hwnd: HWND, pt: POINT) {
    let h = hwnd.0 as isize;
    // The one the ring showed is the one it joins: what was shown is what happens.
    let aimed = Some(AIM.get()).filter(|a| a.0 == h).map_or(0, |a| a.1);
    aim(h, 0);
    floats(|l| l.iter_mut().filter(|f| f.hwnd == h).for_each(|f| (f.drag, f.placed) = (None, next_place_number())));
    unsafe {
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
    }
    if free_now() {
        return;
    }
    let Some(bar) = with_app(|a| a.taskbar) else { return };
    let (mut br, mut r) = (RECT::default(), RECT::default());
    unsafe {
        let _ = GetWindowRect(bar, &mut br);
        let _ = GetWindowRect(hwnd, &mut r);
    }
    if unsafe { PtInRect(&br, pt) }.as_bool() {
        let h = r.bottom - r.top;
        fly_home(hwnd, POINT { x: r.left, y: br.top + (br.bottom - br.top - h) / 2 });
        return;
    }
    let others: Vec<isize> = floats(|l| l.iter().filter(|f| f.hwnd != h && f.hwnd != 0 && !matches!(f.anim, Some(Anim::Home(..)))).map(|f| f.hwnd).collect());
    // Onto another: the mouse is over it, or the two cover each other a good part.
    let m = with_app(|a| (ROOM * a.bar_target(bar).s) as i32).unwrap_or(18);
    let inner = |w: RECT| RECT { left: w.left + m, top: w.top + m, right: w.right - m, bottom: w.bottom - m };
    let onto = others
        .into_iter()
        .filter_map(|o| {
            let ow = HWND(o as *mut _);
            let mut t = RECT::default();
            if !unsafe { IsWindowVisible(ow).as_bool() && GetWindowRect(ow, &mut t).is_ok() } {
                return None;
            }
            let t = inner(t);
            let over = if unsafe { PtInRect(&t, pt) }.as_bool() { 2.0 } else { overlap(t, inner(r)) };
            (over >= 0.2).then_some((o, over))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|x| x.0);
    let onto = Some(aimed).filter(|&o| o != 0 && floats(|l| l.iter().any(|f| f.hwnd == o))).or(onto);
    if let Some(o) = onto {
        floats(|l| {
            let Some(i) = l.iter().position(|f| f.hwnd == h) else { return };
            let gone = l.remove(i);
            if let Some(f) = l.iter_mut().find(|f| f.hwnd == o) {
                // The window grows from what it was into what it holds now, and wobbles as it
                // takes the new one in: sideways for a widget beside, up and down for the card.
                let stacked = layers(f.keys.iter().chain(&gone.keys).map(String::as_str)).len() > 1;
                // What was there stays put: the one that joins comes after it (under it, or right of
                // the plate's widgets).
                let pin = if stacked { (0.5, 0.0) } else { (0.0, 0.5) };
                f.keys.extend(gone.keys);
                if stacked && f.size.0 != 0 {
                    (f.centre, f.right) = (Some((2 * f.at.x + f.size.0, f.at.y, false)), None);
                }
                f.morph = f.last.take().map(|(px, ow, oh)| (Instant::now(), px, ow, oh, Some(pin)));
                if f.morph.is_none() {
                    f.anim = Some(Anim::Out(Instant::now()));
                }
                f.jelly = Some((Instant::now(), !stacked));
            }
        });
        unsafe {
            let _ = DestroyWindow(hwnd);
            SetTimer(Some(HWND(o as *mut _)), 1, 15, None);
        }
    }
    save();
}

/// 1 ms of a widget at `vis` moving at `speed` (px in 8 ms) being drawn to `to`: quick, with a
/// small settle.
pub(super) fn spring(vis: (f32, f32), speed: (f32, f32), to: POINT) -> ((f32, f32), (f32, f32)) {
    let speed = (speed.0 * 0.9494 + (to.x as f32 - vis.0) * 0.00714, speed.1 * 0.9494 + (to.y as f32 - vis.1) * 0.00714);
    ((vis.0 + speed.0 / 8.0, vis.1 + speed.1 / 8.0), speed)
}

/// A widget of a shared window dragged out of it: it gets a window of its own, still in the
/// hand, so it can be let go over the taskbar (or anywhere else).
fn pull_out(hwnd: HWND, pt: POINT) -> bool {
    const FAR: i32 = 16;
    let h = hwnd.0 as isize;
    let Some((key, seen, grab)) = floats(|l| {
        let f = l.iter().find(|f| f.hwnd == h && f.keys.len() > 1)?;
        let key = f.sorting.clone()?;
        let size = f.parts.iter().fold((0, 0), |s, p| (s.0.max(p.1.right), s.1.max(p.1.bottom)));
        let inside = pt.x >= f.at.x - FAR && pt.x < f.at.x + size.0 + FAR && pt.y >= f.at.y - FAR && pt.y < f.at.y + size.1 + FAR;
        let r = f.parts.iter().find(|p| p.0 == key)?.1;
        // Where it is seen: the window's edge holds it back while the mouse goes on.
        let d = f.slide.get(&key).copied().unwrap_or((0.0, 0.0));
        let d = if stacked(&f.parts) { (0.0, d.1) } else { d };
        let seen = ((r.left as f32 + d.0).clamp(0.0, (size.0 - r.right + r.left).max(0) as f32), (r.top as f32 + d.1).clamp(0.0, (size.1 - r.bottom + r.top).max(0) as f32));
        (!inside).then_some((key, (f.vis.0 + seen.0, f.vis.1 + seen.1), f.sort_grab))
    }) else {
        return false;
    };
    let Some(new) = create() else { return false };
    // It goes on from exactly where it is, held at the same spot; it only has its own plate now.
    let corner = with_app(|a| picture(a, std::slice::from_ref(&key), 1.0, &HashMap::new(), &Pose::default()))
        .flatten()
        .and_then(|p| p.3.first().map(|p| POINT { x: p.1.left, y: p.1.top }))
        .unwrap_or_default();
    let grab = POINT { x: grab.x + corner.x, y: grab.y + corner.y };
    floats(|l| {
        for f in l.iter_mut().filter(|f| f.hwnd == h) {
            f.sorting = None;
            f.keys.retain(|k| *k != key);
        }
        let at = POINT { x: pt.x - grab.x, y: pt.y - grab.y };
        l.push(Float { hwnd: new.0 as isize, drag: Some((grab, true)), vis: (seen.0 - corner.x as f32, seen.1 - corner.y as f32), torn: Some(h), ..Float::new(vec![key], at) });
    });
    // Both at once: it is never seen twice, nor gone.
    with_app(|a| {
        draw(a, new);
        draw(a, hwnd);
    });
    unsafe {
        windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(new);
    }
    save();
    true
}

/// The whole of the monitor `pt` is on.
fn monitor_rect(pt: POINT) -> RECT {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = unsafe { GetMonitorInfoW(MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST), &mut info) };
    info.rcMonitor
}

/// The monitor `pt` is on without the gap at its edges: nothing stands closer to them.
fn inside_monitor(pt: POINT) -> RECT {
    let m = monitor_rect(pt);
    RECT { left: m.left + SNAP_EDGE, top: m.top + SNAP_EDGE, right: m.right - SNAP_EDGE, bottom: m.bottom - SNAP_EDGE }
}

/// The usable part of the monitor `pt` is on.
fn work_area(pt: POINT) -> RECT {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = unsafe { GetMonitorInfoW(MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST), &mut info) };
    info.rcWork
}

/// Which snapped place a widget of `size` at `at` is in: 0 left, 1 middle, 2 right, with the x
/// that stays (the left, twice the middle, or the right). None when it is not at one.
fn snapped_zone(at: POINT, size: (i32, i32), area: RECT) -> Option<(i32, i32)> {
    if size.0 == 0 {
        return None;
    }
    let (left, right) = (at.x, at.x + size.0);
    if (left - (area.left + SNAP_EDGE)).abs() <= 2 {
        Some((0, left))
    } else if (right - (area.right - SNAP_EDGE)).abs() <= 2 {
        Some((2, right))
    } else if (left + right - (area.left + area.right)).abs() <= 4 {
        Some((1, left + right))
    } else {
        None
    }
}

/// `at` moved out of the `others` it would cover, the shortest way: a widget does not go over
/// another, it stops in front of it however far the mouse goes on.
fn keep_apart(mut at: POINT, size: (i32, i32), others: &[RECT]) -> POINT {
    for _ in 0..3 {
        let mut moved = false;
        for r in others {
            let (right, bottom) = (at.x + size.0, at.y + size.1);
            if at.x >= r.right || right <= r.left || at.y >= r.bottom || bottom <= r.top {
                continue;
            }
            let ways = [(right - r.left, -1, 0), (r.right - at.x, 1, 0), (bottom - r.top, 0, -1), (r.bottom - at.y, 0, 1)];
            let (d, dx, dy) = ways.into_iter().min_by_key(|w| w.0).unwrap_or_default();
            (at.x, at.y) = (at.x + dx * d, at.y + dy * d);
            moved = true;
        }
        if !moved {
            break;
        }
    }
    at
}

thread_local! {
    /// The widget in the hand, and the one it would join if let go now.
    static AIM: Cell<(isize, isize)> = const { Cell::new((0, 0)) };
}

/// `held` would join `onto` (0: none) if let go now: both are drawn again to show it.
fn aim(held: isize, onto: isize) {
    let (_, was) = AIM.get();
    if was == onto {
        return;
    }
    AIM.set((held, onto));
    for h in [was, onto, held] {
        if h != 0 {
            unsafe {
                let _ = SetTimer(Some(HWND(h as *mut _)), 1, 15, None);
            }
        }
    }
}

/// How far each pixel is from the shape in `img` (px, the half covered edge is 0), up to `far`.
fn off_shape(img: &[u32], w: usize, h: usize, far: f32) -> Vec<f32> {
    let mut d: Vec<f32> = img.iter().map(|p| if p >> 24 > 127 { 0.0 } else if p >> 24 > 24 { 0.5 } else { far }).collect();
    const SIDE: f32 = 1.0;
    const ACROSS: f32 = 1.414;
    // From the top left, then from the bottom right: each takes the nearest way of its neighbours.
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let mut v = d[i];
            if x > 0 { v = v.min(d[i - 1] + SIDE); }
            if y > 0 { v = v.min(d[i - w] + SIDE); }
            if y > 0 && x > 0 { v = v.min(d[i - w - 1] + ACROSS); }
            if y > 0 && x + 1 < w { v = v.min(d[i - w + 1] + ACROSS); }
            d[i] = v;
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let i = y * w + x;
            let mut v = d[i];
            if x + 1 < w { v = v.min(d[i + 1] + SIDE); }
            if y + 1 < h { v = v.min(d[i + w] + SIDE); }
            if y + 1 < h && x + 1 < w { v = v.min(d[i + w + 1] + ACROSS); }
            if y + 1 < h && x > 0 { v = v.min(d[i + w - 1] + ACROSS); }
            d[i] = v;
        }
    }
    d
}

fn clock_secs() -> f32 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f32()
}

/// The light round two that become one if let go now: a soft glow that follows the widget's own
/// shape, with a brighter part running round it. `k`: how far it is out, `t`: seconds.
fn halo(img: &mut [u32], fw: i32, fh: i32, s: f32, k: f32, t: f32) {
    // From the shape outwards as it comes.
    let reach = 14.0 * s * (0.45 + 0.55 * k);
    let far = off_shape(img, fw as usize, fh as usize, reach);
    let (cx, cy) = (fw as f32 / 2.0, fh as f32 / 2.0);
    let (sin, cos) = (t * 3.4).sin_cos();
    for y in 0..fh {
        for x in 0..fw {
            let i = (y * fw + x) as usize;
            let d = far[i];
            if d <= 0.0 || d >= reach {
                continue;
            }
            // Where round the widget: its long sides count no more than its short ones.
            let (dx, dy) = ((x as f32 - cx) / cx, (y as f32 - cy) / cy);
            let near = 0.5 + 0.5 * (dx * cos + dy * sin) / dx.hypot(dy).max(0.01);
            let near = near * near;
            let soft = (1.0 - d / reach).powi(2);
            let line = (1.6 * s - (d - 2.2 * s).abs()).clamp(0.0, 1.0);
            let a = ((soft * (0.30 + 0.35 * near)).max(line * (0.35 + 0.6 * near)) * k).min(1.0);
            // Blue where it is faint, white where the light is.
            let rgb = [255.0, 190.0 + 65.0 * near, 120.0 + 135.0 * near];
            let under = img[i];
            let mut v = ((255.0 * a + (under >> 24) as f32 * (1.0 - a)).round() as u32).min(255) << 24;
            for (n, c) in rgb.iter().enumerate() {
                v |= ((c * a + ((under >> (8 * n)) & 0xFF) as f32 * (1.0 - a)).round() as u32).min(255) << (8 * n);
            }
            img[i] = v;
        }
    }
}

/// The room kept between two widgets that are carried.
const APART: i32 = 8;
/// Loose widgets up to this far apart are one arrangement: a copy of it keeps it.
const TOGETHER: i32 = 48;
/// How near to another widget the mouse must be to join the held one to it (px).
const JOIN_REACH: i32 = 28;

/// The gap every widget off the taskbar keeps from the screen's edges, whatever add-on it is of:
/// where it snaps, and as near as it gets.
const SNAP_EDGE: i32 = 16;

/// Where a widget of `size` dragged to `at` goes: drawn to the corners (a little in from the
/// edges) and to the middle of the screen, each way by itself, when it comes near. `was` is where
/// it is now: what has caught it holds on to it for longer.
fn snapped(at: POINT, was: POINT, size: (i32, i32), area: RECT) -> POINT {
    const EDGE: i32 = SNAP_EDGE;
    const REACH: i32 = 58;
    const HOLD: i32 = 88;
    let axis = |v: i32, now: i32, from: i32, to: i32, len: i32| {
        let stops = [from + EDGE, from + (to - from - len) / 2, to - EDGE - len];
        if let Some(t) = stops.into_iter().find(|t| *t == now && (t - v).abs() <= HOLD) {
            return t;
        }
        stops.into_iter().min_by_key(|t| (t - v).abs()).filter(|t| (t - v).abs() <= REACH).unwrap_or(v)
    };
    if area.right <= area.left || size.0 == 0 {
        return at;
    }
    POINT { x: axis(at.x, was.x, area.left, area.right, size.0), y: axis(at.y, was.y, area.top, area.bottom, size.1) }
}

/// How the picture is pulled out of shape, as (width, height) factors: along the way it moves,
/// and in a wobble after it snapped (`since` seconds ago, to the side when `sideways`).
fn shape(speed: (f32, f32), jelly: Option<(f32, bool)>) -> (f32, f32) {
    let (ax, ay) = ((speed.0.abs() * 0.0045).min(0.07), (speed.1.abs() * 0.0045).min(0.07));
    let (mut x, mut y) = (1.0 + ax - ay * 0.6, 1.0 + ay - ax * 0.6);
    if let Some((t, sideways)) = jelly {
        let k = 0.085 * (-t * 5.5).exp() * (t * 24.0).sin();
        let (dx, dy) = if sideways { (-k, k) } else { (k, -k) };
        (x, y) = (x + dx, y + dy);
    }
    (x, y)
}

/// The left mouse button is down, whichever button that is.
fn button_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    let vk = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 { 2 } else { 1 };
    unsafe { GetAsyncKeyState(vk) < 0 }
}

/// How much of the smaller of two windows' places the other covers, 0..1.
fn overlap(a: RECT, b: RECT) -> f32 {
    let side = |r: RECT| ((r.right - r.left).max(0) as f32, (r.bottom - r.top).max(0) as f32);
    let both = side(RECT { left: a.left.max(b.left), top: a.top.max(b.top), right: a.right.min(b.right), bottom: a.bottom.min(b.bottom) });
    let (sa, sb) = (side(a), side(b));
    both.0 * both.1 / (sa.0 * sa.1).min(sb.0 * sb.1).max(1.0)
}

/// Each widget of a shared window gets a window of its own again, one under the other.
fn split_apart(hwnd: HWND) {
    let h = hwnd.0 as isize;
    floats(|l| {
        let Some(f) = l.iter_mut().find(|f| f.hwnd == h) else { return };
        let rest = f.keys.split_off(1);
        let (at, vis, parts, low) = (f.at, f.vis, f.parts.clone(), f.at.y + f.size.1);
        for (n, key) in rest.into_iter().enumerate() {
            // Each leaves from where it was and goes to a place of its own below.
            let from = parts.iter().find(|p| p.0 == key).map_or(vis, |p| (vis.0 + p.1.left as f32, vis.1 + p.1.top as f32));
            l.push(Float { vis: from, ..Float::new(vec![key], POINT { x: at.x, y: low + 2 * APART + 58 * n as i32 }) });
        }
    });
    save();
    // The new windows open at the next placement of the taskbar's widgets.
    with_app(|a| sync(a));
}

/// Where a dragged widget of a shared window goes: `keys` with `held` moved to the place of the
/// widget under the mouse. A widget of another layer: the two layers change places.
fn sorted(keys: &[String], parts: &[(String, RECT)], held: &str, pt: POINT) -> Option<Vec<String>> {
    let (other, r) = parts.iter().find(|p| p.0 != held && pt.x >= p.1.left && pt.x < p.1.right && pt.y >= p.1.top && pt.y < p.1.bottom)?;
    let mut out = keys.to_vec();
    let from = out.iter().position(|k| k == held)?;
    if layer(held) != layer(other) {
        let mut order = layers(keys.iter().map(String::as_str));
        let (me, it) = (order.iter().position(|&l| l == layer(held))?, order.iter().position(|&l| l == layer(other))?);
        // Only past the middle of the other one: right after a swap the mouse is over it again,
        // and they would swap back at every move.
        if (pt.y >= (r.top + r.bottom) / 2) == (me > it) {
            return None;
        }
        let moved = order.remove(me);
        order.insert(it, moved);
        out.sort_by_key(|k| order.iter().position(|&l| l == layer(k)));
        return Some(out);
    }
    let to = out.iter().position(|k| k == other)?;
    // Only past the middle: widgets of different widths would swap back and forth otherwise.
    let mid = (r.left + r.right) / 2;
    if (to > from && pt.x < mid) || (to < from && pt.x >= mid) {
        return None;
    }
    let key = out.remove(from);
    out.insert(to, key);
    Some(out)
}

const MENU_HOME: usize = 1;
const MENU_SPLIT: usize = 2;
const MENU_LOCK: usize = 3;
const MENU_ALL: usize = 4;
const MENU_HOME_ONE: usize = 5;
const MENU_FULLSCREEN: usize = 6;
const MENU_DUPLICATE: usize = 7;
const MENU_REMOVE: usize = 8;
/// The rows the add-ons have in the menu come from here on.
const MENU_ROWS: usize = 41;

/// The right-click menu of a loose widget, or (`taskbar`) of one an add-on draws on the taskbar,
/// with the add-on's own `rows`.
fn ask(owner: HWND, locked: bool, rows: &[(&'static str, drawn::Row)]) -> usize {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        let mut icons = ui::MenuIcons::owner_drawn();
        let mut add = |id: usize, text: &str, glyph: char, on: bool| {
            let _ = AppendMenuW(m, MF_STRING | if on { MF_CHECKED } else { MF_ENABLED }, id, &windows::core::HSTRING::from(tr(text)));
            icons.set(m, id as u32, false, glyph);
        };
        if !rows.is_empty() {
            for (i, (_, r)) in rows.iter().enumerate() {
                add(MENU_ROWS + i, &r.name, r.glyph, r.on);
            }
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
        }
        add(MENU_LOCK, batteryhub::i18n::n_("Lock position"), '\u{E72E}', locked);
        add(MENU_ALL, batteryhub::i18n::n_("Settings"), ui::glyph::SETTINGS, false);
        add(MENU_DASHBOARD, "Dashboard...", ui::glyph::DASHBOARD, false);
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(owner);
        let modern = ui::ModernMenu::apply(m, &icons, owner, menu_surface(menu_theme()));
        MENU_UP.store(true, std::sync::atomic::Ordering::Relaxed);
        let id = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, None, owner, None);
        MENU_UP.store(false, std::sync::atomic::Ordering::Relaxed);
        // So that a click elsewhere closes the next menu too (Windows' own advice for TrackPopupMenu).
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        drop(modern);
        let _ = DestroyMenu(m);
        id.0 as usize
    }
}

const MENU_DASHBOARD: usize = 40;

fn open_dashboard() {
    if let Some((first, _)) = with_app(|a| a.dashboard_devices().into_iter().next()).flatten() {
        device_action(&first, settings::DeviceAction::Dashboard(0), None);
    } else {
        let empty = DeviceStatus { key: "settings:empty".into(), name: "BatteryHub".into(), connected: false, ..Default::default() };
        batteryhub::dashboard::open(&empty, &empty.name, 0);
    }
}

/// The right-click menu of a widget on the taskbar that an add-on draws. False: the usual menu is
/// wanted.
pub(super) fn drawn_menu(strip: HWND) -> bool {
    let Some(_guard) = MenuGuard::enter() else {
        menu_later(strip);
        return true;
    };
    let Some((main, slot)) = with_app(|a| Some((a.main, *a.sensor_kinds.get(&(strip.0 as isize))?))).flatten() else { return true };
    let Some(id) = drawn::owner(slot) else { return false };
    let owner = unsafe { menu_owner(main, Some(strip)) };
    let (rows, locked) = (drawn::menu_of(std::iter::once(slot)), sections::locked(id));
    match ask(owner, locked, &rows) {
        MENU_ALL => return false,
        MENU_LOCK => drop(batteryhub::addons::store::set(id, "Lock", if locked { "0" } else { "1" })),
        MENU_DASHBOARD => open_dashboard(),
        row => rows.get(row.wrapping_sub(MENU_ROWS)).into_iter().for_each(drawn::chosen),
    }
    true
}

/// One widget of a shared window flies home, the rest stay.
fn home_one(hwnd: HWND, key: &str, corner: POINT) {
    let h = hwnd.0 as isize;
    let Some(new) = create() else { return };
    let taken = floats(|l| {
        let Some(f) = l.iter_mut().find(|f| f.hwnd == h && f.keys.len() > 1 && f.keys.iter().any(|k| k == key)) else { return false };
        f.keys.retain(|k| k != key);
        let at = POINT { x: f.at.x + corner.x, y: f.at.y + corner.y };
        l.push(Float { hwnd: new.0 as isize, ..Float::new(vec![key.to_owned()], at) });
        true
    });
    if !taken {
        unsafe {
            let _ = DestroyWindow(new);
        }
        return;
    }
    save();
    let Some(bar) = with_app(|a| a.taskbar) else { return };
    let mut br = RECT::default();
    let _ = unsafe { GetWindowRect(bar, &mut br) };
    fly_home(new, point_on(bar, POINT { x: br.right - (br.right - br.left) / 4, y: br.top }));
}

/// A copy of the loose widget: a widget of its own beside it.
fn duplicate(hwnd: HWND) {
    let h = hwnd.0 as isize;
    let Some(new) = create() else { return };
    let made = floats(|l| {
        let Some(f) = l.iter().find(|f| f.hwnd == h) else { return false };
        // Beside the original, never behind it: the first free side, else a little down and right.
        let (w, h) = f.size;
        let m = monitor_rect(f.at);
        let free = |p: POINT| {
            let r = RECT { left: p.x - APART, top: p.y - APART, right: p.x + w + APART, bottom: p.y + h + APART };
            r.left >= m.left && r.top >= m.top && r.right <= m.right && r.bottom <= m.bottom && !l.iter().filter(|o| o.size.0 > 0).any(|o| r.left < o.at.x + o.size.0 && r.right > o.at.x && r.top < o.at.y + o.size.1 && r.bottom > o.at.y)
        };
        let gap = 2 * APART;
        let spot = [(w + gap, 0), (-(w + gap), 0), (0, h + gap), (0, -(h + gap))].into_iter().map(|d| POINT { x: f.at.x + d.0, y: f.at.y + d.1 }).find(|&p| free(p)).unwrap_or(POINT { x: f.at.x + 28, y: f.at.y + 28 });
        let mut copy = Float::new(f.keys.clone(), spot);
        (copy.hwnd, copy.copy, copy.locked) = (new.0 as isize, true, false);
        // It grows out of the original: it starts on it and slides to its own place while it pops in.
        (copy.vis, copy.anim) = (f.vis, Some(Anim::Out(Instant::now())));
        l.push(copy);
        true
    });
    if !made {
        unsafe {
            let _ = DestroyWindow(new);
        }
        return;
    }
    save();
    unsafe {
        let _ = ShowWindow(new, SW_SHOWNOACTIVATE);
        SetTimer(Some(new), 1, 15, None);
    }
}

/// The loose widget whose menu is open, and the widget under the mouse in it (for "Return only
/// this one"): the program's own menu is shown, with the rows of the loose widget on top.
static MENU_FLOAT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
thread_local! {
    static MENU_UNDER: RefCell<Option<(String, POINT)>> = const { RefCell::new(None) };
}
pub(super) const GROUP_IDS: usize = 61_400;
pub(super) const GROUP_IDS_END: usize = 61_500;

pub(super) fn is_group_id(id: usize) -> bool {
    (GROUP_IDS..GROUP_IDS_END).contains(&id)
}

/// A menu of a loose widget (or of one an add-on draws) is open.
pub(super) fn menu_up() -> bool {
    MENU_UP.load(std::sync::atomic::Ordering::Relaxed)
}

/// The rows of the loose widget whose menu this is, then a line; nothing for any other menu.
pub(super) fn append_group_items(m: HMENU, icons: &mut ui::MenuIcons) {
    let h = MENU_FLOAT.load(std::sync::atomic::Ordering::Relaxed);
    let Some((merged, locked, rows, copy)) = (h != 0).then(|| floats(|l| l.iter().find(|f| f.hwnd == h).map(|f| (f.keys.len() > 1, f.locked, drawn::menu_of(f.keys.iter().map(String::as_str)), f.copy)))).flatten() else { return };
    unsafe {
        let mut add = |id: usize, text: &str, glyph: char, on: bool| {
            let _ = AppendMenuW(m, MF_STRING | if on { MF_CHECKED } else { MF_ENABLED }, GROUP_IDS + id, &windows::core::HSTRING::from(tr(text)));
            icons.set(m, (GROUP_IDS + id) as u32, false, glyph);
        };
        if !rows.is_empty() {
            for (i, (_, r)) in rows.iter().enumerate() {
                add(MENU_ROWS + i, &r.name, r.glyph, r.on);
            }
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
        }
        add(MENU_LOCK, batteryhub::i18n::n_("Lock position"), '\u{E72E}', locked);
        add(MENU_FULLSCREEN, FULLSCREEN_LABEL, '\u{E740}', hide_in_fullscreen());
        if merged {
            add(MENU_SPLIT, batteryhub::i18n::n_("Split apart"), '\u{E8C6}', false);
            add(MENU_HOME_ONE, batteryhub::i18n::n_("Return only this one"), ui::glyph::DOWN, false);
        }
        if copy {
            add(MENU_REMOVE, batteryhub::i18n::n_("Remove this copy"), '\u{E74D}', false);
        } else {
            add(MENU_DUPLICATE, batteryhub::i18n::n_("Duplicate"), '\u{E8C8}', false);
            add(MENU_HOME, batteryhub::i18n::n_("Return to the taskbar"), '\u{E7A7}', false);
        }
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
    }
}

/// A row of `append_group_items` was chosen: done here (true), or not one of them.
pub(super) fn group_command(id: usize) -> bool {
    if !is_group_id(id) {
        return false;
    }
    let h = MENU_FLOAT.load(std::sync::atomic::Ordering::Relaxed);
    if h != 0 {
        pick(HWND(h as *mut _), id - GROUP_IDS);
    }
    true
}

fn menu(hwnd: HWND) {
    let h = hwnd.0 as isize;
    if MENU_OPEN.load(std::sync::atomic::Ordering::SeqCst) || menu_up() {
        menu_later(hwnd);
        return;
    }
    let mut cursor = POINT::default();
    let _ = unsafe { GetCursorPos(&mut cursor) };
    let under = floats(|l| {
        let f = l.iter().find(|f| f.hwnd == h)?;
        let here = POINT { x: cursor.x - f.at.x, y: cursor.y - f.at.y };
        let hit = f.parts.iter().find(|p| here.x >= p.1.left && here.x < p.1.right && here.y >= p.1.top && here.y < p.1.bottom);
        hit.or(f.parts.first()).map(|p| (p.0.clone(), POINT { x: p.1.left, y: p.1.top }))
    });
    // The menu speaks of the widget under the mouse: its own taskbar widget when it has one.
    let from = under.as_ref().and_then(|u| with_app(|a| if drawn::draws(&u.0) { None } else { strip_of(a, &u.0) }).flatten());
    MENU_UNDER.set(under);
    MENU_FLOAT.store(h, std::sync::atomic::Ordering::Relaxed);
    unsafe { show_menu(Some(from.unwrap_or(hwnd))) };
    MENU_FLOAT.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// What a row of a loose widget's menu does.
fn pick(hwnd: HWND, id: usize) {
    let h = hwnd.0 as isize;
    let Some(origin) = floats(|l| l.iter().find(|f| f.hwnd == h).map(|f| f.origin)) else { return };
    match id {
        MENU_REMOVE => {
            floats(|l| l.retain(|f| f.hwnd != h));
            save();
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        MENU_DUPLICATE => duplicate(hwnd),
        MENU_HOME if origin.is_some() => {
            // Back to the place it was pulled from.
            fly_home(hwnd, origin.unwrap_or_default());
        }
        MENU_HOME => {
            let Some(bar) = with_app(|a| a.taskbar) else { return };
            let (mut br, mut r) = (RECT::default(), RECT::default());
            unsafe {
                let _ = GetWindowRect(bar, &mut br);
                let _ = GetWindowRect(hwnd, &mut r);
            }
            let (w, ht) = (r.right - r.left, r.bottom - r.top);
            fly_home(hwnd, POINT { x: on_screen(bar, (br.right - br.left) - w - (br.right - br.left) / 6, 0, w).x, y: br.top + (br.bottom - br.top - ht) / 2 });
        }
        MENU_SPLIT => split_apart(hwnd),
        MENU_FULLSCREEN => toggle_hide_in_fullscreen(),
        MENU_HOME_ONE => {
            if let Some((key, corner)) = MENU_UNDER.take() {
                home_one(hwnd, &key, corner);
            }
        }
        MENU_LOCK => {
            // A copy on another monitor goes by its original.
            floats(|l| {
                let of = l.iter().find(|f| f.hwnd == h).and_then(|f| f.auto).map_or(h, |a| a.0);
                l.iter_mut().filter(|f| f.hwnd == of).for_each(|f| f.locked = !f.locked);
            });
            save();
        }
        id => {
            let rows = floats(|l| l.iter().find(|f| f.hwnd == h).map(|f| drawn::menu_of(f.keys.iter().map(String::as_str)))).unwrap_or_default();
            rows.get(id.wrapping_sub(MENU_ROWS)).into_iter().for_each(drawn::chosen);
        }
    }
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let h = hwnd.0 as isize;
    let drag = || floats(|l| l.iter().find(|f| f.hwnd == h).and_then(|f| f.drag));
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
        match msg {
            WM_MENUSELECT => {
                menu_session::selection_changed(hwnd, wp, lp);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_MEASUREITEM | WM_DRAWITEM => LRESULT(handle_menu_message(hwnd, msg, wp, lp) as isize),
            WM_MENUCHAR => menu_session::select_row(hwnd, wp, lp).unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp)),
            WM_TIMER | WM_PACE => {
                if matches!(drag(), Some((_, true))) && !button_down() {
                    release_device(h, pt);
                    drop_here(hwnd, pt);
                } else if drag().is_some() {
                    // Not left to the mouse's messages: they stop when the window on the taskbar the
                    // button went down on is gone, as a device's is once the device is out of it.
                    SendMessageW(hwnd, WM_MOUSEMOVE, None, None);
                }
                if IsWindow(Some(hwnd)).as_bool() {
                    with_app(|a| draw(a, hwnd));
                }
                if msg == WM_PACE {
                    paced(h);
                }
                LRESULT(0)
            }
            // WM_MOUSEWHEEL
            0x020A if device_under(h, pt).is_some_and(|k| addon_host::device_wheel(&k, (wp.0 >> 16) as u16 as i16 > 0)) => LRESULT(0),
            // WM_MOUSELEAVE
            0x02A3 => {
                unhover();
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                hover_part(hwnd, pt);
                if pull_out(hwnd, pt) {
                    return LRESULT(0);
                }
                let mut onto = 0;
                let woke = floats(|l| {
                    let torn = l.iter().find(|f| f.hwnd == h).and_then(|f| f.torn);
                    let near: Vec<(isize, RECT)> = l
                        .iter()
                        // A hidden widget (switched off, away for a full-screen game) is no wall.
                        .filter(|o| o.hwnd != h && o.hwnd != 0 && o.size.0 > 0 && !matches!(o.anim, Some(Anim::Home(..))) && IsWindowVisible(HWND(o.hwnd as *mut _)).as_bool())
                        // A little room round each: two widgets do not touch.
                        .map(|o| (o.hwnd, RECT { left: o.at.x - APART, top: o.at.y - APART, right: o.at.x + o.size.0 + APART, bottom: o.at.y + o.size.1 + APART }))
                        .collect();
                    let Some(f) = l.iter_mut().find(|f| f.hwnd == h) else { return false };
                    if let Some((grab, _)) = f.drag {
                        let size = f.parts.iter().fold((0, 0), |s, p| (s.0.max(p.1.right), s.1.max(p.1.bottom)));
                        let raw = POINT { x: pt.x - grab.x, y: pt.y - grab.y };
                        // Just pulled out of another: free of it until there is room between them.
                        let mut near = near;
                        if let Some(i) = near.iter().position(|n| Some(n.0) == torn) {
                            let (r, d) = (near[i].1, JOIN_REACH + APART);
                            if raw.x < r.right + d && raw.x + size.0 > r.left - d && raw.y < r.bottom + d && raw.y + size.1 > r.top - d {
                                near.remove(i);
                            } else {
                                f.torn = None;
                            }
                        }
                        let others: Vec<RECT> = near.iter().map(|n| n.1).collect();
                        let mut next = if free_now() { raw } else { snapped(raw, f.at, size, work_area(pt)) };
                        // Whole on one monitor, the one the mouse is on: never across two.
                        let m = inside_monitor(pt);
                        next.x = next.x.clamp(m.left, (m.right - size.0).max(m.left));
                        next.y = next.y.clamp(m.top, (m.bottom - size.1).max(m.top));
                        // Never over another: it stays beside it. With the mouse on the other, that
                        // one lights up: let go there, the two become one window (a group).
                        // A little past its edge counts too: the held one is stopped beside it, so
                        // the mouse is often just short of it.
                        let reach = |r: &RECT| (pt.x - r.right).max(r.left - pt.x).max(0).pow(2) + (pt.y - r.bottom).max(r.top - pt.y).max(0).pow(2);
                        // The held window's own edge near the other's counts as much as the mouse: a
                        // widget held by its dots has the mouse far from its other side.
                        let edge = |r: &RECT| (next.x - r.right).max(r.left - next.x - size.0).max(0).pow(2) + (next.y - r.bottom).max(r.top - next.y - size.1).max(0).pow(2);
                        let near_of = |r: &RECT| if reach(r) <= (3 * JOIN_REACH).pow(2) { reach(r).min(edge(r)) } else { reach(r) };
                        onto = near.iter().filter(|n| near_of(&n.1) <= JOIN_REACH * JOIN_REACH).min_by_key(|n| near_of(&n.1)).map_or(0, |n| n.0);
                        // Over another it follows the mouse onto it (drawn small, the other lit up):
                        // pushed aside it would jump past it and never be let go there.
                        if onto == 0 {
                            next = keep_apart(next, size, &others);
                        }
                        // Pushed away from another it still does not leave the screen.
                        next.x = next.x.clamp(m.left, (m.right - size.0).max(m.left));
                        next.y = next.y.clamp(m.top, (m.bottom - size.1).max(m.top));
                        let caught = (next.x != raw.x && next.x != f.at.x, next.y != raw.y && next.y != f.at.y);
                        if caught.0 || caught.1 {
                            f.jelly = Some((Instant::now(), caught.0));
                        }
                        f.at = next;
                        return true;
                    }
                    let Some(held) = f.sorting.clone() else { return false };
                    let here = POINT { x: pt.x - f.at.x, y: pt.y - f.at.y };
                    let Some(keys) = sorted(&f.keys, &f.parts, &held, here) else { return false };
                    f.keys = keys;
                    true
                });
                aim(h, if matches!(drag(), Some(_)) { onto } else { 0 });
                // Drawn with the screen's next frame: a mouse says where it is up to 1000 times a second.
                if woke {
                    pace(h, Some(0));
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                unhover();
                press_device(h, pt);
                match drag() {
                    Some((_, false)) => drop_here(hwnd, pt),
                    Some(_) => {}
                    None => {
                        let Some((at, parts, locked)) = floats(|l| l.iter().find(|f| f.hwnd == h && !matches!(f.anim, Some(Anim::Home(..)))).map(|f| (f.at, f.parts.clone(), f.locked || f.auto.is_some()))) else { return LRESULT(0) };
                        let here = POINT { x: pt.x - at.x, y: pt.y - at.y };
                        let part = parts.iter().find(|p| PtInRect(&p.1, here).as_bool());
                        if let Some((key, r)) = part
                            && drawn::draws(key)
                            && with_app(|a| a.bar_target(a.taskbar).s).is_some_and(|s| drawn::press(key, drawn::CARD, (here.x - r.left, here.y - r.top), r.right - r.left, s))
                        {
                            return LRESULT(0);
                        }
                        // Locked: neither the window nor the widgets in it move.
                        let sort = part.filter(|_| parts.len() > 1 && !locked).map(|p| p.0.clone());
                        if locked {
                            return LRESULT(0);
                        }
                        floats(|l| {
                            for f in l.iter_mut().filter(|f| f.hwnd == h) {
                                match &sort {
                                    Some(key) => {
                                        f.sorting = Some(key.clone());
                                        f.front = Some(key.clone());
                                        let r = part.map_or(RECT::default(), |p| p.1);
                                        f.sort_grab = POINT { x: here.x - r.left, y: here.y - r.top };
                                    }
                                    None => f.drag = Some((here, true)),
                                }
                            }
                        });
                        // The one in the hand is over the others, the one it may join too.
                        if sort.is_none() {
                            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                        }
                        windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(hwnd);
                        SetTimer(Some(hwnd), 1, 15, None);
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                SetCursor(Some(LoadCursorW(None, IDC_ARROW).unwrap_or_default()));
                release_device(h, pt);
                if let Some((_, true)) = drag() {
                    drop_here(hwnd, pt);
                } else if floats(|l| l.iter_mut().find(|f| f.hwnd == h).and_then(|f| f.sorting.take())).is_some() {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
                    save();
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                if drag().is_none() {
                    menu(hwnd);
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                // A carried window stays in the hand while the button is down.
                if lp.0 != h && floats(|l| l.iter_mut().find(|f| f.hwnd == h).map(|f| (!matches!(f.drag, Some((_, true))) && f.drag.take().is_some()) | (f.sorting.take().is_some()))) == Some(true) {
                    save();
                }
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            // The move cursor only while something is being moved.
            WM_SETCURSOR => {
                let held = floats(|l| l.iter().any(|f| f.hwnd == h && (f.drag.is_some() || f.sorting.is_some())));
                SetCursor(Some(LoadCursorW(None, if held { IDC_SIZEALL } else { IDC_ARROW }).unwrap_or_default()));
                LRESULT(1)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_card_moves_between_a_window_and_the_taskbar_without_closing() {
        let window = HWND(77 as *mut _);
        let mut app = App::default();
        (app.card_anim.visible, app.card_anim.showing) = (true, true);
        HOVERED.set(Some((77, "dev:a".into())));
        // From the taskbar onto this window: the taskbar's away timer leaves the new card alone.
        let start = Instant::now();
        for s in [0, 5] {
            app.away_step_at(window, start + std::time::Duration::from_secs(s));
        }
        assert!(app.card_anim.showing && app.card_away.is_none());
        // Back onto the taskbar: this window's leave comes last and has no card to close.
        card_taken();
        assert!(!has_card(window) && HOVERED.take().is_none());
    }

    /// Let go before its window was there: it stays where it is, it does not follow the mouse on.
    #[test]
    fn a_widget_pulled_off_quickly_is_let_go() {
        if button_down() {
            return; // someone is using this mouse
        }
        for (frame, dragged, follows) in [(WM_TIMER, true, false), (WM_PACE, true, false), (WM_TIMER, false, true), (WM_PACE, false, true)] {
            floats(|l| l.clear());
            let hwnd = create().unwrap();
            with_app(|a| take(a, hwnd, "x".into(), SIZE { cx: 60, cy: 48 }, POINT { x: 300, y: 300 }, dragged));
            let at = || floats(|l| l[0].at);
            let was = (at().x, at().y);
            unsafe { SendMessageW(hwnd, frame, Some(WPARAM(1)), None) };
            assert_eq!(floats(|l| l.iter().any(|f| f.drag.is_some())), follows);
            // It goes to the mouse without a word from it.
            assert_eq!((at().x, at().y) != was, follows);
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        floats(|l| l.clear());
    }

    /// A level or an icon that changes off the taskbar is drawn frame by frame, not four times a second.
    #[test]
    fn what_changes_off_the_taskbar_is_drawn_smoothly() {
        let hwnd = create().unwrap();
        let key = "bt:smooth";
        let mut status = noise::tests::ult(84);
        status.key = key.into();
        floats(|l| *l = vec![Float { hwnd: hwnd.0 as isize, grip: 1.0, ..Float::new(vec![format!("dev:{key}")], POINT { x: 300, y: 300 }) }]);
        with_app(|a| {
            a.main = hwnd;
            a.devices.insert(key.into(), Tracked { status, seen: Instant::now(), reported: "x".into() });
        });
        let frames = |ms: u64| {
            let (until, mut at) = (Instant::now() + std::time::Duration::from_millis(ms), Vec::new());
            while Instant::now() < until {
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, Some(hwnd), 0, 0, PM_REMOVE) }.as_bool() {
                    at.push(Instant::now());
                    unsafe { DispatchMessageW(&m) };
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            at
        };
        with_app(|a| draw(a, hwnd));
        frames(1000);
        // It stands still: left alone but for the slow timer.
        let still = frames(500).len();
        assert!(still <= 3, "{still} frames of nothing");
        with_app(|a| a.devices.get_mut(key).unwrap().status.percent = 83);
        wake_own();
        let moving = frames(400);
        let worst = moving.windows(2).map(|w| (w[1] - w[0]).as_millis()).max();
        println!("still {still} in 500 ms, changing {} in 400 ms, longest gap {worst:?} ms", moving.len());
        assert!(moving.len() >= 12, "{} frames in 400 ms", moving.len());
        frames(700);
        let still = frames(500).len();
        assert!(still <= 3, "{still} frames after it was done");
        floats(Vec::clear);
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    /// Two widgets an add-on draws.
    fn drawn_ones() -> (String, String) {
        drawn::known(["music", "lyrics"].map(|key| drawn::Widget { key, id: "x", name: String::new(), draw: true, glyph: 'x', setting: None, card: None, device: None }).into());
        ("music".into(), "lyrics".into())
    }

    #[test]
    fn two_looks_are_mixed_and_stretched_in_whole_numbers() {
        assert_eq!((mix(0x1234_5678, 0xFFFF_FFFF, 0), mix(0x1234_5678, 0xFEDC_BA98, 256)), (0x1234_5678, 0xFEDC_BA98));
        assert_eq!(mix(0xFF00_FF00, 0x0000_0000, 128), 0x8000_8000);
        let img = [0xFF00_0000, 0xFFFF_FFFF, 0xFF00_0000, 0xFFFF_FFFF];
        assert_eq!(stretched(&img, 2, 2, 2, 2), img);
        let wide = stretched(&img, 2, 2, 4, 3);
        assert_eq!(wide.len(), 12);
        assert!(wide.chunks(4).all(|r| r[0] == img[0] && r[3] == img[1] && r[1] < r[2]), "{wide:x?}");
        let half = morphed((&img, 2, 2), (&[0xFF00_0000; 4], 2, 2), 0.5, None);
        assert_eq!((half.1, half.2, half.0[0], half.0[1]), (2, 2, 0xFF00_0000, 0xFF80_8080));
    }

    #[test]
    fn what_is_left_of_a_window_stays_in_place() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        let (song, words) = drawn_ones();
        // A card 200 x 80 at 400,100, the 300 px wide words under it or over it.
        let alone = [(song.clone(), r(0, 0, 200, 80))];
        let under = [(words.clone(), r(0, 86, 300, 186)), (song.clone(), r(50, 0, 250, 80))];
        let over = [(words.clone(), r(0, 0, 300, 100)), (song.clone(), r(50, 106, 250, 186))];
        let card = |((middle, edge, low), _): ((i32, i32, bool), (f32, f32)), size: (i32, i32), in_it: &RECT| {
            let at = POINT { x: (middle - size.0) / 2, y: if low { edge - size.1 } else { edge } };
            (at.x + in_it.left, at.y + in_it.top)
        };
        for (both, y) in [(&under, 100), (&over, 100 - 106)] {
            let gone = held_by(both, &alone, POINT { x: 350, y }, (300, 186)).expect("one went");
            assert_eq!(card(gone, (200, 80), &alone[0].1), (400, 100));
            let back = held_by(&alone, both, POINT { x: 400, y: 100 }, (200, 80)).expect("one came");
            assert_eq!(card(back, (300, 186), &both[1].1), (400, 100));
        }
        assert!(held_by(&under, &under, POINT::default(), (300, 186)).is_none());
        // Two others side by side keep their middle.
        let row = [("cpu".to_owned(), r(0, 0, 60, 40)), ("ram".to_owned(), r(60, 0, 120, 40))];
        assert_eq!(held_by(&row, &row[..1], POINT { x: 900, y: 10 }, (120, 40)).map(|h| h.0), Some((1920, 10, false)));
    }

    use super::*;

    #[test]
    fn what_joins_the_music_and_its_lyrics_goes_under_them() {
        let one = |key: &str, w: i32, h: i32| (vec![0xFF00_0000u32; (w * h) as usize], w, h, vec![(key.to_owned(), RECT { left: 0, top: 0, right: w, bottom: h })]);
        let (px, w, h, parts) = piled(vec![one("music", 200, 80), one("lyrics", 300, 100), one("cpu", 101, 40)], 6, &HashMap::new(), None);
        assert_eq!((w, h, px.len()), (300, 80 + 6 + 100 + 6 + 40, 300 * 232));
        let tops: Vec<(i32, i32)> = parts.iter().map(|p| (p.1.left, p.1.top)).collect();
        assert_eq!(tops, [(50, 0), (0, 86), (99, 192)]);
        // A level with another number of digits moves nothing else.
        assert!(stacked(&parts) && !stacked(&parts[2..]));
        assert_eq!(px[(83 * 300 + 150) as usize], 0x0100_0000);
    }

    #[test]
    fn the_plate_is_round_and_the_widget_lies_on_it() {
        let px = vec![0xFFFF_FFFFu32; 40 * 48];
        let (out, w, h, _) = row_on_plate(&mut vec![("cpu".into(), px, 40, 48)], 0.0, 1.0, false, &HashMap::new(), &Pose::default(), 0);
        assert_eq!((w, h), (56, 48));
        assert_eq!(out[0] >> 24, 0); // the corner is cut
        assert!(out[(24 * w + 3) as usize] >> 24 > 200); // the plate beside the widget
        assert_eq!(out[(24 * w + 28) as usize], 0xFFFF_FFFF); // the widget itself
    }

    #[test]
    fn a_widget_on_another_steps_out_by_the_nearest_way() {
        let q = RECT { left: 100, top: 100, right: 300, bottom: 200 };
        assert_eq!(way_out(RECT { left: 250, top: 120, right: 350, bottom: 170 }, q), Some((50, 0)));
        assert_eq!(way_out(RECT { left: 120, top: 190, right: 220, bottom: 240 }, q), Some((0, 10)));
        assert_eq!(way_out(RECT { left: 300, top: 100, right: 400, bottom: 150 }, q), None);
    }

    #[test]
    fn an_arrow_takes_a_widget_back_to_the_right() {
        // Moved to the left end, with the icons far on the right: the right arrow goes on.
        assert_eq!(next_place((0, 100), &[], &[(1000, 200)], 1900, 1, 8, 0), Some(900));
        assert_eq!(next_place((900, 100), &[], &[(1000, 200)], 1900, 1, 8, 0), Some(1200));
        assert_eq!(next_place((1200, 100), &[], &[(1000, 200)], 1900, 1, 8, 0), Some(1800));
        // A neighbour on the way is passed.
        assert_eq!(next_place((0, 100), &[(300, 100)], &[], 1900, 1, 8, 0), Some(400));
    }

    #[test]
    fn places_of_loose_widgets_are_remembered() {
        let text = "devices=100,-40,locked;cpu-temp\u{1f}dev:a=b=5,6";
        let list = parse(&format!("{text};broken;x=a,b"));
        assert_eq!(written(&list), text);
        assert!(list.iter().all(|f| f.grip == if f.locked { 0.0 } else { 1.0 }));
        assert_eq!(list[1].keys, ["cpu-temp", "dev:a=b"]);
        assert!(parse("").is_empty());
    }

    #[test]
    fn widgets_in_one_window_change_places() {
        let keys: Vec<String> = ["cpu", "mem", "music"].map(String::from).into();
        let at = |k: &str, l: i32, t: i32, r: i32| (k.to_owned(), RECT { left: l, top: t, right: r, bottom: t + 48 });
        let parts = [at("cpu", 0, 140, 60), at("mem", 60, 140, 160), at("music", 0, 0, 340)];
        let pt = |x, y| POINT { x, y };
        assert_eq!(sorted(&keys, &parts, "cpu", pt(130, 160)).unwrap(), ["mem", "cpu", "music"]);
        assert!(sorted(&keys, &parts, "cpu", pt(70, 160)).is_none());
        assert_eq!(sorted(&keys, &parts, "music", pt(30, 160)).unwrap(), ["music", "cpu", "mem"]);
        // The card on top, the plate under it: each goes over only past the other's middle.
        let keys: Vec<String> = ["music", "cpu"].map(String::from).into();
        let parts = [at("music", 0, 0, 340), at("cpu", 0, 54, 60)];
        assert!(sorted(&keys, &parts, "cpu", pt(30, 30)).is_none());
        assert_eq!(sorted(&keys, &parts, "cpu", pt(30, 20)).unwrap(), ["cpu", "music"]);
        assert!(sorted(&keys, &parts, "music", pt(30, 70)).is_none());
        assert_eq!(sorted(&keys, &parts, "music", pt(30, 85)).unwrap(), ["cpu", "music"]);
        // Three layers: the plate with the devices goes over the lyrics, the card stays on top.
        let keys: Vec<String> = ["music", "lyrics", "cpu", "mem"].map(String::from).into();
        let parts = [at("music", 0, 0, 340), at("lyrics", 0, 54, 340), at("cpu", 0, 108, 60), at("mem", 60, 108, 160)];
        assert!(sorted(&keys, &parts, "mem", pt(90, 90)).is_none());
        assert_eq!(sorted(&keys, &parts, "mem", pt(90, 70)).unwrap(), ["music", "cpu", "mem", "lyrics"]);
        assert_eq!(sorted(&keys, &parts, "music", pt(90, 90)).unwrap(), ["lyrics", "music", "cpu", "mem"]);
        // Already where the mouse says: nothing changes back.
        let keys: Vec<String> = ["cpu", "music"].map(String::from).into();
        assert!(sorted(&keys, &parts, "music", pt(30, 85)).is_none());
    }

    #[test]
    fn switching_a_widget_off_on_one_monitor_leaves_the_others() {
        let monitors: Vec<String> = ["0,0", "-1080,-441"].map(String::from).into();
        let off = switched(vec![], "cpu", "0,0", false, &monitors);
        assert_eq!(off, ["cpu@0,0"]);
        let off = switched(off, "cpu", "*", false, &monitors);
        assert_eq!(off, ["cpu@*"]);
        assert_eq!(switched(off.clone(), "cpu", "0,0", true, &monitors), ["cpu@-1080,-441"]);
        assert!(switched(off, "cpu", "*", true, &monitors).is_empty());
    }

    #[test]
    fn off_on_every_monitor_is_off() {
        let monitors = ["0,0".to_string(), "-1080,-564".to_string()];
        let one = switched(Vec::new(), "lyrics", "0,0", false, &monitors);
        assert!(!off_on_all(&one, "lyrics", &monitors));
        let both = switched(one, "lyrics", "-1080,-564", false, &monitors);
        assert!(off_on_all(&both, "lyrics", &monitors) && !off_on_all(&both, "music", &monitors));
        assert!(switched(both, "lyrics", "*", true, &monitors).is_empty());
    }

    #[test]
    fn the_arrows_move_a_widget_past_its_neighbour() {
        // Side by side: they change places, the row stays.
        let at = step_past((100, 60), (160, 100), 1, 8);
        assert_eq!(arrange(at, 60, &[(100, 60)], &[(160, 100)], &[], 1000, 8, None), (200, vec![100]));
        let at = step_past((160, 100), (100, 60), -1, 8);
        assert_eq!(arrange(at, 100, &[(160, 100)], &[(100, 60)], &[], 1000, 8, None), (100, vec![200]));
        // Across the icons: to the far side of the neighbour there.
        let at = step_past((10, 60), (800, 100), 1, 8);
        let (slot, others) = arrange(at, 60, &[(10, 60)], &[(800, 100)], &[(400, 600)], 1000, 8, None);
        assert!(slot >= others[0] + 100 || slot + 60 <= others[0]);
        assert!(slot >= 600);
    }

    #[test]
    fn a_lone_widget_goes_to_the_ends_and_beside_the_icons() {
        let icons = [(800, 300)];
        let go = |x, step| next_place((x, 100), &[], &icons, 1800, step, 8, 0);
        assert_eq!(go(1700, -1), Some(1100));
        assert_eq!(go(1100, -1), Some(700));
        assert_eq!(go(700, -1), Some(0));
        assert_eq!(go(0, -1), None);
        assert_eq!(go(0, 1), Some(700));
        assert_eq!(go(1100, 1), Some(1700));
        // A free place before the neighbour comes first.
        assert_eq!(next_place((1700, 100), &[(100, 100)], &icons, 1800, -1, 8, 0), Some(1100));
    }

    #[test]
    fn a_snapped_widget_is_known_by_its_place() {
        let area = RECT { left: 0, top: 0, right: 1000, bottom: 600 };
        let zone = |x: i32, w: i32| snapped_zone(POINT { x, y: 100 }, (w, 50), area);
        assert_eq!(zone(16, 200), Some((0, 16)));
        assert_eq!(zone(1000 - 16 - 200, 200), Some((2, 984)));
        assert_eq!(zone(400, 200), Some((1, 1000)));
        assert_eq!(zone(300, 200), None);
    }

    #[test]
    fn a_widget_stops_in_front_of_another() {
        let other = [RECT { left: 100, top: 0, right: 200, bottom: 50 }];
        let at = |x, y| keep_apart(POINT { x, y }, (60, 40), &other);
        assert_eq!((at(10, 0).x, at(10, 0).y), (10, 0));
        assert_eq!(at(70, 5).x, 40);
        assert_eq!(at(180, 5).x, 200);
        assert_eq!(at(120, 40).y, 50);
    }

    #[test]
    fn snapping_holds_on_and_lets_go() {
        let area = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        let go = |x, was| snapped(POINT { x, y: 500 }, POINT { x: was, y: 500 }, (300, 100), area).x;
        assert_eq!(go(860, 700), 810);
        assert_eq!(go(880, 700), 880);
        assert_eq!(go(890, 810), 810);
        assert_eq!(go(905, 810), 905);
    }

    #[test]
    fn a_widget_half_over_another_counts_as_on_it() {
        let r = |x| RECT { left: x, top: 0, right: x + 100, bottom: 50 };
        assert!(overlap(r(0), r(60)) >= 0.2);
        assert_eq!(overlap(r(0), r(200)), 0.0);
    }

    #[test]
    fn the_spring_arrives_and_stops() {
        let (mut vis, mut speed) = ((0.0, 0.0), (0.0, 0.0));
        let mut far: f32 = 0.0;
        for _ in 0..960 {
            (vis, speed) = spring(vis, speed, POINT { x: 100, y: 0 });
            far = far.max(vis.0);
        }
        assert!((vis.0 - 100.0).abs() < 0.6 && speed.0.abs() < 0.5);
        assert!(far < 112.0, "{far}");
    }

    #[test]
    fn a_copy_stands_on_the_other_monitor_as_the_original_does() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        let (wide, tall) = (r(0, 0, 1920, 1032), r(-1080, -564, 0, 1308));
        let of = |x, y, size| {
            let p = carried_over(POINT { x, y }, size, wide, tall, size);
            (p.x, p.y)
        };
        // The top edge and the middle, for one widget and for a tall window of several.
        assert_eq!(of(752, 16, (416, 188)), (-748, -548));
        assert_eq!(of(860, 16, (200, 60)), (-640, -548));
        // The far corner, and one over the taskbar.
        assert_eq!(of(1488, 828, (416, 188)), (-432, 1104));
        assert_eq!(of(16, 1000, (100, 48)), (-1064, 1244));
        // Wider than the other monitor: from its edge.
        assert_eq!(carried_over(POINT { x: 700, y: 16 }, (1200, 60), wide, tall, (1200, 60)).x, -1064);
    }

    #[test]
    fn copies_of_widgets_side_by_side_stand_side_by_side() {
        let (wide, tall) = (RECT { left: 0, top: 0, right: 1920, bottom: 1032 }, RECT { left: -1080, top: -564, right: 0, bottom: 1308 });
        let r = |x: i32, y: i32, w: i32, h: i32| RECT { left: x, top: y, right: x + w, bottom: y + h };
        // A player with a mouse right of it and a chip under it, and one far away.
        let was = [r(600, 900, 358, 68), r(970, 920, 90, 48), r(600, 976, 80, 40), r(1700, 16, 100, 40)];
        assert_eq!(together(&was), [vec![0, 1, 2], vec![3]]);
        let (block, at) = as_one(&was[..3], &[(344, 68), (76, 48), (66, 40)], wide, tall);
        // The grips are gone (14 px each), the gaps are as they were.
        assert_eq!(at.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>(), [(0, 0), (356, 20), (0, 76)]);
        assert_eq!((block.right - block.left, block.bottom - block.top), (432, 116));
        // It stood on the lower edge, and does there.
        assert_eq!(block.bottom, tall.bottom - SNAP_EDGE);
        // One alone goes as it always did.
        let (one, _) = as_one(&was[3..], &[(86, 40)], wide, tall);
        let p = carried_over(POINT { x: 1700, y: 16 }, (100, 40), wide, tall, (86, 40));
        assert_eq!((one.left, one.top), (p.x, p.y));
    }

    #[test]
    fn a_widget_put_in_a_corner_is_found_there() {
        let area = RECT { left: -1080, top: -564, right: 0, bottom: 1308 };
        for spot in 0..6 {
            let at = at_spot(spot, (301, 84), area);
            assert_eq!(spot_of(at, (301, 84), area), Some(spot));
            assert_eq!(spot_of(POINT { x: at.x, y: at.y + 9 }, (301, 84), area), None);
        }
    }

    #[test]
    fn what_is_left_when_one_is_taken_out_stays_on_the_screen() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        let at = |k: &str, x: i32, w: i32| (k.to_owned(), r(x, 0, x + w, 48));
        let row = [at("a", 22, 60), at("b", 82, 100), at("c", 182, 60)];
        // The first one taken: the window begins where the second one is.
        assert_eq!(left_by(&row, &[at("b", 22, 100), at("c", 122, 60)]), (60, 0));
        // The middle or the last one: the first stays, so does the window.
        assert_eq!(left_by(&row, &[at("a", 22, 60), at("c", 82, 60)]), (0, 0));
        assert_eq!(left_by(&row, &row[..2]), (0, 0));
    }

    #[test]
    fn the_light_goes_round_the_shape_and_not_over_it() {
        // A disc of 20 px in the middle of 80 x 80.
        let inside = |x: i32, y: i32| ((x - 40).pow(2) + (y - 40).pow(2)) < 400;
        let mut px: Vec<u32> = (0..80 * 80).map(|i| if inside(i % 80, i / 80) { 0xFF20_2020 } else { 0 }).collect();
        halo(&mut px, 80, 80, 1.0, 1.0, 0.0);
        assert_eq!(px[40 * 80 + 40], 0xFF20_2020);
        // Three pixels off the disc it shines above as well as at the side the light is at.
        assert!(px[18 * 80 + 40] >> 24 > 60 && px[40 * 80 + 62] >> 24 > px[18 * 80 + 40] >> 24);
        assert_eq!(px[0], 0);
    }

    #[test]
    fn neighbours_close_the_hole() {
        // Three in a row near the left end, the middle one leaves: the right one moves up to the first.
        assert_eq!(closed(&[(0, 100), (210, 100)], (104, 100), 2000, 16), [(1, 104)]);
        // Near the clock it is the left one that moves.
        assert_eq!(closed(&[(1600, 100), (1808, 100)], (1704, 100), 2000, 16), [(0, 1704)]);
        // One standing apart stays.
        assert!(closed(&[(600, 100)], (104, 100), 2000, 16).is_empty());
    }
}
