//! CompX page/command 0x373E ecosystem (sharing WLMouse's 64-byte feature-report codec):
//! - Lamzu Maya X (0x001C/0x001D/0x001E), Inca (0x0009/0x000F/0x0010), Thorn, Paro
//! - Attack Shark R5 Ultra (0x0046/0x0047), R3/X6 siblings (0x0021/0x0022/0x003A/0x003B)
//! - CRDRAKO KO-ONE (0x006A/0x006B)
//! - LunaFury LUNA33 (0x0032/0x0033/0x0054/0x0084)
//! - Vancer Akitsu (0x0009/0x000A/0x0066/0x0067)
//! - RAWM Leviathan V4 GT (0x0098/0x0099)
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/lamzu/index.ts & src/drivers/lamzu/hid.ts.
use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::drivers::openmouse::wlmouse::compx_exchange;
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, apply_stage_change, make_dpi_state};
use crate::hid::HidColl;

pub const FAMILY: &str = "lamzu-compx";
pub const LAMZU_VID: u16 = 0x373E;
const PAGE_DEVICE: u8 = 0x00;
const PAGE_PROFILE: u8 = 0x01;
const SLEEP_TIMEOUTS: &[u16] = &[30, 60, 120, 300, 600, 900];

#[derive(Clone, Copy)]
struct LamzuModel {
    pid: u16,
    name: &'static str,
    wireless: bool,
    target: u8,
    dpi_max: u16,
    max_poll: u16,
}

const MODELS: &[LamzuModel] = &[
    LamzuModel { pid: 0x001C, name: "Lamzu Maya X", wireless: false, target: 0x00, dpi_max: 30_000, max_poll: 1000 },
    LamzuModel { pid: 0x001D, name: "Lamzu Maya X", wireless: true, target: 0x02, dpi_max: 30_000, max_poll: 1000 },
    LamzuModel { pid: 0x001E, name: "Lamzu Maya X", wireless: true, target: 0x02, dpi_max: 30_000, max_poll: 8000 },
    LamzuModel { pid: 0x0009, name: "Lamzu Inca", wireless: false, target: 0x00, dpi_max: 30_000, max_poll: 1000 },
    LamzuModel { pid: 0x000F, name: "Lamzu Inca", wireless: true, target: 0x02, dpi_max: 30_000, max_poll: 1000 },
    LamzuModel { pid: 0x0010, name: "Lamzu Inca", wireless: true, target: 0x02, dpi_max: 30_000, max_poll: 8000 },
    LamzuModel { pid: 0x0046, name: "Attack Shark R5 Ultra", wireless: false, target: 0x00, dpi_max: 42_000, max_poll: 1000 },
    LamzuModel { pid: 0x0047, name: "Attack Shark R5 Ultra", wireless: true, target: 0x02, dpi_max: 42_000, max_poll: 8000 },
    LamzuModel { pid: 0x0021, name: "Attack Shark Wireless", wireless: false, target: 0x00, dpi_max: 42_000, max_poll: 1000 },
    LamzuModel { pid: 0x0022, name: "Attack Shark Wireless", wireless: true, target: 0x02, dpi_max: 42_000, max_poll: 8000 },
    LamzuModel { pid: 0x003A, name: "Attack Shark Wireless", wireless: false, target: 0x00, dpi_max: 42_000, max_poll: 1000 },
    LamzuModel { pid: 0x003B, name: "Attack Shark Wireless", wireless: true, target: 0x02, dpi_max: 42_000, max_poll: 8000 },
    LamzuModel { pid: 0x006A, name: "CRDRAKO KO-ONE", wireless: false, target: 0x00, dpi_max: 30_000, max_poll: 8000 },
    LamzuModel { pid: 0x006B, name: "CRDRAKO KO-ONE", wireless: true, target: 0x02, dpi_max: 30_000, max_poll: 8000 },
    LamzuModel { pid: 0x0032, name: "LunaFury LUNA33", wireless: false, target: 0x00, dpi_max: 30_000, max_poll: 1000 },
    LamzuModel { pid: 0x0033, name: "LunaFury LUNA33", wireless: true, target: 0x02, dpi_max: 30_000, max_poll: 8000 },
    LamzuModel { pid: 0x0054, name: "LunaFury LUNA33", wireless: true, target: 0x02, dpi_max: 30_000, max_poll: 8000 },
    LamzuModel { pid: 0x0084, name: "LunaFury LUNA33", wireless: true, target: 0x02, dpi_max: 30_000, max_poll: 8000 },
    LamzuModel { pid: 0x000A, name: "Vancer Akitsu", wireless: true, target: 0x02, dpi_max: 26_000, max_poll: 8000 },
    LamzuModel { pid: 0x0066, name: "Vancer Akitsu", wireless: false, target: 0x00, dpi_max: 30_000, max_poll: 1000 },
    LamzuModel { pid: 0x0067, name: "Vancer Akitsu", wireless: true, target: 0x02, dpi_max: 30_000, max_poll: 8000 },
    LamzuModel { pid: 0x0098, name: "RAWM Leviathan V4 GT", wireless: false, target: 0x00, dpi_max: 30_000, max_poll: 8000 },
    LamzuModel { pid: 0x0099, name: "RAWM Leviathan V4 GT", wireless: true, target: 0x02, dpi_max: 30_000, max_poll: 8000 },
];

