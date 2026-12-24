//! Keychron (Nape Pro VIA + M6 / M-series 8K/1K/4K) and Rapoo (VT9 Pro & family) mouse drivers.
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/keychron/index.ts & src/rapoo/index.ts.
//! - Keychron Nape Pro (0x3434:0x0440 / Link-KM 0xD026/0xD029): 32B raw HID on 0xFF60:0x61,
//!   VIA misc group 0xA7: DPI stage get/set (33/34), DPI value get/set (36/35), battery (49),
//!   polling (13/14, bitmask over [8000,4000,2000,1000,500,250,125]), sleep (11/12).
//! - Keychron M6 / M-series (0x3434:0xD060/0xD029/0xD037..0xD085): Launcher 8K on 0xFFC1 (reports
//!   0xB3/0xB4/0xB5/0xB6) and 1K on 0x008C (report 0x51).
//! - Rapoo VT9 Pro (0x24AE:0x1205 receiver, 0x4405 wired): 32B output report 0xBA on 0xFF00:0x000E,
//!   answer via `get_input_report(0xBA)`. EEPROM offsets: 0x880 perf/polling, 0x884 LOD,
//!   0x888 7xu16 LE DPI + stage count at [14], 0x898 active stage; 0xAA battery.
use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, make_dpi_state};
use crate::hid::HidColl;

// ---------------------------------------------------------------------------
// 1. Keychron (Nape Pro VIA + M6 / M-series)
// ---------------------------------------------------------------------------

pub const FAMILY_KEYCHRON: &str = "keychron";
const KEYCHRON_VID: u16 = 0x3434;
const LEMOKEY_VID: u16 = 0x362D;
const KC_POLL_TABLE: [u16; 7] = [8000, 4000, 2000, 1000, 500, 250, 125];

/// Keychron mice by product id. Keychron and Lemokey keyboards share the VID and the VIA raw HID
/// collection (FF60:61), so anything else is never probed as a mouse.
fn is_keychron_mouse(pid: u16) -> bool {
    matches!(
        pid,
        0x0440 | 0xD060 | 0xD029 | 0xD026 | 0xD027 | 0xD030 | 0xD031 | 0xD028 | 0xD05A | 0xD05B | 0xD078 | 0xD040 | 0xD046 | 0xD03C | 0xD037 | 0xD041 | 0xD045 | 0xD077
    )
}

fn keychron_name(pid: u16, product_name: &str) -> (&'static str, bool, u16, u16) {
    // (fallback_name, wireless, dpi_max, max_poll)
    match pid {
        0x0440 => ("Keychron Nape Pro", false, 4000, 1000),
        0xD060 => ("Keychron M6", false, 26_000, 1000),
        0xD029 => ("Keychron M6 (Receiver)", true, 26_000, 4000),
        0xD026 | 0xD027 | 0xD030 | 0xD031 => ("Keychron Mouse", true, 26_000, 1000),
        0xD028 | 0xD05A | 0xD05B | 0xD078 => ("Keychron 8K Mouse", true, 30_000, 8000),
        0xD040 => ("Keychron M4 4K", false, 26_000, 4000),
        0xD046 => ("Keychron M6 4K", false, 26_000, 4000),
        0xD03C => ("Keychron M3 4K", false, 26_000, 4000),
        0xD037 | 0xD041 => ("Keychron M3 Mini 4K", false, 26_000, 4000),
        0xD045 => ("Keychron M2 4K", false, 26_000, 4000),
        0xD077 => ("Keychron G3 Air", false, 30_000, 8000),
        _ => {
            let _ = product_name;
            ("Keychron Mouse", false, 26_000, 1000)
        }
    }
}

fn kc_via_exchange(io: &dyn HidIo, cmd: &[u8]) -> Option<Vec<u8>> {
    let mut pkt = [0u8; 33]; // report ID 0 + 32 bytes
    let n = cmd.len().min(32);
    pkt[1..1 + n].copy_from_slice(&cmd[..n]);
    io.flush();
    if !io.write(&pkt) {
        return None;
    }
    let rep = io.read(200)?;
    (rep.len() >= 6 && rep[0] == cmd[0]).then_some(rep)
}

fn kc_nape_read_dpi(io: &dyn HidIo) -> Option<DpiState> {
    let st = kc_via_exchange(io, &[0xA7, 33])?;
    let active = usize::from(*st.get(3)?).min(4);
    let mut vals = Vec::with_capacity(5);
    for slot in 0..5u8 {
        if let Some(r) = kc_via_exchange(io, &[0xA7, 36, slot]) {
            let dpi = u16::from_le_bytes([*r.get(4)?, *r.get(5)?]);
            if (50..=30_000).contains(&dpi) {
                vals.push(dpi);
            }
        }
    }
    make_dpi_state(&vals, active)
}

