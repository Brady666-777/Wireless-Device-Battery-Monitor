//! RAWM HUB HID protocol (VID 0x1915, usage page 0xFF00 / usage 0x01, 64-byte framed stream).
//!
//! Protocol facts (clean-room Rust implementation; OpenMouse is AGPL-3.0, its code is not copied):
//! Source: @openmouse/protocol src/rawm/index.ts & src/drivers/rawm/hid.ts.
//! - Framed 64-byte output/input reports (report ID 0):
//!   - Wired:    `[0x80 | len, payload...]`
//!   - Receiver: `[0xC0 | ch(0), 0x80 | len, payload...]`
//! - Query packet: `[0x01, 0x0D, 0x03, 0, 0, unix_ts_le64]`
//! - Response stream: `FF FF FF FF` sync, then 2-byte header `(len_hi<<4)|0x02, len_lo`, then JSON.
//! - Write mouse params: command `0x03, len, 0x15, ...` (CRC16-CCITT wrapped with `0x24` when `crc:1`).
//! - Write sleep timeout: command `0x03, len, 0x21, sec_lo, sec_hi`.
use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::drivers::openmouse::{FamilyDriver, HidIo, OpenMouseState, make_dpi_state};
use crate::hid::HidColl;

pub const FAMILY: &str = "rawm";
pub const RAWM_VID: u16 = 0x1915;
const USAGE_PAGE: u16 = 0xFF00;
const USAGE: u16 = 0x01;
const PACKET_SIZE: usize = 64;

const DPI_MIN: u16 = 50;
const DPI_MAX: u16 = 42_000;
const DPI_STEP: u16 = 50;
const POLLING_RATES: &[u16] = &[125, 250, 500, 1000, 2000, 4000, 8000];
const SLEEP_TIMEOUTS: &[u16] = &[60, 120, 180, 300, 600, 900];

pub fn device_info(pid: u16) -> Option<(&'static str, bool)> {
    Some(match pid {
        0x2328 => ("RAWM Blade 1", false),
        0x2329 => ("RAWM ML01", false),
        0x232A => ("RAWM receiver", true),
        0x232B => ("RAWM 8K receiver", true),
        0x232C => ("RAWM MH01", false),
        0x232D => ("RAWM SL01", false),
        0x232E | 0x232F => ("RAWM SH01", false),
        0x2330 | 0x2332 => ("RAWM SH01 Pro", false),
        0x2331 => ("RAWM MH01 Pro", false),
        0x2333 => ("RAWM ES21", false),
        0x2334 => ("RAWM ES21 Pro", false),
        0x2335 => ("RAWM 8K receiver", true),
        0x2336 => ("RAWM DH8 receiver", true),
        0x2337 => ("RAWM ES21M", false),
        0x2338 => ("RAWM ER21 Pro", false),
        0x2339 => ("RAWM ER21M", false),
        _ => return None,
    })
}

#[derive(Clone, Debug, Default)]
pub struct RawmIdentity {
    pub device_name: Option<String>,
    pub battery: Option<i32>,
    pub charging: bool,
    pub dpi: Option<u32>,
    pub polling_rate: Option<u16>,
    pub dpi_levels: Vec<u32>,
    pub power_mode: u8,
    pub lod: Option<u8>,
    pub key_delay: Vec<u8>,
    pub motion_sync: Option<bool>,
    pub angle_tuning: Option<i8>,
    pub angle_snapping: Option<bool>,
    pub ripple_control: Option<bool>,
    pub sleep_time: Option<u16>,
    pub wired: Option<bool>,
    pub light: u8,
    pub cpi_level_colors: Vec<u8>,
    pub onboard: u8,
    pub tx_output_power: u8,
    pub battery_levels: Vec<u16>,
    pub auto_tx_power: u8,
    pub onboard_status: Vec<u8>,
    pub glass_mode_enabled: u8,
    pub crc_supported: bool,
}

pub fn crc16(bytes: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in bytes {
        crc = crc.rotate_right(8);
        crc ^= u16::from(b);
        crc ^= (crc & 0xFF) >> 4;
        crc ^= crc << 12;
        crc ^= (crc & 0xFF) << 5;
    }
    crc
}

