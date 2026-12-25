//! The volume of the player itself: Spotify's own slider (by the command line tool it installs
//! beside itself), or the player's entry in Windows' volume mixer, on every sound device it plays
//! on. The player's window is left alone: turning the slider in it brought the window to the front
//! or made it flash, and does nothing while it is minimized.
use crate::{app_name, exe_path, shared};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::Media::Audio::{DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, eRender};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, FindWindowExW, GetWindowThreadProcessId, IsWindowVisible};
use windows::core::{BOOL, Interface, PWSTR, Result, w};

/// What is remembered between two turns of the wheel.
#[derive(Default)]
pub struct Volume {
    /// Spotify's level as last asked for (said back by Spotify a moment later) and when.
    spotify: Option<(f32, Instant)>,
    to_spotify: Option<Sender<(std::path::PathBuf, f32)>>,
    /// The player that was muted, and how loud it was.
    muted: Option<(String, f32)>,
}

/// How far to turn to mute, or to come back: to `before`, or half way when that is not known.
fn mute_step(now: f32, before: Option<f32>) -> f32 {
    if now > 0.004 { -100.0 } else { before.unwrap_or(0.5) * 100.0 }
}

static SPOTIFY_FAILED: AtomicBool = AtomicBool::new(false);

impl Volume {
    /// Up or down by `by` percent (0: only said). The level after it, 0 to 1.
    pub fn turn(&mut self, app: &str, by: f32) -> Option<f32> {
        self.spotify(app, by).or_else(|| mixer(app, by))
    }

    /// Silent, or as loud again as it was.
    pub fn mute(&mut self, app: &str) -> Option<f32> {
        let now = self.turn(app, 0.0)?;
        let step = mute_step(now, self.muted.as_ref().filter(|m| m.0 == app).map(|m| m.1));
        if step < 0.0 {
            self.muted = Some((app.to_owned(), now));
        }
        self.turn(app, step)
    }

    fn spotify(&mut self, app: &str, by: f32) -> Option<f32> {
        if !app_name(app).eq_ignore_ascii_case("spotify") {
            return None;
        }
        if SPOTIFY_FAILED.swap(false, Ordering::Relaxed) {
            (self.spotify, self.to_spotify) = (None, None);
        }
        let tool = processes(app).into_iter().find_map(|pid| Some(std::path::Path::new(&exe_path(pid)?).with_file_name("spotify_cli.exe"))).filter(|t| t.is_file())?;
        let now = match self.spotify {
            Some((level, at)) if at.elapsed() < Duration::from_secs(3) => level,
            _ => active_level(&run(&tool, &["devices", "--format", "json"])?)?,
        };
        let to = (now + by / 100.0).clamp(0.0, 1.0);
        self.spotify = Some((to, Instant::now()));
        if by != 0.0 {
            // By a thread of its own: the wheel turns faster than the tool starts. Only the newest
            // level counts.
            let send = self.to_spotify.get_or_insert_with(|| {
                let (send, get) = channel::<(std::path::PathBuf, f32)>();
                std::thread::spawn(move || {
                    while let Ok(mut next) = get.recv() {
                        while let Ok(newer) = get.try_recv() {
                            next = newer;
                        }
                        // A little over: Spotify rounds down, and lost a percent at every turn.
                        let level = if next.1 > 0.0 { (next.1 + 0.004).min(1.0) } else { 0.0 };
                        if run(&next.0, &["volume", &format!("{level:.3}")]).is_none() {
                            shared::log("music", "Spotify did not take the volume");
                            SPOTIFY_FAILED.store(true, Ordering::Relaxed);
                            return;
                        }
                    }
                });
                send
            });
            let _ = send.send((tool, to));
        }
        Some(to)
    }
}

/// What `tool` prints, if it ends well within three seconds.
fn run(tool: &std::path::Path, args: &[&str]) -> Option<String> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const NO_WINDOW: u32 = 0x0800_0000;
    let mut child = Command::new(tool).args(args).creation_flags(NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let (send, get) = channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = send.send(out.read_to_string(&mut text).map(|_| text));
    });
    let Ok(Ok(text)) = get.recv_timeout(Duration::from_secs(3)) else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    child.wait().ok()?.success().then_some(text)
}

