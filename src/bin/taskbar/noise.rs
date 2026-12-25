//! The noise control on the card of Sony headphones (redesign stage 18): one capsule with three icon
//! segments (off, ambient sound, noise cancelling) under the battery bar, like Nothing X / Sony
//! Sound Connect. The card reads the mode once after it has stayed open a moment, a left click on
//! another segment sets it, and only a mode the headphones confirm is highlighted. What shows and
//! what a click asks for is `sony_mdr::control`, shared with the headphones tab; the channel is
//! `sony_mdr::owner`'s, for the card, the tab and the battery alike. The pill glides
//! to a newly confirmed mode while the icon there plays its own short move (barriers closing in,
//! waves opening out, the silhouette settling), the keyframes of `hover-cards-mockup.html`.
//!
//! The block is painted over a card drawn without it (`App::card_content` keeps that base), so a
//! frame of these moves does not draw the text and the chart again.
use super::*;
use batteryhub::cardfx::NoiseHits;
use batteryhub::drivers::sony_mdr::control::Control;
pub(super) use batteryhub::drivers::sony_mdr::control::index;
use batteryhub::drivers::sony_mdr::noise::{Error, Mode, Reading};
use batteryhub::drivers::sony_mdr::owner::{self, Reply, Request};
use batteryhub::drivers::sony_mdr::timing::{Click, Source, now_us};
use cards::{CardLook, fit_line, line};

/// Sizes at 100 %: the line over the capsule, the gap under it, the capsule (1 px border, 3 px
/// padding, 30 px segments, 3 px between them) and the icons.
const HEAD: f32 = 15.0;
const HEAD_GAP: f32 = 6.0;
const PILL_H: f32 = 38.0;
const INSET: f32 = 4.0;
const GAP: f32 = 3.0;
const ICON: f32 = 20.0;
/// The block's height and the space under it.
pub(super) const BLOCK: f32 = HEAD + HEAD_GAP + PILL_H;
pub(super) const AFTER: f32 = 13.0;
/// The pill's glide, the longest icon move (the outer wave starts 65 ms late and takes 320 ms),
/// the pill fading in on the first reading, one breath of the segment that waits for an answer.
pub(super) const PILL_MS: f32 = 230.0;
const ICON_MS: f32 = 385.0;
const FADE_MS: f32 = 200.0;
const PULSE_MS: f32 = 1200.0;
/// The first reading waits until the card has stayed open this long (not when the mouse just
/// passes over the widget).
pub(super) const READ_DELAY_MS: u32 = 350;
/// The tooltip's distance from what it explains.
const TIP_GAP: f32 = 6.0;

/// Who asked for the mode an answer brings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum For {
    /// The card, with its ticket.
    Card(u32),
    /// A dashboard: its window and its ticket.
    Dashboard(usize, u32),
    /// Nobody: a battery poll read it, or the button or another app changed it.
    Nobody,
}

/// WM_NOISE_DONE: what a pair answered or told.
pub(super) struct Answer {
    pub key: String,
    pub reply: Reply,
    pub to: For,
}

/// The full name of segment `i`, in the dashboard's words.
pub(super) fn name(i: usize) -> String {
    match i {
        0 => tr("Off"),
        1 => tr("Ambient sound"),
        _ => tr("Noise cancelling"),
    }
}

/// What the mouse is on in the block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Spot {
    Segment(usize),
    Message,
    Refresh,
}

/// A glide to a newly confirmed mode: from where the pill was on screen (a segment position,
/// fractional in the middle of a glide; None when there was no pill yet, then it fades in).
#[derive(Clone, Copy, Debug)]
pub(super) struct Glide {
    pub from: Option<f32>,
    pub to: usize,
    pub at: Instant,
}

/// The control on the card that is open: its state, and what moves on it.
#[derive(Default)]
pub(super) struct Noise {
    control: Control,
    /// Since when the request is on its way (the waiting segment breathes from there).
    pub since: Option<Instant>,
    pub hover: Option<Spot>,
    pub glide: Option<Glide>,
    /// The segment that waited for an answer fades out from how lit it was (segment, light, since).
    pub fade: Option<(usize, f32, Instant)>,
    /// The last frame drawn was a moving one: one more, at rest, ends it.
    pub moved: bool,
    /// Requests the tests made instead of opening Bluetooth channels.
    #[cfg(test)]
    pub sent: Vec<(String, Option<Mode>)>,
}

impl std::ops::Deref for Noise {
    type Target = Control;
    fn deref(&self) -> &Control {
        &self.control
    }
}

impl std::ops::DerefMut for Noise {
    fn deref_mut(&mut self) -> &mut Control {
        &mut self.control
    }
}

impl Noise {
    /// The card of `key` opened: its last known mode shows, a reading is due.
    pub fn open(&mut self, key: &str) {
        self.still();
        self.control.open(key);
    }

    /// The card closed (or shows another device).
    pub fn close(&mut self) {
        self.still();
        self.control.close();
    }

    /// The headphones are asleep or gone.
    pub fn lose(&mut self) {
        self.still();
        self.control.lose();
    }

    fn still(&mut self) {
        self.since = None;
        self.hover = None;
        self.glide = None;
        self.fade = None;
    }

    /// How lit the segment that waits for an answer is at `now` (it breathes with animations).
    fn breath(&self, now: Instant, motion: bool) -> f32 {
        if !motion {
            return 0.28;
        }
        let ms = self.since.map_or(0.0, |at| now.saturating_duration_since(at).as_secs_f32() * 1000.0);
        0.27 - 0.1 * (ms / PULSE_MS * std::f32::consts::TAU).cos()
    }

    /// Starts a reading (None) or a change; None when one is already on its way.
    pub fn request(&mut self, wanted: Option<Mode>, now: Instant) -> Option<(u32, String, Option<Mode>)> {
        let ticket = self.control.request(wanted)?;
        self.since = Some(now);
        Some((ticket, self.key.clone(), wanted))
    }

    /// An answer came (see `Control::finish`): the pill glides to the mode it brings.
    pub fn finish(&mut self, ticket: u32, key: &str, reply: Result<Reading, Error>, now: Instant, motion: bool) -> bool {
        let was = self.pill(now, motion).map(|(at, _)| at);
        let wanted = self.pending.and_then(|p| p.1);
        let light = self.breath(now, motion);
        if !self.control.finish(ticket, key, reply) {
            return false;
        }
        // The segment asked for fades out while the pill glides (it does not go dark at once).
        self.fade = wanted.filter(|_| motion).map(|w| (index(w), light, now));
        self.since = None;
        self.glide_from(was, now);
        true
    }

    /// The pair told its mode without a request of the card (see `Control::observe`).
    pub fn observe(&mut self, key: &str, reading: &Reading, now: Instant, motion: bool) -> bool {
        let was = self.pill(now, motion).map(|(at, _)| at);
        let changed = self.control.observe(key, reading);
        if changed {
            self.glide_from(was, now);
        }
        changed
    }

    fn glide_from(&mut self, was: Option<f32>, now: Instant) {
        if let Some(to) = self.current.map(index)
            && was.is_none_or(|w| (w - to as f32).abs() > 0.001)
        {
            self.glide = Some(Glide { from: was, to, at: now });
        }
    }

    /// The answer a pair in `mode` gives to the request on its way.
    #[cfg(test)]
    pub fn told(&self, mode: Mode) -> Reading {
        let ambient = if let Mode::Ambient { level, voice } = mode { Some((level, voice)) } else { None };
        Reading { mode, ambient, confirmed: self.pending.and_then(|p| p.1).is_none_or(|w| w == mode) }
    }

    /// Where the pill is (a segment position) and how opaque, at `now`.
    pub fn pill(&self, now: Instant, motion: bool) -> Option<(f32, f32)> {
        let to = index(self.current?);
        match self.glide.filter(|g| motion && g.to == to) {
            Some(g) => {
                let ms = now.saturating_duration_since(g.at).as_secs_f32() * 1000.0;
                Some(match g.from {
                    Some(from) => (from + (to as f32 - from) * batteryhub::gui::ease_out(ms / PILL_MS), 1.0),
                    None => (to as f32, batteryhub::gui::ease_out(ms / FADE_MS)),
                })
            }
            None => Some((to as f32, 1.0)),
        }
    }

    /// Something on the control moves at `now`: a glide, an icon, or the segment that waits.
    pub fn moving(&self, now: Instant, motion: bool) -> bool {
        let since = |at: Instant| now.saturating_duration_since(at).as_secs_f32() * 1000.0;
        motion
            && (self.glide.is_some_and(|g| since(g.at) < ICON_MS.max(PILL_MS))
                || self.fade.is_some_and(|(_, _, at)| since(at) < PILL_MS)
                || self.queued.is_some()
                || matches!(self.pending, Some((_, Some(_)))))
    }

