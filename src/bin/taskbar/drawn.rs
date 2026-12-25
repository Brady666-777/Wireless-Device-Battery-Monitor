//! The add-ons' widgets on the taskbar, whatever they are: which there are now and whose, the
//! pictures of those an add-on draws itself (docs/ADDONS.md, "Drawing") and when the next one is
//! due, and the rows an add-on adds to its widgets' menu. Nothing of any add-on is in here.
use super::*;
use batteryhub::addons::{self, draw::Ask};
use std::collections::HashSet;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use windows::Data::Json::JsonObject;
use windows::Win32::System::Memory::{FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile};
use windows::core::HSTRING;

pub(super) use batteryhub::addons::draw::{BARE, CARD, HOVER, ICON, Picture, ROW};

/// What a widget is called on the taskbar: the add-on's own name for it.
pub(super) type Slot = &'static str;
/// The widgets there are, or their menu, changed.
pub(super) const WM_CHANGED: u32 = WM_APP + 39;
/// Some widget an add-on draws has another picture now.
pub(super) const WM_FRAME: u32 = WM_APP + 40;

/// An add-on's readings changed: the same widgets with other figures.
pub(super) const WM_READ: u32 = WM_APP + 41;

static MAIN: AtomicIsize = AtomicIsize::new(0);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// At start.
pub(super) fn start(main: HWND) {
    MAIN.store(main.0 as isize, Ordering::Relaxed);
    addon_host::start();
}

fn post(msg: u32) {
    unsafe {
        let _ = PostMessageW(Some(HWND(MAIN.load(Ordering::Relaxed) as *mut _)), msg, WPARAM(0), LPARAM(0));
    }
}

pub(super) fn changed() {
    post(WM_CHANGED);
}

/// A name that lives as long as the program: there are few of them (one per widget ever seen).
pub(super) fn interned(name: &str) -> &'static str {
    static NAMES: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);
    let mut names = lock(&NAMES);
    let names = names.get_or_insert_with(HashSet::new);
    if let Some(n) = names.get(name) {
        return n;
    }
    let n: &'static str = Box::leak(name.to_owned().into_boxed_str());
    names.insert(n);
    n
}

// ---- whose widget it is -------------------------------------------------------------------------

/// A widget of an add-on that is switched on, from its manifest.
#[derive(Clone, PartialEq)]
pub(super) struct Widget {
    pub key: Slot,
    pub id: &'static str,
    /// What it is called in menus (English).
    pub name: String,
    pub draw: bool,
    pub glyph: char,
    /// The add-on's switch for it.
    pub setting: Option<String>,
    /// What its readings and devices are called, with their hover card.
    pub card: Option<String>,
    pub device: Option<String>,
}

impl Widget {
    fn name_on_bar(&self) -> String {
        self.device.as_ref().map_or_else(|| self.key.to_owned(), |d| format!("dev:{d}"))
    }

    /// What its reading is called among the devices: under this key are its name, icon and card.
    fn reading(&self) -> String {
        match &self.card {
            Some(c) if c.starts_with(READING_PREFIX) => c.clone(),
            _ => format!("{READING_PREFIX}{}", self.key),
        }
    }
}

static WIDGETS: Mutex<Vec<Widget>> = Mutex::new(Vec::new());

/// The widgets there can be now; true when they are not what they were.
pub(super) fn known(now: Vec<Widget>) -> bool {
    let was = std::mem::replace(&mut *lock(&WIDGETS), now.clone());
    // At BatteryHub's start they are all new, and none was just switched on.
    static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    if STARTED.get_or_init(Instant::now).elapsed().as_secs() > 20 {
        now.iter().filter(|w| !was.iter().any(|o| o.key == w.key)).for_each(|w| turned_on(w.name_on_bar()));
    }
    was != now
}

#[cfg(test)]
#[test]
fn a_widget_comes_out_once_after_it_was_switched_on() {
    turned_on("a-widget".into());
    assert!(!take_turned_on("another"));
    assert!(take_turned_on("a-widget"));
    assert!(!take_turned_on("a-widget"));
}

/// The widgets whose switch is off: not shown from the moment it is, whatever their add-on says.
static OFF: Mutex<Vec<Slot>> = Mutex::new(Vec::new());

