//! "Add-ons" in the dashboard: the official one to install, the user's own to switch on, and the
//! way to the folder and the guide. The taskbar program watches the folder and the switches.
use super::preferences::Control;
use super::*;
use crate::addons;
use windows::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONWARNING, MB_YESNO, MessageBoxW};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// 1 + the action whose shortcut is being waited for; 0: none.
static WAITING: AtomicUsize = AtomicUsize::new(0);
/// (1 + the action whose keys were refused, 1 + the one that has them): shown on its row.
static CLASH: (AtomicUsize, AtomicUsize) = (AtomicUsize::new(0), AtomicUsize::new(0));

fn wait_for(action: Option<usize>) {
    WAITING.store(action.map_or(0, |a| a + 1), Ordering::Relaxed);
    addons::set_capturing(action.is_some());
}

/// Opens the page on `tab` (an add-on's settings, or 0 and the other lists).
pub(super) fn show(d: &mut Dash, tab: usize) {
    wait_for(None);
    CHOOSING.store(0, Ordering::Relaxed);
    TAB.store(tab, Ordering::Relaxed);
    if d.settings_open {
        d.toggle_settings();
    }
    d.addons_open = true;
    d.overview.open = false;
    d.prefs = Default::default();
}

/// The tab of an add-on in the settings of the add-ons (what `show` takes).
pub(super) fn tab_of(id: &str) -> usize {
    let official = addons::OFFICIAL.iter().position(|o| o.id == id).map(|n| n + 1);
    official.or_else(|| addons::list().iter().position(|a| a.id == id).map(|n| n + OTHERS)).unwrap_or(UNOFFICIAL)
}

pub(super) fn waiting() -> bool {
    WAITING.load(Ordering::Relaxed) != 0
}

/// A key pressed while a shortcut is waited for. Esc: leave it as it was; Backspace: none.
pub(super) fn key(vk: u16) {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
    let Some(action) = WAITING.load(Ordering::Relaxed).checked_sub(1) else { return };
    let down = |k: i32| unsafe { GetKeyState(k) } < 0;
    // MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN.
    let mods = down(0x12) as u32 | (down(0x11) as u32) << 1 | (down(0x10) as u32) << 2 | ((down(0x5B) || down(0x5C)) as u32) << 3;
    match vk {
        0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5 => return,
        0x1B if mods == 0 => {}
        0x08 if mods == 0 => kept(addons::set_shortcut(action, 0)),
        _ if usable(mods, vk) => {
            let keys = mods << 16 | vk as u32;
            if let Some(other) = addons::shortcut_owner(keys, action) {
                CLASH.0.store(action + 1, Ordering::Relaxed);
                CLASH.1.store(other + 1, Ordering::Relaxed);
            } else {
                CLASH.0.store(0, Ordering::Relaxed);
                kept(addons::set_shortcut(action, keys));
            }
        }
        _ => return,
    }
    wait_for(None);
}

/// A plain letter would be gone from every other program: it needs Ctrl, Alt or Win with it.
fn usable(mods: u32, vk: u16) -> bool {
    mods & 0b1011 != 0 || matches!(vk, 0x70..=0x87 | 0xA6..=0xB7 | 0x13 | 0x91)
}

pub(super) fn keys_text(keys: u32) -> String {
    let (mods, vk) = (keys >> 16, keys & 0xFFFF);
    let mut parts: Vec<String> = [(2, "Ctrl"), (8, "Win"), (1, "Alt"), (4, "Shift")].into_iter().filter(|m| mods & m.0 != 0).map(|m| m.1.to_owned()).collect();
    parts.push(match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).unwrap_or('?').to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x60..=0x69 => format!("Num {}", vk - 0x60),
        0x20 => "Space".into(),
        0x25 => "\u{2190}".into(),
        0x26 => "\u{2191}".into(),
        0x27 => "\u{2192}".into(),
        0x28 => "\u{2193}".into(),
        _ => {
            use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyNameTextW, MAPVK_VK_TO_VSC, MapVirtualKeyW};
            let mut name = [0u16; 32];
            let n = unsafe { GetKeyNameTextW((MapVirtualKeyW(vk, MAPVK_VK_TO_VSC) << 16) as i32, &mut name) }.max(0) as usize;
            if n == 0 { format!("#{vk}") } else { String::from_utf16_lossy(&name[..n]) }
        }
    });
    parts.join(" + ")
}

pub(super) const OPEN: u32 = 992_000;
pub(super) const CLOSE: u32 = 992_001;
const FOLDER: u32 = 992_002;
const DOCS: u32 = 992_003;
const GET: u32 = 992_010;
const ISOLATE: u32 = 992_020;
const ISOLATE_END: u32 = 992_030;
const OLDER: u32 = 992_040;
const FROM_FILE: u32 = 992_060;
const UNINSTALL: u32 = 992_070;
const CHOOSE: u32 = 992_080;
const AUTO: u32 = 992_082;
const CHECK: u32 = 992_083;
const UPDATE: u32 = 992_090;
/// The tab with what "Check for updates" found.
const UPDATES: usize = 9;

/// What the last check found; `None` while it runs.
static FOUND: std::sync::Mutex<Option<Result<Vec<(&'static str, bool)>, String>>> = std::sync::Mutex::new(None);

fn found() -> std::sync::MutexGuard<'static, Option<Result<Vec<(&'static str, bool)>, String>>> {
    FOUND.lock().unwrap_or_else(|e| e.into_inner())
}

fn check(hwnd: HWND, update: Option<&'static str>) {
    *found() = None;
    let window = hwnd.0 as usize;
    std::thread::spawn(move || {
        let done = update.map_or(Ok(()), addons::update_one).and_then(|_| addons::check_updates());
        *found() = Some(done);
        unsafe {
            let _ = PostMessageW(Some(HWND(window as *mut _)), WM_DASH_REDRAW, WPARAM(0), LPARAM(0));
        }
    });
}

fn failed(hwnd: HWND, why: &str) {
    crate::applog::warn("add-ons", &format!("the user was told: {why}"));
    let text = windows::core::HSTRING::from(format!("{}\n\n{why}", tr("The add-on could not be installed.")));
    unsafe {
        MessageBoxW(Some(hwnd), &text, &windows::core::HSTRING::from(tr("Add-ons")), MB_ICONWARNING);
    }
}

fn chosen_file(hwnd: HWND) -> Option<std::path::PathBuf> {
    file_dialog(hwnd, "*.dll\0*.dll\0\0")
}

fn file_dialog(hwnd: HWND, filter: &str) -> Option<std::path::PathBuf> {
    use windows::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OPENFILENAMEW};
    let filter: Vec<u16> = filter.encode_utf16().collect();
    let mut file = [0u16; 1024];
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: windows::core::PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    unsafe { GetOpenFileNameW(&mut ofn) }.as_bool().then(|| {
        let n = file.iter().position(|&c| c == 0).unwrap_or(file.len());
        String::from_utf16_lossy(&file[..n]).into()
    })
}

/// The row of the open tab whose list is shown in the page's place; 0: none.
static CHOOSING: AtomicU32 = AtomicU32::new(0);

/// The list of a row: its title, what it offers and the id of what is set now.
fn list_of(id: &str, row: u32) -> Option<(String, Vec<addons::Pick>, String)> {
    let settings = addons::widget::manifest(id)?.settings;
    if row == CHOOSE {
        let set = settings.into_iter().find(|s| s.kind == "choose")?;
        return Some((tr(&set.name), offered(id), addons::store::text(id, &set.key)));
    }
    let set = settings.into_iter().nth(row.checked_sub(SETTING)? as usize)?;
    let now = addons::setting(id, &set.key, set.default);
    Some((tr(&set.name), values_of(&set)?, now.to_string()))
}

