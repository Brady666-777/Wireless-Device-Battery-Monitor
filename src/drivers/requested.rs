//! Devices people asked for whose battery read is one short exchange of their own.
//!
//! Every read here comes from an owner's capture or from a project that documents the protocol; the
//! source stands above each reader. Implemented from those facts. Only the vendor's own battery read
//! is sent, a device is listed only once it gives a valid level, and none was tried on hardware by
//! BatteryHub.
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::drivers::{audeze, aula_mouse, darmoshark_m3pro, evision, mojhon, semico};
use crate::hid::{self, HidColl, HidDev};
use crate::util::{hex4, sleep_ms};

/// (level, charging)
type Level = (i32, bool);

struct Model {
    id: (u16, u16),
    name: &'static str,
    kind: DeviceKind,
    via: &'static str,
    channel: fn(&HidColl) -> bool,
    read: fn(&HidColl) -> Option<Level>,
}

const RECEIVER: &str = "2.4 GHz receiver";
const CABLE: &str = "USB cable";

const fn model(id: (u16, u16), name: &'static str, kind: DeviceKind, via: &'static str, channel: fn(&HidColl) -> bool, read: fn(&HidColl) -> Option<Level>) -> Model {
    Model { id, name, kind, via, channel, read }
}

/// The cable of a device stands before its receiver: they share a key by name, and the first answer stands.
const MODELS: [Model; 29] = [
    // AULA's start / battery / end transaction on the same collection (the earlier C++ BatteryHub, aula_mouse_protocol.h).
    model((0x388D, 0x0025), "Lofree HYZEN67", DeviceKind::Keyboard, RECEIVER, |c| shape(c, 0xFF1C, 0x0092, 64, 64), aula_mouse::level),
    model((0x046A, 0x01E8), "CHERRY PIXIU98", DeviceKind::Keyboard, RECEIVER, |c| shape(c, 0xFF1C, 0x0092, 64, 64), pixiu98),
    model((0x12D1, 0x10DD), "HUAWEI Mouse CD28", DeviceKind::Mouse, RECEIVER, huawei_channel, huawei),
    model((0x12D1, 0x10DB), "HUAWEI Mouse CD28S", DeviceKind::Mouse, RECEIVER, huawei_channel, huawei),
    model((0x2717, 0x50FC), "Xiaomi Mi Mouse 4 Pro", DeviceKind::Mouse, RECEIVER, |c| shape(c, 0xFF03, 0x0000, 33, 33), xiaomi),
    model((0x19F5, 0x8F17), "EVO75s", DeviceKind::Keyboard, RECEIVER, |c| shape(c, 0x0001, 0x0000, 65, 65), evo75s),
    model((0x391D, 0x1A2E), "VGN Dragonfly F1 V2 SE+", DeviceKind::Mouse, RECEIVER, |c| shape(c, 0xFF04, 0x0001, 21, 21), mouse_uni),
    model((0x372E, 0x10F8), "IPI WU", DeviceKind::Mouse, CABLE, |c| shape(c, 0xFF04, 0x0001, 64, 64), mouse_uni),
    model((0x372E, 0x10F9), "IPI WU", DeviceKind::Mouse, RECEIVER, |c| shape(c, 0xFF04, 0x0001, 64, 64), mouse_uni),
    model((0x258A, 0x0138), "Wireless gaming mouse", DeviceKind::Mouse, RECEIVER, |c| c.page() == 0xFF02 && c.usage() == 0x0002 && c.feat_len() == 520, feature09),
    model((0x258A, 0x0193), "Royal Kludge S85", DeviceKind::Keyboard, CABLE, |c| c.page() >= 0xFF00 && c.feat_len() == 520, bytech916),
    model((0x258A, 0x0218), "Royal Kludge F99", DeviceKind::Keyboard, CABLE, |c| c.page() >= 0xFF00 && c.feat_len() == 520, bytech916),
    model((0x258A, 0x010C), "Gaming keyboard", DeviceKind::Keyboard, RECEIVER, |c| c.page() >= 0xFF00 && c.feat_len() == 520, bytech916),
    model((0x25A7, 0x2420), "Wireless keyboard", DeviceKind::Keyboard, RECEIVER, |c| c.iface == 0 && c.page() == 0x0001 && c.usage() == 0x0006 && c.feat_len() == 65, akko_yzw),
    model((0x413D, 0x2131), "ATK Battle Axe", DeviceKind::Gamepad, RECEIVER, |c| shape(c, 0xFF10, 0x0001, 64, 64), battle_axe),
    model((0x413D, 0x2204), "ZD Ultimate Legend", DeviceKind::Gamepad, RECEIVER, |c| shape(c, 0xFF7A, 0x0001, 65, 65), |c| HidDev::open(c)?.ask(&mojhon::REQUEST, 800, mojhon::parse)),
    model((0x379A, 0x0921), "Icefall PRO G375", DeviceKind::Keyboard, RECEIVER, |c| shape(c, 0xFF87, 0x0020, 64, 64), icefall),
    model((0x6993, 0xB204), "Yealink headset", DeviceKind::Headset, "Yealink BT51 dongle", |c| shape(c, 0xFF00, 0x0000, 64, 64), yealink),
    model((0x1D57, 0xA001), "EWEADN G2", DeviceKind::Mouse, RECEIVER, |c| c.page() == 0xFF01 && c.usage() == 0x0001 && c.in_len() == 5, eweadn_g2),
    model((0x0BDA, 0xFFE0), "Darmoshark / Motospeed mouse", DeviceKind::Mouse, RECEIVER, |c| shape(c, 0xFFC1, 0x0001, 64, 64), realtek_8k),
    model((0x088D, 0x052F), "LINGBAO M1 Pro", DeviceKind::Mouse, RECEIVER, |c| c.page() == 0xFF00 && c.usage() == 0x0001 && c.feat_len() == 33, lingbao),
    model((0x10F5, 0x5004), "Turtle Beach Burst II Air", DeviceKind::Mouse, RECEIVER, |c| c.page() == 0xFF00 && c.usage() == 0x0001 && c.feat_len() == 64, burst_air),
    // The Airoha chip's own battery request (audeze.rs). battery-hub (MIT) reads the Stealth 500 with it, level confirmed there.
    model((0x10F5, 0x2280), "Turtle Beach Stealth 500", DeviceKind::Headset, RECEIVER, |c| shape(c, 0xFF13, 0x0001, 62, 62), |c| Some((audeze::read(c)?, false))),
    model((0x10F5, 0x225E), "Turtle Beach Atlas Air", DeviceKind::Headset, RECEIVER, |c| shape(c, 0xFF13, 0x0001, 62, 62), |c| Some((audeze::read(c)?, false))),
    // Semico's status query on the same collection, as the earlier C++ BatteryHub asks it.
    model((0x0DB0, 0xCBE2), "MSI VERSA 300 Wireless", DeviceKind::Mouse, RECEIVER, |c| shape(c, 0xFF02, 0x0002, 65, 65), |c| Some((HidDev::open(c)?.ask(&semico::request(), 600, semico::parse)??, false))),
    model((0x1915, 0x0801), "Darmoshark mouse", DeviceKind::Mouse, RECEIVER, |c| shape(c, 0xFF0A, 0x0001, 65, 65), darmoshark_v2),
    model((0x1915, 0x0805), "Darmoshark M3 Ultra", DeviceKind::Mouse, RECEIVER, |c| shape(c, 0xFF0A, 0x0001, 65, 65), darmoshark_v2),
    model((0x248A, 0xFFE2), "Machenike L8 Pro", DeviceKind::Mouse, RECEIVER, |c| c.page() == 0xFF01 && c.usage() == 0x0001 && c.feat_len() >= 21, telink),
    model((0x248A, 0xFF43), "ARDOR GAMING Fury Plus", DeviceKind::Mouse, RECEIVER, |c| c.page() == 0x008C && c.usage() == 0x0001 && c.feat_len() >= 21, telink),
];

