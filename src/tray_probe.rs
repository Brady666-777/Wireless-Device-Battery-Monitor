//! Where the notification-area items (clock, bell...) start on a Windows 11 taskbar that has no
//! window for them. Windows 11 draws the secondary taskbars' clock in XAML, so there is no
//! `ClockButton` window to place the widget against; UI Automation still exposes those items
//! (automation id `SystemTrayIcon`) with their screen rectangles.
//!
//! UI Automation is asked from a worker thread (the widget's own window is a child of the taskbar,
//! so asking from the UI thread could wait on itself), and only when a taskbar is new, moved or
//! resized, when `taskbars_changed` says the main taskbar's notification area changed (the
//! notification bell appears on every taskbar at once and moves the clock), and every minute. The answer is
//! kept as a distance from the taskbar's right end, so it stays right while the taskbar is checked
//! again after a move or resize. When an answer arrives, `notify` gets `msg` so the widget can be
//! placed at once.
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::core::{BOOL, w};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Accessibility::{
    AutomationElementMode_None, CUIAutomation, IUIAutomation, IUIAutomationElement, TreeScope_Descendants, UIA_AutomationIdPropertyId,
    UIA_BoundingRectanglePropertyId, UIA_ClassNamePropertyId, UIA_IsOffscreenPropertyId, UIA_NamePropertyId, UIA_PROPERTY_ID, UIA_ProcessIdPropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, FindWindowExW, FindWindowW, GWL_EXSTYLE, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WS_EX_LAYOUTRTL};

const REFRESH: Duration = Duration::from_secs(60);
/// The same after a check that did not tell.
const RETRY: Duration = Duration::from_secs(5);
/// A first answer normally takes well under a second; after this, give up waiting for it.
const FIRST_WAIT: Duration = Duration::from_secs(2);
const TRAY_ID: &str = "SystemTrayIcon";
/// A couple of pixels of slack for rounded UI Automation rectangles.
const EDGE_TOLERANCE: i32 = 2;

/// Whether `bar` runs from right to left (Arabic, Hebrew Windows): its clock is at the left end. A
/// taskbar of another monitor is as the main one; before Explorer has laid the notification area
/// out, its window's layout tells. Every place worked out asks many times over: looked at once in a
/// placement tick.
pub fn mirrored(bar: HWND) -> bool {
    thread_local!(static SEEN: std::cell::RefCell<HashMap<isize, (Instant, bool)>> = Default::default());
    let id = bar.0 as isize;
    if let Some(known) = SEEN.with_borrow(|s| s.get(&id).filter(|k| k.0.elapsed() < Duration::from_millis(900)).map(|k| k.1)) {
        return known;
    }
    let now = clock_at_the_left(bar);
    SEEN.with_borrow_mut(|s| {
        s.retain(|_, k| k.0.elapsed().as_secs() < 60);
        s.insert(id, (Instant::now(), now));
    });
    now
}

fn clock_at_the_left(bar: HWND) -> bool {
    unsafe {
        let mut on = bar;
        let tray = FindWindowExW(Some(on), None, w!("TrayNotifyWnd"), None).or_else(|e| {
            on = FindWindowW(w!("Shell_TrayWnd"), None).map_err(|_| e)?;
            FindWindowExW(Some(on), None, w!("TrayNotifyWnd"), None)
        });
        let (mut b, mut t) = (RECT::default(), RECT::default());
        if GetWindowRect(on, &mut b).is_err() || b.right - b.left <= b.bottom - b.top {
            return false;
        }
        match tray {
            Ok(tray) if GetWindowRect(tray, &mut t).is_ok() && t.right > t.left => t.left - b.left < b.right - t.right,
            _ => GetWindowLongW(bar, GWL_EXSTYLE) as u32 & WS_EX_LAYOUTRTL.0 != 0,
        }
    }
}

/// The screen rectangle `r` as `bar` counts: from the end Start is at to the clock. The same one
/// unless the taskbar is `mirrored`; twice is the real one again.
pub fn flipped(bar: HWND, r: RECT) -> RECT {
    if !mirrored(bar) {
        return r;
    }
    let mut b = RECT::default();
    let _ = unsafe { GetWindowRect(bar, &mut b) };
    flip(b, r)
}

fn flip(bar: RECT, r: RECT) -> RECT {
    RECT { left: bar.left + bar.right - r.right, right: bar.left + bar.right - r.left, ..r }
}

/// Leftmost (topmost on a vertical taskbar) *visible* `SystemTrayIcon` rectangle that actually lies
/// on `bar`. Windows 11 can expose collapsed or off-screen tray icons with rectangles far from the
/// clock; treating one of those as the start of the notification area would make the widget think
/// there is no room beside a taskbar that has plenty.
fn best_tray_edge(rects: &[(RECT, bool)], bar: RECT, vertical: bool) -> Option<i32> {
    rects
        .iter()
        .filter(|(_, offscreen)| !offscreen)
        .map(|(b, _)| b)
        .filter(|b| b.right > b.left && b.bottom > b.top)
        .filter(|b| {
            if vertical {
                b.top < bar.bottom && b.bottom > bar.top
                    && b.left >= bar.left - EDGE_TOLERANCE
                    && b.right <= bar.right + EDGE_TOLERANCE
            } else {
                b.left < bar.right && b.right > bar.left
                    && b.top >= bar.top - EDGE_TOLERANCE
                    && b.bottom <= bar.bottom + EDGE_TOLERANCE
            }
        })
        .map(|b| if vertical { b.top } else { b.left })
        .min()
}

