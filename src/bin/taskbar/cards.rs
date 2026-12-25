//! The hover cards (redesign stage 17): the dashboard's theme, an opaque panel with a 1 px stroke,
//! a header with the connection on the right, the level with the time beside it, a thin bar, one
//! segmented DPI control and smooth charts with a soft fill. Everything here draws a card's content
//! on a transparent canvas (premultiplied BGRA); its rounded background and border are drawn by
//! `compose_card` in every frame, so they can glide from one card to the next.
use super::*;
use batteryhub::gui::Theme;

/// Corner radius of the card: its frame, a picture behind it and the previews (px at 100 %).
pub(super) const CARD_RADIUS: f32 = 15.0;
const MIN_W: f32 = 324.0;
const MAX_W: f32 = 360.0;
const PAD_X: f32 = 16.0;
const PAD_TOP: f32 = 15.0;
const PAD_BOTTOM: f32 = 14.0;
/// The icon's column in the header, and the gaps after it and before the connection.
const ICON_SLOT: f32 = 17.0;
const ICON_GAP: f32 = 8.0;
const HEAD_GAP: f32 = 10.0;
/// Line boxes of the texts (like CSS line heights): small labels, the right column's first line,
/// the big level.
const SMALL_LINE: f32 = 15.0;
const META_LINE: f32 = 16.0;
const BIG_BOX: f32 = 31.0;
const DEVICE_CHART_H: f32 = 66.0;
const BUD_CHART_H: f32 = 50.0;
/// Room above the 100 % line and below the 0 % line inside a chart.
const CHART_INSET: f32 = 6.0;

pub(super) fn card_radius(s: f32) -> i32 {
    (CARD_RADIUS * s).round() as i32
}

/// The colours of one card.
#[derive(Clone, Copy, Debug)]
pub(super) struct CardLook {
    pub t: Theme,
    pub bg: COLORREF,
    pub border: COLORREF,
    /// "Colour by level": a normal level is always green.
    pub level_colors: bool,
}

impl CardLook {
    pub(super) fn new(t: Theme, grey: bool, level_colors: bool) -> Self {
        // "Grey hover card" stays a neutral grey, light or dark like the theme.
        let (bg, border) = match (grey, t.dark) {
            (false, _) => (t.panel, t.stroke),
            (true, true) => (rgb(44, 44, 44), rgb(70, 70, 70)),
            (true, false) => (rgb(249, 249, 249), rgb(214, 214, 214)),
        };
        CardLook { t, bg, border, level_colors }
    }

    /// Text and icon masks are drawn dark on light for a light card.
    pub(super) fn light(&self) -> bool {
        !self.t.dark
    }

    /// A normal battery level: the theme's (or the device's) accent, green with "Colour by level".
    pub(super) fn normal(&self) -> COLORREF {
        if self.level_colors { ui::charging_color(!self.t.dark) } else { self.t.accent }
    }

    /// Everything the look depends on, for the card's cache signature.
    pub(super) fn key(&self) -> String {
        let t = &self.t;
        format!(
            "{}|{}|{:x}|{:x}|{:x}|{:x}|{:x}|{:x}|{:x}|{}",
            t.name, t.dark, t.accent.0, t.blue.0, t.text.0, t.dim.0, self.bg.0, self.border.0, t.deep.0, self.level_colors
        )
    }
}

/// A drawn card: its pixels, the DPI segments, the chart the mouse can scrub, and the place of
/// the noise control (with its parts once it is painted).
#[derive(Clone)]
pub(super) struct Rendered {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
    pub dpi_hits: Vec<DpiHit>,
    pub chart: Option<[i32; 4]>,
    pub noise: Option<noise::Slot>,
    pub noise_hits: Option<batteryhub::cardfx::NoiseHits>,
}

impl Rendered {
    fn empty() -> Self {
        Rendered { w: 1, h: 1, px: vec![0], dpi_hits: Vec::new(), chart: None, noise: None, noise_hits: None }
    }
}

// ---- text ----------------------------------------------------------------------------------------

/// One line of text: its mask as tall as the font's line (so lines of one font share a baseline)
/// and the baseline's distance from the mask's top.
#[derive(Clone)]
pub(super) struct Line {
    pub m: Mask,
    pub ascent: i32,
}

fn ascent(font: HFONT) -> i32 {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, HGDIOBJ(font.0));
        let mut tm = TEXTMETRICW::default();
        let _ = GetTextMetricsW(dc, &mut tm);
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        tm.tmAscent
    }
}

pub(super) fn line(text: &str, font: HFONT, light: bool) -> Line {
    Line { m: line_mask(text, font, light), ascent: ascent(font) }
}

/// `text` as it fits in `room` px: whole, or shortened with "…".
pub(super) fn fit_line(text: &str, font: HFONT, light: bool, room: i32) -> Line {
    let full = line(text, font, light);
    if full.m.w <= room {
        return full;
    }
    text.char_indices()
        .rev()
        .find_map(|(end, _)| {
            let l = line(&format!("{}…", text[..end].trim_end()), font, light);
            (l.m.w <= room).then_some(l)
        })
        .unwrap_or_else(|| line("…", font, light))
}

/// The baseline of a line centred in a line box of `lh` px from `top`, as CSS places it.
fn baseline(top: i32, lh: i32, l: &Line) -> i32 {
    top + (lh - l.m.h) / 2 + l.ascent
}

fn put(cv: &mut Canvas, l: &Line, x: i32, base: i32, c: COLORREF) {
    cv.draw(&l.m, x, base - l.ascent, c, 255);
}

/// The header: name (with "…" when it is really long) and the connection on its right, or under
/// it when both do not fit beside each other in the widest card.
pub(super) struct Header {
    pub w: i32,
    pub name: Line,
    pub via: Option<Line>,
    pub two_lines: bool,
}

pub(super) fn header_layout(name: &str, via: &str, name_f: HFONT, via_f: HFONT, light: bool, s: f32) -> Header {
    let px = |v: f32| (v * s).round() as i32;
    let full = line(name, name_f, light);
    let via_l = (!via.is_empty()).then(|| line(via, via_f, light));
    let fixed = 2 * px(PAD_X) + px(ICON_SLOT) + px(ICON_GAP);
    let one = fixed + full.m.w + via_l.as_ref().map_or(0, |v| px(HEAD_GAP) + v.m.w);
    if one <= px(MAX_W) {
        return Header { w: one.max(px(MIN_W)), name: full, via: via_l, two_lines: false };
    }
    let w = px(MAX_W);
    let name = if full.m.w <= w - fixed { full } else { fit_line(name, name_f, light, w - fixed) };
    let two_lines = via_l.is_some();
    Header { w, name, via: via_l.map(|v| if v.m.w <= w - fixed { v } else { fit_line(via, via_f, light, w - fixed) }), two_lines }
}

/// Draws the header; returns the y under it.
fn draw_header(cv: &mut Canvas, head: &Header, icon: &Mask, look: &CardLook, f: &Fonts, s: f32) -> i32 {
    let px = |v: f32| (v * s).round() as i32;
    let (pad, w, light) = (px(PAD_X), cv.w, look.light());
    let mut y = px(PAD_TOP);
    let base = y + head.name.ascent;
    let cap = mask("H", f.card_name, light).h;
    let slot = px(ICON_SLOT);
    cv.draw(icon, pad + (slot - icon.w) / 2, base - cap / 2 - icon.h / 2, look.t.dim, 255);
    let tx = pad + slot + px(ICON_GAP);
    put(cv, &head.name, tx, base, look.t.text);
    y += head.name.m.h;
    if let Some(v) = &head.via {
        if head.two_lines {
            put(cv, v, tx, y + v.ascent, look.t.dim);
            y += v.m.h;
        } else {
            put(cv, v, w - pad - v.m.w, base, look.t.dim);
        }
    }
    y
}

// ---- shapes --------------------------------------------------------------------------------------

impl Canvas {
    fn blend_f(&mut self, x: i32, y: i32, c: COLORREF, a: f32) {
        if a > 0.0 {
            self.blend(x, y, c, (a.min(1.0) * 255.0).round() as u32);
        }
    }

    /// Anti-aliased line through `pts`, `t` px wide with round ends, at `alpha`. Every pixel is
    /// blended once, so the joints are not heavier than the rest.
    pub(super) fn stroke(&mut self, pts: &[(f32, f32)], t: f32, c: COLORREF, alpha: f32) {
        let Some(&first) = pts.first() else { return };
        let half = t / 2.0;
        let (mut l, mut r, mut top, mut bottom) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for &(x, y) in pts {
            (l, r, top, bottom) = (l.min(x), r.max(x), top.min(y), bottom.max(y));
        }
        let x0 = ((l - half - 1.0).floor() as i32).max(0);
        let x1 = ((r + half + 2.0).ceil() as i32).min(self.w);
        let y0 = ((top - half - 1.0).floor() as i32).max(0);
        let y1 = ((bottom + half + 2.0).ceil() as i32).min(self.h);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let stride = (x1 - x0) as usize;
        let mut cover = vec![0.0_f32; stride * (y1 - y0) as usize];
        let dot = [first, first];
        for p in (if pts.len() == 1 { &dot[..] } else { pts }).windows(2) {
            let ((ax, ay), (bx, by)) = (p[0], p[1]);
            let (dx, dy) = (bx - ax, by - ay);
            let len2 = (dx * dx + dy * dy).max(1e-6);
            let (sy0, sy1) = (((ay.min(by) - half - 1.0).floor() as i32).max(y0), ((ay.max(by) + half + 2.0).ceil() as i32).min(y1));
            let (sx0, sx1) = (((ax.min(bx) - half - 1.0).floor() as i32).max(x0), ((ax.max(bx) + half + 2.0).ceil() as i32).min(x1));
            for yy in sy0..sy1 {
                for xx in sx0..sx1 {
                    let (qx, qy) = (xx as f32 + 0.5, yy as f32 + 0.5);
                    let u = (((qx - ax) * dx + (qy - ay) * dy) / len2).clamp(0.0, 1.0);
                    let d = (ax + u * dx - qx).hypot(ay + u * dy - qy);
                    let at = &mut cover[(yy - y0) as usize * stride + (xx - x0) as usize];
                    *at = at.max((half + 0.5 - d).clamp(0.0, 1.0));
                }
            }
        }
        for yy in y0..y1 {
            for xx in x0..x1 {
                let a = cover[(yy - y0) as usize * stride + (xx - x0) as usize] * alpha;
                self.blend_f(xx, yy, c, a);
            }
        }
    }

    /// The same line in dashes of `on` px with gaps of `off` px.
    pub(super) fn stroke_dashed(&mut self, pts: &[(f32, f32)], t: f32, c: COLORREF, alpha: f32, on: f32, off: f32) {
        for dash in dashes(pts, on, off) {
            self.stroke(&dash, t, c, alpha);
        }
    }

    /// Fills under the line through `pts` (x ascending) down to `bottom`: `alpha` at `top`, fading
    /// to nothing at `bottom`.
    pub(super) fn fill_under(&mut self, pts: &[(f32, f32)], top: f32, bottom: f32, c: COLORREF, alpha: f32) {
        let span = (bottom - top).max(1.0);
        for p in pts.windows(2) {
            let ((ax, ay), (bx, by)) = (p[0], p[1]);
            if bx <= ax {
                continue;
            }
            for xx in (ax.round() as i32).max(0)..(bx.round() as i32).min(self.w) {
                let u = ((xx as f32 + 0.5 - ax) / (bx - ax)).clamp(0.0, 1.0);
                let y = ay + (by - ay) * u;
                let first = y.floor() as i32;
                for yy in first.max(0)..(bottom.round() as i32).min(self.h) {
                    let fade = (1.0 - (yy as f32 + 0.5 - top) / span).clamp(0.0, 1.0);
                    let part = if yy == first { 1.0 - (y - first as f32) } else { 1.0 };
                    self.blend_f(xx, yy, c, alpha * fade * part);
                }
            }
        }
    }