fn lookup(pid: u16) -> Option<LamzuModel> {
    MODELS.iter().copied().find(|m| m.pid == pid)
}

fn read_dpi(io: &dyn HidIo, target: u8) -> Option<DpiState> {
    let profile = compx_exchange(io, target, 1, PAGE_DEVICE, 0x85, &[]).and_then(|p| p.first().copied()).unwrap_or(1);
    let raw = compx_exchange(io, target, 0x1A, PAGE_PROFILE, 0x81, &[profile, 6])?;
    if raw.len() < 2 {
        return None;
    }
    let count = usize::from(raw[1]).clamp(1, 6);
    let mut vals = Vec::with_capacity(count);
    for i in 0..count {
        let o = 2 + i * 4;
        if o + 3 < raw.len() {
            let x = u16::from_be_bytes([raw[o], raw[o + 1]]);
            if x > 0 {
                vals.push(x);
            }
        }
    }
    let active = compx_exchange(io, target, 2, PAGE_PROFILE, 0x82, &[profile])
        .and_then(|p| p.get(1).copied())
        .map(|a| usize::from(a.saturating_sub(1)))
        .unwrap_or(0);
    make_dpi_state(&vals, active)
}

pub struct LamzuDriver;
pub static DRIVER: LamzuDriver = LamzuDriver;

