// SPDX-License-Identifier: Apache-2.0

//! What the web page can ask for. The counterpart is `ui/src/tauri.ts`.

use std::{
    fs,
    io::Write,
    net::Ipv4Addr,
    sync::{Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
};

use mrb_host::{
    config::{Config, TvConfig},
    net, paths, service,
    setup::{self, Step},
    status::{self, Status},
    VERSION,
};
use mrb_tv::{
    build_package, fetch_private_key, InstallStep, TvAccess, TvAppSettings, TvConnection,
    WakeTarget, APP_ID,
};
use serde::{Deserialize, Serialize};
use tauri::{ipc::Channel, AppHandle, Builder, Manager, State as Managed, WebviewWindow, Wry};

use crate::{
    failure::{Code, Failure},
    shell,
    view::{Settings, Start, State, TvOptions},
    window,
};

type Answer<T> = Result<T, Failure>;

/// How long the settings window usually takes to open.
const SETTINGS_APPEAR: Duration = Duration::from_millis(1500);

pub struct Context {
    start: Start,
    /// Held while the settings are read, changed and written. The page can ask for several things at once.
    settings: Mutex<()>,
}

impl Context {
    pub fn new(start: Start) -> Self {
        Self {
            start,
            settings: Mutex::new(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        // The settings are on the disk, so a panic cannot have left them half changed here.
        self.settings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the settings, saves them and tells the service.
    fn change(&self, change: impl FnOnce(&mut Config) -> Answer<()>) -> Answer<State> {
        let _lock = self.lock();
        let mut config = Config::load()?;
        let before = config.clone();
        change(&mut config)?;
        if config != before {
            save(&config)?;
        }
        Ok(view(&config))
    }
}

fn save(config: &Config) -> Answer<()> {
    config.save()?;
    Ok(service::reload()?)
}

fn view(config: &Config) -> State {
    State::new(config, setup::start_with_windows())
}

fn find<'a>(config: &'a mut Config, id: &str) -> Answer<&'a mut TvConfig> {
    config
        .tvs
        .iter_mut()
        .find(|tv| tv.id == id)
        .ok_or_else(|| Failure::other("the TV was removed meanwhile"))
}

pub fn register(builder: Builder<Wry>) -> Builder<Wry> {
    builder.invoke_handler(tauri::generate_handler![
        start,
        ready,
        state,
        status,
        save_settings,
        reset_settings,
        set_start_with_windows,
        pair_tv,
        save_tv,
        install_on_tv,
        remove_tv,
        start_service,
        open_logs,
        open_licences,
        open_link,
        uninstall,
        install,
    ])
}

// All commands are `async`, so that they run in their own thread and the window stays alive.

#[tauri::command(async)]
fn start(context: Managed<Context>) -> Start {
    context.start.clone()
}

#[tauri::command(async)]
fn ready(window: WebviewWindow) {
    window::show(&window);
}

#[tauri::command(async)]
fn state(context: Managed<Context>) -> Answer<State> {
    let _lock = context.lock();
    Ok(view(&Config::load()?))
}

#[tauri::command(async)]
fn status() -> Status {
    status::read()
}

#[tauri::command(async)]
fn save_settings(context: Managed<Context>, settings: Settings) -> Answer<State> {
    context.change(|config| {
        settings.apply_to(config);
        Ok(())
    })
}

#[tauri::command(async)]
fn reset_settings(context: Managed<Context>) -> Answer<State> {
    let _lock = context.lock();
    let config = Config::default();
    save(&config)?;
    Ok(view(&config))
}

#[tauri::command(async)]
fn set_start_with_windows(context: Managed<Context>, on: bool) -> Answer<State> {
    setup::set_start_with_windows(on)?;
    state(context)
}

/// Adds a TV, or updates the access to the one with `id`.
#[tauri::command(async)]
fn pair_tv(
    context: Managed<Context>,
    id: Option<String>,
    address: Ipv4Addr,
    passphrase: String,
) -> Answer<State> {
    let private_key = fetch_private_key(address.into())?;
    let known = TvConfig::new(address);
    let access = TvAccess {
        address: address.into(),
        port: known.ssh_port,
        user: known.ssh_user.clone(),
        private_key,
        passphrase,
        // The user has just read the passphrase from this TV, so this is the moment to learn its identity.
        host_key: None,
    };
    let connection = TvConnection::open(&access)?;
    let name = connection.info()?.name();
    let host_key = connection.host_key().to_owned();

    context.change(|config| {
        // The same TV entered a second time is still one TV.
        let position = config.tvs.iter().position(|tv| match &id {
            Some(id) => tv.id == *id,
            None => tv.address == address,
        });
        let index = position.unwrap_or_else(|| {
            config.tvs.push(known);
            config.tvs.len() - 1
        });
        let tv = &mut config.tvs[index];
        tv.address = address;
        tv.name = name;
        tv.ssh_host_key = Some(host_key);
        tv.ssh_private_key = access.private_key.clone().into();
        tv.ssh_passphrase = access.passphrase.clone().into();
        Ok(())
    })
}

#[tauri::command(async)]
fn save_tv(context: Managed<Context>, id: String, options: TvOptions) -> Answer<State> {
    context.change(|config| {
        options.apply_to(find(config, &id)?);
        Ok(())
    })
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
enum TvStep {
    Connecting,
    Uploading,
    Installing,
    Finishing,
}

#[derive(Clone, Serialize)]
struct TvProgress {
    step: TvStep,
    /// 0 to 1, if it is known.
    fraction: Option<f32>,
}

#[tauri::command(async)]
fn install_on_tv(
    context: Managed<Context>,
    id: String,
    progress: Channel<TvProgress>,
) -> Answer<State> {
    let report = |step, fraction| {
        // The page is gone if this fails, and the installation goes on without it.
        let _ = progress.send(TvProgress { step, fraction });
    };
    report(TvStep::Connecting, None);

    let (tv, port, adapters) = {
        let _lock = context.lock();
        let mut config = Config::load()?;
        let tv = find(&mut config, &id)?.clone();
        let adapters = net::addresses_for(tv.address, config.adapter.as_deref());
        (tv, config.port, adapters)
    };
    if adapters.is_empty() {
        return Err(Code::NoPcAddress.into());
    }
    let addresses: Vec<_> = adapters.iter().map(|a| a.address).collect();
    let package = build_package(
        &TvAppSettings {
            addresses: addresses.clone(),
            port,
            pairing_key: tv.pairing_key.clone(),
            hdmi_input: tv.hdmi_input,
            wake: adapters
                .iter()
                .filter_map(|a| {
                    Some(WakeTarget {
                        mac: a.mac?,
                        broadcast: a.broadcast(),
                    })
                })
                .collect(),
            long_press_ms: tv.long_press_ms,
            direct_hdmi: tv.direct_hdmi,
            extend_dev_mode: tv.extend_dev_mode,
        },
        VERSION,
    )?;

    let connection = connect(&tv)?;
    connection.install(&package, &mut |step| match step {
        InstallStep::Uploading { sent, total } => {
            report(TvStep::Uploading, Some(sent as f32 / total.max(1) as f32))
        }
        InstallStep::Installing => report(TvStep::Installing, None),
    })?;
    report(TvStep::Finishing, None);
    // The app is installed now. Without an entry in the list of inputs it is still among the apps, and the user can open
    // it without our help.
    let _ = connection.add_input(mrb_host::NAME, &computer_name());
    let _ = connection.launch(APP_ID);

    context.change(|config| {
        // As it was when the package was built: if something was changed meanwhile, it shows up as outdated.
        find(config, &id)?.installed = Some(tv.installed_now(VERSION, port, addresses));
        Ok(())
    })
}

fn connect(tv: &TvConfig) -> Answer<TvConnection> {
    Ok(TvConnection::open(&TvAccess {
        address: tv.address.into(),
        port: tv.ssh_port,
        user: tv.ssh_user.clone(),
        private_key: tv.ssh_private_key.expose().to_owned(),
        passphrase: tv.ssh_passphrase.expose().to_owned(),
        host_key: tv.ssh_host_key.clone(),
    })?)
}

#[tauri::command(async)]
fn remove_tv(context: Managed<Context>, id: String, remove_app: bool) -> Answer<State> {
    if remove_app {
        let tv = {
            let _lock = context.lock();
            find(&mut Config::load()?, &id)?.clone()
        };
        let connection = connect(&tv)?;
        // There is no entry if the TV did not accept it.
        let _ = connection.remove_input();
        // The user may have removed the app on the TV.
        if connection.apps()?.iter().any(|app| app.id == APP_ID) {
            connection.remove(APP_ID)?;
        }
    }
    context.change(|config| {
        config.tvs.retain(|tv| tv.id != id);
        Ok(())
    })
}

#[tauri::command(async)]
fn start_service() -> Answer<()> {
    Ok(service::start()?)
}

/// The logs are for administrators only, and a text editor should not run as one. So the user gets a copy.
#[tauri::command(async)]
fn open_logs() -> Answer<()> {
    let mut logs: Vec<_> = match fs::read_dir(paths::log_folder()?) {
        Ok(folder) => folder
            .filter_map(|entry| Some(entry.ok()?.path()))
            .collect(),
        // Nothing was logged yet.
        Err(_) => Vec::new(),
    };
    logs.sort();
    let mut text = Vec::new();
    for log in logs {
        let name = log.file_name().unwrap_or_default().to_string_lossy();
        text.extend_from_slice(format!("===== {name} =====\r\n").as_bytes());
        text.append(&mut fs::read(&log).map_err(Failure::other)?);
    }
    show_text(&text)
}

/// The licences ask to be passed on together with the program.
#[tauri::command(async)]
fn open_licences() -> Answer<()> {
    const TEXTS: [&str; 3] = [
        include_str!("../../NOTICE"),
        include_str!("../../LICENSE"),
        include_str!("../../THIRD-PARTY-LICENSES.txt"),
    ];
    show_text(TEXTS.join("\n\n").as_bytes())
}

/// Opens a text in the user's editor.
fn show_text(text: &[u8]) -> Answer<()> {
    let name = format!("MagicRemoteBridge-{:016x}.txt", shell::random());
    let file = std::env::temp_dir().join(name);
    // A new file with a name that nobody can guess: another program cannot redirect it to somewhere else.
    fs::File::create_new(&file)
        .and_then(|mut target| target.write_all(text))
        .map_err(Failure::other)?;
    shell::open(&file.to_string_lossy()).map_err(Failure::other)
}

/// Pages that the interface links to. Their addresses are here, so that the page cannot open anything else.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Link {
    DeveloperAccount,
}

#[tauri::command(async)]
fn open_link(link: Link) -> Answer<()> {
    let address = match link {
        Link::DeveloperAccount => "https://webostv.developer.lge.com/login",
    };
    shell::open(address).map_err(Failure::other)
}

/// Another process does it, because this one has to end for it.
#[tauri::command(async)]
fn uninstall(app: AppHandle) -> Answer<()> {
    let program = std::env::current_exe().map_err(Failure::other)?;
    shell::start(&program, &["--uninstall"]).map_err(Failure::other)?;
    app.exit(0);
    Ok(())
}

/// Installs, or starts this program again with the rights for it. Returns false if the user refused them.
#[tauri::command(async)]
fn install(window: WebviewWindow, progress: Channel<Step>) -> Answer<bool> {
    let app = window.app_handle();
    if !setup::is_elevated() {
        let allowed = setup::relaunch_elevated(&["--install"])?;
        if allowed {
            // The new process shows its own window. Closing this one takes a moment, so it is hidden first.
            let _ = window.hide();
            app.exit(0);
        }
        return Ok(allowed);
    }
    setup::install(&mut |step| {
        // The page is gone if this fails, and the installation goes on without it.
        let _ = progress.send(step);
    })?;
    if let Some(installed) = setup::installed() {
        shell::start(&installed.path, &["--settings"]).map_err(Failure::other)?;
        let app = app.clone();
        thread::spawn(move || {
            // Until the settings are visible, this window says that they are coming.
            thread::sleep(SETTINGS_APPEAR);
            app.exit(0);
        });
    }
    Ok(true)
}

/// What the TV shows next to the app in its list of inputs.
fn computer_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}
