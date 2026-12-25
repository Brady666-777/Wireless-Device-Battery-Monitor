//! Device model and the driver chain (port of devices.h / devices.cpp / drivers.h).
use std::collections::{BTreeMap, BTreeSet};

use crate::drivers;
use crate::hid::{self, HidColl};
use crate::i18n::n_;

/// The keys of the add-ons' readings start with this, also in the settings that go by device.
pub const READING_PREFIX: &str = "sys:";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DeviceKind {
    #[default]
    Other,
    Mouse,
    Headset,
    Keyboard,
    Gamepad,
    Phone,
    Microphone,
    /// In-ear headphones (a left and a right bud).
    Earbuds,
    /// A speaker (e.g. a portable Bluetooth box). Append new kinds: this is serialised by number.
    Speaker,
    /// What an add-on reads (docs/ADDONS.md, "Readings"): not a battery device.
    Reading,
    /// The foreground application's keyboard layout and IME mode (input_method.rs).
    InputMethod,
}

impl DeviceKind {
    /// Segoe MDL2 / Fluent icon glyph for the kind (same font the original draws with).
    pub fn glyph(self) -> char {
        match self {
            DeviceKind::Mouse => '\u{E962}',
            DeviceKind::Headset | DeviceKind::Earbuds => '\u{E7F6}',
            DeviceKind::Speaker => '\u{E7F5}',
            DeviceKind::Keyboard => '\u{E765}',
            DeviceKind::Gamepad => '\u{E7FC}',
            DeviceKind::Phone => '\u{E8EA}',
            DeviceKind::Microphone => '\u{E720}',
            DeviceKind::Other => '\u{E83F}',
            // The widget has its add-on's own.
            DeviceKind::Reading => '\u{E9D9}',
            DeviceKind::InputMethod => DeviceKind::Keyboard.glyph(),
        }
    }

    /// The kind's name in the current language.
    pub fn label(self) -> String {
        crate::i18n::tr(self.label_en())
    }

    pub fn label_en(self) -> &'static str {
        match self {
            DeviceKind::Mouse => n_("Mouse"),
            DeviceKind::Headset => n_("Headset"),
            DeviceKind::Keyboard => n_("Keyboard"),
            DeviceKind::Gamepad => n_("Controller"),
            DeviceKind::Phone => n_("Phone"),
            DeviceKind::Microphone => n_("Microphone"),
            DeviceKind::Earbuds => n_("Earbuds"),
            DeviceKind::Speaker => n_("Speaker"),
            DeviceKind::Reading => n_("Device"),
            DeviceKind::InputMethod => n_("Input method"),
            DeviceKind::Other => n_("Device"),
        }
    }
}

/// Levels of the two buds of earbuds (-1: that bud is not reported, e.g. in its case or off).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Buds {
    pub left: i32,
    pub right: i32,
    pub left_charging: bool,
    pub right_charging: bool,
    /// The charging case: level and whether it charges, when the device reports it.
    pub case: Option<(i32, bool)>,
}

impl Buds {
    /// Level and charging state of the bud with the lower level (None when neither reports).
    pub fn weaker(&self) -> Option<(i32, bool)> {
        [(self.left, self.left_charging), (self.right, self.right_charging)].into_iter().filter(|b| b.0 >= 0).min_by_key(|b| b.0)
    }

    /// Both buds' levels when both are reported ("12% 86%", left first), else None.
    pub fn both(&self) -> Option<String> {
        (self.left >= 0 && self.right >= 0).then(|| format!("{}% {}%", self.left, self.right))
    }

    /// "L 80%  R 75%" (a bud that is not reported: "L –").
    pub fn text(&self) -> String {
        let side = |name: &str, v: i32, c: bool| {
            if v < 0 { format!("{} –", crate::i18n::tr(name)) } else { format!("{} {v}%{}", crate::i18n::tr(name), if c { "⚡" } else { "" }) }
        };
        format!("{}  {}", side(n_("L"), self.left, self.left_charging), side(n_("R"), self.right, self.right_charging))
    }

    /// "L: 80%, R: 75%" for menus and tooltips (a bud that is not reported: "L: –"); None when
    /// neither bud reports.
    pub fn levels(&self) -> Option<String> {
        if self.left < 0 && self.right < 0 {
            return None;
        }
        let side = |name: &str, v: i32| if v < 0 { format!("{}: –", crate::i18n::tr(name)) } else { format!("{}: {v}%", crate::i18n::tr(name)) };
        Some(format!("{}, {}", side(n_("L"), self.left), side(n_("R"), self.right)))
    }
}

/// Identity of a receiver handled by a driver that supports multiple units of one product.
#[derive(Clone, Debug)]
pub struct HidReceiver {
    id: String,
    pub legacy_key: &'static str,
    /// Whether the enumeration found just this receiver, even if other receivers would not reply.
    pub only_receiver: bool,
}

/// The DPI chips of a mouse: Razer's on-board stages (five); for Logitech a few preset values and the
/// one in use (token 0). Razer's stages: and which one is in use. The stage's
/// token is what the mouse identifies the stage by, so a stage can be switched by writing the
/// table back with another token active.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DpiState {
    /// Index into `stages` of the stage the mouse is on.
    pub active: usize,
    /// (stage token, DPI). DPI is the X value reported by the mouse.
    pub stages: Vec<(u8, u16)>,
}

impl DpiState {
    /// DPI of the active stage.
    pub fn value(&self) -> Option<u16> {
        self.stages.get(self.active).map(|s| s.1)
    }

    pub fn can_select_stage(&self, token: u8) -> bool {
        self.stages.get(self.active).is_some_and(|stage| stage.0 != token) && self.stages.iter().any(|stage| stage.0 == token)
    }
}

/// What a mouse's driver found it can do on its current connection: the Mouse tab shows these
/// settings and no others. Filled by drivers outside Razer (whose tab still comes from its own
/// profile, `razer::mouse_profile`), read through `drivers::mouse`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MouseCaps {
    /// Protocol family that reads and writes the settings, e.g. "logitech-hidpp".
    pub family: String,
    /// Model shown in the Mouse tab.
    pub model: String,
    /// Connection label (an English UI string, translated where shown), e.g. "USB cable".
    pub connection: String,
    /// DPI values the mouse accepts, as min / max / step; None = no DPI control.
    pub dpi: Option<(u16, u16, u16)>,
    /// The DPI can be changed on this connection right now (not only read).
    pub dpi_writable: bool,
    /// Polling rates (Hz) the mouse accepts on this connection; empty = no polling control.
    pub polling_rates: Vec<u16>,
    /// The polling rate can be changed on this connection right now.
    pub polling_writable: bool,
    /// The mouse can hand its settings to this app: Some(true) = it has (host mode), Some(false) =
    /// its onboard profile is in charge, None = no such choice (cable, no onboard profiles).
    pub host_control: Option<bool>,
    /// DPI levels the mouse stores (its onboard profile); 0 = one live DPI value only.
    pub dpi_stages_max: u8,
    /// Sensor lift-off levels the mouse accepts on this connection (1 = Low, 2 = Medium, 3 = High).
    pub lift_off_levels: Vec<u16>,
    /// Auto-sleep idle timeouts (seconds) the mouse accepts on this connection.
    pub auto_sleep_timeouts: Vec<u16>,
    /// Low-battery warning thresholds (%) the mouse accepts on this connection.
    pub low_battery_thresholds: Vec<u16>,
}

