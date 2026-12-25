//! Share the actual menu builder/command handlers with the dashboard.
//! The full menus here are transient data only. They are never tracked.
use super::*;
use batteryhub::dashboard::preferences::{self, Item, Kind};
use settings::{DeviceAction as D, ProfileAction as P};

pub(super) const DEVICE_LINKS: std::ops::Range<usize> = 61_700..61_800;
const STYLES: std::ops::Range<usize> = 61_600..61_605;

pub(super) fn open(target: HWND, device: Option<&DeviceStatus>) {
    let first = with_app(|a| a.dashboard_devices().into_iter().next()).flatten();
    preferences::open(target, device, first);
}

pub(super) fn respond(hwnd: HWND, target: HWND) {
    let Some(token) = preferences::take_request(hwnd) else { return };
    let Some(guard) = MenuGuard::enter() else {
        if let Some(main) = with_app(|a| a.main) {
            preferences::deliver(main, hwnd, &Item::new(Kind::Group, String::new(), vec![]));
        }
        return;
    };
    let mut guard = Some(guard);
    let from = (!target.0.is_null()).then_some(target);
    // Rebuild before acting (the device order, monitor, or enabled state may
    // have changed), then read back the settings, including cancelled dialogs.
    unsafe {
        if token != 0 {
            show_menu_once(from, &mut guard, POINT::default(), None, Some((hwnd, token)));
        }
        show_menu_once(from, &mut guard, POINT::default(), None, Some((hwnd, 0)));
    }
    // Placing the widget waits while a menu is open: a new style changed its size, so place it now.
    drop(guard);
    if token != 0 {
        with_app(|a| a.tick());
    }
}

fn quick(id: usize) -> bool {
    matches!(settings::decode_menu_id(id), Some((_, D::Dashboard(_))))
}

pub(super) fn quick_actions(menu: HMENU, icons: &mut ui::MenuIcons) {
    unsafe {
        for pos in 0..GetMenuItemCount(Some(menu)) {
            let sub = GetSubMenu(menu, pos);
            if sub.0.is_null() {
                continue;
            }
            // An add-on's own submenu (what it offers, its settings) is not a device's: it stays whole.
            let count = GetMenuItemCount(Some(sub));
            let addons = super::ID_ADDON_OPTION..super::ID_ADDON_SETTINGS + 50;
            if (0..count).any(|i| addons.contains(&(GetMenuItemID(sub, i) as usize))) {
                continue;
            }
            let mut device = None;
            for i in (0..count).rev() {
                let cmd = GetMenuItemID(sub, i) as usize;
                if cmd < settings::MERGE_ID_BASE
                    && let Some((index, _)) = settings::decode_menu_id(cmd)
                {
                    device = Some(index);
                }
                if cmd >= settings::MERGE_ID_BASE || !quick(cmd) {
                    if DeleteMenu(sub, i as u32, MF_BYPOSITION).is_ok() {
                        icons.row_deleted(sub, i as u32);
                    }
                }
            }
            if let Some(id) = device.map(|i| DEVICE_LINKS.start + i).filter(|i| DEVICE_LINKS.contains(i)) {
                let _ = AppendMenuW(sub, MF_STRING, id, &windows::core::HSTRING::from(tr("Settings")));
                icons.set(sub, id as u32, false, ui::glyph::SETTINGS);
            }
        }
    }
}

