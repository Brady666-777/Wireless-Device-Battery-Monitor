//! The Battery section: the charge and its state, the last 24 hours, six figures from the measured
//! history and, folded away, how they are made. The section takes the panel's usual height; what
//! does not fit (the opened explanation) scrolls inside the panel.
use super::controls::Sign;
use super::*;

const DAY: u64 = 24 * 3600;
/// Lowest and highest the chart gets; between them it takes the height the texts leave.
const MIN_CHART: f32 = 85.0;
const CHART: f32 = 114.0;
const MAX_CHART: f32 = 300.0;
/// From the top of the content to the chart, between the chart and the figures (the time axis),
/// and the line that opens the explanation, with what is around them.
const CHART_TOP: f32 = 94.8;
const AXIS: f32 = 37.6;
const ROW_GAP: f32 = 8.0;
const METHOD_GAP: f32 = 12.0;
const METHOD: f32 = 35.0;
/// Left free below the content.
pub(super) const BELOW: f32 = 3.0;

/// One of the six figures. `value` is None while too little was measured; the note then says what
/// is missing.
struct Figure {
    sign: Sign,
    title: String,
    value: Option<String>,
    note: String,
}

fn px(v: f32, s: f32) -> i32 {
    (v * s).round() as i32
}

/// Everything above, between and below the chart and the two rows of figures.
fn fixed_height(s: f32) -> i32 {
    [CHART_TOP, AXIS, ROW_GAP, METHOD_GAP, METHOD, BELOW].into_iter().map(|v| px(v, s)).sum()
}

fn figure_fonts(fonts: &mut Fonts, s: f32) -> (HFONT, HFONT, HFONT) {
    (fonts.get(px(12.0, s), 600, Face::Text), fonts.get(px(21.0, s), 600, Face::Text), fonts.get(px(11.5, s), 400, Face::Text))
}

/// Width for the title (beside its icon) and the note in a cell.
fn figure_room(cell_w: i32, s: f32) -> (i32, i32) {
    let room = (cell_w - 2 * px(11.0, s)).max(1);
    ((room - px(27.0, s)).max(1), room)
}

/// Heights of the titles and the notes in a row: as its longest texts need, so that the values and
/// notes of its three figures line up.
struct Row {
    title: i32,
    note: i32,
}

impl Row {
    fn height(&self, s: f32) -> i32 {
        self.title + self.note + px(25.0, s) + 2 * px(4.0, s) + 2 * px(10.0, s)
    }
}

/// The two rows for three (title, note) each.
fn rows_of(b: &mut Buffer, fonts: &mut Fonts, s: f32, cell_w: i32, cells: &[(String, String)]) -> [Row; 2] {
    let (title_f, _, note_f) = figure_fonts(fonts, s);
    let (title_w, note_w) = figure_room(cell_w, s);
    [0, 3].map(|first| {
        let row = &cells[first..first + 3];
        let title = row.iter().map(|(title, _)| b.wrapped_height(title, title_f, title_w)).max().unwrap_or(0).max(px(21.0, s));
        let note = row.iter().map(|(_, note)| b.wrapped_height(note, note_f, note_w)).max().unwrap_or(0);
        Row { title, note }
    })
}

/// Titles and notes of a device that has been used and charged, as `text` words them.
fn usual_texts(text: impl Fn(&str) -> String) -> [(String, String); 6] {
    [
        (n_("Average battery life"), n_("Full to empty. Measured on battery: {time}, sessions: {count}.")),
        (n_("Estimated time left"), n_("On battery, at {rate} (average).")),
        (n_("Average discharge rate"), n_("Average drop while on battery.")),
        (n_("Average charge rate"), n_("Percent gained per hour. Charging sessions: {count}.")),
        (n_("Full charge (0 → 100%)"), n_("Estimated from the average charge rate.")),
        (n_("Average charging session"), n_("Last charge ended {when}.")),
    ]
    .map(|(title, note)| {
        let values = [("time", "2 d 17 h"), ("count", "28"), ("rate", "0.7 %/h"), ("when", "Wed 04:21")];
        (text(title), crate::i18n::fill(&text(note), &values))
    })
}