/// Reads the widgets' switches; true when one changed.
pub(super) fn look_at_switches() -> bool {
    let all = lock(&WIDGETS).clone();
    let off: Vec<Slot> = all.iter().filter(|w| w.setting.as_ref().is_some_and(|s| !addons::store::flag(w.id, s, false))).map(|w| w.key).collect();
    let was = std::mem::replace(&mut *lock(&OFF), off.clone());
    all.iter().filter(|w| was.contains(&w.key) && !off.contains(&w.key)).for_each(|w| turned_on(w.name_on_bar()));
    was != off
}

/// The widgets the user has just switched on (their names on the taskbar): one of these that finds
/// no room comes out of the taskbar instead of hiding.
static TURNED_ON: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());

pub(super) fn turned_on(name: String) {
    let mut all = lock(&TURNED_ON);
    all.retain(|t| t.0 != name && t.1.elapsed().as_secs() < 20);
    all.push((name, Instant::now()));
}

/// Whether it was; asked once.
pub(super) fn take_turned_on(name: &str) -> bool {
    let mut all = lock(&TURNED_ON);
    all.retain(|t| t.1.elapsed().as_secs() < 20);
    let before = all.len();
    all.retain(|t| t.0 != name);
    all.len() < before
}

/// Reads the manifests of the add-ons `ids` for their widgets.
pub(super) fn of_manifests(mut ids: Vec<String>) -> Vec<Widget> {
    // BatteryHub's own add-ons first, all by name: where nobody has moved them they stand this way.
    ids.sort_by_key(|id| (!addons::OFFICIAL.iter().any(|o| o.id == id), id.clone()));
    let of = |id: &String| {
        let name = interned(id);
        addons::widget::look(id, |m| m.as_ref().map(|m| m.widgets.iter().filter(|w| w.key != addon_host::KEY).map(|w| Widget { key: interned(&w.key), id: name, name: w.name.clone(), draw: w.draw, glyph: w.glyph, setting: w.setting.clone(), card: w.card.clone(), device: w.device.clone() }).collect::<Vec<_>>()).unwrap_or_default())
    };
    ids.iter().flat_map(of).collect()
}

/// A widget for each of these on every taskbar, hidden while it shows nothing.
pub(super) fn slots() -> Vec<Slot> {
    lock(&WIDGETS).iter().map(|w| w.key).chain([addon_host::KEY]).collect()
}

/// The add-ons' widgets and what they are called.
pub(super) fn names() -> Vec<(Slot, String)> {
    lock(&WIDGETS).iter().map(|w| (w.key, said(&w.name))).collect()
}

/// The widget that shows `d`.
pub(super) fn slot_of(d: &DeviceStatus) -> Slot {
    if d.kind == DeviceKind::InputMethod {
        return batteryhub::input_method::SLOT;
    }
    let all = lock(&WIDGETS);
    let of = |name: &Option<String>| name.as_deref() == Some(d.key.as_str());
    all.iter().find(|w| w.key == d.key || of(&w.card) || of(&w.device) || (d.is_system() && w.reading() == d.key)).map_or_else(|| interned(&d.key), |w| w.key)
}

/// The add-on that has the widget `key` (not of those who share one).
pub(super) fn owner(key: &str) -> Option<&'static str> {
    lock(&WIDGETS).iter().find(|w| w.key == key).map(|w| w.id)
}

/// The add-on whose reading BatteryHub calls `key`.
pub(super) fn owner_of_reading(key: &str) -> Option<&'static str> {
    lock(&WIDGETS).iter().find(|w| w.reading() == key).map(|w| w.id)
}

/// The add-on that has the widget `key` and its own switch for it.
pub(super) fn switch_of(key: &str) -> Option<(&'static str, String)> {
    lock(&WIDGETS).iter().find(|w| w.key == key).and_then(|w| Some((w.id, w.setting.clone()?)))
}

/// The glyph its manifest names for the widget `key`.
pub(super) fn glyph(key: &str) -> char {
    lock(&WIDGETS).iter().find(|w| w.key == key).map_or('\u{E9D9}', |w| w.glyph)
}

