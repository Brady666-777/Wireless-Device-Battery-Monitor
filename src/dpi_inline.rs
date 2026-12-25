//! The in-place DPI editor: a borderless box that sits exactly on the hover card's DPI chip
//! whose "Modify DPI" menu item was chosen. It only looks like the chip turned into an input
//! field: the chip itself is drawn pixels on a layered, never-activated popup and cannot own
//! a native edit control, so this is a small topmost window over it. It takes the keyboard,
//! Enter saves (Razer or Logitech write on a worker thread), Esc or losing focus cancels.
//!
//! Runs inside the taskbar process: the window shares its message loop.
use std::cell::RefCell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::SetWindowTheme;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::gui::{Face, Fonts, Theme};

const CLASS: PCWSTR = w!("BatteryHub.DpiInline");
const ID_EDIT: i32 = 100;
const EM_SETSEL: u32 = 0xB1;
const EM_LIMITTEXT: u32 = 0xC5;
const ES_NUMBER: u32 = 0x2000;
const WA_ACTIVE: usize = 1;
const WA_CLICKACTIVE: usize = 2;

#[derive(Clone, Copy)]
pub enum Target {
    Chip(usize),
    Profile { token: u8, count: usize },
}

struct Editor {
    hwnd: HWND,
    edit: HWND,
    owner: HWND,
    msg: u32,
    theme: Theme,
    s: f32,
    active: bool,
    vid: u16,
    pid: u16,
    target: Target,
    key: String,
    fonts: Fonts,
    bg_brush: HBRUSH,
    frame_brush: HBRUSH,
}

impl Drop for Editor {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.bg_brush.0));
            let _ = DeleteObject(HGDIOBJ(self.frame_brush.0));
        }
    }
}

thread_local! {
    static ED: RefCell<Option<Editor>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Editor) -> R) -> Option<R> {
    ED.with(|e| e.try_borrow_mut().ok().and_then(|mut e| e.as_mut().map(f)))
}

fn wnd() -> Option<HWND> {
    ED.with(|e| e.borrow().as_ref().map(|e| e.hwnd).filter(|h| !h.0.is_null()))
}

/// Whether the in-place editor is on screen (the card stays then, also under the mouse).
pub fn is_open() -> bool {
    wnd().is_some_and(|h| unsafe { IsWindow(Some(h)).as_bool() })
}

/// Opens the editor over `anchor` (the chip, in screen pixels) for the selected target.
#[allow(clippy::too_many_arguments)]
pub fn open(owner: HWND, msg: u32, vid: u16, pid: u16, target: Target, value: u16, key: String, anchor: RECT) {
    unsafe {
        close();
        if wnd().is_some() {
            return;
        }
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_IBEAM).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let dpi = GetDpiForWindow(owner).max(96);
        let s = dpi as f32 / 96.0;
        let board = 2 * (s.round() as i32).max(1);
        // A little wider than the chip (room for 5 digits), a little taller.
        let aw = anchor.right - anchor.left;
        let ah = anchor.bottom - anchor.top;
        let w = (aw + (28.0 * s) as i32).max((64.0 * s) as i32);
        let h = (ah + 2 * board).max((26.0 * s) as i32);
        let x = anchor.left - (w - aw) / 2;
        let y = anchor.top - (h - ah) / 2;
        let mon = MonitorFromRect(&anchor, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let work = mi.rcWork;
        let x = x.clamp(work.left, (work.right - w).max(work.left));
        let y = y.clamp(work.top, (work.bottom - h).max(work.top));
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            w!(""),
            WS_POPUP,
            x,
            y,
            w,
            h,
            Some(owner),
            None,
            Some(hinst.into()),
            None,
        ) else {
            return;
        };
        // Rounded like the chip it covers, so it reads as that chip turning into a field.
        let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, (6.0 * s) as i32, (6.0 * s) as i32);
        let _ = SetWindowRgn(hwnd, Some(rgn), true);
        let theme = Theme::current();
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("EDIT"),
            &HSTRING::from(value.to_string()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(0x80 /* ES_AUTOHSCROLL */ | ES_NUMBER),
            board,
            board,
            (w - 2 * board).max(8),
            (h - 2 * board).max(8),
            Some(hwnd),
            Some(HMENU(ID_EDIT as usize as *mut _)),
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default();
        if theme.dark {
            let _ = SetWindowTheme(edit, w!("DarkMode_CFD"), PCWSTR::null());
        }
        SendMessageW(edit, EM_LIMITTEXT, Some(WPARAM(5)), None);
        let mut fonts = Fonts::default();
        let f = fonts.get((13.0 * s).round() as i32, 400, Face::Text);
        SendMessageW(edit, WM_SETFONT, Some(WPARAM(f.0 as usize)), Some(LPARAM(1)));
        let e = Editor {
            hwnd,
            edit,
            owner,
            msg,
            theme,
            s,
            active: false,
            vid,
            pid,
            target,
            key,
            fonts,
            bg_brush: CreateSolidBrush(theme.card),
            frame_brush: CreateSolidBrush(theme.accent),
        };
        ED.with(|c| *c.borrow_mut() = Some(e));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(edit));
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    }
}

