//! Values beside device names in the taskbar menu and the corresponding disabled headers.
use super::{MenuStyle, glyph};
use crate::device::{DeviceStatus};
use crate::gui::{Buffer, Theme, rect};
use crate::i18n::{tr, trf};
use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::Gdi::{DT_CENTER, DT_RIGHT, DT_SINGLELINE, DT_VCENTER};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Battery,
    Charging,
    Full,
    Low,
    Inactive,
    /// An add-on's, not a battery's.
    Reading,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MenuReading {
    pub(super) name: String,
    pub(crate) value: String,
    percent: Option<i32>,
    state: State,
}

impl MenuReading {
    pub(crate) fn new(d: &DeviceStatus, threshold: i32) -> Self {
        let name = d.name.clone();
        if d.is_system() {
            return Self { name, value: d.level(), percent: None, state: State::Reading };
        }
        if !d.connected {
            return Self { name, value: tr("disconnected"), percent: None, state: State::Inactive };
        }
        let percent = (0..=100).contains(&d.percent).then_some(d.percent);
        let mut value = d.buds.and_then(|b| b.levels()).unwrap_or_else(|| d.level());
        if let Some((case, charging)) = d.buds.and_then(|b| b.case).filter(|(p, _)| *p >= 0) {
            let level = format!("{case}%{}", if charging { "⚡" } else { "" });
            let case = trf("Case {level}", &[("level", &level)]);
            if value == "?" {
                value = case;
            } else {
                value.push_str(&format!("  ·  {case}"));
            }
        }
        let state = if d.awaiting_report {
            value = format!("{} · {value}", tr(crate::device::AWAITING_REPORT_LABEL));
            State::Inactive
        } else if d.asleep {
            value = format!("{} · {value}", tr("asleep"));
            State::Inactive
        } else if d.shows_full() {
            if value == "?" {
                value = tr("fully charged");
            }
            State::Full
        } else if d.shows_charging() {
            State::Charging
        } else if crate::settings::is_low(d, threshold) {
            State::Low
        } else {
            State::Battery
        };
        Self { name, value, percent, state }
    }

    fn mark(&self) -> Option<char> {
        match self.state {
            State::Charging => Some(glyph::BOLT),
            State::Full => Some(glyph::CHECK),
            _ => None,
        }
    }

    fn colors(&self, t: Theme, disabled: bool) -> (COLORREF, COLORREF) {
        if disabled {
            return (t.faint, t.faint);
        }
        match self.state {
            State::Reading | State::Inactive => (t.dim, t.dim),
            State::Low => (t.red, t.red),
            State::Charging => (t.blue, t.blue),
            State::Battery | State::Full => (t.text, t.accent),
        }
    }

    // Shared by WM_MEASUREITEM and WM_DRAWITEM. Reserve the bar at the far right
    // so translated status text and separate earbud levels never move it.
    pub(super) fn width(&self, s: f32, value_width: i32) -> i32 {
        let px = |v: f32| (v * s).round() as i32;
        let text = value_width + px(2.0);
        let bar = if self.percent.is_some() { px(40.0) + px(8.0) } else { 0 };
        let mark = if self.mark().is_some() { px(18.0) } else { 0 };
        text + bar + mark
    }