fn shape(c: &HidColl, page: u16, usage: u16, input: u16, output: u16) -> bool {
    c.page() == page && c.usage() == usage && c.in_len() == input && c.out_len() == output
}

fn level(value: u8) -> Option<i32> {
    (1..=100).contains(&value).then_some(i32::from(value))
}

fn sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |a: u8, &b| a.wrapping_add(b))
}

/// Eastern "1A 06" read (Evision): byte 7 FE / FF = the device is away. myfinder-device-battery
/// (AGPL, facts only) for both the CHERRY PIXIU98 and HUAWEI's CD28 family.
fn power_1a(r: &[u8], report: u8) -> Option<Level> {
    if r.len() < 10 || r[0] != report || r[3] != 0x1A || matches!(r[7], 0xFE | 0xFF) || r[9] > 2 {
        return None;
    }
    Some((level(r[8])?, r[9] == 1))
}

fn pixiu98(c: &HidColl) -> Option<Level> {
    HidDev::open(c)?.ask(&evision::request(0x0020, true), 1000, |r| power_1a(r, 0x04))
}

fn huawei_channel(c: &HidColl) -> bool {
    (0xFFB0..=0xFFB4).contains(&c.page()) && c.usage() == 0x0001 && c.in_len() == 64 && c.out_len() == 64
}

