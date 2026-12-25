//! Statistics of one device from its battery history (see history.rs): discharge and charge
//! sessions, average rates, estimated battery life and time left.
//!
//! Everything comes from real readings. A session never spans a gap in monitoring (the START
//! flag), short or tiny sessions are left out (a 1 % step over a few minutes says nothing about
//! the rate), and a figure is None when there is not enough data for it; the dashboard then says
//! so instead of showing a made-up number.
use crate::history::{Point, START};

/// A discharge session counts from this length on, whatever its drop: a slow device (a mouse
/// losing 1 % an hour) drops only a few percent between two restarts of BatteryHub, so the drops
/// are added up over the sessions instead.
pub const MIN_DISCHARGE_SECS: u64 = 30 * 60;
/// The discharge figures need this total drop over the counted sessions (and MIN_TOTAL_SECS).
pub const MIN_DROP: u8 = 5;
/// A charge session counts for the rate from this rise and this length on.
pub const MIN_RISE: u8 = 5;
pub const MIN_CHARGE_SECS: u64 = 5 * 60;
/// Averages need this much measured time in total.
pub const MIN_TOTAL_SECS: u64 = 3600;
/// A discharge session counts half as much once it ended this long before the newest reading, a
/// quarter after twice as long, and so on: the figures follow how the device is used now.
pub const HALF_LIFE_SECS: u64 = 7 * 24 * 3600;

/// The level never really moves this far (percent) between two readings by itself, unless the device
/// reports in steps nearly as large (see `jumps`).
pub const JUMP: u8 = 10;
/// Nor this fast (percent per hour), on battery and on power.
const JUMP_RATE: (f64, f64) = (60.0, 200.0);
/// A session that drained this many times faster or slower than usual is left out.
pub const ODD_TIMES: f64 = 3.0;

/// One stretch on battery or on power, between two readings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Session {
    pub start: u64,
    pub end: u64,
    pub from: u8,
    pub to: u8,
    /// Charge sessions: reached 100 % or the device said "full".
    pub completed: bool,
}

