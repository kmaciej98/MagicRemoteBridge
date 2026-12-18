// SPDX-License-Identifier: Apache-2.0

//! Decides when the cursor of this program is shown and when the user gets their own back.
//!
//! Changing the cursor takes time, because restoring it starts a program. So a thread of its own does it, one change after
//! the other, and always towards what is wanted at that moment.

use std::{
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crate::{error::Context, log, Error, Result};

/// How long the pointer has to be gone before the user gets their cursor back.
const HIDE_DELAY: Duration = Duration::from_millis(500);
/// After a logon Windows loads the cursors of the user, a little later than it says that somebody logged on.
const REAPPLY_DELAY: Duration = Duration::from_secs(2);
const RETRY_DELAY: Duration = Duration::from_secs(1);
const MAX_ATTEMPTS: u32 = 3;
/// How often to look whether the cursor of this program still has the right size, while it is shown. Windows says it only
/// to windows, and the agent must not have any.
const DISPLAY_INTERVAL: Duration = Duration::from_secs(2);
/// The pointer may appear and disappear quickly. Setting the cursor again each time would only cost time.
const REASSERT_INTERVAL: Duration = Duration::from_secs(1);

/// Changes the cursor and the pointer speed of Windows.
pub trait PointerControl: Send {
    /// `size` is [`crate::config::Config::pointer_size`].
    fn show_app_cursor(&mut self, size: u8) -> Result<()>;
    /// One pixel for one step, without acceleration.
    fn set_neutral_speed(&mut self) -> Result<()>;
    /// Both cursor and speed as the user has set them.
    fn restore_all(&mut self) -> Result<()>;
    fn restore_speed(&mut self) -> Result<()>;
    /// The size the cursor of this program should have now. It changes with the screen the pointer is on.
    fn cursor_size(&mut self, size: u8) -> u32;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Appearance {
    app_cursor: bool,
    neutral_speed: bool,
}

/// The decisions, without anything that happens. Times are counted from any fixed moment.
struct Policy {
    connected: bool,
    visible: bool,
    keep_cursor: bool,
    /// [`crate::config::Config::pointer_size`].
    size: u8,
    /// No more waiting, because this process is about to end.
    stopping: bool,
    /// Whether the cursor of this program is shown since the TV connected. Only then it can be kept.
    was_shown: bool,
    /// What Windows shows now. `None` if that is not certain, because a change failed or Windows changed it by itself.
    applied: Option<Appearance>,
    /// When `connected`, `visible` or `keep_cursor` changed last.
    changed: Duration,
    reapply_at: Option<Duration>,
    failed_attempts: u32,
    retry_at: Option<Duration>,
    /// The last change did not work, not even after several attempts.
    gave_up: bool,
    /// When the cursor of this program was set the last time.
    last_shown: Option<Duration>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            connected: false,
            visible: false,
            keep_cursor: false,
            size: crate::config::DEFAULT_POINTER_SIZE,
            stopping: false,
            was_shown: false,
            applied: Some(Appearance::default()),
            changed: Duration::ZERO,
            reapply_at: None,
            failed_attempts: 0,
            retry_at: None,
            gave_up: false,
            last_shown: None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Next {
    Change(Appearance),
    WaitUntil(Duration),
    /// Until something new is wanted.
    Wait,
}

impl Policy {
    fn set(&mut self, now: Duration, change: impl FnOnce(&mut Self)) {
        let before = self.wanted();
        change(self);
        if self.wanted() != before {
            self.changed = now;
            self.failed_attempts = 0;
            self.retry_at = None;
        }
    }

    fn wanted(&self) -> Appearance {
        let active = self.connected && self.visible && !self.stopping;
        let keep = self.connected && self.keep_cursor && self.was_shown && !self.stopping;
        Appearance {
            app_cursor: active || keep,
            neutral_speed: active,
        }
    }

    fn next(&mut self, now: Duration) -> Next {
        if self.reapply_at.is_some_and(|at| at <= now) {
            self.reapply_at = None;
            if self.wanted().app_cursor {
                self.applied = None;
            }
        }
        let wanted = self.wanted();
        let mut until = self.reapply_at;
        if self.applied != Some(wanted) {
            let shown = self.applied.unwrap_or_default();
            let shows = (wanted.app_cursor && !shown.app_cursor)
                || (wanted.neutral_speed && !shown.neutral_speed);
            // Showing has to be quick. Hiding waits, because the pointer often comes back.
            let mut at = if shows || self.stopping {
                now
            } else {
                self.changed + HIDE_DELAY
            };
            if let Some(retry) = self.retry_at.filter(|_| !self.stopping) {
                at = at.max(retry);
            }
            if at <= now {
                return Next::Change(wanted);
            }
            until = Some(until.map_or(at, |u| u.min(at)));
        }
        until.map_or(Next::Wait, Next::WaitUntil)
    }

    /// Sets the cursor again if it is shown.
    fn show_again(&mut self) {
        if self.applied.is_some_and(|a| a.app_cursor) {
            self.applied = None;
        }
    }

    /// The pointer appears again. A program may have changed the cursor meanwhile.
    fn appears(&mut self, now: Duration) {
        let long_ago = self
            .last_shown
            .is_some_and(|t| now.saturating_sub(t) >= REASSERT_INTERVAL);
        if !self.visible && long_ago {
            self.show_again();
        }
    }

    fn done(&mut self, now: Duration, change: Appearance, success: bool) {
        if success && change.app_cursor {
            self.last_shown = Some(now);
        }
        self.was_shown = change.app_cursor;
        self.failed_attempts = if success { 0 } else { self.failed_attempts + 1 };
        self.retry_at = None;
        // Giving up at some point is better than trying forever.
        if success || self.failed_attempts >= MAX_ATTEMPTS {
            self.failed_attempts = 0;
            self.gave_up = !success;
            self.applied = Some(change);
        } else {
            self.applied = None;
            self.retry_at = Some(now + RETRY_DELAY);
        }
    }
}

/// The thread that changes the pointer.
pub struct Pointer {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<bool>>,
}

struct Shared {
    policy: Mutex<Policy>,
    changed: Condvar,
    start: Instant,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Policy> {
        self.policy.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Pointer {
    pub fn new(control: Box<dyn PointerControl>) -> Result<Self> {
        let shared = Arc::new(Shared {
            policy: Mutex::default(),
            changed: Condvar::new(),
            start: Instant::now(),
        });
        let thread = thread::Builder::new()
            .name("pointer".into())
            .spawn({
                let shared = shared.clone();
                move || run(&shared, control)
            })
            .context("starting a thread")?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    pub fn set_connected(&self, connected: bool) {
        self.update(|policy| policy.connected = connected);
    }

    /// Each time the pointer appears, the cursor of this program is set again: a program may have changed it.
    pub fn set_visible(&self, visible: bool) {
        let now = self.shared.start.elapsed();
        self.update(|policy| {
            if visible {
                policy.appears(now);
            }
            policy.visible = visible;
        });
    }

    pub fn set_keep_cursor(&self, keep: bool) {
        self.update(|policy| policy.keep_cursor = keep);
    }

    /// A cursor that is shown changes its size at once.
    pub fn set_size(&self, size: u8) {
        self.update(|policy| {
            if policy.size != size {
                policy.size = size;
                policy.show_again();
            }
        });
    }

    pub fn session_changed(&self) {
        let at = self.shared.start.elapsed() + REAPPLY_DELAY;
        self.update(|policy| policy.reapply_at = Some(at));
    }

    /// Returns when the user has their cursor back, or an error if that did not work.
    pub fn finish(mut self) -> Result<()> {
        self.end()
    }

    fn end(&mut self) -> Result<()> {
        self.update(|policy| policy.stopping = true);
        match self.thread.take().map(JoinHandle::join) {
            None | Some(Ok(true)) => Ok(()),
            _ => Err(Error::Other(
                "the pointer of the user could not be restored".into(),
            )),
        }
    }

    fn update(&self, change: impl FnOnce(&mut Policy)) {
        self.shared.lock().set(self.shared.start.elapsed(), change);
        self.shared.changed.notify_one();
    }
}

impl Drop for Pointer {
    fn drop(&mut self) {
        // Whoever needs to know it calls `finish`.
        let _ = self.end();
    }
}

/// Returns whether the last change worked.
fn run(shared: &Shared, mut control: Box<dyn PointerControl>) -> bool {
    let mut policy = shared.lock();
    // The size of the cursor of this program while it is shown.
    let mut shown_size = None;
    loop {
        let now = shared.start.elapsed();
        if shown_size.is_some_and(|size| size != control.cursor_size(policy.size)) {
            policy.show_again();
        }
        match policy.next(now) {
            Next::Change(to) => {
                let (from, size) = (policy.applied, policy.size);
                // What is wanted may change while this runs. It is looked at again afterwards.
                drop(policy);
                let result = change(&mut *control, from, to, size);
                if let Err(e) = &result {
                    log::warning!("Changing the pointer: {e}");
                }
                shown_size = (to.app_cursor && result.is_ok()).then(|| control.cursor_size(size));
                policy = shared.lock();
                policy.done(shared.start.elapsed(), to, result.is_ok());
            }
            Next::WaitUntil(at) => {
                policy = shared
                    .changed
                    .wait_timeout(policy, at - now)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            Next::Wait if policy.stopping => return !policy.gave_up,
            Next::Wait if shown_size.is_some() => {
                policy = shared
                    .changed
                    .wait_timeout(policy, DISPLAY_INTERVAL)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            Next::Wait => {
                policy = shared
                    .changed
                    .wait(policy)
                    .unwrap_or_else(PoisonError::into_inner)
            }
        }
    }
}

/// `from` is `None` if it is not certain what Windows shows. Then everything is set.
fn change(
    control: &mut dyn PointerControl,
    from: Option<Appearance>,
    to: Appearance,
    size: u8,
) -> Result<()> {
    if !to.app_cursor {
        return control.restore_all();
    }
    if !from.is_some_and(|f| f.app_cursor) {
        control.show_app_cursor(size)?;
    }
    if from.is_some_and(|f| f.neutral_speed == to.neutral_speed) {
        return Ok(());
    }
    if to.neutral_speed {
        control.set_neutral_speed()
    } else {
        control.restore_speed()
    }
}

#[cfg(test)]
pub mod testing {
    use super::*;

    /// Keeps the names of the calls.
    #[derive(Clone, Default)]
    pub struct FakePointer {
        calls: Arc<Mutex<Vec<&'static str>>>,
        duration: Duration,
        pub failures: Arc<Mutex<u32>>,
        pub size: Arc<Mutex<u32>>,
        pub shown_with: Arc<Mutex<u8>>,
    }

    impl FakePointer {
        /// Every change takes this long.
        pub fn slow(duration: Duration) -> Self {
            Self {
                duration,
                ..Self::default()
            }
        }

        pub fn calls(&self) -> Vec<&'static str> {
            self.calls.lock().unwrap().clone()
        }

        fn call(&self, name: &'static str) -> Result<()> {
            thread::sleep(self.duration);
            self.calls.lock().unwrap().push(name);
            let mut failures = self.failures.lock().unwrap();
            if *failures > 0 {
                *failures -= 1;
                return Err(Error::Other("on purpose".into()));
            }
            Ok(())
        }
    }

    impl PointerControl for FakePointer {
        fn show_app_cursor(&mut self, size: u8) -> Result<()> {
            *self.shown_with.lock().unwrap() = size;
            self.call("show")
        }

        fn set_neutral_speed(&mut self) -> Result<()> {
            self.call("neutral")
        }

        fn restore_all(&mut self) -> Result<()> {
            self.call("restore all")
        }

        fn restore_speed(&mut self) -> Result<()> {
            self.call("restore speed")
        }

        fn cursor_size(&mut self, size: u8) -> u32 {
            *self.size.lock().unwrap() * u32::from(size)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{testing::FakePointer, *};

    const MS: Duration = Duration::from_millis(1);
    const SHOWN: Appearance = Appearance {
        app_cursor: true,
        neutral_speed: true,
    };
    const KEPT: Appearance = Appearance {
        app_cursor: true,
        neutral_speed: false,
    };
    const USERS: Appearance = Appearance {
        app_cursor: false,
        neutral_speed: false,
    };

    fn shown(keep_cursor: bool) -> Policy {
        let mut policy = Policy::default();
        policy.set(MS, |p| {
            (p.connected, p.visible, p.keep_cursor) = (true, true, keep_cursor)
        });
        assert_eq!(policy.next(MS), Next::Change(SHOWN));
        policy.done(MS, SHOWN, true);
        assert_eq!(policy.next(MS), Next::Wait);
        policy
    }

    #[test]
    fn nothing_happens_without_a_tv_or_a_pointer() {
        let mut policy = Policy::default();
        assert_eq!(policy.next(MS), Next::Wait);
        policy.set(MS, |p| p.connected = true);
        assert_eq!(policy.next(MS), Next::Wait);
        // Also if the cursor should be kept, because it was never shown.
        policy.set(MS, |p| p.keep_cursor = true);
        assert_eq!(policy.next(MS * 9999), Next::Wait);
    }

    #[test]
    fn hiding_waits_and_showing_again_cancels_it() {
        let mut policy = shown(false);
        policy.set(MS * 1000, |p| p.visible = false);
        assert_eq!(policy.next(MS * 1000), Next::WaitUntil(MS * 1500));
        policy.set(MS * 1400, |p| p.visible = true);
        assert_eq!(policy.next(MS * 1400), Next::Wait);
        policy.set(MS * 2000, |p| p.visible = false);
        // Told twice, but that does not start the waiting again.
        policy.set(MS * 2300, |p| p.visible = false);
        assert_eq!(policy.next(MS * 2500), Next::Change(USERS));
    }

    #[test]
    fn showing_during_a_restore_wins() {
        let mut policy = shown(false);
        policy.set(MS * 1000, |p| p.visible = false);
        assert_eq!(policy.next(MS * 1500), Next::Change(USERS));
        policy.set(MS * 1600, |p| p.visible = true);
        policy.done(MS * 1700, USERS, true);
        assert_eq!(policy.next(MS * 1700), Next::Change(SHOWN));
    }

    #[test]
    fn kept_cursor() {
        let mut policy = shown(true);
        policy.set(MS * 1000, |p| p.visible = false);
        assert_eq!(policy.next(MS * 1500), Next::Change(KEPT));
        policy.done(MS * 1500, KEPT, true);
        assert_eq!(policy.next(MS * 1500), Next::Wait);
        policy.set(MS * 2000, |p| p.connected = false);
        assert_eq!(policy.next(MS * 2500), Next::Change(USERS));
        policy.done(MS * 2500, USERS, true);
        // After a new connection the pointer has to be used first.
        policy.set(MS * 3000, |p| p.connected = true);
        assert_eq!(policy.next(MS * 9000), Next::Wait);
    }

    #[test]
    fn stopping_does_not_wait() {
        let mut policy = shown(true);
        policy.set(MS * 1000, |p| p.stopping = true);
        assert_eq!(policy.next(MS * 1000), Next::Change(USERS));
    }

    #[test]
    fn shown_again_after_a_logon() {
        let mut policy = shown(false);
        policy.reapply_at = Some(MS * 3000);
        assert_eq!(policy.next(MS * 1000), Next::WaitUntil(MS * 3000));
        assert_eq!(policy.next(MS * 3000), Next::Change(SHOWN));
        // The same for a cursor that is only kept.
        let mut policy = shown(true);
        policy.set(MS * 1000, |p| p.visible = false);
        assert_eq!(policy.next(MS * 1500), Next::Change(KEPT));
        policy.done(MS * 1500, KEPT, true);
        policy.reapply_at = Some(MS * 3000);
        assert_eq!(policy.next(MS * 3000), Next::Change(KEPT));
        // But not if it is not wanted.
        let mut policy = Policy {
            reapply_at: Some(MS * 3000),
            ..Policy::default()
        };
        assert_eq!(policy.next(MS * 3000), Next::Wait);
    }

    #[test]
    fn failures_are_repeated_a_few_times() {
        let mut policy = shown(false);
        policy.set(MS * 1000, |p| p.visible = false);
        for attempt in 0..u64::from(MAX_ATTEMPTS) {
            let now = MS * 1500 + RETRY_DELAY * attempt as u32;
            assert_eq!(policy.next(now), Next::Change(USERS));
            policy.done(now, USERS, false);
        }
        assert_eq!(policy.next(MS * 99_999), Next::Wait);
    }

    #[test]
    fn what_failed_half_way_is_restored_too() {
        let mut policy = Policy::default();
        policy.set(MS, |p| (p.connected, p.visible) = (true, true));
        assert_eq!(policy.next(MS), Next::Change(SHOWN));
        policy.done(MS, SHOWN, false);
        policy.set(MS * 2, |p| p.visible = false);
        assert_eq!(policy.next(MS * 600), Next::Change(USERS));
    }

    #[test]
    fn the_thread_restores_before_it_ends() {
        let fake = FakePointer::slow(MS * 20);
        let pointer = Pointer::new(Box::new(fake.clone())).unwrap();
        pointer.set_connected(true);
        pointer.set_visible(true);
        thread::sleep(MS * 200);
        assert_eq!(fake.calls(), ["show", "neutral"]);
        *fake.failures.lock().unwrap() = 1;
        pointer.finish().unwrap();
        assert_eq!(
            fake.calls(),
            ["show", "neutral", "restore all", "restore all"]
        );
        // It never works.
        let pointer = Pointer::new(Box::new(fake.clone())).unwrap();
        *fake.failures.lock().unwrap() = 99;
        pointer.set_connected(true);
        pointer.set_visible(true);
        thread::sleep(MS * 200);
        assert!(pointer.finish().is_err());
    }

    #[test]
    fn shown_again_when_it_appears_and_when_the_screen_changes() {
        let mut policy = shown(false);
        policy.set(MS * 500, |p| p.visible = false);
        policy.set(MS * 600, |p| {
            p.appears(MS * 600);
            p.visible = true;
        });
        assert_eq!(policy.next(MS * 600), Next::Wait, "not again so soon");
        policy.set(MS * 1700, |p| p.visible = false);
        policy.set(MS * 1800, |p| {
            p.appears(MS * 1800);
            p.visible = true;
        });
        assert_eq!(policy.next(MS * 1800), Next::Change(SHOWN));

        let fake = FakePointer::default();
        let pointer = Pointer::new(Box::new(fake.clone())).unwrap();
        pointer.set_connected(true);
        pointer.set_visible(true);
        thread::sleep(MS * 100);
        *fake.size.lock().unwrap() = 128;
        thread::sleep(DISPLAY_INTERVAL + MS * 500);
        assert_eq!(fake.calls(), ["show", "neutral", "show", "neutral"]);
    }

    #[test]
    fn a_new_size_is_shown_at_once() {
        let fake = FakePointer::default();
        let pointer = Pointer::new(Box::new(fake.clone())).unwrap();
        pointer.set_size(60);
        pointer.set_connected(true);
        pointer.set_visible(true);
        thread::sleep(MS * 100);
        assert_eq!(*fake.shown_with.lock().unwrap(), 60);
        pointer.set_size(60);
        pointer.set_size(120);
        thread::sleep(MS * 100);
        assert_eq!(fake.calls(), ["show", "neutral", "show", "neutral"]);
        assert_eq!(*fake.shown_with.lock().unwrap(), 120);
    }

    #[test]
    fn quick_changes_end_in_the_right_state() {
        let fake = FakePointer::slow(MS * 5);
        let pointer = Pointer::new(Box::new(fake.clone())).unwrap();
        pointer.set_connected(true);
        for i in 0..50 {
            pointer.set_visible(i % 2 == 0);
            thread::sleep(MS * 3);
        }
        pointer.set_visible(true);
        thread::sleep(MS * 700);
        assert_eq!(fake.calls(), ["show", "neutral"]);
    }
}
