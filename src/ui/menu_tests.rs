use super::*;
use crate::device::{Buds, DeviceKind};
use crate::gui::{Buffer, Theme, rect};
use crate::i18n::tr;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_CHECKED, ODS_DISABLED, ODS_SELECTED, ODT_MENU};
use windows::Win32::UI::WindowsAndMessaging::*;

fn row(menu: HMENU, pos: u32) -> MENUITEMINFOW {
    let mut info = MENUITEMINFOW {
        cbSize: size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_DATA | MIIM_STATE | MIIM_SUBMENU | MIIM_FTYPE | MIIM_ID,
        ..Default::default()
    };
    unsafe { GetMenuItemInfoW(menu, pos, true, &mut info) }.unwrap();
    info
}

// Use the same measurement, conversion, state flags and painting as a real popup.
fn render(menu: HMENU, selected: u32) -> Buffer {
    let owner = HWND::default();
    let mut rows = Vec::new();
    let (mut width, mut height) = (0, 0);
    for i in 0..unsafe { GetMenuItemCount(Some(menu)) } as u32 {
        let info = row(menu, i);
        assert_ne!(info.fType.0 & MFT_OWNERDRAW.0, 0);
        let (w, h) = measure_menu_item(owner, info.dwItemData).unwrap();
        width = width.max(w as i32);
        rows.push((i, info, height, h as i32));
        height += h as i32;
    }
    // On Windows 11 at 96 DPI, TrackPopupMenu adds 14 px to rcItem although the metric is 15.
    // Exercise that narrower drawing rectangle instead of assuming a perfect round trip.
    width += unsafe { GetSystemMetrics(SM_CXMENUCHECK) } - 1;
    let b = Buffer::new(width, height).unwrap();
    for (i, info, y, h) in rows {
        let mut draw = DRAWITEMSTRUCT {
            CtlType: ODT_MENU, hwndItem: HWND(menu.0), hDC: b.dc,
            rcItem: rect(0, y, width, h), itemData: info.dwItemData, ..Default::default()
        };
        if i == selected { draw.itemState.0 |= ODS_SELECTED.0; }
        if info.fState.0 & MFS_CHECKED.0 != 0 { draw.itemState.0 |= ODS_CHECKED.0; }
        if info.fState.0 & MFS_DISABLED.0 != 0 { draw.itemState.0 |= ODS_DISABLED.0; }
        assert!(draw_menu_item(owner, &draw, 1.0));
    }
    b
}

fn device(name: &str, kind: DeviceKind, percent: i32) -> DeviceStatus {
    DeviceStatus { key: format!("fixture-{name}"), name: name.into(), kind, percent, ..Default::default() }
}

fn devices(menu: HMENU, icons: &mut MenuIcons, data: &[DeviceStatus]) {
    crate::settings::append_device_menus(
        menu, data, &[], r"Software\BatteryHubTest\MenuFixtures", &Default::default(), &Default::default(),
        false, icons,
    );
}

#[test]
fn device_name_survives_native_menu_width() {
    let owner = HWND::default();
    let name = "Logitech G PRO X SUPERLIGHT";
    for scale in [1.0_f32, 1.5] {
        let menu = unsafe { CreatePopupMenu() }.unwrap();
        let mut icons = MenuIcons::new(owner, true);
        devices(menu, &mut icons, &[device(name, DeviceKind::Mouse, 96)]);
        let t = Theme::onyx();
        let style = ModernMenu::apply_style(menu, Some(&icons), owner, t, None, scale);
        let mut actual = render(menu, u32::MAX);
        let (width, h) = actual.size();
        let left = (34.0 * scale).round() as i32;
        let mut reference = Buffer::new(width, h).unwrap();
        reference.clear(t.bg);
        let font = MENU_STYLE.with(|m| m.borrow().as_ref().unwrap().font);
        let text_width = reference.measure(name, font).cx;
        // Compare the painted letters against an unconstrained label without DT_END_ELLIPSIS.
        reference.text(name, font, t.text, rect(left, 0, width - left, h), DT_VCENTER | DT_SINGLELINE);
        let pixels = actual.px();
        let expected = reference.px();
        let mismatches = (0..h).filter(|y| {
            let start = (y * width + left) as usize;
            let end = start + text_width as usize;
            pixels[start..end] != expected[start..end]
        }).count();
        unsafe { DestroyMenu(menu) }.unwrap();
        drop(style);
        assert_eq!(mismatches, 0, "clipped {name} at scale {scale}, row {width}px, text {text_width}px");
    }
}

