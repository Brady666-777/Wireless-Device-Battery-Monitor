//! Configure for a keyboard: key mapping, lighting, key test, VIA setup and Fn help.
//! Key testing uses only the focused window's normal messages.
//! Never retain text, sequences, timing or key state in a report. No global hooks or background input.
use super::actions::{self, FOUND, Group, Offer, group_of};
use super::controls::Sign;
use super::keys::{Cap, FN, Layout, Legend, Mark, Shown, TRANSPARENT, legend, name, scan};
use super::wave75::{self as wave, Change, Error, Light, Report};
use super::*;
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Instant;
use windows::Win32::UI::Controls::EM_SETCUEBANNER;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_A;

pub(super) const TOOLS: &str = "keyboard:tools";

pub(super) fn tools(key: &str) -> bool {
    key == TOOLS
}
pub(super) const TIMER: usize = 4;
pub(super) const TIMER_BREATH: usize = 6;
const BASE: u32 = 20_000;
/// Hit areas from here on are the keyboard section's.
pub(super) const FIRST_ID: u32 = BASE;
pub(super) const ACTIONS: std::ops::RangeInclusive<u32> = BASE..=BASE + 999;
pub(super) const COPY: u32 = BASE;
pub(super) const REFRESH: u32 = BASE + 1;
const TEST: u32 = BASE + 2;
const MAP: u32 = BASE + 3;
const RGB: u32 = BASE + 4;
const HELP: u32 = BASE + 5;
const CLEAR: u32 = BASE + 6;
/// The lighting: its switch; which lights are set, the keys' or the logo's; Static and Breathe; the
/// list of all other effects.
const POWER: u32 = BASE + 9;
const ZONE: u32 = BASE + 10;
const QUICK: u32 = BASE + 12;
const MORE: u32 = BASE + 32;
const LEVEL: u32 = BASE + 14;
const SPEED: u32 = BASE + 15;
const WINDOWS: u32 = BASE + 16;
const VIA: u32 = BASE + 17;
pub(super) const SAVE_JSON: u32 = BASE + 18;
pub(super) const OPEN_VIA: u32 = BASE + 19;
pub(super) const WOBKEY: u32 = BASE + 30;
/// A colour, + its place in the palette; after them the keyboard's own one.
const COLOR: u32 = BASE + 240;
/// Opens the list of changed keys.
const REMAPS: u32 = BASE + 31;
/// A key of the picture, + its place in memory.
const KEY: u32 = BASE + 50;
/// + layer.
const LAYERS: u32 = BASE + 150;
/// The catalog: a group, + its place; the search, its end and its field.
const GROUP: u32 = BASE + 200;
pub(super) const FIND: u32 = BASE + 220;
const FIND_CLOSE: u32 = BASE + 221;
const FIELD: u32 = BASE + 222;
/// Gives the picked key its former function back.
pub(super) const RESET: u32 = BASE + 223;
/// A row in the list of changed keys, + the key's place in memory: the way back, and the key itself.
const RESET_ROW: u32 = BASE + 300;
const JUMP: u32 = BASE + 400;
/// A function of the catalog, + its place in it.
const ASSIGN: u32 = BASE + 500;
/// A row in the list of changed keys.
const REMAP_ROW: f32 = 33.0;
/// How long the catalog takes to unfold, and to appear.
const FOLD_MS: f32 = 285.0;
const FADE_MS: f32 = 205.0;
/// How long the light takes from dark to full, and how often it is drawn meanwhile.
const BREATH_MS: f32 = 2800.0;
const BREATH_STEP_MS: u32 = 30;
/// The brightest the firmware takes.
const BRIGHTEST: u8 = 160;
const PALETTE: [(u8, u8, u8, u8, u8); 10] = [
    (255, 255, 255, 0, 0),
    (249, 55, 65, 0, 255),
    (255, 137, 25, 21, 255),
    (254, 217, 65, 42, 255),
    (73, 212, 111, 85, 255),
    (34, 209, 209, 128, 255),
    (60, 137, 255, 148, 255),
    (86, 78, 246, 170, 255),
    (176, 87, 245, 196, 255),
    (252, 78, 175, 232, 255),
];
/// The zones' effects that have a button of their own: the still light and the breathing one.
const QUICK_FX: [[u8; 2]; 2] = [[5, 4], [1, 5]];
const LOGO_FX: [&str; 7] = ["Off", "Wave", "Fixed wave", "Spectrum", "Breathe", "Light", "Shutdown"];
const FX: [&str; 46] = [
    "Off",
    "Solid",
    "Two tones",
    "Vertical gradient",
    "Horizontal gradient",
    "Breathing",
    "Band S",
    "Band V",
    "Pinwheel S",
    "Pinwheel V",
    "Spiral S",
    "Spiral V",
    "Cycle",
    "Cycle horizontal",
    "Cycle vertical",
    "Cycle radial",
    "Dual radial",
    "Chevron",
    "Pinwheel",
    "Spiral",
    "Dual beacon",
    "Rainbow beacon",
    "Rainbow wheels",
    "Bloom",
    "Raindrops",
    "Jellybean",
    "Hue breath",
    "Pendulum",
    "Hue wave",
    "Pixel flow",
    "Digital rain",
    "Reactive",
    "Reactive wide",
    "Multi wide",
    "Cross",
    "Multi cross",
    "Nexus",
    "Multi nexus",
    "Splash",
    "Multi splash",
    "Solid splash",
    "Solid multi",
    "Starlight",
    "Starlight hue",
    "Starlight sat",
    "River",
];
fn effect_names(zone: usize) -> &'static [&'static str] {
    if zone == 0 { &LOGO_FX } else { &FX }
}

/// The effects without a button of their own, by number.
fn more_effects(zone: usize) -> Vec<u8> {
    (1..effect_names(zone).len() as u8).filter(|effect| !QUICK_FX[zone].contains(effect)).collect()
}

/// The highest speed the zone's effects take.
fn fastest(zone: usize) -> u8 {
    if zone == 0 { 4 } else { 255 }
}

/// The palette's colour for what the keyboard calls hue and saturation.
fn in_palette(hue: u8, saturation: u8) -> Option<usize> {
    PALETTE.iter().position(|&(.., h, s)| s == saturation && (h == hue || s == 0))
}

fn light_colour(hue: u8, saturation: u8) -> COLORREF {
    if let Some((r, g, b, ..)) = in_palette(hue, saturation).map(|i| PALETTE[i]) {
        return crate::ui::rgb(r, g, b);
    }
    let channel = |from: f32| {
        let at = (from + f32::from(hue) / 256.0 * 6.0) % 6.0;
        let share = at.min(4.0 - at).clamp(0.0, 1.0) * f32::from(saturation) / 255.0;
        (255.0 * (1.0 - share)).round() as u8
    };
    crate::ui::rgb(channel(5.0), channel(3.0), channel(1.0))
}

/// Whether a click is about the lighting.
fn is_light(id: u32) -> bool {
    matches!(id, POWER | MORE) || (ZONE..QUICK + 2).contains(&id) || (COLOR..=COLOR + PALETTE.len() as u32).contains(&id)
}

/// Keyboards whose keys or lighting can be set here. Any other one is only known by its battery:
/// it has no Configure, and nothing about its keys is guessed.
fn test_only(status:&DeviceStatus)->bool {
    crate::drivers::aula::g75::wired(status)
}

pub(super) fn supported(status: &DeviceStatus) -> bool {
    status.kind == DeviceKind::Keyboard && (test_only(status) || crate::drivers::aula::g75::supported(status) || tools(&status.key) || status.key.eq_ignore_ascii_case("via:36b0:3009") || status.hw == Some(wave::WAVE))
}

pub(super) fn is_slider(id: u32) -> bool {
    matches!(id, LEVEL | SPEED)
}

/// Controls that are many of a kind, for Tab: keys, the catalog's groups and functions, colours.
pub(super) fn kind(id: u32) -> u32 {
    match id {
        id if (KEY..KEY + 96).contains(&id) => 2,
        id if (GROUP..GROUP + 8).contains(&id) => 3,
        id if (ASSIGN..=*ACTIONS.end()).contains(&id) => 4,
        id if (COLOR..=COLOR + PALETTE.len() as u32).contains(&id) => 5,
        _ => 0,
    }
}

fn printed(cap: &Cap) -> Legend {
    if cap.code == FN { Legend { text: "Fn".into(), ..Default::default() } } else { legend(cap.code) }
}

/// "MO(n)": layer n while the key is held.
fn held_layer(code: u16) -> Option<u8> {
    (0x5220..=0x523F).contains(&code).then_some((code & 0x1F) as u8)
}

/// Buttons with nothing but a sign.
pub(super) fn help(id: u32) -> Option<String> {
    match id {
        REFRESH => Some(tr("Refresh")),
        COPY => Some(tr("Copy diagnostics")),
        FIND => Some(tr("Find a key or action")),
        id if id == RESET || (RESET_ROW..RESET_ROW + 96).contains(&id) => Some(tr("Reset key")),
        _ => None,
    }
}

/// What unfolds below the keyboard: its content drawn once, and how much of it is uncovered.
pub(super) struct Fold {
    height: Tween,
    alpha: Tween,
    target: i32,
    /// Both as they are in the painting that is being made.
    px: i32,
    opacity: f32,
    /// What the panel's height has in it.
    drawn: i32,
    content: Option<Buffer>,
    hits: Hits,
    stale: bool,
}

impl Default for Fold {
    fn default() -> Self {
        Fold { height: Tween::new(0.0), alpha: Tween::new(0.0), target: 0, px: 0, opacity: 0.0, drawn: 0, content: None, hits: Hits::default(), stale: false }
    }
}

impl Fold {
    /// One painting sees one height, however long it takes.
    pub(super) fn step(&mut self) {
        self.px = self.height.value().round() as i32;
        self.opacity = self.alpha.value();
    }
    pub(super) fn running(&self) -> bool {
        self.height.running() || self.alpha.running()
    }
    fn moving(&self) -> bool {
        self.px != self.target
    }
    /// Is at once where it was going.
    pub(super) fn arrive(&mut self) {
        self.go(self.target, false);
    }
    /// By how much the panel is higher than in the last painting.
    pub(super) fn grown(&mut self) -> i32 {
        self.px - std::mem::replace(&mut self.drawn, self.px)
    }
    /// Goes on from what was painted last, as if no time had passed since.
    pub(super) fn resume(&mut self) {
        if self.height.running() {
            self.height = Tween::new(self.px as f32);
            self.alpha = Tween::new(self.opacity);
            self.go(self.target, true);
        }
    }
    fn go(&mut self, height: i32, animated: bool) {
        let opacity = if height > 0 { 1.0 } else { 0.0 };
        self.target = height;
        if animated {
            self.height.go(height as f32, FOLD_MS);
            self.alpha.go(opacity, FADE_MS);
        } else {
            (self.height, self.alpha) = (Tween::new(height as f32), Tween::new(opacity));
            self.step();
            self.drawn = self.px;
        }
    }
}

/// Brightness or speed while its slider is held.
struct LightDrag {
    id: u32,
    zone: usize,
    track: RECT,
    before: Light,
}

/// What a step of the breathing light has changed.
#[derive(Debug, PartialEq)]
pub(super) enum Breath {
    Moved(RECT),
    /// Something lies over the keys, or the window is not to be seen.
    Held,
    Over,
}

#[derive(Default)]
pub(super) struct Panel {
    identity: Option<(String, Option<(u16, u16)>)>,
    report: Report,
    pending: Option<(Change, Receiver<Result<Report, Error>>)>,
    /// The page that was chosen; without one, or while it is not there, the first one shows.
    page: Option<u32>,
    /// The logo's light is set, not that of the keys.
    logo: bool,
    /// Keep a known zone visible across a dropped reply, but never edit stale values.
    last_lights: [Option<Light>; 2],
    /// The lights as they are wanted, [logo, keys]: what differs from the keyboard's is on its way
    /// or goes there next.
    want: [Option<Light>; 2],
    /// The effects to come back when a light is switched on again.
    resting: [Option<u8>; 2],
    /// Colours the keyboard had that the palette does not have, as hue and saturation.
    own: [Option<(u8, u8)>; 2],
    drag: Option<LightDrag>,
    /// Where the lit keys were painted last, in the scrolled content.
    pub(super) lit_at: Option<(i32, i32)>,
    /// How far the breathing light is, 0..2 for up and down, and since when.
    breath: f32,
    breathing_since: Option<Instant>,
    pub(super) notice: String,
    /// The notice is about something that did not work.
    failed: bool,
    /// What the keys do in layer 0: it names the other layers and shows through them.
    base: Option<[u16; wave::SLOTS]>,
    remaps_open: bool,
    /// It was asleep or disconnected: what was read before may no longer be so.
    away: bool,
    /// The key whose function is being chosen, and the group and the search in the catalog.
    pick: Option<u8>,
    group: Option<Group>,
    search: Option<String>,
    /// What keys of the upper layers did before they were changed here, by layer and place. Base
    /// needs none: there it is what is printed on the key.
    originals: HashMap<(u8, u8), u16>,
    /// A change failed: what the keyboard has now is read again.
    recheck: bool,
    recheck_light: Option<(usize, Light)>,
    pub(super) fold: Fold,
    tester: Tester,
}

#[derive(Default)]
pub(super) struct Tester {
    down: HashSet<u16>,
    seen: HashSet<u16>,
    peak: usize,
    released: HashMap<u16, Instant>,
    repeats: HashMap<u16, lab::timing::Repeats>,
}

pub(super) const REPEAT_FOOTER: f32 = 102.;

impl Tester {
    pub(super) fn release(&mut self) {
        self.down.clear();
        self.released.clear();
    }

    /// Keep only per-key totals and the most recent short gap, never a sequence.
    pub(super) fn event(&mut self, scan: u16, down: bool, autorepeat: bool, stamp: Option<Instant>) -> bool {
        if down {
            if autorepeat || !self.down.insert(scan) {
                return false;
            }
            self.seen.insert(scan);
            self.peak = self.peak.max(self.down.len());
            if let Some(gap) = lab::timing::gap(self.released.remove(&scan), stamp) {
                self.repeats.entry(scan).or_default().observe(gap);
            }
            true
        } else if self.down.remove(&scan) {
            if let Some(time) = stamp {
                self.released.insert(scan, time);
            }
            true
        } else {
            // Print Screen can arrive as a release alone. It has no measurable gap.
            scan == 0x137 && self.seen.insert(scan)
        }
    }
}

impl Panel {
    fn lights(&self) -> [Option<Light>; 2] {
        self.report.via.as_ref().map_or([None, None], |v| v.lights)
    }
    /// A slider is held.
    pub(super) fn held(&self) -> bool {
        self.drag.is_some()
    }
    /// The light that is being set: the keys' one, unless the logo was chosen or is the only one.
    fn zone(&self) -> usize {
        let there = self.last_lights.map(|light| light.is_some());
        usize::from(there[1] && !(self.logo && there[0]))
    }
    /// The zone's effect, also while it is off: the one that comes back.
    fn effect(&self, zone: usize) -> u8 {
        self.want[zone].map(|light| light.effect).filter(|effect| *effect != 0).or(self.resting[zone]).unwrap_or(QUICK_FX[zone][0])
    }
    /// Colour and strength of the light below the keys.
    fn glow(&self) -> (COLORREF, f32) {
        let white = crate::ui::rgb(0xF4, 0xF6, 0xFF);
        let Some(light) = self.want[1] else { return (white, 0.0) };
        // Which colours the other effects have is not known here.
        let colour = if light.colorable(1) { light_colour(light.hue, light.saturation) } else { white };
        (colour, if light.effect == 0 { 0.0 } else { f32::from(light.brightness) / f32::from(BRIGHTEST) })
    }
    fn breathes(&self) -> bool {
        self.want[1].is_some_and(|light| light.effect == QUICK_FX[1][1] && light.brightness > 0)
    }
    /// How much of its strength the breathing light has now: slow at both ends.
    fn breath_now(&self) -> f32 {
        let at = if self.breath > 1.0 { 2.0 - self.breath } else { self.breath };
        at * at * (3.0 - 2.0 * at)
    }
    /// The keyboard has answered. What was wanted meanwhile stays; everything else is as it says.
    /// `sent`: the light it has just taken.
    fn settle_lights(&mut self, before: [Option<Light>; 2], sent: Option<(usize, Light)>) {
        let now = self.lights();
        if matches!(self.last_lights, [Some(_), None]) {
            self.logo = true;
        }
        for zone in 0..2 {
            let known = match sent {
                Some((of, light)) if of == zone => Some(light),
                _ => before[zone],
            };
            if now[zone].is_none() || self.want[zone] == known {
                self.want[zone] = now[zone];
            }
            if let Some(light) = now[zone] {
                self.last_lights[zone] = Some(light);
                if light.effect != 0 {
                    self.resting[zone] = Some(light.effect);
                }
                if in_palette(light.hue, light.saturation).is_none() {
                    self.own[zone] = Some((light.hue, light.saturation));
                }
            }
        }
    }
    fn keys(&self) -> Option<&[u16; wave::SLOTS]> {
        self.report.via.as_ref()?.keys.as_ref()
    }
    /// The layer on view: at once the one that is being read.
    fn layer(&self) -> u8 {
        match self.pending {
            Some((Change::Read(layer), _)) => layer,
            _ => self.report.via.as_ref().map_or(0, |v| v.layer),
        }
    }
    /// Base, the layer the Fn key leads to by the keyboard's own map, and the others by number.
    fn layer_names(&self) -> Vec<String> {
        let fn_slot = Layout::wave75().caps.iter().find(|k| k.code == FN).map(|k| usize::from(k.slot));
        let held = self.base.zip(fn_slot).and_then(|(base, slot)| held_layer(base[slot]));
        let layers = self.report.via.as_ref().map_or(0, |v| v.layers);
        (0..layers).map(|n| if n == 0 { tr("Base") } else if held == Some(n) { "Fn".into() } else { n.to_string() }).collect()
    }
    fn offer(&self) -> Option<Offer<'_>> {
        let fn_slot = Layout::wave75().caps.iter().find(|k| k.code == FN).map(|k| usize::from(k.slot));
        let held = self.base.zip(fn_slot).and_then(|(base, slot)| held_layer(base[slot]));
        self.report.via.as_ref().map(|via| Offer { via, held: held.filter(|n| *n < via.layers) })
    }
    /// What the key does in the layer on view: at once the function that is being written.
    fn code(&self, slot: u8) -> Option<u16> {
        match self.pending {
            Some((Change::Key { slot: changing, to, .. }, _)) if changing == slot => Some(to),
            _ => self.keys().map(|keys| keys[usize::from(slot)]),
        }
    }
    /// What the key did before it was changed: on the first layer what is printed on it; on the
    /// others what this program found there before its own first change. Nothing is known otherwise.
    fn original(&self, cap: &Cap) -> Option<u16> {
        let layer = self.report.via.as_ref()?.layer;
        if !wave::editable(cap.slot) || cap.code == FN {
            None
        } else if layer == 0 {
            Some(cap.code)
        } else {
            self.originals.get(&(layer, cap.slot)).copied()
        }
    }
    fn remapped(&self, cap: &Cap) -> bool {
        self.original(cap).is_some_and(|before| self.code(cap.slot) != Some(before))
    }
    fn remaps(&self) -> Vec<(Cap, u16)> {
        Layout::wave75().caps.iter().filter(|cap| self.remapped(cap)).filter_map(|cap| Some((*cap, self.code(cap.slot)?))).collect()
    }
    /// How many keys of the layer on view are changed, where that is known, and not while another
    /// layer is on its way.
    fn counted(&self) -> Option<usize> {
        let layer = self.report.via.as_ref()?.layer;
        let count = self.remaps().len();
        (layer == self.layer() && (layer == 0 || count > 0)).then_some(count)
    }
    fn shown(&self, cap: &Cap) -> Shown {
        let Some(code) = self.code(cap.slot) else { return Shown::default() };
        let picked = self.pick == Some(cap.slot);
        let through = code == TRANSPARENT;
        let code = if through { self.base.map_or(cap.code, |base| base[usize::from(cap.slot)]) } else { code };
        let is_fn = cap.code == FN && (code == FN || held_layer(code).is_some());
        let mark = if picked {
            Mark::Chosen
        } else if through || (code == 0 && !is_fn) {
            Mark::Faint
        } else {
            Mark::Usual
        };
        Shown {
            legend: if is_fn { printed(cap) } else { legend(code) },
            mark,
            changed: self.remapped(cap),
            saving: matches!(self.pending, Some((Change::Key { slot, .. }, _)) if slot == cap.slot),
            id: Some(KEY + u32::from(cap.slot)),
        }
    }
    fn group_on_view(&self) -> Group {
        let groups = self.offer().map(|offer| offer.groups()).unwrap_or_default();
        self.group.filter(|group| groups.contains(group)).unwrap_or(Group::Basic)
    }
    /// What the search has found, once something is typed.
    fn found(&self) -> Option<Vec<u16>> {
        let query = self.search.as_ref().filter(|text| !text.trim().is_empty())?;
        let mut found = self.offer()?.find(query);
        found.truncate(FOUND);
        Some(found)
    }
    /// The functions on view in the catalog, in their order.
    fn functions(&self) -> Vec<u16> {
        self.found().or_else(|| Some(self.offer()?.codes(self.group_on_view()))).unwrap_or_default()
    }
    fn reset_edit(&mut self) {
        self.pick = None;
        self.search = None;
        self.fold.stale = true;
    }
    /// The change that gives a key the function `to`, when it can have it and has another one.
    fn key_change(&self, slot: u8, to: u16) -> Option<Change> {
        let via = self.report.via.as_ref()?;
        let from = via.keys.as_ref()?[usize::from(slot)];
        (wave::editable(slot) && from != to && wave::offered(from, via) && wave::offered(to, via)).then_some(Change::Key { slot, from, to })
    }
    /// A key was clicked: the catalog is for it now, or closes when it was for it already.
    fn pick_key(&mut self, slot: u8) {
        let (before, switching) = (self.pick, self.pick.is_some());
        self.reset_edit();
        self.remaps_open = false;
        let Some((via, code)) = self.report.via.as_ref().zip(self.code(slot)) else { return };
        if before == Some(slot) {
            return;
        }
        if wave::editable(slot) && wave::offered(code, via) {
            self.pick = Some(slot);
            if !switching {
                self.group = Some(group_of(code));
            }
        } else {
            self.notice = tr("This key cannot be changed here.");
        }
    }
    fn accept(&mut self, op: Change, result: Result<Report, Error>) {
        // What was read again after a failed change stands beside the reason it failed.
        let rechecked = std::mem::take(&mut self.recheck) && result.is_ok();
        let retry = self.recheck_light.take();
        if !rechecked {
            self.notice = String::new();
            self.failed = result.is_err();
        }
        let reading = matches!(op, Change::Read(_) | Change::ReadLight(_));
        let failed = result.is_err();
        let lights = self.lights();
        match result {
            Ok(r) => {
                if rechecked && self.report.path == r.path
                    && let Some((zone, target)) = retry
                    && let Some(before) = lights[zone]
                    && let Some(actual) = r.via.as_ref().and_then(|v| v.lights[zone])
                    && target.confirmed_from(before, actual)
                {
                    // The fresh read confirmed a late change. It must not be sent again.
                    self.failed = false;
                    self.notice.clear();
                }
                if self.report.path != r.path || self.report.via.as_ref().map(|v| (v.version, v.layers)) != r.via.as_ref().map(|v| (v.version, v.layers)) {
                    self.base = None;
                    self.last_lights = [None; 2];
                    self.logo = false;
                    self.drag = None;
                    self.originals.clear();
                    (self.resting, self.own) = Default::default();
                    self.want = lights;
                }
                if let Some(v) = r.via.as_ref().filter(|v| v.layer == 0) {
                    self.base = v.keys;
                }
                if let (Change::Key { slot, from, to }, Some(layer)) = (op, r.via.as_ref().map(|v| v.layer).filter(|layer| *layer > 0)) {
                    let before = *self.originals.entry((layer, slot)).or_insert(from);
                    if before == to {
                        self.originals.remove(&(layer, slot));
                    }
                }
                self.report = r;
                let sent = if let Change::Light(zone, light) = op { Some((zone, light)) } else { None };
                self.settle_lights(lights, sent);
                if rechecked && self.report.via.as_ref().is_none_or(|via| via.keys.is_none() && via.lights == [None, None]) {
                    // Nothing to show any more: the keyboard is gone.
                    self.notice = tr("Change not confirmed. Refresh to check.");
                }
            }
            Err(e) => {
                // What was there before shows again; whether it still is is asked right away.
                self.recheck = !reading;
                if let Change::Light(zone, target) = op {
                    self.recheck_light = Some((zone, target));
                }
                self.notice = match op {
                    Change::Key { .. } => tr("The keyboard did not confirm the change. Its current keys are shown."),
                    Change::Light(..) => tr("The keyboard did not confirm the change. Its current lighting is shown."),
                    Change::ReadLight(_) => {
                        // A timeout does not invalidate the last confirmed settings.
                        // Every subsequent edit still checks the device and field first.
                        if e == Error::Changed {
                            self.report.via = None;
                            self.last_lights = [None; 2];
                        }
                        tr("Change not confirmed. Refresh to check.")
                    }
                    Change::Read(_) => {
                        self.report.via = None;
                        tr("Change not confirmed. Refresh to check.")
                    }
                };
                self.drag = None;
                self.want = self.lights();
                if e == Error::NoReply && !matches!(op, Change::ReadLight(_)) {
                    self.notice = tr("Close VIA or PMO HUB and refresh.");
                }
                let _ = write!(self.report.diagnostics, "Request error {e:?}\r\n");
            }
        }
        // A key may have been picked while something else was written.
        if reading || failed {
            self.reset_edit();
        }
        self.fold.stale = true;
    }
}

