//! MCHOSE X9 headset on its 2.4 GHz dongle (3837:6045), the V9 Turbo+ (3837:600A) and the
//! V9 Turbo (3837:600D), which answer the same read: `55 65 64 02` (100 %), matching M HUB, on
//! its owner's hardware in HaloBattery (MIT, github.com/HeyOkay/HaloBattery) issue #193 / pull
//! request #215. The V9 Turbo (3837:600D) was additionally checked on hardware: it reported 60 %,
//! the same level M HUB showed for the headset.
//!
//! Protocol as documented by HeadsetControl (GPL-3.0, github.com/Sapd/HeadsetControl,
//! lib/devices/mchose_x9.hpp: from a USB capture of M HUB, checked against its percentage); implemented
//! here from those facts. Vendor collection FF90:0001, report 55, 64 bytes each way:
//!
//!   request  55 65 01 00 ...
//!   reply    55 65 LL SS ...     LL = level in percent; SS = 02 on battery, 03 charging, 04 full
//!
//! The charging and full states are those of the same exchange on the ATK N9 V2 (atk_n9v2.rs); an X9
//! sent `55 65 64 03` in the recording in issue #147. Other values (1A = headset off) are refused.
//! Only this read is sent.
use std::sync::Mutex;

use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::HidDev;

const VID: u16 = 0x3837;
const MODELS: [(u16, &str, &str); 4] = [
    (0x6009, "mchose:v9turbo6009", "MCHOSE V9 Turbo Headset"),
    (0x6045, "mchose:x9", "MCHOSE X9"),
    (0x600A, "mchose:v9turbo", "MCHOSE V9 Turbo+"),
    (0x600D, "mchose:v9turbo600d", "MCHOSE V9 Turbo"),
];
const REQUEST: [u8; 3] = [0x55, 0x65, 0x01];
const ON_BATTERY: u8 = 0x02;
const CHARGING: u8 = 0x03;
const FULL: u8 = 0x04;
const REPLY_MS: u64 = 1500;
/// The V9 Turbo+'s dongle takes no request for minutes while the headset plays (#1305), so its silence
/// is not "off" until this long after the last level. A headset that is off says so (state 1A).
const SILENT_PID: u16 = 0x600A;
const SILENT_SEC: u64 = 600;
const OFF: u8 = 0x1A;
static LAST: Mutex<Option<((i32, bool, bool), u64)>> = Mutex::new(None);

fn parse_off(r: &[u8]) -> bool {
    r.len() >= 4 && r[..2] == REQUEST[..2] && r[3] == OFF
}

/// What to show for `answer` (None = silence, Some(None) = off), and since when it is known.
fn settle(last: &mut Option<((i32, bool, bool), u64)>, answer: Option<Option<(i32, bool, bool)>>, now: u64) -> Option<((i32, bool, bool), u64)> {
    match answer {
        Some(level) => *last = level.map(|l| (l, now)),
        None => *last = last.filter(|(_, at)| now.saturating_sub(*at) < SILENT_SEC),
    }
    *last
}

/// (level, charging, full) from a reply (report id included).
pub fn parse(r: &[u8]) -> Option<(i32, bool, bool)> {
    let ok = r.len() >= 4 && r[..2] == REQUEST[..2] && matches!(r[3], ON_BATTERY | CHARGING | FULL) && r[2] <= 100;
    ok.then(|| (r[2] as i32, r[3] == CHARGING, r[3] == FULL))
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
    let colls = ctx.find(VID, pid, |c| c.page() == 0xFF90 && c.usage() == 0x0001 && c.in_len() == 64 && c.out_len() == 64);
    if colls.is_empty() {
        return;
    }
    let base = DeviceStatus {
        key: key.into(),
        name: name.into(),
        kind: DeviceKind::Headset,
        via: "2.4 GHz dongle".into(),
        hw: Some((VID, pid)),
        grace_sec: 600,
        ..Default::default()
    };
    if pid == SILENT_PID {
        let answer = colls.iter().find_map(|c| HidDev::open(c)?.ask(&REQUEST, REPLY_MS, |r| if parse_off(r) { Some(None) } else { parse(r).map(Some) }));
        let shown = settle(&mut LAST.lock().unwrap_or_else(|e| e.into_inner()), answer, crate::history::now_secs());
        let s = match shown {
            Some(((percent, charging, full), at)) => DeviceStatus { percent, charging, full, measured_at: Some(at), ..base },
            None => DeviceStatus { connected: false, ..base },
        };
        ctx.add(s, VID, pid);
        return;
    }
    let s = match colls.iter().find_map(|c| HidDev::open(c)?.ask(&REQUEST, REPLY_MS, parse)) {
        Some((percent, charging, full)) => DeviceStatus { percent, charging, full, ..base },
        None => DeviceStatus { connected: false, ..base },
    };
    ctx.add(s, VID, pid);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_v9_turbo_keeps_its_level_until_it_says_off() {
        let level = (80, false, false);
        let mut last = None;
        assert_eq!(settle(&mut last, None, 5), None);
        assert_eq!(settle(&mut last, Some(Some(level)), 10), Some((level, 10)));
        assert_eq!(settle(&mut last, None, 10 + SILENT_SEC - 1), Some((level, 10)));
        assert_eq!(settle(&mut last, None, 10 + SILENT_SEC), None);
        settle(&mut last, Some(Some(level)), 700);
        assert!(parse_off(&[0x55, 0x65, 0x00, 0x1A]) && !parse_off(&[0x55, 0x65, 0x64, 0x02]));
        assert_eq!(settle(&mut last, Some(None), 701), None);
    }

    #[test]
    fn replies() {
        assert_eq!(parse(&[0x55, 0x65, 76, 0x02, 0]), Some((76, false, false)));
        assert_eq!(parse(&[0x55, 0x65, 100, 0x03, 0]), Some((100, true, false))); // issue #147
        assert_eq!(parse(&[0x55, 0x65, 100, 0x04, 0]), Some((100, false, true)));
        assert_eq!(parse(&[0x55, 0x65, 0, 0x1A, 0]), None); // off
        assert_eq!(parse(&[0x55, 0x65, 1, 0x00, 0]), None); // the request, or another field
        assert_eq!(parse(&[0x55, 0x65, 101, 0x02, 0]), None);
        assert_eq!(parse(&[0x55, 0x66, 76, 0x02, 0]), None);
    }
}
