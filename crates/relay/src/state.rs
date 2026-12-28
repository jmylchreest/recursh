//! Synchronous domain state for `recursh-relay`: rate limiting, ephemeral
//! discovery/pairing registries, and the opt-in bounded mailbox cache.

use crate::Config;
use recursh_relay_proto::{
    PAIRING_TTL_SECS, PeerCandidate, PowAction, PowChallenge, PowSolution, TopicId,
    adaptive_difficulty, pairing::MAX_PAIRING_JOINS, wire::MailboxEntry,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Current Unix timestamp in seconds.
#[must_use]
pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Simple per-IP fixed-window rate limiter.
pub struct RateLimiter {
    limit_per_min: u32,
    windows: HashMap<IpAddr, (Instant, u32)>,
}

impl RateLimiter {
    /// Create a limiter permitting `limit_per_min` requests per IP per minute.
    #[must_use]
    pub fn new(limit_per_min: u32) -> Self {
        Self {
            limit_per_min: limit_per_min.max(1),
            windows: HashMap::new(),
        }
    }

    /// Record one request from `ip`, returning `true` if allowed.
    pub fn allow(&mut self, ip: IpAddr, now: Instant) -> bool {
        let entry = self.windows.entry(ip).or_insert((now, 0));
        if now.duration_since(entry.0) >= Duration::from_secs(60) {
            *entry = (now, 1);
            return true;
        }
        if entry.1 >= self.limit_per_min {
            return false;
        }
        entry.1 += 1;
        true
    }

    /// Drop stale IP buckets so memory stays bounded.
    pub fn prune(&mut self, now: Instant) {
        self.windows
            .retain(|_, (start, _)| now.duration_since(*start) < Duration::from_secs(120));
    }
}

/// Ephemeral single-use or bounded multi-join pairing slot metadata.
#[derive(Debug, Clone)]
pub struct PairingSlot {
    /// Expiration timestamp in Unix seconds.
    pub expires_at: u64,
    /// Number of failed join attempts so far.
    pub failures: u8,
    /// Number of joiners that have already claimed a seat.
    pub joins: u32,
    /// Maximum number of joiners permitted on this slot.
    pub max_joins: u32,
    /// Optional owner authorization token for accepting subsequent joins.
    pub owner_token: Option<String>,
}

/// Ephemeral discovery registry (zero persistent state).
pub struct LiveRegistry {
    announce_ttl: Duration,
    max_peers_per_topic: usize,
    topics: HashMap<TopicId, HashMap<String, PeerCandidate>>,
    pairing_slots: HashMap<String, PairingSlot>,
}

impl LiveRegistry {
    /// Create a new empty registry.
    #[must_use]
    pub fn new(announce_ttl: Duration, max_peers_per_topic: usize) -> Self {
        Self {
            announce_ttl,
            max_peers_per_topic: max_peers_per_topic.max(1),
            topics: HashMap::new(),
            pairing_slots: HashMap::new(),
        }
    }

    /// Register or refresh a peer announcement inside `topic`.
    pub fn announce(
        &mut self,
        topic: TopicId,
        peer_id: String,
        addr: String,
        lan_addrs: Vec<String>,
        now_secs: u64,
    ) -> u64 {
        let expires_at = now_secs.saturating_add(self.announce_ttl.as_secs());
        let bucket = self.topics.entry(topic).or_default();
        bucket.retain(|_, p| p.expires_at > now_secs);
        if bucket.len() >= self.max_peers_per_topic
            && !bucket.contains_key(&peer_id)
            && let Some(oldest_key) = bucket
                .iter()
                .min_by_key(|(_, p)| p.expires_at)
                .map(|(k, _)| k.clone())
        {
            bucket.remove(&oldest_key);
        }
        let bounded_lan = lan_addrs.into_iter().take(8).collect();
        bucket.insert(
            peer_id.clone(),
            PeerCandidate {
                peer_id,
                addr,
                lan_addrs: bounded_lan,
                expires_at,
            },
        );
        expires_at
    }

    /// Return all non-expired peer candidates across `topics`.
    pub fn discover(&mut self, topics: &[TopicId], now_secs: u64) -> Vec<PeerCandidate> {
        let mut out = Vec::new();
        for topic in topics {
            if let Some(bucket) = self.topics.get_mut(topic) {
                bucket.retain(|_, p| p.expires_at > now_secs);
                out.extend(bucket.values().cloned());
            }
        }
        out
    }

    /// Register a single-use or bounded multi-join pairing slot.
    pub fn create_pairing_slot(
        &mut self,
        channel_id: String,
        ttl_secs: u64,
        max_joins: u32,
        owner_token: Option<String>,
        now_secs: u64,
    ) -> bool {
        self.prune_expired(now_secs);
        if self.pairing_slots.contains_key(&channel_id) {
            return false;
        }
        let clamped_ttl = ttl_secs.clamp(30, PAIRING_TTL_SECS);
        let clamped_joins = max_joins.clamp(1, MAX_PAIRING_JOINS);
        self.pairing_slots.insert(
            channel_id,
            PairingSlot {
                expires_at: now_secs.saturating_add(clamped_ttl),
                failures: 0,
                joins: 0,
                max_joins: clamped_joins,
                owner_token,
            },
        );
        true
    }

    /// Check whether `owner_token` matches an active multi-join slot that still has seats left.
    #[must_use]
    pub fn can_accept_more(&self, channel_id: &str, owner_token: &str, now_secs: u64) -> bool {
        let Some(slot) = self.pairing_slots.get(channel_id) else {
            return false;
        };
        slot.expires_at > now_secs
            && slot.joins < slot.max_joins
            && slot.owner_token.as_deref() == Some(owner_token)
    }

    /// Attempt to claim a seat on an existing pairing slot.
    pub fn claim_pairing_slot(&mut self, channel_id: &str, now_secs: u64) -> bool {
        self.prune_expired(now_secs);
        let Some(slot) = self.pairing_slots.get_mut(channel_id) else {
            return false;
        };
        if slot.joins >= slot.max_joins || slot.failures >= 3 {
            slot.failures = slot.failures.saturating_add(1);
            return false;
        }
        slot.joins = slot.joins.saturating_add(1);
        true
    }

    /// Remove a pairing slot once exhausted or expired.
    pub fn remove_pairing_slot(&mut self, channel_id: &str) {
        self.pairing_slots.remove(channel_id);
    }

    /// Remaining seats on a pairing slot.
    #[must_use]
    pub fn remaining_joins(&self, channel_id: &str) -> u32 {
        self.pairing_slots
            .get(channel_id)
            .map_or(0, |s| s.max_joins.saturating_sub(s.joins))
    }

    /// Remove expired announcements and pairing slots.
    pub fn prune_expired(&mut self, now_secs: u64) {
        self.topics.retain(|_, bucket| {
            bucket.retain(|_, p| p.expires_at > now_secs);
            !bucket.is_empty()
        });
        self.pairing_slots
            .retain(|_, slot| slot.expires_at > now_secs && slot.failures < 3);
    }

    /// Total active peer announcements across all topics.
    #[must_use]
    pub fn total_peers(&self) -> usize {
        self.topics.values().map(HashMap::len).sum()
    }
}

/// Stored metadata for one mailbox blob.
#[derive(Debug, Clone)]
struct BlobMeta {
    topic: TopicId,
    hash: String,
    size_bytes: usize,
    created_at: u64,
}

/// Opt-in bounded content-addressed dead-drop mailbox.
///
/// Enforces SHA-256 verification on upload, TTL expiry, per-topic byte cap,
/// global byte cap, and oldest-first eviction. Exposes no delete endpoint.
pub struct MailboxStore {
    root: Option<PathBuf>,
    max_bytes: u64,
    topic_max_bytes: u64,
    ttl_secs: u64,
    total_bytes: u64,
    topic_bytes: HashMap<TopicId, u64>,
    blobs: HashMap<(TopicId, String), BlobMeta>,
    memory_data: HashMap<(TopicId, String), Vec<u8>>,
    order: VecDeque<(TopicId, String)>,
}

impl MailboxStore {
    /// Create a disk-backed mailbox store under `root`.
    pub fn open_disk(
        root: PathBuf,
        max_bytes: u64,
        topic_max_bytes: u64,
        ttl: Duration,
    ) -> std::io::Result<Self> {
        fs::create_dir_all(&root)?;
        Ok(Self {
            root: Some(root),
            max_bytes,
            topic_max_bytes,
            ttl_secs: ttl.as_secs(),
            total_bytes: 0,
            topic_bytes: HashMap::new(),
            blobs: HashMap::new(),
            memory_data: HashMap::new(),
            order: VecDeque::new(),
        })
    }

    /// Create an in-memory mailbox store (useful for testing).
    #[must_use]
    pub fn in_memory(max_bytes: u64, topic_max_bytes: u64, ttl: Duration) -> Self {
        Self {
            root: None,
            max_bytes,
            topic_max_bytes,
            ttl_secs: ttl.as_secs(),
            total_bytes: 0,
            topic_bytes: HashMap::new(),
            blobs: HashMap::new(),
            memory_data: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// Total bytes currently held across all topics.
    #[must_use]
    pub const fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// Current utilization ratio in `[0.0, 1.0]`.
    #[must_use]
    pub fn load_ratio(&self) -> f64 {
        if self.max_bytes == 0 {
            return 0.0;
        }
        #[allow(clippy::cast_precision_loss)]
        let ratio = (self.total_bytes as f64) / (self.max_bytes as f64);
        ratio.clamp(0.0, 1.0)
    }

    /// Store an encrypted blob after verifying `SHA-256(body) == expected_hash`.
    ///
    /// Returns the number of evicted blobs on success.
    pub fn put(
        &mut self,
        topic: TopicId,
        expected_hash: &str,
        body: &[u8],
        now_secs: u64,
    ) -> Result<u64, &'static str> {
        if expected_hash.len() != 64 || !expected_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid object hash");
        }
        let actual = hex::encode(Sha256::digest(body));
        if actual != expected_hash.to_ascii_lowercase() {
            return Err("object hash mismatch");
        }
        let size = body.len() as u64;
        if size > self.topic_max_bytes || size > self.max_bytes {
            return Err("object exceeds mailbox quota");
        }

        let mut evicted = self.prune_expired(now_secs);
        let key = (topic, actual.clone());
        if self.blobs.contains_key(&key) {
            return Ok(evicted);
        }

        while self.topic_bytes.get(&topic).copied().unwrap_or(0) + size > self.topic_max_bytes {
            if self.evict_oldest_in_topic(topic) {
                evicted += 1;
            } else {
                break;
            }
        }
        while self.total_bytes + size > self.max_bytes {
            if self.evict_oldest_global() {
                evicted += 1;
            } else {
                break;
            }
        }

        if let Some(root) = &self.root {
            let path = blob_path(root, topic, &actual);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|_| "mailbox directory write failed")?;
            }
            fs::write(&path, body).map_err(|_| "mailbox blob write failed")?;
        } else {
            self.memory_data.insert(key.clone(), body.to_vec());
        }

        self.total_bytes += size;
        *self.topic_bytes.entry(topic).or_insert(0) += size;
        self.blobs.insert(
            key.clone(),
            BlobMeta {
                topic,
                hash: actual,
                size_bytes: body.len(),
                created_at: now_secs,
            },
        );
        self.order.push_back(key);
        Ok(evicted)
    }

    /// List objects stored for any of the requested `topics`.
    pub fn list(&mut self, topics: &[TopicId], now_secs: u64) -> Vec<MailboxEntry> {
        let _ = self.prune_expired(now_secs);
        let mut out = Vec::new();
        for meta in self.blobs.values() {
            if topics.contains(&meta.topic) {
                out.push(MailboxEntry {
                    topic: meta.topic,
                    hash: meta.hash.clone(),
                    size_bytes: meta.size_bytes,
                });
            }
        }
        out
    }

    /// Retrieve an encrypted object by `(topic, hash)`.
    pub fn get(&mut self, topic: TopicId, hash: &str, now_secs: u64) -> Option<Vec<u8>> {
        let _ = self.prune_expired(now_secs);
        let key = (topic, hash.to_ascii_lowercase());
        let meta = self.blobs.get(&key)?;
        if let Some(root) = &self.root {
            fs::read(blob_path(root, meta.topic, &meta.hash)).ok()
        } else {
            self.memory_data.get(&key).cloned()
        }
    }

    /// Evict expired blobs according to `ttl_secs`.
    pub fn prune_expired(&mut self, now_secs: u64) -> u64 {
        let mut evicted = 0;
        while let Some(front) = self.order.front().cloned() {
            let expired = self
                .blobs
                .get(&front)
                .is_none_or(|m| now_secs.saturating_sub(m.created_at) >= self.ttl_secs);
            if !expired {
                break;
            }
            self.order.pop_front();
            if self.remove_blob(&front) {
                evicted += 1;
            }
        }
        evicted
    }

    fn evict_oldest_global(&mut self) -> bool {
        while let Some(key) = self.order.pop_front() {
            if self.remove_blob(&key) {
                return true;
            }
        }
        false
    }

    fn evict_oldest_in_topic(&mut self, topic: TopicId) -> bool {
        let pos = self.order.iter().position(|(t, _)| *t == topic);
        if let Some(idx) = pos
            && let Some(key) = self.order.remove(idx)
        {
            return self.remove_blob(&key);
        }
        false
    }

    fn remove_blob(&mut self, key: &(TopicId, String)) -> bool {
        let Some(meta) = self.blobs.remove(key) else {
            return false;
        };
        let size = meta.size_bytes as u64;
        self.total_bytes = self.total_bytes.saturating_sub(size);
        if let Some(tb) = self.topic_bytes.get_mut(&meta.topic) {
            *tb = tb.saturating_sub(size);
            if *tb == 0 {
                self.topic_bytes.remove(&meta.topic);
            }
        }
        if let Some(root) = &self.root {
            let _ = fs::remove_file(blob_path(root, meta.topic, &meta.hash));
        } else {
            self.memory_data.remove(key);
        }
        true
    }
}

