//! Clean-room Rust mouse settings drivers for protocol families documented by OpenMouse
//! (`@openmouse/protocol`, AGPL-3.0-or-later). Only wire-protocol facts (report IDs, commands,
//! byte layouts, VID/PID catalogs) are referenced; all Rust code here is written from scratch
//! under BatteryHub's GPL-3.0-or-later license.
//!
//! Architecture:
//! - Each protocol family implements [`FamilyDriver`] over [`HidIo`], so every family is tested
//!   against recorded captures or simulated device responses without needing live hardware.
//! - [`poll`] runs at the end of `device::poll_with`:
//!   1. Enriches already-polled wireless mice (skipping Logitech HID++ and Razer Viper V2 Pro)
//!      with `DeviceStatus::mouse` (`MouseCaps`) and live `DeviceStatus::dpi`.
//!   2. Discovers OpenMouse-supported mice not already reported by a battery driver (including
//!      wired mice and newly supported wireless dongles) without duplicating existing devices.
//! - Interactive writes from the Mouse tab (`drivers::mouse`) dispatch here by session key.
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use crate::device::{DeviceKind, DeviceStatus, DpiState, MouseCaps, PollContext};
use crate::drivers::logitech_mouse::StageChange;
use crate::hid::{self, HidColl, HidDev};
use crate::util::sleep_ms;

pub mod boutique_wireless;
pub mod bytech;
pub mod classic_wired;
pub mod compx_flash;
pub mod endgame;
pub mod glorious;
pub mod keychron_rapoo;
pub mod lamzu;
pub mod mchose;
pub mod ninjutso_incott;
pub mod oem_mice;
pub mod pulsar_atk;
pub mod rawm;
pub mod razer_mouse;
pub mod redragon_gearhub_dareu;
pub mod steelseries;
pub mod vaxee;
pub mod wlmouse;

/// Low-level HID operations abstracted for both real Win32 handles and unit tests.
pub trait HidIo {
    fn write(&self, data: &[u8]) -> bool;
    fn read(&self, timeout_ms: u32) -> Option<Vec<u8>>;
    fn read_raw(&self, timeout_ms: u32) -> Option<Vec<u8>> {
        self.read(timeout_ms)
    }
    fn flush(&self) {}
    fn set_feature(&self, data: &[u8]) -> bool;
    fn get_feature(&self, report_id: u8) -> Option<Vec<u8>>;
    fn set_feature_exact(&self, data: &[u8]) -> bool {
        self.set_feature(data)
    }
    fn get_feature_exact(&self, report_id: u8, _len: usize) -> Option<Vec<u8>> {
        self.get_feature(report_id)
    }
    fn get_input_report(&self, _report_id: u8) -> Option<Vec<u8>> {
        None
    }
    fn set_output_and_read(&self, data: &[u8], timeout_ms: u32) -> Option<Vec<u8>> {
        self.flush();
        if !self.write(data) {
            return None;
        }
        self.read(timeout_ms)
    }
    fn pause(&self, _ms: u64) {}
}

/// Sends an output report and reads up to `max_reads` input reports until `accept` returns true.
pub fn ask_matching(io: &dyn HidIo, req: &[u8], timeout_ms: u32, max_reads: usize, accept: impl Fn(&[u8]) -> bool) -> Option<Vec<u8>> {
    io.flush();
    if !io.write(req) {
        return None;
    }
    for _ in 0..max_reads.max(1) {
        let rep = io.read(timeout_ms)?;
        if accept(&rep) {
            return Some(rep);
        }
    }
    None
}

/// Sends a feature report, pauses `delay_ms`, and reads back a feature report of `report_id`.
pub fn feature_exchange(io: &dyn HidIo, req: &[u8], report_id: u8, delay_ms: u64) -> Option<Vec<u8>> {
    if !io.set_feature(req) {
        return None;
    }
    if delay_ms > 0 {
        io.pause(delay_ms);
    }
    io.get_feature(report_id)
}

/// Win32 HID implementation backed by `HidDev`.
pub struct RealHidIo<'a>(pub &'a HidDev);

