//! The processor's temperature, as another program measured it.
//!
//! Windows has none for most desktop boards: it sits in the processor's own registers, which only a
//! kernel driver can read. It comes from this add-on's own helper where the user allowed one (see
//! `helper.rs`), else from what a monitoring tool publishes in shared memory while it runs:
//!  * Core Temp (`CoreTempMappingObjectEx`; layout as in Rainmeter's Core Temp plugin);
//!  * HWiNFO with "Shared Memory Support" on (`Global\HWiNFO_SENS_SM2`; layout as in nwinfo);
//!  * MSI Afterburner with the CPU temperature monitored (`MAHMSharedMemory`, source id 0x80).
//!
//! On ARM Windows itself has thermal zones on the chip (`zones`), read when no tool offers one.
//!
//! Nothing is written to them and nothing is started.

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Memory::{FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, VirtualQuery};
use windows::core::{Owned, PCWSTR, w};

/// More than any of the three maps; a bigger one is not theirs.
const MAX_MAP: usize = 8 << 20;
/// A reading older than this (seconds) is left over from a tool that stopped measuring.
const STALE_SECS: i64 = 30;

/// The processor temperature in °C from the first tool that offers one.
pub fn read() -> Option<i32> {
    let now = crate::now_secs() as i64;
    copy(crate::helper::MAP_NAME)
        .and_then(|m| own(&m, now))
        .or_else(|| copy(w!("CoreTempMappingObjectEx")).and_then(|m| core_temp(&m)))
        .or_else(|| copy(w!("Global\\HWiNFO_SENS_SM2")).and_then(|m| hwinfo(&m, now)))
        .or_else(|| copy(w!("MAHMSharedMemory")).and_then(|m| afterburner(&m, now)))
        .or_else(|| if cfg!(target_arch = "aarch64") { hottest(&zones()) } else { None })
}

/// Windows' thermal zones in tenths of a kelvin. Not on x86: there they are the board's, often a
/// number that never changes.
fn zones() -> Vec<(String, f64)> {
    crate::top::counter(w!("\\Thermal Zone Information(*)\\High Precision Temperature"), std::time::Duration::ZERO)
}

/// The hottest zone as °C: processor, graphics and memory are one chip there, so its hottest place is
/// what a processor's temperature says elsewhere.
/// shortcut: by heat, not by name, as every maker names the zones differently; a list of names once ARM users report them.
fn hottest(zones: &[(String, f64)]) -> Option<i32> {
    zones.iter().filter_map(|z| plausible(z.1 / 10.0 - 273.15)).max()
}

/// A copy of the whole named shared memory, None while nothing offers it.
fn copy(name: PCWSTR) -> Option<Vec<u8>> {
    unsafe {
        let map: Owned<HANDLE> = Owned::new(OpenFileMappingW(FILE_MAP_READ.0, false, name).ok()?);
        let view: MEMORY_MAPPED_VIEW_ADDRESS = MapViewOfFile(*map, FILE_MAP_READ, 0, 0, 0);
        if view.Value.is_null() {
            return None;
        }
        let mut info = MEMORY_BASIC_INFORMATION::default();
        let known = VirtualQuery(Some(view.Value), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) != 0;
        let bytes = known.then(|| std::slice::from_raw_parts(view.Value.cast::<u8>(), info.RegionSize.min(MAX_MAP)).to_vec());
        let _ = UnmapViewOfFile(view);
        bytes
    }
}

fn at<const N: usize>(b: &[u8], offset: usize) -> Option<[u8; N]> {
    b.get(offset..offset.checked_add(N)?)?.try_into().ok()
}

fn u32_at(b: &[u8], offset: usize) -> Option<u32> {
    at(b, offset).map(u32::from_le_bytes)
}

fn f32_at(b: &[u8], offset: usize) -> Option<f32> {
    at(b, offset).map(f32::from_le_bytes)
}

/// A number a running processor can have, as whole °C.
fn plausible(celsius: f64) -> Option<i32> {
    (1.0..=125.0).contains(&celsius).then(|| celsius.round() as i32)
}

fn celsius(value: f64, fahrenheit: bool) -> f64 {
    if fahrenheit { (value - 32.0) * 5.0 / 9.0 } else { value }
}