/// What is known after a check found `from_right`: one that failed (Explorer was busy) keeps the edge
/// known before, or the widgets of that taskbar would jump to an estimate or find no room.
fn answered(old: Option<&Entry>, bar: (i32, i32, i32, i32), from_right: Option<i32>) -> Entry {
    let before = old.filter(|e| e.bar == bar).and_then(|e| e.from_right);
    Entry { bar, from_right: from_right.or(before), at: Instant::now(), dirty: false, failed: from_right.is_none() }
}

/// Where a taskbar's notification area begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEdge {
    /// Screen x of the first notification-area item (screen y on a vertical taskbar).
    Known(i32),
    /// First check still running: keep the widget hidden for now.
    Pending,
    /// UI Automation did not tell: use an estimate.
    Unknown,
}

struct Entry {
    bar: (i32, i32, i32, i32),
    /// Distance of the first item from the taskbar's right end (bottom end when vertical).
    from_right: Option<i32>,
    at: Instant,
    /// Check again at the next call (the answer is kept until then).
    dirty: bool,
    /// The last check did not tell: the next one comes sooner.
    failed: bool,
}

#[derive(Default)]
struct Cache {
    known: HashMap<isize, Entry>,
    /// First request for a taskbar not answered yet.
    asked: HashMap<isize, Instant>,
    /// Notification-area icons seen on each taskbar. Windows 11's privacy indicators (microphone,
    /// location, camera) come and go without moving `TrayNotifyWnd`; when that set changes, every
    /// cached tray edge must be checked again.
    tray: HashMap<isize, Vec<(i32, i32)>>,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
static BUSY: AtomicBool = AtomicBool::new(false);

/// Where the notification area of `bar` (screen rectangle `bar_rect`) begins: its left edge, or its
/// top edge on a vertical taskbar. Starts a background check when the answer is missing, stale, or
/// the taskbar changed.
pub fn tray_left(bar: HWND, bar_rect: RECT, notify: HWND, msg: u32) -> TrayEdge {
    let key = bar.0 as isize;
    let r = (bar_rect.left, bar_rect.top, bar_rect.right, bar_rect.bottom);
    let vertical = r.3 - r.1 > r.2 - r.0;
    // The axis along the taskbar: (start, end) of the bar on it.
    let (lo, hi) = if vertical { (r.1, r.3) } else { (r.0, r.2) };
    let (edge, stale) = {
        let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let c = g.get_or_insert_with(Cache::default);
        match c.known.get(&key) {
            Some(e) => (e.from_right.map_or(TrayEdge::Unknown, |d| TrayEdge::Known(hi - d)), e.dirty || e.bar != r || e.at.elapsed() >= if e.failed { RETRY } else { REFRESH }),
            None => {
                let since = *c.asked.entry(key).or_insert_with(Instant::now);
                (if since.elapsed() < FIRST_WAIT { TrayEdge::Pending } else { TrayEdge::Unknown }, true)
            }
        }
    };
    if stale && !BUSY.swap(true, Ordering::SeqCst) {
        let notify = notify.0 as isize;
        std::thread::spawn(move || {
            let from_right = probe(key, bar_rect, vertical).filter(|x| *x > lo && *x < hi).map(|x| hi - x);
            {
                let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
                let c = g.get_or_insert_with(Cache::default);
                let entry = answered(c.known.get(&key), r, from_right);
                c.known.insert(key, entry);
                c.known.retain(|_, e| e.at.elapsed() < REFRESH * 4);
                c.asked.remove(&key);
            }
            BUSY.store(false, Ordering::SeqCst);
            unsafe {
                let _ = PostMessageW(Some(HWND(notify as *mut _)), msg, WPARAM(0), LPARAM(0));
            }
        });
    }
    edge
}

/// The main taskbar's notification area changed size (e.g. the notification bell appeared or the
/// date got longer): check every taskbar again, keeping the current answers until then.
pub fn taskbars_changed() {
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = g.as_mut() {
        for e in c.known.values_mut() {
            e.dirty = true;
        }
    }
}

/// The class of the window holding the XAML content of a Windows 11 taskbar.
const ISLAND: windows::core::PCWSTR = w!("Windows.UI.Composition.DesktopWindowContentBridge");

/// Every element under the window `from` with `props` fetched in the same call: asking element by
/// element makes a call into Explorer for each value.
unsafe fn descendants(uia: &IUIAutomation, from: HWND, props: &[UIA_PROPERTY_ID]) -> windows::core::Result<Vec<IUIAutomationElement>> {
    unsafe {
        let cache = uia.CreateCacheRequest()?;
        for &p in props {
            cache.AddProperty(p)?;
        }
        // Only the fetched values are read, so no live reference per element is needed.
        cache.SetAutomationElementMode(AutomationElementMode_None)?;
        let all = uia.ElementFromHandle(from)?.FindAllBuildCache(TreeScope_Descendants, &uia.CreateTrueCondition()?, &cache)?;
        (0..all.Length()?).map(|i| all.GetElement(i)).collect()
    }
}

/// The elements of the taskbar `bar`, and whether they come from its XAML island alone. Windows 11
/// keeps its buttons there, and searching only the island takes a third of the CPU time of the
/// whole taskbar window, whose old child windows are the slow part. A taskbar whose island shows
/// neither buttons nor notification icons (Windows 10, replaced or hidden) is searched whole.
unsafe fn taskbar_elements(uia: &IUIAutomation, bar: HWND, props: &[UIA_PROPERTY_ID]) -> windows::core::Result<(Vec<IUIAutomationElement>, bool)> {
    unsafe {
        if let Ok(island) = FindWindowExW(Some(bar), None, ISLAND, None)
            && let Ok(found) = descendants(uia, island, props)
            && found.iter().any(|e| {
                let id = e.CachedAutomationId().map(|s| s.to_string()).unwrap_or_default();
                id == "StartButton" || id == TRAY_ID || id.starts_with("SystemTray")
            })
        {
            return Ok((found, true));
        }
        Ok((descendants(uia, bar, props)?, false))
    }
}

/// A window of another running BatteryHub: no obstacle, as in `probe_items`.
fn another_batteryhubs(h: HWND) -> bool {
    let mut class = [0u16; 16];
    let n = unsafe { windows::Win32::UI::WindowsAndMessaging::GetClassNameW(h, &mut class) }.max(0) as usize;
    String::from_utf16_lossy(&class[..n]).starts_with("BatteryHub")
}

/// Screen rectangles of other programs' windows anywhere inside the taskbar `bar` (meters and other
/// widgets): the island's elements don't include them.
fn foreign_windows(bar: HWND) -> Vec<RECT> {
    unsafe extern "system" fn each(h: HWND, found: LPARAM) -> BOOL {
        unsafe {
            let (taskbar_process, out) = &mut *(found.0 as *mut (u32, Vec<RECT>));
            let mut process = 0;
            GetWindowThreadProcessId(h, Some(&mut process));
            let mut r = RECT::default();
            if process != *taskbar_process && process != std::process::id() && IsWindowVisible(h).as_bool() && GetWindowRect(h, &mut r).is_ok() && !another_batteryhubs(h) {
                out.push(r);
            }
            true.into()
        }
    }
    let mut found = (0u32, Vec::new());
    unsafe {
        GetWindowThreadProcessId(bar, Some(&mut found.0));
        let _ = EnumChildWindows(Some(bar), Some(each), LPARAM(&mut found as *mut _ as isize));
    }
    found.1
}

/// Leftmost (topmost when `vertical`) `SystemTrayIcon` element under the taskbar window `bar`.
fn probe(bar: isize, bar_rect: RECT, vertical: bool) -> Option<i32> {
    let mirrored = mirrored(HWND(bar as *mut _));
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let found = (|| -> windows::core::Result<Option<i32>> {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let (all, _) = taskbar_elements(&uia, HWND(bar as *mut _), &[UIA_AutomationIdPropertyId, UIA_IsOffscreenPropertyId, UIA_BoundingRectanglePropertyId])?;
            let mut rects = Vec::new();
            let seen = |r: RECT| if mirrored { flip(bar_rect, r) } else { r };
            for e in all {
                if e.CachedAutomationId().map(|s| s.to_string()).unwrap_or_default() != TRAY_ID {
                    continue;
                }
                let offscreen = e.CachedIsOffscreen().map(|v| v.as_bool()).unwrap_or(false);
                rects.push((seen(e.CachedBoundingRectangle()?), offscreen));
            }
            Ok(best_tray_edge(&rects, bar_rect, vertical))
        })();
        if init {
            CoUninitialize();
        }
        found.ok().flatten()
    }
}

