//! Remaining OEM mouse families + wired Logitech HID++ 2.0 (battery-less wired mice):
//! - K-snake X11 & Noir Gear M2-NEX (0xA8A4/0xA8A5:0x2255, 0xFF01:0x10, 64B magic 0x55)
//! - Kmart / INPHIC IN9 (0x248A:0x5B2E/0x5B2F, 0xFF00:0x01, 32B feature report 0x0C)
//! - Redgear X13 Pro (0x1B80:0xB412, 0xFF00:0x01, feature report 3)
//! - Ryunix KYU Pro MX1 (0x04F3:0x026E/0x026F, usage page 0x0A, feature report 0x06)
//! - Wired Logitech HID++ 2.0 mice without batteries (G502 HERO, G203, G102, G402, G303,
//!   G Pro 2017/Hero, MX518, G403, G502 X wired — reuses `crate::drivers::logitech_mouse`)
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/{ksnake,kmart,redgear,ryunix,logitech}/*.ts.
use std::collections::HashMap;
use std::sync::Mutex;

use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::{self, HidppIo, Link, StageChange};
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, make_dpi_state};
use crate::hid::HidColl;

// ---------------------------------------------------------------------------
// 1. Kmart / INPHIC IN9 (0x248A:0x5B2E wired, 0x5B2F receiver — report 0x0C)
// ---------------------------------------------------------------------------

pub const FAMILY_KMART: &str = "kmart-inphic";
const KMART_VID: u16 = 0x248A;
const KMART_REPORT: u8 = 0x0C;

fn kmart_exchange(io: &dyn HidIo, cmd: u8, write: bool, data: &[u8]) -> Option<Vec<u8>> {
    let mut pkt = [0u8; 33];
    pkt[0] = KMART_REPORT;
    pkt[1] = if write { 0x01 } else { 0x00 };
    pkt[2] = cmd;
    pkt[3] = data.len() as u8;
    let n = data.len().min(26);
    pkt[5..5 + n].copy_from_slice(&data[..n]);
    if !io.set_feature(&pkt) {
        return None;
    }
    io.pause(15);
    let raw = io.get_feature(KMART_REPORT)?;
    let body = if raw.first() == Some(&KMART_REPORT) { &raw[1..] } else { &raw[..] };
    (body.len() >= 10 && body[1] == cmd).then(|| body.to_vec())
}

pub struct KmartDriver;
pub static KMART_DRIVER: KmartDriver = KmartDriver;

impl FamilyDriver for KmartDriver {
    fn id(&self) -> &'static str {
        FAMILY_KMART
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == KMART_VID && matches!(coll.pid, 0x5B2E | 0x5B2F) && coll.usage_page == 0xFF00 && coll.usage_id == 0x01
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, product_name: &str) -> Option<OpenMouseState> {
        let status = kmart_exchange(io, 0x20, false, &[])?;
        let wireless = coll.pid == 0x5B2F;
        let battery = (status[7] <= 100).then_some((i32::from(status[7]), status[8] != 0));
        let dpi_rep = kmart_exchange(io, 0x05, false, &[])?;
        let active = usize::from(dpi_rep[4]).min(4);
        let mut vals = Vec::with_capacity(5);
        for i in 0..5 {
            let v = u16::from_le_bytes([dpi_rep[6 + i * 2], dpi_rep[7 + i * 2]]);
            if (200..=10_000).contains(&v) {
                vals.push(v);
            }
        }
        let model = if product_name.is_empty() { "INPHIC IN9".into() } else { product_name.to_owned() };
        let caps = MouseCaps {
            family: FAMILY_KMART.into(),
            model,
            connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((200, 10_000, 100)),
            dpi_writable: true,
            polling_rates: vec![125, 250, 500, 1000],
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: vec![1, 3],
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: make_dpi_state(&vals, active), battery })
    }

    fn change_dpi(&self, _coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let StageChange::Set { slot, dpi } = change else { return None };
        if slot >= 5 || !(200..=10_000).contains(&dpi) || !dpi.is_multiple_of(100) {
            return None;
        }
        let mut rep = kmart_exchange(io, 0x05, false, &[])?;
        rep[6 + slot * 2..8 + slot * 2].copy_from_slice(&dpi.to_le_bytes());
        kmart_exchange(io, 0x05, true, &rep[4..22])?;
        let after = kmart_exchange(io, 0x05, false, &[])?;
        let vals: Vec<u16> = (0..5).map(|i| u16::from_le_bytes([after[6 + i * 2], after[7 + i * 2]])).collect();
        (vals[slot] == dpi).then(|| make_dpi_state(&vals, usize::from(after[4]).min(4)))?
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(hz) = requested {
            let ms = match hz {
                1000 => 1u8,
                500 => 2,
                250 => 4,
                125 => 8,
                _ => return None,
            };
            kmart_exchange(io, 0x07, true, &[ms])?;
        }
        let rep = kmart_exchange(io, 0x07, false, &[])?;
        let got = match rep[4] {
            1 => 1000,
            2 => 500,
            4 => 250,
            8 => 125,
            _ => return None,
        };
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn lift_off(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(lvl) = requested {
            let wire = match lvl {
                1 => 1u8,
                3 => 2,
                _ => return None,
            };
            kmart_exchange(io, 0x09, true, &[wire])?;
        }
        let rep = kmart_exchange(io, 0x09, false, &[])?;
        let got = if rep[4] <= 1 { 1 } else { 3 };
        requested.is_none_or(|r| r == got).then_some(got)
    }
}

// ---------------------------------------------------------------------------
// 2. K-snake X11 & Noir Gear M2-NEX (0xA8A4/0xA8A5:0x2255)
// ---------------------------------------------------------------------------

pub const FAMILY_KSNAKE: &str = "ksnake";

fn ksnake_exchange(io: &dyn HidIo, cmd: u8, args: &[u8]) -> Option<Vec<u8>> {
    let mut pkt = [0u8; 65];
    pkt[1] = 0x55;
    pkt[2] = cmd;
    let n = args.len().min(60);
    pkt[3..3 + n].copy_from_slice(&args[..n]);
    io.flush();
    if !io.write(&pkt) {
        return None;
    }
    let rep = io.read(150)?;
    (rep.len() >= 8 && rep[0] == 0x55 && rep[1] == cmd).then_some(rep)
}

pub struct KsnakeDriver;
pub static KSNAKE_DRIVER: KsnakeDriver = KsnakeDriver;

impl FamilyDriver for KsnakeDriver {
    fn id(&self) -> &'static str {
        FAMILY_KSNAKE
    }

    fn matches(&self, coll: &HidColl) -> bool {
        matches!(coll.vid, 0xA8A4 | 0xA8A5) && coll.pid == 0x2255 && coll.usage_page == 0xFF01 && coll.usage_id == 0x10
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, product_name: &str) -> Option<OpenMouseState> {
        let rep = ksnake_exchange(io, 0x01, &[])?;
        let dpi_val = u16::from_le_bytes([rep[2], rep[3]]).clamp(200, 12_000);
        let wireless = coll.vid == 0xA8A5;
        let battery = (rep[5] <= 100).then_some((i32::from(rep[5]), rep[6] != 0));
        let model = if product_name.to_lowercase().contains("noir") || product_name.to_lowercase().contains("m2-nex") {
            "Noir Gear M2-NEX".into()
        } else {
            "K-snake X11".into()
        };
        let caps = MouseCaps {
            family: FAMILY_KSNAKE.into(),
            model,
            connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((200, 12_000, 100)),
            dpi_writable: true,
            polling_rates: vec![125, 250, 500, 1000],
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
        let [lo, hi] = dpi.to_le_bytes();
        ksnake_exchange(io, 0x02, &[lo, hi])?;
        let rep = ksnake_exchange(io, 0x01, &[])?;
        let got = u16::from_le_bytes([rep[2], rep[3]]);
        (got == dpi).then(|| make_dpi_state(&[got], 0))?
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(hz) = requested {
            let code = match hz {
                125 => 0u8,
                250 => 1,
                500 => 2,
                1000 => 3,
                _ => return None,
            };
            ksnake_exchange(io, 0x03, &[code])?;
        }
        let rep = ksnake_exchange(io, 0x01, &[])?;
        let got = match rep[4] {
            0 => 125,
            1 => 250,
            2 => 500,
            3 => 1000,
            _ => return None,
        };
        requested.is_none_or(|r| r == got).then_some(got)
    }
}

// ---------------------------------------------------------------------------
// 3. Redgear X13 Pro (0x1B80:0xB412) + Ryunix KYU Pro MX1 (0x04F3:0x026E/0x026F)
// ---------------------------------------------------------------------------

pub const FAMILY_REDGEAR: &str = "redgear";
const REDGEAR_DPI: &[u16] = &[800, 1200, 1600, 2400, 3200, 4800, 6400];

pub struct RedgearDriver;
pub static REDGEAR_DRIVER: RedgearDriver = RedgearDriver;

impl FamilyDriver for RedgearDriver {
    fn id(&self) -> &'static str {
        FAMILY_REDGEAR
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == 0x1B80 && coll.pid == 0xB412 && coll.usage_page == 0xFF00 && coll.usage_id == 1
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, _coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let rep = io.get_feature(3)?;
        let off = usize::from(rep.first() == Some(&3));
        let idx = usize::from(*rep.get(off)?);
        let dpi_val = *REDGEAR_DPI.get(idx).unwrap_or(&1600);
        let caps = MouseCaps {
            family: FAMILY_REDGEAR.into(),
            model: "Redgear X13 Pro".into(),
            connection: "USB cable".into(),
            dpi: Some((800, 6400, 400)),
            dpi_writable: true,
            polling_rates: Vec::new(),
            polling_writable: false,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: Vec::new(),
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: make_dpi_state(&[dpi_val], 0), battery: None })
    }

    fn change_dpi(&self, _coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let StageChange::Set { slot: 0, dpi } = change else { return None };
        let idx = REDGEAR_DPI.iter().position(|&d| d == dpi)? as u8;
        let mut rep = io.get_feature(3)?;
        let off = usize::from(rep.first() == Some(&3));
        rep[off] = idx;
        if off == 0 {
            rep.insert(0, 3);
        }
        if !io.set_feature(&rep) {
            return None;
        }
        make_dpi_state(&[dpi], 0)
    }
}

pub const FAMILY_RYUNIX: &str = "ryunix";
static RYUNIX_CACHE: Mutex<Option<HashMap<u16, (u16, u16, u16)>>> = Mutex::new(None);

fn ryunix_send(io: &dyn HidIo, cmd: u8, payload: &[u8], pad: u8) -> bool {
    let mut frame = [pad; 32]; // report ID 0x06 + 31 bytes
    frame[0] = 0x06;
    frame[1] = cmd;
    frame[2] = payload.len() as u8;
    frame[3] = 0; // checksum slot (offset 3 in 31B frame -> index 4 with report ID)
    let n = payload.len().min(27);
    frame[5..5 + n].copy_from_slice(&payload[..n]);
    let mut sum = 6u16;
    for (i, &b) in frame[1..32].iter().enumerate() {
        if i != 3 {
            sum = sum.wrapping_add(u16::from(b));
        }
    }
    frame[4] = (sum & 0xFF) as u8;
    io.set_feature(&frame)
}

pub struct RyunixDriver;
pub static RYUNIX_DRIVER: RyunixDriver = RyunixDriver;

impl FamilyDriver for RyunixDriver {
    fn id(&self) -> &'static str {
        FAMILY_RYUNIX
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == 0x04F3 && matches!(coll.pid, 0x026E | 0x026F) && coll.usage_page == 0x000A
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, _io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let (dpi, _, _) = RYUNIX_CACHE.lock().ok()?.as_ref().and_then(|m| m.get(&coll.pid).copied()).unwrap_or((800, 1000, 1));
        let wireless = coll.pid == 0x026F;
        let caps = MouseCaps {
            family: FAMILY_RYUNIX.into(),
            model: "Ryunix KYU Pro MX1".into(),
            connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((100, 26_000, 100)),
            dpi_writable: true,
            polling_rates: vec![125, 250, 500, 1000],
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: vec![1, 3],
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: make_dpi_state(&[dpi], 0), battery: None })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let StageChange::Set { slot: 0, dpi } = change else { return None };
        let [lo, hi] = dpi.to_le_bytes();
        if !ryunix_send(io, 0x02, &[lo, hi], 0xFF) {
            return None;
        }
        if let Ok(mut g) = RYUNIX_CACHE.lock() {
            let e = g.get_or_insert_with(HashMap::new).entry(coll.pid).or_insert((800, 1000, 1));
            e.0 = dpi;
        }
        make_dpi_state(&[dpi], 0)
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(hz) = requested {
            let code = match hz {
                1000 => 1u8,
                500 => 2,
                250 => 4,
                125 => 8,
                _ => return None,
            };
            if !ryunix_send(io, 0x04, &[code], 0x00) {
                return None;
            }
            if let Ok(mut g) = RYUNIX_CACHE.lock() {
                let e = g.get_or_insert_with(HashMap::new).entry(coll.pid).or_insert((800, 1000, 1));
                e.1 = hz;
            }
            return Some(hz);
        }
        let (_, hz, _) = RYUNIX_CACHE.lock().ok()?.as_ref().and_then(|m| m.get(&coll.pid).copied()).unwrap_or((800, 1000, 1));
        Some(hz)
    }

    fn lift_off(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(lvl) = requested {
            let code = match lvl {
                1 => 1u8,
                3 => 2,
                _ => return None,
            };
            if !ryunix_send(io, 0x05, &[code], 0xFF) {
                return None;
            }
            if let Ok(mut g) = RYUNIX_CACHE.lock() {
                let e = g.get_or_insert_with(HashMap::new).entry(coll.pid).or_insert((800, 1000, 1));
                e.2 = lvl;
            }
            return Some(lvl);
        }
        let (_, _, lod) = RYUNIX_CACHE.lock().ok()?.as_ref().and_then(|m| m.get(&coll.pid).copied()).unwrap_or((800, 1000, 1));
        Some(lod)
    }
}

// ---------------------------------------------------------------------------
// 4. Logitech Wired HID++ 2.0 (battery-less wired mice: G502, G203, G102, G402,
//    G303, G Pro 2017/Hero, MX518, G403, G502 X wired)
// ---------------------------------------------------------------------------

pub const FAMILY_LOGI_WIRED: &str = "logitech-wired-hidpp";
const LOGI_VID: u16 = 0x046D;

pub fn logi_wired_name(pid: u16) -> Option<&'static str> {
    Some(match pid {
        0xC07D | 0xC08B => "Logitech G502 HERO",
        0xC07E => "Logitech G402 Hyperion Fury",
        0xC080 => "Logitech G303 Daedalus Apex",
        0xC084 => "Logitech G203 PRODIGY",
        0xC085 => "Logitech G Pro (2017)",
        0xC089 => "Logitech G102 LIGHTSYNC",
        0xC08C => "Logitech G Pro Hero",
        0xC08E => "Logitech MX518 Legendary",
        0xC08F => "Logitech G403 HERO",
        0xC092 => "Logitech G203 LIGHTSYNC",
        0xC099 => "Logitech G502 X",
        _ => return None,
    })
}

struct WiredHidpp<'a>(&'a dyn HidIo);

impl HidppIo for WiredHidpp<'_> {
    fn call(&self, idx: u8, feature: u8, func: u8, params: &[u8], short: bool) -> Result<Vec<u8>, u8> {
        let (rid, len) = if short && params.len() <= 3 { (0x10u8, 7usize) } else { (0x11u8, 20usize) };
        let mut req = vec![0u8; len];
        req[0] = rid;
        req[1] = idx;
        req[2] = feature;
        req[3] = (func << 4) | 0x0A;
        let n = params.len().min(len - 4);
        req[4..4 + n].copy_from_slice(&params[..n]);
        self.0.flush();
        if !self.0.write(&req) {
            return Err(0);
        }
        for _ in 0..5 {
            let Some(rep) = self.0.read(150) else { return Err(0) };
            if rep.len() >= 5 && rep[1] == idx {
                if rep[2] == 0xFF && rep[3] == feature {
                    return Err(*rep.get(5).unwrap_or(&0));
                }
                if rep[2] == feature && (rep[3] >> 4) == func {
                    return Ok(rep[4..].to_vec());
                }
            }
        }
        Err(0)
    }

    fn pause(&self, ms: u64) {
        self.0.pause(ms);
    }
}

pub struct LogitechWiredDriver;
pub static LOGI_WIRED_DRIVER: LogitechWiredDriver = LogitechWiredDriver;

impl FamilyDriver for LogitechWiredDriver {
    fn id(&self) -> &'static str {
        FAMILY_LOGI_WIRED
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == LOGI_VID && logi_wired_name(coll.pid).is_some() && coll.usage_page == 0xFF00 && coll.in_len() >= 20
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let model = logi_wired_name(coll.pid)?;
        let hio = WiredHidpp(io);
        let link = Link { idx: 0xFF, wired: true };
        let (mut caps, _f, dpi_opt) = logitech_mouse::read_caps(&hio, link, model, "USB cable")?;
        caps.family = FAMILY_LOGI_WIRED.into();
        let dpi = dpi_opt.and_then(|d| make_dpi_state(&[d], 0));
        Some(OpenMouseState { caps, dpi, battery: None })
    }

    fn change_dpi(&self, _coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let StageChange::Set { slot: 0, dpi } = change else { return None };
        let hio = WiredHidpp(io);
        let link = Link { idx: 0xFF, wired: true };
        let p = logitech_mouse::probe(&hio, link)?;
        let confirmed = logitech_mouse::write_dpi(&hio, link, p.f, dpi)?;
        make_dpi_state(&[confirmed], 0)
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let hio = WiredHidpp(io);
        let link = Link { idx: 0xFF, wired: true };
        let p = logitech_mouse::probe(&hio, link)?;
        match requested {
            Some(hz) => logitech_mouse::write_rate(&hio, link, p.f, hz),
            None => logitech_mouse::read_rate(&hio, link, p.f),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::drivers::openmouse::mock::{MockHid, coll};

    #[test]
    fn kmart_inphic_in9_and_logi_wired_simulated() {
        // INPHIC IN9
        let dpi_buf = Rc::new(RefCell::new(vec![0u8; 32]));
        {
            let mut d = dpi_buf.borrow_mut();
            d[1] = 0x05;
            d[4] = 1; // active
            d[6..8].copy_from_slice(&800u16.to_le_bytes());
            d[8..10].copy_from_slice(&1600u16.to_le_bytes());
            d[10..12].copy_from_slice(&2400u16.to_le_bytes());
            d[12..14].copy_from_slice(&3200u16.to_le_bytes());
            d[14..16].copy_from_slice(&6400u16.to_le_bytes());
        }
        let poll = Rc::new(RefCell::new(1u8));
        let (dc, pc) = (Rc::clone(&dpi_buf), Rc::clone(&poll));
        let io = MockHid::new().on_feature(move |req, q| {
            let write = req[1] == 1;
            let cmd = req[2];
            let mut r = vec![0u8; 33];
            r[0] = KMART_REPORT;
            r[2] = cmd;
            match cmd {
                0x20 => { r[8] = 81; r[9] = 0; }
                0x05 => {
                    if write {
                        dc.borrow_mut()[4..22].copy_from_slice(&req[5..23]);
                    }
                    r[1..].copy_from_slice(&dc.borrow()[..32]);
                }
                0x07 => {
                    if write { *pc.borrow_mut() = req[5]; }
                    r[5] = *pc.borrow();
                }
                _ => {}
            }
            q.push_back(r);
        });
        let c = coll(KMART_VID, 0x5B2F, 0xFF00, 0x01, 0, 0, 33);
        let st = KMART_DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(st.caps.model, "INPHIC IN9");
        assert_eq!(st.battery, Some((81, false)));
        assert_eq!(KMART_DRIVER.polling_rate(&c, &io, Some(500)), Some(500));

        // Logitech G203 LIGHTSYNC wired (0x046D:0xC092) — HID++ 2.0 0x2201 + 0x8060
        let gdpi = Rc::new(RefCell::new(800u16));
        let gms = Rc::new(RefCell::new(1u8));
        let (gdc, gmc) = (Rc::clone(&gdpi), Rc::clone(&gms));
        let io2 = MockHid::new().on_write(move |req, q| {
            let (idx, feat, func) = (req[1], req[2], req[3] >> 4);
            let mut r = vec![0u8; 20];
            r[0] = 0x11;
            r[1] = idx;
            r[2] = feat;
            r[3] = req[3];
            match (feat, func) {
                (0x00, 0) => {
                    let fid = u16::from_be_bytes([req[4], req[5]]);
                    r[4] = match fid {
                        0x2201 => 5,
                        0x8060 => 6,
                        _ => 0,
                    };
                }
                (5, 1) => {
                    // DPI list: 200..=8000 step 50
                    r[4] = 0;
                    r[5..7].copy_from_slice(&200u16.to_be_bytes());
                    r[7..9].copy_from_slice(&(0xE000u16 | 50).to_be_bytes());
                    r[9..11].copy_from_slice(&8000u16.to_be_bytes());
                }
                (5, 2) => {
                    r[4] = 0;
                    r[5..7].copy_from_slice(&gdc.borrow().to_be_bytes());
                }
                (5, 3) => *gdc.borrow_mut() = u16::from_be_bytes([req[5], req[6]]),
                (6, 0) => r[4] = 0b1000_1011, // 1, 2, 4, 8 ms
                (6, 1) => r[4] = *gmc.borrow(),
                (6, 2) => *gmc.borrow_mut() = req[4],
                _ => {}
            }
            q.push_back(r);
        });
        let c2 = coll(LOGI_VID, 0xC092, 0xFF00, 1, 20, 20, 0);
        let st2 = LOGI_WIRED_DRIVER.probe(&c2, &io2, "").unwrap();
        assert_eq!(st2.caps.model, "Logitech G203 LIGHTSYNC");
        assert_eq!(st2.dpi.unwrap().stages, vec![(1, 800)]);
        assert_eq!(LOGI_WIRED_DRIVER.change_dpi(&c2, &io2, StageChange::Set { slot: 0, dpi: 1600 }).unwrap().stages, vec![(1, 1600)]);
        assert_eq!(LOGI_WIRED_DRIVER.polling_rate(&c2, &io2, Some(500)), Some(500));
    }
}
