//! Movement in the dashboard. A painting is made once, as it is to be in the end; what was on screen
//! before then turns into it, whatever the change was: something pointed at, another value, another
//! section, device or theme. On top of that the panel's lower edge travels to its new height, lists
//! and the settings come and go with a small shift, and a switch moves its knob. All of it is copying
//! finished pictures: nothing is drawn anew for a step.
//!
//! A change in the middle of a movement goes on from what is on screen at that moment. Without
//! animations every painting shows at once.
use super::*;
use std::time::Instant;

const USUAL_MS: f32 = 140.0;
const VIEW_MS: f32 = 180.0;
const HEIGHT_MS: f32 = 190.0;
const LIST_MS: (f32, f32) = (135.0, 95.0);
const SETTINGS_MS: (f32, f32) = (165.0, 115.0);
const PRESS_MS: (f32, f32) = (70.0, 150.0);
/// How far the panel's content, a list and the settings come from.
const SHIFT: f32 = 3.0;
const SETTINGS_SHIFT: (f32, f32) = (5.0, 4.0);
/// Free of content above the panel's lower edge.
const EDGE: f32 = 20.0;
/// How much a pressed button steps back.
const PRESSED: f32 = 0.2;

/// Areas of the switches themselves, + which one; never hit, the control lies over them.
pub(super) const KNOB: u32 = 11_200;
pub(super) const KNOBS: u32 = 3;

#[derive(Clone, Copy)]
pub(super) enum Knob {
    Animations,
    CutOff,
    Light,
}

/// What a painting shows, as far as it decides how the next one follows it.
#[derive(Clone, Debug, Default, PartialEq)]
struct View {
    tab: usize,
    device: String,
    page: Option<u32>,
    range: usize,
    theme: (&'static str, COLORREF),
    panel: RECT,
    /// The open list and where it comes from: below its button (-1) or above it (1).
    list: Option<(RECT, f32)>,
    settings: Option<RECT>,
    /// Panel, devices, list.
    scroll: (i32, i32, i32),
    /// On, and pointed at.
    knobs: [Option<(bool, bool)>; KNOBS as usize],
}

/// A list or the settings on their way in or out.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Popup {
    r: RECT,
    /// Where it comes from, or goes to.
    shift: f32,
    /// Its opacity at the beginning.
    from: f32,
    opening: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Plan {
    ms: f32,
    popup: Option<Popup>,
    /// The panel's lower edge before and after.
    edge: Option<(i32, i32)>,
    /// The panel has got another content, which comes from a little further down.
    shifts: bool,
    knob: Option<usize>,
}

/// How `now` follows `was`. None: at once, as with everything that is moved by hand.
fn plan(was: &View, now: &View) -> Option<Plan> {
    let moved = (was.tab, &was.device) != (now.tab, &now.device);
    // The settings opening or closing has its own movement; only a page of them to another is a turn.
    let settings_page = |v: &View| v.page.is_some_and(|p| p >= 10_000);
    let (entering, other_page) = (settings_page(was) != settings_page(now), was.page != now.page);
    let elsewhere = moved || (other_page && !entering) || was.range != now.range;
    if was.scroll != now.scroll && !elsewhere && was.list.is_some() == now.list.is_some() {
        return None;
    }
    let mut ms = None;
    let mut popup = None;
    match (was.settings, now.settings) {
        (None, Some(r)) => (popup, ms) = (Some(Popup { r, shift: SETTINGS_SHIFT.0, from: 0.0, opening: true }), Some(SETTINGS_MS.0)),
        (Some(r), None) => (popup, ms) = (Some(Popup { r, shift: SETTINGS_SHIFT.1, from: 1.0, opening: false }), Some(SETTINGS_MS.1)),
        _ => {}
    }
    match (was.list, now.list) {
        (None, Some((r, side))) => (popup, ms) = (Some(Popup { r, shift: SHIFT * side, from: 0.2, opening: true }), Some(LIST_MS.0)),
        (Some((r, _)), None) if popup.is_none() => (popup, ms) = (Some(Popup { r, shift: 0.0, from: 1.0, opening: false }), Some(LIST_MS.1)),
        _ => {}
    }
    let (a, b) = (was.panel, now.panel);
    let same_place = (a.left, a.top, a.right) == (b.left, b.top, b.right) && a.right > a.left;
    let covered = [was, now].iter().any(|view| view.list.is_some() || view.settings.is_some());
    let edge = (same_place && a.bottom != b.bottom && !covered).then_some((a.bottom, b.bottom));
    let ms = if elsewhere || was.theme != now.theme { VIEW_MS } else { ms.unwrap_or(if edge.is_some() { HEIGHT_MS } else { USUAL_MS }) };
    let knob = (0..KNOBS as usize).find(|i| matches!((was.knobs[*i], now.knobs[*i]), (Some((a, _)), Some((b, _))) if a != b));
    // Another device in the same section: what is the same on both stays, only the values change.
    let other_content = was.tab != now.tab || (moved && now.tab == MOUSE_TAB as usize);
    Some(Plan { ms, popup, edge, shifts: other_content && same_place && !covered, knob })
}

struct Fade {
    plan: Plan,
    start: Instant,
    /// Everything that differs.
    area: RECT,
    panel: RECT,
    /// The switch that moves, and how it is now.
    knob: Option<(RECT, bool, bool)>,
}

impl Fade {
    fn progress(&self) -> f32 {
        (self.start.elapsed().as_secs_f32() * 1000.0 / self.plan.ms).min(1.0)
    }
    fn running(&self) -> bool {
        self.progress() < 1.0
    }
    /// The panel's lower edge on its way.
    fn edge(&self, p: f32) -> Option<i32> {
        self.plan.edge.map(|(from, to)| from + ((to - from) as f32 * p).round() as i32)
    }
}

pub(super) struct Motion {
    /// The next painting follows what is on screen instead of replacing it.
    pub(super) soft: bool,
    view: Option<View>,
    fade: Option<Fade>,
    /// What was on screen when the movement began, what is on screen during it, and the lower part
    /// of the panel.
    before: Option<Buffer>,
    shown: Option<Buffer>,
    lower: Option<Buffer>,
    /// The button that is held down, or was.
    pressed: Option<(u32, RECT)>,
    press: Tween,
    /// The panel scrolls by itself to what was opened or is focused, in this section of this device.
    pub(super) scroll: Option<Tween>,
    scrolls: (usize, String),
    /// The last step drew everything anew; so does the one after it.
    redrew: bool,
    /// As painted: the switches and the settings.
    pub(super) knobs: [Option<(bool, bool)>; KNOBS as usize],
    pub(super) settings: Option<RECT>,
}

impl Default for Motion {
    fn default() -> Self {
        Motion {
            soft: false,
            view: None,
            fade: None,
            before: None,
            shown: None,
            lower: None,
            pressed: None,
            press: Tween::new(0.0),
            scroll: None,
            scrolls: Default::default(),
            redrew: false,
            knobs: Default::default(),
            settings: None,
        }
    }
}

impl Dash {
    /// Something changes its place or size by itself, so every step is a painting of its own.
    pub(super) fn redrawing(&self) -> bool {
        self.reveal.running() || self.keyboard.fold.running() || self.motion.scroll.is_some()
    }

