//! Classic wired & enthusiast mouse settings families:
//! - Corsair legacy (0x1B1C:0x1B5C NIGHTSWORD RGB, 0x1B5D IRONCLAW RGB)
//! - Microsoft Intellimouse (0x045E:0x0823 Classic, 0x082A Pro)
//! - Zaunkoenig (0x0483:0xA3CF M2K, 0xA462 M3K)
//! - ASUS ROG (0x0B05:0x1845 Gladius II P502 & ROG siblings)
//! - ROCCAT (0x1E7D:0x2C8E/0x2C92/0x2C8F Kone Pro Air / Kone Pro)
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/{corsair,microsoft,zaunkoenig,asus,roccat}/index.ts.
use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, make_dpi_state};
use crate::hid::HidColl;

// ---------------------------------------------------------------------------
// 1. Corsair Legacy (0x1B1C:0x1B5C NIGHTSWORD RGB, 0x1B5D IRONCLAW RGB)
// ---------------------------------------------------------------------------

pub const FAMILY_CORSAIR: &str = "corsair-legacy";
const CORSAIR_VID: u16 = 0x1B1C;
const CORSAIR_POLLING: &[u16] = &[125, 250, 500, 1000];

fn corsair_model(pid: u16) -> Option<(&'static str, u16, usize)> {
    match pid {
        0x1B5C => Some(("Corsair NIGHTSWORD RGB", 18_000, 5)),
        0x1B5D => Some(("Corsair IRONCLAW RGB", 18_000, 3)),
        _ => None,
    }
}

fn corsair_exchange(io: &dyn HidIo, cmd: u8, sub: u8, args: &[u8]) -> Option<Vec<u8>> {
    let mut pkt = [0u8; 65];
    pkt[1] = cmd;
    pkt[2] = sub;
    let n = args.len().min(62);
    pkt[3..3 + n].copy_from_slice(&args[..n]);
    if !io.set_feature(&pkt) {
        return None;
    }
    io.pause(15);
    let raw = io.get_feature(0)?;
    let body = if raw.len() >= 65 && raw[0] == 0 { &raw[1..] } else { &raw[..] };
    (body.len() >= 8 && body[0] == cmd).then(|| body.to_vec())
}

fn corsair_read_dpi(io: &dyn HidIo, slots: usize) -> Option<DpiState> {
    let mut vals = Vec::with_capacity(slots);
    for slot in 0..slots {
        let rep = corsair_exchange(io, 0x0E, 0x13, &[0xD0 + slot as u8])?;
        // GET returns DPI X/Y big-endian
        let dpi = u16::from_be_bytes([rep[4], rep[5]]);
        if (100..=18_000).contains(&dpi) {
            vals.push(dpi);
        }
    }
    make_dpi_state(&vals, 0)
}

pub struct CorsairDriver;
pub static CORSAIR_DRIVER: CorsairDriver = CorsairDriver;

impl FamilyDriver for CorsairDriver {
    fn id(&self) -> &'static str {
        FAMILY_CORSAIR
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == CORSAIR_VID && corsair_model(coll.pid).is_some() && coll.usage_page == 0xFFC2 && coll.usage_id == 4 && coll.feat_len() >= 64
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let (model, dpi_max, slots) = corsair_model(coll.pid)?;
        let dpi = corsair_read_dpi(io, slots)?;
        let caps = MouseCaps {
            family: FAMILY_CORSAIR.into(),
            model: model.into(),
            connection: "USB cable".into(),
            dpi: Some((100, dpi_max, 100)),
            dpi_writable: true,
            polling_rates: CORSAIR_POLLING.to_vec(),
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
        let (_, dpi_max, slots) = corsair_model(coll.pid)?;
        let StageChange::Set { slot, dpi } = change else { return None };
        if slot >= slots || !(100..=dpi_max).contains(&dpi) {
            return None;
        }
        // Asymmetric byte order: SET uses little-endian X/Y
        let [lo, hi] = dpi.to_le_bytes();
        corsair_exchange(io, 0x07, 0x13, &[0xD0 + slot as u8, 0, lo, hi, lo, hi])?;
        corsair_read_dpi(io, slots).filter(|s| s.stages.get(slot).map(|x| x.1) == Some(dpi))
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
            corsair_exchange(io, 0x07, 0x0A, &[ms])?;
        }
        let rep = corsair_exchange(io, 0x0E, 0x0A, &[])?;
        let got = match rep[4] {
            1 => 1000,
            2 => 500,
            4 => 250,
            8 => 125,
            _ => return None,
        };
        requested.is_none_or(|r| r == got).then_some(got)
    }
}

