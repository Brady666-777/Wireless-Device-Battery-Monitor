//! Noise control (NC/ASM) of Sony MDR headphones: what a pair can do, and its packets.
//!
//! What a pair can do comes from its own list of functions, never from its name. Packets and
//! function numbers: libmdr of SonyHeadphonesClient (MIT, commit 6d6296ad), `ProtocolV2T1.hpp` and
//! `HeadphonesV2.cpp`; type 17 also at https://github.com/Leonard013/sony-ult-ctl#protocol and
//! checked on a WH-ULT900N.
//!
//!   06 00 -> 07 00 count functions      V1: one byte each, V2: function, priority
//!   66 type -> 67 type ...              read; 69 type ...: changed by the button or another app
//!   V2 type 17 (function 6B): status(1 = settled) on/off mode(0 NC, 1 ambient) voice level
//!   V2 type 19 (function 6D): the same, then automatic ambient on/off and its sensitivity
//!
//! V1 02/03: Headphones.cpp, HeadphonesV1.cpp and HeadphonesV1T1.cpp (same commit).
//! V2 22: ASM_SEAMLESS. Never use libmdr's fallback to 17.
use super::{Session, Version, Wire};
use crate::util::Deadline;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Cancel,
    Ambient { level: u8, voice: bool },
    Off,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Cancel => "noise-cancelling",
            Self::Ambient { .. } => "ambient",
            Self::Off => "off",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Disconnected,
    Unavailable,
    Unconfirmed,
    /// The pair answers, but has no noise control this program knows how to set.
    Unsupported,
}

/// What the noise control of a pair can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    pub version: Version,
    /// The type its noise control is read and written with; 0: the pair lists none.
    pub kind: u8,
    /// The packets of this type are proven (see above): changes may be sent.
    pub write: bool,
}

/// A reading of the noise control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading {
    pub mode: Mode,
    /// The ambient sound settings the pair keeps while another mode is on, when it tells them.
    pub ambient: Option<(u8, bool)>,
    /// The change asked for is what the pair reads back (true for a plain reading).
    pub confirmed: bool,
}

/// V2: function number -> type, whether its packets are proven. The first one listed counts.
const V2_KINDS: [(u8, u8, bool); 11] = [
    (0x6B, 0x17, true),
    (0x6D, 0x19, true),
    (0x67, 0x22, true),
    (0x6C, 0x18, false),
    (0x6A, 0x16, false),
    (0x68, 0x15, false),
    (0x65, 0x14, false),
    (0x64, 0x13, false),
    (0x63, 0x12, false),
    (0x62, 0x11, false),
    (0x61, 0x01, false),
];
/// V1: noise cancelling with ambient sound, noise cancelling, ambient sound. ANC alone has no proven write.
const V1_KINDS: [(u8, u8, bool); 3] = [(0x62, 0x02, true), (0x63, 0x03, true), (0x61, 0x01, false)];

impl Caps {
    /// From the answer to 06 00. None when it is not one.
    pub(super) fn from_functions(version: Version, reply: &[u8]) -> Option<Self> {
        let [0x07, 0, count, list @ ..] = reply else { return None };
        let step = if version == Version::V2 { 2 } else { 1 };
        if list.len() != usize::from(*count) * step {
            return None;
        }
        let has = |function: u8| list.iter().step_by(step).any(|&f| f == function);
        let kinds: &[(u8, u8, bool)] = if version == Version::V2 { &V2_KINDS } else { &V1_KINDS };
        let found = kinds.iter().find(|k| has(k.0));
        Some(Self { version, kind: found.map_or(0, |k| k.1), write: found.is_some_and(|k| k.2) })
    }

    /// The card and the headphones tab offer the switch.
    pub fn switchable(self) -> bool {
        self.write && matches!((self.version, self.kind), (Version::V1, 2 | 3) | (Version::V2, 0x17 | 0x19 | 0x22))
    }

    pub fn segments(self) -> usize {
        if !self.switchable() {
            0
        } else if matches!(self.kind, 3 | 0x22) {
            2
        } else {
            3
        }
    }

    /// For the status line the taskbar sends to a dashboard.
    pub fn encode(self) -> String {
        format!("{},{},{}", self.version.name(), self.kind, u8::from(self.write))
    }

    pub fn decode(raw: &str) -> Option<Self> {
        let mut f = raw.split(',');
        let version = match f.next()? {
            "V1" => Version::V1,
            "V2" => Version::V2,
            _ => return None,
        };
        Some(Self { version, kind: f.next()?.parse().ok()?, write: f.next()? == "1" })
    }

