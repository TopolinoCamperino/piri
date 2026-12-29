//! Ritmo di invio: quanti fotogrammi lasciare in viaggio e con quale bitrate,
//! in modo che non si formino code (e quindi ritardo).

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

pub const MIN_BPS: u32 = 1_000_000;
pub const MAX_BPS: u32 = 30_000_000;
pub const START_BPS: u32 = 10_000_000;

pub struct Pace {
    sent: VecDeque<(u32, Instant)>,
    /// Andata e ritorno più breve vista di recente.
    base: Duration,
    base_at: Instant,
    smooth: Duration,
    bps: u32,
    changed: Instant,
}

impl Pace {
    pub fn new(now: Instant) -> Self {
        Self {
            sent: VecDeque::new(),
            base: Duration::from_secs(1),
            base_at: now,
            smooth: Duration::ZERO,
            bps: START_BPS,
            changed: now,
        }
    }

    pub fn sent(&mut self, seq: u32, captured: Instant) {
        self.sent.push_back((seq, captured));
    }

    /// Una conferma vale anche per tutti i fotogrammi precedenti.
    pub fn acked(&mut self, seq: u32, at: Instant) {
        let mut newest = None;
        while self.sent.front().is_some_and(|(s, _)| *s <= seq) {
            newest = self.sent.pop_front();
        }
        let Some((_, captured)) = newest else { return };
        let trip = at.saturating_duration_since(captured);
        self.smooth = if self.smooth.is_zero() { trip } else { (self.smooth * 7 + trip) / 8 };
        if trip <= self.base || at.saturating_duration_since(self.base_at) > Duration::from_secs(15) {
            self.base = trip;
            self.base_at = at;
        }
    }

    pub fn may_send(&self) -> bool {
        let trip_frames = (self.base.as_millis() * 60 / 1000) as usize;
        self.sent.len() < (trip_frames + 2).clamp(2, 12)
    }

    pub fn latency(&self) -> Duration {
        self.smooth
    }

    /// Nuovo bitrate, quando conviene cambiarlo.
    pub fn adjust(&mut self, now: Instant) -> Option<u32> {
        let since = now.saturating_duration_since(self.changed);
        let queue = self.smooth.saturating_sub(self.base);
        let next = if queue > Duration::from_millis(60) && since > Duration::from_millis(300) {
            self.bps / 4 * 3
        } else if queue < Duration::from_millis(25) && since > Duration::from_secs(1) {
            self.bps / 10 * 11
        } else {
            return None;
        }
        .clamp(MIN_BPS, MAX_BPS);
        self.changed = now;
        (next != self.bps).then(|| {
            self.bps = next;
            next
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(trips_ms: impl Fn(u32) -> u64, frames: u32) -> (Pace, u32) {
        let t0 = Instant::now();
        let mut p = Pace::new(t0);
        let mut bps = START_BPS;
        for i in 0..frames {
            let t = t0 + Duration::from_millis(i as u64 * 16);
            p.sent(i, t);
            let back = t + Duration::from_millis(trips_ms(i));
            p.acked(i, back);
            bps = p.adjust(back).unwrap_or(bps);
        }
        (p, bps)
    }

    #[test]
    fn grows_on_a_clear_line_and_shrinks_on_a_queue() {
        assert_eq!(run(|_| 20, 1500).1, MAX_BPS);
        assert!(run(|i| if i < 50 { 20 } else { 200 }, 300).1 < START_BPS / 2);
    }

    #[test]
    fn frames_in_flight_are_limited() {
        let now = Instant::now();
        let (mut p, _) = run(|_| 10, 20);
        assert!(p.may_send());
        p.sent(100, now);
        assert!(p.may_send());
        p.sent(101, now);
        assert!(!p.may_send());
        p.acked(101, now);
        assert!(p.may_send(), "conferma cumulativa");
    }
}
