//! The music in full screen: the song on the left with its buttons and volume, its lyrics on the
//! right, over the blurred cover. Opened from the music widget's menu; Esc or a click on nothing
//! closes it. It fades and rises in, and fades and sinks out.
use crate::paint::{self, Button};
use crate::state;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::Sender;
use std::time::Instant;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::{GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleHandleExW};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetThreadDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

const CLASS: windows::core::PCWSTR = w!("BatteryHubMusicStage");
/// How often what barely moves is drawn: the progress, or anything while the music is paused.
const SLOW_MS: u32 = 100;
const IN_SECS: f32 = 0.35;
const OUT_SECS: f32 = 0.25;

/// The window, while it is open.
static STAGE: AtomicIsize = AtomicIsize::new(0);
/// Asks the window to fade out.
const WM_LEAVE: u32 = WM_APP + 1;

thread_local! {
    static OPENED: Cell<Option<Instant>> = const { Cell::new(None) };
    static CLOSING: Cell<Option<Instant>> = const { Cell::new(None) };
    /// Where its buttons send the player's commands.
    static PLAYER: RefCell<Option<Sender<String>>> = const { RefCell::new(None) };
    /// The song it was drawn for (title, size), its blurred backdrop, what stays the same over it
    /// (the cover, the names) and the two together.
    static BACK: RefCell<Option<(String, i32, i32, Vec<u32>, Vec<u32>, Vec<u32>)>> = const { RefCell::new(None) };
    /// The picture as it was drawn last; `None`: all of it is to be drawn.
    static PICTURE: RefCell<Option<Vec<u32>>> = const { RefCell::new(None) };
    /// When the controls were last drawn, with the volume they showed.
    static CONTROLS: Cell<Option<(Instant, Option<f32>)>> = const { Cell::new(None) };
    /// The line the lyrics stood still on when all of them were drawn last.
    static RESTED: Cell<Option<isize>> = const { Cell::new(None) };
    /// The line at rest and where the edge of its sweep was when it was drawn last.
    static SWEPT: Cell<Option<(isize, (i32, i32, f32))>> = const { Cell::new(None) };
    /// How solid the window was made last: saying it again would compose the whole screen anew.
    static SOLID: Cell<Option<u8>> = const { Cell::new(None) };
    /// The bitmap the window is painted from: (dc, bitmap, its pixels, width, height).
    static SURFACE: Cell<Option<(HDC, HBITMAP, *mut u32, i32, i32)>> = const { Cell::new(None) };
}

pub fn is_open() -> bool {
    STAGE.load(Ordering::Relaxed) != 0
}

/// Opens it on the monitor the mouse is on, or closes it.
pub fn toggle(player: Sender<String>) {
    if is_open() {
        close();
    } else {
        std::thread::spawn(move || run(player));
    }
}

/// It fades out, then the window goes.
pub fn close() {
    let h = STAGE.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), WM_LEAVE, WPARAM(0), LPARAM(0));
        }
    }
}

fn leave() {
    if CLOSING.get().is_none() {
        CLOSING.set(Some(Instant::now()));
    }
}

/// The window's thread, until it is closed.
fn run(player: Sender<String>) {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // This DLL's own window class: a newer copy of it in the same process has one of its own.
        let mut dll = HMODULE::default();
        let _ = GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, windows::core::PCWSTR(run as *const () as *const u16), &mut dll);
        let hinst = HINSTANCE(dll.0);
        let wc = WNDCLASSW { lpfnWndProc: Some(proc_), hInstance: hinst, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), lpszClassName: CLASS, ..Default::default() };
        RegisterClassW(&wc);
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST), &mut mi);
        let r = mi.rcMonitor;
        let Ok(h) = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, CLASS, w!("BatteryHub"), WS_POPUP, r.left, r.top, r.right - r.left, r.bottom - r.top, None, None, Some(hinst), None) else { return };
        if STAGE.compare_exchange(0, h.0 as isize, Ordering::Relaxed, Ordering::Relaxed).is_err() {
            // Opened twice at once.
            let _ = DestroyWindow(h);
            return;
        }
        OPENED.set(Some(Instant::now()));
        // The player says its volume, for the volume line.
        state::set_volume(None, &player);
        PLAYER.set(Some(player));
        draw(h);
        let _ = ShowWindow(h, SW_SHOW);
        let _ = SetForegroundWindow(h);
        let mut msg = MSG::default();
        let mut last = Instant::now();
        loop {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    return;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // With the screen's own beat, so nothing stutters; every other one on a fast screen.
            let wait = if is_open() && last.elapsed().as_millis() >= 12 {
                last = Instant::now();
                draw(h)
            } else {
                0
            };
            if wait > 0 {
                MsgWaitForMultipleObjectsEx(None, wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            } else {
                let t = Instant::now();
                let _ = windows::Win32::Graphics::Dwm::DwmFlush();
                // With the screen off it does not wait.
                if t.elapsed().as_millis() < 1 {
                    std::thread::sleep(std::time::Duration::from_millis(4));
                }
            }
        }
    }
}

