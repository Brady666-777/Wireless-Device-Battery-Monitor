//! What an official add-on does with administrator rights (docs/ADDONS.md, "Administrator rights").
//!
//! The add-on starts BatteryHub elevated as `--addon-admin <id> <command> [its file]`. BatteryHub
//! runs the add-on's export `bh_addon_admin` from a copy in a folder of Program Files that only
//! administrators can change, so nobody else's code is ever run with these rights: a file from the
//! user's own folder is copied there only when it is the official one, byte for byte. A program the
//! add-on leaves in that folder (a copy of BatteryHub) runs the copy beside it.
use super::{OFFICIAL, store};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{FreeLibrary, HANDLE};
use windows::Win32::UI::Shell::FOLDERID_ProgramFiles;
use windows::core::{HSTRING, Owned, PCWSTR, w};

const ARG: &str = "--addon-admin";
const FILE: &str = "addon.dll";

type Admin = unsafe extern "C" fn(*const u16, usize, *const u8, usize) -> i32;

/// What the add-on `id` keeps for administrators.
fn folder(id: &str) -> PathBuf {
    crate::install::known_folder(&FOLDERID_ProgramFiles).join("BatteryHub add-ons").join(id)
}

/// The arguments after `--addon-admin`, when this program was started with it.
pub fn asked() -> Option<Vec<String>> {
    let mut args = std::env::args().skip(1);
    (args.next()? == ARG).then(|| args.collect())
}

/// Runs what `asked` found; the exit code is the add-on's (1: not run).
pub fn run(args: &[String]) -> i32 {
    let [id, command, file @ ..] = args else { return 1 };
    let Some(official) = OFFICIAL.iter().find(|o| o.id == id) else { return 1 };
    let (dir, own) = (folder(official.id), std::env::current_exe().unwrap_or_default());
    let copy = dir.join(FILE);
    let beside = own.parent().is_some_and(|p| p == dir);
    // What is there already is what it was set up with: that takes it away again, too.
    if !beside && !(command == "remove" && copy.is_file()) {
        let from = file.first().map_or_else(|| super::program(id), PathBuf::from);
        if let Err(e) = bring(id, &from, &copy) {
            crate::applog::error("add-ons", &format!("{id} {command} with administrator rights: {e}"));
            return 1;
        }
    }
    let code = call(&copy, &dir, command).unwrap_or(1);
    if command == "remove" && !beside {
        let _ = std::fs::remove_dir_all(&dir);
        if let Some(parent) = dir.parent() {
            // Only when it was the last one.
            let _ = std::fs::remove_dir(parent);
        }
        return if dir.exists() { code.max(2) } else { code };
    }
    code
}

/// The official file at `from` as the copy that is run.
fn bring(id: &str, from: &Path, copy: &Path) -> Result<(), String> {
    let bytes = std::fs::read(from).map_err(|e| e.to_string())?;
    super::verify_file(id, &bytes)?;
    let dir = copy.parent().unwrap_or(copy);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // A copy of an earlier setup may be in use: it can be renamed, not written over.
    let _ = std::fs::remove_file(dir.join("old.dll"));
    let _ = std::fs::rename(copy, dir.join("old.dll"));
    std::fs::write(copy, &bytes).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(dir.join("old.dll"));
    Ok(())
}

fn call(file: &Path, dir: &Path, command: &str) -> Option<i32> {
    use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    let dll = unsafe { LoadLibraryExW(&HSTRING::from(file.as_os_str()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
    let code = super::export(dll, windows::core::s!("bh_addon_admin")).map(|f| {
        let f: Admin = unsafe { std::mem::transmute(f) };
        let dir: Vec<u16> = dir.as_os_str().encode_wide().collect();
        unsafe { f(dir.as_ptr(), dir.len(), command.as_ptr(), command.len()) }
    });
    // So that its file can be deleted.
    let _ = unsafe { FreeLibrary(dll) };
    code
}

/// The add-ons that left something with administrator rights (they say so in their own file).
pub fn left() -> Vec<&'static str> {
    OFFICIAL.iter().map(|o| o.id).filter(|id| folder(id).is_dir() || store::flag(id, "Admin", false)).collect()
}

/// Takes away what the add-on `id` left, with the program `exe` (the administrator prompt is the
/// question). True when all of it is gone.
pub fn take_away(exe: &Path, id: &str) -> bool {
    use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
    use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    let (file, args) = (HSTRING::from(exe.as_os_str()), HSTRING::from(format!("{ARG} {id} remove \"{}\"", super::program(id).display())));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        ..Default::default()
    };
    let mut code = 1;
    unsafe {
        if ShellExecuteExW(&mut info).is_err() || info.hProcess.is_invalid() {
            return false;
        }
        let process: Owned<HANDLE> = Owned::new(info.hProcess);
        WaitForSingleObject(*process, INFINITE);
        GetExitCodeProcess(*process, &mut code).is_ok() && code == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_official_add_on_is_ever_run() {
        let run = |a: &[&str]| run(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(run(&["other", "setup"]), 1);
        assert_eq!(run(&["..", "remove"]), 1);
        assert_eq!(run(&[]), 1);
        // A file that is not the official one is not copied anywhere.
        let mine = std::env::temp_dir().join(format!("bh-admin-test-{}.dll", std::process::id()));
        std::fs::write(&mine, b"MZ not it").unwrap();
        let copy = mine.with_extension("copy");
        assert!(bring("no-such-add-on", &mine, &copy).is_err() && !copy.exists());
        let _ = std::fs::remove_file(mine);
    }
}
