//! The dashboard's charts of a device's level over time: 0 to 100 %, the measured stretches as
//! lines with a fading area below them, and nothing where nothing was measured. Pointing at a
//! chart shows the nearest reading that was really taken.
use super::*;

const HOUR: u64 = 3600;

/// What a chart shows and how.
pub(super) struct Look {
    /// The series: 0 device, 1 left bud, 2 right bud.
    pub which: u8,
    pub from: u64,
    pub to: u64,
    /// Percent labels on the left.
    pub levels: bool,
    /// Time on power in its own colour.
    pub power: bool,
    /// Width of the line and opacity of the area below it.
    pub line: f32,
    pub fill: f32,
    /// A small dot where each line ends, instead of a larger one at the last reading only.
    pub ends: bool,
    /// Marks one of two charts side by side ("L", "R").
    pub name: Option<&'static str>,
    /// From and to: everything else steps back.
    pub spotlight: Option<(u64, u64)>,
}

/// The moments marked below a chart, from its first one to now: hours within a day, else dates.
fn ticks(from: u64, to: u64) -> Vec<(u64, String)> {
    let hours = (to - from) / HOUR;
    let step = match hours {
        0..=24 => hours / 4,
        25..=168 => 24,
        _ => hours / 5,
    };
    let mut out: Vec<(u64, String)> = (0..hours / step.max(1))
        .map(|i| {
            let t = from + i * step * HOUR;
            let l = local(t);
            (t, if hours <= 24 { format!("{:02}:{:02}", l.hour, l.minute) } else { fmt_day(t) })
        })
        .collect();
    out.push((to, tr("Now")));
    out
}

/// Where labels go that are centred on their marks, (centre, width) each: the first starts at
/// `left`, the last one ends at `right` and always stays; what would come closer than `gap` to
/// another one is left out.
fn label_places(marks: &[(i32, i32)], left: i32, right: i32, gap: i32) -> Vec<Option<i32>> {
    let last = marks.last().map_or(right, |(_, width)| right - width);
    let mut free = i32::MIN;
    marks
        .iter()
        .enumerate()
        .map(|(i, &(centre, width))| {
            if i + 1 == marks.len() {
                return Some(last);
            }
            let x = if i == 0 { left } else { centre - width / 2 };
            let fits = x >= free && x + width + gap <= last;
            if fits {
                free = x + width + gap;
            }
            fits.then_some(x)
        })
        .collect()
}

/// The readings where a line bends: the first, every change of level and the last one. Between
/// two of them it runs straight.
pub(super) fn turns(stretch: &[Point]) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::new();
    for (i, p) in stretch.iter().enumerate() {
        if i + 1 == stretch.len() || out.last().is_none_or(|last| last.level != p.level) {
            out.push(*p);
        }
    }
    out
}

/// A measured stretch in its parts on battery and on power; each part ends with the reading the
/// next one starts with.
fn runs(stretch: &[Point]) -> Vec<(bool, Vec<Point>)> {
    let mut out: Vec<(bool, Vec<Point>)> = Vec::new();
    for p in stretch {
        if let Some((charging, points)) = out.last_mut() {
            points.push(*p);
            if *charging == p.charging() {
                continue;
            }
        }
        out.push((p.charging(), vec![*p]));
    }
    // A change at the very last reading starts nothing new.
    if out.len() > 1 && out.last().is_some_and(|(_, points)| points.len() == 1) {
        out.pop();
    }
    out
}

/// A chart's line; in themes that glow, with light around it.
pub(super) fn signal(b: &mut Buffer, line: &[(f32, f32)], width: f32, c: COLORREF, alpha: f32, glow: f32) {
    if glow > 0.0 {
        b.polyline(line, width + 8.0 * glow, c, 0.10 * alpha);
        b.polyline(line, width + 4.0 * glow, c, 0.16 * alpha);
    }
    b.polyline(line, width, c, alpha);
}

/// The part of a line (x ascending) left of `x`.
fn line_until(line: &[(f32, f32)], x: f32) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = line.iter().copied().take_while(|p| p.0 <= x).collect();
    if let (Some(&(ax, ay)), Some(&(bx, by))) = (out.last(), line.get(out.len()))
        && bx > ax
        && x > ax
    {
        out.push((x, ay + (by - ay) * (x - ax) / (bx - ax)));
    }
    out
}

