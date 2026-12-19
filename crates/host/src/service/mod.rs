// SPDX-License-Identifier: Apache-2.0

//! The Windows service. It listens for TVs and starts the agent on the desktop of the user.

mod agents;
pub(crate) mod director;
mod idle;
mod mapping;
pub(crate) mod power;
mod pressed;
pub(crate) mod server;

use std::{
    ffi::c_void,
    io,
    sync::{
        mpsc::{self, SyncSender},
        Arc, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

use windows::{
    core::PWSTR,
    Win32::{
        Foundation::{ERROR_CALL_NOT_IMPLEMENTED, ERROR_SERVICE_CANNOT_ACCEPT_CTRL, NO_ERROR},
        System::{
            Power::{
                RegisterPowerSettingNotification, UnregisterPowerSettingNotification, HPOWERNOTIFY,
                POWERBROADCAST_SETTING,
            },
            RemoteDesktop::WTSSESSION_NOTIFICATION,
            Services::{
                RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW,
                SERVICE_ACCEPT_POWEREVENT, SERVICE_ACCEPT_SESSIONCHANGE, SERVICE_ACCEPT_SHUTDOWN,
                SERVICE_ACCEPT_STOP, SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_POWEREVENT,
                SERVICE_CONTROL_SESSIONCHANGE, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP,
                SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
                SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE, SERVICE_STOPPED,
                SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
            },
            SystemServices::GUID_CONSOLE_DISPLAY_STATE,
        },
        UI::WindowsAndMessaging::{
            DEVICE_NOTIFY_SERVICE_HANDLE, PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND,
            PBT_POWERSETTINGCHANGE, WTS_SESSION_LOGON, WTS_SESSION_UNLOCK,
        },
    },
};

use self::{
    director::{AgentHandle, AgentId, Director, Event, Host, ShutDownReason},
    power::{Power, Request},
    server::{Server, Shared},
};
use crate::{
    config::Config,
    error::Context,
    log, paths,
    status::{Published, ServiceState},
    win::{self, process, scm, scm::Service, security},
    Error, Result, NAME, VERSION,
};

/// Our own control codes. Windows leaves 128 to 255 to the services.
const CONTROL_RELOAD: u32 = 128;
const CONTROL_START_TRAY: u32 = 129;

/// Connections wait when this many events wait for the director.
const MAX_EVENTS: usize = 1024;
/// What Windows should expect at most. Stopping includes giving the user their cursor back.
const START_HINT: Duration = Duration::from_secs(15);
const STOP_HINT: Duration = Duration::from_secs(20);
/// Any number but zero, so that Windows starts the service again.
const EXIT_FAILURE: u32 = 1;

/// Runs the service. Only Windows can start it like this.
pub fn run() -> Result<()> {
    let mut name: Vec<u16> = NAME.encode_utf16().chain([0]).collect();
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name.as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: The table ends with an empty entry and lives until the service has ended, when the call returns.
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }.context("starting as a service")
}

/// Starts the service if it does not run. Every logged-on user may do that. Does not wait until it runs.
pub fn start() -> Result<()> {
    scm::required(Service::for_start()?)?.start()
}

/// Tells the service to read the settings again. Needs administrator rights. Does nothing if the service does not run,
/// because it reads them when it starts, and returns [`Error::ServiceStopping`] if it is stopping, for the same reason.
pub fn reload() -> Result<()> {
    send(CONTROL_RELOAD)
}

/// Lets the service start the tray for the user who is logged on, with their ordinary rights, which an administrator
/// process cannot easily give up.
pub(crate) fn start_tray() -> Result<()> {
    send(CONTROL_START_TRAY)
}

fn send(code: u32) -> Result<()> {
    let service = scm::required(Service::for_control()?)?;
    let deadline = Instant::now() + START_HINT;
    while service.status()?.state == ServiceState::Starting && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(100));
    }
    if service.status()?.state == ServiceState::Stopping {
        return Err(Error::ServiceStopping);
    }
    match service.control(code) {
        Err(e) if e.windows_code() == Some(ERROR_SERVICE_CANNOT_ACCEPT_CTRL.0) => {
            Err(Error::ServiceStopping)
        }
        result => result,
    }
}

/// What Windows knows about this service.
struct ServiceHandle(SERVICE_STATUS_HANDLE);

// SAFETY: The handle is only a number for SetServiceStatus, which can be called from every thread.
unsafe impl Send for ServiceHandle {}
// SAFETY: As above.
unsafe impl Sync for ServiceHandle {}

static HANDLE: OnceLock<ServiceHandle> = OnceLock::new();
static EVENTS: OnceLock<SyncSender<Event>> = OnceLock::new();

