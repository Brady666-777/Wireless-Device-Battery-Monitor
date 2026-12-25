//! The widgets' drawing: the row on the taskbar, the card off it and the full screen: functions of
//! what plays, the look the user chose, how big it is to be and the colours.
use crate::draw::{Mask, copy_of, filled, line_mask, make_font, mask};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows::Win32::Graphics::Gdi::HFONT;

/// Seconds since the first frame: what the animations run on.
fn clock_secs() -> f32 {
    static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_secs_f32()
}

struct Canvas {
    px: Vec<u32>,
    w: i32,
    h: i32,
    /// Everything is drawn this far down (the full screen rising into place).
    down: i32,
    /// Everything is drawn this far right: the room for the grip left of the card.
    left: i32,
    /// `text_moving` draws only from here to there (x).
    seen: (i32, i32),
}

/// `a` turning into `b`, `t` 0 to 1.
fn mixed(a: u32, b: u32, t: f32) -> u32 {
    (0..3).fold(0, |v, i| {
        let ch = |c: u32| ((c >> (8 * i)) & 0xFF) as f32;
        v | ((ch(a) + (ch(b) - ch(a)) * t).round() as u32) << (8 * i)
    })
}

impl Canvas {
    /// The track's progress round the cover, from 12 o'clock clockwise: the part that has played
    /// bold and bright with a light that runs along it, its end a glowing dot; the rest a thin
    /// faint line. `beat`: seconds the animation has run, none while paused.
    #[allow(clippy::too_many_arguments)]
    fn progress(&mut self, cx: f32, cy: f32, r: f32, thick: f32, share: f32, rgb: u32, track: u32, beat: Option<f32>) {
        let line = r - thick / 2.0;
        let out = (r + thick * 2.5).ceil() as i32;
        let (sin, cos) = (share * std::f32::consts::TAU).sin_cos();
        let tip = (cx + line * sin, cy - line * cos);
        let pulse = beat.map_or(0.0, |t| 0.5 + 0.5 * (t * 3.0).sin());
        // Round the played part in 2.6 s, then a short rest.
        let shine = beat.map(|t| (t / 2.6).fract() * 1.3 * share.max(0.08) - 0.05);
        let inner = (line - thick * 2.5).max(0.0).powi(2);
        for y in cy as i32 - out..=cy as i32 + out {
            for x in cx as i32 - out..=cx as i32 + out {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                // Inside the ring there is nothing to draw.
                if dx * dx + dy * dy < inner {
                    continue;
                }
                let off = (dx.hypot(dy) - line).abs();
                if off < thick + 1.0 {
                    let turn = (dx.atan2(-dy) / std::f32::consts::TAU).rem_euclid(1.0);
                    if turn < share {
                        let near = shine.map_or(0.0, |at| (1.0 - (turn - at).abs() / 0.07).max(0.0));
                        self.blend(x, y, mixed(rgb, track, near * 0.8), (thick * (0.5 + 0.2 * near) + 0.5 - off).clamp(0.0, 1.0));
                    } else {
                        self.blend(x, y, track, (thick * 0.28 + 0.5 - off).clamp(0.0, 1.0) * 0.2);
                    }
                }
                let d = (x as f32 + 0.5 - tip.0).hypot(y as f32 + 0.5 - tip.1);
                let glow = (1.0 - d / (thick * (1.7 + 0.6 * pulse))).clamp(0.0, 1.0);
                self.blend(x, y, rgb, glow * glow * (0.35 + 0.35 * pulse));
                self.blend(x, y, track, (thick * 0.85 + 0.5 - d).clamp(0.0, 1.0));
            }
        }
    }

    #[inline]
    fn blend(&mut self, x: i32, y: i32, rgb: u32, alpha: f32) {
        let (x, y) = (x + self.left, y + self.down);
        if x < 0 || y < 0 || x >= self.w || y >= self.h || alpha <= 0.0 {
            return;
        }
        let p = &mut self.px[(y * self.w + x) as usize];
        let a = alpha.min(1.0);
        let mut v = 0u32;
        for i in 0..4 {
            let src = if i == 3 { 255.0 } else { ((rgb >> (8 * i)) & 0xFF) as f32 };
            let dst = ((*p >> (8 * i)) & 0xFF) as f32;
            v |= ((src * a + dst * (1.0 - a)).round() as u32) << (8 * i);
        }
        *p = v;
    }

    /// A rounded rectangle; `color` gives the colour of each pixel in it.
    fn round(&mut self, x: i32, y: i32, w: i32, h: i32, r: f32, alpha: f32, color: impl Fn(i32, i32) -> u32) {
        let r = r.min(w as f32 / 2.0).min(h as f32 / 2.0);
        for yy in 0..h {
            for xx in 0..w {
                let (fx, fy) = (xx as f32 + 0.5, yy as f32 + 0.5);
                let dx = (r - fx).max(fx - (w as f32 - r)).max(0.0);
                let dy = (r - fy).max(fy - (h as f32 - r)).max(0.0);
                let cover = (r - dx.hypot(dy) + 0.5).clamp(0.0, 1.0);
                self.blend(x + xx, y + yy, color(xx, yy), cover * alpha);
            }
        }
    }

    /// The part of `m` from `off` px on, `width` px of it, at `x`; its edges fade where the line
    /// goes on past them. Only up to `until` px of `m`, the last `soft` px fading out.
    #[allow(clippy::too_many_arguments)]
    fn text_window(&mut self, m: &Mask, x: i32, y: i32, rgb: u32, alpha: f32, off: i32, width: i32, until: i32, soft: i32) {
        let fade = 14.min(width / 6).max(1);
        let stop = m.w.min(off + width).min(until.saturating_add(soft.max(1)));
        for yy in 0..m.h {
            for xx in off.max(0)..stop {
                let mut a = m.a[(yy * m.w + xx) as usize] as f32 / 255.0 * alpha;
                if soft > 0 {
                    a *= ((until + soft - xx) as f32 / soft as f32).clamp(0.0, 1.0);
                }
                let (from_left, from_right) = (xx - off, off + width - xx);
                if off > 0 {
                    a *= (from_left as f32 / fade as f32).min(1.0);
                }
                if m.w > off + width {
                    a *= (from_right as f32 / fade as f32).min(1.0);
                }
                self.blend(x + xx - off, y + yy, rgb, a);
            }
        }
    }

    /// The line `m` at `scale`, its top at `y` (between two pixels while it moves), `off` px of it
    /// slid out on the left of a room `width` wide: `lit` up to `until` px of the line, `dim` after.
    #[allow(clippy::too_many_arguments)]
    fn text_moving(&mut self, m: &Mask, x: f32, y: f32, scale: f32, rgb: u32, (dim, lit): (f32, f32), until: f32, off: f32, width: f32) {
        let row = |y: i32| if y < 0 || y >= m.h { &[][..] } else { &m.a[(y * m.w) as usize..((y + 1) * m.w) as usize] };
        // The two pixels from `x` on; before the first and after the last there is nothing.
        let two = |row: &[u8], x: i32| (usize::try_from(x).ok().and_then(|x| row.get(x)).copied().unwrap_or(0), usize::try_from(x + 1).ok().and_then(|x| row.get(x)).copied().unwrap_or(0));
        let (soft, edge, all) = (m.h as f32 * 0.4, 14.0f32.min(width / 6.0), m.w as f32 * scale);
        for yy in y.floor() as i32..(y + m.h as f32 * scale).ceil() as i32 {
            let v = (yy as f32 + 0.5 - y) / scale - 0.5;
            let (y0, fy) = (v.floor() as i32, v - v.floor());
            let (above, below) = (row(y0), row(y0 + 1));
            for xx in (x.floor() as i32).max(self.seen.0)..((x + width.min(all - off)).ceil() as i32).min(self.seen.1) {
                let in_room = xx as f32 + 0.5 - x;
                let u = (in_room + off) / scale - 0.5;
                let (x0, fx) = (u.floor() as i32, u - u.floor());
                let ((a, b), (c, d)) = (two(above, x0), two(below, x0));
                if a | b | c | d == 0 {
                    continue;
                }
                let cover = ((a as f32 * (1.0 - fx) + b as f32 * fx) * (1.0 - fy) + (c as f32 * (1.0 - fx) + d as f32 * fx) * fy) / 255.0;
                let sung = ((until + soft - u) / soft).clamp(0.0, 1.0);
                let mut a = cover * (dim + (lit - dim) * sung);
                if off > 0.0 {
                    a *= (in_room / edge).clamp(0.0, 1.0);
                }
                if all > off + width {
                    a *= ((width - in_room) / edge).clamp(0.0, 1.0);
                }
                self.blend(xx, yy, rgb, a);
            }
        }
    }

    /// A soft-edged disc, its middle and radius between two pixels if need be.
    fn disc(&mut self, cx: f32, cy: f32, r: f32, rgb: u32, alpha: f32) {
        for y in (cy - r - 1.0).floor() as i32..=(cy + r + 1.0).ceil() as i32 {
            for x in (cx - r - 1.0).floor() as i32..=(cx + r + 1.0).ceil() as i32 {
                let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy);
                self.blend(x, y, rgb, (r - d + 0.5).clamp(0.0, 1.0) * alpha);
            }
        }
    }

    fn text(&mut self, m: &Mask, x: i32, y: i32, rgb: u32, alpha: f32) {
        for yy in 0..m.h {
            for xx in 0..m.w {
                self.blend(x + xx, y + yy, rgb, m.a[(yy * m.w + xx) as usize] as f32 / 255.0 * alpha);
            }
        }
    }
}

thread_local! {
    /// Fonts by (px, weight, icon font); they live as long as the process.
    static FONTS: std::cell::RefCell<HashMap<(i32, i32, bool), isize>> = std::cell::RefCell::new(HashMap::new());
}

