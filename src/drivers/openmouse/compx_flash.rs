//! Unified CompX / CX52850 / Areson Report-8/9 EEPROM flash protocol (sum-to-0x55 checksum).
//!
//! Covers the shared CompX flash ecosystem:
//! - Pulsar CompX (0x3710 / 0x3554) & Pulsar Areson (0x25A7:0xFA7B/0xFA7C)
//! - ATK (0x373B / 0x3554: F1 V2 Ultra Max, A9 Plus, X1 Pro Max) & VXE (R1 Pro Max, R1 SE+)
//! - Scyrox (0x3554: V8S 0xF515/0xF517, V8/V6 0xF5F6/0xF5F7)
//! - Zaopin (0x3554: Z1 PRO, Z2, Z2 mini, Z1 PRO MAX, Z2 MAX)
//! - Teevolution (0x3554: Terra Pro 0xF520/0xF522/0xF523/0xF5BB)
//! - VGN (0x3554/0x373B: Dragonfly F2 Master+ 0xFB56/0xFB57)
//! - Delux (0x25A7/0x3554: M800 Mini 0xFA60/0xFA55)
//! - Lamzu Atlantis / Maya 4K CompX (0x3554:0xF50E/0xF510)
//! - Attack Shark CompX (0x25A7/0x3554)
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/{pulsar,atk,scyrox,zaopin,teevolution,vgn,delux}/index.ts,
//! verified against real hardware capture `captures/lamzu-maya/receiver-4k-read.json`.
//! - Report ID 0x08 (16-byte payload + report ID = 17B), checksum byte [15] makes sum(reportId + payload[0..15]) == 0x55.
//! - Commands: 0x01 handshake (key [0x4F,0x4D,0x53,0x01,0,0,0,0]), 0x04 battery, 0x07 write flash, 0x08 read flash.
//! - Flash map: 0x00 reportRate (val,crc), 0x02 stageCount, 0x04 activeStage, 0x0A LOD (1=Low,2=High),
//!   0x0C..0x2C 8x4B DPI stages ([x_lo, y_lo, hi_nibbles, crc]), 0xAD sleep (units of 10s).
use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, apply_stage_change, make_dpi_state};
use crate::hid::HidColl;

pub const FAMILY: &str = "compx-flash";
const REPORT_CMD: u8 = 0x08;
const REPORT_RESP: u8 = 0x09;
const CMD_HANDSHAKE: u8 = 0x01;
const CMD_BATTERY: u8 = 0x04;
const CMD_WRITE_FLASH: u8 = 0x07;
const CMD_READ_FLASH: u8 = 0x08;
const CSUM_TARGET: u8 = 0x55;
const HANDSHAKE_KEY: [u8; 8] = [0x4F, 0x4D, 0x53, 0x01, 0, 0, 0, 0];

const ADDR_POLLING: u16 = 0x00;
const ADDR_STAGE_COUNT: u16 = 0x02;
const ADDR_ACTIVE_STAGE: u16 = 0x04;
const ADDR_LOD: u16 = 0x0A;
const ADDR_DPI_STAGES: u16 = 0x0C;
const ADDR_SLEEP: u16 = 0xAD;

const SLEEP_TIMEOUTS: &[u16] = &[30, 60, 120, 180, 300, 600, 900];

#[derive(Clone, Copy)]
pub struct FlashModel {
    pub vid: u16,
    pub pid: u16,
    pub name: &'static str,
    pub wireless: bool,
    pub dpi_max: u16,
    pub max_poll: u16,
    pub needs_handshake: bool,
    pub has_sleep: bool,
}

const fn m(vid: u16, pid: u16, name: &'static str, wireless: bool, dpi_max: u16, max_poll: u16, needs_handshake: bool, has_sleep: bool) -> FlashModel {
    FlashModel { vid, pid, name, wireless, dpi_max, max_poll, needs_handshake, has_sleep }
}

