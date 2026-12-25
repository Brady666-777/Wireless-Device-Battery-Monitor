//! VAXEE Control Center v3.6 HID feature-report protocol (report ID 0x0E, 63-byte payload).
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/vaxee/index.ts & src/drivers/vaxee/hid.ts.
//! - VID 0x3057, usage page 0xFF05, usage 0x01, feature report 0x0E (64 bytes incl. report ID).
//! - Request: `[0x0E, 0xA5, cmd, write?2:1, len, data...]`
//! - Read reply: `[0x0E?, 0xA5, cmd, 0x01, len, data...]`
//! - Write ack:  `[0x0E?, 0xA5, cmd, 0x03, 0x01, ...]` followed by read-back verification.
//! - Commands: 0x02 dpiStage (1..=4), 0x04 dpiValue ([stage, lo, hi]), 0x07 polling (1=500..5=8000),
//!   0x09 lod (1=Low, 2=High), 0x0A mousePid (u16 LE), 0x0B battery (steps*5), 0x10 charging.
use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, make_dpi_state};
use crate::hid::HidColl;

pub const FAMILY: &str = "vaxee";
pub const VAXEE_VID: u16 = 0x3057;
const USAGE_PAGE: u16 = 0xFF05;
const USAGE: u16 = 0x01;
const REPORT_ID: u8 = 0x0E;
const REPORT_LEN: usize = 64; // report ID + 63 bytes

const CMD_DPI_STAGE: u8 = 0x02;
const CMD_DPI_VALUE: u8 = 0x04;
const CMD_POLLING: u8 = 0x07;
const CMD_LOD: u8 = 0x09;
const CMD_MOUSE_PID: u8 = 0x0A;
const CMD_BATTERY: u8 = 0x0B;
const CMD_CHARGING: u8 = 0x10;

const DPI_MIN: u16 = 100;
const DPI_MAX: u16 = 26_000;
const DPI_STEP: u16 = 50;
const DPI_STAGES: usize = 4;

const KNOWN_PIDS: &[u16] = &[
    0x0005, 0x1001, 0x1002, 0x1003, 0x1004, 0x1005, 0x1006, 0x1007, 0x1008,
    0x1009, 0x1010, 0x1011, 0x1012, 0x1013, 0x1014, 0x1015, 0x2001, 0x2002,
];

fn is_receiver(pid: u16) -> bool {
    matches!(pid, 0x0005 | 0x1001 | 0x1002 | 0x2001 | 0x2002)
}

pub fn model_name(pid: u16) -> Option<&'static str> {
    Some(match pid {
        0x1003 => "VAXEE XE Wireless",
        0x1004 => "VAXEE NP-01S Wireless",
        0x1005 => "VAXEE AX Wireless",
        0x1006 => "VAXEE NP-01 Wireless",
        0x1007 => "VAXEE XE-S Wireless",
        0x1008 => "VAXEE XE-S-L Wireless",
        0x1009 => "VAXEE x Ninjutso Sora",
        0x1010 => "VAXEE E1 Wireless",
        0x1011 => "VAXEE NP-01S V2 Wireless",
        0x1012 => "VAXEE XE V2 Wireless",
        0x1013 => "VAXEE NP-01S Ergo Wireless",
        0x1014 => "VAXEE NP-01S V3 Wireless",
        0x1015 => "VAXEE NP-01 Ergo Wireless",
        _ => return None,
    })
}

fn supported_polling_rates(pid: u16) -> Vec<u16> {
    if matches!(pid, 0x1002 | 0x2001 | 0x2002) {
        vec![500, 1000, 2000, 4000]
    } else {
        vec![500, 1000]
    }
}

fn polling_from_code(code: u8) -> Option<u16> {
    match code {
        1 => Some(500),
        2 => Some(1000),
        3 => Some(2000),
        4 => Some(4000),
        5 => Some(8000),
        _ => None,
    }
}

