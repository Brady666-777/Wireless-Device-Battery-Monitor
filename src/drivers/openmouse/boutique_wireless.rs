//! Boutique wireless mouse settings families:
//! - Finalmouse (0x361D:0x0100/0x0102 ULX, 0x0300/0x0301/0x0310/0x0311 Starlight-12 / SLX)
//! - Orbital (0x1915:0x080C/0x080B Ghost / Pathfinder V2, 0x0747/0x0746 Pathfinder V1)
//! - WALLHACK (0x3879:0x1110 M-001)
//! - moddoMOUSE (0x2FE3)
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/{finalmouse,orbital,wallhack,moddo}/index.ts.
use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, make_dpi_state};
use crate::hid::HidColl;

// ---------------------------------------------------------------------------
// 1. Finalmouse (0x361D: ULX 0x0100/0x0102, SLX 0x0300/0x0301/0x0310/0x0311)
// ---------------------------------------------------------------------------

pub const FAMILY_FINALMOUSE: &str = "finalmouse";
const FM_VID: u16 = 0x361D;
const FM_POLLING: &[u16] = &[500, 1000, 2000, 4000, 8000];

fn fm_info(pid: u16) -> Option<(&'static str, bool, u8, u8)> {
    // (name, wireless, out_report, in_report)
    Some(match pid {
        0x0100 => ("Finalmouse ULX", true, 0x04, 0x05),
        0x0102 => ("Finalmouse ULX", false, 0x04, 0x05),
        0x0300 | 0x0301 => ("Finalmouse Starlight X", true, 0x01, 0x02),
        0x0310 | 0x0311 => ("Finalmouse Starlight X", false, 0x01, 0x02),
        _ => return None,
    })
}

fn fm_exchange(io: &dyn HidIo, out_rid: u8, in_rid: u8, cmd: u8, args: &[u8]) -> Option<Vec<u8>> {
    let mut pkt = [0u8; 64];
    pkt[0] = out_rid;
    pkt[1] = cmd;
    let n = args.len().min(62);
    pkt[2..2 + n].copy_from_slice(&args[..n]);
    io.flush();
    if !io.write(&pkt) {
        return None;
    }
    for _ in 0..4 {
        let rep = io.read(150)?;
        let d = if rep.first() == Some(&in_rid) { &rep[1..] } else { &rep[..] };
        if d.len() >= 8 && d[0] == cmd {
            return Some(d.to_vec());
        }
    }
    None
}

pub struct FinalmouseDriver;
pub static FINALMOUSE_DRIVER: FinalmouseDriver = FinalmouseDriver;

impl FamilyDriver for FinalmouseDriver {
    fn id(&self) -> &'static str {
        FAMILY_FINALMOUSE
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == FM_VID && fm_info(coll.pid).is_some() && coll.in_len() >= 63 && coll.out_len() >= 63
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let (model, wireless, out_r, in_r) = fm_info(coll.pid)?;
        let cfg = fm_exchange(io, out_r, in_r, 0x11, &[])?;
        let dpi_val = u16::from_le_bytes([cfg[2], cfg[3]]).clamp(400, 6400);
        let battery = fm_exchange(io, out_r, in_r, 0x26, &[]).and_then(|b| (b[1] <= 100).then_some((i32::from(b[1]), b[2] != 0)));
        let caps = MouseCaps {
            family: FAMILY_FINALMOUSE.into(),
            model: model.into(),
            connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((400, 6400, 100)),
            dpi_writable: true,
            polling_rates: FM_POLLING.to_vec(),
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: vec![1, 3],
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: make_dpi_state(&[dpi_val], 0), battery })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let (_, _, out_r, in_r) = fm_info(coll.pid)?;
        let StageChange::Set { slot: 0, dpi } = change else { return None };
        if !(400..=6400).contains(&dpi) || !dpi.is_multiple_of(100) {
            return None;
        }
        let [lo, hi] = dpi.to_le_bytes();
        fm_exchange(io, out_r, in_r, 0x12, &[lo, hi])?;
        let cfg = fm_exchange(io, out_r, in_r, 0x11, &[])?;
        let got = u16::from_le_bytes([cfg[2], cfg[3]]);
        (got == dpi).then(|| make_dpi_state(&[got], 0))?
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let (_, _, out_r, in_r) = fm_info(coll.pid)?;
        if let Some(hz) = requested {
            if !FM_POLLING.contains(&hz) {
                return None;
            }
            let [lo, hi] = hz.to_le_bytes();
            fm_exchange(io, out_r, in_r, 0x13, &[lo, hi])?;
        }
        let cfg = fm_exchange(io, out_r, in_r, 0x11, &[])?;
        let got = u16::from_le_bytes([cfg[4], cfg[5]]);
        (FM_POLLING.contains(&got) && requested.is_none_or(|r| r == got)).then_some(got)
    }

    fn lift_off(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let (_, _, out_r, in_r) = fm_info(coll.pid)?;
        if let Some(lvl) = requested {
            let wire = match lvl {
                1 => 1u8,
                3 => 2,
                _ => return None,
            };
            fm_exchange(io, out_r, in_r, 0x14, &[wire])?;
        }
        let cfg = fm_exchange(io, out_r, in_r, 0x11, &[])?;
        let got = if cfg[6] <= 1 { 1 } else { 3 };
        requested.is_none_or(|r| r == got).then_some(got)
    }
}