// ---- the taskbar's left end ("Widget position: left") ------------------------------------------

/// How often the items at the taskbar's left end are checked again (task buttons come and go).
const LEFT_REFRESH: Duration = Duration::from_secs(2);

struct LeftEntry {
    bar: (i32, i32, i32, i32),
    /// The taskbar's items (left, right), screen x.
    items: Vec<(i32, i32)>,
    /// Those of them that are the Windows Widgets (weather) button, which can sit next to the
    /// notification area.
    widgets: Vec<(i32, i32)>,
    at: Instant,
    /// LEFT_GEN when it was checked.
    generation: u32,
}

static LEFT: Mutex<Option<HashMap<isize, LeftEntry>>> = Mutex::new(None);
/// Taskbars being checked right now (one worker per taskbar).
static LEFT_BUSY: Mutex<Option<std::collections::HashSet<isize>>> = Mutex::new(None);
/// Raised by left_refresh_soon: answers from an earlier generation are checked again at once.
static LEFT_GEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Makes the next left_content_end of every taskbar check it again (a window opened or closed).
pub fn left_refresh_soon() {
    LEFT_GEN.fetch_add(1, Ordering::SeqCst);
}

/// Screen x right after the items that start at the taskbar's left end: Start, search, task view
/// and the task buttons when they are aligned left, or the widgets (weather) button when the task
/// buttons are centred; the taskbar's own left edge when nothing starts there. None until the
/// first answer (then `notify` gets `msg`). Horizontal taskbars only.
pub fn left_content_end(bar: HWND, bar_rect: RECT, notify: HWND, msg: u32) -> Option<i32> {
    items(bar, bar_rect, notify, msg, LEFT_REFRESH).map(|v| left_chain_end(&v, bar_rect.left, bar_rect.bottom - bar_rect.top))
}

