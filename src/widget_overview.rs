//! "My taskbar" in the dashboard: the monitors as they are arranged, each with a stand-in
//! wallpaper and its taskbar, and on them the widgets where they really are right now (their
//! windows are labelled by the taskbar program). Beside them: show or hide a widget on one
//! monitor or all, move it to another part of the taskbar, or take a ready-made layout.
use super::*;
use crate::util::reg_get_string;
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, EnumWindows, GetClassNameW, GetWindowRect, GetWindowTextW, IsWindowVisible, SetTimer};
use windows::core::BOOL;

/// What the taskbar program puts before a widget window's name.
pub const LABEL: &str = "bh:";
pub const COPY_WIDGETS: usize = 41;
/// Registry value with the widgets switched off: "key@*" or "key@left,top" of a monitor, by ";".
pub const OFF_VALUE: &str = "WidgetOff";

pub(super) const OPEN: u32 = 991_000;
pub(super) const CLOSE: u32 = 991_001;
const SCOPE: u32 = 991_010;
const SHOW: u32 = 991_040;
const SIDE: u32 = 991_080;
const PRESET: u32 = 991_160;
const END: u32 = 991_200;
pub(super) const TIMER: usize = 0xB47_0F1;

/// A widget "My taskbar" lists: the devices' (BatteryHub's) and what the installed add-ons say they
/// have (their manifests).
#[derive(Clone)]
struct Entry {
    key: String,
    name: String,
    glyph: String,
    section: String,
    /// A device of the devices' widget: the key it has there.
    device: Option<String>,
}

fn entries() -> Vec<Entry> {
    let mut all = vec![Entry { key: "devices".into(), name: n_("Devices").into(), glyph: "\u{E962}".into(), section: n_("Devices").into(), device: None }];
    for id in crate::addons::ids() {
        let manifest = crate::addons::widget::manifest(&id);
        // A device of the add-on is one of the devices' only while the add-on has it attached to them.
        let attached = manifest.as_ref().and_then(|m| m.attach.clone()).is_none_or(|(k, d)| crate::addons::option(&id, &k, d));
        for mut w in manifest.map(|m| m.widgets).unwrap_or_default() {
            if !attached {
                w.device = None;
            }
            // The add-ons with a text share one widget: one row for it.
            if all.iter().any(|e| e.key == w.key) {
                continue;
            }
            let section = match crate::addons::OFFICIAL.iter().find(|o| o.id == id) {
                _ if !w.section.is_empty() => w.section,
                Some(o) => o.name.to_owned(),
                None => n_("Unofficial").to_owned(),
            };
            let name = if w.key == "addons" { n_("Text of add-ons").to_owned() } else { w.name };
            all.push(Entry { key: w.key, name, glyph: w.glyph.to_string(), section, device: w.device });
        }
    }
    all
}

impl Dash {
    /// What the side panel lists: the widgets, and with "each device as its own widget" every
    /// device too, under the devices, so each can be moved by itself.
    fn listed(&self) -> Vec<Entry> {
        let mut all = entries();
        if crate::util::reg_get_dword(SETTINGS_KEY, "SplitDevices").unwrap_or(1) != 0 {
            let at = all.iter().position(|e| e.key == "devices").map_or(0, |i| i + 1);
            // Only the devices that have a widget of their own now: the one left in the devices'
            // widget moves with it. And the ones switched off, so that they can be switched on here too.
            let windows = windows_now().1;
            let hidden = crate::settings::hidden(SETTINGS_KEY);
            let own_widget = |key: &str| windows.iter().any(|w| w.0.split(['+', '\u{1f}']).any(|k| k.strip_prefix("dev:") == Some(key)));
            let own: Vec<Entry> = self
                .devices
                .iter()
                .filter(|d| (own_widget(&d.0.key) || hidden.contains(&d.0.key)) && !all.iter().any(|e| e.device.as_deref() == Some(d.0.key.as_str())))
                .map(|d| Entry { key: format!("dev:{}", d.0.key), name: d.0.name.clone(), glyph: d.0.kind.glyph().to_string(), section: n_("Devices").into(), device: Some(d.0.key.clone()) })
                .collect();
            all.splice(at..at, own);
        }
        all
    }
}

/// The key a widget has among the devices, when it is one of them.
pub fn device_of(key: &str) -> Option<String> {
    entries().into_iter().find(|e| e.key == key).and_then(|e| e.device)
}

/// The buttons that change a widget's place with its neighbour: glyph and direction.
const MOVES: [(&str, i32); 2] = [("\u{E76B}", -1), ("\u{E76C}", 1)];
const PRESETS: [&str; 4] = [n_("All by the clock"), n_("All on the left"), n_("Devices right, rest left"), n_("Around the icons")];

