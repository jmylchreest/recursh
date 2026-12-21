# Recursh delivery checklist

Use [the acceptance cases](../docs/plan.md) and synthetic data for development. Keep publication opt-in even when search defaults to global.

## 1. Indicis integration

- [x] Update the Rust crate and lockfile to Indicis 0.0.1. Run release tests against the sibling repository.
- [x] Confirm the pinned commit is available to public builds.
- [ ] Keep the embedded Rust library as the Recursh engine. Follow the native Go and JavaScript readers on the Indicis side. Test equivalent features with shared synthetic vectors for Unicode, ties and prefix handling. Distinguish static Colophon v1 ranking from newest-first shell history. Never publish a static site index of private history.
- [ ] Keep application policy, key custody, visibility and shell rendering in Recursh. Compare literal, optional fuzzy and ranked results against labelled fixtures before changing modes.

## 2. Search storage

- [x] Index new local commits incrementally in an open picker.
- [x] Cache authenticated local journal blocks and merge disjoint timeline results in newest-first order.
- [ ] Benchmark the existing rebuild and a bounded recent in-memory index over encrypted, seekable historical pages. Keep immutable capture data authoritative. Cache by writer, generation and journal position. Reopen without replaying the entire journal.
- [ ] Validate authenticated page access and disposable cache recovery. The encrypted ranked database adapter does not automatically protect the paged timeline. Exercise interrupted updates, lock, purge, revocation and key changes.
- [ ] Test Indicis `recent_many` with overlapping time ranges, repeated commands and deletes. Handle its 256-partition query limit without capping membership or silently dropping writers. Apply eligibility before deduplication.
- [ ] Replace full shared-view rebuilds with verified incremental updates. Cancel superseded queries and recheck access before display. Keep foreground operation as the baseline.

## 3. Search and shell experience

- [x] Default search, Ctrl-R, history and statistics to all eligible indexed sources. Provide local overrides. Keep audit local unless explicitly requested.
- [x] Use Crossterm for a single inline match on Ctrl-R and an expanded list on Tab. Preserve query and selection across display changes. Keep direct CLI interactive invocation expanded.
- [x] Ctrl-R toggles scope inside search. Ctrl-D toggles repeats. Ctrl-U clears. Arrows and Ctrl-N/P navigate. Enter inserts in the widget. Escape and Ctrl-C/G cancel. Leave shell arrow bindings alone.
- [x] Support current directory, session, project across Git worktrees, device, time window, failure, exit code and duration filters. Keep observed hostname separate from device identity.
- [x] Parse inline filters such as `@laptop`, `since:7d`, `exit:0`, `cwd:/srv`, `project:infra` and `!push`. Provide a literal escape and a whole-query literal switch. Share semantics with command-line options.
- [ ] Add an expanded detail view with execution counts, success rate, timing, origin and recent occurrences. Keep the inline view minimal.
- [ ] Add Ctrl-S for literal, fuzzy and ranked modes with terminal flow-control tests. Add Ctrl-Y for explicit copy and Ctrl-X for a removal preview with confirmation. Never execute a selection automatically.

## 4. Replication and recovery

- [x] Sign per-writer inventory checkpoints, pin observed generations and detect missing files or rollback.
- [ ] Add per-batch publication sequence ranges. Show execution time, checkpoint age, local receipt, missing ranges and skew separately in devices and info. Detect incomplete, stale, replayed and out-of-order histories.
- [x] Add devices include/exclude independently of trust and publication. Filter before ranking and grouping. Test same-name devices and aliases.
- [ ] Retain signed deletions across late arrivals and recovery from older snapshots. Test unauthorised deletions, interrupted purge, interrupted re-encryption and offline writers. Show outstanding revocation work and recovery coverage.
- [ ] Exercise Syncthing, two-pass rsync, transport outages and fresh-machine restore with three synthetic writers. Surface degraded global reads without accepting unverifiable objects.

## 5. Import

- [x] Add read-only Atuin export, Zsh, Bash and Fish import with dry runs and idempotent source IDs. Preserve available timestamps, directories, status and multiline commands. Report screened, ambiguous and skipped entries without leaking commands.
- [ ] Keep imported history searchable locally and outside automatic publication. Test replay, recovery, purge and explicit future backfill consent.

## 6. Later privacy and configuration work

- [ ] Evaluate offline Kingfisher and configurable screening, ignored commands, ignored directories, hostname redaction and per-project sharing policies.
- [x] Read search scope and UI style preferences from config.toml.
- [ ] Extend file configuration with CLI and environment overrides for scope, UI, matching, retention and publication. Keep secrets out of config.

## 7. Reliability and benchmarks

- [x] Add contention backoff, separate publication from durable capture and serialise explicit sync with the helper.
- [ ] Measure skips at the one-second hook deadline under sustained contention.
- [ ] Benchmark synthetic 100k and 1M executions with an optional 10M stress run. Include distinct-heavy, repeat-heavy, rare, single-character and absent queries. Compare identical results and ordering against the reference and compare like-for-like workloads with Atuin.
- [ ] Record cold unlock, first result, warm typing, prompt overhead, durability, local and peer visibility, rebuild, memory, disk and bandwidth. Report p50/p95/p99. Initial 100k goals are under 2 ms p95 added prompt time and under 5 ms p95 warm search.

## 8. Shell features and platforms

- [x] Gate each integration independently with Cargo features `zsh`, `bash`, `fish` and `powershell`. Ship Zsh, Bash and Fish by default on Linux and macOS. Allow opt-in PowerShell there. Include the PowerShell script on Windows targets. Keep the core independent of the shell.
- [x] Implement Bash Readline, Fish and PowerShell PSReadLine hooks alongside ZLE. Share the capture protocol while preserving actual shell metadata. Pass commands through stdin. Preserve existing hooks, exit status, editable insertion, private mode and optional binding.
- [ ] Validate the experimental PowerShell integration on a live terminal.
- [ ] Add Windows credential storage, filesystem locks, path handling, terminal support and release tests. Test macOS Keychain. Exercise each feature alone, defaults, all features and disabled integrations. Help should only advertise built shells.

## 9. Deferred experiments

- [ ] [Agent sessions and cross-tool resume](agent-threads.md).
- [ ] Semantic and vector search after labelled quality tests.
- [ ] Hosted synchronisation and direct S3 or other object-store adapters.
- [ ] Revisit a background service only if benchmarks justify it. Preserve daemon-free operation.
- [ ] Native graphical applications.


## Optional animated statistics

- [x] Preview an original synthetic year in the terminal and browser without accessing real history.
- [x] Use the same statistics, landscape and exporters for demo and real history. Support configurable picker motion and static fallback.
- [ ] Measure picker output over SSH and through multiplexers. Evaluate inline image and Kitty graphics only after measuring output cost. Do not send command text, paths or hostnames to graphics protocols.
