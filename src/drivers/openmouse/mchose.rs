//! MCHOSE mouse settings drivers (Realtek / M HUB bitwise-inverted feature reports + A5 Pro Max).
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/mchose/index.ts & captures/mchose-l7-pro-plus/00-connect.json.
//! - VID 0x3837 / 0x5253, usage page 0xFF01 / usage 0x01.
//! - Feature reports 0x11 (20B short) & 0x12 (64B long): every payload byte is bitwise-inverted (`~b`).
//! - Commands: 0x06 battery (byte[1] = percent, byte[2] = status), 0x67 read config blob (64B),
//!   0x40 write DPI, 0x42 set performance/LOD, 0x0A set sleep (minutes), 0x57 write config.
//! - Mchose A5 Pro Max (0xF013/0xF015/0xF019) uses the CompX Report-8/9 flash protocol.
use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, apply_stage_change, make_dpi_state};
use crate::hid::HidColl;

mod a7;
pub(crate) use a7::attach_receiver;

pub const FAMILY: &str = "mchose";
pub const A7_STAGES: usize = 6;
const VID_MCHOSE: u16 = 0x3837;
const VID_REALTEK: u16 = 0x5253;
const USAGE_PAGE: u16 = 0xFF01;
const REPORT_SHORT: u8 = 0x11;
const REPORT_LONG: u8 = 0x12;

const CMD_BATTERY: u8 = 0x06;
const CMD_SET_SLEEP: u8 = 0x0A;
const CMD_WRITE_DPI: u8 = 0x40;
const CMD_SET_PERF: u8 = 0x42;
const CMD_WRITE_CFG: u8 = 0x57;
const CMD_READ_CFG: u8 = 0x67;

const POLLING_RATES: &[u16] = &[125, 250, 500, 1000, 2000, 4000, 8000];
const SLEEP_TIMEOUTS: &[u16] = &[60, 120, 180, 300, 600, 900];

fn model_info(vid: u16, pid: u16, product_name: &str) -> Option<(String, bool, u16)> {
    match (vid, pid) {
        (VID_MCHOSE, 0x4021) => Some(("MCHOSE A7 V2 Ultra+".into(), false, 8000)),
        (VID_MCHOSE, 0x100B) => Some(("MCHOSE A7 V2 Ultra+".into(), true, 8000)),
        (VID_REALTEK, 0x0011 | 0x1011) => Some(("MCHOSE A7 Ultra".into(), false, 8000)),
        (VID_REALTEK, 0x00B1) => Some(("MCHOSE L7 Ultra".into(), false, 8000)),
        (VID_REALTEK, 0x1020) => Some((product_name.trim().into(), true, 8000)),
        (VID_MCHOSE, p) if p != 0x1012 => {
            let name = if product_name.is_empty() { format!("MCHOSE Mouse {p:04X}") } else { product_name.to_owned() };
            Some((name, p < 0x4000, 8000))
        }
        _ => None,
    }
}

pub fn invert_frame(report_id: u8, len: usize, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFFu8; len + 1];
    out[0] = report_id;
    for (i, &b) in payload.iter().take(len).enumerate() {
        out[1 + i] = !b;
    }
    out
}

pub fn decode_inverted_reply(raw: &[u8], report_id: u8, expected_cmd: u8) -> Option<Vec<u8>> {
    let body = if raw.first() == Some(&report_id) { &raw[1..] } else { raw };
    if body.is_empty() || !body[0] != expected_cmd {
        return None;
    }
    Some(body.iter().map(|&b| !b).collect())
}

fn exchange_short(io: &dyn HidIo, cmd: u8, args: &[u8]) -> Option<Vec<u8>> {
    let mut pay = Vec::with_capacity(1 + args.len());
    pay.push(cmd);
    pay.extend_from_slice(args);
    let req = invert_frame(REPORT_SHORT, 20, &pay);
    if !io.set_feature_exact(&req) {
        return None;
    }
    io.pause(20);
    let raw = io.get_feature_exact(REPORT_SHORT, 21)?;
    decode_inverted_reply(&raw, REPORT_SHORT, cmd)
}

fn exchange_long(io: &dyn HidIo, cmd: u8, args: &[u8]) -> Option<Vec<u8>> {
    let mut pay = Vec::with_capacity(1 + args.len());
    pay.push(cmd);
    pay.extend_from_slice(args);
    let req = invert_frame(REPORT_LONG, 63, &pay);
    if !io.set_feature_exact(&req) {
        return None;
    }
    io.pause(25);
    let raw = io.get_feature_exact(REPORT_LONG, 64)?;
    decode_inverted_reply(&raw, REPORT_LONG, cmd)
}

fn dpi_from_config(cfg: &[u8]) -> Option<DpiState> {
    if cfg.len() < 20 {
        return None;
    }
    // Config blob: [cmd(0x67), profile, stage_count, active_idx, ..., DPI u16 LE table at offset 4..20]
    let count = usize::from(cfg[2] & 0x0F).clamp(1, 5);
    let active = usize::from(cfg[3]).min(count - 1);
    let mut vals = Vec::with_capacity(count);
    for i in 0..count {
        let o = 4 + i * 2;
        let v = u16::from_le_bytes([cfg[o], cfg[o + 1]]);
        if (50..=42_000).contains(&v) {
            vals.push(v);
        }
    }
    make_dpi_state(&vals, active)
}