/// What a `cycle` or `wheel` setting can be set to.
fn values_of(set: &addons::widget::Setting) -> Option<Vec<addons::Pick>> {
    let pick = |v: u32, name| addons::Pick { id: v.to_string(), name, icon: None };
    match set.kind.as_str() {
        "cycle" => Some(set.values.iter().map(|&v| pick(v, set.shown(v))).collect()),
        "wheel" => Some((0..4).map(|v| pick(v, key_name(v))).collect()),
        _ => None,
    }
}

/// What the choose row offers: no choice first, then what the add-on has found.
fn offered(id: &str) -> Vec<addons::Pick> {
    let mut list = vec![addons::Pick { name: automatic(id), ..Default::default() }];
    list.extend(addons::choices(id));
    list
}

/// What "no choice" is called: the add-on says (`auto` of its `choose` setting).
fn automatic(id: &str) -> String {
    tr(&addons::widget::manifest(id).and_then(|m| m.settings.into_iter().find(|s| s.kind == "choose")).map(|s| s.auto).filter(|a| !a.is_empty()).unwrap_or_else(|| "Automatic".to_owned()))
}

fn chosen_name(id: &str) -> String {
    let now = addons::choice_setting(id).map(|s| addons::store::text(id, &s)).unwrap_or_default();
    if now.is_empty() {
        return automatic(id);
    }
    addons::choices(id).into_iter().find(|c| c.id == now).map_or(now, |c| c.name)
}

/// One line of a card: what it is, and what is at its right.
struct Row {
    glyph: char,
    title: String,
    control: Control,
    id: u32,
    /// The buttons for less and more.
    steps: Option<[u32; 2]>,
    disabled: bool,
}

impl Dash {
    /// `r` of the picture that scrolls in `area`, clickable where it shows.
    fn scrolled_hit(&mut self, area: RECT, r: RECT, id: u32) {
        let r = crate::gui::offset(r, area.left, area.top);
        let r = RECT { top: r.top.max(area.top), bottom: r.bottom.min(area.bottom), ..r };
        if r.bottom > r.top {
            self.hits.add(r, id);
        }
    }

    /// An empty picture for what scrolls in `area` and is `total` high.
    fn scrolled_part(&mut self, area: RECT, total: i32) -> Option<Buffer> {
        let size = (area.right - area.left, area.bottom - area.top);
        if size.0 <= 0 || size.1 <= 0 {
            return None;
        }
        self.prefs.max = (total - size.1).max(0);
        self.prefs.scroll = self.prefs.scroll.clamp(0, self.prefs.max);
        let mut out = self.prefs.buffer.take().filter(|v| v.size() == size).or_else(|| Buffer::new(size.0, size.1))?;
        out.clear(self.theme.panel);
        Some(out)
    }

    fn show_scrolled(&mut self, b: &mut Buffer, area: RECT, out: Buffer, total: i32) {
        let h = area.bottom - area.top;
        b.draw_part(&out, (0, 0), rect(area.left, area.top, area.right - area.left, h), 1.0);
        self.prefs.buffer = Some(out);
        if self.prefs.max > 0 {
            let thumb = (h * h / total.max(1)).max((30.0 * self.s) as i32);
            let at = self.prefs.scroll * (h - thumb) / self.prefs.max;
            b.rrect(area.right as f32 + 8.0 * self.s, (area.top + at) as f32, 4.0 * self.s, thumb as f32, 2.0 * self.s, self.theme.dim, 0.5);
        }
    }

