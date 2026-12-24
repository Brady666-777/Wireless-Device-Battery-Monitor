//! How the sensors are read: load, memory, temperatures and the network's bytes.
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTER_PERFDATA, D3DKMT_ADAPTERADDRESS, D3DKMT_ADAPTERINFO, D3DKMT_CLOSEADAPTER, D3DKMT_ENUMADAPTERS2, D3DKMT_QUERYADAPTERINFO, D3DKMT_QUERYSTATISTICS,
    D3DKMT_QUERYSTATISTICS_ADAPTER, D3DKMT_QUERYSTATISTICS_NODE, D3DKMT_QUERYSTATISTICS_QUERY_NODE, D3DKMT_QUERYSTATISTICS_QUERY_SEGMENT, D3DKMT_QUERYSTATISTICS_SEGMENT, D3DKMTCloseAdapter, D3DKMTEnumAdapters2,
    D3DKMTQueryAdapterInfo, D3DKMTQueryStatistics, KMTQAITYPE_ADAPTERADDRESS, KMTQAITYPE_ADAPTERPERFDATA, KMTQUERYADAPTERINFOTYPE,
};
use windows::Win32::Devices::DeviceAndDriverInstallation::{CM_Get_DevNode_PropertyW, CR_SUCCESS, GUID_DEVCLASS_DISPLAY};
use windows::Win32::Devices::Properties::{DEVPKEY_Device_Address, DEVPKEY_Device_BusNumber, DEVPKEY_Device_PowerData, DEVPROP_TYPE_BINARY, DEVPROPTYPE};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::System::Power::{CM_POWER_DATA, PowerDeviceD0};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

use crate::sdi::DevSet;

/// What the user has switched on.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Wanted {
    pub cpu: bool,
    pub mem: bool,
    pub gpu: bool,
    pub cpu_temp: bool,
    pub gpu_temp: bool,
    pub net: bool,
}

impl Wanted {
    pub fn any(self) -> bool {
        self != Self::default()
    }
}

/// One reading; none: it is not wanted, or cannot be had now.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Sample {
    pub cpu: Option<i32>,
    /// Percent, bytes in use and in the machine.
    pub mem: Option<(i32, u64, u64)>,
    /// Percent of the busiest engine, and its memory.
    pub gpu: Option<(i32, u64, u64)>,
    pub cpu_temp: Option<i32>,
    pub gpu_temp: Option<i32>,
    /// How long, bytes down and up.
    pub net: Option<(Duration, (u64, u64))>,
}

/// What is read, and what is remembered between two reads.
#[derive(Default)]
pub struct Reader {
    want: Wanted,
    cpu_prev: Option<(u64, u64)>,
    gpu: Gpu,
    card_temp: GpuTemperature,
    net_prev: Option<(NetworkCounters, Instant)>,
}

impl Reader {
    pub fn choose(&mut self, want: Wanted) {
        self.want = want;
        // The loads are counted between two reads: primed, so the first answer has them.
        if want.cpu && self.cpu_prev.is_none() {
            cpu_load(&mut self.cpu_prev);
        }
        if want.gpu && self.gpu.last.is_none() {
            self.gpu.sample(false);
        }
        if want.net && self.net_prev.is_none() {
            network_speed(&mut self.net_prev);
        }
    }

    pub fn read(&mut self) -> Sample {
        let want = self.want;
        let mut out = Sample::default();
        if want.gpu_temp {
            self.card_temp.refresh_cards();
        } else {
            self.card_temp = GpuTemperature::default();
        }
        let track_gpu = want.gpu_temp && self.card_temp.awake();
        if want.gpu || track_gpu {
            let (load, active) = self.gpu.sample(track_gpu);
            if want.gpu && let Some(percent) = load {
                let (used, total) = gpu_memory().unwrap_or_default();
                out.gpu = Some((percent, used, total));
            }
            if track_gpu {
                out.gpu_temp = self.card_temp.sample(&active);
            }
        } else {
            self.gpu = Gpu::default();
        }
        if want.cpu {
            out.cpu = cpu_load(&mut self.cpu_prev);
        } else {
            self.cpu_prev = None;
        }
        out.mem = want.mem.then(memory_load).flatten();
        out.cpu_temp = want.cpu_temp.then(crate::cputemp::read).flatten();
        if want.net {
            out.net = network_speed(&mut self.net_prev);
        } else {
            self.net_prev = None;
        }
        out
    }
}

