// SPDX-License-Identifier: Apache-2.0

//! SSH with the old algorithms that the TV knows.

use std::{
    borrow::Cow,
    io,
    net::SocketAddr,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use russh::keys::{
    decode_secret_key, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate,
};
use russh::{
    client::{self, AuthResult, Handle, Msg},
    kex, mac, Channel, ChannelMsg, Disconnect, Preferred,
};
use tokio::{
    net::TcpStream,
    time::{sleep, timeout},
};

use crate::{TvAccess, TvError};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
const RETRY_DELAY: Duration = Duration::from_secs(1);
/// For the key exchange and the login. The TV takes a second or two for that.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(20);
/// What a command may write to its standard error before the rest is ignored.
const MAX_ERROR_TEXT: usize = 4096;
/// More than any command here has to say. The most is the package, which is read back after the upload.
pub const MAX_OUTPUT: usize = 16 * 1024 * 1024;

/// Of an upload, small enough to show progress.
const CHUNK: usize = 8 * 1024;

pub struct Session {
    handle: Handle<HostKeyCheck>,
    pub host_key: String,
}

/// What a command has done.
pub struct Output {
    pub status: Option<u32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Session {
    pub async fn open(access: &TvAccess) -> Result<Self, TvError> {
        let key = decode_key(&access.private_key, &access.passphrase)?;
        let stream = connect((access.address, access.port).into()).await?;

        let host_key = Arc::new(Mutex::new(None));
        let check = HostKeyCheck {
            expected: access.host_key.clone(),
            seen: host_key.clone(),
        };
        let config = client::Config {
            preferred: algorithms(),
            nodelay: true,
            ..Default::default()
        };
        let login = async {
            let mut handle = client::connect_stream(Arc::new(config), stream, check).await?;
            // The TV knows only the signature with SHA-1. A newer one says that it has something better.
            let hash = handle.best_supported_rsa_hash().await?.flatten();
            let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
            match handle
                .authenticate_publickey(access.user.as_str(), key)
                .await?
            {
                AuthResult::Success => Ok(handle),
                // The TV makes a new key when Developer Mode is switched on again.
                AuthResult::Failure { .. } => Err(TvError::DevModeExpired),
            }
        };
        let handle = timeout(LOGIN_TIMEOUT, login)
            .await
            .map_err(|_| TvError::Connection("the TV did not finish the login in time".into()))??;
        let host_key = host_key
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let host_key =
            host_key.ok_or_else(|| TvError::Connection("the TV has shown no host key".into()))?;
        Ok(Self { handle, host_key })
    }

    pub async fn start(&self, command: &str) -> Result<Channel<Msg>, TvError> {
        let channel = self.handle.channel_open_session().await?;
        channel.exec(false, command).await?;
        Ok(channel)
    }

    /// Runs a command to its end. `input` is its standard input, and `sent` hears how much of that is on its way.
    pub async fn run(
        &self,
        command: &str,
        input: &[u8],
        sent: &(dyn Fn(usize) + Sync),
    ) -> Result<Output, TvError> {
        let mut channel = self.start(command).await?;
        for (i, chunk) in input.chunks(CHUNK).enumerate() {
            channel.data_bytes(chunk.to_vec()).await?;
            sent((i * CHUNK + chunk.len()).min(input.len()));
        }
        channel.eof().await?;

        let mut output = Output {
            status: None,
            stdout: Vec::new(),
            stderr: String::new(),
        };
        while let Some(message) = channel.wait().await {
            match message {
                ChannelMsg::Data { data } => {
                    if output.stdout.len() + data.len() > MAX_OUTPUT {
                        return Err(TvError::Connection("the TV sends too much".into()));
                    }
                    output.stdout.extend_from_slice(&data);
                }
                ChannelMsg::ExtendedData { data, .. } if output.stderr.len() < MAX_ERROR_TEXT => {
                    output.stderr.push_str(&String::from_utf8_lossy(&data));
                }
                ChannelMsg::ExitStatus { exit_status } => output.status = Some(exit_status),
                _ => {}
            }
        }
        Ok(output)
    }

    pub async fn close(&self) {
        // The connection ends with the process of the TV that serves it, whether the message arrives or not.
        let _ = self
            .handle
            .disconnect(Disconnect::ByApplication, "", "")
            .await;
    }
}

async fn connect(address: SocketAddr) -> Result<TcpStream, TvError> {
    if let Ok(stream) = connect_once(address).await {
        return Ok(stream);
    }
    // A TV that wakes up may miss the first attempt.
    sleep(RETRY_DELAY).await;
    connect_once(address).await
}

async fn connect_once(address: SocketAddr) -> Result<TcpStream, TvError> {
    match timeout(CONNECT_TIMEOUT, TcpStream::connect(address)).await {
        Ok(Ok(stream)) => Ok(stream),
        Ok(Err(e)) if e.kind() == io::ErrorKind::ConnectionRefused => Err(TvError::DevModeExpired),
        Ok(Err(_)) | Err(_) => Err(TvError::Unreachable),
    }
}

fn decode_key(pem: &str, passphrase: &str) -> Result<PrivateKey, TvError> {
    if !pem.contains(" PRIVATE KEY-----") {
        return Err(TvError::Connection("this is not a private key".into()));
    }
    // The library ignores the passphrase of a key that has none. The TV always encrypts its key, so this is not one of its keys.
    if decode_secret_key(pem, None).is_ok() {
        return Err(TvError::Connection(
            "the private key is not protected by a passphrase".into(),
        ));
    }
    // A wrong passphrase gives random bytes, so it can show up as any error of the decoder.
    decode_secret_key(pem, Some(passphrase)).map_err(|_| TvError::WrongPassphrase)
}

/// The algorithms of the library, and the ones that the SSH server of the TV has. It is OpenSSH 6.1 on webOS 6.
fn algorithms() -> Preferred {
    let default = Preferred::DEFAULT;
    // The order decides. The TV needs more than 15 seconds for a large finite-field group, and no time for a curve.
    let mut kex = vec![
        kex::ECDH_SHA2_NISTP256,
        kex::ECDH_SHA2_NISTP384,
        kex::ECDH_SHA2_NISTP521,
    ];
    let (groups, others): (Vec<_>, Vec<_>) =
        default.kex.iter().partition(|name| is_finite_field(name));
    for name in others
        .into_iter()
        .chain(groups)
        .chain([kex::DH_GEX_SHA256, kex::DH_G14_SHA1])
    {
        if !kex.contains(&name) {
            kex.push(name);
        }
    }
    Preferred {
        kex: Cow::Owned(kex),
        mac: Cow::Owned(
            default
                .mac
                .iter()
                .copied()
                .chain([mac::HMAC_SHA1])
                .collect(),
        ),
        ..default
    }
}

fn is_finite_field(name: &kex::Name) -> bool {
    name.as_ref().starts_with("diffie-hellman-")
}

/// Compares the key of the TV with the one from the pairing.
struct HostKeyCheck {
    expected: Option<String>,
    seen: Arc<Mutex<Option<String>>>,
}

impl client::Handler for HostKeyCheck {
    type Error = TvError;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, TvError> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Ok(false);
        };
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        if self
            .expected
            .as_ref()
            .is_some_and(|expected| *expected != fingerprint)
        {
            return Err(TvError::HostKeyChanged);
        }
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner) = Some(fingerprint);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_key_with_a_passphrase_is_taken() {
        let encrypted = include_str!("../tests/client_key.pem");
        assert!(decode_key(encrypted, "AbC123").is_ok());
        assert!(matches!(
            decode_key(encrypted, "abc123"),
            Err(TvError::WrongPassphrase)
        ));
        let plain = include_str!("../tests/host_key.pem");
        // The library would take it, passphrase or not.
        assert!(decode_secret_key(plain, Some("AbC123")).is_ok());
        assert!(matches!(
            decode_key(plain, "AbC123"),
            Err(TvError::Connection(_))
        ));
    }

    #[test]
    fn the_order_loses_nothing() {
        let kex = algorithms().kex;
        assert!(Preferred::DEFAULT.kex.iter().all(|name| kex.contains(name)));
        for (i, name) in kex.iter().enumerate() {
            assert!(!kex[..i].contains(name), "{name:?} is there twice");
            assert!(
                i == 0 || is_finite_field(name) >= is_finite_field(&kex[i - 1]),
                "{name:?}"
            );
        }
    }
}
