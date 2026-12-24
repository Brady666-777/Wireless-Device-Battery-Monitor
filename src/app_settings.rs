//! Appearance on the dashboard's settings page. It chooses dark or light
//! (or whatever Windows uses), a theme for each of them, the size of the window's contents and
//! whether it moves. Every choice shows at once, is kept, and reaches other open dashboards.
use super::*;
use crate::palettes;
use crate::settings::{Appearance, DashboardLook, SCALE_STEP, SCALES};

// The design's measures.
const HEIGHT: f32 = 292.0;
const PAD: f32 = 19.0;

/// Four-pointed star for "Animations".
const SPARKLE_ICON: [&[(f32, f32)]; 1] =
    [&[(12.0, 2.5), (14.2, 9.8), (21.5, 12.0), (14.2, 14.2), (12.0, 21.5), (9.8, 14.2), (2.5, 12.0), (9.8, 9.8), (12.0, 2.5)]];

/// The scale slider while it is held: its track (window px) and the scale it would set.
#[derive(Clone, Copy)]
pub(super) struct ScaleDrag {
    track: RECT,
    value: u32,
}

/// The scale at `x` on a slider, on the grid of the scales.
fn scale_at(track: RECT, x: i32) -> u32 {
    let (low, high) = (*SCALES.start(), *SCALES.end());
    let part = f64::from(x - track.left) / f64::from((track.right - track.left).max(1));
    let steps = (part.clamp(0.0, 1.0) * f64::from((high - low) / SCALE_STEP)).round() as u32;
    low + steps * SCALE_STEP
}

/// The window `r` at `ratio` times its size, within the screen's work area and otherwise where it is.
fn resized_window(r: RECT, ratio: f64, work: RECT) -> RECT {
    let size = |v: i32, most: i32| ((f64::from(v) * ratio).round() as i32).min(most);
    let (w, h) = (size(r.right - r.left, work.right - work.left), size(r.bottom - r.top, work.bottom - work.top));
    let left = r.left.min(work.right - w).max(work.left);
    let top = r.top.min(work.bottom - h).max(work.top);
    rect(left, top, w, h)
}

impl Dash {
    pub(super) fn toggle_settings(&mut self) {
        self.close_lab();
        self.settings_open = !self.settings_open;
        if !self.settings_open { self.prefs = Default::default(); }
        self.focus = Some(ID_SETTINGS);
        self.choice = None;
        self.scale_drag = None;
        self.close_dpi_edit();
        self.hits.clear();
        self.hover = None;
        self.invalidate();
    }

    /// Esc: closes the topmost of what is open over the window. False when nothing is.
    pub(super) fn close_topmost(&mut self) -> bool {
        if self.scale_drag.take().is_some() {
            self.invalidate();
            return true;
        }
        if self.close_choice() {
            return true;
        }
        if self.settings_open {
            if self.preference_back() { return true; }
            self.toggle_settings();
            return true;
        }
        if self.addons_open && self.preference_back() {
            return true;
        }
        self.cancel_key()
    }

    /// A click on one of the panel's controls, or beside it.
    pub(super) fn settings_click(&mut self, id: u32) {
        match id {
            lab::OPEN..=lab::LAST => self.lab_click(id),
            ID_SETTINGS => self.open_preferences(HWND::default(), 0),
            ID_PREFS_CLOSE => self.toggle_settings(),
            preferences::NAV..ID_CHOICE_SHIELD => self.preference_click(id),
            ID_PREFS_SYSTEM => self.change_look(|look| look.appearance = Appearance::System),
            ID_PREFS_DARK => self.change_look(|look| look.appearance = Appearance::Dark),
            ID_PREFS_LIGHT => self.change_look(|look| look.appearance = Appearance::Light),
            ID_PREFS_ANIMATIONS => {
                self.change_look(|look| look.animations = !look.animations);
            }
            id if (ID_PREFS_TILE..ID_PREFS_TILE + palettes::PALETTES.len() as u32).contains(&id) => {
                let p = &palettes::PALETTES[(id - ID_PREFS_TILE) as usize];
                self.change_look(|look| {
                    look.appearance = if p.dark { Appearance::Dark } else { Appearance::Light };
                    if p.dark { look.dark = p.name } else { look.light = p.name }
                });
            }
            ID_PREFS_THEME => {
                let dark = self.theme.dark;
                let names: Vec<_> = palettes::of_mode(dark).map(|p| (p.name.to_string(), Some(gui::colour(p.hot)))).collect();
                let current = palettes::of_mode(dark).position(|p| p.name == self.theme.name);
                self.open_choice(choices::Chosen::Theme, ID_PREFS_THEME, names, current);
            }
            ID_CHOICE_SHIELD => {
                self.close_choice();
            }
            id if id >= ID_CHOICE => self.choose((id - ID_CHOICE) as usize),
            _ => {}
        }
    }

