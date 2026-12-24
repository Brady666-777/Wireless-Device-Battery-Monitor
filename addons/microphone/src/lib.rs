//! The official Microphone add-on: says whether the chosen microphone (by default Windows' own
//! choice) is muted, and mutes or unmutes it on `click`.
#[path = "../../draw.rs"]
mod draw;
#[path = "../../shared.rs"]
mod shared;
#[path = "../../words.rs"]
mod words;
mod lang;
use shared::{Got, Host};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Gdi::{DeleteObject, HGDIOBJ};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl};
use windows::Win32::Media::Audio::{AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE_ACTIVE, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eCommunications};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, STGM_READ};
use windows::core::{HSTRING, Result};

fn id_of(d: &IMMDevice) -> Result<String> {
    unsafe {
        let p = d.GetId()?;
        let id = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(id)
    }
}

/// Who is told, and what they were told last. None: the add-on has ended.
static OUT: Mutex<Option<(Host, String)>> = Mutex::new(None);

fn out() -> std::sync::MutexGuard<'static, Option<(Host, String)>> {
    OUT.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the microphone is now (muted, its volume in percent; none: there is no microphone). False
/// when nobody listens any more.
fn tell(now: Option<(bool, i32)>) -> bool {
    // A device of BatteryHub's widget: a click mutes, the wheel changes the volume, and muted is
    // the second state (the other icon, in red).
    let head = r#""device":true,"name":"Microphone","kind":"microphone","icon":"E720","alt_icon":"F781","click":"click","wheel":"volume","label":"Click to mute or unmute""#;
    let line = match now {
        Some((false, v)) => format!(r#"{{{head},"fill":{v},"hover":"Microphone on \u00b7 {v}%"}}"#),
        Some((true, v)) => format!(r#"{{{head},"alt":true,"fill":{v},"hover":"Muted"}}"#),
        // Grey, and nothing to click.
        None => r#"{"device":true,"name":"Microphone","kind":"microphone","icon":"E720","alt_icon":"F781","color":"808080","hover":"No microphone selected"}"#.to_owned(),
    };
    let mut out = out();
    let Some((host, said)) = &mut *out else { return false };
    if line == *said {
        return true;
    }
    *said = line;
    host.say(said)
}

fn percent(scalar: f32) -> i32 {
    (scalar * 100.0).round() as i32
}

fn state(m: &IAudioEndpointVolume) -> Option<(bool, i32)> {
    unsafe { Some((m.GetMute().ok()?.as_bool(), percent(m.GetMasterVolumeLevelScalar().ok()?))) }
}

/// Windows says when the microphone is muted or its volume changes: nothing is asked in between.
#[windows_core::implement(IAudioEndpointVolumeCallback)]
struct Changed;

impl IAudioEndpointVolumeCallback_Impl for Changed_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        if let Some(d) = unsafe { data.as_ref() } {
            tell(Some((d.bMuted.as_bool(), percent(d.fMasterVolume))));
        }
        Ok(())
    }
}

/// The microphone in use and its id.
struct Mic {
    id: String,
    volume: IAudioEndpointVolume,
    changed: IAudioEndpointVolumeCallback,
}

impl Mic {
    fn open(d: IMMDevice, id: String) -> Result<Mic> {
        unsafe {
            let volume: IAudioEndpointVolume = d.Activate(CLSCTX_ALL, None)?;
            let changed: IAudioEndpointVolumeCallback = Changed.into();
            volume.RegisterControlChangeNotify(&changed)?;
            Ok(Mic { id, volume, changed })
        }
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        let _ = unsafe { self.volume.UnregisterControlChangeNotify(&self.changed) };
    }
}

/// The chosen microphone, or Windows' own choice while that one is unplugged (or none is chosen).
fn device(chosen: &str) -> Result<IMMDevice> {
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let there = |d: &IMMDevice| d.GetState().is_ok_and(|s| s == DEVICE_STATE_ACTIVE);
        match all.GetDevice(&HSTRING::from(chosen)).ok().filter(|d| !chosen.is_empty() && there(d)) {
            Some(d) => Ok(d),
            None => all.GetDefaultAudioEndpoint(eCapture, eCommunications),
        }
    }
}