fn report(state: SERVICE_STATUS_CURRENT_STATE, exit_code: u32, hint: Duration) {
    let Some(handle) = HANDLE.get() else { return };
    let accepted = if state == SERVICE_RUNNING {
        SERVICE_ACCEPT_STOP
            | SERVICE_ACCEPT_SHUTDOWN
            | SERVICE_ACCEPT_SESSIONCHANGE
            | SERVICE_ACCEPT_POWEREVENT
    } else {
        0
    };
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: accepted,
        dwWin32ExitCode: exit_code,
        dwWaitHint: hint.as_millis() as u32,
        ..Default::default()
    };
    // SAFETY: The handle is valid until the process ends, the structure for the call.
    if let Err(e) = unsafe { SetServiceStatus(handle.0, &status) } {
        log::error!("Windows does not take the state of the service: {e}");
    }
}

/// Called by Windows in a new thread.
unsafe extern "system" fn service_main(_: u32, _: *mut PWSTR) {
    let (sender, events) = mpsc::sync_channel(MAX_EVENTS);
    // Windows calls this once per process.
    let _ = EVENTS.set(sender.clone());
    // SAFETY: The name is valid for the call and the handler is a function, so it is always there.
    let handle =
        unsafe { RegisterServiceCtrlHandlerExW(&win::wide(NAME), Some(control_handler), None) };
    let Ok(handle) = handle else { return };
    let _ = HANDLE.set(ServiceHandle(handle));
    // Windows reports the state of the screens at once and then each time it changes. Without it the TVs assume they are on.
    let _display = DisplayNotification::register(handle);
    report(SERVICE_START_PENDING, 0, START_HINT);

    log::log_panics();
    let result = prepare().and_then(|()| {
        log::info!("Version {VERSION} started");
        let director = Director::new(ThisPc::new(sender)?);
        report(SERVICE_RUNNING, 0, Duration::ZERO);
        restore_pointer();
        director.run(&events);
        Ok(())
    });
    let exit_code = match result {
        Ok(()) => {
            log::info!("Stopped");
            0
        }
        Err(e) => {
            log::error!("The service cannot start: {e}");
            EXIT_FAILURE
        }
    };
    report(SERVICE_STOPPED, exit_code, Duration::ZERO);
}

fn prepare() -> Result<()> {
    security::prepare_data_folder()?;
    log::to_file("service")
}

/// If the last service and its agent were killed together, nobody has given the user their pointer back yet. If not, this
/// changes nothing.
fn restore_pointer() {
    if let Some(session) = process::active_session() {
        let work = move || agents::restore(session);
        // It is only a precaution, so an error does not matter.
        let _ = thread::Builder::new().name("restore".into()).spawn(work);
    }
}

/// Called by Windows. Must return quickly, so it only passes on what happened.
unsafe extern "system" fn control_handler(
    control: u32,
    kind: u32,
    data: *mut c_void,
    _: *mut c_void,
) -> u32 {
    let events = match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            report(SERVICE_STOP_PENDING, 0, STOP_HINT);
            vec![Event::Stop {
                windows_ends: control == SERVICE_CONTROL_SHUTDOWN,
            }]
        }
        SERVICE_CONTROL_SESSIONCHANGE => {
            // SAFETY: For this control Windows passes a valid WTSSESSION_NOTIFICATION.
            let session =
                unsafe { data.cast::<WTSSESSION_NOTIFICATION>().as_ref() }.map(|n| n.dwSessionId);
            let mut events = vec![Event::SessionChanged];
            if matches!(kind, WTS_SESSION_LOGON | WTS_SESSION_UNLOCK)
                && session == process::active_session()
            {
                events.push(Event::LoggedOn);
            }
            events
        }
        SERVICE_CONTROL_POWEREVENT => match kind {
            PBT_APMSUSPEND => vec![Event::Suspend],
            PBT_POWERSETTINGCHANGE => {
                // SAFETY: For this event Windows passes a POWERBROADCAST_SETTING, followed by as many bytes as it says.
                let on = unsafe {
                    console_display_on(data.cast::<POWERBROADCAST_SETTING>().cast_const())
                };
                on.map(|on| Event::ConsoleDisplay { on })
                    .into_iter()
                    .collect()
            }
            // Also after a fast startup, for which Windows does not start services but wakes them up.
            PBT_APMRESUMEAUTOMATIC => vec![Event::SessionChanged],
            _ => vec![],
        },
        CONTROL_RELOAD => vec![Event::Reload],
        CONTROL_START_TRAY => vec![Event::StartTray],
        SERVICE_CONTROL_INTERROGATE => vec![],
        _ => return ERROR_CALL_NOT_IMPLEMENTED.0,
    };
    if let Some(sender) = EVENTS.get() {
        for event in events {
            // Windows waits for this function, so only stopping may wait for room. Nobody listens any more when the service is
            // stopping.
            let _ = match event {
                Event::Stop { .. } => sender.send(event).map_err(drop),
                event => sender.try_send(event).map_err(drop),
            };
        }
    }
    NO_ERROR.0
}

