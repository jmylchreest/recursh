# Storage choices and delivery gates

## Scale assumptions

Optimise for 100k and 1M executions, with 10M as an optional stress test. Vary distinct command counts separately. Billion-record trials belong solely to the optional search-library performance work.

Keep immutable encrypted objects as the portable source. A local index may be dropped and rebuilt. Begin with a bounded recent window and lazy older blocks. Seal transport batches for latency and compact private searchable blocks for throughput independently. Benchmark batching many small transport objects into signed packs with preserved event IDs before very large deployments. A million tiny files can dominate enumeration.

| Candidate | Best fit | Decision gate |
| --- | --- | --- |
| Reverse scan of recent decrypted blocks | Cheap recent matches, reference semantics | Measure cold unlock, rare queries and misses |
| [redb](https://docs.rs/redb/latest/redb/) | Local transactional checkpoint catalogue, generation IDs, cursors | Compare against a small manifest. Measure allocated bytes, churn, crash recovery and write amplification. Never replicate the live database. |
| Time-partitioned sorted postings and compressed bitmaps | Strict newest-first retrieval with indexed rare fragments | Justify extra disk and build work by tail latency. Verify candidate text and short fragments. |
| [Tantivy](https://docs.rs/crate/tantivy/latest/source/ARCHITECTURE.md) | Mature segmented inverted-index baseline for large archives | Compare binary size, rebuild cost, encrypted storage integration and strict ordering. Keep optional. |

Partition by writer and time. Store event time bounds and compact summaries per block. Skip irrelevant blocks, intersect rare postings, verify original text, merge by time. Intern repeated command text within a protection group while preserving separate executions and deletions. Use bounded caches. Keep plaintext postings in memory only for the first trial. Persistent search data needs equivalent encryption, including tokens, snippets, paths and dictionaries. A local redb file may hold opaque checkpoints only until the confidentiality design is tested.

## Delivery sequence

1. **Semantics first.** Use a synthetic three-writer corpus and Indicis's reference matcher. Test concurrent commands, duplicate hostnames, renamed machines, out-of-order replication and deletes. Use no real history.
2. **Local vertical slice.** Zsh hook, filtered encrypted recording, crash recovery, recent search and Ctrl-R in an isolated shell. Gate on no shell breakage, no plaintext leakage and demonstrated recovery. Measure one-shot recording on Linux and macOS first. Benchmark an optional worker only if necessary.
3. **Two-device release candidate.** Explicit pairing, platform unlock adapters, locked state, signed batches, local directory transport, source controls, audit and purge. Compare Syncthing, two-pass rsync and restoring old snapshots. Verify offline recovery before migration.
4. **Scale trial.** Test 100k and 1M, then optionally 10M. Compare scan, redb-assisted catalogue, custom postings and Tantivy. Bound memory and measure time to first result, full rebuild and update cost.
5. **Optional extensions.** Bash, Fish and native PowerShell with PSReadLine, object-store adapters, approved historical backfill, compaction, Atuin import and an independent upstream matching proposal. Defer remote query servers and generic distributed databases.

## Acceptance cases

| Experiment | Required outcome |
| --- | --- |
| Replay A and B in opposite order with duplicates and a missing middle batch | Same results after healing. No duplicate IDs. Incomplete status before healing. |
| Send a suppression before its record, then replay an old backup | Suppressed event stays hidden. Unauthorised deletions are rejected. |
| Invite C and remove B | Verify intended future access and historical boundaries. Offline stale roster is flagged. |
| Two names for one writer, two writers named laptop, one future clock | Stable grouping, unambiguous selection and visible skew |
| Exclude newest host or filter on success | Latest remaining eligible execution wins, even after many duplicates |
| Kill concurrent writers during append, seal, rename and index rebuild | Recover acknowledged records or report explicit loss. No partial record accepted. |
| Locked key, hostile terminal text, oversized segment, scanner canary | No accidental execution, plaintext fallback, unbounded allocation or canary in reports |
| Restore on empty machine | Rebuild without original cache. Report the latest verifiable checkpoint and unavailable sources. |

## Measurement discipline

Compare identical eligibility, results and order. Separate fresh process, warm interactive, cold filesystem and unlock costs. Record p50/p95/p99 ingest and search, CPU, peak RSS, disk bytes per event, binary size, dependency count, files, sync bandwidth and time to visibility. Measure mixed real-world-like duplicates and high-cardinality inputs. Include no-match and one-character queries. Initial goals at 100k events are under 5 ms p95 warm search and under 2 ms p95 added prompt latency, with durability reported separately. No performance promises until measured.