    /// Anti-aliased disc.
    pub(super) fn dot(&mut self, cx: f32, cy: f32, r: f32, c: COLORREF, alpha: f32) {
        for yy in (cy - r - 1.0).floor() as i32..=(cy + r + 1.0).ceil() as i32 {
            for xx in (cx - r - 1.0).floor() as i32..=(cx + r + 1.0).ceil() as i32 {
                let d = (xx as f32 + 0.5 - cx).hypot(yy as f32 + 0.5 - cy);
                self.blend_f(xx, yy, c, (r + 0.5 - d).clamp(0.0, 1.0) * alpha);
            }
        }
    }

    /// A one-pixel horizontal line, solid or in dashes of (on, off) px.
    fn hline(&mut self, x0: i32, x1: i32, y: i32, c: COLORREF, alpha: f32, dash: Option<(i32, i32)>) {
        for x in x0..x1 {
            if dash.is_none_or(|(on, off)| (x - x0) % (on + off).max(1) < on) {
                self.blend_f(x, y, c, alpha);
            }
        }
    }

    fn vline(&mut self, x: i32, y0: i32, y1: i32, c: COLORREF, alpha: f32, dash: Option<(i32, i32)>) {
        for y in y0..y1 {
            if dash.is_none_or(|(on, off)| (y - y0) % (on + off).max(1) < on) {
                self.blend_f(x, y, c, alpha);
            }
        }
    }

    /// A rounded box with a one-pixel border.
    #[allow(clippy::too_many_arguments)]
    fn boxed(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, radius: i32, fill: COLORREF, border: COLORREF) {
        self.fill_rrect(x0, y0, x1, y1, radius, border, 255);
        self.fill_rrect(x0 + 1, y0 + 1, x1 - 1, y1 - 1, (radius - 1).max(0), fill, 255);
    }
}

/// `pts` cut into dashes of `on` px with gaps of `off` px, along the line.
pub(super) fn dashes(pts: &[(f32, f32)], on: f32, off: f32) -> Vec<Vec<(f32, f32)>> {
    let (on, off) = (on.max(1.0), off.max(1.0));
    let mut out = Vec::new();
    let mut cur: Vec<(f32, f32)> = pts.first().copied().into_iter().collect();
    let (mut drawing, mut left) = (true, on);
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let len = (b.0 - a.0).hypot(b.1 - a.1);
        let mut pos = 0.0;
        while len - pos > left {
            pos += left;
            let k = pos / len;
            cur.push((a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k));
            if drawing {
                out.push(std::mem::take(&mut cur));
            }
            drawing = !drawing;
            left = if drawing { on } else { off };
        }
        left -= len - pos;
        if drawing {
            cur.push(b);
        } else {
            cur.clear();
        }
    }
    if drawing && cur.len() >= 2 {
        out.push(cur);
    }
    out
}

/// The 24 hours of a device's chart along x0..x1: 12 h ago at x0, now in the middle, in 12 h at
/// x1. Drawing and the mouse use the same one.
#[derive(Clone, Copy, Debug)]
pub(super) struct TimeAxis {
    pub x0: i32,
    pub x1: i32,
    pub now: u64,
}

impl TimeAxis {
    pub fn from(&self) -> u64 {
        self.now.saturating_sub(12 * 3600)
    }
    pub fn to(&self) -> u64 {
        self.now + 12 * 3600
    }
    pub fn x(&self, t: u64) -> f32 {
        let f = (t.saturating_sub(self.from()) as f64 / (self.to() - self.from()) as f64).min(1.0);
        self.x0 as f32 + (self.x1 - self.x0) as f32 * f as f32
    }
    /// The hour picked at card x `cx` (whole hours, or now).
    pub fn pick(&self, cx: i32) -> u64 {
        let f = ((cx - self.x0) as f64 / (self.x1 - self.x0).max(1) as f64).clamp(0.0, 1.0);
        // Readings are by the minute; the hours ahead of now are a forecast.
        let t = self.from() as f64 + f * 24.0 * 3600.0;
        if t < self.now as f64 - 120.0 { snap_minute(t, self.now) } else { snap_hour(t, self.now) }
    }
}

/// The DPI segments inside the control's box [x0, x1) x [y0, y0 + h): equal parts with a gap
/// between them. The same rectangles are drawn and clicked.
pub(super) fn dpi_segments(x0: i32, x1: i32, y0: i32, h: i32, n: usize, s: f32) -> Vec<[i32; 4]> {
    let px = |v: f32| (v * s).round() as i32;
    let (inset, gap) = (px(3.0).max(2), px(2.0).max(1));
    let n = n.max(1) as i32;
    let (ix0, ix1) = (x0 + inset, x1 - inset);
    let room = (ix1 - ix0 - gap * (n - 1)).max(n);
    (0..n).map(|i| [ix0 + room * i / n + gap * i, y0 + inset, ix0 + room * (i + 1) / n + gap * i, y0 + h - inset]).collect()
}

/// A filled lightning bolt, `n` x `n` coverage values (the design's 16 px outline).
fn bolt_mask(n: i32) -> Mask {
    const BOLT: [(f32, f32); 6] = [(9.4, 1.2), (3.2, 9.0), (7.4, 9.0), (6.4, 14.8), (12.8, 7.0), (8.6, 7.0)];
    let inside = |x: f32, y: f32| {
        let mut odd = false;
        for i in 0..BOLT.len() {
            let ((ax, ay), (bx, by)) = (BOLT[i], BOLT[(i + 1) % BOLT.len()]);
            if (ay > y) != (by > y) && x < ax + (y - ay) / (by - ay) * (bx - ax) {
                odd = !odd;
            }
        }
        odd
    };
    let k = 16.0 / n.max(1) as f32;
    let a = (0..n * n)
        .map(|i| {
            let (x, y) = ((i % n) as f32, (i / n) as f32);
            let hits = (0..16).filter(|j| inside((x + ((j % 4) as f32 + 0.5) / 4.0) * k, (y + ((j / 4) as f32 + 0.5) / 4.0) * k)).count();
            (hits * 255 / 16) as u8
        })
        .collect();
    Mask { w: n, h: n, a }
}

// ---- the cards -----------------------------------------------------------------------------------

impl App {
    /// The card's colours: the dashboard's theme as read when the card opened, with the device's
    /// own colour in themes that give each device one.
    pub(super) fn card_look(&self, d: &DeviceStatus) -> CardLook {
        let theme = self.card_theme.unwrap_or_else(Theme::onyx);
        let i = self.order.iter().position(|k| *k == d.key).unwrap_or(0);
        CardLook::new(theme.for_device(i), self.grey_card, self.level_colors)
    }

    /// The content of the card for one device or sensor, the noise control included (the window
    /// itself goes through `card_content`, which keeps the card without the control).
    #[cfg(test)]
    pub(super) fn render_card(&mut self, d: &DeviceStatus, now: u64, age: Option<&str>) -> Rendered {
        let base = self.render_card_base(d, now, age);
        if base.noise.is_none() {
            return base;
        }
        let view = self.noise_view(d);
        self.paint_noise(&base, d, &view)
    }

    /// `base` with the noise control painted in its place.
    pub(super) fn paint_noise(&self, base: &Rendered, d: &DeviceStatus, view: &noise::View) -> Rendered {
        let mut r = base.clone();
        let (Some(slot), Some(f)) = (r.noise, self.fonts.as_ref()) else { return r };
        let mut cv = Canvas { w: r.w, h: r.h, px: std::mem::take(&mut r.px) };
        r.noise_hits = Some(noise::paint(&mut cv, slot, view, &self.card_look(d), f, self.scale()));
        r.px = cv.px;
        r
    }

    /// The content without the noise control (only its place is kept).
    pub(super) fn render_card_base(&mut self, d: &DeviceStatus, now: u64, age: Option<&str>) -> Rendered {
        self.ensure_fonts();
        if d.kind == DeviceKind::InputMethod {
            return self.render_input_method_card(d);
        }
        if d.is_system() {
            return self.render_reading_card(d);
        }
        if addon_host::is_device_key(&d.key) {
            return self.render_addon_card(d);
        }
        self.render_device_card(d, now, age, card_opts(&d.key), settings::threshold(SETTINGS_KEY, &d.key))
    }