    fn length(self) -> usize {
        if self.kind == 0x19 { 9 } else { 7 }
    }

    /// A reply (67) or a change the pair tells on its own (69). None for every type not proven.
    pub(super) fn parse(self, data: &[u8]) -> Option<Reading> {
        if !self.switchable() || !matches!(data, [0x67|0x69, k, ..] if *k==self.kind) {
            return None;
        }
        // V2 valueChangeStatus 0 means the setting is still changing. The
        // target may already be echoed in both RET and NTFY at this point.
        if self.version == Version::V2 && data.get(2) != Some(&1) {
            return None;
        }
        if self.version == Version::V1 || self.kind == 0x22 {
            let (on, nc, voice, level) = match *data {
                [_, 2, on, ty, nc, 1, v, l] if ty <= 2 && nc <= if ty == 2 { 2 } else { 1 } => (on, nc, v, l),
                [_, 3, on, 1, v, l] | [_, 0x22, 1, on, v, l] => (on, 0, v, l),
                _ => return None,
            };
            if on > 1 || voice > 1 || level > 20 {
                return None;
            }
            let voice = voice == 1;
            let mode = if on == 0 {
                Mode::Off
            } else if nc > 0 {
                Mode::Cancel
            } else {
                Mode::Ambient { level, voice }
            };
            let ambient = (level > 0 || matches!(mode, Mode::Ambient { .. })).then_some((level, voice));
            return Some(Reading { mode, ambient, confirmed: true });
        }
        if data.len() < self.length() {
            return None;
        }
        let [on, ambient, voice, level] = data[3..7] else { return None };
        if on > 1 || ambient > 1 {
            return None;
        }
        let settings = (voice <= 1 && level <= 20).then_some((level, voice == 1));
        let mode = match (on, ambient) {
            (0, _) => Mode::Off,
            (_, 0) => Mode::Cancel,
            _ => settings.map(|(level, voice)| Mode::Ambient { level, voice })?,
        };
        // A pair that tells level 0 outside ambient sound does not tell its level.
        let kept = settings.filter(|&(level, _)| level > 0 || matches!(mode, Mode::Ambient { .. }));
        Some(Reading { mode, ambient: kept, confirmed: true })
    }

    /// The packet that sets `want`, from the pair's own last answer: what is not asked for (the
    /// ambient level outside ambient sound, automatic ambient sound) stays as it is.
    fn command(self, last: &[u8], want: Mode) -> Option<Vec<u8>> {
        let current = self.parse(last)?;
        if self.version == Version::V1 || self.kind == 0x22 {
            let mut p = last.to_vec();
            p[0] = 0x68;
            let n = p.len();
            if let Mode::Ambient { level, voice } = want {
                if level > 20 {
                    return None;
                }
                p[n - 2] = u8::from(voice);
                p[n - 1] = level;
            }
            if want == Mode::Cancel && self.segments() == 2 {
                return None;
            }
            if self.version == Version::V2 {
                p[2] = 1;
                p[3] = u8::from(want != Mode::Off);
            } else {
                // V1: turning on vs completing an adjustment of an already active effect.
                p[2] = if want == Mode::Off {
                    0
                } else if current.mode == Mode::Off {
                    1
                } else {
                    0x11
                };
                if self.kind == 2 {
                    p[4] = match want {
                        Mode::Off => p[4],
                        Mode::Cancel => {
                            if p[3] == 2 {
                                2
                            } else {
                                1
                            }
                        }
                        Mode::Ambient { .. } => 0,
                    };
                    if p[4] != 0 {
                        p[7] = 0;
                    }
                }
            }
            return Some(p);
        }
        let mut p = last[..self.length()].to_vec();
        (p[0], p[2], p[3]) = (0x68, 1, u8::from(want != Mode::Off));
        match want {
            Mode::Off => {}
            Mode::Cancel => p[4] = 0,
            Mode::Ambient { level, voice } if level <= 20 => (p[4], p[5], p[6]) = (1, u8::from(voice), level),
            Mode::Ambient { .. } => return None,
        }
        if p[5] > 1 || p[6] > 20 {
            (p[5], p[6]) = (0, p[6].min(20));
        }
        Some(p)
    }

    /// `got` is what was asked for. With automatic ambient sound the pair moves the level itself.
    pub(super) fn confirms(self, want: Mode, got: Mode, last: &[u8]) -> bool {
        let moves = self.kind == 0x19 && last.get(7) == Some(&1);
        want == got || (moves && matches!((want, got), (Mode::Ambient { voice: a, .. }, Mode::Ambient { voice: b, .. }) if a == b))
    }
}

