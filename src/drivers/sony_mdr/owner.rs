//! The one Bluetooth channel of each pair of Sony headphones.
//!
//! A pair takes a single channel, and opening one takes about a second (each question after that
//! about 40 ms). So one worker per pair does everything in turn: battery polls, the hover card's
//! and the headphones tab's requests. It keeps the channel KEEP long after a request of the user,
//! and closes it right after a battery poll. The taskbar program owns the pairs; a dashboard asks it
//! (dashboard::COPY_SOUND) and works here itself only when no taskbar program runs. A named mutex
//! makes sure of it: a process opens a channel only while it holds the pair's mutex.
use super::noise::{self, Caps, Error, Mode, Reading};
use super::timing::{Click, Steps, Switch, now_us};
use super::{Device, Hello, Session, Socket, Version, Wire, battery as ask_battery, earbuds_by_name, versions};
use crate::device::{DeviceKind, DeviceStatus};
use crate::drivers::bt_link::{Reading as Charge, connected};
use crate::util::Deadline;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The channel stays open this long after the user's last request.
const KEEP: Duration = Duration::from_secs(20);
/// After a battery poll: only for a request that is already waiting.
const LINGER: Duration = Duration::from_millis(50);
/// How often an open channel is looked after between requests.
const TICK: Duration = Duration::from_millis(100);
/// How long to wait for another process to let go of the pair.
const CLAIM_MS: u32 = 1500;
/// A pair that does not answer is asked again for this long before an error shows: the link can be
/// away for some seconds. Only what comes before a change is repeated, never the change.
const PATIENCE: Duration = Duration::from_secs(8);
const PAUSE: Duration = Duration::from_millis(400);
/// The longest one request may take on an open channel.
const REQUEST_MS: u64 = 6500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    pub result: Result<Reading, Error>,
    /// What the pair can do, once it has told.
    pub caps: Option<Caps>,
}

fn pack_mode(m: Mode) -> (u32, u32) {
    match m {
        Mode::Off => (1, 0),
        Mode::Ambient { level, voice } => (2, u32::from(level) | u32::from(voice) << 5),
        Mode::Cancel => (3, 0),
    }
}

fn unpack_mode(kind: u32, settings: u32) -> Option<Mode> {
    match kind {
        1 => Some(Mode::Off),
        2 => Some(Mode::Ambient { level: (settings & 31) as u8, voice: settings >> 5 & 1 == 1 }),
        3 => Some(Mode::Cancel),
        _ => None,
    }
}

impl Reply {
    /// Everything in the 32 bits a window message carries on every Windows. From the lowest: mode
    /// 2, its ambient settings 6, confirmed 1, error 3, kept ambient settings 1 + 6, abilities
    /// 1 + version 1 + type 6 + write 1.
    pub fn pack(&self) -> u32 {
        let mut v = match self.result {
            Ok(r) => {
                let (mode, settings) = pack_mode(r.mode);
                let kept = r.ambient.map_or(0, |(level, voice)| 1 | (u32::from(level) | u32::from(voice) << 5) << 1);
                mode | settings << 2 | u32::from(r.confirmed) << 8 | kept << 12
            }
            Err(Error::Disconnected) => 1 << 9,
            Err(Error::Unavailable) => 2 << 9,
            Err(Error::Unconfirmed) => 3 << 9,
            Err(Error::Unsupported) => 4 << 9,
        };
        if let Some(c) = self.caps {
            v |= (1 | u32::from(c.version == Version::V2) << 1 | u32::from(c.kind & 63) << 2 | u32::from(c.write) << 8) << 19;
        }
        v
    }

    pub fn unpack(v: u32) -> Self {
        let error = match v >> 9 & 7 {
            0 | 2 => Error::Unavailable,
            1 => Error::Disconnected,
            3 => Error::Unconfirmed,
            _ => Error::Unsupported,
        };
        let kept = v >> 12 & 127;
        let ambient = (kept & 1 == 1).then_some(((kept >> 1 & 31) as u8, kept >> 6 & 1 == 1));
        let result = match unpack_mode(v & 3, v >> 2 & 63) {
            Some(mode) if v >> 9 & 7 == 0 => Ok(Reading { mode, ambient, confirmed: v >> 8 & 1 == 1 }),
            _ => Err(error),
        };
        let c = v >> 19;
        let version = if c >> 1 & 1 == 1 { Version::V2 } else { Version::V1 };
        let caps = (c & 1 == 1).then_some(Caps { version, kind: (c >> 2 & 63) as u8, write: c >> 8 & 1 == 1 });
        Self { result, caps }
    }
}