fn press(b: Button) {
    PLAYER.with_borrow(|p| p.iter().for_each(|p| state::press(b, p)));
}

/// The part `r` (left, top, right, bottom) of the picture on the screen: of it, what changed.
fn push(h: HWND, px: &[u32], (w, ht): (i32, i32), r: (i32, i32, i32, i32)) {
    unsafe {
        let screen = GetDC(Some(h));
        if SURFACE.get().is_none_or(|k| (k.3, k.4) != (w, ht)) {
            forget_surface();
            let dc = CreateCompatibleDC(Some(screen));
            let bmi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -ht, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            if let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                SelectObject(dc, bmp.into());
                SURFACE.set(Some((dc, bmp, bits.cast(), w, ht)));
            } else {
                let _ = DeleteDC(dc);
            }
        }
        if let Some((dc, _, bits, ..)) = SURFACE.get()
            && px.len() == (w * ht) as usize
        {
            let shown = std::slice::from_raw_parts_mut(bits, px.len());
            if let Some((x, y, x2, y2)) = taken_over(shown, px, w as usize, r) {
                let _ = BitBlt(screen, x, y, x2 - x, y2 - y, Some(dc), x, y, SRCCOPY);
                let _ = GdiFlush();
            }
        }
        ReleaseDC(Some(h), screen);
    }
}

/// Copies what differs in the part `r` of `to` from `from` (both `w` wide); where that was.
fn taken_over(to: &mut [u32], from: &[u32], w: usize, r: (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let mut all: Option<(i32, i32, i32, i32)> = None;
    for y in r.1..r.3 {
        let row = y as usize * w + r.0 as usize..y as usize * w + r.2 as usize;
        let (a, b) = (&mut to[row.clone()], &from[row]);
        let Some(first) = a.iter().zip(b).position(|(a, b)| a != b) else { continue };
        let end = a.iter().zip(b).rposition(|(a, b)| a != b).map_or(first, |i| i + 1);
        a[first..end].copy_from_slice(&b[first..end]);
        let (x, x2) = (r.0 + first as i32, r.0 + end as i32);
        all = Some(all.map_or((x, y, x2, y + 1), |o| (o.0.min(x), o.1, o.2.max(x2), y + 1)));
    }
    all
}

#[cfg(test)]
#[test]
fn only_what_changed_in_the_part_is_taken_over() {
    let from: Vec<u32> = (0..100).collect();
    let mut to = from.clone();
    (to[23], to[36], to[99]) = (0, 0, 0);
    assert_eq!(taken_over(&mut to, &from, 10, (1, 1, 9, 9)), Some((3, 2, 7, 4)));
    assert_eq!((to[23], to[36], to[99]), (23, 36, 0));
    assert_eq!(taken_over(&mut to, &from, 10, (1, 1, 9, 9)), None);
}

fn forget_surface() {
    if let Some((dc, bmp, ..)) = SURFACE.take() {
        unsafe {
            let _ = DeleteDC(dc);
            let _ = DeleteObject(bmp.into());
        }
    }
}

fn size_of_window(h: HWND) -> (RECT, i32, i32, f32) {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(h, &mut r);
    }
    let ht = r.bottom - r.top;
    // Sized by the screen, not its DPI: on a big screen the words are big.
    let s = (ht as f32 / 720.0).max(unsafe { GetDpiForWindow(h) }.max(96) as f32 / 96.0);
    (r, r.right - r.left, ht, s)
}