fn huawei(c: &HidColl) -> Option<Level> {
    let d = HidDev::open(c)?;
    d.supports_io_report(0x05).then_some(())?;
    d.ask(&[0x05, 0x20, 0x00, 0x1A, 0x06], 600, |r| power_1a(r, 0x05))
}

/// `16` -> `16 02 01 LL`, captured by an owner against Xiaomi's web driver (76 %), as the earlier C++
/// BatteryHub reads it (GPL-3.0, src/drivers/xiaomi.cpp).
fn xiaomi_level(r: &[u8]) -> Option<Level> {
    (r.len() >= 4 && r[..3] == [0x16, 0x02, 0x01]).then_some((level(*r.get(3)?)?, false))
}

fn xiaomi(c: &HidColl) -> Option<Level> {
    HidDev::open(c)?.ask(&[0x00, 0x00, 0x16], 800, |r| xiaomi_level(r.strip_prefix(&[0]).unwrap_or(r)))
}

/// NuPhyIO's frames with the reply's key byte (r[2]) applied: `55 04` names the active profile, whose
/// table holds the battery at offset 20 (myfinder-device-battery, AGPL, facts only).
fn keyed(r: &[u8], command: u8) -> Option<u8> {
    (r.len() == 64 && r[..2] == [0xAA, command] && sum(&r[4..]) == r[3]).then(|| r[8] ^ r[2])
}

fn evo75s(c: &HidColl) -> Option<Level> {
    let d = HidDev::open(c)?;
    let profile = d.ask(&[0x00, 0x55, 0x04, 0x00, 0x10, 0x10], 400, |r| keyed(r, 0x04)).filter(|&p| p < 8)?;
    let [lo, hi] = (u16::from(profile) * 64 + 0x20).to_le_bytes();
    let v = d.ask(&[0x00, 0x55, 0x05, 0x00, sum(&[1, lo, hi]), 0x01, lo, hi], 400, |r| keyed(r, 0x05))?;
    Some((level(v & 0x7F)?, v & 0x80 != 0))
}

/// `08 02 00 00 00 F5`: byte 6 = 1 while the mouse is linked, byte 7 the level with bit 7 charging, the
/// first ten bytes sum to FF. VGN's and IPI's web drivers; 31 % matched IPI's on a WU
/// (myfinder-device-battery, AGPL, facts only).
fn uni_level(r: &[u8]) -> Option<Level> {
    let ok = r.len() >= 10 && r[..3] == [0x08, 0x02, 0x00] && r[3] & 0x10 == 0 && r[4] == 0x04 && r[6] == 1 && sum(&r[..10]) == 0xFF;
    ok.then_some((level(r[7] & 0x7F)?, r[7] & 0x80 != 0))
}

