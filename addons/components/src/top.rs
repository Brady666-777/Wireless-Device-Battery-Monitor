//! The programs using a component most, for its hover card. Read on a thread of its own, and only
//! while such a card is on the screen.
use crate::words::decimal;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::Performance::*;
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

const ROWS: usize = 3;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What {
    Cpu,
    Ram,
    Gpu,
}

/// An icon's pixels: ICON x ICON, premultiplied ARGB.
pub type Icon = Arc<Vec<u32>>;
pub const ICON: i32 = 32;

#[derive(Clone)]
pub struct Row {
    pub name: String,
    pub amount: String,
    pub icon: Option<Icon>,
}

struct State {
    /// What a card asked for, and when last.
    asked: Vec<(What, Instant)>,
    /// The last measurement of each, kept between hovers: a card shows it at once.
    rows: Vec<(What, Vec<Row>)>,
    running: bool,
}

static STATE: Mutex<State> = Mutex::new(State { asked: Vec::new(), rows: Vec::new(), running: false });

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The programs using the most of `what`, as last measured; `None` before the first measurement.
/// Asking keeps the measuring going for a few seconds.
pub fn rows(what: What) -> Option<Vec<Row>> {
    let mut s = state();
    s.asked.retain(|a| a.0 != what);
    s.asked.push((what, Instant::now()));
    if !s.running {
        s.running = true;
        std::thread::spawn(measure);
    }
    s.rows.iter().find(|r| r.0 == what).map(|r| r.1.clone())
}

fn measure() {
    let mut icons: HashMap<String, Option<Icon>> = HashMap::new();
    loop {
        let wanted: Vec<What> = {
            let mut s = state();
            s.asked.retain(|a| a.1.elapsed() < Duration::from_secs(6));
            if s.asked.is_empty() {
                s.running = false;
                return;
            }
            s.asked.iter().rev().map(|a| a.0).collect()
        };
        for what in wanted {
            let found = sample(what, Duration::from_millis(800));
            let paths = if found.is_empty() { HashMap::new() } else { paths() };
            let found: Vec<Row> = found
                .into_iter()
                .map(|(name, amount)| {
                    let icon = paths.get(&name).and_then(|p| icons.entry(p.clone()).or_insert_with(|| icon_of(p)).clone());
                    Row { name, amount, icon }
                })
                .collect();
            let mut s = state();
            // A reading that found nothing (an idle GPU, a counter that hiccuped) keeps the last one.
            if found.is_empty() && s.rows.iter().any(|r| r.0 == what) {
                continue;
            }
            s.rows.retain(|r| r.0 != what);
            s.rows.push((what, found));
            drop(s);
            crate::measured();
        }
    }
}

/// Where each running program's file is, by the name it is listed under.
fn paths() -> HashMap<String, String> {
    use windows::Win32::System::Threading::{PROCESS_NAME_WIN32, QueryFullProcessImageNameW};
    let mut out = HashMap::new();
    for (pid, name) in processes() {
        if out.contains_key(&name) {
            continue;
        }
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { continue };
            let mut buf = [0u16; 1024];
            let mut n = buf.len() as u32;
            if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut n).is_ok() {
                out.insert(name, String::from_utf16_lossy(&buf[..n as usize]));
            }
            let _ = CloseHandle(h);
        }
    }
    out
}

fn icon_of(path: &str) -> Option<Icon> {
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
    use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx};
    unsafe {
        let mut info = SHFILEINFOW::default();
        let got = SHGetFileInfoW(&windows::core::HSTRING::from(path), Default::default(), Some(&mut info), size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | SHGFI_LARGEICON);
        if got == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let dc = CreateCompatibleDC(None);
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: ICON, biHeight: -ICON, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let out = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok().and_then(|bmp| {
            let old = SelectObject(dc, bmp.into());
            let n = (ICON * ICON) as usize;
            std::ptr::write_bytes(bits as *mut u32, 0, n);
            let drawn = DrawIconEx(dc, 0, 0, info.hIcon, ICON, ICON, 0, None, DI_NORMAL).is_ok();
            let _ = GdiFlush();
            let px = std::slice::from_raw_parts(bits as *const u32, n).to_vec();
            SelectObject(dc, old);
            let _ = DeleteObject(bmp.into());
            (drawn && px.iter().any(|p| p >> 24 != 0)).then(|| Arc::new(px))
        });
        let _ = DeleteDC(dc);
        let _ = DestroyIcon(info.hIcon);
        out
    }
}

fn processes() -> HashMap<u32, String> {
    let mut out = HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        while more {
            let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..n]);
            out.insert(e.th32ProcessID, name.strip_suffix(".exe").unwrap_or(&name).to_owned());
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// CPU time used so far (100 ns) and private memory (bytes) of a process we may look at.
fn usage(pid: u32) -> Option<(u64, u64)> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut a, mut b, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let times = GetProcessTimes(h, &mut a, &mut b, &mut kernel, &mut user);
        let mut mem = PROCESS_MEMORY_COUNTERS_EX::default();
        let _ = K32GetProcessMemoryInfo(h, &mut mem as *mut _ as *mut PROCESS_MEMORY_COUNTERS, size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32);
        let _ = CloseHandle(h);
        times.ok()?;
        let t = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
        Some((t(kernel) + t(user), mem.PrivateUsage as u64))
    }
}

