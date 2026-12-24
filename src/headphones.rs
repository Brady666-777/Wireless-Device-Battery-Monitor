//! Headphone controls are opt-in. Only the selected tab may start a Bluetooth transaction, and it
//! goes through the program that owns the pair's channel (see sony_mdr::owner).
use super::*;
use crate::drivers::sony_mdr::control::{Control, index};
use crate::drivers::sony_mdr::noise::{Error, Mode};
use crate::drivers::sony_mdr::owner::{self, Reply, Request};
use crate::drivers::sony_mdr::timing::{Click, Source, now_us};

pub(super) const TIMER: usize = 3;
/// An answer that has not come by then is lost (the taskbar program was closed, for example).
const LOST_MS: u32 = 25_000;
const REFRESH: u32 = 71;
/// The modes in the order of the hover card's switch.
const OFF: u32 = 72;
const AMBIENT: u32 = 73;
const CANCEL: u32 = 74;
pub(super) const LEVEL: u32 = 75;
const VOICE: u32 = 76;
pub(super) const REPORT: u32 = 77;
pub(super) const ACTIONS: std::ops::RangeInclusive<u32> = REFRESH..=VOICE;

pub(super) fn supported(status: &DeviceStatus) -> bool {
    status.key.starts_with("bt:") && (status.sony || status.noise.is_some())
}

#[derive(Default)]
pub(super) struct Panel {
    control: Control,
    pub(super) copied: Option<(String, bool)>,
    /// When the mode on its way was clicked (timing::now_us), 0 for a reading.
    clicked_us: u64,
}

/// Sends the request `ticket` of the tab to the owner of the pair's channel. Never twice: an owner
/// that does not answer in time may still have carried it out.
pub(super) fn send_request(hwnd: HWND, ticket: u32) {
    let request = with(|d| {
        let (_, wanted) = d.sound.control.pending.filter(|p| p.0 == ticket)?;
        Some((d.sound.control.key.clone(), wanted, d.sound.clicked_us, d.status.percent < 0))
    });
    let Some((key, wanted, at_us, no_charge)) = request.flatten() else { return };
    if let Some(main) = taskbar_window() {
        let data = Request { ticket, wanted, at_us, key: &key }.encode();
        if request_taskbar(main, hwnd, COPY_SOUND, &data) != Some(COPY_SOUND_STARTED) {
            with(|d| d.finish_sound(ticket, Reply { result: Err(Error::Unavailable), caps: None }));
        }
        return;
    }
    // No taskbar program: this process owns the pair until one starts.
    owner::log_to(crate::drivers::sony_mdr::timing::path(EDITION));
    let window = hwnd.0 as usize;
    let post = move |msg: u32, w: usize, l: isize| unsafe {
        let _ = PostMessageW(Some(HWND(window as *mut c_void)), msg, WPARAM(w), LPARAM(l));
    };
    let click = wanted.map(|_| Click { source: Source::Tab, at_us, ipc_us: None });
    let pair = key.clone();
    owner::request(&key, wanted, click, move |reply| {
        post(WM_DASH_SOUND_DONE, ticket as usize, reply.pack() as isize);
        if no_charge && reply.result.is_ok() {
            std::thread::spawn(move || {
                if let Some((percent, charging)) = owner::charge(&pair) {
                    post(WM_DASH_SOUND_CHARGE, percent.max(0) as usize, charging as isize);
                }
            });
        }
    });
}

fn ambient_level(track: RECT, x: i32) -> u8 {
    let width = (track.right - track.left - 1).max(1);
    (((x - track.left).clamp(0, width) * 20 + width / 2) / width) as u8
}

impl Dash {
    pub(super) fn sound_tab_active(&self) -> bool {
        self.tab == 3 && supported(&self.status) && self.status.kind != DeviceKind::Mouse && self.status.dpi.is_none()
    }

    fn sound_live(&self) -> bool {
        self.status.connected && !self.status.asleep
    }

    fn sound_timer(&self, on: bool) {
        if self.hwnd.0.is_null() {
            return;
        }
        unsafe {
            if on {
                SetTimer(Some(self.hwnd), TIMER, LOST_MS, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER);
            }
        }
    }

