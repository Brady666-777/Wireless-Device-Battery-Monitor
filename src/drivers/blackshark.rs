//! Razer BlackShark V3 headset over its 2.4 GHz HyperSpeed dongle (VID 1532, PID 057A) or its USB
//! cable (PID 0579, same collections and commands; it charges while on the cable).
//!
//! Protocol as documented by OpenRazer PR #2794 and Joule PR #36 (reverse engineered from
//! captures). The dongle's vendor collection (usage page FF14, 64-byte input/output reports,
//! report ID 02) carries commands with an XOR checksum of bytes 0..61 at byte 62:
//!
//!   battery GET   02 00 60 00 00 00 04 00 00 80 21 00 ... [62]=C7 [63]=00
//!   reply / push  02 .. .. .. .. .. .. .. .. .. 21 0x 01 NN      NN = level 0..100, FF = not known yet
//!   charging push 02 .. .. .. .. .. .. .. .. .. 2A .. .. CC      CC = 0 / 1
//!   RF link push  02 02 60 00 00 00 06 00 00 00 20 02 02 LL      LL = 0 down / 1 up (SharkBar)
//!
//! The headset also pushes the level by itself now and then (on change, on power on / off). Asking
//! too often is reported to make the headset restart, so BatteryHub asks every QUERY_EVERY or
//! once after the radio reconnects and otherwise listens: one thread keeps the collection open
//! and records every report; the regular poll only reads what it recorded. Dongle and cable are
//! tracked apart: with the headset on the cable the dongle stays plugged in but gets no replies. A query that gets no
//! reply means the headset is off or out of range.
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::{HidColl, HidDev};
use crate::util::hex4;

const VID: u16 = 0x1532;
/// (dongle, cable, name). The V3 Pro ids (and the Xbox edition's) take the same query: OpenRazer
/// PR #2794 documents it on the V3 Pro, as the original C++ BatteryHub reads them (#858).
const MODELS: [(u16, u16, &str); 4] = [
    (0x057A, 0x0579, "Razer BlackShark V3"),
    (0x0577, 0x0576, "Razer BlackShark V3 Pro"),
    (0x0A55, 0x0A4E, "Razer BlackShark V3 Pro for Xbox"),
    (0x0A58, 0x0A51, "Razer BlackShark V3 for Xbox"),
];
const QUERY_EVERY: Duration = Duration::from_secs(30 * 60);
/// A reply comes within milliseconds while the headset is linked.
const REPLY_WAIT: Duration = Duration::from_secs(3);
const LINK_SETTLE: Duration = Duration::from_millis(600);

#[derive(Default)]
struct State {
    running: bool,
    level: Option<(i32, u64)>,
    charging: bool,
    last_query: Option<Instant>,
    last_reply: Option<Instant>,
    /// The receiver gave no usable battery reading.
    silent: bool,
    /// The dongle was hidden because the headset is on the cable.
    on_cable: bool,
    rf_link: Option<bool>,
    query_after_link_up: Option<Instant>,
}

impl State {
    fn clear_reading(&mut self) {
        self.level = None;
        self.charging = false;
        self.silent = true;
    }

    fn update(&mut self, report: Report, is_dongle: bool) {
        match report {
            Report::Link(up) if is_dongle && self.rf_link != Some(up) => {
                self.rf_link = Some(up);
                self.clear_reading();
                self.query_after_link_up = up.then(|| Instant::now() + LINK_SETTLE);
            }
            Report::Level(n) if self.rf_link != Some(false) => {
                self.level = Some((n, crate::history::now_secs()));
                self.last_reply = Some(Instant::now());
                self.silent = false;
                self.query_after_link_up = None;
            }
            Report::Unknown => {
                self.last_reply = Some(Instant::now());
                self.clear_reading();
            }
            Report::Charging(on) if self.rf_link != Some(false) => self.charging = on,
            _ => {}
        }
    }

    fn query_due(&self, now: Instant) -> bool {
        !self.on_cable
            && self.rf_link != Some(false)
            && self.query_after_link_up.map_or_else(
                || self.last_query.is_none_or(|t| now.duration_since(t) >= QUERY_EVERY),
                |due| now >= due,
            )
    }
}

