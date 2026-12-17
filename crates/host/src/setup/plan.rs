// SPDX-License-Identifier: Apache-2.0

//! The order in which things are installed and removed, and how to get back when something fails.

use super::{SetupError, Step};
use crate::{log, Error, Result};

/// Something Windows has to know about the program. Every part can be registered again at any time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Service,
    Firewall,
    EventLog,
    TrayAutostart,
    StartMenu,
    AppsList,
}

const PARTS: [Part; 6] = [
    Part::Service,
    Part::Firewall,
    Part::EventLog,
    Part::TrayAutostart,
    Part::StartMenu,
    Part::AppsList,
];

/// What differs between installations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registration {
    pub version: String,
    pub start_with_windows: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Previous {
    pub registration: Registration,
    pub was_running: bool,
}

/// The PC, as far as the installation changes it.
pub trait Machine {
    fn previous(&self) -> Option<Previous>;
    /// Secures the folders and puts the new program next to the old one. The old one does not notice.
    fn prepare(&mut self) -> Result<()>;
    /// Stops the service and closes everything else of the installed program. Until the service is registered again, Windows
    /// does not restart it.
    fn stop(&mut self) -> Result<()>;
    /// Moves the old program aside and the new one in its place.
    fn swap(&mut self) -> Result<()>;
    /// The opposite of [`Self::swap`], also if that was only half done.
    fn swap_back(&mut self) -> Result<()>;
    fn register(&mut self, part: Part, registration: &Registration) -> Result<()>;
    /// Does nothing if there is nothing to remove.
    fn unregister(&mut self, part: Part) -> Result<()>;
    /// Returns when the service really runs.
    fn start_service(&mut self) -> Result<()>;
    fn start_tray(&mut self) -> Result<()>;
    /// Deletes what [`Self::prepare`] and [`Self::swap`] left over.
    fn clean_up(&mut self);
    fn remove_settings(&mut self) -> Result<()>;
    fn remove_files(&mut self) -> Result<()>;
}

/// What has been touched so far.
#[derive(Default)]
struct Changes {
    stopped: bool,
    swapped: bool,
    parts: Vec<Part>,
}

pub fn install(
    machine: &mut dyn Machine,
    version: &str,
    progress: &mut dyn FnMut(Step),
) -> Result<(), SetupError> {
    let previous = machine.previous();
    let registration = Registration {
        version: version.into(),
        start_with_windows: previous
            .as_ref()
            .is_none_or(|p| p.registration.start_with_windows),
    };
    let mut changes = Changes::default();
    let mut step = Step::Preparing;
    let mut report = |new| {
        step = new;
        progress(new);
    };
    if let Err(cause) = replace(machine, &registration, &mut changes, &mut report) {
        log::error!("The installation failed while {step:?}: {cause}");
        progress(Step::RollingBack);
        let undone = roll_back(machine, previous.as_ref(), &changes);
        // Otherwise the files that were moved aside may be all that is left of the old version.
        if undone {
            machine.clean_up();
        }
        return Err(SetupError::Failed {
            step,
            cause,
            undone,
        });
    }
    machine.clean_up();
    progress(Step::StartingTray);
    // Nobody may be logged on, and it starts with the next logon anyway.
    if let Err(e) = machine.start_tray() {
        log::warning!("The tray does not start: {e}");
    }
    Ok(())
}

fn replace(
    machine: &mut dyn Machine,
    registration: &Registration,
    changes: &mut Changes,
    report: &mut dyn FnMut(Step),
) -> Result<()> {
    report(Step::Preparing);
    machine.prepare()?;
    // From here on every change is noted before it is made, because it may fail half way.
    report(Step::ClosingOldVersion);
    changes.stopped = true;
    machine.stop()?;
    report(Step::CopyingFiles);
    changes.swapped = true;
    machine.swap()?;
    report(Step::Registering);
    for part in PARTS {
        changes.parts.push(part);
        machine.register(part, registration)?;
    }
    report(Step::StartingService);
    machine.start_service()
}

/// Returns whether everything could be restored.
fn roll_back(machine: &mut dyn Machine, previous: Option<&Previous>, changes: &Changes) -> bool {
    let mut undone = true;
    let mut attempt = |what: &str, result: Result<()>| {
        if let Err(e) = result {
            log::error!("Could not undo: {what}: {e}");
            undone = false;
        }
    };
    if changes.swapped {
        // The new version may run already.
        attempt("stopping", machine.stop());
        attempt("files", machine.swap_back());
    }
    // Stopping has changed the service.
    let mut parts = changes.parts.clone();
    if changes.stopped && !parts.contains(&Part::Service) {
        parts.insert(0, Part::Service);
    }
    for &part in parts.iter().rev() {
        let result = match previous {
            Some(previous) => machine.register(part, &previous.registration),
            None => machine.unregister(part),
        };
        attempt(&format!("{part:?}"), result);
    }
    if changes.stopped && previous.is_some_and(|p| p.was_running) {
        let started = machine.start_service();
        let tray = started.is_ok().then(|| machine.start_tray());
        attempt("starting the service", started);
        attempt("starting the tray", tray.unwrap_or(Ok(())));
    }
    undone
}

