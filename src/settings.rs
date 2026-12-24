//! Per-device settings and the device menus. Each edition keeps them under its settings key, one
//! value per device key (stable across reconnects and restarts):
//!  * `Thresholds`: red warning level (DWORD, percent);
//!  * `Names`: name chosen with "Rename device" (REG_SZ; the device itself is not renamed);
//!  * `BatteryAlerts`: notification and vibration preferences (REG_SZ); falls back to the legacy
//!    `Warn5` switch for devices without new preferences;
//!  * `Hidden`: "Show on the taskbar" turned off (DWORD 1; the device is still read and listed in
//!    the menu, only the strip, its tooltip and the hover card skip it);
//!  * `Known`: the last status of every device seen (REG_SZ, a dashboard status line), so the
//!    dashboard can list devices that are not connected now but have saved history;
//!  * `Merged`: two connections of one device joined into one logical device (#644): the value
//!    name is the secondary key, its data the key that keeps the history and settings;
//!  * `IconFile`: path of a user-chosen ICO / PNG icon for the device (#476);
//!  * `Dashboard`: how the dashboard looks, for all devices (theme of each mode, scale, animations).
use std::collections::{HashMap, HashSet};

use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, GetMenuItemCount, HMENU, MENU_ITEM_FLAGS, MF_CHECKED, MF_ENABLED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED,
};

use crate::device::{DeviceKind, DeviceStatus};
use crate::i18n::{n_, tr, trf};
use crate::install::{self as inst, HKCU};
use crate::palettes::{self, Palette};
use crate::ui::{MenuIcons, glyph};
use crate::util;

/// The levels offered in the menus.
pub const THRESHOLDS: [i32; 7] = [50, 40, 30, 20, 15, 10, 5];
pub const DEFAULT_THRESHOLD: i32 = 15;
/// Longest name accepted by "Rename device".
pub const NAME_MAX: usize = 48;

fn sub(settings_key: &str, name: &str) -> String {
    format!(r"{settings_key}\{name}")
}

/// Which themes the dashboard takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    /// Dark or light like the apps setting of Windows.
    System,
    Dark,
    Light,
}

/// How the dashboard looks: the user's choices under `Dashboard`, the same for every device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DashboardLook {
    pub appearance: Appearance,
    /// The chosen theme of each mode.
    pub dark: &'static str,
    pub light: &'static str,
    /// Percent of the design's size.
    pub scale: u32,
    pub animations: bool,
}

/// The scales to choose from: every 5 %.
pub const SCALES: std::ops::RangeInclusive<u32> = 80..=125;
pub const SCALE_STEP: u32 = 5;

impl Default for DashboardLook {
    fn default() -> Self {
        DashboardLook { appearance: Appearance::System, dark: palettes::DARK_DEFAULT, light: palettes::LIGHT_DEFAULT, scale: 85, animations: true }
    }
}

impl DashboardLook {
    /// Shown in dark colours, when Windows shows apps in light ones (or not).
    pub fn is_dark(&self, apps_are_light: bool) -> bool {
        match self.appearance {
            Appearance::System => !apps_are_light,
            Appearance::Dark => true,
            Appearance::Light => false,
        }
    }

    pub fn palette(&self, apps_are_light: bool) -> &'static Palette {
        let dark = self.is_dark(apps_are_light);
        let name = if dark { self.dark } else { self.light };
        palettes::find(name, dark).unwrap_or(&palettes::PALETTES[0])
    }
}

const DASHBOARD: &str = "Dashboard";

/// The saved look; what is missing or not valid is as on a first start.
pub fn dashboard_look(settings_key: &str) -> DashboardLook {
    let key = sub(settings_key, DASHBOARD);
    let first = DashboardLook::default();
    let theme = |value: &str, dark| util::reg_get_string(&key, value).and_then(|name| palettes::find(&name, dark)).map(|p| p.name);
    DashboardLook {
        appearance: match util::reg_get_string(&key, "Appearance").as_deref() {
            Some("Dark") => Appearance::Dark,
            Some("Light") => Appearance::Light,
            _ => Appearance::System,
        },
        dark: theme("DarkTheme", true).unwrap_or(first.dark),
        light: theme("LightTheme", false).unwrap_or(first.light),
        scale: util::reg_get_dword(&key, "Scale").filter(|v| SCALES.contains(v) && v % SCALE_STEP == 0).unwrap_or(first.scale),
        animations: util::reg_get_dword(&key, "Animations").map_or(first.animations, |v| v != 0),
    }
}

pub fn set_dashboard_look(settings_key: &str, look: &DashboardLook) -> bool {
    let appearance = match look.appearance {
        Appearance::System => "System",
        Appearance::Dark => "Dark",
        Appearance::Light => "Light",
    };
    inst::create(HKCU, &sub(settings_key, DASHBOARD)).is_some_and(|k| {
        k.set_string("Appearance", appearance)
            && k.set_string("DarkTheme", look.dark)
            && k.set_string("LightTheme", look.light)
            && k.set_dword("Scale", look.scale)
            && k.set_dword("Animations", u32::from(look.animations))
    })
}

/// Warning level for one device (the percentage at or below which it turns red).
pub fn threshold(settings_key: &str, device_key: &str) -> i32 {
    inst::open(HKCU, &sub(settings_key, "Thresholds"), false)
        .and_then(|k| k.get(device_key))
        .and_then(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok())
        .map(|v| v as i32)
        .filter(|v| THRESHOLDS.contains(v))
        .unwrap_or(DEFAULT_THRESHOLD)
}

pub fn set_threshold(settings_key: &str, device_key: &str, value: i32) -> bool {
    inst::create(HKCU, &sub(settings_key, "Thresholds")).is_some_and(|k| k.set_dword(device_key, value as u32))
}

/// Low = discharging, a known level, at or below the device's warning level.
pub fn is_low(s: &DeviceStatus, threshold: i32) -> bool {
    !s.awaiting_report && !s.charging && !s.is_full() && s.connected && s.percent >= 0 && s.percent <= s.warn_at(threshold)
}

/// "Colour by level": red at or below the device's warning level, yellow up to twice that, green
/// above.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LevelBand {
    Low,
    Mid,
    High,
}

pub fn band_of(level: i32, threshold: i32) -> LevelBand {
    if level <= threshold {
        LevelBand::Low
    } else if level <= threshold * 2 {
        LevelBand::Mid
    } else {
        LevelBand::High
    }
}

/// The band of a device's level, under the same conditions as `is_low` (on battery, connected,
/// with a level); None otherwise.
pub fn level_band(s: &DeviceStatus, threshold: i32) -> Option<LevelBand> {
    (!s.charging && !s.is_full() && s.connected && s.percent >= 0).then(|| band_of(s.percent, s.warn_at(threshold)))
}

/// Earbuds: the band of each bud (left, right), as `buds_low` judges each bud.
pub fn bud_bands(s: &DeviceStatus, threshold: i32) -> Option<(Option<LevelBand>, Option<LevelBand>)> {
    let b = s.buds?;
    let band = |v: i32, c: bool| (s.connected && !c && v >= 0).then(|| band_of(v, threshold));
    Some((band(b.left, b.left_charging), band(b.right, b.right_charging)))
}

/// Earbuds: (left low, right low), each bud by its own level and charging state.
pub fn buds_low(s: &DeviceStatus, threshold: i32) -> Option<(bool, bool)> {
    let b = s.buds?;
    let low = |v: i32, c: bool| s.connected && !c && v >= 0 && v <= threshold;
    Some((low(b.left, b.left_charging), low(b.right, b.right_charging)))
}

// ---- names -------------------------------------------------------------------------------------

/// A name typed by the user, cleaned up: no control characters, single spaces, at most NAME_MAX
/// characters. None when nothing is left (the device's own name is used then).
pub fn clean_name(s: &str) -> Option<String> {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s: String = s.chars().take(NAME_MAX).collect();
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// Words of a device's name that tell nothing apart: makers and what the thing is.
const PLAIN_WORDS: &[&str] = &[
    "a4tech", "akko", "anker", "apple", "asus", "attack", "aula", "corsair", "dareu", "edifier", "glorious", "hyperx", "keychron", "lenovo", "logitech", "logi",
    "marsback", "mchose", "microsoft", "nintendo", "rapoo", "razer", "redragon", "roccat", "samsung", "sony", "steelseries", "turtle", "beach", "xiaomi", "shark",
    "wireless", "gaming", "mouse", "keyboard", "headset", "headphones", "earbuds", "controller", "gamepad", "speaker", "receiver", "dongle", "bluetooth",
];

/// Captions telling devices of one kind apart, from their names (in the strip's order): up to 3
/// letters of the first word that says something, 4 when two would be alike, else a number.
pub fn captions(names: &[&str]) -> Vec<String> {
    let words: Vec<Vec<String>> = names
        .iter()
        .map(|n| {
            let all: Vec<String> = n.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_uppercase).collect();
            let told: Vec<String> = all.iter().filter(|w| !PLAIN_WORDS.contains(&w.to_lowercase().as_str())).cloned().collect();
            if told.is_empty() { all } else { told }
        })
        .collect();
    // Words every one of them has don't tell them apart.
    let own: Vec<Vec<String>> = words
        .iter()
        .map(|w| {
            let own: Vec<String> = w.iter().filter(|x| !words.iter().all(|o| o.contains(x))).cloned().collect();
            if own.is_empty() { w.clone() } else { own }
        })
        .collect();
    let mut out: Vec<String> = own.iter().map(|w| w.first().map(|f| f.chars().take(3).collect()).unwrap_or_default()).collect();
    let alike = |list: &[String]| -> Vec<usize> { (0..list.len()).filter(|&i| list[i].is_empty() || list.iter().filter(|c| **c == list[i]).count() > 1).collect() };
    for i in alike(&out) {
        out[i] = own[i].concat().chars().take(4).collect();
    }
    for (n, i) in alike(&out).into_iter().enumerate() {
        out[i] = (n + 1).to_string();
    }
    out
}

/// Every name chosen with "Rename device": device key -> name.
pub fn names(settings_key: &str) -> HashMap<String, String> {
    inst::open(HKCU, &sub(settings_key, "Names"), false)
        .map(|k| k.values().into_iter().filter(|v| v.1 == 1).filter_map(|(n, _, d)| clean_name(&d).map(|d| (n, d))).collect())
        .unwrap_or_default()
}

/// Saves a name (None or an empty name goes back to the device's own name).
pub fn set_name(settings_key: &str, device_key: &str, name: Option<&str>) -> bool {
    match name.and_then(clean_name) {
        Some(n) => inst::create(HKCU, &sub(settings_key, "Names")).is_some_and(|k| k.set_string(device_key, &n)),
        None => inst::open(HKCU, &sub(settings_key, "Names"), true).is_none_or(|k| {
            k.delete_value(device_key);
            true
        }),
    }
}

pub fn battery_alerts(settings_key: &str, device_key: &str) -> crate::alerts::Preferences {
    if let Some(prefs) = inst::open(HKCU, &sub(settings_key, "BatteryAlerts"), false)
        .and_then(|k| k.get(device_key))
        .and_then(|value| crate::alerts::Preferences::decode(&value))
    {
        return prefs;
    }
    crate::alerts::Preferences { notify: dword(settings_key, "Warn5", device_key) != Some(0), ..Default::default() }
}

pub fn set_battery_alerts(settings_key: &str, device_key: &str, prefs: crate::alerts::Preferences) -> bool {
    inst::create(HKCU, &sub(settings_key, "BatteryAlerts")).is_some_and(|k| k.set_string(device_key, &prefs.encode()))
}

// ---- "Red icon at the warning level" ----------------------------------------------------------

pub fn red_icon(settings_key: &str, device_key: &str) -> bool {
    inst::open(HKCU, &sub(settings_key, "RedIcon"), false).and_then(|k| k.get(device_key)).is_some_and(|v| v != "0x00000000")
}

pub fn set_red_icon(settings_key: &str, device_key: &str, on: bool) -> bool {
    inst::create(HKCU, &sub(settings_key, "RedIcon")).is_some_and(|k| k.set_dword(device_key, on as u32))
}

// ---- Earbuds on the widget ----------------------------------------------------------------------

/// How the widget shows earbuds that report both buds (as a Discord user drew it). In ring style
/// every layout but `Together` is two rings.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum BudsStyle {
    /// One icon and both levels (one ring in ring style).
    #[default]
    Together,
    /// Each bud with its own icon and level.
    Apart,
    /// As `Apart`, with a thin bar under each level.
    Bars,
    /// Both buds as one icon, then a line for each: letter, bar, level.
    Lines,
    /// One icon and only the lower of the two levels (#881).
    Lowest,
}

impl BudsStyle {
    /// In menu order; the index is what is saved.
    pub const ALL: [(BudsStyle, &str); 5] = [
        (BudsStyle::Together, n_("One icon, both levels")),
        (BudsStyle::Apart, n_("Left and right apart")),
        (BudsStyle::Bars, n_("Left and right with battery bars")),
        (BudsStyle::Lines, n_("Two lines with battery bars")),
        (BudsStyle::Lowest, n_("One percentage (the lower one)")),
    ];
}

pub fn buds_style(settings_key: &str, device_key: &str) -> BudsStyle {
    let saved = dword(settings_key, "BudsLayout", device_key).unwrap_or(0);
    BudsStyle::ALL.get(saved as usize).map(|s| s.0).unwrap_or_default()
}

pub fn set_buds_style(settings_key: &str, device_key: &str, style: BudsStyle) -> bool {
    let i = BudsStyle::ALL.iter().position(|s| s.0 == style).unwrap_or(0);
    set_dword(settings_key, "BudsLayout", device_key, i as u32)
}

// ---- What hovering a device shows ----------------------------------------------------------------

/// How the taskbar opens a device's information.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum CardOpen {
    #[default]
    HoverCard,
    HoverTip,
    Nothing,
    Click,
}

impl CardOpen {
    fn from_value(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::HoverCard),
            1 => Some(Self::HoverTip),
            2 => Some(Self::Nothing),
            3 => Some(Self::Click),
            _ => None,
        }
    }

    fn from_legacy(hover: Option<u32>, click: Option<u32>) -> Self {
        // In the old taskbar, a click card suppressed both kinds of hover popup.
        if click == Some(1) || hover == Some(3) {
            Self::Click
        } else {
            hover.and_then(Self::from_value).unwrap_or_default()
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::HoverCard => n_("Card with details"),
            Self::HoverTip => n_("Only the name and level (tooltip)"),
            Self::Nothing => n_("Nothing"),
            Self::Click => n_("Card on click"),
        }
    }

    fn details(self) -> bool {
        matches!(self, Self::HoverCard | Self::Click)
    }
}

fn dword(settings_key: &str, name: &str, device_key: &str) -> Option<u32> {
    let v = inst::open(HKCU, &sub(settings_key, name), false).and_then(|k| k.get(device_key))?;
    u32::from_str_radix(v.trim_start_matches("0x"), 16).ok()
}

fn set_dword(settings_key: &str, name: &str, device_key: &str, v: u32) -> bool {
    inst::create(HKCU, &sub(settings_key, name)).is_some_and(|k| k.set_dword(device_key, v))
}

pub fn card_open(settings_key: &str, device_key: &str) -> CardOpen {
    dword(settings_key, "CardOpen", device_key)
        .and_then(CardOpen::from_value)
        .unwrap_or_else(|| CardOpen::from_legacy(dword(settings_key, "Hover", device_key), dword(settings_key, "CardOnClick", device_key)))
}

pub fn set_card_open(settings_key: &str, device_key: &str, mode: CardOpen) -> bool {
    set_dword(settings_key, "CardOpen", device_key, mode as u32)
}

/// How long the mouse must rest on a device before its card or tooltip opens, in milliseconds.
/// 0 (the default) opens it at once, as before (#1198).
pub const HOVER_DELAYS: [u32; 4] = [0, 300, 500, 1000];

pub fn card_delay(settings_key: &str, device_key: &str) -> u32 {
    dword(settings_key, "CardDelay", device_key)
        .filter(|ms| HOVER_DELAYS.contains(ms))
        .unwrap_or(0)
}

pub fn set_card_delay(settings_key: &str, device_key: &str, ms: u32) -> bool {
    set_dword(settings_key, "CardDelay", device_key, ms)
}

/// What closes a card opened with "Card on click". The second choice is the default: it behaves
/// like Windows 11's Control Center, which stays up while you use its own controls and goes away
/// when you click something else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CardDismiss {
    /// The old behaviour: the card goes away once the mouse leaves it and the strip.
    Away,
    /// The card stays until a click outside it (default).
    #[default]
    OutsideClick,
}

fn dismiss_mode(v: Option<u32>) -> CardDismiss {
    match v {
        Some(0) => CardDismiss::Away,
        _ => CardDismiss::OutsideClick,
    }
}

fn dismiss_value(mode: CardDismiss) -> u32 {
    match mode {
        CardDismiss::Away => 0,
        CardDismiss::OutsideClick => 1,
    }
}

pub fn card_dismiss(settings_key: &str, device_key: &str) -> CardDismiss {
    dismiss_mode(dword(settings_key, "CardDismiss", device_key))
}

pub fn set_card_dismiss(settings_key: &str, device_key: &str, mode: CardDismiss) -> bool {
    set_dword(settings_key, "CardDismiss", device_key, dismiss_value(mode))
}