#[test]
fn context_menu_columns_survive_long_names_and_recursive_conversion() {
    let owner = HWND::default();
    for t in [Theme::onyx(), Theme::pearl()] {
        for scale in [1.0_f32, 1.5] {
            let menu = unsafe { CreatePopupMenu() }.unwrap();
            let mut icons = MenuIcons::new(owner, t.dark);
            let name = "Mouse & Keyboard — ".repeat(12);
            let mouse = "Logitech G PRO X SUPERLIGHT";
            devices(menu, &mut icons, &[
                device(&name, DeviceKind::Mouse, 8),
                DeviceStatus { charging: true, ..device(mouse, DeviceKind::Mouse, 79) },
            ]);
            let sub = row(menu, 0).hSubMenu;
            let command = row(sub, 2).wID;
            let style = ModernMenu::apply_style(menu, Some(&icons), owner, t, None, scale);
            assert_eq!(row(sub, 2).wID, command);
            let mut buf = [0u16; 512];
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32, fMask: MIIM_STRING, cch: 512,
                dwTypeData: windows::core::PWSTR(buf.as_mut_ptr()), ..Default::default()
            };
            unsafe { GetMenuItemInfoW(menu, 0, true, &mut info) }.unwrap();
            assert!(util::from_wide(&buf[..info.cch as usize]).starts_with(&name));
            let mut b = render(menu, 0);
            let (w, h) = b.size();
            let px = |n: f32| (scale * n).round() as i32;
            assert_eq!(h, px(64.0));
            assert!(w <= px(410.0));
            // Check each row on its own so that a wider sibling cannot hide premature truncation.
            let check = unsafe { GetSystemMetrics(SM_CXMENUCHECK) };
            for (pos, label) in [(0, name.as_str()), (1, mouse)] {
                let id = row(menu, pos).dwItemData;
                let width = measure_menu_item(owner, id).unwrap().0 as i32 + check;
                MENU_STYLE.with(|m| {
                    let style = m.borrow();
                    let st = style.as_ref().unwrap();
                    let reading = st.items[&id].reading.as_ref().unwrap();
                    let values = reading.width(scale, b.measure(&reading.value, st.font).cx);
                    let available = width - px(34.0) - px(16.0) - values - px(30.0);
                    let measured = b.measure(label, st.font).cx;
                    if pos == 0 {
                        assert_eq!(available, px(220.0));
                        assert!(measured > available);
                    } else {
                        assert!(measured <= available, "{label} needs {measured}px, got {available}px");
                    }
                });
            }
            let pixel = |c| { let (r, g, b) = split(c); u32::from_be_bytes([0, r, g, b]) };
            let data = b.px();
            let at = |x, y| data[(y * w + x) as usize] & 0xFFFFFF;
            assert_eq!(at(0, 0), pixel(t.bg));
            assert_eq!(at(px(5.0), px(16.0)), pixel(t.button_hover));
            let x = w - px(30.0) - px(40.0);
            assert_eq!(at(x + px(1.0), px(16.0)), pixel(t.red));
            assert_eq!(at(x + px(1.0), px(48.0)), pixel(t.blue));
            for y in [px(16.0), px(48.0)] {
                assert_eq!(at(x + px(36.0), y), pixel(t.track));
                let text_right = x - px(8.0);
                assert!((y - px(8.0)..y + px(8.0)).any(|yy| {
                    (text_right - px(24.0)..text_right).any(|xx| at(xx, yy) != at(0, yy) && at(xx, yy) != pixel(t.button_hover))
                }));
            }
            let _ = render(sub, 0);
            let levels = (0..unsafe { GetMenuItemCount(Some(sub)) } as u32).map(|i| row(sub, i).hSubMenu).find(|m| !m.0.is_null()).unwrap();
            let _ = render(levels, 0);
            unsafe { DestroyMenu(menu) }.unwrap();
            drop(style);
        }
    }
}

#[test]
fn context_menu_preserves_radio_and_check_marks_and_the_dpi_command() {
    let owner = HWND::default();
    let t = Theme::pearl();
    let menu = unsafe { CreatePopupMenu() }.unwrap();
    let mut icons = MenuIcons::new(owner, t.dark);
    unsafe {
        AppendMenuW(menu, MF_STRING, 1, &HSTRING::from("Modify DPI")).unwrap();
        AppendMenuW(menu, MF_STRING | MF_CHECKED, 2, &HSTRING::from("Widget")).unwrap();
        AppendMenuW(menu, MF_STRING, 3, &HSTRING::from("°C")).unwrap();
        AppendMenuW(menu, MF_STRING, 4, &HSTRING::from("°F")).unwrap();
        CheckMenuRadioItem(menu, 3, 4, 3, MF_BYCOMMAND.0).unwrap();
    }
    icons.set(menu, 1, false, glyph::RENAME);
    let style = ModernMenu::apply_style(menu, Some(&icons), owner, t, None, 1.0);
    assert_eq!(row(menu, 0).wID, 1);
    assert_ne!(row(menu, 1).fState.0 & MFS_CHECKED.0, 0);
    assert_ne!(row(menu, 2).fType.0 & MFT_RADIOCHECK.0, 0);
    let mut b = render(menu, 0);
    let (w, _) = b.size();
    let (r, g, blue) = split(t.accent);
    assert_eq!(b.px()[(w * 80 + 17) as usize] & 0xffffff, u32::from_be_bytes([0, r, g, blue]));
    unsafe { DestroyMenu(menu) }.unwrap();
    drop(style);
}

