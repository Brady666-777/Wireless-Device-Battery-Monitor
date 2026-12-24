//! Foreground Raw Input only. No cursor hooks, device writes or persistent input history.
use super::*;
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::*;

#[derive(Default)]
struct Contact {
    held: Option<Instant>,
    released: Option<Instant>,
}

#[derive(Default)]
pub(super) struct Button {
    // Totals include all mice. Pair edges only on the same physical mouse.
    contacts: BTreeMap<usize, Contact>,
    pub duration: Option<Duration>,
    pub gap: Option<Duration>,
    pub count: u64,
    pub quick: timing::Repeats,
}

impl Button {
    pub fn held(&self) -> Option<Instant> {
        self.contacts.values().filter_map(|c| c.held).max()
    }

    fn edges(&mut self, source: usize, now: Instant, timed: bool, bits: u16) {
        let c = self.contacts.entry(source).or_default();
        if bits & 1 != 0 && c.held.is_none() {
            self.count += 1;
            c.held = Some(now);
            self.duration = None;
            self.gap = timing::gap(c.released.take(), timed.then_some(now));
            if let Some(gap) = self.gap {
                self.quick.observe(gap);
            }
        }
        if bits & 2 != 0
            && let Some(start) = c.held.take()
        {
            self.duration = Some(now.saturating_duration_since(start));
            c.released = timed.then_some(now);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum WheelVerdict {
    Waiting,
    Clean,
    Mixed,
    Backstep,
}

#[derive(Default)]
pub(super) struct Stats {
    pub buttons: [Button; 5],
    pub up: u64,
    pub down: u64,
    pub reversals: u64,
    wheel: i32,
    // Inspect complete wheel detents, including high-resolution fractional events.
    recent: VecDeque<i8>,
    remainder: i32,
    pub tracing: bool,
    path_source: Option<usize>,
    pub path: VecDeque<(i64, i64)>,
    pub pos: (i64, i64),
    pub rate: rate::Rate,
    changed: bool,
}
impl Stats {
    pub fn wheel_verdict(&self) -> WheelVerdict {
        if self.recent.len() < 10 {
            return WheelVerdict::Waiting;
        }
        if self.recent.iter().all(|v| *v == self.recent[0]) {
            return WheelVerdict::Clean;
        }
        // A single short reversal between two runs is worth retesting.
        // Simply scrolling up and then down is not a fault.
        for i in 2..self.recent.len() - 2 {
            let v = self.recent[i];
            if [i - 2, i - 1, i + 1, i + 2].into_iter().all(|j| self.recent[j] == -v) {
                return WheelVerdict::Backstep;
            }
        }
        WheelVerdict::Mixed
    }

    pub fn toggle_path(&mut self) {
        self.tracing = !self.tracing;
        self.path_source = None;
        if self.tracing {
            self.path.clear();
            self.pos = (0, 0);
        }
    }

    pub(super) fn button_edges(&mut self, source: usize, now: Instant, timed: bool, flags: u16) {
        for (i, key) in self.buttons.iter_mut().enumerate() {
            let bits = (flags >> (2 * i)) & 3;
            if bits != 0 {
                key.edges(source, now, timed, bits);
                self.changed = true;
            }
        }
    }

    pub(super) fn packet(&mut self, source: usize, now: Instant, motion: (i32, i32), flags: u16, wheel: i16, precise: bool) {
        if flags & 0x400 != 0 && wheel != 0 {
            self.changed = true;
            let v = i32::from(wheel);
            if self.wheel * v < 0 {
                self.reversals += 1;
            }
            self.wheel = v;
            self.remainder += v;
            while self.remainder.abs() >= 120 {
                let sign = self.remainder.signum();
                self.recent.push_back(sign as i8);
                if self.recent.len() > 20 {
                    self.recent.pop_front();
                }
                self.remainder -= sign * 120;
            }
            if v > 0 {
                self.up += v as u64;
            } else {
                self.down += v.unsigned_abs() as u64;
            }
        }
        if motion == (0, 0) {
            return;
        }
        self.rate.motion(source, now, precise);
        if !self.tracing || *self.path_source.get_or_insert(source) != source {
            return;
        }
        self.changed = true;
        self.pos.0 += i64::from(motion.0);
        self.pos.1 += i64::from(motion.1);
        if self.path.is_empty() {
            self.path.push_back((0, 0));
        }
        self.path.push_back(self.pos);
        if self.path.len() > 4096 {
            self.path.pop_front();
        }
    }
    fn disconnected(&mut self, source: usize) {
        for key in &mut self.buttons {
            key.contacts.remove(&source);
        }
        if self.rate.source == Some(source) {
            self.rate.stop();
        }
        if self.path_source == Some(source) {
            self.tracing = false;
            self.path_source = None;
        }
    }

    pub fn pause(&mut self) {
        for key in &mut self.buttons {
            key.contacts.clear();
        }
        self.tracing = false;
        self.rate.stop();
        self.wheel = 0;
        self.remainder = 0;
    }
    pub fn tick(&mut self, now: Instant) -> bool {
        self.rate.tick(now) | std::mem::take(&mut self.changed) | self.buttons.iter().any(|b| b.held().is_some())
    }
}

pub(super) struct Mouse {
    pub stats: Stats,
    sources: Vec<Source>,
    next_source: usize,
    pub registered: bool,
    buffer: Vec<u64>,
}
impl Default for Mouse {
    fn default() -> Self {
        Self { stats: Stats::default(), sources: Vec::new(), next_source: 0, registered: false, buffer: vec![0; 1024] }
    }
}

fn register(hwnd: HWND, enable: bool) -> bool {
    let descriptor = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: 2,
        dwFlags: if enable { RIDEV_DEVNOTIFY } else { RIDEV_REMOVE },
        hwndTarget: if enable { hwnd } else { HWND::default() },
    };
    unsafe { RegisterRawInputDevices(&[descriptor], size_of::<RAWINPUTDEVICE>() as u32).is_ok() }
}

type Hardware = (u16, u16);

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum SourceId {
    Physical(Hardware, String),
    Raw(usize, Option<Hardware>),
}

struct Source {
    id: SourceId,
    token: usize,
    handles: Vec<usize>,
}

// Never merge two identical models just because their names or VID/PIDs match.
fn source_id(handle: usize, hw: Option<Hardware>, container: Option<String>) -> SourceId {
    if let (Some(hw), Some(container)) = (hw, container) {
        let guid = container.trim_matches(['{', '}']);
        if !guid.is_empty() && guid != "00000000-0000-0000-0000-000000000000" && !guid.eq_ignore_ascii_case("00000000-0000-0000-FFFF-FFFFFFFFFFFF") {
            return SourceId::Physical(hw, container);
        }
    }
    SourceId::Raw(handle, hw)
}

fn interface_path(handle: windows::Win32::Foundation::HANDLE) -> String {
    let mut name = [0u16; 1024];
    let mut len = name.len() as u32;
    let read = unsafe { GetRawInputDeviceInfoW(Some(handle), RIDI_DEVICENAME, Some(name.as_mut_ptr().cast()), &mut len) };
    if read == u32::MAX {
        return String::new();
    }
    crate::util::from_wide(&name)
}

fn hardware(path: &str) -> Option<Hardware> {
    let path = path.to_ascii_uppercase();
    let code = |tag: &str| u16::from_str_radix(path.split_once(tag)?.1.get(..4)?, 16).ok();
    Some((code("VID_")?, code("PID_")?))
}

fn group_sources(interfaces: impl IntoIterator<Item = (usize, Option<Hardware>, Option<String>)>) -> BTreeMap<SourceId, Vec<usize>> {
    use crate::drivers::via_dongle::{RX, WAVE};
    let mut grouped = BTreeMap::<SourceId, Vec<usize>>::new();
    for (handle, hw, container) in interfaces {
        // WAVE 75 exposes a mouse collection on both its cable and receiver.
        if matches!(hw, Some(WAVE | RX)) {
            continue;
        }
        grouped.entry(source_id(handle, hw, container)).or_default().push(handle);
    }
    grouped
}

impl Mouse {
    pub fn start(&mut self, hwnd: HWND) {
        self.registered = register(hwnd, true);
        self.refresh();
    }
    pub fn refresh(&mut self) {
        let size = size_of::<RAWINPUTDEVICELIST>() as u32;
        let mut n = 0;
        if unsafe { GetRawInputDeviceList(None, &mut n, size) } == u32::MAX || n > 4096 {
            return;
        }
        let mut list = vec![RAWINPUTDEVICELIST::default(); n as usize + 4];
        n = list.len() as u32;
        let used = unsafe { GetRawInputDeviceList(Some(list.as_mut_ptr()), &mut n, size) };
        if used == u32::MAX {
            return;
        }
        let interfaces = list.iter().take(used as usize).filter(|r| r.dwType == RIM_TYPEMOUSE).map(|r| {
            let path = interface_path(r.hDevice);
            let hw = hardware(&path);
            let container = hw.and_then(|_| crate::drivers::sdi::container_of_interface(&path));
            (r.hDevice.0 as usize, hw, container)
        });
        self.set_sources(interfaces);
    }

    fn set_sources(&mut self, interfaces: impl IntoIterator<Item = (usize, Option<Hardware>, Option<String>)>) {
        // A refresh can reorder devices or change a collection handle. Keep the
        // physical mouse's token and don't discard results on unrelated hotplug.
        let mut old = std::mem::take(&mut self.sources);
        for (id, handles) in group_sources(interfaces) {
            let token = if let Some(i) = old.iter().position(|s| s.id == id) {
                old.swap_remove(i).token
            } else {
                self.next_source += 1;
                self.next_source
            };
            self.sources.push(Source { id, handles, token });
        }
        for removed in old {
            self.stats.disconnected(removed.token);
        }
    }

    pub fn stop(&mut self) {
        if self.registered {
            register(HWND::default(), false);
            self.registered = false;
        }
        self.stats.pause();
    }
    fn receive(&mut self, r: RAWINPUT, now: Instant, precise: bool, buttons: bool) {
        if r.header.dwType != RIM_TYPEMOUSE.0 {
            return;
        }
        let handle = r.header.hDevice.0 as usize;
        let Some(mouse) = self.sources.iter().find(|s| s.handles.contains(&handle)) else { return };
        let m = unsafe { r.data.mouse };
        let info = unsafe { m.Anonymous.Anonymous };
        let absolute = m.usFlags.0 & 1 != 0;
        // Give both collections the same identity for click timing and the rate test.
        let source = mouse.token;
        // Don't count clicks on controls. Still accept releases over controls.
        let flags = if buttons { info.usButtonFlags } else { info.usButtonFlags & !1 };
        if flags & 0x3ff != 0 {
            self.stats.button_edges(source, now, precise && timing::stamp(now).is_some(), flags);
        }
        self.stats.packet(source, now, if absolute { (0, 0) } else { (m.lLastX, m.lLastY) }, flags, info.usButtonData as i16, precise);
    }
    pub fn input(&mut self, lp: LPARAM, buttons: bool) {
        if !self.registered {
            return;
        }
        let now = Instant::now();
        let header = size_of::<RAWINPUTHEADER>() as u32;
        let mut first = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        let got = unsafe { GetRawInputData(HRAWINPUT(lp.0 as *mut _), RID_INPUT, Some(std::ptr::addr_of_mut!(first).cast()), &mut size, header) };
        if got != size_of::<RAWINPUT>() as u32 {
            return;
        }
        // Buffered reports have no individual arrival times. Count clicks,
        // but do not use grouped events to diagnose very short repeats.
        if !self.stats.rate.running {
            self.receive(first, now, true, buttons);
            return;
        }
        // GetMessage already removed the first report. Drain the rest in an aligned
        // buffer. Limit each pass so a continuously moving mouse can't starve paint.
        let mut bytes = (self.buffer.len() * 8) as u32;
        let count = unsafe { GetRawInputBuffer(Some(self.buffer.as_mut_ptr().cast()), &mut bytes, header) };
        self.receive(first, now, count == 0, buttons);
        if count == u32::MAX {
            return;
        }
        let mut offset = 0usize;
        for _ in 0..count {
            let capacity = self.buffer.len() * 8;
            if offset + size_of::<RAWINPUTHEADER>() > capacity {
                break;
            }
            let ptr = unsafe { self.buffer.as_ptr().cast::<u8>().add(offset) };
            let h = unsafe { ptr.cast::<RAWINPUTHEADER>().read_unaligned() };
            let len = h.dwSize as usize;
            if len < size_of::<RAWINPUTHEADER>() || len > capacity - offset {
                break;
            }
            if len >= size_of::<RAWINPUT>() && h.dwType == RIM_TYPEMOUSE.0 {
                let r = unsafe { ptr.cast::<RAWINPUT>().read_unaligned() };
                self.receive(r, now, false, buttons);
            }
            offset += (len + size_of::<usize>() - 1) & !(size_of::<usize>() - 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn click_hold_repeat_and_wheel() {
        let mut a = Stats::default();
        let now = Instant::now();
        for i in 0..5 {
            let flag = 1 << (i * 2);
            a.button_edges(1, now + Duration::from_millis(0), true, flag);
            a.button_edges(1, now + Duration::from_millis(1), true, flag);
            a.button_edges(1, now + Duration::from_millis(2239), true, flag << 1);
            let b = &a.buttons[i];
            assert_eq!((b.count, b.quick.fast.count, b.duration.unwrap().as_millis()), (1, 0, 2239));
            a.button_edges(1, now + Duration::from_millis(2259), true, flag);
            let b = &a.buttons[i];
            assert_eq!((b.count, b.quick.fast.count, b.gap.map(|d| d.as_millis())), (2, 1, Some(20)));
        }
        for d in [60, 60, -120, 120] {
            a.packet(1, now, (0, 0), 0x400, d, true);
        }
        assert_eq!((a.up, a.down, a.reversals), (240, 120, 2));
        a.pause();
        assert!(a.buttons.iter().all(|b| b.held().is_none()));
    }
    #[test]
    fn a_normal_click_preserves_the_last_short_gap() {
        let now = Instant::now();
        let mut b = Button::default();
        for ms in [50, 58, 110, 122, 500] {
            b.edges(1, now + Duration::from_millis(ms), true, 3);
        }
        assert_eq!(b.gap.map(|d| d.as_millis()), Some(378));
        assert_eq!((b.quick.fast.count, b.quick.fast.last.as_millis()), (2, 12));
    }
    #[test]
    fn clicks_are_per_mouse_and_button_even_when_both_are_held() {
        let now = Instant::now();
        let mut a = Stats::default();
        a.button_edges(1, now + Duration::from_millis(1), true, 0x05);
        a.button_edges(1, now + Duration::from_millis(10), true, 0x0a);
        a.button_edges(2, now + Duration::from_millis(11), true, 0x01);
        a.button_edges(1, now + Duration::from_millis(12), true, 0x01);
        a.button_edges(1, now + Duration::from_millis(31), true, 0x04);
        let [left, right, ..] = &a.buttons;
        assert_eq!((left.count, left.quick.suspect.count, left.gap.map(|d| d.as_millis())), (3, 1, Some(2)));
        assert_eq!((right.count, right.quick.fast.count, right.gap.map(|d| d.as_millis())), (2, 0, Some(21)));
        a.button_edges(1, now + Duration::from_millis(50), true, 0x02);
        assert!(a.buttons[0].held().is_some());
        a.button_edges(2, now + Duration::from_millis(51), true, 0x02);
        assert!(a.buttons[0].held().is_none());
    }
    #[test]
    fn missing_timestamps_and_lost_focus_do_not_create_repeats() {
        let now = Instant::now();
        let mut a = Stats::default();
        a.button_edges(1, now + Duration::from_millis(1), true, 3);
        a.button_edges(1, now + Duration::from_millis(5), false, 3);
        a.button_edges(1, now + Duration::from_millis(12), true, 3);
        a.pause();
        a.button_edges(1, now + Duration::from_millis(13), true, 1);
        assert_eq!((a.buttons[0].count, a.buttons[0].quick.fast.count, a.buttons[0].gap.map(|d| d.as_millis())), (4, 0, None));
        a.button_edges(1, now + Duration::from_millis(40), true, 2);
        a.button_edges(1, now + Duration::from_millis(48), true, 1);
        assert_eq!((a.buttons[0].quick.fast.count, a.buttons[0].gap.map(|d| d.as_millis())), (1, Some(8)));
    }
    #[test]
    fn path_is_opt_in_and_stop_freezes_until_restart() {
        let mut a = Stats::default();
        let now = Instant::now();
        a.packet(1, now, (3, 4), 0, 0, true);
        assert!(a.path.is_empty() && !a.tick(now));
        a.toggle_path();
        a.packet(1, now, (3, 4), 0, 0, true);
        a.toggle_path();
        a.packet(1, now, (3, 4), 0, 0, true);
        assert_eq!(a.pos, (3, 4));
        assert_eq!(a.path.len(), 2);
        a.toggle_path();
        assert_eq!(a.pos, (0, 0));
        assert!(a.path.is_empty());
        a.pause();
        assert!(!a.tracing);
    }
    #[test]
    fn rate_window_timing_and_bursts() {
        let now = Instant::now();
        let mut a = Stats::default();
        a.rate.toggle();
        a.toggle_path();
        for i in 1..=8000 {
            a.packet(1, now + Duration::from_micros(i * 125), (1, 0), 0, 0, true);
        }
        a.tick(now + Duration::from_secs(1));
        assert_eq!(a.rate.hz, 8000);
        assert_eq!(a.rate.timing, Some((0.125, 0.)));
        assert_eq!(a.path.len(), 4096);
        a.tick(now + Duration::from_secs(2));
        assert_eq!(a.rate.hz, 0);
        assert!(a.rate.timing.is_none());
        for _ in 0..12 {
            a.packet(1, now + Duration::from_secs(3), (1, 0), 0, 0, false);
        }
        a.tick(now + Duration::from_secs(3));
        assert_eq!(a.rate.hz, 12);
        assert!(a.rate.timing.is_none());
    }
    #[test]
    fn wave_is_excluded_and_both_viper_interfaces_share_one_test() {
        let viper = hardware("hid#vid_1532&pid_00a6&mi_01&col02");
        assert_eq!(viper, Some(VIPER_V2_PRO_RECEIVER));
        let mut m = Mouse::default();
        let wired = (1, Some((0x36b0, 0x3009)), None);
        let dongle = (3, Some((0x36b0, 0x3002)), None);
        let other = (4, Some((0x372e, 0x1026)), None);
        let v1 = (2, viper, Some("viper".to_owned()));
        let v2 = (5, viper, Some("viper".to_owned()));
        m.set_sources([wired, v1.clone(), dongle, other.clone(), v2.clone()]);
        assert_eq!(m.sources.len(), 2);
        let send = |m: &mut Mouse, h: usize| {
            let mut r = RAWINPUT::default();
            r.header.hDevice.0 = h as *mut _;
            r.data.mouse = RAWMOUSE { lLastX: 1, ..Default::default() };
            m.receive(r, Instant::now(), true, true);
        };
        m.stats.toggle_path();
        send(&mut m, 1);
        send(&mut m, 3);
        assert_eq!(m.stats.pos, (0, 0));
        m.stats.rate.toggle();
        for h in [1, 2, 3, 4, 5] {
            send(&mut m, h);
        }
        assert_eq!(m.stats.pos, (2, 0));
        assert!(m.stats.rate.running);
        let now = Instant::now();
        m.stats.button_edges(m.stats.rate.source.unwrap(), now, true, 1);
        m.set_sources([v2.clone(), v1.clone()]);
        send(&mut m, 5);
        assert!(m.stats.rate.running && m.stats.tracing);
        assert_eq!(m.stats.pos, (3, 0));
        m.set_sources([other]);
        assert!(!m.stats.rate.running && !m.stats.tracing);
        assert_eq!(m.stats.buttons[0].count, 1);
        assert_eq!(m.stats.buttons[0].held(), None);
        assert_eq!(m.stats.pos, (3, 0));
        m.stats.toggle_path();
        send(&mut m, 4);
        assert_eq!(m.stats.pos, (1, 0));
    }
    #[test]
    fn identical_models_without_a_shared_container_remain_separate() {
        let hw = Some(VIPER_V2_PRO_RECEIVER);
        let sources = group_sources([(1, hw, Some("a".into())), (2, hw, Some("b".into())), (3, hw, None), (4, hw, None)]);
        assert_eq!(sources.len(), 4);
    }
    #[test]
    fn path_and_rate_bind_independently_on_first_motion() {
        let mut a = Stats::default();
        let now = Instant::now();
        a.toggle_path();
        a.packet(1, now, (0, 0), 0x400, 120, true);
        a.packet(2, now, (3, 4), 0, 0, true);
        a.rate.toggle();
        a.packet(1, now, (10, 10), 0, 0, true);
        a.packet(2, now, (1, 2), 0, 0, true);
        a.tick(now);
        assert_eq!(a.rate.hz, 1);
        assert_eq!(a.pos, (4, 6));
        assert_eq!(a.up, 120);
        a.disconnected(1);
        assert!(!a.rate.running && a.tracing);
        assert_eq!(a.rate.hz, 1);
        a.toggle_path();
        a.toggle_path();
        a.packet(3, now, (5, 6), 0, 0, true);
        assert_eq!(a.pos, (5, 6));
    }
    #[test]
    fn wheel_checks_recent_full_steps_and_distinguishes_turns() {
        let mut a = Stats::default();
        let now = Instant::now();
        for _ in 0..19 {
            a.packet(1, now, (0, 0), 0x400, 60, true);
        }
        assert_eq!(a.wheel_verdict(), WheelVerdict::Waiting);
        a.packet(1, now, (0, 0), 0x400, 60, true);
        assert_eq!(a.wheel_verdict(), WheelVerdict::Clean);
        a.packet(1, now, (0, 0), 0x400, -120, true);
        assert_eq!(a.wheel_verdict(), WheelVerdict::Mixed);
        for _ in 0..2 {
            a.packet(1, now, (0, 0), 0x400, 120, true);
        }
        assert_eq!(a.wheel_verdict(), WheelVerdict::Backstep);
        for _ in 0..20 {
            a.packet(1, now, (0, 0), 0x400, -120, true);
        }
        assert_eq!(a.wheel_verdict(), WheelVerdict::Clean);
    }
}