fn own(b: &[u8], now: i64) -> Option<i32> {
    if u32_at(b, 0)? != crate::helper::MAGIC || now.saturating_sub(i64::from_le_bytes(at(b, 8)?)) > STALE_SECS {
        return None;
    }
    plausible(f64::from(i32::from_le_bytes(at(b, 4)?)))
}

/// Core Temp: the hottest core. `fTemp` may hold the distance to TjMax instead.
fn core_temp(b: &[u8]) -> Option<i32> {
    const TJ_MAX: usize = 1024;
    const CORES: usize = 1536;
    const TEMPS: usize = 1544;
    const FAHRENHEIT: usize = 2684;
    const DELTA: usize = 2685;
    let (cores, cpus) = (u32_at(b, CORES)? as usize, u32_at(b, CORES + 4)? as usize);
    let count = cores.checked_mul(cpus.max(1)).filter(|n| (1..=256).contains(n))?;
    let (fahrenheit, delta) = (*b.get(FAHRENHEIT)? != 0, *b.get(DELTA)? != 0);
    let mut hottest = None;
    for i in 0..count {
        let mut t = f64::from(f32_at(b, TEMPS + 4 * i)?);
        if delta {
            t = f64::from(u32_at(b, TJ_MAX + 4 * (i / cores).min(127))?) - t;
        }
        hottest = hottest.max(plausible(celsius(t, fahrenheit)));
    }
    hottest
}

/// HWiNFO's temperature readings that are the whole processor's, the best first.
const HWINFO_LABELS: [&str; 5] = ["CPU (Tctl/Tdie)", "CPU Package", "CPU Die (average)", "CPU (Tdie)", "CPU"];

fn hwinfo(b: &[u8], now: i64) -> Option<i32> {
    // "HWiS" while it measures; "DEAD" once it stopped sharing.
    if u32_at(b, 0)? != 0x5369_5748 || now.saturating_sub(i64::from_le_bytes(at(b, 12)?)) > STALE_SECS {
        return None;
    }
    let (offset, size, count) = (u32_at(b, 32)? as usize, u32_at(b, 36)? as usize, u32_at(b, 40)? as usize);
    if size < 292 {
        return None;
    }
    let mut best: Option<(usize, i32)> = None;
    for i in 0..count.min(4096) {
        let r = offset.checked_add(i * size).and_then(|from| b.get(from..from.checked_add(size)?))?;
        // Reading type 1: a temperature.
        if u32_at(r, 0)? != 1 {
            continue;
        }
        let label = text(&r[12..140]);
        let Some(rank) = HWINFO_LABELS.iter().position(|l| label == l.as_bytes()) else { continue };
        let value = f64::from_le_bytes(at(r, 284)?);
        if let Some(t) = plausible(celsius(value, text(&r[268..284]).contains(&b'F')))
            && best.is_none_or(|b| rank < b.0)
        {
            best = Some((rank, t));
        }
    }
    best.map(|b| b.1)
}

fn afterburner(b: &[u8], now: i64) -> Option<i32> {
    const CPU_TEMPERATURE: u32 = 0x80;
    if u32_at(b, 0)? != 0x4D41_484D || now - i64::from(u32_at(b, 20)?) > STALE_SECS {
        return None;
    }
    let (header, count, size) = (u32_at(b, 8)? as usize, u32_at(b, 12)? as usize, u32_at(b, 16)? as usize);
    if size < 1324 {
        return None;
    }
    (0..count.min(1024)).find_map(|i| {
        let e = header.checked_add(i * size).and_then(|from| b.get(from..from.checked_add(size)?))?;
        if u32_at(e, 1320)? != CPU_TEMPERATURE {
            return None;
        }
        plausible(celsius(f64::from(f32_at(e, 1300)?), text(&e[260..520]).contains(&b'F')))
    })
}