const KNOWN_MODELS: &[FlashModel] = &[
    // Scyrox (0x3554)
    m(0x3554, 0xF515, "Scyrox V8S", false, 30_000, 1000, true, true),
    m(0x3554, 0xF517, "Scyrox V8S", true, 30_000, 8000, true, true),
    m(0x3554, 0xF5F6, "Scyrox V8 / V6", false, 30_000, 1000, true, true),
    m(0x3554, 0xF5F7, "Scyrox V8 / V6", true, 30_000, 8000, true, true),
    // VXE (0x3554 / 0x373B)
    m(0x3554, 0xF58A, "VXE R1 Pro Max", false, 26_000, 1000, false, true),
    m(0x3554, 0xF58C, "VXE R1 Pro Max", true, 26_000, 4000, false, true),
    m(0x3554, 0xF58E, "VXE R1 SE+", false, 18_000, 1000, false, true),
    m(0x3554, 0xF58F, "VXE R1 SE+", true, 18_000, 1000, false, true),
    m(0x373B, 0x1085, "VXE R1 SE+", true, 18_000, 1000, false, true),
    // Teevolution (0x3554)
    m(0x3554, 0xF520, "Teevolution Terra Pro", false, 30_000, 1000, false, true),
    m(0x3554, 0xF522, "Teevolution Terra Pro", true, 30_000, 8000, false, true),
    m(0x3554, 0xF523, "Teevolution Terra Pro", true, 30_000, 8000, false, true),
    m(0x3554, 0xF5BB, "Teevolution Terra Pro", true, 30_000, 8000, false, true),
    // Zaopin (0x3554)
    m(0x3554, 0xF524, "Zaopin Z1 PRO", true, 26_000, 1000, true, false),
    m(0x3554, 0xF526, "Zaopin Z1 PRO", false, 26_000, 1000, true, false),
    m(0x3554, 0xF527, "Zaopin 8K Wireless", true, 30_000, 8000, true, false),
    // Lamzu CompX / Atlantis (0x3554)
    m(0x3554, 0xF50E, "Lamzu Atlantis", false, 26_000, 1000, false, true),
    m(0x3554, 0xF50F, "Lamzu Atlantis", true, 26_000, 1000, false, true),
    m(0x3554, 0xF510, "Lamzu 4K Receiver", true, 26_000, 4000, false, true),
    // VGN Dragonfly F2 (0x3554 / 0x373B)
    m(0x3554, 0xFB56, "VGN Dragonfly F2 Master+", false, 30_000, 1000, false, true),
    m(0x3554, 0xFB57, "VGN Dragonfly F2 Master+", true, 30_000, 8000, false, true),
    m(0x373B, 0xFB56, "VGN Dragonfly F2 Master+", false, 30_000, 1000, false, true),
    m(0x373B, 0xFB57, "VGN Dragonfly F2 Master+", true, 30_000, 8000, false, true),
    // Delux M800 Mini (0x25A7 / 0x3554)
    m(0x25A7, 0xFA60, "Delux M800 Mini", false, 26_000, 1000, false, true),
    m(0x25A7, 0xFA55, "Delux M800 Mini", true, 26_000, 4000, false, true),
    // Pulsar Areson (0x25A7)
    m(0x25A7, 0xFA7B, "Pulsar X2 Wireless", false, 20_000, 1000, false, false),
    m(0x25A7, 0xFA7C, "Pulsar X2 Wireless", true, 20_000, 1000, false, false),
];

fn lookup_model(vid: u16, pid: u16, product_name: &str) -> Option<(String, bool, u16, u16, bool, bool)> {
    if let Some(km) = KNOWN_MODELS.iter().find(|x| x.vid == vid && x.pid == pid) {
        return Some((km.name.into(), km.wireless, km.dpi_max, km.max_poll, km.needs_handshake, km.has_sleep));
    }
    // Generic CompX/ATK/Pulsar fallback on VIDs 0x3554, 0x373B, 0x3710 (for catalogued models like ATK F1/A9, Pulsar X2h/Tenz/X2F).
    // The same chips run keyboards: only a device that names itself a mouse or its receiver is
    // probed this way, never one without a name or one that says it is a keyboard.
    let lower = product_name.to_lowercase();
    if lower.is_empty() || lower.contains("keyboard") || !["mouse", "dongle", "receiver"].iter().any(|w| lower.contains(w)) {
        return None;
    }
    match vid {
        0x3554 => {
            let name = if product_name.is_empty() { format!("CompX Mouse {pid:04X}") } else { product_name.to_owned() };
            let wireless = name.to_lowercase().contains("dongle") || name.to_lowercase().contains("receiver") || name.to_lowercase().contains("wireless");
            let max_poll = if name.contains("8K") || name.contains("8k") { 8000 } else if name.contains("4K") || name.contains("4k") { 4000 } else { 1000 };
            Some((name, wireless, 30_000, max_poll, false, true))
        }
        0x373B if !matches!(pid, 0x1154 | 0x1155) => {
            let name = if product_name.is_empty() { format!("ATK Mouse {pid:04X}") } else { product_name.to_owned() };
            let wireless = !name.to_lowercase().contains("wired");
            Some((name, wireless, 36_000, 8000, false, true))
        }
        0x3710 if !matches!(pid, 0x3404 | 0x3409 | 0x3410 | 0x5402 | 0x5403 | 0x5405 | 0x5406 | 0x7401) => {
            let name = if product_name.is_empty() { format!("Pulsar Mouse {pid:04X}") } else { product_name.to_owned() };
            let wireless = !name.to_lowercase().contains("wired");
            Some((name, wireless, 26_000, 4000, false, true))
        }
        _ => None,
    }
}