/// The former functions of the upper layers' keys of the keyboard at `path`, kept between runs. The
/// path is only kept as a number that does not lead back to it.
fn originals_of(path: &str) -> (String, String) {
    (format!(r"{SETTINGS_KEY}\KeyOriginals"), format!("{:08X}", crate::util::fnv1a(path)))
}

/// The same for the effects that come back when its lights are switched on again: "logo,keys".
fn resting_of(path: &str) -> (String, String) {
    (format!(r"{SETTINGS_KEY}\KeyLighting"), originals_of(path).1)
}

fn write_resting(resting: [Option<u8>; 2]) -> String {
    resting.map(|effect| effect.unwrap_or(0).to_string()).join(",")
}

fn read_resting(text: &str) -> [Option<u8>; 2] {
    let mut parts = text.split(',').map(|part| part.trim().parse::<u8>().ok());
    [0, 1].map(|zone| parts.next().flatten().filter(|effect| *effect > 0 && usize::from(*effect) < effect_names(zone).len()))
}

/// "layer:place=code" for each key, in a fixed order.
fn write_originals(originals: &HashMap<(u8, u8), u16>) -> String {
    let mut list: Vec<_> = originals.iter().collect();
    list.sort();
    list.iter().map(|((layer, slot), code)| format!("{layer}:{slot}={code:04X}")).collect::<Vec<_>>().join(";")
}

fn read_originals(text: &str) -> HashMap<(u8, u8), u16> {
    let entry = |part: &str| {
        let (place, code) = part.split_once('=')?;
        let (layer, slot) = place.split_once(':')?;
        let (layer, slot) = (layer.parse().ok()?, slot.parse().ok()?);
        (layer > 0 && layer < 16 && wave::editable(slot)).then_some(((layer, slot), u16::from_str_radix(code, 16).ok()?))
    };
    text.split(';').filter_map(entry).collect()
}
// Run shell and common dialogs outside the dashboard borrow. They can pump window messages.
pub(super) fn via_action(hwnd: HWND, id: u32) -> Option<String> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    if id == SAVE_JSON {
        return save_definition(hwnd);
    }
    let url = match id {
        OPEN_VIA => "https://usevia.app/",
        WOBKEY => "https://drive.wobkey.com/f/d/gn9cd/WAVE75wiredonlyRGB.JSON",
        _ => return None,
    };
    let result = unsafe { ShellExecuteW(Some(hwnd), w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL) };
    Some(if result.0 as isize <= 32 { format!("⚠  {url}") } else { url.to_owned() })
}

fn save_definition(hwnd: HWND) -> Option<String> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, GetSaveFileNameW, OFN_EXPLORER, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    use windows::core::PWSTR;
    let mut file = vec![0u16; 32768];
    for (unit, c) in file.iter_mut().zip("Wave75-RGB.json".encode_utf16()) {
        *unit = c;
    }
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: w!("VIA JSON\0*.json\0"),
        lpstrDefExt: w!("json"),
        lpstrFile: PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT,
        ..Default::default()
    };
    if !unsafe { GetSaveFileNameW(&mut dialog) }.as_bool() {
        return (unsafe { CommDlgExtendedError() }.0 != 0).then(|| tr("Could not write the result file."));
    }
    let len = file.iter().position(|&c| c == 0)?;
    let path = std::path::PathBuf::from(std::ffi::OsString::from_wide(&file[..len]));
    Some(match std::fs::write(&path, include_bytes!("../res/Wave75-RGB.json")) {
        Ok(()) => format!("✓  {}", path.display()),
        Err(_) => tr("Could not write the result file."),
    })
}

