//! A7 Ultra (original), legacy Realtek configuration. The PID also ships with L7 receivers.
use super::*;

pub(super) fn shared(c: &HidColl) -> bool {
    (c.vid, c.pid) == (VID_REALTEK, 0x1020)
}

pub(super) fn matches(c: &HidColl, name: &str) -> bool {
    shared(c)
        && (c.iface, c.usage_page, c.usage_id, c.feat_len()) == (2, USAGE_PAGE, 1, 65)
        && matches!(name.trim().to_ascii_lowercase().as_str(), "mchose a7 ultra(re)" | "mchose a7 ultra (re)" | "mchose a7 ultra")
}

pub(super) fn l7(name: &str) -> bool {
    matches!(name.trim().to_ascii_lowercase().as_str(), "mchose l7 pro+" | "mchose l7 pro+(re)" | "mchose l7 pro+ (re)")
}

type Config = [u8; 63];

fn stages(c: &Config) -> Option<DpiState> {
    let count = usize::from(c[16]);
    let active = usize::from(c[2] & 15);
    if c[0] >= 3 || !(1..=A7_STAGES).contains(&count) || active >= count {
        return None;
    }
    let mut stages = Vec::new();
    for i in 0..count {
        let v = u16::from_le_bytes([c[4 + 2 * i], c[5 + 2 * i]]);
        if !(50..=42000).contains(&v) || v % 50 != 0 {
            return None;
        }
        stages.push((i as u8 + 1, v));
    }
    Some(DpiState { active, stages })
}

fn read(io: &dyn HidIo) -> Option<Config> {
    let request = invert_frame(REPORT_LONG, 64, &[CMD_READ_CFG]);
    let mut previous: Option<Config> = None;
    for _ in 0..6 {
        if !io.set_feature_exact(&request) {
            return None;
        }
        io.pause(90);
        let Some(raw) = io.get_feature_exact(REPORT_LONG, 65) else { continue };
        if raw.len() != 65 || raw[0] != REPORT_LONG {
            continue;
        }
        let Some(data) = decode_inverted_reply(&raw, REPORT_LONG, CMD_READ_CFG) else { continue };
        let cfg: Config = data[1..].try_into().ok()?;
        // A sleeping receiver may return an empty echo or the preceding report.
        if stages(&cfg).is_none() {
            continue;
        }
        if previous.is_some_and(|p| p[..21] == cfg[..21]) {
            return Some(cfg);
        }
        previous = Some(cfg);
    }
    None
}

// Both the full and the quick poll go through the native MCHOSE battery driver.
// Attach settings to its existing key, even if the configuration is temporarily unreadable.
pub(crate) fn attach_receiver(status: &mut crate::device::DeviceStatus, c: &HidColl) {
    if !matches(c, &status.name) || !status.has_live_state() {
        return;
    }
    let Ok(_lock) = super::super::IO_LOCK.lock() else { return };
    let dev = super::super::open_for_family(&DRIVER, c);
    let io = dev.as_ref().map(super::super::RealHidIo);
    let state = receiver_state(io.as_ref().map(|io| io as &dyn HidIo));
    status.mouse = Some(state.caps);
    status.dpi = state.dpi;
    super::super::remember_session(&status.key, FAMILY, c);
}

fn receiver_state(io: Option<&dyn HidIo>) -> OpenMouseState {
    let dpi = io.and_then(read).and_then(|cfg| stages(&cfg));
    let caps = MouseCaps {
        family: FAMILY.into(),
        model: "MCHOSE A7 Ultra".into(),
        connection: "2.4 GHz receiver".into(),
        dpi: Some((50, 42000, 50)),
        dpi_writable: dpi.is_some(),
        dpi_stages_max: A7_STAGES as u8,
        ..Default::default()
    };
    OpenMouseState { caps, dpi, battery: None }
}

pub(super) fn probe(io: &dyn HidIo) -> Option<OpenMouseState> {
    let state = receiver_state(Some(io));
    state.dpi.is_some().then_some(state)
}