    /// The settings of the add-on `id`: what its manifest lists, its shortcuts, what BatteryHub
    /// offers for every add-on (the taskbar program says those rows), its isolation and its log.
    fn draw_addon_page(&mut self, b: &mut Buffer, area: RECT, id: &str) {
        use preferences::Kind;
        let s = self.s;
        let px = |v: f32| (v * s).round() as i32;
        let t = self.theme;
        let line = DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
        let label = self.fonts.get(px(13.0), 600, Face::Text);
        let small = self.fonts.get(px(12.0), 400, Face::Text);
        let heading = self.fonts.get(px(12.0), 600, Face::Text);
        self.prefs.page = preferences::ADDONS;
        self.request_addon_rows();
        self.prefs.rows.clear();
        let mut area = area;
        let manifest = addons::widget::check(id);
        let fault = addons::journal::fault(id).or_else(|| manifest.as_ref().err().cloned());
        let manifest = manifest.unwrap_or_default();
        let row = |glyph: Option<char>, title: String, control: Control, id: u32| Row { glyph: glyph.unwrap_or(control.glyph()), title, control, id, steps: None, disabled: false };
        let mut groups: Vec<(String, Vec<Row>)> = Vec::new();
        let nested = !self.prefs.path.is_empty();
        if !nested {
            let settings = manifest.settings.iter().enumerate().take((BIND - SETTING) as usize).map(|(n, set)| {
                let at = if set.kind == "choose" { CHOOSE } else { SETTING + n as u32 };
                let control = match set.kind.as_str() {
                    "choose" => Control::Value(chosen_name(id)),
                    "toggle" => Control::Switch(addons::option(id, &set.key, set.default != 0)),
                    "cycle" => Control::Value(set.shown(addons::setting(id, &set.key, set.default))),
                    _ => Control::Value(key_name(addons::scroll_choice(id, &set.key, set.default))),
                };
                row(set.glyph, tr(&set.name), control, at)
            });
            groups.push((tr("Settings"), settings.collect()));
            let all = addons::actions();
            let shortcuts = all.iter().enumerate().filter(|a| a.1.addon == id).map(|(a, action)| {
                let keys = addons::shortcut(a);
                let asking = WAITING.load(Ordering::Relaxed) == a + 1;
                let text = if asking {
                    tr("Press the keys...  (Esc cancels, Backspace clears)")
                } else if CLASH.0.load(Ordering::Relaxed) == a + 1 {
                    tr("Already used by: {}").replace("{}", &tr(&all[CLASH.1.load(Ordering::Relaxed).saturating_sub(1).min(all.len() - 1)].name))
                } else if keys != 0 && addons::shortcut_taken(a) {
                    format!("{} \u{b7} {}", keys_text(keys), tr("taken by another program"))
                } else if keys == 0 {
                    tr("Set a shortcut")
                } else {
                    keys_text(keys)
                };
                row(None, tr(&action.name), Control::Keys(text, asking), BIND + a as u32)
            });
            groups.push((tr("Keyboard shortcuts"), shortcuts.collect()));
        }
        // The rows of the taskbar program: sections of rows, or one folder of them that was opened.
        let open = if nested { Some(self.prefs.path.clone()) } else { self.prefs.addon_at(id).map(|k| vec![k]) };
        let shown = open.as_ref().and_then(|open| self.prefs.item(open).cloned());
        if let (Some(open), Some(folder)) = (open, &shown) {
            let sections: Vec<(Option<usize>, String, &Vec<preferences::Item>)> = if folder.children.iter().any(|c| c.kind == Kind::Group) {
                folder.children.iter().enumerate().map(|(g, c)| (Some(g), c.title.clone(), &c.children)).collect()
            } else {
                vec![(None, String::new(), &folder.children)]
            };
            for (g, title, items) in sections {
                let mut rows = Vec::new();
                for (i, item) in items.iter().enumerate().filter(|(_, i)| i.kind != Kind::Preview) {
                    let at = self.prefs.row_id(open.iter().copied().chain(g).chain([i]).collect());
                    let steps = (item.kind == Kind::Step).then(|| [0, 1].map(|n| self.prefs.row_id(open.iter().copied().chain(g).chain([i, n]).collect())));
                    let r = Row { steps, disabled: item.disabled, ..row(item.glyph, item.title.clone(), Control::of(item), at) };
                    rows.push(r);
                }
                groups.push((title, rows));
            }
        }
        if !nested {
            let mut own = Vec::new();
            if let Some(n) = addons::OFFICIAL.iter().position(|o| o.id == id) {
                own.push(row(Some('\u{EA18}'), tr("Run it in isolation"), Control::Switch(addons::isolated(id)), ISOLATE + n as u32));
            }
            own.push(row(Some('\u{E8A5}'), tr("Log: what it did and why it stopped"), Control::Open, LOG));
            if !addons::OFFICIAL.iter().any(|o| o.id == id) {
                own.push(row(Some('\u{E774}'), tr("Translate the add-on: a file for each language"), Control::Open, TRANSLATE));
            }
            groups.push((tr("The add-on"), own));
        } else if let Some(folder) = &shown {
            let back = rect(area.left, area.top, px(34.0), px(34.0));
            b.rrect(back.left as f32, back.top as f32, 34.0 * s, 34.0 * s, 9.0 * s, if self.hover == Some(preferences::UP) { t.button_hover } else { t.button }, 1.0);
            b.text("\u{E72B}", self.fonts.get(px(14.0), 400, Face::Icons), t.text, back, DT_CENTER | line);
            self.hits.add(back, preferences::UP);
            b.text(&folder.title, label, t.text, rect(back.right + px(12.0), area.top, area.right - back.right, px(34.0)), DT_LEFT | line);
            area.top += px(46.0);
        }
        groups.retain(|g| !g.1.is_empty());

        // Two columns, each card in the shorter one.
        let gap = px(14.0);
        let width = area.right - area.left;
        let cols = if width > px(560.0) { 2 } else { 1 };
        let cw = (width - (cols - 1) * gap) / cols;
        let banner = if fault.is_some() && !nested { px(56.0) } else { 0 };
        let Some(mut measure) = Buffer::new(1, 1) else { return };
        let fits: Vec<Vec<preferences::Fit>> = groups.iter().map(|g| g.1.iter().map(|r| self.fit_row(&mut measure, cw, &r.title, &r.control, px(46.0))).collect()).collect();
        // What it is, on top of its settings.
        let about = addons::about(id);
        let hero = if about.is_some() && !nested { px(74.0) } else { 0 };
        let mut tops = vec![banner + hero; cols as usize];
        let places: Vec<(i32, i32)> = groups
            .iter()
            .zip(&fits)
            .map(|((title, _), fits)| {
                let col = (0..cols as usize).min_by_key(|&c| tops[c]).unwrap_or(0);
                let at = (col as i32 * (cw + gap), tops[col]);
                tops[col] += if title.is_empty() { 0 } else { px(26.0) } + fits.iter().map(|f| f.h).sum::<i32>() + px(18.0);
                at
            })
            .collect();
        let mut notes: Vec<String> = Vec::new();
        if !nested {
            if manifest.offers("network") {
                notes.push(tr("This add-on uses the internet."));
            }
            if !manifest.note.is_empty() {
                notes.push(tr(&manifest.note));
            }
            if !manifest.actions.is_empty() {
                notes.push(tr("A shortcut needs Ctrl, Alt or Win together with another key. F1 to F24 also work alone."));
                notes.push(tr("Examples: Ctrl + Alt + P,  Ctrl + Shift + M,  Alt + F8,  F9"));
            }
            if self.prefs.unanswered() {
                notes.push(tr("More settings appear here while BatteryHub's taskbar widget is running."));
            }
        }
        let notes_at = tops.into_iter().max().unwrap_or(0);
        let total = notes_at + px(20.0) * notes.len() as i32;
        let Some(mut out) = self.scrolled_part(area, total) else { return };
        let up = self.prefs.scroll;
        if let Some(f) = fault.filter(|_| banner > 0) {
            out.card(0.0, -up as f32, width as f32, 46.0 * s, 12.0 * s, crate::gui::mix(t.panel, t.red, 0.12), t.red);
            out.text(&f.text(), small, t.text, rect(px(16.0), px(7.0) - up, width - px(32.0), px(34.0)), DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS);
        }
        if let Some((glyph, name, what)) = about.filter(|_| hero > 0) {
            let top = banner - up;
            out.card(0.0, top as f32, width as f32, 60.0 * s, 14.0 * s, crate::gui::mix(t.card, t.hot, 0.08), t.stroke);
            out.rrect(12.0 * s, (top + px(10.0)) as f32, 40.0 * s, 40.0 * s, 11.0 * s, t.hot, 1.0);
            out.text(&glyph, self.fonts.get(px(20.0), 400, Face::Icons), t.on_accent, rect(px(12.0), top + px(10.0), px(40.0), px(40.0)), DT_CENTER | line);
            out.text(&name, self.fonts.get(px(17.0), 600, Face::Text), t.text, rect(px(66.0), top + px(8.0), width - px(82.0), px(24.0)), DT_LEFT | line);
            out.text(&what, small, t.dim, rect(px(66.0), top + px(31.0), width - px(82.0), px(20.0)), DT_LEFT | line);
        }
        for (g, ((title, rows), (x, y))) in groups.iter().zip(places).enumerate() {
            let mut y = y - up;
            if !title.is_empty() {
                out.text(title, heading, t.dim, rect(x + px(4.0), y, cw, px(20.0)), DT_LEFT | line);
                y += px(26.0);
            }
            out.card(x as f32, y as f32, cw as f32, fits[g].iter().map(|f| f.h).sum::<i32>() as f32, 12.0 * s, t.card, t.stroke);
            for (n, (r, fit)) in rows.iter().zip(&fits[g]).enumerate() {
                if n != 0 {
                    out.fill(x + px(52.0), y, cw - px(68.0), 1, t.stroke);
                }
                let place = rect(x, y, cw, fit.h);
                y += fit.h;
                let usable = !r.disabled && !(r.id < OPEN && self.prefs.waits());
                let hover = usable && (self.hover == Some(r.id) || r.steps.is_some_and(|s| s.iter().any(|&id| self.hover == Some(id))));
                let buttons = self.draw_row(&mut out, place, fit, (r.glyph, preferences::hue(g)), &r.title, &r.control, r.disabled, hover);
                if usable && !matches!(r.control, Control::Words) && buttons.is_none() {
                    self.scrolled_hit(area, place, r.id);
                }
                if usable {
                    buttons.into_iter().flatten().zip(r.steps.into_iter().flatten()).for_each(|(b, id)| self.scrolled_hit(area, b, id));
                }
            }
        }
        for (n, note) in notes.iter().enumerate() {
            out.text(note, small, t.dim, rect(px(6.0), notes_at - up + n as i32 * px(20.0), width - px(12.0), px(20.0)), DT_LEFT | line);
        }
        self.show_scrolled(b, area, out, total);
    }

