//! What an add-on tells BatteryHub about itself besides what it says: its manifest (settings,
//! actions for shortcuts and the menu, the key and wheel). BatteryHub draws every widget and
//! settings page from it; nothing of any add-on is in here.
use super::journal::Fault;
use std::collections::HashMap;
use std::sync::Mutex;

/// A setting of the add-on, as BatteryHub's settings show it: `toggle` (on / off), `cycle` (one
/// of `values`, chosen from a list), `choose` (one of what the add-on found: `choices.txt`) or `wheel`
/// (the key held while turning the wheel: off, Ctrl, Shift, Alt). `key` is the name it is saved
/// under; the add-on reads it from there.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Setting {
    pub kind: String,
    pub key: String,
    pub name: String,
    pub values: Vec<u32>,
    pub suffix: String,
    /// What the first of `values` are called, where the number would not say it.
    pub names: Vec<String>,
    pub default: u32,
    /// For `choose`: what no choice is called ("Automatic").
    pub auto: String,
    /// Its icon on the page, when it names one.
    pub glyph: Option<char>,
}

impl Setting {
    /// The value `v` of a `cycle`, as the user reads it.
    pub fn shown(&self, v: u32) -> String {
        let name = self.values.iter().position(|&x| x == v).and_then(|i| self.names.get(i));
        name.map_or_else(|| format!("{v}{}", self.suffix), |n| crate::i18n::tr(n))
    }
}

/// What the add-on offers, from its export `bh_addon_manifest` (a JSON text):
/// `offers` (a yes or no to every one of QUESTIONS), `actions` [{command, name}] (what a shortcut or
/// the menu can send), `settings`, `wheel` {command, key, default, click, click_key} and `attach`
/// {key, default} (the setting that puts its device among the devices).
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Manifest {
    /// What the add-on calls itself, a line about it, and its icon (Segoe Fluent Icons).
    pub name: String,
    pub description: String,
    pub icon: Option<char>,
    /// The questions it says yes to.
    pub offers: Vec<&'static str>,
    pub actions: Vec<(String, String)>,
    pub settings: Vec<Setting>,
    pub wheel: Option<Wheel>,
    pub attach: Option<(String, bool)>,
    pub widgets: Vec<Widget>,
    /// What it asks the user once it is added: (the setting's key, what it is called, what it does).
    pub asks: Vec<(String, String, String)>,
    /// A line about the add-on that its page shows under the settings.
    pub note: String,
}

impl Manifest {
    pub fn offers(&self, question: &str) -> bool {
        self.offers.contains(&question)
    }
}

/// What every add-on has to say yes or no to, so that nothing it does or needs is left to guess.
/// With a yes BatteryHub adds what belongs to it to the add-on's settings page:
/// `settings` it has settings (`settings`), `shortcuts` actions for keyboard shortcuts (`actions`),
/// `scroll` the wheel over its widget does something (`wheel`), `show` each of its widgets can be
/// switched on and off, `position` they can be placed (side, distance, height, monitor), `lock`
/// held in place, `hover` they have a hover card, `click` a click on them does something, and
/// `network` it uses the internet.
pub const QUESTIONS: [&str; 9] = ["settings", "shortcuts", "scroll", "show", "position", "lock", "hover", "click", "network"];

/// The mouse wheel over the add-on's widget with the key held that its setting `key` names: a turn
/// sends "<command> 4" or "<command> -4"; a press sends `click`, where the setting `click_key` is on.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Wheel {
    pub command: String,
    pub key: String,
    pub default: u32,
    pub click: String,
    pub click_key: String,
}