impl HidIo for RealHidIo<'_> {
    fn write(&self, data: &[u8]) -> bool {
        self.0.write(data)
    }
    fn read(&self, timeout_ms: u32) -> Option<Vec<u8>> {
        self.0.read(timeout_ms)
    }
    fn read_raw(&self, timeout_ms: u32) -> Option<Vec<u8>> {
        self.0.read_raw(timeout_ms)
    }
    fn flush(&self) {
        self.0.flush();
    }
    fn set_feature(&self, data: &[u8]) -> bool {
        self.0.set_feature(data)
    }
    fn get_feature(&self, report_id: u8) -> Option<Vec<u8>> {
        self.0.get_feature(report_id)
    }
    fn set_feature_exact(&self, data: &[u8]) -> bool {
        self.0.set_feature_exact(data)
    }
    fn get_feature_exact(&self, report_id: u8, len: usize) -> Option<Vec<u8>> {
        self.0.get_feature_exact(report_id, len)
    }
    fn get_input_report(&self, report_id: u8) -> Option<Vec<u8>> {
        self.0.get_input_report(report_id)
    }
    fn set_output_and_read(&self, data: &[u8], timeout_ms: u32) -> Option<Vec<u8>> {
        self.0.set_output_and_read(data, timeout_ms)
    }
    fn pause(&self, ms: u64) {
        sleep_ms(ms);
    }
}

/// Result of probing one mouse with an OpenMouse family driver.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenMouseState {
    pub caps: MouseCaps,
    pub dpi: Option<DpiState>,
    /// Optional battery `(percent, charging)` when read by the protocol itself.
    pub battery: Option<(i32, bool)>,
}

/// Builds a 1-based `DpiState` from a slice of DPI values and a 0-based active index.
pub fn make_dpi_state(values: &[u16], active: usize) -> Option<DpiState> {
    if values.is_empty() {
        return None;
    }
    let count = values.len().min(crate::drivers::razer::MAX_DPI_STAGES);
    let stages = values[..count].iter().enumerate().map(|(i, &v)| ((i + 1) as u8, v)).collect();
    Some(DpiState { active: active.min(count - 1), stages })
}

/// Applies a `StageChange` to a mutable list of DPI values + active index, returning false if invalid.
pub fn apply_stage_change(values: &mut Vec<u16>, active: &mut usize, change: StageChange, min_dpi: u16, max_dpi: u16, step: u16, max_stages: usize) -> bool {
    let step = step.max(1);
    let valid = |v: u16| (min_dpi..=max_dpi).contains(&v) && (v - min_dpi).is_multiple_of(step);
    let max_stages = max_stages.min(mchose::A7_STAGES);
    match change {
        StageChange::Set { slot, dpi } => {
            if !valid(dpi) || slot >= values.len() {
                return false;
            }
            values[slot] = dpi;
            true
        }
        StageChange::Add(dpi) => {
            if !valid(dpi) || values.len() >= max_stages {
                return false;
            }
            values.push(dpi);
            true
        }
        StageChange::Remove(slot) => {
            if values.len() <= 1 || slot >= values.len() {
                return false;
            }
            values.remove(slot);
            if *active >= values.len() {
                *active = values.len() - 1;
            } else if slot < *active {
                *active -= 1;
            }
            true
        }
        StageChange::Select(slot) => {
            if slot >= values.len() {
                return false;
            }
            *active = slot;
            true
        }
    }
}

/// One protocol family implementation.
pub trait FamilyDriver: Sync {
    fn id(&self) -> &'static str;
    fn matches(&self, coll: &HidColl) -> bool;
    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        false
    }
    fn probe(&self, coll: &HidColl, io: &dyn HidIo, product_name: &str) -> Option<OpenMouseState>;
    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState>;
    fn select_dpi_stage(&self, _coll: &HidColl, _io: &dyn HidIo, _slot: usize) -> Option<DpiState> {
        None
    }
    fn polling_rate(&self, _coll: &HidColl, _io: &dyn HidIo, _requested: Option<u16>) -> Option<u16> {
        None
    }
    fn lift_off(&self, _coll: &HidColl, _io: &dyn HidIo, _requested: Option<u16>) -> Option<u16> {
        None
    }
    fn auto_sleep(&self, _coll: &HidColl, _io: &dyn HidIo, _requested: Option<u16>) -> Option<u16> {
        None
    }
    fn low_battery_threshold(&self, _coll: &HidColl, _io: &dyn HidIo, _requested: Option<u16>) -> Option<u16> {
        None
    }
}