/// The card shows the battery chart (default on).
pub fn card_chart(settings_key: &str, device_key: &str) -> bool {
    dword(settings_key, "CardChart", device_key) != Some(0)
}

pub fn set_card_chart(settings_key: &str, device_key: &str, on: bool) -> bool {
    set_dword(settings_key, "CardChart", device_key, on as u32)
}

/// The card shows the time left (default on).
pub fn card_time(settings_key: &str, device_key: &str) -> bool {
    dword(settings_key, "CardTime", device_key) != Some(0)
}

pub fn set_card_time(settings_key: &str, device_key: &str, on: bool) -> bool {
    set_dword(settings_key, "CardTime", device_key, on as u32)
}

/// "Battery only": nothing is measured or worked out for the device (no history, statistics,
/// time left or chart), only its level is shown.
pub fn battery_only(settings_key: &str, device_key: &str) -> bool {
    dword(settings_key, "BatteryOnly", device_key).is_some_and(|v| v != 0)
}

pub fn set_battery_only(settings_key: &str, device_key: &str, on: bool) -> bool {
    set_dword(settings_key, "BatteryOnly", device_key, on as u32)
}

/// "Glowing icon": the device's icon on the strip has a soft glow in its own colour.
pub fn glow(settings_key: &str, device_key: &str) -> bool {
    dword(settings_key, "Glow", device_key).is_some_and(|v| v != 0)
}

pub fn set_glow(settings_key: &str, device_key: &str, on: bool) -> bool {
    set_dword(settings_key, "Glow", device_key, on as u32)
}

/// Phones, experimental: a rising level counts as charging (until it falls again), for phones
/// whose charging state BatteryHub cannot read.
pub fn rise_charging(settings_key: &str, device_key: &str) -> bool {
    dword(settings_key, "RiseCharging", device_key).is_some_and(|v| v != 0)
}

pub fn set_rise_charging(settings_key: &str, device_key: &str, on: bool) -> bool {
    set_dword(settings_key, "RiseCharging", device_key, on as u32)
}

// ---- "Icon colour" ---------------------------------------------------------------------------

/// Colour of a device's icon on the taskbar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum IconColor {
    /// The taskbar's text colour (default).
    Taskbar,
    /// The colour of the device's brand (e.g. Razer green), when BatteryHub knows it.
    Brand,
    Rgb(u8, u8, u8),
}

/// Ready-made colours of the "Icon colour" menu.
pub const PRESETS: [(&str, (u8, u8, u8)); 6] = [
    (n_("Green"), (46, 204, 64)),
    (n_("Blue"), (0, 120, 215)),
    (n_("Cyan"), (0, 183, 195)),
    (n_("Purple"), (155, 89, 182)),
    (n_("Pink"), (232, 17, 123)),
    (n_("Orange"), (247, 99, 12)),
];

/// The brand colour of a vendor id, when known.
pub fn brand_rgb(vid: u16) -> Option<(u8, u8, u8)> {
    Some(match vid {
        0x1532 => (68, 214, 44),           // Razer green
        0x046D => (0, 184, 252),           // Logitech G blue
        0x1038 => (255, 82, 0),            // SteelSeries orange
        0x03F0 | 0x0951 => (227, 24, 55),  // HyperX red
        0x1B1C => (236, 232, 26),          // Corsair yellow
        0x0B05 => (255, 0, 41),            // ASUS ROG red
        0x054C => (0, 112, 209),           // PlayStation blue
        0x045E => (16, 124, 16),           // Xbox green
        _ => return None,
    })
}

/// The colour to draw the icon in; None = the taskbar's text colour.
pub fn icon_rgb(c: IconColor, vid: u16) -> Option<(u8, u8, u8)> {
    match c {
        IconColor::Taskbar => None,
        IconColor::Brand => brand_rgb(vid),
        IconColor::Rgb(r, g, b) => Some((r, g, b)),
    }
}

fn encode_color(c: IconColor) -> u32 {
    match c {
        IconColor::Taskbar => 0,
        IconColor::Brand => 1,
        IconColor::Rgb(r, g, b) => 0x0100_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32,
    }
}

fn decode_color(v: u32) -> IconColor {
    match v {
        1 => IconColor::Brand,
        v if v & 0x0100_0000 != 0 => IconColor::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8),
        _ => IconColor::Taskbar,
    }
}

pub fn icon_color(settings_key: &str, device_key: &str) -> IconColor {
    inst::open(HKCU, &sub(settings_key, "IconColor"), false)
        .and_then(|k| k.get(device_key))
        .and_then(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok())
        .map(decode_color)
        .unwrap_or(IconColor::Taskbar)
}

pub fn set_icon_color(settings_key: &str, device_key: &str, c: IconColor) -> bool {
    inst::create(HKCU, &sub(settings_key, "IconColor")).is_some_and(|k| k.set_dword(device_key, encode_color(c)))
}

// ---- defaults for newly recognized devices ----------------------------------------------------

const NEW_DEVICE_DEFAULTS: &str = "NewDeviceDefaults";
pub const NEW_DEVICE_PROFILES: &str = n_("New device defaults");
const INFORMATION_DISPLAY: &str = n_("Information display");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceProfile {
    Default,
    Mouse,
    Keyboard,
    Headset,
}

impl DeviceProfile {
    pub const ALL: [Self; 4] = [Self::Default, Self::Mouse, Self::Keyboard, Self::Headset];

    pub fn for_kind(kind: DeviceKind) -> Self {
        match kind {
            DeviceKind::Mouse => Self::Mouse,
            DeviceKind::Keyboard => Self::Keyboard,
            DeviceKind::Headset | DeviceKind::Earbuds => Self::Headset,
            _ => Self::Default,
        }
    }

    pub fn label(self) -> String {
        let kind = match self {
            Self::Default => return tr("Defaults for all new devices"),
            Self::Mouse => DeviceKind::Mouse,
            Self::Keyboard => DeviceKind::Keyboard,
            Self::Headset => DeviceKind::Headset,
        };
        trf("New {device} defaults", &[("device", &kind.label())])
    }

    fn glyph(self) -> char {
        match self {
            Self::Default => glyph::SETTINGS,
            Self::Mouse => DeviceKind::Mouse.glyph(),
            Self::Keyboard => DeviceKind::Keyboard.glyph(),
            Self::Headset => DeviceKind::Headset.glyph(),
        }
    }

    fn registry_value(self) -> &'static str {
        match self {
            Self::Default => NEW_DEVICE_DEFAULTS,
            Self::Mouse => "NewMouseDefaults",
            Self::Keyboard => "NewKeyboardDefaults",
            Self::Headset => "NewHeadsetDefaults",
        }
    }

    fn stored(self, settings_key: &str) -> Option<NewDeviceDefaults> {
        util::reg_get_string(settings_key, self.registry_value()).and_then(|value| NewDeviceDefaults::decode(&value))
    }

    fn effective(self, settings_key: &str) -> Option<NewDeviceDefaults> {
        self.stored(settings_key).or_else(|| {
            (self != Self::Default).then(|| Self::Default.stored(settings_key)).flatten()
        })
    }

    pub fn current(self, settings_key: &str) -> NewDeviceDefaults {
        self.effective(settings_key).unwrap_or_else(NewDeviceDefaults::built_in)
    }

    /// Editing an inherited profile starts from its effective values. Choosing an already
    /// selected option leaves it following the shared defaults.
    pub fn edit(self, settings_key: &str, action: ProfileAction) -> bool {
        let current = self.current(settings_key);
        if action == ProfileAction::FollowDefault {
            // A switch: off, the profile keeps settings of its own, at first the ones it followed.
            let follows = self != Self::Default && self.stored(settings_key).is_none();
            return if follows { current.save(settings_key, self) } else { self.use_default(settings_key) };
        }
        let mut next = current;
        match action {
            ProfileAction::Display(mode) => next.open = mode,
            ProfileAction::ToggleChart => next.chart = !next.chart,
            ProfileAction::ToggleTime => next.time = !next.time,
            ProfileAction::SetColor(color) => next.color = color,
            ProfileAction::ToggleGlow => next.glow = !next.glow,
            ProfileAction::WarningThreshold(level) => next.threshold = level,
            ProfileAction::ToggleRedIcon => next.red = !next.red,
            _ => return false,
        }
        next == current || next.save(settings_key, self)
    }

    pub fn set_notifications(self, settings_key: &str, prefs: crate::alerts::Preferences) -> bool {
        let current = self.current(settings_key);
        let next = NewDeviceDefaults { notify: prefs.notify, notify_threshold: prefs.notify_threshold, ..current };
        next == current || next.save(settings_key, self)
    }

    /// Ticking a profile saves the device's settings for it; ticking it again, while it still
    /// holds exactly those settings, takes the saved profile away (the kind follows the shared
    /// defaults again, and the shared defaults fall back to the built-in ones).
    pub fn toggle_saved(self, settings_key: &str, defaults: NewDeviceDefaults) -> bool {
        if self.stored(settings_key) == Some(defaults) {
            util::reg_delete_value(settings_key, self.registry_value())
        } else {
            defaults.save(settings_key, self)
        }
    }

    pub fn use_default(self, settings_key: &str) -> bool {
        self != Self::Default
            && (util::reg_get_string(settings_key, self.registry_value()).is_none()
                || util::reg_delete_value(settings_key, self.registry_value()))
    }
}

/// The settings copied from the source device. The icon colour can be a brand preference;
/// rendering resolves it with the receiving device's vendor ID.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NewDeviceDefaults {
    open: CardOpen,
    chart: bool,
    time: bool,
    color: IconColor,
    glow: bool,
    threshold: i32,
    red: bool,
    notify: bool,
    notify_threshold: u32,
}

impl NewDeviceDefaults {
    pub fn from_device(settings_key: &str, key: &str) -> Self {
        let alerts = battery_alerts(settings_key, key);
        Self {
            open: card_open(settings_key, key),
            chart: card_chart(settings_key, key),
            time: card_time(settings_key, key),
            color: icon_color(settings_key, key),
            glow: glow(settings_key, key),
            threshold: threshold(settings_key, key),
            red: red_icon(settings_key, key),
            notify: alerts.notify,
            notify_threshold: alerts.notify_threshold,
        }
    }

    fn encode(self) -> String {
        let values = [
            1, self.open as u32, self.chart.into(), self.time.into(), encode_color(self.color),
            self.glow.into(), self.threshold as u32, self.red.into(), self.notify.into(), self.notify_threshold,
        ];
        values.map(|value| value.to_string()).join("|")
    }

    fn decode(value: &str) -> Option<Self> {
        let fields = value.split('|').collect::<Vec<_>>();
        let ["1", open, chart, time, color, glow, threshold, red, notify, notify_threshold] = fields.as_slice() else { return None };
        let switch = |value: &str| match value {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        };
        let threshold = threshold.parse().ok().filter(|level| THRESHOLDS.contains(level))?;
        let notify_threshold = notify_threshold.parse().ok().filter(|level| *level <= crate::alerts::Preferences::MAX_THRESHOLD)?;
        Some(Self {
            open: CardOpen::from_value(open.parse().ok()?)?,
            chart: switch(chart)?,
            time: switch(time)?,
            color: decode_color(color.parse().ok()?),
            glow: switch(glow)?,
            threshold,
            red: switch(red)?,
            notify: switch(notify)?,
            notify_threshold,
        })
    }

    pub fn save(self, settings_key: &str, profile: DeviceProfile) -> bool {
        util::reg_set_string(settings_key, profile.registry_value(), &self.encode())
    }

    fn built_in() -> Self {
        let alerts = crate::alerts::Preferences::default();
        Self {
            open: CardOpen::default(), chart: true, time: true, color: IconColor::Taskbar, glow: false,
            threshold: DEFAULT_THRESHOLD, red: false, notify: alerts.notify, notify_threshold: alerts.notify_threshold,
        }
    }

    pub fn custom_rgb(self) -> Option<(u8, u8, u8)> {
        match self.color {
            IconColor::Rgb(r, g, b) => Some((r, g, b)),
            _ => None,
        }
    }

    pub fn notifications(self) -> crate::alerts::Preferences {
        crate::alerts::Preferences { notify: self.notify, notify_threshold: self.notify_threshold, vibration: None }
    }

    fn append_summary(self, menu: HMENU) {
        let mode = tr(self.open.label());
        let mode = match self.open {
            CardOpen::HoverCard | CardOpen::HoverTip => format!("{} · {mode}", tr("On hover")),
            _ => mode,
        };
        let color = match self.color {
            IconColor::Taskbar => tr("Taskbar colour"),
            IconColor::Brand => tr("Brand colour"),
            IconColor::Rgb(r, g, b) => PRESETS.iter().find(|(_, rgb)| *rgb == (r, g, b))
                .map_or_else(|| format!("#{r:02X}{g:02X}{b:02X}"), |(label, _)| tr(label)),
        };
        let mark = |on| if on { MF_CHECKED } else { MF_UNCHECKED };
        let rows = [
            (format!("{} · {mode}", tr(INFORMATION_DISPLAY)), MF_UNCHECKED),
            (tr("Battery chart on the card"), mark(self.chart)),
            (tr("Time left on the card"), mark(self.time)),
            (format!("{} · {color}", tr("Icon colour")), MF_UNCHECKED),
            (tr("Glowing icon"), mark(self.glow)),
            (trf("Red warning at or below {level}%", &[("level", &self.threshold.to_string())]), MF_UNCHECKED),
            (tr("Red icon at the warning level"), mark(self.red)),
            (tr("Windows low-battery notification"), mark(self.notify)),
            (format!("{} · {}%", tr("Notification threshold (%)"), self.notify_threshold), MF_UNCHECKED),
        ];
        unsafe {
            for (label, check) in rows {
                let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED | check, 0, &hs(&label));
            }
        }
    }

    fn device_values(self) -> [(&'static str, u32); 7] {
        [
            ("CardOpen", self.open as u32),
            ("CardChart", self.chart.into()),
            ("CardTime", self.time.into()),
            ("IconColor", encode_color(self.color)),
            ("Glow", self.glow.into()),
            ("Thresholds", self.threshold as u32),
            ("RedIcon", self.red.into()),
        ]
    }
}

