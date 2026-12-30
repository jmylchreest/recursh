# Storage formats and upgrades

## What ships now

The journal is authoritative for captured executions. The encrypted import file and optional restored records are separate local sources. A search index is reproducible from those sources and verified peer batches.

| Data | Current reader | Rule when changing it |
| --- | --- | --- |
| Local captures | identity-v1, head-v1 and offset-bound encrypted frames | Read existing v1 installations. Refuse unknown journal versions before appending. |
| Imported records | imports-v1 | Preserve source IDs and suppression entries through migration. Keep them outside publication. |
| Index | Binary v4 blocks in `timeline-v1` | Discard incompatible blocks and rebuild on demand. |
| Shared objects | Signed rosters, requests, batches, deletion markers and checkpoints | Validate against the original version and preserve writer identity. |
| Offline recovery | Recovery kit plus signed backup-v1, chunked backup-v2 or published batches | Keep an offline reader for every supported backup version. |

Backup v2 stores encrypted batches and a signed inventory. Restore checks every batch and verifies the complete inventory before publishing the restored file. Older binaries cannot read new snapshots.

An absent journal version on an older identity means v1. A guard in this release cannot make earlier binaries understand a future version. No incompatible journal migration runs today.

Cache blocks cover up to 4,096 frames or about 2 MiB of input. The cache authenticates the writer, starting offset, format tag and digest of the source frames. Blocks with fewer than 128 events remain in memory. Missing or unreadable blocks are rebuilt from authenticated journal records. A damaged journal still fails the read.

Local suggestions use separate encrypted command and timestamp indexes. Imported rows and prefix indexes use 4 MiB pages. Each page authenticates its position and source. An incomplete set falls back to the source data.

Binary v4 replaces each legacy block at the same path on the next successful cache write. The authentication tag distinguishes formats. Switching back to an older binary rebuilds the affected blocks again. No journal migration or second cache directory is required.

Each block contains an Indicis segment, a UTF-8 string dictionary and 43-byte rows. Opening a block validates the dictionary boundaries and row references and indexes execution IDs by writer. Text searches resolve metadata for result keys. Filters can read candidate metadata before repeated commands are collapsed. The picker still scans committed ciphertext and loads the packed blocks into memory. No search process stays alive after it exits.

Indicis 0.3 can [repack large groups of segments](https://github.com/jmylchreest/indicis/blob/44f2c5906d4dcba1202927a5b7e4077946684c6e/docs/segments.md#reopen-independent-blocks). Recursh opens at most 256 disjoint segments per group to reuse their indexes. Recent searches can skip groups whose newest execution is strictly older than the last result on a full page. Equal timestamps still require comparing writer and event IDs.

For local journals of at least 1 MiB, `recursh history` and noninteractive literal searches can load one candidate block at a time. Recursh still scans and hashes every committed frame. An encrypted `timeline.dir` binds each block's newest timestamp and trigram Bloom filter to the writer, committed length and source hashes. A negative filter result skips the block. Indicis checks positive matches and Recursh applies execution filters before collapsing duplicate commands.

An encrypted `timeline.fixed` caches the directory for all blocks except the last, plus sorted eight-byte fingerprints of execution IDs. When a capture changes only the last block, Recursh checks its IDs against those fingerprints. A possible overlap, missing cache or changed earlier block triggers full identity validation. Both files are disposable. Imported, restored and shared histories still use the full merge, as do the interactive picker and fuzzy ranking.

Prefix and fresh fuzzy searches can stream candidates from indexed groups while checking pending commands separately. Unindexed imports still use a row scan. Recursh keeps the merge in memory. Indicis deep pagination can write command text to temporary files, and the picker needs all eligible executions for frequency ranking.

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
