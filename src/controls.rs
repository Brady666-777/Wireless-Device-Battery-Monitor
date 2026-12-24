//! What the settings are made of: a line with a name, segments to pick one of a few values,
//! sliders, switches and the question mark that explains a setting. They only draw and register
//! where they are; what a click does stays with the setting.
use super::*;

/// An icon: from the icon font, or drawn where that has no thin one.
pub(super) enum Sign {
    Glyph(char),
    Outline(&'static [&'static [(f32, f32)]]),
}

pub(super) const LIFT_ICON: [&[(f32, f32)]; 3] = [&[(6.0, 9.0), (12.0, 3.0), (18.0, 9.0)], &[(12.0, 3.0), (12.0, 17.0)], &[(5.0, 21.0), (19.0, 21.0)]];
pub(super) const LANDING_ICON: [&[(f32, f32)]; 3] = [&[(6.0, 11.0), (12.0, 17.0), (18.0, 11.0)], &[(12.0, 17.0), (12.0, 3.0)], &[(5.0, 21.0), (19.0, 21.0)]];

/// Segments next to each other: how wide each is, how many fit in a row, and whether they fit
/// beside the setting's name (else they go below it).
struct Fit {
    width: i32,
    per_row: i32,
    beside: bool,
}

/// `count` segments at least `width` wide: in one row beside the name, in one below it, or in as
/// many rows as it takes. Never narrower than their texts.
fn fit(count: i32, width: i32, gap: i32, beside: i32, full: i32) -> Fit {
    let row = |n: i32| n * width + (n - 1) * gap;
    if row(count) <= beside {
        return Fit { width, per_row: count, beside: true };
    }
    let per_row = ((full + gap) / (width + gap)).clamp(1, count.max(1));
    Fit { width: ((full - (per_row - 1) * gap) / per_row).max(1), per_row, beside: false }
}

/// A slider from `from` to `to` around the height `cy`, its knob at `knob`. `on`: it can be moved.
#[allow(clippy::too_many_arguments)]
pub(super) fn slider(b: &mut Buffer, t: &Theme, s: f32, (from, to): (i32, i32), cy: f32, knob: f32, held: bool, on: bool) {
    let thick = 5.0 * s;
    let fill = if on { t.accent } else { t.faint };
    b.rrect(from as f32, cy - thick / 2.0, (to - from) as f32, thick, thick / 2.0, gui::mix(t.panel, t.dim, 0.24), 1.0);
    if knob > from as f32 {
        b.rrect(from as f32, cy - thick / 2.0, knob - from as f32, thick, thick / 2.0, fill, 1.0);
    }
    let radius = if held { 8.0 } else { 7.5 } * s;
    let (rim, face) = if t.dark { (gui::mix(t.panel, t.stroke, 0.5), radius) } else { (fill, radius - 1.0) };
    b.circle(knob, cy, radius + 1.0, rim, 1.0);
    let white = crate::ui::rgb(0xFA, 0xF9, 0xF6);
    b.circle(knob, cy, face, if on { white } else { gui::mix(t.panel, t.dim, 0.7) }, 1.0);
}

/// A switch of `w` x `h` with its upper left corner at (x, y).
#[allow(clippy::too_many_arguments)]
pub(super) fn switch(b: &mut Buffer, t: &Theme, x: f32, y: f32, w: f32, h: f32, on: bool, hover: bool) {
    switch_at(b, t, x, y, w, h, if on { 1.0 } else { 0.0 }, hover);
}

/// The same on its way: `at` from 0 (off) to 1 (on).
#[allow(clippy::too_many_arguments)]
pub(super) fn switch_at(b: &mut Buffer, t: &Theme, x: f32, y: f32, w: f32, h: f32, at: f32, hover: bool) {
    let off = if hover { t.button_hover } else if t.dark { gui::mix(t.panel, t.dim, 0.2) } else { t.stroke };
    b.rrect(x, y, w, h, h / 2.0, gui::mix(off, t.accent, at), 1.0);
    let knob = h / 2.0 - h / 6.5;
    b.circle(x + h / 2.0 + (w - h) * at, y + h / 2.0, knob, gui::mix(t.dim, t.deep, at), 1.0);
}