/// Height of the panel that shows the section with the chart at the design's height: languages
/// with longer texts need a little more.
fn height_for(s: f32, texts: &[(String, String)]) -> i32 {
    let Some(mut b) = Buffer::new(1, 1) else { return px(515.5, s) };
    let rows = rows_of(&mut b, &mut Fonts::default(), s, px(224.7, s), texts);
    2 * px(PANEL_INSET, s) + fixed_height(s) + rows[0].height(s) + rows[1].height(s) + px(CHART, s)
}

/// That height in the current language.
pub(super) fn usual_height(s: f32) -> i32 {
    height_for(s, &usual_texts(tr))
}

impl Dash {
    pub(super) fn toggle_method(&mut self) {
        self.method_open = !self.method_open;
        self.panel_reveal = self.method_open;
        self.hits.clear();
        self.hover = None;
        self.invalidate();
    }

    /// The six figures, in reading order.
    fn figures(&self) -> [Figure; 6] {
        let now = history::now_secs();
        let st = &self.stats;
        let figure = |sign, title: &str, value: Option<String>, known: String, missing: &str| {
            let note = if value.is_some() { known } else { tr(missing) };
            Figure { sign, title: tr(title), value, note }
        };
        let no_use = n_("Needs an hour on battery and a 5% drop.");
        let no_charge = if st.last_charged.is_some() { n_("Needs a measured charge of 5% or more.") } else { n_("No charge recorded in the last 30 days.") };
        let (sessions, secs) = self.counted_discharges();
        let (left, left_note) = self.time_left();
        let measured = [("time", fmt_hours(secs as f64 / 3600.0)), ("count", sessions.to_string())];
        [
            figure(
                Sign::Outline(&BATTERY_ICON),
                n_("Average battery life"),
                st.battery_life_h.map(fmt_hours),
                trf("Full to empty. Measured on battery: {time}, sessions: {count}.", &measured.each_ref().map(|(k, v)| (*k, v.as_str()))),
                no_use,
            ),
            Figure { sign: Sign::Glyph('\u{E916}'), title: tr("Estimated time left"), value: left, note: left_note },
            figure(Sign::Glyph('\u{E9D2}'), n_("Average discharge rate"), st.discharge_rate.map(fmt_rate), tr("Average drop while on battery."), no_use),
            figure(
                Sign::Glyph('\u{E945}'),
                n_("Average charge rate"),
                st.charge_rate.map(fmt_rate),
                trf("Percent gained per hour. Charging sessions: {count}.", &[("count", &self.counted_charges().to_string())]),
                no_charge,
            ),
            figure(
                Sign::Outline(&CHARGING_BATTERY_ICON),
                n_("Full charge (0 → 100%)"),
                st.full_charge_h.map(fmt_hours),
                tr("Estimated from the average charge rate."),
                no_charge,
            ),
            figure(
                Sign::Glyph('\u{E823}'),
                n_("Average charging session"),
                st.avg_charge_session_h.map(fmt_hours),
                st.last_charged.map(|t| trf("Last charge ended {when}.", &[("when", &fmt_when(t, now))])).unwrap_or_default(),
                no_charge,
            ),
        ]
    }

