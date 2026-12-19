// SPDX-License-Identifier: Apache-2.0

//! The settings. They contain the keys that control this PC and the TV, so only administrators can read them.

use std::{
    collections::BTreeMap,
    fmt, fs,
    io::{ErrorKind, Write},
    net::Ipv4Addr,
    path::Path,
    str::FromStr,
};

use mrb_link::{KeyId, PairingKey};
use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{error::Context, paths, win, Error, Result};

pub const DEFAULT_PORT: u16 = 41230;
/// The longest fixed time that movement may wait, see [`MotionBuffer`].
pub const MAX_MOTION_BUFFER_MS: u8 = 100;
/// Longer commands do not fit into a command line of cmd.exe.
pub const MAX_COMMAND_LENGTH: usize = 8000;
/// More keys at once make no sense and would only be a mistake.
pub const MAX_KEYS: usize = 8;

/// Whether the TV can connect to this port: browsers refuse some ports, and those below 1024 are for system services.
pub fn is_usable_port(port: u16) -> bool {
    port >= 1024 && mrb_link::tv_can_use_port(port)
}

/// Grows when a change needs more than a default for a new field.
///
/// 2: new defaults for the coloured buttons.
const FORMAT_VERSION: u32 = 2;

/// Size of the cursor of this program in percent. 100 % is 64 pixels on a Full HD screen and 128 on a 4K one.
pub const MIN_POINTER_SIZE: u8 = 50;
pub const MAX_POINTER_SIZE: u8 = 200;
pub const DEFAULT_POINTER_SIZE: u8 = 75;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    version: u32,
    pub port: u16,
    /// [`crate::net::Adapter::id`] of the only adapter to use, or `None` for all of them.
    pub adapter: Option<String>,
    /// How long the movement of the remote waits, so that it can be played as evenly as it was measured.
    pub motion_buffer: MotionBuffer,
    /// Keep the app's cursor until the TV disconnects, also while the ordinary mouse is used.
    pub keep_cursor: bool,
    /// [`MIN_POINTER_SIZE`] to [`MAX_POINTER_SIZE`] percent.
    pub pointer_size: u8,
    /// Shut the PC down after this time without any input while a TV is connected.
    pub auto_shutdown_minutes: Option<u32>,
    pub bindings: Bindings,
    pub tvs: Vec<TvConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: FORMAT_VERSION,
            port: DEFAULT_PORT,
            adapter: None,
            motion_buffer: MotionBuffer::Auto,
            keep_cursor: false,
            pointer_size: DEFAULT_POINTER_SIZE,
            auto_shutdown_minutes: None,
            bindings: Bindings::default(),
            tvs: Vec::new(),
        }
    }
}

/// How long the movement of the remote waits before it is played. In the settings file `"auto"` or a number of
/// milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MotionBuffer {
    /// As long as the network needs: a little more than most messages are delayed, at most 100 ms.
    #[default]
    Auto,
    /// 0 to [`MAX_MOTION_BUFFER_MS`] milliseconds. 0 moves the cursor as soon as a message arrives.
    Fixed(u8),
}

impl Serialize for MotionBuffer {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Auto => serializer.serialize_str("auto"),
            Self::Fixed(ms) => serializer.serialize_u8(*ms),
        }
    }
}

impl<'de> Deserialize<'de> for MotionBuffer {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Form {
            Milliseconds(u8),
            Text(String),
        }
        match Form::deserialize(deserializer)? {
            Form::Milliseconds(ms) => Ok(Self::Fixed(ms)),
            Form::Text(text) if text == "auto" => Ok(Self::Auto),
            Form::Text(text) => Err(de::Error::custom(format!("not a motion buffer: {text:?}"))),
        }
    }
}

