# Changelog

## [Unreleased]

## [0.0.11](https://github.com/jmylchreest/recursh/compare/v0.0.10...v0.0.11) - 2026-12-30

### Other

- update Cargo.lock dependencies
- update Cargo.toml dependencies

### Changed

- Update Indicis to 0.3.1. Existing history and search caches remain compatible without a rebuild.

## [0.0.10](https://github.com/jmylchreest/recursh/compare/v0.0.9...v0.0.10) - 2026-12-29

### Other

- *(search)* accelerate local history and improve balanced ranking with Indicis 0.3 ([#92](https://github.com/jmylchreest/recursh/pull/92))

### Fixed

- Update the Linux Secret Service dependency zbus to 6.10.0 for RUSTSEC-2026-0740.

### Changed

- Give command prefixes a six-point bonus in balanced fuzzy search. Reuse eligible matches for frequency and balanced ranking within a single query.
- Upgrade to Indicis 0.3.0 with only the segment and secret screening features. Prefix and fresh fuzzy searches can keep using indexed blocks while new commands await indexing.
- Speed up local history and noninteractive literal searches by opening only candidate blocks from the encrypted cache. Reuse unchanged block summaries after a capture.

## [0.0.9](https://github.com/jmylchreest/recursh/compare/v0.0.8...v0.0.9) - 2026-12-27

### Added

- Add `recursh-relay-proto` and standalone `recursh-relay` server crates supporting QUIC-first discovery, TLS/TCP fallback, adaptive proof-of-work, blind relaying, and opt-in bounded dead-drop mailbox catch-up.
- Add optional `relay` feature in `recursh-store` and `recursh-cli` with `recursh relay status|pair|join|sync`, single-use and bounded multi-join (`--max-joins`) PAKE pairing, `--auto-approve` roster installation, and guided join/sync commands.
- Add `crates/relay/Dockerfile`, `crates/relay/README.md`, and `docs/relay.md` documenting self-hosted and public deployment, configuration, and coexistence with file-based pairing.
- Bundle `recursh-relay` in GitHub binary releases (`cargo-dist`) and add the `recursh-relay-bin` AUR package recipe.
- Add multi-owner roster support (`extra_owners`), offline Ed25519 `recovery_owner` backup-code takeover (`recursh relay promote|demote|recovery-owner|reclaim-owner`), and AES-256-GCM encryption for dead-drop mailbox envelopes derived from `transport_secret`.

### Changed

- Load relay TLS material through `rustls-pki-types` and drop the unmaintained `rustls-pemfile` dependency (RUSTSEC-2025-0134).
- Update `zbus` to 6.9.0 so an unknown D-Bus header field no longer cuts a client off the bus (RUSTSEC-2026-0724).

## [0.0.8](https://github.com/jmylchreest/recursh/compare/v0.0.7...v0.0.8) - 2026-12-26

### Added

- *(store)* prototype block directory with Bloom summaries for on-demand reads ([#48](https://github.com/jmylchreest/recursh/pull/48))

### Fixed

- *(core)* allow leading whitespace and narrow user flag screening ([#46](https://github.com/jmylchreest/recursh/pull/46))

## [0.0.7] - 2026-12-26

### Changed

- Update rustix to 1.1.7 and zocket to 0.2.2.
- Build Arch packages from shared recipes. The Git package uses the exact version on a release tag and the next patch with a development suffix on later commits.

## [0.0.6] - 2026-12-25

### Changed

- Report the commit in `recursh --version` as build metadata when built from a git checkout, and mark a modified tree. A build without git reports the plain version.
- Update the pinned Indicis search dependency to 0.2.0. Query results are unchanged; the compact segment path gained shared-segment and grouped-candidate APIs that Recursh does not use yet.

## [0.0.5] - 2026-12-24

### Added

- Show verified hostname observations, roles and checkpoint availability in `devices` and `sync --status`. Keep previously seen names in encrypted private state and flag missing, rolled-back or unauthenticated checkpoints. Add `devices files` to map published batches to writers and `devices pair` for guided pairing.
- Add `recursh devices --json` and `recursh devices files --json` for a stable machine format.

### Changed

- Keep Auto motion still over SSH. F2 shows how Auto resolves in the current Rich picker and supports Tab and Shift-Tab between settings groups.
- Render device and file listings from typed records, so column widths, the line format and the machine format live in the CLI rather than the store. `devices`, `devices create`, `devices approve`, `sync --status`, `sync --auto` and `sync --manual` now follow the same terminal rule: a table on a terminal, a line when piped.
- Report the backlog and device table from `sync --auto` and `sync --manual`, as `sync --status` already does.
- Bound a device inspection to four batches and 32 MiB per device, 64 MiB across the peers in one command, and report `busy, retry` instead of waiting for an in-flight import. This device's own verification probes use a separate allowance so they never delay a peer's names.
- Show an observed hostname only while that device's signed checkpoint can be read.

### Removed

- Remove `recursh recap` and its scene, statistics and HTML preview. The picker keeps its own animation hash. This is a breaking change shipped in a patch release and there is no replacement command.

### Fixed

- Run background compaction even when lowering its thread priority is unavailable. It previously skipped compaction entirely in that case, and now runs at normal priority.
- Drop observed hostnames when the batches that carried them are purged or retired, and delete a revoked writer's cached names on the owner and on the revoked device.
- Report a batch whose contents no longer match its hash as `unauthenticated` instead of complete, for this device as well as its peers, and stop it from consuming examination slots until the file changes.
- Keep a valid inventory visible when the private hostname cache cannot be written.
- Report checkpoint status from `devices info` and `devices files` instead of aborting the whole listing.
- Clip long peer hostnames to the table column so the status stays on screen.

## [0.0.4] - 2026-12-22

### Added

- Add Abyss, Nebula, Ember, Rain and Fireflies animated themes. Cycle through themes with Ctrl+Left and Ctrl+Right in `./dev picker` or compare them with `./dev picker --themes` and recolour any scene in a local palette. The Rich renderer accepts the previous `aurora` name.
- Emphasise the selected picker result, mark failed commands in red and vary the folds, rays and starting position of the Fine Aurora prompt.
- Choose balanced, recent, frequency or relevance ordering for fuzzy Ctrl-R searches in F2 or with `[search] ranking`. Compare with `recursh search --ranking`.
- Add parallel verification of large journals to reduce suggestion latency.
- Preview and combine small published batches with `recursh sync --compact --dry-run` and `recursh sync --compact`.
- Automatic sync can compact small batches in a lower-priority background thread while the shell continues recording history.
- Apply late signed deletions to restored history with `recursh recovery reconcile`.
- Use Indicis 0.0.6 to narrow fuzzy searches and prefix suggestions on indexed history.
- Compact shows five matches with ages by default. Scroll through all matches and configure the visible rows and columns independently of the full list.
- Shift-Tab cycles through all three layouts. Inline history navigation puts the cursor at the end of the selected command. F2 uses the available height for settings.
- Inline and compact prompts wait for input before showing history. Aurora now spans the full inline row, including the suggestion.
- Tab completes the selected command in the picker. Ctrl-Space or F3 toggles the full list. F2 keeps compact and inline prompts in place.
- Ctrl-R opens the full list by default. Choose an initial layout in F2.
- Search by username across hosts. The filter menu suggests recorded users, including those from Atuin history.
- Look up local shell suggestions in encrypted prefix indexes. Large import caches now span multiple pages.
- Suggest commands by frequency and recency through zsh-autosuggestions and ble.sh. Alt-R completes the command in the shell.
- Write large backups in encrypted chunks and report their size. Older snapshots remain readable.
- Edit the search query with your shell’s cursor style. Move by character or word, cut text and restore it with Ctrl-Y.
- Paste text into the picker without triggering shortcuts or submitting a selection on terminals with bracketed paste.
- Press `c` in command details to copy the original command using the desktop clipboard or OSC 52. The wider dialog shows multiline commands in a separate block.
- Press `?` in the expanded list to inspect the selected command. F2 opens grouped settings for columns, live ages, wrapping, palettes and motion. Preview changes live and press Enter to save.
- Load custom Aurora palettes from `themes/*.toml` beside the config file. A soft Aurora glow runs along the bottom edge of the results header.
- Search by age, calendar date, duration or exit code with comparisons and inclusive ranges.
- Aurora defaults to Fine in expanded panels with Kitty graphics support and Subtle on other true-colour layouts.
- Open host and scope suggestions with `@` or browse filters with `$`. Press Tab or Enter to accept. Ctrl-T toggles metadata columns. Long selections wrap onto a second line.
- Mark multiple hosts with Space in Ctrl-O, repeat `--host` or set `search.hosts`. Expanded results align host, age, exit status and duration.
- Ctrl-W deletes the previous word in the picker and host filter. A separate working line appears only for slow operations.
- Ctrl-R ranks fuzzy matches with smart case. Press Ctrl-F to switch modes or use `search --mode` from scripts.
- The picker underlines matching text and shows your position in the expanded list. Expanded Aurora wraps the query inside a padded prompt with a separate status line. Set `motion = "fine"` for animated northern lights or compare all styles with `./dev picker`.

### Changed

- Inline search keeps dim completions at the cursor and moves the hostname into a right-aligned status alongside age, failures and match position. Status fields disappear as space runs out.
- Group pending commands by encoded size and count during sync. Large backlogs produce fewer files, and small updates still flush immediately.
- Update AES-GCM to 0.11.1 and SHA-2 to 0.11.3 while preserving journal compatibility and import IDs.

### Fixed

- Queue shell captures and stagger journal lock retries to reduce skipped commands during bursts of writes. The one-second hook deadline still applies.
- Aurora keeps its animation timing while you preview or save picker settings. Changing motion starts the new effect.
- Recheck peer access before accepting or copying commands. Refresh fuzzy matches after history changes in the host chooser.
- Use the first PowerShell executable match when several Recursh installations are on PATH.
- Reuse verified batches on incremental sync, stream publication and shorten the journal lock during purge.
- Skip known text mismatches on fuzzy query extensions and filter before ranking.
- Distinguish unknown imported durations from measured zero. Unknown durations are null in JSON.
- Keep search usable with invalid settings. A broken config or scope uses the default global search.
- Status lists captured and imported executions separately.
- Remove blank lines from release checksums and verify them with shasum.
- Pass the release PR token to release-plz through `GIT_TOKEN`.

## [0.0.3] - 2026-12-21

### Added

- In the picker, local scope matches only the current hostname. Press Ctrl-O to choose global, local or a recorded hostname without editing your query.

### Changed

- Update the pinned Indicis dependency to 0.0.4.

## [0.0.2] - 2026-12-21

### Added

- Press Right Arrow to edit a match at the shell prompt.
- Choose a compact, inline or expanded history prompt. Configure the host label, result position and optional Aurora effects.
- Status, search, history and stats adapt to the terminal width.

### Changed

- Press Ctrl-R again for older matches, Ctrl-S for newer matches and Ctrl-O to switch scope.
- Held arrows reuse search results and redraw changed lines.
- Search independent history blocks together with Indicis 0.0.3. The first search rebuilds old cache blocks in place. Journal and backup formats are unchanged.
- Read execution details as needed from a compact binary cache to reduce memory use.

### Fixed

- Prevent Fish from skipping commands when timestamp calculations produce fractional microseconds.

## [0.0.1] - 2026-12-21

### Added

- Encrypted shell history with live Ctrl-R search for Zsh, Bash and Fish. PowerShell support is experimental.
- Search by command fragments, project, host, directory, session, time, duration and exit status.
- Local imports from Atuin, Bash, Fish and Zsh.
- Automatic unlock with Secret Service or Keychain and a passphrase option for headless Linux.
- Optional device pairing, encrypted directory sync, offline recovery and purge.
- Yearly recaps with a synthetic demo, text summaries, offline HTML and NDJSON export.
- Developer commands for local checks, isolated shell tests and Husky hooks with optional Aide decision sharing.
- Linux and macOS releases, a rolling `recursh-git` package and automated `recursh-bin` publication to the AUR.
