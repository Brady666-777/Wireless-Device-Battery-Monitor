//! PMO Wave 75. USB definition: https://wiki.wobkey.com/en/products/pmokey-wave-75/driver-firmware
//! VIA command layout: QMK quantum/via.h and via.c. The shared receiver is never a VIA write target.
use crate::drivers::{sdi, via_dongle};
use crate::hid::{self, HidColl, HidDev};
use std::fmt::Write as _;

pub(super) use via_dongle::{RX, WAVE};
use via_dongle::{wave_cable as cable, wave_name as named};
pub const POSITIONS: [&[u8]; 6] = [
    &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 46, 31],
    &[16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 47],
    &[32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 62],
    &[48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 61, 63],
    &[64, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 77, 78],
    &[80, 81, 82, 85, 89, 90, 93, 94, 95],
];
pub const SLOTS: usize = 96;
/// The keyboard's own key codes from 0x7E00 on, as its VIA definition names them.
const CUSTOM: [&str; 20] = [
    "2.4G", "BLE1", "BLE2", "BLE3", "USB", "BAT", "WLO", "SIX_N", "TEST", "LG_TOG", "LG_MO", "LG_RM", "LG_HUI", "LG_HUD", "LG_SAI", "LG_SAD", "LG_VAI",
    "LG_VAD", "LG_SPI", "LG_SPD",
];
pub fn custom(code: u16) -> Option<&'static str> {
    CUSTOM.get(usize::from(code.checked_sub(0x7e00)?)).copied()
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Light {
    pub brightness: u8,
    pub effect: u8,
    pub speed: u8,
    pub hue: u8,
    pub saturation: u8,
}
impl Light {
    pub fn colorable(self, zone: usize) -> bool {
        match zone {
            0 => !matches!(self.effect, 0 | 1 | 3 | 6),
            1 => !matches!(self.effect, 0 | 24 | 28 | 29 | 32),
            _ => false,
        }
    }
    pub fn valid(self, zone: usize) -> bool {
        self.brightness <= 160
            && match zone {
                0 => self.effect <= 6 && self.speed <= 4,
                1 => self.effect <= 45,
                _ => false,
            }
    }
    fn fields(self) -> [(u8, u8); 4] {
        [(self.brightness, 0), (self.effect, 0), (self.speed, 0), (self.hue, self.saturation)]
    }

