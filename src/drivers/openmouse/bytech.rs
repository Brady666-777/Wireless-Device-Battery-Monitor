//! Bytech mice (VID 372E): EWEADN S9 series and IPI Float 88. OpenMouse names any mouse on this
//! chip "IPI Float 88"; an EWEADN S9 Max was reported working there (Matvii, 2026-12-11).
//!
//! Protocol facts from OpenMouse (@openmouse/protocol 0.78, src/bytech/index.ts and
//! src/drivers/bytech/hid.ts; AGPL-3.0, independently implemented here). The frames are the ones
//! drivers/eweadn_s9.rs already reads the battery with (confirmed on an S9 Max through its battery
//! level): vendor collection FF00:0001, 64-byte feature report 3. Here bytes are counted with the
//! report id at [0], so OpenMouse's payload byte k is byte k + 1:
//!   request  03 SS 50 LL EE CC UU data..   SS = sum of the bytes after it, EE is echoed in the reply
//!   reply    03 .. 00 .. EE .. data from byte 6 / 7
//!   sensor   EE 0A, 4F 40 -> [7] rate byte, [8] (active stage + 1) << 4 | stage count,
//!            [9] lift-off (1 low, 2 high), [10] debounce, [11] flags, [14] sleep in 30 s units
//!   stages   EE 00, 4F 41 + n (n 0..5): six little-endian DPI values, the first nine bytes from
//!            byte 7 of step 0, the last three from byte 6 of step 1; value >= 30000 is DPI, else
//!            (value + 1) * 50
//!   set DPI  LL 06 EE 50, 3A 00 [stage << 4 | count] [raw lo] [raw hi] FF FF FF - writes that
//!            stage's DPI and makes it the active one
//!   polling  LL 01 EE 31, 35 01 [code]: 0/1/2/3/4/5/6 = 1000/500/250/125/8000/4000/2000 Hz;
//!            the cable's code is in the high nibble of the rate byte, the receiver's in the low bits
//!   sensor   LL 03 EE 32, 35 03 [lift-off] [debounce] [flags]
//!   sleep    LL 01 EE 31, 35 08 [units of 30 s]
//! OpenMouse treats only the IPI receiver (1014) as wireless; the EWEADN receivers are too here.
//! Nothing of this was run on a Bytech mouse here: only the battery read is known to work.
use super::{FamilyDriver, HidIo, OpenMouseState, apply_stage_change, make_dpi_state};
use crate::device::{DpiState, MouseCaps};
use crate::drivers::logitech_mouse::StageChange;
use crate::hid::HidColl;

pub const VID: u16 = 0x372E;
pub mod advanced;
pub(crate) use advanced::lock;

const REPORT: u8 = 3;
const LEN: usize = 64;
const MAX_STAGES: usize = 6;
const DPI_MIN: u16 = 50;
const DPI_MAX: u16 = 42_000;
const DPI_STEP: u16 = 50;
/// (code, Hz)
const RATES: [(u8, u16); 7] = [(0, 1000), (1, 500), (2, 250), (3, 125), (4, 8000), (5, 4000), (6, 2000)];
// E HUB Beiying sleepLevel: 0 disables sleep, 1..100 count 30-second intervals.
// Zero in the dashboard protocol already means "read" / "failed".
pub const NEVER_SLEEP: u16 = u16::MAX;
pub const SLEEP_STEP: u16 = 30;
pub const SLEEP_MAX: u16 = 3000;
pub const S9_SLEEP: [u16; 101] = {
    let mut values = [NEVER_SLEEP; 101];
    let mut i = 1;
    while i <= 100 {
        values[i] = i as u16 * SLEEP_STEP;
        i += 1;
    }
    values
};

const SLEEP_SECONDS: [u16; 7] = [60, 120, 180, 300, 600, 900, 1800];
/// Mouse tab lift-off values (1 Low, 3 High) and the mouse's (1, 2).
const LIFT_OFF: [(u16, u8); 2] = [(1, 1), (3, 2)];