/// Asks the pair what it can do (only reading).
pub(super) fn capabilities<W: Wire>(s: &mut Session<W>, version: Version) -> Option<(Caps, Vec<u8>)> {
    let reply = s.ask(&[0x06, 0], &[0x07], 1500)?;
    let caps = Caps::from_functions(version, &reply)?;
    let step = if version == Version::V1 { 1 } else { 2 };
    let mut functions: Vec<_> = reply[3..].iter().copied().step_by(step).collect();
    functions.sort_unstable();
    functions.dedup();
    Some((caps, functions))
}

/// The model the pair names itself, not the name Windows shows (that one can be the user's).
pub(super) fn model<W: Wire>(s: &mut Session<W>) -> Option<String> {
    let reply = s.ask(&[0x04, 0x01], &[0x05, 0x01], 800)?;
    let text = reply.get(3..3 + usize::from(*reply.get(2)?))?;
    safe_model(std::str::from_utf8(text).ok()?).map(str::to_owned)
}

/// Only a product code or a recognised marketing model from the MDR model field.
/// Never use a Bluetooth alias, device key or arbitrary printable device text.
pub(super) fn safe_model(name: &str) -> Option<&str> {
    let named = matches!(name, "ULT WEAR" | "LinkBuds" | "LinkBuds S" | "LinkBuds Fit" | "LinkBuds Open" | "LinkBuds Clip");
    let code = ["WH-", "WF-", "WI-", "MDR-"].iter().filter_map(|prefix| name.strip_prefix(prefix)).any(|s| {
        (3..=9).contains(&s.len())
            && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            && s.bytes().any(|b| b.is_ascii_digit())
            && s.bytes().any(|b| b.is_ascii_uppercase())
    });
    (named || code).then_some(name)
}

/// The mode now, with the answer itself (a change is built from it).
pub(super) fn query<W: Wire>(s: &mut Session<W>, caps: Caps) -> Option<(Reading, Vec<u8>)> {
    query_until(s, caps, &Deadline::in_ms(1500))
}

fn query_until<W: Wire>(s: &mut Session<W>, caps: Caps, until: &Deadline) -> Option<(Reading, Vec<u8>)> {
    if !caps.switchable() {
        return None;
    }
    while !until.passed() && !s.end.passed() {
        let raw = s.ask(&[0x66, caps.kind], &[0x67, caps.kind], u64::from(until.left_ms()))?;
        if caps.version == Version::V2 && raw.get(2) == Some(&0) {
            std::thread::sleep(Duration::from_millis(30));
            continue;
        }
        return Some((caps.parse(&raw)?, raw));
    }
    None
}

/// How long a change may take to show in what the headphones read back.
const SETTLE_MS: u64 = 1200;

/// A change that was sent: how long the write took until its ACK, and what was read back.
pub(super) struct Change {
    pub write_us: u64,
    pub confirm_us: u64,
    /// None: nothing was read back.
    pub reading: Option<Reading>,
}