pub fn packet_checksum(payload15: &[u8]) -> u8 {
    let mut sum = u16::from(REPORT_CMD);
    for &b in payload15 {
        sum = sum.wrapping_add(u16::from(b));
    }
    CSUM_TARGET.wrapping_sub((sum & 0xFF) as u8)
}

pub fn build_packet(cmd: u8, addr: u16, data: &[u8]) -> [u8; 17] {
    let mut pkt = [0u8; 17];
    pkt[0] = REPORT_CMD;
    pkt[1] = cmd;
    pkt[3] = (addr >> 8) as u8;
    pkt[4] = (addr & 0xFF) as u8;
    pkt[5] = data.len() as u8;
    let n = data.len().min(10);
    pkt[6..6 + n].copy_from_slice(&data[..n]);
    pkt[16] = packet_checksum(&pkt[1..16]);
    pkt
}

pub fn build_read_flash(addr: u16, len: u8) -> [u8; 17] {
    let mut pkt = [0u8; 17];
    pkt[0] = REPORT_CMD;
    pkt[1] = CMD_READ_FLASH;
    pkt[3] = (addr >> 8) as u8;
    pkt[4] = (addr & 0xFF) as u8;
    pkt[5] = len;
    pkt[16] = packet_checksum(&pkt[1..16]);
    pkt
}

pub fn scalar_pair(val: u8) -> [u8; 2] {
    [val, CSUM_TARGET.wrapping_sub(val)]
}

pub fn unpack_scalar(val: u8, crc: u8) -> Option<u8> {
    (CSUM_TARGET.wrapping_sub(val) == crc).then_some(val)
}

pub fn decode_dpi_stage(bytes: &[u8]) -> Option<u16> {
    if bytes.len() < 4 {
        return None;
    }
    let (x_lo, y_lo, hi, crc) = (bytes[0], bytes[1], bytes[2], bytes[3]);
    if CSUM_TARGET.wrapping_sub(x_lo.wrapping_add(y_lo).wrapping_add(hi)) != crc {
        return None;
    }
    let x_hi = u16::from((hi >> 2) & 0x03);
    let raw = (x_hi << 8) | u16::from(x_lo);
    Some((raw + 1) * 50)
}

pub fn encode_dpi_stage(dpi: u16) -> Option<[u8; 4]> {
    if !(50..=51_200).contains(&dpi) || !dpi.is_multiple_of(50) {
        return None;
    }
    let raw = dpi / 50 - 1;
    let lo = (raw & 0xFF) as u8;
    let hi_bits = ((raw >> 8) & 0x03) as u8;
    let hi = (hi_bits << 2) | (hi_bits << 6);
    let crc = CSUM_TARGET.wrapping_sub(lo.wrapping_add(lo).wrapping_add(hi));
    Some([lo, lo, hi, crc])
}

pub fn decode_polling_rate(encoded: u8) -> Option<u16> {
    match encoded {
        1 => Some(1000),
        2 => Some(500),
        4 => Some(250),
        8 => Some(125),
        0x10 => Some(2000),
        0x20 => Some(4000),
        0x40 => Some(8000),
        _ => None,
    }
}

pub fn encode_polling_rate(hz: u16) -> Option<u8> {
    match hz {
        125 => Some(8),
        250 => Some(4),
        500 => Some(2),
        1000 => Some(1),
        2000 => Some(0x10),
        4000 => Some(0x20),
        8000 => Some(0x40),
        _ => None,
    }
}

