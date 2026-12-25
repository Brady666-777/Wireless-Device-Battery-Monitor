//! The Mouse tab for every mouse: Razer keeps its own profile (`razer::mouse_profile`, unchanged);
//! any other mouse whose driver filled `DeviceStatus::mouse` gets a profile built from that, so the
//! tab shows exactly the settings that mouse offers on its current connection.
//!
//! Writes go back to the driver of the family that read the settings (Logitech HID++ for now).
use std::sync::Mutex;

use crate::device::{DeviceStatus, DpiState, MouseCaps};
use crate::drivers::razer::{self, DpiDashboardChange, DpiLimits, DpiOptions, MouseProfile};

const RAZER: u16 = 0x1532;
// Native razer.rs models (Viper V2 Pro + Viper V4 Pro) stay on their dedicated razer.rs path.
const NATIVE_RAZER_PIDS: [u16; 4] = [0x00A5, 0x00A6, 0x00E5, 0x00E6];

fn is_native_razer(hw: (u16, u16)) -> bool {
    hw.0 == RAZER && NATIVE_RAZER_PIDS.contains(&hw.1)
}

/// Mouse tab values of the control switch: the mouse's onboard profile, or this app.
pub const CONTROL_MOUSE: u16 = 1;
pub const CONTROL_APP: u16 = 2;
const HOST_CONTROL: [u16; 2] = [CONTROL_MOUSE, CONTROL_APP];

/// After the switch was confirmed: what can be changed follows who is in charge.
pub fn apply_host_control(caps: &mut MouseCaps, app: bool) {
    if caps.host_control.is_none() {
        return;
    }
    caps.host_control = Some(app);
    caps.dpi_writable = app && caps.dpi.is_some();
    caps.polling_writable = app && !caps.polling_rates.is_empty();
}

/// Reads (None) or sets who controls the mouse's settings; CONTROL_MOUSE / CONTROL_APP afterwards.
pub fn host_control(key: &str, hw: (u16, u16), requested: Option<u16>) -> Option<u16> {
    match hw.0 {
        0x046D => crate::drivers::logitech::mouse_host_control(key, requested),
        _ => None,
    }
}

fn non_razer_caps(status: &DeviceStatus) -> Option<&MouseCaps> {
    status.mouse.as_ref().filter(|_| status.hw.is_none_or(|hw| !is_native_razer(hw)))
}

/// The Mouse tab's profile for a device; replaces `razer::mouse_profile` at the call sites.
pub fn mouse_profile(status: &DeviceStatus, reported_dpi: bool) -> MouseProfile {
    match non_razer_caps(status) {
        Some(caps) => profile_from_caps(caps),
        None => razer::mouse_profile(status, reported_dpi),
    }
}

fn limits(caps: &MouseCaps) -> Option<DpiLimits> {
    caps.dpi.map(|(min, max, step)| DpiLimits { min, max, step: step.max(1) })
}

/// Sensors go up to 25,600 DPI and more, but nearly everyone stays below 3,200: on such a wide range
/// those values take most of the slider, as on the Viper. (Only how the slider is drawn and read.)
fn fine_range(limits: DpiLimits) -> Option<(u16, u8)> {
    const USUAL: u16 = 3200;
    (limits.max > 2 * USUAL && limits.accepts(USUAL)).then_some((USUAL, 70))
}

fn profile_from_caps(caps: &MouseCaps) -> MouseProfile {
    MouseProfile {
        model: (!caps.model.is_empty()).then(|| intern_str(&caps.model)),
        connection: (!caps.connection.is_empty()).then(|| intern_str(&caps.connection)),
        dpi: limits(caps).map(|limits| DpiOptions { editable: caps.dpi_writable, resizable: caps.dpi_writable && caps.dpi_stages_max > 1, switchable: false, limits, fine_range: fine_range(limits) }),
        // Only rates the mouse will take now: a rate the onboard profile owns is not offered.
        polling_rates: if caps.polling_writable { intern_u16_slice(&caps.polling_rates) } else { &[] },
        lift_off_levels: intern_u16_slice(&caps.lift_off_levels),
        auto_sleep_timeouts: intern_u16_slice(&caps.auto_sleep_timeouts),
        low_battery_thresholds: intern_u16_slice(&caps.low_battery_thresholds),
        host_control: if caps.host_control.is_some() { &HOST_CONTROL } else { &[] },
        ..Default::default()
    }
}

