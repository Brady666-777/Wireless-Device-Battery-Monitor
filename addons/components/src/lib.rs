//! The official Components add-on: reads CPU, GPU, RAM, temperatures and the network's bytes every
//! two seconds, keeps five minutes of them, and draws its icons and hover cards. BatteryHub shows
//! the readings in the widget's own style.
#[path = "../../draw.rs"]
mod draw;
#[path = "../../shared.rs"]
mod shared;
#[path = "../../words.rs"]
mod words;
mod card;
mod cputemp;
mod helper;
mod icon;
mod lang;
mod net;
#[allow(dead_code)]
mod sdi;
mod sysread;
mod top;
use draw::{Ask, Take};
use icon::Icon;
use shared::{Got, Host};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use sysread::{Reader, Sample, Wanted};
use top::What;
use windows::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_YESNO, MESSAGEBOX_STYLE, MessageBoxW};
use words::{n_, tr};

const EVERY: Duration = Duration::from_millis(net::INTERVAL_MS);
const SPEED_TEST: &str = "https://speed.cloudflare.com/";
/// From this temperature (°C) on it is red, when nothing else is chosen.
const HOT: u32 = 80;

fn from_wide(s: &[u16]) -> String {
    let n = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..n])
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn known_folder(id: &windows::core::GUID) -> PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    unsafe {
        let Ok(p) = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) else { return PathBuf::new() };
        let path = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        path.into()
    }
}

// ---- what is shown ------------------------------------------------------------------------------

/// The widgets, as BatteryHub calls them.
const CPU: &str = "cpu";
const MEM: &str = "mem";
const GPU: &str = "gpu";
const CPU_TEMP: &str = "cpu-temp";
const GPU_TEMP: &str = "gpu-temp";
const NET: &str = "net";

fn wanted() -> Wanted {
    let on = |key| shared::flag(key, false);
    Wanted { cpu: on("ShowCpu"), mem: on("ShowMem"), gpu: on("ShowGpu"), cpu_temp: on("ShowCpuTemp"), gpu_temp: on("ShowGpuTemp"), net: on("ShowNet") }
}

/// The last reading, and the five minutes before it.
#[derive(Default)]
struct Seen {
    now: Sample,
    cpu: VecDeque<i32>,
    mem: VecDeque<i32>,
    gpu: VecDeque<i32>,
    cpu_temp: VecDeque<i32>,
    gpu_temp: VecDeque<i32>,
    net: net::History,
    /// When a hover card was drawn last: while one is open, every reading is said.
    looked: Option<Instant>,
}

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
/// The programs using the most were counted again.
static MEASURED: AtomicBool = AtomicBool::new(false);

fn seen() -> MutexGuard<'static, Option<Seen>> {
    SEEN.lock().unwrap_or_else(|e| e.into_inner())
}

fn measured() {
    MEASURED.store(true, Ordering::Relaxed);
}

impl Seen {
    fn take(&mut self, now: Sample, want: Wanted) {
        let log = |log: &mut VecDeque<i32>, v: Option<i32>, on: bool| {
            if !on {
                log.clear();
            }
            log.extend(v);
            while log.len() > net::LOG_LEN {
                log.pop_front();
            }
        };
        log(&mut self.cpu, now.cpu, want.cpu);
        log(&mut self.mem, now.mem.map(|m| m.0), want.mem);
        log(&mut self.gpu, now.gpu.map(|g| g.0), want.gpu);
        log(&mut self.cpu_temp, now.cpu_temp, want.cpu_temp);
        log(&mut self.gpu_temp, now.gpu_temp, want.gpu_temp);
        let at = Instant::now();
        match now.net {
            Some((took, bytes)) => {
                if let Some(s) = at.checked_sub(took).and_then(|from| net::Sample::new(from, at, bytes)) {
                    self.net.record(s);
                }
            }
            None if !want.net => self.net.clear(),
            None => self.net.expire(at),
        }
        self.now = now;
    }
}

/// A temperature as the user reads it.
fn degrees(celsius: f64) -> String {
    if shared::number("TemperatureUnit", 0) == 1 { format!("{} °F", (celsius * 9.0 / 5.0 + 32.0).round() as i64) } else { format!("{} °C", celsius.round() as i64) }
}

/// From how many °C on a temperature is red; none: never.
fn hot_from() -> Option<i32> {
    Some(shared::number("HotTemperature", HOT) as i32).filter(|&c| c > 0)
}

fn hot(celsius: i32) -> bool {
    hot_from().is_some_and(|from| celsius >= from)
}