static FAMILIES: &[&dyn FamilyDriver] = &[
    &endgame::OP1_DRIVER,
    &endgame::OT_DRIVER,
    &endgame::WE_DRIVER,
    &vaxee::DRIVER,
    &rawm::DRIVER,
    &wlmouse::DRIVER_4K,
    &wlmouse::COMPX_DRIVER,
    &lamzu::DRIVER,
    &pulsar_atk::XS1_DRIVER,
    &pulsar_atk::BITMOUSE_DRIVER,
    &mchose::DRIVER,
    &ninjutso_incott::NINJUTSO_DRIVER,
    &ninjutso_incott::INCOTT_DRIVER,
    &keychron_rapoo::KEYCHRON_DRIVER,
    &keychron_rapoo::RAPOO_DRIVER,
    &redragon_gearhub_dareu::HOLTEK_DRIVER,
    &redragon_gearhub_dareu::GEARHUB_DRIVER,
    &redragon_gearhub_dareu::DAREU_DRIVER,
    &classic_wired::CORSAIR_DRIVER,
    &classic_wired::MICROSOFT_DRIVER,
    &classic_wired::ZAUNKOENIG_DRIVER,
    &classic_wired::ASUS_DRIVER,
    &classic_wired::ROCCAT_DRIVER,
    &boutique_wireless::FINALMOUSE_DRIVER,
    &boutique_wireless::ORBITAL_DRIVER,
    &boutique_wireless::WALLHACK_DRIVER,
    &boutique_wireless::MODDO_DRIVER,
    &oem_mice::KMART_DRIVER,
    &oem_mice::KSNAKE_DRIVER,
    &oem_mice::REDGEAR_DRIVER,
    &oem_mice::RYUNIX_DRIVER,
    &oem_mice::LOGI_WIRED_DRIVER,
    &compx_flash::DRIVER,
    &glorious::CLASSIC_DRIVER,
    &glorious::SINOWEALTH_DRIVER,
    &steelseries::DRIVER,
    &razer_mouse::DRIVER,
    &bytech::DRIVER,
];

/// Returns all registered OpenMouse protocol families in priority order.
pub fn families() -> &'static [&'static dyn FamilyDriver] {
    FAMILIES
}

fn find_family(id: &str) -> Option<&'static dyn FamilyDriver> {
    families().iter().copied().find(|f| f.id() == id)
}

#[derive(Clone)]
struct BoundDevice {
    family: &'static str,
    coll: HidColl,
}

static IO_LOCK: Mutex<()> = Mutex::new(());
static SESSIONS: Mutex<Option<HashMap<String, BoundDevice>>> = Mutex::new(None);

fn remember_session(key: &str, family: &'static str, coll: &HidColl) {
    if let Ok(mut guard) = SESSIONS.lock() {
        guard.get_or_insert_with(HashMap::new).insert(key.to_owned(), BoundDevice { family, coll: coll.clone() });
    }
}

fn is_protected_hw(hw: (u16, u16)) -> bool {
    // Razer Viper V2 Pro (00A5/00A6) and Viper V4 Pro (00E5/00E6) stay on their native razer.rs path.
    hw.0 == 0x1532 && matches!(hw.1, 0x00A5 | 0x00A6 | 0x00E5 | 0x00E6)
}

fn open_for_family(driver: &dyn FamilyDriver, coll: &HidColl) -> Option<HidDev> {
    if driver.open_feature_only(coll) {
        HidDev::open_feature_only(coll).or_else(|| HidDev::open(coll))
    } else {
        HidDev::open(coll).or_else(|| HidDev::open_feature_only(coll))
    }
}

fn probe_hw(colls: &[HidColl], hw: (u16, u16)) -> Option<(&'static dyn FamilyDriver, HidColl, OpenMouseState)> {
    if is_protected_hw(hw) {
        return None;
    }
    let _guard = bytech::lock(hw)?;
    for &driver in families() {
        for coll in colls.iter().filter(|c| (c.vid, c.pid) == hw && driver.matches(c)) {
            let Some(dev) = open_for_family(driver, coll) else { continue };
            let name = hid::product_string(coll);
            let io = RealHidIo(&dev);
            if let Some(state) = driver.probe(coll, &io, &name) {
                return Some((driver, coll.clone(), state));
            }
        }
    }
    None
}

