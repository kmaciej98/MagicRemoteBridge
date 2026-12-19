// SPDX-License-Identifier: Apache-2.0

//! Builds the package (`.ipk`) that the TV installs: an `ar` archive of two compressed `tar` archives, like a Debian package.

use std::{io::Write, net::Ipv4Addr};

use flate2::{write::GzEncoder, Compression};
use mrb_link::PairingKey;
use serde::Serialize;
use serde_json::{json, Value};

use crate::{TvError, APP_ID};

include!(concat!(env!("OUT_DIR"), "/tv_app.rs"));

const SERVICE_ID: &str = "io.github.kmaciej98.magicremotebridge.service";
/// For every file. The real time would only make two equal packages different.
const TIME: u64 = 1_767_225_600;

/// What the TV app has to know about this PC. It becomes part of the package.
pub struct TvAppSettings {
    /// Where the PC can be reached, best first.
    pub addresses: Vec<Ipv4Addr>,
    pub port: u16,
    pub pairing_key: PairingKey,
    /// 1 to 4.
    pub hdmi_input: u8,
    pub wake: Vec<WakeTarget>,
    pub long_press_ms: u32,
    /// The PC is connected directly to the TV, with no receiver or soundbar in between. Then a missing signal means that the
    /// PC is off or asleep, otherwise it says nothing. The picture is the same either way.
    pub direct_hdmi: bool,
    pub extend_dev_mode: bool,
}

/// A network adapter that can wake the PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WakeTarget {
    pub mac: [u8; 6],
    /// The broadcast address of its network.
    pub broadcast: Ipv4Addr,
}

/// The form in which the TV app reads them. `tv-app/src/app/settings.ts` has the same fields.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsFile<'a> {
    addresses: &'a [Ipv4Addr],
    port: u16,
    pairing_key: &'a PairingKey,
    hdmi_input: u8,
    wake: Vec<Value>,
    long_press_ms: u32,
    direct_hdmi: bool,
    extend_developer_mode: bool,
}

/// Makes the package with the TV app. `version` has the form `1.2.3`.
pub fn build_package(settings: &TvAppSettings, version: &str) -> Result<Vec<u8>, TvError> {
    if !is_version(version) {
        return Err(TvError::Package(format!("{version:?} is not a version")));
    }
    if !(1..=4).contains(&settings.hdmi_input) {
        return Err(TvError::Package(format!(
            "there is no input HDMI {}",
            settings.hdmi_input
        )));
    }
    pack(settings, version).map_err(|e| TvError::Package(e.to_string()))
}

/// The TV only accepts three numbers.
fn is_version(version: &str) -> bool {
    let parts: Vec<_> = version.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| (1..=9).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit()))
}

fn pack(settings: &TvAppSettings, version: &str) -> std::io::Result<Vec<u8>> {
    let mut data = Archive::new();
    let app = format!("usr/palm/applications/{APP_ID}");
    data.folder(&app, 0o755)?;
    for &(name, content) in APP_FILES {
        let path = format!("{app}/{name}");
        match name {
            "appinfo.json" => data.file(&path, &with_version(content, version)?)?,
            _ => data.file(&path, content)?,
        }
    }
    data.file(
        &format!("{app}/settings.js"),
        settings_file(settings)?.as_bytes(),
    )?;

    let service = format!("usr/palm/services/{SERVICE_ID}");
    data.folder(&service, 0o755)?;
    // The only place where the service writes: when it has extended Developer Mode. It does not run as the owner of the files.
    // Nothing in it is ever run.
    data.folder(&format!("{service}/state"), 0o777)?;
    for (name, content) in SERVICE_FILES {
        data.file(&format!("{service}/{name}"), content)?;
    }

    let package = format!("usr/palm/packages/{APP_ID}");
    data.folder(&package, 0o755)?;
    let info = json!({ "id": APP_ID, "version": version, "app": APP_ID, "services": [SERVICE_ID] });
    data.file(
        &format!("{package}/packageinfo.json"),
        &serde_json::to_vec_pretty(&info)?,
    )?;

    let mut control = Archive::new();
    control.file("control", control_file(version, data.size).as_bytes())?;

    let mut ar = b"!<arch>\n".to_vec();
    append(&mut ar, "debian-binary", b"2.0\n")?;
    append(&mut ar, "control.tar.gz", &control.finish()?)?;
    append(&mut ar, "data.tar.gz", &data.finish()?)?;
    Ok(ar)
}