/// A widget of the add-on that "My taskbar" lists: `key` is what the layout calls it, `glyph` the
/// hex code of its icon, `section` the heading it is listed under ("" with the devices) and
/// `device`, when it is a device of the devices' widget, the key it has there.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Widget {
    pub key: String,
    pub name: String,
    pub glyph: char,
    pub section: String,
    pub device: Option<String>,
    /// The add-on draws it itself, as a row on the taskbar and as a card off it.
    pub draw: bool,
    /// The key its hover card goes by; none when it has no card.
    pub card: Option<String>,
    /// The setting that switches it on, off at first: the add-on reads only what is wanted. None:
    /// it is there whenever the add-on has something to show in it.
    pub setting: Option<String>,
}

impl Widget {
    /// The user wants it (its own switch; a taskbar may still have it switched off).
    pub fn wanted(&self, id: &str) -> bool {
        self.setting.as_ref().is_none_or(|key| super::store::flag(id, key, false))
    }
}

type ManifestFn = unsafe extern "C" fn(*mut u8, usize) -> usize;

type Kept = (std::time::Instant, Result<Manifest, Fault>);
static MANIFESTS: Mutex<Option<HashMap<String, Kept>>> = Mutex::new(None);

/// Forgets what was read of the add-on (it was just added, or replaced).
pub fn forget(id: &str) {
    if let Some(all) = MANIFESTS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        all.remove(id);
    }
}

/// Looks at the add-on's manifest, or at what is wrong with it, read again after a few seconds
/// while something is (and for an add-on that is not BatteryHub's, whose file anyone can change).
pub fn look<R>(id: &str, f: impl FnOnce(&Result<Manifest, Fault>) -> R) -> R {
    let official = super::OFFICIAL.iter().any(|o| o.id == id);
    if let Some((at, m)) = MANIFESTS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|a| a.get(id))
        && ((m.is_ok() && official) || at.elapsed().as_secs() < 5)
    {
        return f(m);
    }
    // Not under the lock: an add-on's code runs.
    let m = if official { from_dll(id) } else { from_file(id) };
    let out = f(&m);
    MANIFESTS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(id.to_owned(), (std::time::Instant::now(), m));
    out
}

/// The add-on's manifest, or why it may not run.
pub fn check(id: &str) -> Result<Manifest, Fault> {
    look(id, Clone::clone)
}

/// The add-on that has the widget `key` wants it shown (its own switch for it), or it has none.
pub fn wanted(key: &str) -> bool {
    super::ids().iter().all(|id| look(id, |m| m.as_ref().map_or(true, |m| m.widgets.iter().filter(|w| w.key == key).all(|w| w.wanted(id)))))
}

pub fn manifest(id: &str) -> Option<Manifest> {
    check(id).ok()
}

fn from_dll(id: &str) -> Result<Manifest, Fault> {
    let export = super::export(super::dll(id)?, windows::core::s!("bh_addon_manifest")).ok_or_else(|| Fault::new("A101", "bh_addon_manifest"))?;
    let export: ManifestFn = unsafe { std::mem::transmute(export) };
    let mut buf = vec![0u8; 8192];
    let n = unsafe { export(buf.as_mut_ptr(), buf.len()) }.min(buf.len());
    parse(&String::from_utf8_lossy(&buf[..n]))
}

fn from_file(id: &str) -> Result<Manifest, Fault> {
    let text = std::fs::read_to_string(super::dir().join(id).join("addon.json")).map_err(|e| Fault::new("A101", format!("addon.json: {e}")))?;
    of_a_program(id, &text)
}

/// The manifest of an add-on that is not BatteryHub's: its widget is called by the add-on's id (one that
/// draws may have up to 8: `<id>:<key>`), or is a part of the widget such add-ons share.
pub fn of_a_program(id: &str, text: &str) -> Result<Manifest, Fault> {
    let mut m = parse(text)?;
    let draws = super::parse(id, text).ok_or_else(|| Fault::new("A101", "name, kind, run"))?.draws;
    let many = draws && m.widgets.len() > 1;
    for w in &mut m.widgets {
        let device = w.device.take().is_some() && !draws;
        // Several widgets: `<id>:<its key>`; the program is told its own key (drawn.rs).
        w.key = if many { format!("{id}:{}", w.key) } else if draws || device { id.to_owned() } else { "addons".into() };
        // One with a `card` is a reading: BatteryHub shows its figures, the program draws its card.
        w.draw = draws && w.card.is_none();
        w.device = device.then(|| format!("addon:{id}"));
        w.card = if draws { w.card.take().map(|_| format!("{}{}", crate::device::READING_PREFIX, w.key)) } else { w.device.clone() };
    }
    // A program that only says texts has one widget, the rest of the shared one.
    m.widgets.truncate(if draws { 8 } else { 1 });
    Ok(m)
}

