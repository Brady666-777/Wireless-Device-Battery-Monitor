//! ATK N9 V2 headsets on their 2.4 GHz dongles (373B:1262 Ultimate, 12D4 PRO, 12D6 Ultra).
//!
//! Protocol from BrimDeck (github.com/MoFeng2223/BrimDeck, Brands/AtkHeadsets.cs, after Voltide's
//! MIT provider, checked there on an Ultimate dongle; the PRO and Ultra use it in ATK HUB);
//! implemented here from those facts. Only the FF90:0001 collection (64-byte reports):
//!
//!   request  55 65 01 00 ...
//!   reply    55 65 LL SS      SS = 02 on battery, 03 charging, 04 full, 1A headset gone
//!            55 0A ...        headset off
//!
//! Dark Project HS5 V2 shares 10D6:B011 with Havit but echoes 01 before the level.
//! Hardware report: https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/pull/4484
//! Only the battery query is sent.
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::{self, HidColl, HidDev};

const VID: u16 = 0x373B;
const LEN: usize = 64;
pub const SHARED_RECEIVER: (u16, u16) = (0x10D6, 0xB011);
pub const HS5_KEY: &str = "darkproject:hs5v2";
pub const READ_BATTERY: &[u8] = &[0x55, 0x65, 0x01];
pub const REPLY_MS: u64 = 1000;
/// A "listed only once it answers" dongle that never has is asked again only this much later.
const ASK_AGAIN: Duration = Duration::from_secs(30 * 60);
/// Those dongles by pid: None once answered, else when it last stayed silent.
static HEARD: Mutex<Option<HashMap<u16, Option<Instant>>>> = Mutex::new(None);

/// Whether to leave a dongle alone for now: it never answered and was asked a short while ago.
fn resting(heard: Option<&Option<Instant>>, now: Instant) -> bool {
    heard.copied().flatten().is_some_and(|t| now.duration_since(t) < ASK_AGAIN)
}

/// (vid, pid, key, name, listed only once it answers)
const HEADSETS: [(u16, u16, &str, &str, bool); 5] = [
    (VID, 0x1262, "atkn9:1262", "ATK N9 V2 Ultimate", false),
    (VID, 0x12D4, "atkn9:12d4", "ATK N9 V2 PRO", false),
    (VID, 0x12D6, "atkn9:12d6", "ATK N9 V2 Ultra", false),
    // Experimental in the original C++ BatteryHub 1.1.3 (hub_5565_headsets.cpp): the same vendor
    // collection, but other dongles of this chip take the read and never reply.
    (0x10D6, 0x0016, "vxe:v1", "VXE V1", true),
    (SHARED_RECEIVER.0, SHARED_RECEIVER.1, "havit:h2039bg", "Havit H2039BG", true),
];

#[derive(Debug, PartialEq)]
pub enum Reply {
    /// level, charging, full
    Battery(i32, bool, bool),
    Off,
}

/// A reply (report id included).
pub fn parse(r: &[u8]) -> Option<Reply> {
    match *r {
        [0x55, 0x0A, ..] | [0x55, 0x65, _, 0x1A, ..] => Some(Reply::Off),
        [0x55, 0x65, _, 0x04, ..] => Some(Reply::Battery(100, false, true)),
        [0x55, 0x65, level @ 1..=100, state @ (0x02 | 0x03), ..] => Some(Reply::Battery(level as i32, state == 0x03, false)),
        _ => None,
    }
}

pub fn battery_channel(c: &HidColl) -> bool {
    c.page() == 0xFF90 && c.usage() == 0x0001 && c.in_len() as usize == LEN && c.out_len() as usize == LEN
}

pub fn hs5_product(product: &str) -> bool {
    // Both names were observed on 10D6:B011 receivers with the HS5 reply format.
    let name = product.trim();
    name.eq_ignore_ascii_case("DP-HS-1015") || name.eq_ignore_ascii_case("HS5")
}

pub fn parse_hs5(r: &[u8]) -> Option<Reply> {
    match r {
        [0x55, 0x0A, ..] => Some(Reply::Off),
        // A zero-padded echo of the query is not a measurement.
        [0x55, 0x65, 0x01, level @ 1..=100, ..] if r.len() == LEN => Some(Reply::Battery(i32::from(*level), false, false)),
        _ => None,
    }
}

pub fn poll(ctx: &mut PollContext) {
    poll_with(ctx, hid::product_string, |c, request, parse| {
        let d = HidDev::open(c).ok_or(())?;
        Ok(d.ask(request, REPLY_MS, parse))
    });
}