/// One battery-powered device, as seen during a single poll.
#[derive(Clone, Debug)]
pub struct DeviceStatus {
    /// Stable identity across polls.
    pub key: String,
    pub name: String,
    /// "2.4 GHz receiver", "Bluetooth", "USB cable", ...
    pub via: String,
    pub kind: DeviceKind,
    /// 0..=100, or -1 when unknown right now.
    pub percent: i32,
    /// Unix time of the last battery reading, when its source supplied a known measurement time.
    pub measured_at: Option<u64>,
    /// The visible level is cached while waiting for another passive report.
    pub awaiting_report: bool,
    /// Extra breakdown, e.g. "L 80%, R 75%, case 40%".
    pub detail: String,
    /// Earbuds that report each bud: their levels (`percent` is the lower one in use).
    pub buds: Option<Buds>,
    /// Set when the device only reports coarse levels ("Low", "Full", ...).
    pub level_text: String,
    /// Level of the spare battery in the device's charging dock; None = no dock, or it is empty.
    pub dock_percent: Option<i32>,
    pub charging: bool,
    /// A voltage trend suggests charging, without a confirmed power state.
    pub charging_estimated: bool,
    /// On power and fully charged.
    pub full: bool,
    pub asleep: bool,
    /// false: receiver present, device switched off.
    pub connected: bool,
    pub millivolts: i32,
    /// Keep showing the last value this long if the device stops answering.
    pub grace_sec: u32,
    /// How many steps its battery level has when it reports only steps (4: 0, 25 ... 100 %), else 0.
    /// The widget's battery bar then shows that many segments instead of a smooth fill.
    pub levels: u8,
    /// A silent poll keeps the last reading and allows a quick retry instead of inferring sleep.
    pub retry_on_silent_read: bool,
    pub vid: u16,
    /// The USB / HID product (vid, pid) the device is read through - its receiver, cable or BT HID
    /// link - or None when it is not read over HID (Bluetooth properties, BLE broadcasts, XInput).
    /// When that hardware is gone, the device is gone too (not "asleep").
    pub hw: Option<(u16, u16)>,
    pub receiver: Option<HidReceiver>,
    /// Product identity for a gamepad read through Windows.Gaming.Input or XInput.
    pub xinput_product: Option<(u16, u16)>,
    /// DPI stages read from the device (Razer mice), when it reports them.
    pub dpi: Option<DpiState>,
    /// Mouse settings the driver found on this connection (non-Razer mice).
    pub mouse: Option<MouseCaps>,
    /// What the noise control of a Sony pair can do, once the pair has told.
    pub noise: Option<crate::drivers::sony_mdr::noise::Caps>,
    /// Recognised Sony audio, even before a successful capabilities query.
    pub sony: bool,
}

impl Default for DeviceStatus {
    fn default() -> Self {
        Self {
            key: String::new(),
            name: String::new(),
            via: String::new(),
            kind: DeviceKind::Other,
            percent: -1,
            measured_at: None,
            awaiting_report: false,
            detail: String::new(),
            buds: None,
            level_text: String::new(),
            dock_percent: None,
            charging: false,
            charging_estimated: false,
            full: false,
            asleep: false,
            connected: true,
            millivolts: 0,
            grace_sec: 0,
            levels: 0,
            retry_on_silent_read: false,
            vid: 0,
            hw: None,
            receiver: None,
            xinput_product: None,
            dpi: None,
            mouse: None,
            noise: None,
            sony: false,
        }
    }
}

pub const AWAITING_REPORT_LABEL: &str = n_("Battery reading not updated");

impl DeviceStatus {
    /// The warning level to use for this device. A device with coarse levels would skip a lower
    /// one and only warn when empty, so it warns at its last step. 0 stays 0.
    pub fn warn_at(&self, threshold: i32) -> i32 {
        if threshold > 0 && self.levels > 1 { threshold.max(100 / i32::from(self.levels)) } else { threshold }
    }

    pub fn has_live_state(&self) -> bool {
        self.connected && !self.asleep && !self.awaiting_report
    }

    /// DPI stages available for display while a mouse is awake and connected.
    pub fn live_mouse_dpi(&self) -> Option<&DpiState> {
        self.dpi.as_ref().filter(|dpi| self.has_live_state() && dpi.value().is_some())
    }

    pub(crate) fn stamp_measurement(&mut self) {
        if self.has_live_state() && (0..=100).contains(&self.percent) {
            self.measured_at.get_or_insert_with(crate::history::now_secs);
        }
    }

    pub fn vibration_product(&self) -> Option<(u16, u16)> {
        if self.kind != DeviceKind::Gamepad {
            return None;
        }
        self.xinput_product.or(self.hw).filter(|&(vid, pid)| vid != 0 && pid != 0)
    }

    /// Short status text, e.g. "93%", "45% ⚡", "Full ✓", "?".
    pub fn status_text(&self) -> String {
        if !self.connected {
            return crate::i18n::tr("disconnected");
        }
        if self.awaiting_report {
            return format!("{} ({})", self.level(), crate::i18n::tr(AWAITING_REPORT_LABEL));
        }
        let mut t = if self.percent >= 0 {
            format!("{}%", self.percent)
        } else if !self.level_text.is_empty() {
            self.level_text.clone()
        } else {
            "?".into()
        };
        if self.shows_full() {
            t.push_str(" ✓");
        } else if self.charging || self.is_charging_estimated() {
            t.push_str(" ⚡");
        }
        if self.asleep {
            t.push_str(&format!(" ({})", crate::i18n::tr("asleep")));
        }
        t
    }

    /// On power and fully charged: reported as full, or charging at 100%.
    pub fn is_full(&self) -> bool {
        self.connected && !self.awaiting_report && (self.full || (self.charging && self.percent >= 100))
    }

    /// Charging (on power, not yet full).
    pub fn is_charging(&self) -> bool {
        self.connected && !self.awaiting_report && self.charging && !self.is_full()
    }

    pub fn is_charging_estimated(&self) -> bool {
        self.charging_estimated && self.has_live_state() && !self.charging && !self.full
    }

    /// Use the same battery indicator for inferred and reported charging.
    pub fn shows_charging(&self) -> bool {
        self.is_charging() || (self.is_charging_estimated() && self.percent < 100)
    }

    pub fn shows_full(&self) -> bool {
        self.is_full() || (self.is_charging_estimated() && self.percent >= 100)
    }

    /// An add-on's reading: its percent is not a battery level, so it takes no battery history,
    /// warnings or figures.
    pub fn is_system(&self) -> bool {
        matches!(self.kind, DeviceKind::Reading | DeviceKind::InputMethod)
    }

    /// Reading text, such as "32%", "Low", or "?".
    pub fn level(&self) -> String {
        if self.percent >= 0 {
            format!("{}%", self.percent)
        } else if !self.level_text.is_empty() {
            self.level_text.clone()
        } else {
            "?".into()
        }
    }

