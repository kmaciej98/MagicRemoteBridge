// SPDX-License-Identifier: Apache-2.0

//! Tries out `mrb-tv` with a real TV.
//!
//! ```text
//! tvctl key                 download the private key to MRB_TV_KEY_FILE
//! tvctl info                model and version
//! tvctl apps                installed apps
//! tvctl install <file.ipk>  install a package
//! tvctl launch <id>         start an app
//! tvctl remove <id>         remove an app
//! ```
//!
//! MRB_TV_ADDRESS is the address of the TV, MRB_TV_KEY_FILE the file with its private key, and MRB_TV_PASSPHRASE the passphrase
//! from its Developer Mode app. If MRB_TV_HOST_KEY is set, only the TV with this fingerprint is accepted.

use std::{env, error::Error, fs, time::Instant};

use mrb_tv::{fetch_private_key, TvAccess, TvConnection};

fn main() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();

    if arguments == ["key"] {
        let key = fetch_private_key(variable("MRB_TV_ADDRESS")?.parse()?)?;
        return Ok(fs::write(variable("MRB_TV_KEY_FILE")?, key)?);
    }

    let started = Instant::now();
    let tv = TvConnection::open(&TvAccess {
        address: variable("MRB_TV_ADDRESS")?.parse()?,
        port: 9922,
        user: "prisoner".to_owned(),
        private_key: fs::read_to_string(variable("MRB_TV_KEY_FILE")?)?,
        passphrase: variable("MRB_TV_PASSPHRASE")?,
        host_key: env::var("MRB_TV_HOST_KEY").ok(),
    })?;
    eprintln!(
        "connected after {:.1} s, host key {}",
        started.elapsed().as_secs_f32(),
        tv.host_key()
    );

    match arguments[..] {
        ["info"] => println!("{:?}", tv.info()?),
        ["apps"] => {
            for app in tv.apps()? {
                println!("{} {} {}", app.id, app.version, app.title);
            }
        }
        ["install", file] => tv.install(&fs::read(file)?, &mut |step| println!("{step:?}"))?,
        ["launch", id] => tv.launch(id)?,
        ["remove", id] => tv.remove(id)?,
        _ => {
            return Err(
                "usage: tvctl key | info | apps | install <file.ipk> | launch <id> | remove <id>"
                    .into(),
            )
        }
    }
    eprintln!("done after {:.1} s", started.elapsed().as_secs_f32());
    Ok(())
}

fn variable(name: &str) -> Result<String, String> {
    env::var(name).map_err(|_| format!("{name} is not set"))
}
