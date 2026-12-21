# Local history

Start with the [setup instructions](../README.md#try-it). To keep your current Ctrl-R binding, add `--no-bind` to the init command. In Zsh, use `eval "$(recursh init zsh --no-bind)"`.

## Search

```sh
recursh                             # Live picker
recursh search --interactive 'test' # Start with a query
recursh search --success 'git push'
recursh history --limit 5 --json
recursh stats top --local
```

Ctrl-R searches the full history in scope and shows up to 10,000 matches. Each edit searches that history again, so narrowing the query can surface older commands. The standalone picker and `recursh search` default to 20 results. Use `recursh search --limit 100` to see more.

Search applies filters before selecting the newest occurrence of each command. Use `--all` for repeats. History always includes repeats. Stats counts executions by exact command.

The standalone picker prints your selection. In the shell widget, Right Arrow or Enter puts the selection on the command line with the cursor at the end. Use your usual shell editing keys. For a multiline command, press Enter at the confirmation prompt. Ctrl-U clears the query. Press Ctrl-R again for an older match or Ctrl-S for a newer one. Ctrl-P moves up and Ctrl-N moves down. Ctrl-D toggles repeats. Escape, Ctrl-C and Ctrl-G cancel.

Press Ctrl-O to choose a scope. Type part of a hostname to narrow the list, use the arrows to highlight a match and press Enter to apply it. Escape returns to the unchanged query. Type `@` to list only hosts. A host selection such as `@laptop` filters by the exact recorded hostname before duplicate commands are removed.

- `global` includes local history and available verified peers. On an unpaired machine it returns the same records as `local`.
- `local` includes this installation and its restored and imported history. It can contain multiple hostnames.
- The host list uses the current scope, including hosts outside the visible results. Choose `global` or `local` to clear the picker’s host filter. Existing query filters and `--host` still apply.

The picker checks for new commits every 200 ms. Local updates add new records to the open index. A change in the shared directory triggers a full verification and reload. Locking or purging invalidates an open view. Printed results are snapshots.

Use the picker for sensitive queries. Command-line arguments may appear in process listings. JSON output contains the original strings, one object per line. Start times and durations use microseconds. Start times count from the Unix epoch.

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

## Settings

Create `config.toml` in the config directory shown by `recursh status --verbose`.

```toml
[search]
scope = "global" # global or local

[ui]
style = "compact" # compact, inline or expanded
position = "above" # above or below
prompt = "({host}): "
context = "none" # none, host or host-age
theme = "terminal" # terminal, aurora or plain
motion = "subtle" # off, subtle or ambient
```

Global search includes eligible peers after pairing. Use `--local` or `--shared` for one command. Flags override `RECURSH_SCOPE`, which overrides the file. Set `RECURSH_UI` to override the initial picker style. Without a preference the widget starts compact and the standalone picker starts expanded.

Compact shows one match above the query. Tab expands the list with the newest match closest to the prompt. Set `position = "below"` to put the prompt first. Use `style = "inline"` for a single line.

The prompt accepts literal text, `{host}` and `{scope}`. The picker prefixes the active scope if you omit `{scope}`. The selected host takes up to 12 columns and defaults to `recursh` when unknown. For a fixed label after the scope, try `prompt = "(recursh): "` and `context = "host-age"`. This puts the host and age on the right when space permits in compact and inline views.

The default theme uses terminal colours with bold selection and dim details. Aurora briefly lights the input on edits and live updates. Ambient keeps a gentle shimmer running. Off keeps static colours. Plain disables the effect. Terminals without advertised true colour and sessions with `NO_COLOR` use plain input.

## Capture

The hook records the command, directory, host, shell, session, time, duration and exit status. It sends up to 128 KiB of UTF-8 over a pipe. It skips output and environment dumps.

Start a command with a space or [pause recording](../README.md#search-from-the-command-line). The built-in filter rejects some credential patterns. See [security limits](security.md) before using real history.

Capture never prompts for credentials. A command that never returns to a prompt can be lost. In Zsh, Bash and Fish, check `RECURSH_SKIPPED` for rejected or failed submissions. The capture process has a one-second deadline. If it times out, check history before assuming the write failed.

- Zsh records logical and resolved paths before execution and submits the result at the next prompt.
- Bash needs version 5 or newer. History settings can suppress entries. Timing includes typing between prompts.
- Fish uses preexec and postexec events and the shell's command duration.
- PowerShell uses a prompt hook and reports success or failure. Test it with any prompt customisations first.

When publication is due, a short-lived process flushes committed history. A failed flush leaves work pending. Explicit sync waits for an active publisher.

## Key custody

First use creates a random 256-bit key in the unlocked Secret Service collection on Linux or login Keychain on macOS. Recursh verifies it before enabling capture. If the credential is missing or locked, capture stops. Setup leaves the existing installation intact.

On headless Linux, install keyutils and run `recursh unlock --passphrase` before the first init. Argon2id derives the wrapping key with 64 MiB, three passes and one lane. The session keyring caches access until the kernel discards it or you lock. A passphrase alone cannot replace a lost identity file.

`recursh lock` disables unattended access. It preserves the system credential and requests removal of the cached passphrase key. Other sessions may still hold keys. Run `recursh unlock` to resume. See [offline recovery](sharing.md#offline-recovery) for backups.

## Import

Work from a read-only export. Start with a synthetic file and use `--dry-run` before saving. Atuin needs a version that supports NDJSON.

```sh
atuin history list --style ndjson | recursh import atuin --dry-run
recursh import atuin history.ndjson
recursh import bash bash_history
recursh import zsh zsh_history
recursh import fish fish_history
```

Import accepts UTF-8 files up to 64 MiB. It screens commands and writes to a separate encrypted local file capped at 128 MiB. Imports stay out of automatic publication and journal backups. Keep the original files for recovery.

- Atuin imports use source IDs when available and skip deleted or running commands.
- Native imports use the source type, timestamp, text and repetition count. Identical records from separate files can merge.
- Bash history without timestamps can lose multiline boundaries. Fish imports read `cmd` and `when`. Unknown durations use zero.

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

## Local directory defaults

Use `recursh status --verbose` to inspect the layout. Ordinary capture writes private state. The optional exchange uses the separate data root. The Windows layout is implemented in the portable core, with native CLI and credential support still pending.

| Root | Linux and WSL | macOS | Native Windows |
| --- | --- | --- | --- |
| State | `~/.local/state/recursh` | `~/Library/Application Support/Recursh/state` | `%LOCALAPPDATA%\Recursh\state` |
| Config | `~/.config/recursh` | `~/Library/Application Support/Recursh/config` | `%APPDATA%\Recursh` |
| Data | `~/.local/share/recursh` | `~/Library/Application Support/Recursh/data` | `%LOCALAPPDATA%\Recursh\data` |
| Cache | `~/.cache/recursh` | `~/Library/Caches/Recursh` | `%LOCALAPPDATA%\Recursh\cache` |

On Unix, absolute `XDG_STATE_HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME` override each default independently. Recursh appends `recursh` to each override. On macOS without an override, an existing `~/.local/state/recursh` installation stays in place. If both locations contain state, automatic selection stops. Back up both before resolving the conflict. Set `XDG_STATE_HOME="$HOME/.local/state"` to select the legacy installation explicitly.

Keep the entire state directory private. Only the data directory is intended for sharing. If a journal appears damaged, copy the state directory before investigating. Restoring an older copy can roll back history. See [storage formats](formats.md) for details.

## Shell builds

Zsh, Bash and Fish are enabled by default. Use `cargo build --locked --no-default-features --features zsh` for Zsh alone. The optional `powershell` feature provides an experimental PSReadLine integration for PowerShell 7 on Unix. Native Windows CLI support and live macOS Keychain testing are pending.
