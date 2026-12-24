//! Specialized Pulsar (XS-1 & Pro) and ATK Bitmouse (ATK ZERO) mouse settings drivers.
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/pulsar/index.ts, src/drivers/pulsar/pulsar-{xs1,pro}-hid.ts,
//! and src/bitmouse/index.ts.
//! - Pulsar XS-1 (VID 0x3710, PIDs 0x3404/0x3409/0x3410/0x5402/0x5403/0x5406): feature report
//!   on 0xFFFF:0x01. Commands: DPI [0x05,0x82/0x02,0x05], stage [0x05,0x81/0x01,0x02],
//!   LOD [0x07,0x82/0x02,0x03] (0x07=Low/0x0A=Med/0x14=High), battery [0x08,0x81,0x01],
//!   polling [0x08,0x85/0x05,0x03].
//! - Pulsar Pro (VID 0x3710, PIDs 0x5405/0x7401): 64B report 0, commands 0xB1 DPI, 0xB2 polling,
//!   0xB3 LOD, 0xB4 battery.
//! - ATK Bitmouse (VID 0x373B, PIDs 0x1154/0x1155 ATK ZERO): 63B report 0x08
//!   `[csum, 0x72, paramLen, sn, target, cmdId, cmdLen, payload...]`.
use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, make_dpi_state};
use crate::hid::HidColl;

// ---------------------------------------------------------------------------
// 1. Pulsar XS-1 (X3 Medium, X2A v3, CrazyLight 8K, 8K Dongle)
// ---------------------------------------------------------------------------

pub const FAMILY_XS1: &str = "pulsar-xs1";
const PULSAR_VID: u16 = 0x3710;

fn xs1_info(pid: u16) -> Option<(&'static str, bool, u16)> {
    Some(match pid {
        0x3404 => ("Pulsar X2A v3", false, 1000),
        0x3409 => ("Pulsar X3 Medium", false, 1000),
        0x3410 => ("Pulsar X3", false, 1000),
        0x5402 => ("Pulsar X3 Medium", true, 1000),
        0x5403 => ("Pulsar X3 Medium (8K)", true, 8000),
        0x5406 => ("Pulsar CrazyLight (8K)", true, 8000),
        _ => return None,
    })
}

fn xs1_exchange(io: &dyn HidIo, cmd: &[u8]) -> Option<Vec<u8>> {
    let mut pkt = [0u8; 65];
    pkt[0] = 0x00;
    let n = cmd.len().min(64);
    pkt[1..1 + n].copy_from_slice(&cmd[..n]);
    if !io.set_feature(&pkt) {
        return None;
    }
    io.pause(20);
    let raw = io.get_feature(0)?;
    let d = if raw.len() >= 65 && raw[0] == 0 { &raw[1..] } else { &raw[..] };
    (d.len() >= 10).then(|| d.to_vec())
}

pub struct PulsarXs1Driver;
pub static XS1_DRIVER: PulsarXs1Driver = PulsarXs1Driver;