/// Path of the user's own icon (ICO, PNG, ...) for a device, if one was chosen (#476).
pub fn icon_file(settings_key: &str, device_key: &str) -> Option<String> {
    inst::open(HKCU, &sub(settings_key, "IconFile"), false)
        .and_then(|k| k.get(device_key))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

pub fn set_icon_file(settings_key: &str, device_key: &str, path: &str) -> bool {
    inst::create(HKCU, &sub(settings_key, "IconFile")).is_some_and(|k| k.set_string(device_key, path))
}

pub fn clear_icon_file(settings_key: &str, device_key: &str) -> bool {
    inst::open(HKCU, &sub(settings_key, "IconFile"), true).is_none_or(|k| {
        k.delete_value(device_key);
        true
    })
}

/// Picture behind the card of a device (the hover card), if the user chose one.
pub fn card_bg_file(settings_key: &str, device_key: &str) -> Option<String> {
    inst::open(HKCU, &sub(settings_key, "CardBgFile"), false)
        .and_then(|k| k.get(device_key))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

pub fn set_card_bg_file(settings_key: &str, device_key: &str, path: &str) -> bool {
    inst::create(HKCU, &sub(settings_key, "CardBgFile")).is_some_and(|k| k.set_string(device_key, path))
}

pub fn clear_card_bg_file(settings_key: &str, device_key: &str) -> bool {
    inst::open(HKCU, &sub(settings_key, "CardBgFile"), true).is_none_or(|k| {
        k.delete_value(device_key);
        true
    })
}

/// How much of the card's own colour lies over its picture, in percent (the picture shows
/// through the rest), so the text stays readable.
pub const CARD_BG_DIMS: [u32; 4] = [30, 45, 60, 75];
pub const CARD_BG_DIM_DEFAULT: u32 = 60;

pub fn card_bg_dim(settings_key: &str, device_key: &str) -> u32 {
    dword(settings_key, "CardBgDim", device_key).filter(|v| *v <= 100).unwrap_or(CARD_BG_DIM_DEFAULT)
}

pub fn set_card_bg_dim(settings_key: &str, device_key: &str, percent: u32) -> bool {
    set_dword(settings_key, "CardBgDim", device_key, percent.min(100))
}

// ---- "Show on the taskbar" --------------------------------------------------------------------

/// Keys of the devices hidden from the taskbar.
pub fn hidden(settings_key: &str) -> HashSet<String> {
    inst::open(HKCU, &sub(settings_key, "Hidden"), false)
        .map(|k| k.values().into_iter().filter(|(_, _, d)| d != "0x00000000").map(|(n, _, _)| n).collect())
        .unwrap_or_default()
}

pub fn set_hidden(settings_key: &str, device_key: &str, hide: bool) -> bool {
    if hide {
        inst::create(HKCU, &sub(settings_key, "Hidden")).is_some_and(|k| k.set_dword(device_key, 1))
    } else {
        inst::open(HKCU, &sub(settings_key, "Hidden"), true).is_none_or(|k| {
            k.delete_value(device_key);
            true
        })
    }
}

/// The devices a widget's own settings say are shown (false) or hidden (true), whatever the rest
/// say ("Mirror other widgets" off).
pub fn hidden_overrides(settings_key: &str) -> Vec<(String, bool)> {
    inst::open(HKCU, &sub(settings_key, "Hidden"), false)
        .map(|k| k.values().into_iter().map(|(n, _, d)| (n, d != "0x00000000")).collect())
        .unwrap_or_default()
}

pub fn set_hidden_override(settings_key: &str, device_key: &str, hide: bool) -> bool {
    inst::create(HKCU, &sub(settings_key, "Hidden")).is_some_and(|k| k.set_dword(device_key, hide as u32))
}

// ---- "Keep on the taskbar when disconnected" ----------------------------------------------------

/// Devices that stay on the strip, dimmed with their last level, when they are not there.
pub fn kept(settings_key: &str) -> HashSet<String> {
    inst::open(HKCU, &sub(settings_key, "KeepShown"), false)
        .map(|k| k.values().into_iter().filter(|(_, _, d)| d != "0x00000000").map(|(n, _, _)| n).collect())
        .unwrap_or_default()
}

/// Mice whose DPI the user does not want on their hover card.
pub fn dpi_hidden(settings_key: &str) -> HashSet<String> {
    inst::open(HKCU, &sub(settings_key, "HideDpi"), false)
        .map(|k| k.values().into_iter().filter(|(_, _, d)| d != "0x00000000").map(|(n, _, _)| n).collect())
        .unwrap_or_default()
}

pub fn set_dpi_hidden(settings_key: &str, device_key: &str, hide: bool) -> bool {
    inst::create(HKCU, &sub(settings_key, "HideDpi")).is_some_and(|k| k.set_dword(device_key, u32::from(hide)))
}

pub fn set_kept(settings_key: &str, device_key: &str, keep: bool) -> bool {
    if keep {
        inst::create(HKCU, &sub(settings_key, "KeepShown")).is_some_and(|k| k.set_dword(device_key, 1))
    } else {
        inst::open(HKCU, &sub(settings_key, "KeepShown"), true).is_none_or(|k| {
            k.delete_value(device_key);
            true
        })
    }
}

// ---- order on the taskbar ---------------------------------------------------------------------

/// "Lock device positions" is on (the devices' Move left / right are greyed).
pub static ORDER_LOCKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Per device key: whether "Move left" and "Move right" can do something now.
pub static MOVABLE: std::sync::Mutex<Vec<(String, bool, bool)>> = std::sync::Mutex::new(Vec::new());

/// Device keys in the order the user put them in (dragged on the strip, or "Move left / right").
pub fn order(settings_key: &str) -> Vec<String> {
    let mut v: Vec<(u32, String)> = inst::open(HKCU, &sub(settings_key, "Order"), false)
        .map(|k| k.values().into_iter().filter_map(|(n, _, d)| Some((u32::from_str_radix(d.trim_start_matches("0x"), 16).ok()?, n))).collect())
        .unwrap_or_default();
    v.sort();
    v.into_iter().map(|(_, n)| n).collect()
}

pub fn set_order(settings_key: &str, keys: &[String]) -> bool {
    let path = sub(settings_key, "Order");
    if let Some(k) = inst::open(HKCU, &path, true) {
        for (n, _, _) in k.values() {
            if !keys.contains(&n) {
                k.delete_value(&n);
            }
        }
    }
    inst::create(HKCU, &path).is_some_and(|k| keys.iter().enumerate().all(|(i, key)| k.set_dword(key, i as u32)))
}

/// Sorts `keys` (strip order) by the saved order; keys not saved keep their place after them.
pub fn apply_order(keys: &mut [String], saved: &[String]) {
    keys.sort_by_key(|k| saved.iter().position(|s| s == k).unwrap_or(usize::MAX));
}

/// The saved order after `a` and `b` swapped places: the current strip order first, then the
/// saved devices that are not connected now (they keep their relative order).
pub fn swapped(current: &[String], saved: &[String], a: &str, b: &str) -> Vec<String> {
    let mut v: Vec<String> = current.to_vec();
    if let (Some(i), Some(j)) = (v.iter().position(|k| k == a), v.iter().position(|k| k == b)) {
        v.swap(i, j);
    }
    v.extend(saved.iter().filter(|k| !current.contains(k)).cloned());
    v
}

/// The saved order after `a` moved to the place of `b` (the devices between shift by one): the
/// current strip order first, then the saved devices that are not connected now.
pub fn moved(current: &[String], saved: &[String], a: &str, b: &str) -> Vec<String> {
    let mut v: Vec<String> = current.to_vec();
    if let (Some(i), Some(j)) = (v.iter().position(|k| k == a), v.iter().position(|k| k == b)) {
        let k = v.remove(i);
        v.insert(j, k);
    }
    v.extend(saved.iter().filter(|k| !current.contains(k)).cloned());
    v
}

/// The saved order with devices seen for the first time in front (they keep their order).
pub fn with_new_first(saved: &[String], new: &[String]) -> Vec<String> {
    let fresh: Vec<String> = new.iter().filter(|k| !saved.contains(k)).cloned().collect();
    fresh.into_iter().chain(saved.iter().cloned()).collect()
}

// ---- forgetting devices that are gone ---------------------------------------------------------

/// A device not seen for this long is forgotten: its place, name and settings go (its
/// their measurements stay for history::KEEP_SECS).
pub const FORGET_SECS: u64 = 7 * 24 * 3600;

/// Per-device settings, by subkey (a value per device key).
const DEVICE_SUBKEYS: &[&str] = &[
    "Order",
    "Names",
    "Hidden",
    "KeepShown",
    "Thresholds",
    "Warn5",
    "BatteryAlerts",
    "RedIcon",
    "BudsLayout",
    "IconColor",
    "IconFile",
    "CardBgFile",
    "CardBgDim",
    "CardOpen",
    "Hover",
    "CardOnClick",
    "CardDismiss",
    "CardChart",
    "CardTime",
    "BatteryOnly",
    "RiseCharging",
    "Glow",
    "Merged",
    "Separated",
];

/// Where a join puts by what it moves or overwrites, so that separating brings it back (#818).
fn before_join(settings_key: &str, name: &str) -> String {
    sub(settings_key, &format!("BeforeJoin\\{name}"))
}

fn delete_device_values(settings_key: &str, device_keys: &[impl AsRef<str>]) {
    let copied = inst::open(HKCU, &before_join(settings_key, "Copied"), true);
    for name in DEVICE_SUBKEYS.iter().chain(["Seen", "Known"].iter()) {
        for path in [sub(settings_key, name), before_join(settings_key, name)] {
            if let Some(k) = inst::open(HKCU, &path, true) {
                for key in device_keys {
                    k.delete_value(key.as_ref());
                }
            }
        }
        if let Some(copied) = &copied {
            for key in device_keys {
                copied.delete_value(&format!("{name}|{}", key.as_ref()));
            }
        }
    }
}

/// Deletes every setting BatteryHub keeps for one device (name, order, warning levels, colours,
/// hover, when it was last seen and what it was): "Delete device" in the dashboard.
pub fn forget_device(settings_key: &str, device_key: &str) {
    let keys = connection_keys(&merged_targets(settings_key), device_key);
    delete_device_values(settings_key, &keys);
}

// ---- two connections of one device (#644) ------------------------------------------------------

/// Joined devices: secondary key -> the key that keeps the shared history and settings.
pub fn merged_targets(settings_key: &str) -> HashMap<String, String> {
    inst::open(HKCU, &sub(settings_key, "Merged"), false)
        .map(|k| {
            k.values()
                .into_iter()
                .filter(|v| v.1 == 1)
                .filter_map(|(n, _, d)| {
                    let t = d.trim();
                    (!t.is_empty() && t != n).then(|| (n, t.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Joins `member` into `target`: both connections are then read as one device.
pub fn set_merged(settings_key: &str, member: &str, target: &str) -> bool {
    member != target && inst::create(HKCU, &sub(settings_key, "Merged")).is_some_and(|k| k.set_string(member, target))
}

/// Separates a previously joined connection again.
pub fn clear_merged(settings_key: &str, member: &str) -> bool {
    inst::open(HKCU, &sub(settings_key, "Merged"), true).is_none_or(|k| {
        k.delete_value(member);
        true
    })
}

/// The AJ139 cable was once joined to the receiver by hand. The driver now emits them as one
/// device, so a left-over value only adds a phantom "Separate" entry (and can mix old histories).
fn obsolete_merge(member: &str, target: &str) -> bool {
    member == "ajazz139:a8a4:2255" && target == "ajazz139:a8a5:2255"
}

/// Drops joins that the driver has made unnecessary. Called on every settings refresh; a user who
/// deliberately joins two other connections is never touched.
pub fn forget_obsolete_merges(settings_key: &str) {
    let Some(k) = inst::open(HKCU, &sub(settings_key, "Merged"), true) else {
        return;
    };
    for (name, ty, data) in k.values() {
        if ty == 1 && obsolete_merge(&name, data.trim()) {
            let _ = k.delete_value(&name);
        }
    }
}

/// The key under which readings of `key` belong. Chains and cycles are resolved to one root.
pub fn resolve_merged(map: &HashMap<String, String>, key: &str) -> String {
    let mut cur = key.to_string();
    let mut seen = HashSet::new();
    while let Some(next) = map.get(&cur) {
        if next == &cur || !seen.insert(cur.clone()) {
            break;
        }
        cur = next.clone();
    }
    cur
}

/// Whether `key` takes part in a join: it was joined into another connection, or one was joined
/// into it. The kept device is the one left on the strip, so it needs the "Separate" menu entry.
pub fn is_merged(map: &HashMap<String, String>, key: &str) -> bool {
    map.contains_key(key) || map.values().any(|t| t == key)
}

/// Registry values to delete to separate `key`: itself and every connection joined into it.
pub fn merged_members(map: &HashMap<String, String>, key: &str) -> Vec<String> {
    map.iter().filter(|(member, target)| *member == key || *target == key).map(|(member, _)| member.clone()).collect()
}

/// All connection keys of a physical device, including its kept key.
pub fn connection_keys(map: &HashMap<String, String>, key: &str) -> Vec<String> {
    let root = resolve_merged(map, key);
    let mut keys: Vec<String> = map.keys().filter(|k| **k != root && resolve_merged(map, k) == root).cloned().collect();
    keys.push(root);
    keys
}

/// Invisible per-device mark left after a join is undone. It keeps "Separate" from being offered
/// again on a device that is already apart; it is never shown in the UI.
pub fn mark_separated(settings_key: &str, keys: &[String]) {
    if let Some(k) = inst::create(HKCU, &sub(settings_key, "Separated")) {
        for key in keys {
            let _ = k.set_string(key, "1");
        }
    }
}

pub fn was_separated(settings_key: &str, key: &str) -> bool {
    inst::open(HKCU, &sub(settings_key, "Separated"), false).and_then(|k| k.get(key)).as_deref() == Some("1")
}

pub fn clear_separated(settings_key: &str, key: &str) {
    if let Some(k) = inst::open(HKCU, &sub(settings_key, "Separated"), true) {
        let _ = k.delete_value(key);
    }
}

// ---- one-time offer to join same-named connections ---------------------------------------------

/// Global switch behind the device menu item. On by default; only the offer is switched off, an
/// explicit "Join with another connection" always stays available.
pub fn same_name_prompt(settings_key: &str) -> bool {
    util::reg_get_dword(settings_key, "SameNameJoinPrompt").unwrap_or(1) != 0
}

pub fn set_same_name_prompt(settings_key: &str, on: bool) -> bool {
    inst::create(HKCU, settings_key).is_some_and(|k| k.set_dword("SameNameJoinPrompt", on as u32))
}

/// Stable name of a pair, whatever order the two connections were found in.
pub fn duplicate_pair_key(a: &str, b: &str) -> String {
    if a <= b {
        format!("{a}|{b}")
    } else {
        format!("{b}|{a}")
    }
}

/// The offer is made once per pair and remembered across restarts, including when it was declined.
pub fn duplicate_prompt_asked(settings_key: &str, a: &str, b: &str) -> bool {
    inst::open(HKCU, &sub(settings_key, "SameNameAsked"), false)
        .and_then(|k| k.get(&duplicate_pair_key(a, b)))
        .as_deref()
        == Some("1")
}

pub fn mark_duplicate_prompt_asked(settings_key: &str, a: &str, b: &str) -> bool {
    inst::create(HKCU, &sub(settings_key, "SameNameAsked")).is_some_and(|k| k.set_string(&duplicate_pair_key(a, b), "1"))
}

/// Moves the settings of `from` under `to` (values already on `to` win), preserving their types.
/// Called before set_merged; restore_device_settings undoes it.
pub fn move_device_settings(settings_key: &str, from: &str, to: &str) {
    // Keep each explicit opening mode together when a newer setting meets old hover/click values.
    for key in [from, to] {
        if dword(settings_key, "CardOpen", key).is_none() {
            let hover = dword(settings_key, "Hover", key);
            let click = dword(settings_key, "CardOnClick", key);
            if hover.is_some() || click.is_some() {
                set_card_open(settings_key, key, CardOpen::from_legacy(hover, click));
            }
        }
    }
    // `to`'s status line is overwritten with `from`'s readings while they are one device. Kept from
    // before the first join only.
    if !merged_targets(settings_key).values().any(|t| t == to)
        && let (Some(kept), Some(now)) = (inst::create(HKCU, &before_join(settings_key, "Known")), inst::open(HKCU, &sub(settings_key, "Known"), false))
    {
        let _ = kept.copy_value(&now, to, to);
    }
    for name in DEVICE_SUBKEYS.iter().chain(["Seen", "Known"].iter()) {
        let (Some(dst), Some(src)) = (inst::create(HKCU, &sub(settings_key, name)), inst::open(HKCU, &sub(settings_key, name), false)) else {
            continue;
        };
        if dst.get(to).is_none()
            && dst.copy_value(&src, from, to)
            && let Some(copied) = inst::create(HKCU, &before_join(settings_key, "Copied"))
        {
            let _ = copied.set_string(&format!("{name}|{from}"), to);
        }
        // What `from` was and its name stay: separating shows it as before (#818).
        if !matches!(*name, "Names" | "Known") {
            if let Some(kept) = inst::create(HKCU, &before_join(settings_key, name)) {
                let _ = kept.copy_value(&src, from, from);
            }
            let _ = dst.delete_value(from);
        }
    }
}

/// Separating `member` from `target`: `member` gets its settings back, `target` loses what the join
/// copied onto it (unless changed since) and gets its own status line back.
pub fn restore_device_settings(settings_key: &str, member: &str, target: &str) {
    let copied = inst::open(HKCU, &before_join(settings_key, "Copied"), true);
    for name in DEVICE_SUBKEYS.iter().chain(["Known"].iter()).filter(|n| !matches!(**n, "Merged" | "Separated")) {
        let Some(now) = inst::create(HKCU, &sub(settings_key, name)) else { continue };
        let kept = inst::open(HKCU, &before_join(settings_key, name), true);
        if let Some(kept) = &kept
            && now.copy_value(kept, member, member)
        {
            kept.delete_value(member);
        }
        if let Some(copied) = &copied {
            let value = format!("{name}|{member}");
            if copied.get(&value).as_deref() == Some(target) {
                if now.get(target) == now.get(member) {
                    let _ = now.delete_value(target);
                }
                copied.delete_value(&value);
            }
        }
        if *name == "Known"
            && let Some(kept) = &kept
            && now.copy_value(kept, target, target)
        {
            kept.delete_value(target);
        }
    }
}

/// Binds the old product-wide key to one receiver so its history and settings stay in place.
/// If several receivers were found before a binding existed, the old key remains unassigned.
pub fn uses_legacy_receiver_key(settings_key: &str, legacy_key: &str, instance_key: &str, only_receiver: bool) -> bool {
    let Some(k) = inst::create(HKCU, &sub(settings_key, "ReceiverKeys")) else { return false };
    if let Some(bound) = k.get(legacy_key) {
        return bound == instance_key;
    }
    let binding = if only_receiver { instance_key } else { "multiple" };
    k.set_string(legacy_key, binding) && only_receiver
}

fn seen_times(settings_key: &str) -> HashMap<String, u64> {
    inst::open(HKCU, &sub(settings_key, "Seen"), false)
        .map(|k| k.values().into_iter().filter_map(|(n, _, d)| Some((n, u32::from_str_radix(d.trim_start_matches("0x"), 16).ok()? as u64))).collect())
        .unwrap_or_default()
}

/// Every device seen so far: device key -> its last status line (dashboard::encode_status).
pub fn known(settings_key: &str) -> Vec<(String, String)> {
    inst::open(HKCU, &sub(settings_key, "Known"), false)
        .map(|k| k.values().into_iter().filter(|v| v.1 == 1).map(|(n, _, d)| (n, d)).collect())
        .unwrap_or_default()
}

/// Saves a device's status line for the dashboard's list of known devices.
pub fn set_known(settings_key: &str, device_key: &str, line: &str) -> bool {
    inst::create(HKCU, &sub(settings_key, "Known")).is_some_and(|k| k.set_string(device_key, line))
}

/// Dates a device on its first result in this process. Registry evidence from older versions
/// also counts, including devices that never received a Seen value. After forgetting, the
/// same key is eligible again because cleanup removes both the date and its preferences.
pub fn register_device(settings_key: &str, key: &str, kind: DeviceKind, now: u64, has_history: bool) -> bool {
    let mark = || set_dword(settings_key, "Seen", key, now as u32);
    if dword(settings_key, "Seen", key).is_some() {
        return mark();
    }
    let settings_exist = || {
        DEVICE_SUBKEYS.iter().copied().chain(["Known"]).any(|name| {
            inst::open(HKCU, &sub(settings_key, name), false).is_some_and(|k| k.get(key).is_some())
        })
    };
    let defaults = DeviceProfile::for_kind(kind).effective(settings_key)
        .filter(|_| !has_history && !settings_exist());
    let Some(defaults) = defaults else { return mark() };

    let values = defaults.device_values();
    let alerts = defaults.notifications();
    if values.into_iter().all(|(name, value)| set_dword(settings_key, name, key, value))
        && set_battery_alerts(settings_key, key, alerts)
        && mark()
    {
        return true;
    }
    // Leave a failed first registration retryable. No previous preferences exist for this key.
    for name in values.map(|(name, _)| name).into_iter().chain(["BatteryAlerts"]) {
        if let Some(k) = inst::open(HKCU, &sub(settings_key, name), true) {
            k.delete_value(key);
        }
    }
    false
}

/// Remembers that these devices were connected at `now` (Unix time, UTC).
pub fn mark_seen(settings_key: &str, keys: &[String], now: u64) -> bool {
    inst::create(HKCU, &sub(settings_key, "Seen")).is_some_and(|k| keys.iter().all(|key| k.set_dword(key, now as u32)))
}

/// The keys to forget, going by `seen` (when each was last read). A joined connection is read under
/// its target's key (#644), so it is never dated itself: it stays and goes with its target.
fn expired(seen: &HashMap<String, u64>, merged: &HashMap<String, String>, now: u64) -> Vec<String> {
    let old = |key: &str| seen.get(key).is_some_and(|t| now.saturating_sub(*t) > FORGET_SECS);
    seen.keys()
        .chain(merged.keys().filter(|m| !seen.contains_key(*m)))
        .filter(|k| old(&resolve_merged(merged, k)))
        .cloned()
        .collect()
}

/// Forgets every device last seen more than FORGET_SECS before `now`; returns their keys. A device
/// with settings but no date yet (saved by an older version) is dated `now`.
pub fn forget_unseen(settings_key: &str, now: u64) -> Vec<String> {
    let seen = seen_times(settings_key);
    let mut known: HashSet<String> = HashSet::new();
    // Earlier versions could leave Known behind after deleting the last-seen date.
    for name in DEVICE_SUBKEYS.iter().copied().chain(["Known"]) {
        if let Some(k) = inst::open(HKCU, &sub(settings_key, name), false) {
            // The add-ons' readings keep their place: they are never dated, so never forgotten.
            known.extend(k.values().into_iter().map(|v| v.0).filter(|k| !k.starts_with(crate::device::READING_PREFIX)));
        }
    }
    let undated: Vec<String> = known.into_iter().filter(|k| !seen.contains_key(k)).collect();
    if !undated.is_empty() {
        mark_seen(settings_key, &undated, now);
    }
    let merged = merged_targets(settings_key);
    let kept_roots: HashSet<_> = kept(settings_key).iter().map(|k| resolve_merged(&merged, k)).collect();
    let mut gone = expired(&seen, &merged, now);
    gone.retain(|k| !kept_roots.contains(&resolve_merged(&merged, k)));
    if gone.is_empty() {
        return gone;
    }
    delete_device_values(settings_key, &gone);
    gone
}

// ---- menus -------------------------------------------------------------------------------------

/// Menu ids: BASE + device index * STRIDE + one of the item offsets below.
pub const MENU_BASE: usize = 1000;
const STRIDE: usize = 80;
/// Ids of the dynamic "Join with..." submenu: BASE + device index * MERGE_STRIDE + target index.
/// Kept far above the device ids so a menu command can never be mistaken for a device action.
pub const MERGE_ID_BASE: usize = 10000;
pub const MERGE_STRIDE: usize = 64;
const ITEM_DASHBOARD: usize = 0;
const ITEM_KEEP: usize = 47;
const ITEM_HISTORY: usize = 1;
const ITEM_STATS: usize = 2;
const ITEM_RENAME: usize = 3;
const ITEM_RESET_NAME: usize = 4;
const ITEM_BATTERY_ALERTS: usize = 5;
const ITEM_SHOW: usize = 6;
const ITEM_RED_ICON: usize = 7;
const ITEM_THRESHOLD: usize = 8; // + index into THRESHOLDS
const ITEM_MOVE_BACK: usize = 20;
const ITEM_MOVE_ON: usize = 21;
const ITEM_RESET_HISTORY: usize = 22;
const ITEM_COLOR_TASKBAR: usize = 23;
const ITEM_COLOR_BRAND: usize = 24;
const ITEM_COLOR_CUSTOM: usize = 25;
const ITEM_COLOR_PRESET: usize = 26; // + index into PRESETS
const ITEM_HOVER_CARD: usize = 32;
const ITEM_HOVER_TIP: usize = 33;
const ITEM_HOVER_OFF: usize = 34;
const ITEM_CARD_ON_CLICK: usize = 40;
const ITEM_CARD_DISMISS_AWAY: usize = 44;
const ITEM_CARD_DISMISS_CLICK: usize = 45;
const ITEM_SAME_NAME_PROMPT: usize = 46;
const ITEM_UNMERGE: usize = 41;
const ITEM_CUSTOM_ICON: usize = 42;
const ITEM_RESET_ICON: usize = 43;
const ITEM_CARD_CHART: usize = 35;
const ITEM_CARD_TIME: usize = 36;
const ITEM_BATTERY_ONLY: usize = 37;
const ITEM_RISE_CHARGING: usize = 38;
const ITEM_GLOW: usize = 39;
const ITEM_BUDS: usize = 48; // + index into BudsStyle::ALL
const ITEM_CONFIGURE: usize = 53;
const ITEM_CARD_BG: usize = 55;
const ITEM_RESET_CARD_BG: usize = 56;
const ITEM_CARD_BG_DIM: usize = 57; // + index into CARD_BG_DIMS
const ITEM_SAVE_PROFILE_FIRST: usize = 15;
const ITEM_DPI: usize = 63;
const ITEM_CARD_DELAY: usize = 64; // + index into HOVER_DELAYS
const ITEM_SETTINGS: usize = 69;
const _: () = assert!(ITEM_CARD_BG_DIM + CARD_BG_DIMS.len() <= ITEM_DPI && ITEM_DPI < STRIDE);
const _: () = assert!(ITEM_COLOR_PRESET + PRESETS.len() <= ITEM_HOVER_CARD && ITEM_BATTERY_ONLY < STRIDE && ITEM_KEEP < STRIDE);
const _: () = assert!(ITEM_THRESHOLD + THRESHOLDS.len() <= ITEM_SAVE_PROFILE_FIRST && ITEM_SAVE_PROFILE_FIRST + DeviceProfile::ALL.len() <= ITEM_MOVE_BACK && ITEM_RESET_HISTORY < STRIDE);
const _: () = assert!(ITEM_RESET_ICON < STRIDE);
const _: () = assert!(ITEM_BUDS + BudsStyle::ALL.len() <= ITEM_CONFIGURE && ITEM_CONFIGURE < STRIDE);
const _: () = assert!(ITEM_CARD_DISMISS_CLICK < STRIDE && ITEM_SAME_NAME_PROMPT < STRIDE);
const _: () = assert!(ITEM_CARD_BG_DIM + CARD_BG_DIMS.len() <= ITEM_CARD_DELAY && ITEM_CARD_DELAY + HOVER_DELAYS.len() <= STRIDE);

const PROFILE_MENU_BASE: usize = 400;
const PROFILE_FOLLOW_DEFAULT: usize = 0;
const _: () = assert!(PROFILE_MENU_BASE + STRIDE * DeviceProfile::ALL.len() <= MENU_BASE);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProfileAction {
    FollowDefault,
    Display(CardOpen),
    ToggleChart,
    ToggleTime,
    SetColor(IconColor),
    ChooseColor,
    ToggleGlow,
    WarningThreshold(i32),
    ToggleRedIcon,
    BatteryAlerts,
}

pub fn decode_profile_menu_id(id: usize) -> Option<(DeviceProfile, ProfileAction)> {
    let relative = id.checked_sub(PROFILE_MENU_BASE)?;
    let profile = *DeviceProfile::ALL.get(relative / STRIDE)?;
    let item = relative % STRIDE;
    let action = if item == PROFILE_FOLLOW_DEFAULT && profile != DeviceProfile::Default {
        ProfileAction::FollowDefault
    } else {
        match decode_menu_id(MENU_BASE + item)?.1 {
            DeviceAction::CardOpen(mode) => ProfileAction::Display(mode),
            DeviceAction::ToggleCardChart => ProfileAction::ToggleChart,
            DeviceAction::ToggleCardTime => ProfileAction::ToggleTime,
            DeviceAction::IconColor(color) => ProfileAction::SetColor(color),
            DeviceAction::CustomColor => ProfileAction::ChooseColor,
            DeviceAction::ToggleGlow => ProfileAction::ToggleGlow,
            DeviceAction::Threshold(level) => ProfileAction::WarningThreshold(level),
            DeviceAction::ToggleRedIcon => ProfileAction::ToggleRedIcon,
            DeviceAction::BatteryAlerts => ProfileAction::BatteryAlerts,
            _ => return None,
        }
    };
    Some((profile, action))
}

/// What a device menu item asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DeviceAction {
    /// Keep it on the taskbar when it disconnects, or stop doing so.
    ToggleKeep,
    ToggleDpi,
    /// Open the dashboard on a tab (0 overview, 1 history, 2 statistics).
    /// Open the dashboard on the requested tab.
    Dashboard(u8),
    Rename,
    ResetName,
    BatteryAlerts,
    ToggleRedIcon,
    /// Icon colour; CustomColor asks for one first.
    IconColor(IconColor),
    CustomColor,
    ToggleShown,
    CardOpen(CardOpen),
    SaveProfile(DeviceProfile),
    /// Pick what closes a card opened by a click.
    CardDismiss(CardDismiss),
    ToggleCardChart,
    ToggleCardTime,
    /// How long the mouse must rest before an "On hover" card or tooltip opens, in milliseconds.
    CardDelay(u32),
    ToggleBatteryOnly,
    ToggleRiseCharging,
    ToggleGlow,
    /// How the widget shows earbuds.
    Buds(BudsStyle),
    /// Stop treating this connection as part of another device (#644).
    Unmerge,
    /// Turn the one-time offer to join same-named connections on / off (global).
    ToggleSameNamePrompt,
    /// Choose an ICO / PNG file as this device's icon (#476).
    CustomIcon,
    /// Go back to the built-in icon (#476).
    ResetIcon,
    /// Choose a picture for the background of this device's card.
    CardBackground,
    /// Go back to the plain card background.
    ResetCardBackground,
    /// How strongly the card's colour covers its picture (percent).
    CardBgDim(u32),
    Threshold(i32),
    /// One place to the left (up on a vertical taskbar), or to the right (down).
    Move(bool),
    /// Delete every measurement of the device (after a warning).
    ResetHistory,
}

fn checked(on: bool) -> MENU_ITEM_FLAGS {
    if on { MF_CHECKED } else { MF_UNCHECKED }
}

fn attach_submenu(menu: HMENU, sub: HMENU, label: &str, icons: &mut MenuIcons, glyph: char) {
    unsafe {
        let pos = GetMenuItemCount(Some(menu));
        let _ = AppendMenuW(menu, MF_STRING | MF_POPUP, sub.0 as usize, &hs(label));
        icons.set(menu, pos as u32, true, glyph);
    }
}

fn checkbox(menu: HMENU, id: usize, label: &str, enabled: bool, icons: &mut MenuIcons, glyph: char) {
    unsafe { let _ = AppendMenuW(menu, MF_STRING | checked(enabled), id, &hs(label)); }
    icons.set(menu, id as u32, false, glyph);
}

fn append_card_choices(
    info: HMENU, id: &impl Fn(usize) -> usize, mode: CardOpen, delay: Option<u32>, details: Option<(bool, bool)>, icons: &mut MenuIcons,
) {
    unsafe {
        if let Ok(hover) = CreatePopupMenu() {
            for (item, choice) in [(ITEM_HOVER_CARD, CardOpen::HoverCard), (ITEM_HOVER_TIP, CardOpen::HoverTip)] {
                let _ = AppendMenuW(hover, MF_STRING | checked(mode == choice), id(item), &hs(&tr(choice.label())));
            }
            let selected = matches!(mode, CardOpen::HoverCard | CardOpen::HoverTip);
            let _ = AppendMenuW(info, MF_STRING | MF_POPUP | checked(selected), hover.0 as usize, &hs(&tr("On hover")));
        }
        // Next to "On hover", which is the only choice it applies to (#1198).
        if let Some(ms) = delay.filter(|_| matches!(mode, CardOpen::HoverCard | CardOpen::HoverTip)) {
            append_card_delays(info, id, ms, icons);
        }
        for (item, choice) in [(ITEM_CARD_ON_CLICK, CardOpen::Click), (ITEM_HOVER_OFF, CardOpen::Nothing)] {
            let _ = AppendMenuW(info, MF_STRING | checked(mode == choice), id(item), &hs(&tr(choice.label())));
        }
        if mode.details() && let Some((chart, time)) = details {
            let _ = AppendMenuW(info, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
            checkbox(info, id(ITEM_CARD_CHART), &tr("Battery chart on the card"), chart, icons, glyph::STATISTICS);
            checkbox(info, id(ITEM_CARD_TIME), &tr("Time left on the card"), time, icons, glyph::CLOCK);
        }
    }
}

/// "Hover delay": how long the mouse must rest on a device before its card or tooltip opens
/// (#1198). Only "On hover" waits: a card opened by a click opens at once.
fn append_card_delays(info: HMENU, id: &impl Fn(usize) -> usize, current: u32, icons: &mut MenuIcons) {
    unsafe {
        let Ok(delays) = CreatePopupMenu() else { return };
        for (index, ms) in HOVER_DELAYS.iter().enumerate() {
            let label = match *ms {
                0 => tr("Instant"),
                ms if ms % 1000 == 0 => format!("{} s", ms / 1000),
                ms => format!("{ms} ms"),
            };
            let _ = AppendMenuW(delays, MF_STRING | checked(*ms == current), id(ITEM_CARD_DELAY + index), &hs(&label));
        }
        attach_submenu(info, delays, &tr("Hover delay"), icons, glyph::CLOCK);
    }
}

fn append_icon_colours(menu: HMENU, id: &impl Fn(usize) -> usize, current: IconColor, brand_available: bool, icons: &mut MenuIcons) {
    unsafe {
        let Ok(colors) = CreatePopupMenu() else { return };
        let current = if current == IconColor::Brand && !brand_available { IconColor::Taskbar } else { current };
        let brand = if brand_available { MF_ENABLED } else { MF_GRAYED };
        let _ = AppendMenuW(colors, MF_STRING | checked(current == IconColor::Taskbar), id(ITEM_COLOR_TASKBAR), &hs(&tr("Taskbar colour")));
        let _ = AppendMenuW(colors, MF_STRING | brand | checked(current == IconColor::Brand), id(ITEM_COLOR_BRAND), &hs(&tr("Brand colour")));
        let _ = AppendMenuW(colors, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
        let mut preset = false;
        for (j, (name, (r, g, b))) in PRESETS.iter().enumerate() {
            let on = current == IconColor::Rgb(*r, *g, *b);
            preset |= on;
            let _ = AppendMenuW(colors, MF_STRING | checked(on), id(ITEM_COLOR_PRESET + j), &hs(&tr(name)));
        }
        let _ = AppendMenuW(colors, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
        let own = matches!(current, IconColor::Rgb(..)) && !preset;
        let _ = AppendMenuW(colors, MF_STRING | checked(own), id(ITEM_COLOR_CUSTOM), &hs(&tr("Custom colour...")));
        attach_submenu(menu, colors, &tr("Icon colour"), icons, glyph::COLOR);
    }
}

fn append_warning_levels(menu: HMENU, id: &impl Fn(usize) -> usize, current: i32, icons: &mut MenuIcons) {
    unsafe {
        let Ok(levels) = CreatePopupMenu() else { return };
        for (j, t) in THRESHOLDS.iter().enumerate() {
            let def = if *t == DEFAULT_THRESHOLD { format!("  ({})", tr("default")) } else { String::new() };
            let _ = AppendMenuW(levels, MF_STRING | checked(*t == current), id(ITEM_THRESHOLD + j), &hs(&format!("{t}%{def}")));
        }
        let label = trf("Red warning at or below {level}%", &[("level", &current.to_string())]);
        attach_submenu(menu, levels, &label, icons, glyph::WARNING);
    }
}

/// Settings for the four new-device defaults, with the same controls as the device menus.
pub fn append_device_profiles(menu: HMENU, settings_key: &str, icons: &mut MenuIcons) {
    unsafe {
        let Ok(profiles) = CreatePopupMenu() else { return };
        for (index, profile) in DeviceProfile::ALL.into_iter().enumerate() {
            let Ok(details) = CreatePopupMenu() else { continue };
            let id = |item| PROFILE_MENU_BASE + index * STRIDE + item;
            let values = profile.current(settings_key);
            if profile != DeviceProfile::Default {
                checkbox(details, id(PROFILE_FOLLOW_DEFAULT), &tr("Follow the defaults for all new devices"),
                         profile.stored(settings_key).is_none(), icons, glyph::SYNC);
                let _ = AppendMenuW(details, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
            }
            if let Ok(info) = CreatePopupMenu() {
                append_card_choices(info, &id, values.open, None, Some((values.chart, values.time)), icons);
                MenuIcons::check_or_icon(info);
                attach_submenu(details, info, &tr(INFORMATION_DISPLAY), icons, glyph::INFO);
            }
            append_icon_colours(details, &id, values.color, true, icons);
            checkbox(details, id(ITEM_GLOW), &tr("Glowing icon"), values.glow, icons, glyph::GLOW);
            append_warning_levels(details, &id, values.threshold, icons);
            checkbox(details, id(ITEM_RED_ICON), &tr("Red icon at the warning level"), values.red, icons, glyph::WARNING);
            let alerts = format!("{}  ·  {}%", tr("Battery alerts..."), values.notify_threshold);
            checkbox(details, id(ITEM_BATTERY_ALERTS), &alerts, values.notify, icons, glyph::BELL);
            MenuIcons::check_or_icon(details);
            attach_submenu(profiles, details, &profile.label(), icons, profile.glyph());
        }
        attach_submenu(menu, profiles, &tr(NEW_DEVICE_PROFILES), icons, glyph::SETTINGS);
    }
}

/// Appends one submenu per device ("Name (32%, on battery)") with device actions and the settings that can be inherited.
/// `renamed` holds the keys that have a name of the user's. Returns the values shown in each save preview.
pub fn append_device_menus(
    menu: HMENU,
    devices: &[DeviceStatus],
    off: &[DeviceStatus],
    settings_key: &str,
    renamed: &HashSet<String>,
    hidden: &HashSet<String>,
    vertical: bool,
    icons: &mut MenuIcons,
) -> Vec<Option<NewDeviceDefaults>> {
    let mut previews = vec![None; devices.len()];
    unsafe {
        for (i, d) in devices.iter().enumerate() {
            let Ok(sub) = CreatePopupMenu() else { continue };
            MenuIcons::check_or_icon(sub);
            let id = |item: usize| MENU_BASE + i * STRIDE + item;
            // An add-on's reading has no battery to set anything of.
            let sys = d.is_system();
            // They come last: a section of their own.
            if sys && (i == 0 || !devices[i - 1].is_system()) {
                if i > 0 {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                }
                let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, &hs(&tr("Widgets")));
            }
            let state = if sys { d.level() } else { d.charge_text() };
            let mut reading = crate::ui::MenuReading::new(d, if sys { 0 } else { threshold(settings_key, &d.key) });
            let _ = AppendMenuW(sub, MF_STRING | MF_GRAYED, 0, &hs(&format!("{} - {state}", d.name)));
            icons.reading(sub, 0, reading.clone());
            let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
            let only = battery_only(settings_key, &d.key);
            for (item, label, g) in [
                (ITEM_DASHBOARD, n_("Dashboard..."), glyph::DASHBOARD),
                (ITEM_HISTORY, n_("Battery history"), glyph::HISTORY),
                (ITEM_STATS, n_("Statistics"), glyph::STATISTICS),
            ]
            .into_iter()
            .filter(|_| !sys)
            {
                let grey = if only && item != ITEM_DASHBOARD { MF_GRAYED } else { MF_ENABLED };
                let _ = AppendMenuW(sub, MF_STRING | grey, id(item), &hs(&tr(label)));
                icons.set(sub, id(item) as u32, false, g);
            }
            if d.live_mouse_dpi().is_some()
                || (d.has_live_state() && d.kind == DeviceKind::Mouse && crate::drivers::mouse::mouse_profile(d, false).dpi.is_some())
                || crate::dashboard::keyboard_configurable(d)
            {
                let _ = AppendMenuW(sub, MF_STRING, id(ITEM_CONFIGURE), &hs(&tr("Configure")));
                icons.set(sub, id(ITEM_CONFIGURE) as u32, false, glyph::SETTINGS);
            }
            if !sys {
                let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
            }
            let _ = AppendMenuW(sub, MF_STRING, id(ITEM_RENAME), &hs(&tr("Rename device...")));
            icons.set(sub, id(ITEM_RENAME) as u32, false, glyph::RENAME);
            if renamed.contains(&d.key) {
                let _ = AppendMenuW(sub, MF_STRING, id(ITEM_RESET_NAME), &hs(&tr("Use the device's own name")));
                icons.set(sub, id(ITEM_RESET_NAME) as u32, false, glyph::RESET);
            }
            // The user's own icon overrides the built-in one (#476).
            let _ = AppendMenuW(sub, MF_STRING, id(ITEM_CUSTOM_ICON), &hs(&tr("Custom icon...")));
            icons.set(sub, id(ITEM_CUSTOM_ICON) as u32, false, glyph::PICTURE);
            // Always show the reset entry, so it is easy to find after setting a custom icon; it is
            // clickable only while an icon of the user's is actually saved.
            let has_custom = icon_file(settings_key, &d.key).is_some();
            let _ = AppendMenuW(
                sub,
                MF_STRING | if has_custom { MF_ENABLED } else { MF_GRAYED },
                id(ITEM_RESET_ICON),
                &hs(&tr("Use the built-in icon")),
            );
            icons.set(sub, id(ITEM_RESET_ICON) as u32, false, glyph::RESET);
            // A picture behind the card of the device; the card's colour stays over it, so the text
            // keeps reading well. The reset entry and the dimming choice need a picture.
            let has_bg = card_bg_file(settings_key, &d.key).is_some();
            let _ = AppendMenuW(sub, MF_STRING, id(ITEM_CARD_BG), &hs(&tr("Card background...")));
            icons.set(sub, id(ITEM_CARD_BG) as u32, false, glyph::PICTURE);
            let _ = AppendMenuW(
                sub,
                MF_STRING | if has_bg { MF_ENABLED } else { MF_GRAYED },
                id(ITEM_RESET_CARD_BG),
                &hs(&tr("Use the plain card background")),
            );
            icons.set(sub, id(ITEM_RESET_CARD_BG) as u32, false, glyph::RESET);
            if has_bg && let Ok(dims) = CreatePopupMenu() {
                let current = card_bg_dim(settings_key, &d.key);
                for (j, percent) in CARD_BG_DIMS.iter().enumerate() {
                    let check = if *percent == current { MF_CHECKED } else { MF_UNCHECKED };
                    let _ = AppendMenuW(dims, MF_STRING | check, id(ITEM_CARD_BG_DIM + j), &hs(&format!("{percent} %")));
                }
                let n = windows::Win32::UI::WindowsAndMessaging::GetMenuItemCount(Some(sub));
                let _ = AppendMenuW(sub, MF_STRING | MF_POPUP, dims.0 as usize, &hs(&tr("Card colour over the picture")));
                icons.set(sub, n as u32, true, glyph::PICTURE);
            }
            let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
            if d.kind == DeviceKind::Earbuds
                && d.buds.is_some()
                && let Ok(layouts) = CreatePopupMenu()
            {
                let current = buds_style(settings_key, &d.key);
                for (j, (style, label)) in BudsStyle::ALL.iter().enumerate() {
                    let check = if *style == current { MF_CHECKED } else { MF_UNCHECKED };
                    let _ = AppendMenuW(layouts, MF_STRING | check, id(ITEM_BUDS + j), &hs(&tr(label)));
                }
                let n = windows::Win32::UI::WindowsAndMessaging::GetMenuItemCount(Some(sub));
                let _ = AppendMenuW(sub, MF_STRING | MF_POPUP, layouts.0 as usize, &hs(&tr("Earbuds battery layout")));
                icons.set(sub, n as u32, true, crate::ui::glyph::EARBUDS);
            }
            let shown = !hidden.contains(&d.key);
            let check = if shown { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(sub, MF_STRING | check, id(ITEM_SHOW), &hs(&tr("Show on the taskbar")));
            icons.set(sub, id(ITEM_SHOW) as u32, false, glyph::VIEW);
            if d.dpi.is_some() || dpi_hidden(settings_key).contains(&d.key) {
                checkbox(sub, id(ITEM_DPI), &tr("Show DPI on the hover card"), !dpi_hidden(settings_key).contains(&d.key), icons, glyph::TOUCH);
            }
            if !sys {
                let check = if kept(settings_key).contains(&d.key) { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(sub, MF_STRING | check, id(ITEM_KEEP), &hs(&tr("Keep on the taskbar when disconnected")));
                icons.set(sub, id(ITEM_KEEP) as u32, false, glyph::PIN);
                // Global switch for the one-time offer. It lives here so it is right where the user
                // can also join the two connections by hand.
                let check = if same_name_prompt(settings_key) { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(
                    sub,
                    MF_STRING | check,
                    id(ITEM_SAME_NAME_PROMPT),
                    &hs(&tr("Ask to join devices with the same name")),
                );
                icons.set(sub, id(ITEM_SAME_NAME_PROMPT) as u32, false, glyph::SYNC);
                // Two connections of one physical device read as one (#644).
                let merged = merged_targets(settings_key);
                // A device already joined can only be separated, not joined again (nor joined into).
                // `off`: connections not there now (a receiver and Bluetooth are never on together,
                // #818); their ids follow the connected ones.
                let all: Vec<&DeviceStatus> = devices.iter().chain(off).take(MERGE_STRIDE).collect();
                let targets: Vec<usize> = (0..all.len()).filter(|&j| j != i && !all[j].is_system() && !is_merged(&merged, &all[j].key)).collect();
                if !targets.is_empty() && !is_merged(&merged, &d.key) {
                    if let Ok(join) = CreatePopupMenu() {
                        for j in targets {
                            let other = all[j];
                            let gone = if j < devices.len() { String::new() } else { format!(", {}", tr("Disconnected")) };
                            let label = format!("{} ({}{gone})", other.name, tr(&other.via));
                            let _ = AppendMenuW(join, MF_STRING, MERGE_ID_BASE + i * MERGE_STRIDE + j, &hs(&label));
                        }
                        let n = windows::Win32::UI::WindowsAndMessaging::GetMenuItemCount(Some(sub));
                        let _ = AppendMenuW(sub, MF_STRING | MF_POPUP, join.0 as usize, &hs(&tr("Join with another connection")));
                        icons.set(sub, n as u32, true, glyph::SYNC);
                    }
                }
                if is_merged(&merged, &d.key) && !was_separated(settings_key, &d.key) {
                    let _ = AppendMenuW(sub, MF_STRING, id(ITEM_UNMERGE), &hs(&tr("Separate the connections again")));
                    icons.set(sub, id(ITEM_UNMERGE) as u32, false, glyph::RESET);
                }
            }
            // No icon here on purpose: ModernMenu draws a check mark for checked items and the
            // item's glyph for unchecked ones. A CHECK glyph would show a tick in both states.
            if !sys {
                let check = if only { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(sub, MF_STRING | check, id(ITEM_BATTERY_ONLY), &hs(&tr("Battery only (no history, statistics or forecast)")));
                icons.set(sub, id(ITEM_BATTERY_ONLY) as u32, false, glyph::STATISTICS);
            }
            // Phones only: their charging state is often unknown.
            if d.kind == DeviceKind::Phone {
                let check = if rise_charging(settings_key, &d.key) { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(sub, MF_STRING | check, id(ITEM_RISE_CHARGING), &hs(&tr("Rising level means charging (experimental)")));
                icons.set(sub, id(ITEM_RISE_CHARGING) as u32, false, glyph::REFRESH);
            }
            // Place on the strip (the devices can also be dragged there).
            let (back, on) = if vertical {
                ((n_("Move up"), glyph::UP), (n_("Move down"), glyph::DOWN))
            } else {
                ((n_("Move left"), glyph::LEFT), (n_("Move right"), glyph::RIGHT))
            };
            // Not while "Lock device positions" is on.
            let free = !ORDER_LOCKED.load(std::sync::atomic::Ordering::Relaxed);
            // The taskbar program knows: within its widget, or the whole widget past the next one.
            let same = |j: usize| devices.get(j).is_some_and(|o| o.is_system() == sys);
            let known = MOVABLE.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|m| m.0 == d.key).map(|m| (m.1, m.2));
            let (can_back, can_on) = known.unwrap_or((free && i > 0 && same(i - 1), free && same(i + 1)));
            for (item, (label, g), enabled) in [(ITEM_MOVE_BACK, back, can_back), (ITEM_MOVE_ON, on, can_on)] {
                let _ = AppendMenuW(sub, MF_STRING | if enabled { MF_ENABLED } else { MF_GRAYED }, id(item), &hs(&tr(label)));
                icons.set(sub, id(item) as u32, false, g);
            }
            if !sys {
                let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                let _ = AppendMenuW(sub, MF_STRING, id(ITEM_RESET_HISTORY), &hs(&tr("Reset measurements...")));
                icons.set(sub, id(ITEM_RESET_HISTORY) as u32, false, glyph::DELETE);
            }

            // Options a new device can inherit, in the same order as the save preview.
            let _ = AppendMenuW(sub, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
            if let Ok(info) = CreatePopupMenu() {
                let mode = card_open(settings_key, &d.key);
                let details = (!sys && !only).then(|| (card_chart(settings_key, &d.key), card_time(settings_key, &d.key)));
                append_card_choices(info, &id, mode, Some(card_delay(settings_key, &d.key)), details, icons);
                if mode == CardOpen::Click && let Ok(close) = CreatePopupMenu() {
                    let dismiss = card_dismiss(settings_key, &d.key);
                    let _ = AppendMenuW(close, MF_STRING | checked(dismiss == CardDismiss::Away), id(ITEM_CARD_DISMISS_AWAY), &hs(&tr("When the mouse leaves the card")));
                    let _ = AppendMenuW(close, MF_STRING | checked(dismiss == CardDismiss::OutsideClick), id(ITEM_CARD_DISMISS_CLICK), &hs(&tr("When I click elsewhere (like Control Center)")));
                    let n = windows::Win32::UI::WindowsAndMessaging::GetMenuItemCount(Some(info));
                    let _ = AppendMenuW(info, MF_STRING | MF_POPUP, close.0 as usize, &hs(&tr("Close the card")));
                    icons.set(info, n as u32, true, glyph::SETTINGS);
                }
                MenuIcons::check_or_icon(info);
                let n = windows::Win32::UI::WindowsAndMessaging::GetMenuItemCount(Some(sub));
                let _ = AppendMenuW(sub, MF_STRING | MF_POPUP, info.0 as usize, &hs(&tr(INFORMATION_DISPLAY)));
                icons.set(sub, n as u32, true, glyph::INFO);
            }
            append_icon_colours(sub, &id, icon_color(settings_key, &d.key), brand_rgb(d.vid).is_some(), icons);
            let check = if glow(settings_key, &d.key) { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(sub, MF_STRING | check, id(ITEM_GLOW), &hs(&tr("Glowing icon")));
            icons.set(sub, id(ITEM_GLOW) as u32, false, glyph::GLOW);
            if !sys {
                append_warning_levels(sub, &id, threshold(settings_key, &d.key), icons);
                let check = if red_icon(settings_key, &d.key) { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(sub, MF_STRING | check, id(ITEM_RED_ICON), &hs(&tr("Red icon at the warning level")));
                icons.set(sub, id(ITEM_RED_ICON) as u32, false, glyph::WARNING);
                let _ = AppendMenuW(sub, MF_STRING, id(ITEM_BATTERY_ALERTS), &hs(&tr("Battery alerts...")));
                icons.set(sub, id(ITEM_BATTERY_ALERTS) as u32, false, glyph::BELL);
                if let Ok(save_to) = CreatePopupMenu() {
                    let defaults = NewDeviceDefaults::from_device(settings_key, &d.key);
                    if let Ok(preview) = CreatePopupMenu() {
                        defaults.append_summary(preview);
                        let _ = AppendMenuW(save_to, MF_STRING | MF_POPUP, preview.0 as usize, &hs(&tr("Preview")));
                        icons.set(save_to, 0, true, glyph::VIEW);
                        let _ = AppendMenuW(save_to, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                    }
                    for (index, profile) in DeviceProfile::ALL.into_iter().enumerate() {
                        let command = id(ITEM_SAVE_PROFILE_FIRST + index);
                        let check = if profile.stored(settings_key) == Some(defaults) { MF_CHECKED } else { MF_UNCHECKED };
                        let _ = AppendMenuW(save_to, MF_STRING | check, command, &hs(&profile.label()));
                        icons.set(save_to, command as u32, false, profile.glyph());
                    }
                    let n = windows::Win32::UI::WindowsAndMessaging::GetMenuItemCount(Some(sub));
                    let _ = AppendMenuW(sub, MF_STRING | MF_POPUP, save_to.0 as usize, &hs(&tr("Set as defaults for new devices")));
                    icons.set(sub, n as u32, true, glyph::COPY);
                    previews[i] = Some(defaults);
                }
            }

            let n = windows::Win32::UI::WindowsAndMessaging::GetMenuItemCount(Some(menu));
            let label = if hidden.contains(&d.key) {
                format!("{}  ({state}, {})", d.name, tr("hidden"))
            } else {
                format!("{}  ({state})", d.name)
            };
            if AppendMenuW(menu, MF_STRING | MF_POPUP, sub.0 as usize, &hs(&label)).is_ok() {
                if hidden.contains(&d.key) {
                    reading.value = format!("{} · {}", tr("hidden"), reading.value);
                }
                icons.reading(menu, n as u32, reading);
            }
            let glyph = match d.kind {
                DeviceKind::Earbuds => crate::ui::glyph::EARBUDS,
                _ if sys => glyph::STATISTICS,
                k => k.glyph(),
            };
            icons.set(menu, n as u32, true, glyph);
        }
    }
    previews
}

/// How a row of the dashboard's Settings tab is operated: a switch, one of several choices or a button.
/// The numbers are menu items: the taskbar program runs them like the menu's own commands.
pub enum Control {
    Toggle { item: usize, on: bool },
    Choice(Vec<(usize, String, bool)>),
    Button { item: usize, label: String, enabled: bool },
}

/// One explained setting of a device.
pub struct SettingRow {
    /// The heading of the group the row is under.
    pub group: String,
    pub glyph: char,
    pub title: String,
    pub note: String,
    pub control: Control,
}

/// The runnable command of a Settings row (the device is the one the dashboard shows).
pub fn row_action(item: usize) -> Option<DeviceAction> {
    decode_menu_id(MENU_BASE + item).map(|(_, action)| action)
}

/// Every setting of one device that is not in its menu, each with what it does. Shared by the
/// dashboard's Settings tab, so the menu can stay short.
pub fn device_setting_rows(settings_key: &str, d: &DeviceStatus) -> Vec<SettingRow> {
    let sys = d.is_system();
    let only = battery_only(settings_key, &d.key);
    let mut rows = Vec::new();
    let section = std::cell::Cell::new("");
    let mut add = |glyph: char, title: &str, note: &str, control: Control| {
        rows.push(SettingRow { group: tr(section.get()), glyph, title: tr(title), note: tr(note), control });
    };
    let toggle = |item: usize, on: bool| Control::Toggle { item, on };
    let button = |item: usize, label: &str, enabled: bool| Control::Button { item, label: tr(label), enabled };

    // How the hover card behaves.
    section.set(n_("Hover card"));
    let mode = card_open(settings_key, &d.key);
    add(glyph::INFO, n_("When the card opens"),
        n_("What happens when you point at the device on the taskbar: a card with details, a short tooltip, nothing, or a card that opens only when you click it."),
        Control::Choice([
            (ITEM_HOVER_CARD, CardOpen::HoverCard), (ITEM_HOVER_TIP, CardOpen::HoverTip),
            (ITEM_CARD_ON_CLICK, CardOpen::Click), (ITEM_HOVER_OFF, CardOpen::Nothing),
        ].into_iter().map(|(item, c)| (item, tr(c.label()), c == mode)).collect()));
    if matches!(mode, CardOpen::HoverCard | CardOpen::HoverTip) {
        let current = card_delay(settings_key, &d.key);
        add(glyph::CLOCK, n_("Hover delay"),
            n_("How long the mouse must rest on the device before its card or tooltip appears. A longer delay stops cards from popping up when the mouse only passes by."),
            Control::Choice(HOVER_DELAYS.iter().enumerate().map(|(j, ms)| {
                let label = if *ms == 0 { tr("Instant") } else { format!("{} s", *ms as f32 / 1000.0) };
                (ITEM_CARD_DELAY + j, label, *ms == current)
            }).collect()));
    }
    if mode == CardOpen::Click {
        let dismiss = card_dismiss(settings_key, &d.key);
        add(glyph::SETTINGS, n_("Close the card"),
            n_("A card opened by a click closes when the mouse leaves it, or only when you click somewhere else."),
            Control::Choice(vec![
                (ITEM_CARD_DISMISS_AWAY, tr("When the mouse leaves the card"), dismiss == CardDismiss::Away),
                (ITEM_CARD_DISMISS_CLICK, tr("When I click elsewhere (like Control Center)"), dismiss == CardDismiss::OutsideClick),
            ]));
    }
    if mode.details() && !sys && !only {
        add(glyph::STATISTICS, n_("Battery chart on the card"), n_("Draws the last hours of the battery level on the card."),
            toggle(ITEM_CARD_CHART, card_chart(settings_key, &d.key)));
        add(glyph::CLOCK, n_("Time left on the card"), n_("Shows the estimated time until empty, or until full while charging."),
            toggle(ITEM_CARD_TIME, card_time(settings_key, &d.key)));
    }
    if d.dpi.is_some() || dpi_hidden(settings_key).contains(&d.key) {
        add(glyph::TOUCH, n_("Show DPI on the hover card"), n_("A mouse can report its current DPI step. Turn this off to leave it out of the card."),
            toggle(ITEM_DPI, !dpi_hidden(settings_key).contains(&d.key)));
    }

    // The icon.
    section.set(n_("Icon"));
    let current = icon_color(settings_key, &d.key);
    let brand = brand_rgb(d.vid).is_some();
    let current = if current == IconColor::Brand && !brand { IconColor::Taskbar } else { current };
    let mut colours = vec![(ITEM_COLOR_TASKBAR, tr("Taskbar colour"), current == IconColor::Taskbar)];
    if brand {
        colours.push((ITEM_COLOR_BRAND, tr("Brand colour"), current == IconColor::Brand));
    }
    colours.push((ITEM_COLOR_CUSTOM, tr("Custom colour..."), matches!(current, IconColor::Rgb(..))));
    add(glyph::COLOR, n_("Icon colour"),
        n_("The colour of the device icon on the taskbar: the taskbar's own text colour, the colour of the device's brand, or one you pick."),
        Control::Choice(colours));
    add(glyph::GLOW, n_("Glowing icon"), n_("Draws a soft glow around the icon in its colour, so it stands out on a busy taskbar."),
        toggle(ITEM_GLOW, glow(settings_key, &d.key)));
    add(glyph::PICTURE, n_("Custom icon"),
        n_("Use your own picture (ICO or PNG) in place of the built-in device icon."),
        Control::Choice(vec![
            (ITEM_CUSTOM_ICON, tr("Custom icon..."), false),
            (ITEM_RESET_ICON, tr("Use the built-in icon"), false),
        ]));
    let has_bg = card_bg_file(settings_key, &d.key).is_some();
    let mut bg = vec![(ITEM_CARD_BG, tr("Card background..."), false)];
    if has_bg {
        bg.push((ITEM_RESET_CARD_BG, tr("Use the plain card background"), false));
    }
    add(glyph::PICTURE, n_("Card background"), n_("A picture behind the device's hover card. The card colour stays over it, so the text remains readable."),
        Control::Choice(bg));
    if has_bg {
        let current = card_bg_dim(settings_key, &d.key);
        add(glyph::PICTURE, n_("Card colour over the picture"), n_("How strongly the card's colour covers the picture. Higher is easier to read, lower shows more of the picture."),
            Control::Choice(CARD_BG_DIMS.iter().enumerate().map(|(j, p)| (ITEM_CARD_BG_DIM + j, format!("{p} %"), *p == current)).collect()));
    }
    if d.kind == DeviceKind::Earbuds && d.buds.is_some() {
        let current = buds_style(settings_key, &d.key);
        add(crate::ui::glyph::EARBUDS, n_("Earbuds battery layout"), n_("How the widget shows the two earbuds and the case."),
            Control::Choice(BudsStyle::ALL.iter().enumerate().map(|(j, (style, label))| (ITEM_BUDS + j, tr(label), *style == current)).collect()));
    }

    // Warnings.
    section.set(n_("Warnings"));
    if !sys {
        let t = threshold(settings_key, &d.key);
        add(glyph::WARNING, n_("Red warning level"), n_("At or below this battery level the icon turns red."),
            Control::Choice(THRESHOLDS.iter().enumerate().map(|(j, v)| (ITEM_THRESHOLD + j, format!("{v}%"), *v == t)).collect()));
        add(glyph::WARNING, n_("Red icon at the warning level"), n_("Turn the icon red at the level above. Off keeps the icon's normal colour."),
            toggle(ITEM_RED_ICON, red_icon(settings_key, &d.key)));
        add(glyph::BELL, n_("Battery alerts"), n_("A notification and optional sound when the battery gets low or is full. Opens its own window."),
            button(ITEM_BATTERY_ALERTS, n_("Battery alerts..."), true));
    }

    // On the taskbar.
    section.set(n_("On the taskbar"));
    if !sys {
        add(glyph::PIN, n_("Keep on the taskbar when disconnected"),
            n_("When the device disconnects, its last known level stays on the taskbar instead of the device disappearing."),
            toggle(ITEM_KEEP, kept(settings_key).contains(&d.key)));
        add(glyph::STATISTICS, n_("Battery only"),
            n_("Shows just the battery level. No history, statistics or time forecast is recorded or displayed for this device."),
            toggle(ITEM_BATTERY_ONLY, only));
        if d.kind == DeviceKind::Phone {
            add(glyph::REFRESH, n_("Rising level means charging (experimental)"),
                n_("Some phones do not report whether they are charging. With this on, a level that goes up is taken as charging."),
                toggle(ITEM_RISE_CHARGING, rise_charging(settings_key, &d.key)));
        }
        add(glyph::SYNC, n_("Ask to join devices with the same name"),
            n_("A device connected two ways (for example Bluetooth and a receiver) can be offered as one. This applies to all devices."),
            toggle(ITEM_SAME_NAME_PROMPT, same_name_prompt(settings_key)));
    }
    rows
}

/// Decodes a "Join with another connection" command into (device index, target device index).
/// Target 0 is valid — rejecting it made joining the first device from any other menu a no-op.
pub fn decode_merge_id(id: usize) -> Option<(usize, usize)> {
    let rel = id.checked_sub(MERGE_ID_BASE)?;
    let (dev, target) = (rel / MERGE_STRIDE, rel % MERGE_STRIDE);
    (rel > 0 && dev < 64 && target < 64).then_some((dev, target))
}

/// Decodes a menu id from `append_device_menus` into (device index, action).
pub fn decode_menu_id(id: usize) -> Option<(usize, DeviceAction)> {
    let rel = id.checked_sub(MENU_BASE).filter(|_| id < MERGE_ID_BASE)?;
    let (dev, item) = (rel / STRIDE, rel % STRIDE);
    let action = match item {
        ITEM_DASHBOARD => DeviceAction::Dashboard(0),
        ITEM_HISTORY => DeviceAction::Dashboard(1),
        ITEM_STATS => DeviceAction::Dashboard(2),
        ITEM_CONFIGURE => DeviceAction::Dashboard(crate::dashboard::MOUSE_TAB),
        ITEM_SETTINGS => DeviceAction::Dashboard(3),
        ITEM_RENAME => DeviceAction::Rename,
        ITEM_RESET_NAME => DeviceAction::ResetName,
        ITEM_BATTERY_ALERTS => DeviceAction::BatteryAlerts,
        ITEM_RED_ICON => DeviceAction::ToggleRedIcon,
        ITEM_COLOR_TASKBAR => DeviceAction::IconColor(IconColor::Taskbar),
        ITEM_COLOR_BRAND => DeviceAction::IconColor(IconColor::Brand),
        ITEM_COLOR_CUSTOM => DeviceAction::CustomColor,
        i if (ITEM_COLOR_PRESET..ITEM_COLOR_PRESET + PRESETS.len()).contains(&i) => {
            let (r, g, b) = PRESETS[i - ITEM_COLOR_PRESET].1;
            DeviceAction::IconColor(IconColor::Rgb(r, g, b))
        }
        ITEM_SHOW => DeviceAction::ToggleShown,
        ITEM_KEEP => DeviceAction::ToggleKeep,
        ITEM_DPI => DeviceAction::ToggleDpi,
        ITEM_HOVER_CARD => DeviceAction::CardOpen(CardOpen::HoverCard),
        ITEM_HOVER_TIP => DeviceAction::CardOpen(CardOpen::HoverTip),
        ITEM_HOVER_OFF => DeviceAction::CardOpen(CardOpen::Nothing),
        ITEM_CARD_ON_CLICK => DeviceAction::CardOpen(CardOpen::Click),
        i if (ITEM_SAVE_PROFILE_FIRST..ITEM_SAVE_PROFILE_FIRST + DeviceProfile::ALL.len()).contains(&i) => {
            DeviceAction::SaveProfile(DeviceProfile::ALL[i - ITEM_SAVE_PROFILE_FIRST])
        }
        ITEM_CARD_DISMISS_AWAY => DeviceAction::CardDismiss(CardDismiss::Away),
        ITEM_CARD_DISMISS_CLICK => DeviceAction::CardDismiss(CardDismiss::OutsideClick),
        ITEM_CARD_CHART => DeviceAction::ToggleCardChart,
        ITEM_CARD_TIME => DeviceAction::ToggleCardTime,
        ITEM_BATTERY_ONLY => DeviceAction::ToggleBatteryOnly,
        ITEM_RISE_CHARGING => DeviceAction::ToggleRiseCharging,
        ITEM_GLOW => DeviceAction::ToggleGlow,
        i if (ITEM_BUDS..ITEM_BUDS + BudsStyle::ALL.len()).contains(&i) => DeviceAction::Buds(BudsStyle::ALL[i - ITEM_BUDS].0),
        ITEM_UNMERGE => DeviceAction::Unmerge,
        ITEM_SAME_NAME_PROMPT => DeviceAction::ToggleSameNamePrompt,
        ITEM_CUSTOM_ICON => DeviceAction::CustomIcon,
        ITEM_RESET_ICON => DeviceAction::ResetIcon,
        ITEM_CARD_BG => DeviceAction::CardBackground,
        ITEM_RESET_CARD_BG => DeviceAction::ResetCardBackground,
        i if (ITEM_CARD_BG_DIM..ITEM_CARD_BG_DIM + CARD_BG_DIMS.len()).contains(&i) => DeviceAction::CardBgDim(CARD_BG_DIMS[i - ITEM_CARD_BG_DIM]),
        i if (ITEM_CARD_DELAY..ITEM_CARD_DELAY + HOVER_DELAYS.len()).contains(&i) => DeviceAction::CardDelay(HOVER_DELAYS[i - ITEM_CARD_DELAY]),
        ITEM_MOVE_BACK => DeviceAction::Move(false),
        ITEM_MOVE_ON => DeviceAction::Move(true),
        ITEM_RESET_HISTORY => DeviceAction::ResetHistory,
        i if (ITEM_THRESHOLD..ITEM_MOVE_BACK).contains(&i) => DeviceAction::Threshold(*THRESHOLDS.get(i - ITEM_THRESHOLD)?),
        _ => return None,
    };
    Some((dev, action))
}

fn hs(s: &str) -> windows::core::HSTRING {
    windows::core::HSTRING::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::Buds;

    #[test]
    fn captions_tell_devices_of_one_kind_apart() {
        use super::captions;
        assert_eq!(captions(&["Logitech MX Master 3", "Razer DeathAdder V2"]), ["MX", "DEA"]);
        assert_eq!(captions(&["Razer Viper V2", "Razer Viper V3"]), ["V2", "V3"]);
        assert_eq!(captions(&["Viper", "Vipra Max"]), ["VIPE", "VIPR"]);
        assert_eq!(captions(&["Basilisk", "Basic"]), ["1", "2"]);
        assert_eq!(captions(&["Logitech G Pro", "Logitech G Pro"]), ["1", "2"]);
        assert_eq!(captions(&["Mouse", ""]), ["MOU", "1"]);
    }

    #[test]
    fn level_bands_follow_the_warning_level() {
        assert_eq!(band_of(15, 15), LevelBand::Low);
        assert_eq!(band_of(16, 15), LevelBand::Mid);
        assert_eq!(band_of(30, 15), LevelBand::Mid);
        assert_eq!(band_of(31, 15), LevelBand::High);
        assert_eq!(band_of(0, 15), LevelBand::Low);
        assert_eq!(band_of(40, 20), LevelBand::Mid);
        assert_eq!(band_of(41, 20), LevelBand::High);
        // Warning at 50%: yellow up to 100%, never green.
        assert_eq!(band_of(100, 50), LevelBand::Mid);
    }

    #[test]
    fn no_band_on_power_or_without_a_level() {
        let d = |percent, charging, connected| DeviceStatus { percent, charging, connected, ..Default::default() };
        assert_eq!(level_band(&d(50, false, true), 15), Some(LevelBand::High));
        assert_eq!(level_band(&d(10, true, true), 15), None);
        assert_eq!(level_band(&d(10, false, false), 15), None);
        assert_eq!(level_band(&d(-1, false, true), 15), None);
        assert_eq!(level_band(&DeviceStatus { full: true, ..d(100, false, true) }, 15), None);
    }

    #[test]
    fn each_bud_has_its_own_band() {
        let buds = |left, right, right_charging| DeviceStatus {
            connected: true,
            percent: i32::min(left, right),
            buds: Some(Buds { left, right, right_charging, ..Default::default() }),
            ..Default::default()
        };
        assert_eq!(bud_bands(&buds(50, 10, false), 15), Some((Some(LevelBand::High), Some(LevelBand::Low))));
        assert_eq!(bud_bands(&buds(50, 10, true), 15), Some((Some(LevelBand::High), None)));
        assert_eq!(bud_bands(&buds(50, -1, false), 15), Some((Some(LevelBand::High), None)));
        assert_eq!(bud_bands(&DeviceStatus { connected: true, percent: 50, ..Default::default() }, 15), None);
    }

    #[test]
    fn effective_card_mode_matches_all_legacy_hover_and_click_combinations() {
        use CardOpen::*;
        for (hover, mode) in [(None, HoverCard), (Some(0), HoverCard), (Some(1), HoverTip), (Some(2), Nothing), (Some(3), Click), (Some(99), HoverCard)] {
            for click in [None, Some(0), Some(1), Some(99)] {
                assert_eq!(CardOpen::from_legacy(hover, click), if click == Some(1) { Click } else { mode });
            }
        }
    }

    #[test]
    fn saved_defaults_only_seed_new_or_forgotten_devices() {
        let sk = format!(r"Software\BatteryHubTest-device-defaults-{}", std::process::id());
        let initial = NewDeviceDefaults::from_device(&sk, "missing");
        assert!(register_device(&sk, "before-save", DeviceKind::Mouse, 1, false));
        assert_eq!(NewDeviceDefaults::from_device(&sk, "before-save"), initial);

        set_dword(&sk, "Hover", "legacy", 3);
        set_dword(&sk, "Warn5", "legacy", 0);
        set_dword(&sk, "Order", "order-only", 1);
        let legacy = NewDeviceDefaults::from_device(&sk, "legacy");
        let selected = NewDeviceDefaults {
            open: CardOpen::Click, chart: false, time: true, color: IconColor::Brand, glow: true,
            threshold: 30, red: true, notify: false, notify_threshold: 10,
        };
        assert!(selected.save(&sk, DeviceProfile::Default));
        assert!(register_device(&sk, "new", DeviceKind::Mouse, 2, false));
        assert_eq!(NewDeviceDefaults::from_device(&sk, "new"), selected);
        assert_eq!(icon_rgb(icon_color(&sk, "new"), 0x1532), brand_rgb(0x1532));
        assert_ne!(icon_rgb(icon_color(&sk, "new"), 0x1532), icon_rgb(icon_color(&sk, "new"), 0x046D));
        assert_eq!(icon_rgb(icon_color(&sk, "new"), 0xffff), None);
        assert_eq!(battery_alerts(&sk, "new").vibration, None);
        assert!(!battery_only(&sk, "new"));
        assert_eq!(card_dismiss(&sk, "new"), CardDismiss::OutsideClick);

        assert!(register_device(&sk, "legacy", DeviceKind::Mouse, 2, false));
        assert_eq!(NewDeviceDefaults::from_device(&sk, "legacy"), legacy);
        set_card_open(&sk, "legacy", CardOpen::Nothing);
        assert_eq!(card_open(&sk, "legacy"), CardOpen::Nothing);
        assert!(register_device(&sk, "order-only", DeviceKind::Mouse, 2, false));
        assert_eq!(NewDeviceDefaults::from_device(&sk, "order-only"), initial);
        assert!(register_device(&sk, "history-only", DeviceKind::Mouse, 2, true));
        assert_eq!(NewDeviceDefaults::from_device(&sk, "history-only"), initial);

        let replacement = NewDeviceDefaults { open: CardOpen::HoverTip, color: IconColor::Rgb(20, 30, 40), ..initial };
        assert!(replacement.save(&sk, DeviceProfile::Default));
        set_card_chart(&sk, "new", true);
        assert!(register_device(&sk, "new", DeviceKind::Mouse, 3, false)); // reconnect, including after a restart
        assert_eq!(NewDeviceDefaults::from_device(&sk, "new"), NewDeviceDefaults { chart: true, ..selected });
        assert_eq!(NewDeviceDefaults::from_device(&sk, "before-save"), initial);

        let after_expiry = FORGET_SECS + 4;
        assert!(forget_unseen(&sk, after_expiry).iter().any(|key| key == "new"));
        assert!(register_device(&sk, "new", DeviceKind::Mouse, after_expiry, false));
        assert_eq!(NewDeviceDefaults::from_device(&sk, "new"), replacement);
        forget_device(&sk, "new");
        assert!(register_device(&sk, "new", DeviceKind::Mouse, after_expiry, false));
        assert_eq!(NewDeviceDefaults::from_device(&sk, "new"), replacement);
        inst::delete_tree(HKCU, &sk);
    }

    #[test]
    fn device_profiles_follow_the_default_until_saved_and_apply_to_the_matching_kind() {
        let sk = format!(r"Software\BatteryHubTest-device-profiles-{}", std::process::id());
        use DeviceProfile::{Default, Headset, Keyboard, Mouse};
        let built_in = NewDeviceDefaults::built_in();
        assert_eq!(Mouse.effective(&sk), None);
        let shared = NewDeviceDefaults { open: CardOpen::HoverTip, glow: true, ..built_in };
        assert!(shared.save(&sk, Default));
        for profile in [Default, Mouse, Keyboard, Headset] {
            assert_eq!(profile.effective(&sk), Some(shared));
        }
        let mouse = NewDeviceDefaults { open: CardOpen::Click, threshold: 30, ..built_in };
        assert!(mouse.save(&sk, Mouse));
        let headset = NewDeviceDefaults { open: CardOpen::Nothing, ..built_in };
        assert!(headset.save(&sk, Headset));
        let next_shared = NewDeviceDefaults { red: true, ..shared };
        assert!(next_shared.save(&sk, Default));
        for (key, kind, expected) in [
            ("mouse", DeviceKind::Mouse, mouse),
            ("keyboard", DeviceKind::Keyboard, next_shared),
            ("headset", DeviceKind::Headset, headset),
            ("buds", DeviceKind::Earbuds, headset),
            ("other", DeviceKind::Gamepad, next_shared),
        ] {
            assert!(register_device(&sk, key, kind, 1, false));
            assert_eq!(NewDeviceDefaults::from_device(&sk, key), expected);
        }

        assert!(Mouse.use_default(&sk));
        assert_eq!(Mouse.effective(&sk), Some(next_shared));
        assert!(register_device(&sk, "mouse", DeviceKind::Mouse, 2, false));
        assert_eq!(NewDeviceDefaults::from_device(&sk, "mouse"), mouse);
        assert!(register_device(&sk, "next-mouse", DeviceKind::Mouse, 2, false));
        assert_eq!(NewDeviceDefaults::from_device(&sk, "next-mouse"), next_shared);
        inst::delete_tree(HKCU, &sk);
    }

    #[test]
    fn editing_a_category_copies_shared_values_and_only_changes_the_requested_field() {
        let sk = format!(r"Software\BatteryHubTest-edit-defaults-{}", std::process::id());
        let default = DeviceProfile::Default;
        let mouse = DeviceProfile::Mouse;
        let shared = NewDeviceDefaults { open: CardOpen::HoverTip, color: IconColor::Brand, ..NewDeviceDefaults::built_in() };
        assert!(shared.save(&sk, default));
        assert!(mouse.edit(&sk, ProfileAction::Display(CardOpen::HoverTip)));
        assert!(mouse.stored(&sk).is_none());

        assert!(mouse.edit(&sk, ProfileAction::ToggleGlow));
        let edited = NewDeviceDefaults { glow: true, ..shared };
        assert_eq!(mouse.stored(&sk), Some(edited));
        assert_eq!(default.current(&sk), shared);
        assert_eq!(DeviceProfile::Keyboard.current(&sk), shared);

        let prefs = crate::alerts::Preferences { notify: false, notify_threshold: 37, vibration: None };
        assert!(mouse.set_notifications(&sk, prefs));
        assert_eq!(mouse.current(&sk), NewDeviceDefaults { notify: false, notify_threshold: 37, ..edited });
        assert!(mouse.edit(&sk, ProfileAction::FollowDefault));
        assert_eq!(mouse.current(&sk), shared);
        // The switch goes off too: the same settings, now its own.
        assert!(mouse.edit(&sk, ProfileAction::FollowDefault));
        assert_eq!(mouse.stored(&sk), Some(shared));
        assert!(mouse.edit(&sk, ProfileAction::FollowDefault));
        assert_eq!(mouse.stored(&sk), None);
        // Saving the same settings again removes them: the checkmark can be taken off.
        assert!(mouse.toggle_saved(&sk, edited));
        assert_eq!(mouse.stored(&sk), Some(edited));
        assert!(mouse.toggle_saved(&sk, edited));
        assert_eq!(mouse.stored(&sk), None);
        assert_eq!(mouse.current(&sk), shared);
        assert_eq!(decode_profile_menu_id(PROFILE_MENU_BASE + STRIDE + ITEM_GLOW), Some((mouse, ProfileAction::ToggleGlow)));
        assert_eq!(decode_profile_menu_id(PROFILE_MENU_BASE), None);
        inst::delete_tree(HKCU, &sk);
    }

    #[test]
    fn device_information_menu_keeps_card_fields_available_only_in_detailed_modes() {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{DestroyMenu, GetMenuItemCount, GetMenuItemID, GetMenuState, GetSubMenu, MF_BYCOMMAND};

        let sk = format!(r"Software\BatteryHubTest-card-menu-{}", std::process::id());
        let device = DeviceStatus { key: "mouse".into(), kind: DeviceKind::Mouse, ..Default::default() };
        assert!(set_card_chart(&sk, &device.key, false));
        assert!(set_card_time(&sk, &device.key, true));
        assert!(set_card_delay(&sk, &device.key, 500));
        for (mode, only) in [
            (CardOpen::HoverCard, false), (CardOpen::HoverTip, false), (CardOpen::Nothing, false),
            (CardOpen::Click, true), (CardOpen::Click, false),
        ] {
            assert!(set_card_open(&sk, &device.key, mode));
            assert!(set_battery_only(&sk, &device.key, only));
            let mut icons = MenuIcons::new(HWND::default(), false);
            unsafe {
                let root = CreatePopupMenu().unwrap();
                let previews = append_device_menus(
                    root, std::slice::from_ref(&device), &[], &sk, &HashSet::new(), &HashSet::new(),
                    false, &mut icons,
                );
                let device_menu = GetSubMenu(root, 0);
                // Only the basics are in the menu; "Set as defaults for new devices" is its last submenu.
                let id = |item| (MENU_BASE + item) as u32;
                assert_ne!(GetMenuState(device_menu, id(ITEM_GLOW), MF_BYCOMMAND), u32::MAX);
                let save_to = (0..GetMenuItemCount(Some(device_menu))).map(|i| GetSubMenu(device_menu, i))
                    .find(|m| *m != HMENU::default() && GetMenuItemID(*m, 2) == id(ITEM_SAVE_PROFILE_FIRST)).expect("defaults submenu");
                let preview = save_to;
                assert_eq!(GetMenuItemCount(Some(GetSubMenu(preview, 0))), 9);
                for (index, profile) in DeviceProfile::ALL.into_iter().enumerate() {
                    let command = GetMenuItemID(preview, 2 + index as i32);
                    assert_eq!(command, id(ITEM_SAVE_PROFILE_FIRST + index));
                    assert_eq!(decode_menu_id(command as usize), Some((0, DeviceAction::SaveProfile(profile))));
                }
                assert_eq!(previews[0], Some(NewDeviceDefaults::from_device(&sk, &device.key)));
                DestroyMenu(root).unwrap();
            }
            // Everything else is on the dashboard's Settings tab.
            let rows = device_setting_rows(&sk, &device);
            let choice_of = |first: usize| rows.iter().find_map(|r| match &r.control {
                Control::Choice(c) if c.iter().any(|(i, _, _)| *i == first) => Some(c.clone()),
                _ => None,
            });
            let open = choice_of(ITEM_HOVER_CARD).expect("hover choices");
            for (item, choice) in [(ITEM_HOVER_CARD, CardOpen::HoverCard), (ITEM_HOVER_TIP, CardOpen::HoverTip), (ITEM_CARD_ON_CLICK, CardOpen::Click), (ITEM_HOVER_OFF, CardOpen::Nothing)] {
                assert_eq!(open.iter().find(|(i, _, _)| *i == item).map(|(_, _, on)| *on), Some(choice == mode));
            }
            let has = |item: usize| rows.iter().any(|r| matches!(&r.control, Control::Toggle { item: i, .. } if *i == item));
            for (item, checked) in [(ITEM_CARD_CHART, false), (ITEM_CARD_TIME, true)] {
                assert_eq!(has(item), mode.details() && !only);
                if has(item) {
                    let on = rows.iter().find_map(|r| match &r.control { Control::Toggle { item: i, on } if *i == item => Some(*on), _ => None });
                    assert_eq!(on, Some(checked));
                }
            }
            // "Hover delay" is offered only for the choices it applies to (#1198).
            let opens_on_hover = matches!(mode, CardOpen::HoverCard | CardOpen::HoverTip);
            assert_eq!(choice_of(ITEM_CARD_DELAY).is_some(), opens_on_hover);
            if let Some(delays) = choice_of(ITEM_CARD_DELAY) {
                assert_eq!(card_delay(&sk, &device.key), 500);
                for (index, ms) in HOVER_DELAYS.iter().enumerate() {
                    assert_eq!(delays[index].2, *ms == 500);
                    assert_eq!(row_action(ITEM_CARD_DELAY + index), Some(DeviceAction::CardDelay(*ms)));
                }
            }
            assert_eq!(choice_of(ITEM_CARD_DISMISS_AWAY).is_some(), mode == CardOpen::Click);
        }
        assert!(!card_chart(&sk, &device.key));
        assert!(card_time(&sk, &device.key));
        inst::delete_tree(HKCU, &sk);
    }

    #[test]
    fn card_dismiss_defaults_to_clicking_elsewhere() {
        // An unset value (and any old value other than 0) keeps the Control Center behaviour.
        assert_eq!(dismiss_mode(None), CardDismiss::OutsideClick);
        assert_eq!(dismiss_mode(Some(7)), CardDismiss::OutsideClick);
        assert_eq!(dismiss_mode(Some(1)), CardDismiss::OutsideClick);
        assert_eq!(dismiss_mode(Some(0)), CardDismiss::Away);
        assert_eq!(dismiss_value(CardDismiss::OutsideClick), 1);
        assert_eq!(dismiss_value(CardDismiss::Away), 0);
        assert_eq!(CardDismiss::default(), CardDismiss::OutsideClick);
    }

    #[test]
    fn duplicate_pair_keys_are_order_independent() {
        assert_eq!(duplicate_pair_key("b", "a"), "a|b");
        assert_eq!(duplicate_pair_key("a", "b"), "a|b");
        assert_ne!(duplicate_pair_key("a", "b"), duplicate_pair_key("a", "c"));
    }

    #[test]
    fn a_joined_connection_expires_only_with_its_target() {
        let now = 10 * FORGET_SECS;
        let old = now - FORGET_SECS - 1;
        let merged = HashMap::from([("member".to_string(), "target".to_string())]);
        // The member is never dated again after the join: the target in use keeps it.
        let seen = HashMap::from([("member".to_string(), old), ("target".to_string(), now), ("other".to_string(), old)]);
        assert_eq!(expired(&seen, &merged, now), ["other"]);
        // The target goes: the member too, dated or not.
        for seen in [HashMap::from([("target".to_string(), old)]), HashMap::from([("target".to_string(), old), ("member".to_string(), now)])] {
            let mut gone = expired(&seen, &merged, now);
            gone.sort();
            assert_eq!(gone, ["member", "target"]);
        }
    }

    #[test]
    fn only_the_old_ajazz_join_is_obsolete() {
        assert!(obsolete_merge("ajazz139:a8a4:2255", "ajazz139:a8a5:2255"));
        assert!(!obsolete_merge("ajazz139:a8a5:2255", "ajazz139:a8a4:2255"));
        assert!(!obsolete_merge("ajazz139:a8a4:2255", "ajazz139:a8a4:2255"));
        assert!(!obsolete_merge("other:1", "other:2"));
    }

    #[test]
    fn menu_ids_round_trip() {
        for dev in 0..5 {
            for (j, t) in THRESHOLDS.iter().enumerate() {
                assert_eq!(decode_menu_id(MENU_BASE + dev * STRIDE + ITEM_THRESHOLD + j), Some((dev, DeviceAction::Threshold(*t))));
            }
            assert_eq!(decode_menu_id(MENU_BASE + dev * STRIDE + ITEM_RENAME), Some((dev, DeviceAction::Rename)));
        assert_eq!(decode_menu_id(MENU_BASE + dev * STRIDE + ITEM_CARD_BG), Some((dev, DeviceAction::CardBackground)));
        assert_eq!(decode_menu_id(MENU_BASE + dev * STRIDE + ITEM_RESET_CARD_BG), Some((dev, DeviceAction::ResetCardBackground)));
        assert_eq!(decode_menu_id(MENU_BASE + dev * STRIDE + ITEM_CARD_BG_DIM + 1), Some((dev, DeviceAction::CardBgDim(CARD_BG_DIMS[1]))));
            assert_eq!(decode_menu_id(MENU_BASE + dev * STRIDE + ITEM_STATS), Some((dev, DeviceAction::Dashboard(2))));
            assert_eq!(decode_menu_id(MENU_BASE + dev * STRIDE + ITEM_CONFIGURE), Some((dev, DeviceAction::Dashboard(crate::dashboard::MOUSE_TAB))));
            assert_eq!(decode_menu_id(MENU_BASE + dev * STRIDE + ITEM_SHOW), Some((dev, DeviceAction::ToggleShown)));
            assert_eq!(decode_menu_id(MENU_BASE + dev * STRIDE + ITEM_BATTERY_ALERTS), Some((dev, DeviceAction::BatteryAlerts)));
        }
        assert_eq!(decode_menu_id(3), None);
        assert_eq!(decode_menu_id(MENU_BASE + 2 * STRIDE + ITEM_HOVER_TIP), Some((2, DeviceAction::CardOpen(CardOpen::HoverTip))));
        assert_eq!(decode_menu_id(MENU_BASE + 2 * STRIDE + ITEM_CARD_ON_CLICK), Some((2, DeviceAction::CardOpen(CardOpen::Click))));
        assert_eq!(decode_menu_id(MENU_BASE + ITEM_CARD_DISMISS_AWAY), Some((0, DeviceAction::CardDismiss(CardDismiss::Away))));
        assert_eq!(decode_menu_id(MENU_BASE + 2 * STRIDE + ITEM_CARD_DISMISS_CLICK), Some((2, DeviceAction::CardDismiss(CardDismiss::OutsideClick))));
        assert_eq!(decode_menu_id(MENU_BASE + STRIDE + ITEM_BATTERY_ONLY), Some((1, DeviceAction::ToggleBatteryOnly)));
        assert_eq!(decode_menu_id(MENU_BASE + ITEM_RED_ICON), Some((0, DeviceAction::ToggleRedIcon)));
        assert_eq!(decode_menu_id(MENU_BASE + STRIDE + ITEM_BUDS + 3), Some((1, DeviceAction::Buds(BudsStyle::Lines))));
        assert_eq!(decode_menu_id(MENU_BASE + ITEM_SAVE_PROFILE_FIRST + DeviceProfile::ALL.len()), None);
        assert_eq!(decode_menu_id(MENU_BASE + ITEM_UNMERGE), Some((0, DeviceAction::Unmerge)));
        assert_eq!(decode_menu_id(MENU_BASE + ITEM_SAME_NAME_PROMPT), Some((0, DeviceAction::ToggleSameNamePrompt)));
        assert_eq!(decode_menu_id(MENU_BASE + STRIDE + ITEM_CUSTOM_ICON), Some((1, DeviceAction::CustomIcon)));
        assert_eq!(decode_menu_id(MENU_BASE + STRIDE + ITEM_RESET_ICON), Some((1, DeviceAction::ResetIcon)));
    }

    #[test]
    fn joined_connection_ids_and_keys() {
        assert_eq!(decode_merge_id(MERGE_ID_BASE + 1 * MERGE_STRIDE + 2), Some((1, 2)));
        assert_eq!(decode_merge_id(MERGE_ID_BASE + 1 * MERGE_STRIDE), Some((1, 0))); // the first device is a valid target
        assert_eq!(decode_merge_id(MERGE_ID_BASE + 63 * MERGE_STRIDE + 63), Some((63, 63)));
        assert_eq!(decode_merge_id(MERGE_ID_BASE), None); // no target
        assert_eq!(decode_merge_id(MERGE_ID_BASE + 64 * MERGE_STRIDE + 1), None);
        assert_eq!(decode_merge_id(3), None);
        let map = HashMap::from([
            ("a".to_string(), "b".to_string()),
            ("b".to_string(), "c".to_string()),
            ("x".to_string(), "y".to_string()),
            ("y".to_string(), "x".to_string()),
        ]);
        assert_eq!(resolve_merged(&map, "a"), "c");
        assert_eq!(resolve_merged(&map, "c"), "c");
        assert_eq!(resolve_merged(&map, "x"), "x"); // a cycle does not loop forever
    }

    #[test]
    fn joining_preserves_an_explicit_zero_on_the_kept_connection() {
        let key = format!(r"Software\BatteryHubTest-join-zero-{}", std::process::id());
        assert!(set_card_chart(&key, "receiver", false));
        assert!(set_card_chart(&key, "cable", true));
        move_device_settings(&key, "cable", "receiver");
        assert!(set_merged(&key, "cable", "receiver"));
        let while_joined = card_chart(&key, "receiver");
        assert!(clear_merged(&key, "cable"));
        restore_device_settings(&key, "cable", "receiver");
        let after_separation = (card_chart(&key, "receiver"), card_chart(&key, "cable"));
        assert!(inst::delete_tree(HKCU, &key));
        assert!(!while_joined);
        assert_eq!(after_separation, (false, true));
    }

    #[test]
    fn keeping_a_device_also_keeps_its_joined_connections_until_unpinned() {
        let key = format!(r"Software\BatteryHubTest-keep-joined-{}", std::process::id());
        let devices = ["receiver", "cable", "bluetooth"].map(String::from);
        assert!(mark_seen(&key, &devices, 100));
        for member in &devices[1..] {
            move_device_settings(&key, member, "receiver");
            assert!(set_merged(&key, member, "receiver"));
        }
        assert!(set_kept(&key, "receiver", true));
        let now = 101 + FORGET_SECS;
        let forgotten_while_kept = forget_unseen(&key, now);
        let aliases = merged_targets(&key);
        assert!(set_kept(&key, "receiver", false));
        let forgotten_after_unpin: HashSet<_> = forget_unseen(&key, now + 1).into_iter().collect();
        assert!(inst::delete_tree(HKCU, &key));
        assert!(forgotten_while_kept.is_empty());
        assert_eq!(aliases.len(), 2);
        assert_eq!(forgotten_after_unpin, devices.into_iter().collect());
    }

    #[test]
    fn forgetting_a_joined_device_by_an_old_connection_key_forgets_the_group() {
        let key = format!(r"Software\BatteryHubTest-forget-joined-{}", std::process::id());
        for connection in ["cable", "receiver", "bluetooth", "cable-extra"] {
            assert!(set_known(&key, connection, connection));
        }
        assert!(set_merged(&key, "cable", "receiver"));
        assert!(set_merged(&key, "bluetooth", "receiver"));
        forget_device(&key, "cable");
        let remaining = known(&key);
        let aliases = merged_targets(&key);
        assert!(inst::delete_tree(HKCU, &key));
        assert_eq!(remaining, [("cable-extra".into(), "cable-extra".into())]);
        assert!(aliases.is_empty());
    }

    #[test]
    fn separating_gives_back_what_the_join_moved() {
        let key = format!("Software\\BatteryHubTest-join-{}", std::process::id());
        let set = |name: &str, device: &str, v: &str| inst::create(HKCU, &sub(&key, name)).unwrap().set_string(device, v);
        let get = |name: &str, device: &str| inst::open(HKCU, &sub(&key, name), false).and_then(|k| k.get(device));
        set("Known", "mouse", "a mouse");
        set("Known", "keys", "a keyboard");
        set("IconColor", "mouse", "red");
        assert!(set_buds_style(&key, "mouse", BudsStyle::Bars));
        set("Names", "keys", "My keys");
        move_device_settings(&key, "mouse", "keys");
        set_merged(&key, "mouse", "keys");
        assert_eq!((get("IconColor", "keys").as_deref(), get("IconColor", "mouse")), (Some("red"), None));
        assert_eq!(buds_style(&key, "keys"), BudsStyle::Bars);
        set("Known", "keys", "a mouse"); // read while joined
        clear_merged(&key, "mouse");
        restore_device_settings(&key, "mouse", "keys");
        assert_eq!(get("IconColor", "mouse").as_deref(), Some("red"));
        assert_eq!(get("IconColor", "keys"), None);
        assert_eq!(get("Names", "keys").as_deref(), Some("My keys"));
        assert_eq!(get("Known", "keys").as_deref(), Some("a keyboard"));
        assert_eq!(get("Known", "mouse").as_deref(), Some("a mouse"));
        assert_eq!(buds_style(&key, "mouse"), BudsStyle::Bars);
        assert_eq!(buds_style(&key, "keys"), BudsStyle::default());
        forget_device(&key, "mouse");
        assert_eq!(buds_style(&key, "mouse"), BudsStyle::default());
        assert!(inst::delete_tree(HKCU, &key));
    }

    #[test]
    fn separate_is_offered_on_the_device_that_stayed() {
        let map = HashMap::from([("bt".to_string(), "24g".to_string())]);
        assert!(is_merged(&map, "bt")); // the joined connection, if still listed
        assert!(is_merged(&map, "24g")); // the kept device shown on the strip
        assert!(!is_merged(&map, "other"));
        assert_eq!(merged_members(&map, "24g"), vec!["bt"]);
        assert_eq!(merged_members(&map, "bt"), vec!["bt"]);
    }

    #[test]
    fn icon_colors() {
        for c in [IconColor::Taskbar, IconColor::Brand, IconColor::Rgb(0, 0, 0), IconColor::Rgb(12, 34, 56)] {
            assert_eq!(decode_color(encode_color(c)), c);
        }
        assert_eq!(icon_rgb(IconColor::Brand, 0x1532), Some((68, 214, 44)));
        assert_eq!(icon_rgb(IconColor::Brand, 0x3554), None);
        assert_eq!(decode_menu_id(MENU_BASE + ITEM_COLOR_PRESET + 1), Some((0, DeviceAction::IconColor(IconColor::Rgb(0, 120, 215)))));
        assert_eq!(decode_menu_id(MENU_BASE + STRIDE + ITEM_COLOR_CUSTOM), Some((1, DeviceAction::CustomColor)));
    }

    #[test]
    fn each_bud_low_on_its_own() {
        let mut s = DeviceStatus { connected: true, percent: 10, ..Default::default() };
        s.buds = Some(crate::device::Buds { left: 100, right: 10, left_charging: false, right_charging: false, case: None });
        assert_eq!(buds_low(&s, 15), Some((false, true)));
        s.buds = Some(crate::device::Buds { left: 8, right: -1, left_charging: true, right_charging: false, case: None });
        assert_eq!(buds_low(&s, 15), Some((false, false))); // charging, and not reported
        s.connected = false;
        s.buds = Some(crate::device::Buds { left: 5, right: 5, left_charging: false, right_charging: false, case: None });
        assert_eq!(buds_low(&s, 15), Some((false, false)));
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("  My   mouse \n"), Some("My mouse".into()));
        assert_eq!(clean_name("\t\r\n "), None);
        assert_eq!(clean_name(&"x".repeat(100)).unwrap().chars().count(), NAME_MAX);
        assert_eq!(clean_name("Słuchawki 🎧"), Some("Słuchawki 🎧".into()));
    }

    #[test]
    fn the_dashboard_look_is_kept_and_both_modes_remember_their_theme() {
        let key = format!(r"Software\BatteryHubTest-look-{}", std::process::id());
        assert_eq!(dashboard_look(&key), DashboardLook::default());
        let first = DashboardLook::default();
        assert_eq!((first.appearance, first.dark, first.light, first.scale, first.animations), (Appearance::System, "Onyx", "Pearl", 85, true));
        // Light with Prism, then dark with Black Vanilla, and back.
        let mut look = DashboardLook { appearance: Appearance::Light, light: "Prism", ..first };
        assert!(set_dashboard_look(&key, &look));
        assert_eq!(dashboard_look(&key).palette(false).name, "Prism");
        look = DashboardLook { appearance: Appearance::Dark, dark: "Black Vanilla", scale: 110, animations: false, ..dashboard_look(&key) };
        assert!(set_dashboard_look(&key, &look));
        assert_eq!(dashboard_look(&key), look);
        assert_eq!(dashboard_look(&key).palette(true).name, "Black Vanilla");
        look.appearance = Appearance::Light;
        assert_eq!(look.palette(false).name, "Prism");
        look.appearance = Appearance::System;
        assert_eq!((look.palette(true).name, look.palette(false).name), ("Prism", "Black Vanilla"), "follows Windows");
        // Values from elsewhere never break it: a theme of the other mode, a scale off the grid.
        let k = inst::create(HKCU, &sub(&key, DASHBOARD)).unwrap();
        assert!(k.set_string("DarkTheme", "Pearl") && k.set_string("LightTheme", "?") && k.set_string("Appearance", "") && k.set_dword("Scale", 87));
        let mended = dashboard_look(&key);
        assert_eq!((mended.dark, mended.light, mended.appearance, mended.scale), ("Onyx", "Pearl", Appearance::System, 85));
        assert!(!mended.animations);
        drop(k);
        assert!(inst::delete_tree(HKCU, &key));
    }

    #[test]
    fn names_survive_in_the_registry() {
        let sk = r"Software\BatteryHub-Test-Names";
        assert!(set_name(sk, "logi:unit:ABC", Some("Office mouse")));
        assert_eq!(names(sk).get("logi:unit:ABC").map(String::as_str), Some("Office mouse"));
        assert!(set_name(sk, "logi:unit:ABC", None));
        assert!(!names(sk).contains_key("logi:unit:ABC"));
        assert!(battery_alerts(sk, "x").notify); // default on
        assert!(hidden(sk).is_empty());
        assert!(set_hidden(sk, "x", true) && set_hidden(sk, "y", true));
        assert_eq!(hidden(sk), HashSet::from(["x".to_string(), "y".to_string()]));
        assert!(set_hidden(sk, "x", false));
        assert_eq!(hidden(sk), HashSet::from(["y".to_string()]));
        assert!(set_dword(sk, "Warn5", "x", 0));
        assert_eq!(battery_alerts(sk, "x"), crate::alerts::Preferences { notify: false, ..Default::default() });
        let prefs = crate::alerts::Preferences {
            notify: true,
            notify_threshold: 45,
            vibration: Some(crate::alerts::Vibration { product: (0x37D7, 0x2401), enabled: true, pattern: Default::default() }),
        };
        assert!(set_battery_alerts(sk, "x", prefs));
        assert_eq!(battery_alerts(sk, "x"), prefs);
        assert_eq!(threshold(sk, "x"), DEFAULT_THRESHOLD);
        forget_device(sk, "x");
        assert_eq!(battery_alerts(sk, "x"), Default::default());
        assert!(inst::delete_tree(HKCU, sk));
    }

    #[test]
    fn expired_devices_are_removed_from_known_and_seen() {
        let sk = format!(r"Software\BatteryHub-Test-Forget-{}", std::process::id());
        let now = FORGET_SECS + 2;
        assert!(set_known(&sk, "old", "Old mouse"));
        assert!(set_known(&sk, "recent", "Recent mouse"));
        assert!(set_known(&sk, "undated", "Undated mouse"));
        assert!(mark_seen(&sk, &["old".into()], 1));
        assert!(mark_seen(&sk, &["recent".into()], now));

        let gone = forget_unseen(&sk, now);
        assert_eq!(seen_times(&sk).get("undated"), Some(&now));
        assert!(mark_seen(&sk, &["recent".into()], now + 1));
        let gone_later = forget_unseen(&sk, now + FORGET_SECS + 1);
        let remaining_known = known(&sk);
        let remaining_seen = seen_times(&sk);
        assert!(inst::delete_tree(HKCU, &sk));
        assert_eq!(gone, vec!["old".to_string()]);
        assert_eq!(gone_later, vec!["undated".to_string()]);
        assert_eq!(remaining_known, vec![("recent".into(), "Recent mouse".into())]);
        assert_eq!(remaining_seen, HashMap::from([("recent".into(), now + 1)]));
    }

    #[test]
    fn legacy_receiver_binding_is_kept_for_the_original_receiver_only() {
        let sk = format!(r"Software\BatteryHub-Test-ReceiverKeys-{}", std::process::id());
        let first = "niceboy:fa02:container:a";
        let second = "niceboy:fa02:container:b";
        assert!(uses_legacy_receiver_key(&sk, "niceboy:fa02", first, true));
        assert!(!uses_legacy_receiver_key(&sk, "niceboy:fa02", second, false));
        assert!(!uses_legacy_receiver_key(&sk, "niceboy:fa02", second, true));
        assert!(uses_legacy_receiver_key(&sk, "niceboy:fa02", first, false));

        assert!(!uses_legacy_receiver_key(&sk, "ajazz:5c2f", "ajazz:5c2f:container:a", false));
        assert!(!uses_legacy_receiver_key(&sk, "ajazz:5c2f", "ajazz:5c2f:container:b", true));
        assert!(inst::delete_tree(HKCU, &sk));
    }

    #[test]
    fn new_devices_first_and_dragged_moves() {
        let k = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // New ones in front, in the order they came; known ones keep their saved place.
        assert_eq!(with_new_first(&k(&["a", "b"]), &k(&["x", "a", "y"])), k(&["x", "y", "a", "b"]));
        // Dragged from the first place to the third: the two between shift left.
        assert_eq!(moved(&k(&["a", "b", "c", "d"]), &k(&["gone"]), "a", "c"), k(&["b", "c", "a", "d", "gone"]));
        assert_eq!(moved(&k(&["a", "b", "c"]), &[], "c", "a"), k(&["c", "a", "b"]));
    }

    #[test]
    fn saved_order_and_swaps() {
        let k = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut keys = k(&["a", "b", "c", "new"]);
        apply_order(&mut keys, &k(&["c", "gone", "a", "b"]));
        assert_eq!(keys, k(&["c", "a", "b", "new"]));
        // c and new swap; "gone" (not connected) stays saved after them.
        let saved = swapped(&keys, &k(&["c", "gone", "a", "b"]), "c", "new");
        assert_eq!(saved, k(&["new", "a", "b", "c", "gone"]));
        assert_eq!(decode_menu_id(MENU_BASE + STRIDE + ITEM_MOVE_BACK), Some((1, DeviceAction::Move(false))));
        assert_eq!(decode_menu_id(MENU_BASE + ITEM_RESET_HISTORY), Some((0, DeviceAction::ResetHistory)));
    }
}