// ---- CPU and RAM -------------------------------------------------------------------------------

/// CPU load in percent since the previous read (None on the first one).
fn cpu_load(prev: &mut Option<(u64, u64)>) -> Option<i32> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe {
        if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_err() {
            return None;
        }
    }
    // Kernel time includes idle, so busy = kernel + user - idle.
    let i = filetime(&idle);
    let (k, u) = (filetime(&kernel), filetime(&user));
    let total = k.saturating_add(u);
    let busy = total.saturating_sub(i);
    let Some((prev_busy, prev_total)) = *prev else {
        *prev = Some((busy, total));
        return None;
    };
    *prev = Some((busy, total));
    let (db, dt) = (busy.saturating_sub(prev_busy) as f64, total.saturating_sub(prev_total) as f64);
    (dt > 0.0).then(|| (db / dt * 100.0).round().clamp(0.0, 100.0) as i32)
}

fn filetime(t: &FILETIME) -> u64 {
    ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64
}

/// RAM load in percent (Windows counts it for us), bytes in use and in the machine.
fn memory_load() -> Option<(i32, u64, u64)> {
    let mut ms = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut ms).ok()? };
    Some((ms.dwMemoryLoad.min(100) as i32, ms.ullTotalPhys.saturating_sub(ms.ullAvailPhys), ms.ullTotalPhys))
}

// ---- network ----

type NetworkCounters = BTreeMap<u64, (u64, u64)>;

/// Bytes received and sent by each network card since it started. Only real cards that
/// are up: a VPN or a virtual adapter carries the same bytes once more.
fn network_bytes() -> Option<NetworkCounters> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    unsafe {
        if GetIfTable2(&mut table).0 != 0 || table.is_null() {
            return None;
        }
        let rows = std::slice::from_raw_parts((&raw const (*table).Table).cast::<MIB_IF_ROW2>(), (*table).NumEntries as usize);
        let counters = rows
            .iter()
            // Bit 0: a hardware interface; bit 1: a filter on top of one.
            .filter(|r| r.InterfaceAndOperStatusFlags._bitfield & 0b11 == 1 && r.OperStatus == IfOperStatusUp)
            .map(|r| (r.InterfaceLuid.Value, (r.InOctets, r.OutOctets)))
            .collect();
        FreeMibTable(table.cast());
        Some(counters)
    }
}

fn network_delta(before: &NetworkCounters, after: &NetworkCounters) -> (u64, u64) {
    // A new adapter needs a baseline. A disappearing or reset counter contributes no bytes.
    after.iter().filter_map(|(id, new)| before.get(id).map(|old| (old, new))).fold((0u64, 0u64), |(down, up), (old, new)| {
        (down.saturating_add(new.0.saturating_sub(old.0)), up.saturating_add(new.1.saturating_sub(old.1)))
    })
}

/// Bytes transferred since the previous read (None while taking a fresh baseline).
fn network_speed(prev: &mut Option<(NetworkCounters, Instant)>) -> Option<(Duration, (u64, u64))> {
    let Some(counters) = network_bytes() else {
        *prev = None;
        return None;
    };
    let now = Instant::now();
    let (before, started) = prev.replace((counters, now))?;
    let (after, _) = prev.as_ref()?;
    Some((now.duration_since(started), network_delta(&before, after)))
}

// ---- graphics processors -----------------------------------------------------------------------

/// (adapter, engine, running time in 100 ns) of every engine of every graphics card.
type EngineTimes = Vec<(u64, u32, i64)>;
type PciAddress = (u32, u32, u32);
type CardAddresses = Vec<(u64, PciAddress)>;

/// Every this many reads (30 s) the engines that never ran are asked again: each question can cost
/// a graphics driver half a millisecond.
// shortcut: an engine used for the first time shows up to 30 s late; ask more often if that is missed.
const ASK_ALL_EVERY: u32 = 15;