impl Editor {
    fn text(&self) -> String {
        unsafe {
            let n = GetWindowTextLengthW(self.edit).max(0) as usize;
            let mut buf = vec![0u16; n + 1];
            let got = GetWindowTextW(self.edit, &mut buf).max(0) as usize;
            String::from_utf16_lossy(&buf[..got])
        }
    }

    fn bad(&self) {
        unsafe {
            SendMessageW(self.edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            let _ = SetFocus(Some(self.edit));
        }
    }

    fn save(&mut self) -> bool {
        let Ok(v) = self.text().trim().parse::<u16>() else {
            self.bad();
            return false;
        };
        if !(100..=20000).contains(&v) {
            self.bad();
            return false;
        }
        if crate::drivers::razer::BUSY.swap(true, std::sync::atomic::Ordering::Relaxed) {
            self.bad();
            return false;
        }
        let (vid, pid, target, key) = (self.vid, self.pid, self.target, self.key.clone());
        crate::window_results::spawn(self.owner, self.msg, move || {
            let dpi = match target {
                Target::Profile { token, count } => {
                    let change = crate::drivers::razer::DpiDashboardChange::SetValue { token, value: v };
                    crate::drivers::mouse::change_dpi(&key, (vid, pid), count, change)
                }
                Target::Chip(_) if vid == 0x046D => crate::drivers::logitech::set_dpi(&key, v),
                Target::Chip(slot) => crate::drivers::razer::set_dpi_value(vid, pid, slot, v),
            };
            crate::drivers::razer::BUSY.store(false, std::sync::atomic::Ordering::Relaxed);
            (key, (vid, pid), dpi)
        });
        true
    }
}

/// Closes the editor without saving (a click elsewhere on the card).
pub fn close() {
    // Keep the fonts alive through child destruction. Taking the editor first
    // also prevents WM_ACTIVATE from closing the same window reentrantly.
    let Some(editor) = ED.with(|slot| slot.try_borrow_mut().ok()?.take()) else { return };
    if unsafe { DestroyWindow(editor.hwnd).is_err() && IsWindow(Some(editor.hwnd)).as_bool() } {
        ED.with(|slot| *slot.borrow_mut() = Some(editor));
    }
}

/// Enter saves, Esc or losing focus closes (the taskbar's message loop calls this first).
pub fn pre_translate(msg: &MSG) -> bool {
    let Some(h) = wnd() else { return false };
    if msg.hwnd.0.is_null() || msg.message != WM_KEYDOWN {
        return false;
    }
    let mine = msg.hwnd == h || unsafe { GetParent(msg.hwnd).ok() == Some(h) };
    if !mine || (msg.wParam.0 != VK_RETURN.0 as usize && msg.wParam.0 != VK_ESCAPE.0 as usize) {
        return false;
    }
    if msg.wParam.0 == VK_RETURN.0 as usize {
        if with(|e| e.save()).unwrap_or(false) {
            close();
        }
    } else {
        close();
    }
    true
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let r = ps.rcPaint;
                with(|e| {
                    FillRect(hdc, &r, e.bg_brush);
                    // Accent frame: the chip's active colour, now around the field.
                    let b = e.margin();
                    let mut rc = RECT::default();
                    let _ = GetClientRect(hwnd, &mut rc);
                    let mut frame = rc;
                    FrameRect(hdc, &frame, e.frame_brush);
                    if b > 1 {
                        frame.left += 1;
                        frame.top += 1;
                        frame.right -= 1;
                        frame.bottom -= 1;
                        let _ = FrameRect(hdc, &frame, e.frame_brush);
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wp.0 as *mut _);
                with(|e| {
                    SetTextColor(hdc, e.theme.text);
                    SetBkColor(hdc, e.theme.card);
                    LRESULT(e.bg_brush.0 as isize)
                })
                .unwrap_or(LRESULT(0))
            }
            WM_ACTIVATE => {
                let kind = wp.0 & 0xFFFF;
                let should_close = with(|e| {
                    if kind == WA_ACTIVE || kind == WA_CLICKACTIVE {
                        e.active = true;
                        false
                    } else {
                        e.active
                    }
                })
                .unwrap_or(false);
                if should_close {
                    close();
                }
                LRESULT(0)
            }
            WM_NCDESTROY => {
                ED.with(|e| {
                    if let Ok(mut guard) = e.try_borrow_mut()
                        && guard.as_ref().is_some_and(|ed| ed.hwnd == hwnd)
                    {
                        *guard = None;
                    }
                });
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                with(|e| {
                    e.s = (wp.0 & 0xFFFF) as f32 / 96.0;
                    let mut rc = RECT::default();
                    let _ = GetClientRect(hwnd, &mut rc);
                    let b = e.margin();
                    let _ = MoveWindow(e.edit, b, b, (rc.right - 2 * b).max(8), (rc.bottom - 2 * b).max(8), true);
                    let f = e.fonts.get((13.0 * e.s).round() as i32, 400, Face::Text);
                    SendMessageW(e.edit, WM_SETFONT, Some(WPARAM(f.0 as usize)), Some(LPARAM(1)));
                    let _ = InvalidateRect(Some(hwnd), None, false);
                });
                LRESULT(0)
            }
            WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT && HWND(wp.0 as *mut _) == hwnd => LRESULT(1),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

impl Editor {
    fn margin(&self) -> i32 {
        (2.0 * self.s).round() as i32
    }
}
