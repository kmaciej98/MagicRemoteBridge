// SPDX-License-Identifier: Apache-2.0

//! The Windows service manager.

use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

use windows::{
    core::{HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::{
            ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DOES_NOT_EXIST,
            ERROR_SERVICE_MARKED_FOR_DELETE, ERROR_SERVICE_NOT_ACTIVE,
        },
        Security::DACL_SECURITY_INFORMATION,
        System::Services::{
            ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
            CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceConfigW,
            QueryServiceStatusEx, SetServiceObjectSecurity, StartServiceW, ENUM_SERVICE_TYPE,
            QUERY_SERVICE_CONFIGW, SC_ACTION, SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_CONNECT,
            SC_MANAGER_CREATE_SERVICE, SC_STATUS_PROCESS_INFO, SERVICE_ALL_ACCESS,
            SERVICE_AUTO_START, SERVICE_CONFIG_DESCRIPTION, SERVICE_CONFIG_FAILURE_ACTIONS,
            SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, SERVICE_CONTINUE_PENDING, SERVICE_CONTROL_STOP,
            SERVICE_DEMAND_START, SERVICE_DESCRIPTIONW, SERVICE_ERROR, SERVICE_ERROR_NORMAL,
            SERVICE_FAILURE_ACTIONSW, SERVICE_FAILURE_ACTIONS_FLAG, SERVICE_NO_CHANGE,
            SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
            SERVICE_START_PENDING, SERVICE_START_TYPE, SERVICE_STATUS, SERVICE_STATUS_PROCESS,
            SERVICE_STOP_PENDING, SERVICE_USER_DEFINED_CONTROL, SERVICE_WIN32_OWN_PROCESS,
        },
    },
};

use super::{
    security::{as_void, SecurityDescriptor},
    wide,
};
use crate::{error::Context, status::ServiceState, Error, Result, NAME};

const DESCRIPTION: &str = "Lets the remote of a connected TV control this PC.";

/// Like the rights Windows gives a new service, with two differences for ordinary users: they may start it, so that the tray
/// can bring it back if it does not run, and they may not send it our control codes.
const SERVICE_RIGHTS: &str =
    "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWRPLORC;;;IU)(A;;CCLCSWLORC;;;SU)";

/// After a crash the service starts again after these times. The last one is for every further crash.
const RESTART_DELAYS_MS: [u32; 3] = [1_000, 5_000, 30_000];
/// Seconds without a crash after which the counting starts again.
const FAILURE_RESET_PERIOD: u32 = 3600;

struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: The handle is valid and not used any more.
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

/// The service of this program.
pub struct Service(Handle);

#[derive(Clone, Copy, Debug)]
pub struct ServiceStatus {
    pub state: ServiceState,
    /// Zero if it does not run.
    pub process: u32,
}

impl Service {
    /// Returns `None` if the service is not installed.
    fn open(rights: u32) -> Result<Option<Self>> {
        let manager = manager(SC_MANAGER_CONNECT)?;
        // SAFETY: The handle and the name are valid for the call.
        match unsafe { OpenServiceW(manager.0, &wide(NAME), rights) } {
            Ok(handle) => Ok(Some(Self(Handle(handle)))),
            Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => Ok(None),
            Err(e) => Err(e).context("opening the service"),
        }
    }

    /// For looking only. Every user may do that.
    pub fn for_query() -> Result<Option<Self>> {
        Self::open(SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG)
    }

    /// For starting it, which every user who is logged on may do.
    pub fn for_start() -> Result<Option<Self>> {
        Self::open(SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG | SERVICE_START)
    }

    /// For sending control codes. Only administrators may do that.
    pub fn for_control() -> Result<Option<Self>> {
        Self::open(SERVICE_QUERY_STATUS | SERVICE_USER_DEFINED_CONTROL)
    }

    /// For administrators.
    pub fn for_everything() -> Result<Option<Self>> {
        Self::open(SERVICE_ALL_ACCESS)
    }

