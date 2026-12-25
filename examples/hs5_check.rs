//! Standalone HS5 V2 check. No dashboard, background polling, file writes or network.
#![windows_subsystem = "windows"]

use batteryhub::drivers::atk_n9v2::{self as driver, Reply, SHARED_RECEIVER};
use batteryhub::hid::{self, HidColl, HidDev};
use std::fmt::Write;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND};
use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};
use windows::core::{HSTRING, w};

fn app_state() -> &'static str {
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, w!("Local\\BatteryHub.Taskbar")) } {
        Ok(handle) => {
            let _ = unsafe { CloseHandle(handle) };
            "running (close it and repeat)"
        }
        Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => "not detected",
        Err(_) => "unknown",
    }
}

fn read_battery(c: &HidColl, out: &mut String) {
    let Some(dev) = HidDev::open(c) else {
        out.push_str("Open failed. No request sent.\n");
        return;
    };
    dev.flush();
    if !dev.write(driver::READ_BATTERY) {
        out.push_str("Open OK. Battery request failed or timed out.\n");
        return;
    }
    out.push_str("Open OK. TX 55 65 01 OK\n");
    let start = Instant::now();
    let timeout = Duration::from_millis(driver::REPLY_MS);
    let mut count = 0;
    while start.elapsed() < timeout {
        let remaining = timeout.saturating_sub(start.elapsed()).as_millis().max(1) as u32;
        let Some(frame) = dev.read_raw(remaining) else { break };
        let payload = frame.strip_prefix(&[0]).unwrap_or(&frame);
        let reply = driver::parse_hs5(payload);
        count += 1;
        if count <= 3 || reply.is_some() {
            let _ = writeln!(out, "RX {} ms, {} bytes, {:02X?}", start.elapsed().as_millis(), frame.len(), &frame[..frame.len().min(6)]);
        }
        match reply {
            Some(Reply::Off) => return out.push_str("Receiver reports headset off.\n"),
            Some(Reply::Battery(level, ..)) => {
                let _ = writeln!(out, "HS5 format matches ({level}%).");
                return;
            }
            None => {}
        }
    }
    let _ = writeln!(out, "No HS5 reply. Frames {count}, {} ms elapsed.", start.elapsed().as_millis());
}

fn describe(colls: &[HidColl], product: impl Fn(&HidColl) -> String, mut probe: impl FnMut(&HidColl, &mut String)) -> String {
    let mut out = String::new();
    let mut target = None;
    let mut exact = false;
    let mut candidates = 0;
    let has_receiver = colls.iter().any(|c| (c.vid, c.pid) == SHARED_RECEIVER);
    for c in colls {
        let shared = (c.vid, c.pid) == SHARED_RECEIVER;
        if !shared && (has_receiver || c.page() != 0xFF90 || c.usage() != 1) {
            continue;
        }
        let channel = shared && driver::battery_channel(c);
        if channel {
            candidates += 1;
            target = Some(c);
        }
        let _ = write!(out, "{:04X}:{:04X} if{} {:04X}:{:04X} {}/{}/{}", c.vid, c.pid, c.iface, c.page(), c.usage(), c.in_len(), c.out_len(), c.feat_len());
        if shared {
            let name = product(c);
            exact |= channel && driver::hs5_product(&name);
            let clean: String = name.chars().filter(|ch| !ch.is_control()).take(48).collect();
            let _ = write!(out, "  {}", if clean.is_empty() { "<no product name>" } else { &clean });
        }
        out.push('\n');
    }
    match target {
        None => out.push_str("No matching 10D6:B011 FF90:0001 64/64 channel. No request sent.\n"),
        Some(_) if candidates > 1 => out.push_str("Multiple matching channels. Connect only one receiver and repeat.\n"),
        Some(c) => {
            out.push_str(if exact { "App filter: HS5 V2\n" } else { "App filter: Havit (USB name mismatch)\n" });
            // Both profiles use this same battery query. Never probe a different VID/PID or interface.
            probe(c, &mut out);
        }
    }
    out
}

fn main() {
    let state = app_state();
    let paths = hid::interface_paths().iter().filter(|p| p.to_ascii_lowercase().contains("vid_10d6&pid_b011")).count();
    let details = describe(&hid::enum_hid(), hid::product_string, read_battery);
    let report =
        format!("BatteryHub HS5 check v2\nBatteryHub: {state}\n10D6:B011 HID paths: {paths}\n{details}\nCtrl+C copies this window / Ctrl+C копирует отчёт");
    unsafe { MessageBoxW(None, &HSTRING::from(report), w!("Dark Project HS5 V2"), MB_OK | MB_ICONINFORMATION) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receiver() -> HidColl {
        HidColl { vid: 0x10D6, pid: 0xB011, usage_page: 0xFF90, usage_id: 1, input_len: 64, output_len: 64, path: "private-path".into(), ..Default::default() }
    }

    #[test]
    fn hs5_identifies_filter_mismatch_without_disclosing_paths() {
        for (name, expected) in [("DP-HS-1015", "HS5 V2"), ("HS5", "HS5 V2"), ("USB Audio", "Havit"), ("", "Havit")] {
            let mut reads = 0;
            let details = describe(&[receiver()], |_| name.into(), |_, _| reads += 1);
            assert!(details.contains(&format!("App filter: {expected}")));
            assert!(!details.contains("private-path"));
            assert_eq!(reads, 1);
        }
    }

    #[test]
    fn hs5_skips_wrong_or_ambiguous_receivers() {
        let wrong = [HidColl { vid: 123, ..receiver() }, HidColl { usage_page: 0xFF82, ..receiver() }, HidColl { input_len: 63, ..receiver() }];
        for list in [&wrong[..], &[receiver(), receiver()][..], &[]] {
            describe(list, |_| "DP-HS-1015".into(), |_, _| panic!("unexpected probe"));
        }
    }
}