// ---------------------------------------------------------------------------
// 2. Microsoft Intellimouse (0x045E:0x0823 Classic, 0x082A Pro)
// ---------------------------------------------------------------------------

pub const FAMILY_MICROSOFT: &str = "microsoft";
const MS_VID: u16 = 0x045E;

fn ms_info(pid: u16) -> Option<(&'static str, u16, u16, u16)> {
    // (name, dpi_max, dpi_step, usage_page)
    match pid {
        0x0823 => Some(("Microsoft Classic Intellimouse", 3200, 200, 0x000C)),
        0x082A => Some(("Microsoft Pro Intellimouse", 16_000, 50, 0xFF07)),
        _ => None,
    }
}

fn ms_read_prop(io: &dyn HidIo, prop_read: u8) -> Option<Vec<u8>> {
    let mut req = [0u8; 32];
    req[0] = 0x24;
    req[1] = prop_read;
    req[2] = 0x00;
    if !io.set_feature(&req) {
        return None;
    }
    io.pause(15);
    let rep = io.get_feature(0x27)?;
    (rep.len() >= 6 && rep[1] == prop_read).then_some(rep)
}

fn ms_write_prop(io: &dyn HidIo, prop_write: u8, data: &[u8]) -> bool {
    let mut req = [0u8; 32];
    req[0] = 0x24;
    req[1] = prop_write;
    req[2] = data.len() as u8;
    let n = data.len().min(28);
    req[3..3 + n].copy_from_slice(&data[..n]);
    io.set_feature(&req)
}

pub struct MicrosoftDriver;
pub static MICROSOFT_DRIVER: MicrosoftDriver = MicrosoftDriver;

impl FamilyDriver for MicrosoftDriver {
    fn id(&self) -> &'static str {
        FAMILY_MICROSOFT
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == MS_VID && ms_info(coll.pid).is_some_and(|(_, _, _, up)| coll.usage_page == up) && coll.feat_len() >= 8
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let (model, dpi_max, dpi_step, _) = ms_info(coll.pid)?;
        let rep = ms_read_prop(io, 0x97)?;
        let dpi_val = u16::from_le_bytes([rep[4], rep[5]]);
        if !(200..=dpi_max).contains(&dpi_val) {
            return None;
        }
        let is_pro = coll.pid == 0x082A;
        let caps = MouseCaps {
            family: FAMILY_MICROSOFT.into(),
            model: model.into(),
            connection: "USB cable".into(),
            dpi: Some((200, dpi_max, dpi_step)),
            dpi_writable: true,
            polling_rates: if is_pro { vec![125, 500, 1000] } else { vec![125, 500, 1000] },
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: if is_pro { vec![1, 3] } else { Vec::new() },
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: make_dpi_state(&[dpi_val], 0), battery: None })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let (_, dpi_max, dpi_step, _) = ms_info(coll.pid)?;
        let StageChange::Set { slot: 0, dpi } = change else { return None };
        if !(200..=dpi_max).contains(&dpi) || !dpi.is_multiple_of(dpi_step) {
            return None;
        }
        let [lo, hi] = dpi.to_le_bytes();
        if !ms_write_prop(io, 0x96, &[0x00, lo, hi]) {
            return None;
        }
        let rep = ms_read_prop(io, 0x97)?;
        let got = u16::from_le_bytes([rep[4], rep[5]]);
        (got == dpi).then(|| make_dpi_state(&[got], 0))?
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(hz) = requested {
            let code = match hz {
                1000 => 0u8,
                500 => 1,
                125 => 2,
                _ => return None,
            };
            if !ms_write_prop(io, 0x83, &[code]) {
                return None;
            }
        }
        let rep = ms_read_prop(io, 0x84)?;
        let got = match rep[3] {
            0 => 1000,
            1 => 500,
            2 => 125,
            _ => return None,
        };
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn lift_off(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if coll.pid != 0x082A {
            return None;
        }
        if let Some(lvl) = requested {
            let code = match lvl {
                1 => 0u8,
                3 => 1,
                _ => return None,
            };
            if !ms_write_prop(io, 0xB8, &[code]) {
                return None;
            }
        }
        let rep = ms_read_prop(io, 0xB6)?;
        let got = if rep[3] == 0 { 1 } else { 3 };
        requested.is_none_or(|r| r == got).then_some(got)
    }
}

