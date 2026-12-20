# Replication and search contract

## Identity and layout

Generate a signing identity locally at first enrolment. Its public-key fingerprint names the writer. Generate a separate recipient key for decryption. Keep private keys, allocator state and aliases out of the shared folder. A new install gets a new identity even on the same host. Pair by verifying the full fingerprint out of band. A hostname grants no privileges.

Store the observed hostname inside every encrypted execution, with optional redaction before capture. An encrypted dictionary may compress repeated values. Display a friendly local alias, observed name and short disambiguating ID. Group the host inventory by writer, showing current and past names, first and last execution, latest verified checkpoint, missing ranges, trust and inclusion. A separate names view counts distinct observed names and lists all corresponding writers. Renames preserve identity. Two machines named build remain distinct.

Proposed logical layout. Private state and cache live outside the data root. The entire data root maps to shared/ below, with opaque file identifiers and no plaintext hostnames or commands in shared paths:

```text
private/identity-reference
private/sequence-state
private/active/
cache/<writer>/
shared/v1/<writer>/<epoch>/<unique-object>.segment
shared/v1/<writer>/<epoch>/<unique-object>.checkpoint
```

Use a single local writer or an interprocess lock. Allocate monotonic per-epoch sequence numbers durably, identify events by writer, random epoch and sequence, and preserve event identity across repacks. Start a fresh epoch after a restore or uncertain counter state. Never clone a writable identity. Quarantine divergent signed records at an identical ID and re-enrol a cloned device. A retry must reuse the published bytes or an explicitly identified replacement.

## Publishing and receiving

1. Filter before persistence. Stage recoverable encrypted records outside the watched tree. Record completion at the prompt using a per-command ID. Define unfinished commands as unknown after a crash, never successful by default.
2. Batch by time and size. Test a 60-second maximum delay while a publisher is running and a 1 MiB target. Flush on clean exit. Without a running timer or hook, report pending work. Do not create an empty object every minute.
3. Seal and authenticate each immutable object. Stage on the same filesystem, sync the file, atomically rename and sync the directory. Publish immutable signed checkpoints describing the sealed batch inventory and previous checkpoint. Readers tolerate any arrival order. No shared mutable HEAD.
4. Verify writer authorisation, signature, sizes and format before accepting content. Bound decompression and record counts. Ignore partial files and links. Deduplicate by stable event identity. Apply deletions before exposing additions. Preserve the last complete view if incoming data is incomplete, subject to security exclusions.
5. Detect gaps using checkpoint coverage, retain the highest verified state privately and flag rollbacks. A newly restored device cannot prove it has the latest checkpoint without a trusted peer or external reference. A malicious transport can hide or delete data. Keep separate backups.
6. Rebuild a private search view per writer from verified events. Do not share live index files. Optional sealed index sidecars would need matching format, analyser, source digest, encryption and policy checks. Ignore incompatible sidecars and rebuild.

## Transport contract

| Mechanism | How it fits | Important limit |
| --- | --- | --- |
| [Syncthing](https://docs.syncthing.net/users/syncing.html) | Share the immutable tree. An always-on storage peer can bridge devices that never overlap. | It propagates deletions and conflict copies. It cannot merge records or provide independent backup. |
| [rsync](https://rsync.samba.org/ftp/rsync/rsync.html) over SSH | Push only the local writer subtree to a hub, then pull other writers into staging and validate. Restrict write permissions per writer. | Two scheduled copies give eventual exchange. Avoid mirror deletion, in-place updates and blind overwrites. Compare collisions by digest. |
| Object storage or WebDAV | Put unique objects once, enumerate missing objects, fetch and verify. Retry incomplete listings. | Measure listing costs, latency, stale checkpoints and permissions. |
| Backup client | Archive sealed objects. Restore or mount snapshots into a separate import directory and replay idempotently. | Upload alone is one-way. Convergence requires discovery and retrieval of every participating writer's updates. |

One-way export, read-only import and full participation are separate modes. One transport per folder initially. Do not infer that disappearance means deletion. Only authorised history events can remove a result.

## Policy and freshness

Independent switches control capture, publication, authorised recipients, trusted writers, ingestion, indexing and default search inclusion. New peers are pending until approved. A per-query opt-in may include an approved but default-hidden host. It must never override a denied peer, locked key, excluded workspace or deletion. Disabling publication affects future writes. Historical backfill requires separate consent. Removing trust evicts cached results.

Local-only is the initial default. Users may choose all approved writers, an allowlist or a workspace group. Enforce exclusions before ranking. Resolve ambiguous aliases explicitly. Keep local-only events out of shared sequence ranges.

- **Execution age** uses the recorded event time. A seven-day query filters commands.
- **Source freshness** uses the latest fully received, verified writer checkpoint and its signed issue time. Show local receipt time and last successful transport check separately. Restoring an old snapshot today does not make it current.
- **Completeness** means all objects through that checkpoint are verified. A newer checkpoint with holes marks the source incomplete. Report gaps and clock skew. Treat implausibly future checkpoints as unknown, never fresh.
- **Idle writers** can optionally emit low-rate signed heartbeats covering their latest checkpoint. Without one, freshness can become unknown even when all data is present. No offline protocol proves a peer has no unpublished commands.
- Default shared search includes stale verified data with a status badge. A maximum lag excludes stale or unknown writers with an explicit partial-results notice. Strict mode fails if any selected writer is locked, incomplete or outside the bound. Fail closed on known outstanding suppression data.

## Merge algorithm

For each permitted writer expose a lazy iterator ordered by execution time descending, then writer, epoch and sequence as stable tie-breakers. Apply permissions, deletion, time, host, shell family, shell executable, exit, workspace and fragment filters before deduplication. Merge sorted streams with a heap, emit the first occurrence of each exact command byte string and fetch more until K distinct matches or exhaustion. Never truncate each stream to K raw entries. Include source and event ID in each result. Offer an all-executions view.

This costs O(M log W) merge work for M candidates visited across W active streams, plus matching and deduplication. Clock drift limits the accuracy of the chronology. Imported time never substitutes for execution time. Global relevance needs common term statistics or explicit rank fusion. Per-writer BM25 scores are not directly comparable.