/// Enriches already-polled mice with OpenMouse capabilities and discovers additional supported
/// mice (including wired models and wireless receivers not handled by existing battery drivers).
pub fn poll(ctx: &mut PollContext) {
    // Not tested on hardware and they send commands to any mouse with a known id: opt-in only.
    if families().is_empty() || !crate::drivers::autodetect::enabled() {
        return;
    }
    let Ok(_io) = IO_LOCK.lock() else { return };
    let mut seen_hw: HashSet<(u16, u16)> = HashSet::new();

    // 1. Enrich existing connected, awake mice that do not already have MouseCaps (skips Logitech
    //    and Razer Viper V2 Pro).
    for status in &mut ctx.out {
        if let Some(hw) = status.hw {
            seen_hw.insert(hw);
            if status.kind != DeviceKind::Mouse || status.mouse.is_some() || !status.connected || status.asleep || hw.0 == 0x046D || is_protected_hw(hw) {
                continue;
            }
            if let Some((driver, coll, state)) = probe_hw(&ctx.colls, hw) {
                if state.dpi.is_some() {
                    status.dpi = state.dpi;
                }
                status.mouse = Some(state.caps);
                remember_session(&status.key, driver.id(), &coll);
            }
        }
    }

    // 2. Discover OpenMouse-supported mice whose (vid, pid) is not yet represented in ctx.out.
    let mut candidate_hws: Vec<(u16, u16)> = Vec::new();
    for coll in &ctx.colls {
        let hw = (coll.vid, coll.pid);
        if seen_hw.contains(&hw) || is_protected_hw(hw) || candidate_hws.contains(&hw) {
            continue;
        }
        if families().iter().any(|f| f.matches(coll)) {
            candidate_hws.push(hw);
        }
    }

    for hw in candidate_hws {
        if let Some((driver, coll, state)) = probe_hw(&ctx.colls, hw) {
            let key = format!("om:{}:{:04x}:{:04x}", driver.id(), hw.0, hw.1);
            let (percent, charging, level_text) = match state.battery {
                Some((pct, chg)) => (pct, chg, String::new()),
                None => (-1, false, "USB".into()),
            };
            let name = if state.caps.model.is_empty() { format!("Mouse {:04X}:{:04X}", hw.0, hw.1) } else { state.caps.model.clone() };
            let via = if state.caps.connection.is_empty() { "USB cable".into() } else { state.caps.connection.clone() };
            remember_session(&key, driver.id(), &coll);
            ctx.push(DeviceStatus {
                key,
                name,
                via,
                kind: DeviceKind::Mouse,
                percent,
                charging,
                level_text,
                connected: true,
                vid: hw.0,
                hw: Some(hw),
                dpi: state.dpi,
                mouse: Some(state.caps),
                ..Default::default()
            });
        }
    }
}

fn with_bound<T>(key: &str, hw: (u16, u16), f: impl Fn(&dyn FamilyDriver, &HidColl, &dyn HidIo) -> Option<T>) -> Option<T> {
    if is_protected_hw(hw) {
        return None;
    }
    let _io = IO_LOCK.lock().ok()?;
    let _guard = bytech::lock(hw)?;
    let bound = SESSIONS.lock().ok()?.as_ref().and_then(|m| m.get(key).cloned());
    if let Some(b) = bound
        && (b.coll.vid, b.coll.pid) == hw
        && let Some(driver) = find_family(b.family)
        && let Some(dev) = open_for_family(driver, &b.coll)
    {
        return f(driver, &b.coll, &RealHidIo(&dev));
    }
    // Fallback: locate matching collection by (vid, pid) in current HID enumeration.
    let colls = hid::enum_hid();
    for &driver in families() {
        for coll in colls.iter().filter(|c| (c.vid, c.pid) == hw && driver.matches(c)) {
            let Some(dev) = open_for_family(driver, coll) else { continue };
            if let Some(val) = f(driver, coll, &RealHidIo(&dev)) {
                remember_session(key, driver.id(), coll);
                return Some(val);
            }
        }
    }
    None
}

pub fn change_dpi(key: &str, hw: (u16, u16), change: StageChange) -> Option<DpiState> {
    with_bound(key, hw, |d, c, io| d.change_dpi(c, io, change))
}

pub fn select_dpi_stage(key: &str, hw: (u16, u16), slot: usize) -> Option<DpiState> {
    with_bound(key, hw, |d, c, io| d.select_dpi_stage(c, io, slot))
}

