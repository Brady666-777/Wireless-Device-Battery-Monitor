//! WEIKAV / LEKU NUT108 with nut108-signalrgb firmware 69.1.0 or later, over its 2.4 GHz receiver.
//! The 342D:E554 receiver exposes the keyboard's raw HID channel on interface 2. The stock
//! firmware does not implement the read-only 2E status request. See lie-jiu/nut108-driver,
//! docs/baseline/m8-firmware-ext.md, for the reply layout and hardware traces.

use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::HidDev;

const VID: u16 = 0x342D;
const PID: u16 = 0xE554;
const REPORT_LEN: u16 = 33;
const STATUS: u8 = 0x2E;

fn parse_status(report: &[u8]) -> Option<(i32, bool)> {
    let &[STATUS, 0, level, 6, 2, 2, flags, ..] = report else { return None };
    // Mode 6 = 2.4 GHz, transport 2 = wireless, module state 2 = connected.
    // On the USB cable the firmware can return a default 100 rather than a measurement.
    (level <= 100).then_some((i32::from(level), flags & 1 != 0))
}

pub fn poll(ctx: &mut PollContext) {
    if ctx.is_claimed(VID, PID) {
        return;
    }
    let receivers = ctx.find(VID, PID, |c| {
        c.iface == 2 && c.page() == 0xFF60 && c.usage() == 0x0061 && c.in_len() == REPORT_LEN && c.out_len() == REPORT_LEN
    });
    let mut request = [0; REPORT_LEN as usize];
    request[1] = STATUS;
    let Some((percent, charging)) = receivers.iter().find_map(|c| HidDev::open(c)?.ask(&request, 500, parse_status)) else { return };
    ctx.add(
        DeviceStatus {
            key: "weikav_nut108:342d:e554".into(),
            name: "WEIKAV NUT108".into(),
            kind: DeviceKind::Keyboard,
            via: "2.4 GHz receiver".into(),
            hw: Some((VID, PID)),
            percent,
            charging,
            ..Default::default()
        },
        VID,
        PID,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_wireless_status_without_treating_full_as_charging() {
        assert_eq!(parse_status(&[0x2E, 0, 100, 6, 2, 2, 2]), Some((100, false)));
        assert_eq!(parse_status(&[0x2E, 0, 72, 6, 2, 2, 1]), Some((72, true)));
        assert_eq!(parse_status(&[0x2E, 0, 0, 6, 2, 2, 0]), Some((0, false)));
    }

    #[test]
    fn ignores_stock_usb_disconnected_and_invalid_replies() {
        assert_eq!(parse_status(&[0xFF, 0, 0, 0, 0, 0, 0]), None);
        assert_eq!(parse_status(&[0x2E, 0, 100, 0, 1, 3, 0]), None);
        assert_eq!(parse_status(&[0x2E, 0, 100, 6, 2, 3, 0]), None);
        assert_eq!(parse_status(&[0x2E, 0, 101, 6, 2, 2, 0]), None);
        assert_eq!(parse_status(&[0x2E, 0, 72]), None);
    }
}