/// A dashboard's request to the taskbar program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request<'a> {
    pub ticket: u32,
    pub wanted: Option<Mode>,
    /// When the mode was clicked (timing::now_us), 0 for a reading.
    pub at_us: u64,
    pub key: &'a str,
}

impl<'a> Request<'a> {
    pub fn encode(&self) -> Vec<u8> {
        let (mode, settings) = self.wanted.map_or((0, 0), pack_mode);
        let mut data = self.ticket.to_le_bytes().to_vec();
        data.extend_from_slice(&[mode as u8, settings as u8]);
        data.extend_from_slice(&self.at_us.to_le_bytes());
        data.extend_from_slice(self.key.as_bytes());
        data
    }

    pub fn decode(data: &'a [u8]) -> Option<Self> {
        let (head, key) = data.split_at_checked(14)?;
        let wanted = match head[4] {
            0 => None,
            mode => Some(unpack_mode(u32::from(mode), u32::from(head[5])).filter(|m| !matches!(m, Mode::Ambient { level: 21.., .. }))?),
        };
        let ticket = u32::from_le_bytes(head[..4].try_into().ok()?);
        let key = std::str::from_utf8(key).ok()?;
        (ticket != 0 && !key.is_empty()).then_some(Self { ticket, wanted, at_us: u64::from_le_bytes(head[6..14].try_into().ok()?), key })
    }
}

/// Where an answer goes. Nobody waits for ever: lost on the way, it still says "no answer".
struct Done(Option<Box<dyn FnOnce(Reply) + Send>>);

impl Done {
    fn send(mut self, reply: Reply) {
        if let Some(f) = self.0.take() {
            f(reply);
        }
    }
}

impl Drop for Done {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f(Reply { result: Err(Error::Unavailable), caps: None });
        }
    }
}

enum Job {
    Battery(Device, Sender<Option<Charge>>),
    Noise { wanted: Option<Mode>, click: Option<Click>, asked_us: u64, done: Done },
}

/// The world around a worker: Bluetooth, or the tests' stand-in.
trait Net {
    type Wire: Wire;
    type Claim;
    fn find(&self, key: &str) -> Option<Device>;
    /// Makes this process the pair's only one.
    fn claim(&self, key: &str) -> Option<Self::Claim>;
    /// Err: the system's error.
    fn connect(&self, d: &Device, version: Version) -> Result<Self::Wire, i32>;
    /// The mode was read or changed without a request of the user.
    fn seen(&self, key: &str, reading: &Reading);
    fn learned(&self, key: &str, caps: Caps);
    fn log(&self, switch: &Switch);
    /// A request that failed, or needed more than one try.
    fn note(&self, text: &str);
    fn publish(&self, _key: &str, _report: String) {}
}

struct Link<N: Net> {
    s: Session<N::Wire>,
    version: Version,
    /// The protocol number the pair answered with. None: silent, good for the battery only.
    protocol: Option<u32>,
    /// Let go after the channel is closed (fields drop in this order).
    _claim: N::Claim,
}

/// A short in-memory copy of this pair's own log entries. The disk log deliberately
/// has no pair IDs, so importing lines from it could mix up two identical models.
#[derive(Default)]
struct Diagnostics {
    functions: Option<(Vec<u8>, u64)>,
    battery: Option<(bool, u64)>,
    read: Option<(Result<Mode, Error>, u64)>,
    recent: std::collections::VecDeque<Switch>,
}

