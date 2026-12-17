// SPDX-License-Identifier: Apache-2.0

//! Makes the cursor glide although the TV sends its movement in steps that arrive at irregular times.
//!
//! Every step is spread over a window of time, slowly at first, fastest in the middle and slowly at the end. The position
//! of the cursor is the sum of all steps, each as far as its window has passed. That gives what is wanted without any
//! special cases: nothing is lost, the cursor never overshoots or turns back by itself, and it is never later than one
//! window.
//!
//! There is no clock in here. The caller says what time it is.

use std::{collections::VecDeque, time::Duration};

use crate::config::MAX_SMOOTHING;

/// Steps that begin within this time are treated as one, which limits how many there can be at once.
const MERGE: Duration = Duration::from_millis(1);

pub struct Smoother {
    window: Duration,
    steps: VecDeque<Step>,
    /// Sum of the steps whose window is over. Whole numbers, so that nothing gets lost by rounding.
    finished: (i64, i64),
    /// What was given to the caller so far. Counted from the same start as `finished`.
    moved: (i64, i64),
}

struct Step {
    start: Duration,
    /// Each step keeps its window when the strength is changed, otherwise the cursor would jump.
    window: Duration,
    distance: (i64, i64),
}

impl Step {
    /// How much of the step is done, from 0 to 1.
    fn progress(&self, now: Duration) -> f64 {
        let passed = now.saturating_sub(self.start);
        if passed >= self.window {
            return 1.0;
        }
        let t = passed.as_secs_f64() / self.window.as_secs_f64();
        t * t * (3.0 - 2.0 * t)
    }
}

impl Smoother {
    pub fn new(strength: u8) -> Self {
        Self {
            window: window(strength),
            steps: VecDeque::new(),
            finished: (0, 0),
            moved: (0, 0),
        }
    }

    /// Applies to everything that is pushed from now on.
    pub fn set_strength(&mut self, strength: u8) {
        self.window = window(strength);
    }

    /// Adds movement that was received at `now`.
    pub fn push(&mut self, now: Duration, dx: i32, dy: i32) {
        let (dx, dy) = (i64::from(dx), i64::from(dy));
        match self.steps.back_mut() {
            Some(last) if last.window == self.window && now.saturating_sub(last.start) < MERGE => {
                last.distance.0 += dx;
                last.distance.1 += dy;
            }
            _ => self.steps.push_back(Step {
                start: now,
                window: self.window,
                distance: (dx, dy),
            }),
        }
    }

    /// Returns how far to move the cursor now, in whole pixels.
    pub fn step(&mut self, now: Duration) -> (i32, i32) {
        while let Some(first) = self.steps.pop_front_if(|step| step.progress(now) >= 1.0) {
            self.finished.0 += first.distance.0;
            self.finished.1 += first.distance.1;
        }
        let (mut x, mut y) = (0.0, 0.0);
        for step in &self.steps {
            let progress = step.progress(now);
            x += step.distance.0 as f64 * progress;
            y += step.distance.1 as f64 * progress;
        }
        // Rounded towards where the cursor is, so it never gets ahead. The rest stays for the next time.
        let way = (
            (self.finished.0 - self.moved.0) as f64 + x,
            (self.finished.1 - self.moved.1) as f64 + y,
        );
        self.take((way.0.trunc() as i64, way.1.trunc() as i64))
    }

    /// Returns all the movement that is left, for example because a click must land where the user aims.
    pub fn flush(&mut self) -> (i32, i32) {
        for step in self.steps.drain(..) {
            self.finished.0 += step.distance.0;
            self.finished.1 += step.distance.1;
        }
        self.take((
            self.finished.0 - self.moved.0,
            self.finished.1 - self.moved.1,
        ))
    }

    /// Whether there is movement left.
    pub fn is_moving(&self) -> bool {
        !self.steps.is_empty() || self.finished != self.moved
    }

    fn take(&mut self, (dx, dy): (i64, i64)) -> (i32, i32) {
        // More than fits is left for the next time.
        let limit = |d: i64| d.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
        let distance = (limit(dx), limit(dy));
        self.moved.0 += i64::from(distance.0);
        self.moved.1 += i64::from(distance.1);
        distance
    }
}

