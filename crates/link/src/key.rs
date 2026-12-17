// SPDX-License-Identifier: Apache-2.0

use std::fmt;

use hmac::{Hmac, KeyInit, Mac};
use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use sha2::Sha256;
use zeroize::Zeroizing;

const KEY_ID_LABEL: &[u8] = b"MagicRemoteBridge v1 key id";

/// The secret a TV and this PC share. Whoever knows it can control the PC.
#[derive(Clone, PartialEq, Eq)]
pub struct PairingKey(Zeroizing<[u8; 32]>);

/// Names a [`PairingKey`] without giving anything about it away.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyId(pub [u8; 8]);

#[derive(Debug, thiserror::Error)]
#[error("a pairing key is 64 hexadecimal digits")]
pub struct InvalidKey;

impl PairingKey {
    /// # Panics
    /// If the operating system has no random numbers, because then there is no safe way to go on.
    pub fn generate() -> Self {
        let mut key = Self(Zeroizing::new([0; 32]));
        getrandom::fill(&mut key.0[..]).expect("the operating system must provide random numbers");
        key
    }

    pub fn id(&self) -> KeyId {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&self.0[..]).expect("HMAC takes keys of any length");
        mac.update(KEY_ID_LABEL);
        let digest = mac.finalize().into_bytes();
        let mut id = [0; 8];
        id.copy_from_slice(&digest[..8]);
        KeyId(id)
    }

    pub fn to_hex(&self) -> String {
        self.0.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    pub fn from_hex(hex: &str) -> Result<Self, InvalidKey> {
        let hex = hex.as_bytes();
        if hex.len() != 64 {
            return Err(InvalidKey);
        }
        let mut key = Self(Zeroizing::new([0; 32]));
        for (byte, pair) in key.0.iter_mut().zip(hex.as_chunks::<2>().0) {
            *byte = digit(pair[0])? << 4 | digit(pair[1])?;
        }
        Ok(key)
    }

    pub(crate) fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

fn digit(c: u8) -> Result<u8, InvalidKey> {
    char::from(c)
        .to_digit(16)
        .map(|d| d as u8)
        .ok_or(InvalidKey)
}

impl fmt::Debug for PairingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairingKey").finish_non_exhaustive()
    }
}

impl Serialize for PairingKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&Zeroizing::new(self.to_hex()))
    }
}

impl<'de> Deserialize<'de> for PairingKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let hex = Zeroizing::new(String::deserialize(deserializer)?);
        Self::from_hex(&hex).map_err(de::Error::custom)
    }
}