    pub(super) fn animating(&self) -> bool {
        self.redrawing() || self.strip.sliding() || self.motion.press.running() || self.fading()
    }

    /// One finished picture turns into another.
    pub(super) fn fading(&self) -> bool {
        self.motion.fade.as_ref().is_some_and(Fade::running)
    }

    /// A step of whatever moves. False when nothing does any more.
    pub(super) fn step_motion(&mut self) -> bool {
        let redraws = self.redrawing();
        // Once more after the last step: then everything has arrived.
        if redraws || self.motion.redrew {
            self.dirty = true;
        }
        self.motion.redrew = redraws;
        self.animating() || redraws
    }

    /// Animations were switched off: everything is at once where it was going.
    pub(super) fn stop_motion(&mut self) {
        self.reveal = Tween::new(1.0);
        self.keyboard.fold.arrive();
        if let Some(scroll) = self.motion.scroll.take() {
            self.panel_scroll = scroll.to.round() as i32;
        }
        self.motion.fade = None;
        self.motion.press = Tween::new(0.0);
        self.invalidate();
    }

    /// Something is moved by hand: it stays under the pointer.
    fn held(&self) -> bool {
        self.strip.moving_tiles() || self.scale_drag.is_some()
            || matches!(self.dpi_slider, DpiSliderInteraction::Dragging(_))
            || matches!(self.lift_off_slider, LiftOffSliderInteraction::Dragging(_))
            || self.keyboard.held()
            || self.hover == Some(headphones::LEVEL)
    }

