// SPDX-License-Identifier: Apache-2.0

//! Puts the finished TV app, `tv-app/dist`, into this crate.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn main() {
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tv-app/dist");
    println!("cargo::rerun-if-changed={}", dist.display());
    let parts = [
        ("APP_FILES", "app", "main.js"),
        ("SERVICE_FILES", "service", "service.js"),
    ];
    if let Some((_, folder, file)) = parts
        .iter()
        .find(|(_, folder, file)| !dist.join(folder).join(file).is_file())
    {
        println!("cargo::error=tv-app/dist/{folder}/{file} is missing. Build the TV app first: npm ci && npm run build in tv-app");
        return;
    }
    let code: String = parts
        .iter()
        .map(|(name, folder, _)| constant(name, &dist.join(folder)))
        .collect();
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR")).join("tv_app.rs");
    fs::write(out, code).expect("the output folder is writable");
}

fn constant(name: &str, folder: &Path) -> String {
    println!("cargo::rerun-if-changed={}", folder.display());
    let mut paths: Vec<_> = fs::read_dir(folder)
        .expect("the folder exists")
        .map(|entry| entry.expect("the folder is readable").path())
        .collect();
    paths.sort();
    let files: String = paths
        .iter()
        .map(|path| {
            println!("cargo::rerun-if-changed={}", path.display());
            let name = path.file_name().expect("it is a file").to_string_lossy();
            format!("    ({name:?}, include_bytes!({path:?})),\n")
        })
        .collect();
    format!("const {name}: &[(&str, &[u8])] = &[\n{files}];\n")
}