fn kc_m6_exchange(io: &dyn HidIo, report_id: u8, resp_id: u8, payload: &[u8]) -> Option<Vec<u8>> {
    let mut pkt = [0u8; 64];
    pkt[0] = report_id;
    let n = payload.len().min(63);
    pkt[1..1 + n].copy_from_slice(&payload[..n]);
    if !io.set_feature(&pkt) && !io.write(&pkt) {
        return None;
    }
    io.pause(20);
    let raw = io.get_feature(resp_id).or_else(|| io.read(150))?;
    let body = if raw.first() == Some(&resp_id) { &raw[1..] } else { &raw[..] };
    (body.len() >= 8).then(|| body.to_vec())
}

pub struct KeychronDriver;
pub static KEYCHRON_DRIVER: KeychronDriver = KeychronDriver;

impl FamilyDriver for KeychronDriver {
    fn id(&self) -> &'static str {
        FAMILY_KEYCHRON
    }

    fn matches(&self, coll: &HidColl) -> bool {
        matches!(coll.vid, KEYCHRON_VID | LEMOKEY_VID)
            && is_keychron_mouse(coll.pid)
            && ((coll.usage_page == 0xFF60 && coll.usage_id == 0x61 && coll.in_len() >= 32)
                || (coll.usage_page == 0xFFC1 && coll.usage_id == 0x01)
                || (coll.usage_page == 0x008C && coll.usage_id == 0x01)
                || (coll.usage_page == 0xFF0A && coll.usage_id == 0x01))
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, product_name: &str) -> Option<OpenMouseState> {
        let (fallback, wireless, dpi_max, max_poll) = keychron_name(coll.pid, product_name);
        let model = if product_name.is_empty() { fallback.to_owned() } else { product_name.to_owned() };
        if coll.usage_page == 0xFF60 {
            let dpi = kc_nape_read_dpi(io)?;
            let battery = kc_via_exchange(io, &[0xA7, 49]).and_then(|r| {
                let pct = *r.get(3)?;
                (pct <= 100).then_some((i32::from(pct), r.get(4).copied().unwrap_or(0) != 0))
            });
            let rates = kc_via_exchange(io, &[0xA7, 13]).map_or_else(
                || vec![125, 500, 1000],
                |r| {
                    let mask = r.get(5).copied().unwrap_or(0);
                    let mut v: Vec<u16> = KC_POLL_TABLE.iter().enumerate().filter(|&(i, _)| ((mask >> i) & 1) == 1).map(|(_, &hz)| hz).collect();
                    v.sort();
                    if v.is_empty() { vec![125, 500, 1000] } else { v }
                },
            );
            let caps = MouseCaps {
                family: FAMILY_KEYCHRON.into(),
                model,
                connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
                dpi: Some((50, dpi_max, 50)),
                dpi_writable: true,
                polling_rates: rates,
                polling_writable: true,
                host_control: None,
                dpi_stages_max: 0,
                lift_off_levels: Vec::new(),
                auto_sleep_timeouts: vec![60, 120, 300, 600, 1800],
                low_battery_thresholds: Vec::new(),
            };
            Some(OpenMouseState { caps, dpi: Some(dpi), battery })
        } else {
            // Launcher 8K (0xFFC1, report 0xB3/0xB4) / 1K (0x8C, 0x51)
            let rep = kc_m6_exchange(io, 0xB3, 0xB4, &[0x06])?;
            let dpi_val = u16::from_le_bytes([*rep.get(2)?, *rep.get(3)?]).clamp(50, dpi_max);
            let battery = rep.get(4).copied().filter(|&p| p <= 100).map(|p| (i32::from(p), rep.get(5).copied().unwrap_or(0) != 0));
            let rates: Vec<u16> = [125, 250, 500, 1000, 2000, 4000, 8000].into_iter().filter(|&r| r <= max_poll).collect();
            let caps = MouseCaps {
                family: FAMILY_KEYCHRON.into(),
                model,
                connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
                dpi: Some((50, dpi_max, 50)),
                dpi_writable: true,
                polling_rates: rates,
                polling_writable: true,
                host_control: None,
                dpi_stages_max: 0,
                lift_off_levels: Vec::new(),
                auto_sleep_timeouts: Vec::new(),
                low_battery_thresholds: Vec::new(),
            };
            Some(OpenMouseState { caps, dpi: make_dpi_state(&[dpi_val], 0), battery })
        }
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let StageChange::Set { slot, dpi } = change else { return None };
        let (_, _, dpi_max, _) = keychron_name(coll.pid, "");
        if !(50..=dpi_max).contains(&dpi) || !dpi.is_multiple_of(50) {
            return None;
        }
        let [lo, hi] = dpi.to_le_bytes();
        if coll.usage_page == 0xFF60 {
            kc_via_exchange(io, &[0xA7, 35, slot as u8, lo, hi])?;
            kc_nape_read_dpi(io).filter(|s| s.stages.get(slot).map(|x| x.1) == Some(dpi))
        } else {
            kc_m6_exchange(io, 0xB5, 0xB6, &[0x01, slot as u8, lo, hi])?;
            make_dpi_state(&[dpi], 0)
        }
    }

    fn select_dpi_stage(&self, coll: &HidColl, io: &dyn HidIo, slot: usize) -> Option<DpiState> {
        if coll.usage_page != 0xFF60 {
            return None;
        }
        kc_via_exchange(io, &[0xA7, 34, slot as u8])?;
        kc_nape_read_dpi(io).filter(|s| s.active == slot)
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if coll.usage_page == 0xFF60 {
            if let Some(hz) = requested {
                let idx = KC_POLL_TABLE.iter().position(|&r| r == hz)? as u8;
                kc_via_exchange(io, &[0xA7, 14, idx])?;
            }
            let rep = kc_via_exchange(io, &[0xA7, 13])?;
            let idx = usize::from(*rep.get(6)?);
            let got = *KC_POLL_TABLE.get(idx)?;
            requested.is_none_or(|r| r == got).then_some(got)
        } else {
            if let Some(hz) = requested {
                let idx = KC_POLL_TABLE.iter().position(|&r| r == hz)? as u8;
                kc_m6_exchange(io, 0xB5, 0xB6, &[0x02, idx])?;
            }
            let rep = kc_m6_exchange(io, 0xB3, 0xB4, &[0x06])?;
            let got = *KC_POLL_TABLE.get(usize::from(*rep.get(6)?))?;
            requested.is_none_or(|r| r == got).then_some(got)
        }
    }

    fn auto_sleep(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if coll.usage_page != 0xFF60 {
            return None;
        }
        if let Some(sec) = requested {
            let [lo, hi] = sec.to_le_bytes();
            kc_via_exchange(io, &[0xA7, 12, lo, hi])?;
        }
        let rep = kc_via_exchange(io, &[0xA7, 11])?;
        let got = u16::from_le_bytes([*rep.get(3)?, *rep.get(4)?]);
        (got > 0 && requested.is_none_or(|r| r == got)).then_some(got)
    }
}