/// (pid, model, on its receiver)
const MODELS: [(u16, &str, bool); 10] = [
    (0x1026, "EWEADN wireless mouse", true),
    (0x1033, "EWEADN wireless mouse", true),
    (0x103D, "EWEADN wireless mouse", true),
    (0x1055, "EWEADN wireless mouse", true),
    (0x1027, "EWEADN S9 Ultra", false),
    (0x1029, "EWEADN S9 Pro", false),
    (0x105E, "EWEADN S9 Max", false),
    (0x108D, "EWEADN S9 Ultra+", false),
    (0x1014, "IPI Float 88", true),
    (0x1015, "IPI Float 88", false),
];

fn model(pid: u16) -> Option<(&'static str, bool)> {
    MODELS.iter().find(|m| m.0 == pid).map(|m| (m.1, m.2))
}

pub fn frame(len: u8, echo: u8, cmd: u8, sub: u8, data: &[u8]) -> [u8; LEN] {
    let mut r = [0u8; LEN];
    r[0] = REPORT;
    r[2] = 0x50;
    r[3] = len;
    r[4] = echo;
    r[5] = cmd;
    r[6] = sub;
    r[7..7 + data.len()].copy_from_slice(data);
    r[1] = r[2..].iter().fold(0u8, |a, &b| a.wrapping_add(b));
    r
}

fn sensor_query() -> [u8; LEN] {
    frame(0, 0x0A, 0x4F, 0x40, &[])
}

fn stage_query(step: u8) -> [u8; LEN] {
    frame(0, 0x00, 0x4F, 0x41 + step, &[])
}

pub fn dpi_raw(dpi: u16) -> Option<u16> {
    if !(DPI_MIN..=DPI_MAX).contains(&dpi) || !dpi.is_multiple_of(DPI_STEP) {
        return None;
    }
    Some(if dpi >= 30_000 { dpi } else { dpi / 50 - 1 })
}

pub fn dpi_from_raw(raw: u16) -> u16 {
    if raw >= 30_000 { raw } else { raw.saturating_add(1).saturating_mul(50) }
}

fn set_dpi_frame(slot: usize, dpi: u16, count: usize) -> Option<[u8; LEN]> {
    if slot >= MAX_STAGES || !(1..=MAX_STAGES).contains(&count) {
        return None;
    }
    let [lo, hi] = dpi_raw(dpi)?.to_le_bytes();
    Some(frame(6, 0x50, 0x3A, 0x00, &[(((slot + 1) as u8) << 4) | count as u8, lo, hi, 0xFF, 0xFF, 0xFF]))
}

fn rate_frame(code: u8, wireless: bool) -> [u8; LEN] {
    let byte = if wireless && code >= 4 { code } else { (code << 4) | code };
    frame(1, 0x31, 0x35, 0x01, &[byte])
}

/// One request and its reply (the reply that echoes the request's byte 4).
fn ask(io: &dyn HidIo, req: &[u8; LEN]) -> Option<Vec<u8>> {
    if !io.set_feature(req) {
        return None;
    }
    for attempt in 0..5 {
        io.pause(if attempt == 0 { 40 } else { 50 });
        if let Some(r) = io.get_feature(REPORT).filter(|r| r.len() >= 16 && r[0] == REPORT && r[4] == req[4]) {
            crate::util::debug_log(|| format!("bytech {:02X} {:02X} {:02X?}: reply {:02X?}", req[5], req[6], &req[7..13], &r[..16]));
            return Some(r);
        }
    }
    crate::util::debug_log(|| format!("bytech {:02X} {:02X} {:02X?}: no matching reply", req[5], req[6], &req[7..13]));
    None
}

/// The sensor block: everything the Mouse tab shows except the DPI values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sensor {
    pub rate_byte: u8,
    pub active: usize,
    pub count: usize,
    pub lod: u8,
    pub debounce: u8,
    pub flags: u8,
    pub sleep_units: u8,
}