    /// The control as drawn at `now`.
    pub fn view(&self, live: bool, asleep: bool, now: Instant, motion: bool) -> View {
        let q = |v: f32| (v * 1000.0).round() / 1000.0;
        let icon = self.glide.filter(|g| motion && Some(g.to) == self.current.map(index)).and_then(|g| {
            let ms = now.saturating_duration_since(g.at).as_secs_f32() * 1000.0;
            (ms < ICON_MS).then_some((g.to, q(ms)))
        });
        let waiting = match (self.asked(), self.fade) {
            (Some(i), _) => Some((i, q(self.breath(now, motion)))),
            (None, Some((i, light, at))) if motion && self.pending.is_none() => {
                let ms = now.saturating_duration_since(at).as_secs_f32() * 1000.0;
                (ms < PILL_MS).then(|| (i, q(light * (1.0 - batteryhub::gui::ease_out(ms / PILL_MS)))))
            }
            _ => None,
        };
        View {
            two: false,
            live,
            asleep,
            current: self.current.map(index),
            pill: self.pill(now, motion).map(|(p, a)| (q(p), q(a))),
            icon,
            waiting,
            hover: self.hover,
            reading: matches!(self.pending, Some((_, None))),
            error: self.error,
            failed: self.failed,
            ready: live && self.current.is_some() && !self.failed,
        }
    }
}

/// Everything the block's pixels depend on (also part of the card's cache signature).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct View {
    pub two: bool,
    pub live: bool,
    pub asleep: bool,
    pub current: Option<usize>,
    /// Pill position (segment, fractional while gliding) and opacity.
    pub pill: Option<(f32, f32)>,
    /// The icon playing its move: its segment and ms since the mode was confirmed.
    pub icon: Option<(usize, f32)>,
    /// The segment asked for, softly lit while the answer is on its way, and how much.
    pub waiting: Option<(usize, f32)>,
    pub hover: Option<Spot>,
    pub reading: bool,
    pub error: Option<Error>,
    pub failed: bool,
    pub ready: bool,
}

/// Where the block goes on a card: its left and right edge and its top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Slot {
    pub x0: i32,
    pub x1: i32,
    pub y: i32,
}

/// The two or three segments inside the capsule [x0, x1) whose top is `top`: equal, 3 px apart. Drawn
/// and clicked from the same rectangles.
pub(super) fn segments(x0: i32, x1: i32, top: i32, s: f32, two: bool) -> [[i32; 4]; 3] {
    let px = |v: f32| (v * s).round() as i32;
    let (inset, gap) = (px(INSET).max(2), px(GAP).max(1));
    let (ix0, ix1) = (x0 + inset, x1 - inset);
    let count = if two { 2 } else { 3 };
    let room = (ix1 - ix0 - (count - 1) * gap).max(count);
    let (y0, y1) = (top + inset, top + px(PILL_H) - inset);
    std::array::from_fn(|i| {
        let i = i as i32;
        if i >= count {
            return [0; 4];
        }
        [ix0 + room * i / count + gap * i, y0, ix0 + room * (i + 1) / count + gap * i, y1]
    })
}

// ---- drawing -------------------------------------------------------------------------------------

/// Coverage (0..1) of a pixel centre by a rounded rectangle with fractional edges.
fn rrect_cover(px: f32, py: f32, r: [f32; 4], radius: f32) -> f32 {
    let (cx, cy) = ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
    let (hw, hh) = ((r[2] - r[0]) / 2.0, (r[3] - r[1]) / 2.0);
    let rad = radius.min(hw).min(hh).max(0.0);
    let (qx, qy) = ((px - cx).abs() - (hw - rad), (py - cy).abs() - (hh - rad));
    let outside = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rad;
    (0.5 - outside).clamp(0.0, 1.0)
}

/// An anti-aliased rounded rectangle at fractional coordinates (the gliding pill).
fn fill_rrect_f(cv: &mut Canvas, r: [f32; 4], radius: f32, c: COLORREF, alpha: f32) {
    if alpha <= 0.0 {
        return;
    }
    let (x0, y0) = ((r[0].floor() as i32).max(0), (r[1].floor() as i32).max(0));
    let (x1, y1) = ((r[2].ceil() as i32).min(cv.w), (r[3].ceil() as i32).min(cv.h));
    for y in y0..y1 {
        for x in x0..x1 {
            let a = rrect_cover(x as f32 + 0.5, y as f32 + 0.5, r, radius) * alpha;
            if a > 0.0 {
                cv.blend(x, y, c, (a.min(1.0) * 255.0).round() as u32);
            }
        }
    }
}

/// A box with a one-pixel border, both anti-aliased.
fn boxed_f(cv: &mut Canvas, r: [f32; 4], radius: f32, fill: COLORREF, border: COLORREF) {
    fill_rrect_f(cv, r, radius, border, 1.0);
    fill_rrect_f(cv, [r[0] + 1.0, r[1] + 1.0, r[2] - 1.0, r[3] - 1.0], (radius - 1.0).max(0.0), fill, 1.0);
}

/// A filled polygon (even-odd), 4 x 4 samples a pixel.
fn fill_poly(cv: &mut Canvas, pts: &[(f32, f32)], c: COLORREF, alpha: f32) {
    if pts.len() < 3 || alpha <= 0.0 {
        return;
    }
    let (mut l, mut r, mut t, mut b) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
    for &(x, y) in pts {
        (l, r, t, b) = (l.min(x), r.max(x), t.min(y), b.max(y));
    }
    let inside = |x: f32, y: f32| {
        let mut odd = false;
        for i in 0..pts.len() {
            let ((ax, ay), (bx, by)) = (pts[i], pts[(i + 1) % pts.len()]);
            if (ay > y) != (by > y) && x < ax + (y - ay) / (by - ay) * (bx - ax) {
                odd = !odd;
            }
        }
        odd
    };
    for y in (t.floor() as i32).max(0)..(b.ceil() as i32).min(cv.h) {
        for x in (l.floor() as i32).max(0)..(r.ceil() as i32).min(cv.w) {
            let hits = (0..16).filter(|j| inside(x as f32 + ((j % 4) as f32 + 0.5) / 4.0, y as f32 + ((j / 4) as f32 + 0.5) / 4.0)).count();
            if hits > 0 {
                cv.blend(x, y, c, (hits as f32 / 16.0 * alpha * 255.0).round() as u32);
            }
        }
    }
}

/// cubic-bezier(0.22, 1, 0.36, 1), the mockup's easing between keyframes.
pub(super) fn css_ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let (x1, y1, x2, y2) = (0.22_f32, 1.0_f32, 0.36_f32, 1.0_f32);
    let bez = |u: f32, a: f32, b: f32| 3.0 * (1.0 - u) * (1.0 - u) * u * a + 3.0 * (1.0 - u) * u * u * b + u * u * u;
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.0;
        if bez(mid, x1, x2) < t { lo = mid } else { hi = mid }
    }
    bez((lo + hi) / 2.0, y1, y2)
}

/// A CSS keyframe animation at `ms`: `dur` long after `delay` (the first frame holds before it,
/// like `fill-mode: both`), eased between keyframes.
fn keyframes<const N: usize>(ms: f32, delay: f32, dur: f32, frames: &[(f32, [f32; N])]) -> [f32; N] {
    let p = ((ms - delay) / dur).clamp(0.0, 1.0);
    for pair in frames.windows(2) {
        let ((a, va), (b, vb)) = (pair[0], pair[1]);
        if p <= b {
            let k = css_ease(((p - a) / (b - a).max(1e-6)).clamp(0.0, 1.0));
            return std::array::from_fn(|i| va[i] + (vb[i] - va[i]) * k);
        }
    }
    frames.last().map_or([0.0; N], |f| f.1)
}

/// Points of a circular arc (SVG units) from `a0` to `a1` (radians, y down).
fn arc(cx: f32, cy: f32, r: f32, a0: f32, a1: f32, n: usize) -> Vec<(f32, f32)> {
    (0..=n).map(|i| a0 + (a1 - a0) * i as f32 / n as f32).map(|a| (cx + r * a.cos(), cy + r * a.sin())).collect()
}

/// The left one of the arcs "M x y0 a r r 0 0 0 0 (y1 - y0)" (bulging left), and its mirror.
fn side_arc(x: f32, y0: f32, y1: f32, r: f32, right: bool) -> Vec<(f32, f32)> {
    let half = (y1 - y0) / 2.0;
    let cx = x + (r * r - half * half).max(0.0).sqrt();
    let a = (half / r).asin();
    let pts = arc(cx, (y0 + y1) / 2.0, r, std::f32::consts::PI + a, std::f32::consts::PI - a, 14);
    if right { pts.into_iter().map(|(x, y)| (18.0 - x, y)).collect() } else { pts }
}

fn cubic(p0: (f32, f32), c1: (f32, f32), c2: (f32, f32), p1: (f32, f32), n: usize) -> Vec<(f32, f32)> {
    (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            let f = |a: f32, b: f32, c: f32, d: f32| u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d;
            (f(p0.0, c1.0, c2.0, p1.0), f(p0.1, c1.1, c2.1, p1.1))
        })
        .collect()
}