#[derive(Default)]
pub(super) struct State {
    pub(super) open: bool,
    /// 0: all monitors; else the monitor with that number.
    scope: usize,
    /// The widgets as last drawn: name, place in the picture, the widget's middle on the screen.
    drawn: Vec<(String, RECT, (i32, i32))>,
    /// The widget the mouse went down on: index in `drawn`.
    pressed: Option<usize>,
    /// How far the whole picture is zoomed in (0 is not at all), and how far it is moved.
    zoom: f32,
    pan: (f32, f32),
    /// Where the picture is in the window.
    stage: RECT,
    /// The picture is held to be moved: the mouse at first, the move then, and whether it went far.
    held: Option<((i32, i32), (f32, f32), bool)>,
    buffer: Option<Buffer>,
    /// The widget last clicked in the picture: its row on the right is lit.
    selected: Option<String>,
    /// The list on the right: how far it is scrolled, how far it can be, and where it is.
    scroll: i32,
    list_max: i32,
    list: RECT,
}

pub(super) fn owns(id: u32) -> bool {
    (OPEN..END).contains(&id)
}

struct Screen {
    all: RECT,
    /// "\\.\DISPLAY2".
    device: String,
    /// The number Windows gives it ("\\.\DISPLAY2": 2), the one its display settings show.
    number: usize,
}

fn screens() -> Vec<Screen> {
    unsafe extern "system" fn one(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        let mut info = windows::Win32::Graphics::Gdi::MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<windows::Win32::Graphics::Gdi::MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(m, &mut info as *mut _ as *mut MONITORINFO) }.as_bool() {
            let name = crate::util::from_wide(&info.szDevice);
            let number = name.trim_start_matches(|c: char| !c.is_ascii_digit()).parse().unwrap_or(usize::MAX);
            unsafe { &mut *(out.0 as *mut Vec<Screen>) }.push(Screen { all: info.monitorInfo.rcMonitor, device: name, number });
        }
        true.into()
    }
    let mut out: Vec<Screen> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(one), LPARAM(&mut out as *mut _ as isize));
    }
    out.sort_by_key(|s| (s.number, s.all.left, s.all.top));
    out
}

/// How the desktop's pixels are drawn in the picture: one scale for everything, the monitors as
/// they are arranged in Windows.
#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    k: f32,
    dx: f32,
    dy: f32,
}

impl View {
    /// `desktop` (all the monitors) whole in `stage`, then `zoom` times bigger and moved by `pan`.
    fn new(desktop: RECT, stage: RECT, zoom: f32, pan: (f32, f32)) -> Self {
        let (w, h) = ((desktop.right - desktop.left).max(1) as f32, (desktop.bottom - desktop.top).max(1) as f32);
        let k = ((stage.right - stage.left) as f32 / w).min((stage.bottom - stage.top) as f32 / h).max(0.001) * zoom;
        let mid = |a: i32, b: i32| (a + b) as f32 / 2.0;
        Self { k, dx: mid(stage.left, stage.right) + pan.0 - mid(desktop.left, desktop.right) * k, dy: mid(stage.top, stage.bottom) + pan.1 - mid(desktop.top, desktop.bottom) * k }
    }

    fn map(&self, q: RECT) -> RECT {
        let (x, y) = (|v: i32| (v as f32 * self.k + self.dx).round() as i32, |v: i32| (v as f32 * self.k + self.dy).round() as i32);
        RECT { left: x(q.left), top: y(q.top), right: x(q.right), bottom: y(q.bottom) }
    }
}

/// The move that keeps what is under the mouse there (`at`, from the middle of the stage) when
/// the zoom goes from `from` to `to`.
fn pan_at(pan: (f32, f32), at: (f32, f32), from: f32, to: f32) -> (f32, f32) {
    let one = |p: f32, m: f32| m - (m - p) * to / from;
    (one(pan.0, at.0), one(pan.1, at.1))
}

fn bounds(screens: &[Screen]) -> RECT {
    let mut all = screens.iter().map(|s| s.all);
    let first = all.next().unwrap_or_default();
    all.fold(first, |a, r| RECT { left: a.left.min(r.left), top: a.top.min(r.top), right: a.right.max(r.right), bottom: a.bottom.max(r.bottom) })
}

