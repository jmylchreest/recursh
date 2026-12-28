//! Owner-signed relay lists and revocation handoff envelopes.

use crate::{Error, Result};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};

/// A single relay endpoint in priority order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayEndpoint {
    /// Endpoint URI, e.g. `quic://relay.example.org:4433` or `tls://relay.example.org:4434`.
    pub url: String,
    /// Optional SPKI SHA-256 certificate pin (`spki-sha256:<hex>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
}

impl RelayEndpoint {
    /// Validate scheme and optional pin format.
    pub fn validate(&self) -> Result<()> {
        let valid_scheme = self.url.starts_with("quic://") || self.url.starts_with("tls://");
        if !valid_scheme {
            return Err(Error::RelayList(
                "endpoint url must start with quic:// or tls://",
            ));
        }
        if let Some(pin) = &self.pin {
            let hex_part = pin
                .strip_prefix("spki-sha256:")
                .ok_or(Error::RelayList("pin must start with spki-sha256:"))?;
            if hex_part.len() != 64 || !hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Error::RelayList("pin must be 64 hex characters"));
            }
        }
        Ok(())
    }
}

/// Owner-managed list of relay endpoints and the active transport epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayList {
    /// Monotonic revision number for anti-rollback enforcement.
    pub revision: u64,
    /// Monotonic transport secret epoch (incremented on every revocation).
    pub transport_epoch: u64,
    /// Priority-ordered relay endpoints.
    pub relays: Vec<RelayEndpoint>,
}

impl RelayList {
    /// Validate every endpoint in the list.
    pub fn validate(&self) -> Result<()> {
        for endpoint in &self.relays {
            endpoint.validate()?;
        }
        Ok(())
    }
}

/// An owner-signed [`RelayList`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRelayList {
    /// Signed list body.
    pub body: RelayList,
    /// Hex-encoded Ed25519 signature over canonical JSON bytes of `body`.
    pub signature: String,
}

impl SignedRelayList {
    /// Sign a [`RelayList`] with the owner's Ed25519 signing key.
    pub fn sign(body: RelayList, owner_key: &SigningKey) -> Result<Self> {
        body.validate()?;
        let bytes = serde_json::to_vec(&body).map_err(|e| Error::Codec(e.to_string()))?;
        let signature = hex::encode(owner_key.sign(&bytes).to_bytes());
        Ok(Self { body, signature })
    }

    /// Verify signature and endpoint syntax against the owner's public key.
    pub fn verify(&self, owner_public: &[u8; 32]) -> Result<()> {
        self.body.validate()?;
        let bytes = serde_json::to_vec(&self.body).map_err(|e| Error::Codec(e.to_string()))?;
        let sig_bytes =
            hex::decode(&self.signature).map_err(|_| Error::Crypto("invalid signature hex"))?;
        let sig =
            Signature::from_slice(&sig_bytes).map_err(|_| Error::Crypto("invalid signature"))?;
        let key = VerifyingKey::from_bytes(owner_public)
            .map_err(|_| Error::Crypto("invalid public key"))?;
        key.verify_strict(&bytes, &sig)
            .map_err(|_| Error::Crypto("relay list signature verification failed"))
    }
}

/// A signed envelope posted to an old topic bucket when `transport_secret` rotates.
///
/// The `sealed_payload` field is encrypted with `age::pq` to remaining active
/// roster members only so revoked peers cannot read the new secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevocationHandoff {
    /// Previous transport epoch where this notice is published.
    pub from_epoch: u64,
    /// New transport epoch contained inside `sealed_payload`.
    pub to_epoch: u64,
    /// Base64-encoded `age::pq` ciphertext containing the new `TransportSecret`.
    pub sealed_payload: String,
    /// Owner Ed25519 signature over `(from_epoch, to_epoch, sealed_payload)`.
    pub signature: String,
}

impl RevocationHandoff {
    fn signable_bytes(from_epoch: u64, to_epoch: u64, sealed_payload: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(32 + sealed_payload.len());
        out.extend_from_slice(b"recursh-handoff-v1");
        out.extend_from_slice(&from_epoch.to_le_bytes());
        out.extend_from_slice(&to_epoch.to_le_bytes());
        out.extend_from_slice(sealed_payload.as_bytes());
        out
    }

    /// Sign a handoff notice with the owner's Ed25519 key.
    pub fn sign(
        from_epoch: u64,
        to_epoch: u64,
        sealed_payload: String,
        owner_key: &SigningKey,
    ) -> Result<Self> {
        if to_epoch <= from_epoch {
            return Err(Error::RelayList("handoff to_epoch must advance from_epoch"));
        }
        let msg = Self::signable_bytes(from_epoch, to_epoch, &sealed_payload);
        let signature = hex::encode(owner_key.sign(&msg).to_bytes());
        Ok(Self {
            from_epoch,
            to_epoch,
            sealed_payload,
            signature,
        })
    }

    /// Verify the owner's signature on this handoff notice.
    pub fn verify(&self, owner_public: &[u8; 32]) -> Result<()> {
        if self.to_epoch <= self.from_epoch {
            return Err(Error::RelayList("handoff to_epoch must advance from_epoch"));
        }
        let msg = Self::signable_bytes(self.from_epoch, self.to_epoch, &self.sealed_payload);
        let sig_bytes =
            hex::decode(&self.signature).map_err(|_| Error::Crypto("invalid signature hex"))?;
        let sig =
            Signature::from_slice(&sig_bytes).map_err(|_| Error::Crypto("invalid signature"))?;
        let key = VerifyingKey::from_bytes(owner_public)
            .map_err(|_| Error::Crypto("invalid public key"))?;
        key.verify_strict(&msg, &sig)
            .map_err(|_| Error::Crypto("handoff signature verification failed"))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::random_bytes;

    #[test]
    fn sign_and_verify_relay_list() {
        let key = SigningKey::from_bytes(&random_bytes::<32>().unwrap());
        let list = RelayList {
            revision: 1,
            transport_epoch: 0,
            relays: vec![RelayEndpoint {
                url: "quic://relay.example.org:4433".into(),
                pin: Some(format!("spki-sha256:{}", "aa".repeat(32))),
            }],
        };
        let signed = SignedRelayList::sign(list, &key).unwrap();
        assert!(signed.verify(&key.verifying_key().to_bytes()).is_ok());

        let wrong_key = SigningKey::from_bytes(&random_bytes::<32>().unwrap());
        assert!(
            signed
                .verify(&wrong_key.verifying_key().to_bytes())
                .is_err()
        );
    }

    #[test]
    fn sign_and_verify_handoff() {
        let key = SigningKey::from_bytes(&random_bytes::<32>().unwrap());
        let handoff = RevocationHandoff::sign(1, 2, "ciphertext".into(), &key).unwrap();
        assert!(handoff.verify(&key.verifying_key().to_bytes()).is_ok());
        assert!(RevocationHandoff::sign(2, 2, "ciphertext".into(), &key).is_err());
    }
}
