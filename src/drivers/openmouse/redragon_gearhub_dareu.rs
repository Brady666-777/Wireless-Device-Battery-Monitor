//! Redragon (Holtek M612/M724/M901 + UtechSmart Venus + CompX M719 Pro),
//! GearHub-V5 / RY6601 (Lingbao M5 Pro, Attack Shark R2, XINMENG M3),
//! and Dareu (A950 PRO Mg, A950 Wing) mouse settings drivers.
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/{redragon,utechsmart,gearhub,dareu}/*.ts.
use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::drivers::openmouse::compx_flash::{decode_dpi_stage, decode_polling_rate, encode_dpi_stage, encode_polling_rate, packet_checksum, scalar_pair, unpack_scalar};
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, apply_stage_change, make_dpi_state};
use crate::hid::HidColl;

// ---------------------------------------------------------------------------
// 1. Redragon Holtek (0x04D9:0xFC61 M612, 0xFC7A M724, 0xFC5E M901, 0xFC55 Venus)
// ---------------------------------------------------------------------------

pub const FAMILY_HOLTEK: &str = "redragon-holtek";
const HOLTEK_VID: u16 = 0x04D9;
const HOLTEK_REPORT: u8 = 2;

fn holtek_model(pid: u16) -> Option<(&'static str, u16, u16)> {
    Some(match pid {
        0xFC61 => ("Redragon PREDATOR M612", 8000, 100),
        0xFC7A => ("Redragon M724 K1NG 1K", 12_400, 100),
        0xFC5E => ("Redragon M901 Perdition", 16_400, 100),
        0xFC55 => ("UtechSmart Venus", 16_400, 100),
        _ => return None,
    })
}

fn holtek_session(io: &dyn HidIo, begin: bool) {
    let mut f = [0u8; 16];
    f[0] = HOLTEK_REPORT;
    f[1] = 0xF5;
    f[2] = u8::from(!begin);
    let _ = io.set_feature_exact(&f);
}

fn holtek_read(io: &dyn HidIo, addr: u16, len: u8) -> Option<Vec<u8>> {
    let mut f = [0u8; 16];
    f[0] = HOLTEK_REPORT;
    f[1] = 0xF2;
    f[2] = (addr & 0xFF) as u8;
    f[3] = (addr >> 8) as u8;
    f[4] = len;
    if !io.set_feature_exact(&f) {
        return None;
    }
    io.pause(15);
    let raw = io.get_feature_exact(HOLTEK_REPORT, 16)?;
    let body = if raw.first() == Some(&HOLTEK_REPORT) && raw.get(1) == Some(&0x08) { &raw[1..] } else { &raw[..] };
    if body.len() < 7 + usize::from(len) || body[0] != 0x08 || body[5] != 0xFA || body[6] != 0xFA {
        return None;
    }
    Some(body[7..7 + usize::from(len)].to_vec())
}

fn holtek_write(io: &dyn HidIo, addr: u16, data: &[u8]) -> bool {
    let mut f = [0u8; 16];
    f[0] = HOLTEK_REPORT;
    f[1] = 0xF3;
    f[2] = (addr & 0xFF) as u8;
    f[3] = (addr >> 8) as u8;
    f[4] = data.len() as u8;
    let n = data.len().min(8);
    f[8..8 + n].copy_from_slice(&data[..n]);
    if !io.set_feature_exact(&f) {
        return false;
    }
    let mut commit = [0u8; 16];
    commit[0] = HOLTEK_REPORT;
    commit[1] = 0xF1;
    commit[2] = 0x02;
    commit[3] = 0x01;
    io.set_feature_exact(&commit)
}

fn holtek_read_dpi(io: &dyn HidIo) -> Option<DpiState> {
    let raw = holtek_read(io, 0x0010, 8)?;
    let mut vals = Vec::with_capacity(4);
    for i in 0..4 {
        let v = u16::from_le_bytes([raw[i * 2], raw[i * 2 + 1]]);
        if (100..=26_000).contains(&v) {
            vals.push(v);
        }
    }
    let active = holtek_read(io, 0x0008, 2).and_then(|b| b.first().copied()).map(usize::from).unwrap_or(0);
    make_dpi_state(&vals, active)
}

pub struct RedragonHoltekDriver;
pub static HOLTEK_DRIVER: RedragonHoltekDriver = RedragonHoltekDriver;

impl FamilyDriver for RedragonHoltekDriver {
    fn id(&self) -> &'static str {
        FAMILY_HOLTEK
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == HOLTEK_VID && holtek_model(coll.pid).is_some() && coll.usage_page == 0xFFA0 && coll.usage_id == 0x01 && coll.feat_len() >= 16
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let (model, dpi_max, dpi_step) = holtek_model(coll.pid)?;
        let dpi = holtek_read_dpi(io)?;
        let caps = MouseCaps {
            family: FAMILY_HOLTEK.into(),
            model: model.into(),
            connection: "USB cable".into(),
            dpi: Some((100, dpi_max, dpi_step)),
            dpi_writable: true,
            polling_rates: vec![125, 250, 500, 1000],
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: Vec::new(),
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: Some(dpi), battery: None })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let (_, dpi_max, dpi_step) = holtek_model(coll.pid)?;
        let StageChange::Set { slot, dpi } = change else { return None };
        if slot >= 4 || !(100..=dpi_max).contains(&dpi) || !dpi.is_multiple_of(dpi_step) {
            return None;
        }
        holtek_session(io, true);
        let ok = holtek_write(io, 0x0010 + (slot as u16) * 2, &dpi.to_le_bytes());
        holtek_session(io, false);
        if !ok {
            return None;
        }
        holtek_read_dpi(io).filter(|s| s.stages.get(slot).map(|x| x.1) == Some(dpi))
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(hz) = requested {
            let code = match hz {
                1000 => 0x01u8,
                500 => 0x02,
                250 => 0x04,
                125 => 0x08,
                _ => return None,
            };
            holtek_session(io, true);
            let ok = holtek_write(io, 0x0002, &[code]);
            holtek_session(io, false);
            if !ok {
                return None;
            }
        }
        let raw = holtek_read(io, 0x0002, 1)?;
        let got = match raw[0] {
            0x01 => 1000,
            0x02 => 500,
            0x04 => 250,
            0x08 => 125,
            _ => return None,
        };
        requested.is_none_or(|r| r == got).then_some(got)
    }
}

// ---------------------------------------------------------------------------
// 2. GearHub-V5 / RY6601 (0x3151: Lingbao M5 Pro, Attack Shark R2, XINMENG M3)
// ---------------------------------------------------------------------------

pub const FAMILY_GEARHUB: &str = "gearhub";
const GEARHUB_VID: u16 = 0x3151;
const GEARHUB_POLLING: &[u16] = &[125, 250, 500, 1000, 2000, 4000, 8000];

fn gearhub_bit7_csum(cmd: &[u8]) -> u8 {
    let sum: u8 = cmd.iter().take(7).fold(0u8, |a, &b| a.wrapping_add(b));
    0xFFu8.wrapping_sub(sum)
}

fn gearhub_exchange(io: &dyn HidIo, op: u8, args: &[u8]) -> Option<Vec<u8>> {
    let mut pkt = [0u8; 65];
    pkt[0] = 0x00;
    pkt[1] = op;
    let n = args.len().min(6);
    pkt[2..2 + n].copy_from_slice(&args[..n]);
    pkt[8] = gearhub_bit7_csum(&pkt[1..8]);
    if !io.set_feature(&pkt) && !io.write(&pkt) {
        return None;
    }
    io.pause(25);
    let raw = io.get_feature(0).or_else(|| io.read(150))?;
    let body = if raw.len() >= 65 && raw[0] == 0 { &raw[1..] } else { &raw[..] };
    (body.len() >= 9 && body[0] == op).then(|| body.to_vec())
}

fn gearhub_model_from_id(dev_id: u16, pid: u16) -> (&'static str, u16) {
    match dev_id {
        2285 => ("Lingbao M5 Pro", 26_000),
        1893 => ("Attack Shark R2", 42_000),
        _ => match pid {
            0x5043 | 0x5045 => ("XINMENG M3", 26_000),
            _ => ("GearHub Wireless Mouse", 26_000),
        },
    }
}

pub struct GearHubDriver;
pub static GEARHUB_DRIVER: GearHubDriver = GearHubDriver;

impl FamilyDriver for GearHubDriver {
    fn id(&self) -> &'static str {
        FAMILY_GEARHUB
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == GEARHUB_VID
            && matches!(coll.pid, 0x402D | 0x4026 | 0x5007 | 0x5043 | 0x5045)
            && coll.usage_page == 0xFFFF
            && coll.feat_len() >= 64
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let ver = gearhub_exchange(io, 0x8F, &[])?;
        let dev_id = u16::from_le_bytes([ver[1], ver[2]]);
        let (model, dpi_max) = gearhub_model_from_id(dev_id, coll.pid);
        let dpi_rep = gearhub_exchange(io, 0x84, &[])?;
        let dpi_val = u16::from_le_bytes([dpi_rep[1], dpi_rep[2]]).clamp(50, dpi_max);
        let battery = gearhub_exchange(io, 0x83, &[]).and_then(|b| (b[1] <= 100).then_some((i32::from(b[1]), b[2] != 0)));
        let wireless = matches!(coll.pid, 0x402D | 0x5007 | 0x5045);
        let max_poll = if matches!(coll.pid, 0x4026 | 0x5043 | 0x5045) { 1000 } else { 8000 };
        let rates: Vec<u16> = GEARHUB_POLLING.iter().copied().filter(|&r| r <= max_poll).collect();
        let caps = MouseCaps {
            family: FAMILY_GEARHUB.into(),
            model: model.into(),
            connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((50, dpi_max, 50)),
            dpi_writable: true,
            polling_rates: rates,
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
        let StageChange::Set { slot: 0, dpi } = change else { return None };
        let [lo, hi] = dpi.to_le_bytes();
        gearhub_exchange(io, 0x04, &[lo, hi, lo, hi])?;
        let _ = coll;
        let rep = gearhub_exchange(io, 0x84, &[])?;
        let got = u16::from_le_bytes([rep[1], rep[2]]);
        (got == dpi).then(|| make_dpi_state(&[got], 0))?
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(hz) = requested {
            let idx = GEARHUB_POLLING.iter().position(|&r| r == hz)? as u8;
            gearhub_exchange(io, 0x05, &[idx])?;
        }
        let rep = gearhub_exchange(io, 0x85, &[])?;
        let got = *GEARHUB_POLLING.get(usize::from(rep[1]))?;
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn lift_off(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(lvl) = requested {
            let wire = match lvl {
                1 => 1u8,
                3 => 2,
                _ => return None,
            };
            gearhub_exchange(io, 0x06, &[wire])?;
        }
        let rep = gearhub_exchange(io, 0x86, &[])?;
        let got = if rep[1] <= 1 { 1 } else { 3 };
        requested.is_none_or(|r| r == got).then_some(got)
    }
}

// ---------------------------------------------------------------------------
// 3. Dareu (0x260D: A950 PRO Mg 0x1114/0x1117, A950 Wing 0x1154/0x1196)
// ---------------------------------------------------------------------------

pub const FAMILY_DAREU: &str = "dareu";
const DAREU_VID: u16 = 0x260D;

fn dareu_info(pid: u16) -> Option<(&'static str, bool, u16)> {
    Some(match pid {
        0x1117 => ("Dareu A950 PRO Mg", false, 1000),
        0x1114 => ("Dareu A950 PRO Mg", true, 4000),
        0x1196 => ("Dareu A950 Wing", false, 1000),
        0x1154 => ("Dareu A950 Wing", true, 8000),
        _ => return None,
    })
}

fn dareu_cmd(io: &dyn HidIo, cmd: u8, addr: u16, data: &[u8]) -> Option<Vec<u8>> {
    let mut pkt = [0u8; 17];
    pkt[0] = 0x08;
    pkt[1] = cmd;
    pkt[3] = (addr >> 8) as u8;
    pkt[4] = (addr & 0xFF) as u8;
    pkt[5] = data.len() as u8;
    let n = data.len().min(10);
    pkt[6..6 + n].copy_from_slice(&data[..n]);
    pkt[16] = packet_checksum(&pkt[1..16]);
    if !io.set_feature(&pkt) && !io.write(&pkt) {
        return None;
    }
    io.pause(15);
    let rep = io.read(120).or_else(|| io.get_feature(0x09)).or_else(|| io.get_feature(0x08))?;
    let d = if matches!(rep.first(), Some(&0x08 | &0x09)) { &rep[1..] } else { &rep[..] };
    (d.len() >= 16 && d[0] == cmd && d[1] == 0).then(|| d[..16].to_vec())
}

fn dareu_read_flash(io: &dyn HidIo, addr: u16, len: u8) -> Option<Vec<u8>> {
    let mut pkt = [0u8; 17];
    pkt[0] = 0x08;
    pkt[1] = 0x08;
    pkt[3] = (addr >> 8) as u8;
    pkt[4] = (addr & 0xFF) as u8;
    pkt[5] = len;
    pkt[16] = packet_checksum(&pkt[1..16]);
    if !io.set_feature(&pkt) && !io.write(&pkt) {
        return None;
    }
    io.pause(15);
    let rep = io.read(120).or_else(|| io.get_feature(0x09))?;
    let d = if matches!(rep.first(), Some(&0x08 | &0x09)) { &rep[1..] } else { &rep[..] };
    (d.len() >= 5 + usize::from(len) && d[0] == 0x08 && d[1] == 0).then(|| d[5..5 + usize::from(len)].to_vec())
}

fn dareu_read_dpi(io: &dyn HidIo) -> Option<DpiState> {
    let hdr = dareu_read_flash(io, 0x00, 6)?;
    let count = usize::from(unpack_scalar(hdr[2], hdr[3])?).clamp(1, 5);
    let active = usize::from(unpack_scalar(hdr[4], hdr[5])?);
    let mut vals = Vec::with_capacity(count);
    for i in 0..count {
        let raw = dareu_read_flash(io, 0x0C + (i as u16) * 4, 4)?;
        vals.push(decode_dpi_stage(&raw)?);
    }
    make_dpi_state(&vals, active)
}

pub struct DareuDriver;
pub static DAREU_DRIVER: DareuDriver = DareuDriver;

impl FamilyDriver for DareuDriver {
    fn id(&self) -> &'static str {
        FAMILY_DAREU
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == DAREU_VID && dareu_info(coll.pid).is_some() && matches!(coll.usage_page, 0xFF02 | 0xFF05)
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let (model, wireless, max_poll) = dareu_info(coll.pid)?;
        let dpi = dareu_read_dpi(io)?;
        let battery = dareu_cmd(io, 0x04, 0, &[]).and_then(|r| (r[5] <= 100).then_some((i32::from(r[5]), r[6] != 0)));
        let rates: Vec<u16> = [125, 250, 500, 1000, 2000, 4000, 8000].into_iter().filter(|&r| r <= max_poll).collect();
        let caps = MouseCaps {
            family: FAMILY_DAREU.into(),
            model: model.into(),
            connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((100, 26_000, 50)),
            dpi_writable: true,
            polling_rates: rates,
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 5,
            lift_off_levels: vec![1, 3],
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: Some(dpi), battery })
    }

    fn change_dpi(&self, _coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let cur = dareu_read_dpi(io)?;
        let mut vals: Vec<u16> = cur.stages.iter().map(|s| s.1).collect();
        let mut active = cur.active;
        if !apply_stage_change(&mut vals, &mut active, change, 100, 26_000, 50, 5) {
            return None;
        }
        dareu_cmd(io, 0x07, 0x02, &scalar_pair(vals.len() as u8))?;
        dareu_cmd(io, 0x07, 0x04, &scalar_pair(active as u8))?;
        for (i, &d) in vals.iter().enumerate() {
            dareu_cmd(io, 0x07, 0x0C + (i as u16) * 4, &encode_dpi_stage(d)?)?;
        }
        dareu_read_dpi(io).filter(|s| s.stages.len() == vals.len())
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let (_, _, max_poll) = dareu_info(coll.pid)?;
        if let Some(hz) = requested {
            if hz > max_poll {
                return None;
            }
            dareu_cmd(io, 0x07, 0x00, &scalar_pair(encode_polling_rate(hz)?))?;
        }
        let raw = dareu_read_flash(io, 0x00, 2)?;
        let got = decode_polling_rate(unpack_scalar(raw[0], raw[1])?)?;
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn lift_off(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(lvl) = requested {
            let code = match lvl {
                1 => 1u8,
                3 => 2,
                _ => return None,
            };
            dareu_cmd(io, 0x07, 0x0A, &scalar_pair(code))?;
        }
        let raw = dareu_read_flash(io, 0x0A, 2)?;
        let got = match unpack_scalar(raw[0], raw[1])? {
            1 => 1,
            2 => 3,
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
    fn redragon_holtek_and_gearhub_simulated() {
        // Redragon M724 Holtek
        let mem = Rc::new(RefCell::new(vec![0u8; 64]));
        {
            let mut m = mem.borrow_mut();
            m[0x02] = 0x01; // 1000 Hz
            m[0x08] = 1; // active 800
            m[0x10..0x12].copy_from_slice(&400u16.to_le_bytes());
            m[0x12..0x14].copy_from_slice(&800u16.to_le_bytes());
            m[0x14..0x16].copy_from_slice(&1600u16.to_le_bytes());
            m[0x16..0x18].copy_from_slice(&3200u16.to_le_bytes());
        }
        let mc = Rc::clone(&mem);
        let io = MockHid::new().on_feature(move |req, q| {
            let cmd = req[1];
            let addr = usize::from(u16::from_le_bytes([req[2], req[3]]));
            let len = usize::from(req[4]);
            if cmd == 0xF2 {
                let mut r = vec![0u8; 16];
                r[0] = HOLTEK_REPORT;
                r[1] = 0x08;
                r[2] = req[2];
                r[3] = 0x32 + req[3];
                r[4] = len as u8;
                r[6] = 0xFA;
                r[7] = 0xFA;
                r[8..8 + len].copy_from_slice(&mc.borrow()[addr..addr + len]);
                q.push_back(r);
            } else if cmd == 0xF3 {
                mc.borrow_mut()[addr..addr + len].copy_from_slice(&req[8..8 + len]);
            }
        });
        let c = coll(HOLTEK_VID, 0xFC7A, 0xFFA0, 0x01, 0, 0, 16);
        let st = HOLTEK_DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(st.caps.model, "Redragon M724 K1NG 1K");
        assert_eq!(HOLTEK_DRIVER.polling_rate(&c, &io, Some(500)), Some(500));
        assert_eq!(HOLTEK_DRIVER.change_dpi(&c, &io, StageChange::Set { slot: 1, dpi: 1200 }).unwrap().stages[1], (2, 1200));

        // GearHub Attack Shark R2 (device id 1893)
        let gdpi = Rc::new(RefCell::new(1600u16));
        let gpoll = Rc::new(RefCell::new(3u8)); // 1000 Hz
        let (gd, gp) = (Rc::clone(&gdpi), Rc::clone(&gpoll));
        let io2 = MockHid::new().on_feature(move |req, q| {
            let op = req[1];
            let mut r = vec![0u8; 65];
            r[1] = op;
            match op {
                0x8F => r[2..4].copy_from_slice(&1893u16.to_le_bytes()),
                0x84 => r[2..4].copy_from_slice(&gd.borrow().to_le_bytes()),
                0x04 => *gd.borrow_mut() = u16::from_le_bytes([req[2], req[3]]),
                0x85 => r[2] = *gp.borrow(),
                0x05 => *gp.borrow_mut() = req[2],
                0x83 => { r[2] = 74; r[3] = 0; }
                _ => {}
            }
            q.push_back(r);
        });
        let c2 = coll(GEARHUB_VID, 0x402D, 0xFFFF, 2, 0, 0, 65);
        let st2 = GEARHUB_DRIVER.probe(&c2, &io2, "").unwrap();
        assert_eq!(st2.caps.model, "Attack Shark R2");
        assert_eq!(st2.battery, Some((74, false)));
        assert_eq!(GEARHUB_DRIVER.polling_rate(&c2, &io2, Some(8000)), Some(8000));
    }
}