/// Load as Task Manager counts it: the busiest engine of any adapter. No vendor library: NVIDIA's
/// nvml.dll alone took some 20 MB of memory.
#[derive(Default)]
struct Gpu {
    last: Option<(Instant, EngineTimes)>,
    reads: u32,
}

impl Gpu {
    /// Load since the previous read, and adapters with work in the latest reporting interval.
    fn sample(&mut self, track_activity: bool) -> (Option<i32>, Vec<PciAddress>) {
        let all = self.reads.is_multiple_of(ASK_ALL_EVERY);
        self.reads = self.reads.wrapping_add(1);
        let before = self.last.as_ref().filter(|_| !all).map(|(_, times)| times);
        let now = Instant::now();
        let (times, cards) = engine_times(before);
        let mut active = Vec::new();
        let load = self.last.as_ref().and_then(|(at, before)| {
            busiest(before, &times, now.duration_since(*at), |adapter| {
                if track_activity
                    && let Some((_, pci)) = cards.iter().find(|(id, _)| *id == adapter)
                    && !active.contains(pci)
                {
                    active.push(*pci);
                }
            })
        });
        self.last = Some((now, times));
        (load, active)
    }
}

/// The share of `elapsed` the busiest engine ran, in percent.
fn busiest(before: &EngineTimes, after: &EngineTimes, elapsed: Duration, mut on_activity: impl FnMut(u64)) -> Option<i32> {
    let ticks = elapsed.as_nanos() as f64 / 100.0;
    after
        .iter()
        .filter_map(|&(adapter, engine, time)| {
            let &(.., was) = before.iter().find(|&&(a, e, _)| (a, e) == (adapter, engine))?;
            // Had never run at the last read: its time says nothing about this interval yet.
            let ran = if was == 0 { 0 } else { (time - was).max(0) };
            if ran > 0 {
                on_activity(adapter);
            }
            (ticks > 0.0).then(|| ((ran as f64 / ticks * 100.0).round() as i32).min(100))
        })
        .max()
}

/// Asks the graphics kernel about the opened adapter; `answer` is the structure `kind` fills.
fn query_adapter<T>(adapter: u32, kind: KMTQUERYADAPTERINFOTYPE, answer: &mut T) -> bool {
    let mut ask = D3DKMT_QUERYADAPTERINFO { hAdapter: adapter, Type: kind, pPrivateDriverData: std::ptr::from_mut(answer).cast(), PrivateDriverDataSize: size_of::<T>() as u32 };
    unsafe { D3DKMTQueryAdapterInfo(&mut ask) }.is_ok()
}

fn dedicated_memory(segments: impl IntoIterator<Item = (u64, u32, u64, u64)>) -> Option<(u64, u64)> {
    let mut adapters = BTreeMap::<u64, (u64, u64)>::new();
    for (id, aperture, total, used) in segments {
        if aperture == 0 && total > 0 {
            let item = adapters.entry(id).or_default();
            item.0 = item.0.checked_add(used)?;
            item.1 = item.1.checked_add(total)?;
        }
    }
    adapters.into_values().filter(|&(used, total)| used <= total).max_by_key(|&(_, total)| total)
}

/// Kernel-wide resident local video memory on the discrete adapter with the largest capacity.
fn gpu_memory() -> Option<(u64, u64)> {
    let mut adapters = [D3DKMT_ADAPTERINFO::default(); 16];
    let mut list = D3DKMT_ENUMADAPTERS2 { NumAdapters: adapters.len() as u32, pAdapters: adapters.as_mut_ptr() };
    unsafe { D3DKMTEnumAdapters2(&mut list) }.ok().ok()?;
    let mut segments = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for a in adapters.iter().take((list.NumAdapters as usize).min(adapters.len())) {
        let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: a.hAdapter }) };
        let id = (a.AdapterLuid.HighPart as u64) << 32 | u64::from(a.AdapterLuid.LowPart);
        if !seen.insert(id) {
            continue;
        }
        let mut q = D3DKMT_QUERYSTATISTICS { Type: D3DKMT_QUERYSTATISTICS_ADAPTER, AdapterLuid: a.AdapterLuid, ..Default::default() };
        if unsafe { D3DKMTQueryStatistics(&mut q) }.is_err() {
            continue;
        }
        let count = unsafe { q.QueryResult.AdapterInformation.NbSegments };
        let mut local = Vec::new();
        for segment in 0..count.min(128) {
            let mut q = D3DKMT_QUERYSTATISTICS { Type: D3DKMT_QUERYSTATISTICS_SEGMENT, AdapterLuid: a.AdapterLuid, ..Default::default() };
            q.Anonymous.QuerySegment = D3DKMT_QUERYSTATISTICS_QUERY_SEGMENT { SegmentId: segment };
            if unsafe { D3DKMTQueryStatistics(&mut q) }.is_err() {
                local.clear();
                break;
            }
            let info = unsafe { q.QueryResult.SegmentInformation };
            local.push((id, info.Aperture, info.CommitLimit, info.BytesResident));
        }
        segments.extend(local);
    }
    dedicated_memory(segments)
}

