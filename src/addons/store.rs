//! Each add-on's own data: `settings.ini` in its folder, one `key=value` line each. Its settings,
//! its keyboard shortcuts and where its widgets are. The add-on writes the file (it is sent
//! `set <key> <value>`, docs/ADDONS.md); BatteryHub only reads it, to show what the add-on says.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Instant, SystemTime};

pub const FILE: &str = "settings.ini";

pub fn file(id: &str) -> PathBuf {
    super::dir().join(id).join(FILE)
}

/// The lines of a settings file. A key never has `=` or a line break in it, a value no line break.
pub fn parse(text: &str) -> HashMap<String, String> {
    text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_owned(), v.trim_end_matches('\r').to_owned())).filter(|(k, _)| !k.is_empty()).collect()
}

/// The command that asks the add-on to keep `value` under `key`; none when they cannot be kept.
pub fn line(key: &str, value: &str) -> Option<String> {
    (!key.is_empty() && !key.contains(['=', '\n', '\r', ' ']) && !value.contains(['\n', '\r'])).then(|| format!("set {key} {value}"))
}

/// One add-on's file as it was read: its time, when that was last looked at, and what is in it.
type Kept = (String, Option<SystemTime>, Option<Instant>, HashMap<String, String>);
/// Read again when the file changes, not at every look.
static CACHE: Mutex<Vec<Kept>> = Mutex::new(Vec::new());
/// Asking Windows for the file's time opens the file, and one redraw asks for dozens of settings.
const LOOK: std::time::Duration = std::time::Duration::from_millis(150);
/// Asked of the add-on and not in its file yet: shown already, until the file says so (or ten
/// seconds pass and the file is what counts).
static ASKED: Mutex<Vec<(String, String, String, Instant)>> = Mutex::new(Vec::new());

fn from_file(id: &str, key: &str) -> Option<String> {
    let mut all = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let at = match all.iter().position(|c| c.0 == id) {
        Some(i) => i,
        None => {
            all.push((id.to_owned(), None, None, HashMap::new()));
            all.len() - 1
        }
    };
    let kept = &mut all[at];
    if kept.2.is_none_or(|t| t.elapsed() >= LOOK) {
        let changed = std::fs::metadata(file(id)).and_then(|m| m.modified()).ok();
        if kept.1 != changed || changed.is_none() {
            kept.3 = std::fs::read_to_string(file(id)).map(|t| parse(&t)).unwrap_or_default();
            kept.1 = changed;
        }
        kept.2 = Some(Instant::now());
    }
    kept.3.get(key).cloned()
}

/// What the add-on `id` keeps under `key`.
pub fn get(id: &str, key: &str) -> Option<String> {
    let kept = from_file(id, key);
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    asked.retain(|a| a.3.elapsed().as_secs() < 10 && !(a.0 == id && a.1 == key && kept.as_deref() == Some(a.2.as_str())));
    asked.iter().rev().find(|a| a.0 == id && a.1 == key).map(|a| a.2.clone()).or(kept)
}