fn polling_to_code(hz: u16) -> Option<u8> {
    match hz {
        500 => Some(1),
        1000 => Some(2),
        2000 => Some(3),
        4000 => Some(4),
        8000 => Some(5),
        _ => None,
    }
}

pub fn build_packet(cmd: u8, len: u8, values: &[u8], write: bool) -> [u8; REPORT_LEN] {
    let mut pkt = [0u8; REPORT_LEN];
    pkt[0] = REPORT_ID;
    pkt[1] = 0xA5;
    pkt[2] = cmd;
    pkt[3] = if write { 2 } else { 1 };
    pkt[4] = len;
    let n = values.len().min(REPORT_LEN - 5);
    pkt[5..5 + n].copy_from_slice(&values[..n]);
    pkt
}

pub fn parse_reply<'a>(raw: &'a [u8], cmd: u8, min_len: usize) -> Option<&'a [u8]> {
    let off = usize::from(raw.first() == Some(&REPORT_ID));
    if raw.len() < off + 4 || raw[off] != 0xA5 || raw[off + 1] != cmd || raw[off + 2] != 0x01 {
        return None;
    }
    let len = usize::from(raw[off + 3]);
    if len < min_len || raw.len() < off + 4 + len {
        return None;
    }
    Some(&raw[off + 4..off + 4 + len])
}

fn exchange_read(io: &dyn HidIo, cmd: u8, len: u8, values: &[u8], min_len: usize) -> Option<Vec<u8>> {
    let pkt = build_packet(cmd, len, values, false);
    if !io.set_feature(&pkt) {
        return None;
    }
    io.pause(100);
    for attempt in 0..3 {
        if let Some(raw) = io.get_feature(REPORT_ID)
            && let Some(data) = parse_reply(&raw, cmd, min_len)
        {
            return Some(data.to_vec());
        }
        if attempt < 2 {
            io.pause(120);
        }
    }
    None
}

fn exchange_write(io: &dyn HidIo, cmd: u8, len: u8, values: &[u8]) -> bool {
    let pkt = build_packet(cmd, len, values, true);
    if !io.set_feature(&pkt) {
        return false;
    }
    io.pause(100);
    let _ = io.get_feature(REPORT_ID);
    true
}

fn read_dpi_state(io: &dyn HidIo) -> Option<DpiState> {
    let active_1 = *exchange_read(io, CMD_DPI_STAGE, 1, &[], 1)?.first()?;
    if !(1..=DPI_STAGES as u8).contains(&active_1) {
        return None;
    }
    let mut values = Vec::with_capacity(DPI_STAGES);
    for stage in 1..=DPI_STAGES as u8 {
        let data = exchange_read(io, CMD_DPI_VALUE, 3, &[stage], 3)?;
        if data[0] != stage {
            return None;
        }
        values.push(u16::from_le_bytes([data[1], data[2]]));
    }
    make_dpi_state(&values, usize::from(active_1 - 1))
}

pub struct VaxeeDriver;
pub static DRIVER: VaxeeDriver = VaxeeDriver;