    /// The tabs under the "Add-ons" title: the two lists, then every add-on that is on, in one
    /// row. With more than fit, the arrows at its ends go through them.
    fn draw_tabs(&mut self, b: &mut Buffer, area: RECT, open: usize) {
        let s = self.s;
        let px = |v: f32| (v * s).round() as i32;
        let t = self.theme;
        let line = DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
        let label = self.fonts.get(px(14.0), 600, Face::Text);
        let h = px(32.0);
        let mut all: Vec<(usize, String, i32)> = Vec::new();
        for (n, text) in tabs() {
            let w = (b.measure(&text, label).cx + px(32.0)).min(px(220.0));
            all.push((n, text, w));
        }
        let widths: Vec<i32> = all.iter().map(|a| a.2).collect();
        let (gap, arrow) = (px(6.0), px(30.0));
        let full = area.right - area.left;
        let over = widths.iter().map(|w| w + gap).sum::<i32>() - gap > full;
        let room = if over { full - 2 * (arrow + gap) } else { full };
        // Another tab was opened: the row goes to where it can be seen.
        if SEEN_TAB.swap(open, Ordering::Relaxed) != open
            && let Some(at) = all.iter().position(|a| a.0 == open)
        {
            FIRST_TAB.store(first_tab(&widths, gap, room, FIRST_TAB.load(Ordering::Relaxed), at), Ordering::Relaxed);
        }
        // Not further than where the last tab fits: no empty space after it.
        let last = first_tab(&widths, gap, room, 0, all.len().saturating_sub(1));
        let first = FIRST_TAB.load(Ordering::Relaxed).min(last);
        FIRST_TAB.store(first, Ordering::Relaxed);
        let mut x = area.left;
        if over {
            let icons = self.fonts.get(px(12.0), 400, Face::Icons);
            for (id, at, glyph, on) in [(TAB_LEFT, area.left, "\u{E76B}", first > 0), (TAB_RIGHT, area.right - arrow, "\u{E76C}", first < last)] {
                b.rrect(at as f32, area.top as f32, arrow as f32, h as f32, 9.0 * s, if on && self.hover == Some(id) { t.button_hover } else { t.button }, if on { 1.0 } else { 0.5 });
                b.text(glyph, icons, if on { t.text } else { t.faint }, rect(at, area.top, arrow, h), line);
                if on {
                    self.hits.add(rect(at, area.top, arrow, h), id);
                }
            }
            x += arrow + gap;
        }
        let end = x + room;
        for (n, text, kw) in all.iter().skip(first) {
            if x + kw > end {
                break;
            }
            let id = TABS + *n as u32;
            let selected = *n == open;
            if selected || self.hover == Some(id) {
                b.rrect(x as f32, area.top as f32, *kw as f32, h as f32, 9.0 * s, if selected { t.button_hover } else { t.button }, 1.0);
            }
            if selected {
                b.rrect((x + px(12.0)) as f32, (area.top + px(29.0)) as f32, (kw - px(24.0)) as f32, 3.0 * s, 1.5 * s, t.accent, 1.0);
            }
            b.text(text, label, if selected { t.text } else { t.dim }, rect(x + px(6.0), area.top, kw - px(12.0), h), line);
            self.hits.add(rect(x, area.top, *kw, h), id);
            x += kw + gap;
        }
    }
}

/// The first tab drawn so that the one at `at` shows too, moving as little as it can from `first`.
fn first_tab(widths: &[i32], gap: i32, room: i32, first: usize, at: usize) -> usize {
    let mut first = first.min(at);
    while first < at && widths[first..=at].iter().map(|w| w + gap).sum::<i32>() - gap > room {
        first += 1;
    }
    first
}

/// The tabs there are now: (what `TAB` holds for it, its name).
fn tabs() -> Vec<(usize, String)> {
    let mut all = vec![(0, tr("Official")), (UNOFFICIAL, tr("Unofficial"))];
    all.extend(addons::OFFICIAL.iter().enumerate().filter(|(_, o)| addons::installed(o.id) && addons::is_on(o.id)).filter_map(|(n, o)| Some((n + 1, addons::about(o.id)?.1))));
    all.extend(addons::list().into_iter().take(MOST).enumerate().filter(|(_, a)| addons::is_on(&a.id)).map(|(n, a)| (OTHERS + n, tr(&a.name))));
    all
}

/// The add-on whose settings the tab `tab` is.
fn addon_of(tab: usize) -> Option<String> {
    let id = match tab {
        OTHERS.. => addons::list().into_iter().nth(tab - OTHERS)?.id,
        _ => addons::OFFICIAL.get(tab.checked_sub(1)?).filter(|o| addons::installed(o.id))?.id.to_owned(),
    };
    addons::is_on(&id).then_some(id)
}

/// The add-on whose settings are open.
fn open_id() -> Option<String> {
    addon_of(TAB.load(Ordering::Relaxed))
}

/// The open tab: 0 the list, 1 + n the settings of OFFICIAL[n], OTHERS + n of `addons::list()[n]`.
static TAB: AtomicUsize = AtomicUsize::new(0);
/// The first tab in the row, and the tab that was open when it was last drawn.
static FIRST_TAB: AtomicUsize = AtomicUsize::new(0);
static SEEN_TAB: AtomicUsize = AtomicUsize::new(0);
/// The tab with the add-ons that are not BatteryHub's.
const UNOFFICIAL: usize = 8;
const OTHERS: usize = 100;
const MOST: usize = 150;
/// The add-on's own settings, by their place in its manifest.
const SETTING: u32 = 993_000;
const BIND: u32 = 993_100;
const PICK: u32 = 993_500;
const TABS: u32 = 994_000;
const TAB_LEFT: u32 = 994_300;
const TAB_RIGHT: u32 = 994_301;
const LOG: u32 = 994_302;
const TRANSLATE: u32 = 994_303;
const END: u32 = 995_000;
// A click on a tab went to the choices once: the ranges must not overlap.
const _: () = assert!(BIND < PICK && PICK < TABS && TABS < TAB_LEFT && TAB_LEFT < TAB_RIGHT && TAB_RIGHT < LOG && LOG < TRANSLATE && TRANSLATE < END);
const PASTE: u32 = 992_321;
const ADD_LINK: u32 = 992_322;
const ADD_FILE: u32 = 992_323;
const U_GET: u32 = 992_330;
const U_TRASH: u32 = 992_365;
/// The link waiting in the field to be added.
static LINK: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

fn link() -> std::sync::MutexGuard<'static, String> {
    LINK.lock().unwrap_or_else(|e| e.into_inner())
}

fn clipboard_text() -> String {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    unsafe {
        if OpenClipboard(None).is_err() {
            return String::new();
        }
        let mut out = String::new();
        if let Ok(h) = GetClipboardData(13) {
            let mem = HGLOBAL(h.0);
            let p = GlobalLock(mem) as *const u16;
            if !p.is_null() {
                let text = std::slice::from_raw_parts(p, GlobalSize(mem) / 2);
                out = String::from_utf16_lossy(&text[..text.iter().position(|&c| c == 0).unwrap_or(text.len())]);
                let _ = GlobalUnlock(mem);
            }
        }
        let _ = CloseClipboard();
        out.trim().chars().take(300).collect()
    }
}

fn unofficial_warning() -> &'static str {
    n_("This add-on is not from BatteryHub, and nobody from BatteryHub has anything to do with it. It was not tested by the creators of BatteryHub and may contain malicious software. It is a program that will run on your PC with your rights and it could be harmful.\n\nInstall it only if you know its author or have read its source. If you are not sure, choose No.\n\nInstall it?")
}

fn chosen_manifest(hwnd: HWND) -> Option<std::path::PathBuf> {
    file_dialog(hwnd, "addon.json\0*.json\0\0")
}
fn key_name(choice: u32) -> String {
    match choice {
        1 => "Ctrl".to_owned(),
        2 => "Shift".to_owned(),
        3 => "Alt".to_owned(),
        _ => tr("Off"),
    }
}
const SWITCH: u32 = 992_100;
const REMOVE: u32 = 992_200;

pub(super) fn owns(id: u32) -> bool {
    (OPEN..END).contains(&id)
}

/// A change the add-on could not take: it is not running.
fn kept(taken: bool) {
    if !taken {
        let text = windows::core::HSTRING::from(tr("Switch the add-on on to change its settings: it keeps them itself."));
        let title = windows::core::HSTRING::from(tr("Add-ons"));
        unsafe { MessageBoxW(None, &text, &title, windows::Win32::UI::WindowsAndMessaging::MB_OK | windows::Win32::UI::WindowsAndMessaging::MB_ICONINFORMATION) };
    }
}

/// The add-on was switched on a moment ago: it may take a second before it reads what it is sent.
fn set_when_running(id: &str, key: &str, value: u32) -> bool {
    (0..15).any(|i| {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        addons::set_setting(id, key, value)
    })
}

/// What the add-on asks when it is added (its manifest's `asks`): each is a switch of its settings,
/// off until the user says yes here or turns it on there.
fn ask_what_it_may(hwnd: HWND, id: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{IDYES as YES, MB_DEFBUTTON2, MB_ICONQUESTION};
    addons::widget::forget(id);
    for (key, name, about) in addons::widget::manifest(id).map(|m| m.asks).unwrap_or_default() {
        let text = windows::core::HSTRING::from(format!("{}\n\n{}\n\n{}", tr(&name), tr(&about), tr("You can change this later in the add-on's settings.")));
        let title = windows::core::HSTRING::from(tr("Add-ons"));
        // Asked once: what the user chose before stays.
        if addons::store::get(id, &key).is_some() {
            continue;
        }
        let yes = unsafe { MessageBoxW(Some(hwnd), &text, &title, MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) } == YES;
        set_when_running(id, &key, yes as u32);
    }
}

