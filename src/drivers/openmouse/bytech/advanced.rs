use super::*;
use crate::drivers::via_dongle::WaveSession;

pub const HW: (u16, u16) = (0x372e, 0x1026);

// Dashboard and taskbar have separate HID handles. Protect the entire read/modify/read sequence.
pub(crate) fn lock(hw: (u16, u16)) -> Option<Option<WaveSession>> {
    if hw != HW {
        return Some(None);
    }
    WaveSession::named(windows::core::w!("Local\\BatteryHub.Eweadn.1026"), 2000).map(Some)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkMode {
    Normal,
    HighSpeed,
    Gaming,
    Berserk,
}

impl WorkMode {
    pub const ALL: [Self; 4] = [Self::Normal, Self::HighSpeed, Self::Gaming, Self::Berserk];

    // E HUB Bytech getSensorInfo (4F/40). Bit 2 has priority over the
    // high bits. A legacy high pair of 11 also decodes as Berserk.
    fn read(flags: u8) -> Self {
        if flags & 4 != 0 { Self::Berserk } else { Self::ALL[usize::from(flags >> 6)] }
    }

    fn flags(self, current: u8) -> u8 {
        let bits = match self {
            Self::Normal => 0,
            Self::HighSpeed => 0x40,
            Self::Gaming => 0x80,
            Self::Berserk => 4,
        };
        (current & !0xc4) | bits
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub mode: WorkMode,
    pub debounce: u8,
    pub motion: bool,
    pub smoothing: bool,
    pub angle: bool,
}

#[derive(Clone, Copy)]
pub enum Edit {
    Mode(WorkMode),
    Debounce(u8),
    Motion(bool),
    Smoothing(bool),
    Angle(bool),
}

fn settings(s: Sensor) -> Option<Settings> {
    (matches!(s.lod, 1 | 2) && s.debounce <= 60).then_some(Settings {
        mode: WorkMode::read(s.flags),
        debounce: s.debounce,
        motion: s.flags & 32 != 0,
        smoothing: s.flags & 16 != 0,
        angle: s.flags & 1 != 0,
    })
}

fn exchange(io: &dyn HidIo, edit: Option<Edit>) -> Option<Settings> {
    let mut s = read_sensor(io)?;
    let before = settings(s)?;
    let Some(edit) = edit else { return Some(before) };
    let set = |flags: u8, mask: u8, on: bool| if on { flags | mask } else { flags & !mask };
    match edit {
        Edit::Mode(mode) => s.flags = mode.flags(s.flags),
        Edit::Debounce(ms) => s.debounce = ms,
        Edit::Motion(on) => s.flags = set(s.flags, 32, on),
        Edit::Smoothing(on) => s.flags = set(s.flags, 16, on),
        Edit::Angle(on) => s.flags = set(s.flags, 1, on),
    }
    let expected = settings(s)?;
    if expected == before {
        return Some(before);
    }
    let packet = if matches!(edit, Edit::Mode(_)) {
        // setPerformance writes only the flags, including the three existing filters.
        frame(1, 0x31, 0x35, 5, &[s.flags])
    } else {
        frame(3, 0x32, 0x35, 3, &[s.lod, s.debounce, s.flags])
    };
    let _ = ask(io, &packet);
    let after = read_sensor(io)?;
    (after.lod == s.lod && after.flags == s.flags && after.debounce == s.debounce).then_some(expected)
}

pub fn configure(edit: Option<Edit>) -> Option<Settings> {
    let _guard = lock(HW)?;
    let colls = crate::hid::enum_hid();
    let mut devices = colls.iter().filter(|c| (c.vid, c.pid) == HW && DRIVER.matches(c));
    let c = devices.next()?;
    if devices.next().is_some() {
        return None;
    }
    let dev = crate::hid::HidDev::open_feature_only(c)?;
    exchange(&super::super::RealHidIo(&dev), edit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::openmouse::mock::MockHid;

    fn device(confirm: bool) -> MockHid {
        let mut state = [2, 6, 0xc2];
        MockHid::new().on_feature(move |req, q| {
            let mut r = req.to_vec();
            if req[5..7] == [0x35, 5] {
                assert_eq!(req, frame(1, 0x31, 0x35, 5, &[req[7]]));
                if confirm {
                    state[2] = req[7];
                }
            } else if req[4] == 0x32 {
                if confirm {
                    state.copy_from_slice(&req[7..10]);
                }
            } else {
                assert_eq!(req, sensor_query());
                r[8] = 0x11;
                r[9..12].copy_from_slice(&state);
            }
            q.push_back(r);
        })
    }

    #[test]
    fn modes_preserve_filters_and_need_a_separate_sensor_reply() {
        let io = device(true);
        assert_eq!(exchange(&io, None).unwrap().mode, WorkMode::Berserk);
        assert_eq!(io.sent_features.borrow().len(), 1);
        assert_eq!(WorkMode::read(0x84), WorkMode::Berserk);
        for edit in [Edit::Motion(true), Edit::Angle(true), Edit::Smoothing(true)] {
            exchange(&io, Some(edit)).unwrap();
        }
        for (mode, flags) in WorkMode::ALL.into_iter().zip([0x33, 0x73, 0xb3, 0x37]) {
            let start = io.sent_features.borrow().len();
            let got = exchange(&io, Some(Edit::Mode(mode))).unwrap();
            assert_eq!(got.mode, mode);
            assert!(got.motion && got.angle && got.smoothing);
            assert_eq!(&io.sent_features.borrow()[start..], &[sensor_query(), frame(1, 0x31, 0x35, 5, &[flags]), sensor_query()]);
        }
        let count = io.sent_features.borrow().len();
        exchange(&io, Some(Edit::Mode(WorkMode::Berserk))).unwrap();
        assert_eq!(io.sent_features.borrow().len(), count + 1);
        assert_eq!(exchange(&io, Some(Edit::Debounce(12))).unwrap().mode, WorkMode::Berserk);
        assert!(exchange(&device(false), Some(Edit::Mode(WorkMode::Normal))).is_none());
    }

    #[test]
    fn read_only_then_change_one_field_and_verify() {
        let io = device(true);
        assert_eq!(exchange(&io, None).unwrap().debounce, 6);
        assert_eq!(io.sent_features.borrow().len(), 1);
        for edit in [Edit::Motion(true), Edit::Angle(true), Edit::Smoothing(true), Edit::Debounce(60)] {
            exchange(&io, Some(edit)).unwrap();
        }
        let block = read_sensor(&io).unwrap();
        assert_eq!((block.flags, block.debounce, block.lod), (0xf3, 60, 2));
        assert!(exchange(&io, Some(Edit::Debounce(61))).is_none());
        assert_eq!(io.sent_features.borrow().iter().filter(|r| r[4] == 0x32).count(), 4);
        assert!(exchange(&device(false), Some(Edit::Motion(true))).is_none());
    }
}
