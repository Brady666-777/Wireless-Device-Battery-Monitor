//! MCHOSE BY wireless settings (protocol reference: kuz-1/mchosebar, Sources/Core).
//! The receiver PID alone is not a keyboard model. Re-identify it before each operation.
use super::*;
use crate::drivers::via_dongle::WaveSession;

pub const HW: (u16, u16) = (0x41e4, 0x2001);
const MODEL: [u8; 6] = [3, 0, 0, 0, 3, 0x35];
const READ: u8 = 0x44;
const WRITE: u8 = 0x04;
type Block = [u8; 128];
const CHUNK: usize = 14;
const COUNT: usize = 128usize.div_ceil(CHUNK);

pub(super) fn lock() -> Option<WaveSession> {
    WaveSession::named(windows::core::w!("Local\\BatteryHub.G75.2001"), 3500)
}

pub const WIRED: (u16, u16) = (0x258a, 0x010c);

// This generic product ID is shared. Only recognise the collection layout from
// the USB report. No wireless battery, feature writes or model-specific commands.
fn wired_layout(colls: &[HidColl]) -> bool {
    let has = |iface, page, usage, input, feature| {
        colls.iter().any(|c| (c.vid, c.pid) == WIRED && (c.iface, c.page(), c.usage(), c.in_len(), c.feat_len()) == (iface, page, usage, input, feature))
    };
    has(0, 1, 6, 9, 0) && has(1, 1, 6, 16, 0) && has(1, 0xff00, 1, 8, 520) && has(1, 0xff00, 1, 0, 6) && has(1, 0xff00, 1, 4, 0)
}

pub(super) fn discover_usb(ctx: &mut PollContext) {
    if ctx.is_claimed(WIRED.0, WIRED.1) || !wired_layout(&ctx.colls) {
        return;
    }
    let Some(c) = ctx.colls.iter().find(|c| (c.vid, c.pid) == WIRED && c.feat_len() == 520) else { return };
    let product = hid::product_string(c);
    let name = product.trim();
    if !name.eq_ignore_ascii_case("Gaming Keyboard") && !name.to_ascii_lowercase().contains("g75") {
        return;
    }
    ctx.add(
        DeviceStatus {
            key: "keyboard:258a:010c".into(),
            name: name.into(),
            via: "USB cable".into(),
            level_text: "USB".into(),
            hw: Some(WIRED),
            kind: DeviceKind::Keyboard,
            ..Default::default()
        },
        WIRED.0,
        WIRED.1,
    );
}

pub fn wired(status: &DeviceStatus) -> bool {
    status.key == "keyboard:258a:010c" && status.hw == Some(WIRED) && status.kind == DeviceKind::Keyboard
}

pub fn supported(status: &DeviceStatus) -> bool {
    status.kind == DeviceKind::Keyboard
        && status.hw == Some(HW)
        && status.key.eq_ignore_ascii_case("aula:41e4:2001")
        && status.name.eq_ignore_ascii_case("MCHOSE G75 PRO V2")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub rate: u8,
    pub latency: bool,
    pub win_lock: Option<bool>,
    pub sleep: u8,
}

#[derive(Clone, Copy)]
pub enum Edit {
    Rate(u8),
    Latency(bool),
    WinLock(bool),
    Sleep(u8),
}

fn parse(data: &Block) -> Option<Settings> {
    if !matches!(data[1], 1..=3) || !matches!(data[3], 0 | 2) || data[15] > 1 || data[24] > 40 || !matches!(data[27], 0 | 2) {
        return None;
    }
    Some(Settings { rate: data[1], latency: data[3] == 0, win_lock: (data[27] == 0).then_some(data[15] == 1), sleep: data[24] })
}

fn change(data: &mut Block, edit: Edit) -> Option<Settings> {
    let before = parse(data)?;
    match edit {
        Edit::Rate(v) => data[1] = v,
        Edit::Latency(on) => data[3] = if on { 0 } else { 2 },
        Edit::WinLock(on) if before.win_lock.is_some() => data[15] = u8::from(on),
        Edit::WinLock(_) => return None,
        Edit::Sleep(v) => data[24] = v,
    }
    parse(data)
}

fn packet(data: &Block, index: usize) -> [u8; LEN] {
    let mut p = frame(WRITE, COUNT as u8);
    let slice = &data[index * CHUNK..data.len().min((index + 1) * CHUNK)];
    p[3] = index as u8;
    p[4] = slice.len() as u8;
    p[5..5 + slice.len()].copy_from_slice(slice);
    p[19] = sum(&p[..19]);
    p
}

fn valid(r: &[u8], cmd: u8) -> bool {
    r.len() == LEN && r.starts_with(&[REPORT, cmd]) && r[19] == sum(&r[..19])
}

#[derive(Default)]
struct Parts {
    received: [bool; COUNT],
    bytes: Vec<u8>,
}

