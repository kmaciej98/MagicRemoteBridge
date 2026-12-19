// SPDX-License-Identifier: Apache-2.0

//! What the web page sees. The counterpart is `ui/src/backend.ts`.
//!
//! Keys, passphrases and the like never get here.

use std::{collections::BTreeMap, net::Ipv4Addr};

use mrb_host::{
    config::{
        default_action, Action, Config, InstallState, MotionBuffer, RemoteButton, TvConfig,
        DEFAULT_POINTER_SIZE, KNOWN_BUTTONS, MAX_MOTION_BUFFER_MS, MAX_POINTER_SIZE,
        MIN_POINTER_SIZE,
    },
    net::{self, Adapter},
    VERSION,
};
use serde::{Deserialize, Serialize};

type Bindings = BTreeMap<RemoteButton, Action>;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Setup,
    Settings,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Start {
    pub mode: Mode,
    pub language: &'static str,
    pub version: &'static str,
    /// The version that is installed on this PC.
    pub installed: Option<String>,
    /// There already are administrator rights: install without asking again.
    pub install_now: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    settings: Settings,
    default_bindings: Bindings,
    start_with_windows: bool,
    tvs: Vec<Tv>,
    adapters: Vec<AdapterView>,
    /// Ports that the TV cannot connect to, from the list in mrb-link, so that the page has the same.
    blocked_ports: &'static [u16],
    pointer_sizes: PointerSizes,
}

#[derive(Serialize)]
struct PointerSizes {
    min: u8,
    max: u8,
    default: u8,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub port: u16,
    adapter: Option<String>,
    pointer_size: u8,
    /// Milliseconds, `None` for automatic.
    motion_buffer_ms: Option<u8>,
    keep_cursor: bool,
    auto_shutdown_minutes: Option<u32>,
    bindings: Bindings,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tv {
    id: String,
    name: String,
    address: Ipv4Addr,
    options: TvOptions,
    installed: bool,
    outdated: Vec<Outdated>,
    /// Fingerprint of the key with which the TV identified itself when it was paired.
    host_key: Option<String>,
}

/// Settings that are fixed inside the app on the TV.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TvOptions {
    hdmi_input: u8,
    long_press_ms: u32,
    direct_hdmi: bool,
    extend_dev_mode: bool,
}

/// What is different from when the app was installed on the TV, most important first.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Outdated {
    Address,
    Port,
    Version,
    HdmiInput,
    LongPressMs,
    DirectHdmi,
    ExtendDevMode,
}

#[derive(Serialize)]
pub struct AdapterView {
    id: String,
    name: String,
    /// All addresses, separated by commas.
    address: String,
}

impl State {
    pub fn new(config: &Config, start_with_windows: bool) -> Self {
        Self {
            settings: Settings::of(config),
            default_bindings: KNOWN_BUTTONS.map(|b| (b, default_action(b))).into(),
            start_with_windows,
            tvs: config.tvs.iter().map(|tv| Tv::of(tv, config)).collect(),
            adapters: adapters(net::adapters()),
            blocked_ports: mrb_link::BROWSER_BLOCKED_PORTS,
            pointer_sizes: PointerSizes {
                min: MIN_POINTER_SIZE,
                max: MAX_POINTER_SIZE,
                default: DEFAULT_POINTER_SIZE,
            },
        }
    }
}

impl Settings {
    fn of(config: &Config) -> Self {
        Self {
            port: config.port,
            adapter: config.adapter.clone(),
            pointer_size: config.pointer_size,
            motion_buffer_ms: match config.motion_buffer {
                MotionBuffer::Auto => None,
                MotionBuffer::Fixed(ms) => Some(ms),
            },
            keep_cursor: config.keep_cursor,
            auto_shutdown_minutes: config.auto_shutdown_minutes,
            bindings: KNOWN_BUTTONS.map(|b| (b, config.bindings.get(b))).into(),
        }
    }

    pub fn apply_to(self, config: &mut Config) {
        config.port = self.port;
        config.adapter = self.adapter;
        config.pointer_size = self.pointer_size.clamp(MIN_POINTER_SIZE, MAX_POINTER_SIZE);
        config.motion_buffer = match self.motion_buffer_ms {
            None => MotionBuffer::Auto,
            Some(ms) => MotionBuffer::Fixed(ms.min(MAX_MOTION_BUFFER_MS)),
        };
        config.keep_cursor = self.keep_cursor;
        config.auto_shutdown_minutes = self.auto_shutdown_minutes;
        for (button, action) in self.bindings {
            config.bindings.set(button, action);
        }
    }
}