/// Per product id (dongle, cable).
static STATE: Mutex<Option<HashMap<u16, State>>> = Mutex::new(None);

fn with<R>(pid: u16, f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(HashMap::new).entry(pid).or_default())
}

pub fn battery_request() -> [u8; 64] {
    let mut r = [0u8; 64];
    r[0] = 0x02;
    r[2] = 0x60;
    r[6] = 0x04;
    r[9] = 0x80;
    r[10] = 0x21;
    r[62] = r[..62].iter().fold(0, |a, b| a ^ b);
    r
}

#[derive(Debug, PartialEq)]
pub enum Report {
    Level(i32),
    Unknown,
    Charging(bool),
    Link(bool),
}

/// Decodes one input report (report ID at index 0).
pub fn decode(r: &[u8]) -> Option<Report> {
    if r.len() < 14 || r[0] != 0x02 {
        return None;
    }
    match r[10] {
        0x20 if r[2] == 0x60 && r[9] == 0 && r[11] == 0x02 && r[12] == 0x02 && r[13] <= 1 => Some(Report::Link(r[13] == 1)),
        0x21 if matches!(r[11], 0x01 | 0x02) && r[12] == 0x01 => match r[13] {
            0xFF => Some(Report::Unknown),
            n if n <= 100 => Some(Report::Level(n as i32)),
            _ => None,
        },
        0x2A if r[13] <= 1 => Some(Report::Charging(r[13] == 1)),
        _ => None,
    }
}

fn listener(c: HidColl, is_dongle: bool) {
    let pid = c.pid;
    let Some(d) = HidDev::open(&c) else {
        with(pid, |s| s.running = false);
        return;
    };
    let mut failures = 0;
    loop {
        let due = with(pid, |s| {
            let now = Instant::now();
            if !s.query_due(now) {
                return false;
            }
            s.last_query = Some(now);
            s.query_after_link_up = None;
            true
        });
        if due {
            let sent = d.write(&battery_request());
            if !sent {
                failures += 1;
            }
        }
        let started = Instant::now();
        match d.read(5_000) {
            Some(r) => {
                failures = 0;
                if let Some(report) = decode(&r) {
                    with(pid, |s| s.update(report, is_dongle));
                }
            }
            // A timeout takes the full 5 s; an error returns at once (dongle unplugged).
            None if started.elapsed() < Duration::from_secs(1) => failures += 1,
            None => {}
        }
        with(pid, |s| {
            if let Some(q) = s.last_query
                && !s.silent
                && q.elapsed() > REPLY_WAIT
                && s.last_reply.is_none_or(|r| r < q)
            {
                s.clear_reading();
            }
        });
        if failures >= 5 {
            with(pid, |s| *s = State::default());
            return;
        }
        if failures > 0 {
            crate::util::sleep_ms(1000);
        }
    }
}

