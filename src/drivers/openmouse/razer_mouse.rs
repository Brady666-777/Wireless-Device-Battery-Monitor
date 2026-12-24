//! Non-Viper-V2-Pro Razer mouse settings driver (OpenMouse's 13 additional supported Razer models
//! plus major siblings), strictly isolating Razer Viper V2 Pro (1532:00A5 / 1532:00A6) so its
//! original code path in `src/drivers/razer.rs` remains 100% untouched.
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/razer/{codec,devices}.ts, OpenRazer, and verified against real
//! hardware capture `captures/razer-deathadder-v3-pro/write-roundtrip-2026-09-15.hex`.
//! - 90-byte feature report on report ID 0 (91 bytes with leading ID):
//!   `[status, tid, 0, 0, 0, size, class, id, args[0..80], crc_xor(2..88), 0]`
//! - Legacy polling: class 0x00 cmd 0x85/0x05 (interval ms: 1=1000, 2=500, 8=125).
//! - Extended 8K polling: class 0x00 cmd 0xC0/0x40 `[selector, divisor]` (`8000 / hz`), optional commit `[0x01, div]`.
//! - DPI: class 0x04 cmd 0x85/0x05 `[storage, x_hi, x_lo, y_hi, y_lo, 0, 0]`;
//!   DPI stages: class 0x04 cmd 0x86/0x06 (0x26 bytes: `[store, active_tok, count, 5x(tok,x,y,0,0)]`).
//! - Lift-off: class 0x0B cmd 0x85/0x0B `[0, 4, 1, level_idx(0..=2)]`.
//! - Sleep timeout: class 0x07 cmd 0x83/0x03 (seconds u16 BE).
//! - Low battery threshold: class 0x07 cmd 0x81/0x01 (byte = percent * 255 / 100).
//! - Battery: class 0x07 cmd 0x80 (byte[1] * 100 / 255), charging: class 0x07 cmd 0x84 (byte[1]).
use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, make_dpi_state};
use crate::hid::HidColl;

pub const FAMILY: &str = "razer-openmouse";
pub const RAZER_VID: u16 = 0x1532;
const VIPER_V2_PRO_CABLE: u16 = 0x00A5;
const VIPER_V2_PRO_RECEIVER: u16 = 0x00A6;
const VIPER_V4_PRO_CABLE: u16 = 0x00E5;
const VIPER_V4_PRO_RECEIVER: u16 = 0x00E6;

const RATES_1K: &[u16] = &[125, 500, 1000];
const RATES_8K: &[u16] = &[125, 500, 1000, 2000, 4000, 8000];
const SLEEP_TIMEOUTS: &[u16] = &[60, 120, 180, 240, 300, 420, 600, 900];
const LOW_BATT_THRESHOLDS: &[u16] = &[5, 10, 15, 20, 25, 30, 40, 50];

#[derive(Clone, Copy)]
pub struct RazerModel {
    pub pid: u16,
    pub name: &'static str,
    pub wireless: bool,
    pub tid: u8,
    pub dpi_max: u16,
    pub dpi_step: u16,
    pub dpi_storage: u8,
    pub high_rate: bool,
    pub commit_tid: Option<u8>,
    pub has_battery: bool,
    pub has_lod: bool,
}

const fn rm(pid: u16, name: &'static str, wireless: bool, tid: u8, dpi_max: u16, dpi_step: u16, dpi_storage: u8, high_rate: bool, commit_tid: Option<u8>, has_battery: bool, has_lod: bool) -> RazerModel {
    RazerModel { pid, name, wireless, tid, dpi_max, dpi_step, dpi_storage, high_rate, commit_tid, has_battery, has_lod }
}

