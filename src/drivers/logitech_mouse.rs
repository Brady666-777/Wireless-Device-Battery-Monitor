//! Logitech HID++ 2.0 mouse settings: DPI and polling rate, for any Logitech mouse that has the
//! features (G PRO family, G502 / G305 / G703 / G903 / G309 and the other HERO-era mice, ...).
//! Battery and naming stay in logitech.rs; this file only decides which settings a mouse offers
//! on its current connection and reads / writes them.
//!
//! Protocol facts (independently implemented here; OpenMouse is AGPL-3.0, its code is not copied):
//! OpenMouse @openmouse/protocol 0.78 src/drivers/logitech/hidpp.ts, Solaar settings_templates.py.
//!   0x2202 EXTENDED_ADJUSTABLE_DPI   fn1 [sensor] -> [..][..][flags: bit0 separate Y, bit1 lift-off]
//!                                    fn2 [sensor][0][page] -> DPI list, from byte 3
//!                                    fn5 -> [sensor][x hi][x lo][..][..][y hi][y lo][..][..][lod]
//!                                    fn6 [sensor][x hi][x lo][y hi][y lo][lod]  (long report)
//!   0x2201 ADJUSTABLE_DPI            fn1 [sensor] -> [sensor][DPI list]
//!                                    fn2 [sensor] -> [sensor][dpi hi][dpi lo][default hi][default lo]
//!                                    fn3 [sensor][dpi hi][dpi lo]  (short report on a cable)
//!   DPI list: big-endian values; a value with the top three bits set (0xE000 | step) is a range
//!   from the value before it to the value after it; 0 ends the list.
//!   0x8061 EXTENDED_REPORT_RATE      fn1 [connection] -> [mask hi][mask lo], bit n = 125 << n Hz
//!                                    (connection 0 = cable, 1 = LIGHTSPEED; some firmware keeps the
//!                                    LIGHTSPEED list on fn0 and answers fn1 with the cable's)
//!                                    fn2 [connection] -> [rate code]   fn3 [rate code]
//!   0x8060 REPORT_RATE               fn0 -> [bitmap: bit n = (n + 1) ms]   fn1 -> [ms]   fn2 [ms]
//!   0x8100 ONBOARD_PROFILES          fn1 [mode] sets, fn2 -> [mode]: 1 onboard, 2 host
//! A mouse on a receiver (or Bluetooth) in onboard mode keeps its settings in an onboard profile;
//! OpenMouse switches it to host mode before writing. Here that switch is the user's: the Mouse
//! tab offers "Mouse profile / BatteryHub", and until BatteryHub is chosen the values are shown
//! read only. On a cable the live write is accepted in onboard mode too (OpenMouse, "direct
//! connect"), so no switch is offered there.
use crate::device::MouseCaps;

/// Polling rates by 0x8061 rate code.
pub const REPORT_RATES: [u16; 7] = [125, 250, 500, 1000, 2000, 4000, 8000];

pub const FAMILY: &str = "logitech-hidpp";

/// One HID++ 2.0 exchange with the device at `idx`: the reply's parameters, or the HID++ error
/// code (0 = no reply).
pub trait HidppIo {
    fn call(&self, idx: u8, feature: u8, func: u8, params: &[u8], short: bool) -> Result<Vec<u8>, u8>;

    /// Index of `id` in the device's feature table, 0 when absent.
    fn feature(&self, idx: u8, id: u16) -> u8 {
        self.call(idx, 0x00, 0, &[(id >> 8) as u8, id as u8], false).ok().and_then(|p| p.first().copied()).unwrap_or(0)
    }

    fn pause(&self, _ms: u64) {}
}

/// The setting features of one mouse, by feature index (0 = absent).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Features {
    pub dpi: u8,
    pub dpi_extended: bool,
    pub rate: u8,
    pub rate_extended: bool,
    pub profiles: u8,
}

/// Where the mouse is and how it is connected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub idx: u8,
    /// On its own USB cable (device index 0xFF, not Bluetooth).
    pub wired: bool,
}

impl Link {
    fn connection_byte(self) -> u8 {
        if self.wired { 0x00 } else { 0x01 }
    }
}

/// Extended features first, the HERO-era ones when those are absent (as OpenMouse resolves them).
pub fn discover(io: &impl HidppIo, idx: u8) -> Features {
    let mut f = Features::default();
    f.dpi = io.feature(idx, 0x2202);
    f.dpi_extended = f.dpi != 0;
    if f.dpi == 0 {
        f.dpi = io.feature(idx, 0x2201);
    }
    f.rate = io.feature(idx, 0x8061);
    f.rate_extended = f.rate != 0;
    if f.rate == 0 {
        f.rate = io.feature(idx, 0x8060);
    }
    if f.dpi != 0 || f.rate != 0 {
        f.profiles = io.feature(idx, 0x8100);
    }
    f
}

/// DPI list bytes -> values, expanding ranges. The bool is true once the list's end (a 0) was seen.
pub fn parse_dpi_list(bytes: &[u8]) -> (Vec<u16>, bool) {
    let mut out: Vec<u16> = Vec::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        let v = u16::from_be_bytes([bytes[i], bytes[i + 1]]);
        if v == 0 {
            return (out, true);
        }
        if v >> 13 == 0b111 {
            if i + 3 >= bytes.len() {
                break; // the range end is on the next page
            }
            let step = v & 0x1FFF;
            let last = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]);
            let Some(&first) = out.last() else { return (out, true) };
            if step == 0 || last <= first {
                return (out, true);
            }
            let mut d = first + step;
            while d <= last {
                out.push(d);
                d = match d.checked_add(step) {
                    Some(n) => n,
                    None => break,
                };
            }
            i += 4;
        } else {
            out.push(v);
            i += 2;
        }
    }
    (out, false)
}

/// The values as min / max / step; the step is the smallest gap, so a list with uneven gaps lets
/// the slider stop between them and the write is then refused (checked against the list).
pub fn dpi_range(list: &[u16]) -> Option<(u16, u16, u16)> {
    let min = *list.iter().min()?;
    let max = *list.iter().max()?;
    let mut sorted = list.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let step = sorted.windows(2).map(|w| w[1] - w[0]).min().unwrap_or(1).max(1);
    Some((min, max, step))
}

pub fn read_dpi_list(io: &impl HidppIo, link: Link, f: Features) -> Vec<u16> {
    if f.dpi == 0 {
        return Vec::new();
    }
    if !f.dpi_extended {
        return io.call(link.idx, f.dpi, 1, &[0], false).ok().filter(|p| p.len() > 1).map(|p| parse_dpi_list(&p[1..]).0).unwrap_or_default();
    }
    let mut bytes = Vec::new();
    for page in 0..32u8 {
        let Ok(p) = io.call(link.idx, f.dpi, 2, &[0, 0, page], false) else { break };
        if p.len() <= 3 {
            break;
        }
        bytes.extend_from_slice(&p[3..]);
        if parse_dpi_list(&bytes).1 {
            break;
        }
    }
    parse_dpi_list(&bytes).0
}

/// Current DPI (X axis).
pub fn read_dpi(io: &impl HidppIo, link: Link, f: Features) -> Option<u16> {
    if f.dpi == 0 {
        return None;
    }
    let valid = |v: u16| (1..=60_000).contains(&v).then_some(v);
    if f.dpi_extended {
        let p = io.call(link.idx, f.dpi, 5, &[], false).ok().filter(|p| p.len() >= 3)?;
        return valid(u16::from_be_bytes([p[1], p[2]]));
    }
    let p = io.call(link.idx, f.dpi, 2, &[0], false).ok().filter(|p| p.len() >= 5)?;
    let dpi = u16::from_be_bytes([p[1], p[2]]);
    valid(if dpi == 0 { u16::from_be_bytes([p[3], p[4]]) } else { dpi })
}

