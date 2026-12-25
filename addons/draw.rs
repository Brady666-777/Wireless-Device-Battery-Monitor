//! Drawing for the add-ons that draw their widgets themselves: texts as masks, and the picture
//! handed to BatteryHub (`bh_addon_draw`, docs/ADDONS.md).
#![allow(dead_code)]
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use windows::Win32::Foundation::{COLORREF, SIZE};
use windows::Win32::Graphics::Gdi::*;

/// What BatteryHub asks for: the widget `key` as a row `h` px high for the taskbar (view 0), as a
/// card off the taskbar (1), as its hover card (2), as its icon (3), or as its icon
/// where the widget's label stands beside it (4); of an icon only the alpha counts.
#[repr(C)]
pub struct Ask {
    key: *const u8,
    key_len: usize,
    pub view: u32,
    pub h: i32,
    /// Pixels for one at 100 %.
    pub scale: f32,
    /// The taskbar is light: dark text.
    pub light: u32,
    /// Px to leave free on the left of a card that has its own backing: BatteryHub's grip.
    pub room: i32,
    /// The dashboard's theme, 0xBBGGRR, for the hover card: panel, text, dim text, stroke, accent,
    /// blue, red, and the empty part of a bar.
    colors: *const u32,
    colors_len: usize,
    /// What the user calls the widget, for the title of its hover card.
    name: *const u8,
    name_len: usize,
}

impl Ask {
    pub fn key(&self) -> &str {
        unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(self.key, self.key_len)) }
    }

    pub fn name(&self) -> &str {
        unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(self.name, self.name_len)) }
    }

    /// The theme's colours, for the hover card.
    pub fn colors(&self) -> &[u32] {
        unsafe { std::slice::from_raw_parts(self.colors, self.colors_len) }
    }
}

#[repr(C)]
pub struct Picture {
    /// `w` x `h` premultiplied 0xAARRGGBB.
    pub px: *const u32,
    pub w: i32,
    pub h: i32,
    /// When it looks different by itself: ms until the next frame, 1 for as soon as can be, 0 for
    /// not before the add-on says so.
    pub next_ms: u32,
    /// Another number when something else is shown: BatteryHub blends the one into the other.
    pub look: u64,
    /// Where a click is for the add-on (left, top, right, bottom): `press <key> <view> <x> <y> <w> <scale>`.
    pub areas: *const [i32; 4],
    pub areas_len: usize,
    /// 1: a card with a back of its own (and `room` left free); 0: BatteryHub lays it on its plate.
    pub backed: u32,
}

pub type Take = extern "C" fn(ctx: *mut c_void, picture: *const Picture);