fn exchange(io: &dyn HidIo, pkt: &[u8; 17]) -> Option<Vec<u8>> {
    if !io.set_feature(pkt) && !io.write(pkt) {
        return None;
    }
    io.pause(15);
    for _ in 0..4 {
        let rep = io.read(120).or_else(|| io.get_feature(REPORT_RESP)).or_else(|| io.get_feature(REPORT_CMD))?;
        let d = if rep.first() == Some(&REPORT_CMD) || rep.first() == Some(&REPORT_RESP) { &rep[1..] } else { &rep[..] };
        if d.len() >= 16 && d[0] == pkt[1] {
            return Some(d[..16].to_vec());
        }
    }
    None
}

fn read_flash(io: &dyn HidIo, addr: u16, len: u8) -> Option<Vec<u8>> {
    let pkt = build_read_flash(addr, len);
    let rep = exchange(io, &pkt)?;
    if rep[1] != 0 || rep[3] != (addr & 0xFF) as u8 || rep[4] < len {
        return None;
    }
    Some(rep[5..5 + usize::from(len)].to_vec())
}

fn write_flash(io: &dyn HidIo, addr: u16, data: &[u8]) -> bool {
    let pkt = build_packet(CMD_WRITE_FLASH, addr, data);
    exchange(io, &pkt).is_some_and(|r| r[1] == 0)
}

fn read_dpi_state(io: &dyn HidIo) -> Option<DpiState> {
    let hdr = read_flash(io, 0x00, 10)?;
    let count = usize::from(unpack_scalar(hdr[2], hdr[3])?).clamp(1, 5);
    let active = usize::from(unpack_scalar(hdr[4], hdr[5])?);
    let mut vals = Vec::with_capacity(count);
    for i in 0..count {
        let raw = read_flash(io, ADDR_DPI_STAGES + (i as u16) * 4, 4)?;
        vals.push(decode_dpi_stage(&raw)?);
    }
    make_dpi_state(&vals, active)
}

pub struct CompXFlashDriver;
pub static DRIVER: CompXFlashDriver = CompXFlashDriver;