/// Whether the dashboard may ask for this DPI change; replaces `DpiDashboardChange::allowed`.
pub fn dpi_change_allowed(status: &DeviceStatus, change: DpiDashboardChange, dpi: &DpiState) -> bool {
    let Some(hw) = status.hw else { return false };
    let Some(caps) = non_razer_caps(status) else { return change.allowed(hw, dpi) };
    let accepts = |value: u16| caps.dpi_writable && limits(caps).is_some_and(|l| l.accepts(value));
    let stored = caps.dpi_writable && caps.dpi_stages_max > 1;
    match change {
        DpiDashboardChange::SetValue { token, value } => accepts(value) && dpi.stages.iter().any(|stage| stage.0 == token),
        DpiDashboardChange::Add(value) => stored && accepts(value) && dpi.stages.len() < usize::from(caps.dpi_stages_max),
        DpiDashboardChange::Remove(token) => stored && dpi.stages.len() > 1 && dpi.stages.iter().any(|stage| stage.0 == token),
        // No "one level / multiple levels" mode outside Razer: levels are added and removed.
        DpiDashboardChange::Mode(_) => false,
    }
}

/// A DPI change for a non-Razer mouse, run on a worker thread of the tray. The new DPI as the
/// mouse reports it, or None when the mouse refused or did not confirm.
pub fn change_dpi(key: &str, hw: (u16, u16), expected_count: usize, change: DpiDashboardChange) -> Option<DpiState> {
    use crate::drivers::logitech_mouse::StageChange;
    // Levels are numbered from 1 in the tab (tokens), slots from 0 in the mouse.
    let slot = |token: u8| token.checked_sub(1).map(usize::from);
    let change = match change {
        DpiDashboardChange::SetValue { token, value } => StageChange::Set { slot: slot(token)?, dpi: value },
        DpiDashboardChange::Add(value) => StageChange::Add(value),
        DpiDashboardChange::Remove(token) => StageChange::Remove(slot(token)?),
        DpiDashboardChange::Mode(_) => return None,
    };
    let state = match hw.0 {
        0x046D => crate::drivers::logitech::change_mouse_dpi(key, change).or_else(|| crate::drivers::openmouse::change_dpi(key, hw, change))?,
        _ => crate::drivers::openmouse::change_dpi(key, hw, change)?,
    };
    let expected = match change {
        StageChange::Set { .. } | StageChange::Select(_) => expected_count,
        StageChange::Add(_) => expected_count + 1,
        StageChange::Remove(_) => expected_count.checked_sub(1)?,
    };
    (state.stages.len() == expected).then_some(state)
}

/// Switches the active DPI stage on a non-Viper-V2-Pro mouse by its 1-based stage token.
pub fn select_dpi_stage(key: &str, hw: (u16, u16), token: u8) -> Option<DpiState> {
    let slot = usize::from(token.checked_sub(1)?);
    match hw.0 {
        // Logitech: the level becomes the profile's default, the one the mouse runs on.
        0x046D => crate::drivers::logitech::change_mouse_dpi(key, crate::drivers::logitech_mouse::StageChange::Select(slot))
            .or_else(|| crate::drivers::openmouse::select_dpi_stage(key, hw, slot)),
        _ => crate::drivers::openmouse::select_dpi_stage(key, hw, slot),
    }
}

/// Reads (requested None) or writes the polling rate of a non-Viper-V2-Pro mouse; the rate the
/// mouse reports afterwards.
pub fn polling_rate(key: &str, hw: (u16, u16), requested: Option<u16>) -> Option<u16> {
    match hw.0 {
        0x046D => crate::drivers::logitech::mouse_polling_rate(key, requested).or_else(|| crate::drivers::openmouse::polling_rate(key, hw, requested)),
        _ => crate::drivers::openmouse::polling_rate(key, hw, requested),
    }
}

/// Reads (requested None) or writes the sensor lift-off level (1 = Low, 2 = Medium, 3 = High).
pub fn lift_off(key: &str, hw: (u16, u16), requested: Option<u16>) -> Option<u16> {
    crate::drivers::openmouse::lift_off(key, hw, requested)
}