impl Tv {
    fn of(tv: &TvConfig, config: &Config) -> Self {
        let addresses: Vec<_> = net::addresses_for(tv.address, config.adapter.as_deref())
            .into_iter()
            .map(|a| a.address)
            .collect();
        Self {
            id: tv.id.clone(),
            name: tv.name.clone(),
            address: tv.address,
            options: TvOptions {
                hdmi_input: tv.hdmi_input,
                long_press_ms: tv.long_press_ms,
                direct_hdmi: tv.direct_hdmi,
                extend_dev_mode: tv.extend_dev_mode,
            },
            installed: tv.installed.is_some(),
            outdated: outdated(tv, config.port, &addresses),
            host_key: tv.ssh_host_key.clone(),
        }
    }
}

impl TvOptions {
    pub fn apply_to(self, tv: &mut TvConfig) {
        tv.hdmi_input = self.hdmi_input;
        tv.long_press_ms = self.long_press_ms;
        tv.direct_hdmi = self.direct_hdmi;
        tv.extend_dev_mode = self.extend_dev_mode;
    }
}

fn outdated(tv: &TvConfig, port: u16, addresses: &[Ipv4Addr]) -> Vec<Outdated> {
    let state = tv.install_state(VERSION, port, addresses);
    let Some(app) = tv
        .installed
        .as_ref()
        .filter(|_| state != InstallState::Current)
    else {
        return Vec::new();
    };
    [
        (state == InstallState::AddressChanged, Outdated::Address),
        (app.port != port, Outdated::Port),
        (app.version != VERSION, Outdated::Version),
        (app.hdmi_input != tv.hdmi_input, Outdated::HdmiInput),
        (app.long_press_ms != tv.long_press_ms, Outdated::LongPressMs),
        (app.direct_hdmi != tv.direct_hdmi, Outdated::DirectHdmi),
        (
            app.extend_dev_mode != tv.extend_dev_mode,
            Outdated::ExtendDevMode,
        ),
    ]
    .into_iter()
    .filter_map(|(changed, what)| changed.then_some(what))
    .collect()
}

/// One entry for each adapter, also if it has several addresses.
fn adapters(all: Vec<Adapter>) -> Vec<AdapterView> {
    let mut views: Vec<AdapterView> = Vec::new();
    for adapter in all {
        let address = adapter.address.to_string();
        match views.iter_mut().find(|view| view.id == adapter.id) {
            Some(view) => view.address = format!("{}, {address}", view.address),
            None => views.push(AdapterView {
                id: adapter.id,
                name: adapter.name,
                address,
            }),
        }
    }
    views
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 10);

    #[test]
    fn settings_survive_the_way_through_the_page() {
        let mut config = Config::default();
        config.pointer_size = 120;
        config.motion_buffer = MotionBuffer::Fixed(20);
        config.port = 5000;
        config.bindings.set(RemoteButton::Key(404), Action::Nothing);
        let mut copy = Config::default();
        Settings::of(&config).apply_to(&mut copy);
        assert_eq!(copy, config);
    }

    #[test]
    fn changes_after_the_installation_are_found() {
        let mut tv = TvConfig::new(Ipv4Addr::new(192, 168, 1, 20));
        assert!(outdated(&tv, 1, &[HERE]).is_empty(), "never installed");
        tv.installed = Some(tv.installed_now(VERSION, 1, vec![HERE]));
        assert!(outdated(&tv, 1, &[HERE]).is_empty());
        assert!(outdated(&tv, 1, &[]).is_empty(), "no network now");
        tv.hdmi_input = 4;
        let elsewhere = Ipv4Addr::new(192, 168, 1, 11);
        assert_eq!(
            outdated(&tv, 2, &[elsewhere]),
            [Outdated::Address, Outdated::Port, Outdated::HdmiInput]
        );
    }

    #[test]
    fn adapter_with_two_addresses_is_listed_once() {
        let adapter = |id: &str, last| Adapter {
            id: id.into(),
            name: id.into(),
            address: Ipv4Addr::new(10, 0, 0, last),
            prefix: 24,
            mac: None,
            has_gateway: true,
            metric: 1,
        };
        let views = adapters(vec![adapter("a", 1), adapter("b", 2), adapter("a", 3)]);
        assert_eq!(
            views.iter().map(|v| v.address.as_str()).collect::<Vec<_>>(),
            ["10.0.0.1, 10.0.0.3", "10.0.0.2"]
        );
    }
}