/// What is on the screen at `from` right now, drawn at `to` of the picture. False: it cannot be had.
fn live(out: &Buffer, from: RECT, to: RECT, moving: bool) -> bool {
    use windows::Win32::Graphics::Gdi::{GdiFlush, GetDC, COLORONCOLOR, HALFTONE, ReleaseDC, SRCCOPY, SetBrushOrgEx, SetStretchBltMode, StretchBlt};
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return false;
        }
        // The smooth scaling is slow: while the picture is dragged the quick one keeps it following the mouse.
        SetStretchBltMode(out.dc, if moving { COLORONCOLOR } else { HALFTONE });
        let _ = SetBrushOrgEx(out.dc, 0, 0, None);
        let done = StretchBlt(out.dc, to.left, to.top, to.right - to.left, to.bottom - to.top, Some(screen), from.left, from.top, from.right - from.left, from.bottom - from.top, SRCCOPY).as_bool();
        let _ = GdiFlush();
        ReleaseDC(None, screen);
        done
    }
}

/// The row on the right a widget's window belongs to.
fn row_of(keys: &str) -> &str {
    match keys.split('+').next().unwrap_or(keys) {
        k if k.starts_with("dev:") => "devices",
        k => k,
    }
}

/// The taskbars and the labelled widget windows now on the screens.
fn windows_now() -> (Vec<RECT>, Vec<(String, RECT)>) {
    #[derive(Default)]
    struct Found {
        bars: Vec<(HWND, RECT)>,
        widgets: Vec<(String, RECT)>,
    }
    fn look(h: HWND, found: &mut Found) {
        unsafe {
            if !IsWindowVisible(h).as_bool() {
                return;
            }
            let mut class = [0u16; 64];
            let n = GetClassNameW(h, &mut class).max(0) as usize;
            let class = String::from_utf16_lossy(&class[..n]);
            let mut r = RECT::default();
            if class == "Shell_TrayWnd" || class == "Shell_SecondaryTrayWnd" {
                if GetWindowRect(h, &mut r).is_ok() {
                    found.bars.push((h, r));
                }
            } else if class.starts_with("BatteryHub") {
                let mut text = [0u16; 512];
                let n = GetWindowTextW(h, &mut text).max(0) as usize;
                if let Some(keys) = String::from_utf16_lossy(&text[..n]).strip_prefix(LABEL)
                    && GetWindowRect(h, &mut r).is_ok()
                    && r.right - r.left > 2
                {
                    found.widgets.push((keys.to_owned(), r));
                }
            }
        }
    }
    unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL {
        look(h, unsafe { &mut *(out.0 as *mut Found) });
        true.into()
    }
    let mut found = Found::default();
    let to = LPARAM(&mut found as *mut _ as isize);
    unsafe {
        let _ = EnumWindows(Some(each), to);
        for (bar, _) in found.bars.clone() {
            let _ = EnumChildWindows(Some(bar), Some(each), to);
        }
    }
    (found.bars.into_iter().map(|b| b.1).collect(), found.widgets)
}

fn scope_id(screens: &[Screen], scope: usize) -> String {
    match scope.checked_sub(1).and_then(|i| screens.get(i)) {
        Some(s) => format!("{},{}", s.all.left, s.all.top),
        None => "*".into(),
    }
}

/// What the switches of the chosen monitors say.
struct Seen {
    /// The monitors, by name; with more than one, a widget is off when it is off on each.
    on: Vec<String>,
    /// The value `OFF_VALUE`.
    off: String,
    /// The devices hidden there.
    hidden: std::collections::HashSet<String>,
}

fn seen(screens: &[Screen], scope: usize) -> Seen {
    let one = scope.checked_sub(1).and_then(|i| screens.get(i));
    let mut hidden = crate::settings::hidden(SETTINGS_KEY);
    // Another monitor whose widget has its own look hides devices of its own.
    if let Some(s) = one.filter(|s| (s.all.left, s.all.top) != (0, 0))
        && crate::util::reg_get_dword(SETTINGS_KEY, "MirrorWidgets") == Some(0)
    {
        for (device, hide) in crate::settings::hidden_overrides(&format!("{SETTINGS_KEY}\\Widgets\\{}", crate::util::monitor_id(&s.device).replace(['\\', '/'], "#"))) {
            if hide { hidden.insert(device) } else { hidden.remove(&device) };
        }
    }
    let name = |s: &Screen| format!("{},{}", s.all.left, s.all.top);
    let on = one.map_or_else(|| screens.iter().map(name).collect(), |s| vec![name(s)]);
    Seen { on, off: reg_get_string(SETTINGS_KEY, OFF_VALUE).unwrap_or_default(), hidden }
}