pub fn parse_sensor(r: &[u8]) -> Option<Sensor> {
    if r.len() < 15 {
        return None;
    }
    let count = usize::from(r[8] & 0x0F);
    let active = usize::from(r[8] >> 4).checked_sub(1)?;
    ((1..=MAX_STAGES).contains(&count) && active < count).then_some(Sensor {
        rate_byte: r[7],
        active,
        count,
        lod: r[9],
        debounce: r[10],
        flags: r[11],
        sleep_units: r[14],
    })
}

impl Sensor {
    fn rate(&self, wireless: bool) -> Option<u16> {
        let code = if wireless { self.rate_byte & 0x07 } else { (self.rate_byte >> 4) & 0x07 };
        RATES.iter().find(|r| r.0 == code).map(|r| r.1)
    }

    fn lift_off(&self) -> Option<u16> {
        LIFT_OFF.iter().find(|l| l.1 == self.lod).map(|l| l.0)
    }

    fn sleep(&self) -> Option<u16> {
        (self.sleep_units > 0).then(|| u16::from(self.sleep_units) * 30)
    }

    /// The sensor write with only the lift-off changed (flag bits OpenMouse writes are kept).
    fn with_lift_off(&self, lod: u8) -> [u8; LEN] {
        frame(3, 0x32, 0x35, 0x03, &[lod, self.debounce, self.flags & 0xF3])
    }
}

/// The six stored DPI values from the two stage replies.
pub fn parse_stages(step0: &[u8], step1: &[u8]) -> Option<Vec<u16>> {
    let mut bytes: Vec<u8> = step0.get(7..16)?.to_vec();
    bytes.extend_from_slice(step1.get(6..9)?);
    let values: Vec<u16> = bytes.chunks(2).map(|c| dpi_from_raw(u16::from_le_bytes([c[0], c[1]]))).collect();
    values.iter().all(|v| (DPI_MIN..=DPI_MAX).contains(v)).then_some(values)
}

fn read_sensor(io: &dyn HidIo) -> Option<Sensor> {
    parse_sensor(&ask(io, &sensor_query())?)
}

fn read_stages(io: &dyn HidIo) -> Option<Vec<u16>> {
    let s0 = ask(io, &stage_query(0))?;
    let s1 = ask(io, &stage_query(1))?;
    parse_stages(&s0, &s1)
}

fn wireless(coll: &HidColl) -> bool {
    model(coll.pid).is_some_and(|m| m.1)
}

fn dpi_state(values: &[u16], s: &Sensor) -> Option<DpiState> {
    make_dpi_state(values.get(..s.count)?, s.active)
}

// A known, awake S9 receiver has fixed controls. Other Bytech variants expose
// only the capabilities positively identified in their own sensor report.
fn capabilities(name: &str, wireless: bool, editable: bool, sensor: Option<Sensor>, s9: bool) -> MouseCaps {
    MouseCaps {
        family: DRIVER.id().into(),
        model: name.into(),
        connection: if wireless { "2.4 GHz receiver" } else { "USB cable" }.into(),
        dpi: Some((DPI_MIN, DPI_MAX, DPI_STEP)),
        dpi_writable: editable,
        dpi_stages_max: crate::drivers::razer::MAX_DPI_STAGES as u8,
        polling_rates: {
            let mut r: Vec<u16> = RATES.iter().map(|r| r.1).collect();
            r.sort_unstable();
            r
        },
        polling_writable: sensor.is_none_or(|s| s.rate(wireless).is_some()),
        lift_off_levels: if sensor.is_none_or(|s| s.lift_off().is_some()) { LIFT_OFF.iter().map(|l| l.0).collect() } else { Vec::new() },
        auto_sleep_timeouts: if s9 {
            S9_SLEEP.to_vec()
        } else if wireless && sensor.is_some_and(|s| s.sleep().is_some()) {
            SLEEP_SECONDS.to_vec()
        } else {
            Vec::new()
        },
        ..Default::default()
    }
}