fn finish_command(mut cmd: Vec<u8>, crc_supported: bool) -> Vec<u8> {
    let len = cmd.len();
    cmd[0] = (((len >> 4) & 0xF0) as u8) | (cmd[0] & 0x0F);
    cmd[1] = (len & 0xFF) as u8;
    if !crc_supported {
        return cmd;
    }
    let c = crc16(&cmd);
    let total = len + 5;
    let mut wrapped = Vec::with_capacity(total);
    wrapped.push((((total >> 4) & 0xF0) as u8) | 0x03);
    wrapped.push((total & 0xFF) as u8);
    wrapped.push(0x24);
    wrapped.push((c & 0xFF) as u8);
    wrapped.push((c >> 8) as u8);
    wrapped.extend_from_slice(&cmd);
    wrapped
}

pub fn build_query(timestamp_sec: u64) -> [u8; 13] {
    let mut pkt = [0u8; 13];
    pkt[0] = 0x01;
    pkt[1] = 13;
    pkt[2] = 0x03;
    pkt[5..13].copy_from_slice(&timestamp_sec.to_le_bytes());
    pkt
}

pub fn frame_events(payload: &[u8], channel: Option<u8>) -> Vec<[u8; PACKET_SIZE + 1]> {
    let max_chunk = if channel.is_some() { 62 } else { 63 };
    let mut out = Vec::new();
    for chunk in payload.chunks(max_chunk) {
        let mut pkt = [0u8; PACKET_SIZE + 1]; // leading report ID 0
        if let Some(ch) = channel {
            pkt[1] = 0xC0 | (ch & 0x3F);
            pkt[2] = 0x80 | (chunk.len() as u8);
            pkt[3..3 + chunk.len()].copy_from_slice(chunk);
        } else {
            pkt[1] = 0x80 | (chunk.len() as u8);
            pkt[2..2 + chunk.len()].copy_from_slice(chunk);
        }
        out.push(pkt);
    }
    out
}

pub fn extract_event_payload<'a>(report: &'a [u8], channel: Option<u8>) -> Option<&'a [u8]> {
    if report.is_empty() {
        return None;
    }
    let mut off = 0usize;
    if (report[0] & 0xC0) == 0xC0 {
        if let Some(ch) = channel && (report[0] & 0x3F) != ch {
            return None;
        }
        off = 1;
    }
    if report.len() <= off || (report[off] & 0xC0) != 0x80 {
        return None;
    }
    let len = usize::from(report[off] & 0x3F);
    report.get(off + 1..off + 1 + len)
}

// Lightweight zero-dependency JSON field extractors for RAWM's flat telemetry object.
fn json_find_value<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let mut rest = json;
    while let Some(pos) = rest.find(&needle) {
        let after = rest[pos + needle.len()..].trim_start();
        if let Some(val) = after.strip_prefix(':') {
            return Some(val.trim_start());
        }
        rest = &rest[pos + needle.len()..];
    }
    None
}

fn json_i64(json: &str, key: &str) -> Option<i64> {
    let s = json_find_value(json, key)?;
    let end = s.find(|c: char| !c.is_ascii_digit() && c != '-').unwrap_or(s.len());
    s[..end].parse().ok()
}

fn json_str(json: &str, key: &str) -> Option<String> {
    let s = json_find_value(json, key)?.strip_prefix('"')?;
    let end = s.find('"')?;
    Some(s[..end].to_owned())
}

fn json_u32_array(json: &str, key: &str) -> Vec<u32> {
    let Some(s) = json_find_value(json, key).and_then(|v| v.strip_prefix('[')) else { return Vec::new() };
    let Some(end) = s.find(']') else { return Vec::new() };
    s[..end].split(',').filter_map(|p| p.trim().parse::<u32>().ok()).collect()
}