/// Draws what is to be drawn now; how many ms until the next time (0: the screen's next frame).
fn draw(h: HWND) -> u32 {
    let ease = |t: f32| 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3);
    let shown = match CLOSING.get() {
        Some(t) => 1.0 - ease(t.elapsed().as_secs_f32() / OUT_SECS),
        None => ease(OPENED.get().map_or(1.0, |t| t.elapsed().as_secs_f32() / IN_SECS)),
    };
    let Some(n) = state::now().filter(|_| shown > 0.001 || CLOSING.get().is_none()) else {
        unsafe {
            let _ = DestroyWindow(h);
        }
        return SLOW_MS;
    };
    let (_, w, ht, s) = size_of_window(h);
    if w <= 0 || ht <= 0 {
        return SLOW_MS;
    }
    let volume = paint::volume_level();
    // A cover that comes after the song began is a new picture too.
    let song = format!("{}\n{}\n{:?}", n.title, n.artist, n.cover_file.as_ref().map(std::sync::Arc::as_ptr));
    let new_song = BACK.with_borrow(|b| b.as_ref().is_none_or(|b| b.0 != song || b.1 != w || b.2 != ht));
    let lift = ((1.0 - shown) * 40.0 * s) as i32;
    BACK.with_borrow_mut(|b| {
        if new_song {
            // The big things are drawn once a song, not at every frame.
            let side = paint::stage_plan(w, ht, s).side;
            let big = n.cover_file.as_ref().and_then(|bytes| paint::cover_sized(bytes, side).ok());
            let back = paint::stage_back(&n, w, ht);
            let still = paint::stage_still(&n, big.as_deref().map(|c| (c, side)), w, ht, s);
            let both = paint::stage_base(&back, &still, w, ht, 0);
            *b = Some((song.clone(), w, ht, back, still, both));
        }
    });
    let moving = shown < 1.0 || CLOSING.get().is_some();
    let buttons = paint::stage_buttons_move(&n);
    let words = n.playing && n.lyrics.as_ref().is_some_and(|l| !l.is_empty());
    BACK.with_borrow(|b| {
        let Some((.., back, still, both)) = b.as_ref() else { return };
        // While the column stands still only the line in the middle changes.
        let rest = paint::line_at_rest(&n);
        let sweep = rest.and_then(|j| Some((j, paint::stage_sweep(&n, w, ht, s, j)?)));
        let mut middle = paint::stage_line(w, ht, s);
        // And of that line only the edge of the sweep, from where it was to where it is.
        if let (Some((i, was)), Some((j, now))) = (SWEPT.replace(sweep), sweep)
            && (i, was.2) == (j, now.2)
        {
            (middle.0, middle.2) = (was.0.clamp(middle.0, middle.2), now.1.clamp(middle.0, middle.2));
        }
        let line = rest.filter(|_| RESTED.replace(rest) == rest).map_or(paint::Words::All, |j| paint::Words::Line(j, middle.0, middle.2));
        let kept = PICTURE.take().filter(|p| !new_song && lift == 0 && p.len() == both.len());
        let px = if let Some(mut px) = kept {
            // Only the parts that move: the rest is on the screen already.
            let controls = buttons || CONTROLS.get().is_none_or(|c| c.1 != volume || c.0.elapsed().as_millis() as u32 >= SLOW_MS);
            let which = [controls, true];
            let mut parts = paint::stage_parts(w, ht, s);
            if line != paint::Words::All {
                parts[1] = middle;
            }
            for r in parts.iter().zip(which).filter(|p| p.1).map(|p| p.0) {
                for y in r.1..r.3 {
                    let row = (y * w + r.0) as usize..(y * w + r.2) as usize;
                    px[row.clone()].copy_from_slice(&both[row]);
                }
            }
            if controls {
                CONTROLS.set(Some((Instant::now(), volume)));
            }
            let px = paint::stage(&n, px, w, ht, s, 0, volume, (controls, line));
            parts.iter().zip(which).filter(|p| p.1).for_each(|p| push(h, &px, (w, ht), *p.0));
            px
        } else {
            let base = if lift == 0 { both.clone() } else { paint::stage_base(back, still, w, ht, lift) };
            let px = paint::stage(&n, base, w, ht, s, lift, volume, (true, paint::Words::All));
            push(h, &px, (w, ht), (0, 0, w, ht));
            px
        };
        // Drawn lower than its place: the next one is drawn whole again.
        PICTURE.set(Some(px).filter(|_| lift == 0));
    });
    let solid = Some((255.0 * shown) as u8);
    if SOLID.replace(solid) != solid {
        unsafe {
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), solid.unwrap_or(255), LWA_ALPHA);
        }
    }
    if moving || buttons || words { 0 } else { SLOW_MS }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                if let Some((from, _, _, w, h)) = SURFACE.get() {
                    let _ = BitBlt(dc, 0, 0, w, h, Some(from), 0, 0, SRCCOPY);
                }
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_LEAVE => {
                leave();
                LRESULT(0)
            }
            WM_KEYDOWN => {
                match wp.0 {
                    0x1B => leave(),
                    0x20 => press(paint::Button::Play),
                    0x25 => press(paint::Button::Previous),
                    0x27 => press(paint::Button::Next),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                let (_, w, ht, s) = size_of_window(hwnd);
                match paint::stage_hit(w, ht, s, x, y) {
                    Some(paint::StageHit::Button(b)) => press(b),
                    Some(paint::StageHit::Volume(v)) => {
                        PLAYER.with_borrow(|p| p.iter().for_each(|p| state::set_volume(Some(v), p)));
                    }
                    None => leave(),
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                leave();
                LRESULT(0)
            }
            WM_DESTROY => {
                STAGE.store(0, Ordering::Relaxed);
                forget_surface();
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