fn save(name: &str, mut b: Buffer) {
    let (w, h) = b.size();
    let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
    ppm.extend(b.px().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
    std::fs::write(format!("target/previews/menu-{name}.ppm"), ppm).unwrap();
}

#[test]
#[ignore = "writes menu pictures using sample readings"]
fn paint_menu_previews() {
    use DeviceKind::*;
    std::fs::create_dir_all("target/previews").unwrap();
    crate::i18n::set_language("uk");
    let data = [
        device("Logitech G PRO X SUPERLIGHT", Mouse, 96),
        DeviceStatus { charging: true, ..device("Studio 75", Keyboard, 42) },
        device("ULT WEAR", Headset, 92),
        DeviceStatus { buds: Some(Buds { left: 83, right: 71, case: Some((56, false)), ..Default::default() }), ..device("Buds Mini", Earbuds, 71) },
        DeviceStatus { asleep: true, ..device("Arc Wireless Controller Limited Edition", Gamepad, 58) },
        device("ЦП", Reading, 27), device("ОЗП", Reading, 63), device("ГП", Reading, 18),
        DeviceStatus { level_text: "46 °C".into(), ..device("Температура ЦП", Reading, -1) },
        DeviceStatus { level_text: "↓ 8.2 MB/s   ↑ 1.4 MB/s".into(), ..device("Мережа", Reading, -1) },
    ];
    let owner = HWND::default();
    let states = [
        DeviceStatus { connected: false, ..device("Arc", Gamepad, 11) },
        DeviceStatus { full: true, ..device("Studio 75", Keyboard, 100) },
        DeviceStatus { level_text: "Low".into(), ..device("Aero", Mouse, -1) },
        device("Nova Air", Headset, -1),
        device("Studio Mic", Microphone, 0),
    ];
    let menu = unsafe { CreatePopupMenu() }.unwrap();
    let mut icons = MenuIcons::new(owner, true);
    devices(menu, &mut icons, &states);
    let style = ModernMenu::apply_style(menu, Some(&icons), owner, Theme::onyx(), None, 1.0);
    save("states", render(menu, 1));
    unsafe { DestroyMenu(menu) }.unwrap();
    drop(style);

    let ocean = Theme::of(crate::palettes::find("Ocean", true).unwrap());
    let apricot = Theme::of(crate::palettes::find("Apricot", false).unwrap());
    for t in [Theme::onyx(), ocean, Theme::pearl(), apricot] {
        for (zoom, compact) in [(100, false), (150, false), (100, true)] {
            // In a short menu the mouse itself determines the width, without a long status beside it.
            if compact && !matches!(t.name, "Apricot" | "Onyx" | "Pearl") {
                continue;
            }
            let scale = zoom as f32 / 100.0;
            let menu = unsafe { CreatePopupMenu() }.unwrap();
            let mut icons = MenuIcons::new(owner, t.dark);
            let add = |icons: &mut MenuIcons, label: &str, icon: char, popup: bool| unsafe {
                let i = GetMenuItemCount(Some(menu)) as u32;
                if popup {
                    let sub = CreatePopupMenu().unwrap();
                    AppendMenuW(menu, MF_POPUP, sub.0 as usize, &HSTRING::from(tr(label))).unwrap();
                } else {
                    AppendMenuW(menu, MF_STRING, i as usize + 1, &HSTRING::from(tr(label))).unwrap();
                }
                icons.set(menu, i, true, icon);
            };
            let separator = || unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()).unwrap() };
            add(&mut icons, "Dashboard...", glyph::DASHBOARD, false);
            separator();
            if compact {
                let short = [data[0].clone(), data[2].clone(), data[5].clone(), data[6].clone(), data[7].clone()];
                devices(menu, &mut icons, &short);
            } else {
                devices(menu, &mut icons, &data);
            }
            separator();
            add(&mut icons, "Refresh devices", glyph::SYNC, false);
            add(&mut icons, "Refresh battery levels", glyph::REFRESH, false);
            separator();
            add(&mut icons, "Settings", glyph::SETTINGS, false);
            add(&mut icons, "Help", glyph::INFO, true);
            separator();
            add(&mut icons, "Exit", glyph::EXIT, false);
            let style = ModernMenu::apply_style(menu, Some(&icons), owner, t, None, scale);
            let variant = if compact { "-short" } else { "" };
            save(&format!("{}-{zoom}{variant}", t.name), render(menu, 2));
            if !compact && zoom == 100 && matches!(t.name, "Onyx" | "Apricot") {
                let sub = if t.name == "Onyx" { "submenu" } else { "Apricot-submenu" };
                save(sub, render(row(menu, 2).hSubMenu, 2));
            }
            unsafe { DestroyMenu(menu) }.unwrap();
            drop(style);
        }
    }
}