    /// A battery device: header, level with the time beside it, bar, buds, dock, DPI, 24 hours.
    pub(super) fn render_device_card(&self, d: &DeviceStatus, now: u64, age: Option<&str>, opts: (bool, bool), th: i32) -> Rendered {
        let Some(f) = self.fonts.as_ref() else { return Rendered::empty() };
        let look = self.card_look(d);
        let (t, light, s) = (look.t, look.light(), self.scale());
        let px = |v: f32| (v * s).round() as i32;
        let pad = px(PAD_X);
        let (show_chart, show_time) = opts;

        // The state decides the colours: charging is blue (even when low), low is red, a device that
        // sleeps, is gone or has not reported is dim; "Colour by level" only turns normal green.
        let quiet = d.awaiting_report || !d.connected || d.asleep;
        let charging = !quiet && d.shows_charging();
        let low = !quiet && !charging && (0..=th).contains(&d.percent);
        // "Colour by level" colours the card by the same bands as the widget.
        let (level_colors, at_level) = (look.level_colors, move |level: f64| ui::band_color(settings::band_of(level.round() as i32, th), light));
        let normal = if level_colors { at_level(f64::from(d.percent)) } else { look.normal() };
        let (value_c, bar_c) = if quiet {
            (t.dim, t.dim)
        } else if charging {
            (t.blue, t.blue)
        } else if low {
            (t.red, t.red)
        } else {
            (t.text, normal)
        };
        let level_c = move |level: f64, on_power: bool| {
            if on_power {
                t.blue
            } else if level <= th as f64 {
                t.red
            } else if level_colors {
                at_level(level)
            } else {
                normal
            }
        };

        let head = header_layout(&d.name, &tr(&d.via), f.card_name, f.card_small, light, s);

        // The level, and on the right the time left (or the state) over the age of the reading.
        let series = self.history.series(&d.key);
        let read_now = d.has_live_state() && d.percent >= 0;
        let st = batteryhub::stats::compute(&series, read_now.then_some((d.percent, d.charging)));
        let est = if !read_now || d.is_full() {
            None
        } else if d.charging {
            st.charge_estimate()
        } else {
            st.discharge_estimate()
        };
        let time_left = (read_now && !d.is_full() && show_time).then(|| st.time_left(d.percent, d.charging)).map(|left| match left {
            Some((h, _)) if d.charging => (trf("full in about {time}", &[("time", &fmt_hours(h))]), est.is_some()),
            Some((h, _)) => (trf("about {time} left", &[("time", &fmt_hours(h))]), est.is_some()),
            None if charging => (tr("Charging"), true),
            None => (tr("Time left: not enough data yet"), false),
        });
        let (main, main_c) = if d.awaiting_report {
            (Some(tr(AWAITING_REPORT_LABEL)), t.dim)
        } else if !d.connected {
            (Some(tr("Disconnected")), t.dim)
        } else if d.asleep {
            (Some(tr("Asleep")), t.dim)
        } else if d.shows_full() {
            (Some(tr("Full")), t.text)
        } else if let Some((text, known)) = time_left {
            (Some(text), if known { t.text } else { t.dim })
        } else if charging {
            (Some(tr("Charging")), t.text)
        } else {
            (None, t.dim)
        };
        let big_text = if d.percent >= 0 {
            format!("{}%", d.percent)
        } else if !d.level_text.is_empty() {
            d.level_text.clone()
        } else {
            "?".into()
        };
        let big = line(&big_text, f.card_big, light);
        let digits = mask("0", f.card_big, light).h;
        let bolt = charging.then(|| bolt_mask(px(16.0)));
        let lead = bolt.as_ref().map_or(0, |b| b.w + px(5.0));
        // A long time ("full in about 3 h 20 min") widens the card up to its widest before it is cut.
        let beside = [main.as_deref().map(|m| line(m, f.card_meta, light).m.w), age.map(|a| line(a, f.card_small, light).m.w)].into_iter().flatten().max().unwrap_or(0);
        let w = head.w.max((2 * pad + lead + big.m.w + px(12.0) + beside).min(px(MAX_W)));
        let tall = px(560.0);
        let mut cv = Canvas { w, h: tall, px: vec![0; (w * tall) as usize] };
        let icon = device_icon(d, f.card_icon, light);
        let mut y = draw_header(&mut cv, &head, &icon, &look, f, s) + px(10.0);
        let mut margin = px(10.0);
        let room = w - 2 * pad - lead - big.m.w - px(12.0);
        let main_l = main.map(|m| fit_line(&m, f.card_meta, light, room));
        let sub_l = age.map(|a| fit_line(a, f.card_small, light, room));
        let right_h = main_l.as_ref().map_or(0, |_| px(META_LINE)) + sub_l.as_ref().map_or(0, |_| px(SMALL_LINE)) + if main_l.is_some() && sub_l.is_some() { px(2.0) } else { 0 };
        // One height whatever the right column holds, so cards of one kind share a layout.
        let hero_h = px(BIG_BOX).max(px(META_LINE) + px(2.0) + px(SMALL_LINE)).max(right_h);
        let bottom = y + hero_h;
        let big_base = baseline(bottom - px(BIG_BOX), px(BIG_BOX), &big);
        let mut x = pad;
        if let Some(b) = &bolt {
            cv.draw(b, x, big_base - digits / 2 - b.h / 2, t.blue, 255);
            x += lead;
        }
        put(&mut cv, &big, x, big_base, value_c);
        let mut ry = bottom - right_h;
        if let Some(l) = &main_l {
            put(&mut cv, l, w - pad - l.m.w, baseline(ry, px(META_LINE), l), main_c);
            ry += px(META_LINE) + px(2.0);
        }
        if let Some(l) = &sub_l {
            put(&mut cv, l, w - pad - l.m.w, baseline(ry, px(SMALL_LINE), l), t.dim);
        }
        y = bottom + px(10.0);

        // A thin bar, only for a known percentage.
        if d.percent >= 0 {
            let bh = px(4.0).max(3);
            cv.fill_rrect(pad, y, w - pad, y + bh, bh / 2, t.track, 255);
            if d.percent > 0 {
                let fill = pad + ((w - 2 * pad) as f32 * d.percent.min(100) as f32 / 100.0).round() as i32;
                cv.fill_rrect(pad, y, fill.max(pad + bh), y + bh, bh / 2, bar_c, 255);
            }
            y += bh + px(13.0);
            margin = px(13.0);
        }

        // The noise control of Sony headphones (painted later, in `paint_noise`), chart or not.
        let noise_slot = self.noise_shown(d).then(|| noise::Slot { x0: pad, x1: w - pad, y });
        if noise_slot.is_some() {
            y += px(noise::BLOCK) + px(noise::AFTER);
            margin = px(noise::AFTER);
        }

        // Earbuds: each bud and the case on its own chip (the big level is the device's own).
        if let Some(b) = d.buds.filter(|_| d.connected && !d.asleep) {
            let case_label = trf("Case {level}", &[("level", "")]).trim().to_string();
            let mut chips: Vec<(String, i32, bool)> = Vec::new();
            if b.left >= 0 {
                chips.push((tr("L"), b.left, b.left_charging));
            }
            if b.right >= 0 {
                chips.push((tr("R"), b.right, b.right_charging));
            }
            if let Some((level, on_power)) = b.case {
                chips.push((case_label, level, on_power));
            }
            if !chips.is_empty() {
                if d.percent >= 0 {
                    y -= px(4.0);
                }
                let (ch, gap) = (px(26.0), px(6.0));
                let n = chips.len() as i32;
                let cw = (w - 2 * pad - gap * (n - 1)) / n;
                for (i, (label, level, on_power)) in chips.iter().enumerate() {
                    let x = pad + i as i32 * (cw + gap);
                    cv.boxed(x, y, x + cw, y + ch, px(8.0), t.deep, t.stroke);
                    let v = line(&format!("{level}%"), f.card_small_b, light);
                    let l = fit_line(label, f.card_small, light, cw - 2 * px(8.0) - v.m.w - px(4.0));
                    let base = baseline(y, ch, &l);
                    put(&mut cv, &l, x + px(8.0), base, t.dim);
                    put(&mut cv, &v, x + cw - px(8.0) - v.m.w, base, if *on_power { t.blue } else { t.text });
                }
                y += ch + px(12.0);
                margin = px(12.0);
            }
        }

        // The spare battery in the headset's dock.
        if let Some(dock) = d.dock_text() {
            let l = fit_line(&trf("Dock battery: {dock}", &[("dock", &dock)]), f.card_small, light, w - 2 * pad);
            put(&mut cv, &l, pad, baseline(y, px(SMALL_LINE), &l), t.dim);
            y += px(SMALL_LINE) + px(10.0);
            margin = px(10.0);
        }

        // The DPI stages the mouse keeps on board, one segment each. A left click switches to that
        // stage, a right click changes its DPI.
        let mut dpi_hits = Vec::new();
        if let Some(dpi) = card_dpi(d) {
            let bh = px(32.0);
            let label = line(&tr("DPI"), f.card_small_b, light);
            put(&mut cv, &label, pad, baseline(y, bh, &label), t.dim);
            let bx0 = pad + label.m.w + px(10.0);
            cv.boxed(bx0, y, w - pad, y + bh, px(9.0), t.deep, t.stroke);
            for (i, (r, (_, v))) in dpi_segments(bx0, w - pad, y, bh, dpi.stages.len(), s).into_iter().zip(dpi.stages.iter()).enumerate() {
                let active = i == dpi.active;
                let hovered = !active && self.card_dpi_hover == Some(i);
                if active || hovered {
                    cv.fill_rrect(r[0], r[1], r[2], r[3], px(6.5), if active { t.accent } else { t.button_hover }, 255);
                }
                let font = if active { f.card_small_b } else { f.card_small };
                let mut l = line(&v.to_string(), font, light);
                if l.m.w > r[2] - r[0] - px(4.0) {
                    l = line(&format!("{}k", batteryhub::i18n::decimal(*v as f64 / 1000.0, 1)), font, light);
                }
                let c = if active {
                    t.on_accent
                } else if hovered {
                    t.text
                } else {
                    t.dim
                };
                put(&mut cv, &l, (r[0] + r[2] - l.m.w) / 2, baseline(r[1], r[3] - r[1], &l), c);
                dpi_hits.push(DpiHit { x0: r[0], x1: r[2], y0: r[1], y1: r[3], stage: i });
            }
            y += bh + px(13.0);
            margin = px(13.0);
        }

        if !show_chart {
            let h = (y - margin + px(PAD_BOTTOM)).min(tall);
            cv.px.truncate((w * h) as usize);
            return Rendered { w, h, px: cv.px, dpi_hits, chart: None, noise: noise_slot, noise_hits: None };
        }

        // The last 12 hours, now in the middle, and the next 12 hours as a forecast at the current
        // rate. Earbuds get one chart per bud, the left one over the right one. With the mouse on
        // the chart, the hour under it (level and change) replaces the title.
        let title_y = y;
        y += px(SMALL_LINE) + px(6.0);
        let axis = TimeAxis { x0: pad, x1: w - pad, now };
        let (from, to) = (axis.from(), axis.to());
        let lanes: Vec<(String, Option<String>, i32, bool)> = match d.buds.filter(|_| d.connected) {
            Some(b) => vec![
                (format!("{}#L", d.key), Some(tr("L")), if read_now { b.left } else { -1 }, b.left_charging),
                (format!("{}#R", d.key), Some(tr("R")), if read_now { b.right } else { -1 }, b.right_charging),
            ],
            None => vec![(d.key.clone(), None, if read_now { d.percent } else { -1 }, d.charging)],
        };
        let lane_h = if lanes.len() > 1 { px(BUD_CHART_H) } else { px(DEVICE_CHART_H) };
        let lane_gap = px(10.0);
        let (x0, x1) = (axis.x0, axis.x1);
        let xm = axis.x(now);
        let lw = 2.0 * s;
        let fill_a = if t.dark { 0.28 } else { 0.20 };
        let scrub = self.card_scrub.as_ref().filter(|(k, _)| *k == d.key).map(|(_, t)| *t);
        let first_top = y;
        let mut scrub_texts: Vec<(Option<String>, Option<f64>, Option<f64>)> = Vec::new();
        for (key, label, level, on_power) in &lanes {
            let (top, bottom) = (y, y + lane_h);
            let (pt, pb) = ((top + px(CHART_INSET)) as f32, (bottom - px(CHART_INSET)) as f32);
            cv.hline(x0, x1, pt as i32, t.stroke, 0.45, None);
            cv.hline(x0, x1, ((pt + pb) / 2.0).round() as i32, t.stroke, 0.55, Some((px(2.0).max(1), px(3.0).max(2))));
            cv.hline(x0, x1, pb as i32, t.stroke, 0.45, None);
            cv.vline(xm.round() as i32, pt as i32, pb as i32 + 1, t.dim, 0.35, Some((px(2.0).max(1), px(3.0).max(2))));
            let to_y = |l: f64| pb - (pb - pt) * (l.clamp(0.0, 100.0) / 100.0) as f32;
            let lane_now = *level >= 0;
            let series = if label.is_none() { series.clone() } else { self.history.series(key) };
            let lane_est = if label.is_none() {
                est
            } else {
                let st = batteryhub::stats::compute(&series, lane_now.then_some((*level, *on_power)));
                if !lane_now || *level >= 100 {
                    None
                } else if *on_power {
                    st.charge_estimate()
                } else {
                    st.discharge_estimate()
                }
            };
            // The past: one smooth curve per stretch of readings (gaps stay gaps), each piece in the
            // colour of the reading it leads to, with a soft fill under it.
            let segs = batteryhub::history::segments(&series, from, now);
            let curves: Vec<Vec<(batteryhub::history::Point, f64)>> = segs.iter().map(|s| batteryhub::history::curve(s)).collect();
            let mut runs: Vec<(COLORREF, Vec<(f32, f32)>)> = Vec::new();
            for curve in &curves {
                let mut run: Option<(COLORREF, Vec<(f32, f32)>)> = None;
                for pair in curve.windows(2) {
                    let ((a, ya), (b, yb)) = (pair[0], pair[1]);
                    let c = level_c(b.level as f64, b.charging());
                    let (pa, pb_) = ((axis.x(a.t), to_y(ya)), (axis.x(b.t), to_y(yb)));
                    match &mut run {
                        Some((rc, pts)) if *rc == c => pts.push(pb_),
                        _ => {
                            runs.extend(run.take());
                            run = Some((c, vec![pa, pb_]));
                        }
                    }
                }
                runs.extend(run);
            }
            for (c, pts) in &runs {
                cv.fill_under(pts, pt, pb, *c, fill_a);
            }
            // The forecast: dashed, without a fill, from the current level until empty (or full).
            let level_now = (*level).clamp(0, 100) as f64;
            if let Some(e) = lane_est {
                let room = if *on_power { 100.0 - level_now } else { level_now };
                let reach = now + ((room / e.rate) * 3600.0).min((to - now) as f64) as u64;
                let end_level = batteryhub::stats::project(level_now, e.rate, *on_power, reach - now);
                // On battery the forecast turns red where it reaches the red-warning level.
                let th_f = th as f64;
                let cross = (!*on_power && level_now > th_f && end_level < th_f)
                    .then(|| now + ((level_now - th_f) / e.rate * 3600.0) as u64)
                    .filter(|&t| t > now && t < reach);
                let mut dash = |a: (u64, f64), b: (u64, f64), c: COLORREF| {
                    cv.stroke_dashed(&[(axis.x(a.0), to_y(a.1)), (axis.x(b.0), to_y(b.1))], 1.75 * s, c, 0.75, 4.0 * s, 4.0 * s);
                };
                match cross {
                    Some(t_red) => {
                        dash((now, level_now), (t_red, th_f), normal);
                        dash((t_red, th_f), (reach, end_level), t.red);
                    }
                    None => dash((now, level_now), (reach, end_level), level_c(level_now, *on_power)),
                }
                if reach < to {
                    dash((reach, end_level), (to, end_level), level_c(end_level, *on_power));
                }
            }
            for (c, pts) in &runs {
                cv.stroke(pts, lw, *c, 1.0);
            }
            if let Some(last) = curves.last().and_then(|c| c.last()) {
                let (lx, ly, c) = (axis.x(last.0.t), to_y(last.1), level_c(last.0.level as f64, last.0.charging()));
                cv.dot(lx, ly, 5.5 * s, c, 0.22);
                cv.dot(lx, ly, 3.0 * s, c, 1.0);
            }
            if let Some(l) = label {
                let m = line(l, f.card_small, light);
                put(&mut cv, &m, x0 + px(3.0), pt as i32 + px(2.0) + m.ascent, if lane_now { t.text } else { t.dim });
            }
            // The hour under the mouse.
            if let Some(at) = scrub {
                let open_until = if lane_now { now } else { 0 };
                let value_at = |at: u64| -> Option<f64> {
                    if at <= now {
                        batteryhub::stats::level_at(&series, at, open_until).map(|p| p.level as f64)
                    } else {
                        lane_est.map(|e| batteryhub::stats::project(level_now, e.rate, *on_power, at - now))
                    }
                };
                let sx = axis.x(at);
                cv.vline(sx.round() as i32, pt as i32, pb as i32 + 1, t.dim, 0.7, None);
                let v = if at.abs_diff(now) < 90 && lane_now { Some(level_now) } else { value_at(at) };
                if let Some(v) = v {
                    // On the past side the dot sits on the curve; the title keeps the reading.
                    let on_curve = curves.iter().find_map(|line| batteryhub::history::curve_at(line, at)).filter(|_| at <= now).unwrap_or(v);
                    let c = level_c(v, *on_power && at >= now);
                    cv.dot(sx, to_y(on_curve), 5.5 * s, c, 0.22);
                    cv.dot(sx, to_y(on_curve), 3.0 * s, c, 1.0);
                }
                scrub_texts.push((label.clone(), v, value_at(at.saturating_sub(3600))));
            }
            y = bottom + lane_gap;
        }
        let bottom = y - lane_gap;
        let title_text = match scrub {
            Some(at) => {
                let clock = if at.abs_diff(now) < 90 {
                    tr("Now")
                } else {
                    let l = batteryhub::dashboard::local(at);
                    format!("{:02}:{:02}", l.hour, l.minute)
                };
                let approx = if at > now { "≈ " } else { "" };
                let parts: Vec<String> = scrub_texts
                    .iter()
                    .map(|(label, v, before)| {
                        let side = label.as_ref().map(|l| format!("{l} ")).unwrap_or_default();
                        match v {
                            // One chart: the level and its change over the hour before.
                            Some(v) if label.is_none() => {
                                let change = before.map(|p| format!("   {} / 1 h", fmt_change(v - p))).unwrap_or_default();
                                format!("{approx}{}%{change}", v.round())
                            }
                            Some(v) => format!("{side}{approx}{}%", v.round()),
                            None if label.is_none() => tr("no reading"),
                            None => format!("{side}-"),
                        }
                    })
                    .collect();
                let forecast = if at > now && scrub_texts.iter().any(|p| p.1.is_some()) { format!("   ({})", tr("forecast")) } else { String::new() };
                format!("{clock}   {}{forecast}", parts.join("   "))
            }
            None => tr("Last 12 hours and the next 12 (forecast)"),
        };
        let title = fit_line(&title_text, f.card_small, light, w - 2 * pad);
        put(&mut cv, &title, pad, baseline(title_y, px(SMALL_LINE), &title), if scrub.is_some() { t.text } else { t.dim });
        let ay = bottom + px(6.0);
        let ago = line(&tr("12h ago"), f.card_small, light);
        let now_l = line(&tr("Now"), f.card_small, light);
        let ahead = line(&tr("in 12h"), f.card_small, light);
        let base = baseline(ay, px(SMALL_LINE), &ago);
        put(&mut cv, &ago, x0, base, t.dim);
        let nx = xm.round() as i32 - now_l.m.w / 2;
        if nx > x0 + ago.m.w + px(4.0) && nx + now_l.m.w < x1 - ahead.m.w - px(4.0) {
            put(&mut cv, &now_l, nx, base, t.text);
        }
        put(&mut cv, &ahead, x1 - ahead.m.w, base, t.dim);
        let h = (ay + px(SMALL_LINE) + px(PAD_BOTTOM)).min(tall);
        cv.px.truncate((w * h) as usize);
        Rendered { w, h, px: cv.px, dpi_hits, chart: Some([x0, first_top, x1, bottom]), noise: noise_slot, noise_hits: None }
    }