fn mouse_uni(c: &HidColl) -> Option<Level> {
    HidDev::open(c)?.ask(&[0x08, 0x02, 0x00, 0x00, 0x00, 0xF5], 800, uni_level)
}

/// Feature report 09, `09 0C 09 01 01 00 01 00` -> the same with the level after it. An owner's capture
/// of EWEADN's app on this id (100 %), and the same frame in myfinder-device-battery for the LEOBOG GM3,
/// RK M30 and AULA SC380 Pro. No charging flag is known.
const FEATURE09: [u8; 8] = [0x09, 0x0C, 0x09, 0x01, 0x01, 0x00, 0x01, 0x00];

fn feature09_level(r: &[u8]) -> Option<Level> {
    (r.len() > 8 && r[0] == 0x09 && r[2..8] == FEATURE09[2..]).then_some((level(r[8])?, false))
}

/// Sets a feature report and reads it back until `parse` accepts it.
fn feature_ask(d: &HidDev, request: &[u8], tries: u32, wait_ms: u64, parse: impl Fn(&[u8]) -> Option<Level>) -> Option<Level> {
    if !d.set_feature(request) {
        return None;
    }
    (0..tries).find_map(|_| {
        sleep_ms(wait_ms);
        d.get_feature(request[0]).and_then(|r| parse(&r))
    })
}

fn feature09(c: &HidColl) -> Option<Level> {
    feature_ask(&HidDev::open_feature_only(c)?, &FEATURE09, 5, 40, feature09_level)
}

/// Bytech's "916" keyboards on their cable: `87 00 00 01 00 02 00` -> the same, level, state (high
/// nibble 1 = charging). VGN HUB and Royal Kludge's own driver, measured by BrimDeck on a VGN V98 Pro V3.
fn bytech916_level(r: &[u8]) -> Option<Level> {
    (r.len() > 9 && r[1..8] == [0x87, 0x00, 0x00, 0x01, 0x00, 0x02, 0x00]).then_some((level(r[8])?, r[9] & 0xF0 != 0))
}

fn bytech916(c: &HidColl) -> Option<Level> {
    let report = if c.pid == 0x010C { 0x06 } else { 0x09 };
    feature_ask(&HidDev::open_feature_only(c)?, &[report, 0x87, 0x00, 0x00, 0x01, 0x00, 0x02], 3, 40, bytech916_level)
}

/// Royal Axe and Akko keyboards on the generic 25A7:2420 receiver, two firmware families: the status read
/// `83`, else Akko's web driver's `FD` (linked: AA 55) and `FB`. As the earlier C++ BatteryHub reads them
/// (GPL-3.0, src/drivers/akko_keyboard.cpp), here without the zero report id.
fn yzw_status(r: &[u8]) -> Option<Level> {
    (r.len() == 65 && r[4..7] == [1, 0, 1]).then_some((level(r[2])?, r[3] != 0))
}

fn yzw_battery(r: &[u8]) -> Option<Level> {
    (r.len() == 65 && r[1] == 1 && r[3] <= 1 && r[4] <= 1).then_some((level(r[2])?, false))
}

fn akko_yzw(c: &HidColl) -> Option<Level> {
    // A keyboard collection: only feature reports work on this handle, no key is ever read.
    let d = HidDev::open_feature_only(c)?;
    feature_ask(&d, &[0x00, 0x83, 0, 0, 0, 0, 0, 0, 0x7C], 4, 20, yzw_status).or_else(|| {
        feature_ask(&d, &[0x00, 0xFD], 4, 20, |r| (r[1..3] == [0xAA, 0x55]).then_some((0, false)))?;
        feature_ask(&d, &[0x00, 0xFB], 4, 20, yzw_battery)
    })
}