/// Sends `want` after the valid answer `last`, once, and reads the mode back until it fits. None:
/// the packet cannot be built, nothing was sent.
pub(super) fn change<W: Wire>(s: &mut Session<W>, caps: Caps, last: &[u8], want: Mode) -> Option<Change> {
    let packet = caps.command(last, want)?;
    let from = super::timing::now_us();
    s.put(&packet, 1200);
    let sent = super::timing::now_us();
    // An ACK says the packet arrived, not that the mode changed. Ask for the mode rather than wait
    // for a notification that may not come.
    let until = Deadline::in_ms(SETTLE_MS);
    let reading = loop {
        let Some((mut reading, raw)) = query_until(s, caps, &until) else { break None };
        reading.confirmed = caps.confirms(want, reading.mode, &raw);
        if reading.confirmed || until.left_ms() <= 30 {
            break Some(reading);
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    Some(Change { write_us: sent - from, confirm_us: super::timing::now_us() - sent, reading })
}

#[cfg(test)]
mod tests {
    use super::*;

    const V17: Caps = Caps { version: Version::V2, kind: 0x17, write: true };
    const V19: Caps = Caps { version: Version::V2, kind: 0x19, write: true };

    fn bytes(hex: &str) -> Vec<u8> {
        hex.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }

    #[test]
    fn what_a_pair_can_do_comes_from_its_own_list() {
        // Read from a WH-ULT900N.
        let ult = bytes(
            "07 00 1e 10 ff 12 ff 13 ff 14 ff 15 ff 20 ff 23 ff 25 10 27 ff 32 13 53 04 69 0c 6b 03 70 01 93 ff f4 09 90 ff a1 05 f1 11 b2 16 b7 ff c1 ff c2 ff d1 08 d2 0b d3 0d e3 06 e2 07 f9 14 fd 0f",
        );
        assert_eq!(Caps::from_functions(Version::V2, &ult), Some(V17));
        // Recorded by libmdr: WH-1000XM3 (V1, NC with ambient sound).
        let xm3 = bytes("07 00 13 11 c1 12 13 14 30 71 62 81 42 41 51 a1 e1 e2 d1 d2 f4 39");
        assert_eq!(Caps::from_functions(Version::V1, &xm3), Some(Caps { version: Version::V1, kind: 2, write: true }));
        // Recorded by libmdr: WF-LC900 lists no noise control at all.
        let clip = bytes(
            "07 00 1e 10 ff 11 ff 12 ff 13 ff 14 ff 15 ff 17 ff 19 ff 23 ff 27 ff 29 ff 2a ff 32 14 50 04 90 ff a1 05 b2 15 b8 08 c1 ff d2 09 d3 0e e1 06 e2 07 eb 10 e6 02 e8 ff e9 ff f3 0c fa 0a fd 0d",
        );
        assert_eq!(Caps::from_functions(Version::V2, &clip), Some(Caps { version: Version::V2, kind: 0, write: false }));
        // A priority byte is not a function; a list cut short is no list.
        assert_eq!(Caps::from_functions(Version::V2, &bytes("07 00 01 10 6b")).map(|c| c.kind), Some(0));
        assert_eq!(Caps::from_functions(Version::V2, &bytes("07 00 02 6b 03")), None);
    }

    #[test]
    fn unproven_types_are_neither_read_nor_written() {
        for (function, kind, write) in V2_KINDS {
            let caps = Caps::from_functions(Version::V2, &[7, 0, 1, function, 1]).unwrap();
            assert_eq!((caps.kind, caps.write), (kind, write));
            assert_eq!(write, matches!(kind, 0x17 | 0x19 | 0x22));
            let reply = if kind == 0x22 { vec![0x67, kind, 1, 1, 0, 20] } else { vec![0x67, kind, 1, 1, 0, 0, 20, 0, 0] };
            assert_eq!(caps.parse(&reply).is_some(), write);
            assert_eq!(caps.command(&reply, Mode::Off).is_some(), write);
            assert_eq!(Caps::decode(&caps.encode()), Some(caps));
        }
    }

    #[test]
    fn v1_and_ambient_only_frames() {
        let ambient = Mode::Ambient { level: 9, voice: true };
        let c = Caps { version: Version::V1, kind: 2, write: true };
        let xm3 = bytes("67 02 01 02 02 01 00 00");
        assert_eq!(c.parse(&xm3).unwrap().mode, Mode::Cancel);
        assert_eq!(c.command(&xm3, ambient), Some(bytes("68 02 11 02 00 01 01 09")));
        assert_eq!(c.command(&xm3, Mode::Off), Some(bytes("68 02 00 02 02 01 00 00")));
        assert_eq!(c.command(&bytes("69 02 00 00 00 01 01 09"), Mode::Cancel), Some(bytes("68 02 01 00 01 01 01 00")));
        assert_eq!(c.command(&bytes("67 02 01 02 00 01 01 09"), Mode::Cancel), Some(bytes("68 02 11 02 02 01 01 00")));
        for bad in ["67 02 01 02 03 01 00 00", "67 02 01 02 02 00 00 00", "67 02 10 02 02 01 00 00", "67 02 01 02 00 01 00 15"] {
            assert!(c.command(&bytes(bad), ambient).is_none());
        }
        for (caps, read, set, off) in [
            (Caps { kind: 3, ..c }, "67 03 00 01 00 00", "68 03 01 01 01 09", "68 03 00 01 01 09"),
            (Caps { kind: 0x22, ..V17 }, "67 22 01 00 00 00", "68 22 01 01 01 09", "68 22 01 00 01 09"),
        ] {
            assert_eq!(caps.segments(), 2);
            assert_eq!(caps.command(&bytes(read), ambient), Some(bytes(set)));
            let mut notification = bytes(set);
            notification[0] = 0x69;
            assert_eq!(caps.parse(&notification).unwrap().mode, ambient);
            assert_eq!(caps.command(&notification, Mode::Off), Some(bytes(off)));
            assert!(caps.command(&notification, Mode::Cancel).is_none());
        }
    }

    #[test]
    fn only_finished_v2_changes_are_readable() {
        for (caps, mut packet) in [
            (V17, bytes("67 17 00 01 00 00 14")),
            (V19, bytes("67 19 00 01 01 00 0d 01 02")),
            (Caps { kind: 0x22, ..V17 }, bytes("67 22 00 01 00 0d")),
        ] {
            for command in [0x67, 0x69] {
                packet[0] = command;
                packet[2] = 0;
                assert!(caps.parse(&packet).is_none(), "{packet:02x?}");
                assert!(caps.command(&packet, Mode::Off).is_none());
                packet[2] = 1;
                assert!(caps.parse(&packet).unwrap().confirmed);
            }
        }
        // V1 uses this byte for the on/off switch.
        let v1 = Caps { version: Version::V1, kind: 2, write: true };
        assert_eq!(v1.parse(&bytes("67 02 00 02 00 01 00 14")).unwrap().mode, Mode::Off);
    }

    #[test]
    fn replies() {
        let read = |hex: &str| V17.parse(&bytes(hex)).map(|r| (r.mode, r.ambient));
        // Captured on a WH-ULT900N.
        assert_eq!(read("67 17 01 01 01 00 14"), Some((Mode::Ambient { level: 20, voice: false }, Some((20, false)))));
        assert_eq!(read("67 17 01 01 00 00 14"), Some((Mode::Cancel, Some((20, false)))));
        // Recorded by libmdr on a WF-1000XM5: off, with the ambient settings it keeps.
        assert_eq!(read("67 17 01 00 01 00 14"), Some((Mode::Off, Some((20, false)))));
        assert_eq!(read("69 17 01 01 01 01 08"), Some((Mode::Ambient { level: 8, voice: true }, Some((8, true)))));
        // Level 0 outside ambient sound says nothing about the level.
        assert_eq!(read("67 17 01 01 00 02 00 00"), Some((Mode::Cancel, None)));
        assert_eq!(read("67 17 01 01 00 00 00"), Some((Mode::Cancel, None)));
        for bad in ["67 17 01 01 01 00", "67 17 01 01 01 00 15", "67 16 01 01 01 00 09", "68 17 01 01 01 00 09", "67 17 01 02 00 00 09", "67 17 01 01 02 00 09"]
        {
            assert_eq!(read(bad), None, "{bad}");
        }
        assert!(V19.parse(&bytes("67 19 01 01 01 00 14")).is_none(), "cut short");
    }

    #[test]
    fn writes_change_only_what_is_asked_for() {
        let last = bytes("67 17 01 01 01 01 0d");
        assert_eq!(V17.command(&last, Mode::Cancel).unwrap(), bytes("68 17 01 01 00 01 0d"));
        assert_eq!(V17.command(&last, Mode::Off).unwrap(), bytes("68 17 01 00 01 01 0d"));
        assert_eq!(V17.command(&last, Mode::Ambient { level: 15, voice: false }).unwrap(), bytes("68 17 01 01 01 00 0f"));
        assert!(V17.command(&last, Mode::Ambient { level: 21, voice: false }).is_none());
        // Automatic ambient sound and its sensitivity stay.
        let last = bytes("67 19 01 01 01 00 0d 01 02");
        assert_eq!(V19.command(&last, Mode::Cancel).unwrap(), bytes("68 19 01 01 00 00 0d 01 02"));
        assert_eq!(V19.command(&last, Mode::Ambient { level: 5, voice: true }).unwrap(), bytes("68 19 01 01 01 01 05 01 02"));
        // Never from an answer of another type.
        assert!(V17.command(&last, Mode::Off).is_none());
    }

    #[test]
    fn automatic_ambient_sound_may_move_the_level() {
        let (want, got) = (Mode::Ambient { level: 10, voice: false }, Mode::Ambient { level: 14, voice: false });
        assert!(V19.confirms(want, got, &bytes("67 19 01 01 01 00 0e 01 00")));
        assert!(!V19.confirms(want, got, &bytes("67 19 01 01 01 00 0e 00 00")));
        assert!(!V17.confirms(want, got, &bytes("67 17 01 01 01 00 0e")));
        assert!(!V19.confirms(Mode::Off, got, &bytes("67 19 01 01 01 00 0e 01 00")));
    }
}
