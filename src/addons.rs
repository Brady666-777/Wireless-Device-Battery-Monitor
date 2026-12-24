//! Add-ons: folders in `%LOCALAPPDATA%\BatteryHub\Addons`, each with an `addon.json` and a program
//! that prints what its widget shows (docs/ADDONS.md). Shared by the taskbar program, which runs
//! them, and the dashboard, which lists them.
use crate::i18n::n_;
use crate::util::reg_get_dword;
use std::path::{Path, PathBuf};
use windows::Data::Json::JsonObject;
use windows::core::HSTRING;

/// An add-on of the project's own: a DLL from addons/dist in BatteryHub's repository, loaded into
/// BatteryHub's process. This list is all BatteryHub knows of them.
pub struct Official {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// Its icon in the dashboard (Segoe Fluent Icons).
    pub glyph: &'static str,
    /// What its file is called: BatteryHub-<file>-Addon-x64.dll.
    file: &'static str,
    /// SHA-256 of the add-on as it was built together with this BatteryHub (the build sets these).
    built_with: Option<&'static str>,
    /// The switches it had as a part of BatteryHub, before 3.0: whoever had one on gets the add-on.
    was: &'static [&'static str],
}

pub const OFFICIAL: [Official; 3] = [
    Official { id: "components", name: n_("Components"), description: n_("CPU, GPU, RAM, temperatures and network speed on the taskbar"), glyph: "\u{E950}", file: "Components", built_with: option_env!("BH_ADDON_SHA_COMPONENTS"), was: &["SystemStats", "CpuTemperature", "GpuTemperature", "NetworkSpeed"] },
    Official { id: "music", name: n_("Music"), description: n_("What is playing, with the player's buttons"), glyph: "\u{E8D6}", file: "Music", built_with: option_env!("BH_ADDON_SHA_MUSIC"), was: &["MusicWidget"] },
    Official { id: "microphone", name: n_("Microphone"), description: n_("Your microphone on the taskbar: a click mutes and unmutes it"), glyph: "\u{E720}", file: "Microphone", built_with: option_env!("BH_ADDON_SHA_MICROPHONE"), was: &[] },
];

fn official(id: &str) -> Option<&'static Official> {
    OFFICIAL.iter().find(|o| o.id == id)
}

/// The icon, name and description of an add-on as it gives them itself, in the user's language. The
/// list above speaks only for an official one that is not there to be asked.
pub fn about(id: &str) -> Option<(String, String, String)> {
    let Some(o) = official(id) else {
        return unofficial::entries().into_iter().find(|e| e.id == id).map(|e| (e.glyph, crate::i18n::tr(&e.name), crate::i18n::tr(&e.description)));
    };
    let own = installed(id).then(|| widget::look(id, |m| m.as_ref().ok().filter(|m| !m.name.is_empty()).map(|m| (m.icon.map_or(o.glyph.into(), String::from), crate::i18n::tr(&m.name), crate::i18n::tr(&m.description))))).flatten();
    Some(own.unwrap_or_else(|| (o.glyph.into(), crate::i18n::tr(o.name), crate::i18n::tr(o.description))))
}

/// The add-on's file in addons/dist/<version> of the repository.
pub fn asset(id: &str) -> Option<String> {
    Some(format!("BatteryHub-{}-Addon-{}.dll", official(id)?.file, if cfg!(target_arch = "aarch64") { "aarch64" } else { "x64" }))
}

fn program(id: &str) -> PathBuf {
    dir().join(id).join("addon.dll")
}

pub fn installed(id: &str) -> bool {
    program(id).is_file()
}

/// Changes when the add-on's file does: a running add-on is then started again.
pub fn stamp(id: &str) -> u64 {
    let changed = std::fs::metadata(program(id)).and_then(|m| m.modified()).ok();
    changed.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64)
}

/// The file to load: a copy named by its content, so the add-on's own file is never locked and an
/// update is loaded as the new file it is.
pub fn loadable(id: &str) -> Option<PathBuf> {
    let bytes = std::fs::read(program(id)).ok()?;
    let name = format!("run-{}.dll", &crate::update::sha256_hex(&bytes).ok()?[..16]);
    let folder = dir().join(id);
    for old in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
        let n = old.file_name().to_string_lossy().into_owned();
        if n.starts_with("run-") && n.ends_with(".dll") && n != name {
            // One still loaded stays until the next start.
            let _ = std::fs::remove_file(old.path());
        }
    }
    let path = folder.join(name);
    // Its name says what is in it; one that was cut short while it was written has another size.
    if std::fs::metadata(&path).map_or(0, |m| m.len()) != bytes.len() as u64 {
        std::fs::write(&path, &bytes).ok()?;
    }
    Some(path)
}

