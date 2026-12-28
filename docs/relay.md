# Relay and discovery service design

This document specifies an optional, self-hostable or public relay and discovery service (`recursh-relay`) for Recursh. It lets paired installations discover each other, establish direct peer-to-peer connections, fall back to blind relaying, and optionally exchange bounded encrypted catch-up data when peers are not online together.

The service is completely untrusted and requires no user accounts. All authentication, encryption, membership, and rollback protection remain in the Recursh client, reusing the existing exchange objects documented in [sharing.md](sharing.md) and implemented in `crates/store/src/exchange.rs`.

## Goals and non-goals

Goals:
- Keep the server minimal and stateless by default, with an opt-in bounded dead-drop mailbox for offline catch-up.
- Support open, anonymous public hosting with concrete abuse controls.
- Allow users to multi-home across multiple servers and migrate between them without re-pairing.
- Scale cleanly to many machines and many shell sessions per machine.
- Replace slow file-based fingerprint exchange with a short-lived, PAKE-protected pairing flow inspired by OpenCode's pairing UX and Syncthing's untrusted relay topology.

Non-goals:
- Server-to-server federation. Client-side multi-homing avoids server gossip, reduces metadata correlation, and removes operational coupling.
- Storing plaintext history or acting as a permanent archive.
- Replacing Syncthing, rsync, or S3. The directory exchange remains supported and interoperable.
- Running a sync connection per shell session. Transport stays per installation.

## Architecture overview

One binary (`recursh-relay`) supports two modes controlled by configuration flags:

1. **Live mode (default, zero persistent state):** Provides STUN-style address reflection, ephemeral peer rendezvous, UDP hole-punch coordination, and blind byte relaying when direct peer-to-peer connections fail.
2. **Mailbox mode (opt-in):** Adds a bounded, TTL-limited dead-drop cache of content-addressed encrypted objects so devices that are rarely online at the same time can still catch up.

```mermaid
flowchart LR
    subgraph MachineA["Machine A (1 sync endpoint)"]
        ShellA["Shell hooks (many sessions)"]
        StoreA["Local encrypted state"]
        AgentA["Sync client / agent"]
        ShellA --> StoreA --> AgentA
    end

    subgraph MachineB["Machine B (1 sync endpoint)"]
        ShellB["Shell hooks (many sessions)"]
        StoreB["Local encrypted state"]
        AgentB["Sync client / agent"]
        ShellB --> StoreB --> AgentB
    end

    Relay["recursh-relay (untrusted)\nDiscovery, signaling, blind relay,\noptional bounded mailbox"]

    AgentA <-->|"Direct QUIC (preferred)"| AgentB
    AgentA <-->|"QUIC / TLS-TCP fallback"| Relay
    AgentB <-->|"QUIC / TLS-TCP fallback"| Relay
```

## Trust model and threats

A public `recursh-relay` instance is treated as fully hostile. It may inspect, delay, reorder, drop, replay, or fabricate anything it touches.

| Threat | Mitigation |
| --- | --- |
| Server reads history or rosters | Exchange objects remain `age::pq` sealed for active roster members plus optional offline recovery keys. |
| Server forges or rolls back history | Clients keep existing Ed25519 signature verification, content hashing, and monotonic checkpoint anti-rollback checks. |
| Server runs MITM during pairing | Pairing uses a PAKE handshake (SPAKE2) keyed by a short-lived one-time code. |
| Server correlates a group across days | Clients never send owner fingerprints. They announce under daily rotating topic IDs derived from a group `transport_secret`. |
| Revoked peer tracks ongoing traffic | Owner rotates `transport_secret` on every revocation and seals the handoff only for remaining active members. |
| Storage exhaustion on open mailbox | Uploads require proof of work, per-IP and global rate limits, per-topic byte caps, strict TTL, and oldest-first eviction. |
| Bandwidth exhaustion on open relay | Per-session byte quotas, idle timeouts, concurrent-connection caps per IP, and proof of work for new registrations. |
| Malicious delete of mailbox blobs | No unauthenticated delete endpoint exists. Objects expire automatically under TTL and cap pressure. |
| Content poisoning under a known hash | Mailbox verifies `SHA-256(body) == object_hash` on upload before accepting or storing bytes. |
| Metadata leakage (IPs, timing, sizes) | Inherent to network transport. Documented for users, with optional size-bucket padding for small metadata objects and no IP-to-topic logging on the server. |

### Logging policy

Public instances should log only aggregate counters: active connections, bytes relayed, storage bytes used, evictions, and rate-limit or proof-of-work rejections. They must never log client IP addresses paired with topic IDs or peer identities.