    pub(super) fn confirmed_from(self, before: Self, actual: Self) -> bool {
        self != before && (0..4).all(|i| self.fields()[i] == before.fields()[i] || self.fields()[i] == actual.fields()[i])
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Via {
    pub version: u16,
    pub layers: u8,
    pub layer: u8,
    pub keys: Option<[u16; SLOTS]>,
    pub lights: [Option<Light>; 2],
}
#[derive(Default, Clone)]
pub struct Report {
    pub summary: String,
    pub diagnostics: String,
    pub via: Option<Via>,
    // Identity is local only. It is deliberately absent from diagnostics.
    pub(super) path: String,
    pub receiver: bool,
    pub hub: bool,
    pub wave: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Read(u8),
    /// Read one previously identified zone after a failed change. No SET commands.
    ReadLight(usize),
    Light(usize, Light),
    Key { slot: u8, from: u16, to: u16 },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Changed,
    NoReply,
    Unconfirmed,
}
type Result<T> = std::result::Result<T, Error>;

pub fn basic(code: u16) -> bool {
    matches!(code,4..=0x52|0xe0..=0xe7)
}
/// Key combinations as one key code: Ctrl, Shift, Alt and Win are 0x100, 0x200, 0x400 and 0x800.
const COMBINATIONS: [u16; 8] = [0x0104, 0x0106, 0x0119, 0x011b, 0x011c, 0x011d, 0x080f, 0x0a16];
/// Whether a key can be given this function, and back again: codes QMK defines since VIA v12 for
/// every keyboard, layers this keyboard has, and what its own definition lists. No boot loader, no
/// resets, no macros (their contents are not known here).
/// https://github.com/qmk/qmk_firmware/blob/master/quantum/keycodes.h
pub fn offered(code: u16, via: &Via) -> bool {
    match code {
        0 | 1 | 4..=0x73 | 0xe0..=0xe7 => true,
        // System sleep, media, browser and screen brightness; mouse buttons and wheel.
        0xa6 | 0xa8..=0xaf | 0xb2 | 0xb5..=0xb7 | 0xb9 | 0xbd | 0xbe | 0xd1 | 0xd2 | 0xd9 | 0xda => true,
        // TO, MO, DF, TG, OSL and TT.
        0x5200..=0x529f | 0x52c0..=0x52df => code & 0x1f < u16::from(via.layers),
        // "qmk_lighting" of the definition. Later firmware moved these codes.
        0x7820..=0x782a => via.version == 12,
        _ => COMBINATIONS.contains(&code) || custom(code).is_some(),
    }
}
pub fn editable(slot: u8) -> bool {
    POSITIONS.iter().any(|row| row.contains(&slot)) && !matches!(slot, 0 | 31 | 90)
}

trait Wire {
    fn ask(&self, req: &[u8], echo: usize) -> Result<Vec<u8>>;
}
impl Wire for HidDev {
    fn ask(&self, req: &[u8], echo: usize) -> Result<Vec<u8>> {
        let len = self.coll().out_len() as usize;
        let mut data = vec![0; len];
        data[1..1 + req.len()].copy_from_slice(req);
        self.ask(&data, 350, |r| {
            if r.first() == Some(&0xff) {
                Some(Err(Error::NoReply))
            } else if r.len() >= 32 && r.starts_with(&req[..echo]) {
                Some(Ok(r.to_vec()))
            } else {
                None
            }
        })
        .unwrap_or(Err(Error::NoReply))
    }
}
fn light_field(w: &impl Wire, zone: usize, id: u8) -> Option<(u8, u8)> {
    let reply = w.ask(&[8, 2 + zone as u8, id], 3).ok()?;
    Some((reply[3], if id == 4 { reply[4] } else { 0 }))
}

fn read_light(w: &impl Wire, zone: usize) -> Option<Light> {
    let get = |id| light_field(w, zone, id).or_else(|| light_field(w, zone, id));
    let effect = get(2)?.0;
    let brightness = get(1)?.0;
    let speed = get(3)?.0;
    let (hue, saturation) = get(4)?;
    let l = Light { effect, brightness, speed, hue, saturation };
    (l.valid(zone) && l.fields() != [(0, 0); 4]).then_some(l)
}
fn read_key(w: &impl Wire, layer: u8, slot: u8) -> Result<u16> {
    let data = w.ask(&[4, layer, slot / 16, slot % 16], 4)?;
    Ok(u16::from_be_bytes([data[4], data[5]]))
}
fn read_keys(w: &impl Wire, layer: u8) -> Option<[u16; SLOTS]> {
    // Seven electrical rows. The six visible rows have gaps and two non-linear nav keys.
    let mut keys = [0; SLOTS];
    for (i, chunk) in keys.chunks_mut(12).enumerate() {
        let [hi, lo] = ((layer as u16 * 7 * 16 + i as u16 * 12) * 2).to_be_bytes();
        let data = w.ask(&[0x12, hi, lo, 24], 4).ok()?;
        for (v, b) in chunk.iter_mut().zip(data[4..28].chunks_exact(2)) {
            *v = u16::from_be_bytes([b[0], b[1]]);
        }
    }
    // Cross-check the matrix against direct position reads before exposing edits.
    for slot in [0, 17, 61, 85] {
        if read_key(w, layer, slot).ok()? != keys[slot as usize] {
            return None;
        }
    }
    keys.iter().any(|k| basic(*k)).then_some(keys)
}
fn identity(w: &impl Wire, layer: u8) -> Result<(u16, u8)> {
    let v = w.ask(&[1], 1)?;
    let version = u16::from_be_bytes([v[1], v[2]]);
    if !(12..=13).contains(&version) {
        return Err(Error::NoReply);
    }
    let layers = w.ask(&[0x11], 1)?[1];
    if !(1..=16).contains(&layers) || layer >= layers {
        return Err(Error::Changed);
    }
    Ok((version, layers))
}
fn probe(w: &impl Wire, layer: u8) -> Result<Via> {
    let (version, layers) = identity(w, layer)?;
    Ok(Via { version, layers, layer, keys: read_keys(w, layer), lights: [read_light(w, 0), read_light(w, 1)] })
}

// Each zone has a different VIA channel. A slider must never send an effect,
// colour or brightness to the other channel, even if a report was lost.
fn change_light(w: &impl Wire, old: &Via, zone: usize, want: Light) -> Result<Via> {
    let before = old.lights.get(zone).copied().flatten().ok_or(Error::Changed)?;
    if !want.valid(zone) || (!want.colorable(zone) && want.fields()[3] != before.fields()[3]) || identity(w, old.layer)? != (old.version, old.layers) {
        return Err(Error::Changed);
    }
    let changed = [1usize, 0, 2, 3].into_iter().filter(|&i| before.fields()[i] != want.fields()[i]);
    // Validate the active effect and every field about to be written. Other
    // fields (e.g. the colour of an animated effect) can change independently.
    for i in std::iter::once(1).chain(changed.clone().filter(|&i| i != 1)) {
        let get = || light_field(w, zone, i as u8 + 1);
        if get().or_else(get).ok_or(Error::NoReply)? != before.fields()[i] {
            return Err(Error::Changed);
        }
    }
    for i in changed {
        let id = i as u8 + 1;
        let (a, b) = want.fields()[i];
        let cmd = [7, 2 + zone as u8, id, a, b];
        // A missing SET echo does not mean the write was lost. Never resend it.
        let _ = w.ask(&cmd[..if id == 4 { 5 } else { 4 }], 3);
        let confirmed = || light_field(w, zone, id) == Some((a, b));
        if ![0, 35, 90].into_iter().any(|delay| {
            std::thread::sleep(std::time::Duration::from_millis(delay));
            confirmed()
        }) {
            return Err(Error::Unconfirmed);
        }
    }
    // Preview only, no EEPROM save. Keep the last confirmed map and other zone.
    let mut via = old.clone();
    via.lights[zone] = Some(want);
    Ok(via)
}
fn change(w: &impl Wire, old: &Via, op: Change) -> Result<Via> {
    if let Change::ReadLight(zone) = op {
        if old.lights.get(zone).is_none_or(Option::is_none) || identity(w, old.layer)? != (old.version, old.layers) {
            return Err(Error::Changed);
        }
        let mut via = old.clone();
        via.lights[zone] = Some(read_light(w, zone).ok_or(Error::NoReply)?);
        return Ok(via);
    }
    if let Change::Light(zone, want) = op {
        return change_light(w, old, zone, want);
    }
    let mut via = probe(w, old.layer)?;
    if via.version != old.version || via.layers != old.layers {
        return Err(Error::Changed);
    }
    match op {
        Change::Read(_) | Change::ReadLight(_) | Change::Light(..) => return Err(Error::Changed),
        Change::Key { slot, from, to } => {
            if !editable(slot)
                || !offered(from, &via)
                || !offered(to, &via)
                || from == to
                || via.keys != old.keys
                || via.keys.as_ref().map(|k| k[slot as usize]) != Some(from)
                || read_key(w, via.layer, slot)? != from
            {
                return Err(Error::Changed);
            }
            let [hi, lo] = to.to_be_bytes();
            let _ = w.ask(&[5, via.layer, slot / 16, slot % 16, hi, lo], 6);
            if read_key(w, via.layer, slot) != Ok(to) {
                return Err(Error::Unconfirmed);
            }
            via.keys.as_mut().unwrap()[slot as usize] = to;
        }
    }
    Ok(via)
}

fn inventory(all: &[HidColl], scope: Option<(u16, u16)>, name: impl Fn(&HidColl) -> String, container: impl Fn(&str) -> Option<String>) -> Report {
    let mut groups = std::collections::BTreeMap::<_, Vec<_>>::new();
    let mut report = Report { diagnostics: "BatteryHub / keyboard v1\r\n".into(), ..Default::default() };
    for c in all {
        if scope.is_some_and(|h| h != (c.vid, c.pid)) {
            continue;
        }
        groups.entry((c.vid, c.pid, container(&c.path))).or_default().push(c);
    }
    let mut best = 0;
    for ((v, p, _), cs) in groups {
        let Some(first) = cs.iter().find(|c| c.page() == 1 && c.usage() == 6) else { continue };
        let title = name(first).chars().filter(|x| !x.is_control()).take(65).collect::<String>();
        let label = format!("{title}  ·  {v:04X}:{p:04X}");
        let mouse = cs.iter().any(|c| c.page() == 1 && c.usage() == 2);
        let priority = if (v, p) == WAVE && named(&title) {
            5
        } else if (v, p) == RX {
            4
        } else if title.to_ascii_lowercase().contains("keyboard") {
            3
        } else if !mouse {
            2
        } else {
            1
        };
        if priority > best && (priority > 1 || scope.is_some()) {
            best = priority;
            report.summary = label.clone();
        }
        let _ = write!(report.diagnostics, "{label}\r\n");
        for c in cs {
            let _ = write!(
                report.diagnostics,
                "  IF {} {:04X}:{:04X} in={} out={} feature={}\r\n",
                c.iface,
                c.page(),
                c.usage(),
                c.in_len(),
                c.out_len(),
                c.feat_len()
            );
        }
    }
    report
}

pub fn run(scope: Option<(u16, u16)>, allow_wave: bool, previous: &Report, op: Change) -> Result<Report> {
    let all = hid::enum_hid();
    let mut r = inventory(&all, scope, hid::product_string, sdi::container_of_interface);
    let reading = matches!(op, Change::Read(_));
    if !allow_wave {
        return if reading { Ok(r) } else { Err(Error::Changed) };
    }
    let mut list = all.iter().filter(|c| cable(c) && scope.is_none_or(|id| id == WAVE));
    let Some(c) = list.next() else {
        if !reading {
            return Err(Error::Changed);
        }
        let mut rx =
            all.iter().filter(|c| (c.vid, c.pid) == RX && c.page() == 0xff60 && c.usage() == 0x61 && c.iface == 1 && c.out_len() == 33 && c.in_len() == 33);
        if let Some(c) = rx.next()
            && rx.next().is_none()
            && scope.is_none_or(|id| id == RX)
        {
            r.receiver = true;
            if let Some((battery, Some(0x3009))) = HidDev::open(c).and_then(|d| via_dongle::pmo_query(&d)) {
                r.wave = true;
                r.hub = true;
                r.summary = format!("PMO Wave 75  ·  2.4 GHz  ·  {battery}%");
                let _ = write!(r.diagnostics, "PMO HUB / 36B0:3002 / paired 3009 / {battery}%\r\n");
            }
        }
        return Ok(r);
    };
    let product = hid::product_string(c);
    let _ = write!(r.diagnostics, "Wave USB candidate IF {} FF60:0061 report={} name_match={}\r\n", c.iface, c.out_len(), named(&product));
    if list.next().is_some() || !named(&product) {
        r.diagnostics.push_str("USB 3009 ambiguous or product name mismatch. VIA disabled.\r\n");
        return if reading { Ok(r) } else { Err(Error::Changed) };
    }
    r.wave = true;
    r.summary = format!("{product}  ·  USB  ·  36B0:3009");
    r.path = c.path.clone();
    if !reading && previous.path != r.path {
        return Err(Error::Changed);
    }
    let _session = via_dongle::WaveSession::acquire(3000).ok_or(Error::NoReply)?;
    let Some(d) = HidDev::open(c) else {
        r.diagnostics.push_str("USB HID open failed. Close other configurators.\r\n");
        return if reading { Ok(r) } else { Err(Error::NoReply) };
    };
    let via = match op {
        Change::Read(layer) => match probe(&d, layer) {
            Ok(state) => state,
            Err(_) if layer == 0 => {
                r.diagnostics.push_str("VIA v12/v13 not confirmed.\r\n");
                if c.out_len() == 65
                    && let Some((battery, _)) = via_dongle::pmo_query(&d)
                {
                    r.hub = true;
                    r.summary = format!("{product}  ·  USB  ·  PMO HUB  ·  {battery}%");
                    let _ = write!(r.diagnostics, "PMO HUB / {battery}%\r\n");
                }
                return Ok(r);
            }
            Err(e) => return Err(e),
        },
        _ => change(&d, previous.via.as_ref().ok_or(Error::Changed)?, op)?,
    };
    let _ = write!(
        r.diagnostics,
        "VIA v{} / layers={} / L{} / map={} / logo={} / matrix={}\r\n",
        via.version,
        via.layers,
        via.layer,
        via.keys.is_some(),
        via.lights[0].is_some(),
        via.lights[1].is_some()
    );
    r.summary = format!("{product}  ·  USB  ·  VIA v{}  ·  36B0:3009", via.version);
    r.via = Some(via);
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    struct Fake {
        mem: RefCell<[u8; 448]>,
        light: RefCell<[[u8; 5]; 2]>,
        writes: RefCell<Vec<Vec<u8>>>,
        lost: Cell<bool>,
        version: Cell<u8>,
    }
    impl Default for Fake {
        fn default() -> Self {
            let mut map = [0; 448];
            for i in (1..448).step_by(2) {
                map[i] = if i < 224 { 4 } else { 6 };
            }
            Self {
                mem: RefCell::new(map),
                light: RefCell::new([[60, 4, 3, 64, 255], [80, 5, 96, 128, 255]]),
                writes: RefCell::default(),
                lost: Cell::default(),
                version: Cell::new(12),
            }
        }
    }
    impl Wire for Fake {
        fn ask(&self, req: &[u8], echo: usize) -> Result<Vec<u8>> {
            let mut reply = vec![0; 32];
            reply[..req.len()].copy_from_slice(req);
            match req {
                [1] => reply[2] = self.version.get(),
                [17] => reply[1] = 2,
                [18, h, l, 24] => {
                    let i = u16::from_be_bytes([*h, *l]) as usize;
                    reply[4..28].copy_from_slice(&self.mem.borrow()[i..i + 24]);
                }
                [cmd @ (4 | 5), layer, row, col, ..] => {
                    let i = (*layer as usize * 112 + *row as usize * 16 + *col as usize) * 2;
                    if *cmd == 5 {
                        self.writes.borrow_mut().push(req.to_vec());
                        if !self.lost.get() {
                            self.mem.borrow_mut()[i..i + 2].copy_from_slice(&req[4..6]);
                        }
                    } else {
                        reply[4..6].copy_from_slice(&self.mem.borrow()[i..i + 2]);
                    }
                }
                [cmd @ (7 | 8), ch, key, ..] => {
                    let mut all = self.light.borrow_mut();
                    let l = &mut all[(*ch - 2) as usize];
                    let a = (*key - 1) as usize;
                    let len = if *key == 4 { 2 } else { 1 };
                    if *cmd == 7 {
                        self.writes.borrow_mut().push(req.to_vec());
                        if !self.lost.get() {
                            l[a..a + len].copy_from_slice(&req[3..]);
                        }
                    } else {
                        reply[3..3 + len].copy_from_slice(&l[a..a + len]);
                    }
                }
                _ => panic!("unexpected command {req:?}"),
            }
            assert_eq!(&reply[..echo], &req[..echo]);
            Ok(reply)
        }
    }
    #[test]
    fn own_key_codes_are_named_as_in_the_definition() {
        let json = include_str!("../res/Wave75-RGB.json");
        let list = &json[json.find("\"customKeycodes\"").unwrap()..json.find("\"matrix\"").unwrap()];
        let names: Vec<&str> = list.split("\"name\"").skip(1).map(|rest| rest.split('"').nth(1).unwrap()).collect();
        assert_eq!(names, CUSTOM);
        assert_eq!((custom(0x7e00), custom(0x7e13), custom(0x7e14), custom(4)), (Some("2.4G"), Some("LG_SPD"), None, None));
    }
    #[test]
    fn waveform_usb_only_and_shared_ids() {
        let mut c = HidColl { vid: 0x36b0, pid: 0x3009, iface: 1, usage_page: 0xff60, usage_id: 0x61, input_len: 33, output_len: 33, ..Default::default() };
        assert!(cable(&c) && named("WAVE 75 RGB"));
        assert!(!named("TMKB T68E") && !named("WAVE75 unrelated"));
        c.pid = 0x3002;
        assert!(!cable(&c));
        c.pid = 0x3009;
        c.usage_id = 0x62;
        assert!(!cable(&c));
        c.usage_id = 0x61;
        c.input_len = 65;
        assert!(!cable(&c));
        c.output_len = 65;
        assert!(cable(&c));
    }
    #[test]
    fn non_via_or_unsupported_firmware_gets_no_edits() {
        let w = Fake::default();
        for version in [0, 9, 11, 14, 255] {
            w.version.set(version);
            assert_eq!(probe(&w, 0), Err(Error::NoReply));
        }
        w.version.set(13);
        assert!(probe(&w, 0).is_ok());
        assert_eq!(probe(&w, 2), Err(Error::Changed));
        assert!(w.writes.borrow().is_empty());
    }
    #[test]
    fn only_one_key_on_requested_layer_is_written_and_reversible() {
        let w = Fake::default();
        let old = probe(&w, 1).unwrap();
        let next = change(&w, &old, Change::Key { slot: 33, from: 6, to: 20 }).unwrap();
        assert_eq!(w.writes.borrow().as_slice(), &[vec![5, 1, 2, 1, 0, 20]]);
        assert_eq!(next.keys.unwrap()[33], 20);
        assert_eq!(read_key(&w, 0, 33), Ok(4));
        assert_eq!(change(&w, &next, Change::Key { slot: 33, from: 20, to: 6 }).unwrap(), old);
    }
    #[test]
    fn reject_protected_stale_and_unsupported_mappings() {
        let w = Fake::default();
        let old = probe(&w, 0).unwrap();
        for (slot, from, to) in [(0, 4, 5), (90, 4, 5), (31, 4, 5), (255, 4, 5), (33, 8, 5), (33, 4, 0x7c00)] {
            assert_eq!(change(&w, &old, Change::Key { slot, from, to }), Err(Error::Changed));
        }
        w.mem.borrow_mut()[67] = 7;
        assert_eq!(change(&w, &old, Change::Key { slot: 33, from: 4, to: 5 }), Err(Error::Changed));
        assert!(w.writes.borrow().is_empty());
    }
    #[test]
    fn every_offered_function_is_written_and_read_back_the_same() {
        let w = Fake::default();
        let mut old = probe(&w, 1).unwrap();
        let mut from = 6;
        for to in [95, 0xa9, 0x0a16, 0x5221, 0x7820, 0x7e05, 1, 0, 6] {
            w.writes.borrow_mut().clear();
            old = change(&w, &old, Change::Key { slot: 33, from, to }).unwrap();
            let [hi, lo] = to.to_be_bytes();
            assert_eq!(w.writes.borrow().as_slice(), &[vec![5, 1, 2, 1, hi, lo]], "one key on one layer, {to:04x}");
            assert_eq!(read_key(&w, 1, 33), Ok(to));
            from = to;
        }
    }
    #[test]
    fn functions_the_keyboard_does_not_know_are_never_written() {
        let w = Fake::default();
        let old = probe(&w, 0).unwrap();
        // Boot loader, erase, macros, a layer it does not have, two codes nobody has defined.
        for to in [0x7c00, 0x7c01, 0x7700, 0x5222, 0x5fff, 0x7e14] {
            assert!(!offered(to, &old), "{to:04x}");
            assert_eq!(change(&w, &old, Change::Key { slot: 33, from: 4, to }), Err(Error::Changed));
        }
        let newer = Via { version: 13, ..old.clone() };
        assert!(offered(0x7820, &old) && !offered(0x7820, &newer));
        assert!(w.writes.borrow().is_empty());
        // Nor is one overwritten that could not be given back.
        w.mem.borrow_mut()[66..68].copy_from_slice(&[0x7c, 0]);
        let old = probe(&w, 0).unwrap();
        assert_eq!(change(&w, &old, Change::Key { slot: 33, from: 0x7c00, to: 4 }), Err(Error::Changed));
        assert!(w.writes.borrow().is_empty());
    }
    #[test]
    fn no_success_for_an_echo_without_a_real_change() {
        let w = Fake::default();
        let old = probe(&w, 0).unwrap();
        w.lost.set(true);
        assert_eq!(change(&w, &old, Change::Key { slot: 33, from: 4, to: 5 }), Err(Error::Unconfirmed));
        let l = Light { speed: 4, ..old.lights[0].unwrap() };
        assert_eq!(change(&w, &old, Change::Light(0, l)), Err(Error::Unconfirmed));
    }
    #[test]
    fn brightness_uses_one_channel_and_retries_only_the_read() {
        struct Delayed(Fake, Cell<bool>);
        impl Wire for Delayed {
            fn ask(&self, req: &[u8], echo: usize) -> Result<Vec<u8>> {
                match req {
                    [1] | [17] | [8, 3, 2] => self.0.ask(req, echo),
                    [7, 3, 1, 103] => {
                        self.0.ask(req, echo)?;
                        self.1.set(true);
                        Err(Error::NoReply) // The SET echo was lost.
                    }
                    [8, 3, 1] if self.1.replace(false) => Ok(vec![8, 3, 1, 80]),
                    [8, 3, 1] => self.0.ask(req, echo),
                    _ => panic!("unexpected traffic during a backlight drag: {req:?}"),
                }
            }
        }
        let w = Delayed(Fake::default(), Cell::new(false));
        let old = probe(&w.0, 0).unwrap();
        let logo = w.0.light.borrow()[0];
        let target = Light { brightness: 103, ..old.lights[1].unwrap() };
        let next = change(&w, &old, Change::Light(1, target)).unwrap();
        assert_eq!(next.lights, [old.lights[0], Some(target)]);
        assert_eq!(next.keys, old.keys);
        assert_eq!(w.0.light.borrow()[0], logo);
        assert_eq!(w.0.writes.borrow().as_slice(), &[vec![7, 3, 1, 103]]);
    }

    #[test]
    fn recovery_reads_only_the_requested_zone_and_never_writes() {
        struct Recovery(Fake, Cell<bool>);
        impl Wire for Recovery {
            fn ask(&self, req: &[u8], echo: usize) -> Result<Vec<u8>> {
                match req {
                    [8, 3, 1] if self.1.get() => Err(Error::NoReply),
                    [1] | [17] | [8, 3, 1..=4] => self.0.ask(req, echo),
                    _ => panic!("unexpected command in lighting recovery: {req:?}"),
                }
            }
        }
        let w = Recovery(Fake::default(), Cell::new(true));
        let old = probe(&w.0, 0).unwrap();
        assert_eq!(change(&w, &old, Change::ReadLight(1)), Err(Error::NoReply));
        w.1.set(false);
        w.0.light.borrow_mut()[1][0] = 62;
        let recovered = change(&w, &old, Change::ReadLight(1)).unwrap();
        assert_eq!(recovered.lights[1].unwrap().brightness, 62);
        assert_eq!(recovered.lights[0], old.lights[0]);
        assert_eq!(recovered.keys, old.keys);
        assert!(w.0.writes.borrow().is_empty());
    }

    #[test]
    fn changed_effect_or_brightness_blocks_a_stale_slider() {
        for field in [0, 1] {
            let w = Fake::default();
            let old = probe(&w, 0).unwrap();
            w.light.borrow_mut()[1][field] = 0;
            let target = Light { brightness: 90, ..old.lights[1].unwrap() };
            assert_eq!(change(&w, &old, Change::Light(1, target)), Err(Error::Changed));
            assert!(w.writes.borrow().is_empty());
        }
    }

    #[test]
    fn lighting_get_set_readback_ranges_and_no_eeprom_save() {
        let w = Fake::default();
        let old = probe(&w, 0).unwrap();
        let k = Light { brightness: 160, effect: 1, speed: 255, hue: 21, saturation: 222 };
        for (zone, l) in [(1, Light { effect: 46, ..k }), (1, Light { brightness: 161, ..k }), (0, k), (2, k)] {
            assert_eq!(change(&w, &old, Change::Light(zone, l)), Err(Error::Changed));
        }
        assert!(w.writes.borrow().is_empty());
        let next = change(&w, &old, Change::Light(1, k)).unwrap();
        assert_eq!(next.lights, [old.lights[0], Some(k)]);
        assert_eq!(w.writes.borrow().as_slice(), &[vec![7, 3, 2, 1], vec![7, 3, 1, 160], vec![7, 3, 3, 255], vec![7, 3, 4, 21, 222]]);
        assert_eq!(change(&w, &old, Change::Light(1, k)), Err(Error::Changed));
        let logo = Light { speed: 4, ..old.lights[0].unwrap() };
        assert_eq!(change(&w, &next, Change::Light(0, logo)).unwrap().lights[0], Some(logo));
        assert_eq!(w.writes.borrow().last().unwrap(), &[7, 2, 3, 4]);
    }
    #[test]
    fn inventory_groups_interfaces_and_does_not_export_paths() {
        let c = HidColl { path: "secret-device-path".into(), vid: 0x36b0, pid: 0x3009, usage_page: 1, usage_id: 6, ..Default::default() };
        let r = inventory(&[c.clone(), c], None, |_| "Wave75".into(), |_| Some("private-container".into()));
        assert_eq!(r.diagnostics.matches("36B0:3009").count(), 1);
        assert!(!r.diagnostics.contains("secret") && !r.diagnostics.contains("private"));
    }
}