impl Diagnostics {
    fn text(&self, model: &str, version: Option<Version>, caps: Option<Caps>) -> String {
        use std::fmt::Write;
        let mut out = format!(
            "BatteryHub {} | Sony MDR\nModel: {}\nProtocol: {}\n",
            crate::install::VERSION,
            noise::safe_model(model).unwrap_or("unknown"),
            version.map_or("unknown", Version::name)
        );
        if let Some((codes, us)) = &self.functions {
            let list = codes.iter().map(|code| format!("0x{code:02X}")).collect::<Vec<_>>().join(", ");
            let _ = writeln!(out, "GET functions ({} ms): {}", us / 1000, if list.is_empty() { "none" } else { &list });
        }
        if let Some(c) = caps.filter(|c| Some(c.version) == version) {
            let modes = match c.segments() {
                3 => "off, ambient, noise-cancelling",
                2 => "off, ambient",
                _ if c.kind == 0 => "none advertised",
                _ => "unverified format (control disabled)",
            };
            let _ = writeln!(out, "NC/ASM type 0x{:02X}\nAdvertised modes: {modes}", c.kind);
        } else {
            out.push_str("GET functions: unknown\nAdvertised modes: unknown\n");
        }
        match self.battery {
            Some((ok, us)) => {
                let _ = writeln!(out, "GET battery: {} ({} ms)", if ok { "ok" } else { "failed" }, us / 1000);
            }
            None => out.push_str("GET battery: unknown\n"),
        }
        match self.read {
            Some((result, us)) => {
                let _ = writeln!(
                    out,
                    "GET mode: {} ({} ms)",
                    match result {
                        Ok(m) => m.name(),
                        Err(Error::Unsupported) => "not supported",
                        Err(_) => "failed",
                    },
                    us / 1000
                );
            }
            None => out.push_str("GET mode: unknown\n"),
        }
        out.push_str("Confirmed by manual switches (recent, this session):");
        let mut names = Vec::new();
        for s in &self.recent {
            if let Ok((m, true)) = s.result
                && s.steps.write.is_some()
                && !names.contains(&m.name())
            {
                names.push(m.name());
            }
        }
        out.push_str(if names.is_empty() { " none recorded\n" } else { " " });
        if !names.is_empty() {
            out.push_str(&names.join(", "));
            out.push('\n');
        }
        out.push_str("Recent switches (ms):\n");
        if self.recent.is_empty() {
            out.push_str("No measurements available.\n");
        }
        for s in &self.recent {
            let _ = writeln!(out, "{}", s.line());
        }
        out
    }
}

struct Pair<N: Net> {
    diagnostics: Diagnostics,
    net: N,
    key: String,
    link: Option<Link<N>>,
    /// What the pair can do, as told on this protocol.
    caps: Option<(Version, u32, Caps)>,
    model: String,
    keep: Duration,
    keep_until: Option<Instant>,
    patience: Duration,
    /// The step that failed last, for the log.
    trouble: String,
    /// The pair answered in a protocol this program does not know: asking again is no use.
    foreign: bool,
    /// When the last request ended.
    rested: Option<Instant>,
}

impl<N: Net> Pair<N> {
    fn new(net: N, key: String, keep: Duration) -> Self {
        Self {
            diagnostics: Default::default(),
            net,
            key,
            link: None,
            caps: None,
            model: String::new(),
            keep,
            keep_until: None,
            patience: PATIENCE,
            trouble: String::new(),
            foreign: false,
            rested: None,
        }
    }

    /// Opens the channel if it is not open. `only`: the version to try (None: all the pair has).
    fn open(&mut self, device: Option<&Device>, only: Option<Version>, steps: &mut Steps) -> Result<(), Error> {
        if self.link.is_some() {
            return Ok(());
        }
        let from = now_us();
        let mut greeting = 0;
        let found;
        let d = match device {
            Some(d) => d,
            None => {
                let Some(d) = self.net.find(&self.key) else {
                    self.trouble = "find".into();
                    return Err(Error::Disconnected);
                };
                found = d;
                &found
            }
        };
        let Some(claim) = self.net.claim(&self.key) else {
            self.trouble = "another process holds the pair".into();
            return Err(Error::Unavailable);
        };
        self.foreign = false;
        for version in versions(d).into_iter().filter(|v| only.is_none_or(|o| o == *v)) {
            let wire = match self.net.connect(d, version) {
                Ok(wire) => wire,
                Err(code) => {
                    self.trouble = format!("connect {} error {code}", version.name());
                    continue;
                }
            };
            let mut s = Session::new(wire);
            let asked = now_us();
            let hello = s.hello(version);
            greeting += now_us() - asked;
            let protocol = match hello {
                Hello::Confirmed(n) => Some(n),
                Hello::Silent => None,
                Hello::Wrong => {
                    self.trouble = format!("handshake {}: unknown answer", version.name());
                    self.foreign = true;
                    continue; // not one word more on this channel
                }
            };
            if self.caps.is_some_and(|(v, n, _)| v != version || Some(n) != protocol) {
                self.caps = None;
                self.model.clear();
                self.diagnostics = Diagnostics::default();
            }
            self.link = Some(Link { s, version, protocol, _claim: claim });
            steps.connect = Some(steps.connect.unwrap_or(0) + (now_us() - from).saturating_sub(greeting));
            steps.handshake = Some(steps.handshake.unwrap_or(0) + greeting);
            return Ok(());
        }
        Err(Error::Unavailable)
    }

