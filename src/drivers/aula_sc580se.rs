//! AULA SC580SE mouse on its 2.4 GHz receiver (248D:5B5F) or USB cable (248D:5B5E).
//!
//! Protocol from AULA's driver, worked out and checked on the receiver by an owner (issue #1124);
//! implemented here from those facts. Vendor collection FF00:0001, 33-byte feature report 0C:
//!
//!   set      0C 01 20 00 01 00 ...
//!   get      [2] = 20, [3] = 00, [6] != 0 for a valid frame, [8..12] "M057",
//!            [18] level %, [19] 0 on battery, 1 charging, 2 charged, [21] != 0 online
//!
//! The ids are shared with other vendors, so only a reply naming model M057 counts. A sleeping
//! mouse does not answer; the last level stays. Charging and the cable are not tried on hardware.
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::{HidColl, HidDev};
use crate::util::sleep_ms;
use std::sync::atomic::{AtomicU8, Ordering};

const VID: u16 = 0x248D;
const PIDS: [(u16, &str); 2] = [(0x5B5E, "USB cable"), (0x5B5F, "2.4 GHz receiver")];
const KEY: &str = "aula:sc580se";
const QUERY: [u8; 5] = [0x0C, 0x01, 0x20, 0x00, 0x01];

/// The receiver drops a request whose sequence byte equals the one it processed last. Keep the
/// sequence in 1..=255 and never hand out the same value twice in a row (issue #1349).
static SEQUENCE: AtomicU8 = AtomicU8::new(0);

fn next_sequence(previous: u8) -> u8 {
    if previous == u8::MAX { 1 } else { previous + 1 }
}

fn next_query() -> [u8; 5] {
    let previous = SEQUENCE.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| Some(next_sequence(n))).unwrap();
    let mut query = QUERY;
    query[4] = next_sequence(previous);
    query
}

/// (level, state).
fn parse(r: &[u8]) -> Option<(i32, u8)> {
    (r.len() >= 22 && r[0] == 0x0C && r[2] == 0x20 && r[3] == 0 && r[6] != 0 && &r[8..12] == b"M057" && r[18] <= 100 && r[19] <= 2 && r[21] != 0)
        .then(|| (i32::from(r[18]), r[19]))
}

fn read(c: &HidColl) -> Option<(i32, u8)> {
    let d = HidDev::open(c).or_else(|| HidDev::open_feature_only(c))?;
    if !d.set_feature(&next_query()) {
        return None;
    }
    (0..3).find_map(|_| {
        sleep_ms(20);
        parse(&d.get_feature(0x0C)?)
    })
}

pub fn poll(ctx: &mut PollContext) {
    for (pid, via) in PIDS {
        if ctx.is_claimed(VID, pid) {
            continue;
        }
        if ctx.out.iter().any(|o| o.key == KEY) {
            ctx.claim(VID, pid);
            continue;
        }
        let colls = ctx.find(VID, pid, |c| c.page() == 0xFF00 && c.usage() == 0x0001 && c.feat_len() == 33);
        let Some((percent, state)) = colls.iter().find_map(read) else { continue };
        let s = DeviceStatus {
            key: KEY.into(),
            name: "AULA SC580SE".into(),
            kind: DeviceKind::Mouse,
            via: via.into(),
            hw: Some((VID, pid)),
            grace_sec: 3600,
            percent,
            charging: state == 1,
            full: state == 2,
            ..Default::default()
        };
        ctx.add(s, VID, pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owners_frame() {
        let mut r = [
            0x0C, 0x01, 0x20, 0x00, 0x01, 0x01, 0x10, 0x00, 0x4D, 0x30, 0x35, 0x37, 0x70, 0x01, 0x00, 0x25, 0x56, 0x02, 0x4C, 0x00, 0xFF, 0x01,
            0x00, 0x00, 0xA5, 0x29, 0x30, 0xFF, 0xFF, 0x01, 0x07, 0x80, 0x25,
        ];
        assert_eq!(parse(&r), Some((76, 0)));
        r[6] = 0; // asleep
        assert_eq!(parse(&r), None);
        r[6] = 0x10;
        r[8] = b'X'; // another vendor's device on this id
        assert_eq!(parse(&r), None);
    }

    #[test]
    fn query_sequence_changes_every_request() {
        assert_eq!(next_sequence(0), 1);
        assert_eq!(next_sequence(1), 2);
        assert_eq!(next_sequence(254), 255);
        assert_eq!(next_sequence(255), 1);

        let a = next_query();
        let b = next_query();
        assert_eq!(&a[..4], &QUERY[..4]);
        assert_eq!(&b[..4], &QUERY[..4]);
        assert_ne!(a[4], b[4]);
        assert!((1..=255).contains(&a[4]));
        assert!((1..=255).contains(&b[4]));
    }
}
