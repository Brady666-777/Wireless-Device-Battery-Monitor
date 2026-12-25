//! AULA Kunlun X5 on its 2.4 GHz receiver 38A6:28F9.
//!
//! Protocol recovered from AULA Web Hub and checked on the reporter's mouse (Nickanet12, issue
//! #194). Collection FFA8:0002, 64-byte reports, only two read requests are sent:
//!
//!   0B D0 00 ...   ->  0A D0 02 00 SS            SS = 1: the mouse is linked to the receiver
//!   0B 81 00 ...   ->  0A 81 LL 00 ...           byte 17 = charging, 18 = level %, 19 = full
//!
//! Byte 3 of a reply is its status (0 = ok). Not tried on hardware here.
use std::sync::Mutex;

use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::HidDev;

/// The Kunlun L5's receiver has the same collection and link reply (#1346), not confirmed.
const MODELS: [(u16, &str, &str); 2] = [(0x28F9, "aula:x5", "AULA Kunlun X5"), (0x2F1A, "aula:l5", "AULA Kunlun L5")];
const VID: u16 = 0x38A6;

/// The receivers that have given a level: only then are they shown as asleep while the mouse is away.
static ANSWERED: Mutex<Vec<u16>> = Mutex::new(Vec::new());

/// A successful reply to `command`.
fn reply(r: &[u8], command: u8) -> bool {
    r.len() > 4 && r[0] == 0x0A && r[1] == command && r[3] == 0
}

fn linked(r: &[u8]) -> Option<bool> {
    (reply(r, 0xD0) && r[4] <= 1).then(|| r[4] == 1)
}

/// `(level, charging, full)`.
fn battery(r: &[u8]) -> Option<(i32, bool, bool)> {
    if !reply(r, 0x81) {
        return None;
    }
    let &[charging, level @ 1..=100, full, ..] = r.get(17..)? else { return None };
    Some((i32::from(level), charging == 1, full == 1))
}

pub fn poll(ctx: &mut PollContext) {
    for (pid, key, name) in MODELS {
        poll_model(ctx, pid, key, name);
    }
}

fn poll_model(ctx: &mut PollContext, pid: u16, key: &str, name: &str) {
    if ctx.is_claimed(VID, pid) {
        return;
    }
    let colls = ctx.find(VID, pid, |c| c.page() == 0xFFA8 && c.usage() == 0x0002 && c.out_len() >= 64 && c.in_len() >= 64);
    let Some(d) = colls.first().and_then(HidDev::open) else { return };
    let Some(link) = d.ask(&[0x0B, 0xD0], 500, linked) else { return };
    let reading = if link { d.ask(&[0x0B, 0x81], 500, battery) } else { None };
    let base = DeviceStatus {
        key: key.into(),
        name: name.into(),
        kind: DeviceKind::Mouse,
        via: "2.4 GHz receiver".into(),
        hw: Some((VID, pid)),
        grace_sec: 1800,
        ..Default::default()
    };
    let mut answered = ANSWERED.lock().unwrap_or_else(|e| e.into_inner());
    let s = match reading {
        Some((percent, charging, full)) => {
            if !answered.contains(&pid) {
                answered.push(pid);
            }
            DeviceStatus { percent, charging: charging || full, full, ..base }
        }
        None if answered.contains(&pid) => DeviceStatus { asleep: true, ..base },
        None => return,
    };
    ctx.add(s, VID, pid);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captured_replies() {
        // Issue #194: connected, 71 %, on battery.
        assert_eq!(linked(&[0x0A, 0xD0, 0x02, 0x00, 0x01, 0x00]), Some(true));
        assert_eq!(linked(&[0x0A, 0xD0, 0x02, 0x00, 0x00, 0x00]), Some(false));
        let mut r = vec![0x0A, 0x81, 0x2F, 0x00, 0x05, 0xFD, 0x91, 0xA2, 0xAD, 0xF8, 0x50, 0x43, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x47, 0x00, 0x01];
        r.resize(64, 0);
        assert_eq!(battery(&r), Some((71, false, false)));
        r[17] = 1;
        assert_eq!(battery(&r), Some((71, true, false)));
        r[18] = 0;
        assert_eq!(battery(&r), None); // no level
        r[18] = 71;
        r[3] = 1;
        assert_eq!(battery(&r), None); // error status
        assert_eq!(battery(&[0x0A, 0x81, 0, 0, 0]), None); // short
        assert_eq!(linked(&[0x0B, 0xD0, 0, 0, 0]), None); // our request read back
    }
}
