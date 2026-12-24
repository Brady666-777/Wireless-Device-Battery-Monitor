//! Add-ons that are not BatteryHub's: added from a link to their source on GitHub or from a file.
//! An entry is kept in `Addons\.known\<id>` (its `addon.json`, and either `link.txt` or the files
//! themselves), so it stays on the list after it is uninstalled, until the user deletes it.
use super::{dir, look_again, parse, set_on, widget};
use std::path::{Path, PathBuf};
use windows::Data::Json::JsonObject;
use windows::core::HSTRING;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub description: String,
    /// One character of Segoe Fluent Icons.
    pub glyph: String,
    pub installed: bool,
    /// From a link; otherwise its files are kept here.
    pub link: Option<String>,
}

fn known() -> PathBuf {
    dir().join(".known")
}

fn field(manifest: &str, name: &str) -> Option<String> {
    let o = JsonObject::Parse(&HSTRING::from(manifest.trim_start_matches('\u{feff}'))).ok()?;
    o.GetNamedString(&HSTRING::from(name)).ok().map(|v| v.to_string())
}

fn glyph(manifest: &str) -> String {
    let code = field(manifest, "icon").and_then(|h| u32::from_str_radix(&h, 16).ok()).filter(|c| (0xE000..=0xF8FF).contains(c));
    char::from_u32(code.unwrap_or(0xEA86)).unwrap_or('\u{EA86}').to_string()
}

/// The folder an add-on of this name lives in.
fn id_of(name: &str) -> Result<String, String> {
    let id: String = name.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).take(48).collect();
    let id = id.trim_matches('-').to_owned();
    let device = ["con", "prn", "aux", "nul"].contains(&id.as_str()) || (id.len() == 4 && (id.starts_with("com") || id.starts_with("lpt")));
    if id.is_empty() || device || super::OFFICIAL.iter().any(|o| o.id == id) {
        return Err("the add-on needs another name".into());
    }
    Ok(id)
}

/// The files the manifest brings with it: plain names inside its own folder, nothing above it.
fn files_of(manifest: &str) -> Result<Vec<String>, String> {
    let o = JsonObject::Parse(&HSTRING::from(manifest.trim_start_matches('\u{feff}'))).map_err(|_| "addon.json is not valid JSON")?;
    let Ok(list) = o.GetNamedArray(&HSTRING::from("files")) else { return Ok(Vec::new()) };
    let mut out = Vec::new();
    for i in 0..list.Size().unwrap_or(0).min(64) {
        let name = list.GetStringAt(i).map_err(|_| "\"files\" must be a list of file names")?.to_string();
        let safe = !name.is_empty()
            && !name.contains(['\\', ':', '*', '?', '"', '<', '>', '|', '#', '%'])
            && !name.chars().any(|c| c.is_control() || c.is_whitespace())
            && name.split('/').all(|p| !p.is_empty() && !p.starts_with('.') && !p.ends_with('.'));
        if !safe {
            return Err(format!("this file name is not allowed: {name}"));
        }
        out.push(name);
    }
    Ok(out)
}

/// Where the files of a GitHub link are: a repository, a folder in one, or its addon.json.
fn raw_base(link: &str) -> Result<String, String> {
    let rest = link.trim().strip_prefix("https://github.com/").ok_or("the link must start with https://github.com/")?;
    let parts: Vec<&str> = rest.split(['?', '#']).next().unwrap_or_default().trim_end_matches('/').split('/').collect();
    if parts.len() < 2 || parts.iter().any(|p| p.is_empty() || *p == ".." || *p == "." || p.chars().any(|c| c.is_whitespace() || c == '\\')) {
        return Err("this is not a link to a repository".into());
    }
    let (owner, repo) = (parts[0], parts[1].trim_end_matches(".git"));
    let mut tail: Vec<&str> = match parts.get(2) {
        Some(&"tree") | Some(&"blob") if parts.len() > 3 => parts[3..].to_vec(),
        None => vec!["HEAD"],
        _ => return Err("this is not a link to a repository or a folder in one".into()),
    };
    if tail.last() == Some(&"addon.json") {
        tail.pop();
    }
    Ok(format!("https://github.com/{owner}/{repo}/raw/{}", tail.join("/")))
}

pub fn entries() -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for e in std::fs::read_dir(known()).into_iter().flatten().flatten() {
        let id = e.file_name().to_string_lossy().into_owned();
        let Ok(text) = std::fs::read_to_string(e.path().join("addon.json")) else { continue };
        let Some(a) = parse(&id, &text) else { continue };
        let link = std::fs::read_to_string(e.path().join("link.txt")).ok();
        out.push(Entry { installed: dir().join(&id).join("addon.json").is_file(), id, name: a.name, description: a.description, glyph: glyph(&text), link });
    }
    // Folders the user put into the add-ons folder by hand.
    for a in super::list() {
        if !out.iter().any(|e| e.id == a.id) {
            let text = std::fs::read_to_string(dir().join(&a.id).join("addon.json")).unwrap_or_default();
            out.push(Entry { glyph: glyph(&text), installed: true, link: None, id: a.id, name: a.name, description: a.description });
        }
    }
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

