//! One BatteryHub at a time: the C++ version holds a mutex of its own, so nothing stopped it from
//! running beside this one, each with its widgets on the taskbar and its reads of the devices.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

fn other_runs() -> bool {
    unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, w!("Local\\WirelessBatteryTray")).map(|h| windows::Win32::Foundation::CloseHandle(h)).is_ok() }
}

/// Asks the C++ version to end, the way its own `--quit` does.
fn quit_other() {
    let exe = unsafe {
        let Ok(window) = FindWindowW(w!("WirelessBatteryWnd"), None) else { return };
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        batteryhub::install::process_image(pid)
    };
    // Only a program that carries its name is started.
    if let Some(exe) = exe.filter(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("BatteryHub.exe"))) {
        let _ = std::process::Command::new(exe).arg("--quit").spawn();
    }
    for _ in 0..50 {
        if !other_runs() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// The two may run side by side only for a measurement or a test.
fn both_allowed() -> bool {
    std::env::var_os("BH_DEBUG").is_some() || std::env::var_os("BH_SECOND_INSTANCE").is_some()
}

/// False: the user keeps the C++ version, and this one is to end.
pub(super) fn settle() -> bool {
    if both_allowed() || !other_runs() {
        return true;
    }
    let text = tr("Another version of BatteryHub (C++) is running. Only one can run at a time.\n\nClose it and use this one?");
    let answer = unsafe { MessageBoxW(None, &windows::core::HSTRING::from(text), w!("BatteryHub"), MB_YESNO | MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST) };
    if answer != IDYES {
        return false;
    }
    quit_other();
    true
}

/// Every second: the C++ version may start later than this one.
pub(super) fn watch(main: HWND) {
    static ASKING: AtomicBool = AtomicBool::new(false);
    if both_allowed() || !other_runs() || ASKING.swap(true, Ordering::Relaxed) {
        return;
    }
    let main = main.0 as isize;
    // On its own thread: the widget keeps running while the question waits for an answer.
    std::thread::spawn(move || {
        if !settle() {
            batteryhub::dashboard::close_all();
            let _ = unsafe { PostMessageW(Some(HWND(main as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        ASKING.store(false, Ordering::Relaxed);
    });
}