/// Installs the official add-on `id` from its file's bytes (downloaded, or a file the user chose).
pub fn install(id: &str, bytes: &[u8]) -> Result<(), String> {
    let done = install_inner(id, bytes);
    match &done {
        Ok(()) => crate::applog::info("add-ons", &format!("installed {id} ({} bytes)", bytes.len())),
        Err(e) => crate::applog::error("add-ons", &format!("install of {id} failed: {e}")),
    }
    done
}

fn install_inner(id: &str, bytes: &[u8]) -> Result<(), String> {
    if asset(id).is_none() {
        return Err("unknown add-on".into());
    }
    if !bytes.starts_with(b"MZ") {
        return Err("this is not an add-on file".into());
    }
    std::fs::create_dir_all(dir().join(id)).and_then(|_| std::fs::write(program(id), bytes)).map_err(|e| e.to_string())?;
    look_again(id);
    save(&format!("Addon.{id}.removed"), 0);
    save(&format!("Addon.{id}.held"), 0);
    set_on(id, true);
    Ok(())
}

pub fn remove(id: &str) -> Result<(), String> {
    crate::applog::info("add-ons", &format!("removing {id}"));
    set_on(id, false);
    save(&format!("Addon.{id}.removed"), 1);
    // Declined: it stays until BatteryHub is uninstalled.
    if admin::left().contains(&id) {
        let _ = std::env::current_exe().is_ok_and(|exe| admin::take_away(&exe, id));
    }
    look_again(id);
    std::fs::remove_file(program(id)).map_err(|e| e.to_string())?;
    for f in std::fs::read_dir(dir().join(id)).into_iter().flatten().flatten() {
        // The loaded copy goes at a later start.
        let _ = std::fs::remove_file(f.path());
    }
    Ok(())
}

/// The official add-ons of earlier versions, as they were known when this BatteryHub was built
/// (build-release.ps1): `file/sha256/version`, separated by `;`, oldest first.
const OLDER: &str = match option_env!("BH_ADDON_OLDER") {
    Some(list) => list,
    None => "",
};

/// (version, sha256) of the file `name` in `list`, newest first.
fn older_in(list: &'static str, name: &str) -> Vec<(&'static str, &'static str)> {
    let one = |e: &'static str| {
        let mut p = e.split('/');
        Some((p.next()?, p.next()?, p.next()?))
    };
    list.split(';').filter_map(one).filter(|e| e.0 == name).map(|e| (e.2, e.1)).rev().collect()
}

/// The earlier versions of the add-on `id` that can be downloaded: (version, sha256), newest first.
pub fn older(id: &str) -> Vec<(&'static str, &'static str)> {
    asset(id).map(|name| older_in(OLDER, &name)).unwrap_or_default().into_iter().filter(|o| o.0.starts_with('v')).collect()
}

/// Downloads one of `older`: only the file this BatteryHub knows the checksum of.
pub fn download_older(id: &str, (version, sha): (&str, &str)) -> Result<Vec<u8>, String> {
    let name = asset(id).ok_or("unknown add-on")?;
    let data = crate::update::http_get(&format!("https://github.com/{}/raw/main/addons/dist/{version}/{name}", crate::update::REPO))?;
    if !crate::update::sha256_hex(&data)?.eq_ignore_ascii_case(sha) {
        return Err("checksum mismatch".into());
    }
    Ok(data)
}

/// The user chose an older version of `id`: it is not updated by itself until a new one is installed.
pub fn hold(id: &str) {
    save(&format!("Addon.{id}.held"), 1);
}

#[cfg(test)]
#[test]
fn older_versions_are_known_by_their_file() {
    let list = "a.dll/11/v3.0;b.dll/22/v3.0;a.dll/33/v3.1";
    assert_eq!(older_in(list, "a.dll"), [("v3.1", "33"), ("v3.0", "11")]);
    assert!(older_in(list, "c.dll").is_empty() && older_in("", "a.dll").is_empty());
}

