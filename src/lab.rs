//! Tests share the dashboard's page shell. Input lives only while the page is in focus.
use super::*;
use std::time::Instant;
#[path = "lab/mouse.rs"]
mod mouse;
#[path = "lab/pad.rs"]
mod pad;
#[path = "lab/rate.rs"]
mod rate;
#[path = "lab/view.rs"]
mod view;

#[path = "lab/timing.rs"]
pub(super) mod timing;

pub(super) const TIMER: usize = 9;
pub(super) const OPEN: u32 = 11_200;
const KEY: u32 = OPEN + 1;
const MOUSE: u32 = OPEN + 2;
const PAD: u32 = OPEN + 3;
const CLEAR: u32 = OPEN + 4;
const SOURCE: u32 = OPEN + 5;
const LESS: u32 = OPEN + 6;
const MORE: u32 = OPEN + 7;
const START: u32 = OPEN + 8;
const VIBRATE: u32 = OPEN + 9;
const PATH_TOGGLE: u32 = OPEN + 10;
pub(super) const LAST: u32 = PATH_TOGGLE;

pub(super) struct Lab {
    page: u32,
    active: bool,
    pub(super) keys: keyboard::Tester,
    mouse: mouse::Mouse,
    pad: pad::Pad,
}
impl Default for Lab {
    fn default() -> Self {
        Self { page: KEY, active: false, keys: Default::default(), mouse: Default::default(), pad: Default::default() }
    }
}
impl Lab {
    fn stop(&mut self, hwnd: HWND) {
        if !hwnd.0.is_null() {
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER);
            }
        }
        self.mouse.stop();
        self.pad.stop();
        self.keys.release();
        self.active = false;
    }
    fn start(&mut self, hwnd: HWND) {
        self.active = true;
        if hwnd.0.is_null() || self.page == KEY {
            return;
        }
        let period = if self.page == PAD { 16 } else { 32 };
        if unsafe { SetTimer(Some(hwnd), TIMER, period, None) } == 0 {
            self.active = false;
            return;
        }
        if self.page == MOUSE {
            self.mouse.start(hwnd);
        }
        if self.page == PAD {
            self.pad.tick(Instant::now());
        }
    }
    fn pad_labels(&self) -> (Vec<String>, Option<usize>) {
        (
            self.pad.slots.iter().map(|i| format!("{} {} · XInput", tr("Gamepad"), i + 1)).collect(),
            self.pad.slots.iter().position(|v| Some(*v) == self.pad.slot),
        )
    }
}

