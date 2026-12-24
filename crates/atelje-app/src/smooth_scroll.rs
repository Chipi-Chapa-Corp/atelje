use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const DURATION: Duration = Duration::from_millis(170);

struct Impulse {
    start: Instant,
    distance: f64,
    applied: f64,
}

#[derive(Default)]
pub struct SmoothWheel {
    position: f64,
    impulses: VecDeque<Impulse>,
}

impl SmoothWheel {
    pub fn reset(&mut self, position: f64) {
        self.position = position;
        self.impulses.clear();
    }

    pub fn active(&self) -> bool {
        !self.impulses.is_empty()
    }

    pub fn push(&mut self, distance: f64, now: Instant, max: f64) {
        self.sample(now);
        if distance == 0. || !distance.is_finite() {
            return;
        }
        if self
            .impulses
            .back()
            .is_some_and(|p| p.distance.signum() != distance.signum())
        {
            self.impulses.clear();
        }
        let pending: f64 = self
            .impulses
            .iter()
            .map(|p| p.distance * (1. - p.applied))
            .sum();
        let target = self.position + pending;
        let distance = if distance > 0. {
            distance.min((max.max(0.) - target).max(0.))
        } else {
            distance.max((-target).min(0.))
        };
        if distance != 0. {
            self.impulses.push_back(Impulse {
                start: now,
                distance,
                applied: 0.,
            });
        }
    }

    pub fn sample(&mut self, now: Instant) -> f64 {
        for pulse in &mut self.impulses {
            let t = (now.saturating_duration_since(pulse.start).as_secs_f64()
                / DURATION.as_secs_f64())
            .min(1.);
            let fraction = 1. - (1. - t).powi(3) * (1. + 3. * t);
            self.position += pulse.distance * (fraction - pulse.applied);
            pulse.applied = fraction;
        }
        self.impulses.retain(|p| p.applied < 1.);
        self.position
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooth_wheel_reaches_target_and_reverses_cleanly() {
        let start = Instant::now();
        let mut wheel = SmoothWheel::default();
        wheel.push(240., start, 5_000.);
        let mid = wheel.sample(start + Duration::from_millis(85));
        assert!(mid > 100. && mid < 200.);
        let end = wheel.sample(start + DURATION);
        assert!((end - 240.).abs() < 1e-6);
        assert!(!wheel.active());

        wheel.push(-80., start + DURATION, 5_000.);
        let rev = wheel.sample(start + DURATION + DURATION);
        assert!((rev - 160.).abs() < 1e-6);
    }
}