impl Dash {
    /// The icon and name of a setting in a line `h` high, and under the name in small letters what
    /// is going on with it. Returns where the name ends.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn setting_name(&mut self, b: &mut Buffer, x: i32, y: i32, h: i32, room: i32, sign: &Sign, name: &str, state: Option<&str>) -> i32 {
        let t = self.theme;
        let size = self.px(16.0);
        let line = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
        match sign {
            Sign::Glyph(glyph) => {
                let f = self.fonts.get(self.px(15.0), 400, Face::Icons);
                b.text(&glyph.to_string(), f, t.dim, rect(x, y, size, h), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            Sign::Outline(icon) => draw_outline(b, icon, x as f32, (y + (h - size) / 2) as f32, size as f32, 1.75, t.dim),
        }
        let f = self.fonts.get(self.px(13.0), 600, Face::Text);
        let x = x + self.px(26.0);
        let room = (room - self.px(26.0)).max(0);
        let width = (b.measure(name, f).cx + 2).min(room);
        match state {
            None => b.text(name, f, t.text, rect(x, y, width, h), line),
            Some(state) => {
                let small = self.fonts.get(self.px(11.0), 400, Face::Text);
                let middle = y + h / 2;
                b.text(name, f, t.text, rect(x, middle - self.px(18.0), width, self.px(19.0)), line);
                b.text(state, small, t.dim, rect(x, middle + self.px(1.0), room, self.px(15.0)), line);
            }
        }
        x + width
    }

    /// How wide each of the segments for `labels` is when they need not be alike.
    pub(super) fn segment_widths(&mut self, b: &mut Buffer, labels: &[String], min_width: f32) -> Vec<i32> {
        let f = self.fonts.get(self.px(12.0), 600, Face::Text);
        labels.iter().map(|label| (b.measure(label, f).cx + self.px(20.0)).max(self.px(min_width))).collect()
    }

    /// How wide a row of segments is.
    pub(super) fn segment_row_width(&self, widths: &[i32]) -> i32 {
        widths.iter().sum::<i32>() + (widths.len() as i32 - 1) * self.px(2.0) + 2 * self.px(3.0)
    }

    /// Segments in one row from (x, y) on, each as wide as `widths` says. Returns where they end.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn segment_row(&mut self, b: &mut Buffer, (x, y): (i32, i32), line_h: i32, widths: &[i32], first_id: u32, labels: &[String], chosen: Option<usize>, enabled: bool) -> i32 {
        let (edge, gap, height) = (self.px(3.0), self.px(2.0), self.px(29.0));
        let total = self.segment_row_width(widths);
        let top = y + (line_h - height) / 2;
        let fill = gui::mix(self.theme.panel, self.theme.deep, if enabled { 1.0 } else { 0.56 });
        b.rrect(x as f32, (top - edge) as f32, total as f32, (height + 2 * edge) as f32, 10.0 * self.s, fill, 1.0);
        let mut left = x + edge;
        for (i, (label, width)) in labels.iter().zip(widths).enumerate() {
            self.segment(b, rect(left, top, *width, height), first_id + i as u32, label, chosen == Some(i), enabled);
            left += width + gap;
        }
        x + total
    }

    /// One segment, on a box of the sunken colour.
    fn segment(&mut self, b: &mut Buffer, r: RECT, id: u32, label: &str, chosen: bool, enabled: bool) {
        let t = self.theme;
        let strength = if enabled { 1.0 } else { 0.56 };
        let clickable = enabled && !chosen;
        let (fill, c) = if chosen {
            (Some(gui::mix(t.deep, t.accent, if t.dark { 0.15 } else { 0.1 })), t.accent)
        } else if clickable && self.hover == Some(id) {
            (Some(t.button), t.text)
        } else {
            (None, t.dim)
        };
        if let Some(fill) = fill {
            b.rrect(r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, 7.0 * self.s, gui::mix(t.panel, fill, strength), 1.0);
        }
        let f = self.fonts.get(self.px(12.0), 600, Face::Text);
        b.text(label, f, gui::mix(t.panel, c, strength), r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        if clickable {
            self.hits.add(r, id);
        }
    }

    /// Segments for `labels` with the hit areas `first_id` + index; the chosen one and, while the
    /// setting cannot be changed, all others do not answer. They end at `right`, in the line at `y`
    /// that is `line_h` high, when they fit into `beside`; else they take the width from `left` on
    /// below it. Returns the bottom of the line (with them).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn segments(
        &mut self,
        b: &mut Buffer,
        (left, right): (i32, i32),
        (y, line_h): (i32, i32),
        beside: i32,
        first_id: u32,
        labels: &[String],
        chosen: Option<usize>,
        enabled: bool,
        min_width: f32,
    ) -> i32 {
        let t = self.theme;
        let s = self.s;
        let f = self.fonts.get(self.px(12.0), 600, Face::Text);
        let (edge, gap, height) = (self.px(3.0), self.px(2.0), self.px(29.0));
        let widest = labels.iter().map(|label| b.measure(label, f).cx).max().unwrap_or(0);
        let width = (widest + self.px(18.0)).max(self.px(min_width));
        let count = labels.len() as i32;
        let fit = fit(count, width, gap, beside - 2 * edge, right - left - 2 * edge);
        let rows = (count + fit.per_row - 1) / fit.per_row;
        let total = fit.per_row * fit.width + (fit.per_row - 1) * gap + 2 * edge;
        let box_h = rows * height + (rows - 1) * gap + 2 * edge;
        let (x0, y0) = if fit.beside { (right - total, y + (line_h - box_h) / 2) } else { (left, y + line_h - self.px(6.0)) };
        let strength = if enabled { 1.0 } else { 0.56 };
        b.rrect(x0 as f32, y0 as f32, total as f32, box_h as f32, 10.0 * s, gui::mix(t.panel, t.deep, strength), 1.0);
        for (i, label) in labels.iter().enumerate() {
            let (row, col) = (i as i32 / fit.per_row, i as i32 % fit.per_row);
            let r = rect(x0 + edge + col * (fit.width + gap), y0 + edge + row * (height + gap), fit.width, height);
            self.segment(b, r, first_id + i as u32, label, chosen == Some(i), enabled);
        }
        if fit.beside { y + line_h } else { y0 + box_h + self.px(12.0) }
    }

