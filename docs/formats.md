# Storage formats and upgrades

## What ships now

The journal is authoritative for captured executions. The encrypted import file and optional restored records are separate local sources. A search index is reproducible from those sources and verified peer batches.

| Data | Current reader | Rule when changing it |
| --- | --- | --- |
| Local captures | identity-v1, head-v1 and offset-bound encrypted frames | Read existing v1 installations. Refuse unknown journal versions before appending. |
| Imported records | imports-v1 | Preserve source IDs and suppression entries through migration. Keep them outside publication. |
| Index | timeline-v1 under the cache root | Discard incompatible blocks and rebuild on demand. |
| Shared objects | Signed rosters, requests, batches, deletion markers and checkpoints | Validate against the original version and preserve writer identity. |
| Offline recovery | Recovery kit plus signed backup-v1 or published batches | Keep an offline reader for every supported backup version. |

An absent journal version on an older identity means v1. A guard in this release cannot make earlier binaries understand a future version. No incompatible journal migration runs today.

Cache blocks cover up to 4,096 frames or about 2 MiB of input. The cache authenticates the writer, starting offset, format tag and digest of the source frames. Blocks with fewer than 128 events remain in memory. A different format should use a new cache directory and authentication tag. Missing, invalid or unreadable cache data triggers reindexing from authenticated source records. A damaged journal still fails the read. The current loader scans the committed ciphertext and materialises events in memory on every open. It does not yet provide lazy paging.

## Journal writes

Each frame contains a length, random nonce and AES-256-GCM ciphertext bound to its offset. A writer takes a bounded lock, rechecks the installation and lock generation, syncs the frame, then replaces and syncs the authenticated commit offset.

Readers ignore bytes past the committed offset. The next append truncates that tail. Missing committed bytes or authentication failures stop the read.

## Before a new journal writer ships

1. Add readers and fixtures first. Exercise old files, incomplete tails, corrupt versions, interrupted upgrades and restores without a cache.
2. Verify available space and a restorable backup. Stop concurrent capture and publication with the same lock ordering used by exchange operations. Pin the committed head and access generation.
3. Build a new encrypted generation beside the old one. Never reuse offset-bound ciphertext at another offset. Preserve writer and execution IDs, timestamps, private imports, deletions, trust state and publication boundaries. Translate byte cursors through stable event boundaries so previously private commands cannot become eligible.
4. Reopen and compare counts, ordering, filters, deduplication and recovery. Sync files and directories, then atomically switch the active generation. Use a distinct layout so older binaries cannot append to obsolete files. A crash before the switch leaves v1 authoritative.
5. Validate after restart. Permit rollback only before accepting new writes or after explicitly migrating those writes back. Retire old generations deliberately and account for copies containing deleted records.

## Mixed-device upgrades

Readers should understand both wire versions before any writer starts publishing the new one. Bind format and capability declarations to signed messages. Keep the old writer until all active recipients support the transition or the owner explicitly changes membership. Never silently skip unknown versions or reinterpret missing objects as deletions. Keep offline recovery compatibility independent of the search cache.