thread_local! {
    /// The full screen's big words are set in the display face of Segoe UI.
    static DISPLAY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn font(px: f32, weight: i32, icons: bool) -> HFONT {
    let display = !icons && DISPLAY.get();
    let key = (px.round() as i32, weight + if display { 10_000 } else { 0 }, icons);
    HFONT(FONTS.with(|f| {
        *f.borrow_mut().entry(key).or_insert_with(|| {
            let (face, other) = if icons {
                ("Segoe Fluent Icons", "Segoe MDL2 Assets")
            } else if display {
                ("Segoe UI Variable Display", "Segoe UI")
            } else {
                ("Segoe UI Variable Text", "Segoe UI")
            };
            make_font(key.0, weight, face, other, 0).0 as isize
        })
    }) as *mut _)
}

/// `text` in `font`, cut with an ellipsis to at most `max` px.
fn fitted(text: &str, f: HFONT, max: i32) -> Mask {
    let mut m = line_mask(text, f, false);
    let mut chars: Vec<char> = text.chars().take(120).collect();
    while m.w > max && chars.len() > 1 {
        let keep = (chars.len() as i32 * max / m.w.max(1)).clamp(1, chars.len() as i32 - 1);
        chars.truncate(keep as usize);
        m = line_mask(&format!("{}\u{2026}", chars.iter().collect::<String>().trim_end()), f, false);
    }
    m
}

/// Lines of an LRC text: "[mm:ss.xx] words" (a line may have several stamps).
pub fn parse_lrc(text: &str) -> Vec<(f64, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut rest = line.trim();
        let mut stamps = Vec::new();
        while let Some(r) = rest.strip_prefix('[') {
            let Some((tag, after)) = r.split_once(']') else { break };
            let at = tag.split_once(':').and_then(|(m, s)| Some(m.parse::<f64>().ok()? * 60.0 + s.parse::<f64>().ok()?));
            if let Some(at) = at {
                stamps.push(at);
            }
            rest = after;
        }
        out.extend(stamps.into_iter().map(|t| (t, rest.trim().to_owned())));
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

/// A pause in the words is a line without any (drawn as a note): before the first line, where the
/// song has one itself, and a while after a line that nothing follows soon.
pub fn with_breaks(lines: Vec<(f64, String)>) -> Vec<(f64, String)> {
    // One line for the whole song is the add-on's own word ("No lyrics found"), not a song with breaks.
    if lines.len() == 1 {
        return lines;
    }
    let mut out: Vec<(f64, String)> = Vec::new();
    if lines.first().is_some_and(|l| l.0 > 2.0) {
        out.push((0.0, String::new()));
    }
    for (i, l) in lines.iter().enumerate() {
        let room = lines.get(i + 1).map_or(f64::MAX, |next| next.0 - l.0);
        if l.1.is_empty() && (room < 2.0 || out.last().is_some_and(|o| o.1.is_empty())) {
            continue;
        }
        out.push(l.clone());
        if !l.1.is_empty() && room > 14.0 {
            out.push((l.0 + 7.0, String::new()));
        }
    }
    out
}

thread_local! {
    /// The last few lines of lyrics as pictures: drawn again at every frame of their animation.
    static LINES: std::cell::RefCell<Vec<(String, i32, i32, i32, std::rc::Rc<Mask>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn line_picture(text: &str, size: f32, max: i32) -> std::rc::Rc<Mask> {
    text_picture(text, size, 400, max)
}

/// `text` cut to `max` px, kept for the next frames.
fn text_picture(text: &str, size: f32, weight: i32, max: i32) -> std::rc::Rc<Mask> {
    LINES.with(|l| {
        let mut l = l.borrow_mut();
        let size_key = size as i32 + if DISPLAY.get() { 100_000 } else { 0 };
        if let Some(i) = l.iter().position(|e| e.0 == text && e.1 == size_key && e.2 == max && e.3 == weight) {
            // The least used goes first.
            let e = l.remove(i);
            let m = e.4.clone();
            l.push(e);
            return m;
        }
        let m = std::rc::Rc::new(fitted(text, font(size, weight, false), max));
        if l.len() >= 24 {
            l.remove(0);
        }
        l.push((text.to_owned(), size_key, max, weight, m.clone()));
        m
    })
}

/// The line of the song that is sung now, with how many seconds ago it began.
fn lyric_now(n: &Now) -> Option<(usize, f64)> {
    let lines = n.lyrics.as_ref()?;
    let run = if n.playing { n.read.map_or(0.0, |t| t.elapsed().as_secs_f64()) } else { 0.0 };
    let at = n.at + run;
    let i = lines.partition_point(|l| l.0 <= at).checked_sub(1)?;
    Some((i, at - lines[i].0))
}

/// The line sung now, in the artist's place, like karaoke: it rises in from below as the one
/// before it rises away, both fading; then a bright sweep runs over it from left to right while
/// it is sung (it is drawn dimmed first). While no line is sung the caller shows what it has in
/// the words' place, and it comes and goes the same way: returned are how far it is moved and how
/// much of it is seen. None: nothing of it.
#[allow(clippy::too_many_arguments)]
fn lyric(c: &mut Canvas, n: &Now, size: f32, max: i32, x: i32, y: i32, fg: u32, alpha: f32) -> Option<(i32, f32)> {
    let (Some((i, age)), Some(lines)) = (lyric_now(n), &n.lyrics) else { return Some((0, 1.0)) };
    let ease = |t: f64| (1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)) as f32;
    let before = i.checked_sub(1).filter(|_| age < 0.35).map(|b| &lines[b].1);
    // The line before, as its end was seen.
    let leave = |c: &mut Canvas, up: i32, k: f32| {
        if let Some(text) = before.filter(|t| !t.is_empty()) {
            let m = line_picture(text, size, WHOLE);
            c.text_window(&m, x, y + up, fg, alpha * (1.0 - k), slid(m.w, max, m.w), max, i32::MAX, 0);
        }
    };
    if lines[i].1.is_empty() {
        let k = if i == 0 { 1.0 } else { ease(age / 0.35) };
        let h = line_picture("Ag", size, max).h as f32;
        let rise = ((1.0 - k) * h * 0.8) as i32;
        leave(c, rise - (h * 0.8) as i32, k);
        return Some((rise, k));
    }
    // The whole line: one longer than the room slides along under the sweep, nothing is cut.
    let now = line_picture(&lines[i].1, size, WHOLE);
    let h = now.h.max(1) as f32;
    let k = ease(age / 0.35);
    let rise = ((1.0 - k) * h * 0.8) as i32;
    // How far the sweep is: the line lasts until the next one (six seconds at most).
    let long = lines.get(i + 1).map_or(4.0, |next| (next.0 - lines[i].0).clamp(0.4, 6.0));
    let sung = ((age / long).clamp(0.0, 1.0) * now.w as f64) as i32;
    let off = slid(now.w, max, sung);
    c.text_window(&now, x, y + rise, fg, alpha * k * 0.42, off, max, i32::MAX, 0);
    c.text_window(&now, x, y + rise, fg, alpha * k, off, max, sung, (6.0 * size / 12.0) as i32);
    let up = rise - (h * 0.8) as i32;
    leave(c, up, k);
    before.filter(|t| t.is_empty()).map(|_| (up, 1.0 - k))
}

/// Wide enough for any line of a song.
const WHOLE: i32 = 6000;

/// How far a line `w` wide is slid left in a room `max` wide when `sung` px of it are sung: the
/// sweep stays a little past the middle until the line's end comes into view.
fn slid(w: i32, max: i32, sung: i32) -> i32 {
    (sung - max * 3 / 5).clamp(0, (w - max).max(0))
}

/// Which line stands in the middle at `t` seconds into the song, as a number between two lines
/// while they move on: a little before a line is sung it begins to rise, softly both ways.
fn scrolled(lines: &[(f64, String)], t: f64) -> f32 {
    const LEAD: f64 = 0.25;
    let Some(i) = lines.partition_point(|l| l.0 - LEAD <= t).checked_sub(1) else { return -1.0 };
    let room = lines.get(i + 1).map_or(9.0, |next| next.0 - lines[i].0);
    let k = ((t + LEAD - lines[i].0) / room.clamp(0.12, 0.65)).clamp(0.0, 1.0) as f32;
    i as f32 - 1.0 + k * k * k * (k * (k * 6.0 - 15.0) + 10.0)
}

/// From one line of the column to the next.
fn pitch(big: f32, max: i32) -> f32 {
    line_picture("Ag", big, max).h as f32 * 1.45
}

/// How far into the song it is now.
fn seconds_in(n: &Now) -> f64 {
    n.at + if n.playing { n.read.map_or(0.0, |t| t.elapsed().as_secs_f64()) } else { 0.0 }
}

/// The line in the middle while the column (see `lyric_column`) stands still: until it moves on,
/// only that line changes.
pub fn line_at_rest(n: &Now) -> Option<isize> {
    let (lines, t) = (n.lyrics.as_ref()?, seconds_in(n));
    let at = |later: f64| scrolled(lines, t - later);
    let middle = at(0.0);
    ([0.0, 0.05, 0.1].iter().all(|l| at(*l) == middle) && middle.fract() == 0.0).then_some(middle as isize)
}

/// How far the line `j`, `w` px wide, is sung at `t`, and how far it is slid left at `scale` in a room `max` wide.
fn sweep(lines: &[(f64, String)], j: usize, t: f64, w: f32, scale: f32, max: f32) -> (f32, f32) {
    let long = lines.get(j + 1).map_or(4.0, |next| (next.0 - lines[j].0).clamp(0.4, 6.0));
    let sung = ((t - lines[j].0) / long).clamp(0.0, 1.0) as f32 * w;
    (sung, (sung * scale - max * 0.6).clamp(0.0, (w * scale - max).max(0.0)))
}

/// The soft edge of the sweep over the line `j` at rest in the full screen: from where to where (x),
/// and how far the line is slid. As it moves on, only what lies between changes. None: a note, which
/// breathes as a whole.
pub fn stage_sweep(n: &Now, w: i32, h: i32, s: f32, j: isize) -> Option<(i32, i32, f32)> {
    let lines = n.lyrics.as_ref()?;
    let j = usize::try_from(j).ok().filter(|&j| lines.get(j).is_some_and(|l| !l.1.is_empty()))?;
    let p = stage_plan(w, h, s);
    DISPLAY.set(true);
    let whole = line_picture(&lines[j].1, 44.0 * s, WHOLE);
    DISPLAY.set(false);
    let (sung, off) = sweep(lines, j, seconds_in(n), whole.w as f32, 1.0, p.lyrics_w as f32);
    let x = p.lyrics_x as f32 + sung - off;
    Some((x.floor() as i32 - 2, (x + whole.h as f32 * 0.4).ceil() as i32 + 2, off))
}

/// The lyrics as a column, like karaoke: the line sung now bright and bigger, with the sweep over
/// it, `around` lines above it and below, fainter. They move on as one, each growing and lighting
/// up by how near the middle it is, the lower ones a moment after the upper. `mid` is where the
/// line sung now stands.
#[allow(clippy::too_many_arguments)]
fn lyric_column(c: &mut Canvas, n: &Now, x: i32, mid: i32, max: i32, around: usize, small: f32, big: f32, fg: u32, only: Option<isize>) {
    let Some(lines) = &n.lyrics else { return };
    let t = seconds_in(n);
    let pitch = pitch(big, max);
    let middle = scrolled(lines, t).round() as isize;
    for j in only.map_or(middle - around as isize - 1..=middle + around as isize + 1, |j| j..=j) {
        let Some(line) = usize::try_from(j).ok().and_then(|j| lines.get(j)) else { continue };
        let d = j as f32 - scrolled(lines, t - 0.05 * (j - middle).clamp(0, 2) as f64);
        let far = d.abs();
        let near = (1.0 - far).max(0.0);
        // Fainter with the distance, gone just past the last row.
        let shown = (1.0 - (far - around as f32) / 0.6).clamp(0.0, 1.0) / far.max(1.0);
        if shown <= 0.01 {
            continue;
        }
        let y = mid as f32 + d * pitch;
        if line.1.is_empty() {
            let m = mask("\u{E8D6}", font(big * 1.25, 400, true), false);
            let beat = if n.playing { 0.12 * (clock_secs() * 2.4).sin() } else { 0.0 };
            let k = 0.8 + 0.2 * near;
            c.text_moving(&m, x as f32, y - m.h as f32 * k / 2.0, k, fg, (0.0, shown * (0.35 + (0.4 + beat) * near)), f32::MAX, 0.0, max as f32);
            continue;
        }
        let whole = line_picture(&line.1, big, WHOLE);
        let scale = (small + (big - small) * near) / big;
        let (sung, off) = sweep(lines, j as usize, t, whole.w as f32, scale, max as f32);
        let dim = shown * 0.45;
        // At rest on whole pixels: the letters stay sharp.
        let top = y - whole.h as f32 * scale / 2.0;
        let top = if d.fract().abs() < 0.001 { top.round() } else { top };
        c.text_moving(&whole, x as f32, top, scale, fg, (dim, dim + (1.0 - 0.45) * near), if t < line.0 { -1e6 } else { sung }, off, max as f32);
    }
}

/// The lyrics' own widget off the taskbar: three lines on the widgets' plate (no frame of its own).
pub fn lyrics_card(n: &Now, s: f32) -> (Vec<u32>, i32, i32) {
    let px = |v: f32| (v * s).round() as i32;
    let (w, h) = (px(400.0), px(114.0));
    // Alpha 1 all over: a fully transparent pixel of a layered window lets the mouse through.
    let mut c = Canvas { px: filled((w * h) as usize, 0x0100_0000), w, h, down: 0, left: 0, seen: (0, i32::MAX) };
    if n.lyrics.as_ref().is_none_or(|l| l.is_empty()) {
        // Only music, no words: a note.
        let m = mask("\u{E8D6}", font(30.0 * s, 400, true), false);
        c.text(&m, (w - m.w) / 2, (h - m.h) / 2, 0xFFFFFF, 0.6);
    } else {
        lyric_column(&mut c, n, px(20.0), h / 2, w - px(40.0), 1, 14.0 * s, 17.0 * s, 0xFFFFFF, None);
    }
    (c.px, w, h)
}

/// Where the full screen's parts are: the cover, the texts below it, the progress bar, the
/// buttons and the volume, the lyrics on the right. The left column stands in the middle of the
/// screen's height.
pub struct StagePlan {
    pub left: i32,
    pub top: i32,
    pub side: i32,
    pub title_y: i32,
    pub bar: (i32, i32, i32),
    pub buttons: [(Button, i32, i32, i32); 3],
    pub volume: (i32, i32, i32),
    pub lyrics_x: i32,
    pub lyrics_w: i32,
}

pub fn stage_plan(w: i32, h: i32, s: f32) -> StagePlan {
    let px = |v: f32| (v * s).round() as i32;
    let side = (h as f32 * 0.46).min(w as f32 * 0.3) as i32;
    let left = (w as f32 * 0.08) as i32;
    // The cover, the two lines under it, the bar with its times, the buttons and the volume.
    let top = (h - side - px(262.0)) / 2;
    let bar_y = top + side + px(118.0);
    let by = bar_y + px(70.0);
    let mid = left + side / 2;
    let r = px(26.0);
    let lyrics_x = left + side + (w as f32 * 0.07) as i32;
    StagePlan {
        left,
        top,
        side,
        title_y: top + side + px(28.0),
        bar: (left, bar_y, side),
        buttons: [(Button::Previous, mid - px(76.0), by, r), (Button::Play, mid, by, px(32.0)), (Button::Next, mid + px(76.0), by, r)],
        volume: (left + px(30.0), by + px(64.0), side - px(30.0)),
        lyrics_x,
        lyrics_w: w - lyrics_x - (w as f32 * 0.05) as i32,
    }
}

/// What a click at `x`, `y` on the full screen means.
pub enum StageHit {
    Button(Button),
    Volume(f32),
}

pub fn stage_hit(w: i32, h: i32, s: f32, x: i32, y: i32) -> Option<StageHit> {
    let p = stage_plan(w, h, s);
    for (b, cx, cy, r) in p.buttons {
        if (x - cx).pow(2) + (y - cy).pow(2) <= (r + 6).pow(2) {
            return Some(StageHit::Button(b));
        }
    }
    let near = |by: i32| (y - by).abs() <= (12.0 * s) as i32;
    let (bx, by, bw) = p.bar;
    if near(by) && x >= bx - 6 && x <= bx + bw + 6 {
        return Some(StageHit::Button(Button::Seek(((x - bx) as f32 / bw.max(1) as f32).clamp(0.0, 1.0))));
    }
    let (vx, vy, vw) = p.volume;
    if near(vy) && x >= vx - 6 && x <= vx + vw + 6 {
        return Some(StageHit::Volume(((x - vx) as f32 / vw.max(1) as f32).clamp(0.0, 1.0)));
    }
    None
}

/// The cover `px` (`n` x `n`) drawn `side` big at x, y, smoothly (bilinear), with round corners.
fn big_art(c: &mut Canvas, px: &[u32], n: i32, x: i32, y: i32, side: i32, r: f32) {
    let at = |u: i32, v: i32| px[(v.clamp(0, n - 1) * n + u.clamp(0, n - 1)) as usize];
    c.round(x, y, side, side, r, 1.0, |xx, yy| {
        let (fu, fv) = ((xx as f32 + 0.5) / side as f32 * n as f32 - 0.5, (yy as f32 + 0.5) / side as f32 * n as f32 - 0.5);
        let (u0, v0) = (fu.floor() as i32, fv.floor() as i32);
        let (du, dv) = (fu - u0 as f32, fv - v0 as f32);
        let mut v = 0u32;
        for k in 0..3 {
            let ch = |p: u32| ((p >> (8 * k)) & 0xFF) as f32;
            let t = (ch(at(u0, v0)) * (1.0 - du) + ch(at(u0 + 1, v0)) * du) * (1.0 - dv) + (ch(at(u0, v0 + 1)) * (1.0 - du) + ch(at(u0 + 1, v0 + 1)) * du) * dv;
            v |= (t.round() as u32) << (8 * k);
        }
        v
    });
}

/// What stays the same while a song plays: the cover with its soft shadow, the title and the
/// artist, on a see-through layer (premultiplied). Drawn once per song, laid over the backdrop.
pub fn stage_still(n: &Now, cover: Option<(&[u32], i32)>, w: i32, h: i32, s: f32) -> Vec<u32> {
    let px = |v: f32| (v * s).round() as i32;
    let mut c = Canvas { px: vec![0; (w * h) as usize], w, h, down: 0, left: 0, seen: (0, i32::MAX) };
    let fg = 0xFFFFFF;
    let p = stage_plan(w, h, s);
    DISPLAY.set(true);
    // A soft shadow all round, a little lower than the cover, that fades outwards.
    let (reach, r, half) = (px(28.0), 22.0 * s, p.side as f32 / 2.0);
    let (cx, cy) = (p.left as f32 + half, (p.top + px(10.0)) as f32 + half);
    for y in p.top + px(10.0) - reach..p.top + px(10.0) + p.side + reach {
        for x in p.left - reach..p.left + p.side + reach {
            let (dx, dy) = ((x as f32 + 0.5 - cx).abs() - half + r, (y as f32 + 0.5 - cy).abs() - half + r);
            let far = dx.max(0.0).hypot(dy.max(0.0)) - r;
            let rings = ((reach as f32 - far) / (2.0 * s)).clamp(0.0, 14.0);
            c.blend(x, y, 0, 1.0 - 0.965f32.powf(rings));
        }
    }
    match cover {
        Some((px_, side)) => big_art(&mut c, px_, side, p.left, p.top, p.side, 22.0 * s),
        None => art(&mut c, n, p.left, p.top, p.side, 22.0 * s, fg),
    }
    // A long name gets a smaller face before it is cut.
    let mut title = fitted(&n.title, font(34.0 * s, 700, false), i32::MAX);
    if title.w > p.side {
        title = fitted(&n.title, font(27.0 * s, 700, false), p.side);
    }
    c.text(&title, p.left, p.title_y, fg, 1.0);
    if !n.artist.is_empty() {
        let artist = fitted(&n.artist, font(21.0 * s, 400, false), p.side);
        c.text(&artist, p.left, p.title_y + title.h + px(2.0), fg, 0.72);
    }
    DISPLAY.set(false);
    c.px
}

/// `still` (premultiplied) over `back` (opaque), `lift` px lower: the picture the moving parts
/// are drawn on.
pub fn stage_base(back: &[u32], still: &[u32], w: i32, h: i32, lift: i32) -> Vec<u32> {
    let mut out = back.to_vec();
    for y in lift.max(0)..h {
        let (to, from) = ((y * w) as usize, ((y - lift) * w) as usize);
        for x in 0..w as usize {
            let src = still[from + x];
            let a = src >> 24;
            if a == 0 {
                continue;
            }
            let d = &mut out[to + x];
            let keep = 255 - a;
            let mut v = 0xFF00_0000;
            for k in 0..3 {
                let ch = |p: u32| (p >> (8 * k)) & 0xFF;
                v |= (ch(src) + ch(*d) * keep / 255).min(255) << (8 * k);
            }
            *d = v;
        }
    }
    out
}

/// Where the parts of the full screen that move are (left, top, right, bottom): the progress with
/// the buttons and the volume, and the lyrics.
pub fn stage_parts(w: i32, h: i32, s: f32) -> [(i32, i32, i32, i32); 2] {
    let px = |v: f32| (v * s).round() as i32;
    let p = stage_plan(w, h, s);
    let within = |r: (i32, i32, i32, i32)| (r.0.clamp(0, w), r.1.clamp(0, h), r.2.clamp(0, w), r.3.clamp(0, h));
    // On a narrow screen the buttons reach past the cover.
    let (first, last) = (p.buttons[0], p.buttons[2]);
    let (left, right) = (p.left.min(first.1 - first.3), (p.left + p.side).max(last.1 + last.3));
    [within((left - px(12.0), p.bar.1 - px(16.0), right + px(12.0), p.volume.1 + px(18.0))), within((p.lyrics_x - 2, h / 2 - px(275.0), p.lyrics_x + p.lyrics_w + 2, h / 2 + px(275.0)))]
}

/// The part of the lyrics the line in the middle is in.
pub fn stage_line(w: i32, h: i32, s: f32) -> (i32, i32, i32, i32) {
    let (l, t, r, b) = stage_parts(w, h, s)[1];
    DISPLAY.set(true);
    let half = (pitch(44.0 * s, stage_plan(w, h, s).lyrics_w) / 2.0).ceil() as i32;
    DISPLAY.set(false);
    (l, t.max(h / 2 - half), r, b.min(h / 2 + half))
}

/// Which of the lyrics are drawn.
#[derive(Clone, Copy, PartialEq)]
pub enum Words {
    No,
    /// The line in the middle alone (see `line_at_rest`), from one x to another.
    Line(isize, i32, i32),
    All,
}

/// Draws the parts of the full screen that move over `base` (see `stage_base`): the progress, the
/// buttons and the volume (`controls`), and the lyrics (`words`). `lift` px lower while it rises
/// into place.
#[allow(clippy::too_many_arguments)]
pub fn stage(n: &Now, base: Vec<u32>, w: i32, h: i32, s: f32, lift: i32, volume: Option<f32>, (controls, words): (bool, Words)) -> Vec<u32> {
    let px = |v: f32| (v * s).round() as i32;
    let mut c = Canvas { px: base, w, h, down: lift, left: 0, seen: (0, i32::MAX) };
    let fg = 0xFFFFFF;
    let p = stage_plan(w, h, s);
    DISPLAY.set(true);
    if controls {
        let tint = accent(n);
        let (bx, by, bw) = p.bar;
        let run = if n.playing { n.read.map_or(0.0, |t| t.elapsed().as_secs_f64()) } else { 0.0 };
        let at = (n.at + run).min(n.len.max(0.0));
        let bh = px(6.0).max(2);
        c.round(bx, by - bh / 2, bw, bh, bh as f32 / 2.0, 0.22, |_, _| fg);
        if n.len > 0.5 {
            let done = ((bw as f64 * at / n.len) as i32).max(bh);
            c.round(bx, by - bh / 2, done, bh, bh as f32 / 2.0, 0.95, |_, _| tint);
            let knob = px(14.0);
            c.round(bx + done - knob / 2, by - knob / 2, knob, knob, knob as f32 / 2.0, 1.0, |_, _| fg);
            let f = font(14.0 * s, 400, false);
            let (a, b) = (line_mask(&clock(at), f, false), line_mask(&clock(n.len), f, false));
            c.text(&a, bx, by + px(12.0), fg, 0.6);
            c.text(&b, bx + bw - b.w, by + px(12.0), fg, 0.6);
        }
        for (b, cx, cy, r) in p.buttons {
            let play = b == Button::Play;
            button(&mut c, n, b, cx as f32, cy as f32, r as f32, if play { 20.0 } else { 22.0 } * s, play, 0.0, fg);
        }
        // The volume: a speaker and a line to click on.
        let (vx, vy, vw) = p.volume;
        let level = volume.unwrap_or(0.0);
        let icon = mask(if level <= 0.001 { "\u{E74F}" } else if level < 0.5 { "\u{E994}" } else { "\u{E995}" }, font(17.0 * s, 400, true), false);
        c.text(&icon, vx - px(30.0), vy - icon.h / 2, fg, if volume.is_some() { 0.85 } else { 0.35 });
        let vh = px(4.0).max(2);
        c.round(vx, vy - vh / 2, vw, vh, vh as f32 / 2.0, 0.22, |_, _| fg);
        if volume.is_some() {
            let done = ((vw as f32 * level) as i32).max(vh);
            c.round(vx, vy - vh / 2, done, vh, vh as f32 / 2.0, 0.9, |_, _| fg);
            let knob = px(12.0);
            c.round(vx + done - knob / 2, vy - knob / 2, knob, knob, knob as f32 / 2.0, 1.0, |_, _| fg);
        }
    }
    if words == Words::No {
        // Only the controls this time.
    } else if n.lyrics.as_ref().is_some_and(|l| !l.is_empty()) {
        let only = if let Words::Line(j, from, to) = words {
            c.seen = (from, to);
            Some(j)
        } else {
            None
        };
        lyric_column(&mut c, n, p.lyrics_x, h / 2, p.lyrics_w, 2, 26.0 * s, 44.0 * s, fg, only);
    } else {
        let m = mask("\u{E8D6}", font(56.0 * s, 400, true), false);
        c.text(&m, p.lyrics_x, (h - m.h) / 2, fg, 0.4);
    }
    DISPLAY.set(false);
    c.px
}

/// A button of the full screen is still answering a click.
pub fn stage_buttons_move(n: &Now) -> bool {
    n.flipped.is_some_and(|t| t.elapsed().as_secs_f32() <= FLIP_SECS) || n.pressed.is_some_and(|p| p.1.elapsed().as_secs_f32() <= PRESS_SECS)
}

/// The backdrop of the full screen: the cover blurred over all of it, its colours a little
/// livelier and darkened so the words stand out, darker towards the edges. Drawn once per song.
pub fn stage_back(n: &Now, w: i32, h: i32) -> Vec<u32> {
    // The cover boiled down to 8 x 8 colours: stretched smoothly, a deep blur for free.
    const G: usize = 8;
    let grid: Vec<[f32; 3]> = (0..G * G)
        .map(|i| {
            let Some(cover) = &n.cover else { return [30.0, 30.0, 38.0] };
            let mut sum = [0f32; 3];
            for j in 0..64 {
                let p = sample(cover, ((i % G) as f32 + (j % 8) as f32 / 8.0) / G as f32, ((i / G) as f32 + (j / 8) as f32 / 8.0) / G as f32);
                for (k, t) in sum.iter_mut().enumerate() {
                    *t += ((p >> (8 * k)) & 0xFF) as f32 / 64.0;
                }
            }
            // Livelier: away from its own grey, then darker.
            let grey = (sum[0] + sum[1] + sum[2]) / 3.0;
            sum.map(|c| ((grey + (c - grey) * 1.7) * 0.5).clamp(0.0, 255.0))
        })
        .collect();
    let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
    // Where each column is between the grid's, and how far from the middle (squared).
    let along = |v: i32, all: i32| {
        let g = (v as f32 / all as f32 * G as f32 - 0.5).clamp(0.0, (G - 1) as f32);
        let g0 = (g as usize).min(G - 2);
        (g0, smooth(g - g0 as f32), (v as f32 - all as f32 / 2.0).powi(2))
    };
    let columns: Vec<_> = (0..w).map(|x| along(x, w)).collect();
    let far = ((w * w + h * h) as f32 / 4.0).max(1.0);
    let mut out = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        let (y0, fy, dy) = along(y, h);
        let row: [[f32; 3]; G] = std::array::from_fn(|x| std::array::from_fn(|k| grid[y0 * G + x][k] * (1.0 - fy) + grid[(y0 + 1) * G + x][k] * fy));
        out.extend(columns.iter().map(|&(x0, fx, dx)| {
            let dark = 1.0 - 0.55 * ((dx + dy) / far).min(1.0);
            (0..3).fold(0xFF00_0000u32, |v, k| v | (((row[x0][k] * (1.0 - fx) + row[x0 + 1][k] * fx) * dark + 6.0) as u32).min(255) << (8 * k))
        }));
    }
    out
}

fn sample(cover: &[u32], u: f32, v: f32) -> u32 {
    let at = |t: f32| ((t * COVER as f32) as i32).clamp(0, COVER - 1);
    cover[(at(v) * COVER + at(u)) as usize] & 0xFF_FFFF
}

/// The cover's liveliest colour, light enough to read on a dark card: for bars and progress.
fn accent(n: &Now) -> u32 {
    let Some(cover) = &n.cover else { return 0xFFFFFF };
    let mut best = (0i32, 0xFFFFFFu32);
    for p in cover.iter().step_by(37) {
        let c = [(p >> 16 & 255) as i32, (p >> 8 & 255) as i32, (p & 255) as i32];
        let (hi, lo) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
        if hi - lo > best.0 {
            best = (hi - lo, p & 0xFF_FFFF);
        }
    }
    let mut v = 0;
    for i in 0..3 {
        let ch = (best.1 >> (8 * i)) & 255;
        v |= (ch + (255 - ch) * 35 / 100) << (8 * i);
    }
    v
}

fn art(c: &mut Canvas, n: &Now, x: i32, y: i32, side: i32, r: f32, fg: u32) {
    match &n.cover {
        Some(px) => c.round(x, y, side, side, r, 1.0, |xx, yy| {
            // Averaged over the pixels it covers: the cover is drawn smaller than it is.
            let mut sum = [0u32; 3];
            for (du, dv) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                let p = sample(px, (xx as f32 + du) / side as f32, (yy as f32 + dv) / side as f32);
                for (i, t) in sum.iter_mut().enumerate() {
                    *t += (p >> (8 * i)) & 0xFF;
                }
            }
            sum[0] / 4 | (sum[1] / 4) << 8 | (sum[2] / 4) << 16
        }),
        None => {
            c.round(x, y, side, side, r, 0.12, |_, _| fg);
            let m = mask("\u{E8D6}", font((side as f32 * 0.5).max(10.0), 400, true), false);
            c.text(&m, x + (side - m.w) / 2, y + (side - m.h) / 2, fg, 0.8);
        }
    }
}

/// The cover blurred (boiled down to 4 x 4 colours and stretched smoothly: a blur for free) over
/// a rounded rectangle, darkened to `dim` of its light: the backdrop of the cards.
#[allow(clippy::too_many_arguments)]
fn cover_back(c: &mut Canvas, n: &Now, x: i32, y: i32, w: i32, h: i32, radius: f32, alpha: f32, dim: f32) {
    let grid: Vec<[f32; 3]> = (0..16)
        .map(|i| {
            let Some(cover) = &n.cover else { return [38.0, 38.0, 46.0] };
            let mut sum = [0f32; 3];
            for j in 0..64 {
                let p = sample(cover, ((i % 4) as f32 + (j % 8) as f32 / 8.0) / 4.0, ((i / 4) as f32 + (j / 8) as f32 / 8.0) / 4.0);
                for (k, t) in sum.iter_mut().enumerate() {
                    *t += ((p >> (8 * k)) & 0xFF) as f32 / 64.0;
                }
            }
            sum
        })
        .collect();
    c.round(x, y, w, h, radius, alpha, |x, y| {
        let (gx, gy) = ((x as f32 / w as f32 * 4.0 - 0.5).clamp(0.0, 3.0), (y as f32 / h as f32 * 4.0 - 0.5).clamp(0.0, 3.0));
        let (x0, y0) = ((gx as usize).min(2), (gy as usize).min(2));
        let (fx, fy) = (gx - x0 as f32, gy - y0 as f32);
        let mut v = 0u32;
        for k in 0..3 {
            let g = |x: usize, y: usize| grid[y * 4 + x][k];
            let t = (g(x0, y0) * (1.0 - fx) + g(x0 + 1, y0) * fx) * (1.0 - fy) + (g(x0, y0 + 1) * (1.0 - fx) + g(x0 + 1, y0 + 1) * fx) * fy;
            v |= ((t * dim + 8.0) as u32) << (8 * k);
        }
        v
    });
}

/// How far the record has turned: it goes on while the music plays and stays put when paused.
fn record_turn(playing: bool) -> f32 {
    static STATE: Mutex<(f32, Option<Instant>)> = Mutex::new((0.0, None));
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if let Some(last) = state.1 {
        state.0 = (state.0 + now.duration_since(last).as_secs_f32().min(0.5) * 1.9) % std::f32::consts::TAU;
    }
    state.1 = playing.then_some(now);
    state.0
}

/// The cover as a record.
fn record(c: &mut Canvas, n: &Now, x: i32, y: i32, side: i32) {
    let turn = record_turn(n.playing);
    let (sin, cos) = turn.sin_cos();
    c.round(x, y, side, side, side as f32 / 2.0, 1.0, |xx, yy| {
        let (u, v) = ((xx as f32 + 0.5) / side as f32 - 0.5, (yy as f32 + 0.5) / side as f32 - 0.5);
        let d = u.hypot(v);
        if d < 0.045 {
            0x101012
        } else if d < 0.31 {
            let (ru, rv) = (u * cos + v * sin, v * cos - u * sin);
            n.cover.as_ref().map_or(if ru > 0.0 { 0xD0485A } else { 0xB83A4C }, |px| sample(px, ru / 0.62 + 0.5, rv / 0.62 + 0.5))
        } else {
            // Grooves, with a shine that stays where the light is.
            let groove = ((d * side as f32 * 1.3).sin() * 5.0) as i32;
            let shine = ((v.atan2(u) - 0.8).cos().abs().powi(6) * 34.0) as i32;
            let g = (22 + groove + shine).clamp(0, 255) as u32;
            g | g << 8 | g << 16
        }
    });
}

/// Four bars dancing while the music plays, `h` high, their bottom left at `x`, `y`.
#[allow(clippy::too_many_arguments)]
fn bars(c: &mut Canvas, n: &Now, x: i32, y: i32, h: i32, s: f32, rgb: u32, alpha: f32) {
    let t = clock_secs();
    let w = (2.5 * s).round().max(2.0) as i32;
    for i in 0..4 {
        let k = if n.playing { 0.25 + 0.75 * ((t * (5.3 + i as f32 * 1.7) + i as f32 * 1.9).sin() * (t * 2.1 + i as f32).cos()).abs() } else { 0.22 };
        let bh = ((h as f32 * k) as i32).max(w);
        c.round(x + i * (w + (1.5 * s).round() as i32), y - bh, w, bh, w as f32 / 2.0, 0.95 * alpha, |_, _| rgb);
    }
}

/// How much of the track has played, 0..1.
fn share(n: &Now) -> f32 {
    let run = if n.playing { n.read.map_or(0.0, |t| t.elapsed().as_secs_f64()) } else { 0.0 };
    if n.len > 0.5 { ((n.at + run) / n.len).clamp(0.0, 1.0) as f32 } else { 0.0 }
}

/// `share` as the ring shows it: a jump (a seek, another song) is run through, not cut.
fn share_shown(n: &Now) -> f32 {
    static STATE: Mutex<Option<(f32, Instant)>> = Mutex::new(None);
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let to = share(n);
    let at = state.map_or(to, |(at, t)| to + (at - to) * (-t.elapsed().as_secs_f32() * 7.0).exp());
    *state = Some((at, Instant::now()));
    at
}

/// The cover's colour for the ring, light enough to stand out from any backing.
fn ring_tint(n: &Now) -> u32 {
    let c = accent(n);
    let light = 0.3 * ((c >> 16) & 0xFF) as f32 + 0.59 * ((c >> 8) & 0xFF) as f32 + 0.11 * (c & 0xFF) as f32;
    mixed(c, 0xFFFFFF, ((200.0 - light) / (255.0 - light).max(1.0)).clamp(0.0, 1.0))
}

/// How long the play icon takes to become the pause icon.
pub const FLIP_SECS: f32 = 0.3;

/// The play / pause icon, `size` px, centred at `cx`, `cy`: the triangle's two halves grow into
/// the two bars (or back) as one shape, not one picture fading into the other.
fn play_icon(c: &mut Canvas, n: &Now, cx: f32, cy: f32, size: f32, rgb: u32, alpha: f32) {
    let k = n.flipped.map_or(1.0, |t| (t.elapsed().as_secs_f32() / FLIP_SECS).min(1.0));
    let k = 1.0 - (1.0 - k).powi(3);
    let t = if n.playing { k } else { 1.0 - k };
    // Left and right half: play (a triangle cut in two) to pause (two bars).
    let play: [[(f32, f32); 4]; 2] = [[(0.27, 0.14), (0.545, 0.32), (0.545, 0.68), (0.27, 0.86)], [(0.545, 0.32), (0.83, 0.5), (0.83, 0.5), (0.545, 0.68)]];
    let pause: [[(f32, f32); 4]; 2] = [[(0.22, 0.16), (0.42, 0.16), (0.42, 0.84), (0.22, 0.84)], [(0.58, 0.16), (0.78, 0.16), (0.78, 0.84), (0.58, 0.84)]];
    let quads: Vec<[(f32, f32); 4]> = (0..2).map(|i| std::array::from_fn(|j| (play[i][j].0 + (pause[i][j].0 - play[i][j].0) * t, play[i][j].1 + (pause[i][j].1 - play[i][j].1) * t))).collect();
    let (x0, y0) = (cx - size / 2.0, cy - size / 2.0);
    let inside = |q: &[(f32, f32); 4], px: f32, py: f32| {
        let mut sign = 0.0f32;
        for i in 0..4 {
            let (a, b) = (q[i], q[(i + 1) % 4]);
            let cross = (b.0 - a.0) * (py - a.1) - (b.1 - a.1) * (px - a.0);
            if cross.abs() > 1e-6 {
                if sign != 0.0 && cross.signum() != sign {
                    return false;
                }
                sign = cross.signum();
            }
        }
        true
    };
    for yy in y0.floor() as i32..=(y0 + size).ceil() as i32 {
        for xx in x0.floor() as i32..=(x0 + size).ceil() as i32 {
            // 3 x 3 samples per pixel for soft edges.
            let mut hit = 0;
            for sy in 0..3 {
                for sx in 0..3 {
                    let (u, v) = ((xx as f32 + (sx as f32 + 0.5) / 3.0 - x0) / size, (yy as f32 + (sy as f32 + 0.5) / 3.0 - y0) / size);
                    hit += quads.iter().any(|q| inside(q, u, v)) as u32;
                }
            }
            if hit > 0 {
                c.blend(xx, yy, rgb, alpha * hit as f32 / 9.0);
            }
        }
    }
}

fn play_glyph(n: &Now) -> &'static str {
    if n.playing { "\u{E769}" } else { "\u{E768}" }
}

