//! A taskbar that runs from right to left (Arabic, Hebrew Windows): Start at the right end, the
//! clock at the left one. Every place on a taskbar is worked out as on an ordinary one, from the end
//! Start is at to the clock; what is read from the screen is mirrored on its way in (`rect_on`, as
//! tray_probe does with the taskbar's items) and what is put there on its way out (`child_x`,
//! `on_screen`). For any other taskbar these are what Windows says, unchanged.
use super::*;
pub(super) use batteryhub::tray_probe::{flipped, mirrored};

/// The screen rectangle of the window `h` as `bar` counts.
pub(super) fn rect_on(bar: HWND, h: HWND) -> RECT {
    let mut r = RECT::default();
    let _ = unsafe { GetWindowRect(h, &mut r) };
    flipped(bar, r)
}

/// A point of the screen (the mouse) as `bar` counts.
pub(super) fn point_on(bar: HWND, p: POINT) -> POINT {
    POINT { x: flipped(bar, RECT { left: p.x, right: p.x, ..Default::default() }).left, y: p.y }
}

fn origin(bar: HWND) -> POINT {
    let mut r = RECT::default();
    let _ = unsafe { GetWindowRect(bar, &mut r) };
    POINT { x: r.left, y: r.top }
}

/// ScreenToClient for what `rect_on` and `point_on` gave.
pub(super) fn to_bar(bar: HWND, p: &mut POINT) {
    if mirrored(bar) {
        let o = origin(bar);
        (p.x, p.y) = (p.x - o.x, p.y - o.y);
    } else {
        let _ = unsafe { ScreenToClient(bar, p) };
    }
}

/// ClientToScreen, into what `rect_on` gives.
pub(super) fn from_bar(bar: HWND, p: &mut POINT) {
    if mirrored(bar) {
        let o = origin(bar);
        (p.x, p.y) = (p.x + o.x, p.y + o.y);
    } else {
        let _ = unsafe { ClientToScreen(bar, p) };
    }
}

/// The x a child of `bar`, `w` wide, is moved to for the place `x` (and back). A window with a
/// right-to-left layout already counts its children from the right.
pub(super) fn child_x(bar: HWND, x: i32, w: i32) -> i32 {
    if !mirrored(bar) || unsafe { GetWindowLongW(bar, GWL_EXSTYLE) } as u32 & WS_EX_LAYOUTRTL.0 != 0 {
        return x;
    }
    let mut c = RECT::default();
    let _ = unsafe { GetClientRect(bar, &mut c) };
    c.right - x - w
}

/// The real place on the screen of a window `w` wide at `x`, `y` of `bar`.
pub(super) fn on_screen(bar: HWND, x: i32, y: i32, w: i32) -> POINT {
    let mut p = POINT { x, y };
    from_bar(bar, &mut p);
    POINT { x: flipped(bar, RECT { left: p.x, right: p.x + w, ..Default::default() }).left, y: p.y }
}