/// The shoulders of the silhouette: "M x0 y0 c ... s ..." of the mockup's icons, as points.
fn shoulders(x0: f32, y0: f32, c1: (f32, f32), c2: (f32, f32), top: (f32, f32), c4: (f32, f32), end: (f32, f32)) -> Vec<(f32, f32)> {
    let p0 = (x0, y0);
    let a = (p0.0 + c1.0, p0.1 + c1.1);
    let b = (p0.0 + c2.0, p0.1 + c2.1);
    let m = (p0.0 + top.0, p0.1 + top.1);
    // "s": the first control point mirrors the last one about the joint.
    let c = (2.0 * m.0 - b.0, 2.0 * m.1 - b.1);
    let d = (m.0 + c4.0, m.1 + c4.1);
    let e = (m.0 + end.0, m.1 + end.1);
    let mut pts = cubic(p0, a, b, m, 10);
    pts.extend(cubic(m, c, d, e, 10).into_iter().skip(1));
    pts
}

/// One part of an icon: its points (SVG units of the 18-unit box), filled or stroked, and its
/// opacity in the drawing.
struct Part {
    pts: Vec<(f32, f32)>,
    filled: bool,
    alpha: f32,
}

/// Moves a part: scaled (sx, sy) about its own centre (`transform-box: fill-box`), then shifted.
fn moved(mut part: Part, tx: f32, sx: f32, sy: f32, opacity: f32) -> Part {
    let (mut l, mut r, mut t, mut b) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
    for &(x, y) in &part.pts {
        (l, r, t, b) = (l.min(x), r.max(x), t.min(y), b.max(y));
    }
    let (cx, cy) = ((l + r) / 2.0, (t + b) / 2.0);
    for p in &mut part.pts {
        *p = (cx + (p.0 - cx) * sx + tx, cy + (p.1 - cy) * sy);
    }
    part.alpha *= opacity;
    part
}

/// The icon of segment `i` in SVG units, `ms` into its move (None: at rest).
fn icon_parts(i: usize, ms: Option<f32>) -> Vec<Part> {
    let stroke = |pts: Vec<(f32, f32)>| Part { pts, filled: false, alpha: 1.0 };
    let circle = |r: f32| arc(9.0, 6.6, r, 0.0, std::f32::consts::TAU, 28);
    // The silhouette: head and shoulders, outlined (off, ambient) or filled (cancelling).
    let head_outline = || vec![stroke(circle(2.3)), stroke(shoulders(5.4, 14.2, (0.45, -2.0), (1.85, -3.2), (3.6, -3.2), (3.15, 1.2), (3.6, 3.2)))];
    let at = ms.unwrap_or(10_000.0);
    // Scaling the head and the shoulders together: about the centre of both.
    let core = |parts: Vec<Part>, s: f32, opacity: f32| -> Vec<Part> {
        let (mut l, mut r, mut t, mut b) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for p in &parts {
            for &(x, y) in &p.pts {
                (l, r, t, b) = (l.min(x), r.max(x), t.min(y), b.max(y));
            }
        }
        let (cx, cy) = ((l + r) / 2.0, (t + b) / 2.0);
        parts
            .into_iter()
            .map(|mut p| {
                for q in &mut p.pts {
                    *q = (cx + (q.0 - cx) * s, cy + (q.1 - cy) * s);
                }
                p.alpha *= opacity;
                p
            })
            .collect()
    };
    match i {
        0 => {
            let [s, o] = keyframes(at, 0.0, 240.0, &[(0.0, [1.12, 0.5]), (1.0, [1.0, 1.0])]);
            core(head_outline(), s, o)
        }
        1 => {
            let [s] = keyframes(at, 0.0, 280.0, &[(0.0, [0.84]), (0.6, [1.08]), (1.0, [1.0])]);
            let mut parts = core(head_outline(), s, 1.0);
            // Both arcs of a wave are one path: they scale about the middle between them.
            let wave = |x: f32, r: f32, y0: f32, y1: f32| {
                let mut pts = side_arc(x, y0, y1, r, false);
                let mirror = side_arc(x, y0, y1, r, true);
                let n = pts.len();
                pts.extend(mirror);
                (pts, n)
            };
            for (k, (x, r, y0, y1)) in [(4.2, 4.7, 5.9, 12.1), (2.1, 7.1, 4.4, 13.6)].into_iter().enumerate() {
                let [s, o] = if k == 0 {
                    keyframes(at, 0.0, 280.0, &[(0.0, [0.65, 0.0]), (0.55, [1.12, 1.0]), (1.0, [1.0, 1.0])])
                } else {
                    keyframes(at, 65.0, 320.0, &[(0.0, [0.6, 0.0]), (0.65, [1.16, 1.0]), (1.0, [1.0, 1.0])])
                };
                let (pts, n) = wave(x, r, y0, y1);
                let whole = moved(Part { pts, filled: false, alpha: 1.0 }, 0.0, s, s, o);
                let (left, right) = whole.pts.split_at(n);
                parts.push(Part { pts: left.to_vec(), filled: false, alpha: whole.alpha });
                parts.push(Part { pts: right.to_vec(), filled: false, alpha: whole.alpha });
            }
            parts
        }
        _ => {
            let [s] = keyframes(at, 0.0, 280.0, &[(0.0, [0.84]), (0.6, [1.08]), (1.0, [1.0])]);
            let filled = vec![
                Part { pts: circle(2.5), filled: true, alpha: 1.0 },
                Part { pts: shoulders(5.2, 14.3, (0.45, -2.15), (1.9, -3.4), (3.8, -3.4), (3.35, 1.25), (3.8, 3.4)), filled: true, alpha: 1.0 },
            ];
            let mut parts = core(filled, s, 1.0);
            for right in [false, true] {
                let sign = if right { -1.0 } else { 1.0 };
                let [tx, sy, o] = keyframes(at, 0.0, 300.0, &[(0.0, [-2.4 * sign, 0.72, 0.35]), (0.65, [0.45 * sign, 1.06, 1.0]), (1.0, [0.0, 1.0, 1.0])]);
                let x = if right { 15.4 } else { 2.6 };
                parts.push(moved(stroke(vec![(x, 5.2), (x, 12.8)]), tx, 1.0, sy, o));
                let inner = Part { pts: side_arc(4.6, 6.8, 11.2, 3.6, right), filled: false, alpha: 0.65 };
                parts.push(moved(inner, tx, 1.0, sy, o));
            }
            parts
        }
    }
}

/// Draws icon `i` centred on (cx, cy), `size` px square.
fn draw_icon(cv: &mut Canvas, i: usize, cx: f32, cy: f32, size: f32, c: COLORREF, ms: Option<f32>) {
    let k = size / 18.0;
    let (ox, oy) = (cx - size / 2.0, cy - size / 2.0);
    for part in icon_parts(i, ms) {
        let pts: Vec<(f32, f32)> = part.pts.iter().map(|&(x, y)| (ox + x * k, oy + y * k)).collect();
        if part.filled {
            fill_poly(cv, &pts, c, part.alpha);
        } else {
            cv.stroke(&pts, 1.45 * k, c, part.alpha);
        }
    }
}

fn put_line(cv: &mut Canvas, l: &cards::Line, x: i32, top: i32, lh: i32, c: COLORREF) {
    let base = top + (lh - l.m.h) / 2 + l.ascent;
    cv.draw(&l.m, x, base - l.ascent, c, 255);
}

/// The text of an error, in the dashboard's words.
fn error_text(e: Error) -> String {
    match e {
        Error::Unconfirmed => tr("Change not confirmed. Refresh to check."),
        Error::Disconnected => tr("Disconnected"),
        Error::Unavailable | Error::Unsupported => tr("No response. Close Sony Sound Connect and refresh."),
    }
}