/// A NUL-terminated text field.
fn text(field: &[u8]) -> &[u8] {
    field.split(|&c| c == 0).next().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(b: &mut [u8], offset: usize, bytes: &[u8]) {
        b[offset..offset + bytes.len()].copy_from_slice(bytes);
    }

    #[test]
    fn the_hottest_thermal_zone_is_the_chips_temperature() {
        let z = |t: &[f64]| hottest(&t.iter().map(|&t| (String::new(), t)).collect::<Vec<_>>());
        assert_eq!(z(&[3031.5, 3331.5, 2981.5]), Some(60));
        // Zones that say nothing: 0 K, freezing, far too hot.
        assert_eq!(z(&[0.0, 2731.5, 9000.0]), None);
        assert_eq!(z(&[]), None);
    }

    /// By hand: what this PC's zones say and how long a read takes.
    #[test]
    #[ignore]
    fn this_pcs_zones() {
        for _ in 0..3 {
            let t = std::time::Instant::now();
            println!("{:?} in {:?}", zones(), t.elapsed());
        }
    }

    #[test]
    fn the_helpers_reading_counts_while_fresh() {
        let mut b = vec![0u8; 16];
        put(&mut b, 0, &crate::helper::MAGIC.to_le_bytes());
        put(&mut b, 4, &61i32.to_le_bytes());
        put(&mut b, 8, &1000i64.to_le_bytes());
        assert_eq!((own(&b, 1005), own(&b, 1100), own(&[0; 16], 0)), (Some(61), None, None));
    }

    #[test]
    fn core_temp_gives_the_hottest_core() {
        let mut b = vec![0u8; 4096];
        put(&mut b, 1536, &2u32.to_le_bytes());
        put(&mut b, 1540, &1u32.to_le_bytes());
        put(&mut b, 1544, &51.4f32.to_le_bytes());
        put(&mut b, 1548, &63.6f32.to_le_bytes());
        assert_eq!(core_temp(&b), Some(64));
        // The distance to TjMax instead, in Fahrenheit.
        put(&mut b, 1024, &203u32.to_le_bytes());
        (b[2684], b[2685]) = (1, 1);
        put(&mut b, 1544, &63.0f32.to_le_bytes());
        put(&mut b, 1548, &81.0f32.to_le_bytes());
        assert_eq!(core_temp(&b), Some(60));
        assert_eq!(core_temp(&b[..2000]), None);
        assert_eq!(core_temp(&[0; 4096]), None);
    }

    #[test]
    fn hwinfo_picks_the_processor_reading() {
        let size = 460;
        let mut b = vec![0u8; 44 + 3 * size];
        put(&mut b, 0, &0x5369_5748u32.to_le_bytes());
        put(&mut b, 12, &1000i64.to_le_bytes());
        for (offset, v) in [(32, 44u32), (36, size as u32), (40, 3)] {
            put(&mut b, offset, &v.to_le_bytes());
        }
        for (i, (kind, label, value)) in [(1u32, "CPU", 40.0f64), (5, "CPU Package", 65.0), (1, "CPU (Tctl/Tdie)", 71.5)].into_iter().enumerate() {
            let r = 44 + i * size;
            put(&mut b, r, &kind.to_le_bytes());
            put(&mut b, r + 12, label.as_bytes());
            put(&mut b, r + 284, &value.to_le_bytes());
        }
        assert_eq!(hwinfo(&b, 1010), Some(72));
        assert_eq!(hwinfo(&b, 1100), None); // stopped measuring
        assert_eq!(hwinfo(&b[..100], 1010), None);
        put(&mut b, 0, b"DAED");
        assert_eq!(hwinfo(&b, 1010), None);
    }

    #[test]
    fn afterburner_gives_its_processor_source() {
        let size = 1324;
        let mut b = vec![0u8; 32 + 2 * size];
        for (offset, v) in [(0, 0x4D41_484Du32), (8, 32), (12, 2), (16, size as u32), (20, 1000)] {
            put(&mut b, offset, &v.to_le_bytes());
        }
        for (i, (id, value)) in [(0u32, 90.0f32), (0x80, 55.2)].into_iter().enumerate() {
            let e = 32 + i * size;
            put(&mut b, e + 1300, &value.to_le_bytes());
            put(&mut b, e + 1320, &id.to_le_bytes());
        }
        assert_eq!(afterburner(&b, 1001), Some(55));
        assert_eq!(afterburner(&b, 2000), None);
        assert_eq!(afterburner(&b[..40], 1001), None);
    }
}
