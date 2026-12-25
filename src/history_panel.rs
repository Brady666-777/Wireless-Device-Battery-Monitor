//! The History section: the level over a period of its own choice, and below the chart the
//! sessions on power and on battery, folded away at first. The panel ends right below what is
//! shown; an opened list makes it longer, downwards only, and never touches the chart.
use super::*;

// The design's measures, from the top of the panel.
const PLOT_TOP: f32 = 104.9;
const PLOT: f32 = 105.0;
const LISTS_TOP: f32 = 244.9;
const LISTS: f32 = 38.5;
const CLOSED: f32 = 300.4;
/// The headings of an opened list, one of its rows, and what is left free below the last one.
const HEADINGS: f32 = 31.6;
const ROW: f32 = 34.4;
const BELOW_ROWS: f32 = 16.0;

impl Dash {
    /// The sessions on power or on battery that reach into the chosen period, newest first.
    pub(super) fn sessions(&self, charging: bool) -> Vec<stats::Session> {
        self.sessions_of(charging, RANGES[self.range].1)
    }

    fn sessions_of(&self, charging: bool, span: u64) -> Vec<stats::Session> {
        let from = history::now_secs().saturating_sub(span);
        let all = if charging { &self.stats.charges } else { &self.stats.discharges };
        let changed = |s: &&stats::Session| if charging { s.to > s.from || s.completed } else { s.from > s.to };
        all.iter().rev().filter(changed).filter(|s| s.end > from).copied().collect()
    }

    pub(super) fn choose_period(&mut self, range: usize) {
        if range >= RANGES.len() || range == self.range {
            return;
        }
        self.range = range;
        self.panel_scroll = 0;
        // What was pointed at belongs to the chart that goes away.
        self.hits.clear();
        self.hover = None;
        self.reveal = Tween::new(1.0);
        self.invalidate();
    }

    /// Opens a list in place of the other one, or closes it.
    pub(super) fn toggle_sessions(&mut self, charging: bool) {
        self.sessions_open = (self.sessions_open != Some(charging)).then_some(charging);
        self.panel_scroll = 0;
        self.hits.clear();
        self.hover = None;
        self.invalidate();
    }

    /// Height of the panel for what is open.
    pub(super) fn history_height(&self) -> i32 {
        let Some(charging) = self.sessions_open else { return self.px(CLOSED) };
        let top = self.px(LISTS_TOP + LISTS);
        match self.sessions(charging).len() {
            0 => top + self.px(if self.longer_shows_more(charging) { 76.0 } else { 56.0 }),
            rows => top + self.px(HEADINGS) + rows as i32 * self.px(ROW) + self.px(BELOW_ROWS),
        }
    }

    pub(super) fn history_tab(&mut self, b: &mut Buffer, pad: i32, w: i32) {
        let t = self.theme;
        let line = DT_VCENTER | DT_SINGLELINE;
        let f = self.fonts.get(self.px(19.0), 600, Face::Text);
        let left = self.periods(b, pad, w);
        b.text(&tr("History"), f, t.text, rect(pad, self.px(22.0), (left - pad).max(0), self.px(35.0)), DT_LEFT | DT_END_ELLIPSIS | line);

        // Title of the chart, and on the right what its colours mean.
        let (top, height) = (self.px(69.0), self.px(20.0));
        let small = self.fonts.get(self.px(12.0), 400, Face::Text);
        let mut x = w - pad;
        for (name, c) in [(tr("Charging"), t.blue), (tr("On battery"), t.accent)] {
            let width = b.measure(&name, small).cx + 2;
            x -= width;
            b.text(&name, small, t.dim, rect(x, top, width, height), DT_LEFT | line);
            x -= self.px(16.0);
            let (mark_w, mark_h) = (self.px(10.0), self.px(7.0));
            b.rrect(x as f32, (top + (height - mark_h) / 2) as f32, mark_w as f32, mark_h as f32, 2.0 * self.s, c, 1.0);
            x -= self.px(16.0);
        }
        let f = self.fonts.get(self.px(14.0), 600, Face::Text);
        b.text(&tr("Battery level"), f, t.text, rect(pad, top, (x - pad).max(0), height), DT_LEFT | DT_END_ELLIPSIS | line);

        // The chart always has the same place and height.
        let plot = RECT { left: pad + self.px(37.0), top: self.px(PLOT_TOP), right: w - pad - self.px(6.0), bottom: self.px(PLOT_TOP + PLOT) };
        if self.two_charts() {
            let middle = (plot.left + plot.right) / 2;
            self.period_chart(b, RECT { right: middle - self.px(14.0), ..plot }, 1, Some("L"));
            self.period_chart(b, RECT { left: middle + self.px(14.0), ..plot }, 2, Some("R"));
        } else {
            self.period_chart(b, plot, 0, None);
        }

        self.session_lists(b, pad, w);
        match self.sessions_open {
            Some(charging) => self.session_table(b, pad, w, charging),
            None => self.panel_scroll_max = 0,
        }
    }