    /// What the pair on the open channel can do: asked once, and again when it comes back with
    /// another protocol.
    fn ability(&mut self, steps: &mut Steps) -> Result<Caps, Error> {
        let link = self.link.as_mut().ok_or(Error::Unavailable)?;
        let Some(protocol) = link.protocol else {
            self.trouble = "handshake: no answer".into();
            return Err(Error::Unavailable);
        };
        if let Some((version, number, caps)) = self.caps
            && (version, number) == (link.version, protocol)
        {
            return Ok(caps);
        }
        let from = now_us();
        link.s.end = Deadline::in_ms(REQUEST_MS);
        let Some((caps, functions)) = noise::capabilities(&mut link.s, link.version) else {
            self.trouble = "functions: no valid answer".into();
            return Err(Error::Unavailable);
        };
        self.diagnostics.functions = Some((functions, now_us() - from));
        if let Some(model) = noise::model(&mut link.s) {
            self.model = model;
        }
        self.caps = Some((link.version, protocol, caps));
        self.net.learned(&self.key, caps);
        steps.handshake = Some(steps.handshake.unwrap_or(0) + now_us() - from);
        Ok(caps)
    }

    fn noise(&mut self, wanted: Option<Mode>, steps: &mut Steps) -> Result<Reading, Error> {
        let kept = self.link.is_some();
        let mut result = self.try_noise(wanted, steps);
        if kept && result == Err(Error::Unavailable) {
            // The kept channel had died. Nothing was written yet: once more on a new one.
            self.link = None;
            result = self.try_noise(wanted, steps);
        }
        match result {
            // What the pair told on its own before this answer is older than the answer.
            Ok(_) => {
                if let Some(link) = &mut self.link {
                    link.s.changed = None;
                }
            }
            Err(Error::Unsupported) => {}
            Err(_) => self.link = None,
        }
        result
    }

    /// Unavailable: nothing was written. Unconfirmed: it was, and the pair did not say more.
    fn try_noise(&mut self, wanted: Option<Mode>, steps: &mut Steps) -> Result<Reading, Error> {
        self.open(None, None, steps)?;
        let caps = self.ability(steps)?;
        if !caps.switchable() {
            self.diagnostics.read = Some((Err(Error::Unsupported), 0));
            return Err(Error::Unsupported);
        }
        let s = &mut self.link.as_mut().ok_or(Error::Unavailable)?.s;
        s.end = Deadline::in_ms(REQUEST_MS);
        let from = now_us();
        // A change needs a valid answer of this very session first, and is sent once.
        let answer = noise::query(s, caps);
        self.diagnostics.read = Some((answer.as_ref().map(|(r, _)| r.mode).ok_or(Error::Unavailable), now_us() - from));
        let Some((now, raw)) = answer else {
            self.trouble = format!("read: no valid answer on a {} channel", if steps.connect.is_some() { "new" } else { "kept" });
            return Err(Error::Unavailable);
        };
        steps.read = Some(steps.read.unwrap_or(0) + now_us() - from);
        let Some(want) = wanted.filter(|w| *w != now.mode) else { return Ok(now) };
        let change = noise::change(s, caps, &raw, want).ok_or(Error::Unsupported)?;
        steps.write = Some(change.write_us);
        steps.confirm = Some(change.confirm_us);
        if let Some(reading) = change.reading {
            return Ok(reading);
        }
        // The channel went silent after the write. Look once at what the pair does now.
        self.link = None;
        let from = now_us();
        let mut unused = Steps::default();
        let seen = self.open(None, None, &mut unused).and_then(|()| self.ability(&mut unused)).ok().and_then(|caps| {
            let (mut reading, raw) = noise::query(&mut self.link.as_mut()?.s, caps)?;
            reading.confirmed = caps.confirms(want, reading.mode, &raw);
            Some(reading)
        });
        steps.confirm = Some(change.confirm_us + now_us() - from);
        self.trouble = "silent after the change".into();
        seen.ok_or(Error::Unconfirmed)
    }