/// Reads (requested None) or writes the auto-sleep timeout in seconds.
pub fn auto_sleep(key: &str, hw: (u16, u16), requested: Option<u16>) -> Option<u16> {
    crate::drivers::openmouse::auto_sleep(key, hw, requested)
}

/// Reads (requested None) or writes the low-battery warning threshold in percent.
pub fn low_battery_threshold(key: &str, hw: (u16, u16), requested: Option<u16>) -> Option<u16> {
    crate::drivers::openmouse::low_battery_threshold(key, hw, requested)
}

/// True when the tray must answer this device's Mouse tab through this module, not Razer's.
pub fn handled_here(status: &DeviceStatus) -> bool {
    non_razer_caps(status).is_some()
}

// The profile hands out 'static slices and names; the few distinct ones are kept for the process.
fn intern_str(s: &str) -> &'static str {
    static NAMES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let Ok(mut names) = NAMES.lock() else { return "" };
    if let Some(&n) = names.iter().find(|&&n| n == s) {
        return n;
    }
    let n: &'static str = Box::leak(s.to_owned().into_boxed_str());
    names.push(n);
    n
}

fn intern_u16_slice(v: &[u16]) -> &'static [u16] {
    static SLICES: Mutex<Vec<&'static [u16]>> = Mutex::new(Vec::new());
    if v.is_empty() {
        return &[];
    }
    let Ok(mut all) = SLICES.lock() else { return &[] };
    if let Some(&r) = all.iter().find(|&&r| r == v) {
        return r;
    }
    let r: &'static [u16] = Box::leak(v.to_vec().into_boxed_slice());
    all.push(r);
    r
}

/// `MouseCaps` as one field of the dashboard's status line (no SEP, no newline).
pub fn encode_caps(c: &MouseCaps) -> String {
    let clean = |t: &str| t.replace([';', '\u{1F}', '\n'], " ");
    let join_u16 = |v: &[u16]| v.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
    let dpi = c.dpi.map(|(a, b, s)| format!("{a},{b},{s}")).unwrap_or_default();
    let rates = join_u16(&c.polling_rates);
    let host = c.host_control.map(|h| (h as u8).to_string()).unwrap_or_default();
    let mut parts = vec![
        clean(&c.family),
        clean(&c.model),
        clean(&c.connection),
        dpi,
        (c.dpi_writable as u8).to_string(),
        rates,
        (c.polling_writable as u8).to_string(),
        host,
        c.dpi_stages_max.to_string(),
    ];
    if !c.lift_off_levels.is_empty() || !c.auto_sleep_timeouts.is_empty() || !c.low_battery_thresholds.is_empty() {
        parts.push(join_u16(&c.lift_off_levels));
        parts.push(join_u16(&c.auto_sleep_timeouts));
        parts.push(join_u16(&c.low_battery_thresholds));
    }
    parts.join(";")
}

fn parse_u16_csv(s: Option<&&str>) -> Option<Vec<u16>> {
    match s.copied() {
        None | Some("") => Some(Vec::new()),
        Some(raw) => raw.split(',').map(str::parse).collect::<Result<Vec<u16>, _>>().ok(),
    }
}