impl Session {
    pub fn secs(&self) -> u64 {
        self.end.saturating_sub(self.start)
    }
    /// Percent per hour (positive: charging, negative: discharging).
    pub fn rate(&self) -> f64 {
        let h = self.secs() as f64 / 3600.0;
        if h <= 0.0 { 0.0 } else { (self.to as f64 - self.from as f64) / h }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    /// Every session on battery (oldest first), counted or not.
    pub discharges: Vec<Session>,
    /// Every session on power (oldest first).
    pub charges: Vec<Session>,
    /// Average drop while on battery, % per hour.
    pub discharge_rate: Option<f64>,
    /// The slow and the fast rate of the sessions, when they are far apart: the time left is
    /// somewhere between the two.
    pub spread: Option<(f64, f64)>,
    /// Average rise while charging, % per hour.
    pub charge_rate: Option<f64>,
    /// 100 % to 0 % at the average rate, in hours.
    pub battery_life_h: Option<f64>,
    /// From the current level to 0 % at the average rate (only while on battery), in hours.
    pub remaining_h: Option<f64>,
    /// 0 % to 100 % at the average charge rate, in hours.
    pub full_charge_h: Option<f64>,
    /// From the current level to 100 % (only while charging), in hours.
    pub to_full_h: Option<f64>,
    /// Average length of the charge sessions that counted, in hours.
    pub avg_charge_session_h: Option<f64>,
    /// End of the last charge session.
    pub last_charged: Option<u64>,
    pub readings: usize,
    /// Time covered by readings (gaps left out), in seconds.
    pub monitored_secs: u64,
    pub first_reading: Option<u64>,
}

/// Splits a run of points of one state into a session (first point to last point).
fn session(run: &[Point], charge: bool) -> Option<Session> {
    let (first, last) = (run.first()?, run.last()?);
    let to = if charge { run.iter().map(|p| p.level).max()? } else { last.level };
    // A charge session ends when it reached its highest level (the time on the charger after
    // that is "full", not charging).
    let end = if charge { run.iter().find(|p| p.level == to).map(|p| p.t)? } else { last.t };
    let completed = charge && (to >= 100 || run.iter().any(|p| p.full()));
    Some(Session { start: first.t, end, from: first.level, to, completed })
}

/// Whether a discharge session is used for the averages.
pub fn counts_discharge(s: &Session) -> bool {
    s.secs() >= MIN_DISCHARGE_SECS
}

/// Whether a charge session is used for the averages.
pub fn counts_charge(s: &Session) -> bool {
    s.to >= s.from.saturating_add(MIN_RISE) && s.secs() >= MIN_CHARGE_SECS
}

/// The usual change of the level between two readings, in percent: 1 for most devices, 25 for one
/// that knows only four levels.
fn usual_step(pts: &[Point]) -> u8 {
    let mut steps: Vec<u8> = pts.windows(2).filter(|w| !w[1].starts()).map(|w| w[0].level.abs_diff(w[1].level)).filter(|&d| d > 0).collect();
    steps.sort_unstable();
    steps.get(steps.len() / 2).copied().unwrap_or(1)
}

/// From `a` to `b` the reading jumped (a new calibration, a wrong reading, a charge nobody
/// reported): neither use nor charging moves the level like that, so it says nothing about the rate.
fn jumps(a: &Point, b: &Point, usual: u8, charging: bool) -> bool {
    let step = a.level.abs_diff(b.level);
    let hours = b.t.saturating_sub(a.t).max(60) as f64 / 3600.0;
    step > JUMP.max(usual.saturating_mul(3)) && f64::from(step) / hours > if charging { JUMP_RATE.1 } else { JUMP_RATE.0 }
}

/// The rate below which `share` of the weight lies; `all`: rates and their weights, sorted.
fn weighted(all: &[(f64, f64)], share: f64) -> f64 {
    let mut left = all.iter().map(|r| r.1).sum::<f64>() * share;
    all.iter().find(|r| { left -= r.1; left <= 0.0 }).or(all.last()).map_or(0.0, |r| r.0)
}

/// `sessions` without those far off the usual rate, and the slow and fast rate when what is left
/// still differs a lot. `slack`: the percent a session may be off just because levels are rounded.
fn usual_sessions<'a>(sessions: &[&'a Session], weight: impl Fn(&Session) -> f64, slack: f64) -> (Vec<&'a Session>, Option<(f64, f64)>) {
    let drop = |s: &Session| f64::from(s.from) - f64::from(s.to);
    let rates = |list: &[&Session]| {
        let mut all: Vec<(f64, f64)> = list.iter().map(|s| (-s.rate(), weight(s))).collect();
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        all
    };
    // Two that disagree do not tell which of them is the odd one.
    let usual = weighted(&rates(sessions), 0.5);
    if sessions.len() < 3 || usual <= 0.0 {
        return (sessions.to_vec(), None);
    }
    let expected = |s: &Session| usual * s.secs() as f64 / 3600.0;
    let kept: Vec<&Session> = sessions.iter().copied().filter(|s| (expected(s) / ODD_TIMES - slack..=expected(s) * ODD_TIMES + slack).contains(&drop(s))).collect();
    // A session of a percent or two has no rate worth comparing.
    let telling: Vec<&Session> = kept.iter().copied().filter(|s| drop(s) > slack).collect();
    let all = rates(&telling);
    let (slow, fast) = (weighted(&all, 0.2), weighted(&all, 0.8));
    (kept, (telling.len() >= 3 && fast >= slow * 2.0).then_some((slow, fast)))
}

