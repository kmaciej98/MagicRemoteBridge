// SPDX-License-Identifier: Apache-2.0

//! Plays the movement of the remote back as evenly as the TV measured it.
//!
//! The TV measures about every 10 ms, but the network delivers the messages in bunches: over Wi-Fi often several at once,
//! then nothing for 30 ms or more. Moving the cursor when a message arrives makes it look jerky. So every message carries
//! the time of the TV when it was measured, and is played a fixed time after that, when nearly every message has arrived.
//! Each one moves the cursor evenly over the time since the previous one, as the remote moved.
//!
//! - The clocks of the TV and the PC differ by an unknown amount. The smallest difference between arrival and measurement
//!   in the last messages is the fastest the network was. A message that arrives later than that was delayed.
//! - A message is needed when its movement begins, which is when the previous one was measured. So the waiting has to be
//!   a little more than most messages need: their delay plus the time since the one before (the 95th percentile). It grows
//!   at once when the network gets worse and shrinks slowly, so that the motion does not keep changing its pace.
//!
//! There is no clock in here. The caller says what time it is, all times are in microseconds.

use std::collections::VecDeque;

use crate::config::MotionBuffer;

/// How many of the last messages count: about 1.3 s of movement.
const WINDOW: usize = 128;
/// Added to the measured need, for the timer and for what the window has not seen.
const MARGIN: i64 = 2_000;
const MAX_DELAY: i64 = 100_000;
/// How fast the waiting gets shorter when the network gets better, per second.
const FALL_PER_SECOND: i64 = 20_000;
/// How fast the difference between the clocks may grow, per second. Clocks of TVs and PCs differ by far less than 0.1 %.
const DRIFT_PER_SECOND: i64 = 1_000;
/// The usual time between two measurements, for a message without a predecessor.
const USUAL_INTERVAL: i64 = 10_000;
/// A longer time between two measurements means that the remote rested in between.
const MAX_INTERVAL: i64 = 50_000;
/// After this long without a message the clock of the TV is learnt anew: it may be another TV, or its time may have
/// started again.
const PAUSE: i64 = 1_000_000;
/// Segments that start and end within this time are one. Limits how many there can be at once.
const MERGE: i64 = 500;
const MAX_SEGMENTS: usize = 1024;

pub struct Playout {
    mode: MotionBuffer,
    segments: VecDeque<Segment>,
    /// Sum of the segments that are over. Whole numbers, so that nothing gets lost by rounding.
    finished: (i64, i64),
    /// What was given to the caller so far, counted from the same start as `finished`.
    moved: (i64, i64),
    clock: Option<Clock>,
    /// The last messages.
    recent: VecDeque<Sample>,
    delay: i64,
}

/// A part of the movement that is spread evenly over a time.
struct Segment {
    start: i64,
    end: i64,
    distance: (i64, i64),
}

impl Segment {
    fn progress(&self, now: i64) -> f64 {
        if now >= self.end {
            1.0
        } else if now <= self.start {
            0.0
        } else {
            (now - self.start) as f64 / (self.end - self.start) as f64
        }
    }
}

/// What is known about the clock of the TV.
struct Clock {
    /// Local time minus TV time for a message that was not delayed.
    offset: i64,
    last_measured: i64,
    last_arrival: i64,
}

struct Sample {
    /// Arrival minus measurement.
    difference: i64,
    /// Time since the previous measurement.
    interval: i64,
}

impl Playout {
    pub fn new(mode: MotionBuffer) -> Self {
        Self {
            mode,
            segments: VecDeque::new(),
            finished: (0, 0),
            moved: (0, 0),
            clock: None,
            recent: VecDeque::new(),
            delay: 0,
        }
    }

    pub fn set_mode(&mut self, mode: MotionBuffer) {
        self.mode = mode;
    }

