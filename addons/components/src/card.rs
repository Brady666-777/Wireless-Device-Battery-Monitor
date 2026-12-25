//! The hover cards: the reading, the five minutes behind it, the memory and the programs using the
//! most. BatteryHub says the theme's colours and the size; the rest is drawn here.
use crate::draw::{Mask, line_mask, make_font, mask};
use crate::icon::{Icon, arrow, icon};
use crate::net::{LOG_LEN, speed_text, traffic_text};
use crate::top;
use crate::words::{decimal, tr, trf};
use std::cell::RefCell;
use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::Gdi::{CreateCompatibleDC, DeleteDC, DeleteObject, GetTextMetricsW, HFONT, HGDIOBJ, SelectObject, TEXTMETRICW};

const MIN_W: f32 = 324.0;
const MAX_W: f32 = 360.0;
const PAD_X: f32 = 16.0;
const PAD_TOP: f32 = 15.0;
const PAD_BOTTOM: f32 = 14.0;
const ICON_SLOT: f32 = 17.0;
const ICON_GAP: f32 = 8.0;
const HEAD_GAP: f32 = 10.0;
const SMALL_LINE: f32 = 15.0;
const META_LINE: f32 = 16.0;
const BIG_BOX: f32 = 31.0;
const CHART_H: f32 = 62.0;
const CHART_INSET: f32 = 6.0;

/// The card's colours, in the order BatteryHub hands them over (docs/ADDONS.md).
#[derive(Clone, Copy)]
pub struct Look {
    pub text: COLORREF,
    pub dim: COLORREF,
    pub stroke: COLORREF,
    pub accent: COLORREF,
    pub blue: COLORREF,
    pub red: COLORREF,
    pub track: COLORREF,
    /// Dark text on a light card.
    pub light: bool,
    pub s: f32,
}

impl Look {
    pub fn new(colors: &[u32], light: bool, s: f32) -> Option<Look> {
        let &[_panel, text, dim, stroke, accent, blue, red, track, ..] = colors else { return None };
        let [text, dim, stroke, accent, blue, red, track] = [text, dim, stroke, accent, blue, red, track].map(COLORREF);
        Some(Look { text, dim, stroke, accent, blue, red, track, light, s })
    }

    fn px(&self, v: f32) -> i32 {
        (v * self.s).round() as i32
    }
}

#[derive(Clone, Copy)]
struct Fonts {
    scale: f32,
    name: HFONT,
    big: HFONT,
    small: HFONT,
    meta: HFONT,
    speed: HFONT,
}

thread_local! {
    static FONTS: RefCell<Option<Fonts>> = const { RefCell::new(None) };
}

fn fonts(s: f32) -> Fonts {
    FONTS.with_borrow_mut(|kept| {
        if let Some(f) = kept.filter(|f| f.scale == s) {
            return f;
        }
        if let Some(old) = kept.take() {
            crate::draw::forget_masks();
            for f in [old.name, old.big, old.small, old.meta, old.speed] {
                let _ = unsafe { DeleteObject(HGDIOBJ(f.0)) };
            }
        }
        let font = |px: f32, weight: i32, face: &str| make_font((px * s).round() as i32, weight, face, "Segoe UI", 0);
        let (text, display) = ("Segoe UI Variable Text", "Segoe UI Variable Display");
        *kept.insert(Fonts { scale: s, name: font(13.5, 600, text), big: font(31.0, 600, display), small: font(11.5, 400, text), meta: font(12.5, 400, text), speed: font(22.0, 600, display) })
    })
}