/// The manifest has everything an add-on needs to run, every question answered.
fn whole(id: &str, text: &str) -> Result<(), String> {
    parse(id, text).ok_or("addon.json needs name, kind and run")?;
    widget::of_a_program(id, text).map(|_| ()).map_err(|f| f.text())
}

/// Puts the add-on behind `link` on the list. Only its addon.json is downloaded.
pub fn add_link(link: &str) -> Result<String, String> {
    let base = raw_base(link)?;
    let bytes = crate::update::http_get(&format!("{base}/addon.json")).map_err(|e| format!("addon.json could not be read from that link ({e})"))?;
    let text = String::from_utf8(bytes).map_err(|_| "addon.json is not text")?;
    files_of(&text)?;
    let name = field(&text, "name").unwrap_or_default();
    let id = id_of(&name)?;
    whole(&id, &text)?;
    let folder = known().join(&id);
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    std::fs::write(folder.join("addon.json"), &text).and_then(|_| std::fs::write(folder.join("link.txt"), link.trim())).map_err(|e| e.to_string())?;
    Ok(name)
}

/// Copies an add-on whose addon.json is `file` into `to`: the manifest and the files it names.
fn copy_from(file: &Path, to: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let from = file.parent().ok_or("no folder")?;
    let mut names = files_of(&text)?;
    if names.is_empty() {
        // Without "files": whatever "run" names that lies next to the manifest.
        let run = parse("x", &text).map(|a| a.run).unwrap_or_default();
        names = run.into_iter().filter(|r| !r.contains(['\\', '/', ':']) && !r.starts_with('.') && from.join(r).is_file()).collect();
    }
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for name in &names {
        let target = to.join(name);
        std::fs::create_dir_all(target.parent().unwrap_or(to)).and_then(|_| std::fs::copy(from.join(name), &target)).map_err(|e| format!("{name}: {e}"))?;
    }
    // Its translations come along, listed or not.
    for f in std::fs::read_dir(from.join("lang")).into_iter().flatten().flatten().filter(|f| f.path().extension().is_some_and(|x| x == "txt")) {
        std::fs::create_dir_all(to.join("lang")).and_then(|_| std::fs::copy(f.path(), to.join("lang").join(f.file_name()))).map_err(|e| e.to_string())?;
    }
    std::fs::write(to.join("addon.json"), text).map_err(|e| e.to_string())
}

/// Every text of the add-on's manifest that the user reads, once each.
fn texts_of(id: &str, text: &str) -> Vec<String> {
    let mut all: Vec<String> = parse(id, text).into_iter().flat_map(|a| [a.name, a.description]).collect();
    if let Ok(m) = widget::of_a_program(id, text) {
        all.extend(m.widgets.into_iter().flat_map(|w| [w.name, w.section]));
        all.extend(m.settings.into_iter().flat_map(|s| [s.name, s.auto].into_iter().chain(s.names)));
        all.extend(m.actions.into_iter().map(|a| a.1));
        all.extend(m.asks.into_iter().flat_map(|a| [a.1, a.2]));
        all.push(m.note);
    }
    let mut seen = std::collections::HashSet::new();
    all.retain(|t| !t.trim().is_empty() && seen.insert(t.clone()));
    all
}

/// The add-on's `lang` folder with a file for each language of BatteryHub (the user's own too) and
/// in each a line for every text of the manifest. What is translated already stays as it is.
pub fn make_translations(id: &str) -> std::io::Result<PathBuf> {
    let folder = dir().join(id);
    let texts = texts_of(id, &std::fs::read_to_string(folder.join("addon.json"))?);
    let lang = folder.join("lang");
    std::fs::create_dir_all(&lang)?;
    for (code, name) in crate::i18n::available().into_iter().filter(|l| l.0 != "en" && !l.0.contains(['/', '\\', ':', '.'])) {
        fill_in(&lang.join(format!("{code}.txt")), &name, &texts)?;
    }
    Ok(lang)
}

