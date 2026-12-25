//! The log file the program writes as it runs, so that a feedback report can carry what
//! happened (Send feedback in the menu), and so that a problem can be found afterwards: what
//! started, which add-ons run, what failed and why, and a crash with where it happened. It keeps
//! to about a megabyte (the newest half stays when it is cut). The official add-ons write to the
//! same file, tagged with their name.
use std::io::Write;

const MAX_BYTES: u64 = 1024 * 1024;
const KEEP_BYTES: usize = 512 * 1024;

pub fn path() -> std::path::PathBuf {
    // The tests' lines do not belong in the log of the BatteryHub that runs here.
    let dir = if cfg!(test) { std::env::temp_dir().join("BatteryHub-tests") } else { crate::util::data_dir(crate::install::TASKBAR.short) };
    dir.join("BatteryHub.log")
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
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    let args: Vec<String> = std::env::args().skip(1).map(|a| a.chars().take(40).collect()).collect();
    line(&format!(
        "start BatteryHub {}, Windows build {}, {}, pid {}, {exe}{}",
        crate::install::version_label(),
        crate::report::windows_build(),
        std::env::consts::ARCH,
        std::process::id(),
        if args.is_empty() { String::new() } else { format!(", arguments: {}", args.join(" ")) }
    ));
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current();
        // The backtrace's first lines tell where; the rest is cut to keep the log short.
        let trace: String = std::backtrace::Backtrace::force_capture().to_string().chars().take(2500).collect();
        line(&format!("ERROR [crash] thread {}: {info} | {}", thread.name().unwrap_or("unnamed"), trace.replace('\n', " | ")));
    }));
}

/// A line of the log with its kind and the part of the program it is from.
pub fn info(tag: &str, msg: &str) {
    line(&format!("INFO [{tag}] {msg}"));
}

pub fn warn(tag: &str, msg: &str) {
    line(&format!("WARN [{tag}] {msg}"));
}

pub fn error(tag: &str, msg: &str) {
    line(&format!("ERROR [{tag}] {msg}"));
}

pub fn line(msg: &str) {
    let file = path();
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let t = crate::dashboard::local(crate::history::now_secs());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
        // One write for the whole line, so lines of two threads never mix.
        let _ = f.write_all(format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}  {}\n", t.year, t.month, t.day, t.hour, t.minute, t.second, msg.replace(['\r', '\n'], " ")).as_bytes());
    }
}

/// The newest `max` bytes of the log, from a line start; empty when there is no log.
pub fn tail(max: usize) -> String {
    let Ok(bytes) = std::fs::read(path()) else { return String::new() };
    let from = bytes.len().saturating_sub(max);
    let from = if from == 0 { 0 } else { bytes[from..].iter().position(|&b| b == b'\n').map_or(from, |i| from + i + 1) };
    String::from_utf8_lossy(&bytes[from..]).into_owned()
}