impl FamilyDriver for VaxeeDriver {
    fn id(&self) -> &'static str {
        FAMILY
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == VAXEE_VID
            && KNOWN_PIDS.contains(&coll.pid)
            && coll.usage_page == USAGE_PAGE
            && coll.usage_id == USAGE
            && coll.feat_len() >= 64
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, product_name: &str) -> Option<OpenMouseState> {
        let pid_bytes = exchange_read(io, CMD_MOUSE_PID, 2, &[], 2)?;
        let mouse_pid = u16::from_le_bytes([pid_bytes[0], pid_bytes[1]]);
        let dpi = read_dpi_state(io)?;
        let model = model_name(mouse_pid)
            .or_else(|| model_name(coll.pid))
            .map(str::to_owned)
            .unwrap_or_else(|| if product_name.is_empty() { "VAXEE mouse".into() } else { product_name.to_owned() });
        let connection = if is_receiver(coll.pid) { "2.4 GHz receiver" } else { "USB cable" };
        let battery = exchange_read(io, CMD_BATTERY, 1, &[], 1).and_then(|b| {
            let steps = b[0];
            (steps <= 20).then(|| {
                let chg = exchange_read(io, CMD_CHARGING, 1, &[], 1).is_some_and(|c| c[0] != 0);
                (i32::from(steps) * 5, chg)
            })
        });
        let caps = MouseCaps {
            family: FAMILY.into(),
            model,
            connection: connection.into(),
            dpi: Some((DPI_MIN, DPI_MAX, DPI_STEP)),
            dpi_writable: true,
            polling_rates: supported_polling_rates(coll.pid),
            polling_writable: true,
            host_control: None,
            dpi_stages_max: 0, // fixed 4 stages (count not resizable)
            lift_off_levels: vec![1, 3], // Low / High
            auto_sleep_timeouts: Vec::new(),
            low_battery_thresholds: Vec::new(),
        };
        Some(OpenMouseState { caps, dpi: Some(dpi), battery })
    }

    fn change_dpi(&self, _coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let StageChange::Set { slot, dpi } = change else { return None };
        if slot >= DPI_STAGES || !(DPI_MIN..=DPI_MAX).contains(&dpi) || !(dpi - DPI_MIN).is_multiple_of(DPI_STEP) {
            return None;
        }
        let stage = (slot + 1) as u8;
        let [lo, hi] = dpi.to_le_bytes();
        if !exchange_write(io, CMD_DPI_VALUE, 3, &[stage, lo, hi]) {
            return None;
        }
        let after = read_dpi_state(io)?;
        (after.stages.get(slot).map(|s| s.1) == Some(dpi)).then_some(after)
    }

    fn select_dpi_stage(&self, _coll: &HidColl, io: &dyn HidIo, slot: usize) -> Option<DpiState> {
        if slot >= DPI_STAGES {
            return None;
        }
        let stage = (slot + 1) as u8;
        if !exchange_write(io, CMD_DPI_STAGE, 1, &[stage]) {
            return None;
        }
        let after = read_dpi_state(io)?;
        (after.active == slot).then_some(after)
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(hz) = requested {
            if !supported_polling_rates(coll.pid).contains(&hz) {
                return None;
            }
            let code = polling_to_code(hz)?;
            if !exchange_write(io, CMD_POLLING, 1, &[code]) {
                return None;
            }
        }
        let raw = *exchange_read(io, CMD_POLLING, 1, &[], 1)?.first()?;
        let got = polling_from_code(raw)?;
        requested.is_none_or(|r| r == got).then_some(got)
    }

    fn lift_off(&self, _coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if let Some(lvl) = requested {
            let code = match lvl {
                1 => 1u8, // Low
                3 => 2u8, // High
                _ => return None,
            };
            if !exchange_write(io, CMD_LOD, 1, &[code]) {
                return None;
            }
        }
        let raw = *exchange_read(io, CMD_LOD, 1, &[], 1)?.first()?;
        let got = match raw {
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

    fn simulated_vaxee(mouse_pid: u16) -> MockHid {
        struct Sim {
            mouse_pid: u16,
            active: u8,
            dpis: [u16; 4],
            poll_code: u8,
            lod_code: u8,
            batt_steps: u8,
            charging: u8,
        }
        let st = Rc::new(RefCell::new(Sim {
            mouse_pid,
            active: 2,
            dpis: [400, 800, 1600, 3200],
            poll_code: 2, // 1000 Hz
            lod_code: 1,  // Low
            batt_steps: 17, // 85%
            charging: 0,
        }));
        let st_c = Rc::clone(&st);
        MockHid::new().on_feature(move |req, q| {
            let mut s = st_c.borrow_mut();
            let cmd = req[2];
            let rw = req[3];
            let mut rep = vec![0u8; REPORT_LEN];
            rep[0] = REPORT_ID;
            rep[1] = 0xA5;
            rep[2] = cmd;
            if rw == 2 {
                // write
                match cmd {
                    CMD_DPI_STAGE => s.active = req[5],
                    CMD_DPI_VALUE => {
                        let idx = usize::from(req[5].saturating_sub(1));
                        if idx < 4 {
                            s.dpis[idx] = u16::from_le_bytes([req[6], req[7]]);
                        }
                    }
                    CMD_POLLING => s.poll_code = req[5],
                    CMD_LOD => s.lod_code = req[5],
                    _ => {}
                }
                rep[3] = 0x03;
                rep[4] = 0x01;
                rep[5] = 0x01;
            } else {
                rep[3] = 0x01;
                match cmd {
                    CMD_MOUSE_PID => {
                        rep[4] = 2;
                        rep[5..7].copy_from_slice(&s.mouse_pid.to_le_bytes());
                    }
                    CMD_DPI_STAGE => {
                        rep[4] = 1;
                        rep[5] = s.active;
                    }
                    CMD_DPI_VALUE => {
                        let stage = req[5];
                        let idx = usize::from(stage.saturating_sub(1));
                        rep[4] = 3;
                        rep[5] = stage;
                        rep[6..8].copy_from_slice(&s.dpis[idx].to_le_bytes());
                    }
                    CMD_POLLING => {
                        rep[4] = 1;
                        rep[5] = s.poll_code;
                    }
                    CMD_LOD => {
                        rep[4] = 1;
                        rep[5] = s.lod_code;
                    }
                    CMD_BATTERY => {
                        rep[4] = 1;
                        rep[5] = s.batt_steps;
                    }
                    CMD_CHARGING => {
                        rep[4] = 1;
                        rep[5] = s.charging;
                    }
                    _ => {}
                }
            }
            q.push_back(rep);
        })
    }

    #[test]
    fn vaxee_probe_edit_polling_and_lod_simulated() {
        let c = coll(VAXEE_VID, 0x2001, USAGE_PAGE, USAGE, 0, 0, 64);
        assert!(DRIVER.matches(&c));
        let io = simulated_vaxee(0x1012); // XE V2 Wireless
        let state = DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(state.caps.model, "VAXEE XE V2 Wireless");
        assert_eq!(state.caps.connection, "2.4 GHz receiver");
        assert_eq!(state.caps.polling_rates, vec![500, 1000, 2000, 4000]);
        assert_eq!(state.caps.lift_off_levels, vec![1, 3]);
        assert_eq!(state.battery, Some((85, false)));
        let dpi = state.dpi.unwrap();
        assert_eq!(dpi.active, 1);
        assert_eq!(dpi.stages, vec![(1, 400), (2, 800), (3, 1600), (4, 3200)]);

        // Edit stage 2 -> 1200 DPI
        let after = DRIVER.change_dpi(&c, &io, StageChange::Set { slot: 1, dpi: 1200 }).unwrap();
        assert_eq!(after.stages[1], (2, 1200));
        // Select stage 3
        let switched = DRIVER.select_dpi_stage(&c, &io, 2).unwrap();
        assert_eq!(switched.active, 2);
        // Polling rate -> 4000 Hz
        assert_eq!(DRIVER.polling_rate(&c, &io, None), Some(1000));
        assert_eq!(DRIVER.polling_rate(&c, &io, Some(4000)), Some(4000));
        // Wired PID 0x1012 rejects 4000 Hz
        let wired = coll(VAXEE_VID, 0x1012, USAGE_PAGE, USAGE, 0, 0, 64);
        assert_eq!(DRIVER.polling_rate(&wired, &io, Some(4000)), None);
        // LOD Low -> High
        assert_eq!(DRIVER.lift_off(&c, &io, None), Some(1));
        assert_eq!(DRIVER.lift_off(&c, &io, Some(3)), Some(3));
    }
}