// ---------------------------------------------------------------------------
// 2. Rapoo (VT9 Pro & family: 0x24AE:0x1205 receiver, 0x4405 wired)
// ---------------------------------------------------------------------------

pub const FAMILY_RAPOO: &str = "rapoo";
const RAPOO_VID: u16 = 0x24AE;
const RAPOO_REPORT: u8 = 0xBA;
const RAPOO_CMD_READ: u8 = 0xA4;
const RAPOO_CMD_WRITE: u8 = 0xA5;
const RAPOO_CMD_BATTERY: u8 = 0xAA;
const RAPOO_POLLING: &[u16] = &[125, 250, 500, 1000, 2000, 4000, 8000];

fn rapoo_conn_byte(pid: u16) -> u8 {
    if pid == 0x4405 { 0xFF } else { 0xA5 }
}

fn rapoo_exchange(io: &dyn HidIo, pid: u16, cmd: u8, addr: u32, len: u8, data: &[u8]) -> Option<Vec<u8>> {
    let mut pkt = [0u8; 32]; // report ID 0xBA + 31 payload bytes
    pkt[0] = RAPOO_REPORT;
    pkt[1] = rapoo_conn_byte(pid);
    pkt[2] = cmd;
    pkt[3] = len;
    pkt[4..8].copy_from_slice(&addr.to_le_bytes());
    let n = data.len().min(24);
    pkt[8..8 + n].copy_from_slice(&data[..n]);
    if !io.write(&pkt) {
        return None;
    }
    io.pause(20);
    for _ in 0..4 {
        let Some(raw) = io.get_input_report(RAPOO_REPORT).or_else(|| io.read(100)) else { continue };
        let body = if raw.first() == Some(&RAPOO_REPORT) { &raw[1..] } else { &raw[..] };
        if body.len() >= 8 && body[1] == cmd && body[0] == 0x01 {
            let rlen = usize::from(body[2]).min(body.len() - 7);
            return Some(body[7..7 + rlen].to_vec());
        }
        io.pause(20);
    }
    None
}

