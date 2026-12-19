// SPDX-License-Identifier: Apache-2.0

//! Key agreement and encryption. See `docs/protocol.md`, which has to change together with this file.

use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm,
};
use hkdf::Hkdf;
use p256::{
    ecdh::EphemeralSecret,
    elliptic_curve::{sec1::ToSec1Point, Generate},
    PublicKey,
};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::{message::BLOCK, KeyId, LinkError, PairingKey};

/// 2: moves carry the time when they were measured, and the PC reports its display.
const VERSION: u8 = 2;
const MAGIC: &[u8; 3] = b"MRB";
const KEYS_LABEL: &[u8] = b"MagicRemoteBridge v2 keys";
/// An uncompressed P-256 point.
const POINT: usize = 65;

/// Far more than a connection ever needs, and far below what AES-GCM allows with one key.
const MAX_MESSAGES: u64 = 1 << 32;

/// One side's key pair, made for a single connection.
pub struct Ephemeral(EphemeralSecret);

impl Ephemeral {
    pub fn generate() -> Result<Self, LinkError> {
        EphemeralSecret::try_generate().map(Self).map_err(|_| {
            LinkError::Io(std::io::Error::other(
                "the operating system has no random numbers",
            ))
        })
    }

    fn point(&self) -> Vec<u8> {
        self.0.public_key().to_sec1_point(false).as_bytes().to_vec()
    }

    #[cfg(any(test, feature = "client"))]
    pub fn client_hello(&self, id: KeyId) -> Vec<u8> {
        [MAGIC, &[VERSION][..], &id.0, &self.point()].concat()
    }

    pub fn server_hello(&self) -> Vec<u8> {
        [MAGIC, &[VERSION][..], &self.point()].concat()
    }

    /// Derives the keys from both hello messages as they were on the wire.
    pub fn agree(
        self,
        peer: &PublicKey,
        key: &PairingKey,
        client_hello: &[u8],
        server_hello: &[u8],
    ) -> SessionKeys {
        let shared = self.0.diffie_hellman(peer);
        let hkdf = Hkdf::<Sha256>::new(Some(key.as_bytes()), shared.raw_secret_bytes());
        let mut keys = Zeroizing::new([0; 64]);
        hkdf.expand_multi_info(&[KEYS_LABEL, client_hello, server_hello], &mut *keys)
            .expect("64 bytes are within the limit of HKDF");
        let (client, server) = keys.split_at(32);
        SessionKeys {
            client: Cipher::new(client),
            server: Cipher::new(server),
        }
    }
}

pub struct SessionKeys {
    /// For what the TV sends.
    pub client: Cipher,
    /// For what the PC sends.
    pub server: Cipher,
}

pub fn parse_client_hello(hello: &[u8]) -> Result<(KeyId, PublicKey), LinkError> {
    let rest = parse_start(hello)?;
    let (id, point) = rest
        .split_first_chunk()
        .ok_or(LinkError::Protocol("the first message is too short"))?;
    Ok((KeyId(*id), parse_point(point)?))
}

#[cfg(any(test, feature = "client"))]
pub fn parse_server_hello(hello: &[u8]) -> Result<PublicKey, LinkError> {
    parse_point(parse_start(hello)?)
}

/// The version is looked at before anything that another version could have changed, the length included.
fn parse_start(hello: &[u8]) -> Result<&[u8], LinkError> {
    match hello.strip_prefix(MAGIC) {
        Some([VERSION, rest @ ..]) => Ok(rest),
        Some([version, ..]) => Err(LinkError::Version(*version)),
        _ => Err(LinkError::Protocol("the first message is not a hello")),
    }
}

fn parse_point(point: &[u8]) -> Result<PublicKey, LinkError> {
    if point.len() != POINT {
        return Err(LinkError::Protocol("the first message has a wrong length"));
    }
    PublicKey::from_sec1_bytes(point).map_err(|_| LinkError::Protocol("not a point on the curve"))
}

/// Encrypts or decrypts the messages of one direction. The nonce is a counter that is not transmitted: a message that is
/// missing, repeated or out of order does not decrypt.
pub struct Cipher {
    aes: Aes256Gcm,
    count: u64,
}

impl Cipher {
    fn new(key: &[u8]) -> Self {
        Self {
            aes: Aes256Gcm::new_from_slice(key).expect("the key has 32 bytes"),
            count: 0,
        }
    }

    fn next_nonce(&mut self) -> Result<[u8; 12], LinkError> {
        if self.count == MAX_MESSAGES {
            return Err(LinkError::Protocol("the connection has used up its keys"));
        }
        let mut nonce = [0; 12];
        nonce[4..].copy_from_slice(&self.count.to_be_bytes());
        self.count += 1;
        Ok(nonce)
    }

    pub fn seal(&mut self, block: &[u8; BLOCK]) -> Result<Vec<u8>, LinkError> {
        let nonce = self.next_nonce()?;
        self.aes
            .encrypt(&nonce.into(), &block[..])
            .map_err(|_| LinkError::Protocol("a message could not be encrypted"))
    }

    pub fn open(&mut self, sealed: &[u8]) -> Result<[u8; BLOCK], LinkError> {
        let nonce = self.next_nonce()?;
        let block = self
            .aes
            .decrypt(&nonce.into(), sealed)
            .map_err(|_| LinkError::Authentication)?;
        block
            .try_into()
            .map_err(|_| LinkError::Protocol("a message has a wrong length"))
    }
}