    /// State of the spare battery in the dock: "63%, charging" / "full".
    pub fn dock_text(&self) -> Option<String> {
        self.dock_percent.map(|p| if p >= 100 { crate::i18n::tr("full") } else { crate::i18n::trf("{level}%, charging", &[("level", &p.to_string())]) })
    }

    /// "32%, charging" / "100%, fully charged" / "32%, on battery" - for menus and tooltips.
    pub fn charge_text(&self) -> String {
        let state = if !self.connected {
            n_("disconnected")
        } else if self.awaiting_report {
            AWAITING_REPORT_LABEL
        } else if self.asleep {
            n_("asleep, last known level")
        } else if self.shows_full() {
            n_("fully charged")
        } else if self.charging || self.is_charging_estimated() {
            n_("charging")
        } else {
            n_("on battery")
        };
        let level = self.buds.filter(|_| self.percent >= 0).and_then(|b| b.levels()).unwrap_or_else(|| self.level());
        format!("{}, {}", level, crate::i18n::tr(state))
    }
}

/// Detail texts of the Phone Link reading (drivers/bluetooth/phone_link.rs).
pub const PHONE_LINK_TEXTS: [&str; 3] =
    [n_("Phone Link"), n_("Phone Link: waiting for sync"), n_("Phone Link: reading from {minutes} min ago")];

/// Connection names drivers use, translated where they are shown.
pub const CONNECTIONS: [&str; 10] = [
    n_("2.4 GHz receiver"),
    n_("2.4 GHz dongle"),
    n_("USB cable"),
    n_("USB / Bluetooth"),
    n_("Logitech receiver"),
    n_("Razer receiver"),
    n_("Corsair receiver"),
    n_("USB base station"),
    n_("UWB base station"),
    n_("Wireless adapter"),
];

/// Shared state handed through the driver chain. A driver claims a (vid, pid) once it has handled
/// it, so the generic fallbacks further down do not report it twice.
#[derive(Default)]
pub struct PollContext {
    pub colls: Vec<HidColl>,
    pub claimed: BTreeSet<(u16, u16)>,
    /// Container ids the Bluetooth fallback already reported.
    pub bt_containers: BTreeSet<String>,
    pub out: Vec<DeviceStatus>,
}

impl PollContext {
    pub fn is_claimed(&self, vid: u16, pid: u16) -> bool {
        self.claimed.contains(&(vid, pid))
    }
    pub fn claim(&mut self, vid: u16, pid: u16) {
        self.claimed.insert((vid, pid));
    }
    pub fn add(&mut self, mut s: DeviceStatus, vid: u16, pid: u16) {
        if s.vid == 0 {
            s.vid = vid;
        }
        self.push(s);
        self.claim(vid, pid);
    }
    /// Adds a live driver reading without claiming a USB product (e.g. a Bluetooth HID device).
    pub(crate) fn push(&mut self, mut s: DeviceStatus) {
        s.stamp_measurement();
        self.out.push(s);
    }
    /// Distinct (vid, pid) pairs of one vendor that are not claimed yet.
    pub fn products(&self, vid: u16) -> Vec<(u16, u16)> {
        let set: BTreeSet<(u16, u16)> = self.colls.iter().filter(|c| c.vid == vid && !self.is_claimed(c.vid, c.pid)).map(|c| (c.vid, c.pid)).collect();
        set.into_iter().collect()
    }
    /// Collections of one product matching `pred` (cloned so drivers can mutate the context).
    pub fn find(&self, vid: u16, pid: u16, pred: impl Fn(&HidColl) -> bool) -> Vec<HidColl> {
        self.colls.iter().filter(|c| c.vid == vid && c.pid == pid && pred(c)).cloned().collect()
    }

    /// Reads one status per physical receiver before claiming the product from fallback drivers.
    pub(crate) fn poll_receivers(
        &mut self,
        vid: u16,
        pid: u16,
        legacy_key: &'static str,
        matches: impl Fn(&HidColl) -> bool,
        read: impl FnMut(&HidColl) -> Option<DeviceStatus>,
    ) {
        if self.is_claimed(vid, pid) {
            return;
        }
        let colls = self.find(vid, pid, matches);
        for status in receiver_readings(&colls, legacy_key, drivers::sdi::container_of_interface, read) {
            self.add(status, vid, pid);
        }
    }
}