/// The add-on draws the widget `key` itself.
pub(super) fn draws(key: &str) -> bool {
    lock(&WIDGETS).iter().any(|w| w.key == key && w.draw)
}

/// The widget `key` shows a reading: its add-on draws the icon and the hover card.
fn reads(key: &str) -> bool {
    lock(&WIDGETS).iter().any(|w| w.key == key && w.card.as_ref().is_some_and(|c| c.starts_with(READING_PREFIX)))
}

// ---- what the add-ons say -----------------------------------------------------------------------

/// A row the add-on has in its widgets' menu; `on`: with a check mark.
#[derive(Clone, PartialEq)]
pub(super) struct Row {
    pub command: String,
    pub name: String,
    pub glyph: char,
    pub on: bool,
}

/// What an add-on reads, for BatteryHub to show in the widgets' own style: a level (`percent`), or
/// a `text` (two lines: a block; a line may start with an arrow). `fill`: how far its ring is
/// round, `label`: what stands beside the ring, with the text when `beside`. `room`: the widest
/// texts there can be. `hot`: red.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Reading {
    pub percent: Option<i32>,
    pub text: String,
    pub room: Vec<String>,
    pub label: String,
    pub fill: Option<i32>,
    pub hot: bool,
    pub beside: bool,
}

/// What each add-on said: the widgets it shows now, with their names, its readings, and its menu.
struct Own {
    id: &'static str,
    widgets: Vec<(Slot, String)>,
    readings: Vec<(Slot, String, Reading)>,
    menu: Vec<Row>,
}

/// Counts what the add-ons said of their readings: an open card of theirs is drawn again for each.
static SAID: AtomicU64 = AtomicU64::new(0);
static OWN: Mutex<Vec<Own>> = Mutex::new(Vec::new());
/// Add-ons whose widgets are to be drawn again, whenever they were due.
static STALE: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// The add-on ended: its widgets go.
pub(super) fn gone(id: &str) {
    lock(&OWN).retain(|o| o.id != id);
    lock(&REMOTES).retain(|r| r.id != id);
    changed();
}

/// Everything of the add-on `id` is drawn again.
fn stale(id: &str) {
    let mut all = lock(&STALE);
    let first = all.is_empty();
    if !all.contains(&id) {
        all.push(interned(id));
    }
    drop(all);
    if first {
        post(WM_FRAME);
    }
}

/// Takes the add-ons that asked to be drawn again.
pub(super) fn take_stale() -> Vec<&'static str> {
    std::mem::take(&mut lock(&STALE))
}

