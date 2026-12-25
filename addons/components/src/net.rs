//! The network's speed: what is kept of the last five minutes, and how a speed is written.
use crate::words::decimal;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How often the sensors are read.
pub const INTERVAL_MS: u64 = 2000;
/// Readings kept for the hover card: the last five minutes.
const LOG_WINDOW: Duration = Duration::from_secs(5 * 60);
pub const LOG_LEN: usize = (LOG_WINDOW.as_millis() as u64 / INTERVAL_MS) as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    start: Instant,
    end: Instant,
    bytes: (u64, u64),
    pub rate: (u64, u64),
}

impl Sample {
    pub fn new(start: Instant, end: Instant, bytes: (u64, u64)) -> Option<Self> {
        let secs = end.saturating_duration_since(start).as_secs_f64();
        let per_second = |bytes: u64| (bytes as f64 / secs).round() as u64;
        (secs > 0.0).then(|| Self { start, end, bytes, rate: (per_second(bytes.0), per_second(bytes.1)) })
    }
}

#[derive(Default)]
pub struct History(VecDeque<Sample>);

impl History {
    pub fn record(&mut self, sample: Sample) {
        // Keep complete measured intervals. Do not apportion bytes in the interval that straddles
        // the start of the window or report an interval longer than the window after a sleep.
        self.expire(sample.end);
        if sample.end.saturating_duration_since(sample.start) <= LOG_WINDOW {
            self.0.push_back(sample);
        }
        if self.0.len() > LOG_LEN {
            self.0.pop_front();
        }
    }

    pub fn expire(&mut self, now: Instant) {
        while self.0.front().is_some_and(|old| now.saturating_duration_since(old.start) > LOG_WINDOW) {
            self.0.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn rates(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.0.iter().map(|sample| sample.rate)
    }

    pub fn total(&self) -> Option<(u64, u64)> {
        let mut samples = self.0.iter();
        let first = samples.next()?.bytes;
        Some(samples.fold(first, |(down, up), sample| (down.saturating_add(sample.bytes.0), up.saturating_add(sample.bytes.1))))
    }
}

pub fn traffic_text(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let units = ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    let exponent = ((bytes.ilog2() / 10) as usize).min(units.len());
    let value = bytes as f64 / (1u64 << (exponent * 10)) as f64;
    format!("{} {}", decimal(value, 1), units[exponent - 1])
}

/// "0B/s", "55.0K/s", "949K/s", "1.2M/s", "112M/s", "5.0G/s": the unit alone, with "/s" after it
/// and one decimal while the figure is below 100.
pub fn speed_text(bytes: u64) -> String {
    let (kb, mb, gb) = (bytes as f64 / 1024.0, bytes as f64 / (1024.0 * 1024.0), bytes as f64 / (1024.0 * 1024.0 * 1024.0));
    let (value, unit) = if bytes < 1024 {
        return format!("{bytes}B/s");
    } else if kb < 999.5 {
        (kb, "K")
    } else if mb < 999.5 {
        (mb, "M")
    } else {
        (gb, "G")
    };
    if value < 99.95 {
        format!("{}{unit}/s", decimal(value, 1))
    } else {
        format!("{value:.0}{unit}/s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_speed_is_counted_between_two_reads() {
        assert_eq!([0, 971_776, 1_258_291, 117_440_512].map(speed_text), ["0B/s", "949K/s", "1.2M/s", "112M/s"]);
        assert_eq!(speed_text(5_368_709_120), "5.0G/s");
        // Below 100 the figure keeps one decimal, at or above it none.
        assert_eq!(speed_text(56_320), "55.0K/s");
        assert_eq!(speed_text(104_857_600), "100M/s");
        assert_eq!(traffic_text(3 << 20), "3.0 MiB");
    }

    #[test]
    fn traffic_expires_by_elapsed_time_and_does_not_integrate_rounded_rates() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut history = History::default();
        history.record(Sample::new(at(0), at(2), (11, 9)).unwrap());
        history.record(Sample::new(at(2), at(7), (7, 13)).unwrap());
        assert_eq!(history.total(), Some((18, 22)));
        assert_eq!(history.rates().collect::<Vec<_>>(), [(6, 5), (1, 3)]);
        history.record(Sample::new(at(300), at(301), (2, 3)).unwrap());
        assert_eq!(history.total(), Some((9, 16)));
        history.expire(at(303)); // no new sample arrived
        assert_eq!(history.total(), Some((2, 3)));
        history.clear();
        assert_eq!(history.total(), None);
    }
}