fn with_version(appinfo: &[u8], version: &str) -> serde_json::Result<Vec<u8>> {
    let mut appinfo: Value = serde_json::from_slice(appinfo)?;
    appinfo["version"] = version.into();
    serde_json::to_vec_pretty(&appinfo)
}

fn settings_file(settings: &TvAppSettings) -> serde_json::Result<String> {
    let wake = settings.wake.iter().map(|target| {
        let mac = target.mac.map(|byte| format!("{byte:02x}")).join(":");
        json!({ "mac": mac, "broadcast": target.broadcast })
    });
    let file = SettingsFile {
        addresses: &settings.addresses,
        port: settings.port,
        pairing_key: &settings.pairing_key,
        hdmi_input: settings.hdmi_input,
        wake: wake.collect(),
        long_press_ms: settings.long_press_ms,
        direct_hdmi: settings.direct_hdmi,
        extend_developer_mode: settings.extend_dev_mode,
    };
    Ok(format!(
        "window.mrbSettings = {};\n",
        serde_json::to_string_pretty(&file)?
    ))
}

/// This program is the packager, so the packager version is its own, which the build sets (Cargo.toml says 0.0.0).
fn control_file(version: &str, installed_size: u64) -> String {
    format!(
        "Package: {APP_ID}\n\
         Version: {version}\n\
         Section: misc\n\
         Priority: optional\n\
         Architecture: all\n\
         Installed-Size: {installed_size}\n\
         Maintainer: {}\n\
         Description: Controls a PC with the remote of the TV\n\
         webOS-Package-Format-Version: 2\n\
         webOS-Packager-Version: {version}\n",
        env!("CARGO_PKG_AUTHORS"),
    )
}

/// Appends one file to an `ar` archive. All fields of the header are text that is filled up with spaces.
fn append(ar: &mut Vec<u8>, name: &str, content: &[u8]) -> std::io::Result<()> {
    writeln!(
        ar,
        "{name:<16}{TIME:<12}{:<6}{:<6}{:<8}{:<10}`",
        0,
        0,
        "100644",
        content.len()
    )?;
    ar.extend_from_slice(content);
    if content.len() % 2 == 1 {
        ar.push(b'\n');
    }
    Ok(())
}

/// A compressed `tar` archive.
struct Archive {
    tar: tar::Builder<GzEncoder<Vec<u8>>>,
    folders: Vec<String>,
    size: u64,
}

impl Archive {
    fn new() -> Self {
        Self {
            tar: tar::Builder::new(GzEncoder::new(Vec::new(), Compression::best())),
            folders: Vec::new(),
            size: 0,
        }
    }

    /// Adds a folder and everything above it that is not there yet.
    fn folder(&mut self, path: &str, mode: u32) -> std::io::Result<()> {
        let parents = path.match_indices('/').map(|(i, _)| (&path[..i], 0o755));
        for (folder, mode) in parents.chain([(path, mode)]) {
            if !self.folders.iter().any(|f| f == folder) {
                self.append(&format!("{folder}/"), tar::EntryType::Directory, mode, &[])?;
                self.folders.push(folder.to_owned());
            }
        }
        Ok(())
    }

    fn file(&mut self, path: &str, content: &[u8]) -> std::io::Result<()> {
        self.size += content.len() as u64;
        self.append(path, tar::EntryType::Regular, 0o644, content)
    }