    /// An add-on's reading: the card it draws, in the dashboard's colours; without one, a card
    /// with what it says.
    fn render_reading_card(&self, d: &DeviceStatus) -> Rendered {
        let look = self.card_look(d);
        let t = &look.t;
        // As in addons/draw.rs.
        let colors = [look.bg, t.text, t.dim, look.border, t.accent, t.blue, t.red, t.track].map(|c| c.0);
        match drawn::hover(d, &colors, look.light(), self.scale()) {
            Some(p) => Rendered { w: p.w, h: p.h, px: p.px, dpi_hits: Vec::new(), chart: None, noise: None, noise_hits: None },
            None => self.render_addon_card(d),
        }
    }

    /// An add-on's device: what it says and what a click does.
    fn render_addon_card(&self, d: &DeviceStatus) -> Rendered {
        let Some(f) = self.fonts.as_ref() else { return Rendered::empty() };
        let look = self.card_look(d);
        let (t, light, s) = (look.t, look.light(), self.scale());
        let px = |v: f32| (v * s).round() as i32;
        let pad = px(PAD_X);
        let said = addon_host::device_said(&d.key).unwrap_or_default();
        let muted = said.alt;
        let head = header_layout(&d.name, "", f.card_name, f.card_small, light, s);
        let big = line(&d.level(), f.card_speed, light);
        let hint = line(&addon_host::said_text(&said.label), f.card_small, light);
        let w = head.w.max(2 * pad + big.m.w.max(hint.m.w)).min(px(MAX_W));
        let tall = px(200.0);
        let mut cv = Canvas { w, h: tall, px: vec![0; (w * tall) as usize] };
        let icon = if d.is_system() { device_icon(d, f.card_icon, light) } else { said_icon(d, &said, muted, f.card_icon, light) };
        let mut y = draw_header(&mut cv, &head, &icon, &look, f, s) + px(12.0);
        put(&mut cv, &big, pad, baseline(y, px(26.0), &big), if muted { t.red } else { t.text });
        y += px(26.0) + px(4.0);
        put(&mut cv, &hint, pad, baseline(y, px(SMALL_LINE), &hint), t.dim);
        let h = (y + px(SMALL_LINE) + px(PAD_BOTTOM)).min(tall);
        cv.px.truncate((w * h) as usize);
        Rendered { w, h, px: cv.px, dpi_hits: Vec::new(), chart: None, noise: None, noise_hits: None }
    }

