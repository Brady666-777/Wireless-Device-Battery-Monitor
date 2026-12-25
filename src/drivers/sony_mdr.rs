//! Sony Bluetooth headphones and earbuds: battery queries and noise control on demand.
//!
//!   frame    3E type seq len(4, big-endian) payload sum 3C     sum of type .. payload;
//!            3C / 3D / 3E inside are sent as 3D (byte & EF)
//!   types    01 acknowledge (seq 1 - the acknowledged one), 0C command / reply
//!   asked    00 00 protocol info, 10 00 battery, 10 01 earbuds, 10 0A their case
//!   replies  11 00 level charging | 11 01 left charging right charging | 11 0A level charging
//!   newer    22 00 battery, answered 23 00 level charging (WH-1000XM5 on the second service,
//!            checked on hardware by GooDAnDReaDY, PR #868); earbuds (WF-1000XM5) 22 01 / 22 09
//!            earbuds -> 23 01|09 left charging right charging, 22 02 / 22 0A case -> 23 02|0A
//!            level charging (SonyHeadphonesClient, MIT, libmdr ProtocolV2T1 PowerInquiredType,
//!            HeadphonesV2.cpp); charging 1 = charging, 3 = charged
//!
//! As the original C++ BatteryHub reads them (GPL-3.0, src/drivers/sony_headphones.cpp, after
//! Gadgetbridge). Protocol versions, the handshake, support functions and noise control formats
//! follow libmdr of SonyHeadphonesClient (MIT, see THIRD-PARTY-NOTICES.md), commit 6d6296ad.
//!
//! The two generations share the frame but not the commands: 22 asks a V2 pair for its battery and
//! switches a V1 pair OFF. The version belongs to the service a channel was opened on, and every
//! command is built for that version only. `owner` keeps the one channel of each pair.
pub mod control;
pub mod noise;
pub mod owner;
pub mod timing;
use super::bt_link::{Device, Model, Reading, Socket};
use crate::device::{Buds, DeviceKind};
use crate::util::Deadline;

/// The generation of the protocol, by the service the channel is opened on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Version {
    V1,
    V2,
}

impl Version {
    const fn service(self) -> u128 {
        match self {
            Self::V1 => 0x96CC203E_5068_46AD_B32D_E316F5E069BA,
            Self::V2 => 0x956C7B26_D49A_4BA8_B03F_B17D393CB6E2,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::V1 => "V1",
            Self::V2 => "V2",
        }
    }
}

const ACK: u8 = 0x01;
const COMMAND: u8 = 0x0C;
/// A message of the second command table. Nothing here asks for one, but it wants its ACK.
const COMMAND_2: u8 = 0x0E;
/// The headphones tell a change of the noise control on their own (the button, another app).
const NOISE_CHANGED: u8 = 0x69;
const SINGLE: u8 = 0x00;
const DUAL: u8 = 0x01;
const CASE: u8 = 0x0A;
/// The second protocol's earbuds and case types, plain and "with threshold".
const V2_BUDS: [(u8, u8); 2] = [(0x01, 0x02), (0x09, 0x0A)];

pub(super) const MODEL: Model = Model { matches, read, kind: DeviceKind::Headset, every: super::bt_link::SESSION_EVERY, keep: 660 };

fn matches(d: &Device) -> bool {
    // Sony's vendor id alone is also on its game pads: the class has to say audio.
    [Version::V1, Version::V2].iter().any(|v| d.has(v.service())) || (d.sony && d.audio())
}

/// The versions to try on `d`: what its service records name, the newer first (as libmdr does);
/// both when Windows lists neither.
fn versions(d: &Device) -> Vec<Version> {
    let all = [Version::V2, Version::V1];
    let listed: Vec<Version> = all.into_iter().filter(|v| d.has(v.service())).collect();
    if listed.is_empty() { all.to_vec() } else { listed }
}

fn encode(kind: u8, seq: u8, payload: &[u8]) -> Vec<u8> {
    let mut raw = vec![kind, seq];
    raw.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    raw.extend_from_slice(payload);
    raw.push(raw.iter().fold(0u8, |a, &b| a.wrapping_add(b)));
    let mut out = vec![0x3E];
    for b in raw {
        if (0x3C..=0x3E).contains(&b) {
            out.extend_from_slice(&[0x3D, b & 0xEF]);
        } else {
            out.push(b);
        }
    }
    out.push(0x3C);
    out
}