/// A file the user chose is taken only if it is the official add-on `id`, byte for byte: the one
/// built with this BatteryHub, the one in this version's signed release, or an older one (then its
/// version is the answer).
pub fn verify_file(id: &str, bytes: &[u8]) -> Result<Option<&'static str>, String> {
    let have = crate::update::sha256_hex(bytes)?;
    crate::applog::info("add-ons", &format!("a file for {id} was offered, sha256 {}", &have[..16]));
    if official(id).and_then(|o| o.built_with).is_some_and(|h| h.eq_ignore_ascii_case(&have)) || release_sums().and_then(|s| expected(&s, id)).is_ok_and(|h| h == have) {
        return Ok(None);
    }
    if let Some((version, _)) = asset(id).and_then(|name| older_in(OLDER, &name).into_iter().find(|o| o.1.eq_ignore_ascii_case(&have))) {
        return Ok(Some(version));
    }
    crate::applog::warn("add-ons", &format!("the file offered for {id} is not the official one"));
    Err(format!(
        "{}\n\n{}",
        crate::i18n::tr(n_("This file is not the official add-on for this BatteryHub. It was not installed.")),
        crate::i18n::tr(n_("Maybe it was a mistake: a file for the other processor (x64 or aarch64), or the button of another add-on. Check both and try again."))
    ))
}

#[cfg(test)]
#[test]
fn another_file_is_not_an_official_add_on() {
    assert!(verify_file("no-such-add-on", b"MZ").is_err());
}

/// The checksums of this version's add-ons, signature checked like a setup's.
fn release_sums() -> Result<String, String> {
    let base = source_url();
    let sums = crate::update::http_get(&format!("{base}/SHA256SUMS.txt"))?;
    if let Some(key) = crate::update::release_key() {
        let sig = crate::update::http_get(&format!("{base}/SHA256SUMS.txt.sig"))?;
        if !crate::update::decode_sig(&sig).is_some_and(|s| crate::update::verify_signature(&sums, &s, &key)) {
            return Err("the release signature does not match this program's release key".into());
        }
    }
    Ok(String::from_utf8_lossy(&sums).into_owned())
}

/// Add-ons live in the repository, not on the release page, in a folder per version. An update of
/// one is a new file and new signed checksums in that folder.
fn source_url() -> String {
    format!("https://github.com/{}/raw/main/addons/dist/{}", crate::update::REPO, tag(crate::install::VERSION))
}

/// The release's tag, as build-release.ps1 names it: 3.0.0 is v3.0, 3.0.1 is v3.0.1.
fn tag(version: &str) -> String {
    format!("v{}", version.strip_suffix(".0").unwrap_or(version))
}

#[cfg(test)]
#[test]
fn add_ons_come_from_the_tag_of_this_version() {
    assert_eq!(tag("3.0.0"), "v3.0");
    assert_eq!(tag("3.0.1"), "v3.0.1");
}

fn expected(sums: &str, id: &str) -> Result<String, String> {
    let name = asset(id).ok_or("unknown add-on")?;
    crate::update::expected_hash(sums, &name).ok_or_else(|| format!("{name} is not published for v{} yet", crate::install::VERSION))
}

/// Downloads the official add-on `id`, checked against the release's signed checksums.
pub fn download(id: &str) -> Result<Vec<u8>, String> {
    let Some(name) = asset(id) else { return Ok(Vec::new()) };
    let got = (|| {
        let expected = expected(&release_sums()?, id)?;
        let data = crate::update::http_get(&format!("{}/{name}", source_url()))?;
        if crate::update::sha256_hex(&data)? != expected {
            return Err("checksum mismatch".to_owned());
        }
        Ok(data)
    })();
    match &got {
        Ok(d) => crate::applog::info("add-ons", &format!("downloaded {name} ({} bytes), checksum matches", d.len())),
        Err(e) => crate::applog::warn("add-ons", &format!("download of {name} failed: {e}")),
    }
    got
}

/// Per installed official add-on: whether the release has another file than the installed one.
pub fn check_updates() -> Result<Vec<(&'static str, bool)>, String> {
    let mut out = Vec::new();
    let mut sums = None;
    for o in OFFICIAL.iter().filter(|o| installed(o.id)) {
        if sums.is_none() {
            sums = Some(release_sums()?);
        }
        let have = std::fs::read(program(o.id)).map_err(|e| e.to_string()).and_then(|b| crate::update::sha256_hex(&b))?;
        out.push((o.id, expected(sums.as_deref().unwrap_or_default(), o.id)? != have));
    }
    Ok(out)
}