    pub(super) fn sync_sound(&mut self, refresh: bool) {
        let active = self.sound_tab_active() && self.sound_live() && has_noise_control(&self.status);
        if !active || self.sound.control.key != self.status.key {
            if self.sound.control.pending.is_some() {
                self.sound_timer(false);
            }
            if !self.sound.control.key.is_empty() {
                self.sound.control.close(); // late answers no longer show
            }
        }
        if active && (refresh || self.sound.control.key.is_empty()) && !self.hwnd.0.is_null() {
            if self.sound.control.key.is_empty() {
                let key = self.status.key.clone();
                self.sound.control.open(&key);
            }
            self.begin_sound(None, 0);
        }
    }

    /// The window came to the front: the button or another app may have changed the mode.
    pub(super) fn sound_returned(&mut self) {
        if self.sound.control.ready() {
            self.begin_sound(None, 0);
        }
    }

    fn begin_sound(&mut self, wanted: Option<Mode>, at_us: u64) {
        if !self.sound_tab_active() || !self.sound_live() || self.sound.control.key != self.status.key || self.hwnd.0.is_null() {
            return;
        }
        let Some(ticket) = self.sound.control.request(wanted) else { return };
        self.sound.clicked_us = at_us;
        self.sound_timer(true);
        if unsafe { PostMessageW(Some(self.hwnd), WM_DASH_SOUND_SEND, WPARAM(ticket as usize), LPARAM(0)) }.is_err() {
            self.finish_sound(ticket, Reply { result: Err(Error::Unavailable), caps: None });
        }
        self.invalidate();
    }

    pub(super) fn finish_sound(&mut self, ticket: u32, reply: Reply) {
        let key = self.sound.control.key.clone();
        if !self.sound.control.finish(ticket, &key, reply.result) {
            return;
        }
        self.sound_timer(false);
        if let Some(caps) = reply.caps {
            self.status.noise = Some(caps);
        }
        if let Some((mode, at_us)) = self.sound.control.next() {
            self.begin_sound(Some(mode), at_us);
        }
        self.invalidate();
    }

    /// TIMER: no answer came. It is not asked for again by itself.
    pub(super) fn lose_sound(&mut self) {
        self.sound_timer(false);
        if let Some((ticket, _)) = self.sound.control.pending {
            self.finish_sound(ticket, Reply { result: Err(Error::Unavailable), caps: None });
        }
    }

    /// The pair `id` (KEY_PROP) is in another mode: the card, the button or another app changed it.
    pub(super) fn sound_seen(&mut self, id: usize, reply: Reply) {
        let key = self.sound.control.key.clone();
        if let Ok(reading) = reply.result
            && !key.is_empty()
            && crate::util::fnv1a(&key) as usize | 1 == id
            && self.sound.control.observe(&key, &reading)
        {
            self.invalidate();
        }
    }

    pub(super) fn sound_click(&mut self, id: u32, x: i32) {
        if id == REFRESH {
            self.begin_sound(None, 0);
            return;
        }
        if !has_noise_control(&self.status) || (id == CANCEL && self.status.noise.is_some_and(|c| c.segments() == 2)) {
            return;
        }
        let control = &self.sound.control;
        let wanted = match (id, control.current) {
            (OFF | AMBIENT | CANCEL, Some(_)) => control.mode_of((id - OFF) as usize),
            (LEVEL, Some(Mode::Ambient { voice, .. })) => {
                let Some(track) = self.hits.rect_of(LEVEL) else { return };
                Mode::Ambient { level: ambient_level(track, x), voice }
            }
            (VOICE, Some(Mode::Ambient { level, voice })) => Mode::Ambient { level, voice: !voice },
            _ => return,
        };
        if self.sound.control.ready() {
            if self.sound.control.current != Some(wanted) {
                self.begin_sound(Some(wanted), now_us());
            }
        } else if self.sound.control.waits() {
            self.sound.control.queue(wanted);
            self.invalidate();
        }
    }

    fn sound_button(&mut self, b: &mut Buffer, id: u32, r: RECT, label: &str, selected: bool, enabled: bool) {
        let hover = if enabled && self.hover == Some(id) { 1.0 } else { 0.0 };
        gui::button(b, &mut self.fonts, &self.theme, self.s, r, label, selected, hover, enabled || selected);
        if enabled {
            self.hits.add(r, id);
        }
    }

