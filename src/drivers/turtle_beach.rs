//! Turtle Beach Stealth 700 Gen 3 headsets (VID 10F5): the transmitters 2251 and 2262, or the headset
//! on its cable 2253. As the original C++ BatteryHub reads them (GPL-3.0, src/drivers/turtlebeach.cpp,
//! from HaloBattery, MIT, after halobattery-stealth700; 2251 and 2253 tested there). Airoha RACE on
//! FF13:0001: output report `06 <len16 LE> <bytes>`, input report 07 `07 <len> 00 <payload>` read with
//! GetInputReport:
//!
//!   05 5A 02 00 42 99                                        enable the chip's CoAP client
//!   05 5A 0A 00 02 99 40 01 00 01 B3 47 53 49                CoAP GET /GSI
//!
//! The answer is JSON split over reports; key "240" is the level. Nothing is changed. No charging.
//!
//! Stealth Pro II (charging dock 229B, Xbox transmitters 2283 and 2285, headset on its cable 229E): the same
//! record, asked as the vendor's Swarm II app asks it (HaloBattery, MIT, providers/turtlebeach.py,
//! from captures of the app): the "SInf" session ask, then "SGSI" with the captured token and with a
//! new session's. Key "250" = 1 while charging. 2287, the PC edition's dock (#921), is asked the same
//! way; nobody has confirmed it.
//!
//! When Swarm II runs it reads the same input queue and takes the first reports of every reply, so
//! what reaches BatteryHub starts mid-document ("\":\"0\",\"220\":...): the ordered 230/240/250 fields
//! are all that is needed, and the dock answers that way (#1263).
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::{self, HidColl, HidDev, OpenFailure};
use crate::util::{Deadline, debug_log, sleep_ms};
use std::io::{Read, Seek, SeekFrom};
use std::time::Duration;

const VID: u16 = 0x10F5;
/// (pid, cable); transmitters first.
const MODELS: [(u16, bool); 3] = [(0x2251, false), (0x2262, false), (0x2253, true)];
const ENABLE: [u8; 6] = [0x05, 0x5A, 0x02, 0x00, 0x42, 0x99];
const GET_GSI: [u8; 14] = [0x05, 0x5A, 0x0A, 0x00, 0x02, 0x99, 0x40, 0x01, 0x00, 0x01, 0xB3, b'G', b'S', b'I'];
const READS: usize = 30;

/// Stealth Pro II: (pid, cable); transmitters first.
const PRO2: [(u16, bool); 5] = [(0x229B, false), (XBOX_2283, false), (0x2285, false), (PC_DOCK, false), (0x229E, true)];
const XBOX_2283: u16 = 0x2283;
const PC_DOCK: u16 = 0x2287;

/// What one read of these headsets told us.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reading {
    Level(i32, bool),
    /// The collection is there but could not be opened: another program holds it exclusively, as
    /// Swarm II does. The headset is not asleep, it just cannot be asked right now, so its last level
    /// stays instead of turning into "asleep" (#1263).
    InUse,
    /// Opened and asked, and nothing answered: the headset is off.
    Silent,
}

/// Whether a reading that has no level is a headset that is off. A collection another program holds
/// says nothing about the headset, and the unconfirmed PC dock is listed only once it has answered
/// (#921, #1263).
fn shows_asleep(reading: Reading, pid: u16) -> bool {
    matches!(reading, Reading::Silent) && pid != PC_DOCK
}

/// One of the app's asks: a 62-byte output report 06 naming the record, with its kind and token.
fn ask_record(kind: u8, token: [u8; 2], name: &[u8; 4]) -> [u8; 62] {
    let mut r = [0u8; 62];
    r[..11].copy_from_slice(&[0x06, 0x18, 0x00, 0x05, 0x5A, 0x14, 0x00, 0x02, 0x99, 0x48, 0x01]);
    r[11] = kind;
    r[12..14].copy_from_slice(&token);
    r[21] = b'a';
    r[23..27].copy_from_slice(name);
    r
}