/// Converts the receipt time kept by a driver cache to the dashboard's UTC clock.
pub(crate) fn measurement_time(at: std::time::Instant) -> Option<u64> {
    use std::time::{SystemTime, UNIX_EPOCH};
    Some(SystemTime::now().checked_sub(at.elapsed())?.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

fn receiver_id(path: &str, container: Option<String>) -> String {
    if let Some(container) = container.filter(|id| !id.is_empty() && id != "{00000000-0000-0000-0000-000000000000}") {
        return format!("container:{}", container.to_ascii_lowercase());
    }
    // Without a container, an interface path still distinguishes receivers at their current ports.
    let path = path.trim_start_matches(r"\\?\");
    let instance = path.rsplit_once("#{").map_or(path, |(instance, _)| instance);
    format!("path:{}", instance.to_ascii_lowercase())
}

fn receiver_readings(
    colls: &[HidColl],
    legacy_key: &'static str,
    container_of: impl Fn(&str) -> Option<String>,
    mut read: impl FnMut(&HidColl) -> Option<DeviceStatus>,
) -> Vec<DeviceStatus> {
    let mut groups: BTreeMap<String, Vec<&HidColl>> = BTreeMap::new();
    for c in colls {
        groups.entry(receiver_id(&c.path, container_of(&c.path))).or_default().push(c);
    }
    let only_receiver = groups.len() == 1;
    groups
        .into_iter()
        .filter_map(|(id, mut collections)| {
            // Preserve the AJ179 driver's preference for the 0001 collection before FF01.
            collections.sort_by_key(|c| (c.page(), c.usage(), c.path.as_str()));
            let mut status = collections.into_iter().find_map(&mut read)?;
            status.key = format!("{legacy_key}:{id}");
            status.receiver = Some(HidReceiver { id, legacy_key, only_receiver });
            Some(status)
        })
        .collect()
}

/// HKCU\Software\WirelessBattery\IgnoreDevices: "VID:PID" pairs (same setting as the original).
fn ignored_devices() -> Vec<(u16, u16)> {
    let Some(text) = crate::util::reg_get_string("Software\\WirelessBattery", "IgnoreDevices") else {
        return Vec::new();
    };
    text.split([',', ';', ' '])
        .filter_map(|p| {
            let (v, d) = p.trim().split_once(':')?;
            Some((u16::from_str_radix(v, 16).ok()?, u16::from_str_radix(d, 16).ok()?))
        })
        .collect()
}

/// HID collections from the last enumeration. Enumerating opens every HID device on the system,
/// so a periodic battery read reuses this list; it is rebuilt on a rescan (device change, manual
/// "Refresh devices", start-up) and at least every RESCAN_AFTER.
static HID_CACHE: std::sync::Mutex<Option<HidCache>> = std::sync::Mutex::new(None);
const RESCAN_AFTER: std::time::Duration = std::time::Duration::from_secs(10 * 60);

struct HidCache {
    at: std::time::Instant,
    /// Interface paths present at the last enumeration (sorted).
    paths: Vec<String>,
    colls: Vec<HidColl>,
}

/// HID (vid, pid) pairs hidden from the driver chain. The Logitech G435's older dongle
/// (046D:0ACB) answers only in bootloader mode, which pauses its own audio (issue #10), so no
/// driver may probe it blindly; the G435 driver owns it and reads it by itself, but only while
/// its audio is silent (`colls_of`). The newer dongle (046D:0ADF) is handled by that driver
/// through the normal chain.
const NEVER_TOUCH: [(u16, u16); 1] = [drivers::logitech_g435::ACB_PRODUCT];

fn quick_poll_context(
    ids: &[(u16, u16)],
    colls: Vec<HidColl>,
    ignored: &[(u16, u16)],
    poll_acb: impl FnOnce(&mut PollContext),
) -> PollContext {
    let colls = poll_collections(colls, ignored, |id| ids.contains(&id));
    let mut ctx = PollContext { colls, ..Default::default() };
    // The owner reads the protected dongle directly, even if the shared list is empty.
    let acb = drivers::logitech_g435::ACB_PRODUCT;
    if ids.contains(&acb) && !ignored.contains(&acb) {
        poll_acb(&mut ctx);
    }
    ctx
}

fn poll_collections(colls: Vec<HidColl>, ignored: &[(u16, u16)], wanted: impl Fn((u16, u16)) -> bool) -> Vec<HidColl> {
    colls.into_iter().filter(|c| {
        let id = (c.vid, c.pid);
        wanted(id) && !ignored.contains(&id) && !NEVER_TOUCH.contains(&id) && asking(id)
    }).collect()
}

/// Drivers that ask a device on a collection Windows counts as input: every answer resets the idle
/// timer, so a read every ten seconds keeps the display on and the PC awake (#1244). A driver whose
/// device answers that way is listed here (see `quiet`).
pub fn answers_as_input(vid: u16, pid: u16) -> bool {
    (vid, pid) == (drivers::moondrop::VID, drivers::moondrop::PID)
}

/// Set while the PC is unattended: see `quiet::InputWatch`.
static QUIET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_quiet(quiet: bool) {
    QUIET.store(quiet, std::sync::atomic::Ordering::Relaxed);
}

pub fn is_quiet() -> bool {
    QUIET.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether this product may be asked now: a device that answers with an input report is left alone
/// while nobody is at the PC, or its answers would keep it awake.
fn asking((vid, pid): (u16, u16)) -> bool {
    !is_quiet() || !answers_as_input(vid, pid)
}

fn hid_collections(rescan: bool) -> Vec<HidColl> {
    let mut cache = HID_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let paths = hid::interface_paths();
    if let Some(c) = cache.as_ref()
        && !rescan
        && c.at.elapsed() < RESCAN_AFTER
        && c.paths == paths
    {
        return c.colls.clone();
    }
    let colls: Vec<HidColl> = hid::enum_hid().into_iter().collect();
    *cache = Some(HidCache { at: std::time::Instant::now(), paths, colls: colls.clone() });
    crate::drivers::sdi::forget_containers();
    crate::drivers::bluetooth::forget_paired();
    colls
}

/// Collections of one (vid, pid) straight from the cache, ignoring the NEVER_TOUCH filter - for
/// the driver that owns such a device; nothing else in the chain ever sees them.
pub fn colls_of(vid: u16, pid: u16) -> Vec<HidColl> {
    {
        let cache = HID_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = cache.as_ref() {
            return c.colls.iter().filter(|c| c.vid == vid && c.pid == pid).cloned().collect();
        }
    }
    hid::enum_hid().into_iter().filter(|c| c.vid == vid && c.pid == pid).collect()
}

/// Whether the user's ignore list contains this (vid, pid).
pub fn is_ignored(vid: u16, pid: u16) -> bool {
    ignored_devices().contains(&(vid, pid))
}

/// Quick read of only the given receivers / cables (vid, pid): used to notice soon that a device
/// behind a plugged-in receiver was switched on or woke up, which Windows does not report.
/// Bluetooth, BLE and XInput are not touched.
pub fn poll_hardware(ids: &[(u16, u16)]) -> Vec<DeviceStatus> {
    let mut ctx = quick_poll_context(ids, hid_collections(false), &ignored_devices(), drivers::logitech_g435::poll_acb);
    if ctx.colls.is_empty() {
        return ctx.out;
    }
    drivers::razer_blackshark_ps::poll_quick(&mut ctx); // cached; gate the audio before any mode switch
    drivers::sony_pulse3d::poll_quick(&mut ctx); // push-only; drains queued status reports
    drivers::hyperx_flight2::poll(&mut ctx); // push-only; shows what its listener heard
    drivers::steam::poll_quick(&mut ctx); // short listen only; the full read waits for 0x43
    drivers::steelseries::poll(&mut ctx);
    drivers::logitech_g321::poll(&mut ctx);
    drivers::logitech_g325::poll(&mut ctx);
    drivers::logitech_prox2::poll(&mut ctx);
    drivers::logitech_g435::poll_adf(&mut ctx);
    drivers::logitech_g735::poll(&mut ctx);
    drivers::logitech_g533::poll(&mut ctx);
    drivers::astro::poll(&mut ctx);
    drivers::astro_a50_gen4::poll(&mut ctx);
    drivers::logitech::poll(&mut ctx);
    drivers::blackshark_v3x::poll(&mut ctx);
    drivers::kraken_v3pro::poll(&mut ctx);
    drivers::razer::poll(&mut ctx);
    drivers::roccat::poll(&mut ctx);
    drivers::more_devices::poll(&mut ctx);
    drivers::fnatic::poll(&mut ctx);
    drivers::attackshark::poll(&mut ctx);
    drivers::blackshark::poll(&mut ctx);
    drivers::wlmouse::poll(&mut ctx);
    drivers::hitscan::poll(&mut ctx);
    drivers::gwolves::poll(&mut ctx);
    drivers::inzone::poll(&mut ctx);
    drivers::betop::poll(&mut ctx);
    drivers::hyperx::poll(&mut ctx);
    drivers::hyperx_ngenuity::poll(&mut ctx);
    drivers::blackshark_v2pro::poll(&mut ctx);
    drivers::corsair::poll(&mut ctx);
    drivers::corsair_bragi::poll(&mut ctx);
    drivers::aula::poll(&mut ctx);
    drivers::atk::poll(&mut ctx);
    drivers::atk_serial::poll(&mut ctx);
    drivers::mchose::poll(&mut ctx);
    drivers::evision::poll(&mut ctx);
    drivers::darmoshark::poll(&mut ctx);
    drivers::darmoshark_m3pro::poll(&mut ctx);
    drivers::sonix::poll(&mut ctx);
    drivers::weikav_nut108::poll(&mut ctx);
    drivers::scyrox::poll(&mut ctx);
    drivers::atk_hub::poll(&mut ctx);
    drivers::gsky::poll(&mut ctx);
    drivers::semico::poll(&mut ctx);
    drivers::pulsar::poll(&mut ctx);
    drivers::mchose_a5::poll(&mut ctx);
    drivers::aula_x5::poll(&mut ctx);
    drivers::glorious::poll(&mut ctx);
    drivers::delux::poll(&mut ctx);
    drivers::endorfy::poll(&mut ctx);
    drivers::rog_azoth::poll(&mut ctx);
    drivers::vgn_beiying::poll(&mut ctx);
    drivers::barracuda_pro::poll(&mut ctx);
    drivers::compx_misc::poll(&mut ctx);
    drivers::coolermaster::poll(&mut ctx);
    drivers::msi::poll(&mut ctx);
    drivers::headsets_55::poll(&mut ctx);
    drivers::switch_pro::poll(&mut ctx);
    drivers::legion_go::poll(&mut ctx);
    drivers::pslink::poll(&mut ctx);
    drivers::royal_kludge::poll(&mut ctx);
    drivers::moondrop::poll(&mut ctx);
    drivers::poly::poll(&mut ctx);
    drivers::alienware::poll(&mut ctx);
    drivers::aw610m::poll(&mut ctx);
    drivers::xiaomi_mouse::poll(&mut ctx);
    drivers::requested::poll(&mut ctx);
    drivers::turtle_beach::poll(&mut ctx);
    drivers::crociris::poll(&mut ctx);
    drivers::darkrim::poll(&mut ctx);
    drivers::cherry::poll(&mut ctx);
    drivers::cherry_m50::poll(&mut ctx);
    drivers::rainy75v2::poll(&mut ctx);
    drivers::aula_sc580::poll(&mut ctx);
    drivers::aula_sc580se::poll(&mut ctx);
    drivers::beitong::poll(&mut ctx);
    drivers::bigbigwon::poll(&mut ctx);
    drivers::finalmouse::poll(&mut ctx);
    drivers::maono::poll(&mut ctx);
    drivers::pressplay::poll(&mut ctx);
    drivers::jbl_hidv1::poll(&mut ctx);
    drivers::jbl_hidv3::poll(&mut ctx);
    drivers::vgn_hub::poll(&mut ctx);
    drivers::blackshark_v2hs::poll(&mut ctx);
    drivers::atk_zero::poll(&mut ctx);
    drivers::mad_g::poll(&mut ctx);
    drivers::compx::poll(&mut ctx);
    drivers::compx_extra::poll(&mut ctx);
    drivers::aula_mouse::poll(&mut ctx);
    drivers::waizowl_ogm::poll(&mut ctx);
    drivers::sxs_w910::poll(&mut ctx);
    drivers::ulanzi::poll(&mut ctx);
    drivers::mchose_modern::poll(&mut ctx);
    drivers::ajazz_aj139::poll(&mut ctx);
    drivers::hyperx_core::poll(&mut ctx);
    drivers::areson::poll(&mut ctx);
    drivers::havit_houyi::poll(&mut ctx);
    drivers::razer_nari::poll(&mut ctx);
    drivers::rog_pelta::poll(&mut ctx);
    drivers::rog_strix_go::poll(&mut ctx);
    drivers::bloody::poll(&mut ctx);
    drivers::atk_mercury::poll(&mut ctx);
    drivers::io_graphite::poll(&mut ctx);
    drivers::atk_n9v2::poll(&mut ctx);
    drivers::rongyuan::poll(&mut ctx);
    drivers::mchose_v9::poll(&mut ctx);
    drivers::barracuda_chroma::poll(&mut ctx);
    drivers::barracuda_x::poll(&mut ctx);
    drivers::hyperx_cloud2::poll(&mut ctx);
    drivers::rawm::poll(&mut ctx);
    drivers::rapoo::poll_quick(&mut ctx); // short listen; the full read waits for report 07, and the VT3SE is asked briefly
    drivers::rapoo_v700::poll_quick(&mut ctx);
    drivers::leobog_gm5_se::poll_quick(&mut ctx);
    drivers::rainy75v2::poll_quick(&mut ctx); // push-only, ~5 s period: a short peek only
    drivers::ninjutso::poll(&mut ctx);
    drivers::jabra::poll(&mut ctx);
    drivers::jbl_quantum800::poll(&mut ctx);
    drivers::zowie::poll(&mut ctx);
    drivers::nzxt::poll(&mut ctx);
    drivers::keychron_nape::poll(&mut ctx);
    drivers::keychron::poll(&mut ctx);
    drivers::ikbc::poll(&mut ctx);
    drivers::via_dongle::poll(&mut ctx);
    drivers::hyperx_flight::poll(&mut ctx); // tested on hardware (PR #93); before hyperx_legacy
    drivers::hyperx_legacy::poll(&mut ctx);
    drivers::hyperx_tio::poll(&mut ctx);
    drivers::xiberia::poll(&mut ctx);
    drivers::drivercore::poll(&mut ctx);
    drivers::flydigi::poll(&mut ctx);
    drivers::gamesir::poll(&mut ctx);
    drivers::gamesir_sapjoy::poll(&mut ctx);
    drivers::sinowealth::poll(&mut ctx);
    drivers::endgame_4k::poll(&mut ctx);
    drivers::endgame_we::poll(&mut ctx);
    drivers::hyperx_haste::poll(&mut ctx);
    drivers::vaxee::poll(&mut ctx);
    drivers::mchose_glw::poll(&mut ctx);
    drivers::mchose_qhw::poll_quick(&mut ctx);
    drivers::mchose_g3::poll(&mut ctx);
    drivers::ajazz_aj179::poll(&mut ctx);
    drivers::ajazz_8k::poll(&mut ctx);
    drivers::ajazz_aj200p::poll(&mut ctx);
    drivers::ausdom::poll(&mut ctx);
    drivers::aula_hub::poll(&mut ctx);
    drivers::aula_hero::poll(&mut ctx);
    drivers::mchose_x9::poll(&mut ctx);
    drivers::mchose_v9pro2::poll(&mut ctx);
    drivers::piao::poll(&mut ctx);
    drivers::dareu::poll(&mut ctx);
    drivers::dareu_em901x::poll(&mut ctx);
    drivers::niceboy::poll(&mut ctx);
    drivers::nuphy::poll(&mut ctx);
    drivers::raigor::poll(&mut ctx);
    drivers::fractal::poll(&mut ctx);
    drivers::audeze::poll(&mut ctx);
    drivers::incott::poll(&mut ctx);
    drivers::asus_mouse::poll(&mut ctx);
    drivers::rog_omni::poll(&mut ctx);
    drivers::machenike::poll(&mut ctx);
    drivers::qwertykey::poll(&mut ctx);
    drivers::eweadn_x23::poll(&mut ctx);
    drivers::eweadn_s9::poll(&mut ctx);
    drivers::mojhon::poll(&mut ctx);
    drivers::vgn_kc2::poll(&mut ctx);
    drivers::akko::poll(&mut ctx);
    drivers::hecate::poll(&mut ctx);
    drivers::ml903_nearlink::poll(&mut ctx);
    drivers::eightbitdo::poll(&mut ctx);
    drivers::hid_battery::poll(&mut ctx);
    drivers::playstation::poll(&mut ctx);
    drivers::generic::poll(&mut ctx);
    drivers::autodetect::poll(&mut ctx);
    drivers::openmouse::poll(&mut ctx);
    ctx.out
}

/// What to do with a device that was shown before but is missing from the latest read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    /// Gone: unplugged receiver / cable, or a Bluetooth / BLE / XInput device that disconnected.
    Remove,
    /// Its receiver is still there and the device sleeps: keep the last value, dimmed.
    Asleep,
    /// Its hardware is still there and it missed one answer: keep the last value as it was.
    Keep,
}

/// Decides about a device missing from a read. `hw` is the hardware it is read through and
/// `hw_present` whether that hardware is still plugged in; `age_sec` is the time since it last
/// answered. Bluetooth / BLE / XInput devices (no `hw`) are only reported while connected, so a
/// missing one has disconnected.
pub fn missing_device(hw: Option<(u16, u16)>, hw_present: bool, grace_sec: u32, age_sec: u64, min_grace_sec: u64) -> Missing {
    if hw.is_none() || !hw_present {
        return Missing::Remove;
    }
    if grace_sec > 0 && age_sec < grace_sec as u64 {
        Missing::Asleep
    } else if age_sec < min_grace_sec {
        Missing::Keep
    } else {
        Missing::Remove
    }
}

/// Whether a HID product (vid, pid) was present in the latest device enumeration.
pub fn hid_present(id: (u16, u16)) -> bool {
    let cache = HID_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.as_ref().is_some_and(|c| c.colls.iter().any(|c| (c.vid, c.pid) == id))
}

/// Whether the hardware for a particular status was present in the latest enumeration.
pub fn hid_device_present(status: &DeviceStatus) -> bool {
    let Some(hw) = status.hw else { return false };
    // A mouse whose cable was plugged or pulled shows under its other product id for a moment.
    let Some(receiver) = &status.receiver else { return hid_present(hw) || drivers::steelseries::sibling(hw.1).is_some_and(|p| hid_present((hw.0, p))) };
    let cache = HID_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.as_ref().is_some_and(|snapshot| {
        snapshot.colls.iter().any(|c| {
            (c.vid, c.pid) == hw && receiver_id(&c.path, drivers::sdi::container_of_interface(&c.path)) == receiver.id
        })
    })
}

/// Queries every supported device, enumerating them first. Blocking (a second or two); call from a
/// worker thread.
pub fn poll_all_devices() -> Vec<DeviceStatus> {
    poll_devices(true)
}

/// Queries every supported device. `rescan` = enumerate the HID devices again; otherwise the list
/// from the last enumeration is reused (only the battery levels are read).
pub fn poll_devices(rescan: bool) -> Vec<DeviceStatus> {
    in_mta(|| poll_with(hid_collections(rescan)))
}

/// Reads only the AirPods / Beats (their broadcasts): the quick read uses it so taking a bud out
/// of the case shows within seconds instead of at the next full read.
pub fn poll_airpods() -> Vec<DeviceStatus> {
    in_mta(|| {
        let mut ctx = PollContext::default();
        drivers::airpods::poll(&mut ctx);
        ctx.out
    })
}

/// Runs `f` on this thread joined to the MTA, then stops the broadcast listening.
fn in_mta(f: impl FnOnce() -> Vec<DeviceStatus>) -> Vec<DeviceStatus> {
    // WinRT (BLE watcher, Windows.Gaming.Input) needs the poll thread in the MTA. The shared BLE
    // watcher outlives each poll thread, so the MTA is kept alive once for the whole process
    // (CoIncrementMTAUsage); each thread then joins it and leaves it again (balanced).
    static MTA: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    MTA.get_or_init(|| unsafe {
        // The cookie is deliberately never released: the MTA lives as long as the process.
        let _ = windows::Win32::System::Com::CoIncrementMTAUsage();
    });
    struct Apartment(bool);
    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.0 {
                unsafe { windows::Win32::System::WinRT::RoUninitialize() };
            }
        }
    }
    let _apartment = Apartment(unsafe { windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED) }.is_ok());
    let out = f();
    // Broadcast listening is only needed while reading; between reads it would keep waking the
    // process for every Bluetooth LE advertisement nearby.
    crate::ble::stop_watcher();
    out
}

