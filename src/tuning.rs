//! Extra controls on the selected device. A reply belongs to exactly one open page.
//! Dropping that page drops its receiver, so stale replies cannot update a new device.
use super::*;
use crate::drivers::{aula::g75, openmouse::bytech::advanced as s9};
use std::sync::mpsc::{self, Receiver, TryRecvError};

pub(super) const TIMER: usize = 8;
pub(super) const ACTIONS: std::ops::RangeInclusive<u32> = 82..=89;
pub(super) const MODES: std::ops::RangeInclusive<u32> = 21..=24;
const LIST: u32 = 82;
const FIRST: u32 = 83;
const SECOND: u32 = 84;
const THIRD: u32 = 85;
const RATE: u32 = 86;
const RETRY: u32 = 89;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Profile {
    Mouse,
    Keyboard,
}

#[derive(Clone, Copy)]
enum Snapshot {
    Mouse(s9::Settings),
    Keyboard(g75::Settings),
}

enum Request {
    Mouse(Option<s9::Edit>),
    Keyboard(Option<g75::Edit>),
}

impl Request {
    fn run(self) -> Option<Snapshot> {
        match self {
            Self::Mouse(e) => s9::configure(e).map(Snapshot::Mouse),
            Self::Keyboard(e) => g75::configure(e).map(Snapshot::Keyboard),
        }
    }
}

#[derive(Default)]
pub(super) struct Panel {
    identity: Option<(String, Profile)>,
    pending: Option<Receiver<Option<Snapshot>>>,
    confirmed: Option<Snapshot>,
    failed: bool,
}

fn label(p: Profile, v: u8) -> String {
    match p {
        Profile::Mouse => format!("{v} {}", tr("ms")),
        Profile::Keyboard if v == 0 => tr("Never"),
        Profile::Keyboard => auto_sleep_label(u16::from(v) * 30),
    }
}

impl Dash {
    fn tuning_profile(&self) -> Option<Profile> {
        let s = &self.status;
        if !s.has_live_state() {
            return None;
        }
        if self.mouse_tab_active() && s.kind == DeviceKind::Mouse && s.hw == Some(s9::HW) && s.mouse.as_ref().is_some_and(|c| c.family == "bytech") {
            Some(Profile::Mouse)
        } else if self.keyboard_tab_active() && g75::supported(s) {
            Some(Profile::Keyboard)
        } else {
            None
        }
    }