impl FamilyDriver for LamzuDriver {
    fn id(&self) -> &'static str {
        FAMILY
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == LAMZU_VID && lookup(coll.pid).is_some() && coll.feat_len() >= 64
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let m = lookup(coll.pid)?;
        let dpi = read_dpi(io, m.target)?;
        let battery = compx_exchange(io, m.target, 2, PAGE_DEVICE, 0x83, &[]).and_then(|b| {
            if b.len() >= 2 && b[1] <= 100 { Some((i32::from(b[1]), b[0] == 1)) } else { None }
        });
        let rates: Vec<u16> = [125, 250, 500, 1000, 2000, 4000, 8000].into_iter().filter(|&r| r <= m.max_poll).collect();
        let caps = MouseCaps {
            family: FAMILY.into(),
            model: m.name.into(),
            connection: if m.wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((50, m.dpi_max, 50)),
            dpi_writable: true,
            polling_rates: rates,
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 5,
            lift_off_levels: vec![1, 2, 3],
            auto_sleep_timeouts: if m.wireless { SLEEP_TIMEOUTS.to_vec() } else { Vec::new() },
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: Some(dpi), battery })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let m = lookup(coll.pid)?;
        let profile = compx_exchange(io, m.target, 1, PAGE_DEVICE, 0x85, &[]).and_then(|p| p.first().copied()).unwrap_or(1);
        let cur = read_dpi(io, m.target)?;
        let mut vals: Vec<u16> = cur.stages.iter().map(|s| s.1).collect();
        let mut active = cur.active;
        if !apply_stage_change(&mut vals, &mut active, change, 50, m.dpi_max, 50, 5) {
            return None;
        }
        let mut args = vec![profile, vals.len() as u8];
        for &d in &vals {
            let [hi, lo] = d.to_be_bytes();
            args.extend_from_slice(&[hi, lo, hi, lo]);
        }
        compx_exchange(io, m.target, args.len() as u8, PAGE_PROFILE, 0x01, &args)?;
        read_dpi(io, m.target).filter(|s| s.stages.len() == vals.len())
    }

    fn select_dpi_stage(&self, coll: &HidColl, io: &dyn HidIo, slot: usize) -> Option<DpiState> {
        let m = lookup(coll.pid)?;
        let profile = compx_exchange(io, m.target, 1, PAGE_DEVICE, 0x85, &[]).and_then(|p| p.first().copied()).unwrap_or(1);
        compx_exchange(io, m.target, 2, PAGE_PROFILE, 0x02, &[profile, (slot + 1) as u8])?;
        read_dpi(io, m.target).filter(|s| s.active == slot)
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let m = lookup(coll.pid)?;
        let profile = compx_exchange(io, m.target, 1, PAGE_DEVICE, 0x85, &[]).and_then(|p| p.first().copied()).unwrap_or(1);
        if let Some(hz) = requested {
            if hz > m.max_poll {
                return None;
            }
            let code = match hz {
                125 => 0x08u8,
                250 => 0x04,
                500 => 0x02,
                1000 => 0x01,
                2000 => 0x20,
                4000 => 0x40,
                8000 => 0x80,
                _ => return None,
            };
            compx_exchange(io, m.target, 2, PAGE_PROFILE, 0x00, &[profile, code])?;
        }
        let rep = compx_exchange(io, m.target, 2, PAGE_PROFILE, 0x80, &[profile])?;
        let got = match *rep.get(1)? {
            0x08 => 125,
            0x04 => 250,
            0x02 => 500,
            0x01 | 0x10 => 1000,
            0x20 => 2000,
            0x40 => 4000,
            0x80 => 8000,
            _ => return None,
        };
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn lift_off(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let m = lookup(coll.pid)?;
        let profile = compx_exchange(io, m.target, 1, PAGE_DEVICE, 0x85, &[]).and_then(|p| p.first().copied()).unwrap_or(1);
        if let Some(lvl) = requested {
            let wire = match lvl {
                1 => 0x87u8,
                2 => 0x01,
                3 => 0x02,
                _ => return None,
            };
            compx_exchange(io, m.target, 2, PAGE_PROFILE, 0x08, &[profile, wire])?;
        }
        let rep = compx_exchange(io, m.target, 3, PAGE_PROFILE, 0x88, &[profile])?;
        let raw = *rep.get(1)?;
        let got = if (raw & 0x80) != 0 { 1 } else if raw == 1 { 2 } else { 3 };
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn auto_sleep(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let m = lookup(coll.pid)?;
        let profile = compx_exchange(io, m.target, 1, PAGE_DEVICE, 0x85, &[]).and_then(|p| p.first().copied()).unwrap_or(1);
        if let Some(sec) = requested {
            let [hi, lo] = sec.to_be_bytes();
            compx_exchange(io, m.target, 3, PAGE_DEVICE, 0x07, &[profile, hi, lo])?;
        }
        let rep = compx_exchange(io, m.target, 3, PAGE_DEVICE, 0x87, &[profile])?;
        let sec = u16::from_be_bytes([*rep.get(1)?, *rep.get(2)?]);
        (sec > 0 && sec < 0xFF00 && requested.is_none_or(|r| r == sec)).then_some(sec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::openmouse::mock::{MockHid, coll};

    #[test]
    fn lamzu_maya_x_and_crdrako_recognition() {
        let io = MockHid::new().on_feature(|req, q| {
            let (page, cmd) = (req[5], req[6]);
            let mut rep = vec![0u8; 65];
            rep[1] = 0xA1;
            rep[5] = page;
            rep[6] = cmd;
            match (page, cmd) {
                (0, 0x85) => { rep[4] = 1; rep[7] = 1; }
                (0, 0x83) => { rep[4] = 2; rep[7] = 0; rep[8] = 88; }
                (1, 0x81) => {
                    rep[4] = 6;
                    rep[7] = 1;
                    rep[8] = 1;
                    rep[9..13].copy_from_slice(&[0x06, 0x40, 0x06, 0x40]); // 1600
                }
                (1, 0x82) => { rep[4] = 2; rep[7] = 1; rep[8] = 1; }
                (1, 0x80) => { rep[4] = 2; rep[7] = 1; rep[8] = 0x80; } // 8000 Hz
                _ => { rep[4] = 0; }
            }
            q.push_back(rep);
        });
        let maya = coll(LAMZU_VID, 0x001E, 0xFF00, 1, 0, 0, 65);
        assert!(DRIVER.matches(&maya));
        let st = DRIVER.probe(&maya, &io, "").unwrap();
        assert_eq!(st.caps.model, "Lamzu Maya X");
        assert_eq!(st.battery, Some((88, false)));
        assert_eq!(DRIVER.polling_rate(&maya, &io, None), Some(8000));

        let ko = coll(LAMZU_VID, 0x006B, 0xFF00, 1, 0, 0, 65);
        let st2 = DRIVER.probe(&ko, &io, "").unwrap();
        assert_eq!(st2.caps.model, "CRDRAKO KO-ONE");

        let r5 = coll(LAMZU_VID, 0x0047, 0xFF00, 1, 0, 0, 65);
        let st3 = DRIVER.probe(&r5, &io, "").unwrap();
        assert_eq!(st3.caps.model, "Attack Shark R5 Ultra");
        assert_eq!(st3.caps.dpi, Some((50, 42_000, 50)));
    }
}