/// The newest "240" value of a GSI document in the collected payload.
pub fn level(payload: &str) -> Option<i32> {
    if !payload.contains("\"GSI\"") {
        return None;
    }
    payload
        .split("\"240\":\"")
        .skip(1)
        .filter_map(|rest| rest.split_once('"').and_then(|(v, _)| v.parse::<i32>().ok()).filter(|v| (0..=100).contains(v)))
        .last()
}

fn send(d: &HidDev, race: &[u8]) -> bool {
    let mut r = [0u8; 62];
    r[0] = 0x06;
    r[1] = race.len() as u8;
    r[3..3 + race.len()].copy_from_slice(race);
    d.write(&r)
}

fn drain(d: &HidDev) {
    for _ in 0..5 {
        let _ = d.get_input_report(0x07);
    }
}

fn read(c: &HidColl) -> Reading {
    let d = match HidDev::open_checked(c) {
        Ok(d) => d,
        Err(OpenFailure::Held) => return Reading::InUse,
        Err(OpenFailure::Gone) => return Reading::Silent,
    };
    drain(&d);
    if !send(&d, &ENABLE) {
        return Reading::Silent;
    }
    sleep_ms(300); // the chip needs a moment
    drain(&d);
    if !send(&d, &GET_GSI) {
        return Reading::Silent;
    }
    let mut payload = Vec::new();
    for _ in 0..READS {
        sleep_ms(30);
        let Some(r) = d.get_input_report(0x07) else { continue };
        if r.len() < 3 || r[0] != 0x07 {
            continue;
        }
        payload.extend_from_slice(&r[3..3 + (r[1] as usize).min(r.len() - 3)]);
        if let Some(found) = level(&String::from_utf8_lossy(&payload)) {
            return Reading::Level(found, false);
        }
    }
    Reading::Silent
}

/// "250" of the collected document: 1 while the battery is filling.
fn charging(payload: &str) -> bool {
    payload.rsplit_once("\"250\":\"").is_some_and(|(_, v)| v.starts_with('1'))
}

