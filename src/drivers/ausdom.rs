//! AUSDOM wireless mice on the JUXING / Hechi HID protocol (VID 363C), as used by ausdomhub.com
//! (G02, G02 Max, G03 SE/AIR/MAX/GT/Pro/Ultra, G04 AIR/Pro/Ultra, M05 Pro, M06 Pro).
//!
//! Hardware-verified on an AUSDOM G04 Pro 8K Dongle (363C:FF9B, vendor collection FFA0:0002,
//! 64-byte input / 256-byte output reports):
//!
//!   request  0B 14 00 ...                  14 = sleep / online state
//!   reply    0A|0B 14 LEN 00 AA ...        00 = ok; AA = 0 asleep, non-zero awake
//!
//!   request  0B 13 00 ...                  13 = device identity and battery
//!   reply    0A|0B 13 LEN 00 <payload>     00 = ok; [17] charging (1), [18] level %,
//!                                          [20] 1 = wireless connected
//!
//! Only these read-only queries are sent.
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::{self, HidColl, HidDev};

const VID: u16 = 0x363C;
const REPORT_OUT: u8 = 0x0B;
const CMD_INFO: u8 = 0x13;
const CMD_SLEEP: u8 = 0x14;
const REPLY_MS: u64 = 500;

struct Model {
    pid: u16,
    name: &'static str,
    /// Receiver and cable of one mouse share the group so both merge into one entry while charging.
    group: &'static str,
    cable: bool,
}

const fn m(pid: u16, name: &'static str, group: &'static str, cable: bool) -> Model {
    Model { pid, name, group, cable }
}