pub fn parse_identity_json(json: &str) -> Option<RawmIdentity> {
    if !json.trim_start().starts_with('{') {
        return None;
    }
    let battery_levels: Vec<u16> = {
        let arr = json_u32_array(json, "bl");
        if arr.is_empty() {
            vec![0x1004, 0x0FA0, 0x0F6E, 0x0F3C, 0x0F0A, 0x0ED8, 0x0EA6, 0x0E74, 0x0DAC, 0x0CE4, 0x0C1C]
        } else {
            arr.into_iter().map(|v| v as u16).collect()
        }
    };
    let onboard_status: Vec<u8> = {
        let arr = json_u32_array(json, "ocs");
        if arr.is_empty() { vec![0x84, 0x82, 0x83, 0x81] } else { arr.into_iter().map(|v| v as u8).collect() }
    };
    let gm_arr = json_u32_array(json, "gm");
    let glass_mode_enabled = if gm_arr.len() >= 2 {
        gm_arr[1] as u8
    } else if json_i64(json, "gm").is_some() {
        1
    } else {
        0
    };
    Some(RawmIdentity {
        device_name: json_str(json, "dn"),
        battery: json_i64(json, "battery").map(|v| v as i32),
        charging: json_i64(json, "chr").is_some_and(|v| v != 0),
        dpi: json_i64(json, "cpi").map(|v| v as u32),
        polling_rate: json_i64(json, "polling").map(|v| v as u16),
        dpi_levels: json_u32_array(json, "cpi_l"),
        power_mode: json_i64(json, "pm").map_or(2, |v| v as u8),
        lod: json_i64(json, "lod").map(|v| v as u8),
        key_delay: json_u32_array(json, "kd").into_iter().map(|v| v as u8).collect(),
        motion_sync: json_i64(json, "ms").map(|v| v != 0),
        angle_tuning: json_i64(json, "at").map(|v| (v & 0xFF) as i8),
        angle_snapping: json_i64(json, "as").map(|v| v != 0),
        ripple_control: json_i64(json, "rctrl").map(|v| v != 0),
        sleep_time: json_i64(json, "st").map(|v| v as u16),
        wired: json_i64(json, "wired").map(|v| v != 0),
        light: json_i64(json, "light").map_or(0x30, |v| v as u8),
        cpi_level_colors: json_u32_array(json, "cpi_l_c").into_iter().map(|v| v as u8).collect(),
        onboard: json_i64(json, "ob").map_or(0, |v| v as u8),
        tx_output_power: json_i64(json, "top").map_or(0xFF, |v| v as u8),
        battery_levels,
        auto_tx_power: json_i64(json, "atp").map_or(1, |v| v as u8),
        onboard_status,
        glass_mode_enabled,
        crc_supported: json_i64(json, "crc").is_some_and(|v| v != 0),
    })
}

pub fn parse_query_stream(stream: &[u8]) -> Option<RawmIdentity> {
    if stream.len() < 6 {
        return None;
    }
    for i in 0..=stream.len() - 6 {
        if stream[i..i + 4] != [0xFF, 0xFF, 0xFF, 0xFF] {
            continue;
        }
        let s = i + 4;
        if (stream[s] & 0x0F) != 0x02 {
            continue;
        }
        let len = (usize::from(stream[s] & 0xF0) << 4) | usize::from(stream[s + 1]);
        if len < 2 || stream.len() < s + len {
            continue;
        }
        let mut body = &stream[s + 2..s + len];
        if body.last() == Some(&0) {
            body = &body[..body.len() - 1];
        }
        if let Ok(text) = std::str::from_utf8(body)
            && let Some(id) = parse_identity_json(text)
        {
            return Some(id);
        }
    }
    None
}