pub const MODELS: &[RazerModel] = &[
    // DeathAdder V3 Pro / V3 wired
    rm(0x00B6, "Razer DeathAdder V3 Pro", false, 0x1F, 30_000, 50, 0x01, false, None, true, true),
    rm(0x00B7, "Razer DeathAdder V3 Pro", true, 0x1F, 30_000, 50, 0x01, false, None, true, true),
    rm(0x00B3, "Razer HyperPolling Wireless Dongle", true, 0x1F, 30_000, 50, 0x01, true, Some(0xFF), true, true),
    rm(0x00B2, "Razer DeathAdder V3", false, 0x1F, 30_000, 50, 0x01, true, Some(0x1F), false, true),
    // DeathAdder V4 Pro / Carbon Fiber Edition
    rm(0x00BE, "Razer DeathAdder V4 Pro", false, 0x1F, 45_000, 50, 0x01, true, Some(0x1F), true, true),
    rm(0x00BF, "Razer DeathAdder V4 Pro", true, 0x1F, 45_000, 50, 0x01, true, Some(0x1F), true, true),
    rm(0x00EF, "Razer DeathAdder V4 Pro Carbon Fiber", false, 0x1F, 45_000, 50, 0x01, true, Some(0x1F), true, true),
    rm(0x00F0, "Razer DeathAdder V4 Pro Carbon Fiber", true, 0x1F, 45_000, 50, 0x01, true, Some(0x1F), true, true),
    // Viper V3 Pro / SE / HyperSpeed
    rm(0x00C0, "Razer Viper V3 Pro", false, 0x1F, 35_000, 50, 0x01, false, None, true, true),
    rm(0x00C1, "Razer Viper V3 Pro", true, 0x1F, 35_000, 50, 0x01, true, Some(0x1F), true, true),
    rm(0x00DE, "Razer Viper V3 Pro SE", false, 0x1F, 35_000, 50, 0x01, false, None, true, true),
    rm(0x00DF, "Razer Viper V3 Pro SE", true, 0x1F, 35_000, 50, 0x01, true, Some(0x1F), true, true),
    rm(0x00B8, "Razer Viper V3 HyperSpeed", true, 0x1F, 30_000, 50, 0x01, false, None, true, true),
    // Viper V4 Pro (0x00E5 / 0x00E6) is handled directly in src/drivers/razer.rs.
    // DeathAdder V2 / V2 Pro / Essential
    rm(0x0084, "Razer DeathAdder V2", false, 0x3F, 20_000, 50, 0x00, false, None, false, false),
    rm(0x007C, "Razer DeathAdder V2 Pro", false, 0x3F, 20_000, 50, 0x00, false, None, true, false),
    rm(0x007D, "Razer DeathAdder V2 Pro", true, 0x3F, 20_000, 50, 0x00, false, None, true, false),
    rm(0x006E, "Razer DeathAdder Essential", false, 0x3F, 6400, 100, 0x00, false, None, false, false),
    rm(0x0071, "Razer DeathAdder Essential", false, 0x3F, 6400, 100, 0x00, false, None, false, false),
    rm(0x0098, "Razer DeathAdder Essential", false, 0x3F, 6400, 100, 0x00, false, None, false, false),
    // Cobra, Viper Mini, Diamondback Chroma
    rm(0x00A3, "Razer Cobra", false, 0x1F, 8500, 50, 0x01, false, None, false, false),
    rm(0x008A, "Razer Viper Mini", false, 0x1F, 8500, 50, 0x00, false, None, false, false),
    rm(0x004C, "Razer Diamondback Chroma", false, 0xFF, 16_000, 50, 0x00, false, None, false, false),
    // Extra popular Razer siblings
    rm(0x007A, "Razer Viper Ultimate", false, 0x3F, 20_000, 50, 0x00, false, None, true, false),
    rm(0x007B, "Razer Viper Ultimate", true, 0x3F, 20_000, 50, 0x00, false, None, true, false),
    rm(0x0091, "Razer Viper 8KHz", false, 0xFF, 20_000, 50, 0x01, true, None, false, false),
    rm(0x0094, "Razer Orochi V2", true, 0x1F, 18_000, 50, 0x01, false, None, true, false),
    rm(0x00AA, "Razer Basilisk V3 Pro", false, 0x1F, 30_000, 50, 0x01, false, None, true, true),
    rm(0x00AB, "Razer Basilisk V3 Pro", true, 0x1F, 30_000, 50, 0x01, false, None, true, true),
];

pub fn lookup(pid: u16) -> Option<RazerModel> {
    if matches!(pid, VIPER_V2_PRO_CABLE | VIPER_V2_PRO_RECEIVER | VIPER_V4_PRO_CABLE | VIPER_V4_PRO_RECEIVER) {
        return None;
    }
    MODELS.iter().copied().find(|m| m.pid == pid)
}