/// Whether the widget is wanted on the taskbar: its add-on's switch for it is on, and it is not
/// switched off on the chosen monitors. Whether the add-on itself is on is another matter.
fn is_on(key: &str, device: Option<&str>, seen: &Seen) -> bool {
    if let Some(device) = device {
        return !seen.hidden.contains(device);
    }
    let off = |at: &str| seen.off.split(';').filter_map(|e| e.split_once('@')).any(|e| e == (key, at));
    !off("*") && (seen.on.is_empty() || !seen.on.iter().all(|at| off(at))) && crate::addons::widget::wanted(key)
}

impl Dash {
    /// The mouse goes down on a widget in the picture.
    pub(super) fn overview_press(&mut self, x: i32, y: i32) -> bool {
        if !self.overview.open {
            return false;
        }
        let o = &mut self.overview;
        // Of widgets on each other, the one drawn last.
        o.pressed = o.drawn.iter().rposition(|w| x >= w.1.left && x < w.1.right && y >= w.1.top && y < w.1.bottom);
        if let Some(i) = o.pressed {
            o.selected = Some(row_of(&o.drawn[i].0).to_owned());
            self.invalidate();
            return true;
        }
        let r = o.stage;
        // Not over the arrows and switches beside it.
        if o.zoom > 1.0 && x >= r.left && x < r.right && y >= r.top && y < r.bottom {
            o.held = Some(((x, y), o.pan, false));
            return true;
        }
        false
    }

    /// The wheel over the list on the right moves it.
    pub(super) fn overview_scroll(&mut self, at: POINT, by: i32) {
        let o = &mut self.overview;
        if at.x >= o.list.left && at.x < o.list.right && at.y >= o.list.top && at.y < o.list.bottom {
            let to = (o.scroll - by).clamp(0, o.list_max);
            if to != o.scroll {
                o.scroll = to;
                self.hits.clear();
                self.hover = None;
                self.invalidate();
            }
        }
    }

    /// Ctrl and the wheel over the picture: all of it, about the mouse.
    pub(super) fn overview_zoom(&mut self, delta: i32, at: POINT) {
        let o = &mut self.overview;
        let now = o.zoom.max(1.0);
        let next = (now * 1.25f32.powi(delta.signum())).clamp(1.0, 8.0);
        let r = o.stage;
        let at = (at.x as f32 - (r.left + r.right) as f32 / 2.0, at.y as f32 - (r.top + r.bottom) as f32 / 2.0);
        (o.pan, o.zoom) = (pan_at(o.pan, at, now, next), next);
        self.invalidate();
    }

    pub(super) fn overview_drag(&mut self, x: i32, y: i32) -> bool {
        let Some((from, pan, far)) = self.overview.held else { return self.overview.pressed.is_some() };
        let by = (x - from.0, y - from.1);
        if far || by.0.abs() + by.1.abs() >= 4 {
            self.overview.held = Some((from, pan, true));
            self.overview.pan = (pan.0 + by.0 as f32, pan.1 + by.1 as f32);
            self.invalidate();
        }
        true
    }

    /// The click ends. Some: it was the picture's, with what to ask the taskbar program for (the
    /// real widget shows itself); a press that did not move the picture is a click on a monitor.
    pub(super) fn overview_release(&mut self) -> Option<Option<String>> {
        if let Some((from, _, far)) = self.overview.held.take() {
            if !far && let Some(id) = self.hits.at(from.0, from.1) {
                self.overview_click(id);
            }
            return Some(None);
        }
        let (name, _, at) = self.overview.drawn.get(self.overview.pressed.take()?)?;
        Some(Some(format!("pop|{name}|{}|{}", at.0, at.1)))
    }

