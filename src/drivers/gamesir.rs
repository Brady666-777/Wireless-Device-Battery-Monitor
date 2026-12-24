//! GameSir G7 Pro 8K PC (Aimlabs), in XInput mode. The Xbox battery report can
//! say 100% while the vendor HID stream carries the actual percentage.
//!
//! 3537:1098 (e.g. Nova 2) is asked on FF7A:0001 (65-byte unnumbered reports) instead:
//!   request  00 01 01 00 ...
//!   reply    00 [1] = 01, [2..8] the pad's address (zeros: nothing linked), [19] level %, FF while
//!            charging (no level then)
//! From issue #826 (captured and compared with GameSir's app) and BrimDeck
//! (src/BrimDeck.Core/Brands/GameSir.cs, from GamesirBatteryTray, MIT). The status frames streamed
//! on the same collection (F4 ..) are skipped.
//!
//! The same 12 report on FFF0:0040 (byte 35 charging, byte 36 level) is also read, not tried on
//! hardware here, from:
//!  * the Cyclone 2 on 3537:100B, asked with 0F 03 (github.com/vdemonchy/cyclone2-linux, as the
//!    original C++ BatteryHub reads it, confirmed on one there);
//!  * the other editions of the G7 Pro in GameSir Connect's table, asked with 0F 0B, "read current
//!    profile" (HaloBattery, MIT, providers/gamesir.py).
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::{self, HidColl, HidDev};
use crate::util::Deadline;

const VID: u16 = 0x3537;
const CABLE: u16 = 0x10C5;
const RECEIVER: u16 = 0x10C6;
/// The pads that answer the vendor status request on FF7A:0001: the Nova 2 on 1098, and
/// the Nova Vision receiver on 10BD (captured on hardware; the same dongle enumerates as
/// 2106 while no pad is linked).
const STATUS_PADS: [u16; 7] = [0x1098, 0x10BD, 0x100F, 0x1040, 0x1141, 0x105A, 0x10BE];
/// Of those, the ones whose level byte has the charging flag in bit 7 (the original's gamesir.cpp).
const BIT7_PADS: [u16; 3] = [0x1141, 0x105A, 0x10BE];
/// The Cyclone 2 on its cable or dock; the idle G7 dongle shares the id, so the product name must
/// say Cyclone (HaloBattery, providers/gamesir.py, its issue #221).
const CYCLONE_CHARGING: u16 = 0x0575;

/// A standard G7 Pro's receiver with the same collection in its owner's report: left to XInput until it answers.
const G7_UNCONFIRMED: u16 = 0x100A;

/// (product, on its cable, name, command byte after 0F) of the pads that send report 12.
const PADS: [(u16, bool, &str, u8); 18] = [
    // The standard edition's receiver: its owner's captures carry 97 % and 94 % in byte 36 of this report.
    (0x1035, false, "GameSir G7 Pro 8K", 0xF2),
    (CABLE, true, "GameSir G7 Pro 8K", 0xF2),
    (RECEIVER, false, "GameSir G7 Pro 8K", 0xF2),
    (0x100B, false, "GameSir Cyclone 2", 0x03),
    (CYCLONE_CHARGING, true, "GameSir Cyclone 2", 0x03),
    (0x10B7, true, "GameSir G7 Pro", 0x0B),
    (0x10B9, false, "GameSir G7 Pro", 0x0B),
    (0x10C7, true, "GameSir G7 Pro", 0x0B),
    (0x10C8, false, "GameSir G7 Pro", 0x0B),
    (0x10C9, true, "GameSir G7 Pro", 0x0B),
    (0x10CA, false, "GameSir G7 Pro", 0x0B),
    (0x10CB, true, "GameSir G7 Pro", 0x0B),
    (0x10CC, false, "GameSir G7 Pro", 0x0B),
    (0x10CD, true, "GameSir G7 Pro", 0x0B),
    (0x10CE, false, "GameSir G7 Pro", 0x0B),
    (0x10FD, true, "GameSir G7 Pro", 0x0B),
    (0x10FE, false, "GameSir G7 Pro", 0x0B),
    (G7_UNCONFIRMED, false, "GameSir G7 Pro", 0x0B),
];

pub fn supports(vid: u16, pid: u16) -> bool {
    vid == VID && (STATUS_PADS.contains(&pid) || PADS.iter().any(|p| p.0 == pid) || matches!(pid, 0x10ED | 0x10EF | 0x10E8 | 0x10E9))
}

fn is_cyclone_product(product: &str) -> bool {
    product.to_ascii_lowercase().contains("cyclone")
}

fn battery(report: &[u8]) -> Option<(i32, bool)> {
    if report.len() != 64 || report[0] != 0x12 || report[36] > 100 {
        return None;
    }
    // An unpaired receiver can stream the report ID followed entirely by zeros.
    if report[1..].iter().all(|&b| b == 0) {
        return None;
    }
    Some((i32::from(report[36]), report[35] & 1 != 0))
}

fn query(c: &HidColl, command: u8) -> Option<(i32, bool)> {
    let device = HidDev::open(c)?;
    device.flush();
    if !device.write(&[0x0F, command]) {
        return None;
    }
    let end = Deadline::in_ms(600);
    while !end.passed() {
        let report = device.read(end.left_ms().max(1))?;
        if let Some(level) = battery(&report) {
            return Some(level);
        }
    }
    None
}