// ---------------------------------------------------------------------------
// 2. Orbital (0x1915:0x080C/0x080B Pathfinder V2, 0x0747/0x0746 Pathfinder V1)
// ---------------------------------------------------------------------------

pub const FAMILY_ORBITAL: &str = "orbital";
const ORB_VID: u16 = 0x1915;
const ORB_RATES: &[u16] = &[125, 500, 1000, 2000, 4000, 8000];

fn orb_info(pid: u16) -> Option<(&'static str, bool, usize)> {
    Some(match pid {
        0x080C => ("Orbital Ghost / Pathfinder V2", false, 5),
        0x080B => ("Orbital Ghost / Pathfinder V2", true, 5),
        0x0747 => ("Orbital Pathfinder V1", false, 2),
        0x0746 => ("Orbital Pathfinder V1", true, 2),
        _ => return None,
    })
}

fn orb_exchange(io: &dyn HidIo, receiver: bool, cmd: u8, args: &[u8]) -> Option<Vec<u8>> {
    let mut pkt = [0u8; 65];
    pkt[1] = if receiver { cmd | 0x40 } else { cmd };
    let n = args.len().min(61);
    pkt[2..2 + n].copy_from_slice(&args[..n]);
    let sum: u8 = pkt[1..64].iter().fold(0u8, |a, &b| a.wrapping_add(b));
    pkt[64] = 0xA1u8.wrapping_sub(sum);
    io.flush();
    if !io.write(&pkt) {
        return None;
    }
    let rep = io.read(150)?;
    (rep.len() >= 10 && (rep[0] & 0x3F) == (cmd & 0x3F)).then_some(rep)
}

pub struct OrbitalDriver;
pub static ORBITAL_DRIVER: OrbitalDriver = OrbitalDriver;

impl FamilyDriver for OrbitalDriver {
    fn id(&self) -> &'static str {
        FAMILY_ORBITAL
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == ORB_VID && orb_info(coll.pid).is_some() && coll.in_len() >= 64
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let (model, wireless, max_idx) = orb_info(coll.pid)?;
        let rep = orb_exchange(io, wireless, 0x05, &[])?;
        let dpi_val = u16::from_le_bytes([rep[2], rep[3]]).clamp(50, 30_000);
        let battery = orb_exchange(io, wireless, 0x03, &[]).and_then(|b| (b[1] <= 100).then_some((i32::from(b[1]), b[2] != 0)));
        let caps = MouseCaps {
            family: FAMILY_ORBITAL.into(),
            model: model.into(),
            connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((50, 30_000, 50)),
            dpi_writable: true,
            polling_rates: ORB_RATES[..=max_idx].to_vec(),
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: Vec::new(),
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: make_dpi_state(&[dpi_val], 0), battery })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let (_, wireless, _) = orb_info(coll.pid)?;
        let StageChange::Set { slot: 0, dpi } = change else { return None };
        let [lo, hi] = dpi.to_le_bytes();
        orb_exchange(io, wireless, 0x06, &[0, lo, hi])?;
        let rep = orb_exchange(io, wireless, 0x05, &[])?;
        let got = u16::from_le_bytes([rep[2], rep[3]]);
        (got == dpi).then(|| make_dpi_state(&[got], 0))?
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let (_, wireless, max_idx) = orb_info(coll.pid)?;
        if let Some(hz) = requested {
            let idx = ORB_RATES[..=max_idx].iter().position(|&r| r == hz)? as u8;
            orb_exchange(io, wireless, 0x07, &[idx])?;
        }
        let rep = orb_exchange(io, wireless, 0x05, &[])?;
        let got = *ORB_RATES.get(usize::from(rep[4]))?;
        requested.is_none_or(|r| r == got).then_some(got)
    }
}