fn confirmed(hwnd: HWND, name: &str, question: &str) -> bool {
    let text = windows::core::HSTRING::from(format!("{name}\n\n{}", tr(question)));
    let title = windows::core::HSTRING::from(tr("Add-ons"));
    unsafe { MessageBoxW(Some(hwnd), &text, &title, MB_YESNO | MB_ICONWARNING) == IDYES }
}

fn older_warning() -> &'static str {
    n_("This is an older version of the add-on. What was fixed since then is missing in it, and it may not work well with this BatteryHub. It is not updated by itself.\n\nInstall it anyway?")
}

/// Installs the file the user chose, when it is an official one.
fn put_file(hwnd: HWND, o: &addons::Official, path: &std::path::Path) {
    match std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| addons::verify_file(o.id, &b).map(|older| (b, older))) {
        Ok((bytes, older)) => put(hwnd, o, &bytes, older),
        Err(e) => failed(hwnd, &e),
    }
}

/// Installs the add-on; `older`: the version, when it is not this BatteryHub's (asked first).
fn put(hwnd: HWND, o: &addons::Official, bytes: &[u8], older: Option<&str>) {
    if older.is_some_and(|v| !confirmed(hwnd, &format!("{} ({v})", tr(o.name)), older_warning())) {
        return;
    }
    match addons::install(o.id, bytes) {
        Ok(()) => {
            if older.is_some() {
                addons::hold(o.id);
            }
            ask_what_it_may(hwnd, o.id);
        }
        Err(e) => failed(hwnd, &e),
    }
}

/// The versions in a menu at the mouse.
fn chosen_version(hwnd: HWND, list: &[(&'static str, &'static str)]) -> Option<(&'static str, &'static str)> {
    use windows::Win32::UI::WindowsAndMessaging::{AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, MF_STRING, TPM_RETURNCMD, TrackPopupMenu};
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (n, (version, _)) in list.iter().enumerate() {
            let _ = AppendMenuW(menu, MF_STRING, n + 1, &windows::core::HSTRING::from(*version));
        }
        let mut at = windows::Win32::Foundation::POINT::default();
        let _ = GetCursorPos(&mut at);
        let n = TrackPopupMenu(menu, TPM_RETURNCMD, at.x, at.y, None, hwnd, None).0 as usize;
        let _ = DestroyMenu(menu);
        list.get(n.checked_sub(1)?).copied()
    }
}

/// A click on the page. Not under the dashboard's lock: a question box runs messages of its own.
pub(super) fn click(hwnd: HWND, id: u32) {
    let choosing = CHOOSING.swap(0, Ordering::Relaxed);
    // The same row again (the list's back arrow) closes its list.
    let choose = |row: u32| CHOOSING.store(if choosing == row { 0 } else { row }, Ordering::Relaxed);
    match id {
        i if (PICK..TABS).contains(&i) => {
            if let Some(id) = open_id()
                && let Some(addons::Pick { id: value, .. }) = list_of(&id, choosing).and_then(|l| l.1.into_iter().nth((i - PICK) as usize))
            {
                if choosing == CHOOSE {
                    if let Some(setting) = addons::choice_setting(&id) {
                        kept(addons::store::set(&id, &setting, &value));
                    }
                } else if let Some(set) = addons::widget::manifest(&id).and_then(|m| m.settings.into_iter().nth((choosing - SETTING) as usize))
                    && let Ok(v) = value.parse()
                {
                    kept(addons::set_setting(&id, &set.key, v));
                    // What it changed can change where its widgets stand.
                    with(|d| d.prefs.ask_again());
                }
            }
        }
        TAB_LEFT => FIRST_TAB.store(FIRST_TAB.load(Ordering::Relaxed).saturating_sub(1), Ordering::Relaxed),
        TAB_RIGHT => FIRST_TAB.store(FIRST_TAB.load(Ordering::Relaxed) + 1, Ordering::Relaxed),
        LOG => {
            if let Some(id) = open_id() {
                addons::journal::tidy();
                let file = addons::journal::file(&id);
                if !file.is_file() {
                    addons::journal::line(&id, "nothing has happened yet");
                }
                addons::open("notepad.exe", &file);
            }
        }
        TRANSLATE => {
            if let Some(id) = open_id() {
                match addons::unofficial::make_translations(&id) {
                    Ok(folder) => addons::open("explorer.exe", &folder),
                    Err(e) => crate::applog::error("add-ons", &format!("{id}: the translation files could not be made: {e}")),
                }
            }
        }
        PASTE => *link() = clipboard_text(),
        ADD_LINK => {
            if link().is_empty() {
                *link() = clipboard_text();
            }
            let address = link().clone();
            match addons::unofficial::add_link(&address) {
                Ok(_) => link().clear(),
                Err(e) => failed(hwnd, &format!("{}\n\n{e}", tr("Copy the link to the add-on's source on GitHub, for example https://github.com/name/repository"))),
            }
        }
        ADD_FILE => {
            if let Some(path) = chosen_manifest(hwnd)
                && confirmed(hwnd, &path.display().to_string(), unofficial_warning())
                && let Err(e) = addons::unofficial::add_file(&path)
            {
                failed(hwnd, &e);
            }
        }
        i if (U_GET..U_TRASH).contains(&i) => {
            if let Some(e) = addons::unofficial::entries().get((i - U_GET) as usize) {
                if !e.installed {
                    // Asked before every install.
                    let from = e.link.clone().unwrap_or_default();
                    if confirmed(hwnd, &format!("{}\n{from}", e.name), unofficial_warning())
                        && let Err(why) = addons::unofficial::install(&e.id)
                    {
                        failed(hwnd, &why);
                    }
                } else if confirmed(hwnd, &e.name, remove_question()) {
                    addons::unofficial::uninstall(&e.id);
                }
            }
        }
        i if (U_TRASH..U_TRASH + 35).contains(&i) => {
            if let Some(e) = addons::unofficial::entries().get((i - U_TRASH) as usize)
                && !e.installed
                && confirmed(hwnd, &e.name, if e.link.is_some() { n_("Remove the link to this add-on from BatteryHub?") } else { n_("Delete this add-on's files completely?") })
                && let Err(why) = addons::unofficial::forget(&e.id)
            {
                failed(hwnd, &why);
            }
        }
        i if (SETTING..BIND).contains(&i) => {
            if let Some(id) = open_id()
                && let Some(set) = addons::widget::manifest(&id).and_then(|m| m.settings.into_iter().nth((i - SETTING) as usize))
            {
                match set.kind.as_str() {
                    "toggle" => kept(addons::set_option(&id, &set.key, !addons::option(&id, &set.key, set.default != 0))),
                    "cycle" | "wheel" => choose(i),
                    _ => {}
                }
                // What it changed can change where its widgets stand.
                with(|d| d.prefs.ask_again());
            }
        }
        OPEN | CLOSE => {
            wait_for(None);
            TAB.store(0, Ordering::Relaxed);
            with(|d| {
                d.addons_open = id == OPEN;
                d.overview.open = false;
                d.prefs = Default::default();
            });
        }
        FOLDER => {
            let _ = std::fs::create_dir_all(addons::dir());
            addons::open("explorer.exe", &addons::dir());
        }
        DOCS => {
            addons::open("explorer.exe", std::path::Path::new(&addons::guide()));
        }
        i if (BIND..PICK).contains(&i) => {
            CLASH.0.store(0, Ordering::Relaxed);
            wait_for(Some((i - BIND) as usize))
        }
        i if (TABS..TAB_LEFT).contains(&i) => {
            // The tab that is open stays as it is (it did not need loading again).
            if TAB.load(Ordering::Relaxed) != (i - TABS) as usize {
                with(|d| show(d, (i - TABS) as usize));
            }
        }
        CHOOSE => choose(CHOOSE),
        AUTO => addons::set_auto_update(!addons::auto_update()),
        CHECK => {
            wait_for(None);
            TAB.store(UPDATES, Ordering::Relaxed);
            with(|d| d.prefs = Default::default());
            check(hwnd, None);
        }
        i if (UPDATE..UPDATE + addons::OFFICIAL.len() as u32).contains(&i) => check(hwnd, Some(addons::OFFICIAL[(i - UPDATE) as usize].id)),
        i if (FROM_FILE..FROM_FILE + addons::OFFICIAL.len() as u32).contains(&i) => {
            let o = &addons::OFFICIAL[(i - FROM_FILE) as usize];
            if let Some(path) = chosen_file(hwnd) {
                put_file(hwnd, o, &path);
            }
        }
        i if (OLDER..OLDER + addons::OFFICIAL.len() as u32).contains(&i) => {
            let o = &addons::OFFICIAL[(i - OLDER) as usize];
            if let Some(chosen) = chosen_version(hwnd, &addons::older(o.id)) {
                match addons::download_older(o.id, chosen) {
                    Ok(bytes) => put(hwnd, o, &bytes, Some(chosen.0)),
                    Err(e) => failed(hwnd, &e),
                }
            }
        }
        i if (UNINSTALL..UNINSTALL + addons::OFFICIAL.len() as u32).contains(&i) => {
            let o = &addons::OFFICIAL[(i - UNINSTALL) as usize];
            if confirmed(hwnd, &tr(o.name), n_("Uninstall this add-on?")) {
                let _ = addons::remove(o.id);
            }
        }
        i if (GET..ISOLATE).contains(&i) => {
            if let Some(o) = addons::OFFICIAL.get((i - GET) as usize) {
                if addons::installed(o.id) {
                    addons::set_on(o.id, !addons::is_on(o.id));
                } else {
                    // shortcut: the window waits for the download (a few hundred kB); a thread if the files grow.
                    match addons::download(o.id) {
                        Ok(bytes) => put(hwnd, o, &bytes, None),
                        // Not published (a test build) or offline: the file the user has will do.
                        Err(e) => {
                            failed(hwnd, &e);
                            if let Some(path) = chosen_file(hwnd) {
                                put_file(hwnd, o, &path);
                            }
                        }
                    }
                }
            }
        }
        i if (ISOLATE..ISOLATE_END).contains(&i) => {
            if let Some(o) = addons::OFFICIAL.get((i - ISOLATE) as usize) {
                let on = !addons::isolated(o.id);
                if !on || confirmed(hwnd, &tr(o.name), isolation_warning()) {
                    addons::set_isolated(o.id, on);
                }
            }
        }
        i if (SWITCH..REMOVE).contains(&i) => {
            if let Some(e) = addons::unofficial::entries().get((i - SWITCH) as usize) {
                let on = !addons::is_on(&e.id);
                if !on || confirmed(hwnd, &e.name, batteryhub_warning()) {
                    if on {
                        // What is accepted is what is there now.
                        addons::unofficial::pin(&e.id);
                    }
                    addons::set_on(&e.id, on);
                    if on {
                        ask_what_it_may(hwnd, &e.id);
                    }
                }
            }
        }
        _ => {}
    }
    with(|d| {
        d.hits.clear();
        d.hover = None;
        d.invalidate();
    });
}