fn poll_with(colls: Vec<HidColl>) -> Vec<DeviceStatus> {
    let mut ctx = PollContext { colls: poll_collections(colls, &ignored_devices(), |_| true), ..Default::default() };
    // Vendor drivers first, generic fallbacks last (same order as the original chain).
    drivers::razer_blackshark_ps::poll(&mut ctx);
    drivers::kraken_v4::poll(&mut ctx);
    drivers::sony_pulse3d::poll(&mut ctx);
    drivers::hyperx_flight2::poll(&mut ctx);
    drivers::steelseries::poll(&mut ctx);
    drivers::logitech_g321::poll(&mut ctx);
    drivers::logitech_g325::poll(&mut ctx);
    drivers::logitech_prox2::poll(&mut ctx);
    drivers::logitech_g435::poll(&mut ctx);
    drivers::logitech_g735::poll(&mut ctx);
    drivers::logitech_g533::poll(&mut ctx);
    drivers::astro::poll(&mut ctx);
    drivers::astro_a50_gen4::poll(&mut ctx);
    drivers::logitech::poll(&mut ctx);
    drivers::blackshark_v3x::poll(&mut ctx);
    drivers::kraken_v3pro::poll(&mut ctx);
    drivers::razer::poll(&mut ctx);
    drivers::roccat::poll(&mut ctx);
    drivers::more_devices::poll(&mut ctx);
    drivers::fnatic::poll(&mut ctx);
    drivers::attackshark::poll(&mut ctx);
    drivers::blackshark::poll(&mut ctx);
    drivers::wlmouse::poll(&mut ctx);
    drivers::hitscan::poll(&mut ctx);
    drivers::gwolves::poll(&mut ctx);
    drivers::inzone::poll(&mut ctx);
    drivers::betop::poll(&mut ctx);
    drivers::hyperx::poll(&mut ctx);
    drivers::hyperx_ngenuity::poll(&mut ctx);
    drivers::blackshark_v2pro::poll(&mut ctx);
    drivers::corsair::poll(&mut ctx);
    drivers::corsair_bragi::poll(&mut ctx);
    drivers::aula::poll(&mut ctx);
    drivers::atk::poll(&mut ctx);
    drivers::atk_serial::poll(&mut ctx);
    drivers::mchose::poll(&mut ctx);
    drivers::evision::poll(&mut ctx);
    drivers::darmoshark::poll(&mut ctx);
    drivers::darmoshark_m3pro::poll(&mut ctx);
    drivers::sonix::poll(&mut ctx);
    drivers::weikav_nut108::poll(&mut ctx);
    drivers::scyrox::poll(&mut ctx);
    drivers::atk_hub::poll(&mut ctx);
    drivers::gsky::poll(&mut ctx);
    drivers::semico::poll(&mut ctx);
    drivers::pulsar::poll(&mut ctx);
    drivers::mchose_a5::poll(&mut ctx);
    drivers::aula_x5::poll(&mut ctx);
    drivers::glorious::poll(&mut ctx);
    drivers::delux::poll(&mut ctx);
    drivers::endorfy::poll(&mut ctx);
    drivers::rog_azoth::poll(&mut ctx);
    drivers::vgn_beiying::poll(&mut ctx);
    drivers::barracuda_pro::poll(&mut ctx);
    drivers::compx_misc::poll(&mut ctx);
    drivers::coolermaster::poll(&mut ctx);
    drivers::msi::poll(&mut ctx);
    drivers::headsets_55::poll(&mut ctx);
    drivers::switch_pro::poll(&mut ctx);
    drivers::legion_go::poll(&mut ctx);
    drivers::pslink::poll(&mut ctx);
    drivers::royal_kludge::poll(&mut ctx);
    drivers::moondrop::poll(&mut ctx);
    drivers::poly::poll(&mut ctx);
    drivers::alienware::poll(&mut ctx);
    drivers::aw610m::poll(&mut ctx);
    drivers::xiaomi_mouse::poll(&mut ctx);
    drivers::requested::poll(&mut ctx);
    drivers::turtle_beach::poll(&mut ctx);
    drivers::crociris::poll(&mut ctx);
    drivers::darkrim::poll(&mut ctx);
    drivers::cherry::poll(&mut ctx);
    drivers::cherry_m50::poll(&mut ctx);
    drivers::rainy75v2::poll(&mut ctx);
    drivers::aula_sc580::poll(&mut ctx);
    drivers::aula_sc580se::poll(&mut ctx);
    drivers::beitong::poll(&mut ctx);
    drivers::bigbigwon::poll(&mut ctx);
    drivers::finalmouse::poll(&mut ctx);
    drivers::maono::poll(&mut ctx);
    drivers::pressplay::poll(&mut ctx);
    drivers::jbl_hidv1::poll(&mut ctx);
    drivers::jbl_hidv3::poll(&mut ctx);
    drivers::vgn_hub::poll(&mut ctx);
    drivers::blackshark_v2hs::poll(&mut ctx);
    drivers::atk_zero::poll(&mut ctx);
    drivers::mad_g::poll(&mut ctx);
    drivers::compx::poll(&mut ctx);
    drivers::compx_extra::poll(&mut ctx);
    drivers::aula_mouse::poll(&mut ctx);
    drivers::waizowl_ogm::poll(&mut ctx);
    drivers::sxs_w910::poll(&mut ctx);
    drivers::ulanzi::poll(&mut ctx);
    drivers::mchose_modern::poll(&mut ctx);
    drivers::ajazz_aj139::poll(&mut ctx);
    drivers::hyperx_core::poll(&mut ctx);
    drivers::areson::poll(&mut ctx);
    drivers::havit_houyi::poll(&mut ctx);
    drivers::razer_nari::poll(&mut ctx);
    drivers::rog_pelta::poll(&mut ctx);
    drivers::rog_strix_go::poll(&mut ctx);
    drivers::bloody::poll(&mut ctx);
    drivers::atk_mercury::poll(&mut ctx);
    drivers::io_graphite::poll(&mut ctx);
    drivers::atk_n9v2::poll(&mut ctx);
    drivers::rongyuan::poll(&mut ctx);
    drivers::mchose_v9::poll(&mut ctx);
    drivers::barracuda_chroma::poll(&mut ctx);
    drivers::barracuda_x::poll(&mut ctx);
    drivers::hyperx_cloud2::poll(&mut ctx);
    drivers::rawm::poll(&mut ctx);
    drivers::rapoo::poll(&mut ctx);
    drivers::rapoo_v700::poll(&mut ctx);
    drivers::leobog_gm5_se::poll(&mut ctx);
    drivers::ninjutso::poll(&mut ctx);
    drivers::jabra::poll(&mut ctx);
    drivers::jbl_quantum800::poll(&mut ctx);
    drivers::zowie::poll(&mut ctx);
    drivers::nzxt::poll(&mut ctx);
    drivers::keychron_nape::poll(&mut ctx);
    drivers::keychron::poll(&mut ctx);
    drivers::ikbc::poll(&mut ctx);
    drivers::via_dongle::poll(&mut ctx);
    drivers::hyperx_flight::poll(&mut ctx); // tested on hardware (PR #93); before hyperx_legacy
    drivers::hyperx_legacy::poll(&mut ctx);
    drivers::hyperx_tio::poll(&mut ctx);
    drivers::xiberia::poll(&mut ctx);
    drivers::drivercore::poll(&mut ctx);
    drivers::flydigi::poll(&mut ctx);
    drivers::gamesir::poll(&mut ctx);
    drivers::gamesir_sapjoy::poll(&mut ctx);
    drivers::sinowealth::poll(&mut ctx);
    drivers::endgame_4k::poll(&mut ctx);
    drivers::endgame_we::poll(&mut ctx);
    drivers::hyperx_haste::poll(&mut ctx);
    drivers::vaxee::poll(&mut ctx);
    drivers::mchose_glw::poll(&mut ctx);
    drivers::mchose_qhw::poll(&mut ctx);
    drivers::mchose_g3::poll(&mut ctx);
    drivers::ajazz_aj179::poll(&mut ctx);
    drivers::ajazz_8k::poll(&mut ctx);
    drivers::ajazz_aj200p::poll(&mut ctx);
    drivers::ausdom::poll(&mut ctx);
    drivers::aula_hub::poll(&mut ctx);
    drivers::aula_hero::poll(&mut ctx);
    drivers::mchose_x9::poll(&mut ctx);
    drivers::mchose_v9pro2::poll(&mut ctx);
    drivers::piao::poll(&mut ctx);
    drivers::dareu::poll(&mut ctx);
    drivers::dareu_em901x::poll(&mut ctx);
    drivers::niceboy::poll(&mut ctx);
    drivers::nuphy::poll(&mut ctx);
    drivers::raigor::poll(&mut ctx);
    drivers::fractal::poll(&mut ctx);
    drivers::audeze::poll(&mut ctx);
    drivers::incott::poll(&mut ctx);
    drivers::asus_mouse::poll(&mut ctx);
    drivers::rog_omni::poll(&mut ctx);
    drivers::machenike::poll(&mut ctx);
    drivers::qwertykey::poll(&mut ctx);
    drivers::eweadn_x23::poll(&mut ctx);
    drivers::eweadn_s9::poll(&mut ctx);
    drivers::mojhon::poll(&mut ctx);
    drivers::vgn_kc2::poll(&mut ctx);
    drivers::akko::poll(&mut ctx);
    drivers::hecate::poll(&mut ctx);
    drivers::ml903_nearlink::poll(&mut ctx);
    drivers::eightbitdo::poll(&mut ctx);
    drivers::hid_battery::poll(&mut ctx);
    drivers::playstation::poll(&mut ctx);
    drivers::steam::poll(&mut ctx); // listen-only; up to 5 s per live puck slot on a full read
    drivers::moto_buds::poll(&mut ctx);
    drivers::baseus::poll(&mut ctx);
    drivers::bt_link::poll(&mut ctx);
    drivers::gamesir_ble::poll(&mut ctx);
    drivers::armorx::poll(&mut ctx);
    drivers::beoplay_portal::poll(&mut ctx);
    drivers::airpods::poll(&mut ctx);
    drivers::bluecaster::poll(&mut ctx);
    drivers::bluetooth::poll(&mut ctx);
    drivers::generic::poll(&mut ctx);
    drivers::xbox_headset::poll(&mut ctx);
    drivers::xinput::poll(&mut ctx);
    drivers::autodetect::poll(&mut ctx);
    ctx.out
}