    pub(super) fn overview_click(&mut self, id: u32) {
        let screens = screens();
        let scope = scope_id(&screens, self.overview.scope);
        let command = match id {
            OPEN => {
                self.overview.open = true;
                (self.overview.zoom, self.overview.pan) = (1.0, (0.0, 0.0));
                if !self.hwnd.0.is_null() {
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER, 16, None);
                    }
                }
                None
            }
            CLOSE => {
                self.overview.open = false;
                self.overview.buffer = None;
                None
            }
            i if (SCOPE..SHOW).contains(&i) => {
                self.overview.scope = (i - SCOPE) as usize;
                None
            }
            i if (SHOW..SIDE).contains(&i) => self.listed().get((i - SHOW) as usize).map(|w| {
                format!("show|{}|{scope}|{}", w.key, !is_on(&w.key, w.device.as_deref(), &seen(&screens, self.overview.scope)) as u8)
            }),
            i if (SIDE..PRESET).contains(&i) => {
                let n = (i - SIDE) as usize;
                self.listed().get(n / 2).map(|w| format!("move|{}|{scope}|{}", w.key, MOVES[n % 2].1))
            }
            i => Some(format!("preset|{}", i - PRESET)),
        };
        if let Some(text) = command
            && let Some(main) = taskbar_window()
        {
            let _ = request_taskbar(main, self.hwnd, COPY_WIDGETS, text.as_bytes());
        }
        self.hits.clear();
        self.hover = None;
        self.invalidate();
    }

    /// "My taskbar" in the window's head, left of the Tests button.
    pub(super) fn head_button(&mut self, b: &mut Buffer, right: i32, y: i32, h: i32, id: u32, glyph: &str, label: &str) -> i32 {
        let label = tr(label);
        let f = self.fonts.get(self.px(13.), 600, Face::Text);
        let icon = self.fonts.get(self.px(15.), 400, Face::Icons);
        let width = b.measure(&label, f).cx + self.px(46.);
        let x = right - width - self.px(4.);
        let t = self.theme;
        let over = self.hover == Some(id);
        let ink = if over { t.accent } else { t.text };
        let r = rect(x, y, width, h);
        if over {
            b.rrect(x as f32, y as f32, width as f32, h as f32, 8. * self.s, t.button_hover, 1.);
        }
        let flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE;
        b.text(glyph, icon, ink, rect(x + self.px(10.), y, self.px(20.), h), flags);
        b.text(&label, f, ink, RECT { left: x + self.px(33.), ..r }, flags);
        self.hits.add(r, id);
        x
    }

    pub(super) fn draw_overview(&mut self, b: &mut Buffer, w: i32, h: i32) {
        let s = self.s;
        let px = |v: f32| (v * s).round() as i32;
        let t = self.theme;
        let line = DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
        let top = px(Shell::DEVICES_TOP);
        let gap = px(18.0);
        let side_w = px(348.0).min(w / 2);
        let stage = RECT { left: gap, top, right: w - side_w - 2 * gap, bottom: h - gap };
        let panel = RECT { left: stage.right + gap, top, right: w - gap, bottom: h - gap };
        for r in [stage, panel] {
            b.card(r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, PANEL_RADIUS * s, t.panel, t.stroke);
        }
        let small = self.fonts.get(px(12.0), 400, Face::Text);
        let label = self.fonts.get(px(13.0), 600, Face::Text);
        let title = self.fonts.get(px(18.0), 600, Face::Text);
        let icon = self.fonts.get(px(14.0), 400, Face::Icons);
        let small_icon = self.fonts.get(px(12.0), 400, Face::Icons);

        // The monitors as Windows has them arranged, and on them the taskbars and the widgets off
        // them, all to one scale and as they look now.
        let screens = screens();
        let (bars, widgets) = windows_now();
        let hint = px(30.0);
        let part = RECT { left: stage.left + px(12.0), top: stage.top + px(12.0), right: stage.right - px(12.0), bottom: stage.bottom - hint };
        let (pw, ph) = (part.right - part.left, part.bottom - part.top);
        self.overview.drawn.clear();
        self.overview.stage = part;
        if !screens.is_empty()
            && pw > 0
            && ph > 0
            && let Some(mut out) = self.overview.buffer.take().filter(|v| v.size() == (pw, ph)).or_else(|| Buffer::new(pw, ph))
        {
            out.clear(t.panel);
            let desktop = bounds(&screens);
            let pad = px(10.0);
            let room = RECT { left: pad, top: pad, right: pw - pad, bottom: ph - pad };
            let zoom = self.overview.zoom.max(1.0);
            // Moved no further than its own edges.
            let whole = View::new(desktop, room, zoom, (0.0, 0.0)).map(desktop);
            let most = (((whole.right - whole.left + 2 * pad - pw) as f32 / 2.0).max(0.0), ((whole.bottom - whole.top + 2 * pad - ph) as f32 / 2.0).max(0.0));
            let pan = (self.overview.pan.0.clamp(-most.0, most.0), self.overview.pan.1.clamp(-most.1, most.1));
            self.overview.pan = pan;
            let view = View::new(desktop, room, zoom, pan);
            let in_window = |r: RECT| {
                let r = gui::offset(r, part.left, part.top);
                RECT { left: r.left.max(part.left), top: r.top.max(part.top), right: r.right.min(part.right), bottom: r.bottom.min(part.bottom) }
            };
            let card = |out: &mut Buffer, r: RECT, grow: i32, round: f32, fill, edge| out.card((r.left - grow) as f32, (r.top - grow) as f32, (r.right - r.left + 2 * grow) as f32, (r.bottom - r.top + 2 * grow) as f32, round, fill, edge);
            for (i, m) in screens.iter().enumerate() {
                let r = view.map(m.all);
                let chosen = self.overview.scope == i + 1;
                let hover = self.hover == Some(SCOPE + i as u32 + 1);
                card(&mut out, r, 1, 2.0 * s, gui::mix(t.bg, t.accent, 0.12), if chosen { t.accent } else { gui::mix(t.panel, t.text, if hover { 0.4 } else { 0.18 }) });
                // Its number and size, a chip in the middle.
                let name = format!("{}  \u{00B7}  {} \u{00D7} {}", m.number, m.all.right - m.all.left, m.all.bottom - m.all.top);
                let cw = (out.measure(&name, small).cx + px(18.0)).min(r.right - r.left - px(6.0));
                let chip = rect((r.left + r.right - cw) / 2, (r.top + r.bottom - px(22.0)) / 2, cw, px(22.0));
                out.rrect(chip.left as f32, chip.top as f32, cw as f32, 22.0 * s, 11.0 * s, t.bg, 0.7);
                out.text(&name, small, if chosen { t.accent } else { t.dim }, chip, DT_CENTER | line);
                let hit = in_window(r);
                if hit.right > hit.left && hit.bottom > hit.top {
                    self.hits.add(hit, SCOPE + i as u32 + 1);
                }
            }
            let moving = self.overview.held.is_some_and(|h| h.2);
            let meets = |a: &RECT, b: &RECT| a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top;
            // What is really on a monitor: a taskbar that hid itself is past its edge.
            let on_screen = |q: &RECT| {
                let m = screens.iter().find(|m| meets(q, &m.all))?.all;
                let q = RECT { left: q.left.max(m.left), top: q.top.max(m.top), right: q.right.min(m.right), bottom: q.bottom.min(m.bottom) };
                (q.right - q.left > 2 && q.bottom - q.top > 2).then_some(q)
            };
            for bar in bars.iter().filter_map(on_screen) {
                let r = view.map(bar);
                if !live(&out, bar, r, moving) {
                    out.fill(r.left, r.top, r.right - r.left, r.bottom - r.top, t.bg);
                }
            }
            for (keys, at) in &widgets {
                let Some(seen) = on_screen(at) else { continue };
                let r = view.map(seen);
                let loose = !bars.iter().any(|bar| meets(at, bar));
                if loose && !live(&out, seen, r, moving) {
                    out.fill(r.left, r.top, r.right - r.left, r.bottom - r.top, gui::mix(t.panel, t.accent, 0.4));
                }
                if self.overview.selected.as_deref() == Some(row_of(keys)) {
                    let (w, h, e) = (r.right - r.left, r.bottom - r.top, px(2.0));
                    for (x, y, w, h) in [(r.left - e, r.top - e, w + 2 * e, e), (r.left - e, r.bottom, w + 2 * e, e), (r.left - e, r.top, e, h), (r.right, r.top, e, h)] {
                        out.fill(x, y, w, h, t.accent);
                    }
                }
                self.overview.drawn.push((keys.clone(), in_window(r), ((at.left + at.right) / 2, (at.top + at.bottom) / 2)));
            }
            b.draw_part(&out, (0, 0), rect(part.left, part.top, pw, ph), 1.0);
            self.overview.buffer = Some(out);
            b.text(&tr("Click a widget to find its settings. Ctrl + scroll zooms, drag moves the picture."), small, t.dim, RECT { left: stage.left + px(16.0), top: stage.bottom - px(28.0), right: stage.right - px(16.0), bottom: stage.bottom - px(8.0) }, DT_CENTER | line);
        }

        // The side panel: rows like the settings pages have.
        let inner = RECT { left: panel.left + px(16.0), top: panel.top + px(14.0), right: panel.right - px(16.0), bottom: panel.bottom - px(12.0) };
        let iw = inner.right - inner.left;
        b.text(&tr("My taskbar"), title, t.text, RECT { bottom: inner.top + px(28.0), ..inner }, DT_LEFT | line);
        let mut y = inner.top + px(38.0);
        let count = screens.len() + 1;
        self.overview.scope = self.overview.scope.min(screens.len());
        // The first as wide as its words, the numbers share the rest.
        let first = (b.measure(&tr("All monitors"), label).cx + px(20.0)).clamp(iw / count as i32, iw / 2);
        let chip_w = (iw - first - (count as i32 - 1) * px(6.0)) / (count as i32 - 1).max(1);
        for i in 0..count {
            let r = match i as i32 {
                0 => rect(inner.left, y, first, px(30.0)),
                n => rect(inner.left + first + px(6.0) + (n - 1) * (chip_w + px(6.0)), y, chip_w, px(30.0)),
            };
            let on = self.overview.scope == i;
            let fill = if on { gui::mix(t.panel, t.accent, 0.14) } else if self.hover == Some(SCOPE + i as u32) { t.button_hover } else { t.button };
            b.rrect(r.left as f32, r.top as f32, (r.right - r.left) as f32, 30.0 * s, 9.0 * s, fill, 1.0);
            let name = if i == 0 { tr("All monitors") } else { screens.get(i - 1).map_or(i, |m| m.number).to_string() };
            b.text(&name, label, if on { t.accent } else { t.dim }, r, DT_CENTER | line);
            self.hits.add(r, SCOPE + i as u32);
        }
        y += px(42.0);
        let seen = seen(&screens, self.overview.scope);
        // Every add-on's widgets are a section of their own, gone with the add-on.
        let all = self.listed();
        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        for (i, e) in all.iter().enumerate() {
            match groups.iter_mut().find(|g| g.0 == e.section) {
                Some(g) => g.1.push(i),
                None => groups.push((e.section.clone(), vec![i])),
            }
        }
        let between = px(26.0);
        let row = px(38.0);
        let list = RECT { left: inner.left, top: y, right: inner.right, bottom: inner.bottom };
        let view_h = (list.bottom - list.top).max(1);
        let content = groups.iter().map(|g| between + row * g.1.len() as i32).sum::<i32>() + px(8.0) + px(24.0) + 2 * px(36.0);
        self.overview.list_max = (content - view_h).max(0);
        self.overview.scroll = self.overview.scroll.clamp(0, self.overview.list_max);
        self.overview.list = list;
        let scroll = self.overview.scroll;
        // The list is drawn by itself and set in, so what is scrolled past the ends is cut off.
        let Some(mut out) = Buffer::new(iw, view_h) else { return };
        out.clear(t.panel);
        let bar_w = if self.overview.list_max > 0 { px(10.0) } else { 0 };
        let lw = iw - bar_w;
        let mut hits: Vec<(RECT, u32)> = Vec::new();
        let mut y = -scroll;
        let bw = px(28.0);
        for (title_of, members) in &groups {
            out.text(&tr(title_of), label, t.dim, rect(0, y, lw, px(20.0)), DT_LEFT | line);
            y += between;
            out.card(0.0, y as f32, lw as f32, (row * members.len() as i32) as f32, 11.0 * s, gui::mix(t.panel, t.text, 0.025), t.stroke);
            for (n, &i) in members.iter().enumerate() {
                let widget = &all[i];
                let on = is_on(&widget.key, widget.device.as_deref(), &seen);
                let r = rect(px(10.0), y, lw - px(20.0), row);
                if n != 0 {
                    out.fill(r.left, y, r.right - r.left, 1, t.stroke);
                }
                if self.overview.selected.as_deref() == Some(widget.key.as_str()) {
                    out.rrect(r.left as f32 - 4.0 * s, y as f32 + 2.0 * s, (r.right - r.left) as f32 + 8.0 * s, (row - px(4.0)) as f32, 8.0 * s, t.accent, 0.16);
                }
                let c = if on { t.text } else { t.dim };
                // All the glyphs one size, in a box of one size.
                out.text(&widget.glyph, small_icon, c, rect(r.left, y, px(20.0), row), DT_CENTER | line);
                let toggle = rect(r.right - px(38.0), y + (row - px(22.0)) / 2, px(38.0), px(22.0));
                let moves_left = toggle.left - px(12.0) - 2 * bw - px(3.0);
                out.text(&tr(&widget.name), small, c, RECT { left: r.left + px(28.0), right: moves_left - px(4.0), ..r }, DT_LEFT | line);
                for (n, (glyph, _)) in MOVES.iter().enumerate().filter(|_| widget.device.is_none() || widget.key.starts_with("dev:")) {
                    let id = SIDE + (i * 2 + n) as u32;
                    let br = rect(moves_left + n as i32 * (bw + px(3.0)), y + (row - px(26.0)) / 2, bw, px(26.0));
                    let hover = self.hover == Some(id) && on;
                    out.rrect(br.left as f32, br.top as f32, bw as f32, 26.0 * s, 7.0 * s, if hover { t.button_hover } else { t.button }, if on { 1.0 } else { 0.35 });
                    out.text(glyph, icon, c, br, DT_CENTER | line);
                    if on {
                        hits.push((br, id));
                    }
                }
                out.rrect(toggle.left as f32, toggle.top as f32, 38.0 * s, 22.0 * s, 11.0 * s, if on { t.accent } else { t.button_hover }, 1.0);
                let knob = 16.0 * s;
                out.rrect(toggle.left as f32 + if on { 19.0 * s } else { 3.0 * s }, toggle.top as f32 + 3.0 * s, knob, knob, knob / 2.0, if on { t.bg } else { t.dim }, 1.0);
                hits.push((toggle, SHOW + i as u32));
                y += row;
            }
        }
        y += px(8.0);
        out.text(&tr("Layouts"), label, t.dim, rect(0, y, lw, px(20.0)), DT_LEFT | line);
        y += px(24.0);
        let half = (lw - px(6.0)) / 2;
        for (i, name) in PRESETS.iter().enumerate() {
            let id = PRESET + i as u32;
            let r = rect((i as i32 % 2) * (half + px(6.0)), y + (i as i32 / 2) * px(36.0), half, px(31.0));
            out.rrect(r.left as f32, r.top as f32, half as f32, 31.0 * s, 9.0 * s, if self.hover == Some(id) { t.button_hover } else { t.button }, 1.0);
            out.text(&tr(name), small, t.text, RECT { left: r.left + px(6.0), right: r.right - px(6.0), ..r }, DT_CENTER | line);
            hits.push((r, id));
        }
        // A thin bar says there is more, and where.
        if bar_w > 0 {
            let track = view_h as f32;
            let len = (track * view_h as f32 / content as f32).max(24.0 * s);
            let at = (track - len) * scroll as f32 / self.overview.list_max as f32;
            out.rrect((iw - px(6.0)) as f32, at, 4.0 * s, len, 2.0 * s, t.dim, 0.6);
        }
        b.draw_part(&out, (0, 0), rect(list.left, list.top, iw, view_h), 1.0);
        for (r, id) in hits {
            let moved = RECT { left: r.left + list.left, top: (r.top + list.top).max(list.top), right: r.right + list.left, bottom: (r.bottom + list.top).min(list.bottom) };
            if moved.bottom > moved.top {
                self.hits.add(moved, id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_in_the_picture_has_one_scale_and_its_place() {
        let desktop = RECT { left: -1080, top: -441, right: 1920, bottom: 1479 };
        let stage = RECT { left: 10, top: 10, right: 610, bottom: 410 };
        let v = View::new(desktop, stage, 1.0, (0.0, 0.0));
        assert!((v.k - 0.2).abs() < 0.001);
        // The monitors stand as in Windows, and a taskbar is as tall as it really is beside them.
        assert_eq!(v.map(RECT { left: -1080, top: -441, right: 0, bottom: 1479 }), RECT { left: 10, top: 18, right: 226, bottom: 402 });
        let bar = v.map(RECT { left: 0, top: 1030, right: 1920, bottom: 1080 });
        assert_eq!((bar.bottom - bar.top, bar.right - bar.left), (10, 384));
    }

    #[test]
    fn the_zoom_keeps_what_is_under_the_mouse() {
        let desktop = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let stage = RECT { left: 0, top: 0, right: 600, bottom: 400 };
        let before = View::new(desktop, stage, 1.0, (0.0, 0.0));
        let at = (500.0 - 300.0, 320.0 - 200.0);
        let after = View::new(desktop, stage, 2.0, pan_at((0.0, 0.0), at, 1.0, 2.0));
        let under = |v: &View| ((500.0 - v.dx) / v.k, (320.0 - v.dy) / v.k);
        assert!((under(&before).0 - under(&after).0).abs() < 0.5 && (under(&before).1 - under(&after).1).abs() < 0.5);
    }

    #[test]
    fn a_widget_is_off_on_the_monitor_it_was_switched_off_on() {
        let seen = |on: &[&str]| Seen { on: on.iter().map(|s| s.to_string()).collect(), off: "a-widget@0,0;clock@*;b@0,0;b@-1080,-441".into(), hidden: Default::default() };
        assert!(!is_on("a-widget", None, &seen(&["0,0"])));
        assert!(is_on("a-widget", None, &seen(&["-1080,-441"])) && is_on("a-widget", None, &seen(&["0,0", "-1080,-441"])));
        assert!(!is_on("clock", None, &seen(&["-1080,-441"])));
        assert!(!is_on("b", None, &seen(&["0,0", "-1080,-441"])), "off on each of them is off");
        assert!(is_on("devices", None, &seen(&["0,0", "-1080,-441"])));
    }
}