/// Swarm II can take the first report of a 2283 SGSI reply. The next report still
/// carries the ordered 230/240/250 fields. Never pair a level with a later reply's flag.
fn xbox_gsi(text: &str) -> Option<(i32, bool)> {
    for key in [r#""OR":""#, r#""UP":""#] {
        if let Some((_, record)) = text.rsplit_once(key)
            && !record.starts_with("GSI\"")
        {
            return None;
        }
    }
    let (_, fields) = text.rsplit_once(r#""230":""#)?;
    let (source, fields) = fields.split_once(r#"","240":""#)?;
    let (level, fields) = fields.split_once(r#"","250":""#)?;
    let (flag, _) = fields.split_once('"')?;
    source.parse::<u8>().ok()?;
    let percent = level.parse::<u8>().ok().filter(|&n| n <= 100)?;
    match flag {
        "0" | "1" => Some((percent.into(), flag == "1")),
        _ => None,
    }
}

fn read_xbox_gsi(d: &HidDev) -> Option<(i32, bool)> {
    // At the usual 60 ms interval Swarm II can consume the whole reply between reads.
    let until = Deadline::in_ms(280);
    let mut payload = Vec::new();
    while !until.passed() && payload.len() < 1024 {
        let Some(r) = d.get_input_report(0x07).filter(|r| r.len() >= 3 && r[0] == 7 && r[1] > 0) else {
            sleep_ms(1);
            continue;
        };
        payload.extend_from_slice(&r[3..3 + (r[1] as usize).min(r.len() - 3)]);
        if let Some(status) = xbox_gsi(&String::from_utf8_lossy(&payload)) {
            return Some(status);
        }
    }
    None
}

/// The level of a reply, complete or with its first reports taken by Swarm II: the rest of a
/// document still carries the ordered 230/240/250 fields (#921, #1263). On the PC dock (2287) the
/// ("OR":"GSI") head is reliably the part Swarm reads, so what reaches us starts mid-document.
fn dock_level(text: &str) -> Option<(i32, bool)> {
    level(text).map(|level| (level, charging(text))).or_else(|| xbox_gsi(text))
}

/// Swarm II and GetInputReport consume the same queue on 2283. Let Swarm read
/// the reply when possible. Only a new full GSI after our request is eligible.
fn swarm_reply(bytes: &[u8]) -> Option<(i32, bool)> {
    String::from_utf8_lossy(bytes).lines().rev().find_map(|line| {
        let (_, document) = line.split_once(" parse_coapResource data::")?;
        if !document.starts_with(r#"{"OR":"GSI","KVP":{"#) || !document.ends_with("}}") {
            return None;
        }
        xbox_gsi(document)
    })
}

/// Swarm II's session log for this headset: it names each session YYYY_MM_DD_HH_MM_SS.txt.
fn swarm_log() -> Option<std::path::PathBuf> {
    let dir = std::path::PathBuf::from(std::env::var_os("APPDATA")?).join(r"Turtle Beach\Swarm II\Log\STEALTH_PRO_II");
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && e.path().extension().is_some_and(|s| s == "txt"))
        .max_by_key(|e| e.file_name())
        .map(|e| e.path())
}

/// Local seconds of a civil date and time (days from 1970 by Howard Hinnant's days-from-civil).
fn civil_secs(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146097 + doe - 719468) * 86_400 + hour * 3600 + minute * 60 + second
}

/// "YYYYMMDD_HH:MM:SS..." at the start of a Swarm II log line, as local seconds.
fn log_stamp(line: &str) -> Option<i64> {
    let b = line.as_bytes();
    if b.len() < 18 || b[8] != b'_' || b[11] != b':' || b[14] != b':' || b[17] != b':' {
        return None;
    }
    let num = |from: usize, to: usize| line.get(from..to)?.parse::<i64>().ok();
    Some(civil_secs(num(0, 4)?, num(4, 6)?, num(6, 8)?, num(9, 11)?, num(12, 14)?, num(15, 17)?))
}

/// Now on the clock `log_stamp` reads (both are the local time of the same machine).
fn local_now() -> i64 {
    let l = crate::dashboard::local(crate::history::now_secs());
    civil_secs(l.year.into(), l.month.into(), l.day.into(), l.hour.into(), l.minute.into(), l.second.into())
}

/// The newest complete GSI document in a session log: the local second it was written, the level
/// and whether it is charging. While Swarm II runs it reads this device's report queue, so what it
/// logged is what the headset reported. Nothing is asked or written for it (#921, #1263).
fn log_level(text: &str) -> Option<(i64, i32, bool)> {
    text.lines().rev().find_map(|line| {
        let stamp = log_stamp(line)?;
        let (_, document) = line.split_once(" parse_coapResource data::")?;
        if !document.starts_with(r#"{"OR":"GSI","KVP":{"#) || !document.ends_with("}}") {
            return None;
        }
        // The dock's record has 240 (level) and 250 (charging), as the transmitters' has.
        level(document).map(|level| (stamp, level, charging(document)))
    })
}

/// Whether Swarm II is running: it writes to its session log while it talks to the headset, so a
/// file written to in the last half minute means its window is open (#1263).
fn swarm_running() -> bool {
    swarm_log()
        .and_then(|p| std::fs::metadata(p).ok()?.modified().ok()?.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(30))
}

/// A level Swarm II logged within this many seconds still shows the headset as it is now; an older
/// document may be from before the headset was switched off.
const SWARM_LEVEL_MAX_AGE: i64 = 10 * 60;

/// The level Swarm II last read from the headset, if its session log is live and holds a recent one.
fn recent_swarm_level() -> Option<(i32, bool)> {
    if !swarm_running() {
        return None;
    }
    let (stamp, level, charging) = log_level(&std::fs::read_to_string(swarm_log()?).ok()?)?;
    ((local_now() - stamp).abs() <= SWARM_LEVEL_MAX_AGE).then_some((level, charging))
}

fn ask_via_swarm(d: &HidDev, request: &[u8]) -> Option<(i32, bool)> {
    let mut log = std::fs::File::open(swarm_log()?).ok()?;
    log.seek(SeekFrom::End(0)).ok()?;
    if !d.write(request) {
        return None;
    }
    let mut data = [0; 4096];
    let mut len = 0;
    for _ in 0..10 {
        sleep_ms(30);
        let n = log.read(&mut data[len..]).ok()?;
        len += n;
        if n != 0
            && let Some(status) = swarm_reply(&data[..len])
        {
            return Some(status);
        }
    }
    None
}

fn read_pro2(c: &HidColl) -> Reading {
    debug_log(|| format!(
        "stealthpro2 {:04X}:{:04X} iface {} in {} out {}, swarm log {:?}",
        c.pid, c.usage_id, c.iface, c.in_len(), c.out_len(), swarm_log()
    ));
    let d = match HidDev::open_checked(c) {
        Ok(d) => {
            debug_log(|| format!("stealthpro2 {:04X}: opened", c.pid));
            d
        }
        // Another program holding the collection, Swarm II for instance, is no reason to call the
        // headset asleep (#1263).
        Err(failure) => {
            debug_log(|| format!("stealthpro2 {:04X}: open failed: {failure:?}", c.pid));
            return match failure {
                OpenFailure::Held => Reading::InUse,
                OpenFailure::Gone => Reading::Silent,
            };
        }
    };
    let session = (ask_record(0xC0, [0x4A, 0x01], b"SInf"), 10);
    let mut payload = Vec::new();
    let gsi = (ask_record(0x44, [0x14, 0x04], b"SGSI"), 16);
    let fresh = (ask_record(0x44, [0x11, 0x01], b"SGSI"), 6);
    // Swarm II reads the same report queue while it runs and takes the reply before BatteryHub gets
    // it. It logs what it reads, so ask and take the level from its session log, as for 2283 (#1263).
    if swarm_running()
        && let Some((percent, charging)) = ask_via_swarm(&d, &gsi.0)
    {
        debug_log(|| format!("stealthpro2 {:04X}: level {percent} from Swarm II's session log", c.pid));
        return Reading::Level(percent, charging);
    }
    for (i, (request, reads)) in [session, gsi, fresh].into_iter().enumerate() {
        if !d.write(&request) {
            debug_log(|| format!("stealthpro2 {:04X}: asking {i} failed to write", c.pid));
            return Reading::Silent;
        }
        // A reply arrives as several reports: read at a few milliseconds so Swarm II cannot take the
        // next one between two reads, as 2283 already does (#1263).
        if i > 0
            && let Some((percent, charging)) = read_xbox_gsi(&d)
        {
            return Reading::Level(percent, charging);
        }
        if c.pid == XBOX_2283 && i > 0 {
            continue;
        }
        for _ in 0..reads {
            sleep_ms(60); // the app's own pace
            let Some(r) = d.get_input_report(0x07) else { continue };
            if r.len() < 3 || r[0] != 0x07 {
                continue;
            }
            payload.extend_from_slice(&r[3..3 + (r[1] as usize).min(r.len() - 3)]);
            let text = String::from_utf8_lossy(&payload);
            if c.pid == XBOX_2283 {
                if text.contains("\"GSI\"")
                    && let Some((percent, charging)) = xbox_gsi(&text)
                {
                    return Reading::Level(percent, charging);
                }
            } else if let Some((percent, charging)) = dock_level(&text) {
                return Reading::Level(percent, charging);
            }
        }
        debug_log(|| format!(
            "stealthpro2 {:04X}: asking {i} read {} bytes {:?}",
            c.pid,
            payload.len(),
            String::from_utf8_lossy(&payload).chars().take(120).collect::<String>()
        ));
    }
    Reading::Silent
}

fn poll_pro2(ctx: &mut PollContext) {
    // Everything the headset exposes helps when a collection cannot answer (#1263).
    debug_log(|| {
        let list: Vec<String> = ctx
            .colls
            .iter()
            .filter(|c| c.vid == VID)
            .map(|c| format!("{:04X} if{} {:04X}:{:04X} in {} out {}", c.pid, c.iface, c.usage_page, c.usage_id, c.in_len(), c.out_len()))
            .collect();
        format!("turtlebeach {VID:04X}: collections {list:?}")
    });
    let mut silent = None;
    for (pid, cable) in PRO2 {
        if ctx.is_claimed(VID, pid) {
            continue;
        }
        let colls = ctx.find(VID, pid, |c| c.page() == 0xFF13 && c.usage() == 0x0001 && c.in_len() > 0 && c.out_len() > 0);
        let Some(c) = colls.into_iter().next() else { continue };
        let base = DeviceStatus {
            key: "turtlebeach:stealthpro2".into(),
            name: "Turtle Beach Stealth Pro II".into(),
            kind: DeviceKind::Headset,
            via: if cable { "USB cable" } else { "2.4 GHz dongle" }.into(),
            hw: Some((VID, pid)),
            grace_sec: 300,
            ..Default::default()
        };
        let mut reading = read_pro2(&c);
        // Swarm II is running and the device did not answer us: use the level Swarm II read itself,
        // if its session log holds a recent one (#1263).
        if !matches!(reading, Reading::Level(..))
            && let Some((percent, charging)) = recent_swarm_level()
        {
            debug_log(|| format!("stealthpro2 {:04X}: level {percent} from Swarm II's session log", c.pid));
            reading = Reading::Level(percent, charging);
        }
        // While Swarm II shares the report queue, our silence says nothing about the headset: keep
        // the level shown before instead of turning it asleep.
        if reading == Reading::Silent && swarm_running() {
            debug_log(|| format!("stealthpro2 {:04X}: no answer while Swarm II runs, keeping the last level", c.pid));
            reading = Reading::InUse;
        }
        if let Reading::Level(percent, charging) = reading {
            ctx.add(DeviceStatus { percent, charging, ..base }, VID, pid);
            for (other, _) in PRO2 {
                ctx.claim(VID, other);
            }
            return;
        }
        // These products are ours whoever holds the collection: nothing else may probe them.
        if reading == Reading::InUse {
            for (other, _) in PRO2 {
                ctx.claim(VID, other);
            }
            // The level read last stays: no entry means no "asleep" either (#1263).
            return;
        }
        if shows_asleep(reading, pid) {
            silent = silent.or(Some((DeviceStatus { asleep: true, ..base }, pid)));
        }
    }
    if let Some((s, pid)) = silent {
        ctx.add(s, VID, pid);
    }
}

pub fn poll(ctx: &mut PollContext) {
    poll_pro2(ctx);
    let mut first = None;
    let mut found = None;
    let mut in_use = false;
    for (pid, cable) in MODELS {
        if ctx.is_claimed(VID, pid) {
            continue;
        }
        let colls = ctx.find(VID, pid, |c| c.page() == 0xFF13 && c.usage() == 0x0001 && c.in_len() > 0 && c.out_len() > 0);
        let Some(c) = colls.into_iter().next() else { continue };
        let reading = read(&c);
        in_use |= reading == Reading::InUse;
        first.get_or_insert((pid, cable, c.clone()));
        if let Reading::Level(level, _) = reading {
            found = Some(((pid, cable, c), level));
            break;
        }
    }
    let Some(first) = first else { return };
    // Another program holds the collection: nothing is added, so the level read before stays (#1263).
    if found.is_none() && in_use {
        return;
    }
    let ((pid, cable, c), percent) = match found {
        Some((model, level)) => (model, Some(level)),
        None => (first, None),
    };
    let product = hid::product_string(&c);
    let name = match product.trim() {
        "" => "Turtle Beach Stealth 700 Gen 3".to_string(),
        p if p.to_lowercase().starts_with("turtle beach") => p.to_string(),
        p => format!("Turtle Beach {p}"),
    };
    let base = DeviceStatus {
        key: "turtlebeach:stealth700".into(),
        name,
        kind: DeviceKind::Headset,
        via: if cable { "USB cable" } else { "2.4 GHz dongle" }.into(),
        hw: Some((VID, pid)),
        grace_sec: 300,
        ..Default::default()
    };
    let s = match percent {
        Some(percent) => DeviceStatus { percent, ..base },
        None => DeviceStatus { asleep: true, ..base },
    };
    ctx.add(s, VID, pid);
    for (other, _) in MODELS {
        ctx.claim(VID, other);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pro2_xbox_2283_uses_the_vendor_collection_and_shared_headset_key() {
        let consumer = HidColl { vid: VID, pid: 0x2283, iface: 3, usage_page: 0x000C, usage_id: 1, input_len: 2, ..Default::default() };
        let vendor = HidColl { usage_page: 0xFF13, input_len: 62, output_len: 62, ..consumer.clone() };
        let mut ctx = PollContext { colls: vec![consumer], ..Default::default() };
        poll(&mut ctx);
        assert!(ctx.out.is_empty());
        assert!(!ctx.is_claimed(VID, 0x2283));

        ctx.colls.push(vendor);
        poll(&mut ctx);
        assert!(ctx.is_claimed(VID, 0x2283));
        assert_eq!(ctx.out.len(), 1);
        let s = &ctx.out[0];
        assert_eq!(s.key, "turtlebeach:stealthpro2");
        assert_eq!(s.kind, DeviceKind::Headset);
        assert_eq!(s.via, "2.4 GHz dongle");
        assert_eq!(s.hw, Some((VID, 0x2283)));
        assert!(s.asleep); // No device at the fixture's empty path.
    }

    #[test]
    fn a_collection_another_program_holds_is_not_an_asleep_headset() {
        // #1263: with Swarm II holding the dock, nothing is shown rather than a sleeping headset.
        assert!(!shows_asleep(Reading::InUse, 0x229B));
        assert!(!shows_asleep(Reading::InUse, PC_DOCK));
        assert!(shows_asleep(Reading::Silent, 0x229B));
        assert!(!shows_asleep(Reading::Silent, PC_DOCK)); // unconfirmed: listed only once it answers
        assert!(!shows_asleep(Reading::Level(50, false), 0x229B));
    }

    #[test]
    fn pro2_xbox_2283_reads_the_middle_report_with_swarm_open() {
        // Report 07 (59 payload bytes) on firmware 4.107.703. Swarm II had read the header.
        let middle = r#"":"0","220":"My Headset","230":"2","240":"51","250":"1","26"#;
        assert_eq!(xbox_gsi(middle), Some((51, true)));
        assert_eq!(level(middle), None); // Other models still require a GSI header.
        assert_eq!(xbox_gsi(r#"{"OR":"GSI","KVP":{"230":"2","240":"0","250":"0"}}"#), Some((0, false)));
        assert_eq!(xbox_gsi(r#""230":"2","240":"100","250":"1""#), Some((100, true)));
        assert_eq!(xbox_gsi(r#""230":"2","240":"101","250":"1""#), None);
        assert_eq!(xbox_gsi(r#""230":"2","240":"51","250":"1"#), None);
        assert_eq!(xbox_gsi(r#""230":"2","240":"51","250":"10""#), None);
        assert_eq!(xbox_gsi(r#""240":"51","250":"1""#), None);
        assert_eq!(xbox_gsi(r#"{"OR":"BT","KVP":{"230":"2","240":"51","250":"1"}}"#), None);
        assert_eq!(xbox_gsi(r#""230":"2","240":"51"}}{"UP":"GSI","KVP":{"250":"1"}}"#), None);
    }

    #[test]
    fn pro2_pc_dock_reads_the_tail_swarm_left() {
        // Capture from 10F5:2287 with Swarm II running (BH_DEBUG): the first reports of the reply
        // went to Swarm, so no "OR":"GSI" head is left (#1263).
        let tail = r#"":"0","220":"My Headset","230":"2","240":"100","250":"0","2"#;
        assert_eq!(level(tail), None); // the old reader needed the head of the document
        assert_eq!(dock_level(tail), Some((100, false)));
        // A complete document still goes through the ordinary reader.
        let full = r#"{"OR":"GSI","KVP":{"240":"72","250":"1"}}"#;
        assert_eq!(dock_level(full), Some((72, true)));
        assert_eq!(dock_level(r#""230":"2","240":"101","250":"0""#), None);
    }

    #[test]
    fn xbox_swarm_only_accepts_a_complete_status_reply() {
        let line = br#"20261209_22:05:25:553 parse_coapResource data::{"OR":"GSI","KVP":{"230":"2","240":"57","250":"1"}}"#;
        assert_eq!(swarm_reply(line), Some((57, true)));
        assert_eq!(swarm_reply(&line[..line.len() - 2]), None);
        assert_eq!(swarm_reply(br#"time parse_coapResource data::{"UP":"GSI","KVP":{"230":"2","240":"56","250":"0"}}"#), None);
        assert_eq!(swarm_reply(br#"time parse_coapResource data::{"OR":"BT","KVP":{"230":"2","240":"56","250":"0"}}"#), None);
    }

    #[test]
    fn pro2_asks() {
        // Swarm II's GSI ask, as captured.
        assert_eq!(
            ask_record(0x44, [0x14, 0x04], b"SGSI")[..27],
            [0x06, 0x18, 0x00, 0x05, 0x5A, 0x14, 0x00, 0x02, 0x99, 0x48, 0x01, 0x44, 0x14, 0x04, 0, 0, 0, 0, 0, 0, 0, b'a', 0, b'S', b'G', b'S', b'I']
        );
        assert!(charging(r#"{"OR":"GSI","KVP":{"240":"86","250":"1"}}"#));
        assert!(!charging(r#"{"OR":"GSI","KVP":{"240":"86","250":"0"}}"#));
    }

    #[test]
    fn swarm_log_gives_the_level_of_its_newest_gsi_document() {
        let log = concat!(
            "20261214_16:20:01:100 parse_coapResource data::{\"OR\":\"GSI\",\"KVP\":{\"240\":\"41\",\"250\":\"0\"}}\n",
            "20261214_16:20:04:200 parse_coapResource data::{\"OR\":\"GSI\",\"KVP\":{\"240\":\"42\",\"250\":\"1\"}}\n",
            "20261214_16:20:05:000 parse_coapResource data::{\"OR\":\"BT\",\"KVP\":{\"240\":\"9\",\"250\":\"0\"}}\n",
        );
        let stamp = log_stamp("20261214_16:20:04:200 parse_coapResource").unwrap();
        assert_eq!(log_level(log), Some((stamp, 42, true)));
        // A truncated last document falls back to the previous complete one.
        assert_eq!(log_level(&format!("{log}20261214_16:20:06:000 parse_coapResource data::{{\"OR\":\"GSI\",\"KVP\":{{\"240\":\"4")), Some((stamp, 42, true)));
        assert_eq!(log_level("no gsi here"), None);
        assert_eq!(log_level("20261214_16:20:04:200 parse_coapResource data::{\"OR\":\"Inf\",\"KVP\":{\"130\":\"4.107.703.0\"}}"), None);
    }

    #[test]
    fn log_stamps_are_local_seconds() {
        let a = log_stamp("20261214_18:19:37:122 parse_coapResource data::").unwrap();
        let b = log_stamp("20261214_18:19:38:122 parse_coapResource data::").unwrap();
        assert_eq!(b - a, 1);
        // Across midnight: 2 s.
        let c = log_stamp("20261215_00:00:01:000 x").unwrap();
        assert_eq!(c - log_stamp("20261214_23:59:59:000 x").unwrap(), 2);
        // Across a leap day: 1970-01-01 is 0 and 2000-02-29 is 30 years + 31 + 28 + 29 days.
        assert_eq!(civil_secs(1970, 1, 1, 0, 0, 0), 0);
        assert_eq!(civil_secs(2000, 3, 1, 0, 0, 0) - civil_secs(2000, 2, 29, 0, 0, 0), 86_400);
        assert_eq!(log_stamp("not a stamp"), None);
        assert_eq!(log_stamp("20261214_18:19:37.122 x"), None);
    }

    #[test]
    fn gsi_document() {
        assert_eq!(level(r#"..{"OR":"GSI","KVP":{"239":"1","240":"72","250":"0"}}"#), Some(72));
        assert_eq!(level(r#"{"OR":"GSI","KVP":{"240":"7"#), None); // not complete yet
        assert_eq!(level(r#"{"KVP":{"240":"72"}}"#), None); // another document
        assert_eq!(level(r#"{"OR":"GSI","KVP":{"240":"172"}}"#), None);
    }
}
