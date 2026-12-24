//! The official Music add-on: says what Windows' media controls report as playing (in the chosen
//! app, or in whichever Windows picks), draws its widgets and the full screen itself, and passes
//! their buttons on to the player. One thread takes BatteryHub's lines, another talks to the player.
#[path = "../../draw.rs"]
mod draw;
#[path = "../../shared.rs"]
mod shared;
#[path = "../../words.rs"]
mod words;
mod icons;
mod lang;
mod paint;
mod stage;
mod state;
mod volume;
mod widget;
use shared::{Got, Host};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::Media::Audio::{AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible};
use windows::core::{BOOL, Interface, PWSTR, Result};

/// Programs that have a sound session, whatever they are: (name of the program, process, playing).
/// A program that tells Windows nothing about its music is still found this way.
fn sound_programs() -> Result<Vec<(String, u32, bool)>> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let manager: IAudioSessionManager2 = devices.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
        let list = manager.GetSessionEnumerator()?;
        let mut out = Vec::new();
        for i in 0..list.GetCount()? {
            let Ok(session) = list.GetSession(i) else { continue };
            let Ok(control) = session.cast::<IAudioSessionControl2>() else { continue };
            let pid = control.GetProcessId().unwrap_or(0);
            if pid == 0 {
                continue;
            }
            let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { continue };
            let (mut buf, mut len) = ([0u16; 520], 520u32);
            let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
            let _ = CloseHandle(process);
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            let name = path.rsplit('\\').next().unwrap_or("").trim_end_matches(".exe").to_owned();
            if ok && !name.is_empty() {
                out.push((name, pid, session.GetState().is_ok_and(|s| s == AudioSessionStateActive)));
            }
        }
        Ok(out)
    }
}

static FETCHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The song is only music: no text is shown, BatteryHub puts a note in its place.
const INSTRUMENTAL: &str = "instrumental";

/// The synced lyrics (LRC text) of a song from lrclib.net, a free lyrics service. It is sent the
/// title, the artist and the length, and only when the user has turned the lyrics on.
fn lyrics_of(title: &str, artist: &str, len: f64) -> std::result::Result<String, String> {
    use windows::Foundation::Uri;
    use windows::core::HSTRING;
    let e = |what: &'static str| move |err: windows::core::Error| format!("{what}: {err}");
    let esc = |s: &str| Uri::EscapeComponent(&HSTRING::from(s)).map(|h| h.to_string()).map_err(e("escape"));
    let (a, t) = (esc(artist)?, esc(title)?);
    // The exact song first; lrclib answers 404 when the length differs by a few seconds, so then
    // the search finds the nearest one that has timed lyrics.
    let exact = fetch(&format!("https://lrclib.net/api/get?artist_name={a}&track_name={t}&duration={}", len.round() as i64)).and_then(|b| synced(&String::from_utf8_lossy(&b)));
    if exact.is_ok() || exact.as_ref().is_err_and(|why| why == INSTRUMENTAL) {
        return exact;
    }
    let body = fetch(&format!("https://lrclib.net/api/search?artist_name={a}&track_name={t}")).map_err(|why| format!("not found ({why})"))?;
    let list = windows::Data::Json::JsonArray::Parse(&HSTRING::from(String::from_utf8_lossy(&body).as_ref())).map_err(e("search answer"))?;
    let mut best: Option<(f64, String)> = None;
    let mut wordless = false;
    for item in list {
        let Ok(o) = item.GetObject() else { continue };
        let text = o.GetNamedString(&HSTRING::from("syncedLyrics")).map(|v| v.to_string()).unwrap_or_default();
        let far = (o.GetNamedNumber(&HSTRING::from("duration")).unwrap_or(0.0) - len).abs();
        wordless |= far <= 8.0 && o.GetNamedBoolean(&HSTRING::from("instrumental")).unwrap_or(false);
        if !text.is_empty() && far <= 8.0 && best.as_ref().is_none_or(|b| far < b.0) {
            best = Some((far, text));
        }
    }
    best.map(|b| b.1).ok_or_else(|| if wordless { INSTRUMENTAL } else { "no synced lyrics of about this length" }.to_owned())
}