pub fn polling_rate(key: &str, hw: (u16, u16), requested: Option<u16>) -> Option<u16> {
    with_bound(key, hw, |d, c, io| d.polling_rate(c, io, requested))
}

pub fn lift_off(key: &str, hw: (u16, u16), requested: Option<u16>) -> Option<u16> {
    with_bound(key, hw, |d, c, io| d.lift_off(c, io, requested))
}

pub fn auto_sleep(key: &str, hw: (u16, u16), requested: Option<u16>) -> Option<u16> {
    with_bound(key, hw, |d, c, io| d.auto_sleep(c, io, requested))
}

pub fn low_battery_threshold(key: &str, hw: (u16, u16), requested: Option<u16>) -> Option<u16> {
    with_bound(key, hw, |d, c, io| d.low_battery_threshold(c, io, requested))
}

/// Reusable mock HID transport for unit tests (supports both simulated responders and recorded captures).
#[cfg(test)]
pub mod mock {
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use super::*;

    type Handler = Box<dyn FnMut(&[u8], &mut VecDeque<Vec<u8>>)>;

    pub struct MockHid {
        pub sent_writes: RefCell<Vec<Vec<u8>>>,
        pub sent_features: RefCell<Vec<Vec<u8>>>,
        pub in_queue: RefCell<VecDeque<Vec<u8>>>,
        pub feat_queue: RefCell<VecDeque<Vec<u8>>>,
        write_handler: RefCell<Option<Handler>>,
        feature_handler: RefCell<Option<Handler>>,
    }

    impl MockHid {
        pub fn new() -> Self {
            Self {
                sent_writes: RefCell::new(Vec::new()),
                sent_features: RefCell::new(Vec::new()),
                in_queue: RefCell::new(VecDeque::new()),
                feat_queue: RefCell::new(VecDeque::new()),
                write_handler: RefCell::new(None),
                feature_handler: RefCell::new(None),
            }
        }

        pub fn on_write(self, f: impl FnMut(&[u8], &mut VecDeque<Vec<u8>>) + 'static) -> Self {
            *self.write_handler.borrow_mut() = Some(Box::new(f));
            self
        }

        pub fn on_feature(self, f: impl FnMut(&[u8], &mut VecDeque<Vec<u8>>) + 'static) -> Self {
            *self.feature_handler.borrow_mut() = Some(Box::new(f));
            self
        }

        pub fn push_in(&self, data: Vec<u8>) {
            self.in_queue.borrow_mut().push_back(data);
        }

        pub fn push_feat(&self, data: Vec<u8>) {
            self.feat_queue.borrow_mut().push_back(data);
        }
    }

    impl HidIo for MockHid {
        fn write(&self, data: &[u8]) -> bool {
            self.sent_writes.borrow_mut().push(data.to_vec());
            if let Some(h) = self.write_handler.borrow_mut().as_mut() {
                h(data, &mut self.in_queue.borrow_mut());
            }
            true
        }
        fn read(&self, _timeout_ms: u32) -> Option<Vec<u8>> {
            self.in_queue.borrow_mut().pop_front()
        }
        fn set_feature(&self, data: &[u8]) -> bool {
            self.sent_features.borrow_mut().push(data.to_vec());
            if let Some(h) = self.feature_handler.borrow_mut().as_mut() {
                h(data, &mut self.feat_queue.borrow_mut());
            }
            true
        }
        fn get_feature(&self, _report_id: u8) -> Option<Vec<u8>> {
            self.feat_queue.borrow_mut().pop_front()
        }
        fn get_input_report(&self, _report_id: u8) -> Option<Vec<u8>> {
            self.in_queue.borrow_mut().pop_front()
        }
    }

