//! Endgame Gear mouse settings across all three protocol generations:
//! 1. K26/W26 (`op1` / 8K / 4K / EL1): OP1 8K, OP1 8K Purple Frost, OP1 8K v2, OP1w 4K, OP1w 4K v2,
//!    XM2 8K, XM2 8K v2, XM2w 4K, XM2w 4K v2, EL1 (feature reports 0xA0 config 1041B & 0xA1 cmd 64B).
//! 2. WE (`wireless`): OP1we, XM2we (feature 0x08 / input 0x09, sum-to-0x55 EEPROM read/write).
//! 3. OT (`ot`): XM1r, OP1, OP1 RGB (usage 0xFFA1:0x00A5, 64B feature reports, 118B effect struct).
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/endgame-gear/{op1,wireless,ot}.ts & src/drivers/endgame/*.ts.
use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, apply_stage_change, make_dpi_state};
use crate::hid::HidColl;

pub const EGG_VID: u16 = 0x3367;

// ---------------------------------------------------------------------------
// 1. Endgame Gear K26/W26 (OP1 8K / XM2 8K / OP1w 4K / XM2w 4K / EL1)
// ---------------------------------------------------------------------------

pub const FAMILY_OP1: &str = "endgame-op1";
const OP1_4K_DONGLE_PID: u16 = 0x1970;
const OP1_REPORT_CONFIG: u8 = 0xA0;
const OP1_REPORT_CMD: u8 = 0xA1;
const OP1_CONFIG_SIZE: usize = 1041;
const OP1_CMD_SIZE: usize = 64;

const OP1_OP_MOUSE_INFO: u8 = 0x0E;
const OP1_OP_STORE: u8 = 0x11;
const OP1_OP_LOAD: u8 = 0x12;
const OP1_OP_WRITE_SENSOR: u8 = 0x14;
const OP1_OP_WRITE_POWER: u8 = 0x15;
const OP1_OP_WRITE_BUTTONS: u8 = 0x16;

const OP1_STATUS_OK: u8 = 0x01;
const OP1_STATUS_BUSY: u8 = 0x03;

const OFF_POLLING_DIVIDER: usize = 21;
const OFF_LOD: usize = 25;
const OFF_CPI_LEVELS: usize = 30;
const OFF_FIRST_CPI_SPLIT: usize = 51;
const OFF_GLASS_MODE: usize = 127;

#[derive(Clone, Copy)]
struct Op1Profile {
    pid: u16,
    name: &'static str,
    v2: bool,
    cpi_min: u16,
    cpi_max: u16,
    cpi_step: u16,
    max_polling: u16,
    wireless_4k: bool,
    el1_lod: bool,
}

const OP1_PROFILES: &[Op1Profile] = &[
    Op1Profile { pid: 0x1964, name: "Endgame Gear OP1 8K", v2: false, cpi_min: 50, cpi_max: 26_000, cpi_step: 50, max_polling: 8000, wireless_4k: false, el1_lod: false },
    Op1Profile { pid: 0x1966, name: "Endgame Gear XM2 8K", v2: false, cpi_min: 50, cpi_max: 26_000, cpi_step: 50, max_polling: 8000, wireless_4k: false, el1_lod: false },
    Op1Profile { pid: 0x1976, name: "Endgame Gear OP1 8K Purple Frost", v2: false, cpi_min: 50, cpi_max: 30_000, cpi_step: 50, max_polling: 8000, wireless_4k: false, el1_lod: false },
    Op1Profile { pid: 0x1978, name: "Endgame Gear OP1 8K v2", v2: true, cpi_min: 10, cpi_max: 30_000, cpi_step: 10, max_polling: 8000, wireless_4k: false, el1_lod: false },
    Op1Profile { pid: 0x1980, name: "Endgame Gear XM2 8K v2", v2: true, cpi_min: 10, cpi_max: 30_000, cpi_step: 10, max_polling: 8000, wireless_4k: false, el1_lod: false },
    Op1Profile { pid: 0x1988, name: "Endgame Gear EL1", v2: true, cpi_min: 1, cpi_max: 40_000, cpi_step: 1, max_polling: 8000, wireless_4k: false, el1_lod: true },
    Op1Profile { pid: 0x1972, name: "Endgame Gear OP1w 4K", v2: false, cpi_min: 50, cpi_max: 26_000, cpi_step: 50, max_polling: 4000, wireless_4k: true, el1_lod: false },
    Op1Profile { pid: 0x1968, name: "Endgame Gear XM2w 4K", v2: false, cpi_min: 50, cpi_max: 26_000, cpi_step: 50, max_polling: 4000, wireless_4k: true, el1_lod: false },
    Op1Profile { pid: 0x1984, name: "Endgame Gear OP1w 4K v2", v2: true, cpi_min: 10, cpi_max: 30_000, cpi_step: 10, max_polling: 4000, wireless_4k: true, el1_lod: false },
    Op1Profile { pid: 0x1982, name: "Endgame Gear XM2w 4K v2", v2: true, cpi_min: 10, cpi_max: 30_000, cpi_step: 10, max_polling: 4000, wireless_4k: true, el1_lod: false },
    Op1Profile { pid: OP1_4K_DONGLE_PID, name: "Endgame Gear OP1w/XM2w 4K", v2: true, cpi_min: 10, cpi_max: 30_000, cpi_step: 10, max_polling: 4000, wireless_4k: true, el1_lod: false },
];

fn op1_profile(pid: u16) -> Option<Op1Profile> {
    OP1_PROFILES.iter().copied().find(|p| p.pid == pid)
}

fn op1_polling_rates(p: Op1Profile) -> Vec<u16> {
    if p.wireless_4k {
        if p.v2 { vec![125, 1000, 2000, 4000] } else { vec![1000, 2000, 4000] }
    } else {
        vec![125, 250, 500, 1000, 2000, 4000, 8000].into_iter().filter(|&r| r <= p.max_polling).collect()
    }
}

fn op1_decode_polling(div: u8, p: Op1Profile) -> Option<u16> {
    if p.wireless_4k && div == 0x80 {
        return Some(1000);
    }
    if div == 0 || !8000u16.is_multiple_of(u16::from(div)) {
        return None;
    }
    Some(8000 / u16::from(div))
}

fn op1_normalize_feature(raw: &[u8], report_id: u8, expected: usize) -> Vec<u8> {
    let mut out = vec![0u8; expected.max(raw.len() + 1)];
    if raw.first() == Some(&report_id) {
        out[..raw.len()].copy_from_slice(raw);
    } else if raw.len() >= 2 && matches!(raw[0], 0 | OP1_REPORT_CONFIG | OP1_REPORT_CMD) && matches!(raw[1], 0x01 | 0x03 | 0x07 | 0x08) {
        out[..raw.len()].copy_from_slice(raw);
        out[0] = report_id;
    } else {
        out[0] = report_id;
        out[1..1 + raw.len()].copy_from_slice(raw);
    }
    out
}

fn op1_send_cmd(io: &dyn HidIo, op: u8, header: &[u8], payload: &[u8]) -> bool {
    let mut buf = vec![0u8; OP1_CMD_SIZE];
    buf[0] = OP1_REPORT_CMD;
    buf[1] = op;
    for (i, &b) in header.iter().enumerate() {
        if 2 + i < OP1_CMD_SIZE {
            buf[2 + i] = b;
        }
    }
    if !payload.is_empty() && 16 + payload.len() <= OP1_CMD_SIZE {
        buf[16..16 + payload.len()].copy_from_slice(payload);
    }
    io.set_feature_exact(&buf)
}

fn op1_wait_ok(io: &dyn HidIo) -> bool {
    for attempt in 0..5 {
        if let Some(raw) = io.get_feature_exact(OP1_REPORT_CMD, OP1_CMD_SIZE) {
            let norm = op1_normalize_feature(&raw, OP1_REPORT_CMD, OP1_CMD_SIZE);
            if norm[1] == OP1_STATUS_OK {
                return true;
            }
            if norm[1] != OP1_STATUS_BUSY && attempt > 1 {
                return false;
            }
        }
        io.pause(50);
    }
    false
}

fn op1_identify_paired(io: &dyn HidIo, fallback: Op1Profile) -> Op1Profile {
    if fallback.pid != OP1_4K_DONGLE_PID {
        return fallback;
    }
    if !op1_send_cmd(io, OP1_OP_MOUSE_INFO, &[], &[]) {
        return fallback;
    }
    io.pause(100);
    for _ in 0..3 {
        if let Some(raw) = io.get_feature_exact(OP1_REPORT_CMD, OP1_CMD_SIZE) {
            let norm = op1_normalize_feature(&raw, OP1_REPORT_CMD, OP1_CMD_SIZE);
            if norm[1] == OP1_STATUS_OK && norm.len() >= 20 {
                let vid = u16::from_le_bytes([norm[16], norm[17]]);
                let pid = u16::from_le_bytes([norm[18], norm[19]]);
                if vid == EGG_VID
                    && let Some(p) = op1_profile(pid)
                    && p.wireless_4k
                {
                    return p;
                }
            }
        }
        io.pause(100);
    }
    fallback
}

fn op1_read_config(io: &dyn HidIo) -> Option<Vec<u8>> {
    if !op1_send_cmd(io, OP1_OP_LOAD, &[], &[]) {
        return None;
    }
    io.pause(50);
    if !op1_wait_ok(io) {
        return None;
    }
    let raw = io.get_feature_exact(OP1_REPORT_CONFIG, OP1_CONFIG_SIZE)?;
    let cfg = op1_normalize_feature(&raw, OP1_REPORT_CONFIG, OP1_CONFIG_SIZE);
    (cfg.len() >= 132).then_some(cfg)
}

fn op1_write_config(io: &dyn HidIo, cfg: &[u8], profile: Op1Profile) -> bool {
    if profile.wireless_4k {
        // 4K firmware uses 3 block writes (sensor 0x14, power 0x15, buttons 0x16 chunks 1 & 2).
        let at = |off: usize| cfg[16 + off];
        let mut sensor = [0u8; 28];
        sensor[..8].copy_from_slice(&[at(0x07), at(0x08), at(0x09), at(0x0A), at(0x0B), at(0x01), at(0x0E), at(0x0D)]);
        sensor[8..28].copy_from_slice(&cfg[16 + 0x23..16 + 0x37]);
        let mut power = vec![at(0x0C), at(0x05), at(0x06), at(0x04)];
        for btn in 0..5 {
            power.push(at(0x3D + btn * 7));
        }
        power.push(at(0x03));
        if profile.v2 {
            power.push(at(0x6F));
        }
        let buttons = &cfg[16 + 0x37..16 + 0x6F];
        let blocks: &[(u8, u8, u8, &[u8])] = &[
            (OP1_OP_WRITE_SENSOR, 28, 0, &sensor),
            (OP1_OP_WRITE_POWER, 10, 0, &power),
            (OP1_OP_WRITE_BUTTONS, 28, 1, &buttons[..28]),
            (OP1_OP_WRITE_BUTTONS, 28, 2, &buttons[28..]),
        ];
        for &(op, decl_len, chunk, data) in blocks {
            if !op1_send_cmd(io, op, &[0, 0, decl_len, chunk], data) {
                return false;
            }
            io.pause(40);
            if !op1_wait_ok(io) {
                return false;
            }
        }
        true
    } else {
        let mut buf = vec![0u8; OP1_CONFIG_SIZE];
        let n = cfg.len().min(OP1_CONFIG_SIZE);
        buf[..n].copy_from_slice(&cfg[..n]);
        buf[0] = OP1_REPORT_CONFIG;
        if !io.set_feature_exact(&buf) {
            return false;
        }
        io.pause(40);
        if !op1_send_cmd(io, OP1_OP_STORE, &[], &[]) {
            return false;
        }
        io.pause(50);
        op1_wait_ok(io)
    }
}

fn op1_dpi_stages(cfg: &[u8]) -> Option<DpiState> {
    let count = usize::from(cfg[OFF_CPI_LEVELS]).clamp(1, 4);
    let mut vals = Vec::with_capacity(count);
    for i in 0..count {
        let off = OFF_FIRST_CPI_SPLIT + i * 5;
        let x = u16::from_le_bytes([cfg[off + 1], cfg[off + 2]]);
        if x == 0 {
            return None;
        }
        vals.push(x);
    }
    make_dpi_state(&vals, 0)
}

fn op1_decode_lod(cfg: &[u8], p: Op1Profile) -> Option<u16> {
    let raw = cfg[OFF_LOD];
    if p.el1_lod {
        return Some(match raw {
            0xC2 => 1, // 0.7mm -> Low
            0xC7 | 0xCE => 2, // 1.0-1.2mm -> Medium
            _ => 3, // 1.5-1.7mm -> High
        });
    }
    if p.wireless_4k && !p.v2 {
        return match raw {
            1 => Some(1), // 1 mm -> Low
            2 => Some(3), // 2 mm -> High
            _ => None,
        };
    }
    Some(match raw {
        0 => 1,
        1..=5 => 2,
        _ => 3,
    })
}

fn op1_encode_lod(lvl: u16, p: Op1Profile) -> Option<u8> {
    if p.el1_lod {
        return match lvl {
            1 => Some(0xC2),
            2 => Some(0xC7),
            3 => Some(0xD9),
            _ => None,
        };
    }
    if p.wireless_4k && !p.v2 {
        return match lvl {
            1 => Some(1),
            3 => Some(2),
            _ => None,
        };
    }
    match lvl {
        1 => Some(0), // 0.7 mm
        2 => Some(if p.v2 { 3 } else { 1 }), // 1.0 mm
        3 => Some(if p.v2 { 10 } else { 2 }), // 1.7 mm / 2 mm
        _ => None,
    }
}

pub struct EggOp1Driver;
pub static OP1_DRIVER: EggOp1Driver = EggOp1Driver;

impl FamilyDriver for EggOp1Driver {
    fn id(&self) -> &'static str {
        FAMILY_OP1
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == EGG_VID && op1_profile(coll.pid).is_some() && coll.feat_len() >= 64
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let base = op1_profile(coll.pid)?;
        let cfg = op1_read_config(io)?;
        let profile = op1_identify_paired(io, base);
        let dpi = op1_dpi_stages(&cfg)?;
        let connection = if coll.pid == OP1_4K_DONGLE_PID { "2.4 GHz receiver" } else { "USB cable" };
        let lod_levels = if profile.wireless_4k && !profile.v2 { vec![1, 3] } else { vec![1, 2, 3] };
        let caps = MouseCaps {
            family: FAMILY_OP1.into(),
            model: profile.name.into(),
            connection: connection.into(),
            dpi: Some((profile.cpi_min, profile.cpi_max, profile.cpi_step)),
            dpi_writable: true,
            polling_rates: op1_polling_rates(profile),
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 4,
            lift_off_levels: lod_levels,
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: Some(dpi), battery: None })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let base = op1_profile(coll.pid)?;
        let mut cfg = op1_read_config(io)?;
        let profile = op1_identify_paired(io, base);
        let cur = op1_dpi_stages(&cfg)?;
        let mut vals: Vec<u16> = cur.stages.iter().map(|s| s.1).collect();
        let mut active = cur.active;
        if !apply_stage_change(&mut vals, &mut active, change, profile.cpi_min, profile.cpi_max, profile.cpi_step, 4) {
            return None;
        }
        cfg[OFF_CPI_LEVELS] = vals.len() as u8;
        for (i, &dpi) in vals.iter().enumerate() {
            let off = OFF_FIRST_CPI_SPLIT + i * 5;
            cfg[off] = 0;
            cfg[off + 1..off + 3].copy_from_slice(&dpi.to_le_bytes());
            cfg[off + 3..off + 5].copy_from_slice(&dpi.to_le_bytes());
        }
        if !op1_write_config(io, &cfg, profile) {
            return None;
        }
        let after = op1_read_config(io)?;
        op1_dpi_stages(&after).filter(|s| s.stages.len() == vals.len())
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let base = op1_profile(coll.pid)?;
        let mut cfg = op1_read_config(io)?;
        let profile = op1_identify_paired(io, base);
        if let Some(hz) = requested {
            if !op1_polling_rates(profile).contains(&hz) {
                return None;
            }
            if profile.v2 && cfg[OFF_GLASS_MODE] != 0 {
                return None; // polling fixed in glass mode
            }
            cfg[OFF_POLLING_DIVIDER] = (8000 / hz) as u8;
            if !op1_write_config(io, &cfg, profile) {
                return None;
            }
            let after = op1_read_config(io)?;
            let got = op1_decode_polling(after[OFF_POLLING_DIVIDER], profile)?;
            return (got == hz).then_some(got);
        }
        op1_decode_polling(cfg[OFF_POLLING_DIVIDER], profile)
    }

    fn lift_off(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let base = op1_profile(coll.pid)?;
        let mut cfg = op1_read_config(io)?;
        let profile = op1_identify_paired(io, base);
        if let Some(lvl) = requested {
            let wire = op1_encode_lod(lvl, profile)?;
            cfg[OFF_LOD] = wire;
            if !op1_write_config(io, &cfg, profile) {
                return None;
            }
            let after = op1_read_config(io)?;
            let got = op1_decode_lod(&after, profile)?;
            return (got == lvl).then_some(got);
        }
        op1_decode_lod(&cfg, profile)
    }
}

// ---------------------------------------------------------------------------
// 2. Endgame Gear WE (OP1we / XM2we) — EEPROM 0x08/0x09 sum-to-0x55
// ---------------------------------------------------------------------------

pub const FAMILY_WE: &str = "endgame-we";
const WE_REPORT_CMD: u8 = 0x08;
const WE_REPORT_NOTIFY: u8 = 0x09;
const WE_CMD_WRITE_EEPROM: u8 = 0x07;
const WE_CMD_READ_EEPROM: u8 = 0x08;
const WE_CHECKSUM_TARGET: u8 = 0x55;
const WE_DPI_MIN: u16 = 50;
const WE_DPI_MAX: u16 = 12_800;
const WE_DPI_STEP: u16 = 50;
const WE_POLLING_RATES: &[u16] = &[125, 250, 500, 1000];

fn we_model(pid: u16) -> Option<(&'static str, bool)> {
    Some(match pid {
        0x1960 => ("Endgame Gear XM2we", true),
        0x1961 => ("Endgame Gear OP1we", true),
        0x1962 => ("Endgame Gear OP1we", false),
        _ => return None,
    })
}

fn we_checksum(report_id: u8, payload15: &[u8]) -> u8 {
    let mut sum = u16::from(report_id);
    for &b in payload15 {
        sum = sum.wrapping_add(u16::from(b));
    }
    WE_CHECKSUM_TARGET.wrapping_sub((sum & 0xFF) as u8)
}

pub fn we_build_cmd(cmd: u8, args: &[u8]) -> [u8; 17] {
    let mut buf = [0u8; 17];
    buf[0] = WE_REPORT_CMD;
    buf[1] = cmd;
    let n = args.len().min(14);
    buf[2..2 + n].copy_from_slice(&args[..n]);
    buf[16] = we_checksum(WE_REPORT_CMD, &buf[1..16]);
    buf
}

fn we_scalar_pair(val: u8) -> [u8; 2] {
    [val, WE_CHECKSUM_TARGET.wrapping_sub(val)]
}

fn we_unpack_scalar(val: u8, crc: u8) -> Option<u8> {
    (WE_CHECKSUM_TARGET.wrapping_sub(val) == crc).then_some(val)
}

fn we_pack_stage(dpi: u16, flags: u8) -> Option<[u8; 4]> {
    if !(WE_DPI_MIN..=WE_DPI_MAX).contains(&dpi) || !dpi.is_multiple_of(WE_DPI_STEP) {
        return None;
    }
    let b = (dpi / 50 - 1) as u8;
    let crc = WE_CHECKSUM_TARGET.wrapping_sub(b.wrapping_add(b).wrapping_add(flags));
    Some([b, b, flags, crc])
}

fn we_unpack_stage(bytes: &[u8]) -> Option<(u16, u8)> {
    if bytes.len() < 4 {
        return None;
    }
    let (x, y, f, c) = (bytes[0], bytes[1], bytes[2], bytes[3]);
    if WE_CHECKSUM_TARGET.wrapping_sub(x.wrapping_add(y).wrapping_add(f)) != c {
        return None;
    }
    Some(((u16::from(x) + 1) * 50, f))
}

fn we_read_eeprom(io: &dyn HidIo, addr: u16, len: u8) -> Option<Vec<u8>> {
    let cmd = we_build_cmd(WE_CMD_READ_EEPROM, &[0, (addr >> 8) as u8, (addr & 0xFF) as u8, len]);
    if !io.set_feature(&cmd) {
        return None;
    }
    io.pause(20);
    for _ in 0..4 {
        let rep = io.read(150).or_else(|| io.get_feature(WE_REPORT_NOTIFY))?;
        let d = if rep.first() == Some(&WE_REPORT_NOTIFY) { &rep[1..] } else { &rep[..] };
        if d.len() >= 5 + usize::from(len) && d[0] == WE_CMD_READ_EEPROM && d[1] == 0 && d[3] == (addr & 0xFF) as u8 && d[4] == len {
            return Some(d[5..5 + usize::from(len)].to_vec());
        }
    }
    None
}

fn we_write_eeprom(io: &dyn HidIo, addr: u16, data: &[u8]) -> bool {
    let mut args = vec![0, (addr >> 8) as u8, (addr & 0xFF) as u8, data.len() as u8];
    args.extend_from_slice(data);
    let cmd = we_build_cmd(WE_CMD_WRITE_EEPROM, &args);
    if !io.set_feature(&cmd) {
        return false;
    }
    io.pause(25);
    for _ in 0..4 {
        let Some(rep) = io.read(150).or_else(|| io.get_feature(WE_REPORT_NOTIFY)) else { break };
        let d = if rep.first() == Some(&WE_REPORT_NOTIFY) { &rep[1..] } else { &rep[..] };
        if d.len() >= 2 && d[0] == WE_CMD_WRITE_EEPROM && d[1] == 0 {
            return true;
        }
    }
    false
}

fn we_read_dpi_state(io: &dyn HidIo) -> Option<DpiState> {
    let hdr = we_read_eeprom(io, 0x00, 6)?;
    let count = usize::from(we_unpack_scalar(hdr[2], hdr[3])?).clamp(1, 5);
    let active = usize::from(we_unpack_scalar(hdr[4], hdr[5])?);
    let mut vals = Vec::with_capacity(count);
    for i in 0..count {
        let raw = we_read_eeprom(io, 0x0C + (i as u16) * 4, 4)?;
        vals.push(we_unpack_stage(&raw)?.0);
    }
    make_dpi_state(&vals, active)
}

pub struct EggWeDriver;
pub static WE_DRIVER: EggWeDriver = EggWeDriver;

impl FamilyDriver for EggWeDriver {
    fn id(&self) -> &'static str {
        FAMILY_WE
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == EGG_VID && we_model(coll.pid).is_some() && matches!(coll.usage_page, 0xFF02 | 0xFF01) && coll.feat_len() >= 16
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let (model, receiver) = we_model(coll.pid)?;
        let dpi = we_read_dpi_state(io)?;
        let caps = MouseCaps {
            family: FAMILY_WE.into(),
            model: model.into(),
            connection: if receiver { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((WE_DPI_MIN, WE_DPI_MAX, WE_DPI_STEP)),
            dpi_writable: true,
            polling_rates: WE_POLLING_RATES.to_vec(),
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 5,
            lift_off_levels: vec![2, 3], // Medium / High
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: Some(dpi), battery: None })
    }

    fn change_dpi(&self, _coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let cur = we_read_dpi_state(io)?;
        let mut vals: Vec<u16> = cur.stages.iter().map(|s| s.1).collect();
        let mut active = cur.active;
        if !apply_stage_change(&mut vals, &mut active, change, WE_DPI_MIN, WE_DPI_MAX, WE_DPI_STEP, 5) {
            return None;
        }
        if !we_write_eeprom(io, 0x02, &we_scalar_pair(vals.len() as u8))
            || !we_write_eeprom(io, 0x04, &we_scalar_pair(active as u8))
        {
            return None;
        }
        for (i, &dpi) in vals.iter().enumerate() {
            let packed = we_pack_stage(dpi, 0)?;
            if !we_write_eeprom(io, 0x0C + (i as u16) * 4, &packed) {
                return None;
            }
        }
        we_read_dpi_state(io).filter(|s| s.stages.len() == vals.len())
    }

    fn select_dpi_stage(&self, _coll: &HidColl, io: &dyn HidIo, slot: usize) -> Option<DpiState> {
        let cur = we_read_dpi_state(io)?;
        if slot >= cur.stages.len() {
            return None;
        }
        if !we_write_eeprom(io, 0x04, &we_scalar_pair(slot as u8)) {
            return None;
        }
        we_read_dpi_state(io).filter(|s| s.active == slot)
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(hz) = requested {
            let div = match hz {
                1000 => 1u8,
                500 => 2,
                250 => 4,
                125 => 8,
                _ => return None,
            };
            if !we_write_eeprom(io, 0x00, &we_scalar_pair(div)) {
                return None;
            }
        }
        let raw = we_read_eeprom(io, 0x00, 2)?;
        let div = we_unpack_scalar(raw[0], raw[1])?;
        let hz = match div {
            1 => 1000,
            2 => 500,
            4 => 250,
            8 => 125,
            _ => return None,
        };
        requested.is_none_or(|r| r == hz).then_some(hz)
    }

    fn lift_off(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(lvl) = requested {
            let raw = match lvl {
                2 => 1u8, // Medium
                3 => 2u8, // High
                _ => return None,
            };
            if !we_write_eeprom(io, 0x0A, &we_scalar_pair(raw)) {
                return None;
            }
        }
        let raw = we_read_eeprom(io, 0x0A, 2)?;
        let got = match we_unpack_scalar(raw[0], raw[1])? {
            1 => 2,
            2 => 3,
            _ => return None,
        };
        requested.is_none_or(|r| r == got).then_some(got)
    }
}

// ---------------------------------------------------------------------------
// 3. Endgame Gear OT (XM1r / OP1 / OP1 RGB) — 64B feature on 0xFFA1:0x00A5
// ---------------------------------------------------------------------------

pub const FAMILY_OT: &str = "endgame-ot";
const OT_USAGE_PAGE: u16 = 0xFFA1;
const OT_USAGE: u16 = 0x00A5;
const OT_PACKET_SIZE: usize = 64;
const OT_COM_QUERY_PROFILE: u8 = 13;
const OT_COM_SET_PASSWD: u8 = 19;
const OT_COM_ACK: u8 = 20;
const OT_COM_RESPONSE: u8 = 21;
const OT_COM_SAVE_SETTINGS: u8 = 36;
const OT_COM_QUERY_PROFILE_DATA: u8 = 51;
const OT_COM_SET_PROFILE_DATA: u8 = 52;
const OT_PASSWD: &[u8; 32] = b"GEGJGYIKDCGBE9DWDKB27EAA7K9Z5J1P";
const OT_POLLING_RATES: &[u16] = &[125, 250, 500, 1000];

fn ot_model(pid: u16) -> Option<(&'static str, u16)> {
    Some(match pid {
        0x1903 => ("Endgame Gear XM1r", 19_000),
        0x1905 => ("Endgame Gear OP1 RGB", 26_000),
        0x1906 => ("Endgame Gear OP1", 26_000),
        _ => return None,
    })
}

fn ot_exchange(io: &dyn HidIo, pkt: &[u8; OT_PACKET_SIZE], expect_data: bool) -> Option<Vec<u8>> {
    if !io.set_feature(pkt) {
        return None;
    }
    io.pause(20);
    for _ in 0..6 {
        let Some(raw) = io.get_feature(0) else { continue };
        let off = usize::from(raw.len() > OT_PACKET_SIZE && raw[0] == 0);
        if raw.len() < off + 3 {
            continue;
        }
        let com = raw[off + 1];
        if expect_data {
            if com != 0 && com != OT_COM_ACK {
                return Some(raw[off..].to_vec());
            }
        } else if com == OT_COM_ACK || com == OT_COM_RESPONSE {
            return Some(raw[off..].to_vec());
        }
    }
    None
}

fn ot_start_session(io: &dyn HidIo) {
    let mut pkt = [0u8; OT_PACKET_SIZE];
    pkt[1] = OT_COM_SET_PASSWD;
    pkt[3..35].copy_from_slice(OT_PASSWD);
    let _ = ot_exchange(io, &pkt, false);
}

fn ot_read_main_block(io: &dyn HidIo) -> Option<Vec<u8>> {
    ot_start_session(io);
    let mut q = [0u8; OT_PACKET_SIZE];
    q[1] = OT_COM_QUERY_PROFILE_DATA;
    q[2] = 0; // block 0 = main (first 56 bytes include cpi[4], cpiIndex, pollrateIndex, pollRates[3], dcuThreshold)
    let rep = ot_exchange(io, &q, true)?;
    (rep.len() >= 3 + 28).then(|| rep[3..].to_vec())
}

fn ot_write_main_block(io: &dyn HidIo, block: &[u8]) -> bool {
    let mut pkt = [0u8; OT_PACKET_SIZE];
    pkt[1] = OT_COM_SET_PROFILE_DATA;
    pkt[2] = 0;
    let n = block.len().min(OT_PACKET_SIZE - 3);
    pkt[3..3 + n].copy_from_slice(&block[..n]);
    if ot_exchange(io, &pkt, false).is_none() {
        return false;
    }
    let mut save = [0u8; OT_PACKET_SIZE];
    save[1] = OT_COM_SAVE_SETTINGS;
    let _ = ot_exchange(io, &save, false);
    true
}

fn ot_dpi_from_block(b: &[u8]) -> Option<DpiState> {
    if b.len() < 18 {
        return None;
    }
    let mut vals = Vec::with_capacity(4);
    for i in 0..4 {
        let v = u16::from_le_bytes([b[4 + i * 2], b[5 + i * 2]]);
        if v > 0 {
            vals.push(v);
        }
    }
    make_dpi_state(&vals, usize::from(b[16]))
}

pub struct EggOtDriver;
pub static OT_DRIVER: EggOtDriver = EggOtDriver;

impl FamilyDriver for EggOtDriver {
    fn id(&self) -> &'static str {
        FAMILY_OT
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == EGG_VID && ot_model(coll.pid).is_some() && coll.usage_page == OT_USAGE_PAGE && coll.usage_id == OT_USAGE && coll.feat_len() >= 64
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let (model, max_cpi) = ot_model(coll.pid)?;
        let _ = OT_COM_QUERY_PROFILE;
        let block = ot_read_main_block(io)?;
        let dpi = ot_dpi_from_block(&block)?;
        let caps = MouseCaps {
            family: FAMILY_OT.into(),
            model: model.into(),
            connection: "USB cable".into(),
            dpi: Some((50, max_cpi, 50)),
            dpi_writable: true,
            polling_rates: OT_POLLING_RATES.to_vec(),
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: vec![1, 3], // 1 mm / 2 mm
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: Some(dpi), battery: None })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let (_, max_cpi) = ot_model(coll.pid)?;
        let StageChange::Set { slot, dpi } = change else { return None };
        if slot >= 4 || !(50..=max_cpi).contains(&dpi) || !dpi.is_multiple_of(50) {
            return None;
        }
        let mut block = ot_read_main_block(io)?;
        block[4 + slot * 2..6 + slot * 2].copy_from_slice(&dpi.to_le_bytes());
        if !ot_write_main_block(io, &block) {
            return None;
        }
        let after = ot_read_main_block(io)?;
        ot_dpi_from_block(&after).filter(|s| s.stages.get(slot).map(|x| x.1) == Some(dpi))
    }

    fn select_dpi_stage(&self, _coll: &HidColl, io: &dyn HidIo, slot: usize) -> Option<DpiState> {
        if slot >= 4 {
            return None;
        }
        let mut block = ot_read_main_block(io)?;
        block[16] = slot as u8;
        if !ot_write_main_block(io, &block) {
            return None;
        }
        let after = ot_read_main_block(io)?;
        ot_dpi_from_block(&after).filter(|s| s.active == slot)
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let mut block = ot_read_main_block(io)?;
        let idx = usize::from(block[17]).min(2);
        if let Some(hz) = requested {
            let code = match hz {
                1000 => 0u8,
                500 => 1,
                250 => 2,
                125 => 3,
                _ => return None,
            };
            block[18 + idx] = code;
            if !ot_write_main_block(io, &block) {
                return None;
            }
            block = ot_read_main_block(io)?;
        }
        let got = match block[18 + idx] {
            0 => 1000,
            1 => 500,
            2 => 250,
            3 => 125,
            _ => return None,
        };
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn lift_off(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let mut block = ot_read_main_block(io)?;
        if let Some(lvl) = requested {
            block[23] = match lvl {
                1 => 1,
                3 => 2,
                _ => return None,
            };
            if !ot_write_main_block(io, &block) {
                return None;
            }
            block = ot_read_main_block(io)?;
        }
        let got = if block[23] <= 1 { 1 } else { 3 };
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
    fn egg_op1_8k_v2_probe_and_writes_simulated() {
        let cfg = Rc::new(RefCell::new(vec![0u8; OP1_CONFIG_SIZE]));
        {
            let mut b = cfg.borrow_mut();
            b[0] = OP1_REPORT_CONFIG;
            b[OFF_POLLING_DIVIDER] = 8; // 1000 Hz
            b[OFF_LOD] = 3; // 1.0 mm -> Medium
            b[OFF_CPI_LEVELS] = 2;
            b[OFF_FIRST_CPI_SPLIT + 1..OFF_FIRST_CPI_SPLIT + 3].copy_from_slice(&800u16.to_le_bytes());
            b[OFF_FIRST_CPI_SPLIT + 3..OFF_FIRST_CPI_SPLIT + 5].copy_from_slice(&800u16.to_le_bytes());
            b[OFF_FIRST_CPI_SPLIT + 6..OFF_FIRST_CPI_SPLIT + 8].copy_from_slice(&1600u16.to_le_bytes());
            b[OFF_FIRST_CPI_SPLIT + 8..OFF_FIRST_CPI_SPLIT + 10].copy_from_slice(&1600u16.to_le_bytes());
        }
        let cfg_c = Rc::clone(&cfg);
        let io = MockHid::new().on_feature(move |req, q| {
            if req[0] == OP1_REPORT_CMD {
                let op = req[1];
                let mut rep = vec![0u8; OP1_CMD_SIZE];
                rep[0] = OP1_REPORT_CMD;
                rep[1] = OP1_STATUS_OK;
                q.push_back(rep);
                if op == OP1_OP_LOAD {
                    q.push_back(cfg_c.borrow().clone());
                }
            } else if req[0] == OP1_REPORT_CONFIG {
                *cfg_c.borrow_mut() = req.to_vec();
            }
        });
        let c = coll(EGG_VID, 0x1978, 0xFF00, 1, 0, 0, 1041);
        assert!(OP1_DRIVER.matches(&c));
        let st = OP1_DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(st.caps.model, "Endgame Gear OP1 8K v2");
        assert_eq!(st.caps.polling_rates, vec![125, 250, 500, 1000, 2000, 4000, 8000]);
        assert_eq!(st.dpi.unwrap().stages, vec![(1, 800), (2, 1600)]);
        assert_eq!(OP1_DRIVER.polling_rate(&c, &io, Some(8000)), Some(8000));
        assert_eq!(OP1_DRIVER.lift_off(&c, &io, Some(1)), Some(1));
        let added = OP1_DRIVER.change_dpi(&c, &io, StageChange::Add(3200)).unwrap();
        assert_eq!(added.stages, vec![(1, 800), (2, 1600), (3, 3200)]);
    }

    #[test]
    fn egg_we_op1we_probe_and_writes_simulated() {
        let mem = Rc::new(RefCell::new(vec![0u8; 64]));
        {
            let mut m = mem.borrow_mut();
            m[0..2].copy_from_slice(&we_scalar_pair(1)); // 1000 Hz
            m[2..4].copy_from_slice(&we_scalar_pair(2)); // 2 stages
            m[4..6].copy_from_slice(&we_scalar_pair(1)); // active stage 1
            m[0x0A..0x0C].copy_from_slice(&we_scalar_pair(1)); // LOD Medium
            m[0x0C..0x10].copy_from_slice(&we_pack_stage(400, 0).unwrap());
            m[0x10..0x14].copy_from_slice(&we_pack_stage(800, 0).unwrap());
        }
        let mem_c = Rc::clone(&mem);
        let io = MockHid::new().on_feature(move |req, q| {
            let mut m = mem_c.borrow_mut();
            let cmd = req[1];
            let addr = usize::from(req[4]);
            let len = usize::from(req[5]);
            let mut rep = vec![0u8; 17];
            rep[0] = WE_REPORT_NOTIFY;
            rep[1] = cmd;
            rep[2] = 0; // OK
            if cmd == WE_CMD_READ_EEPROM {
                rep[4] = addr as u8;
                rep[5] = len as u8;
                rep[6..6 + len].copy_from_slice(&m[addr..addr + len]);
            } else if cmd == WE_CMD_WRITE_EEPROM {
                m[addr..addr + len].copy_from_slice(&req[6..6 + len]);
            }
            q.push_back(rep);
        });
        let c = coll(EGG_VID, 0x1961, 0xFF02, 1, 17, 0, 17);
        assert!(WE_DRIVER.matches(&c));
        let st = WE_DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(st.caps.model, "Endgame Gear OP1we");
        assert_eq!(st.caps.connection, "2.4 GHz receiver");
        assert_eq!(st.dpi.unwrap().stages, vec![(1, 400), (2, 800)]);
        assert_eq!(WE_DRIVER.polling_rate(&c, &io, Some(500)), Some(500));
        assert_eq!(WE_DRIVER.lift_off(&c, &io, Some(3)), Some(3));
        let edited = WE_DRIVER.change_dpi(&c, &io, StageChange::Set { slot: 1, dpi: 1600 }).unwrap();
        assert_eq!(edited.stages[1], (2, 1600));
    }

    #[test]
    fn egg_ot_xm1r_probe_and_writes_simulated() {
        let blk = Rc::new(RefCell::new(vec![0u8; 61]));
        {
            let mut b = blk.borrow_mut();
            b[4..6].copy_from_slice(&400u16.to_le_bytes());
            b[6..8].copy_from_slice(&800u16.to_le_bytes());
            b[8..10].copy_from_slice(&1600u16.to_le_bytes());
            b[10..12].copy_from_slice(&3200u16.to_le_bytes());
            b[16] = 1; // active 800
            b[17] = 0; // poll idx 0
            b[18] = 0; // 1000 Hz
            b[23] = 1; // LOD 1 mm
        }
        let blk_c = Rc::clone(&blk);
        let io = MockHid::new().on_feature(move |req, q| {
            let mut b = blk_c.borrow_mut();
            let com = req[1];
            let mut rep = vec![0u8; OT_PACKET_SIZE];
            match com {
                OT_COM_SET_PASSWD | OT_COM_SAVE_SETTINGS => rep[1] = OT_COM_ACK,
                OT_COM_QUERY_PROFILE_DATA => {
                    rep[1] = OT_COM_RESPONSE;
                    rep[3..].copy_from_slice(&b[..]);
                }
                OT_COM_SET_PROFILE_DATA => {
                    b.copy_from_slice(&req[3..]);
                    rep[1] = OT_COM_ACK;
                }
                _ => rep[1] = OT_COM_ACK,
            }
            q.push_back(rep);
        });
        let c = coll(EGG_VID, 0x1903, OT_USAGE_PAGE, OT_USAGE, 0, 0, 64);
        assert!(OT_DRIVER.matches(&c));
        let st = OT_DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(st.caps.model, "Endgame Gear XM1r");
        assert_eq!(st.dpi.unwrap().active, 1);
        assert_eq!(OT_DRIVER.polling_rate(&c, &io, Some(500)), Some(500));
        assert_eq!(OT_DRIVER.lift_off(&c, &io, Some(3)), Some(3));
        assert_eq!(OT_DRIVER.select_dpi_stage(&c, &io, 2).unwrap().active, 2);
    }
}