    pub(super) fn sync_tuning(&mut self, refresh: bool) {
        let profile = self.tuning_profile();
        let identity = profile.map(|p| (self.status.key.clone(), p));
        let changed = self.tuning.identity != identity;
        if changed {
            if self.tuning.pending.is_some() {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER);
                }
            }
            if self.choice.as_ref().is_some_and(|c| c.chosen == choices::Chosen::Tuning) {
                self.close_choice();
            }
            self.tuning = Panel { identity, ..Default::default() };
        }
        if (changed || refresh) && self.tuning.pending.is_none() {
            match profile {
                Some(Profile::Mouse) => self.request_tuning(Request::Mouse(None)),
                Some(Profile::Keyboard) => self.request_tuning(Request::Keyboard(None)),
                None => (),
            }
        }
    }

    fn request_tuning(&mut self, req: Request) {
        if self.hwnd.0.is_null() || self.tuning.pending.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.tuning.failed = false;
        if unsafe { SetTimer(Some(self.hwnd), TIMER, 60, None) } == 0 {
            self.tuning.failed = true;
        } else {
            self.tuning.pending = Some(rx);
            let _ = std::thread::Builder::new().name("device-settings".into()).spawn(move || {
                let _ = tx.send(req.run());
            });
        }
        self.invalidate();
    }

    pub(super) fn poll_tuning(&mut self) {
        let Some(rx) = &self.tuning.pending else { return };
        let answer = match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            result => result.ok().flatten(),
        };
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER);
        }
        self.tuning.pending = None;
        self.tuning.failed = answer.is_none();
        if answer.is_some() {
            self.tuning.confirmed = answer;
        }
        self.invalidate();
    }

    pub(super) fn choose_tuning(&mut self, i: usize) {
        if self.tuning.failed || self.tuning_profile().is_none() {
            return;
        }
        match self.tuning.confirmed {
            Some(Snapshot::Mouse(s)) if i <= 60 && i != usize::from(s.debounce) => self.request_tuning(Request::Mouse(Some(s9::Edit::Debounce(i as u8)))),
            Some(Snapshot::Keyboard(s)) if i <= 40 && i != usize::from(s.sleep) => self.request_tuning(Request::Keyboard(Some(g75::Edit::Sleep(i as u8)))),
            _ => (),
        }
    }

    pub(super) fn tuning_click(&mut self, id: u32) {
        let Some(profile) = self.tuning_profile() else { return };
        if self.tuning.pending.is_some() {
            return;
        }
        if id == RETRY {
            self.sync_tuning(true);
            return;
        }
        if self.tuning.failed {
            return;
        }
        let Some(snapshot) = self.tuning.confirmed else { return };
        if id == LIST {
            let (current, max) = match snapshot {
                Snapshot::Mouse(s) => (s.debounce, 60),
                Snapshot::Keyboard(s) => (s.sleep, 40),
            };
            let items = (0..=max).map(|v| (label(profile, v), None)).collect();
            self.open_choice(choices::Chosen::Tuning, LIST, items, Some(usize::from(current)));
            return;
        }
        let req = match snapshot {
            Snapshot::Mouse(s) => Request::Mouse(Some(match id {
                id if MODES.contains(&id) => {
                    let mode = s9::WorkMode::ALL[(id - MODES.start()) as usize];
                    if s.mode == mode {
                        return;
                    }
                    s9::Edit::Mode(mode)
                }
                FIRST => s9::Edit::Motion(!s.motion),
                SECOND => s9::Edit::Smoothing(!s.smoothing),
                THIRD => s9::Edit::Angle(!s.angle),
                _ => return,
            })),
            Snapshot::Keyboard(s) => Request::Keyboard(Some(match id {
                FIRST => g75::Edit::Latency(!s.latency),
                SECOND if s.win_lock.is_some() => g75::Edit::WinLock(s.win_lock == Some(false)),
                86..=88 => g75::Edit::Rate((id - RATE + 1) as u8),
                _ => return,
            })),
        };
        self.request_tuning(req);
    }

    fn work_modes(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32, enabled: bool) -> i32 {
        let t = self.theme;
        let width = w - 2 * pad;
        let label = self.fonts.get(self.px(13.0), 600, Face::Text);
        let icon = self.fonts.get(self.px(17.0), 400, Face::Icons);
        let title = tr("Work mode");
        let line = DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
        let heading = self.px(40.0);
        b.fill(pad, y, width, 1, t.stroke);
        b.text(&title, label, t.text, rect(pad, y, width, heading), DT_LEFT | line);
        let help_x = pad + b.measure(&title, label).cx + self.px(3.0);
        self.help_mark(b, help_x, y, heading, ID_HELP_MODE);
        let selected = match self.tuning.confirmed {
            Some(Snapshot::Mouse(m)) if !self.tuning.failed => Some(m.mode),
            _ => None,
        };
        let names = [tr("Normal"), tr("High Speed"), tr("Gaming"), tr("Berserk")];
        let glyphs = ["\u{E962}", "\u{E9D9}", "\u{E7FC}", "\u{E945}"];
        let gap = self.px(8.0);
        let card = self.px(69.0);
        let min = names.iter().map(|name| b.measure(name, label).cx).max().unwrap_or(0) + self.px(24.0);
        let cols = if width >= 4 * min + 3 * gap { 4 } else { 2 };
        for (i, (name, id)) in names.iter().zip(MODES).enumerate() {
            let at = |n: i32| pad + (width + gap) * n / cols;
            let col = i as i32 % cols;
            let x = at(col);
            let top = y + heading + (i as i32 / cols) * (card + gap);
            let cw = at(col + 1) - x - gap;
            let on = selected == Some(s9::WorkMode::ALL[i]);
            let live = enabled && selected.is_some();
            let fill = if on {
                gui::mix(t.card, t.accent, 0.14)
            } else if live && self.hover == Some(id) {
                t.button_hover
            } else {
                t.card
            };
            let ink = if on {
                t.accent
            } else if live {
                t.text
            } else {
                t.dim
            };
            b.card(x as f32, top as f32, cw as f32, card as f32, 10.0 * self.s, fill, if on { t.accent } else { t.stroke });
            let inner = x + self.px(11.0);
            let row = rect(inner, top + self.px(6.0), cw - 2 * self.px(11.0), self.px(26.0));
            b.text(glyphs[i], icon, ink, row, DT_LEFT | line);
            if on {
                b.text("\u{E73E}", icon, ink, row, DT_RIGHT | line);
            }
            b.text(name, label, ink, gui::offset(row, 0, self.px(28.0)), DT_LEFT | line);
            if live {
                self.hits.add(rect(x, top, cw, card), id);
            }
        }
        y + heading + (4 / cols) * (card + gap) + self.px(5.0)
    }

    pub(super) fn tuning_rows(&mut self, b: &mut Buffer, pad: i32, mut y: i32, w: i32) -> i32 {
        let Some(p) = self.tuning_profile() else { return y };
        let h = self.px(48.0);
        let right = w - pad;
        let t = self.theme;
        let font = self.fonts.get(self.px(13.0), 600, Face::Text);
        let flags = DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
        let enabled = self.tuning.pending.is_none() && !self.tuning.failed;
        if p == Profile::Mouse {
            y = self.work_modes(b, pad, y, w, enabled);
        }
        // Keep the four sensor rows in place during the initial read and on failure.
        // Never paint a guessed switch position if the device hasn't answered.
        if p == Profile::Mouse && (self.tuning.failed || self.tuning.confirmed.is_none()) {
            for (index, title) in [tr("Click debounce"), tr("Motion Sync"), tr("Smoothing"), tr("Angle snapping")].into_iter().enumerate() {
                b.fill(pad, y, right - pad, 1, t.stroke);
                let value = if index == 0 && !self.tuning.failed { tr("Loading...") } else { "—".into() };
                let rw = self.px(112.0);
                let label_w = (b.measure(&title, font).cx + 2).min(right - pad - rw - self.px(26.0));
                b.text(&title, font, t.dim, rect(pad, y, label_w, h), flags);
                self.help_mark(b, pad + label_w, y, h, ID_HELP_DELAY + index as u32);
                b.text(&value, font, t.dim, rect(right - rw, y, rw, h), DT_SINGLELINE | DT_VCENTER | DT_RIGHT);
                y += h;
            }
            if !self.tuning.failed {
                return y;
            }
        }
        if self.tuning.failed || self.tuning.confirmed.is_none() {
            let msg = if self.tuning.failed {
                if self.tuning.confirmed.is_some() {
                    tr("Change not confirmed. Refresh to check the device.")
                } else {
                    tr("Settings unavailable. Click Refresh to retry.")
                }
            } else {
                tr("Loading...")
            };
            let rw = self.px(112.0);
            b.fill(pad, y, right - pad, 1, t.stroke);
            b.text(&msg, font, if self.tuning.failed { t.red } else { t.dim }, rect(pad, y, right - pad - rw, h), flags);
            if self.tuning.failed {
                let r = rect(right - rw, y + self.px(8.0), rw, self.px(32.0));
                gui::button(b, &mut self.fonts, &t, self.s, r, &tr("Refresh"), false, if self.hover == Some(RETRY) { 1.0 } else { 0.0 }, true);
                self.hits.add(r, RETRY);
            }
            return y + h;
        }
        enum Control {
            List(u8),
            Toggle(u32, bool),
            Rate(u8),
        }
        let rows = match self.tuning.confirmed.unwrap() {
            Snapshot::Mouse(s) => vec![
                (tr("Click debounce"), Control::List(s.debounce)),
                (tr("Motion Sync"), Control::Toggle(FIRST, s.motion)),
                (tr("Smoothing"), Control::Toggle(SECOND, s.smoothing)),
                (tr("Angle snapping"), Control::Toggle(THIRD, s.angle)),
            ],
            Snapshot::Keyboard(s) => {
                let mut v = vec![(tr("Polling rate"), Control::Rate(s.rate)), (tr("Low latency"), Control::Toggle(FIRST, s.latency))];
                if let Some(lock) = s.win_lock {
                    v.push((tr("Lock Windows key"), Control::Toggle(SECOND, lock)));
                }
                v.push((tr("Auto sleep"), Control::List(s.sleep)));
                v
            }
        };
        for (index, (name, control)) in rows.into_iter().enumerate() {
            b.fill(pad, y, right - pad, 1, t.stroke);
            let left = match control {
                Control::Toggle(id, on) => {
                    let x = right - self.px(38.0);
                    controls::switch(b, &t, x as f32, (y + self.px(13.0)) as f32, 38.0 * self.s, 22.0 * self.s, on, enabled && self.hover == Some(id));
                    if enabled {
                        self.hits.add(rect(x - self.px(6.0), y, right - x + self.px(6.0), h), id);
                    }
                    x
                }
                Control::List(value) => {
                    let x = right - self.px(112.0);
                    let r = rect(x, y + self.px(8.0), right - x, self.px(32.0));
                    let open = self.choice.as_ref().is_some_and(|c| c.chosen == choices::Chosen::Tuning);
                    self.list_box(b, r, LIST, &label(p, value), open, enabled);
                    x
                }
                Control::Rate(value) => {
                    let labels = [250, 500, 1000].map(|hz| format!("{hz} Hz"));
                    let widths = self.segment_widths(b, &labels, 58.0);
                    let x = right - self.segment_row_width(&widths);
                    self.segment_row(b, (x, y), h, &widths, RATE, &labels, Some(usize::from(value - 1)), enabled);
                    x
                }
            };
            let mut room = left - pad - self.px(10.0);
            if p == Profile::Mouse {
                room = (b.measure(&name, font).cx + 2).min(room - self.px(24.0));
                self.help_mark(b, pad + room, y, h, ID_HELP_DELAY + index as u32);
            }
            b.text(&name, font, if enabled { t.text } else { t.dim }, rect(pad, y, room, h), flags);
            y += h;
        }
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::MouseCaps;

    fn mouse() -> DeviceStatus {
        DeviceStatus {
            key: "eweadn:1026".into(),
            kind: DeviceKind::Mouse,
            hw: Some(s9::HW),
            connected: true,
            mouse: Some(MouseCaps { family: "bytech".into(), ..Default::default() }),
            ..Default::default()
        }
    }

    #[test]
    fn controls_follow_connection_and_ignore_late_answers() {
        let mut d = Dash::new(HWND::default(), mouse(), String::new(), Theme::dark(), 1.0, 3);
        d.sync_tuning(false);
        let mut b = Buffer::new(480, 600).unwrap();
        let data = Snapshot::Mouse(s9::Settings { mode: s9::WorkMode::Normal, debounce: 4, motion: true, angle: false, smoothing: false });
        d.tuning.confirmed = Some(data);
        d.tuning_rows(&mut b, 20, 10, 480);
        for id in [FIRST, SECOND, THIRD, LIST] {
            assert!(d.hits.rect_of(id).is_some());
        }
        for id in MODES {
            assert!(d.hits.rect_of(id).is_some());
        }
        assert!(d.hits.rect_of(ID_HELP_MODE).is_some());
        if std::env::var_os("BATTERYHUB_PREVIEW_DEVICES").is_some() {
            let mut view = Buffer::new(720, 340).unwrap();
            view.clear(d.theme.panel);
            d.hits.clear();
            d.tuning_rows(&mut view, 24, 8, 720);
            let pixels = view.px().iter().flat_map(|p| p.to_le_bytes()).collect::<Vec<_>>();
            std::fs::write("target/work-mode-preview.bgra", pixels).unwrap();
        }
        d.tuning_click(LIST);
        assert!(d.choice.is_some());
        let (tx, rx) = mpsc::channel();
        d.tuning.pending = Some(rx);
        d.status.hw = Some((0x372e, 0x105e));
        d.sync_tuning(false);
        assert!(d.choice.is_none() && d.tuning.confirmed.is_none());
        assert!(tx.send(Some(data)).is_err());
        assert_eq!(d.tuning_rows(&mut b, 20, 10, 480), 10);
    }

    #[test]
    fn s9_failure_retains_all_rows_without_guessing_values() {
        let mut d = Dash::new(HWND::default(), mouse(), String::new(), Theme::dark(), 1.0, 3);
        d.sync_tuning(false);
        let mut b = Buffer::new(480, 600).unwrap();
        let initial = d.tuning_rows(&mut b, 20, 10, 480);
        assert!(d.hits.rect_of(FIRST).is_none());
        d.tuning.confirmed = Some(Snapshot::Mouse(s9::Settings { mode: s9::WorkMode::Normal, debounce: 4, motion: true, angle: false, smoothing: false }));
        assert_eq!(d.tuning_rows(&mut b, 20, 10, 480), initial);
        assert!(d.hits.rect_of(FIRST).is_some());
        d.hits.clear();
        d.tuning.failed = true;
        assert!(d.tuning_rows(&mut b, 20, 10, 480) > initial);
        assert!(d.hits.rect_of(RETRY).is_some() && d.hits.rect_of(FIRST).is_none());
        for id in MODES {
            assert!(d.hits.rect_of(id).is_none());
        }
    }

    #[test]
    fn keyboard_options_follow_win_mode_and_failed_read() {
        let k = DeviceStatus {
            key: "aula:41e4:2001".into(),
            name: "MCHOSE G75 PRO V2".into(),
            hw: Some(g75::HW),
            kind: DeviceKind::Keyboard,
            connected: true,
            ..Default::default()
        };
        let mut d = Dash::new(HWND::default(), k, String::new(), Theme::dark(), 1.0, 3);
        d.sync_device_settings(false);
        let mut b = Buffer::new(480, 600).unwrap();
        for win_lock in [Some(false), None] {
            d.hits.clear();
            d.tuning.confirmed = Some(Snapshot::Keyboard(g75::Settings { rate: 2, latency: false, win_lock, sleep: 5 }));
            d.keyboard_tab(&mut b, 20, 10, 480);
            assert!(d.hits.rect_of(RATE).is_some() && d.hits.rect_of(LIST).is_some());
            assert_eq!(d.hits.rect_of(SECOND).is_some(), win_lock.is_some());
        }
        d.hits.clear();
        d.tuning.failed = true;
        d.keyboard_tab(&mut b, 20, 10, 480);
        assert!(d.hits.rect_of(RETRY).is_some() && d.hits.rect_of(LIST).is_none());
    }

    #[test]
    fn six_stage_status_and_ipc() {
        let mut s = mouse();
        s.key = "mchose:1020".into();
        s.hw = Some((0x5253, 0x1020));
        s.mouse = Some(MouseCaps { family: "mchose".into(), dpi: Some((50, 42000, 50)), dpi_writable: true, dpi_stages_max: 6, ..Default::default() });
        s.dpi = Some(DpiState { active: 5, stages: (1..=6).map(|i| (i, 100 * u16::from(i))).collect() });
        let (status, _) = decode_status(&encode_live_status(&s, "A7 Ultra")).unwrap();
        assert_eq!(status.mouse, s.mouse);
        assert_eq!(status.dpi, s.dpi);
        let mut msg = vec![1, 0, 0, 0, 5, 1, 0, 0x20, 3];
        msg.extend_from_slice(s.key.as_bytes());
        assert!(decode_dpi_write_request(&msg).is_some());
        msg[4] = 6;
        assert!(decode_dpi_write_request(&msg).is_none());
        msg[5] = 0;
        msg[6] = 6;
        assert!(decode_dpi_write_request(&msg).is_some());
    }
}
