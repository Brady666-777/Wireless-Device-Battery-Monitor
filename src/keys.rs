//! The picture of a keyboard: where its keys are, what stands on them and how they look. It only
//! draws what it is given and registers where the keys are; what a key does stays with the caller.
//!
//! Mapping and lighting follow the device profile. Key Test uses a full-size
//! reference layout because a Windows scan code identifies a key, not a physical slot.
use super::wave75::{self as wave, POSITIONS};
use super::*;
use std::sync::OnceLock;

/// The Fn key: it stays inside the keyboard and has no HID usage.
pub(super) const FN: u16 = 0;
/// "Does here what it does in the layer below."
pub(super) const TRANSPARENT: u16 = 1;

/// One physical key. Places and sizes are in widths of a letter key, from the upper left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Cap {
    /// Its place in the keyboard's memory; its number in the picture where nothing can be set.
    pub slot: u8,
    /// What is printed on it, as a HID usage.
    pub code: u16,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The keys of a keyboard and the size of the field they are on.
pub(super) struct Layout {
    pub width: f32,
    pub height: f32,
    pub caps: Vec<Cap>,
}

impl Layout {
    fn of(caps: Vec<Cap>) -> Self {
        let far = |end: fn(&Cap) -> f32| caps.iter().map(end).fold(0.0, f32::max);
        Layout { width: far(|k| k.x + k.w), height: far(|k| k.y + k.h), caps }
    }

    /// PMO / WOBKEY Wave 75, as its VIA definition (res/Wave75-RGB.json) describes it.
    pub(super) fn wave75() -> &'static Layout {
        static WAVE: OnceLock<Layout> = OnceLock::new();
        // The keys of each row from left to right: printed usages, and the gaps before some of them.
        const CODES: [&[u16]; 6] = [
            &[41, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 76],
            &[53, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 45, 46, 42, 74],
            &[43, 20, 26, 8, 21, 23, 28, 24, 12, 18, 19, 47, 48, 49, 75],
            &[57, 4, 22, 7, 9, 10, 11, 13, 14, 15, 51, 52, 40, 78],
            &[225, 29, 27, 6, 25, 5, 17, 16, 54, 55, 56, 229, 82],
            &[224, 227, 226, 44, 230, FN, 80, 81, 79],
        ];
        WAVE.get_or_init(|| {
            let mut caps = Vec::new();
            for (r, (slots, codes)) in POSITIONS.iter().zip(CODES).enumerate() {
                let y = r as f32 + if r > 0 { 0.25 } else { 0.0 };
                let mut x = 0.0;
                for (i, (&slot, &code)) in slots.iter().zip(codes).enumerate() {
                    x += match (r, i) {
                        (0, 1 | 5 | 9 | 13) => 0.25,
                        (5, 6) => 0.5,
                        _ => 0.0,
                    };
                    let w = if code == 229 { 1.75 } else { usual_width(code) };
                    caps.push(Cap { slot, code, x, y, w, h: 1.0 });
                    x += w;
                }
            }
            Layout::of(caps)
        })
    }

    /// Full-size ANSI reference for Key Test. Its slots are not device addresses.
    pub(super) fn full_size() -> &'static Layout {
        static FULL: OnceLock<Layout> = OnceLock::new();
        const ROWS: [(f32, f32, &[u16]); 18] = [
            (0.0, 0.0, &[41]),
            (2.0, 0.0, &[58, 59, 60, 61]),
            (6.5, 0.0, &[62, 63, 64, 65]),
            (11.0, 0.0, &[66, 67, 68, 69]),
            (15.5, 0.0, &[70, 71, 72]),
            (0.0, 1.375, &[53, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 45, 46, 42]),
            (15.5, 1.375, &[73, 74, 75]),
            (19.0, 1.375, &[83, 84, 85, 86]),
            (0.0, 2.375, &[43, 20, 26, 8, 21, 23, 28, 24, 12, 18, 19, 47, 48, 49]),
            (15.5, 2.375, &[76, 77, 78]),
            (19.0, 2.375, &[95, 96, 97, 87]),
            (0.0, 3.375, &[57, 4, 22, 7, 9, 10, 11, 13, 14, 15, 51, 52, 40]),
            (19.0, 3.375, &[92, 93, 94]),
            (0.0, 4.375, &[225, 29, 27, 6, 25, 5, 17, 16, 54, 55, 56, 229]),
            (16.5, 4.375, &[82]),
            (19.0, 4.375, &[89, 90, 91, 88]),
            (0.0, 5.375, &[224, 227, 226, 44, 230, 231, 101, 228]),
            (15.5, 5.375, &[80, 81, 79, 98, 99]),
        ];
        FULL.get_or_init(|| {
            let mut caps = Vec::new();
            for (from, y, codes) in ROWS {
                let mut x = from;
                for &code in codes {
                    // Right of the arrows the number pad begins.
                    x = if code == 98 { 19.0 } else { x };
                    let w = usual_width(code);
                    caps.push(Cap { slot: caps.len() as u8, code, x, y, w, h: if matches!(code, 87 | 88) { 2.0 } else { 1.0 } });
                    x += w;
                }
            }
            Layout::of(caps)
        })
    }
}

/// How wide the key with this usage is on a usual ANSI keyboard.
fn usual_width(code: u16) -> f32 {
    match code {
        42 | 98 => 2.0,
        43 | 49 => 1.5,
        57 => 1.75,
        40 | 225 => 2.25,
        229 => 2.75,
        44 => 6.25,
        FN | 101 | 224 | 226..=228 | 230 | 231 => 1.25,
        _ => 1.0,
    }
}