/// Grows faster than the strength: the differences between short windows are easier to feel. 0, 7, 16, ... 68 (for 6), ... 150 ms.
fn window(strength: u8) -> Duration {
    let s = f64::from(strength.min(MAX_SMOOTHING));
    Duration::from_secs_f64((6.0 * s + 0.9 * s * s) / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// What a TV could send: (time in ms, dx, dy), at uneven times, sometimes several at once.
    fn jittery_movement() -> Vec<(u32, i32, i32)> {
        let mut seed = 12345_u32;
        let mut random = |limit: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) % limit
        };
        let mut time = 0;
        (0..500)
            .map(|_| {
                time += [0, 1, 8, 10, 12, 30][random(6) as usize];
                (time, random(30) as i32, random(7) as i32 - 3)
            })
            .collect()
    }

    #[test]
    fn nothing_is_lost() {
        let movement = jittery_movement();
        for strength in 0..=10 {
            let mut smoother = Smoother::new(strength);
            let (mut x, mut y, mut next) = (0, 0, 0);
            let end = movement.last().unwrap().0 + 200;
            for ms in 0..=end {
                while next < movement.len() && movement[next].0 == ms {
                    smoother.push(MS * ms, movement[next].1, movement[next].2);
                    next += 1;
                }
                let (dx, dy) = smoother.step(MS * ms);
                x += dx;
                y += dy;
            }
            assert!(!smoother.is_moving());
            assert_eq!(x, movement.iter().map(|m| m.1).sum::<i32>());
            assert_eq!(y, movement.iter().map(|m| m.2).sum::<i32>());
        }
    }

    #[test]
    fn never_ahead_never_back_never_late() {
        let movement = jittery_movement();
        for strength in 0..=10 {
            let mut smoother = Smoother::new(strength);
            let late = window(strength).as_millis() as u32 + 1;
            let position_at = |ms: u32| {
                movement
                    .iter()
                    .filter(|m| m.0 <= ms)
                    .map(|m| m.1)
                    .sum::<i32>()
            };
            let mut x = 0;
            let mut next = 0;
            for ms in 0..movement.last().unwrap().0 {
                while next < movement.len() && movement[next].0 == ms {
                    smoother.push(MS * ms, movement[next].1, 0);
                    next += 1;
                }
                let (dx, _) = smoother.step(MS * ms);
                assert!(dx >= 0, "the TV only moved to the right");
                x += dx;
                assert!(x <= position_at(ms), "overshoot");
                if ms >= late {
                    assert!(x >= position_at(ms - late), "too late");
                }
            }
        }
    }

    #[test]
    fn steady_movement_is_even() {
        let mut smoother = Smoother::new(6);
        let mut speeds = Vec::new();
        for ms in 0..1000 {
            if ms % 10 == 0 {
                smoother.push(MS * ms, 40, 0);
            }
            speeds.push(smoother.step(MS * ms).0);
        }
        // 40 pixels every 10 ms are 4 per millisecond, also between the messages.
        assert!(
            speeds[100..].iter().all(|s| (3..=5).contains(s)),
            "{speeds:?}"
        );
    }

    #[test]
    fn strength() {
        assert_eq!(window(0), Duration::ZERO);
        assert!((60..=80).contains(&window(6).as_millis()));
        assert_eq!(window(10), Duration::from_millis(150));
        assert_eq!(window(200), window(10));
        assert!((1..=10).all(|s| window(s) > window(s - 1)));
    }

    #[test]
    fn without_smoothing_at_once() {
        let mut smoother = Smoother::new(0);
        smoother.push(MS, 7, -5);
        assert_eq!(smoother.step(MS), (7, -5));
        assert!(!smoother.is_moving());
    }

    #[test]
    fn flush_gives_the_rest() {
        let mut smoother = Smoother::new(10);
        smoother.push(MS, 100, -50);
        let (x, y) = smoother.step(MS * 70);
        assert!(x > 0 && x < 100 && y < 0 && y > -50);
        assert_eq!(smoother.flush(), (100 - x, -50 - y));
        assert!(!smoother.is_moving());
        assert_eq!(smoother.flush(), (0, 0));
        assert_eq!(smoother.step(MS * 500), (0, 0));
    }

    #[test]
    fn changing_the_strength_does_not_jump() {
        let mut smoother = Smoother::new(10);
        smoother.push(MS, 1000, 0);
        let mut x = smoother.step(MS * 50).0;
        smoother.set_strength(0);
        let jump = smoother.step(MS * 51).0;
        assert!(jump < 20);
        x += jump;
        smoother.push(MS * 52, 10, 0);
        x += smoother.step(MS * 52).0;
        for ms in 53..300 {
            x += smoother.step(MS * ms).0;
        }
        assert_eq!(x, 1010);
    }

    #[test]
    fn extreme_input() {
        let mut smoother = Smoother::new(10);
        // Time that goes backwards, and far more messages than any TV sends.
        smoother.push(MS * 1000, i32::MAX, i32::MIN);
        for _ in 0..100_000 {
            smoother.push(MS * 500, i16::MAX.into(), i16::MIN.into());
        }
        assert!(smoother.steps.len() <= 2);
        let mut x = 0_i64;
        while smoother.is_moving() {
            x += i64::from(smoother.flush().0);
        }
        assert_eq!(x, i64::from(i32::MAX) + 100_000 * i64::from(i16::MAX));
    }
}