fn glyph_of(b: Button, n: &Now) -> &'static str {
    match b {
        Button::Previous => "\u{E892}",
        Button::Next => "\u{E893}",
        _ => play_glyph(n),
    }
}

/// The buttons at the right end of the taskbar row, and the width each has (px at 100 %).
fn strip_buttons(style: Style) -> &'static [Button] {
    match style {
        Style::Large => &[Button::Previous, Button::Play, Button::Next],
        Style::Compact => &[Button::Play, Button::Next],
        _ => &[Button::Play],
    }
}
const STRIP_BUTTON: f32 = 24.0;

pub fn strip_picture(style: Style, n: &Now, h: i32, s: f32, light: bool) -> (Vec<u32>, i32) {
    strip_in(style, n, h, s, light)
}

fn strip_in(style: Style, n: &Now, h: i32, s: f32, light: bool) -> (Vec<u32>, i32) {
    let px = |v: f32| (v * s).round() as i32;
    let fg = if light { 0x1A1A1A } else { 0xFFFFFF };
    let side = px(26.0).min(h - px(6.0)).max(8);
    // Lyrics need more room than a name: the widget is wider while a song has them.
    let max = px(match (style, n.lyrics.is_some()) {
        (Style::Large, false) => 128.0,
        (_, false) => 100.0,
        (Style::Compact, true) => 230.0,
        (_, true) => 250.0,
    });
    let text = (style != Style::Compact).then(|| {
        let title = text_picture(&n.title, 12.0 * s, 600, max);
        let artist = (!n.artist.is_empty()).then(|| line_picture(&n.artist, 10.5 * s, max - px(22.0)));
        (title, artist)
    });
    // With lyrics the room is the same for every line, so the widget does not change its width.
    let sung = n.lyrics.is_some() && style != Style::Compact;
    // The small look has no texts, but the lyrics have a row of their own there when they are on.
    let small_sung = n.lyrics.is_some() && style == Style::Compact;
    let text_w = if small_sung { max + px(8.0) } else { text.as_ref().map_or(0, |(t, a)| t.w.max(if sung { max } else { a.as_ref().map_or(0, |m| m.w + px(22.0)) }).max(px(40.0)) + px(8.0)) };
    let buttons = strip_buttons(style);
    let w = px(8.0) + side + text_w + px(STRIP_BUTTON) * buttons.len() as i32 + px(6.0);
    // Alpha 1 all over: a fully transparent pixel of a layered window lets the mouse through.
    let mut c = Canvas { px: filled((w * h) as usize, 0x0100_0000), w, h, down: 0, left: 0, seen: (0, i32::MAX) };
    if style == Style::Vinyl {
        record(&mut c, n, px(8.0), (h - side) / 2, side);
    } else if style == Style::Compact {
        let (x, y, inset) = (px(8.0), (h - side) / 2, px(3.5));
        art(&mut c, n, x + inset, y + inset, side - 2 * inset, side as f32, fg);
        let half = side as f32 / 2.0;
        c.progress(x as f32 + half, y as f32 + half, half, 2.2 * s, share_shown(n), if light { fg } else { ring_tint(n) }, fg, n.playing.then(clock_secs));
    } else {
        art(&mut c, n, px(8.0), (h - side) / 2, side, 6.0 * s, fg);
    }
    if small_sung {
        let size = 11.5 * s;
        let line = line_picture("Ag", size, max).h;
        if let Some((dy, k)) = lyric(&mut c, n, size, max, px(16.0) + side, (h - line) / 2, fg, 0.95) {
            let m = mask("\u{E8D6}", font(size, 400, true), false);
            c.text(&m, px(16.0) + side, (h - m.h) / 2 + dy, fg, 0.45 * k);
        }
    }
    if let Some((title, artist)) = &text {
        let x = px(16.0) + side;
        let lines = title.h + artist.as_ref().map_or(0, |m| m.h);
        let top = (h - lines) / 2;
        c.text(title, x, top, fg, 1.0);
        let rest = if sung { lyric(&mut c, n, 10.5 * s, max - px(8.0), x, top + title.h, fg, 0.85) } else { Some((0, 1.0)) };
        if let (Some(m), Some((dy, k))) = (artist, rest) {
            c.text(m, x, top + title.h + dy, fg, 0.65 * k);
            if n.playing {
                bars(&mut c, n, x + m.w + px(6.0), top + lines - px(3.0) + dy, m.h - px(5.0), s, if light { fg } else { accent(n) }, k);
            }
        }
    }
    for (i, b) in buttons.iter().enumerate() {
        let cx = w - px(6.0) - px(STRIP_BUTTON) * (buttons.len() - i) as i32 + px(STRIP_BUTTON) / 2;
        button(&mut c, n, *b, cx as f32, h as f32 / 2.0, 12.0 * s, 13.0 * s, false, 0.0, fg);
    }
    volume_overlay(&mut c, s, fg, if light { fg } else { accent(n) });
    (c.px, w)
}