/// One TV that may control this PC.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TvConfig {
    /// Made by this program, never changes.
    pub id: String,
    pub pairing_key: PairingKey,
    pub address: Ipv4Addr,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_ssh_port")]
    pub ssh_port: u16,
    #[serde(default = "default_ssh_user")]
    pub ssh_user: String,
    /// What the TV identified itself with when it was added.
    #[serde(default)]
    pub ssh_host_key: Option<String>,
    #[serde(default)]
    pub ssh_private_key: Secret,
    #[serde(default)]
    pub ssh_passphrase: Secret,
    /// 1 to 4.
    #[serde(default = "default_hdmi_input")]
    pub hdmi_input: u8,
    #[serde(default = "default_long_press_ms")]
    pub long_press_ms: u32,
    #[serde(default = "yes")]
    pub direct_hdmi: bool,
    #[serde(default = "yes")]
    pub extend_dev_mode: bool,
    /// The TV app as it was last installed, or `None` if it never was.
    #[serde(default)]
    pub installed: Option<InstalledApp>,
}

fn default_ssh_port() -> u16 {
    9922
}

fn default_ssh_user() -> String {
    "prisoner".into()
}

fn default_hdmi_input() -> u8 {
    1
}

fn default_long_press_ms() -> u32 {
    800
}

fn yes() -> bool {
    true
}

/// Everything that is fixed inside the TV app when it is installed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledApp {
    pub version: String,
    /// Seconds since 1970.
    pub time: u64,
    pub addresses: Vec<Ipv4Addr>,
    pub port: u16,
    pub hdmi_input: u8,
    pub long_press_ms: u32,
    pub direct_hdmi: bool,
    pub extend_dev_mode: bool,
}

/// Whether the app on the TV matches the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallState {
    Never,
    Current,
    /// The app on the TV does not know any address this PC has now.
    AddressChanged,
    /// Settings that are fixed inside the app were changed.
    SettingsChanged,
    OtherVersion,
}

impl TvConfig {
    /// A TV with a new id and a new pairing key.
    pub fn new(address: Ipv4Addr) -> Self {
        Self {
            id: win::random_hex(8),
            pairing_key: PairingKey::generate(),
            address,
            name: String::new(),
            ssh_port: default_ssh_port(),
            ssh_user: default_ssh_user(),
            ssh_host_key: None,
            ssh_private_key: Secret::default(),
            ssh_passphrase: Secret::default(),
            hdmi_input: default_hdmi_input(),
            long_press_ms: default_long_press_ms(),
            direct_hdmi: true,
            extend_dev_mode: true,
            installed: None,
        }
    }

    /// What [`Self::installed`] has to be after the app was installed with the current settings.
    pub fn installed_now(
        &self,
        version: &str,
        port: u16,
        addresses: Vec<Ipv4Addr>,
    ) -> InstalledApp {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        InstalledApp {
            version: version.into(),
            time: now.map_or(0, |t| t.as_secs()),
            addresses,
            port,
            hdmi_input: self.hdmi_input,
            long_press_ms: self.long_press_ms,
            direct_hdmi: self.direct_hdmi,
            extend_dev_mode: self.extend_dev_mode,
        }
    }

    /// Compares the app on the TV with the settings. `addresses` is what [`crate::net::addresses_for`] gives now.
    pub fn install_state(&self, version: &str, port: u16, addresses: &[Ipv4Addr]) -> InstallState {
        let Some(app) = &self.installed else {
            return InstallState::Never;
        };
        // Without any network now there is nothing to compare.
        if !addresses.is_empty() && !addresses.iter().any(|a| app.addresses.contains(a)) {
            return InstallState::AddressChanged;
        }
        let expected = InstalledApp {
            version: app.version.clone(),
            time: app.time,
            ..self.installed_now(version, port, app.addresses.clone())
        };
        if *app != expected {
            InstallState::SettingsChanged
        } else if app.version != version {
            InstallState::OtherVersion
        } else {
            InstallState::Current
        }
    }
}

/// Text that must not end up in a log. `Debug` does not show it.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<String> for Secret {
    fn from(text: String) -> Self {
        Self(text)
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// Something on the remote that can be bound to an [`Action`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RemoteButton {
    /// Pressing the wheel.
    Click,
    /// Holding the wheel pressed without moving the pointer.
    LongPress,
    /// A button with the key code the TV gives it.
    Key(u16),
}

/// `click`, `long_press` or `key_<code>`.
impl fmt::Display for RemoteButton {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Click => f.write_str("click"),
            Self::LongPress => f.write_str("long_press"),
            Self::Key(code) => write!(f, "key_{code}"),
        }
    }
}

