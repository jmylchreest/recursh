//! Shared wire protocol and cryptographic primitives for `recursh-relay`.
//!
//! This crate is intentionally free of shell, UI, and local-storage
//! dependencies so the relay server binary stays minimal and can be published
//! independently.

#![allow(clippy::missing_errors_doc)]

pub mod pairing;
pub mod pake;
pub mod pow;
pub mod relay_list;
pub mod tls;
pub mod topic;
pub mod wire;

pub use pairing::{PAIRING_TTL_SECS, PairingTicket};
pub use pake::{PakeMessage, PakeRole, PakeSession, PakeShared, PakeStart};
pub use pow::{PowAction, PowChallenge, PowSolution, adaptive_difficulty};
pub use relay_list::{RelayEndpoint, RelayList, RevocationHandoff, SignedRelayList};
pub use tls::{GeneratedCert, spki_sha256_pin};
pub use topic::{EPOCH_SECONDS, TopicId, TransportSecret};
pub use wire::{
    ClientMessage, MAX_FRAME_BYTES, MAX_OBJECT_BYTES, PeerCandidate, ServerMessage, SummaryEntry,
    decode_frame, encode_frame,
};

/// Errors produced by `recursh-relay-proto`.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Serialization or deserialization failed.
    #[error("protocol serialization error: {0}")]
    Codec(String),
    /// A frame exceeded the configured size limit or was truncated.
    #[error("invalid protocol frame: {0}")]
    Frame(&'static str),
    /// Cryptographic verification failed.
    #[error("cryptographic verification failed: {0}")]
    Crypto(&'static str),
    /// Proof-of-work verification failed.
    #[error("invalid proof of work: {0}")]
    Pow(&'static str),
    /// A pairing URI or ticket could not be parsed.
    #[error("invalid pairing ticket: {0}")]
    Pairing(&'static str),
    /// A relay endpoint or signed relay list was invalid.
    #[error("invalid relay list: {0}")]
    RelayList(&'static str),
    /// OS randomness generation failed.
    #[error("entropy failure")]
    Entropy,
}

/// Convenience result alias for this crate.
pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|_| Error::Entropy)?;
    Ok(out)
}