/// The lyrics as a widget of their own: the line sung now, on a row `h` high and always the same
/// width. Without a line the song's name waits there.
pub fn lyrics_strip(n: &Now, h: i32, s: f32, light: bool) -> (Vec<u32>, i32) {
    let px = |v: f32| (v * s).round() as i32;
    let fg = if light { 0x1A1A1A } else { 0xFFFFFF };
    let w = px(300.0);
    let mut c = Canvas { px: filled((w * h) as usize, 0x0100_0000), w, h, down: 0, left: 0, seen: (0, i32::MAX) };
    let size = 13.0 * s;
    let line = line_picture("Ag", size, w).h;
    let (x, y) = (px(10.0), (h - line) / 2);
    if let Some((dy, k)) = lyric(&mut c, n, size, w - px(20.0), x, y, fg, 1.0) {
        // Before the first line and between verses: a note, so the widget is not empty.
        let m = mask("\u{E8D6}", font(size, 400, true), false);
        c.text(&m, x, (h - m.h) / 2 + dy, fg, 0.45 * k);
    }
    (c.px, w)
}

/// The button of the taskbar row at `x`, in a row `w` wide.
pub fn strip_button(style: Style, x: i32, w: i32, s: f32) -> Option<Button> {
    let buttons = strip_buttons(style);
    let each = (STRIP_BUTTON * s).round() as i32;
    let from = w - (6.0 * s).round() as i32 - each * buttons.len() as i32;
    (x >= from).then(|| buttons[(((x - from) / each) as usize).min(buttons.len() - 1)])
}

