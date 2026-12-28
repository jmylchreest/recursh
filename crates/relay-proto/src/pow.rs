//! Stateless Hashcash-style proof-of-work challenges for open public relays.

use crate::{Error, Result, random_bytes};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Maximum accepted `PoW` difficulty in leading zero bits.
pub const MAX_DIFFICULTY_BITS: u8 = 32;

/// Action bound to a proof-of-work challenge so solutions cannot be reused
/// across different expensive operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowAction {
    /// Register an announcement in a topic bucket.
    Announce,
    /// Open a single-use pairing slot.
    PairCreate,
    /// Upload an encrypted object to the opt-in mailbox.
    MailboxPut,
}

impl PowAction {
    const fn tag(self) -> &'static [u8] {
        match self {
            Self::Announce => b"announce",
            Self::PairCreate => b"pair_create",
            Self::MailboxPut => b"mailbox_put",
        }
    }
}

/// Server-issued proof-of-work challenge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowChallenge {
    /// Action the solution authorizes.
    pub action: PowAction,
    /// Required number of leading zero bits in the SHA-256 digest.
    pub difficulty_bits: u8,
    /// Server-chosen random salt (hex-encoded, 16 bytes).
    pub server_salt: String,
    /// Epoch bucket in which this challenge is valid.
    pub epoch_bucket: u64,
    /// Unix expiration timestamp in seconds.
    pub expires_at: u64,
}

/// Client-computed solution to a [`PowChallenge`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowSolution {
    /// Challenge being answered.
    pub challenge: PowChallenge,
    /// Client-chosen nonce value that satisfies the difficulty target.
    pub nonce: u64,
}

impl PowChallenge {
    /// Build a fresh challenge for `action` expiring after `ttl_secs`.
    pub fn issue(
        action: PowAction,
        difficulty_bits: u8,
        epoch_bucket: u64,
        now_secs: u64,
        ttl_secs: u64,
    ) -> Result<Self> {
        let salt = random_bytes::<16>()?;
        Ok(Self {
            action,
            difficulty_bits: difficulty_bits.min(MAX_DIFFICULTY_BITS),
            server_salt: hex::encode(salt),
            epoch_bucket,
            expires_at: now_secs.saturating_add(ttl_secs),
        })
    }

    /// Compute the SHA-256 digest for a candidate `nonce`.
    #[must_use]
    pub fn digest_for(&self, nonce: u64) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(b"recursh-pow-v1");
        hasher.update(self.action.tag());
        hasher.update([self.difficulty_bits]);
        hasher.update(self.server_salt.as_bytes());
        hasher.update(self.epoch_bucket.to_le_bytes());
        hasher.update(self.expires_at.to_le_bytes());
        hasher.update(nonce.to_le_bytes());
        hasher.finalize().into()
    }

    /// Find a nonce satisfying this challenge.
    ///
    /// Returns an error if no solution is found within `max_attempts`.
    pub fn solve(&self, max_attempts: u64) -> Result<PowSolution> {
        for nonce in 0..max_attempts {
            let digest = self.digest_for(nonce);
            if has_leading_zero_bits(&digest, self.difficulty_bits) {
                return Ok(PowSolution {
                    challenge: self.clone(),
                    nonce,
                });
            }
        }
        Err(Error::Pow("exceeded proof-of-work search budget"))
    }
}

impl PowSolution {
    /// Verify action, expiration, minimum difficulty, and digest target.
    pub fn verify(&self, expected_action: PowAction, min_bits: u8, now_secs: u64) -> Result<()> {
        if self.challenge.action != expected_action {
            return Err(Error::Pow("action mismatch"));
        }
        if now_secs > self.challenge.expires_at {
            return Err(Error::Pow("challenge expired"));
        }
        if self.challenge.difficulty_bits < min_bits {
            return Err(Error::Pow("difficulty below requirement"));
        }
        if self.challenge.difficulty_bits > MAX_DIFFICULTY_BITS {
            return Err(Error::Pow("difficulty out of bounds"));
        }
        let digest = self.challenge.digest_for(self.nonce);
        if !has_leading_zero_bits(&digest, self.challenge.difficulty_bits) {
            return Err(Error::Pow("nonce does not satisfy target"));
        }
        Ok(())
    }
}

/// Count whether `digest` begins with at least `bits` zero bits.
#[must_use]
pub fn has_leading_zero_bits(digest: &[u8; 32], bits: u8) -> bool {
    let mut remaining = bits;
    for byte in digest {
        if remaining == 0 {
            return true;
        }
        if remaining >= 8 {
            if *byte != 0 {
                return false;
            }
            remaining -= 8;
        } else {
            let mask = 0xFFu8 << (8 - remaining);
            return (*byte & mask) == 0;
        }
    }
    remaining == 0
}

/// Scale difficulty linearly from `min_bits` to `max_bits` with `load_ratio` in `[0.0, 1.0]`.
#[must_use]
pub fn adaptive_difficulty(min_bits: u8, max_bits: u8, load_ratio: f64) -> u8 {
    let hi = max_bits.max(min_bits).min(MAX_DIFFICULTY_BITS);
    let clamped = load_ratio.clamp(0.0, 1.0);
    let span = f64::from(hi - min_bits);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let extra = (span * clamped).round() as u8;
    min_bits.saturating_add(extra).min(hi)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn solve_and_verify_pow() {
        let challenge = PowChallenge::issue(PowAction::Announce, 8, 123, 1000, 60).unwrap();
        let solution = challenge.solve(1_000_000).unwrap();
        assert!(solution.verify(PowAction::Announce, 8, 1010).is_ok());
        assert!(solution.verify(PowAction::MailboxPut, 8, 1010).is_err());
        assert!(solution.verify(PowAction::Announce, 12, 1010).is_err());
        assert!(solution.verify(PowAction::Announce, 8, 2000).is_err());
    }

    #[test]
    fn adaptive_difficulty_clamps() {
        assert_eq!(adaptive_difficulty(8, 20, -1.0), 8);
        assert_eq!(adaptive_difficulty(8, 20, 0.0), 8);
        assert_eq!(adaptive_difficulty(8, 20, 0.5), 14);
        assert_eq!(adaptive_difficulty(8, 20, 1.0), 20);
        assert_eq!(adaptive_difficulty(8, 20, 5.0), 20);
    }
}