fn isolation_warning() -> &'static str {
    n_("In isolation the add-on runs as a second program next to BatteryHub: it takes more memory and reacts more slowly. It is for finding problems; it is better not to use it day to day.\n\nRun it in isolation?")
}

fn batteryhub_warning() -> &'static str {
    n_("This add-on is a program and will run on your PC with your rights. Switch it on only if you trust where it came from.")
}

fn remove_question() -> &'static str {
    n_("Uninstall this add-on? Its folder goes to the Recycle Bin.")
}

impl Dash {
    pub(super) fn draw_addons(&mut self, b: &mut Buffer, w: i32, h: i32) {
        let s = self.s;
        let px = |v: f32| (v * s).round() as i32;
        let t = self.theme;
        let line = DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
        let gap = px(18.0);
        let area = RECT { left: gap, top: px(Shell::DEVICES_TOP), right: w - gap, bottom: h - gap };
        b.card(area.left as f32, area.top as f32, (area.right - area.left) as f32, (area.bottom - area.top) as f32, PANEL_RADIUS * s, t.panel, t.stroke);
        let small = self.fonts.get(px(12.0), 400, Face::Text);
        let label = self.fonts.get(px(13.0), 600, Face::Text);
        let title = self.fonts.get(px(18.0), 600, Face::Text);
        let icon = self.fonts.get(px(18.0), 400, Face::Icons);
        let inner = RECT { left: area.left + px(22.0), top: area.top + px(18.0), right: area.right - px(22.0), bottom: area.bottom - px(18.0) };
        b.text(&tr("Add-ons"), title, t.text, RECT { bottom: inner.top + px(28.0), ..inner }, DT_LEFT | line);

        let mut x = inner.right;
        for (id, text) in [(DOCS, n_("How to make one")), (FOLDER, n_("Open add-ons folder"))] {
            let text = tr(text);
            let bw = b.measure(&text, label).cx + px(28.0);
            let r = rect(x - bw, inner.top - px(2.0), bw, px(32.0));
            b.rrect(r.left as f32, r.top as f32, bw as f32, 32.0 * s, 9.0 * s, if self.hover == Some(id) { t.button_hover } else { t.button }, 1.0);
            b.text(&text, label, t.text, r, DT_CENTER | line);
            self.hits.add(r, id);
            x = r.left - px(8.0);
        }

        let mut y = inner.top + px(48.0);
        let bw = px(130.0);
        let row = px(54.0);
        let mut tab = TAB.load(Ordering::Relaxed);
        let of = addon_of(tab);
        if tab != UPDATES && tab != UNOFFICIAL && of.is_none() {
            tab = 0;
        }
        self.draw_tabs(b, RECT { top: y, ..inner }, tab);
        y += px(46.0);
        if tab == UNOFFICIAL {
            let kb = |b: &mut Buffer, d: &mut Self, right: i32, text: &str, id: u32, strong: bool, y: i32, h: i32, part: Option<RECT>| {
                let kw = b.measure(text, label).cx + px(28.0);
                let br = rect(right - kw, y + (h - px(32.0)) / 2, kw, px(32.0));
                let hover = d.hover == Some(id);
                b.rrect(br.left as f32, br.top as f32, kw as f32, 32.0 * s, 9.0 * s, if strong { t.accent } else if hover { t.button_hover } else { t.button }, if strong && hover { 0.85 } else { 1.0 });
                b.text(text, label, if strong { t.bg } else { t.text }, br, DT_CENTER | line);
                match part {
                    Some(area) => d.scrolled_hit(area, br, id),
                    None => d.hits.add(br, id),
                }
                br.left - px(8.0)
            };
            let h = px(40.0);
            let mut right = kb(b, self, inner.right, &tr("From a file..."), ADD_FILE, false, y, h, None);
            right = kb(b, self, right, &tr("Add link"), ADD_LINK, true, y, h, None);
            right = kb(b, self, right, &tr("Paste"), PASTE, false, y, h, None);
            let field = rect(inner.left, y + px(4.0), right - inner.left, px(32.0));
            b.card(field.left as f32, field.top as f32, (field.right - field.left) as f32, 32.0 * s, 9.0 * s, crate::gui::mix(t.panel, t.text, 0.04), t.stroke);
            let typed = link().clone();
            let (shown, color) = if typed.is_empty() { (tr("Link to the add-on on GitHub"), t.dim) } else { (typed, t.text) };
            b.text(&shown, small, color, rect(field.left + px(12.0), field.top, field.right - field.left - px(20.0), px(32.0)), DT_LEFT | line);
            self.hits.add(field, PASTE);
            y += h + px(10.0);
            // How they work, and how one becomes official.
            b.text(&tr("Every unofficial add-on was not tested by the creators of BatteryHub and may contain malicious software. It talks to BatteryHub through a pipe: it is a program of its own. Only the official add-ons are loaded straight into BatteryHub's process, to use less of your PC. If you would like your add-on to become an official one, ask for it on Discord."), small, t.dim, rect(inner.left + px(6.0), y, inner.right - inner.left - px(12.0), px(48.0)), DT_LEFT | DT_WORDBREAK);
            y += px(58.0);
            let entries = addons::unofficial::entries();
            if entries.is_empty() {
                b.text(&tr("No unofficial add-ons yet. \"How to make one\" says how they are built."), small, t.dim, rect(inner.left + px(6.0), y, inner.right - inner.left, px(24.0)), DT_LEFT | line);
            }
            // shortcut: 35 add-ons, as many as their buttons have numbers; more when somebody has them.
            let count = entries.len().min(35) as i32;
            let list = RECT { top: y, ..inner };
            let total = count * (row + px(6.0));
            let Some(mut out) = self.scrolled_part(list, total) else { return };
            let mut y = -self.prefs.scroll;
            for (i, e) in entries.iter().enumerate().take(35) {
                let r = rect(0, y, list.right - list.left, row);
                out.card(r.left as f32, r.top as f32, (r.right - r.left) as f32, row as f32, 12.0 * s, crate::gui::mix(t.panel, t.text, 0.025), t.stroke);
                out.text(&e.glyph, icon, t.accent, rect(r.left + px(12.0), y, px(30.0), row), DT_CENTER | line);
                let tx = r.left + px(54.0);
                let free = if e.installed {
                    let on = addons::is_on(&e.id);
                    let sr = rect(r.right - px(54.0), y + (row - px(22.0)) / 2, px(38.0), px(22.0));
                    out.rrect(sr.left as f32, sr.top as f32, 38.0 * s, 22.0 * s, 11.0 * s, if on { t.accent } else { t.button_hover }, 1.0);
                    let knob = 16.0 * s;
                    out.rrect(sr.left as f32 + if on { 19.0 * s } else { 3.0 * s }, sr.top as f32 + 3.0 * s, knob, knob, knob / 2.0, if on { t.bg } else { t.dim }, 1.0);
                    self.scrolled_hit(list, sr, SWITCH + i as u32);
                    kb(&mut out, self, sr.left - px(14.0), &tr("Uninstall"), U_GET + i as u32, false, y, row, Some(list))
                } else {
                    let id = U_TRASH + i as u32;
                    let tr_ = rect(r.right - px(48.0), y + (row - px(32.0)) / 2, px(32.0), px(32.0));
                    out.rrect(tr_.left as f32, tr_.top as f32, 32.0 * s, 32.0 * s, 9.0 * s, if self.hover == Some(id) { t.button_hover } else { t.button }, 1.0);
                    out.text("\u{E74D}", self.fonts.get(px(15.0), 400, Face::Icons), t.dim, tr_, DT_CENTER | line);
                    self.scrolled_hit(list, tr_, id);
                    kb(&mut out, self, tr_.left - px(8.0), &tr("Install"), U_GET + i as u32, true, y, row, Some(list))
                };
                out.text(&tr(&e.name), label, t.text, rect(tx, y + px(7.0), free - tx, px(20.0)), DT_LEFT | line);
                let fault = addons::journal::fault(&e.id).filter(|_| e.installed);
                out.text(&fault.as_ref().map_or_else(|| tr(&e.description), |f| f.text()), small, if fault.is_some() { t.red } else { t.dim }, rect(tx, y + px(27.0), free - tx, px(20.0)), DT_LEFT | line);
                y += row + px(6.0);
            }
            if count > 0 {
                self.show_scrolled(b, list, out, total);
            }
            return;
        }
        if tab == UPDATES {
            let what = found().clone();
            match what {
                None => b.text(&tr("Checking for updates..."), label, t.dim, rect(inner.left + px(4.0), y, inner.right - inner.left, px(30.0)), DT_LEFT | line),
                Some(Err(e)) => {
                    b.text(&tr("Could not check for updates."), label, t.text, rect(inner.left + px(4.0), y, inner.right - inner.left, px(30.0)), DT_LEFT | line);
                    b.text(&e, small, t.dim, rect(inner.left + px(4.0), y + px(28.0), inner.right - inner.left, px(24.0)), DT_LEFT | line);
                }
                Some(Ok(all)) => {
                    for (id, newer) in all {
                        let Some(n) = addons::OFFICIAL.iter().position(|o| o.id == id) else { continue };
                        let o = &addons::OFFICIAL[n];
                        let r = rect(inner.left, y, inner.right - inner.left, row);
                        b.card(r.left as f32, r.top as f32, (r.right - r.left) as f32, row as f32, 12.0 * s, crate::gui::mix(t.panel, t.text, 0.025), t.stroke);
                        b.text(o.glyph, icon, t.accent, rect(r.left + px(12.0), y, px(30.0), row), DT_CENTER | line);
                        let tx = r.left + px(54.0);
                        b.text(&tr(o.name), label, t.text, rect(tx, y + px(7.0), px(400.0), px(20.0)), DT_LEFT | line);
                        b.text(&tr(if newer { n_("A new version is available") } else { n_("Up to date") }), small, if newer { t.accent } else { t.dim }, rect(tx, y + px(27.0), px(400.0), px(20.0)), DT_LEFT | line);
                        if newer {
                            let br = rect(r.right - px(16.0) - bw, y + (row - px(32.0)) / 2, bw, px(32.0));
                            let id = UPDATE + n as u32;
                            b.rrect(br.left as f32, br.top as f32, bw as f32, 32.0 * s, 9.0 * s, t.accent, if self.hover == Some(id) { 0.85 } else { 1.0 });
                            b.text(&tr("Update"), label, t.bg, br, DT_CENTER | line);
                            self.hits.add(br, id);
                        }
                        y += row + px(6.0);
                    }
                }
            }
            return;
        }
        if let Some(id) = of {
            let row = CHOOSING.load(Ordering::Relaxed);
            if let Some((title, list, now)) = list_of(&id, row) {
                let back = rect(inner.left, y, px(34.0), px(34.0));
                b.rrect(back.left as f32, back.top as f32, 34.0 * s, 34.0 * s, 9.0 * s, if self.hover == Some(row) { t.button_hover } else { t.button }, 1.0);
                b.text("\u{E72B}", self.fonts.get(px(14.0), 400, Face::Icons), t.text, back, DT_CENTER | line);
                self.hits.add(back, row);
                b.text(&title, label, t.text, rect(back.right + px(12.0), y, inner.right - back.right, px(34.0)), DT_LEFT | line);
                y += px(46.0);
                // Two columns when one would not fit.
                let item_h = px(44.0);
                let cols = if list.len() as i32 * (item_h + px(6.0)) > inner.bottom - y { 2 } else { 1 };
                let cw = (inner.right - inner.left - (cols - 1) * px(8.0)) / cols;
                for (k, addons::Pick { id: value, name, icon: picture }) in list.iter().enumerate().take((TABS - PICK) as usize) {
                    let (cx, cy) = (inner.left + k as i32 % cols * (cw + px(8.0)), y + k as i32 / cols * (item_h + px(6.0)));
                    if cy + item_h > inner.bottom {
                        break;
                    }
                    let id = PICK + k as u32;
                    let chosen = *value == now;
                    let fill = if chosen { crate::gui::mix(t.panel, t.accent, 0.16) } else if self.hover == Some(id) { t.button_hover } else { crate::gui::mix(t.panel, t.text, 0.025) };
                    b.card(cx as f32, cy as f32, cw as f32, item_h as f32, 12.0 * s, fill, if chosen { t.accent } else { t.stroke });
                    let mut x = cx + px(18.0);
                    if list.iter().any(|p| p.icon.is_some()) {
                        let side = px(26.0);
                        x = cx + px(12.0);
                        match picture.as_ref().and_then(|p| crate::custom_icon::load(&p.to_string_lossy(), side as u32)) {
                            Some(i) => b.rgba(&i.px, i.w, x + (side - i.w) / 2, cy + (item_h - i.h) / 2, 1.0),
                            None => b.text("\u{ECAA}", self.fonts.get(px(17.0), 400, Face::Icons), t.dim, rect(x, cy, side, item_h), DT_CENTER | line),
                        }
                        x += side + px(11.0);
                    }
                    b.text(name, label, t.text, rect(x, cy, cx + cw - px(42.0) - x, item_h), DT_LEFT | line);
                    if chosen {
                        b.text("\u{E73E}", self.fonts.get(px(14.0), 400, Face::Icons), t.accent, rect(cx + cw - px(38.0), cy, px(24.0), item_h), DT_CENTER | line);
                    }
                    self.hits.add(rect(cx, cy, cw, item_h), id);
                }
                return;
            }
            self.draw_addon_page(b, RECT { top: y, ..inner }, &id);
            return;
        }
        let toggle = |d: &mut Self, b: &mut Buffer, right: i32, y: i32, on: bool, id: u32| {
            let r = rect(right - px(54.0), y + (row - px(22.0)) / 2, px(38.0), px(22.0));
            b.rrect(r.left as f32, r.top as f32, 38.0 * s, 22.0 * s, 11.0 * s, if on { t.accent } else { t.button_hover }, 1.0);
            let knob = 16.0 * s;
            b.rrect(r.left as f32 + if on { 19.0 * s } else { 3.0 * s }, r.top as f32 + 3.0 * s, knob, knob, knob / 2.0, if on { t.bg } else { t.dim }, 1.0);
            d.hits.add(r, id);
            r.left
        };
        let button = |d: &mut Self, b: &mut Buffer, right: i32, y: i32, text: &str, id: u32, strong: bool| {
            let kw = (b.measure(text, label).cx + px(28.0)).max(px(110.0));
            let br = rect(right - kw, y + (row - px(32.0)) / 2, kw, px(32.0));
            let hover = d.hover == Some(id);
            b.rrect(br.left as f32, br.top as f32, kw as f32, 32.0 * s, 9.0 * s, if strong { t.accent } else if hover { t.button_hover } else { t.button }, if strong && hover { 0.85 } else { 1.0 });
            b.text(text, label, if strong { t.bg } else { t.dim }, br, DT_CENTER | line);
            d.hits.add(br, id);
            br.left - px(8.0)
        };
        for (n, o) in addons::OFFICIAL.iter().enumerate() {
            let r = rect(inner.left, y, inner.right - inner.left, row);
            b.card(r.left as f32, r.top as f32, (r.right - r.left) as f32, row as f32, 12.0 * s, crate::gui::mix(t.panel, t.text, 0.025), t.stroke);
            let Some((glyph, name, description)) = addons::about(o.id) else { continue };
            b.text(&glyph, icon, t.accent, rect(r.left + px(12.0), y, px(30.0), row), DT_CENTER | line);
            let tx = r.left + px(54.0);
            let free = if addons::installed(o.id) {
                let left = toggle(self, b, r.right, y, addons::is_on(o.id), GET + n as u32) - px(14.0);
                button(self, b, left, y, &tr("Uninstall"), UNINSTALL + n as u32, false)
            } else {
                let left = button(self, b, r.right - px(16.0), y, &tr("Install"), GET + n as u32, true);
                if addons::asset(o.id).is_some() { button(self, b, left, y, &tr("From a file..."), FROM_FILE + n as u32, false) } else { left }
            };
            let free = if addons::older(o.id).is_empty() { free } else { button(self, b, free, y, &tr("Older versions"), OLDER + n as u32, false) };
            b.text(&name, label, t.text, rect(tx, y + px(7.0), free - tx, px(20.0)), DT_LEFT | line);
            let fault = addons::journal::fault(o.id).filter(|_| addons::installed(o.id));
            b.text(&fault.as_ref().map_or(description, |f| f.text()), small, if fault.is_some() { t.red } else { t.dim }, rect(tx, y + px(27.0), free - tx, px(20.0)), DT_LEFT | line);
            y += row + px(6.0);
        }
        {
            let check = tr("Check for updates");
            let kw = b.measure(&check, label).cx + px(28.0);
            let br = rect(inner.right - kw, y + px(4.0), kw, px(32.0));
            b.rrect(br.left as f32, br.top as f32, kw as f32, 32.0 * s, 9.0 * s, if self.hover == Some(CHECK) { t.button_hover } else { t.button }, 1.0);
            b.text(&check, label, t.text, br, DT_CENTER | line);
            self.hits.add(br, CHECK);
            let auto = addons::auto_update();
            let ar = rect(inner.left + px(4.0), y + (px(40.0) - px(22.0)) / 2, px(38.0), px(22.0));
            b.rrect(ar.left as f32, ar.top as f32, 38.0 * s, 22.0 * s, 11.0 * s, if auto { t.accent } else { t.button_hover }, 1.0);
            let knob = 16.0 * s;
            b.rrect(ar.left as f32 + if auto { 19.0 * s } else { 3.0 * s }, ar.top as f32 + 3.0 * s, knob, knob, knob / 2.0, if auto { t.bg } else { t.dim }, 1.0);
            let text = tr("Update add-ons when BatteryHub starts");
            b.text(&text, small, t.text, rect(ar.right + px(10.0), y, br.left - ar.right - px(20.0), px(40.0)), DT_LEFT | line);
            self.hits.add(RECT { right: ar.right + px(10.0) + b.measure(&text, small).cx, ..ar }, AUTO);
        }
    }
}