fn toggle(id: usize) -> bool {
    // These ids lie above the devices' merge ids.
    if matches!(id, ID_FLOAT_FULLSCREEN | ID_FLOAT_MONITORS | ID_WIDGET_ANIMATIONS | ID_FREE_WITH_CTRL | ID_INPUT_METHOD) {
        return true;
    }
    if let Some((_, a)) = settings::decode_profile_menu_id(id) {
        return matches!(a, P::FollowDefault | P::ToggleChart | P::ToggleTime | P::ToggleGlow | P::ToggleRedIcon | P::BatteryAlerts);
    }
    if id >= settings::MERGE_ID_BASE {
        return false;
    }
    if let Some((_, a)) = settings::decode_menu_id(id) {
        return matches!(
            a,
            D::ToggleKeep
                | D::ToggleRedIcon
                | D::ToggleShown
                | D::ToggleCardChart
                | D::ToggleCardTime
                | D::ToggleBatteryOnly
                | D::ToggleRiseCharging
                | D::ToggleGlow
                | D::ToggleSameNamePrompt
                | D::ToggleDpi
        );
    }
    matches!(
        id,
        ID_SHOW_EMPTY
            | ID_ICONS_MODE
            | ID_BACKGROUND
            | ID_GREY_CARD
            | ID_COMPACT
            | ID_MIRRORING
            | ID_LOCK_ORDER
            | ID_RING
            | ID_SHOW_BAR
            | ID_SHOW_PERCENT
            | ID_TEXT_BOLD
            | ID_CHARGE_ANIM
            | ID_LEVEL_COLORS
            | ID_CONNECTION_ICONS
            | ID_CAPTIONS
            | ID_ON_CHANGE
            | ID_PAUSE_IN_GAMES
            | ID_MOUSE_DPI
            | ID_PS_BLUETOOTH
            | ID_SOUND_TOGGLE
            | ID_AUTOSTART
            | ID_AUTO_UPDATE
            | ID_SILENT_UPDATE
            | ID_HIDE_SIGN
            | ID_TRY_UNKNOWN
            | ID_NOTIFY_FULL
            | ID_BEDTIME
            | ID_BEDTIME_NOT_GAMES
            | ID_BEDTIME_NOT_VIDEOS
    )
}

fn radio(id: usize) -> bool {
    if let Some((_, a)) = settings::decode_profile_menu_id(id) {
        return matches!(a, P::SetColor(_) | P::ChooseColor | P::WarningThreshold(_) | P::Display(_));
    }
    if id >= settings::MERGE_ID_BASE {
        return false;
    }
    if let Some((_, a)) = settings::decode_menu_id(id) {
        return matches!(a, D::CardDismiss(_) | D::CardOpen(_) | D::Threshold(_) | D::IconColor(_) | D::CustomColor | D::Buds(_) | D::CardBgDim(_));
    }
    matches!(id, ID_SIDE_RIGHT | ID_SIDE_LEFT | ID_SIDE_BEFORE | ID_SIDE_ICONS | ID_LANG_AUTO |
        ID_MONITOR_ALL..=ID_MONITOR_GONE |
        ID_POSITION_FIRST..=ID_POSITION_CUSTOM | ID_HEIGHT_FIRST..=ID_HEIGHT_CUSTOM | ID_LANG_FIRST..=ID_LANG_LAST)
        || (ID_TEXT_SIZE_FIRST..ID_TEXT_SIZE_FIRST + TEXT_SIZES.len()).contains(&id)
        || (ID_INTERVAL_BASE..ID_INTERVAL_BASE + INTERVALS.len()).contains(&id)
        || (ID_KEEP_LEVEL_BASE..ID_KEEP_LEVEL_BASE + KEEP_LEVEL_HOURS.len()).contains(&id)
}

fn group(title: String, children: Vec<Item>) -> Item {
    Item::new(Kind::Group, title, children)
}

