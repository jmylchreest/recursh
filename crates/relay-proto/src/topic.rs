//! Group transport secret and daily rotating opaque topic IDs.

use crate::{Error, Result, random_bytes};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroize;

/// Duration of one topic epoch bucket in seconds (24 hours).
pub const EPOCH_SECONDS: u64 = 86_400;

const DOMAIN: &[u8] = b"recursh-topic-v1";
const SKEW_WINDOW_SECS: u64 = 3_600;

type HmacSha256 = Hmac<Sha256>;

/// A 256-bit group secret used to derive opaque, rotating relay topic IDs.
///
/// Clients never transmit this secret or the owner fingerprint to any relay.
#[derive(Clone)]
pub struct TransportSecret([u8; 32]);

impl Drop for TransportSecret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl TransportSecret {
    /// Generate a fresh random transport secret.
    pub fn generate() -> Result<Self> {
        Ok(Self(random_bytes::<32>()?))
    }

    /// Construct from raw bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Borrow the raw secret bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Encode as lowercase hexadecimal.
    #[must_use]
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    /// Decode from 64 hex characters.
    pub fn from_hex(encoded: &str) -> Result<Self> {
        let bytes = hex::decode(encoded).map_err(|_| Error::Crypto("invalid transport secret"))?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| Error::Crypto("transport secret must be 32 bytes"))?;
        Ok(Self(arr))
    }

    /// Compute the epoch bucket index for a Unix timestamp in seconds.
    #[must_use]
    pub const fn epoch_bucket(unix_secs: u64) -> u64 {
        unix_secs / EPOCH_SECONDS
    }

    /// Derive the opaque topic ID for a specific epoch bucket.
    pub fn derive_topic(&self, epoch_bucket: u64) -> Result<TopicId> {
        let mut mac =
            HmacSha256::new_from_slice(&self.0).map_err(|_| Error::Crypto("hmac init failed"))?;
        mac.update(DOMAIN);
        mac.update(&epoch_bucket.to_le_bytes());
        let tag = mac.finalize().into_bytes();
        let mut out = [0u8; 32];
        out.copy_from_slice(&tag);
        Ok(TopicId(out))
    }

    /// Derive the active topic ID for the given Unix timestamp.
    pub fn current_topic(&self, unix_secs: u64) -> Result<TopicId> {
        self.derive_topic(Self::epoch_bucket(unix_secs))
    }

    /// Derive candidate topic IDs covering clock skew across midnight UTC.
    ///
    /// Returns `[current, previous]` normally, and also includes `next` during
    /// the last hour of an epoch bucket.
    pub fn candidate_topics(&self, unix_secs: u64) -> Result<Vec<TopicId>> {
        let bucket = Self::epoch_bucket(unix_secs);
        let mut topics = vec![self.derive_topic(bucket)?];
        if bucket > 0 {
            topics.push(self.derive_topic(bucket - 1)?);
        }
        let remainder = unix_secs % EPOCH_SECONDS;
        if EPOCH_SECONDS.saturating_sub(remainder) <= SKEW_WINDOW_SECS {
            topics.push(self.derive_topic(bucket + 1)?);
        }
        Ok(topics)
    }
}

/// An opaque 32-byte rendezvous/mailbox bucket identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TopicId(#[serde(with = "hex_bytes_32")] [u8; 32]);

impl TopicId {
    /// Construct from raw bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Borrow the raw bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Format as lowercase hexadecimal.
    #[must_use]
    pub fn to_hex(self) -> String {
        hex::encode(self.0)
    }

    /// Parse from 64 hex characters.
    pub fn from_hex(encoded: &str) -> Result<Self> {
        let bytes = hex::decode(encoded).map_err(|_| Error::Crypto("invalid topic id"))?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| Error::Crypto("topic id must be 32 bytes"))?;
        Ok(Self(arr))
    }
}

mod hex_bytes_32 {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8; 32], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&hex::encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<[u8; 32], D::Error> {
        let s = String::deserialize(deserializer)?;
        let decoded = hex::decode(s).map_err(serde::de::Error::custom)?;
        decoded
            .try_into()
            .map_err(|_| serde::de::Error::custom("expected 32-byte hex string"))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn topic_rotates_daily_and_handles_skew() {
        let secret = TransportSecret::from_bytes([7u8; 32]);
        let day1 = EPOCH_SECONDS * 100 + 1000;
        let day2 = EPOCH_SECONDS * 101 + 1000;
        assert_ne!(
            secret.current_topic(day1).unwrap(),
            secret.current_topic(day2).unwrap()
        );
        let candidates = secret.candidate_topics(day2).unwrap();
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0], secret.current_topic(day2).unwrap());
        assert_eq!(candidates[1], secret.current_topic(day1).unwrap());

        let near_midnight = EPOCH_SECONDS * 101 - 120;
        assert_eq!(secret.candidate_topics(near_midnight).unwrap().len(), 3);
    }

    #[test]
    fn different_secrets_never_collide() {
        let a = TransportSecret::from_bytes([1u8; 32]);
        let b = TransportSecret::from_bytes([2u8; 32]);
        let ts = EPOCH_SECONDS * 50;
        assert_ne!(a.current_topic(ts).unwrap(), b.current_topic(ts).unwrap());
    }
}
