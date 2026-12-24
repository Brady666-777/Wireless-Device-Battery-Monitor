//! The processor temperature read by the add-on itself, for those who allow it.
//!
//! The registers are reached only through a kernel driver. The add-on uses PawnIO (signed,
//! <https://pawnio.eu>) with its signed modules (`pawnio/`), and PawnIO opens only for
//! administrators. So it sets up once (one UAC prompt), in a folder of Program Files that
//! BatteryHub makes for it and only administrators can change (docs/ADDONS.md, "Administrator rights"):
//!  * PawnIO, installed with winget unless it is already there;
//!  * a copy of BatteryHub beside BatteryHub's copy of this add-on;
//!  * a task that runs them as SYSTEM and does one thing: reads the temperature and puts it
//!    into shared memory that everyone may read. The task has no trigger: the widget starts it
//!    while it shows the temperature (users may run it, not change it), and the helper ends a few
//!    seconds after nobody wants it any more.
//! Removing takes all of it away again, PawnIO only if the add-on installed it.
//!
//! An update of the add-on leaves the helper as it is (writing it needs administrator rights).
//! When the helper has to change, `GENERATION` goes up: an older one is then offered for
//! replacement. Until 3.0 the helper was BatteryHub's own, in `OLD_FOLDER`: it goes on working.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::known_folder;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_WRITE, MapViewOfFile, PAGE_READWRITE};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::Threading::{CreateMutexW, GetExitCodeProcess, INFINITE, OpenMutexW, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject};
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_ProgramFiles, FOLDERID_System, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::core::{HSTRING, Owned, PCWSTR, w};

/// BatteryHub runs the add-on's `bh_addon_admin` with these.
const HELPER_ARGS: &str = "--addon-admin components helper";
pub const SETUP_ARGS: &str = "--addon-admin components setup";
pub const REMOVE_ARGS: &str = "--addon-admin components remove";

/// The helper's shared memory: [magic u32][°C i32][Unix seconds i64].
pub const MAP_NAME: PCWSTR = w!("Global\\BatteryHubCpuTemp");
pub const MAGIC: u32 = 0x5443_4842; // "BHCT"
/// Held by the widget while it shows the processor's temperature.
const WANTED: PCWSTR = w!("Global\\BatteryHubCpuTempWanted");
/// Reads (2 s apart) without anybody holding `WANTED` before the helper ends.
const UNWANTED_READS: u32 = 5;

const FOLDER: &str = "BatteryHub add-ons\\components";
const OLD_FOLDER: &str = "BatteryHub CPU temperature";
const EXE: &str = "batteryhub-cputemp.exe";
const TASK: &str = "BatteryHub CPU temperature";
/// Left in the folder when the add-on was the one to install PawnIO.
const OUR_DRIVER: &str = "pawnio-installed-by-batteryhub";
/// Left in the folder by a setup of this generation of the helper (1 started with Windows and
/// could not be started by the widget; 2 neither, once the run begun by its setup had ended).
const GENERATION: &str = "helper-4";
const OLD_GENERATION: &str = "helper-3";
/// Who may do what with the task: signed-in users may read and run it, only SYSTEM and
/// administrators may change it.
const TASK_ACCESS: &str = "D:(A;;FA;;;SY)(A;;FA;;;BA)(A;;FRFX;;;IU)";
/// The file description of BatteryHub (see build.rs) and the one its helper copy gets, which is
/// what Task Manager calls the process. Not longer than the first.
const APP_NAME: &str = "BatteryHub - battery levels of wireless devices";
const HELPER_NAME: &str = "CPU temp (BatteryHub helper)";
const PAWNIO_ID: &str = "namazso.PawnIO";
const NO_WINDOW: u32 = 0x0800_0000;

const AMD_MODULE: &[u8] = include_bytes!("../pawnio/AMDFamily17.bin");
const INTEL_MODULE: &[u8] = include_bytes!("../pawnio/IntelMSR.bin");

fn old_folder() -> PathBuf {
    known_folder(&FOLDERID_ProgramFiles).join(OLD_FOLDER)
}