fn read(menu: HMENU, icons: &ui::MenuIcons) -> Vec<Item> {
    let mut rows = Vec::new();
    for pos in 0..unsafe { GetMenuItemCount(Some(menu)) }.max(0) as u32 {
        let mut buf = [0u16; 1024];
        let Ok(raw) = ui::ModernMenu::menu_row(menu, pos, &mut buf) else { continue };
        if raw.fType.0 & MFT_SEPARATOR.0 != 0 {
            continue;
        }
        let title = batteryhub::util::from_wide(&buf[..(raw.cch as usize).min(buf.len())]);
        let mut row = if raw.hSubMenu.0.is_null() {
            let id = raw.wID as usize;
            let mut item = Item::new(if toggle(id) { Kind::Toggle } else { Kind::Action }, title, vec![]);
            item.command = id;
            item
        } else {
            let children = read(raw.hSubMenu, icons);
            let kind = if children.iter().all(|i| radio(i.command) || i.disabled) && children.iter().any(|i| !i.disabled && radio(i.command)) {
                Kind::Select
            } else {
                Kind::Folder
            };
            Item::new(kind, title, children)
        };
        row.glyph = icons.glyph_of(menu, pos, raw.wID);
        row.checked = raw.fState.0 & MFS_CHECKED.0 != 0;
        row.disabled = raw.fState.0 & MFS_DISABLED.0 != 0;
        rows.push(row);
    }
    rows
}

/// Which BatteryHub this is, its updates and its pages.
fn about() -> Item {
    let busy = UPDATE_BUSY.load(std::sync::atomic::Ordering::Relaxed);
    let rows = [
        (0, trf("Version {version}", &[("version", &batteryhub::install::build_text())]), ui::glyph::INFO),
        (ID_CHECK_UPDATES, tr(if busy { "Checking for updates..." } else { "Check for updates..." }), ui::glyph::DOWNLOAD),
        (ID_HELP_GITHUB, tr("Go to the GitHub page"), '\u{E943}'),
        (ID_SITE, tr("Go to the BatteryHub website"), '\u{E774}'),
        (ID_SITE_DEVICES, tr("See the list of devices"), '\u{E8FD}'),
    ];
    let row = |(command, title, glyph)| {
        let mut item = Item::new(Kind::Action, title, vec![]);
        (item.command, item.glyph, item.disabled) = (command, Some(glyph), command == ID_CHECK_UPDATES && busy);
        item
    };
    group(tr("About BatteryHub"), rows.into_iter().map(row).collect())
}

/// The section of a device's page a row belongs under, by the first command in it.
fn section_of(row: &Item) -> usize {
    fn first(row: &Item) -> Option<D> {
        settings::decode_menu_id(row.command)
            .filter(|_| row.command < settings::MERGE_ID_BASE)
            .map(|(_, a)| a)
            .or_else(|| row.children.iter().find_map(first))
    }
    match first(row) {
        Some(D::CustomIcon | D::ResetIcon | D::IconColor(_) | D::CustomColor | D::ToggleGlow | D::Buds(_)) => 1,
        Some(
            D::CardOpen(_) | D::CardDismiss(_) | D::ToggleCardChart | D::ToggleCardTime | D::CardDelay(_) | D::CardBackground
            | D::ResetCardBackground | D::CardBgDim(_) | D::ToggleDpi,
        ) => 2,
        Some(D::Threshold(_) | D::ToggleRedIcon | D::BatteryAlerts) => 3,
        Some(D::ToggleBatteryOnly | D::ToggleRiseCharging | D::ResetHistory | D::SaveProfile(_)) => 4,
        _ => 0,
    }
}

fn sections(rows: Vec<Item>) -> Vec<Item> {
    let mut groups: Vec<Item> =
        [n_("General"), n_("Icon"), n_("Hover card"), n_("Warnings"), n_("Advanced")].map(|title| group(tr(title), vec![])).into();
    for row in rows {
        groups[section_of(&row)].children.push(row);
    }
    groups.retain(|g| !g.children.is_empty());
    groups
}

fn has(node: &Item, id: usize) -> bool {
    node.command == id || node.children.iter().any(|c| has(c, id))
}

fn style(look: &Look, vertical: bool) -> usize {
    if look.ring {
        1
    } else if look.show_bar {
        2
    } else if look.percent_off {
        4
    } else if look.compact && !vertical {
        3
    } else {
        0
    }
}