pub fn decode_caps(raw: &str) -> Option<MouseCaps> {
    let f: Vec<&str> = raw.split(';').collect();
    if !(7..=12).contains(&f.len()) || f[0].is_empty() {
        return None;
    }
    let dpi = if f[3].is_empty() {
        None
    } else {
        let v: Vec<u16> = f[3].split(',').map(str::parse).collect::<Result<_, _>>().ok()?;
        match v[..] {
            [a, b, s] if a > 0 && a <= b && s > 0 => Some((a, b, s)),
            _ => return None,
        }
    };
    let stage_limit = if f[0] == crate::drivers::openmouse::mchose::FAMILY {
        crate::drivers::openmouse::mchose::A7_STAGES
    } else {
        crate::drivers::logitech_mouse::MAX_STAGES
    };
    let polling_rates = parse_u16_csv(f.get(5))?;
    let lift_off_levels = parse_u16_csv(f.get(9))?;
    let auto_sleep_timeouts = parse_u16_csv(f.get(10))?;
    let low_battery_thresholds = parse_u16_csv(f.get(11))?;
    Some(MouseCaps {
        family: f[0].into(),
        model: f[1].into(),
        connection: f[2].into(),
        dpi,
        dpi_writable: f[4] == "1",
        polling_rates,
        polling_writable: f[6] == "1",
        host_control: match f.get(7).copied() {
            Some("1") => Some(true),
            Some("0") => Some(false),
            None | Some("") => None,
            Some(_) => return None,
        },
        dpi_stages_max: match f.get(8) {
            None | Some(&"") => 0,
            Some(v) => v.parse().ok().filter(|&n: &u8| usize::from(n) <= stage_limit)?,
        },
        lift_off_levels,
        auto_sleep_timeouts,
        low_battery_thresholds,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::DeviceKind;

    fn logi(caps: MouseCaps) -> DeviceStatus {
        DeviceStatus {
            key: "logi:unit:4093AAAA".into(),
            kind: DeviceKind::Mouse,
            hw: Some((0x046D, 0xC547)),
            dpi: Some(DpiState { active: 0, stages: vec![(1, 1600)] }),
            mouse: Some(caps),
            ..Default::default()
        }
    }

    fn superlight2() -> MouseCaps {
        MouseCaps {
            family: "logitech-hidpp".into(),
            model: "Logitech G PRO X SUPERLIGHT 2".into(),
            connection: "Logitech receiver".into(),
            dpi: Some((100, 32000, 50)),
            dpi_writable: true,
            polling_rates: vec![125, 250, 500, 1000, 2000, 4000, 8000],
            polling_writable: true,
            host_control: Some(true),
            dpi_stages_max: 0,
            lift_off_levels: Vec::new(),
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        }
    }

    #[test]
    fn profile_shows_only_what_the_mouse_offers() {
        let p = mouse_profile(&logi(superlight2()), false);
        assert_eq!(p.model, Some("Logitech G PRO X SUPERLIGHT 2"));
        assert_eq!(p.connection, Some("Logitech receiver"));
        assert_eq!(p.polling_rates, [125, 250, 500, 1000, 2000, 4000, 8000]);
        let dpi = p.dpi.unwrap();
        assert!(dpi.editable && !dpi.resizable && !dpi.switchable);
        assert_eq!((dpi.limits.min, dpi.limits.max, dpi.limits.step), (100, 32000, 50));
        // Razer-only settings stay hidden.
        assert!(p.lift_off_levels.is_empty() && p.lift_off_pairs.is_empty() && p.auto_sleep_timeouts.is_empty() && p.low_battery_thresholds.is_empty());
    }

    #[test]
    fn onboard_mode_on_a_receiver_is_read_only() {
        let caps = MouseCaps { dpi_writable: false, polling_writable: false, ..superlight2() };
        let status = logi(caps);
        let p = mouse_profile(&status, false);
        assert!(!p.dpi.unwrap().editable);
        assert!(p.polling_rates.is_empty());
        assert!(!dpi_change_allowed(&status, DpiDashboardChange::SetValue { token: 1, value: 800 }, status.dpi.as_ref().unwrap()));
    }

    #[test]
    fn dpi_changes_for_one_live_value() {
        let status = logi(superlight2());
        let dpi = status.dpi.clone().unwrap();
        assert!(dpi_change_allowed(&status, DpiDashboardChange::SetValue { token: 1, value: 800 }, &dpi));
        assert!(!dpi_change_allowed(&status, DpiDashboardChange::SetValue { token: 1, value: 825 }, &dpi)); // off the grid
        assert!(!dpi_change_allowed(&status, DpiDashboardChange::SetValue { token: 1, value: 50 }, &dpi)); // below min
        assert!(!dpi_change_allowed(&status, DpiDashboardChange::SetValue { token: 2, value: 800 }, &dpi)); // no such stage
        assert!(!dpi_change_allowed(&status, DpiDashboardChange::Add(800), &dpi));
        assert!(!dpi_change_allowed(&status, DpiDashboardChange::Remove(1), &dpi));
    }

    #[test]
    fn razer_keeps_its_own_profile() {
        let mut viper = DeviceStatus { key: "razer:00a6".into(), kind: DeviceKind::Mouse, hw: Some((0x1532, 0x00A6)), ..Default::default() };
        let before = razer::mouse_profile(&viper, false);
        viper.mouse = Some(superlight2()); // even with caps set, Razer is never routed here
        assert_eq!(mouse_profile(&viper, false), before);
        assert!(!handled_here(&viper));
    }

    #[test]
    fn mouse_without_caps_falls_back() {
        let status = DeviceStatus { kind: DeviceKind::Mouse, hw: Some((0x046D, 0xC547)), ..Default::default() };
        assert_eq!(mouse_profile(&status, false), razer::mouse_profile(&status, false));
    }

    #[test]
    fn control_switch_shows_and_unlocks() {
        let onboard = MouseCaps { dpi_writable: false, polling_writable: false, host_control: Some(false), ..superlight2() };
        let p = mouse_profile(&logi(onboard.clone()), false);
        assert_eq!(p.host_control, [CONTROL_MOUSE, CONTROL_APP]);
        assert!(!p.dpi.unwrap().editable && p.polling_rates.is_empty());
        let mut caps = onboard;
        apply_host_control(&mut caps, true);
        let p = mouse_profile(&logi(caps.clone()), false);
        assert!(p.dpi.unwrap().editable && p.polling_rates.len() == 7);
        apply_host_control(&mut caps, false);
        assert!(!caps.dpi_writable && !caps.polling_writable && caps.host_control == Some(false));
        // No switch on a cable (host_control None): nothing offered, nothing changed.
        let mut cable = MouseCaps { host_control: None, ..superlight2() };
        apply_host_control(&mut cable, false);
        assert!(cable.dpi_writable && mouse_profile(&logi(cable), false).host_control.is_empty());
        // Razer never gets the switch.
        assert!(razer::mouse_profile(&DeviceStatus { hw: Some((0x1532, 0x00A6)), kind: DeviceKind::Mouse, ..Default::default() }, false).host_control.is_empty());
    }

    #[test]
    fn stored_levels_can_be_added_and_removed() {
        let caps = MouseCaps { host_control: None, dpi_stages_max: 5, ..superlight2() };
        let mut status = logi(caps.clone());
        status.dpi = Some(DpiState { active: 1, stages: vec![(1, 800), (2, 1600)] });
        let dpi = status.dpi.clone().unwrap();
        let p = mouse_profile(&status, false);
        let opts = p.dpi.unwrap();
        assert!(opts.editable && opts.resizable && !opts.switchable);
        assert!(p.host_control.is_empty()); // levels live in the profile: no switch
        assert!(dpi_change_allowed(&status, DpiDashboardChange::Add(3200), &dpi));
        assert!(dpi_change_allowed(&status, DpiDashboardChange::Remove(2), &dpi));
        assert!(!dpi_change_allowed(&status, DpiDashboardChange::Remove(3), &dpi));
        assert!(!dpi_change_allowed(&status, DpiDashboardChange::Mode(razer::DpiMode::Single), &dpi));
        let full = DpiState { active: 0, stages: (1..=5).map(|t| (t, 400 * t as u16)).collect() };
        assert!(!dpi_change_allowed(&status, DpiDashboardChange::Add(3200), &full)); // five slots
        let one = DpiState { active: 0, stages: vec![(1, 800)] };
        assert!(!dpi_change_allowed(&status, DpiDashboardChange::Remove(1), &one)); // keep one
        let back = decode_caps(&encode_caps(&caps)).unwrap();
        assert_eq!(back.dpi_stages_max, 5);
        assert_eq!(decode_caps("x;m;c;;0;;0;;9"), None);
    }

    #[test]
    fn caps_round_trip() {
        let c = MouseCaps { model: "Odd; name".into(), ..superlight2() };
        let back = decode_caps(&encode_caps(&c)).unwrap();
        assert_eq!(back, MouseCaps { model: "Odd  name".into(), ..superlight2() });
        let none = MouseCaps { family: "x".into(), ..Default::default() };
        assert_eq!(decode_caps(&encode_caps(&none)), Some(none));
        let older = "x;m;c;;0;;0"; // a status line from before the switch existed
        assert_eq!(decode_caps(older).unwrap().host_control, None);
        for bad in ["", "a;b", "x;m;c;1,2;1;;1", "x;m;c;300,200,1;1;;1", "x;m;c;;1;fast;1", "x;m;c;;0;;0;2"] {
            assert_eq!(decode_caps(bad), None, "{bad}");
        }
    }
}
