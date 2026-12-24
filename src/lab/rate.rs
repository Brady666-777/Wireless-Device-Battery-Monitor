//! An opt-in test of relative motion events delivered by Windows.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Rate {
    pub running: bool,
    pub hz: usize,
    pub graph: VecDeque<usize>,
    pub timing: Option<(f64, f64)>,
    pub estimate: Option<usize>,
    pub(super) source: Option<usize>,
    ticks: VecDeque<(Instant, Option<f64>)>,
    last_move: Option<Instant>,
    chart_at: Option<Instant>,
    candidate: Option<(usize, Instant)>,
    best: Option<(usize, Option<(f64, f64)>)>,
}

fn nominal(hz: usize) -> Option<usize> {
    [125usize, 250, 500, 1000, 2000, 4000, 8000].into_iter().find(|rate| hz.abs_diff(*rate) * 100 <= rate * 15)
}

impl Rate {
    pub fn toggle(&mut self) {
        if self.running {
            self.stop();
        } else {
            *self = Self { running: true, ..Default::default() };
        }
    }
    pub fn stop(&mut self) {
        if !self.running {
            return;
        }
        self.running = false;
        self.ticks = VecDeque::new();
        if let Some((hz, timing)) = self.best {
            self.hz = hz;
            self.timing = timing;
        }
    }
    pub fn motion(&mut self, source: usize, now: Instant, precise: bool) {
        // Bind each run to the first mouse that moves. Other mice cannot
        // inflate the rate or invalidate an otherwise good measurement.
        if !self.running || *self.source.get_or_insert(source) != source {
            return;
        }
        let dt = self.last_move.and_then(|t| precise.then(|| now.duration_since(t).as_secs_f64() * 1000.)).filter(|ms| *ms > 0. && *ms <= 50.);
        self.last_move = precise.then_some(now);
        self.ticks.push_back((now, dt));
        if self.ticks.len() > 32000 {
            self.ticks.pop_front();
        }
    }
    pub fn tick(&mut self, now: Instant) -> bool {
        if !self.running || self.chart_at.is_some_and(|t| now.duration_since(t) < Duration::from_millis(100)) {
            return false;
        }
        self.chart_at = Some(now);
        while self.ticks.front().is_some_and(|(t, _)| now.duration_since(*t) >= Duration::from_secs(1)) {
            self.ticks.pop_front();
        }
        self.hz = self.ticks.len();
        // Reject partial seconds and bursts. Require movement in all ten
        // 100 ms slices, then the same nominal rate for at least 300 ms.
        let mut occupied = 0u16;
        let (mut n, mut sum, mut sq) = (0usize, 0., 0.);
        for &(time, delta) in &self.ticks {
            occupied |= 1 << (now.duration_since(time).as_millis() / 100);
            if let Some(dt) = delta {
                n += 1;
                sum += dt;
                sq += dt * dt;
            }
        }
        self.timing = (n >= 5).then(|| {
            let avg = sum / n as f64;
            (avg, (sq / n as f64 - avg * avg).max(0.).sqrt())
        });
        if occupied == 0x3ff
            && let Some(rate) = nominal(self.hz)
        {
            match self.candidate {
                Some((v, since)) if v == rate => {
                    if now.duration_since(since) >= Duration::from_millis(300) && self.best.is_none_or(|(v, _)| self.hz > v) {
                        self.best = Some((self.hz, self.timing));
                        self.estimate = Some(rate);
                    }
                }
                _ => self.candidate = Some((rate, now)),
            }
        } else {
            self.candidate = None;
        }
        self.graph.push_back(self.hz);
        if self.graph.len() > 60 {
            self.graph.pop_front();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bursts_and_other_mice_do_not_contribute_to_a_result() {
        let mut r = Rate::default();
        let now = Instant::now();
        r.motion(1, now, true);
        assert!(r.ticks.is_empty() && !r.tick(now));
        r.toggle();
        for _ in 0..1777 {
            r.motion(1, now, false);
        }
        for i in 0..7 {
            r.tick(now + Duration::from_millis(100 * i));
        }
        assert!(r.estimate.is_none() && r.timing.is_none());
        r.motion(2, now + Duration::from_secs(1), true);
        assert!(r.running && r.estimate.is_none());
        r.tick(now + Duration::from_secs(1));
        assert_eq!(r.hz, 0);
        r.toggle();
        r.toggle();
        r.motion(2, now, true);
        assert_eq!(r.source, Some(2));
    }
    #[test]
    fn sustained_rate_is_an_estimate_and_stop_freezes_the_result() {
        let now = Instant::now();
        let mut r = Rate::default();
        r.toggle();
        for i in 1..=28 {
            let time = now + Duration::from_millis(50 * i);
            for _ in 0..89 {
                r.motion(1, time, false);
                r.motion(2, time, false);
            }
            r.tick(time);
            if i < 20 {
                assert!(r.estimate.is_none());
            }
        }
        assert!(r.running);
        assert_eq!(r.hz, 1780);
        assert_eq!(r.estimate, Some(2000));
        assert_eq!(nominal(1777), Some(2000));
        assert_eq!(nominal(1450), None);
        r.tick(now + Duration::from_secs(4));
        r.stop();
        r.motion(1, now + Duration::from_secs(5), true);
        assert!(!r.tick(now + Duration::from_secs(5)));
        assert_eq!((r.hz, r.estimate), (1780, Some(2000)));
        r.toggle();
        assert!(r.graph.is_empty() && r.estimate.is_none());
    }
}
