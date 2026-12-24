//! Alert preferences, low-battery state and cancellable XInput vibration sequences.
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::UI::Input::XboxController::{XINPUT_VIBRATION, XInputSetState};

use crate::device::DeviceStatus;
use crate::drivers::xinput::slot_product;

pub type Product = (u16, u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pattern {
    pub threshold: u32,
    pub pulses: u32,
    pub intensity: u32,
    pub duration_ms: u32,
    pub pause_ms: u32,
    /// Zero plays just once per low-battery episode.
    pub repeat_minutes: u32,
}

impl Default for Pattern {
    fn default() -> Self {
        Self { threshold: 40, pulses: 2, intensity: 65, duration_ms: 250, pause_ms: 200, repeat_minutes: 5 }
    }
}

impl Pattern {
    pub const LIMITS: [(u32, u32); 6] = [(0, 99), (1, 5), (1, 100), (20, 1000), (0, 1000), (0, 120)];

    pub fn values(self) -> [u32; 6] {
        [self.threshold, self.pulses, self.intensity, self.duration_ms, self.pause_ms, self.repeat_minutes]
    }

    pub fn from_values(values: [u32; 6]) -> Option<Self> {
        if !values.into_iter().zip(Self::LIMITS).all(|(value, (min, max))| (min..=max).contains(&value)) {
            return None;
        }
        let [threshold, pulses, intensity, duration_ms, pause_ms, repeat_minutes] = values;
        Some(Self { threshold, pulses, intensity, duration_ms, pause_ms, repeat_minutes })
    }

    fn motor_speed(self) -> u16 {
        ((self.intensity * u32::from(u16::MAX) + 50) / 100) as u16
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vibration {
    pub product: Product,
    pub enabled: bool,
    pub pattern: Pattern,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preferences {
    pub notify: bool,
    pub notify_threshold: u32,
    /// Tied to the product as well as the device key (an XInput slot may be reused).
    pub vibration: Option<Vibration>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self { notify: true, notify_threshold: 5, vibration: None }
    }
}

impl Preferences {
    pub const MAX_THRESHOLD: u32 = 99;

    pub fn encode(self) -> String {
        let mut value = format!("1:{}:{}", u8::from(self.notify), self.notify_threshold);
        if let Some(v) = self.vibration {
            let (vid, pid) = v.product;
            value.push_str(&format!(":{vid}:{pid}:{}", u8::from(v.enabled)));
            for field in v.pattern.values() {
                value.push_str(&format!(":{field}"));
            }
        }
        value
    }

    pub fn decode(value: &str) -> Option<Self> {
        let mut fields = value.splitn(4, ':');
        if fields.next()? != "1" {
            return None;
        }
        let notify = fields.next()?.parse::<u32>().ok()?;
        let notify_threshold = fields.next()?.parse::<u32>().ok()?;
        if notify > 1 || notify_threshold > Self::MAX_THRESHOLD {
            return None;
        }
        let mut prefs = Self { notify: notify == 1, notify_threshold, vibration: None };
        if let Some(vibration) = fields.next() {
            let mut fields = vibration.split(':');
            let vid = fields.next()?.parse::<u16>().ok()?;
            let pid = fields.next()?.parse::<u16>().ok()?;
            let enabled = fields.next()?.parse::<u32>().ok()?;
            if vid == 0 || pid == 0 || enabled > 1 {
                return None;
            }
            let mut values = [0; 6];
            for field in &mut values {
                *field = fields.next()?.parse().ok()?;
            }
            if fields.next().is_some() {
                return None;
            }
            prefs.vibration = Some(Vibration { product: (vid, pid), enabled: enabled == 1, pattern: Pattern::from_values(values)? });
        }
        Some(prefs)
    }
}

/// One Windows notification when the level reaches the threshold, and again at 10% and 5% when
/// the threshold is above them (once each per discharge), with 5 points of hysteresis for noisy
/// readings.
#[derive(Default)]
pub struct Notifications(HashMap<String, i32>);

impl Notifications {
    pub fn check(&mut self, device: &DeviceStatus, prefs: Preferences) -> bool {
        if !device.connected || device.asleep {
            return false;
        }
        let threshold = device.warn_at(prefs.notify_threshold as i32);
        if device.charging || device.is_full() || device.percent >= (threshold + 5).min(100) {
            self.forget(&device.key);
            return false;
        }
        if !prefs.notify || !(0..=threshold).contains(&device.percent) {
            return false;
        }
        // The lowest stage (threshold, 10, 5) that the level is at or below.
        let stage = [threshold, 10, 5].into_iter().filter(|s| *s <= threshold && device.percent <= *s).min().unwrap_or(threshold);
        match self.0.get(&device.key) {
            Some(told) if *told <= stage => false,
            _ => {
                self.0.insert(device.key.clone(), stage);
                true
            }
        }
    }

    pub fn forget(&mut self, key: &str) {
        self.0.remove(key);
    }
}

/// One notification when a device seen charging becomes full; one that is merely found at 100%
/// says nothing.
#[derive(Default)]
pub struct FullAlerts(HashSet<String>);

impl FullAlerts {
    pub fn check(&mut self, device: &DeviceStatus) -> bool {
        if !device.connected || device.asleep {
            return false;
        }
        if device.is_full() {
            return self.0.remove(&device.key);
        }
        if device.charging {
            self.0.insert(device.key.clone());
        } else {
            self.0.remove(&device.key);
        }
        false
    }
}

/// The evening's "charge it before bed" reminder: once per device between the chosen hour and
/// four in the morning.
#[derive(Default)]
pub struct BedtimeAlerts(HashSet<String>);

impl BedtimeAlerts {
    /// `hour` of the day is in the reminding hours; outside them everything is forgotten, so the
    /// next evening reminds again.
    pub fn evening(&mut self, hour: u32, from: u32) -> bool {
        let evening = hour >= from || hour < 4;
        if !evening {
            self.0.clear();
        }
        evening
    }

    /// `device` needs the reminder: at or below `below` percent, not charging, not reminded yet.
    pub fn due(&self, device: &DeviceStatus, below: i32) -> bool {
        !device.is_system()
            && !device.key.starts_with("demo:")
            && device.connected
            && !device.charging
            && !device.is_full()
            && (0..=device.warn_at(below)).contains(&device.percent)
            && !self.0.contains(&device.key)
    }

    pub fn reminded(&mut self, key: &str) {
        self.0.insert(key.to_string());
    }
}

/// Two-stage low-battery sound alert (20% and 10%) with hysteresis (>25% and >15%).
#[derive(Default)]
pub struct VoiceAlerts {
    stages: HashMap<String, u8>,
}

impl VoiceAlerts {
    pub fn observe(&mut self, device: &DeviceStatus) -> Option<u8> {
        if device.is_system() || device.key.starts_with("demo:") || !device.connected || device.asleep || !(0..=100).contains(&device.percent) {
            return None;
        }
        let mut stage = self.stages.get(&device.key).copied().unwrap_or(0);
        if device.percent > 25 {
            stage = 0;
        } else if device.percent > 15 && stage == 2 {
            stage = 1;
        }
        self.stages.insert(device.key.clone(), stage);
        if device.charging || device.is_full() {
            return None;
        }
        if device.percent <= 10 && stage < 2 {
            self.stages.insert(device.key.clone(), 2);
            return Some(10);
        }
        if device.percent <= device.warn_at(20) && stage < 1 {
            self.stages.insert(device.key.clone(), 1);
            return Some(20);
        }
        None
    }
}

/// Custom sound path inside the edition data folder.
pub fn custom_sound_path(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("low-battery.wav")
}

/// Checks that the RIFF contains a wave format and audio data.
pub fn is_valid_wav(bytes: &[u8]) -> bool {
    validate_wave(std::io::Cursor::new(bytes)).is_ok()
}

fn validate_wave(mut input: impl std::io::Read + std::io::Seek) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind, SeekFrom};
    let invalid = || Error::new(ErrorKind::InvalidData, "not a valid WAV file");
    let file_size = input.seek(SeekFrom::End(0))?;
    input.rewind()?;
    let mut header = [0; 12];
    input.read_exact(&mut header)?;
    let end = 8 + u64::from(u32::from_le_bytes(header[4..8].try_into().unwrap()));
    if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" || end > file_size || end < 12 {
        return Err(invalid());
    }

    let mut offset = 12;
    let mut frame_size = None;
    let mut has_audio = false;
    while offset < end {
        if end - offset < 8 {
            return Err(invalid());
        }
        input.seek(SeekFrom::Start(offset))?;
        let mut chunk = [0; 8];
        input.read_exact(&mut chunk)?;
        let size = u32::from_le_bytes(chunk[4..].try_into().unwrap());
        offset += 8 + u64::from(size);
        if offset > end {
            return Err(invalid());
        }
        match &chunk[..4] {
            b"fmt " => {
                if size < 16 || size == 17 || frame_size.is_some() {
                    return Err(invalid());
                }
                let mut fmt = [0; 16];
                input.read_exact(&mut fmt)?;
                let codec = u16::from_le_bytes([fmt[0], fmt[1]]);
                let channels = u16::from_le_bytes([fmt[2], fmt[3]]);
                let block_align = u16::from_le_bytes([fmt[12], fmt[13]]);
                if codec == 0 || channels == 0 || fmt[4..8] == [0; 4] || block_align == 0 {
                    return Err(invalid());
                }
                let mut extension = [0; 2];
                if size >= 18 {
                    input.read_exact(&mut extension)?;
                }
                let extension = u32::from(u16::from_le_bytes(extension));
                if (size >= 18 && extension > size - 18) || (codec == 0xfffe && extension < 22) {
                    return Err(invalid());
                }
                // PCM and IEEE float need a complete sample frame. Compressed formats may vary in size.
                frame_size = Some(if matches!(codec, 1 | 3) {
                    let bits = u16::from_le_bytes([fmt[14], fmt[15]]);
                    if u32::from(bits.div_ceil(8)) * u32::from(channels) != u32::from(block_align) {
                        return Err(invalid());
                    }
                    u32::from(block_align)
                } else {
                    1
                });
            }
            b"data" => {
                let frame = frame_size.ok_or_else(invalid)?;
                if !size.is_multiple_of(frame) {
                    return Err(invalid());
                }
                has_audio |= size > 0;
            }
            _ => {}
        }
        // RIFF pads odd chunks to an even offset. Some writers omit the final pad byte.
        if offset < end {
            offset += u64::from(size & 1);
        }
    }
    if has_audio { Ok(()) } else { Err(invalid()) }
}

