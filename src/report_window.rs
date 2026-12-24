//! The "Request support for a device" window (see report.rs for what goes into the request).
//!
//! Runs on the UI thread of the program; the device scan runs on a worker thread. *Send* copies the
//! request and opens the device-requests forum on Discord, where the user posts it.
use std::cell::RefCell;
use std::ffi::c_void;

use windows::Win32::Foundation::COLORREF;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWINDOWATTRIBUTE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    COLOR_BTNFACE, COLOR_WINDOW, COLOR_WINDOWTEXT, CreateFontIndirectW, CreateSolidBrush, DeleteObject, FillRect, GetMonitorInfoW, GetSysColor,
    GetSysColorBrush, HBRUSH, HDC, HFONT, HGDIOBJ, InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, SetBkColor, SetTextColor,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
use windows::Win32::UI::Controls::SetWindowTheme;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::i18n::{tr, trf};
use crate::report::{self, Candidate, Request, TYPE_LABELS, TYPES};

const CLASS: PCWSTR = w!("BatteryHubRequest");
const WM_CANDIDATES: u32 = WM_APP + 20;

const IDC_DEVICE: i32 = 101;
const IDC_MODEL: i32 = 102;
const IDC_TYPE: i32 = 103;
const IDC_NOTES: i32 = 104;
const IDC_PREVIEW: i32 = 105;
const IDC_COPY: i32 = 106;
const IDC_SEND: i32 = 107;
const IDC_STATUS: i32 = 108;
const IDC_NAME: i32 = 109;
const IDC_LOG: i32 = 110;
const IDC_CLOSE: i32 = 2; // IDCANCEL: Esc closes the window

// Control styles and messages (plain numbers: the windows crate types them inconsistently).
const ES_MULTILINE: u32 = 0x4;
const ES_AUTOVSCROLL: u32 = 0x40;
const ES_AUTOHSCROLL: u32 = 0x80;
const ES_READONLY: u32 = 0x800;
const ES_WANTRETURN: u32 = 0x1000;
const CBS_DROPDOWNLIST: u32 = 0x3;
const BS_DEFPUSHBUTTON: u32 = 0x1;
const CB_ADDSTRING: u32 = 0x143;
const CB_GETCURSEL: u32 = 0x147;
const CB_RESETCONTENT: u32 = 0x14B;
const CB_SETCURSEL: u32 = 0x14E;
const EM_LIMITTEXT: u32 = 0xC5;
const CBN_SELCHANGE: u32 = 1;
const EN_CHANGE: u32 = 0x300;

const MODEL_MAX: usize = 80;
const NOTES_MAX: usize = 500;
const NAME_MAX: usize = 40;
const FEEDBACK_MAX: usize = 1000;
const FEEDBACK_MIN: usize = 10;
/// The log's newest part that goes into the report file.
const LOG_BYTES: usize = 200 * 1024;

// Dark theme colours (Windows 11 dark dialogs).
const DARK_BG: u32 = 0x00202020;
const DARK_CTL: u32 = 0x002B2B2B;
const DARK_TEXT: u32 = 0x00F0F0F0;

/// The colours of the settings page the form is drawn in (COLORREF values).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Skin {
    pub dark: bool,
    pub bg: u32,
    pub field: u32,
    pub stroke: u32,
    pub text: u32,
    pub dim: u32,
    pub accent: u32,
    pub on_accent: u32,
}

#[derive(Default)]
struct State {
    wnd: HWND,
    font: HFONT,
    dpi: u32,
    cands: Vec<Candidate>,
    scanned: bool,
    /// Follows the Windows app theme (Settings > Personalisation > Colours).
    dark: bool,
    bg: HBRUSH,
    ctl: HBRUSH,
}

