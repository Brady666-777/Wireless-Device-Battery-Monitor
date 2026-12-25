//! Settings in the dashboard. The taskbar owns the commands and persistent
//! state. Only the displayed choices and opaque action tokens cross processes.
use super::*;

pub const REQUEST: u32 = WM_APP + 49;
pub(super) const TAKE: u32 = WM_APP + 50;
pub(super) const OPEN: u32 = WM_APP + 51;
/// The widgets stand elsewhere now (see `changed`).
pub(super) const CHANGED: u32 = WM_APP + 52;
pub(super) const COPY: usize = 13;
const READ: u32 = 1;
pub(super) const NAV: u32 = 11_300;
pub(super) const UP: u32 = NAV + 10;
const RETRY: u32 = NAV + 11;
const GITHUB: u32 = NAV + 12;
const SUPPORT: u32 = NAV + 13;
const DISCORD: u32 = NAV + 14;
const ROW: u32 = NAV + 30;
pub(super) const APPEARANCE: usize = 5;
const REQUEST_PAGE: usize = 6;
const FEEDBACK_PAGE: usize = 7;
const AUTHORS: usize = 8;
/// What the taskbar program says for the add-ons: shown on their page (addons_page.rs).
pub(super) const ADDONS: usize = 2;
const CONTRIBUTORS: u32 = NAV + 15;
/// The four authors' avatars, top to bottom.
const AVATAR: u32 = NAV + 16;
const S1XRR: u32 = NAV + 20;
const NER0NCH: u32 = NAV + 21;
const SITE: u32 = NAV + 22;
const PAGES: u32 = 9;
/// Values of the `filter` of `open` that ask for a page instead of a device.
pub const OPEN_REQUEST: u32 = u32::MAX - 1;
pub const OPEN_FEEDBACK: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Action,
    Toggle,
    Select,
    Folder,
    Group,
    Preview,
    /// A value with a button for less and one for more: its children, then the value.
    Step,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub kind: Kind,
    pub title: String,
    pub checked: bool,
    pub disabled: bool,
    pub children: Vec<Item>,
    // The command number is only meaningful in the taskbar process.
    pub command: usize,
    pub token: u32,
    pub glyph: Option<char>,
}

impl Item {
    pub fn new(kind: Kind, title: String, children: Vec<Item>) -> Self {
        Self { kind, title, checked: false, disabled: false, children, command: 0, token: 0, glyph: None }
    }

    pub fn bind(&mut self, context: u32) {
        if self.disabled {
            return;
        }
        if self.command != 0 {
            self.token = crate::util::fnv1a(&format!("{context}:{}:{}:{}", self.command, self.title, self.checked)).max(2);
        }
        for item in &mut self.children {
            item.bind(context);
        }
    }

    pub fn resolve(&self, token: u32) -> Option<usize> {
        if self.disabled || token < 2 {
            return None;
        }
        if self.token == token && self.command != 0 {
            return Some(self.command);
        }
        self.children.iter().find_map(|c| c.resolve(token))
    }

    fn encode(&self, data: &mut Vec<u8>) {
        data.extend([self.kind as u8, self.checked as u8, self.disabled as u8]);
        data.extend(self.token.to_le_bytes());
        data.extend(self.glyph.map_or(0, |c| c as u32).to_le_bytes());
        data.extend((self.title.len() as u32).to_le_bytes());
        data.extend(self.title.as_bytes());
        data.extend((self.children.len() as u32).to_le_bytes());
        for child in &self.children {
            child.encode(data);
        }
    }

    fn decode(bytes: &mut &[u8], depth: usize) -> Option<Self> {
        if depth > 12 {
            return None;
        }
        let [kind, checked, disabled] = <[u8; 3]>::try_from(bytes.split_off(..3)?).ok()?;
        let kind = *[Kind::Action, Kind::Toggle, Kind::Select, Kind::Folder, Kind::Group, Kind::Preview, Kind::Step].get(kind as usize)?;
        let token = u32::from_le_bytes(bytes.split_off(..4)?.try_into().ok()?);
        let glyph = char::from_u32(u32::from_le_bytes(bytes.split_off(..4)?.try_into().ok()?)).filter(|&v| v != '\0');
        let len = u32::from_le_bytes(bytes.split_off(..4)?.try_into().ok()?) as usize;
        let title = std::str::from_utf8(bytes.split_off(..len)?).ok()?.to_owned();
        let count = u32::from_le_bytes(bytes.split_off(..4)?.try_into().ok()?);
        if count > 4096 {
            return None;
        }
        let mut children = Vec::new();
        for _ in 0..count {
            children.push(Self::decode(bytes, depth + 1)?);
        }
        Some(Self { kind, title, checked: checked != 0, disabled: disabled != 0, token, command: 0, children, glyph })
    }
}

fn same_build(hwnd: HWND) -> bool {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    runs_this_file(pid)
}

fn runs_this_file(pid: u32) -> bool {
    std::env::current_exe().ok().is_some_and(|path| crate::install::process_image(pid).is_some_and(|other| crate::install::same_path(&path, &other)))
}

/// Fetch once from a dashboard running this very executable. The posted
/// message itself carries no setting or action to execute.
pub(super) const TIMER_RETRY: usize = 0xB47_5E7;
const RETRIES: u8 = 3;

pub fn take_request(hwnd: HWND) -> Option<u32> {
    if !dashboards().contains(&hwnd) || !same_build(hwnd) {
        return None;
    }
    let mut answer = 0;
    unsafe {
        let _ = SendMessageTimeoutW(hwnd, TAKE, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 500, Some(&mut answer));
    }
    (answer != 0).then_some(if answer == READ as usize { 0 } else { answer as u32 })
}

/// Where the widgets are changed: open settings ask for their rows again.
pub fn changed() {
    for hwnd in dashboards() {
        let _ = unsafe { PostMessageW(Some(hwnd), CHANGED, WPARAM(0), LPARAM(0)) };
    }
}

pub fn deliver(main: HWND, hwnd: HWND, model: &Item) {
    let mut data = Vec::new();
    model.encode(&mut data);
    let cds = COPYDATASTRUCT { dwData: COPY, cbData: data.len() as u32, lpData: data.as_mut_ptr().cast() };
    unsafe {
        let _ = SendMessageTimeoutW(hwnd, WM_COPYDATA, WPARAM(main.0 as usize), LPARAM(&cds as *const _ as isize), SMTO_ABORTIFHUNG, 1500, None);
    }
}

pub fn open(target: HWND, device: Option<&DeviceStatus>, first: Option<(DeviceStatus, String)>) {
    open_at(target, device.map_or(0, |d| crate::util::fnv1a(&d.key).max(1)), first);
}

/// `filter`: a device's token, 0, or one of the `OPEN_*` pages.
pub fn open_at(target: HWND, filter: u32, first: Option<(DeviceStatus, String)>) {
    for hwnd in dashboards() {
        if !same_build(hwnd) {
            continue;
        }
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let _ = AllowSetForegroundWindow(pid);
            let mut result = 0;
            let _ = SendMessageTimeoutW(hwnd, OPEN, WPARAM(target.0 as usize), LPARAM(filter as isize), SMTO_ABORTIFHUNG, 400, Some(&mut result));
            if result == 1 {
                return;
            }
        }
    }
    let (status, name) =
        first.unwrap_or_else(|| (DeviceStatus { key: "settings:empty".into(), name: "BatteryHub".into(), ..Default::default() }, String::new()));
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe)
            .arg("--dashboard")
            .arg("0")
            .arg(encode_live_status(&status, &name))
            .arg("--preferences")
            .arg((target.0 as usize).to_string())
            .arg(filter.to_string())
            .spawn();
    }
}

/// Shown until GitHub has answered (or without a connection).
const CONTRIBUTORS_AT_BUILD: usize = 64;

/// The logins of the repository's contributors, asked for once, on a thread.
fn contributors(hwnd: HWND) -> Vec<String> {
    static NAMES: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(n) = names.as_ref() {
        return n.clone();
    }
    *names = Some(Vec::new());
    if !cfg!(test) {
        let window = hwnd.0 as usize;
        std::thread::spawn(move || {
            // shortcut: one page of the API, so at most 100; follow its pages beyond that.
            let url = format!("https://api.github.com/repos/{}/contributors?per_page=100&anon=1", crate::update::REPO);
            let Ok(body) = crate::update::http_get(&url) else { return };
            let found = contributor_names(&String::from_utf8_lossy(&body));
            if !found.is_empty() {
                *NAMES.lock().unwrap_or_else(|e| e.into_inner()) = Some(found);
                unsafe {
                    let _ = PostMessageW(Some(HWND(window as *mut _)), WM_DASH_REDRAW, WPARAM(0), LPARAM(0));
                }
            }
        });
    }
    Vec::new()
}

