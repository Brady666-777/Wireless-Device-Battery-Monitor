//! Press Play ICARUS V2 Nearlink mouse (7768:6434), as the original C++ BatteryHub reads it
//! (GPL-3.0, src/drivers/pressplay_icarus.cpp). FFB2:0001, 64-byte report 06, sent as a HID output
//! report:
//!
//!   request  06 05 00 ...
//!   reply    06 05 26 .. [13] level %
//!
//! AJAZZ's NearLink receivers have the same collections: the AJ179's 642E answers the same request
//! with 24 in byte 2 (90 %, #1347); 6425 and 6426 (#780) are not confirmed.
//!
//! The AJAZZ AJ159NL P of the same file is left out: it is only read after replaying the vendor app's
//! setup commands. Not confirmed on hardware here.
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::HidDev;

const VID: u16 = 0x7768;
const PRODUCTS: [(u16, &str, &str); 4] = [
    (0x6434, "pressplay:icarus-v2", "Press Play ICARUS V2"),
    (0x642E, "ajazz:nearlink-642e", "AJAZZ AJ179 NearLink"),
    (0x6425, "ajazz:nearlink-6425", "AJAZZ NearLink mouse"),
    (0x6426, "ajazz:nearlink-6426", "AJAZZ NearLink mouse"),
];
const REQUEST: [u8; 2] = [0x06, 0x05];

pub fn parse(r: &[u8]) -> Option<i32> {
    (r.len() > 13 && r[..2] == REQUEST && matches!(r[2], 0x24 | 0x26) && r[13] <= 100).then(|| i32::from(r[13]))
}

pub fn poll(ctx: &mut PollContext) {
    for (pid, key, name) in PRODUCTS {
        if ctx.is_claimed(VID, pid) {
            continue;
        }
        let colls = ctx.find(VID, pid, |c| c.page() == 0xFFB2 && c.usage() == 0x0001 && c.in_len() == 64 && c.out_len() == 64);
        let found = colls.iter().find_map(|c| HidDev::open(c)?.set_output_and_read(&REQUEST, 500).and_then(|r| parse(&r)));
        let Some(percent) = found else { continue };
        let s = DeviceStatus {
            key: key.into(),
            name: name.into(),
            kind: DeviceKind::Mouse,
            via: "2.4 GHz receiver".into(),
            hw: Some((VID, pid)),
            grace_sec: 1800,
            percent,
            ..Default::default()
        };
        ctx.add(s, VID, pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies() {
        let mut r = [0u8; 64];
        r[..3].copy_from_slice(&[0x06, 0x05, 0x26]);
        r[13] = 58;
        assert_eq!(parse(&r), Some(58));
        // An AJ179 NearLink at 90 % (#1347).
        r[..14].copy_from_slice(&[0x06, 0x05, 0x24, 0, 0, 0x01, 0, 0x2E, 0x6D, 0x0F, 0x10, 0x01, 0x01, 0x5A]);
        assert_eq!(parse(&r), Some(90));
        r[2] = 0;
        assert_eq!(parse(&r), None);
        assert_eq!(parse(&REQUEST), None);
    }
}