/// Paints the block into `slot` of a card's canvas. Its height never depends on the state.
pub(super) fn paint(cv: &mut Canvas, slot: Slot, v: &View, look: &CardLook, f: &Fonts, s: f32) -> NoiseHits {
    let t = look.t;
    let light = look.light();
    let px = |v: f32| (v * s).round() as i32;
    let (x0, x1, y) = (slot.x0, slot.x1, slot.y);
    let (inner, head) = (x1 - x0, px(HEAD));
    let mut hits = NoiseHits::default();

    // The line over the capsule: the title and the confirmed mode, or what is wrong and Refresh.
    let problem = if v.live { v.error } else { None };
    if let Some(e) = problem {
        let label = line(&tr("Refresh"), f.card_small_b, light);
        let cw = label.m.w + 2 * px(9.0);
        let chip = [x1 - cw, y - px(2.0), x1, y + head + px(2.0)];
        let hovered = v.hover == Some(Spot::Refresh);
        let ch = (chip[3] - chip[1]) as f32;
        let rect = chip.map(|c| c as f32);
        if hovered {
            fill_rrect_f(cv, rect, ch / 2.0, t.button_hover, 1.0);
        } else {
            boxed_f(cv, rect, ch / 2.0, t.deep, t.stroke);
        }
        put_line(cv, &label, chip[0] + px(9.0), chip[1], chip[3] - chip[1], t.text);
        let msg = fit_line(&error_text(e), f.card_small, light, inner - cw - px(8.0));
        put_line(cv, &msg, x0, y, head, t.orange);
        hits.refresh = Some(chip);
        hits.message = Some([x0, y - px(2.0), x0 + msg.m.w, y + head + px(2.0)]);
    } else {
        let (status, color) = if !v.live {
            (if v.asleep { tr("Asleep") } else { tr("Disconnected") }, t.dim)
        } else if let Some(i) = v.current {
            (name(i), t.text)
        } else {
            (tr("Loading..."), t.dim)
        };
        let status = fit_line(&status, f.card_small_b, light, inner * 3 / 5);
        let title = fit_line(&tr("Noise control"), f.card_small, light, inner - status.m.w - px(10.0));
        put_line(cv, &title, x0, y, head, t.dim);
        put_line(cv, &status, x1 - status.m.w, y, head, color);
    }

    // The capsule.
    let top = y + head + px(HEAD_GAP);
    let ph = px(PILL_H);
    boxed_f(cv, [x0 as f32, top as f32, x1 as f32, (top + ph) as f32], ph as f32 / 2.0, t.deep, t.stroke);
    let count = if v.two { 2 } else { 3 };
    let segs = segments(x0, x1, top, s, v.two);
    hits.segments = segs;
    let seg_f = |i: usize| segs[i].map(|c| c as f32);
    let radius = (segs[0][3] - segs[0][1]) as f32 / 2.0;
    let hover_seg = match v.hover {
        Some(Spot::Segment(i)) => Some(i),
        _ => None,
    };
    if let Some(i) = hover_seg.filter(|&i| v.ready && v.current != Some(i)) {
        fill_rrect_f(cv, seg_f(i), radius, t.button_hover, 1.0);
    }
    if let Some((i, a)) = v.waiting.filter(|&(i, _)| i < count) {
        fill_rrect_f(cv, seg_f(i), radius, t.accent, a);
    }
    // The pill, between two segments while it glides.
    let pill_rect = v.pill.filter(|&(p, _)| p <= (count - 1) as f32).map(|(p, a)| {
        let (i0, i1) = (p.floor().clamp(0.0, 2.0) as usize, p.ceil().clamp(0.0, 2.0) as usize);
        let k = p - p.floor();
        let (r0, r1) = (seg_f(i0), seg_f(i1));
        (std::array::from_fn::<f32, 4, _>(|j| r0[j] + (r1[j] - r0[j]) * k), a)
    });
    if let Some((r, a)) = pill_rect {
        if v.failed {
            // Not sure any more: the last confirmed mode, outlined.
            fill_rrect_f(cv, r, radius, t.accent, a * 0.55);
            fill_rrect_f(cv, [r[0] + 1.5, r[1] + 1.5, r[2] - 1.5, r[3] - 1.5], radius - 1.5, t.deep, a);
        } else {
            fill_rrect_f(cv, r, radius, t.accent, a);
        }
    }
    // The icons: each pixel takes `on_accent` where the pill is under it and `dim` elsewhere, so
    // an icon the pill passes stays sharp on both sides of its edge.
    let size = ICON * s;
    let on = if v.failed { t.text } else { t.on_accent };
    for i in 0..count {
        let r = seg_f(i);
        let (cx, cy) = ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
        let base = if !v.live || v.current.is_none() {
            t.faint
        } else if v.ready && hover_seg == Some(i) && v.current != Some(i) {
            t.text
        } else {
            t.dim
        };
        let ms = v.icon.filter(|&(k, _)| k == i).map(|(_, ms)| ms);
        // The icon's coverage, drawn white on a canvas of its own (with room for the moves).
        let box_w = (size * 1.6).ceil() as i32;
        let (ox, oy) = ((cx - box_w as f32 / 2.0).floor() as i32, (cy - box_w as f32 / 2.0).floor() as i32);
        let mut m = Canvas { w: box_w, h: box_w, px: vec![0; (box_w * box_w) as usize] };
        draw_icon(&mut m, i, cx - ox as f32, cy - oy as f32, size, rgb(255, 255, 255), ms);
        for yy in 0..box_w {
            for xx in 0..box_w {
                let a = m.px[(yy * box_w + xx) as usize] >> 24;
                if a == 0 {
                    continue;
                }
                let (x, y) = (ox + xx, oy + yy);
                let under = pill_rect.map_or(0.0, |(p, pa)| rrect_cover(x as f32 + 0.5, y as f32 + 0.5, p, radius) * pa);
                cv.blend(x, y, mix_color(base, on, under), a);
            }
        }
    }
    hits
}

/// The tooltip: the full name of what the mouse is on, on the card's colours.
pub(super) fn render_tip(text: &str, look: &CardLook, f: &Fonts, s: f32) -> (i32, i32, Vec<u32>) {
    let px = |v: f32| (v * s).round() as i32;
    let l = line(text, f.card_small, look.light());
    let (w, h) = (l.m.w + 2 * px(9.0), px(24.0));
    let mut cv = Canvas { w, h, px: vec![0; (w * h) as usize] };
    let r = [0.0, 0.0, w as f32, h as f32];
    boxed_f(&mut cv, r, px(7.0) as f32, look.bg, look.border);
    put_line(&mut cv, &l, px(9.0), 0, h, look.t.text);
    (w, h, cv.px)
}

/// The tooltip's text for a spot.
pub(super) fn tip_text(spot: Spot, error: Option<Error>) -> Option<String> {
    match spot {
        Spot::Segment(i) => Some(name(i)),
        Spot::Message | Spot::Refresh => error.map(error_text),
    }
}

/// Where the tooltip goes: centred under `anchor` (screen), inside `work`, never over the anchor
/// itself (above it when there is no room below).
pub(super) fn tip_place(anchor: RECT, w: i32, h: i32, work: RECT, s: f32) -> POINT {
    let gap = (TIP_GAP * s).round() as i32;
    let x = ((anchor.left + anchor.right) / 2 - w / 2).clamp(work.left, (work.right - w).max(work.left));
    let below = anchor.bottom + gap;
    let y = if below + h <= work.bottom { below } else { (anchor.top - gap - h).max(work.top) };
    POINT { x, y }
}

// ---- the card ------------------------------------------------------------------------------------

impl App {
    /// This device's card gets the control: a Sony pair with a supported MDR format.
    pub(super) fn noise_shown(&self, d: &DeviceStatus) -> bool {
        !d.is_system() && batteryhub::dashboard::has_noise_control(d)
    }

    fn noise_clock(&self) -> Instant {
        self.noise_clock.unwrap_or_else(Instant::now)
    }

    /// The control of `d`'s card as drawn now.
    pub(super) fn noise_view(&self, d: &DeviceStatus) -> View {
        let live = d.connected && !d.asleep;
        let two = d.noise.is_some_and(|c| c.segments() == 2);
        if self.card_noise.key != d.key {
            return View { two, live, asleep: d.asleep, ..Default::default() };
        }
        View { two, ..self.card_noise.view(live, d.asleep, self.noise_clock(), self.card_motion) }
    }

    /// A card is shown for `d` (`opening`: it was not on screen for this device a moment ago).
    /// The mode is read once, after the card has stayed open for a moment.
    pub(super) fn noise_sync(&mut self, d: &DeviceStatus, opening: bool) {
        if !self.noise_shown(d) {
            if !self.card_noise.key.is_empty() {
                self.noise_close();
            }
            return;
        }
        let live = d.connected && !d.asleep;
        if opening || self.card_noise.key != d.key {
            self.noise_tip_hide();
            self.card_noise.open(&d.key);
        } else if !live && (self.card_noise.current.is_some() || self.card_noise.pending.is_some()) {
            self.card_noise.lose();
        }
        if live && self.card_noise.read_due && !self.main.0.is_null() {
            unsafe {
                SetTimer(Some(self.main), TIMER_NOISE, READ_DELAY_MS, None);
            }
        }
    }