    /// Adds movement that arrived at `now`. `measured` is the time of the TV, or `None` if it does not send it, and then
    /// the movement is played at once.
    pub fn push(&mut self, now: i64, measured: Option<i64>, dx: i32, dy: i32) {
        let Some(measured) = measured else {
            self.finished.0 += i64::from(dx);
            self.finished.1 += i64::from(dy);
            return;
        };
        let continues = self
            .clock
            .as_ref()
            .filter(|clock| now - clock.last_arrival <= PAUSE && measured >= clock.last_measured);
        let Some(clock) = continues else {
            self.start_anew(now, measured, dx, dy);
            return;
        };
        let interval = match measured - clock.last_measured {
            gap @ 0..=MAX_INTERVAL => gap,
            _ => USUAL_INTERVAL,
        };
        let elapsed = now - clock.last_arrival;
        let previous = clock.offset;
        self.remember(Sample {
            difference: now - measured,
            interval,
        });
        let fastest = self
            .recent
            .iter()
            .map(|s| s.difference)
            .min()
            .unwrap_or(previous);
        // Earlier is believed at once. Later only as fast as clocks can drift apart.
        let allowed = DRIFT_PER_SECOND * elapsed / 1_000_000;
        let offset = previous + (fastest - previous).min(allowed);
        self.clock = Some(Clock {
            offset,
            last_measured: measured,
            last_arrival: now,
        });
        self.adapt_delay(offset, elapsed);
        self.add(measured + offset, interval, dx, dy);
    }

    fn start_anew(&mut self, now: i64, measured: i64, dx: i32, dy: i32) {
        self.recent.clear();
        self.remember(Sample {
            difference: now - measured,
            interval: USUAL_INTERVAL,
        });
        let offset = now - measured;
        self.clock = Some(Clock {
            offset,
            last_measured: measured,
            last_arrival: now,
        });
        // The waiting from before is still the best guess for the network.
        if let MotionBuffer::Fixed(ms) = self.mode {
            self.delay = i64::from(ms) * 1000;
        }
        self.add(now, USUAL_INTERVAL, dx, dy);
    }

    fn remember(&mut self, sample: Sample) {
        self.recent.push_back(sample);
        if self.recent.len() > WINDOW {
            self.recent.pop_front();
        }
    }

    fn adapt_delay(&mut self, offset: i64, elapsed: i64) {
        let target = match self.mode {
            MotionBuffer::Fixed(ms) => {
                self.delay = i64::from(ms) * 1000;
                return;
            }
            MotionBuffer::Auto => {
                let mut needs: Vec<i64> = self
                    .recent
                    .iter()
                    .map(|s| s.difference - offset + s.interval)
                    .collect();
                let at = (needs.len() * 95 / 100).min(needs.len() - 1);
                let (_, percentile, _) = needs.select_nth_unstable(at);
                (*percentile + MARGIN).clamp(0, MAX_DELAY)
            }
        };
        self.delay = if target >= self.delay {
            target
        } else {
            target.max(self.delay - FALL_PER_SECOND * elapsed / 1_000_000)
        };
    }

    /// Movement that was measured at `local` time and took `interval`.
    fn add(&mut self, local: i64, interval: i64, dx: i32, dy: i32) {
        let end = local + self.delay;
        let start = end - interval;
        let distance = (i64::from(dx), i64::from(dy));
        match self.segments.back_mut() {
            Some(last) if (last.start - start).abs() < MERGE && (last.end - end).abs() < MERGE => {
                last.distance.0 += distance.0;
                last.distance.1 += distance.1;
            }
            _ => self.segments.push_back(Segment {
                start,
                end,
                distance,
            }),
        }
        if self.segments.len() > MAX_SEGMENTS {
            self.finish_first();
        }
    }

