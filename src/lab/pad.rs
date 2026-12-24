//! The XInput slot is explicit. Never activate motors on discovery, sampling or reset.
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::XboxController::{XINPUT_STATE, XINPUT_VIBRATION, XInputGetState, XInputSetState};

pub(super) const SECTORS: usize = 48;
#[derive(Clone, Copy)]
pub(super) struct Stick {
    pub x: f32,
    pub y: f32,
    pub edge: [f32; SECTORS],
}
impl Default for Stick {
    fn default() -> Self {
        Self { x: 0., y: 0., edge: [0.; SECTORS] }
    }
}
impl Stick {
    pub fn radius(&self) -> f32 {
        self.x.hypot(self.y)
    }
    fn sample(&mut self, x: i16, y: i16) {
        let axis = |v: i16| v as f32 / if v < 0 { 32768. } else { 32767. };
        self.x = axis(x);
        self.y = axis(y);
        let r = self.radius();
        if r >= 0.5 {
            let i = ((self.y.atan2(self.x) / std::f32::consts::TAU * SECTORS as f32).round() as i32).rem_euclid(SECTORS as i32) as usize;
            self.edge[i] = self.edge[i].max(r);
        }
    }
    pub fn coverage(&self) -> usize {
        self.edge.iter().filter(|v| **v > 0.).count()
    }
    pub fn error(&self) -> Option<f32> {
        (self.coverage() == SECTORS).then(|| 100. * self.edge.iter().map(|r| (1. - r).abs()).sum::<f32>() / SECTORS as f32)
    }
}
#[derive(Default)]
pub(super) struct Reading {
    pub buttons: u16,
    pub seen: u16,
    pub triggers: [u8; 2],
    pub sticks: [Stick; 2],
    pub drift: Option<[f32; 2]>,
    pub measuring: Option<Instant>,
}
impl Reading {
    fn sample(&mut self, s: &XINPUT_STATE, now: Instant) {
        let g = s.Gamepad;
        self.buttons = g.wButtons.0;
        self.seen |= self.buttons;
        self.triggers = [g.bLeftTrigger, g.bRightTrigger];
        self.sticks[0].sample(g.sThumbLX, g.sThumbLY);
        self.sticks[1].sample(g.sThumbRX, g.sThumbRY);
        if let Some(start) = self.measuring {
            let values = self.drift.get_or_insert([0.; 2]);
            for (v, stick) in values.iter_mut().zip(&self.sticks) {
                *v = v.max(stick.radius());
            }
            if now.duration_since(start) >= Duration::from_secs(2) {
                self.measuring = None;
            }
        }
    }
}

pub(super) struct Pad {
    pub slots: Vec<u32>,
    pub slot: Option<u32>,
    pub reading: Option<Reading>,
    pub zone: u8,
    pub failure: bool,
    scan: Option<Instant>,
    packet: Option<u32>,
    // Dropping the sender stops the pulse even if the page closes before the next timer.
    pulse: Option<std::sync::mpsc::Sender<()>>,
    until: Option<Instant>,
}
impl Default for Pad {
    fn default() -> Self {
        Self { slots: vec![], slot: None, reading: None, zone: 10, failure: false, scan: None, packet: None, pulse: None, until: None }
    }
}
fn read(slot: u32) -> Option<XINPUT_STATE> {
    let mut s = XINPUT_STATE::default();
    (unsafe { XInputGetState(slot, &mut s) } == 0).then_some(s)
}
impl Pad {
    pub fn stop(&mut self) {
        self.pulse = None;
        self.until = None;
        self.scan = None;
        self.packet = None;
        if let Some(r) = &mut self.reading {
            if r.measuring.take().is_some() {
                r.drift = None;
            }
            r.buttons = 0;
            r.triggers = [0; 2];
            for s in &mut r.sticks {
                s.x = 0.;
                s.y = 0.;
            }
        }
    }
    pub fn select(&mut self, slot: u32) {
        self.stop();
        self.slot = Some(slot);
        self.reading = None;
        self.failure = false;
    }
    pub fn tick(&mut self, now: Instant) -> bool {
        let mut redraw = false;
        if self.until.is_some_and(|end| now >= end) {
            self.pulse = None;
            self.until = None;
            redraw = true;
        }
        if self.scan.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1)) {
            self.scan = Some(now);
            let slots: Vec<_> = (0..4).filter(|i| read(*i).is_some()).collect();
            redraw |= self.slots != slots;
            self.slots = slots;
            if self.slot.is_none() {
                self.slot = self.slots.first().copied();
            }
        }
        let Some(slot) = self.slot else { return redraw };
        if self.reading.is_none() && !self.slots.contains(&slot) {
            return redraw;
        }
        let Some(s) = read(slot) else {
            self.slots.retain(|v| *v != slot);
            self.stop();
            self.reading = None;
            return true;
        };
        let r = self.reading.get_or_insert_with(Reading::default);
        if self.packet != Some(s.dwPacketNumber) || r.measuring.is_some() {
            self.packet = Some(s.dwPacketNumber);
            r.sample(&s, now);
            redraw = true;
        }
        redraw
    }
    pub fn vibrate(&mut self) {
        let Some(slot) = self.slot else { return };
        if self.pulse.is_some() || self.reading.is_none() {
            return;
        }
        let motor = XINPUT_VIBRATION { wLeftMotorSpeed: 22000, wRightMotorSpeed: 18000 };
        if unsafe { XInputSetState(slot, &motor) } != 0 {
            self.failure = true;
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let duration = Duration::from_millis(280);
        let stop = move || {
            unsafe { XInputSetState(slot, &XINPUT_VIBRATION::default()) };
        };
        if std::thread::Builder::new()
            .name("test-rumble".into())
            .spawn(move || {
                let _ = rx.recv_timeout(duration);
                stop();
            })
            .is_err()
        {
            stop();
            self.failure = true;
            return;
        }
        self.failure = false;
        self.pulse = Some(tx);
        self.until = Some(Instant::now() + duration);
    }
    pub fn pulsing(&self) -> bool {
        self.pulse.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_drift_uses_peak_and_stops_after_two_seconds() {
        let mut s = XINPUT_STATE::default();
        let now = Instant::now();
        let mut r = Reading { measuring: Some(now), ..Default::default() };
        s.Gamepad.sThumbLX = -1024;
        s.Gamepad.bRightTrigger = 255;
        s.Gamepad.wButtons.0 = 0x1000;
        r.sample(&s, now);
        assert_eq!(r.triggers, [0, 255]);
        r.sample(&XINPUT_STATE::default(), now + Duration::from_secs(2));
        s.Gamepad.sThumbLX = i16::MAX;
        s.Gamepad.wButtons.0 = 0;
        r.sample(&s, now + Duration::from_secs(3));
        assert_eq!(r.drift, Some([0.03125, 0.]));
        assert_eq!(r.sticks[0].x, 1.);
        assert_eq!((r.seen, r.buttons), (0x1000, 0));
    }
    #[test]
    fn circle_requires_every_sector() {
        let mut s = Stick::default();
        for i in 0..SECTORS {
            assert!(s.error().is_none());
            let a = i as f32 * std::f32::consts::TAU / SECTORS as f32;
            s.sample((a.cos() * 32767.) as i16, (a.sin() * 32767.) as i16);
        }
        assert!(s.error().unwrap() < 0.01);
    }
}