    fn view(&self) -> View {
        View {
            tab: self.tab,
            device: self.status.key.clone(),
            // Another page of the settings is another section: the picture turns into it.
            page: if self.settings_open { Some(10_000 + self.prefs.page as u32) } else { self.keyboard_tab_active().then(|| self.keyboard_page()).flatten() },
            range: self.range,
            theme: (self.theme.name, self.theme.bg),
            panel: self.panel,
            list: self.choice.as_ref().map(|choice| (choice.frame, if choice.up { 1.0 } else { -1.0 })),
            settings: self.motion.settings,
            scroll: (if self.settings_open || self.addons_open { self.prefs.scroll } else { self.panel_scroll }, self.strip.scroll, self.choice.as_ref().map_or(0, |choice| choice.scroll)),
            knobs: self.motion.knobs,
        }
    }

    /// Scrolls on towards where the panel scrolls by itself.
    pub(super) fn step_scroll(&mut self) {
        if (self.motion.scrolls.0, self.motion.scrolls.1.as_str()) != (self.tab, self.status.key.as_str()) {
            self.motion.scroll = None;
        }
        if let Some(scroll) = &self.motion.scroll {
            self.panel_scroll = scroll.value().round() as i32;
            if !scroll.running() {
                self.motion.scroll = None;
            }
        }
    }

    /// Scrolls the panel to `target`: smoothly with animations, else at once.
    pub(super) fn glide_panel(&mut self, target: i32) {
        let target = target.clamp(0, self.panel_scroll_max);
        if target == self.panel_scroll {
            return;
        }
        if self.look.animations && !self.hwnd.0.is_null() {
            let mut scroll = Tween::new(self.panel_scroll as f32);
            scroll.go(target as f32, HEIGHT_MS);
            self.motion.scroll = Some(scroll);
            self.motion.scrolls = (self.tab, self.status.key.clone());
            self.start_anim();
        } else {
            self.panel_scroll = target;
        }
        self.invalidate();
    }

    /// Before a painting: keeps what is on screen if the new one is to follow it.
    pub(super) fn keep_shown(&mut self, size: (i32, i32)) -> bool {
        let soft = std::mem::take(&mut self.motion.soft) && self.look.animations;
        if self.base.as_ref().is_none_or(|base| base.size() != size) {
            self.motion.fade = None;
            return false;
        }
        if !soft || self.held() {
            return false;
        }
        if self.fading() {
            // In the middle of a movement: from here on it goes somewhere else.
            let edge = self.compose();
            std::mem::swap(&mut self.motion.before, &mut self.motion.shown);
            if let (Some(view), Some(edge)) = (&mut self.motion.view, edge) {
                view.panel.bottom = edge;
            }
            return true;
        }
        if self.motion.before.as_ref().is_none_or(|before| before.size() != size) {
            self.motion.before = Buffer::new(size.0, size.1);
        }
        let (Some(before), Some(base)) = (&mut self.motion.before, &self.base) else { return false };
        before.take_from(base, 0, 0);
        true
    }

    /// After a painting: begins the movement from what was kept, or lets a running one go on
    /// towards what is there now.
    pub(super) fn follow_shown(&mut self, kept: bool) {
        let now = self.view();
        let was = self.motion.view.replace(now.clone());
        let by_hand = self.held() || self.keyboard.fold.running() || self.motion.scroll.is_some();
        let plan = was.as_ref().filter(|_| !by_hand).and_then(|was| plan(was, &now));
        let running = self.motion.fade.take().filter(|fade| !kept && fade.running());
        let (Some(plan), Some(before), Some(base)) = (plan, &mut self.motion.before, &mut self.base) else { return };
        if !kept && running.is_none() {
            return;
        }
        let Some(area) = before.differs(base) else { return };
        self.motion.fade = Some(match running {
            Some(fade) => Fade { area, ..fade },
            None => {
                let knob = plan.knob.and_then(|i| Some((self.hits.rect_of(KNOB + i as u32)?, now.knobs[i]?)));
                Fade { plan, start: Instant::now(), area, panel: now.panel, knob: knob.map(|(r, (on, hover))| (r, on, hover)) }
            }
        });
        if !self.hwnd.0.is_null() {
            self.start_anim();
        }
    }