/// Where the row's buttons are.
pub fn strip_areas(style: Style, w: i32, h: i32, s: f32) -> Vec<[i32; 4]> {
    let each = (STRIP_BUTTON * s).round() as i32;
    vec![[w - (6.0 * s).round() as i32 - each * strip_buttons(style).len() as i32, 0, w, h]]
}

/// Where the card's buttons and its progress bar are, `room` px further right.
pub fn card_areas(style: Style, s: f32, room: i32) -> Vec<[i32; 4]> {
    let p = plan(style);
    let around = |x0: f32, y0: f32, x1: f32, y1: f32| [(x0 * s) as i32 + room, (y0 * s) as i32, (x1 * s).ceil() as i32 + room, (y1 * s).ceil() as i32];
    let mut all: Vec<_> = p.buttons.iter().map(|b| around(b.1 - 19.0, b.2 - 19.0, b.1 + 19.0, b.2 + 19.0)).collect();
    all.extend(p.bar.map(|(x, y, w)| around(x, y - 7.0, x + w, y + 11.0)));
    all
}

/// Something moves for a moment: a button answers a press, or play turns into pause.
pub fn lively(n: &Now) -> bool {
    n.flipped.is_some_and(|t| t.elapsed().as_secs_f32() < FLIP_SECS + 0.05) || n.pressed.is_some_and(|p| p.1.elapsed().as_secs_f32() < PRESS_SECS + 0.05)
}

/// Nothing of the lyrics moves for so many ms: the line is sung to its end and the next one is not
/// near. None: they move. The `card` shows a note that breathes between the words, and its lines
/// set off a little early.
pub fn lyrics_rest(n: &Now, card: bool) -> Option<u32> {
    let (i, age) = lyric_now(n)?;
    let lines = n.lyrics.as_ref()?;
    let next = lines.get(i + 1).map(|l| l.0 - lines[i].0);
    let long = if lines[i].1.is_empty() { if card { return None } else { 0.4 } } else { next.map_or(4.0, |l| l.clamp(0.4, 6.0)) };
    let left = next.unwrap_or(f64::MAX) - age - if card { 0.3 } else { 0.0 };
    // A song that is stopped or wound says so itself: a second at most is enough.
    (age > long.max(0.75) && left > 0.0).then(|| (left.min(1.0) * 1000.0) as u32)
}

/// Where the parts of a card are (px at 100 %).
struct Plan {
    size: (f32, f32),
    art: (f32, f32, f32),
    /// Left, top and width of the texts, and of the progress bar.
    text: (f32, f32, f32),
    bar: Option<(f32, f32, f32)>,
    buttons: &'static [(Button, f32, f32)],
}

fn plan(style: Style) -> Plan {
    match style {
        Style::Compact => Plan { size: (344.0, 68.0), art: (14.0, 14.0, 40.0), text: (72.0, 16.0, 156.0), bar: None, buttons: &[(Button::Previous, 250.0, 34.0), (Button::Play, 284.0, 34.0), (Button::Next, 318.0, 34.0)] },
        Style::Large => Plan { size: (268.0, 386.0), art: (16.0, 16.0, 236.0), text: (18.0, 264.0, 232.0), bar: Some((18.0, 312.0, 232.0)), buttons: &[(Button::Previous, 80.0, 356.0), (Button::Play, 134.0, 356.0), (Button::Next, 188.0, 356.0)] },
        _ => Plan { size: (340.0, 128.0), art: (14.0, 14.0, 100.0), text: (130.0, 16.0, 194.0), bar: Some((130.0, 66.0, 194.0)), buttons: &[(Button::Previous, 182.0, 102.0), (Button::Play, 228.0, 102.0), (Button::Next, 274.0, 102.0)] },
    }
}

/// The button (or place on the progress bar) at `x`, `y` px from the card's corner.
pub fn button_at(style: Style, x: i32, y: i32, s: f32) -> Option<Button> {
    hit(style, x as f32 / s, y as f32 / s)
}

