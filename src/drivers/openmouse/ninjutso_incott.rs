//! Ninjutso (Sora V2 / Sora V3 / TEN / TEN AIR) and Incott (G23 V2 SE / Pro) mouse drivers.
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/ninjutso/index.ts & src/incott/index.ts.
//! - Ninjutso Legacy (0x1915:0xAE11..0xAE16 / receivers 0xAE1C/0xAE8A/0xAE8C): report ID 5.
//! - Ninjutso Current (0x093A:0xE010 Sora V3, 0xE020/0xEA01 TEN, receivers 0xEB01/0xEB02): report ID 6.
//!   Commands: 4/3 read/set DPI, 28/27 active stage, 30/29 stage count, 6/5 polling (1=1K..4=8K),
//!   8/7 LOD, 25 sleep (min), 18 battery%, 17 charging.
//! - Incott G23 V2 (0x093A:0x522C wireless, 0x622C wired): 9B feature report 0x09 on 0xFF05.
//!   Commands: 0x82/0x02 [idx] per-stage DPI (u16 LE), 0x83 0x06 / 0x03 0x06 active stage,
//!   0x84/0x04 polling/LOD.
use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, apply_stage_change, make_dpi_state};
use crate::hid::HidColl;

// ---------------------------------------------------------------------------
// 1. Ninjutso (Sora V2, Sora V3, TEN / TEN AIR)
// ---------------------------------------------------------------------------

pub const FAMILY_NINJUTSO: &str = "ninjutso";
const VID_NINJUTSO_LEGACY: u16 = 0x1915;
const VID_NINJUTSO_NEW: u16 = 0x093A;
const POLLING_NINJUTSO: &[u16] = &[1000, 2000, 4000, 8000];

fn ninjutso_info(vid: u16, pid: u16) -> Option<(&'static str, bool, bool)> {
    // (model, receiver, legacy)
    match (vid, pid) {
        (VID_NINJUTSO_LEGACY, 0xAE11..=0xAE16) => Some(("Ninjutso Sora V2", false, true)),
        (VID_NINJUTSO_LEGACY, 0xAE1C | 0xAE8A | 0xAE8C) => Some(("Ninjutso Sora V2", true, true)),
        (VID_NINJUTSO_NEW, 0xE010) => Some(("Ninjutso Sora V3", false, false)),
        (VID_NINJUTSO_NEW, 0xEB02) => Some(("Ninjutso Sora V3", true, false)),
        (VID_NINJUTSO_NEW, 0xE020 | 0xEA01) => Some(("Ninjutso TEN / TEN AIR", false, false)),
        (VID_NINJUTSO_NEW, 0xEB01) => Some(("Ninjutso TEN / TEN AIR", true, false)),
        _ => None,
    }
}

fn ninjutso_exchange(io: &dyn HidIo, legacy: bool, cmd: u8, profile: u8, args: &[u8]) -> Option<Vec<u8>> {
    let rid = if legacy { 5u8 } else { 6u8 };
    let mut pkt = [0u8; 16];
    pkt[0] = rid;
    pkt[1] = cmd;
    pkt[2] = profile;
    let n = args.len().min(12);
    pkt[3..3 + n].copy_from_slice(&args[..n]);
    if !io.set_feature(&pkt) && !io.write(&pkt) {
        return None;
    }
    io.pause(20);
    let raw = io.get_feature(rid).or_else(|| io.read(150))?;
    let body = if raw.first() == Some(&rid) { &raw[1..] } else { &raw[..] };
    (body.len() >= 4 && body[0] == cmd).then(|| body.to_vec())
}

fn ninjutso_read_dpi(io: &dyn HidIo, legacy: bool) -> Option<DpiState> {
    let count = usize::from(*ninjutso_exchange(io, legacy, 30, 0, &[])?.get(2)?).clamp(1, 5);
    let active = usize::from(*ninjutso_exchange(io, legacy, 28, 0, &[])?.get(2)?).min(count - 1);
    let mut vals = Vec::with_capacity(count);
    for stage in 0..count {
        let rep = ninjutso_exchange(io, legacy, 4, 0, &[stage as u8])?;
        let raw = u16::from_le_bytes([*rep.get(3)?, *rep.get(4)?]);
        let dpi = if legacy { raw.saturating_mul(50) } else { raw };
        vals.push(dpi.clamp(50, 45_000));
    }
    make_dpi_state(&vals, active)
}