    pub(super) fn draw_sound(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32) {
        let t = self.theme;
        let title = self.fonts.get(self.px(17.0), 600, Face::Text);
        let body = self.fonts.get(self.px(14.0), 400, Face::Text);
        let flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
        let live = self.sound_live();
        let busy = self.sound.control.pending.is_some();
        let current = self.sound.control.current;
        // Clicks are taken while an answer is on its way: they wait for their turn.
        let ready = live && !self.sound.control.failed && current.is_some();
        let asked = self.sound.control.asked();
        let width = (w - 2 * pad).max(1);
        let gap = self.px(10.0);
        let inset = self.px(18.0);
        let x = pad + inset;
        let inner = (width - inset * 2).max(1);
        let radius = self.px(9.0) as f32;
        let height = self.px(38.0);
        let count = self.status.noise.map_or(0, |c| c.segments());
        let report_y = y + self.px(if count == 0 {
            16.0
        } else if matches!(current, Some(Mode::Ambient { .. })) {
            370.0
        } else {
            190.0
        });
        let label = tr("Copy Sony report");
        let button_w = (b.measure(&label, body).cx + self.px(44.0)).min(width);
        self.sound_button(b, REPORT, rect(pad, report_y, button_w, height), &label, false, true);
        if let Some((key, ok)) = &self.sound.copied
            && key == &self.status.key
        {
            let msg = if *ok { tr("Diagnostics copied.") } else { tr("Couldn't copy to the clipboard. Please try again.") };
            b.text(&msg, body, if *ok { t.text } else { t.orange }, rect(pad, report_y + height, width, height), flags);
        }
        if count == 0 {
            return;
        }
        let refresh = tr("Refresh");
        let rw = (b.measure(&refresh, body).cx + self.px(30.0)).min(inner / 2);
        b.card(pad as f32, y as f32, width as f32, self.px(128.0) as f32, radius, t.card, t.stroke);
        b.text(&tr("Noise control"), title, t.text, rect(x, y + self.px(14.0), inner - rw - gap, height), flags);
        self.sound_button(b, REFRESH, rect(x + inner - rw, y + self.px(16.0), rw, self.px(32.0)), &refresh, false, live && !busy);

        let active = current.map(index);
        let bw = (inner - (count as i32 - 1) * gap) / count as i32;
        for (i, (id, name)) in [(OFF, tr("Off")), (AMBIENT, tr("Ambient sound")), (CANCEL, tr("Noise cancelling"))].into_iter().take(count).enumerate() {
            let r = rect(x + i as i32 * (bw + gap), y + self.px(68.0), bw, height);
            if asked == Some(i) && active != Some(i) {
                // Clicked, and not confirmed yet: lit, but not selected.
                gui::button(b, &mut self.fonts, &self.theme, self.s, r, &name, false, 1.0, true);
                self.hits.add(r, id);
            } else {
                self.sound_button(b, id, r, &name, active == Some(i), ready && (active != Some(i) || busy));
            }
        }

        let mut top = y + self.px(142.0);
        if let Some(Mode::Ambient { level, voice }) = current {
            b.card(pad as f32, top as f32, width as f32, self.px(165.0) as f32, radius, t.card, t.stroke);
            let row = rect(x, top + self.px(12.0), inner, height);
            b.text(&tr("Ambient level"), title, t.text, row, flags);
            let track = rect(x, top + self.px(51.0), inner, self.px(34.0));
            let hover = self.mouse.filter(|_| ready && self.hover == Some(LEVEL)).map(|pt| ambient_level(track, pt.x));
            let value = hover.unwrap_or(level);
            b.text(&format!("{value} / 20"), title, t.accent, row, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            let h = self.px(7.0) as f32;
            let cy = (track.top + track.bottom) as f32 / 2.0;
            let span = (inner - 1) as f32;
            let filled = span * f32::from(level) / 20.0;
            b.rrect(x as f32, cy - h / 2.0, span, h, h / 2.0, t.track, 1.0);
            if level > 0 {
                b.rrect(x as f32, cy - h / 2.0, filled, h, h / 2.0, t.accent, 1.0);
            }
            let r = self.px(8.0) as f32;
            b.rrect(x as f32 + filled - r, cy - r, 2.0 * r, 2.0 * r, r, t.accent, 1.0);
            if let Some(at) = hover {
                let mid = x as f32 + span * f32::from(at) / 20.0;
                b.rrect(mid - h / 2.0, cy - h / 2.0, h, h, h / 2.0, t.text, 1.0);
            }
            if ready {
                self.hits.add(track, LEVEL);
            }
            b.fill(x, top + self.px(94.0), inner, 1, t.stroke);
            let row_y = top + self.px(110.0);
            let toggle = if voice { tr("On") } else { tr("Off") };
            let tw = (b.measure(&toggle, body).cx + self.px(38.0)).max(self.px(98.0));
            b.text(&tr("Focus on voice"), body, t.text, rect(x, row_y, inner - tw - gap, height), flags);
            self.sound_button(b, VOICE, rect(x + inner - tw, row_y, tw, height), &toggle, voice, ready);
            top += self.px(179.0);
        }
        let (label, color) = if !live || self.sound.control.error == Some(Error::Disconnected) {
            (tr("Disconnected"), t.dim)
        } else if busy && (current.is_none() || asked.is_some()) {
            (tr("Loading..."), t.dim)
        } else if let Some(err) = self.sound.control.error {
            let msg = if err == Error::Unconfirmed {
                tr("Change not confirmed. Refresh to check.")
            } else {
                tr("No response. Close Sony Sound Connect and refresh.")
            };
            (msg, t.orange)
        } else {
            return; // DrawTextW must not receive an empty slice with DT_END_ELLIPSIS.
        };
        b.text(&label, body, color, rect(pad, top, width, height), flags);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::sony_mdr::Version;
    use crate::drivers::sony_mdr::noise::{Caps, Reading};

    const KEY: &str = "bt:abc";
    const CAPS: Caps = Caps { version: Version::V2, kind: 0x17, write: true };

    fn sony(name: &str, noise: Option<Caps>) -> DeviceStatus {
        DeviceStatus { key: KEY.into(), kind: DeviceKind::Headset, name: name.into(), noise, ..Default::default() }
    }

    fn told(mode: Mode) -> Reply {
        let ambient = if let Mode::Ambient { level, voice } = mode { Some((level, voice)) } else { None };
        Reply { result: Ok(Reading { mode, ambient, confirmed: true }), caps: Some(CAPS) }
    }

    /// The tab of a pair in `mode`. Without a window nothing is sent anywhere.
    fn dash(mode: Mode) -> Dash {
        let mut d = Dash::new(HWND::default(), sony("Alias", Some(CAPS)), "WH-1000XM5".into(), Theme::dark(), 1.0, 3);
        d.sound.control.open(KEY);
        let ticket = d.sound.control.request(None).unwrap();
        d.finish_sound(ticket, told(mode));
        d
    }

    #[test]
    fn abilities_not_names_decide_who_gets_sound_controls() {
        for (status, has) in [
            (sony("ULT WEAR", None), false),
            (sony("ULT WEAR", Some(Caps { write: false, ..CAPS })), true),
            (sony("Alias", Some(CAPS)), true),
            (DeviceStatus { key: "usb:1".into(), ..sony("Alias", Some(CAPS)) }, false),
        ] {
            assert_eq!(has_section(&status, MOUSE_TAB as usize), has, "{status:?}");
            // The abilities reach a dashboard with the live status, never through the saved one.
            let (live, _) = decode_status(&encode_live_status(&status, "")).unwrap();
            assert_eq!(live.noise, status.noise);
            assert!(decode_status(&encode_status(&status, "")).unwrap().0.noise.is_none());
        }
        let mut d = dash(Mode::Cancel);
        assert!(d.sound_tab_active() && !d.mouse_tab_active());
        d.replace_status(DeviceStatus { key: "mouse".into(), kind: DeviceKind::Mouse, ..Default::default() }, "Mouse".into());
        assert!(d.mouse_tab_active());
        assert!(d.sound.control.current.is_none() && d.sound.control.key.is_empty());
    }

    #[test]
    fn readback_wins_and_failed_writes_do_not_show_a_false_mode() {
        let mut d = dash(Mode::Cancel);
        let ticket = d.sound.control.request(Some(Mode::Off)).unwrap();
        let other = Reading { mode: Mode::Cancel, ambient: None, confirmed: false };
        d.finish_sound(ticket, Reply { result: Ok(other), caps: None });
        assert_eq!((d.sound.control.error, d.sound.control.current), (Some(Error::Unconfirmed), Some(Mode::Cancel)));
        // The answer is lost: the confirmed mode stays, nothing is asked for again by itself.
        d.sound.control.request(Some(Mode::Off)).unwrap();
        d.lose_sound();
        assert_eq!((d.sound.control.error, d.sound.control.current), (Some(Error::Unavailable), Some(Mode::Cancel)));
        assert!(d.sound.control.pending.is_none());
        // It comes after all: too late to show by itself, and Refresh reads the mode.
        d.finish_sound(ticket + 1, told(Mode::Off));
        assert_eq!(d.sound.control.current, Some(Mode::Cancel));
    }

    #[test]
    fn a_change_made_on_the_card_or_the_button_shows_here() {
        let mut d = dash(Mode::Cancel);
        let id = |key: &str| crate::util::fnv1a(key) as usize | 1;
        d.sound_seen(id("bt:another"), told(Mode::Off));
        assert_eq!(d.sound.control.current, Some(Mode::Cancel));
        d.sound_seen(id(KEY), told(Mode::Off));
        assert_eq!(d.sound.control.current, Some(Mode::Off));
    }

    #[test]
    fn a_click_shows_at_once_as_waiting() {
        let mut d = dash(Mode::Cancel);
        let mut b = Buffer::new(900, 600).unwrap();
        d.sound.control.request(None).unwrap();
        d.draw_sound(&mut b, 28, 30, 900);
        let rects = [OFF, AMBIENT, CANCEL].map(|id| d.hits.rect_of(id).expect("clicks are taken while busy"));
        assert!(rects[0].right < rects[1].left && rects[1].right < rects[2].left);
        let inside = |b: &mut Buffer, r: RECT| b.px()[((r.top + r.bottom) / 2 * 900 + r.left + (r.right - r.left) / 8) as usize];
        let before = inside(&mut b, rects[0]);
        d.sound_click(OFF, 0);
        assert_eq!((d.sound.control.asked(), d.sound.control.current), (Some(0), Some(Mode::Cancel)));
        d.hits.clear();
        let mut b = Buffer::new(900, 600).unwrap();
        d.draw_sound(&mut b, 28, 30, 900);
        assert_ne!(inside(&mut b, rects[0]), before);
    }

    #[test]
    #[ignore = "writes simulated Sony dashboard previews"]
    fn paint_sony_tab_previews() {
        crate::i18n::set_language("uk");
        std::fs::create_dir_all("target/previews").unwrap();
        for count in [0, 2, 3] {
            let mut d = dash(Mode::Ambient { level: 13, voice: true });
            d.status.sony = true;
            d.status.noise = match count {
                0 => None,
                2 => Some(Caps { kind: 0x22, ..CAPS }),
                _ => Some(CAPS),
            };
            d.sound.copied = Some((KEY.into(), true));
            let mut b = Buffer::new(760, 520).unwrap();
            b.fill(0, 0, 760, 520, d.theme.panel);
            d.draw_sound(&mut b, 28, 22, 760);
            let mut ppm = b"P6 760 520 255\n".to_vec();
            ppm.extend(b.px().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
            std::fs::write(format!("target/previews/sony-tab-{count}.ppm"), ppm).unwrap();
        }
    }

    #[test]
    fn two_or_no_segments_still_have_a_report() {
        for kind in [Some(0x22), Some(0x01), None] {
            let mut d = dash(Mode::Off);
            d.status.sony = true;
            d.status.noise = kind.map(|kind| Caps { kind, write: kind == 0x22, ..CAPS });
            let (live, _) = decode_status(&encode_live_status(&d.status, "")).unwrap();
            assert!(live.sony && d.sound_tab_active());
            assert_eq!(has_noise_control(&live), kind == Some(0x22));
            let mut b = Buffer::new(900, 600).unwrap();
            d.draw_sound(&mut b, 28, 30, 900);
            assert!(d.hits.rect_of(REPORT).is_some());
            assert!(d.hits.rect_of(CANCEL).is_none());
            assert_eq!(d.hits.rect_of(AMBIENT).is_some(), kind == Some(0x22));
        }
    }

    #[test]
    fn ambient_bar_and_voice_only_work_in_ambient_mode() {
        let mut d = dash(Mode::Ambient { level: 13, voice: false });
        let mut b = Buffer::new(900, 600).unwrap();
        d.draw_sound(&mut b, 28, 30, 900);
        let track = d.hits.rect_of(LEVEL).unwrap();
        assert_eq!(ambient_level(track, track.left), 0);
        assert_eq!(ambient_level(track, (track.left + track.right) / 2), 10);
        assert_eq!(ambient_level(track, track.right - 1), 20);
        assert!(d.hits.rect_of(VOICE).is_some());
        d.hits.clear();
        let ticket = d.sound.control.request(Some(Mode::Off)).unwrap();
        d.finish_sound(ticket, told(Mode::Off));
        d.draw_sound(&mut b, 28, 30, 900);
        assert!(d.hits.rect_of(VOICE).is_none());
        assert!(d.hits.rect_of(LEVEL).is_none());
        assert!(d.hits.rect_of(AMBIENT).is_some());
        // Back to ambient sound: the level it had.
        assert_eq!(d.sound.control.click(1), Some(Mode::Ambient { level: 13, voice: false }));
    }
}