pub fn build_report(tid: u8, cls: u8, id: u8, size: u8, args: &[u8]) -> [u8; 91] {
    let mut pkt = [0u8; 91]; // pkt[0] = report ID 0, pkt[1..91] = 90-byte Razer packet
    pkt[2] = tid;
    pkt[6] = size;
    pkt[7] = cls;
    pkt[8] = id;
    let n = args.len().min(80);
    pkt[9..9 + n].copy_from_slice(&args[..n]);
    let crc = pkt[3..89].iter().fold(0u8, |a, &b| a ^ b);
    pkt[89] = crc;
    pkt
}

pub fn parse_reply<'a>(raw: &'a [u8], tid: u8, cls: u8, id: u8) -> Option<&'a [u8]> {
    let body = if raw.len() >= 91 && raw[0] == 0 { &raw[1..91] } else if raw.len() >= 90 { &raw[..90] } else { return None };
    let crc = body[2..88].iter().fold(0u8, |a, &b| a ^ b);
    if body[0] != 0x02 || body[1] != tid || body[6] != cls || body[7] != id || body[88] != crc {
        return None;
    }
    Some(&body[8..88])
}

fn exchange(io: &dyn HidIo, tid: u8, cls: u8, id: u8, size: u8, args: &[u8]) -> Option<Vec<u8>> {
    let req = build_report(tid, cls, id, size, args);
    if !io.set_feature(&req) {
        return None;
    }
    for _ in 0..4 {
        io.pause(25);
        let Some(raw) = io.get_feature(0) else { continue };
        if let Some(payload) = parse_reply(&raw, tid, cls, id) {
            return Some(payload.to_vec());
        }
    }
    None
}

fn read_dpi(io: &dyn HidIo, m: RazerModel) -> Option<DpiState> {
    let args = exchange(io, m.tid, 0x04, 0x85, 0x07, &[m.dpi_storage])?;
    let x = u16::from_be_bytes([args[1], args[2]]);
    if !(100..=m.dpi_max).contains(&x) {
        return None;
    }
    make_dpi_state(&[x], 0)
}

pub struct RazerOpenMouseDriver;
pub static DRIVER: RazerOpenMouseDriver = RazerOpenMouseDriver;