// ---------------------------------------------------------------------------
// 3. WALLHACK M-001 (0x3879:0x1110) + moddoMOUSE (0x2FE3)
// ---------------------------------------------------------------------------

pub const FAMILY_WALLHACK: &str = "wallhack";
const WH_VID: u16 = 0x3879;
const WH_PID: u16 = 0x1110;
const WH_REPORT: u8 = 4;
const WH_POLLING: &[u16] = &[125, 250, 500, 1000, 2000, 4000, 8000];

fn wh_exchange(io: &dyn HidIo, cmd: u8, args: &[u8]) -> Option<Vec<u8>> {
    let mut pkt = [0u8; 64];
    pkt[0] = WH_REPORT;
    pkt[1] = cmd;
    let n = args.len().min(62);
    pkt[2..2 + n].copy_from_slice(&args[..n]);
    io.flush();
    if !io.write(&pkt) {
        return None;
    }
    let rep = io.read(150)?;
    let d = if rep.first() == Some(&WH_REPORT) { &rep[1..] } else { &rep[..] };
    (d.len() >= 8 && d[0] == cmd).then(|| d.to_vec())
}

pub struct WallhackDriver;
pub static WALLHACK_DRIVER: WallhackDriver = WallhackDriver;

impl FamilyDriver for WallhackDriver {
    fn id(&self) -> &'static str {
        FAMILY_WALLHACK
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == WH_VID && coll.pid == WH_PID && coll.usage_page == 0xFF1C && coll.usage_id == 0x92
    }

    fn probe(&self, _coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let area = wh_exchange(io, 0xA4, &[])?;
        let dpi_val = u16::from_le_bytes([area[2], area[3]]).clamp(50, 30_000);
        let battery = wh_exchange(io, 0xBA, &[]).and_then(|b| (b[1] <= 100).then_some((i32::from(b[1]), b[2] != 0)));
        let caps = MouseCaps {
            family: FAMILY_WALLHACK.into(),
            model: "WALLHACK M-001".into(),
            connection: "2.4 GHz receiver".into(),
            dpi: Some((50, 30_000, 50)),
            dpi_writable: true,
            polling_rates: WH_POLLING.to_vec(),
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: Vec::new(),
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: make_dpi_state(&[dpi_val], 0), battery })
    }

    fn change_dpi(&self, _coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let StageChange::Set { slot: 0, dpi } = change else { return None };
        let mut area = wh_exchange(io, 0xA4, &[])?;
        area[2..4].copy_from_slice(&dpi.to_le_bytes());
        wh_exchange(io, 0xA5, &area[1..])?;
        let after = wh_exchange(io, 0xA4, &[])?;
        let got = u16::from_le_bytes([after[2], after[3]]);
        (got == dpi).then(|| make_dpi_state(&[got], 0))?
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let mut area = wh_exchange(io, 0xA4, &[])?;
        if let Some(hz) = requested {
            let idx = WH_POLLING.iter().position(|&r| r == hz)? as u8;
            area[4] = idx;
            wh_exchange(io, 0xA5, &area[1..])?;
            area = wh_exchange(io, 0xA4, &[])?;
        }
        let got = *WH_POLLING.get(usize::from(area[4]))?;
        requested.is_none_or(|r| r == got).then_some(got)
    }
}

pub const FAMILY_MODDO: &str = "moddo";
const MODDO_VID: u16 = 0x2FE3;
const MODDO_POLLING: &[u16] = &[125, 250, 500, 1000];

pub struct ModdoDriver;
pub static MODDO_DRIVER: ModdoDriver = ModdoDriver;