    /// Takes row `i` of the open list.
    pub(super) fn choose(&mut self, i: usize) {
        let Some(choice) = &self.choice else { return };
        match choice.chosen {
            choices::Chosen::LabSource => {
                self.close_choice();
                self.choose_lab_source(i);
            }
            choices::Chosen::Preference => self.choose_preference(i),
            choices::Chosen::Theme => {
                let dark = self.theme.dark;
                self.close_choice();
                if let Some(p) = palettes::of_mode(dark).nth(i) {
                    self.change_look(|look| if dark { look.dark = p.name } else { look.light = p.name });
                }
            }
            choices::Chosen::Setting(setting) => {
                self.close_choice();
                self.choose_setting(setting, i);
            }
            choices::Chosen::Tuning => {
                self.close_choice();
                self.choose_tuning(i);
            }
            choices::Chosen::Effect => {
                self.close_choice();
                self.choose_effect(i);
            }
        }
    }

    /// Changes the look, shows it and keeps it. (Tests have no window and keep nothing.)
    fn change_look(&mut self, change: impl FnOnce(&mut DashboardLook)) {
        let mut look = self.look.clone();
        change(&mut look);
        if look == self.look {
            return;
        }
        self.show_look(look);
        if !self.hwnd.0.is_null() {
            crate::settings::set_dashboard_look(SETTINGS_KEY, &self.look);
            for other in dashboards().into_iter().filter(|other| *other != self.hwnd) {
                let _ = unsafe { PostMessageW(Some(other), WM_DASH_LOOK, WPARAM(0), LPARAM(0)) };
            }
        }
    }

    /// Shows the window in `look`: chosen here, or in another dashboard.
    pub(super) fn show_look(&mut self, look: DashboardLook) {
        let scale = look.scale;
        let rescale = scale != self.look.scale;
        self.look = look;
        self.refresh_theme();
        if rescale {
            self.rescale(scale);
        }
        if !self.look.animations {
            // What is moving arrives at once.
            self.stop_motion();
        }
        self.invalidate();
    }

    /// Takes the theme for the look and for what Windows uses at the moment.
    pub(super) fn refresh_theme(&mut self) {
        let palette = self.look.palette(crate::ui::apps_are_light());
        if self.theme.name == palette.name {
            return;
        }
        self.close_dpi_edit();
        self.choice = None;
        self.theme = Theme::of(palette);
        if !self.hwnd.0.is_null() {
            gui::style_borderless(self.hwnd, &self.theme);
        }
        self.invalidate();
    }

    /// Another scale: everything is drawn anew at that size, and the window follows it. (Its new
    /// place is left in `move_to`: moving it sends messages that need this state.)
    fn rescale(&mut self, scale: u32) {
        let before = self.s;
        self.s = ui_scale(unsafe { GetDpiForWindow(self.hwnd) }, scale);
        self.fonts.clear();
        self.base = None;
        self.close_dpi_edit();
        let mut r = RECT::default();
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let known = unsafe {
            !self.hwnd.0.is_null()
                && GetWindowRect(self.hwnd, &mut r).is_ok()
                && GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool()
        };
        if known {
            let to = resized_window(r, f64::from(self.s / before), mi.rcWork);
            let w = to.right - to.left;
            self.strip.height = device_tiles::grid(self.devices.len(), w - 2 * Shell::side(w, self.s), self.s).view;
            self.move_to = Some(to);
        }
    }

    /// The arrow keys on the scale slider.
    pub(super) fn step_scale(&mut self, up: bool) {
        let scale = if up { self.look.scale + SCALE_STEP } else { self.look.scale - SCALE_STEP };
        if SCALES.contains(&scale) {
            self.change_look(|look| look.scale = scale);
        }
    }