## Identity, topics, and migration

Group identity stays anchored in the owner's Ed25519 signing key and `age::pq` recipient key. Server URLs are never part of a device fingerprint or trust anchor.

### Multiple owners and offline recovery takeover

To avoid turning the original owner machine into a single point of failure while keeping existing filenames and batch hashes stable, `Roster` retains the immutable `owner` fingerprint as the group ID and adds three optional fields:

- `extra_owners`: fingerprints of promoted active co-owners that share full approval, revocation, promotion, and demotion authority.
- `recovery_owner`: optional offline Ed25519 public key authorised to sign a roster revision reclaiming co-owner authority on a surviving active member if every owner machine is lost.
- `meta_rev`: monotonic counter incremented when `extra_owners` or `recovery_owner` changes.

When verifying each new roster revision, clients accept a signature from any active owner in the previous revision, or from `recovery_owner` when present.

### Group transport secret and rotating topics

Each group holds a random 256-bit `transport_secret` shared among active members during pairing. Clients never send this secret or the owner fingerprint to any server.

To register or poll on a relay, a client computes a rotating opaque topic ID:

```text
epoch_bucket = floor(unix_seconds / 86400)
topic_id     = HMAC-SHA256(key = transport_secret, msg = "recursh-topic-v1" || epoch_bucket_le64)
```

Clients announce on the current `epoch_bucket` and also check `epoch_bucket - 1` (and briefly `epoch_bucket + 1` near UTC midnight) to tolerate clock skew.

### Owner-signed relay list (multi-homing and migration)

The owner publishes a small signed document listing the group's transport endpoints in priority order:

```json
{
  "revision": 3,
  "transport_epoch": 2,
  "relays": [
    { "url": "quic://relay.example.org:4433", "pin": "spki-sha256:..." },
    { "url": "quic://public.recursh.example:4433" }
  ]
}
```

- `pin` is optional and recommended for self-hosted servers using self-signed certificates.
- **Planned migration without re-pairing:** The owner adds the new server URL and signs a new revision. Members receive it through an existing server (or file sync), start announcing on both servers, and the owner later removes the old server.
- **Emergency migration if a server disappears:** Any member can pass `recursh sync --server URL` (or update local config). Because trust comes from the owner-signed roster and `transport_secret`, no re-pairing is needed.

### Revocation and transport rotation

When the owner revokes a device:

1. The owner increments `transport_epoch` and generates a fresh random `transport_secret`.
2. The owner publishes the updated `Roster` and seals a small **handoff notice** containing the new `(transport_epoch, transport_secret)` to the `age::pq` recipients of remaining active members only (excluding the revoked device).
3. The owner posts the handoff notice to the **old** topic bucket (both live peers and the mailbox if enabled).
4. Online legitimate members decrypt the handoff and immediately move to the new topic buckets.
5. Offline legitimate members check their last known topic bucket when they reconnect, decrypt the handoff, and jump forward. A revoked peer cannot decrypt the handoff and is isolated from future rendezvous traffic.

## Pairing flow

Pairing borrows the short-lived, terminal-friendly UX of OpenCode (`pair` printing a copyable URI and UTF-8 QR code) while keeping mutual cryptographic authentication over an untrusted server.

```mermaid
sequenceDiagram
    participant Owner as Owner CLI
    participant Relay as recursh-relay (untrusted)
    participant Joiner as Joining CLI

    Owner->>Owner: Generate channel_id and short_secret (5m TTL)
    Owner->>Relay: Open single-use pairing slot (with PoW)
    Owner-->>Joiner: Display URI, short code, and terminal QR code
    Joiner->>Relay: Connect to channel_id
    Owner->>Joiner: PAKE (SPAKE2) round 1 via relay
    Joiner->>Owner: PAKE (SPAKE2) round 2 via relay
    Note over Owner,Joiner: Both derive shared session key; server cannot MITM
    Owner->>Joiner: Encrypted Public identity, transport_secret, signed relay list
    Joiner->>Owner: Encrypted Public identity
    Note over Owner,Joiner: Optional visual SAS verification
    Owner->>Owner: Sign updated Roster locally
    Owner->>Joiner: Send signed Roster
```

Rules for pairing slots:
- Single-use with a default 5-minute TTL.
- Bounded to a small number of failed handshake attempts (for example 3) before closing.
- Requires a proof-of-work solution to open on an open public server.
- Never grants a reusable server token or cookie; once pairing ends, the slot is discarded.

## Transport and N+1 peer sync

### Transport stack