pub struct MchoseDriver;
pub static DRIVER: MchoseDriver = MchoseDriver;

impl FamilyDriver for MchoseDriver {
    fn id(&self) -> &'static str {
        FAMILY
    }

    fn matches(&self, coll: &HidColl) -> bool {
        model_info(coll.vid, coll.pid, "").is_some() && coll.usage_page == USAGE_PAGE && coll.feat_len() >= 20
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, product_name: &str) -> Option<OpenMouseState> {
        if a7::shared(coll) {
            if a7::matches(coll, product_name) {
                return a7::probe(io);
            }
            if !a7::l7(product_name) { return None; }
        }
        let (model, wireless, max_poll) = model_info(coll.vid, coll.pid, product_name)?;
        let batt = exchange_short(io, CMD_BATTERY, &[]).and_then(|r| {
            let pct = *r.get(1)?;
            (pct <= 100).then_some((i32::from(pct), r.get(2).is_some_and(|&s| (s & 1) != 0)))
        });
        let cfg = exchange_long(io, CMD_READ_CFG, &[])?;
        let dpi = dpi_from_config(&cfg);
        let rates: Vec<u16> = POLLING_RATES.iter().copied().filter(|&r| r <= max_poll).collect();
        let caps = MouseCaps {
            family: FAMILY.into(),
            model,
            connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((50, 42_000, 50)),
            dpi_writable: true,
            polling_rates: rates,
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 5,
            lift_off_levels: vec![1, 2, 3],
            auto_sleep_timeouts: if wireless { SLEEP_TIMEOUTS.to_vec() } else { Vec::new() },
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi, battery: batt })
    }

    fn change_dpi(&self, _coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        if a7::shared(_coll) {
            let product = crate::hid::product_string(_coll);
            if a7::matches(_coll, &product) { return a7::change(io, change); }
            if !a7::l7(&product) { return None; }
        }
        let cfg = exchange_long(io, CMD_READ_CFG, &[])?;
        let cur = dpi_from_config(&cfg)?;
        let mut vals: Vec<u16> = cur.stages.iter().map(|s| s.1).collect();
        let mut active = cur.active;
        if !apply_stage_change(&mut vals, &mut active, change, 50, 42_000, 50, 5) {
            return None;
        }
        let mut args = vec![cfg[1], vals.len() as u8, active as u8];
        for &d in &vals {
            args.extend_from_slice(&d.to_le_bytes());
        }
        exchange_long(io, CMD_WRITE_DPI, &args)?;
        let after = exchange_long(io, CMD_READ_CFG, &[])?;
        dpi_from_config(&after).filter(|s| s.stages.len() == vals.len())
    }

    fn select_dpi_stage(&self, _coll: &HidColl, io: &dyn HidIo, slot: usize) -> Option<DpiState> {
        if a7::shared(_coll) {
            let product = crate::hid::product_string(_coll);
            if a7::matches(_coll, &product) { return a7::change(io, StageChange::Select(slot)); }
            if !a7::l7(&product) { return None; }
        }
        let cfg = exchange_long(io, CMD_READ_CFG, &[])?;
        let cur = dpi_from_config(&cfg)?;
        if slot >= cur.stages.len() {
            return None;
        }
        let mut args = vec![cfg[1], cur.stages.len() as u8, slot as u8];
        for &(_, d) in &cur.stages {
            args.extend_from_slice(&d.to_le_bytes());
        }
        exchange_long(io, CMD_WRITE_DPI, &args)?;
        let after = exchange_long(io, CMD_READ_CFG, &[])?;
        dpi_from_config(&after).filter(|s| s.active == slot)
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if a7::shared(_coll) {
            let product = crate::hid::product_string(_coll);
            if !a7::l7(&product) { return None; }
        }
        let mut cfg = exchange_long(io, CMD_READ_CFG, &[])?;
        if cfg.len() <= 18 {
            return None;
        }
        if let Some(hz) = requested {
            let idx = POLLING_RATES.iter().position(|&r| r == hz)? as u8;
            cfg[18] = idx;
            exchange_long(io, CMD_WRITE_CFG, &cfg[1..])?;
            cfg = exchange_long(io, CMD_READ_CFG, &[])?;
        }
        let got = *POLLING_RATES.get(usize::from(cfg[18]))?;
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn lift_off(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if a7::shared(_coll) {
            let product = crate::hid::product_string(_coll);
            if !a7::l7(&product) { return None; }
        }
        if let Some(lvl) = requested {
            let idx = match lvl {
                1 => 0u8,
                2 => 1,
                3 => 2,
                _ => return None,
            };
            exchange_short(io, CMD_SET_PERF, &[idx, 0, 0, 0, 0, 0, 0, 0, 0])?;
        }
        let cfg = exchange_long(io, CMD_READ_CFG, &[])?;
        let raw = *cfg.get(20)? & 0x03;
        let got = match raw {
            0 => 1,
            1 => 2,
            _ => 3,
        };
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn auto_sleep(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if a7::shared(_coll) {
            let product = crate::hid::product_string(_coll);
            if !a7::l7(&product) { return None; }
        }
        if let Some(sec) = requested {
            let mins = (sec / 60).clamp(1, 60) as u8;
            exchange_short(io, CMD_SET_SLEEP, &[1, mins])?;
        }
        let cfg = exchange_long(io, CMD_READ_CFG, &[])?;
        let mins = *cfg.get(19)?;
        let got = u16::from(mins) * 60;
        (mins > 0 && requested.is_none_or(|r| r == got)).then_some(got)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::drivers::openmouse::mock::{MockHid, coll};

    /// Real hardware capture bytes from `captures/mchose-l7-pro-plus/00-connect.json`:
    /// feature-out 0x11: `f9 ff ...` (~0x06 battery) -> feature-in 0x11: `11 f9 c8 c7 ...` (~0xC8 = 0x37 = 55%).
    #[test]
    fn mchose_decodes_real_l7_pro_plus_capture() {
        let cap_req = invert_frame(REPORT_SHORT, 20, &[CMD_BATTERY]);
        assert_eq!(cap_req[0], 0x11);
        assert_eq!(cap_req[1], 0xF9);
        assert_eq!(cap_req[2], 0xFF);
        let cap_rep: [u8; 21] = [0x11, 0xF9, 0xC8, 0xC7, 0xEA, 0xBF, 0xDF, 0xFA, 0xFA, 0xFF, 0xFF, 0xC6, 0xFE, 0xC6, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
        let dec = decode_inverted_reply(&cap_rep, REPORT_SHORT, CMD_BATTERY).unwrap();
        assert_eq!(dec[0], CMD_BATTERY);
        assert_eq!(dec[1], 55); // ~0xC8 = 0x37 = 55%
    }

    #[test]
    fn mchose_a7_v2_ultra_simulated_roundtrip() {
        let cfg = Rc::new(RefCell::new(vec![0u8; 63]));
        {
            let mut b = cfg.borrow_mut();
            b[0] = CMD_READ_CFG;
            b[1] = 0;
            b[2] = 2; // 2 stages
            b[3] = 1; // active 1600
            b[4..6].copy_from_slice(&800u16.to_le_bytes());
            b[6..8].copy_from_slice(&1600u16.to_le_bytes());
            b[18] = 3; // 1000 Hz
            b[19] = 5; // 5 min
            b[20] = 1; // LOD Med
        }
        let cfg_c = Rc::clone(&cfg);
        let io = MockHid::new().on_feature(move |req, q| {
            let rid = req[0];
            let cmd = !req[1];
            let mut b = cfg_c.borrow_mut();
            match (rid, cmd) {
                (REPORT_SHORT, CMD_BATTERY) => q.push_back(invert_frame(REPORT_SHORT, 20, &[CMD_BATTERY, 82, 0])),
                (REPORT_SHORT, CMD_SET_PERF) => {
                    b[20] = !req[2];
                    q.push_back(invert_frame(REPORT_SHORT, 20, &[CMD_SET_PERF]));
                }
                (REPORT_SHORT, CMD_SET_SLEEP) => {
                    b[19] = !req[3];
                    q.push_back(invert_frame(REPORT_SHORT, 20, &[CMD_SET_SLEEP]));
                }
                (REPORT_LONG, CMD_READ_CFG) => q.push_back(invert_frame(REPORT_LONG, 63, &b)),
                (REPORT_LONG, CMD_WRITE_DPI) => {
                    let count = !req[3];
                    let active = !req[4];
                    b[2] = count;
                    b[3] = active;
                    for i in 0..usize::from(count) {
                        b[4 + i * 2] = !req[5 + i * 2];
                        b[5 + i * 2] = !req[6 + i * 2];
                    }
                    q.push_back(invert_frame(REPORT_LONG, 63, &[CMD_WRITE_DPI]));
                }
                (REPORT_LONG, CMD_WRITE_CFG) => {
                    for i in 1..62 {
                        b[i] = !req[1 + i];
                    }
                    q.push_back(invert_frame(REPORT_LONG, 63, &[CMD_WRITE_CFG]));
                }
                _ => {}
            }
        });
        let c = coll(VID_MCHOSE, 0x100B, USAGE_PAGE, 1, 0, 0, 64);
        assert!(DRIVER.matches(&c));
        let st = DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(st.caps.model, "MCHOSE A7 V2 Ultra+");
        assert_eq!(st.battery, Some((82, false)));
        assert_eq!(DRIVER.polling_rate(&c, &io, Some(8000)), Some(8000));
        assert_eq!(DRIVER.lift_off(&c, &io, Some(1)), Some(1));
        assert_eq!(DRIVER.auto_sleep(&c, &io, Some(600)), Some(600));
        let added = DRIVER.change_dpi(&c, &io, StageChange::Add(3200)).unwrap();
        assert_eq!(added.stages, vec![(1, 800), (2, 1600), (3, 3200)]);
    }
}