    /// Starts moving the scale slider when (x, y) is on it.
    pub(super) fn start_scale(&mut self, x: i32, y: i32) -> bool {
        if self.hits.at(x, y) != Some(ID_PREFS_SCALE) {
            return false;
        }
        let Some(track) = self.hits.rect_of(ID_PREFS_SCALE) else { return false };
        // The hit area is wider than the track by the knob's half at each end.
        let half = self.px(8.0);
        let track = RECT { left: track.left + half, right: track.right - half, ..track };
        self.scale_drag = Some(ScaleDrag { track, value: scale_at(track, x) });
        self.invalidate();
        true
    }

    pub(super) fn move_scale(&mut self, x: i32) -> bool {
        let Some(drag) = &mut self.scale_drag else { return false };
        let value = scale_at(drag.track, x);
        if value != drag.value {
            drag.value = value;
            self.invalidate();
        }
        true
    }

    /// Lets the slider go: only now the window takes the new size, or it would slip away from
    /// under the pointer.
    pub(super) fn release_scale(&mut self, x: i32) -> bool {
        if !self.move_scale(x) {
            return false;
        }
        if let Some(drag) = self.scale_drag.take() {
            self.hits.clear();
            self.change_look(|look| look.scale = drag.value);
            self.invalidate();
        }
        true
    }

    /// The charts draw themselves in again, or are there at once without animations.
    pub(super) fn reveal_again(&mut self) {
        if self.look.animations {
            self.reveal = Tween::new(0.0);
            self.reveal.go(1.0, 450.0);
            self.start_anim();
        } else {
            self.reveal = Tween::new(1.0);
        }
    }