    pub fn coll(vid: u16, pid: u16, usage_page: u16, usage_id: u16, in_len: u16, out_len: u16, feat_len: u16) -> HidColl {
        HidColl { path: format!("\\\\?\\hid#vid_{vid:04x}&pid_{pid:04x}"), vid, pid, iface: 0, usage_page, usage_id, input_len: in_len, output_len: out_len, feature_len: feat_len, ..Default::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::mouse::{decode_caps, encode_caps, mouse_profile};

    #[test]
    fn extended_caps_round_trip_and_profile_mapping() {
        let caps = MouseCaps {
            family: "vaxee".into(),
            model: "VAXEE XE Wireless".into(),
            connection: "2.4 GHz receiver".into(),
            dpi: Some((400, 3200, 400)),
            dpi_writable: true,
            polling_rates: vec![125, 500, 1000, 2000, 4000],
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 4,
            lift_off_levels: vec![1, 2, 3],
            auto_sleep_timeouts: vec![60, 120, 300],
            low_battery_thresholds: vec![10, 20, 30],
        };
        let encoded = encode_caps(&caps);
        assert_eq!(decode_caps(&encoded), Some(caps.clone()));

        let status = DeviceStatus {
            key: "om:vaxee:3057:1003".into(),
            kind: DeviceKind::Mouse,
            hw: Some((0x3057, 0x1003)),
            mouse: Some(caps),
            ..Default::default()
        };
        let p = mouse_profile(&status, false);
        assert_eq!(p.lift_off_levels, [1, 2, 3]);
        assert_eq!(p.auto_sleep_timeouts, [60, 120, 300]);
        assert_eq!(p.low_battery_thresholds, [10, 20, 30]);
    }

    #[test]
    fn viper_v2_pro_is_always_protected() {
        assert!(is_protected_hw((0x1532, 0x00A5)));
        assert!(is_protected_hw((0x1532, 0x00A6)));
        assert!(!is_protected_hw((0x1532, 0x00B7)));
    }

    #[test]
    fn all_registered_families_have_unique_ids_and_respect_viper_v2_pro() {
        let mut ids = HashSet::new();
        for &f in families() {
            assert!(ids.insert(f.id()), "duplicate family id {}", f.id());
            assert!(!f.matches(&mock::coll(0x1532, 0x00A5, 1, 2, 0, 0, 91)), "{} matched Viper V2 Pro cable", f.id());
            assert!(!f.matches(&mock::coll(0x1532, 0x00A6, 1, 2, 0, 0, 91)), "{} matched Viper V2 Pro receiver", f.id());
        }
        assert!(families().len() >= 35);
    }

    #[test]
    fn per_connection_settings_hide_unsupported_controls() {
        // Wired Zaunkoenig M3K (no LOD, no sleep, no low-battery)
        let zk = MouseCaps {
            family: "zaunkoenig".into(),
            model: "Zaunkoenig M3K".into(),
            connection: "USB cable".into(),
            dpi: Some((50, 25_600, 50)),
            dpi_writable: true,
            polling_rates: vec![1000, 2000, 4000, 8000],
            polling_writable: true,
            ..Default::default()
        };
        let s_zk = DeviceStatus { key: "om:zk".into(), kind: DeviceKind::Mouse, hw: Some((0x0483, 0xA462)), mouse: Some(zk), ..Default::default() };
        let p_zk = mouse_profile(&s_zk, false);
        assert_eq!(p_zk.polling_rates, [1000, 2000, 4000, 8000]);
        assert!(p_zk.lift_off_levels.is_empty());
        assert!(p_zk.auto_sleep_timeouts.is_empty());
        assert!(p_zk.low_battery_thresholds.is_empty());
        assert!(p_zk.host_control.is_empty());

        // Wireless DeathAdder V3 Pro (non-Viper-V2-Pro Razer -> routed through openmouse caps)
        let da = MouseCaps {
            family: "razer-openmouse".into(),
            model: "Razer DeathAdder V3 Pro".into(),
            connection: "Razer receiver".into(),
            dpi: Some((100, 30_000, 50)),
            dpi_writable: true,
            polling_rates: vec![125, 500, 1000],
            polling_writable: true,
            lift_off_levels: vec![1, 2, 3],
            auto_sleep_timeouts: vec![60, 120, 300, 600, 900],
            low_battery_thresholds: vec![5, 10, 20, 30],
            ..Default::default()
        };
        let s_da = DeviceStatus { key: "razer:00b7".into(), kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00B7)), mouse: Some(da), ..Default::default() };
        assert!(crate::drivers::mouse::handled_here(&s_da));
        let p_da = mouse_profile(&s_da, false);
        assert_eq!(p_da.model, Some("Razer DeathAdder V3 Pro"));
        assert_eq!(p_da.lift_off_levels, [1, 2, 3]);
        assert_eq!(p_da.auto_sleep_timeouts, [60, 120, 300, 600, 900]);
        assert_eq!(p_da.low_battery_thresholds, [5, 10, 20, 30]);
    }
}
