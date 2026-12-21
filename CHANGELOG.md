# Changelog

## [Unreleased]

### Changed

- Rebuild old search cache blocks in place using a compact binary format. Search reads execution details as needed.
- Search independent history blocks together with Indicis 0.0.2 to speed up queries across devices.

### Added

- Terminal-width tables for status, search, history and stats. Long hostnames and paths stay visible.
- Encrypted shell history with live Ctrl-R search for Zsh, Bash and Fish. PowerShell support is experimental.
- Configurable history prompt with inline, compact and expanded layouts. Ctrl-R finds older matches, Ctrl-S finds newer ones and Ctrl-O switches scope. Held arrows reuse search results.
- Search by command fragments, project, host, directory, session, time, duration and exit status.
- Local imports from Atuin, Bash, Fish and Zsh.
- Automatic unlock with Secret Service or Keychain and a passphrase option for headless Linux.
- Optional device pairing, encrypted directory sync, offline recovery and purge.
- Yearly recaps with a synthetic demo, text summaries, offline HTML and NDJSON export.
- Developer commands for local checks, isolated shell tests and Husky hooks with optional Aide decision sharing.
- Linux and macOS releases, a rolling `recursh-git` package and automated `recursh-bin` publication to the AUR.