/// Where BatteryHub keeps what the add-on has for administrators.
fn folder() -> PathBuf {
    known_folder(&FOLDERID_ProgramFiles).join(FOLDER)
}

/// The PawnIO modules read x86 registers (MSRs); on ARM there is only what Windows says (cputemp.rs).
pub const SUPPORTED: bool = cfg!(any(target_arch = "x86", target_arch = "x86_64"));

pub fn installed() -> bool {
    SUPPORTED && (folder().join(EXE).exists() || old_folder().join(EXE).exists())
}

/// Installed, and a helper the widget can work with.
pub fn ready() -> bool {
    installed() && (folder().join(GENERATION).exists() || old_folder().join(OLD_GENERATION).exists())
}

/// `program` with its file description replaced by the helper's, in place (version resources are
/// NUL-terminated UTF-16, so the rest is filled with NULs).
fn renamed(mut program: Vec<u8>) -> Vec<u8> {
    let wide = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
    let old = wide(APP_NAME);
    let mut new = wide(HELPER_NAME);
    new.resize(old.len(), 0);
    if let Some(at) = program.windows(old.len()).position(|w| w == old) {
        // The resource, not this constant: UTF-16 text is only there.
        program[at..at + old.len()].copy_from_slice(&new);
    }
    program
}

/// Runs BatteryHub with `argument` with administrator rights (the UAC prompt) and waits. None when
/// the user declined or it could not start.
pub fn run_elevated(argument: &str) -> Option<u32> {
    let exe = std::env::current_exe().ok()?;
    // Its own file is named: the administrator who agrees may be another user, with other add-ons.
    let argument = format!("{argument} \"{}\"", crate::shared::home().join("addon.dll").display());
    let (file, argument) = (HSTRING::from(exe.as_os_str()), HSTRING::from(argument));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(argument.as_ptr()),
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut info).ok()?;
        let process: Owned<HANDLE> = Owned::new(info.hProcess);
        WaitForSingleObject(*process, INFINITE);
        let mut code = 1;
        GetExitCodeProcess(*process, &mut code).ok()?;
        Some(code)
    }
}

fn run(program: &Path, args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    Command::new(program).args(args).creation_flags(NO_WINDOW).status().is_ok_and(|s| s.success())
}

fn driver_service(verb: &str) {
    run(&known_folder(&FOLDERID_System).join("sc.exe"), &[verb, "PawnIO"]);
}

fn schtasks(args: &[&str]) -> bool {
    run(&known_folder(&FOLDERID_System).join("schtasks.exe"), args)
}

/// With `show`, winget gets a console window of its own, so the user sees the driver being
/// downloaded and installed.
fn winget(verb: &str, extra: &[&str], show: bool) -> bool {
    let exe = known_folder(&FOLDERID_LocalAppData).join(r"Microsoft\WindowsApps\winget.exe");
    let mut args = vec![verb, "--id", PAWNIO_ID, "--exact", "--source", "winget", "--silent", "--disable-interactivity", "--accept-source-agreements"];
    args.extend(extra);
    if show { Command::new(&exe).args(&args).status().is_ok_and(|s| s.success()) } else { run(&exe, &args) }
}

/// A security descriptor in the task's XML did not let users in (access denied after setup), so it
/// is set on the registered task through Task Scheduler's COM object.
fn allow_script() -> String {
    format!("$ErrorActionPreference='Stop';$s=New-Object -ComObject Schedule.Service;$s.Connect();$s.GetFolder('\\').GetTask('{TASK}').SetSecurityDescriptor('{TASK_ACCESS}',0)")
}

fn allow_users_to_start() -> bool {
    let powershell = known_folder(&FOLDERID_System).join(r"WindowsPowerShell\v1.0\powershell.exe");
    run(&powershell, &["-NoProfile", "-NonInteractive", "-Command", &allow_script()])
}

