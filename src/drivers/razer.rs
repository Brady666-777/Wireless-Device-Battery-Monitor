//! Razer wireless mice, keyboards and dongles (VID 1532), 90-byte feature report protocol:
//!   [0] status  [1] transaction id  [2..3] remaining packets  [4] protocol type  [5] data size
//!   [6] command class  [7] command id  [8..87] arguments  [88] crc (xor of 2..87)  [89] reserved
//! Battery: class 07 id 80 -> args[1] = 0..255. Charging: class 07 id 84 -> args[1] = 1.
//! Reference: OpenRazer.
use std::sync::Mutex;

use crate::device::{DeviceKind, DeviceStatus, DpiState, PollContext};
use crate::hid::{self, HidColl, HidDev};
use crate::util::{clamp100, guess_kind, hex4, sleep_ms};

pub mod lift_off_diagnostic;

pub(crate) const LEGACY_DPI_RANGE: std::ops::RangeInclusive<u16> = 100..=20_000;
pub const MAX_DPI_STAGES: usize = 5;
// Viper V2 Pro uses the full table report to change the number of saved stages.
const STORED_DPI_TABLE_SIZE: u8 = 0x26;
const VARSTORE: u8 = 0x01;
static DPI_IO: std::sync::Mutex<()> = std::sync::Mutex::new(());

const VIPER_V2_PRO_CABLE: (u16, u16) = (0x1532, 0x00A5);
pub(crate) const VIPER_V2_PRO_RECEIVER: (u16, u16) = (0x1532, 0x00A6);
const VIPER_V2_PRO_DPI: DpiLimits = DpiLimits { min: 100, max: 30_000, step: 50 };
const DEFAULT_DPI: DpiLimits = DpiLimits { min: 100, max: 20_000, step: 1 };
const VIPER_V2_PRO_POLLING_RATES: [u16; 3] = [125, 500, 1000];
const VIPER_V2_PRO_LIFT_OFF_LEVELS: [u16; 3] = [1, 2, 3];
const VIPER_V2_PRO_LIFT_OFF_REPLY_MS: u64 = 27;
const VIPER_V2_PRO_AUTO_SLEEP_TIMEOUTS: [u16; 15] = [60, 120, 180, 240, 300, 360, 420, 480, 540, 600, 660, 720, 780, 840, 900];
// Viper V4 Pro, from OpenMouse (@openmouse/protocol 0.78, src/razer/v4.ts and
// src/drivers/razer/viper-v4-pro-hid.ts; independently implemented): same 90-byte report with
// transaction ID 1F. Polling rate 00/C0 [1] -> [1, code] and 00/40 [1, code], code 40/10/08/04/02/01
// = 125/500/1000/2000/4000/8000 Hz. Auto sleep 07/83 / 07/03 in seconds (1, 5, 10 or 15 min).
// DPI 100-50,000 in steps of 50. Lift-off and the low battery threshold write are not mapped there.
pub(crate) const VIPER_V4_PRO_CABLE: (u16, u16) = (0x1532, 0x00E5);
pub(crate) const VIPER_V4_PRO_RECEIVER: (u16, u16) = (0x1532, 0x00E6);
const VIPER_V4_PRO_DPI: DpiLimits = DpiLimits { min: 100, max: 50_000, step: 50 };
const VIPER_V4_PRO_POLLING: [(u16, u8); 6] = [(125, 0x40), (500, 0x10), (1000, 0x08), (2000, 0x04), (4000, 0x02), (8000, 0x01)];
const VIPER_V4_PRO_POLLING_RATES: [u16; 6] = [125, 500, 1000, 2000, 4000, 8000];
const VIPER_V4_PRO_AUTO_SLEEP_TIMEOUTS: [u16; 4] = [60, 300, 600, 900];

pub fn is_viper_v4_pro(hw: (u16, u16)) -> bool {
    hw == VIPER_V4_PRO_CABLE || hw == VIPER_V4_PRO_RECEIVER
}

const VIPER_V2_PRO_LOW_BATTERY_THRESHOLDS: [u16; 20] = [5, 10, 15, 20, 25, 30, 35, 40, 45, 50, 55, 60, 65, 70, 75, 80, 85, 90, 95, 100];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseProfile {
    pub(crate) model: Option<&'static str>,
    pub(crate) connection: Option<&'static str>,
    pub dpi: Option<DpiOptions>,
    pub polling_rates: &'static [u16],
    pub lift_off_levels: &'static [u16],
    /// Valid separate lift/landing pairs for connections with confirmed writes.
    pub lift_off_pairs: &'static [u16],
    pub(crate) lift_off_write_unconfirmed: bool,
    pub auto_sleep_timeouts: &'static [u16],
    pub low_battery_thresholds: &'static [u16],
    /// Who sets DPI and polling rate (1 = the mouse's onboard profile, 2 = this app); empty =
    /// no such choice. Filled only for non-Razer mice (drivers/mouse.rs).
    pub host_control: &'static [u16],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiftOffMode {
    Single,
    Separate,
}