/// Screen x right after the task buttons, wherever they are: the run at the taskbar's left end
/// (Start and the task buttons when the icons are aligned left), or with `centred` icons the run
/// that starts at the first item after it (see first_item_start). `bar_left` when there are none.
pub fn task_buttons_end(items: &[(i32, i32)], bar_left: i32, bar_h: i32, centred: bool) -> i32 {
    let chain = left_chain_end(items, bar_left, bar_h);
    if !centred {
        return chain;
    }
    let start = first_item_start(items, bar_left, bar_h, i32::MAX, &[]);
    let after: Vec<(i32, i32)> = items.iter().copied().filter(|&(l, _)| l >= start).collect();
    left_chain_end(&after, start, bar_h).max(chain)
}

/// The taskbar's items (left, right), screen x, with where its task buttons end (see
/// task_buttons_end). None until the first answer (then `notify` gets `msg`). Horizontal
/// taskbars only.
pub fn items_and_buttons_end(bar: HWND, bar_rect: RECT, notify: HWND, msg: u32, max_age: Duration, centred: bool) -> Option<(Vec<(i32, i32)>, i32)> {
    items(bar, bar_rect, notify, msg, max_age).map(|v| {
        let end = task_buttons_end(&v, bar_rect.left, bar_rect.bottom - bar_rect.top, centred);
        (v, end)
    })
}

/// Screen x right after the last of the taskbar's items before `limit` (the notification area):
/// the end of the task buttons wherever they are (left or centred). The Windows Widgets button
/// and items overlapping `exclude` (other programs' widgets, screen x) don't count. None until the
/// first answer.
pub fn icons_end(bar: HWND, bar_rect: RECT, limit: i32, exclude: &[(i32, i32)], notify: HWND, msg: u32) -> Option<i32> {
    let v = items(bar, bar_rect, notify, msg, LEFT_REFRESH)?;
    let mut skip = LEFT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&(bar.0 as isize))).map(|e| e.widgets.clone()).unwrap_or_default();
    skip.extend_from_slice(exclude);
    Some(last_item_end(&v, bar_rect.left, limit, &skip))
}

/// Whether a taskbar element (automation id, class) is the Windows Widgets button.
fn is_widgets_button(id: &str, class: &str) -> bool {
    matches!(id, "WidgetsButton" | "AugmentedEntryPointButton") || matches!(class, "AugmentedEntryPointButton" | "Taskbar.AugmentedEntryPointButton")
}

/// Screen x where the taskbar's icons start: the first item after the items at the taskbar's left
/// end (with centred icons, the first centred one), before `limit`; items over `exclude` don't
/// count. None until the first answer.
pub fn icons_start(bar: HWND, bar_rect: RECT, limit: i32, exclude: &[(i32, i32)], notify: HWND, msg: u32) -> Option<i32> {
    items(bar, bar_rect, notify, msg, LEFT_REFRESH).map(|v| first_item_start(&v, bar_rect.left, bar_rect.bottom - bar_rect.top, limit, exclude))
}

/// The left end of the first item after the run at the taskbar's left end (see left_chain_end)
/// and before `limit`, skipping those over `exclude`; the end of that run when there is none.
pub fn first_item_start(items: &[(i32, i32)], bar_left: i32, bar_h: i32, limit: i32, exclude: &[(i32, i32)]) -> i32 {
    let chain = left_chain_end(items, bar_left, bar_h);
    items
        .iter()
        .filter(|&&(l, r)| l >= chain && r <= limit && r > l && !exclude.iter().any(|&(a, b)| l < b && r > a))
        .map(|&(l, _)| l)
        .min()
        .unwrap_or(chain)
}

/// The right end of the last item ending at or before `limit`, skipping those over `exclude`;
/// `bar_left` when there is none.
pub fn last_item_end(items: &[(i32, i32)], bar_left: i32, limit: i32, exclude: &[(i32, i32)]) -> i32 {
    items
        .iter()
        .filter(|&&(l, r)| r <= limit && r > l && !exclude.iter().any(|&(a, b)| l < b && r > a))
        .map(|&(_, r)| r)
        .max()
        .unwrap_or(bar_left)
}