/// Hands the picture over: BatteryHub copies it before this returns.
pub fn hand(ctx: *mut c_void, take: Take, px: &[u32], (w, h): (i32, i32), next_ms: u32, look: u64, areas: &[[i32; 4]], backed: bool) -> i32 {
    if w <= 0 || h <= 0 || px.len() < (w * h) as usize {
        return 0;
    }
    take(ctx, &Picture { px: px.as_ptr(), w, h, next_ms, look, areas: areas.as_ptr(), areas_len: areas.len(), backed: backed as u32 });
    1
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

thread_local! {
    /// Pictures of past frames, for the next ones: a new big block costs a page fault per 4 KB.
    static SPARE: RefCell<Vec<Vec<u32>>> = const { RefCell::new(Vec::new()) };
}

/// The block given back before that fits `n` pixels best, or a new one.
fn spare(n: usize) -> Vec<u32> {
    let best = |all: &mut Vec<Vec<u32>>| {
        let fit = all.iter().enumerate().filter(|(_, v)| (n..=n * 2).contains(&v.capacity())).min_by_key(|(_, v)| v.capacity())?.0;
        Some(all.swap_remove(fit))
    };
    SPARE.with_borrow_mut(best).unwrap_or_else(|| Vec::with_capacity(n))
}

/// `n` pixels of `v`, in a block given back before if one fits.
pub fn filled(n: usize, v: u32) -> Vec<u32> {
    let mut p = spare(n);
    p.clear();
    p.resize(n, v);
    p
}

pub fn copy_of(px: &[u32]) -> Vec<u32> {
    let mut v = spare(px.len());
    v.clear();
    v.extend_from_slice(px);
    v
}

/// A picture that is not needed any more.
pub fn give_back(v: Vec<u32>) {
    SPARE.with_borrow_mut(|all| {
        if all.len() >= 2 {
            all.remove(0);
        }
        all.push(v);
    });
}

/// Ink coverage of a text.
#[derive(Clone)]
pub struct Mask {
    pub w: i32,
    pub h: i32,
    pub a: Vec<u8>,
}

thread_local! {
    /// Drawn texts by (font, dark, text), and their size in bytes: an animation draws the same ones
    /// frame after frame. Emptied when full.
    static MASKS: RefCell<(HashMap<(isize, bool, String), Mask>, usize)> = RefCell::default();
}

/// Before a font is deleted: its handle may be another font's next.
pub fn forget_masks() {
    MASKS.with_borrow_mut(|m| *m = Default::default());
}

const MASK_CACHE_BYTES: usize = 64 * 1024;

pub fn cached_mask(key: (isize, bool, String), draw: impl FnOnce() -> Mask) -> Mask {
    if let Some(m) = MASKS.with(|c| c.borrow().0.get(&key).cloned()) {
        return m;
    }
    let m = draw();
    // Large ones (the card's big texts) are drawn rarely: not kept.
    if !m.a.is_empty() && m.a.len() <= MASK_CACHE_BYTES / 16 {
        MASKS.with(|c| {
            let c = &mut *c.borrow_mut();
            if c.1 + m.a.len() > MASK_CACHE_BYTES {
                *c = Default::default();
            }
            c.1 += m.a.len();
            c.0.insert(key, m.clone());
        });
    }
    m
}

/// `text` in `font` as coverage values.
pub fn mask(text: &str, font: HFONT, dark_on_light: bool) -> Mask {
    cached_mask((font.0 as isize, dark_on_light, text.into()), || draw_mask(text, font, dark_on_light, false))
}

/// `text` as coverage values cut to its width but as tall as the font's line, so that texts of one
/// font share their baseline (the cards line up texts of different fonts by it).
pub fn line_mask(text: &str, font: HFONT, dark_on_light: bool) -> Mask {
    cached_mask((font.0 as isize, dark_on_light, format!("\u{1}{text}")), || draw_mask(text, font, dark_on_light, true))
}

pub fn draw_mask(text: &str, font: HFONT, dark_on_light: bool, whole_line: bool) -> Mask {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let old_f = SelectObject(dc, HGDIOBJ(font.0));
        let wtext: Vec<u16> = text.encode_utf16().collect();
        let mut sz = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &wtext, &mut sz);
        let (w, h) = (sz.cx + 8, sz.cy + 8);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let mut out = Mask { w: 0, h: 0, a: Vec::new() };
        if let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            let old_b = SelectObject(dc, HGDIOBJ(bmp.0));
            let px = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
            px.fill(if dark_on_light { 0xFFFF_FFFF } else { 0 });
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, if dark_on_light { rgb(0, 0, 0) } else { rgb(255, 255, 255) });
            let _ = TextOutW(dc, 4, 4, &wtext);
            let _ = GdiFlush();
            let cover = |v: u32| -> u8 {
                let c = ((v & 0xFF) + ((v >> 8) & 0xFF) + ((v >> 16) & 0xFF)) / 3;
                (if dark_on_light { 255 - c } else { c }) as u8
            };
            let (mut x0, mut y0, mut x1, mut y1) = (w, h, -1, -1);
            for y in 0..h {
                for x in 0..w {
                    if cover(px[(y * w + x) as usize]) != 0 {
                        x0 = x0.min(x);
                        x1 = x1.max(x);
                        y0 = y0.min(y);
                        y1 = y1.max(y);
                    }
                }
            }
            if whole_line {
                // The line's own height from its top, whatever the ink reaches.
                (y0, y1) = (4, (4 + sz.cy - 1).max(y1));
                if x1 < 0 {
                    out.h = sz.cy;
                }
            }
            if x1 >= 0 {
                out.w = x1 - x0 + 1;
                out.h = y1 - y0 + 1;
                out.a = Vec::with_capacity((out.w * out.h) as usize);
                for y in 0..out.h {
                    for x in 0..out.w {
                        out.a.push(cover(px[((y0 + y) * w + x0 + x) as usize]));
                    }
                }
            }
            SelectObject(dc, old_b);
            let _ = DeleteObject(HGDIOBJ(bmp.0));
        }
        SelectObject(dc, old_f);
        let _ = DeleteDC(dc);
        out
    }
}

/// Creates a ClearType font, falling back when the preferred face is not installed (GDI would
/// otherwise silently substitute another face).
pub fn make_font(px: i32, weight: i32, face: &str, fallback: &str, fallback_px: i32) -> HFONT {
    for (f, size) in [(face, px), (fallback, if fallback_px > 0 { fallback_px } else { px })] {
        unsafe {
            let h = CreateFontW(
                -size,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                &windows::core::HSTRING::from(f),
            );
            if f == fallback {
                return h;
            }
            let dc = CreateCompatibleDC(None);
            let o = SelectObject(dc, HGDIOBJ(h.0));
            let mut got = [0u16; 64];
            GetTextFaceW(dc, Some(&mut got));
            SelectObject(dc, o);
            let _ = DeleteDC(dc);
            if String::from_utf16_lossy(&got[..got.iter().position(|&c| c == 0).unwrap_or(got.len())]).eq_ignore_ascii_case(f) {
                return h;
            }
            let _ = DeleteObject(HGDIOBJ(h.0));
        }
    }
    unreachable!()
}