/// (level or -1, charging) from a 1098 status reply (report id 0 already stripped).
fn status_reply(r: &[u8]) -> Option<(i32, bool)> {
    if r.len() < 19 || r[0] != 0x01 || r[2..7].iter().all(|&b| b == 0) {
        return None;
    }
    match r[18] {
        0xFF => Some((-1, true)),
        level @ 1..=100 => Some((i32::from(level), false)),
        _ => None,
    }
}

fn bit7_reply(r: &[u8]) -> Option<(i32, bool)> {
    let level = *r.get(18)?;
    let masked = [&r[..18], &[level & 0x7F]].concat();
    status_reply(&masked).map(|(percent, _)| (percent, level & 0x80 != 0))
}

fn poll_status_pad(ctx: &mut PollContext, pid: u16) {
    if ctx.is_claimed(VID, pid) {
        return;
    }
    let colls = ctx.find(VID, pid, |c| c.page() == 0xFF7A && c.usage() == 0x0001 && c.in_len() == 65 && c.out_len() == 65);
    let Some(d) = colls.first().and_then(HidDev::open) else { return };
    // No answer: the pad is left to XInput.
    let Some((percent, charging)) = d.ask(&[0x00, 0x01, 0x01], 600, if BIT7_PADS.contains(&pid) { bit7_reply } else { status_reply }) else { return };
    let status = DeviceStatus {
        key: format!("gamesir:{pid:04X}"),
        name: "GameSir controller".into(),
        kind: DeviceKind::Gamepad,
        via: "2.4 GHz receiver".into(),
        hw: Some((VID, pid)),
        percent,
        charging,
        ..Default::default()
    };
    ctx.add(status, VID, pid);
}

pub fn poll(ctx: &mut PollContext) {
    for &pid in &STATUS_PADS {
        poll_status_pad(ctx, pid);
    }
    for (pid, cable, name, command) in PADS {
        if ctx.is_claimed(VID, pid) {
            continue;
        }
        let mut colls = ctx.find(VID, pid, |c| c.page() == 0xFFF0 && c.usage() == 0x0040 && c.in_len() >= 64 && c.out_len() >= 64);
        if pid == CYCLONE_CHARGING {
            colls.retain(|c| is_cyclone_product(&hid::product_string(c)));
        }
        if colls.is_empty() {
            continue;
        }
        let mut status = DeviceStatus {
            key: format!("gamesir:{pid:04X}"),
            name: name.into(),
            kind: DeviceKind::Gamepad,
            via: if cable { "USB cable" } else { "2.4 GHz receiver" }.into(),
            hw: Some((VID, pid)),
            ..Default::default()
        };
        if let Some((percent, charging)) = colls.iter().find_map(|c| query(c, command)) {
            status.percent = percent;
            status.charging = charging;
        } else if pid == G7_UNCONFIRMED {
            continue;
        } else {
            status.connected = false;
        }
        ctx.add(status, VID, pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_usb_id_requires_a_cyclone_product_name() {
        assert!(is_cyclone_product("GameSir Cyclone 2"));
        assert!(is_cyclone_product("GAMESIR CYCLONE 2"));
        assert!(!is_cyclone_product("GameSir G7 Pro 8K"));
        assert!(!is_cyclone_product("Gamepad"));
        assert!(!is_cyclone_product(""));
    }

    #[test]
    fn reads_charge_from_a_populated_status_report() {
        // Captured from the 10C6 receiver on battery power.
        let mut report = [
            0x12, 0x80, 0x80, 0x80, 0x80, 0x0f, 0x00, 0x00, 0x00, 0x00, 0x6f, 0x4a, 0x00, 0x03, 0x00, 0x06, 0x00, 0x06, 0x00, 0x41, 0x00, 0xb6, 0x20, 0xc4,
            0xfe, 0x00, 0x5a, 0x36, 0x66, 0x6a, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x4d, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            0xff, 0xff, 0xff, 0xff, 0xff, 0x00, 0x84, 0x83, 0x81, 0x7f, 0x0f, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        assert_eq!(battery(&report), Some((77, false)));
        report[35] = 1;
        for percent in [0, 79, 100] {
            report[36] = percent;
            assert_eq!(battery(&report), Some((i32::from(percent), true)));
        }
    }

    #[test]
    fn status_pad_replies() {
        // Issue #826, at 22 % (report id stripped).
        let mut r = [0u8; 64];
        r[..11].copy_from_slice(&[0x01, 0xC1, 0x77, 0xAB, 0x55, 0x03, 0x01, 0, 0, 0, 0x28]);
        r[16..19].copy_from_slice(&[0x04, 0x02, 0x16]);
        assert_eq!(status_reply(&r), Some((22, false)));
        r[18] = 0xFF;
        assert_eq!(status_reply(&r), Some((-1, true)));
        r[18] = 0;
        assert_eq!(status_reply(&r), None);
        let mut echo = [0u8; 64];
        echo[..2].copy_from_slice(&[0x01, 0x01]);
        assert_eq!(status_reply(&echo), None);
        r[18] = 0x80 | 55;
        assert_eq!(bit7_reply(&r), Some((55, true)));
        r[0] = 0xF4; // the streamed status frame
        assert_eq!(status_reply(&r), None);
    }

    #[test]
    fn rejects_empty_receiver_and_invalid_reports() {
        let mut report = [0; 64];
        report[0] = 0x12;
        assert_eq!(battery(&report), None);
        report[36] = 101;
        assert_eq!(battery(&report), None);
        report[36] = 78;
        assert_eq!(battery(&report[..36]), None);
        report[0] = 0x10;
        assert_eq!(battery(&report), None);
    }
}
