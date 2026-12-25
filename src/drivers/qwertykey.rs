//! QwertyKey QKM1 (GM828), USB-C 2.4 GHz receiver 248A:FF41.
//!
//! Candidate protocol from static inspection of QKM1 DeviceDriver.exe (v1.0.0.0;
//! config.xml software v1.0.0.3) and DUI.dll, not a hardware capture.
//! The application sends a 21-byte feature report beginning 51 06, then reads
//! its status. Response bytes 4..8 identify the mouse, byte 10 contains mode
//! (bits 0..2) and link (bit 3), byte 11 is the battery percentage, and byte
//! 12 is charging state. The gauge scales its value by 100.
//! This is the same report family as machenike.rs, but QKM1 has different IDs.
//! Only the owner's identified FF41 receiver is enabled in this candidate.
//! FF40 (USB-A receiver) and FF20 (cable) are in the vendor configuration but
//! deliberately excluded until their behavior is verified.
//! No commands other than the vendor application's status request are sent.
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::{self, HidColl, HidDev};
use crate::util::sleep_ms;

const VID: u16 = 0x248A;
const RECEIVER: u16 = 0xFF41;
const MOUSE_PID: u16 = 0xFF20;
const REPORT: u8 = 0x51;
const STATUS: u8 = 0x06;
const LEN: usize = 21;
const KEY: &str = "qwertykey:qkm1";

#[derive(Debug, PartialEq, Eq)]
enum State {
    Battery(i32, bool),
    Away,
}

fn request() -> [u8; LEN] {
    let mut r = [0; LEN];
    r[0] = REPORT;
    r[1] = STATUS;
    r
}

fn decode(r: &[u8]) -> Option<State> {
    // Conservatively require the known protocol's header, expected mouse
    // identity and wireless mode. These guards still need real-device checks.
    if r.len() != LEN || r[..3] != [REPORT, STATUS, 1]
        || u16::from_le_bytes([r[4], r[5]]) != VID
        || u16::from_le_bytes([r[6], r[7]]) != MOUSE_PID
        || !matches!(r[10] & 7, 1 | 3)
    {
        return None;
    }
    if r[10] & 8 == 0 {
        return Some(State::Away);
    }
    (r[11] <= 100 && r[12] <= 1)
        .then(|| State::Battery(i32::from(r[11]), r[12] == 1))
}

fn read(c: &HidColl) -> Option<State> {
    let d = HidDev::open_feature_only(c)?;
    if !d.set_feature_exact(&request()) {
        return None;
    }
    // The feature buffer may initially contain an older reply.
    // Header/identity/mode validation prevents interpreting unrelated reports.
    (0..5).find_map(|_| {
        sleep_ms(40);
        d.get_feature_exact(REPORT, LEN).and_then(|r| decode(&r))
    })
}

pub fn poll(ctx: &mut PollContext) {
    if ctx.is_claimed(VID, RECEIVER) {
        return;
    }
    let colls = ctx.find(VID, RECEIVER, |c| {
        c.iface == 1 && c.page() == 0x008C && c.usage() == 0x0001
            && c.feat_len() >= LEN as u16
    });
    let colls: Vec<HidColl> = colls.into_iter()
        .filter(|c| hid::product_string(c).trim().eq_ignore_ascii_case("QKM1"))
        .collect();
    if colls.is_empty() {
        return;
    }
    let base = DeviceStatus {
        key: KEY.into(),
        name: "QwertyKey QKM1".into(),
        via: "2.4 GHz receiver".into(),
        kind: DeviceKind::Mouse,
        hw: Some((VID, RECEIVER)),
        grace_sec: 1800,
        ..Default::default()
    };
    match colls.iter().find_map(read) {
        Some(State::Battery(percent, charging)) => {
            ctx.add(DeviceStatus { percent, charging, ..base }, VID, RECEIVER);
        }
        Some(State::Away) => {
            ctx.add(DeviceStatus { connected: false, ..base }, VID, RECEIVER);
        }
        None => ctx.claim(VID, RECEIVER),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic response fixtures, not captures from QKM1.
    fn reply(mode: u8, level: u8, charge: u8) -> [u8; LEN] {
        let mut r = request();
        r[2] = 1;
        r[4..6].copy_from_slice(&VID.to_le_bytes());
        r[6..8].copy_from_slice(&MOUSE_PID.to_le_bytes());
        r[10] = mode;
        r[11] = level;
        r[12] = charge;
        r
    }

    #[test]
    fn exact_request() {
        let r = request();
        assert_eq!(&r[..2], &[0x51, 0x06]);
        assert!(r[2..].iter().all(|&b| b == 0));
    }

    #[test]
    fn battery_readings() {
        assert_eq!(decode(&reply(0x0B, 74, 0)), Some(State::Battery(74, false)));
        assert_eq!(decode(&reply(0x09, 100, 1)), Some(State::Battery(100, true)));
        assert_eq!(decode(&reply(0x0B, 0, 0)), Some(State::Battery(0, false)));
        assert_eq!(decode(&reply(0x03, 74, 0)), Some(State::Away));
    }

    #[test]
    fn reject_invalid_responses() {
        assert_eq!(decode(&reply(0x0B, 101, 0)), None);
        assert_eq!(decode(&reply(0x0B, 74, 2)), None);
        assert_eq!(decode(&reply(0, 74, 0)), None);
        assert_eq!(decode(&reply(0x0A, 74, 0)), None);
        assert_eq!(decode(&request()), None);
        assert_eq!(decode(&[0x51, 0x06]), None);
        let mut wrong = reply(0x0B, 74, 0);
        wrong[6] = 0x4E;
        assert_eq!(decode(&wrong), None);
        let mut wrong = reply(0x0B, 74, 0);
        wrong[1] = 7;
        assert_eq!(decode(&wrong), None);
    }
}