    /// Returns how far to move the cursor now, in whole pixels.
    pub fn step(&mut self, now: i64) -> (i32, i32) {
        let mut finished = self.finished;
        self.segments.retain(|segment| {
            let over = now >= segment.end;
            if over {
                finished.0 += segment.distance.0;
                finished.1 += segment.distance.1;
            }
            !over
        });
        self.finished = finished;
        let (mut x, mut y) = (0.0, 0.0);
        for segment in &self.segments {
            let progress = segment.progress(now);
            x += segment.distance.0 as f64 * progress;
            y += segment.distance.1 as f64 * progress;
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
        while !self.segments.is_empty() {
            self.finish_first();
        }
        self.take((
            self.finished.0 - self.moved.0,
            self.finished.1 - self.moved.1,
        ))
    }

    pub fn is_moving(&self) -> bool {
        !self.segments.is_empty() || self.finished != self.moved
    }

    fn finish_first(&mut self) {
        if let Some(segment) = self.segments.pop_front() {
            self.finished.0 += segment.distance.0;
            self.finished.1 += segment.distance.1;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = 1000;

    /// Messages as (arrival, measured, dx) in milliseconds.
    type Messages = Vec<(i64, i64, i32)>;

    /// The TV measures every 10 ms, and the network delivers in bunches every 35 ms, as measured on a real PC.
    fn bunched(seconds: i64, dx: i32) -> Messages {
        (0..seconds * 100)
            .map(|i| {
                // Its own clock starts somewhere else entirely.
                let measured = 1_000_000 + i * 10;
                let arrival = (i * 10 + 34) / 35 * 35 + 3;
                (arrival, measured, dx)
            })
            .collect()
    }

    /// Plays messages and returns the movement in each millisecond.
    fn play(playout: &mut Playout, messages: &Messages, from: i64, until: i64) -> Vec<i32> {
        let mut next = 0;
        (from..until)
            .map(|ms| {
                while next < messages.len() && messages[next].0 <= ms {
                    let (_, measured, dx) = messages[next];
                    playout.push(ms * MS, Some(measured * MS), dx, 0);
                    next += 1;
                }
                playout.step(ms * MS).0
            })
            .collect()
    }

    #[test]
    fn bunches_come_out_evenly() {
        let mut playout = Playout::new(MotionBuffer::Auto);
        let messages = bunched(4, 10);
        let steps = play(&mut playout, &messages, 0, 4_200);
        // 10 pixels every 10 ms are one per millisecond, after a second to learn the network.
        let steady = &steps[1_000..3_900];
        assert!(steady.iter().all(|&s| s == 1), "{steady:?}");
        // Bunches of 35 ms and the 10 ms that a message stands for, with the margin.
        assert!(
            (40 * MS..=50 * MS).contains(&playout.delay),
            "{}",
            playout.delay
        );
        assert_eq!(steps.iter().sum::<i32>(), 4_000, "nothing lost");
    }

    #[test]
    fn never_ahead_never_back_never_lost() {
        let mut seed = 7_u32;
        let mut random = |limit: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) % limit
        };
        let mut messages: Messages = (0..400)
            .map(|i| {
                let measured = i * 10;
                (
                    measured + i64::from(random(60)),
                    measured,
                    random(30) as i32,
                )
            })
            .collect();
        messages.sort_by_key(|m| m.0);
        for mode in [
            MotionBuffer::Auto,
            MotionBuffer::Fixed(0),
            MotionBuffer::Fixed(100),
        ] {
            let mut playout = Playout::new(mode);
            let steps = play(&mut playout, &messages, 0, 4_300);
            assert!(steps.iter().all(|&s| s >= 0), "only to the right");
            let mut position = 0;
            for (ms, step) in steps.iter().enumerate() {
                position += step;
                let arrived: i32 = messages
                    .iter()
                    .filter(|m| m.0 <= ms as i64)
                    .map(|m| m.2)
                    .sum();
                assert!(position <= arrived, "ahead of what arrived");
            }
            assert_eq!(position, messages.iter().map(|m| m.2).sum::<i32>());
            assert!(!playout.is_moving());
        }
    }

    #[test]
    fn the_delay_grows_at_once_and_shrinks_slowly() {
        let mut playout = Playout::new(MotionBuffer::Auto);
        // A smooth network first: only the 10 ms that each message stands for.
        let smooth: Messages = (0..200).map(|i| (i * 10, i * 10, 1)).collect();
        play(&mut playout, &smooth, 0, 2_000);
        assert!(playout.delay <= 13 * MS, "{}", playout.delay);
        // Then the network stalls for 40 ms every 100 ms, and the messages that wait arrive together.
        for i in 200..300 {
            let arrival = (i * 10).max(i / 10 * 100 + 40);
            playout.push(arrival * MS, Some(i * 10 * MS), 1, 0);
        }
        assert!(playout.delay >= 40 * MS, "{}", playout.delay);
        // Smooth again. When the stalls have left the window, it shrinks by at most 20 ms per second.
        for i in 300..700 {
            playout.push(i * 10 * MS, Some(i * 10 * MS), 1, 0);
            if i == 300 + WINDOW as i64 + 2 {
                assert!(playout.delay >= 30 * MS, "{}", playout.delay);
            }
        }
        assert!(playout.delay <= 13 * MS, "{}", playout.delay);
    }

    #[test]
    fn a_fixed_delay_is_kept() {
        let mut playout = Playout::new(MotionBuffer::Fixed(50));
        playout.push(0, Some(0), 10, 0);
        playout.push(10 * MS, Some(10 * MS), 10, 0);
        // The first stands for the 10 ms before it was measured.
        assert_eq!(playout.step(39 * MS).0, 0);
        assert_eq!(playout.step(55 * MS).0, 15);
        assert_eq!(playout.step(60 * MS).0, 5);
        assert!(!playout.is_moving());
    }

    #[test]
    fn without_the_time_of_the_tv_at_once() {
        let mut playout = Playout::new(MotionBuffer::Auto);
        playout.push(0, None, 7, -5);
        playout.push(10 * MS, None, 7, -5);
        assert_eq!(playout.step(10 * MS), (14, -10));
    }

    #[test]
    fn pauses_start_anew() {
        let mut playout = Playout::new(MotionBuffer::Auto);
        let first: Messages = (0..100).map(|i| (i * 10 + 1, i * 10, 1)).collect();
        play(&mut playout, &first, 0, 1_100);
        assert!(!playout.is_moving());
        // Five seconds later, from a TV whose clock started again.
        playout.push(6_001 * MS, Some(3 * MS), 10, 0);
        let mut moved = 0;
        for ms in 6_001..6_030 {
            moved += playout.step(ms * MS).0;
        }
        assert_eq!(moved, 10);
    }

    #[test]
    fn the_clocks_may_drift_apart() {
        for drift in [9_995, 10_005] {
            let mut playout = Playout::new(MotionBuffer::Auto);
            // The clock of the TV is 0.05 % slow or fast: in 20 s, 10 ms.
            for i in 0..2_000 {
                playout.push(i * 10 * MS, Some(i * drift), 1, 0);
            }
            assert!(playout.delay <= 13 * MS, "{drift}: {}", playout.delay);
        }
    }

    #[test]
    fn extreme_input() {
        let mut playout = Playout::new(MotionBuffer::Auto);
        playout.push(1_000 * MS, Some(i64::MIN / 4), i32::MAX, i32::MIN);
        for i in 0..100_000 {
            playout.push(
                500 * MS,
                Some(i * 7_919 % 1_000_000),
                i16::MAX.into(),
                i16::MIN.into(),
            );
        }
        assert!(playout.segments.len() <= MAX_SEGMENTS);
        assert!(playout.delay <= MAX_DELAY);
        let mut x = 0_i64;
        while playout.is_moving() {
            x += i64::from(playout.flush().0);
        }
        assert_eq!(x, i64::from(i32::MAX) + 100_000 * i64::from(i16::MAX));
    }
}