fn synced(body: &str) -> std::result::Result<String, String> {
    use windows::core::HSTRING;
    let song = windows::Data::Json::JsonObject::Parse(&HSTRING::from(body)).map_err(|e| format!("answer: {e}"))?;
    if song.GetNamedBoolean(&HSTRING::from("instrumental")).unwrap_or(false) {
        return Err(INSTRUMENTAL.into());
    }
    let text = song.GetNamedString(&HSTRING::from("syncedLyrics")).map(|v| v.to_string()).unwrap_or_default();
    if text.is_empty() { Err("the song has no synced lyrics".into()) } else { Ok(text) }
}

/// What is at `url`, waiting eight seconds at most: a slow answer is no answer.
fn fetch(url: &str) -> std::result::Result<Vec<u8>, String> {
    use windows::Foundation::Uri;
    use windows::Web::Http::HttpClient;
    use windows::core::HSTRING;
    let e = |what: &'static str| move |err: windows::core::Error| format!("{what}: {err}");
    let client = HttpClient::new().map_err(e("client"))?;
    let _ = client.DefaultRequestHeaders().and_then(|h| h.UserAgent()).and_then(|u| u.TryParseAdd(&HSTRING::from("BatteryHub-Music-Addon")));
    let op = client.GetBufferAsync(&Uri::CreateUri(&HSTRING::from(url)).map_err(e("uri"))?).map_err(e("request"))?;
    for _ in 0..80 {
        if op.Status().map_err(e("status"))?.0 != 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    match op.Status().map_err(e("status"))?.0 {
        1 => (|| {
            let buffer = op.GetResults()?;
            let mut out = vec![0; buffer.Length()?.min(16 << 20) as usize];
            DataReader::FromBuffer(&buffer)?.ReadBytes(&mut out)?;
            Ok(out)
        })()
        .map_err(e("answer")),
        0 => {
            let _ = op.Cancel();
            Err("no answer within 8 seconds".into())
        }
        _ => Err(format!("refused ({})", op.ErrorCode().map(|c| format!("{:#x}", c.0)).unwrap_or_default())),
    }
}

/// The lyrics are looked for by the song's length too. Players name the new song first, and its
/// length a moment later: until then it is that of the song `before`, and nothing was found by it.
fn to_look_up(last: &(String, f64), song: &str, length: f64, before: f64, since: Duration) -> bool {
    let new = last.0 != song || (last.1 - length).abs() > 2.0;
    new && length > 0.0 && (length != before || since > Duration::from_secs(3))
}

/// A larger file of the cover `small` from Apple's iTunes search. It is sent the title and the
/// artist, only when the user has turned it on, and only a picture that looks the same is taken.
fn larger_cover(title: &str, artist: &str, small: &[u32]) -> std::result::Result<Vec<u8>, String> {
    use windows::Foundation::Uri;
    use windows::core::HSTRING;
    let term = Uri::EscapeComponent(&HSTRING::from(format!("{artist} {title}"))).map_err(|e| format!("escape: {e}"))?;
    let body = fetch(&format!("https://itunes.apple.com/search?term={term}&entity=song&limit=8"))?;
    let mut seen: Vec<String> = Vec::new();
    for url in cover_urls(&String::from_utf8_lossy(&body)) {
        if seen.contains(&url) {
            continue;
        }
        let same = fetch(&url).ok().and_then(|b| paint::cover_of(&b).ok()).is_some_and(|c| paint::same_picture(small, &c));
        if same {
            return fetch(&url.replace("100x100bb", "1000x1000bb"));
        }
        seen.push(url);
    }
    Err("no picture that looks the same".into())
}

/// The addresses of the covers (100 px) in an answer of the search; only Apple's own.
fn cover_urls(body: &str) -> Vec<String> {
    use windows::core::HSTRING;
    let Ok(list) = windows::Data::Json::JsonObject::Parse(&HSTRING::from(body)).and_then(|o| o.GetNamedArray(&HSTRING::from("results"))) else { return Vec::new() };
    let of = |v: windows::Data::Json::IJsonValue| v.GetObject().and_then(|o| o.GetNamedString(&HSTRING::from("artworkUrl100"))).ok().map(|u| u.to_string());
    list.into_iter().filter_map(of).filter(|u| u.strip_prefix("https://").and_then(|u| u.split('/').next()).is_some_and(|host| host.ends_with(".mzstatic.com")) && u.contains("100x100bb")).collect()
}

fn exe_name(pid: u32) -> Option<String> {
    let path = exe_path(pid)?;
    let name = path.rsplit('\\').next().unwrap_or("").trim_end_matches(".exe").to_owned();
    (!name.is_empty()).then_some(name)
}

fn exe_path(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut buf, mut len) = ([0u16; 520], 520u32);
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(process);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// Every program that is running with a window, and every one with a sound session: (name,
/// process, playing now). Any of them can be chosen; its window says what it plays.
fn programs() -> Vec<(String, u32, bool)> {
    unsafe extern "system" fn each(h: HWND, data: LPARAM) -> BOOL {
        let list = unsafe { &mut *(data.0 as *mut Vec<u32>) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        let mut buf = [0u16; 4];
        if unsafe { IsWindowVisible(h) }.as_bool() && unsafe { GetWindowTextW(h, &mut buf) } > 0 && !list.contains(&pid) {
            list.push(pid);
        }
        BOOL(1)
    }
    let mut pids: Vec<u32> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut pids as *mut _ as isize));
    }
    let sound = sound_programs().unwrap_or_default();
    let mut out: Vec<(String, u32, bool)> = Vec::new();
    for pid in pids {
        if let Some(name) = exe_name(pid) {
            let playing = sound.iter().any(|s| s.1 == pid && s.2);
            out.push((name, pid, playing));
        }
    }
    for s in sound {
        if !out.iter().any(|o| o.1 == s.1) {
            out.push(s);
        }
    }
    out
}