/// The level (0 to 1) of the device Spotify plays on, from its list of devices.
fn active_level(json: &str) -> Option<f32> {
    use windows::core::HSTRING;
    let all = windows::Data::Json::JsonObject::Parse(&HSTRING::from(json)).ok()?.GetNamedArray(&HSTRING::from("devices")).ok()?;
    let on = all.into_iter().filter_map(|d| d.GetObject().ok()).find(|d| d.GetNamedBoolean(&HSTRING::from("is_active")).unwrap_or(false))?;
    on.GetNamedNumber(&HSTRING::from("volume")).ok().map(|v| (v / 100.0) as f32)
}

/// Whether the program `exe` (no ".exe") is the player Windows calls `id`: "Spotify.exe",
/// "MSEdge", "Chrome._crx_abc" (a web app of Chrome), "com.squirrel.TIDAL.TIDAL". Firefox gives a
/// number made from where it is installed.
pub fn same_program(id: &str, exe: &str) -> bool {
    let (id, exe) = (id.to_lowercase(), exe.to_lowercase());
    let number = id.len() == 16 && id.chars().all(|c| c.is_ascii_hexdigit());
    app_name(&id) == exe || id.split(['.', '!', '_', '-', '\\']).any(|part| part == exe) || number && exe == "firefox"
}

/// `pid` is a program of the player `app`.
fn is_of(app: &str, pid: u32) -> bool {
    if crate::exe_name(pid).is_some_and(|exe| same_program(app, &exe)) {
        return true;
    }
    // A Store app is known by its id, whatever its program is called.
    if !app.contains('!') {
        return false;
    }
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let (mut buf, mut len) = ([0u16; 256], 256u32);
        let ok = GetApplicationUserModelId(process, &mut len, Some(PWSTR(buf.as_mut_ptr()))).0 == 0;
        let _ = CloseHandle(process);
        ok && String::from_utf16_lossy(&buf[..(len as usize).saturating_sub(1)]).eq_ignore_ascii_case(app)
    }
}

/// The visible windows with the process each is of (a Store app's window belongs to Windows: its
/// process is that of the part inside).
fn windows_of(app: &str) -> Vec<(HWND, u32)> {
    unsafe extern "system" fn each(h: HWND, data: LPARAM) -> BOOL {
        if unsafe { IsWindowVisible(h) }.as_bool() {
            unsafe { &mut *(data.0 as *mut Vec<HWND>) }.push(h);
        }
        BOOL(1)
    }
    let mut all: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut _ as isize));
    }
    let mut known: Vec<(u32, bool)> = Vec::new();
    all.into_iter()
        .filter_map(|h| {
            let inside = unsafe { FindWindowExW(Some(h), None, w!("Windows.UI.Core.CoreWindow"), None) }.unwrap_or(h);
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(inside, Some(&mut pid)) };
            let of = known.iter().find(|k| k.0 == pid).map(|k| k.1).unwrap_or_else(|| {
                let of = is_of(app, pid);
                known.push((pid, of));
                of
            });
            of.then_some((h, pid))
        })
        .collect()
}

fn processes(app: &str) -> Vec<u32> {
    windows_of(app).into_iter().map(|w| w.1).collect()
}