#[cfg(test)]
mod shortcut_tests {
    use super::*;

    #[test]
    fn the_row_of_tabs_goes_only_as_far_as_it_must() {
        let w = [50; 6];
        // Three fit: 3 * 50 + 2 * 10.
        assert_eq!(first_tab(&w, 10, 170, 0, 2), 0);
        assert_eq!(first_tab(&w, 10, 170, 0, 5), 3);
        assert_eq!(first_tab(&w, 10, 170, 4, 1), 1);
        // One wider than the row is shown alone.
        assert_eq!(first_tab(&[500, 500], 10, 170, 0, 1), 1);
    }

    #[test]
    fn a_value_is_chosen_from_a_list() {
        let set = |kind: &str| addons::widget::Setting { kind: kind.into(), values: vec![0, 30, 60], suffix: " FPS".into(), names: vec!["Never".into()], ..Default::default() };
        let of = |kind: &str| values_of(&set(kind)).map(|l| l.into_iter().map(|p| (p.id, p.name)).collect::<Vec<_>>());
        assert_eq!(of("cycle").map(|l| l[1..].to_vec()), Some(vec![("30".into(), "30 FPS".into()), ("60".into(), "60 FPS".into())]));
        assert_eq!(of("wheel").map(|l| (l.len(), l[1].clone())), Some((4, ("1".into(), "Ctrl".into()))));
        assert_eq!(of("toggle"), None);
    }

    #[test]
    fn a_shortcut_cannot_swallow_a_plain_letter() {
        assert!(!usable(0, 0x4D) && !usable(0b100, 0x4D));
        assert!(usable(0b10, 0x4D) && usable(0, 0x78) && usable(0, 0xB3));
        assert_eq!(keys_text(0b11 << 16 | 0x4D), "Ctrl + Alt + M");
        assert_eq!(keys_text(0x78), "F9");
    }
}
