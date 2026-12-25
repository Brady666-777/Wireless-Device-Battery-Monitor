//! What BatteryHub itself offers to set for every add-on, by what its manifest says yes to
//! (`offers`): its widgets on and off, their hover card, where they stand. Every add-on gets the
//! same sections, drawn alike on its page in the dashboard.
use super::*;
use batteryhub::addons::{self, store, widget::Manifest};
use batteryhub::dashboard::preferences::{Item, Kind};

/// Above every other menu id: `FIRST + STRIDE * the add-on's place in `addons::ids()` + one of these.
const FIRST: usize = 2_000_000;
const STRIDE: usize = 100;
const SIDE: usize = 0;
/// Where a widget off the taskbar stands: 10 + 3 * (0 top, 1 bottom) + (0 left, 1 middle, 2 right).
const SPOT: usize = 10;
const HOME: usize = 20;
const EVERYWHERE: usize = 21;
const MONITOR: usize = 50;
const STEP: usize = 70;
const LOCK: usize = 76;
const SHOW: usize = 80;
const HOVER: usize = 90;

/// The add-ons that share the widget of `id`: the texts without a place of their own are one widget.
fn partners(id: &str) -> Vec<String> {
    let shared: Vec<String> = addon_host::other_texts().into_iter().map(|t| t.id).collect();
    if shared.iter().any(|s| s == id) { shared } else { vec![id.to_owned()] }
}

/// The add-on whose widget is in `strip`.
pub(super) fn owner(a: &App, strip: HWND) -> Option<String> {
    let h = strip.0 as isize;
    if let Some(device) = a.device_strips.get(&h) {
        return device.strip_prefix("addon:").map(str::to_owned);
    }
    slot_owner(a.sensor_kinds.get(&h)?)
}

fn slot_owner(slot: &str) -> Option<String> {
    if slot == addon_host::KEY { addon_host::other_texts().into_iter().next().map(|t| t.id) } else { drawn::owner(slot).map(str::to_owned) }
}

pub(super) fn locked(id: &str) -> bool {
    store::flag(id, "Lock", false)
}

/// Monitors that show the add-on's widgets: "all", "main" or a monitor's id.
fn monitor(id: &str) -> String {
    store::get(id, "Monitor").filter(|m| !m.is_empty()).unwrap_or_else(|| "all".into())
}

/// The add-on's widgets off the taskbar have a copy on every monitor: as on the taskbar, until the
/// user says otherwise.
pub(super) fn floats_everywhere(id: &str) -> bool {
    store::get(id, "FloatMonitor").filter(|m| !m.is_empty()).unwrap_or_else(|| monitor(id)) == "all"
}

/// The add-on whose widget is called `key` off the taskbar (None: what BatteryHub itself shows).
pub(super) fn owner_of(key: &str) -> Option<String> {
    match key.strip_prefix("dev:") {
        Some(device) => device.strip_prefix("addon:").map(str::to_owned),
        None => slot_owner(key),
    }
}

/// The monitors of the widgets now: asked once for all of them, the taskbars are many times as often.
pub(super) struct Monitors(Vec<(drawn::Slot, String)>);

impl Monitors {
    pub(super) fn now() -> Self {
        Self(drawn::slots().into_iter().map(|slot| (slot, slot_owner(slot).map_or_else(|| "all".to_owned(), |id| monitor(&id)))).collect())
    }

    pub(super) fn of(&self, slot: &str) -> &str {
        self.0.iter().find(|m| m.0 == slot).map_or("all", |m| &m.1)
    }
}

/// The monitor of the device `key`'s own widget, when an add-on says it.
pub(super) fn device_monitor(key: &str) -> Option<String> {
    key.strip_prefix("addon:").map(monitor)
}

fn strips(a: &App, id: &str) -> Vec<HWND> {
    let ids = partners(id);
    a.sensor_strips.iter().map(|m| m.1).filter(|&h| owner(a, h).is_some_and(|o| ids.contains(&o))).collect()
}