/// Statistics of `pts` (oldest first, as History::series returns them). `current` is the
/// device's level and charging state right now, if it is connected.
pub fn compute(pts: &[Point], current: Option<(i32, bool)>) -> Stats {
    let mut st = Stats { readings: pts.len(), first_reading: pts.first().map(|p| p.t), ..Default::default() };
    // A 0 % reading right before a real level is the device not having reported yet (a headset
    // whose dongle just woke up): left in, that session "rose" by the whole battery and cancelled
    // every drop measured. The gap it opened stays a gap.
    let mut clean: Vec<Point> = Vec::with_capacity(pts.len());
    let mut carry_start = false;
    for (i, p) in pts.iter().enumerate() {
        if p.level == 0 && !p.charging() && pts.get(i + 1).is_some_and(|n| !n.starts() && n.level >= MIN_DROP) {
            carry_start |= p.starts();
            continue;
        }
        let flags = if std::mem::take(&mut carry_start) { p.flags | START } else { p.flags };
        clean.push(Point { flags, ..*p });
    }
    let pts = &clean[..];
    let usual = usual_step(pts);
    // Runs: consecutive points of the same state within one stretch of monitoring.
    // Right after a charge a device keeps reporting the level it reached for a while (the reading
    // settles before it moves), also across times it was off: a discharge only counts from its
    // first change of level after a charge, or those hours would count as hours without any drop.
    let mut settling = false;
    // Some devices clear the charging bit when their full indicator comes on.
    let on_power = |p: &Point| p.charging() || p.full();
    let mut i = 0;
    while i < pts.len() {
        let charging = on_power(&pts[i]);
        let mut j = i + 1;
        while j < pts.len() && !pts[j].starts() && on_power(&pts[j]) == charging {
            j += 1;
        }
        // The next reading in the same stretch shows when this state ended: a discharge run ends
        // at the first reading on power (the level there is still the battery's), so it counts.
        let mut run: Vec<Point> = pts[i..j].to_vec();
        if !charging && j < pts.len() && !pts[j].starts() {
            // By the first reading on power the level may already have gone up: the run ends
            // there with its own last level, never with the charger's.
            let last = run[run.len() - 1].level;
            run.push(Point { flags: 0, level: pts[j].level.min(last), ..pts[j] });
        }
        if charging {
            settling = true;
        } else if settling {
            match run.iter().position(|p| p.level != run[0].level) {
                Some(m) => {
                    settling = false;
                    run.drain(..m);
                }
                None => run.clear(),
            }
        }
        if charging {
            // Put on power, many devices read higher at once: the charge counts from there.
            while run.len() > 2 && jumps(&run[0], &run[1], usual, true) {
                run.remove(0);
            }
            st.charges.extend(session(&run, true).filter(|_| run.len() > 1));
        } else {
            // A jump ends a session, and the next one starts after it.
            st.discharges.extend(run.chunk_by(|a, b| !jumps(a, b, usual, false)).filter(|part| part.len() > 1).filter_map(|part| session(part, false)));
        }
        i = j;
    }
    // Monitored time: sum of the stretches.
    let mut seg_start = None;
    let mut prev: Option<&Point> = None;
    for p in pts {
        if p.starts() || seg_start.is_none() {
            if let (Some(s), Some(e)) = (seg_start, prev) {
                st.monitored_secs += e.t.saturating_sub(s);
            }
            seg_start = Some(p.t);
        }
        prev = Some(p);
    }
    if let (Some(s), Some(e)) = (seg_start, prev) {
        st.monitored_secs += e.t.saturating_sub(s);
    }

    let newest = pts.last().map_or(0, |p| p.t);
    let recent = |s: &Session| 0.5f64.powf(newest.saturating_sub(s.end) as f64 / HALF_LIFE_SECS as f64);
    // A session that ends a little higher than it started (a reading jumping back by 1 %) counts
    // with that rise, so such steps cancel out instead of only the drops being added up.
    let total = |list: &[&Session]| list.iter().fold((0i64, 0u64), |(d, t), s| (d + s.from as i64 - s.to as i64, t + s.secs()));
    let enough = |(drop, secs): (i64, u64)| secs >= MIN_TOTAL_SECS && drop >= MIN_DROP as i64;
    let counted: Vec<&Session> = st.discharges.iter().filter(|s| counts_discharge(s)).collect();
    let (kept, spread) = usual_sessions(&counted, |s| recent(s) * s.secs() as f64, f64::from(usual) * 1.5 + 1.5);
    let kept = if enough(total(&kept)) { kept } else { counted };
    let (drop, secs) = total(&kept);
    if enough((drop, secs)) {
        // The thresholds above count everything measured; the rate itself prefers what is recent.
        let (wdrop, whours) = kept.iter().fold((0f64, 0f64), |(d, h), s| {
            let w = recent(s);
            (d + w * (s.from as f64 - s.to as f64), h + w * s.secs() as f64 / 3600.0)
        });
        // Only rises in the recent sessions (a reading creeping back up): the plain average then.
        let rate = if wdrop > 0.0 { wdrop / whours } else { drop as f64 / (secs as f64 / 3600.0) };
        st.spread = spread;
        st.discharge_rate = Some(rate);
        st.battery_life_h = Some(100.0 / rate);
        if let Some((level, false)) = current
            && level >= 0
        {
            st.remaining_h = Some(level as f64 / rate);
        }
    }
    let counted_chg: Vec<&Session> = st.charges.iter().filter(|s| counts_charge(s)).collect();
    let (rise, secs) = counted_chg.iter().fold((0u64, 0u64), |(r, t), s| (r + (s.to - s.from) as u64, t + s.secs()));
    if !counted_chg.is_empty() && rise >= MIN_RISE as u64 && secs > 0 {
        let rate = rise as f64 / (secs as f64 / 3600.0);
        st.charge_rate = Some(rate);
        st.full_charge_h = Some(100.0 / rate);
        st.avg_charge_session_h = Some(secs as f64 / 3600.0 / counted_chg.len() as f64);
        if let Some((level, true)) = current
            && (0..100).contains(&level)
        {
            st.to_full_h = Some((100 - level) as f64 / rate);
        }
    }
    st.last_charged = st.charges.iter().filter(|s| s.to > s.from || s.completed).map(|s| s.end).max();
    st
}