/// Downloads `id` anew over the installed file, leaving its switch as it is.
pub fn update_one(id: &str) -> Result<(), String> {
    let was = is_on(id);
    crate::applog::info("add-ons", &format!("updating {id}"));
    install(id, &download(id)?)?;
    set_on(id, was);
    Ok(())
}

/// At BatteryHub's start, on a thread of the caller's.
pub fn update_all() {
    let own = |n: &str| reg_get_dword(crate::install::TASKBAR.settings_key, n).is_some_and(|v| v != 0);
    for o in OFFICIAL.iter().filter(|o| o.was.iter().any(|n| own(n)) && !installed(o.id) && !own(&format!("Addon.{}.removed", o.id))) {
        let _ = download(o.id).and_then(|b| install(o.id, &b));
    }
    if !auto_update() || !OFFICIAL.iter().any(|o| installed(o.id)) {
        return;
    }
    // Not while everything else starts.
    std::thread::sleep(std::time::Duration::from_secs(4));
    let found = check_updates();
    if let Err(e) = &found {
        crate::applog::warn("add-ons", &format!("the check for updates failed: {e}"));
    }
    for (id, newer) in found.unwrap_or_default() {
        if newer && !own(&format!("Addon.{id}.held")) && let Err(e) = update_one(id) {
            crate::applog::warn("add-ons", &format!("the update of {id} failed: {e}"));
        }
    }
}

/// What the add-on offers to choose from: (id, name).
pub fn choices(id: &str) -> Vec<Pick> {
    let folder = dir().join(id);
    let text = std::fs::read_to_string(folder.join("choices.txt")).unwrap_or_default();
    text.lines().filter_map(|l| pick(&folder, l)).collect()
}

/// One of the things to choose from: its id, its name and its picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pick {
    pub id: String,
    pub name: String,
    pub icon: Option<PathBuf>,
}

fn pick(folder: &std::path::Path, line: &str) -> Option<Pick> {
    let mut parts = line.splitn(3, '\t');
    let (id, name) = (parts.next()?.to_owned(), parts.next()?.to_owned());
    // Only a file in the add-on's own folder.
    let icon = parts.next().filter(|p| !p.is_empty() && std::path::Path::new(p).components().all(|c| matches!(c, std::path::Component::Normal(_)))).map(|p| folder.join(p));
    Some(Pick { id, name, icon })
}

#[test]
fn a_choice_may_have_a_picture_of_the_add_on_s_own() {
    let of = |l: &str| pick(std::path::Path::new("f"), l);
    assert_eq!(of("a\tA name"), Some(Pick { id: "a".into(), name: "A name".into(), icon: None }));
    assert_eq!(of("a\tA\ticons/a.png").and_then(|p| p.icon), Some(std::path::Path::new("f").join("icons/a.png")));
    assert!(of("a\tA\t../b.png").is_some_and(|p| p.icon.is_none()) && of("a\tA\tC:\\b.png").is_some_and(|p| p.icon.is_none()));
    assert_eq!(of("a"), None);
}

/// The setting that holds what was chosen from `choices` (the add-on's `choose` setting); empty:
/// no choice made.
pub fn choice_setting(id: &str) -> Option<String> {
    widget::manifest(id)?.settings.into_iter().find(|s| s.kind == "choose").map(|s| s.key)
}

type Poll = extern "C" fn(*mut std::ffi::c_void, *mut u8, usize, u32) -> i32;
type Emit = extern "C" fn(*mut std::ffi::c_void, *const u8, usize) -> i32;
type Run = unsafe extern "C" fn(*const u16, usize, *mut std::ffi::c_void, Poll, Emit);

struct Host<'a> {
    commands: std::sync::mpsc::Receiver<String>,
    /// Any thread of the add-on may say something: one line at a time.
    out: std::sync::Mutex<&'a mut (dyn FnMut(&str) -> bool + Send)>,
}

