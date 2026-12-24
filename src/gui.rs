//! Small drawing toolkit for BatteryHub's own windows (dashboard, rename dialog, setup): a Windows
//! 11 colour palette, a back buffer with anti-aliased shapes and GDI text, a font cache, hit
//! areas and easing. Windows paint from a back buffer only when something changed, and animate
//! with a timer only while an animation runs.
use std::ffi::c_void;
use std::time::Instant;

use windows::Win32::Foundation::{COLORREF, GlobalFree, HANDLE, HWND, RECT, SIZE};
use windows::Win32::Graphics::Dwm::{DWMWINDOWATTRIBUTE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::core::HSTRING;

use crate::palettes::{self, Palette};
use crate::ui::{rgb, split};

// ---- colours -----------------------------------------------------------------------------------

/// Windows 11 colours (dark or light, following the apps setting).
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    /// The dashboard theme's name; empty for the colours of the other windows.
    pub name: &'static str,
    pub dark: bool,
    /// Window background (Mica-like solid).
    pub bg: COLORREF,
    /// The working panel the cards lie on (the dashboard; elsewhere the window itself).
    pub panel: COLORREF,
    /// Card background and its 1 px stroke.
    pub card: COLORREF,
    pub card_hover: COLORREF,
    pub stroke: COLORREF,
    pub text: COLORREF,
    pub dim: COLORREF,
    pub faint: COLORREF,
    pub accent: COLORREF,
    /// Text on an accent-coloured button.
    pub on_accent: COLORREF,
    pub green: COLORREF,
    pub red: COLORREF,
    pub orange: COLORREF,
    pub blue: COLORREF,
    pub track: COLORREF,
    pub button: COLORREF,
    pub button_hover: COLORREF,
    /// Sunken areas, and the text on an accent-coloured knob.
    pub deep: COLORREF,
    /// The theme's own accent: `accent` can be the shown device's colour instead.
    pub hot: COLORREF,
    /// The devices' colours in turn, 0xRRGGBB (empty: all in the accent), and how much lines glow.
    pub tints: &'static [u32],
    pub glow: f32,
}

impl Theme {
    pub fn current() -> Self {
        if crate::ui::apps_are_light() { Self::light() } else { Self::dark() }
    }

    pub fn dark() -> Self {
        Theme {
            name: "",
            deep: rgb(32, 32, 32),
            hot: rgb(76, 194, 255),
            tints: &[],
            glow: 0.0,
            dark: true,
            bg: rgb(32, 32, 32),
            panel: rgb(32, 32, 32),
            card: rgb(43, 43, 43),
            card_hover: rgb(50, 50, 50),
            stroke: rgb(58, 58, 58),
            text: rgb(255, 255, 255),
            dim: rgb(200, 200, 200),
            faint: rgb(140, 140, 140),
            accent: rgb(76, 194, 255),
            on_accent: rgb(0, 0, 0),
            green: rgb(108, 203, 95),
            red: rgb(255, 99, 99),
            orange: rgb(252, 185, 0),
            blue: rgb(96, 205, 255),
            track: rgb(70, 70, 70),
            button: rgb(55, 55, 55),
            button_hover: rgb(62, 62, 62),
        }
    }

    pub fn light() -> Self {
        Theme {
            name: "",
            deep: rgb(243, 243, 243),
            hot: rgb(0, 95, 184),
            tints: &[],
            glow: 0.0,
            dark: false,
            bg: rgb(243, 243, 243),
            panel: rgb(243, 243, 243),
            card: rgb(251, 251, 251),
            card_hover: rgb(246, 246, 246),
            stroke: rgb(229, 229, 229),
            text: rgb(26, 26, 26),
            dim: rgb(96, 96, 96),
            faint: rgb(140, 140, 140),
            accent: rgb(0, 95, 184),
            on_accent: rgb(255, 255, 255),
            green: rgb(15, 123, 15),
            red: rgb(196, 43, 28),
            orange: rgb(157, 93, 0),
            blue: rgb(0, 95, 184),
            track: rgb(214, 214, 214),
            button: rgb(253, 253, 253),
            button_hover: rgb(246, 246, 246),
        }
    }
}

/// 0xRRGGBB as a colour.
pub fn colour(v: u32) -> COLORREF {
    rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

impl Theme {
    pub fn onyx() -> Self {
        Self::of(palettes::find(palettes::DARK_DEFAULT, true).expect("the default theme"))
    }

    pub fn pearl() -> Self {
        Self::of(palettes::find(palettes::LIGHT_DEFAULT, false).expect("the default theme"))
    }

    /// The colour of device number `i`.
    pub fn tint(&self, i: usize) -> COLORREF {
        if self.tints.is_empty() { self.hot } else { colour(self.tints[i % self.tints.len()]) }
    }

    /// The same theme while device number `i` is shown: its colour is the accent.
    pub fn for_device(self, i: usize) -> Self {
        let accent = self.tint(i);
        let mut blue = palettes::find(self.name, self.dark).map_or(self.blue, |p| colour(p.charge));
        // Prism's second device is as green as its time on power would be.
        if self.name == "Prism" && accent == self.tint(1) {
            blue = self.tint(2);
        }
        Theme { accent, blue, ..self }
    }

    pub fn of(p: &'static Palette) -> Self {
        let c = colour;
        // Warnings keep the colours they have in the rest of the program.
        let base = if p.dark { Self::dark() } else { Self::light() };
        Theme {
            name: p.name,
            deep: c(p.deep),
            hot: c(p.hot),
            tints: p.tints,
            glow: f32::from(p.glow) / 100.0,
            dark: p.dark,
            bg: c(p.back),
            panel: c(p.surf),
            card: c(p.tile),
            card_hover: c(p.control),
            stroke: c(p.stroke),
            text: c(p.light),
            dim: c(p.muted),
            faint: mix(c(p.muted), c(p.surf), 0.25),
            accent: c(p.hot),
            on_accent: c(p.deep),
            green: c(p.hot),
            red: base.red,
            orange: base.orange,
            blue: c(p.charge),
            track: mix(c(p.control), c(p.light), 0.18),
            button: c(p.control),
            button_hover: mix(c(p.control), c(p.light), 0.08),
        }
    }
}

/// `a` mixed towards `b` by `t` (0..1).
pub fn mix(a: COLORREF, b: COLORREF, t: f32) -> COLORREF {
    let (ar, ag, ab) = split(a);
    let (br, bg, bb) = split(b);
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t.clamp(0.0, 1.0)).round() as u8;
    rgb(m(ar, br), m(ag, bg), m(ab, bb))
}