/// ATK HUB's read of the Battle Axe pad, captured with USBPcap (myfinder-device-battery, AGPL, facts
/// only): the high nibble of the reply's byte 8 is one of eight codes, four steps each for charging and on battery.
fn axe_level(r: &[u8]) -> Option<Level> {
    if r.len() < 20 || r[..2] != [0x81, 0xF9] || r[4] != 0x0F {
        return None;
    }
    let step = match r[13] >> 4 {
        0x2 => 1,
        0x6 => 2,
        0x0 => 3,
        0xC => 4,
        0x5 => 5,
        0x7 => 6,
        0x1 => 7,
        0xD => 8,
        _ => return None,
    };
    Some(([0, 33, 67, 100][(step - 1) % 4], step <= 4))
}

fn battle_axe(c: &HidColl) -> Option<Level> {
    let d = HidDev::open(c)?;
    let ask = |query: [u8; 11]| {
        let mut request = [0u8; 64];
        request[..5].copy_from_slice(&[0x80, 0xF9, 0x41, 0x00, 0x0B]);
        request[5..16].copy_from_slice(&query);
        d.ask(&request, 1200, axe_level)
    };
    ask([0x66, 0xBE, 0x40, 0x70, 0x9C, 0x35, 0x98, 0x73, 0x2E, 0xD8, 0x59]).or_else(|| ask([0x64, 0x3A, 0xF2, 0xB7, 0xA0, 0x98, 0x6B, 0x63, 0xBD, 0x97, 0xFA]))
}

/// I-CHIP's own SDK's readBattery (battery-hub, MIT): `1F`, two bytes; 55 = ok, level, charging. The
/// owner's report already held such an answer at 100 %.
fn icefall_level(r: &[u8]) -> Option<Level> {
    let percent = (r.len() > 9 && r[..2] == [0x06, 0x1F] && r[7] == 0x55).then(|| level(r[8]))??;
    Some((percent, r[9] != 0 && percent < 100))
}

fn icefall(c: &HidColl) -> Option<Level> {
    HidDev::open(c)?.ask(&[0x06, 0x1F, 0x00, 0x00, 0x02, 0x21], 800, icefall_level)
}

/// Yealink USB Connect's battery question to the BT51 dongle (battery-hub, MIT, from the app): message
/// 0231 on channel 2; the level comes as notification 000A on channel 7.
fn yealink_level(r: &[u8]) -> Option<Level> {
    let ok = r.len() >= 15 && r[0] == 0xC8 && r[1] >> 3 == 7 && r[1] & 0x05 == 1 && r[4..6] == [0x0A, 0x00] && r[8] == 0x02;
    ok.then_some((level(r[13])?, r[14] == 1))
}

fn yealink(c: &HidColl) -> Option<Level> {
    HidDev::open(c)?.ask(&[0xC8, 0x13, 0x10, 0x00, 0x31, 0x02, 0x01, 0, 0, 0, 0, 0, 0x02], 2000, yealink_level)
}

/// Pushed every ~2 s while the mouse is awake: `11 10 48 01 LL`, matched against EWEADN's app at 99 and
/// 100 % by its owner. Other devices share the id, so the constant byte 3 is checked too.
fn eweadn_level(r: &[u8]) -> Option<Level> {
    (r.len() == 5 && r[0] == 0x11 && r[3] == 0x01).then_some((level(r[4])?, false))
}

fn eweadn_g2(c: &HidColl) -> Option<Level> {
    HidDev::open_read_only(c)?.listen(2500, eweadn_level)
}

/// Darmoshark's and Motospeed's 8K Realtek receiver (Keychron Launcher's "8k" read, BrimDeck and
/// LGSTrayBattery-MotospeedX6): `05` or `06`, level in byte 20 with bit 7 charging. An owner's capture on
/// a Darmoshark M3 V2 has `B6 05 .. 50` at 80 %.
fn realtek_level(r: &[u8]) -> Option<Level> {
    let ok = r.len() > 20 && matches!(r[0], 0xB4 | 0xB6) && matches!(r[1], 0x05 | 0x06);
    ok.then_some((level(r[20] & 0x7F)?, r[20] & 0x80 != 0))
}

fn realtek_8k(c: &HidColl) -> Option<Level> {
    let d = HidDev::open(c)?;
    [[0xB3, 0x05], [0xB3, 0x06], [0xB5, 0x05]].iter().find_map(|request| d.ask(request, 500, realtek_level))
}