extern "C" fn poll(ctx: *mut std::ffi::c_void, buf: *mut u8, cap: usize, timeout_ms: u32) -> i32 {
    use std::sync::mpsc::RecvTimeoutError;
    let commands = unsafe { &(*(ctx as *const Host)).commands };
    match commands.recv_timeout(std::time::Duration::from_millis(timeout_ms.into())) {
        Ok(text) => {
            let n = text.len().min(cap);
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), buf, n) };
            n as i32
        }
        Err(RecvTimeoutError::Timeout) => -2,
        Err(RecvTimeoutError::Disconnected) => -1,
    }
}

extern "C" fn emit(ctx: *mut std::ffi::c_void, line: *const u8, len: usize) -> i32 {
    // Not `&Host`: another thread may be in `poll` with the receiver, which is that thread's alone.
    let out = unsafe { &(*(ctx as *const Host)).out };
    let text = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(line, len) });
    let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
    (*out)(&text) as i32
}

/// Runs the official add-on `id` on this thread, until `commands` is closed or `out` says nobody
/// listens. Returns at once when its file cannot be loaded (its journal says why).
pub fn run_dll(id: &str, commands: std::sync::mpsc::Receiver<String>, mut out: impl FnMut(&str) -> bool + Send) {
    use std::os::windows::ffi::OsStrExt;
    let loaded = dll(id).and_then(|dll| Ok((dll, export(dll, windows::core::s!("bh_addon_run")).ok_or_else(|| journal::Fault::new("A201", "bh_addon_run"))?)));
    let (dll, entry) = match loaded {
        Ok(l) => l,
        Err(f) => return journal::set_fault(id, Some(&f)),
    };
    let entry: Run = unsafe { std::mem::transmute(entry) };
    let folder: Vec<u16> = dir().join(id).as_os_str().encode_wide().collect();
    let mut host = Host { commands, out: std::sync::Mutex::new(&mut out) };
    draw::register(id, export(dll, windows::core::s!("bh_addon_draw")).unwrap_or(0));
    unsafe { entry(folder.as_ptr(), folder.len(), (&mut host as *mut Host).cast(), poll, emit) };
    draw::register(id, 0);
}

/// The official add-on's code, loaded once for each build of it and never unloaded: Windows may
/// still hold code of it (a WinRT callback) after it has returned.
pub fn dll(id: &str) -> Result<windows::Win32::Foundation::HMODULE, journal::Fault> {
    use std::os::windows::ffi::OsStrExt;
    static LOADED: std::sync::Mutex<Vec<(String, u64, isize)>> = std::sync::Mutex::new(Vec::new());
    let now = stamp(id);
    let mut all = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(l) = all.iter().find(|l| l.0 == id && l.1 == now && now != 0) {
        return Ok(windows::Win32::Foundation::HMODULE(l.2 as *mut _));
    }
    let file = loadable(id).ok_or_else(|| journal::Fault::new("A201", "addon.dll"))?;
    let path: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    let dll = unsafe { windows::Win32::System::LibraryLoader::LoadLibraryW(windows::core::PCWSTR(path.as_ptr())) }.map_err(|e| journal::Fault::new("A201", e.message()))?;
    all.retain(|l| l.0 != id);
    all.push((id.to_owned(), now, dll.0 as isize));
    Ok(dll)
}

/// The address of what `dll` exports as `name`.
pub fn export(dll: windows::Win32::Foundation::HMODULE, name: windows::core::PCSTR) -> Option<usize> {
    unsafe { windows::Win32::System::LibraryLoader::GetProcAddress(dll, name) }.map(|f| f as usize)
}

pub fn isolated(id: &str) -> bool {
    reg_get_dword(crate::install::TASKBAR.settings_key, &format!("Addon.{id}.isolated")).unwrap_or(0) != 0
}

pub fn set_isolated(id: &str, on: bool) {
    save(&format!("Addon.{id}.isolated"), on as u32);
}

/// What a keyboard shortcut can do: the add-on, the line it is sent, and the name of the action.
/// Whatever the add-ons that are installed say they can (their manifests).
#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub addon: String,
    pub command: String,
    pub name: String,
}

pub fn actions() -> Vec<Action> {
    ids()
        .into_iter()
        .filter_map(|id| widget::look(&id, |m| m.as_ref().ok().map(|m| m.actions.clone())).map(|a| (id, a)))
        .flat_map(|(id, actions)| actions.into_iter().map(move |(command, name)| Action { addon: id.clone(), command, name }))
        .collect()
}