/// The title of the biggest-named visible window of a process (players show the track there).
fn window_title(pid: u32) -> String {
    unsafe extern "system" fn each(h: HWND, data: LPARAM) -> BOOL {
        let (pid, best) = unsafe { &mut *(data.0 as *mut (u32, String)) };
        let mut of = 0u32;
        unsafe { GetWindowThreadProcessId(h, Some(&mut of)) };
        if of == *pid && unsafe { IsWindowVisible(h) }.as_bool() {
            let mut buf = [0u16; 512];
            let n = unsafe { GetWindowTextW(h, &mut buf) }.max(0) as usize;
            let text = String::from_utf16_lossy(&buf[..n]);
            if text.chars().count() > best.chars().count() {
                *best = text;
            }
        }
        BOOL(1)
    }
    let mut state = (pid, String::new());
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut state as *mut _ as isize));
    }
    state.1
}

/// What a program that only plays shows: the title of its window ("Artist - Song - Player" loses
/// the player's name), playing while its sound is.
fn from_window(name: &str, programs: &[(String, u32, bool)]) -> Heard {
    let Some(&(_, pid, playing)) = programs.iter().find(|p| p.0.eq_ignore_ascii_case(name)) else { return Heard::default() };
    let title = window_title(pid);
    let title = title.trim_end_matches(&format!(" - {name}")).trim().to_owned();
    Heard { title, artist: String::new(), playing, position: 0.0, length: 0.0 }
}

#[derive(Default, PartialEq)]
struct Heard {
    title: String,
    artist: String,
    playing: bool,
    position: f64,
    length: f64,
}

/// The session to show and control: the chosen app's (none while it is closed: another app does
/// not take its place), or Windows' current one.
fn session(manager: &Manager, chosen: &str) -> Option<Session> {
    if chosen.is_empty() {
        return manager.GetCurrentSession().ok();
    }
    let all = manager.GetSessions().ok()?;
    let all: Vec<Session> = (0..all.Size().ok()?).filter_map(|i| all.GetAt(i).ok()).collect();
    let is = |s: &&Session, same: &dyn Fn(&str) -> bool| s.SourceAppUserModelId().is_ok_and(|id| same(&id.to_string()));
    // By its id; else by its program's name, which an update or another install of it keeps.
    let exact = all.iter().find(|s| is(s, &|id| id == chosen));
    exact.or_else(|| all.iter().find(|s| is(s, &|id| app_name(id).eq_ignore_ascii_case(&app_name(chosen))))).cloned()
}