/// The add-on that has the widget `key` of "My taskbar" in its manifest.
pub fn owner(key: &str) -> Option<String> {
    super::ids().into_iter().find(|id| look(id, |m| m.as_ref().is_ok_and(|m| m.widgets.iter().any(|w| w.key == key && w.key != "addons"))))
}

/// The questions answered with yes; a fault when one is left out or is neither yes nor no.
fn answers(o: &windows::Data::Json::JsonObject) -> Result<Vec<&'static str>, Fault> {
    use windows::Data::Json::JsonValueType;
    use windows::core::HSTRING;
    let given = o.GetNamedObject(&HSTRING::from("offers")).map_err(|_| Fault::new("A102", "\"offers\""))?;
    let of = |q: &&'static str| given.GetNamedValue(&HSTRING::from(*q)).ok();
    let missing: Vec<&str> = QUESTIONS.into_iter().filter(|q| of(q).is_none()).collect();
    if !missing.is_empty() {
        return Err(Fault::new("A102", missing.join(", ")));
    }
    let unclear: Vec<&str> = QUESTIONS.into_iter().filter(|q| of(q).and_then(|v| v.ValueType().ok()) != Some(JsonValueType::Boolean)).collect();
    if !unclear.is_empty() {
        return Err(Fault::new("A103", unclear.join(", ")));
    }
    Ok(QUESTIONS.into_iter().filter(|q| of(q).and_then(|v| v.GetBoolean().ok()) == Some(true)).collect())
}

/// The answers have to agree with what the manifest describes.
fn agree(m: &Manifest) -> Result<(), Fault> {
    let both = [("settings", !m.settings.is_empty()), ("shortcuts", !m.actions.is_empty()), ("scroll", m.wheel.is_some())];
    let mut wrong: Vec<&str> = both.into_iter().filter(|(q, there)| m.offers(q) != *there).map(|b| b.0).collect();
    if m.widgets.is_empty() {
        wrong.extend(["show", "position", "lock", "hover"].into_iter().filter(|q| m.offers(q)));
    }
    if m.offers("hover") && !wrong.contains(&"hover") && m.widgets.iter().all(|w| w.card.is_none()) {
        wrong.push("hover");
    }
    if wrong.is_empty() { Ok(()) } else { Err(Fault::new("A104", wrong.join(", "))) }
}