/// The widget's side, called with every read of the sensors: says whether the temperature is shown
/// and, if the helper is allowed but has no fresh reading, starts its task (every 15 s at most).
pub fn want(on: bool, reading: bool) {
    static HELD: Mutex<(Option<usize>, Option<Instant>)> = Mutex::new((None, None));
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if !on {
        if let Some(handle) = held.0.take() {
            let _ = unsafe { CloseHandle(HANDLE(handle as *mut c_void)) };
        }
        held.1 = None;
        return;
    }
    if held.0.is_none() {
        held.0 = unsafe { CreateMutexW(None, false, WANTED) }.ok().map(|h| h.0 as usize);
    }
    if !reading && ready() && held.1.is_none_or(|at| at.elapsed() >= Duration::from_secs(15)) {
        held.1 = Some(Instant::now());
        use std::os::windows::process::CommandExt;
        let schtasks = known_folder(&FOLDERID_System).join("schtasks.exe");
        let _ = Command::new(schtasks).args(["/Run", "/TN", TASK]).creation_flags(NO_WINDOW).spawn();
    }
}

fn wanted() -> bool {
    unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, WANTED) }.map(|h| drop(unsafe { Owned::new(h) })).is_ok()
}

/// The task as Task Scheduler's XML: run on demand, as SYSTEM, with none of the default limits
/// (three days, not on battery).
fn task_xml(exe: &str) -> String {
    let exe = exe.replace('&', "&amp;").replace('<', "&lt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Principals><Principal id="Author"><UserId>S-1-5-18</UserId><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <RestartOnFailure><Interval>PT1M</Interval><Count>3</Count></RestartOnFailure>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>{HELPER_ARGS}</Arguments></Exec></Actions>
</Task>
"#
    )
}

/// With administrator rights, in the folder BatteryHub made. The exit code: 0 done, 2 no driver,
/// 3 no copy or task.
pub fn setup(dir: &Path) -> i32 {
    // Set up before 3.0: what it installed stays this add-on's to take away.
    let mut ours = old_folder().join(OUR_DRIVER).exists();
    if Driver::open().is_none() {
        driver_service("start");
    }
    if Driver::open().is_none() {
        let done = winget("install", &["--accept-package-agreements"], true);
        if Driver::open().is_none() && !done {
            return 2;
        }
        ours = true;
    }
    if ours && std::fs::write(dir.join(OUR_DRIVER), b"").is_err() {
        return 3;
    }
    // A copy from an earlier setup may be running.
    schtasks(&["/End", "/TN", TASK]);
    let Ok(me) = std::env::current_exe().and_then(std::fs::read) else { return 3 };
    let me = renamed(me);
    let exe = dir.join(EXE);
    let copied = (0..20).any(|_| {
        std::fs::write(&exe, &me).is_ok() || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            false
        }
    });
    let xml = dir.join("task.xml");
    let text: Vec<u8> = std::iter::once(0xFEFF).chain(task_xml(&exe.to_string_lossy()).encode_utf16()).flat_map(u16::to_le_bytes).collect();
    if !copied || std::fs::write(&xml, text).is_err() {
        return 3;
    }
    let created = schtasks(&["/Create", "/TN", TASK, "/XML", &xml.to_string_lossy(), "/F"]);
    let _ = std::fs::remove_file(&xml);
    if created {
        let _ = std::fs::remove_dir_all(old_folder());
    }
    if created && allow_users_to_start() && std::fs::write(dir.join(GENERATION), b"").is_ok() && schtasks(&["/Run", "/TN", TASK]) { 0 } else { 3 }
}

/// With administrator rights: the task, PawnIO if it was ours, and what the helper was run from.
/// BatteryHub takes the folder itself away after this.
pub fn remove(dir: &Path) -> i32 {
    schtasks(&["/End", "/TN", TASK]);
    schtasks(&["/Delete", "/TN", TASK, "/F"]);
    let ours = [dir, &old_folder()].iter().any(|d| d.join(OUR_DRIVER).exists());
    let driver_gone = !ours || winget("uninstall", &[], false);
    // The helper that was just ended may hold its file for a moment.
    let (exe, old) = (dir.join(EXE), old_folder());
    let gone = (0..20).any(|_| {
        ((!exe.exists() || std::fs::remove_file(&exe).is_ok()) && (!old.exists() || std::fs::remove_dir_all(&old).is_ok())) || {
            std::thread::sleep(std::time::Duration::from_millis(250));
            false
        }
    });
    if driver_gone && gone { 0 } else { 2 }
}