fn apply_style(look: &mut Look, index: usize) {
    look.ring = index == 1;
    look.show_bar = index == 2;
    look.compact = index == 3;
    if index == 1 {
        look.ring_percent = false;
    } else {
        look.percent_off = index == 4;
    }
}

pub(super) fn preset(cmd: usize, entries: &MenuEntries) -> bool {
    if !STYLES.contains(&cmd) {
        return false;
    }
    with_app(|a| {
        a.set_look(entries.target, None, |l| apply_style(l, cmd - STYLES.start));
        a.pop_changed(entries.target);
    });
    true
}

fn previews(look: &Look, vertical: bool) -> Item {
    let current = style(look, vertical);
    let mut items = Vec::new();
    for (i, title) in preferences::STYLE_NAMES.into_iter().enumerate() {
        let mut item = Item::new(Kind::Action, tr(title), vec![]);
        item.checked = current == i;
        item.disabled = vertical && i == 3;
        item.command = STYLES.start + i;
        items.push(item);
    }
    Item::new(Kind::Preview, tr(preferences::STYLE_LABEL), items)
}

fn take(rows: &mut Vec<Item>, ids: &[usize]) -> Vec<Item> {
    ids.iter().filter_map(|&id| rows.iter().position(|row| has(row, id)).map(|i| rows.remove(i))).collect()
}

fn split_options(row: &mut Item, extra: &mut Vec<Item>) {
    let (choices, more) = std::mem::take(&mut row.children).into_iter().partition::<Vec<_>, _>(|i| radio(i.command));
    row.children = choices;
    row.kind = Kind::Select;
    extra.extend(more);
}