/// The Windows scan code of a HID usage, with 0x100 for an extended key as in WM_KEYDOWN.
pub(super) fn scan(code: u16) -> Option<u16> {
    // Usages 4 to 101 in order.
    const PLAIN: [u16; 98] = [
        30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44, // A to Z
        2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 28, 1, 14, 15, 57, 12, 13, 26, 27, 43, 43, 39, 40, 41, 51, 52, 53, 58, // 1 to Caps Lock
        59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 87, 88, 0x137, 70, 69, 0x152, 0x147, 0x149, 0x153, 0x14F, 0x151, // F1 to Page Down
        0x14D, 0x14B, 0x150, 0x148, 0x145, 0x135, 55, 74, 78, 0x11C, 79, 80, 81, 75, 76, 77, 71, 72, 73, 82, 83, // the arrows, the number pad
        86, 0x15D,
    ];
    const MODIFIERS: [u16; 8] = [29, 42, 56, 0x15B, 0x11D, 54, 0x138, 0x15C];
    match code {
        4..=101 => Some(PLAIN[code as usize - 4]),
        224..=231 => Some(MODIFIERS[code as usize - 224]),
        _ => None,
    }
}

/// What stands on a key: a sign, or a text with a shorter one for a narrow key.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Legend {
    pub text: String,
    pub short: &'static str,
    pub icon: Option<char>,
}

impl Legend {
    /// A letter, a digit or a sign: these are a little larger than words.
    fn single(&self) -> bool {
        self.icon.is_none() && self.text.chars().count() == 1
    }
}

/// The text (and a short one) and the sign for a key code of QMK, which VIA keyboards store.
/// Codes without a common name are shown as they are.
pub(super) fn legend(code: u16) -> Legend {
    let of = |text: &str, short: &'static str| Legend { text: text.into(), short, icon: None };
    let sign = |text: &str, icon: char| Legend { text: text.into(), short: "", icon: Some(icon) };
    let layer = code & 0x1F;
    match code {
        FN => Legend::default(),
        TRANSPARENT => of("\u{25BD}", ""),
        4..=29 => of(&char::from(b'A' + (code - 4) as u8).to_string(), ""),
        30..=38 => of(&(code - 29).to_string(), ""),
        39 | 98 => of("0", ""),
        40 => of("Enter", "Ent"),
        41 => of("Esc", ""),
        42 => sign("Backspace", '\u{E750}'),
        43 => of("Tab", ""),
        44 => of("Space", "Spc"),
        45..=56 => of(["-", "=", "[", "]", "\\", "#", ";", "'", "`", ",", ".", "/"][code as usize - 45], ""),
        57 => of("Caps", ""),
        58..=69 => of(&format!("F{}", code - 57), ""),
        70 => of("PrtSc", "Prt"),
        71 => of("ScrLk", "Scr"),
        72 => of("Pause", "Pau"),
        73 => of("Ins", ""),
        74 => of("Home", "Hm"),
        75 => of("PgUp", "Pg\u{2191}"),
        76 => of("Del", ""),
        77 => of("End", ""),
        78 => of("PgDn", "Pg\u{2193}"),
        79 => sign("\u{2192}", '\u{E72A}'),
        80 => sign("\u{2190}", '\u{E72B}'),
        81 => sign("\u{2193}", '\u{E74B}'),
        82 => sign("\u{2191}", '\u{E74A}'),
        83 => of("Num", ""),
        84..=87 => of(["/", "\u{D7}", "\u{2212}", "+"][code as usize - 84], ""),
        88 => sign("Enter", '\u{E751}'),
        89..=97 => of(&(code - 88).to_string(), ""),
        99 => of(".", ""),
        100 => of("\\", ""),
        101 => sign("Menu", '\u{E700}'),
        104..=115 => of(&format!("F{}", code - 91), ""),
        // Key combinations: Ctrl is 0x100, Win 0x800, Win and Shift 0xA00.
        0x0104 => sign("Ctrl A", '\u{E8B3}'),
        0x0106 => sign("Ctrl C", '\u{E8C8}'),
        0x0119 => sign("Ctrl V", '\u{E77F}'),
        0x011B => sign("Ctrl X", '\u{E8C6}'),
        0x011C => sign("Ctrl Y", '\u{E7A6}'),
        0x011D => sign("Ctrl Z", '\u{E7A7}'),
        0x080F => sign("Win L", '\u{E72E}'),
        0x0A16 => sign("Win Shift S", '\u{E722}'),
        0xA6 => sign("Sleep", '\u{E708}'),
        0xB6 => sign("WWW \u{2190}", '\u{E72B}'),
        0xB7 => sign("WWW \u{2192}", '\u{E72A}'),
        0xB9 => sign("WWW \u{21BB}", '\u{E72C}'),
        0xD1 => of("Click L", "L"),
        0xD2 => of("Click R", "R"),
        0xD9 => of("Wheel \u{2191}", "Wh\u{2191}"),
        0xDA => of("Wheel \u{2193}", "Wh\u{2193}"),
        0xA8 => sign("Mute", '\u{E74F}'),
        0xA9 => sign("Volume +", '\u{E995}'),
        0xAA => sign("Volume \u{2212}", '\u{E993}'),
        0xAB => sign("Next track", '\u{E893}'),
        0xAC => sign("Previous track", '\u{E892}'),
        0xAD => sign("Stop", '\u{E71A}'),
        0xAE => sign("Play", '\u{E768}'),
        0xAF => of("Media", "Med"),
        0xB1 => sign("Mail", '\u{E715}'),
        0xB2 => sign("Calculator", '\u{E8EF}'),
        0xB3 => of("My PC", "PC"),
        0xB4 => sign("Search", '\u{E721}'),
        0xB5 => sign("WWW", '\u{E80F}'),
        0xBD => of("Bright +", "Br+"),
        0xBE => of("Bright \u{2212}", "Br\u{2212}"),
        224 | 228 => of("Ctrl", "Ctl"),
        225 | 229 => of("Shift", "Sft"),
        226 | 230 => of("Alt", ""),
        227 | 231 => of("Win", ""),
        0x5200..=0x521F => of(&format!("TO {layer}"), ""),
        0x5220..=0x523F => of(&format!("MO {layer}"), ""),
        0x5240..=0x525F => of(&format!("DF {layer}"), ""),
        0x5260..=0x527F => of(&format!("TG {layer}"), ""),
        0x5280..=0x529F => of(&format!("OSL {layer}"), ""),
        0x52C0..=0x52DF => of(&format!("TT {layer}"), ""),
        0x7700..=0x777F => of(&format!("M{}", code - 0x7700), ""),
        0x7820..=0x782A => {
            const RGB: [(&str, &str); 11] = [
                ("RGB", ""), ("Mode +", "Md+"), ("Mode \u{2212}", "Md\u{2212}"), ("Hue +", "Hu+"), ("Hue \u{2212}", "Hu\u{2212}"), ("Sat +", "Sa+"),
                ("Sat \u{2212}", "Sa\u{2212}"), ("Bri +", "Br+"), ("Bri \u{2212}", "Br\u{2212}"), ("Spd +", "Sp+"), ("Spd \u{2212}", "Sp\u{2212}"),
            ];
            let (text, short) = RGB[code as usize - 0x7820];
            of(text, short)
        }
        _ => of(&wave::custom(code).map_or_else(|| format!("{code:04X}"), str::to_string), ""),
    }
}

