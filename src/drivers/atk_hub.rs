//! ATK and VGN devices read the way the makers' web drivers read them (ATK HUB, VGN HUB), as
//! collected in BrimDeck (github.com/MoFeng2223/BrimDeck, src/BrimDeck.Core/Brands/AtkOfficial.cs).
//! Nobody has tried them on hardware, so a device is listed only once it gives a level.
//!
//! | family     | collection | request                      | level / charging                     |
//! |------------|------------|------------------------------|--------------------------------------|
//! | HFD kb     | FF60:0061  | 00 02 96 24                  | [3] / [4] != 0                       |
//! | Bytech kb  | FF60:0061  | ID 87 00 00 01 .. [63] check | [7] / high nibble of [8]             |
//! | W8k kb     | FF60:0061  | Bytech's packet in 5 frames  | as Bytech, put together from frames  |
//! | Nearlink   | FFB2:0001  | ID 00 00 1A (ID 05, else 04) | [8] / [9] != 0                       |
//! | YOGO kb    | FF60:0061  | 00 AA 10 .. 01, AA 30 .. 02  | [8] / [9] == 2                       |
//! | HECHI      | FFA0:0002  | 0B 13                        | [18] / [17] == 1, [20] = linked      |
//!
//! Offsets are of the reply as read (a zero report id stripped). Bytech's check byte is 0xFF less
//! (the report id plus the packet's bytes 1..62). Only these reads are sent.
//!
//! W8k is Bytech's packet on receivers with 20-byte reports, read on an ATK A87 Ultra (99 %) and an
//! A98 Ultra (74 %) by the author of #1339. A frame after the report id is
//! `66 TT II LL data.. SS`: frame count, index from 1, data length, sum of all before it. A 3-bit
//! counter sits in the top bits of TT, II and LL. Each side answers every frame with its header, LL's
//! length cleared, and the sum.
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::{HidColl, HidDev};
use crate::util::{Deadline, hex4, sleep_ms};

const ATK: u16 = 0x373B;
const VGN: u16 = 0x391D;
const REPLY_MS: u64 = 600;

#[derive(Clone, Copy, PartialEq)]
enum Family {
    Hfd,
    Bytech,
    W8k,
    Nearlink,
    Yogo,
    Hechi,
}
use Family::*;

/// (vid, pid, family, name, on its cable)
const MODELS: [(u16, u16, Family, &str, bool); 33] = [
    (ATK, 0x111F, Hfd, "ATK A87 Pro", false),
    (ATK, 0x114E, Hfd, "ATK A98", false),
    (ATK, 0x1152, Hfd, "ATK A98 Pro", false),
    (ATK, 0x111E, Hfd, "ATK A87 Pro", true),
    (ATK, 0x114D, Hfd, "ATK A98", true),
    (ATK, 0x1151, Hfd, "ATK A98 Pro", true),
    (ATK, 0x1231, Hfd, "ATK A87 Ultra", true),
    (ATK, 0x1242, W8k, "ATK A87 Ultra", false),
    (ATK, 0x1244, W8k, "ATK A98 Ultra", false),
    (ATK, 0x124B, W8k, "ATK V75X Ultra", false),
    (ATK, 0x1255, W8k, "ATK RS8 Neo", false),
    (VGN, 0x2A03, Bytech, "VGN keyboard", false),
    (VGN, 0x2A04, Bytech, "VGN V98Pro V4", false),
    (VGN, 0x2A0A, Bytech, "VGN keyboard", false),
    (VGN, 0x2A06, Bytech, "VGN keyboard", false),
    (VGN, 0x2A08, Bytech, "VGN keyboard", false),
    (VGN, 0x200B, Bytech, "VGN V98Pro V4", true),
    (VGN, 0x200C, Bytech, "VGN V98Pro V4", true),
    (VGN, 0x201C, Bytech, "VGN V98Pro V4 TIMI", true),
    (VGN, 0x2015, Bytech, "VGN V87Pro V2", true),
    (VGN, 0x2018, Bytech, "VGN V108Pro", true),
    (ATK, 0x108B, Nearlink, "ATK X1 Nearlink", true),
    (ATK, 0x108C, Nearlink, "ATK X1 Nearlink", false),
    (ATK, 0x1156, Nearlink, "ATK F1 Nearlink", true),
    (ATK, 0x1179, Nearlink, "ATK F1 Nearlink", false),
    (ATK, 0x11B5, Nearlink, "ATK A9 Ultimate Nearlink", false),
    (ATK, 0x1200, Yogo, "ATK YOGO 75", false),
    (ATK, 0x11FF, Yogo, "ATK YOGO 75 Pro", false),
    (ATK, 0x119C, Yogo, "ATK YOGO 75", true),
    (ATK, 0x119B, Yogo, "ATK YOGO 75 Pro", true),
    (ATK, 0x1147, Hechi, "ATK A9 Pro Max", true),
    (ATK, 0x1148, Hechi, "ATK A9 Pro Max", false),
    (ATK, 0x1196, Hechi, "ATK A9 Pro Max", false),
];