/// A Windows performance counter with one value per instance, over `wait`.
pub fn counter(path: windows::core::PCWSTR, wait: Duration) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    unsafe {
        let mut query = PDH_HQUERY::default();
        if PdhOpenQueryW(None, 0, &mut query) != 0 {
            return out;
        }
        let mut c = PDH_HCOUNTER::default();
        if PdhAddEnglishCounterW(query, path, 0, &mut c) == 0 {
            PdhCollectQueryData(query);
            std::thread::sleep(wait);
            PdhCollectQueryData(query);
            let (mut bytes, mut count) = (0u32, 0u32);
            PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut bytes, &mut count, None);
            let mut buf = vec![0u64; bytes as usize / 8 + 1];
            let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if bytes > 0 && PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut bytes, &mut count, Some(items)) == 0 {
                for item in std::slice::from_raw_parts(items, count as usize) {
                    if let Ok(name) = item.szName.to_string() {
                        out.push((name, item.FmtValue.Anonymous.doubleValue));
                    }
                }
            }
        }
        PdhCloseQuery(query);
    }
    out
}

fn pid_of(instance: &str) -> Option<u32> {
    instance.strip_prefix("pid_")?.split('_').next()?.parse().ok()
}

fn sample(what: What, wait: Duration) -> Vec<(String, String)> {
    let mut by_pid: HashMap<u32, f64> = HashMap::new();
    let names;
    match what {
        What::Cpu => {
            let before: HashMap<u32, u64> = processes().keys().filter_map(|&p| Some((p, usage(p)?.0))).collect();
            let t0 = Instant::now();
            std::thread::sleep(wait);
            names = processes();
            let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
            let whole = t0.elapsed().as_secs_f64() * 1e7 * cores;
            for &p in names.keys() {
                if let (Some(a), Some(b)) = (before.get(&p), usage(p)) {
                    by_pid.insert(p, b.0.saturating_sub(*a) as f64 / whole * 100.0);
                }
            }
        }
        What::Ram => {
            std::thread::sleep(wait);
            names = processes();
            by_pid.extend(names.keys().filter_map(|&p| Some((p, usage(p)?.1 as f64))));
        }
        What::Gpu => {
            // Per process the busiest of its engines, as Task Manager counts it.
            let mut engines: HashMap<(u32, String), f64> = HashMap::new();
            for (instance, v) in counter(windows::core::w!(r"\GPU Engine(*)\Utilization Percentage"), wait) {
                if let Some(p) = pid_of(&instance) {
                    let kind = instance.rsplit_once("engtype_").map_or("", |k| k.1).to_owned();
                    *engines.entry((p, kind)).or_default() += v;
                }
            }
            for ((p, _), v) in engines {
                let best = by_pid.entry(p).or_default();
                *best = best.max(v);
            }
            names = processes();
        }
    }
    ranked(what, by_pid.into_iter().filter(|p| p.0 > 4).filter_map(|(p, v)| Some((names.get(&p)?.clone(), v))))
}

/// The biggest few, a program's processes counted together.
fn ranked(what: What, each: impl Iterator<Item = (String, f64)>) -> Vec<(String, String)> {
    let mut sums: HashMap<String, f64> = HashMap::new();
    for (name, v) in each {
        *sums.entry(name).or_default() += v;
    }
    let mut all: Vec<(String, f64)> = sums.into_iter().filter(|x| x.1 > 0.0).collect();
    all.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    all.truncate(ROWS);
    all.into_iter()
        .map(|(name, v)| {
            let amount = match what {
                What::Cpu | What::Gpu => format!("{}%", v.min(100.0).round()),
                What::Ram if v >= (1u64 << 30) as f64 => format!("{} GB", decimal(v / (1u64 << 30) as f64, 1)),
                What::Ram => format!("{} MB", (v / (1u64 << 20) as f64).round()),
            };
            (name, amount)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_programs_processes_count_together() {
        let each = [("chrome", 300.0), ("game", 500.0), ("chrome", 400.0), ("idle", 0.0)].map(|(n, v)| (n.to_owned(), v * (1u64 << 20) as f64));
        assert_eq!(ranked(What::Ram, each.into_iter()), [("chrome".to_owned(), "700 MB".to_owned()), ("game".to_owned(), "500 MB".to_owned())]);
        assert_eq!(pid_of("pid_1234_luid_0x0_phys_0_eng_0_engtype_3D"), Some(1234));
    }

    #[test]
    #[ignore = "reads this PC"]
    fn live() {
        for what in [What::Cpu, What::Ram, What::Gpu] {
            let found = sample(what, Duration::from_millis(1200));
            let paths = paths();
            println!("{what:?}: {:?}", found.iter().map(|r| (r, paths.get(&r.0).and_then(|p| icon_of(p)).is_some())).collect::<Vec<_>>());
        }
    }
}