/// `(type, seq, payload)` of the bytes between a start and an end byte.
fn decode(inner: &[u8]) -> Option<(u8, u8, Vec<u8>)> {
    let mut raw = Vec::new();
    let mut bytes = inner.iter();
    while let Some(&b) = bytes.next() {
        raw.push(if b == 0x3D { bytes.next()? | 0x10 } else { b });
    }
    let (&sum, body) = raw.split_last()?;
    let payload = body.get(6..)?;
    if u32::from_be_bytes(body[2..6].try_into().ok()?) as usize != payload.len() || body.iter().fold(0u8, |a, &b| a.wrapping_add(b)) != sum {
        return None;
    }
    Some((body[0], body[1], payload.to_vec()))
}

/// Takes the first complete frame off `buf`.
fn take(buf: &mut Vec<u8>) -> Option<(u8, u8, Vec<u8>)> {
    loop {
        let end = buf.iter().position(|&b| b == 0x3C)?;
        let message = buf[..end].iter().rposition(|&b| b == 0x3E).and_then(|start| decode(&buf[start + 1..end]));
        buf.drain(..=end);
        if message.is_some() {
            return message;
        }
    }
}

/// What a session talks through: the Bluetooth socket, or the tests' stand-in headphones.
trait Wire {
    fn send(&self, data: &[u8]) -> bool;
    fn recv(&self, ms: u32) -> Option<Vec<u8>>;
    fn waiting(&self) -> bool;
    fn checked_send(&self, data: &[u8]) -> Result<(), i32> {
        self.send(data).then_some(()).ok_or(0)
    }
    fn checked_recv(&self, ms: u32) -> Result<Vec<u8>, i32> {
        self.recv(ms).ok_or(0)
    }
}

impl Wire for Socket {
    fn send(&self, data: &[u8]) -> bool {
        Socket::send(self, data)
    }
    fn recv(&self, ms: u32) -> Option<Vec<u8>> {
        Socket::recv(self, ms)
    }
    fn waiting(&self) -> bool {
        Socket::waiting(self)
    }
    fn checked_send(&self, data: &[u8]) -> Result<(), i32> {
        self.send_result(data)
    }
    fn checked_recv(&self, ms: u32) -> Result<Vec<u8>, i32> {
        self.recv_result(ms)
    }
}

struct Session<W> {
    socket: W,
    end: Deadline,
    seq: u8,
    buf: Vec<u8>,
    /// The last change of the noise control the headphones told on their own.
    changed: Option<Vec<u8>>,
    failure: Option<(&'static str, i32)>,
}

/// What the first question of a channel brought.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hello {
    /// The answer fits the version of the service: its protocol number.
    Confirmed(u32),
    /// No answer. Some pairs stay silent here and still tell their battery.
    Silent,
    /// An answer of another generation, or of none: nothing more may be sent on this channel.
    Wrong,
}

impl<W: Wire> Session<W> {
    fn new(socket: W) -> Self {
        Session { socket, end: Deadline::in_ms(6500), seq: 0, buf: Vec::new(), changed: None, failure: None }
    }

    fn hello(&mut self, version: Version) -> Hello {
        match (version, self.ask(&[0, 0], &[1], 1500).as_deref()) {
            (_, None) => Hello::Silent,
            (Version::V1, Some(&[1, _, hi, lo])) => Hello::Confirmed(u32::from(u16::from_be_bytes([hi, lo]))),
            // The last two bytes: 0 = this command table is supported.
            (Version::V2, Some(&[1, 0, a, b, c, d, 0, _])) => Hello::Confirmed(u32::from_be_bytes([a, b, c, d])),
            _ => Hello::Wrong,
        }
    }
    /// Sends `request` and waits up to `ms` for the reply starting with `want`.
    fn ask(&mut self, request: &[u8], want: &[u8], ms: u64) -> Option<Vec<u8>> {
        self.exchange(request, ms, |kind, payload| kind == COMMAND && payload.starts_with(want))
    }

    /// Sends `request` and waits up to `ms` for the headphones to acknowledge it, no longer.
    fn put(&mut self, request: &[u8], ms: u64) -> bool {
        self.exchange(request, ms, |kind, _| kind == ACK).is_some()
    }

    fn exchange(&mut self, request: &[u8], ms: u64, done: impl Fn(u8, &[u8]) -> bool) -> Option<Vec<u8>> {
        self.failure = None;
        if let Err(code) = self.socket.checked_send(&encode(COMMAND, self.seq, request)) {
            self.failure = Some(("send", code));
            return None;
        }
        let until = Deadline::in_ms(ms.min(u64::from(self.end.left_ms())));
        loop {
            while let Some((kind, payload)) = self.next() {
                if done(kind, &payload) {
                    return Some(payload);
                }
            }
            if until.passed() || self.buf.len() > 8192 {
                self.failure = Some(if until.passed() { ("timeout", 10060) } else { ("frame", 0) });
                return None;
            }
            let more = self.socket.checked_recv(until.left_ms()).map_err(|code| self.failure = Some(("recv", code))).ok()?;
            self.buf.extend(more);
        }
    }