/// The player's entries in the volume mixer, on every sound device that is on.
fn mixer(app: &str, by: f32) -> Option<f32> {
    let mut level = None;
    let _ = (|| -> Result<()> {
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let all = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for d in 0..all.GetCount()? {
                let Ok(manager) = all.Item(d).and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)) else { continue };
                let Ok(list) = manager.GetSessionEnumerator() else { continue };
                for i in 0..list.GetCount().unwrap_or(0) {
                    let Ok(session) = list.GetSession(i) else { continue };
                    let pid = session.cast::<IAudioSessionControl2>().and_then(|c| c.GetProcessId()).unwrap_or(0);
                    if pid == 0 || !is_of(app, pid) {
                        continue;
                    }
                    let Ok(volume) = session.cast::<ISimpleAudioVolume>() else { continue };
                    let Ok(now) = volume.GetMasterVolume() else { continue };
                    // All of them to one level, that of the first.
                    let to = level.unwrap_or((now + by / 100.0).clamp(0.0, 1.0));
                    if by == 0.0 || volume.SetMasterVolume(to, std::ptr::null()).is_ok() {
                        level = Some(to);
                    }
                }
            }
        }
        Ok(())
    })();
    level
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_player_is_known_by_the_id_windows_has_for_it() {
        for (id, exe) in [("Spotify.exe", "Spotify"), ("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify", "Spotify"), ("MSEdge", "msedge"), ("Chrome._crx_abcdef", "chrome"), ("com.squirrel.TIDAL.TIDAL", "TIDAL"), ("308046B0AF4A39CB", "firefox"), ("vlc.exe", "vlc"), ("exe:foobar2000".trim_start_matches("exe:"), "foobar2000")] {
            assert!(same_program(id, exe), "{id} {exe}");
        }
        for (id, exe) in [("Spotify.exe", "chrome"), ("MSEdge", "firefox"), ("Chrome", "chromedriver"), ("vlc.exe", "v")] {
            assert!(!same_program(id, exe), "{id} {exe}");
        }
    }

    #[test]
    fn spotify_s_level_is_that_of_the_device_it_plays_on() {
        let json = r#"{"devices":[{"volume":80,"is_active":false},{"volume":17,"is_active":true}]}"#;
        assert_eq!(active_level(json), Some(0.17));
        assert_eq!(active_level(r#"{"devices":[]}"#), None);
        assert_eq!(active_level("error"), None);
    }

    #[test]
    fn mute_goes_back_to_what_it_was() {
        assert_eq!(mute_step(0.3, None), -100.0);
        assert!((mute_step(0.0, Some(0.3)) - 30.0).abs() < 0.001);
        assert_eq!(mute_step(0.0, None), 50.0);
    }

    /// What can be reached of the program named in BH_PLAYER. Only reads.
    #[test]
    #[ignore = "reads a running player"]
    fn a_running_player_s_way() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            let app = std::env::var("BH_PLAYER").expect("BH_PLAYER");
            eprintln!("{app}: windows of {:?}, mixer {:?}", processes(&app), mixer(&app, 0.0));
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            let all = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).unwrap();
            for d in 0..all.GetCount().unwrap() {
                let Ok(manager) = all.Item(d).and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)) else { continue };
                let list = manager.GetSessionEnumerator().unwrap();
                for i in 0..list.GetCount().unwrap() {
                    let s = list.GetSession(i).unwrap();
                    let pid = s.cast::<IAudioSessionControl2>().and_then(|c| c.GetProcessId());
                    eprintln!("  device {d}: pid {pid:?} {:?} state {:?} level {:?} of it: {}", pid.as_ref().ok().and_then(|&p| crate::exe_name(p)), s.GetState().map(|s| s.0), s.cast::<ISimpleAudioVolume>().and_then(|v| v.GetMasterVolume()), pid.as_ref().is_ok_and(|&p| is_of(&app, p)));
                }
            }
        }
    }

    /// With a program named in BH_PLAYER running: up by 5 and back. It is heard.
    #[test]
    #[ignore = "changes the volume of a running player"]
    fn a_running_player_s_volume_goes_up_and_back() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let app = std::env::var("BH_PLAYER").expect("BH_PLAYER");
        let mut v = Volume::default();
        let was = v.turn(&app, 0.0).expect("a level");
        let way = if v.spotify.is_some() { "its own tool" } else { "the mixer" };
        let step = if was > 0.5 { -5.0 } else { 5.0 };
        let t = Instant::now();
        let up = v.turn(&app, step).expect("a new level");
        let took = t.elapsed();
        std::thread::sleep(Duration::from_millis(1500));
        let read = Volume::default().turn(&app, 0.0).expect("the level again");
        v.turn(&app, -step);
        std::thread::sleep(Duration::from_millis(1500));
        let back = Volume::default().turn(&app, 0.0).expect("the first level");
        eprintln!("{app} by {way}: {was:.2} -> {up:.2}, read {read:.2}, back {back:.2}, {took:?}");
        assert!((read - up).abs() < 0.006 && (back - was).abs() < 0.006);
        // Its entry in the volume mixer, if it has one.
        if let Some(was) = mixer(&app, 0.0) {
            let step = if was > 0.5 { -5.0 } else { 5.0 };
            let (other, back) = (mixer(&app, step), mixer(&app, -step));
            eprintln!("{app} in the mixer: {was:.2} -> {other:?} -> {back:?}");
            assert!(other.is_some_and(|o| (o - was - step / 100.0).abs() < 0.006) && back.is_some_and(|b| (b - was).abs() < 0.006));
        }
    }
}
