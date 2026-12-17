// SPDX-License-Identifier: Apache-2.0

//! Shutting the PC down when nobody uses it while a TV is connected.

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Announce that Windows will shut down.
    Announce,
    /// Somebody is there after all.
    Cancel,
}

#[derive(Default)]
pub struct AutoShutDown {
    /// `None` if it is switched off.
    after: Option<Duration>,
    /// Since when a TV is connected.
    connected: Option<Instant>,
    announced: Option<Instant>,
}

impl AutoShutDown {
    pub fn set_minutes(&mut self, minutes: Option<u32>) {
        self.after = minutes.map(|m| Duration::from_secs(u64::from(m) * 60));
    }

    pub fn set_connected(&mut self, now: Instant, connected: bool) {
        self.connected = connected.then(|| self.connected.unwrap_or(now));
    }

    /// Whether anybody has to tell this how long the PC has been idle.
    pub fn needs_reports(&self) -> bool {
        self.after.is_some() || self.announced.is_some()
    }

    /// `idle` is the time since the last input of any kind, or `None` if it is not known now.
    pub fn update(&mut self, now: Instant, idle: Option<Duration>) -> Option<Decision> {
        if let Some(announced) = self.announced {
            // The time since the input is in whole seconds, so it can look older than it is.
            let since = now.saturating_duration_since(announced);
            let used = idle.is_some_and(|idle| idle + Duration::from_secs(1) < since);
            if used || self.after.is_none() || self.connected.is_none() {
                self.announced = None;
                return Some(Decision::Cancel);
            }
            return None;
        }
        // Not right after the TV was switched on, even if the PC was not used for hours.
        let connected = now.saturating_duration_since(self.connected?);
        if idle?.min(connected) < self.after? {
            return None;
        }
        self.announced = Some(now);
        Some(Decision::Announce)
    }

    /// Somebody is there, although there was no input. Returns whether a shutdown has to be cancelled.
    pub fn used(&mut self, now: Instant) -> bool {
        self.connected = self.connected.and(Some(now));
        self.announced.take().is_some()
    }

    /// The shutdown that was announced does not happen. The time starts again, so it is tried later.
    pub fn refused(&mut self, now: Instant) {
        self.used(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    fn connected(minutes: Option<u32>) -> (AutoShutDown, Instant) {
        let (mut auto, start) = (AutoShutDown::default(), Instant::now());
        auto.set_minutes(minutes);
        auto.set_connected(start, true);
        (auto, start)
    }

    #[test]
    fn announces_once_and_cancels_on_input() {
        let (mut auto, start) = connected(Some(30));
        // Nobody used the PC for hours, but the TV has just been switched on.
        assert_eq!(auto.update(start + MINUTE, Some(MINUTE * 300)), None);
        assert_eq!(auto.update(start + MINUTE * 29, Some(MINUTE * 29)), None);
        assert_eq!(
            auto.update(start + MINUTE * 30, Some(MINUTE * 30)),
            Some(Decision::Announce)
        );
        assert_eq!(auto.update(start + MINUTE * 31, Some(MINUTE * 31)), None);
        assert_eq!(
            auto.update(start + MINUTE * 32, Some(Duration::ZERO)),
            Some(Decision::Cancel)
        );
        assert_eq!(auto.update(start + MINUTE * 33, Some(MINUTE)), None);
        assert_eq!(
            auto.update(start + MINUTE * 62, Some(MINUTE * 30)),
            Some(Decision::Announce)
        );
    }

    #[test]
    fn cancelled_when_the_tv_goes_or_the_user_switches_it_off() {
        for change in [
            |a: &mut AutoShutDown, now| a.set_connected(now, false),
            |a: &mut AutoShutDown, _| {
                a.set_minutes(None);
            },
        ] {
            let (mut auto, start) = connected(Some(1));
            let now = start + MINUTE * 2;
            assert_eq!(auto.update(now, Some(MINUTE * 2)), Some(Decision::Announce));
            change(&mut auto, now);
            assert!(auto.needs_reports() || auto.connected.is_none());
            assert_eq!(auto.update(now, None), Some(Decision::Cancel));
            assert_eq!(auto.update(now + MINUTE * 5, Some(MINUTE * 7)), None);
        }
    }

    #[test]
    fn off_by_default_and_without_a_tv() {
        let (mut auto, start) = connected(None);
        assert_eq!(auto.update(start + MINUTE * 999, Some(MINUTE * 999)), None);
        assert!(!auto.needs_reports());
        let mut auto = AutoShutDown::default();
        auto.set_minutes(Some(1));
        assert_eq!(auto.update(start + MINUTE * 999, Some(MINUTE * 999)), None);
        // Without knowing anything, nothing happens.
        let (mut auto, start) = connected(Some(1));
        assert_eq!(auto.update(start + MINUTE * 999, None), None);
    }

    #[test]
    fn tried_again_after_a_refusal() {
        let (mut auto, start) = connected(Some(10));
        let now = start + MINUTE * 10;
        assert_eq!(
            auto.update(now, Some(MINUTE * 10)),
            Some(Decision::Announce)
        );
        auto.refused(now);
        // There is nothing to cancel. It could be the shutdown of somebody else.
        assert_eq!(auto.update(now + MINUTE, Some(Duration::ZERO)), None);
        assert_eq!(auto.update(now + MINUTE * 9, Some(MINUTE * 19)), None);
        assert_eq!(
            auto.update(now + MINUTE * 10, Some(MINUTE * 20)),
            Some(Decision::Announce)
        );
    }

    #[test]
    fn rounded_seconds_are_not_input() {
        let (mut auto, start) = connected(Some(1));
        assert_eq!(
            auto.update(start + MINUTE, Some(MINUTE)),
            Some(Decision::Announce)
        );
        let later = start + MINUTE + Duration::from_millis(1990);
        assert_eq!(auto.update(later, Some(Duration::from_secs(61))), None);
    }
}