/// What a line of the add-on `id` says about its widgets; true when there was nothing else in it.
pub(super) fn take_in(id: &str, o: &JsonObject) -> bool {
    let list = |k: &str| {
        let a = o.GetNamedArray(&HSTRING::from(k)).ok()?;
        Some((0..a.Size().unwrap_or(0).min(32)).filter_map(|i| a.GetObjectAt(i).ok()).collect::<Vec<_>>())
    };
    let text = |o: &JsonObject, k: &str| o.GetNamedString(&HSTRING::from(k)).map(|v| v.to_string().chars().take(40).collect::<String>()).unwrap_or_default();
    let (widgets, readings, menu) = (list("widgets"), list("readings"), list("menu"));
    let redraw = o.GetNamedBoolean(&HSTRING::from("redraw")).unwrap_or(false);
    let drawn = o.HasKey(&HSTRING::from("drawn")).unwrap_or(false);
    if widgets.is_none() && readings.is_none() && menu.is_none() && !redraw && !drawn {
        return false;
    }
    let (mut other, read) = (false, readings.is_some());
    {
        let mut all = lock(&OWN);
        let at = all.iter().position(|x| x.id == id).unwrap_or_else(|| {
            all.push(Own { id: interned(id), widgets: Vec::new(), readings: Vec::new(), menu: Vec::new() });
            all.len() - 1
        });
        // Only what its manifest has: nobody shows another's widget. A program has one.
        let official = addons::OFFICIAL.iter().any(|x| x.id == id);
        // A program says its own key: with several widgets they are `<id>:<key>`, else the one is `<id>`.
        let slot = |w: &JsonObject, k: &str| {
            let own = format!("{id}:{}", text(w, k));
            let s = if official { interned(&text(w, k)) } else if owner(&own).is_some() { interned(&own) } else { interned(id) };
            Some(s).filter(|s| owner(s) == Some(interned(id)))
        };
        if let Some(list) = widgets {
            let now: Vec<(Slot, String)> = list.iter().filter_map(|w| Some((slot(w, "key")?, text(w, "name")))).collect();
            other |= all[at].widgets != now;
            all[at].widgets = now;
        }
        if let Some(list) = readings {
            let now: Vec<(Slot, String, Reading)> = list.iter().filter_map(|w| Some((slot(w, "widget")?, text(w, "name"), reading_in(w, &text)))).collect();
            let what = |all: &[(Slot, String, Reading)]| all.iter().map(|r| (r.0, r.1.clone())).collect::<Vec<_>>();
            other |= what(&all[at].readings) != what(&now);
            all[at].readings = now;
        }
        if let Some(list) = menu {
            let glyph = |w: &JsonObject| u32::from_str_radix(&text(w, "glyph"), 16).ok().and_then(char::from_u32).unwrap_or('\u{E8D6}');
            all[at].menu = list.iter().map(|w| Row { command: text(w, "command"), name: text(w, "name"), glyph: glyph(w), on: w.GetNamedBoolean(&HSTRING::from("on")).unwrap_or(false) }).collect();
        }
    }
    if drawn {
        answered(id, o);
    }
    if read {
        SAID.fetch_add(1, Ordering::Relaxed);
    }
    if other {
        changed();
    } else if read {
        post(WM_READ);
    }
    if redraw {
        if let Some(r) = lock(&REMOTES).iter_mut().find(|r| r.id == id) {
            r.got.iter_mut().for_each(|g| g.1.next = 0);
            r.again = r.asked.is_some();
        }
        stale(id);
    }
    true
}

/// One of the `readings`.
fn reading_in(o: &JsonObject, text: &dyn Fn(&JsonObject, &str) -> String) -> Reading {
    let number = |k: &str| o.GetNamedNumber(&HSTRING::from(k)).ok().map(|v| v.round().clamp(0.0, 100.0) as i32);
    let flag = |k: &str, unsaid: bool| o.GetNamedBoolean(&HSTRING::from(k)).unwrap_or(unsaid);
    let room = o.GetNamedArray(&HSTRING::from("room")).ok().map(|a| (0..a.Size().unwrap_or(0).min(8)).filter_map(|i| a.GetStringAt(i).ok()).map(|t| t.to_string().chars().take(40).collect()).collect());
    Reading { percent: number("percent"), text: text(o, "text"), room: room.unwrap_or_default(), label: text(o, "label"), fill: number("fill"), hot: flag("hot", false), beside: flag("beside", true) }
}

/// What the add-on says of the reading BatteryHub calls `key`.
pub(super) fn reading(key: &str) -> Option<Reading> {
    if !key.starts_with(READING_PREFIX) {
        return None;
    }
    let slot = lock(&WIDGETS).iter().find(|w| w.reading() == key).map(|w| w.key)?;
    lock(&OWN).iter().flat_map(|o| &o.readings).find(|r| r.0 == slot).map(|r| r.2.clone())
}

/// Another number after every line with readings.
pub(super) fn said_so_far() -> u64 {
    SAID.load(Ordering::Relaxed)
}

/// What the add-ons show now: the widgets they draw, and their readings.
pub(super) fn readings() -> Vec<DeviceStatus> {
    let of_widget: Vec<(Slot, String, String)> = lock(&WIDGETS).iter().map(|w| (w.key, w.reading(), w.name.clone())).collect();
    let off = lock(&OFF).clone();
    let own = lock(&OWN);
    let read = own.iter().flat_map(|o| &o.readings).filter(|r| !off.contains(&r.0)).filter_map(|(slot, name, r)| {
        let (_, key, usual) = of_widget.iter().find(|w| w.0 == *slot)?;
        let name = said(if name.is_empty() { usual } else { name });
        Some(DeviceStatus { key: key.clone(), name, kind: DeviceKind::Reading, connected: true, percent: r.percent.unwrap_or(-1), level_text: r.text.replace('\n', "  "), ..Default::default() })
    });
    own.iter().flat_map(|o| &o.widgets).filter(|w| !off.contains(&w.0)).map(|(key, name)| DeviceStatus { key: (*key).into(), name: said(name), kind: DeviceKind::Speaker, connected: true, percent: -1, ..Default::default() }).chain(read).collect()
}

