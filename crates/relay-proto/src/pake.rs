//! Ristretto255 SPAKE2 password-authenticated key exchange for pairing over
//! untrusted relays.
//!
//! Using the prime-order Ristretto255 group eliminates cofactor and
//! invalid-curve edge cases while keeping the implementation tiny and safe.

use crate::{Error, Result, random_bytes};
use curve25519_dalek::{
    constants::RISTRETTO_BASEPOINT_POINT,
    ristretto::{CompressedRistretto, RistrettoPoint},
    scalar::Scalar,
};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use zeroize::Zeroize;

const M_SEED: &[u8] = b"recursh-spake2-ristretto255-M-v1";
const N_SEED: &[u8] = b"recursh-spake2-ristretto255-N-v1";
const TRANSCRIPT_DOMAIN: &[u8] = b"recursh-spake2-v1";

/// Role in a two-party PAKE pairing session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PakeRole {
    /// Owner creating the pairing ticket.
    Owner,
    /// Joining installation redeeming the pairing ticket.
    Joiner,
}

/// First message produced by starting a PAKE session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PakeStart {
    /// Sender role.
    pub role: PakeRole,
    /// Compressed Ristretto255 blinded ephemeral public element (hex).
    pub share: String,
}

/// Wrapper alias for PAKE wire messages.
pub type PakeMessage = PakeStart;

/// Derived shared key and visual short authentication string (SAS).
#[derive(Clone)]
pub struct PakeShared {
    key: [u8; 32],
    sas: String,
}

impl Drop for PakeShared {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl PakeShared {
    /// Borrow the 32-byte shared session key.
    #[must_use]
    pub const fn key(&self) -> &[u8; 32] {
        &self.key
    }

    /// Six-digit decimal SAS code for optional visual verification.
    #[must_use]
    pub fn sas(&self) -> &str {
        &self.sas
    }
}

/// Active SPAKE2 session holding ephemeral scalar state until `finish`.
pub struct PakeSession {
    role: PakeRole,
    password_scalar: Scalar,
    eph_scalar: Scalar,
    own_share: [u8; 32],
}

impl Drop for PakeSession {
    fn drop(&mut self) {
        self.password_scalar.zeroize();
        self.eph_scalar.zeroize();
    }
}

impl PakeSession {
    /// Start a new PAKE session using `password` and `channel_id` as context.
    pub fn start(role: PakeRole, password: &str, channel_id: &str) -> Result<(Self, PakeStart)> {
        let password_scalar = hash_password_to_scalar(password, channel_id);
        let eph_bytes = random_bytes::<64>()?;
        let eph_scalar = Scalar::from_bytes_mod_order_wide(&eph_bytes);
        let blind = match role {
            PakeRole::Owner => generator_point(M_SEED),
            PakeRole::Joiner => generator_point(N_SEED),
        };
        let point = RISTRETTO_BASEPOINT_POINT * eph_scalar + blind * password_scalar;
        let own_share = point.compress().to_bytes();
        let msg = PakeStart {
            role,
            share: hex::encode(own_share),
        };
        Ok((
            Self {
                role,
                password_scalar,
                eph_scalar,
                own_share,
            },
            msg,
        ))
    }

    /// Complete the handshake after receiving the peer's [`PakeStart`].
    pub fn finish(self, peer: &PakeStart, channel_id: &str) -> Result<PakeShared> {
        if peer.role == self.role {
            return Err(Error::Crypto("pake peer must have the opposite role"));
        }
        let peer_bytes: [u8; 32] = hex::decode(&peer.share)
            .map_err(|_| Error::Crypto("invalid pake share hex"))?
            .try_into()
            .map_err(|_| Error::Crypto("pake share must be 32 bytes"))?;
        let peer_point = CompressedRistretto(peer_bytes)
            .decompress()
            .ok_or(Error::Crypto("invalid ristretto255 point in pake share"))?;

        let peer_blind = match peer.role {
            PakeRole::Owner => generator_point(M_SEED),
            PakeRole::Joiner => generator_point(N_SEED),
        };
        let unblinded = peer_point - peer_blind * self.password_scalar;
        let dh = (unblinded * self.eph_scalar).compress().to_bytes();

        let (owner_share, joiner_share) = match self.role {
            PakeRole::Owner => (self.own_share, peer_bytes),
            PakeRole::Joiner => (peer_bytes, self.own_share),
        };

        let mut transcript = Sha256::new();
        transcript.update(TRANSCRIPT_DOMAIN);
        transcript.update(channel_id.as_bytes());
        transcript.update(owner_share);
        transcript.update(joiner_share);
        transcript.update(dh);
        let ikm = transcript.finalize();

        let hk = Hkdf::<Sha256>::new(Some(TRANSCRIPT_DOMAIN), &ikm);
        let mut key = [0u8; 32];
        hk.expand(b"session-key", &mut key)
            .map_err(|_| Error::Crypto("hkdf expand failed"))?;
        let mut sas_bytes = [0u8; 4];
        hk.expand(b"sas-code", &mut sas_bytes)
            .map_err(|_| Error::Crypto("hkdf expand failed"))?;
        let sas_num = u32::from_be_bytes(sas_bytes) % 1_000_000;
        let sas = format!("{sas_num:06}");

        Ok(PakeShared { key, sas })
    }
}

fn generator_point(seed: &[u8]) -> RistrettoPoint {
    let mut hasher = Sha512::new();
    hasher.update(seed);
    let uniform: [u8; 64] = hasher.finalize().into();
    RistrettoPoint::from_uniform_bytes(&uniform)
}

fn hash_password_to_scalar(password: &str, channel_id: &str) -> Scalar {
    let mut hasher = Sha512::new();
    hasher.update(TRANSCRIPT_DOMAIN);
    hasher.update(b":password:");
    hasher.update(channel_id.as_bytes());
    hasher.update(b":");
    hasher.update(password.as_bytes());
    let wide: [u8; 64] = hasher.finalize().into();
    Scalar::from_bytes_mod_order_wide(&wide)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn matching_passwords_derive_identical_key_and_sas() {
        let (owner, owner_msg) = PakeSession::start(PakeRole::Owner, "123-456-789", "ch1").unwrap();
        let (joiner, joiner_msg) =
            PakeSession::start(PakeRole::Joiner, "123-456-789", "ch1").unwrap();

        let owner_shared = owner.finish(&joiner_msg, "ch1").unwrap();
        let joiner_shared = joiner.finish(&owner_msg, "ch1").unwrap();
        assert_eq!(owner_shared.key(), joiner_shared.key());
        assert_eq!(owner_shared.sas(), joiner_shared.sas());
        assert_eq!(owner_shared.sas().len(), 6);
    }

    #[test]
    fn mismatched_passwords_derive_different_keys() {
        let (owner, owner_msg) = PakeSession::start(PakeRole::Owner, "111-222-333", "ch1").unwrap();
        let (joiner, joiner_msg) =
            PakeSession::start(PakeRole::Joiner, "999-888-777", "ch1").unwrap();

        let owner_shared = owner.finish(&joiner_msg, "ch1").unwrap();
        let joiner_shared = joiner.finish(&owner_msg, "ch1").unwrap();
        assert_ne!(owner_shared.key(), joiner_shared.key());
    }

    #[test]
    fn same_role_rejected() {
        let (a, _) = PakeSession::start(PakeRole::Owner, "secret", "ch1").unwrap();
        let (_, b_msg) = PakeSession::start(PakeRole::Owner, "secret", "ch1").unwrap();
        assert!(a.finish(&b_msg, "ch1").is_err());
    }
}