fn rapoo_read_dpi(io: &dyn HidIo, pid: u16) -> Option<DpiState> {
    let block = rapoo_exchange(io, pid, RAPOO_CMD_READ, 0x888, 15, &[])?;
    if block.len() < 15 {
        return None;
    }
    let count = usize::from(block[14]).clamp(1, 5);
    let active = rapoo_exchange(io, pid, RAPOO_CMD_READ, 0x898, 1, &[])
        .and_then(|b| b.first().copied())
        .map(usize::from)
        .unwrap_or(0)
        .min(count - 1);
    let mut vals = Vec::with_capacity(count);
    for i in 0..count {
        vals.push(u16::from_le_bytes([block[i * 2], block[i * 2 + 1]]).clamp(50, 26_000));
    }
    make_dpi_state(&vals, active)
}

pub struct RapooDriver;
pub static RAPOO_DRIVER: RapooDriver = RapooDriver;

impl FamilyDriver for RapooDriver {
    fn id(&self) -> &'static str {
        FAMILY_RAPOO
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == RAPOO_VID && matches!(coll.pid, 0x1205 | 0x4405) && coll.usage_page == 0xFF00 && coll.usage_id == 0x000E
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, product_name: &str) -> Option<OpenMouseState> {
        let dpi = rapoo_read_dpi(io, coll.pid)?;
        let wireless = coll.pid == 0x1205;
        let battery = rapoo_exchange(io, coll.pid, RAPOO_CMD_BATTERY, 0, 2, &[]).and_then(|b| {
            let pct = *b.first()?;
            (pct <= 100).then_some((i32::from(pct), b.get(1).copied().unwrap_or(0) != 0))
        });
        let model = if product_name.is_empty() { "Rapoo VT9 Pro".into() } else { product_name.to_owned() };
        let caps = MouseCaps {
            family: FAMILY_RAPOO.into(),
            model,
            connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((50, 26_000, 50)),
            dpi_writable: true,
            polling_rates: if wireless { RAPOO_POLLING.to_vec() } else { vec![125, 250, 500, 1000] },
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 5,
            lift_off_levels: vec![1, 3],
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: Some(dpi), battery })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let mut block = rapoo_exchange(io, coll.pid, RAPOO_CMD_READ, 0x888, 15, &[])?;
        let cur = rapoo_read_dpi(io, coll.pid)?;
        let mut vals: Vec<u16> = cur.stages.iter().map(|s| s.1).collect();
        let mut active = cur.active;
        if !crate::drivers::openmouse::apply_stage_change(&mut vals, &mut active, change, 50, 26_000, 50, 5) {
            return None;
        }
        for (i, &d) in vals.iter().enumerate() {
            block[i * 2..i * 2 + 2].copy_from_slice(&d.to_le_bytes());
        }
        block[14] = vals.len() as u8;
        rapoo_exchange(io, coll.pid, RAPOO_CMD_WRITE, 0x888, 15, &block)?;
        rapoo_read_dpi(io, coll.pid).filter(|s| s.stages.len() == vals.len())
    }

    fn select_dpi_stage(&self, coll: &HidColl, io: &dyn HidIo, slot: usize) -> Option<DpiState> {
        rapoo_exchange(io, coll.pid, RAPOO_CMD_WRITE, 0x898, 1, &[slot as u8])?;
        rapoo_read_dpi(io, coll.pid).filter(|s| s.active == slot)
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let mut perf = rapoo_exchange(io, coll.pid, RAPOO_CMD_READ, 0x880, 4, &[])?;
        if let Some(hz) = requested {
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
            perf[0] = code;
            rapoo_exchange(io, coll.pid, RAPOO_CMD_WRITE, 0x880, 4, &perf)?;
            perf = rapoo_exchange(io, coll.pid, RAPOO_CMD_READ, 0x880, 4, &[])?;
        }
        let got = match perf[0] {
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

    fn lift_off(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let mut sens = rapoo_exchange(io, coll.pid, RAPOO_CMD_READ, 0x884, 4, &[])?;
        if let Some(lvl) = requested {
            sens[0] = match lvl {
                1 => 1,
                3 => 2,
                _ => return None,
            };
            rapoo_exchange(io, coll.pid, RAPOO_CMD_WRITE, 0x884, 4, &sens)?;
            sens = rapoo_exchange(io, coll.pid, RAPOO_CMD_READ, 0x884, 4, &[])?;
        }
        let got = if sens[0] <= 1 { 1 } else { 3 };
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
    fn keychron_keyboards_are_not_probed_as_mice() {
        // A Keychron keyboard exposes the same VIA raw HID collection as the Nape Pro.
        assert!(!KeychronDriver.matches(&coll(KEYCHRON_VID, 0x0B10, 0xFF60, 0x61, 32, 32, 0)));
        assert!(!KeychronDriver.matches(&coll(LEMOKEY_VID, 0x0101, 0xFF60, 0x61, 32, 32, 0)));
        assert!(KeychronDriver.matches(&coll(KEYCHRON_VID, 0x0440, 0xFF60, 0x61, 32, 32, 0))); // Nape Pro
    }

    #[test]
    fn keychron_nape_pro_and_rapoo_vt9_pro_simulated() {
        // Keychron Nape Pro
        let dpis = Rc::new(RefCell::new([400u16, 800, 1600, 2400, 4000]));
        let act = Rc::new(RefCell::new(1u8));
        let poll = Rc::new(RefCell::new(3u8)); // 1000 Hz
        let (dc, ac, pc) = (Rc::clone(&dpis), Rc::clone(&act), Rc::clone(&poll));
        let io = MockHid::new().on_write(move |req, q| {
            let mut r = vec![0u8; 32];
            r[0] = req[1]; // 0xA7
            r[1] = req[2];
            match req[2] {
                33 => r[3] = *ac.borrow(),
                34 => *ac.borrow_mut() = req[3],
                36 => {
                    let s = usize::from(req[3]);
                    r[4..6].copy_from_slice(&dc.borrow()[s].to_le_bytes());
                }
                35 => dc.borrow_mut()[usize::from(req[3])] = u16::from_le_bytes([req[4], req[5]]),
                13 => { r[5] = 0b0111_1000; r[6] = *pc.borrow(); }
                14 => *pc.borrow_mut() = req[3],
                49 => { r[3] = 72; r[4] = 0; }
                _ => {}
            }
            q.push_back(r);
        });
        let c = coll(KEYCHRON_VID, 0x0440, 0xFF60, 0x61, 32, 32, 0);
        let st = KEYCHRON_DRIVER.probe(&c, &io, "Keychron Nape Pro").unwrap();
        assert_eq!(st.caps.model, "Keychron Nape Pro");
        assert_eq!(st.battery, Some((72, false)));
        assert_eq!(KEYCHRON_DRIVER.polling_rate(&c, &io, Some(500)), Some(500));

        // Rapoo VT9 Pro
        let eep = Rc::new(RefCell::new(vec![0u8; 32]));
        {
            let mut e = eep.borrow_mut();
            e[0] = 1; // 1000 Hz at 0x880
            e[4] = 1; // LOD 1mm at 0x884
            e[8..10].copy_from_slice(&800u16.to_le_bytes());
            e[10..12].copy_from_slice(&1600u16.to_le_bytes());
            e[22] = 2; // stage count at 0x888+14
            e[24] = 0; // active stage at 0x898
        }
        let ec = Rc::clone(&eep);
        let io2 = MockHid::new().on_write(move |req, q| {
            let cmd = req[2];
            let len = usize::from(req[3]);
            let addr = u32::from_le_bytes([req[4], req[5], req[6], req[7]]);
            let mut r = vec![0u8; 32];
            r[0] = RAPOO_REPORT;
            r[1] = 0x01; // OK
            r[2] = cmd;
            r[3] = len as u8;
            if cmd == RAPOO_CMD_BATTERY {
                r[8] = 88;
            } else if addr >= 0x880 {
                let off = (addr - 0x880) as usize;
                let mut e = ec.borrow_mut();
                if cmd == RAPOO_CMD_READ {
                    r[8..8 + len].copy_from_slice(&e[off..off + len]);
                } else if cmd == RAPOO_CMD_WRITE {
                    e[off..off + len].copy_from_slice(&req[8..8 + len]);
                }
            }
            q.push_back(r);
        });
        let c2 = coll(RAPOO_VID, 0x1205, 0xFF00, 0x000E, 32, 32, 0);
        let st2 = RAPOO_DRIVER.probe(&c2, &io2, "").unwrap();
        assert_eq!(st2.caps.model, "Rapoo VT9 Pro");
        assert_eq!(st2.battery, Some((88, false)));
        assert_eq!(RAPOO_DRIVER.polling_rate(&c2, &io2, Some(4000)), Some(4000));
        assert_eq!(RAPOO_DRIVER.lift_off(&c2, &io2, Some(3)), Some(3));
    }
}