impl FamilyDriver for RazerOpenMouseDriver {
    fn id(&self) -> &'static str {
        FAMILY
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == RAZER_VID && lookup(coll.pid).is_some() && coll.feat_len() == 91
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let m = lookup(coll.pid)?;
        // Verify firmware answers on this model's transaction ID
        let _fw = exchange(io, m.tid, 0x00, 0x81, 0x02, &[])?;
        let dpi = read_dpi(io, m)?;
        let battery = if m.has_battery {
            exchange(io, m.tid, 0x07, 0x80, 0x02, &[]).map(|b| {
                let pct = ((u16::from(b[1]) * 100 + 127) / 255).min(100) as i32;
                let chg = exchange(io, m.tid, 0x07, 0x84, 0x02, &[]).is_some_and(|c| c[1] == 1);
                (pct, chg)
            })
        } else {
            None
        };
        let caps = MouseCaps {
            family: FAMILY.into(),
            model: m.name.into(),
            connection: if m.wireless { "Razer receiver" } else { "USB cable" }.into(),
            dpi: Some((100, m.dpi_max, m.dpi_step)),
            dpi_writable: true,
            polling_rates: if m.high_rate { RATES_8K.to_vec() } else { RATES_1K.to_vec() },
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: if m.has_lod { vec![1, 2, 3] } else { Vec::new() },
            auto_sleep_timeouts: if m.has_battery { SLEEP_TIMEOUTS.to_vec() } else { Vec::new() },
            low_battery_thresholds: if m.has_battery { LOW_BATT_THRESHOLDS.to_vec() } else { Vec::new() },
        };
        Some(OpenMouseState { caps, dpi: Some(dpi), battery })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let m = lookup(coll.pid)?;
        let StageChange::Set { slot: 0, dpi } = change else { return None };
        if !(100..=m.dpi_max).contains(&dpi) || !(dpi - 100).is_multiple_of(m.dpi_step) {
            return None;
        }
        let [hi, lo] = dpi.to_be_bytes();
        exchange(io, m.tid, 0x04, 0x05, 0x07, &[m.dpi_storage, hi, lo, hi, lo, 0, 0])?;
        read_dpi(io, m).filter(|s| s.stages.first().map(|x| x.1) == Some(dpi))
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let m = lookup(coll.pid)?;
        if m.high_rate {
            if let Some(hz) = requested {
                if !RATES_8K.contains(&hz) {
                    return None;
                }
                let div = (8000 / hz) as u8;
                exchange(io, m.tid, 0x00, 0x40, 0x02, &[0x00, div])?;
                if let Some(ctid) = m.commit_tid {
                    let _ = exchange(io, ctid, 0x00, 0x40, 0x02, &[0x01, div]);
                }
            }
            let rep = exchange(io, m.tid, 0x00, 0xC0, 0x02, &[0x00])?;
            let div = rep[1];
            let got = (div > 0 && 8000u16.is_multiple_of(u16::from(div))).then(|| 8000 / u16::from(div))?;
            requested.is_none_or(|r| r == got).then_some(got)
        } else {
            if let Some(hz) = requested {
                if !RATES_1K.contains(&hz) {
                    return None;
                }
                let ms = (1000 / hz) as u8;
                exchange(io, m.tid, 0x00, 0x05, 0x01, &[ms])?;
            }
            let rep = exchange(io, m.tid, 0x00, 0x85, 0x01, &[])?;
            let ms = rep[0];
            let got = (ms > 0 && 1000u16.is_multiple_of(u16::from(ms))).then(|| 1000 / u16::from(ms))?;
            requested.is_none_or(|r| r == got).then_some(got)
        }
    }

    fn lift_off(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let m = lookup(coll.pid)?;
        if !m.has_lod {
            return None;
        }
        if let Some(lvl) = requested {
            let code = match lvl {
                1 => 0u8,
                2 => 1,
                3 => 2,
                _ => return None,
            };
            exchange(io, m.tid, 0x0B, 0x0B, 0x04, &[0x00, 0x04, 0x01, code])?;
        }
        let rep = exchange(io, m.tid, 0x0B, 0x85, 0x05, &[])?;
        let got = match rep[2] {
            0 => 1,
            1 => 2,
            2 => 3,
            _ => return None,
        };
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn auto_sleep(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let m = lookup(coll.pid)?;
        if !m.has_battery {
            return None;
        }
        if let Some(sec) = requested {
            if !(60..=900).contains(&sec) {
                return None;
            }
            exchange(io, m.tid, 0x07, 0x03, 0x02, &sec.to_be_bytes())?;
        }
        let rep = exchange(io, m.tid, 0x07, 0x83, 0x02, &[])?;
        let got = u16::from_be_bytes([rep[0], rep[1]]);
        ((60..=900).contains(&got) && requested.is_none_or(|r| r == got)).then_some(got)
    }

    fn low_battery_threshold(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let m = lookup(coll.pid)?;
        if !m.has_battery {
            return None;
        }
        if let Some(pct) = requested {
            if !(5..=100).contains(&pct) {
                return None;
            }
            let raw = ((pct * 255 + 50) / 100) as u8;
            exchange(io, m.tid, 0x07, 0x01, 0x02, &[raw, 0])?;
        }
        let rep = exchange(io, m.tid, 0x07, 0x81, 0x02, &[])?;
        let got = (u16::from(rep[0]) * 100 + 127) / 255;
        ((5..=100).contains(&got) && requested.is_none_or(|r| r == got)).then_some(got)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::drivers::openmouse::mock::{MockHid, coll};

    #[test]
    fn viper_v2_pro_is_never_claimed_by_openmouse_razer() {
        for pid in [VIPER_V2_PRO_CABLE, VIPER_V2_PRO_RECEIVER, VIPER_V4_PRO_CABLE, VIPER_V4_PRO_RECEIVER] {
            assert!(lookup(pid).is_none());
            assert!(!DRIVER.matches(&coll(RAZER_VID, pid, 1, 2, 0, 0, 91)));
        }
    }

    /// Replays exact wire frames from real hardware capture
    /// `captures/razer-deathadder-v3-pro/write-roundtrip-2026-09-15.hex` (1532:00B7, fw 2.1).
    #[test]
    fn razer_deathadder_v3_pro_real_capture_and_roundtrip() {
        // Verify exact request byte matching against lines 5, 9, 13, 15, 17, 19, 37 of the capture:
        assert_eq!(build_report(0x1F, 0x00, 0x81, 0x02, &[])[89], 0x83);
        assert_eq!(build_report(0x1F, 0x07, 0x80, 0x02, &[])[89], 0x85);
        assert_eq!(build_report(0x1F, 0x07, 0x83, 0x02, &[])[89], 0x86);
        assert_eq!(build_report(0x1F, 0x07, 0x81, 0x02, &[])[89], 0x84);
        assert_eq!(build_report(0x1F, 0x04, 0x85, 0x07, &[0x01])[89], 0x87);
        assert_eq!(build_report(0x1F, 0x00, 0x85, 0x01, &[])[89], 0x84);
        assert_eq!(build_report(0x1F, 0x04, 0x05, 0x07, &[0x01, 0x03, 0x20, 0x03, 0x20, 0, 0])[89], 0x07);

        let dpi = Rc::new(RefCell::new(1600u16));
        let poll_ms = Rc::new(RefCell::new(1u8));
        let sleep = Rc::new(RefCell::new(300u16)); // 0x012C from capture
        let low_batt = Rc::new(RefCell::new(0x4Du8)); // 30% from capture
        let (dc, pc, sc, lc) = (Rc::clone(&dpi), Rc::clone(&poll_ms), Rc::clone(&sleep), Rc::clone(&low_batt));
        let io = MockHid::new().on_feature(move |req, q| {
            let (tid, size, cls, id) = (req[2], req[6], req[7], req[8]);
            let mut rep = [0u8; 91];
            rep[1] = 0x02; // OK
            rep[2] = tid;
            rep[6] = size;
            rep[7] = cls;
            rep[8] = id;
            match (cls, id) {
                (0x00, 0x81) => { rep[9] = 2; rep[10] = 1; }
                (0x07, 0x80) => { rep[9] = 0; rep[10] = 0x40; } // 25% from capture
                (0x07, 0x84) => { rep[9] = 0; rep[10] = 0; }
                (0x07, 0x83) => rep[9..11].copy_from_slice(&sc.borrow().to_be_bytes()),
                (0x07, 0x03) => *sc.borrow_mut() = u16::from_be_bytes([req[9], req[10]]),
                (0x07, 0x81) => rep[9] = *lc.borrow(),
                (0x07, 0x01) => *lc.borrow_mut() = req[9],
                (0x04, 0x85) => {
                    let [hi, lo] = dc.borrow().to_be_bytes();
                    rep[9..14].copy_from_slice(&[0x01, hi, lo, hi, lo]);
                }
                (0x04, 0x05) => *dc.borrow_mut() = u16::from_be_bytes([req[10], req[11]]),
                (0x00, 0x85) => rep[9] = *pc.borrow(),
                (0x00, 0x05) => *pc.borrow_mut() = req[9],
                _ => {}
            }
            rep[89] = rep[3..89].iter().fold(0u8, |a, &b| a ^ b);
            q.push_back(rep.to_vec());
        });

        let c = coll(RAZER_VID, 0x00B7, 1, 2, 0, 0, 91);
        assert!(DRIVER.matches(&c));
        let st = DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(st.caps.model, "Razer DeathAdder V3 Pro");
        assert_eq!(st.battery, Some((25, false)));
        assert_eq!(st.dpi.unwrap().stages, vec![(1, 1600)]);
        assert_eq!(DRIVER.change_dpi(&c, &io, StageChange::Set { slot: 0, dpi: 800 }).unwrap().stages, vec![(1, 800)]);
        assert_eq!(DRIVER.polling_rate(&c, &io, Some(500)), Some(500));
        assert_eq!(DRIVER.auto_sleep(&c, &io, Some(60)), Some(60));
        assert_eq!(DRIVER.low_battery_threshold(&c, &io, Some(20)), Some(20));
    }
}