pub(super) fn change(io: &dyn HidIo, edit: StageChange) -> Option<DpiState> {
    let mut cfg = read(io)?;
    let old = stages(&cfg)?;
    let mut active = old.active;
    let mut values: Vec<_> = old.stages.iter().map(|s| s.1).collect();
    if !apply_stage_change(&mut values, &mut active, edit, 50, 42000, 50, A7_STAGES) {
        return None;
    }
    if let StageChange::Remove(slot) = edit {
        let wired = usize::from(cfg[1] & 15);
        let new = (wired - usize::from(slot < wired)).min(values.len() - 1);
        cfg[1] = (cfg[1] & 0xf0) | new as u8;
    }
    cfg[2] = (cfg[2] & 0xf0) | active as u8;
    cfg[16] = values.len() as u8;
    for (dst, v) in cfg[4..16].chunks_exact_mut(2).zip(values) {
        dst.copy_from_slice(&v.to_le_bytes());
    }
    let expected = stages(&cfg)?;
    if old == expected {
        return Some(old);
    }
    let mut data = [CMD_WRITE_CFG; 64];
    data[1..].copy_from_slice(&cfg);
    if !io.set_feature_exact(&invert_frame(REPORT_LONG, 64, &data)) {
        return None;
    }
    io.pause(400);
    let after = read(io)?;
    let actual = stages(&after)?;
    (after[..3] == cfg[..3] && actual == expected).then_some(actual)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::openmouse::mock::{MockHid, coll};

    fn sim(accept: bool) -> MockHid {
        let mut data = [0x93; 64];
        data[..5].copy_from_slice(&[CMD_READ_CFG, 0, 0x30, 0x21, 0]);
        data[5..17].copy_from_slice(&[32, 3, 64, 6, 32, 3, 64, 6, 128, 12, 16, 164]);
        data[17] = 6;
        MockHid::new().on_feature(move |req, queue| {
            assert_eq!(req.len(), 65);
            assert_eq!(req[0], REPORT_LONG);
            match !req[1] {
                CMD_READ_CFG => queue.push_back(invert_frame(REPORT_LONG, 64, &data)),
                CMD_WRITE_CFG if accept => {
                    for (dst, src) in data[1..].iter_mut().zip(&req[2..]) {
                        *dst = !src;
                    }
                    assert_eq!(data[18..], [0x93; 46]);
                    assert_eq!(data[3] & 0xf0, 0x20);
                }
                CMD_WRITE_CFG => (),
                _ => panic!(),
            }
        })
    }

    #[test]
    fn only_a7_settings_interface() {
        let mut c = coll(0x5253, 0x1020, 0xff01, 1, 65, 65, 65);
        c.iface = 2;
        assert!(matches(&c, "MCHOSE A7 Ultra(RE)"));
        assert!(!matches(&c, "MCHOSE L7 Ultra(RE)"));
        assert!(!matches(&c, ""));
        c.usage_page = 0xff0b;
        assert!(!matches(&c, "MCHOSE A7 Ultra(RE)"));
    }

    #[test]
    fn startup_preserves_profile_on_config_timeout() {
        let missing = receiver_state(Some(&MockHid::new()));
        assert!(missing.dpi.is_none() && !missing.caps.dpi_writable);
        assert!(missing.caps.dpi.is_some());
        let next = receiver_state(Some(&sim(true)));
        assert!(next.caps.dpi_writable && next.dpi.is_some());
    }

    #[test]
    fn six_stages_and_verified_changes() {
        let io = sim(true);
        let p = probe(&io).unwrap();
        assert_eq!(p.dpi.unwrap().stages.len(), 6);
        assert_eq!(change(&io, StageChange::Select(5)).unwrap().active, 5);
        assert_eq!(change(&io, StageChange::Set { slot: 5, dpi: 550 }).unwrap().stages[5].1, 550);
        assert_eq!(change(&io, StageChange::Remove(0)).unwrap().active, 4);
        assert_eq!(change(&io, StageChange::Add(42000)).unwrap().stages[5].1, 42000);
        assert!(change(&io, StageChange::Add(600)).is_none());
        assert!(change(&io, StageChange::Set { slot: 0, dpi: 501 }).is_none());
        assert!(change(&sim(false), StageChange::Select(5)).is_none());
    }
}