// ---------------------------------------------------------------------------
// 3. Zaunkoenig (0x0483:0xA3CF M2K, 0xA462 M3K) — Feature Report 3 (16-bit word)
// ---------------------------------------------------------------------------

pub const FAMILY_ZAUNKOENIG: &str = "zaunkoenig";
const ZK_VID: u16 = 0x0483;
const ZK_CFG_REPORT: u8 = 3;
const ZK_POLLING: [u16; 4] = [8000, 4000, 2000, 1000];

fn zk_info(pid: u16) -> Option<(&'static str, u16, u16)> {
    // (name, dpi_step, dpi_max)
    match pid {
        0xA3CF => Some(("Zaunkoenig M2K", 100, 12_000)),
        0xA462 => Some(("Zaunkoenig M3K", 50, 25_600)),
        _ => None,
    }
}

fn zk_read_word(io: &dyn HidIo) -> Option<u16> {
    let raw = io.get_feature(ZK_CFG_REPORT)?;
    let off = usize::from(raw.first() == Some(&ZK_CFG_REPORT));
    if raw.len() < off + 2 {
        return None;
    }
    Some(u16::from_le_bytes([raw[off], raw[off + 1]]))
}

fn zk_write_word(io: &dyn HidIo, word: u16) -> bool {
    let [lo, hi] = word.to_le_bytes();
    io.set_feature_exact(&[ZK_CFG_REPORT, lo, hi])
}

pub struct ZaunkoenigDriver;
pub static ZAUNKOENIG_DRIVER: ZaunkoenigDriver = ZaunkoenigDriver;

impl FamilyDriver for ZaunkoenigDriver {
    fn id(&self) -> &'static str {
        FAMILY_ZAUNKOENIG
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == ZK_VID && zk_info(coll.pid).is_some() && coll.usage_page == 0xFF00 && coll.feat_len() >= 3
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let (model, step, max_dpi) = zk_info(coll.pid)?;
        let word = zk_read_word(io)?;
        let dpi = ((word & 0x01FF) + 1).saturating_mul(step);
        let high_speed = (word & 0x2000) != 0;
        let rates = if high_speed { vec![1000, 2000, 4000, 8000] } else { vec![1000] };
        let caps = MouseCaps {
            family: FAMILY_ZAUNKOENIG.into(),
            model: model.into(),
            connection: "USB cable".into(),
            dpi: Some((step, max_dpi, step)),
            dpi_writable: true,
            polling_rates: rates,
            polling_writable: high_speed,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: Vec::new(),
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: make_dpi_state(&[dpi], 0), battery: None })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let (_, step, max_dpi) = zk_info(coll.pid)?;
        let StageChange::Set { slot: 0, dpi } = change else { return None };
        if !(step..=max_dpi).contains(&dpi) || !dpi.is_multiple_of(step) {
            return None;
        }
        let word = zk_read_word(io)?;
        let raw_dpi = (dpi / step - 1) & 0x01FF;
        let next = (word & !0x01FF) | raw_dpi;
        if !zk_write_word(io, next) {
            return None;
        }
        let got_word = zk_read_word(io)?;
        let got = ((got_word & 0x01FF) + 1) * step;
        (got == dpi).then(|| make_dpi_state(&[got], 0))?
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let word = zk_read_word(io)?;
        let high_speed = (word & 0x2000) != 0;
        if let Some(hz) = requested {
            if !high_speed {
                return None;
            }
            let code = ZK_POLLING.iter().position(|&r| r == hz)? as u16;
            let next = (word & !0x1800) | ((code & 0x03) << 11);
            if !zk_write_word(io, next) {
                return None;
            }
            let got_word = zk_read_word(io)?;
            let got = ZK_POLLING[usize::from((got_word >> 11) & 0x03)];
            return (got == hz).then_some(got);
        }
        Some(if high_speed { ZK_POLLING[usize::from((word >> 11) & 0x03)] } else { 1000 })
    }
}