impl FromStr for RemoteButton {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "click" => Ok(Self::Click),
            "long_press" => Ok(Self::LongPress),
            _ => s
                .strip_prefix("key_")
                .and_then(|code| code.parse().ok())
                .map(Self::Key)
                .ok_or_else(|| Error::BadConfig(format!("unknown button {s:?}"))),
        }
    }
}

impl Serialize for RemoteButton {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for RemoteButton {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    Nothing,
    Mouse {
        button: MouseButton,
    },
    /// Windows virtual-key codes, pressed in this order and released in the opposite one.
    Keys {
        keys: Vec<u16>,
    },
    /// Asks on the TV first.
    ShutDown,
    ToggleKeyboard,
    /// A command line for cmd.exe. Runs hidden, as the logged-on user.
    Command {
        command: String,
    },
}

/// What the buttons do. Only what differs from the defaults is stored, so that better defaults can reach everybody.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Bindings(BTreeMap<RemoteButton, Action>);

impl Bindings {
    pub fn get(&self, button: RemoteButton) -> Action {
        self.0
            .get(&button)
            .cloned()
            .unwrap_or_else(|| default_action(button))
    }

    pub fn set(&mut self, button: RemoteButton, action: Action) {
        if action == default_action(button) {
            self.0.remove(&button);
        } else {
            self.0.insert(button, action);
        }
    }

    pub fn reset(&mut self, button: RemoteButton) {
        self.0.remove(&button);
    }

    pub fn reset_all(&mut self) {
        self.0.clear();
    }

    pub fn is_default(&self, button: RemoteButton) -> bool {
        !self.0.contains_key(&button)
    }
}

/// The buttons that have a default action, in the order in which a list should show them.
pub const KNOWN_BUTTONS: [RemoteButton; 30] = {
    use RemoteButton::{Click, Key, LongPress};
    [
        Click,
        LongPress,
        Key(13),
        Key(38),
        Key(40),
        Key(37),
        Key(39),
        Key(461),
        Key(403),
        Key(404),
        Key(405),
        Key(406),
        Key(33),
        Key(34),
        Key(415),
        Key(19),
        Key(417),
        Key(412),
        Key(413),
        Key(48),
        Key(49),
        Key(50),
        Key(51),
        Key(52),
        Key(53),
        Key(54),
        Key(55),
        Key(56),
        Key(57),
        Key(8),
    ]
};

/// The defaults of the coloured buttons before version 2 of the settings.
fn first_default_action(button: RemoteButton) -> Option<Action> {
    Some(match button {
        RemoteButton::Key(403) => Action::ShutDown,
        RemoteButton::Key(404) => Action::Keys { keys: vec![0x5B] },
        RemoteButton::Key(405) => Action::Mouse {
            button: MouseButton::Right,
        },
        RemoteButton::Key(406) => Action::ToggleKeyboard,
        _ => return None,
    })
}

pub fn default_action(button: RemoteButton) -> Action {
    let key = |code| Action::Keys { keys: vec![code] };
    match button {
        RemoteButton::Click => Action::Mouse {
            button: MouseButton::Left,
        },
        // Red
        RemoteButton::Key(403) => Action::Mouse {
            button: MouseButton::Left,
        },
        // Green
        RemoteButton::LongPress | RemoteButton::Key(404) => Action::Mouse {
            button: MouseButton::Right,
        },
        // Blue
        RemoteButton::Key(406) => Action::ToggleKeyboard,
        RemoteButton::Key(code) => match code {
            // Backspace, Enter, Page Up and Down, arrows, digits: the TV uses the codes of Windows.
            8 | 13 | 33 | 34 | 37..=40 | 48..=57 => key(code),
            461 => key(0x1B),      // Back: Escape
            405 => key(0x5B),      // yellow: Windows key
            415 | 19 => key(0xB3), // play and pause: Play/Pause
            417 => key(0xB0),      // forward: next track
            412 => key(0xB1),      // rewind: previous track
            413 => key(0xB2),      // stop
            _ => Action::Nothing,
        },
    }
}

impl Config {
    /// Reads the settings of the installed program. Without a file they are the defaults.
    pub fn load() -> Result<Self> {
        let mut config = Self::load_from(&paths::config_file()?)?;
        if !is_usable_port(config.port) {
            config.port = DEFAULT_PORT;
        }
        Ok(config)
    }