/// Whether the span `x0..x1` (screen x) of the taskbar `bar` is free of its items (task buttons,
/// Start, search, widgets...): Some(false) when the widget would cover one of them. None while
/// waiting for the first answer or for a fresh check of an overlap. Checked again after `max_age`,
/// and after `left_refresh_soon` (a window opened or closed). Horizontal taskbars only.
///
/// `shown`: the widget is on this taskbar now. It is then hidden only on a fresh answer: an
/// older one is checked again first (the widget got wider, or an item was there only for a
/// moment), and the widget stays meanwhile, instead of being hidden until `max_age` is up.
#[allow(clippy::too_many_arguments)]
pub fn room(bar: HWND, bar_rect: RECT, x0: i32, x1: i32, notify: HWND, msg: u32, max_age: Duration, shown: bool) -> Option<bool> {
    let v = items(bar, bar_rect, notify, msg, max_age)?;
    if has_room(&v, x0, x1) {
        return Some(true);
    }
    let blockers: Vec<_> = v.iter().filter(|&&(l, r)| l < x1 && r > x0).collect();
    let key = bar.0 as isize;
    let generation = LEFT_GEN.load(Ordering::SeqCst);
    let checked = LEFT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&key)).map(|e| (e.at.elapsed(), e.generation == generation));
    if let Some((age, current)) = checked {
        if overlap_needs_confirmation(shown, age, current) {
            if current {
                crate::util::debug_log(|| format!("room {x0}..{x1}: covers {blockers:?} ({}s old), checking again", age.as_secs()));
                left_refresh_soon();
                let _ = items(bar, bar_rect, notify, msg, max_age);
            }
            // A recheck cannot clear a known overlap, or each refresh would restart the grace period.
            return None;
        }
        // Hidden for lack of room: checked again every few seconds (not only after `max_age`), so
        // something that covered the place only for a moment doesn't hide the widget for a minute.
        if !shown && current && age > ROOM_HIDDEN_RECHECK {
            left_refresh_soon();
            let _ = items(bar, bar_rect, notify, msg, max_age);
        }
    }
    crate::util::debug_log(|| format!("room {x0}..{x1}: no room (shown={shown}), covers {blockers:?}"));
    Some(false)
}

fn overlap_needs_confirmation(shown: bool, age: Duration, current: bool) -> bool {
    shown && (age > ROOM_CONFIRM || !current)
}

/// How often a widget hidden for lack of room checks again whether it fits (see `room`).
const ROOM_HIDDEN_RECHECK: Duration = Duration::from_secs(5);

/// How recent a "no room" answer must be to hide a widget that is shown (see `room`).
const ROOM_CONFIRM: Duration = Duration::from_secs(3);

/// No item overlaps `x0..x1`.
pub fn has_room(items: &[(i32, i32)], x0: i32, x1: i32) -> bool {
    !items.iter().any(|&(l, r)| l < x1 && r > x0)
}

/// The taskbar's items (left, right) in screen x, from UI Automation on a worker thread (one per
/// taskbar); None until the first answer, then `notify` gets `msg` whenever they change.
fn items(bar: HWND, bar_rect: RECT, notify: HWND, msg: u32, max_age: Duration) -> Option<Vec<(i32, i32)>> {
    let key = bar.0 as isize;
    let r = (bar_rect.left, bar_rect.top, bar_rect.right, bar_rect.bottom);
    let generation = LEFT_GEN.load(Ordering::SeqCst);
    let (known, stale) = {
        let mut g = LEFT.lock().unwrap_or_else(|e| e.into_inner());
        let m = g.get_or_insert_with(HashMap::new);
        match m.get(&key) {
            Some(e) if same_bar(e.bar, r) => (Some(e.items.clone()), e.at.elapsed() >= max_age || e.generation != generation),
            _ => (None, true),
        }
    };
    let start = stale && LEFT_BUSY.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(key);
    if start {
        let notify = notify.0 as isize;
        std::thread::spawn(move || {
            let probe = || {
                let (mut labelled, mut tray, widgets) = probe_items(key).unwrap_or_default();
                labelled.sort();
                tray.sort();
                (labelled, tray, widgets)
            };
            let spans = |l: &[(i32, i32, _)]| l.iter().map(|&(l, r, _)| (l, r)).collect::<Vec<_>>();
            let (mut labelled, mut tray, mut widgets) = probe();
            // The icons slide (and overshoot) when one comes or goes: a widget that followed an
            // answer from the middle of that bounced. Something moved: look until it stands still.
            let known = LEFT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&key)).map(|e| e.items.clone());
            if known.is_some_and(|k| k != spans(&labelled)) {
                for _ in 0..8 {
                    std::thread::sleep(Duration::from_millis(150));
                    let next = probe();
                    let still = spans(&next.0) == spans(&labelled);
                    (labelled, tray, widgets) = next;
                    if still {
                        break;
                    }
                }
            }
            let blind = labelled.is_empty() && tray.is_empty();
            let changed = {
                let mut g = LEFT.lock().unwrap_or_else(|e| e.into_inner());
                let m = g.get_or_insert_with(HashMap::new);
                let old = m.get(&key).filter(|o| same_bar(o.bar, r)).map(|o| (o.items.clone(), o.widgets.clone()));
                let items = settled(old.as_ref().map(|o| o.0.as_slice()), labelled.iter().map(|&(l, r, _)| (l, r)).collect(), &tray);
                // An answer that saw nothing keeps the Widgets button known before, like the items.
                let widgets = if blind { old.map(|o| o.1).unwrap_or_default() } else { widgets };
                let old = m.insert(key, LeftEntry { bar: r, items: items.clone(), widgets, at: Instant::now(), generation });
                m.retain(|_, e| e.at.elapsed() < Duration::from_secs(600));
                old.is_none_or(|o| o.items != items || !same_bar(o.bar, r))
            };
            // A microphone / location / camera icon can appear without any task button changing.
            // Every cached tray edge is then out of date, including the other monitors'. An answer
            // that saw nothing (see `settled`) tells nothing about them either.
            let tray_changed = !blind && {
                let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
                let c = g.get_or_insert_with(Cache::default);
                let old = c.tray.insert(key, tray.clone());
                old.is_none_or(|o| o != tray.clone())
            };
            if tray_changed {
                taskbars_changed();
            }
            if let Some(b) = LEFT_BUSY.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                b.remove(&key);
            }
            if changed || tray_changed {
                crate::util::debug_log(|| format!("taskbar {key:X} items: {labelled:?}, tray: {tray:?}"));
                unsafe {
                    let _ = PostMessageW(Some(HWND(notify as *mut _)), msg, WPARAM(0), LPARAM(0));
                }
            }
        });
    }
    known
}