/// The readings as BatteryHub takes them (docs/ADDONS.md, "Readings").
fn readings(s: &Sample) -> String {
    let mut all = Vec::new();
    let heat = |widget: &str, label: &str, c: i32| {
        format!(r#"{{"widget":"{widget}","text":"{}","label":"{label}","fill":{},"hot":{},"beside":{}}}"#, degrees(c.into()), c.clamp(0, 100), hot(c), true)
    };
    all.extend(s.cpu.map(|p| format!(r#"{{"widget":"{CPU}","percent":{p}}}"#)));
    all.extend(s.cpu_temp.map(|c| heat(CPU_TEMP, "CPU", c)));
    all.extend(s.mem.map(|m| format!(r#"{{"widget":"{MEM}","percent":{}}}"#, m.0)));
    all.extend(s.gpu.map(|g| format!(r#"{{"widget":"{GPU}","percent":{}}}"#, g.0)));
    all.extend(s.gpu_temp.map(|c| heat(GPU_TEMP, "GPU", c)));
    if let Some((took, (down, up))) = s.net.filter(|n| !n.0.is_zero()) {
        let speed = |bytes: u64| net::speed_text((bytes as f64 / took.as_secs_f64()).round() as u64);
        // Room for the widest speed, so the widget never moves with it.
        all.push(format!(r#"{{"widget":"{NET}","text":"↑ {}\n↓ {}","room":["888M/s","88.8M/s","88,8M/s"]}}"#, speed(up), speed(down)));
    }
    format!(r#"{{"readings":[{}]}}"#, all.join(","))
}

/// The rows of its widgets' menu: what is there to do now.
fn menu(want: Wanted) -> String {
    let mut rows = Vec::new();
    let mut row = |command: &str, name: &str, glyph: &str| rows.push(format!(r#"{{"command":"{command}","name":"{name}","glyph":"{glyph}"}}"#));
    if want.net {
        row("speedtest", n_("Internet speed test (browser)..."), "E9D9");
    }
    if helper::installed() {
        row("cpu-remove", n_("Remove the CPU temperature driver..."), "E74D");
    } else if want.cpu_temp && helper::SUPPORTED && seen().as_ref().is_some_and(|s| s.now.cpu_temp.is_none()) {
        row("cpu-setup", n_("Set up the CPU temperature..."), "E950");
    }
    format!(r#"{{"menu":[{}]}}"#, rows.join(","))
}

// ---- the add-on's run ---------------------------------------------------------------------------

/// What BatteryHub kept of the components before they were an add-on's.
const OLD: [(&str, &str); 11] = [
    ("SystemStats", "ShowCpu"), ("SystemStats", "ShowMem"), ("SystemStats", "ShowGpu"), ("CpuTemperature", "ShowCpuTemp"), ("GpuTemperature", "ShowGpuTemp"),
    ("NetworkSpeed", "ShowNet"), ("TemperatureUnit", "TemperatureUnit"), ("HotTemperature", "HotTemperature"),
    ("CardTopApps", "CardTopApps"), ("LockSensors", "Lock"), ("SensorMonitor", "Monitor"),
];

fn take_over() {
    if shared::flag("Imported", false) {
        return;
    }
    shared::import(&OLD);
    match shared::setting("HotTemperature").as_str() {
        // -1 was "never", 0 "not chosen".
        "4294967295" => shared::set_number("HotTemperature", 0),
        "0" => shared::keep("HotTemperature", ""),
        _ => {}
    }
    shared::set_number("Imported", 1);
}

/// # Safety
/// Called by BatteryHub with a valid folder and callbacks (see shared.rs).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bh_addon_run(folder: *const u16, len: usize, ctx: *mut c_void, poll: shared::Poll, emit: shared::Emit) {
    shared::init(&unsafe { shared::folder(folder, len) }, &[]);
    take_over();
    let host = Host { ctx, poll, emit };
    shared::watch_panics("components");
    shared::log("components", "started");
    if helper::installed() != shared::flag("Admin", false) {
        shared::keep("Admin", if helper::installed() { "1" } else { "" });
    }
    *seen() = Some(Seen::default());
    let mut reader = Reader::default();
    let mut want = Wanted::default();
    let mut due = Instant::now();
    let (mut said, mut offered) = (String::new(), String::new());
    loop {
        let now = wanted();
        let changed = now != want;
        if changed {
            // Switched on by the user with nothing to read it from: the driver is offered.
            if now.cpu_temp && !want.cpu_temp && !said.is_empty() && !helper::ready() && cputemp::read().is_none() {
                set_up();
            }
            want = now;
            reader.choose(want);
            // The loads are counted between two reads: the first one comes early, the widgets wait for it.
            due = Instant::now() + Duration::from_millis(350);
        }
        let ms = if want.any() { due.saturating_duration_since(Instant::now()).as_millis() as u32 + 1 } else if changed { 0 } else { 60_000 };
        match host.wait(ms) {
            Got::End => break,
            Got::Command(c) => command(&c),
            Got::Nothing => {}
        }
        if due <= Instant::now() || !want.any() {
            let sample = if want.any() { reader.read() } else { Sample::default() };
            helper::want(want.cpu_temp, sample.cpu_temp.is_some());
            due = Instant::now() + EVERY;
            if let Some(s) = seen().as_mut() {
                s.take(sample, want);
            }
        }
        let (line, open) = seen().as_ref().map_or_else(Default::default, |s| (readings(&s.now), s.looked.is_some_and(|t| t.elapsed() < EVERY * 3)));
        // A card that is open shows more than the reading: it is drawn again with every one.
        if (line != said || (open && due > Instant::now() + EVERY / 2) || MEASURED.swap(false, Ordering::Relaxed)) && !host.say(&line) {
            break;
        }
        said = line;
        let rows = menu(want);
        if rows != offered && !host.say(&rows) {
            break;
        }
        offered = rows;
    }
    helper::want(false, false);
    *seen() = None;
}

fn command(c: &str) {
    match c {
        "speedtest" => open(SPEED_TEST),
        "cpu-setup" => set_up(),
        "cpu-remove" => elevated(|| match helper::run_elevated(helper::REMOVE_ARGS) {
            Some(0) => {
                shared::keep("Admin", "");
                message(&tr("The CPU temperature helper was removed. PawnIO stays if it was installed before BatteryHub."), MB_OK | MB_ICONINFORMATION);
            }
            // Declined at the administrator prompt: nothing to say.
            None => {}
            Some(code) => {
                shared::log("components", &format!("removing the CPU temperature helper ended with {code}"));
                message(&tr("Removing the CPU temperature driver did not finish. Try again."), MB_OK | MB_ICONWARNING);
            }
        }),
        _ => {}
    }
}

/// Opens a web page in the user's browser.
fn open(url: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    unsafe { ShellExecuteW(None, windows::core::w!("open"), &windows::core::HSTRING::from(url), None, None, SW_SHOWNORMAL) };
}

/// `f` on a thread of its own, one at a time: it waits for the administrator prompt.
fn elevated(f: impl FnOnce() + Send + 'static) {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if !BUSY.swap(true, Ordering::Relaxed) {
        std::thread::spawn(move || {
            f();
            BUSY.store(false, Ordering::Relaxed);
        });
    }
}

/// Asks for administrator rights for the processor temperature (see helper.rs).
fn set_up() {
    if !helper::SUPPORTED {
        // Nothing to install: its switch is off again, and the user knows why.
        shared::set_number("ShowCpuTemp", 0);
        elevated(|| _ = message(&tr("Windows does not report the processor temperature on this PC."), MB_OK | MB_ICONINFORMATION));
        return;
    }
    elevated(|| {
        let ask = tr("Reading the processor temperature needs administrator rights. BatteryHub will install the PawnIO driver (pawnio.eu) with winget and a small helper that only reads the temperature. Uninstalling BatteryHub removes them. Continue?");
        let done = message(&ask, MB_YESNO | MB_ICONINFORMATION).then(|| helper::run_elevated(helper::SETUP_ARGS)).flatten();
        // Declined, or it did not work: there is nothing to show, so its switch is off again.
        if done != Some(0) {
            shared::set_number("ShowCpuTemp", 0);
        }
        match done {
            Some(0) => shared::set_number("Admin", 1),
            None => {}
            Some(code) => {
                shared::log("components", &format!("setting up the CPU temperature ended with {code}"));
                // No driver: winget is missing or failed, so it is offered by hand.
                if code != 2 {
                    message(&tr("The processor temperature could not be set up. Check that winget works and try again."), MB_OK | MB_ICONWARNING);
                } else if message(&tr("BatteryHub could not install the PawnIO driver. Open pawnio.eu to download it yourself? After installing it, switch the CPU temperature on again."), MB_YESNO | MB_ICONWARNING) {
                    open("https://pawnio.eu");
                }
            }
        }
    });
}

/// True when the answer was yes.
fn message(text: &str, style: MESSAGEBOX_STYLE) -> bool {
    unsafe { MessageBoxW(None, &windows::core::HSTRING::from(text), windows::core::w!("BatteryHub"), style | MB_SETFOREGROUND) == IDYES }
}

/// Run by BatteryHub with administrator rights (or as SYSTEM, by the task), from `folder`, which
/// only administrators can change: `setup`, `remove` or `helper`.
///
/// # Safety
/// `folder` points at `len` UTF-16 units, `command` at `command_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bh_addon_admin(folder: *const u16, len: usize, command: *const u8, command_len: usize) -> i32 {
    let folder: &Path = &unsafe { shared::folder(folder, len) };
    match unsafe { std::slice::from_raw_parts(command, command_len) } {
        b"setup" => helper::setup(folder),
        b"remove" => helper::remove(folder),
        b"helper" => helper::serve(folder),
        _ => 1,
    }
}

// ---- drawing ------------------------------------------------------------------------------------

/// The icons and the hover cards (docs/ADDONS.md, "Drawing").
///
/// # Safety
/// `ask` is valid for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bh_addon_draw(ask: *const Ask, ctx: *mut c_void, take: Take) -> i32 {
    let a = unsafe { &*ask };
    match a.view {
        2 => {
            let Some(card) = card::Look::new(a.colors(), a.light != 0, a.scale).and_then(|look| hover(a.key(), a.name(), &look)) else { return 0 };
            draw::hand(ctx, take, &card.px, (card.w, card.h), 0, 0, &[], false)
        }
        3 | 4 if a.h > 0 && a.h <= 256 => {
            let icon = icon::icon(icon_of(a.key(), a.view == 4), a.h);
            let px: Vec<u32> = icon.iter().map(|&a| a as u32 * 0x0101_0101).collect();
            draw::hand(ctx, take, &px, (a.h, a.h), 0, 0, &[], false)
        }
        _ => 0,
    }
}

/// `labelled`: "CPU" or "GPU" stands beside it, so a temperature is a thermometer.
fn icon_of(widget: &str, labelled: bool) -> Icon {
    match widget {
        CPU_TEMP | GPU_TEMP if labelled => Icon::Thermometer,
        CPU | CPU_TEMP => Icon::Cpu,
        GPU | GPU_TEMP => Icon::Gpu,
        MEM => Icon::Memory,
        _ => Icon::Network,
    }
}

fn hover(widget: &str, name: &str, look: &card::Look) -> Option<card::Card> {
    let mut kept = seen();
    let s = kept.as_mut()?;
    s.looked = Some(Instant::now());
    if widget == NET {
        let rates: Vec<(u64, u64)> = s.net.rates().collect();
        return Some(card::network(name, &rates, s.net.total(), look));
    }
    let percent = |p: i32| format!("{p}%");
    let top = |what: What| {
        // Before the first count the rows are there already, so the card does not jump.
        let blank = || vec![top::Row { name: "\u{2026}".into(), amount: String::new(), icon: None }; 3];
        if shared::flag("CardTopApps", false) { top::rows(what).unwrap_or_else(blank) } else { Vec::new() }
    };
    let plain = card::Reading { name, icon: icon_of(widget, true), big: String::new(), hot: false, memory: None, vram: false, log: &[], heat: None, top: Vec::new() };
    let card = |r: card::Reading| Some(card::sensor(&r, look));
    match widget {
        CPU => card(card::Reading { big: percent(s.now.cpu?), log: s.cpu.make_contiguous(), top: top(What::Cpu), ..plain }),
        MEM => {
            let (p, used, total) = s.now.mem?;
            card(card::Reading { big: percent(p), memory: Some((used, total)), log: s.mem.make_contiguous(), top: top(What::Ram), ..plain })
        }
        GPU => {
            let (p, used, total) = s.now.gpu?;
            // The usage, and the graphics memory as a bar, like the memory's card.
            let vram = (total > 0).then_some((used, total));
            card(card::Reading { big: percent(p), memory: vram, vram: vram.is_some(), log: s.gpu.make_contiguous(), top: top(What::Gpu), ..plain })
        }
        _ => {
            let (c, log) = if widget == CPU_TEMP { (s.now.cpu_temp?, &mut s.cpu_temp) } else { (s.now.gpu_temp?, &mut s.gpu_temp) };
            card(card::Reading { big: degrees(c.into()), hot: hot(c), heat: Some((degrees, hot_from())), log: log.make_contiguous(), ..plain })
        }
    }
}

/// What BatteryHub lists of this add-on (see src/addons/widget.rs).
///
/// # Safety
/// `buf` has room for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bh_addon_manifest(buf: *mut u8, cap: usize) -> usize {
    const TEXT: &str = r#"{
 "name":"Components","description":"CPU, GPU, RAM, temperatures and network speed on the taskbar","icon":"E950",
 "offers":{"settings":true,"shortcuts":false,"scroll":false,"show":true,"position":true,"lock":true,"hover":true,"click":false,"network":false},
 "settings":[
  {"kind":"toggle","key":"CardTopApps","glyph":"E9D5","name":"Hover card shows the programs using the most","default":0},
  {"kind":"cycle","key":"TemperatureUnit","glyph":"E9CA","name":"Temperature unit","values":[0,1],"names":["°C","°F"],"default":0},
  {"kind":"cycle","key":"HotTemperature","glyph":"E7BA","name":"Turn red from","values":[0,60,65,70,75,80,85,90],"names":["Never"],"suffix":" °C","default":80}],
 "note":"These widgets read the sensors of this PC: processor, graphics card, memory and network. Switch each one on here or in My taskbar.",
 "widgets":[
 {"key":"cpu","name":"CPU","glyph":"E950","section":"Components","card":"sys:cpu","setting":"ShowCpu"},
 {"key":"cpu-temp","name":"CPU temperature","glyph":"E9CA","section":"Components","card":"sys:cpu-temp","setting":"ShowCpuTemp"},
 {"key":"mem","name":"RAM","glyph":"E964","section":"Components","card":"sys:ram","setting":"ShowMem"},
 {"key":"gpu","name":"GPU","glyph":"E7F4","section":"Components","card":"sys:gpu","setting":"ShowGpu"},
 {"key":"gpu-temp","name":"GPU temperature","glyph":"E9CA","section":"Components","card":"sys:gpu-temp","setting":"ShowGpuTemp"},
 {"key":"net","name":"Network","glyph":"E968","section":"Components","card":"sys:net","setting":"ShowNet"}]}"#;
    let n = TEXT.len().min(cap);
    unsafe { std::ptr::copy_nonoverlapping(TEXT.as_ptr(), buf, n) };
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_is_said_in_batteryhubs_protocol() {
        let s = Sample { cpu: Some(12), cpu_temp: Some(85), net: Some((Duration::from_secs(2), (4096, 0))), ..Default::default() };
        assert_eq!(
            readings(&s),
            concat!(
                r#"{"readings":[{"widget":"cpu","percent":12},{"widget":"cpu-temp","text":"85 °C","label":"CPU","fill":85,"hot":true,"beside":true},"#,
                r#"{"widget":"net","text":"↑ 0B/s\n↓ 2.0K/s","room":["888M/s","88.8M/s","88,8M/s"]}]}"#
            )
        );
        assert_eq!(readings(&Sample::default()), r#"{"readings":[]}"#);
    }

    #[test]
    fn what_is_switched_off_is_forgotten() {
        let mut s = Seen::default();
        let want = Wanted { cpu: true, gpu: true, ..Default::default() };
        for p in 0..200 {
            s.take(Sample { cpu: Some(p % 100), gpu: Some((5, 1, 4)), ..Default::default() }, want);
        }
        assert_eq!((s.cpu.len(), s.gpu.back()), (net::LOG_LEN, Some(&5)));
        s.take(Sample::default(), Wanted { gpu: true, ..Default::default() });
        assert!(s.cpu.is_empty() && !s.gpu.is_empty());
    }

    #[test]
    fn each_widget_has_an_icon_and_a_card() {
        assert_eq!(icon_of(CPU_TEMP, true), Icon::Thermometer);
        assert_eq!(icon_of(CPU_TEMP, false), Icon::Cpu);
        let look = card::Look::new(&[0x202020, 0xffffff, 0x808080, 0x303030, 0x00ff00, 0xff0000, 0x0000ff, 0x404040], false, 1.0).unwrap();
        *seen() = Some(Seen { now: Sample { cpu: Some(4), mem: Some((5, 1 << 30, 8 << 30)), gpu: Some((6, 0, 0)), cpu_temp: Some(50), gpu_temp: Some(51), net: None }, ..Default::default() });
        for w in [CPU, MEM, GPU, CPU_TEMP, GPU_TEMP, NET] {
            assert!(hover(w, "name", &look).is_some_and(|c| c.w > 300 && c.h > 80), "{w}");
        }
        assert!(hover("other", "name", &look).is_some());
        *seen() = None;
        assert!(hover(CPU, "name", &look).is_none());
    }
}
