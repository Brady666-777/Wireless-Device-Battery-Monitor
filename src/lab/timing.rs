//! Repeat detection shared by the focused keyboard and mouse tests.
use super::*;
use std::time::Duration;

pub(in super::super) const FAST: Duration = Duration::from_millis(20);
pub(in super::super) const SUSPECT: Duration = Duration::from_millis(5);

/// Instant uses QPC on Windows. The coarse message clock is only a veto for
/// clearly stale input, never a measurement of a release-to-press interval.
pub(in super::super) fn stamp(now: Instant) -> Option<Instant> {
    let posted = unsafe { GetMessageTime() } as u32;
    let current = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
    fresh(now, current, posted)
}

fn fresh(now: Instant, current: u32, posted: u32) -> Option<Instant> {
    // Allow one coarse clock tick. Delayed dispatch can compress a long gap.
    (current.wrapping_sub(posted) <= 16).then_some(now)
}

pub(in super::super) fn gap(up: Option<Instant>, down: Option<Instant>) -> Option<Duration> {
    down?.checked_duration_since(up?).filter(|d| !d.is_zero())
}

pub(in super::super) fn milliseconds(d: Duration) -> String {
    // Don't display 5.0 for a gap in the >5 category or 20.0 for a normal gap.
    let tenths = d.as_nanos().div_ceil(100_000);
    let value = if tenths % 10 == 0 { (tenths / 10).to_string() } else { crate::i18n::decimal(tenths as f64 / 10., 1) };
    format!("{} {}", value, tr("ms"))
}

pub(in super::super) fn normal_ink(dark: bool) -> COLORREF {
    gui::colour(if dark { 0x46df9b } else { 0x087545 })
}

pub(in super::super) fn hint() -> String {
    trf(
        "Up to {short} ms after release may be chatter. Over {short} to {fast} ms is a quick repeat. Last gap in parentheses.",
        &[("short", &SUSPECT.as_millis().to_string()), ("fast", &FAST.as_millis().to_string())],
    )
}

#[derive(Default)]
pub(in super::super) struct Bucket {
    pub count: u64,
    pub last: Duration,
}

impl Bucket {
    pub fn label(&self) -> String {
        if self.count == 0 { "0".into() } else { format!("{} ({})", self.count, milliseconds(self.last)) }
    }
}

#[derive(Default)]
pub(in super::super) struct Repeats {
    pub fast: Bucket,
    pub suspect: Bucket,
}

impl Repeats {
    pub fn observe(&mut self, pause: Duration) {
        let bucket = if pause <= SUSPECT {
            &mut self.suspect
        } else if pause <= FAST {
            &mut self.fast
        } else {
            return;
        };
        bucket.count += 1;
        bucket.last = pause;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_boundaries_and_partial_milliseconds_do_not_overlap() {
        let mut r = Repeats::default();
        for us in [1, 4200, 5000, 5001, 15625, 20000, 20001, 24000] {
            r.observe(Duration::from_micros(us));
        }
        assert_eq!((r.suspect.count, r.suspect.last), (3, SUSPECT));
        assert_eq!((r.fast.count, r.fast.last), (3, FAST));
    }
    #[test]
    fn coarse_clock_cannot_turn_a_normal_gap_into_a_repeat() {
        let now = Instant::now();
        for (us, tick) in [(4000, 0), (8000, 16), (24000, 15)] {
            let up = fresh(now, 0, 0);
            let down = fresh(now + Duration::from_micros(us), tick, tick);
            assert_eq!(gap(up, down), Some(Duration::from_micros(us)));
        }
        assert_eq!(fresh(now, 1, u32::MAX - 14), Some(now));
        assert_eq!(fresh(now, 32, 1), None);
        assert!(gap(Some(now), Some(now)).is_none());
        assert!(gap(None, Some(now)).is_none());
    }
}