    /// Writes the settings of the installed program. Call [`crate::service::reload`] afterwards. Refuses a port that the TV
    /// cannot use, see [`is_usable_port`].
    pub fn save(&self) -> Result<()> {
        if !is_usable_port(self.port) {
            return Err(Error::BadConfig(format!(
                "the TV cannot use port {}",
                self.port
            )));
        }
        win::security::prepare_data_folder()?;
        write_atomically(
            &paths::config_file()?,
            &self.to_json()?,
            Some(win::security::PRIVATE_FILE),
        )
    }

    /// Any settings file, for tests and development. Port 0 means any free port here.
    pub fn load_from(path: &Path) -> Result<Self> {
        match fs::read(path) {
            Ok(text) => Self::parse(&Zeroizing::new(text)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).context("reading the settings"),
        }
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        write_atomically(path, &self.to_json()?, None)
    }

    fn to_json(&self) -> Result<Zeroizing<Vec<u8>>> {
        serde_json::to_vec_pretty(self)
            .map(Zeroizing::new)
            .map_err(|e| Error::BadConfig(e.to_string()))
    }

    fn parse(text: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        struct Version {
            #[serde(default)]
            version: u32,
        }
        // The position is enough. The message could quote a secret.
        let bad = |e: serde_json::Error| {
            Error::BadConfig(format!("line {}, column {}", e.line(), e.column()))
        };
        let version = serde_json::from_slice::<Version>(text)
            .map_err(bad)?
            .version;
        if version > FORMAT_VERSION {
            return Err(Error::NewerConfig);
        }
        let mut config: Self = serde_json::from_slice(text).map_err(bad)?;
        if version < 2 {
            // What still is an old default becomes the new one. What the user chose stays.
            config
                .bindings
                .0
                .retain(|&button, action| first_default_action(button).as_ref() != Some(action));
        }
        config.repair();
        Ok(config)
    }

    /// Brings values from a file that was edited by hand into their limits.
    fn repair(&mut self) {
        self.version = FORMAT_VERSION;
        if let MotionBuffer::Fixed(ms) = &mut self.motion_buffer {
            *ms = (*ms).min(MAX_MOTION_BUFFER_MS);
        }
        self.pointer_size = self.pointer_size.clamp(MIN_POINTER_SIZE, MAX_POINTER_SIZE);
        // Zero minutes would shut the PC down at once.
        self.auto_shutdown_minutes = self.auto_shutdown_minutes.filter(|&m| m > 0);
        for tv in &mut self.tvs {
            tv.hdmi_input = tv.hdmi_input.clamp(1, 4);
            tv.long_press_ms = tv.long_press_ms.clamp(300, 5000);
        }
        self.bindings.0.retain(|_, action| match action {
            Action::Keys { keys } => {
                keys.len() <= MAX_KEYS && keys.iter().all(|&k| matches!(k, 1..=254))
            }
            Action::Command { command } => command.len() <= MAX_COMMAND_LENGTH,
            _ => true,
        });
    }