fn matches(family: Family, c: &HidColl) -> bool {
    let (page, usage, out) = match family {
        Hfd => (0xFF60, 0x61, 6),
        Bytech => (0xFF60, 0x61, 64),
        W8k => (0xFF60, 0x61, W8K_LEN as u16),
        Nearlink => (0xFFB2, 0x01, 10),
        Yogo => (0xFF60, 0x61, 33),
        Hechi => (0xFFA0, 0x02, 21),
    };
    c.page() == page && c.usage() == usage && c.out_len() >= out && c.in_len() >= 11
}

/// Bytech's battery request for report `id`.
fn bytech_request(id: u8) -> [u8; 64] {
    let mut r = [0u8; 64];
    r[..5].copy_from_slice(&[id, 0x87, 0x00, 0x00, 0x01]);
    r[63] = 0xFF - r[1..63].iter().fold(id, |a, &b| a.wrapping_add(b));
    r
}

const W8K_LEN: usize = 20;
const W8K_DATA: usize = 14;

/// One frame as an output report: `counter` is the 3-bit counter, `index` counts from 1.
fn w8k_frame(id: u8, counter: u8, total: u8, index: u8, data: &[u8]) -> [u8; W8K_LEN] {
    let mut r = [0u8; W8K_LEN];
    r[..5].copy_from_slice(&[id, 0x66, total | (counter & 4) << 5, index | (counter & 2) << 6, data.len() as u8 | (counter & 1) << 7]);
    r[5..5 + data.len()].copy_from_slice(data);
    r[5 + data.len()] = r[1..5 + data.len()].iter().fold(0, |a: u8, &b| a.wrapping_add(b));
    r
}

/// A frame's (total, index, data) and the counter bits of its header, when the sum is right.
fn w8k_parse(id: u8, r: &[u8]) -> Option<(u8, u8, &[u8], [u8; 3])> {
    let head = r.strip_prefix(&[id, 0x66])?;
    let len = usize::from(head.get(2)? & 0x7F);
    let data = r.get(5..5 + len)?;
    let sum = r[1..5 + len].iter().fold(0, |a: u8, &b| a.wrapping_add(b));
    (*r.get(5 + len)? == sum).then_some((head[0] & 0x7F, head[1] & 0x7F, data, [head[0], head[1], head[2] & 0x80]))
}

/// The answer to one of the keyboard's frames.
fn w8k_ack(id: u8, header: [u8; 3]) -> [u8; W8K_LEN] {
    let mut r = [0u8; W8K_LEN];
    r[..5].copy_from_slice(&[id, 0x66, header[0], header[1], header[2]]);
    r[5] = r[1..5].iter().fold(0, |a: u8, &b| a.wrapping_add(b));
    r
}