impl FamilyDriver for PulsarXs1Driver {
    fn id(&self) -> &'static str {
        FAMILY_XS1
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == PULSAR_VID && xs1_info(coll.pid).is_some() && coll.usage_page == 0xFFFF && coll.feat_len() >= 64
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let (model, wireless, max_poll) = xs1_info(coll.pid)?;
        let dpi_rep = xs1_exchange(io, &[0x05, 0x82, 0x05])?;
        let dpi_val = u16::from_le_bytes([dpi_rep[7], dpi_rep[8]]);
        if !(50..=32_000).contains(&dpi_val) {
            return None;
        }
        let battery = xs1_exchange(io, &[0x08, 0x81, 0x01]).and_then(|r| {
            let pct = r[7];
            (pct <= 100).then_some((i32::from(pct), r[8] != 0))
        });
        let rates: Vec<u16> = [125, 250, 500, 1000, 2000, 4000, 8000].into_iter().filter(|&r| r <= max_poll).collect();
        let caps = MouseCaps {
            family: FAMILY_XS1.into(),
            model: model.into(),
            connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((50, 32_000, 10)),
            dpi_writable: true,
            polling_rates: rates,
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: vec![1, 2, 3], // 0.7 / 1.0 / 2.0 mm
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: make_dpi_state(&[dpi_val], 0), battery })
    }

    fn change_dpi(&self, _coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let StageChange::Set { slot: 0, dpi } = change else { return None };
        if !(50..=32_000).contains(&dpi) || !dpi.is_multiple_of(10) {
            return None;
        }
        let [lo, hi] = dpi.to_le_bytes();
        xs1_exchange(io, &[0x05, 0x02, 0x05, 0, 0, 1, lo, hi, lo, hi])?;
        let rep = xs1_exchange(io, &[0x05, 0x82, 0x05])?;
        let got = u16::from_le_bytes([rep[7], rep[8]]);
        (got == dpi).then(|| make_dpi_state(&[got], 0))?
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let (_, _, max_poll) = xs1_info(coll.pid)?;
        if let Some(hz) = requested {
            if hz > max_poll {
                return None;
            }
            let code = match hz {
                125 => 8u8,
                250 => 4,
                500 => 2,
                1000 => 1,
                2000 => 0x10,
                4000 => 0x20,
                8000 => 0x40,
                _ => return None,
            };
            xs1_exchange(io, &[0x08, 0x05, 0x03, 0, 0, 1, code])?;
        }
        let rep = xs1_exchange(io, &[0x08, 0x85, 0x03])?;
        let got = match rep[7] {
            8 => 125,
            4 => 250,
            2 => 500,
            1 => 1000,
            0x10 => 2000,
            0x20 => 4000,
            0x40 => 8000,
            _ => return None,
        };
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn lift_off(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(lvl) = requested {
            let wire = match lvl {
                1 => 0x07u8,
                2 => 0x0A,
                3 => 0x14,
                _ => return None,
            };
            xs1_exchange(io, &[0x07, 0x02, 0x03, 0, 0, 1, 0x02, wire])?;
        }
        let rep = xs1_exchange(io, &[0x07, 0x82, 0x03])?;
        let got = match rep[7] {
            0x07 => 1,
            0x0A => 2,
            0x14 => 3,
            _ => return None,
        };
        requested.is_none_or(|r| r == got).then_some(got)
    }
}

// ---------------------------------------------------------------------------
// 2. ATK Bitmouse (ATK ZERO: 0x373B:0x1154 wired, 0x1155 receiver)
// ---------------------------------------------------------------------------

pub const FAMILY_BITMOUSE: &str = "atk-bitmouse";
const ATK_VID: u16 = 0x373B;
const BM_REPORT_ID: u8 = 0x08;
const BM_CMD_CODE: u8 = 0x72;
const BM_CMD_SET_RATE: u8 = 1;
const BM_CMD_SET_DPI: u8 = 2;
const BM_CMD_SET_LOD: u8 = 3;
const BM_CMD_GET_BATT: u8 = 6;
const BM_CMD_GET_CFG: u8 = 7;
const BM_CMD_SET_SLEEP: u8 = 21;

pub fn bitmouse_encode(target: u8, cmd_id: u8, param_len: u8, cmd_len: u8, payload: &[u8]) -> [u8; 64] {
    let mut pkt = [0u8; 64]; // pkt[0] = report ID 0x08, pkt[1..64] = 63B frame
    pkt[0] = BM_REPORT_ID;
    pkt[2] = BM_CMD_CODE;
    pkt[3] = param_len;
    pkt[4] = 0;
    pkt[5] = target;
    pkt[6] = cmd_id;
    pkt[7] = cmd_len;
    let n = payload.len().min(56);
    pkt[8..8 + n].copy_from_slice(&payload[..n]);
    let csum: u8 = pkt[2..64].iter().fold(0u8, |a, &b| a.wrapping_add(b));
    pkt[1] = csum;
    pkt
}

fn bitmouse_exchange(io: &dyn HidIo, target: u8, cmd_id: u8, param_len: u8, cmd_len: u8, payload: &[u8]) -> Option<Vec<u8>> {
    let req = bitmouse_encode(target, cmd_id, param_len, cmd_len, payload);
    io.flush();
    if !io.write(&req) {
        return None;
    }
    for _ in 0..5 {
        let rep = io.read(150)?;
        let d = if rep.first() == Some(&BM_REPORT_ID) { &rep[1..] } else { &rep[..] };
        if d.len() >= 6 && d[0] == BM_CMD_CODE && d[4] == cmd_id {
            if d[1] == 0xFF {
                return None;
            }
            let rlen = usize::from(d[5]).min(d.len() - 6);
            return Some(d[6..6 + rlen].to_vec());
        }
    }
    None
}