pub fn build_mouse_params(id: &RawmIdentity) -> Option<Vec<u8>> {
    let dpi = id.dpi?;
    let polling = id.polling_rate?;
    let lod = id.lod?;
    let motion_sync = id.motion_sync?;
    let angle_tuning = id.angle_tuning?;
    let angle_snapping = id.angle_snapping?;
    let ripple_control = id.ripple_control?;
    if id.dpi_levels.is_empty() || id.cpi_level_colors.is_empty() || id.key_delay.is_empty() {
        return None;
    }
    let mut b = vec![0x03u8, 0, 0x15];
    let wide_dpi = (dpi & 0xFFFF_0000) != 0;
    if wide_dpi {
        b.extend_from_slice(&[0, 0]);
    } else {
        b.extend_from_slice(&(dpi as u16).to_le_bytes());
    }
    b.extend_from_slice(&polling.to_le_bytes());
    b.push(id.light);
    let wide_levels = id.dpi_levels.iter().any(|&v| (v & 0xFFFF_0000) != 0);
    if wide_levels {
        b.push(0);
    } else {
        b.push(id.dpi_levels.len() as u8);
        for &v in &id.dpi_levels {
            b.extend_from_slice(&(v as u16).to_le_bytes());
        }
    }
    b.push(id.onboard);
    b.push(id.power_mode);
    if wide_dpi {
        b.extend_from_slice(&dpi.to_le_bytes());
    } else {
        b.extend_from_slice(&[0, 0, 0, 0]);
    }
    if wide_levels {
        b.push(id.dpi_levels.len() as u8);
        for &v in &id.dpi_levels {
            b.extend_from_slice(&v.to_le_bytes());
        }
    } else {
        b.push(0);
    }
    b.push(lod);
    b.push(id.key_delay.len() as u8);
    b.extend_from_slice(&id.key_delay);
    b.push(u8::from(motion_sync));
    b.push(angle_tuning as u8);
    b.push(u8::from(angle_snapping));
    b.push(u8::from(ripple_control));
    b.push(id.cpi_level_colors.len() as u8);
    for &c in &id.cpi_level_colors {
        b.push(c & 0x07);
    }
    b.push(id.tx_output_power);
    b.push(id.battery_levels.len() as u8);
    for &bl in &id.battery_levels {
        b.extend_from_slice(&bl.to_le_bytes());
    }
    b.push(id.auto_tx_power);
    b.push(id.onboard_status.len() as u8);
    b.extend_from_slice(&id.onboard_status);
    b.push(id.glass_mode_enabled);
    Some(finish_command(b, id.crc_supported))
}

pub fn build_sleep_command(seconds: u16, crc_supported: bool) -> Vec<u8> {
    let [lo, hi] = seconds.to_le_bytes();
    finish_command(vec![0x03, 0, 0x21, lo, hi], crc_supported)
}

fn query(coll: &HidColl, io: &dyn HidIo) -> Option<RawmIdentity> {
    let (_, receiver) = device_info(coll.pid)?;
    let ch = receiver.then_some(0u8);
    let q = build_query(crate::history::now_secs());
    let frames = frame_events(&q, ch);
    io.flush();
    for f in &frames {
        if !io.write(f) {
            return None;
        }
    }
    let mut stream = Vec::new();
    for _ in 0..24 {
        let Some(rep) = io.read(150) else { break };
        if let Some(chunk) = extract_event_payload(&rep, ch) {
            stream.extend_from_slice(chunk);
            if let Some(id) = parse_query_stream(&stream) {
                return Some(id);
            }
        }
    }
    None
}

fn send_command(coll: &HidColl, io: &dyn HidIo, payload: &[u8]) -> bool {
    let Some((_, receiver)) = device_info(coll.pid) else { return false };
    let frames = frame_events(payload, receiver.then_some(0u8));
    for (i, f) in frames.iter().enumerate() {
        if !io.write(f) {
            return false;
        }
        if i + 1 < frames.len() {
            io.pause(25);
        }
    }
    io.pause(100);
    true
}

fn dpi_state_from_identity(id: &RawmIdentity) -> Option<DpiState> {
    let cur = id.dpi.map(|d| (d & 0xFFFF) as u16).filter(|&d| d > 0);
    let levels: Vec<u16> = id.dpi_levels.iter().map(|&d| (d & 0xFFFF) as u16).filter(|&d| d > 0).collect();
    if !levels.is_empty() {
        let active = cur.and_then(|c| levels.iter().position(|&v| v == c)).unwrap_or(0);
        make_dpi_state(&levels, active)
    } else {
        cur.and_then(|c| make_dpi_state(&[c], 0))
    }
}

pub struct RawmDriver;
pub static DRIVER: RawmDriver = RawmDriver;