/// The running times now. An engine that had never run in `before` is not asked: it stays at 0.
fn engine_times(before: Option<&EngineTimes>) -> (EngineTimes, CardAddresses) {
    let mut out = Vec::new();
    let mut cards = Vec::new();
    let mut adapters = [D3DKMT_ADAPTERINFO::default(); 16];
    let mut list = D3DKMT_ENUMADAPTERS2 { NumAdapters: adapters.len() as u32, pAdapters: adapters.as_mut_ptr() };
    if unsafe { D3DKMTEnumAdapters2(&mut list) }.is_err() {
        return (out, cards);
    }
    // One card can be listed several times (virtual displays): its engines are asked once.
    for a in adapters.iter().take(list.NumAdapters as usize) {
        let mut address = D3DKMT_ADAPTERADDRESS::default();
        let placed = query_adapter(a.hAdapter, KMTQAITYPE_ADAPTERADDRESS, &mut address);
        // The handle the enumeration opened is closed at once: only the id is needed from here on.
        let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: a.hAdapter }) };
        let id = (a.AdapterLuid.HighPart as u64) << 32 | u64::from(a.AdapterLuid.LowPart);
        if placed {
            let card = (address.BusNumber, address.DeviceNumber, address.FunctionNumber);
            if cards.iter().any(|(_, pci)| *pci == card) {
                continue;
            }
            cards.push((id, card));
        }
        let mut q = D3DKMT_QUERYSTATISTICS { Type: D3DKMT_QUERYSTATISTICS_ADAPTER, AdapterLuid: a.AdapterLuid, ..Default::default() };
        if unsafe { D3DKMTQueryStatistics(&raw mut q) }.is_err() {
            continue;
        }
        let engines = unsafe { q.QueryResult.AdapterInformation.NodeCount };
        for engine in 0..engines.min(64) {
            if before.is_some_and(|b| b.contains(&(id, engine, 0))) {
                out.push((id, engine, 0));
                continue;
            }
            let mut q = D3DKMT_QUERYSTATISTICS { Type: D3DKMT_QUERYSTATISTICS_NODE, AdapterLuid: a.AdapterLuid, ..Default::default() };
            q.Anonymous.QueryNode = D3DKMT_QUERYSTATISTICS_QUERY_NODE { NodeId: engine };
            if unsafe { D3DKMTQueryStatistics(&raw mut q) }.is_ok() {
                out.push((id, engine, unsafe { q.QueryResult.NodeInformation.GlobalInformation.RunningTime }));
            }
        }
    }
    (out, cards)
}

// ---- GPU temperatures --------------------------------------------------------------------------

#[derive(Default)]
struct GpuTemperature {
    cards: Vec<(u32, PciAddress)>,
    until_scan: u32,
}

impl GpuTemperature {
    fn refresh_cards(&mut self) {
        if self.until_scan == 0 {
            self.cards = gpu_cards().unwrap_or_default();
            self.until_scan = ASK_ALL_EVERY;
        }
        self.until_scan -= 1;
    }

    fn awake(&self) -> bool {
        !self.cards.is_empty() && self.cards.iter().all(|&(node, _)| card_awake(node))
    }

    fn sample(&mut self, active: &[PciAddress]) -> Option<i32> {
        kernel_temperature(temperature_targets(&self.cards, active, card_awake)?)
    }
}