pub struct NinjutsoDriver;
pub static NINJUTSO_DRIVER: NinjutsoDriver = NinjutsoDriver;

impl FamilyDriver for NinjutsoDriver {
    fn id(&self) -> &'static str {
        FAMILY_NINJUTSO
    }

    fn matches(&self, coll: &HidColl) -> bool {
        ninjutso_info(coll.vid, coll.pid).is_some() && coll.usage_page >= 0xFF00
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let (model, receiver, legacy) = ninjutso_info(coll.vid, coll.pid)?;
        let dpi = ninjutso_read_dpi(io, legacy)?;
        let battery = ninjutso_exchange(io, legacy, 18, 0, &[]).and_then(|r| {
            let pct = *r.get(2)?;
            (pct <= 100).then(|| {
                let chg = ninjutso_exchange(io, legacy, 17, 0, &[]).is_some_and(|c| c.get(2).copied().unwrap_or(0) != 0);
                (i32::from(pct), chg)
            })
        });
        let (dpi_max, dpi_step) = if legacy { (30_000, 50) } else { (45_000, 50) };
        let caps = MouseCaps {
            family: FAMILY_NINJUTSO.into(),
            model: model.into(),
            connection: if receiver { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((50, dpi_max, dpi_step)),
            dpi_writable: true,
            polling_rates: POLLING_NINJUTSO.to_vec(),
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 5,
            lift_off_levels: vec![1, 3],
            auto_sleep_timeouts: if receiver { vec![60, 180, 300, 600, 900] } else { Vec::new() },
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: Some(dpi), battery })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let (_, _, legacy) = ninjutso_info(coll.vid, coll.pid)?;
        let cur = ninjutso_read_dpi(io, legacy)?;
        let mut vals: Vec<u16> = cur.stages.iter().map(|s| s.1).collect();
        let mut active = cur.active;
        let max = if legacy { 30_000 } else { 45_000 };
        if !apply_stage_change(&mut vals, &mut active, change, 50, max, 50, 5) {
            return None;
        }
        ninjutso_exchange(io, legacy, 29, 0, &[vals.len() as u8])?;
        for (i, &dpi) in vals.iter().enumerate() {
            let enc = if legacy { dpi / 50 } else { dpi };
            let [lo, hi] = enc.to_le_bytes();
            ninjutso_exchange(io, legacy, 3, 0, &[i as u8, lo, hi, 0])?;
        }
        ninjutso_read_dpi(io, legacy).filter(|s| s.stages.len() == vals.len())
    }

    fn select_dpi_stage(&self, coll: &HidColl, io: &dyn HidIo, slot: usize) -> Option<DpiState> {
        let (_, _, legacy) = ninjutso_info(coll.vid, coll.pid)?;
        ninjutso_exchange(io, legacy, 27, 0, &[slot as u8])?;
        ninjutso_read_dpi(io, legacy).filter(|s| s.active == slot)
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let (_, _, legacy) = ninjutso_info(coll.vid, coll.pid)?;
        if let Some(hz) = requested {
            let code = (POLLING_NINJUTSO.iter().position(|&r| r == hz)? + 1) as u8;
            ninjutso_exchange(io, legacy, 5, 0, &[code])?;
        }
        let rep = ninjutso_exchange(io, legacy, 6, 0, &[])?;
        let code = usize::from(*rep.get(2)?).checked_sub(1)?;
        let got = *POLLING_NINJUTSO.get(code)?;
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn lift_off(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let (_, _, legacy) = ninjutso_info(coll.vid, coll.pid)?;
        if let Some(lvl) = requested {
            let wire = match lvl {
                1 => 1u8,
                3 => 2,
                _ => return None,
            };
            ninjutso_exchange(io, legacy, 7, 0, &[wire])?;
        }
        let rep = ninjutso_exchange(io, legacy, 8, 0, &[])?;
        let got = if *rep.get(2)? <= 1 { 1 } else { 3 };
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn auto_sleep(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let (_, _, legacy) = ninjutso_info(coll.vid, coll.pid)?;
        if let Some(sec) = requested {
            let mins = (sec / 60).clamp(1, 60) as u8;
            ninjutso_exchange(io, legacy, 24, 0, &[mins])?;
        }
        let rep = ninjutso_exchange(io, legacy, 25, 0, &[])?;
        let got = u16::from(*rep.get(2)?) * 60;
        (got > 0 && requested.is_none_or(|r| r == got)).then_some(got)
    }
}

// ---------------------------------------------------------------------------
// 2. Incott G23 V2 (0x093A:0x522C wireless, 0x622C wired) — Feature Report 0x09
// ---------------------------------------------------------------------------

pub const FAMILY_INCOTT: &str = "incott";
const INCOTT_VID: u16 = 0x093A;
const INCOTT_REPORT: u8 = 0x09;
const INCOTT_POLLING: &[u16] = &[125, 250, 500, 1000, 2000, 4000, 8000];

fn incott_exchange(io: &dyn HidIo, cmd: u8, sub: u8, args: &[u8]) -> Option<Vec<u8>> {
    let mut pkt = [0u8; 9];
    pkt[0] = INCOTT_REPORT;
    pkt[1] = cmd;
    pkt[2] = sub;
    let n = args.len().min(6);
    pkt[3..3 + n].copy_from_slice(&args[..n]);
    if !io.set_feature_exact(&pkt) {
        return None;
    }
    io.pause(15);
    let raw = io.get_feature_exact(INCOTT_REPORT, 9)?;
    let body = if raw.first() == Some(&INCOTT_REPORT) { &raw[1..] } else { &raw[..] };
    (body.len() >= 6 && body[0] == cmd).then(|| body.to_vec())
}

fn incott_read_dpi(io: &dyn HidIo) -> Option<DpiState> {
    let active_rep = incott_exchange(io, 0x83, 0x06, &[])?;
    let active = usize::from(*active_rep.get(2)?).min(4);
    let mut vals = Vec::with_capacity(5);
    for idx in 0..5u8 {
        let rep = incott_exchange(io, 0x82, idx, &[])?;
        let dpi = u16::from_le_bytes([*rep.get(2)?, *rep.get(3)?]);
        if (50..=45_000).contains(&dpi) {
            vals.push(dpi);
        }
    }
    make_dpi_state(&vals, active)
}

pub struct IncottDriver;
pub static INCOTT_DRIVER: IncottDriver = IncottDriver;

impl FamilyDriver for IncottDriver {
    fn id(&self) -> &'static str {
        FAMILY_INCOTT
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == INCOTT_VID && matches!(coll.pid, 0x522C | 0x622C) && coll.usage_page >= 0xFF00 && coll.feat_len() >= 9
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let dpi = incott_read_dpi(io)?;
        let wireless = coll.pid == 0x522C;
        let caps = MouseCaps {
            family: FAMILY_INCOTT.into(),
            model: "Incott G23 V2".into(),
            connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((50, 30_000, 50)),
            dpi_writable: true,
            polling_rates: INCOTT_POLLING.to_vec(),
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 0, // fixed stage table
            lift_off_levels: vec![1, 3],
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: Some(dpi), battery: None })
    }

    fn change_dpi(&self, _coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let StageChange::Set { slot, dpi } = change else { return None };
        if slot >= 5 || !(50..=30_000).contains(&dpi) || !dpi.is_multiple_of(50) {
            return None;
        }
        let [lo, hi] = dpi.to_le_bytes();
        incott_exchange(io, 0x02, slot as u8, &[lo, hi])?;
        incott_read_dpi(io).filter(|s| s.stages.get(slot).map(|x| x.1) == Some(dpi))
    }

    fn select_dpi_stage(&self, _coll: &HidColl, io: &dyn HidIo, slot: usize) -> Option<DpiState> {
        if slot >= 5 {
            return None;
        }
        incott_exchange(io, 0x03, 0x06, &[slot as u8])?;
        incott_read_dpi(io).filter(|s| s.active == slot)
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(hz) = requested {
            let code = INCOTT_POLLING.iter().position(|&r| r == hz)? as u8;
            incott_exchange(io, 0x04, 0x01, &[code])?;
        }
        let rep = incott_exchange(io, 0x84, 0x01, &[])?;
        let got = *INCOTT_POLLING.get(usize::from(*rep.get(2)?))?;
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn lift_off(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(lvl) = requested {
            let code = match lvl {
                1 => 0u8,
                3 => 1,
                _ => return None,
            };
            incott_exchange(io, 0x04, 0x02, &[code])?;
        }
        let rep = incott_exchange(io, 0x84, 0x02, &[])?;
        let got = if *rep.get(2)? == 0 { 1 } else { 3 };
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
    fn ninjutso_sora_v3_and_incott_g23_simulated() {
        // Ninjutso Sora V3
        let stages = Rc::new(RefCell::new(vec![400u16, 800, 1600]));
        let active = Rc::new(RefCell::new(1u8));
        let poll = Rc::new(RefCell::new(1u8)); // 1000 Hz
        let (sc, ac, pc) = (Rc::clone(&stages), Rc::clone(&active), Rc::clone(&poll));
        let io = MockHid::new().on_feature(move |req, q| {
            let cmd = req[1];
            let mut r = vec![0u8; 16];
            r[0] = req[0];
            r[1] = cmd;
            match cmd {
                30 => r[3] = sc.borrow().len() as u8,
                29 => sc.borrow_mut().resize(usize::from(req[3]), 800),
                28 => r[3] = *ac.borrow(),
                27 => *ac.borrow_mut() = req[3],
                4 => {
                    let i = usize::from(req[3]);
                    let v = sc.borrow().get(i).copied().unwrap_or(800);
                    r[4..6].copy_from_slice(&v.to_le_bytes());
                }
                3 => {
                    let i = usize::from(req[3]);
                    let v = u16::from_le_bytes([req[4], req[5]]);
                    if i < sc.borrow().len() { sc.borrow_mut()[i] = v; }
                }
                6 => r[3] = *pc.borrow(),
                5 => *pc.borrow_mut() = req[3],
                18 => r[3] = 90,
                17 => r[3] = 0,
                _ => {}
            }
            q.push_back(r);
        });
        let c = coll(VID_NINJUTSO_NEW, 0xEB02, 0xFF00, 1, 16, 16, 16);
        let st = NINJUTSO_DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(st.caps.model, "Ninjutso Sora V3");
        assert_eq!(st.battery, Some((90, false)));
        assert_eq!(NINJUTSO_DRIVER.polling_rate(&c, &io, Some(8000)), Some(8000));
        assert_eq!(NINJUTSO_DRIVER.select_dpi_stage(&c, &io, 2).unwrap().active, 2);

        // Incott G23 V2
        let idpis = Rc::new(RefCell::new([400u16, 800, 1600, 3200, 6400]));
        let iact = Rc::new(RefCell::new(1u8));
        let ipoll = Rc::new(RefCell::new(3u8)); // 1000 Hz
        let (dc, act_c, pol_c) = (Rc::clone(&idpis), Rc::clone(&iact), Rc::clone(&ipoll));
        let io2 = MockHid::new().on_feature(move |req, q| {
            let (cmd, sub) = (req[1], req[2]);
            let mut r = vec![0u8; 9];
            r[0] = INCOTT_REPORT;
            r[1] = cmd;
            r[2] = sub;
            match (cmd, sub) {
                (0x83, 0x06) => r[3] = *act_c.borrow(),
                (0x03, 0x06) => *act_c.borrow_mut() = req[3],
                (0x82, idx) => r[3..5].copy_from_slice(&dc.borrow()[usize::from(idx)].to_le_bytes()),
                (0x02, idx) => dc.borrow_mut()[usize::from(idx)] = u16::from_le_bytes([req[3], req[4]]),
                (0x84, 0x01) => r[3] = *pol_c.borrow(),
                (0x04, 0x01) => *pol_c.borrow_mut() = req[3],
                _ => {}
            }
            q.push_back(r);
        });
        let c2 = coll(INCOTT_VID, 0x522C, 0xFF05, 1, 0, 0, 9);
        let st2 = INCOTT_DRIVER.probe(&c2, &io2, "").unwrap();
        assert_eq!(st2.caps.model, "Incott G23 V2");
        assert_eq!(INCOTT_DRIVER.polling_rate(&c2, &io2, Some(4000)), Some(4000));
        assert_eq!(INCOTT_DRIVER.change_dpi(&c2, &io2, StageChange::Set { slot: 1, dpi: 1200 }).unwrap().stages[1], (2, 1200));
    }
}