    /// TIMER_NOISE: the card stayed open, read the mode.
    pub(super) fn noise_read_due(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.main), TIMER_NOISE);
        }
        let key = self.card_noise.key.clone();
        let open = self.card_anim.visible && self.card_anim.showing && self.card_anim.content.as_ref().is_some_and(|c| c.key == key);
        let live = self.devices.get(&key).is_some_and(|t| t.status.connected && !t.status.asleep);
        if open && live && self.card_noise.read_due {
            self.noise_start(None, 0);
        }
    }

    /// Sends a reading (None) or a change to the headphones of the open card. `at_us`: when it
    /// was clicked (timing::now_us).
    pub(super) fn noise_start(&mut self, wanted: Option<Mode>, at_us: u64) -> bool {
        #[cfg(not(test))]
        let Some(target) = batteryhub::window_results::target(self.main) else { return false };
        let Some((ticket, key, wanted)) = self.card_noise.request(wanted, self.noise_clock()) else { return false };
        #[cfg(not(test))]
        {
            let click = wanted.map(|_| Click { source: Source::Card, at_us, ipc_us: None });
            let to = key.clone();
            owner::request(&key, wanted, click, move |reply| target.post(WM_NOISE_DONE, Answer { key: to, reply, to: For::Card(ticket) }));
        }
        #[cfg(test)]
        {
            let _ = (ticket, at_us);
            self.card_noise.sent.push((key, wanted));
        }
        self.repaint_card();
        self.noise_animate();
        true
    }

    /// COPY_SOUND: a dashboard asks for the mode of a pair, or to change it. The same channel as
    /// the card's; the answer goes to both. False: nothing was started.
    pub(super) fn noise_for_dashboard(&self, requester: HWND, request: Request<'_>) -> bool {
        let Some(status) = self.devices.get(request.key).map(|t| &t.status) else { return false };
        if !status.connected
            || status.asleep
            || !batteryhub::dashboard::has_noise_control(status)
            || !batteryhub::dashboard::shows_device(requester, request.key)
        {
            return false;
        }
        let Some(target) = batteryhub::window_results::target(self.main) else { return false };
        let click = request.wanted.map(|_| Click { source: Source::Tab, at_us: request.at_us, ipc_us: Some(now_us().saturating_sub(request.at_us)) });
        let (key, to) = (request.key.to_string(), For::Dashboard(requester.0 as usize, request.ticket));
        owner::request(request.key, request.wanted, click, move |reply| target.post(WM_NOISE_DONE, Answer { key, reply, to }));
        true
    }

    /// WM_NOISE_DONE: the card and every dashboard show what the pair confirmed.
    pub(super) fn on_noise_answer(&mut self, a: Answer) {
        if let Some(caps) = a.reply.caps
            && let Some(t) = self.devices.get_mut(&a.key)
        {
            t.status.noise = Some(caps);
        }
        if let For::Dashboard(window, ticket) = a.to {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(window as *mut c_void)),
                    batteryhub::dashboard::WM_DASH_SOUND_DONE,
                    WPARAM(ticket as usize),
                    LPARAM(a.reply.pack() as isize),
                );
            }
        }
        if let Ok(reading) = &a.reply.result {
            batteryhub::dashboard::send_noise(&a.key, reading);
        }
        match (a.to, a.reply.result) {
            (For::Card(ticket), result) => self.on_noise_done(ticket, &a.key, result),
            (_, Ok(reading)) => self.on_noise_seen(&a.key, &reading),
            (_, Err(_)) => {}
        }
    }

    /// The answer to a request of the card.
    pub(super) fn on_noise_done(&mut self, ticket: u32, key: &str, result: Result<Reading, Error>) {
        let (now, motion) = (self.noise_clock(), self.card_motion);
        if !self.card_noise.finish(ticket, key, result, now, motion) {
            return;
        }
        if let Some((mode, at_us)) = self.card_noise.next() {
            self.noise_start(Some(mode), at_us);
        }
        self.repaint_card();
        self.noise_tip_refresh();
        self.noise_animate();
    }

    /// The pair is in this mode, and the card did not ask.
    pub(super) fn on_noise_seen(&mut self, key: &str, reading: &Reading) {
        let (now, motion) = (self.noise_clock(), self.card_motion);
        if self.card_noise.observe(key, reading, now, motion) {
            self.repaint_card();
            self.noise_tip_refresh();
            self.noise_animate();
        }
    }

    /// Keeps TIMER_CARD running while the control moves.
    fn noise_animate(&mut self) {
        if self.card_noise.moving(self.noise_clock(), self.card_motion) && !self.main.0.is_null() {
            unsafe {
                SetTimer(Some(self.main), TIMER_CARD, 15, None);
            }
        }
    }

    /// One step of the control's moves (TIMER_CARD): draws the card again if it moves (or has just
    /// stopped). True while it still moves.
    pub(super) fn noise_frame(&mut self) -> bool {
        let moving = !self.card_noise.key.is_empty() && self.card_noise.moving(self.noise_clock(), self.card_motion);
        if !moving && !self.card_noise.moved {
            return false;
        }
        if !moving {
            self.card_noise.glide = None;
            self.card_noise.fade = None;
        }
        self.card_noise.moved = moving;
        self.repaint_card();
        moving
    }

    /// Draws the open card again in place (same size), for a change of the control.
    pub(super) fn repaint_card(&mut self) {
        let Some(key) = self.card_anim.content.as_ref().map(|c| c.key.clone()) else { return };
        if !self.card_anim.showing {
            return;
        }
        let Some(d) = self.devices.get(&key).map(|t| t.status.clone()) else { return };
        let (content, _) = self.card_content(&d);
        if self.card_anim.content.as_ref().is_some_and(|c| c.w == content.w && c.h == content.h) {
            self.card_anim.content = Some(content);
            if self.card_anim.at.is_none() {
                self.card_frame(1.0);
            }
        }
    }

    /// The spot of the control at card pixel (cx, cy).
    pub(super) fn noise_spot(content: &CardContent, cx: i32, cy: i32) -> Option<Spot> {
        let hits = content.noise?;
        let inside = |r: &[i32; 4]| cx >= r[0] && cx < r[2] && cy >= r[1] && cy < r[3];
        if let Some(i) = hits.segments.iter().position(inside) {
            return Some(Spot::Segment(i));
        }
        if hits.refresh.as_ref().is_some_and(inside) {
            return Some(Spot::Refresh);
        }
        hits.message.as_ref().is_some_and(inside).then_some(Spot::Message)
    }

    /// The mouse is on `spot` of the control (or off it): highlight and tooltip.
    pub(super) fn set_noise_hover(&mut self, spot: Option<Spot>) {
        if self.card_noise.hover == spot {
            return;
        }
        self.card_noise.hover = spot;
        if spot.is_some() && !self.card.0.is_null() {
            // A WM_MOUSELEAVE when the mouse leaves the card takes the highlight and tooltip away.
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.card, dwHoverTime: 0 };
            unsafe {
                let _ = TrackMouseEvent(&mut tme);
            }
        }
        self.repaint_card();
        self.noise_tip_refresh();
    }

    /// The hand cursor: over a segment that can be clicked, or Refresh.
    pub(super) fn noise_hand(&self, spot: Option<Spot>) -> bool {
        match spot {
            Some(Spot::Segment(i)) => self.card_noise.click(i).is_some() || self.card_noise.waits(),
            Some(Spot::Refresh) => self.card_noise.pending.is_none(),
            _ => false,
        }
    }

    /// A left click on the control (true: it was on the control, nothing else takes it).
    pub(super) fn noise_click(&mut self, spot: Spot) -> bool {
        let live = self.devices.get(&self.card_noise.key).is_some_and(|t| t.status.connected && !t.status.asleep);
        match spot {
            Spot::Segment(i) if live => {
                if let Some(wanted) = self.card_noise.click(i) {
                    self.noise_start(Some(wanted), now_us());
                } else if self.card_noise.waits() {
                    // Too early: after the answer on its way, or after the first reading, now.
                    let wanted = self.card_noise.mode_of(i);
                    self.card_noise.queue(wanted);
                    if !self.noise_start(None, 0) {
                        self.repaint_card();
                        self.noise_animate();
                    }
                }
            }
            Spot::Refresh if live => {
                self.noise_start(None, 0);
            }
            _ => {}
        }
        true
    }

    /// The card closed: the control forgets its pair, answers on their way are dropped.
    pub(super) fn noise_close(&mut self) {
        if !self.main.0.is_null() {
            unsafe {
                let _ = KillTimer(Some(self.main), TIMER_NOISE);
            }
        }
        self.card_noise.close();
        self.noise_tip_hide();
    }

    // ---- the tooltip ---------------------------------------------------------------------------

    /// Shows the tooltip of the spot under the mouse (or hides it).
    pub(super) fn noise_tip_refresh(&mut self) {
        let text = self.card_noise.hover.and_then(|spot| tip_text(spot, self.card_noise.error));
        let Some(content) = self.card_anim.content.clone() else { return self.noise_tip_hide() };
        let (Some(text), Some(hits), Some(spot)) = (text, content.noise, self.card_noise.hover) else { return self.noise_tip_hide() };
        if self.card.0.is_null() || self.fonts.is_none() {
            return;
        }
        let anchor = match spot {
            Spot::Segment(i) => hits.segments[i],
            Spot::Refresh => hits.refresh.unwrap_or_default(),
            Spot::Message => hits.message.unwrap_or_default(),
        };
        let Some(d) = self.devices.get(&content.key).map(|t| t.status.clone()) else { return };
        let look = self.card_look(&d);
        let s = self.card_anim.scale;
        let (w, h, px) = render_tip(&text, &look, self.fonts.as_ref().unwrap(), s);
        unsafe {
            let mut rc = RECT::default();
            if GetWindowRect(self.card, &mut rc).is_err() {
                return;
            }
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(self.card, MONITOR_DEFAULTTONEAREST), &mut mi);
            let on_screen = RECT { left: rc.left + anchor[0], top: rc.top + anchor[1], right: rc.left + anchor[2], bottom: rc.top + anchor[3] };
            let pos = tip_place(on_screen, w, h, mi.rcWork, s);
            if self.noise_tip.0.is_null() {
                self.noise_tip = create_noise_tip(self.main);
            }
            if self.noise_tip.0.is_null() {
                return;
            }
            let surface = match self.noise_tip_surface.take() {
                Some(sf) if sf.w >= w && sf.h >= h => Some(sf),
                _ => Surface::new(w, h),
            };
            let Some(mut surface) = surface else { return };
            let stride = surface.w as usize;
            let dst = surface.pixels();
            for y in 0..h as usize {
                dst[y * stride..y * stride + w as usize].copy_from_slice(&px[y * w as usize..(y + 1) * w as usize]);
            }
            surface.present(self.noise_tip, pos, SIZE { cx: w, cy: h }, 255);
            let _ = SetWindowPos(self.noise_tip, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            self.noise_tip_surface = Some(surface);
        }
    }

    pub(super) fn noise_tip_hide(&mut self) {
        if !self.noise_tip.0.is_null() {
            unsafe {
                let _ = ShowWindow(self.noise_tip, SW_HIDE);
            }
        }
        self.noise_tip_surface = None;
    }
}