/// Prints every HID collection (to help adding support for new devices).
pub fn dump_hid_collections() -> String {
    let mut out = String::from("VID:PID    IF  UsagePg:Usage  In  Out Feat  Product\n");
    for c in hid::enum_hid() {
        out += &format!(
            "{:04X}:{:04X}  {:2}  {:04X}:{:04X}    {:3} {:3} {:3}   {}\n",
            c.vid,
            c.pid,
            c.iface,
            c.page(),
            c.usage(),
            c.in_len(),
            c.out_len(),
            c.feat_len(),
            hid::product_string(&c)
        );
    }
    out
}

#[cfg(test)]
mod missing_tests {
    use super::*;
    const RX: Option<(u16, u16)> = Some((0x046D, 0xC543));

    #[test]
    fn live_reading_gets_a_time_but_cached_and_asleep_readings_do_not_get_restamped() {
        let mut ctx = PollContext::default();
        ctx.add(DeviceStatus { percent: 70, ..Default::default() }, 1, 2);
        ctx.add(DeviceStatus { percent: 70, measured_at: Some(42), ..Default::default() }, 1, 2);
        ctx.add(DeviceStatus { percent: 70, asleep: true, ..Default::default() }, 1, 2);
        ctx.add(DeviceStatus::default(), 1, 2);
        assert!(ctx.out[0].measured_at.is_some());
        assert_eq!(ctx.out[1].measured_at, Some(42));
        assert_eq!(ctx.out[2].measured_at, None);
        assert_eq!(ctx.out[3].measured_at, None);
    }