pub fn uninstall(
    machine: &mut dyn Machine,
    remove_settings: bool,
    progress: &mut dyn FnMut(Step),
) -> Result<(), SetupError> {
    let mut first: Option<(Step, Error)> = None;
    let mut attempt = |step, result: Result<()>| {
        if let Err(e) = result {
            log::error!("Uninstalling, {step:?}: {e}");
            first.get_or_insert((step, e));
        }
    };
    progress(Step::ClosingOldVersion);
    // Also brings back the cursor of the user.
    attempt(Step::ClosingOldVersion, machine.stop());
    progress(Step::Removing);
    for part in PARTS {
        attempt(Step::Removing, machine.unregister(part));
    }
    if remove_settings {
        attempt(Step::Removing, machine.remove_settings());
    }
    attempt(Step::Removing, machine.remove_files());
    match first {
        None => Ok(()),
        Some((step, cause)) => Err(SetupError::Failed {
            step,
            cause,
            undone: false,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a user would find on the PC.
    #[derive(Clone, Debug, Default, PartialEq)]
    struct State {
        program: Option<&'static str>,
        registered: Vec<(Part, Registration)>,
        service_runs: bool,
        tray_runs: bool,
        settings: bool,
        /// Windows starts the service again after a crash.
        restarts: bool,
    }

    #[derive(Default)]
    struct FakePc {
        state: State,
        staged: Option<&'static str>,
        aside: Option<&'static str>,
        calls: usize,
        /// The call that fails, after doing its work or before.
        fail_at: Option<usize>,
        fail_late: bool,
        /// Always fails.
        broken: Option<&'static str>,
    }

    impl FakePc {
        fn empty() -> Self {
            Self {
                state: State {
                    settings: true,
                    ..State::default()
                },
                ..Self::default()
            }
        }

        fn with_old_version(start_with_windows: bool) -> Self {
            let mut pc = Self::empty();
            pc.state.program = Some("old");
            let old = Registration {
                version: "old".into(),
                start_with_windows,
            };
            pc.state.registered = PARTS.map(|part| (part, old.clone())).to_vec();
            (pc.state.service_runs, pc.state.tray_runs, pc.state.restarts) = (true, true, true);
            pc
        }

        fn call(&mut self, name: &str, change: impl FnOnce(&mut Self)) -> Result<()> {
            if self.broken == Some(name) {
                return Err(Error::Other("broken".into()));
            }
            let fails = self.fail_at == Some(self.calls);
            self.calls += 1;
            if !fails || self.fail_late {
                change(self);
            }
            if fails {
                Err(Error::Other("on purpose".into()))
            } else {
                Ok(())
            }
        }

        fn find(&self, part: Part) -> Option<&Registration> {
            self.state
                .registered
                .iter()
                .find(|(p, _)| *p == part)
                .map(|(_, r)| r)
        }
    }

    impl Machine for FakePc {
        fn previous(&self) -> Option<Previous> {
            let registration = self.find(Part::Service)?.clone();
            Some(Previous {
                registration,
                was_running: self.state.service_runs,
            })
        }

        fn prepare(&mut self) -> Result<()> {
            self.call("prepare", |pc| pc.staged = Some("new"))
        }

        fn stop(&mut self) -> Result<()> {
            self.call("stop", |pc| {
                (pc.state.service_runs, pc.state.tray_runs, pc.state.restarts) =
                    (false, false, false);
            })
        }

        fn swap(&mut self) -> Result<()> {
            assert!(!self.state.service_runs && self.staged.is_some());
            self.call("swap", |pc| {
                pc.aside = pc.state.program.take();
                pc.state.program = pc.staged.take();
            })
        }

        fn swap_back(&mut self) -> Result<()> {
            assert!(!self.state.service_runs);
            self.call("swap_back", |pc| {
                // If nothing was moved yet, the program that is there is the old one.
                if pc.staged.is_none() {
                    pc.state.program = pc.aside.take();
                }
            })
        }

        fn register(&mut self, part: Part, registration: &Registration) -> Result<()> {
            assert!(self.state.program.is_some());
            self.call("register", |pc| {
                pc.state.restarts |= part == Part::Service;
                pc.state.registered.retain(|(p, _)| *p != part);
                pc.state.registered.push((part, registration.clone()));
                pc.state.registered.sort_by_key(|(p, _)| *p as u8);
            })
        }

        fn unregister(&mut self, part: Part) -> Result<()> {
            self.call("unregister", |pc| {
                pc.state.restarts &= part != Part::Service;
                pc.state.registered.retain(|(p, _)| *p != part);
            })
        }

        fn start_service(&mut self) -> Result<()> {
            assert!(self.find(Part::Service).is_some() && self.state.program.is_some());
            self.call("start_service", |pc| pc.state.service_runs = true)
        }

        fn start_tray(&mut self) -> Result<()> {
            assert!(self.state.service_runs, "the service starts it");
            self.call("start_tray", |pc| pc.state.tray_runs = true)
        }

        fn clean_up(&mut self) {
            (self.staged, self.aside) = (None, None);
        }

        fn remove_settings(&mut self) -> Result<()> {
            assert!(!self.state.service_runs);
            self.call("remove_settings", |pc| pc.state.settings = false)
        }

        fn remove_files(&mut self) -> Result<()> {
            assert!(!self.state.service_runs);
            self.call("remove_files", |pc| pc.state.program = None)
        }
    }

    fn installed(version: &str, start_with_windows: bool) -> State {
        let registration = Registration {
            version: version.into(),
            start_with_windows,
        };
        State {
            program: Some("new"),
            registered: PARTS.map(|part| (part, registration.clone())).to_vec(),
            service_runs: true,
            tray_runs: true,
            settings: true,
            restarts: true,
        }
    }

    #[test]
    fn first_installation() {
        let mut pc = FakePc::empty();
        let mut steps = Vec::new();
        install(&mut pc, "2", &mut |step| steps.push(step)).unwrap();
        assert_eq!(pc.state, installed("2", true));
        assert_eq!(
            steps,
            [
                Step::Preparing,
                Step::ClosingOldVersion,
                Step::CopyingFiles,
                Step::Registering,
                Step::StartingService,
                Step::StartingTray
            ]
        );
        // And once more, over itself.
        install(&mut pc, "2", &mut |_| {}).unwrap();
        assert_eq!(pc.state, installed("2", true));
        assert_eq!((pc.staged, pc.aside), (None, None));
    }

    #[test]
    fn updates_keep_the_choice_of_the_user() {
        let mut pc = FakePc::with_old_version(false);
        install(&mut pc, "2", &mut |_| {}).unwrap();
        assert_eq!(pc.state, installed("2", false));
    }

    #[test]
    fn every_failure_is_undone() {
        for make in [
            FakePc::empty,
            || FakePc::with_old_version(true),
            || FakePc::with_old_version(false),
        ] {
            for fail_late in [false, true] {
                let mut failures = 0;
                for fail_at in 0.. {
                    let mut pc = make();
                    let before = pc.state.clone();
                    (pc.fail_at, pc.fail_late) = (Some(fail_at), fail_late);
                    match install(&mut pc, "2", &mut |_| {}) {
                        Err(SetupError::Failed { undone, .. }) => {
                            assert!(undone);
                            assert_eq!(
                                pc.state, before,
                                "failure in call {fail_at}, late: {fail_late}"
                            );
                            assert_eq!((pc.staged, pc.aside), (None, None));
                            failures += 1;
                        }
                        Err(e) => panic!("{e}"),
                        // Only the tray is left to fail, which is not worth undoing everything.
                        Ok(()) => break,
                    }
                }
                // prepare, stop, swap, all parts, start
                assert_eq!(failures, 3 + PARTS.len() + 1);
            }
        }
    }

    #[test]
    fn what_cannot_be_undone_is_kept() {
        let mut pc = FakePc::with_old_version(true);
        (pc.fail_at, pc.broken) = (Some(6), Some("swap_back"));
        match install(&mut pc, "2", &mut |_| {}) {
            Err(SetupError::Failed { undone, .. }) => assert!(!undone),
            other => panic!("{other:?}"),
        }
        assert_eq!(pc.aside, Some("old"), "the old version is still there");
    }

    #[test]
    fn uninstalling_goes_on_after_errors() {
        for fail_at in 0.. {
            let mut pc = FakePc::with_old_version(true);
            pc.fail_at = Some(fail_at);
            if pc.fail_at == Some(0) {
                pc.fail_late = true;
            }
            let result = uninstall(&mut pc, true, &mut |_| {});
            assert_eq!(pc.calls, 1 + PARTS.len() + 2);
            if result.is_ok() {
                assert_eq!(pc.state, State::default());
                break;
            }
        }
        let mut pc = FakePc::with_old_version(true);
        uninstall(&mut pc, false, &mut |_| {}).unwrap();
        assert_eq!(
            pc.state,
            State {
                settings: true,
                ..State::default()
            }
        );
        // Once more, with nothing there.
        uninstall(&mut pc, false, &mut |_| {}).unwrap();
    }
}
