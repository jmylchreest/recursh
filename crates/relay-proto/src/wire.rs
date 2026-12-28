//! Length-prefixed JSON wire protocol messages shared by client and server.

use crate::{Error, PowAction, PowChallenge, PowSolution, Result, TopicId};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Maximum encoded control frame size (1 MiB).
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;

const fn default_max_joins() -> u32 {
    1
}

/// Maximum encrypted exchange object size (32 MiB, matching `recursh-store`).
pub const MAX_OBJECT_BYTES: usize = 32 * 1024 * 1024;

/// Observed or self-reported candidate address for direct peer connections.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerCandidate {
    /// Ephemeral peer session identifier (hex-encoded, not the owner fingerprint).
    pub peer_id: String,
    /// Socket address string (e.g. `203.0.113.5:51420`).
    pub addr: String,
    /// Optional local/LAN candidate addresses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lan_addrs: Vec<String>,
    /// Unix timestamp in seconds when this announcement expires.
    pub expires_at: u64,
}

/// Compact writer summary exchanged during peer reconciliation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SummaryEntry {
    /// 32-hex writer identifier.
    pub writer: String,
    /// Latest checkpoint revision observed for this writer.
    pub revision: u64,
    /// Content hash of the latest signed checkpoint.
    pub checkpoint_hash: String,
}

/// Messages sent from a Recursh client to `recursh-relay`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// Request the caller's observed external address (STUN-style reflection).
    Reflect,
    /// Request a proof-of-work challenge for an expensive operation.
    GetChallenge {
        /// Action the challenge will authorize.
        action: PowAction,
        /// Epoch bucket bound to the challenge.
        epoch_bucket: u64,
    },
    /// Announce presence in an opaque rotating topic bucket.
    Announce {
        /// Opaque daily topic ID.
        topic: TopicId,
        /// Ephemeral peer identifier.
        peer_id: String,
        /// Optional LAN candidates.
        #[serde(default)]
        lan_addrs: Vec<String>,
        /// Proof-of-work solution authorizing registration.
        pow: PowSolution,
    },
    /// Discover currently online peers in one or more topic buckets.
    Discover {
        /// Candidate topic IDs covering clock skew.
        topics: Vec<TopicId>,
    },
    /// Forward an opaque hole-punch signaling payload to a peer in the topic.
    Signal {
        /// Shared topic ID.
        topic: TopicId,
        /// Target peer identifier.
        target_peer_id: String,
        /// Opaque base64 payload.
        payload: String,
    },
    /// Open a blind relay session under `relay_id` and wait for a peer.
    RelayOpen {
        /// Random 128-bit relay session identifier (hex).
        relay_id: String,
    },
    /// Join a waiting blind relay session.
    RelayJoin {
        /// Random 128-bit relay session identifier (hex).
        relay_id: String,
    },
    /// Open a single-use or bounded multi-join pairing slot on the relay.
    PairCreate {
        /// Opaque 128-bit channel identifier (hex).
        channel_id: String,
        /// Requested TTL in seconds (clamped by server).
        ttl_secs: u64,
        /// Maximum number of independent join handshakes allowed (1..=16).
        #[serde(default = "default_max_joins")]
        max_joins: u32,
        /// Optional secret token enabling owner to accept subsequent joins on the same slot.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner_token: Option<String>,
        /// Proof-of-work solution authorizing slot creation.
        pow: PowSolution,
    },
    /// Accept the next waiting joiner on an existing multi-join pairing slot.
    PairAccept {
        /// Opaque 128-bit channel identifier (hex).
        channel_id: String,
        /// Secret owner token originally registered in `PairCreate`.
        owner_token: String,
    },
    /// Join an existing pairing slot.
    PairJoin {
        /// Opaque 128-bit channel identifier (hex).
        channel_id: String,
    },
    /// Upload an immutable encrypted object to the opt-in mailbox.
    MailboxPut {
        /// Opaque topic bucket.
        topic: TopicId,
        /// Expected lowercase hex SHA-256 hash of the decoded body.
        hash: String,
        /// Base64-encoded ciphertext bytes.
        body_b64: String,
        /// Proof-of-work solution authorizing storage.
        pow: PowSolution,
    },
    /// List object hashes currently retained in the mailbox for candidate topics.
    MailboxList {
        /// Candidate topic IDs.
        topics: Vec<TopicId>,
    },
    /// Fetch an object by `(topic, hash)` from the mailbox.
    MailboxGet {
        /// Opaque topic bucket.
        topic: TopicId,
        /// Lowercase hex SHA-256 hash.
        hash: String,
    },
}

