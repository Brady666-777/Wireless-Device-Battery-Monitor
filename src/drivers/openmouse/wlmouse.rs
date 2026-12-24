//! WLMouse mouse settings drivers:
//! 1. CompX page/command protocol (`wlmouse`): Beast X, Beast X Pro, Beast X V2, Beast Mini,
//!    Beast Mini Pro, Beast Max, Beast Miao, Beast G, Sword X, Strider, Ying, Huan, 1K dongle.
//! 2. Beast X 4K report-4 protocol (`wlmouse-4k`, PID 0xA887): 64-byte output/input report ID 4
//!    with CRC-16/MODBUS (`0xA001`) and 0x75-byte onboard profile block.
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/compx/codec.ts, src/wlmouse/*, src/drivers/wlmouse/*.
use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, apply_stage_change, make_dpi_state};
use crate::hid::HidColl;

pub const WLMOUSE_VID: u16 = 0x36A7;

// ---------------------------------------------------------------------------
// 1. WLMouse CompX feature-report protocol (64-byte feature report ID 0)
// ---------------------------------------------------------------------------

pub const FAMILY_COMPX: &str = "wlmouse";
const COMPX_LEN: usize = 64;
const TARGET_PAIRING: u8 = 0x01;
const TARGET_MOUSE: u8 = 0x02;
const PAGE_DEVICE: u8 = 0x00;
const PAGE_PROFILE: u8 = 0x01;
const STATUS_OK: u8 = 0xA1;
const STATUS_PENDING: u8 = 0xA0;
const STATUS_BUSY: u8 = 0xA3;

const POLLING_TABLE: &[(u8, u16)] = &[
    (0x08, 125),
    (0x04, 250),
    (0x02, 500),
    (0x01, 1000),
    (0x10, 1000),
    (0x20, 2000),
    (0x40, 4000),
    (0x80, 8000),
];
const SLEEP_TIMEOUTS: &[u16] = &[10, 30, 60, 120, 300, 600, 900];

pub fn compx_model_info(pid: u16) -> Option<(&'static str, bool, u16, u16, u16)> {
    // (model, wireless, dpi_max, dpi_step, max_polling)
    Some(match pid {
        0xA856 => ("WLMouse Beast X V2", true, 50_000, 1, 8000),
        0xA857 => ("WLMouse Beast X V2", false, 50_000, 1, 8000),
        0xA860 => ("WLMouse Beast G", true, 30_000, 50, 8000),
        0xA861 => ("WLMouse Beast G", false, 30_000, 50, 8000),
        0xA863 => ("WLMouse Huan", true, 30_000, 50, 8000),
        0xA864 => ("WLMouse Huan", false, 30_000, 50, 8000),
        0xA866 => ("WLMouse Beast Miao", true, 30_000, 50, 8000),
        0xA867 => ("WLMouse Beast Miao", false, 30_000, 50, 8000),
        0xA868 => ("WLMouse Beast Mini Pro", true, 30_000, 50, 8000),
        0xA869 => ("WLMouse Beast Mini Pro", false, 30_000, 50, 8000),
        0xA870 => ("WLMouse Beast X Pro", true, 30_000, 50, 8000),
        0xA871 => ("WLMouse Beast X Pro", false, 30_000, 50, 8000),
        0xA872 => ("WLMouse Strider", true, 30_000, 50, 8000),
        0xA873 => ("WLMouse Strider", false, 30_000, 50, 8000),
        0xA874 => ("WLMouse Ying", true, 30_000, 50, 8000),
        0xA875 => ("WLMouse Ying", false, 30_000, 50, 8000),
        0xA878 => ("WLMouse Sword X", true, 30_000, 50, 8000),
        0xA879 => ("WLMouse Sword X", false, 30_000, 50, 8000),
        0xA880 => ("WLMouse Beast Max", true, 30_000, 50, 8000),
        0xA881 => ("WLMouse Beast Max", false, 30_000, 50, 8000),
        0xA882 => ("WLMouse 1K receiver", true, 30_000, 50, 1000),
        0xA883 => ("WLMouse Beast X", true, 30_000, 50, 4000),
        0xA884 => ("WLMouse Beast X", false, 30_000, 50, 4000),
        0xA885 => ("WLMouse Beast Mini", true, 30_000, 50, 4000),
        0xA886 => ("WLMouse Beast Mini", false, 30_000, 50, 4000),
        _ => return None,
    })
}

/// Shared CompX page/command 64-byte feature-report frame (`[0x00, 0, target, len, page, cmd, args...]`).
pub fn compx_encode_request(target: u8, len: u8, page: u8, cmd: u8, args: &[u8]) -> [u8; COMPX_LEN + 1] {
    let mut pkt = [0u8; COMPX_LEN + 1]; // leading report ID 0
    pkt[1] = 0x00;
    pkt[3] = target;
    pkt[4] = len;
    pkt[5] = page;
    pkt[6] = cmd;
    let n = args.len().min(COMPX_LEN - 6);
    pkt[7..7 + n].copy_from_slice(&args[..n]);
    pkt
}

pub fn compx_exchange(io: &dyn HidIo, target: u8, len: u8, page: u8, cmd: u8, args: &[u8]) -> Option<Vec<u8>> {
    let req = compx_encode_request(target, len, page, cmd, args);
    if !io.set_feature(&req) {
        return None;
    }
    for _ in 0..8 {
        io.pause(25);
        let Some(raw) = io.get_feature(0) else { continue };
        let body = if raw.len() > COMPX_LEN && raw[0] == 0 { &raw[1..] } else { &raw[..] };
        if body.len() < 6 {
            continue;
        }
        if body[0] == STATUS_OK && body[4] == page && body[5] == cmd {
            let pay_len = usize::from(body[3]).min(body.len().saturating_sub(6));
            return Some(body[6..6 + pay_len].to_vec());
        }
        if body[0] != STATUS_PENDING && body[0] != STATUS_BUSY {
            return None;
        }
    }
    None
}

fn active_profile(io: &dyn HidIo) -> u8 {
    compx_exchange(io, TARGET_MOUSE, 1, PAGE_DEVICE, 0x85, &[]).and_then(|p| p.first().copied()).unwrap_or(1)
}

fn read_dpi_stages(io: &dyn HidIo, profile: u8) -> Option<DpiState> {
    let raw = compx_exchange(io, TARGET_MOUSE, 0x1A, PAGE_PROFILE, 0x81, &[profile, 6])?;
    if raw.len() < 2 {
        return None;
    }
    let count = usize::from(raw[1]).clamp(1, 6);
    let mut vals = Vec::with_capacity(count);
    for i in 0..count {
        let off = 2 + i * 4;
        if off + 3 >= raw.len() {
            break;
        }
        let x = u16::from_be_bytes([raw[off], raw[off + 1]]);
        if x > 0 {
            vals.push(x);
        }
    }
    let active = compx_exchange(io, TARGET_MOUSE, 2, PAGE_PROFILE, 0x82, &[profile])
        .and_then(|p| p.get(1).copied())
        .map(|a| usize::from(a.saturating_sub(1)))
        .unwrap_or(0);
    make_dpi_state(&vals, active)
}

fn write_dpi_stages(io: &dyn HidIo, profile: u8, vals: &[u16]) -> bool {
    let mut args = vec![profile, vals.len() as u8];
    for &dpi in vals {
        let [hi, lo] = dpi.to_be_bytes();
        args.extend_from_slice(&[hi, lo, hi, lo]);
    }
    compx_exchange(io, TARGET_MOUSE, args.len() as u8, PAGE_PROFILE, 0x01, &args).is_some()
}

fn decode_polling(code: u8) -> Option<u16> {
    POLLING_TABLE.iter().find(|&&(c, _)| c == code).map(|&(_, hz)| hz)
}

fn encode_polling(hz: u16) -> Option<u8> {
    match hz {
        125 => Some(0x08),
        250 => Some(0x04),
        500 => Some(0x02),
        1000 => Some(0x01),
        2000 => Some(0x20),
        4000 => Some(0x40),
        8000 => Some(0x80),
        _ => None,
    }
}

pub struct WLMouseCompXDriver;
pub static COMPX_DRIVER: WLMouseCompXDriver = WLMouseCompXDriver;

impl FamilyDriver for WLMouseCompXDriver {
    fn id(&self) -> &'static str {
        FAMILY_COMPX
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == WLMOUSE_VID && compx_model_info(coll.pid).is_some() && coll.feat_len() >= 64
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let (mut model, wireless, dpi_max, dpi_step, max_poll) = compx_model_info(coll.pid)?;
        if coll.pid == 0xA882
            && let Some(p) = compx_exchange(io, TARGET_PAIRING, 6, PAGE_DEVICE, 0x8B, &[0x02])
            && p.len() >= 6
        {
            let paired_pid = u16::from_be_bytes([p[4], p[5]]);
            if let Some((m, _, _, _, _)) = compx_model_info(paired_pid) {
                model = m;
            }
        }
        let profile = active_profile(io);
        let dpi = read_dpi_stages(io, profile)?;
        let battery = compx_exchange(io, TARGET_MOUSE, 2, PAGE_DEVICE, 0x83, &[]).and_then(|b| {
            if b.len() >= 2 && b[1] <= 100 { Some((i32::from(b[1]), b[0] == 1)) } else { None }
        });
        let rates: Vec<u16> = [125, 250, 500, 1000, 2000, 4000, 8000].into_iter().filter(|&r| r <= max_poll).collect();
        let caps = MouseCaps {
            family: FAMILY_COMPX.into(),
            model: model.into(),
            connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((50, dpi_max, dpi_step)),
            dpi_writable: true,
            polling_rates: rates,
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 5,
            lift_off_levels: vec![1, 2, 3],
            auto_sleep_timeouts: if wireless { SLEEP_TIMEOUTS.to_vec() } else { Vec::new() },
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: Some(dpi), battery })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let (_, _, dpi_max, dpi_step, _) = compx_model_info(coll.pid)?;
        let profile = active_profile(io);
        let cur = read_dpi_stages(io, profile)?;
        let mut vals: Vec<u16> = cur.stages.iter().map(|s| s.1).collect();
        let mut active = cur.active;
        if !apply_stage_change(&mut vals, &mut active, change, 50, dpi_max, dpi_step, 5) {
            return None;
        }
        if !write_dpi_stages(io, profile, &vals) {
            return None;
        }
        read_dpi_stages(io, profile).filter(|s| s.stages.len() == vals.len())
    }

    fn select_dpi_stage(&self, _coll: &HidColl, io: &dyn HidIo, slot: usize) -> Option<DpiState> {
        let profile = active_profile(io);
        compx_exchange(io, TARGET_MOUSE, 2, PAGE_PROFILE, 0x02, &[profile, (slot + 1) as u8])?;
        read_dpi_stages(io, profile).filter(|s| s.active == slot)
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let (_, _, _, _, max_poll) = compx_model_info(coll.pid)?;
        let profile = active_profile(io);
        if let Some(hz) = requested {
            if hz > max_poll {
                return None;
            }
            let code = encode_polling(hz)?;
            compx_exchange(io, TARGET_MOUSE, 2, PAGE_PROFILE, 0x00, &[profile, code])?;
        }
        let rep = compx_exchange(io, TARGET_MOUSE, 2, PAGE_PROFILE, 0x80, &[profile])?;
        let got = decode_polling(*rep.get(1)?)?;
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn lift_off(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let profile = active_profile(io);
        if let Some(lvl) = requested {
            let wire = match lvl {
                1 => 0x87u8, // 0.7 mm
                2 => 0x01u8, // 1.0 mm
                3 => 0x02u8, // 2.0 mm
                _ => return None,
            };
            compx_exchange(io, TARGET_MOUSE, 2, PAGE_PROFILE, 0x08, &[profile, wire])?;
        }
        let rep = compx_exchange(io, TARGET_MOUSE, 3, PAGE_PROFILE, 0x88, &[profile])?;
        let raw = *rep.get(1)?;
        let got = if (raw & 0x80) != 0 && (raw & 0x7F) < 10 {
            1
        } else if raw == 1 || ((raw >> 4) == 1 && (raw & 0x0F) < 10) {
            2
        } else {
            3
        };
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn auto_sleep(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let profile = active_profile(io);
        if let Some(sec) = requested {
            let [hi, lo] = sec.to_be_bytes();
            compx_exchange(io, TARGET_MOUSE, 3, PAGE_DEVICE, 0x07, &[profile, hi, lo])?;
        }
        let rep = compx_exchange(io, TARGET_MOUSE, 3, PAGE_DEVICE, 0x87, &[profile])?;
        if rep.len() < 3 {
            return None;
        }
        let sec = u16::from_be_bytes([rep[1], rep[2]]);
        (sec > 0 && sec < 0xFF00 && requested.is_none_or(|r| r == sec)).then_some(sec)
    }
}

// ---------------------------------------------------------------------------
// 2. WLMouse Beast X 4K (36A7:A887) — output/input report 4 + CRC-16/MODBUS
// ---------------------------------------------------------------------------

pub const FAMILY_4K: &str = "wlmouse-4k";
const PID_4K: u16 = 0xA887;
const REPORT_4K: u8 = 4;
const CMD_4K_OPEN: u8 = 0x01;
const CMD_4K_CLOSE: u8 = 0x02;
const CMD_4K_READ: u8 = 0x05;
const CMD_4K_WRITE: u8 = 0x06;
const SETTINGS_LEN_4K: usize = 0x75;
const CHUNK_4K: usize = 24;
const RATES_4K: &[u16] = &[125, 250, 500, 1000, 2000, 4000];

pub fn crc16_modbus(bytes: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in bytes {
        crc ^= u16::from(b);
        for _ in 0..8 {
            crc = if (crc & 1) != 0 { (crc >> 1) ^ 0xA001 } else { crc >> 1 };
        }
    }
    crc
}

pub fn encode_4k_request(cmd: u8, addr: u16, data: &[u8], len: u8) -> [u8; 64] {
    let mut pkt = [0u8; 64];
    pkt[0] = REPORT_4K;
    pkt[3] = cmd;
    pkt[4] = len;
    pkt[5..7].copy_from_slice(&addr.to_le_bytes());
    let n = data.len().min(CHUNK_4K);
    pkt[8..8 + n].copy_from_slice(&data[..n]);
    let crc = crc16_modbus(&pkt[3..32]);
    pkt[1..3].copy_from_slice(&crc.to_le_bytes());
    pkt
}

fn exchange_4k(io: &dyn HidIo, cmd: u8, addr: u16, data: &[u8], len: u8) -> Option<Vec<u8>> {
    let pkt = encode_4k_request(cmd, addr, data, len);
    io.flush();
    if !io.write(&pkt) {
        return None;
    }
    for _ in 0..4 {
        let rep = io.read(150)?;
        let body = if rep.first() == Some(&REPORT_4K) { &rep[1..] } else { &rep[..] };
        if body.len() >= 31 && body[2] == cmd {
            if matches!(body[6], 0xFE | 0xFF) {
                return None;
            }
            let rlen = usize::from(body[3]).min(CHUNK_4K);
            return Some(body[7..7 + rlen].to_vec());
        }
    }
    None
}

fn read_4k_block(io: &dyn HidIo) -> Option<(u16, Vec<u8>)> {
    let _ = exchange_4k(io, CMD_4K_OPEN, 0, &[], 0);
    let profile = exchange_4k(io, CMD_4K_READ, 0, &[], 1)?.first().copied().unwrap_or(0);
    let base = u16::from(profile) << 7;
    let mut block = Vec::with_capacity(SETTINGS_LEN_4K);
    while block.len() < SETTINGS_LEN_4K {
        let need = (SETTINGS_LEN_4K - block.len()).min(CHUNK_4K) as u8;
        let chunk = exchange_4k(io, CMD_4K_READ, base + block.len() as u16, &[], need)?;
        if chunk.len() < usize::from(need) {
            return None;
        }
        block.extend_from_slice(&chunk[..usize::from(need)]);
    }
    let _ = exchange_4k(io, CMD_4K_CLOSE, 0, &[], 0);
    Some((base, block))
}

fn write_4k_block(io: &dyn HidIo, base: u16, block: &[u8]) -> bool {
    let _ = exchange_4k(io, CMD_4K_OPEN, 0, &[], 0);
    let mut off = 0usize;
    while off < block.len() {
        let n = (block.len() - off).min(CHUNK_4K);
        if exchange_4k(io, CMD_4K_WRITE, base + off as u16, &block[off..off + n], n as u8).is_none() {
            return false;
        }
        off += n;
    }
    let _ = exchange_4k(io, CMD_4K_CLOSE, 0, &[], 0);
    true
}

fn dpi_from_4k_block(block: &[u8]) -> Option<DpiState> {
    if block.len() < SETTINGS_LEN_4K {
        return None;
    }
    let count = usize::from(block[0x09]).clamp(1, 5);
    let active = usize::from(block[0x0C]).min(count - 1);
    let mut vals = Vec::with_capacity(count);
    for i in 0..count {
        let off = 0x0E + i * 9 + 2;
        vals.push(u16::from_le_bytes([block[off], block[off + 1]]));
    }
    make_dpi_state(&vals, active)
}

pub struct WLMouse4kDriver;
pub static DRIVER_4K: WLMouse4kDriver = WLMouse4kDriver;

impl FamilyDriver for WLMouse4kDriver {
    fn id(&self) -> &'static str {
        FAMILY_4K
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == WLMOUSE_VID && coll.pid == PID_4K && coll.in_len() >= 64 && coll.out_len() >= 64
    }

    fn probe(&self, _coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let (_, block) = read_4k_block(io)?;
        let dpi = dpi_from_4k_block(&block)?;
        let caps = MouseCaps {
            family: FAMILY_4K.into(),
            model: "WLMouse Beast X 4K".into(),
            connection: "2.4 GHz receiver".into(),
            dpi: Some((50, 26_000, 50)),
            dpi_writable: true,
            polling_rates: RATES_4K.to_vec(),
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 5,
            lift_off_levels: vec![1, 3], // 1 mm / 2 mm
            auto_sleep_timeouts: SLEEP_TIMEOUTS.to_vec(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: Some(dpi), battery: None })
    }

    fn change_dpi(&self, _coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let (base, mut block) = read_4k_block(io)?;
        let cur = dpi_from_4k_block(&block)?;
        let mut vals: Vec<u16> = cur.stages.iter().map(|s| s.1).collect();
        let mut active = cur.active;
        if !apply_stage_change(&mut vals, &mut active, change, 50, 26_000, 50, 5) {
            return None;
        }
        block[0x09] = vals.len() as u8;
        block[0x0C] = active as u8;
        for (i, &dpi) in vals.iter().enumerate() {
            let off = 0x0E + i * 9;
            block[off] = 1;
            block[off + 1] = 0;
            block[off + 2..off + 4].copy_from_slice(&dpi.to_le_bytes());
            block[off + 4..off + 6].copy_from_slice(&dpi.to_le_bytes());
        }
        if !write_4k_block(io, base, &block) {
            return None;
        }
        let (_, after) = read_4k_block(io)?;
        dpi_from_4k_block(&after).filter(|s| s.stages.len() == vals.len())
    }

    fn select_dpi_stage(&self, _coll: &HidColl, io: &dyn HidIo, slot: usize) -> Option<DpiState> {
        let (base, mut block) = read_4k_block(io)?;
        let count = usize::from(block[0x09]).clamp(1, 5);
        if slot >= count {
            return None;
        }
        block[0x0C] = slot as u8;
        if !write_4k_block(io, base, &block) {
            return None;
        }
        let (_, after) = read_4k_block(io)?;
        dpi_from_4k_block(&after).filter(|s| s.active == slot)
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let (base, mut block) = read_4k_block(io)?;
        if let Some(hz) = requested {
            let idx = RATES_4K.iter().position(|&r| r == hz)?;
            block[0x0B] = idx as u8;
            if !write_4k_block(io, base, &block) {
                return None;
            }
            let (_, after) = read_4k_block(io)?;
            block = after;
        }
        let got = *RATES_4K.get(usize::from(block[0x0B]))?;
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn lift_off(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let (base, mut block) = read_4k_block(io)?;
        if let Some(lvl) = requested {
            block[0x0D] = match lvl {
                1 => 0,
                3 => 1,
                _ => return None,
            };
            if !write_4k_block(io, base, &block) {
                return None;
            }
            let (_, after) = read_4k_block(io)?;
            block = after;
        }
        let got = if block[0x0D] == 1 { 3 } else { 1 };
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn auto_sleep(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let (base, mut block) = read_4k_block(io)?;
        if let Some(sec) = requested {
            block[0x56..0x58].copy_from_slice(&sec.to_le_bytes());
            if !write_4k_block(io, base, &block) {
                return None;
            }
            let (_, after) = read_4k_block(io)?;
            block = after;
        }
        let got = u16::from_le_bytes([block[0x56], block[0x57]]);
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
    fn wlmouse_compx_beast_x_pro_simulated() {
        struct Sim {
            stages: Vec<u16>,
            active: u8,
            poll: u8,
            lod: u8,
            sleep: u16,
        }
        let st = Rc::new(RefCell::new(Sim { stages: vec![400, 800, 1600], active: 2, poll: 0x01, lod: 0x01, sleep: 120 }));
        let st_c = Rc::clone(&st);
        let io = MockHid::new().on_feature(move |req, q| {
            let mut s = st_c.borrow_mut();
            let (page, cmd) = (req[5], req[6]);
            let args = &req[7..];
            let mut rep = vec![0u8; 65];
            rep[1] = STATUS_OK;
            rep[3] = req[3];
            rep[5] = page;
            rep[6] = cmd;
            match (page, cmd) {
                (PAGE_DEVICE, 0x85) => { rep[4] = 1; rep[7] = 1; }
                (PAGE_DEVICE, 0x83) => { rep[4] = 2; rep[7] = 0; rep[8] = 92; }
                (PAGE_DEVICE, 0x87) => { rep[4] = 3; rep[7] = 1; rep[8..10].copy_from_slice(&s.sleep.to_be_bytes()); }
                (PAGE_DEVICE, 0x07) => { s.sleep = u16::from_be_bytes([args[1], args[2]]); rep[4] = 0; }
                (PAGE_PROFILE, 0x81) => {
                    rep[7] = 1;
                    rep[8] = s.stages.len() as u8;
                    for (i, &d) in s.stages.iter().enumerate() {
                        let o = 9 + i * 4;
                        rep[o..o + 2].copy_from_slice(&d.to_be_bytes());
                        rep[o + 2..o + 4].copy_from_slice(&d.to_be_bytes());
                    }
                    rep[4] = (2 + s.stages.len() * 4) as u8;
                }
                (PAGE_PROFILE, 0x01) => {
                    let n = usize::from(args[1]);
                    s.stages = (0..n).map(|i| u16::from_be_bytes([args[2 + i * 4], args[3 + i * 4]])).collect();
                    rep[4] = 0;
                }
                (PAGE_PROFILE, 0x82) => { rep[4] = 2; rep[7] = 1; rep[8] = s.active; }
                (PAGE_PROFILE, 0x02) => { s.active = args[1]; rep[4] = 0; }
                (PAGE_PROFILE, 0x80) => { rep[4] = 2; rep[7] = 1; rep[8] = s.poll; }
                (PAGE_PROFILE, 0x00) => { s.poll = args[1]; rep[4] = 0; }
                (PAGE_PROFILE, 0x88) => { rep[4] = 3; rep[7] = 1; rep[8] = s.lod; }
                (PAGE_PROFILE, 0x08) => { s.lod = args[1]; rep[4] = 0; }
                _ => { rep[4] = 0; }
            }
            q.push_back(rep);
        });
        let c = coll(WLMOUSE_VID, 0xA870, 0xFF00, 1, 0, 0, 65);
        assert!(COMPX_DRIVER.matches(&c));
        let probed = COMPX_DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(probed.caps.model, "WLMouse Beast X Pro");
        assert_eq!(probed.battery, Some((92, false)));
        assert_eq!(probed.dpi.unwrap().stages, vec![(1, 400), (2, 800), (3, 1600)]);
        assert_eq!(COMPX_DRIVER.polling_rate(&c, &io, Some(4000)), Some(4000));
        assert_eq!(COMPX_DRIVER.lift_off(&c, &io, Some(1)), Some(1));
        assert_eq!(COMPX_DRIVER.auto_sleep(&c, &io, Some(300)), Some(300));
        let added = COMPX_DRIVER.change_dpi(&c, &io, StageChange::Add(3200)).unwrap();
        assert_eq!(added.stages.len(), 4);
    }

    #[test]
    fn wlmouse_beast_x_4k_simulated() {
        let mem = Rc::new(RefCell::new(vec![0u8; 256]));
        {
            let mut m = mem.borrow_mut();
            m[0x09] = 2;
            m[0x0B] = 3; // 1000 Hz
            m[0x0C] = 1; // active 800
            m[0x0D] = 0; // 1 mm
            m[0x0E + 2..0x0E + 4].copy_from_slice(&400u16.to_le_bytes());
            m[0x0E + 9 + 2..0x0E + 9 + 4].copy_from_slice(&800u16.to_le_bytes());
            m[0x56..0x58].copy_from_slice(&120u16.to_le_bytes());
        }
        let mem_c = Rc::clone(&mem);
        let io = MockHid::new().on_write(move |req, q| {
            let mut m = mem_c.borrow_mut();
            let cmd = req[3];
            let len = usize::from(req[4]);
            let addr = usize::from(u16::from_le_bytes([req[5], req[6]]));
            let mut rep = vec![0u8; 64];
            rep[0] = REPORT_4K;
            rep[3] = cmd;
            rep[4] = len as u8;
            rep[5..7].copy_from_slice(&(addr as u16).to_le_bytes());
            if cmd == CMD_4K_READ {
                rep[8..8 + len].copy_from_slice(&m[addr..addr + len]);
            } else if cmd == CMD_4K_WRITE {
                m[addr..addr + len].copy_from_slice(&req[8..8 + len]);
            }
            q.push_back(rep);
        });
        let c = coll(WLMOUSE_VID, PID_4K, 0xFF00, 1, 64, 64, 0);
        assert!(DRIVER_4K.matches(&c));
        let st = DRIVER_4K.probe(&c, &io, "").unwrap();
        assert_eq!(st.caps.model, "WLMouse Beast X 4K");
        assert_eq!(st.dpi.unwrap().stages, vec![(1, 400), (2, 800)]);
        assert_eq!(DRIVER_4K.polling_rate(&c, &io, Some(4000)), Some(4000));
        assert_eq!(DRIVER_4K.lift_off(&c, &io, Some(3)), Some(3));
        assert_eq!(DRIVER_4K.auto_sleep(&c, &io, Some(300)), Some(300));
    }
}