/// A drawn card: premultiplied 0xAARRGGBB.
pub struct Card {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

// ---- text ----------------------------------------------------------------------------------------

/// One line of text: its mask as tall as the font's line (so lines of one font share a baseline)
/// and the baseline's distance from the mask's top.
#[derive(Clone)]
struct Line {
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

fn line(text: &str, font: HFONT, light: bool) -> Line {
    Line { m: line_mask(text, font, light), ascent: ascent(font) }
}

/// `text` as it fits in `room` px: whole, or shortened with "…".
fn fit_line(text: &str, font: HFONT, light: bool, room: i32) -> Line {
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

/// A program's icon, scaled to `side` x `side` over the card.
fn put_icon(cv: &mut Canvas, icon: &[u32], x: i32, y: i32, side: i32) {
    let n = top::ICON;
    for dy in 0..side {
        for dx in 0..side {
            let (px, py) = (x + dx, y + dy);
            if px < 0 || py < 0 || px >= cv.w || py >= cv.h {
                continue;
            }
            // The average of the icon's pixels under this one.
            let (mut sum, mut count) = ([0u32; 4], 0);
            for sy in dy * n / side..((dy + 1) * n / side).max(dy * n / side + 1) {
                for sx in dx * n / side..((dx + 1) * n / side).max(dx * n / side + 1) {
                    for (s, b) in sum.iter_mut().zip(icon[(sy * n + sx) as usize].to_le_bytes()) {
                        *s += u32::from(b);
                    }
                    count += 1;
                }
            }
            let src = sum.map(|v| v / count);
            let at = &mut cv.px[(py * cv.w + px) as usize];
            let dst = at.to_le_bytes();
            *at = u32::from_le_bytes(std::array::from_fn(|i| (src[i] + u32::from(dst[i]) * (255 - src[3]) / 255).min(255) as u8));
        }
    }
}

fn put(cv: &mut Canvas, l: &Line, x: i32, base: i32, c: COLORREF) {
    cv.draw(&l.m, x, base - l.ascent, c, 255);
}

/// "Average 35% · highest 74%" in the language, split into its two halves (every language file
/// keeps the " · "); the whole text and nothing when a translation has no such split.
fn average_and_highest(avg: &str, max: &str, percent: bool) -> (String, String) {
    let args = [("level", avg), ("max", max)];
    let text = if percent { trf("Average {level}% · highest {max}%", &args) } else { trf("Average {level} · highest {max}", &args) };
    match text.split_once(" · ") {
        Some((a, b)) => (a.trim().to_string(), b.trim().to_string()),
        None => (text, String::new()),
    }
}

/// The header: name (with "…" when it is really long) and the connection on its right, or under
/// it when both do not fit beside each other in the widest card.
struct Header {
    pub w: i32,
    pub name: Line,
    pub via: Option<Line>,
    pub two_lines: bool,
}

fn header_layout(name: &str, via: &str, name_f: HFONT, via_f: HFONT, light: bool, s: f32) -> Header {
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
fn draw_header(cv: &mut Canvas, head: &Header, kind: Icon, look: &Look, f: &Fonts) -> i32 {
    let px = |v: f32| look.px(v);
    let (pad, w) = (px(PAD_X), cv.w);
    let mut y = px(PAD_TOP);
    let base = y + head.name.ascent;
    let cap = mask("H", f.name, look.light).h;
    let slot = px(ICON_SLOT);
    let n = mask("H", f.big, look.light).h.min(px(16.0)).max(8);
    let icon = Mask { w: n, h: n, a: icon(kind, n) };
    cv.draw(&icon, pad + (slot - icon.w) / 2, base - cap / 2 - icon.h / 2, look.dim, 255);
    let tx = pad + slot + px(ICON_GAP);
    put(cv, &head.name, tx, base, look.text);
    y += head.name.m.h;
    if let Some(v) = &head.via {
        if head.two_lines {
            put(cv, v, tx, y + v.ascent, look.dim);
            y += v.m.h;
        } else {
            put(cv, v, w - pad - v.m.w, base, look.dim);
        }
    }
    y
}

// ---- shapes --------------------------------------------------------------------------------------

/// Premultiplied BGRA canvas.
struct Canvas {
    w: i32,
    h: i32,
    px: Vec<u32>,
}

impl Canvas {
    /// Filled rounded rectangle [x0, x1) x [y0, y1) with anti-aliased corners.
    #[allow(clippy::too_many_arguments)]
    fn fill_rrect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, radius: i32, c: COLORREF, a: u32) {
        let r = radius.max(0).min((x1 - x0) / 2).min((y1 - y0) / 2);
        for y in y0..y1 {
            let edge_y = (y - y0).min(y1 - 1 - y);
            for x in x0..x1 {
                let edge_x = (x - x0).min(x1 - 1 - x);
                let coverage = rounded_corner_coverage(edge_x, edge_y, r);
                self.blend(x, y, c, a * coverage / 256);
            }
        }
    }

    /// Text mask at (x, y).
    fn draw(&mut self, m: &Mask, x: i32, y: i32, c: COLORREF, alpha: u32) {
        for yy in 0..m.h {
            for xx in 0..m.w {
                let a = m.a[(yy * m.w + xx) as usize] as u32 * alpha / 255;
                self.blend(x + xx, y + yy, c, a);
            }
        }
    }

    fn blend(&mut self, x: i32, y: i32, c: COLORREF, a: u32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || a == 0 {
            return;
        }
        let (r, g, b) = split(c);
        let d = &mut self.px[(y * self.w + x) as usize];
        let inv = 255 - a;
        let ch = |src: u8, shift: u32| ((src as u32 * a + ((*d >> shift) & 0xFF) * inv) / 255) & 0xFF;
        let na = (a + ((*d >> 24) & 0xFF) * inv / 255).min(255);
        *d = na << 24 | ch(r, 16) << 16 | ch(g, 8) << 8 | ch(b, 0);
    }

    fn blend_f(&mut self, x: i32, y: i32, c: COLORREF, a: f32) {
        if a > 0.0 {
            self.blend(x, y, c, (a.min(1.0) * 255.0).round() as u32);
        }
    }

    /// Anti-aliased line through `pts`, `t` px wide with round ends, at `alpha`. Every pixel is
    /// blended once, so the joints are not heavier than the rest.
    fn stroke(&mut self, pts: &[(f32, f32)], t: f32, c: COLORREF, alpha: f32) {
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
    fn stroke_dashed(&mut self, pts: &[(f32, f32)], t: f32, c: COLORREF, alpha: f32, on: f32, off: f32) {
        for dash in dashes(pts, on, off) {
            self.stroke(&dash, t, c, alpha);
        }
    }

    /// Fills under the line through `pts` (x ascending) down to `bottom`: `alpha` at `top`, fading
    /// to nothing at `bottom`.
    fn fill_under(&mut self, pts: &[(f32, f32)], top: f32, bottom: f32, c: COLORREF, alpha: f32) {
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
    fn dot(&mut self, cx: f32, cy: f32, r: f32, c: COLORREF, alpha: f32) {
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
}

pub fn rounded_corner_coverage(x: i32, y: i32, radius: i32) -> u32 {
    if x >= radius || y >= radius {
        return 256;
    }
    circle_coverage((radius - x) as f32 - 0.5, (radius - y) as f32 - 0.5, radius as f32)
}

fn circle_coverage(dx: f32, dy: f32, radius: f32) -> u32 {
    let distance = (dx * dx + dy * dy).sqrt();
    ((radius + 0.5 - distance).clamp(0.0, 1.0) * 256.0).round() as u32
}

fn split(c: COLORREF) -> (u8, u8, u8) {
    ((c.0 & 0xFF) as u8, ((c.0 >> 8) & 0xFF) as u8, ((c.0 >> 16) & 0xFF) as u8)
}

/// `pts` cut into dashes of `on` px with gaps of `off` px, along the line.
fn dashes(pts: &[(f32, f32)], on: f32, off: f32) -> Vec<Vec<(f32, f32)>> {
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

/// A curve through the readings: Catmull-Rom between them, kept between each pair's own values
/// (no bump above the highest reading).
fn smooth_path(pts: &[(f32, f32)], steps: usize) -> Vec<(f32, f32)> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let mut out = Vec::with_capacity(pts.len() * steps);
    for i in 0..pts.len() - 1 {
        let (p0, p1, p2, p3) = (pts[i.saturating_sub(1)], pts[i], pts[i + 1], pts[(i + 2).min(pts.len() - 1)]);
        let (lo, hi) = (p1.1.min(p2.1), p1.1.max(p2.1));
        for k in 0..steps {
            let t = k as f32 / steps as f32;
            let (t2, t3) = (t * t, t * t * t);
            let y = 0.5 * (2.0 * p1.1 + (-p0.1 + p2.1) * t + (2.0 * p0.1 - 5.0 * p1.1 + 4.0 * p2.1 - p3.1) * t2 + (-p0.1 + 3.0 * p1.1 - 3.0 * p2.1 + p3.1) * t3);
            out.push((p1.0 + (p2.0 - p1.0) * t, y.clamp(lo, hi)));
        }
    }
    out.push(*pts.last().unwrap());
    out
}

fn smooth3<T>(values: &[T]) -> Vec<T>
where
    T: Copy + From<u8> + core::ops::Add<Output = T> + core::ops::Div<Output = T>,
{
    if values.is_empty() {
        return Vec::new();
    }
    (0..values.len())
        .map(|i| (values[i.saturating_sub(1)] + values[i] + values[i] + values[(i + 1).min(values.len() - 1)]) / T::from(4))
        .collect()
}

/// Bounds (°C) of the temperature chart: at least 30 degrees, on multiples of 5, a little room
/// around the readings.
fn temperature_range(log: &[i32]) -> (i32, i32) {
    let (mn, mx) = match (log.iter().min(), log.iter().max()) {
        (Some(&a), Some(&b)) => (a, b),
        _ => (40, 60),
    };
    let floor5 = |v: i32| v.div_euclid(5) * 5;
    let (mut lo, mut hi) = (floor5(mn - 3), floor5(mx + 3) + if (mx + 3).rem_euclid(5) == 0 { 0 } else { 5 });
    while hi - lo < 30 {
        hi += 5;
        if hi - lo < 30 && (lo - 5 >= 0 || mn < 0) {
            lo -= 5;
        }
    }
    (lo, hi)
}

/// The network chart's top: a round speed (1, 2 or 5 of a unit, times ten) over the fastest one.
fn rate_scale(peak: u64) -> u64 {
    let peak = peak.max(1024);
    for unit in [1u64, 1 << 10, 1 << 20, 1 << 30] {
        for m in [1, 2, 5, 10, 20, 50, 100, 200, 500] {
            if m * unit >= peak {
                return m * unit;
            }
        }
    }
    peak
}

/// Colours too close to tell apart as two lines.
fn alike(a: COLORREF, b: COLORREF) -> bool {
    let ((ar, ag, ab), (br, bg, bb)) = (split(a), split(b));
    ar.abs_diff(br) as u32 + ag.abs_diff(bg) as u32 + ab.abs_diff(bb) as u32 <= 90
}

/// A figure and its unit apart ("8,2M/s" → "8,2", "M/s").
fn split_speed(v: &str) -> (&str, &str) {
    let i = v.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(v.len());
    (v[..i].trim(), &v[i..])
}

// ---- the cards -----------------------------------------------------------------------------------
/// What a component shows now and showed in the last five minutes.
pub struct Reading<'a> {
    pub name: &'a str,
    pub icon: Icon,
    /// The big figure: "43%", "55 °C", "6.7 GB".
    pub big: String,
    /// Too hot: in red.
    pub hot: bool,
    /// Bytes in use and in the machine: a bar of its own.
    pub memory: Option<(u64, u64)>,
    /// The memory shown is the graphics card's.
    pub vram: bool,
    /// Percent, or °C of a temperature.
    pub log: &'a [i32],
    /// A temperature: how it is written, and from how many °C it is too hot.
    pub heat: Option<(fn(f64) -> String, Option<i32>)>,
    /// The programs using the most, one row each; empty for none.
    pub top: Vec<top::Row>,
}

/// One component: the reading, the five-minute average and highest, the memory when it has one,
/// the last five minutes and the programs using the most.
pub fn sensor(r: &Reading, t: &Look) -> Card {
    let (f, light) = (&fonts(t.s), t.light);
    let px = |v: f32| t.px(v);
    let pad = px(PAD_X);
    let head = header_layout(r.name, if r.vram { "VRAM" } else { "" }, f.name, f.small, light, t.s);
    let stats = || -> Option<(String, String)> {
        let max = *r.log.iter().max()?;
        let sum = r.log.iter().map(|&v| i64::from(v)).sum::<i64>();
        Some(match r.heat {
            Some((written, _)) => average_and_highest(&written(sum as f64 / r.log.len() as f64), &written(f64::from(max)), false),
            None => average_and_highest(&(sum / r.log.len() as i64).to_string(), &max.to_string(), true),
        })
    };
    let big = line(&r.big, f.big, light);
    let gb = |bytes: u64| decimal(bytes as f64 / (1u64 << 30) as f64, 1);
    let (right_main, right_sub) = match r.memory {
        Some((used, total)) => (
            Some(trf("Used: {size}", &[("size", &format!("{} / {} GB", gb(used), gb(total)))])),
            Some(trf("Available: {size}", &[("size", &format!("{} GB", gb(total.saturating_sub(used))))])),
        ),
        None => match stats() {
            Some((a, b)) => (Some(a), (!b.is_empty()).then_some(b)),
            None => (None, None),
        },
    };
    let beside = [right_main.as_deref().map(|m| line(m, f.meta, light).m.w), right_sub.as_deref().map(|m| line(m, f.small, light).m.w)].into_iter().flatten().max().unwrap_or(0);
    let w = head.w.max((2 * pad + big.m.w + px(12.0) + beside).min(px(MAX_W)));
    let tall = px(440.0);
    let mut cv = Canvas { w, h: tall, px: vec![0; (w * tall) as usize] };
    let mut y = draw_header(&mut cv, &head, r.icon, t, f) + px(10.0);
    let room = w - 2 * pad - big.m.w - px(12.0);
    let main_l = right_main.map(|m| fit_line(&m, f.meta, light, room));
    let sub_l = right_sub.map(|m| fit_line(&m, f.small, light, room));
    let right_h = main_l.as_ref().map_or(0, |_| px(META_LINE)) + sub_l.as_ref().map_or(0, |_| px(SMALL_LINE)) + if main_l.is_some() && sub_l.is_some() { px(2.0) } else { 0 };
    let bottom = y + px(BIG_BOX).max(px(META_LINE) + px(2.0) + px(SMALL_LINE)).max(right_h);
    put(&mut cv, &big, pad, baseline(bottom - px(BIG_BOX), px(BIG_BOX), &big), if r.hot { t.red } else { t.text });
    let mut ry = bottom - right_h;
    if let Some(l) = &main_l {
        put(&mut cv, l, w - pad - l.m.w, baseline(ry, px(META_LINE), l), t.text);
        ry += px(META_LINE) + px(2.0);
    }
    if let Some(l) = &sub_l {
        put(&mut cv, l, w - pad - l.m.w, baseline(ry, px(SMALL_LINE), l), t.dim);
    }
    y = bottom + px(10.0);

    // The share in use as a bar (the memory's, or the load now), then, for the memory, the load's
    // average and highest on one line. A temperature has no share.
    let share = match r.memory {
        Some((used, total)) => Some(if total > 0 { (used as f64 / total as f64).clamp(0.0, 1.0) } else { 0.0 }),
        None => r.heat.is_none().then(|| r.log.last().map(|&v| (f64::from(v) / 100.0).clamp(0.0, 1.0))).flatten(),
    };
    if let Some(share) = share {
        let bh = px(4.0).max(3);
        cv.fill_rrect(pad, y, w - pad, y + bh, bh / 2, t.track, 255);
        if share > 0.0 {
            let fill = pad + ((w - 2 * pad) as f64 * share).round() as i32;
            cv.fill_rrect(pad, y, fill.max(pad + bh), y + bh, bh / 2, t.accent, 255);
        }
        y += bh + px(8.0);
        if r.memory.is_none() {
            y += px(2.0);
        } else if let Some((a, b)) = stats() {
            let l = fit_line(&if b.is_empty() { a } else { format!("{a} · {b}") }, f.small, light, w - 2 * pad);
            put(&mut cv, &l, pad, baseline(y, px(SMALL_LINE), &l), t.dim);
            y += px(SMALL_LINE) + px(9.0);
        } else {
            y += px(5.0);
        }
    }

    let (lo, hi) = if r.heat.is_some() { temperature_range(r.log) } else { (0, 100) };
    let written = |v: i32| r.heat.map_or_else(|| format!("{v}%"), |h| h.0(f64::from(v)));
    let chart = Chart { y, labels: [written(hi), written(lo)], lo: lo as f32, hi: hi as f32 };
    let plot = chart.frame(&mut cv, t, f);
    if let Some(warn) = r.heat.and_then(|h| h.1).filter(|&v| v > lo && v < hi) {
        let wy = plot.to_y(warn as f32);
        cv.stroke_dashed(&[(plot.x0 as f32, wy), (plot.x1 as f32, wy)], t.s.max(1.0), t.red, 0.6, 3.0 * t.s, 3.0 * t.s);
    }
    // Plotted in °C; another unit changes only the labels.
    let curve = plot.curve(r.log.iter().map(|&v| v as f32).collect());
    let c = if r.heat.is_some() && r.hot { t.red } else { t.accent };
    cv.fill_under(&curve, plot.top, plot.bottom, c, if light { 0.22 } else { 0.30 });
    cv.stroke(&curve, 1.95 * t.s, c, 1.0);
    if let Some(&(x, y)) = curve.last() {
        cv.dot(x, y, 2.7 * t.s, c, 1.0);
    }
    y += px(CHART_H);

    if !r.top.is_empty() {
        y += px(8.0);
        cv.hline(pad, w - pad, y, t.stroke, 0.5, None);
        y += px(5.0);
    }
    for top::Row { name, amount, icon } in &r.top {
        let side = px(14.0);
        if let Some(icon) = icon {
            put_icon(&mut cv, icon, pad, y + (px(SMALL_LINE) - side) / 2, side);
        }
        let tx = pad + side + px(6.0);
        let value = line(amount, f.small, light);
        let label = fit_line(name, f.small, light, w - pad - tx - value.m.w - px(10.0));
        put(&mut cv, &label, tx, baseline(y, px(SMALL_LINE), &label), t.dim);
        put(&mut cv, &value, w - pad - value.m.w, baseline(y, px(SMALL_LINE), &value), t.text);
        y += px(SMALL_LINE) + px(3.0);
    }
    finish(cv, y, (plot.x0, plot.x1), t, f)
}

/// The network: both speeds, each direction's average and highest, the traffic of the last five
/// minutes, and both curves on one chart with a shared scale.
pub fn network(name: &str, rates: &[(u64, u64)], total: Option<(u64, u64)>, t: &Look) -> Card {
    let (f, light) = (&fonts(t.s), t.light);
    let px = |v: f32| t.px(v);
    let pad = px(PAD_X);
    let head = header_layout(name, "", f.name, f.small, light, t.s);
    let w = head.w;
    let tall = px(360.0);
    let mut cv = Canvas { w, h: tall, px: vec![0; (w * tall) as usize] };
    let mut y = draw_header(&mut cv, &head, Icon::Network, t, f) + px(10.0);
    // Upload stays apart from download where the theme's two colours are alike: dashed.
    let (down_c, up_c) = (t.accent, t.blue);

    // Both speeds, each behind its own drawn arrow.
    let hero_h = px(28.0);
    let mut x = pad;
    let n = px(14.0);
    let now = rates.last().map(|r| (speed_text(r.0), speed_text(r.1))).unwrap_or_default();
    for (value, is_up, c) in [(&now.0, false, down_c), (&now.1, true, up_c)] {
        let (num, unit) = split_speed(value);
        let num = line(if num.is_empty() { "–" } else { num }, f.speed, light);
        let base = baseline(y, hero_h, &num);
        let digits = mask("0", f.speed, light).h;
        cv.draw(&Mask { w: n, h: n, a: arrow(is_up, n) }, x, base - digits / 2 - n / 2, c, 255);
        x += n + px(4.0);
        put(&mut cv, &num, x, base, t.text);
        x += num.m.w + px(4.0);
        if !unit.is_empty() {
            let u = line(unit, f.small, light);
            put(&mut cv, &u, x, base, t.dim);
            x += u.m.w;
        }
        x += px(16.0);
    }
    y += hero_h + px(10.0);

    // Each direction's average and highest, then the traffic.
    let (down_s, up_s): (Vec<u64>, Vec<u64>) = rates.iter().copied().unzip();
    let small = px(11.0);
    for (series, is_up, c) in [(&down_s, false, down_c), (&up_s, true, up_c)] {
        let Some(&peak) = series.iter().max() else { continue };
        let avg = series.iter().sum::<u64>() / series.len() as u64;
        let (a, b) = average_and_highest(&speed_text(avg), &speed_text(peak), false);
        let text = if b.is_empty() { a } else { format!("{a} · {b}") };
        let l = fit_line(&text, f.small, light, w - 2 * pad - small - px(6.0));
        let base = baseline(y, px(SMALL_LINE), &l);
        let digits = mask("0", f.small, light).h;
        cv.draw(&Mask { w: small, h: small, a: arrow(is_up, small) }, pad, base - digits / 2 - small / 2, c, 255);
        put(&mut cv, &l, pad + small + px(6.0), base, t.dim);
        y += px(SMALL_LINE) + px(2.0);
    }
    if let Some((down, up)) = total {
        let size = format!("↓ {}  ·  ↑ {}", traffic_text(down), traffic_text(up));
        let l = fit_line(&trf("Total: {size}", &[("size", &size)]), f.small, light, w - 2 * pad);
        put(&mut cv, &l, pad, baseline(y, px(SMALL_LINE), &l), t.dim);
        y += px(SMALL_LINE) + px(2.0);
    }
    y += px(8.0);

    // Both curves on one chart with a round shared top.
    let top_rate = rate_scale(down_s.iter().chain(&up_s).copied().max().unwrap_or(0));
    let plot = Chart { y, labels: [speed_text(top_rate), speed_text(0)], lo: 0.0, hi: top_rate as f32 }.frame(&mut cv, t, f);
    let curve_of = |series: &[u64]| plot.curve(series.iter().map(|&v| v as f32).collect());
    let (down_p, up_p) = (curve_of(&down_s), curve_of(&up_s));
    cv.fill_under(&down_p, plot.top, plot.bottom, down_c, if light { 0.22 } else { 0.30 });
    cv.fill_under(&up_p, plot.top, plot.bottom, up_c, if light { 0.13 } else { 0.18 });
    cv.stroke(&down_p, 2.0 * t.s, down_c, 1.0);
    if alike(down_c, up_c) {
        cv.stroke_dashed(&up_p, 1.75 * t.s, up_c, 1.0, 5.0 * t.s, 3.0 * t.s);
    } else {
        cv.stroke(&up_p, 1.75 * t.s, up_c, 1.0);
    }
    for (p, c) in [(&down_p, down_c), (&up_p, up_c)] {
        if let Some(&(lx, ly)) = p.last() {
            cv.dot(lx, ly, 2.7 * t.s, c, 1.0);
        }
    }
    finish(cv, y + px(CHART_H), (plot.x0, plot.x1), t, f)
}

/// A chart of the last five minutes, its scale's highest and lowest on the right.
struct Chart {
    y: i32,
    labels: [String; 2],
    lo: f32,
    hi: f32,
}

struct Plot {
    x0: i32,
    x1: i32,
    top: f32,
    bottom: f32,
    lo: f32,
    hi: f32,
}

impl Chart {
    fn frame(self, cv: &mut Canvas, t: &Look, f: &Fonts) -> Plot {
        let px = |v: f32| t.px(v);
        let labels = self.labels.map(|l| line(&l, f.small, t.light));
        let pad = px(PAD_X);
        let (x0, x1) = (pad, cv.w - pad - labels[0].m.w.max(labels[1].m.w) - px(8.0));
        let (top, bottom) = ((self.y + px(CHART_INSET)) as f32, (self.y + px(CHART_H) - px(CHART_INSET)) as f32);
        cv.hline(x0, x1, top as i32, t.stroke, 0.45, None);
        cv.hline(x0, x1, ((top + bottom) / 2.0).round() as i32, t.stroke, 0.5, Some((px(2.0).max(1), px(3.0).max(2))));
        cv.hline(x0, x1, bottom as i32, t.stroke, 0.45, None);
        for (l, y) in labels.iter().zip([top, bottom]) {
            put(cv, l, cv.w - pad - l.m.w, y.round() as i32 - l.m.h / 2 + l.ascent, t.dim);
        }
        Plot { x0, x1, top, bottom, lo: self.lo, hi: self.hi }
    }
}

impl Plot {
    fn to_y(&self, v: f32) -> f32 {
        self.bottom - (self.bottom - self.top) * ((v - self.lo) / (self.hi - self.lo).max(1.0)).clamp(0.0, 1.0)
    }

    /// Newest at the right end; a full log spans the width.
    fn curve(&self, values: Vec<f32>) -> Vec<(f32, f32)> {
        let n = values.len();
        let at_x = |i: usize| self.x1 as f32 - (self.x1 - self.x0) as f32 * (n - 1 - i) as f32 / (LOG_LEN as f32 - 1.0);
        let pts: Vec<(f32, f32)> = smooth3(&values).into_iter().enumerate().map(|(i, v)| (at_x(i), self.to_y(v))).collect();
        smooth_path(&pts, 4)
    }
}

/// The time under the chart, and the card cut to what is drawn.
fn finish(mut cv: Canvas, y: i32, (x0, x1): (i32, i32), t: &Look, f: &Fonts) -> Card {
    let y = y + t.px(6.0);
    let last = line(&tr("Last 5 minutes"), f.small, t.light);
    let now = line(&tr("Now"), f.small, t.light);
    let base = baseline(y, t.px(SMALL_LINE), &last);
    put(&mut cv, &last, x0, base, t.dim);
    put(&mut cv, &now, x1 - now.m.w, base, t.text);
    let h = (y + t.px(SMALL_LINE) + t.px(PAD_BOTTOM)).min(cv.h);
    cv.px.truncate((cv.w * h) as usize);
    Card { w: cv.w, h, px: cv.px }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONYX: [u32; 8] = [0x1c1c1c, 0xf0f0f0, 0x9a9a9a, 0x3a3a3a, 0x40c8ff, 0xff9040, 0x4040f0, 0x303030];

    fn look(s: f32) -> Look {
        Look::new(&ONYX, false, s).unwrap()
    }

    fn count(c: &Card, color: u32) -> usize {
        let want = 0xFF00_0000 | (color & 0xFF) << 16 | color & 0xFF00 | color >> 16;
        c.px.iter().filter(|&&p| p == want).count()
    }

    fn celsius(v: f64) -> String {
        format!("{v:.0} °C")
    }

    fn load<'a>(log: &'a [i32], memory: Option<(u64, u64)>) -> Reading<'a> {
        Reading { name: "CPU", icon: Icon::Cpu, big: "43%".into(), hot: false, memory, vram: false, log, heat: None, top: Vec::new() }
    }

    #[test]
    fn the_cards_show_their_reading_figures_and_charts() {
        let t = look(1.0);
        let log: Vec<i32> = (0..150).map(|i| 20 + (i * 37 % 50)).collect();
        let plain = sensor(&load(&log, None), &t);
        assert!(count(&plain, ONYX[4]) > 20 && count(&plain, ONYX[6]) == 0);
        // The load now is a bar too, as the memory's is; a temperature has none.
        assert!(count(&plain, ONYX[7]) > 20);
        let hot = sensor(&Reading { heat: Some((celsius, None)), icon: Icon::Thermometer, ..load(&log, None) }, &t);
        assert_eq!(count(&hot, ONYX[7]), 0);
        let memory = sensor(&load(&log, Some((7 << 30, 12 << 30))), &t);
        assert!(memory.h > plain.h && count(&memory, ONYX[7]) > 20);
        let rows = vec![top::Row { name: "a program".into(), amount: "12%".into(), icon: None }; 3];
        assert!(sensor(&Reading { top: rows, ..load(&log, None) }, &t).h > plain.h + 40);
        // Nothing read yet: no figures, and no failure.
        assert!(sensor(&load(&[], None), &t).h > 0);
        assert_eq!(plain.px.len(), (plain.w * plain.h) as usize);
        assert!(sensor(&load(&log, None), &look(1.5)).w > plain.w);
        assert!(Look::new(&ONYX[..7], false, 1.0).is_none());
    }

    #[test]
    fn a_temperature_is_red_where_it_is_too_hot() {
        let of = |log: &[i32], hot, from| sensor(&Reading { heat: Some((celsius, from)), icon: Icon::Thermometer, hot, ..load(log, None) }, &look(1.0));
        assert_eq!(count(&of(&[42, 45, 44, 48, 44], false, Some(80)), ONYX[6]), 0);
        assert!(count(&of(&[71, 78, 86, 83, 84], true, Some(80)), ONYX[6]) > 40);
        assert_eq!(count(&of(&[71, 78, 86, 83, 84], false, None), ONYX[6]), 0);
    }

    #[test]
    fn temperature_scale_is_round_and_wide_enough() {
        assert_eq!(temperature_range(&[42, 45, 48]), (30, 60));
        assert_eq!(temperature_range(&[71, 86]), (65, 95));
        for log in [&[][..], &[5][..], &[30, 99][..], &[-5, 3][..]] {
            let (lo, hi) = temperature_range(log);
            assert!(hi - lo >= 30 && lo % 5 == 0 && hi % 5 == 0, "{log:?}");
            assert!(log.iter().all(|v| (lo..=hi).contains(v)));
        }
    }

    #[test]
    fn network_card_draws_both_directions_on_one_scale() {
        let t = look(1.0);
        let rates: Vec<(u64, u64)> = (0..150).map(|i| ((5 + i % 7) << 20, (i % 3 + 1) << 18)).collect();
        let full = network("Network", &rates, Some((1 << 30, 200 << 20)), &t);
        assert!(count(&full, ONYX[4]) > 20 && count(&full, ONYX[5]) > 20);
        let empty = network("Network", &[], None, &t);
        assert!(empty.h < full.h);
        assert!(network("Network", &[(1000, 10)], Some((1000, 10)), &t).h > empty.h);
        assert_eq!([0, 3 << 20, 10 << 20, (900 << 20) + 1].map(rate_scale), [1024, 5 << 20, 10 << 20, 1 << 30]);
        assert!(alike(COLORREF(0xe8e8e8), COLORREF(0xe4ebe6)) && !alike(t.accent, t.blue));
        let pieces = dashes(&[(0.0, 0.0), (100.0, 0.0)], 5.0, 3.0);
        assert_eq!(pieces.len(), 13);
        assert!(pieces.iter().all(|p| p.last().unwrap().0 - p[0].0 <= 5.0 + 1e-3));
    }

    #[test]
    fn average_and_highest_split_in_every_language() {
        for (code, words) in crate::lang::ALL {
            for key in ["Average {level} · highest {max}", "Average {level}% · highest {max}%"] {
                let text = words.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(" = ")).unwrap_or(key);
                assert_eq!(text.matches(" · ").count(), 1, "{code}: {text}");
            }
        }
    }
}