/// Reads the state of the screens from a power setting event. `None` if the event is about something else.
///
/// # Safety
/// `setting` is null or points to a valid POWERBROADCAST_SETTING with `DataLength` bytes of data.
unsafe fn console_display_on(setting: *const POWERBROADCAST_SETTING) -> Option<bool> {
    // SAFETY: Null or valid, as the caller promises.
    let setting = unsafe { setting.as_ref() }?;
    if setting.PowerSetting != GUID_CONSOLE_DISPLAY_STATE || setting.DataLength < 4 {
        return None;
    }
    // SAFETY: There are at least four bytes, which need not be aligned.
    let state = unsafe { setting.Data.as_ptr().cast::<u32>().read_unaligned() };
    // 0 is off, 1 on, 2 dimmed.
    Some(state == 1)
}

/// Asks Windows for the state of the screens, until the service ends.
struct DisplayNotification(HPOWERNOTIFY);

impl DisplayNotification {
    fn register(service: SERVICE_STATUS_HANDLE) -> Option<Self> {
        let recipient = windows::Win32::Foundation::HANDLE(service.0);
        // SAFETY: The handle of the service is valid for the life of the process, and the GUID is a constant.
        let result = unsafe {
            RegisterPowerSettingNotification(
                recipient,
                &GUID_CONSOLE_DISPLAY_STATE,
                DEVICE_NOTIFY_SERVICE_HANDLE,
            )
        };
        result
            .map(Self)
            .inspect_err(|e| log::warning!("The state of the screens is not known: {e}"))
            .ok()
    }
}

impl Drop for DisplayNotification {
    fn drop(&mut self) {
        // SAFETY: Registered above and not used any more.
        let _ = unsafe { UnregisterPowerSettingNotification(self.0) };
    }
}

/// Windows, as the director sees it.
struct ThisPc {
    events: SyncSender<Event>,
    network: Option<Network>,
    power: Power,
}

impl ThisPc {
    fn new(events: SyncSender<Event>) -> Result<Self> {
        Ok(Self {
            power: Power::new(events.clone())?,
            events,
            network: None,
        })
    }
}

impl Host for ThisPc {
    fn load_config(&mut self) -> Result<Config> {
        Config::load()
    }

    fn configure(&mut self, config: &Arc<Config>) {
        if let Err(e) = Network::configure(&mut self.network, config, &self.events, |_| {}) {
            log::error!("The network side does not start: {e}");
        }
    }

    fn active_session(&self) -> Option<u32> {
        process::active_session()
    }

    fn stops_for_sleep(&self) -> bool {
        let service = Service::for_query().ok().flatten();
        service.is_some_and(|s| s.is_automatic().is_ok_and(|automatic| !automatic))
    }

    fn start_agent(&mut self, id: AgentId, session: u32) -> Result<Box<dyn AgentHandle>> {
        agents::start(id, session, self.events.clone())
    }

    fn shut_down(&mut self, reason: ShutDownReason) {
        self.power.request(Request::ShutDown(reason));
    }

    fn cancel_shut_down(&mut self) {
        self.power.request(Request::Cancel);
    }

    fn start_tray(&mut self) {
        if let Err(e) = start_tray_here() {
            log::warning!("The tray does not start: {e}");
        }
    }

    fn publish(&mut self, status: &Published) {
        if let Err(e) = status.write() {
            log::warning!("The status cannot be written: {e}");
        }
    }
}

fn start_tray_here() -> Result<()> {
    let session =
        process::active_session().ok_or_else(|| Error::Other("there is no session".into()))?;
    let exe = paths::installed_exe()?;
    process::start_as_user(session, &exe, &win::command_line(&exe, &["--tray"]))?
        .map(drop)
        .ok_or_else(|| Error::Other("nobody is logged on".into()))
}

/// The listening side with the configuration it uses.
pub(crate) struct Network {
    shared: Arc<Shared>,
    port: u16,
    _server: Server,
}

impl Network {
    /// Starts listening, or changes what is different. The port is opened again only if it is another one.
    pub fn configure(
        network: &mut Option<Self>,
        config: &Arc<Config>,
        events: &SyncSender<Event>,
        listening: impl Fn(std::net::SocketAddr) + Send + 'static,
    ) -> io::Result<()> {
        if let Some(network) = network.as_ref().filter(|n| n.port == config.port) {
            network.shared.set_config(config.clone());
            return Ok(());
        }
        *network = None;
        let shared = Shared::new(config.clone(), events.clone());
        let server = Server::start(shared.clone(), config.port, listening)?;
        *network = Some(Self {
            shared,
            port: config.port,
            _server: server,
        });
        Ok(())
    }
}
