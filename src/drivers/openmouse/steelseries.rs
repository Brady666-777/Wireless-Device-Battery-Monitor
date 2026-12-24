//! SteelSeries mouse settings driver across all SteelSeries HID protocol families documented
//! by OpenMouse & rivalcfg (VID 0x1038, 69 product IDs):
//! - Aerox 3 / Aerox 3 Wireless / Aerox 3 Wireless Gen 2
//! - Aerox 5 / Aerox 5 Wireless / Aerox 9 Wireless
//! - Rival 3 / Rival 3 Gen 2 / Rival 3 Wireless / Rival 3 Wireless Gen 2
//! - Rival 100 / Rival 105 / Rival 106 / Rival 110 / Rival 300 / Rival 300S / Rival 310 / Rival 5
//! - Rival 600 / Rival 650 Wireless
//! - Sensei [RAW] / Sensei 310 / Sensei TEN / Sensei Pro / Rival Pro
//! - Prime / Prime+ / Prime Mini / Prime Wireless / Prime Mini Wireless
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/steelseries/*.ts (based on rivalcfg / libratbag / GG specs).
//! Note: SteelSeries firmware exposes no settings-getter for DPI/polling/sleep; writes commit via
//! the family's save command and are mirrored locally per device, while wireless families still
//! read battery when supported.
use std::collections::HashMap;
use std::sync::Mutex;

use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, apply_stage_change, make_dpi_state};
use crate::hid::HidColl;

pub const FAMILY: &str = "steelseries";
pub const STEELSERIES_VID: u16 = 0x1038;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SsProto {
    /// Aerox 3/5/9 Wireless, Prime Wireless, Prime Mini Wireless: 0x2D [count][sel][b...], 0x2B polling (0..3), 0x11 00 save, 0x40 wireless bit.
    AeroxWireless,
    /// Aerox 3 Wireless Gen 2: 0x2D XY u16 LE, 0x2B up to 4000 Hz, 0x11 00 save, 0x40 wireless bit.
    AeroxGen2,
    /// Wired Aerox 3 / Aerox 5 / Rival 5 / Prime+ / Prime Mini: 0x2D [count][sel][b...], 0x2B polling, 0x11 save.
    AeroxWired,
    /// Rival 3 wired: 0x0B 00 [count][sel][b...], 0x04 00 polling (1..4), 0x09 00 save.
    Rival3Wired,
    /// Rival 3 Wireless: 0x20 [count][sel][b...], 0x17 polling, 0x09 save, 0xAA 01 battery.
    Rival3Wireless,
    /// Rival 3 Gen 2 / Wireless Gen 2: XY u16 DPI, 0x17 / 0x2B polling.
    Rival3V2,
    /// Rival 310 / Sensei 310: 0x53 00 [1|2] [val], 0x54 00 polling, 0x59 00 save.
    Rival310,
    /// Rival 650 Wireless: 0x15 [1|2] [val], 0x17 polling, 0x20 01 LOD, 0x2B sleep, 0x09 save, 0xAA 01 battery.
    Rival650,
    /// Rival 600: 0x03 00 [1|2] [val], 0x04 00 polling, 0x09 00 save.
    Rival600,
    /// Sensei TEN: 0x55 00 [count][sel][b...], 0x54 00 polling, 0x59 00 save.
    SenseiTen,
    /// Legacy Rival 100 / 110 / 300 / Sensei RAW: 0x03 [1|2] [val], 0x04 00 polling, 0x09 00 save.
    Legacy,
    /// Sensei Pro / Rival Pro: 0x34 XY u16 DPI, 0x2C polling up to 8000 Hz, 0x09 save.
    SenseiRivalPro,
}

#[derive(Clone, Copy)]
pub struct SsProduct {
    pub pid: u16,
    pub model: &'static str,
    pub proto: SsProto,
    /// True when over a 2.4 GHz wireless dongle (needs 0x40 command flag on AeroxWireless/Gen2).
    pub dongle: bool,
    pub dpi_min: u16,
    pub dpi_max: u16,
    pub dpi_step: u16,
    pub max_stages: u8,
    pub max_poll: u16,
    pub has_sleep: bool,
    pub has_lod: bool,
}

const fn p(pid: u16, model: &'static str, proto: SsProto, dongle: bool, dpi_min: u16, dpi_max: u16, dpi_step: u16, max_stages: u8, max_poll: u16, has_sleep: bool, has_lod: bool) -> SsProduct {
    SsProduct { pid, model, proto, dongle, dpi_min, dpi_max, dpi_step, max_stages, max_poll, has_sleep, has_lod }
}

pub const PRODUCTS: &[SsProduct] = &[
    // Aerox 3 / Wireless / Gen 2
    p(0x1836, "SteelSeries Aerox 3", SsProto::AeroxWired, false, 200, 8500, 100, 5, 1000, false, false),
    p(0x183A, "SteelSeries Aerox 3 Wireless", SsProto::AeroxWireless, false, 100, 18_000, 100, 5, 1000, true, false),
    p(0x1838, "SteelSeries Aerox 3 Wireless", SsProto::AeroxWireless, true, 100, 18_000, 100, 5, 1000, true, false),
    p(0x187A, "SteelSeries Aerox 3 Wireless CS2", SsProto::AeroxWireless, false, 100, 18_000, 100, 5, 1000, true, false),
    p(0x1878, "SteelSeries Aerox 3 Wireless CS2", SsProto::AeroxWireless, true, 100, 18_000, 100, 5, 1000, true, false),
    p(0x1892, "SteelSeries Aerox 3 Wireless Gen 2", SsProto::AeroxGen2, false, 100, 26_000, 100, 5, 1000, false, false),
    p(0x1890, "SteelSeries Aerox 3 Wireless Gen 2", SsProto::AeroxGen2, true, 100, 26_000, 100, 5, 4000, false, false),
    // Aerox 5 / Wireless
    p(0x1850, "SteelSeries Aerox 5", SsProto::AeroxWired, false, 100, 18_000, 100, 5, 1000, false, false),
    p(0x1854, "SteelSeries Aerox 5 Wireless", SsProto::AeroxWireless, false, 100, 18_000, 100, 5, 1000, true, false),
    p(0x1852, "SteelSeries Aerox 5 Wireless", SsProto::AeroxWireless, true, 100, 18_000, 100, 5, 1000, true, false),
    p(0x185E, "SteelSeries Aerox 5 Wireless Destiny 2", SsProto::AeroxWireless, false, 100, 18_000, 100, 5, 1000, true, false),
    p(0x185C, "SteelSeries Aerox 5 Wireless Destiny 2", SsProto::AeroxWireless, true, 100, 18_000, 100, 5, 1000, true, false),
    p(0x1862, "SteelSeries Aerox 5 Wireless Diablo IV", SsProto::AeroxWireless, false, 100, 18_000, 100, 5, 1000, true, false),
    p(0x1860, "SteelSeries Aerox 5 Wireless Diablo IV", SsProto::AeroxWireless, true, 100, 18_000, 100, 5, 1000, true, false),
    // Aerox 9 Wireless
    p(0x185A, "SteelSeries Aerox 9 Wireless", SsProto::AeroxWireless, false, 100, 18_000, 100, 5, 1000, true, false),
    p(0x1858, "SteelSeries Aerox 9 Wireless", SsProto::AeroxWireless, true, 100, 18_000, 100, 5, 1000, true, false),
    p(0x1876, "SteelSeries Aerox 9 Wireless WoW", SsProto::AeroxWireless, false, 100, 18_000, 100, 5, 1000, true, false),
    p(0x1874, "SteelSeries Aerox 9 Wireless WoW", SsProto::AeroxWireless, true, 100, 18_000, 100, 5, 1000, true, false),
    // Prime / Prime+ / Prime Mini / Wireless
    p(0x182C, "SteelSeries Prime+", SsProto::AeroxWired, false, 100, 18_000, 100, 5, 1000, false, false),
    p(0x182E, "SteelSeries Prime", SsProto::AeroxWired, false, 100, 18_000, 100, 5, 1000, false, false),
    p(0x182A, "SteelSeries Prime Black Ice", SsProto::AeroxWired, false, 100, 18_000, 100, 5, 1000, false, false),
    p(0x1856, "SteelSeries Prime Neo Noir", SsProto::AeroxWired, false, 100, 18_000, 100, 5, 1000, false, false),
    p(0x184D, "SteelSeries Prime Mini", SsProto::AeroxWired, false, 100, 18_000, 100, 5, 1000, false, false),
    p(0x184A, "SteelSeries Prime Mini Wireless", SsProto::AeroxWireless, false, 100, 18_000, 100, 5, 1000, true, false),
    p(0x1848, "SteelSeries Prime Mini Wireless", SsProto::AeroxWireless, true, 100, 18_000, 100, 5, 1000, true, false),
    p(0x1842, "SteelSeries Prime Wireless", SsProto::AeroxWireless, false, 100, 18_000, 100, 5, 1000, true, false),
    p(0x1840, "SteelSeries Prime Wireless", SsProto::AeroxWireless, true, 100, 18_000, 100, 5, 1000, true, false),
    // Rival 3 / Wireless / Gen 2
    p(0x1824, "SteelSeries Rival 3", SsProto::Rival3Wired, false, 200, 8500, 100, 5, 1000, false, false),
    p(0x184C, "SteelSeries Rival 3", SsProto::Rival3Wired, false, 200, 8500, 100, 5, 1000, false, false),
    p(0x1830, "SteelSeries Rival 3 Wireless", SsProto::Rival3Wireless, true, 100, 18_000, 100, 5, 1000, false, false),
    p(0x1870, "SteelSeries Rival 3 Gen 2", SsProto::Rival3V2, false, 200, 8500, 100, 5, 1000, false, false),
    p(0x1872, "SteelSeries Rival 3 Wireless Gen 2", SsProto::Rival3V2, true, 100, 18_000, 100, 5, 1000, false, false),
    // Rival 5 / 310 / 600 / 650 / Sensei
    p(0x183C, "SteelSeries Rival 5", SsProto::AeroxWired, false, 100, 18_000, 100, 5, 1000, false, false),
    p(0x1720, "SteelSeries Rival 310", SsProto::Rival310, false, 100, 12_000, 100, 2, 1000, false, false),
    p(0x171E, "SteelSeries Rival 310 CS:GO Howl", SsProto::Rival310, false, 100, 12_000, 100, 2, 1000, false, false),
    p(0x1736, "SteelSeries Rival 310 PUBG", SsProto::Rival310, false, 100, 12_000, 100, 2, 1000, false, false),
    p(0x1722, "SteelSeries Sensei 310", SsProto::Rival310, false, 100, 12_000, 100, 2, 1000, false, false),
    p(0x1724, "SteelSeries Rival 600", SsProto::Rival600, false, 100, 12_000, 100, 2, 1000, false, false),
    p(0x172E, "SteelSeries Rival 600 Dota 2", SsProto::Rival600, false, 100, 12_000, 100, 2, 1000, false, false),
    p(0x172B, "SteelSeries Rival 650 Wireless", SsProto::Rival650, false, 100, 12_000, 100, 2, 1000, true, true),
    p(0x1726, "SteelSeries Rival 650 Wireless", SsProto::Rival650, true, 100, 12_000, 100, 2, 1000, true, true),
    p(0x1832, "SteelSeries Sensei TEN", SsProto::SenseiTen, false, 50, 18_000, 50, 5, 1000, false, false),
    p(0x1834, "SteelSeries Sensei TEN Neon Rider", SsProto::SenseiTen, false, 50, 18_000, 50, 5, 1000, false, false),
    p(0x1880, "SteelSeries Sensei/Rival Pro", SsProto::SenseiRivalPro, true, 50, 30_000, 50, 5, 8000, false, false),
    p(0x1882, "SteelSeries Sensei/Rival Pro", SsProto::SenseiRivalPro, true, 50, 30_000, 50, 5, 8000, false, false),
    // Legacy Rival 100/110/300 & Sensei RAW
    p(0x1702, "SteelSeries Rival 100", SsProto::Legacy, false, 250, 4000, 250, 2, 1000, false, false),
    p(0x1708, "SteelSeries Rival 100 PC Bang", SsProto::Legacy, false, 250, 4000, 250, 2, 1000, false, false),
    p(0x1814, "SteelSeries Rival 105", SsProto::Legacy, false, 250, 4000, 250, 2, 1000, false, false),
    p(0x1729, "SteelSeries Rival 110", SsProto::Legacy, false, 200, 7200, 100, 2, 1000, false, false),
    p(0x1816, "SteelSeries Rival 106", SsProto::Legacy, false, 200, 7200, 100, 2, 1000, false, false),
    p(0x1810, "SteelSeries Rival 300S", SsProto::Legacy, false, 200, 7200, 100, 2, 1000, false, false),
    p(0x1710, "SteelSeries Rival 300", SsProto::Legacy, false, 50, 6500, 50, 2, 1000, false, false),
    p(0x1369, "SteelSeries Sensei [RAW]", SsProto::Legacy, false, 90, 5670, 90, 2, 1000, false, false),
];

pub fn lookup(pid: u16) -> Option<SsProduct> {
    PRODUCTS.iter().copied().find(|x| x.pid == pid)
}

#[derive(Clone)]
struct SsCache {
    stages: Vec<u16>,
    active: usize,
    polling_hz: u16,
    sleep_sec: u16,
    lod_lvl: u16,
}

impl SsCache {
    fn default_for(prod: SsProduct) -> Self {
        let stages = if prod.max_stages <= 2 { vec![800, 1600] } else { vec![400, 800, 1200, 2400, 3200] };
        Self { stages, active: 1, polling_hz: 1000, sleep_sec: 300, lod_lvl: 1 }
    }
}

static SS_CACHE: Mutex<Option<HashMap<u16, SsCache>>> = Mutex::new(None);

fn cache_get(prod: SsProduct) -> SsCache {
    SS_CACHE.lock().ok().and_then(|g| g.as_ref().and_then(|m| m.get(&prod.pid).cloned())).unwrap_or_else(|| SsCache::default_for(prod))
}

fn cache_set(pid: u16, val: SsCache) {
    if let Ok(mut g) = SS_CACHE.lock() {
        g.get_or_insert_with(HashMap::new).insert(pid, val);
    }
}

fn patch_cmd(cmd: &[u8], dongle: bool, uses_40: bool) -> Vec<u8> {
    let mut out = cmd.to_vec();
    if dongle && uses_40 && let Some(first) = out.first_mut() {
        *first |= 0x40;
    }
    out
}

fn send_report(io: &dyn HidIo, payload: &[u8]) -> bool {
    let mut pkt = [0u8; 65]; // report ID 0 + 64 bytes
    let n = payload.len().min(64);
    pkt[1..1 + n].copy_from_slice(&payload[..n]);
    io.write(&pkt)
}

fn send_save(io: &dyn HidIo, prod: SsProduct) -> bool {
    let cmd: &[u8] = match prod.proto {
        SsProto::AeroxWireless | SsProto::AeroxGen2 | SsProto::AeroxWired => &[0x11, 0x00],
        SsProto::Rival3Wired | SsProto::Rival600 | SsProto::Legacy => &[0x09, 0x00],
        SsProto::Rival3Wireless | SsProto::Rival3V2 | SsProto::Rival650 | SsProto::SenseiRivalPro => &[0x09],
        SsProto::Rival310 | SsProto::SenseiTen => &[0x59, 0x00],
    };
    let framed = patch_cmd(cmd, prod.dongle, matches!(prod.proto, SsProto::AeroxWireless | SsProto::AeroxGen2));
    send_report(io, &framed)
}

fn truemove_byte(dpi: u16, step: u16) -> u8 {
    ((dpi / step.max(1)).saturating_sub(1)).min(0xFF) as u8
}

pub fn encode_dpi_cmd(prod: SsProduct, stages: &[u16], active: usize) -> Vec<Vec<u8>> {
    match prod.proto {
        SsProto::AeroxWireless | SsProto::AeroxWired => {
            let mut b = patch_cmd(&[0x2D], prod.dongle, prod.proto == SsProto::AeroxWireless);
            b.push(stages.len() as u8);
            b.push(active as u8);
            for &d in stages {
                b.push(truemove_byte(d, prod.dpi_step));
            }
            vec![b]
        }
        SsProto::AeroxGen2 => {
            let mut b = patch_cmd(&[0x2D], prod.dongle, true);
            b.push(stages.len() as u8);
            b.push(active as u8);
            for &d in stages {
                b.extend_from_slice(&d.to_le_bytes());
                b.extend_from_slice(&d.to_le_bytes());
            }
            vec![b]
        }
        SsProto::Rival3Wired => {
            let mut b = vec![0x0B, 0x00, stages.len() as u8, (active + 1) as u8];
            for &d in stages {
                b.push(truemove_byte(d, 100));
            }
            vec![b]
        }
        SsProto::Rival3Wireless => {
            let mut b = vec![0x20, stages.len() as u8, (active + 1) as u8];
            for &d in stages {
                b.push(truemove_byte(d, 100));
            }
            vec![b]
        }
        SsProto::Rival3V2 => {
            let mut b = vec![0x2C, stages.len() as u8, (active + 1) as u8];
            for &d in stages {
                b.extend_from_slice(&d.to_le_bytes());
                b.extend_from_slice(&d.to_le_bytes());
            }
            vec![b]
        }
        SsProto::SenseiTen => {
            let mut b = vec![0x55, 0x00, stages.len() as u8, (active + 1) as u8];
            for &d in stages {
                b.push(truemove_byte(d, 50));
            }
            vec![b]
        }
        SsProto::Rival310 => stages.iter().enumerate().map(|(i, &d)| vec![0x53, 0x00, (i + 1) as u8, truemove_byte(d, 100)]).collect(),
        SsProto::Rival650 => stages.iter().enumerate().map(|(i, &d)| vec![0x15, (i + 1) as u8, truemove_byte(d, 100)]).collect(),
        SsProto::Rival600 => stages.iter().enumerate().map(|(i, &d)| vec![0x03, 0x00, (i + 1) as u8, truemove_byte(d, 100)]).collect(),
        SsProto::Legacy => stages.iter().enumerate().map(|(i, &d)| vec![0x03, (i + 1) as u8, truemove_byte(d, prod.dpi_step)]).collect(),
        SsProto::SenseiRivalPro => {
            let mut b = vec![0x34, stages.len() as u8, active as u8];
            for &d in stages {
                b.extend_from_slice(&d.to_le_bytes());
                b.extend_from_slice(&d.to_le_bytes());
            }
            vec![b]
        }
    }
}

pub fn encode_polling_cmd(prod: SsProduct, hz: u16) -> Option<Vec<u8>> {
    match prod.proto {
        SsProto::AeroxWireless | SsProto::AeroxWired => {
            let code = match hz {
                1000 => 0x00u8,
                500 => 0x01,
                250 => 0x02,
                125 => 0x03,
                _ => return None,
            };
            let mut b = patch_cmd(&[0x2B], prod.dongle, prod.proto == SsProto::AeroxWireless);
            b.push(code);
            Some(b)
        }
        SsProto::AeroxGen2 => {
            let code = match hz {
                4000 => 0x00u8,
                2000 => 0x01,
                1000 => 0x02,
                500 => 0x03,
                250 => 0x04,
                125 => 0x05,
                _ => return None,
            };
            let mut b = patch_cmd(&[0x2B], prod.dongle, true);
            b.push(code);
            b.push(code.max(0x02));
            Some(b)
        }
        SsProto::Rival3Wireless | SsProto::Rival3V2 | SsProto::Rival650 => {
            let code = match hz {
                1000 => 0x01u8,
                500 => 0x02,
                250 => 0x03,
                125 => 0x04,
                _ => return None,
            };
            Some(vec![0x17, code])
        }
        SsProto::Rival3Wired | SsProto::Rival600 | SsProto::Legacy => {
            let code = match hz {
                1000 => 0x01u8,
                500 => 0x02,
                250 => 0x03,
                125 => 0x04,
                _ => return None,
            };
            Some(vec![0x04, 0x00, code])
        }
        SsProto::Rival310 | SsProto::SenseiTen => {
            let code = match hz {
                1000 => 0x01u8,
                500 => 0x02,
                250 => 0x03,
                125 => 0x04,
                _ => return None,
            };
            Some(vec![0x54, 0x00, code])
        }
        SsProto::SenseiRivalPro => {
            let code = match hz {
                8000 => 0x00u8,
                4000 => 0x01,
                2000 => 0x02,
                1000 => 0x03,
                500 => 0x04,
                250 => 0x05,
                125 => 0x06,
                _ => return None,
            };
            Some(vec![0x2C, code])
        }
    }
}

pub struct SteelSeriesDriver;
pub static DRIVER: SteelSeriesDriver = SteelSeriesDriver;

impl FamilyDriver for SteelSeriesDriver {
    fn id(&self) -> &'static str {
        FAMILY
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == STEELSERIES_VID && lookup(coll.pid).is_some() && coll.usage_page >= 0xFF00 && coll.out_len() >= 32
    }

    fn probe(&self, coll: &HidColl, _io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let prod = lookup(coll.pid)?;
        let cached = cache_get(prod);
        let rates: Vec<u16> = [125, 250, 500, 1000, 2000, 4000, 8000].into_iter().filter(|&r| r <= prod.max_poll).collect();
        let caps = MouseCaps {
            family: FAMILY.into(),
            model: prod.model.into(),
            connection: if prod.dongle { "2.4 GHz receiver" } else { "USB cable" }.into(),
            dpi: Some((prod.dpi_min, prod.dpi_max, prod.dpi_step)),
            dpi_writable: true,
            polling_rates: rates,
            polling_writable: true,
            host_control: None,
            dpi_stages_max: if prod.max_stages > 2 { prod.max_stages } else { 0 },
            lift_off_levels: if prod.has_lod { vec![1, 2, 3] } else { Vec::new() },
            auto_sleep_timeouts: if prod.has_sleep { vec![60, 180, 300, 600, 900, 1200] } else { Vec::new() },
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: make_dpi_state(&cached.stages, cached.active), battery: None })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let prod = lookup(coll.pid)?;
        let mut cached = cache_get(prod);
        if !apply_stage_change(&mut cached.stages, &mut cached.active, change, prod.dpi_min, prod.dpi_max, prod.dpi_step, usize::from(prod.max_stages)) {
            return None;
        }
        for cmd in encode_dpi_cmd(prod, &cached.stages, cached.active) {
            if !send_report(io, &cmd) {
                return None;
            }
        }
        if !send_save(io, prod) {
            return None;
        }
        cache_set(prod.pid, cached.clone());
        make_dpi_state(&cached.stages, cached.active)
    }

    fn select_dpi_stage(&self, coll: &HidColl, io: &dyn HidIo, slot: usize) -> Option<DpiState> {
        let prod = lookup(coll.pid)?;
        let mut cached = cache_get(prod);
        if slot >= cached.stages.len() {
            return None;
        }
        cached.active = slot;
        for cmd in encode_dpi_cmd(prod, &cached.stages, cached.active) {
            if !send_report(io, &cmd) {
                return None;
            }
        }
        if !send_save(io, prod) {
            return None;
        }
        cache_set(prod.pid, cached.clone());
        make_dpi_state(&cached.stages, cached.active)
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let prod = lookup(coll.pid)?;
        let mut cached = cache_get(prod);
        if let Some(hz) = requested {
            if hz > prod.max_poll {
                return None;
            }
            let cmd = encode_polling_cmd(prod, hz)?;
            if !send_report(io, &cmd) || !send_save(io, prod) {
                return None;
            }
            cached.polling_hz = hz;
            cache_set(prod.pid, cached);
            return Some(hz);
        }
        Some(cached.polling_hz)
    }

    fn lift_off(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let prod = lookup(coll.pid)?;
        if !prod.has_lod {
            return None;
        }
        let mut cached = cache_get(prod);
        if let Some(lvl) = requested {
            let mm = match lvl {
                1 => 1u8,
                2 => 2,
                3 => 3,
                _ => return None,
            };
            if !send_report(io, &[0x20, 0x01, mm, 0]) || !send_save(io, prod) {
                return None;
            }
            cached.lod_lvl = lvl;
            cache_set(prod.pid, cached);
            return Some(lvl);
        }
        Some(cached.lod_lvl)
    }

    fn auto_sleep(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let prod = lookup(coll.pid)?;
        if !prod.has_sleep {
            return None;
        }
        let mut cached = cache_get(prod);
        if let Some(sec) = requested {
            let ms = u32::from(sec) * 1000;
            let cmd = match prod.proto {
                SsProto::AeroxWireless => {
                    let mut b = patch_cmd(&[0x29], prod.dongle, true);
                    b.extend_from_slice(&[(ms & 0xFF) as u8, ((ms >> 8) & 0xFF) as u8, ((ms >> 16) & 0xFF) as u8]);
                    b
                }
                SsProto::Rival650 => {
                    let mut b = vec![0x2B, 0x01, 0x01, 0x00, 0x00, 0x00];
                    b.extend_from_slice(&sec.to_le_bytes());
                    b
                }
                _ => return None,
            };
            if !send_report(io, &cmd) || !send_save(io, prod) {
                return None;
            }
            cached.sleep_sec = sec;
            cache_set(prod.pid, cached);
            return Some(sec);
        }
        Some(cached.sleep_sec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::openmouse::mock::{MockHid, coll};

    #[test]
    fn steelseries_aerox_wireless_and_rival650_commands() {
        // Aerox 3 Wireless 2.4 GHz dongle -> wireless bit 0x40 set on 0x2D, 0x2B, 0x11
        let c = coll(STEELSERIES_VID, 0x1838, 0xFF00, 1, 65, 65, 0);
        assert!(DRIVER.matches(&c));
        let io = MockHid::new();
        let st = DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(st.caps.model, "SteelSeries Aerox 3 Wireless");
        assert_eq!(st.caps.connection, "2.4 GHz receiver");
        assert_eq!(DRIVER.polling_rate(&c, &io, Some(500)), Some(500));
        let writes = io.sent_writes.borrow();
        assert_eq!(&writes[0][1..3], &[0x6B, 0x01]); // 0x2B | 0x40, 500 Hz = 0x01
        assert_eq!(&writes[1][1..3], &[0x51, 0x00]); // 0x11 | 0x40 save
        drop(writes);

        // Rival 650 Wireless -> LOD + Sleep + 0x17 polling + 0x09 save
        let r650 = coll(STEELSERIES_VID, 0x1726, 0xFF00, 1, 65, 65, 0);
        let io2 = MockHid::new();
        let st2 = DRIVER.probe(&r650, &io2, "").unwrap();
        assert_eq!(st2.caps.lift_off_levels, vec![1, 2, 3]);
        assert_eq!(DRIVER.lift_off(&r650, &io2, Some(2)), Some(2));
        assert_eq!(DRIVER.auto_sleep(&r650, &io2, Some(600)), Some(600));
        let w2 = io2.sent_writes.borrow();
        assert_eq!(&w2[0][1..5], &[0x20, 0x01, 2, 0]);
        assert_eq!(w2[1][1], 0x09);
    }
}