fn poll_with(
    ctx: &mut PollContext,
    product: impl Fn(&HidColl) -> String,
    mut ask: impl FnMut(&HidColl, &[u8], fn(&[u8]) -> Option<Reply>) -> Result<Option<Reply>, ()>,
) {
    for (vid, pid, key, name, needs_reply) in HEADSETS {
        if ctx.is_claimed(vid, pid) {
            continue;
        }
        let colls = ctx.find(vid, pid, battery_channel);
        // Identify the receiver before applying the experimental Havit cooldown.
        // Keep separate collections if both models are plugged in at once.
        let (hs5, other): (Vec<_>, Vec<_>) = colls.iter().partition(|c| (vid, pid) == SHARED_RECEIVER && hs5_product(&product(c)));
        if let Some(c) = hs5.first() {
            let mut s = DeviceStatus {
                key: HS5_KEY.into(),
                name: "Dark Project HS5 V2".into(),
                kind: DeviceKind::Headset,
                via: "2.4 GHz receiver".into(),
                hw: Some((vid, pid)),
                connected: false,
                ..Default::default()
            };
            if let Ok(Some(Reply::Battery(level, _, _))) = ask(c, READ_BATTERY, parse_hs5) {
                s.connected = true;
                s.percent = level;
            }
            ctx.add(s, vid, pid);
        }
        let Some(first) = other.first() else { continue };
        if needs_reply && resting(HEARD.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().get(&pid), Instant::now()) {
            continue;
        }
        let base = DeviceStatus {
            key: key.into(),
            name: name.into(),
            kind: DeviceKind::Headset,
            via: "2.4 GHz receiver".into(),
            hw: Some((vid, pid)),
            ..Default::default()
        };
        let Ok(reply) = ask(first, READ_BATTERY, parse) else { continue };
        if needs_reply {
            let mut guard = HEARD.lock().unwrap_or_else(|e| e.into_inner());
            let heard = guard.get_or_insert_default();
            if reply.is_some() {
                heard.insert(pid, None);
            } else {
                if heard.get(&pid) != Some(&None) {
                    heard.insert(pid, Some(Instant::now()));
                }
                continue;
            }
        }
        let s = match reply {
            Some(Reply::Battery(percent, charging, full)) => DeviceStatus { percent, charging, full, ..base },
            Some(Reply::Off) | None => DeviceStatus { connected: false, ..base },
        };
        ctx.add(s, vid, pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receiver(path: &str) -> HidColl {
        HidColl { path: path.into(), vid: 0x10D6, pid: 0xB011, usage_page: 0xFF90, usage_id: 1, input_len: 64, output_len: 64, ..Default::default() }
    }

    fn report(value: u8, state: u8) -> [u8; LEN] {
        let mut r = [0; LEN];
        r[..4].copy_from_slice(&[0x55, 0x65, value, state]);
        r
    }

    #[test]
    fn hs5_short_usb_name_routes_the_reported_17_percent_to_dark_project() {
        let mut ctx = PollContext { colls: vec![HidColl { usage_page: 0xFF82, ..receiver("other") }, receiver("battery")], ..Default::default() };
        let mut queries = 0;
        poll_with(
            &mut ctx,
            |_| "HS5".into(),
            |c, request, parse| {
                assert_eq!(c.path, "battery");
                assert_eq!(request, [0x55, 0x65, 0x01]);
                queries += 1;
                Ok(parse(&report(0x01, 0x11)))
            },
        );
        assert_eq!(queries, 1);
        assert_eq!(ctx.out.len(), 1);
        let s = &ctx.out[0];
        assert_eq!(s.key, HS5_KEY);
        assert_eq!(s.name, "Dark Project HS5 V2");
        assert_eq!(s.percent, 17);
        assert!(s.connected && !s.charging && !s.full);
    }

    #[test]
    fn hs5_names_are_exact_after_trimming_and_case_folding() {
        assert!(hs5_product(" hs5 "));
        assert!(hs5_product("DP-HS-1015"));
        for name in ["", "Havit H2039BG", "HS50", "USB HS5", "HS5 Pro", "DP-HS-10150"] {
            assert!(!hs5_product(name));
        }
    }

    #[test]
    fn hs5_fourth_byte_is_a_level_even_when_it_looks_like_an_atk_state() {
        for level in 1..=100 {
            assert_eq!(parse_hs5(&report(1, level)), Some(Reply::Battery(level.into(), false, false)));
        }
        assert_eq!(parse_hs5(&report(1, 0)), None);
        assert_eq!(parse_hs5(&report(1, 101)), None);
        assert_eq!(parse_hs5(&report(1, 255)), None);
        assert_eq!(parse_hs5(&report(72, 3)), None);
        assert_eq!(parse_hs5(&report(1, 28)[..63]), None);
        assert_eq!(parse_hs5(&[0x55, 0x0A]), Some(Reply::Off));
    }

    #[test]
    fn hs5_offline_then_awake_uses_one_read_per_poll_without_the_havit_cooldown() {
        for level in [None, Some(0x1C), None, Some(100)] {
            let mut ctx = PollContext { colls: vec![HidColl { usage_page: 0xFF82, ..receiver("other") }, receiver("hs5")], ..Default::default() };
            let mut reads = 0;
            poll_with(
                &mut ctx,
                |_| "DP-HS-1015".into(),
                |c, request, parse| {
                    assert_eq!(c.path, "hs5");
                    assert_eq!(request, [0x55, 0x65, 1]);
                    reads += 1;
                    Ok(level.and_then(|v| parse(&report(1, v))))
                },
            );
            assert_eq!(reads, 1);
            assert_eq!(ctx.out.len(), 1);
            assert!(ctx.is_claimed(0x10D6, 0xB011));
            let s = &ctx.out[0];
            assert_eq!(s.name, "Dark Project HS5 V2");
            assert_eq!(s.key, "darkproject:hs5v2");
            assert_eq!(s.hw, Some(SHARED_RECEIVER));
            assert_eq!(s.kind, DeviceKind::Headset);
            assert_eq!(s.connected, level.is_some());
            assert_eq!(s.percent, level.map_or(-1, i32::from));
            assert!(!s.charging && !s.full && !s.charging_estimated);
        }
    }

    #[test]
    fn hs5_and_havit_with_the_same_usb_id_use_different_decoders() {
        let mut ctx = PollContext { colls: vec![receiver("Havit H2039BG"), receiver("dp-hs-1015 ")], ..Default::default() };
        poll_with(&mut ctx, |c| c.path.clone(), |_, _, parse| Ok(parse(&report(1, 3))));
        assert_eq!(ctx.out.len(), 2);
        let hs5 = ctx.out.iter().find(|s| s.key == "darkproject:hs5v2").unwrap();
        let havit = ctx.out.iter().find(|s| s.key == "havit:h2039bg").unwrap();
        assert_eq!((hs5.percent, hs5.charging), (3, false));
        assert_eq!((havit.percent, havit.charging), (1, true));
    }

    #[test]
    fn hs5_ignores_other_channels_sizes_and_products() {
        let mut ctx = PollContext {
            colls: vec![
                HidColl { pid: 0x4801, ..receiver("other") },
                HidColl { usage_page: 0xFF82, ..receiver("other") },
                HidColl { usage_id: 2, ..receiver("other") },
                HidColl { input_len: 63, ..receiver("other") },
                HidColl { output_len: 65, ..receiver("other") },
            ],
            ..Default::default()
        };
        poll_with(&mut ctx, |_| panic!("unexpected product read"), |_, _, _| panic!("unexpected request"));
        assert!(ctx.out.is_empty() && ctx.claimed.is_empty());
    }

    #[test]
    fn silent_dongles_rest() {
        let t = Instant::now();
        assert!(!resting(None, t)); // never asked
        assert!(!resting(Some(&None), t)); // has answered
        assert!(resting(Some(&Some(t)), t + Duration::from_secs(60)));
        assert!(!resting(Some(&Some(t)), t + ASK_AGAIN));
    }

    #[test]
    fn replies() {
        // Captured on the Ultimate dongle at 100 %.
        assert_eq!(parse(&[0x55, 0x65, 0x64, 0x02, 0x02, 0x00, 0x00, 0x04]), Some(Reply::Battery(100, false, false)));
        assert_eq!(parse(&[0x55, 0x65, 40, 0x03]), Some(Reply::Battery(40, true, false)));
        assert_eq!(parse(&[0x55, 0x65, 0, 0x04]), Some(Reply::Battery(100, false, true)));
        assert_eq!(parse(&[0x55, 0x65, 40, 0x1A]), Some(Reply::Off));
        assert_eq!(parse(&[0x55, 0x0A, 0, 0]), Some(Reply::Off));
        assert_eq!(parse(&[0x55, 0x65, 0x01, 0x00]), None); // the query read back
        assert_eq!(parse(&[0x55, 0x65, 101, 0x02]), None);
        assert_eq!(parse(&[0x55, 0x65, 50]), None);
    }
}