    /// `noise`, and again for a while when the pair does not answer. What went wrong is noted.
    fn patient(&mut self, wanted: Option<Mode>, steps: &mut Steps) -> Result<Reading, Error> {
        let (from, rest) = (Instant::now(), self.rested.map(|t| t.elapsed().as_secs_f32()));
        let mut tries = 0;
        let mut first = String::new();
        loop {
            tries += 1;
            self.trouble.clear();
            let result = self.noise(wanted, steps);
            let trouble = std::mem::take(&mut self.trouble);
            if first.is_empty() && !trouble.is_empty() {
                first = format!("{trouble} after {} ms", from.elapsed().as_millis());
            }
            // Both errors say that nothing was written.
            let again = matches!(result, Err(Error::Unavailable | Error::Disconnected)) && !self.foreign;
            if again && from.elapsed() < self.patience {
                std::thread::sleep(PAUSE);
                continue;
            }
            if !first.is_empty() {
                let end = match result {
                    Ok(_) => "recovered",
                    Err(_) => "gave up",
                };
                let rest = rest.map_or("-".into(), |s| format!("{s:.1}"));
                let what = wanted.map_or("reading", Mode::name);
                self.net.note(&format!(
                    "trouble asked={what} first=[{first}] last=[{trouble}] tries={tries} {end} after {} ms, seconds since the last request: {rest}",
                    from.elapsed().as_millis()
                ));
            }
            return result;
        }
    }

    fn charge(&mut self, d: &Device) -> Option<Charge> {
        let started = now_us();
        let buds = earbuds_by_name(&d.name);
        let ask = |link: &mut Link<N>, net: &N| {
            let from = now_us();
            link.s.end = Deadline::in_ms(if link.version == Version::V2 { 7000 } else { 4000 });
            let charge = ask_battery(&mut link.s, link.version, buds);
            if charge.is_none() {
                let (step, code) = link.s.failure.unwrap_or(("invalid-reply", 0));
                net.note(&format!("trouble asked=battery protocol={} step={step} error={code} duration_ms={}", link.version.name(), (now_us() - from) / 1000));
            }
            charge
        };
        let mut charge = self.link.as_mut().and_then(|link| ask(link, &self.net));
        if charge.is_none() {
            self.link = None;
            for version in versions(d) {
                let from = now_us();
                self.trouble.clear();
                if self.open(Some(d), Some(version), &mut Steps::default()).is_err() {
                    let (step, code) = if let Some((_, code)) = self.trouble.split_once(" error ") {
                        ("connect", code)
                    } else if self.foreign {
                        ("handshake", "invalid-reply")
                    } else {
                        ("claim", "busy")
                    };
                    self.net.note(&format!(
                        "trouble asked=battery protocol={} step={step} error={code} duration_ms={}",
                        version.name(),
                        (now_us() - from) / 1000
                    ));
                } else {
                    charge = self.link.as_mut().and_then(|link| ask(link, &self.net));
                    if charge.is_some() {
                        break;
                    }
                    self.link = None;
                }
            }
        }
        self.diagnostics.battery = Some((charge.is_some(), now_us() - started));
        charge?;
        // While the channel is open: what the pair can do, and its mode (two short questions).
        if let Ok(caps) = self.ability(&mut Steps::default())
            && let Some(link) = &mut self.link
        {
            let from = now_us();
            let reading = noise::query(&mut link.s, caps);
            let err = if caps.switchable() { Error::Unavailable } else { Error::Unsupported };
            self.diagnostics.read = Some((reading.as_ref().map(|(r, _)| r.mode).ok_or(err), now_us() - from));
            if let Some((reading, _)) = reading {
                link.s.changed = None;
                self.net.seen(&self.key, &reading);
            }
        }
        charge
    }

    fn report(&self) -> String {
        let version = self.link.as_ref().and_then(|l| l.protocol.map(|_| l.version)).or(self.caps.map(|c| c.0));
        self.diagnostics.text(&self.model, version, self.caps.map(|c| c.2))
    }