// ---- easing ------------------------------------------------------------------------------------

pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

pub fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
}

/// A value moving from `from` to `to` over `ms` milliseconds.
#[derive(Clone, Copy, Debug)]
pub struct Tween {
    pub from: f32,
    pub to: f32,
    pub start: Instant,
    pub ms: f32,
}

impl Tween {
    pub fn new(v: f32) -> Self {
        Tween { from: v, to: v, start: Instant::now(), ms: 1.0 }
    }
    /// Starts moving from where it is now.
    pub fn go(&mut self, to: f32, ms: f32) {
        if (to - self.to).abs() < f32::EPSILON {
            return;
        }
        self.from = self.value();
        self.to = to;
        self.start = Instant::now();
        self.ms = ms.max(1.0);
    }
    pub fn progress(&self) -> f32 {
        (self.start.elapsed().as_secs_f32() * 1000.0 / self.ms).min(1.0)
    }
    pub fn value(&self) -> f32 {
        self.from + (self.to - self.from) * ease_out(self.progress())
    }
    pub fn running(&self) -> bool {
        self.progress() < 1.0
    }
}

// ---- fonts -------------------------------------------------------------------------------------

/// The body font face (Segoe UI Variable on Windows 11, else Segoe UI).
pub fn text_face(display: bool) -> &'static str {
    static HAS_VARIABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let has = *HAS_VARIABLE.get_or_init(|| face_exists("Segoe UI Variable Text"));
    match (has, display) {
        (true, true) => "Segoe UI Variable Display",
        (true, false) => "Segoe UI Variable Text",
        _ => "Segoe UI",
    }
}

fn face_exists(face: &str) -> bool {
    unsafe {
        let f = crate::ui::font(12, 400, face);
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, HGDIOBJ(f.0));
        let mut got = [0u16; 64];
        GetTextFaceW(dc, Some(&mut got));
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(HGDIOBJ(f.0));
        crate::util::from_wide(&got).eq_ignore_ascii_case(face)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Face {
    Text,
    Display,
    Icons,
}

/// Fonts by (size in px, weight, face), created once per window and DPI.
#[derive(Default)]
pub struct Fonts {
    list: Vec<((i32, i32, Face), HFONT)>,
}

impl Fonts {
    pub fn get(&mut self, px: i32, weight: i32, face: Face) -> HFONT {
        if let Some((_, f)) = self.list.iter().find(|(k, _)| *k == (px, weight, face)) {
            return *f;
        }
        let name = match face {
            Face::Text => text_face(false),
            Face::Display => text_face(true),
            Face::Icons => crate::ui::icon_font_face(),
        };
        let f = unsafe {
            CreateFontW(
                -px,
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
                if face == Face::Icons { ANTIALIASED_QUALITY } else { CLEARTYPE_QUALITY },
                0,
                &HSTRING::from(name),
            )
        };
        self.list.push(((px, weight, face), f));
        f
    }

    /// Frees every font (after a DPI change, or on close).
    pub fn clear(&mut self) {
        for (_, f) in self.list.drain(..) {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(f.0));
            }
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        self.clear();
    }
}

// ---- back buffer -------------------------------------------------------------------------------

/// A 32-bit bitmap selected into a memory DC: shapes are written straight into its pixels, text
/// is drawn with GDI. Opaque (the window shows it with BitBlt).
///
/// ```compile_fail,E0616
/// use batteryhub::gui::Buffer;
/// let mut buffer = Buffer::new(2, 2).unwrap();
/// buffer.w = 3;
/// ```
pub struct Buffer {
    pub(crate) dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    pixel_len: usize,
    w: i32,
    h: i32,
}