// ---------------------------------------------------------------------------
// 4. ASUS ROG (0x0B05:0x1845 Gladius II P502 & ROG mice) + ROCCAT (0x1E7D)
// ---------------------------------------------------------------------------

pub const FAMILY_ASUS: &str = "asus-rog";
const ASUS_VID: u16 = 0x0B05;

fn asus_model(pid: u16, product_name: &str) -> Option<(String, u16, u16)> {
    match pid {
        0x1845 => Some(("ASUS ROG Gladius II P502".into(), 12_000, 1000)),
        0x193C | 0x193E | 0x19CE | 0x1A68 | 0x1ACE => {
            let name = if product_name.is_empty() { format!("ASUS ROG Mouse {pid:04X}") } else { product_name.to_owned() };
            // One byte holds the DPI in steps of 50: 12,800 is the highest it can say.
            Some((name, 12_800, if pid == 0x1ACE { 8000 } else { 1000 }))
        }
        _ => None,
    }
}

fn asus_exchange(io: &dyn HidIo, cmd: &[u8]) -> Option<Vec<u8>> {
    let mut pkt = [0u8; 65];
    let n = cmd.len().min(64);
    pkt[1..1 + n].copy_from_slice(&cmd[..n]);
    io.flush();
    if !io.write(&pkt) {
        return None;
    }
    let rep = io.read(150)?;
    (rep.len() >= 8 && rep[0] == cmd[0]).then_some(rep)
}

pub struct AsusDriver;
pub static ASUS_DRIVER: AsusDriver = AsusDriver;

impl FamilyDriver for AsusDriver {
    fn id(&self) -> &'static str {
        FAMILY_ASUS
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == ASUS_VID && asus_model(coll.pid, "").is_some() && coll.usage_page == 0xFF01 && coll.in_len() >= 64
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, product_name: &str) -> Option<OpenMouseState> {
        let (model, dpi_max, max_poll) = asus_model(coll.pid, product_name)?;
        let rep = asus_exchange(io, &[0x12, 0x04, 0x00])?;
        let d1 = (u16::from(rep[4]) + 1) * 50;
        let d2 = (u16::from(rep[5]) + 1) * 50;
        let vals = if d2 >= 100 && d2 <= dpi_max { vec![d1.clamp(100, dpi_max), d2] } else { vec![d1.clamp(100, dpi_max)] };
        let rates: Vec<u16> = [125, 250, 500, 1000, 2000, 4000, 8000].into_iter().filter(|&r| r <= max_poll).collect();
        let caps = MouseCaps {
            family: FAMILY_ASUS.into(),
            model,
            connection: if coll.pid == 0x1ACE { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((100, dpi_max, 50)),
            dpi_writable: true,
            polling_rates: rates,
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: Vec::new(),
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: make_dpi_state(&vals, 0), battery: None })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let (_, dpi_max, _) = asus_model(coll.pid, "")?;
        let StageChange::Set { slot, dpi } = change else { return None };
        if slot >= 2 || !(100..=dpi_max).contains(&dpi) || !dpi.is_multiple_of(50) {
            return None;
        }
        let code = (dpi / 50 - 1) as u8;
        asus_exchange(io, &[0x51, 0x31, slot as u8, 0x00, code])?;
        asus_exchange(io, &[0x50, 0x03])?; // commit
        let rep = asus_exchange(io, &[0x12, 0x04, 0x00])?;
        let got = (u16::from(rep[4 + slot]) + 1) * 50;
        let other = (u16::from(rep[4 + (1 - slot)]) + 1) * 50;
        let vals = if slot == 0 { vec![got, other] } else { vec![other, got] };
        (got == dpi).then(|| make_dpi_state(&vals, slot))?
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(hz) = requested {
            let code = match hz {
                125 => 0u8,
                250 => 1,
                500 => 2,
                1000 => 3,
                2000 => 4,
                4000 => 5,
                8000 => 6,
                _ => return None,
            };
            asus_exchange(io, &[0x51, 0x31, 0x04, 0x00, code])?;
            asus_exchange(io, &[0x50, 0x03])?;
        }
        let rep = asus_exchange(io, &[0x12, 0x04, 0x00])?;
        let got = match rep[6] {
            0 => 125,
            1 => 250,
            2 => 500,
            3 => 1000,
            4 => 2000,
            5 => 4000,
            6 => 8000,
            _ => return None,
        };
        requested.is_none_or(|r| r == got).then_some(got)
    }
}

