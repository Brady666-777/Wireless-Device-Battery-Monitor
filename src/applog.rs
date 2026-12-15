//! A small log file the program writes as it runs, so that a feedback report can carry what
//! happened (Send feedback in the menu). It keeps to about a quarter of a megabyte.
use std::io::Write;

const MAX_BYTES: u64 = 256 * 1024;
const KEEP_BYTES: usize = 128 * 1024;

pub fn path() -> std::path::PathBuf {
    crate::util::data_dir(crate::install::TASKBAR.short).join("BatteryHub.log")
}

/// Called once at start: a log that has grown too long is cut to its newest half, the start is
/// noted, and a crash leaves its message behind.
pub fn init() {
    let file = path();
    if std::fs::metadata(&file).is_ok_and(|m| m.len() > MAX_BYTES)
        && let Ok(bytes) = std::fs::read(&file)
    {
        let from = bytes.len().saturating_sub(KEEP_BYTES);
        let from = bytes[from..].iter().position(|&b| b == b'\n').map_or(from, |i| from + i + 1);
        let _ = std::fs::write(&file, &bytes[from..]);
    }
    line(&format!("start BatteryHub {}, Windows build {}", crate::install::version_label(), crate::report::windows_build()));
    std::panic::set_hook(Box::new(|info| line(&format!("crash: {info}"))));
}

pub fn line(msg: &str) {
    let file = path();
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let t = crate::dashboard::local(crate::history::now_secs());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
        let _ = writeln!(f, "{:04}-{:02}-{:02} {:02}:{:02}:{:02}  {}", t.year, t.month, t.day, t.hour, t.minute, t.second, msg.replace(['\r', '\n'], " "));
    }
}

/// The newest `max` bytes of the log, from a line start; empty when there is no log.
pub fn tail(max: usize) -> String {
    let Ok(bytes) = std::fs::read(path()) else { return String::new() };
    let from = bytes.len().saturating_sub(max);
    let from = if from == 0 { 0 } else { bytes[from..].iter().position(|&b| b == b'\n').map_or(from, |i| from + i + 1) };
    String::from_utf8_lossy(&bytes[from..]).into_owned()
}