/// PawnIO with one module loaded.
struct Driver(Owned<HANDLE>);

const DEVICE_TYPE: u32 = 41394 << 16;
const LOAD_BINARY: u32 = DEVICE_TYPE | (0x821 << 2);
const EXECUTE: u32 = DEVICE_TYPE | (0x841 << 2);

impl Driver {
    /// None without the driver or without administrator rights.
    fn open() -> Option<Driver> {
        unsafe {
            let handle = CreateFileW(w!("\\\\?\\GLOBALROOT\\Device\\PawnIO"), (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None).ok()?;
            Some(Driver(Owned::new(handle)))
        }
    }

    fn load(module: &[u8]) -> Option<Driver> {
        let driver = Driver::open()?;
        unsafe { DeviceIoControl(*driver.0, LOAD_BINARY, Some(module.as_ptr().cast()), module.len() as u32, None, 0, None, None).ok()? };
        Some(driver)
    }

    /// Calls a module function that takes one number and gives one.
    fn call(&self, function: &str, argument: u64) -> Option<u64> {
        let mut input = [0u8; 40];
        input.get_mut(..function.len())?.copy_from_slice(function.as_bytes());
        input[32..].copy_from_slice(&argument.to_le_bytes());
        let (mut out, mut read) = (0u64, 0u32);
        unsafe {
            DeviceIoControl(*self.0, EXECUTE, Some(input.as_ptr().cast()), input.len() as u32, Some((&raw mut out).cast::<c_void>()), 8, Some(&mut read), None).ok()?;
        }
        (read == 8).then_some(out)
    }
}

/// AMD Zen: `THM_TCON_CUR_TMP` (as Linux's k10temp and LibreHardwareMonitor read it).
fn zen_celsius(register: u32, name: &str) -> f64 {
    let mut t = f64::from(register >> 21) * 0.125;
    if register & 0x8_0000 != 0 || register & 0x3_0000 == 0x3_0000 {
        t -= 49.0;
    }
    // The first Zen X models report a control value above the real temperature.
    let offset = [("1600X", 20.0), ("1700X", 20.0), ("1800X", 20.0), ("2700X", 10.0), ("Threadripper 19", 27.0), ("Threadripper 29", 27.0)];
    t - offset.iter().find(|o| name.contains(o.0)).map_or(0.0, |o| o.1)
}

/// Intel: TjMax (`MSR_TEMPERATURE_TARGET`) less the package's distance to it.
fn intel_celsius(target: u64, status: u64) -> Option<f64> {
    let tj_max = (target >> 16) & 0xFF;
    (tj_max > 0).then(|| tj_max as f64 - ((status >> 16) & 0x7F) as f64)
}

enum Sensor {
    Zen(Driver, Owned<HANDLE>, String),
    Intel(Driver),
}

impl Sensor {
    /// Each module refuses a processor that is not its own.
    fn open() -> Option<Sensor> {
        if let Some(driver) = Driver::load(AMD_MODULE) {
            // The lock other hardware monitors take around these registers.
            let lock = unsafe { Owned::new(CreateMutexW(Some(&everyone("D:(A;;GA;;;WD)")?), false, w!("Global\\Access_PCI")).ok()?) };
            let mut name = [0u16; 128];
            let mut size = size_of_val(&name) as u32;
            let _ = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"), w!("ProcessorNameString"), RRF_RT_REG_SZ, None, Some(name.as_mut_ptr().cast()), Some(&mut size)) };
            let name = crate::from_wide(&name);
            return Some(Sensor::Zen(driver, lock, name));
        }
        Driver::load(INTEL_MODULE).map(Sensor::Intel)
    }