fn mask_rates(p: &[u8]) -> Vec<u16> {
    if p.len() < 2 {
        return Vec::new();
    }
    let mask = u16::from_be_bytes([p[0], p[1]]);
    REPORT_RATES.iter().enumerate().filter(|(n, _)| mask & (1 << n) != 0).map(|(_, &r)| r).collect()
}

/// 0x8060 bitmap: bit n = (n + 1) ms. Only rates the Mouse tab can name (whole Hz values are
/// rounded, as OpenMouse does).
fn bitmap_rates(b: u8) -> Vec<u16> {
    let mut out: Vec<u16> = (0..8).filter(|n| b & (1 << n) != 0).map(|n| ((1000 + (n + 1) / 2) / (n + 1)) as u16).collect();
    out.sort_unstable();
    out
}

pub fn read_rates(io: &impl HidppIo, link: Link, f: Features) -> Vec<u16> {
    if f.rate == 0 {
        return Vec::new();
    }
    if !f.rate_extended {
        return io.call(link.idx, f.rate, 0, &[], false).ok().and_then(|p| p.first().copied()).map(bitmap_rates).unwrap_or_default();
    }
    let conn = link.connection_byte();
    let listed = io.call(link.idx, f.rate, 1, &[conn], false).map(|p| mask_rates(&p)).unwrap_or_default();
    if conn == 0x00 || listed.iter().any(|&r| r > 1000) {
        return listed;
    }
    match io.call(link.idx, f.rate, 0, &[conn], false).map(|p| mask_rates(&p)) {
        Ok(caps) if caps.iter().any(|&r| r > 1000) => caps,
        _ => listed,
    }
}

pub fn read_rate(io: &impl HidppIo, link: Link, f: Features) -> Option<u16> {
    if f.rate == 0 {
        return None;
    }
    if f.rate_extended {
        let p = io.call(link.idx, f.rate, 2, &[link.connection_byte()], false).ok()?;
        return REPORT_RATES.get(*p.first()? as usize).copied();
    }
    let ms = *io.call(link.idx, f.rate, 1, &[], false).ok()?.first()?;
    (ms != 0).then(|| ((1000 + ms as u32 / 2) / ms as u32) as u16)
}

/// 0x8100 mode: Some(1) onboard, Some(2) host, None = no onboard profiles / no answer.
pub fn onboard_mode(io: &impl HidppIo, link: Link, f: Features) -> Option<u8> {
    if f.profiles == 0 {
        return None;
    }
    io.call(link.idx, f.profiles, 2, &[], false).ok()?.first().copied()
}

/// Mode values of 0x8100 (also the Mouse tab's values for the switch).
pub const MODE_ONBOARD: u8 = 1;
pub const MODE_HOST: u8 = 2;

/// Hands the settings to the onboard profile (MODE_ONBOARD) or to this app (MODE_HOST); the mode
/// the mouse reports afterwards, or None when it refused or kept the other one.
pub fn set_mode(io: &impl HidppIo, link: Link, f: Features, mode: u8) -> Option<u8> {
    if f.profiles == 0 || !matches!(mode, MODE_ONBOARD | MODE_HOST) {
        return None;
    }
    io.call(link.idx, f.profiles, 1, &[mode], false).ok()?;
    onboard_mode(io, link, f).filter(|&m| m == mode)
}

/// Settings can be written live: on a cable always, elsewhere unless the onboard profile is in charge.
pub fn writable(link: Link, mode: Option<u8>) -> bool {
    link.wired || mode != Some(1)
}

/// Writes the DPI (both axes) and returns what the mouse reports afterwards; None when refused.
pub fn write_dpi(io: &impl HidppIo, link: Link, f: Features, dpi: u16) -> Option<u16> {
    if f.dpi == 0 || !read_dpi_list(io, link, f).contains(&dpi) {
        return None;
    }
    let [hi, lo] = dpi.to_be_bytes();
    if f.dpi_extended {
        let caps = io.call(link.idx, f.dpi, 1, &[0], false).ok().filter(|p| p.len() >= 3)?;
        let cfg = io.call(link.idx, f.dpi, 5, &[], false).ok().filter(|p| p.len() >= 10)?;
        let (separate, lift_off) = (caps[2] & 0x01 != 0, caps[2] & 0x02 != 0);
        let (yh, yl) = if separate { (hi, lo) } else { (0, 0) };
        let lod = if lift_off { cfg[9] } else { 0 };
        io.call(link.idx, f.dpi, 6, &[0, hi, lo, yh, yl, lod], false).ok()?;
    } else {
        io.call(link.idx, f.dpi, 3, &[0, hi, lo], link.wired).ok()?;
    }
    read_dpi(io, link, f).filter(|&v| v == dpi)
}

/// Writes the polling rate and returns it once the mouse reports it back; None when refused.
pub fn write_rate(io: &impl HidppIo, link: Link, f: Features, hz: u16) -> Option<u16> {
    if f.rate == 0 || !read_rates(io, link, f).contains(&hz) {
        return None;
    }
    if f.rate_extended {
        let code = REPORT_RATES.iter().position(|&r| r == hz)? as u8;
        io.call(link.idx, f.rate, 3, &[code], false).ok()?;
    } else {
        let ms = ((1000 + hz as u32 / 2) / hz as u32) as u8; // the rates are rounded: 167 Hz = 6 ms
        io.call(link.idx, f.rate, 2, &[ms], false).ok()?;
    }
    // The mouse applies the rate after acknowledging it (OpenMouse waits for its notification).
    for attempt in 0..5 {
        if read_rate(io, link, f) == Some(hz) {
            return Some(hz);
        }
        if attempt < 4 {
            io.pause(120);
        }
    }
    None
}

/// What does not change while the mouse stays on one connection: its features and the DPI values
/// and rates it accepts there. Read once per connection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Probe {
    pub link: Option<Link>,
    pub f: Features,
    pub dpi_list: Vec<u16>,
    pub rates: Vec<u16>,
    /// The running onboard profile when its format is writable: DPI levels and the polling rate
    /// are then stored there, as the mouse's own software does.
    pub profile: Option<Profile>,
}

impl Probe {
    /// Rates the profile can store on this link (v1 keeps a whole-millisecond interval).
    pub fn profile_rates(&self) -> Vec<u16> {
        let Some(p) = &self.profile else { return Vec::new() };
        self.rates.iter().copied().filter(|&hz| encode_profile_rate(&p.bytes, p.info.format, self.link.is_some_and(|l| l.wired), hz).is_some()).collect()
    }
}

pub fn probe(io: &impl HidppIo, link: Link) -> Option<Probe> {
    let f = discover(io, link.idx);
    if f.dpi == 0 && f.rate == 0 {
        return None;
    }
    let profile = read_profile(io, link, f).filter(Profile::writable);
    Some(Probe { link: Some(link), f, dpi_list: read_dpi_list(io, link, f), rates: read_rates(io, link, f), profile })
}