impl Buffer {
    pub fn new(w: i32, h: i32) -> Option<Self> {
        let (w, h) = (w.max(1), h.max(1));
        let pixel_len = (w as usize).checked_mul(h as usize)?;
        let byte_len = pixel_len.checked_mul(size_of::<u32>())?;
        if byte_len > isize::MAX as usize {
            return None;
        }
        let image_size = u32::try_from(byte_len).ok()?;
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    biSizeImage: image_size,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            if bits.is_null() {
                let _ = DeleteObject(HGDIOBJ(bmp.0));
                let _ = DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, HGDIOBJ(bmp.0));
            if old.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(bmp.0));
                let _ = DeleteDC(dc);
                return None;
            }
            SetBkMode(dc, TRANSPARENT);
            let bits = bits.cast::<u32>();
            bits.write_bytes(0, pixel_len);
            Some(Buffer { dc, bmp, old, bits, pixel_len, w, h })
        }
    }

    pub fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    pub fn px(&mut self) -> &mut [u32] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, self.pixel_len)
        }
    }

    /// Draws a user-chosen icon: premultiplied ARGB pixels (`custom_icon::Sprite`), source-over,
    /// with an optional extra fade. The dashboard uses it for the device bar and the header.
    pub fn rgba(&mut self, px: &[u32], w: i32, x: i32, y: i32, alpha: f32) {
        if w <= 0 || alpha <= 0.0 {
            return;
        }
        let (bw, bh) = (self.w, self.h);
        let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
        if a == 0 {
            return;
        }
        let h = (px.len() / w as usize) as i32;
        let dst = self.px();
        for yy in 0..h {
            for xx in 0..w {
                let (dx, dy) = (x + xx, y + yy);
                if dx < 0 || dy < 0 || dx >= bw || dy >= bh {
                    continue;
                }
                let s = px[(yy * w + xx) as usize];
                let sa = ((s >> 24) & 0xFF) * a / 255;
                if sa == 0 {
                    continue;
                }
                let d = &mut dst[(dy * bw + dx) as usize];
                let inv = 255 - sa;
                let ch = |shift: u32| (((s >> shift) & 0xFF) * a / 255 + ((*d >> shift) & 0xFF) * inv / 255).min(255);
                let na = (sa + ((*d >> 24) & 0xFF) * inv / 255).min(255);
                *d = na << 24 | ch(16) << 16 | ch(8) << 8 | ch(0);
            }
        }
    }

    /// Copies all pixels of `other` (same size) into this buffer.
    pub fn copy_from(&mut self, other: &mut Buffer) {
        if other.w == self.w && other.h == self.h {
            let src = other.px().to_vec();
            self.px().copy_from_slice(&src);
        }
    }

    /// Shows the buffer in `hdc` at (0, 0).
    pub fn blit(&self, hdc: HDC) {
        unsafe {
            let _ = BitBlt(hdc, 0, 0, self.w, self.h, Some(self.dc), 0, 0, SRCCOPY);
        }
    }

    // -- shapes (coordinates in px) --

    fn put(&mut self, x: i32, y: i32, c: u32, a: f32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || a <= 0.0 {
            return;
        }
        let i = (y * self.w + x) as usize;
        let d = unsafe { &mut *self.bits.add(i) };
        if a >= 1.0 {
            *d = c;
            return;
        }
        let ai = (a * 256.0) as u32;
        let ch = |sh: u32| ((((c >> sh) & 0xFF) * ai + ((*d >> sh) & 0xFF) * (256 - ai)) >> 8) & 0xFF;
        *d = 0xFF00_0000 | ch(16) << 16 | ch(8) << 8 | ch(0);
    }

    pub fn clear(&mut self, c: COLORREF) {
        let v = pixel(c);
        self.px().fill(v);
    }

    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, c: COLORREF) {
        let v = pixel(c);
        let (x0, x1) = (x.max(0), (x + w).min(self.w));
        let (y0, y1) = (y.max(0), (y + h).min(self.h));
        if x0 >= x1 {
            return;
        }
        let stride = self.w as usize;
        let px = self.px();
        for yy in y0..y1 {
            px[yy as usize * stride + x0 as usize..yy as usize * stride + x1 as usize].fill(v);
        }
    }

    /// Filled rounded rectangle with anti-aliased corners, at opacity `alpha` (0..1).
    #[allow(clippy::too_many_arguments)]
    pub fn rrect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: COLORREF, alpha: f32) {
        let v = pixel(c);
        self.rrect_with(x, y, w, h, r, alpha, |_, _| v);
    }

    /// Rounded rectangle shaded from `from` at its upper left to `to` near its lower right.
    #[allow(clippy::too_many_arguments)]
    pub fn rrect_gradient(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, from: COLORREF, to: COLORREF) {
        if from == to {
            return self.rrect(x, y, w, h, r, from, 1.0);
        }
        // The design's "linear-gradient(123deg, from, to 88%)".
        let (dy, dx) = (123.0_f32 - 90.0).to_radians().sin_cos();
        let length = (w * dx + h * dy).max(1.0);
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        // The colours lie close together: these steps are finer than what a pixel can show.
        let shades: [u32; 257] = std::array::from_fn(|i| pixel(mix(from, to, i as f32 / 256.0)));
        self.rrect_with(x, y, w, h, r, 1.0, |px, py| {
            let at = (((px - cx) * dx + (py - cy) * dy) / length + 0.5) / 0.88;
            shades[(at.clamp(0.0, 1.0) * 256.0 + 0.5) as usize]
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn rrect_with(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, alpha: f32, colour: impl Fn(f32, f32) -> u32) {
        let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
        let _ = self.px();
        let (x0, x1) = (x.floor() as i32, (x + w).ceil() as i32);
        let (y0, y1) = (y.floor() as i32, (y + h).ceil() as i32);
        for yy in y0.max(0)..y1.min(self.h) {
            let cy = yy as f32 + 0.5;
            let qy = (cy - (y + h / 2.0)).abs() - (h / 2.0 - r);
            // Most of the shape is away from its corners and edges and covered completely: nothing
            // has to be measured there.
            let inset = if qy <= 0.0 { 1.0 } else { r };
            let (from, to) = (x0.max(0), x1.min(self.w));
            let (mut inner, mut inner_end) = (to, to);
            if qy - r <= -0.5 && w > 2.0 * inset {
                inner = ((x + inset - 0.5).ceil() as i32).clamp(from, to.max(from));
                inner_end = ((x + w - inset - 0.5).floor() as i32 + 1).clamp(inner, to.max(inner));
                for xx in inner..inner_end {
                    self.put(xx, yy, colour(xx as f32 + 0.5, cy), alpha);
                }
            }
            for xx in (from..inner).chain(inner_end..to) {
                let cx = xx as f32 + 0.5;
                // Distance outside the shape (negative inside), rounded box SDF.
                let qx = (cx - (x + w / 2.0)).abs() - (w / 2.0 - r);
                let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r;
                let cov = (0.5 - outside).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.put(xx, yy, colour(cx, cy), cov * alpha);
                }
            }
        }
    }

    /// Soft shadow or glow of a rounded rectangle: `alpha` up to its edge, gone `blur` px further.
    #[allow(clippy::too_many_arguments)]
    pub fn shadow(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, blur: f32, c: COLORREF, alpha: f32) {
        let v = pixel(c);
        let _ = self.px();
        let (x0, x1) = ((x - blur).floor() as i32, (x + w + blur).ceil() as i32);
        let (y0, y1) = ((y - blur).floor() as i32, (y + h + blur).ceil() as i32);
        for yy in y0.max(0)..y1.min(self.h) {
            for xx in x0.max(0)..x1.min(self.w) {
                let qx = (xx as f32 + 0.5 - (x + w / 2.0)).abs() - (w / 2.0 - r);
                let qy = (yy as f32 + 0.5 - (y + h / 2.0)).abs() - (h / 2.0 - r);
                let outside = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
                let fade = 1.0 - (outside / blur).clamp(0.0, 1.0);
                self.put(xx, yy, v, alpha * fade * fade);
            }
        }
    }

    /// A line `thick` wide along the inside of a rounded rectangle's edge.
    #[allow(clippy::too_many_arguments)]
    pub fn ring(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, thick: f32, c: COLORREF) {
        let v = pixel(c);
        let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
        let _ = self.px();
        for yy in (y.floor() as i32).max(0)..((y + h).ceil() as i32).min(self.h) {
            for xx in (x.floor() as i32).max(0)..((x + w).ceil() as i32).min(self.w) {
                let qx = (xx as f32 + 0.5 - (x + w / 2.0)).abs() - (w / 2.0 - r);
                let qy = (yy as f32 + 0.5 - (y + h / 2.0)).abs() - (h / 2.0 - r);
                let outside = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
                let alpha = (0.5 - outside).clamp(0.0, 1.0) * (outside + thick + 0.5).clamp(0.0, 1.0);
                if alpha > 0.0 {
                    self.put(xx, yy, v, alpha);
                }
            }
        }
    }

    /// Lets what is in `r` step back by `share` towards what it lies on: the colour of the corner.
    pub fn step_back(&mut self, r: RECT, share: f32) {
        let (left, right) = (r.left.max(0), r.right.min(self.w));
        let (top, bottom) = (r.top.max(0), r.bottom.min(self.h));
        if left >= right || top >= bottom {
            return;
        }
        let (stride, share) = (self.w as usize, (share.clamp(0.0, 1.0) * 256.0) as i32);
        let px = self.px();
        let ground = px[top as usize * stride + left as usize];
        for y in top as usize..bottom as usize {
            for p in &mut px[y * stride + left as usize..y * stride + right as usize] {
                let part = |shift: u32| {
                    let (a, b) = ((*p >> shift & 255) as i32, (ground >> shift & 255) as i32);
                    ((a + (((b - a) * share) >> 8)) as u32) << shift
                };
                *p = *p & 0xFF00_0000 | part(0) | part(8) | part(16);
            }
        }
    }

    /// The smallest area that has everything in which the two pictures of one size differ.
    pub fn differs(&mut self, other: &mut Buffer) -> Option<RECT> {
        let w = self.w as usize;
        if self.size() != other.size() {
            return Some(rect(0, 0, self.w, self.h));
        }
        let (a, b) = (self.px(), other.px());
        let other_colour = |(a, b): (&u32, &u32)| (a ^ b) & 0xFF_FFFF != 0;
        let mut area: Option<RECT> = None;
        for (y, (a, b)) in a.chunks_exact(w).zip(b.chunks_exact(w)).enumerate() {
            if a == b {
                continue;
            }
            let Some(first) = a.iter().zip(b).position(other_colour) else { continue };
            let last = a.iter().zip(b).rposition(other_colour).unwrap_or(first);
            let (first, last, y) = (first as i32, last as i32 + 1, y as i32);
            let r = area.get_or_insert(RECT { left: first, top: y, right: last, bottom: y + 1 });
            (r.left, r.right, r.bottom) = (r.left.min(first), r.right.max(last), y + 1);
        }
        area
    }

    /// Takes the part of `other` from (x, y) on, as large as this buffer.
    pub fn take_from(&mut self, other: &Buffer, x: i32, y: i32) {
        unsafe {
            let _ = BitBlt(self.dc, 0, 0, self.w, self.h, Some(other.dc), x, y, SRCCOPY);
        }
    }

    /// Draws the part of `other` from (`from.0`, `from.1`) on into `to`, at opacity `alpha` (0..1).
    pub fn draw_part(&mut self, other: &Buffer, from: (i32, i32), to: RECT, alpha: f32) {
        let (w, h) = (to.right - to.left, to.bottom - to.top);
        unsafe {
            if alpha >= 1.0 {
                let _ = BitBlt(self.dc, to.left, to.top, w, h, Some(other.dc), from.0, from.1, SRCCOPY);
            } else {
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: (alpha.max(0.0) * 255.0) as u8, AlphaFormat: 0 };
                let _ = AlphaBlend(self.dc, to.left, to.top, w, h, other.dc, from.0, from.1, w, h, blend);
            }
        }
    }

    /// The dashboard's background: the theme's colour, a little lighter at the upper left.
    pub fn backdrop(&mut self, t: &Theme) {
        if t.name.is_empty() {
            return self.clear(t.bg);
        }
        let white = rgb(255, 255, 255);
        let (w, h) = (self.w as f32, self.h as f32);
        let neon = t.name == "Neon";
        // The design's linear gradients: angle, first colour, and where the second one is reached.
        let (angle, from, until) = if t.dark { (133.0_f32, mix(t.bg, white, 0.02), 0.66) } else { (145.0, mix(t.bg, white, 0.2), 0.7) };
        let (dy, dx) = (if neon { 135.0 } else { angle } - 90.0_f32).to_radians().sin_cos();
        let length = w * dx + h * dy;
        let stride = self.w as usize;
        for (i, p) in self.px().iter_mut().enumerate() {
            let (x, y) = ((i % stride) as f32, (i / stride) as f32);
            let at = ((x - w / 2.0) * dx + (y - h / 2.0) * dy) / length + 0.5;
            let c = if neon {
                // The palette's own blue (the cards on it are), not grey.
                let (a, middle, z) = (rgb(0x24, 0x27, 0x48), rgb(0x12, 0x14, 0x2A), rgb(0x09, 0x0C, 0x21));
                if at < 0.53 { mix(a, middle, at / 0.53) } else { mix(middle, z, (at - 0.53) / 0.47) }
            } else if t.name == "Black Vanilla" {
                // A warm light from above the upper left corner.
                let away = ((x - 0.09 * w) / (1.29 * w)).hypot((y + 0.28 * h) / (1.81 * h));
                mix(t.bg, rgb(0xFF, 0xE4, 0xA5), 0.055 * (1.0 - away / 0.58).max(0.0))
            } else {
                mix(from, t.bg, at / until)
            };
            *p = pixel(c);
        }
    }

    /// Card: 1 px stroke and fill, like Windows 11 cards.
    #[allow(clippy::too_many_arguments)]
    pub fn card(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, fill: COLORREF, stroke: COLORREF) {
        self.rrect(x, y, w, h, r, stroke, 1.0);
        self.rrect(x + 1.0, y + 1.0, w - 2.0, h - 2.0, (r - 1.0).max(0.0), fill, 1.0);
    }

    /// Anti-aliased ring of thickness `t` around (cx, cy): the arc runs clockwise from the top over
    /// `frac` (0..1) of the circle, with round ends; `frac` >= 1 draws the whole ring.
    #[allow(clippy::too_many_arguments)]
    pub fn arc(&mut self, cx: f32, cy: f32, r: f32, t: f32, frac: f32, c: COLORREF, alpha: f32) {
        if frac <= 0.0 {
            return;
        }
        let v = pixel(c);
        let _ = self.px();
        let tau = std::f32::consts::TAU;
        let sweep = frac.min(1.0) * tau;
        // The two ends, for the round caps.
        let end = |a: f32| (cx + r * a.sin(), cy - r * a.cos());
        let (s0, s1) = (end(0.0), end(sweep));
        let reach = r + t;
        for yy in (cy - reach).floor() as i32..=(cy + reach).ceil() as i32 {
            for xx in (cx - reach).floor() as i32..=(cx + reach).ceil() as i32 {
                let (x, y) = (xx as f32 + 0.5, yy as f32 + 0.5);
                let (dx, dy) = (x - cx, y - cy);
                // Angle clockwise from the top, 0..TAU.
                let mut a = dx.atan2(-dy);
                if a < 0.0 {
                    a += tau;
                }
                let sd = if frac >= 1.0 || a <= sweep {
                    (dx.hypot(dy) - r).abs() - t / 2.0
                } else {
                    (x - s0.0).hypot(y - s0.1).min((x - s1.0).hypot(y - s1.1)) - t / 2.0
                };
                let cov = (0.5 - sd).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.put(xx, yy, v, cov * alpha);
                }
            }
        }
    }

    /// Draws a size x size coverage mask (0-255) at (x, y) in colour `c`.
    pub fn mask(&mut self, x: i32, y: i32, size: i32, a: &[u8], c: COLORREF) {
        let v = pixel(c);
        let _ = self.px();
        for yy in 0..size {
            for xx in 0..size {
                let cov = a[(yy * size + xx) as usize];
                if cov > 0 {
                    self.put(x + xx, y + yy, v, cov as f32 / 255.0);
                }
            }
        }
    }

    pub fn circle(&mut self, cx: f32, cy: f32, r: f32, c: COLORREF, alpha: f32) {
        self.rrect(cx - r, cy - r, 2.0 * r, 2.0 * r, r, c, alpha);
    }

    /// Anti-aliased line of width `t`.
    #[allow(clippy::too_many_arguments)]
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, t: f32, c: COLORREF, alpha: f32) {
        let v = pixel(c);
        let _ = self.px();
        let (dx, dy) = (x1 - x0, y1 - y0);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        let half = t / 2.0;
        let (bx0, bx1) = ((x0.min(x1) - half - 1.0).floor() as i32, (x0.max(x1) + half + 1.0).ceil() as i32);
        let (by0, by1) = ((y0.min(y1) - half - 1.0).floor() as i32, (y0.max(y1) + half + 1.0).ceil() as i32);
        for yy in by0.max(0)..by1.min(self.h) {
            for xx in bx0.max(0)..bx1.min(self.w) {
                let (px, py) = (xx as f32 + 0.5, yy as f32 + 0.5);
                let u = (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0);
                let (ex, ey) = (x0 + u * dx - px, y0 + u * dy - py);
                let d = (ex * ex + ey * ey).sqrt();
                let cov = (half + 0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.put(xx, yy, v, cov * alpha);
                }
            }
        }
    }

    /// Anti-aliased line through `points`, `t` wide, with round ends. Each pixel is blended once,
    /// so the joints are not heavier than the rest.
    pub fn polyline(&mut self, points: &[(f32, f32)], t: f32, c: COLORREF, alpha: f32) {
        let Some(&first) = points.first() else { return };
        let half = t / 2.0;
        let bound = |v: f32, max: i32| (v as i32).clamp(0, max);
        let edge = |pick: fn(&(f32, f32)) -> f32| points.iter().map(pick).fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
        let ((left, right), (top, bottom)) = (edge(|p| p.0), edge(|p| p.1));
        let (x0, x1) = (bound((left - half - 1.0).floor(), self.w), bound((right + half + 2.0).ceil(), self.w));
        let (y0, y1) = (bound((top - half - 1.0).floor(), self.h), bound((bottom + half + 2.0).ceil(), self.h));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let stride = (x1 - x0) as usize;
        let mut cover = vec![0.0_f32; stride * (y1 - y0) as usize];
        // A single point is a dot.
        let dot = [first, first];
        for p in (if points.len() == 1 { &dot[..] } else { points }).windows(2) {
            let ((ax, ay), (bx, by)) = (p[0], p[1]);
            let (dx, dy) = (bx - ax, by - ay);
            let len2 = (dx * dx + dy * dy).max(1e-6);
            for yy in bound((ay.min(by) - half - 1.0).floor(), self.h).max(y0)..bound((ay.max(by) + half + 2.0).ceil(), self.h).min(y1) {
                for xx in bound((ax.min(bx) - half - 1.0).floor(), self.w).max(x0)..bound((ax.max(bx) + half + 2.0).ceil(), self.w).min(x1) {
                    let (px, py) = (xx as f32 + 0.5, yy as f32 + 0.5);
                    let u = (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0);
                    let d = (ax + u * dx - px).hypot(ay + u * dy - py);
                    let at = &mut cover[(yy - y0) as usize * stride + (xx - x0) as usize];
                    *at = at.max((half + 0.5 - d).clamp(0.0, 1.0));
                }
            }
        }
        let v = pixel(c);
        let _ = self.px();
        for yy in y0..y1 {
            for xx in x0..x1 {
                self.put(xx, yy, v, cover[(yy - y0) as usize * stride + (xx - x0) as usize] * alpha);
            }
        }
    }

    /// Fills below the line through `points` (x ascending) down to `bottom`, fading from `alpha` at
    /// `top` to nothing at `bottom`.
    pub fn area(&mut self, points: &[(f32, f32)], top: f32, bottom: f32, c: COLORREF, alpha: f32) {
        let v = pixel(c);
        let span = (bottom - top).max(1.0);
        let _ = self.px();
        for p in points.windows(2) {
            let ((ax, ay), (bx, by)) = (p[0], p[1]);
            for xx in (ax.round() as i32).max(0)..(bx.round() as i32).min(self.w) {
                let u = ((xx as f32 + 0.5 - ax) / (bx - ax).max(1e-6)).clamp(0.0, 1.0);
                let y = ay + (by - ay) * u;
                for yy in (y.round() as i32).max(0)..(bottom.round() as i32).min(self.h) {
                    self.put(xx, yy, v, alpha * (1.0 - (yy as f32 + 0.5 - top) / span).clamp(0.0, 1.0));
                }
            }
        }
    }

    /// Vertical gradient fill from the line down to `bottom` (the area under a chart line):
    /// column `x` gets `top_alpha` at `y` fading to 0 at `bottom`.
    pub fn column_fade(&mut self, x: i32, y: f32, bottom: f32, c: COLORREF, top_alpha: f32) {
        let v = pixel(c);
        let _ = self.px();
        let (y0, y1) = (y.ceil() as i32, bottom as i32);
        let span = (bottom - y).max(1.0);
        for yy in y0.max(0)..y1.min(self.h) {
            let a = top_alpha * (1.0 - (yy as f32 - y) / span);
            self.put(x, yy, v, a);
        }
    }

    // -- text --

    /// Draws `text` into `rc` (px) with GDI's DrawTextW and the given flags.
    pub fn text(&mut self, text: &str, font: HFONT, c: COLORREF, rc: RECT, flags: DRAW_TEXT_FORMAT) {
        // An empty Vec has no addressable UTF-16 buffer for DrawTextW (notably with DT_END_ELLIPSIS).
        if text.is_empty() {
            return;
        }
        let mut w: Vec<u16> = text.encode_utf16().collect();
        let mut rc = rc;
        unsafe {
            let old = SelectObject(self.dc, HGDIOBJ(font.0));
            SetTextColor(self.dc, c);
            DrawTextW(self.dc, &mut w, &mut rc, flags | DT_NOPREFIX);
            // The thin lines of a dark icon on a light surface come out pale: they are drawn twice.
            if let [0xE000..=0xF8FF] = w[..] {
                let (r, g, b) = split(c);
                if u32::from(r) + u32::from(g) + u32::from(b) < 3 * 0x80 {
                    DrawTextW(self.dc, &mut w, &mut rc, flags | DT_NOPREFIX);
                }
            }
            SelectObject(self.dc, old);
        }
    }

    /// Single line at (x, y) top-left; returns its width.
    pub fn text_at(&mut self, text: &str, font: HFONT, c: COLORREF, x: i32, y: i32) -> i32 {
        let sz = self.measure(text, font);
        self.text(text, font, c, RECT { left: x, top: y, right: x + sz.cx + 2, bottom: y + sz.cy }, DT_LEFT | DT_SINGLELINE);
        sz.cx
    }

    pub fn measure(&mut self, text: &str, font: HFONT) -> SIZE {
        if text.is_empty() {
            return SIZE::default();
        }
        let w: Vec<u16> = text.encode_utf16().collect();
        let mut sz = SIZE::default();
        unsafe {
            let old = SelectObject(self.dc, HGDIOBJ(font.0));
            let _ = GetTextExtentPoint32W(self.dc, &w, &mut sz);
            SelectObject(self.dc, old);
        }
        sz
    }

    pub(crate) fn wrapped_height(&mut self, text: &str, font: HFONT, width: i32) -> i32 {
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut bounds = rect(0, 0, width, 0);
        unsafe {
            let old = SelectObject(self.dc, HGDIOBJ(font.0));
            DrawTextW(self.dc, &mut wide, &mut bounds, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
            SelectObject(self.dc, old);
        }
        bounds.bottom
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bmp.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

/// COLORREF (0x00BBGGRR) as an opaque DIB pixel (0xFFRRGGBB).
pub fn pixel(c: COLORREF) -> u32 {
    let (r, g, b) = split(c);
    0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32
}

pub fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

pub fn offset(r: RECT, x: i32, y: i32) -> RECT {
    RECT { left: r.left + x, top: r.top + y, right: r.right + x, bottom: r.bottom + y }
}

// ---- hit areas ---------------------------------------------------------------------------------

/// Clickable areas registered while painting.
#[derive(Default)]
pub struct Hits {
    list: Vec<(RECT, u32)>,
}

impl Hits {
    pub fn clear(&mut self) {
        self.list.clear();
    }
    pub fn add(&mut self, r: RECT, id: u32) {
        self.list.push((r, id));
    }
    pub fn at(&self, x: i32, y: i32) -> Option<u32> {
        self.list.iter().rev().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom).map(|(_, id)| *id)
    }
    pub fn rect_of(&self, id: u32) -> Option<RECT> {
        self.list.iter().find(|(_, i)| *i == id).map(|(r, _)| *r)
    }
    /// All areas in the order in which they were added.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (RECT, u32)> + '_ {
        self.list.iter().copied()
    }
    /// Takes over areas registered in a part of the window that starts at (x, y).
    pub(crate) fn append_at(&mut self, contents: Self, x: i32, y: i32) {
        self.list.extend(contents.list.into_iter().map(|(r, id)| (offset(r, x, y), id)));
    }
    /// Keep controls entirely inside the scrollable viewport, including native edits they open.
    pub(crate) fn append_viewport(&mut self, contents: Self, top: i32, height: i32) {
        for (mut r, id) in contents.list {
            if r.top >= 0 && r.bottom <= height {
                r.top += top;
                r.bottom += top;
                self.add(r, id);
            }
        }
    }
}