    /// Draws the section from `y` on and returns where it ends.
    pub(super) fn battery_tab(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32) -> i32 {
        let s = self.s;
        let figures = self.figures();
        let gap = px(ROW_GAP, s);
        let cell_w = (w - 2 * pad - 2 * gap) / 3;
        let cells: Vec<(String, String)> = figures.iter().map(|f| (f.title.clone(), f.note.clone())).collect();
        let rows = rows_of(b, &mut self.fonts, s, cell_w, &cells);
        // The chart takes what the texts leave of the panel.
        let chart_h = (b.size().1 - fixed_height(s) - rows[0].height(s) - rows[1].height(s)).clamp(px(MIN_CHART, s), px(MAX_CHART, s));

        self.battery_summary(b, pad, y + px(13.0, s), w);
        let plot = RECT { left: pad + px(37.0, s), top: y + px(CHART_TOP, s), right: w - pad - px(6.0, s), bottom: y + px(CHART_TOP, s) + chart_h };
        if self.two_charts() {
            // Earbuds: one chart per bud.
            let middle = (plot.left + plot.right) / 2;
            self.day_chart(b, RECT { right: middle - px(14.0, s), ..plot }, 1, Some("L"));
            self.day_chart(b, RECT { left: middle + px(14.0, s), ..plot }, 2, Some("R"));
        } else {
            self.day_chart(b, plot, 0, None);
        }

        let mut top = plot.bottom + px(AXIS, s);
        for (row, figures) in rows.iter().zip(figures.chunks(3)) {
            for (i, figure) in figures.iter().enumerate() {
                let x = pad + i as i32 * (cell_w + gap);
                self.draw_figure(b, rect(x, top, cell_w, row.height(s)), figure, row);
            }
            top += row.height(s) + gap;
        }
        self.method(b, pad, top - gap + px(METHOD_GAP, s), w)
    }

