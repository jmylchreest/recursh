# Changelog

## [Unreleased]

## [0.0.3] - 2026-12-21

### Added

- Show the active scope in the picker. Press Ctrl-O to choose global, local or a recorded hostname without editing your query.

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
