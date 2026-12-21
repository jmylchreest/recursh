# Roadmap

For shipped features, see the [changelog](../CHANGELOG.md). Use synthetic history for the [acceptance cases](../docs/plan.md).

## Search and storage

- [ ] Compare a small in-memory index of recent commands with encrypted, seekable pages for older history. Measure startup without full journal replay.
- [ ] Test interrupted cache updates, lock, purge, revocation and key changes. Keep the journal authoritative.
- [ ] Test `recent_many` with overlapping timestamps, duplicates and deletes. Handle the 256-partition limit without dropping writers or limiting membership.
- [ ] Replace full shared reloads with verified incremental updates. Cancel superseded queries and recheck access before display.
- [ ] Compare literal, fuzzy and ranked matches with labelled fixtures. Share Unicode, tie and prefix cases with the Indicis Rust, Go and JavaScript readers.

## Shell experience

- [ ] Show execution counts, success rate, timing and origin in expanded search. Keep inline search compact.
- [ ] Test Ctrl-S for switching search modes, including terminal flow control. Explore Ctrl-Y for copy and Ctrl-X for a removal preview with confirmation.
- [ ] Measure input lighting over SSH and terminal multiplexers. Measure output costs before adding graphics protocols. Keep history and hostnames out of graphics payloads.
- [ ] Test interactive PowerShell editing and macOS Keychain sessions. CI checks PowerShell bindings, capture and suggestions on Linux.
- [ ] Add Windows credential storage, file locking, terminal support and release tests.

## Privacy, sync and recovery

- [ ] Feature [host pairing and history sync](../docs/sharing.md) in the installation and usage guides and on the website. Walk through fingerprint verification, approval and finding a sample command on a second host.
- [ ] Give worked examples for S3, Syncthing and rsync. Show how to transfer only the data directory in both directions. Explain what stays private on each host, how each host builds its own index and which metadata the transport can see.
- [ ] Report publication ranges, checkpoint age, local receipt time, gaps and clock skew separately.
- [ ] Test deletion markers against late arrivals and old snapshots. Exercise unauthorised deletion, interrupted rewrites and offline writers. Report outstanding revocations and recovery coverage.
- [ ] Test Syncthing, two-pass rsync, outages and fresh-machine restore with three writers.
- [ ] Test import replay, purge and recovery. Require explicit consent before any historical backfill.
- [ ] Evaluate offline Kingfisher screening, ignored commands and directories, hostname redaction and per-project sharing.
- [ ] Extend preferences for matching, retention and publication. Keep credentials out of config files.

## Performance

- [ ] Measure skipped captures under sustained contention at the one-second deadline.
- [ ] Extend the [100k and 1M trials](../docs/measurements.md) with distinct and repeated commands, rare matches, single characters and misses. Compare equivalent results with Atuin. Consider a 10M stress run.
- [ ] Record p50, p95 and p99 for unlock, first result, warm queries, prompt overhead, durable writes, replication and rebuilds. Track memory, disk and bandwidth. Initial goals at 100k are under 2 ms p95 prompt overhead and under 5 ms p95 warm search.

## Later experiments

- [ ] [Agent session search and cross-tool resume](agent-threads.md).
- [ ] Semantic and vector search after quality tests.
- [ ] Hosted sync, S3 and other object stores.
- [ ] Evaluate an opt-in search service only if benchmarks justify it. Keep it disabled by default. Review idle shutdown, lock, purge, revocation and access to decrypted history before implementing it.
- [ ] Native graphical applications.