    fn append(
        &mut self,
        path: &str,
        kind: tar::EntryType,
        mode: u32,
        content: &[u8],
    ) -> std::io::Result<()> {
        let mut header = tar::Header::new_ustar();
        header.set_path(path)?;
        header.set_entry_type(kind);
        header.set_mode(mode);
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(TIME);
        header.set_size(content.len() as u64);
        header.set_cksum();
        self.tar.append(&header, content)
    }

    fn finish(self) -> std::io::Result<Vec<u8>> {
        self.tar.into_inner()?.finish()
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, io::Read};

    use flate2::read::GzDecoder;

    use super::*;

    fn settings() -> TvAppSettings {
        TvAppSettings {
            addresses: vec![Ipv4Addr::new(192, 168, 1, 10), Ipv4Addr::new(10, 0, 0, 2)],
            port: 41230,
            pairing_key: PairingKey::from_hex(&"ab".repeat(32)).unwrap(),
            hdmi_input: 3,
            wake: vec![WakeTarget {
                mac: [0, 0x1a, 2, 3, 4, 0xff],
                broadcast: Ipv4Addr::new(192, 168, 1, 255),
            }],
            long_press_ms: 800,
            direct_hdmi: true,
            extend_dev_mode: false,
        }
    }

    /// Takes an `ar` archive apart by the description of its format.
    fn parse_ar(mut bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        bytes = bytes.strip_prefix(b"!<arch>\n").unwrap();
        let mut files = Vec::new();
        while !bytes.is_empty() {
            let (header, rest) = bytes.split_at(60);
            assert_eq!(&header[58..], b"`\n");
            let field = |from: usize, to: usize| {
                std::str::from_utf8(&header[from..to])
                    .unwrap()
                    .trim_end()
                    .to_owned()
            };
            assert_eq!(
                (field(28, 34), field(34, 40), field(40, 48)),
                ("0".into(), "0".into(), "100644".into())
            );
            let size: usize = field(48, 58).parse().unwrap();
            files.push((field(0, 16), rest[..size].to_vec()));
            bytes = &rest[size + size % 2..];
        }
        files
    }

    struct Entry {
        mode: u32,
        is_folder: bool,
        content: Vec<u8>,
    }