    /// The four periods, at the right end of the title's line; returns where they start.
    fn periods(&mut self, b: &mut Buffer, pad: i32, w: i32) -> i32 {
        let t = self.theme;
        let s = self.s;
        let f = self.fonts.get(self.px(12.0), 600, Face::Text);
        let (edge, height) = (self.px(3.0), self.px(29.0));
        let widths = RANGES.map(|(name, _)| b.measure(&tr(name), f).cx + self.px(24.0));
        let total = widths.iter().sum::<i32>() + 5 * edge;
        let (left, top) = (w - pad - total, self.px(22.0));
        b.rrect(left as f32, top as f32, total as f32, (height + 2 * edge) as f32, 10.0 * s, t.deep, 1.0);
        let mut x = left + edge;
        for (i, (name, _)) in RANGES.iter().enumerate() {
            let r = rect(x, top + edge, widths[i], height);
            let id = ID_RANGE + i as u32;
            let (fill, c) = if i == self.range {
                (Some(gui::mix(t.deep, t.accent, if t.dark { 0.15 } else { 0.1 })), t.accent)
            } else if self.hover == Some(id) {
                (Some(t.button), t.text)
            } else {
                (None, t.dim)
            };
            if let Some(fill) = fill {
                b.rrect(r.left as f32, r.top as f32, widths[i] as f32, height as f32, 7.0 * s, fill, 1.0);
            }
            b.text(&tr(name), f, c, r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            self.hits.add(r, id);
            x += widths[i] + edge;
        }
        left
    }

    fn period_chart(&mut self, b: &mut Buffer, plot: RECT, which: u8, name: Option<&'static str>) {
        let to = history::now_secs();
        let span = RANGES[self.range].1;
        let long = span > history::KEEP_SECS;
        let look = charts::Look { which, from: to - span, to, levels: which != 2, power: true, line: if long { 1.45 } else { 2.0 }, fill: 0.33, ends: !long, name, spotlight: self.spotlight() };
        self.draw_chart(b, plot, &look);
        // A period longer than what is kept: the empty part says so instead of looking like a fault.
        let kept = plot.right - ((plot.right - plot.left) as f64 * history::KEEP_SECS as f64 / span as f64) as i32;
        let f = self.fonts.get(self.px(12.0), 400, Face::Text);
        let note = tr("Readings are kept for 30 days.");
        if long && !self.series_of(which).is_empty() && b.measure(&note, f).cx + self.px(16.0) <= kept - plot.left {
            let middle = (plot.top * 3 + plot.bottom) / 4;
            let area = RECT { right: kept, top: middle - self.px(9.0), bottom: middle + self.px(9.0), ..plot };
            b.text(&note, f, self.theme.faint, area, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
    }

    /// "Charging history" and "Discharge history" with the number of sessions: each opens its list.
    fn session_lists(&mut self, b: &mut Buffer, pad: i32, w: i32) {
        let t = self.theme;
        let s = self.s;
        let (top, height) = (self.px(LISTS_TOP), self.px(LISTS));
        let f = self.fonts.get(self.px(13.0), 600, Face::Text);
        let nf = self.fonts.get(self.px(11.0), 600, Face::Text);
        let icons = self.fonts.get(self.px(15.0), 400, Face::Icons);
        let arrows = self.fonts.get(self.px(10.0), 400, Face::Icons);
        let line = DT_VCENTER | DT_SINGLELINE;
        if self.sessions_open.is_some() {
            b.fill(pad, top + height - 1, w - 2 * pad, 1, t.stroke);
        }
        let mut x = pad;
        for charging in [true, false] {
            let id = if charging { ID_SESSIONS } else { ID_SESSIONS + 1 };
            let open = self.sessions_open == Some(charging);
            let own = if charging { t.blue } else { t.accent };
            let c = if open { own } else if self.hover == Some(id) { t.text } else { t.dim };
            let start = x;
            let icon = self.px(16.0);
            if charging {
                b.text("\u{E945}", icons, c, rect(x, top, icon, height), DT_CENTER | line);
            } else {
                draw_outline(b, &BATTERY_ICON, x as f32, (top + (height - icon) / 2) as f32, icon as f32, 1.75, c);
            }
            x += icon + self.px(7.0);
            let name = if charging { tr("Charging history") } else { tr("Discharge history") };
            let width = b.measure(&name, f).cx + 2;
            b.text(&name, f, c, rect(x, top, width, height), DT_LEFT | line);
            x += width + self.px(6.0);
            let count = self.sessions(charging).len().to_string();
            let badge_w = (b.measure(&count, nf).cx + self.px(10.0)).max(self.px(20.0));
            let badge_h = self.px(18.0);
            let fill = if open { gui::mix(t.panel, own, 0.13) } else { t.button };
            b.rrect(x as f32, (top + (height - badge_h) / 2) as f32, badge_w as f32, badge_h as f32, 6.0 * s, fill, 1.0);
            b.text(&count, nf, c, rect(x, top, badge_w, height), DT_CENTER | line);
            x += badge_w + self.px(7.0);
            b.text(if open { "\u{E70E}" } else { "\u{E70D}" }, arrows, c, rect(x, top, self.px(17.0), height), DT_CENTER | line);
            x += self.px(17.0);
            if open {
                let under = self.px(2.0).max(1);
                b.rrect(start as f32, (top + height - under) as f32, (x - start) as f32, under as f32, s, own, 1.0);
            }
            self.hits.add(rect(start, top, x - start, height), id);
            x += self.px(22.0);
        }
    }

}

/// The table's four columns in `width` px, (left, width) each: session, battery level, duration
/// and rate.
fn columns(width: i32, gap: i32) -> [(i32, i32); 4] {
    const PARTS: [f32; 4] = [1.9, 1.14, 0.88, 0.71];
    let unit = (width - 3 * gap).max(0) as f32 / PARTS.iter().sum::<f32>();
    let mut x = 0.0;
    PARTS.map(|part| {
        let left = x;
        x += part * unit + gap as f32;
        (left.round() as i32, (part * unit) as i32)
    })
}

/// Percent per hour of a session; None for one so short that a step of 1 % says nothing.
fn session_rate(s: &stats::Session) -> Option<String> {
    (s.secs() >= stats::MIN_CHARGE_SECS).then(|| fmt_rate(s.rate().abs()))
}

/// When a session was: the day it began, its times ("now" while it goes on) and how many midnights
/// lie between them.
fn session_time(start: u64, end: u64, goes_on: bool, now: u64) -> (String, String, Option<String>) {
    let clock = |t: u64| {
        let l = local(t);
        format!("{:02}:{:02}", l.hour, l.minute)
    };
    let (first, last) = (local_midnight(start), local_midnight(end));
    let day = if first == local_midnight(now) { tr("Today") } else { fmt_day(start) };
    if goes_on {
        return (day, format!("{} – {}", clock(start), tr("Now")), None);
    }
    // Days of 23 and 25 hours (daylight saving) count as one, too.
    let nights = (last.saturating_sub(first) + 12 * 3600) / 86_400;
    (day, format!("{} – {}", clock(start), clock(end)), (nights > 0).then(|| format!("+{nights} {}", tr("d"))))
}

impl Dash {
    /// `s` is still going on: the device is read, and has been doing nothing else since it began.
    fn goes_on(&self, s: &stats::Session, charging: bool) -> bool {
        let recent = history::now_secs().saturating_sub(2 * history::STEP_SECS);
        let now_charging = self.status.charging && !self.status.is_full();
        self.status.has_live_state()
            && now_charging == charging
            && !(charging && s.completed)
            && self.series.last().is_some_and(|last| last.t >= recent && last.t >= s.start)
            && self.series.iter().rev().take_while(|p| p.t > s.start).all(|p| p.charging() == charging && !p.starts())
    }

    /// Sessions of this kind were measured before the chosen period.
    fn longer_shows_more(&self, charging: bool) -> bool {
        let longest = RANGES[RANGES.len() - 1].1;
        self.sessions_of(charging, longest).len() > self.sessions(charging).len()
    }

    /// The time the chart singles out: the session whose row is pointed at.
    fn spotlight(&self) -> Option<(u64, u64)> {
        let row = self.hover?.checked_sub(ID_SESSION_ROW)?;
        let s = *self.sessions(self.sessions_open?).get(row as usize)?;
        Some((s.start, s.end))
    }

    /// The open list: its headings stay, its rows scroll below them when there are more than fit.
    fn session_table(&mut self, b: &mut Buffer, pad: i32, w: i32, charging: bool) {
        let t = self.theme;
        let top = self.px(LISTS_TOP + LISTS);
        if self.sessions(charging).is_empty() {
            self.panel_scroll_max = 0;
            let width = w - 2 * pad;
            let f = self.fonts.get(self.px(13.0), 600, Face::Text);
            let line = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
            b.text(&tr("No sessions in this period."), f, t.text, rect(pad, top + self.px(19.0), width, self.px(20.0)), line);
            if self.longer_shows_more(charging) {
                let f = self.fonts.get(self.px(12.0), 400, Face::Text);
                b.text(&tr("Choose a longer period to see earlier ones."), f, t.dim, rect(pad, top + self.px(42.0), width, self.px(18.0)), line);
            }
            return;
        }
        let f = self.fonts.get(self.px(11.0), 400, Face::Text);
        let names = [tr("Session"), tr("Battery level"), tr("Duration"), tr("Avg. rate")];
        for (i, (name, (left, width))) in names.iter().zip(columns(w - 2 * pad, self.px(10.0))).enumerate() {
            let side = if i < 2 { DT_LEFT } else { DT_RIGHT };
            let r = rect(pad + left, top + self.px(8.0), width, self.px(HEADINGS - 11.0));
            b.text(name, f, t.dim, r, side | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        let (top, below) = (top + self.px(HEADINGS), self.px(BELOW_ROWS) - self.px(PANEL_INSET));
        self.render_scrolled(b, pad, top, below, Self::session_rows);
        // Stays below the headings when the rows have scrolled.
        b.fill(pad, top, w - 2 * pad, 1, gui::mix(t.panel, t.stroke, 0.82));
    }

    /// The sessions of the open list, newest first.
    fn session_rows(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32) -> i32 {
        let Some(charging) = self.sessions_open else { return y };
        let t = self.theme;
        let now = history::now_secs();
        let f = self.fonts.get(self.px(12.0), 400, Face::Text);
        let height = self.px(ROW);
        let width = w - 2 * pad;
        let visible = b.size().1;
        let line = DT_VCENTER | DT_SINGLELINE;
        let columns = columns(width, self.px(10.0));
        let list = self.sessions(charging);
        let times: Vec<(String, String, Option<String>)> = list.iter().map(|s| session_time(s.start, s.end, self.goes_on(s, charging), now)).collect();
        // The times line up below each other, whatever the days are called.
        let day_w = times.iter().map(|(day, ..)| b.measure(day, f).cx).max().unwrap_or(0).max(self.px(46.0)) + self.px(8.0);
        let mut y = y;
        for (i, (s, (day, time, nights))) in list.iter().zip(&times).enumerate() {
            let id = ID_SESSION_ROW + i as u32;
            let top = y;
            y += height;
            if y <= 0 || top >= visible {
                continue;
            }
            if self.hover == Some(id) {
                b.fill(pad, top, width, height, gui::mix(t.panel, t.accent, 0.05));
            }
            b.fill(pad, top, width, 1, gui::mix(t.panel, t.stroke, 0.82));
            let cell = |i: usize| rect(pad + columns[i].0, top, columns[i].1, height);
            let r = cell(0);
            b.text(day, f, t.dim, rect(r.left, top, day_w, height), DT_LEFT | line);
            let x = r.left + day_w;
            let time_w = b.measure(time, f).cx + 2;
            b.text(time, f, t.text, rect(x, top, (r.right - x).max(0), height), DT_LEFT | DT_END_ELLIPSIS | line);
            if let Some(nights) = nights {
                let x = x + time_w + self.px(4.0);
                b.text(nights, f, t.dim, rect(x, top, (r.right - x).max(0), height), DT_LEFT | DT_END_ELLIPSIS | line);
            }
            let r = cell(1);
            let mut x = r.left;
            for (text, font, c, gap) in [(format!("{}%", s.from), f, t.text, 8.0), ("→".to_string(), f, t.dim, 8.0), (format!("{}%", s.to), f, t.text, 0.0)] {
                let width = b.measure(&text, font).cx + 2;
                b.text(&text, font, c, rect(x, top, width, height), DT_LEFT | line);
                x += width + self.px(gap);
            }
            b.text(&fmt_hours(s.secs() as f64 / 3600.0), f, t.text, cell(2), DT_RIGHT | DT_END_ELLIPSIS | line);
            let rate = session_rate(s);
            let c = if rate.is_some() { t.text } else { t.dim };
            b.text(rate.as_deref().unwrap_or("\u{2014}"), f, c, cell(3), DT_RIGHT | DT_END_ELLIPSIS | line);
            self.hits.add(rect(pad, top, width, height), id);
        }
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{CHARGING, START};

    const W: i32 = 1024;
    const H: i32 = 779;
    const HOUR: u64 = 3600;

    /// Six days: from 90 % down 1 % an hour, with a charge of three hours every 48 hours and the
    /// PC off for the first eight hours of each day.
    fn week() -> Vec<Point> {
        let now = history::now_secs();
        let mut level = 90.0_f64;
        let mut out: Vec<Point> = Vec::new();
        for i in 0..6 * 24 * 6_u64 {
            let t = now - 6 * 24 * HOUR + i * 600;
            let hour = i / 6;
            if hour % 24 < 8 {
                continue;
            }
            let charging = hour % 48 >= 20 && hour % 48 < 23;
            level = (level + if charging { 3.0 } else { -1.0 / 6.0 }).clamp(5.0, 100.0);
            let start = out.last().is_none_or(|p| t - p.t > 600);
            out.push(Point { t, level: level as u8, flags: u8::from(charging) * CHARGING | u8::from(start) * START });
        }
        out
    }

    fn panel(series: Vec<Point>) -> Dash {
        let mouse = DeviceStatus { key: "dev".into(), name: "Device".into(), kind: DeviceKind::Mouse, percent: 40, connected: true, ..Default::default() };
        let mut d = Dash::new(HWND::default(), mouse.clone(), String::new(), Theme::onyx(), 1.0, HISTORY_TAB);
        d.devices = (0..5).map(|i| (DeviceStatus { key: if i == 0 { "dev".into() } else { format!("other {i}") }, ..mouse.clone() }, String::new())).collect();
        d.series = series;
        d.reveal = Tween::new(1.0);
        d.recompute();
        d
    }

    fn paint(d: &mut Dash) -> Buffer {
        let mut b = Buffer::new(W, H).unwrap();
        d.paint(&mut b, W, H);
        b
    }

    #[test]
    fn the_section_has_the_design_measurements_and_ends_below_its_two_lists() {
        let mut d = panel(week());
        paint(&mut d);
        // spec/metrics.json, "history": graph, historyButtons, panel.
        let (plot, ..) = d.charts[0];
        let near = |got: i32, want: f32| (got as f32 - want).abs() <= 2.0;
        assert!(near(plot.left, 314.3) && near(plot.top, 339.5) && near(plot.right, 961.4) && near(plot.bottom - plot.top, 105.0), "{plot:?}");
        assert!(near(d.panel.bottom - d.panel.top, 300.4), "{:?}", d.panel);
        for id in [ID_SESSIONS, ID_SESSIONS + 1] {
            let r = d.hits.rect_of(id).unwrap();
            assert!(near(r.top, 479.5) && near(r.bottom, 518.0), "{r:?}");
        }
    }

    #[test]
    fn opening_the_lists_never_moves_the_chart() {
        let mut d = panel(week());
        paint(&mut d);
        let (chart, closed) = (d.charts[0].0, d.panel);
        let others = |d: &Dash| [ID_CLOSE, ID_DEVICE, ID_TAB, ID_TAB + 1, ID_RANGE, ID_SESSIONS, ID_SESSIONS + 1].map(|id| d.hits.rect_of(id).unwrap());
        let before = others(&d);
        for (click, open) in [(false, Some(false)), (true, Some(true)), (true, None), (false, Some(false)), (false, None)] {
            d.toggle_sessions(click);
            paint(&mut d);
            assert_eq!(d.sessions_open, open);
            assert_eq!(d.charts[0].0, chart, "the chart stays where it is and as high as it is");
            assert_eq!(others(&d), before);
            assert_eq!((d.panel.left, d.panel.top, d.panel.right), (closed.left, closed.top, closed.right));
            if open.is_some() {
                assert!(d.panel.bottom > closed.bottom && d.panel.bottom < H, "only downwards, and not out of the window");
            } else {
                assert_eq!(d.panel, closed, "no room is left for a closed list");
            }
        }
    }

    #[test]
    fn the_period_belongs_to_history_only() {
        let mut d = panel(week());
        for (i, (_, span)) in RANGES.iter().enumerate() {
            d.choose_period(i);
            paint(&mut d);
            let (_, from, to, _) = d.charts[0];
            assert_eq!(to - from, *span);
        }
        assert_eq!(RANGES.map(|(_, span)| span / 86_400), [1, 3, 7, 30]);
        // Battery always shows the last 24 hours; coming back finds the period that was chosen.
        d.set_tab(BATTERY_TAB);
        paint(&mut d);
        assert_eq!(d.charts[0].2 - d.charts[0].1, 86_400);
        d.set_tab(HISTORY_TAB);
        paint(&mut d);
        assert_eq!(d.range, 3);
        assert_eq!(d.charts[0].2 - d.charts[0].1, 30 * 86_400);
    }

    #[test]
    fn another_period_drops_the_pointer_and_entering_closes_the_lists() {
        let mut d = panel(week());
        paint(&mut d);
        let plot = d.charts[0].0;
        d.update_pointer(Some(POINT { x: plot.left + 40, y: plot.top + 10 }));
        assert_eq!(d.hover, Some(ID_CHART));
        d.choose_period(0);
        assert_eq!(d.hover, None);
        d.toggle_sessions(true);
        d.set_tab(BATTERY_TAB);
        d.set_tab(HISTORY_TAB);
        assert_eq!(d.sessions_open, None);
    }

    #[test]
    fn the_numbers_count_the_sessions_of_the_period() {
        let mut d = panel(week());
        let mut counts = Vec::new();
        for i in 0..RANGES.len() {
            d.choose_period(i);
            counts.push((d.sessions(true).len(), d.sessions(false).len()));
        }
        assert!(counts.windows(2).all(|c| c[0].0 <= c[1].0 && c[0].1 <= c[1].1), "{counts:?}");
        assert_eq!(counts[2], counts[3], "nothing older than a week is kept");
        assert_eq!(counts[3].0, 3);
        assert!(counts[0].1 < counts[2].1);
        // The newest comes first.
        let list = d.sessions(false);
        assert!(list.windows(2).all(|s| s[0].start > s[1].start));
        assert_eq!(panel(Vec::new()).sessions(true).len(), 0);
    }

    #[test]
    fn no_reading_one_reading_and_a_short_window_are_drawn_too() {
        let now = history::now_secs();
        for series in [Vec::new(), vec![Point { t: now - HOUR, level: 50, flags: START }]] {
            for open in [None, Some(true), Some(false)] {
                let mut d = panel(series.clone());
                d.sessions_open = open;
                paint(&mut d);
                assert_eq!(d.hits.rect_of(ID_CHART).is_some(), !series.is_empty());
                let mut b = Buffer::new(500, 320).unwrap();
                d.paint(&mut b, 500, 320);
            }
        }
    }

    #[test]
    fn periods_and_list_names_fit_in_every_language() {
        for s in [0.85_f32, 1.0, 1.5] {
            let px = |v: f32| (v * s).round() as i32;
            let mut b = Buffer::new(8, 8).unwrap();
            let mut fonts = Fonts::default();
            let (title, period, list) = (fonts.get(px(19.0), 600, Face::Text), fonts.get(px(12.0), 600, Face::Text), fonts.get(px(13.0), 600, Face::Text));
            for (code, source) in crate::i18n::BUILT_IN {
                let texts = crate::i18n::parse(source).texts;
                let periods: i32 = RANGES.iter().map(|(name, _)| b.measure(&texts[*name], period).cx + px(27.0)).sum();
                assert!(b.measure(&texts["History"], title).cx + periods + px(40.0) <= px(690.0), "{code}: periods at {s}");
                // Name, icon, number (three digits) and arrow of both lists.
                let lists: i32 = ["Charging history", "Discharge history"].iter().map(|name| b.measure(&texts[*name], list).cx + px(110.0)).sum();
                assert!(lists <= px(690.0), "{code}: lists at {s}");
            }
        }
    }

    /// `n` sessions on battery of half an hour each, two hours apart, the last one ending now.
    fn many(n: u64) -> Vec<Point> {
        let now = history::now_secs();
        (0..n)
            .flat_map(|i| {
                let start = now - (n - 1 - i) * 2 * HOUR - 1800;
                (0..=3).map(move |k| Point { t: start + k * 600, level: 80 - k as u8, flags: if k == 0 { START } else { 0 } })
            })
            .collect()
    }

    fn row(d: &Dash, i: u32) -> Option<RECT> {
        d.hits.rect_of(ID_SESSION_ROW + i)
    }

    #[test]
    fn times_name_the_day_the_nights_between_and_what_still_goes_on() {
        let now = history::now_secs();
        let noon = local_midnight(now) + 12 * HOUR;
        let day = |days: u64| local_midnight(noon - days * 24 * HOUR);
        let at = |t: u64| {
            let l = local(t);
            format!("{:02}:{:02}", l.hour, l.minute)
        };
        let today = day(0) + HOUR;
        assert_eq!(session_time(today, today + HOUR, false, noon), (tr("Today"), format!("{} – {}", at(today), at(today + HOUR)), None));
        assert_eq!(session_time(today, today + HOUR, true, noon), (tr("Today"), format!("{} – {}", at(today), tr("Now")), None));
        // Over one midnight, and over two.
        let (evening, morning) = (day(3) + 23 * HOUR, day(2) + 2 * HOUR);
        let over = session_time(evening, morning, false, noon);
        assert_eq!((over.0, over.2), (fmt_day(evening), Some(format!("+1 {}", tr("d")))));
        assert_eq!(session_time(day(5) + 23 * HOUR, day(3) + HOUR, false, noon).2, Some(format!("+2 {}", tr("d"))));
        // Nothing to add to a session that has no end yet.
        assert_eq!(session_time(evening, noon, true, noon).2, None);
    }

    #[test]
    fn a_session_of_moments_has_no_rate() {
        let session = |secs: u64, to| stats::Session { start: 1000, end: 1000 + secs, from: 85, to, completed: false };
        assert_eq!(session_rate(&session(22, 84)), None, "not 164 %/h");
        assert_eq!(session_rate(&session(3600, 84)), Some(fmt_rate(1.0)));
        assert_eq!(session_rate(&session(1800, 95)), Some(fmt_rate(20.0)));
    }

    #[test]
    fn only_the_newest_session_of_a_device_that_is_read_goes_on() {
        let now = history::now_secs();
        let p = |back: u64, level, flags| Point { t: now - back, level, flags };
        let on_battery = || vec![p(9000, 80, START), p(7000, 78, 0), p(3000, 70, START), p(1800, 69, 0), p(300, 68, 0)];
        let mut d = panel(on_battery());
        let list = d.sessions(false);
        assert_eq!(list.len(), 2);
        assert!(d.goes_on(&list[0], false) && !d.goes_on(&list[1], false));
        d.status.connected = false;
        assert!(!d.goes_on(&list[0], false), "disconnected");
        d.status.connected = true;
        d.status.charging = true;
        assert!(!d.goes_on(&list[0], false), "on power by now");
        // Not read for a while: what it did since is unknown.
        let old = panel(on_battery().into_iter().map(|p| Point { t: p.t - 2 * HOUR, ..p }).collect());
        assert!(!old.goes_on(&old.sessions(false)[0], false));
        // Charging, and charged up.
        let mut d = panel(vec![p(3000, 40, START | CHARGING), p(1500, 55, CHARGING), p(200, 60, CHARGING)]);
        d.status.charging = true;
        let charge = d.sessions(true)[0];
        assert!(d.goes_on(&charge, true));
        assert!(!d.goes_on(&stats::Session { completed: true, ..charge }, true));
    }

    #[test]
    fn a_long_list_scrolls_below_its_headings_and_nothing_else_moves() {
        let mut d = panel(many(40));
        d.choose_period(2);
        d.toggle_sessions(false);
        paint(&mut d);
        assert_eq!(d.sessions(false).len(), 40);
        assert!(d.panel_scroll_max > 0);
        assert!(d.panel.bottom < H);
        let fixed = |d: &Dash| (d.panel, d.charts[0].0, [ID_CLOSE, ID_DEVICE, ID_TAB, ID_RANGE, ID_SESSIONS, ID_SESSIONS_USE, ID_CHART].map(|id| d.hits.rect_of(id).unwrap()));
        let before = fixed(&d);
        assert!(row(&d, 0).is_some() && row(&d, 39).is_none());
        let first = row(&d, 0).unwrap();
        assert!(first.top > d.hits.rect_of(ID_SESSIONS).unwrap().bottom + 20, "the headings are above the rows");
        let over_list = POINT { x: first.left + 50, y: first.top + 5 };
        d.wheel(over_list, -120 * 100);
        paint(&mut d);
        assert_eq!(d.panel_scroll, d.panel_scroll_max);
        assert_eq!(fixed(&d), before);
        let last = row(&d, 39).expect("the oldest session can be reached");
        assert!(last.bottom <= d.panel.bottom && row(&d, 0).is_none());
        // Another list or period starts at its top.
        d.choose_period(3);
        assert_eq!(d.panel_scroll, 0);
        paint(&mut d);
        d.wheel(over_list, -120);
        assert!(d.panel_scroll > 0);
        d.toggle_sessions(true);
        assert_eq!(d.panel_scroll, 0);
    }

    #[test]
    fn the_panel_takes_the_height_of_its_rows() {
        let mut heights = Vec::new();
        for n in [0, 1, 2, 3] {
            let mut d = panel(many(n));
            d.choose_period(2);
            d.toggle_sessions(false);
            paint(&mut d);
            assert_eq!(d.panel_scroll_max, 0);
            assert_eq!((0..4).filter(|i| row(&d, *i).is_some()).count() as u64, n);
            heights.push(d.panel.bottom - d.panel.top);
        }
        assert_eq!(heights[2] - heights[1], heights[3] - heights[2]);
        assert!(heights[1] > 300 && heights[0] > 300);
    }

    #[test]
    fn pointing_at_a_row_singles_out_its_part_of_the_chart() {
        let mut d = panel(many(6));
        d.choose_period(0);
        d.reveal = Tween::new(1.0); // the new chart is drawn in by now
        d.toggle_sessions(false);
        let plain = paint(&mut d).px().to_vec();
        assert_eq!(d.spotlight(), None);
        let sessions = d.sessions(false);
        let r = row(&d, 2).unwrap();
        assert!(d.update_pointer(Some(POINT { x: r.left + 20, y: r.top + 8 })));
        assert_eq!(d.spotlight(), Some((sessions[2].start, sessions[2].end)));
        let lit = paint(&mut d).px().to_vec();
        assert_eq!(d.sessions(false), sessions, "only the picture changes");
        let (plot, from, to, _) = d.charts[0];
        let x = |t: u64| plot.left + ((plot.right - plot.left) as f64 * (t - from) as f64 / (to - from) as f64) as i32;
        let brightest = |px: &[u32], s: &stats::Session| {
            let middle = x((s.start + s.end) / 2);
            (plot.top..plot.bottom - 2).map(|y| px[(y * W + middle) as usize] & 0xFF).max().unwrap()
        };
        assert!(brightest(&lit, &sessions[2]).abs_diff(brightest(&plain, &sessions[2])) < 12, "as bright as before");
        for other in [0, 1, 3, 4] {
            assert!(brightest(&lit, &sessions[other]) + 60 < brightest(&plain, &sessions[other]), "session {other} steps back");
        }
        // Off the row again every session is back. (Compared by its brightness: the chart moves on
        // with the clock, so two pictures need not be equal to the pixel.)
        assert!(d.update_pointer(None));
        assert_eq!(d.spotlight(), None);
        let again = paint(&mut d).px().to_vec();
        assert!(sessions.iter().all(|s| brightest(&again, s).abs_diff(brightest(&plain, s)) < 12));
    }

    #[test]
    fn a_longer_period_is_suggested_only_when_it_shows_more() {
        let now = history::now_secs();
        let days_ago = |days: u64| (0..=3).map(move |k| Point { t: now - days * 24 * HOUR + k * 600, level: 80 - k as u8, flags: if k == 0 { START } else { 0 } });
        let mut d = panel(days_ago(5).collect());
        for (period, sessions, longer) in [(0, 0, true), (1, 0, true), (2, 1, false), (3, 1, false)] {
            d.choose_period(period);
            assert_eq!((d.sessions(false).len(), d.longer_shows_more(false)), (sessions, longer), "period {period}");
        }
        d.choose_period(0);
        assert!(!d.longer_shows_more(true), "there is no charge in any period");
    }

    #[test]
    fn the_table_fits_in_every_language() {
        for s in [0.85_f32, 1.0, 1.5] {
            let px = |v: f32| (v * s).round() as i32;
            let mut b = Buffer::new(8, 8).unwrap();
            let mut fonts = Fonts::default();
            let (head, text) = (fonts.get(px(11.0), 400, Face::Text), fonts.get(px(12.0), 400, Face::Text));
            let widths = columns(px(690.0), px(10.0)).map(|(_, width)| width);
            for (code, source) in crate::i18n::BUILT_IN {
                let t = crate::i18n::parse(source).texts;
                let mut fits = |text: &str, font, width: i32| {
                    let needs = b.measure(text, font).cx;
                    assert!(needs <= width, "{code} at {s}: {text:?} needs {needs} of {width}");
                };
                for (name, width) in ["Session", "Battery level", "Duration", "Avg. rate"].iter().zip(widths) {
                    fits(&t[*name], head, width);
                }
                let date = crate::i18n::fill(&t["{month} {day}"], &[("month", &t["Sep"]), ("day", "28")]);
                let day = if date.chars().count() > t["Today"].chars().count() { &date } else { &t["Today"] };
                fits(&format!("{day}   22:52 – 02:25 +1 {}", t["d"]), text, widths[0]);
                fits(&format!("{day}   22:52 – {}", t["Now"]), text, widths[0]);
                fits(&format!("23 {} 59 {}", t["h"], t["min"]), text, widths[2]);
            }
        }
    }
}