pub const FAMILY_ROCCAT: &str = "roccat";
const ROCCAT_VID: u16 = 0x1E7D;

fn roccat_info(pid: u16) -> Option<(&'static str, bool)> {
    Some(match pid {
        0x2C8E => ("ROCCAT Kone Pro Air", true),
        0x2C92 => ("ROCCAT Kone Pro Air", false),
        0x2C8F => ("ROCCAT Kone Pro", false),
        0x2C8B => ("ROCCAT Kone XP", false),
        _ => return None,
    })
}

fn roccat_exchange(io: &dyn HidIo, cmd: &[u8]) -> Option<Vec<u8>> {
    let mut pkt = [0u8; 65];
    let n = cmd.len().min(64);
    pkt[1..1 + n].copy_from_slice(&cmd[..n]);
    io.flush();
    if !io.write(&pkt) {
        return None;
    }
    let rep = io.read(150)?;
    (rep.len() >= 10 && rep[0] == 0x10 && rep[1] == 0x50).then_some(rep)
}

pub struct RoccatDriver;
pub static ROCCAT_DRIVER: RoccatDriver = RoccatDriver;

impl FamilyDriver for RoccatDriver {
    fn id(&self) -> &'static str {
        FAMILY_ROCCAT
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == ROCCAT_VID && roccat_info(coll.pid).is_some() && coll.usage_page == 0xFF00 && coll.in_len() >= 64
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let (model, wireless) = roccat_info(coll.pid)?;
        let rep = roccat_exchange(io, &[0x10, 0x50, 0x14])?;
        let active = usize::from(rep[4]).min(4);
        let mut vals = Vec::with_capacity(5);
        for i in 0..5 {
            let d = u16::from_le_bytes([rep[6 + i * 2], rep[7 + i * 2]]);
            if (50..=19_000).contains(&d) {
                vals.push(d);
            }
        }
        let caps = MouseCaps {
            family: FAMILY_ROCCAT.into(),
            model: model.into(),
            connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((50, 19_000, 50)),
            dpi_writable: true,
            polling_rates: vec![125, 250, 500, 1000],
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: Vec::new(),
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: make_dpi_state(&vals, active), battery: None })
    }

    fn change_dpi(&self, _coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let StageChange::Set { slot, dpi } = change else { return None };
        if slot >= 5 || !(50..=19_000).contains(&dpi) || !dpi.is_multiple_of(50) {
            return None;
        }
        let mut rep = roccat_exchange(io, &[0x10, 0x50, 0x14])?;
        rep[2] = 0x15; // write performance
        rep[6 + slot * 2..8 + slot * 2].copy_from_slice(&dpi.to_le_bytes());
        roccat_exchange(io, &rep)?;
        let after = roccat_exchange(io, &[0x10, 0x50, 0x14])?;
        let vals: Vec<u16> = (0..5).map(|i| u16::from_le_bytes([after[6 + i * 2], after[7 + i * 2]])).collect();
        (vals[slot] == dpi).then(|| make_dpi_state(&vals, usize::from(after[4]).min(4)))?
    }

    fn polling_rate(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let mut rep = roccat_exchange(io, &[0x10, 0x50, 0x14])?;
        if let Some(hz) = requested {
            let code = match hz {
                125 => 0u8,
                250 => 1,
                500 => 2,
                1000 => 3,
                _ => return None,
            };
            rep[2] = 0x15;
            rep[5] = code;
            roccat_exchange(io, &rep)?;
            rep = roccat_exchange(io, &[0x10, 0x50, 0x14])?;
        }
        let got = match rep[5] {
            0 => 125,
            1 => 250,
            2 => 500,
            3 => 1000,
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
    fn zaunkoenig_m3k_microsoft_pro_and_corsair_simulated() {
        // Zaunkoenig M3K (word: high-speed bit 0x2000, 8000 Hz = code 0, 1600 DPI = 31)
        let word = Rc::new(RefCell::new(0x2000u16 | 31u16));
        let wc = Rc::clone(&word);
        let io = MockHid::new().on_feature(move |req, q| {
            if req[0] == ZK_CFG_REPORT && req.len() >= 3 {
                *wc.borrow_mut() = u16::from_le_bytes([req[1], req[2]]);
            }
            let [lo, hi] = wc.borrow().to_le_bytes();
            q.push_back(vec![ZK_CFG_REPORT, lo, hi]);
        });
        io.push_feat(vec![ZK_CFG_REPORT, 31, 0x20]);
        let c = coll(ZK_VID, 0xA462, 0xFF00, 1, 0, 0, 3);
        let st = ZAUNKOENIG_DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(st.caps.model, "Zaunkoenig M3K");
        assert_eq!(st.dpi.unwrap().stages, vec![(1, 1600)]);
        io.push_feat(vec![ZK_CFG_REPORT, 31, 0x20]);
        assert_eq!(ZAUNKOENIG_DRIVER.polling_rate(&c, &io, Some(4000)), Some(4000));

        // Microsoft Pro Intellimouse
        let mdpi = Rc::new(RefCell::new(800u16));
        let mpoll = Rc::new(RefCell::new(0u8)); // 1000 Hz
        let (mdc, mpc) = (Rc::clone(&mdpi), Rc::clone(&mpoll));
        let io2 = MockHid::new().on_feature(move |req, q| {
            let mut r = vec![0u8; 32];
            r[0] = 0x27;
            r[1] = req[1];
            match req[1] {
                0x97 => {
                    r[4..6].copy_from_slice(&mdc.borrow().to_le_bytes());
                    q.push_back(r);
                }
                0x96 => *mdc.borrow_mut() = u16::from_le_bytes([req[4], req[5]]),
                0x84 => {
                    r[3] = *mpc.borrow();
                    q.push_back(r);
                }
                0x83 => *mpc.borrow_mut() = req[3],
                _ => {}
            }
        });
        let c2 = coll(MS_VID, 0x082A, 0xFF07, 0x0212, 0, 0, 32);
        let st2 = MICROSOFT_DRIVER.probe(&c2, &io2, "").unwrap();
        assert_eq!(st2.caps.model, "Microsoft Pro Intellimouse");
        assert_eq!(MICROSOFT_DRIVER.change_dpi(&c2, &io2, StageChange::Set { slot: 0, dpi: 1600 }).unwrap().stages, vec![(1, 1600)]);
        assert_eq!(MICROSOFT_DRIVER.polling_rate(&c2, &io2, Some(500)), Some(500));

        // Corsair NIGHTSWORD RGB
        let cdpi = Rc::new(RefCell::new([800u16, 1500, 3000, 6000, 9000]));
        let cpoll = Rc::new(RefCell::new(1u8));
        let (cdc, cpc) = (Rc::clone(&cdpi), Rc::clone(&cpoll));
        let io3 = MockHid::new().on_feature(move |req, q| {
            let (cmd, sub) = (req[1], req[2]);
            let mut r = vec![0u8; 65];
            r[1] = cmd;
            r[2] = sub;
            match (cmd, sub) {
                (0x0E, 0x13) => {
                    let s = usize::from(req[3].saturating_sub(0xD0)).min(4);
                    r[5..7].copy_from_slice(&cdc.borrow()[s].to_be_bytes());
                }
                (0x07, 0x13) => {
                    let s = usize::from(req[3].saturating_sub(0xD0)).min(4);
                    cdc.borrow_mut()[s] = u16::from_le_bytes([req[5], req[6]]);
                }
                (0x0E, 0x0A) => r[5] = *cpc.borrow(),
                (0x07, 0x0A) => *cpc.borrow_mut() = req[3],
                _ => {}
            }
            q.push_back(r);
        });
        let c3 = coll(CORSAIR_VID, 0x1B5C, 0xFFC2, 4, 0, 0, 65);
        let st3 = CORSAIR_DRIVER.probe(&c3, &io3, "").unwrap();
        assert_eq!(st3.caps.model, "Corsair NIGHTSWORD RGB");
        assert_eq!(CORSAIR_DRIVER.change_dpi(&c3, &io3, StageChange::Set { slot: 0, dpi: 1200 }).unwrap().stages[0], (1, 1200));
        assert_eq!(CORSAIR_DRIVER.polling_rate(&c3, &io3, Some(500)), Some(500));
    }
}