impl Dash {
    pub(super) fn close_lab(&mut self) {
        if let Some(mut page) = self.lab.take() {
            page.stop(self.hwnd);
            self.choice = None;
            self.hits.clear();
        }
    }
    pub(super) fn lab_focus(&mut self, active: bool) {
        let Some(lab) = self.lab.as_mut() else { return };
        if lab.active == active {
            return;
        }
        if active {
            lab.start(self.hwnd);
        } else {
            lab.stop(self.hwnd);
        }
        self.invalidate();
    }
    pub(super) fn lab_keys_active(&self) -> bool {
        self.lab.as_ref().is_some_and(|p| p.page == KEY && p.active) && self.choice.is_none()
    }
    pub(super) fn lab_key(&mut self, _key: u16, lp: LPARAM) -> bool {
        if self.lab_keys_active() {
            return self.key_test(lp, true);
        }
        false
    }
    pub(super) fn lab_input(&mut self, lp: LPARAM) {
        let Some(lab) = self.lab.as_mut().filter(|l| l.active && l.page == MOUSE) else { return };
        if self.choice.is_some() {
            return;
        }
        let hit = self.mouse.and_then(|m| self.hits.at(m.x, m.y));
        lab.mouse.input(lp, hit.is_none() || hit == Some(ID_PREFS_BODY));
    }
    pub(super) fn lab_devices_changed(&mut self) {
        if let Some(l) = self.lab.as_mut().filter(|l| l.page == MOUSE && l.active) {
            l.mouse.refresh();
            self.invalidate();
        }
    }
    pub(super) fn lab_tick(&mut self) {
        let Some(lab) = self.lab.as_mut().filter(|l| l.active) else { return };
        let now = Instant::now();
        let redraw = match lab.page {
            PAD => {
                let old = self.choice.is_some().then(|| lab.pad.slots.clone());
                let changed = lab.pad.tick(now);
                if old.is_some_and(|v| v != lab.pad.slots) {
                    self.close_choice();
                }
                changed
            }
            MOUSE => lab.mouse.stats.tick(now),
            _ => false,
        };
        if redraw {
            self.invalidate();
            self.motion.soft = false;
        }
    }
    pub(super) fn choose_lab_source(&mut self, i: usize) {
        let Some(l) = self.lab.as_mut() else { return };
        if l.page == PAD
            && let Some(&slot) = l.pad.slots.get(i)
        {
            l.pad.select(slot);
            self.invalidate();
        }
    }
    pub(super) fn lab_click(&mut self, id: u32) {
        if id == OPEN && !self.settings_open {
            self.toggle_settings();
            let mut page = Box::<Lab>::default();
            page.start(self.hwnd);
            self.lab = Some(page);
            self.focus = Some(KEY);
            return;
        }
        let Some(l) = self.lab.as_mut() else { return };
        match id {
            KEY..=PAD if l.page != id => {
                l.stop(self.hwnd);
                l.page = id;
                l.start(self.hwnd);
                self.choice = None;
                self.focus = Some(id);
            }
            CLEAR => match l.page {
                KEY => l.keys = Default::default(),
                MOUSE => l.mouse.stats = Default::default(),
                PAD => {
                    if let Some(i) = l.pad.slot {
                        l.pad.select(i);
                    }
                }
                _ => (),
            },
            SOURCE if l.page == PAD => {
                let (labels, i) = l.pad_labels();
                self.open_choice(choices::Chosen::LabSource, SOURCE, labels.into_iter().map(|s| (s, None)).collect(), i);
                return;
            }
            LESS | MORE => {
                let inc = if id == LESS { -1 } else { 1 };
                if l.page == PAD {
                    l.pad.zone = l.pad.zone.saturating_add_signed(inc).clamp(0, 50);
                }
            }
            START if l.active && l.page == MOUSE && l.mouse.registered => l.mouse.stats.rate.toggle(),
            PATH_TOGGLE if l.active && l.page == MOUSE && l.mouse.registered => l.mouse.stats.toggle_path(),
            START if l.active && l.page == PAD => {
                if let Some(r) = &mut l.pad.reading {
                    r.drift = None;
                    r.measuring = Some(Instant::now());
                }
            }
            VIBRATE if l.active && l.page == PAD => l.pad.vibrate(),
            _ => return,
        }
        self.hover = None;
        self.hits.clear();
        self.invalidate();
    }