/// Called with the receiver lock held, after the battery driver verified the link.
/// A missing sensor reply is a read error, not evidence that the features disappeared.
pub(crate) fn attach_s9(status: &mut crate::device::DeviceStatus, coll: &HidColl, io: &dyn HidIo) {
    if status.hw != Some(advanced::HW)
        || (coll.vid, coll.pid) != advanced::HW
        || !DRIVER.matches(coll)
        || status.kind != crate::device::DeviceKind::Mouse
        || !status.has_live_state()
    {
        return;
    }
    // A receiver just waking up can still have the previous command in its buffer.
    // Retry reads once, never writes. Do not mix an old active slot with a new table.
    let read = || {
        let sensor = read_sensor(io)?;
        dpi_state(&read_stages(io)?, &sensor)
    };
    status.dpi = read().or_else(|| {
        io.pause(80);
        read()
    });
    status.mouse = Some(capabilities(&status.name, true, status.dpi.is_some(), None, true));
    super::remember_session(&status.key, DRIVER.id(), coll);
}

pub struct BytechDriver;
pub static DRIVER: BytechDriver = BytechDriver;

impl FamilyDriver for BytechDriver {
    fn id(&self) -> &'static str {
        "bytech"
    }

    fn matches(&self, coll: &HidColl) -> bool {
        coll.vid == VID && model(coll.pid).is_some() && coll.usage_page == 0xFF00 && coll.usage_id == 0x0001 && usize::from(coll.feat_len()) == LEN
    }

    fn open_feature_only(&self, _coll: &HidColl) -> bool {
        true
    }

    fn probe(&self, coll: &HidColl, io: &dyn HidIo, product_name: &str) -> Option<OpenMouseState> {
        let (fallback, wireless) = model(coll.pid)?;
        let s = read_sensor(io)?;
        let values = read_stages(io);
        let name = if product_name.trim().is_empty() { fallback } else { product_name.trim() };
        let caps = capabilities(name, wireless, values.is_some(), Some(s), (coll.vid, coll.pid) == advanced::HW);
        let dpi = values.as_deref().and_then(|v| dpi_state(v, &s));
        Some(OpenMouseState { caps, dpi, battery: None })
    }

    fn change_dpi(&self, coll: &HidColl, io: &dyn HidIo, change: StageChange) -> Option<DpiState> {
        let s = read_sensor(io)?;
        let stored = read_stages(io)?;
        let mut values = stored.get(..s.count)?.to_vec();
        let mut active = s.active;
        if let StageChange::Select(slot) = change {
            return self.select_dpi_stage(coll, io, slot);
        }
        let ui_max = crate::drivers::razer::MAX_DPI_STAGES.min(MAX_STAGES);
        let max_stages = ui_max.max(values.len());
        if !apply_stage_change(&mut values, &mut active, change, DPI_MIN, DPI_MAX, DPI_STEP, max_stages) {
            return None;
        }
        let count = values.len();
        // Every write also selects its stage: write the changed stages, then the active one last.
        for (slot, &dpi) in values.iter().enumerate() {
            if slot != active && stored.get(slot) != Some(&dpi) {
                ask(io, &set_dpi_frame(slot, dpi, count)?);
            }
        }
        ask(io, &set_dpi_frame(active, values[active], count)?);
        let after = read_sensor(io)?;
        let now = read_stages(io)?;
        (after.count == count && after.active == active && now.get(..count) == Some(&values[..])).then(|| dpi_state(&now, &after)).flatten()
    }

    fn select_dpi_stage(&self, _coll: &HidColl, io: &dyn HidIo, slot: usize) -> Option<DpiState> {
        let s = read_sensor(io)?;
        let values = read_stages(io)?;
        let dpi = *values.get(..s.count)?.get(slot)?;
        ask(io, &set_dpi_frame(slot, dpi, s.count)?);
        let after = read_sensor(io)?;
        (after.active == slot).then(|| dpi_state(&values, &after)).flatten()
    }

    fn polling_rate(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let wl = wireless(coll);
        let s = read_sensor(io)?;
        let Some(hz) = requested else { return s.rate(wl) };
        let code = RATES.iter().find(|r| r.1 == hz)?.0;
        ask(io, &rate_frame(code, wl));
        for _ in 0..3 {
            io.pause(100); // the radio link is reconfigured
            if read_sensor(io).and_then(|s| s.rate(wl)) == Some(hz) {
                return Some(hz);
            }
        }
        None
    }

    fn lift_off(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        let s = read_sensor(io)?;
        let Some(level) = requested else { return s.lift_off() };
        let lod = LIFT_OFF.iter().find(|l| l.0 == level)?.1;
        // S9 keeps Berserk in flag bit 2. Use E HUB's single-byte LOD
        // command here so no work mode or debounce bits are overwritten.
        let packet = if (coll.vid, coll.pid) == advanced::HW { frame(1, 0x31, 0x35, 3, &[lod]) } else { s.with_lift_off(lod) };
        ask(io, &packet);
        read_sensor(io)?.lift_off().filter(|&v| v == level)
    }

    fn auto_sleep(&self, coll: &HidColl, io: &dyn HidIo, requested: Option<u16>) -> Option<u16> {
        if !wireless(coll) {
            return None;
        }
        let s = read_sensor(io)?;
        if (coll.vid, coll.pid) == advanced::HW {
            let decode = |v: Sensor| S9_SLEEP.get(usize::from(v.sleep_units)).copied();
            let current = decode(s)?;
            let Some(seconds) = requested.filter(|v| *v != current) else { return Some(current) };
            let units = S9_SLEEP.iter().position(|v| *v == seconds)? as u8;
            let _ = ask(io, &frame(1, 0x31, 0x35, 0x08, &[units]));
            return decode(read_sensor(io)?).filter(|v| *v == seconds);
        }
        let Some(seconds) = requested else { return s.sleep() };
        if !SLEEP_SECONDS.contains(&seconds) {
            return None;
        }
        ask(io, &frame(1, 0x31, 0x35, 0x08, &[(seconds / 30) as u8]));
        read_sensor(io)?.sleep().filter(|&v| v == seconds)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::drivers::openmouse::mock::{MockHid, coll};

    /// A simulated Bytech mouse that answers like the protocol above. Not a recording.
    #[derive(Clone, Debug)]
    struct Mouse {
        rate_byte: u8,
        active: usize,
        count: usize,
        lod: u8,
        sleep: u8,
        dpi: [u16; 6],
    }

    fn sim(m: Mouse) -> (MockHid, Rc<RefCell<Mouse>>) {
        let st = Rc::new(RefCell::new(m));
        let s2 = st.clone();
        let hid = MockHid::new().on_feature(move |req, out| {
            assert_eq!(req[1], req[2..].iter().fold(0u8, |a, &b| a.wrapping_add(b)), "checksum");
            let mut m = s2.borrow_mut();
            let mut r = vec![0u8; LEN];
            r[0] = REPORT;
            r[1] = 0x50;
            r[4] = req[4];
            match (req[5], req[6]) {
                (0x4F, 0x40) => {
                    r[7] = m.rate_byte;
                    r[8] = (((m.active + 1) as u8) << 4) | m.count as u8;
                    r[9] = m.lod;
                    r[10] = 2;
                    r[11] = 0x80 | 0x20;
                    r[14] = m.sleep;
                }
                (0x4F, s @ 0x41..=0x46) => {
                    let bytes: Vec<u8> = m.dpi.iter().flat_map(|&d| dpi_raw(d).unwrap().to_le_bytes()).collect();
                    if s == 0x41 {
                        r[7..16].copy_from_slice(&bytes[..9]);
                    } else if s == 0x42 {
                        r[6..9].copy_from_slice(&bytes[9..12]);
                    }
                }
                (0x3A, 0x00) => {
                    let slot = usize::from(req[7] >> 4) - 1;
                    m.count = usize::from(req[7] & 0x0F);
                    m.active = slot;
                    m.dpi[slot] = dpi_from_raw(u16::from_le_bytes([req[8], req[9]]));
                }
                (0x35, 0x01) => m.rate_byte = req[7],
                (0x35, 0x03) => m.lod = req[7],
                (0x35, 0x08) => m.sleep = req[7],
                _ => {}
            }
            out.push_back(r);
        });
        (hid, st)
    }

    fn s9() -> Mouse {
        Mouse { rate_byte: 0x00, active: 1, count: 4, lod: 1, sleep: 2, dpi: [400, 800, 1600, 3200, 6400, 26_000] }
    }

    fn rx() -> HidColl {
        coll(VID, 0x1026, 0xFF00, 0x0001, 0, 0, 64)
    }

    fn battery_reading() -> crate::device::DeviceStatus {
        crate::device::DeviceStatus {
            key: "test:eweadn:1026".into(),
            name: "EWEADN wireless mouse".into(),
            kind: crate::device::DeviceKind::Mouse,
            hw: Some(advanced::HW),
            percent: 48,
            ..Default::default()
        }
    }

    #[test]
    fn s9_startup_and_subsequent_battery_reads_have_the_same_profile() {
        let (hid, state) = sim(s9());
        for active in [1, 0, 3] {
            state.borrow_mut().active = active;
            let mut s = battery_reading();
            attach_s9(&mut s, &rx(), &hid);
            let line = crate::dashboard::encode_live_status(&s, &s.name);
            let (live, _) = crate::dashboard::decode_status(&line).unwrap();
            assert_eq!(live.mouse, s.mouse);
            assert_eq!(live.dpi.unwrap().active, active);
            let caps = live.mouse.unwrap();
            assert!(caps.dpi_writable && caps.polling_writable);
            assert_eq!(caps.lift_off_levels, [1, 3]);
            assert_eq!(caps.auto_sleep_timeouts, S9_SLEEP);
        }
        let frames = hid.sent_features.borrow();
        assert_eq!(frames.len(), 9);
        assert!(frames.iter().all(|r| r[5] == 0x4f && matches!(r[6], 0x40..=0x42)));
    }

    #[test]
    fn s9_missed_read_is_not_a_lost_profile_or_an_old_dpi() {
        let mut status = battery_reading();
        let (hid, _) = sim(s9());
        attach_s9(&mut status, &rx(), &hid);
        assert!(status.dpi.is_some());
        let silent = MockHid::new();
        attach_s9(&mut status, &rx(), &silent);
        assert_eq!(silent.sent_features.borrow().len(), 2);
        assert!(status.dpi.is_none());
        let caps = status.mouse.as_ref().unwrap();
        assert!(!caps.dpi_writable && caps.dpi.is_some() && caps.polling_writable);
        assert_eq!(caps.lift_off_levels, [1, 3]);
        assert!(!caps.auto_sleep_timeouts.is_empty());
        assert_eq!(status.percent, 48);
        attach_s9(&mut status, &rx(), &hid);
        assert_eq!(status.dpi.unwrap().value(), Some(800));
    }

    #[test]
    fn s9_never_attaches_to_an_unlinked_or_different_device() {
        let mut s = battery_reading();
        let io = MockHid::new();
        s.connected = false;
        attach_s9(&mut s, &rx(), &io);
        s.connected = true;
        s.hw = Some((0x1532, 0x00a6));
        attach_s9(&mut s, &rx(), &io);
        assert!(s.mouse.is_none() && io.sent_features.borrow().is_empty());
    }

    #[test]
    fn frames_match_openmouse_bytes() {
        // OpenMouse payload bytes shifted by one for the report id.
        assert_eq!(&sensor_query()[..7], &[0x03, 0xE9, 0x50, 0x00, 0x0A, 0x4F, 0x40]);
        assert_eq!(&set_dpi_frame(1, 1600, 4).unwrap()[..13], &[0x03, 0x20, 0x50, 0x06, 0x50, 0x3A, 0x00, 0x24, 0x1F, 0x00, 0xFF, 0xFF, 0xFF]);
        assert_eq!(dpi_raw(800), Some(15));
        assert_eq!(dpi_raw(30_000), Some(30_000));
        assert_eq!(dpi_raw(825), None);
        assert_eq!(dpi_from_raw(15), 800);
        assert_eq!(dpi_from_raw(42_000), 42_000);
        assert_eq!(rate_frame(4, true)[7], 0x04); // 8 kHz on the receiver
        assert_eq!(rate_frame(4, false)[7], 0x44);
        assert_eq!(rate_frame(1, true)[7], 0x11);
        // The battery driver's request (eweadn_s9.rs) is the same frame family.
        assert_eq!(&frame(0, 0x00, 0x4F, 0x81, &[])[..7], &crate::drivers::eweadn_s9::request(0x4F, 0x81, 0)[..7]);
    }

    #[test]
    fn recognises_only_listed_bytech_mice() {
        assert!(DRIVER.matches(&rx()));
        assert!(DRIVER.matches(&coll(VID, 0x105E, 0xFF00, 0x0001, 0, 0, 64))); // S9 Max on its cable
        assert!(!DRIVER.matches(&coll(VID, 0x101F, 0xFF00, 0x0001, 0, 0, 64))); // MACHENIKE: other frames
        assert!(!DRIVER.matches(&coll(VID, 0x1026, 0x0001, 0x0002, 0, 0, 64)));
    }

    #[test]
    fn reads_what_the_mouse_tab_shows() {
        let (hid, _) = sim(s9());
        let st = DRIVER.probe(&rx(), &hid, "").unwrap();
        assert_eq!(st.caps.model, "EWEADN wireless mouse");
        assert_eq!(st.caps.connection, "2.4 GHz receiver");
        assert_eq!(st.caps.polling_rates, [125, 250, 500, 1000, 2000, 4000, 8000]);
        assert_eq!(st.caps.lift_off_levels, [1, 3]);
        assert_eq!(st.caps.auto_sleep_timeouts, S9_SLEEP);
        assert!(st.caps.dpi_writable && st.caps.polling_writable);
        assert_eq!(st.dpi, Some(DpiState { active: 1, stages: vec![(1, 400), (2, 800), (3, 1600), (4, 3200)] }));
        assert_eq!(DRIVER.polling_rate(&rx(), &hid, None), Some(1000));
        assert_eq!(DRIVER.lift_off(&rx(), &hid, None), Some(1));
        assert_eq!(DRIVER.auto_sleep(&rx(), &hid, None), Some(60));
        // On the cable: no sleep, the rate is in the high nibble.
        let (cable, _) = sim(Mouse { rate_byte: 0x30, ..s9() });
        let c = coll(VID, 0x105E, 0xFF00, 0x0001, 0, 0, 64);
        let st = DRIVER.probe(&c, &cable, "").unwrap();
        assert_eq!((st.caps.model.as_str(), st.caps.connection.as_str()), ("EWEADN S9 Max", "USB cable"));
        assert!(st.caps.auto_sleep_timeouts.is_empty());
        assert_eq!(DRIVER.polling_rate(&c, &cable, None), Some(125));
    }

    #[test]
    fn sleep_accepts_only_the_s9_grid_and_zero_means_never() {
        let (hid, state) = sim(s9());
        for (seconds, raw) in [(150, 5), (NEVER_SLEEP, 0), (30, 1), (3000, 100)] {
            assert_eq!(DRIVER.auto_sleep(&rx(), &hid, Some(seconds)), Some(seconds));
            assert_eq!(state.borrow().sleep, raw);
            assert_eq!(DRIVER.auto_sleep(&rx(), &hid, None), Some(seconds));
        }
        for seconds in [0, 10, 160, 3010] {
            assert_eq!(DRIVER.auto_sleep(&rx(), &hid, Some(seconds)), None);
        }
        assert_eq!(hid.sent_features.borrow().iter().filter(|r| r[5] == 0x35).count(), 4);
        state.borrow_mut().sleep = 255;
        assert_eq!(DRIVER.auto_sleep(&rx(), &hid, None), None);
    }

    #[test]
    fn dpi_changes_keep_the_active_stage() {
        let (hid, st) = sim(s9());
        // Changing a stage that is not active: written, then the active one is written back.
        let r = DRIVER.change_dpi(&rx(), &hid, StageChange::Set { slot: 3, dpi: 4000 }).unwrap();
        assert_eq!(r, DpiState { active: 1, stages: vec![(1, 400), (2, 800), (3, 1600), (4, 4000)] });
        assert_eq!((st.borrow().active, st.borrow().dpi[3]), (1, 4000));
        let r = DRIVER.change_dpi(&rx(), &hid, StageChange::Add(12_000)).unwrap();
        assert_eq!(r.stages.len(), 5);
        assert_eq!(r.active, 1);
        assert!(DRIVER.change_dpi(&rx(), &hid, StageChange::Add(16_000)).is_none()); // the tab holds 5
        let r = DRIVER.change_dpi(&rx(), &hid, StageChange::Remove(0)).unwrap();
        assert_eq!(r, DpiState { active: 0, stages: vec![(1, 800), (2, 1600), (3, 4000), (4, 12_000)] });
        assert!(DRIVER.change_dpi(&rx(), &hid, StageChange::Set { slot: 0, dpi: 825 }).is_none()); // off the grid
        let r = DRIVER.select_dpi_stage(&rx(), &hid, 2).unwrap();
        assert_eq!((r.active, st.borrow().active), (2, 2));
        assert!(DRIVER.select_dpi_stage(&rx(), &hid, 7).is_none());
    }

    #[test]
    fn rate_lift_off_and_sleep_are_confirmed() {
        let (hid, st) = sim(s9());
        assert_eq!(DRIVER.polling_rate(&rx(), &hid, Some(8000)), Some(8000));
        assert_eq!(st.borrow().rate_byte, 0x04);
        assert_eq!(DRIVER.polling_rate(&rx(), &hid, Some(500)), Some(500));
        assert_eq!(DRIVER.polling_rate(&rx(), &hid, Some(300)), None);
        assert_eq!(DRIVER.lift_off(&rx(), &hid, Some(3)), Some(3));
        assert!(hid.sent_features.borrow().iter().any(|r| r == &frame(1, 0x31, 0x35, 3, &[2])));
        assert_eq!(st.borrow().lod, 2);
        assert_eq!(DRIVER.lift_off(&rx(), &hid, Some(2)), None); // no medium on this chip
        assert_eq!(DRIVER.auto_sleep(&rx(), &hid, Some(300)), Some(300));
        assert_eq!(st.borrow().sleep, 10);
        assert_eq!(DRIVER.auto_sleep(&rx(), &hid, Some(45)), None);
        // A mouse that ignores the write is not confirmed.
        let (deaf, _) = sim(s9());
        let deaf = deaf.on_feature(|req, out| {
            let mut r = vec![0u8; LEN];
            r[0] = REPORT;
            r[4] = req[4];
            r[8] = 0x24;
            r[9] = 1;
            out.push_back(r);
        });
        assert_eq!(DRIVER.lift_off(&rx(), &deaf, Some(3)), None);
    }

    #[test]
    fn untrusted_stage_bytes_leave_dpi_read_only() {
        let s0 = vec![0u8; 16];
        assert_eq!(parse_stages(&s0, &s0), Some(vec![50; 6]));
        let mut bad = vec![0xFFu8; 16];
        bad[0] = REPORT;
        assert_eq!(parse_stages(&bad, &bad), None); // 0xFFFF is no DPI
        assert_eq!(parse_sensor(&[0u8; 16]), None); // stage 0 of 0 stages
    }
}