/// The same taskbar (left, top, right, bottom) as far as its items' x go: same width and height,
/// wherever it is up or down. A taskbar that hides automatically slides out and back in that way.
fn same_bar(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
    a.0 == b.0 && a.2 == b.2 && a.3 - a.1 == b.3 - b.1
}

/// The taskbar's items after an answer: a taskbar always has its Start button, so an answer
/// with no items and no notification-area icons is UI Automation not seeing it (hidden, or
/// being laid out again), and the items known before (`old`) stay.
fn settled(old: Option<&[(i32, i32)]>, items: Vec<(i32, i32)>, tray: &[(i32, i32)]) -> Vec<(i32, i32)> {
    match old {
        Some(old) if items.is_empty() && tray.is_empty() => old.to_vec(),
        _ => items,
    }
}

/// From the taskbar's items (left, right), sorted or not: the end of the run of items that starts
/// at the taskbar's left edge (within one taskbar height of it), gaps up to a quarter of the height
/// allowed; `bar_left` when no item starts there.
pub fn left_chain_end(items: &[(i32, i32)], bar_left: i32, bar_h: i32) -> i32 {
    let mut v: Vec<(i32, i32)> = items.to_vec();
    v.sort();
    let Some(&(first, mut end)) = v.first() else { return bar_left };
    if first - bar_left > bar_h {
        return bar_left;
    }
    for &(l, r) in &v[1..] {
        if l > end + bar_h / 4 {
            break;
        }
        end = end.max(r);
    }
    end
}

/// The taskbar's own items (buttons), as (left, right) in screen x: not the notification area,
/// not containers spanning a large part of the taskbar, and not BatteryHub's own windows.
/// Returns (the items, the notification-area icons, the Windows Widgets button).
#[allow(clippy::type_complexity)]
fn probe_items(bar: isize) -> Option<(Vec<(i32, i32, String)>, Vec<(i32, i32)>, Vec<(i32, i32)>)> {
    let mirrored = mirrored(HWND(bar as *mut _));
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let found = (|| -> windows::core::Result<(Vec<(i32, i32, String)>, Vec<(i32, i32)>, Vec<(i32, i32)>)> {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let mut rb = RECT::default();
            GetWindowRect(HWND(bar as *mut _), &mut rb)?;
            let width = rb.right - rb.left;
            let seen = |r: RECT| if mirrored { flip(rb, r) } else { r };
            let mut props = vec![UIA_BoundingRectanglePropertyId, UIA_IsOffscreenPropertyId, UIA_AutomationIdPropertyId, UIA_ClassNamePropertyId, UIA_ProcessIdPropertyId];
            if crate::util::debug_on() {
                props.push(UIA_NamePropertyId);
            }
            let (all, island) = taskbar_elements(&uia, HWND(bar as *mut _), &props)?;
            let mut out = Vec::new();
            let mut tray = Vec::new();
            let mut widgets = Vec::new();
            for e in all {
                let b = seen(e.CachedBoundingRectangle()?);
                if b.right <= b.left || b.bottom <= b.top || (b.right - b.left) * 3 > width {
                    continue;
                }
                // A collapsed or clipped item still reports a rectangle. It is not on the
                // taskbar, so it must not make us think there is no room for the widget.
                if e.CachedIsOffscreen().map(|v| v.as_bool()).unwrap_or(false) {
                    continue;
                }
                // UI Automation also exposes XAML elements reaching outside the taskbar window.
                // They are not buttons competing for the widget's place.
                if b.right <= rb.left || b.left >= rb.right || b.bottom <= rb.top || b.top >= rb.bottom {
                    continue;
                }
                let id = e.CachedAutomationId().map(|s| s.to_string()).unwrap_or_default();
                let class = e.CachedClassName().map(|s| s.to_string()).unwrap_or_default();
                // Our own widget (whatever its class reads as) never counts as something in its way.
                if e.CachedProcessId().is_ok_and(|p| p as u32 == std::process::id()) {
                    continue;
                }
                if is_widgets_button(&id, &class) {
                    widgets.push((b.left, b.right));
                }
                // A system-tray icon is not a task button. Remember its place as well: privacy
                // indicators appear and disappear without moving the tray window, and a cached tray
                // edge from before the change would put the widget in the wrong place.
                if id == TRAY_ID || id.starts_with("SystemTray") || class.starts_with("SystemTray") {
                    tray.push((b.left, b.right));
                    continue;
                }
                if class.starts_with("BatteryHub") || matches!(class.as_str(), "TrayNotifyWnd" | "ReBarWindow32" | "MSTaskSwWClass" | "MSTaskListWClass") {
                    continue;
                }
                // Class / automation id / name: what covered the widget, in the log (BH_DEBUG).
                let label = if crate::util::debug_on() {
                    let name = e.CachedName().map(|s| s.to_string()).unwrap_or_default();
                    format!("{class}/{id}/{}", name.chars().take(30).collect::<String>())
                } else {
                    String::new()
                };
                out.push((b.left, b.right, label));
            }
            if island {
                for b in foreign_windows(HWND(bar as *mut _)).into_iter().map(seen) {
                    if b.right > b.left && b.bottom > b.top && (b.right - b.left) * 3 <= width && b.right > rb.left && b.left < rb.right && b.bottom > rb.top && b.top < rb.bottom {
                        out.push((b.left, b.right, if crate::util::debug_on() { "window//".into() } else { String::new() }));
                    }
                }
            }
            drop_inside_tray(&mut out, &tray);
            Ok((out, tray, widgets))
        })();
        if init {
            CoUninitialize();
        }
        found.ok()
    }
}