/// The name of a key in a sentence or a list, where left and right and the number pad matter.
pub(super) fn name(code: u16) -> String {
    const SIGNS: [&str; 12] = ["Minus", "Equals", "Left bracket", "Right bracket", "Backslash", "Hash", "Semicolon", "Apostrophe", "Grave accent", "Comma", "Period", "Slash"];
    const AROUND: [&str; 14] = [
        "Print Screen", "Scroll Lock", "Pause", "Insert", "Home", "Page Up", "Delete", "End", "Page Down", "Right arrow", "Left arrow", "Down arrow", "Up arrow", "Num Lock",
    ];
    let text = legend(code).text;
    match code {
        FN => "Fn".into(),
        41 => "Escape".into(),
        45..=56 => SIGNS[usize::from(code - 45)].into(),
        57 => "Caps Lock".into(),
        70..=83 => AROUND[usize::from(code - 70)].into(),
        84..=99 => format!("Numpad {text}"),
        224..=227 => format!("Left {text}"),
        228..=231 => format!("Right {text}"),
        _ => text,
    }
}

/// The state a key is shown in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Mark {
    #[default]
    Usual,
    /// Has nothing of its own here.
    Faint,
    /// Was pressed before.
    Seen,
    /// A fast release and re-press was observed in Key Test.
    Repeated,
    Suspect,
    NormalGap,
    /// Is selected, or held down.
    Chosen,
}

/// What a key of the picture shows, and the hit area it has.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Shown {
    pub legend: Legend,
    pub mark: Mark,
    /// Does something else than what is printed on it.
    pub changed: bool,
    /// Its function is on the way to the keyboard, which has not confirmed it yet.
    pub saving: bool,
    pub id: Option<u32>,
}

/// The light below the keys, as the picture has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lamp {
    /// Not a matter of this picture.
    Unseen,
    Off,
    /// At its brightest, in this colour.
    Lit(COLORREF),
}

/// Everything the picture depends on: while it stays the same, the picture is not drawn again.
#[derive(PartialEq)]
pub(super) struct Seal {
    lamp: Lamp,
    theme: (&'static str, COLORREF, bool),
    scale: u32,
    width: (i32, i32),
    hover: Option<u32>,
    layout: (usize, usize),
    shown: Vec<Shown>,
}

/// Sizes of the picture in a panel `panel_w` px wide, `width` of it for the keyboard.
struct Measures {
    /// Between the frame and the keys, and between two keys.
    pad: i32,
    gap: i32,
    /// Width (and height) of a letter key with its gap.
    unit: f32,
    height: i32,
}

pub(super) fn tester_height(panel_w: i32, width: i32, s: f32) -> i32 {
    Measures::new(Layout::full_size(), panel_w, width, s).height
}

impl Measures {
    fn new(layout: &Layout, panel_w: i32, width: i32, s: f32) -> Self {
        // The design measures in hundredths of the panel; keyboards with a number pad are denser.
        let part = panel_w as f32 / s / 100.0;
        let gap = if layout.width > 18.0 { (0.42 * part).clamp(1.5, 3.5) } else { (0.52 * part).clamp(2.0, 4.0) };
        let pad = ((1.4 * part).clamp(4.0, 11.0) * s).round() as i32 + 1;
        let unit = ((width - 2 * pad) as f32 / layout.width).max(1.0);
        Measures { pad, gap: ((gap * s).round() as i32).max(1), unit, height: (unit * layout.height).round() as i32 + 2 * pad }
    }

    /// Where a key lies on the keyboard. Both edges are rounded alike, so that the gaps between
    /// keys are the same everywhere and no two keys ever overlap.
    fn place(&self, cap: &Cap) -> RECT {
        let at = |v: f32| (v * self.unit).round() as i32;
        let half = self.gap / 2;
        let from = |v: f32| self.pad + at(v) + half;
        let to = |v: f32| self.pad + at(v) - (self.gap - half);
        RECT { left: from(cap.x), top: from(cap.y), right: to(cap.x + cap.w), bottom: to(cap.y + cap.h) }
    }
}

impl Dash {
    /// Draws the keyboard `width` px wide from (x, y), in a panel `panel_w` px wide. `shown` has
    /// what each key of `layout` shows. Returns where the keyboard ends.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_keys(&mut self, b: &mut Buffer, (x, y): (i32, i32), width: i32, panel_w: i32, layout: &Layout, shown: &[Shown]) -> i32 {
        let m = Measures::new(layout, panel_w, width, self.s);
        let kept = self.picture.take();
        self.picture = self.keys_picture(kept, &m, (width, panel_w), layout, shown, Lamp::Unseen);
        if let Some((_, picture)) = &self.picture {
            let (w, h) = picture.size();
            b.draw_part(picture, (0, 0), rect(x, y, w, h), 1.0);
        }
        for (cap, shown) in layout.caps.iter().zip(shown) {
            if let Some(id) = shown.id {
                self.hits.add(gui::offset(m.place(cap), x, y), id);
            }
        }
        y + m.height
    }