fn shortcut_value(action: usize) -> String {
    actions().get(action).map_or_else(String::new, |a| format!("Key.{}.{}", a.addon, a.command))
}

/// The shortcut of `actions()[action]`: RegisterHotKey's modifiers in the high word, the key in the
/// low one. 0: none. The add-on keeps it in its own file.
pub fn shortcut(action: usize) -> u32 {
    actions().get(action).map_or(0, |a| store::number(&a.addon, &format!("Key.{}", a.command), 0))
}

/// False when the add-on is not running to keep it.
pub fn set_shortcut(action: usize, keys: u32) -> bool {
    actions().get(action).is_some_and(|a| store::set_number(&a.addon, &format!("Key.{}", a.command), keys))
}

/// Another action that already has these keys: one pair of keys never does two things.
pub fn shortcut_owner(keys: u32, except: usize) -> Option<usize> {
    (0..actions().len()).find(|&a| a != except && keys != 0 && shortcut(a) == keys)
}

/// Windows (another program) already has the keys of this action: the taskbar's try failed.
pub fn shortcut_taken(action: usize) -> bool {
    reg_get_dword(crate::install::TASKBAR.settings_key, &format!("{}.Taken", shortcut_value(action))).unwrap_or(0) != 0
}

pub fn set_shortcut_taken(action: usize, taken: bool) {
    save(&format!("{}.Taken", shortcut_value(action)), taken as u32);
}

/// While the dashboard waits for a shortcut to be pressed, none is taken by BatteryHub.
pub fn set_capturing(on: bool) {
    save("KeyCapture", if on { crate::history::now_secs() as u32 } else { 0 });
}

pub fn capturing() -> bool {
    let since = reg_get_dword(crate::install::TASKBAR.settings_key, "KeyCapture").unwrap_or(0);
    since != 0 && (crate::history::now_secs() as u32).wrapping_sub(since) < 20
}

/// A number setting of the add-on `id` (what its manifest names), or `default`: from the add-on's
/// own file (see store.rs).
pub fn setting(id: &str, key: &str, default: u32) -> u32 {
    store::number(id, key, default)
}

/// Asks the add-on to keep it. False when the add-on is not running: nothing changes.
pub fn set_setting(id: &str, key: &str, value: u32) -> bool {
    store::set_number(id, key, value)
}

/// The user switched the add-on's part of the shared widget off (its page, "Widgets").
pub fn hidden(id: &str) -> bool {
    !store::flag(id, "Show", true)
}

/// The user holds the add-on's widgets in place.
pub fn locked(id: &str) -> bool {
    store::flag(id, "Lock", false)
}

/// The key held while turning the wheel: 0 off, 1 Ctrl, 2 Shift, 3 Alt.
pub fn scroll_choice(id: &str, key: &str, default: u32) -> u32 {
    setting(id, key, default).min(3)
}

/// The virtual key of a "key + wheel" choice (0 off, 1 Ctrl, 2 Shift, 3 Alt).
pub fn scroll_key(choice: u32) -> Option<i32> {
    match choice {
        1 => Some(0x11),
        2 => Some(0x10),
        3 => Some(0x12),
        _ => None,
    }
}

/// BatteryHub's own switch: the add-ons are updated when it starts.
pub fn auto_update() -> bool {
    reg_get_dword(crate::install::TASKBAR.settings_key, "AddonAutoUpdate").is_none_or(|v| v != 0)
}

pub fn set_auto_update(on: bool) {
    save("AddonAutoUpdate", on as u32);
}

/// A yes / no setting of the add-on `id`.
pub fn option(id: &str, key: &str, default: bool) -> bool {
    store::flag(id, key, default)
}

pub fn set_option(id: &str, key: &str, on: bool) -> bool {
    store::set_number(id, key, on as u32)
}

pub mod admin;
pub mod draw;
pub mod journal;
pub mod store;
pub mod unofficial;
pub mod widget;

#[derive(Clone, Debug, PartialEq)]
pub struct Addon {
    pub id: String,
    pub name: String,
    pub description: String,
    /// It draws its widget itself (`kind` "draw"); else it says texts.
    pub draws: bool,
    pub run: Vec<String>,
}

pub fn dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join(r"BatteryHub\Addons")
}

