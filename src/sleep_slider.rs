//! S9 wireless sleep timer. The receiver reports a level, never a fraction of a level.
use super::*;
use crate::drivers::openmouse::bytech::{NEVER_SLEEP, SLEEP_MAX, SLEEP_STEP, advanced::HW};

#[derive(Default)]
pub(super) struct SleepSlider {
    drag: Option<(RECT, u16, u16)>,
    canceled: bool,
    pub(super) resume: Option<u16>,
}

fn at_x(bounds: RECT, x: i32) -> u16 {
    let steps = i32::from(SLEEP_MAX / SLEEP_STEP - 1);
    let span = (bounds.right - bounds.left).max(1);
    let offset = (x - bounds.left).clamp(0, span);
    SLEEP_STEP * (1 + ((offset * steps + span / 2) / span) as u16)
}

impl Dash {
    pub(super) fn s9(&self) -> bool {
        self.status.hw == Some(HW) && self.status.mouse.as_ref().is_some_and(|c| c.family == "bytech")
    }

    fn sleep_value(&self) -> Option<u16> {
        let view = &self.auto_sleep;
        if !self.s9()
            || !self.mouse_tab_active()
            || !self.status.has_live_state()
            || view.pending.is_some()
            || !view.available
            || !view.options.contains(&NEVER_SLEEP)
        {
            return None;
        }
        view.confirmed.filter(|v| view.options.contains(v))
    }

    pub(super) fn start_sleep(&mut self, x: i32, y: i32) -> bool {
        self.sleep_slider.canceled = false;
        if self.hits.at(x, y) != Some(ID_SLEEP_TRACK) {
            return false;
        }
        let Some(v) = self.sleep_value().filter(|v| *v != NEVER_SLEEP) else { return false };
        let Some(mut bounds) = self.hits.rect_of(ID_SLEEP_TRACK) else { return false };
        bounds.left += self.px(9.0);
        bounds.right -= self.px(9.0);
        if bounds.right <= bounds.left {
            return false;
        }
        self.close_dpi_edit();
        self.sleep_slider.drag = Some((bounds, v, at_x(bounds, x)));
        self.invalidate();
        true
    }

    pub(super) fn move_sleep(&mut self, x: i32) -> bool {
        let Some((r, _, value)) = &mut self.sleep_slider.drag else { return false };
        *value = at_x(*r, x);
        self.invalidate();
        true
    }

    pub(super) fn cancel_sleep(&mut self) -> bool {
        if self.sleep_slider.drag.take().is_none() {
            return false;
        }
        self.sleep_slider.canceled = true;
        self.invalidate();
        unsafe {
            if !self.hwnd.0.is_null() && GetCapture() == self.hwnd {
                let _ = ReleaseCapture();
            }
        }
        true
    }

    pub(super) fn release_sleep(&mut self, x: i32) -> bool {
        let Some((bounds, before, _)) = self.sleep_slider.drag.take() else { return std::mem::take(&mut self.sleep_slider.canceled) };
        if self.sleep_value() == Some(before) {
            self.queue_mouse_setting_write(MouseSetting::AutoSleep, at_x(bounds, x), false);
        }
        self.invalidate();
        true
    }

    pub(super) fn toggle_never(&mut self) {
        let Some(v) = self.sleep_value() else { return };
        let next = if v == NEVER_SLEEP {
            self.sleep_slider.resume.unwrap_or(SLEEP_STEP)
        } else {
            self.sleep_slider.resume = Some(v);
            NEVER_SLEEP
        };
        self.queue_mouse_setting_write(MouseSetting::AutoSleep, next, false);
    }

    pub(super) fn step_sleep(&mut self, up: bool) {
        if let Some(v) = self.sleep_value().filter(|v| *v != NEVER_SLEEP) {
            let next = if up { (v + SLEEP_STEP).min(SLEEP_MAX) } else { v.saturating_sub(SLEEP_STEP).max(SLEEP_STEP) };
            self.queue_mouse_setting_write(MouseSetting::AutoSleep, next, false);
        }
    }

