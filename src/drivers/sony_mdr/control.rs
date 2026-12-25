//! What the noise control of one pair shows: the same for the hover card and the headphones tab.
//!
//! Only a mode the pair confirmed is the current one. A click shows at once as waiting, and one made
//! while another request is on its way waits for its turn (the last one counts).
use super::noise::{Error, Mode, Reading};
use super::timing::now_us;
use std::collections::HashMap;

/// Segment of a mode: off, ambient sound, noise cancelling (left to right).
pub fn index(m: Mode) -> usize {
    match m {
        Mode::Off => 0,
        Mode::Ambient { .. } => 1,
        Mode::Cancel => 2,
    }
}

#[derive(Default)]
pub struct Control {
    /// The pair it belongs to (empty: none).
    pub key: String,
    /// The last mode the pair confirmed.
    pub current: Option<Mode>,
    pub error: Option<Error>,
    /// The last answer was a failure: the mode shown may be out of date, only Refresh works.
    pub failed: bool,
    /// The request on its way: its ticket and the mode asked for (None: a reading).
    pub pending: Option<(u32, Option<Mode>)>,
    pub ticket: u32,
    /// The mode has to be read before a click can be sent.
    pub read_due: bool,
    /// The mode clicked while a request was on its way, and when: its turn comes next.
    pub queued: Option<(Mode, u64)>,
    /// Each pair's last ambient sound settings, used when it is switched to that.
    ambient: HashMap<String, (u8, bool)>,
    /// Each pair's last confirmed mode, shown while it is read again.
    known: HashMap<String, Mode>,
}

impl Control {
    /// Shows the pair `key`: its last known mode, until it is read again.
    pub fn open(&mut self, key: &str) {
        self.forget();
        self.key = key.to_string();
        self.current = self.known.get(key).copied();
        self.read_due = true;
    }

    /// Shows nothing: answers still on their way only update what is known.
    pub fn close(&mut self) {
        self.forget();
        self.key.clear();
        self.read_due = false;
    }

    /// The headphones are asleep or gone: a reading is due when they are back.
    pub fn lose(&mut self) {
        self.forget();
        self.read_due = true;
    }

    fn forget(&mut self) {
        self.ticket = self.ticket.wrapping_add(1).max(1);
        self.pending = None;
        self.queued = None;
        self.current = None;
        self.error = None;
        self.failed = false;
    }

    /// Starts a reading (None) or a change: its ticket. None when one is already on its way.
    pub fn request(&mut self, wanted: Option<Mode>) -> Option<u32> {
        if self.key.is_empty() || self.pending.is_some() {
            return None;
        }
        self.ticket = self.ticket.wrapping_add(1).max(1);
        self.pending = Some((self.ticket, wanted));
        self.read_due = false;
        if wanted.is_none() {
            // A reading (Refresh): its answer replaces the error.
            self.error = None;
            self.failed = false;
        }
        Some(self.ticket)
    }

    /// A click is sent at once: a mode read since the pair is shown, nothing on its way, no
    /// failure to clear first.
    pub fn ready(&self) -> bool {
        self.pending.is_none() && !self.read_due && self.current.is_some() && !self.failed
    }

    /// The mode of segment `i`: ambient sound with this pair's own settings.
    pub fn mode_of(&self, i: usize) -> Mode {
        match i {
            0 => Mode::Off,
            2 => Mode::Cancel,
            _ => {
                let (level, voice) = self.ambient.get(&self.key).copied().unwrap_or((20, false));
                Mode::Ambient { level, voice }
            }
        }
    }

    /// The mode a click on segment `i` asks for, None when it asks for nothing.
    pub fn click(&self, i: usize) -> Option<Mode> {
        let current = self.current.filter(|_| self.ready())?;
        (index(current) != i).then(|| self.mode_of(i))
    }

    /// A click that has to wait: for the answer on its way, or for the first reading.
    pub fn waits(&self) -> bool {
        self.pending.is_some() || self.read_due
    }

    /// The segment that waits for an answer: the one clicked last.
    pub fn asked(&self) -> Option<usize> {
        self.queued.map(|q| q.0).or_else(|| self.pending.and_then(|p| p.1)).map(index)
    }

    fn learn(&mut self, key: &str, reading: &Reading) {
        if let Some(settings) = reading.ambient {
            self.ambient.insert(key.to_string(), settings);
        }
        self.known.insert(key.to_string(), reading.mode);
    }

    /// An answer came. What the pair reads back is the mode; another one than asked for is "not
    /// confirmed". After a failure the last confirmed mode stays until a reading succeeds. False
    /// for an answer nobody waits for any more (another pair, or a request since).
    pub fn finish(&mut self, ticket: u32, key: &str, result: Result<Reading, Error>) -> bool {
        if let Ok(reading) = &result {
            self.learn(key, reading);
        }
        if self.pending.map(|p| p.0) != Some(ticket) || key != self.key {
            return false;
        }
        self.pending = None;
        match result {
            Ok(reading) => {
                self.current = Some(reading.mode);
                self.failed = false;
                self.error = (!reading.confirmed).then_some(Error::Unconfirmed);
            }
            Err(error) => {
                self.queued = None;
                self.error = Some(error);
                self.failed = true;
            }
        }
        true
    }

    /// The pair told a mode without a request of this control (the button, another app, the other
    /// window). True when that changes what is shown.
    pub fn observe(&mut self, key: &str, reading: &Reading) -> bool {
        self.learn(key, reading);
        // An answer on its way is newer than this.
        if key != self.key || self.pending.is_some() {
            return false;
        }
        let changed = self.current != Some(reading.mode) || self.failed || self.error.is_some();
        self.current = Some(reading.mode);
        self.error = None;
        self.failed = false;
        changed
    }