/// Something is shown in the widget `key` now.
pub(super) fn shown(key: &str) -> bool {
    !lock(&OFF).contains(&key) && lock(&OWN).iter().any(|o| o.widgets.iter().any(|w| w.0 == key))
}

/// The rows the add-ons of these widgets have in the menu, with the add-on they go to.
pub(super) fn menu_of<'a>(keys: impl Iterator<Item = &'a str>) -> Vec<(&'static str, Row)> {
    let ids: Vec<&'static str> = keys.filter_map(owner).collect();
    lock(&OWN).iter().filter(|o| ids.contains(&o.id)).flat_map(|o| o.menu.iter().map(|r| (o.id, r.clone()))).collect()
}

/// A row of the menu was chosen: its command goes to the add-on, which may open a window with it.
pub(super) fn chosen((id, row): &(&'static str, Row)) {
    let _ = unsafe { AllowSetForegroundWindow(u32::MAX) };
    addon_host::send_to(id, &row.command);
}

/// An add-on's text in the user's language: its own translations are among BatteryHub's
/// (`i18n::set_language`).
fn said(text: &str) -> String {
    batteryhub::i18n::tr(text)
}

// ---- pictures -----------------------------------------------------------------------------------

/// What BatteryHub remembers of a widget's last picture.
struct Last {
    ask: Ask,
    at: Instant,
    next: u32,
    look: u64,
    areas: Vec<[i32; 4]>,
    backed: bool,
    /// Its pixels: shown again without asking until the next one is due, and in its copies on other monitors.
    kept: Option<(Vec<u32>, i32, i32)>,
}

impl Last {
    fn due(&self) -> Option<Instant> {
        (self.next > 0).then(|| self.at + Duration::from_millis(self.next.max(4) as u64))
    }
}

/// The widget, the view and the height; when it was asked for.
type Icons = HashMap<(Slot, u32, i32), (Option<Mask>, Instant)>;

thread_local! {
    static ICONS: RefCell<Icons> = RefCell::new(HashMap::new());
    static LAST: RefCell<HashMap<(Slot, u32), Last>> = RefCell::new(HashMap::new());
}

/// The picture of the widget `key`, as its add-on draws it.
pub(super) fn picture(key: &str, a: Ask, colors: &[u32]) -> Option<Picture> {
    picture_of(key, a, colors, "")
}

/// The hover card of the reading `d`: `colors` as in addons/draw.rs, under the name it has here.
pub(super) fn hover(d: &DeviceStatus, colors: &[u32], light: bool, scale: f32) -> Option<Picture> {
    picture_of(slot_of(d), Ask { view: HOVER, h: 0, scale, light, room: 0 }, colors, &d.name)
}

/// The icon of the widget `key` as its add-on draws it, `n` px high; kept, as it never changes.
pub(super) fn icon(key: Slot, view: u32, n: i32) -> Option<Mask> {
    let at = (key, view, n);
    // None: it has none, or did not answer yet. It is asked again later.
    if let Some(m) = ICONS.with_borrow(|i| i.get(&at).filter(|m| m.0.is_some() || m.1.elapsed().as_secs() < 5).map(|m| m.0.clone())) {
        return m;
    }
    let p = picture(key, Ask { view, h: n, scale: 1.0, light: false, room: 0 }, &[]).filter(|p| p.h <= n * 2 && p.w <= n * 4);
    let m = p.map(|p| Mask { w: p.w, h: p.h, a: p.px.iter().map(|c| (c >> 24) as u8).collect() });
    ICONS.with_borrow_mut(|i| i.insert(at, (m.clone(), Instant::now())));
    m
}

/// Another file of an add-on may have other icons.
pub(super) fn forget_icons() {
    ICONS.with_borrow_mut(HashMap::clear);
}

fn picture_of(key: &str, a: Ask, colors: &[u32], name: &str) -> Option<Picture> {
    let id = owner(key)?;
    if a.view <= CARD && !shown(key) {
        return None;
    }
    let again = LAST.with_borrow(|l| {
        let l = l.get(&(interned(key), a.view)).filter(|l| l.ask == a && l.due().is_none_or(|d| d > Instant::now()))?;
        l.kept.as_ref().map(|(px, w, h)| Picture { px: copy_of(px), w: *w, h: *h, next: l.next, look: l.look, areas: l.areas.clone(), backed: l.backed })
    });
    if again.is_some() {
        return again;
    }
    let p = if addons::draw::here(id) {
        addons::draw::ask(id, key, &a, colors, name, copy_of)
    } else if addons::isolated(id) || draws(key) || reads(key) {
        remote(id, key, a, colors, name)
    } else {
        None
    }?;
    // Not a widget itself: whoever asks keeps it.
    if a.view > CARD {
        return Some(p);
    }
    let kept = Some((copy_of(&p.px), p.w, p.h));
    let now = Last { ask: a, at: Instant::now(), next: p.next, look: p.look, areas: p.areas.clone(), backed: p.backed, kept };
    if let Some((px, ..)) = LAST.with_borrow_mut(|l| l.insert((interned(key), a.view), now)).and_then(|l| l.kept) {
        give_back(px);
    }
    Some(p)
}

/// The widgets of these add-ons are drawn anew, whatever is kept of them.
pub(super) fn forget(ids: &[&str]) {
    LAST.with_borrow_mut(|l| l.iter_mut().filter(|l| owner(l.0.0).is_none_or(|id| ids.contains(&id))).for_each(|l| l.1.kept = None));
}

fn last<R>(key: &str, view: u32, f: impl FnOnce(&Last) -> R) -> Option<R> {
    LAST.with_borrow(|l| l.get(&(interned(key), view)).map(f))
}

/// When the widget looks different by itself (none: not before its add-on says so).
pub(super) fn due(key: &str, view: u32) -> Option<Instant> {
    last(key, view, Last::due)?
}

/// Ms until the widget's next picture (none: it stays). At most 15: as soon as can be.
pub(super) fn wait(key: &str, view: u32) -> Option<u32> {
    last(key, view, |l| match l.next {
        0 => None,
        n if l.at.elapsed().as_millis() < 10 => Some(n),
        n => Some(n.saturating_sub(l.at.elapsed().as_millis() as u32).max(16)),
    })?
}

/// What its last picture said of its look (0: no picture yet).
pub(super) fn look(key: &str, view: u32) -> u64 {
    last(key, view, |l| l.look).unwrap_or(0)
}

/// The widget's card has a back of its own.
pub(super) fn backed(key: &str) -> bool {
    last(key, CARD, |l| l.backed).unwrap_or(false)
}

/// A press at `x`, `y` of the widget (right of the grip's room in its last picture): where the
/// add-on has something there, it is told. True when it was.
pub(super) fn press(key: &str, view: u32, (x, y): (i32, i32), w: i32, s: f32) -> bool {
    let on_it = |l: &Last| l.areas.iter().any(|a| x + l.ask.room >= a[0] && y >= a[1] && x + l.ask.room < a[2] && y < a[3]);
    let Some(id) = owner(key).filter(|_| last(key, view, on_it) == Some(true)) else { return false };
    if addon_host::too_soon(key) {
        return true;
    }
    addon_host::send_to(id, &format!("press {} {view} {x} {y} {w} {s}", own_key(id, key)))
}

/// The key a program knows its widget by: without the `<id>:` BatteryHub put before it.
fn own_key<'a>(id: &str, key: &'a str) -> &'a str {
    key.strip_prefix(id).and_then(|k| k.strip_prefix(':')).unwrap_or(key)
}