pub fn poll(ctx: &mut PollContext) {
    for (vid, pid) in ctx.products(VID) {
        let Some(&(dongle, cable, name)) = MODELS.iter().find(|m| pid == m.0 || pid == m.1) else { continue };
        let Some(c) = ctx.find(vid, pid, |c| c.page() == 0xFF14 && c.in_len() == 64 && c.out_len() == 64).into_iter().next() else {
            continue;
        };
        // Headset on the cable: the dongle's last level is stale. Hide it, and have the dongle ask
        // again once the cable is gone (the listener checks every few seconds).
        let is_dongle = pid == dongle;
        let on_cable = is_dongle && ctx.colls.iter().any(|c| c.vid == VID && c.pid == cable);
        let started = with(pid, |s| {
            if on_cable {
                s.clear_reading();
            } else if s.on_cable {
                s.last_query = None;
            }
            s.on_cable = on_cable;
            !std::mem::replace(&mut s.running, true)
        });
        if started {
            std::thread::spawn(move || listener(c, is_dongle));
            // The first answer comes within milliseconds while the headset is linked.
            let end = Instant::now() + REPLY_WAIT;
            while Instant::now() < end && with(pid, |s| s.level.is_none() && !s.silent) {
                crate::util::sleep_ms(100);
            }
        }
        let (level, charging, silent) = with(pid, |s| (s.level, s.charging, s.silent));
        let mut st = DeviceStatus {
            key: format!("razer:{}", hex4(pid)),
            name: name.into(),
            kind: DeviceKind::Headset,
            via: if pid == cable { "USB cable" } else { "2.4 GHz dongle" }.into(),
            hw: Some((vid, pid)),
            grace_sec: 60,
            ..Default::default()
        };
        match level {
            Some((n, at)) if !silent && !on_cable => {
                st.percent = n;
                st.measured_at = Some(at);
                // On the cable it charges from USB; the charging report is not always sent.
                st.charging = charging || pid == cable;
            }
            _ => st.connected = false,
        }
        ctx.add(st, vid, pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_checksum() {
        let r = battery_request();
        assert_eq!(&r[..11], &[0x02, 0x00, 0x60, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x80, 0x21]);
        assert_eq!(r[62], 0xC7);
        assert_eq!(r[63], 0x00);
    }

    fn rep(class: u8, b11: u8, b12: u8, b13: u8) -> Vec<u8> {
        let mut r = vec![0u8; 64];
        r[0] = 0x02;
        r[10] = class;
        r[11] = b11;
        r[12] = b12;
        r[13] = b13;
        r
    }

    #[test]
    fn reports() {
        assert_eq!(decode(&rep(0x21, 0x01, 0x01, 35)), Some(Report::Level(35)));
        assert_eq!(decode(&rep(0x21, 0x02, 0x01, 69)), Some(Report::Level(69)));
        assert_eq!(decode(&rep(0x21, 0x01, 0x01, 0xFF)), Some(Report::Unknown));
        assert_eq!(decode(&rep(0x2A, 0x00, 0x00, 1)), Some(Report::Charging(true)));
        assert_eq!(decode(&rep(0x21, 0x01, 0x01, 150)), None);
        assert_eq!(decode(&rep(0x20, 0x01, 0x01, 50)), None);
    }

    #[test]
    fn receiver_reports_power_changes() {
        let mut frame = [0; 64];
        frame[..14].copy_from_slice(&[0x02, 0x02, 0x60, 0, 0, 0, 0x06, 0, 0, 0, 0x20, 0x02, 0x02, 0x00]);
        assert_eq!(decode(&frame), Some(Report::Link(false)));
        frame[13] = 1;
        assert_eq!(decode(&frame), Some(Report::Link(true)));
        frame[13] = 0xFF;
        assert_eq!(decode(&frame), None);
    }

    #[test]
    fn receiver_ignores_cached_data_until_the_link_returns() {
        let mut state = State { last_query: Some(Instant::now()), ..State::default() };
        state.update(Report::Level(76), true);
        state.update(Report::Charging(true), true);
        state.update(Report::Link(false), true);
        state.update(Report::Level(76), true);
        state.update(Report::Charging(true), true);
        assert!(state.level.is_none());
        assert!(!state.charging);
        assert!(!state.query_due(Instant::now() + QUERY_EVERY));

        state.update(Report::Link(true), true);
        let due = state.query_after_link_up.unwrap();
        state.update(Report::Link(true), true);
        assert!(!state.query_due(due - Duration::from_millis(1)));
        assert!(state.query_due(due));
        state.update(Report::Level(75), true);
        assert_eq!(state.level.map(|(level, _)| level), Some(75));
        assert!(!state.silent);
        assert!(!state.query_due(due));
    }

    #[test]
    fn receiver_discards_the_last_level_when_battery_is_unknown() {
        let mut state = State::default();
        state.update(Report::Level(76), true);
        state.update(Report::Charging(true), true);
        let mut frame = [0; 64];
        frame[..14].copy_from_slice(&[0x02, 0x02, 0x60, 0, 0, 0, 0x05, 0, 0, 0x80, 0x21, 0x01, 0x01, 0xFF]);
        state.update(decode(&frame).unwrap(), true);
        assert!(state.level.is_none());
        assert!(state.silent);
        assert!(!state.charging);
        state.update(Report::Level(74), true);
        assert_eq!(state.level.map(|(level, _)| level), Some(74));
    }

    #[test]
    fn radio_events_do_not_disconnect_a_wired_headset() {
        let mut state = State::default();
        state.update(Report::Level(76), false);
        state.update(Report::Link(false), false);
        assert_eq!(state.level.map(|(level, _)| level), Some(76));
    }
}