pub fn number(id: &str, key: &str, default: u32) -> u32 {
    get(id, key).and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

pub fn flag(id: &str, key: &str, default: bool) -> bool {
    get(id, key).and_then(|v| v.trim().parse::<u32>().ok()).map_or(default, |v| v != 0)
}

pub fn text(id: &str, key: &str) -> String {
    get(id, key).unwrap_or_default()
}

/// How a request reaches the add-on in this program: the taskbar hands it to the running add-on,
/// the dashboard to the taskbar. True when it was taken.
pub type Sender = fn(&str, &str) -> bool;
static SEND: Mutex<Option<Sender>> = Mutex::new(None);

pub fn set_sender(f: Sender) {
    *SEND.lock().unwrap_or_else(|e| e.into_inner()) = Some(f);
}

/// Asks the add-on `id` to keep `value` under `key`. False when it is not running (switched off,
/// or the taskbar is closed): nothing changes then.
pub fn set(id: &str, key: &str, value: &str) -> bool {
    let Some(command) = line(key, value) else { return false };
    let Some(send) = *SEND.lock().unwrap_or_else(|e| e.into_inner()) else { return false };
    if !send(id, &command) {
        return false;
    }
    note(id, key, value);
    true
}

/// A request that was handed on elsewhere (the taskbar got it from the dashboard): shown already.
pub fn note(id: &str, key: &str, value: &str) {
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    // The newest counts: an older one left here would come back once the file has the newest.
    asked.retain(|a| a.0 != id || a.1 != key);
    asked.push((id.to_owned(), key.to_owned(), value.to_owned(), Instant::now()));
}

pub fn set_number(id: &str, key: &str, v: u32) -> bool {
    set(id, key, &v.to_string())
}

/// The add-on whose widget this is, by the taskbar's name of it ("its-widget", "dev:addon:its-id",
/// "dev-addon:its-id"). It keeps where that widget is.
pub fn owner_of(widget: &str) -> Option<String> {
    let device = widget.strip_prefix("dev:").or_else(|| widget.strip_prefix("dev-"));
    match device {
        Some(d) => d.strip_prefix("addon:").map(str::to_owned),
        // BatteryHub's own widget.
        None if widget == "devices" => None,
        None => super::widget::owner(widget),
    }
}

/// The key a place is kept under in the add-on's file: `place.<where>.<value>`, `where` the
/// taskbar's path of it (no spaces or `=` in a key).
pub fn place_key(path: &str, value: &str) -> String {
    format!("place.{}.{value}", path.replace(['\\', ' ', '='], "/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_read_line_by_line() {
        let m = parse("MusicStyle=2\r\nplace.Sensors\\cpu.WidgetLeft=4\nbroken\n=x\nMusicApp=exe:Spotify=1\n");
        assert_eq!(m.get("MusicStyle").map(String::as_str), Some("2"));
        assert_eq!(m.get("place.Sensors\\cpu.WidgetLeft").map(String::as_str), Some("4"));
        // Only the first `=` splits: a value may have more.
        assert_eq!(m.get("MusicApp").map(String::as_str), Some("exe:Spotify=1"));
        assert_eq!(m.len(), 3);
    }

    #[test]
    fn an_older_request_does_not_come_back() {
        let folder = file("test-asked");
        std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
        note("test-asked", "x", "1");
        note("test-asked", "x", "2");
        std::fs::write(&folder, "x=2\n").unwrap();
        // The file has the newest: it is done with, and the one before it too.
        let got = [get("test-asked", "x"), get("test-asked", "x")];
        std::fs::remove_dir_all(folder.parent().unwrap()).unwrap();
        assert_eq!(got, [Some("2".to_owned()), Some("2".to_owned())]);
    }

    #[test]
    fn only_what_can_be_kept_is_asked() {
        assert_eq!(line("MusicFps", "30").as_deref(), Some("set MusicFps 30"));
        assert_eq!(line("My Fps", "30"), None);
        assert_eq!(line("a=b", "1"), None);
        assert_eq!(line("a", "1\n2"), None);
        assert_eq!(line("MusicApp", "exe:My Player").as_deref(), Some("set MusicApp exe:My Player"));
    }

    #[test]
    fn each_add_on_keeps_where_its_widgets_are() {
        // The others are in the manifests of the add-ons that are installed.
        assert_eq!(owner_of("dev:addon:clock").as_deref(), Some("clock"));
        assert_eq!(owner_of("dev-addon:clock").as_deref(), Some("clock"));
        assert_eq!(owner_of("dev:BT_1234"), None);
        assert_eq!(owner_of("addons"), None);
        assert_eq!(owner_of("devices"), None);
        let k = place_key("Widgets\\#DISPLAY 1\\Sensors\\clock", "WidgetLeft");
        assert_eq!(k, "place.Widgets/#DISPLAY/1/Sensors/clock.WidgetLeft");
        assert!(line(&k, "4").is_some());
    }
}