    /// The same keys at the same place with their light on, `strength` (0..1) of it. Two pictures,
    /// dark and fully lit, lie over each other: a change of the strength draws no key anew.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_lit_keys(&mut self, b: &mut Buffer, (x, y): (i32, i32), width: i32, panel_w: i32, layout: &Layout, shown: &[Shown], light: COLORREF, strength: f32) -> i32 {
        let m = Measures::new(layout, panel_w, width, self.s);
        let (dark, lit) = (self.picture.take(), self.lit_picture.take());
        self.picture = self.keys_picture(dark, &m, (width, panel_w), layout, shown, Lamp::Off);
        self.lit_picture = self.keys_picture(lit, &m, (width, panel_w), layout, shown, Lamp::Lit(light));
        let whole = self.picture.as_ref().map_or((0, 0), |(_, picture)| picture.size());
        self.blend_keys(b, (0, 0), rect(x, y, whole.0, whole.1), strength);
        y + m.height
    }

    /// The part of the lit keys from `from` on into `to`.
    pub(super) fn blend_keys(&self, b: &mut Buffer, from: (i32, i32), to: RECT, strength: f32) {
        let (Some((_, dark)), Some((_, lit))) = (&self.picture, &self.lit_picture) else { return };
        if strength < 1.0 {
            b.draw_part(dark, from, to, 1.0);
        }
        if strength > 0.0 {
            b.draw_part(lit, from, to, strength);
        }
    }

    /// The picture that is kept, if it still shows this, else a new one.
    fn keys_picture(&mut self, kept: Option<(Seal, Buffer)>, m: &Measures, (width, panel_w): (i32, i32), layout: &Layout, shown: &[Shown], lamp: Lamp) -> Option<(Seal, Buffer)> {
        let t = self.theme;
        let whole = m.height + (3.0 * self.s).ceil() as i32;
        let seal = Seal {
            lamp,
            theme: (t.name, t.accent, t.dark),
            scale: self.s.to_bits(),
            width: (width, panel_w),
            hover: self.hover.filter(|id| shown.iter().any(|key| key.id == Some(*id))),
            layout: (std::ptr::from_ref(layout) as usize, layout.caps.len()),
            shown: shown.to_vec(),
        };
        if kept.as_ref().is_some_and(|(known, _)| *known == seal) {
            return kept;
        }
        let mut fresh = Buffer::new(width, whole)?;
        fresh.clear(t.panel);
        self.paint_keys(&mut fresh, m, panel_w, layout, shown, lamp);
        Some((seal, fresh))
    }

    fn paint_keys(&mut self, b: &mut Buffer, m: &Measures, panel_w: i32, layout: &Layout, shown: &[Shown], lamp: Lamp) {
        let t = self.theme;
        let s = self.s;
        let part = panel_w as f32 / s / 100.0;
        let (fx, fy, fw, fh) = (0.0, 0.0, b.size().0 as f32, m.height as f32);
        let radius = (2.4 * part).clamp(10.0, 18.0) * s;
        // The case: a frame that is thicker at the bottom, and a little light from the upper left.
        b.rrect(fx, fy + 3.0 * s, fw, fh, radius, t.stroke, 1.0);
        b.rrect(fx, fy, fw, fh, radius, gui::mix(t.stroke, t.dim, 0.18), 1.0);
        b.rrect_gradient(fx + 1.0, fy + 1.0, fw - 2.0, fh - 2.0, radius - 1.0, gui::mix(t.card, t.text, 0.04), gui::mix(t.card, t.deep, 0.07));
        let dense = layout.width > 18.0;
        let sizes = if dense { [(1.62, 12.5), (1.48, 12.0)] } else { [(1.83, 13.0), (1.7, 12.0)] };
        let [large, small] = sizes.map(|(of, max): (f32, f32)| self.px((of * part).clamp(9.0, max)));
        let corner = if dense { (0.67 * part).clamp(3.0, 5.0) } else { (0.85 * part).clamp(3.0, 6.0) } * s;
        if let Lamp::Lit(light) = lamp {
            // What comes out around the keys, and a narrow bright line right at their edges.
            for cap in &layout.caps {
                let r = m.place(cap);
                let (x, y, w, h) = (r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32);
                b.shadow(x, y, w, h, corner, 4.0 * s, light, 0.28);
                b.shadow(x, y, w, h, corner, 1.5 * s, light, 0.14);
            }
        }
        for (cap, shown) in layout.caps.iter().zip(shown) {
            self.draw_cap(b, m.place(cap), shown, corner, (large, small), lamp);
        }
    }

    fn draw_cap(&mut self, b: &mut Buffer, r: RECT, shown: &Shown, corner: f32, (large, small): (i32, i32), lamp: Lamp) {
        let t = self.theme;
        let s = self.s;
        let (x, y, w, h) = (r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32);
        let chosen = shown.mark == Mark::Chosen;
        let hover = !chosen && shown.id.is_some() && self.hover == shown.id;
        let single = shown.legend.single();
        let black = crate::ui::rgb(0, 0, 0);
        // Edge and side of the key, and its upper face from the upper left to the lower right.
        let (edge, side) = if chosen {
            (gui::mix(t.accent, t.deep, 0.28), gui::mix(t.accent, t.deep, 0.34))
        } else if t.dark {
            (gui::mix(t.deep, t.text, 0.19), gui::mix(t.card, t.deep, 0.2))
        } else {
            (gui::mix(t.stroke, t.dim, 0.2), t.stroke)
        };
        let repeat = match shown.mark {
            Mark::Repeated => Some(t.orange),
            Mark::Suspect => Some(t.red),
            Mark::NormalGap => Some(super::lab::timing::normal_ink(t.dark)),
            _ => None,
        };
        let edge = repeat.unwrap_or(if hover { t.accent } else { edge });
        let (from, to) = match (chosen, hover, t.dark) {
            (true, ..) => (t.accent, t.accent),
            (_, true, _) => (gui::mix(t.button, t.accent, 0.23), gui::mix(t.button, t.accent, 0.23)),
            (_, _, true) if single => (gui::mix(t.button, t.text, 0.11), gui::mix(t.button, t.text, 0.02)),
            (_, _, true) => (gui::mix(t.button, t.text, 0.04), gui::mix(t.button, t.card, 0.29)),
            (_, _, false) if single => (t.panel, t.card),
            (_, _, false) => (t.card, t.button),
        };
        let seen = |c| match shown.mark {
            Mark::Seen => gui::mix(c, t.accent, 0.3),
            _ if repeat.is_some() => gui::mix(c, edge, 0.24),
            _ => c,
        };
        if t.dark {
            b.rrect(x, y + 2.0 * s, w, h, corner, black, if matches!(lamp, Lamp::Lit(_)) { 0.22 } else { 0.35 });
        } else {
            b.rrect(x, y + s, w, h, corner, t.text, 0.12);
        }
        b.rrect(x, y, w, h, corner, edge, 1.0);
        b.rrect(x + 1.0, y + 1.0, w - 2.0, h - 2.0, corner - 1.0, side, 1.0);
        let lip = (3.0 * s).round().max(1.0);
        let face = RECT { left: r.left + 1, top: r.top + 1, right: r.right - 1, bottom: r.bottom - 1 - lip as i32 };
        b.rrect_gradient(x + 1.0, y + 1.0, w - 2.0, h - 2.0 - lip, corner - 1.0, seen(from), seen(to));
        if !chosen {
            let shine = if t.dark { 0.09 } else { 0.8 };
            b.rrect(x + corner, y + 1.0, (w - 2.0 * corner).max(0.0), 1.0, 0.0, crate::ui::rgb(255, 255, 255), shine);
        }

        let ink = match shown.mark {
            Mark::Chosen => t.deep,
            // Light shines through the letters of dark keys.
            _ if t.dark && lamp == Lamp::Off => t.dim,
            _ if t.dark && let Lamp::Lit(light) = lamp => gui::mix(t.dim, light, 0.88),
            Mark::Faint => gui::mix(t.dim, t.panel, 0.42),
            _ if hover => t.text,
            _ => gui::mix(t.text, t.dim, 0.1),
        };
        self.draw_legend(b, face, &shown.legend, ink, if single { large } else { small });
        if shown.changed {
            let radius = 2.0 * s;
            let (cx, cy, c) = (r.right as f32 - 1.0 - 4.0 * s - radius, y + 1.0 + 3.0 * s + radius, if chosen { t.deep } else { t.accent });
            if shown.saving {
                // A ring until the keyboard has it.
                b.arc(cx, cy, radius + 0.5 * s, s.max(1.0), 1.0, c, 1.0);
            } else {
                b.circle(cx, cy, radius, c, 1.0);
            }
        }
    }

    /// The sign or the text of a key, in the form that fits on its face `r`.
    fn draw_legend(&mut self, b: &mut Buffer, r: RECT, legend: &Legend, ink: COLORREF, size: i32) {
        let width = r.right - r.left;
        let middle = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
        if let Some(icon) = legend.icon {
            let f = self.fonts.get((size + self.px(1.5)).min(width - 2).max(6), 400, Face::Icons);
            return b.text(&icon.to_string(), f, ink, r, middle);
        }
        if legend.text == "Space" && width > 4 * size {
            let (w, h) = (width * 22 / 100, self.px(2.0).max(1));
            return b.fill(r.left + (width - w) / 2, (r.top + r.bottom - h) / 2, w, h, gui::mix(self.theme.button, ink, 0.65));
        }
        let room = width - self.px(1.0);
        let weight = if legend.single() { 600 } else { 400 };
        let forms = [legend.text.as_str(), legend.short];
        for px in (6..=size).rev() {
            let f = self.fonts.get(px, weight, Face::Text);
            if let Some(text) = forms.into_iter().find(|text| !text.is_empty() && b.measure(text, f).cx <= room) {
                return b.text(text, f, ink, r, middle);
            }
        }
        let f = self.fonts.get(6, weight, Face::Text);
        b.text(&legend.text, f, ink, r, middle | DT_END_ELLIPSIS);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The design's eight keyboard templates (BatteryHub-Handoff/spec). Only their geometry is
    /// used, and only here: they have nothing to do with a keyboard's memory.
    pub(in super::super) const TEMPLATES: [(u32, &str); 8] = [
        (60, include_str!("../res/keyboards/layout-60.json")),
        (65, include_str!("../res/keyboards/layout-65.json")),
        (70, include_str!("../res/keyboards/layout-70.json")),
        (75, include_str!("../res/keyboards/layout-75.json")),
        (80, include_str!("../res/keyboards/layout-80.json")),
        (96, include_str!("../res/keyboards/layout-96.json")),
        (98, include_str!("../res/keyboards/layout-98.json")),
        (100, include_str!("../res/keyboards/layout-100.json")),
    ];

    /// The usage of a key with the template's name for it.
    fn usage(id: &str) -> u16 {
        const NAMED: &[(&str, u16)] = &[
            ("Esc", 41), ("\u{232B}", 42), ("Tab", 43), ("Space", 44), ("-", 45), ("=", 46), ("[", 47), ("]", 48), ("|", 49), (";", 51), ("\u{2019}", 52), ("`", 53),
            (",", 54), (".", 55), ("/", 56), ("2-0", 57), ("Enter", 40), ("Prt", 70), ("Scr", 71), ("Pau", 72), ("Ins", 73), ("Home", 74), ("PgUp", 75), ("Del", 76),
            ("End", 77), ("PgDn", 78), ("\u{2192}", 79), ("\u{2190}", 80), ("\u{2193}", 81), ("\u{2191}", 82), ("Num", 83), ("Pad/", 84), ("Pad\u{D7}", 85),
            ("Pad\u{2212}", 86), ("Pad+", 87), ("Pad\u{21B5}", 88), ("Pad1", 89), ("Pad2", 90), ("Pad3", 91), ("Pad4", 92), ("Pad5", 93), ("Pad6", 94), ("Pad7", 95),
            ("Pad8", 96), ("Pad9", 97), ("Pad0", 98), ("Pad.", 99), ("Menu", 101), ("LCtrl", 224), ("LShift", 225), ("LAlt", 226), ("Win", 227), ("RCtrl", 228),
            ("RShift", 229), ("RAlt", 230), ("Fn", FN), ("0", 39), ("F10", 67), ("F11", 68), ("F12", 69),
        ];
        if let Some((_, code)) = NAMED.iter().find(|(name, _)| *name == id) {
            return *code;
        }
        match id.as_bytes() {
            [c @ b'A'..=b'Z'] => u16::from(c - b'A') + 4,
            [c @ b'1'..=b'9'] => u16::from(c - b'1') + 30,
            [b'F', c @ b'1'..=b'9'] => u16::from(c - b'1') + 58,
            _ => panic!("unknown key {id}"),
        }
    }

    /// Reads a template: `"keys":[["id","label",x,y,w,h],...]`.
    pub(in super::super) fn template(json: &str) -> Layout {
        let keys = &json[json.find("\"keys\":").unwrap() + 7..];
        let (mut texts, mut numbers, mut caps) = (Vec::new(), Vec::new(), Vec::new());
        let mut chars = keys.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '"' => texts.push(chars.by_ref().take_while(|c| *c != '"').collect::<String>()),
                '0'..='9' => {
                    let mut number = c.to_string();
                    while let Some(d) = chars.next_if(|d| d.is_ascii_digit() || *d == '.') {
                        number.push(d);
                    }
                    numbers.push(number.parse::<f32>().unwrap());
                }
                _ => {}
            }
            if let [x, y, w, h] = numbers[..] {
                caps.push(Cap { slot: caps.len() as u8, code: usage(&texts[0]), x, y, w, h });
                texts.clear();
                numbers.clear();
            }
        }
        Layout::of(caps)
    }

    fn cap(layout: &Layout, code: u16) -> Cap {
        *layout.caps.iter().find(|k| k.code == code).unwrap_or_else(|| panic!("no key {code}"))
    }

    pub(in super::super) fn tester_mark(d: &Dash, code: u16) -> Mark {
        let seal = &d.picture.as_ref().unwrap().0;
        let layout = Layout::full_size();
        assert_eq!(seal.layout, (std::ptr::from_ref(layout) as usize, 104));
        seal.shown[cap(layout, code).slot as usize].mark
    }

    fn printed(layout: &Layout) -> Vec<Shown> {
        layout.caps.iter().map(|k| Shown { legend: if k.code == FN { Legend { text: "Fn".into(), ..Default::default() } } else { legend(k.code) }, id: Some(30_000 + u32::from(k.slot)), ..Default::default() }).collect()
    }

    fn all() -> Vec<(String, Layout)> {
        let mut all: Vec<_> = TEMPLATES.iter().map(|(n, json)| (n.to_string(), template(json))).collect();
        all.push(("wave".into(), Layout::of(Layout::wave75().caps.clone())));
        all.push(("full".into(), Layout::of(Layout::full_size().caps.clone())));
        all
    }

    #[test]
    fn templates_have_the_keys_and_the_size_of_the_design() {
        for ((n, json), (keys, width, height)) in
            TEMPLATES.iter().zip([(61, 15.0, 5.0), (68, 16.0, 5.0), (71, 18.5, 5.0), (81, 16.25, 6.625), (87, 18.5, 6.375), (96, 19.0, 6.0), (98, 19.75, 6.625), (104, 23.0, 6.375)])
        {
            let layout = template(json);
            assert_eq!((layout.caps.len(), layout.width, layout.height), (keys, width, height), "{n}");
        }
        // Left and right modifiers are keys of their own; Enter and + of the number pad span two rows.
        let full = template(TEMPLATES[7].1);
        assert!(cap(&full, 225).x < cap(&full, 229).x && cap(&full, 224).x < cap(&full, 228).x && cap(&full, 226).x < cap(&full, 230).x);
        assert_eq!((cap(&full, 87).h, cap(&full, 88).h, cap(&full, 40).w), (2.0, 2.0, 2.25));
    }

    #[test]
    fn no_two_keys_overlap_at_any_size() {
        for (name, layout) in all() {
            for s in [0.7_f32, 0.85, 1.0, 1.25, 1.5, 2.0] {
                for panel in [560.0_f32, 746.0, 900.0] {
                    let (panel_w, width) = ((panel * s) as i32, ((panel - 56.0) * s) as i32);
                    let m = Measures::new(&layout, panel_w, width, s);
                    let places: Vec<RECT> = layout.caps.iter().map(|k| m.place(k)).collect();
                    for (i, a) in places.iter().enumerate() {
                        assert!(a.right > a.left && a.bottom > a.top, "{name} at {s}: {:?}", layout.caps[i]);
                        assert!(a.left >= m.pad && a.right <= width - m.pad && a.top >= m.pad && a.bottom <= m.height - m.pad, "{name} at {s}: {a:?}");
                        for b in &places[i + 1..] {
                            let apart = a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top;
                            assert!(apart, "{name} at {s}: {a:?} {b:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn keys_in_a_row_stand_at_one_distance() {
        for (name, layout) in all() {
            let m = Measures::new(&layout, 634, 587, 0.85);
            for a in &layout.caps {
                // The neighbour on the right, if it touches: exactly one gap away and as high.
                if let Some(b) = layout.caps.iter().find(|b| b.y == a.y && (b.x - a.x - a.w).abs() < 0.01) {
                    let (pa, pb) = (m.place(a), m.place(b));
                    assert_eq!((pb.left - pa.right, pb.top), (m.gap, pa.top), "{name}: {a:?}");
                }
                // And below: the rows of the letters are one gap apart too.
                if let Some(b) = layout.caps.iter().find(|b| (b.y - a.y - a.h).abs() < 0.01 && b.x < a.x + a.w && b.x + b.w > a.x) {
                    assert_eq!(m.place(b).top - m.place(a).bottom, m.gap, "{name}: {a:?}");
                }
            }
        }
    }

    #[test]
    fn arrows_enter_and_plus_are_where_the_design_has_them() {
        for n in [60, 75, 98, 100] {
            let layout = template(TEMPLATES.iter().find(|t| t.0 == n).unwrap().1);
            let place = |code| layout.caps.iter().find(|k| k.code == code).map(|k| (k.x, k.y, k.w, k.h));
            let (up, left, down, right) = (place(82), place(80), place(81), place(79));
            match n {
                60 => assert_eq!([up, left, down, right], [None; 4]),
                75 => assert_eq!([up, left, down, right], [Some((14.125, 4.625, 1.0, 1.0)), Some((13.125, 5.625, 1.0, 1.0)), Some((14.125, 5.625, 1.0, 1.0)), Some((15.125, 5.625, 1.0, 1.0))]),
                98 => assert_eq!([up, left, down, right], [Some((14.5, 4.625, 1.0, 1.0)), Some((13.5, 5.625, 1.0, 1.0)), Some((14.5, 5.625, 1.0, 1.0)), Some((15.5, 5.625, 1.0, 1.0))]),
                _ => assert_eq!([up, left, down, right], [Some((16.5, 4.375, 1.0, 1.0)), Some((15.5, 5.375, 1.0, 1.0)), Some((16.5, 5.375, 1.0, 1.0)), Some((17.5, 5.375, 1.0, 1.0))]),
            }
            let enter = place(40).unwrap();
            assert_eq!((enter.0, enter.2), (12.75, 2.25));
            let pad = match n { 98 => Some(18.75), 100 => Some(22.0), _ => None };
            assert_eq!(place(87), pad.map(|x| (x, 2.375, 1.0, 2.0)), "+ of {n} %");
            assert_eq!(place(88), pad.map(|x| (x, 4.375, 1.0, 2.0)), "Enter of {n} %");
        }
    }

    #[test]
    fn the_full_size_tester_is_the_design_with_a_second_windows_key() {
        let (ours, design) = (Layout::full_size(), template(TEMPLATES[7].1));
        assert_eq!(ours.caps.len(), design.caps.len());
        for k in &design.caps {
            let code = if k.code == FN { 231 } else { k.code };
            let our = cap(ours, code);
            assert_eq!((our.x, our.y, our.w, our.h), (k.x, k.y, k.w, k.h), "key {code}");
        }
        let scans: HashSet<u16> = ours.caps.iter().map(|k| scan(k.code).expect("every key can be tested")).collect();
        assert_eq!(scans.len(), ours.caps.len());
    }

    /// The keys and the places in memory of a VIA definition: rows of `{"w":..,"x":..}, "row,col"`.
    fn via_keys(json: &str) -> Vec<(u8, f32, f32, f32)> {
        let keymap = &json[json.find("\"keymap\"").unwrap()..];
        let number = |object: &str, key: &str| -> Option<f32> {
            let at = object.find(&format!("\"{key}\""))?;
            let rest = object[at + key.len() + 2..].trim_start_matches([':', ' ', '\n', '\r', '\t']);
            rest[..rest.find([',', '}', '\n', '\r', ' ']).unwrap_or(rest.len())].parse().ok()
        };
        let (mut keys, mut y) = (Vec::new(), -1.0_f32);
        let (mut x, mut w) = (0.0_f32, 1.0_f32);
        let mut rest = &keymap[keymap.find('[').unwrap() + 1..];
        loop {
            let Some(at) = rest.find(['[', '{', '"']) else { break };
            let tail = &rest[at..];
            match tail.as_bytes()[0] {
                b'[' => {
                    (x, w, y) = (0.0, 1.0, y + 1.0);
                    rest = &tail[1..];
                }
                b'{' => {
                    let end = tail.find('}').unwrap();
                    let object = &tail[..=end];
                    x += number(object, "x").unwrap_or(0.0);
                    y += number(object, "y").unwrap_or(0.0);
                    w = number(object, "w").unwrap_or(w);
                    rest = &tail[end + 1..];
                }
                _ => {
                    let end = tail[1..].find('"').unwrap() + 1;
                    let label = tail[1..end].split("\\n").next().unwrap();
                    let (row, col) = label.split_once(',').unwrap();
                    keys.push((row.parse::<u8>().unwrap() * 16 + col.parse::<u8>().unwrap(), x, y, w));
                    (x, w) = (x + w, 1.0);
                    rest = &tail[end + 1..];
                }
            }
        }
        keys
    }

    #[test]
    fn wave75_is_drawn_as_its_own_definition_has_it() {
        let layout = Layout::wave75();
        // The knob stands beside the keys in the definition and is none of them.
        let definition: Vec<_> = via_keys(include_str!("../res/Wave75-RGB.json")).into_iter().filter(|k| k.0 != 111).collect();
        assert_eq!((definition.len(), layout.caps.len()), (81, 81));
        for (slot, x, y, w) in definition {
            let ours = layout.caps.iter().find(|k| k.slot == slot).unwrap_or_else(|| panic!("no slot {slot}"));
            assert_eq!((ours.x, ours.y, ours.w, ours.h), (x, y, w, 1.0), "slot {slot}");
        }
        let slots: HashSet<u8> = layout.caps.iter().map(|k| k.slot).collect();
        assert!(slots.len() == 81 && slots.iter().all(|slot| usize::from(*slot) < wave::SLOTS));
        // The design's 75 % sample has another row of function keys and other numbers: not this one.
        let sample = template(TEMPLATES[3].1);
        assert_ne!(cap(&sample, 76).x, cap(layout, 76).x);
        // Every printed key but Fn answers in the tester, each with a code of its own.
        let scans: Vec<u16> = layout.caps.iter().filter(|k| k.code != FN).map(|k| scan(k.code).unwrap()).collect();
        assert!(scans.len() == 80 && scans.iter().collect::<HashSet<_>>().len() == 80);
    }

    #[test]
    fn scan_codes_are_those_of_windows() {
        for (code, want) in [(4, 30), (29, 44), (30, 2), (39, 11), (40, 28), (41, 1), (44, 57), (49, 43), (51, 39), (57, 58), (58, 59), (69, 88), (70, 0x137), (72, 69), (76, 0x153), (79, 0x14D), (82, 0x148), (83, 0x145), (88, 0x11C), (95, 71), (99, 83), (101, 0x15D), (224, 29), (228, 0x11D), (230, 0x138)] {
            assert_eq!(scan(code), Some(want), "usage {code}");
        }
        assert_eq!((scan(FN), scan(0x5221)), (None, None));
    }

    #[test]
    fn key_codes_have_readable_names() {
        for (code, want) in [(4, "A"), (29, "Z"), (30, "1"), (39, "0"), (49, "\\"), (56, "/"), (69, "F12"), (104, "F13"), (115, "F24"), (0x5221, "MO 1"), (0x7702, "M2"), (0x7827, "Bri +"), (0x5F12, "5F12")] {
            assert_eq!(legend(code).text, want);
        }
        assert_eq!((name(224), name(229), name(95), name(FN)), ("Left Ctrl".into(), "Right Shift".into(), "Numpad 7".into(), "Fn".into()));
        assert_eq!([name(41), name(57), name(75), name(82), name(54), name(88), name(9)], ["Escape", "Caps Lock", "Page Up", "Up arrow", "Comma", "Numpad Enter", "F"]);
        assert!(legend(FN).text.is_empty() && legend(42).icon.is_some() && legend(0xA9).icon.is_some());
        assert_eq!(legend(0x7E00).text, "2.4G");
    }

    #[test]
    fn the_picture_is_kept_until_something_on_it_changes() {
        let status = DeviceStatus { key: "k".into(), kind: DeviceKind::Keyboard, ..Default::default() };
        let mut d = Dash::new(HWND::default(), status, String::new(), Theme::onyx(), 1.0, BATTERY_TAB);
        let layout = Layout::wave75();
        let mut shown = printed(layout);
        let draw = |d: &mut Dash, shown: &[Shown]| {
            let mut b = Buffer::new(746, 320).unwrap();
            b.clear(d.theme.panel);
            d.hits.clear();
            d.draw_keys(&mut b, (28, 10), 690, 746, layout, shown);
            b.px().to_vec()
        };
        let first = draw(&mut d, &shown);
        d.picture.as_mut().unwrap().1.clear(crate::ui::rgb(1, 2, 3));
        assert_ne!(draw(&mut d, &shown), first, "the same keys are not drawn anew");
        d.picture = None;
        assert_eq!(draw(&mut d, &shown), first);
        // Pointing at something else changes nothing; pointing at a key, another function or theme does.
        d.hover = Some(ID_CLOSE);
        assert_eq!(draw(&mut d, &shown), first);
        d.hover = shown[20].id;
        let hovered = draw(&mut d, &shown);
        assert_ne!(hovered, first);
        d.hover = None;
        shown[20].changed = true;
        let dot = draw(&mut d, &shown);
        assert_ne!(dot, first);
        shown[20].saving = true;
        assert_ne!(draw(&mut d, &shown), dot, "not confirmed yet looks different");
        shown[20] = printed(layout)[20].clone();
        assert_eq!(draw(&mut d, &shown), first);
        d.theme = Theme::pearl();
        assert_ne!(draw(&mut d, &shown), first);
    }

    #[test]
    fn light_changes_the_colours_of_the_keys_but_not_their_places() {
        let status = DeviceStatus { key: "k".into(), kind: DeviceKind::Keyboard, ..Default::default() };
        let mut d = Dash::new(HWND::default(), status, String::new(), Theme::onyx(), 1.0, BATTERY_TAB);
        let layout = Layout::wave75();
        let shown = printed(layout);
        let rose = crate::ui::rgb(0xFA, 0x76, 0x96);
        let red = |d: &mut Dash, strength: f32| {
            let mut b = Buffer::new(746, 320).unwrap();
            b.clear(d.theme.panel);
            let end = d.draw_lit_keys(&mut b, (28, 10), 690, 746, layout, &shown, rose, strength);
            let more: i64 = b.px().iter().map(|p| i64::from(p >> 16 & 255) - i64::from(p >> 8 & 255)).sum();
            (end, more)
        };
        let levels = [0.0, 0.3, 0.62, 1.0].map(|strength| red(&mut d, strength));
        let mut b = Buffer::new(746, 320).unwrap();
        assert!(levels.iter().all(|(end, _)| *end == d.draw_keys(&mut b, (28, 10), 690, 746, layout, &shown)));
        assert!(levels[0].1.abs() < 5_000, "without light nothing is red: {levels:?}");
        assert!(levels.windows(2).all(|pair| pair[1].1 > pair[0].1 + 100_000), "{levels:?}");
        // Another strength draws no key anew, another colour only the lit ones.
        let _ = red(&mut d, 0.2);
        let mark = crate::ui::rgb(1, 2, 3);
        d.picture.as_mut().unwrap().1.clear(mark);
        d.draw_lit_keys(&mut b, (0, 0), 690, 746, layout, &shown, crate::ui::rgb(0, 0, 255), 0.0);
        assert_eq!(b.px()[100 * 746 + 100] & 0xFF_FFFF, 0x01_02_03);
    }

    #[test]
    fn legends_fit_their_keys_and_the_picture_is_really_made_of_keys() {
        for (name, layout) in all() {
            for s in [0.85_f32, 1.25] {
                let status = DeviceStatus { key: "k".into(), kind: DeviceKind::Keyboard, ..Default::default() };
                let mut d = Dash::new(HWND::default(), status, String::new(), Theme::onyx(), s, BATTERY_TAB);
                let (panel_w, width) = ((746.0 * s) as i32, (690.0 * s) as i32);
                let mut b = Buffer::new(panel_w, (330.0 * s) as i32).unwrap();
                b.clear(d.theme.panel);
                let shown = printed(&layout);
                let bottom = d.draw_keys(&mut b, (28, 10), width, panel_w, &layout, &shown);
                assert!(bottom <= b.size().1, "{name}");
                let m = Measures::new(&layout, panel_w, width, s);
                for (cap, shown) in layout.caps.iter().zip(&shown) {
                    assert_eq!(d.hits.rect_of(shown.id.unwrap()), Some(gui::offset(m.place(cap), 28, 10)), "each key is its own area");
                    let room = m.place(cap).right - m.place(cap).left - 2 - d.px(1.0);
                    let f = d.fonts.get(d.px(9.5), if shown.legend.single() { 600 } else { 400 }, Face::Text);
                    let short = if shown.legend.short.is_empty() { &shown.legend.text } else { shown.legend.short };
                    assert!(shown.legend.icon.is_some() || b.measure(short, f).cx <= room, "{name} at {s}: {short} in {room}");
                }
            }
        }
        // spec/metrics.json, "keyboard": 690.1 x 294.9 for 75 %.
        let m = Measures::new(&template(TEMPLATES[3].1), 746, 690, 1.0);
        assert!((m.height - 295).abs() <= 2, "{}", m.height);
    }
}