/// The reading taken nearest to `t` among those shown from `from` to `to`: within the measured
/// stretch `t` lies in, or at an edge of one not more than `slack` seconds away. None in a gap.
fn reading_near(pts: &[Point], from: u64, to: u64, t: u64, slack: u64) -> Option<Point> {
    let stretches = history::segments(pts, from, to);
    let away = |stretch: &Vec<Point>| match (stretch.first(), stretch.last()) {
        (Some(first), _) if t < first.t => first.t - t,
        (_, Some(last)) if t > last.t => t - last.t,
        _ => 0,
    };
    let stretch = stretches.iter().min_by_key(|stretch| away(stretch)).filter(|stretch| away(stretch) <= slack)?;
    // A stretch that began earlier starts with the level it had at `from`: nobody measured that.
    let taken = |p: &&Point| pts.binary_search_by_key(&p.t, |q| q.t).is_ok();
    stretch.iter().filter(taken).min_by_key(|p| p.t.abs_diff(t)).copied()
}

impl Dash {
    /// Draws a chart into `plot`; its labels go to the left of it and below.
    pub(super) fn draw_chart(&mut self, b: &mut Buffer, plot: RECT, look: &Look) {
        let t = self.theme;
        let s = self.s;
        let px = |v: f32| (v * s).round() as i32;
        let (w, h) = (plot.right - plot.left, plot.bottom - plot.top);
        if w < 40 || h < 20 {
            return;
        }
        let small = self.fonts.get(px(11.0), 400, Face::Text);
        let line = DT_VCENTER | DT_SINGLELINE;
        let label_h = px(16.0);
        let y = |level: u8| plot.bottom as f32 - h as f32 * f32::from(level) / 100.0;
        for level in [0, 50, 100] {
            let at = y(level).round() as i32;
            b.fill(plot.left, at, w, 1, t.stroke);
            if look.levels {
                let labels = rect(plot.left - px(50.0), at - label_h / 2, px(40.0), label_h);
                b.text(&format!("{level}%"), small, t.dim, labels, DT_RIGHT | line);
            }
        }
        let span = (look.to - look.from) as f64;
        let x = |at: u64| plot.left as f32 + (f64::from(w) * at.saturating_sub(look.from) as f64 / span) as f32;
        let marks = ticks(look.from, look.to);
        let widths: Vec<(i32, i32)> = marks.iter().map(|(at, label)| (x(*at).round() as i32, b.measure(label, small).cx + 2)).collect();
        for ((centre, width), (place, (_, label))) in widths.iter().zip(label_places(&widths, plot.left, plot.right, px(10.0)).into_iter().zip(&marks)) {
            if *centre > plot.left && *centre < plot.right {
                b.fill(*centre, plot.top, 1, h, t.stroke);
            }
            if let Some(left) = place {
                b.text(label, small, t.dim, rect(left, plot.bottom + px(8.0), *width, label_h), DT_LEFT | line);
            }
        }
        if let Some(name) = look.name {
            b.text(&tr(name), small, t.dim, rect(plot.left + px(6.0), plot.top + px(3.0), px(40.0), label_h), DT_LEFT | DT_SINGLELINE);
        }

        let stretches = history::segments(self.series_of(look.which), look.from, look.to);
        let Some(highest) = stretches.iter().flatten().map(|p| p.level).max() else {
            let f = self.fonts.get(px(13.0), 400, Face::Text);
            // On a piece of the panel of its own: the lines of the chart would cross it out.
            let text = tr("No readings in this period yet.");
            let (tw, th) = (b.measure(&text, f).cx + 2 * px(10.0), px(22.0));
            b.fill((plot.left + plot.right - tw) / 2, (plot.top + plot.bottom - th) / 2, tw, th, t.panel);
            b.text(&text, f, t.dim, plot, DT_CENTER | line);
            return;
        };
        self.charts.push((plot, look.from, look.to, look.which));
        self.hits.add(plot, ID_CHART + self.charts.len() as u32 - 1);
        // Drawn in from the left while `reveal` runs.
        let drawn_to = plot.left as f32 + w as f32 * gui::ease_out(self.reveal.value());
        let width = (look.line * s).max(1.2);
        let aside = if look.spotlight.is_some() { 0.27 } else { 1.0 };
        for stretch in &stretches {
            let parts = if look.power { runs(stretch) } else { vec![(false, stretch.clone())] };
            for (charging, part) in parts {
                let c = if charging { t.blue } else { t.accent };
                let bends: Vec<(f32, f32)> = turns(&part).iter().map(|p| (x(p.t), y(p.level))).collect();
                let bends = line_until(&bends, drawn_to);
                b.area(&bends, y(highest), plot.bottom as f32, c, look.fill * aside);
                signal(b, &bends, width, c, aside, t.glow * s);
                if look.ends
                    && let Some(end) = part.last().filter(|end| x(end.t) <= drawn_to)
                {
                    b.circle(x(end.t), y(end.level), 2.5 * s, c, aside);
                }
            }
        }
        if let Some(last) = stretches.last().and_then(|stretch| stretch.last()).filter(|last| x(last.t) <= drawn_to) {
            let c = if look.power && last.charging() { t.blue } else { t.accent };
            let (cx, cy) = (x(last.t), y(last.level));
            if look.power {
                b.circle(cx, cy, 2.5 * s, c, aside);
            } else {
                b.circle(cx, cy, 6.5 * s, c, 0.24);
                b.circle(cx, cy, 3.5 * s, c, 1.0);
            }
        }
        // The singled-out time once more over it, as it looks by itself.
        let Some((start, end)) = look.spotlight else { return };
        for stretch in &stretches {
            let within: Vec<Point> = stretch.iter().filter(|p| (start..=end).contains(&p.t)).copied().collect();
            let Some(charging) = within.first().map(|p| p.charging()) else { continue };
            let part: Vec<Point> = within.into_iter().take_while(|p| p.charging() == charging).collect();
            let c = if look.power && charging { t.blue } else { t.accent };
            let bends: Vec<(f32, f32)> = turns(&part).iter().map(|p| (x(p.t), y(p.level))).collect();
            b.area(&bends, y(highest), plot.bottom as f32, c, look.fill);
            signal(b, &bends, width, c, 1.0, t.glow * s);
            if let Some(last) = bends.last() {
                b.circle(last.0, last.1, 2.5 * s, c, 1.0);
            }
        }
    }