impl MouseProfile {
    pub(crate) fn lift_off_modes(self) -> [bool; 2] {
        [!self.lift_off_levels.is_empty(), !self.lift_off_pairs.is_empty()]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DpiOptions {
    pub editable: bool,
    pub resizable: bool,
    pub switchable: bool,
    pub(crate) limits: DpiLimits,
    /// End of the fine adjustment range and its share of the track in percent.
    pub(crate) fine_range: Option<(u16, u8)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DpiLimits {
    pub min: u16,
    pub max: u16,
    pub step: u16,
}

impl DpiLimits {
    fn contains(self, value: u16) -> bool {
        (self.min..=self.max).contains(&value)
    }

    pub(crate) fn accepts(self, value: u16) -> bool {
        self.contains(value) && (value - self.min).is_multiple_of(self.step)
    }

    pub(crate) fn adjacent(self, value: u16, increase: bool) -> u16 {
        let offset = value.clamp(self.min, self.max) - self.min;
        let next = if increase {
            (offset / self.step * self.step).saturating_add(self.step)
        } else {
            offset.saturating_sub(1) / self.step * self.step
        };
        self.min + next.min(self.max - self.min)
    }
}

fn dpi_limits(hw: (u16, u16)) -> DpiLimits {
    match hw {
        VIPER_V2_PRO_RECEIVER | VIPER_V2_PRO_CABLE => VIPER_V2_PRO_DPI,
        VIPER_V4_PRO_RECEIVER | VIPER_V4_PRO_CABLE => VIPER_V4_PRO_DPI,
        _ => DEFAULT_DPI,
    }
}

/// Known firmware capabilities are independent of whether the current read succeeded.
/// Other DPI-capable connections retain the support demonstrated by a live stage table.
pub fn mouse_profile(status: &DeviceStatus, reported_dpi: bool) -> MouseProfile {
    let viper = status.kind == DeviceKind::Mouse && status.hw.is_some_and(supports_changing_dpi_stage_count);
    let mut profile = MouseProfile::default();
    if viper {
        profile.model = Some("Razer Viper V2 Pro");
        profile.connection = Some(if status.hw == Some(VIPER_V2_PRO_CABLE) { "USB cable" } else { "Razer receiver" });
    }
    if viper || reported_dpi || status.live_mouse_dpi().is_some() {
        profile.dpi = Some(DpiOptions {
            editable: matches!(status.hw, Some((0x1532, _))), resizable: viper,
            switchable: viper && status.hw.is_some_and(supports_switching_dpi_mode),
            limits: status.hw.map_or(DEFAULT_DPI, dpi_limits),
            fine_range: (status.hw == Some(VIPER_V2_PRO_RECEIVER)).then_some((3200, 70)),
        });
    }
    if viper && status.hw == Some(VIPER_V2_PRO_RECEIVER) {
        profile.polling_rates = &VIPER_V2_PRO_POLLING_RATES;
        profile.auto_sleep_timeouts = &VIPER_V2_PRO_AUTO_SLEEP_TIMEOUTS;
        profile.low_battery_thresholds = &VIPER_V2_PRO_LOW_BATTERY_THRESHOLDS;
        // Expose Single for manual validation of the captured Synapse sequence.
        profile.lift_off_levels = &VIPER_V2_PRO_LIFT_OFF_LEVELS;
        profile.lift_off_write_unconfirmed = true;
    }
    if status.kind == DeviceKind::Mouse && let Some(hw) = status.hw.filter(|&hw| is_viper_v4_pro(hw)) {
        profile.model = Some("Razer Viper V4 Pro");
        profile.connection = Some(if hw == VIPER_V4_PRO_CABLE { "USB cable" } else { "Razer receiver" });
        profile.polling_rates = &VIPER_V4_PRO_POLLING_RATES;
        if hw == VIPER_V4_PRO_RECEIVER {
            profile.auto_sleep_timeouts = &VIPER_V4_PRO_AUTO_SLEEP_TIMEOUTS;
        }
    }
    profile
}

pub(crate) fn viper_v2_pro_other_connection(hw: (u16, u16)) -> Option<(u16, u16)> {
    match hw {
        VIPER_V2_PRO_CABLE => Some(VIPER_V2_PRO_RECEIVER),
        VIPER_V2_PRO_RECEIVER => Some(VIPER_V2_PRO_CABLE),
        _ => None,
    }
}

pub fn supports_changing_dpi_stage_count(hw: (u16, u16)) -> bool {
    viper_v2_pro_other_connection(hw).is_some()
}

fn supports_switching_dpi_mode(hw: (u16, u16)) -> bool {
    // Both table sizes have been exercised through the bundled Viper V2 Pro receiver.
    hw == VIPER_V2_PRO_RECEIVER
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DpiMode {
    Single,
    Multiple,
}

impl DpiMode {
    pub fn from_dpi(dpi: &DpiState) -> Self {
        if dpi.stages.len() == 1 { Self::Single } else { Self::Multiple }
    }
}

pub enum DpiModeResult {
    Confirmed(DpiState),
    MissingSavedStages,
    Unconfirmed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DpiDashboardChange {
    SetValue { token: u8, value: u16 },
    Add(u16),
    Remove(u8),
    Mode(DpiMode),
}

impl DpiDashboardChange {
    pub fn allowed(self, hw: (u16, u16), dpi: &DpiState) -> bool {
        match self {
            Self::SetValue { token, value } => hw.0 == 0x1532 && dpi_limits(hw).accepts(value) && dpi.stages.iter().any(|stage| stage.0 == token),
            Self::Add(value) => supports_changing_dpi_stage_count(hw) && dpi_limits(hw).accepts(value) && dpi.stages.len() < MAX_DPI_STAGES,
            Self::Remove(token) => supports_changing_dpi_stage_count(hw) && dpi.stages.len() > 1 && dpi.stages.iter().any(|stage| stage.0 == token),
            Self::Mode(mode) => supports_switching_dpi_mode(hw) && dpi.value().is_some() && DpiMode::from_dpi(dpi) != mode,
        }
    }
}

fn keyboard_battery_tid(pid: u16) -> u8 {
    match pid {
        0x025C | 0x0271 | 0x0290 | 0x0296 | 0x02BA | 0x02C9 | 0x02D2 | 0x02D5 => 0x9F,
        0x0258 | 0x0292 | 0x0298 | 0x02B9 | 0x02CD | 0x02D4 | 0x02D7 => 0x1F,
        0x025A => 0x3F,
        _ => 0,
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Rz {
    Ok,
    Offline,
    Unsupported,
    NoReply,
}

fn command(d: &HidDev, tid: u8, cls: u8, id: u8, size: u8) -> (Rz, Vec<u8>) {
    command_args(d, tid, cls, id, size, &[])
}

/// One transaction; `args` go into the report's argument area (bytes 8..88). The response's
/// argument area is returned on success.
fn command_args(d: &HidDev, tid: u8, cls: u8, id: u8, size: u8, args: &[u8]) -> (Rz, Vec<u8>) {
    exchange_feature(d, tid, cls, id, size, args, None)
}

/// A custom first-read delay also restricts the exchange to one SetFeature.
fn exchange_feature(d: &HidDev, tid: u8, cls: u8, id: u8, size: u8, args: &[u8], write_once_wait: Option<u64>) -> (Rz, Vec<u8>) {
    exchange_feature_observed(d, tid, cls, id, size, args, write_once_wait, |_, _| {})
}

fn exchange_feature_observed(
    d: &HidDev, tid: u8, cls: u8, id: u8, size: u8, args: &[u8], write_once_wait: Option<u64>,
    mut observe: impl FnMut(&[u8; 90], bool),
) -> (Rz, Vec<u8>) {
    let mut rep = vec![0u8; 91]; // [0] = report id 0, then the 90-byte report
    {
        let r = &mut rep[1..];
        r[1] = tid;
        r[5] = size;
        r[6] = cls;
        r[7] = id;
        let n = args.len().min(80);
        r[8..8 + n].copy_from_slice(&args[..n]);
        let crc = r[2..88].iter().fold(0u8, |a, b| a ^ b);
        r[88] = crc;
    }
    let kb = keyboard_battery_tid(d.coll().pid) != 0;
    let mut send = true;
    let mut res = Rz::NoReply;
    for attempt in 0..8 {
        if send && !d.set_feature(&rep) {
            return (Rz::NoReply, vec![]);
        }
        let wait = if attempt == 0 {
            write_once_wait.unwrap_or(if kb { 5 } else { 15 })
        } else if kb {
            5
        } else {
            40
        };
        sleep_ms(wait);
        send = write_once_wait.is_none();
        res = Rz::NoReply;
        let Some(resp) = d.get_feature(0).filter(|r| r.len() >= 91) else { continue };
        let a: &[u8; 90] = resp[1..91].try_into().unwrap();
        let crc = a[2..88].iter().fold(0u8, |x, y| x ^ y);
        let matches = a[1] == tid && a[2..5] == [0, 0, 0] && a[5] == size && a[6] == cls && a[7] == id && a[88] == crc;
        observe(a, matches);
        if !matches {
            continue; // Synapse shares the mailbox
        }
        match a[0] {
            0x01 => send = false, // busy
            0x02 => return (Rz::Ok, a[8..88].to_vec()),
            0x04 => res = Rz::Offline,
            0x03 | 0x05 => return (Rz::Unsupported, vec![]),
            _ => {}
        }
    }
    (res, vec![])
}

fn clean_name(mut n: String) -> String {
    for suf in [" Dongle", " (Wired)", " (Wireless)", " Wireless Receiver", " Receiver", " HyperSpeed Dongle"] {
        if n.len() > suf.len() && n.ends_with(suf) {
            n.truncate(n.len() - suf.len());
        }
    }
    if n.is_empty() { "Razer device".into() } else { n }
}

fn kind(colls: &[HidColl], vid: u16, pid: u16, name: &str) -> DeviceKind {
    // A known keyboard id is a keyboard whatever it calls itself: the DeathStalker V2 Pro reports
    // "DSV2 Pro" and exposes a mouse collection next to the keyboard one (#795).
    if keyboard_battery_tid(pid) != 0 {
        return DeviceKind::Keyboard;
    }
    let n = name.to_lowercase();
    if n.contains("keyboard") || n.contains("blackwidow") || n.contains("huntsman") || n.contains("ornata") || n.contains("deathstalker") {
        return DeviceKind::Keyboard;
    }
    let k = hid::kind_from_collections(colls, vid, pid);
    if k != DeviceKind::Other { k } else { guess_kind(name) }
}

/// Settings value (DWORD): 0 = no DPI chips on the hover card, and mice are not asked for DPI.
pub const DPI_VALUE: &str = "MouseDpi";

pub fn dpi_shown() -> bool {
    crate::util::reg_get_dword(crate::install::TASKBAR.settings_key, DPI_VALUE) != Some(0)
}

/// A DPI write is running: the hover card and the DPI dialog share this, one write at a time.
pub static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct DpiTable {
    state: DpiState,
    args: Vec<u8>,
    limits: DpiLimits,
}

fn dpi_read_table(d: &HidDev, tid: u8) -> Option<DpiTable> {
    let (r, a) = command_args(d, tid, 0x04, 0x86, 0x02, &[0]);
    if r != Rz::Ok {
        return None;
    }
    let c = d.coll();
    parse_dpi_table(a, dpi_limits((c.vid, c.pid)))
}

fn read_stored_dpi_table(d: &HidDev, tid: u8) -> Option<DpiTable> {
    let (result, args) = command_args(d, tid, 0x04, 0x86, STORED_DPI_TABLE_SIZE, &[VARSTORE]);
    if result != Rz::Ok || args.first() != Some(&VARSTORE) {
        return None;
    }
    let c = d.coll();
    parse_dpi_table(args, dpi_limits((c.vid, c.pid)))
}

fn read_reported_dpi_table(d: &HidDev, tid: u8) -> Option<DpiTable> {
    let c = d.coll();
    if supports_changing_dpi_stage_count((c.vid, c.pid)) && let Some(table) = read_stored_dpi_table(d, tid) {
        return Some(table);
    }
    dpi_read_table(d, tid)
}

/// Args[1] is the active token, args[2] the count, then 7 bytes per stage: token, X, Y, reserved.
fn parse_dpi_table(mut a: Vec<u8>, limits: DpiLimits) -> Option<DpiTable> {
    if a.len() < 3 {
        return None;
    }
    let active_token = a[1];
    let count = a[2] as usize;
    if !(1..=MAX_DPI_STAGES).contains(&count) || a.len() < 3 + 7 * count {
        return None;
    }
    let mut stages = Vec::with_capacity(count);
    for i in 0..count {
        let b = &a[3 + 7 * i..3 + 7 * (i + 1)];
        let x = u16::from_be_bytes([b[1], b[2]]);
        let y = u16::from_be_bytes([b[3], b[4]]);
        // Existing stages may have been set with a different increment.
        if !limits.contains(x) || !limits.contains(y) {
            return None;
        }
        stages.push((b[0], x));
    }
    let active = stages.iter().position(|s| s.0 == active_token)?;
    a.truncate(3 + 7 * count);
    Some(DpiTable { state: DpiState { active, stages }, args: a, limits })
}

fn dpi_read(d: &HidDev, tid: u8) -> Option<DpiState> {
    dpi_read_table(d, tid).map(|table| table.state)
}

impl DpiTable {
    fn selecting(&mut self, token: u8) -> Option<&[u8]> {
        if !self.state.can_select_stage(token) {
            return None;
        }
        // Select a stage without rebuilding the values or reserved bytes returned by the mouse.
        self.args[0] = 1;
        self.args[1] = token;
        Some(&self.args)
    }

    fn editing(&mut self, slot: usize, value: u16) -> &[u8] {
        // Keep the active token, count, and every other stage as read from the mouse.
        let value = value.to_be_bytes();
        let offset = 3 + 7 * slot + 1;
        self.args[0] = 1;
        self.args[offset..offset + 2].copy_from_slice(&value);
        self.args[offset + 2..offset + 4].copy_from_slice(&value);
        &self.args
    }

    fn changing(&mut self, change: DpiDashboardChange) -> Option<&[u8]> {
        match change {
            DpiDashboardChange::SetValue { token, value } => {
                let slot = self.state.stages.iter().position(|stage| stage.0 == token)?;
                Some(self.editing(slot, value))
            }
            DpiDashboardChange::Add(value) => self.appending(value),
            DpiDashboardChange::Remove(token) => self.removing(token),
            DpiDashboardChange::Mode(_) => None,
        }
    }

    fn single_stage(&self) -> Option<Vec<u8>> {
        let token = self.first_sequential_token()?;
        let offset = 3 + self.state.active * 7;
        // Keep both axes and the reserved bytes. The single entry uses the table's first token.
        let mut args = vec![VARSTORE, token, 1, token];
        args.extend_from_slice(self.args.get(offset + 1..offset + 7)?);
        Some(args)
    }

    fn first_sequential_token(&self) -> Option<u8> {
        let first = self.state.stages.first()?.0;
        (first <= 1 && self.state.stages.iter().enumerate().all(|(i, stage)| stage.0 == first + i as u8)).then_some(first)
    }

    fn appending(&mut self, value: u16) -> Option<&[u8]> {
        let count = self.state.stages.len();
        if count >= MAX_DPI_STAGES || !self.limits.accepts(value) {
            return None;
        }
        // Keep the receiver's numbering convention rather than renumbering existing stages.
        let first = self.first_sequential_token()?;
        let [hi, lo] = value.to_be_bytes();
        self.args[0] = VARSTORE;
        self.args[2] = count as u8 + 1;
        self.args.extend_from_slice(&[first + count as u8, hi, lo, hi, lo, 0, 0]);
        Some(&self.args)
    }

    fn removing(&mut self, token: u8) -> Option<&[u8]> {
        let count = self.state.stages.len();
        if count <= 1 {
            return None;
        }
        let first = self.first_sequential_token()?;
        let slot = self.state.stages.iter().position(|stage| stage.0 == token)?;
        let active = (self.state.active - usize::from(slot < self.state.active)).min(count - 2);
        self.args[0] = VARSTORE;
        self.args[1] = first + active as u8;
        self.args[2] = count as u8 - 1;
        self.args.drain(3 + 7 * slot..3 + 7 * (slot + 1));
        for (i, stage) in self.args[3..].chunks_exact_mut(7).enumerate() {
            stage[0] = first + i as u8;
        }
        Some(&self.args)
    }

    fn confirms(&self, expected: &[u8]) -> bool {
        self.args.len() == expected.len()
            && self.args[..3] == expected[..3]
            && self.args[3..].chunks_exact(7).zip(expected[3..].chunks_exact(7)).all(|(got, wanted)| got[..5] == wanted[..5])
    }
}

/// Writes the whole stage table back (class 04, command 06): storage 1 saves it on the mouse.
/// The active token in it is the stage the mouse switches to, so this both picks a stage and
/// applies a changed value of the stage in use.
fn dpi_write(d: &HidDev, tid: u8, st: &DpiState) -> bool {
    if st.stages.is_empty() || st.active >= st.stages.len() {
        return false;
    }
    let mut a = vec![1u8, st.stages[st.active].0, st.stages.len() as u8];
    for (id, v) in &st.stages {
        a.push(*id);
        a.extend_from_slice(&v.to_be_bytes());
        a.extend_from_slice(&v.to_be_bytes());
        a.push(0);
        a.push(0);
    }
    let (r, _) = command_args(d, tid, 0x04, 0x06, 0x02, &a);
    r == Rz::Ok
}

/// Candidate transaction ids for a product (the battery command's list).
fn tids_for(pid: u16) -> Vec<u8> {
    let kb = keyboard_battery_tid(pid);
    if kb != 0 { vec![kb] } else { vec![0x1F, 0x3F, 0xFF, 0x08, 0x9F] }
}

// OpenRazer uses the standard 0x85 / 0x05 reports with transaction ID 0x1F
// for the stock receiver. The argument is the interval in milliseconds.
fn polling_rate_interval(hz: u16) -> Option<u8> {
    VIPER_V2_PRO_POLLING_RATES.contains(&hz).then(|| (1000 / hz) as u8)
}

fn polling_rate_from_interval(interval: u8) -> Option<u16> {
    VIPER_V2_PRO_POLLING_RATES.into_iter().find(|&hz| polling_rate_interval(hz) == Some(interval))
}

fn read_viper_polling_rate(d: &HidDev) -> Option<u16> {
    let (result, args) = command(d, 0x1F, 0x00, 0x85, 0x01);
    if result != Rz::Ok {
        return None;
    }
    polling_rate_from_interval(*args.first()?)
}

fn open_stock_viper(read: impl Fn(&HidDev) -> Option<u16>) -> Option<(HidDev, u16)> {
    open_mouse_setting_device(VIPER_V2_PRO_RECEIVER, read)
}

fn open_mouse_setting_device(hw: (u16, u16), read: impl Fn(&HidDev) -> Option<u16>) -> Option<(HidDev, u16)> {
    for collection in hid::enum_hid() {
        if (collection.vid, collection.pid) != hw || collection.feat_len() != 91 {
            continue;
        }
        let Some(device) = HidDev::open_feature_only(&collection) else { continue };
        if let Some(value) = read(&device) {
            return Some((device, value));
        }
    }
    None
}

/// Reads or changes the polling rate of the stock Viper V2 Pro receiver.
/// A change succeeds only when a separate read returns the requested rate.
pub fn viper_v2_pro_polling_rate(requested: Option<u16>) -> Option<u16> {
    let change = match requested {
        Some(hz) => Some((hz, polling_rate_interval(hz)?)),
        None => None,
    };
    // Share the receiver mailbox with the existing battery and DPI operations in the taskbar.
    let _io = DPI_IO.lock().ok()?;
    let (device, current) = open_stock_viper(read_viper_polling_rate)?;
    let Some((hz, interval)) = change else { return Some(current) };
    if hz == current {
        return Some(current);
    }
    let _ = command_args(&device, 0x1F, 0x00, 0x05, 0x01, &[interval]);
    for _ in 0..3 {
        sleep_ms(60);
        if read_viper_polling_rate(&device) == Some(hz) {
            return Some(hz);
        }
    }
    None
}

fn viper_v4_pro_polling_from_code(code: u8) -> Option<u16> {
    VIPER_V4_PRO_POLLING.iter().find(|&&(_, c)| c == code).map(|&(hz, _)| hz)
}

fn read_viper_v4_pro_polling_rate(d: &HidDev) -> Option<u16> {
    let (result, args) = command_args(d, 0x1F, 0x00, 0xC0, 0x02, &[0x01]);
    if result != Rz::Ok {
        return None;
    }
    viper_v4_pro_polling_from_code(*args.get(1)?)
}

/// Reads or changes the polling rate of a Viper V4 Pro (cable or receiver); a change counts only
/// when a separate read returns it.
pub fn viper_v4_pro_polling_rate(hw: (u16, u16), requested: Option<u16>) -> Option<u16> {
    if !is_viper_v4_pro(hw) {
        return None;
    }
    let code = match requested {
        Some(hz) => Some((hz, VIPER_V4_PRO_POLLING.iter().find(|&&(r, _)| r == hz)?.1)),
        None => None,
    };
    let _io = DPI_IO.lock().ok()?;
    let (device, current) = open_mouse_setting_device(hw, read_viper_v4_pro_polling_rate)?;
    let Some((hz, code)) = code.filter(|&(hz, _)| hz != current) else { return Some(current) };
    let _ = command_args(&device, 0x1F, 0x00, 0x40, 0x02, &[0x01, code]);
    for _ in 0..4 {
        sleep_ms(150); // the wireless link is reconfigured for the new rate
        if read_viper_v4_pro_polling_rate(&device) == Some(hz) {
            return Some(hz);
        }
    }
    None
}

/// Reads or sets the auto sleep timeout of a Viper V4 Pro on its receiver.
pub fn viper_v4_pro_auto_sleep(hw: (u16, u16), requested: Option<u16>) -> Option<u16> {
    if hw != VIPER_V4_PRO_RECEIVER || requested.is_some_and(|s| !VIPER_V4_PRO_AUTO_SLEEP_TIMEOUTS.contains(&s)) {
        return None;
    }
    let _io = DPI_IO.lock().ok()?;
    let (device, current) = open_mouse_setting_device(hw, read_auto_sleep_timeout)?;
    let Some(seconds) = requested.filter(|&s| s != current) else { return Some(current) };
    let _ = command_args(&device, 0x1F, 0x07, 0x03, 0x02, &seconds.to_be_bytes());
    for _ in 0..3 {
        sleep_ms(60);
        if read_auto_sleep_timeout(&device) == Some(seconds) {
            return Some(seconds);
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiftOffReading {
    ModeUnknown,
    Confirmed(u16),
    WriteUnconfirmed(LiftOffWriteFailure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiftOffWriteFailure {
    InitialRead,
    ModeCommand,
    LevelCommand,
    Readback { stored: Option<u16>, single_response: Option<u16> },
}

fn stored_lift_off_level(args: &[u8]) -> Option<u16> {
    VIPER_V2_PRO_LIFT_OFF_LEVELS.get(usize::from(*args.get(2)?)).copied()
}

fn read_stored_lift_off(d: &HidDev) -> Option<u16> {
    // The getter returns stored levels for both modes with no indication of which mode is active.
    let (result, args) = command(d, 0x1F, 0x0B, 0x85, 0x05);
    if result != Rz::Ok {
        return None;
    }
    stored_lift_off_level(&args)
}

fn next_stock_viper_lift_off_tid() -> u8 {
    use std::sync::atomic::{AtomicU32, Ordering};
    // Cycle the receiver's request IDs and reserve 0x1F for the existing getter.
    static NEXT_TID: AtomicU32 = AtomicU32::new(0);
    (NEXT_TID.fetch_add(1, Ordering::Relaxed) % 30) as u8 + 1
}

fn exchange_stock_viper_lift_off(d: &HidDev, id: u8, args: &[u8]) -> (Rz, Vec<u8>) {
    exchange_feature(d, next_stock_viper_lift_off_tid(), 0x0B, id, args.len() as u8, args, Some(VIPER_V2_PRO_LIFT_OFF_REPLY_MS))
}

fn read_stock_viper_lift_off(d: &HidDev) -> Option<u16> {
    let (result, args) = exchange_stock_viper_lift_off(d, 0x8B, &[0x00, 0x04, 0x00, 0x00]);
    (result == Rz::Ok).then(|| u16::from_be_bytes([args[2], args[3]]))
}

fn single_lift_off_level(response: u16) -> Option<u16> {
    let [mode, code] = response.to_be_bytes();
    if mode != 0x01 {
        return None;
    }
    VIPER_V2_PRO_LIFT_OFF_LEVELS.get(usize::from(code)).copied()
}

/// Reads the selected connection, or applies one explicitly chosen symmetric tracking level.
/// The stock receiver reports the selected sensor setting through 0B/8B.
pub fn change_lift_off_single(hw: (u16, u16), requested: Option<u16>) -> Option<LiftOffReading> {
    let change = match requested {
        Some(level) => Some((level, VIPER_V2_PRO_LIFT_OFF_LEVELS.iter().position(|&v| v == level)? as u8)),
        None => None,
    };
    let _io = DPI_IO.lock().ok()?;
    let stock_receiver = hw == VIPER_V2_PRO_RECEIVER;
    let read: fn(&HidDev) -> Option<u16> = if stock_receiver { read_stock_viper_lift_off } else { read_stored_lift_off };
    let Some((device, current)) = open_mouse_setting_device(hw, read) else {
        return (stock_receiver && change.is_some()).then_some(LiftOffReading::WriteUnconfirmed(LiftOffWriteFailure::InitialRead));
    };
    let Some((level, code)) = change else {
        let current = if stock_receiver { single_lift_off_level(current) } else { None };
        return Some(current.map_or(LiftOffReading::ModeUnknown, LiftOffReading::Confirmed));
    };
    let args = [0x00, 0x04, 0x01, code];
    let result = if stock_receiver {
        if exchange_stock_viper_lift_off(&device, 0x03, &args[..3]).0 != Rz::Ok {
            return Some(LiftOffReading::WriteUnconfirmed(LiftOffWriteFailure::ModeCommand));
        }
        // Synapse leaves about 26 ms between the mode acknowledgement and the level write.
        sleep_ms(26);
        exchange_stock_viper_lift_off(&device, 0x0B, &args).0
    } else {
        command_args(&device, 0x1F, 0x0B, 0x0B, 0x04, &args).0
    };
    if result != Rz::Ok {
        return stock_receiver.then_some(LiftOffReading::WriteUnconfirmed(LiftOffWriteFailure::LevelCommand));
    }
    // On the stock receiver, 0B/85 continued to report Medium across both successful
    // setter acknowledgements, while 0B/8B changed from 01 00 (Low) to 01 02 (High).
    let mut reported = None;
    let mut single_response = None;
    for _ in 0..3 {
        sleep_ms(60);
        let stored = read_stored_lift_off(&device);
        if stock_receiver {
            reported = stored.or(reported);
            if let Some(response) = read_stock_viper_lift_off(&device) {
                if single_lift_off_level(response) == Some(level) {
                    return Some(LiftOffReading::Confirmed(level));
                }
                single_response = Some(response);
            }
        } else if stored == Some(level) {
            return Some(LiftOffReading::Confirmed(level));
        }
    }
    stock_receiver.then_some(LiftOffReading::WriteUnconfirmed(LiftOffWriteFailure::Readback { stored: reported, single_response }))
}

fn read_lift_off_pair(d: &HidDev) -> Option<u16> {
    let (result, args) = command(d, 0x1F, 0x0B, 0x85, 0x05);
    if result != Rz::Ok {
        return None;
    }
    decode_lift_off_pair([*args.get(3)?, *args.get(4)?]).map(u16::from_be_bytes)
}

fn decode_lift_off_pair([lift, landing]: [u8; 2]) -> Option<[u8; 2]> {
    let lift = lift.checked_add(1)?;
    let landing = landing.checked_add(1)?;
    (lift <= 26 && landing < lift).then_some([lift, landing])
}

/// Separate thresholds share the read-only getter with the single threshold. The getter
/// reports stored values. Enabling separate mode and writing the pair require an explicit edit.
pub fn change_lift_off_pair(hw: (u16, u16), requested: Option<u16>) -> Option<u16> {
    let _io = DPI_IO.lock().ok()?;
    let (device, stored) = open_mouse_setting_device(hw, read_lift_off_pair)?;
    let Some(pair) = requested else { return Some(stored) };
    let [lift, landing] = pair.to_be_bytes();
    if !(1..lift).contains(&landing) || lift > 26 {
        return None;
    }
    let (armed, _) = command_args(&device, 0x1F, 0x0B, 0x0B, 0x04, &[0, 4, 4, 1]);
    if armed != Rz::Ok {
        return None;
    }
    let args = [0, 4, lift - 1, landing - 1, 0, 0, 0, 0, 0, 0];
    let (result, _) = command_args(&device, 0x1F, 0x0B, 0x05, 0x0A, &args);
    if result != Rz::Ok {
        return None;
    }
    read_lift_off_pair(&device).filter(|&confirmed| confirmed == pair)
}

pub(crate) fn valid_auto_sleep_timeout(seconds: u16) -> bool {
    (60..=900).contains(&seconds)
}

fn decode_auto_sleep_timeout(args: &[u8]) -> Option<u16> {
    let &[hi, lo, ..] = args else { return None };
    let seconds = u16::from_be_bytes([hi, lo]);
    valid_auto_sleep_timeout(seconds).then_some(seconds)
}

fn read_auto_sleep_timeout(d: &HidDev) -> Option<u16> {
    // freenapse #6 confirms 07/83 with transaction ID 1F on the bundled receiver.
    let (result, args) = command(d, 0x1F, 0x07, 0x83, 0x02);
    if result != Rz::Ok {
        return None;
    }
    decode_auto_sleep_timeout(&args)
}

/// Reads the stock receiver, or sets a supported timeout and confirms it with the getter.
pub fn viper_v2_pro_auto_sleep(requested: Option<u16>) -> Option<u16> {
    if requested.is_some_and(|seconds| !VIPER_V2_PRO_AUTO_SLEEP_TIMEOUTS.contains(&seconds)) {
        return None;
    }
    let _io = DPI_IO.lock().ok()?;
    let (device, current) = open_stock_viper(read_auto_sleep_timeout)?;
    let Some(seconds) = requested.filter(|&seconds| seconds != current) else { return Some(current) };
    let _ = command_args(&device, 0x1F, 0x07, 0x03, 0x02, &seconds.to_be_bytes());
    for _ in 0..3 {
        sleep_ms(60);
        if read_auto_sleep_timeout(&device) == Some(seconds) {
            return Some(seconds);
        }
    }
    None
}

pub(crate) fn valid_low_battery_threshold(percent: u16) -> bool {
    (5..=100).contains(&percent)
}

fn decode_low_battery_threshold(raw: u8) -> Option<u16> {
    let percent = (u16::from(raw) * 100 + 127) / 255;
    valid_low_battery_threshold(percent).then_some(percent)
}

fn encode_low_battery_threshold(percent: u16) -> Option<u8> {
    VIPER_V2_PRO_LOW_BATTERY_THRESHOLDS.contains(&percent).then(|| ((percent * 255 + 50) / 100) as u8)
}

fn read_low_battery_threshold(d: &HidDev, tid: u8) -> Option<u16> {
    // freenapse #6 confirms the stock receiver's one-byte getter and a 20% -> 30% change.
    let (result, args) = command(d, tid, 0x07, 0x81, 0x01);
    if result != Rz::Ok {
        return None;
    }
    decode_low_battery_threshold(*args.first()?)
}

/// Reads or changes the mouse's low power threshold, in percent.
pub fn viper_v2_pro_low_battery_threshold(requested: Option<u16>) -> Option<u16> {
    let change = match requested {
        Some(percent) => Some((percent, encode_low_battery_threshold(percent)?)),
        None => None,
    };
    let _io = DPI_IO.lock().ok()?;
    // OpenRazer uses 0xFF for both threshold commands on the Viper V2 Pro.
    // Retain the former route if the preferred getter does not report a valid threshold.
    let (device, current, tid) = [0xFF, 0x1F].into_iter().find_map(|tid| {
        open_stock_viper(|device| read_low_battery_threshold(device, tid)).map(|(device, current)| (device, current, tid))
    })?;
    let Some((percent, raw)) = change.filter(|&(percent, _)| percent != current) else { return Some(current) };
    let _ = command_args(&device, tid, 0x07, 0x01, 0x01, &[raw]);
    for _ in 0..3 {
        sleep_ms(60);
        if read_low_battery_threshold(&device, tid) == Some(percent) {
            return Some(percent);
        }
    }
    None
}

/// Finds the 91-byte feature collection of `vid:pid`, its transaction id, and its DPI table.
fn open_dpi(vid: u16, pid: u16) -> Option<(HidDev, u8, DpiTable)> {
    open_dpi_with(vid, pid, dpi_read_table)
}

fn open_dpi_with(vid: u16, pid: u16, read: fn(&HidDev, u8) -> Option<DpiTable>) -> Option<(HidDev, u8, DpiTable)> {
    for c in hid::enum_hid() {
        if c.vid != vid || c.pid != pid || c.feat_len() != 91 {
            continue;
        }
        let Some(d) = HidDev::open_feature_only(&c) else { continue };
        for t in tids_for(pid) {
            if let Some(table) = read(&d, t) {
                return Some((d, t, table));
            }
        }
    }
    None
}

/// Reads the stages without changing anything (the dialog starts from them).
pub fn read_dpi(vid: u16, pid: u16) -> Option<DpiState> {
    let _io = DPI_IO.lock().ok()?;
    open_dpi_with(vid, pid, read_reported_dpi_table).map(|(_, _, table)| table.state)
}

/// Makes `slot` the active stage and returns the state read back from the mouse.
pub fn set_dpi_stage(vid: u16, pid: u16, slot: usize) -> Option<DpiState> {
    let _io = DPI_IO.lock().ok()?;
    let (d, tid, table) = open_dpi(vid, pid)?;
    let token = table.state.stages.get(slot)?.0;
    select_dpi_stage(&d, tid, table, token)
}

/// Selects the device's stage token even if the table has been reordered since it was displayed.
pub fn set_dpi_stage_by_token(vid: u16, pid: u16, token: u8) -> Option<DpiState> {
    let _io = DPI_IO.lock().ok()?;
    let (d, tid, table) = open_dpi(vid, pid)?;
    select_dpi_stage(&d, tid, table, token)
}

fn select_dpi_stage(d: &HidDev, tid: u8, mut table: DpiTable, token: u8) -> Option<DpiState> {
    if table.state.stages[table.state.active].0 == token {
        return Some(table.state);
    }
    let args = table.selecting(token)?;
    write_and_read_dpi(d, tid, args)
}

fn write_and_read_dpi(d: &HidDev, tid: u8, args: &[u8]) -> Option<DpiState> {
    let (result, _) = command_args(d, tid, 0x04, 0x06, 0x02, args);
    if result != Rz::Ok {
        return None;
    }
    dpi_read(d, tid)
}

/// Edits the specified stage even if the device's table was reordered after it was displayed.
pub fn set_dpi_value_by_token(vid: u16, pid: u16, token: u8, value: u16) -> Option<DpiState> {
    if !dpi_limits((vid, pid)).accepts(value) {
        return None;
    }
    let _io = DPI_IO.lock().ok()?;
    let (d, tid, mut table) = open_dpi(vid, pid)?;
    let slot = table.state.stages.iter().position(|stage| stage.0 == token)?;
    if table.state.stages[slot].1 == value {
        return Some(table.state);
    }
    write_and_read_dpi(&d, tid, table.editing(slot, value))
}

/// Writes the dashboard change and returns only a matching readback from the mouse.
pub fn change_dashboard_dpi(hw: (u16, u16), expected_count: usize, change: DpiDashboardChange) -> Option<DpiState> {
    if !supports_changing_dpi_stage_count(hw) {
        if let DpiDashboardChange::SetValue { token, value } = change {
            return set_dpi_value_by_token(hw.0, hw.1, token, value)
                .filter(|dpi| dpi.stages.len() == expected_count && dpi.stages.contains(&(token, value)));
        }
        return None;
    }
    let _io = DPI_IO.lock().ok()?;
    let (d, tid, mut table) = open_dpi_with(hw.0, hw.1, read_stored_dpi_table)?;
    if table.state.stages.len() != expected_count || !change.allowed(hw, &table.state) {
        return None;
    }
    let expected = table.changing(change)?;
    write_stored_dpi_table(&d, tid, expected)
}

fn write_stored_dpi_table(d: &HidDev, tid: u8, expected: &[u8]) -> Option<DpiState> {
    let (result, _) = command_args(d, tid, 0x04, 0x06, STORED_DPI_TABLE_SIZE, expected);
    if result != Rz::Ok {
        return None;
    }
    // EEPROM commits can lag the write acknowledgement. Retry the stored read, not the write.
    for _ in 0..3 {
        sleep_ms(60);
        if let Some(readback) = read_stored_dpi_table(d, tid).filter(|readback| readback.confirms(expected)) {
            return Some(readback.state);
        }
    }
    None
}

fn read_mouse_serial(d: &HidDev, tid: u8) -> Option<String> {
    let (result, args) = command(d, tid, 0x00, 0x82, 0x16);
    if result != Rz::Ok {
        return None;
    }
    let bytes = args.get(..0x16)?.split(|&byte| byte == 0).next()?;
    let serial = std::str::from_utf8(bytes).ok()?.trim();
    (serial.len() >= 4
        && serial.bytes().any(|byte| byte.is_ascii_alphabetic())
        && serial.bytes().any(|byte| byte.is_ascii_digit())
        && serial.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
        .then(|| serial.to_ascii_uppercase())
}

fn saved_multiple_stages(args: Vec<u8>, limits: DpiLimits) -> Option<DpiTable> {
    let size = args.len();
    let table = parse_dpi_table(args, limits)?;
    (table.state.stages.len() > 1 && table.args.len() == size && table.args[0] == VARSTORE && table.first_sequential_token().is_some()).then_some(table)
}

fn switch_dpi_mode(hw: (u16, u16), count: usize, mode: DpiMode) -> Option<DpiModeResult> {
    if !supports_switching_dpi_mode(hw) {
        return None;
    }
    let _io = DPI_IO.lock().ok()?;
    let (d, tid, table) = open_dpi_with(hw.0, hw.1, read_stored_dpi_table)?;
    if table.state.stages.len() != count || !DpiDashboardChange::Mode(mode).allowed(hw, &table.state) {
        return None;
    }
    let serial = read_mouse_serial(&d, tid)?;
    let path = format!(r"{}\MouseDpiStages", crate::install::TASKBAR.settings_key);
    let expected = match mode {
        DpiMode::Single => {
            let single = table.single_stage()?;
            // Save before shrinking the table. An interrupted or unconfirmed write is recoverable.
            if !crate::util::reg_set_binary(&path, &serial, &table.args) {
                return None;
            }
            single
        }
        DpiMode::Multiple => {
            let Some(saved) = crate::util::reg_get_binary(&path, &serial) else { return Some(DpiModeResult::MissingSavedStages) };
            saved_multiple_stages(saved, table.limits)?.args
        }
    };
    let confirmed = write_stored_dpi_table(&d, tid, &expected)?;
    if mode == DpiMode::Multiple && let Some(key) = crate::install::open(crate::install::HKCU, &path, true) {
        key.delete_value(&serial);
    }
    Some(DpiModeResult::Confirmed(confirmed))
}

pub fn change_dashboard_dpi_mode(hw: (u16, u16), count: usize, mode: DpiMode) -> DpiModeResult {
    switch_dpi_mode(hw, count, mode).unwrap_or(DpiModeResult::Unconfirmed)
}

/// Changes the DPI of `slot` and writes the table back. On the stage in use the new value takes
/// effect at once (the write keeps it active); on another stage the mouse keeps its stage.
pub fn set_dpi_value(vid: u16, pid: u16, slot: usize, value: u16) -> Option<DpiState> {
    if !LEGACY_DPI_RANGE.contains(&value) {
        return None;
    }
    let _io = DPI_IO.lock().ok()?;
    let (d, tid, table) = open_dpi(vid, pid)?;
    let mut st = table.state;
    let s = st.stages.get_mut(slot)?;
    s.1 = value;
    if !dpi_write(&d, tid, &st) {
        return None;
    }
    dpi_read(&d, tid)
}

/// Last good reading of a Razer mouse, kept while its receiver stays plugged in.
struct LastGood {
    path: String,
    status: DeviceStatus,
}

static LAST_GOOD: Mutex<Vec<LastGood>> = Mutex::new(Vec::new());

fn remember_last_good(last: &mut Vec<LastGood>, path: &str, status: &DeviceStatus) {
    if status.kind != DeviceKind::Mouse || status.percent < 0 {
        return;
    }
    last.retain(|e| !e.path.eq_ignore_ascii_case(path));
    last.push(LastGood { path: path.to_string(), status: status.clone() });
}

fn forget_absent_receivers(last: &mut Vec<LastGood>, present: &[HidColl]) {
    last.retain(|e| present.iter().any(|c| c.path.eq_ignore_ascii_case(&e.path)));
}

/// A receiver timeout (status 0x04) cannot tell a sleeping mouse from a switched-off one. A mouse
/// already read on this receiver stays visible, dimmed and asleep, with its last level.
fn asleep_reading(last: &[LastGood], path: &str) -> Option<DeviceStatus> {
    let entry = last.iter().find(|e| e.path.eq_ignore_ascii_case(path))?;
    Some(DeviceStatus { asleep: true, charging: false, full: false, dpi: None, ..entry.status.clone() })
}

pub fn poll(ctx: &mut PollContext) {
    let Ok(_io) = DPI_IO.lock() else { return };
    let mut last_good = LAST_GOOD.lock().unwrap_or_else(|e| e.into_inner());
    forget_absent_receivers(&mut last_good, &ctx.colls);
    let first = ctx.out.len();
    for (vid, pid) in ctx.products(0x1532) {
        for c in ctx.find(vid, pid, |c| c.feat_len() == 91) {
            let Some(d) = HidDev::open_feature_only(&c) else { continue };
            let kb_tid = keyboard_battery_tid(pid);
            let tids: Vec<u8> = if kb_tid != 0 { vec![kb_tid] } else { vec![0x1F, 0x3F, 0xFF, 0x08, 0x9F] };
            let (mut res, mut tid, mut args, mut saw_offline) = (Rz::NoReply, 0u8, vec![], false);
            for t in tids {
                let (r, a) = command(&d, t, 0x07, 0x80, 0x02);
                if r == Rz::Ok {
                    (res, tid, args) = (r, t, a);
                    break;
                }
                saw_offline |= r == Rz::Offline;
            }
            if res != Rz::Ok && saw_offline {
                res = Rz::Offline;
            }
            if res != Rz::Ok && res != Rz::Offline {
                continue;
            }
            let name = clean_name(hid::product_string(&c));
            let mut s = DeviceStatus {
                key: format!("razer:{}", hex4(pid)),
                kind: kind(&ctx.colls, vid, pid, &name),
                name,
                via: "Razer receiver".into(),
                grace_sec: 120,
                hw: Some((vid, pid)),
                ..Default::default()
            };
            if res == Rz::Offline {
                match asleep_reading(&last_good, &c.path).filter(|_| s.kind == DeviceKind::Mouse) {
                    Some(sleeping) => s = sleeping,
                    None => s.connected = false,
                }
            } else {
                s.percent = clamp100((args[1] as i32 * 100 + 127) / 255);
                let (r, ch) = command(&d, tid, 0x07, 0x84, 0x02);
                if r == Rz::Ok {
                    s.charging = ch[1] == 1;
                }
                // Mice keep their DPI stages on board; keyboards and headsets do not answer.
                if dpi_shown() {
                    s.dpi = read_reported_dpi_table(&d, tid).map(|table| table.state);
                }
                s.stamp_measurement();
                remember_last_good(&mut last_good, &c.path, &s);
            }
            // Cable + receiver can report the same device; keep a live reading over an offline one.
            if let Some(e) = ctx.out[first..].iter_mut().find(|o| o.name == s.name) {
                merge_connection(e, s);
                ctx.claim(vid, pid);
            } else {
                ctx.add(s, vid, pid);
            }
            break;
        }
    }
}

fn merge_connection(kept: &mut DeviceStatus, other: DeviceStatus) {
    if other.connected && (!kept.connected || kept.asleep && !other.asleep) {
        kept.connected = true;
        kept.percent = other.percent;
        kept.asleep = other.asleep;
        kept.measured_at = other.measured_at;
        if kept.hw.and_then(viper_v2_pro_other_connection).is_some_and(|hw| other.hw == Some(hw)) {
            // Keep the existing logical key, but route mouse settings to the link that answered.
            kept.hw = other.hw;
            kept.dpi = other.dpi;
        }
    }
    kept.charging |= other.charging;
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_DPI, VIPER_V2_PRO_DPI, VIPER_V2_PRO_LOW_BATTERY_THRESHOLDS, decode_auto_sleep_timeout, decode_low_battery_threshold,
        encode_low_battery_threshold, kind, merge_connection, mouse_profile, parse_dpi_table, polling_rate_from_interval, polling_rate_interval,
        stored_lift_off_level,
    };
    use crate::device::DeviceKind;
    use crate::hid::HidColl;

    #[test]
    fn viper_v4_pro_offers_what_openmouse_maps() {
        use super::{DpiLimits, VIPER_V2_PRO_RECEIVER, VIPER_V4_PRO_CABLE, VIPER_V4_PRO_RECEIVER, dpi_limits, viper_v4_pro_auto_sleep, viper_v4_pro_polling_from_code, viper_v4_pro_polling_rate};
        use crate::device::DeviceStatus;
        let status = |hw| DeviceStatus { kind: DeviceKind::Mouse, hw: Some(hw), ..Default::default() };
        let rx = mouse_profile(&status(VIPER_V4_PRO_RECEIVER), true);
        assert_eq!((rx.model, rx.connection), (Some("Razer Viper V4 Pro"), Some("Razer receiver")));
        assert_eq!(rx.polling_rates, [125, 500, 1000, 2000, 4000, 8000]);
        assert_eq!(rx.auto_sleep_timeouts, [60, 300, 600, 900]);
        let dpi = rx.dpi.unwrap();
        assert_eq!(dpi.limits, DpiLimits { min: 100, max: 50_000, step: 50 });
        assert!(dpi.editable && !dpi.resizable && !dpi.switchable);
        // Not mapped for the V4 Pro: no lift-off, no low battery threshold.
        assert!(rx.lift_off_levels.is_empty() && rx.lift_off_pairs.is_empty() && rx.low_battery_thresholds.is_empty());
        let cable = mouse_profile(&status(VIPER_V4_PRO_CABLE), true);
        assert_eq!(cable.connection, Some("USB cable"));
        assert_eq!(cable.polling_rates.len(), 6);
        assert!(cable.auto_sleep_timeouts.is_empty()); // sleep belongs to the wireless link
        // Codes as OpenMouse lists them; unknown codes are not guessed.
        assert_eq!([0x40, 0x10, 0x08, 0x04, 0x02, 0x01].map(viper_v4_pro_polling_from_code), [125, 500, 1000, 2000, 4000, 8000].map(Some));
        assert_eq!(viper_v4_pro_polling_from_code(0x20), None);
        assert!(dpi_limits(VIPER_V4_PRO_RECEIVER).accepts(26_000) && !dpi_limits(VIPER_V4_PRO_RECEIVER).accepts(2366));
        // Wrong device or value: refused before any device is opened.
        assert_eq!(viper_v4_pro_polling_rate(VIPER_V2_PRO_RECEIVER, None), None);
        assert_eq!(viper_v4_pro_polling_rate(VIPER_V4_PRO_RECEIVER, Some(250)), None);
        assert_eq!(viper_v4_pro_auto_sleep(VIPER_V4_PRO_CABLE, None), None);
        assert_eq!(viper_v4_pro_auto_sleep(VIPER_V4_PRO_RECEIVER, Some(120)), None);
    }

    #[test]
    fn viper_v2_pro_profile_is_unchanged_by_the_v4() {
        use super::{VIPER_V2_PRO_AUTO_SLEEP_TIMEOUTS, VIPER_V2_PRO_LIFT_OFF_LEVELS, VIPER_V2_PRO_POLLING_RATES, VIPER_V2_PRO_RECEIVER};
        use crate::device::DeviceStatus;
        let v2 = mouse_profile(&DeviceStatus { kind: DeviceKind::Mouse, hw: Some(VIPER_V2_PRO_RECEIVER), ..Default::default() }, false);
        assert_eq!(v2.model, Some("Razer Viper V2 Pro"));
        assert_eq!(v2.polling_rates, VIPER_V2_PRO_POLLING_RATES);
        assert_eq!(v2.auto_sleep_timeouts, VIPER_V2_PRO_AUTO_SLEEP_TIMEOUTS);
        assert_eq!(v2.low_battery_thresholds, VIPER_V2_PRO_LOW_BATTERY_THRESHOLDS);
        assert_eq!(v2.lift_off_levels, VIPER_V2_PRO_LIFT_OFF_LEVELS);
        assert_eq!(v2.dpi.unwrap().limits, VIPER_V2_PRO_DPI);
    }

    #[test]
    fn single_stage_preserves_the_active_axes_and_saved_stages_restore_exactly() {
        use super::{DpiMode, VIPER_V2_PRO_CABLE, VIPER_V2_PRO_RECEIVER, saved_multiple_stages};
        let saved = vec![1, 2, 2, 1, 3, 32, 3, 32, 0, 0, 2, 0x75, 0x30, 2, 88, 7, 9];
        let table = saved_multiple_stages(saved.clone(), VIPER_V2_PRO_DPI).unwrap();
        let single = table.single_stage().unwrap();
        assert_eq!(single, [1, 1, 1, 1, 0x75, 0x30, 2, 88, 7, 9]);
        let readback = parse_dpi_table(single.clone(), VIPER_V2_PRO_DPI).unwrap();
        assert!(readback.confirms(&single));
        assert!(!readback.confirms(&table.args));
        assert_eq!(DpiMode::from_dpi(&readback.state), DpiMode::Single);
        assert_eq!(readback.state.value(), table.state.value());
        assert_eq!(saved_multiple_stages(saved.clone(), VIPER_V2_PRO_DPI).unwrap().state.active, 1);
        assert!(saved_multiple_stages(saved, DEFAULT_DPI).is_none());
        assert!(saved_multiple_stages(single, VIPER_V2_PRO_DPI).is_none());
        assert!(super::DpiDashboardChange::Mode(DpiMode::Multiple).allowed(VIPER_V2_PRO_RECEIVER, &readback.state));
        assert!(!super::DpiDashboardChange::Mode(DpiMode::Multiple).allowed(VIPER_V2_PRO_CABLE, &readback.state));
    }

    #[test]
    fn polling_rate_is_limited_to_the_stock_viper_v2_pro_receiver() {
        let mut status = crate::device::DeviceStatus { kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00A6)), ..Default::default() };
        assert_eq!(mouse_profile(&status, false).polling_rates, [125, 500, 1000]);
        for hw in [None, Some((0x1532, 0x00A5)), Some((0x1532, 0x00B3)), Some((0x2E3C, 0x00A6))] {
            status.hw = hw;
            assert!(mouse_profile(&status, false).polling_rates.is_empty());
        }
        for (rate, interval) in [(125, 8), (500, 2), (1000, 1)] {
            assert_eq!(polling_rate_interval(rate), Some(interval));
            assert_eq!(polling_rate_from_interval(interval), Some(rate));
        }
        for interval in [0, 3, 4, 16] {
            assert_eq!(polling_rate_from_interval(interval), None);
        }
        for rate in [0, 250, 2000, 8000] {
            assert_eq!(polling_rate_interval(rate), None);
        }
    }

    #[test]
    fn lift_off_getter_decodes_the_stored_level_without_assuming_the_mode() {
        assert_eq!(stored_lift_off_level(&[0, 0, 0, 15, 10]), Some(1));
        assert_eq!(stored_lift_off_level(&[0, 0, 1, 15, 10]), Some(2));
        assert_eq!(stored_lift_off_level(&[0, 0, 2, 15, 10]), Some(3));
        assert_eq!(stored_lift_off_level(&[0, 0, 3, 15, 10]), None);
        assert_eq!(stored_lift_off_level(&[0, 0]), None);
    }

    #[test]
    fn stock_viper_lift_off_readback_requires_single_mode_and_a_known_level() {
        assert_eq!(super::single_lift_off_level(0x0100), Some(1));
        assert_eq!(super::single_lift_off_level(0x0101), Some(2));
        assert_eq!(super::single_lift_off_level(0x0102), Some(3));
        for reply in [0x0000, 0x0103, 0x0200, 0x0402] {
            assert_eq!(super::single_lift_off_level(reply), None);
        }
    }

    #[test]
    fn auto_sleep_seconds_use_big_endian_and_are_bounded_by_the_supported_range() {
        assert_eq!(decode_auto_sleep_timeout(&[0x01, 0x2C, 0]), Some(300));
        assert_eq!(decode_auto_sleep_timeout(&[0x02, 0x58]), Some(600));
        assert_eq!(decode_auto_sleep_timeout(&[0, 60]), Some(60));
        assert_eq!(decode_auto_sleep_timeout(&[0x03, 0x84]), Some(900));
        assert_eq!(decode_auto_sleep_timeout(&[0, 59]), None);
        assert_eq!(decode_auto_sleep_timeout(&[0x03, 0x85]), None);
        assert_eq!(decode_auto_sleep_timeout(&[0x01]), None);
    }

    #[test]
    fn low_battery_threshold_rounds_the_byte_scale_and_validates_choices() {
        assert_eq!(encode_low_battery_threshold(20), Some(0x33));
        assert_eq!(encode_low_battery_threshold(30), Some(0x4D));
        assert_eq!(decode_low_battery_threshold(0x4D), Some(30));
        assert_eq!(decode_low_battery_threshold(0x3B), Some(23));
        assert_eq!(decode_low_battery_threshold(0), None);
        for value in [0, 4, 23, 101] {
            assert_eq!(encode_low_battery_threshold(value), None);
        }
        for threshold in VIPER_V2_PRO_LOW_BATTERY_THRESHOLDS {
            let raw = encode_low_battery_threshold(threshold).unwrap();
            assert_eq!(decode_low_battery_threshold(raw), Some(threshold));
        }
    }

    #[test]
    fn viper_merge_keeps_the_logical_key_and_uses_the_link_that_answered() {
        let mut cable = crate::device::DeviceStatus {
            key: "razer:00a5".into(), kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00A5)), connected: false, ..Default::default()
        };
        let dongle = crate::device::DeviceStatus {
            key: "razer:00a6".into(), kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00A6)), percent: 64,
            dpi: Some(crate::device::DpiState { active: 0, stages: vec![(1, 800)] }), ..Default::default()
        };
        merge_connection(&mut cable, dongle.clone());
        assert_eq!(cable.key, "razer:00a5");
        assert_eq!(cable.hw, dongle.hw);
        assert_eq!(cable.dpi, dongle.dpi);
        assert_eq!(mouse_profile(&cable, false).lift_off_levels, [1, 2, 3]);
        assert!(mouse_profile(&cable, false).auto_sleep_timeouts.contains(&300));
    }

    #[test]
    fn selecting_dpi_preserves_all_stage_values_and_uses_the_token() {
        // The X and Y values differ, and the token is not the stage's slot number.
        let stage_bytes = [10, 0x03, 0x20, 0x03, 0x84, 0, 0, 7, 0x01, 0xF4, 0x02, 0x58, 0, 0];
        let mut reply = vec![0, 10, 2];
        reply.extend_from_slice(&stage_bytes);
        reply.resize(80, 0);
        let mut table = parse_dpi_table(reply, DEFAULT_DPI).unwrap();
        assert!(table.selecting(1).is_none());
        assert!(table.selecting(10).is_none());
        let args = table.selecting(7).unwrap();
        assert_eq!(&args[..3], &[1, 7, 2]);
        assert_eq!(&args[3..], &stage_bytes);
    }

    #[test]
    fn editing_dpi_keeps_the_stage_count_active_token_and_other_values() {
        let mut table = parse_dpi_table(vec![0, 10, 2, 10, 0x03, 0x20, 0x03, 0x84, 0, 0, 7, 0x01, 0xF4, 0x02, 0x58, 0, 0], DEFAULT_DPI).unwrap();
        let args = table.editing(1, 1200).to_vec();
        assert_eq!(args, [1, 10, 2, 10, 0x03, 0x20, 0x03, 0x84, 0, 0, 7, 0x04, 0xB0, 0x04, 0xB0, 0, 0]);
        assert_eq!(table.state.stages, [(10, 800), (7, 500)]);
        let returned = parse_dpi_table(args, DEFAULT_DPI).unwrap().state;
        assert_eq!(returned.active, 0);
        assert_eq!(returned.stages, [(10, 800), (7, 1200)]);
    }

    #[test]
    fn add_dpi_stage_requires_a_matching_stored_table_readback() {
        let before = vec![1, 2, 2, 1, 0x03, 0x20, 0x03, 0x84, 0, 0, 2, 0x01, 0xF4, 0x02, 0x58, 0, 0];
        let mut table = parse_dpi_table(before.clone(), VIPER_V2_PRO_DPI).unwrap();
        assert!(table.appending(0).is_none());
        assert!(table.appending(1201).is_none());
        let expected = table.appending(30_000).unwrap().to_vec();
        assert_eq!(&expected[..3], &[1, 2, 3]);
        assert_eq!(&expected[3..before.len()], &before[3..]);
        assert_eq!(&expected[before.len()..], &[3, 0x75, 0x30, 0x75, 0x30, 0, 0]);
        assert!(parse_dpi_table(expected.clone(), VIPER_V2_PRO_DPI).unwrap().confirms(&expected));
        assert!(!parse_dpi_table(before, VIPER_V2_PRO_DPI).unwrap().confirms(&expected));
        for offset in [0, 1, 4, 21] {
            let mut different = expected.clone();
            different[offset] ^= 1;
            assert!(parse_dpi_table(different, VIPER_V2_PRO_DPI).is_none_or(|readback| !readback.confirms(&expected)));
        }
    }

    #[test]
    fn appending_dpi_stages_preserves_zero_based_numbering_and_stops_at_five() {
        let mut table = parse_dpi_table(vec![1, 0, 1, 0, 0x03, 0x20, 0x03, 0x20, 0, 0], VIPER_V2_PRO_DPI).unwrap();
        for count in 1..super::MAX_DPI_STAGES {
            let bytes = table.appending(800).unwrap().to_vec();
            table = parse_dpi_table(bytes, VIPER_V2_PRO_DPI).unwrap();
            assert_eq!(table.state.stages.len(), count + 1);
            assert_eq!(table.state.stages[count], (count as u8, 800));
        }
        assert!(table.appending(800).is_none());
    }

    #[test]
    fn removing_dpi_stages_preserves_values_and_selects_a_surviving_stage() {
        let before = vec![1, 2, 3, 1, 0x03, 0x20, 0x03, 0x84, 0, 0, 2, 0x01, 0xF4, 0x02, 0x58, 0, 0, 3, 0x04, 0xB0, 0x04, 0xE2, 0, 0];
        let mut table = parse_dpi_table(before.clone(), VIPER_V2_PRO_DPI).unwrap();
        assert!(table.removing(5).is_none());
        let after = table.removing(1).unwrap().to_vec();
        let result = parse_dpi_table(after.clone(), VIPER_V2_PRO_DPI).unwrap().state;
        assert_eq!(result.active, 0);
        assert_eq!(result.stages, [(1, 500), (2, 1200)]);
        assert_eq!(&after[4..10], &before[11..17]);
        assert_eq!(&after[11..17], &before[18..24]);

        let mut table = parse_dpi_table(before, VIPER_V2_PRO_DPI).unwrap();
        let after = table.removing(2).unwrap().to_vec();
        let mut result = parse_dpi_table(after, VIPER_V2_PRO_DPI).unwrap();
        assert_eq!(result.state.stages, [(1, 800), (2, 1200)]);
        assert_eq!(result.state.active, 1);
        let after = result.removing(2).unwrap().to_vec();
        let mut result = parse_dpi_table(after, VIPER_V2_PRO_DPI).unwrap();
        assert_eq!(result.state.active, 0);
        assert!(result.removing(1).is_none());
    }

    #[test]
    fn a_keyboard_id_is_a_keyboard_whatever_its_name() {
        // DeathStalker V2 Pro: receiver (0290) and cable (0292) report "DSV2 Pro" and expose a
        // mouse collection next to the keyboard one (#795); the id decides. 0296 / 0298 = TKL.
        for pid in [0x0290, 0x0292, 0x0296, 0x0298] {
            let mouse = HidColl { vid: 0x1532, pid, usage_page: 0x01, usage_id: 0x02, ..Default::default() };
            assert_eq!(kind(&[mouse], 0x1532, pid, "DSV2 Pro"), DeviceKind::Keyboard);
        }
        // An id outside the table keeps the old order: the mouse collection decides.
        let mouse = HidColl { vid: 0x1532, pid: 0x00A4, usage_page: 0x01, usage_id: 0x02, ..Default::default() };
        assert_eq!(kind(&[mouse], 0x1532, 0x00A4, "Razer Mouse Dock Pro"), DeviceKind::Mouse);
    }

    #[test]
    fn sleeping_mouse_keeps_last_reading_while_receiver_is_present() {
        use super::{asleep_reading, forget_absent_receivers, remember_last_good};
        use crate::device::{DeviceStatus, DpiState};
        let live = DeviceStatus {
            kind: DeviceKind::Mouse,
            percent: 78,
            charging: true,
            measured_at: Some(1_797_514_323),
            dpi: Some(DpiState::default()),
            ..Default::default()
        };
        let mut last = Vec::new();
        remember_last_good(&mut last, "A", &live);
        let asleep = asleep_reading(&last, "a").expect("a mouse read before sleeps");
        assert!(asleep.connected && asleep.asleep && !asleep.charging && asleep.dpi.is_none());
        assert_eq!((asleep.percent, asleep.measured_at), (78, Some(1_797_514_323)));
        assert!(asleep_reading(&last, "other").is_none());
        // The cable's live reading replaces the sleeping one, whichever was listed first.
        let mut kept = asleep.clone();
        merge_connection(&mut kept, DeviceStatus { percent: 80, ..live.clone() });
        assert!(!kept.asleep && kept.charging && kept.percent == 80);
        merge_connection(&mut kept, asleep);
        assert!(!kept.asleep && kept.percent == 80);
        forget_absent_receivers(&mut last, &[HidColl { path: "other".into(), ..Default::default() }]);
        assert!(last.is_empty());
        // Failed readings and keyboards are not kept.
        remember_last_good(&mut last, "A", &DeviceStatus { percent: -1, ..live.clone() });
        remember_last_good(&mut last, "A", &DeviceStatus { kind: DeviceKind::Keyboard, ..live });
        assert!(last.is_empty());
    }
}