    /// The next whole message that has arrived, acknowledged if it asks for that.
    fn next(&mut self) -> Option<(u8, Vec<u8>)> {
        let (kind, seq, payload) = take(&mut self.buf)?;
        if kind == ACK {
            self.seq = seq; // the headphones expect this one next
        } else if matches!(kind, COMMAND | COMMAND_2) {
            self.socket.send(&encode(ACK, 1u8.wrapping_sub(seq), &[]));
        }
        if kind == COMMAND && payload.first() == Some(&NOISE_CHANGED) {
            self.changed = Some(payload.clone());
        }
        Some((kind, payload))
    }

    /// Between requests: acknowledges what the headphones said on their own. False when the link
    /// has closed.
    fn drain(&mut self) -> bool {
        while self.socket.waiting() {
            let Some(more) = self.socket.recv(50) else { return false };
            self.buf.extend(more);
            while self.next().is_some() {}
            if self.buf.len() > 8192 {
                return false;
            }
        }
        true
    }
}

fn level(b: u8) -> Option<i32> {
    (b <= 100).then_some(i32::from(b))
}

fn single(p: &[u8]) -> Option<Reading> {
    let &[0x11 | 0x23, SINGLE, percent, charging, ..] = p else { return None };
    Some(Reading::level(level(percent)?, charging == 1))
}

/// Level 0 = that earbud is not connected.
fn dual(p: &[u8]) -> Option<Buds> {
    let &[0x11 | 0x23, DUAL | 0x09, left, left_chg, right, right_chg, ..] = p else { return None };
    let bud = |b: u8| level(b).filter(|&l| l > 0).unwrap_or(-1);
    Some(Buds { left: bud(left), right: bud(right), left_charging: left_chg == 1, right_charging: right_chg == 1, case: None })
}

fn case(p: &[u8]) -> Option<(i32, bool)> {
    let &[0x11 | 0x23, 0x02 | CASE, percent, charging, ..] = p else { return None };
    Some((level(percent).filter(|&l| l > 0)?, charging == 1))
}

/// Sony's earbuds are WF-xxxx or LinkBuds; headbands (WH-, WI-, MDR-) answer the earbuds query too,
/// with one side missing, so they are asked for their single level first (#1160).
fn earbuds_by_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("wf-") || name.contains("wf1000") || name.contains("linkbuds") || name.contains("buds")
}

fn battery<W: Wire>(s: &mut Session<W>, version: Version, buds_first: bool) -> Option<Reading> {
    match version {
        Version::V1 => battery_v1(s),
        Version::V2 => battery_v2(s, buds_first),
    }
}

/// Never 22 here: a V1 pair switches itself off on it.
fn battery_v1<W: Wire>(s: &mut Session<W>) -> Option<Reading> {
    if let Some(r) = s.ask(&[0x10, SINGLE], &[0x11, SINGLE], 1200).and_then(|p| single(&p)) {
        return Some(r);
    }
    let mut buds = dual(&s.ask(&[0x10, DUAL], &[0x11, DUAL], 1200)?)?;
    buds.case = s.ask(&[0x10, CASE], &[0x11, CASE], 800).and_then(|p| case(&p));
    Reading::earbuds(buds)
}

fn battery_v2<W: Wire>(s: &mut Session<W>, buds_first: bool) -> Option<Reading> {
    // Earbuds are asked for their sides first: they also answer the single query, with one
    // level for both. A headband is asked the single query first, as it answers the earbuds one
    // with a missing side.
    if !buds_first && let Some(r) = s.ask(&[0x22, SINGLE], &[0x23, SINGLE], 1200).and_then(|p| single(&p)) {
        return Some(r);
    }
    for (buds, cradle) in V2_BUDS {
        if let Some(mut b) = s.ask(&[0x22, buds], &[0x23, buds], 1200).and_then(|p| dual(&p)) {
            b.case = s.ask(&[0x22, cradle], &[0x23, cradle], 800).and_then(|p| case(&p));
            return Reading::earbuds(b);
        }
    }
    if buds_first { s.ask(&[0x22, SINGLE], &[0x23, SINGLE], 1200).and_then(|p| single(&p)) } else { None }
}