    fn parse_tar(bytes: &[u8]) -> (Vec<String>, BTreeMap<String, Entry>) {
        let mut archive = tar::Archive::new(GzDecoder::new(bytes));
        let (mut order, mut entries) = (Vec::new(), BTreeMap::new());
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            let header = entry.header();
            assert!(header.as_ustar().is_some());
            assert_eq!((header.uid().unwrap(), header.gid().unwrap()), (0, 0));
            let (mode, is_folder) = (header.mode().unwrap(), header.entry_type().is_dir());
            let name = String::from_utf8(entry.path_bytes().into_owned()).unwrap();
            let mut content = Vec::new();
            entry.read_to_end(&mut content).unwrap();
            order.push(name.clone());
            assert!(entries
                .insert(
                    name,
                    Entry {
                        mode,
                        is_folder,
                        content
                    }
                )
                .is_none());
        }
        (order, entries)
    }

    #[test]
    fn the_package_has_the_parts_the_tv_expects() {
        let package = build_package(&settings(), "1.2.3").unwrap();
        let files = parse_ar(&package);
        let names: Vec<_> = files.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["debian-binary", "control.tar.gz", "data.tar.gz"]);
        assert_eq!(files[0].1, b"2.0\n");

        let (order, control) = parse_tar(&files[1].1);
        assert_eq!(order, ["control"]);
        let control = String::from_utf8(control["control"].content.clone()).unwrap();
        for line in [
            "Package: io.github.kmaciej98.magicremotebridge",
            "Version: 1.2.3",
            "Architecture: all",
            "Maintainer: kmaciej98",
            "webOS-Package-Format-Version: 2",
        ] {
            assert!(control.lines().any(|l| l == line), "{line}");
        }
        assert!(
            control.ends_with('\n')
                && control
                    .lines()
                    .all(|l| l.split_once(": ").is_some_and(|(_, v)| !v.is_empty()))
        );

        let (order, data) = parse_tar(&files[2].1);
        for (i, name) in order.iter().enumerate() {
            assert!(name.starts_with("usr/") && !name.contains("//"));
            // Every folder comes before what is in it.
            if let Some((parent, _)) = name.trim_end_matches('/').rsplit_once('/') {
                assert!(order[..i].contains(&format!("{parent}/")), "{name}");
            }
            assert_eq!(name.ends_with('/'), data[name].is_folder);
            let expected = match (data[name].is_folder, name.ends_with(".service/state/")) {
                (true, true) => 0o777,
                (true, false) => 0o755,
                (false, _) => 0o644,
            };
            assert!(data[name].mode == expected, "{name}");
        }

        let json = |path: &str| -> Value { serde_json::from_slice(&data[path].content).unwrap() };
        let app = format!("usr/palm/applications/{APP_ID}");
        let appinfo = json(&format!("{app}/appinfo.json"));
        assert_eq!(
            (&appinfo["id"], &appinfo["version"]),
            (&json!(APP_ID), &json!("1.2.3"))
        );
        for file in ["main", "icon", "largeIcon"] {
            assert!(
                data.contains_key(&format!("{app}/{}", appinfo[file].as_str().unwrap())),
                "{file}"
            );
        }
        assert!(data.contains_key(&format!("{app}/no-cursor.png")));

        let service = format!("usr/palm/services/{SERVICE_ID}");
        assert_eq!(json(&format!("{service}/services.json"))["id"], SERVICE_ID);
        assert_eq!(
            json(&format!("{service}/services.json"))["services"][0]["name"],
            SERVICE_ID
        );
        let node = json(&format!("{service}/package.json"));
        assert_eq!(node["name"], SERVICE_ID);
        assert!(data.contains_key(&format!("{service}/{}", node["main"].as_str().unwrap())));

        let info = json(&format!("usr/palm/packages/{APP_ID}/packageinfo.json"));
        assert_eq!(
            info,
            json!({ "id": APP_ID, "version": "1.2.3", "app": APP_ID, "services": [SERVICE_ID] })
        );
    }

    #[test]
    fn the_settings_reach_the_app() {
        let package = build_package(&settings(), "1.0.0").unwrap();
        let (_, data) = parse_tar(&parse_ar(&package)[2].1);
        let script = &data[&format!("usr/palm/applications/{APP_ID}/settings.js")].content;
        let script = std::str::from_utf8(script).unwrap();
        let json = script
            .strip_prefix("window.mrbSettings = ")
            .unwrap()
            .strip_suffix(";\n")
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(json).unwrap(),
            json!({
                "addresses": ["192.168.1.10", "10.0.0.2"],
                "port": 41230,
                "pairingKey": "ab".repeat(32),
                "hdmiInput": 3,
                "wake": [{ "mac": "00:1a:02:03:04:ff", "broadcast": "192.168.1.255" }],
                "longPressMs": 800,
                "directHdmi": true,
                "extendDeveloperMode": false,
            })
        );
    }

    #[test]
    fn the_same_settings_make_the_same_package() {
        assert!(
            build_package(&settings(), "1.0.0").unwrap()
                == build_package(&settings(), "1.0.0").unwrap()
        );
    }

    #[test]
    fn values_the_tv_would_not_understand_are_refused() {
        for version in [
            "",
            "1.0",
            "1.0.0.0",
            "1.0.x",
            "1.0.0\nSection: x",
            "1..0",
            "1.0.0-beta",
        ] {
            assert!(
                matches!(
                    build_package(&settings(), version),
                    Err(TvError::Package(_))
                ),
                "{version}"
            );
        }
        for hdmi_input in [0, 5] {
            assert!(build_package(
                &TvAppSettings {
                    hdmi_input,
                    ..settings()
                },
                "1.0.0"
            )
            .is_err());
        }
    }
}