pub fn parse(id: &str, text: &str) -> Option<Addon> {
    let o = JsonObject::Parse(&HSTRING::from(text.trim_start_matches('\u{feff}'))).ok()?;
    let get = |k: &str| o.GetNamedString(&HSTRING::from(k)).ok().map(|v| v.to_string());
    let draws = match get("kind")?.as_str() {
        "draw" => true,
        "text" => false,
        _ => return None,
    };
    let list = o.GetNamedArray(&HSTRING::from("run")).ok()?;
    let run = (0..list.Size().ok()?).map(|i| list.GetStringAt(i).map(|v| v.to_string())).collect::<Result<Vec<_>, _>>().ok()?;
    if run.first().is_none_or(|p| p.is_empty()) {
        return None;
    }
    Some(Addon { id: id.to_owned(), name: get("name")?, description: get("description").unwrap_or_default(), draws, run })
}

static IDS: std::sync::Mutex<Option<(std::time::Instant, Vec<String>)>> = std::sync::Mutex::new(None);

/// The ids of every installed add-on, the official ones first. The folder is read every few seconds.
pub fn ids() -> Vec<String> {
    if let Some((at, ids)) = IDS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && at.elapsed().as_secs() < 3
    {
        return ids.clone();
    }
    let ids: Vec<String> = OFFICIAL.iter().filter(|o| installed(o.id)).map(|o| o.id.to_owned()).chain(list().into_iter().map(|a| a.id)).collect();
    *IDS.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), ids.clone()));
    ids
}

/// An add-on came or went: its manifest and the list are read again.
pub fn look_again(id: &str) {
    widget::forget(id);
    *IDS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    // Its texts are in its own file.
    crate::i18n::set_language(&crate::i18n::current());
}

/// What the official add-ons say in the language `code`: their own translations, in the format of
/// BatteryHub's files. Each add-on takes the language for what it draws itself with this.
pub fn words(code: &str) -> Vec<String> {
    OFFICIAL.iter().filter(|o| installed(o.id)).filter_map(|o| words_of(o.id, code)).collect()
}