/// GitHub logins, and the plain names of those whose commits have no account.
fn contributor_names(json: &str) -> Vec<String> {
    let Ok(all) = windows::Data::Json::JsonArray::Parse(&windows::core::HSTRING::from(json)) else { return Vec::new() };
    let get = |i, key: &str| Some(all.GetObjectAt(i).ok()?.GetNamedString(&windows::core::HSTRING::from(key)).ok()?.to_string());
    (0..all.Size().unwrap_or(0)).filter_map(|i| get(i, "login").or_else(|| get(i, "name"))).collect()
}

/// How far the avatars have been clicked in order, after a click on avatar `i`; 4: all of them.
fn avatar_step(done: usize, i: usize) -> usize {
    if done == 4 || i == done { (done + 1).min(4) } else { (i == 0) as usize }
}

#[cfg(test)]
#[test]
fn the_thank_you_needs_all_four_avatars_in_order() {
    assert_eq!([0, 1, 2, 3].into_iter().fold(0, avatar_step), 4);
    assert_eq!([0, 2, 1, 3].into_iter().fold(0, avatar_step), 0);
}

#[cfg(test)]
#[test]
fn contributor_logins_come_from_githubs_answer() {
    assert_eq!(contributor_names(r#"[{"login":"a","id":1},{"name":"b","type":"Anonymous"}]"#), ["a", "b"]);
    assert!(contributor_names(r#"{"message":"API rate limit exceeded"}"#).is_empty());
}

#[derive(Default)]
pub(super) struct State {
    pub(super) page: usize,
    target: HWND,
    filter: u32,
    pub(super) request: u32,
    pending: bool,
    /// Something changed while the answer was on its way: it is asked for once more.
    stale: bool,
    /// Reads answered empty in a row: the tray refuses while its menu is still closing.
    retries: u8,
    data: Option<Item>,
    pub(super) path: Vec<usize>,
    pub(super) scroll: i32,
    pub(super) max: i32,
    pub(super) rows: Vec<Vec<usize>>,
    options: Vec<u32>,
    pub(super) buffer: Option<Buffer>,
    /// Avatars clicked in order on the Authors page.
    avatars: usize,
    /// When the thank-you came up: it slides and fades in.
    thanks: Option<std::time::Instant>,
    /// The add-ons' rows were asked for since their page was opened.
    asked: bool,
}

impl State {
    /// How deep the settings of a device (or of one of the components) are: in its group on the
    /// page, and for a component in its add-on too.
    fn device_depth(&self) -> usize {
        if self.page == ADDONS { 3 } else { 2 }
    }

    /// Where the rows of the add-on `id` are on the add-ons' page.
    pub(super) fn addon_at(&self, id: &str) -> Option<usize> {
        self.data.as_ref()?.children.get(ADDONS)?.children.iter().position(|g| g.title == id)
    }

    /// The number of the next row drawn, the one at `path`.
    pub(super) fn row_id(&mut self, path: Vec<usize>) -> u32 {
        self.rows.push(path);
        ROW + self.rows.len() as u32 - 1
    }

    /// The taskbar program has not answered yet: nothing is clicked on what it said before.
    pub(super) fn waits(&self) -> bool {
        self.pending
    }

    /// It does not answer (closed): its rows are not here.
    pub(super) fn unanswered(&self) -> bool {
        self.data.is_none() && !self.pending && self.retries == 0
    }

    pub(super) fn ask_again(&mut self) {
        self.asked = false;
    }

    pub(super) fn item(&self, path: &[usize]) -> Option<&Item> {
        let mut item = self.data.as_ref()?.children.get(self.page)?;
        for &i in path {
            item = item.children.get(i)?;
        }
        Some(item)
    }
}

impl Dash {
    /// The rows of the add-ons' page, asked of the taskbar program once when the page opens: asked
    /// at every drawing, a closed one kept the window drawing itself.
    pub(super) fn request_addon_rows(&mut self) {
        if !std::mem::replace(&mut self.prefs.asked, true) {
            self.request_preferences(READ);
        }
    }

    pub(super) fn open_preferences(&mut self, target: HWND, filter: u32) {
        self.close_lab();
        self.overview.open = false;
        self.addons_open = false;
        if !self.settings_open {
            self.toggle_settings();
        }
        self.close_choice();
        let (page, filter) = match filter {
            0 => (0, 0),
            OPEN_REQUEST => (REQUEST_PAGE, 0),
            OPEN_FEEDBACK => (FEEDBACK_PAGE, 0),
            device => (3, device),
        };
        self.prefs = State { target, filter, page, ..Default::default() };
        self.request_preferences(READ);
    }

    /// The answer to `changed`.
    pub(super) fn refresh_preferences(&mut self) {
        if (self.settings_open || self.addons_open) && self.prefs.data.is_some() {
            self.prefs.stale = self.prefs.pending;
            self.request_preferences(READ);
        }
    }

    fn request_preferences(&mut self, token: u32) {
        if self.prefs.pending || token == 0 {
            return;
        }
        // BatteryHub was replaced under the open window: the new taskbar program does not answer
        // this old one, whose settings stayed at "Loading...". The new window takes its place.
        if !self.hwnd.0.is_null() && !runs_this_file(std::process::id()) {
            open_at(self.prefs.target, self.prefs.filter, None);
            let _ = unsafe { PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            return;
        }
        self.prefs.request = token;
        self.prefs.pending = !self.hwnd.0.is_null()
            && taskbar_window().filter(|h| same_build(*h)).is_some_and(|main| unsafe {
                if token != READ {
                    let mut pid = 0;
                    GetWindowThreadProcessId(main, Some(&mut pid));
                    let _ = AllowSetForegroundWindow(pid);
                }
                PostMessageW(Some(main), REQUEST, WPARAM(self.hwnd.0 as usize), LPARAM(self.prefs.target.0 as isize)).is_ok()
            });
        if !self.prefs.pending {
            self.prefs.request = 0;
            self.prefs.data = None;
        }
        // An answer that never comes, or a taskbar that is not there yet, is asked again (a few times).
        if !self.hwnd.0.is_null() && self.prefs.retries < RETRIES {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_RETRY, if self.prefs.pending { 2500 } else { 800 }, None);
            }
        }
        self.invalidate();
    }

    pub(super) fn receive_preferences(&mut self, mut bytes: &[u8]) {
        // The add-ons page shows the Components add-on's settings too.
        if !(self.settings_open || self.addons_open) || !self.prefs.pending {
            return;
        }
        self.prefs.pending = false;
        self.prefs.request = 0;
        // A refresh can add, remove or move devices. Keep a folder attached to
        // its device key, never to the row that happens to replace it.
        let previous = self.prefs.item(&self.prefs.path).map(|p| p.title.clone());
        if matches!(self.prefs.page, ADDONS | 3)
            && let Some(device) = self.prefs.path.get(..self.prefs.device_depth())
        {
            self.prefs.filter = self.prefs.item(device).map_or(0, |p| p.token);
        }
        self.prefs.data = Item::decode(&mut bytes, 0).filter(|m| bytes.is_empty() && m.children.len() == APPEARANCE);
        if self.prefs.data.is_some() {
            self.prefs.retries = 0;
        } else if self.prefs.retries < RETRIES && !self.hwnd.0.is_null() {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_RETRY, 800, None);
            }
        }
        if let Some(model) = &self.prefs.data {
            if !self.hwnd.0.is_null() && model.title != crate::i18n::current() {
                crate::i18n::set_language(&model.title);
            }
            if matches!(self.prefs.page, ADDONS | 3) && self.prefs.filter != 0 {
                let key = self.prefs.filter;
                let within = |groups: &[Item]| groups.iter().enumerate().find_map(|(g, group)| Some(vec![g, group.children.iter().position(|row| row.token == key)?]));
                let device = model.children.get(3).and_then(|page| within(&page.children)).map(|at| (3, at));
                let found = device.or_else(|| {
                    let addons = model.children.get(ADDONS)?.children.iter().enumerate();
                    addons.filter_map(|(k, addon)| Some([vec![k], within(&addon.children)?].concat())).next().map(|at| (ADDONS, at))
                });
                self.prefs.filter = 0;
                if let Some((page, at)) = found {
                    let keep = self.prefs.path.len().min(at.len());
                    self.prefs.path.splice(..keep, at);
                    self.prefs.page = page;
                    // An add-on's reading: its settings are on that add-on's page.
                    let of = self.prefs.data.as_ref().and_then(|m| Some(m.children.get(ADDONS)?.children.get(*self.prefs.path.first()?)?.title.clone()));
                    if page == ADDONS && self.settings_open && let Some(id) = of {
                        let prefs = State { asked: true, ..std::mem::take(&mut self.prefs) };
                        super::addons_page::show(self, super::addons_page::tab_of(&id));
                        self.prefs = prefs;
                    }
                } else {
                    self.prefs.path.clear();
                }
            }
        }
        let depth = if matches!(self.prefs.page, ADDONS | 3) { self.prefs.device_depth() } else { 1 };
        let same = self.prefs.item(&self.prefs.path).map(|p| &p.title) == previous.as_ref();
        if self.prefs.path.len() > depth && !same {
            self.prefs.path.truncate(depth);
        } else if self.prefs.page == ADDONS && self.prefs.path.len() == depth && !same && self.prefs.item(&self.prefs.path).is_some_and(|p| p.token == 0) {
            // A folder of an add-on that is no device (its position), and no longer the same one.
            self.prefs.path.clear();
        }
        if self.prefs.item(&self.prefs.path).is_none() {
            self.prefs.path.clear();
        }
        self.hits.clear();
        self.invalidate();
        if std::mem::take(&mut self.prefs.stale) {
            self.request_preferences(READ);
        }
    }

    pub(super) fn retry_preferences(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_RETRY);
        }
        if (self.settings_open || self.addons_open) && self.prefs.data.is_none() && self.prefs.retries < RETRIES {
            // No answer to the last request: it is given up, and asked again.
            self.prefs.pending = false;
            self.prefs.retries += 1;
            self.request_preferences(READ);
        }
    }

    pub(super) fn preference_scroll(&mut self, by: i32) {
        let scroll = self.prefs.scroll.saturating_add(by).clamp(0, self.prefs.max);
        if self.prefs.scroll != scroll {
            self.prefs.scroll = scroll;
            self.hits.clear();
            self.hover = None;
            self.invalidate();
        }
    }

    pub(super) fn preference_back(&mut self) -> bool {
        if self.prefs.path.pop().is_none() {
            return false;
        }
        // A row sits in a titled group of its page: the group is not a page of its own.
        while !self.prefs.path.is_empty() && self.prefs.item(&self.prefs.path).is_none_or(|i| i.kind == Kind::Group) {
            self.prefs.path.pop();
        }
        self.prefs.scroll = 0;
        self.hits.clear();
        self.invalidate();
        true
    }

    pub(super) fn preference_click(&mut self, id: u32) {
        if (NAV..NAV + PAGES).contains(&id) {
            self.prefs.page = (id - NAV) as usize;
            self.prefs.filter = 0;
            self.prefs.path.clear();
            self.prefs.scroll = 0;
        } else if (AVATAR..AVATAR + 4).contains(&id) {
            let before = self.prefs.avatars;
            self.prefs.avatars = avatar_step(before, (id - AVATAR) as usize);
            self.prefs.thanks = (self.prefs.avatars == 4 && before != 4).then(std::time::Instant::now);
            if self.prefs.thanks.is_some() {
                self.start_anim();
            }
        } else if id == CONTRIBUTORS {
            let url = format!("https://github.com/{}/graphs/contributors", crate::update::REPO);
            crate::addons::open("explorer.exe", std::path::Path::new(&url));
        } else if matches!(id, GITHUB | S1XRR | NER0NCH | SITE | SUPPORT | DISCORD) {
            let url = match id {
                GITHUB => w!("https://github.com/ferloom"),
                S1XRR => w!("https://github.com/s1xrr"),
                NER0NCH => w!("https://github.com/ner0nch"),
                SITE => w!("https://ferloom.lol/batteryhub/"),
                SUPPORT => w!("https://ferloom.lol/donate"),
                _ => w!("https://discord.gg/aVp2E7a9tb"),
            };
            unsafe {
                windows::Win32::UI::Shell::ShellExecuteW(Some(self.hwnd), w!("open"), url, None, None, SW_SHOWNORMAL);
            }
        } else if id == UP {
            self.preference_back();
        } else if id == RETRY {
            // A restarted tray may never answer the previous request. A
            // manual retry always asks for a fresh read, never another write.
            self.prefs.pending = false;
            self.prefs.retries = 0;
            self.request_preferences(READ);
        } else if let Some(path) = self.prefs.rows.get(id.saturating_sub(ROW) as usize).cloned()
            && let Some(item) = self.prefs.item(&path)
            && !item.disabled
            && !self.prefs.pending
        {
            match item.kind {
                Kind::Folder => {
                    self.prefs.path = path;
                    self.prefs.scroll = 0;
                }
                Kind::Select => {
                    let choices: Vec<_> = item.children.iter().filter(|v| !v.disabled && v.token > 1).collect();
                    let selected = choices.iter().position(|v| v.checked);
                    let labels = choices.iter().map(|v| (v.title.clone(), None)).collect();
                    self.prefs.options = choices.iter().map(|v| v.token).collect();
                    self.open_choice(choices::Chosen::Preference, id, labels, selected);
                }
                _ => self.request_preferences(item.token),
            }
        }
        self.hover = None;
        self.hits.clear();
        self.invalidate();
    }

    pub(super) fn choose_preference(&mut self, i: usize) {
        self.close_choice();
        if let Some(&token) = self.prefs.options.get(i) {
            self.request_preferences(token);
        }
    }
}