/// Sends Bytech's request in frames and puts the reply together, with the report id in front.
fn w8k_ask(d: &HidDev, id: u8) -> Option<Vec<u8>> {
    d.flush();
    let request = bytech_request(id);
    let total = request.len().div_ceil(W8K_DATA) as u8;
    for (index, chunk) in (1..).zip(request.chunks(W8K_DATA)) {
        let frame = w8k_frame(id, index & 7, total, index, chunk);
        let expected = w8k_parse(id, &frame)?.3;
        let acked = (0..3).any(|_| {
            d.write(&frame) && {
                let end = Deadline::in_ms(150);
                std::iter::from_fn(|| (!end.passed()).then(|| d.read(end.left_ms())))
                    .flatten()
                    .any(|r| w8k_parse(id, &r).is_some_and(|(_, _, data, header)| data.is_empty() && header == expected))
            }
        });
        if !acked {
            return None;
        }
    }
    let mut reply = vec![id];
    let mut next = 1;
    let end = Deadline::in_ms(REPLY_MS);
    while !end.passed() {
        let Some(r) = d.read(end.left_ms()) else { continue };
        let Some((total, index, data, header)) = w8k_parse(id, &r).filter(|f| !f.2.is_empty()) else { continue };
        d.write(&w8k_ack(id, header));
        // A repeated frame is answered again but not added twice.
        if index != next {
            continue;
        }
        reply.extend_from_slice(data);
        if index == total {
            // The packet may carry the report id itself, as the request does.
            if reply.get(1) == Some(&id) {
                reply.remove(0);
            }
            return Some(reply);
        }
        next += 1;
    }
    None
}

/// Some((level, charging)) from a family's reply as read; `cable` matters to HECHI's link byte.
fn parse(family: Family, r: &[u8], cable: bool) -> Option<(i32, bool)> {
    let at = |i: usize| r.get(i).copied();
    let (level, charging) = match family {
        Hfd => (r.starts_with(&[0x02, 0x96, 0x24]).then_some(at(3)?)?, at(4)? != 0),
        Bytech | W8k => ((at(1)? == 0x87).then_some(at(7)?)?, at(8)? & 0xF0 != 0),
        Nearlink => ((matches!(at(0)?, 0x04 | 0x05) && at(3)? == 0x1A).then_some(at(8)?)?, at(9)? != 0),
        Yogo => ((at(0)? == 0xAA && at(2)? != 0xFF && at(5)? == 0x02 && at(6)? == 0).then_some(at(8)?)?, at(9)? == 2),
        // The request read back has a length of 0; a receiver whose mouse is away has no reading.
        Hechi => {
            let ours = r.starts_with(&[0x0B, 0x13]) && at(2)? != 0 && at(3)? != 0xFF && (cable || at(20)? == 1);
            (ours.then_some(at(18)?)?, at(17)? == 1)
        }
    };
    (1..=100).contains(&level).then_some((i32::from(level), charging))
}

fn read(c: &HidColl, family: Family, cable: bool) -> Option<(i32, bool)> {
    let d = HidDev::open(c)?;
    let answer = |r: &[u8]| parse(family, r, cable);
    match family {
        Hfd => d.ask(&[0x00, 0x02, 0x96, 0x24], REPLY_MS, answer),
        Bytech => {
            // The library takes the first output report the collection declares; report 0 has none.
            let id = (1..=u8::MAX).find(|&id| d.supports_io_report(id))?;
            d.ask(&bytech_request(id), REPLY_MS, answer)
        }
        W8k => {
            let id = (1..=u8::MAX).find(|&id| d.supports_io_report(id))?;
            answer(&w8k_ask(&d, id)?)
        }
        Nearlink => {
            let id = if d.supports_io_report(0x05) { 0x05 } else { 0x04 };
            d.ask(&[id, 0x00, 0x00, 0x1A], REPLY_MS, answer)
        }
        // ATK HUB reads with "start" and then the power query, and sends no "end".
        Yogo => {
            if !d.write(&[0x00, 0xAA, 0x10, 0x00, 0x00, 0x00, 0x01]) {
                return None;
            }
            sleep_ms(50);
            d.ask(&[0x00, 0xAA, 0x30, 0x00, 0x00, 0x00, 0x02], 1500, answer)
        }
        Hechi => d.ask(&[0x0B, 0x13], 800, answer),
    }
}