thread_local! {
    static STANDALONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The window is the feedback form, not the device request.
    static FEEDBACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static STATE: RefCell<State> = RefCell::new(State::default());
    /// Drawn inside another window (the settings) instead of on its own: the window, the place
    /// in it and the scale the form fits there at.
    static EMBED: std::cell::Cell<Option<(isize, [i32; 4], bool, Skin)>> = const { std::cell::Cell::new(None) };
    static EMBED_DPI: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn register() {
    unsafe {
        thread_local!(static REGISTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
        if !REGISTERED.with(|r| r.replace(true)) {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: hinst.into(),
                hIcon: LoadIconW(Some(hinst.into()), PCWSTR(std::ptr::without_provenance(1)) /* MAKEINTRESOURCE(1) */).unwrap_or_default(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hbrBackground: GetSysColorBrush(COLOR_WINDOW),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
    }
}

/// Shows the device request (`false`) or the feedback form (`true`) inside `parent`, at `want`'s
/// client rectangle; `None` takes it away. Called after every paint of the parent.
pub fn embed(parent: HWND, want: Option<(RECT, bool, Skin)>) {
    let want = want.map(|(r, feedback, skin)| (parent.0 as isize, [r.left, r.top, r.right - r.left, r.bottom - r.top], feedback, skin));
    if EMBED.with(|e| e.get()) == want {
        return;
    }
    let open = wnd();
    if !open.is_invalid() {
        unsafe {
            let _ = DestroyWindow(open);
        }
    }
    EMBED.with(|e| e.set(want));
    let Some((_, [x, y, w, h], feedback, _)) = want else { return };
    register();
    let dpi = unsafe { GetDpiForWindow(parent) }.max(96);
    // The form is 584 x 600 units: smaller where the settings have less room.
    EMBED_DPI.with(|d| d.set(dpi.min((w.max(1) as u32) * 96 / 584).min((h.max(1) as u32) * 96 / 600).max(48)));
    FEEDBACK.with(|f| f.set(feedback));
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        // Layered, so that the form fades in like the pages of the settings do.
        // With the animations off in the settings it is there at once.
        let fade = crate::settings::dashboard_look(crate::install::TASKBAR.settings_key).animations;
        let layered = if fade { WS_EX_LAYERED } else { WINDOW_EX_STYLE(0) };
        if let Ok(form) = CreateWindowExW(WS_EX_CONTROLPARENT | layered, CLASS, w!(""), WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN, x, y, w, h, Some(parent), None, Some(hinst.into()), None) {
            if fade {
                FADE_FROM.with(|f| f.set(Some(std::time::Instant::now())));
                let _ = windows::Win32::UI::WindowsAndMessaging::SetLayeredWindowAttributes(form, COLORREF(0), 0, windows::Win32::UI::WindowsAndMessaging::LWA_ALPHA);
                SetTimer(Some(form), FADE_TIMER, 15, Some(fade_in));
            }
        }
    }
}

const FADE_TIMER: usize = 0xFADE;

thread_local! {
    static FADE_FROM: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

unsafe extern "system" fn fade_in(form: HWND, _: u32, id: usize, _: u32) {
    let p = FADE_FROM.with(|f| f.get()).map_or(1.0, |at| (at.elapsed().as_secs_f32() / 0.18).min(1.0));
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::SetLayeredWindowAttributes(form, COLORREF(0), (p * 255.0) as u8, windows::Win32::UI::WindowsAndMessaging::LWA_ALPHA);
        if p >= 1.0 {
            let _ = KillTimer(Some(form), id);
            // Opaque again as an ordinary window: its children draw as always.
            let style = GetWindowLongW(form, GWL_EXSTYLE) & !(WS_EX_LAYERED.0 as i32);
            SetWindowLongW(form, GWL_EXSTYLE, style);
            use windows::Win32::Graphics::Gdi::{RDW_ALLCHILDREN, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow};
            let _ = RedrawWindow(Some(form), None, None, RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_UPDATENOW);
        }
    }
}

fn embedded() -> bool {
    skin().is_some()
}

fn skin() -> Option<Skin> {
    EMBED.with(|e| e.get()).map(|e| e.3)
}

/// The form as a page of the settings: the same fields and buttons as the rest of the dashboard.
fn create_embedded() {
    const L: i32 = 12;
    const W: i32 = 560;
    let none = WINDOW_EX_STYLE(0);
    let tab = WS_TABSTOP.0;
    let button = 0xB | tab; // BS_OWNERDRAW
    let combo = CBS_DROPDOWNLIST | 0x210 | WS_VSCROLL.0 | tab; // owner-drawn rows with strings
    let label = |text: &str, y: i32| {
        add(w!("STATIC"), text, 0, -1, L, y, W, 20, none);
    };
    let field = |id: i32, y: i32, h: i32, style: u32, max: usize| {
        let c = add(w!("EDIT"), "", style | tab, id, L + 12, y + 8, W - 24, h - 16, none);
        send(c, EM_LIMITTEXT, max, 0);
    };
    let list = |id: i32, y: i32, drop: i32| {
        let c = add(w!("COMBOBOX"), "", combo, id, L + 6, y + 4, W - 12, drop, none);
        let px = |v: i32| STATE.with(|s| scale(v, s.borrow().dpi)) as isize;
        send(c, 0x153, usize::MAX, px(26)); // CB_SETITEMHEIGHT
        send(c, 0x153, 0, px(28));
        c
    };
    let multi = ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN;
    if feedback() {
        add(w!("STATIC"), &tr("Tell us what went wrong or what could be better. The report needs your description and the program's log: they are what lets us find the cause."), 0, -2, L, 0, W, 44, none);
        label(&trf("What happened? (required, at least {n} characters)", &[("n", &FEEDBACK_MIN.to_string())]), 54);
        field(IDC_NOTES, 80, 150, multi, FEEDBACK_MAX);
        label(&tr("Your name or GitHub name (optional)"), 248);
        field(IDC_NAME, 274, 38, ES_AUTOHSCROLL, NAME_MAX);
        add(w!("STATIC"), "", 0, IDC_LOG, L, 328, W, 36, none);
        add(w!("BUTTON"), &tr("Send"), button, IDC_SEND, L, 374, 150, 38, none);
        add(w!("BUTTON"), &tr("Open the log"), button, IDC_COPY, L + 162, 374, 190, 38, none);
        add(w!("STATIC"), "", 0, IDC_STATUS, L, 428, W, 100, none);
        let log = crate::applog::tail(LOG_BYTES);
        set_text(
            IDC_LOG,
            &if log.is_empty() {
                tr("There is no log yet: BatteryHub has not written anything. Use it for a moment and try again.")
            } else {
                trf("Log attached: {kb} KB, {lines} lines.", &[("kb", &(log.len() / 1024 + 1).to_string()), ("lines", &log.lines().count().to_string())])
            },
        );
    } else {
        add(w!("STATIC"), &tr("Is one of your devices not shown? Pick it below. Send copies what is shown here and opens the device-requests forum on BatteryHub's Discord: make a new post for the device and paste it there."), 0, -2, L, 0, W, 58, none);
        label(&tr("Device"), 66);
        let dev = list(IDC_DEVICE, 92, 340);
        send(dev, CB_ADDSTRING, 0, HSTRING::from(tr("Scanning devices...")).as_ptr() as isize);
        send(dev, CB_SETCURSEL, 0, 0);
        enable(IDC_DEVICE, false);
        label(&tr("Device name (as it's sold)"), 144);
        field(IDC_MODEL, 170, 38, ES_AUTOHSCROLL, MODEL_MAX);
        label(&tr("Type"), 222);
        let ty = list(IDC_TYPE, 248, 260);
        for t in TYPE_LABELS {
            send(ty, CB_ADDSTRING, 0, HSTRING::from(tr(t)).as_ptr() as isize);
        }
        send(ty, CB_SETCURSEL, TYPES.len() - 1, 0);
        label(&tr("Your name (optional, shown in the request)"), 300);
        field(IDC_NAME, 326, 38, ES_AUTOHSCROLL, NAME_MAX);
        label(&tr("Anything else we should know? (optional)"), 378);
        field(IDC_NOTES, 404, 72, multi, NOTES_MAX);
        add(w!("BUTTON"), &tr("Send"), button, IDC_SEND, L, 490, 150, 38, none);
        add(w!("BUTTON"), &tr("Copy full report"), button, IDC_COPY, L + 162, 490, 250, 38, none);
        add(w!("STATIC"), &tr("Scanning your devices..."), 0, IDC_STATUS, L, 536, W, 64, none);
    }
    enable(IDC_SEND, false);
}

/// The rounded boxes the fields and lists lie in.
fn paint_fields(h: HWND, dc: HDC, k: Skin) {
    use windows::Win32::Graphics::Gdi::{CreatePen, PS_SOLID, RoundRect, SelectObject};
    let dpi = STATE.with(|s| s.borrow().dpi);
    for id in [IDC_DEVICE, IDC_MODEL, IDC_TYPE, IDC_NAME, IDC_NOTES] {
        let c = item(id);
        if c.is_invalid() {
            continue;
        }
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(c, &mut r);
            let mut pts = [POINT { x: r.left, y: r.top }, POINT { x: r.right, y: r.bottom }];
            windows::Win32::Graphics::Gdi::MapWindowPoints(None, Some(h), &mut pts);
            let list = matches!(id, IDC_DEVICE | IDC_TYPE);
            let (dx, dy) = if list { (scale(6, dpi), scale(4, dpi)) } else { (scale(12, dpi), scale(8, dpi)) };
            let brush = CreateSolidBrush(COLORREF(k.field));
            let pen = CreatePen(PS_SOLID, 1, COLORREF(k.stroke));
            let old = (SelectObject(dc, brush.into()), SelectObject(dc, pen.into()));
            let _ = RoundRect(dc, pts[0].x - dx, pts[0].y - dy, pts[1].x + dx, pts[1].y + dy, scale(16, dpi), scale(16, dpi));
            SelectObject(dc, old.0);
            SelectObject(dc, old.1);
            let _ = DeleteObject(brush.into());
            let _ = DeleteObject(pen.into());
        }
    }
}

/// An owner-drawn button or list row of the embedded form.
fn draw_item(d: &windows::Win32::UI::Controls::DRAWITEMSTRUCT, k: Skin) {
    use windows::Win32::Graphics::Gdi::{self as gdi, SelectObject};
    let dpi = STATE.with(|s| s.borrow().dpi);
    let id = d.CtlID as i32;
    let list = matches!(id, IDC_DEVICE | IDC_TYPE);
    let off = d.itemState.0 & 0x4 != 0; // ODS_DISABLED
    let picked = d.itemState.0 & 0x1 != 0 && d.itemState.0 & 0x1000 == 0; // ODS_SELECTED, not ODS_COMBOBOXEDIT
    let primary = id == IDC_SEND;
    let (fill, color) = if list {
        (if picked { k.accent } else { k.field }, if picked { k.on_accent } else if off { k.dim } else { k.text })
    } else if primary && !off {
        (k.accent, k.on_accent)
    } else {
        (k.field, if off { k.dim } else { k.text })
    };
    let dc = d.hDC;
    let mut r = d.rcItem;
    unsafe {
        let back = CreateSolidBrush(COLORREF(if list { fill } else { k.bg }));
        FillRect(dc, &r, back);
        let _ = DeleteObject(back.into());
        let text = if list {
            if d.itemID == u32::MAX {
                return;
            }
            let n = send(d.hwndItem, 0x149, d.itemID as usize, 0).max(0) as usize; // CB_GETLBTEXTLEN
            let mut buf = vec![0u16; n + 1];
            send(d.hwndItem, 0x148, d.itemID as usize, buf.as_mut_ptr() as isize); // CB_GETLBTEXT
            buf.truncate(n);
            r.left += scale(6, dpi);
            buf
        } else {
            let brush = CreateSolidBrush(COLORREF(fill));
            let pen = gdi::CreatePen(gdi::PS_SOLID, 1, COLORREF(if primary && !off { fill } else { k.stroke }));
            let old = (SelectObject(dc, brush.into()), SelectObject(dc, pen.into()));
            let _ = gdi::RoundRect(dc, r.left, r.top, r.right, r.bottom, scale(16, dpi), scale(16, dpi));
            SelectObject(dc, old.0);
            SelectObject(dc, old.1);
            let _ = DeleteObject(brush.into());
            let _ = DeleteObject(pen.into());
            let mut buf = vec![0u16; GetWindowTextLengthW(d.hwndItem).max(0) as usize + 1];
            let n = GetWindowTextW(d.hwndItem, &mut buf).max(0) as usize;
            buf.truncate(n);
            buf
        };
        let mut text = text;
        gdi::SetBkMode(dc, gdi::TRANSPARENT);
        SetTextColor(dc, COLORREF(color));
        let font = STATE.with(|s| s.borrow().font);
        let old = SelectObject(dc, font.into());
        gdi::DrawTextW(dc, &mut text, &mut r, gdi::DT_SINGLELINE | gdi::DT_VCENTER | gdi::DT_END_ELLIPSIS | gdi::DT_NOPREFIX | if list { gdi::DT_LEFT } else { gdi::DT_CENTER });
        SelectObject(dc, old);
    }
}

fn wnd() -> HWND {
    STATE.with(|s| s.borrow().wnd)
}

/// Opens the window, or brings it to the front if it is already open.
pub fn show() {
    open(false);
}

/// The feedback form (Send feedback in the menu): what happened, what happened and the log.
pub fn show_feedback() {
    open(true);
}

fn feedback() -> bool {
    FEEDBACK.with(|f| f.get())
}

fn open(feedback: bool) {
    unsafe {
        let open = wnd();
        if !open.is_invalid() {
            let _ = ShowWindow(open, SW_RESTORE);
            let _ = SetForegroundWindow(open);
            return;
        }
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        register();
        // Client area 460 x 590 at the DPI of the monitor with the cursor, centred on it.
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut rc = RECT { left: 0, top: 0, right: scale(460, dx), bottom: scale(590, dx) };
        let _ = AdjustWindowRectExForDpi(&mut rc, style, false, WINDOW_EX_STYLE(0), dx);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        let work = mi.rcWork;
        let x = work.left + (work.right - work.left - w) / 2;
        let y = work.top + (work.bottom - work.top - h) / 2;
        FEEDBACK.with(|f| f.set(feedback));
        let title = HSTRING::from(if feedback { tr("BatteryHub: send feedback") } else { tr("BatteryHub: request support for a device") });
        if let Ok(h) = CreateWindowExW(WINDOW_EX_STYLE(0), CLASS, &title, style, x, y, w, h, None, None, Some(hinst.into()), None) {
            let _ = ShowWindow(h, SW_SHOW);
            let _ = SetForegroundWindow(h);
        }
    }
}

/// Shows the window on its own (`--report`) and returns when it is closed.
pub fn run_standalone() {
    STANDALONE.with(|q| q.set(true));
    open(std::env::args().any(|a| a == "--feedback"));
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if pre_translate(&msg) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Lets Tab / Enter / Esc work in the window: call from the message loop before TranslateMessage.
pub fn pre_translate(msg: &MSG) -> bool {
    let h = wnd();
    !h.is_invalid() && unsafe { IsDialogMessageW(h, msg) }.as_bool()
}

fn scale(v: i32, dpi: u32) -> i32 {
    v * dpi as i32 / 96
}

fn item(id: i32) -> HWND {
    unsafe { GetDlgItem(Some(wnd()), id).unwrap_or_default() }
}

fn send(h: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    unsafe { SendMessageW(h, msg, Some(WPARAM(wp)), Some(LPARAM(lp))).0 }
}

fn set_text(id: i32, text: &str) {
    unsafe {
        let _ = SetWindowTextW(item(id), &HSTRING::from(text));
    }
}

fn text(id: i32) -> String {
    unsafe {
        let h = item(id);
        let n = GetWindowTextLengthW(h).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(h, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..got]).trim().to_string()
    }
}

fn enable(id: i32, on: bool) {
    unsafe {
        let _ = EnableWindow(item(id), on);
    }
}

#[allow(clippy::too_many_arguments)]
fn add(class: PCWSTR, text: &str, style: u32, id: i32, x: i32, y: i32, w: i32, h: i32, ex: WINDOW_EX_STYLE) -> HWND {
    STATE.with(|s| {
        let s = s.borrow();
        unsafe {
            let c = CreateWindowExW(
                ex,
                class,
                &HSTRING::from(text),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                scale(x, s.dpi),
                scale(y, s.dpi),
                scale(w, s.dpi),
                scale(h, s.dpi),
                Some(s.wnd),
                Some(HMENU(id as isize as *mut c_void)),
                GetModuleHandleW(None).ok().map(|m| m.into()),
                None,
            )
            .unwrap_or_default();
            SendMessageW(c, WM_SETFONT, Some(WPARAM(s.font.0 as usize)), Some(LPARAM(1)));
            c
        }
    })
}

fn make_font(dpi: u32) -> HFONT {
    unsafe {
        if embedded() {
            let mut lf = windows::Win32::Graphics::Gdi::LOGFONTW { lfHeight: -scale(14, dpi), lfWeight: 400, ..Default::default() };
            crate::ui::fill_wide(&mut lf.lfFaceName, "Segoe UI");
            return CreateFontIndirectW(&lf);
        }
        let mut ncm = NONCLIENTMETRICSW { cbSize: size_of::<NONCLIENTMETRICSW>() as u32, ..Default::default() };
        let _ = windows::Win32::UI::HiDpi::SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS.0, ncm.cbSize, Some(&mut ncm as *mut _ as *mut c_void), 0, dpi);
        CreateFontIndirectW(&ncm.lfMessageFont)
    }
}

fn create_controls() {
    if embedded() {
        return create_embedded();
    }
    const L: i32 = 16;
    const W: i32 = 428;
    let none = WINDOW_EX_STYLE(0);
    let edge = WS_EX_CLIENTEDGE;
    let tab = WS_TABSTOP.0;
    if feedback() {
        add(w!("STATIC"), &tr("Tell us what went wrong or what could be better. The report needs your description and the program's log: they are what lets us find the cause."), 0, -1, L, 12, W, 52, none);
        add(w!("STATIC"), &trf("What happened? (required, at least {n} characters)", &[("n", &FEEDBACK_MIN.to_string())]), 0, -1, L, 68, W, 18, none);
        let notes = add(w!("EDIT"), "", ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN | WS_VSCROLL.0 | tab, IDC_NOTES, L, 86, W, 96, edge);
        send(notes, EM_LIMITTEXT, FEEDBACK_MAX, 0);
        add(w!("STATIC"), &tr("Your name or GitHub name (optional)"), 0, -1, L, 190, W, 18, none);
        let name = add(w!("EDIT"), "", ES_AUTOHSCROLL | tab, IDC_NAME, L, 208, W, 24, edge);
        send(name, EM_LIMITTEXT, NAME_MAX, 0);
        add(w!("STATIC"), "", 0, IDC_LOG, L, 240, W, 34, none);
        add(w!("STATIC"), &tr("This goes into the GitHub issue (the log is added as a file):"), 0, -1, L, 276, W, 18, none);
        add(w!("EDIT"), "", ES_MULTILINE | ES_READONLY | WS_VSCROLL.0 | tab, IDC_PREVIEW, L, 294, W, 150, edge);
        add(w!("STATIC"), "", 0, IDC_STATUS, L, 450, W, 94, none);
        add(w!("BUTTON"), &tr("Open the log"), tab, IDC_COPY, L, 550, 140, 28, none);
        add(w!("BUTTON"), &tr("Send"), BS_DEFPUSHBUTTON | tab, IDC_SEND, L + W - 186, 550, 90, 28, none);
        add(w!("BUTTON"), &tr("Close"), tab, IDC_CLOSE, L + W - 90, 550, 90, 28, none);
        enable(IDC_SEND, false);
        let log = crate::applog::tail(LOG_BYTES);
        set_text(
            IDC_LOG,
            &if log.is_empty() {
                tr("There is no log yet: BatteryHub has not written anything. Use it for a moment and try again.")
            } else {
                trf("Log attached: {kb} KB, {lines} lines.", &[("kb", &(log.len() / 1024 + 1).to_string()), ("lines", &log.lines().count().to_string())])
            },
        );
        return;
    }
    // The intro and the status line leave room for four lines: translations run longer than English.
    let intro = tr("Is one of your devices not shown? Pick it below. Send copies what is shown here and opens the device-requests forum on BatteryHub's Discord: make a new post for the device and paste it there.");
    add(w!("STATIC"), &intro, 0, -1, L, 12, W, 64, none);
    add(w!("STATIC"), &tr("Device"), 0, -1, L, 82, W, 18, none);
    let dev = add(w!("COMBOBOX"), "", CBS_DROPDOWNLIST | WS_VSCROLL.0 | tab, IDC_DEVICE, L, 100, W, 320, none);
    send(dev, CB_ADDSTRING, 0, HSTRING::from(tr("Scanning devices...")).as_ptr() as isize);
    send(dev, CB_SETCURSEL, 0, 0);
    enable(IDC_DEVICE, false);
    add(w!("STATIC"), &tr("Device name (as it's sold)"), 0, -1, L, 132, W, 18, none);
    let model = add(w!("EDIT"), "", ES_AUTOHSCROLL | tab, IDC_MODEL, L, 150, W, 24, edge);
    send(model, EM_LIMITTEXT, MODEL_MAX, 0);
    add(w!("STATIC"), &tr("Type"), 0, -1, L, 182, W, 18, none);
    let ty = add(w!("COMBOBOX"), "", CBS_DROPDOWNLIST | tab, IDC_TYPE, L, 200, 200, 200, none);
    for t in TYPE_LABELS {
        send(ty, CB_ADDSTRING, 0, HSTRING::from(tr(t)).as_ptr() as isize);
    }
    send(ty, CB_SETCURSEL, TYPES.len() - 1, 0);
    add(w!("STATIC"), &tr("Your name (optional, shown in the request)"), 0, -1, L, 232, W, 18, none);
    let name = add(w!("EDIT"), "", ES_AUTOHSCROLL | tab, IDC_NAME, L, 250, W, 24, edge);
    send(name, EM_LIMITTEXT, NAME_MAX, 0);
    add(w!("STATIC"), &tr("Anything else we should know? (optional)"), 0, -1, L, 282, W, 18, none);
    let notes = add(w!("EDIT"), "", ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN | WS_VSCROLL.0 | tab, IDC_NOTES, L, 300, W, 54, edge);
    send(notes, EM_LIMITTEXT, NOTES_MAX, 0);
    add(w!("STATIC"), &tr("This is exactly what will be copied for Discord:"), 0, -1, L, 362, W, 18, none);
    add(w!("EDIT"), "", ES_MULTILINE | ES_READONLY | WS_VSCROLL.0 | tab, IDC_PREVIEW, L, 380, W, 100, edge);
    add(w!("STATIC"), &tr("Scanning your devices..."), 0, IDC_STATUS, L, 484, W, 64, none);
    add(w!("BUTTON"), &tr("Copy full report"), tab, IDC_COPY, L, 550, 230, 28, none);
    add(w!("BUTTON"), &tr("Send"), BS_DEFPUSHBUTTON | tab, IDC_SEND, L + W - 186, 550, 90, 28, none);
    add(w!("BUTTON"), &tr("Close"), tab, IDC_CLOSE, L + W - 90, 550, 90, 28, none);
    enable(IDC_SEND, false);
}

fn selected() -> Option<Candidate> {
    let i = send(item(IDC_DEVICE), CB_GETCURSEL, 0, 0);
    STATE.with(|s| {
        let s = s.borrow();
        (s.scanned && i >= 0).then(|| s.cands.get(i as usize).cloned()).flatten()
    })
}

fn scanned() -> bool {
    STATE.with(|s| s.borrow().scanned)
}

fn device_chosen() -> bool {
    scanned() && send(item(IDC_DEVICE), CB_GETCURSEL, 0, 0) >= 0
}

fn current() -> (Request, Option<Candidate>) {
    let t = send(item(IDC_TYPE), CB_GETCURSEL, 0, 0);
    let kind = TYPES.get(t.max(0) as usize).copied().unwrap_or("other");
    let r = Request {
        model: text(IDC_MODEL).chars().take(MODEL_MAX).collect(),
        name: text(IDC_NAME).chars().take(NAME_MAX).collect(),
        kind: kind.into(),
        notes: text(IDC_NOTES).replace("\r\n", "\n").chars().take(NOTES_MAX).collect(),
    };
    (r, selected())
}

fn issue() -> (String, String) {
    let (r, c) = current();
    let title = report::issue_title(&r, c.as_ref());
    let body = report::issue_body(&r, c.as_ref(), &report::windows_build(), &crate::install::version_label());
    (title, body)
}

/// (what happened, name, device) as typed in the feedback form.
fn feedback_fields() -> (String, String, Option<Candidate>) {
    let notes: String = text(IDC_NOTES).replace("\r\n", "\n").chars().take(FEEDBACK_MAX).collect();
    (notes, text(IDC_NAME).chars().take(NAME_MAX).collect(), None)
}

fn feedback_texts() -> (String, String) {
    let (notes, name, device) = feedback_fields();
    (report::feedback_title(&notes), report::feedback_body(&name, &notes, device.as_ref(), &report::windows_build(), &crate::install::version_label()))
}

fn update_preview() {
    if feedback() {
        let (title, body) = feedback_texts();
        set_text(IDC_PREVIEW, &format!("{title}\n\n{body}").replace('\n', "\r\n"));
        let (notes, _, _) = feedback_fields();
        enable(IDC_SEND, scanned() && notes.trim().chars().count() >= FEEDBACK_MIN && !crate::applog::tail(1).is_empty());
        return;
    }
    let (r, _) = current();
    let (title, body) = issue();
    let shown = if r.model.is_empty() { tr("(type the device name)") } else { title };
    let heading = trf("Title: {title}", &[("title", &shown)]);
    set_text(IDC_PREVIEW, &format!("{heading}\n\n{body}").replace('\n', "\r\n"));
    enable(IDC_SEND, device_chosen() && r.model.chars().count() >= 2);
}

fn on_device_changed() {
    if feedback() {
        update_preview();
        return;
    }
    let c = selected();
    set_text(IDC_MODEL, c.as_ref().map(|c| c.name.as_str()).unwrap_or(""));
    let t = c.as_ref().map(|c| c.type_index()).unwrap_or(TYPES.len() - 1);
    send(item(IDC_TYPE), CB_SETCURSEL, t, 0);
    update_preview();
}

fn fill_devices(list: Vec<Candidate>) {
    if !feedback() {
        let cb = item(IDC_DEVICE);
        send(cb, CB_RESETCONTENT, 0, 0);
        for c in &list {
            send(cb, CB_ADDSTRING, 0, HSTRING::from(c.label()).as_ptr() as isize);
        }
        send(cb, CB_ADDSTRING, 0, HSTRING::from(tr("My device is not in this list")).as_ptr() as isize);
        enable(IDC_DEVICE, true);
    }
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.cands = list;
        s.scanned = true;
    });
    if !feedback() {
        set_text(IDC_STATUS, &tr("Pick the device that isn't shown. Devices with a vendor-specific interface or audio are listed first."));
    }
    update_preview();
}