impl FamilyDriver for RawmDriver {
    fn id(&self) -> &'static str {
        FAMILY
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == RAWM_VID
            && device_info(coll.pid).is_some()
            && coll.usage_page == USAGE_PAGE
            && coll.usage_id == USAGE
            && coll.in_len() >= 64
            && coll.out_len() >= 64
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, _product_name: &str) -> Option<OpenMouseState> {
        let (default_name, receiver) = device_info(coll.pid)?;
        let id = query(coll, io)?;
        let model = id.device_name.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| default_name.to_owned());
        let connection = if receiver { "2.4 GHz receiver" } else { "USB cable" };
        let can_write_params = build_mouse_params(&id).is_some();
        let caps = MouseCaps {
            family: FAMILY.into(),
            model,
            connection: connection.into(),
            dpi: Some((DPI_MIN, DPI_MAX, DPI_STEP)),
            dpi_writable: can_write_params,
            polling_rates: POLLING_RATES.to_vec(),
            polling_writable: can_write_params,
            host_control: None,
            dpi_stages_max: 0,
            lift_off_levels: if can_write_params && id.lod.is_some() { vec![1, 3] } else { Vec::new() },
            auto_sleep_timeouts: if id.sleep_time.is_some() { SLEEP_TIMEOUTS.to_vec() } else { Vec::new() },
            low_battery_thresholds: Vec::new(),
        };
        let battery = id.battery.filter(|&b| (0..=100).contains(&b)).map(|b| (b, id.charging));
        Some(OpenMouseState { caps, dpi: dpi_state_from_identity(&id), battery })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let StageChange::Set { slot, dpi } = change else { return None };
        if !(DPI_MIN..=DPI_MAX).contains(&dpi) || !(dpi - DPI_MIN).is_multiple_of(DPI_STEP) {
            return None;
        }
        let mut id = query(coll, io)?;
        if slot < id.dpi_levels.len() {
            id.dpi_levels[slot] = u32::from(dpi);
        }
        id.dpi = Some(u32::from(dpi));
        let cmd = build_mouse_params(&id)?;
        if !send_command(coll, io, &cmd) {
            return None;
        }
        let after = query(coll, io)?;
        (after.dpi == Some(u32::from(dpi))).then(|| dpi_state_from_identity(&after))?
    }

    fn select_dpi_stage(&self, coll: &HidColl, io: &dyn HidIo, slot: usize) -> Option<DpiState> {
        let mut id = query(coll, io)?;
        let target = (*id.dpi_levels.get(slot)? & 0xFFFF) as u16;
        if target == 0 {
            return None;
        }
        id.dpi = Some(u32::from(target));
        let cmd = build_mouse_params(&id)?;
        if !send_command(coll, io, &cmd) {
            return None;
        }
        let after = query(coll, io)?;
        (after.dpi == Some(u32::from(target))).then(|| dpi_state_from_identity(&after))?
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let mut id = query(coll, io)?;
        if let Some(hz) = requested {
            if !POLLING_RATES.contains(&hz) {
                return None;
            }
            id.polling_rate = Some(hz);
            let cmd = build_mouse_params(&id)?;
            if !send_command(coll, io, &cmd) {
                return None;
            }
            let after = query(coll, io)?;
            return (after.polling_rate == Some(hz)).then_some(hz);
        }
        id.polling_rate
    }

    fn lift_off(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let mut id = query(coll, io)?;
        if let Some(lvl) = requested {
            let wire = match lvl {
                1 => 1u8,
                3 => 2u8,
                _ => return None,
            };
            id.lod = Some(wire);
            let cmd = build_mouse_params(&id)?;
            if !send_command(coll, io, &cmd) {
                return None;
            }
            let after = query(coll, io)?;
            let got = if after.lod? <= 1 { 1 } else { 3 };
            return (got == lvl).then_some(got);
        }
        Some(if id.lod? <= 1 { 1 } else { 3 })
    }

    fn auto_sleep(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let id = query(coll, io)?;
        if let Some(sec) = requested {
            let cmd = build_sleep_command(sec, id.crc_supported);
            if !send_command(coll, io, &cmd) {
                return None;
            }
            let after = query(coll, io)?;
            return (after.sleep_time == Some(sec)).then_some(sec);
        }
        id.sleep_time
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::drivers::openmouse::mock::{MockHid, coll};

    fn make_response_frames(json: &str, ch: Option<u8>) -> Vec<Vec<u8>> {
        let body = json.as_bytes();
        let len = body.len() + 2;
        let mut raw = vec![0xFF, 0xFF, 0xFF, 0xFF, (((len >> 4) & 0xF0) as u8) | 0x02, (len & 0xFF) as u8];
        raw.extend_from_slice(body);
        frame_events(&raw, ch).into_iter().map(|f| f[1..].to_vec()).collect()
    }

    fn simulated_rawm(receiver: bool) -> MockHid {
        struct Sim {
            dpi: u16,
            levels: Vec<u16>,
            polling: u16,
            lod: u8,
            sleep: u16,
            rx_buf: Vec<u8>,
        }
        let st = Rc::new(RefCell::new(Sim {
            dpi: 800,
            levels: vec![400, 800, 1600, 3200],
            polling: 1000,
            lod: 1,
            sleep: 180,
            rx_buf: Vec::new(),
        }));
        let st_c = Rc::clone(&st);
        let ch = receiver.then_some(0u8);
        MockHid::new().on_write(move |req, q| {
            let mut s = st_c.borrow_mut();
            let payload = extract_event_payload(&req[1..], ch).unwrap();
            if payload.len() >= 3 && payload[0] == 0x01 && payload[2] == 0x03 {
                // Query
                let lvls = s.levels.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
                let json = format!(
                    r#"{{"dn":"ES21 Pro","battery":78,"chr":0,"cpi":{},"polling":{},"cpi_l":[{}],"cpi_l_c":[1,2,3,4],"kd":[2,2],"lod":{},"ms":1,"at":0,"as":0,"rctrl":0,"st":{},"wired":{},"crc":1}}"#,
                    s.dpi, s.polling, lvls, s.lod, s.sleep, usize::from(!receiver)
                );
                for f in make_response_frames(&json, ch) {
                    q.push_back(f);
                }
            } else {
                s.rx_buf.extend_from_slice(payload);
                // Decode wrapped CRC command (0x03, len, 0x24, crc_lo, crc_hi, inner...)
                if s.rx_buf.len() >= 8 && (s.rx_buf[0] & 0x0F) == 0x03 {
                    let total = (usize::from(s.rx_buf[0] & 0xF0) << 4) | usize::from(s.rx_buf[1]);
                    if s.rx_buf.len() >= total {
                        let inner = if s.rx_buf[2] == 0x24 { s.rx_buf[5..total].to_vec() } else { s.rx_buf[..total].to_vec() };
                        if inner[2] == 0x15 {
                            s.dpi = u16::from_le_bytes([inner[3], inner[4]]);
                            s.polling = u16::from_le_bytes([inner[5], inner[6]]);
                            let n = usize::from(inner[8]);
                            s.levels = (0..n).map(|i| u16::from_le_bytes([inner[9 + i * 2], inner[10 + i * 2]])).collect();
                            let after_lvls = 9 + n * 2 + 2 + 4 + 1;
                            s.lod = inner[after_lvls];
                        } else if inner[2] == 0x21 {
                            s.sleep = u16::from_le_bytes([inner[3], inner[4]]);
                        }
                        s.rx_buf.clear();
                    }
                }
            }
        })
    }

    #[test]
    fn rawm_probe_and_writes_simulated() {
        let c = coll(RAWM_VID, 0x2335, USAGE_PAGE, USAGE, 65, 65, 0);
        assert!(DRIVER.matches(&c));
        let io = simulated_rawm(true);
        let state = DRIVER.probe(&c, &io, "").unwrap();
        assert_eq!(state.caps.model, "ES21 Pro");
        assert_eq!(state.caps.connection, "2.4 GHz receiver");
        assert_eq!(state.battery, Some((78, false)));
        assert_eq!(state.caps.polling_rates, vec![125, 250, 500, 1000, 2000, 4000, 8000]);
        assert_eq!(state.caps.lift_off_levels, vec![1, 3]);
        assert_eq!(state.caps.auto_sleep_timeouts, vec![60, 120, 180, 300, 600, 900]);
        assert_eq!(state.dpi.unwrap().stages, vec![(1, 400), (2, 800), (3, 1600), (4, 3200)]);

        let after = DRIVER.change_dpi(&c, &io, StageChange::Set { slot: 1, dpi: 1600 }).unwrap();
        assert_eq!(after.stages[1], (2, 1600));
        assert_eq!(DRIVER.polling_rate(&c, &io, Some(4000)), Some(4000));
        assert_eq!(DRIVER.lift_off(&c, &io, Some(3)), Some(3));
        assert_eq!(DRIVER.auto_sleep(&c, &io, Some(300)), Some(300));
    }
}