/// Feature report 0F, only read: "M536" and "LX" name the mouse, byte 18 is the level and byte 19 is 0
/// (1 on the cable, where 18 is a fixed 100). An owner's frames in myfinder-device-battery (65 %).
fn lingbao_level(r: &[u8]) -> Option<Level> {
    (r.len() >= 20 && r[0] == 0x0F && r[7..11] == *b"M536" && r[13..15] == *b"LX" && r[19] == 0).then_some((level(r[18])?, false))
}

fn lingbao(c: &HidColl) -> Option<Level> {
    lingbao_level(&HidDev::open_feature_only(c)?.get_feature(0x0F)?)
}

/// Turtle Beach Burst II Air, as burstcontrol (MIT) reads it, checked there on the mouse: feature report
/// 3 `03 SUM CMD LEN 00 01 payload`, the exchange wrapped in 80 (take the radio) and 81 (give it back).
fn burst_packet(command: u8, payload: &[u8]) -> [u8; 64] {
    let mut r = [0u8; 64];
    r[..6].copy_from_slice(&[0x03, 0x00, command, payload.len() as u8, 0x00, 0x01]);
    r[6..6 + payload.len()].copy_from_slice(payload);
    r[1] = sum(&r[2..]);
    r
}

/// The body of an answer to `command`; C0 02 = the mouse is not reached.
fn burst_body(r: &[u8], command: u8) -> Option<&[u8]> {
    if r.len() < 5 || r[..3] != [0x03, command, 0x00] {
        return None;
    }
    r.get(5..5 + usize::from(r[3])).filter(|body| *body != [0xC0, 0x02])
}

fn burst_level(body: &[u8]) -> Option<Level> {
    (body.len() >= 11 && body[0] == 0x81).then_some((level(body[6])?, body[8] != 0))
}

fn burst_air(c: &HidColl) -> Option<Level> {
    let d = HidDev::open_feature_only(c)?;
    let exchange = |command: u8, payload: &[u8]| {
        if !d.set_feature(&burst_packet(command, payload)) {
            return None;
        }
        sleep_ms(50);
        burst_body(&d.get_feature(0x03)?, command).map(<[u8]>::to_vec)
    };
    const HEADER: [u8; 10] = [0x40, 0, 0, 0, 0, 0, 0, 10, 0, 0];
    let mut block = [0u8; 58];
    block[0] = 0x81;
    exchange(0x80, &[])?;
    let found = exchange(0x82, &HEADER).filter(|b| b.starts_with(&HEADER[..9])).and_then(|_| burst_level(&exchange(0x82, &block)?));
    exchange(0x81, &[]);
    found
}

/// Darmoshark's newer Nordic receivers ("dms_v2"): the M3 PRO's request to the receiver itself; the reply
/// holds 15 19 at 6, the link at 4, the power state at 10 (1 charging) and the level at 11. Owners'
/// frames for the M5 V2 (72 %, OpenMouse) and the M3 Ultra (96 %).
fn darmoshark_v2_level(r: &[u8]) -> Option<Level> {
    let ok = r.len() >= 64 && r[0] == 0x01 && r[3] == 0x01 && r[4] == 1 && r[6..8] == [0x15, 0x19] && sum(&r[..64]) == 0xA1;
    ok.then_some((level(r[11])?, r[10] == 1))
}

fn darmoshark_v2(c: &HidColl) -> Option<Level> {
    HidDev::open(c)?.ask(&darmoshark_m3pro::request(0x01), 600, darmoshark_v2_level)
}

/// Telink receivers, feature 51 command 06, as Machenike's and Darmoshark's own drivers send it (see
/// machenike.rs): the vendor id at 4, byte 10 = 1 on the receiver with bit 3 while the mouse is linked.
fn telink_level(r: &[u8]) -> Option<Level> {
    let ok = r.len() >= 13 && r[..3] == [0x51, 0x06, 0x01] && r[4..6] == [0x8A, 0x24] && matches!(r[10] & 0x0F, 0 | 8 | 9) && r[12] <= 1;
    ok.then_some((level(r[11])?, r[12] == 1))
}