    fn read(&self) -> Option<f64> {
        match self {
            Sensor::Zen(driver, lock, name) => unsafe {
                if !matches!(WaitForSingleObject(**lock, 100), WAIT_OBJECT_0 | WAIT_ABANDONED) {
                    return None;
                }
                let register = driver.call("ioctl_read_smn", 0x0005_9800);
                let _ = ReleaseMutex(**lock);
                Some(zen_celsius(register? as u32, name))
            },
            Sensor::Intel(driver) => intel_celsius(driver.call("ioctl_read_msr", 0x1A2)?, driver.call("ioctl_read_msr", 0x1B1)?),
        }
    }
}

/// Security attributes from SDDL. The descriptor is never freed: made once in the helper.
fn everyone(sddl: &str) -> Option<SECURITY_ATTRIBUTES> {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(sddl), 1, &mut descriptor, None).ok()? };
    Some(SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: descriptor.0, bInheritHandle: false.into() })
}

/// Run by the task: a reading every 2 s while somebody wants it.
pub fn serve(dir: &Path) -> i32 {
    // SYSTEM writes, everyone reads.
    let Some(access) = everyone("D:(A;;GA;;;SY)(A;;GR;;;WD)") else { return 1 };
    let view = unsafe {
        let Ok(map) = CreateFileMappingW(INVALID_HANDLE_VALUE, Some(&access), PAGE_READWRITE, 0, 16, MAP_NAME) else { return 1 };
        let view = MapViewOfFile(map, FILE_MAP_WRITE, 0, 0, 16);
        if view.Value.is_null() {
            let _ = CloseHandle(map);
            return 1;
        }
        view.Value.cast::<u8>()
    };
    // The driver runs only while the temperature is shown (see below).
    if Driver::open().is_none() {
        driver_service("start");
    }
    let mut sensor = None;
    let mut unwanted = 0;
    loop {
        unwanted = if wanted() { 0 } else { unwanted + 1 };
        if unwanted >= UNWANTED_READS {
            drop(sensor);
            // Only a driver that this add-on installed: other programs use PawnIO too.
            if dir.join(OUR_DRIVER).exists() {
                driver_service("stop");
            }
            return 0;
        }
        if sensor.is_none() {
            sensor = Sensor::open();
        }
        // A reading that fails leaves the old time, which the widget soon takes for stale.
        if let Some(celsius) = sensor.as_ref().and_then(Sensor::read) {
            let mut block = [0u8; 16];
            block[..4].copy_from_slice(&MAGIC.to_le_bytes());
            block[4..8].copy_from_slice(&(celsius.round() as i32).to_le_bytes());
            block[8..].copy_from_slice(&(crate::now_secs() as i64).to_le_bytes());
            unsafe { std::ptr::copy_nonoverlapping(block.as_ptr(), view, block.len()) };
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processor_registers_become_degrees() {
        // 100.0 from the register, 49 less when it says so.
        assert_eq!(zen_celsius(800 << 21, "AMD Ryzen 5 7500F"), 100.0);
        assert_eq!(zen_celsius((800 << 21) | 0x8_0000, "AMD Ryzen 5 7500F"), 51.0);
        assert_eq!(zen_celsius((800 << 21) | 0x3_0000, ""), 51.0);
        assert_eq!(zen_celsius(800 << 21, "AMD Ryzen 7 2700X Eight-Core"), 90.0);
        assert_eq!(intel_celsius(100 << 16, 45 << 16), Some(55.0));
        assert_eq!(intel_celsius(0, 45 << 16), None);
    }

    #[test]
    fn the_copy_is_named_after_what_it_does() {
        let wide = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        let program = [b"MZ".to_vec(), wide(APP_NAME), b"end".to_vec()].concat();
        let copy = renamed(program.clone());
        assert_eq!(copy.len(), program.len());
        assert!(copy[2..].starts_with(&wide(HELPER_NAME)) && copy.ends_with(b"end"));
        assert!(include_str!("../../../build.rs").contains(APP_NAME) && HELPER_NAME.len() <= APP_NAME.len());
    }

    #[test]
    fn the_task_runs_the_copy_as_system_without_limits() {
        let xml = task_xml(r"C:\Program Files\A & B\x.exe");
        assert!(!xml.contains("Trigger") && xml.contains("S-1-5-18") && xml.contains("PT0S") && xml.contains("A &amp; B") && xml.contains(HELPER_ARGS));
        let script = allow_script();
        assert!(script.contains(r"GetFolder('\')") && script.contains(TASK) && script.contains("(A;;FRFX;;;IU)"));
    }
}