    pub(super) fn lab_button(&mut self, b: &mut Buffer, right: i32, y: i32, h: i32) -> i32 {
        let label = tr("Tests");
        let f = self.fonts.get(self.px(13.), 600, Face::Text);
        let icon = self.fonts.get(self.px(15.), 400, Face::Icons);
        let width = b.measure(&label, f).cx + self.px(46.);
        let x = right - width - self.px(16.);
        let t = self.theme;
        let over = self.hover == Some(OPEN);
        let ink = if over { t.accent } else { t.text };
        let r = rect(x, y, width, h);
        if over {
            b.rrect(x as f32, y as f32, width as f32, h as f32, 8. * self.s, t.button_hover, 1.);
        }
        let flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE;
        b.text("\u{E9D9}", icon, ink, rect(x + self.px(10.), y, self.px(20.), h), flags);
        b.text(&label, f, ink, RECT { left: x + self.px(33.), ..r }, flags);
        self.hits.add(r, OPEN);
        x
    }
    pub(super) fn draw_lab(&mut self, b: &mut Buffer, w: i32, h: i32) {
        let s = self.s;
        let px = |v: f32| (v * s).round() as i32;
        let t = self.theme;
        let top = px(Shell::DEVICES_TOP);
        let side = px(198.).min(w / 4);
        let x = side + px(26.);
        let width = w - x - px(26.);
        self.panel = rect(side, top, w - side, h - top);
        self.motion.settings = Some(rect(0, top, w, h - top));
        self.hits.add(rect(0, top, w, h - top), ID_PREFS_BODY);
        b.fill(0, top - 1, w, 1, t.stroke);
        b.fill(0, top, side, h - top, gui::mix(t.panel, t.bg, 0.48));
        b.fill(side, top, w - side, h - top, t.panel);
        b.fill(side, top, 1, h - top, t.stroke);
        let l = self.lab.as_ref().unwrap();
        let nav = [(KEY, tr("Keyboard"), "\u{E765}"), (MOUSE, tr("Mouse"), "\u{E962}"), (PAD, tr("Gamepad"), "\u{E7FC}")];
        let f = self.fonts.get(px(14.), 600, Face::Text);
        let ic = self.fonts.get(px(16.), 400, Face::Icons);
        let line = DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
        for (i, (id, name, glyph)) in nav.iter().enumerate() {
            let y = top + px(20.) + i as i32 * px(49.);
            let r = rect(px(12.), y, side - px(24.), px(43.));
            let sel = l.page == *id;
            if sel || self.hover == Some(*id) {
                b.rrect(
                    r.left as f32,
                    y as f32,
                    (r.right - r.left) as f32,
                    43. * s,
                    10. * s,
                    if sel { gui::mix(t.card, t.accent, 0.13) } else { t.button },
                    1.,
                );
            }
            let ink = if sel { t.accent } else { t.dim };
            b.text(glyph, ic, ink, RECT { left: px(25.), ..r }, line);
            b.text(name, f, ink, RECT { left: px(53.), ..r }, line);
            self.hits.add(r, *id);
        }
        let note = match l.page {
            KEY => tr("Press keys with this window in focus. Some system shortcuts may be intercepted by Windows."),
            MOUSE => tr("Clicks and scrolling count for all mice. Each movement test follows the first mouse you move after pressing Start."),
            _ => tr("Lightly shaded buttons have been tested. Drift and circle measurements use the values reported by XInput."),
        };
        let note_font = self.fonts.get(px(13.), 400, Face::Text);
        let note_y = top + px(194.);
        b.fill(px(23.), note_y, side - px(46.), 1, t.stroke);
        b.text(&note, note_font, t.dim, rect(px(23.), note_y + px(16.), side - px(46.), (h - note_y - px(30.)).max(1)), DT_LEFT | DT_WORDBREAK);
        let y = top + px(19.);
        let fh = self.fonts.get(px(21.), 600, Face::Text);
        let clear = rect(x + width - px(104.), y, px(104.), px(35.));
        let page = l.page;
        let title = &nav[(page - KEY) as usize].1;
        b.text(title, fh, t.text, rect(x, y, width - px(if page == PAD { 425. } else { 118. }), px(35.)), line);
        gui::button(b, &mut self.fonts, &t, s, clear, &tr("Clear"), false, if self.hover == Some(CLEAR) { 1. } else { 0. }, true);
        self.hits.add(clear, CLEAR);
        let area = rect(x, y + px(54.), width, (h - y - px(70.)).max(1));
        if page == KEY {
            let inset = px(18.);
            let height = px(32.) + px(keyboard::REPEAT_FOOTER) + 2 * inset + keys::tester_height(width, width - 2 * inset, s);
            b.card(x as f32, area.top as f32, width as f32, height as f32, 14. * s, t.card, t.stroke);
            self.test_diagram(b, x + inset, area.top + inset, width - 2 * inset, width);
            return;
        }
        if page == PAD {
            let (labels, index) = l.pad_labels();
            let text = index.and_then(|i| labels.get(i).cloned()).unwrap_or_else(|| tr("Disconnected"));
            self.list_box(b, rect(clear.left - px(310.), y, px(300.), px(35.)), SOURCE, &text, self.choice.is_some(), !labels.is_empty());
        }
        let lab = self.lab.as_ref().unwrap();
        let mut ui = view::View { b, t, s, fonts: &mut self.fonts, hits: &mut self.hits, hover: self.hover };
        if page == MOUSE {
            ui.mouse(area, &lab.mouse);
        } else {
            ui.pad(area, &lab.pad);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn panel() -> Dash {
        if let Ok(code) = std::env::var("BATTERYHUB_PREVIEW_LAB")
            && code != "1"
        {
            crate::i18n::set_language(&code);
        }
        Dash::new(HWND::default(), DeviceStatus::default(), String::new(), Theme::onyx(), 1., BATTERY_TAB)
    }
    fn preview(d: &mut Dash, name: &str) {
        let mut b = Buffer::new(1024, 720).unwrap();
        d.paint(&mut b, 1024, 720);
        if std::env::var_os("BATTERYHUB_PREVIEW_LAB").is_some() {
            let pixels = b.px().iter().flat_map(|p| p.to_le_bytes()).collect::<Vec<_>>();
            std::fs::write(format!("target/lab-{name}.bgra"), pixels).unwrap();
        }
    }
    #[test]
    fn from_header_without_devices_back_to_same_panel() {
        let mut d = panel();
        preview(&mut d, "header");
        let hit = d.hits.rect_of(OPEN).unwrap();
        assert!(hit.left >= d.drag.right);
        d.settings_click(OPEN);
        assert!(d.lab_keys_active());
        assert!(d.lab_key(65, LPARAM(30 << 16)));
        let tester = &mut d.lab.as_mut().unwrap().keys;
        let now = Instant::now();
        for (code, down, ms) in [
            (30, false, 100),
            (30, true, 108),
            (30, false, 160),
            (30, true, 166),
            (30, false, 188),
            (57, true, 240),
            (57, false, 340),
            (57, true, 343),
            (57, false, 380),
            (17, true, 420),
            (32, true, 480),
            (32, false, 530),
            (32, true, 610),
            (32, false, 655),
        ] {
            tester.event(code, down, false, Some(now + std::time::Duration::from_millis(ms)));
        }
        preview(&mut d, "keyboard");
        assert_eq!(keys::tests::tester_mark(&d, 4), keys::Mark::Repeated);
        assert_eq!(keys::tests::tester_mark(&d, 44), keys::Mark::Suspect);
        assert_eq!(keys::tests::tester_mark(&d, 7), keys::Mark::NormalGap);
        d.lab_focus(false);
        assert!(!d.lab_key(65, LPARAM(30 << 16)));
        d.lab_focus(true);
        d.settings_click(CLEAR);
        preview(&mut d, "keyboard-clear");
        assert_eq!(keys::tests::tester_mark(&d, 4), keys::Mark::Usual);
        d.settings_click(MOUSE);
        assert!(!d.lab_keys_active());
        assert!(!d.key_test(LPARAM(30 << 16), true));
        d.settings_click(ID_PREFS_CLOSE);
        assert!(d.lab.is_none() && !d.settings_open);
        assert_eq!(d.tab, BATTERY_TAB);
    }
    #[test]
    fn mouse_controls_have_no_picker_and_pad_keeps_its_picker() {
        let mut d = panel();
        d.settings_click(OPEN);
        d.settings_click(MOUSE);
        d.lab.as_mut().unwrap().mouse.registered = true;
        preview(&mut d, "idle");
        assert!(d.hits.rect_of(SOURCE).is_none());
        d.settings_click(SOURCE);
        assert!(d.choice.is_none());
        assert!(!d.lab_key(VK_SPACE.0, LPARAM(0)));
        assert!(d.hits.rect_of(PATH_TOGGLE).is_some());
        d.settings_click(PATH_TOGGLE);
        assert!(d.lab.as_ref().unwrap().mouse.stats.tracing);
        d.settings_click(START);
        let m = &mut d.lab.as_mut().unwrap().mouse;
        assert!(m.stats.rate.running);
        m.stats.rate.hz = 1777;
        m.stats.rate.estimate = Some(2000);
        m.stats.rate.timing = Some((0.56, 0.09));
        m.stats.rate.graph = (0..60).map(|i| if i < 8 { i * 210 } else { 1710 + (i * 37) % 138 }).collect();
        m.stats.path = (0..300).map(|i| (i, ((i as f32 / 30.).sin() * 45.) as i64)).collect();
        m.stats.pos = *m.stats.path.back().unwrap();
        let now = Instant::now();
        for (ms, flags) in [(0, 5), (93, 2), (101, 1), (112, 2), (471, 8), (474, 4), (510, 8)] {
            m.stats.button_edges(2, now + std::time::Duration::from_millis(ms), true, flags);
        }
        for _ in 0..12 {
            m.stats.packet(2, Instant::now(), (0, 0), 0x400, 120, true);
        }
        preview(&mut d, "mouse");
        assert!(d.hits.rect_of(START).is_some());
        d.settings_click(START);
        assert!(!d.lab.as_ref().unwrap().mouse.stats.rate.running);
        assert!(d.lab.as_ref().unwrap().mouse.stats.tracing);
        d.settings_click(START);
        d.settings_click(PATH_TOGGLE);
        assert!(!d.lab.as_ref().unwrap().mouse.stats.tracing && d.lab.as_ref().unwrap().mouse.stats.rate.running);
        d.lab.as_mut().unwrap().mouse.registered = false;
        d.settings_click(PAD);
        assert!(!d.lab.as_ref().unwrap().mouse.stats.rate.running);
        let p = &mut d.lab.as_mut().unwrap().pad;
        p.slots = vec![0];
        p.slot = Some(0);
        let mut r = pad::Reading { triggers: [140, 83], buttons: 0x1000, seen: 0x3212, drift: Some([0.01, 0.023]), ..Default::default() };
        r.sticks[0].x = 0.5;
        r.sticks[0].y = 0.55;
        r.sticks[0].edge.fill(0.98);
        p.reading = Some(r);
        preview(&mut d, "pad");
        assert!(d.hits.rect_of(VIBRATE).is_some());
        assert!(d.hits.rect_of(SOURCE).is_some());
        d.settings_click(LESS);
        assert_eq!(d.lab.as_ref().unwrap().pad.zone, 9);
        d.settings_click(CLEAR);
        assert!(d.lab.as_ref().unwrap().pad.reading.is_none());
        assert!(d.close_topmost() && d.lab.is_none());
    }
}