/// The Mouse tab's settings for a probed mouse, given its onboard mode now.
pub fn caps(p: &Probe, link: Link, mode: Option<u8>, model: &str, connection: &str) -> MouseCaps {
    if p.profile.is_some() {
        // DPI levels and rate go into the onboard profile: no switch needed, the mouse's own DPI
        // button keeps cycling the levels.
        let rates = p.profile_rates();
        return MouseCaps {
            family: FAMILY.into(),
            model: model.into(),
            connection: connection.into(),
            dpi: dpi_range(&p.dpi_list),
            dpi_writable: !p.dpi_list.is_empty(),
            polling_writable: !rates.is_empty(),
            polling_rates: rates,
            host_control: None,
            dpi_stages_max: MAX_STAGES as u8,
            ..Default::default()
        };
    }
    let live = writable(link, mode);
    MouseCaps {
        family: FAMILY.into(),
        model: model.into(),
        connection: connection.into(),
        dpi: dpi_range(&p.dpi_list),
        dpi_writable: live && !p.dpi_list.is_empty(),
        polling_rates: p.rates.clone(),
        polling_writable: live && !p.rates.is_empty(),
        host_control: if link.wired || p.f.profiles == 0 { None } else { mode.filter(|m| matches!(*m, MODE_ONBOARD | MODE_HOST)).map(|m| m == MODE_HOST) },
        dpi_stages_max: 0,
        ..Default::default()
    }
}

/// What the Mouse tab can offer for this mouse on this connection, and its current DPI.
pub fn read_caps(io: &impl HidppIo, link: Link, model: &str, connection: &str) -> Option<(MouseCaps, Features, Option<u16>)> {
    let p = probe(io, link)?;
    let mode = onboard_mode(io, link, p.f);
    Some((caps(&p, link, mode, model, connection), p.f, read_dpi(io, link, p.f)))
}

// ---- Onboard profile (0x8100): DPI levels and polling rate stored in the mouse --------------
//
// Facts from OpenMouse (src/drivers/logitech/onboard-profiles.ts and hidpp.ts; independently
// implemented here):
//   fn0 getInfo -> [memory model][profile format][macro format][profile count][..][button count]
//                  [sector count][sector size hi][sector size lo]
//   fn3 setCurrentProfile [sector hi][sector lo]   fn4 getCurrentProfile -> [sector hi][sector lo]
//   fn5 memoryRead [sector hi][sector lo][offset hi][offset lo] -> 16 bytes
//   fn6 memoryAddrWrite [sector hi][sector lo][0][0][length hi][length lo], fn7 memoryWrite 16 bytes
//   (padded with FF), fn8 memoryWriteEnd.
//   Sector: CRC-16/CCITT-FALSE (init FFFF, poly 1021) over all but the last two bytes, stored
//   big-endian in them. Base v1 (formats 1-5): [0] report interval in ms, [1] default DPI index,
//   [2] DPI-shift index, [3..13] five DPI values, little-endian, 0 = unused. Base v6 (formats 6-8):
//   [0] wireless / [1] wired rate code (125 << n Hz), [2] default index, [3] shift index,
//   [4..29] five 5-byte stages x LE, y LE, lift-off (0 = unused stage).
//   Writes are trusted only for formats 2, 3, 4, 7, 8, whose layout OpenMouse checked against real
//   dumps (format 4 = the original PRO X SUPERLIGHT, PID C094). The sequence proven on hardware for
//   formats 2-4: host mode, write the sector, read it back, onboard mode, select the sector again
//   so the mouse reloads it. A sector that fails its CRC is never written.

/// Formats whose profile layout and write were confirmed on hardware (OpenMouse).
pub const WRITABLE_FORMATS: [u8; 5] = [2, 3, 4, 7, 8];
/// Slots of the stage table.
pub const MAX_STAGES: usize = 5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProfilesInfo {
    pub format: u8,
    pub profile_count: u8,
    pub sector_count: u8,
    pub sector_size: u16,
}

pub fn parse_info(p: &[u8]) -> Option<ProfilesInfo> {
    (p.len() >= 9).then(|| ProfilesInfo { format: p[1], profile_count: p[3], sector_count: p[6], sector_size: u16::from_be_bytes([p[7], p[8]]) })
}

pub fn crc(bytes: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in &bytes[..bytes.len().saturating_sub(2)] {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}

pub fn crc_ok(bytes: &[u8]) -> bool {
    bytes.len() > 2 && crc(bytes).to_be_bytes() == bytes[bytes.len() - 2..]
}

fn apply_crc(mut bytes: Vec<u8>) -> Vec<u8> {
    let n = bytes.len();
    let [hi, lo] = crc(&bytes).to_be_bytes();
    bytes[n - 2] = hi;
    bytes[n - 1] = lo;
    bytes
}

/// DPI levels of a profile sector: values in slot order and the index the mouse starts on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stages {
    pub values: Vec<u16>,
    pub default: usize,
}

fn le(b: &[u8], i: usize) -> Option<u16> {
    let v = u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?]);
    (v != 0xFFFF).then_some(v)
}

pub fn decode_stages(sector: &[u8], format: u8) -> Stages {
    let (at, width) = if format >= 6 { (2, 5) } else { (1, 2) };
    let values: Vec<u16> = (0..MAX_STAGES).filter_map(|n| le(sector, at + 2 + n * width)).filter(|&v| v != 0).collect();
    let default = sector.get(at).copied().filter(|&d| d != 0xFF).map_or(0, usize::from).min(values.len().saturating_sub(1));
    Stages { values, default }
}

/// A copy of the sector with its stage table replaced (X = Y, each stage keeps its stored lift-off)
/// and a fresh CRC. None when the plan does not fit the table.
pub fn encode_stages(sector: &[u8], format: u8, plan: &Stages) -> Option<Vec<u8>> {
    if plan.values.is_empty() || plan.values.len() > MAX_STAGES || plan.default >= plan.values.len() || plan.values.contains(&0) {
        return None;
    }
    let (at, width) = if format >= 6 { (2, 5) } else { (1, 2) };
    let mut out = sector.to_vec();
    if out.len() < at + 2 + MAX_STAGES * width + 2 {
        return None;
    }
    out[at] = plan.default as u8;
    if usize::from(out[at + 1]) >= plan.values.len() {
        out[at + 1] = plan.default as u8; // the DPI-shift index must not point at an unused slot
    }
    let first_lod = if format >= 6 { out[at + 2 + 4] } else { 0 };
    for n in 0..MAX_STAGES {
        let base = at + 2 + n * width;
        let v = plan.values.get(n).copied().unwrap_or(0).to_le_bytes();
        out[base..base + 2].copy_from_slice(&v);
        if format >= 6 {
            out[base + 2..base + 4].copy_from_slice(&v);
            if plan.values.get(n).is_none() {
                out[base + 4] = 0;
            } else if out[base + 4] == 0 {
                out[base + 4] = if first_lod == 0 { 2 } else { first_lod }; // a new stage: lift-off of the first
            }
        }
    }
    Some(apply_crc(out))
}

/// Polling rate stored in the profile for this link.
pub fn decode_profile_rate(sector: &[u8], format: u8, wired: bool) -> Option<u16> {
    if format >= 6 {
        let code = *sector.get(if wired { 1 } else { 0 })?;
        return REPORT_RATES.get(code as usize).copied();
    }
    let ms = *sector.first()?;
    (ms != 0 && ms != 0xFF && 1000 % ms as u16 == 0).then(|| 1000 / ms as u16)
}

pub fn encode_profile_rate(sector: &[u8], format: u8, wired: bool, hz: u16) -> Option<Vec<u8>> {
    let mut out = sector.to_vec();
    if format >= 6 {
        *out.get_mut(if wired { 1 } else { 0 })? = REPORT_RATES.iter().position(|&r| r == hz)? as u8;
    } else {
        if hz == 0 || 1000 % hz != 0 || 1000 / hz > 8 {
            return None;
        }
        *out.first_mut()? = (1000 / hz) as u8;
    }
    Some(apply_crc(out))
}

/// The profile the mouse runs, read and checked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    pub info: ProfilesInfo,
    pub sector: u16,
    pub bytes: Vec<u8>,
}