    pub(super) fn draw_appearance(&mut self, b: &mut Buffer, left_edge: i32, top: i32, width: i32) {
        let t = self.theme;
        let s = self.s;
        let px = |v: f32| (v * s).round() as i32;
        let r = rect(left_edge, top, width, px(HEIGHT));
        b.card(r.left as f32, top as f32, width as f32, px(HEIGHT) as f32, 13.0 * s, t.card, t.stroke);
        let line = DT_VCENTER | DT_SINGLELINE;
        let (left, right) = (r.left + px(PAD), r.right - px(PAD));
        let icons = self.fonts.get(px(15.0), 400, Face::Icons);
        let title = self.fonts.get(px(14.0), 600, Face::Text);
        let body = self.fonts.get(px(13.0), 600, Face::Text);
        let small = self.fonts.get(px(12.0), 600, Face::Text);
        b.text(&tr("App settings"), title, t.text, rect(left, top + px(12.0), right - left, px(32.0)), DT_LEFT | DT_END_ELLIPSIS | line);

        // Like Windows, dark, light.
        let modes = rect(left, r.top + px(59.0), right - left, px(43.0));
        b.rrect(modes.left as f32, modes.top as f32, (right - left) as f32, modes.bottom as f32 - modes.top as f32, 11.0 * s, t.deep, 1.0);
        let (edge, gap) = (px(4.0), px(3.0));
        let room = right - left - 2 * edge + gap;
        for (i, (id, name, icon, mode)) in [
            (ID_PREFS_SYSTEM, tr("System"), "\u{E7F4}", Appearance::System),
            (ID_PREFS_DARK, tr("Dark"), "\u{E708}", Appearance::Dark),
            (ID_PREFS_LIGHT, tr("Light"), "\u{E706}", Appearance::Light),
        ]
        .into_iter()
        .enumerate()
        {
            let at = |i: i32| left + edge + i * room / 3;
            let seg = RECT { left: at(i as i32), top: modes.top + edge, right: at(i as i32 + 1) - gap, bottom: modes.bottom - edge };
            let (sw, sh) = ((seg.right - seg.left) as f32, (seg.bottom - seg.top) as f32);
            let c = if self.look.appearance == mode {
                let fill = gui::mix(t.deep, t.accent, if t.dark { 0.15 } else { 0.1 });
                b.card(seg.left as f32, seg.top as f32, sw, sh, 7.0 * s, fill, gui::mix(fill, t.accent, 0.12));
                t.accent
            } else if self.hover == Some(id) {
                b.rrect(seg.left as f32, seg.top as f32, sw, sh, 7.0 * s, t.button, 1.0);
                t.text
            } else {
                t.dim
            };
            let (icon_w, text_w) = (px(15.0), b.measure(&name, small).cx + 2);
            let start = seg.left + ((seg.right - seg.left) - icon_w - px(7.0) - text_w) / 2;
            b.text(icon, icons, c, RECT { left: start, right: start + icon_w, ..seg }, DT_CENTER | line);
            b.text(&name, small, c, RECT { left: start + icon_w + px(7.0), right: seg.right, ..seg }, DT_LEFT | line);
            self.hits.add(seg, id);
        }

        // Theme, scale, animations: each on a line of its own.
        let row_h = px(53.0);
        let rows = [(115.0, tr("Theme"), Some("\u{E790}")), (168.0, tr("App scale"), Some("\u{E740}")), (221.0, tr("Animations"), None)];
        let mut tops = [0; 3];
        for (top_of, (offset, name, icon)) in tops.iter_mut().zip(&rows) {
            let y = r.top + px(*offset);
            *top_of = y;
            b.fill(left, y, right - left, 1, t.stroke);
            let mark = rect(left, y, px(16.0), row_h);
            match icon {
                Some(icon) => b.text(icon, icons, t.dim, mark, DT_CENTER | line),
                None => draw_outline(b, &SPARKLE_ICON, left as f32, (y + (row_h - px(16.0)) / 2) as f32, 16.0 * s, 1.75, t.dim),
            }
            b.text(name, body, t.text, rect(left + px(26.0), y, px(112.0), row_h), DT_LEFT | DT_END_ELLIPSIS | line);
        }

        // The theme's list button, with the theme's colour.
        let button = rect(right - px(152.0), tops[0] + (row_h - px(33.0)) / 2, px(152.0), px(33.0));
        let open = self.choice.as_ref().is_some_and(|choice| choice.chosen == choices::Chosen::Theme);
        let fill = if self.hover == Some(ID_PREFS_THEME) { t.button_hover } else { t.button };
        let outline = if open { gui::mix(fill, t.accent, 0.54) } else { fill };
        b.card(button.left as f32, button.top as f32, 152.0 * s, 33.0 * s, 9.0 * s, fill, outline);
        let cy = (button.top + button.bottom) as f32 / 2.0;
        b.circle(button.left as f32 + 18.5 * s, cy, 5.5 * s, t.hot, 1.0);
        let arrow = self.fonts.get(px(10.0), 400, Face::Icons);
        let name = RECT { left: button.left + px(32.0), right: button.right - px(28.0), ..button };
        b.text(t.name, self.fonts.get(px(13.0), 400, Face::Text), t.text, name, DT_LEFT | DT_END_ELLIPSIS | line);
        b.text(if open { "\u{E70E}" } else { "\u{E70D}" }, arrow, t.dim, RECT { left: button.right - px(28.0), right: button.right - px(8.0), ..button }, DT_CENTER | line);
        self.hits.add(button, ID_PREFS_THEME);

        // The scale: a slider and its value.
        let value = self.scale_drag.map_or(self.look.scale, |drag| drag.value);
        b.text(&format!("{value}%"), body, t.text, rect(right - px(46.0), tops[1], px(46.0), row_h), DT_RIGHT | line);
        let (from, to) = (right - px(152.0), right - px(52.0));
        let cy = tops[1] as f32 + row_h as f32 / 2.0;
        let part = (value - SCALES.start()) as f32 / (SCALES.end() - SCALES.start()) as f32;
        let knob = from as f32 + (to - from) as f32 * part;
        let held = self.scale_drag.is_some() || self.hover == Some(ID_PREFS_SCALE);
        controls::slider(b, &t, s, (from, to), cy, knob, held, true);
        self.hits.add(RECT { left: from - px(8.0), top: tops[1] + px(10.0), right: to + px(8.0), bottom: tops[1] + row_h - px(10.0) }, ID_PREFS_SCALE);

        // The switch of the animations.
        let switch = rect(right - px(36.0), tops[2] + (row_h - px(21.0)) / 2, px(36.0), px(21.0));
        controls::switch(b, &t, switch.left as f32, switch.top as f32, 36.0 * s, 21.0 * s, self.look.animations, false);
        self.knob(motion::Knob::Animations, switch, self.look.animations, false);
        self.hits.add(RECT { left: switch.left - px(6.0), top: switch.top - px(8.0), right: switch.right + px(4.0), bottom: switch.bottom + px(8.0) }, ID_PREFS_ANIMATIONS);

        // Every theme as a small picture of itself, dark ones first: one click takes it, with its mode.
        let gap = px(8.0);
        let (cols, th) = (7, px(42.0));
        let tw = (width - (cols - 1) * gap) / cols;
        let check = self.fonts.get(px(12.0), 400, Face::Icons);
        for (i, p) in palettes::PALETTES.iter().enumerate() {
            let tile = rect(left_edge + i as i32 % cols * (tw + gap), r.bottom + px(12.0) + i as i32 / cols * (th + gap), tw, th);
            let id = ID_PREFS_TILE + i as u32;
            let on = p.name == t.name;
            let c = gui::colour;
            let edge = if on { t.accent } else if self.hover == Some(id) { t.dim } else { t.stroke };
            let (x, y) = (tile.left as f32, tile.top as f32);
            b.card(x, y, tw as f32, th as f32, 10.0 * s, c(p.back), edge);
            b.rrect(x + 7.0 * s, y + 7.0 * s, tw as f32 - 14.0 * s, th as f32 - 14.0 * s, 6.0 * s, c(p.tile), 1.0);
            b.circle(x + 19.0 * s, y + th as f32 / 2.0, 6.0 * s, c(p.hot), 1.0);
            b.rrect(x + 31.0 * s, y + 15.0 * s, (tw as f32 - 46.0 * s).max(0.0), 4.0 * s, 2.0 * s, c(p.light), 0.9);
            b.rrect(x + 31.0 * s, y + 23.0 * s, (tw as f32 - 58.0 * s).max(0.0), 4.0 * s, 2.0 * s, c(p.muted), 0.8);
            if on {
                b.text("\u{E73E}", check, c(p.deep), rect(tile.left + px(12.0), tile.top, px(14.0), th), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            self.hits.add(tile, id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: i32 = 1024;
    const H: i32 = 779;

    fn panel() -> Dash {
        let mouse = DeviceStatus { key: "dev 0".into(), name: "Device".into(), kind: DeviceKind::Mouse, percent: 40, connected: true, ..Default::default() };
        let mut d = Dash::new(HWND::default(), mouse.clone(), String::new(), Theme::onyx(), 1.0, BATTERY_TAB);
        d.devices = (0..5).map(|i| (DeviceStatus { key: format!("dev {i}"), ..mouse.clone() }, String::new())).collect();
        d.look.appearance = Appearance::Dark; // whatever Windows uses where the tests run
        d
    }

    fn paint(d: &mut Dash) -> Buffer {
        let mut b = Buffer::new(W, H).unwrap();
        d.paint(&mut b, W, H);
        b
    }

    fn middle(d: &Dash, id: u32) -> POINT {
        let r = d.hits.rect_of(id).unwrap_or_else(|| panic!("no area {id}"));
        POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 }
    }

    /// Clicks what is on top in the middle of `id`.
    fn click(d: &mut Dash, id: u32) {
        paint(d);
        let p = middle(d, id);
        let top = d.hits.at(p.x, p.y).unwrap();
        d.settings_click(top);
        paint(d);
    }

    #[test]
    fn settings_replace_the_content_and_back_restores_the_original_device() {
        let mut d = panel();
        paint(&mut d);
        let before = d.hits.rect_of(ID_DEVICE).unwrap();
        let working = d.panel;
        click(&mut d, ID_SETTINGS);
        assert!(d.settings_open);
        assert!(d.hits.rect_of(ID_DEVICE).is_none());
        // All but the components' page, which their add-on opens.
        for i in 0..9 { assert_eq!(d.hits.rect_of(preferences::NAV + i).is_some(), i != 2); }
        for id in [ID_MINIMIZE, ID_CLOSE, ID_PREFS_CLOSE] {
            let p = middle(&d, id);
            assert_eq!(d.hits.at(p.x, p.y), Some(id));
        }
        click(&mut d, ID_PREFS_CLOSE);
        assert!(!d.settings_open);
        assert_eq!(d.hits.rect_of(ID_DEVICE), Some(before));
        assert_eq!(d.panel, working);
        assert_eq!(d.status.key, "dev 0");
    }

    fn appearance(d: &mut Dash) {
        click(d, ID_SETTINGS);
        click(d, preferences::NAV + preferences::APPEARANCE as u32);
    }

    #[test]
    fn escape_closes_the_list_before_the_page() {
        // Esc takes the list first, then the panel, and then it is the window's again.
        let mut d = panel();
        appearance(&mut d);
        click(&mut d, ID_PREFS_THEME);
        assert!(d.choice.is_some());
        assert!(d.close_topmost() && d.choice.is_none() && d.settings_open);
        assert!(d.close_topmost() && !d.settings_open);
        assert!(!d.close_topmost());
    }

    #[test]
    fn each_mode_lists_and_remembers_its_own_themes() {
        let mut d = panel();
        appearance(&mut d);
        let choose = |d: &mut Dash, name: &str| {
            click(d, ID_PREFS_THEME);
            let i = palettes::of_mode(d.theme.dark).position(|p| p.name == name).unwrap();
            // Bring the row into view the way the keyboard does.
            while d.choice.as_ref().unwrap().marked != i {
                let down = d.choice.as_ref().unwrap().marked < i;
                assert_eq!(d.choice_key(if down { VK_DOWN.0 } else { VK_UP.0 }), None);
            }
            paint(d);
            let p = middle(d, ID_CHOICE + i as u32);
            assert_eq!(d.hits.at(p.x, p.y), Some(ID_CHOICE + i as u32), "{name} is on view");
            assert_eq!(d.choice_key(VK_RETURN.0), Some(i));
            d.choose(i);
            paint(d);
            assert!(d.choice.is_none());
            assert_eq!(d.theme.name, name);
        };
        click(&mut d, ID_PREFS_LIGHT);
        assert_eq!((d.theme.name, d.theme.dark), ("Pearl", false));
        choose(&mut d, "Prism");
        click(&mut d, ID_PREFS_DARK);
        assert_eq!((d.theme.name, d.theme.dark), ("Onyx", true));
        choose(&mut d, "Black Vanilla");
        click(&mut d, ID_PREFS_LIGHT);
        assert_eq!(d.theme.name, "Prism");
        click(&mut d, ID_PREFS_DARK);
        assert_eq!(d.theme.name, "Black Vanilla");
        click(&mut d, ID_PREFS_SYSTEM);
        assert_eq!(d.theme.name, if crate::ui::apps_are_light() { "Prism" } else { "Black Vanilla" });
    }

    #[test]
    fn the_wheel_over_the_list_moves_only_the_list() {
        let mut d = panel();
        appearance(&mut d);
        click(&mut d, ID_PREFS_THEME);
        let visible = |d: &Dash| (0..13_u32).filter(|i| d.hits.rect_of(ID_CHOICE + i).is_some()).collect::<Vec<_>>();
        let first = visible(&d);
        assert!((6..=7).contains(&first.len()) && first.contains(&3), "Onyx, the current one, is on view: {first:?}");
        let p = middle(&d, ID_CHOICE + first[2]);
        let (panel_scroll, devices) = (d.panel_scroll, d.hits.rect_of(ID_DEVICE));
        d.wheel(p, -120 * 20);
        paint(&mut d);
        assert!(visible(&d).contains(&12) && !visible(&d).contains(&0));
        assert_eq!((d.panel_scroll, d.hits.rect_of(ID_DEVICE)), (panel_scroll, devices));
        // Beside the list the wheel does nothing while it is open.
        let before = visible(&d);
        d.wheel(POINT { x: W - 100, y: 100 }, -120);
        paint(&mut d);
        assert_eq!(visible(&d), before);
        // A click beside it closes the list, not the panel.
        d.settings_click(d.hits.at(W - 60, H / 2).unwrap());
        assert!(d.choice.is_none() && d.settings_open);
    }

    #[test]
    fn the_scale_moves_in_steps_and_counts_when_the_slider_is_let_go() {
        let track = rect(100, 0, 100, 10);
        assert_eq!([0, 100, 150, 200, 900].map(|x| scale_at(track, x)), [80, 80, 105, 125, 125]);
        assert!((100..=200).all(|x| scale_at(track, x) % SCALE_STEP == 0));
        let mut d = panel();
        appearance(&mut d);
        let r = d.hits.rect_of(ID_PREFS_SCALE).unwrap();
        let y = (r.top + r.bottom) / 2;
        assert!(d.start_scale(r.right - 2, y));
        assert!(d.move_scale(r.left + 2));
        assert_eq!(d.look.scale, 85, "not while it is held");
        // Esc takes it back.
        assert!(d.close_topmost() && d.settings_open);
        assert!(!d.release_scale(r.right));
        assert_eq!(d.look.scale, 85);
        assert!(d.start_scale(r.right - 2, y) && d.release_scale(r.right - 2));
        assert_eq!(d.look.scale, 125);
        assert!((d.s - 1.25).abs() < 1e-4);
        assert!(!d.start_scale(5, 5));
    }

    #[test]
    fn the_window_follows_the_scale_within_the_screen() {
        let work = RECT { left: 0, top: 0, right: 1920, bottom: 1032 };
        let r = rect(200, 100, 870, 717);
        let larger = resized_window(r, 100.0 / 85.0, work);
        assert_eq!((larger.left, larger.top, larger.right - larger.left, larger.bottom - larger.top), (200, 100, 1024, 844));
        assert_eq!(resized_window(larger, 0.85, work), rect(200, 100, 870, 717));
        // At the edge it moves inwards; larger than the screen it never gets.
        let corner = resized_window(rect(1100, 400, 800, 600), 1.25, work);
        assert_eq!((corner.right, corner.bottom), (1920, 1032));
        let huge = resized_window(rect(100, 100, 1280, 1000), 1.5, work);
        assert_eq!((huge.right - huge.left, huge.bottom - huge.top), (1920, 1032));
    }

    #[test]
    fn switched_off_animations_arrive_at_once_and_can_be_switched_on_again() {
        let mut d = panel();
        d.reveal_again();
        assert!(d.animating());
        d.settings_click(ID_PREFS_ANIMATIONS);
        assert!(!d.look.animations && d.reveal.value() == 1.0);
        d.reveal_again();
        assert_eq!(d.reveal.value(), 1.0);
        d.settings_click(ID_PREFS_ANIMATIONS);
        assert!(d.look.animations);
        d.reveal_again();
        assert!(d.reveal.value() < 1.0);
    }

    #[test]
    fn the_panel_fits_every_language() {
        for s in [0.8_f32, 0.85, 1.0, 1.25, 1.875] {
            let px = |v: f32| (v * s).round() as i32;
            let mut b = Buffer::new(8, 8).unwrap();
            let mut fonts = Fonts::default();
            let (title, body, small) = (fonts.get(px(14.0), 600, Face::Text), fonts.get(px(13.0), 600, Face::Text), fonts.get(px(12.0), 600, Face::Text));
            for (code, source) in crate::i18n::BUILT_IN {
                let t = crate::i18n::parse(source).texts;
                let mut fits = |text: &str, font, width: f32| {
                    let needs = b.measure(text, font).cx;
                    assert!(needs <= px(width), "{code} at {s}: {text:?} needs {needs} of {}", px(width));
                };
                fits(&t["App settings"], title, 262.0);
                for name in ["System", "Dark", "Light"] {
                    fits(&t[name], small, 68.0);
                }
                for name in ["Theme", "App scale", "Animations"] {
                    fits(&t[name], body, 112.0);
                }
            }
        }
    }

    #[test]
    fn every_theme_paints_the_whole_window_in_its_colours() {
        for p in &palettes::PALETTES {
            let mut d = panel();
            d.theme = Theme::of(p);
            d.look.appearance = if p.dark { Appearance::Dark } else { Appearance::Light };
            d.settings_open = true;
            d.prefs.page = preferences::APPEARANCE;
            let mut b = paint(&mut d);
            let at = |b: &mut Buffer, x: i32, y: i32| b.px()[(y * W + x) as usize] & 0xFF_FFFF;
            assert_eq!(at(&mut b, d.panel.right - 10, (d.panel.top + d.panel.bottom) / 2), p.surf, "{}: panel", p.name);
            let body = d.hits.rect_of(ID_PREFS_BODY).unwrap();
            assert_eq!(at(&mut b, body.left + 8, body.bottom - 30), p.surf, "{}: settings", p.name);
            // The shown device's colour is the accent.
            assert_eq!(d.theme.accent, d.theme.tint(0));
        }
    }
}