fn read(d: &Device) -> Option<Reading> {
    owner::battery(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_escaped_and_checked() {
        assert_eq!(encode(COMMAND, 0, &[0x10, 0x00]), [0x3E, 0x0C, 0, 0, 0, 0, 2, 0x10, 0, 0x1E, 0x3C]);
        // A level of 62 % is the start byte, so it is escaped.
        let f = encode(COMMAND, 1, &[0x11, 0x00, 0x3E, 0x00]);
        assert!(f.windows(2).any(|w| w == [0x3D, 0x2E]));
        let mut buf = [&[0x55, 0x3C, 0x3E, 0x01][..], &f, &encode(ACK, 1, &[]), &f[..4]].concat();
        let (kind, seq, payload) = take(&mut buf).unwrap();
        assert_eq!((kind, seq), (COMMAND, 1));
        assert_eq!(single(&payload).map(|r| (r.percent, r.charging)), Some((62, false)));
        assert_eq!(take(&mut buf), Some((ACK, 1, vec![])));
        assert_eq!(take(&mut buf), None);
        assert_eq!(buf.len(), 4); // the unfinished frame waits
        let mut bad = f.clone();
        bad[7] ^= 1;
        assert_eq!(take(&mut bad), None);
    }

    #[test]
    fn headbands_are_not_earbuds() {
        for name in ["WF-1000XM5", "LinkBuds S", "WF-C700N"] {
            assert!(earbuds_by_name(name), "{name}");
        }
        for name in ["WH-1000XM5", "WI-C100", "MDR-XB950", "Sony XB"] {
            assert!(!earbuds_by_name(name), "{name}");
        }
    }

    #[test]
    fn battery_replies() {
        let b = dual(&[0x11, 0x01, 80, 0, 0, 0]).unwrap();
        assert_eq!((b.left, b.right), (80, -1));
        assert_eq!(case(&[0x11, 0x0A, 55, 1]), Some((55, true)));
        // Second protocol (WF-1000XM5): earbuds and case, plain and with threshold.
        let b = dual(&[0x23, 0x01, 70, 0, 65, 1]).unwrap();
        assert_eq!((b.left, b.right, b.right_charging), (70, 65, true));
        assert_eq!(dual(&[0x23, 0x09, 40, 0, 0, 0, 0x14]).map(|b| (b.left, b.right)), Some((40, -1)));
        assert_eq!(case(&[0x23, 0x02, 90, 0]), Some((90, false)));
        assert_eq!(case(&[0x23, 0x0A, 30, 1, 0x14]), Some((30, true)));
        assert!(dual(&[0x23, 0x00, 70, 0, 65, 0]).is_none());
        assert!(single(&[0x11, 0x01, 80, 0]).is_none());
        assert!(single(&[0x11, 0x00, 101, 0]).is_none());
        // A WH-1000XM5's reply as captured in PR #868: 15 %.
        let mut captured = vec![0x3E, 0x0C, 0x01, 0, 0, 0, 4, 0x23, 0, 0x0F, 0, 0x43, 0x3C];
        let (_, _, payload) = take(&mut captured).unwrap();
        assert_eq!(single(&payload).map(|r| (r.percent, r.charging)), Some((15, false)));
    }

    /// Frames recorded by libmdr (tests/WH-1000XM3-4.5.2 and tests/WF-1000XM5-6.1.0, MIT).
    #[test]
    fn recorded_frames_decode() {
        let frame = |hex: &str| {
            let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
            take(&mut bytes.clone()).expect("a whole frame with a good sum").2
        };
        assert_eq!(frame("3e0c000000000401004010613c"), [1, 0, 0x40, 0x10]);
        assert_eq!(frame("3e0c01000000080100030030180000613c"), [1, 0, 3, 0, 0x30, 0x18, 0, 0]);
        assert_eq!(frame("3e0c00000000086702010202010000833c"), [0x67, 2, 1, 2, 2, 1, 0, 0]);
        assert_eq!(frame("3e0c010000000767170100010014a83c"), [0x67, 0x17, 1, 0, 1, 0, 0x14]);
    }

    #[test]
    fn the_newer_service_is_tried_first_and_only_listed_ones() {
        let d = |services: &[Version]| Device { services: services.iter().map(|v| v.service()).collect(), ..Default::default() };
        assert_eq!(versions(&d(&[Version::V1])), [Version::V1]);
        assert_eq!(versions(&d(&[Version::V2])), [Version::V2]);
        assert_eq!(versions(&d(&[Version::V1, Version::V2])), [Version::V2, Version::V1]);
        assert_eq!(versions(&d(&[])), [Version::V2, Version::V1]);
    }
}