    /// Puts the picture between the two into `shown`. Returns where the panel's edge is.
    fn compose(&mut self) -> Option<i32> {
        let size = self.base.as_ref()?.size();
        if self.motion.shown.as_ref().is_none_or(|shown| shown.size() != size) {
            self.motion.shown = Buffer::new(size.0, size.1);
        }
        let mut out = self.motion.shown.take()?;
        let mut lower = self.motion.lower.take();
        let mut edge = None;
        if let Some(base) = &self.base {
            out.take_from(base, 0, 0);
        }
        if let (Some(base), Some(before), Some(fade)) = (&self.base, &self.motion.before, &self.motion.fade) {
            let p = gui::ease_out(fade.progress());
            let a = fade.area;
            out.draw_part(before, (a.left, a.top), a, 1.0);
            out.draw_part(base, (a.left, a.top), a, p);
            edge = fade.edge(p);
            let panel = fade.panel;
            let radius = self.px(PANEL_RADIUS);
            let low = fade.plan.edge.map_or(panel.bottom, |(from, to)| from.min(to)) - radius;
            // Two contents never lie over each other for long: the old one is gone while the new one is
            // still coming.
            let leaving = if fade.plan.shifts { (1.0 - 2.0 * p).max(0.0) } else { 1.0 - p };
            if fade.plan.shifts {
                // Without the panel's frame and round corners, which stay where they are.
                let by = (SHIFT * self.s * (1.0 - p)).round() as i32;
                let inset = self.px(PANEL_PAD - 2.0);
                let r = RECT { left: panel.left + inset, top: panel.top + 2, right: panel.right - inset, bottom: low };
                if r.bottom > r.top + by {
                    out.fill(r.left, r.top, r.right - r.left, r.bottom - r.top, self.theme.panel);
                    out.draw_part(before, (r.left, r.top), r, leaving);
                    out.draw_part(base, (r.left, r.top), RECT { top: r.top + by, ..r }, p);
                }
            }
            if let (Some((from, to)), Some(edge)) = (fade.plan.edge, edge) {
                // Below the lower of the two edges' round corners: the window's background, the empty
                // panel down to where its edge is now, and as much of the higher panel's content.
                let (w, h) = (panel.right - panel.left, from.max(to) - low);
                if lower.as_ref().is_none_or(|lower| lower.size() != (w, h)) {
                    lower = Buffer::new(w, h);
                }
                if let Some(lower) = &mut lower {
                    self.backdrop_at(lower, panel.left, low);
                    let t = &self.theme;
                    lower.card(0.0, -2.0 * radius as f32, w as f32, (2 * radius + edge - low) as f32, PANEL_RADIUS * self.s, t.panel, t.stroke);
                    let (content, seen) = if to > from { (base, p) } else { (before, leaving) };
                    let height = edge - self.px(EDGE) - low;
                    if height > 0 {
                        lower.draw_part(content, (panel.left, low), rect(0, 0, w, height), seen);
                    }
                    out.draw_part(lower, (0, 0), rect(panel.left, low, w, h), 1.0);
                }
            }
            if let Some(Popup { r, shift, from, opening }) = fade.plan.popup {
                let (under, over, seen, by) = if opening {
                    (before, base, from + (1.0 - from) * p, shift * (1.0 - p))
                } else {
                    (base, before, 1.0 - p, shift * p)
                };
                let by = (by * self.s).round() as i32;
                out.draw_part(under, (r.left, r.top), r, 1.0);
                let to = RECT { top: r.top + by.max(0), bottom: r.bottom + by.min(0), ..r };
                out.draw_part(over, (r.left, r.top - by.min(0)), to, seen);
            }
            if let Some((r, on, hover)) = fade.knob {
                let at = if on { p } else { 1.0 - p };
                let (w, h) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
                controls::switch_at(&mut out, &self.theme, r.left as f32, r.top as f32, w, h, at, hover);
            }
        }
        (self.motion.shown, self.motion.lower) = (Some(out), lower);
        edge
    }

    /// Shows the window's picture as it is at this moment.
    pub(super) fn present(&mut self, hdc: HDC) {
        if !self.fading() {
            self.motion.fade = None;
        }
        let press = if self.strip.moving_tiles() { 0.0 } else { self.motion.press.value() };
        let pressed = self.motion.pressed.filter(|_| press > 0.01).map(|(id, r)| self.hits.rect_of(id).unwrap_or(r));
        let ring = self.focus_ring();
        if self.motion.fade.is_none() && pressed.is_none() && ring.is_none() {
            if let Some(base) = &self.base {
                base.blit(hdc);
            }
            return;
        }
        self.compose();
        let Some(shown) = &mut self.motion.shown else { return };
        if let Some(r) = pressed {
            shown.step_back(r, PRESSED * press);
        }
        if let Some(r) = ring {
            let gap = 2.0 * self.s;
            let (x, y, w, h) = (r.left as f32 - gap, r.top as f32 - gap, (r.right - r.left) as f32 + 2.0 * gap, (r.bottom - r.top) as f32 + 2.0 * gap);
            // Along the round corners of what it goes around.
            let radius = if self.focus.is_some_and(|id| (ID_DEVICE..ID_SESSION_ROW).contains(&id)) { PANEL_RADIUS + 2.0 } else { 11.0 };
            shown.ring(x, y, w, h, radius * self.s, (1.6 * self.s).max(1.5), self.theme.accent);
        }
        shown.blit(hdc);
    }