fn hit(style: Style, x: f32, y: f32) -> Option<Button> {
    let p = plan(style);
    if let Some((bx, by, bw)) = p.bar
        && x >= bx && x <= bx + bw && (y - by - 2.0).abs() <= 9.0
    {
        return Some(Button::Seek((x - bx) / bw));
    }
    let far = |b: &&(Button, f32, f32)| (x - b.1).hypot(y - b.2);
    p.buttons.iter().min_by(|a, b| far(a).total_cmp(&far(b))).filter(|b| far(b) <= 19.0).map(|b| b.0)
}

fn clock(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    format!("{}:{:02}", t / 60, t % 60)
}

/// The card shown off the taskbar, on its own blurred cover.
/// `room`: px left free on the left for BatteryHub's grip.
pub fn card(style: Style, n: &Now, s: f32, room: i32) -> (Vec<u32>, i32, i32) {
    card_in(style, n, s, room)
}

/// The cover, the size, the look, scale and grip's room it was made for, and the pixels.
type Backing = (Option<Arc<Vec<u32>>>, i32, i32, (Style, f32, i32), Vec<u32>);

thread_local! {
    static BACKING: std::cell::RefCell<Option<Backing>> = const { std::cell::RefCell::new(None) };
}

fn card_in(style: Style, n: &Now, s: f32, band: i32) -> (Vec<u32>, i32, i32) {
    let px = |v: f32| (v * s).round() as i32;
    let p = plan(style);
    let (w, h) = (px(p.size.0) + band, px(p.size.1));
    let radius = if style == Style::Compact { 32.0 } else { 20.0 };
    let mut c = Canvas { px: Vec::new(), w, h, down: 0, left: 0, seen: (0, i32::MAX) };
    let fg = 0xFFFFFF;
    let (ax, ay, side) = (px(p.art.0), px(p.art.1), px(p.art.2));
    // The backing and the cover are the same at every frame of a song: drawn once, then copied.
    c.px = BACKING.with_borrow_mut(|kept| {
        let same = |k: &Backing| (k.1, k.2, k.3) == (w, h, (style, s, band)) && match (&k.0, &n.cover) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        if !kept.as_ref().is_some_and(same) {
            let mut back = Canvas { px: vec![0; (w * h) as usize], w, h, down: 0, left: 0, seen: (0, i32::MAX) };
            cover_back(&mut back, n, 0, 0, w, h, radius * s, 0.96, 0.42);
            back.left = band;
            match style {
                // The record turns: drawn at every frame.
                Style::Vinyl => {}
                Style::Compact => art(&mut back, n, ax, ay, side, side as f32 / 2.0, fg),
                _ => art(&mut back, n, ax, ay, side, 12.0 * s, fg),
            }
            *kept = Some((n.cover.clone(), w, h, (style, s, band), back.px));
        }
        kept.as_ref().map(|k| copy_of(&k.4)).unwrap_or_default()
    });
    c.left = band;
    let tint = accent(n);
    match style {
        Style::Vinyl => record(&mut c, n, ax, ay, side),
        Style::Compact => {
            let r = side as f32 / 2.0;
            c.progress(ax as f32 + r, ay as f32 + r, r + 5.0 * s, 3.0 * s, share_shown(n), ring_tint(n), fg, n.playing.then(clock_secs));
        }
        _ => {}
    }
    let (x, top, max) = (px(p.text.0), px(p.text.1), px(p.text.2));
    let small = style == Style::Compact;
    let title = text_picture(&n.title, if small { 12.5 } else { 15.5 } * s, 600, max);
    c.text(&title, x, top, fg, 1.0);
    let rest = lyric(&mut c, n, if small { 11.0 } else { 12.5 } * s, max, x, top + title.h + px(1.0), fg, 0.9);
    if let Some((dy, k)) = rest.filter(|_| !n.artist.is_empty()) {
        let artist = line_picture(&n.artist, if small { 11.0 } else { 12.5 } * s, max - px(24.0));
        c.text(&artist, x, top + title.h + px(1.0) + dy, fg, 0.68 * k);
        if n.playing {
            bars(&mut c, n, x + artist.w + px(7.0), top + title.h + artist.h - px(3.0) + dy, artist.h - px(5.0), s, tint, k);
        }
    }
    let run = if n.playing { n.read.map_or(0.0, |t| t.elapsed().as_secs_f64()) } else { 0.0 };
    let at = (n.at + run).min(n.len.max(0.0));
    if let Some((bx, by, bw)) = p.bar
        && n.len > 0.5
    {
        let (bx, by, bw, bh) = (px(bx), px(by), px(bw), px(4.0).max(2));
        let done = ((bw as f64 * at / n.len) as i32).max(bh);
        c.round(bx, by, bw, bh, bh as f32 / 2.0, 0.22, |_, _| fg);
        c.round(bx, by, done, bh, bh as f32 / 2.0, 0.98, |_, _| tint);
        let knob = px(10.0);
        c.round(bx + done - knob / 2, by + bh / 2 - knob / 2, knob, knob, knob as f32 / 2.0, 1.0, |_, _| fg);
        let f = font(9.5 * s, 400, false);
        let (a, b) = (line_mask(&clock(at), f, false), line_mask(&clock(n.len), f, false));
        c.text(&a, bx, by + px(7.0), fg, 0.6);
        c.text(&b, bx + bw - b.w, by + px(7.0), fg, 0.6);
    }
    for &(b, bx, by) in p.buttons {
        let play = b == Button::Play;
        button(&mut c, n, b, bx * s, by * s, if small { 16.0 } else { 19.0 } * s, if small { 13.5 } else { 15.0 } * s, small && play, if play { 0.16 } else { 0.0 }, fg);
    }
    volume_overlay(&mut c, s, fg, accent(n));
    (c.px, w, h)
}


#[cfg(test)]
mod tests {
    use super::*;

    /// By hand: `cargo test --release -- --ignored --nocapture a_frame`.
    #[test]
    #[ignore = "a measurement"]
    fn a_frame_of_each_look() {
        let words: Vec<(f64, String)> = (0..60).map(|i| (i as f64 * 3.0, format!("A line of the song that is this long, {i}"))).collect();
        let cover: Vec<u32> = (0..COVER * COVER).map(|i| 0xFF00_0000 | (i as u32).wrapping_mul(0x9E37)).collect();
        let n = Now { title: "A title that is quite a bit too long for its room - Remix".into(), artist: "Somebody".into(), playing: true, at: 10.0, len: 180.0, read: Some(Instant::now()), cover: Some(Arc::new(cover)), lyrics: Some(Arc::new(words)), ..Default::default() };
        for (style, name) in STYLES {
            for words in [true, false] {
                let n = Now { lyrics: n.lyrics.clone().filter(|_| words), ..n.clone() };
                let t = Instant::now();
                for _ in 0..500 {
                    crate::draw::give_back(card(style, &n, 1.0, 0).0);
                }
                println!("{name}, words {words}: {:.3} ms", t.elapsed().as_secs_f64() * 2.0);
            }
        }
        let t = Instant::now();
        for _ in 0..500 {
            crate::draw::give_back(lyrics_card(&n, 1.0).0);
        }
        println!("lyrics: {:.3} ms", t.elapsed().as_secs_f64() * 2.0);
        let (w, h, s) = (1920, 1080, 1.5);
        let big: Vec<u32> = (0..720 * 720).map(|i| 0xFF00_0000 | (i as u32).wrapping_mul(0x9E37)).collect();
        let mut t = Instant::now();
        let mut step = |what: &str, times: f64| {
            println!("full screen, {what}: {:.3} ms", t.elapsed().as_secs_f64() * 1000.0 / times);
            t = Instant::now();
        };
        let back = stage_back(&n, w, h);
        step("backdrop", 1.0);
        let still = stage_still(&n, Some((&big, 720)), w, h, s);
        step("cover", 1.0);
        let mut px = stage_base(&back, &still, w, h, 0);
        step("both", 1.0);
        for (what, parts) in [("controls", (true, Words::No)), ("words", (false, Words::All)), ("one line", (false, Words::Line(3, 0, w))), ("its sweep", (false, Words::Line(3, 1100, 1130)))] {
            (0..50).for_each(|_| px = stage(&n, std::mem::take(&mut px), w, h, s, 0, Some(0.5), parts));
            step(what, 50.0);
        }
    }

    #[test]
    fn the_full_screens_moving_parts_stay_in_their_places() {
        let lines: Vec<(f64, String)> = (0..60).map(|i| (i as f64 * 2.0, format!("A line of the song that is longer than most of them are, {i}"))).collect();
        let n = |at: f64| Now { title: "T".into(), playing: true, at, len: 120.0, lyrics: Some(Arc::new(lines.clone())), ..Default::default() };
        for (w, h, s) in [(1920, 1080, 1.5), (1080, 1920, 2.67), (1280, 720, 1.0)] {
            let parts = stage_parts(w, h, s);
            for (i, which) in [(true, Words::No), (false, Words::All)].into_iter().enumerate() {
                for at in [0.0, 21.0, 21.9, 119.0] {
                    let px = stage(&n(at), vec![0xFF00_0000; (w * h) as usize], w, h, s, 0, Some(1.0), which);
                    let r = parts[i];
                    let out = (0..w * h).find(|&p| px[p as usize] != 0xFF00_0000 && !(r.0..r.2).contains(&(p % w)) | !(r.1..r.3).contains(&(p / w)));
                    assert_eq!(out.map(|p| (p % w, p / w)), None, "{w}x{h} part {i} at {at}: {r:?}");
                }
            }
        }
    }

    #[test]
    fn at_rest_drawing_the_line_alone_gives_the_same_picture() {
        let lines: Vec<(f64, String)> = (0..60).map(|i| (i as f64 * 3.0, if i == 8 { String::new() } else { format!("A line of the song that is longer than most of them are, {i}") })).collect();
        let n = |at: f64| Now { title: "T".into(), at, len: 180.0, lyrics: Some(Arc::new(lines.clone())), ..Default::default() };
        // It moves on a little before the next line, and rests soon after.
        assert_eq!([20.8, 21.1, 21.6, 23.95].map(|t| line_at_rest(&n(t))), [None, None, Some(7), None]);
        for (w, h, s) in [(1920, 1080, 1.5), (1080, 1920, 2.67)] {
            let blank = vec![0xFF20_3040; (w * h) as usize];
            for (a, b) in [(21.6, 22.7), (24.6, 25.7)] {
                let mut px = stage(&n(a), blank.clone(), w, h, s, 0, None, (false, Words::All));
                let r = stage_line(w, h, s);
                (r.1..r.3).for_each(|y| px[(y * w + r.0) as usize..(y * w + r.2) as usize].fill(0xFF20_3040));
                let px = stage(&n(b), px, w, h, s, 0, None, (false, Words::Line(line_at_rest(&n(b)).unwrap(), 0, w)));
                assert!(px == stage(&n(b), blank.clone(), w, h, s, 0, None, (false, Words::All)), "{w}x{h} at {b}");
            }
            // Between two frames only the sweep's edge changes, unless the line slides.
            let short: Vec<(f64, String)> = (0..60).map(|i| (i as f64 * 3.0, format!("A line, {i}"))).collect();
            let n = |at: f64| Now { lyrics: Some(Arc::new(short.clone())), ..n(at) };
            for (a, b) in [(21.60, 21.62), (22.0, 22.1), (22.7, 22.72)] {
                let j = line_at_rest(&n(b)).unwrap();
                let (from, to) = (stage_sweep(&n(a), w, h, s, j).unwrap(), stage_sweep(&n(b), w, h, s, j).unwrap());
                assert_eq!((from.2, to.2), (0.0, 0.0));
                let mut px = stage(&n(a), blank.clone(), w, h, s, 0, None, (false, Words::All));
                let r = stage_line(w, h, s);
                let (x, x2) = (from.0.clamp(r.0, r.2), to.1.clamp(r.0, r.2));
                (r.1..r.3).for_each(|y| px[(y * w + x) as usize..(y * w + x2) as usize].fill(0xFF20_3040));
                let px = stage(&n(b), px, w, h, s, 0, None, (false, Words::Line(j, x, x2)));
                assert!(px == stage(&n(b), blank.clone(), w, h, s, 0, None, (false, Words::All)), "{w}x{h}, sweep to {b}");
            }
        }
    }