const SYSTEM_PAGE: usize = 4;
/// What the mouse and the keys do on the widgets, each with how.
const SHORTCUT_TIPS: [(&str, &str); 6] = [
    (
        n_("Drag a widget: move it along the taskbar"),
        n_("Hold the left button on a widget and move the mouse along the taskbar. Let go where it should stay."),
    ),
    (
        n_("Drag a widget away from the taskbar: it becomes a floating widget"),
        n_("Pull it onto the desktop and let go anywhere. To put it back, drag it onto the taskbar, or right-click it and choose \"Return to the taskbar\"."),
    ),
    (
        n_("Drag one device away: only that device comes out"),
        n_("For a widget that shows several devices: the one you drag gets a place of its own, the others stay."),
    ),
    (
        n_("Ctrl + drag a device: its whole widget comes with it"),
        n_("Hold Ctrl while you drag: all devices of the widget move together instead of just one."),
    ),
    (
        n_("Ctrl + scroll over an add-on's widget: its volume, where it has one"),
        n_("Rest the mouse on the widget, hold Ctrl and turn the wheel: up is louder, down is quieter. Another key, or none, can be chosen in the add-on's settings."),
    ),
    (
        n_("Keyboard shortcuts of the add-ons: Add-ons, the add-on's tab"),
        n_("They work in every program, without clicking the widget first. You choose the keys there."),
    ),
];

// Shared with the taskbar builder. Keep the labels in the translation catalogue.
pub const STYLE_NAMES: [&str; 5] = [n_("In line"), n_("Rings"), n_("Bars"), n_("Stacked"), n_("Icon only")];
pub const STYLE_LABEL: &str = n_("Indicator style");
pub const ICONS_LABEL: &str = n_("Icons");

/// What stands at the right of a row of settings.
pub(super) enum Control {
    Switch(bool),
    /// The value now; a click opens a list or goes to the next one.
    Value(String),
    /// Keys to press; `true`: they are being waited for.
    Keys(String, bool),
    /// A page of its own.
    Open,
    /// One of several, chosen or not.
    Pick(bool),
    /// Something is done at a click.
    Act,
    /// A value with a button for less and one for more, each clickable or not.
    Step(String, bool, bool),
    Words,
}

impl Control {
    pub(super) fn of(item: &Item) -> Self {
        let value = || item.children.iter().find(|c| c.checked).map_or("\u{2014}".to_owned(), |c| c.title.clone());
        match item.kind {
            Kind::Toggle => Self::Switch(item.checked),
            Kind::Select => Self::Value(value()),
            Kind::Step => Self::Step(value(), item.children.first().is_some_and(|c| c.token > 1), item.children.get(1).is_some_and(|c| c.token > 1)),
            Kind::Folder | Kind::Group => Self::Open,
            _ if item.checked => Self::Pick(true),
            _ if item.disabled => Self::Words,
            _ => Self::Act,
        }
    }

    /// The icon of a row that names none.
    pub(super) fn glyph(&self) -> char {
        match self {
            Self::Switch(_) => '\u{E9E9}',
            Self::Open => '\u{E8B7}',
            Self::Keys(..) => '\u{E765}',
            _ => '\u{E8A1}',
        }
    }
}

/// How a row of settings is laid out in a width.
pub(super) struct Fit {
    pub(super) h: i32,
    /// The value goes under the name: beside it one of the two would be cut.
    below: bool,
    title_h: i32,
}

/// The colours of the rows' icons, one for each group of a page: blue, green, violet, amber, pink
/// and teal.
pub(super) fn hue(group: usize) -> COLORREF {
    COLORREF([0x00FF_A34A, 0x0078_C850, 0x00F0_8AA8, 0x0038_A8F0, 0x00B0_78F0, 0x00C8_BE4A][group % 6])
}

impl Dash {
    pub(super) fn fit_row(&mut self, b: &mut Buffer, w: i32, title: &str, control: &Control, least: i32) -> Fit {
        let px = |v: f32| (v * self.s).round() as i32;
        let (text, strong) = (self.fonts.get(px(14.0), 500, Face::Text), self.fonts.get(px(13.0), 600, Face::Text));
        let room = w - px(52.0) - px(16.0);
        let taken = |width: i32| if width == 0 { 0 } else { width + px(12.0) };
        let (value, fixed) = match control {
            Control::Switch(_) => (0, px(36.0)),
            Control::Value(v) => (b.measure(v, strong).cx, px(20.0)),
            Control::Keys(v, _) => (b.measure(v, strong).cx + px(22.0), 0),
            Control::Step(v, ..) => (b.measure(v, strong).cx.max(px(44.0)), px(76.0)),
            Control::Words => (0, 0),
            _ => (0, px(17.0)),
        };
        let name = b.measure(title, text).cx;
        let below = matches!(control, Control::Value(_) | Control::Keys(..)) && name + taken(value + fixed) > room;
        let beside = match control {
            Control::Keys(..) if below => 0,
            _ if below => fixed,
            _ => value + fixed,
        };
        // As big as ever, on as many lines as it takes.
        let title_h = b.wrapped_height(title, text, (room - taken(beside)).max(px(40.0)));
        let rest = if below { px(if matches!(control, Control::Keys(..)) { 30.0 } else { 20.0 }) } else { 0 };
        Fit { h: least.max(title_h + rest + px(18.0)), below, title_h }
    }

