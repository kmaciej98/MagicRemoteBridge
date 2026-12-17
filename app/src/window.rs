// SPDX-License-Identifier: Apache-2.0

//! The window with the web page, for the settings and for setup.

use std::{fs, path::PathBuf, thread, time::Duration};

use mrb_host::{quit, setup, NAME};
use tauri::{
    webview::{Color, ScrollBarStyle},
    App, Theme, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

use crate::{commands, dialogs, shell, texts::texts, view::Start};

const LABEL: &str = "main";
/// Where Windows 10 gets WebView2 from. Windows 11 always has it.
const WEBVIEW2_DOWNLOAD: &str = "https://developer.microsoft.com/microsoft-edge/webview2/consumer/";
/// The window appears together with its content. If the page never says that it is ready, it appears anyway.
const SHOW_LATEST: Duration = Duration::from_secs(4);

pub struct Window {
    /// Name of the window class, for [`shell::show_window`].
    pub class: &'static str,
    pub size: (f64, f64),
    pub smallest: (f64, f64),
    pub resizable: bool,
}

pub const SETTINGS: Window = Window {
    class: "MagicRemoteBridgeSettings",
    size: (640.0, 800.0),
    smallest: (360.0, 360.0),
    resizable: true,
};

pub const SETUP: Window = Window {
    class: "MagicRemoteBridgeSetup",
    size: (480.0, 520.0),
    smallest: (480.0, 520.0),
    resizable: false,
};

/// Shows the window until it is closed.
pub fn run(window: &'static Window, start: Start) -> i32 {
    if tauri::webview_version().is_err() {
        let t = texts();
        if dialogs::ask(t.webview_title, t.webview_text, t.webview_download, None).is_some() {
            // The user sees whether the browser opens.
            let _ = shell::open(WEBVIEW2_DOWNLOAD);
        }
        return 1;
    }
    let profile = match Profile::create() {
        Ok(profile) => profile,
        Err(error) => {
            dialogs::fail(texts().error_title, &error.to_string());
            return 1;
        }
    };
    let folder = profile.0.clone();
    let app = commands::register(tauri::Builder::default())
        .manage(commands::Context::new(start))
        .setup(move |app| Ok(build(app, window, folder)?))
        .build(tauri::generate_context!());
    match app {
        Ok(app) => app.run_return(|_, _| {}),
        Err(error) => {
            dialogs::fail(texts().error_title, &error.to_string());
            1
        }
    }
}

fn build(app: &mut App, window: &Window, profile: PathBuf) -> tauri::Result<()> {
    let created = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::default())
        .title(NAME)
        .window_classname(window.class)
        .inner_size(window.size.0, window.size.1)
        .min_inner_size(window.smallest.0, window.smallest.1)
        .resizable(window.resizable)
        .maximizable(window.resizable)
        .prevent_overflow()
        .center()
        .visible(false)
        .data_directory(profile)
        .scroll_bar_style(ScrollBarStyle::FluentOverlay)
        // Nothing but the page that is inside the program, and no browser around it.
        .on_navigation(|url| url.host_str() == Some("tauri.localhost"))
        .browser_accelerator_keys(cfg!(debug_assertions))
        .general_autofill_enabled(false)
        .zoom_hotkeys_enabled(true)
        .disable_drag_drop_handler()
        .build()?;
    // Otherwise there is a white flash before a dark page.
    let background = match created.theme()? {
        Theme::Dark => Color(0x20, 0x20, 0x20, 0xFF),
        _ => Color(0xF3, 0xF3, 0xF3, 0xFF),
    };
    created.set_background_color(Some(background))?;
    let handle = app.handle().clone();
    // Without this the setup closes the window the hard way, which works too.
    let _ = quit::on_request(move || handle.exit(0));
    thread::spawn(move || {
        thread::sleep(SHOW_LATEST);
        show(&created);
    });
    Ok(())
}

/// Shows the window if it is not visible yet.
pub fn show(window: &WebviewWindow) {
    if !window.is_visible().unwrap_or(false) {
        // The window may have been closed meanwhile.
        let _ = window.show().and_then(|()| window.set_focus());
    }
}

/// The folder in which WebView2 keeps its files, new for every window and deleted afterwards: the page has nothing to
/// remember, and nothing stays in the user's profile.
///
/// With administrator rights it is in the Windows folder, where other programs of the user cannot change it.
struct Profile(PathBuf);

impl Profile {
    fn create() -> std::io::Result<Self> {
        let base = if setup::is_elevated() {
            shell::windows_folder().join("Temp")
        } else {
            std::env::temp_dir()
        };
        // Creating fails if the folder exists, so it is certain to be ours.
        let folder = base.join(format!("{NAME}-{:016x}", shell::random()));
        fs::create_dir(&folder)?;
        Ok(Self(folder))
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        // The processes of WebView2 end a moment after the window.
        for _ in 0..30 {
            if fs::remove_dir_all(&self.0).is_ok() {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}