impl Profile {
    pub fn writable(&self) -> bool {
        WRITABLE_FORMATS.contains(&self.info.format)
    }
}

pub fn read_sector(io: &impl HidppIo, link: Link, f: Features, sector: u16, len: usize) -> Option<Vec<u8>> {
    if len < 16 {
        return None;
    }
    let mut out = vec![0u8; len];
    let [sh, sl] = sector.to_be_bytes();
    let mut offsets: Vec<usize> = (0..len / 16).map(|n| n * 16).collect();
    if len % 16 != 0 {
        offsets.push(len - 16);
    }
    for off in offsets {
        let [oh, ol] = (off as u16).to_be_bytes();
        let p = io.call(link.idx, f.profiles, 5, &[sh, sl, oh, ol], false).ok().filter(|p| p.len() >= 16)?;
        out[off..off + 16].copy_from_slice(&p[..16]);
    }
    Some(out)
}

pub fn write_sector(io: &impl HidppIo, link: Link, f: Features, sector: u16, bytes: &[u8]) -> Option<()> {
    let [sh, sl] = sector.to_be_bytes();
    let [lh, ll] = (bytes.len() as u16).to_be_bytes();
    io.call(link.idx, f.profiles, 6, &[sh, sl, 0, 0, lh, ll], false).ok()?;
    for chunk in bytes.chunks(16) {
        let mut c = [0xFFu8; 16];
        c[..chunk.len()].copy_from_slice(chunk);
        io.call(link.idx, f.profiles, 7, &c, false).ok()?;
    }
    io.call(link.idx, f.profiles, 8, &[], false).ok()?;
    Some(())
}

/// The running profile: format, sector and bytes; None when it cannot be read or fails its CRC.
pub fn read_profile(io: &impl HidppIo, link: Link, f: Features) -> Option<Profile> {
    if f.profiles == 0 {
        return None;
    }
    // A wireless mouse that dozed off answers late or not at all to the first request, which wakes
    // it: ask again a few times before giving up (the battery poll likewise waits up to 2 s).
    let mut info_reply = Err(0);
    for attempt in 0..4 {
        info_reply = io.call(link.idx, f.profiles, 0, &[], false);
        if info_reply.is_ok() {
            break;
        }
        crate::util::debug_log(|| format!("  profile info attempt {attempt}: error {:?}", info_reply.as_ref().err()));
        io.pause(250);
    }
    let info = parse_info(&info_reply.ok()?)?;
    let cur = io.call(link.idx, f.profiles, 4, &[], false);
    crate::util::debug_log(|| format!("  profile info {info:?}, current {cur:?}"));
    let cur = cur.ok().filter(|p| p.len() >= 2)?;
    let mut sector = u16::from_be_bytes([cur[0], cur[1]]);
    if sector == 0 {
        // No profile running (host mode, a mouse that just woke). Sector 0 is the directory: read
        // as a profile it gives levels like 512 / 3 / 65280, and must never be written as one.
        sector = first_profile(&read_sector(io, link, f, 0, 16)?)?;
    }
    let len = if (16..=1024).contains(&info.sector_size) { info.sector_size as usize } else { 255 };
    let bytes = read_sector(io, link, f, sector, len);
    crate::util::debug_log(|| format!("  sector {sector}: {}", bytes.as_ref().map_or("not read".into(), |b| format!("crc ok {}", crc_ok(b)))));
    let bytes = bytes?;
    crc_ok(&bytes).then_some(Profile { info, sector, bytes })
}

/// The first enabled profile of the directory in sector 0: [sector hi, lo, enabled, 0] each.
fn first_profile(directory: &[u8]) -> Option<u16> {
    let entry = directory.chunks_exact(4).take_while(|e| e[0] != 0xFF).find(|e| e[2] != 0)?;
    Some(u16::from_be_bytes([entry[0], entry[1]])).filter(|&s| s != 0)
}

/// Stores `updated` as the running profile and makes the mouse load it; true once it reads back
/// exactly. On a failed write the old bytes are written back. Ends in onboard mode either way.
pub fn write_profile(io: &impl HidppIo, link: Link, f: Features, before: &Profile, updated: &[u8]) -> bool {
    if !before.writable() || updated.len() != before.bytes.len() || !crc_ok(updated) {
        return false;
    }
    let host = set_mode(io, link, f, MODE_HOST);
    let wrote = write_sector(io, link, f, before.sector, updated);
    let back = wrote.and_then(|_| read_sector(io, link, f, before.sector, updated.len()));
    let stored = back.as_deref() == Some(updated);
    crate::util::debug_log(|| format!("  write_profile sector {}: host {host:?}, wrote {wrote:?}, read back {}, stored {stored}", before.sector, back.as_ref().map_or("none".into(), |b| format!("{} diff", b.iter().zip(updated).filter(|(a, b)| a != b).count()))));
    if !stored {
        let _ = write_sector(io, link, f, before.sector, &before.bytes);
    }
    let _ = set_mode(io, link, f, MODE_ONBOARD);
    let [sh, sl] = before.sector.to_be_bytes();
    let _ = io.call(link.idx, f.profiles, 3, &[sh, sl], false);
    stored
}

/// The level the mouse runs on now: 0x8100 fn 0xB getCurrentDpiIndex (libratbag, hidpp20.c
/// HIDPP20_ONBOARD_PROFILES_GET_CURRENT_DPI_INDEX). Writing the profile's default level does not
/// move a running mouse to it; fn 0xC setCurrentDpiIndex does.
pub fn current_dpi_index(io: &impl HidppIo, link: Link, f: Features) -> Option<usize> {
    if f.profiles == 0 {
        return None;
    }
    io.call(link.idx, f.profiles, 0x0B, &[], false).ok()?.first().map(|&i| usize::from(i))
}

pub fn set_current_dpi_index(io: &impl HidppIo, link: Link, f: Features, slot: usize) -> Option<usize> {
    if f.profiles == 0 || slot >= MAX_STAGES {
        return None;
    }
    io.call(link.idx, f.profiles, 0x0C, &[slot as u8], false).ok()?;
    current_dpi_index(io, link, f).filter(|&i| i == slot)
}

/// A change of the stored DPI levels (slots counted from 0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageChange {
    Set { slot: usize, dpi: u16 },
    Add(u16),
    Remove(usize),
    /// Make this slot the one the mouse runs on (its default level). A mouse without a DPI button,
    /// like the PRO X SUPERLIGHT, only ever runs its default level.
    Select(usize),
}

/// The levels after `change`, or None when it does not apply.
pub fn plan_change(cur: &Stages, change: StageChange) -> Option<Stages> {
    let mut next = cur.clone();
    match change {
        StageChange::Set { slot, dpi } => *next.values.get_mut(slot)? = dpi,
        StageChange::Add(dpi) => {
            if next.values.len() >= MAX_STAGES {
                return None;
            }
            next.values.push(dpi);
        }
        StageChange::Remove(slot) => {
            if next.values.len() <= 1 || slot >= next.values.len() {
                return None;
            }
            next.values.remove(slot);
            if slot < next.default || next.default >= next.values.len() {
                next.default = next.default.saturating_sub(1);
            }
        }
        StageChange::Select(slot) => {
            if slot >= next.values.len() {
                return None;
            }
            next.default = slot;
        }
    }
    Some(next)
}