/// All JUXING-protocol AUSDOM mice listed by ausdomhub.com (receivers first so presence anchors on
/// the receiver when both dongle and USB cable are plugged in).
const MODELS: [Model; 23] = [
    m(0xEA01, "AUSDOM M06 Pro", "m06-pro", false),
    m(0xEA00, "AUSDOM M06 Pro", "m06-pro", true),
    m(0xEA03, "AUSDOM M05 Pro", "m05-pro", false),
    m(0xFD02, "AUSDOM G03 SE", "g03-se", false),
    m(0xFD01, "AUSDOM G03 SE", "g03-se", true),
    m(0xFD06, "AUSDOM G03 MAX", "g03-max", false),
    m(0xFD05, "AUSDOM G03 MAX", "g03-max", true),
    m(0xFD08, "AUSDOM G02", "g02", false),
    m(0xFD07, "AUSDOM G02", "g02", true),
    m(0xFD0A, "AUSDOM G02 Max", "g02-max", false),
    m(0xFD09, "AUSDOM G02 Max", "g02-max", true),
    m(0xFF93, "AUSDOM G04 AIR", "g04-air", false),
    m(0xFF92, "AUSDOM G04 AIR", "g04-air", true),
    m(0xFF95, "AUSDOM G03 AIR", "g03-air", false),
    m(0xFF94, "AUSDOM G03 AIR", "g03-air", true),
    m(0xFF99, "AUSDOM G03 Pro", "g03-pro", false),
    m(0xFF98, "AUSDOM G03 Pro", "g03-pro", true),
    m(0xFF9B, "AUSDOM G04 Pro", "g04-pro", false),
    m(0xFF9A, "AUSDOM G04 Pro", "g04-pro", true),
    m(0xFF9D, "AUSDOM G04 Ultra", "g04-ultra", false),
    m(0xFF9C, "AUSDOM G04 Ultra", "g04-ultra", true),
    m(0xFF9F, "AUSDOM G03 Ultra", "g03-ultra", false),
    m(0xFF9E, "AUSDOM G03 Ultra", "g03-ultra", true),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reading {
    Power {
        percent: i32,
        charging: bool,
        full: bool,
        asleep: bool,
    },
    /// The receiver answered, but no mouse is linked or no valid level is available.
    Away,
}

fn matches_collection(c: &HidColl) -> bool {
    c.page() == 0xFFA0 && c.usage() == 0x0002 && c.in_len() >= 21 && c.out_len() >= 3
}

/// Reply to cmd 0x14 (sleep state): Some(true) when awake, Some(false) when asleep.
fn parse_awake(r: &[u8]) -> Option<bool> {
    (r.len() >= 5 && matches!(r[0], 0x0A | 0x0B) && r[1] == CMD_SLEEP && r[2] >= 1 && r[3] == 0).then(|| r[4] != 0)
}

/// Reply to cmd 0x13 (device info + battery), report id first.
fn parse_info(r: &[u8], cable: bool, sleep_reported: bool) -> Option<Reading> {
    if r.len() < 21 || !matches!(r[0], 0x0A | 0x0B) || r[1] != CMD_INFO || r[2] < 18 || r[3] != 0 {
        return None;
    }
    let level = r[18];
    if !(1..=100).contains(&level) {
        return Some(Reading::Away);
    }
    let wireless_connected = r[20] == 1;
    // On a receiver, deep sleep clears wireless_connected (r[20] == 0) while keeping the mouse's
    // last known battery percentage in r[18]. Keep reporting that level as asleep so startup shows it.
    let asleep = !cable && (sleep_reported || !wireless_connected);
    // Matches ausdomhub.com: charging is cleared while wireless or once the battery reaches 100%.
    let charging = cable && level < 100 && r[17] == 1;
    let full = cable && level >= 100;
    Some(Reading::Power { percent: i32::from(level), charging, full, asleep })
}

fn read(c: &HidColl, cable: bool) -> Option<Reading> {
    let Some(d) = HidDev::open(c) else {
        crate::util::debug_log(|| format!("ausdom: open failed for {:04X}:{:04X}", c.vid, c.pid));
        return None;
    };
    let awake = if cable {
        None
    } else {
        d.ask(&[REPORT_OUT, CMD_SLEEP, 0x00], REPLY_MS, |r| {
            crate::util::debug_log(|| format!("ausdom: sleep rx {:02X?}", &r[..r.len().min(12)]));
            parse_awake(r)
        })
    };
    let asleep = awake == Some(false);
    let info = d.ask(&[REPORT_OUT, CMD_INFO, 0x00], REPLY_MS, |r| {
        crate::util::debug_log(|| format!("ausdom: info rx {:02X?}", &r[..r.len().min(24)]));
        parse_info(r, cable, asleep)
    });
    crate::util::debug_log(|| format!("ausdom: {:04X}:{:04X} awake={awake:?} info={info:?}", c.vid, c.pid));
    info
}

fn key(model: &Model) -> String {
    format!("ausdom:{}", model.group)
}

fn display_name(model: &Model, product_string: &str) -> String {
    // 0xFD05 / 0xFD06 are shared by the G03 MAX and G03 GT.
    if model.group == "g03-max" && product_string.to_ascii_uppercase().contains("G03 GT") {
        return "AUSDOM G03 GT".into();
    }
    model.name.into()
}

fn presence_anchor(ctx: &PollContext, model: &Model) -> (u16, u16) {
    if model.cable
        && let Some(rx) = MODELS.iter().find(|m| !m.cable && m.group == model.group)
        && ctx.colls.iter().any(|c| c.vid == VID && c.pid == rx.pid)
    {
        return (VID, rx.pid);
    }
    (VID, model.pid)
}

fn add_or_merge(ctx: &mut PollContext, mut s: DeviceStatus, model: &Model) {
    if let Some(existing) = ctx.out.iter_mut().find(|o| o.key == s.key) {
        if model.cable {
            existing.percent = s.percent;
            s.stamp_measurement();
            existing.measured_at = s.measured_at;
            existing.charging = s.charging;
            existing.full = s.full;
            existing.asleep = false;
            existing.via = std::mem::take(&mut s.via);
        } else {
            existing.charging |= s.charging;
            existing.full |= s.full;
        }
        ctx.claim(VID, model.pid);
    } else {
        ctx.add(s, VID, model.pid);
    }
}

pub fn poll(ctx: &mut PollContext) {
    for model in &MODELS {
        if ctx.is_claimed(VID, model.pid) {
            continue;
        }
        let colls = ctx.find(VID, model.pid, matches_collection);
        if colls.is_empty() {
            continue;
        }
        let Some(reading) = colls.iter().find_map(|c| read(c, model.cable)) else {
            continue;
        };
        let Reading::Power { percent, charging, full, asleep } = reading else {
            // Unlinked behind a plugged-in receiver: claim so fallbacks stay off it and
            // BatteryHub keeps the last known level dimmed for grace_sec.
            ctx.claim(VID, model.pid);
            continue;
        };
        let product = crate::report::clean_name(&hid::product_string(&colls[0]));
        let status = DeviceStatus {
            key: key(model),
            name: display_name(model, &product),
            kind: DeviceKind::Mouse,
            via: if model.cable { "USB cable" } else { "2.4 GHz receiver" }.into(),
            percent,
            charging,
            full,
            asleep,
            hw: Some(presence_anchor(ctx, model)),
            grace_sec: 1800,
            ..Default::default()
        };
        add_or_merge(ctx, status, model);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g04_pro_captured_replies() {
        // Captured live from an AUSDOM G04 Pro 8K Dongle (363C:FF9B, FFA0:0002, in=64, out=256).
        let mut info = [0u8; 64];
        info[..22].copy_from_slice(&[
            0x0A, 0x13, 0x37, 0x00, 0x05, 0xFE, 0xFD, 0x00, 0xD9, 0x6F, 0x9D, 0x15, 0x01, 0x15, 0x01, 0x02, 0x01, 0x00, 0x36, 0x00, 0x01, 0x00,
        ]);
        assert_eq!(parse_info(&info, false, false), Some(Reading::Power { percent: 54, charging: false, full: false, asleep: false }));
        // Even while asleep, the dongle still reports the last known battery level on 0x13.
        assert_eq!(parse_info(&info, false, true), Some(Reading::Power { percent: 54, charging: false, full: false, asleep: true }));

        // Deep sleep on receiver: r[20] drops to 0, r[18] keeps the last known level.
        let mut deep_sleep = info;
        deep_sleep[20] = 0x00;
        assert_eq!(parse_info(&deep_sleep, false, true), Some(Reading::Power { percent: 54, charging: false, full: false, asleep: true }));
        // Unpaired / uninitialized dongle with 0% level -> Away.
        deep_sleep[18] = 0x00;
        assert_eq!(parse_info(&deep_sleep, false, true), Some(Reading::Away));

        let mut awake = [0u8; 64];
        awake[..6].copy_from_slice(&[0x0A, 0x14, 0x03, 0x00, 0x01, 0x00]);
        assert_eq!(parse_awake(&awake), Some(true));
        // Captured while the G04 Pro sat idle on the desk.
        awake[..6].copy_from_slice(&[0x0A, 0x14, 0x03, 0x00, 0x00, 0x01]);
        assert_eq!(parse_awake(&awake), Some(false));
    }

    #[test]
    fn wired_charging_full_and_error_replies() {
        let mut r = [0u8; 64];
        r[..4].copy_from_slice(&[0x0A, 0x13, 0x37, 0x00]);
        // Wired charging at 64%: r[17] = 1 (charging), r[18] = 64, r[20] = 0 (not wireless).
        (r[17], r[18], r[20]) = (1, 64, 0);
        assert_eq!(parse_info(&r, true, false), Some(Reading::Power { percent: 64, charging: true, full: false, asleep: false }));
        // Same frame on receiver means the mouse is not wirelessly linked -> asleep with cached level.
        assert_eq!(parse_info(&r, false, false), Some(Reading::Power { percent: 64, charging: false, full: false, asleep: true }));

        // Wired at 100%: marked full.
        (r[17], r[18], r[20]) = (1, 100, 0);
        assert_eq!(parse_info(&r, true, false), Some(Reading::Power { percent: 100, charging: false, full: true, asleep: false }));

        // Status error or echo (len 0) or wrong command are ignored.
        r[3] = 0x01;
        assert_eq!(parse_info(&r, true, false), None);
        r[3] = 0x00;
        r[2] = 0x00;
        assert_eq!(parse_info(&r, true, false), None);
        r[2] = 0x37;
        r[1] = 0x17;
        assert_eq!(parse_info(&r, true, false), None);
    }

    #[test]
    fn receiver_and_cable_merge_under_one_key() {
        let rx = MODELS.iter().find(|m| m.pid == 0xFF9B).unwrap();
        let cable = MODELS.iter().find(|m| m.pid == 0xFF9A).unwrap();
        assert_eq!(key(rx), "ausdom:g04-pro");
        assert_eq!(key(cable), key(rx));

        let mut ctx = PollContext::default();
        ctx.colls.push(HidColl { vid: VID, pid: rx.pid, ..Default::default() });
        ctx.colls.push(HidColl { vid: VID, pid: cable.pid, ..Default::default() });
        assert_eq!(presence_anchor(&ctx, cable), (VID, rx.pid));

        let rx_status = DeviceStatus {
            key: key(rx),
            name: rx.name.into(),
            percent: 54,
            asleep: true,
            via: "2.4 GHz receiver".into(),
            hw: Some((VID, rx.pid)),
            ..Default::default()
        };
        add_or_merge(&mut ctx, rx_status, rx);
        let cable_status = DeviceStatus {
            key: key(cable),
            name: cable.name.into(),
            percent: 55,
            charging: true,
            via: "USB cable".into(),
            hw: Some(presence_anchor(&ctx, cable)),
            ..Default::default()
        };
        add_or_merge(&mut ctx, cable_status, cable);

        assert_eq!(ctx.out.len(), 1);
        assert_eq!(ctx.out[0].percent, 55);
        assert!(ctx.out[0].charging);
        assert!(!ctx.out[0].asleep);
        assert!(ctx.out[0].measured_at.is_some());
        assert_eq!(ctx.out[0].via, "USB cable");
        assert_eq!(ctx.out[0].hw, Some((VID, rx.pid)));
        assert!(ctx.is_claimed(VID, rx.pid) && ctx.is_claimed(VID, cable.pid));
    }

    #[test]
    fn g03_max_and_gt_name_resolution() {
        let g03 = MODELS.iter().find(|m| m.pid == 0xFD06).unwrap();
        assert_eq!(display_name(g03, "G03 MAX Dongle"), "AUSDOM G03 MAX");
        assert_eq!(display_name(g03, "G03 GT Dongle"), "AUSDOM G03 GT");
    }
}