/// Removes the items lying inside a notification-area element: a third-party tray icon holds an
/// `Image` with no id of its own, which would count as something in the widget's way whenever the
/// notification area changes width (#822).
fn drop_inside_tray(items: &mut Vec<(i32, i32, String)>, tray: &[(i32, i32)]) {
    items.retain(|&(l, r, _)| !tray.iter().any(|&(a, b)| l >= a - EDGE_TOLERANCE && r <= b + EDGE_TOLERANCE));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_check_keeps_the_known_tray_edge() {
        let bar = (0, 0, 1080, 48);
        let good = answered(None, bar, Some(75));
        let failed = answered(Some(&good), bar, None);
        assert!(failed.from_right == Some(75) && failed.failed && !good.failed);
        // Another size of the taskbar: the old answer is no good.
        assert_eq!(answered(Some(&good), (0, 0, 1920, 48), None).from_right, None);
    }

    #[test]
    fn pictures_inside_tray_icons_are_not_items() {
        let mut items: Vec<(i32, i32, String)> = [(407, 451), (1115, 1131), (1090, 1130)].map(|(l, r)| (l, r, String::new())).into();
        drop_inside_tray(&mut items, &[(1107, 1139)]);
        // The task button and an item only partly over the icon stay.
        assert_eq!(items.iter().map(|i| (i.0, i.1)).collect::<Vec<_>>(), [(407, 451), (1090, 1130)]);
    }

    #[test]
    fn tray_edge_ignores_offscreen_and_outside_rectangles() {
        let bar = RECT { left: 0, top: 1000, right: 1920, bottom: 1048 };
        let visible = (RECT { left: 1800, top: 1004, right: 1840, bottom: 1044 }, false);
        let clock = (RECT { left: 1850, top: 1004, right: 1910, bottom: 1044 }, false);
        let collapsed = (RECT { left: 0, top: 1004, right: 20, bottom: 1044 }, true);
        let outside = (RECT { left: 500, top: 2000, right: 540, bottom: 2040 }, false);
        assert_eq!(best_tray_edge(&[clock, visible], bar, false), Some(1800));
        assert_eq!(best_tray_edge(&[collapsed, visible, outside], bar, false), Some(1800));
        assert_eq!(best_tray_edge(&[collapsed, outside], bar, false), None);
    }

    #[test]
    fn a_mirrored_taskbar_is_counted_from_start_to_the_clock() {
        let bar = RECT { left: 100, top: 0, right: 1100, bottom: 48 };
        let r = |left, right| RECT { left, top: 4, right, bottom: 44 };
        // The clock at the left end, Start at the right one.
        assert_eq!(flip(bar, r(100, 250)), r(950, 1100));
        assert_eq!(flip(bar, r(1056, 1100)), r(100, 144));
        assert_eq!(flip(bar, flip(bar, r(300, 380))), r(300, 380));
        assert_eq!(best_tray_edge(&[(flip(bar, r(100, 250)), false), (flip(bar, r(250, 290)), false)], bar, false), Some(910));
    }

    #[test]
    fn end_of_the_icons() {
        // Centred task buttons, the tray from 1700: the widget goes after the last button.
        let items = [(12, 160), (700, 744), (744, 788), (1700, 1740)];
        assert_eq!(last_item_end(&items, 0, 1700, &[]), 788);
        // Another program's widget at 1500..1600 doesn't count.
        assert_eq!(last_item_end(&[(700, 788), (1500, 1600)], 0, 1700, &[(1500, 1600)]), 788);
        assert_eq!(last_item_end(&[], 0, 1700, &[]), 0);
    }

    #[test]
    fn weather_next_to_the_tray_is_not_the_last_icon() {
        assert!(is_widgets_button("WidgetsButton", ""));
        assert!(is_widgets_button("", "Taskbar.AugmentedEntryPointButton"));
        assert!(!is_widgets_button("StartButton", "ToggleButton"));
        // The button and what it holds sit at 2836..2988; the last task button ends at 939.
        let items = [(895, 939), (2836, 2988), (2844, 2980), (2847, 2871)];
        assert_eq!(last_item_end(&items, 0, 3000, &[(2836, 2988)]), 939);
    }

    #[test]
    fn start_of_the_icons() {
        // Widgets button at the left end, centred icons from 700, the tray from 1700.
        let items = [(0, 160), (700, 744), (744, 788), (1700, 1740)];
        assert_eq!(first_item_start(&items, 0, 48, 1700, &[]), 700);
        // Nothing centred: the end of the left run.
        assert_eq!(first_item_start(&[(0, 55), (55, 99)], 0, 48, 1700, &[]), 99);
    }

    #[test]
    fn room_beside_items() {
        let items = [(0, 55), (700, 744), (744, 788)];
        assert!(has_room(&items, 1500, 1600));
        assert!(!has_room(&items, 760, 860));
        assert!(has_room(&items, 788, 900));
    }

    #[test]
    fn only_a_shown_widget_waits_for_confirmation_of_a_stale_overlap() {
        assert!(!overlap_needs_confirmation(true, ROOM_CONFIRM, true));
        assert!(overlap_needs_confirmation(true, ROOM_CONFIRM + Duration::from_millis(1), true));
        assert!(overlap_needs_confirmation(true, Duration::ZERO, false));
        assert!(!overlap_needs_confirmation(false, ROOM_HIDDEN_RECHECK, false));
    }

    #[test]
    fn left_chain() {
        // Icons aligned left: Start, task view, task buttons; the tray far right is not reached.
        let left = [(0, 55), (55, 99), (99, 143), (143, 187), (1699, 1731)];
        assert_eq!(left_chain_end(&left, 0, 48), 187);
        // Centred icons, nothing at the left end.
        assert_eq!(left_chain_end(&[(700, 744), (744, 788)], 0, 48), 0);
        // Centred icons with the widgets (weather) button at the left end.
        assert_eq!(left_chain_end(&[(700, 744), (12, 160)], 0, 48), 160);
        // A second monitor's taskbar to the left of the main one.
        assert_eq!(left_chain_end(&[(-1920, -1876), (-1876, -1832)], -1920, 48), -1832);
        assert_eq!(left_chain_end(&[], 5, 48), 5);
    }

    #[test]
    fn a_taskbar_sliding_in_or_out_is_the_same_taskbar() {
        let shown = (0, 1032, 1920, 1080);
        // Hidden automatically: moved down, same width and height. Its items keep their x.
        assert!(same_bar(shown, (0, 1078, 1920, 1126)));
        assert!(same_bar(shown, shown));
        // Taller (other icon size or DPI) or wider: its items moved.
        assert!(!same_bar(shown, (0, 1020, 1920, 1080)));
        assert!(!same_bar(shown, (0, 1032, 1910, 1080)));
    }

    #[test]
    fn an_empty_answer_keeps_the_items_known_before() {
        let known = vec![(0, 55), (55, 99), (1434, 1586)];
        // UI Automation saw nothing (taskbar hidden, or being laid out again): not an answer.
        assert_eq!(settled(Some(&known), vec![], &[]), known);
        // A real answer replaces them, also one with only notification-area icons.
        assert_eq!(settled(Some(&known), vec![(0, 55)], &[]), vec![(0, 55)]);
        assert_eq!(settled(Some(&known), vec![], &[(1598, 1630)]), Vec::<(i32, i32)>::new());
        // Nothing known yet: the empty answer is all there is.
        assert_eq!(settled(None, vec![], &[]), Vec::<(i32, i32)>::new());
    }

    #[test]
    fn task_buttons_end_wherever_they_are() {
        // Aligned left: Start and the task buttons from the left edge; the weather button next to
        // the notification area is not one of them.
        let left = [(0, 44), (44, 88), (88, 132), (1434, 1586)];
        assert_eq!(task_buttons_end(&left, 0, 48, false), 132);
        // Centred: the weather button at the left end, Start and the task buttons in the middle,
        // something else apart near the notification area.
        let centred = [(12, 160), (700, 744), (744, 788), (788, 832), (1500, 1540)];
        assert_eq!(task_buttons_end(&centred, 0, 48, true), 832);
        // Centred, without the weather button.
        assert_eq!(task_buttons_end(&centred[1..], 0, 48, true), 832);
        // An empty taskbar.
        assert_eq!(task_buttons_end(&[], 5, 48, true), 5);
    }
}