- **Primary:** QUIC over UDP with mutual TLS using raw Ed25519 public keys (or self-signed certificates bound to the peer's Ed25519 signing key).
- **Fallback transport:** TLS over TCP (or WebSocket over TLS) for restrictive networks where UDP is blocked.
- **NAT traversal:** The relay reflects each peer's observed external address (STUN-style) and coordinates simultaneous UDP hole-punch attempts. If direct connection fails within a short timeout (for example 2 seconds), both peers stream the already-encrypted QUIC session through the blind relay.

### Mesh scaling and shell sessions

- **One endpoint per installation:** Shell hooks continue writing to local encrypted state as before. Only one sync command or optional background agent per installation connects to the network.
- **Reconciliation by summary vector:** When two peers meet, they exchange a compact list of `{writer_id: (checkpoint_rev, checkpoint_hash)}`. For a typical group this is a few hundred bytes. Peers request only missing object hashes.
- **Bounded fanout with gossip:** Each installation caps concurrent direct peer connections (for example 4 to 6). Because every batch is immutable, signed by its original writer, and sealed for the group, any member can serve any other writer's objects.

### Bounded dead-drop mailbox and hydration

Mailbox mode is strictly a temporary catch-up buffer, not a permanent store.

- Keys are `(topic_id, sha256_hash)` with immutable ciphertext bodies up to `MAX_OBJECT` (32 MiB, matching `exchange.rs`, with normal sync batches well under 1 MiB).
- Clients wrap each exchange file in a `MailboxEnvelope` and encrypt it with AES-256-GCM using a key derived from `transport_secret` (`SHA-256("recursh-mailbox-key-v1" || transport_secret)`) before upload, so filenames, owner fingerprints, rosters, and checkpoints are never readable on the relay's disk.
- Public servers enforce configurable defaults such as:
  - Maximum object retention TTL (for example 14 days).
  - Per-topic byte cap (for example 32 MiB) with oldest-first eviction.
  - Global disk budget with oldest-first eviction across topics.
- If a device is uninstalled without being formally revoked, its mailbox entries simply expire or evict under the cap.
- **Hydration:** When a new or long-offline installation comes online, it pulls whatever recent objects remain in the dead-drop, then fetches any older missing batch hashes from online peers.

## Proof of work and open-server limits

Because public servers require no accounts, expensive operations require a stateless Hashcash-style proof-of-work challenge bound to `(client_nonce, server_salt, action, epoch_bucket)`:

- Required for: creating pairing slots, registering a new topic announcement, and uploading mailbox objects.
- Target difficulty is adaptive under load: trivial when the server is idle (tens of milliseconds on a laptop CPU) and raised automatically as queue depth, bandwidth, or disk pressure climbs.
- Paired with per-IP token buckets, per-session relay byte limits, and idle connection timeouts.

## Crate layout

Following the existing Cargo workspace structure under `crates/`:

- `crates/relay-proto`: Small library crate with zero shell, UI, or local-storage dependencies. Defines wire framing, `TopicId` epoch derivation, proof-of-work challenge/verification, PAKE pairing messages, and the signed relay list schema.
- `crates/relay`: Standalone server binary (`recursh-relay`), published independently to crates.io and container registries. Depends only on `relay-proto`, `tokio`, QUIC/TLS crates, `tracing`, and error/config helpers.
- `crates/store` and `crates/cli`: Gain an optional feature-gated network sync client module so users who rely solely on local mode, Syncthing, or rsync do not pull in networking dependencies.

Implementation follows workspace conventions: Tokio for async I/O boundaries, synchronous domain logic for protocol state machines and verification, `thiserror` in libraries, `anyhow` in binaries, `tracing` for structured metrics/logs, and no `unwrap()` in production paths.

## Implementation phases

1. **Protocol crate (`crates/relay-proto`):** Topic derivation, signed relay list, PoW challenge/solution, wire message framing, and unit/property tests.
2. **Stateless live server (`crates/relay`):** QUIC listener, address reflection, topic rendezvous, blind relay fallback, rate limits, and adaptive PoW.
3. **Pairing flow:** Ephemeral pairing slots, SPAKE2 handshake, terminal URI/QR output in `recursh devices pair`, and handoff into existing `Roster` signing.
4. **Object reconciliation and gossip:** Summary vector exchange, missing-hash fetch, bounded peer fanout, and `recursh sync` integration.
5. **Opt-in mailbox mode:** Content-addressed disk cache with SHA-256 verification, TTL, per-topic cap, global cap, eviction, and revocation handoff notices.
6. **Fallback transport and optional agent:** TLS/TCP fallback for UDP-blocked networks and an optional lightweight background agent that syncs ciphertext without unlocking local history.
