// SPDX-License-Identifier: Apache-2.0

//! The few texts that are shown without the web page: tray icon and message boxes. The others are in `ui/src/texts.ts`.

use std::sync::LazyLock;

use windows::Win32::Globalization::GetUserDefaultUILanguage;

/// Primary language identifier of Polish in Windows.
const LANG_POLISH: u16 = 0x15;

pub struct Texts {
    /// Language code of the web page.
    pub language: &'static str,

    pub tray_settings: &'static str,
    pub tray_close: &'static str,
    pub tray_connected: &'static str,
    pub tray_not_connected: &'static str,
    pub tray_not_running: &'static str,

    pub webview_title: &'static str,
    pub webview_text: &'static str,
    pub webview_download: &'static str,

    pub install_running: &'static str,
    pub install_failed: &'static str,

    pub uninstall_title: &'static str,
    pub uninstall_text: &'static str,
    pub uninstall_remove_settings: &'static str,
    pub uninstall_confirm: &'static str,
    pub uninstall_running: &'static str,
    pub uninstall_done: &'static str,
    pub uninstall_failed: &'static str,

    pub not_elevated_title: &'static str,
    pub not_elevated_text: &'static str,

    pub cancel: &'static str,
    pub error_title: &'static str,
}

const ENGLISH: Texts = Texts {
    language: "en",

    tray_settings: "Settings",
    tray_close: "Close",
    tray_connected: "MagicRemoteBridge: TV connected",
    tray_not_connected: "MagicRemoteBridge: no TV connected",
    tray_not_running: "MagicRemoteBridge: not running",

    webview_title: "Microsoft Edge WebView2 is missing",
    webview_text: "MagicRemoteBridge needs this free part of Windows to show its window. Install it and start \
                   MagicRemoteBridge again.",
    webview_download: "Open the download page",

    install_running: "Installing MagicRemoteBridge",
    install_failed: "MagicRemoteBridge could not be installed",

    uninstall_title: "Uninstall MagicRemoteBridge?",
    uninstall_text: "The app on the TV stays. You can remove it on the TV like any other app.",
    uninstall_remove_settings: "Also remove my settings and the connection with the TV",
    uninstall_confirm: "Uninstall",
    uninstall_running: "Uninstalling",
    uninstall_done: "MagicRemoteBridge was uninstalled",
    uninstall_failed: "MagicRemoteBridge could not be uninstalled",

    not_elevated_title: "Administrator rights are needed",
    not_elevated_text: "Windows started MagicRemoteBridge without them. Sign in with an administrator account, or ask \
                        an administrator to do this.",

    cancel: "Cancel",
    error_title: "Something went wrong",
};

const POLISH: Texts = Texts {
    language: "pl",

    tray_settings: "Ustawienia",
    tray_close: "Zamknij",
    tray_connected: "MagicRemoteBridge: telewizor połączony",
    tray_not_connected: "MagicRemoteBridge: brak połączenia z telewizorem",
    tray_not_running: "MagicRemoteBridge: nie działa",

    webview_title: "Brakuje Microsoft Edge WebView2",
    webview_text: "MagicRemoteBridge potrzebuje tego bezpłatnego składnika Windows, żeby pokazać okno. Zainstaluj go \
                   i uruchom MagicRemoteBridge ponownie.",
    webview_download: "Otwórz stronę pobierania",

    install_running: "Instalowanie MagicRemoteBridge",
    install_failed: "Nie udało się zainstalować MagicRemoteBridge",

    uninstall_title: "Odinstalować MagicRemoteBridge?",
    uninstall_text: "Aplikacja na telewizorze zostanie. Możesz ją usunąć na telewizorze jak każdą inną.",
    uninstall_remove_settings: "Usuń też moje ustawienia i połączenie z telewizorem",
    uninstall_confirm: "Odinstaluj",
    uninstall_running: "Odinstalowywanie",
    uninstall_done: "Odinstalowano MagicRemoteBridge",
    uninstall_failed: "Nie udało się odinstalować MagicRemoteBridge",

    not_elevated_title: "Potrzebne są uprawnienia administratora",
    not_elevated_text: "System Windows uruchomił MagicRemoteBridge bez nich. Zaloguj się na konto administratora albo \
                        poproś o to administratora.",

    cancel: "Anuluj",
    error_title: "Coś poszło nie tak",
};

/// Texts in the display language of the user, English if it is neither English nor Polish.
pub fn texts() -> &'static Texts {
    static TEXTS: LazyLock<Texts> = LazyLock::new(|| {
        // SAFETY: Has no requirements.
        let language = unsafe { GetUserDefaultUILanguage() };
        // The lower ten bits are the language, the rest is the country.
        if language & 0x3FF == LANG_POLISH {
            POLISH
        } else {
            ENGLISH
        }
    });
    &TEXTS
}