    pub(crate) fn tv_with_key(&self, id: &KeyId) -> Option<&TvConfig> {
        self.tvs.iter().find(|tv| tv.pairing_key.id() == *id)
    }
}

/// Replaces a file so that a reader, or a power failure, finds either the old or the new content. `rights` (SDDL) are for
/// the new file. Without them it gets what is usual in its folder.
pub(crate) fn write_atomically(path: &Path, content: &[u8], rights: Option<&str>) -> Result<()> {
    let temporary = path.with_extension(format!("{}.tmp", win::random_hex(4)));
    let write = || {
        let mut file = match rights {
            Some(rights) => win::security::create_file(&temporary, rights)?,
            None => fs::File::create_new(&temporary)
                .context(format_args!("creating {}", temporary.display()))?,
        };
        file.write_all(content)
            .and_then(|()| file.sync_all())
            .context(format_args!("writing {}", path.display()))?;
        drop(file);
        fs::rename(&temporary, path).context(format_args!("replacing {}", path.display()))
    };
    write().inspect_err(|_| {
        // Nothing more can be done if this fails too.
        let _ = fs::remove_file(&temporary);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::testing::TempFolder;

    fn tv() -> TvConfig {
        TvConfig {
            ssh_passphrase: "ABC123".to_owned().into(),
            ..TvConfig::new(Ipv4Addr::new(192, 168, 1, 5))
        }
    }

    #[test]
    fn saved_and_loaded_again() {
        let folder = TempFolder::new();
        let file = folder.path().join("config.json");
        let mut config = Config {
            motion_buffer: MotionBuffer::Fixed(30),
            auto_shutdown_minutes: Some(30),
            ..Config::default()
        };
        config.tvs.push(tv());
        config.bindings.set(
            RemoteButton::Key(404),
            Action::Command {
                command: "notepad".into(),
            },
        );
        config.save_to(&file).unwrap();
        config.port = 5000;
        config.save_to(&file).unwrap();
        assert_eq!(Config::load_from(&file).unwrap(), config);
        assert_eq!(
            fs::read_dir(folder.path()).unwrap().count(),
            1,
            "no temporary file is left"
        );
    }

    #[test]
    fn missing_file_and_fields_mean_defaults() {
        let folder = TempFolder::new();
        assert_eq!(
            Config::load_from(&folder.path().join("none.json")).unwrap(),
            Config::default()
        );
        assert_eq!(Config::parse(b"{}").unwrap(), Config::default());
        let key = PairingKey::generate().to_hex();
        let text = format!(
            r#"{{"unknown":1,"tvs":[{{"id":"a","address":"10.0.0.1","pairing_key":"{key}"}}]}}"#
        );
        let config = Config::parse(text.as_bytes()).unwrap();
        let tv = &config.tvs[0];
        assert_eq!(
            (
                tv.ssh_port,
                tv.ssh_user.as_str(),
                tv.hdmi_input,
                tv.long_press_ms
            ),
            (9922, "prisoner", 1, 800)
        );
        assert!(tv.direct_hdmi && tv.extend_dev_mode && tv.installed.is_none());
    }

    #[test]
    fn limits_are_enforced() {
        let text = br#"{"motion_buffer":250,"auto_shutdown_minutes":0,"bindings":{
            "key_404":{"type":"keys","keys":[0]},"key_405":{"type":"nothing"}}}"#;
        let config = Config::parse(text).unwrap();
        assert_eq!(
            (config.motion_buffer, config.auto_shutdown_minutes),
            (MotionBuffer::Fixed(MAX_MOTION_BUFFER_MS), None)
        );
        assert!(config.bindings.is_default(RemoteButton::Key(404)));
        assert_eq!(config.bindings.get(RemoteButton::Key(405)), Action::Nothing);
    }

    #[test]
    fn unusable_files_are_refused_without_quoting_them() {
        assert!(matches!(
            Config::parse(br#"{"version":99}"#),
            Err(Error::NewerConfig)
        ));
        let error =
            Config::parse(br#"{"tvs":[{"id":"a","address":"1.1.1.1","pairing_key":"topsecret"}]}"#)
                .unwrap_err();
        assert!(matches!(error, Error::BadConfig(_)) && !error.to_string().contains("topsecret"));
    }

    #[test]
    fn old_defaults_become_new_ones() {
        let text = br#"{"version":1,"bindings":{
            "key_403":{"type":"shut_down"},
            "key_404":{"type":"keys","keys":[91]},
            "key_405":{"type":"command","command":"calc"},
            "key_406":{"type":"toggle_keyboard"},
            "key_461":{"type":"shut_down"}}}"#;
        let config = Config::parse(text).unwrap();
        let get = |code| config.bindings.get(RemoteButton::Key(code));
        let mouse = |button| Action::Mouse { button };
        assert_eq!(get(403), mouse(MouseButton::Left));
        assert_eq!(get(404), mouse(MouseButton::Right));
        assert_eq!(
            get(405),
            Action::Command {
                command: "calc".into()
            },
            "chosen by the user"
        );
        assert_eq!(get(406), Action::ToggleKeyboard);
        assert_eq!(get(461), Action::ShutDown, "only the coloured buttons");
        // Version 2 keeps everything, also what looks like an old default.
        let text = br#"{"version":2,"bindings":{"key_403":{"type":"shut_down"}}}"#;
        let config = Config::parse(text).unwrap();
        assert_eq!(
            config.bindings.get(RemoteButton::Key(403)),
            Action::ShutDown
        );
        assert_eq!(
            default_action(RemoteButton::Key(405)),
            Action::Keys { keys: vec![0x5B] }
        );
    }

    #[test]
    fn motion_buffer() {
        // Older files have a smoothing instead, which is not used any more.
        let config = Config::parse(br#"{"version":2,"smoothing":6}"#).unwrap();
        assert_eq!(config.motion_buffer, MotionBuffer::Auto);
        let config = Config::parse(br#"{"motion_buffer":40}"#).unwrap();
        assert_eq!(config.motion_buffer, MotionBuffer::Fixed(40));
        assert!(Config::parse(br#"{"motion_buffer":"soon"}"#).is_err());
        let text = serde_json::to_string(&Config::default()).unwrap();
        assert!(text.contains(r#""motion_buffer":"auto""#));
    }

    #[test]
    fn pointer_size() {
        assert_eq!(
            Config::parse(b"{}").unwrap().pointer_size,
            DEFAULT_POINTER_SIZE
        );
        assert_eq!(
            Config::parse(br#"{"pointer_size":5}"#)
                .unwrap()
                .pointer_size,
            MIN_POINTER_SIZE
        );
        assert_eq!(
            Config::parse(br#"{"pointer_size":250}"#)
                .unwrap()
                .pointer_size,
            MAX_POINTER_SIZE
        );
    }

    #[test]
    fn ports_the_tv_can_use() {
        assert!(is_usable_port(DEFAULT_PORT) && is_usable_port(8080) && is_usable_port(65535));
        for port in [0, 80, 1023, 1720, 4190, 6000, 6667, 6679, 10080] {
            assert!(!is_usable_port(port), "{port}");
        }
    }

    #[test]
    fn secrets_are_not_printed() {
        assert!(!format!("{:?}", tv()).contains("ABC123"));
    }

    #[test]
    fn buttons_as_text() {
        for button in KNOWN_BUTTONS {
            assert_eq!(button.to_string().parse::<RemoteButton>().unwrap(), button);
        }
        for bad in ["", "key_", "key_70000", "key_-1", "wheel"] {
            assert!(bad.parse::<RemoteButton>().is_err());
        }
    }

    #[test]
    fn only_changes_are_stored() {
        let mut bindings = Bindings::default();
        bindings.set(RemoteButton::Click, Action::Nothing);
        assert!(!bindings.is_default(RemoteButton::Click));
        bindings.set(RemoteButton::Click, default_action(RemoteButton::Click));
        assert_eq!(bindings, Bindings::default());
    }

    #[test]
    fn install_states() {
        let here = Ipv4Addr::new(192, 168, 1, 2);
        let mut tv = tv();
        assert_eq!(tv.install_state("1.0.0", 1, &[here]), InstallState::Never);
        tv.installed = Some(tv.installed_now("1.0.0", 1, vec![here]));
        assert_eq!(tv.install_state("1.0.0", 1, &[here]), InstallState::Current);
        assert_eq!(tv.install_state("1.0.0", 1, &[]), InstallState::Current);
        assert_eq!(
            tv.install_state("1.0.1", 1, &[here]),
            InstallState::OtherVersion
        );
        assert_eq!(
            tv.install_state("1.0.0", 2, &[here]),
            InstallState::SettingsChanged
        );
        assert_eq!(
            tv.install_state("1.0.0", 1, &[Ipv4Addr::new(10, 0, 0, 1)]),
            InstallState::AddressChanged
        );
        tv.hdmi_input = 3;
        assert_eq!(
            tv.install_state("1.0.0", 1, &[here]),
            InstallState::SettingsChanged
        );
    }
}