/// Writes a change of the stored DPI levels; the levels and live DPI afterwards. Every value must be
/// one the sensor advertises.
pub fn change_stages(io: &impl HidppIo, link: Link, f: Features, dpi_list: &[u16], change: StageChange) -> Option<(Stages, Option<u16>, Profile)> {
    let before = read_profile(io, link, f);
    crate::util::debug_log(|| format!("  read_profile: {:?}", before.as_ref().map(|p| (p.info, p.sector, decode_stages(&p.bytes, p.info.format)))));
    let before = before.filter(Profile::writable)?;
    let cur = decode_stages(&before.bytes, before.info.format);
    let next = plan_change(&cur, change);
    crate::util::debug_log(|| format!("  plan {next:?}, in list {}", next.as_ref().is_some_and(|n| n.values.iter().all(|v| dpi_list.contains(v)))));
    let next = next?;
    if next.values.iter().any(|v| !dpi_list.contains(v)) {
        return None;
    }
    let updated = encode_stages(&before.bytes, before.info.format, &next)?;
    if !write_profile(io, link, f, &before, &updated) {
        return None;
    }
    if let StageChange::Select(slot) = change {
        // Also move the running mouse there now, not only after it reconnects.
        let now = set_current_dpi_index(io, link, f, slot);
        crate::util::debug_log(|| format!("  set current DPI index {slot}: {now:?}"));
    }
    let after = Profile { bytes: updated, ..before };
    Some((next, read_dpi(io, link, f), after))
}

/// Stores the polling rate in the running profile; the rate the mouse runs afterwards.
pub fn change_profile_rate(io: &impl HidppIo, link: Link, f: Features, rates: &[u16], hz: u16) -> Option<(u16, Profile)> {
    if !rates.contains(&hz) {
        return None;
    }
    let before = read_profile(io, link, f).filter(Profile::writable)?;
    let updated = encode_profile_rate(&before.bytes, before.info.format, link.wired, hz)?;
    if !write_profile(io, link, f, &before, &updated) {
        return None;
    }
    for attempt in 0..5 {
        if read_rate(io, link, f) == Some(hz) {
            return Some((hz, Profile { bytes: updated, ..before }));
        }
        if attempt < 4 {
            io.pause(120);
        }
    }
    None
}