    /// The button of a list: what is chosen, and an arrow that says which way it goes.
    pub(super) fn list_box(&mut self, b: &mut Buffer, r: RECT, id: u32, text: &str, open: bool, enabled: bool) {
        let t = self.theme;
        let fill = if !enabled { gui::mix(t.panel, t.button, 0.56) } else if self.hover == Some(id) { t.button_hover } else { t.button };
        let outline = if open { gui::mix(fill, t.accent, 0.54) } else { fill };
        b.card(r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, 9.0 * self.s, fill, outline);
        let f = self.fonts.get(self.px(13.0), 400, Face::Text);
        let arrows = self.fonts.get(self.px(10.0), 400, Face::Icons);
        let line = DT_VCENTER | DT_SINGLELINE;
        let c = if enabled { t.text } else { t.faint };
        b.text(text, f, c, RECT { left: r.left + self.px(13.0), right: r.right - self.px(28.0), ..r }, DT_LEFT | DT_END_ELLIPSIS | line);
        b.text(if open { "\u{E70E}" } else { "\u{E70D}" }, arrows, if enabled { t.dim } else { t.faint }, RECT { left: r.right - self.px(28.0), right: r.right - self.px(8.0), ..r }, DT_CENTER | line);
        if enabled {
            self.hits.add(r, id);
        }
    }