/// The same of one add-on.
pub fn words_of(id: &str, code: &str) -> Option<String> {
    type Words = unsafe extern "C" fn(*const u8, usize, *mut u8, usize) -> usize;
    let f: Words = unsafe { std::mem::transmute(export(dll(id).ok()?, windows::core::s!("bh_addon_words"))?) };
    let ask = |buf: &mut Vec<u8>| unsafe { f(code.as_ptr(), code.len(), buf.as_mut_ptr(), buf.len()) };
    let mut buf = vec![0; 8192];
    let n = ask(&mut buf);
    if n > buf.len() {
        buf = vec![0; n.min(1 << 20)];
        ask(&mut buf);
    }
    buf.truncate(n);
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// The installed add-ons that are not BatteryHub's, by name.
pub fn list() -> Vec<Addon> {
    let mut out: Vec<Addon> = std::fs::read_dir(dir())
        .into_iter()
        .flatten()
        .flatten()
        // The official ones are part of the program; a folder of an older test build is not one.
        .filter(|e| !OFFICIAL.iter().any(|o| *e.file_name() == *o.id))
        .filter_map(|e| parse(&e.file_name().to_string_lossy(), &std::fs::read_to_string(e.path().join("addon.json")).ok()?))
        .collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

fn save(name: &str, value: u32) {
    if let Some(k) = crate::install::create(crate::install::HKCU, crate::install::TASKBAR.settings_key) {
        k.set_dword(name, value);
    }
}

fn switch(id: &str) -> String {
    format!("Addon.{id}")
}

pub fn is_on(id: &str) -> bool {
    let kept = |name: &str| reg_get_dword(crate::install::TASKBAR.settings_key, name);
    // Not switched yet: as it was as a part of BatteryHub.
    kept(&switch(id)).map_or_else(|| official(id).is_some_and(|o| o.was.iter().any(|n| kept(n).is_some_and(|v| v != 0))), |v| v != 0)
}

pub fn set_on(id: &str, on: bool) {
    if is_on(id) != on {
        let what = if on { "on" } else { "off" };
        crate::applog::info("add-ons", &format!("{id} switched {what}"));
        journal::line(id, &format!("switched {what}"));
        // Tried anew: what was wrong before is found again if it still is.
        if on {
            journal::set_fault(id, None);
        }
    }
    save(&switch(id), on as u32);
}

/// The folder of `id` goes to the Recycle Bin.
pub fn uninstall(id: &str) -> bool {
    use windows::Win32::UI::Shell::{FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW, SHFileOperationW};
    if !list().iter().any(|a| a.id == id) {
        return false;
    }
    set_on(id, false);
    let path = dir().join(id);
    // The program is being ended by the taskbar program: its file is free a moment later.
    for _ in 0..15 {
        let from: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain([0, 0]).collect();
        let mut op = SHFILEOPSTRUCTW { wFunc: FO_DELETE, pFrom: windows::core::PCWSTR(from.as_ptr()), fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_NOERRORUI.0 | FOF_SILENT.0) as u16, ..Default::default() };
        if unsafe { SHFileOperationW(&mut op) } == 0 && !path.exists() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    false
}

/// The guide for add-on authors, on GitHub.
pub fn guide() -> String {
    format!("https://github.com/{}/blob/main/docs/ADDONS.md", crate::update::REPO)
}

pub fn open(program: &str, what: &Path) {
    let _ = std::process::Command::new(program).arg(what).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BatteryHub offers add-ons a place on the taskbar and in the dashboard, and knows nothing else
    /// of them: outside the list above, its code names none of them, nor a key, a command or a
    /// subject of theirs.
    #[test]
    fn batteryhub_knows_nothing_of_the_official_add_ons() {
        fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    sources(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let mut theirs: Vec<String> = ["lyrics", "spotify", "lrclib", "pawnio", "sysmon", "cputemp", "fahrenheit", "speedtest"].map(String::from).into();
        for o in &OFFICIAL {
            theirs.extend([format!("\"{}\"", o.id), format!("addon:{}", o.id), format!("batteryhub-{}-addon", o.file.to_lowercase())]);
            theirs.extend(o.was.iter().map(|w| format!("\"{}\"", w.to_lowercase())));
            let mut files = Vec::new();
            sources(&Path::new("addons").join(o.id).join("src"), &mut files);
            for f in files {
                let src = std::fs::read_to_string(f).unwrap();
                for part in src.split("\"key\":\"").skip(1) {
                    theirs.push(format!("\"{}\"", part.split('"').next().unwrap().to_lowercase()));
                }
            }
        }
        let mut files = Vec::new();
        sources(Path::new("src"), &mut files);
        sources(Path::new("installer/src"), &mut files);
        let mut found = Vec::new();
        for f in files.iter().filter(|f| !f.components().any(|c| c.as_os_str() == "drivers")) {
            let src = std::fs::read_to_string(f).unwrap();
            let own = src.split("\n#[cfg(test)]\nmod ").next().unwrap().split("\r\n#[cfg(test)]\r\nmod ").next().unwrap();
            for (n, line) in own.lines().enumerate().filter(|l| !l.1.trim_start().starts_with("Official { id:") && !l.1.contains("DeviceKind::")) {
                let low = line.to_lowercase();
                found.extend(theirs.iter().filter(|t| low.contains(t.as_str())).map(|t| format!("{}:{}: {t}", f.display(), n + 1)));
            }
        }
        assert!(found.is_empty(), "belongs in an add-on:\n{}", found.join("\n"));
    }

    #[test]
    fn official_add_ons_say_who_they_are() {
        for (o, src) in OFFICIAL.iter().zip([include_str!("../addons/components/src/lib.rs"), include_str!("../addons/music/src/widget.rs"), include_str!("../addons/microphone/src/lib.rs")]) {
            let says = format!("\"name\":\"{}\",\"description\":\"{}\",\"icon\":\"{:X}\"", o.name, o.description, o.glyph.chars().next().unwrap() as u32);
            assert!(src.contains(&says), "{says}");
        }
    }

    #[test]
    fn manifests() {
        assert!(!parse("c", r#"{"name":"Clock","kind":"text","run":["powershell","-File","a.ps1"]}"#).unwrap().draws);
        for bad in ["", "{}", r#"{"name":"x","kind":"video","run":["a"]}"#, r#"{"name":"x","kind":"text","run":[]}"#, r#"{"name":"x","kind":"text","run":[1]}"#] {
            assert!(parse("x", bad).is_none(), "{bad}");
        }
    }
}