/// Saves the report (description, device report, log) as a file, opens the folder with it and a
/// filled-in GitHub issue next to it: the issue carries the text, the user drags the file into it.
/// Nothing leaves the computer until the user presses Submit on GitHub.
fn send_feedback() {
    let (title, body) = feedback_texts();
    let device: Option<Candidate> = None;
    let list = STATE.with(|s| s.borrow().cands.clone());
    let file = report::feedback_file(&list, device.as_ref(), &title, &body, &crate::applog::tail(LOG_BYTES));
    let dir = crate::util::data_dir(crate::install::TASKBAR.short).join("feedback");
    let _ = std::fs::create_dir_all(&dir);
    // Only the newest report is kept.
    if let Ok(old) = std::fs::read_dir(&dir) {
        for e in old.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let t = crate::dashboard::local(crate::history::now_secs());
    let path = dir.join(format!("BatteryHub-feedback-{:04}{:02}{:02}-{:02}{:02}{:02}.txt", t.year, t.month, t.day, t.hour, t.minute, t.second));
    if std::fs::write(&path, file).is_err() {
        set_text(IDC_STATUS, &tr("The report could not be saved. Please try again."));
        return;
    }
    crate::applog::line(&format!("feedback report saved: {}", path.display()));
    unsafe {
        let shown = ShellExecuteW(None, w!("open"), w!("explorer.exe"), &HSTRING::from(format!("/select,\"{}\"", path.display())), None, SW_SHOWNORMAL);
        let opened = ShellExecuteW(None, w!("open"), &HSTRING::from(report::feedback_issue_url(&title, &body)), None, None, SW_SHOWNORMAL);
        let _ = shown;
        set_text(
            IDC_STATUS,
            &if opened.0 as isize > 32 {
                tr("The report is saved as a file and its folder is open. On GitHub, check the issue, drag the file into it and press Submit. The issue is public: leave out anything private.")
            } else {
                tr("The browser could not be opened. The report file is in the folder that just opened: send it from there.")
            },
        );
    }
}


/// Light or dark, following the Windows app theme: title bar, background, text, edit boxes, lists,
/// buttons and scroll bars. Called at start and whenever the theme changes.
fn apply_theme(h: HWND) {
    let dark = skin().map_or_else(|| !crate::ui::apps_are_light(), |k| k.dark);
    unsafe {
        let v: i32 = dark as i32;
        let _ = DwmSetWindowAttribute(h, DWMWINDOWATTRIBUTE(20), &v as *const i32 as *const c_void, 4);
        crate::ui::set_menu_theme(h, dark); // lets the dark control themes apply to this window
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.dark = dark;
            for b in [s.bg, s.ctl] {
                if !b.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(b.0));
                }
            }
            s.bg = CreateSolidBrush(COLORREF(skin().map_or(if dark { DARK_BG } else { GetSysColor(COLOR_WINDOW) }, |k| k.bg)));
            s.ctl = CreateSolidBrush(COLORREF(skin().map_or(if dark { DARK_CTL } else { GetSysColor(COLOR_WINDOW) }, |k| k.field)));
        });
        // Every control: dark or normal visual style.
        let mut c = GetWindow(h, GW_CHILD).unwrap_or_default();
        while !c.is_invalid() {
            let mut class = [0u16; 32];
            let n = GetClassNameW(c, &mut class) as usize;
            let class = String::from_utf16_lossy(&class[..n]).to_ascii_lowercase();
            let theme = match (dark, class.as_str()) {
                (true, "combobox") | (true, "edit") => w!("DarkMode_CFD"),
                (true, _) => w!("DarkMode_Explorer"),
                (false, _) => w!("Explorer"),
            };
            if class != "static" {
                let _ = SetWindowTheme(c, theme, PCWSTR::null());
            }
            // The lists lie in a rounded box of the page's own: they are drawn flat, without the
            // frame Windows gives them.
            if class == "combobox" && skin().is_some() {
                let _ = windows::Win32::UI::Shell::SetWindowSubclass(c, Some(flat_combo), 1, 0);
            }
            let _ = InvalidateRect(Some(c), None, true);
            c = GetWindow(c, GW_HWNDNEXT).unwrap_or_default();
        }
        let _ = InvalidateRect(Some(h), None, true);
    }
}