    fn run(&mut self, job: Job) {
        match job {
            Job::Battery(d, done) => {
                let charge = self.charge(&d);
                self.net.publish(&self.key, self.report());
                let _ = done.send(charge);
            }
            Job::Noise { wanted, click, asked_us, done } => {
                // A click can have waited here, or before it was sent, for an answer on its way.
                let since = click.map_or(asked_us, |c| c.at_us + c.ipc_us.unwrap_or(0));
                let mut steps = Steps { queue: now_us().saturating_sub(since), ..Default::default() };
                let result = self.patient(wanted, &mut steps);
                self.rested = Some(Instant::now());
                self.keep_until = Some(Instant::now() + self.keep);
                let total = click.map(|c| now_us().saturating_sub(c.at_us));
                let version = self.link.as_ref().map(|l| l.version).or(self.caps.map(|c| c.0));
                let reply = Reply { result, caps: self.caps.map(|c| c.2) };
                if let (Some(click), Some(wanted), Some(total)) = (click, wanted, total) {
                    let result = result.map(|r| (r.mode, r.confirmed));
                    let switch = Switch { click, model: self.model.clone(), version, wanted, result, total, steps };
                    if let (Ok((mode, _)), Some(us)) = (switch.result, switch.steps.confirm) {
                        self.diagnostics.read = Some((Ok(mode), us));
                    }
                    self.diagnostics.recent.push_front(switch);
                    self.diagnostics.recent.truncate(5);
                }
                self.net.publish(&self.key, self.report());
                done.send(reply);
                if click.is_some()
                    && wanted.is_some()
                    && let Some(s) = self.diagnostics.recent.front()
                {
                    self.net.log(s);
                }
            }
        }
    }

    /// No request waits: close the channel when its time is over, else hear what the pair says.
    fn idle(&mut self) {
        let Some(link) = &mut self.link else { return };
        if self.keep_until.is_none_or(|t| Instant::now() >= t) || !link.s.drain() {
            (self.link, self.keep_until) = (None, None);
            return;
        }
        if let Some(raw) = link.s.changed.take()
            && let Some(reading) = self.caps.and_then(|c| c.2.parse(&raw))
        {
            self.net.seen(&self.key, &reading);
        }
    }