    #[test]
    fn receiver_readings_follow_containers_when_enumeration_order_changes() {
        let collection = |path: &str, usage_page| HidColl { path: path.into(), vid: 0x249A, pid: 0x5C2F, usage_page, ..Default::default() };
        let mut colls = vec![collection("b-secondary", 0xff01), collection("a", 1), collection("b", 1)];
        let container = |path: &str| Some(path[..1].to_string());
        let read = |c: &HidColl| {
            let percent = match c.path.as_str() {
                "a" => 25,
                "b" => 75,
                _ => panic!("the preferred collection already replied"),
            };
            Some(DeviceStatus { percent, ..Default::default() })
        };
        let levels = |colls: &[HidColl]| {
            receiver_readings(colls, "ajazz:5c2f", container, read)
                .into_iter()
                .map(|s| (s.key, s.percent, s.receiver.unwrap().only_receiver))
                .collect::<Vec<_>>()
        };
        let expected = vec![("ajazz:5c2f:container:a".into(), 25, false), ("ajazz:5c2f:container:b".into(), 75, false)];
        assert_eq!(levels(&colls), expected);
        colls.reverse();
        assert_eq!(levels(&colls), expected);
        assert_eq!(levels(&colls[1..2]), vec![("ajazz:5c2f:container:a".into(), 25, true)]);

        let readings = receiver_readings(&colls, "ajazz:5c2f", container, |c| (c.path == "a").then(|| read(c)).flatten());
        assert_eq!(readings.len(), 1);
        assert!(!readings[0].receiver.as_ref().unwrap().only_receiver);
    }