impl FamilyDriver for CompXFlashDriver {
    fn id(&self) -> &'static str {
        FAMILY
    }

    fn matches(&self, coll: &HidColl) -> bool {
        let vid_ok = matches!(coll.vid, 0x3554 | 0x373B | 0x3710 | 0x25A7);
        let not_excluded = !matches!((coll.vid, coll.pid), (0x373B, 0x1154 | 0x1155) | (0x3710, 0x3404 | 0x3409 | 0x3410 | 0x5402 | 0x5403 | 0x5405 | 0x5406 | 0x7401));
        vid_ok && not_excluded && matches!(coll.usage_page, 0xFF02 | 0xFF01 | 0xFFFF) && (coll.feat_len() >= 16 || coll.out_len() >= 16)
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, product_name: &str) -> Option<OpenMouseState> {
        let (model, wireless, dpi_max, max_poll, needs_hs, has_sleep) = lookup_model(coll.vid, coll.pid, product_name)?;
        if needs_hs {
            let hs = build_packet(CMD_HANDSHAKE, 0, &HANDSHAKE_KEY);
            let _ = exchange(io, &hs);
        }
        let dpi = read_dpi_state(io)?;
        let battery = exchange(io, &build_packet(CMD_BATTERY, 0, &[])).and_then(|r| {
            if r[1] == 0 && r[5] <= 100 { Some((i32::from(r[5]), r[6] != 0)) } else { None }
        });
        let rates: Vec<u16> = [125, 250, 500, 1000, 2000, 4000, 8000].into_iter().filter(|&r| r <= max_poll).collect();
        let caps = MouseCaps {
            family: FAMILY.into(),
            model,
            connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((50, dpi_max, 50)),
            dpi_writable: true,
            polling_rates: rates,
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 5,
            lift_off_levels: vec![1, 3], // 1 mm / 2 mm
            auto_sleep_timeouts: if wireless && has_sleep { SLEEP_TIMEOUTS.to_vec() } else { Vec::new() },
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: Some(dpi), battery })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let (_, _, dpi_max, _, _, _) = lookup_model(coll.vid, coll.pid, &crate::hid::product_string(coll))?;
        let cur = read_dpi_state(io)?;
        let mut vals: Vec<u16> = cur.stages.iter().map(|s| s.1).collect();
        let mut active = cur.active;
        if !apply_stage_change(&mut vals, &mut active, change, 50, dpi_max, 50, 5) {
            return None;
        }
        // Only what changes: a mouse with more stages than the five shown here keeps its count.
        if (vals.len() != cur.stages.len() && !write_flash(io, ADDR_STAGE_COUNT, &scalar_pair(vals.len() as u8)))
            || (active != cur.active && !write_flash(io, ADDR_ACTIVE_STAGE, &scalar_pair(active as u8)))
        {
            return None;
        }
        for (i, &dpi) in vals.iter().enumerate() {
            let enc = encode_dpi_stage(dpi)?;
            if !write_flash(io, ADDR_DPI_STAGES + (i as u16) * 4, &enc) {
                return None;
            }
        }
        read_dpi_state(io).filter(|s| s.stages.len() == vals.len())
    }

    fn select_dpi_stage(&self, _coll: &HidColl, io: &dyn HidIo, slot: usize) -> Option<DpiState> {
        let cur = read_dpi_state(io)?;
        if slot >= cur.stages.len() {
            return None;
        }
        if !write_flash(io, ADDR_ACTIVE_STAGE, &scalar_pair(slot as u8)) {
            return None;
        }
        read_dpi_state(io).filter(|s| s.active == slot)
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let (_, _, _, max_poll, _, _) = lookup_model(coll.vid, coll.pid, &crate::hid::product_string(coll))?;
        if let Some(hz) = requested {
            if hz > max_poll {
                return None;
            }
            let code = encode_polling_rate(hz)?;
            if !write_flash(io, ADDR_POLLING, &scalar_pair(code)) {
                return None;
            }
        }
        let raw = read_flash(io, ADDR_POLLING, 2)?;
        let code = unpack_scalar(raw[0], raw[1])?;
        let got = decode_polling_rate(code)?;
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn lift_off(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(lvl) = requested {
            let code = match lvl {
                1 => 1u8,
                3 => 2u8,
                _ => return None,
            };
            if !write_flash(io, ADDR_LOD, &scalar_pair(code)) {
                return None;
            }
        }
        let raw = read_flash(io, ADDR_LOD, 2)?;
        let got = match unpack_scalar(raw[0], raw[1])? {
            1 => 1,
            2 => 3,
            _ => return None,
        };
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn auto_sleep(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(sec) = requested {
            let units = (sec / 10).clamp(1, 255) as u8;
            if !write_flash(io, ADDR_SLEEP, &scalar_pair(units)) {
                return None;
            }
        }
        let raw = read_flash(io, ADDR_SLEEP, 2)?;
        let units = unpack_scalar(raw[0], raw[1])?;
        let got = u16::from(units) * 10;
        requested.is_none_or(|r| r == got).then_some(got)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::drivers::openmouse::mock::{MockHid, coll};

    #[test]
    fn compx_fallback_only_for_devices_that_name_themselves_mice() {
        assert!(lookup_model(0x3554, 0xF5FF, "Gaming Keyboard").is_none());
        assert!(lookup_model(0x3554, 0xF5FF, "").is_none());
        assert!(lookup_model(0x373B, 0x2000, "ATK RS7 Keyboard").is_none());
        assert!(lookup_model(0x3554, 0xF5FF, "2.4G Mouse Dongle").is_some());
        assert!(lookup_model(0x3710, 0x5410, "Pulsar X2 Mouse").is_some());
    }

    /// Real hardware capture bytes from `captures/lamzu-maya/receiver-4k-read.json`
    /// (LAMZU 4K Receiver 0x3554:0xF510, captured 2026-11-30).
    #[test]
    fn compx_flash_decodes_real_lamzu_4k_capture() {
        let cap_batt: [u8; 16] = [0x04, 0x00, 0x00, 0x00, 0x02, 0x64, 0x00, 0x10, 0x5D, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x76];
        let cap_at0: [u8; 16] = [0x08, 0x00, 0x00, 0x00, 0x0A, 0x20, 0x35, 0x01, 0x54, 0x00, 0x55, 0x00, 0x55, 0x00, 0x55, 0x92];
        let cap_at10: [u8; 16] = [0x08, 0x00, 0x00, 0x0A, 0x0A, 0x01, 0x54, 0x1F, 0x1F, 0x00, 0x17, 0x0F, 0x0F, 0x00, 0x37, 0x32];

        // Verify raw capture fields directly
        assert_eq!(decode_polling_rate(unpack_scalar(cap_at0[5], cap_at0[6]).unwrap()), Some(4000));
        assert_eq!(unpack_scalar(cap_at0[7], cap_at0[8]), Some(1)); // 1 active stage
        assert_eq!(unpack_scalar(cap_at10[5], cap_at10[6]), Some(1)); // LOD 1 mm
        assert_eq!(decode_dpi_stage(&cap_at10[7..11]), Some(1600));
        assert_eq!(decode_dpi_stage(&cap_at10[11..15]), Some(800));

        // Feed the real capture through the full driver probe
        let io = MockHid::new().on_feature(move |req, q| {
            let cmd = req[1];
            let addr = req[4];
            if cmd == CMD_BATTERY {
                let mut r = vec![REPORT_RESP];
                r.extend_from_slice(&cap_batt);
                q.push_back(r);
            } else if cmd == CMD_READ_FLASH && addr == 0 {
                let mut r = vec![REPORT_RESP];
                r.extend_from_slice(&cap_at0);
                q.push_back(r);
            } else if cmd == CMD_READ_FLASH && addr == 0x0C {
                let mut r = vec![REPORT_RESP, CMD_READ_FLASH, 0, 0, 0x0C, 4];
                r.extend_from_slice(&cap_at10[7..11]);
                r.resize(17, 0);
                q.push_back(r);
            }
        });
        let c = coll(0x3554, 0xF510, 0xFF02, 2, 17, 17, 17);
        assert!(DRIVER.matches(&c));
        let st = DRIVER.probe(&c, &io, "LAMZU 4K Receiver").unwrap();
        assert_eq!(st.caps.model, "Lamzu 4K Receiver");
        assert_eq!(st.battery, Some((100, false)));
        assert_eq!(st.dpi.unwrap().stages, vec![(1, 1600)]);
    }

    #[test]
    fn compx_flash_scyrox_v8s_write_roundtrip_simulated() {
        let flash = Rc::new(RefCell::new(vec![0u8; 256]));
        {
            let mut f = flash.borrow_mut();
            f[0..2].copy_from_slice(&scalar_pair(0x01)); // 1000 Hz
            f[2..4].copy_from_slice(&scalar_pair(2)); // 2 stages
            f[4..6].copy_from_slice(&scalar_pair(0)); // active 0
            f[0x0A..0x0C].copy_from_slice(&scalar_pair(1)); // LOD Low
            f[0x0C..0x10].copy_from_slice(&encode_dpi_stage(800).unwrap());
            f[0x10..0x14].copy_from_slice(&encode_dpi_stage(1600).unwrap());
            f[0xAD..0xAF].copy_from_slice(&scalar_pair(12)); // 120 s
        }
        let flash_c = Rc::clone(&flash);
        let io = MockHid::new().on_feature(move |req, q| {
            let mut f = flash_c.borrow_mut();
            let cmd = req[1];
            let addr = usize::from(u16::from_be_bytes([req[3], req[4]]));
            let len = usize::from(req[5]);
            let mut r = vec![0u8; 17];
            r[0] = REPORT_RESP;
            r[1] = cmd;
            r[4] = (addr & 0xFF) as u8;
            r[5] = len as u8;
            match cmd {
                CMD_READ_FLASH => r[6..6 + len].copy_from_slice(&f[addr..addr + len]),
                CMD_WRITE_FLASH => f[addr..addr + len].copy_from_slice(&req[6..6 + len]),
                CMD_BATTERY => { r[6] = 77; r[7] = 0; }
                _ => {}
            }
            q.push_back(r);
        });
        let c = coll(0x3554, 0xF517, 0xFF02, 2, 17, 17, 17);
        let st = DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(st.caps.model, "Scyrox V8S");
        assert_eq!(st.battery, Some((77, false)));
        assert_eq!(DRIVER.polling_rate(&c, &io, Some(8000)), Some(8000));
        assert_eq!(DRIVER.lift_off(&c, &io, Some(3)), Some(3));
        assert_eq!(DRIVER.auto_sleep(&c, &io, Some(300)), Some(300));
        let added = DRIVER.change_dpi(&c, &io, StageChange::Add(3200)).unwrap();
        assert_eq!(added.stages, vec![(1, 800), (2, 1600), (3, 3200)]);
    }
}