    /// Foreground input-method status: current Windows-style indicator and layout/IME details.
    fn render_input_method_card(&self, d: &DeviceStatus) -> Rendered {
        let Some(f) = self.fonts.as_ref() else { return Rendered::empty() };
        let look = self.card_look(d);
        let (t, light, s) = (look.t, look.light(), self.scale());
        let px = |v: f32| (v * s).round() as i32;
        let pad = px(PAD_X);
        let detail = self.input_method.as_ref().map(|r| r.detail.as_str()).unwrap_or("");
        let head = header_layout(&d.name, "", f.card_name, f.card_small, light, s);
        let big = line(&d.level(), f.card_speed, light);
        let room = px(MAX_W) - 2 * pad;
        let hint = (!detail.is_empty()).then(|| fit_line(detail, f.card_small, light, room));
        let hint_w = hint.as_ref().map_or(0, |l| l.m.w);
        let w = head.w.max(2 * pad + big.m.w.max(hint_w)).min(px(MAX_W));
        let tall = px(200.0);
        let mut cv = Canvas { w, h: tall, px: vec![0; (w * tall) as usize] };
        let icon = device_icon(d, f.card_icon, light);
        let mut y = draw_header(&mut cv, &head, &icon, &look, f, s) + px(12.0);
        put(&mut cv, &big, pad, baseline(y, px(26.0), &big), t.text);
        y += px(26.0);
        if let Some(hint) = hint {
            y += px(4.0);
            put(&mut cv, &hint, pad, baseline(y, px(SMALL_LINE), &hint), t.dim);
            y += px(SMALL_LINE);
        }
        let h = (y + px(PAD_BOTTOM)).min(tall);
        cv.px.truncate((w * h) as usize);
        Rendered { w, h, px: cv.px, dpi_hits: Vec::new(), chart: None, noise: None, noise_hits: None }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use batteryhub::cardfx::premul;
    use batteryhub::device::Buds;

    pub(super) fn theme(name: &str) -> Theme {
        let p = batteryhub::palettes::find(name, true).or_else(|| batteryhub::palettes::find(name, false)).expect("a theme");
        Theme::of(p)
    }

    pub(super) fn app(t: Theme, scale: f32) -> App {
        let mut a = App { card_theme: Some(t), test_scale: Some(scale), ..Default::default() };
        a.ensure_fonts();
        a
    }

    pub(super) fn mouse(percent: i32) -> DeviceStatus {
        DeviceStatus {
            key: "test:mouse".into(),
            name: "Logitech G PRO X SUPERLIGHT".into(),
            kind: DeviceKind::Mouse,
            percent,
            connected: true,
            via: "Logitech receiver".into(),
            ..Default::default()
        }
    }

    fn device(a: &App, d: &DeviceStatus, opts: (bool, bool)) -> Rendered {
        a.render_device_card(d, batteryhub::history::now_secs(), Some("measured 3 min ago"), opts, 20)
    }

    /// Opaque pixels of exactly `c` (the inside of bars, segments and thick strokes).
    fn count(px: &[u32], c: COLORREF) -> usize {
        px.iter().filter(|&&p| p == premul(c, 255)).count()
    }

    /// Rows of the card that hold the bar's track.
    fn bar_rows(r: &Rendered, track: COLORREF) -> Vec<i32> {
        (0..r.h).filter(|&y| r.px[(y * r.w) as usize..((y + 1) * r.w) as usize].iter().filter(|&&p| p == premul(track, 255)).count() > 20).collect()
    }

    fn lang(code: &str) -> HashMap<String, String> {
        let text = std::fs::read_to_string(format!("lang/{code}.txt")).unwrap();
        text.lines().filter_map(|l| l.split_once(" = ")).map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn what_an_add_ons_device_says_fades_over_in_place() {
        let mut a = app(theme("Onyx"), 1.0);
        let key = "addon:microphone";
        let said = |sig| Rc::new(CardContent { sig, key: key.into(), w: 40, h: 20, px: vec![0; 800], half: Default::default(), dpi_hits: Vec::new(), chart: None, noise: None });
        let look = a.card_look(&mouse(50));
        a.card_anim = crate::CardAnim { visible: true, showing: true, content: Some(said(1)), ..Default::default() };
        assert!(a.begin_card(said(2), key, (0, 0, 10), false, &look));
        let at = a.card_anim.at;
        assert!(at.is_some() && a.card_anim.prev.as_ref().is_some_and(|p| p.2.sig == 1));
        // Turned further during the fade: it goes on from the same picture, it does not start again.
        a.begin_card(said(3), key, (0, 0, 10), false, &look);
        assert!(a.card_anim.at == at && a.card_anim.prev.as_ref().is_some_and(|p| p.2.sig == 1));
        assert_eq!(a.card_anim.content.as_ref().map(|c| c.sig), Some(3));
    }

    #[test]
    fn cards_wear_the_dashboard_theme() {
        for name in ["Onyx", "Apricot", "Pearl", "Neon"] {
            let t = theme(name);
            let a = app(t, 1.0);
            let look = a.card_look(&mouse(60));
            assert_eq!((look.bg, look.border), (t.panel, t.stroke), "{name}");
            // Neon gives the first device its own colour.
            assert_eq!(look.t.accent, t.tint(0), "{name}");
            let r = device(&a, &mouse(60), (true, true));
            assert!(count(&r.px, t.text) > 20, "{name}: name and level in the theme's text colour");
            assert!(count(&r.px, look.t.accent) > 20, "{name}: the bar in the accent");
            assert!(count(&r.px, look.bg) == 0, "{name}: the panel is left to compose_card");
            // Text masks follow the theme, not the taskbar.
            assert_eq!(look.light(), !t.dark);
        }
    }

    #[test]
    fn a_change_of_look_draws_the_card_again() {
        let mut a = app(theme("Onyx"), 1.0);
        let d = mouse(60);
        let now = batteryhub::history::now_secs();
        let first = a.card_signature(&d, now, None);
        assert_eq!(first, a.card_signature(&d, now, None));
        a.card_theme = Some(theme("Apricot"));
        let apricot = a.card_signature(&d, now, None);
        assert_ne!(first, apricot);
        a.level_colors = true;
        let green = a.card_signature(&d, now, None);
        assert_ne!(apricot, green);
        a.grey_card = true;
        assert_ne!(green, a.card_signature(&d, now, None));
    }

    #[test]
    fn grey_card_stays_neutral_in_both_kinds_of_theme() {
        let dark = CardLook::new(theme("Ocean"), true, false);
        assert_eq!((dark.bg, dark.border), (rgb(44, 44, 44), rgb(70, 70, 70)));
        let light = CardLook::new(theme("Apricot"), true, false);
        assert_eq!((light.bg, light.border), (rgb(249, 249, 249), rgb(214, 214, 214)));
        // The rest keeps the theme.
        assert_eq!(light.t.text, theme("Apricot").text);
    }

    #[test]
    fn a_card_picture_has_the_frame_s_corners() {
        use batteryhub::custom_icon::Sprite;
        let t = theme("Onyx");
        for scale in [1.0, 1.5] {
            let a = app(t, scale);
            let r = device(&a, &mouse(60), (true, true));
            let radius = card_radius(scale);
            assert_eq!(radius, (15.0 * scale).round() as i32);
            let mut px = r.px.clone();
            blend_background(&Sprite { w: 2, h: 2, px: vec![0xFFC0_4080; 4] }, r.w, r.h, radius, t.panel, 40, &mut px);
            let content = |px: Vec<u32>| Rc::new(CardContent { sig: 0, key: "k".into(), w: r.w, h: r.h, px, half: Default::default(), dpi_hits: Vec::new(), chart: None, noise: None });
            let bg = CardBg { bx: 0, bw: r.w, h: r.h, radius, bg: t.panel, border: t.stroke };
            let mut frame = vec![0u32; (r.w * r.h) as usize];
            compose_card(&mut frame, r.w as usize, r.w, r.h, &bg, &[], &mut BlurScratch::default());
            let mut with = vec![0u32; (r.w * r.h) as usize];
            compose_card(&mut with, r.w as usize, r.w, r.h, &bg, &[(content(px), 1.0, 0)], &mut BlurScratch::default());
            // Nothing of the picture outside the frame's rounded corners, the border stays.
            for (i, (&f, &p)) in frame.iter().zip(&with).enumerate() {
                if f >> 24 == 0 {
                    assert_eq!(p >> 24, 0, "pixel {i}");
                }
            }
            assert_eq!(with[(r.w / 2) as usize], premul(t.stroke, 255));
            assert_eq!(with[(r.h / 2 * r.w + r.w / 2) as usize] >> 24, 255);
        }
    }

    #[test]
    fn a_normal_level_is_yellow_or_green_only_with_colour_by_level() {
        let t = theme("Onyx");
        let yellow = [ui::band_color(settings::LevelBand::Mid, false), ui::band_color(settings::LevelBand::Mid, true)];
        for level_colors in [false, true] {
            let mut a = app(t, 1.0);
            a.level_colors = level_colors;
            for percent in [21, 50, 96] {
                // Up to twice the warning level (20 here) is the widget's yellow band.
                let mid = level_colors && percent <= 40;
                let normal = if !level_colors { t.accent } else { ui::band_color(if mid { settings::LevelBand::Mid } else { settings::LevelBand::High }, false) };
                let r = device(&a, &mouse(percent), (true, true));
                assert!(count(&r.px, normal) > 20, "{percent}% colours={level_colors}");
                assert!(mid || yellow.iter().all(|&c| count(&r.px, c) == 0));
                assert_eq!(count(&r.px, t.red), 0);
            }
        }
    }

    #[test]
    fn states_take_their_colours() {
        let t = theme("Onyx");
        let a = app(t, 1.0);
        // At the threshold (20 here) the level is low: red number and bar.
        let at = device(&a, &mouse(20), (false, true));
        assert!(count(&at.px, t.red) > 40);
        assert_eq!(count(&at.px, t.accent), 0);
        // 0 %: an empty track.
        let empty = device(&a, &mouse(0), (false, true));
        let rows = bar_rows(&empty, t.track);
        assert!(!rows.is_empty());
        for y in rows {
            assert!(empty.px[(y * empty.w) as usize..((y + 1) * empty.w) as usize].iter().all(|&p| p != premul(t.red, 255)));
        }
        // Charging is blue, even when low, with no red.
        let charging = device(&a, &DeviceStatus { charging: true, ..mouse(15) }, (false, true));
        assert!(count(&charging.px, t.blue) > 40);
        assert_eq!(count(&charging.px, t.red), 0);
        // Full on power: the normal colour.
        let full = device(&a, &DeviceStatus { charging: true, full: true, ..mouse(100) }, (false, true));
        assert!(count(&full.px, t.accent) > 20);
        // Asleep, gone, or no report yet: dim, even when low; the level stays the last one known.
        for d in [
            DeviceStatus { asleep: true, ..mouse(12) },
            DeviceStatus { connected: false, ..mouse(12) },
            DeviceStatus { awaiting_report: true, ..mouse(12) },
        ] {
            let r = device(&a, &d, (false, true));
            assert_eq!(count(&r.px, t.red), 0);
            assert_eq!(count(&r.px, t.accent), 0);
            assert!(count(&r.px, t.dim) > 20);
        }
        // No percentage ("?" or the device's word): no bar.
        for d in [mouse(-1), DeviceStatus { level_text: "Low".into(), ..mouse(-1) }] {
            let r = device(&a, &d, (false, true));
            assert!(bar_rows(&r, t.track).is_empty());
            assert!(count(&r.px, t.text) > 10);
        }
    }

    #[test]
    fn buds_dock_and_options_change_the_layout() {
        let t = theme("Onyx");
        let a = app(t, 1.0);
        let plain = device(&a, &mouse(70), (true, true));
        let buds = DeviceStatus { kind: DeviceKind::Earbuds, buds: Some(Buds { left: 83, right: 71, case: Some((56, false)), ..Default::default() }), ..mouse(71) };
        let with_buds = device(&a, &buds, (true, true));
        // Three chips and two charts, one per bud.
        assert!(with_buds.h > plain.h + 60);
        assert!(count(&with_buds.px, t.deep) > 100);
        let dock = device(&a, &DeviceStatus { dock_percent: Some(63), ..mouse(70) }, (true, true));
        assert!(dock.h > plain.h);
        let no_chart = device(&a, &mouse(70), (false, true));
        assert!(no_chart.chart.is_none() && no_chart.h < plain.h - 60);
        let no_time = device(&a, &mouse(70), (true, false));
        assert_eq!(no_time.h, plain.h);
        assert!(plain.chart.is_some() && no_time.chart.is_some());
    }

    #[test]
    fn dpi_segments_are_what_is_drawn_and_clicked() {
        let segs = dpi_segments(100, 300, 10, 32, 4, 1.0);
        assert_eq!(segs.len(), 4);
        assert_eq!((segs[0][0], segs[3][2]), (103, 297));
        for pair in segs.windows(2) {
            assert_eq!(pair[1][0] - pair[0][2], 2);
            assert!((pair[1][2] - pair[1][0]).abs_diff(pair[0][2] - pair[0][0]) <= 1);
        }
        assert!(segs.iter().all(|r| (r[1], r[3]) == (13, 39)));
        let centres: Vec<i32> = segs.iter().map(|r| (r[0] + r[2]) / 2).collect();
        assert!(centres.windows(2).all(|c| (c[1] - c[0] - 49).abs() <= 1));

        let t = theme("Onyx");
        for scale in [1.0, 1.25, 1.5] {
            let mut a = app(t, scale);
            let d = DeviceStatus { dpi: Some(DpiState { active: 1, stages: vec![(1, 400), (2, 800), (3, 1600), (4, 25600)] }), ..mouse(96) };
            let r = device(&a, &d, (true, true));
            assert_eq!(r.dpi_hits.len(), 4);
            let at = |r: &Rendered, h: &DpiHit| r.px[((h.y0 + h.y1) / 2 * r.w + h.x0 + 2) as usize];
            assert_eq!(at(&r, &r.dpi_hits[1]), premul(t.accent, 255));
            assert_eq!(at(&r, &r.dpi_hits[2]), premul(t.deep, 255));
            // The widest value fits its segment.
            let f = a.fonts.as_ref().unwrap();
            let h = &r.dpi_hits[3];
            assert!(line("25600", f.card_small, false).m.w <= h.x1 - h.x0 - (4.0 * scale) as i32);
            a.card_dpi_hover = Some(2);
            let hovered = device(&a, &d, (true, true));
            assert_eq!(at(&hovered, &hovered.dpi_hits[2]), premul(t.button_hover, 255));
            assert_eq!(at(&hovered, &hovered.dpi_hits[1]), premul(t.accent, 255));
            // Same rectangles whatever is highlighted.
            assert!(r.dpi_hits.iter().zip(&hovered.dpi_hits).all(|(p, q)| (p.x0, p.x1, p.y0, p.y1) == (q.x0, q.x1, q.y0, q.y1)));
        }
    }

    #[test]
    fn the_chart_s_edges_are_twelve_hours_either_side_of_now() {
        let now = 1_795_300_000 + 37 * 60;
        let axis = TimeAxis { x0: 16, x1: 308, now };
        assert_eq!(axis.x(now - 12 * 3600), 16.0);
        assert_eq!(axis.x(now), 162.0);
        assert_eq!(axis.x(now + 12 * 3600), 308.0);
        let left = axis.pick(16);
        assert!(left >= now - 12 * 3600 && left < now - 11 * 3600);
        assert_eq!(axis.pick(162), now);
        let right = axis.pick(308);
        assert!(right <= now + 12 * 3600 && right > now + 11 * 3600);
        // Past the ends: the ends.
        assert_eq!(axis.pick(0), left);
        assert_eq!(axis.pick(400), right);
        // The card reports the same edges it drew from.
        let a = app(theme("Onyx"), 1.0);
        let r = device(&a, &mouse(80), (true, true));
        let [x0, top, x1, bottom] = r.chart.unwrap();
        assert_eq!((x0, x1), (16, r.w - 16));
        assert!(top > 0 && bottom > top && bottom < r.h);
    }

    #[test]
    fn ukrainian_texts_fit_at_every_scale() {
        let uk = lang("uk");
        let via = &uk["Logitech receiver"];
        assert_eq!(via, "Приймач Logitech");
        let left = uk["about {time} left"].replace("{time}", "6 д 19 год");
        let unsure = &uk["Time left: not enough data yet"];
        let age = uk["measured {age}"].replace("{age}", &uk["{time} ago"].replace("{time}", "59 хв"));
        for scale in [1.0, 1.25, 1.5] {
            let px = |v: f32| (v * scale).round() as i32;
            let f = Fonts::new(scale, TEXT_SIZE_DEFAULT, false);
            let name = "Logitech G PRO X SUPERLIGHT";
            let head = header_layout(name, via, f.card_name, f.card_small, false, scale);
            assert_eq!(head.name.m.w, line(name, f.card_name, false).m.w, "{scale}: the whole name");
            assert_eq!(head.via.as_ref().unwrap().m.w, line(via, f.card_small, false).m.w, "{scale}: the whole connection");
            assert!(head.w <= px(MAX_W) && head.w >= px(MIN_W));
            if !head.two_lines {
                let used = 2 * px(PAD_X) + px(ICON_SLOT) + px(ICON_GAP) + head.name.m.w + px(HEAD_GAP) + head.via.as_ref().unwrap().m.w;
                assert!(used <= head.w);
            }
            // A really long name ends in "…" and leaves the card at its widest.
            let long = "Logitech G PRO X SUPERLIGHT 2 DEX Wireless Gaming Mouse Special Edition";
            let cut = header_layout(long, via, f.card_name, f.card_small, false, scale);
            assert_eq!(cut.w, px(MAX_W));
            assert!(cut.name.m.w < line(long, f.card_name, false).m.w);
            assert!(cut.name.m.w <= cut.w - 2 * px(PAD_X) - px(ICON_SLOT) - px(ICON_GAP));
            // The right column beside "100%": the time left and the age fit, or end in "…".
            let room = px(MIN_W) - 2 * px(PAD_X) - line("100%", f.card_big, false).m.w - px(12.0);
            for (text, font) in [(left.as_str(), f.card_meta), (unsure.as_str(), f.card_meta), (age.as_str(), f.card_small)] {
                let l = fit_line(text, font, false, room);
                assert!(l.m.w <= room, "{scale}: {text}");
            }
            assert_eq!(fit_line(&left, f.card_meta, false, room).m.w, line(&left, f.card_meta, false).m.w, "{scale}: {left}");
            // Scale labels: their column is measured before the chart.
            let labels = ["100%", "0%", "95 °C", "203 °F", "500M/s"];
            let widest = labels.iter().map(|l| line(l, f.card_small, false).m.w).max().unwrap();
            assert!(widest < px(70.0));
        }
    }

    /// A PNG without compression (stored deflate blocks): enough for previews, no dependency.
    fn write_png(path: &str, w: usize, h: usize, rgb: &[u8]) {
        fn crc32(data: &[u8]) -> u32 {
            let mut c = 0xFFFF_FFFFu32;
            for &b in data {
                c ^= b as u32;
                for _ in 0..8 {
                    c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
                }
            }
            !c
        }
        let mut raw = Vec::with_capacity((w * 3 + 1) * h);
        for row in rgb.chunks_exact(w * 3) {
            raw.push(0);
            raw.extend_from_slice(row);
        }
        let mut z = vec![0x78, 0x01];
        let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
        for (i, b) in blocks.iter().enumerate() {
            z.push((i + 1 == blocks.len()) as u8);
            z.extend((b.len() as u16).to_le_bytes());
            z.extend((!(b.len() as u16)).to_le_bytes());
            z.extend_from_slice(b);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for &x in &raw {
            a = (a + x as u32) % 65521;
            b = (b + a) % 65521;
        }
        z.extend((b << 16 | a).to_be_bytes());
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |kind: &[u8], data: &[u8]| {
            out.extend((data.len() as u32).to_be_bytes());
            let mut c = kind.to_vec();
            c.extend_from_slice(data);
            out.extend_from_slice(&c);
            out.extend(crc32(&c).to_be_bytes());
        };
        let mut ihdr = (w as u32).to_be_bytes().to_vec();
        ihdr.extend((h as u32).to_be_bytes());
        ihdr.extend([8, 2, 0, 0, 0]);
        chunk(b"IHDR", &ihdr);
        chunk(b"IDAT", &z);
        chunk(b"IEND", &[]);
        std::fs::write(path, out).unwrap();
    }

    /// Cards laid out on a sheet at their natural size, each composed by `compose_card` like on screen.
    struct Sheet {
        cards: Vec<(Vec<u32>, i32, i32)>,
        backdrop: COLORREF,
    }

    impl Sheet {
        fn add(&mut self, r: &Rendered, look: &CardLook, s: f32) {
            let content = Rc::new(CardContent { sig: 0, key: "k".into(), w: r.w, h: r.h, px: r.px.clone(), half: Default::default(), dpi_hits: Vec::new(), chart: None, noise: None });
            let bg = CardBg { bx: 0, bw: r.w, h: r.h, radius: card_radius(s), bg: look.bg, border: look.border };
            let mut px = vec![0u32; (r.w * r.h) as usize];
            compose_card(&mut px, r.w as usize, r.w, r.h, &bg, &[(content, 1.0, 0)], &mut BlurScratch::default());
            self.cards.push((px, r.w, r.h));
        }

        fn save(&self, name: &str, per_row: usize) {
            let gap = 24;
            let rows: Vec<&[(Vec<u32>, i32, i32)]> = self.cards.chunks(per_row).collect();
            let width = rows.iter().map(|r| r.iter().map(|c| c.1 + gap).sum::<i32>()).max().unwrap_or(0) + gap;
            let height = rows.iter().map(|r| r.iter().map(|c| c.2).max().unwrap_or(0) + gap).sum::<i32>() + gap;
            let (br, bgc, bb) = split(self.backdrop);
            let mut rgb: Vec<u8> = [br, bgc, bb].repeat((width * height) as usize);
            let mut y = gap;
            for row in rows {
                let mut x = gap;
                for (px, w, h) in row {
                    for yy in 0..*h {
                        for xx in 0..*w {
                            let p = px[(yy * w + xx) as usize];
                            let a = p >> 24;
                            let at = (((y + yy) * width + x + xx) * 3) as usize;
                            for (k, shift) in [16, 8, 0].into_iter().enumerate() {
                                let d = rgb[at + k] as u32;
                                rgb[at + k] = (((p >> shift) & 255) + d * (255 - a) / 255).min(255) as u8;
                            }
                        }
                    }
                    x += w + gap;
                }
                y += row.iter().map(|c| c.2).max().unwrap_or(0) + gap;
            }
            write_png(&format!("target/previews/card-{name}.png"), width as usize, height as usize, &rgb);
        }
    }

    /// Readings every ten minutes from `from` hours ago until now: (hours ago, level, charging).
    fn record(a: &mut App, key: &str, steps: &[(f64, i32, bool)]) {
        let now = batteryhub::history::now_secs();
        for pair in steps.windows(2) {
            let ((h0, l0, c0), (h1, l1, _)) = (pair[0], pair[1]);
            let n = ((h0 - h1) * 6.0).round().max(1.0) as i32;
            for i in 0..n {
                let k = i as f64 / n as f64;
                let t = now - ((h0 + (h1 - h0) * k) * 3600.0) as u64;
                let level = (l0 as f64 + (l1 - l0) as f64 * k).round() as i32;
                a.history.record(key, t, level, c0, false, 4 * 3600);
            }
        }
        if let Some(&(_, l, c)) = steps.last() {
            a.history.record(key, now, l, c, false, 4 * 3600);
        }
    }

    /// The sample Sony ULT WEAR (a Bluetooth key: its card has the noise control).
    const ULT: &str = "bt:test-ult";

    fn sample_app(t: Theme, scale: f32, level_colors: bool) -> App {
        let mut a = app(t, scale);
        a.level_colors = level_colors;
        record(&mut a, "test:mouse", &[(11.5, 52, true), (10.6, 99, false), (0.0, 96, false)]);
        record(&mut a, ULT, &[(10.0, 100, false), (0.0, 84, false)]);
        // The ULT WEAR's noise control has read "noise cancelling".
        crate::noise::tests::confirmed(&mut a, ULT, batteryhub::drivers::sony_mdr::noise::Mode::Cancel);
        record(&mut a, "test:kb", &[(9.0, 64, false), (2.0, 22, false), (1.9, 22, true), (0.0, 48, true)]);
        record(&mut a, "test:low", &[(12.0, 38, false), (0.0, 11, false)]);
        record(&mut a, "test:buds#L", &[(8.0, 100, false), (0.0, 83, false)]);
        record(&mut a, "test:buds#R", &[(8.0, 100, false), (0.0, 71, false)]);
        record(&mut a, "test:buds", &[(8.0, 100, false), (0.0, 71, false)]);
        a
    }

    fn devices() -> Vec<DeviceStatus> {
        let now = batteryhub::history::now_secs();
        let at = |minutes: u64| Some(now - minutes * 60);
        let dpi = Some(DpiState { active: 1, stages: vec![(1, 400), (2, 800), (3, 1600), (4, 25600)] });
        vec![
            DeviceStatus { measured_at: at(3), dpi, ..mouse(96) },
            DeviceStatus { key: ULT.into(), name: "ULT WEAR".into(), kind: DeviceKind::Headset, via: "Bluetooth".into(), measured_at: at(8), noise: Some(crate::noise::tests::CAPS), ..mouse(84) },
            DeviceStatus { key: "test:kb".into(), name: "Wave 75".into(), kind: DeviceKind::Keyboard, via: "USB".into(), charging: true, measured_at: at(0), ..mouse(48) },
            DeviceStatus { key: "test:low".into(), name: "Arc Controller".into(), kind: DeviceKind::Gamepad, via: "2.4 GHz receiver".into(), measured_at: at(2), ..mouse(11) },
            DeviceStatus {
                key: "test:buds".into(),
                name: "Buds Mini".into(),
                kind: DeviceKind::Earbuds,
                via: "Bluetooth".into(),
                buds: Some(Buds { left: 83, right: 71, case: Some((56, false)), ..Default::default() }),
                measured_at: at(2),
                ..mouse(71)
            },
        ]
    }

    #[test]
    #[ignore = "writes card pictures from sample readings"]
    fn paint_card_previews() {
        batteryhub::i18n::set_language("uk");
        std::fs::create_dir_all("target/previews").unwrap();
        for (name, zoom) in [("Onyx", 100), ("Apricot", 100), ("Pearl", 100), ("Neon", 100), ("Onyx", 125), ("Apricot", 125), ("Onyx", 150), ("Apricot", 150)] {
            let t = theme(name);
            let s = zoom as f32 / 100.0;
            let backdrop = if t.dark { rgb(52, 56, 64) } else { rgb(198, 206, 218) };
            let mut a = sample_app(t, s, false);
            let look = |a: &App, d: &DeviceStatus| a.card_look(d);
            let now = batteryhub::history::now_secs();
            let mut sheet = Sheet { cards: Vec::new(), backdrop };
            for (i, d) in devices().iter().enumerate() {
                let age = d.measured_at.map(|at| card_measurement_age(at, now).0);
                sheet.add(&a.render_card(d, now, age.as_deref()), &look(&a, d), s);
                if i == 0 {
                    // The same mouse with "Colour by level" on.
                    let mut green = sample_app(t, s, true);
                    sheet.add(&green.render_card(d, now, age.as_deref()), &look(&green, d), s);
                }
            }
            sheet.save(&format!("{name}-{zoom}-devices"), 3);
        }

        // States, options and a picture behind the card (Onyx and Apricot at 100 %).
        for name in ["Onyx", "Apricot"] {
            let t = theme(name);
            let mut a = sample_app(t, 1.0, false);
            let now = batteryhub::history::now_secs();
            let mut sheet = Sheet { cards: Vec::new(), backdrop: if t.dark { rgb(52, 56, 64) } else { rgb(198, 206, 218) } };
            let m = devices()[0].clone();
            let states = [
                DeviceStatus { asleep: true, measured_at: Some(now - 28 * 60), dpi: None, ..m.clone() },
                DeviceStatus { connected: false, dpi: None, ..m.clone() },
                DeviceStatus { awaiting_report: true, dpi: None, ..m.clone() },
                DeviceStatus { charging: true, full: true, ..DeviceStatus { key: "test:kb".into(), name: "Wave 75".into(), kind: DeviceKind::Keyboard, via: "USB".into(), ..mouse(100) } },
                DeviceStatus { key: "test:x".into(), name: "Nova Air".into(), kind: DeviceKind::Headset, via: "Bluetooth".into(), dock_percent: Some(63), ..mouse(-1) },
                DeviceStatus { key: "test:y".into(), name: "Aero".into(), level_text: "Low".into(), ..mouse(-1) },
            ];
            for d in &states {
                let age = d.measured_at.map(|at| card_measurement_age(at, now).0);
                sheet.add(&a.render_card(d, now, age.as_deref()), &a.card_look(d), 1.0);
            }
            // Without chart, without time, and the hour under the mouse.
            let age = card_measurement_age(now - 180, now).0;
            for opts in [(false, true), (true, false)] {
                sheet.add(&a.render_device_card(&m, now, Some(&age), opts, 15), &a.card_look(&m), 1.0);
            }
            a.card_scrub = Some((m.key.clone(), now - 5 * 3600));
            a.card_dpi_hover = Some(2);
            sheet.add(&a.render_device_card(&m, now, Some(&age), (true, true), 15), &a.card_look(&m), 1.0);
            a.card_scrub = None;
            a.card_dpi_hover = None;
            // A picture behind the card, dimmed by the card's colour.
            let mut r = a.render_card(&m, now, Some(&age));
            let look = a.card_look(&m);
            let (pw, ph) = (64, 40);
            let picture = batteryhub::custom_icon::Sprite {
                w: pw,
                h: ph,
                px: (0..pw * ph).map(|i| {
                    let (x, y) = (i % pw, i / pw);
                    0xFF00_0000 | ((40 + x * 3) as u32) << 16 | ((60 + y * 3) as u32) << 8 | (160 - x) as u32
                }).collect(),
            };
            blend_background(&picture, r.w, r.h, card_radius(1.0), look.bg, 55, &mut r.px);
            sheet.add(&r, &look, 1.0);
            sheet.save(&format!("{name}-100-states"), 3);
        }
    }

    /// The tracked devices of the samples (the card code looks them up by key).
    fn track(a: &mut App, list: &[DeviceStatus]) {
        for d in list {
            let reported = d.name.clone();
            a.devices.insert(d.key.clone(), Tracked { status: d.clone(), seen: Instant::now(), reported });
        }
    }

    #[test]
    #[ignore = "writes pictures of the ULT WEAR card's noise control"]
    fn paint_noise_previews() {
        use crate::noise::{Spot, tests::confirmed};
        use batteryhub::drivers::sony_mdr::noise::{Error, Mode};
        batteryhub::i18n::set_language("uk");
        std::fs::create_dir_all("target/previews").unwrap();
        let ambient = Mode::Ambient { level: 20, voice: false };
        for (name, zoom) in [("Onyx", 100), ("Apricot", 100), ("Pearl", 100), ("Neon", 100), ("Onyx", 125), ("Apricot", 125), ("Onyx", 150), ("Apricot", 150)] {
            let t = theme(name);
            let s = zoom as f32 / 100.0;
            let backdrop = if t.dark { rgb(52, 56, 64) } else { rgb(198, 206, 218) };
            let mut a = sample_app(t, s, false);
            let ult = devices()[1].clone();
            track(&mut a, &devices());
            let now = batteryhub::history::now_secs();
            let age = card_measurement_age(now - 8 * 60, now).0;
            let mut sheet = Sheet { cards: Vec::new(), backdrop };
            let mut add = |a: &mut App, d: &DeviceStatus| {
                let r = a.render_card(d, now, Some(&age));
                sheet.add(&r, &a.card_look(d), s);
            };
            // The three modes.
            for mode in [Mode::Off, ambient, Mode::Cancel] {
                confirmed(&mut a, ULT, mode);
                add(&mut a, &ult);
            }
            if zoom == 100 {
                // Reading; the mouse on a segment; a change on its way; no answer (Refresh under the
                // mouse); not confirmed; asleep; without the chart.
                a.card_noise.open(ULT);
                a.card_noise.request(None, Instant::now());
                add(&mut a, &ult);
                confirmed(&mut a, ULT, Mode::Cancel);
                a.card_noise.hover = Some(Spot::Segment(1));
                add(&mut a, &ult);
                a.card_noise.hover = None;
                a.card_noise.request(Some(Mode::Off), Instant::now());
                add(&mut a, &ult);
                let ticket = a.card_noise.pending.unwrap().0;
                a.card_noise.finish(ticket, ULT, Err(Error::Unavailable), Instant::now(), false);
                a.card_noise.hover = Some(Spot::Refresh);
                add(&mut a, &ult);
                confirmed(&mut a, ULT, Mode::Cancel);
                a.card_noise.request(Some(Mode::Off), Instant::now());
                let ticket = a.card_noise.pending.unwrap().0;
                let told = a.card_noise.told(Mode::Cancel);
                a.card_noise.finish(ticket, ULT, Ok(told), Instant::now(), false);
                add(&mut a, &ult);
                let asleep = DeviceStatus { asleep: true, ..ult.clone() };
                a.card_noise.lose();
                add(&mut a, &asleep);
                confirmed(&mut a, ULT, ambient);
                let r = a.render_device_card(&ult, now, Some(&age), (false, true), 15);
                let r = a.paint_noise(&r, &ult, &a.noise_view(&ult));
                sheet.add(&r, &a.card_look(&ult), s);
            }
            sheet.save(&format!("MDR3-{name}-{zoom}"), 3);
            let mut sheet = Sheet { cards: Vec::new(), backdrop };
            let buds = DeviceStatus {
                key: ULT.into(),
                name: "Sony • ASM".into(),
                noise: Some(batteryhub::drivers::sony_mdr::noise::Caps { kind: 0x22, ..crate::noise::tests::CAPS }),
                ..devices()[4].clone()
            };
            record(&mut a, &format!("{ULT}#L"), &[(8.0, 100, false), (0.0, 83, false)]);
            record(&mut a, &format!("{ULT}#R"), &[(8.0, 100, false), (0.0, 71, false)]);
            record(&mut a, ULT, &[(8.0, 100, false), (0.0, 71, false)]);
            let look = a.card_look(&buds);
            for mode in [Mode::Off, ambient] {
                confirmed(&mut a, ULT, mode);
                let r = a.render_card(&buds, now, Some(&age));
                sheet.add(&r, &look, s);
            }
            a.card_noise.request(Some(Mode::Off), Instant::now());
            sheet.add(&a.render_card(&buds, now, Some(&age)), &look, s);
            let ticket = a.card_noise.pending.unwrap().0;
            a.card_noise.finish(ticket, ULT, Err(Error::Unavailable), Instant::now(), false);
            sheet.add(&a.render_card(&buds, now, Some(&age)), &look, s);
            confirmed(&mut a, ULT, Mode::Off);
            let base = a.render_device_card(&buds, now, Some(&age), (false, true), 15);
            let mut r = a.paint_noise(&base, &buds, &a.noise_view(&buds));
            let picture = batteryhub::custom_icon::Sprite { w: 64, h: 40, px: (0..2560).map(|i| 0xff305070 + (i % 64) * 0x020100).collect() };
            blend_background(&picture, r.w, r.h, card_radius(s), look.bg, 55, &mut r.px);
            sheet.add(&r, &look, s);
            a.card_noise.hover = Some(Spot::Segment(1));
            sheet.add(&a.render_card(&buds, now, Some(&age)), &look, s);
            sheet.save(&format!("MDR2-{name}-{zoom}"), 3);
        }
    }

    /// Frames of the card on a small screen (raw RGB), each with how long it stays, and what
    /// happens when. `tools\motion.py` turns them into PNG files and an HTML player.
    struct Recorder {
        dir: std::path::PathBuf,
        w: i32,
        h: i32,
        backdrop: COLORREF,
        bar: COLORREF,
        frames: Vec<(String, u32)>,
        marks: Vec<(u32, String)>,
        last: Vec<u8>,
        ms: u32,
    }

    impl Recorder {
        const STEP: u32 = 16;

        fn new(name: &str, t: &Theme) -> Self {
            let dir = std::path::PathBuf::from(format!("target/previews/motion/{name}"));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let (backdrop, bar) = if t.dark { (rgb(38, 42, 50), rgb(24, 26, 31)) } else { (rgb(205, 213, 224), rgb(238, 241, 246)) };
            Recorder { dir, w: 560, h: 520, backdrop, bar, frames: Vec::new(), marks: Vec::new(), last: Vec::new(), ms: 0 }
        }

        fn mark(&mut self, what: &str) {
            self.marks.push((self.ms, what.to_string()));
        }

        /// The taskbar's top edge on the small screen.
        fn bar_top(&self) -> i32 {
            self.h - 48
        }

        /// One frame of what `a` shows now (the card and the noise control's tooltip), kept for `STEP` ms.
        fn shoot(&mut self, a: &mut App, t: f32) {
            let (w, h) = (self.w, self.h);
            let (br, bg, bb) = split(self.backdrop);
            let mut rgb: Vec<u8> = [br, bg, bb].repeat((w * h) as usize);
            let (r, g, b) = split(self.bar);
            for y in self.bar_top()..h {
                for x in 0..w {
                    let i = ((y * w + x) * 3) as usize;
                    rgb[i..i + 3].copy_from_slice(&[r, g, b]);
                }
            }
            let mut over = |px: &[u32], pw: i32, ph: i32, at: POINT, alpha: u8| {
                for yy in 0..ph {
                    for xx in 0..pw {
                        let (x, y) = (at.x + xx, at.y + yy);
                        if x < 0 || y < 0 || x >= w || y >= h {
                            continue;
                        }
                        let p = px[(yy * pw + xx) as usize];
                        let a = (p >> 24) * alpha as u32 / 255;
                        let i = ((y * w + x) * 3) as usize;
                        for (k, shift) in [16, 8, 0].into_iter().enumerate() {
                            let c = ((p >> shift) & 255) * alpha as u32 / 255;
                            rgb[i + k] = (c + rgb[i + k] as u32 * (255 - a) / 255).min(255) as u8;
                        }
                    }
                }
            };
            if a.card_anim.visible
                && let Some((pos, size, bgc, layers, alpha, _)) = a.frame_parts(t)
            {
                let mut px = vec![0u32; (size.cx * size.cy) as usize];
                compose_card(&mut px, size.cx as usize, size.cx, size.cy, &bgc, &layers, &mut a.blur_scratch);
                over(&px, size.cx, size.cy, pos, alpha);
                // The tooltip, where the window would put it.
                let content = a.card_anim.content.clone();
                if a.card_anim.showing && a.card_anim.prev.is_none()
                    && let (Some(spot), Some(hits), Some(content)) = (a.card_noise.hover, content.as_ref().and_then(|c| c.noise), content)
                    && let Some(text) = crate::noise::tip_text(spot, a.card_noise.error)
                {
                    let anchor = match spot {
                        crate::noise::Spot::Segment(i) => hits.segments[i],
                        crate::noise::Spot::Refresh => hits.refresh.unwrap(),
                        crate::noise::Spot::Message => hits.message.unwrap(),
                    };
                    let d = a.devices[&content.key].status.clone();
                    let (tw, th, tpx) = crate::noise::render_tip(&text, &a.card_look(&d), a.fonts.as_ref().unwrap(), a.card_anim.scale);
                    let on = RECT { left: pos.x + anchor[0], top: pos.y + anchor[1], right: pos.x + anchor[2], bottom: pos.y + anchor[3] };
                    let at = crate::noise::tip_place(on, tw, th, RECT { left: 0, top: 0, right: w, bottom: self.bar_top() }, a.card_anim.scale);
                    over(&tpx, tw, th, at, 255);
                }
            }
            if rgb == self.last
                && let Some(f) = self.frames.last_mut()
            {
                f.1 += Self::STEP;
            } else {
                let file = format!("f{:04}.rgb", self.frames.len());
                std::fs::write(self.dir.join(&file), &rgb).unwrap();
                self.frames.push((file, Self::STEP));
                self.last = rgb;
            }
            self.ms += Self::STEP;
        }

        fn save(&self) {
            let frames: Vec<String> = self.frames.iter().map(|(f, d)| format!("[\"{f}\",{d}]")).collect();
            let marks: Vec<String> = self.marks.iter().map(|(t, m)| format!("[{t},\"{m}\"]")).collect();
            let json = format!("{{\"w\":{},\"h\":{},\"step\":{},\"frames\":[{}],\"marks\":[{}]}}", self.w, self.h, Self::STEP, frames.join(","), marks.join(","));
            std::fs::write(self.dir.join("frames.json"), json).unwrap();
        }
    }

    /// The card's own clock in a recording: where TIMER_CARD's animation is (`card_step` with a
    /// simulated clock), and the noise control's clock.
    struct Clock {
        t0: Instant,
        anim_from: Option<u32>,
    }

    impl Clock {
        /// Shows `d`'s card as `show_card` does: the control synced, the content, the animation.
        fn show(&mut self, a: &mut App, rec: &Recorder, d: &DeviceStatus, centre: i32) {
            a.noise_clock = Some(self.t0 + std::time::Duration::from_millis(rec.ms as u64));
            let opening = !(a.card_anim.visible && a.card_anim.showing && a.card_anim.content.as_ref().is_some_and(|c| c.key == d.key));
            a.noise_sync(d, opening);
            let look = a.card_look(d);
            a.card_scrim = look.bg;
            let (content, _) = a.card_content(d);
            let s = a.scale();
            let x = (centre - content.w / 2).clamp(8, rec.w - content.w - 8);
            let y = rec.bar_top() - content.h - (8.0 * s) as i32;
            a.begin_card(content, &d.key, (x, y, (10.0 * s) as i32), false, &look);
            if a.card_anim.at.is_some() {
                self.anim_from = Some(rec.ms);
            }
        }

        fn hide(&mut self, a: &mut App, rec: &Recorder) {
            a.noise_close();
            a.card_anim.showing = false;
            a.card_anim.at = Some(Instant::now());
            self.anim_from = Some(rec.ms);
        }

        /// `ms` of frames, the card's animation and the noise control's moves running as in the window.
        fn run(&mut self, a: &mut App, rec: &mut Recorder, ms: u32) {
            let end = rec.ms + ms;
            while rec.ms < end {
                a.noise_clock = Some(self.t0 + std::time::Duration::from_millis(rec.ms as u64));
                a.noise_frame();
                let t = match self.anim_from {
                    Some(from) => {
                        let total = match (a.card_anim.showing, a.card_anim.prev.is_some()) {
                            (true, true) => CARD_CROSS_MS,
                            (true, false) => CARD_SHOW_MS,
                            _ => CARD_HIDE_MS,
                        };
                        let t = (rec.ms - from) as f32 / total;
                        if t >= 1.0 {
                            self.anim_from = None;
                            a.card_anim.at = None;
                            a.card_anim.prev = None;
                            if !a.card_anim.showing {
                                a.card_anim = Default::default();
                                a.card_cache.clear();
                            }
                        }
                        t.min(1.0)
                    }
                    None => 1.0,
                };
                rec.shoot(a, t);
            }
        }

        fn now(&self, rec: &Recorder) -> Instant {
            self.t0 + std::time::Duration::from_millis(rec.ms as u64)
        }
    }

    #[test]
    #[ignore = "records the card and its noise control in motion"]
    fn record_card_motion() {
        use crate::noise::Spot;
        use batteryhub::drivers::sony_mdr::noise::{Error, Mode};
        batteryhub::i18n::set_language("uk");
        let ambient = Mode::Ambient { level: 20, voice: false };
        for name in ["Onyx", "Apricot"] {
            let t = theme(name);
            let mut a = sample_app(t, 1.0, false);
            a.card_noise = Default::default();
            a.card_motion = true;
            let list = devices();
            track(&mut a, &list);
            let (mouse, ult) = (list[0].clone(), list[1].clone());
            let mut rec = Recorder::new(name, &t);
            let mut c = Clock { t0: Instant::now(), anim_from: None };
            let answer = |a: &mut App, c: &Clock, rec: &Recorder, reply: Result<Mode, Error>| {
                a.noise_clock = Some(c.now(rec));
                let ticket = a.card_noise.pending.expect("a request on its way").0;
                let reply = reply.map(|mode| a.card_noise.told(mode));
                a.on_noise_done(ticket, ULT, reply);
            };
            let click = |a: &mut App, c: &Clock, rec: &Recorder, spot: Spot| {
                a.noise_clock = Some(c.now(rec));
                a.set_noise_hover(Some(spot));
                a.noise_click(spot);
            };

            rec.mark("картка миші з'являється");
            c.run(&mut a, &mut rec, 200);
            c.show(&mut a, &rec, &mouse, 150);
            c.run(&mut a, &mut rec, 450);
            rec.mark("перехід на ULT WEAR: читання режиму");
            c.show(&mut a, &rec, &ult, 280);
            c.run(&mut a, &mut rec, crate::noise::READ_DELAY_MS);
            a.noise_clock = Some(c.now(&rec));
            a.noise_read_due();
            c.run(&mut a, &mut rec, 300);
            answer(&mut a, &c, &rec, Ok(Mode::Cancel));
            c.run(&mut a, &mut rec, 600);

            for (label, seg, mode) in [
                ("Шумозаглушення → Прозорість", 1, ambient),
                ("Прозорість → Вимкнено", 0, Mode::Off),
                ("Вимкнено → Шумозаглушення", 2, Mode::Cancel),
                ("Шумозаглушення → Вимкнено", 0, Mode::Off),
                ("Вимкнено → Прозорість", 1, ambient),
                ("Прозорість → Шумозаглушення", 2, Mode::Cancel),
            ] {
                rec.mark(label);
                a.noise_clock = Some(c.now(&rec));
                a.set_noise_hover(Some(Spot::Segment(seg)));
                c.run(&mut a, &mut rec, 350);
                click(&mut a, &c, &rec, Spot::Segment(seg));
                c.run(&mut a, &mut rec, 420);
                answer(&mut a, &c, &rec, Ok(mode));
                c.run(&mut a, &mut rec, 650);
            }

            rec.mark("довга відповідь, потім помилка");
            a.set_noise_hover(Some(Spot::Segment(0)));
            click(&mut a, &c, &rec, Spot::Segment(0));
            c.run(&mut a, &mut rec, 1600);
            answer(&mut a, &c, &rec, Err(Error::Unavailable));
            a.set_noise_hover(None);
            c.run(&mut a, &mut rec, 500);
            rec.mark("«Оновити» під мишею, потім читання");
            a.set_noise_hover(Some(Spot::Refresh));
            c.run(&mut a, &mut rec, 700);
            click(&mut a, &c, &rec, Spot::Refresh);
            c.run(&mut a, &mut rec, 400);
            answer(&mut a, &c, &rec, Ok(Mode::Cancel));
            c.run(&mut a, &mut rec, 600);

            rec.mark("зміну не підтверджено");
            click(&mut a, &c, &rec, Spot::Segment(0));
            c.run(&mut a, &mut rec, 350);
            answer(&mut a, &c, &rec, Ok(Mode::Cancel));
            a.set_noise_hover(None);
            c.run(&mut a, &mut rec, 900);
            click(&mut a, &c, &rec, Spot::Refresh);
            c.run(&mut a, &mut rec, 300);
            answer(&mut a, &c, &rec, Ok(Mode::Cancel));
            c.run(&mut a, &mut rec, 400);

            rec.mark("анімації вимкнено: Прозорість, Вимкнено");
            a.card_motion = false;
            for (seg, mode) in [(1, ambient), (0, Mode::Off)] {
                click(&mut a, &c, &rec, Spot::Segment(seg));
                c.run(&mut a, &mut rec, 350);
                answer(&mut a, &c, &rec, Ok(mode));
                c.run(&mut a, &mut rec, 500);
            }
            a.card_motion = true;
            a.set_noise_hover(None);

            rec.mark("перехід на мишу (інша висота) і назад");
            c.show(&mut a, &rec, &mouse, 410);
            c.run(&mut a, &mut rec, 500);
            c.show(&mut a, &rec, &ult, 280);
            c.run(&mut a, &mut rec, crate::noise::READ_DELAY_MS);
            a.noise_clock = Some(c.now(&rec));
            a.noise_read_due();
            c.run(&mut a, &mut rec, 280);
            answer(&mut a, &c, &rec, Ok(Mode::Off));
            c.run(&mut a, &mut rec, 500);
            rec.mark("швидкий перехід миша → ULT WEAR → миша");
            c.show(&mut a, &rec, &mouse, 150);
            c.run(&mut a, &mut rec, 64);
            c.show(&mut a, &rec, &ult, 280);
            c.run(&mut a, &mut rec, 400);
            c.show(&mut a, &rec, &mouse, 150);
            c.run(&mut a, &mut rec, 400);
            // The quick pass reads nothing: the reading's timer finds the mouse's card open.
            let sent = a.card_noise.sent.len();
            a.noise_read_due();
            assert_eq!(a.card_noise.sent.len(), sent);
            rec.mark("картка зникає");
            c.hide(&mut a, &rec);
            c.run(&mut a, &mut rec, 300);
            rec.save();
            eprintln!("{name}: {} frames, {} ms", rec.frames.len(), rec.ms);
        }
    }
}