fn fill_in(file: &Path, name: &str, texts: &[String]) -> std::io::Result<()> {
    let old = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => format!("# {name}: English text = translation\n"),
        // Not UTF-8, or it cannot be read: left alone, not written over.
        Err(e) => return Err(e),
    };
    let there = crate::i18n::parse(&old).texts;
    let new: String = texts.iter().filter(|t| !there.contains_key(*t)).map(|t| crate::i18n::escape(t)).map(|t| format!("{t} = {t}\n")).collect();
    if new.is_empty() {
        return Ok(());
    }
    let line = if old.ends_with('\n') { "" } else { "\n" };
    std::fs::write(file, format!("{old}{line}{new}"))
}

/// Puts the add-on of this addon.json on the list and installs it.
pub fn add_file(file: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let id = id_of(&field(&text, "name").unwrap_or_default())?;
    whole(&id, &text)?;
    let folder = known().join(&id);
    copy_from(file, &folder)?;
    let _ = std::fs::remove_file(folder.join("link.txt"));
    install(&id)
}

/// What an add-on is, byte for byte: its addon.json and the files it names, hashed together.
fn digest(text: &str, files: &[(String, Vec<u8>)]) -> Option<String> {
    let mut all = text.as_bytes().to_vec();
    let mut files: Vec<&(String, Vec<u8>)> = files.iter().collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, bytes) in files {
        all.extend_from_slice(format!("\0{name}\0{}\0", bytes.len()).as_bytes());
        all.extend_from_slice(bytes);
    }
    crate::update::sha256_hex(&all).ok()
}

/// The names of the files that make up the add-on whose manifest is `text`.
fn names_of(text: &str) -> Vec<String> {
    files_of(text).unwrap_or_default()
}

/// The digest of the add-on as it stands in its folder now.
fn digest_of(id: &str) -> Option<String> {
    let folder = dir().join(id);
    let text = std::fs::read_to_string(folder.join("addon.json")).ok()?;
    let files: Vec<(String, Vec<u8>)> = names_of(&text).into_iter().filter_map(|n| std::fs::read(folder.join(&n)).ok().map(|b| (n, b))).collect();
    digest(&text, &files)
}

fn pin_file(id: &str) -> PathBuf {
    known().join(id).join("pin.txt")
}

/// The user has accepted the add-on as it is now: any later change to it stops it (see `trusted`).
pub fn pin(id: &str) {
    if let Some(d) = digest_of(id) {
        let _ = std::fs::create_dir_all(known().join(id)).and_then(|_| std::fs::write(pin_file(id), d));
    }
}

/// Whether the add-on's files are those the user accepted. A file changed afterwards (by the
/// add-on itself, by another program, by hand) is not run until it is accepted again.
pub fn trusted(id: &str) -> bool {
    std::fs::read_to_string(pin_file(id)).ok().is_some_and(|p| digest_of(id).is_some_and(|d| d == p.trim()))
}

/// Ids of the installed add-ons from a link whose files on GitHub are not those installed (and the
/// remote digest, so one version is spoken of once). Nothing is installed by this.
pub fn changed_upstream() -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for e in entries().into_iter().filter(|e| e.installed) {
        let Some(link) = e.link.as_deref() else { continue };
        let Ok(base) = raw_base(link) else { continue };
        let Ok(bytes) = crate::update::http_get(&format!("{base}/addon.json")) else { continue };
        let Ok(text) = String::from_utf8(bytes) else { continue };
        let Ok(names) = files_of(&text) else { continue };
        let mut files = Vec::new();
        for n in names {
            match crate::update::http_get(&format!("{base}/{n}")) {
                Ok(b) => files.push((n, b)),
                Err(_) => files.clear(),
            }
        }
        let Some(remote) = digest(&text, &files) else { continue };
        if Some(remote.as_str()) != digest_of(&e.id).as_deref() {
            let seen = known().join(&e.id).join("seen.txt");
            crate::applog::info("add-ons", &format!("{}: the files on GitHub differ from the installed ones", e.id));
            if std::fs::read_to_string(&seen).ok().as_deref() != Some(remote.as_str()) {
                let _ = std::fs::write(seen, &remote);
                out.push((e.id, e.name, link.to_owned()));
            }
        }
    }
    out
}

pub fn install(id: &str) -> Result<(), String> {
    let folder = known().join(id);
    let to = dir().join(id);
    match std::fs::read_to_string(folder.join("link.txt")) {
        Ok(link) => {
            let base = raw_base(&link)?;
            let text = String::from_utf8(crate::update::http_get(&format!("{base}/addon.json"))?).map_err(|_| "addon.json is not text")?;
            whole(id, &text)?;
            let mut got = Vec::new();
            for name in files_of(&text)? {
                got.push((crate::update::http_get(&format!("{base}/{name}")).map_err(|e| format!("{name}: {e}"))?, name));
            }
            // Written only once all of it is here.
            for (bytes, name) in got {
                let target = to.join(&name);
                std::fs::create_dir_all(target.parent().unwrap_or(&to)).and_then(|_| std::fs::write(&target, bytes)).map_err(|e| e.to_string())?;
            }
            std::fs::create_dir_all(&to).and_then(|_| std::fs::write(to.join("addon.json"), text)).map_err(|e| e.to_string())?;
        }
        Err(_) => copy_from(&folder.join("addon.json"), &to)?,
    }
    pin(id);
    look_again(id);
    super::journal::line(id, "installed");
    set_on(id, true);
    Ok(())
}