    /// Draws the pointed-at reading over the chart: a line and a dot at the nearest reading that
    /// was really taken, its level and when that was.
    pub(super) fn paint_overlay(&mut self, hdc: HDC) {
        let Some(i) = self.hover.and_then(|h| h.checked_sub(ID_CHART)) else { return };
        let (Some(&(plot, from, to, which)), Some(m)) = (self.charts.get(i as usize), self.mouse) else { return };
        let t = self.theme;
        let s = self.s;
        let px = |v: f32| (v * s).round() as i32;
        let now = history::now_secs();
        let (w, h) = (plot.right - plot.left, plot.bottom - plot.top);
        let pointed = m.x.clamp(plot.left, plot.right) - plot.left;
        let time = |x: i32| from + (f64::from(x) / f64::from(w) * (to - from) as f64) as u64;
        let at = time(pointed);
        let reading = reading_near(self.series_of(which), from, to, at, time(px(5.0)) - from);
        // Some room around the plot for the dot at its edges.
        let edge = px(8.0);
        let area = RECT { left: (plot.left - edge).max(0), top: (plot.top - edge).max(0), right: plot.right + edge, bottom: plot.bottom + edge };
        let (aw, ah) = (area.right - area.left, area.bottom - area.top);
        if self.overlay.as_ref().is_none_or(|o| o.size() != (aw, ah)) {
            self.overlay = Buffer::new(aw, ah);
        }
        let small = self.fonts.get(px(12.0), 400, Face::Text);
        let strong = self.fonts.get(px(14.0), 600, Face::Text);
        let (Some(o), Some(base)) = (self.overlay.as_mut(), self.base.as_ref()) else { return };
        unsafe {
            let _ = BitBlt(o.dc, 0, 0, aw, ah, Some(base.dc), area.left, area.top, SRCCOPY);
        }
        let (left, top) = (plot.left - area.left, plot.top - area.top);
        let (x, y, c, level, when) = match reading {
            Some(p) => {
                let x = (f64::from(w) * (p.t - from) as f64 / (to - from) as f64).round() as i32;
                let state = if p.charging() { tr("charging") } else { tr("on battery") };
                let y = h - h * i32::from(p.level) / 100;
                (x, y, if p.charging() { t.blue } else { t.accent }, format!("{}%", p.level), format!("{}  ·  {state}", fmt_when(p.t, now)))
            }
            None => (pointed, h / 2, t.dim, tr("no reading"), fmt_when(at, now)),
        };
        o.rrect((left + x) as f32, top as f32, (s.round() as i32).max(1) as f32, h as f32, 0.0, c, 0.55);
        if reading.is_some() {
            let (cx, cy) = ((left + x) as f32 + 0.5, (top + y) as f32);
            o.circle(cx, cy, 8.0 * s, c, 0.22);
            o.circle(cx, cy, 6.0 * s, t.panel, 1.0);
            o.circle(cx, cy, 4.0 * s, c, 1.0);
        }
        // The note: right of the line and above the point where there is room, else on the other side.
        let head = if reading.is_some() { strong } else { small };
        let (head_w, when_w) = (o.measure(&level, head).cx, o.measure(&when, small).cx);
        let (pad, gap) = (px(10.0), px(10.0));
        let (nw, nh) = (head_w + gap + when_w + 2 * pad, o.measure(&level, strong).cy + 2 * px(6.0));
        let aside = px(12.0);
        let nx = if x + aside + nw <= w { x + aside } else if x >= nw + aside { x - nw - aside } else { x - nw / 2 };
        let ny = if y - nh - aside >= px(4.0) { y - nh - aside } else { y + aside };
        let (nx, ny) = (left + nx.min(w - nw).max(0), top + ny.min(h - nh - px(4.0)).max(px(4.0)));
        o.card(nx as f32, ny as f32, nw as f32, nh as f32, 9.0 * s, t.deep, gui::mix(t.stroke, t.dim, 0.18));
        let line = DT_LEFT | DT_VCENTER | DT_SINGLELINE;
        o.text(&level, head, if reading.is_some() { c } else { t.text }, rect(nx + pad, ny, head_w + 2, nh), line);
        o.text(&when, small, t.dim, rect(nx + pad + head_w + gap, ny, when_w + 2, nh), line);
        unsafe {
            let _ = BitBlt(hdc, area.left, area.top, aw, ah, Some(o.dc), 0, 0, SRCCOPY);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{CHARGING, START};

    const DAY: u64 = 86_400;

    #[test]
    fn ticks_run_evenly_from_the_first_moment_to_now() {
        let now = 1_796_000_000;
        for (days, count) in [(1, 5), (3, 4), (7, 8), (30, 6)] {
            let marks = ticks(now - days * DAY, now);
            assert_eq!(marks.len(), count, "{days} days");
            assert_eq!((marks[0].0, marks[count - 1].0), (now - days * DAY, now));
            let steps: Vec<u64> = marks.windows(2).map(|m| m[1].0 - m[0].0).collect();
            assert!(steps.iter().all(|step| *step == steps[0]));
            assert_eq!(marks[count - 1].1, tr("Now"));
            // Hours within a day, dates beyond.
            assert_eq!(marks[0].1.contains(':'), days == 1, "{:?}", marks[0]);
        }
    }

    #[test]
    fn charging_and_use_are_separate_lines_that_meet() {
        let p = |t, level, flags| Point { t, level, flags };
        let stretch = [p(0, 50, START), p(10, 49, 0), p(20, 49, CHARGING), p(30, 70, CHARGING), p(40, 70, 0), p(50, 69, 0)];
        let parts = runs(&stretch);
        assert_eq!(parts.iter().map(|(charging, points)| (*charging, points.len())).collect::<Vec<_>>(), [(false, 3), (true, 3), (false, 2)]);
        assert!(parts.windows(2).all(|w| w[0].1.last().map(|p| p.t) == w[1].1.first().map(|p| p.t)), "each ends where the next begins");
        assert_eq!(runs(&stretch[..1]).len(), 1);
        assert!(runs(&[]).is_empty());
    }

    #[test]
    fn labels_leave_out_what_would_overlap_but_never_the_ends() {
        // (centre, width) within 0..200.
        let wide = label_places(&[(0, 40), (50, 40), (100, 40), (150, 40), (200, 40)], 0, 200, 8);
        assert_eq!(wide, [Some(0), None, Some(80), None, Some(160)]);
        let narrow = label_places(&[(0, 20), (50, 20), (100, 20), (150, 20), (200, 20)], 0, 200, 8);
        assert!(narrow.iter().all(Option::is_some));
        let cramped = label_places(&[(0, 120), (100, 120), (200, 120)], 0, 200, 8);
        assert_eq!(cramped, [None, None, Some(80)], "now is what remains");
    }

    #[test]
    fn pointing_at_the_chart_finds_real_readings_only() {
        let p = |t, level, flags| Point { t, level, flags };
        let pts = [p(1000, 80, START), p(1600, 79, 0), p(2200, 78, 0), p(9000, 60, START), p(9600, 59, 0)];
        let at = |t| reading_near(&pts, 0, 10_000, t, 50).map(|r| (r.t, r.level));
        assert_eq!(at(1250), Some((1000, 80)));
        assert_eq!(at(1350), Some((1600, 79)));
        assert_eq!(at(2200), Some((2200, 78)));
        assert_eq!(at(2240), Some((2200, 78)), "just past the edge still means the edge");
        assert_eq!(at(5000), None, "nothing is made up inside a gap");
        assert_eq!(at(9300), Some((9000, 60)));
        assert_eq!(at(9999), None);
        assert_eq!(reading_near(&[], 0, 10_000, 5, 50).map(|r| r.t), None);
        assert_eq!(reading_near(&pts[..1], 0, 10_000, 1010, 50).map(|r| r.t), Some(1000));
    }

    #[test]
    fn the_chart_line_is_cut_where_it_is_drawn_to() {
        let line = [(0.0, 10.0), (10.0, 20.0), (20.0, 20.0)];
        assert_eq!(line_until(&line, 30.0), line);
        assert_eq!(line_until(&line, 5.0), [(0.0, 10.0), (5.0, 15.0)]);
        assert_eq!(line_until(&line, -1.0), []);
    }
}