impl Parts {
    fn push(&mut self, r: &[u8]) -> Option<Block> {
        if !valid(r, READ) || r[2] != COUNT as u8 {
            return None;
        }
        let i = usize::from(r[3]);
        let n = usize::from(r[4]);
        if i >= COUNT || n != CHUNK.min(128 - i * CHUNK) {
            return None;
        }
        self.bytes.resize(128, 0);
        self.bytes[i * CHUNK..i * CHUNK + n].copy_from_slice(&r[5..5 + n]);
        self.received[i] = true;
        if !self.received.iter().all(|v| *v) {
            return None;
        }
        self.bytes.as_slice().try_into().ok()
    }
}

fn read(d: &HidDev) -> Option<Block> {
    for _ in 0..2 {
        let mut parts = Parts::default();
        d.flush();
        if !d.write(&frame(READ, 1)) {
            return None;
        }
        let end = Deadline::in_ms(850);
        while !end.passed() {
            let Some(r) = d.read(end.left_ms().max(1)) else { break };
            if let Some(data) = parts.push(&r) {
                return Some(data);
            }
        }
    }
    None
}

pub fn configure(edit: Option<Edit>) -> Option<Settings> {
    let _guard = lock()?;
    let devices = hid::enum_hid();
    let mut found = devices.iter().filter(|c| (c.vid, c.pid) == HW && (c.iface, c.page(), c.usage(), c.in_len(), c.out_len()) == (1, 0xff02, 2, 20, 20));
    let c = found.next()?;
    if found.next().is_some() || !hid::product_string(c).trim().eq_ignore_ascii_case("MCHOSE 2.4G Wireless") {
        return None;
    }
    let d = HidDev::open(c)?;
    if d.ask(&frame(CMD_IDENTITY, 1), 500, decode_model)? != MODEL {
        return None;
    }
    let mut data = read(&d)?;
    let before = parse(&data)?;
    let Some(edit) = edit else { return Some(before) };
    let expected = change(&mut data, edit)?;
    if expected == before {
        return Some(before);
    }
    for i in 0..COUNT {
        let p = packet(&data, i);
        d.ask(&p, 1200, |r| (valid(r, WRITE) && r[3] == i as u8).then_some(()))?;
    }
    std::thread::sleep(Duration::from_millis(150));
    let after = parse(&read(&d)?)?;
    (after == expected).then_some(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn usb_detection_requires_the_keyboard_and_both_vendor_reports() {
        let mut c: Vec<_> = [(0, 1, 6, 9, 0), (1, 1, 6, 16, 0), (1, 0xff00, 1, 8, 520), (1, 0xff00, 1, 0, 6), (1, 0xff00, 1, 4, 0)]
            .into_iter()
            .map(|(iface, usage_page, usage_id, input_len, feature_len)| HidColl {
                vid: WIRED.0,
                pid: WIRED.1,
                iface,
                usage_page,
                usage_id,
                input_len,
                feature_len,
                ..Default::default()
            })
            .collect();
        assert!(wired_layout(&c));
        c[2].feature_len = 65;
        assert!(!wired_layout(&c));
    }

    #[test]
    fn g75_rejects_generic_keyboard_and_other_paired_models() {
        let mut s = DeviceStatus {
            kind: DeviceKind::Keyboard,
            key: "aula:41e4:2001".into(),
            hw: Some(HW),
            name: "MCHOSE wireless keyboard".into(),
            ..Default::default()
        };
        assert!(!supported(&s));
        s.name = name("MCHOSE 2.4G Wireless", HW, Some(MODEL));
        assert!(supported(&s));
        s.hw = Some((0x258a, 0x010c));
        assert!(!supported(&s));
    }
    #[test]
    fn g75_assembly_requires_all_packets_and_valid_checksums() {
        let data = std::array::from_fn(|i| i as u8);
        let mut parts = Parts::default();
        for i in (0..COUNT).rev() {
            let mut r = packet(&data, i);
            assert!(parts.push(&r).is_none());
            r[1] = READ;
            assert!(parts.push(&r).is_none());
            r[19] = sum(&r[..19]);
            assert_eq!(parts.push(&r), (i == 0).then_some(data));
        }
    }
    #[test]
    fn g75_changes_only_requested_byte() {
        let mut data = [0; 128];
        data[1] = 3;
        data[67] = 0xaa;
        assert!(change(&mut data, Edit::Latency(false)).is_some());
        assert_eq!(data[3], 2);
        assert!(change(&mut data, Edit::Sleep(40)).is_some());
        assert!(change(&mut data, Edit::WinLock(true)).is_some());
        assert_eq!(data[67], 0xaa);
        data[27] = 2;
        assert!(change(&mut data, Edit::WinLock(false)).is_none());
        assert!(change(&mut data, Edit::Sleep(41)).is_none());
    }
}