/// Uninstalls `id` (to the Recycle Bin); its entry stays on the list.
pub fn uninstall(id: &str) -> bool {
    let folder = known().join(id);
    if !folder.join("addon.json").is_file() {
        // One put into the folder by hand: kept first, so it can be installed again.
        if copy_from(&dir().join(id).join("addon.json"), &folder).is_err() {
            let _ = std::fs::remove_dir_all(&folder);
        }
    }
    look_again(id);
    super::uninstall(id)
}

/// Takes `id` off the list, with whatever is kept of it.
pub fn forget(id: &str) -> Result<(), String> {
    if id.is_empty() || id.contains(['/', '\\', '.', ':']) {
        return Err("unknown add-on".into());
    }
    std::fs::remove_dir_all(known().join(id)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_translation_file_gets_the_texts_it_lacks_and_keeps_the_rest() {
        let guide = include_str!("../../docs/ADDONS.md");
        let example = guide.split("```json").nth(1).and_then(|t| t.split("```").next()).unwrap();
        let texts = texts_of("clock", example);
        assert_eq!(texts, ["Clock", "The time, on the taskbar", "Show the seconds"]);
        let folder = std::env::temp_dir().join(format!("bh-lang-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("pl.txt");
        std::fs::write(&file, "Clock = Zegar").unwrap();
        fill_in(&file, "Polski", &texts).unwrap();
        let once = std::fs::read_to_string(&file).unwrap();
        fill_in(&file, "Polski", &texts).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), once);
        assert_eq!(once, "Clock = Zegar\nThe time, on the taskbar = The time, on the taskbar\nShow the seconds = Show the seconds\n");
        // They come along when the add-on is added from its folder.
        std::fs::create_dir_all(folder.join("from/lang")).unwrap();
        std::fs::write(folder.join("from/lang/pl.txt"), &once).unwrap();
        std::fs::write(folder.join("from/clock.py"), "").unwrap();
        std::fs::write(folder.join("from/addon.json"), example).unwrap();
        copy_from(&folder.join("from/addon.json"), &folder.join("to")).unwrap();
        assert_eq!(std::fs::read_to_string(folder.join("to/lang/pl.txt")).unwrap(), once);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn links_become_raw_addresses() {
        assert_eq!(raw_base("https://github.com/a/b").unwrap(), "https://github.com/a/b/raw/HEAD");
        assert_eq!(raw_base("https://github.com/a/b.git/").unwrap(), "https://github.com/a/b/raw/HEAD");
        assert_eq!(raw_base("https://github.com/a/b/tree/main/x/clock").unwrap(), "https://github.com/a/b/raw/main/x/clock");
        assert_eq!(raw_base("https://github.com/a/b/blob/main/addon.json").unwrap(), "https://github.com/a/b/raw/main");
        for bad in ["http://github.com/a/b", "https://evil.com/a/b", "https://github.com/a", "https://github.com/a/b/tree/main/../x", "https://github.com/a/b/issues/1"] {
            assert!(raw_base(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_changed_file_is_another_add_on() {
        let a = digest("{}", &[("a.ps1".into(), b"one".to_vec())]);
        assert_eq!(a, digest("{}", &[("a.ps1".into(), b"one".to_vec())]));
        assert_ne!(a, digest("{}", &[("a.ps1".into(), b"two".to_vec())]));
        assert_ne!(a, digest("{}", &[("b.ps1".into(), b"one".to_vec())]));
        assert_ne!(a, digest("{ }", &[("a.ps1".into(), b"one".to_vec())]));
    }

    #[test]
    fn files_stay_inside_the_add_on() {
        assert_eq!(files_of(r#"{"files":["a.ps1","lib/b.ps1"]}"#).unwrap().len(), 2);
        for bad in ["../x", "C:/x", "/x", "a\\b", "a/../b", ".git", ""] {
            let json = format!(r#"{{"files":[{}]}}"#, format!("{bad:?}"));
            assert!(files_of(&json).is_err(), "{bad}");
        }
        assert!(id_of("Music").is_err() && id_of("..").is_err() && id_of("con").is_err());
        assert_eq!(id_of("My Clock").unwrap(), "my-clock");
    }
}