/// Messages sent from `recursh-relay` to a client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    /// Generic success acknowledgement.
    Ok,
    /// Error response with a safe, non-sensitive message.
    Error {
        /// Human-readable reason.
        message: String,
    },
    /// Observed caller socket address.
    Reflected {
        /// External `ip:port` seen by the relay.
        addr: String,
    },
    /// Issued proof-of-work challenge.
    Challenge {
        /// Challenge to solve.
        challenge: PowChallenge,
    },
    /// Announcement accepted.
    Announced {
        /// Unix timestamp in seconds when the entry expires.
        expires_at: u64,
    },
    /// Online peers discovered across the requested topics.
    Peers {
        /// Active peer candidates.
        peers: Vec<PeerCandidate>,
    },
    /// Blind relay or pairing slot is ready for bidirectional byte streaming.
    Ready,
    /// Object hashes currently stored in the mailbox for the requested topics.
    MailboxObjects {
        /// List of `(topic, hash, size_bytes)` entries.
        objects: Vec<MailboxEntry>,
    },
    /// Returned encrypted object from the mailbox.
    MailboxData {
        /// Opaque topic bucket.
        topic: TopicId,
        /// Verified SHA-256 hex hash.
        hash: String,
        /// Base64-encoded ciphertext bytes.
        body_b64: String,
    },
}

/// Metadata entry returned by [`ClientMessage::MailboxList`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailboxEntry {
    /// Opaque topic bucket containing the object.
    pub topic: TopicId,
    /// Lowercase hex SHA-256 digest of the stored ciphertext.
    pub hash: String,
    /// Ciphertext size in bytes.
    pub size_bytes: usize,
}

/// Encode a message as a 4-byte big-endian length prefix followed by JSON bytes.
pub fn encode_frame<T: Serialize>(msg: &T) -> Result<Vec<u8>> {
    let payload = serde_json::to_vec(msg).map_err(|e| Error::Codec(e.to_string()))?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(Error::Frame("encoded frame exceeds maximum size"));
    }
    let len = u32::try_from(payload.len()).map_err(|_| Error::Frame("frame length overflow"))?;
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Decode a JSON payload of `payload` bytes previously stripped of its length header.
pub fn decode_frame<T: DeserializeOwned>(payload: &[u8]) -> Result<T> {
    if payload.len() > MAX_FRAME_BYTES {
        return Err(Error::Frame("frame exceeds maximum size"));
    }
    serde_json::from_slice(payload).map_err(|e| Error::Codec(e.to_string()))
}

/// Encode a message with an explicit maximum byte limit (used for mailbox object uploads).
pub fn encode_frame_with_limit<T: Serialize>(msg: &T, max_bytes: usize) -> Result<Vec<u8>> {
    let payload = serde_json::to_vec(msg).map_err(|e| Error::Codec(e.to_string()))?;
    if payload.len() > max_bytes {
        return Err(Error::Frame("encoded frame exceeds maximum size"));
    }
    let len = u32::try_from(payload.len()).map_err(|_| Error::Frame("frame length overflow"))?;
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Decode a message with an explicit maximum byte limit.
pub fn decode_frame_with_limit<T: DeserializeOwned>(payload: &[u8], max_bytes: usize) -> Result<T> {
    if payload.len() > max_bytes {
        return Err(Error::Frame("frame exceeds maximum size"));
    }
    serde_json::from_slice(payload).map_err(|e| Error::Codec(e.to_string()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_client_and_server_frames() {
        let msg = ClientMessage::Reflect;
        let framed = encode_frame(&msg).unwrap();
        let len = u32::from_be_bytes(framed[..4].try_into().unwrap()) as usize;
        assert_eq!(len, framed.len() - 4);
        let decoded: ClientMessage = decode_frame(&framed[4..]).unwrap();
        assert_eq!(decoded, msg);

        let reply = ServerMessage::Reflected {
            addr: "127.0.0.1:4433".into(),
        };
        let rframed = encode_frame(&reply).unwrap();
        let rdecoded: ServerMessage = decode_frame(&rframed[4..]).unwrap();
        assert_eq!(rdecoded, reply);
    }
}