// ---- the taskbar's frames -----------------------------------------------------------------------

/// When the next row on a taskbar is due. The add-ons' thread waits for it.
static NEXT: Mutex<Option<Instant>> = Mutex::new(None);
static CLOCK: Condvar = Condvar::new();

pub(super) fn next_frame(at: Option<Instant>) {
    *lock(&NEXT) = at;
    CLOCK.notify_one();
}

/// Asks for the taskbar's frames until `until`; none while a game is in front (`paused`).
pub(super) fn frames(until: Instant, paused: bool) {
    let mut next = lock(&NEXT);
    loop {
        let now = Instant::now();
        if now >= until {
            return;
        }
        let due = next.filter(|_| !paused).map(|d| d.min(until));
        match due {
            Some(d) if d <= now => {
                *next = None;
                post(WM_FRAME);
            }
            // A wait for a signal is only as fine as Windows' clock (15 ms); a sleep is finer.
            Some(d) if d - now < Duration::from_millis(40) => {
                drop(next);
                std::thread::sleep(d - now);
                next = lock(&NEXT);
            }
            d => next = CLOCK.wait_timeout(next, d.unwrap_or(until) - now).unwrap_or_else(|e| e.into_inner()).0,
        }
    }
}

// ---- add-ons in a process of their own ----------------------------------------------------------

