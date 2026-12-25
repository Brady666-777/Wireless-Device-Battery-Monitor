//! The row of the text add-ons on the taskbar: label over value, side by side. What an add-on
//! says in the text protocol (docs/ADDONS.md) is drawn here, whoever says it.
use super::*;

struct Canvas {
    px: Vec<u32>,
    w: i32,
    h: i32,
}

impl Canvas {
    fn blend(&mut self, x: i32, y: i32, rgb: u32, alpha: f32) {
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

fn font(px: f32, weight: i32, icons: bool) -> HFONT {
    let key = (px.round() as i32, weight, icons);
    HFONT(FONTS.with(|f| {
        *f.borrow_mut().entry(key).or_insert_with(|| {
            let (face, other) = if icons { ("Segoe Fluent Icons", "Segoe MDL2 Assets") } else { ("Segoe UI Variable Text", "Segoe UI") };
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

/// The text add-ons' row on the taskbar, `h` high: label over value, side by side.
pub(super) fn text_picture(items: &[addon_host::Said], h: i32, s: f32, light: bool) -> (Vec<u32>, i32) {
    let px = |v: f32| (v * s).round() as i32;
    let fg = if light { 0x1A1A1A } else { 0xFFFFFF };
    let columns = text_columns(items, s);
    let wide = text_width;
    let w = (px(10.0) + columns.iter().map(|c| wide(c) + px(14.0)).sum::<i32>() - px(4.0)).max(px(24.0));
    // Alpha 1 all over: a fully transparent pixel of a layered window lets the mouse through.
    let mut c = Canvas { px: vec![0x0100_0000; (w * h) as usize], w, h };
    let mut x = px(10.0);
    for (col, item) in columns.iter().zip(items) {
        let lines: Vec<(&Mask, u32, f32)> = [
            col.0.as_ref().map(|m| (m, item.icon.and_then(|i| i.1).unwrap_or(fg), 1.0)),
            col.1.as_ref().map(|m| (m, fg, 0.62)),
            col.2.as_ref().map(|m| (m, fg, 1.0)),
        ]
        .into_iter()
        .flatten()
        .collect();
        let mut y = (h - lines.iter().map(|l| l.0.h).sum::<i32>()) / 2;
        for (m, color, alpha) in lines {
            c.text(m, x + (wide(col) - m.w) / 2, y, color, alpha);
            y += m.h;
        }
        x += wide(col) + px(14.0);
    }
    (c.px, w)
}

/// An add-on's icon, label and value, as far as it has them.
type TextColumn = (Option<Mask>, Option<Mask>, Option<Mask>);

fn text_columns(items: &[addon_host::Said], s: f32) -> Vec<TextColumn> {
    let max = (150.0 * s).round() as i32;
    let one = |text: &str, size: f32, weight: i32, icons: bool| (!text.is_empty()).then(|| if icons { line_mask(text, font(size * s, weight, true), false) } else { fitted(text, font(size * s, weight, false), max) });
    items.iter().map(|i| (i.icon.and_then(|c| one(&c.0.to_string(), 17.0, 400, true)), one(&i.label, 9.5, 400, false), one(&i.text, 12.5, 600, false))).collect()
}

fn text_width(c: &TextColumn) -> i32 {
    [&c.0, &c.1, &c.2].into_iter().flatten().map(|m| m.w).max().unwrap_or(0)
}

/// The add-on whose part of the widget is at `x`.
pub(super) fn text_at(items: &[addon_host::Said], x: i32, s: f32) -> Option<String> {
    let px = |v: f32| (v * s).round() as i32;
    let mut right = px(3.0);
    for (col, item) in text_columns(items, s).iter().zip(items) {
        right += text_width(col) + px(14.0);
        if x < right {
            return Some(item.id.clone());
        }
    }
    items.last().map(|i| i.id.clone())
}