    /// The charge with the device's state, name and connection; on the right the period and the
    /// last charge.
    fn battery_summary(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32) {
        let t = self.theme;
        let s = self.s;
        let d = self.status.clone();
        let line = DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
        let (head, sub) = (px(45.4, s), px(17.4, s));

        let small = self.fonts.get(px(12.0, s), 400, Face::Text);
        let charged = if let Some(at) = d.measured_at.filter(|_| d.awaiting_report) {
            trf("measured {age}", &[("age", &fmt_ago(at, history::now_secs()))])
        } else if d.has_live_state() && (d.charging || d.is_charging_estimated()) {
            tr("Connected to power")
        } else {
            match self.stats.last_charged {
                Some(at) => trf("Last charged {when}", &[("when", &fmt_ago(at, history::now_secs()))]),
                None => tr("No charge recorded in the last 30 days."),
            }
        };
        let period = tr("Last 24 hours");
        let right_w = (b.measure(&charged, small).cx.max(b.measure(&period, small).cx) + 2).min((w - 2 * pad) / 2);
        let right = w - pad - right_w;
        b.text(&period, small, t.text, rect(right, y + px(12.7, s), right_w, sub), DT_RIGHT | line);
        b.text(&charged, small, t.dim, rect(right, y + px(32.7, s), right_w, sub), DT_RIGHT | line);

        let f = self.fonts.get(px(32.0, s), 600, Face::Text);
        let charge = device_tiles::charge_text(&d);
        let low = crate::settings::is_low(&d, crate::settings::threshold(SETTINGS_KEY, &d.key));
        let c = if !d.connected || d.awaiting_report { t.faint } else if low { t.red } else { t.text };
        let charge_w = b.measure(&charge, f).cx;
        b.text(&charge, f, c, rect(pad, y, charge_w + 2, head), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        let c = if d.has_live_state() { t.accent } else { t.dim };
        let x = pad + charge_w + px(9.0, s);
        b.circle(x as f32 + 3.5 * s, (y + head / 2) as f32, 3.5 * s, c, 1.0);
        let x = x + px(13.0, s);
        b.text(&tr(state_label(&d)), small, c, rect(x, y, (right - x).max(0), head), DT_LEFT | line);

        let mut about = d.name.clone();
        let buds = d.buds.filter(|_| d.connected).and_then(|buds| buds.levels());
        for part in [Some(tr(&d.via)).filter(|_| !d.via.is_empty()), buds].into_iter().flatten() {
            about = format!("{about} · {part}");
        }
        b.text(&about, small, t.dim, rect(pad, y + head, (right - pad - px(12.0, s)).max(0), sub), DT_LEFT | line);
    }

    /// The last 24 hours of one series. `name` marks one of two charts side by side.
    fn day_chart(&mut self, b: &mut Buffer, plot: RECT, which: u8, name: Option<&'static str>) {
        let to = history::now_secs();
        let look = charts::Look { which, from: to - DAY, to, levels: which != 2, power: false, line: 2.1, fill: 0.34, ends: false, name, spotlight: None };
        self.draw_chart(b, plot, &look);
    }

    fn draw_figure(&mut self, b: &mut Buffer, r: RECT, figure: &Figure, row: &Row) {
        let t = self.theme;
        let s = self.s;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let (fill, stroke) = if t.dark { (gui::mix(t.panel, t.text, 0.05), gui::mix(t.panel, t.text, 0.11)) } else { (gui::mix(t.panel, t.text, 0.04), t.stroke) };
        b.card(r.left as f32, r.top as f32, w as f32, h as f32, 13.0 * s, fill, stroke);
        let (title_f, value_f, note_f) = figure_fonts(&mut self.fonts, s);
        let (title_w, note_w) = figure_room(w, s);
        let (x, y) = (r.left + px(11.0, s), r.top + px(10.0, s));

        // The icon on its tinted square; a long title takes a second line beside it.
        let tile = px(21.0, s);
        let title_h = b.wrapped_height(&figure.title, title_f, title_w);
        b.rrect(x as f32, y as f32, tile as f32, tile as f32, 6.0 * s, t.accent, 0.12);
        match figure.sign {
            Sign::Glyph(glyph) => {
                let f = self.fonts.get(px(13.0, s), 400, Face::Icons);
                b.text(&glyph.to_string(), f, t.accent, rect(x, y, tile, tile), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            Sign::Outline(icon) => {
                let size = 14.0 * s;
                let at = (tile as f32 - size) / 2.0;
                draw_outline(b, icon, x as f32 + at, y as f32 + at, size, 1.85, t.accent);
            }
        }
        b.text(&figure.title, title_f, t.text, rect(x + px(27.0, s), y + ((tile - title_h) / 2).max(0), title_w, title_h), DT_LEFT | DT_WORDBREAK);
        let value = rect(x, y + row.title + px(4.0, s), note_w, px(25.0, s));
        let (text, c) = figure.value.as_ref().map_or(("\u{2014}", t.dim), |v| (v.as_str(), t.text));
        b.text(text, value_f, c, value, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        b.text(&figure.note, note_f, t.dim, rect(x, value.bottom + px(4.0, s), note_w, row.note), DT_LEFT | DT_WORDBREAK);
    }

    /// "Copy diagnostics" and, for a device that is away, "Delete device...", at the right end of
    /// the row `h` high at `y`. Returns where they start.
    fn device_buttons(&mut self, b: &mut Buffer, right: i32, y: i32, h: i32) -> i32 {
        if self.status.is_system() || self.status.key.is_empty() {
            return right;
        }
        let t = self.theme;
        let s = self.s;
        let f = self.fonts.get(px(12.0, s), 600, Face::Text);
        let (y, h) = (y + (h - px(28.0, s)) / 2, px(28.0, s));
        let copied = match self.diagnostics_copied {
            Some(true) => tr("Diagnostics copied."),
            _ => tr("Copy diagnostics"),
        };
        let mut buttons = vec![(ID_COPY_DIAGNOSTICS, copied, t.text)];
        if !self.status.connected || self.status.asleep {
            buttons.push((ID_DELETE_DEVICE, tr("Delete device..."), t.red));
        }
        let mut x = right;
        for (id, label, c) in buttons {
            let w = b.measure(&label, f).cx + px(22.0, s);
            x -= w;
            let fill = if self.hover == Some(id) { t.card_hover } else { t.card };
            b.card(x as f32, y as f32, w as f32, h as f32, 9.0 * s, fill, t.stroke);
            b.text(&label, f, c, rect(x, y, w, h), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            self.hits.add(rect(x, y, w, h), id);
            x -= px(8.0, s);
        }
        x
    }

    /// "How these figures are made": the line that opens it and, opened, the explanation with what
    /// is known about the device.
    fn method(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32) -> i32 {
        let t = self.theme;
        let s = self.s;
        let h = px(METHOD, s);
        let width = w - 2 * pad;
        let c = if self.hover == Some(ID_METHOD) { t.text } else { t.dim };
        let icons = self.fonts.get(px(15.0, s), 400, Face::Icons);
        let f = self.fonts.get(px(12.0, s), 600, Face::Text);
        let line = DT_VCENTER | DT_SINGLELINE;
        let icon = px(15.0, s);
        let x = pad + px(2.0, s);
        b.text("\u{E946}", icons, c, rect(x, y, icon, h), DT_CENTER | line);
        let label = tr("How these figures are made");
        let label_w = b.measure(&label, f).cx + 2;
        let x = x + icon + px(8.0, s);
        b.text(&label, f, c, rect(x, y, label_w, h), DT_LEFT | line);
        let chevrons = self.fonts.get(px(11.0, s), 400, Face::Icons);
        let chevron = if self.method_open { "\u{E70E}" } else { "\u{E70D}" };
        b.text(chevron, chevrons, c, rect(x + label_w + px(8.0, s), y, px(13.0, s), h), DT_CENTER | line);
        let left = self.device_buttons(b, w - pad, y, h);
        self.hits.add(rect(pad, y, left - pad, h), ID_METHOD);
        let mut y = y + h;
        if !self.method_open {
            return y;
        }

        let now = history::now_secs();
        let f = self.fonts.get(px(12.0, s), 400, Face::Text);
        let (readings, time) = (self.stats.readings.to_string(), fmt_hours(self.stats.monitored_secs as f64 / 3600.0));
        let measured = match self.stats.first_reading {
            Some(at) => trf("{count} readings over {time} of monitoring since {when}.", &[("count", &readings), ("time", &time), ("when", &fmt_when(at, now))]),
            None => trf("{count} readings over {time} of monitoring.", &[("count", &readings), ("time", &time)]),
        };
        let rules = tr(
            "Only measured stretches count: time when BatteryHub was not running, the PC was off or the device was disconnected is left out, and nothing is filled in between readings. Sessions shorter than 30 minutes on battery or 5 minutes on power, or charges under 5%, are not used for averages.",
        );
        let odd = tr(
            "A sudden jump of the level (more than 10% at once on a device that usually moves in small steps) is not counted as use. With three sessions or more, one that drains over three times faster or slower than usual is left out. When the rest still differs a lot, the time left is given with its range.",
        );
        for (text, c, after) in [(measured, t.text, 6.0), (rules, t.dim, 6.0), (odd, t.dim, 14.0)] {
            let height = b.wrapped_height(&text, f, width);
            b.text(&text, f, c, rect(pad + px(3.0, s), y, width - px(3.0, s), height), DT_LEFT | DT_WORDBREAK);
            y += height + px(after, s);
        }

        let title = self.fonts.get(px(12.0, s), 600, Face::Text);
        b.text(&tr("Device information"), title, t.text, rect(pad + px(3.0, s), y, width, px(20.0, s)), DT_LEFT | line);
        y += px(24.0, s);
        let rows = self.info_rows(now);
        let label_w = rows.iter().map(|(label, _)| b.measure(label, f).cx).max().unwrap_or(0) + px(2.0, s);
        let grid = InfoGrid::new(width, label_w, px(8.0, s), px(84.0, s));
        let row_h = px(22.0, s);
        for (i, (label, value)) in rows.iter().enumerate() {
            let x = pad + px(3.0, s) + (i % grid.columns) as i32 * grid.cell_width;
            let (label_r, value_r) = grid.text_rects(x, y + (i / grid.columns) as i32 * row_h, row_h);
            b.text(label, f, t.dim, label_r, DT_LEFT | DT_END_ELLIPSIS | line);
            b.text(value, f, t.text, value_r, DT_LEFT | DT_END_ELLIPSIS | line);
        }
        y + rows.len().div_ceil(grid.columns) as i32 * row_h + px(12.0, s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{CHARGING, START};

    const W: i32 = 1024;
    const H: i32 = 779;

    fn device(kind: DeviceKind, percent: i32) -> DeviceStatus {
        DeviceStatus { key: "dev".into(), name: "Device".into(), kind, percent, connected: true, via: "Razer receiver".into(), ..Default::default() }
    }

    /// Readings every ten minutes of the last 24 hours, 1 % down every hour from `from`.
    fn day(from: u8) -> Vec<Point> {
        let now = history::now_secs();
        (0..=144_u64).map(|i| Point { t: now - (144 - i) * 600, level: from - (i / 6) as u8, flags: if i == 0 { START } else { 0 } }).collect()
    }

    fn panel(status: DeviceStatus, series: Vec<Point>) -> Dash {
        // Five devices, as in the design: the tiles are 146.6 high.
        let mut d = Dash::new(HWND::default(), status.clone(), String::new(), Theme::onyx(), 1.0, BATTERY_TAB);
        d.devices = (0..5).map(|i| (DeviceStatus { key: if i == 0 { "dev".into() } else { format!("other {i}") }, ..status.clone() }, String::new())).collect();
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
    fn chart_and_six_figures_are_in_view_at_the_usual_height() {
        for (status, series) in [
            (device(DeviceKind::Mouse, 30), day(54)),
            (device(DeviceKind::Mouse, 30), Vec::new()),
            (DeviceStatus { charging: true, ..device(DeviceKind::Gamepad, 62) }, day(54)),
            (DeviceStatus { connected: false, ..device(DeviceKind::Headset, 0) }, day(24)),
        ] {
            let mut d = panel(status, series);
            paint(&mut d);
            assert_eq!(d.panel_scroll_max, 0, "nothing to scroll to while the explanation is closed");
            let method = d.hits.rect_of(ID_METHOD).unwrap();
            assert!(method.bottom <= d.panel.bottom && method.left >= d.panel.left);
            if d.series.is_empty() {
                assert!(d.hits.rect_of(ID_CHART).is_none(), "no readings, nothing to point at");
                continue;
            }
            let (plot, from, to, _) = d.charts[0];
            // spec/metrics.json, "graph": [314.3, 338.4, 647.1, 114].
            assert!((plot.left - 314).abs() <= 2 && (plot.top - 338).abs() <= 2 && (plot.right - 961).abs() <= 2, "{plot:?}");
            assert!((85..=160).contains(&(plot.bottom - plot.top)), "{plot:?}");
            assert_eq!(to - from, DAY);
            assert_eq!(d.hits.rect_of(ID_CHART), Some(plot));
        }
    }

    #[test]
    fn the_explanation_opens_below_and_scrolls_inside_the_panel_only() {
        let mut d = panel(device(DeviceKind::Mouse, 30), day(54));
        paint(&mut d);
        let fixed = |d: &Dash| [ID_CLOSE, ID_DEVICE, ID_DEVICE + 4, ID_TAB, ID_TAB + 1].map(|id| d.hits.rect_of(id).unwrap());
        let (before, panel_before) = (fixed(&d), d.panel);
        d.toggle_method();
        paint(&mut d);
        assert!(d.panel_scroll_max > 0);
        assert_eq!(d.panel_scroll, d.panel_scroll_max, "the opened text is in view");
        assert_eq!((fixed(&d), d.panel), (before, panel_before));
        assert!(d.hits.rect_of(ID_METHOD).is_some());
        // The wheel over the panel goes back up.
        let middle = POINT { x: (d.panel.left + d.panel.right) / 2, y: (d.panel.top + d.panel.bottom) / 2 };
        d.wheel(middle, 120 * 50);
        paint(&mut d);
        assert_eq!(d.panel_scroll, 0);
        assert_eq!(fixed(&d), before);
        d.toggle_method();
        paint(&mut d);
        assert_eq!((d.panel_scroll, d.panel_scroll_max), (0, 0));
    }

    #[test]
    fn six_figures_in_reading_order_and_every_dash_says_why() {
        let names = ["Average battery life", "Estimated time left", "Average discharge rate", "Average charge rate", "Full charge (0 → 100%)", "Average charging session"];
        let none = panel(device(DeviceKind::Mouse, 30), Vec::new()).figures();
        assert_eq!(none.iter().map(|f| f.title.clone()).collect::<Vec<_>>(), names.map(tr));
        assert!(none.iter().all(|f| f.value.is_none() && !f.note.is_empty()));
        // 24 h on battery at 1 %/h.
        let some = panel(device(DeviceKind::Mouse, 30), day(54)).figures();
        assert_eq!(some[0].value, Some(fmt_hours(100.0)));
        assert_eq!(some[1].value, Some(fmt_hours(30.0)));
        assert_eq!(some[2].value, Some(fmt_rate(1.0)));
        assert!(some[3..].iter().all(|f| f.value.is_none() && !f.note.is_empty()));
        // Charging 20 % in an hour: the three figures about power.
        let now = history::now_secs();
        let charge = (0..=6_u64).map(|i| Point { t: now - 7200 + i * 600, level: 40 + (i * 20 / 6) as u8, flags: CHARGING | if i == 0 { START } else { 0 } }).collect();
        let power = panel(device(DeviceKind::Mouse, 60), charge).figures();
        assert_eq!(power[3].value, Some(fmt_rate(20.0)));
        assert_eq!(power[4].value, Some(fmt_hours(5.0)));
        assert_eq!(power[5].value, Some(fmt_hours(1.0)));
    }

    #[test]
    fn the_chart_leaves_gaps_open() {
        let now = history::now_secs();
        let part = |a: u64, b: u64, level: u8| (a..=b).map(move |h| Point { t: now - DAY + h * 3600, level, flags: if h == a { START } else { 0 } });
        let mut d = panel(device(DeviceKind::Mouse, 60), part(0, 6, 80).chain(part(18, 24, 60)).collect());
        let mut b = paint(&mut d);
        let (plot, ..) = d.charts[0];
        let y = |level: i32| plot.bottom - (plot.bottom - plot.top) * level / 100;
        let x = |h: i32| plot.left + (plot.right - plot.left) * h / 24;
        let px = b.px();
        let bright = |x: i32, y: i32| (y - 2..=y + 2).any(|y| px[(y * W + x) as usize] & 0xFF > 0x90);
        assert!(bright(x(3), y(80)) && bright(x(21), y(60)));
        for h in 8..=16 {
            assert!((0..=100).all(|level| !bright(x(h) + 9, y(level))), "nothing at hour {h}");
        }
    }

    #[test]
    fn both_buds_keep_their_own_chart() {
        let mut d = panel(device(DeviceKind::Earbuds, 70), day(80));
        d.series_l = day(80);
        d.series_r = day(60);
        paint(&mut d);
        assert_eq!(d.charts.iter().map(|c| c.3).collect::<Vec<_>>(), [1, 2]);
        assert!(d.charts[0].0.right < d.charts[1].0.left);
        assert!(d.hits.rect_of(ID_CHART).is_some() && d.hits.rect_of(ID_CHART + 1).is_some());
    }

    #[test]
    fn the_window_opens_high_enough_for_the_chart_in_every_language() {
        for s in [0.85_f32, 1.0, 1.5] {
            let mut b = Buffer::new(8, 8).unwrap();
            let mut fonts = Fonts::default();
            let mut heights = Vec::new();
            for (code, source) in crate::i18n::BUILT_IN {
                let texts = crate::i18n::parse(source).texts;
                let text = |key: &str| texts[key].clone();
                let usual = usual_texts(text);
                let panel = height_for(s, &usual);
                heights.push(panel);
                let needs = "Needs an hour on battery and a 5% drop.";
                let charge = "Needs a measured charge of 5% or more.";
                let notes = [needs, "Shown from the first 1% drop measured on battery.", needs, charge, charge, charge];
                let unknown: Vec<(String, String)> = usual.iter().zip(notes).map(|((title, _), note)| (title.clone(), text(note))).collect();
                for (cells, least) in [(&usual[..], CHART), (&unknown[..], MIN_CHART)] {
                    let rows = rows_of(&mut b, &mut fonts, s, px(224.7, s), cells);
                    let chart = panel - 2 * px(PANEL_INSET, s) - fixed_height(s) - rows[0].height(s) - rows[1].height(s);
                    assert!(chart >= px(least, s), "{code} at {s}: {chart} px are left for the chart");
                }
            }
            // About the design's 515.5, never a tower.
            assert!(heights.iter().all(|h| (px(490.0, s)..=px(580.0, s)).contains(h)), "{s}: {heights:?}");
        }
    }
}
