//! Headsets answering the `55 65 01` battery read: the VGN OMNISOUND (ZHOUTING) dongle 372E:10BB
//! and the AULA A7Pro receiver 38A6:0001. As the original C++ BatteryHub reads them (GPL-3.0,
//! src/drivers/vgn.cpp, from VGN's V HUB, and aula_headset.cpp, from AULA Audio Center; both
//! checked there on hardware). Report 55:
//!
//!   request  55 65 01 00 ...
//!   reply    55 65 LL SS ...     LL = level %; A7Pro: SS = 00 on external power, 02 on battery
//!
//! The VGN collection has no interrupt OUT pipe, so its request goes as a HID output report. Not
//! confirmed on hardware here.
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::{self, HidDev};
use crate::util::hex4;

const VGN: (u16, u16) = (0x372E, 0x10BB);
/// AULA also uses these ids for the A700: only a receiver naming itself the A7Pro is asked.
const AULA: (u16, u16) = (0x38A6, 0x0001);
const AULA_PRODUCT: &str = "AULA-A7Pro";
const REQUEST: [u8; 3] = [0x55, 0x65, 0x01];

/// (vid, pid, usage page, usage, name) of dongles with a 64-byte report 55 whose reply's fourth byte is
/// 02 on battery, 03 charging, 04 full and 1A with the headset away. The FIFINE HT6 is verified by
/// HeadsetControl (GPL-3.0, lib/devices); the others have the same collection and are listed only once
/// they answer (myfinder-device-battery, AGPL, facts only). The DaiLing's reports are unnumbered (#1355).
const STATED: [(u16, u16, u16, u16, &str); 5] = [
    (0x3142, 0x00C3, 0xFF90, 0x0001, "FIFINE AmpliGame HT6"),
    (0x0D8C, 0x033B, 0xFF90, 0x0001, "Lunacy Louder"),
    (0x0D8C, 0x0334, 0xFF02, 0x0002, "iKF-V11 Max"),
    (0x0D8C, 0x035A, 0xFF02, 0x0002, "picun G2 Pro"),
    (0x3654, 0x4255, 0xFF02, 0x0002, "DaiLing G3 / G4"),
];

/// `(level, charging, full)`; None for the request read back and for a headset that is away.
pub fn stated_parse(r: &[u8]) -> Option<(i32, bool, bool)> {
    match *r {
        [0x55, 0x65, _, 0x04, ..] => Some((100, true, true)),
        [0x55, 0x65, level @ 1..=100, state @ (0x02 | 0x03), ..] => Some((i32::from(level), state == 0x03, false)),
        _ => None,
    }
}

/// The VGN reply, with or without its report id.
pub fn vgn_parse(r: &[u8]) -> Option<i32> {
    let level = match r {
        [0x55, 0x65, level, ..] => *level,
        [0x65, level, ..] => *level,
        _ => return None,
    };
    // Our own request read back has 01 where the level is.
    (level <= 100 && !r.starts_with(&REQUEST)).then_some(i32::from(level))
}

/// `(level, on external power)` from the A7Pro's reply.
pub fn aula_parse(r: &[u8]) -> Option<(i32, bool)> {
    (r.len() >= 4 && r[..2] == REQUEST[..2] && r[2] <= 100 && matches!(r[3], 0x00 | 0x02)).then(|| (i32::from(r[2]), r[3] == 0x00))
}

fn add(ctx: &mut PollContext, (vid, pid): (u16, u16), key: &str, name: &str, percent: i32, charging: bool, full: bool) {
    let s = DeviceStatus {
        key: key.into(),
        name: name.into(),
        kind: DeviceKind::Headset,
        via: "2.4 GHz receiver".into(),
        hw: Some((vid, pid)),
        grace_sec: 600,
        percent,
        charging,
        full,
        ..Default::default()
    };
    ctx.add(s, vid, pid);
}

pub fn poll(ctx: &mut PollContext) {
    if !ctx.is_claimed(VGN.0, VGN.1) {
        let colls = ctx.find(VGN.0, VGN.1, |c| c.page() == 0x000C && c.usage() == 0x0001 && c.out_len() >= 63 && c.in_len() >= 3);
        let level = colls.iter().find_map(|c| HidDev::open(c)?.set_output_and_read(&REQUEST, 500).and_then(|r| vgn_parse(&r)));
        if let Some(percent) = level {
            add(ctx, VGN, "vgn:zhou", "VGN OMNISOUND", percent, false, false);
        }
    }
    if !ctx.is_claimed(AULA.0, AULA.1) {
        let colls = ctx.find(AULA.0, AULA.1, |c| c.iface == 0 && c.page() == 0xFF90 && c.usage() == 0x0001 && c.in_len() == 64 && c.out_len() == 64);
        let found = colls.iter().filter(|c| hid::product_string(c) == AULA_PRODUCT).find_map(|c| HidDev::open(c)?.ask(&REQUEST, 750, aula_parse));
        if let Some((percent, power)) = found {
            add(ctx, AULA, "aula:a7pro", "AULA A7Pro", percent, power && percent < 100, power && percent == 100);
        }
    }
    for (vid, pid, page, usage, name) in STATED {
        if ctx.is_claimed(vid, pid) {
            continue;
        }
        let colls = ctx.find(vid, pid, |c| c.page() == page && c.usage() == usage && matches!(c.in_len(), 64 | 65) && matches!(c.out_len(), 64 | 65));
        let found = colls.iter().find_map(|c| {
            let d = HidDev::open(c)?;
            let numbered = d.supports_io_report(REQUEST[0]);
            let request = if numbered { [REQUEST[0], REQUEST[1], REQUEST[2], 0] } else { [0, REQUEST[0], REQUEST[1], REQUEST[2]] };
            d.ask(&request, 1000, stated_parse).or_else(|| d.ask(&request, 1000, stated_parse))
        });
        if let Some((percent, charging, full)) = found {
            add(ctx, (vid, pid), &format!("55:{}:{}", hex4(vid), hex4(pid)), name, percent, charging, full);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies() {
        assert_eq!(vgn_parse(&[0x55, 0x65, 76]), Some(76));
        assert_eq!(vgn_parse(&[0x65, 76]), Some(76));
        assert_eq!(vgn_parse(&[0x55, 0x65, 0x01, 0]), None); // the request
        assert_eq!(vgn_parse(&[0x55, 0x66, 76]), None);
        assert_eq!(aula_parse(&[0x55, 0x65, 80, 0x02]), Some((80, false)));
        assert_eq!(aula_parse(&[0x55, 0x65, 100, 0x00]), Some((100, true)));
        assert_eq!(aula_parse(&[0x55, 0x65, 80, 0x07]), None);
        assert_eq!(stated_parse(&[0x55, 0x65, 80, 0x02]), Some((80, false, false)));
        assert_eq!(stated_parse(&[0x55, 0x65, 80, 0x03]), Some((80, true, false)));
        assert_eq!(stated_parse(&[0x55, 0x65, 0x01, 0x00]), None); // the request
        assert_eq!(stated_parse(&[0x55, 0x65, 80, 0x1A]), None); // away
    }
}