impl FamilyDriver for ModdoDriver {
    fn id(&self) -> &'static str {
        FAMILY_MODDO
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == MODDO_VID && coll.usage_page == 0x00FF && matches!(coll.usage_id, 0x01 | 0x02)
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, _coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let cfg = io.get_feature(0x02)?;
        let off = usize::from(cfg.first() == Some(&0x02));
        if cfg.len() < off + 6 {
            return None;
        }
        let dpi_val = u16::from_le_bytes([cfg[off], cfg[off + 1]]).clamp(50, 26_000);
        let battery = io.get_feature(0x04).and_then(|b| {
            let bo = usize::from(b.first() == Some(&0x04));
            let pct = *b.get(bo)?;
            (pct <= 100).then_some((i32::from(pct), b.get(bo + 1).copied() == Some(0x44)))
        });
        let caps = MouseCaps {
            family: FAMILY_MODDO.into(),
            model: "moddoMOUSE".into(),
            connection: if battery.is_some() { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((50, 26_000, 50)),
            dpi_writable: true,
            polling_rates: MODDO_POLLING.to_vec(),
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: Vec::new(),
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: make_dpi_state(&[dpi_val], 0), battery })
    }

    fn change_dpi(&self, _coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let StageChange::Set { slot: 0, dpi } = change else { return None };
        let mut cfg = io.get_feature(0x02)?;
        let off = usize::from(cfg.first() == Some(&0x02));
        cfg[off..off + 2].copy_from_slice(&dpi.to_le_bytes());
        if off == 0 {
            cfg.insert(0, 0x02);
        }
        if !io.set_feature(&cfg) {
            return None;
        }
        let after = io.get_feature(0x02)?;
        let ao = usize::from(after.first() == Some(&0x02));
        let got = u16::from_le_bytes([after[ao], after[ao + 1]]);
        (got == dpi).then(|| make_dpi_state(&[got], 0))?
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let mut cfg = io.get_feature(0x02)?;
        let off = usize::from(cfg.first() == Some(&0x02));
        if let Some(hz) = requested {
            let idx = MODDO_POLLING.iter().position(|&r| r == hz)? as u8;
            cfg[off + 2] = idx;
            if off == 0 {
                cfg.insert(0, 0x02);
            }
            if !io.set_feature(&cfg) {
                return None;
            }
            cfg = io.get_feature(0x02)?;
        }
        let ao = usize::from(cfg.first() == Some(&0x02));
        let got = *MODDO_POLLING.get(usize::from(cfg[ao + 2]))?;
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
    fn finalmouse_orbital_wallhack_moddo_simulated() {
        // Finalmouse ULX
        let fdpi = Rc::new(RefCell::new(1600u16));
        let fpoll = Rc::new(RefCell::new(4000u16));
        let (fdc, fpc) = (Rc::clone(&fdpi), Rc::clone(&fpoll));
        let io = MockHid::new().on_write(move |req, q| {
            let cmd = req[1];
            let mut r = vec![0u8; 64];
            r[0] = 0x05;
            r[1] = cmd;
            match cmd {
                0x11 => {
                    r[3..5].copy_from_slice(&fdc.borrow().to_le_bytes());
                    r[5..7].copy_from_slice(&fpc.borrow().to_le_bytes());
                    r[7] = 1;
                }
                0x12 => *fdc.borrow_mut() = u16::from_le_bytes([req[2], req[3]]),
                0x13 => *fpc.borrow_mut() = u16::from_le_bytes([req[2], req[3]]),
                0x26 => { r[2] = 68; r[3] = 0; }
                _ => {}
            }
            q.push_back(r);
        });
        let c = coll(FM_VID, 0x0100, 0xFF00, 1, 64, 64, 0);
        let st = FINALMOUSE_DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(st.caps.model, "Finalmouse ULX");
        assert_eq!(st.battery, Some((68, false)));
        assert_eq!(FINALMOUSE_DRIVER.polling_rate(&c, &io, Some(8000)), Some(8000));

        // moddoMOUSE
        let mcfg = Rc::new(RefCell::new(vec![0x02, 0x20, 0x03, 0x03, 0, 0, 0, 0, 0, 0, 0, 0])); // 800 DPI, 1000 Hz
        let mc = Rc::clone(&mcfg);
        let io2 = MockHid::new().on_feature(move |req, q| {
            if req[0] == 0x02 {
                *mc.borrow_mut() = req.to_vec();
                q.push_back(mc.borrow().clone());
            }
        });
        io2.push_feat(mcfg.borrow().clone());
        io2.push_feat(vec![0x04, 80, 0x45]);
        let cm = coll(MODDO_VID, 0x0001, 0x00FF, 0x01, 0, 0, 12);
        let stm = MODDO_DRIVER.probe(&cm, &io2, "").unwrap();
        assert_eq!(stm.caps.model, "moddoMOUSE");
        assert_eq!(stm.battery, Some((80, false)));
        assert_eq!(stm.dpi.unwrap().stages, vec![(1, 800)]);
    }
}