    #[test]
    fn the_words_and_the_artist_take_turns_softly() {
        // Words at 10, a break at 20, words at 30.
        let n = Now { lyrics: Some(Arc::new(vec![(0.0, String::new()), (10.0, "Words that are sung".to_owned()), (20.0, String::new()), (30.0, "More of them".to_owned())])), ..Default::default() };
        let at = |t: f64| {
            let mut c = Canvas { px: vec![0; 200 * 60], w: 200, h: 60, down: 0, left: 0, seen: (0, i32::MAX) };
            let rest = lyric(&mut c, &Now { at: t, ..n.clone() }, 20.0, 200, 0, 20, 0xFFFFFF, 1.0);
            (rest, c.px.iter().any(|p| *p != 0))
        };
        // Before the first words, and well into them and into the break: one of the two alone.
        assert_eq!((at(5.0), at(15.0), at(25.0)), ((Some((0, 1.0)), false), (None, true), (Some((0, 1.0)), false)));
        // In between: the artist comes from below as the words leave, and leaves upwards.
        let ((come, words), (leave, more)) = (at(20.1), at(30.1));
        assert!(words && come.is_some_and(|r| r.0 > 0 && r.1 > 0.1 && r.1 < 0.9), "{come:?}");
        assert!(more && leave.is_some_and(|r| r.0 < 0 && r.1 > 0.1 && r.1 < 0.9), "{leave:?}");
    }

    #[test]
    fn another_size_of_a_cover_is_known_from_another_cover() {
        let of = |f: &dyn Fn(i32, i32) -> i32| (0..COVER * COVER).map(|i| 0xFF00_0000 | f(i % COVER, i / COVER).clamp(0, 255) as u32 * 0x01_01_01).collect::<Vec<u32>>();
        let one = of(&|x, y| x + y / 2);
        assert!(same_picture(&one, &of(&|x, y| x + y / 2 + (x * 7 + y * 3) % 9 - 4)));
        assert!(!same_picture(&one, &of(&|x, y| 191 - x - y / 2)) && !same_picture(&one, &[]));
    }

    #[test]
    fn a_long_line_slides_under_the_sweep_to_its_end() {
        assert_eq!(slid(200, 300, 150), 0);
        assert_eq!(slid(500, 300, 100), 0);
        assert_eq!(slid(500, 300, 280), 100);
        assert_eq!(slid(500, 300, 500), 200);
    }

    #[test]
    fn lyrics_are_read_in_order() {
        let l = parse_lrc("[ar:x]\n[00:12.50] two\n[00:01.00][00:30.00]one\n");
        assert_eq!(l, [(1.0, "one".to_owned()), (12.5, "two".to_owned()), (30.0, "one".to_owned())]);
    }

    #[test]
    fn a_song_without_words_for_a_while_gets_a_note() {
        let l = |t: f64, w: &str| (t, w.to_owned());
        let made = with_breaks(vec![l(12.0, "one"), l(15.0, ""), l(16.0, "two"), l(40.0, "three"), l(43.0, ""), l(50.0, "four")]);
        // Before the first; not for the second between one and two; in the long gap; where the song
        // has one; after the last.
        assert_eq!(made, [l(0.0, ""), l(12.0, "one"), l(16.0, "two"), l(23.0, ""), l(40.0, "three"), l(43.0, ""), l(50.0, "four"), l(57.0, "")]);
        assert!(with_breaks(Vec::new()).is_empty());
    }

    #[test]
    fn a_pressed_button_dips_and_comes_back_without_a_jump() {
        let mut was = press_scale(0.0);
        assert_eq!(was, 1.0);
        for i in 1..=1000 {
            let k = press_scale(i as f32 / 1000.0);
            assert!((k - was).abs() < 0.01, "{was} {k} at {i}");
            was = k;
        }
        assert!((was - 1.0).abs() < 0.002);
    }

    #[test]
    fn the_volume_dims_only_what_is_there() {
        volume_to(0.5);
        std::thread::sleep(std::time::Duration::from_millis(250));
        let mut c = Canvas { px: vec![0xFF80_8080; 300 * 60], w: 300, h: 60, down: 0, left: 14, seen: (0, i32::MAX) };
        (c.px[0], c.px[1]) = (0, 0x8040_4040);
        volume_overlay(&mut c, 1.0, 0xFFFFFF, 0xFFFFFF);
        assert_eq!(c.px[0], 0);
        assert_eq!(c.px[1] >> 24, 0x80);
        assert!(c.px[1] & 0xFF < 0x40 && c.px[5] & 0xFF < 0x80);
    }

    #[test]
    fn the_only_line_of_a_song_gets_no_note() {
        assert_eq!(with_breaks(vec![(0.0, "No lyrics found".into())]).len(), 1);
    }

    #[test]
    fn the_speaker_s_waves_come_and_go_without_a_jump() {
        let mut at = waves([0.0; 4], 0.1, 1e3);
        assert_eq!(at, [1.0, 0.0, 0.0, 0.0]);
        for _ in 0..60 {
            let next = waves(at, 0.9, 0.016);
            assert!(at.iter().zip(&next).all(|(a, b)| b >= a && b - a < 0.25));
            at = next;
        }
        assert_eq!(at, [1.0, 1.0, 1.0, 0.0]);
        assert_eq!(waves(at, 0.0, 1e3), [0.0, 0.0, 0.0, 1.0]);
        // The glyphs lie on each other: each has all of the one before it.
        let g = SPEAKER.map(|g| line_mask(g, font(20.0, 400, true), false));
        let ink = |m: &Mask| m.a.iter().map(|v| *v as u32).sum::<u32>() as f32;
        for (a, b) in [(0, 1), (1, 2), (2, 3), (0, 4)] {
            let lost = ink(&beyond(&g[a], &g[b])) / ink(&g[a]);
            assert!(lost < 0.35, "{a} {b}: {lost}");
        }
    }

    #[test]
    fn the_lyrics_rest_between_two_lines_only() {
        let lines: Vec<(f64, String)> = [(1.0, "a"), (20.0, "b"), (21.0, "")].iter().map(|l| (l.0, l.1.to_owned())).collect();
        let at = |t: f64| Now { at: t, lyrics: Some(Arc::new(lines.clone())), ..Default::default() };
        assert_eq!(lyrics_rest(&at(0.0), false), None);
        assert_eq!(lyrics_rest(&at(3.0), false), None);
        assert_eq!(lyrics_rest(&at(8.0), false), Some(1000));
        assert_eq!(lyrics_rest(&at(19.5), false), Some(500));
        assert_eq!(lyrics_rest(&at(19.8), true), None);
        assert_eq!(lyrics_rest(&at(30.0), false), Some(1000));
        assert_eq!(lyrics_rest(&at(30.0), true), None);
    }

    #[test]
    fn the_lines_move_on_without_a_jump() {
        let lines: Vec<(f64, String)> = [1.0, 4.0, 4.3, 9.0].iter().map(|&t| (t, "x".to_owned())).collect();
        assert_eq!(scrolled(&lines, 0.0), -1.0);
        assert_eq!(scrolled(&lines, 3.0), 0.0);
        assert_eq!(scrolled(&lines, 8.0), 2.0);
        let mut was = scrolled(&lines, 0.0);
        for i in 0..10_000 {
            let now = scrolled(&lines, i as f64 / 1000.0);
            assert!(now >= was - 1e-5 && now - was < 0.03, "{was} {now} at {i} ms");
            was = now;
        }
    }

    #[test]
    fn the_still_layer_lies_over_the_backdrop_lifted() {
        let back = vec![0xFF10_2030u32; 4];
        // 2 x 2: a white pixel top left, half a white one (premultiplied) top right, nothing below.
        let still = vec![0xFFFF_FFFF, 0x8080_8080, 0, 0];
        assert_eq!(stage_base(&back, &still, 2, 2, 0), [0xFFFF_FFFF, 0xFF87_8F97, 0xFF10_2030, 0xFF10_2030]);
        // One row lower: the top row is the backdrop, the white is below.
        assert_eq!(stage_base(&back, &still, 2, 2, 1)[..3], [0xFF10_2030, 0xFF10_2030, 0xFFFF_FFFF]);
    }

    #[test]
    fn the_buttons_are_where_they_are_drawn() {
        assert_eq!(hit(Style::Standard, 228.0, 102.0), Some(Button::Play));
        assert_eq!(hit(Style::Vinyl, 182.0, 102.0), Some(Button::Previous));
        assert_eq!(hit(Style::Compact, 312.0, 34.0), Some(Button::Next));
        assert_eq!(hit(Style::Compact, 272.0, 34.0), Some(Button::Play));
        assert_eq!(hit(Style::Large, 134.0, 314.0), Some(Button::Seek(0.5)));
        assert!(hit(Style::Standard, 60.0, 60.0).is_none());
        assert_eq!(clock(83.4), "1:23");
        // BatteryHub is told of every one of them, beside the grip's room too.
        for (style, x, y) in [(Style::Standard, 228, 102), (Style::Large, 134, 314), (Style::Compact, 318, 34)] {
            assert!(card_areas(style, 1.0, 14).iter().any(|r| (r[0]..r[2]).contains(&(x + 14)) && (r[1]..r[3]).contains(&y)));
        }
    }
}

// ---- what plays ---------------------------------------------------------------------------
/// Side of the decoded cover (px).
pub const COVER: i32 = 128;

#[derive(Clone, Default)]
pub struct Now {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// Position and length in seconds, and when the position was so.
    pub at: f64,
    pub len: f64,
    pub read: Option<Instant>,
    /// COVER x COVER, opaque 0xAARRGGBB.
    pub cover: Option<Arc<Vec<u32>>>,
    /// The cover as the player gave it: the full screen decodes it big.
    pub cover_file: Option<Arc<Vec<u8>>>,
    /// The words of the song, (second, line), in order (LRC).
    pub lyrics: Option<Arc<Vec<(f64, String)>>>,
    /// When play turned into pause or back: the icon changes shape over a moment.
    pub flipped: Option<Instant>,
    /// The button pressed last (0 previous, 1 play, 2 next) and when: it answers with a small animation.
    pub pressed: Option<(u8, Instant)>,
}

/// The player's volume as last changed from the widget (0..1), the level shown before it, when
/// the bars came up and when the volume last changed: shown as bars for a moment.
pub static VOLUME: Mutex<Option<(f32, f32, Instant, Instant)>> = Mutex::new(None);
pub const VOLUME_SECS: f32 = 1.7;

/// A new volume: the bars already up stay up and move to it.
pub fn volume_to(level: f32) {
    let mut v = VOLUME.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    *v = Some(match *v {
        Some((to, from, first, last)) if last.elapsed().as_secs_f32() < VOLUME_SECS => (level, shown_level(to, from, last), first, now),
        _ => (level, level, now, now),
    });
}

fn shown_level(to: f32, from: f32, last: Instant) -> f32 {
    let t = (last.elapsed().as_secs_f32() / 0.16).clamp(0.0, 1.0);
    from + (to - from) * (1.0 - (1.0 - t).powi(3))
}

/// The player's volume as last heard, shown or not.
pub fn volume_level() -> Option<f32> {
    VOLUME.lock().unwrap_or_else(|e| e.into_inner()).map(|v| v.0)
}

/// The volume bars still showing: the level shown now, seconds since they came up and since the
/// last change.
pub fn volume_shown() -> Option<(f32, f32, f32)> {
    let (to, from, first, last) = (*VOLUME.lock().unwrap_or_else(|e| e.into_inner()))?;
    let age = last.elapsed().as_secs_f32();
    (age < VOLUME_SECS).then(|| (shown_level(to, from, last), first.elapsed().as_secs_f32(), age))
}

/// The speaker alone, with one, two and three waves, and muted.
const SPEAKER: [&str; 5] = ["\u{E992}", "\u{E993}", "\u{E994}", "\u{E995}", "\u{E74F}"];