/// What one picture was asked for with.
type Wanted = (Slot, Ask);

/// An add-on that draws in another process: into memory both have, one picture at a time.
struct Remote {
    id: &'static str,
    name: String,
    /// Where the memory is here (the view stays mapped: the name goes with the last of the two).
    at: usize,
    handle: isize,
    asked: Option<(Instant, Wanted)>,
    got: Vec<(Wanted, Picture, Instant)>,
    /// `got` has a picture that was not shown yet.
    fresh: bool,
    /// The add-on changed while it drew: what comes is to be asked for once more.
    again: bool,
}

impl Drop for Remote {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::System::Memory::UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.at as *mut c_void });
            let _ = windows::Win32::Foundation::CloseHandle(HANDLE(self.handle as *mut _));
        }
    }
}

static REMOTES: Mutex<Vec<Remote>> = Mutex::new(Vec::new());
static ANSWERED: Condvar = Condvar::new();
const ROOM: usize = addons::draw::MOST * 4;

fn new_remote(id: &'static str) -> Option<Remote> {
    static COUNT: AtomicIsize = AtomicIsize::new(0);
    use windows::Win32::System::Memory::{CreateFileMappingW, PAGE_READWRITE};
    let name = format!("Local\\BatteryHub.draw.{}.{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
    unsafe {
        let handle = CreateFileMappingW(windows::Win32::Foundation::INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, ROOM as u32, &HSTRING::from(&name)).ok()?;
        let at = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, ROOM).Value as usize;
        if at == 0 {
            let _ = windows::Win32::Foundation::CloseHandle(handle);
            return None;
        }
        Some(Remote { id, name, at, handle: handle.0 as isize, asked: None, got: Vec::new(), fresh: false, again: false })
    }
}

/// The picture as the other process drew it last. Another one is asked for when this one is due,
/// and shown when it comes: BatteryHub never waits, but for the first.
fn remote(id: &'static str, key: &str, a: Ask, colors: &[u32], name: &str) -> Option<Picture> {
    let want: Wanted = (interned(key), a);
    let mut all = lock(&REMOTES);
    if !all.iter().any(|r| r.id == id) {
        all.push(new_remote(id)?);
    }
    let r = all.iter_mut().find(|r| r.id == id)?;
    let at = r.got.iter().position(|g| g.0 == want);
    let over = at.is_none_or(|i| r.got[i].1.next == 0 || r.got[i].2.elapsed().as_millis() as u32 >= r.got[i].1.next);
    let fresh = at.is_some() && std::mem::take(&mut r.fresh) && !r.again;
    // One that does not answer is asked again after two seconds.
    if r.asked.is_some_and(|q| q.0.elapsed().as_secs() >= 2) {
        r.asked = None;
    }
    if over && !fresh && r.asked.is_none() {
        r.asked = Some((Instant::now(), want));
        r.again = false;
        let colors: Vec<String> = colors.iter().map(|c| format!("{c:06X}")).collect();
        let key = own_key(id, key);
        let line = format!("draw {key} {} {} {} {} {} {} {} {name}", a.view, a.h, a.scale, a.light as u8, a.room, r.name, colors.join(","));
        drop(all);
        addon_host::send_to(id, &line);
        all = lock(&REMOTES);
    }
    let find = |all: &Vec<Remote>| {
        let r = all.iter().find(|r| r.id == id)?;
        let g = r.got.iter().find(|g| g.0 == want)?;
        let left = g.1.next.saturating_sub(g.2.elapsed().as_millis() as u32).max(g.1.next.min(4));
        Some(Picture { px: copy_of(&g.1.px), next: left, areas: g.1.areas.clone(), ..g.1 })
    };
    if at.is_none() {
        all = ANSWERED.wait_timeout_while(all, Duration::from_millis(100), |all| find(all).is_none()).unwrap_or_else(|e| e.into_inner()).0;
    }
    find(&all)
}