/// A closed list of the embedded form: its text and an arrow on the field's own colour.
unsafe extern "system" fn flat_combo(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    use windows::Win32::Graphics::Gdi as gdi;
    const WM_NCPAINT: u32 = 0x85;
    const WM_PAINT: u32 = 0xF;
    let Some(k) = skin().filter(|_| msg == WM_PAINT || msg == WM_NCPAINT) else {
        let done = unsafe { windows::Win32::UI::Shell::DefSubclassProc(h, msg, wp, lp) };
        // Windows draws the closed list itself after some of these: drawn over again.
        if matches!(msg, 0x7 | 0x8 | 0xA | 0x100 | 0x20A | 0x14E | 0x201 | 0x202) {
            let _ = unsafe { InvalidateRect(Some(h), None, false) };
        }
        return done;
    };
    if msg == WM_NCPAINT {
        return LRESULT(0);
    }
    unsafe {
        let mut ps = gdi::PAINTSTRUCT::default();
        let dc = gdi::BeginPaint(h, &mut ps);
        let mut r = RECT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(h, &mut r);
        let brush = gdi::CreateSolidBrush(COLORREF(k.field));
        gdi::FillRect(dc, &r, brush);
        let _ = gdi::DeleteObject(gdi::HGDIOBJ(brush.0));
        let off = !windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(h).as_bool();
        let font = send(h, 0x31, 0, 0); // WM_GETFONT
        let old = (font != 0).then(|| gdi::SelectObject(dc, gdi::HGDIOBJ(font as *mut c_void)));
        gdi::SetBkMode(dc, gdi::TRANSPARENT);
        gdi::SetTextColor(dc, COLORREF(if off { k.dim } else { k.text }));
        let mut buf = [0u16; 512];
        let n = windows::Win32::UI::WindowsAndMessaging::GetWindowTextW(h, &mut buf).max(0) as usize;
        let arrow = r.bottom - r.top;
        let mut t = RECT { left: r.left + arrow / 4, right: r.right - arrow, ..r };
        if n > 0 {
            gdi::DrawTextW(dc, &mut buf[..n], &mut t, gdi::DT_SINGLELINE | gdi::DT_VCENTER | gdi::DT_END_ELLIPSIS | gdi::DT_NOPREFIX);
        }
        let pen = gdi::CreatePen(gdi::PS_SOLID, (arrow / 16).max(1), COLORREF(k.dim));
        let was = gdi::SelectObject(dc, gdi::HGDIOBJ(pen.0));
        let (x, y, d) = (r.right - arrow / 2, r.top + arrow / 2, (arrow / 7).max(3));
        let _ = gdi::MoveToEx(dc, x - d, y - d / 2, None);
        let _ = gdi::LineTo(dc, x, y + d / 2);
        let _ = gdi::LineTo(dc, x + d + 1, y - d / 2 - 1);
        gdi::SelectObject(dc, was);
        let _ = gdi::DeleteObject(gdi::HGDIOBJ(pen.0));
        if let Some(old) = old {
            gdi::SelectObject(dc, old);
        }
        let _ = gdi::EndPaint(h, &ps);
    }
    LRESULT(0)
}