    /// The button at (x, y) is held down; it steps back a little until it is let go.
    pub(super) fn press_at(&mut self, x: i32, y: i32) {
        let hit = self.hits.at(x, y).filter(|id| focus::is_button(*id));
        self.motion.pressed = hit.and_then(|id| Some((id, self.hits.rect_of(id)?)));
        if self.motion.pressed.is_some() && self.look.animations {
            self.motion.press.go(1.0, PRESS_MS.0);
            self.start_anim();
        }
    }

    pub(super) fn release_press(&mut self) {
        if self.motion.press.to > 0.0 {
            self.motion.press.go(0.0, PRESS_MS.1);
            self.start_anim();
        }
    }

    /// The pointer left the button that is held down.
    pub(super) fn release_press_off(&mut self, hover: Option<u32>) {
        if self.motion.pressed.is_some_and(|(id, _)| hover != Some(id)) {
            self.release_press();
        }
    }

    /// Remembers where a switch is drawn and how it stands; its hit area is added after this.
    pub(super) fn knob(&mut self, which: Knob, r: RECT, on: bool, hover: bool) {
        self.motion.knobs[which as usize] = Some((on, hover));
        self.hits.add(r, KNOB + which as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: i32 = 1024;
    const H: i32 = 900;

    fn dash() -> Dash {
        let mouse = DeviceStatus { key: "m 0".into(), name: "Mouse".into(), kind: DeviceKind::Mouse, percent: 40, connected: true, ..Default::default() };
        let mut d = Dash::new(HWND::default(), mouse.clone(), String::new(), Theme::onyx(), 1.0, BATTERY_TAB);
        d.devices = (0..4).map(|i| (DeviceStatus { key: format!("m {i}"), ..mouse.clone() }, String::new())).collect();
        d.look.appearance = crate::settings::Appearance::Dark;
        d.prefs.page = preferences::APPEARANCE;
        d.reveal = Tween::new(1.0);
        render(&mut d);
        d
    }

    /// As in the window, which tests do not have.
    fn render(d: &mut Dash) {
        d.step_scroll();
        let kept = d.keep_shown((W, H));
        let mut b = d.base.take().unwrap_or_else(|| Buffer::new(W, H).unwrap());
        d.paint(&mut b, W, H);
        d.base = Some(b);
        d.dirty = false;
        d.follow_shown(kept);
    }

    /// The movement at `part` of its time.
    fn at(d: &mut Dash, part: f32) -> Vec<u32> {
        let fade = d.motion.fade.as_mut().expect("it moves");
        // So slow that the time the test itself takes does not count.
        fade.plan.ms = 100_000.0;
        fade.start = Instant::now() - std::time::Duration::from_secs_f32(100.0 * part);
        d.compose();
        d.motion.shown.as_mut().unwrap().px().to_vec()
    }

    fn base(d: &mut Dash) -> Vec<u32> {
        d.base.as_mut().unwrap().px().to_vec()
    }

    fn far(a: &[u32], b: &[u32]) -> u64 {
        let part = |p: u32, i: u32| i64::from(p >> (8 * i) & 255);
        a.iter().zip(b).map(|(a, b)| (0..3).map(|i| part(*a, i).abs_diff(part(*b, i))).sum::<u64>()).sum()
    }

    #[test]
    fn tile_drag_interrupts_the_dashboard_fade_and_does_not_restart_it_on_drop() {
        let mut d = dash();
        d.look.animations = true;
        let a = d.hits.rect_of(ID_DEVICE).unwrap();
        let b = d.hits.rect_of(ID_DEVICE + 2).unwrap();
        d.hover = Some(ID_DEVICE + 1);
        d.invalidate();
        render(&mut d);
        assert!(d.motion.fade.is_some());
        assert!(d.start_tile(a.left + 12, a.top + 10));
        d.move_tile(b.left + 22, b.top + 10);
        render(&mut d);
        assert!(d.motion.fade.is_none());
        assert!(d.strip.sliding());
        assert!(d.cancel_tile());
        render(&mut d);
        assert!(d.motion.fade.is_none());
        assert!(d.animating());
    }

    #[test]
    fn every_change_begins_at_what_was_shown_and_ends_at_the_painting() {
        let changes: [(&str, fn(&mut Dash)); 6] = [
            ("pointed at", |d| d.hover = Some(ID_TAB + HISTORY_TAB as u32)),
            ("section", |d| d.set_tab(HISTORY_TAB)),
            ("device", |d| d.switch_device(2)),
            ("settings", |d| d.toggle_settings()),
            ("theme", |d| d.theme = Theme::pearl()),
            ("status", |d| d.devices[1].0.percent = 99),
        ];
        for (name, change) in changes {
            let mut d = dash();
            let before = base(&mut d);
            change(&mut d);
            d.invalidate();
            render(&mut d);
            let after = base(&mut d);
            let whole = far(&before, &after);
            assert!(whole > 0, "{name}");
            let steps = [0.0, 0.1, 0.3, 0.6, 0.999].map(|part| at(&mut d, part));
            assert!(far(&steps[0], &before) <= whole / 4, "{name} begins at {} of {whole}", far(&steps[0], &before));
            assert!(far(&steps[4], &after) <= whole / 50, "{name} ends {} of {whole} away", far(&steps[4], &after));
            // (What comes from further down is a little off at first.)
            for pair in steps.windows(2) {
                assert!(far(&pair[1], &after) < far(&pair[0], &after) * 11 / 10, "{name} comes closer all the time");
            }
            assert!(far(&steps[3], &after) < whole / 3, "{name}");
            if name == "device" {
                // Headings that both devices have never fade.
                let same: Vec<usize> = (0..before.len()).filter(|i| before[*i] == after[*i]).collect();
                assert!(steps.iter().all(|step| same.iter().all(|i| far(&step[*i..=*i], &after[*i..=*i]) <= 6)), "{name}");
            }
        }
    }

    #[test]
    fn movements_arrive_at_every_scale() {
        for s in [0.8_f32, 0.85, 1.25, 1.875] {
            let size = ((W as f32 * s) as i32, (H as f32 * s) as i32);
            let mut d = dash();
            d.s = s;
            d.base = None;
            let render = |d: &mut Dash| {
                let kept = d.keep_shown(size);
                let mut b = d.base.take().unwrap_or_else(|| Buffer::new(size.0, size.1).unwrap());
                d.paint(&mut b, size.0, size.1);
                d.base = Some(b);
                d.follow_shown(kept);
            };
            render(&mut d);
            let changes: [fn(&mut Dash); 6] = [|d| d.set_tab(HISTORY_TAB), |d| d.toggle_sessions(false), |d| d.toggle_settings(), |d| d.settings_click(ID_PREFS_THEME), |d| d.toggle_settings(), |d| d.switch_device(1)];
            for (i, change) in changes.into_iter().enumerate() {
                let before = base(&mut d);
                change(&mut d);
                render(&mut d);
                let after = base(&mut d);
                let whole = far(&before, &after);
                assert!(far(&at(&mut d, 0.999), &after) <= whole / 50, "change {i} at {s}");
                // (A list is there a little from the start.)
                assert!(far(&at(&mut d, 0.0), &before) <= whole / 3, "change {i} at {s}");
                d.motion.fade = None;
            }
        }
    }

    #[test]
    fn a_change_on_the_way_goes_on_from_there() {
        let mut d = dash();
        let start = base(&mut d);
        d.set_tab(HISTORY_TAB);
        render(&mut d);
        let half = at(&mut d, 0.3);
        // Back again in the middle: no jump, and at the end everything is as it was.
        d.set_tab(BATTERY_TAB);
        render(&mut d);
        let turned = at(&mut d, 0.0);
        let way = far(&half, &start);
        assert!(far(&turned, &half) < way / 10, "{} of {way}", far(&turned, &half));
        let back = at(&mut d, 0.999);
        assert!(far(&back, &start) < way / 20, "{} of {way}", far(&back, &start));
        // Clicking like mad ends where the last click leads.
        for tab in [HISTORY_TAB, BATTERY_TAB, HISTORY_TAB, BATTERY_TAB, HISTORY_TAB] {
            d.set_tab(tab);
            render(&mut d);
            at(&mut d, 0.2);
        }
        let last = at(&mut d, 0.999);
        let wanted = base(&mut d);
        assert!(far(&last, &wanted) < way / 20);
    }

    #[test]
    fn the_panel_grows_and_shrinks_at_its_lower_edge() {
        let mut d = dash();
        d.set_tab(HISTORY_TAB);
        d.motion.fade = None;
        render(&mut d);
        d.motion.fade = None;
        let closed = d.panel;
        let chart = RECT { bottom: d.hits.rect_of(ID_SESSIONS).unwrap().top - 8, ..closed };
        d.toggle_sessions(false);
        render(&mut d);
        let open = d.panel;
        assert!(open.bottom > closed.bottom && open.top == closed.top);
        let fade = d.motion.fade.as_ref().unwrap();
        assert_eq!((fade.plan.ms, fade.plan.edge, fade.plan.shifts), (HEIGHT_MS, Some((closed.bottom, open.bottom)), false));
        let wanted = base(&mut d);
        let stroke = |px: &[u32]| {
            // The frame's lowest line, far from the corners.
            let x = (closed.left + closed.right) / 2;
            let panel = px[(closed.top as usize + 5) * W as usize + x as usize] & 0xFF_FFFF;
            (closed.top + 5..H).rev().find(|y| px[(y * W + x) as usize] & 0xFF_FFFF == panel).unwrap() + 2
        };
        let mut edges = Vec::new();
        for part in [0.0, 0.1, 0.3, 0.6, 0.999] {
            let px = at(&mut d, part);
            edges.push(stroke(&px));
            // The chart above it stays as it is.
            for y in chart.top..chart.bottom {
                let row = (y * W + chart.left) as usize..(y * W + chart.right) as usize;
                assert!(px[row.clone()] == wanted[row], "row {y} at {part}");
            }
        }
        assert!(edges.windows(2).all(|pair| pair[0] < pair[1]), "{edges:?}");
        assert!((edges[0] - closed.bottom).abs() <= 2 && (edges[4] - open.bottom).abs() <= 2, "{edges:?} {closed:?} {open:?}");
        // Closed again on the way: the edge turns round where it is.
        at(&mut d, 0.3);
        d.toggle_sessions(false);
        render(&mut d);
        let (from, to) = d.motion.fade.as_ref().unwrap().plan.edge.unwrap();
        assert!(from > closed.bottom && from < open.bottom && to == closed.bottom, "{from} {to}");
    }

    #[test]
    fn what_is_moved_by_hand_is_where_the_hand_is() {
        let mut d = dash();
        // Scrolling.
        d.panel_scroll_max = 400;
        d.set_tab(BATTERY_TAB);
        d.toggle_method();
        render(&mut d);
        d.motion.fade = None;
        d.panel_scroll = (d.panel_scroll - 40).max(0);
        d.invalidate();
        render(&mut d);
        assert!(d.motion.fade.is_none(), "the wheel is not smoothed");
        // A slider that is held.
        d.toggle_settings();
        render(&mut d);
        d.motion.fade = None;
        let r = d.hits.rect_of(ID_PREFS_SCALE).unwrap();
        assert!(d.start_scale(r.left + 30, (r.top + r.bottom) / 2));
        for x in [40, 60, 90] {
            d.move_scale(r.left + x);
            render(&mut d);
            assert!(d.motion.fade.is_none());
        }
    }

    #[test]
    fn lists_and_settings_have_their_own_times() {
        let mut d = dash();
        let mut plan_of = |change: fn(&mut Dash)| {
            change(&mut d);
            render(&mut d);
            d.motion.fade.take().map(|fade| fade.plan).unwrap()
        };
        let open = plan_of(|d| d.toggle_settings());
        assert!(open.ms == 165.0 && open.popup.is_some_and(|popup| popup.opening && popup.shift == 5.0));
        let list = plan_of(|d| d.settings_click(ID_PREFS_THEME));
        assert!(list.ms == 135.0 && list.popup.is_some_and(|popup| popup.opening && popup.from == 0.2));
        let closed = plan_of(|d| {
            d.close_choice();
        });
        assert!(closed.ms == 95.0 && closed.popup.is_some_and(|popup| !popup.opening));
        let gone = plan_of(|d| d.toggle_settings());
        assert!(gone.ms == 115.0 && gone.popup.is_some_and(|popup| !popup.opening));
        let tab = plan_of(|d| d.set_tab(HISTORY_TAB));
        assert!(tab.ms == 180.0 && tab.shifts && tab.popup.is_none());
        let period = plan_of(|d| d.choose_period(3));
        assert!(period.ms == 180.0 && !period.shifts, "the lines change in the same place");
        let hover = plan_of(|d| {
            d.hover = Some(ID_SETTINGS);
            d.invalidate();
        });
        assert!((120.0..=190.0).contains(&hover.ms));
    }

    #[test]
    fn a_switch_moves_its_knob() {
        let mut d = dash();
        d.toggle_settings();
        render(&mut d);
        d.motion.fade = None;
        // (The switch itself ends all movement; here only its look.)
        let r = d.hits.rect_of(KNOB + Knob::Animations as u32).unwrap();
        let mut b = Buffer::new(W, H).unwrap();
        let t = d.theme;
        let light = |b: &mut Buffer, at: f32| {
            b.clear(t.panel);
            controls::switch_at(b, &t, r.left as f32, r.top as f32, 36.0, 21.0, at, false);
            let y = (r.top + r.bottom) / 2;
            let row: Vec<u32> = (r.left..r.right).map(|x| b.px()[(y * W + x) as usize] & 255).collect();
            row
        };
        let steps = [0.0, 0.25, 0.5, 0.75, 1.0].map(|at| light(&mut b, at));
        assert!(steps.windows(2).all(|pair| pair[0] != pair[1]));
        let mut usual = Buffer::new(W, H).unwrap();
        usual.clear(t.panel);
        controls::switch(&mut usual, &t, r.left as f32, r.top as f32, 36.0, 21.0, true, false);
        let y = (r.top + r.bottom) / 2;
        assert!((r.left..r.right).enumerate().all(|(i, x)| usual.px()[(y * W + x) as usize] & 255 == steps[4][i]));
    }

    #[test]
    fn without_animations_nothing_moves_and_they_stop_on_the_way() {
        let mut d = dash();
        d.set_tab(HISTORY_TAB);
        render(&mut d);
        assert!(d.fading());
        d.toggle_settings();
        render(&mut d);
        d.settings_click(ID_PREFS_ANIMATIONS);
        std::thread::sleep(std::time::Duration::from_millis(3));
        assert!(!d.look.animations && !d.animating());
        for tab in [BATTERY_TAB, HISTORY_TAB] {
            d.set_tab(tab);
            render(&mut d);
            assert!(d.motion.fade.is_none() && !d.animating());
        }
        d.settings_click(ID_PREFS_ANIMATIONS);
        render(&mut d);
        d.toggle_settings();
        d.set_tab(BATTERY_TAB);
        render(&mut d);
        assert!(d.fading(), "and on again");
    }

    /// What a step costs, beside a painting.
    /// `cargo test --release --lib -- --ignored cost_of_a_step --nocapture`
    #[test]
    #[ignore = "measures"]
    fn cost_of_a_step() {
        let mut d = dash();
        let time = |what: &str, n: u32, run: &mut dyn FnMut()| {
            let start = Instant::now();
            for _ in 0..n {
                run();
            }
            println!("{what}: {:.2} ms", start.elapsed().as_secs_f64() * 1000.0 / f64::from(n));
        };
        let mut b = Buffer::new(W, H).unwrap();
        time("painting", 20, &mut || d.paint(&mut b, W, H));
        for (what, change) in [("pointed at", (|d| { d.hover = Some(ID_SETTINGS); d.invalidate() }) as fn(&mut Dash)), ("section", |d| d.set_tab(HISTORY_TAB)), ("theme", |d| { d.theme = Theme::pearl(); d.invalidate() })] {
            change(&mut d);
            time(&format!("{what}, painting and beginning"), 1, &mut || render(&mut d));
            println!("  {:?}", d.motion.fade.as_ref().map(|fade| fade.area));
            time(&format!("{what}, a step"), 50, &mut || {
                d.compose();
                d.motion.shown.as_mut().unwrap().px();
            });
        }
    }

    #[test]
    fn a_pressed_button_steps_back_without_a_box_around_it() {
        let mut b = Buffer::new(100, 60).unwrap();
        let (ground, button) = (crate::ui::rgb(20, 22, 26), crate::ui::rgb(220, 210, 200));
        b.clear(ground);
        b.rrect(10.0, 10.0, 80.0, 40.0, 9.0, button, 1.0);
        let before = b.px().to_vec();
        b.step_back(rect(10, 10, 80, 40), 0.2);
        let after = b.px().to_vec();
        let of = |px: &[u32], x: usize, y: usize| px[y * 100 + x] & 0xFF_FFFF;
        assert_eq!((of(&after, 10, 10), of(&after, 5, 30)), (of(&before, 10, 10), of(&before, 5, 30)), "the corner and the surroundings stay");
        assert!((of(&after, 50, 30) & 255) < (of(&before, 50, 30) & 255));
    }
}