    fn serve(mut self, jobs: Receiver<Job>) {
        loop {
            let next = if self.link.is_some() {
                jobs.recv_timeout(if self.keep_until.is_some() { TICK } else { LINGER })
            } else {
                jobs.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match next {
                Ok(job) => self.run(job),
                Err(RecvTimeoutError::Timeout) => self.idle(),
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

// ---- this process --------------------------------------------------------------------------------

/// The pair's mutex, held by the worker's thread.
struct Claim(windows::Win32::Foundation::HANDLE);

impl Claim {
    fn take(key: &str) -> Option<Self> {
        use windows::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        let name = windows::core::HSTRING::from(format!("Local\\BatteryHub.Sony.{:016X}", crate::util::fnv1a(key)));
        unsafe {
            let mutex = CreateMutexW(None, false, &name).ok()?;
            let waited = WaitForSingleObject(mutex, CLAIM_MS);
            if waited == WAIT_OBJECT_0 || waited == WAIT_ABANDONED {
                return Some(Self(mutex));
            }
            let _ = CloseHandle(mutex);
            None
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::System::Threading::ReleaseMutex(self.0);
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

struct Bluetooth;

impl Net for Bluetooth {
    type Wire = Socket;
    type Claim = Claim;
    /// The live device. Neither a name the user chose nor a cached pairing is a write target.
    fn find(&self, key: &str) -> Option<Device> {
        let id = key.strip_prefix("bt:").filter(|s| !s.is_empty())?;
        connected().into_iter().find(|d| d.container == id && super::matches(d))
    }
    fn claim(&self, key: &str) -> Option<Claim> {
        Claim::take(key)
    }
    fn connect(&self, d: &Device, version: Version) -> Result<Socket, i32> {
        Socket::try_connect(d.addr, version.service())
    }
    fn seen(&self, key: &str, reading: &Reading) {
        if let Some(f) = SEEN.get() {
            f(key, reading);
        }
    }
    fn learned(&self, key: &str, caps: Caps) {
        known_caps().insert(key.to_string(), caps);
    }
    fn publish(&self, key: &str, report: String) {
        reports().insert(key.to_string(), report);
    }
    fn log(&self, switch: &Switch) {
        self.note(&switch.line());
    }
    fn note(&self, text: &str) {
        if let Some(path) = LOG.get()
            && let Err(e) = super::timing::append(path, text)
        {
            crate::util::debug_log(|| format!("sony: {}: {e}", path.display()));
        }
    }
}

type Seen = Box<dyn Fn(&str, &Reading) + Send + Sync>;
static SEEN: OnceLock<Seen> = OnceLock::new();
static LOG: OnceLock<PathBuf> = OnceLock::new();
static WORKERS: Mutex<Option<HashMap<String, Sender<Job>>>> = Mutex::new(None);

fn reports() -> impl std::ops::DerefMut<Target = HashMap<String, String>> {
    static REPORTS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    REPORTS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Cache only. No worker submission, connection, disk lookup or SET command.
pub fn report(key: &str) -> String {
    reports().get(key).cloned().unwrap_or_else(|| Diagnostics::default().text("", None, None))
}

fn known_caps() -> impl std::ops::DerefMut<Target = HashMap<String, Caps>> {
    static CAPS: OnceLock<Mutex<HashMap<String, Caps>>> = OnceLock::new();
    CAPS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

fn submit(key: &str, job: Job) {
    let mut workers = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
    let workers = workers.get_or_insert_default();
    let job = match workers.get(key) {
        Some(worker) => match worker.send(job) {
            Ok(()) => return,
            Err(mpsc::SendError(job)) => job, // that worker is gone: a new one
        },
        None => job,
    };
    let (tx, rx) = mpsc::channel();
    let _ = tx.send(job);
    workers.insert(key.to_string(), tx);
    let key = key.to_string();
    let _ = std::thread::Builder::new().name("sony-mdr".into()).spawn(move || Pair::new(Bluetooth, key, KEEP).serve(rx));
}

/// Reads the mode of the pair `key` (None), or sets it. `done` runs on the pair's worker.
pub fn request(key: &str, wanted: Option<Mode>, click: Option<Click>, done: impl FnOnce(Reply) + Send + 'static) {
    submit(key, Job::Noise { wanted, click, asked_us: now_us(), done: Done(Some(Box::new(done))) });
}

/// The charge of `d`, over its open channel if it has one. Waits for it.
pub(super) fn battery(d: &Device) -> Option<Charge> {
    let (tx, rx) = mpsc::channel();
    submit(&format!("bt:{}", d.container), Job::Battery(d.clone(), tx));
    rx.recv_timeout(Duration::from_secs(40)).ok().flatten()
}

/// Reads the charge of the pair `key` (a dashboard without the taskbar program). Blocks.
pub fn charge(key: &str) -> Option<(i32, bool)> {
    battery(&Bluetooth.find(key)?).map(|r| (r.percent, r.charging))
}

/// What the pair `key` told it can do. None: not a Sony pair, or not asked yet.
pub fn caps(key: &str) -> Option<Caps> {
    known_caps().get(key).copied()
}

/// `f` hears every mode read or changed without a request: a battery poll, the button, another app.
pub fn on_seen(f: impl Fn(&str, &Reading) + Send + Sync + 'static) {
    let _ = SEEN.set(Box::new(f));
}

/// Switches are logged here (see `timing`). Without this nothing is written.
pub fn log_to(path: PathBuf) {
    let _ = LOG.set(path);
}

/// Closes every channel of this process: the taskbar program has started and owns the pairs now.
pub fn close() {
    *WORKERS.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The only Sony pair with a control service that is connected. Refuses to guess between two.
pub fn single_pair() -> Option<DeviceStatus> {
    let has_service = |d: &Device| [Version::V1, Version::V2].iter().any(|v| d.has(v.service()));
    let mut found = connected().into_iter().filter(|d| d.audio() && has_service(d));
    let d = found.next()?;
    found.next().is_none().then(|| DeviceStatus {
        key: format!("bt:{}", d.container),
        name: d.name,
        sony: true,
        via: "Bluetooth".into(),
        kind: DeviceKind::Headset,
        ..Default::default()
    })
}

#[cfg(test)]
#[path = "owner_tests.rs"]
mod tests;