/// An early estimate needs this much measured time (on battery, or charging) and this change: a
/// single 1 % step over a few minutes gave wild figures.
pub const EARLY_MIN_SECS: u64 = 30 * 60;
pub const EARLY_MIN_CHANGE: u8 = 2;

/// The rate behind the time left and the card's forecast, in % per hour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Estimate {
    pub rate: f64,
    /// Not the average above (too little data for it yet), but every measured stretch so far:
    /// available from the first 2 % and half an hour on, and more exact the longer the device is measured.
    pub early: bool,
    /// Measured time it is based on, in seconds.
    pub secs: u64,
}

impl Stats {
    /// The discharge rate to estimate with: the average when there is one, else an early one.
    pub fn discharge_estimate(&self) -> Option<Estimate> {
        if let Some(rate) = self.discharge_rate {
            let secs = self.discharges.iter().filter(|s| counts_discharge(s)).map(|s| s.secs()).sum();
            return Some(Estimate { rate, early: false, secs });
        }
        let (drop, secs) = self.discharges.iter().fold((0i64, 0u64), |(d, t), s| (d + s.from as i64 - s.to as i64, t + s.secs()));
        (drop >= i64::from(EARLY_MIN_CHANGE) && secs >= EARLY_MIN_SECS).then(|| Estimate { rate: drop as f64 / (secs as f64 / 3600.0), early: true, secs })
    }

    /// The charge rate to estimate with: the average when there is one, else an early one.
    pub fn charge_estimate(&self) -> Option<Estimate> {
        if let Some(rate) = self.charge_rate {
            let secs = self.charges.iter().filter(|s| counts_charge(s)).map(|s| s.secs()).sum();
            return Some(Estimate { rate, early: false, secs });
        }
        let (rise, secs) = self.charges.iter().fold((0u64, 0u64), |(r, t), s| (r + s.to.saturating_sub(s.from) as u64, t + s.secs()));
        (rise >= u64::from(EARLY_MIN_CHANGE) && secs >= EARLY_MIN_SECS).then(|| Estimate { rate: rise as f64 / (secs as f64 / 3600.0), early: true, secs })
    }

    /// Hours until empty (on battery) or until full (charging) from `level`, and the estimate used.
    pub fn time_left(&self, level: i32, charging: bool) -> Option<(f64, Estimate)> {
        if !(0..=100).contains(&level) || (charging && level >= 100) {
            return None;
        }
        let e = if charging { self.charge_estimate()? } else { self.discharge_estimate()? };
        let left = if charging { 100 - level } else { level };
        (e.rate > 0.0).then(|| (left as f64 / e.rate, e))
    }
}