fn name_of(d: &IMMDevice) -> String {
    unsafe { d.OpenPropertyStore(STGM_READ).and_then(|p| p.GetValue(&PKEY_Device_FriendlyName)) }.map(|v| v.to_string()).unwrap_or_default()
}

/// What there is to choose from: the microphones that are plugged in, and the chosen one when it is
/// not, so the settings can call it by its name. One that Windows has forgotten is no choice any more.
fn microphones(chosen: &str) -> Result<Vec<(String, String)>> {
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let list = all.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let mut out = Vec::new();
        for i in 0..list.GetCount()? {
            let d = list.Item(i)?;
            out.push((id_of(&d)?, name_of(&d)));
        }
        if !chosen.is_empty() && !out.iter().any(|m| m.0 == chosen) {
            match all.GetDevice(&HSTRING::from(chosen)).map(|d| name_of(&d)).unwrap_or_default() {
                name if name.is_empty() => shared::keep("MicDevice", ""),
                name => out.push((chosen.to_owned(), format!("{name} ({})", words::tr("unplugged")))),
            }
        }
        Ok(out)
    }
}

/// # Safety
/// Called by BatteryHub with a valid folder and callbacks (see shared.rs).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bh_addon_run(folder: *const u16, len: usize, ctx: *mut std::ffi::c_void, poll: shared::Poll, emit: shared::Emit) {
    let folder = unsafe { shared::folder(folder, len) };
    shared::init(&folder, &[("MicDevice", "MicDevice"), ("MicScroll", "MicScroll"), ("MicWithDevices", "MicWithDevices"), ("Key.microphone.click", "Key.click")]);
    let host = Host { ctx, poll, emit };
    shared::watch_panics("microphone");
    shared::log("microphone", "started");
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    *out() = Some((Host { ctx, poll, emit }, String::new()));
    let mut mic: Option<Mic> = None;
    let mut looked: Option<Instant> = None;
    let mut listed: Option<Instant> = None;
    let mut chosen = String::new();
    let mut offered = String::new();
    loop {
        let want = shared::setting("MicDevice");
        // Looked up again every few seconds: the default may be another one now.
        if want != chosen || looked.is_none_or(|t| t.elapsed().as_secs() >= 3) {
            chosen = want;
            // One that went away no longer answers, so it is looked at, too.
            let now = device(&chosen).and_then(|d| Ok((id_of(&d)?, d)));
            match now {
                Ok((id, d)) if mic.as_ref().is_none_or(|m| m.id != id || state(&m.volume).is_none()) => mic = Mic::open(d, id).ok(),
                Ok(_) => {}
                Err(_) => mic = None,
            }
            if !tell(mic.as_ref().and_then(|m| state(&m.volume))) {
                break;
            }
            looked = Some(Instant::now());
            if listed.is_none_or(|t| t.elapsed().as_secs() >= 20)
                && let Ok(list) = microphones(&chosen)
            {
                listed = Some(Instant::now());
                let list: Vec<_> = list.into_iter().map(|(id, name)| (id, name, String::new())).collect();
                shared::offer(&folder, &list, &mut offered);
            }
        }
        match host.wait(3000) {
            Got::End => break,
            Got::Command(c) if c == "click" => {
                if let Some(Mic { volume: m, .. }) = &mic {
                    unsafe {
                        if let Ok(muted) = m.GetMute() {
                            let _ = m.SetMute(!muted.as_bool(), std::ptr::null());
                        }
                    }
                }
            }
            Got::Command(c) => {
                // A quick turn of the wheel sends many steps: they are added up for a moment and
                // the volume is set, and said, once, so BatteryHub's card is not redrawn for each.
                let step = |c: &str| c.strip_prefix("volume ").and_then(|v| v.parse::<f32>().ok());
                if let Some(mut by) = step(&c) {
                    let until = Instant::now() + Duration::from_millis(60);
                    while Instant::now() < until {
                        match host.wait(15) {
                            Got::Command(next) => match step(&next) {
                                Some(more) => by += more,
                                None => break,
                            },
                            Got::End => break,
                            Got::Nothing => {}
                        }
                    }
                    if let Some(Mic { volume: m, .. }) = &mic {
                        unsafe {
                            if let Ok(now) = m.GetMasterVolumeLevelScalar() {
                                let _ = m.SetMasterVolumeLevelScalar((now + by / 100.0).clamp(0.0, 1.0), std::ptr::null());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    // What Windows may still say reaches nobody: `host` is BatteryHub's, and gone after this.
    *out() = None;
    drop(mic);
    if com {
        unsafe { CoUninitialize() };
    }
}

/// The microphone, or the crossed out one it is while muted, `h` px high beside other icons.
fn icon(muted: bool, h: i32) -> draw::Mask {
    // Icons of this font are as tall as its size.
    let font = draw::make_font(h, 400, "Segoe Fluent Icons", "Segoe MDL2 Assets", 0);
    let m = draw::draw_mask(if muted { "\u{F781}" } else { "\u{E720}" }, font, false, false);
    let _ = unsafe { DeleteObject(HGDIOBJ(font.0)) };
    m
}

/// The add-on's icon (see addons/draw.rs): view 3, and 4 for its second state.
///
/// # Safety
/// `ask` is valid for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bh_addon_draw(ask: *const draw::Ask, ctx: *mut std::ffi::c_void, take: draw::Take) -> i32 {
    let a = unsafe { &*ask };
    if !matches!(a.view, 3 | 4) || !(1..=256).contains(&a.h) {
        return 0;
    }
    let m = icon(a.view == 4, a.h);
    let px: Vec<u32> = m.a.iter().map(|&a| a as u32 * 0x0101_0101).collect();
    draw::hand(ctx, take, &px, (m.w, m.h), 0, 0, &[], false)
}

/// What BatteryHub shows of this add-on in its settings and menus (see src/addons/widget.rs).
///
/// # Safety
/// `buf` has room for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bh_addon_manifest(buf: *mut u8, cap: usize) -> usize {
    const TEXT: &str = r#"{
 "name":"Microphone","description":"Your microphone on the taskbar: a click mutes and unmutes it","icon":"E720",
 "offers":{"settings":true,"shortcuts":true,"scroll":true,"show":true,"position":true,"lock":true,"hover":true,"click":true,"network":false},
 "actions":[{"command":"click","name":"Mute or unmute"}],
 "settings":[
  {"kind":"choose","key":"MicDevice","glyph":"E720","name":"Microphone to mute","auto":"Windows default"},
  {"kind":"toggle","key":"MicWithDevices","glyph":"E962","name":"Show with the devices","default":0},
  {"kind":"wheel","key":"MicScroll","glyph":"E767","name":"Volume: hold the key and scroll over the microphone","default":1}],
 "wheel":{"command":"volume","key":"MicScroll","default":1},
 "widgets":[{"key":"mic","name":"Microphone","glyph":"E720","device":"addon:microphone"}],
 "attach":{"key":"MicWithDevices","default":0}}"#;
    let n = TEXT.len().min(cap);
    unsafe { std::ptr::copy_nonoverlapping(TEXT.as_ptr(), buf, n) };
    n
}

#[cfg(test)]
#[test]
fn the_icon_is_as_tall_as_the_others() {
    for px in [13, 16, 20, 24, 28, 32, 40, 48] {
        let font = draw::make_font(px, 400, "Segoe Fluent Icons", "Segoe MDL2 Assets", 0);
        let of = |t: &str| draw::draw_mask(t, font, false, false);
        let h = of("\u{E962}").h;
        for (muted, glyph) in [(false, "\u{E720}"), (true, "\u{F781}")] {
            let (a, b) = (icon(muted, h), of(glyph));
            assert_eq!((a.w, a.h, a.a), (b.w, b.h, b.a), "{px} {glyph:?}");
        }
    }
}

/// By hand, on a PC with microphones: `MIC=<id of one that is unplugged> cargo test -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore]
fn an_unplugged_microphone_gives_way_to_the_default() {
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    assert!(com.is_ok());
    let chosen = std::env::var("MIC").unwrap_or_default();
    let of = |chosen: &str| device(chosen).and_then(|d| Ok((id_of(&d)?, name_of(&d)))).ok();
    println!("chosen {chosen}: {:?}, default: {:?}, choices: {:?}", of(&chosen), of(""), microphones(&chosen));
    assert_eq!(of(&chosen), of(""));
    assert_eq!(of("no such id"), of(""));
}