// ---- window frame ------------------------------------------------------------------------------

pub(crate) fn copy_to_clipboard(hwnd: HWND, text: &str) -> bool {
    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = text.replace('\n', "\r\n").encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * size_of::<u16>()) else { return false };
        let p = GlobalLock(mem) as *mut u16;
        if p.is_null() {
            let _ = GlobalFree(Some(mem));
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
        let _ = GlobalUnlock(mem);
        let copied = if OpenClipboard(Some(hwnd)).is_ok() {
            let ok = EmptyClipboard().is_ok() && SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0))).is_ok();
            let _ = CloseClipboard();
            ok
        } else {
            false
        };
        if !copied {
            let _ = GlobalFree(Some(mem));
        }
        copied
    }
}

/// Dark or light title bar in the window's own background colour, rounded corners (Windows 11).
pub fn style_frame(hwnd: HWND, t: &Theme) {
    unsafe {
        let dark: i32 = t.dark as i32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(20), &dark as *const i32 as *const c_void, 4);
        let caption = t.bg.0;
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(35), &caption as *const u32 as *const c_void, 4);
        let round: i32 = 2; // DWMWCP_ROUND
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(33), &round as *const i32 as *const c_void, 4);
    }
}

/// `style_frame` for a window that draws its own header: the thin outline in the theme's colour.
pub fn style_borderless(hwnd: HWND, t: &Theme) {
    style_frame(hwnd, t);
    let outline = t.stroke.0;
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(34), &outline as *const u32 as *const c_void, 4); // DWMWA_BORDER_COLOR
    }
}

