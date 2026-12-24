//! Widgets an add-on draws itself (docs/ADDONS.md, "Drawing"): BatteryHub asks for a picture of a
//! widget and puts it on the screen. An official add-on is asked in this process, through its
//! export `bh_addon_draw`; a program writes its picture into memory it shares with BatteryHub.
use std::ffi::c_void;
use std::sync::Mutex;

/// The widget as a row on the taskbar, as a card off it, as its hover card, as its icon (only its
/// alpha counts), and as its icon where its label stands beside it.
pub const ROW: u32 = 0;
pub const CARD: u32 = 1;
pub const HOVER: u32 = 2;
pub const ICON: u32 = 3;
pub const BARE: u32 = 4;

/// What is asked for: `h` px high (the row, the icon), `scale` px for one at 100 %, dark text for
/// a `light` taskbar, `room` px free on the left of a card with a back of its own (the grip).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Ask {
    pub view: u32,
    pub h: i32,
    pub scale: f32,
    pub light: bool,
    pub room: i32,
}

#[derive(Clone, Default)]
pub struct Picture {
    /// `w` x `h` premultiplied 0xAARRGGBB.
    pub px: Vec<u32>,
    pub w: i32,
    pub h: i32,
    /// Ms until it looks different by itself; 1: as soon as can be, 0: not before the add-on says so.
    pub next: u32,
    /// Another number: something else is shown, and the one blends into the other.
    pub look: u64,
    /// Where a click is for the add-on: left, top, right, bottom.
    pub areas: Vec<[i32; 4]>,
    /// A card with a back of its own; without one it lies on BatteryHub's plate.
    pub backed: bool,
}

// As in addons/draw.rs.
#[repr(C)]
struct RawAsk {
    key: *const u8,
    key_len: usize,
    view: u32,
    h: i32,
    scale: f32,
    light: u32,
    room: i32,
    colors: *const u32,
    colors_len: usize,
    name: *const u8,
    name_len: usize,
}

#[repr(C)]
struct RawPicture {
    px: *const u32,
    w: i32,
    h: i32,
    next_ms: u32,
    look: u64,
    areas: *const [i32; 4],
    areas_len: usize,
    backed: u32,
}

type Take = extern "C" fn(*mut c_void, *const RawPicture);
type Draw = unsafe extern "C" fn(*const RawAsk, *mut c_void, Take) -> i32;

/// Most pixels of one picture: as much as the shared memory holds.
pub const MOST: usize = 1 << 20;

/// The running add-ons' `bh_addon_draw`.
static DRAWS: Mutex<Vec<(String, usize)>> = Mutex::new(Vec::new());

/// The add-on `id` runs in this process now, and draws with `f` (0: it does not, or ended).
pub(super) fn register(id: &str, f: usize) {
    let mut all = DRAWS.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|d| d.0 != id);
    if f != 0 {
        all.push((id.to_owned(), f));
    }
}

/// The add-on `id` runs in this process and draws.
pub fn here(id: &str) -> bool {
    DRAWS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|d| d.0 == id)
}

struct Got {
    copy: fn(&[u32]) -> Vec<u32>,
    picture: Option<Picture>,
}

extern "C" fn take(ctx: *mut c_void, p: *const RawPicture) {
    let (got, p) = unsafe { (&mut *(ctx as *mut Got), &*p) };
    let n = p.w.max(0) as usize * p.h.max(0) as usize;
    if n == 0 || n > MOST || p.px.is_null() {
        return;
    }
    let areas = if p.areas.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(p.areas, p.areas_len) }.to_vec() };
    got.picture = Some(Picture { px: (got.copy)(unsafe { std::slice::from_raw_parts(p.px, n) }), w: p.w, h: p.h, next: p.next_ms, look: p.look, areas, backed: p.backed != 0 });
}

/// The picture of the widget `key` from the add-on `id` in this process; its pixels are copied by
/// `copy`. `colors`: the dashboard's theme, and `name`: what the user calls it, for the hover card.
pub fn ask(id: &str, key: &str, a: &Ask, colors: &[u32], name: &str, copy: fn(&[u32]) -> Vec<u32>) -> Option<Picture> {
    let f = DRAWS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|d| d.0 == id)?.1;
    // What was registered is the export of a DLL that is never unloaded.
    let f: Draw = unsafe { std::mem::transmute(f) };
    let raw = RawAsk { key: key.as_ptr(), key_len: key.len(), view: a.view, h: a.h, scale: a.scale, light: a.light as u32, room: a.room, colors: colors.as_ptr(), colors_len: colors.len(), name: name.as_ptr(), name_len: name.len() };
    let mut got = Got { copy, picture: None };
    unsafe { f(&raw, (&mut got as *mut Got).cast(), take) };
    got.picture
}