pub(super) fn model(menu: HMENU, icons: &ui::MenuIcons, entries: &MenuEntries, devices: &[DeviceStatus], off: &[DeviceStatus]) -> Item {
    let mut root = read(menu, icons);
    let mut widget = take(&mut root, &[ID_RING]).pop().map(|r| r.children).unwrap_or_default();
    let mut system = take(&mut root, &[ID_AUTOSTART]).pop().map(|r| r.children).unwrap_or_default();
    let mut per_device = Vec::new();
    let mut readings = Vec::new();
    for mut item in root {
        if item.kind != Kind::Folder {
            continue;
        }
        let Some((index, _)) = item.children.iter().find_map(|r| settings::decode_menu_id(r.command)) else { continue };
        let Some(d) = devices.get(index) else { continue };
        // An add-on's device has its settings with the add-ons.
        if addon_host::is_device_key(&d.key) {
            continue;
        }
        item.children.retain(|i| !quick(i.command) && !(i.disabled && i.command == 0 && i.children.is_empty()));
        item.token = batteryhub::util::fnv1a(&d.key).max(1);
        item.children = sections(std::mem::take(&mut item.children));
        match drawn::owner_of_reading(&d.key) {
            Some(id) => readings.push((id, item)),
            // A widget an add-on draws itself is no device: its settings are with the add-ons.
            None if d.is_system() => {}
            None => per_device.push(item),
        }
    }
    if let Some(i) = system.iter().position(|i| i.children.iter().any(|p| p.children.iter().any(|r| settings::decode_profile_menu_id(r.command).is_some()))) {
        let mut defaults = system.remove(i);
        defaults.token = batteryhub::util::fnv1a("profile:defaults").max(1);
        per_device.push(defaults);
    }
    let mut extra = vec![];
    for row in &mut widget {
        if has(row, ID_TEXT_SIZE_FIRST) {
            split_options(row, &mut extra);
        }
    }
    widget.extend(extra);
    let vertical = with_app(|a| a.strip_vertical(entries.target)).unwrap_or(false);
    let charge = take(&mut widget, &[ID_SHOW_PERCENT, ID_TEXT_SIZE_FIRST, ID_TEXT_BOLD, ID_SHOW_BAR, ID_RING, ID_LEVEL_COLORS]);
    let icons = take(&mut widget, &[ID_CHARGE_ANIM, ID_CONNECTION_ICONS, ID_COMPACT, ID_CAPTIONS]);
    let mut position = take(&mut widget, &[ID_SIDE_RIGHT, ID_POSITION_FIRST, ID_HEIGHT_FIRST, ID_MONITOR_ALL, ID_MIRRORING, ID_LOCK_ORDER]);
    let mut loose = take(&mut widget, &[ID_FLOAT_MONITORS, ID_FLOAT_FULLSCREEN]);
    // Those for where no widget is wait, grey, until one is there.
    if float::some_out(false) && with_app(|a| a.visible().iter().all(|d| float::out_devices().contains(&d.key))).unwrap_or(false) {
        position.iter_mut().for_each(|i| i.disabled = true);
    }
    for row in &mut loose {
        row.disabled |= !float::some_out(row.command == ID_FLOAT_FULLSCREEN);
    }
    let reads = take(&mut system, &[ID_INTERVAL_BASE, ID_KEEP_LEVEL_BASE, ID_ON_CHANGE, ID_PAUSE_IN_GAMES, ID_MOUSE_DPI, ID_PS_BLUETOOTH]);
    let sound = take(&mut system, &[ID_SOUND_TOGGLE]).pop().map(|r| r.children).unwrap_or_default();
    let mut more = vec![];
    for row in &mut system {
        if has(row, ID_LANG_AUTO) {
            split_options(row, &mut more);
        }
    }
    system.extend(more);
    let mut model = group(
        batteryhub::i18n::current(),
        vec![
            group(tr("Widget"), vec![previews(&entries.look, vertical), group(tr("Battery"), charge), group(tr(preferences::ICONS_LABEL), icons)]),
            group(tr("Taskbar"), vec![group(tr("Widget position: devices"), position), group(tr("Off the taskbar"), loose), group(tr("Widget"), widget)]),
            // One group for each add-on, shown on its page.
            group(tr("Add-ons"), sections::build(&entries.others, readings)),
            group(tr("My devices"), vec![group(tr("Devices"), per_device)]),
            group(tr("System"), vec![about(), group(tr("Battery"), reads), group(tr("Low-battery sound"), sound), group(tr("App settings"), system)]),
        ],
    );
    // Never apply a command by an old index to a different device or display.
    let keys: Vec<_> = devices.iter().chain(off).map(|d| &d.key).collect();
    let context = format!("{:?}:{keys:?}:{:?}:{:?}:{:?}", entries.target, entries.others, entries.languages, batteryhub::addons::ids());
    model.bind(batteryhub::util::fnv1a(&context));
    model
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_on_or_off_is_a_switch() {
        assert!([ID_WIDGET_ANIMATIONS, ID_FREE_WITH_CTRL, ID_FLOAT_FULLSCREEN, ID_RING].into_iter().all(toggle));
        assert!(![ID_BACKGROUND_FPS, ID_CHECK_UPDATES].into_iter().any(toggle));
    }

    /// The styles once had the numbers of "Notify when fully charged" and "Disconnect idle controllers",
    /// the links to a device's page those of the evening reminder and "Reset widget positions".
    #[test]
    fn no_command_has_the_number_of_another() {
        let one = |id: usize| id..id + 1;
        let mut all = vec![
            DEVICE_LINKS,
            STYLES,
            ID_LINK_FIRST..ID_LINK_END,
            one(ID_NOTIFY_FULL),
            ID_IDLE_PADS_FIRST..ID_IDLE_PADS_FIRST + batteryhub::idle_pads::CHOICES.len(),
            ID_BEDTIME_BELOW_FIRST..ID_BEDTIME_BELOW_FIRST + BEDTIME_BELOW.len(),
            ID_BEDTIME_FROM_FIRST..ID_BEDTIME_FROM_FIRST + BEDTIME_FROM.len(),
            ID_MOVE_TICKED_FIRST..ID_MOVE_TICKED_FIRST + MOVE_TICKED.len(),
            ID_TEXT_SIZE_FIRST..ID_TEXT_SIZE_FIRST + TEXT_SIZES.len(),
            ID_KEEP_LEVEL_BASE..ID_KEEP_LEVEL_BASE + KEEP_LEVEL_HOURS.len(),
            ID_INTERVAL_BASE..ID_INTERVAL_BASE + INTERVALS.len(),
            ID_POSITION_FIRST..ID_POSITION_CUSTOM + 1,
            ID_HEIGHT_FIRST..ID_HEIGHT_CUSTOM + 1,
            ID_LANG_FIRST..ID_LANG_LAST + 1,
            ID_MONITOR_ALL..ID_MONITOR_GONE + 1,
            ID_HELP_RELEASE_FIRST..ID_HELP_RELEASE_FIRST + HELP_RELEASES,
            float::GROUP_IDS..float::GROUP_IDS_END,
        ];
        all.extend(
            [
                ID_BEDTIME, ID_BEDTIME_NOT_GAMES, ID_BEDTIME_NOT_VIDEOS, ID_BEDTIME_TEST, ID_RESET_POSITIONS, ID_UNLINK_ALL, ID_SITE,
                ID_SITE_DEVICES, ID_FLOAT_FULLSCREEN, ID_FLOAT_MONITORS, ID_FEEDBACK, ID_HIDE_SIGN, ID_REFRESH_WIDGETS, ID_RING,
                ID_LEVEL_COLORS, ID_GREY_CARD, ID_PS_BLUETOOTH, ID_SOUND_TOGGLE, ID_CAPTIONS, ID_TEXT_BOLD, ID_PAUSE_IN_GAMES,
                ID_TRY_UNKNOWN, ID_MOUSE_DPI, ID_HELP_GITHUB, ID_HELP_DISCORD, ID_HELP_FREE, ID_SHOW_EMPTY, ID_POSITION_MOVE,
                ID_MIRRORING, ID_LOCK_ORDER, ID_CHARGE_ANIM, ID_CONNECTION_ICONS, ID_SIDE_ICONS, ID_SIDE_BEFORE,
            ]
            .map(one),
        );
        all.sort_by_key(|r| r.start);
        for pair in all.windows(2) {
            assert!(pair[0].end <= pair[1].start, "{pair:?}");
        }
        for id in all.into_iter().flatten() {
            assert!(settings::decode_menu_id(id).is_none() && settings::decode_profile_menu_id(id).is_none(), "{id}");
        }
    }

    #[test]
    fn styles_are_real_combinations_and_leave_other_settings_alone() {
        let mut look = Look { charge_anim: true, badges: true, background: true, level_colors: true, ..Default::default() };
        for index in [4, 3, 1, 0, 2] {
            apply_style(&mut look, index);
            assert_eq!(style(&look, false), index);
            assert!(look.badges && look.charge_anim && look.background && look.level_colors);
            assert_eq!(look.percent(), !matches!(index, 1 | 4));
            let samples = previews(&look, false);
            assert_eq!(samples.children.iter().filter(|p| p.checked).count(), 1);
            assert!(samples.children[index].checked);
        }
        let mut vertical = previews(&look, true);
        vertical.bind(100);
        assert!(vertical.children[3].disabled);
        assert_eq!(vertical.children[3].token, 0);
    }

    #[test]
    fn stale_device_or_monitor_indices_cannot_trigger_another_action() {
        let mut toggle = Item::new(Kind::Toggle, "Show".into(), vec![]);
        toggle.command = ID_SHOW_PERCENT;
        toggle.bind(17);
        let before = toggle.token;
        toggle.checked = true;
        toggle.bind(17);
        assert_eq!(toggle.resolve(before), None);
        toggle.checked = false;
        toggle.bind(18);
        assert_eq!(toggle.resolve(before), None);
    }

    #[test]
    fn dashboard_inherits_device_and_profile_actions_and_tray_keeps_shortcuts() {
        let list = [DeviceStatus { connected: true, key: "test:panel".into(), name: "Test device".into(), kind: DeviceKind::Mouse, ..Default::default() }];
        let key = r"Software\BatteryHubTests\PanelMenus";
        let mut icons = ui::MenuIcons::owner_drawn();
        unsafe {
            let menu = CreatePopupMenu().unwrap();
            let default_previews =
                settings::append_device_menus(menu, &list, &[], key, &HashSet::new(), &HashSet::new(), false, &mut icons);
            let widget = CreatePopupMenu().unwrap();
            let system = CreatePopupMenu().unwrap();
            for id in [ID_RING, ID_SHOW_BAR, ID_SHOW_PERCENT, ID_LOCK_ORDER, ID_COMPACT] {
                AppendMenuW(widget, MF_STRING | if id == ID_RING { MF_CHECKED } else { MF_ENABLED }, id, w!("Control")).unwrap();
            }
            AppendMenuW(system, MF_STRING, ID_AUTOSTART, w!("Start")).unwrap();
            AppendMenuW(system, MF_STRING | MF_GRAYED, ID_SILENT_UPDATE, w!("Silent")).unwrap();
            settings::append_device_profiles(system, key, &mut icons);
            AppendMenuW(menu, MF_POPUP, widget.0 as usize, w!("Widget")).unwrap();
            AppendMenuW(menu, MF_POPUP, system.0 as usize, w!("System")).unwrap();
            let entries = MenuEntries {
                target: HWND::default(),
                look: Look { ring: true, ..Default::default() },
                mirroring: true,
                offset: 0,
                offset_y: 0,
                others: vec![],
                languages: vec![],
                default_previews,
            };
            let view = model(menu, &icons, &entries, &list, &[]);
            assert_eq!(view.children.len(), 5);
            assert!(has(&view.children[0], ID_SHOW_PERCENT));
            assert!(has(&view.children[1], ID_LOCK_ORDER));
            assert!(has(&view.children[4], ID_AUTOSTART));
            let devices = &view.children[3].children[0].children;
            assert_eq!(devices.len(), 2);
            assert_eq!(devices[1].title, tr(settings::NEW_DEVICE_PROFILES));
            let rows: Vec<_> = devices[0].children.iter().flat_map(|g| &g.children).collect();
            assert!(devices[0].children.len() > 2 && devices[0].children.iter().all(|g| g.kind == Kind::Group));
            assert!(rows.iter().any(|r| r.kind == Kind::Toggle));
            assert!(!rows.iter().any(|r| quick(r.command)));
            let current = &view.children[0].children[1].children;
            let ring = current.iter().find(|r| r.command == ID_RING).unwrap();
            assert!(ring.checked && ring.kind == Kind::Toggle);
            assert_eq!(view.resolve(ring.token), Some(ID_RING));
            let silent = view.children[4].children[3].children.iter().find(|r| r.command == ID_SILENT_UPDATE).unwrap();
            assert!(silent.disabled && silent.token == 0);
            DeleteMenu(menu, 2, MF_BYPOSITION).unwrap();
            DeleteMenu(menu, 1, MF_BYPOSITION).unwrap();
            quick_actions(menu, &mut icons);
            let shortcuts = read(menu, &icons);
            let actions = &shortcuts[0].children;
            assert!(actions.iter().any(|i| quick(i.command)));
            assert_eq!(actions.last().unwrap().command, DEVICE_LINKS.start);
            assert!(actions.iter().all(|i| quick(i.command) || DEVICE_LINKS.contains(&i.command)));
            DestroyMenu(menu).unwrap();
        }
    }
}