    /// The question mark beside a setting, in a line `h` high. Returns where it ends.
    pub(super) fn help_mark(&mut self, b: &mut Buffer, x: i32, y: i32, h: i32, id: u32) -> i32 {
        let t = self.theme;
        let size = self.px(24.0);
        let r = rect(x, y + (h - size) / 2, size, size);
        let hover = self.hover == Some(id);
        if hover {
            b.circle((r.left + size / 2) as f32, (r.top + size / 2) as f32, size as f32 / 2.0, t.button, 1.0);
        }
        let f = self.fonts.get(self.px(14.0), 400, Face::Icons);
        b.text("\u{E9CE}", f, if hover { t.accent } else { t.dim }, r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        self.hits.add(r, id);
        r.right
    }

    /// The explanation for the question mark that is pointed at, over everything else.
    pub(super) fn draw_help(&mut self, b: &mut Buffer, w: i32) {
        let Some((text, mark)) = self.hover.and_then(|id| Some((help_text(id)?, self.hits.rect_of(id)?))) else { return };
        let t = self.theme;
        let s = self.s;
        let f = self.fonts.get(self.px(12.0), 400, Face::Text);
        let pad = self.px(11.0);
        let text_w = b.measure(&text, f).cx.min(self.px(250.0)) + 2;
        let text_h = b.wrapped_height(&text, f, text_w);
        let (width, height) = (text_w + 2 * pad, text_h + 2 * self.px(8.0));
        let margin = self.px(8.0);
        let x = ((mark.left + mark.right - width) / 2).min(w - margin - width).max(margin);
        let above = mark.top - self.px(6.0) - height;
        let y = if above >= margin { above } else { mark.bottom + self.px(6.0) };
        let (shade, depth) = if t.dark { (crate::ui::rgb(0, 0, 0), 0.4) } else { (crate::ui::rgb(0x15, 0x22, 0x37), 0.13) };
        b.shadow(x as f32, y as f32 + 4.0 * s, width as f32, height as f32, 9.0 * s, 14.0 * s, shade, depth);
        b.card(x as f32, y as f32, width as f32, height as f32, 9.0 * s, t.deep, gui::mix(t.stroke, t.dim, 0.18));
        b.text(&text, f, t.text, rect(x + pad, y + self.px(8.0), text_w, text_h), DT_LEFT | DT_WORDBREAK);
    }

    /// A remark below a setting, as many lines as it takes. Returns where it ends.
    pub(super) fn remark(&mut self, b: &mut Buffer, pad: i32, y: i32, w: i32, text: &str, c: COLORREF) -> i32 {
        let f = self.fonts.get(self.px(12.0), 400, Face::Text);
        let width = w - 2 * pad;
        let height = b.wrapped_height(text, f, width);
        b.text(text, f, c, rect(pad, y, width, height), DT_LEFT | DT_WORDBREAK);
        y + height + self.px(12.0)
    }
}

/// What the question mark `id` explains.
fn help_text(id: u32) -> Option<String> {
    Some(match id {
        ID_HELP_CUTOFF => tr("Set lift-off and landing distances separately."),
        ID_HELP_DPI => tr("Higher DPI moves the pointer farther for the same hand movement. Select a stage to make it active."),
        ID_HELP_RATE => tr("How often the mouse reports movement to the PC. Higher rates can reduce delay and use more battery."),
        ID_HELP_LOD => tr("How high you can lift the mouse before tracking stops. Choose Low if the cursor moves when you reposition the mouse."),
        ID_HELP_SLEEP => tr("How long the mouse can stay idle before sleeping. Never sleep keeps it awake and uses more battery."),
        ID_HELP_DELAY => tr("Filters switch bounce after a click. A shorter delay can feel faster. Increase it if one click registers twice."),
        ID_HELP_SYNC => tr("Synchronizes sensor readings with reports to the PC. Movement can feel smoother, with a small increase in delay."),
        ID_HELP_RIPPLE => tr("Filters small unwanted movements, especially at high DPI. Very fine movements may also be smoothed out."),
        ID_HELP_MODE => tr("Normal saves power. High Speed balances response and battery life. Gaming favors fast tracking. Berserk prioritizes low latency and uses more power."),
        ID_HELP_ANGLE => tr("Straightens nearly horizontal or vertical movements. Useful for drawing lines. Turn it off for precise free movement."),
        _ => return keyboard::help(id),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_go_below_the_name_before_they_get_too_narrow() {
        let beside = fit(6, 60, 2, 400, 690);
        assert_eq!((beside.width, beside.per_row, beside.beside), (60, 6, true));
        // No room beside the name: one row over the whole width.
        let below = fit(6, 60, 2, 300, 690);
        assert!(!below.beside && below.per_row == 6 && below.width == (690 - 10) / 6);
        // A narrow window: several rows, never narrower than the texts.
        let rows = fit(7, 80, 2, 0, 440);
        assert_eq!(rows.per_row, 5);
        assert!(rows.width >= 80);
        assert_eq!(fit(1, 500, 2, 0, 300).per_row, 1);
    }

    #[test]
    fn an_explanation_stays_in_the_window_and_changes_nothing() {
        let status = DeviceStatus { key: "m".into(), kind: DeviceKind::Mouse, ..Default::default() };
        let mut d = Dash::new(HWND::default(), status, String::new(), Theme::onyx(), 1.0, MOUSE_TAB as usize);
        for mark in [rect(2, 2, 24, 24), rect(560, 300, 24, 24), rect(300, 200, 24, 24)] {
            let mut b = Buffer::new(600, 400).unwrap();
            b.clear(d.theme.panel);
            let plain = b.px().to_vec();
            d.hits.clear();
            d.hits.add(mark, ID_HELP_CUTOFF);
            d.hover = Some(ID_HELP_CUTOFF);
            d.draw_help(&mut b, 600);
            let drawn: Vec<usize> = b.px().iter().zip(&plain).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i).collect();
            assert!(!drawn.is_empty());
            let over_mark = drawn.iter().any(|i| *i == ((mark.top + 12) * 600 + mark.left + 12) as usize);
            assert!(!over_mark, "the mark itself stays visible");
        }
        d.hover = Some(ID_DIAGNOSTICS);
        let mut b = Buffer::new(600, 400).unwrap();
        let plain = b.px().to_vec();
        d.draw_help(&mut b, 600);
        assert!(*b.px() == *plain.as_slice());
    }
}