fn choose(track: RECT, x: i32, max: u8) -> u8 {
    let width = (track.right - track.left - 1).max(1);
    (((x - track.left).clamp(0, width) * i32::from(max) + width / 2) / width) as u8
}
impl Dash {
    pub(super) fn keyboard_tab_active(&self) -> bool {
        self.tab == 3 && supported(&self.status) && self.status.dpi.is_none()
    }
    fn keyboard_live(&self) -> bool {
        self.status.has_live_state()
    }
    /// Tools live alongside the confirmed controls for the selected device.
    fn keyboard_pages(&self) -> Vec<u32> {
        if test_only(&self.status) { return vec![TEST]; }
        let p = &self.keyboard;
        let tools = self.status.key == TOOLS;
        let mut pages = Vec::new();
        if self.keyboard_live() && p.keys().is_some() {
            pages.push(MAP);
        }
        if self.keyboard_live() && p.report.via.is_some() && p.last_lights.iter().any(Option::is_some) {
            pages.push(RGB);
        }
        if !tools && pages.is_empty() {
            if p.pending.is_some() && p.report.diagnostics.is_empty() {
                return pages;
            }
            pages.extend([VIA, TEST, HELP]);
        } else {
            pages.extend([TEST, VIA, HELP]);
        }
        pages
    }
    pub(super) fn keyboard_page(&self) -> Option<u32> {
        let pages = self.keyboard_pages();
        self.keyboard.page.filter(|page| pages.contains(page)).or(pages.first().copied())
    }
    /// Esc: gives up changing a key.
    pub(super) fn cancel_key(&mut self) -> bool {
        let picked = self.keyboard_tab_active() && self.keyboard.pick.is_some();
        if picked {
            if self.keyboard.search.is_some() {
                self.keyboard.search = None;
                self.keyboard.fold.stale = true;
            } else {
                self.keyboard.reset_edit();
            }
            self.hits.clear();
            self.invalidate();
        }
        picked
    }
    pub(super) fn sync_keyboard(&mut self, refresh: bool) {
        let id = (self.status.key.clone(), self.status.hw);
        if !self.keyboard_tab_active() || self.keyboard.identity.as_ref() != Some(&id) {
            if self.keyboard.pending.is_some() {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER);
                }
            }
            if self.keyboard.identity.is_some() {
                self.keyboard = Panel::default();
            }
        }
        if test_only(&self.status) {
            if self.keyboard_tab_active() {
                self.keyboard.identity = Some(id);
            }
            return;
        }
        let away = !self.keyboard_live();
        let back = std::mem::replace(&mut self.keyboard.away, away) && !away;
        if away {
            self.keyboard.reset_edit();
            self.cancel_light();
            self.keyboard.want = self.keyboard.lights();
            if self.choice.as_ref().is_some_and(|choice| choice.chosen == choices::Chosen::Effect) {
                self.close_choice();
            }
        }
        if !away && self.keyboard_tab_active() && !crate::drivers::aula::g75::supported(&self.status) && !self.hwnd.0.is_null() && (refresh || back || self.keyboard.identity.is_none()) {
            self.keyboard.identity = Some(id);
            self.start_keyboard(Change::Read(0));
        }
    }
    fn start_keyboard(&mut self, op: Change) {
        if !self.keyboard_tab_active() || self.keyboard.pending.is_some() {
            return;
        }
        let previous = self.keyboard.report.clone();
        let scope = self.status.hw;
        let allow = supported(&self.status);
        if !self.keyboard_live() || (self.status.key != TOOLS && scope != Some(wave::WAVE)) {
            // The receiver is identified by the tray. Do not start a second PMO
            // session, or fall back to another keyboard if this one has no USB ID.
            if matches!(op, Change::Read(_)) && scope == Some(wave::RX) {
                self.keyboard.report = Report { receiver: true, wave: true, diagnostics: "WAVE 75 / 36B0:3002 / 2.4 GHz".into(), ..Default::default() };
            }
            return;
        }
        let (tx, rx) = mpsc::channel();
        if self.hwnd.0.is_null() {
            // Without a window (in tests) nothing is sent: the request only waits.
            self.keyboard.pending = Some((op, rx));
            return;
        }
        if unsafe { SetTimer(Some(self.hwnd), TIMER, 75, None) } == 0 {
            self.keyboard.accept(op, Err(Error::NoReply));
        } else {
            self.keyboard.pending = Some((op, rx));
            let _ = std::thread::Builder::new().name("wave75".into()).spawn(move || {
                let _ = tx.send(wave::run(scope, allow, &previous, op));
            });
        }
        self.invalidate();
    }
    pub(super) fn poll_keyboard(&mut self) {
        if let Some((op, rx)) = &self.keyboard.pending {
            let answer = match rx.try_recv() {
                Ok(v) => v,
                Err(TryRecvError::Empty) => return,
                Err(_) => Err(Error::NoReply),
            };
            let op = *op;
            let before = self.keyboard.report.path.clone();
            self.keyboard.pending = None;
            self.keyboard.accept(op, answer);
            let p = &mut self.keyboard;
            let (subkey, value) = originals_of(&p.report.path);
            if p.report.path != before {
                p.originals = crate::util::reg_get_string(&subkey, &value).map(|text| read_originals(&text)).unwrap_or_default();
                let (subkey, value) = resting_of(&p.report.path);
                let kept = crate::util::reg_get_string(&subkey, &value).map(|text| read_resting(&text)).unwrap_or_default();
                for (resting, kept) in p.resting.iter_mut().zip(kept) {
                    *resting = resting.or(kept);
                }
            } else if matches!(op, Change::Light(_, light) if light.effect == 0) && !p.recheck {
                let (subkey, value) = resting_of(&p.report.path);
                crate::util::reg_set_string(&subkey, &value, &write_resting(p.resting));
            } else if matches!(op, Change::Key { .. }) && !p.recheck && p.layer() > 0 {
                if p.originals.is_empty() {
                    crate::util::reg_delete_value(&subkey, &value);
                } else {
                    crate::util::reg_set_string(&subkey, &value, &write_originals(&p.originals));
                }
            }
            self.hits.clear();
            self.invalidate();
            if self.keyboard.recheck {
                let retry = self.keyboard.recheck_light.map_or_else(|| Change::Read(self.keyboard.layer()), |(zone, _)| Change::ReadLight(zone));
                return self.start_keyboard(retry);
            }
            if self.send_light() {
                return;
            }
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER);
        }
    }
    pub(super) fn keyboard_diagnostics(&self) -> Option<String> {
        let mut text = self.keyboard_tab_active().then(|| self.keyboard.report.diagnostics.clone()).filter(|r| !r.is_empty())?;
        if self.keyboard.report.via.is_some() {
            for (name, light) in ["Logo", "Backlight"].into_iter().zip(self.keyboard.lights()) {
                match light {
                    Some(l) => { let _ = writeln!(text, "{name} last read: brightness={} effect={} speed={} hue={} saturation={}", l.brightness, l.effect, l.speed, l.hue, l.saturation); }
                    None => { let _ = writeln!(text, "{name}: no confirmed reading"); }
                }
            }
        }
        Some(text)
    }
    pub(super) fn keyboard_copied(&mut self, ok: bool) {
        self.keyboard.notice = if ok { tr("Diagnostics copied.") } else { tr("Could not copy diagnostics.") };
        self.keyboard.failed = !ok;
        self.invalidate();
    }
    pub(super) fn release_test_keys(&mut self) {
        if let Some(lab) = self.lab.as_mut() {
            lab.keys.release();
            self.invalidate();
        }
        let held = !self.keyboard.tester.down.is_empty();
        self.keyboard.tester.release();
        if held {
            self.invalidate();
        }
    }

    pub(super) fn clear_keys(&mut self) {
        if !self.keyboard.tester.down.is_empty() || !self.keyboard.tester.seen.is_empty() {
            self.keyboard.tester = Tester::default();
            self.invalidate();
        }
    }
    pub(super) fn key_test(&mut self, lp: LPARAM, down: bool) -> bool {
        let scan = ((lp.0 >> 16) & 0x1ff) as u16;
        if scan == 0 {
            return false;
        }
        let p = if self.lab_keys_active() {
            &mut self.lab.as_mut().unwrap().keys
        } else {
            if crate::drivers::aula::g75::supported(&self.status) || self.settings_open || self.choice.is_some() || !self.keyboard_tab_active() || self.keyboard_page() != Some(TEST) {
                return false;
            }
            self.keyboard.page = Some(TEST);
            &mut self.keyboard.tester
        };
        // Bit 30 identifies a held key even after the tester was cleared.
        if p.event(scan, down, lp.0 & (1 << 30) != 0, lab::timing::stamp(Instant::now())) {
            self.invalidate();
        }
        true
    }

    pub(super) fn keyboard_click(&mut self, id: u32) {
        // While something is written, another key can be picked already, the lights go on being set
        // and the other sections are there.
        let busy = match &self.keyboard.pending {
            None => false,
            Some((Change::Read(_) | Change::ReadLight(_), _)) => true,
            Some(_) => !((KEY..KEY + 96).contains(&id) || is_light(id) || matches!(id, TEST | MAP | RGB | HELP | VIA)),
        };
        if !self.keyboard_tab_active() || busy {
            return;
        }
        let page = self.keyboard_page();
        if is_light(id) {
            if page == Some(RGB) {
                self.light_click(id);
            }
            return;
        }
        let p = &mut self.keyboard;
        p.notice.clear();
        p.failed = false;
        let mut action = None;
        match id {
            REFRESH => action = Some(Change::Read(0)),
            TEST | MAP | RGB | HELP | VIA => {
                p.page = Some(id);
                p.reset_edit();
                p.remaps_open = false;
                p.fold = Fold::default();
                self.panel_scroll = 0;
                self.clear_keys();
            }
            WINDOWS => {
                if let Some(root) = std::env::var_os("SystemRoot") {
                    let cmd = std::path::PathBuf::from(root).join("System32").join("control.exe");
                    let _ = std::process::Command::new(cmd).arg("keyboard").spawn();
                }
            }
            CLEAR => {
                p.reset_edit();
                self.clear_keys();
            }
            REMAPS => {
                let open = !p.remaps_open;
                p.reset_edit();
                p.remaps_open = open;
            }
            c if (GROUP..GROUP + 8).contains(&c) => {
                p.group = p.offer().and_then(|offer| offer.groups().get((c - GROUP) as usize).copied());
                p.search = None;
            }
            FIND_CLOSE => p.search = None,
            RESET => {
                if let Some(slot) = p.pick {
                    self.reset_key(slot);
                }
                return;
            }
            c if (RESET_ROW..RESET_ROW + 96).contains(&c) => return self.reset_key((c - RESET_ROW) as u8),
            c if (JUMP..JUMP + 96).contains(&c) => p.pick_key((c - JUMP) as u8),
            c if (ASSIGN..=*ACTIONS.end()).contains(&c) => {
                if let Some((slot, code)) = p.pick.zip(p.functions().get((c - ASSIGN) as usize).copied()) {
                    self.assign(slot, code);
                }
                return;
            }
            c if (LAYERS..LAYERS + 16).contains(&c) => {
                let layer = (c - LAYERS) as u8;
                if p.report.via.as_ref().is_some_and(|v| layer < v.layers && layer != v.layer) {
                    action = Some(Change::Read(layer));
                    p.reset_edit();
                    p.remaps_open = false;
                }
            }
            k if (KEY..KEY + 96).contains(&k) && page == Some(MAP) => p.pick_key((k - KEY) as u8),
            _ => {}
        }
        self.keyboard.fold.stale = true;
        if let Some(op) = action {
            self.start_keyboard(op);
        }
        self.hits.clear();
        self.invalidate();
    }
    /// Sets what the lights do. It shows at once and goes to the keyboard without a further click.
    fn light_click(&mut self, id: u32) {
        let p = &mut self.keyboard;
        p.notice.clear();
        p.failed = false;
        let zone = p.zone();
        if id == MORE {
            return self.open_effects();
        }
        if (ZONE..QUICK).contains(&id) {
            if p.drag.is_none() {
                p.logo = id != ZONE;
            }
        } else if let Some(mut light) = p.want[zone] {
            match id {
                POWER if light.effect == 0 => light.effect = p.effect(zone),
                POWER => {
                    p.resting[zone] = Some(light.effect);
                    light.effect = 0;
                }
                // What is off is only switched on.
                _ if light.effect == 0 => return,
                id if id < QUICK + 2 => light.effect = QUICK_FX[zone][(id - QUICK) as usize],
                id => {
                    let i = (id - COLOR) as usize;
                    let colour = PALETTE.get(i).map(|&(.., hue, saturation)| (hue, saturation)).or(p.own[zone]);
                    if let Some((hue, saturation)) = colour {
                        (light.hue, light.saturation) = (hue, saturation);
                    }
                }
            }
            p.want[zone] = Some(light);
            self.send_light();
        }
        self.hits.clear();
        self.invalidate();
    }

    fn open_effects(&mut self) {
        let p = &self.keyboard;
        let zone = p.zone();
        let effects = more_effects(zone);
        let current = effects.iter().position(|effect| *effect == p.effect(zone));
        let items = effects.iter().map(|effect| (effect_names(zone)[usize::from(*effect)].to_owned(), None)).collect();
        self.open_choice(choices::Chosen::Effect, MORE, items, current);
    }

    /// Row `i` of the list of effects.
    pub(super) fn choose_effect(&mut self, i: usize) {
        let p = &mut self.keyboard;
        let zone = p.zone();
        if let (Some(light), Some(effect)) = (&mut p.want[zone], more_effects(zone).get(i))
            && light.effect != 0
        {
            light.effect = *effect;
            self.send_light();
            self.invalidate();
        }
    }

    /// Sends the next light that is not yet as it is wanted, one at a time. True when one went out.
    fn send_light(&mut self) -> bool {
        let p = &mut self.keyboard;
        if p.pending.is_some() || p.drag.is_some() {
            return false;
        }
        let lights = p.lights();
        for (zone, now) in lights.into_iter().enumerate() {
            let (Some(now), Some(mut want)) = (now, self.keyboard.want[zone]) else { continue };
            if !want.colorable(zone) {
                // The keyboard takes a colour only together with an effect that has one.
                (want.hue, want.saturation) = (now.hue, now.saturation);
                self.keyboard.want[zone] = Some(want);
            }
            if want != now {
                self.start_keyboard(Change::Light(zone, want));
                return self.keyboard.pending.is_some();
            }
        }
        false
    }

    /// Starts moving the slider for brightness or speed when (x, y) is on it.
    pub(super) fn start_light(&mut self, x: i32, y: i32) -> bool {
        let Some(id) = self.hits.at(x, y).filter(|id| matches!(*id, LEVEL | SPEED)) else { return false };
        let p = &self.keyboard;
        if matches!(p.pending, Some((Change::Read(_) | Change::ReadLight(_), _))) {
            return false;
        }
        let (Some(r), Some(before)) = (self.hits.rect_of(id), p.want[p.zone()]) else { return false };
        // The hit area is wider than the track by the knob's half at each end.
        let half = self.px(8.0);
        let p = &mut self.keyboard;
        p.notice.clear();
        p.failed = false;
        p.drag = Some(LightDrag { id, zone: p.zone(), track: RECT { left: r.left + half, right: r.right - half, ..r }, before });
        self.move_light(x);
        self.invalidate();
        true
    }

    pub(super) fn move_light(&mut self, x: i32) -> bool {
        let p = &mut self.keyboard;
        let Some(drag) = &p.drag else { return false };
        let zone = drag.zone;
        if let Some(light) = &mut p.want[zone] {
            let before = *light;
            if drag.id == LEVEL {
                light.brightness = choose(drag.track, x, BRIGHTEST);
            } else {
                light.speed = choose(drag.track, x, fastest(zone));
            }
            if *light != before {
                self.invalidate();
            }
        }
        true
    }

    /// Lets the slider go: only now the keyboard gets the value.
    pub(super) fn release_light(&mut self, x: i32) -> bool {
        if !self.move_light(x) {
            return false;
        }
        self.keyboard.drag = None;
        self.send_light();
        self.invalidate();
        true
    }

    /// The arrow keys on a slider: about a twentieth of it.
    pub(super) fn step_light(&mut self, id: u32, up: bool) {
        let p = &mut self.keyboard;
        let zone = p.zone();
        let Some(light) = p.want[zone].as_mut().filter(|light| light.effect != 0) else { return };
        let (value, most) = if id == LEVEL { (&mut light.brightness, BRIGHTEST) } else { (&mut light.speed, fastest(zone)) };
        let step = (most / 20).max(1);
        *value = if up { value.saturating_add(step).min(most) } else { value.saturating_sub(step) };
        self.send_light();
        self.invalidate();
    }

    /// Esc, or the pointer went to another window: the slider goes back.
    pub(super) fn cancel_light(&mut self) -> bool {
        let Some(drag) = self.keyboard.drag.take() else { return false };
        self.keyboard.want[drag.zone] = Some(drag.before);
        self.invalidate();
        unsafe {
            if !self.hwnd.0.is_null() && GetCapture() == self.hwnd {
                let _ = ReleaseCapture();
            }
        }
        true
    }

    /// Whether the lit keys are on view and breathe.
    fn breathing(&self) -> bool {
        self.keyboard.lit_at.is_some() && self.keyboard.breathes() && self.look.animations && self.keyboard_tab_active()
    }

    /// After a painting: from now on the light moves by itself.
    pub(super) fn start_breathing(&mut self) {
        if !self.breathing() {
            self.keyboard.breathing_since = None;
        } else if self.keyboard.breathing_since.is_none() && !self.hwnd.0.is_null() {
            self.keyboard.breathing_since = Some(Instant::now());
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_BREATH, BREATH_STEP_MS, None);
            }
        }
    }

    /// The next step of the breathing light, drawn right into the finished picture of the window:
    /// nothing else is painted for it.
    pub(super) fn breathe(&mut self) -> Breath {
        let (Some(since), true) = (self.keyboard.breathing_since, self.breathing()) else {
            self.keyboard.breathing_since = None;
            return Breath::Over;
        };
        let covered = self.fading()
            || self.settings_open
            || self.choice.is_some()
            || self.hover.is_some_and(|id| help(id).is_some())
            || self.device_tooltip_target(self.hover).is_some();
        // After a pause it goes on from where it was.
        self.keyboard.breathing_since = Some(Instant::now());
        if covered || self.dirty || (!self.hwnd.0.is_null() && unsafe { IsIconic(self.hwnd) }.as_bool()) {
            return Breath::Held;
        }
        let passed = (since.elapsed().as_secs_f32() * 1000.0).min(100.0);
        self.keyboard.breath = (self.keyboard.breath + passed / BREATH_MS) % 2.0;
        let (Some((x, y)), Some((_, picture))) = (self.keyboard.lit_at, &self.picture) else { return Breath::Held };
        // The keys as far as the scrolled content shows them, in the window's coordinates.
        let inset = self.px(PANEL_INSET);
        let (w, h) = picture.size();
        let view = self.panel.bottom - self.panel.top - 2 * inset;
        let (from, until) = (y.max(0), (y + h).min(view));
        if until <= from {
            return Breath::Held;
        }
        let to = gui::offset(RECT { left: x, top: from, right: x + w, bottom: until }, self.panel.left, self.panel.top + inset);
        let Some(mut base) = self.base.take() else { return Breath::Held };
        self.blend_keys(&mut base, (0, from - y), to, self.keyboard.glow().1 * self.keyboard.breath_now());
        self.base = Some(base);
        Breath::Moved(to)
    }

    /// Gives the key a function: the key shows it at once, the catalog closes, and the keyboard is
    /// asked to keep it.
    fn assign(&mut self, slot: u8, code: u16) {
        let change = self.keyboard.key_change(slot, code);
        self.keyboard.reset_edit();
        if let Some(op) = change {
            self.start_keyboard(op);
        }
        self.hits.clear();
        self.invalidate();
    }
    fn reset_key(&mut self, slot: u8) {
        let cap = Layout::wave75().caps.iter().find(|cap| cap.slot == slot);
        if let Some(before) = cap.and_then(|cap| self.keyboard.original(cap)) {
            self.assign(slot, before);
        }
    }
    /// Enter in the search field.
    fn assign_first_found(&mut self) {
        let first = self.keyboard.found().and_then(|found| found.first().copied());
        if let Some((slot, code)) = self.keyboard.pick.zip(first) {
            self.assign(slot, code);
        }
    }
    /// A button of the section. Returns its width.
    fn kb_button(&mut self, b: &mut Buffer, r: RECT, id: u32, label: &str, primary: bool, enabled: bool) {
        let t = self.theme;
        let enabled = enabled && self.keyboard.pending.is_none();
        let hover = enabled && self.hover == Some(id);
        let (fill, ink) = match (enabled, primary) {
            (false, _) => (gui::mix(t.panel, t.button, 0.56), t.faint),
            (true, true) => (if hover { gui::mix(t.accent, t.text, 0.12) } else { t.accent }, t.on_accent),
            (true, false) => (if hover { t.button_hover } else { t.button }, t.text),
        };
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        b.rrect(r.left as f32, r.top as f32, w as f32, h as f32, 9.0 * self.s, fill, 1.0);
        let f = self.fonts.get(self.px(12.0), 600, Face::Text);
        let inner = RECT { left: r.left + self.px(6.0), right: r.right - self.px(6.0), ..r };
        b.text(label, f, ink, inner, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        if enabled {
            self.hits.add(r, id);
        }
    }

    /// Buttons from right to left in the line at `y`, as wide as their texts. Returns where the
    /// leftmost one begins.
    fn kb_buttons(&mut self, b: &mut Buffer, right: i32, y: i32, buttons: &[(u32, String, bool, bool)]) -> i32 {
        let f = self.fonts.get(self.px(12.0), 600, Face::Text);
        let mut right = right;
        for (id, label, primary, enabled) in buttons {
            let width = b.measure(label, f).cx + self.px(28.0);
            self.kb_button(b, rect(right - width, y, width, self.px(33.0)), *id, label, *primary, *enabled);
            right -= width + self.px(8.0);
        }
        right
    }

    /// Configure for a keyboard: its sections and the one that is chosen.
    pub(super) fn keyboard_tab(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32) -> i32 {
        if test_only(&self.status) {
            return self.key_tester(b, pad, y + self.px(12.0), w);
        }
        if crate::drivers::aula::g75::supported(&self.status) {
            return self.tuning_rows(b,pad,y,w);
        }
        let page = self.keyboard_page();
        let y = self.keyboard_head(b, pad, y + self.px(18.0 - PANEL_INSET), w, page);
        let bottom = match page {
            Some(MAP) => return self.key_mapping(b, pad, y, w),
            Some(RGB) => self.keyboard_lighting(b, pad, y, w),
            Some(TEST) => self.key_tester(b, pad, y, w),
            Some(VIA) => self.via_setup(b, pad, y, w),
            Some(_) => self.fn_keys(b, pad, y, w),
            None => return self.remark(b, pad, y, w, &tr("Loading..."), self.theme.dim),
        };
        let p = &self.keyboard;
        let (text, c) = if !p.notice.is_empty() {
            (p.notice.clone(), if p.failed { self.theme.red } else { self.theme.dim })
        } else if page == Some(RGB) && p.want[p.zone()].is_none() {
            (tr("Change not confirmed. Refresh to check."), self.theme.red)
        } else if page == Some(RGB) {
            (tr("Lighting preview only"), self.theme.dim)
        } else if page == Some(VIA) && self.keyboard_live() && !p.report.receiver && p.report.via.is_none() {
            (tr("Close VIA or PMO HUB and refresh."), self.theme.dim)
        } else {
            return bottom;
        };
        self.remark(b, pad, bottom + self.px(12.0), w, &text, c)
    }

    /// The names of the sections, the shown one underlined, and on the right the light's switch, or
    /// reading the keyboard anew and copying what was found.
    fn keyboard_head(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32, page: Option<u32>) -> i32 {
        let t = self.theme;
        let s = self.s;
        let height = self.px(45.0);
        b.fill(pad, y + height - 1, w - 2 * pad, 1, t.stroke);

        let size = self.px(34.0);
        let mut right = w - pad;
        let gf = self.fonts.get(self.px(15.0), 400, Face::Icons);
        let pages = self.keyboard_pages();
        if page == Some(RGB) {
            right = self.light_switch(b, right, y, size);
        }
        let p = &self.keyboard;
        let (ready, report) = (p.pending.is_none() && self.keyboard_live() && !p.report.receiver, !p.report.diagnostics.is_empty());
        let tools = [(COPY, "\u{E8C8}", report), (REFRESH, "\u{E72C}", ready)];
        let needs_refresh = p.failed || p.keys().is_none() || p.lights().contains(&None);
        for (id, icon, on) in tools.into_iter().filter(|(id, ..)| page != Some(RGB) || (*id == REFRESH && needs_refresh)) {
            let r = rect(right - size, y, size, size);
            if on {
                b.rrect(r.left as f32, r.top as f32, size as f32, size as f32, 9.0 * s, if self.hover == Some(id) { t.button_hover } else { t.button }, 1.0);
                self.hits.add(r, id);
            }
            b.text(icon, gf, if on { t.text } else { t.faint }, r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            right -= size + self.px(8.0);
        }

        let tabs: Vec<(u32, String, &str)> = pages
            .into_iter()
            .map(|id| match id {
                MAP => (id, tr("Key mapping"), "\u{E765}"),
                RGB => (id, tr("Lighting"), "\u{E706}"),
                TEST => (id, tr("Key test"), "\u{E73E}"),
                VIA => (id, "VIA".into(), "\u{E774}"),
                _ => (id, "Fn".into(), "\u{E897}"),
            })
            .collect();
        // Smaller, then without the signs, where the names are long or the window is narrow.
        let room = right - self.px(8.0) - pad;
        let forms = [(14.0, 21.0, 24.0), (13.0, 14.0, 22.0), (13.0, 14.0, 0.0), (12.0, 10.0, 0.0)];
        let mut widths = Vec::new();
        let mut form = forms[0];
        for candidate in forms {
            form = candidate;
            let f = self.fonts.get(self.px(form.0), 600, Face::Text);
            widths = tabs.iter().map(|(_, name, _)| b.measure(name, f).cx + self.px(form.2) + 1).collect();
            if widths.iter().sum::<i32>() + self.px(form.1) * (tabs.len() as i32 - 1) <= room {
                break;
            }
        }
        let f = self.fonts.get(self.px(form.0), 600, Face::Text);
        let mut x = pad;
        for ((id, name, icon), width) in tabs.iter().zip(widths) {
            let r = rect(x, y, width.min((pad + room - x).max(0)), height);
            let on = page == Some(*id);
            let c = if on { t.accent } else if self.hover == Some(*id) { t.text } else { t.dim };
            let line = RECT { bottom: r.bottom - self.px(6.0), ..r };
            if form.2 > 0.0 {
                b.text(icon, gf, c, RECT { right: line.left + self.px(16.0), ..line }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            b.text(name, f, c, RECT { left: line.left + self.px(form.2), ..line }, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            if on {
                let thick = self.px(2.0).max(1);
                b.fill(r.left, r.bottom - thick, r.right - r.left, thick, t.accent);
            } else {
                self.hits.add(r, *id);
            }
            x += width + self.px(form.1);
        }
        y + height + self.px(17.0)
    }

    /// The keyboard with what its keys do, below it the layers, the changed keys and, for a key that
    /// is picked, everything it can be made to do.
    fn key_mapping(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32) -> i32 {
        let width = w - 2 * pad;
        let layout = Layout::wave75();
        let shown: Vec<Shown> = layout.caps.iter().map(|cap| self.keyboard.shown(cap)).collect();
        let top = self.draw_keys(b, (pad, y), width, w, layout, &shown) + self.px(17.0);
        let bottom = self.key_toolbar(b, pad, top, w);
        let bottom = self.key_notice(b, pad, bottom, w);
        self.key_fold(b, pad, bottom, w)
    }

    /// The layers on the left, the picked key in the middle, the changed keys on the right.
    fn key_toolbar(&mut self, b: &mut Buffer, pad: i32, top: i32, w: i32) -> i32 {
        let t = self.theme;
        let height = self.px(35.0);
        let line = DT_VCENTER | DT_SINGLELINE;
        let small = self.fonts.get(self.px(12.0), 400, Face::Text);
        let mut right = w - pad;
        if let Some(count) = self.keyboard.counted() {
            let text = trf("Remapped: {n}", &[("n", &count.to_string())]);
            let text_w = b.measure(&text, small).cx + 1;
            let r = rect(right - text_w - self.px(44.0), top, text_w + self.px(44.0), height);
            let (any, open) = (count > 0, self.keyboard.remaps_open);
            let c = if any && (self.hover == Some(REMAPS) || open) { t.text } else if any { t.dim } else { t.faint };
            b.circle(r.left as f32 + 8.0 * self.s, (r.top + height / 2) as f32, 3.0 * self.s, if any { t.accent } else { t.faint }, 1.0);
            b.text(&text, small, c, RECT { left: r.left + self.px(18.0), ..r }, DT_LEFT | line);
            if any {
                let arrows = self.fonts.get(self.px(10.0), 400, Face::Icons);
                b.text(if open { "\u{E70E}" } else { "\u{E70D}" }, arrows, c, RECT { left: r.right - self.px(18.0), ..r }, DT_CENTER | line);
                self.hits.add(r, REMAPS);
            }
            right = r.left - self.px(12.0);
        }
        let mut left = pad;
        let mut bottom = top + height;
        let names = self.keyboard.layer_names();
        if names.len() > 1 {
            let layer = Some(usize::from(self.keyboard.layer()));
            let title = tr("Layer");
            let title_w = b.measure(&title, small).cx + 1;
            b.text(&title, small, t.dim, rect(pad, top, title_w, height), DT_LEFT | line);
            let from = pad + title_w + self.px(10.0);
            let widths = self.segment_widths(b, &names, 44.0);
            let total = widths.iter().sum::<i32>() + names.len() as i32 * self.px(2.0) + self.px(6.0);
            if from + total <= right {
                left = self.segment_row(b, (from, top), height, &widths, LAYERS, &names, layer, true) + self.px(12.0);
            } else {
                bottom = self.segments(b, (pad, w - pad), (top, height), 0, LAYERS, &names, layer, true, 40.0) - self.px(12.0);
                left = right;
            }
        }
        if self.keyboard.pick.is_none() {
            return bottom;
        }
        // In the middle of the panel if it fits there, else between the others, else below them.
        let wanted = self.binding_width(b);
        if right - left >= wanted.min(self.px(170.0)) {
            let width = wanted.min(right - left);
            let x = ((w - width) / 2).clamp(left, right - width);
            self.key_binding(b, rect(x, top, width, height));
        } else {
            self.key_binding(b, rect(pad, bottom + self.px(4.0), wanted.min(w - 2 * pad), height));
            bottom += self.px(4.0) + height;
        }
        bottom
    }

    /// "F → Original key": the picked key and what it does now.
    fn binding(&self) -> Option<(String, String, bool)> {
        let p = &self.keyboard;
        let cap = Layout::wave75().caps.iter().find(|cap| Some(cap.slot) == p.pick)?;
        let code = p.keys()?[usize::from(cap.slot)];
        let changed = p.remapped(cap);
        let does = if code == cap.code && !changed { tr("Original key") } else { p.offer()?.label(code) };
        Some((name(cap.code), does, changed))
    }

    fn binding_width(&mut self, b: &mut Buffer) -> i32 {
        let Some((from, to, changed)) = self.binding() else { return 0 };
        let (strong, plain) = (self.fonts.get(self.px(12.5), 600, Face::Text), self.fonts.get(self.px(12.5), if changed { 600 } else { 400 }, Face::Text));
        b.measure(&from, strong).cx + b.measure(&to, plain).cx + self.px(33.0 + 5.0 + 29.0) + 2
    }

    fn key_binding(&mut self, b: &mut Buffer, r: RECT) {
        let Some((from, to, changed)) = self.binding() else { return };
        let t = self.theme;
        let line = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
        let strong = self.fonts.get(self.px(12.5), 600, Face::Text);
        let plain = self.fonts.get(self.px(12.5), if changed { 600 } else { 400 }, Face::Text);
        let icons = self.fonts.get(self.px(13.0), 400, Face::Icons);
        let size = self.px(29.0);
        let reset = rect(r.right - size, r.top + (r.bottom - r.top - size) / 2, size, size);
        let from_w = (b.measure(&from, strong).cx + 1).min((r.right - r.left) / 2);
        b.text(&from, strong, t.text, RECT { right: r.left + from_w, ..r }, line);
        let x = r.left + from_w;
        b.text("\u{E72A}", icons, t.dim, RECT { left: x, right: x + self.px(33.0), ..r }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        b.text(&to, plain, if changed { t.accent } else { t.dim }, RECT { left: x + self.px(33.0), right: reset.left - self.px(5.0), ..r }, line);
        self.reset_button(b, reset, RESET, changed);
    }

    /// The arrow that gives a key its former function back.
    fn reset_button(&mut self, b: &mut Buffer, r: RECT, id: u32, on: bool) {
        let t = self.theme;
        if on && self.hover == Some(id) {
            b.rrect(r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, 8.0 * self.s, gui::mix(t.button, t.accent, 0.14), 1.0);
        }
        let f = self.fonts.get(self.px(13.0), 400, Face::Icons);
        b.text("\u{E7A7}", f, if on { t.dim } else { gui::mix(t.dim, t.panel, 0.6) }, r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        if on {
            self.hits.add(r, id);
        }
    }

    /// Why a key cannot be changed, or what went wrong.
    fn key_notice(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32) -> i32 {
        let p = &self.keyboard;
        if p.notice.is_empty() {
            return y;
        }
        let (text, c) = (p.notice.clone(), if p.failed { self.theme.red } else { self.theme.dim });
        self.remark(b, pad, y + self.px(10.0), w, &text, c) - self.px(10.0)
    }

    /// What unfolds below: the catalog for the picked key or the list of changed keys. It is drawn
    /// aside once and uncovered from the top, so that nothing above it moves.
    fn key_fold(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32) -> i32 {
        let open = self.keyboard.pick.is_some() || (self.keyboard.remaps_open && self.keyboard.counted().is_some_and(|n| n > 0));
        let moving = self.keyboard.fold.moving();
        if open && (!moving || self.keyboard.fold.stale || self.keyboard.fold.content.is_none()) {
            let outside = std::mem::take(&mut self.hits);
            let content = if self.keyboard.pick.is_some() { self.catalog(pad, w) } else { self.remap_list(pad, w) };
            self.keyboard.fold.hits = std::mem::replace(&mut self.hits, outside);
            self.keyboard.fold.content = content;
            self.keyboard.fold.stale = false;
        }
        let wanted = if open { self.keyboard.fold.content.as_ref().map_or(0, |content| content.size().1) } else { 0 };
        if wanted != self.keyboard.fold.target {
            self.fold_to(wanted);
        }
        let fold = &mut self.keyboard.fold;
        let Some(content) = fold.content.as_ref().filter(|_| fold.px > 0) else {
            fold.content = None;
            return y;
        };
        let shown = fold.px.min(content.size().1);
        b.draw_part(content, (0, 0), rect(0, y, w, shown), fold.opacity);
        if open && !fold.moving() {
            let hits = std::mem::take(&mut fold.hits);
            self.hits.append_at(hits, 0, y);
        }
        y + self.keyboard.fold.px
    }

    /// Lets the fold grow or shrink to `height` from where it is now.
    fn fold_to(&mut self, height: i32) {
        let animated = self.look.animations && !self.hwnd.0.is_null();
        self.keyboard.fold.go(height, animated);
        if self.hwnd.0.is_null() {
            return;
        }
        if animated {
            self.start_anim();
        }
        if height > 0 {
            // The window makes room when this painting is done.
            let _ = unsafe { PostMessageW(Some(self.hwnd), WM_DASH_ROOM, WPARAM(0), LPARAM(0)) };
        }
    }

    /// The window with room for what unfolds, when it is too low for it. It stays as high
    /// afterwards: nothing jumps when the next key is picked.
    pub(super) fn window_for_fold(&self) -> Option<RECT> {
        let fold = &self.keyboard.fold;
        if !self.keyboard_tab_active() || fold.target == 0 || self.hwnd.0.is_null() || unsafe { IsIconic(self.hwnd) }.as_bool() {
            return None;
        }
        let by = self.fitted_height? - fold.drawn + fold.target - self.panel_room;
        let mut r = RECT::default();
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe {
            GetWindowRect(self.hwnd, &mut r).ok()?;
            GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut mi).ok().ok()?;
        }
        (by > 0).then(|| device_tiles::grown_window(r, by, mi.rcWork)).filter(|grown| *grown != r)
    }

    /// Key by key: what is printed on it, what it does instead, and the way back.
    fn remap_list(&mut self, pad: i32, w: i32) -> Option<Buffer> {
        let t = self.theme;
        let remaps = self.keyboard.remaps();
        let width = w - 2 * pad;
        let top = self.px(12.0);
        let mut b = Buffer::new(w, top + self.px(6.0) + remaps.len() as i32 * self.px(REMAP_ROW))?;
        b.clear(t.panel);
        b.fill(pad, top, width, 1, t.stroke);
        let line = DT_VCENTER | DT_SINGLELINE;
        let (small, strong) = (self.fonts.get(self.px(12.0), 400, Face::Text), self.fonts.get(self.px(12.0), 600, Face::Text));
        let icons = self.fonts.get(self.px(13.0), 400, Face::Icons);
        let mut y = top + self.px(6.0);
        for (cap, code) in remaps {
            let whole = rect(pad, y, width, self.px(REMAP_ROW));
            let size = self.px(29.0);
            let reset = rect(whole.right - size - self.px(2.0), y + (self.px(REMAP_ROW) - size) / 2, size, size);
            let id = JUMP + u32::from(cap.slot);
            let row = RECT { right: reset.left - self.px(5.0), ..whole };
            if self.hover == Some(id) {
                b.rrect(row.left as f32, row.top as f32, (row.right - row.left) as f32, (row.bottom - row.top) as f32, 8.0 * self.s, t.button, 1.0);
            }
            self.hits.add(row, id);
            let inner = RECT { left: row.left + self.px(10.0), right: row.right - self.px(10.0), ..row };
            let does = self.keyboard.offer().map(|offer| offer.label(code)).unwrap_or_default();
            b.text(&name(cap.code), small, t.text, inner, DT_LEFT | line);
            b.text("\u{E72A}", icons, t.dim, inner, DT_CENTER | line);
            b.text(&does, strong, t.accent, inner, DT_RIGHT | line);
            self.reset_button(&mut b, reset, RESET_ROW + u32::from(cap.slot), true);
            y = whole.bottom;
        }
        Some(b)
    }

    /// Height of a row of the catalog and the gap between two, for a panel `w` px wide.
    fn lanes(&self, w: i32) -> (i32, i32) {
        let part = w as f32 / self.s / 100.0;
        (self.px((4.7 * part).clamp(28.0, 34.0)), self.px((0.7 * part).clamp(3.0, 6.0)))
    }

    /// The functions the picked key can get: groups and a search above them.
    fn catalog(&mut self, pad: i32, w: i32) -> Option<Buffer> {
        let t = self.theme;
        let width = w - 2 * pad;
        let (lane, gap) = self.lanes(w);
        let group = self.keyboard.group_on_view();
        let found = self.keyboard.found();
        let searching = self.keyboard.search.is_some();
        let offer = self.keyboard.offer()?;
        let groups: Vec<(Group, String)> = offer.groups().into_iter().map(|group| (group, group.title())).collect();
        let codes = found.clone().unwrap_or_else(|| offer.codes(group));
        let place = found.is_none().then_some(group);
        let functions: Vec<(u16, String, RECT)> =
            actions::places(&offer, place, &codes, width, lane, gap).into_iter().map(|(code, r)| (code, offer.label(code), r)).collect();
        let now = self.keyboard.pick.and_then(|slot| self.keyboard.keys().map(|keys| keys[usize::from(slot)]));

        let top = self.px(12.0);
        let head = rect(pad, top + self.px(13.0), width, self.px(36.0));
        let grid = head.bottom + self.px(12.0);
        let mut b = Buffer::new(w, grid + actions::height(codes.len(), place, lane, gap) + 1)?;
        b.clear(t.panel);
        b.fill(pad, top, width, 1, t.stroke);
        self.catalog_head(&mut b, head, &groups, group, searching);
        let plain = matches!(place, Some(Group::Basic | Group::Nav | Group::Pad));
        for (i, (code, label, r)) in functions.into_iter().enumerate() {
            let r = gui::offset(r, pad, grid);
            let id = ASSIGN + i as u32;
            let chosen = now == Some(code);
            self.function_tile(&mut b, r, id, code, (!plain).then_some(label.as_str()), chosen);
            self.hits.add(r, id);
        }
        if codes.is_empty() {
            let f = self.fonts.get(self.px(13.0), 400, Face::Text);
            let room = RECT { left: pad, top: grid, right: w - pad, bottom: b.size().1 };
            b.text(&tr("No matching keys"), f, t.dim, room, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
        Some(b)
    }

    /// The groups and the search, or the field that is searched with.
    fn catalog_head(&mut self, b: &mut Buffer, r: RECT, groups: &[(Group, String)], chosen: Group, searching: bool) {
        let t = self.theme;
        let s = self.s;
        let middle = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
        let height = r.bottom - r.top;
        let button = rect(r.right - height, r.top, height, height);
        let (id, icon) = if searching { (FIND_CLOSE, "\u{E711}") } else { (FIND, "\u{E721}") };
        let fill = if self.hover == Some(id) { gui::mix(t.button, t.accent, 0.14) } else { t.button };
        b.rrect(button.left as f32, button.top as f32, height as f32, height as f32, 9.0 * s, fill, 1.0);
        let icons = self.fonts.get(self.px(14.0), 400, Face::Icons);
        b.text(icon, icons, t.text, button, middle);
        self.hits.add(button, id);

        let bar = RECT { right: button.left - self.px(8.0), ..r };
        let (bw, bh) = ((bar.right - bar.left) as f32, height as f32);
        if searching {
            b.card(bar.left as f32, bar.top as f32, bw, bh, 9.0 * s, t.deep, t.accent);
            b.text("\u{E721}", icons, t.dim, RECT { left: bar.left + self.px(12.0), right: bar.left + self.px(28.0), ..bar }, middle);
            self.hits.add(RECT { left: bar.left + self.px(36.0), right: bar.right - self.px(12.0), ..bar }, FIELD);
            return;
        }
        b.rrect(bar.left as f32, bar.top as f32, bw, bh, 10.0 * s, t.deep, 1.0);
        // Each as wide as its name, and what is left over shared out among all.
        let edge = self.px(3.0);
        let room = bar.right - bar.left - 2 * edge;
        let mut size = self.px(12.5);
        let mut widths: Vec<i32>;
        loop {
            let f = self.fonts.get(size, 600, Face::Text);
            widths = groups.iter().map(|(_, name)| b.measure(name, f).cx + self.px(10.0)).collect();
            if widths.iter().sum::<i32>() <= room || size <= 7 {
                break;
            }
            size -= 1;
        }
        let spare = (room - widths.iter().sum::<i32>()).max(0);
        let count = groups.len() as i32;
        let mut x = bar.left + edge;
        for (i, ((group, name), width)) in groups.iter().zip(widths).enumerate() {
            let i = i as i32;
            let width = width + spare * (i + 1) / count - spare * i / count;
            let cell = rect(x, bar.top + edge, width, height - 2 * edge);
            let id = GROUP + i as u32;
            let on = *group == chosen;
            let (fill, c) = if on {
                (Some(gui::mix(t.deep, t.accent, 0.15)), t.accent)
            } else if self.hover == Some(id) {
                (Some(t.card), t.text)
            } else {
                (None, t.dim)
            };
            if let Some(fill) = fill {
                b.rrect(cell.left as f32, cell.top as f32, width as f32, (height - 2 * edge) as f32, 7.0 * s, fill, 1.0);
            }
            let f = self.fonts.get(size, if on { 600 } else { 400 }, Face::Text);
            b.text(name, f, c, cell, middle);
            if !on {
                self.hits.add(cell, id);
            }
            x += width;
        }
    }

    /// One function: what would stand on the key, or its sign and its name.
    fn function_tile(&mut self, b: &mut Buffer, r: RECT, id: u32, code: u16, label: Option<&str>, chosen: bool) {
        let t = self.theme;
        let s = self.s;
        let (x, y, w, h) = (r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32);
        let hover = self.hover == Some(id);
        let fill = if chosen || hover { gui::mix(t.button, t.accent, 0.17) } else { gui::mix(t.button, t.card, 0.1) };
        if chosen {
            b.card(x, y, w, h, 7.0 * s, fill, t.accent);
        } else {
            b.rrect(x, y, w, h, 7.0 * s, fill, 1.0);
        }
        let ink = if chosen { t.accent } else { t.text };
        let weight = if chosen { 600 } else { 400 };
        let middle = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
        let is_fn = label.is_none() && held_layer(code).is_some();
        let legend = if is_fn { Legend { text: "Fn".into(), ..Default::default() } } else { legend(code) };
        let inner = RECT { left: r.left + self.px(4.0), right: r.right - self.px(4.0), ..r };
        let room = inner.right - inner.left;
        let Some(label) = label else {
            if let Some(icon) = legend.icon {
                let f = self.fonts.get(self.px(15.0), 400, Face::Icons);
                return b.text(&icon.to_string(), f, ink, r, middle);
            }
            let (f, _) = self.fitting(b, &legend.text, room, 13.0, weight);
            return b.text(&legend.text, f, ink, inner, middle);
        };
        if (0x5200..=0x52DF).contains(&code) {
            // Layer keys: the code VIA has for them and what it means.
            let half = (r.top + r.bottom) / 2;
            let strong = self.fonts.get(self.px(12.5), 600, Face::Text);
            let (f, _) = self.fitting(b, label, room, 11.5, 400);
            b.text(&legend.text, strong, ink, RECT { top: half - self.px(16.0), bottom: half, ..inner }, middle);
            return b.text(label, f, if chosen { t.accent } else { t.dim }, RECT { top: half, bottom: half + self.px(15.0), ..inner }, middle | DT_END_ELLIPSIS);
        }
        let sign = if legend.icon.is_some() { self.px(22.0) } else { 0 };
        let (f, text_w) = self.fitting(b, label, room - sign, 12.5, weight);
        let left = r.left + ((r.right - r.left) - text_w - sign) / 2;
        if let Some(icon) = legend.icon {
            let icons = self.fonts.get(self.px(15.0), 400, Face::Icons);
            b.text(&icon.to_string(), icons, if chosen { t.accent } else { t.dim }, RECT { left, right: left + self.px(16.0), ..r }, middle);
        }
        b.text(label, f, ink, RECT { left: left + sign, right: left + sign + text_w + 1, ..r }, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }

    /// The font of up to `size` units in which `text` fits into `room` px, and its width there.
    fn fitting(&mut self, b: &mut Buffer, text: &str, room: i32, size: f32, weight: i32) -> (HFONT, i32) {
        let least = self.px(9.0).max(6);
        let mut px = self.px(size);
        loop {
            let f = self.fonts.get(px, weight, Face::Text);
            let width = b.measure(text, f).cx;
            if width <= room || px <= least {
                return (f, width.min(room));
            }
            px -= 1;
        }
    }

    // ---- the search field: a real edit control, for the caret, selection and the clipboard

    /// Opens the search in the place of the groups. Returns the field, to be shown and focused
    /// when the dashboard is free again.
    fn open_key_search(&mut self) -> Option<HWND> {
        if self.keyboard.pick.is_none() || self.keyboard.fold.moving() || self.search_edit.is_some() {
            return None;
        }
        let find = self.hits.rect_of(FIND)?;
        let left = self.panel.left + self.px(PANEL_PAD) + self.px(36.0);
        let r = RECT { left, top: find.top, right: find.left - self.px(8.0 + 12.0), bottom: find.bottom };
        let height = self.px(18.0);
        let edit = unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("EDIT"),
                None,
                WS_CHILD | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                r.left,
                r.top + (r.bottom - r.top - height) / 2,
                r.right - r.left,
                height,
                Some(self.hwnd),
                None,
                Some(hinst.into()),
                None,
            )
            .ok()?
        };
        let font = self.fonts.get(self.px(13.0), 400, Face::Text);
        unsafe {
            SendMessageW(edit, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(0)));
            SendMessageW(edit, EM_LIMITTEXT, Some(WPARAM(40)), None);
            // What to type, until something is.
            let cue = HSTRING::from(tr("Find a key or action"));
            SendMessageW(edit, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
        }
        self.search_edit = Some(edit);
        self.keyboard.search = Some(String::new());
        self.keyboard.fold.stale = true;
        self.hits.clear();
        self.invalidate();
        Some(edit)
    }

    /// The field after a painting: where its place is now, or gone with its search.
    pub(super) fn place_search(&mut self) {
        let Some(edit) = self.search_edit else { return };
        let place = self.hits.rect_of(FIELD).filter(|_| self.keyboard_tab_active() && self.keyboard.search.is_some() && !self.settings_open);
        unsafe {
            let Some(r) = place else {
                self.search_edit = None;
                self.keyboard.search = None;
                self.keyboard.fold.stale = true;
                let _ = SetFocus(Some(self.hwnd));
                let _ = DestroyWindow(edit);
                return self.invalidate();
            };
            let height = self.px(18.0);
            let (x, y) = (r.left, r.top + (r.bottom - r.top - height) / 2);
            let mut now = RECT::default();
            let mut at = POINT { x, y };
            let _ = ClientToScreen(self.hwnd, &mut at);
            if GetWindowRect(edit, &mut now).is_ok() && (now.left, now.top, now.right - now.left) != (at.x, at.y, r.right - r.left) {
                let _ = SetWindowPos(edit, None, x, y, r.right - r.left, height, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }

    /// Closes the search; the groups are back with the next painting.
    fn close_key_search(&mut self) {
        self.keyboard.search = None;
        self.keyboard.fold.stale = true;
        self.hits.clear();
        self.invalidate();
    }

    fn key_search_typed(&mut self, edit: HWND, text: String) {
        if self.search_edit == Some(edit) && self.keyboard.search.as_ref().is_some_and(|before| *before != text) {
            self.keyboard.search = Some(text);
            self.keyboard.fold.stale = true;
            self.hits.clear();
            self.invalidate();
        }
    }
}

// The field sends messages to this window while it is created and focused: outside the borrow.
pub(super) fn show_key_search() {
    if let Some(edit) = with(|d| d.open_key_search()).flatten() {
        unsafe {
            let _ = ShowWindow(edit, SW_SHOW);
            let _ = SetFocus(Some(edit));
        }
    }
}

/// The text of the search field changed (EN_CHANGE).
pub(super) fn search_changed(edit: HWND) {
    let mut text = [0_u16; 64];
    let n = unsafe { GetWindowTextW(edit, &mut text) }.max(0) as usize;
    with(|d| d.key_search_typed(edit, String::from_utf16_lossy(&text[..n])));
}

/// Keys the search field does not handle itself.
pub(super) fn pre_translate_search(msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN || with(|d| d.search_edit != Some(msg.hwnd)).unwrap_or(true) {
        return false;
    }
    match VIRTUAL_KEY(msg.wParam.0 as u16) {
        VK_ESCAPE => {
            with(|d| d.close_key_search());
        }
        VK_RETURN => {
            with(|d| d.assign_first_found());
        }
        // On to what was found.
        VK_TAB | VK_DOWN => {
            let window = with(|d| {
                d.hits.rect_of(ASSIGN)?;
                d.focus_on(ASSIGN);
                Some(d.hwnd)
            });
            if let Some(hwnd) = window.flatten() {
                let _ = unsafe { SetFocus(Some(hwnd)) };
            }
        }
        VK_A if unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0 => select_dpi_edit_text(msg.hwnd),
        _ => return false,
    }
    true
}

impl Dash {
    /// Use the same navigation block and number pad for every physical layout.
    pub(super) fn test_diagram(&mut self, b: &mut Buffer, pad: i32, y: i32, width: i32, w: i32) -> i32 {
        let t = self.theme;
        let p = self.lab.as_ref().map_or(&self.keyboard.tester, |lab| &lab.keys);
        let layout = Layout::full_size();
        let shown: Vec<Shown> = layout
            .caps
            .iter()
            .map(|cap| {
                let code = scan(cap.code);
                let mark = match code {
                    None => Mark::Faint,
                    Some(code) if p.down.contains(&code) => Mark::Chosen,
                    Some(code) if p.repeats.get(&code).is_some_and(|r| r.suspect.count > 0) => Mark::Suspect,
                    Some(code) if p.repeats.get(&code).is_some_and(|r| r.fast.count > 0) => Mark::Repeated,
                    Some(code) if p.repeats.contains_key(&code) => Mark::NormalGap,
                    Some(code) if p.seen.contains(&code) => Mark::Seen,
                    Some(_) => Mark::Usual,
                };
                Shown { legend: printed(cap), mark, ..Default::default() }
            })
            .collect();
        let count = format!("{}  {}     /     {}  {}", tr("Held"), p.down.len(), tr("Peak"), p.peak);
        let line = rect(pad, y, width, self.px(20.0));
        let (strong, small) = (self.fonts.get(self.px(13.0), 600, Face::Text), self.fonts.get(self.px(12.0), 400, Face::Text));
        let count_w = b.measure(&count, small).cx + 1;
        let one = DT_VCENTER | DT_SINGLELINE;
        b.text(&tr("Press keys in this window"), strong, t.text, RECT { right: line.right - count_w - self.px(12.0), ..line }, DT_LEFT | DT_END_ELLIPSIS | one);
        b.text(&count, small, t.dim, line, DT_RIGHT | one);
        let summary = |suspect: bool| {
            let mut rows: Vec<_> = p.repeats.iter().filter_map(|(&code, r)| {
                let bucket = if suspect { &r.suspect } else { &r.fast };
                (bucket.count > 0).then_some((code, bucket))
            }).collect();
            rows.sort_by_key(|(code, r)| (std::cmp::Reverse(r.count), *code));
            let total: u64 = rows.iter().map(|(_, r)| r.count).sum();
            let details = rows.iter().map(|(code, r)| {
                let key = layout.caps.iter().find(|cap| scan(cap.code) == Some(*code))
                    .map_or_else(|| format!("#{code:03X}"), |cap| name(cap.code));
                format!("{key} ×{}", r.label())
            }).collect::<Vec<_>>().join("     ·     ");
            (total, details)
        };
        let rows = [(tr("Quick repeats"), summary(false), t.orange), (tr("Possible chatter"), summary(true), t.red)];
        let bottom = self.draw_keys(b, (pad, line.bottom + self.px(12.0)), width, w, layout, &shown);
        let y = bottom + self.px(16.);
        b.fill(pad, y, width, 1, t.stroke);
        for (i, (label, (total, details), color)) in rows.into_iter().enumerate() {
            let title = format!("{label}   {total}");
            let title_w = b.measure(&title, strong).cx + self.px(14.);
            let ink = if total > 0 { color } else { t.dim };
            let row = rect(pad, y + self.px(8. + i as f32 * 25.), width, self.px(24.));
            b.text(&title, strong, ink, row, DT_LEFT | one);
            b.text(&details, strong, ink, RECT { left: pad + title_w, ..row }, DT_RIGHT | DT_END_ELLIPSIS | one);
        }
        let hint = lab::timing::hint();
        b.text(&hint, small, t.dim, rect(pad, y + self.px(61.), width, self.px(32.)), DT_LEFT | DT_WORDBREAK);
        bottom + self.px(REPEAT_FOOTER)
    }

    fn key_tester(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32) -> i32 {
        let top = self.test_diagram(b, pad, y, w - 2 * pad, w) + self.px(17.0);
        let windows = format!("Windows  \u{B7}  {}", tr("Keyboard"));
        self.kb_buttons(b, w - pad, top, &[(CLEAR, tr("Clear"), false, true), (WINDOWS, windows, false, true)]);
        top + self.px(33.0)
    }

    /// How a Wave 75 gets into VIA; beside a keyboard whose settings cannot be read, why.
    fn via_setup(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32) -> i32 {
        let t = self.theme;
        let width = w - 2 * pad;
        let p = &self.keyboard;
        let live = self.keyboard_live();
        let status = match &p.report.via {
            Some(v) if live => format!("USB  \u{B7}  VIA v{}  \u{B7}  {} \u{D7} {}", v.version, v.layers, tr("Layer")),
            _ if p.report.hub => "PMO HUB".into(),
            _ if !self.status.connected => tr("Disconnected"),
            _ if self.status.asleep => tr("Asleep"),
            _ if p.report.receiver => tr("2.4 GHz receiver"),
            _ => tr("USB cable"),
        };
        let reason = if p.report.hub {
            Some(tr("PMO HUB firmware. VIA settings unavailable."))
        } else if p.report.via.is_none() {
            Some(tr("Wave 75 settings require USB and VIA firmware."))
        } else {
            None
        };
        let one = DT_VCENTER | DT_SINGLELINE;
        let (strong, body) = (self.fonts.get(self.px(13.0), 600, Face::Text), self.fonts.get(self.px(13.0), 400, Face::Text));
        let line = rect(pad, y, width, self.px(22.0));
        b.text("PMO Wave 75 RGB", strong, t.text, line, DT_LEFT | one);
        b.text(&status, body, t.accent, line, DT_RIGHT | one);
        let mut top = line.bottom + self.px(8.0);
        if let Some(reason) = reason {
            top = self.remark(b, pad, top, w, &reason, t.dim);
        }
        let steps = [
            ("USB", "Wave 75 RGB   \u{B7}   Wired Mode   \u{B7}   36B0:3009"),
            ("Chrome / Edge", "usevia.app   \u{2192}   Settings   \u{2192}   Show Design tab"),
            ("Design", "Use V2 definitions   \u{2192}   OFF   \u{B7}   Load Draft Definition   \u{2192}   Wave75-RGB.json"),
            ("Configure", "Authorize device   \u{2192}   WAVE 75 RGB"),
        ];
        let label = self.px(130.0).min(width / 3);
        for (title, detail) in steps {
            b.fill(pad, top, width, 1, t.stroke);
            let height = b.wrapped_height(detail, body, width - label).max(self.px(18.0)) + self.px(22.0);
            b.text(title, strong, t.text, rect(pad, top + self.px(11.0), label, height), DT_LEFT | DT_SINGLELINE);
            b.text(detail, body, t.dim, rect(pad + label, top + self.px(11.0), width - label, height), DT_LEFT | DT_WORDBREAK);
            top += height;
        }
        top += self.px(8.0);
        let save = format!("{} JSON", tr("Save"));
        self.kb_buttons(b, w - pad, top, &[(OPEN_VIA, "usevia.app  \u{2197}".into(), true, true), (WOBKEY, "WOBKEY JSON  \u{2197}".into(), false, true), (SAVE_JSON, save, false, true)]);
        top + self.px(33.0)
    }

    /// What the Wave 75 does with Fn held down.
    fn fn_keys(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32) -> i32 {
        let t = self.theme;
        let items = [
            ("Fn + Backspace", tr("Battery level")),
            ("Fn + Win", tr("Windows key lock")),
            ("Fn + N", "NKRO   /   6KRO".into()),
            ("Fn + Del", tr("Lighting")),
            ("Fn + \u{2191}   /   \u{2193}", tr("Brightness")),
            ("Fn + \u{2190}   /   \u{2192}", tr("Effect speed")),
            ("Fn + Enter", tr("Color")),
            ("Fn + \\", tr("Effect")),
        ];
        let (strong, body) = (self.fonts.get(self.px(13.0), 600, Face::Text), self.fonts.get(self.px(13.0), 400, Face::Text));
        let mut top = y - self.px(8.0);
        for (i, (combo, title)) in items.iter().enumerate() {
            if i > 0 {
                b.fill(pad, top, w - 2 * pad, 1, t.stroke);
            }
            let r = rect(pad, top, w - 2 * pad, self.px(40.0));
            b.text(combo, strong, t.text, r, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            b.text(title, body, t.dim, r, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            top = r.bottom;
        }
        top
    }

    /// Which light is set, where the keyboard has two, and its switch, from `right` to the left.
    /// Returns where they begin.
    fn light_switch(&mut self, b: &mut Buffer, right: i32, y: i32, h: i32) -> i32 {
        let t = self.theme;
        let zone = self.keyboard.zone();
        let light = self.keyboard.want[zone];
        let r = rect(right - self.px(36.0), y + (h - self.px(21.0)) / 2, self.px(36.0), self.px(21.0));
        let left = r.left - self.px(9.0);
        if let Some(shown) = light.or(self.keyboard.last_lights[zone]) {
            let hover = light.is_some() && self.hover == Some(POWER);
            controls::switch(b, &t, r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, shown.effect != 0, hover);
            if light.is_some() {
                self.knob(motion::Knob::Light, r, shown.effect != 0, hover);
                self.hits.add(RECT { left: left + self.px(3.0), top: y, right: r.right, bottom: y + h }, POWER);
            }
        }
        if self.keyboard.last_lights.iter().all(Option::is_some) {
            let names = [tr("Backlight"), tr("Logo")];
            let widths = self.segment_widths(b, &names, 44.0);
            let left = left - self.segment_row_width(&widths);
            self.segment_row(b, (left, y), h, &widths, ZONE, &names, Some(usize::from(zone == 0)), true);
            return left - self.px(8.0);
        }
        let f = self.fonts.get(self.px(12.0), 400, Face::Text);
        let name = if zone == 0 { tr("Logo") } else { tr("Lighting") };
        let width = b.measure(&name, f).cx + 1;
        b.text(&name, f, t.dim, rect(left - width, y, width, h), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        left - width - self.px(8.0)
    }

    /// The same keyboard with its light on, below it what the light does: its effect and colour,
    /// brightness and speed, as far as the effect has them.
    fn keyboard_lighting(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32) -> i32 {
        let width = w - 2 * pad;
        let layout = Layout::wave75();
        let p = &self.keyboard;
        let shown: Vec<Shown> = layout
            .caps
            .iter()
            .map(|cap| {
                let legend = if p.keys().is_some() { p.shown(cap).legend } else { printed(cap) };
                Shown { legend, ..Default::default() }
            })
            .collect();
        let (colour, strength) = p.glow();
        let strength = if self.look.animations && p.breathes() { strength * p.breath_now() } else { strength };
        self.keyboard.lit_at = Some((pad, y));
        let mut top = self.draw_lit_keys(b, (pad, y), width, w, layout, &shown, colour, strength) + self.px(17.0);

        let zone = self.keyboard.zone();
        // A partial manual refresh keeps the controls in place, read-only
        // until this specific zone is available again.
        let Some(light) = self.keyboard.want[zone].or(self.keyboard.last_lights[zone]) else { return top };
        let on = self.keyboard.want[zone].is_some() && light.effect != 0;
        // Switched off it keeps its effect, but nothing can be set.
        let light = Light { effect: self.keyboard.effect(zone), ..light };
        let t = self.theme;
        let s = self.s;
        let height = self.px(36.0);

        let quick = [tr("Static"), tr("Breathe")];
        let widths = self.segment_widths(b, &quick, 60.0);
        let chosen = QUICK_FX[zone].iter().position(|effect| *effect == light.effect);
        let left = self.segment_row(b, (pad, top), height, &widths, QUICK, &quick, chosen, on) + self.px(8.0);
        let name = if chosen.is_none() { effect_names(zone)[usize::from(light.effect)].to_owned() } else { tr("More effects") };
        let f = self.fonts.get(self.px(13.0), 400, Face::Text);
        let around = self.px(43.0);
        let needed = b.measure(&name, f).cx + around;
        // As wide as its longest name, so that nothing moves with the choice.
        let widest = more_effects(zone).iter().map(|effect| b.measure(effect_names(zone)[usize::from(*effect)], f).cx).max().unwrap_or(0) + around;
        let colours = self.light_colours(zone, light);
        let (pitch, disc) = (self.px(31.0), self.px(24.0));
        let colours_w = if colours.is_empty() { 0 } else { (colours.len() as i32 - 1) * pitch + disc };
        let beside = pad + width - left - if colours_w > 0 { colours_w + self.px(14.0) } else { 0 };
        let one_line = beside >= needed;
        let room = if one_line { beside } else { pad + width - left };
        let list = rect(left, top + (height - self.px(33.0)) / 2, widest.max(needed).min(room), self.px(33.0));
        let open = self.choice.as_ref().is_some_and(|choice| choice.chosen == choices::Chosen::Effect);
        self.list_box(b, list, MORE, &name, open, on);
        if !colours.is_empty() {
            if !one_line {
                top += height + self.px(8.0);
            }
            let first = if one_line { pad + width - colours_w } else { pad };
            for (i, (id, (hue, saturation))) in colours.into_iter().enumerate() {
                let r = rect(first + i as i32 * pitch, top + (height - disc) / 2, disc, disc);
                let current = (light.hue, light.saturation) == (hue, saturation) || (saturation == 0 && light.saturation == 0);
                self.light_disc(b, r, id, light_colour(hue, saturation), current, on);
            }
        }
        top += height + self.px(11.0);

        let mut rows = vec![(LEVEL, '\u{E706}', tr("Brightness"), light.brightness, BRIGHTEST)];
        // A light that stays as it is has no speed.
        if chosen != Some(0) {
            rows.push((SPEED, '\u{EC4A}', tr("Effect speed"), light.speed, fastest(zone)));
        }
        let strong = self.fonts.get(self.px(13.0), 600, Face::Text);
        let names = rows.iter().map(|(_, _, name, ..)| b.measure(name, strong).cx + self.px(26.0 + 18.0)).max().unwrap_or(0);
        let from = pad + names.max(width * 32 / 100);
        let to = pad + width - self.px(53.0);
        let count = rows.len();
        for (i, (id, sign, name, value, most)) in rows.into_iter().enumerate() {
            b.fill(pad, top, width, 1, t.stroke);
            let line_h = self.px(if i + 1 == count { 59.0 } else { 49.0 });
            if !on {
                (self.theme.text, self.theme.dim) = (gui::mix(t.panel, t.text, 0.5), gui::mix(t.panel, t.dim, 0.5));
            }
            self.setting_name(b, pad, top, line_h, from - pad, &Sign::Glyph(sign), &name, None);
            self.theme = t;
            let cy = top as f32 + line_h as f32 / 2.0;
            let knob = from as f32 + (to - from) as f32 * f32::from(value) / f32::from(most);
            let held = self.hover == Some(id) || self.keyboard.drag.as_ref().is_some_and(|drag| drag.id == id);
            controls::slider(b, &t, s, (from, to), cy, knob, held && on, on);
            let percent = (u32::from(value) * 100 + u32::from(most) / 2) / u32::from(most);
            let ink = if on { t.text } else { gui::mix(t.panel, t.text, 0.5) };
            b.text(&format!("{percent}%"), strong, ink, rect(pad, top, width, line_h), DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            if on {
                let half = self.px(8.0);
                self.hits.add(RECT { left: from - half, top: top + self.px(10.0), right: to + half, bottom: top + line_h - self.px(10.0) }, id);
            }
            top += self.px(49.0);
        }
        top
    }

    /// The colours to choose from for the light's effect, with their hit areas; none when it does
    /// not take one.
    fn light_colours(&self, zone: usize, light: Light) -> Vec<(u32, (u8, u8))> {
        if !light.colorable(zone) {
            return Vec::new();
        }
        let own = self.keyboard.own[zone].map(|own| (COLOR + PALETTE.len() as u32, own));
        own.into_iter().chain(PALETTE.iter().enumerate().map(|(i, &(.., hue, saturation))| (COLOR + i as u32, (hue, saturation)))).collect()
    }

    /// One colour; the current one, and the one that is pointed at, in a ring.
    fn light_disc(&mut self, b: &mut Buffer, r: RECT, id: u32, colour: COLORREF, current: bool, on: bool) {
        let t = self.theme;
        let s = self.s;
        let (cx, cy) = ((r.left + r.right) as f32 / 2.0, (r.top + r.bottom) as f32 / 2.0);
        let of = |c| if on { c } else { gui::mix(t.panel, c, 0.5) };
        let mut radius = 11.9 * s;
        if current || (on && self.hover == Some(id)) {
            b.circle(cx, cy, 13.6 * s, of(t.accent), 1.0);
            b.circle(cx, cy, 12.6 * s, t.panel, 1.0);
            radius = 11.4 * s;
        }
        // The edge keeps white apart from a white panel.
        b.circle(cx, cy, radius, of(gui::mix(colour, t.dim, 0.25)), 1.0);
        b.circle(cx, cy, radius - 1.0, of(colour), 1.0);
        if on && !current {
            self.hits.add(RECT { left: r.left - self.px(3.0), right: r.right + self.px(3.0), top: r.top - self.px(4.0), bottom: r.bottom + self.px(4.0) }, id);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::dashboard::keys::tests::{TEMPLATES, template};

    const W: i32 = 1024;
    const H: i32 = 1010;

    fn panel() -> Dash {
        let status = DeviceStatus { kind: DeviceKind::Keyboard, key: TOOLS.into(), name: "Wave 75".into(), ..Default::default() };
        Dash::new(HWND::default(), status, "WAVE 75 RGB".into(), Theme::onyx(), 1., 3)
    }

    /// The factory's map: every key as printed, Fn leads to layer 1.
    fn map() -> [u16; wave::SLOTS] {
        let mut map = [0; wave::SLOTS];
        for cap in &Layout::wave75().caps {
            map[usize::from(cap.slot)] = if cap.code == FN { 0x5221 } else { cap.code };
        }
        map
    }

    fn answer(layer: u8, keys: [u16; wave::SLOTS]) -> Report {
        let l = Light { brightness: 80, effect: 2, speed: 4, hue: 21, saturation: 255 };
        let v = wave::Via { keys: Some(keys), lights: [Some(l), Some(l)], layers: 4, version: 12, layer };
        Report { summary: "WAVE 75 RGB  ·  USB  ·  VIA v12  ·  36B0:3009".into(), diagnostics: "read".into(), via: Some(v), wave: true, ..Default::default() }
    }

    /// The dashboard itself with a Wave 75 among other devices.
    fn window() -> Dash {
        let status = DeviceStatus { kind: DeviceKind::Keyboard, key: "via:36b0:3009".into(), name: "WAVE 75".into(), percent: 84, hw: Some(wave::WAVE), ..Default::default() };
        let mut d = Dash::new(HWND::default(), status, String::new(), Theme::onyx(), 1., 3);
        d.devices.push((DeviceStatus { key: "m".into(), kind: DeviceKind::Mouse, name: "Mouse".into(), ..Default::default() }, String::new()));
        d
    }

    fn paint(d: &mut Dash) {
        let mut b = Buffer::new(W, H).unwrap();
        d.paint(&mut b, W, H);
    }

    pub(in super::super) fn paint_previews(others: &[DeviceStatus], save: &mut dyn FnMut(String, &mut Dash, i32, i32)) {
        let mut changed = map();
        (changed[48], changed[52], changed[46]) = (41, 95, 0xA8);
        let mut upper = [TRANSPARENT; wave::SLOTS];
        for (slot, code) in [(1, 0xBE), (2, 0xBD), (5, 0xAC), (6, 0xAE), (7, 0xAB), (8, 0xA8), (9, 0xAA), (10, 0xA9), (29, 0x7E05), (17, 0x7E01), (18, 0x7E02), (19, 0x7E03), (20, 0x7E00), (78, 0x7827), (94, 0x7828), (93, 0x782A), (95, 0x7829), (45, 0x7821), (31, 0x7820)] {
            upper[slot] = code;
        }
        for (name, theme, s) in [("mapping", Theme::onyx(), 0.85), ("remaps", Theme::onyx(), 0.85), ("choose", Theme::onyx(), 0.85), ("nav", Theme::onyx(), 0.85), ("numpad", Theme::onyx(), 0.85), ("media", Theme::onyx(), 0.85), ("layers", Theme::onyx(), 0.85), ("rgb", Theme::onyx(), 0.85), ("special", Theme::pearl(), 0.85), ("own", Theme::onyx(), 0.85), ("search", Theme::onyx(), 0.85), ("saving", Theme::onyx(), 0.85), ("half", Theme::onyx(), 0.85), ("fn", Theme::onyx(), 0.85), ("light", Theme::pearl(), 0.85), ("aurora", Theme::of(crate::palettes::find("Aurora", true).unwrap()), 0.9), ("large", Theme::onyx(), 1.25), ("unread", Theme::onyx(), 0.85), ("lighting", Theme::onyx(), 0.85), ("lighting-effect", Theme::onyx(), 0.85), ("lighting-list", Theme::onyx(), 0.85), ("lighting-off", Theme::onyx(), 0.85), ("lighting-logo", Theme::onyx(), 0.85), ("lighting-light", Theme::pearl(), 0.85), ("lighting-large", Theme::of(crate::palettes::find("Aurora", true).unwrap()), 1.25)] {
            let mut d = window();
            d.theme = theme;
            d.s = s;
            d.devices.truncate(1);
            d.devices.extend(others.iter().filter(|o| o.kind != DeviceKind::Keyboard).map(|o| (o.clone(), String::new())));
            let report = if name == "unread" { Report { diagnostics: "read".into(), ..Default::default() } } else { answer(0, changed) };
            d.keyboard.accept(Change::Read(0), Ok(report));
            let (w, h) = ((1024.0 * s) as i32, (1010.0 * s) as i32);
            match name {
                "remaps" => d.keyboard_click(REMAPS),
                "choose" => {
                    d.keyboard_click(KEY + 53);
                    d.hover = Some(KEY + 54);
                }
                "numpad" | "media" | "layers" | "rgb" | "special" | "own" | "nav" => {
                    d.keyboard_click(KEY + if name == "media" { 46 } else { 52 });
                    let group = ["", "nav", "numpad", "media", "layers", "rgb", "special", "own"].iter().position(|n| *n == name).unwrap();
                    d.keyboard_click(GROUP + group as u32);
                }
                "search" => {
                    d.keyboard_click(KEY + 33);
                    d.keyboard.search = Some("\u{433}\u{443}\u{447}".into());
                }
                "saving" => {
                    d.keyboard_click(KEY + 53);
                    d.assign(53, 0xA9);
                }
                "half" => {
                    d.keyboard_click(KEY + 53);
                    let mut b = Buffer::new(w, h).unwrap();
                    d.paint(&mut b, w, h);
                    d.keyboard.fold.height = Tween::new(130.0);
                    d.keyboard.fold.alpha = Tween::new(0.8);
                }
                "fn" => d.keyboard.accept(Change::Read(1), Ok(answer(1, upper))),
                _ if name.starts_with("lighting") => {
                    let mut report = answer(0, changed);
                    let keys = Light { brightness: 99, effect: 1, speed: 120, hue: 232, saturation: 255 };
                    report.via.as_mut().unwrap().lights[1] = Some(match name {
                        "lighting-effect" => Light { effect: 4, hue: 148, ..keys },
                        "lighting-off" => Light { effect: 0, ..keys },
                        "lighting-list" => Light { effect: 24, ..keys },
                        "lighting-large" => Light { hue: 100, saturation: 190, ..keys },
                        _ => keys,
                    });
                    d.keyboard.accept(Change::Read(0), Ok(report));
                    d.keyboard_click(RGB);
                    match name {
                        "lighting-list" => d.keyboard_click(MORE),
                        "lighting-logo" => d.keyboard_click(ZONE + 1),
                        _ => {}
                    }
                }
                _ => {}
            }
            save(format!("keyboard-{name}"), &mut d, w, h);
        }
        for (name, wave_here, page) in [("test", false, TEST), ("test-wave", true, TEST), ("via", false, VIA), ("help", false, HELP)] {
            let mut d = if wave_here { window() } else { panel() };
            d.s = 0.85;
            if wave_here {
                d.keyboard.accept(Change::Read(0), Ok(answer(0, changed)));
            }
            d.keyboard_click(page);
            if page == TEST {
                for (code, down) in [(17, true), (30, true), (31, true), (30, false), (57, true), (57, false), (0x148, true), (0x151, true)] {
                    d.key_test(LPARAM(code << 16), down);
                }
            }
            let (w, h) = if wave_here { (870, 700) } else { (765, 586) };
            save(format!("keyboard-tools-{name}"), &mut d, w, h);
        }
        // The design's templates in the same picture, for comparing them with its kb-N.png.
        for (n, json) in TEMPLATES {
            let layout = template(json);
            let mut d = window();
            let s = 0.85;
            d.s = s;
            let shown: Vec<Shown> = layout.caps.iter().map(|cap| Shown { legend: printed(cap), ..Default::default() }).collect();
            let mut b = Buffer::new(587, 260).unwrap();
            b.clear(d.theme.panel);
            let bottom = d.draw_keys(&mut b, (0, 0), 587, (746.0 * s) as i32, &layout, &shown);
            let mut ppm = format!("P6 587 {} 255\n", bottom + 3).into_bytes();
            ppm.extend(b.px()[..(587 * (bottom + 3)) as usize].iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
            std::fs::write(format!("target/previews/kb-{n}.ppm"), ppm).unwrap();
        }
    }

    #[test]
    fn switching_to_usb_tester_discards_the_old_keyboard_session() {
        let s = DeviceStatus {
            key: "keyboard:258a:010c".into(), name: "Gaming Keyboard".into(), kind: DeviceKind::Keyboard,
            hw: Some(crate::drivers::aula::g75::WIRED), ..Default::default()
        };
        let (s, _) = decode_status(&encode_live_status(&s, "Gaming Keyboard")).unwrap();
        assert!(keyboard_configurable(&s));
        let mut d = Dash::new(HWND::default(), s, String::new(), Theme::dark(), 1.0, 3);
        d.keyboard.identity = Some(("via:36b0:3009".into(), Some(wave::WAVE)));
        d.keyboard.tester.seen.insert(30);
        d.sync_device_settings(true);
        assert!(d.keyboard.pending.is_none() && d.keyboard.tester.seen.is_empty());
        assert_eq!(d.keyboard_pages(), [TEST]);
        assert!(d.key_test(LPARAM(30 << 16), true));
        d.sync_device_settings(false);
        assert!(d.keyboard.tester.seen.contains(&30));
    }


    #[test]
    fn wave_tester_shows_full_navigation_and_separate_numpad_keys() {
        use crate::dashboard::keys::tests::tester_mark;
        let mut d = window();
        d.keyboard.accept(Change::Read(0), Ok(answer(0, map())));
        d.keyboard_click(TEST);
        for (sc, nav, num) in [(0x147, 74, 95), (0x149, 75, 97), (0x14f, 77, 89), (0x151, 78, 91)] {
            assert!(d.key_test(LPARAM(sc << 16), true));
            paint(&mut d);
            assert_eq!(tester_mark(&d, nav), Mark::Chosen);
            assert_eq!(tester_mark(&d, num), Mark::Usual);
            assert!(d.key_test(LPARAM(sc << 16), false));
            assert!(d.key_test(LPARAM((sc & 0xff) << 16), true));
            paint(&mut d);
            assert_eq!(tester_mark(&d, nav), Mark::Seen);
            assert_eq!(tester_mark(&d, num), Mark::Chosen);
        }
        assert!(d.keyboard.pending.is_none());
    }

    #[test]
    fn quick_repeats_need_a_real_release_of_the_same_key() {
        let mut t = Tester::default();
        let now = Instant::now();
        let at = |ms| Some(now + std::time::Duration::from_millis(ms));
        assert!(t.event(30, true, false, at(1)));
        assert!(!t.event(30, true, true, at(100)));
        assert!(!t.event(30, true, false, at(110)));
        assert!(t.event(30, false, false, at(2239)));
        assert!(!t.event(30, false, false, at(2240)));
        assert!(t.event(32, true, false, at(2241)));
        assert!(t.repeats.is_empty());
        assert!(t.event(30, true, false, at(2259)));
        assert_eq!((t.repeats[&30].fast.count, t.repeats[&30].fast.last.as_millis()), (1, 20));
        t.event(30, false, false, at(2300));
        t.event(30, true, false, at(2321));
        assert_eq!((t.repeats[&30].fast.count, t.repeats[&30].fast.last.as_millis()), (1, 20));
        t.event(30, false, false, at(2340));
        t.event(30, true, false, at(2343));
        assert_eq!(t.repeats[&30].suspect.count, 1);
        assert_eq!(t.repeats[&30].fast.count, 1);
        t.event(30, false, false, None);
        t.event(30, true, false, at(2345));
        assert_eq!(t.repeats[&30].suspect.count, 1);
        assert_eq!(t.peak, 2);
    }

    #[test]
    fn repeat_tracking_separates_extended_keys_and_clears_pending_releases() {
        let mut t = Tester::default();
        let now = Instant::now();
        let at = |ms| Some(now + std::time::Duration::from_millis(ms));
        t.event(28, true, false, at(10));
        t.event(28, false, false, at(20));
        t.event(0x11c, true, false, at(24));
        assert!(t.repeats.is_empty());
        t.release();
        assert!(!t.event(0x11c, true, true, at(25)));
        assert!(t.event(28, true, false, at(26)));
        assert!(t.repeats.is_empty());
        t.event(28, false, false, at(40));
        t.event(28, true, false, at(48));
        assert_eq!((t.repeats[&28].fast.count, t.repeats[&28].fast.last.as_millis()), (1, 8));
        t.event(0x137, false, false, at(4));
        t.event(0x137, false, false, at(5));
        assert!(!t.repeats.contains_key(&0x137));
    }

    #[test]
    fn tester_handles_repeats_and_forgets_on_focus_loss() {
        let mut d = panel();
        assert!(d.keyboard_tab_active() && !d.mouse_tab_active() && !d.sound_tab_active());
        for sc in [17, 17, 30, 32] {
            assert!(d.key_test(LPARAM(sc << 16), true));
        }
        assert_eq!(d.keyboard.tester.down.len(), 3);
        assert_eq!(d.keyboard.tester.peak, 3);
        d.key_test(LPARAM(30 << 16), false);
        assert_eq!(d.keyboard.tester.down.len(), 2);
        d.clear_keys();
        assert!(d.keyboard.tester.seen.is_empty() && d.keyboard.tester.down.is_empty());
        assert_eq!(d.keyboard.tester.peak, 0);
        d.replace_status(DeviceStatus { kind: DeviceKind::Mouse, key: "m".into(), ..Default::default() }, "Mouse".into());
        assert!(d.mouse_tab_active() && !d.key_test(LPARAM(17 << 16), true));
    }
    #[test]
    fn a_tested_keyboard_keeps_the_tester_and_print_screen_counts() {
        let mut d = panel();
        assert_eq!(d.keyboard_page(), Some(TEST));
        // Windows sends only the release of Print Screen.
        assert!(d.key_test(LPARAM(0x137 << 16), false));
        assert!(d.keyboard.tester.seen.contains(&0x137) && d.keyboard.tester.down.is_empty());
        // The keyboard answers meanwhile: there is more to choose from, but nothing jumps.
        d.keyboard.accept(Change::Read(0), Ok(answer(0, map())));
        assert_eq!(d.keyboard_page(), Some(TEST));
        assert_eq!(d.keyboard_pages(), [MAP, RGB, TEST, VIA, HELP]);
    }

    #[test]
    fn no_controls_for_unverified_hardware() {
        let mut d = panel();
        paint(&mut d);
        assert_eq!(d.keyboard_pages(), [TEST, VIA, HELP]);
        for id in [POWER, MAP, RGB, RESET, REMAPS, LAYERS, LAYERS + 1, KEY + 33] {
            assert!(d.hits.rect_of(id).is_none());
        }
        // A keyboard that is only known by its battery has no Configure at all.
        let other = DeviceStatus { kind: DeviceKind::Keyboard, key: "other".into(), name: "Studio 75".into(), hw: Some((0x05AC, 0x024F)), ..Default::default() };
        assert!(!supported(&other));
        let mut d = Dash::new(HWND::default(), other, String::new(), Theme::onyx(), 1., 3);
        assert_eq!(d.tab, BATTERY_TAB);
        paint(&mut d);
        assert!(!d.keyboard_tab_active() && d.hits.rect_of(ID_TAB + 3).is_none());
        assert!(!d.key_test(LPARAM(17 << 16), true));
    }

    #[test]
    fn via_setup_works_before_usb_detection_and_after_refresh() {
        let mut d = panel();
        paint(&mut d);
        assert!(d.hits.rect_of(VIA).is_some());
        d.keyboard_click(VIA);
        d.keyboard.accept(Change::Read(0), Ok(Report::default()));
        paint(&mut d);
        for id in [SAVE_JSON, OPEN_VIA, WOBKEY] {
            assert!(d.hits.rect_of(id).is_some());
        }
        assert!(d.hits.rect_of(POWER).is_none());
        assert!(d.keyboard.pending.is_none());
    }

    #[test]
    fn the_picture_is_made_of_the_keyboards_own_keys() {
        let mut d = window();
        d.keyboard.accept(Change::Read(0), Ok(answer(0, map())));
        assert_eq!(d.keyboard_pages(), [MAP, RGB, TEST, VIA, HELP]);
        paint(&mut d);
        // spec/metrics.json, "keyboard": [x, y, width, height].
        let esc = d.hits.rect_of(KEY).unwrap();
        let right = d.hits.rect_of(KEY + 95).unwrap();
        assert!(esc.left >= 277 && esc.left < 277 + 16 && right.right <= 967 && right.right > 967 - 18, "{esc:?} {right:?}");
        // The keyboard begins 80 below the panel's top; its first key inside the frame.
        assert!((esc.top - d.panel.top - 80 - 13).abs() <= 3, "{esc:?} {:?}", d.panel);
        assert!((d.panel.left - 249).abs() <= 1 && (d.panel.right - 995).abs() <= 1);
        assert!((d.panel.bottom - d.hits.rect_of(REMAPS).map_or(d.hits.rect_of(LAYERS + 1).unwrap().bottom + 3, |r| r.bottom) - 20).abs() <= 2);
        // Every key is an area of its own with the place its memory has, and the shapes are right.
        let size = |slot: u32| d.hits.rect_of(KEY + slot).map(|r| (r.right - r.left, r.bottom - r.top)).unwrap();
        let keys: Vec<RECT> = Layout::wave75().caps.iter().map(|k| d.hits.rect_of(KEY + u32::from(k.slot)).unwrap()).collect();
        assert_eq!(keys.len(), 81);
        assert!(size(61).0 > 2 * size(33).0 && size(85).0 > 6 * size(33).0, "Enter and Space are long");
        // Up stands over Down, Left and Right on both sides of it.
        let (up, left, down, right) = (d.hits.rect_of(KEY + 78).unwrap(), d.hits.rect_of(KEY + 93).unwrap(), d.hits.rect_of(KEY + 94).unwrap(), d.hits.rect_of(KEY + 95).unwrap());
        assert!(up.left == down.left && up.bottom < down.top && left.right < down.left && down.right < right.left && left.top == right.top);
        // No key is chosen yet, so nothing asks for a function.
        for id in [RESET, FIND, GROUP, ASSIGN] {
            assert!(d.hits.rect_of(id).is_none());
        }
    }

    #[test]
    fn layers_are_named_by_the_keyboards_own_map() {
        let mut d = window();
        d.keyboard.accept(Change::Read(0), Ok(answer(0, map())));
        assert_eq!(d.keyboard.layer_names(), [tr("Base"), "Fn".into(), "2".into(), "3".into()]);
        let mut upper = [TRANSPARENT; wave::SLOTS];
        upper[33] = 0xA9;
        d.keyboard.accept(Change::Read(1), Ok(answer(1, upper)));
        assert_eq!(d.keyboard.layer_names()[1], "Fn", "still known while layer 1 is shown");
        let cap = |slot: u8| *Layout::wave75().caps.iter().find(|k| k.slot == slot).unwrap();
        let (own, through) = (d.keyboard.shown(&cap(33)), d.keyboard.shown(&cap(34)));
        assert_eq!((own.legend.text.as_str(), own.mark), ("Volume +", Mark::Usual));
        assert_eq!((through.legend.text.as_str(), through.mark), ("W", Mark::Faint), "shows the layer below");
        assert_eq!(d.keyboard.shown(&cap(90)).legend.text, "Fn");
        // Nothing says what the upper layers came with: no count, no dots.
        assert!(d.keyboard.remaps().is_empty() && !own.changed);
        paint(&mut d);
        assert!(d.hits.rect_of(REMAPS).is_none());
        assert!(d.hits.rect_of(LAYERS).is_some() && d.hits.rect_of(LAYERS + 1).is_none(), "the shown layer is no button");
        // Another Fn key, another layer; one that leads nowhere names none.
        let mut other = map();
        other[90] = 0x5223;
        d.keyboard.accept(Change::Read(0), Ok(answer(0, other)));
        assert_eq!(d.keyboard.layer_names(), [tr("Base"), "1".into(), "2".into(), "Fn".into()]);
    }

    #[test]
    fn a_keyboard_that_leaves_takes_its_pages_and_its_choice_along() {
        let mut d = window();
        d.keyboard.identity = Some((d.status.key.clone(), d.status.hw));
        d.keyboard.accept(Change::Read(0), Ok(answer(0, map())));
        d.keyboard_click(KEY + 52);
        let awake = d.status.clone();
        d.replace_status(DeviceStatus { asleep: true, ..awake.clone() }, String::new());
        assert_eq!(d.keyboard_pages(), [VIA, TEST, HELP]);
        assert!(d.keyboard.pick.is_none() && d.keyboard.away);
        paint(&mut d);
        assert!(d.hits.rect_of(KEY + 52).is_none() && d.hits.rect_of(RGB).is_none());
        d.replace_status(awake, String::new());
        assert!(!d.keyboard.away);
        // An error takes the old map away: nothing is set on a state that is not confirmed.
        d.keyboard.accept(Change::Key { slot: 52, from: 9, to: 95 }, Err(Error::Unconfirmed));
        assert!(d.keyboard.failed && d.keyboard.recheck && !d.keyboard.notice.is_empty());
        d.keyboard.accept(Change::Read(0), Err(Error::NoReply));
        assert_eq!(d.keyboard_pages(), [VIA, TEST, HELP]);
        // Another device has nothing of this keyboard.
        d.select_device(1);
        assert!(d.keyboard.base.is_none() && d.keyboard.report.via.is_none() && d.mouse_tab_active());
    }

    fn mapped() -> Dash {
        let mut d = window();
        d.keyboard.accept(Change::Read(0), Ok(answer(0, map())));
        paint(&mut d);
        d
    }

    fn cap(slot: u8) -> Cap {
        *Layout::wave75().caps.iter().find(|k| k.slot == slot).unwrap()
    }

    /// Where every key of the picture is.
    fn places(d: &Dash) -> Vec<Option<RECT>> {
        (0..96).map(|slot| d.hits.rect_of(KEY + slot)).collect()
    }

    /// Clicks the function `code` in the catalog as it is on view.
    fn choose(d: &mut Dash, code: u16) {
        paint(d);
        let i = d.keyboard.functions().iter().position(|c| *c == code).expect("on view") as u32;
        assert!(d.hits.rect_of(ASSIGN + i).is_some(), "and can be clicked");
        d.keyboard_click(ASSIGN + i);
    }

    /// The keyboard's answer to the change that is on its way.
    fn confirm(d: &mut Dash) {
        let Some((Change::Key { slot, from, to }, _)) = d.keyboard.pending.take() else { panic!("nothing is written") };
        let via = d.keyboard.report.via.clone().unwrap();
        let mut keys = via.keys.unwrap();
        assert_eq!(keys[usize::from(slot)], from);
        keys[usize::from(slot)] = to;
        d.keyboard.accept(Change::Key { slot, from, to }, Ok(answer(via.layer, keys)));
        paint(d);
    }

    #[test]
    fn f_becomes_numpad_7_and_nothing_above_moves() {
        let mut d = mapped();
        let (keys, tiles, closed) = (places(&d), d.hits.rect_of(ID_DEVICE), d.panel);
        d.keyboard_click(KEY + 52);
        paint(&mut d);
        assert_eq!((places(&d), d.hits.rect_of(ID_DEVICE)), (keys.clone(), tiles));
        // spec/metrics.json, "picker": the catalog is 252.8 high with the 12 above it.
        assert!((d.panel.bottom - closed.bottom - 265).abs() <= 4, "{:?} {closed:?}", d.panel);
        assert_eq!(d.keyboard.group_on_view(), Group::Basic);
        assert_eq!(d.binding(), Some(("F".into(), tr("Original key"), false)));
        assert!(d.hits.rect_of(RESET).is_none(), "nothing to take back");

        d.keyboard_click(GROUP + 2);
        assert_eq!(d.keyboard.group_on_view(), Group::Pad);
        choose(&mut d, 95);
        // At once on the key, as not confirmed yet, and counted; the catalog is closed.
        let shown = d.keyboard.shown(&cap(52));
        assert_eq!((shown.legend.text.as_str(), shown.changed, shown.saving), ("7", true, true));
        assert_eq!((d.keyboard.counted(), d.keyboard.pick), (Some(1), None));
        assert!(matches!(d.keyboard.pending, Some((Change::Key { slot: 52, from: 9, to: 95 }, _))));
        paint(&mut d);
        assert_eq!((d.panel, places(&d)), (closed, keys));
        confirm(&mut d);
        let shown = d.keyboard.shown(&cap(52));
        assert_eq!((shown.legend.text.as_str(), shown.changed, shown.saving), ("7", true, false));
        assert!(d.hits.rect_of(REMAPS).is_some() && !d.keyboard.remaps_open, "the list does not open by itself");
        // Opened again, the key says what it does, and starts where that is.
        d.keyboard_click(KEY + 52);
        paint(&mut d);
        assert_eq!(d.binding(), Some(("F".into(), "Numpad 7".into(), true)));
        assert_eq!(d.keyboard.group_on_view(), Group::Pad);
        d.keyboard_click(RESET);
        assert!(matches!(d.keyboard.pending, Some((Change::Key { slot: 52, from: 95, to: 9 }, _))) && d.keyboard.pick.is_none());
        confirm(&mut d);
        assert_eq!(d.keyboard.counted(), Some(0));
    }

    #[test]
    fn the_catalog_unfolds_smoothly_and_turns_back_where_it_is() {
        let mut d = mapped();
        let keys = places(&d);
        let closed = d.panel;
        d.keyboard_click(KEY + 52);
        paint(&mut d);
        let open = d.panel;
        // Half way, as in the middle of the 285 ms.
        for part in [0.0_f32, 0.2, 0.55, 0.9] {
            let full = d.keyboard.fold.target as f32;
            d.keyboard.fold.height = Tween::new((full * part).round());
            d.keyboard.fold.alpha = Tween::new(part);
            paint(&mut d);
            assert_eq!(places(&d), keys, "the keyboard stands still at {part}");
            assert_eq!(d.panel.bottom - closed.bottom, (full * part).round() as i32);
            assert!(d.hits.rect_of(ASSIGN).is_none() && d.hits.rect_of(GROUP + 1).is_none(), "nothing to hit while it moves");
            // Another key on the way: the catalog goes on from here for that key.
            d.keyboard_click(KEY + 53);
            assert_eq!(d.keyboard.pick, Some(53));
            paint(&mut d);
            assert_eq!(d.panel.bottom - closed.bottom, (full * part).round() as i32, "no jump");
            d.keyboard_click(KEY + 52);
        }
        // An animation that was turned round goes on from its height.
        let mut fold = Fold::default();
        fold.go(250, true);
        fold.height = Tween { from: 100.0, to: 250.0, start: std::time::Instant::now(), ms: FOLD_MS };
        fold.step();
        let here = fold.px;
        fold.go(0, true);
        fold.step();
        assert!((fold.px - here).abs() <= 12 && fold.running() && fold.target == 0, "{here} {}", fold.px);
        // The window took its time to grow: the movement waits for it.
        fold.height = Tween { from: 10.0, to: 250.0, start: std::time::Instant::now() - std::time::Duration::from_millis(150), ms: FOLD_MS };
        (fold.px, fold.target) = (14, 250);
        fold.resume();
        fold.step();
        assert!(fold.px <= 24 && fold.running(), "{}", fold.px);
        fold.go(0, false);
        assert!(fold.px == 0 && !fold.moving() && fold.target == 0);
        assert!(open.bottom > closed.bottom);
    }

    #[test]
    fn a_low_window_scrolls_to_the_whole_catalog() {
        let mut d = mapped();
        let low = |d: &mut Dash| {
            let mut b = Buffer::new(W, 760).unwrap();
            d.paint(&mut b, W, 760);
        };
        low(&mut d);
        let tiles = d.hits.rect_of(ID_DEVICE);
        d.keyboard_click(KEY + 52);
        low(&mut d);
        // What the window would need to show it all.
        let missing = d.fitted_height.unwrap() - d.panel_room;
        assert!(missing > 100 && d.panel_scroll_max == missing && d.panel.bottom < 760, "{missing} {}", d.panel_scroll_max);
        d.wheel(POINT { x: d.panel.left + 100, y: d.panel.top + 100 }, -120 * 10);
        low(&mut d);
        let last = d.keyboard.functions().len() as u32 - 1;
        assert!(d.hits.rect_of(ASSIGN + last).is_some_and(|r| r.bottom < d.panel.bottom));
        assert_eq!(d.hits.rect_of(ID_DEVICE), tiles);
        d.keyboard_click(KEY + 52);
        low(&mut d);
        assert!(d.panel_scroll == 0 && d.hits.rect_of(KEY + 52).is_some(), "closed: the keyboard is back");
    }

    #[test]
    fn a_second_click_and_escape_take_the_choice_back() {
        let mut d = mapped();
        let closed = d.panel;
        d.keyboard_click(KEY + 52);
        d.keyboard_click(KEY + 53);
        assert_eq!(d.keyboard.pick, Some(53), "another key is the new target");
        d.keyboard_click(KEY + 53);
        assert!(d.keyboard.pick.is_none());
        paint(&mut d);
        assert_eq!(d.panel, closed);
        // Esc ends the search, then the choice, and only then reaches the window.
        d.keyboard_click(KEY + 52);
        d.keyboard.search = Some("vol".into());
        assert!(d.close_topmost() && d.keyboard.search.is_none() && d.keyboard.pick == Some(52));
        assert!(d.close_topmost() && d.keyboard.pick.is_none());
        assert!(!d.close_topmost());
        // The function a key already has is no change.
        d.keyboard_click(KEY + 52);
        choose(&mut d, 9);
        assert!(d.keyboard.pending.is_none() && d.keyboard.pick.is_none());
        // Protected keys say so instead of staying silent.
        for slot in [0, 31, 90] {
            d.keyboard_click(KEY + slot);
            assert!(d.keyboard.pick.is_none() && !d.keyboard.notice.is_empty(), "slot {slot}");
        }
    }

    #[test]
    fn the_search_finds_volume_up_and_enter_takes_it() {
        let mut d = mapped();
        d.keyboard_click(KEY + 33);
        paint(&mut d);
        let open = d.panel;
        assert!(d.hits.rect_of(FIND).is_some() && d.hits.rect_of(FIELD).is_none());
        d.keyboard.search = Some(String::new());
        paint(&mut d);
        assert!(d.hits.rect_of(FIELD).is_some() && d.hits.rect_of(GROUP + 1).is_none());
        assert_eq!(d.keyboard.functions().len(), 68, "nothing typed: the group stays");
        d.keyboard.search = Some("volume up".into());
        paint(&mut d);
        assert_eq!((d.keyboard.functions(), d.panel), (vec![0xA9], open));
        d.keyboard.search = Some("zzz".into());
        paint(&mut d);
        assert!(d.keyboard.functions().is_empty() && d.hits.rect_of(ASSIGN).is_none() && d.panel == open);
        d.assign_first_found();
        assert!(d.keyboard.pending.is_none() && d.keyboard.pick == Some(33), "nothing found, nothing chosen");
        d.keyboard.search = Some("volume up".into());
        d.assign_first_found();
        assert!(matches!(d.keyboard.pending, Some((Change::Key { slot: 33, from: 20, to: 0xA9 }, _))));
        assert!(d.keyboard.search.is_none() && d.keyboard.pick.is_none());
        confirm(&mut d);
        assert_eq!(d.keyboard.shown(&cap(33)).legend.icon, legend(0xA9).icon);
    }

    #[test]
    fn a_refused_change_shows_what_the_key_really_does() {
        let mut d = mapped();
        d.keyboard_click(KEY + 52);
        d.keyboard_click(GROUP + 3);
        choose(&mut d, 0xA9);
        d.keyboard.pending = None;
        d.keyboard.accept(Change::Key { slot: 52, from: 9, to: 0xA9 }, Err(Error::Unconfirmed));
        let shown = d.keyboard.shown(&cap(52));
        assert_eq!((shown.legend.text.as_str(), shown.changed, shown.saving), ("F", false, false));
        assert!(d.keyboard.recheck && d.keyboard.failed);
        let reason = d.keyboard.notice.clone();
        assert!(!reason.is_empty());
        // The keyboard is read again; the reason stays until something else is done.
        d.keyboard.accept(Change::Read(0), Ok(answer(0, map())));
        assert!(d.keyboard.notice == reason && d.keyboard.failed && !d.keyboard.recheck);
        assert_eq!(d.keyboard_page(), Some(MAP));
        d.keyboard_click(KEY + 52);
        assert!(d.keyboard.notice.is_empty() && !d.keyboard.failed);
    }

    #[test]
    fn layers_do_not_mix() {
        let mut upper = [TRANSPARENT; wave::SLOTS];
        upper[33] = 0xA9;
        let mut changed = map();
        changed[52] = 95;
        let mut d = window();
        d.keyboard.accept(Change::Read(0), Ok(answer(0, changed)));
        assert_eq!(d.keyboard.counted(), Some(1));
        d.keyboard_click(KEY + 33);
        d.keyboard_click(LAYERS + 1);
        assert!(d.keyboard.pick.is_none() && d.keyboard.counted().is_none(), "another layer closes the catalog");
        d.keyboard.pending = None;
        d.keyboard.accept(Change::Read(1), Ok(answer(1, upper)));
        assert!(d.keyboard.counted().is_none(), "what this layer came with is not known");
        // Changed here: now it is known, and only for this key on this layer.
        d.keyboard_click(KEY + 33);
        assert_eq!(d.keyboard.group_on_view(), Group::Media);
        choose(&mut d, 0xA8);
        confirm(&mut d);
        assert_eq!((d.keyboard.counted(), d.keyboard.originals.len()), (Some(1), 1));
        assert!(d.keyboard.shown(&cap(33)).changed && !d.keyboard.shown(&cap(52)).changed);
        d.keyboard_click(KEY + 33);
        choose(&mut d, 0xAE);
        confirm(&mut d);
        assert_eq!(d.keyboard.originals[&(1, 33)], 0xA9, "the first function stays the original");
        // The first layer knows nothing of it.
        d.keyboard.accept(Change::Read(0), Ok(answer(0, changed)));
        assert_eq!(d.keyboard.remaps().iter().map(|(cap, code)| (cap.slot, *code)).collect::<Vec<_>>(), [(52, 95)]);
        upper[33] = 0xAE;
        d.keyboard.accept(Change::Read(1), Ok(answer(1, upper)));
        d.keyboard_click(REMAPS);
        paint(&mut d);
        d.keyboard_click(RESET_ROW + 33);
        assert!(matches!(d.keyboard.pending, Some((Change::Key { slot: 33, from: 0xAE, to: 0xA9 }, _))));
        confirm(&mut d);
        assert!(d.keyboard.originals.is_empty() && d.keyboard.counted().is_none());
        // Another keyboard has none of these originals.
        d.keyboard.originals.insert((1, 33), 4);
        d.keyboard.accept(Change::Read(0), Ok(Report { path: "another".into(), ..answer(0, map()) }));
        assert!(d.keyboard.originals.is_empty());
    }

    #[test]
    fn originals_survive_a_restart() {
        let kept = HashMap::from([((1, 33), 0xA9), ((3, 52), 0x7E05), ((1, 4), TRANSPARENT)]);
        let text = write_originals(&kept);
        assert_eq!(text, "1:4=0001;1:33=00A9;3:52=7E05");
        assert_eq!(read_originals(&text), kept);
        assert!(read_originals("").is_empty());
        // Nothing for the first layer, for protected keys, or for what is not a list like this.
        assert!(read_originals("0:33=0004;1:90=0004;1:0=0004;20:33=0004;x;1:33;1:33=zz").is_empty());
        let (_, name) = originals_of(r"\\?\hid#vid_36b0&pid_3009&mi_01#secret");
        assert!(name.len() == 8 && !name.contains("36b0"));
    }

    #[test]
    fn changed_keys_are_listed_and_taken_back_one_by_one() {
        let mut d = mapped();
        assert!(d.keyboard.remaps().is_empty() && d.hits.rect_of(REMAPS).is_none(), "nothing to open");
        let closed = d.panel;
        let mut changed = map();
        (changed[48], changed[52]) = (41, 95);
        // Escape and Delete are not changed here, whatever the keyboard came with.
        (changed[0], changed[31]) = (53, 0xA8);
        d.keyboard.accept(Change::Read(0), Ok(answer(0, changed)));
        paint(&mut d);
        assert_eq!((d.keyboard.counted(), d.panel), (Some(2), closed), "closed until it is asked for");
        let keys = places(&d);
        d.keyboard_click(REMAPS);
        paint(&mut d);
        assert!(d.panel.bottom >= closed.bottom + 2 * REMAP_ROW as i32 && places(&d) == keys);
        for slot in [48, 52] {
            assert!(d.hits.rect_of(RESET_ROW + slot).is_some() && d.hits.rect_of(JUMP + slot).is_some());
        }
        // One goes back, the other stays and so does the list.
        d.keyboard_click(RESET_ROW + 48);
        confirm(&mut d);
        assert_eq!((d.keyboard.counted(), d.keyboard.remaps_open), (Some(1), true));
        assert!(d.hits.rect_of(RESET_ROW + 48).is_none() && d.hits.rect_of(RESET_ROW + 52).is_some());
        // A row leads to its key; the catalog takes the list's place.
        d.keyboard_click(JUMP + 52);
        paint(&mut d);
        assert!(d.keyboard.pick == Some(52) && !d.keyboard.remaps_open && d.hits.rect_of(FIND).is_some());
        // Leaving the section and coming back opens nothing.
        d.keyboard_click(RGB);
        d.keyboard_click(MAP);
        paint(&mut d);
        assert!(d.keyboard.pick.is_none() && !d.keyboard.remaps_open && d.panel == closed);
    }

    #[test]
    fn another_key_can_be_picked_while_one_is_written() {
        let mut d = mapped();
        d.keyboard_click(KEY + 52);
        choose(&mut d, 4);
        d.keyboard_click(KEY + 53);
        assert_eq!(d.keyboard.pick, Some(53));
        // But nothing is sent before the first one is done.
        paint(&mut d);
        d.keyboard_click(ASSIGN);
        assert!(matches!(d.keyboard.pending, Some((Change::Key { slot: 52, .. }, _))) && d.keyboard.pick == Some(53));
        confirm(&mut d);
        assert_eq!(d.keyboard.pick, Some(53), "still open for the other key");
        choose(&mut d, 4);
        assert!(matches!(d.keyboard.pending, Some((Change::Key { slot: 53, .. }, _))));
    }

    /// A Wave 75 whose light stands on the page for it.
    fn lit(logo: Option<Light>, keys: Option<Light>) -> Dash {
        let mut d = window();
        d.keyboard.accept(Change::Read(0), Ok(with_lights([logo, keys])));
        d.keyboard_click(RGB);
        paint(&mut d);
        d
    }

    fn with_lights(lights: [Option<Light>; 2]) -> Report {
        let mut report = answer(0, map());
        report.via.as_mut().unwrap().lights = lights;
        report
    }

    const RED: Light = Light { brightness: 80, effect: 1, speed: 100, hue: 0, saturation: 255 };
    const LOGO_LIGHT: Light = Light { brightness: 60, effect: 4, speed: 3, hue: 85, saturation: 255 };

    /// The keyboard has taken the light that was sent.
    fn confirm_light(d: &mut Dash) -> Light {
        let Some((op @ Change::Light(zone, light), _)) = d.keyboard.pending.take() else { panic!("no light on its way") };
        let mut report = d.keyboard.report.clone();
        report.via.as_mut().unwrap().lights[zone] = Some(light);
        d.keyboard.accept(op, Ok(report));
        d.send_light();
        paint(d);
        light
    }

    fn sent(d: &Dash) -> Option<(usize, Light)> {
        match d.keyboard.pending {
            Some((Change::Light(zone, light), _)) => Some((zone, light)),
            _ => None,
        }
    }

    #[test]
    fn a_light_is_set_at_once_and_the_last_wish_follows() {
        let mut d = lit(Some(LOGO_LIGHT), Some(RED));
        d.keyboard_click(COLOR + 6);
        let blue = Light { hue: 148, ..RED };
        assert_eq!(sent(&d), Some((1, blue)));
        assert_eq!(d.keyboard.glow().0, light_colour(148, 255), "the keys show it already");
        // Three more clicks while the first one is on its way: only the last one is sent.
        paint(&mut d);
        for i in [4, 8, 2] {
            d.keyboard_click(COLOR + i);
        }
        assert_eq!(sent(&d), Some((1, blue)));
        confirm_light(&mut d);
        let orange = Light { hue: 21, ..RED };
        assert_eq!(sent(&d), Some((1, orange)));
        // Back to what it was before: that is a wish as well.
        d.keyboard_click(COLOR + 6);
        confirm_light(&mut d);
        assert_eq!(sent(&d), Some((1, blue)));
        confirm_light(&mut d);
        assert_eq!((sent(&d), d.keyboard.want, d.keyboard.lights()), (None, [Some(LOGO_LIGHT), Some(blue)], [Some(LOGO_LIGHT), Some(blue)]));
        assert!(d.keyboard.notice.is_empty());
    }

    #[test]
    fn switched_off_it_keeps_its_effect_and_takes_no_clicks() {
        let spiral = Light { effect: 11, ..RED };
        let mut d = lit(Some(LOGO_LIGHT), Some(spiral));
        let settings = [QUICK, QUICK + 1, MORE, LEVEL, SPEED, COLOR + 3];
        assert!(settings.iter().all(|id| d.hits.rect_of(*id).is_some()));
        let slider = d.hits.rect_of(LEVEL).unwrap();
        d.keyboard_click(POWER);
        assert_eq!(sent(&d), Some((1, Light { effect: 0, ..spiral })));
        confirm_light(&mut d);
        assert_eq!(d.keyboard.glow().1, 0.0);
        assert!(settings.iter().all(|id| d.hits.rect_of(*id).is_none()), "nothing to set while it is off");
        assert!(!d.start_light((slider.left + slider.right) / 2, (slider.top + slider.bottom) / 2));
        for id in settings {
            d.keyboard_click(id);
        }
        assert!(sent(&d).is_none() && d.keyboard.effect(1) == 11);
        d.choice = None;
        d.keyboard_click(POWER);
        assert_eq!(confirm_light(&mut d), spiral, "the same effect, colour, speed and brightness");
        // One that was off from the start becomes a still light, or what is known from before.
        let mut d = lit(None, Some(Light { effect: 0, ..RED }));
        d.keyboard_click(POWER);
        assert_eq!(sent(&d), Some((1, RED)));
        let mut d = lit(None, Some(Light { effect: 0, ..RED }));
        d.keyboard.resting = read_resting("4,11");
        d.keyboard_click(POWER);
        assert_eq!(sent(&d), Some((1, spiral)));
    }

    #[test]
    fn effects_to_come_back_are_kept_as_numbers_that_exist() {
        for resting in [[Some(4), Some(45)], [None, Some(1)], [None, None]] {
            assert_eq!(read_resting(&write_resting(resting)), resting);
        }
        assert_eq!(read_resting("7,46"), [None, None]);
        assert_eq!(read_resting("x"), [None, None]);
        assert_eq!(read_resting("5"), [Some(5), None]);
    }

    #[test]
    fn a_slider_sends_its_value_when_it_is_let_go() {
        let mut d = lit(Some(LOGO_LIGHT), Some(RED));
        let r = d.hits.rect_of(LEVEL).unwrap();
        let y = (r.top + r.bottom) / 2;
        assert!(!d.start_light(r.left - 5, y));
        assert!(d.start_light((r.left + r.right) / 2, y));
        for x in [r.left + 100, r.right - 60, r.right + 400] {
            assert!(d.move_light(x));
            paint(&mut d);
            assert!(sent(&d).is_none(), "not while it is held");
        }
        assert_eq!(d.keyboard.glow().1, 1.0, "the keys show it meanwhile");
        assert!(d.release_light(r.right + 400));
        assert_eq!(confirm_light(&mut d), Light { brightness: 160, ..RED });
        // Esc gives it up; what is let go afterwards does nothing.
        assert!(d.start_light(r.left, y) && d.cancel_light());
        assert!(!d.move_light(r.right) && !d.release_light(r.right));
        assert_eq!((sent(&d), d.keyboard.want[1].unwrap().brightness), (None, 160));
        // Two ends and the middle.
        let track = rect(100, 0, 321, 10);
        assert_eq!([100, 260, 420, 40, 900].map(|x| super::choose(track, x, BRIGHTEST)), [0, 80, 160, 0, 160]);
    }

    #[test]
    fn a_refused_light_shows_what_the_keyboard_has() {
        let mut d = lit(Some(LOGO_LIGHT), Some(RED));
        d.keyboard_click(QUICK + 1);
        assert!(d.keyboard.breathes());
        let (op, _) = d.keyboard.pending.take().unwrap();
        d.keyboard.accept(op, Err(Error::Unconfirmed));
        assert!(d.keyboard.recheck && d.keyboard.failed && !d.keyboard.breathes());
        assert_eq!(d.keyboard.want, [Some(LOGO_LIGHT), Some(RED)]);
        let reason = d.keyboard.notice.clone();
        // It is read again: somebody has changed it with the keyboard's own keys.
        let own = Light { effect: 12, hue: 100, saturation: 200, ..RED };
        d.keyboard.accept(Change::Read(0), Ok(with_lights([Some(LOGO_LIGHT), Some(own)])));
        assert_eq!((d.keyboard.want[1], &d.keyboard.notice), (Some(own), &reason));
        assert!(!d.send_light());
        paint(&mut d);
        assert_eq!(d.keyboard_page(), Some(RGB), "still the same section");
        // And if it is gone altogether, nothing is left to set.
        d.keyboard_click(QUICK);
        let (op, _) = d.keyboard.pending.take().unwrap();
        d.keyboard.accept(op, Err(Error::NoReply));
        d.keyboard.accept(Change::Read(0), Ok(Report { diagnostics: "read".into(), ..Default::default() }));
        assert_eq!((d.keyboard.want, d.keyboard_pages()), ([None, None], vec![VIA, TEST, HELP]));
    }

    #[test]
    fn colours_are_offered_where_the_effect_takes_one() {
        let mut d = lit(Some(LOGO_LIGHT), Some(RED));
        let offered = |d: &Dash| (0..=10).filter(|i| d.hits.rect_of(COLOR + i).is_some()).count();
        assert_eq!(offered(&d), 9, "ten colours, the current one is no button");
        assert!(d.hits.rect_of(SPEED).is_none(), "a still light has no speed");
        // "Raindrops" has its own colours: none to choose, and none is sent along.
        d.keyboard_click(MORE);
        let at = more_effects(1).iter().position(|effect| *effect == 24).unwrap();
        assert_eq!(d.choice.as_ref().map(|choice| choice.chosen), Some(choices::Chosen::Effect));
        d.choose(at);
        assert!(d.choice.is_none());
        confirm_light(&mut d);
        assert_eq!((offered(&d), d.hits.rect_of(SPEED).is_some()), (0, true));
        // A colour that is not in the palette stays on offer beside it.
        let own = Light { hue: 100, saturation: 200, ..RED };
        let mut d = lit(None, Some(own));
        assert_eq!(offered(&d), 10);
        d.keyboard_click(COLOR);
        confirm_light(&mut d);
        assert!(offered(&d) == 10 && d.hits.rect_of(COLOR + 10).is_some());
        d.keyboard_click(COLOR + 10);
        assert_eq!(confirm_light(&mut d), own);
    }

    #[test]
    fn a_colour_outside_the_palette_is_the_one_the_light_has() {
        let near = |c: COLORREF, (r, g, b): (i32, i32, i32)| {
            let (cr, cg, cb) = (c.0 as i32 & 255, c.0 as i32 >> 8 & 255, c.0 as i32 >> 16 & 255);
            (cr - r).abs() <= 8 && (cg - g).abs() <= 8 && (cb - b).abs() <= 8
        };
        for (hue, saturation, rgb) in [(1, 255, (255, 6, 0)), (43, 254, (253, 255, 0)), (86, 255, (0, 255, 4)), (129, 255, (0, 249, 255)), (171, 255, (2, 0, 255)), (100, 0, (255, 255, 255)), (0, 128, (255, 127, 127))] {
            assert!(near(light_colour(hue, saturation), rgb), "{hue} {saturation}: {:06x}", light_colour(hue, saturation).0);
        }
    }

    #[test]
    fn late_brightness_confirmation_clears_the_error_without_resending() {
        let mut d = lit(Some(LOGO_LIGHT), Some(RED));
        d.step_light(LEVEL, true);
        let (op, _) = d.keyboard.pending.take().unwrap();
        let Change::Light(1, target) = op else { panic!("expected backlight") };
        d.keyboard.accept(op, Err(Error::Unconfirmed));
        assert!(d.keyboard.failed && d.keyboard.recheck);
        let actual = Light { hue: 15, ..target };
        d.keyboard.accept(Change::ReadLight(1), Ok(with_lights([Some(LOGO_LIGHT), Some(actual)])));
        assert!(!d.keyboard.failed && d.keyboard.notice.is_empty());
        assert_eq!(d.keyboard.want, [Some(LOGO_LIGHT), Some(actual)]);
        assert!(!d.send_light());
        let report = d.keyboard_diagnostics().unwrap();
        assert!(report.contains("Logo last read: brightness=60") && report.contains("Backlight last read: brightness=88"));
    }

    #[test]
    fn quick_brightness_changes_and_missing_readback_keep_the_last_confirmed_controls() {
        let mut d = lit(Some(LOGO_LIGHT), Some(RED));
        let r = d.hits.rect_of(LEVEL).unwrap();
        let y = (r.top + r.bottom) / 2;
        for x in [r.left + 50, r.right - 20, r.left + 80, r.right - 10] {
            assert!(d.start_light(x, y));
            assert!(d.release_light(x));
        }
        let first = confirm_light(&mut d);
        assert_eq!(sent(&d).unwrap().0, 1);
        assert_ne!(first, sent(&d).unwrap().1);
        let (op, _) = d.keyboard.pending.take().unwrap();
        d.keyboard.accept(op, Err(Error::Unconfirmed));
        assert_eq!(d.keyboard.recheck_light.map(|v| v.0), Some(1));
        d.keyboard.accept(Change::ReadLight(1), Err(Error::NoReply));
        paint(&mut d);
        assert_eq!(d.keyboard.want, [Some(LOGO_LIGHT), Some(first)]);
        assert!(d.keyboard.failed && !d.keyboard.recheck && !d.send_light());
        for id in [REFRESH, POWER, LEVEL, ZONE + 1, MORE] {
            assert!(d.hits.rect_of(id).is_some(), "control {id} disappeared");
        }
        d.step_light(LEVEL, true);
        assert_eq!(sent(&d), Some((1, Light { brightness: first.brightness + 8, ..first })));
        confirm_light(&mut d);
        assert!(d.keyboard.notice.is_empty() && !d.keyboard.failed);
    }

    #[test]
    fn a_missing_zone_never_redirects_the_slider_or_hides_the_selector() {
        let mut d = lit(Some(LOGO_LIGHT), Some(RED));
        let r = d.hits.rect_of(LEVEL).unwrap();
        assert!(d.start_light(r.left + 18, (r.top + r.bottom) / 2));
        d.keyboard_click(ZONE + 1);
        assert!(d.release_light(r.right));
        assert_eq!(sent(&d), Some((1, Light { brightness: 160, ..RED })));
        confirm_light(&mut d);
        d.keyboard_click(ZONE + 1);
        paint(&mut d);
        let height = d.panel.bottom - d.panel.top;
        d.keyboard.accept(Change::Read(0), Ok(with_lights([None, Some(RED)])));
        paint(&mut d);
        assert!(d.panel.bottom - d.panel.top >= height, "the zone's controls must remain visible");
        assert_eq!((d.keyboard_page(), d.keyboard.zone()), (Some(RGB), 0));
        for id in [REFRESH, ZONE, TEST, VIA, HELP] {
            assert!(d.hits.rect_of(id).is_some(), "{id} missing");
        }
        assert!(d.hits.rect_of(LEVEL).is_none() && d.hits.rect_of(POWER).is_none());
        d.step_light(LEVEL, true);
        assert!(sent(&d).is_none());
        d.keyboard.accept(Change::Read(0), Ok(with_lights([Some(LOGO_LIGHT), Some(RED)])));
        paint(&mut d);
        assert_eq!(d.keyboard.zone(), 0);
        assert!(d.hits.rect_of(POWER).is_some() && d.hits.rect_of(LEVEL).is_some());
        assert!(sent(&d).is_none());
    }

    #[test]
    fn keyboard_tools_follow_the_selected_connection() {
        let mut d = lit(Some(LOGO_LIGHT), Some(RED));
        d.keyboard.identity = Some((d.status.key.clone(), d.status.hw));
        assert!(keyboard_configurable(&d.status));
        d.replace_status(DeviceStatus { hw: Some(wave::RX), ..d.status.clone() }, String::new());
        assert_eq!(d.keyboard_pages(), [VIA, TEST, HELP]);
        d.start_keyboard(Change::Light(1, RED));
        assert!(d.keyboard.pending.is_none());
        d.keyboard_click(TEST);
        assert!(d.key_test(LPARAM(17 << 16), true));
        d.status.hw = None;
        d.start_keyboard(Change::Read(0));
        assert!(d.keyboard.pending.is_none());
    }

    #[test]
    fn the_logo_has_its_own_light_and_the_keys_keep_theirs() {
        let mut d = lit(Some(LOGO_LIGHT), Some(RED));
        assert!(d.hits.rect_of(ZONE).is_none() && d.hits.rect_of(ZONE + 1).is_some(), "the keys' light comes first");
        d.keyboard_click(ZONE + 1);
        paint(&mut d);
        assert_eq!(d.keyboard.zone(), 0);
        assert_eq!(d.keyboard.glow().0, light_colour(0, 255), "the keys go on showing their own light");
        // Its speed has five steps.
        let r = d.hits.rect_of(SPEED).unwrap();
        assert!(d.start_light(r.right - 1, (r.top + r.bottom) / 2) && d.release_light(r.right));
        assert_eq!(sent(&d), Some((0, Light { speed: 4, ..LOGO_LIGHT })));
        confirm_light(&mut d);
        d.keyboard_click(QUICK);
        assert_eq!(confirm_light(&mut d).effect, 5);
        assert_eq!(d.keyboard.want[1], Some(RED));
        // Switching both off goes one after the other.
        d.keyboard_click(POWER);
        d.keyboard_click(ZONE);
        d.keyboard_click(POWER);
        assert_eq!(sent(&d).map(|(zone, light)| (zone, light.effect)), Some((0, 0)));
        confirm_light(&mut d);
        assert_eq!(sent(&d).map(|(zone, light)| (zone, light.effect)), Some((1, 0)));
        // A keyboard with one light has nothing to choose between.
        for (logo, keys, zone) in [(None, Some(RED), 1), (Some(LOGO_LIGHT), None, 0)] {
            let d = lit(logo, keys);
            assert_eq!(d.keyboard.zone(), zone);
            assert!(d.hits.rect_of(ZONE).is_none() && d.hits.rect_of(ZONE + 1).is_none() && d.hits.rect_of(POWER).is_some());
        }
    }

    #[test]
    fn sections_follow_what_the_keyboard_confirms_and_the_keys_stay_in_place() {
        let mut d = window();
        let mut upper = [TRANSPARENT; wave::SLOTS];
        upper[33] = 0xA9;
        d.keyboard.accept(Change::Read(1), Ok(answer(1, upper)));
        paint(&mut d);
        let (panel, esc) = (d.panel, d.hits.rect_of(KEY).unwrap());
        d.keyboard_click(RGB);
        paint(&mut d);
        let (x, y) = d.keyboard.lit_at.unwrap();
        let inset = d.px(PANEL_INSET);
        // The frame begins where it did: the first key is as far inside as on the other page.
        let board = (d.panel.left + x, d.panel.top + inset + y);
        assert!(d.panel.left == panel.left && d.panel.top == panel.top);
        assert!((5..16).contains(&(esc.left - board.0)) && (5..16).contains(&(esc.top - board.1)), "{esc:?} {board:?}");
        d.keyboard_click(MAP);
        paint(&mut d);
        assert_eq!((d.hits.rect_of(KEY), d.keyboard.layer(), d.panel), (Some(esc), 1, panel), "same keys, same layer");
        assert!(d.keyboard.lit_at.is_none());
        // Lights without a readable map: one section, which then reads the keyboard anew itself.
        let mut lights = answer(0, map());
        lights.via.as_mut().unwrap().keys = None;
        d.keyboard.accept(Change::Read(0), Ok(lights));
        paint(&mut d);
        assert_eq!((d.keyboard_pages(), d.keyboard_page()), (vec![RGB, TEST, VIA, HELP], Some(RGB)));
        assert!(d.hits.rect_of(REFRESH).is_some() && d.hits.rect_of(POWER).is_some());
        // A partial reply should not kick the user out of Lighting or allow a stale edit.
        d.keyboard_click(RGB);
        d.keyboard.accept(Change::Read(0), Ok(with_lights([None, None])));
        paint(&mut d);
        assert_eq!((d.keyboard_pages(), d.keyboard_page()), (vec![MAP, RGB, TEST, VIA, HELP], Some(RGB)));
        assert!(d.hits.rect_of(POWER).is_none() && d.hits.rect_of(LEVEL).is_none() && d.hits.rect_of(REFRESH).is_some());
    }

    #[test]
    fn the_light_breathes_without_painting_the_window() {
        let breathing = Light { effect: 5, brightness: 160, ..RED };
        let mut d = lit(None, Some(breathing));
        let base = |d: &mut Dash| {
            let mut b = Buffer::new(W, H).unwrap();
            d.paint(&mut b, W, H);
            d.base = Some(b);
            d.dirty = false;
        };
        d.look.animations = true;
        base(&mut d);
        let dark = d.base.as_mut().unwrap().px().to_vec();
        d.keyboard.breath = 0.98;
        d.keyboard.breathing_since = Some(Instant::now());
        let Breath::Moved(r) = d.breathe() else { panic!("it breathes") };
        let px = d.base.as_mut().unwrap().px();
        let changed: Vec<usize> = (0..px.len()).filter(|i| px[*i] != dark[*i]).collect();
        assert!(changed.len() > 10_000);
        assert!(changed.iter().all(|i| {
            let (x, y) = ((i % W as usize) as i32, (i / W as usize) as i32);
            (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)
        }));
        // What a whole painting shows is the same.
        let stepped = px.to_vec();
        base(&mut d);
        assert!(*d.base.as_mut().unwrap().px() == *stepped, "no jump between the two ways");
        // Under an open list it holds its breath.
        d.keyboard_click(MORE);
        base(&mut d);
        d.keyboard.breathing_since = Some(Instant::now());
        assert_eq!(d.breathe(), Breath::Held);
        d.close_choice();
        d.dirty = false;
        // Without animations, and with any other effect, it is at its full strength and still.
        d.look.animations = false;
        assert_eq!(d.breathe(), Breath::Over);
        base(&mut d);
        assert!(d.base.as_mut().unwrap().px().iter().map(|p| u64::from(p >> 16 & 255)).sum::<u64>() > dark.iter().map(|p| u64::from(p >> 16 & 255)).sum::<u64>());
        d.look.animations = true;
        d.keyboard.want[1] = Some(RED);
        assert_eq!(d.breathe(), Breath::Over);
    }

    /// `cargo test --release --lib -- --ignored cost_of_a_breath --nocapture`
    #[test]
    #[ignore = "measures"]
    fn cost_of_a_breath() {
        let mut d = lit(None, Some(Light { effect: 5, brightness: 160, ..RED }));
        let mut b = Buffer::new(W, H).unwrap();
        d.paint(&mut b, W, H);
        d.base = Some(b);
        d.dirty = false;
        d.look.animations = true;
        let start = Instant::now();
        for _ in 0..200 {
            d.keyboard.breathing_since = Some(Instant::now());
            assert!(matches!(d.breathe(), Breath::Moved(_)));
            d.base.as_mut().unwrap().px();
        }
        println!("a breath: {:.2} ms", start.elapsed().as_secs_f64() * 1000.0 / 200.0);
    }

    #[test]
    fn the_lighting_fits_in_every_language() {
        for s in [0.85_f32, 1.25] {
            let px = |v: f32| (v * s).round() as i32;
            let mut b = Buffer::new(8, 8).unwrap();
            let mut fonts = Fonts::default();
            let (tab, segment, name) = (fonts.get(px(13.0), 600, Face::Text), fonts.get(px(12.0), 600, Face::Text), fonts.get(px(13.0), 600, Face::Text));
            let value = fonts.get(px(13.0), 400, Face::Text);
            for (code, source) in crate::i18n::BUILT_IN {
                let t = crate::i18n::parse(source).texts;
                let mut width = |key: &str, font| b.measure(&t[key], font).cx;
                let zones = ["Backlight", "Logo"].map(|key| (width(key, segment) + px(20.0)).max(px(44.0))).iter().sum::<i32>() + px(8.0);
                let tabs = ["Key mapping", "Lighting"].map(|key| width(key, tab) + px(22.0)).iter().sum::<i32>() + px(14.0);
                assert!(tabs + zones + px(36.0 + 9.0 + 16.0) <= px(690.0), "{code} at {s}: the head");
                let quick = ["Static", "Breathe"].map(|key| (width(key, segment) + px(20.0)).max(px(60.0))).iter().sum::<i32>() + px(8.0);
                assert!(quick + px(8.0) + width("More effects", value) + px(43.0) <= px(690.0), "{code} at {s}: the effects");
                for key in ["Brightness", "Effect speed"] {
                    assert!(width(key, name) + px(26.0 + 18.0) <= px(690.0 * 0.45), "{code} at {s}: {key}");
                }
            }
        }
    }

    #[test]
    fn groups_and_functions_fit_in_every_language() {
        for s in [0.85_f32, 1.25] {
            let px = |v: f32| (v * s).round() as i32;
            let mut b = Buffer::new(8, 8).unwrap();
            let mut fonts = Fonts::default();
            for (code, source) in crate::i18n::BUILT_IN {
                let t = crate::i18n::parse(source).texts;
                let least = fonts.get(px(10.5), 600, Face::Text);
                let groups: i32 = ["Basic", "Fn & Nav", "Numpad", "Media", "Layers", "Lighting", "Special"].iter().map(|name| b.measure(&t[*name], least).cx + px(10.0)).sum();
                let own = b.measure("Wave 75", least).cx + px(10.0);
                assert!(groups + own <= px(690.0 - 44.0 - 6.0), "{code} at {s}: groups");
                // Four tiles in a row, with a sign and without.
                let small = fonts.get(px(9.0).max(6), 400, Face::Text);
                let tile = px((690.0 - 15.0) / 4.0) - px(8.0);
                for name in ["Previous track", "Play / pause", "Next track", "Volume down", "Volume up", "Brightness down", "Media player", "Browser back", "Browser forward", "Home page", "Screenshot", "Lock screen", "Select all"] {
                    assert!(b.measure(&t[name], small).cx + px(22.0) <= tile, "{code} at {s}: {name}");
                }
                for name in ["Hold for {layer}", "Toggle {layer}", "{layer} for one key", "Hold or tap: {layer}", "Switch to {layer}", "{layer} by default"] {
                    let text = t[name].replace("{layer}", &format!("{} 3", t["Layer"]));
                    assert!(b.measure(&text, small).cx <= tile, "{code} at {s}: {text}");
                }
                for name in ["Lighting on / off", "As in the layer below", "Disable", "Wheel down", "Saturation −"] {
                    assert!(b.measure(&t[name], small).cx <= tile, "{code} at {s}: {name}");
                }
            }
        }
    }

    /// The catalog in a real window, for looking at it without a Wave 75: the window gets the answer
    /// a keyboard would give, keys and functions are clicked, and what is written then fails because
    /// there is no such keyboard. Pictures go to target/previews/live-*.ppm.
    /// `cargo test --release --lib -- --ignored live_catalog --nocapture`
    #[test]
    #[ignore = "opens a window"]
    fn live_catalog() {
        use std::sync::Mutex;
        use std::time::{Duration, Instant};
        const ANSWER: u32 = WM_APP + 90;
        const PLACE: u32 = WM_APP + 91;
        static FRAMES: Mutex<Vec<(Instant, i32)>> = Mutex::new(Vec::new());
        static FOUND_AT: Mutex<Option<RECT>> = Mutex::new(None);
        static NOTICE: Mutex<String> = Mutex::new(String::new());
        static ALONE: Mutex<bool> = Mutex::new(false);
        unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            let msg = unsafe { &*(lp.0 as *const MSG) };
            if code >= 0 && wp.0 == 1 {
                match msg.message {
                    ANSWER => {
                        with(|d| {
                            d.keyboard.pending = None;
                            let light = Light { brightness: 99, effect: msg.wParam.0 as u8, speed: 120, hue: 232, saturation: 255 };
                            d.keyboard.accept(Change::Read(0), Ok(with_lights([Some(LOGO_LIGHT), Some(light)])));
                            d.hits.clear();
                            d.invalidate();
                        });
                    }
                    PLACE => {
                        *FOUND_AT.lock().unwrap() = with(|d| d.hits.rect_of(msg.wParam.0 as u32)).flatten();
                        *NOTICE.lock().unwrap() = with(|d| d.keyboard.notice.clone()).unwrap_or_default();
                        *ALONE.lock().unwrap() = with(|d| !d.animating() && d.focus_ring().is_none() && !d.dirty).unwrap_or_default();
                    }
                    WM_PAINT => FRAMES.lock().unwrap().push((Instant::now(), with(|d| d.keyboard.fold.px).unwrap_or(-1))),
                    _ => {}
                }
            }
            unsafe { CallNextHookEx(None, code, wp, lp) }
        }
        let ui = std::thread::spawn(|| {
            let thread = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
            let hook = unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(hook), None, thread) }.unwrap();
            crate::i18n::set_language("uk");
            run_keyboard();
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        });
        let wait = |ms| std::thread::sleep(Duration::from_millis(ms));
        wait(2500);
        let hwnd = dashboards()
            .into_iter()
            .find(|h| {
                let mut pid = 0;
                unsafe { GetWindowThreadProcessId(*h, Some(&mut pid)) };
                pid == std::process::id()
            })
            .expect("our window");
        let post = |to: HWND, msg, wp: usize, lp: isize| unsafe { PostMessageW(Some(to), msg, WPARAM(wp), LPARAM(lp)).unwrap() };
        let place = |id: u32| {
            post(hwnd, PLACE, id as usize, 0);
            wait(120);
            *FOUND_AT.lock().unwrap()
        };
        let click = |id: u32| {
            let r = place(id).unwrap_or_else(|| panic!("{id} is not on view"));
            let at = ((r.top + r.bottom) / 2) << 16 | (r.left + r.right) / 2;
            FRAMES.lock().unwrap().clear();
            post(hwnd, WM_LBUTTONDOWN, 1, at as isize);
            post(hwnd, WM_LBUTTONUP, 0, at as isize);
        };
        let picture = |name: &str| unsafe {
            let mut r = RECT::default();
            GetWindowRect(hwnd, &mut r).unwrap();
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let mut b = Buffer::new(w, h).unwrap();
            let dc = GetDCEx(Some(hwnd), None, DCX_WINDOW | DCX_CACHE);
            BitBlt(b.dc, 0, 0, w, h, Some(dc), 0, 0, SRCCOPY).unwrap();
            ReleaseDC(Some(hwnd), dc);
            let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
            ppm.extend(b.px().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
            std::fs::write(format!("target/previews/live-{name}.ppm"), ppm).unwrap();
            println!("{name}: {w} x {h} at {}, {}", r.left, r.top);
        };
        let frames = |what: &str| {
            let frames = FRAMES.lock().unwrap();
            let moving: Vec<_> = frames.windows(2).filter(|f| f[0].1 != f[1].1).collect();
            let (first, last) = (moving.first().map(|f| f[0].0), moving.last().map(|f| f[1].0));
            let took = first.zip(last).map_or(0, |(a, b)| (b - a).as_millis());
            println!("{what}: {} heights in {took} ms: {:?}", moving.len(), frames.iter().map(|f| f.1).collect::<Vec<_>>());
        };
        std::fs::create_dir_all("target/previews").unwrap();
        post(hwnd, ANSWER, 1, 0);
        wait(400);
        picture("closed");
        let f = place(KEY + 52);
        click(KEY + 52);
        wait(130);
        picture("half");
        wait(600);
        frames("open");
        picture("open");
        assert_eq!(place(KEY + 52), f, "the key has not moved");
        click(FIND);
        wait(400);
        let edit = unsafe { FindWindowExW(Some(hwnd), None, w!("EDIT"), None) }.expect("the search field");
        for c in "volume".encode_utf16() {
            post(edit, WM_CHAR, usize::from(c), 0);
        }
        wait(400);
        picture("search");
        // Esc goes back to the groups and leaves the window open.
        post(edit, WM_KEYDOWN, usize::from(VK_ESCAPE.0), 0);
        wait(300);
        assert!(unsafe { FindWindowExW(Some(hwnd), None, w!("EDIT"), None) }.is_err(), "the field is gone");
        assert!(place(GROUP + 2).is_some());
        click(GROUP + 2);
        wait(200);
        click(ASSIGN + 4);
        wait(60);
        picture("assigned");
        wait(1500);
        frames("close");
        let _ = place(0);
        println!("after the refusal: {}", NOTICE.lock().unwrap());
        picture("refused");

        // The lighting: a slider that is held, the list of effects, the breathing light and a change
        // nobody confirms.
        post(hwnd, ANSWER, 1, 0);
        wait(200);
        click(RGB);
        wait(300);
        picture("light");
        let r = place(LEVEL).unwrap();
        let at = |x: i32| (((r.top + r.bottom) / 2) << 16 | x) as isize;
        post(hwnd, WM_LBUTTONDOWN, 1, at((r.left + r.right) / 2));
        for i in 1..=12 {
            post(hwnd, WM_MOUSEMOVE, 1, at((r.left + r.right) / 2 - 15 * i));
            wait(16);
        }
        wait(100);
        picture("light-held");
        post(hwnd, WM_KEYDOWN, usize::from(VK_ESCAPE.0), 0);
        post(hwnd, WM_LBUTTONUP, 0, at(r.left + 40));
        wait(200);
        picture("light-given-up");
        click(MORE);
        wait(300);
        picture("light-list");
        post(hwnd, WM_KEYDOWN, usize::from(VK_ESCAPE.0), 0);
        wait(100);
        post(hwnd, ANSWER, 5, 0);
        wait(900);
        picture("breath-1");
        let used = || {
            let mut t = [windows::Win32::Foundation::FILETIME::default(); 4];
            let [a, b, kernel, user] = &mut t;
            unsafe { windows::Win32::System::Threading::GetProcessTimes(windows::Win32::System::Threading::GetCurrentProcess(), a, b, kernel, user).unwrap() };
            (u64::from(t[2].dwLowDateTime) + u64::from(t[3].dwLowDateTime)) / 10_000
        };
        FRAMES.lock().unwrap().clear();
        let before = used();
        wait(3000);
        println!("breathing: {} paintings and {} ms of processor time in 3 s", FRAMES.lock().unwrap().len(), used() - before);
        let _ = place(0);
        println!("only the keys are drawn for it: {}", *ALONE.lock().unwrap());
        picture("breath-2");
        click(POWER);
        wait(1500);
        let _ = place(0);
        println!("after the refusal: {}", NOTICE.lock().unwrap());
        picture("light-refused");
        post(hwnd, WM_CLOSE, 0, 0);
        ui.join().unwrap();
    }

    #[test]
    fn names_of_the_sections_fit_in_every_language() {
        for s in [0.85_f32, 1.25] {
            let px = |v: f32| (v * s).round() as i32;
            let mut b = Buffer::new(8, 8).unwrap();
            let mut fonts = Fonts::default();
            let (f, small) = (fonts.get(px(14.0), 600, Face::Text), fonts.get(px(12.0), 400, Face::Text));
            for (code, source) in crate::i18n::BUILT_IN {
                let t = crate::i18n::parse(source).texts;
                let tabs = ["Key mapping", "Lighting"].map(|name| b.measure(&t[name], f).cx + px(24.0)).iter().sum::<i32>() + px(21.0);
                assert!(tabs <= px(690.0 - 92.0), "{code} at {s}: tabs");
                let segments = fonts.get(px(12.0), 600, Face::Text);
                let each = (b.measure(&t["Base"], segments).cx + px(20.0)).max(px(44.0));
                // With room for the picked key and what it does in between.
                let line = b.measure(&t["Layer"], small).cx + px(10.0) + each + 3 * px(46.0) + px(170.0) + px(12.0) + px(12.0) + b.measure(&t["Remapped: {n}"], small).cx + px(44.0);
                assert!(line <= px(690.0), "{code} at {s}: layers");
            }
        }
    }
}
