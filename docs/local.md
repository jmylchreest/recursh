# Local history

Follow the [quick start](../README.md#try-it) to build Recursh and try the shell integration. Use `recursh init zsh --no-bind` to leave Ctrl-R alone.

## Settings

Create `config.toml` in the config directory shown by `recursh status --verbose`.

```toml
[search]
scope = "global" # global or local

[ui]
style = "compact" # compact or expanded
theme = "aurora" # aurora or plain
motion = "subtle" # off, subtle or ambient
```

Global search includes eligible peers after pairing. Use `--local` or `--shared` for one command. Flags override `RECURSH_SCOPE`, which overrides the file. Set `RECURSH_UI` to override the initial picker style. Without a preference the widget starts compact and the standalone picker starts expanded.

Aurora briefly lights the input on edits and live updates. Ambient keeps a gentle shimmer running. Off keeps static colours. Plain disables the effect. Terminals without advertised true colour and sessions with `NO_COLOR` use plain input.

## Local directory defaults

Use `recursh status --verbose` to inspect the layout. Ordinary capture writes private state. The optional exchange uses the separate data root. The Windows layout is implemented in the portable core, with native CLI and credential support still pending.

| Root | Linux and WSL | macOS | Native Windows |
| --- | --- | --- | --- |
| State | `~/.local/state/recursh` | `~/Library/Application Support/Recursh/state` | `%LOCALAPPDATA%\Recursh\state` |
| Config | `~/.config/recursh` | `~/Library/Application Support/Recursh/config` | `%APPDATA%\Recursh` |
| Data | `~/.local/share/recursh` | `~/Library/Application Support/Recursh/data` | `%LOCALAPPDATA%\Recursh\data` |
| Cache | `~/.cache/recursh` | `~/Library/Caches/Recursh` | `%LOCALAPPDATA%\Recursh\cache` |

On Unix, absolute `XDG_STATE_HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME` override each default independently. Recursh appends `recursh` to each override. On macOS without an override, an existing `~/.local/state/recursh` installation stays in place. If both locations contain state, automatic selection stops. Back up both before resolving the conflict. Set `XDG_STATE_HOME="$HOME/.local/state"` to select the legacy installation explicitly.

## Capture and search

The Zsh hook remembers the command, original logical and resolved working directories and start time before execution. At the next prompt it submits these values, the observed hostname, session, shell descriptor, completion time and exit code over a pipe. No output or environment dump is recorded. A command that never returns to a prompt may be lost. Paths and commands currently require UTF-8. The full submission is limited to 128 KiB.

A leading space or a private session suppresses submission. A built-in Indicis provider screens fields for common credential assignments, URL credentials, token prefixes and private key headers. It rejects the entire execution on a match. This limited heuristic can miss secrets or reject harmless commands. The optional Kingfisher adapter and configurable deny rules are future work. Recording never asks for credentials. Failed submissions increment a shell-local counter. A one-second process deadline limits stalls during recording. A timeout can leave an uncertain commit.

History lists each execution. Search filters before collapsing repeats. Both support `--success`, `--host`, `--limit` and `--json` for newline-delimited JSON. Times and durations are in microseconds, with start times measured from the Unix epoch. Search terms passed on the command line can appear in process listings. Use Ctrl-R for interactive input. Display output replaces control characters. JSON exports include the original strings.

## Key custody

Sourcing the interactive Zsh integration runs setup automatically on first use. Explicit `recursh unlock` does the same provisioning. Linux uses the default unlocked Secret Service collection over D-Bus. macOS uses login Keychain. Recursh stores a random 256-bit data key in the credential store and verifies retrieval before activation. Missing, locked and ambiguous credentials prevent capture. Setup never replaces an existing installation when credentials are unavailable.

For machines without a persistent provider, use `recursh unlock --passphrase` explicitly. Argon2id derives the local wrapping key with 64 MiB, three passes and one lane. Linux uses keyutils for unattended access until the kernel discards the session keyring or you lock. This mode permits a one-time interactive history read if no cache is available. A passphrase cannot restore a lost identity file. Earlier passphrase installations keep their existing journal and unlock method. Device keys are provisioned on first unlocked device operation.

`recursh lock` disables unattended use until explicit unlock. It retains a system installation's persistent credential and requests removal of a passphrase installation's cached key. This is an application lock. Other processes running as the same user may have access to credentials, and other kernel sessions may retain cached keys. Recursh does not track desktop locks. See [pairing and recovery](sharing.md) for independent offline protection.

## Durability and limits

Run `recursh status --verbose` to inspect the resolved directories without creating them. The optional signed exchange uses the data directory. Keep the entire private state directory together. Do not sync this directory between writers. The directory must be private to the user.

Each frame has a length, random nonce and AES-256-GCM ciphertext bound to its journal offset. Writers take a bounded file lock, recheck the installation and lock generation, sync the frame, then atomically replace and sync the authenticated commit offset. A read ignores bytes past that offset. The next append truncates that tail. Missing committed bytes or authentication failures cause reads to fail. Preserve a copy of the entire directory before investigating damaged state. Restoring an older valid snapshot can roll history back.

Search authenticates the source and reuses [encrypted Indicis blocks](formats.md). The live index is in memory. Startup time and memory therefore grow with history size. The prototype has no compaction, retention, automatic network transport or migration guarantee.

## Live search

The Ctrl-R widget, bare interactive `recursh` and `search --interactive` check for commits every 200 ms while open. Each check authenticates the journal head and indexes only newly committed frames. A changed exchange directory during a global search on an enrolled installation triggers a full verified reload. Use a transport that publishes complete files by atomic rename. Delays in publication or delivery affect when a remote command appears. An installation lock or local purge invalidates an open view. Printed results are snapshots.

## Filters

```sh
recursh search --session --since 1h
recursh search --cwd --failed
recursh search --project --duration '>2s'
recursh search --device laptop --exit 0
recursh search 'cargo @laptop since:7d !clean'
recursh search 'exit:1 project:recursh'
recursh search --literal '!push'
```

Inline `@name` matches a recorded hostname. Use `--device` for a local alias or fingerprint prefix. `--project` uses the current repository's registered worktree paths. Inline `project:name` matches a directory component. `cwd:/path` matches one directory. Prefix a reserved token with a backslash to treat it literally. Time units are us, ms, s, m, h, d and w. The duration comparator must be strict. Exit code -1 denotes unknown status for native history imports. Unknown times use 0.

## Import

Work from a read-only export. Start with a synthetic file and use `--dry-run` before saving. Atuin needs a version that supports NDJSON.

```sh
atuin history list --style ndjson | recursh import atuin --dry-run
recursh import atuin history.ndjson
recursh import bash bash_history
recursh import zsh zsh_history
recursh import fish fish_history
```

The import accepts UTF-8 sources up to 64 MiB and stores up to 128 MiB in a separate encrypted local file. It never enters automatic publication or the journal backup. Retain your source for recovery. Commands are screened before storage. Deleted and running Atuin rows are ignored. Atuin IDs are stable. Native inputs derive IDs from source type, timestamp, text and repetition number. Identical entries from different native files can consequently merge. Untimestamped Bash history cannot reliably distinguish multiline commands. Fish reads native cmd and when fields. Unknown duration is represented as zero.

## Hook limitations

Bash uses the most recent history entry and a prompt hook. History suppression and duplicate rules can prevent capture. Its timing covers the interval between prompts, including time spent typing. Fish uses preexec and postexec events and the shell's command duration. PowerShell uses a prompt hook and PSReadLine. Its exit value represents success or failure. Test existing prompt customisations in a disposable shell before enabling these adapters. Use `--no-bind` to preserve your search binding.

The capture process has a one-second deadline. Once the append commits, a due automatic flush starts a separate process with no inherited terminal input or output. Publication failures leave the cursor pending. Explicit sync waits for an active publisher. The helper can outlive the prompt.

## Recaps and exports

```sh
recursh recap --local --year 2025
recursh recap --plain
recursh recap --demo --html > recap.html
recursh recap --demo --export > recap.ndjson
```

The default is the current UTC year and your search scope. Space pauses, Left and Right switch cards and Q exits. Redirected output, `NO_COLOR` and limited terminals get a text summary unless you request a specific format.

Command volume changes aurora brightness, active days change star density and host count changes the colours. Every execution counts. Success rates exclude unknown exits. Runtime adds recorded durations, including overlapping jobs.

**Keep real exports private.** Removing `--demo` uses real history. HTML can reveal commands and hostnames. Atuin-style NDJSON includes plaintext commands, paths, timestamps and sessions. Unknown exit statuses use -1 and may be skipped on import. An empty year produces no NDJSON rows.

## Shell builds

Zsh, Bash and Fish are enabled by default. Use `cargo build --locked --no-default-features --features zsh` for Zsh alone. The optional `powershell` feature provides an experimental PSReadLine integration for PowerShell 7 on Unix. Native Windows CLI support and live macOS Keychain testing are pending.