/// The player whose volume the widget turns: the one it shows, or the chosen one while Windows does
/// not list it. Never another that happens to play (a video in the browser).
fn whose_volume(chosen: &str, shown: Option<String>) -> Option<String> {
    let exe = chosen.strip_prefix("exe:").map(str::to_owned);
    exe.or(shown).or_else(|| (!chosen.is_empty()).then(|| chosen.to_owned()))
}

/// "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify" and "Spotify.exe" are both "Spotify".
fn app_name(id: &str) -> String {
    let name = id.rsplit_once('!').map_or(id, |p| p.1);
    let name = name.strip_suffix(".exe").unwrap_or(name);
    // "com.hkamori.liner": an id made like an address.
    if let Some(last) = ["com.", "org.", "net.", "io.", "app."].iter().find_map(|p| name.strip_prefix(p)).and_then(|n| n.rsplit('.').next()).filter(|n| !n.is_empty()) {
        return last.to_owned();
    }
    if name.eq_ignore_ascii_case("app") { id.split('_').next().unwrap_or(id).rsplit('.').next().unwrap_or(id).to_owned() } else { name.to_owned() }
}

/// The programs running now, to choose from as "exe:name" (not kept: they come and go).
fn running_programs(running: &[(String, u32, bool)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (name, _, _) in running {
        // The system's own windows are not players.
        if ["explorer", "ApplicationFrameHost", "TextInputHost", "SearchHost", "ShellExperienceHost", "StartMenuExperienceHost", "SystemSettings", "LockApp", "batteryhub-taskbar", "BatteryHub"].iter().any(|n| n.eq_ignore_ascii_case(name)) {
            continue;
        }
        let id = format!("exe:{name}");
        if !out.iter().any(|k| k.0 == id) {
            out.push((id, name.clone()));
        }
    }
    out
}

fn apps(manager: &Manager, known: &mut Vec<(String, String)>) {
    let Ok(all) = manager.GetSessions() else { return };
    for id in (0..all.Size().unwrap_or(0)).filter_map(|i| all.GetAt(i).ok()?.SourceAppUserModelId().ok()).map(|id| id.to_string()) {
        // Apps seen once stay on the list: one that is closed now can still be chosen.
        if !id.is_empty() && !known.iter().any(|k| k.0 == id) {
            known.push((id.clone(), app_name(&id)));
        }
    }
}

fn read(s: &Session) -> Result<(Heard, Option<IRandomAccessStreamReference>)> {
    let props = s.TryGetMediaPropertiesAsync()?.join()?;
    let t = s.GetTimelineProperties()?;
    let secs = |v: windows::Foundation::TimeSpan| v.Duration as f64 / 1e7;
    let playing = s.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing;
    let length = secs(t.EndTime()?);
    // Players (Spotify) say the position only now and then, with the time they said it: what has
    // played since is added, or the lyrics come late.
    let mut position = secs(t.Position()?);
    if playing && let Ok(said) = t.LastUpdatedTime() {
        let now = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
        let now = ((now.dwHighDateTime as i64) << 32 | now.dwLowDateTime as i64) as f64;
        let since = (now - said.UniversalTime as f64) / 1e7;
        if said.UniversalTime > 0 && (0.0..3600.0).contains(&since) {
            position = (position + since).min(length.max(position));
        }
    }
    let now = Heard { title: props.Title()?.to_string(), artist: props.Artist()?.to_string(), playing, position, length };
    Ok((now, props.Thumbnail().ok()))
}

fn bytes_of(source: &IRandomAccessStreamReference) -> Result<Vec<u8>> {
    let stream = source.OpenReadAsync()?.join()?;
    let size = stream.Size()?.min(16 << 20) as u32;
    let reader = DataReader::CreateDataReader(&stream)?;
    let got = reader.LoadAsync(size)?.join()?;
    let mut out = vec![0; got as usize];
    reader.ReadBytes(&mut out)?;
    Ok(out)
}

fn press(s: &Session, command: &str) -> Result<bool> {
    match command.split_once(' ').unwrap_or((command, "")) {
        ("previous", _) => s.TrySkipPreviousAsync()?.join(),
        ("play", _) => s.TryTogglePlayPauseAsync()?.join(),
        ("next", _) => s.TrySkipNextAsync()?.join(),
        ("seek", share) => {
            let share = share.parse::<f64>().unwrap_or(0.0).clamp(0.0, 1.0);
            let end = s.GetTimelineProperties()?.EndTime()?.Duration;
            s.TryChangePlaybackPositionAsync((end as f64 * share) as i64)?.join()
        }
        _ => Ok(false),
    }
}

/// # Safety
/// Called by BatteryHub with a valid folder and callbacks (see shared.rs).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bh_addon_run(folder: *const u16, len: usize, ctx: *mut std::ffi::c_void, poll: shared::Poll, emit: shared::Emit) {
    let folder = unsafe { shared::folder(folder, len) };
    let host = Host { ctx, poll, emit };
    shared::watch_panics("music");
    // Its own settings file; what BatteryHub kept for it before is taken over once.
    shared::init(&folder, &[("MusicApp", "MusicApp"), ("MusicHideIdle", "MusicHideIdle"), ("MusicFps", "MusicFps"), ("MusicButtonAnimation", "MusicButtonAnimation"), ("MusicLyrics", "MusicLyrics"), ("MusicLyricsApart", "MusicLyricsApart"), ("MusicScroll", "MusicScroll"), ("MusicStyle", "MusicStyle"), ("MusicLock", "Lock"), ("Key.music.play", "Key.play"), ("Key.music.next", "Key.next"), ("Key.music.previous", "Key.previous")]);
    shared::log("music", "started");
    // The lock had a name of its own before every add-on had one.
    if shared::setting("Lock").is_empty() && shared::flag("MusicLock", false) {
        shared::set_number("Lock", 1);
    }
    // Files of the versions whose widgets BatteryHub drew.
    for old in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
        let name = old.file_name().to_string_lossy().into_owned();
        if name.starts_with("cover-") || name.starts_with("lyrics-") {
            let _ = std::fs::remove_file(old.path());
        }
    }
    state::offer(&host);
    let (to, commands) = channel();
    std::thread::scope(|s| {
        s.spawn(|| player(&host, &folder, commands));
        loop {
            match host.wait(60_000) {
                Got::End => break,
                Got::Command(c) => state::command(&host, &c, &to),
                // A setting may have changed: shown at once, and the player's thread looks too.
                Got::Nothing => {
                    state::offer(&host);
                    state::redraw(&host);
                    let _ = to.send("settings".to_owned());
                }
            }
        }
        drop(to);
    });
    state::over(&host);
}