    /// The click that waited, when its turn has come: the mode to ask for and when it was made.
    pub fn next(&mut self) -> Option<(Mode, u64)> {
        if !self.ready() {
            return None;
        }
        self.queued.take().filter(|q| self.current != Some(q.0))
    }

    /// Keeps a click until its turn.
    pub fn queue(&mut self, wanted: Mode) {
        self.queued = Some((wanted, now_us()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "bt:test";

    fn read(mode: Mode) -> Result<Reading, Error> {
        let ambient = if let Mode::Ambient { level, voice } = mode { Some((level, voice)) } else { None };
        Ok(Reading { mode, ambient, confirmed: true })
    }

    fn shown(mode: Mode) -> Control {
        let mut c = Control::default();
        c.open(KEY);
        let t = c.request(None).unwrap();
        assert!(c.finish(t, KEY, read(mode)));
        c
    }

    #[test]
    fn only_confirmed_modes_show_and_late_answers_are_dropped() {
        let mut c = shown(Mode::Cancel);
        // The pair reads back another mode than asked for: not confirmed, its own shows.
        let t = c.request(Some(Mode::Off)).unwrap();
        assert_eq!((c.current, c.asked()), (Some(Mode::Cancel), Some(0)));
        assert!(c.finish(t, KEY, Ok(Reading { mode: Mode::Cancel, ambient: None, confirmed: false })));
        assert_eq!((c.current, c.error, c.failed), (Some(Mode::Cancel), Some(Error::Unconfirmed), false));
        assert_eq!(c.click(0), Some(Mode::Off));
        // No answer: the last confirmed mode stays, only Refresh works.
        let t = c.request(Some(Mode::Off)).unwrap();
        assert!(c.finish(t, KEY, Err(Error::Unavailable)));
        assert_eq!((c.current, c.error, c.failed), (Some(Mode::Cancel), Some(Error::Unavailable), true));
        assert!(!c.ready() && c.click(0).is_none());
        let t = c.request(None).unwrap();
        assert!(c.error.is_none() && c.finish(t, KEY, read(Mode::Off)));
        assert_eq!((c.current, c.error, c.failed), (Some(Mode::Off), None, false));
        // Replaced, closed, another pair: dropped, but remembered for that pair.
        let t = c.request(None).unwrap();
        assert!(!c.finish(t + 1, KEY, read(Mode::Cancel)));
        c.close();
        assert!(!c.finish(t, KEY, read(Mode::Cancel)));
        assert!(c.current.is_none());
        c.open("bt:another");
        assert!(c.current.is_none());
        assert!(!c.finish(t, KEY, read(Mode::Off)));
        c.open(KEY);
        assert_eq!(c.current, Some(Mode::Off));
    }

    #[test]
    fn clicks_wait_for_their_turn_and_the_last_one_counts() {
        let mut c = Control::default();
        c.open(KEY);
        assert!(c.waits() && c.click(0).is_none());
        let t = c.request(None).unwrap();
        c.queue(Mode::Off);
        c.queue(c.mode_of(1));
        assert_eq!(c.asked(), Some(1));
        assert!(c.next().is_none());
        c.finish(t, KEY, read(Mode::Cancel));
        let (mode, at) = c.next().unwrap();
        assert_eq!(mode, Mode::Ambient { level: 20, voice: false });
        assert!(at > 0 && at <= now_us());
        // What is already on is not asked for again.
        c.queue(Mode::Cancel);
        assert!(c.next().is_none() && c.queued.is_none());
        // A failure forgets the click: nothing is written later by itself.
        let t = c.request(Some(Mode::Off)).unwrap();
        c.queue(Mode::Off);
        c.finish(t, KEY, Err(Error::Unavailable));
        assert!(c.next().is_none() && c.queued.is_none());
    }

    #[test]
    fn each_pair_keeps_its_ambient_settings() {
        let mut c = shown(Mode::Ambient { level: 7, voice: true });
        let t = c.request(Some(Mode::Cancel)).unwrap();
        // Level 0 outside ambient sound was filtered out by the driver: nothing to learn.
        c.finish(t, KEY, read(Mode::Cancel));
        assert_eq!(c.click(1), Some(Mode::Ambient { level: 7, voice: true }));
        // A pair that tells its level while noise cancelling is on is believed.
        c.observe(KEY, &Reading { mode: Mode::Cancel, ambient: Some((12, false)), confirmed: true });
        assert_eq!(c.click(1), Some(Mode::Ambient { level: 12, voice: false }));
        c.open("bt:another");
        assert_eq!(c.mode_of(1), Mode::Ambient { level: 20, voice: false });
    }

    #[test]
    fn changes_made_elsewhere_show_unless_an_answer_is_on_its_way() {
        let mut c = shown(Mode::Cancel);
        let off = Reading { mode: Mode::Off, ambient: None, confirmed: true };
        assert!(c.observe(KEY, &off));
        assert!(!c.observe(KEY, &off), "nothing new");
        assert!(!c.observe("bt:another", &Reading { mode: Mode::Cancel, ..off }));
        assert_eq!(c.current, Some(Mode::Off));
        let t = c.request(Some(Mode::Cancel)).unwrap();
        assert!(!c.observe(KEY, &off));
        c.finish(t, KEY, read(Mode::Cancel));
        assert_eq!(c.current, Some(Mode::Cancel));
    }
}
