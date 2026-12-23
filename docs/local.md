# Local history

Start with the [setup instructions](../README.md#try-it). To keep your current Ctrl-R binding, add `--no-bind` to the init command. In Zsh, use `eval "$(recursh init zsh --no-bind)"`.

## Shell suggestions

Type `par` and Recursh can suggest `paru -Syyu` if you have used it before. Accept an inline suggestion with Right Arrow at the end of the line. Alt-R fills the line directly. You can edit it before pressing Enter. Tab keeps its normal shell behaviour.

- Zsh uses `zsh-autosuggestions`. Recursh puts its strategy first and keeps the other strategies as fallbacks.
- Bash uses ble.sh 0.4 or later for inline suggestions. Load it before `recursh init bash`.
- Fish keeps its native inline suggestions. Alt-R uses Recursh in Fish, Bash, Zsh and the optional PowerShell integration.

Recursh matches the input as a literal prefix, including case. Each execution adds weight, with more weight for recent uses. The latest execution breaks ties. Failed commands, multiline commands and leading spaces are excluded. Scope and host preferences apply. Suggestions use a short-lived process with a one-second timeout. Unpaired global searches without host filters use an encrypted prefix index. Paired, restored and host-filtered histories use the full search view.

Set `RECURSH_AUTOSUGGEST=0` before initialisation to skip automatic plugin registration. Use `--no-bind` to leave key bindings alone. Your shell and other plugins can still suggest commands from their own history.

## Search

```sh
recursh                             # Live picker
recursh search --interactive 'test' # Start with a query
recursh search --success 'git push'
recursh history --limit 5 --json
recursh stats top --local
```

Ctrl-R searches the full history in scope and shows up to 10,000 matches. Extending a fuzzy query skips earlier text mismatches. Older commands can still surface as you narrow the query. The standalone picker and `recursh search` default to 20 results. Use `recursh search --limit 100` to see more.

The picker starts in fuzzy mode. Press Ctrl-F to switch modes without losing the query.

- `fuzzy` matches each fragment in character order. Try `gsts` for `git status`.
- `literal` requires contiguous, case-sensitive fragments in any order.
- `smart` works like literal search but ignores case for lowercase queries. Fuzzy uses the same case rule. Uppercase in a search fragment makes all fragments case-sensitive.

Non-interactive `recursh search` defaults to literal matching. Use `recursh search --mode fuzzy gsts` to rank results. The separate `--literal` flag disables inline filter syntax.

Choose **F2 → Search → Fuzzy ranking** and press Enter to save and reorder the current search. Empty queries, smart and literal searches stay newest first.

| Ranking | How fuzzy matches are ordered |
| --- | --- |
| `balanced` (picker default) | Exact commands first. Whole words score 50, substrings 35 and scattered matches up to 15. Recency adds up to 30 points and halves every 24 hours. Frequency adds up to 15 points logarithmically, capped at 256 runs. The current directory adds 5. |
| `recent` | Newest execution first, including scattered matches. |
| `frequency` | Most executions of the same command text in scope, then newest. |
| `relevance` | Original fuzzy order. Exact commands first, then fewer scattered fragments, smaller gaps, matching case, earlier positions and finally recency. |

Try `recursh search --ranking balanced restart` to compare without changing the picker. The flag implies fuzzy mode. Scripts using `--mode fuzzy` alone retain relevance order.

Search applies filters before counting executions and selecting the highest-ranked occurrence of each command. Use `--all` for repeats. History always includes repeats. Stats counts executions by exact command.

The standalone picker prints your selection. In the shell widget, Enter puts the selection on the command line for editing. Right Arrow does the same when the cursor is at the end of the query. Multiline commands require confirmation.

Use these keys to edit the search query. The picker keeps the cursor shape and blink setting active when it opens.

| Key | Action |
| --- | --- |
| Home or Ctrl-A, End or Ctrl-E | Move to the start or end |
| Left or Ctrl-B, Right | Move one character |
| Ctrl-Left or Alt-B, Ctrl-Right or Alt-F | Move back or forward by one word |
| Backspace or Ctrl-H, Delete | Delete the previous or next character |
| Ctrl-W or Alt-Backspace, Alt-D or Ctrl-Delete | Cut the previous or next word |
| Ctrl-U, Ctrl-K | Cut to the start or end |
| Ctrl-Y | Insert the last cut from this picker session |

Words are separated by whitespace. The Ctrl-O filter also supports Ctrl-W, Alt-Backspace, Ctrl-H and Ctrl-U. Ctrl-F cycles matching modes. Press Ctrl-R again for the next match or Ctrl-S for the previous one. Ctrl-P moves up and Ctrl-N moves down. Ctrl-D toggles repeats. Escape, Ctrl-C and Ctrl-G cancel.

At the start of a word, type `@` for hosts and scope or `$` for other filters. Type a few letters to narrow the menu. Use Up and Down to choose, Enter, Right or Tab to accept and Escape to dismiss. Accepting a suggestion keeps the picker open.

- Choose `@local` or `@global` to switch scope. These menu actions leave the search text intact. Choosing a hostname inserts `@hostname`. A host named `local` or `global` has a separate Hostname entry.
- Type `$du` and press Tab to insert `duration:`. Choose an example or type your own value. Try `$since`, `$exit`, `$cwd`, `$project` or `$exclude` for the other filters. Directory suggestions use recorded paths without whitespace.
- The `$` menu only inserts query syntax. It never expands shell variables. Search for `$PATH` as usual. Escape a word with a leading backslash or use `--literal` to skip suggestions.

Press Ctrl-O to choose a scope. Type part of a hostname and press Enter to select it. To include several hosts, mark each with Space, then press Enter. Ctrl-U clears the filter and keeps your marks. Escape returns to the unchanged query. Type `@` to list only hosts. A host selection such as `@laptop` filters by the exact recorded hostname before duplicate commands are removed.

- `global` includes local history and available verified peers. This includes imported commands from other hosts.
- In the picker, `local` matches only this machine’s current hostname in this installation’s history. Switch to `global` to find commands recorded before a hostname change. Non-interactive `--local` still reads the full installation history without contacting peers.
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

Use `$user:alex` or `user:alex` to match an exact username across hosts in the current scope. Type `$us` and press Tab to complete a username. Combine `@desk` with `user:alex` to narrow the search. The CLI also accepts `--user alex`. New captures use `USER`, `LOGNAME` or `USERNAME` from the shell environment. Atuin imports recognise `host:user`. Entries without a username stay out of user searches.

Inline `@name` matches a recorded hostname. Use `@atlas @luna git` or `recursh search --host atlas --host luna git` to include either host. Inline filters can narrow a command-line host selection. Use `--device` for a local alias or fingerprint prefix. `--project` uses the current repository's registered worktree paths. Inline `project:name` matches a directory component. `cwd:/path` matches one directory. Prefix a reserved token with a backslash to treat it literally. Time units are us, ms, s, m, h, d and w. Exit code -1 denotes unknown status for native history imports. Unknown times use 0.

Use `<`, `<=`, `=`, `>=`, `>` or an inclusive range with `duration:`, `exit:` and `since:`. The corresponding CLI flags accept the same values. Quote comparisons in the shell.

| Filter | Matches |
| --- | --- |
| `duration:<100` | Under 100 milliseconds. Bare durations use milliseconds. |
| `duration:100ms..2s` | From 100 milliseconds through two seconds |
| `exit:1..127` | Exit codes 1 through 127 |
| `since:1h` | The last hour |
| `since:10s..500s` | Between 10 and 500 seconds old |
| `since:2026-01-01..2026-01-31` | All of January in UTC |
| `since:2026-01-01T10:30:00Z` | At or after that instant |

Relative filters update once a second while the picker is open. For relative times, `since:>1h` means older than an hour. For dates, `since:>2026-01-01` means after that day.

## Settings

Create `config.toml` in the config directory shown by `recursh status --verbose`.

```toml
[search]
scope = "global" # global or local
mode = "fuzzy" # picker only, fuzzy, literal or smart
ranking = "balanced" # fuzzy picker only, balanced, recent, frequency or relevance
# hosts = ["atlas", "luna"] # initial picker filter, all hosts by default

[ui]
style = "expanded" # expanded, compact or inline
compact_rows = 5 # maximum visible matches
compact_columns = ["age"] # same choices as columns
layout_key = "ctrl-space" # ctrl-space, ctrl-x or f3. F3 always works.
position = "above" # above or below
# prompt = "({host}): " # optional fixed prefix
panel = true # padded input in expanded Rich
columns = ["duration", "age", "host"] # also exit, shell and path, [] for commands only
age = "auto" # auto, relative, seconds or iso
wrap = true # allow two lines for the selected command
context = "auto" # auto, none, host or host-age
theme = "rich" # rich, terminal or plain. The previous name "aurora" still works.
palette = "aurora" # aurora, abyss, ember, nebula, rain, fireflies or aurora-light
motion = "auto" # auto, off, subtle, ambient or fine
```

Recursh ignores unknown settings and falls back per key when a value is invalid. An invalid scope or malformed file uses the usual global default. Set `RECURSH_SCOPE=local` to enforce local searches independently of the file. F2 preserves unknown keys and refuses to overwrite malformed TOML.

Global search includes eligible peers after pairing. Use `--local` or `--shared` for one command. Flags override `RECURSH_SCOPE`, which overrides the file. Set `RECURSH_UI` to override the initial picker style. Both Ctrl-R and standalone search open the full list by default. F2 saves your initial layout. Ctrl-Space or F3 toggles the full list. Shift-Tab cycles through expanded, compact and inline. These shortcuts leave the saved layout unchanged.

Inline and compact start with an empty prompt when the shell line is blank. Type to search, or press Ctrl-R again or an arrow key to see the newest command. In inline mode, navigating history places the cursor at the end of the recalled command. Ctrl-R and Ctrl-S keep cycling through the original matches until you edit. Compact shows up to five matches with their ages. Use the arrows to scroll through all results. Set `compact_columns = []` for commands alone. F2's column choices apply to the expanded list.

Both lists put the first match closest to the prompt. Set `position = "below"` to put the prompt first. Use `style = "inline"` for a single line.

Press F2 to adjust the picker. Move with Up and Down, then use Space or Left and Right to change a setting. The expanded list previews changes behind the menu. Press Enter to apply and save them in `config.toml` or Escape to restore the previous settings. Terminal and Plain use a text menu with the same controls. The interactive picker needs cursor positioning and keyboard events.

### Animated themes

In F2 choose Rich under Renderer, then choose a Theme. Aurora has shifting northern lights, Abyss has underwater rays, Ember has flickering flames and rising sparks, and Nebula has drifting clouds and stars. Rain brings slanted showers and ripples. Fireflies drift and pulse over a green meadow. Aurora adapts to the terminal background. Aurora-light forces a light palette. Older palette names `auto`, `ocean`, `plum` and `light` still work. Motion controls the rendering and can turn it off.

Run `./dev picker` and use Ctrl+Left or Ctrl+Right to cycle through built-in and local themes. The footer names the active theme. Changes are temporary unless you save in F2. Alt+Left and Alt+Right still move by word. Regular Ctrl-R keeps both word navigation shortcuts.

Run `./dev picker --themes` in a true-colour terminal with 24 or more rows to compare all six animated prompts with one shared query and cursor. Shorter windows show a subset. Ctrl+Left and Ctrl+Right rotate the stack. Both previews force Fine and use synthetic history. Use `./dev picker --styles` to compare layouts and motion levels, or `./dev picker --single` to try the saved settings.

### Custom palettes

Create a `themes` directory beside `config.toml`. Save a file such as `themes/dusk.toml` with these colours.

```toml
background = "#202436"
foreground = "#e6ecff"
accent = "#efb4df"
selection = "#95b8ff"
animation = "nebula" # aurora, abyss, ember, nebula, rain or fireflies
primary = "#8294ff"
secondary = "#ef92d8"
```

Open F2 and choose `dusk` under Theme, or set `palette = "dusk"` in `[ui]`. Rich uses the palette for the prompt, header and dialogs. Share the TOML file to distribute a variation of a built-in animation. The loader accepts data only. A new animation algorithm requires a Rust implementation. The default animation is `aurora`, the primary colour defaults to mint and the secondary defaults to `accent`. Old palettes can still use `aurora` as the secondary colour key. A thin band of colour moves along the bottom of the header. Terminals without pixel graphics use a soft background tint. Subtle pauses the glow at rest and Off removes it.

Use up to 48 ASCII letters, digits, underscores or hyphens for the filename stem. Recursh skips invalid files, symlinks, built-in names, legacy aliases and files over 8 KiB. Reopen F2 to discover new palettes.

### Reading results

Age updates while you browse. Auto shows seconds, minutes, hours or days, then switches to a UTC date after a week. Relative keeps counting days. Seconds shows the full age in seconds, such as `500s`. ISO shows the start time in UTC, such as `2026-01-03T12:15Z`.

Tab fills the query with the selected command and keeps the picker open. Right moves through the query and returns the selection to the shell at the end. When a filter menu is open, Tab, Right or Enter accepts its highlighted item. In inline mode, styled terminals show the remaining text of a prefix match dimmed at the cursor. The default prompt shows just the scope or host filter. With `context = "auto"`, the right edge shows `!` for failures, the hostname for global searches unless a single host is selected, the command age and, while cycling, the match position. Fields drop from the right to keep four columns clear after the suggestion. Choose `none` to hide the status, `host` for the hostname alone or `host-age` for both hostname and age.

F2 shows all settings next to compact and inline prompts, scrolling only when the terminal is too short. The full list uses a centred dialog. Both work without colour on terminals that support cursor movement. Press Enter to save or Escape to cancel. The initial layout takes effect on the next search.

On true-colour terminals the expanded Rich picker puts the query in a padded panel. It wraps as you type and keeps the end visible. The expanded table shows duration, age and hostname by default. Ctrl-T hides or restores the columns. The hostname stays on the right and columns drop away as the window narrows. A blank line separates the results and prompt. The footer shows your position and F2 Setup, with the directory when it fits. Scope and matching options appear only once, in the prompt or footer. Small windows use a single input line. Set `panel = false` to keep that layout at every size.

The left margin marks the selection with `>` and failed commands with `!`. A long selection continues on an indented line. A dim ellipsis marks hidden text. Press `?` in the expanded list for the full command, start time, duration, exit code, host, shell and directory. Press `c` to copy the original command, including line breaks. Scroll with the arrows, then press `?` or Escape to return. Use Alt+? to search for a literal question mark. In compact and inline views, just type `?`. In the shell, Right Arrow inserts the full original command for editing. Multiline commands still require confirmation.

Local copies use `wl-copy` on Wayland, `xclip` on X11 or `pbcopy` on macOS. The dialog closes when the helper succeeds. Over SSH or without a helper, it closes after sending an OSC 52 request. A nonempty `SSH_CONNECTION`, `SSH_CLIENT` or `SSH_TTY` counts as remote and skips the local helper. Your terminal can ignore that request. Use your terminal’s paste shortcut to paste into the search prompt. Bracketed paste treats tabs and line breaks as spaces.

A custom prompt keeps the input on one line. The prompt accepts literal text, `{host}` and `{scope}`. The picker prefixes the active scope if you omit `{scope}`. The selected host takes up to 12 columns and defaults to `recursh` when unknown. For a fixed label after the scope, try `prompt = "(recursh): "` and `context = "host-age"`. This puts the host and age on the right when space permits in inline view.

With Motion set to Auto, SSH sessions keep the picker and working indicator still. Recursh checks for a nonempty `SSH_CONNECTION`, `SSH_CLIENT` or `SSH_TTY`. A persistent multiplexer may retain the environment of an earlier session. Explicit motion settings override Auto. In F2, the Rich renderer shows the resolved motion and session beside Auto. Tab and Shift-Tab jump between settings groups. Enter saves your choice, so Auto adapts again in the next session.

Locally, Auto uses Fine in the expanded Rich panel when the terminal supports pixel graphics. Zellij, tmux and GNU Screen use Subtle with Auto. Compact prompts and other true-colour terminals use Subtle, which briefly lights the prompt as you type. Slow loads and refreshes show a working line after 120 ms. Large searches can show the same indicator. It disappears as soon as the work finishes. Amber signals no match. Set `motion = "off"` for a still bar or `"ambient"` for a gentle continuous wave. Use `motion = "fine"` to force the selected animation.

Fine draws a higher resolution image behind the expanded input panel on terminals advertising `xterm-kitty`, `xterm-ghostty` or `wezterm`. Choosing Fine explicitly enables four quadrants per cell in compact and inline prompts, in tmux, screen and Zellij, and on other true-colour terminals. The palette sets the Rich header and prompt colours.

Terminals without true colour use the terminal theme with underlined matches, bold selection and dim details. Set `theme = "plain"` or `NO_COLOR` for unstyled text.

## Capture

The hook records the command, directory, host, shell, session, time, duration and exit status. It sends up to 128 KiB of UTF-8 over a pipe. It skips output and environment dumps.

Start a command with a space or [pause recording](../README.md#search-from-the-command-line). The built-in filter rejects some credential patterns. See [security limits](security.md) before using real history.

Capture never prompts for credentials. A command that never returns to a prompt can be lost. In Zsh, Bash and Fish, check `RECURSH_SKIPPED` for rejected or failed submissions. The last skipped hook status is in `RECURSH_LAST_SKIP`. Code 75 means writer contention, 77 means privacy screening and 124 means the one-second deadline elapsed. If it times out, check history before assuming the write failed.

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
- Bash history without timestamps can lose multiline boundaries. Fish imports read `cmd` and `when`. Unknown durations use `null`. Duration and exit comparisons skip unknown values. Extended Zsh history can supply duration even when exit status is missing.

## Recaps and exports

```sh
recursh recap --local --year 2025
recursh recap --plain
recursh recap --demo --html > recap.html
recursh recap --demo --export > recap.ndjson
```

Recap uses Fine graphics (4 × 8 pixels per cell) on supported local terminals when Motion is Auto or Fine and the renderer is Rich. SSH, multiplexers, a non-Rich renderer, `motion = "off"`, `"subtle"` or `"ambient"`, and other RGB terminals use half-block animation.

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