    /// Returns the left edge of the reserved value column.
    pub(super) fn draw(&self, b: &mut Buffer, st: &MenuStyle, right: i32, disabled: bool) -> i32 {
        let px = |v: f32| (v * st.s).round() as i32;
        let (text, fill) = self.colors(st.theme, disabled);
        let h = b.size().1;
        let line = DT_SINGLELINE | DT_VCENTER;
        let left = right - self.width(st.s, b.measure(&self.value, st.font).cx);
        let mut text_left = left;
        if let Some(mark) = self.mark() {
            b.text(&mark.to_string(), st.icons, fill, rect(left, 0, px(16.0), h), DT_CENTER | line);
            text_left += px(18.0);
        }
        let mut text_right = right;
        if let Some(p) = self.percent {
            let x = right - px(40.0);
            let height = px(4.0) as f32;
            let top = ((h - px(4.0)) / 2) as f32;
            let width = px(40.0) as f32;
            b.rrect(x as f32, top, width, height, height / 2.0, st.theme.track, 1.0);
            if p > 0 {
                let filled = (width * p as f32 / 100.0).max(1.0);
                b.rrect(x as f32, top, filled, height, filled.min(height) / 2.0, fill, 1.0);
            }
            text_right = x - px(8.0);
        }
        b.text(&self.value, st.font, text, rect(text_left, 0, text_right - text_left, h), DT_RIGHT | line);
        left
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{Buds, DeviceKind};

    fn read(d: DeviceStatus) -> MenuReading {
        MenuReading::new(&d, 20)
    }

    #[test]
    fn missing_and_inactive_readings_do_not_invent_a_charge() {
        let off = read(DeviceStatus { connected: false, percent: 17, ..Default::default() });
        assert_eq!((off.value, off.percent), (tr("disconnected"), None));
        let sleep = read(DeviceStatus { asleep: true, percent: 14, ..Default::default() });
        assert_eq!(sleep.state, State::Inactive);
        assert!(sleep.value.contains(&tr("asleep")) && sleep.value.ends_with("14%"));
        assert_eq!(sleep.percent, Some(14));
        // A level from before the last report is neither charging nor low now.
        let cached = read(DeviceStatus { awaiting_report: true, charging: true, percent: 9, ..Default::default() });
        assert_eq!((cached.state, cached.percent, cached.mark()), (State::Inactive, Some(9), None));
        assert!(cached.value.contains(&tr(crate::device::AWAITING_REPORT_LABEL)) && cached.value.ends_with("9%"));
        for (level, expected) in [("", "?"), ("Low", "Low")] {
            let r = read(DeviceStatus { level_text: level.into(), ..Default::default() });
            assert_eq!(r.value, expected);
            assert_eq!(r.percent, None);
        }
        let empty = read(DeviceStatus { percent: 0, ..Default::default() });
        assert_eq!((empty.percent, empty.state), (Some(0), State::Low));
    }

    #[test]
    fn full_and_charging_take_precedence_over_the_warning_level() {
        let d = DeviceStatus { percent: 20, ..Default::default() };
        let low = read(d.clone());
        let normal = MenuReading::new(&d, 19);
        assert_eq!(normal.value, "20%");
        let charging = read(DeviceStatus { charging: true, ..d.clone() });
        assert_eq!(charging.mark(), Some(glyph::BOLT));
        assert_eq!(read(DeviceStatus { charging_estimated: true, ..d }).state, State::Charging);
        let full = read(DeviceStatus { percent: 100, charging: true, ..Default::default() });
        assert_eq!(full.mark(), Some(glyph::CHECK));
        assert_eq!(full.value, "100%");
        let full = read(DeviceStatus { full: true, ..Default::default() });
        assert_eq!(full.value, tr("fully charged"));
        assert_eq!(full.percent, None);
        for t in [Theme::onyx(), Theme::pearl()] {
            assert_eq!(normal.colors(t, false), (t.text, t.accent));
            assert_eq!(low.colors(t, false), (t.red, t.red));
            assert_eq!(charging.colors(t, false), (t.blue, t.blue));
            assert_eq!(charging.colors(t, true), (t.faint, t.faint));
        }
    }

    #[test]
    fn buds_keep_separate_levels_even_with_one_missing() {
        for right in [66, -1] {
            let buds = Buds { left: 41, right, case: Some((72, false)), ..Default::default() };
            let r = read(DeviceStatus { kind: DeviceKind::Earbuds, percent: 41, buds: Some(buds), ..Default::default() });
            assert!(r.value.contains(&buds.levels().unwrap()));
            assert!(r.value.contains(&trf("Case {level}", &[("level", "72%")])));
            assert_eq!(r.percent, Some(41));
        }
    }

    #[test]
    fn an_add_on_s_reading_has_no_battery_bar() {
        let r = read(DeviceStatus { kind: DeviceKind::Reading, percent: 10, ..Default::default() });
        assert_eq!((r.value.as_str(), r.percent, r.colors(Theme::pearl(), false).0), ("10%", None, Theme::pearl().dim));
        let text = read(DeviceStatus { kind: DeviceKind::Reading, percent: -1, level_text: "40 °C".into(), ..Default::default() });
        assert_eq!(text.value, "40 °C");
    }
}
