// SPDX-License-Identifier: Apache-2.0

//! The icon next to the clock.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

use mrb_host::{
    log, quit, service,
    status::{self, ServiceState},
};
use tauri::{
    image::Image,
    include_image,
    menu::{MenuBuilder, MenuEvent},
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
    AppHandle, RunEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};

use crate::{
    dialogs,
    shell::{self, Instance},
    texts::texts,
    window,
};

const SETTINGS: &str = "settings";
const CLOSE: &str = "close";
const CHECK_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq)]
enum State {
    Connected,
    NotConnected,
    NotRunning,
}

impl State {
    fn now() -> Self {
        let status = status::read();
        match status.service {
            ServiceState::Running if !status.connected.is_empty() => Self::Connected,
            ServiceState::Running | ServiceState::Starting => Self::NotConnected,
            _ => Self::NotRunning,
        }
    }

    fn tooltip(self) -> &'static str {
        let t = texts();
        match self {
            Self::Connected => t.tray_connected,
            Self::NotConnected => t.tray_not_connected,
            Self::NotRunning => t.tray_not_running,
        }
    }

    /// The smallest picture that is not smaller than what Windows shows.
    fn icon(self) -> Image<'static> {
        // SAFETY: Has no requirements.
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
        match (self == Self::Connected, size) {
            (true, ..=16) => include_image!("icons/tray-on-16.png"),
            (true, ..=20) => include_image!("icons/tray-on-20.png"),
            (true, ..=24) => include_image!("icons/tray-on-24.png"),
            (true, ..=32) => include_image!("icons/tray-on-32.png"),
            (true, _) => include_image!("icons/tray-on-48.png"),
            (false, ..=16) => include_image!("icons/tray-off-16.png"),
            (false, ..=20) => include_image!("icons/tray-off-20.png"),
            (false, ..=24) => include_image!("icons/tray-off-24.png"),
            (false, ..=32) => include_image!("icons/tray-off-32.png"),
            (false, _) => include_image!("icons/tray-off-48.png"),
        }
    }
}

/// Shows the icon until the user closes it. Does nothing if there already is one in this session.
pub fn run() -> tauri::Result<()> {
    let Some(_instance) = Instance::claim("tray") else {
        return Ok(());
    };
    // Windows sometimes leaves out services with automatic start after a fast startup. Usually it runs, and if it cannot
    // be started, the icon shows that.
    thread::spawn(service::start);
    let app = tauri::Builder::default()
        .setup(|app| {
            let t = texts();
            let menu = MenuBuilder::new(app)
                .text(SETTINGS, t.tray_settings)
                .text(CLOSE, t.tray_close)
                .build()?;
            let state = State::now();
            let tray = TrayIconBuilder::new()
                .icon(state.icon())
                .tooltip(state.tooltip())
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(on_menu)
                .on_tray_icon_event(on_click)
                .build(app)?;
            thread::spawn(move || watch(&tray, state));
            let handle = app.handle().clone();
            // Without this the setup closes the tray the hard way, which works too.
            if let Err(error) = quit::on_request(move || handle.exit(0)) {
                log::warn(&format!("The tray cannot be closed by the setup: {error}"));
            }
            Ok(())
        })
        .build(tauri::generate_context!())?;
    app.run(|_, event| {
        // There are no windows, and that is no reason to end.
        if let RunEvent::ExitRequested {
            code: None, api, ..
        } = event
        {
            api.prevent_exit();
        }
    });
    Ok(())
}

fn watch(tray: &TrayIcon, mut shown: State) {
    loop {
        thread::sleep(CHECK_INTERVAL);
        let state = State::now();
        if state != shown {
            // Fails only while the program ends.
            let _ = tray.set_icon(Some(state.icon()));
            let _ = tray.set_tooltip(Some(state.tooltip()));
            shown = state;
        }
    }
}

fn on_menu(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        SETTINGS => open_settings(),
        CLOSE => app.exit(0),
        _ => {}
    }
}

fn on_click(_: &TrayIcon, event: TrayIconEvent) {
    if let TrayIconEvent::Click {
        button: MouseButton::Left,
        button_state: MouseButtonState::Up,
        ..
    } = event
    {
        open_settings();
    }
}

fn open_settings() {
    static ASKING: AtomicBool = AtomicBool::new(false);
    // An open settings window comes to the front by itself when asked.
    if shell::ask_to_show(window::SETTINGS_SHOW) || ASKING.swap(true, Ordering::Relaxed) {
        return;
    }
    // Windows asks for permission, which blocks for as long as the user thinks about it.
    thread::spawn(|| {
        if let Err(error) = shell::relaunch_elevated(&["--settings"]) {
            dialogs::fail(texts().error_title, &error.to_string());
        }
        ASKING.store(false, Ordering::Relaxed);
    });
}