/// PCI vendor ids whose cards the graphics kernel reports a temperature for: NVIDIA and AMD.
const TEMPERATURE_VENDORS: [&str; 2] = [r"PCI\VEN_10DE&", r"PCI\VEN_1002&"];

/// Whether a display device belongs to a card whose driver may report a temperature.
fn temperature_card(instance_id: &str) -> bool {
    TEMPERATURE_VENDORS.iter().any(|&vendor| instance_id.get(..vendor.len()).is_some_and(|prefix| prefix.eq_ignore_ascii_case(vendor)))
}

fn gpu_cards() -> Option<Vec<(u32, PciAddress)>> {
    let set = DevSet::present_class(&GUID_DEVCLASS_DISPLAY)?;
    let (nodes, complete) = set.nodes_with_status();
    if !complete {
        return None;
    }
    nodes
        .iter()
        .filter(|n| temperature_card(&n.instance_id))
        .map(|n| {
            let bus = n.u32(&DEVPKEY_Device_BusNumber)?;
            let address = n.u32(&DEVPKEY_Device_Address)?;
            Some((n.data.DevInst, (bus, address >> 16, address & 0xFFFF)))
        })
        .collect()
}

fn card_awake(node: u32) -> bool {
    // Windows keeps this PnP property. Asking for it does not open the graphics device.
    let mut power = CM_POWER_DATA::default();
    let mut size = size_of::<CM_POWER_DATA>() as u32;
    let mut kind = DEVPROPTYPE::default();
    let status = unsafe { CM_Get_DevNode_PropertyW(node, &DEVPKEY_Device_PowerData, &mut kind, Some((&raw mut power).cast()), &mut size, 0) };
    status == CR_SUCCESS && kind == DEVPROP_TYPE_BINARY && size == size_of::<CM_POWER_DATA>() as u32 && power.PD_MostRecentPowerState == PowerDeviceD0
}

fn temperature_targets<'a>(
    cards: &'a [(u32, PciAddress)],
    active: &'a [PciAddress],
    awake: impl Fn(u32) -> bool,
) -> Option<impl Iterator<Item = (u32, PciAddress)> + 'a> {
    let targets = cards.iter().copied().filter(|(_, pci)| active.contains(pci));
    // An SLI handle lookup can attach a second GPU. Skip the poll if any card's state is unknown or asleep.
    if !targets.clone().any(|_| true) || !cards.iter().all(|&(node, _)| awake(node)) {
        return None;
    }
    Some(targets)
}

/// The hottest of the `targets` in whole °C, as the graphics kernel reports it.
fn kernel_temperature(targets: impl Iterator<Item = (u32, PciAddress)>) -> Option<i32> {
    let wanted: Vec<PciAddress> = targets.filter(|&(node, _)| card_awake(node)).map(|(_, pci)| pci).collect();
    let mut adapters = [D3DKMT_ADAPTERINFO::default(); 16];
    let mut list = D3DKMT_ENUMADAPTERS2 { NumAdapters: adapters.len() as u32, pAdapters: adapters.as_mut_ptr() };
    if unsafe { D3DKMTEnumAdapters2(&mut list) }.is_err() {
        return None;
    }
    let mut hottest = None;
    for a in adapters.iter().take(list.NumAdapters as usize) {
        let mut address = D3DKMT_ADAPTERADDRESS::default();
        if query_adapter(a.hAdapter, KMTQAITYPE_ADAPTERADDRESS, &mut address) && wanted.contains(&(address.BusNumber, address.DeviceNumber, address.FunctionNumber)) {
            let mut data = D3DKMT_ADAPTER_PERFDATA::default();
            if query_adapter(a.hAdapter, KMTQAITYPE_ADAPTERPERFDATA, &mut data) {
                hottest = hottest.max(deci_celsius(data.Temperature));
            }
        }
        let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: a.hAdapter }) };
    }
    hottest
}