/// The name of a side in the menus: "Right" is the clock's, which is the left one there.
pub(super) fn side_name(name: &str) -> String {
    // No taskbar in particular: as the main one.
    let mirrored = || mirrored(HWND::default());
    match name {
        "Right" if mirrored() => tr("Left"),
        "Left" if mirrored() => tr("Right"),
        _ => tr(name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOP: i32 = -4000;

    /// A taskbar of our own above every monitor, 1000 px wide at x 200, its clock (150 px) at the right or the left end.
    fn bar(layout: WINDOW_EX_STYLE, clock_left: bool) -> (HWND, HWND) {
        use std::sync::Once;
        static CLASS: Once = Once::new();
        unsafe extern "system" fn plain(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            unsafe { DefWindowProcW(h, m, w, l) }
        }
        CLASS.call_once(|| unsafe {
            for class in [w!("TrayNotifyWnd"), STRIP_CLASS] {
                RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(plain), lpszClassName: class, ..Default::default() });
            }
        });
        unsafe {
            let bar = CreateWindowExW(layout, w!("STATIC"), None, WS_POPUP, 200, TOP, 1000, 48, None, None, None, None).unwrap();
            // A right-to-left window counts its children from the right already.
            let x = if clock_left && layout.0 == 0 { 0 } else { 850 };
            let tray = CreateWindowExW(WINDOW_EX_STYLE(0), w!("TrayNotifyWnd"), None, WS_CHILD, x, 0, 150, 48, Some(bar), None, None, None).unwrap();
            (bar, tray)
        }
    }

    #[test]
    fn a_widget_stands_beside_the_clock_at_either_end() {
        for (layout, clock_left) in [(WINDOW_EX_STYLE(0), false), (WINDOW_EX_STYLE(0), true), (WS_EX_LAYOUTRTL, true)] {
            let (bar, tray) = bar(layout, clock_left);
            assert_eq!(mirrored(bar), clock_left);
            // Counted from Start's end the clock is always at the far one.
            let t = rect_on(bar, tray);
            assert_eq!((t.left, t.right), (1050, 1200));
            let mut p = POINT { x: t.left, y: t.top };
            to_bar(bar, &mut p);
            assert_eq!((p.x, p.y), (850, 0));
            // 100 px wide, just before the clock: as a child of the taskbar and as a window over it.
            let real = if clock_left { 350 } else { 950 };
            unsafe {
                let strip = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_CHILD, 0, 0, 10, 10, Some(bar), None, None, None).unwrap();
                let _ = SetWindowPos(strip, None, child_x(bar, 750, 100), 4, 100, 40, SWP_NOACTIVATE);
                let mut r = RECT::default();
                GetWindowRect(strip, &mut r).unwrap();
                assert_eq!((r.left, r.right, r.top), (real, real + 100, TOP + 4));
                assert_eq!(rect_on(bar, strip).left, 950);
                assert_eq!(child_x(bar, child_x(bar, 750, 100), 100), 750);
                assert_eq!(on_screen(bar, 750, 4, 100), POINT { x: real, y: TOP + 4 });
                let mut back = POINT { x: 750, y: 4 };
                from_bar(bar, &mut back);
                assert_eq!((back.x, back.y), (950, TOP + 4));
                let _ = DestroyWindow(bar);
            }
        }
    }

    /// The way the program goes: put there, moved with its animation, asked where it is.
    #[test]
    fn a_widget_goes_where_it_is_sent_at_either_end() {
        for popup in [false, true] {
            for (layout, clock_left) in [(WINDOW_EX_STYLE(0), false), (WINDOW_EX_STYLE(0), true), (WS_EX_LAYOUTRTL, true)] {
                let (bar, _) = bar(layout, clock_left);
                unsafe {
                    let _ = ShowWindow(bar, SW_SHOWNOACTIVATE);
                }
                let mut a = App::default();
                a.taskbar = bar;
                a.strip = if popup { create_copy(bar) } else { create_strip(bar) }.unwrap();
                a.strip_popup = popup;
                let size = SIZE { cx: 100, cy: 40 };
                let v = View { px: vec![0xFFFF_FFFF; 4000], size, scale: 1.0, ..View::default() };
                a.mv = v;
                let real = |x: i32| if clock_left { 1200 - x - 100 } else { 200 + x };
                for x in [750, 400, 60] {
                    a.place_strip_at(x, 4, (RECT::default(), RECT::default(), x));
                    // Where it will be, also while it is on its way.
                    assert_eq!(a.widget_rect(bar, a.strip), Some((x, 4, x + 100, 44)), "popup {popup} mirrored {clock_left}");
                    let until = Instant::now() + Duration::from_secs(3);
                    while !a.glides.borrow().is_empty() && Instant::now() < until {
                        std::thread::sleep(Duration::from_millis(5));
                        a.glide_step();
                    }
                    let mut r = RECT::default();
                    unsafe { GetWindowRect(a.strip, &mut r) }.unwrap();
                    assert_eq!((r.left, r.top, r.right), (real(x), TOP + 4, real(x) + 100), "popup {popup} mirrored {clock_left}");
                    // Sent again by the copies' way: it is there already.
                    a.show_mirror_at(bar, a.strip, x, 4, size);
                    assert!(a.glides.borrow().is_empty());
                }
                let (_, end) = a.bar_span(bar);
                assert_eq!(end, 1050);
                unsafe {
                    let _ = DestroyWindow(a.strip);
                    let _ = DestroyWindow(bar);
                }
            }
        }
    }

    #[test]
    fn our_windows_on_a_mirrored_taskbar_are_not_mirrored() {
        let (bar, _) = bar(WS_EX_LAYOUTRTL, true);
        for strip in [create_strip(bar), create_copy(bar)] {
            assert_eq!(unsafe { GetWindowLongW(strip.unwrap(), GWL_EXSTYLE) } as u32 & WS_EX_LAYOUTRTL.0, 0);
        }
        let _ = unsafe { DestroyWindow(bar) };
    }
}