/// The tooltip's window: layered and transparent to the mouse, so it never takes a click.
fn create_noise_tip(owner: HWND) -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            CARD_CLASS,
            w!(""),
            WS_POPUP,
            0,
            0,
            1,
            1,
            Some(owner),
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use batteryhub::cardfx::premul;
    use batteryhub::gui::Theme;
    use std::time::Duration;

    const KEY: &str = "bt:test-ult";
    pub(in super::super) const CAPS: batteryhub::drivers::sony_mdr::noise::Caps =
        batteryhub::drivers::sony_mdr::noise::Caps { version: batteryhub::drivers::sony_mdr::Version::V2, kind: 0x17, write: true };

    pub(in super::super) fn theme(name: &str) -> Theme {
        let p = batteryhub::palettes::find(name, true).or_else(|| batteryhub::palettes::find(name, false)).expect("a theme");
        Theme::of(p)
    }

    pub(in super::super) fn ult(percent: i32) -> DeviceStatus {
        DeviceStatus {
            key: KEY.into(),
            name: "ULT WEAR".into(),
            kind: DeviceKind::Headset,
            percent,
            connected: true,
            via: "Bluetooth".into(),
            noise: Some(CAPS),
            ..Default::default()
        }
    }

    fn app(t: Theme, scale: f32) -> App {
        let mut a = App { card_theme: Some(t), test_scale: Some(scale), ..Default::default() };
        a.ensure_fonts();
        a.devices.insert(KEY.into(), Tracked { status: ult(84), seen: Instant::now(), reported: "ULT WEAR".into() });
        a
    }

    /// The card's control with a confirmed `mode` (as after a reading).
    pub(in super::super) fn confirmed(a: &mut App, key: &str, mode: Mode) {
        let now = a.noise_clock.unwrap_or_else(Instant::now);
        a.card_noise.open(key);
        let (ticket, _, _) = a.card_noise.request(None, now).unwrap();
        let told = a.card_noise.told(mode);
        a.card_noise.finish(ticket, key, Ok(told), now, false);
        a.card_noise.glide = None;
    }

    fn render(a: &mut App, d: &DeviceStatus) -> cards::Rendered {
        a.render_card(d, batteryhub::history::now_secs(), Some("measured 3 min ago"))
    }

    fn at(r: &cards::Rendered, x: i32, y: i32) -> u32 {
        r.px[(y * r.w + x) as usize]
    }

    #[test]
    fn ambient_only_uses_the_whole_capsule() {
        for s in [1.0, 1.25, 1.5] {
            let mut a = app(theme("Apricot"), s);
            confirmed(&mut a, KEY, Mode::Off);
            let d = DeviceStatus { noise: Some(batteryhub::drivers::sony_mdr::noise::Caps { kind: 0x22, ..CAPS }), ..ult(80) };
            let r = render(&mut a, &d);
            let [left, right, hidden] = r.noise_hits.unwrap().segments;
            assert_eq!(hidden, [0; 4]);
            assert!((left[2] - left[0]).abs_diff(right[2] - right[0]) <= 1);
            let content = CardContent {
                sig: 0,
                key: KEY.into(),
                w: r.w,
                h: r.h,
                px: Vec::new(),
                half: Default::default(),
                dpi_hits: Vec::new(),
                chart: r.chart,
                noise: r.noise_hits,
            };
            for (i, h) in [left, right].iter().enumerate() {
                for x in [h[0], h[2] - 1] {
                    assert_eq!(App::noise_spot(&content, x, h[1] + 1), Some(Spot::Segment(i)));
                }
            }
        }
    }

    #[test]
    fn segments_are_equal_inside_the_capsule_and_are_what_is_drawn_and_clicked() {
        for s in [1.0, 1.25, 1.5] {
            let px = |v: f32| (v * s).round() as i32;
            let segs = segments(16, 340, 100, s, false);
            assert_eq!(segs[0][0], 16 + px(INSET));
            assert_eq!(segs[2][2], 340 - px(INSET));
            for pair in segs.windows(2) {
                assert_eq!(pair[1][0] - pair[0][2], px(GAP));
                assert!((pair[1][2] - pair[1][0]).abs_diff(pair[0][2] - pair[0][0]) <= 1);
            }
            assert!(segs.iter().all(|r| r[1] == 100 + px(INSET) && r[3] == 100 + px(PILL_H) - px(INSET)));

            let t = theme("Onyx");
            let mut a = app(t, s);
            confirmed(&mut a, KEY, Mode::Cancel);
            let r = render(&mut a, &ult(84));
            let slot = r.noise.expect("the ULT WEAR card has the control");
            let hits = r.noise_hits.unwrap();
            assert_eq!(hits.segments, segments(slot.x0, slot.x1, slot.y + px(HEAD) + px(HEAD_GAP), s, false));
            // The confirmed mode's segment is the accent, the others the capsule's colour.
            let probe = |h: [i32; 4]| at(&r, h[0] + px(3.0), (h[1] + h[3]) / 2);
            assert_eq!(probe(hits.segments[2]), premul(t.accent, 255));
            assert_eq!(probe(hits.segments[0]), premul(t.deep, 255));
            assert_eq!(probe(hits.segments[1]), premul(t.deep, 255));
            // The centres and edges of each segment find it, the gaps between them nothing.
            let content = CardContent {
                sig: 0,
                key: KEY.into(),
                w: r.w,
                h: r.h,
                px: Vec::new(),
                half: Default::default(),
                dpi_hits: Vec::new(),
                chart: r.chart,
                noise: r.noise_hits,
            };
            for (i, h) in hits.segments.iter().enumerate() {
                for x in [h[0], (h[0] + h[2]) / 2, h[2] - 1] {
                    assert_eq!(App::noise_spot(&content, x, (h[1] + h[3]) / 2), Some(Spot::Segment(i)));
                }
            }
            assert_eq!(App::noise_spot(&content, hits.segments[0][2], (hits.segments[0][1] + hits.segments[0][3]) / 2), None);
            // Not mixed up with the DPI chips.
            assert!(r.dpi_hits.is_empty());
        }
    }

    #[test]
    fn what_a_pair_can_do_decides_not_its_name() {
        use batteryhub::drivers::sony_mdr::noise::Caps;
        let mut a = app(theme("Onyx"), 1.0);
        for name in ["Мої навушники", "WH-1000XM5", "A model of next year"] {
            let d = DeviceStatus { name: name.into(), ..ult(84) };
            assert!(a.noise_shown(&d) && render(&mut a, &d).noise.is_some(), "{name}");
        }
        // Not told yet, no proven noise control, other connections, other kinds: none.
        let with = render(&mut a, &ult(84));
        for d in [
            DeviceStatus { noise: None, ..ult(84) },
            DeviceStatus { noise: Some(Caps { kind: 0, write: false, ..CAPS }), ..ult(84) },
            DeviceStatus { noise: Some(Caps { kind: 0x22, write: false, ..CAPS }), ..ult(84) },
            DeviceStatus { key: "usb:ult".into(), ..ult(84) },
            DeviceStatus { key: "test:mouse".into(), kind: DeviceKind::Mouse, ..ult(84) },
        ] {
            assert!(!a.noise_shown(&d), "{d:?}");
            let other = render(&mut a, &d);
            assert!(other.noise.is_none());
            // And no empty room where it would be.
            if d.key == KEY {
                assert_eq!(with.h - other.h, (BLOCK + AFTER).round() as i32);
            }
        }
    }

    #[test]
    fn the_mode_is_read_once_and_only_a_click_writes_it() {
        let mut a = app(theme("Onyx"), 1.0);
        a.card_noise.open(KEY);
        assert!(a.card_noise.read_due);
        assert!(a.noise_start(None, 0));
        // One reading at a time.
        assert!(!a.noise_start(None, 0));
        assert_eq!(a.card_noise.sent, vec![(KEY.to_string(), None)]);
        let ticket = a.card_noise.pending.unwrap().0;
        // Pointing at the segments before the answer: nothing is sent.
        for i in 0..3 {
            a.set_noise_hover(Some(Spot::Segment(i)));
        }
        assert_eq!(a.card_noise.sent.len(), 1);
        let told = a.card_noise.told(Mode::Cancel);
        a.on_noise_done(ticket, KEY, Ok(told));
        assert_eq!(a.card_noise.current, Some(Mode::Cancel));
        assert!(!a.card_noise.read_due);
        // The active segment again: nothing.
        a.noise_click(Spot::Segment(2));
        assert_eq!(a.card_noise.sent.len(), 1);
        // Ambient sound without known settings: the dashboard's default.
        a.noise_click(Spot::Segment(1));
        assert_eq!(a.card_noise.sent[1], (KEY.to_string(), Some(Mode::Ambient { level: 20, voice: false })));
        // While it is on its way, no second write: the click waits for the answer.
        a.noise_click(Spot::Segment(0));
        assert_eq!(a.card_noise.sent.len(), 2);
        let ticket = a.card_noise.pending.unwrap().0;
        let told = a.card_noise.told(Mode::Ambient { level: 7, voice: true });
        a.on_noise_done(ticket, KEY, Ok(told));
        assert_eq!(a.card_noise.sent[2], (KEY.to_string(), Some(Mode::Off)));
        let ticket = a.card_noise.pending.unwrap().0;
        let told = a.card_noise.told(Mode::Off);
        a.on_noise_done(ticket, KEY, Ok(told));
        // Back to ambient sound: this pair's last level and voice setting.
        a.noise_click(Spot::Segment(1));
        assert_eq!(a.card_noise.sent[3], (KEY.to_string(), Some(Mode::Ambient { level: 7, voice: true })));
    }

    #[test]
    fn a_card_opened_again_shows_the_last_mode_at_once_and_checks_it() {
        let mut a = app(theme("Onyx"), 1.0);
        a.card_noise.open(KEY);
        assert!(a.noise_view(&ult(84)).pill.is_none()); // never read: "Loading..."
        a.noise_start(None, 0);
        let ticket = a.card_noise.pending.unwrap().0;
        let told = a.card_noise.told(Mode::Cancel);
        a.on_noise_done(ticket, KEY, Ok(told));
        a.noise_close();
        a.card_noise.open(KEY);
        let shown = |a: &App| a.noise_view(&ult(84)).pill.map(|p| p.0);
        assert_eq!(shown(&a), Some(2.0));
        // It may be out of date (the earcup button): a click on it is not dropped, it waits.
        a.noise_click(Spot::Segment(2));
        assert_eq!(a.card_noise.sent[1..], [(KEY.to_string(), None)]);
        assert_eq!(shown(&a), Some(2.0));
        let ticket = a.card_noise.pending.unwrap().0;
        let told = a.card_noise.told(Mode::Off);
        a.on_noise_done(ticket, KEY, Ok(told));
        assert_eq!(a.card_noise.current, Some(Mode::Off));
        assert_eq!(a.card_noise.sent[2], (KEY.to_string(), Some(Mode::Cancel)));
        // Another pair knows nothing of it.
        a.noise_close();
        a.card_noise.open("bt:another");
        assert!(a.card_noise.current.is_none());
    }

    #[test]
    fn an_early_click_waits_for_the_reading_and_the_last_one_counts() {
        let off = (KEY.to_string(), Some(Mode::Off));
        let mut a = app(theme("Onyx"), 1.0);
        a.card_noise.open(KEY);
        // Before the delay of the first reading has passed: the reading starts at once.
        a.noise_click(Spot::Segment(1));
        assert_eq!(a.card_noise.sent, vec![(KEY.to_string(), None)]);
        a.noise_click(Spot::Segment(0));
        assert_eq!(a.noise_view(&ult(84)).waiting.map(|w| w.0), Some(0));
        let ticket = a.card_noise.pending.unwrap().0;
        let told = a.card_noise.told(Mode::Cancel);
        a.on_noise_done(ticket, KEY, Ok(told));
        assert_eq!(a.card_noise.sent[1..], [off.clone()]);
        let ticket = a.card_noise.pending.unwrap().0;
        let told = a.card_noise.told(Mode::Off);
        a.on_noise_done(ticket, KEY, Ok(told));
        assert!(a.card_noise.pending.is_none() && a.card_noise.queued.is_none());
        assert_eq!(a.card_noise.sent.len(), 2);
        // A failure or a closed card forgets the click: nothing is written later.
        for close in [false, true] {
            a.card_noise.open(KEY);
            a.noise_click(Spot::Segment(2));
            let (ticket, sent) = (a.card_noise.pending.unwrap().0, a.card_noise.sent.len());
            if close {
                a.noise_close();
                let told = a.card_noise.told(Mode::Off);
                a.on_noise_done(ticket, KEY, Ok(told));
            } else {
                a.on_noise_done(ticket, KEY, Err(Error::Unavailable));
            }
            assert_eq!(a.card_noise.sent.len(), sent);
            assert!(a.card_noise.queued.is_none());
        }
    }

    #[test]
    fn unconfirmed_card_request_keeps_the_last_mode_and_requires_refresh() {
        let mut a = app(theme("Onyx"), 1.0);
        confirmed(&mut a, KEY, Mode::Cancel);
        a.noise_click(Spot::Segment(0));
        let (ticket, wanted) = a.card_noise.pending.unwrap();
        assert_eq!(wanted, Some(Mode::Off));
        let reply = Reply { result: Err(Error::Unconfirmed), caps: Some(CAPS) };
        a.on_noise_answer(Answer { key: KEY.into(), reply, to: For::Card(ticket) });
        assert_eq!(a.card_noise.current, Some(Mode::Cancel));
        assert_eq!(a.card_noise.error, Some(Error::Unconfirmed));
        assert!(a.card_noise.failed && a.card_noise.pending.is_none());
        let sent = a.card_noise.sent.len();
        a.noise_click(Spot::Segment(1));
        assert_eq!(a.card_noise.sent.len(), sent);
    }

    #[test]
    fn a_change_made_elsewhere_glides_in_and_failures_keep_the_pill() {
        let now = Instant::now();
        let mut n = Noise::default();
        n.open(KEY);
        let (ticket, ..) = n.request(None, now).unwrap();
        let told = n.told(Mode::Cancel);
        assert!(n.finish(ticket, KEY, Ok(told), now, true));
        // The button, or the headphones tab.
        n.glide = None;
        let off = n.told(Mode::Off);
        assert!(n.observe(KEY, &off, now, true));
        assert!(n.glide.is_some_and(|g| (g.from, g.to) == (Some(2.0), 0)));
        assert!(!n.observe(KEY, &off, now, true));
        // No answer: the pill stays on the confirmed mode, the clicked segment fades out.
        let (ticket, ..) = n.request(Some(Mode::Cancel), now).unwrap();
        n.glide = None;
        assert!(n.finish(ticket, KEY, Err(Error::Unavailable), now, true));
        assert!(n.glide.is_none() && n.fade.is_some_and(|f| f.0 == 2));
        let view = n.view(true, false, now, true);
        assert_eq!((view.pill.map(|p| p.0), view.failed, view.error), (Some(0.0), true, Some(Error::Unavailable)));
    }

    #[test]
    fn answers_reach_the_card_whoever_asked() {
        let mut a = app(theme("Onyx"), 1.0);
        confirmed(&mut a, KEY, Mode::Cancel);
        let reply = |mode| Reply { result: Ok(Reading { mode, ambient: None, confirmed: true }), caps: Some(CAPS) };
        // A dashboard (of a window that is gone) changed it, then the button did.
        a.on_noise_answer(Answer { key: KEY.into(), reply: reply(Mode::Off), to: For::Dashboard(0, 5) });
        assert_eq!(a.card_noise.current, Some(Mode::Off));
        a.on_noise_answer(Answer { key: KEY.into(), reply: reply(Mode::Cancel), to: For::Nobody });
        assert_eq!(a.card_noise.current, Some(Mode::Cancel));
        // Another pair's answer changes nothing here; a dashboard's failure neither.
        a.on_noise_answer(Answer { key: "bt:another".into(), reply: reply(Mode::Off), to: For::Nobody });
        a.on_noise_answer(Answer { key: KEY.into(), reply: Reply { result: Err(Error::Unavailable), caps: None }, to: For::Dashboard(0, 6) });
        assert_eq!((a.card_noise.current, a.card_noise.error), (Some(Mode::Cancel), None));
        // New firmware took the noise control away: the card drops the switch.
        let gone = batteryhub::drivers::sony_mdr::noise::Caps { kind: 0, write: false, ..CAPS };
        a.on_noise_answer(Answer { key: KEY.into(), reply: Reply { result: Err(Error::Unsupported), caps: Some(gone) }, to: For::Nobody });
        let status = a.devices[KEY].status.clone();
        assert!(!a.noise_shown(&status));
    }

    #[test]
    fn a_dashboard_may_only_ask_for_the_pair_it_shows() {
        let a = app(theme("Onyx"), 1.0);
        let request = |key| Request { ticket: 1, wanted: Some(Mode::Off), at_us: 1, key };
        // A null window shows no device; an unknown pair is refused before that.
        assert!(!a.noise_for_dashboard(HWND::default(), request(KEY)));
        assert!(!a.noise_for_dashboard(HWND::default(), request("bt:another")));
    }

    #[test]
    fn asleep_or_gone_headphones_get_no_session() {
        let mut a = app(theme("Onyx"), 1.0);
        for d in [DeviceStatus { asleep: true, ..ult(84) }, DeviceStatus { connected: false, ..ult(84) }] {
            a.devices.get_mut(KEY).unwrap().status = d.clone();
            a.card_noise = Noise::default();
            a.noise_sync(&d, true);
            a.noise_read_due();
            for i in 0..3 {
                a.noise_click(Spot::Segment(i));
            }
            a.noise_click(Spot::Refresh);
            assert!(a.card_noise.sent.is_empty());
            let v = a.noise_view(&d);
            assert!(!v.live && !v.ready && v.pill.is_none());
            let r = render(&mut a, &d);
            assert!(r.noise.is_some());
        }
        // A confirmed mode is forgotten when the headphones fall asleep.
        let d = ult(84);
        a.devices.get_mut(KEY).unwrap().status = d.clone();
        confirmed(&mut a, KEY, Mode::Cancel);
        let asleep = DeviceStatus { asleep: true, ..d };
        a.noise_sync(&asleep, false);
        assert!(a.card_noise.current.is_none() && a.card_noise.read_due);
    }

    #[test]
    fn the_block_keeps_its_size_in_every_state() {
        let t = theme("Apricot");
        for s in [1.0, 1.25, 1.5] {
            let mut a = app(t, s);
            let mut sizes = Vec::new();
            let mut hits = Vec::new();
            let mut add = |a: &mut App| {
                let r = render(a, &ult(84));
                sizes.push((r.w, r.h));
                hits.push(r.noise_hits.unwrap().segments);
            };
            a.card_noise.open(KEY);
            add(&mut a); // nothing read yet
            a.noise_start(None, 0);
            add(&mut a); // reading
            for mode in [Mode::Cancel, Mode::Ambient { level: 20, voice: false }, Mode::Off] {
                confirmed(&mut a, KEY, mode);
                add(&mut a);
            }
            a.card_noise.request(Some(Mode::Cancel), Instant::now());
            add(&mut a); // waiting for the change
            let ticket = a.card_noise.pending.unwrap().0;
            a.card_noise.finish(ticket, KEY, Err(Error::Unavailable), Instant::now(), false);
            a.card_noise.hover = Some(Spot::Refresh);
            add(&mut a); // error with Refresh
            assert!(sizes.windows(2).all(|p| p[0] == p[1]), "{s}: {sizes:?}");
            assert!(hits.windows(2).all(|p| p[0] == p[1]), "{s}");
        }
    }

    #[test]
    fn the_pill_glides_and_the_icons_move_only_with_animations() {
        let t = theme("Onyx");
        let mut a = app(t, 1.0);
        let t0 = Instant::now();
        a.noise_clock = Some(t0);
        confirmed(&mut a, KEY, Mode::Cancel);
        let still = |a: &mut App, mode: Mode| {
            confirmed(a, KEY, mode);
            render(a, &ult(84)).px
        };
        let ambient = Mode::Ambient { level: 20, voice: false };
        let end = still(&mut a, ambient);
        for motion in [true, false] {
            confirmed(&mut a, KEY, Mode::Cancel);
            a.card_motion = motion;
            a.noise_clock = Some(t0);
            let (ticket, ..) = a.card_noise.request(Some(ambient), t0).unwrap();
            let told = a.card_noise.told(ambient);
            assert!(a.card_noise.finish(ticket, KEY, Ok(told), t0, motion));
            let frame = |a: &mut App, ms: u64| {
                a.noise_clock = Some(t0 + Duration::from_millis(ms));
                (render(a, &ult(84)).px, a.noise_view(&ult(84)))
            };
            let (first, v0) = frame(&mut a, 0);
            let (mid, v1) = frame(&mut a, 90);
            let (last, v2) = frame(&mut a, 600);
            assert_eq!(last, end, "motion={motion}: the move ends on the still picture");
            if motion {
                assert_eq!(v0.pill.unwrap().0, 2.0);
                let p = v1.pill.unwrap().0;
                assert!(p > 1.0 && p < 2.0, "{p}");
                assert!(v1.icon.is_some() && v2.icon.is_none());
                assert!(first != mid && mid != last && first != last);
                assert!(a.card_noise.moving(t0 + Duration::from_millis(90), true));
                assert!(!a.card_noise.moving(t0 + Duration::from_millis(600), true));
            } else {
                assert_eq!(first, end, "without animations the new mode shows at once");
                assert!(v0.icon.is_none() && v0.pill.unwrap() == (1.0, 1.0));
                assert!(!a.card_noise.moving(t0, false));
            }
        }
        // Each icon's move: first, middle and last frame differ, and the last one is the icon at rest.
        for i in 0..3 {
            let draw = |ms: Option<f32>| {
                let mut cv = Canvas { w: 30, h: 30, px: vec![0; 900] };
                draw_icon(&mut cv, i, 15.0, 15.0, 20.0, rgb(255, 255, 255), ms);
                cv.px
            };
            let (a0, a1, a2, rest) = (draw(Some(0.0)), draw(Some(120.0)), draw(Some(ICON_MS)), draw(None));
            assert!(a0 != a1 && a1 != a2, "icon {i}");
            assert_eq!(a2, rest, "icon {i}");
        }
    }

    #[test]
    fn the_waiting_segment_breathes_and_the_pill_stays_on_the_confirmed_mode() {
        let mut a = app(theme("Onyx"), 1.0);
        let t0 = Instant::now();
        confirmed(&mut a, KEY, Mode::Cancel);
        a.card_noise.request(Some(Mode::Off), t0);
        let v = a.card_noise.view(true, false, t0, true);
        assert_eq!(v.pill.map(|p| p.0), Some(2.0));
        assert_eq!(v.current, Some(2));
        // Clicks are taken meanwhile (they wait for their turn), so the segments light up.
        assert!(v.ready);
        let a0 = v.waiting.unwrap();
        let a1 = a.card_noise.view(true, false, t0 + Duration::from_millis(600), true).waiting.unwrap();
        assert_eq!((a0.0, a1.0), (0, 0));
        assert!(a1.1 > a0.1);
        assert!(a.card_noise.moving(t0, true) && !a.card_noise.moving(t0, false));
        assert_eq!(a.card_noise.view(true, false, t0, false).waiting.unwrap().1, 0.28);
    }

    #[test]
    fn tooltips_name_every_segment_and_stay_off_the_control() {
        let t = theme("Onyx");
        let a = app(t, 1.0);
        let look = cards::CardLook::new(t, false, false);
        let f = a.fonts.as_ref().unwrap();
        for i in 0..3 {
            assert_eq!(tip_text(Spot::Segment(i), None), Some(name(i)));
        }
        assert!(tip_text(Spot::Refresh, None).is_none());
        assert_eq!(tip_text(Spot::Refresh, Some(Error::Unavailable)), Some(tr("No response. Close Sony Sound Connect and refresh.")));
        let (w, h, px) = render_tip(&name(2), &look, f, 1.0);
        assert!(w > 40 && h == 24 && px.len() == (w * h) as usize);
        // Under the segment; above it at the bottom of the screen; inside the screen.
        let work = RECT { left: 0, top: 0, right: 1000, bottom: 700 };
        let seg = RECT { left: 100, top: 300, right: 190, bottom: 330 };
        let p = tip_place(seg, w, h, work, 1.0);
        assert!(p.y >= seg.bottom && (p.x + w / 2 - 145).abs() <= 1);
        let low = RECT { top: 680, bottom: 698, ..seg };
        let q = tip_place(low, w, h, work, 1.0);
        assert!(q.y + h <= low.top);
        let edge = RECT { left: 0, right: 20, ..seg };
        assert_eq!(tip_place(edge, w, h, work, 1.0).x, 0);
    }

    #[test]
    fn texts_fit_in_every_language() {
        for entry in std::fs::read_dir("lang").unwrap() {
            let path = entry.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            let words: HashMap<&str, &str> = text.lines().filter_map(|l| l.split_once(" = ")).collect();
            let word = |k: &'static str| words.get(k).copied().unwrap_or(k);
            for s in [1.0, 1.25, 1.5] {
                let f = Fonts::new(s, TEXT_SIZE_DEFAULT, false);
                let px = |v: f32| (v * s).round() as i32;
                let inner = px(324.0) - 2 * px(16.0);
                let widest = ["Off", "Ambient sound", "Noise cancelling", "Loading...", "Asleep", "Disconnected"]
                    .map(|k| line(word(k), f.card_small_b, false).m.w)
                    .into_iter()
                    .max()
                    .unwrap();
                // The state is never cut; the title next to it, at worst, gets "…".
                assert!(widest <= inner * 3 / 5, "{path:?} {s}");
                let title = line(word("Noise control"), f.card_small, false).m.w;
                if path.ends_with("uk.txt") || path.ends_with("en.txt") {
                    assert!(title + px(10.0) + widest <= inner, "{path:?} {s}");
                }
            }
        }
    }

    #[test]
    fn keyframes_follow_the_mockup() {
        assert!((css_ease(0.0)).abs() < 1e-4 && (css_ease(1.0) - 1.0).abs() < 1e-4);
        assert!(css_ease(0.3) > 0.6, "fast start, slow end");
        let [s, o] = keyframes(0.0, 65.0, 320.0, &[(0.0, [0.6, 0.0]), (0.65, [1.16, 1.0]), (1.0, [1.0, 1.0])]);
        assert!((s - 0.6).abs() < 1e-4 && o.abs() < 1e-4); // held before its delay
        let [s, _] = keyframes(65.0 + 208.0, 65.0, 320.0, &[(0.0, [0.6, 0.0]), (0.65, [1.16, 1.0]), (1.0, [1.0, 1.0])]);
        assert!((s - 1.16).abs() < 1e-3);
        assert_eq!(keyframes(1000.0, 0.0, 300.0, &[(0.0, [3.0]), (1.0, [1.0])]), [1.0]);
        assert_eq!(index(Mode::Ambient { level: 3, voice: true }), 1);
    }
}