/// Validates and copies a user-selected `.wav` file into `data_dir/low-battery.wav`.
pub fn import_low_battery_sound(src: &std::path::Path, data_dir: &std::path::Path) -> Result<String, String> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;

    // Keep the selected file readable but unmodified until the validated bytes have been copied.
    let file = std::fs::File::options().read(true).share_mode(FILE_SHARE_READ.0).open(src).map_err(|e| e.to_string())?;
    validate_wave(&file).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let dst = custom_sound_path(data_dir);
    let same = dst.exists() && std::fs::canonicalize(src).ok() == std::fs::canonicalize(&dst).ok();
    if !same {
        static NEXT_IMPORT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let id = NEXT_IMPORT.fetch_add(1, Ordering::Relaxed);
        let tmp = data_dir.join(format!("low-battery.{}.{id}.tmp", std::process::id()));
        if let Err(e) = std::fs::copy(src, &tmp).and_then(|_| crate::util::replace_file(&tmp, &dst)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
    }
    Ok(src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "low-battery.wav".into()))
}

/// Removes any imported custom sound so playback falls back to the Windows default sound.
pub fn reset_low_battery_sound(data_dir: &std::path::Path) -> std::io::Result<()> {
    match std::fs::remove_file(custom_sound_path(data_dir)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Resolves the custom `low-battery.wav` or Windows low-battery system sound.
pub fn low_battery_wav_path(data_dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let custom = custom_sound_path(data_dir);
    if custom.is_file() {
        return Some(custom);
    }
    let windir = std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    let system = windir.join("Media").join("Windows Battery Low.wav");
    system.is_file().then_some(system)
}

#[link(name = "winmm")]
unsafe extern "system" {
    fn PlaySoundW(psz_sound: *const u16, hmod: *mut core::ffi::c_void, fdw_sound: u32) -> i32;
}

/// Plays the low-battery WAV asynchronously via Win32 `PlaySoundW`.
pub fn play_low_battery_sound(data_dir: &std::path::Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    const SND_ASYNC: u32 = 0x0001;
    const SND_NODEFAULT: u32 = 0x0002;
    const SND_FILENAME: u32 = 0x0002_0000;

    let Some(path) = low_battery_wav_path(data_dir) else { return false };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    unsafe { PlaySoundW(wide.as_ptr(), std::ptr::null_mut(), SND_FILENAME | SND_ASYNC | SND_NODEFAULT) != 0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackError {
    Busy,
    Unmatched,
    Ambiguous,
    Device,
    Cancelled,
}

pub type PlaybackResult = Result<(), PlaybackError>;

fn find_slot(product: Product, identify: impl Fn(u32) -> Option<Product>) -> Result<u32, PlaybackError> {
    let mut found = (0..4).filter(|&slot| identify(slot) == Some(product));
    let slot = found.next().ok_or(PlaybackError::Unmatched)?;
    if found.next().is_some() { Err(PlaybackError::Ambiguous) } else { Ok(slot) }
}

struct Motors {
    slot: u32,
    product: Product,
    running: bool,
}

impl Motors {
    fn send(&self, speed: u16) -> PlaybackResult {
        // Slots can be reused. Never start or stop a different product on the old slot.
        if slot_product(self.slot) != Some(self.product) {
            return Err(PlaybackError::Unmatched);
        }
        let motor = XINPUT_VIBRATION { wLeftMotorSpeed: speed, wRightMotorSpeed: speed };
        if unsafe { XInputSetState(self.slot, &motor) } == 0 { Ok(()) } else { Err(PlaybackError::Device) }
    }

    fn stop(&mut self) -> PlaybackResult {
        if self.running {
            self.send(0)?;
            self.running = false;
        }
        Ok(())
    }
}

impl Drop for Motors {
    fn drop(&mut self) {
        // Also runs on a failed start/stop and on cancellation. Retry transient write errors.
        for attempt in 0..3 {
            if self.stop().is_ok() {
                break;
            }
            if attempt < 2 {
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

fn wait(cancel: &AtomicBool, duration: Duration) -> PlaybackResult {
    let until = Instant::now() + duration;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(PlaybackError::Cancelled);
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        thread::park_timeout(left);
    }
}

fn play(pattern: Pattern, mut power: impl FnMut(u16) -> PlaybackResult, mut delay: impl FnMut(Duration) -> PlaybackResult) -> PlaybackResult {
    for pulse in 0..pattern.pulses {
        delay(Duration::ZERO)?;
        let result = power(pattern.motor_speed()).and_then(|()| delay(Duration::from_millis(pattern.duration_ms.into())));
        let stop = power(0);
        result.and(stop)?;
        if pulse + 1 < pattern.pulses {
            delay(Duration::from_millis(pattern.pause_ms.into()))?;
        }
    }
    Ok(())
}

struct Job {
    key: String,
    preview: bool,
    cancel: Arc<AtomicBool>,
    worker: JoinHandle<()>,
}

impl Job {
    fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        self.worker.thread().unpark();
    }
}

#[derive(Default)]
struct Repeat {
    last: Option<Instant>,
    next: Option<Instant>,
    result: Option<mpsc::Receiver<PlaybackResult>>,
}

impl Repeat {
    fn collect_result(&mut self, pattern: Pattern) {
        let Some(result) = self.result.as_ref().map(mpsc::Receiver::try_recv) else { return };
        if matches!(result, Err(mpsc::TryRecvError::Empty)) {
            return;
        }
        self.result = None;
        if pattern.repeat_minutes == 0 && !matches!(result, Ok(Ok(()))) {
            self.last = None;
        }
    }

    fn due(&self, pattern: Pattern, now: Instant) -> bool {
        self.last.is_none_or(|last| pattern.repeat_minutes != 0 && now >= last + Duration::from_secs(u64::from(pattern.repeat_minutes) * 60))
    }

    fn schedule(&mut self, pattern: Pattern) {
        self.next = self.last.filter(|_| pattern.repeat_minutes != 0).map(|at| at + Duration::from_secs(u64::from(pattern.repeat_minutes) * 60));
    }
}

#[derive(Default)]
pub struct Vibrations {
    jobs: HashMap<Product, Job>,
    repeats: HashMap<String, Repeat>,
}

impl Vibrations {
    pub fn start(&mut self, key: &str, product: Product, pattern: Pattern, preview: bool) -> Result<mpsc::Receiver<PlaybackResult>, PlaybackError> {
        self.jobs.retain(|_, job| !job.worker.is_finished());
        if self.jobs.contains_key(&product) || self.jobs.values().any(|job| job.key == key) {
            return Err(PlaybackError::Busy);
        }
        let (send, receive) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        let worker = thread::Builder::new()
            .name("batteryhub-vibration".into())
            .spawn(move || {
                let result = find_slot(product, slot_product).and_then(|slot| {
                    let mut motors = Motors { slot, product, running: false };
                    play(
                        pattern,
                        |speed| {
                            if speed == 0 {
                                return motors.stop();
                            }
                            if find_slot(product, slot_product)? != slot {
                                return Err(PlaybackError::Unmatched);
                            }
                            motors.running = true;
                            motors.send(speed)
                        },
                        |duration| wait(&signal, duration),
                    )
                });
                let _ = send.send(result);
            })
            .map_err(|_| PlaybackError::Device)?;
        self.jobs.insert(product, Job { key: key.into(), preview, cancel, worker });
        Ok(receive)
    }

    /// Only a fresh reading can start a sequence. Keep the cooldown through disconnects.
    pub fn read(&mut self, device: &DeviceStatus, prefs: Preferences, now: Instant) {
        let key = &device.key;
        let on_power = device.connected && !device.asleep && (device.charging || device.is_full());
        let vibration = prefs.vibration.filter(|v| v.enabled);
        if on_power || vibration.is_none() {
            self.repeats.remove(key);
        }
        let Some(v) = vibration
            .filter(|v| device.vibration_product() == Some(v.product) && crate::settings::is_low(device, v.pattern.threshold as i32) && !device.asleep)
        else {
            self.cancel_key(key, false);
            if let Some(v) = vibration
                && let Some(repeat) = self.repeats.get_mut(key)
            {
                repeat.next = None;
                if !device.asleep && device.connected && device.percent >= (v.pattern.threshold as i32 + 5).min(100) {
                    repeat.last = None;
                }
            }
            return;
        };
        let repeat = self.repeats.entry(key.clone()).or_default();
        repeat.collect_result(v.pattern);
        if repeat.due(v.pattern, now) {
            let result = self.start(key, v.product, v.pattern, false);
            let repeat = self.repeats.get_mut(key).unwrap();
            if matches!(result, Err(PlaybackError::Busy)) {
                repeat.next = Some(now + Duration::from_secs(5));
                return;
            }
            repeat.result = result.ok();
            if v.pattern.repeat_minutes != 0 || repeat.result.is_some() {
                repeat.last = Some(now);
            }
        }
        self.repeats.get_mut(key).unwrap().schedule(v.pattern);
    }

    pub fn clear_deadlines(&mut self) {
        for repeat in self.repeats.values_mut() {
            repeat.next = None;
        }
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.repeats.values().filter_map(|repeat| repeat.next).min()
    }

    pub fn cancel_key(&mut self, key: &str, preview: bool) {
        for job in self.jobs.values().filter(|job| job.key == key && job.preview == preview) {
            job.cancel();
        }
    }

    pub fn retain_live(&mut self, live: impl Fn(&str) -> Option<Product>) {
        for (&product, job) in &self.jobs {
            if live(&job.key) != Some(product) {
                job.cancel();
            }
        }
        for (key, repeat) in &mut self.repeats {
            if live(key).is_none() {
                repeat.next = None;
            }
        }
    }

    pub fn forget(&mut self, key: &str) {
        self.cancel_key(key, false);
        self.cancel_key(key, true);
        self.repeats.remove(key);
    }

    pub fn cancel_active(&self) {
        for job in self.jobs.values() {
            job.cancel();
        }
    }

    pub fn shutdown(&mut self) {
        self.clear_deadlines();
        self.cancel_active();
        for (_, job) in self.jobs.drain() {
            let _ = job.worker.join();
        }
    }
}

impl Drop for Vibrations {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn bedtime_reminds_once_an_evening() {
        let mut bed = super::BedtimeAlerts::default();
        let mut mouse = crate::device::DeviceStatus { key: "m".into(), percent: 25, connected: true, ..Default::default() };
        assert!(!bed.evening(16, 17));
        assert!(bed.evening(17, 17) && bed.due(&mouse, 30));
        bed.reminded("m");
        assert!(bed.evening(2, 17) && !bed.due(&mouse, 30));
        assert!(!bed.evening(4, 17));
        assert!(bed.evening(20, 17) && bed.due(&mouse, 30));
        mouse.charging = true;
        assert!(!bed.due(&mouse, 30));
        mouse.charging = false;
        mouse.percent = 31;
        assert!(!bed.due(&mouse, 30));
    }

    #[test]
    fn full_is_announced_once_after_charging() {
        let mut full = super::FullAlerts::default();
        let mut d = crate::device::DeviceStatus { key: "k".into(), percent: 100, connected: true, ..Default::default() };
        d.charging = true;
        assert!(!full.check(&d)); // found at 100%
        d.percent = 90;
        assert!(!full.check(&d));
        d.percent = 100;
        assert!(full.check(&d));
        assert!(!full.check(&d));
    }

    use super::*;
    use crate::device::DeviceKind;

    const VADER: Product = (0x37D7, 0x2401);

    #[test]
    fn preferences_round_trip_and_reject_bad_fields() {
        let defaults = Preferences::default();
        assert_eq!(Preferences::decode(&defaults.encode()), Some(defaults));
        let prefs =
            Preferences { notify: false, notify_threshold: 45, vibration: Some(Vibration { product: VADER, enabled: true, pattern: Pattern::default() }) };
        assert_eq!(Preferences::decode(&prefs.encode()), Some(prefs));
        for invalid in ["", "2:0:40", "1:0:100", "1:0:40:", "1:2:40", "1:1:20:1:1:1:40:0:65:250:200:5", "1:1:20:1:1:1:40:2:65:250:200:5:1"] {
            assert_eq!(Preferences::decode(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn notification_threshold_handles_steps_and_keeps_its_latch_through_disconnect() {
        let prefs = Preferences { notify_threshold: 45, ..Default::default() };
        let mut toasts = Notifications::default();
        let mut pad = DeviceStatus { key: "vader".into(), percent: 60, ..Default::default() };
        assert!(!toasts.check(&pad, prefs));
        pad.percent = 40;
        assert!(toasts.check(&pad, prefs));
        pad.connected = false;
        assert!(!toasts.check(&pad, prefs));
        pad.connected = true;
        pad.percent = -1;
        assert!(!toasts.check(&pad, prefs));
        pad.percent = 20;
        assert!(!toasts.check(&pad, prefs));
        pad.charging = true;
        pad.percent = -1;
        assert!(!toasts.check(&pad, prefs));
        pad.charging = false;
        pad.percent = 40;
        assert!(toasts.check(&pad, prefs));
    }

    #[test]
    fn a_high_threshold_warns_again_at_ten_and_five_percent_once_each() {
        let prefs = Preferences { notify_threshold: 20, ..Default::default() };
        let mut toasts = Notifications::default();
        let mut device = DeviceStatus { key: "mouse".into(), percent: 20, ..Default::default() };
        assert!(toasts.check(&device, prefs));
        device.percent = 15;
        assert!(!toasts.check(&device, prefs));
        device.percent = 10;
        assert!(toasts.check(&device, prefs));
        device.percent = 9;
        assert!(!toasts.check(&device, prefs));
        device.percent = 5;
        assert!(toasts.check(&device, prefs));
        device.percent = 3;
        assert!(!toasts.check(&device, prefs));
    }

    #[test]
    fn a_device_with_quarter_levels_warns_at_25_and_again_when_empty() {
        let prefs = Preferences::default(); // 5%
        let mut toasts = Notifications::default();
        let mut headset = DeviceStatus { key: "headset".into(), percent: 50, levels: 4, ..Default::default() };
        assert!(!toasts.check(&headset, prefs));
        headset.percent = 25;
        assert!(toasts.check(&headset, prefs));
        assert!(!toasts.check(&headset, prefs));
        headset.percent = 0;
        assert!(toasts.check(&headset, prefs));
        assert!(crate::settings::is_low(&headset, 15));
        headset.percent = 25;
        assert!(crate::settings::is_low(&headset, 15) && !crate::settings::is_low(&headset, 0));
        assert_eq!(crate::settings::level_band(&headset, 15), Some(crate::settings::LevelBand::Low));

        let mut voice = VoiceAlerts::default();
        assert_eq!(voice.observe(&headset), Some(20));
        headset.percent = 0;
        assert_eq!(voice.observe(&headset), Some(10));
    }

    #[test]
    fn notifications_keep_the_five_point_hysteresis_and_are_per_device() {
        let prefs = Preferences::default();
        let mut toasts = Notifications::default();
        let mut device = DeviceStatus { key: "mouse".into(), percent: 5, ..Default::default() };
        assert!(toasts.check(&device, prefs));
        device.percent = 9;
        assert!(!toasts.check(&device, prefs));
        device.percent = 5;
        assert!(!toasts.check(&device, prefs));
        device.key = "headset".into();
        assert!(toasts.check(&device, prefs));
        device.percent = 10;
        assert!(!toasts.check(&device, prefs));
        device.percent = 5;
        assert!(!toasts.check(&device, Preferences { notify: false, ..prefs }));
        assert!(toasts.check(&device, prefs));
    }

    #[test]
    fn xinput_requires_a_unique_product_and_does_not_guess_slots() {
        let mut slots = [Some((0x045E, 0x028E)), None, None, Some(VADER)];
        assert_eq!(find_slot(VADER, |slot| slots[slot as usize]), Ok(3));
        slots[1] = Some(VADER);
        assert_eq!(find_slot(VADER, |slot| slots[slot as usize]), Err(PlaybackError::Ambiguous));
        slots[3] = None;
        assert_eq!(find_slot(VADER, |slot| slots[slot as usize]), Ok(1));
        slots[1] = None;
        assert_eq!(find_slot(VADER, |slot| slots[slot as usize]), Err(PlaybackError::Unmatched));
    }

    #[test]
    fn default_pattern_ends_each_pulse_with_zero() {
        let mut speeds = Vec::new();
        let mut delays = Vec::new();
        play(
            Pattern::default(),
            |speed| {
                speeds.push(speed);
                Ok(())
            },
            |delay| {
                delays.push(delay.as_millis());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(speeds, [42598, 0, 42598, 0]);
        assert_eq!(delays, [0, 250, 200, 0, 250]);
    }

    #[test]
    fn failed_start_and_interrupted_pulse_both_send_zero() {
        for error in [PlaybackError::Device, PlaybackError::Cancelled] {
            let mut speeds = Vec::new();
            let result = play(
                Pattern::default(),
                |speed| {
                    speeds.push(speed);
                    if speed != 0 && error == PlaybackError::Device { Err(error) } else { Ok(()) }
                },
                |delay| if delay.is_zero() { Ok(()) } else { Err(error) },
            );
            assert_eq!(result, Err(error));
            assert_eq!(speeds, [42598, 0]);
        }
    }

    #[test]
    fn repeat_waits_for_deadline_and_recharge_clears_it() {
        let now = Instant::now();
        let mut runtime = Vibrations::default();
        let mut device = DeviceStatus { key: "vader".into(), kind: DeviceKind::Gamepad, hw: Some(VADER), percent: 40, ..Default::default() };
        let pattern = Pattern::default();
        let prefs = Preferences { vibration: Some(Vibration { product: VADER, enabled: true, pattern }), ..Default::default() };
        let mut repeat = Repeat { last: Some(now), ..Default::default() };
        repeat.schedule(pattern);
        let due = now + Duration::from_secs(300);
        assert_eq!(repeat.next, Some(due));
        assert!(!repeat.due(pattern, due - Duration::from_secs(1)));
        assert!(repeat.due(pattern, due));
        assert!(!repeat.due(Pattern { repeat_minutes: 0, ..pattern }, due));
        runtime.repeats.insert(device.key.clone(), repeat);
        device.connected = false;
        runtime.read(&device, prefs, now);
        assert_eq!(runtime.next_deadline(), None);
        assert_eq!(runtime.repeats[&device.key].last, Some(now));
        device.connected = true;
        runtime.read(&device, prefs, now);
        assert_eq!(runtime.next_deadline(), Some(due));
        device.charging = true;
        runtime.read(&device, prefs, now);
        assert!(runtime.repeats.is_empty());
    }

    #[test]
    fn a_failed_one_time_vibration_can_retry_on_a_fresh_reading() {
        let now = Instant::now();
        let pattern = Pattern { repeat_minutes: 0, ..Default::default() };
        let (send, receive) = mpsc::channel();
        let mut repeat = Repeat { last: Some(now), result: Some(receive), next: None };
        repeat.collect_result(pattern);
        assert!(!repeat.due(pattern, now));
        send.send(Err(PlaybackError::Unmatched)).unwrap();
        repeat.collect_result(pattern);
        assert!(repeat.due(pattern, now));
    }

    #[test]
    fn voice_alerts_fire_once_per_stage_with_hysteresis() {
        let mut alerts = VoiceAlerts::default();
        let mut dev = DeviceStatus { key: "compx:373b:11d9".into(), connected: true, percent: 50, ..Default::default() };
        assert_eq!(alerts.observe(&dev), None);
        dev.percent = 20;
        assert_eq!(alerts.observe(&dev), Some(20));
        dev.percent = 19;
        assert_eq!(alerts.observe(&dev), None);
        dev.asleep = true;
        assert_eq!(alerts.observe(&dev), None);
        dev.asleep = false;
        dev.connected = false;
        assert_eq!(alerts.observe(&dev), None);
        dev.connected = true;
        dev.percent = 10;
        assert_eq!(alerts.observe(&dev), Some(10));
        dev.percent = 9;
        assert_eq!(alerts.observe(&dev), None);
        // 15% does not re-arm stage 2; 16% does.
        dev.percent = 15;
        assert_eq!(alerts.observe(&dev), None);
        dev.percent = 10;
        assert_eq!(alerts.observe(&dev), None);
        dev.percent = 16;
        assert_eq!(alerts.observe(&dev), None);
        dev.percent = 10;
        assert_eq!(alerts.observe(&dev), Some(10));
        // 25% does not re-arm stage 1; 26% does.
        dev.percent = 25;
        assert_eq!(alerts.observe(&dev), None);
        dev.percent = 20;
        assert_eq!(alerts.observe(&dev), None);
        dev.percent = 26;
        assert_eq!(alerts.observe(&dev), None);
        dev.percent = 20;
        assert_eq!(alerts.observe(&dev), Some(20));
        // Charging / full / system sensors never trigger voice alerts.
        dev.charging = true;
        dev.percent = 5;
        assert_eq!(alerts.observe(&dev), None);
        let sys = DeviceStatus { key: "sys:cpu".into(), kind: crate::DeviceKind::Reading, connected: true, percent: 5, ..Default::default() };
        assert_eq!(alerts.observe(&sys), None);
    }

    #[test]
    fn sound_import_validates_wav_and_resets() {
        let dir = std::env::temp_dir().join(format!("bh_sound_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Mono PCM at 8 kHz, a padded odd-length metadata chunk, and one 16-bit sample.
        let pcm = b"RIFF\x30\0\0\0WAVEJUNK\x01\0\0\0X\0fmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\x05\0";
        assert!(is_valid_wav(pcm));
        assert!(!is_valid_wav(b"ID3\x03\x00\x00\x00\x00\x00\x00\x00\x00"));
        assert!(!is_valid_wav(b"RIFF"));

        let bad = dir.join("bad.mp3");
        std::fs::write(&bad, b"ID3xxxxxxxxxx").unwrap();
        assert!(import_low_battery_sound(&bad, &dir).is_err());

        let good = dir.join("alert.wav");
        std::fs::write(&good, pcm).unwrap();
        assert_eq!(import_low_battery_sound(&good, &dir).unwrap(), "alert.wav");
        assert!(custom_sound_path(&dir).is_file());
        assert_eq!(low_battery_wav_path(&dir), Some(custom_sound_path(&dir)));

        let mut empty = pcm[..pcm.len() - 2].to_vec();
        empty[4] -= 2;
        empty[pcm.len() - 6] = 0;
        let mut truncated = pcm.to_vec();
        truncated[pcm.len() - 6] = 20; // data extends beyond RIFF
        let bad = dir.join("bad.wav");
        for invalid in [b"RIFF\x04\0\0\0WAVE".as_slice(), &pcm[..pcm.len() - 1], &empty, &truncated] {
            std::fs::write(&bad, invalid).unwrap();
            assert!(import_low_battery_sound(&bad, &dir).is_err());
            assert_eq!(std::fs::read(custom_sound_path(&dir)).unwrap(), pcm);
        }

        reset_low_battery_sound(&dir).unwrap();
        assert!(!custom_sound_path(&dir).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