pub fn poll(ctx: &mut PollContext) {
    for (vid, pid, family, name, cable) in MODELS {
        if ctx.is_claimed(vid, pid) {
            continue;
        }
        let colls = ctx.find(vid, pid, |c| matches(family, c));
        let Some((percent, charging)) = colls.iter().find_map(|c| read(c, family, cable)) else { continue };
        let kind = if matches!(family, Nearlink | Hechi) { DeviceKind::Mouse } else { DeviceKind::Keyboard };
        let status = DeviceStatus {
            key: format!("atkhub:{}:{}", hex4(vid), hex4(pid)),
            name: name.into(),
            kind,
            via: if cable { "USB cable" } else { "2.4 GHz receiver" }.into(),
            percent,
            charging: charging || cable,
            hw: Some((vid, pid)),
            grace_sec: 1800,
            ..Default::default()
        };
        ctx.add(status, vid, pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(head: &[u8], set: &[(usize, u8)]) -> Vec<u8> {
        let mut r = vec![0u8; 64];
        r[..head.len()].copy_from_slice(head);
        for &(i, v) in set {
            r[i] = v;
        }
        r
    }

    #[test]
    fn replies_of_each_family() {
        assert_eq!(parse(Hfd, &reply(&[0x02, 0x96, 0x24, 77, 0], &[]), false), Some((77, false)));
        assert_eq!(parse(Hfd, &reply(&[0x02, 0x96, 0x24], &[]), false), None); // an echo: level 0
        assert_eq!(parse(Bytech, &reply(&[0x06, 0x87], &[(7, 55), (8, 0x10)]), false), Some((55, true)));
        assert_eq!(parse(Nearlink, &reply(&[0x05, 0, 0, 0x1A], &[(8, 40)]), false), Some((40, false)));
        assert_eq!(parse(Yogo, &reply(&[0xAA, 0x30], &[(5, 2), (8, 90), (9, 2)]), false), Some((90, true)));
        assert_eq!(parse(Yogo, &reply(&[0xAA, 0x10], &[(5, 1), (8, 90)]), false), None); // the start's answer
        let hechi = reply(&[0x0B, 0x13, 4], &[(18, 63), (20, 1)]);
        assert_eq!(parse(Hechi, &hechi, false), Some((63, false)));
        let away = reply(&[0x0B, 0x13, 4], &[(18, 63)]);
        assert_eq!(parse(Hechi, &away, false), None);
        assert_eq!(parse(Hechi, &away, true), Some((63, false)));
        assert_eq!(parse(Hechi, &reply(&[0x0B, 0x13], &[]), true), None);
        assert_eq!(parse(Bytech, &[0x06, 0x87], false), None);
    }

    #[test]
    fn w8k_frames() {
        // Sent and received on an ATK A87 Ultra / A98 Ultra (#1339).
        let request = bytech_request(9);
        let first = w8k_frame(9, 1, 5, 1, &request[..14]);
        assert_eq!(first[..10], [0x09, 0x66, 0x05, 0x01, 0x8E, 0x09, 0x87, 0x00, 0x00, 0x01]);
        assert_eq!(first[19], 0x8B);
        let second = w8k_frame(9, 2, 5, 2, &request[14..28]);
        assert_eq!(second[..5], [0x09, 0x66, 0x05, 0x82, 0x0E]);
        let (total, index, data, header) = w8k_parse(9, &first).unwrap();
        assert_eq!((total, index, data.len()), (5, 1, 14));
        assert_eq!(w8k_ack(9, header)[..6], [0x09, 0x66, 0x05, 0x01, 0x80, 0xEC]);
        assert_eq!(w8k_ack(9, w8k_parse(9, &second).unwrap().3)[..6], [0x09, 0x66, 0x05, 0x82, 0x00, 0xED]);
        let mut bad = first;
        bad[19] ^= 1;
        assert!(w8k_parse(9, &bad).is_none());
        assert!(w8k_parse(9, &[9, 0x66, 5, 1, 0x7F]).is_none());
        // The keyboard's packet with the report id in front: level byte 7, charging byte 8.
        assert_eq!(parse(W8k, &[9, 0x87, 0, 0, 1, 0, 2, 74, 0, 0, 0], false), Some((74, false)));
    }

    #[test]
    fn bytech_check_byte() {
        let r = bytech_request(6);
        let sum = r[1..63].iter().fold(6u8, |a, &b| a.wrapping_add(b));
        assert_eq!(r[63].wrapping_add(sum), 0xFF);
        assert_eq!(r[..5], [6, 0x87, 0, 0, 1]);
    }
}
