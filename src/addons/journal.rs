//! What happened to each add-on: `Addons\.logs\<id>.log` (started, stopped, with what exit code,
//! what it printed to stderr, what it said with `{"log":...}`, what was refused and why) and, while
//! something is wrong with it, `<id>.state` with the error's code. The dashboard shows both.
use crate::i18n::n_;
use std::io::Write;
use std::path::PathBuf;

const MAX_BYTES: u64 = 512 * 1024;
const DAY: u64 = 24 * 3600;

/// Why an add-on does not run: a code its page and its log show, and what exactly is wrong.
#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    pub code: &'static str,
    pub detail: String,
}

/// The codes, as docs/ADDONS.md lists them.
const CODES: [(&str, &str); 8] = [
    ("A101", n_("The add-on's manifest cannot be read.")),
    ("A102", n_("The manifest leaves questions unanswered: each needs yes (true) or no (false).")),
    ("A103", n_("An answer in the manifest is neither yes (true) nor no (false).")),
    ("A104", n_("The manifest says yes to something it does not describe, or no to something it describes.")),
    ("A201", n_("The add-on's file cannot be loaded or started.")),
    ("A202", n_("The add-on's files are not those you accepted.")),
    ("A203", n_("An add-on may run only its own files.")),
    ("A301", n_("The add-on ended by itself.")),
];

impl Fault {
    pub fn new(code: &str, detail: impl Into<String>) -> Self {
        Self { code: CODES.iter().find(|c| c.0 == code).map_or("A101", |c| c.0), detail: detail.into() }
    }

    /// For the user, in their language: code, what is wrong, what exactly.
    pub fn text(&self) -> String {
        let what = CODES.iter().find(|c| c.0 == self.code).map_or(String::new(), |c| crate::i18n::tr(c.1));
        format!("{} \u{b7} {what}{}{}", self.code, if self.detail.is_empty() { "" } else { " " }, self.detail)
    }
}

fn path(id: &str, kind: &str) -> PathBuf {
    super::dir().join(".logs").join(format!("{id}.{kind}"))
}

pub fn file(id: &str) -> PathBuf {
    path(id, "log")
}

pub fn line(id: &str, msg: &str) {
    let file = file(id);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Too long: the newest half stays.
    if std::fs::metadata(&file).is_ok_and(|m| m.len() > MAX_BYTES)
        && let Ok(all) = std::fs::read(&file)
    {
        let half = all.len() / 2;
        let from = all[half..].iter().position(|&b| b == b'\n').map_or(half, |i| half + i + 1);
        let _ = std::fs::write(&file, &all[from..]);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
        let _ = f.write_all(format!("{}  {}\n", stamp(crate::history::now_secs()), msg.replace(['\r', '\n'], " ")).as_bytes());
    }
}

/// The start of a line written at `secs`.
fn stamp(secs: u64) -> String {
    let t = crate::dashboard::local(secs);
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.year, t.month, t.day, t.hour, t.minute, t.second)
}

/// The logs keep the last 24 hours, whoever wrote the lines: looked at when BatteryHub starts and
/// every hour.
pub fn tidy() {
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now = crate::history::now_secs();
    if now.abs_diff(LAST.load(std::sync::atomic::Ordering::Relaxed)) < 3600 {
        return;
    }
    LAST.store(now, std::sync::atomic::Ordering::Relaxed);
    let since = stamp(now.saturating_sub(DAY));
    for file in std::fs::read_dir(super::dir().join(".logs")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "log")) {
        if let Ok(all) = std::fs::read(&file) {
            let kept = newer(&all, &since);
            if kept.len() < all.len() {
                let _ = std::fs::write(&file, kept);
            }
        }
    }
}

/// The lines from the first one written at `since` or later on.
fn newer<'a>(all: &'a [u8], since: &str) -> &'a [u8] {
    let mut from = 0;
    for line in all.split_inclusive(|&b| b == b'\n') {
        // A line without a time goes with the one before it.
        if line.first().is_some_and(u8::is_ascii_digit) && line.get(..since.len()).is_some_and(|t| t >= since.as_bytes()) {
            break;
        }
        from += line.len();
    }
    &all[from..]
}

/// What is wrong with the add-on now, if something is.
pub fn fault(id: &str) -> Option<Fault> {
    let text = std::fs::read_to_string(path(id, "state")).ok()?;
    let (code, detail) = text.split_once('\t')?;
    CODES.iter().any(|c| c.0 == code).then(|| Fault::new(code, detail.trim()))
}

/// Notes what is wrong (None: nothing is any more); a new fault also goes to both logs.
pub fn set_fault(id: &str, now: Option<&Fault>) {
    if fault(id).as_ref() == now {
        return;
    }
    match now {
        Some(f) => {
            let what = CODES.iter().find(|c| c.0 == f.code).map_or("", |c| c.1);
            line(id, &format!("ERROR {} {what} {}", f.code, f.detail));
            crate::applog::error("add-ons", &format!("{id}: {} {what} {}", f.code, f.detail));
            let _ = std::fs::write(path(id, "state"), format!("{}\t{}", f.code, f.detail.replace(['\r', '\n'], " ")));
        }
        None => drop(std::fs::remove_file(path(id, "state"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_keeps_the_last_day() {
        let log = b"2026-12-21 10:00:00  old\n  more of it\n2026-12-22 09:59:59  old\n2026-12-22 10:00:00  new\n  more\n2026-12-23 08:00:00  newer\n";
        assert_eq!(newer(log, "2026-12-22 10:00:00"), &log[log.len() - 59..]);
        assert_eq!(newer(log, "2026-12-20 10:00:00"), log);
        assert!(newer(log, "2026-12-24 10:00:00").is_empty());
    }

    #[test]
    fn a_fault_is_kept_until_it_is_gone() {
        let id = "test-journal";
        let f = Fault::new("A102", "offers: hover");
        set_fault(id, Some(&f));
        assert_eq!(fault(id), Some(f.clone()));
        assert!(f.text().starts_with("A102 ") && f.text().ends_with("offers: hover"));
        assert!(std::fs::read_to_string(file(id)).unwrap().contains("ERROR A102"));
        set_fault(id, None);
        assert_eq!(fault(id), None);
        let _ = std::fs::remove_file(file(id));
    }
}