fn telink(c: &HidColl) -> Option<Level> {
    let d = HidDev::open_feature_only(c)?;
    let mut request = [0u8; 21];
    request[..2].copy_from_slice(&[0x51, 0x06]);
    // Report 51 is 21 bytes; the collection's largest feature report can be 1001.
    if !d.set_feature_exact(&request) && !d.set_feature(&request) {
        return None;
    }
    (0..5).find_map(|_| {
        sleep_ms(40);
        d.get_feature(0x51).and_then(|r| telink_level(&r))
    })
}

/// The id is shared by several models: the product string names the one plugged in.
fn shown_name(m: &Model, c: &HidColl) -> String {
    let product = hid::product_string(c);
    let product = product.trim();
    let generic = ["", "gaming ms", "2.4g wireless device", "gaming keyboard"].contains(&product.to_ascii_lowercase().as_str());
    if matches!(m.id, (0x258A, 0x0138 | 0x010C) | (0x25A7, 0x2420)) && !generic { product.into() } else { m.name.into() }
}

pub fn poll(ctx: &mut PollContext) {
    for m in &MODELS {
        let (vid, pid) = m.id;
        if ctx.is_claimed(vid, pid) {
            continue;
        }
        let colls = ctx.find(vid, pid, m.channel);
        let Some((c, (percent, charging))) = colls.iter().find_map(|c| (m.read)(c).map(|v| (c, v))) else { continue };
        let key = match m.id {
            (0x372E, _) => "requested:ipi-wu".into(),
            _ => format!("requested:{}:{}", hex4(vid), hex4(pid)),
        };
        if ctx.out.iter().any(|o| o.key == key) {
            ctx.claim(vid, pid);
            continue;
        }
        let s = DeviceStatus {
            key,
            name: shown_name(m, c),
            kind: m.kind,
            via: m.via.into(),
            hw: Some(m.id),
            grace_sec: 1800,
            percent,
            charging,
            levels: if m.id == (0x413D, 0x2131) { 4 } else { 0 },
            ..Default::default()
        };
        ctx.add(s, vid, pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(len: usize, start: &[u8]) -> Vec<u8> {
        let mut r = vec![0u8; len];
        r[..start.len()].copy_from_slice(start);
        r
    }

    #[test]
    fn owners_frames() {
        // Each as captured or documented by an owner, with the level their vendor's app showed.
        assert_eq!(eweadn_level(&[0x11, 0x10, 0x48, 0x01, 0x63]), Some((99, false)));
        let m3v2 = [0xB6, 5, 0, 0x22, 0x22, 2, 0x20, 3, 0x20, 3, 0x20, 3, 0x20, 3, 0x20, 3, 0x15, 5, 4, 0x0A, 0x50];
        assert_eq!(realtek_level(&m3v2), Some((80, false)));
        let lingbao = [0x0F, 0, 0x30, 2, 0xEC, 1, 0x10, 0x4D, 0x35, 0x33, 0x36, 1, 6, 0x4C, 0x58, 0x11, 0x11, 1, 0x41, 0, 0xFF];
        assert_eq!(lingbao_level(&lingbao), Some((65, false)));
        assert_eq!(xiaomi_level(&[0x16, 0x02, 0x01, 0x4C]), Some((76, false)));
        assert_eq!(uni_level(&[0x08, 0x02, 0, 0, 0x04, 0x01, 0x01, 0x1F, 0, 0xD0]), Some((31, false)));
        assert_eq!(feature09_level(&[0x09, 0x0C, 0x09, 0x01, 0x01, 0, 0x01, 0, 0x64]), Some((100, false)));
        assert_eq!(bytech916_level(&[0x09, 0x87, 0, 0, 1, 0, 2, 0, 0x64, 0x11]), Some((100, true)));
        assert_eq!(icefall_level(&[0x06, 0x1F, 0, 0, 0x0A, 0xE3, 0, 0x55, 0x64, 0x01]), Some((100, false)));
        let axe = [0x81, 0xF9, 0x41, 0, 0x0F, 0xC5, 3, 0xAF, 0x98, 0x37, 0x9A, 0x30, 0xD4, 0x17, 0x18, 0xA2, 0x5F, 0xF7, 0x10, 0x39];
        assert_eq!(axe_level(&axe), Some((67, false)));
        // The M3 Ultra at 96 %: only the documented fields, closed with the frame's checksum.
        let mut ultra = frame(64, &[1, 0, 0x9A, 1, 1, 6, 0x15, 0x19, 7, 8, 0, 0x60]);
        ultra[63] = 0xA1u8.wrapping_sub(sum(&ultra));
        assert_eq!(darmoshark_v2_level(&ultra), Some((96, false)));
        ultra[4] = 0; // asleep
        assert_eq!(darmoshark_v2_level(&ultra), None);
    }

    #[test]
    fn requests_read_back_are_not_levels() {
        assert_eq!(power_1a(&evision::request(0x0020, true), 0x04), None);
        assert_eq!(uni_level(&frame(21, &[0x08, 0x02, 0, 0, 0, 0xF5])), None);
        assert_eq!(feature09_level(&frame(520, &FEATURE09)), None);
        assert_eq!(bytech916_level(&frame(520, &[0x09, 0x87, 0, 0, 1, 0, 2])), None);
        assert_eq!(yzw_status(&frame(65, &[0, 0x83, 0, 0, 0, 0, 0, 0, 0x7C])), None);
        assert_eq!(yzw_battery(&frame(65, &[0, 0xFB])), None);
        assert_eq!(icefall_level(&frame(64, &[0x06, 0x1F, 0, 0, 2, 0x21])), None);
        assert_eq!(telink_level(&frame(21, &[0x51, 0x06])), None);
        assert_eq!(darmoshark_v2_level(&darmoshark_m3pro::request(0x01)[1..]), None);
    }

    #[test]
    fn the_other_replies() {
        assert_eq!(power_1a(&[0x05, 0x20, 0, 0x1A, 6, 0, 0, 0, 55, 1], 0x05), Some((55, true)));
        assert_eq!(power_1a(&[0x05, 0x20, 0, 0x1A, 6, 0, 0, 0xFE, 55, 1], 0x05), None);
        assert_eq!(yzw_status(&frame(65, &[0, 0, 88, 1, 1, 0, 1])), Some((88, true)));
        assert_eq!(yzw_battery(&frame(65, &[0, 1, 64, 0, 1])), Some((64, false)));
        let mut off = frame(21, &[0x51, 0x06, 1, 0, 0x8A, 0x24, 0xE1, 0xFF, 0, 0, 0x09, 70, 0]);
        assert_eq!(telink_level(&off), Some((70, false)));
        off[10] = 0x01; // the receiver repeats the last level without the mouse
        assert_eq!(telink_level(&off), None);
        assert_eq!(yealink_level(&[0xC8, 0x39, 0x20, 0, 0x0A, 0, 0, 0, 2, 0, 0, 0, 0, 80, 1]), Some((80, true)));
        let p = burst_packet(0x82, &[0x40]);
        assert_eq!((p[0], p[1], p[2], p[3], p[5], p[6]), (3, 0x82 + 1 + 1 + 0x40, 0x82, 1, 1, 0x40));
        assert_eq!(burst_body(&[3, 0x82, 0, 2, 0, 0xC0, 2], 0x82), None);
        assert_eq!(burst_level(&[0x81, 0, 0, 0, 0, 0, 51, 0, 1, 0, 0]), Some((51, true)));
        let mut evo = frame(64, &[0xAA, 0x05, 0x0F, 0, 1, 0x20, 0, 0, (0x80 | 42) ^ 0x0F]);
        evo[3] = sum(&evo[4..]);
        assert_eq!(keyed(&evo, 0x05), Some(0x80 | 42));
    }
}