/// Drawn button: rounded, accent (primary) or neutral, with a hover tint.
#[allow(clippy::too_many_arguments)]
pub fn button(b: &mut Buffer, fonts: &mut Fonts, t: &Theme, s: f32, r: RECT, label: &str, primary: bool, hover: f32, enabled: bool) {
    let (x, y, w, h) = (r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32);
    let (fill, fg) = if primary {
        (if t.dark { mix(t.accent, rgb(255, 255, 255), 0.12 * hover) } else { mix(t.accent, rgb(0, 0, 0), 0.12 * hover) }, t.on_accent)
    } else {
        (mix(t.button, t.button_hover, hover), t.text)
    };
    let (fill, fg) = if enabled { (fill, fg) } else { (mix(t.button, t.bg, 0.5), t.faint) };
    if primary && enabled {
        b.rrect(x, y, w, h, 4.0 * s, fill, 1.0);
    } else {
        b.card(x, y, w, h, 4.0 * s, fill, t.stroke);
    }
    let f = fonts.get((14.0 * s).round() as i32, 400, Face::Text);
    b.text(label, f, fg, r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
}

// ---- the earbuds icon ----------------------------------------------------------------------------

/// Top and bottom of the earbuds' outline, as parts of the icon's size (for lining it up with glyphs).
pub const EARBUDS_INK: (f32, f32) = (0.13, 0.955);

/// Opacity of a bud that is not reporting (asleep or in the closed case).
const BUD_OFF: u32 = 110;

/// Coverage (0-255, size x size) of the earbuds icon in the outline style of the Fluent glyphs: two
/// buds with stems, the ear tips facing each other. A side that is off is drawn faint.
pub fn earbuds_icon(size: i32, left_on: bool, right_on: bool) -> Vec<u8> {
    let n = size.max(8);
    let s = n as f32;
    // Signed distances in units of the icon size (the right bud; the left one is its mirror).
    fn ellipse(x: f32, y: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> f32 {
        (((x - cx) / rx).hypot((y - cy) / ry) - 1.0) * rx.min(ry)
    }
    fn capsule(x: f32, y: f32, (ax, ay): (f32, f32), (bx, by): (f32, f32), r: f32) -> f32 {
        let (px, py, dx, dy) = (x - ax, y - ay, bx - ax, by - ay);
        let h = ((px * dx + py * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        (px - dx * h).hypot(py - dy * h) - r
    }
    fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
        let h = (k - (a - b).abs()).max(0.0) / k;
        a.min(b) - h * h * k / 4.0
    }
    let body = |x: f32, y: f32| {
        let head = ellipse(x, y, 0.80, 0.31, 0.15, 0.145);
        smooth_min(head, capsule(x, y, (0.845, 0.38), (0.89, 0.86), 0.06), 0.06)
    };
    let tip = |x: f32, y: f32| ellipse(x, y, 0.635, 0.37, 0.05, 0.06);
    let stroke = (s / 14.0).max(1.0) / s;
    let ss = 4;
    let mut out = vec![0u8; (n * n) as usize];
    for py in 0..n {
        for px in 0..n {
            let left = px * 2 < n;
            let mut hits = 0;
            for sy in 0..ss {
                for sx in 0..ss {
                    let x = (px as f32 + (sx as f32 + 0.5) / ss as f32) / s;
                    let y = (py as f32 + (sy as f32 + 0.5) / ss as f32) / s;
                    let x = if left { 1.0 - x } else { x };
                    if body(x, y).abs() <= stroke / 2.0 || tip(x, y) <= stroke * 0.2 {
                        hits += 1;
                    }
                }
            }
            let cover = hits * 255 / (ss * ss) as u32;
            let on = if left { left_on } else { right_on };
            out[(py * n + px) as usize] = if on { cover } else { cover * BUD_OFF / 255 } as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shape is drawn in two ways, the middle without measuring: no pixel may tell them apart.
    #[test]
    fn rounded_rectangles_have_the_coverage_of_their_outline() {
        let (black, white) = (rgb(0, 0, 0), rgb(255, 255, 255));
        for (x, y, w, h, r) in [(3.0, 2.0, 40.0, 30.0, 6.0), (2.4, 1.7, 33.3, 21.6, 5.2), (4.5, 4.5, 20.0, 20.0, 10.0), (1.2, 3.6, 30.0, 8.5, 0.0), (5.0, 5.0, 1.0, 12.0, 4.0), (-6.0, -4.0, 60.0, 50.0, 9.0), (7.3, 6.0, 25.0, 0.4, 3.0)] {
            for alpha in [1.0_f32, 0.35] {
                let mut b = Buffer::new(48, 40).unwrap();
                b.clear(black);
                b.rrect(x, y, w, h, r, white, alpha);
                let r = (r as f32).min(w / 2.0).min(h / 2.0);
                let drawn = b.px().to_vec();
                for (i, p) in drawn.iter().enumerate() {
                    let (cx, cy) = ((i % 48) as f32 + 0.5, (i / 48) as f32 + 0.5);
                    let (qx, qy) = ((cx - (x + w / 2.0)).abs() - (w / 2.0 - r), (cy - (y + h / 2.0)).abs() - (h / 2.0 - r));
                    let outside = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
                    let mut want = Buffer::new(1, 1).unwrap();
                    want.clear(black);
                    want.put(0, 0, pixel(white), (0.5 - outside).clamp(0.0, 1.0) * alpha);
                    let (got, want) = ((p & 0xFF) as i32, (want.px()[0] & 0xFF) as i32);
                    assert!((got - want).abs() <= 1, "({cx}, {cy}) of {:?}: {got} instead of {want}", (x, y, w, h, r, alpha));
                }
            }
        }
    }

    #[test]
    fn dib_pixels_match_the_allocated_size() {
        for (width, height, expected) in [(0, -1, (1, 1)), (7, 3, (7, 3)), (1920, 1080, (1920, 1080))] {
            let mut buffer = Buffer::new(width, height).unwrap();
            assert_eq!(buffer.size(), expected);
            let pixels = buffer.px();
            assert_eq!(pixels.len(), expected.0 as usize * expected.1 as usize);
            assert_eq!(*pixels.last().unwrap(), 0);
            *pixels.last_mut().unwrap() = u32::MAX;
        }
        assert!(Buffer::new(i32::MAX, i32::MAX).is_none());
    }

    #[test]
    fn tween_reaches_target() {
        let mut t = Tween::new(0.0);
        assert_eq!(t.value(), 0.0);
        t.go(10.0, 1.0);
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(!t.running());
        assert!((t.value() - 10.0).abs() < 1e-4);
    }

    #[test]
    fn buffer_shapes() {
        let mut b = Buffer::new(40, 20).unwrap();
        b.clear(rgb(0, 0, 0));
        b.rrect(0.0, 0.0, 40.0, 20.0, 6.0, rgb(255, 255, 255), 1.0);
        let px = b.px();
        assert_eq!(px[10 * 40 + 20] & 0xFFFFFF, 0xFFFFFF); // centre filled
        assert_eq!(px[0] & 0xFFFFFF, 0); // rounded corner left out
        assert!(px[2] & 0xFF > 0 && px[2] & 0xFF < 255 || px[40 + 1] & 0xFF > 0); // anti-aliased edge
        let mut hits = Hits::default();
        hits.add(rect(0, 0, 10, 10), 1);
        hits.add(rect(5, 5, 10, 10), 2);
        assert_eq!(hits.at(6, 6), Some(2));
        assert_eq!(hits.at(1, 1), Some(1));
        assert_eq!(hits.at(30, 30), None);
    }

    #[test]
    fn dashboard_palettes_use_the_design_colours() {
        let t = Theme::onyx();
        assert!(t.dark && !Theme::pearl().dark);
        assert_eq!((t.bg, t.panel, t.card), (rgb(0x09, 0x09, 0x09), rgb(0x11, 0x11, 0x11), rgb(0x15, 0x15, 0x15)));
        assert_eq!((t.stroke, t.button, t.text), (rgb(0x2B, 0x2B, 0x2B), rgb(0x24, 0x24, 0x24), rgb(0xF7, 0xF7, 0xF7)));
        assert_eq!((t.dim, t.accent, t.blue), (rgb(0xA9, 0xA9, 0xA9), rgb(0xE8, 0xE8, 0xE8), rgb(0x9E, 0xB5, 0xCF)));
        // A slider's track stays visible on the selected row.
        for t in [Theme::onyx(), Theme::pearl()] {
            let (row, track) = (split(mix(t.card, t.accent, 0.16)).0, split(t.track).0);
            assert!(row.abs_diff(track) >= 12, "{row} {track}");
        }
    }

    #[test]
    fn a_polyline_is_even_and_the_area_below_it_fades_out() {
        let white = rgb(255, 255, 255);
        let mut b = Buffer::new(60, 40).unwrap();
        b.clear(rgb(0, 0, 0));
        let points: Vec<(f32, f32)> = (0..=10).map(|i| (5.0 + 5.0 * i as f32, 10.0)).collect();
        b.polyline(&points, 1.5, white, 1.0);
        let px = b.px();
        let column = |x: i32| (0..40).map(|y| px[(y * 60 + x) as usize] & 0xFF).collect::<Vec<_>>();
        assert!((7..53).all(|x| column(x) == column(8)), "no heavier spots at the joints");
        assert!(column(1).iter().all(|v| *v == 0));
        b.clear(rgb(0, 0, 0));
        b.area(&[(5.0, 10.0), (55.0, 10.0)], 10.0, 36.0, white, 0.5);
        let px = b.px();
        let at = |x: i32, y: i32| px[(y * 60 + x) as usize] & 0xFF;
        assert!(at(30, 9) == 0 && at(30, 10) > 100 && at(30, 22) < at(30, 12) && at(30, 35) < 8 && at(30, 37) == 0);
        // One reading: a dot and no area; none: nothing.
        b.clear(rgb(0, 0, 0));
        b.area(&[(30.0, 20.0)], 10.0, 36.0, white, 0.5);
        b.polyline(&[], 2.0, white, 1.0);
        assert!(b.px().iter().all(|v| v & 0xFF == 0));
        b.polyline(&[(30.0, 20.0)], 2.0, white, 1.0);
        assert!(b.px()[20 * 60 + 30] & 0xFF > 100);
    }

    #[test]
    fn devices_take_the_colours_of_a_theme_in_turn() {
        let theme = |name, dark| Theme::of(palettes::find(name, dark).unwrap());
        let onyx = theme("Onyx", true);
        assert!((0..5).all(|i| onyx.for_device(i).accent == onyx.hot));
        let prism = theme("Prism", false);
        let accents: Vec<COLORREF> = (0..6).map(|i| prism.for_device(i).accent).collect();
        assert_eq!(accents[5], accents[0]);
        assert!((1..5).all(|i| accents[i] != accents[0]));
        // Whatever device is shown, power has a colour of its own, also after switching around.
        for p in &palettes::PALETTES {
            let mut t = Theme::of(p);
            for i in [0, 1, 2, 3, 1, 0] {
                t = t.for_device(i);
                assert!(t.accent != t.blue, "{} {i}", p.name);
                assert_eq!(t.hot, Theme::of(p).hot);
            }
        }
    }

    #[test]
    fn backgrounds_stay_close_to_the_theme_and_shadows_fade() {
        for p in &palettes::PALETTES {
            let t = Theme::of(p);
            let mut b = Buffer::new(120, 90).unwrap();
            b.backdrop(&t);
            let last = b.px()[120 * 90 - 1];
            assert_eq!(last & 0xFF_FFFF, if p.name == "Neon" { 0x090C21 } else { p.back } & 0xFF_FFFF, "{}", p.name);
        }
        let mut b = Buffer::new(100, 100).unwrap();
        b.clear(rgb(255, 255, 255));
        b.shadow(30.0, 30.0, 40.0, 40.0, 8.0, 20.0, rgb(0, 0, 0), 0.5);
        let px = b.px();
        let at = |x: usize| px[50 * 100 + x] & 0xFF;
        assert!(at(50) < 135 && at(25) > at(50) && at(15) > at(25) && at(5) == 255);
    }

    #[test]
    fn colours_mix() {
        assert_eq!(mix(rgb(0, 0, 0), rgb(200, 100, 50), 0.5), rgb(100, 50, 25));
        assert_eq!(pixel(rgb(1, 2, 3)), 0xFF01_0203);
    }
}