fn bm_target(pid: u16) -> u8 {
    u8::from(pid == 0x1155)
}

fn bm_rate_from_code(c: u8) -> Option<u16> {
    match c {
        0 => Some(1000),
        1 => Some(500),
        2 => Some(250),
        3 => Some(125),
        4 => Some(8000),
        5 => Some(4000),
        6 => Some(2000),
        _ => None,
    }
}

fn bm_rate_to_code(hz: u16) -> Option<u8> {
    match hz {
        1000 => Some(0),
        500 => Some(1),
        250 => Some(2),
        125 => Some(3),
        8000 => Some(4),
        4000 => Some(5),
        2000 => Some(6),
        _ => None,
    }
}

pub struct AtkBitmouseDriver;
pub static BITMOUSE_DRIVER: AtkBitmouseDriver = AtkBitmouseDriver;

impl FamilyDriver for AtkBitmouseDriver {
    fn id(&self) -> &'static str {
        FAMILY_BITMOUSE
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == ATK_VID && matches!(coll.pid, 0x1154 | 0x1155) && coll.in_len() >= 63 && coll.out_len() >= 63
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let tgt = bm_target(coll.pid);
        let cfg = bitmouse_exchange(io, tgt, BM_CMD_GET_CFG, 19, 17, &[])?;
        if cfg.len() < 4 {
            return None;
        }
        let dpi_val = u16::from_le_bytes([cfg[0], cfg[1]]).clamp(50, 42_000);
        let battery = bitmouse_exchange(io, tgt, BM_CMD_GET_BATT, 2, 1, &[]).and_then(|b| {
            let pct = *b.first()?;
            (pct <= 100).then_some((i32::from(pct), false))
        });
        let wireless = coll.pid == 0x1155;
        let caps = MouseCaps {
            family: FAMILY_BITMOUSE.into(),
            model: "ATK ZERO".into(),
            connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((50, 42_000, 50)),
            dpi_writable: true,
            polling_rates: vec![125, 250, 500, 1000, 2000, 4000, 8000],
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: vec![1, 2, 3],
            auto_sleep_timeouts: if wireless { vec![30, 60, 120, 300, 600] } else { Vec::new() },
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: make_dpi_state(&[dpi_val], 0), battery })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let StageChange::Set { slot: 0, dpi } = change else { return None };
        if !(50..=42_000).contains(&dpi) || !dpi.is_multiple_of(50) {
            return None;
        }
        let tgt = bm_target(coll.pid);
        let [lo, hi] = dpi.to_le_bytes();
        bitmouse_exchange(io, tgt, BM_CMD_SET_DPI, 12, 10, &[0, lo, hi, lo, hi, 0, 0, 0, 0, 0])?;
        let cfg = bitmouse_exchange(io, tgt, BM_CMD_GET_CFG, 19, 17, &[])?;
        let got = u16::from_le_bytes([*cfg.first()?, *cfg.get(1)?]);
        (got == dpi).then(|| make_dpi_state(&[got], 0))?
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let tgt = bm_target(coll.pid);
        if let Some(hz) = requested {
            let code = bm_rate_to_code(hz)?;
            bitmouse_exchange(io, tgt, BM_CMD_SET_RATE, 3, 1, &[code])?;
        }
        let cfg = bitmouse_exchange(io, tgt, BM_CMD_GET_CFG, 19, 17, &[])?;
        let got = bm_rate_from_code(*cfg.get(2)?)?;
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn lift_off(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let tgt = bm_target(coll.pid);
        if let Some(lvl) = requested {
            let wire = match lvl {
                1 => 0u8,
                2 => 1,
                3 => 2,
                _ => return None,
            };
            bitmouse_exchange(io, tgt, BM_CMD_SET_LOD, 4, 2, &[wire, 0])?;
        }
        let cfg = bitmouse_exchange(io, tgt, BM_CMD_GET_CFG, 19, 17, &[])?;
        let got = match *cfg.get(3)? {
            0 => 1,
            1 => 2,
            2 => 3,
            _ => return None,
        };
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn auto_sleep(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let tgt = bm_target(coll.pid);
        if let Some(sec) = requested {
            let [lo, hi] = sec.to_le_bytes();
            bitmouse_exchange(io, tgt, BM_CMD_SET_SLEEP, 5, 2, &[lo, hi])?;
            return Some(sec);
        }
        let cfg = bitmouse_exchange(io, tgt, BM_CMD_GET_CFG, 19, 17, &[])?;
        Some(u16::from_le_bytes([*cfg.get(4)?, *cfg.get(5)?]))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::drivers::openmouse::mock::{MockHid, coll};

    #[test]
    fn pulsar_xs1_and_atk_bitmouse_simulated() {
        // Pulsar XS-1
        let dpi = Rc::new(RefCell::new(1600u16));
        let rate = Rc::new(RefCell::new(0x40u8)); // 8000 Hz
        let lod = Rc::new(RefCell::new(0x0Au8)); // Med
        let (dc, rc, lc) = (Rc::clone(&dpi), Rc::clone(&rate), Rc::clone(&lod));
        let io = MockHid::new().on_feature(move |req, q| {
            let mut r = vec![0u8; 65];
            match (req[1], req[2]) {
                (0x05, 0x82) => r[8..10].copy_from_slice(&dc.borrow().to_le_bytes()),
                (0x05, 0x02) => *dc.borrow_mut() = u16::from_le_bytes([req[7], req[8]]),
                (0x08, 0x85) => r[8] = *rc.borrow(),
                (0x08, 0x05) => *rc.borrow_mut() = req[7],
                (0x07, 0x82) => r[8] = *lc.borrow(),
                (0x07, 0x02) => *lc.borrow_mut() = req[8],
                (0x08, 0x81) => { r[8] = 65; r[9] = 1; }
                _ => {}
            }
            q.push_back(r);
        });
        let c = coll(PULSAR_VID, 0x5403, 0xFFFF, 1, 0, 0, 65);
        assert!(XS1_DRIVER.matches(&c));
        let st = XS1_DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(st.caps.model, "Pulsar X3 Medium (8K)");
        assert_eq!(st.battery, Some((65, true)));
        assert_eq!(XS1_DRIVER.polling_rate(&c, &io, Some(4000)), Some(4000));
        assert_eq!(XS1_DRIVER.lift_off(&c, &io, Some(1)), Some(1));
        assert_eq!(XS1_DRIVER.change_dpi(&c, &io, StageChange::Set { slot: 0, dpi: 800 }).unwrap().stages, vec![(1, 800)]);

        // ATK Bitmouse ZERO
        let bm_dpi = Rc::new(RefCell::new(800u16));
        let bm_rate = Rc::new(RefCell::new(0u8)); // 1000 Hz
        let bm_lod = Rc::new(RefCell::new(0u8));
        let (bd, br, bl) = (Rc::clone(&bm_dpi), Rc::clone(&bm_rate), Rc::clone(&bm_lod));
        let io2 = MockHid::new().on_write(move |req, q| {
            let cmd = req[6];
            let mut r = vec![0u8; 64];
            r[0] = BM_REPORT_ID;
            r[1] = BM_CMD_CODE;
            r[2] = 0; // OK
            r[5] = cmd;
            match cmd {
                BM_CMD_GET_CFG => {
                    r[6] = 6;
                    r[7..9].copy_from_slice(&bd.borrow().to_le_bytes());
                    r[9] = *br.borrow();
                    r[10] = *bl.borrow();
                    r[11..13].copy_from_slice(&120u16.to_le_bytes());
                }
                BM_CMD_SET_DPI => *bd.borrow_mut() = u16::from_le_bytes([req[9], req[10]]),
                BM_CMD_SET_RATE => *br.borrow_mut() = req[8],
                BM_CMD_SET_LOD => *bl.borrow_mut() = req[8],
                BM_CMD_GET_BATT => { r[6] = 1; r[7] = 91; }
                _ => {}
            }
            q.push_back(r);
        });
        let c2 = coll(ATK_VID, 0x1155, 0xFF02, 2, 64, 64, 0);
        assert!(BITMOUSE_DRIVER.matches(&c2));
        let st2 = BITMOUSE_DRIVER.probe(&c2, &io2, "").unwrap();
        assert_eq!(st2.caps.model, "ATK ZERO");
        assert_eq!(st2.battery, Some((91, false)));
        assert_eq!(BITMOUSE_DRIVER.polling_rate(&c2, &io2, Some(8000)), Some(8000));
        assert_eq!(BITMOUSE_DRIVER.lift_off(&c2, &io2, Some(3)), Some(3));
    }
}