/// The level expected `dt` seconds after `level`, going down (or up while charging) at `rate`
/// % per hour, within 0..100.
pub fn project(level: f64, rate: f64, charging: bool, dt: u64) -> f64 {
    let d = rate * dt as f64 / 3600.0;
    if charging { (level + d).min(100.0) } else { (level - d).max(0.0) }
}

/// The reading that holds at `t`: the last one at or before it, if `t` lies inside a measured
/// stretch. The last stretch counts up to `open_until` (now, while the device is read).
pub fn level_at(pts: &[Point], t: u64, open_until: u64) -> Option<Point> {
    let i = pts.partition_point(|p| p.t <= t).checked_sub(1)?;
    let p = pts[i];
    match pts.get(i + 1) {
        Some(next) if next.starts() && t > p.t => None,
        Some(_) => Some(p),
        None => (t == p.t || t <= open_until).then_some(p),
    }
}

/// "3 h 20 min", "45 min", "2 d 4 h" - rounded to what the data supports.
pub fn fmt_hours(h: f64) -> String {
    use crate::i18n::tr;
    let mins = (h * 60.0).round() as i64;
    if mins < 1 {
        tr("under 1 min")
    } else if mins < 60 {
        format!("{mins} {}", tr("min"))
    } else if mins < 48 * 60 {
        let (hh, mm) = (mins / 60, mins % 60);
        // Over 10 h, minutes are noise: round to the hour.
        if hh >= 10 || mm == 0 { format!("{} {}", (mins + 30) / 60, tr("h")) } else { format!("{hh} {} {mm} {}", tr("h"), tr("min")) }
    } else {
        let hh = (mins + 30) / 60;
        if hh % 24 == 0 { format!("{} {}", hh / 24, tr("d")) } else { format!("{} {} {} {}", hh / 24, tr("d"), hh % 24, tr("h")) }
    }
}

