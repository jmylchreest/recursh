# Recursh

Find the last command you ran, anywhere you chose to share it.

Recursh is a proposed local-first Rust shell history tool. Each installation owns its own log. A search reads local copies of permitted histories, even offline. This repository contains the design and acceptance criteria. There is no installed hook, daemon or usable CLI yet.

The first release targets macOS and Linux with Zsh, including WSL installations. Native Windows PowerShell is a separate target. The [runtime design](docs/runtime.md) uses short-lived commands and OS credential services. No background process starts by default.

## What the first release should do

- Capture commands from Zsh initially, including the [shell and executable](docs/platforms.md#shell-dictionary), directory, execution-time hostname, session, start time, duration and exit status. Support multiline commands and concurrent shells. Never capture output, environment dumps or agent transcripts.
- Search via Ctrl-R, load a selection into the editable buffer, and display its origin. Never execute a synced selection automatically. Escape terminal controls and warn on multiline paste.
- Match every literal fragment in any order and show the latest qualifying execution of each exact command. Make fuzzy matching explicit.
- Work with one local encrypted history by default. Opt in to publishing and reading immutable files via any suitable directory transport. Require no SQLite, remote account or always-on history server.
- Provide a read-only, explicit Atuin import via a supported export stream. Apply the same filters as capture. Never edit Atuin's databases. Keep imports local until approved, track source IDs where available and report skipped or ambiguous records.

## Proposed interface

These examples are design targets. Options apply to the current invocation unless saved with an explicit policy command.

```sh
recursh search 'kub prod'
recursh search --shell zsh --shell-exe /usr/bin/zsh cargo
recursh stats shells
recursh search --scope shared --host laptop --since 7d 'logs api'
recursh search --scope shared --max-lag 1h --strict 'cargo test'
recursh hosts --all
recursh devices list --pending
recursh pair laptop
recursh revoke laptop
recursh stats top --output json
recursh stats repeats --limit 10
recursh audit --dry-run
recursh purge --event EVENT_ID
```

See [platforms, paths and portability](docs/platforms.md), [defaults, pairing, storage and output](docs/defaults.md), [replication and search](docs/replication.md), [security and desktop integration](docs/security.md) and [storage and delivery plan](docs/plan.md). The proposed matching library is [Indicis](https://github.com/jmylchreest/indicis/blob/main/README.md). Recursh owns host policy, time, capture, encryption and retention.

## Console sketch

Inspired by Atuin 18.29 history list, store status and structured search output. Keep the common path short and show detailed host diagnostics on demand. Support human-readable times, command-only output with optional NUL termination and JSON or NDJSON with stable fields. Strip terminal control sequences from display. Require explicit raw export for byte-preserving pipelines.

```text
$ recursh hosts
  HOST       WRITER    CHECKPOINT   ACCESS       SEARCH
* desktop    a83f12    local        ready        on
  laptop     f172ab    4m           ready        on
  build      87c210    2d           stale        excluded
  —          d8cf09    —            locked       excluded

$ recursh search --scope shared 'cargo test'
2m   laptop    1.2s  cargo test --workspace
8m   desktop   4.3s  cargo test --locked

$ recursh store status --host f172ab
Writer    f172ab…   laptop (previously travel)
History   verified through batch 42, no gaps
Search    included, checkpoint received 4m ago
```

A hostname change is metadata. A new installation always enrols with fresh keys, even after restoring a synced directory. Restore history as a reader, never copy another writer's allocator or identity. Unknown or locked hosts expose only opaque local identifiers unless a local alias is available.

## First decision

Test whether strict matching and cheap local recording are useful before committing to an index or a service. Keep Atuin installed during synthetic and isolated tests. Compare interactive daemon mode separately from one-shot CLI results. A narrow Atuin contribution remains viable if matching is the only meaningful improvement.

See the [joint naming screen](https://github.com/jmylchreest/indicis/blob/main/docs/names.md).

See [contributing](CONTRIBUTING.md) and the [changelog](CHANGELOG.md).
