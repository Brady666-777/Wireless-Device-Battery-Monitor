//! How long real switches of the noise control took, step by step, for a look after trying it by
//! hand: `%LOCALAPPDATA%\BatteryHub\<edition>\SonySwitch.log`. No addresses, device names the user
//! chose or packets. Tests never write there.
use super::Version;
use super::noise::{Error, Mode};
use std::path::{Path, PathBuf};

/// The log is cut to its newer half past this.
const MAX_BYTES: usize = 64 * 1024;

const HEAD: &str = "BatteryHub: switches of Sony noise control on real headphones. Times in ms, - = the step was not needed.\n";

/// A monotonic clock every process reads alike (QueryPerformanceCounter), in microseconds.
pub fn now_us() -> u64 {
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    let (mut at, mut per) = (0i64, 0i64);
    unsafe {
        let _ = QueryPerformanceCounter(&mut at);
        let _ = QueryPerformanceFrequency(&mut per);
    }
    (at.max(0) as u128 * 1_000_000 / per.max(1) as u128) as u64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Card,
    Tab,
}

/// A click on a mode: where, when, and how long the process that owns the channel took to hear it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Click {
    pub source: Source,
    pub at_us: u64,
    /// Only when it came from another process.
    pub ipc_us: Option<u64>,
}

/// The steps of one switch, in microseconds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Steps {
    pub queue: u64,
    /// Finding the pair and opening the channel. None: the open one was used.
    pub connect: Option<u64>,
    /// The first question, and what the pair can do when that was not known.
    pub handshake: Option<u64>,
    pub read: Option<u64>,
    pub write: Option<u64>,
    pub confirm: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Switch {
    pub click: Click,
    pub model: String,
    pub version: Option<Version>,
    pub wanted: Mode,
    /// The mode read back, and whether it is the one asked for.
    pub result: Result<(Mode, bool), Error>,
    pub total: u64,
    pub steps: Steps,
}

impl Switch {
    pub fn line(&self) -> String {
        let ms = |us: u64| format!("{}.{}", us / 1000, us % 1000 / 100);
        let step = |us: Option<u64>| us.map_or("-".to_string(), ms);
        let s = &self.steps;
        let (confirmed, result) = match self.result {
            Ok((mode, true)) => (mode.name(), "ok"),
            Ok((mode, false)) => (mode.name(), "other-mode"),
            Err(Error::Disconnected) => ("-", "disconnected"),
            Err(Error::Unavailable) => ("-", "no-answer"),
            Err(Error::Unconfirmed) => ("-", "not-confirmed"),
            Err(Error::Unsupported) => ("-", "not-supported"),
        };
        format!(
            "from={} model={:?} protocol={} session={} wanted={} confirmed={confirmed} result={result} total={} ipc={} queue={} connect={} handshake={} read={} write={} confirm={}",
            if self.click.source == Source::Card { "card" } else { "tab" },
            super::noise::safe_model(&self.model).unwrap_or("unknown"),
            self.version.map_or("-", Version::name),
            if s.connect.is_some() { "new" } else { "kept" },
            self.wanted.name(),
            ms(self.total),
            step(self.click.ipc_us),
            ms(s.queue),
            step(s.connect),
            step(s.handshake),
            step(s.read),
            step(s.write),
            step(s.confirm),
        )
    }
}

pub fn path(edition: &str) -> PathBuf {
    crate::util::data_dir(edition).join("SonySwitch.log")
}

/// Adds a line with the local time to the log.
pub fn append(path: &Path, line: &str) -> std::io::Result<()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let mut text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => HEAD.to_string(),
        Err(e) => return Err(e),
    };
    text.push_str(&format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02} {line}\n", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond));
    if text.len() > MAX_BYTES {
        let half = text.len() - MAX_BYTES / 2;
        let from = text.bytes().enumerate().skip(half).find(|b| b.1 == b'\n').map_or(0, |b| b.0 + 1);
        text = format!("{HEAD}{}", &text[from..]);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_names_every_step() {
        let s = Switch {
            click: Click { source: Source::Tab, at_us: 0, ipc_us: Some(1_250) },
            model: "ULT WEAR".into(),
            version: Some(Version::V2),
            wanted: Mode::Off,
            result: Ok((Mode::Off, true)),
            total: 161_900,
            steps: Steps { queue: 90, read: Some(40_000), write: Some(39_510), confirm: Some(81_000), ..Default::default() },
        };
        assert_eq!(
            s.line(),
            "from=tab model=\"ULT WEAR\" protocol=V2 session=kept wanted=off confirmed=off result=ok total=161.9 ipc=1.2 queue=0.0 connect=- handshake=- read=40.0 write=39.5 confirm=81.0"
        );
    }

    #[test]
    fn the_log_stays_small_and_keeps_the_newest() {
        let dir = std::env::temp_dir().join(format!("bh-sony-log-{}", std::process::id()));
        let file = dir.join("SonySwitch.log");
        for i in 0..900 {
            append(&file, &format!("line {i} {}", "x".repeat(100))).unwrap();
        }
        let text = std::fs::read_to_string(&file).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(text.len() <= MAX_BYTES && text.starts_with(HEAD));
        assert!(text.contains("line 899 ") && !text.contains("line 0 "));
        assert!(text.lines().skip(1).all(|l| l.contains(" line ")));
    }

    #[test]
    fn the_clock_goes_forward_in_real_time() {
        let a = now_us();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!((15_000..2_000_000).contains(&(now_us() - a)));
    }
}
