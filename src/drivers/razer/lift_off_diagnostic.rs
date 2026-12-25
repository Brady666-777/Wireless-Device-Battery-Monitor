//! Manual read-only probe for the stock Viper V2 Pro receiver.
use super::{DPI_IO, VIPER_V2_PRO_LIFT_OFF_REPLY_MS, VIPER_V2_PRO_RECEIVER, decode_lift_off_pair, exchange_feature_observed, next_stock_viper_lift_off_tid};
use crate::hid::{self, HidDev};

pub struct Report {
    pub command: u8,
    pub size: u8,
    pub tid: u8,
    pub reply: Option<[u8; 90]>,
    pub matches_request: bool,
}

impl Report {
    /// Full argument area, including bytes beyond the reported size.
    pub fn acknowledged_arguments(&self) -> Option<&[u8]> {
        let reply = self.reply.as_ref()?;
        (self.matches_request && reply[0] == 0x02).then_some(&reply[8..88])
    }
}

pub struct Readings {
    pub mode: [Report; 2],
    pub stored: Report,
}

#[derive(Clone, Copy)]
pub enum PairFields {
    Driver,
    Capture,
}

impl Readings {
    pub fn separate_mode(&self) -> bool {
        let mut mode = self.mode.iter().filter_map(Report::acknowledged_arguments).peekable();
        mode.peek().is_some() && mode.all(|args| args.starts_with(&[0x00, 0x04, 0x04]))
    }

    pub fn interpret_pair(&self, fields: PairFields) -> Option<[u8; 2]> {
        let args = self.stored.acknowledged_arguments()?;
        let start = match fields {
            PairFields::Driver => 3,
            // Both captured 5/4 replies ended their data with 04 03, with 03 past size 05.
            // This layout is diagnostic only and needs to match both independent reference reads.
            PairFields::Capture => 4,
        };
        decode_lift_off_pair([args[start], args[start + 1]])
    }
}

#[derive(Clone, Copy)]
pub enum ReadError {
    ReceiverUnavailable,
    IoUnavailable,
}

/// No setter or polling path is reachable from this probe. Razer getters use SetFeature
/// to deliver the read request and GetFeature to receive the corresponding response.
pub fn read() -> Result<Readings, ReadError> {
    let _io = DPI_IO.lock().map_err(|_| ReadError::IoUnavailable)?;
    let device = hid::enum_hid()
        .iter()
        .filter(|c| (c.vid, c.pid) == VIPER_V2_PRO_RECEIVER && c.feat_len() == 91 && c.iface <= 0)
        .find_map(HidDev::open_feature_only)
        .ok_or(ReadError::ReceiverUnavailable)?;

    Ok(Readings { mode: [request(&device, Getter::Mode), request(&device, Getter::ExtendedMode)], stored: request(&device, Getter::StoredThresholds) })
}

enum Getter {
    Mode,
    ExtendedMode,
    StoredThresholds,
}

fn request(device: &HidDev, getter: Getter) -> Report {
    let (command, tid, args): (u8, u8, &[u8]) = match getter {
        Getter::Mode => (0x8B, next_stock_viper_lift_off_tid(), &[0, 4, 0, 0]),
        Getter::ExtendedMode => (0x8B, next_stock_viper_lift_off_tid(), &[0, 4, 0, 0, 0]),
        Getter::StoredThresholds => (0x85, 0x1F, &[0; 5]),
    };
    let size = args.len() as u8;
    let mut report = Report { command, size, tid, reply: None, matches_request: false };
    exchange_feature_observed(device, tid, 0x0B, command, size, args, Some(VIPER_V2_PRO_LIFT_OFF_REPLY_MS), |raw, matches| {
        if matches || !report.matches_request {
            report.reply = Some(*raw);
            report.matches_request = matches;
        }
    });
    report
}