    pub(super) fn draw_sleep(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32) -> i32 {
        let t = self.theme;
        let h = self.px(46.0);
        let right = w - pad;
        let view = &self.auto_sleep;
        let value = view.confirmed;
        let never = value == Some(NEVER_SLEEP);
        let ready = self.sleep_value().is_some();
        let remark = self.setting_remark(MouseSetting::AutoSleep, view);
        let state = self.setting_state(MouseSetting::AutoSleep, view);
        let label = tr("Never sleep");
        let f = self.fonts.get(self.px(13.0), 600, Face::Text);
        let sx = right - self.px(38.0);
        let left = sx - self.px(10.0) - b.measure(&label, f).cx - 2;
        let end = self.setting_name(b, pad, y, h, left - pad - self.px(30.0), &controls::Sign::Glyph('\u{E708}'), &tr("Auto sleep"), state.as_deref());
        self.help_mark(b, end + self.px(1.0), y, h, ID_HELP_SLEEP);
        b.text(&label, f, if ready { t.text } else { t.dim }, rect(left, y, sx - left, h), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        let cy = y as f32 + h as f32 / 2.;
        if value.is_some() {
            controls::switch(b, &t, sx as f32, cy - 10. * self.s, 38. * self.s, 20. * self.s, never, ready && self.hover == Some(ID_SLEEP_NEVER));
        }
        if ready {
            self.hits.add(rect(left, y, right - left, h), ID_SLEEP_NEVER);
        }
        let track_y = y + h - self.px(5.0);
        let track_h = self.px(34.0);
        let track_w = right - pad - self.px(100.0);
        let from = pad + self.px(9.0);
        let to = pad + track_w - self.px(9.0);
        let preview = self.sleep_slider.drag.map(|d| d.2).or(value).filter(|v| *v != NEVER_SLEEP);
        let text = preview.map_or_else(|| "—".into(), |v| format!("{v} {}", tr("sec")));
        if let Some(v) = preview {
            let ratio = v.saturating_sub(SLEEP_STEP) as f32 / (SLEEP_MAX - SLEEP_STEP) as f32;
            controls::slider(
                b,
                &t,
                self.s,
                (from, to),
                (track_y + track_h / 2) as f32,
                from as f32 + ratio * (to - from) as f32,
                self.sleep_slider.drag.is_some(),
                ready,
            );
            if ready {
                self.hits.add(rect(pad, track_y, track_w, track_h), ID_SLEEP_TRACK);
            }
        } else {
            b.fill(from, track_y + track_h / 2, to - from, self.px(3.0), t.stroke);
        }
        b.text(
            &text,
            f,
            if ready { t.text } else { t.dim },
            rect(pad + track_w, track_y, right - pad - track_w, track_h),
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
        );
        self.add_remark(b, pad, track_y + track_h + self.px(7.0), w, remark)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::openmouse::bytech::S9_SLEEP;
    #[test]
    fn range_and_confirmed_sleep_only() {
        let r = rect(50, 0, 990, 30);
        assert_eq!(at_x(r, 0), 30);
        assert_eq!(at_x(r, 90), 150);
        assert_eq!(at_x(r, 1050), 3000);
        let s = DeviceStatus {
            key: "eweadn:1026".into(),
            hw: Some(HW),
            kind: DeviceKind::Mouse,
            mouse: Some(crate::device::MouseCaps { family: "bytech".into(), auto_sleep_timeouts: S9_SLEEP.to_vec(), ..Default::default() }),
            ..Default::default()
        };
        let (s, _) = decode_status(&encode_live_status(&s, "S9")).unwrap();
        assert_eq!(s.mouse.as_ref().unwrap().auto_sleep_timeouts, S9_SLEEP);
        let req = MouseSettingRequest { setting: MouseSetting::AutoSleep, ticket: 1, hw: HW, requested: Some(NEVER_SLEEP), key: &s.key };
        assert_eq!(decode_mouse_setting_request(&req.encode()), Some(req));
        let reading = MouseSettingReading::Confirmed(NEVER_SLEEP);
        assert_eq!(MouseSettingReading::decode(reading.encode()), reading);
        let mut d = Dash::new(HWND::default(), s, String::new(), Theme::dark(), 1.0, 3);
        d.sync_device_settings(false);
        let read = d.auto_sleep.pending.unwrap().0;
        d.auto_sleep.finish(MouseSetting::AutoSleep, read, MouseSettingReading::Confirmed(150));
        let mut b = Buffer::new(480, 600).unwrap();
        d.draw_sleep(&mut b, 20, 10, 480);
        let hit = d.hits.rect_of(ID_SLEEP_TRACK).unwrap();
        assert!(d.start_sleep(hit.left, hit.top + 1));
        assert!(d.move_sleep(hit.right));
        assert!(d.auto_sleep.pending.is_none());
        assert_eq!(d.auto_sleep.confirmed, Some(150));
        assert!(d.release_sleep(hit.right));
        let (ticket, v) = d.auto_sleep.pending.unwrap();
        assert_eq!(v, Some(3000));
        d.auto_sleep.finish(MouseSetting::AutoSleep, ticket, MouseSettingReading::Failed);
        assert_eq!(d.auto_sleep.confirmed, Some(150));
        d.toggle_never();
        let (ticket, v) = d.auto_sleep.pending.unwrap();
        assert_eq!(v, Some(NEVER_SLEEP));
        d.auto_sleep.finish(MouseSetting::AutoSleep, ticket, MouseSettingReading::Confirmed(NEVER_SLEEP));
        d.hits.clear();
        d.draw_sleep(&mut b, 20, 10, 480);
        assert!(d.hits.rect_of(ID_SLEEP_TRACK).is_none());
        d.toggle_never();
        assert_eq!(d.auto_sleep.pending.unwrap().1, Some(150));
    }
}