/// `{"drawn":"<key>","w":..,"h":..,"next":..,"look":"..","areas":[[l,t,r,b]],"backed":true}`: the
/// picture that was asked for is in the shared memory (on the thread that reads the add-on).
fn answered(id: &str, o: &JsonObject) {
    let n = |k: &str| o.GetNamedNumber(&HSTRING::from(k)).unwrap_or(0.0);
    let (w, h) = (n("w") as i32, n("h") as i32);
    let count = w.max(0) as usize * h.max(0) as usize;
    let mut all = lock(&REMOTES);
    let Some(r) = all.iter_mut().find(|r| r.id == id) else { return };
    let Some((_, want)) = r.asked.take() else { return };
    r.got.retain(|g| g.0 != want && g.2.elapsed().as_secs() < 10);
    if count > 0 && count <= addons::draw::MOST {
        let areas = o.GetNamedArray(&HSTRING::from("areas")).ok().map(|a| {
            (0..a.Size().unwrap_or(0).min(64))
                .filter_map(|i| a.GetArrayAt(i).ok())
                .map(|b| std::array::from_fn(|k| b.GetNumberAt(k as u32).unwrap_or(0.0) as i32))
                .collect()
        });
        let px = unsafe { std::slice::from_raw_parts(r.at as *const u32, count) }.to_vec();
        let look = o.GetNamedString(&HSTRING::from("look")).ok().and_then(|l| l.to_string().parse().ok()).unwrap_or(n("look") as u64);
        let p = Picture { px, w, h, next: n("next").max(0.0) as u32, look, areas: areas.unwrap_or_default(), backed: o.GetNamedBoolean(&HSTRING::from("backed")).unwrap_or(false) };
        r.got.push((want, p, Instant::now()));
        r.fresh = true;
    }
    drop(all);
    SAID.fetch_add(1, Ordering::Relaxed);
    ANSWERED.notify_all();
    stale(id);
}

/// In the add-on's own process (`--addon`): a `draw` line is answered with the picture.
pub(super) fn serve(id: &str, line: &str) -> Option<String> {
    static AT: Mutex<(String, usize)> = Mutex::new((String::new(), 0));
    let v: Vec<&str> = line.strip_prefix("draw ")?.splitn(9, ' ').collect();
    let &[key, view, h, scale, light, room, name, colors, called] = v.as_slice() else { return None };
    let a = Ask { view: view.parse().ok()?, h: h.parse().ok()?, scale: scale.parse().ok()?, light: light == "1", room: room.parse().ok()? };
    let colors: Vec<u32> = colors.split(',').filter_map(|c| u32::from_str_radix(c, 16).ok()).collect();
    let none = format!("{{\"drawn\":\"{key}\"}}");
    let Some(p) = addons::draw::ask(id, key, &a, &colors, called, <[u32]>::to_vec) else { return Some(none) };
    let mut at = lock(&AT);
    if at.0 != name {
        use windows::Win32::System::Memory::OpenFileMappingW;
        let Ok(handle) = (unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, &HSTRING::from(name)) }) else { return Some(none) };
        *at = (name.to_owned(), unsafe { MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, ROOM) }.Value as usize);
    }
    if at.1 == 0 {
        return Some(none);
    }
    unsafe { std::ptr::copy_nonoverlapping(p.px.as_ptr(), at.1 as *mut u32, p.px.len()) };
    let areas: Vec<String> = p.areas.iter().map(|r| format!("{r:?}")).collect();
    Some(format!("{{\"drawn\":\"{key}\",\"w\":{},\"h\":{},\"next\":{},\"look\":\"{}\",\"areas\":[{}],\"backed\":{}}}", p.w, p.h, p.next, p.look, areas.join(","), p.backed))
}
