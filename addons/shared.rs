//! What the official add-ons share: the interface to BatteryHub and the add-on's own file.
//!
//! BatteryHub loads the DLL and calls `bh_addon_run` on a thread of its own. `poll` waits up to
//! `timeout_ms` for a command: its length (the text is in `buf`), -2 when none came, -1 when the
//! add-on is to end. `emit` hands over one line of the add-on protocol (docs/ADDONS.md) and
//! returns 0 when nobody listens any more; any thread of the add-on may call it, until
//! `bh_addon_run` returns.
use std::ffi::c_void;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::HSTRING;

/// One line in the add-on's own log (`Addons\\.logs\\<id>.log`, opened from its page) and in
/// BatteryHub's (`Taskbar\\BatteryHub.log`, sent with feedback), tagged with the add-on's id.
pub fn log(tag: &str, msg: &str) {
    use std::io::Write;
    let Some(base) = std::env::var_os("LOCALAPPDATA") else { return };
    let base = std::path::PathBuf::from(base).join("BatteryHub");
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let at = format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    let msg = msg.replace(['\r', '\n'], " ");
    for (file, line) in [
        (base.join("Taskbar").join("BatteryHub.log"), format!("{at}  add-on {tag}: {msg}\n")),
        (base.join("Addons").join(".logs").join(format!("{tag}.log")), format!("{at}  {msg}\n")),
    ] {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

/// A panic of the add-on is written to the log before the add-on ends (it is built to abort).
pub fn watch_panics(tag: &'static str) {
    std::panic::set_hook(Box::new(move |info| {
        let what = info.to_string().replace(['\r', '\n', '\t'], " ");
        log(tag, &format!("ERROR A301 crash: {what}"));
        // Shown on the add-on's page: this is the last thing it can say.
        if let Some(base) = std::env::var_os("LOCALAPPDATA") {
            let _ = std::fs::write(std::path::PathBuf::from(base).join(r"BatteryHub\Addons\.logs").join(format!("{tag}.state")), format!("A301\t{what}"));
        }
    }));
}

pub type Poll = extern "C" fn(ctx: *mut c_void, buf: *mut u8, cap: usize, timeout_ms: u32) -> i32;
pub type Emit = extern "C" fn(ctx: *mut c_void, line: *const u8, len: usize) -> i32;

pub struct Host {
    pub ctx: *mut c_void,
    pub poll: Poll,
    pub emit: Emit,
}

// One thread of the add-on polls, any of them may emit (BatteryHub takes one line at a time).
unsafe impl Send for Host {}
unsafe impl Sync for Host {}

pub enum Got {
    Command(String),
    Nothing,
    End,
}

impl Host {
    /// A command, or nothing within `ms`. `set <key> <value>` is taken here: the add-on keeps it in
    /// its own file (see `keep`) and the caller sees nothing, then reads its settings again.
    pub fn wait(&self, ms: u32) -> Got {
        let mut buf = [0u8; 1024];
        match (self.poll)(self.ctx, buf.as_mut_ptr(), buf.len(), ms) {
            -1 => Got::End,
            n if n >= 0 => {
                let line = String::from_utf8_lossy(&buf[..n as usize]).trim().to_owned();
                match line.strip_prefix("set ").and_then(|r| r.split_once(' ').or(Some((r, "")))) {
                    Some((key, value)) => {
                        keep(key, value);
                        Got::Nothing
                    }
                    None => Got::Command(line),
                }
            }
            _ => Got::Nothing,
        }
    }

    pub fn say(&self, line: &str) -> bool {
        (self.emit)(self.ctx, line.as_ptr(), line.len()) != 0
    }
}

// ---- the add-on's own file ----------------------------------------------------------------
// Everything the add-on keeps (its settings, its shortcuts, where its widgets are) is in
// `settings.ini` in its folder, a line "key=value" each. The add-on writes it; BatteryHub only
// reads it, and asks for a change with `set <key> <value>`.

static FILE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
static KEPT: std::sync::Mutex<Option<std::collections::BTreeMap<String, String>>> = std::sync::Mutex::new(None);

/// The add-on's own folder, once `init` was told it.
#[allow(dead_code)]
pub fn home() -> std::path::PathBuf {
    FILE.get().and_then(|f| f.parent()).map(Into::into).unwrap_or_default()
}

/// At the add-on's start: its file. When there is none yet, what BatteryHub kept for it before
/// (`old`: the name it had there, the key here) is taken over once, and never again: an add-on
/// uninstalled and installed anew starts afresh.
pub fn init(folder: &std::path::Path, old: &[(&str, &str)]) {
    let file = folder.join("settings.ini");
    let _ = FILE.set(file.clone());
    let mut kept: std::collections::BTreeMap<String, String> = std::fs::read_to_string(&file)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim_end_matches('\r').to_owned()))
        .filter(|(k, _)| !k.is_empty())
        .collect();
    let fresh = !file.exists();
    if first_time(folder) && fresh {
        take_over(&mut kept, old);
    }
    *KEPT.lock().unwrap_or_else(|e| e.into_inner()) = Some(kept);
    if fresh {
        write_kept();
    }
}

static FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The add-on in `folder` runs for the first time ever on this account (kept beside the old values).
fn first_time(folder: &std::path::Path) -> bool {
    use windows::Win32::System::Registry::{REG_DWORD, RegSetKeyValueW};
    let name = format!("Addon.{}.TakenOver", folder.file_name().unwrap_or_default().to_string_lossy());
    let first = old_value(&name).is_none();
    if first {
        let one = 1u32;
        let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from("Software\\BatteryHub\\Taskbar"), &HSTRING::from(name), REG_DWORD.0, Some((&one as *const u32).cast()), 4) };
    }
    FIRST.store(first, std::sync::atomic::Ordering::Relaxed);
    first
}

fn take_over(kept: &mut std::collections::BTreeMap<String, String>, old: &[(&str, &str)]) {
    for (name, key) in old {
        if let Some(v) = old_value(name) {
            kept.insert((*key).to_owned(), v);
        }
    }
}

/// Takes over what BatteryHub kept (see `init`, once too) for an add-on that has a file already.
#[allow(dead_code)]
pub fn import(old: &[(&str, &str)]) {
    if !FIRST.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    take_over(KEPT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default), old);
    write_kept();
}

fn write_kept() {
    let Some(file) = FILE.get() else { return };
    let text: String = KEPT.lock().unwrap_or_else(|e| e.into_inner()).iter().flatten().map(|(k, v)| format!("{k}={v}\n")).collect();
    // A whole new file, then put in place: never half a file.
    let new = file.with_extension("ini.new");
    if std::fs::write(&new, text).is_ok() && std::fs::rename(&new, file).is_err() {
        let _ = std::fs::remove_file(&new);
    }
}

/// Keeps `value` under `key` in the add-on's file (an empty value removes it).
pub fn keep(key: &str, value: &str) {
    if key.is_empty() || key.contains(['=', '\n', '\r']) || value.contains(['\n', '\r']) {
        return;
    }
    {
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        let all = kept.get_or_insert_with(Default::default);
        if value.is_empty() {
            all.remove(key);
        } else {
            all.insert(key.to_owned(), value.to_owned());
        }
    }
    write_kept();
}

/// A text the add-on keeps; empty when it is not set.
pub fn setting(key: &str) -> String {
    KEPT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|k| k.get(key).cloned()).unwrap_or_default()
}

/// A switch the add-on keeps (a number): `default` when it is not set.
#[allow(dead_code)]
pub fn flag(key: &str, default: bool) -> bool {
    setting(key).trim().parse::<u32>().map_or(default, |v| v != 0)
}

/// A number the add-on keeps: `default` when it is not set.
#[allow(dead_code)]
pub fn number(key: &str, default: u32) -> u32 {
    setting(key).trim().parse().unwrap_or(default)
}

#[allow(dead_code)]
pub fn set_number(key: &str, v: u32) {
    keep(key, &v.to_string());
}

/// What BatteryHub kept under `name` (or `key\\name`) before the add-ons kept their own: a number or a text.
fn old_value(name: &str) -> Option<String> {
    use windows::Win32::System::Registry::RRF_RT_REG_DWORD;
    let (key, name) = match name.rsplit_once('\\') {
        Some((sub, name)) => (format!("Software\\BatteryHub\\Taskbar\\{sub}"), name),
        None => ("Software\\BatteryHub\\Taskbar".to_owned(), name),
    };
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let (mut v, mut size) = (0u32, 4u32);
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, &key, &name, RRF_RT_REG_DWORD, None, Some((&mut v as *mut u32).cast()), Some(&mut size)) };
    if r.0 == 0 {
        return Some(v.to_string());
    }
    let mut buf = [0u16; 512];
    let mut size = 1024u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, &key, &name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut size)) };
    (r.0 == 0).then(|| String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())]))
}

/// What there is to choose from, for the dashboard: `choices.txt`, a line "id<TAB>name" each,
/// with "<TAB>picture" where there is one (a file in the add-on's folder).
#[allow(dead_code)]
pub fn offer(folder: &std::path::Path, choices: &[(String, String, String)], last: &mut String) {
    let text: String = choices.iter().map(|c| format!("{}\t{}{}{}\n", c.0, c.1.replace(['\t', '\n'], " "), if c.2.is_empty() { "" } else { "\t" }, c.2)).collect();
    if text != *last && std::fs::write(folder.join("choices.txt"), &text).is_ok() {
        *last = text;
    }
}

/// # Safety
/// `folder` points at `len` UTF-16 units: the add-on's folder.
pub unsafe fn folder(folder: *const u16, len: usize) -> std::path::PathBuf {
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(folder, len) }).into()
}