    /// Creates the service, or brings an existing one to the same state.
    /// A service that was just removed stays until the last program that looks at it, such as the Services console, has closed
    /// it. Until then it can be neither created nor changed.
    pub fn register(exe: &Path, automatic: bool) -> Result<Self> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match Self::register_once(exe, automatic) {
                Err(e) if e.windows_code() == Some(ERROR_SERVICE_MARKED_FOR_DELETE.0) => {
                    if Instant::now() >= deadline {
                        return Err(Error::ServiceBeingRemoved);
                    }
                    thread::sleep(Duration::from_millis(250));
                }
                result => return result,
            }
        }
    }

    fn register_once(exe: &Path, automatic: bool) -> Result<Self> {
        // Quoted, because otherwise Windows would try C:\Program.exe first.
        let command = wide(format!("\"{}\" --service", exe.display()));
        let start = start_type(automatic);
        let service = match Self::for_everything()? {
            Some(service) => {
                service.change(start, &command)?;
                service
            }
            None => Self(create(&command, start)?),
        };
        service.set_details()?;
        Ok(service)
    }

    fn change(&self, start: SERVICE_START_TYPE, command: &HSTRING) -> Result<()> {
        let none = PCWSTR::null();
        // SAFETY: The handle and all strings are valid for the call.
        unsafe {
            ChangeServiceConfigW(
                self.0 .0,
                SERVICE_WIN32_OWN_PROCESS,
                start,
                SERVICE_ERROR_NORMAL,
                command,
                none,
                None,
                none,
                &wide("LocalSystem"),
                none,
                &wide(NAME),
            )
        }
        .context("changing the service")
    }

    /// Without restarts Windows does not start it again when it is terminated, for example while it is replaced.
    /// [`Self::register`] brings them back.
    pub fn disable_restarts(&self) -> Result<()> {
        // A pointer that is not null with no actions removes all of them. A null pointer would change nothing.
        let mut none = [SC_ACTION::default()];
        let failure = SERVICE_FAILURE_ACTIONSW {
            lpsaActions: none.as_mut_ptr(),
            ..Default::default()
        };
        // SAFETY: This level takes a SERVICE_FAILURE_ACTIONSW, whose array lives until after the call.
        unsafe {
            ChangeServiceConfig2W(
                self.0 .0,
                SERVICE_CONFIG_FAILURE_ACTIONS,
                Some(as_void(&failure)),
            )
        }
        .context("stopping the restarts of the service")
    }

    fn set_details(&self) -> Result<()> {
        let mut text: Vec<u16> = DESCRIPTION.encode_utf16().chain([0]).collect();
        let description = SERVICE_DESCRIPTIONW {
            lpDescription: PWSTR(text.as_mut_ptr()),
        };
        // SAFETY: This level takes a SERVICE_DESCRIPTIONW, whose string lives until after the call.
        unsafe {
            ChangeServiceConfig2W(
                self.0 .0,
                SERVICE_CONFIG_DESCRIPTION,
                Some(as_void(&description)),
            )
        }
        .context("describing the service")?;

        let mut actions = RESTART_DELAYS_MS.map(|delay| SC_ACTION {
            Type: SC_ACTION_RESTART,
            Delay: delay,
        });
        let failure = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: FAILURE_RESET_PERIOD,
            cActions: actions.len() as u32,
            lpsaActions: actions.as_mut_ptr(),
            ..Default::default()
        };
        // SAFETY: This level takes a SERVICE_FAILURE_ACTIONSW, whose array lives until after the call.
        unsafe {
            ChangeServiceConfig2W(
                self.0 .0,
                SERVICE_CONFIG_FAILURE_ACTIONS,
                Some(as_void(&failure)),
            )
        }
        .context("setting up the restart of the service")?;

        // Also when the service stops by itself with an error, not only when the process dies.
        let flag = SERVICE_FAILURE_ACTIONS_FLAG {
            fFailureActionsOnNonCrashFailures: true.into(),
        };
        // SAFETY: This level takes a SERVICE_FAILURE_ACTIONS_FLAG.
        unsafe {
            ChangeServiceConfig2W(
                self.0 .0,
                SERVICE_CONFIG_FAILURE_ACTIONS_FLAG,
                Some(as_void(&flag)),
            )
        }
        .context("setting up the restart of the service")?;

        let rights = SecurityDescriptor::parse(SERVICE_RIGHTS)?;
        // SAFETY: The handle has all rights and the descriptor is valid.
        unsafe { SetServiceObjectSecurity(self.0 .0, DACL_SECURITY_INFORMATION, rights.as_raw()) }
            .context("setting the access rights of the service")
    }

    pub fn status(&self) -> Result<ServiceStatus> {
        let mut buffer = [0; size_of::<SERVICE_STATUS_PROCESS>()];
        // SAFETY: The handle is valid, the buffer has the size of the structure for this level.
        unsafe {
            QueryServiceStatusEx(self.0 .0, SC_STATUS_PROCESS_INFO, Some(&mut buffer), &mut 0)
        }
        .context("asking for the state of the service")?;
        // SAFETY: Windows filled the buffer with this structure. It may not be aligned.
        let status = unsafe {
            buffer
                .as_ptr()
                .cast::<SERVICE_STATUS_PROCESS>()
                .read_unaligned()
        };
        let state = match status.dwCurrentState {
            SERVICE_RUNNING => ServiceState::Running,
            SERVICE_START_PENDING | SERVICE_CONTINUE_PENDING => ServiceState::Starting,
            SERVICE_STOP_PENDING => ServiceState::Stopping,
            _ => ServiceState::Stopped,
        };
        Ok(ServiceStatus {
            state,
            process: status.dwProcessId,
        })
    }

    /// Whether Windows starts it.
    pub fn is_automatic(&self) -> Result<bool> {
        // The documented maximum. u64 gives the alignment that the structure needs.
        let mut buffer = [0_u64; 1024];
        let config = buffer.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
        // SAFETY: The handle is valid, the buffer has the given size and the right alignment.
        unsafe {
            QueryServiceConfigW(self.0 .0, Some(config), size_of_val(&buffer) as u32, &mut 0)
        }
        .context("reading the configuration of the service")?;
        // SAFETY: The call succeeded, so the structure is filled.
        Ok(unsafe { (*config).dwStartType } == SERVICE_AUTO_START)
    }

    pub fn set_automatic(&self, automatic: bool) -> Result<()> {
        let none = PCWSTR::null();
        // SAFETY: The handle is valid. Nothing else is passed, which means "no change".
        unsafe {
            ChangeServiceConfigW(
                self.0 .0,
                ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
                start_type(automatic),
                SERVICE_ERROR(SERVICE_NO_CHANGE),
                none,
                none,
                None,
                none,
                none,
                none,
                none,
            )
        }
        .context("changing how the service starts")
    }

    /// Does nothing if it already runs.
    pub fn start(&self) -> Result<()> {
        // SAFETY: The handle is valid.
        match unsafe { StartServiceW(self.0 .0, None) } {
            Err(e) if e.code() != ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => {
                Err(e).context("starting the service")
            }
            _ => Ok(()),
        }
    }

    /// Asks it to stop. Does nothing if it does not run.
    pub fn stop(&self) -> Result<()> {
        // It cannot be stopped while it is starting.
        let deadline = Instant::now() + Duration::from_secs(15);
        while self.status()?.state == ServiceState::Starting && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(100));
        }
        match self.status()?.state {
            ServiceState::Running | ServiceState::Starting => self.control(SERVICE_CONTROL_STOP),
            _ => Ok(()),
        }
    }

    /// Sends a control code. Does nothing if the service does not run.
    pub fn control(&self, code: u32) -> Result<()> {
        // SAFETY: The handle is valid, the structure is for a result that is not needed.
        match unsafe { ControlService(self.0 .0, code, &mut SERVICE_STATUS::default()) } {
            Err(e) if e.code() != ERROR_SERVICE_NOT_ACTIVE.to_hresult() => {
                Err(e).context("controlling the service")
            }
            _ => Ok(()),
        }
    }

    /// Returns whether it got into that state in time.
    pub fn wait_for(&self, state: ServiceState, timeout: Duration) -> Result<bool> {
        let deadline = Instant::now() + timeout;
        loop {
            if self.status()?.state == state {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// The service disappears when it has stopped and everybody has closed it.
    pub fn delete(self) -> Result<()> {
        // SAFETY: The handle is valid.
        match unsafe { DeleteService(self.0 .0) } {
            Err(e) if e.code() != ERROR_SERVICE_MARKED_FOR_DELETE.to_hresult() => {
                Err(e).context("removing the service")
            }
            _ => Ok(()),
        }
    }
}

fn create(command: &HSTRING, start: SERVICE_START_TYPE) -> Result<Handle> {
    let manager = manager(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
    let none = PCWSTR::null();
    // SAFETY: The handle and all strings are valid for the call.
    unsafe {
        CreateServiceW(
            manager.0,
            &wide(NAME),
            &wide(NAME),
            SERVICE_ALL_ACCESS,
            SERVICE_WIN32_OWN_PROCESS,
            start,
            SERVICE_ERROR_NORMAL,
            command,
            none,
            None,
            none,
            &wide("LocalSystem"),
            none,
        )
    }
    .map(Handle)
    .context("creating the service")
}

fn start_type(automatic: bool) -> SERVICE_START_TYPE {
    if automatic {
        SERVICE_AUTO_START
    } else {
        SERVICE_DEMAND_START
    }
}

fn manager(rights: u32) -> Result<Handle> {
    // SAFETY: Null means this PC and its only database.
    unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), rights) }
        .map(Handle)
        .context("connecting to the service manager")
}

/// For functions that make no sense without the service.
pub fn required(service: Option<Service>) -> Result<Service> {
    service.ok_or_else(|| Error::Other("the service is not installed".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rights_are_valid() {
        SecurityDescriptor::parse(SERVICE_RIGHTS).unwrap();
    }

    #[test]
    fn looking_for_the_service_needs_no_rights() {
        // Installed or not: it has to work for every user.
        if let Some(service) = Service::for_query().unwrap() {
            service.status().unwrap();
            service.is_automatic().unwrap();
        }
    }
}