/// The one whose place the page shows: on the main taskbar, with something on it.
fn sample(a: &App, id: &str) -> Option<HWND> {
    let all = strips(a, id);
    let shown = |h: &HWND| a.bar_of(*h) == a.taskbar && a.view(*h).is_some_and(|v| v.size.cx > 0);
    all.iter().copied().find(shown).or_else(|| all.first().copied())
}

fn row(kind: Kind, title: String, command: usize, checked: bool, glyph: Option<char>) -> Item {
    let mut item = Item::new(kind, title, vec![]);
    (item.command, item.checked, item.glyph) = (command, checked, glyph);
    item
}

fn group(title: &str, children: Vec<Item>) -> Item {
    Item::new(Kind::Group, tr(title), children)
}

/// A widget is on when no taskbar has it switched off (My taskbar switches each one).
fn shown(m: &Manifest, n: usize, id: &str) -> bool {
    let w = &m.widgets[n];
    match &w.device {
        _ if w.key == addon_host::KEY => !addons::hidden(id),
        Some(device) => !settings::hidden(SETTINGS_KEY).contains(device),
        None => w.wanted(id) && !float::off().iter().any(|e| e.split_once('@').is_some_and(|(k, _)| k == w.key)),
    }
}

/// The page "Add-ons" of the settings' model: a group for each add-on, called by its id.
/// `own`: how each reading looks and what its card does, with the add-on it is of.
pub(super) fn build(others: &[(String, String)], mut own: Vec<(&'static str, Item)>) -> Vec<Item> {
    addons::ids()
        .into_iter()
        .enumerate()
        .take(200)
        .filter_map(|(n, id)| {
            let m = addons::widget::manifest(&id)?;
            let mut sections = of_addon(FIRST + n * STRIDE, &id, &m, others);
            let looks: Vec<Item> = own.extract_if(.., |o| o.0 == id).map(|o| o.1).collect();
            if !looks.is_empty() {
                sections.push(group("Appearance", looks));
            }
            Some(Item::new(Kind::Group, id, sections))
        })
        .collect()
}

fn of_addon(first: usize, id: &str, m: &Manifest, others: &[(String, String)]) -> Vec<Item> {
    let mut out = Vec::new();
    if m.offers("show") {
        let rows = m.widgets.iter().enumerate().take(10).map(|(n, w)| row(Kind::Toggle, tr(&w.name), first + SHOW + n, shown(m, n, id), Some(w.glyph)));
        out.push(group(batteryhub::i18n::n_("Widgets"), rows.collect()));
    }
    if m.offers("hover") {
        let rows = m.widgets.iter().enumerate().take(10).filter_map(|(n, w)| {
            let open = settings::card_open(SETTINGS_KEY, w.card.as_ref()?) != settings::CardOpen::Nothing;
            Some(row(Kind::Toggle, tr(&w.name), first + HOVER + n, open, Some(ui::glyph::INFO)))
        });
        out.push(group("Hover card", rows.collect()));
    }
    if !m.offers("position") && !m.offers("lock") {
        return out;
    }
    // Each has its own choices: where a widget is on the taskbar says nothing of one off it.
    let mut parts = [(batteryhub::i18n::n_("On the taskbar"), Vec::new()), (batteryhub::i18n::n_("Off the taskbar"), Vec::new())];
    let ids = partners(id);
    let loose = float::spots_of(|k| owner_of(k).is_some_and(|o| ids.contains(&o)));
    if m.offers("position") {
        parts[0].1 = on_the_bar(first, id, others, loose.is_empty());
        parts[1].1 = off_the_bar(first, id, others, &loose);
    }
    if m.offers("lock") {
        parts[0].1.push(row(Kind::Toggle, tr(batteryhub::i18n::n_("Lock position")), first + LOCK, locked(id), Some(ui::glyph::LOCK)));
    }
    // Those for where none of its widgets is wait, grey, until one is there.
    let on_bar = loose.is_empty() || with_app(|a| strips(a, id).into_iter().any(|h| !float::is_out(a, h) && a.view(h).is_some_and(|v| !v.gone && v.size.cx > 1))).unwrap_or(true);
    for ((title, mut rows), there) in parts.into_iter().zip([on_bar, !loose.is_empty()]) {
        // The add-on keeps where its widgets are: there is nobody to tell while it does not run.
        if !there || !addon_host::runs(id) {
            rows.iter_mut().for_each(|i| i.disabled = true);
        }
        if !rows.is_empty() {
            out.push(group(title, rows));
        }
    }
    out
}

fn pick(command: usize, title: String, checked: bool, enabled: bool) -> Item {
    let mut item = row(Kind::Action, title, command, checked, None);
    item.disabled = !enabled;
    item
}

fn select(title: &str, glyph: char, children: Vec<Item>) -> Item {
    let mut item = Item::new(Kind::Select, tr(title), children);
    item.glyph = Some(glyph);
    item
}

/// "Where you moved it", when none of `rows` is the one now.
fn or_moved(mut rows: Vec<Item>) -> Vec<Item> {
    if !rows.iter().any(|s| s.checked) {
        rows.push(pick(0, tr("Where you moved it"), true, false));
    }
    rows
}

/// The settings of the add-on's widgets on the taskbar; `alone`: none of them is off it.
fn on_the_bar(first: usize, id: &str, others: &[(String, String)], alone: bool) -> Vec<Item> {
    let mut out = Vec::new();
    let sample = with_app(|a| sample(a, id).map(|h| {
        // As the user set it, also while it stands elsewhere for lack of room.
        let now = a.layout_of(h);
        (a.sensor_lays.borrow().get(&a.sensor_strip_key(h)).cloned().unwrap_or(now), a.vertical)
    })).flatten();
    match &sample {
        Some((lay, vertical)) => {
            let sides = SENSOR_SIDES
                .iter()
                .enumerate()
                .map(|(n, (side, label))| pick(first + SIDE + n, side_name(label), side_of(lay) == *side, *side == SIDE_RIGHT || (!*vertical && (*side != SIDE_BEFORE || taskbar_centred()))))
                .collect();
            out.push(select(batteryhub::i18n::n_("Side of the taskbar"), '\u{E8E4}', or_moved(sides)));
            // The buttons of a value (less, more) and the value.
            let step = |title: &str, glyph: char, value: String, less: usize, more: usize| {
                let mut item = Item::new(Kind::Step, tr(title), vec![pick(first + STEP + less, "-".into(), false, true), pick(first + STEP + more, "+".into(), false, true), pick(0, value, true, false)]);
                item.glyph = Some(glyph);
                item
            };
            if lay.side == SIDE_RIGHT && !*vertical {
                out.push(step(batteryhub::i18n::n_("Distance from the clock"), '\u{E8AB}', format!("{} px", lay.offset), 1, 0));
            }
            let height = match lay.offset_y {
                0 => tr("Centred"),
                p if p < 0 => trf("{px} px up", &[("px", &(-p).to_string())]),
                p => trf("{px} px down", &[("px", &p.to_string())]),
            };
            out.push(step("Height on the taskbar", '\u{E8CB}', height, 4, 3));
            if !*vertical {
                out.push(row(Kind::Action, tr("Change position (move it, then click)"), first + STEP + 2, false, Some('\u{E7C2}')));
            }
            out.push(row(Kind::Action, tr(batteryhub::i18n::n_("Reset widget positions")), first + STEP + 5, false, Some(ui::glyph::RESET)));
        }
        // Among the devices (or not on the taskbar yet): it goes where BatteryHub's own widget is.
        None if alone => {
            let mut note = row(Kind::Action, tr(batteryhub::i18n::n_("It stands with your devices, in their widget")), 0, false, Some(ui::glyph::INFO));
            note.disabled = true;
            out.push(note);
        }
        None => {}
    }
    if !others.is_empty() && (sample.is_some() || !alone) {
        let chosen = monitor(id);
        let mut rows = vec![pick(first + MONITOR, tr("All monitors"), chosen == "all", true), pick(first + MONITOR + 1, tr("Main monitor only"), chosen == "main", true)];
        rows.extend(others.iter().take(STEP - MONITOR - 2).enumerate().map(|(n, (id, label))| pick(first + MONITOR + 2 + n, trf("{monitor} only", &[("monitor", label)]), chosen == *id, true)));
        out.insert(0, select("Show widget on", ui::glyph::MONITOR, rows));
    }
    out
}

const SPOTS: [&str; 6] = [
    batteryhub::i18n::n_("Top left"),
    batteryhub::i18n::n_("Top middle"),
    batteryhub::i18n::n_("Top right"),
    batteryhub::i18n::n_("Bottom left"),
    batteryhub::i18n::n_("Bottom middle"),
    batteryhub::i18n::n_("Bottom right"),
];

/// The settings of the add-on's widgets off the taskbar; `loose`: the spot of each (see `SPOT`).
fn off_the_bar(first: usize, id: &str, others: &[(String, String)], loose: &[Option<usize>]) -> Vec<Item> {
    let mut out = Vec::new();
    if !others.is_empty() {
        out.push(row(Kind::Toggle, tr(float::EVERYWHERE_LABEL), first + EVERYWHERE, floats_everywhere(id), Some(ui::glyph::MONITOR)));
    }
    let spot = loose.first().copied();
    let rows = SPOTS.iter().enumerate().map(|(n, name)| pick(first + SPOT + n, tr(name), spot == Some(Some(n)), true)).collect();
    // None of them is off the taskbar: no place to name.
    out.push(select(batteryhub::i18n::n_("Place on the screen"), '\u{E7C2}', if spot.is_some() { or_moved(rows) } else { rows }));
    out.push(row(Kind::Action, tr("Return to the taskbar"), first + HOME, false, Some('\u{E74B}')));
    out
}

impl App {
    /// Changes the place of every widget of the add-on `id`.
    fn change_addon_layouts(&mut self, id: &str, f: impl Fn(&mut Layout)) {
        // The same widget on another monitor has the same place: changed once.
        let mut done: Vec<(String, Layout)> = Vec::new();
        for strip in strips(self, id) {
            let key = self.sensor_strip_key(strip);
            match done.iter().find(|d| d.0 == key) {
                Some((_, lay)) => self.note_layout(strip, true, |l| l.clone_from(lay)),
                None => {
                    self.note_layout(strip, true, |l| {
                        f(l);
                        done.push((key, l.clone()));
                    });
                }
            }
        }
        self.last_place = Default::default();
        self.paint_sensors();
        self.place();
        self.place_sensors();
    }
}

/// A row of `build` was chosen: done here (true), or not one of them.
pub(super) fn command(cmd: usize, others: &[(String, String)]) -> bool {
    let Some(at) = cmd.checked_sub(FIRST) else { return false };
    let Some(id) = addons::ids().into_iter().nth(at / STRIDE) else { return true };
    let Some(m) = addons::widget::manifest(&id) else { return true };
    let layout = |f: &dyn Fn(&mut Layout)| with_app(|a| a.change_addon_layouts(&id, f)).unwrap_or_default();
    let keep = |key: &str, value: &str| {
        for p in partners(&id) {
            store::set(&p, key, value);
        }
    };
    match at % STRIDE {
        k @ HOVER.. => {
            if let Some(key) = m.widgets.get(k - HOVER).and_then(|w| w.card.clone()) {
                let open = settings::card_open(SETTINGS_KEY, &key) != settings::CardOpen::Nothing;
                settings::set_card_open(SETTINGS_KEY, &key, if open { settings::CardOpen::Nothing } else { settings::CardOpen::HoverCard });
                with_app(|a| a.hide_tip());
            }
        }
        k @ SHOW.. => {
            let n = k - SHOW;
            let Some(w) = m.widgets.get(n) else { return true };
            let on = !shown(&m, n, &id);
            if w.key == addon_host::KEY {
                addons::set_option(&id, "Show", on);
                drawn::changed();
            } else {
                let key = w.device.as_ref().map_or_else(|| w.key.clone(), |d| format!("dev:{d}"));
                with_app(|a| float::command(a, &format!("show|{key}|*|{}", on as u8)));
            }
        }
        LOCK => keep("Lock", if locked(&id) { "0" } else { "1" }),
        k @ STEP.. => match k - STEP {
            0 => layout(&|l| (l.side, l.offset) = (SIDE_RIGHT, (l.offset + 10).min(POSITION_MAX))),
            1 => layout(&|l| (l.side, l.offset) = (SIDE_RIGHT, l.offset.saturating_sub(10))),
            2 => drop(with_app(|a| {
                if let Some(strip) = sample(a, &id) {
                    a.begin_move(strip);
                }
            })),
            3 => layout(&|l| l.offset_y = (l.offset_y - 10).max(-HEIGHT_MAX)),
            4 => layout(&|l| l.offset_y = (l.offset_y + 10).min(HEIGHT_MAX)),
            // Back to the first place: by the clock, centred.
            _ => layout(&|l| (l.side, l.offset, l.offset_y, l.free_x, l.dock) = (SIDE_RIGHT, 0, 0, 0, 0)),
        },
        k @ MONITOR.. => {
            let value = match k - MONITOR {
                0 => "all",
                1 => "main",
                n => others.get(n - 2).map_or("all", |o| &o.0),
            };
            // Off the taskbar it stays as it was: that has a switch of its own.
            let off = if floats_everywhere(&id) { "all" } else { "one" };
            keep("FloatMonitor", off);
            keep("Monitor", value);
            with_app(|a| a.sync_sensor_strips());
        }
        EVERYWHERE => {
            keep("FloatMonitor", if floats_everywhere(&id) { "one" } else { "all" });
            with_app(|a| float::sync(a));
        }
        k @ (HOME | SPOT..HOME) => {
            let ids = partners(&id);
            let mine = |key: &str| owner_of(key).is_some_and(|o| ids.contains(&o));
            if k == HOME { float::return_all(mine) } else { float::put_all(k - SPOT, mine) }
        }
        k => {
            if let Some(&(side, _)) = SENSOR_SIDES.get(k) {
                layout(&|l| (l.side, l.free_x, l.dock) = (side, 0, 0));
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_of_the_rows_do_not_run_into_each_other() {
        assert!(SENSOR_SIDES.len() <= SPOT && SPOT + SPOTS.len() <= HOME && HOME < EVERYWHERE && EVERYWHERE < MONITOR);
        // No device or profile row of the menus is taken for one of these.
        assert!(!command(FIRST - 1, &[]));
    }

    #[test]
    fn each_widget_belongs_to_the_add_on_that_says_it() {
        drawn::known(vec![drawn::Widget { key: "w", id: "x", name: String::new(), draw: true, glyph: 'x', setting: None, card: None, device: None }]);
        assert_eq!(slot_owner("w").as_deref(), Some("x"));
        assert_eq!(slot_owner("other"), None);
        assert_eq!(device_monitor("usb:1"), None);
        // Off the taskbar an add-on's device goes by a name of its own.
        assert_eq!((owner_of("w").as_deref(), owner_of("dev:addon:x").as_deref(), owner_of("dev:usb:1")), (Some("x"), Some("x"), None));
    }
}