/// Index of the stage the mouse runs on: the one whose value is the live DPI, else the default.
pub fn active_stage(stages: &Stages, live_dpi: Option<u16>) -> usize {
    live_dpi.and_then(|d| stages.values.iter().position(|&v| v == d)).unwrap_or(stages.default)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// A simulated HID++ 2.0 mouse: a feature table and a handler per (feature id, function).
    /// Not a recording of a real mouse unless a test says so.
    pub(crate) struct Sim {
        pub table: Vec<u16>,
        pub sent: RefCell<Vec<(u16, u8, Vec<u8>, bool)>>,
        #[allow(clippy::type_complexity)]
        pub on: HashMap<(u16, u8), Box<dyn Fn(&[u8], &RefCell<HashMap<&'static str, u16>>) -> Result<Vec<u8>, u8>>>,
        pub state: RefCell<HashMap<&'static str, u16>>,
        /// Onboard memory by sector, served by 0x8100 fn5-8 when a test fills it.
        pub mem: RefCell<HashMap<u16, Vec<u8>>>,
        wbuf: RefCell<Option<(u16, usize, Vec<u8>)>>,
    }

    impl Sim {
        pub fn new(table: &[u16]) -> Self {
            Self { table: table.to_vec(), sent: RefCell::default(), on: HashMap::new(), state: RefCell::default(), mem: RefCell::default(), wbuf: RefCell::default() }
        }

        pub fn on(mut self, id: u16, func: u8, h: impl Fn(&[u8], &RefCell<HashMap<&'static str, u16>>) -> Result<Vec<u8>, u8> + 'static) -> Self {
            self.on.insert((id, func), Box::new(h));
            self
        }

        pub fn set(self, k: &'static str, v: u16) -> Self {
            self.state.borrow_mut().insert(k, v);
            self
        }

        fn id_of(&self, index: u8) -> Option<u16> {
            self.table.get(index as usize).copied()
        }
    }

    impl HidppIo for Sim {
        fn call(&self, _idx: u8, feature: u8, func: u8, params: &[u8], short: bool) -> Result<Vec<u8>, u8> {
            if feature == 0 {
                let id = u16::from_be_bytes([params[0], params[1]]);
                let index = self.table.iter().position(|&t| t == id).filter(|&i| i > 0).unwrap_or(0);
                return Ok(vec![index as u8, 0, 0]);
            }
            let id = self.id_of(feature).ok_or(0x05u8)?;
            self.sent.borrow_mut().push((id, func, params.to_vec(), short));
            if id == 0x8100 && (5..=8).contains(&func) && !self.mem.borrow().is_empty() {
                let sector = |p: &[u8]| u16::from_be_bytes([p[0], p[1]]);
                return match func {
                    5 => {
                        let mem = self.mem.borrow();
                        let b = mem.get(&sector(params)).ok_or(0x02u8)?;
                        let off = u16::from_be_bytes([params[2], params[3]]) as usize;
                        Ok(b.get(off..off + 16).ok_or(0x02u8)?.to_vec())
                    }
                    6 => {
                        *self.wbuf.borrow_mut() = Some((sector(params), u16::from_be_bytes([params[4], params[5]]) as usize, Vec::new()));
                        Ok(vec![])
                    }
                    7 => {
                        self.wbuf.borrow_mut().as_mut().ok_or(0x02u8)?.2.extend_from_slice(params);
                        Ok(vec![])
                    }
                    _ => {
                        let (sec, len, mut data) = self.wbuf.borrow_mut().take().ok_or(0x02u8)?;
                        data.truncate(len);
                        if !crc_ok(&data) || self.state.borrow().get("refuse_writes").is_some() {
                            return Err(0x05); // the mouse checks the CRC on memoryWriteEnd
                        }
                        self.mem.borrow_mut().insert(sec, data);
                        Ok(vec![])
                    }
                };
            }
            match self.on.get(&(id, func)) {
                Some(h) => h(params, &self.state),
                None => Err(0x07), // function not supported
            }
        }
    }

    pub(crate) fn wireless() -> Link {
        Link { idx: 1, wired: false }
    }

    pub(crate) fn cable() -> Link {
        Link { idx: 0xFF, wired: true }
    }

    fn be(v: u16) -> [u8; 2] {
        v.to_be_bytes()
    }

    /// Extended DPI 100..=32000 step 50 (as a SUPERLIGHT 2's range would be encoded), extended
    /// report rate with 8 kHz on LIGHTSPEED, onboard profiles in host mode. Simulated.
    pub(crate) fn superlight2_like() -> Sim {
        Sim::new(&[0x0000, 0x0001, 0x0003, 0x0005, 0x1004, 0x2202, 0x8061, 0x8100])
            .set("dpi", 1600)
            .set("rate", 3)
            .set("mode", 2)
            .on(0x2202, 1, |_, _| Ok(vec![0, 0, 0x02, 0, 0])) // lift-off, no separate Y
            .on(0x2202, 2, |p, _| {
                let page = p[2];
                let list = [be(100), be(0xE000 | 50), be(32000), [0, 0]].concat();
                let mut out = vec![0, 0, page];
                out.extend(list.iter().skip(page as usize * 13).take(13));
                Ok(out)
            })
            .on(0x2202, 5, |_, s| {
                let d = be(s.borrow()["dpi"]);
                Ok(vec![0, d[0], d[1], 0x06, 0x40, 0, 0, 0x06, 0x40, 0x02])
            })
            .on(0x2202, 6, |p, s| {
                s.borrow_mut().insert("dpi", u16::from_be_bytes([p[1], p[2]]));
                s.borrow_mut().insert("lod", p[5] as u16);
                Ok(vec![])
            })
            .on(0x8061, 1, |p, _| Ok(if p[0] == 1 { vec![0x00, 0x7F] } else { vec![0x00, 0x0F] }))
            .on(0x8061, 2, |_, s| Ok(vec![s.borrow()["rate"] as u8]))
            .on(0x8061, 3, |p, s| {
                s.borrow_mut().insert("rate", p[0] as u16);
                Ok(vec![])
            })
            .on(0x8100, 2, |_, s| Ok(vec![s.borrow()["mode"] as u8]))
            .on(0x8100, 1, |p, s| {
                s.borrow_mut().insert("mode", p[0] as u16);
                Ok(vec![])
            })
    }

    /// HERO-era mouse: 0x2201 with a discrete list and 0x8060 (1/2/4/8 ms). Simulated.
    pub(crate) fn hero_like() -> Sim {
        Sim::new(&[0x0000, 0x0001, 0x1000, 0x2201, 0x8060, 0x8100])
            .set("dpi", 800)
            .set("ms", 1)
            .set("mode", 1)
            .on(0x2201, 1, |_, _| Ok([vec![0], be(400).to_vec(), be(800).to_vec(), be(1600).to_vec(), be(3200).to_vec(), vec![0, 0]].concat()))
            .on(0x2201, 2, |_, s| {
                let d = be(s.borrow()["dpi"]);
                Ok(vec![0, d[0], d[1], 0x03, 0x20])
            })
            .on(0x2201, 3, |p, s| {
                s.borrow_mut().insert("dpi", u16::from_be_bytes([p[1], p[2]]));
                Ok(vec![])
            })
            .on(0x8060, 0, |_, _| Ok(vec![0b1000_1011]))
            .on(0x8060, 1, |_, s| Ok(vec![s.borrow()["ms"] as u8]))
            .on(0x8060, 2, |p, s| {
                s.borrow_mut().insert("ms", p[0] as u16);
                Ok(vec![])
            })
            .on(0x8100, 2, |_, s| Ok(vec![s.borrow()["mode"] as u8]))
    }

    #[test]
    fn dpi_list_with_ranges_and_pages() {
        let (v, done) = parse_dpi_list(&[0x00, 0x64, 0xE0, 0x32, 0x01, 0x2C, 0, 0]);
        assert_eq!(v, [100, 150, 200, 250, 300]);
        assert!(done);
        let (v, done) = parse_dpi_list(&[0x01, 0x90, 0x03, 0x20]);
        assert_eq!((v, done), (vec![400, 800], false)); // more pages to come
        let (v, done) = parse_dpi_list(&[0x00, 0x64, 0xE0, 0x32]);
        assert_eq!((v, done), (vec![100], false)); // range end on the next page
        assert_eq!(parse_dpi_list(&[0xE0, 0x32, 0x01, 0x00]), (vec![], true)); // a range with no start
        assert_eq!(dpi_range(&[400, 800, 1600, 3200]), Some((400, 3200, 400)));
        assert_eq!(dpi_range(&[]), None);
    }

    #[test]
    fn rate_masks() {
        assert_eq!(mask_rates(&[0x00, 0x7F]), REPORT_RATES);
        assert_eq!(mask_rates(&[0x00, 0x0F]), [125, 250, 500, 1000]);
        assert_eq!(bitmap_rates(0b1000_1011), [125, 250, 500, 1000]);
        assert_eq!(bitmap_rates(0), Vec::<u16>::new());
    }

    #[test]
    fn extended_mouse_on_lightspeed() {
        let m = superlight2_like();
        let (caps, f, dpi) = read_caps(&m, wireless(), "Logitech G PRO X SUPERLIGHT 2", "Logitech receiver").unwrap();
        assert!(f.dpi_extended && f.rate_extended);
        assert_eq!(caps.dpi, Some((100, 32000, 50)));
        assert_eq!(caps.polling_rates, REPORT_RATES); // LIGHTSPEED list, up to 8 kHz
        assert!(caps.dpi_writable && caps.polling_writable); // host mode
        assert_eq!(dpi, Some(1600));
        assert_eq!(read_rate(&m, wireless(), f), Some(1000));
        // The list was read page by page until its end.
        assert!(m.sent.borrow().iter().any(|(id, func, p, _)| *id == 0x2202 && *func == 2 && p == &[0, 0, 0]));
    }

    #[test]
    fn extended_mouse_on_cable_lists_cable_rates() {
        let m = superlight2_like();
        let (caps, f, _) = read_caps(&m, cable(), "x", "USB cable").unwrap();
        assert_eq!(caps.polling_rates, [125, 250, 500, 1000]);
        assert!(m.sent.borrow().iter().any(|(id, func, p, _)| *id == 0x8061 && *func == 1 && p == &[0]));
        assert_eq!(read_rate(&m, cable(), f), Some(1000));
    }

    #[test]
    fn lightspeed_list_on_function_0() {
        // Firmware that answers fn1 with the cable's list keeps the LIGHTSPEED list on fn0 (OpenMouse test).
        let m = superlight2_like().on(0x8061, 1, |_, _| Ok(vec![0x00, 0x0F])).on(0x8061, 0, |p, _| Ok(if p[0] == 1 { vec![0x00, 0x7F] } else { vec![0x00, 0x0F] }));
        let f = discover(&m, 1);
        assert_eq!(read_rates(&m, wireless(), f), REPORT_RATES);
        let m = superlight2_like().on(0x8061, 1, |_, _| Ok(vec![0x00, 0x0F]));
        assert_eq!(read_rates(&m, wireless(), discover(&m, 1)), [125, 250, 500, 1000]); // fn0 refused: fn1's list
    }

    #[test]
    fn extended_dpi_write_keeps_lift_off_and_sends_long() {
        let m = superlight2_like();
        let f = discover(&m, 1);
        assert_eq!(write_dpi(&m, wireless(), f, 3200), Some(3200));
        let w: Vec<_> = m.sent.borrow().iter().filter(|(id, func, _, _)| *id == 0x2202 && *func == 6).cloned().collect();
        assert_eq!(w, [(0x2202, 6, vec![0, 0x0C, 0x80, 0, 0, 0x02], false)]); // Y 0 (one axis), lod kept
        assert_eq!(write_dpi(&m, wireless(), f, 3225), None); // not on the 50 grid: nothing written
        assert_eq!(m.sent.borrow().iter().filter(|(_, func, _, _)| *func == 6).count(), 1);
    }

    #[test]
    fn extended_rate_write_is_confirmed_by_reading_back() {
        let m = superlight2_like();
        let f = discover(&m, 1);
        assert_eq!(write_rate(&m, wireless(), f, 8000), Some(8000));
        assert!(m.sent.borrow().iter().any(|(id, func, p, _)| *id == 0x8061 && *func == 3 && p == &[6]));
        assert_eq!(write_rate(&m, cable(), f, 8000), None); // not on the cable's list
        // A mouse that acknowledges but keeps its rate: not confirmed.
        let stuck = superlight2_like().on(0x8061, 3, |_, _| Ok(vec![]));
        assert_eq!(write_rate(&stuck, wireless(), discover(&stuck, 1), 500), None);
    }

    #[test]
    fn hero_mouse_in_onboard_mode() {
        let m = hero_like();
        let (caps, f, dpi) = read_caps(&m, wireless(), "Logitech G502 HERO", "Logitech receiver").unwrap();
        assert!(!f.dpi_extended && !f.rate_extended);
        assert_eq!(caps.dpi, Some((400, 3200, 400)));
        assert_eq!(caps.polling_rates, [125, 250, 500, 1000]);
        assert!(!caps.dpi_writable && !caps.polling_writable); // onboard profile in charge, on a receiver
        assert_eq!(dpi, Some(800));
        assert_eq!(read_rate(&m, wireless(), f), Some(1000));
        // On its cable the live write is allowed in onboard mode, and 0x2201 goes short.
        let (caps, _, _) = read_caps(&m, cable(), "x", "USB cable").unwrap();
        assert!(caps.dpi_writable && caps.polling_writable);
        assert_eq!(write_dpi(&m, cable(), f, 1600), Some(1600));
        assert!(m.sent.borrow().iter().any(|(id, func, p, short)| *id == 0x2201 && *func == 3 && p == &[0, 0x06, 0x40] && *short));
        assert_eq!(write_dpi(&m, cable(), f, 1000), None); // not advertised
        assert_eq!(write_rate(&m, cable(), f, 500), Some(500));
        assert!(m.sent.borrow().iter().any(|(id, func, p, _)| *id == 0x8060 && *func == 2 && p == &[2]));
        let every = hero_like().on(0x8060, 0, |_, _| Ok(vec![0xFF]));
        for hz in bitmap_rates(0xFF) {
            assert_eq!(write_rate(&every, cable(), discover(&every, 1), hz), Some(hz));
        }
    }

    #[test]
    fn default_dpi_when_current_reads_zero() {
        let m = hero_like().set("dpi", 0);
        assert_eq!(read_dpi(&m, wireless(), discover(&m, 1)), Some(800)); // 0x0320 default
    }

    #[test]
    fn no_setting_features_no_caps() {
        let m = Sim::new(&[0x0000, 0x0001, 0x1004]);
        assert!(read_caps(&m, wireless(), "x", "y").is_none());
        assert_eq!(m.sent.borrow().len(), 0);
    }

    #[test]
    fn switching_control_to_the_app_and_back() {
        // Simulated. On hardware (2026-12-11, PRO X SUPERLIGHT wpid 4093 on a C547 receiver) the
        // read side was seen: onboard mode, DPI 800, list 100..=25600 step 50, rates 125..1000.
        let m = superlight2_like().set("mode", 1);
        let (caps, f, _) = read_caps(&m, wireless(), "x", "Logitech receiver").unwrap();
        assert_eq!(caps.host_control, Some(false));
        assert!(!caps.dpi_writable && !caps.polling_writable);
        assert_eq!(set_mode(&m, wireless(), f, MODE_HOST), Some(MODE_HOST));
        assert!(m.sent.borrow().iter().any(|(id, func, p, _)| *id == 0x8100 && *func == 1 && p == &[2]));
        let (caps, _, _) = read_caps(&m, wireless(), "x", "Logitech receiver").unwrap();
        assert_eq!(caps.host_control, Some(true));
        assert!(caps.dpi_writable && caps.polling_writable);
        assert_eq!(set_mode(&m, wireless(), f, MODE_ONBOARD), Some(MODE_ONBOARD));
        assert_eq!(set_mode(&m, wireless(), f, 0), None); // not a mode: nothing sent
        assert_eq!(m.sent.borrow().iter().filter(|(id, func, _, _)| *id == 0x8100 && *func == 1).count(), 2);
        // A mouse that keeps its mode is not confirmed.
        let stuck = superlight2_like().set("mode", 1).on(0x8100, 1, |_, _| Ok(vec![]));
        assert_eq!(set_mode(&stuck, wireless(), discover(&stuck, 1), MODE_HOST), None);
        // On a cable there is nothing to switch.
        let (caps, _, _) = read_caps(&m, cable(), "x", "USB cable").unwrap();
        assert_eq!(caps.host_control, None);
    }

    fn hex(s: &str) -> Vec<u8> {
        s.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }

    /// Recorded on hardware: getInfo reply and the untouched factory sector 1 of a PRO X SUPERLIGHT
    /// (PID C094, firmware MPM25.01_B0018), as published in OpenMouse's tests (issue #159). Only the
    /// parameter bytes (from byte 3 of the HID++ reply) are used here.
    fn superlight_c094_sector() -> Vec<u8> {
        let mut s = vec![0xFF; 255];
        for (at, row) in [
            (0x00, "01 00 00 20 03 00 00 00 00 00 00 00 00 ff ff ff"),
            (0x10, "ff 00 ff ff ff ff ff ff ff ff ff ff ff ff ff ff"),
            (0x20, "80 01 00 01 80 01 00 02 80 01 00 04 80 01 00 08"),
            (0x30, "80 01 00 10 ff ff ff ff ff ff ff ff ff ff ff ff"),
            (0xd0, "00 00 00 00 00 00 1f 40 00 00 00 00 00 00 00 00"),
            (0xe0, "00 1f 40 00 00 00 ff ff ff ff ff ff ff ff ff ff"),
        ] {
            let b = hex(row);
            s[at..at + b.len()].copy_from_slice(&b);
        }
        let tail = hex("ff ff ff ff ff ff ff ff ff ff ff ff ff dd 75");
        s[0xF0..].copy_from_slice(&tail);
        s
    }

    #[test]
    fn recorded_superlight_profile_decodes() {
        let info = parse_info(&hex("01 04 01 05 01 05 10 00 ff 0a 04 00 00")).unwrap();
        assert_eq!(info, ProfilesInfo { format: 4, profile_count: 5, sector_count: 16, sector_size: 255 });
        let sector = superlight_c094_sector();
        assert!(crc_ok(&sector)); // its own stored CRC DD75
        assert_eq!(decode_stages(&sector, 4), Stages { values: vec![800], default: 0 });
        assert_eq!(decode_profile_rate(&sector, 4, false), Some(1000));
        // Editing keeps every other byte and gives a valid CRC.
        let plan = Stages { values: vec![800, 1600, 3200], default: 0 };
        let out = encode_stages(&sector, 4, &plan).unwrap();
        assert!(crc_ok(&out));
        assert_eq!(decode_stages(&out, 4), plan);
        assert_eq!(&out[3..11], &[0x20, 0x03, 0x40, 0x06, 0x80, 0x0C, 0, 0]);
        let diff: Vec<usize> = (0..253).filter(|&i| out[i] != sector[i]).collect();
        assert_eq!(diff, [5, 6, 7, 8]); // only the two new DPI values
        let rate = encode_profile_rate(&sector, 4, false, 500).unwrap();
        assert_eq!((rate[0], decode_profile_rate(&rate, 4, true)), (2, Some(500)));
        assert!(encode_profile_rate(&sector, 4, false, 2000).is_none()); // no 0.5 ms interval in v1
        assert!(encode_stages(&sector, 4, &Stages { values: vec![800; 6], default: 0 }).is_none());
        assert!(encode_stages(&sector, 4, &Stages { values: vec![800], default: 1 }).is_none());
    }

    #[test]
    fn the_directory_is_not_a_profile() {
        assert_eq!(first_profile(&[0, 1, 0, 0, 0, 2, 1, 0, 0xFF, 0xFF, 0, 0]), Some(2));
        assert_eq!(first_profile(&[0xFF; 16]), None);
    }

    #[test]
    fn v6_stages_keep_lift_off() {
        // Format 7 factory sector as OpenMouse captured it from G HUB (stages 800/1200/1600/2400/3200).
        let mut sector = vec![0xFF; 255];
        let head = hex("03 03 00 00 20 03 20 03 02 b0 04 b0 04 02 40 06 40 06 02 60 09 60 09 02 80 0c 80 0c 02 00 00 00");
        sector[..head.len()].copy_from_slice(&head);
        let sector = apply_crc(sector);
        assert_eq!(decode_stages(&sector, 7), Stages { values: vec![800, 1200, 1600, 2400, 3200], default: 0 });
        assert_eq!((decode_profile_rate(&sector, 7, false), decode_profile_rate(&sector, 7, true)), (Some(1000), Some(1000)));
        let out = encode_stages(&sector, 7, &Stages { values: vec![400, 1200], default: 1 }).unwrap();
        assert_eq!(decode_stages(&out, 7), Stages { values: vec![400, 1200], default: 1 });
        assert_eq!(&out[4..9], &[0x90, 0x01, 0x90, 0x01, 0x02]); // X = Y, lift-off kept
        assert_eq!(&out[14..19], &[0, 0, 0, 0, 0]); // slot 3 cleared
        let rate = encode_profile_rate(&sector, 7, false, 8000).unwrap();
        assert_eq!((rate[0], rate[1]), (6, 3)); // wireless only
    }

    /// A HERO-era mouse with onboard memory holding the recorded SUPERLIGHT sector. Simulated.
    fn with_memory(m: Sim) -> Sim {
        let m = m
            .on(0x8100, 0, |_, _| Ok(hex("01 04 01 05 01 05 10 00 ff")))
            .on(0x8100, 4, |_, s| Ok(vec![0, s.borrow().get("profile").copied().unwrap_or(1) as u8]))
            .on(0x8100, 3, |p, s| {
                let reloads = s.borrow().get("reloads").copied().unwrap_or(0) + 1;
                s.borrow_mut().insert("profile", p[1] as u16);
                s.borrow_mut().insert("reloads", reloads);
                Ok(vec![])
            })
            .on(0x8100, 1, |p, s| {
                s.borrow_mut().insert("mode", p[0] as u16);
                Ok(vec![])
            })
            .on(0x8100, 0x0B, |_, s| Ok(vec![s.borrow().get("level").copied().unwrap_or(0) as u8]))
            .on(0x8100, 0x0C, |p, s| {
                s.borrow_mut().insert("level", p[0] as u16);
                Ok(vec![])
            });
        m.mem.borrow_mut().insert(1, superlight_c094_sector());
        m
    }

    #[test]
    fn profile_write_follows_the_proven_sequence() {
        let m = with_memory(hero_like());
        let f = discover(&m, 1);
        let before = read_profile(&m, wireless(), f).unwrap();
        assert!(before.writable() && before.sector == 1);
        let updated = encode_stages(&before.bytes, 4, &Stages { values: vec![800, 1600], default: 0 }).unwrap();
        m.sent.borrow_mut().clear();
        assert!(write_profile(&m, wireless(), f, &before, &updated));
        assert_eq!(m.mem.borrow()[&1], updated);
        let order: Vec<(u8, Vec<u8>)> = m.sent.borrow().iter().filter(|(id, func, _, _)| *id == 0x8100 && *func != 7 && *func != 5).map(|(_, func, p, _)| (*func, p.clone())).collect();
        assert_eq!(order, vec![
            (1, vec![2]), (2, vec![]),                     // host mode, confirmed
            (6, vec![0, 1, 0, 0, 0, 255]), (8, vec![]),   // write sector 1, 255 bytes
            (1, vec![1]), (2, vec![]),                     // back to onboard
            (3, vec![0, 1]),                               // reload the profile
        ]);
        assert_eq!(m.sent.borrow().iter().filter(|(id, func, _, _)| *id == 0x8100 && *func == 7).count(), 16); // 255 bytes in 16-byte chunks
        assert_eq!(m.state.borrow()["mode"], 1);
    }

    #[test]
    fn a_refused_write_restores_the_old_profile() {
        let m = with_memory(hero_like());
        let f = discover(&m, 1);
        let before = read_profile(&m, wireless(), f).unwrap();
        let updated = encode_stages(&before.bytes, 4, &Stages { values: vec![1600], default: 0 }).unwrap();
        m.state.borrow_mut().insert("refuse_writes", 1);
        assert!(!write_profile(&m, wireless(), f, &before, &updated));
        assert_eq!(m.mem.borrow()[&1], before.bytes);
        assert_eq!(m.state.borrow()["mode"], 1); // back on its own profile
        // Never written: a sector with a broken CRC, an unknown format, a size change.
        let mut bad = updated.clone();
        bad[3] ^= 1;
        assert!(!write_profile(&m, wireless(), f, &before, &bad));
        let unknown = Profile { info: ProfilesInfo { format: 6, ..before.info }, ..before.clone() };
        assert!(!write_profile(&m, wireless(), f, &unknown, &updated));
        assert!(!write_profile(&m, wireless(), f, &before, &updated[..200]));
    }

    #[test]
    fn a_dozing_mouse_is_asked_again() {
        // Seen on hardware (PRO X SUPERLIGHT left alone): the first requests go unanswered.
        let m = with_memory(hero_like()).on(0x8100, 0, |_, s| {
            let n = s.borrow().get("asked").copied().unwrap_or(0) + 1;
            s.borrow_mut().insert("asked", n);
            if n < 3 { Err(0) } else { Ok(hex("01 04 01 05 01 05 10 00 ff")) }
        });
        let p = read_profile(&m, wireless(), discover(&m, 1)).unwrap();
        assert_eq!((p.info.format, p.sector), (4, 1));
        let asleep = with_memory(hero_like()).on(0x8100, 0, |_, _| Err(0));
        assert!(read_profile(&asleep, wireless(), discover(&asleep, 1)).is_none()); // gives up after 4 tries
        assert_eq!(asleep.sent.borrow().iter().filter(|(id, func, _, _)| *id == 0x8100 && *func == 0).count(), 4);
    }

    #[test]
    fn a_profile_with_a_bad_crc_is_not_opened() {
        let m = with_memory(hero_like());
        m.mem.borrow_mut().get_mut(&1).unwrap()[3] = 0x21;
        assert!(read_profile(&m, wireless(), discover(&m, 1)).is_none());
    }

    #[test]
    fn selecting_a_level_makes_it_the_default() {
        let m = with_memory(hero_like());
        let f = discover(&m, 1);
        let list: Vec<u16> = (1..=128).map(|n| n * 50).collect();
        let (st, _, _) = change_stages(&m, wireless(), f, &list, StageChange::Add(1600)).unwrap();
        assert_eq!(st, Stages { values: vec![800, 1600], default: 0 });
        let (st, _, after) = change_stages(&m, wireless(), f, &list, StageChange::Select(1)).unwrap();
        assert_eq!(st.default, 1);
        assert_eq!(after.bytes[1], 1); // v1: default index at byte 1
        assert_eq!(m.state.borrow()["profile"], 1); // reloaded
        // Seen on hardware (PRO X SUPERLIGHT): the reload keeps the running level, so it is moved
        // there with setCurrentDpiIndex (0x8100 fn 0xC) and read back with fn 0xB.
        assert_eq!(current_dpi_index(&m, wireless(), f), Some(1));
        assert!(m.sent.borrow().iter().any(|(id, func, p, _)| *id == 0x8100 && *func == 0x0C && p == &[1]));
        assert_eq!(set_current_dpi_index(&m, wireless(), f, 5), None); // past the table: nothing sent
        assert!(plan_change(&st, StageChange::Select(2)).is_none());
    }

    #[test]
    fn active_stage_follows_the_live_dpi() {
        let st = Stages { values: vec![400, 800, 1600], default: 1 };
        assert_eq!(active_stage(&st, Some(1600)), 2);
        assert_eq!(active_stage(&st, Some(1000)), 1); // not a stored value: the default
        assert_eq!(active_stage(&st, None), 1);
    }

    #[test]
    fn writable_rules() {
        assert!(writable(cable(), Some(1)));
        assert!(!writable(wireless(), Some(1)));
        assert!(writable(wireless(), Some(2)));
        assert!(writable(wireless(), None));
    }
}