/// How far each wave of the speaker (and the cross of the muted one) is out: on its way to what the
/// level asks for, `secs` after the last frame.
fn waves(at: [f32; 4], level: f32, secs: f32) -> [f32; 4] {
    let on = [level > 0.001, level >= 0.34, level >= 0.67, level <= 0.001];
    std::array::from_fn(|i| {
        let to = if on[i] { 1.0 } else { 0.0 };
        let v = to + (at[i] - to) * (-secs * 14.0).exp();
        if (v - to).abs() < 0.01 { to } else { v }
    })
}

/// What `more` covers and `less` does not, both from the same left top corner.
fn beyond(more: &Mask, less: &Mask) -> Mask {
    let at = |x: i32, y: i32| if x < less.w && y < less.h { less.a[(y * less.w + x) as usize] } else { 0 };
    Mask { w: more.w, h: more.h, a: more.a.iter().enumerate().map(|(i, m)| m.saturating_sub(at(i as i32 % more.w, i as i32 / more.w))).collect() }
}

/// The speaker of the volume: its waves come out of it one by one and go back in, each by itself.
#[allow(clippy::too_many_arguments)]
fn speaker(c: &mut Canvas, size: f32, x: i32, y: i32, level: f32, s: f32, fg: u32, k: f32) {
    thread_local! {
        static WAVES: std::cell::Cell<Option<([f32; 4], Instant)>> = const { std::cell::Cell::new(None) };
    }
    let now = Instant::now();
    // After a while out of sight it starts as it should look, without an animation.
    let out = match WAVES.get() {
        Some((at, t)) if now.duration_since(t).as_secs_f32() < 0.5 => waves(at, level, now.duration_since(t).as_secs_f32()),
        _ => waves([0.0; 4], level, 1e3),
    };
    WAVES.set(Some((out, now)));
    let glyphs = SPEAKER.map(|g| line_mask(g, font(size, 400, true), false));
    c.text(&glyphs[0], x, y, fg, k);
    for (i, &o) in out.iter().enumerate() {
        // Only what this glyph has more than the one before it: the wave, or the cross.
        let (more, less) = (&glyphs[i + 1], &glyphs[if i == 3 { 0 } else { i }]);
        if o > 0.0 {
            let part = beyond(more, less);
            c.text_moving(&part, x as f32 - (1.0 - o) * 3.0 * s, y as f32, 1.0, fg, (0.0, o * k), f32::MAX, 0.0, 1e4);
        }
    }
}

/// Over the widget: a dark pill with a speaker and ten bars, small to large, as many lit as the
/// volume (the last one partly). It rises in once and stays while the wheel turns; the bars go
/// up and down with the level.
fn volume_overlay(c: &mut Canvas, s: f32, fg: u32, tint: u32) {
    let Some((level, since, age)) = volume_shown() else { return };
    let ease = |t: f32| 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3);
    let k = ease(since / 0.2) * ease((VOLUME_SECS - age) / 0.35);
    let (w, h) = (c.w - c.left, c.h - c.down);
    // What is drawn dims a little behind it: never past the widget's own shape.
    let keep = ((1.0 - 0.35 * k) * 256.0) as u32;
    for p in c.px.iter_mut() {
        *p = (*p & 0xFF00_0000) | (0..3).fold(0, |v, i| v | (((*p >> (8 * i)) & 0xFF) * keep >> 8) << (8 * i));
    }
    let (bw, gap) = ((3.5 * s).round().max(2.0) as i32, (2.5 * s).round().max(1.0) as i32);
    let ph = ((h as f32 * 0.74).min(30.0 * s) as i32).max(12);
    let icon = line_mask(SPEAKER[3], font(ph as f32 * 0.5, 400, true), false);
    let bars_w = 10 * bw + 9 * gap;
    let pw = icon.w + bars_w + ph * 2 / 3 + (6.0 * s) as i32;
    let rise = ((1.0 - ease(since / 0.25)) * 6.0 * s) as i32;
    let (px0, py0) = ((w - pw) / 2, (h - ph) / 2 + rise);
    c.round(px0, py0, pw, ph, ph as f32 / 2.0, 0.94 * k, |_, _| 0x1C1C22);
    c.round(px0, py0, pw, ph, ph as f32 / 2.0, 0.07 * k, |_, _| 0xFFFFFF);
    let ix = px0 + ph / 3;
    speaker(c, ph as f32 * 0.5, ix, py0 + (ph - icon.h) / 2, level, s, fg, k);
    let tall = ph as f32 * 0.56;
    let (x0, base) = (ix + icon.w + (6.0 * s) as i32, py0 + ph / 2 + (tall / 2.0) as i32);
    for i in 0..10 {
        let up = ease((since * 1000.0 - i as f32 * 18.0) / 180.0);
        let bh = ((tall * (0.25 + 0.75 * i as f32 / 9.0) * up) as i32).max(bw);
        let lit = (level * 10.0 - i as f32).clamp(0.0, 1.0);
        let bx = x0 + i * (bw + gap);
        c.round(bx, base - bh, bw, bh, bw as f32 / 2.0, k * 0.2, |_, _| fg);
        if lit > 0.0 {
            c.round(bx, base - bh, bw, bh, bw as f32 / 2.0, k * lit, |_, _| tint);
        }
    }
}

/// How long a pressed button's animation takes.
pub const PRESS_SECS: f32 = 0.45;

fn button_id(b: Button) -> u8 {
    match b {
        Button::Previous => 0,
        Button::Next => 2,
        _ => 1,
    }
}

/// How far `b`'s animation has got (0 to 1), if it is running.
fn press_of(n: &Now, b: Button) -> Option<f32> {
    n.pressed.filter(|p| p.0 == button_id(b)).map(|p| p.1.elapsed().as_secs_f32() / PRESS_SECS).filter(|k| *k < 1.0)
}

/// The size a button has while it answers a press, `t` 0 to 1: it gives way softly, then springs
/// back a little past its size.
fn press_scale(t: f32) -> f32 {
    const DOWN: f32 = 0.22;
    if t < DOWN {
        let u = t / DOWN;
        return 1.0 - 0.18 * u * u * (3.0 - 2.0 * u);
    }
    let u = (t - DOWN) / (1.0 - DOWN);
    1.0 - 0.18 * (-5.5 * u).exp() * (8.5 * u).cos() * (1.0 - u * u * u)
}

/// A button, all three alike: the middle `cx`, `cy`, a disc of radius `r` (`solid`: white with a
/// dark icon; else `disc` is how strong it is) and the icon `size` px. Pressed, all of it dips and
/// springs back as one, a light opens behind it, and the arrows give a push their way.
#[allow(clippy::too_many_arguments)]
fn button(c: &mut Canvas, n: &Now, b: Button, cx: f32, cy: f32, r: f32, size: f32, solid: bool, disc: f32, fg: u32) {
    let t = press_of(n, b);
    let k = t.map_or(1.0, press_scale);
    let mut cx = cx;
    if let Some(t) = t {
        let open = 1.0 - (1.0 - t).powi(3);
        c.disc(cx, cy, r * (0.8 + 0.3 * open), fg, 0.24 * (1.0 - t) * (t / 0.1).min(1.0));
        cx += 0.16 * r * (std::f32::consts::PI * open).sin() * (button_id(b) as f32 - 1.0);
    }
    if solid || disc > 0.0 {
        c.disc(cx, cy, r * k, fg, if solid { 0.96 } else { disc });
    }
    let ink = if solid { 0x141418 } else { fg };
    if b == Button::Play {
        play_icon(c, n, cx, cy, size * 1.15 * k, ink, 1.0);
        return;
    }
    // One picture of the glyph, made smaller and larger: its own sizes are whole pixels and jump.
    let m = mask(glyph_of(b, n), font(size, 400, true), false);
    let (mut x0, mut y0, mut x1, mut y1) = (m.w, m.h, 0, 0);
    for (i, _) in m.a.iter().enumerate().filter(|p| *p.1 > 60) {
        let (x, y) = (i as i32 % m.w, i as i32 / m.w);
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
    }
    // By what is seen of it, not by the room the font leaves round it.
    let (x, y) = (cx - (x0 + x1) as f32 / 2.0 * k, cy - (y0 + y1) as f32 / 2.0 * k);
    let (x, y) = if t.is_none() { (x.round(), y.round()) } else { (x, y) };
    c.text_moving(&m, x, y, k, ink, (0.0, 1.0), f32::MAX, 0.0, 1e4);
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Style {
    Compact,
    Standard,
    Large,
    Vinyl,
}

/// The looks, as the settings list them (BatteryHub translates the names).
pub const STYLES: [(Style, &str); 4] = [(Style::Compact, "Compact"), (Style::Standard, "Standard"), (Style::Large, "Large"), (Style::Vinyl, "Vinyl")];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Button {
    Previous,
    Play,
    Next,
    /// To this share of the track.
    Seek(f32),
}


/// Whether two covers (COVER x COVER) show the same picture: another size or file of it does.
pub fn same_picture(a: &[u32], b: &[u32]) -> bool {
    const PART: usize = COVER as usize / 8;
    let parts = |px: &[u32]| {
        let mut sum = [0i32; 8 * 8 * 3];
        for (i, p) in px.iter().take((COVER * COVER) as usize).enumerate() {
            let at = i / COVER as usize / PART * 8 + i % COVER as usize / PART;
            (0..3).for_each(|k| sum[at * 3 + k] += (p >> (8 * k) & 0xFF) as i32);
        }
        sum.map(|v| v / (PART * PART) as i32)
    };
    a.len() == b.len() && parts(a).iter().zip(parts(b)).map(|(a, b)| (a - b).abs()).sum::<i32>() < 12 * 8 * 8 * 3
}

/// A cover's bytes (any image) as COVER x COVER pixels.
pub fn cover_of(bytes: &[u8]) -> windows::core::Result<Vec<u32>> {
    cover_sized(bytes, COVER)
}

fn decoder_of(bytes: &[u8]) -> windows::core::Result<windows::Graphics::Imaging::BitmapDecoder> {
    use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(bytes)?;
    writer.StoreAsync()?.join()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    windows::Graphics::Imaging::BitmapDecoder::CreateAsync(&stream)?.join()
}

/// How wide a cover is as the player gives it.
pub fn width_of(bytes: &[u8]) -> windows::core::Result<u32> {
    decoder_of(bytes)?.PixelWidth()
}

/// A cover's bytes as `side` x `side` pixels (the middle square of it).
pub fn cover_sized(bytes: &[u8], side_px: i32) -> windows::core::Result<Vec<u32>> {
    let cover = side_px;
    use windows::Graphics::Imaging::*;
    let decoder = decoder_of(bytes)?;
    let (w, h) = (decoder.PixelWidth()?, decoder.PixelHeight()?);
    let side = w.min(h).max(1);
    let k = cover as f64 / side as f64;
    let (sw, sh) = ((w as f64 * k).round() as u32, (h as f64 * k).round() as u32);
    let t = BitmapTransform::new()?;
    t.SetScaledWidth(sw.max(cover as u32))?;
    t.SetScaledHeight(sh.max(cover as u32))?;
    // Made larger, Fant leaves squares.
    t.SetInterpolationMode(if k > 1.0 { BitmapInterpolationMode::Cubic } else { BitmapInterpolationMode::Fant })?;
    t.SetBounds(BitmapBounds { X: (sw.max(cover as u32) - cover as u32) / 2, Y: (sh.max(cover as u32) - cover as u32) / 2, Width: cover as u32, Height: cover as u32 })?;
    let data = decoder.GetPixelDataTransformedAsync(BitmapPixelFormat::Bgra8, BitmapAlphaMode::Ignore, &t, ExifOrientationMode::IgnoreExifOrientation, ColorManagementMode::DoNotColorManage)?.join()?.DetachPixelData()?;
    if data.len() < (cover * cover * 4) as usize {
        return Err(windows::core::Error::empty());
    }
    Ok(data.chunks_exact(4).take((cover * cover) as usize).map(|p| 0xFF00_0000 | (p[2] as u32) << 16 | (p[1] as u32) << 8 | p[0] as u32).collect())
}