    /// One row of settings in `r`; where its buttons for less and more are, when it has them.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_row(&mut self, b: &mut Buffer, r: RECT, fit: &Fit, (glyph, hue): (char, COLORREF), title: &str, control: &Control, disabled: bool, hover: bool) -> Option<[RECT; 2]> {
        let s = self.s;
        let px = |v: f32| (v * s).round() as i32;
        let t = self.theme;
        let line = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
        let icons = self.fonts.get(px(14.0), 400, Face::Icons);
        let arrow = self.fonts.get(px(11.0), 400, Face::Icons);
        let text = self.fonts.get(px(14.0), 500, Face::Text);
        let strong = self.fonts.get(px(13.0), 600, Face::Text);
        let c = if disabled { t.faint } else { t.text };
        if hover && !matches!(control, Control::Words | Control::Step(..)) {
            b.rrect((r.left + px(3.0)) as f32, (r.top + px(3.0)) as f32, (r.right - r.left - px(6.0)) as f32, (r.bottom - r.top - px(6.0)) as f32, 9.0 * s, t.card_hover, 1.0);
        }
        let cy = (r.top + r.bottom) / 2;
        let tile = rect(r.left + px(12.0), cy - px(14.0), px(28.0), px(28.0));
        let hue = if disabled { t.faint } else { hue };
        b.rrect(tile.left as f32, tile.top as f32, 28.0 * s, 28.0 * s, 8.0 * s, gui::mix(t.card, hue, 0.2), 1.0);
        b.text(&glyph.to_string(), icons, gui::mix(hue, t.text, if t.dark { 0.15 } else { 0.5 }), tile, DT_CENTER | line);
        let (left, right) = (r.left + px(52.0), r.right - px(16.0));
        let mut end = right;
        let mut buttons = None;
        let mut below = String::new();
        match control {
            Control::Switch(on) => {
                let mut theme = t;
                if disabled {
                    theme.accent = t.faint;
                }
                controls::switch(b, &theme, (right - px(36.0)) as f32, (cy - px(10.0)) as f32, 36.0 * s, 20.0 * s, *on, hover);
                end -= px(48.0);
            }
            Control::Value(v) => {
                b.text("\u{E70D}", arrow, t.dim, RECT { left: right - px(13.0), right, ..r }, DT_CENTER | line);
                end -= px(20.0);
                if fit.below {
                    below.clone_from(v);
                } else {
                    let w = b.measure(v, strong).cx;
                    b.text(v, strong, if disabled { t.faint } else { t.hot }, RECT { left: end - w - px(2.0), right: end, ..r }, DT_RIGHT | line);
                    end -= w;
                }
                end -= px(12.0);
            }
            Control::Keys(v, asking) => {
                let w = (b.measure(v, strong).cx + px(22.0)).min(right - left);
                let top = if fit.below { cy + (fit.title_h + px(30.0)) / 2 - px(26.0) } else { cy - px(13.0) };
                let at = if fit.below { left } else { right - w };
                b.card(at as f32, top as f32, w as f32, 26.0 * s, 7.0 * s, if *asking { gui::mix(t.card, t.hot, 0.2) } else { t.button }, if *asking { t.hot } else { t.stroke });
                b.text(v, strong, if *asking { t.hot } else { c }, rect(at + px(8.0), top, w - px(16.0), px(26.0)), DT_CENTER | line);
                if !fit.below {
                    end -= w + px(12.0);
                }
            }
            Control::Step(v, less, more) => {
                let w = b.measure(v, strong).cx.max(px(44.0));
                let button = |x: i32| rect(x, cy - px(14.0), px(28.0), px(28.0));
                let (minus, plus) = (button(right - px(66.0) - w - px(6.0)), button(right - px(28.0)));
                for (b_, sign, on) in [(minus, "\u{E738}", *less), (plus, "\u{E710}", *more)] {
                    b.rrect(b_.left as f32, b_.top as f32, 28.0 * s, 28.0 * s, 8.0 * s, if hover && on { t.button_hover } else { t.button }, if on { 1.0 } else { 0.5 });
                    b.text(sign, arrow, if on { t.text } else { t.faint }, b_, DT_CENTER | line);
                }
                b.text(v, strong, if disabled { t.faint } else { t.hot }, RECT { left: minus.right, right: plus.left, ..r }, DT_CENTER | line);
                buttons = Some([minus, plus]);
                end = minus.left - px(12.0);
            }
            Control::Open | Control::Pick(_) | Control::Act => {
                let (sign, c) = match control {
                    Control::Open => ("\u{E76C}", t.dim),
                    Control::Pick(true) => ("\u{E73E}", t.hot),
                    Control::Pick(false) => ("", t.dim),
                    _ => ("", t.dim),
                };
                b.text(sign, arrow, c, RECT { left: right - px(17.0), right, ..r }, DT_CENTER | line);
                end -= px(29.0);
            }
            Control::Words => {}
        }
        let under = if !fit.below { 0 } else if below.is_empty() { px(30.0) } else { px(20.0) };
        let top = cy - (fit.title_h + under) / 2;
        b.text(title, text, c, RECT { left, top, right: end.max(left), bottom: top + fit.title_h }, DT_LEFT | DT_WORDBREAK);
        if !below.is_empty() {
            b.text(&below, strong, if disabled { t.faint } else { t.hot }, RECT { left, top: top + fit.title_h, right: end, bottom: top + fit.title_h + px(20.0) }, DT_LEFT | line);
        }
        buttons
    }

    pub(super) fn draw_preferences(&mut self, b: &mut Buffer, w: i32, h: i32) {
        let s = self.s;
        let px = |v: f32| (v * s).round() as i32;
        let t = self.theme;
        let top = px(Shell::DEVICES_TOP);
        let side = px(228.0).min(w / 4);
        let inset = px(30.0).min(w / 22);
        let line = DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
        let label = self.fonts.get(px(14.0), 600, Face::Text);
        let small = self.fonts.get(px(12.0), 400, Face::Text);
        let icon = self.fonts.get(px(16.0), 400, Face::Icons);
        let main = rect(side, top, w - side, h - top);
        self.panel = main;
        self.motion.settings = Some(rect(0, top, w, h - top));
        self.hits.add(main, ID_PREFS_BODY);
        b.fill(0, top - 1, w, 1, t.stroke);
        b.fill(0, top, side, h - top, gui::mix(t.panel, t.bg, 0.48));
        b.fill(side, top, w - side, h - top, t.panel);
        b.fill(side, top, 1, h - top, t.stroke);
        let pages = [
            (tr("Widget"), "\u{E8A1}"),
            (tr("Taskbar"), "\u{E7F4}"),
            // The add-ons have their own page (addons_page.rs).
            (String::new(), ""),
            (tr("My devices"), "\u{E962}"),
            (tr("System"), "\u{E9E9}"),
            (tr("Appearance"), "\u{E790}"),
            (tr("Request a device"), "\u{E710}"),
            (tr("Send feedback"), "\u{E8BD}"),
            (tr("Authors"), "\u{E716}"),
        ];
        for (row, (i, (name, glyph))) in pages.iter().enumerate().filter(|p| p.0 != ADDONS).enumerate() {
            let id = NAV + i as u32;
            let selected = self.prefs.page == i;
            let y = top + px(22.0) + row as i32 * px(48.0);
            let r = rect(px(12.0), y, side - px(24.0), px(43.0));
            let hover = self.hover == Some(id);
            if selected || hover {
                b.rrect(
                    r.left as f32,
                    y as f32,
                    (r.right - r.left) as f32,
                    (r.bottom - y) as f32,
                    10.0 * s,
                    if selected { t.button_hover } else { t.button },
                    1.0,
                );
            }
            if selected {
                b.rrect(r.left as f32, (y + px(13.0)) as f32, 3.0 * s, 17.0 * s, 1.5 * s, t.hot, 1.0);
            }
            let c = if selected || hover { t.text } else { t.dim };
            b.text(glyph, icon, c, rect(px(25.0), y, px(21.0), px(43.0)), DT_CENTER | line);
            b.text(name, label, c, RECT { left: px(56.0), right: r.right - px(8.0), ..r }, DT_LEFT | line);
            self.hits.add(r, id);
        }
        let y = top + px(22.0) + (PAGES - 1) as i32 * px(48.0) + px(6.0);
        if y + px(38.0) <= h {
            let r = rect(px(12.0), y, side - px(24.0), px(38.0));
            let blue = COLORREF(if self.hover == Some(DISCORD) { 0x00E2_5247 } else { 0x00F2_6558 });
            b.rrect(r.left as f32, y as f32, (r.right - r.left) as f32, 38.0 * s, 10.0 * s, blue, 1.0);
            b.text("\u{E8F2}", icon, COLORREF(0x00FF_FFFF), rect(px(25.0), y, px(21.0), px(38.0)), DT_CENTER | line);
            b.text("Discord", label, COLORREF(0x00FF_FFFF), RECT { left: px(56.0), right: r.right - px(8.0), ..r }, DT_LEFT | line);
            self.hits.add(r, DISCORD);
        }
        let bottom = h - px(75.0);
        if bottom > y + px(46.0) {
            b.fill(px(17.0), bottom, side - px(34.0), 1, t.stroke);
            draw_outline(b, &CHARGING_BATTERY_ICON, 26.0 * s, bottom as f32 + 25.0 * s, 22.0 * s, 1.9, t.hot);
            b.text("BatteryHub", label, t.text, rect(px(58.0), bottom + px(15.0), side - px(64.0), px(22.0)), DT_LEFT | line);
            b.text(&format!("v{}", crate::install::build_text()), small, t.dim, rect(px(58.0), bottom + px(37.0), side - px(64.0), px(18.0)), DT_LEFT | line);
        }
        let x = side + inset;
        let width = w - x - inset;
        let nested = !self.prefs.path.is_empty();
        let name = self.prefs.item(&self.prefs.path).map(|p| &p.title).unwrap_or(&pages[self.prefs.page].0).clone();
        let title = self.fonts.get(px(22.0), 600, Face::Text);
        let head = rect(x, top + px(18.0), width, px(36.0));
        if nested {
            b.text("\u{E72B}", icon, if self.hover == Some(UP) { t.hot } else { t.dim }, rect(x, head.top, px(24.0), px(36.0)), DT_CENTER | line);
            self.hits.add(RECT { right: x + px(36.0), ..head }, UP);
        }
        b.text(&name, title, t.text, RECT { left: x + if nested { px(36.0) } else { 0 }, right: head.right - px(45.0), ..head }, DT_LEFT | line);
        self.prefs.rows.clear();
        let y = top + px(65.0);
        if self.prefs.page == APPEARANCE {
            self.prefs.max = 0;
            self.draw_appearance(b, x, y, width);
            return;
        }
        if self.prefs.page == REQUEST_PAGE || self.prefs.page == FEEDBACK_PAGE {
            self.prefs.max = 0;
            return;
        }
        if self.prefs.page == AUTHORS {
            self.prefs.max = 0;
            self.draw_authors(b, x, y, width);
            return;
        }
        let refresh = rect(head.right - px(36.0), head.top, px(36.0), px(36.0));
        // When it could not load, the button says so: coloured, with its name beside it.
        let failed = self.prefs.data.is_none() && !self.prefs.pending && self.prefs.retries >= RETRIES;
        if failed {
            b.text(&tr("Refresh"), label, t.hot, rect(refresh.left - px(90.0), head.top, px(88.0), px(36.0)), DT_RIGHT | line);
            self.hits.add(rect(refresh.left - px(90.0), head.top, px(90.0), px(36.0)), RETRY);
        }
        b.text(
            if self.prefs.pending { "\u{E895}" } else { "\u{E72C}" },
            icon,
            if failed || self.hover == Some(RETRY) { t.hot } else { t.dim },
            refresh,
            DT_CENTER | line,
        );
        self.hits.add(refresh, RETRY);
        let Some(section) = self.prefs.item(&self.prefs.path) else {
            let msg = if self.prefs.pending || (1..RETRIES).contains(&self.prefs.retries) { tr("Loading...") } else { tr("Settings unavailable. Click Refresh to retry.") };
            b.text(&msg, label, t.dim, rect(x, y, width, px(54.0)), DT_LEFT | line);
            return;
        };
        let mut path = self.prefs.path.clone();
        let groups = if section.children.iter().any(|c| matches!(c.kind, Kind::Group | Kind::Preview)) {
            section.children.clone()
        } else {
            vec![Item::new(Kind::Group, String::new(), section.children.clone())]
        };
        let vh = (h - y - px(14.0)).max(1);
        if width <= 0 {
            return;
        }
        let mut out = match self.prefs.buffer.take().filter(|v| v.size() == (width, vh)).or_else(|| Buffer::new(width, vh)) {
            Some(v) => v,
            None => return,
        };
        out.clear(t.panel);
        // Fit all widget controls at the regular window height. A shorter
        // window scrolls rather than shrinking the click targets further.
        let row_h = if self.prefs.page == 0 { ((vh - px(208.0)) / 10).clamp(px(39.0), px(46.0)) } else { px(45.0) };
        let heading = self.fonts.get(px(13.0), 600, Face::Text);
        let fits: Vec<Vec<Fit>> = groups.iter().map(|g| if g.kind == Kind::Preview { vec![] } else { g.children.iter().map(|i| self.fit_row(&mut out, width, &i.title, &Control::of(i), row_h)).collect() }).collect();
        let body_h = |g: usize| if groups[g].kind == Kind::Preview { px(88.0) } else { fits[g].iter().map(|f| f.h).sum() };
        let group_h = |g: usize| body_h(g) + if groups[g].title.is_empty() { 0 } else { px(28.0) };
        // The System page ends with what the mouse and the keys do on the widgets.
        // The add-ons' keyboard shortcuts too, as set, with what each does.
        let tips: Vec<(String, String)> = if self.prefs.page == SYSTEM_PAGE && !nested {
            let actions = crate::addons::actions();
            let set: Vec<String> = (0..actions.len()).filter(|&a| crate::addons::shortcut(a) != 0).map(|a| format!("{}: {}", super::addons_page::keys_text(crate::addons::shortcut(a)), tr(&actions[a].name))).collect();
            SHORTCUT_TIPS.iter().map(|t| (tr(t.0), tr(t.1))).chain(set.into_iter().map(|t| (t, String::new()))).collect()
        } else {
            Vec::new()
        };
        let bold = self.fonts.get(px(13.0), 600, Face::Text);
        // The height of each tip's own line and of what is said under it.
        let sizes: Vec<(i32, i32)> = tips.iter().map(|(tip, how)| (out.wrapped_height(tip, bold, width - px(32.0)), if how.is_empty() { 0 } else { px(2.0) + out.wrapped_height(how, small, width - px(32.0)) })).collect();
        let tips_card: i32 = sizes.iter().map(|(a, b)| a + b + px(14.0)).sum::<i32>() + px(8.0);
        let tips_h = if tips.is_empty() { 0 } else { px(28.0) + tips_card + px(15.0) };
        let total = ((0..groups.len()).filter(|&g| !groups[g].children.is_empty()).map(|g| group_h(g) + px(15.0)).sum::<i32>() + tips_h - px(15.0)).max(0);
        self.prefs.max = (total - vh).max(0);
        self.prefs.scroll = self.prefs.scroll.min(self.prefs.max);
        let mut cy = -self.prefs.scroll;
        for (group_index, group) in groups.iter().enumerate() {
            if group.children.is_empty() {
                continue;
            }
            let titled = !group.title.is_empty();
            if titled {
                out.text(&group.title, heading, t.dim, rect(px(2.0), cy, width, px(21.0)), DT_LEFT | line);
                cy += px(28.0);
                path.push(group_index);
            }
            let preview = group.kind == Kind::Preview;
            let count = group.children.len() as i32;
            let height = body_h(group_index);
            let mut row_y = cy;
            if !preview {
                out.card(0.0, cy as f32, width as f32, height as f32, 12.0 * s, t.card, t.stroke);
            }
            for (i, item) in group.children.iter().enumerate() {
                let idx = i as i32;
                let id = ROW + self.prefs.rows.len() as u32;
                path.push(i);
                self.prefs.rows.push(path.clone());
                path.pop();
                let gap = px(9.0);
                let r = if preview {
                    let col = |i| (width + gap) * i / count;
                    rect(col(idx), cy, col(idx + 1) - col(idx) - gap, height)
                } else {
                    let h = fits[group_index][i].h;
                    row_y += h;
                    rect(0, row_y - h, width, h)
                };
                let steps = (item.kind == Kind::Step).then(|| [0, 1].map(|n| self.prefs.row_id([&path[..], &[i, n]].concat())));
                if r.bottom <= 0 || r.top >= vh {
                    continue;
                }
                let hover = self.hover == Some(id) && !item.disabled;
                if !item.disabled && !self.prefs.pending && id < ID_CHOICE_SHIELD {
                    let clipped = RECT { top: r.top.max(0), bottom: r.bottom.min(vh), ..r };
                    self.hits.add(gui::offset(clipped, x, y), id);
                }
                if preview {
                    self.style_sample(&mut out, r, item, i, hover);
                } else {
                    if i != 0 {
                        out.fill(px(52.0), r.top, width - px(68.0), 1, t.stroke);
                    }
                    let control = Control::of(item);
                    let glyph = item.glyph.unwrap_or(control.glyph());
                    let over = hover || steps.is_some_and(|s| s.iter().any(|&id| self.hover == Some(id)));
                    let buttons = self.draw_row(&mut out, r, &fits[group_index][i], (glyph, hue(group_index)), &item.title, &control, item.disabled, over);
                    for (b, id) in buttons.into_iter().flatten().zip(steps.into_iter().flatten()) {
                        if !self.prefs.pending && b.top >= 0 && b.bottom <= vh {
                            self.hits.add(gui::offset(b, x, y), id);
                        }
                    }
                }
            }
            if titled {
                path.pop();
            }
            cy += height + px(15.0);
        }
        if !tips.is_empty() {
            out.text(&tr("Shortcuts"), heading, t.dim, rect(px(2.0), cy, width, px(21.0)), DT_LEFT | line);
            cy += px(28.0);
            out.card(0.0, cy as f32, width as f32, tips_card as f32, 12.0 * s, t.card, t.stroke);
            let mut at = cy + px(11.0);
            for ((tip, how), (tip_h, how_h)) in tips.iter().zip(sizes) {
                out.text(tip, bold, t.text, rect(px(16.0), at, width - px(32.0), tip_h), DT_LEFT | DT_WORDBREAK);
                out.text(how, small, t.dim, rect(px(16.0), at + tip_h + px(2.0), width - px(32.0), how_h), DT_LEFT | DT_WORDBREAK);
                at += tip_h + how_h + px(14.0);
            }
        }
        b.draw_part(&out, (0, 0), rect(x, y, width, vh), 1.0);
        self.prefs.buffer = Some(out);
        if self.prefs.max > 0 {
            let thumb = (vh * vh / total).max(px(30.0));
            let offset = self.prefs.scroll * (vh - thumb) / self.prefs.max;
            b.rrect((w - px(12.0)) as f32, (y + offset) as f32, 4.0 * s, thumb as f32, 2.0 * s, t.dim, 0.5);
        }
    }

    /// Where the request or feedback form goes while its page is open.
    pub(super) fn embedded_form(&self, w: i32, h: i32) -> Option<(RECT, bool, crate::report_window::Skin)> {
        if !self.settings_open || !matches!(self.prefs.page, REQUEST_PAGE | FEEDBACK_PAGE) {
            return None;
        }
        let px = |v: f32| (v * self.s).round() as i32;
        let top = px(Shell::DEVICES_TOP);
        let left = px(228.0).min(w / 4) + px(30.0).min(w / 22);
        let r = RECT { left, top: top + px(72.0), right: (left + px(600.0)).min(w - px(12.0)), bottom: h - px(8.0) };
        let t = self.theme;
        let skin = crate::report_window::Skin { dark: t.dark, bg: t.panel.0, field: t.card.0, stroke: t.stroke.0, text: t.text.0, dim: t.dim.0, accent: t.hot.0, on_accent: t.on_accent.0 };
        (r.right > r.left && r.bottom > r.top).then_some((r, self.prefs.page == FEEDBACK_PAGE, skin))
    }

    /// The thank-you is on its way in: one more picture.
    pub(super) fn thanks_step(&mut self) -> bool {
        let busy = self.prefs.thanks.is_some_and(|at| at.elapsed().as_secs_f32() < 0.75);
        if busy {
            self.dirty = true;
        }
        busy
    }

    fn draw_authors(&mut self, b: &mut Buffer, x: i32, mut y: i32, width: i32) {
        let s = self.s;
        let px = |v: f32| (v * s).round() as i32;
        let t = self.theme;
        let line = DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
        let letter = self.fonts.get(px(20.0), 600, Face::Text);
        let name_f = self.fonts.get(px(16.0), 600, Face::Text);
        let role_f = self.fonts.get(px(13.0), 400, Face::Text);
        // The website, first and in the accent's colour.
        let hover = self.hover == Some(SITE);
        b.card(x as f32, y as f32, width as f32, 72.0 * s, 14.0 * s, gui::mix(t.card, t.hot, if hover { 0.26 } else { 0.16 }), t.hot);
        b.rrect(x as f32 + 16.0 * s, y as f32 + 14.0 * s, 44.0 * s, 44.0 * s, 12.0 * s, t.hot, 1.0);
        draw_outline(b, &CHARGING_BATTERY_ICON, x as f32 + 26.0 * s, y as f32 + 24.0 * s, 24.0 * s, 2.0, t.on_accent);
        b.text(&tr("Go to the BatteryHub website"), name_f, t.text, rect(x + px(76.0), y + px(13.0), width - px(126.0), px(24.0)), DT_LEFT | line);
        b.text("ferloom.lol/batteryhub", role_f, t.hot, rect(x + px(76.0), y + px(37.0), width - px(126.0), px(20.0)), DT_LEFT | line);
        b.text("\u{2197}", letter, t.hot, rect(x + width - px(50.0), y, px(34.0), px(72.0)), DT_CENTER | line);
        self.hits.add(rect(x, y, width, px(72.0)), SITE);
        y += px(82.0);
        let people = [
            ("F", "ferloom", tr("Main creator and developer"), Some(GITHUB)),
            ("S", "s1xrr", tr("UI creator, helps develop device support"), Some(S1XRR)),
            ("N", "ner0nch", tr("UI creator, helps develop device support"), Some(NER0NCH)),
            ("C", "Claude", tr("AI developer (Anthropic)"), None),
        ];
        // Two beside each other where they fit, all as tall as the longest role needs.
        let cols = if width > px(440.0) { 2 } else { 1 };
        let gap = px(10.0);
        let cw = (width - (cols - 1) * gap) / cols;
        let role_w = cw - px(96.0);
        let role_h = people.iter().map(|p| b.wrapped_height(&p.2, role_f, role_w)).max().unwrap_or(0);
        let ch = (role_h + px(48.0)).max(px(72.0));
        for (n, (initial, name, role, link)) in people.into_iter().enumerate() {
            let (cx, cy) = (x + n as i32 % cols * (cw + gap), y + n as i32 / cols * (ch + gap));
            let r = rect(cx, cy, cw, ch);
            let hover = link.is_some() && self.hover == link;
            b.card(cx as f32, cy as f32, cw as f32, ch as f32, 13.0 * s, if hover { t.card_hover } else { t.card }, t.stroke);
            let lit = n < self.prefs.avatars;
            let (own, middle) = (hue(n), cy as f32 + ch as f32 / 2.0);
            b.circle(cx as f32 + 42.0 * s, middle, 25.0 * s, own, 1.0);
            b.circle(cx as f32 + 42.0 * s, middle, 23.0 * s, gui::mix(t.card, own, if lit { 0.6 } else { 0.2 }), 1.0);
            b.text(initial, letter, if lit { t.text } else { own }, rect(cx + px(19.0), cy, px(46.0), ch), DT_CENTER | line);
            let top = cy + (ch - px(26.0) - role_h) / 2;
            b.text(name, name_f, t.text, rect(cx + px(80.0), top, role_w - px(24.0), px(24.0)), DT_LEFT | line);
            b.text(&role, role_f, t.dim, rect(cx + px(80.0), top + px(26.0), role_w, role_h), DT_LEFT | DT_WORDBREAK);
            if let Some(id) = link {
                b.text("\u{2197}", name_f, if hover { t.hot } else { t.dim }, rect(r.right - px(38.0), top, px(24.0), px(24.0)), DT_CENTER | line);
                self.hits.add(r, id);
            }
            self.hits.add(rect(cx + px(16.0), cy + (ch - px(52.0)) / 2, px(52.0), px(52.0)), AVATAR + n as u32);
        }
        y += (4 / cols) * (ch + gap);
        {
            let names = contributors(self.hwnd);
            let count = if names.is_empty() { CONTRIBUTORS_AT_BUILD } else { names.len() };
            let r = rect(x, y, width, px(76.0));
            let hover = self.hover == Some(CONTRIBUTORS);
            b.card(x as f32, y as f32, width as f32, 76.0 * s, 13.0 * s, if hover { t.card_hover } else { t.card }, t.stroke);
            b.circle(x as f32 + 42.0 * s, y as f32 + 38.0 * s, 23.0 * s, gui::mix(t.card, t.hot, 0.18), 1.0);
            b.text(&count.to_string(), name_f, t.hot, rect(x + px(19.0), y, px(46.0), px(76.0)), DT_CENTER | line);
            let title = trf("GitHub contributors: {count}", &[("count", &count.to_string())]);
            b.text(&title, name_f, t.text, rect(x + px(82.0), y + px(15.0), width - px(202.0), px(24.0)), DT_LEFT | line);
            let who = if names.is_empty() { tr("Everyone who helped build BatteryHub") } else { names.join(", ") };
            b.text(&who, role_f, t.dim, rect(x + px(82.0), y + px(39.0), width - px(98.0), px(20.0)), DT_LEFT | line);
            b.text("GitHub  \u{2197}", role_f, if hover { t.hot } else { t.dim }, rect(r.right - px(116.0), y + px(15.0), px(96.0), px(24.0)), DT_RIGHT | line);
            self.hits.add(r, CONTRIBUTORS);
            y += px(86.0);
        }
        let label = tr("Support the project");
        let f = self.fonts.get(px(14.0), 600, Face::Text);
        let r = rect(x, y + px(8.0), (b.measure(&label, f).cx + px(64.0)).min(width), px(44.0));
        let hover = self.hover == Some(SUPPORT);
        b.card(r.left as f32, r.top as f32, (r.right - r.left) as f32, 44.0 * s, 12.0 * s, gui::mix(t.card, t.hot, if hover { 0.28 } else { 0.16 }), t.hot);
        b.text(&format!("\u{2665}  {label}"), f, t.text, r, DT_CENTER | line);
        self.hits.add(r, SUPPORT);
        if self.prefs.avatars == 4 {
            let text = format!("\u{2665}  {}", tr("Thank you for using and supporting our software!"));
            // In from below, out of the panel's colour.
            let e = self.prefs.thanks.map_or(1.0, |at| gui::ease_out((at.elapsed().as_secs_f32() / 0.7).min(1.0)));
            let from = |c: COLORREF| gui::mix(t.panel, c, e);
            let box_ = rect(x, r.bottom + px(12.0) + ((1.0 - e) * 22.0 * s) as i32, width, px(54.0));
            b.card(box_.left as f32, box_.top as f32, width as f32, 54.0 * s, 13.0 * s, from(gui::mix(t.card, t.hot, 0.22)), from(t.hot));
            b.text(&text, f, from(t.text), box_, DT_CENTER | line);
        }
    }

    /// An icon glyph as a size x size coverage mask, its ink centred and `fit` pixels on its longer
    /// side: the font's glyphs differ in size and in where they sit.
    fn fitted_glyph(&mut self, glyph: &str, size: i32, fit: f32) -> Option<Vec<u8>> {
        const K: i32 = 4;
        let n = size * K;
        let mut big = Buffer::new(n, n)?;
        big.fill(0, 0, n, n, COLORREF(0));
        big.text(glyph, self.fonts.get(n * 3 / 4, 400, Face::Icons), COLORREF(0x00FF_FFFF), rect(0, 0, n, n), DT_CENTER | DT_SINGLELINE | DT_VCENTER);
        let ink: Vec<u8> = big.px().iter().map(|p| (p >> 8) as u8).collect();
        let (mut l, mut t, mut r, mut b) = (n, n, -1, -1);
        for (i, _) in ink.iter().enumerate().filter(|(_, v)| **v > 40) {
            let (x, y) = (i as i32 % n, i as i32 / n);
            (l, t, r, b) = (l.min(x), t.min(y), r.max(x), b.max(y));
        }
        if r < l {
            return None;
        }
        let step = (r - l + 1).max(b - t + 1) as f32 / fit;
        let (mx, my) = ((l + r + 1) as f32 / 2.0, (t + b + 1) as f32 / 2.0);
        let mut out = vec![0u8; (size * size) as usize];
        for (i, v) in out.iter_mut().enumerate() {
            let (ox, oy) = ((i as i32 % size - size / 2) as f32, (i as i32 / size - size / 2) as f32);
            let mut sum = 0u32;
            for k in 0..16 {
                let x = (mx + (ox + ((k % 4) as f32 + 0.5) / 4.0) * step).floor() as i32;
                let y = (my + (oy + ((k / 4) as f32 + 0.5) / 4.0) * step).floor() as i32;
                if (0..n).contains(&x) && (0..n).contains(&y) {
                    sum += u32::from(ink[(y * n + x) as usize]);
                }
            }
            *v = (sum * 3 / 32).min(255) as u8;
        }
        Some(out)
    }

    fn style_sample(&mut self, b: &mut Buffer, r: RECT, item: &Item, index: usize, hover: bool) {
        let t = self.theme;
        let s = self.s;
        let px = |v: f32| (v * s).round() as i32;
        let fill = if item.checked {
            gui::mix(t.card, t.hot, 0.14)
        } else if hover {
            t.card_hover
        } else {
            t.card
        };
        let edge = if item.checked {
            t.hot
        } else if hover {
            t.dim
        } else {
            t.stroke
        };
        b.card(r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, 10.0 * s, fill, edge);
        let c = if item.disabled { t.faint } else { t.text };
        let line = DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
        let x = (r.left + r.right) / 2;
        let y = r.top + px(32.0);
        let mouse = DeviceKind::Mouse.glyph().to_string();
        let headset = DeviceKind::Headset.glyph().to_string();
        let icon = self.fonts.get(px(15.0), 400, Face::Icons);
        let text = self.fonts.get(px(13.0), 600, Face::Text);
        if item.checked {
            b.text("\u{E73E}", self.fonts.get(px(11.0), 600, Face::Icons), t.hot, rect(r.right - px(23.0), r.top + px(5.0), px(17.0), px(17.0)), line);
        }
        let label = self.fonts.get(px(12.0), 600, Face::Text);
        b.text(
            &item.title,
            label,
            if item.checked { c } else { t.dim },
            RECT { left: r.left + px(4.0), right: r.right - px(4.0), top: r.bottom - px(32.0), ..r },
            line,
        );
        match index {
            1 => {
                for (dx, icon_text) in [(-17.0, mouse), (17.0, headset)] {
                    let cx = x + px(dx);
                    b.arc(cx as f32, y as f32, 12.0 * s, 2.0 * s, 1.0, c, 0.2);
                    b.arc(cx as f32, y as f32, 12.0 * s, 2.0 * s, 0.82, c, 1.0);
                    let size = px(10.0) * 2;
                    if let Some(cover) = self.fitted_glyph(&icon_text, size, 11.5 * s) {
                        b.mask(cx - size / 2, y - size / 2, size, &cover, c);
                    }
                }
            }
            3 | 4 => {
                b.text(
                    &mouse,
                    self.fonts.get(px(18.0), 400, Face::Icons),
                    c,
                    rect(x - px(14.0), y - px(if index == 3 { 20.0 } else { 12.0 }), px(28.0), px(24.0)),
                    line,
                );
                if index == 3 {
                    b.text("96%", label, c, rect(x - px(24.0), y + px(2.0), px(48.0), px(18.0)), line);
                }
            }
            _ => {
                let cy = if index == 2 { y - px(3.0) } else { y };
                b.text(&mouse, icon, c, rect(x - px(27.0), cy - px(12.0), px(20.0), px(24.0)), line);
                b.text("96%", text, c, rect(x - px(7.0), cy - px(12.0), px(38.0), px(24.0)), line);
                if index == 2 {
                    b.rrect((x - px(24.0)) as f32, (cy + px(13.0)) as f32, 49.0 * s, 3.0 * s, 1.5 * s, c, 0.26);
                    b.rrect((x - px(24.0)) as f32, (cy + px(13.0)) as f32, 46.0 * s, 3.0 * s, 1.5 * s, c, 1.0);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pictures of the add-ons' pages and of "My taskbar" with this PC's monitors, in
    /// target/previews. The add-ons are those in %LOCALAPPDATA%: point it to a folder of test ones.
    #[test]
    #[ignore = "writes pictures"]
    fn paint_addon_previews() {
        crate::i18n::WITH_ADDONS.store(true, std::sync::atomic::Ordering::Relaxed);
        crate::i18n::set_language(&std::env::var("BH_LANG").unwrap_or_else(|_| "en".into()));
        std::fs::create_dir_all("target/previews").unwrap();
        let toggle = |name: &str, on: bool| Item { checked: on, command: 1, token: 5, ..Item::new(Kind::Toggle, tr(name), vec![]) };
        let select = |name: &str, all: &[&str]| Item::new(Kind::Select, tr(name), all.iter().enumerate().map(|(i, v)| Item { checked: i == 0, command: 1, token: 6, ..Item::new(Kind::Action, tr(v), vec![]) }).collect());
        let folder = |name: &str| Item::new(Kind::Group, tr(name), vec![select("Hover card", &["1", "2"]), toggle("Lock position", true)]);
        let step = |name: &str, value: &str| Item::new(Kind::Step, tr(name), vec![Item { token: 7, ..Item::new(Kind::Action, "-".into(), vec![]) }, Item { token: 8, ..Item::new(Kind::Action, "+".into(), vec![]) }, Item { checked: true, ..Item::new(Kind::Action, value.into(), vec![]) }]);
        let act = |name: &str| Item { command: 1, token: 9, ..Item::new(Kind::Action, tr(name), vec![]) };
        let on = || Item::new(Kind::Group, tr("On the taskbar"), vec![select("Show widget on", &["All monitors", "2"]), select("Side of the taskbar", &["Right", "Left"]), step("Distance from the clock", "20 px"), step("Height on the taskbar", &tr("Centred")), act("Change position (move it, then click)"), act("Reset widget positions"), toggle("Lock position", false)]);
        let off = || Item::new(Kind::Group, tr("Off the taskbar"), vec![toggle("Show on all monitors", true), select("Place on the screen", &["Bottom right", "Left"]), act("Return to the taskbar")]);
        let addon = |id: &str, parts: Vec<Item>| Item::new(Kind::Group, id.into(), parts);
        let mut pages: Vec<Item> = (0..5).map(|_| Item::new(Kind::Group, String::new(), vec![])).collect();
        pages[ADDONS].children = vec![
            addon("music", vec![Item::new(Kind::Group, tr("Widgets"), vec![toggle("Music", true), toggle("Song lyrics", true)]), Item::new(Kind::Group, tr("On the taskbar"), vec![select("Show widget on", &["All monitors", "2"])]), off()]),
            addon("microphone", vec![Item::new(Kind::Group, tr("Hover card"), vec![toggle("Microphone", true)]), on()]),
            addon("components", vec![Item::new(Kind::Group, tr("Widgets"), vec![folder("CPU load"), folder("GPU load"), folder("Memory")]), on(), off()]),
        ];
        let (w, h) = (1180, 760);
        let save = |name: String, d: &mut Dash| {
            let mut b = Buffer::new(w, h).unwrap();
            d.paint(&mut b, w, h);
            let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
            ppm.extend(b.px().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
            std::fs::write(format!("target/previews/{name}.ppm"), ppm).unwrap();
        };
        let new = || Dash::new(HWND::default(), DeviceStatus { key: "m".into(), name: "Mouse".into(), percent: 60, connected: true, ..Default::default() }, String::new(), Theme::onyx(), 1.0, BATTERY_TAB);
        for tab in [0, 1, 2, 3, 4, 8] {
            let mut d = new();
            super::super::addons_page::show(&mut d, tab);
            d.prefs.data = Some(Item::new(Kind::Group, String::new(), pages.clone()));
            (d.prefs.page, d.prefs.asked) = (ADDONS, true);
            save(format!("addons-{tab}"), &mut d);
            if tab == 1 {
                d.prefs.path = vec![2, 0, 0];
                save("addons-folder".into(), &mut d);
            }
        }
        let mut d = new();
        d.settings_open = true;
        d.prefs.data = Some(mock());
        save("my-settings".into(), &mut d);
        d.settings_open = false;
        d.overview.open = true;
        save("my-taskbar".into(), &mut d);
        d.overview_zoom(1, POINT { x: 500, y: 600 });
        for _ in 0..4 {
            d.overview_zoom(1, POINT { x: 500, y: 600 });
        }
        save("my-taskbar-zoomed".into(), &mut d);
    }

    fn mock() -> Item {
        let mut pages = [tr("Widget"), tr("Taskbar"), tr("Indicators"), tr("My devices"), tr("System")].map(|name| Item::new(Kind::Group, name, vec![]));
        let styles = STYLE_NAMES
            .iter()
            .enumerate()
            .map(|(i, label)| {
                let mut item = Item::new(Kind::Action, tr(label), vec![]);
                item.command = 280 + i;
                item.checked = i == 0;
                item
            })
            .collect();
        pages[0].children.push(Item::new(Kind::Preview, tr(STYLE_LABEL), styles));
        let row = |index: usize, title: &str, glyph: char| {
            let mut item = Item::new(Kind::Toggle, tr(title), vec![]);
            item.command = 100 + index;
            item.glyph = Some(glyph);
            item.checked = index == 0 || index == 6;
            item
        };
        let mut text = Item::new(Kind::Select, tr("Percentage text size"), vec![]);
        for i in 12..=16 {
            let mut value = Item::new(Kind::Action, format!("{i} px"), vec![]);
            value.command = i;
            value.checked = i == 13;
            text.children.push(value);
        }
        pages[0].children.push(Item::new(
            Kind::Group,
            tr("Battery"),
            vec![
                row(0, "Show battery percentage", '\u{E890}'),
                text,
                row(1, "Bold percentage text", '\u{E8DD}'),
                row(2, "Show battery bar", '\u{E9D9}'),
                row(3, "Ring style (icon inside a ring filled to the level)", '\u{EA3A}'),
                row(4, "Colour by level (green, yellow, red)", '\u{E790}'),
            ],
        ));
        pages[0].children.push(Item::new(
            Kind::Group,
            tr(ICONS_LABEL),
            vec![
                row(5, "Charging animation", '\u{E945}'),
                row(6, "Show connection icons", '\u{E701}'),
                row(7, "Icons above percentages (narrower)", '\u{E74B}'),
                row(8, "Captions for devices of the same kind", '\u{E8A1}'),
            ],
        ));
        let mut device = Item::new(Kind::Folder, "USB\nMouse · Мышь".into(), vec![row(10, "Show on the taskbar", '\u{E962}')]);
        device.token = 83;
        pages[3].children.push(Item::new(Kind::Group, "Devices".into(), vec![device]));
        let mut model = Item::new(Kind::Group, "en".into(), pages.into());
        model.bind(17);
        model
    }

    fn panel() -> Dash {
        let mut d = Dash::new(HWND::default(), DeviceStatus::default(), String::new(), Theme::onyx(), 1.0, BATTERY_TAB);
        d.settings_open = true;
        d.prefs.pending = true;
        let mut bytes = vec![];
        mock().encode(&mut bytes);
        d.receive_preferences(&bytes);
        d
    }

    #[test]
    fn disabled_stale_and_truncated_commands_are_not_applied() {
        let mut model = mock();
        let token = model.children[0].children[0].children[1].token;
        assert_eq!(model.resolve(token), Some(281));
        model.children[0].children[0].children[1].disabled = true;
        assert_eq!(model.resolve(token), None);
        let mut changed = mock();
        changed.bind(1234);
        assert_eq!(changed.resolve(token), None);
        let mut data = vec![];
        model.encode(&mut data);
        for n in [0, 7, data.len() / 2, data.len() - 1] {
            assert!(Item::decode(&mut &data[..n], 0).is_none());
        }
        let decoded = Item::decode(&mut &data[..], 0).unwrap();
        assert_eq!(decoded.children[3].children[0].children[0].title, "USB\nMouse · Мышь");
        assert_eq!(decoded.children[0].children[0].children[1].command, 0);
    }

    #[test]
    fn a_change_told_while_an_answer_is_on_its_way_is_not_lost() {
        let mut d = panel();
        d.prefs.pending = true;
        d.refresh_preferences();
        assert!(d.prefs.stale);
        let mut data = vec![];
        mock().encode(&mut data);
        d.receive_preferences(&data);
        assert!(!d.prefs.stale);
    }

    #[test]
    fn refreshing_keeps_the_device_folder_bound_to_the_same_key() {
        let mut d = panel();
        d.prefs.page = 3;
        d.prefs.path = vec![0, 0];
        let mut changed = mock();
        let mut other = Item::new(Kind::Folder, "Other".into(), vec![]);
        other.token = 97;
        changed.children[3].children[0].children.insert(0, other);
        let update = |d: &mut Dash, model: &Item| {
            let mut data = vec![];
            model.encode(&mut data);
            d.prefs.pending = true;
            d.receive_preferences(&data);
        };
        update(&mut d, &changed);
        assert_eq!(d.prefs.path, [0, 1]);
        changed.children[3].children[0].children.remove(1);
        update(&mut d, &changed);
        assert!(d.prefs.path.is_empty());
    }

    #[test]
    fn widget_previews_and_settings_use_the_same_scrollable_page() {
        let mut d = panel();
        let mut b = Buffer::new(1024, 779).unwrap();
        d.paint(&mut b, 1024, 779);
        assert_eq!(d.prefs.max, 0);
        assert!(d.hits.rect_of(ROW + 14).is_some());
        if std::env::var_os("BATTERYHUB_PREVIEW_WIDGET").is_some() {
            let pixels = b.px().iter().flat_map(|p| p.to_le_bytes()).collect::<Vec<_>>();
            std::fs::write("target/widget-preview.bgra", pixels).unwrap();
        }
        for i in 0..5 {
            let r = d.hits.rect_of(ROW + i).unwrap();
            assert!(r.left >= d.panel.left && r.right < 1024);
            let item = d.prefs.item(&d.prefs.rows[i as usize]).unwrap();
            assert_eq!(mock().resolve(item.token), Some(280 + i as usize));
        }
        d.settings_click(ROW + 6);
        assert_eq!(d.choice.as_ref().unwrap().marked, 1);
        assert_eq!(mock().resolve(d.prefs.options[3]), Some(15));
        d.close_choice();
        d.paint(&mut b, 1024, 480);
        assert!(d.prefs.max > 0);
        d.wheel(POINT { x: 550, y: 390 }, -120 * 20);
        d.paint(&mut b, 1024, 480);
        assert_eq!(d.prefs.scroll, d.prefs.max);
        assert!(d.hits.rect_of(ROW).is_none());
        assert!(d.hits.rect_of(ROW + 14).is_some());
        d.settings_click(NAV + 3);
        d.paint(&mut b, 1024, 779);
        d.settings_click(ROW);
        assert_eq!(d.prefs.path, [0, 0]);
        assert!(d.close_topmost() && d.settings_open && d.prefs.path.is_empty());
    }
}