/// Tenths of a degree as whole °C; 0 means the driver gives none.
fn deci_celsius(value: u32) -> Option<i32> {
    (10..=1500).contains(&value).then(|| (value as i32 + 5) / 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busiest_engine() {
        let second = Duration::from_secs(1); // 10 000 000 ticks
        let before = vec![(1, 0, 1_000), (1, 1, 1), (2, 0, 500)];
        let after = vec![(1, 0, 2_501_000), (1, 1, 7_000_001), (2, 0, 400), (3, 0, 9_000_000)];
        let mut active = Vec::new();
        assert_eq!(busiest(&before, &after, second, |id| active.push(id)), Some(70));
        assert_eq!(active, [1, 1]); // the new adapter waits for a second read
        assert_eq!(busiest(&before, &vec![(1, 1, 90_000_000)], second, |_| {}), Some(100));
        assert_eq!(busiest(&Vec::new(), &after, second, |_| {}), None);
        // Asked again after never having run: not everything since it began counts as this second.
        assert_eq!(busiest(&vec![(1, 1, 0)], &after, second, |_| panic!("no recent work")), Some(0));
    }

    #[test]
    fn nvidia_temperature_requires_recent_work_and_a_powered_device() {
        let nvidia = (1, 0, 0);
        let other = (0, 2, 0);
        let cards = [(42, nvidia)];
        assert!(temperature_targets(&cards, &[], |_| panic!("no active work")).is_none());
        assert!(temperature_targets(&cards, &[other], |_| panic!("only another adapter is active")).is_none());
        assert!(temperature_targets(&cards, &[nvidia], |_| false).is_none());
        let more_cards = [(42, nvidia), (43, (2, 0, 0))];
        assert!(temperature_targets(&more_cards, &[nvidia], |node| node == 42).is_none());
        let work = [other, nvidia];
        assert_eq!(temperature_targets(&cards, &work, |node| node == 42).unwrap().collect::<Vec<_>>(), [(42, nvidia)]);
    }

    #[test]
    fn only_nvidia_and_amd_cards_are_read_for_temperature() {
        assert!(temperature_card(r"PCI\VEN_10DE&DEV_2504&SUBSYS_00000000&REV_A1\4&1A2B3C4D&0&0008"));
        assert!(temperature_card(r"PCI\VEN_1002&DEV_73FF&SUBSYS_651C1EFE&REV_C7\6&150B64E6&0&00000008"));
        // Intel's graphics adapter is not read: no driver reports its temperature through this path yet.
        assert!(!temperature_card(r"PCI\VEN_8086&DEV_4650&SUBSYS_00000000&REV_02\3&11583659&0&00"));
    }

    #[test]
    fn amd_temperature_requires_recent_work_and_a_powered_device() {
        let amd = (3, 0, 0);
        let other = (0, 2, 0);
        let cards = [(84, amd)];
        assert!(temperature_targets(&cards, &[], |_| panic!("no active work")).is_none());
        assert!(temperature_targets(&cards, &[other], |_| panic!("only another adapter is active")).is_none());
        assert!(temperature_targets(&cards, &[amd], |_| false).is_none());
        let work = [other, amd];
        assert_eq!(temperature_targets(&cards, &work, |node| node == 84).unwrap().collect::<Vec<_>>(), [(84, amd)]);
    }

    #[test]
    fn memory_is_read() {
        let (percent, used, total) = memory_load().unwrap();
        assert!((0..=100).contains(&percent) && used > 0 && used <= total);
    }

    #[test]
    fn gpu_memory_uses_the_largest_dedicated_adapter() {
        let segments = [(1, 0, 8_000, 2_000), (1, 1, 20_000, 10_000), (2, 0, 16_000, 6_000)];
        assert_eq!(dedicated_memory(segments), Some((6_000, 16_000)));
        assert_eq!(dedicated_memory([(1, 1, 2_000, 500)]), None);
        assert_eq!(dedicated_memory([(1, 0, 100, 101)]), None);
    }

    #[test]
    fn traffic_counts_only_deltas_from_the_same_adapters() {
        let old = [(1, (100, 500)), (2, (1_000, 2_000)), (3, (30, 50))].into();
        let new = [(1, (140, 450)), (3, (40, 60)), (4, (9_000, 8_000))].into();
        assert_eq!(network_delta(&old, &new), (50, 10));
    }

    #[test]
    fn tenths_of_a_degree_round_and_nothing_is_not_a_temperature() {
        assert_eq!((super::deci_celsius(513), super::deci_celsius(515), super::deci_celsius(0), super::deci_celsius(60000)), (Some(51), Some(52), None, None));
    }
}
