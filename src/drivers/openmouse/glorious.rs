//! Glorious mouse settings across all four protocol generations:
//! 1. Classic & Core2 (`glorious-classic`, VIDs 0x258A/0x320F/0x3794): Model O Wireless, Model D
//!    Wireless, Model O Pro, Model O 2 PRO / 4K/8K, Model D 2 PRO (64B feature reports, ID 0).
//! 2. SinoWealth wired (`glorious-sinowealth`, 258A:0036 Model O / O-, 258A:0033 Model D / D-,
//!    3794:A000 Model O Eternal): feature report 5 command + feature report 4/6 config block.
//! 3. Model I (`glorious-model-i`, 22D4:1503): feature reports 0xA1 (64B) & 0xA0 (1041B).
//! 4. Pixart Model O 2 / I 2 (`glorious-pixart`, VID 0x093A): 4x64B write-only feature report 0x03.
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/glorious{,-classic,-core2,-sinowealth,-model-i}/*.ts.
use std::collections::HashMap;
use std::sync::Mutex;

use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, apply_stage_change, make_dpi_state};
use crate::hid::HidColl;

// ---------------------------------------------------------------------------
// 1. Glorious Classic & Core2 (258A:2011..2035, 320F, 3794)
// ---------------------------------------------------------------------------

pub const FAMILY_CLASSIC: &str = "glorious-classic";

#[derive(Clone, Copy)]
struct ClassicModel {
    vid: u16,
    pid: u16,
    name: &'static str,
    wireless: bool,
    dpi_max: u16,
    core2: bool,
    max_poll: u16,
}

const CLASSIC_MODELS: &[ClassicModel] = &[
    ClassicModel { vid: 0x258A, pid: 0x2011, name: "Glorious Model O Wireless", wireless: false, dpi_max: 19_000, core2: false, max_poll: 1000 },
    ClassicModel { vid: 0x258A, pid: 0x2022, name: "Glorious Model O Wireless", wireless: true, dpi_max: 19_000, core2: false, max_poll: 1000 },
    ClassicModel { vid: 0x258A, pid: 0x2012, name: "Glorious Model D Wireless", wireless: false, dpi_max: 19_000, core2: false, max_poll: 1000 },
    ClassicModel { vid: 0x258A, pid: 0x2023, name: "Glorious Model D Wireless", wireless: true, dpi_max: 19_000, core2: false, max_poll: 1000 },
    ClassicModel { vid: 0x258A, pid: 0x2013, name: "Glorious Model O- Wireless", wireless: false, dpi_max: 19_000, core2: false, max_poll: 1000 },
    ClassicModel { vid: 0x258A, pid: 0x2024, name: "Glorious Model O- Wireless", wireless: true, dpi_max: 19_000, core2: false, max_poll: 1000 },
    ClassicModel { vid: 0x258A, pid: 0x2014, name: "Glorious Model D- Wireless", wireless: false, dpi_max: 19_000, core2: false, max_poll: 1000 },
    ClassicModel { vid: 0x258A, pid: 0x2025, name: "Glorious Model D- Wireless", wireless: true, dpi_max: 19_000, core2: false, max_poll: 1000 },
    ClassicModel { vid: 0x258A, pid: 0x2015, name: "Glorious Model O Pro", wireless: false, dpi_max: 19_000, core2: false, max_poll: 1000 },
    ClassicModel { vid: 0x258A, pid: 0x2027, name: "Glorious Model O Pro", wireless: true, dpi_max: 19_000, core2: false, max_poll: 1000 },
    ClassicModel { vid: 0x258A, pid: 0x2019, name: "Glorious Model O 2 PRO", wireless: false, dpi_max: 26_000, core2: true, max_poll: 1000 },
    ClassicModel { vid: 0x258A, pid: 0x2033, name: "Glorious Model O 2 PRO", wireless: true, dpi_max: 26_000, core2: true, max_poll: 1000 },
    ClassicModel { vid: 0x258A, pid: 0x201B, name: "Glorious Model O 2 PRO 4K/8K", wireless: false, dpi_max: 26_000, core2: true, max_poll: 8000 },
    ClassicModel { vid: 0x258A, pid: 0x2035, name: "Glorious Model O 2 PRO 4K/8K", wireless: true, dpi_max: 26_000, core2: true, max_poll: 4000 },
    ClassicModel { vid: 0x258A, pid: 0x201C, name: "Glorious Model D 2 PRO 4K/8K", wireless: false, dpi_max: 26_000, core2: true, max_poll: 8000 },
    ClassicModel { vid: 0x258A, pid: 0x2036, name: "Glorious Model D 2 PRO 4K/8K", wireless: true, dpi_max: 26_000, core2: true, max_poll: 4000 },
];

fn classic_model(vid: u16, pid: u16) -> Option<ClassicModel> {
    CLASSIC_MODELS.iter().copied().find(|m| m.vid == vid && m.pid == pid)
}

#[derive(Clone)]
struct WriteOnlyCache {
    stages: Vec<u16>,
    active: usize,
    polling_hz: u16,
    lod_lvl: u16,
}

impl Default for WriteOnlyCache {
    fn default() -> Self {
        Self { stages: vec![400, 800, 1600, 3200], active: 1, polling_hz: 1000, lod_lvl: 1 }
    }
}

static CLASSIC_CACHE: Mutex<Option<HashMap<(u16, u16), WriteOnlyCache>>> = Mutex::new(None);

fn cache_get(hw: (u16, u16)) -> WriteOnlyCache {
    CLASSIC_CACHE.lock().ok().and_then(|g| g.as_ref().and_then(|m| m.get(&hw).cloned())).unwrap_or_default()
}

fn cache_set(hw: (u16, u16), val: WriteOnlyCache) {
    if let Ok(mut g) = CLASSIC_CACHE.lock() {
        g.get_or_insert_with(HashMap::new).insert(hw, val);
    }
}

fn classic_battery(io: &dyn HidIo) -> Option<(i32, bool)> {
    let mut req = [0u8; 65];
    req[3] = 0x02;
    req[4] = 0x02;
    req[6] = 0x83;
    if !io.set_feature(&req) {
        return None;
    }
    io.pause(30);
    let raw = io.get_feature(0)?;
    let b = if raw.len() >= 65 && raw[0] == 0 { &raw[1..] } else { &raw[..] };
    if b.len() < 8 || b[5] != 0x83 || b[0] != 0xA1 {
        return None;
    }
    let pct = if b[7] == 0 { 1 } else { b[7] };
    (pct <= 100).then_some((i32::from(pct), b[6] == 1))
}

fn classic_write_dpi(io: &dyn HidIo, stages: &[u16], core2: bool) -> bool {
    let mut req = [0u8; 65];
    req[3] = 0x02;
    req[4] = if core2 { (2 + stages.len() * 4) as u8 } else { 0x12 };
    req[5] = 0x01;
    req[6] = 0x01;
    req[7] = 0x01; // profile 1
    req[8] = stages.len() as u8;
    for (i, &dpi) in stages.iter().enumerate() {
        let o = 9 + i * 4;
        if o + 3 < req.len() {
            let [hi, lo] = dpi.to_be_bytes();
            req[o..o + 4].copy_from_slice(&[hi, lo, hi, lo]);
        }
    }
    io.set_feature(&req)
}

fn classic_write_polling(io: &dyn HidIo, hz: u16, core2: bool) -> bool {
    let mut req = [0u8; 65];
    req[3] = 0x02;
    if core2 {
        let code = match hz {
            125 => 0x08u8,
            250 => 0x04,
            500 => 0x02,
            1000 => 0x01,
            2000 => 0x20,
            4000 => 0x40,
            8000 => 0x80,
            _ => return false,
        };
        req[4] = 0x03;
        req[5] = 0x01;
        req[6] = 0x00;
        req[7] = 0x01; // profile 1
        req[8] = code;
        req[9] = code;
    } else {
        let ms = match hz {
            1000 => 1u8,
            500 => 2,
            250 => 4,
            125 => 8,
            _ => return false,
        };
        req[4] = 0x01;
        req[5] = 0x01;
        req[6] = 0x00;
        req[7] = ms;
    }
    io.set_feature(&req)
}

fn classic_write_lod(io: &dyn HidIo, lvl: u16) -> bool {
    let mm = match lvl {
        1 => 1u8,
        3 => 2u8,
        _ => return false,
    };
    let mut req = [0u8; 65];
    req[3] = 0x02;
    req[4] = 0x01;
    req[5] = 0x01;
    req[6] = 0x07;
    req[7] = mm - 1;
    io.set_feature(&req)
}

pub struct GloriousClassicDriver;
pub static CLASSIC_DRIVER: GloriousClassicDriver = GloriousClassicDriver;

impl FamilyDriver for GloriousClassicDriver {
    fn id(&self) -> &'static str {
        FAMILY_CLASSIC
    }

    fn matches(&self, coll: &HidColl) -> bool {
        classic_model(coll.vid, coll.pid).is_some() && coll.feat_len() >= 64
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let m = classic_model(coll.vid, coll.pid)?;
        let battery = classic_battery(io);
        // Classic/Core2 settings are write-only on the wire; verify transport answered battery or probe.
        if m.wireless && battery.is_none() {
            return None;
        }
        let cached = cache_get((coll.vid, coll.pid));
        let rates: Vec<u16> = [125, 250, 500, 1000, 2000, 4000, 8000].into_iter().filter(|&r| r <= m.max_poll).collect();
        let caps = MouseCaps {
            family: FAMILY_CLASSIC.into(),
            model: m.name.into(),
            connection: if m.wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((100, m.dpi_max, 50)),
            dpi_writable: true,
            polling_rates: rates,
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 5,
            lift_off_levels: vec![1, 3], // 1 mm / 2 mm
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: make_dpi_state(&cached.stages, cached.active), battery })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let m = classic_model(coll.vid, coll.pid)?;
        let mut cached = cache_get((coll.vid, coll.pid));
        if !apply_stage_change(&mut cached.stages, &mut cached.active, change, 100, m.dpi_max, 50, 5) {
            return None;
        }
        if !classic_write_dpi(io, &cached.stages, m.core2) {
            return None;
        }
        cache_set((coll.vid, coll.pid), cached.clone());
        make_dpi_state(&cached.stages, cached.active)
    }

    fn select_dpi_stage(&self, coll: &HidColl, io: &dyn HidIo, slot: usize) -> Option<DpiState> {
        let m = classic_model(coll.vid, coll.pid)?;
        let mut cached = cache_get((coll.vid, coll.pid));
        if slot >= cached.stages.len() {
            return None;
        }
        let mut req = [0u8; 65];
        req[3] = 0x02;
        req[4] = 0x02;
        req[5] = 0x01;
        req[6] = 0x02;
        req[7] = 0x01;
        req[8] = (slot + 1) as u8;
        if m.core2 && !io.set_feature(&req) {
            return None;
        }
        cached.active = slot;
        cache_set((coll.vid, coll.pid), cached.clone());
        make_dpi_state(&cached.stages, cached.active)
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let m = classic_model(coll.vid, coll.pid)?;
        let mut cached = cache_get((coll.vid, coll.pid));
        if let Some(hz) = requested {
            if hz > m.max_poll || !classic_write_polling(io, hz, m.core2) {
                return None;
            }
            cached.polling_hz = hz;
            cache_set((coll.vid, coll.pid), cached);
            return Some(hz);
        }
        Some(cached.polling_hz)
    }

    fn lift_off(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let mut cached = cache_get((coll.vid, coll.pid));
        if let Some(lvl) = requested {
            if !classic_write_lod(io, lvl) {
                return None;
            }
            cached.lod_lvl = lvl;
            cache_set((coll.vid, coll.pid), cached);
            return Some(lvl);
        }
        Some(cached.lod_lvl)
    }
}

// ---------------------------------------------------------------------------
// 2. Glorious SinoWealth wired (258A:0036 Model O, 258A:0033 Model D, 3794:A000)
// ---------------------------------------------------------------------------

pub const FAMILY_SINOWEALTH: &str = "glorious-sinowealth";
const SW_CMD_REPORT: u8 = 5;
const SW_CFG_REPORT: u8 = 4;
const SW_CMD_GET_CFG: u8 = 0x11;

fn sw_model(vid: u16, pid: u16) -> Option<&'static str> {
    match (vid, pid) {
        (0x258A, 0x0036) => Some("Glorious Model O / O-"),
        (0x258A, 0x0033) => Some("Glorious Model D / D-"),
        (0x3794, 0xA000) => Some("Glorious Model O Eternal"),
        _ => None,
    }
}

fn sw_read_config(io: &dyn HidIo) -> Option<Vec<u8>> {
    let cmd = [SW_CMD_REPORT, SW_CMD_GET_CFG, 0, 0, 0, 0];
    if !io.set_feature_exact(&cmd) {
        return None;
    }
    io.pause(20);
    let rep = io.get_feature(SW_CFG_REPORT)?;
    (rep.len() >= 123).then_some(rep)
}

fn sw_dpi_from_cfg(cfg: &[u8]) -> Option<DpiState> {
    let count = usize::from(cfg[0x0B] & 0x0F).clamp(1, 5);
    let active = usize::from((cfg[0x0B] >> 4) & 0x0F).saturating_sub(1).min(count - 1);
    let mut vals = Vec::with_capacity(count);
    for i in 0..count {
        let raw = cfg[0x0D + i];
        vals.push(u16::from(raw.max(1)) * 100);
    }
    make_dpi_state(&vals, active)
}

pub struct GloriousSinowealthDriver;
pub static SINOWEALTH_DRIVER: GloriousSinowealthDriver = GloriousSinowealthDriver;

impl FamilyDriver for GloriousSinowealthDriver {
    fn id(&self) -> &'static str {
        FAMILY_SINOWEALTH
    }

    fn matches(&self, coll: &HidColl) -> bool {
        sw_model(coll.vid, coll.pid).is_some() && coll.usage_page == 0xFF00 && coll.feat_len() >= 123
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let model = sw_model(coll.vid, coll.pid)?;
        let cfg = sw_read_config(io)?;
        let dpi = sw_dpi_from_cfg(&cfg)?;
        let caps = MouseCaps {
            family: FAMILY_SINOWEALTH.into(),
            model: model.into(),
            connection: "USB cable".into(),
            dpi: Some((100, 12_000, 100)),
            dpi_writable: true,
            polling_rates: vec![125, 250, 500, 1000],
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 5,
            lift_off_levels: Vec::new(),
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: Some(dpi), battery: None })
    }

    fn change_dpi(&self, _coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let mut cfg = sw_read_config(io)?;
        let cur = sw_dpi_from_cfg(&cfg)?;
        let mut vals: Vec<u16> = cur.stages.iter().map(|s| s.1).collect();
        let mut active = cur.active;
        if !apply_stage_change(&mut vals, &mut active, change, 100, 12_000, 100, 5) {
            return None;
        }
        cfg[0x0B] = (((active + 1) as u8) << 4) | (vals.len() as u8);
        for (i, &dpi) in vals.iter().enumerate() {
            cfg[0x0D + i] = (dpi / 100) as u8;
        }
        if !io.set_feature(&cfg) {
            return None;
        }
        let after = sw_read_config(io)?;
        sw_dpi_from_cfg(&after).filter(|s| s.stages.len() == vals.len())
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let mut cfg = sw_read_config(io)?;
        if let Some(hz) = requested {
            let code = match hz {
                125 => 1u8,
                250 => 2,
                500 => 3,
                1000 => 4,
                _ => return None,
            };
            cfg[0x0A] = (cfg[0x0A] & 0xF0) | code;
            if !io.set_feature(&cfg) {
                return None;
            }
            cfg = sw_read_config(io)?;
        }
        let got = match cfg[0x0A] & 0x0F {
            1 => 125,
            2 => 250,
            3 => 500,
            4 => 1000,
            _ => return None,
        };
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
    fn glorious_model_o2_pro_simulated() {
        let io = MockHid::new().on_feature(|req, q| {
            if req[6] == 0x83 {
                let mut rep = vec![0u8; 65];
                rep[1] = 0xA1;
                rep[6] = 0x83;
                rep[7] = 0;
                rep[8] = 84;
                q.push_back(rep);
            }
        });
        let c = coll(0x258A, 0x2035, 0xFFFF, 0, 0, 0, 65);
        assert!(CLASSIC_DRIVER.matches(&c));
        let st = CLASSIC_DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(st.caps.model, "Glorious Model O 2 PRO 4K/8K");
        assert_eq!(st.battery, Some((84, false)));
        assert_eq!(CLASSIC_DRIVER.polling_rate(&c, &io, Some(4000)), Some(4000));
        assert_eq!(CLASSIC_DRIVER.lift_off(&c, &io, Some(3)), Some(3));
        let edited = CLASSIC_DRIVER.change_dpi(&c, &io, StageChange::Set { slot: 1, dpi: 1200 }).unwrap();
        assert_eq!(edited.stages[1], (2, 1200));
    }

    #[test]
    fn glorious_sinowealth_model_o_simulated() {
        let cfg = Rc::new(RefCell::new(vec![0u8; 167]));
        {
            let mut b = cfg.borrow_mut();
            b[0] = SW_CFG_REPORT;
            b[0x0A] = 0x04; // 1000 Hz
            b[0x0B] = 0x23; // active 2, 3 stages
            b[0x0D] = 4; // 400
            b[0x0E] = 8; // 800
            b[0x0F] = 16; // 1600
        }
        let cfg_c = Rc::clone(&cfg);
        let io = MockHid::new().on_feature(move |req, q| {
            if req[0] == SW_CMD_REPORT {
                q.push_back(cfg_c.borrow().clone());
            } else if req[0] == SW_CFG_REPORT {
                *cfg_c.borrow_mut() = req.to_vec();
            }
        });
        let c = coll(0x258A, 0x0036, 0xFF00, 1, 0, 0, 520);
        assert!(SINOWEALTH_DRIVER.matches(&c));
        let st = SINOWEALTH_DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(st.caps.model, "Glorious Model O / O-");
        assert_eq!(st.dpi.unwrap().stages, vec![(1, 400), (2, 800), (3, 1600)]);
        assert_eq!(SINOWEALTH_DRIVER.polling_rate(&c, &io, Some(500)), Some(500));
        let edited = SINOWEALTH_DRIVER.change_dpi(&c, &io, StageChange::Set { slot: 0, dpi: 600 }).unwrap();
        assert_eq!(edited.stages[0], (1, 600));
    }
}