fn blob_path(root: &Path, topic: TopicId, hash: &str) -> PathBuf {
    root.join(topic.to_hex()).join(hash)
}

/// Issue a `PoW` challenge scaled by current server load.
pub fn issue_challenge(
    config: &Config,
    action: PowAction,
    epoch_bucket: u64,
    load_ratio: f64,
    now_secs: u64,
) -> recursh_relay_proto::Result<PowChallenge> {
    let bits = adaptive_difficulty(config.pow_min_bits, config.pow_max_bits, load_ratio);
    PowChallenge::issue(action, bits, epoch_bucket, now_secs, 120)
}

/// Verify a `PoW` solution against minimum configured difficulty.
pub fn verify_pow(
    config: &Config,
    solution: &PowSolution,
    action: PowAction,
    now_secs: u64,
) -> recursh_relay_proto::Result<()> {
    solution.verify(action, config.pow_min_bits, now_secs)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use recursh_relay_proto::TransportSecret;

    #[test]
    fn mailbox_verifies_hash_and_evicts_oldest() {
        let secret = TransportSecret::from_bytes([9u8; 32]);
        let topic = secret.current_topic(1000).unwrap();
        let mut store = MailboxStore::in_memory(10, 10, Duration::from_secs(60));

        let b1 = b"12345";
        let h1 = hex::encode(Sha256::digest(b1));
        assert_eq!(store.put(topic, &h1, b1, 1000).unwrap(), 0);
        // Hash mismatch rejected.
        assert!(store.put(topic, &h1, b"wrong", 1001).is_err());

        let b2 = b"678901";
        let h2 = hex::encode(Sha256::digest(b2));
        // Triggers oldest-first eviction of b1 so total stays <= 10 bytes.
        assert_eq!(store.put(topic, &h2, b2, 1002).unwrap(), 1);
        assert!(store.get(topic, &h1, 1003).is_none());
        assert_eq!(store.get(topic, &h2, 1003).as_deref(), Some(b2.as_slice()));
    }

    #[test]
    fn pairing_slot_is_single_use() {
        let mut reg = LiveRegistry::new(Duration::from_secs(60), 8);
        assert!(reg.create_pairing_slot("chan1".into(), 300, 1, None, 100));
        assert!(!reg.create_pairing_slot("chan1".into(), 300, 1, None, 101));
        assert!(reg.claim_pairing_slot("chan1", 102));
        assert!(!reg.claim_pairing_slot("chan1", 103));
    }

    #[test]
    fn pairing_slot_supports_bounded_multi_join() {
        let mut reg = LiveRegistry::new(Duration::from_secs(60), 8);
        assert!(reg.create_pairing_slot("fleet".into(), 300, 4, Some("tok".into()), 100));
        assert!(reg.can_accept_more("fleet", "tok", 101));
        assert!(!reg.can_accept_more("fleet", "wrong", 101));
        for i in 0..4 {
            assert!(reg.claim_pairing_slot("fleet", 102 + i));
        }
        assert!(!reg.claim_pairing_slot("fleet", 110));
        assert!(!reg.can_accept_more("fleet", "tok", 110));
    }
}
