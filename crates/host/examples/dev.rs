// SPDX-License-Identifier: Apache-2.0

//! Runs the service and the agent in this process: `cargo run -p mrb-host --example dev -- <config.json> [--inject]`
//!
//! Only prints what a remote does. With `--inject` it really controls this PC.

use std::{path::Path, process::ExitCode};

use mrb_host::dev::{self, Output};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (config, output) = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [config] => (config, Output::console()),
        [config, "--inject"] => (config, Output::windows()),
        _ => {
            eprintln!("usage: dev <config.json> [--inject]");
            return ExitCode::from(2);
        }
    };
    match dev::run_with(Path::new(config), output) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