fn parse(text: &str) -> Result<Manifest, Fault> {
    use windows::Data::Json::JsonObject;
    use windows::core::HSTRING;
    let o = JsonObject::Parse(&HSTRING::from(text.trim_start_matches('\u{feff}'))).map_err(|_| Fault::new("A101", "JSON"))?;
    let name = |o: &JsonObject, k: &str| o.GetNamedString(&HSTRING::from(k)).map(|v| v.to_string()).unwrap_or_default();
    let num = |o: &JsonObject, k: &str, d: u32| o.GetNamedNumber(&HSTRING::from(k)).map_or(d, |v| v as u32);
    let list = |k: &str| o.GetNamedArray(&HSTRING::from(k)).ok();
    let mut m = Manifest { offers: answers(&o)?, ..Default::default() };
    if let Some(a) = list("actions") {
        for i in 0..a.Size().unwrap_or(0) {
            if let Some(x) = a.GetObjectAt(i).ok() {
                m.actions.push((name(&x, "command"), name(&x, "name")));
            }
        }
    }
    if let Some(a) = list("settings") {
        for i in 0..a.Size().unwrap_or(0) {
            let Ok(x) = a.GetObjectAt(i) else { continue };
            let values = x.GetNamedArray(&HSTRING::from("values")).map(|v| (0..v.Size().unwrap_or(0)).filter_map(|k| v.GetNumberAt(k).ok()).map(|n| n as u32).collect()).unwrap_or_default();
            let names = x.GetNamedArray(&HSTRING::from("names")).map(|v| (0..v.Size().unwrap_or(0)).filter_map(|k| v.GetStringAt(k).ok()).map(|n| n.to_string()).collect()).unwrap_or_default();
            m.settings.push(Setting { names, kind: name(&x, "kind"), key: name(&x, "key"), name: name(&x, "name"), values, suffix: name(&x, "suffix"), default: num(&x, "default", 0), auto: name(&x, "auto"), glyph: u32::from_str_radix(&name(&x, "glyph"), 16).ok().and_then(char::from_u32) });
        }
    }
    (m.name, m.description, m.note) = (name(&o, "name"), name(&o, "description"), name(&o, "note"));
    m.icon = u32::from_str_radix(&name(&o, "icon"), 16).ok().and_then(char::from_u32);
    if let Ok(w) = o.GetNamedObject(&HSTRING::from("wheel")) {
        m.wheel = Some(Wheel { command: name(&w, "command"), key: name(&w, "key"), default: num(&w, "default", 1), click: name(&w, "click"), click_key: name(&w, "click_key") });
    }
    if let Some(a) = list("widgets") {
        for i in 0..a.Size().unwrap_or(0) {
            let Ok(x) = a.GetObjectAt(i) else { continue };
            let glyph = u32::from_str_radix(&name(&x, "glyph"), 16).ok().and_then(char::from_u32).unwrap_or('\u{E8D6}');
            // A program only says `true`: it does not know its own id.
            let device = Some(name(&x, "device")).filter(|d| !d.is_empty()).or_else(|| x.GetNamedBoolean(&HSTRING::from("device")).is_ok_and(|d| d).then(|| "addon".to_owned()));
            m.widgets.push(Widget { key: name(&x, "key"), name: name(&x, "name"), glyph, section: name(&x, "section"), draw: x.GetNamedBoolean(&HSTRING::from("draw")).unwrap_or(false), card: Some(name(&x, "card")).filter(|c| !c.is_empty()).or_else(|| device.clone()), setting: Some(name(&x, "setting")).filter(|s| !s.is_empty()), device });
        }
    }
    if let Some(a) = list("asks") {
        for i in 0..a.Size().unwrap_or(0) {
            if let Ok(x) = a.GetObjectAt(i) {
                m.asks.push((name(&x, "key"), name(&x, "name"), name(&x, "about")));
            }
        }
    }
    if let Ok(w) = o.GetNamedObject(&HSTRING::from("attach")) {
        m.attach = Some((name(&w, "key"), num(&w, "default", 1) != 0));
    }
    agree(&m)?;
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(yes: &[&str], rest: &str) -> String {
        let offers: Vec<String> = QUESTIONS.iter().map(|q| format!("\"{q}\":{}", yes.contains(q))).collect();
        format!("{{\"offers\":{{{}}}{}{rest}}}", offers.join(","), if rest.is_empty() { "" } else { "," })
    }

    #[test]
    fn a_manifest_is_read() {
        let m = parse(&with(&["settings", "shortcuts", "scroll"], r#""actions":[{"command":"play","name":"Play"}],"settings":[{"kind":"cycle","key":"K","name":"N","values":[15,30],"suffix":" FPS","default":30}],"wheel":{"command":"volume","key":"W","default":1,"click":"mute","click_key":"M"},"attach":{"key":"A","default":1}"#)).unwrap();
        assert_eq!(m.actions, [("play".to_owned(), "Play".to_owned())]);
        assert_eq!(m.settings[0].values, [15, 30]);
        let some = Setting { names: vec!["Never".into()], ..m.settings[0].clone() };
        assert_eq!((some.shown(15), some.shown(30)), ("Never".to_owned(), "30 FPS".to_owned()));
        assert_eq!(m.wheel, Some(Wheel { command: "volume".into(), key: "W".into(), default: 1, click: "mute".into(), click_key: "M".into() }));
        assert_eq!(m.attach, Some(("A".into(), true)));
        assert!(m.offers("scroll") && !m.offers("hover"));
        let a = parse(&with(&[], r#""asks":[{"key":"K","name":"N","about":"A"}]"#)).unwrap();
        assert_eq!(a.asks, [("K".to_owned(), "N".to_owned(), "A".to_owned())]);
    }

    #[test]
    fn every_question_needs_a_yes_or_a_no() {
        assert!(parse(&with(&[], "")).is_ok());
        let code = |text: &str| parse(text).map(|_| "").unwrap_or_else(|f| f.code);
        assert_eq!(code("not json"), "A101");
        assert_eq!(code("{}"), "A102");
        assert_eq!(parse(&with(&[], "").replace("\"hover\":false,", "")), Err(Fault::new("A102", "hover")));
        assert_eq!(parse(&with(&[], "").replace("\"hover\":false", "\"hover\":\"no\"")), Err(Fault::new("A103", "hover")));
        // A yes with nothing behind it, and something it said no to.
        assert_eq!(parse(&with(&["settings", "position"], "")), Err(Fault::new("A104", "settings, position")));
        assert_eq!(parse(&with(&[], r#""actions":[{"command":"a","name":"A"}]"#)), Err(Fault::new("A104", "shortcuts")));
    }

    #[test]
    fn a_program_s_widget_gets_the_name_batteryhub_has_for_it() {
        let file = |kind: &str, device: bool| with(&["show"], &format!(r#""name":"X","kind":"{kind}","run":["x.exe"],"widgets":[{{"name":"X","glyph":"E720","device":{device}}}]"#));
        let of = |kind, device| of_a_program("x", &file(kind, device)).unwrap().widgets.remove(0);
        assert_eq!((of("text", false).key.as_str(), of("text", false).device), ("addons", None));
        assert_eq!((of("text", true).key.as_str(), of("text", true).device.as_deref()), ("x", Some("addon:x")));
        assert_eq!((of("draw", false).key.as_str(), of("draw", false).draw), ("x", true));
        assert_eq!(of_a_program("x", &with(&[], "")).unwrap_err().code, "A101");
        let two = with(&["show"], r#""name":"X","kind":"draw","run":["x.exe"],"widgets":[{"key":"a","name":"A"},{"key":"b","name":"B"}]"#);
        let keys: Vec<String> = of_a_program("x", &two).unwrap().widgets.into_iter().map(|w| w.key).collect();
        assert_eq!(keys, ["x:a", "x:b"]);
        // The figures of the second are shown by BatteryHub, with a hover card of the program's.
        let read = two.replace(r#""name":"B""#, r#""name":"B","card":"b""#);
        let now: Vec<_> = of_a_program("x", &read).unwrap().widgets.into_iter().map(|w| (w.draw, w.card)).collect();
        assert_eq!(now, [(true, None), (false, Some("sys:x:b".to_owned()))]);
    }

    /// The examples of the guide have to run.
    #[test]
    fn the_guide_s_examples_are_whole_manifests() {
        let guide = include_str!("../../docs/ADDONS.md");
        let whole: Vec<&str> = guide.split("```json").skip(1).filter_map(|t| t.split("```").next()).filter(|t| t.contains("\"run\"")).collect();
        assert_eq!(whole.len(), 3);
        for example in whole {
            assert_eq!(of_a_program("example", example).err(), None, "{example}");
        }
        for q in QUESTIONS {
            assert!(guide.contains(&format!("| `{q}` |")), "{q} is not in the guide");
        }
    }
}