    #[test]
    fn receiver_fallback_keeps_distinct_paths_separate() {
        let colls = ["HID#port-a", "HID#port-b", "hid#port-a"].map(|path| HidColl { path: path.into(), ..Default::default() });
        let readings = receiver_readings(&colls, "niceboy:fa02", |_| None, |_| Some(DeviceStatus::default()));
        let keys: Vec<_> = readings.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(keys, ["niceboy:fa02:path:hid#port-a", "niceboy:fa02:path:hid#port-b"]);
    }

    #[test]
    fn weaker_bud_is_shown() {
        let b = Buds { left: 80, right: 40, left_charging: false, right_charging: true, case: None };
        assert_eq!(b.weaker(), Some((40, true)));
        assert_eq!(Buds { left: -1, right: 70, ..Default::default() }.weaker(), Some((70, false)));
        assert_eq!(Buds { left: -1, right: -1, ..Default::default() }.weaker(), None);
    }

    #[test]
    fn protected_quick_poll_runs_only_through_its_owner_when_requested() {
        let acb = drivers::logitech_g435::ACB_PRODUCT;
        let other = (0x046D, 0x0ADF);
        let collections = [acb, other].map(|(vid, pid)| HidColl { vid, pid, ..Default::default() }).to_vec();
        for ids in [vec![acb], vec![other, acb]] {
            let ctx = quick_poll_context(&ids, collections.clone(), &[], |ctx| {
                assert!(ctx.find(acb.0, acb.1, |_| true).is_empty());
                ctx.add(DeviceStatus { hw: Some(acb), percent: 70, ..Default::default() }, acb.0, acb.1);
            });
            assert_eq!(ctx.colls.len(), ids.len() - 1);
            assert_eq!(ctx.out.len(), 1);
            assert_eq!(ctx.out[0].percent, 70);
        }
        let ignored = quick_poll_context(&[acb, other], collections.clone(), &[acb, other], |_| panic!("protected product was ignored"));
        assert!(ignored.colls.is_empty() && ignored.out.is_empty());
        let ctx = quick_poll_context(&[other], collections, &[], |_| panic!("protected product was not requested"));
        assert_eq!(ctx.colls.len(), 1);
        assert!(ctx.out.is_empty());
    }

    #[test]
    fn unplugged_receiver_removes_at_once() {
        assert_eq!(missing_device(RX, false, 1800, 5, 150), Missing::Remove);
    }

    #[test]
    fn sleeping_mouse_on_a_plugged_receiver_is_asleep() {
        assert_eq!(missing_device(RX, true, 1800, 120, 150), Missing::Asleep);
        assert_eq!(missing_device(RX, true, 1800, 1801, 150), Missing::Remove);
    }

    #[test]
    fn one_missed_answer_keeps_the_value_briefly() {
        assert_eq!(missing_device(RX, true, 0, 60, 150), Missing::Keep);
        assert_eq!(missing_device(RX, true, 0, 151, 150), Missing::Remove);
    }

    #[test]
    fn sleeping_device_menu_labels_cached_charging_and_full_readings() {
        for (percent, charging, full) in [(65, true, false), (100, false, true)] {
            let status = DeviceStatus { percent, asleep: true, charging, full, ..Default::default() };
            assert_eq!(status.charge_text(), format!("{percent}%, {}", crate::i18n::tr("asleep, last known level")));
        }
    }

    #[test]
    fn bluetooth_devices_disappear_when_disconnected() {
        assert_eq!(missing_device(None, false, 300, 1, 150), Missing::Remove);
    }
}