/// "12.5 %/h", "0.8 %/h".
pub fn fmt_rate(r: f64) -> String {
    if r >= 10.0 { format!("{r:.0} %/h") } else { format!("{} %/h", crate::i18n::decimal(r, 1)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{CHARGING, FULL};

    fn p(t_min: u64, level: u8, flags: u8) -> Point {
        Point { t: t_min * 60, level, flags }
    }

    #[test]
    fn recent_use_weighs_more_than_old_use() {
        // 10 %/h four weeks ago, 2 %/h now: both over two hours.
        let day = 24 * 60;
        let pts = [p(0, 90, START), p(120, 70, 0), p(28 * day, 60, START), p(28 * day + 120, 56, 0)];
        let rate = compute(&pts, Some((56, false))).discharge_rate.unwrap();
        assert!((2.0..3.0).contains(&rate), "{rate}"); // the plain average is 6
    }

    #[test]
    fn a_zero_reading_before_a_real_level_does_not_cancel_the_drops() {
        // A headset whose dongle woke up said 0 % before its real 80 %: that is no 80 % rise.
        let pts = [p(0, 90, START), p(120, 85, 0), p(300, 0, START), p(301, 80, 0), p(420, 78, 0), p(600, 72, 0)];
        let st = compute(&pts, Some((72, false)));
        assert!(st.discharge_rate.is_some(), "{st:?}");
        assert_eq!(st.discharges.len(), 2, "the gap before the 0 % reading stays a gap");
    }

    #[test]
    fn a_jump_of_the_level_is_no_use_of_the_battery() {
        // 1 %/h, with the reading falling from 77 to 40 at once and going on from there; then
        // one wrong reading of 5 %; then up to 90 with no word of a charge.
        let pts = [
            p(0, 80, START), p(60, 79, 0), p(120, 78, 0), p(180, 77, 0), p(185, 40, 0), p(240, 40, 0), p(300, 39, 0), p(360, 38, 0),
            p(365, 5, 0), p(370, 38, 0), p(430, 37, 0), p(490, 36, 0), p(495, 90, 0), p(555, 89, 0), p(615, 88, 0),
        ];
        let rate = compute(&pts, Some((88, false))).discharge_rate.unwrap();
        assert!((0.8..1.1).contains(&rate), "{rate}");
        // A device that knows four levels only moves by jumps: they are its use.
        let coarse = [p(0, 100, START), p(600, 75, 0), p(610, 75, 0), p(1200, 75, 0), p(1210, 50, 0), p(1800, 50, 0), p(1810, 25, 0)];
        let rate = compute(&coarse, None).discharge_rate.unwrap();
        assert!((rate - 75.0 / (1810.0 / 60.0)).abs() < 0.01, "{rate}");
        // On power a reading that leaps up at once is no charging speed: 60 -> 90 % in an hour.
        let mut power = vec![p(0, 41, START), p(10, 40, 0), p(11, 40, CHARGING)];
        power.extend((0..=30).map(|i| p(12 + u64::from(i) * 2, 60 + i, CHARGING)));
        assert!((compute(&power, None).charge_rate.unwrap() - 30.0).abs() < 0.01);
    }

    #[test]
    fn a_session_unlike_the_others_is_left_out_and_a_wide_spread_is_said() {
        let day = 24 * 60;
        // `rates` in % per hour, a session of `hours` each, one a day.
        let days = |rates: &[u8], hours: u8| -> Vec<Point> {
            let one = |(i, &r): (usize, &u8)| (0..=hours).map(move |h| p(i as u64 * day + u64::from(h) * 60, 95 - r * h, if h == 0 { START } else { 0 }));
            rates.iter().enumerate().flat_map(one).collect()
        };
        let st = compute(&days(&[2, 2, 20, 2, 2], 4), None);
        assert!((st.discharge_rate.unwrap() - 2.0).abs() < 1e-9 && st.spread.is_none(), "{:?}", st.discharge_rate);
        // Three slow days and two fast ones, none of them odd: an average, and how far apart they are.
        let st = compute(&days(&[2, 5, 2, 5, 2], 4), None);
        let (slow, fast) = st.spread.unwrap();
        assert!((slow, fast) == (2.0, 5.0) && (2.5..4.0).contains(&st.discharge_rate.unwrap()));
        // Hours without a single percent of a slow device are its rate, not something odd.
        let slow = [p(0, 80, START), p(120, 78, 0), p(200, 78, START), p(320, 78, 0), p(400, 78, START), p(520, 76, 0), p(600, 76, START), p(720, 75, 0)];
        assert!((compute(&slow, None).discharge_rate.unwrap() - 5.0 / 8.0).abs() < 0.01);
        // Two that disagree: nobody knows which is the odd one.
        assert!((compute(&days(&[2, 20], 4), None).discharge_rate.unwrap() - 11.0).abs() < 1.0);
    }

    #[test]
    fn not_enough_data_means_no_figures() {
        let st = compute(&[p(0, 80, START), p(20, 79, 0)], Some((79, false)));
        assert_eq!(st.discharge_rate, None);
        assert_eq!(st.remaining_h, None);
        assert_eq!(st.charge_rate, None);
        assert_eq!(compute(&[], None), Stats::default());
    }

    #[test]
    fn charge_start_does_not_turn_a_drop_into_a_rise() {
        // 73 -> 70 % over 3 h, then on the charger: the first reading on power already says 74 %.
        let pts = [p(0, 73, START), p(60, 72, 0), p(120, 71, 0), p(180, 70, 0), p(185, 74, CHARGING), p(200, 82, CHARGING)];
        let st = compute(&pts, None);
        let s = st.discharges[0];
        assert_eq!((s.from, s.to), (73, 70));
        assert!((st.discharge_estimate().unwrap().rate - 3.0 / (185.0 / 60.0)).abs() < 1e-9);
    }

    #[test]
    fn level_held_after_a_charge_is_not_counted_as_no_drop() {
        // 4 h at 1 %/h, a charge to 82 %, then 82 % for 3 h in two sessions (switched off in
        // between) before the level starts to move again: 81 % one hour later.
        let pts = [
            p(0, 80, START),
            p(60, 79, 0),
            p(120, 78, 0),
            p(180, 77, 0),
            p(240, 76, 0),
            p(250, 82, CHARGING),
            p(260, 82, 0),
            p(320, 82, 0),
            p(900, 82, START),
            p(960, 82, 0),
            p(1020, 82, 0),
            p(1080, 81, 0),
            p(1140, 81, 0),
        ];
        let st = compute(&pts, Some((81, false)));
        // Only 0 -> 250 min (4 % drop) and 1080 -> 1140 min (no drop) count: 4 % in 310 min.
        assert!((st.discharge_estimate().unwrap().rate - 4.0 / (310.0 / 60.0)).abs() < 1e-9);
    }

    #[test]
    fn discharge_rate_life_and_time_left() {
        // 100 % -> 80 % in 4 hours: 5 %/h, 20 h of battery life, 16 h left at 80 %.
        let pts = [p(0, 100, START), p(60, 95, 0), p(120, 90, 0), p(180, 85, 0), p(240, 80, 0)];
        let st = compute(&pts, Some((80, false)));
        assert!((st.discharge_rate.unwrap() - 5.0).abs() < 1e-9);
        assert!((st.battery_life_h.unwrap() - 20.0).abs() < 1e-9);
        assert!((st.remaining_h.unwrap() - 16.0).abs() < 1e-9);
        assert_eq!(st.monitored_secs, 240 * 60);
        // While charging there is no "time left on battery".
        assert_eq!(compute(&pts, Some((80, true))).remaining_h, None);
    }

    #[test]
    fn slow_drops_add_up_over_restarts() {
        // A mouse losing about 1 %/h, with BatteryHub restarted every 2 hours: no session drops
        // 5 %, but together they do (80 -> 78, 78 -> 76, 75 -> 74 after a jump back from 73: 5 % in
        // 365 min). The 20-minute stretch is too short and left out.
        let pts = [
            p(0, 80, START),
            p(60, 79, 0),
            p(120, 78, 0),
            p(130, 78, START),
            p(190, 77, 0),
            p(250, 76, 0),
            p(260, 76, START),
            p(280, 75, 0),
            p(300, 75, START),
            p(360, 74, 0),
            p(420, 73, 0),
            p(425, 74, 0),
        ];
        let st = compute(&pts, Some((74, false)));
        assert!((st.discharge_rate.unwrap() - 5.0 / (365.0 / 60.0)).abs() < 0.05);
        assert!(st.remaining_h.is_some());
        // Below 5 % in total there is still no figure.
        assert_eq!(compute(&pts[..8], Some((75, false))).discharge_rate, None);
    }

    #[test]
    fn gaps_split_sessions_and_are_not_counted() {
        // 50 -> 45 over 1 h, then the PC was off for 10 h and the level is 20 afterwards: the
        // drop during the gap is not measured, so it is not part of any session.
        let pts = [p(0, 50, START), p(60, 45, 0), p(660, 20, START), p(720, 15, 0)];
        let st = compute(&pts, None);
        assert_eq!(st.discharges.len(), 2);
        assert!((st.discharge_rate.unwrap() - 5.0).abs() < 1e-9);
        assert_eq!(st.monitored_secs, 120 * 60);
    }

    #[test]
    fn charge_sessions_rates_and_completion() {
        let pts = [
            p(0, 60, START),
            p(60, 50, 0),
            p(61, 50, CHARGING),
            p(91, 80, CHARGING),
            p(121, 100, CHARGING | FULL),
            p(200, 100, CHARGING | FULL), // on the charger, already full
            p(201, 100, 0),
        ];
        let st = compute(&pts, Some((60, true)));
        assert_eq!(st.charges.len(), 1);
        let c = st.charges[0];
        assert!(c.completed);
        assert_eq!((c.from, c.to, c.secs()), (50, 100, 60 * 60)); // ends when it reached 100
        assert!((st.charge_rate.unwrap() - 50.0).abs() < 1e-9);
        assert!((st.full_charge_h.unwrap() - 2.0).abs() < 1e-9);
        assert!((st.to_full_h.unwrap() - 0.8).abs() < 1e-9);
        assert_eq!(st.last_charged, Some(121 * 60));
        // The discharge before it ends at the first reading on power.
        assert_eq!(st.discharges[0].end, 61 * 60);
    }

    #[test]
    fn full_without_a_charging_bit_completes_the_same_charge_session() {
        let readings = |full_flags| [
            p(0, 80, START | CHARGING),
            p(10, 90, CHARGING),
            p(20, 100, full_flags),
            p(30, 100, full_flags),
            p(40, 100, 0), // unplugged, still at 100%
            p(50, 98, 0),
        ];
        let stats = compute(&readings(FULL), None);
        assert_eq!(stats, compute(&readings(CHARGING | FULL), None));
        assert_eq!(stats.charges, [Session { start: 0, end: 1200, from: 80, to: 100, completed: true }]);
        assert_eq!(stats.last_charged, Some(1200));

        let mut after_gap = readings(FULL);
        after_gap[2].flags |= START;
        assert!(!compute(&after_gap, None).charges[0].completed);
    }

    #[test]
    fn early_estimate_from_two_percent_and_half_an_hour() {
        // 40 minutes, 80 -> 78: too little for the average, enough for an early 3 %/h.
        let pts = [p(0, 80, START), p(20, 79, 0), p(40, 78, 0)];
        let st = compute(&pts, Some((78, false)));
        assert_eq!(st.discharge_rate, None);
        let e = st.discharge_estimate().unwrap();
        assert!(e.early && (e.rate - 3.0).abs() < 1e-9 && e.secs == 40 * 60);
        let (h, _) = st.time_left(78, false).unwrap();
        assert!((h - 78.0 / 3.0).abs() < 1e-9);
        // A single step, too short a stretch or no drop: nothing to estimate with.
        assert_eq!(compute(&pts[..2], None).discharge_estimate(), None);
        assert_eq!(compute(&[p(0, 80, START), p(20, 78, 0)], None).discharge_estimate(), None);
        assert_eq!(compute(&[p(0, 80, START), p(60, 80, 0)], None).discharge_estimate(), None);
        // With enough data the average is used, not an early one.
        let long = [p(0, 100, START), p(60, 95, 0), p(120, 90, 0)];
        assert!(!compute(&long, None).discharge_estimate().unwrap().early);
        // Charging: 40 -> 55 in half an hour, 30 %/h.
        let chg = [p(0, 40, START | CHARGING), p(30, 55, CHARGING)];
        let (h, e) = compute(&chg, Some((50, true))).time_left(50, true).unwrap();
        assert!((e.rate - 30.0).abs() < 1e-9 && (h - 50.0 / 30.0).abs() < 1e-9);
        assert_eq!(compute(&chg, None).time_left(100, true), None);
    }

    #[test]
    fn projection_and_level_at() {
        assert!((project(50.0, 2.0, false, 3 * 3600) - 44.0).abs() < 1e-9);
        assert_eq!(project(3.0, 2.0, false, 12 * 3600), 0.0);
        assert_eq!(project(90.0, 30.0, true, 3600), 100.0);
        let pts = [p(0, 80, START), p(30, 79, 0), p(90, 78, START), p(100, 77, 0)];
        assert_eq!(level_at(&pts, 10 * 60, 0).map(|q| q.level), Some(80));
        assert_eq!(level_at(&pts, 30 * 60, 0).map(|q| q.level), Some(79));
        // Between the stretches (not measured) and before the first reading: nothing.
        assert_eq!(level_at(&pts, 60 * 60, 0), None);
        assert_eq!(level_at(&[p(10, 80, START)], 0, 0), None);
        // After the last reading only while the device is still read.
        assert_eq!(level_at(&pts, 110 * 60, 0), None);
        assert_eq!(level_at(&pts, 110 * 60, 120 * 60).map(|q| q.level), Some(77));
    }

    #[test]
    fn formats() {
        assert_eq!(fmt_hours(0.5), "30 min");
        assert_eq!(fmt_hours(3.34), "3 h 20 min");
        assert_eq!(fmt_hours(12.4), "12 h");
        assert_eq!(fmt_hours(52.0), "2 d 4 h");
        assert_eq!(fmt_rate(4.26), "4.3 %/h");
        assert_eq!(fmt_rate(12.4), "12 %/h");
    }
}