/// Text and background of a control (WM_CTLCOLOR*): `ctl` for edit boxes and lists.
fn control_colors(wp: WPARAM, field: bool) -> LRESULT {
    STATE.with(|s| {
        let s = s.borrow();
        let dc = HDC(wp.0 as *mut c_void);
        unsafe {
            let (text, bg, brush) = if s.dark {
                (DARK_TEXT, if field { DARK_CTL } else { DARK_BG }, if field { s.ctl } else { s.bg })
            } else {
                (GetSysColor(COLOR_WINDOWTEXT), GetSysColor(COLOR_WINDOW), if field { s.ctl } else { s.bg })
            };
            SetTextColor(dc, COLORREF(text));
            SetBkColor(dc, COLORREF(bg));
            LRESULT(brush.0 as isize)
        }
    })
}

extern "system" fn proc_(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => {
                crate::window_results::open(h);
                let dpi = if embedded() { EMBED_DPI.with(|d| d.get()) } else { GetDpiForWindow(h) };
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.wnd = h;
                    s.dpi = if dpi == 0 { 96 } else { dpi };
                    s.font = make_font(s.dpi);
                });
                create_controls();
                if embedded() {
                    let _ = ShowWindow(item(IDC_CLOSE), SW_HIDE);
                }
                apply_theme(h);
                crate::window_results::spawn(h, WM_CANDIDATES, report::scan);
                LRESULT(0)
            }
            WM_CANDIDATES => {
                if let Some(list) = crate::window_results::take(h, msg, wp) {
                    fill_devices(list);
                }
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                let area = if lp.0 != 0 { PCWSTR(lp.0 as *const u16).to_string().unwrap_or_default() } else { String::new() };
                if area == "ImmersiveColorSet" {
                    apply_theme(h);
                }
                DefWindowProcW(h, msg, wp, lp)
            }
            WM_COMMAND => {
                let id = (wp.0 & 0xFFFF) as i32;
                let code = ((wp.0 >> 16) & 0xFFFF) as u32;
                match id {
                    // Inside the settings, Esc does not take the form away.
                    IDC_CLOSE if embedded() => {}
                    IDC_CLOSE => {
                        let _ = DestroyWindow(h);
                    }
                    IDC_DEVICE if code == CBN_SELCHANGE => on_device_changed(),
                    IDC_TYPE if code == CBN_SELCHANGE => update_preview(),
                    IDC_MODEL | IDC_NAME | IDC_NOTES if code == EN_CHANGE => update_preview(),
                    IDC_SEND | 1 /* IDOK: Enter */ => {
                        if IsWindowEnabled(item(IDC_SEND)).as_bool() && feedback() {
                            send_feedback();
                        } else if IsWindowEnabled(item(IDC_SEND)).as_bool() {
                            // Requests go to the device-requests forum on Discord: the request is
                            // copied, the forum opened, and the user makes a post for the device.
                            let (title, body) = issue();
                            let copied = crate::gui::copy_to_clipboard(h, &report::discord_message(&title, &body));
                            let r = ShellExecuteW(None, w!("open"), &HSTRING::from(report::REQUESTS_CHANNEL), None, None, SW_SHOWNORMAL);
                            let opened = r.0 as isize > 32;
                            set_text(
                                IDC_STATUS,
                                &match (copied, opened) {
                                    (true, true) => tr("Copied! Discord opens the device-requests forum: click New Post, use the device's name as the title, paste the request (Ctrl+V) and post it. Thank you!"),
                                    (true, false) => tr("Copied! Open discord.gg/ST5YWwcCxb (the device-requests forum), click New Post, use the device's name as the title and paste the request (Ctrl+V). Thank you!"),
                                    _ => tr("Couldn't copy the request. Please try again."),
                                },
                            );
                        }
                    }
                    IDC_COPY if feedback() => {
                        let _ = ShellExecuteW(None, w!("open"), w!("notepad.exe"), &HSTRING::from(format!("\"{}\"", crate::applog::path().display())), None, SW_SHOWNORMAL);
                    }
                    IDC_COPY => {
                        let (title, body) = issue();
                        let sel = selected();
                        let all = STATE.with(|s| report::full_report(&s.borrow().cands, sel.as_ref(), &title, &body));
                        let done = crate::gui::copy_to_clipboard(h, &all);
                        set_text(
                            IDC_STATUS,
                            &if done {
                                tr("The full report (with every device BatteryHub sees) is copied. Paste it on Discord if we ask for more details.")
                            } else {
                                tr("Couldn't copy to the clipboard. Please try again.")
                            },
                        );
                    }
                    _ => return DefWindowProcW(h, msg, wp, lp),
                }
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC if embedded() => {
                let k = skin().unwrap_or_default();
                let c = HWND(lp.0 as *mut c_void);
                // A disabled or read-only control asks here too.
                let id = GetDlgCtrlID(c);
                let field = matches!(id, IDC_DEVICE | IDC_MODEL | IDC_TYPE | IDC_NAME | IDC_NOTES);
                let dc = HDC(wp.0 as *mut c_void);
                SetTextColor(dc, COLORREF(if id == -1 || field { k.text } else { k.dim }));
                SetBkColor(dc, COLORREF(if field { k.field } else { k.bg }));
                LRESULT(STATE.with(|s| if field { s.borrow().ctl } else { s.borrow().bg }).0 as isize)
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX if embedded() => {
                let k = skin().unwrap_or_default();
                let dc = HDC(wp.0 as *mut c_void);
                SetTextColor(dc, COLORREF(k.text));
                SetBkColor(dc, COLORREF(k.field));
                LRESULT(STATE.with(|s| s.borrow().ctl).0 as isize)
            }
            WM_DRAWITEM if embedded() => {
                draw_item(&*(lp.0 as *const windows::Win32::UI::Controls::DRAWITEMSTRUCT), skin().unwrap_or_default());
                LRESULT(1)
            }
            WM_CTLCOLORSTATIC => {
                // The read-only preview is an edit box: same background as the other fields.
                let field = HWND(lp.0 as *mut c_void) == item(IDC_PREVIEW);
                control_colors(wp, field)
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => control_colors(wp, true),
            WM_CTLCOLORBTN => control_colors(wp, false),
            WM_ERASEBKGND => {
                let mut rc = RECT::default();
                let _ = GetClientRect(h, &mut rc);
                let bg = STATE.with(|s| s.borrow().bg);
                FillRect(HDC(wp.0 as *mut c_void), &rc, if bg.is_invalid() { GetSysColorBrush(COLOR_BTNFACE) } else { bg });
                if let Some(k) = skin() {
                    paint_fields(h, HDC(wp.0 as *mut c_void), k);
                }
                LRESULT(1)
            }
            WM_DESTROY => {
                crate::window_results::close(h);
                let old = STATE.with(|s| std::mem::take(&mut *s.borrow_mut()));
                for o in [HGDIOBJ(old.font.0), HGDIOBJ(old.bg.0), HGDIOBJ(old.ctl.0)] {
                    if !o.is_invalid() {
                        let _ = DeleteObject(o);
                    }
                }
                // The window and the scan used some memory: hand it back.
                let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
                if STANDALONE.with(|q| q.get()) {
                    PostQuitMessage(0);
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}