#[test]
fn deleting_rows_keeps_readings_and_icons_on_their_own_rows() {
    // The tray's device menus drop their header: its reading must not move to "Dashboard...".
    let owner = HWND::default();
    let menu = unsafe { CreatePopupMenu() }.unwrap();
    let mut icons = MenuIcons::owner_drawn();
    devices(menu, &mut icons, &[device("First", DeviceKind::Mouse, 40), device("Second", DeviceKind::Keyboard, 70)]);
    let sub = row(menu, 0).hSubMenu;
    let dashboard = row(sub, 2).wID;
    for pos in [1, 0] {
        unsafe { DeleteMenu(sub, pos, MF_BYPOSITION) }.unwrap();
        icons.row_deleted(sub, pos);
    }
    unsafe { RemoveMenu(menu, 0, MF_BYPOSITION) }.unwrap();
    icons.row_deleted(menu, 0);
    let style = ModernMenu::apply_style(sub, Some(&icons), owner, Theme::onyx(), None, 1.0);
    let of = |data: usize| MENU_STYLE.with(|m| {
        let m = m.borrow();
        let item = &m.as_ref().unwrap().items[&data];
        (item.text.clone(), item.reading.as_ref().map(|r| r.value.clone()), item.glyph)
    });
    assert_eq!(row(sub, 0).wID, dashboard);
    assert_eq!(of(row(sub, 0).dwItemData), (tr("Dashboard..."), None, Some(glyph::DASHBOARD)));
    drop(style);
    let style = ModernMenu::apply_style(menu, Some(&icons), owner, Theme::onyx(), None, 1.0);
    assert_eq!(of(row(menu, 0).dwItemData), ("Second".into(), Some("70%".into()), Some(DeviceKind::Keyboard.glyph())));
    drop(style);
    unsafe {
        DestroyMenu(sub).unwrap();
        DestroyMenu(menu).unwrap();
    }
}

#[test]
fn an_open_menu_takes_new_readings_and_keeps_its_submenus() {
    let owner = HWND::default();
    let build = |percent, extra: bool| {
        let menu = unsafe { CreatePopupMenu() }.unwrap();
        let mut icons = MenuIcons::owner_drawn();
        let mut list = vec![device("Mouse", DeviceKind::Mouse, percent)];
        if extra {
            list.push(device("Board", DeviceKind::Keyboard, 12));
        }
        devices(menu, &mut icons, &list);
        (menu, icons)
    };
    let (menu, icons) = build(80, false);
    let sub = row(menu, 0).hSubMenu;
    let modern = ModernMenu::apply_style(menu, Some(&icons), owner, Theme::onyx(), None, 1.0);
    let of = |pos| MENU_STYLE.with(|m| {
        let m = m.borrow();
        let item = &m.as_ref().unwrap().items[&row(menu, pos).dwItemData];
        (item.text.clone(), item.reading.as_ref().map(|r| r.value.clone()))
    });
    assert_eq!(of(0), ("Mouse".into(), Some("80%".into())));

    let (fresh, icons) = build(79, true);
    // A child is open: the parent's layout waits.
    assert!(modern.refresh(menu, fresh, &icons, &[menu]).unwrap().deferred);
    assert_eq!(of(0).1, Some("80%".into()));
    let result = modern.refresh(menu, fresh, &icons, &[]).unwrap();
    assert!(!result.deferred && result.changed.contains(&menu));
    assert_eq!(row(menu, 0).hSubMenu, sub);
    assert_eq!(of(0), ("Mouse".into(), Some("79%".into())));
    assert_eq!(of(1), ("Board".into(), Some("12%".into())));
    let _ = render(menu, 1);
    drop(modern);
    unsafe {
        DestroyMenu(fresh).unwrap();
        DestroyMenu(menu).unwrap();
    }
}