/// The thread that asks the player what plays and gives it the commands, until `commands` is closed.
fn player(host: &Host, folder: &std::path::Path, commands: Receiver<String>) {
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    if !com {
        shared::log("music", "COM could not be started: the player cannot be read");
    }
    let mut volume = volume::Volume::default();
    let mut manager: Option<Manager> = None;
    let mut said = Heard::default();
    let mut said_at = Instant::now();
    let mut track_at = Instant::now();
    let mut length_before = 0.0;
    // The cover as the player gave it, its small picture, and the file for the full screen.
    let mut cover: Option<(Arc<Vec<u8>>, Option<Arc<Vec<u32>>>, Arc<Vec<u8>>)> = None;
    // The cover a larger one was looked for, and what was found.
    let mut sharpened: Option<Arc<Vec<u8>>> = None;
    let larger: Arc<std::sync::Mutex<Option<(Arc<Vec<u8>>, Vec<u8>)>>> = Default::default();
    let mut first = true;
    let mut known: Vec<(String, String)> = std::fs::read_to_string(folder.join("choices.txt"))
        .unwrap_or_default()
        .lines()
        // Programs without media controls come and go: those that run now are added to the list.
        .filter(|l| !l.starts_with("exe:"))
        .filter_map(|l| l.split('\t').next().map(|id| (id.to_owned(), app_name(id))))
        .collect();
    let mut offered = String::new();
    let mut faces = icons::Faces::default();
    // First a few seconds after the start: the list only matters in the settings.
    let began = Instant::now();
    let mut listed = Some(began);
    // After a command the player is asked often for a moment, so the widget follows at once.
    let mut pressed: Option<Instant> = None;
    let (mut lyrics, mut lyrics_key, mut new_lyrics) = (None, (String::new(), 0.0), false);
    // The song it is for, the text, and whether those are its words.
    let fetched: std::sync::Arc<std::sync::Mutex<Option<((String, f64), Option<String>, bool)>>> = Default::default();
    loop {
        if manager.is_none() {
            manager = Manager::RequestAsync().and_then(|op| op.join()).ok();
        }
        let chosen = shared::setting("MusicApp");
        if let Some(m) = &manager
            && listed.is_none_or(|t| t.elapsed().as_secs() >= 5)
        {
            listed = Some(Instant::now());
            apps(m, &mut known);
            let running = programs();
            let exe = |id: &str| running.iter().find(|p| volume::same_program(id.strip_prefix("exe:").unwrap_or(id), &p.0)).and_then(|p| exe_path(p.1)).map(Into::into);
            for k in &mut known {
                if let Some(name) = faces.of(folder, &k.0, exe(&k.0)).name {
                    k.1 = name;
                }
            }
            let mut list = known.clone();
            for e in running_programs(&running) {
                if !list.iter().any(|k| k.0 == e.0 || volume::same_program(&k.0, &e.1)) {
                    list.push(e);
                }
            }
            // The chosen one stays on the list while it is closed.
            if let Some(name) = chosen.strip_prefix("exe:") && !list.iter().any(|k| k.0 == chosen) {
                list.push((chosen.clone(), name.to_owned()));
            }
            let list: Vec<_> = list.into_iter().map(|(id, name)| { let icon = faces.of(folder, &id, exe(&id)).icon.unwrap_or_default(); (id, name, icon) }).collect();
            shared::offer(folder, &list, &mut offered);
        }
        let by_exe = chosen.strip_prefix("exe:");
        let current = manager.as_ref().filter(|_| by_exe.is_none()).and_then(|m| session(m, &chosen));
        let (now, thumb) = match by_exe {
            Some(name) => (from_window(name, &programs()), None),
            None => current.as_ref().and_then(|s| read(s).ok()).unwrap_or_default(),
        };
        let track = now.title != said.title || now.artist != said.artist;
        if track {
            track_at = Instant::now();
            length_before = said.length;
        }
        // Lyrics: only with the switch on (asked for when the add-on was added).
        let want = shared::flag("MusicLyrics", false) && !now.title.is_empty();
        let key = format!("{}\n{}", now.title, now.artist);
        if !want && lyrics.is_some() {
            lyrics = None;
            lyrics_key.0.clear();
            new_lyrics = true;
        }
        // One lookup at a time: skipping through songs does not pile them up.
        // Not in the moment everything starts: the first lookup loads Windows' web libraries.
        if want && began.elapsed() > Duration::from_millis(1500) && to_look_up(&lyrics_key, &key, now.length, length_before, track_at.elapsed()) && !FETCHING.swap(true, std::sync::atomic::Ordering::Relaxed) {
            lyrics_key = (key.clone(), now.length);
            lyrics = None;
            new_lyrics = true;
            let (slot, t, a, l) = (fetched.clone(), now.title.clone(), now.artist.clone(), now.length);
            std::thread::spawn(move || {
                let text = lyrics_of(&t, &a, l);
                shared::log("music", &match &text {
                    Ok(lines) => format!("lyrics for \"{t}\" by {a}: {} bytes", lines.len()),
                    Err(why) => format!("lyrics for \"{t}\" by {a} ({l:.0} s): {why}"),
                });
                let found = text.is_ok();
                // A song the service does not know gets a line saying so (one of a few, by title),
                // short enough for the smallest look; a failed connection shows nothing and is
                // tried again with the next song.
                let text = match text {
                    Err(why) if why != INSTRUMENTAL && !["no answer", "client", "request", "answer", "uri", "escape", "search answer", "status"].iter().any(|p| why.starts_with(p)) => {
                        const NONE: [&str; 4] = ["No lyrics found", "No words for this", "Lyrics unknown", "Nobody typed these"];
                        Some(format!("[00:00.00]{}\n", NONE[t.bytes().fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize)) % NONE.len()]))
                    }
                    other => other.ok(),
                };
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(((format!("{t}\n{a}"), l), text, found));
                FETCHING.store(false, std::sync::atomic::Ordering::Relaxed);
            });
        }
        let answer = fetched.lock().unwrap_or_else(|e| e.into_inner()).take().filter(|f| f.0 == lyrics_key);
        if let Some((_, text, found)) = answer {
            // It holds until the next answer, so the lyrics do not come and go between two songs
            // without any.
            state::WORDLESS.store(!found, std::sync::atomic::Ordering::Relaxed);
            lyrics = text.map(|t| state::words(&t));
            new_lyrics = true;
        }
        // The position runs on by itself: only a jump (a seek, a late answer) is news.
        let expected = said.position + if said.playing { said_at.elapsed().as_secs_f64() } else { 0.0 };
        let moved = (now.position - expected).abs() > 0.6;
        let same = now.title == said.title && now.artist == said.artist && now.playing == said.playing && now.length == said.length && !moved;
        let mut new = first || !same || std::mem::take(&mut new_lyrics);
        if track {
            cover = None;
        }
        // Players name the new song first and change the cover a moment later: until then this is
        // the one before's.
        if (cover.is_none() || track_at.elapsed() < Duration::from_secs(10))
            && let Some(bytes) = thumb.as_ref().and_then(|t| bytes_of(t).ok()).filter(|b| !b.is_empty() && cover.as_ref().is_none_or(|c| *c.0 != *b))
        {
            let small = paint::cover_of(&bytes).ok().map(Arc::new);
            let file = Arc::new(bytes);
            cover = Some((file.clone(), small, file));
            new = true;
        }
        // The full screen needs more than the few pixels some players give.
        if stage::is_open()
            && shared::flag("MusicCovers", false)
            && let Some((given, Some(small), _)) = &cover
            && !sharpened.as_ref().is_some_and(|s| Arc::ptr_eq(s, given))
        {
            sharpened = Some(given.clone());
            if paint::width_of(given).is_ok_and(|w| w < 500) {
                let (slot, given, small, t, a) = (larger.clone(), given.clone(), small.clone(), now.title.clone(), now.artist.clone());
                std::thread::spawn(move || match larger_cover(&t, &a, &small) {
                    Ok(bytes) => {
                        shared::log("music", &format!("larger cover for \"{t}\" by {a}: {} bytes", bytes.len()));
                        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((given, bytes));
                    }
                    Err(why) => shared::log("music", &format!("larger cover for \"{t}\" by {a}: {why}")),
                });
            }
        }
        if let Some((of, bytes)) = larger.lock().unwrap_or_else(|e| e.into_inner()).take()
            && let Some(c) = cover.as_mut().filter(|c| Arc::ptr_eq(&c.0, &of))
        {
            c.2 = Arc::new(bytes);
            new = true;
        }
        if new {
            let (cover_file, small) = cover.clone().map_or((None, None), |c| (Some(c.2), c.1));
            let shown = paint::Now { title: now.title.clone(), artist: now.artist.clone(), playing: now.playing, at: now.position, len: now.length, cover: small, cover_file, lyrics: lyrics.clone(), ..Default::default() };
            if !state::heard(host, shown) {
                break;
            }
            said = now;
            said_at = Instant::now();
            first = false;
        }
        let hurry = pressed.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
        match commands.recv_timeout(Duration::from_millis(if hurry { 60 } else { 600 })) {
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
            // Its settings changed: they are read again on the next round, which is now.
            Ok(c) if c == "settings" => {}
            Ok(c) if c == "mute" || c.starts_with("volume ") => {
                let shown = current.as_ref().and_then(|s| s.SourceAppUserModelId().ok()).map(|i| i.to_string());
                if let Some(app) = whose_volume(&chosen, shown) {
                    let level = match c.strip_prefix("volume ") {
                        Some(by) => by.parse::<f32>().ok().and_then(|by| volume.turn(&app, by)),
                        None => volume.mute(&app),
                    };
                    match level {
                        // Shown as bars over the widget for a moment.
                        Some(level) => {
                            paint::volume_to(level.clamp(0.0, 1.0));
                            if !state::redraw(host) {
                                break;
                            }
                        }
                        None => shared::log("music", &format!("no way to the volume of {app}")),
                    }
                }
            }
            Ok(c) => {
                if current.as_ref().is_some_and(|s| press(s, &c).is_err()) {
                    manager = None;
                }
                pressed = Some(Instant::now());
            }
        }
    }
    drop(manager);
    if com {
        unsafe { CoUninitialize() };
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_volume_is_that_of_the_widget_s_player_only() {
        let of = |chosen: &str, shown: Option<&str>| super::whose_volume(chosen, shown.map(str::to_owned));
        assert_eq!(of("com.hkamori.liner", Some("com.hkamori.liner")).as_deref(), Some("com.hkamori.liner"));
        // Paused for long or closed: Windows does not list it, and nothing else takes its place.
        assert_eq!(of("com.hkamori.liner", None).as_deref(), Some("com.hkamori.liner"));
        assert_eq!(of("exe:foobar2000", None).as_deref(), Some("foobar2000"));
        assert_eq!((of("", Some("MSEdge")).as_deref(), of("", None)), (Some("MSEdge"), None));
    }

    #[test]
    fn lyrics_wait_for_the_length_of_the_new_song() {
        let (soon, late) = (std::time::Duration::from_millis(600), std::time::Duration::from_secs(4));
        let last = ("A".to_owned(), 70.0);
        // Still the length of the song before; then its own; two songs of the same length.
        assert!(!super::to_look_up(&last, "B", 70.0, 70.0, soon));
        assert!(super::to_look_up(&last, "B", 236.0, 70.0, soon) && super::to_look_up(&last, "B", 70.0, 70.0, late));
        // Looked for already, unless its length turned out to be another.
        assert!(!super::to_look_up(&last, "A", 71.0, 50.0, late) && super::to_look_up(&last, "A", 236.0, 50.0, late));
        assert!(!super::to_look_up(&last, "B", 0.0, 70.0, late));
    }

    #[test]
    fn only_covers_of_apple_s_own_are_fetched() {
        let of = |u: &str| super::cover_urls(&format!(r#"{{"results":[{{"artworkUrl100":"{u}"}},{{}}]}}"#)).len();
        assert_eq!(of("https://is1-ssl.mzstatic.com/a/100x100bb.jpg"), 1);
        assert_eq!((of("http://is1-ssl.mzstatic.com/a/100x100bb.jpg"), of("https://evil.com/.mzstatic.com/100x100bb.jpg"), of("https://is1-ssl.mzstatic.com/a.jpg")), (0, 0, 0));
        assert!(super::cover_urls("error").is_empty());
    }

    #[test]
    #[ignore = "needs the network"]
    fn a_larger_cover_is_found_for_a_small_one() {
        let body = super::fetch("https://itunes.apple.com/search?term=Daft%20Punk%20One%20More%20Time&entity=song&limit=1").unwrap();
        let url = super::cover_urls(&String::from_utf8_lossy(&body)).remove(0);
        let small = super::paint::cover_of(&super::fetch(&url.replace("100x100bb", "150x150bb")).unwrap()).unwrap();
        let large = super::larger_cover("One More Time", "Daft Punk", &small).unwrap();
        assert!(super::paint::width_of(&large).unwrap() >= 600);
        assert!(super::larger_cover("One More Time", "Daft Punk", &vec![0xFF00_FF00; small.len()]).is_err());
    }

    /// The size of the cover each player gives now. Only reads.
    #[test]
    #[ignore = "reads a running player"]
    fn the_covers_players_give() {
        let m = super::Manager::RequestAsync().unwrap().join().unwrap();
        let all = m.GetSessions().unwrap();
        for s in (0..all.Size().unwrap()).filter_map(|i| all.GetAt(i).ok()) {
            let bytes = super::read(&s).ok().and_then(|r| super::bytes_of(&r.1?).ok()).unwrap_or_default();
            let t = std::time::Instant::now();
            eprintln!("{}: {} bytes, {:?} px wide, {:?}", s.SourceAppUserModelId().unwrap(), bytes.len(), super::paint::width_of(&bytes), t.elapsed());
        }
    }

    #[test]
    #[ignore = "needs the network"]
    fn lyrics_are_found_when_the_length_is_a_little_off() {
        // lrclib knows this song at 125 s; the player says 127.
        let text = super::lyrics_of("SYNTHETIC", "moshc0re", 127.0).expect("synced lyrics");
        assert!(text.starts_with('['));
    }
}
