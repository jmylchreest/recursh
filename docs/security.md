# Security and limitations

Recursh encrypts its journal, cached search blocks and shared batches. Commands and paths are readable while you use them. A compromised device, another process with access to your credentials or an approved peer can expose history.

## Keeping commands private

- [Pause capture](../README.md#search-from-the-command-line) with `RECURSH_PRIVATE` or enable your shell's history-space exclusion (for example `HIST_IGNORE_SPACE` in Zsh or `HISTCONTROL=ignorespace` in Bash) before running sensitive commands. Nonblank commands with leading whitespace are recorded by default. The built-in filter catches some credential patterns and can miss others.
- Check what your shell and other history tools record independently.
- Treat JSON, NDJSON and HTML exports as private. Avoid putting secrets in search arguments, which can appear in process listings.
- Run `recursh lock` to stop capture and unattended reads. Locking the desktop does not necessarily lock Recursh. See [key custody](local.md#key-custody).

## Sharing and recovery

Only synchronise the data directory. Keep private state, credentials and recovery keys separate. The transport can observe file sizes, membership and update timing. It can also delay or withhold files. Check both fingerprints through a trusted channel before approving a device.

A journal backup covers local captured commands. Keep separate copies of original imports. Test recovery before relying on a backup. See [pairing and recovery](sharing.md).

## If a secret was recorded

Rotate the secret first. Run `recursh audit` to review flagged event IDs. Preview a removal with `recursh purge --event ID --dry-run`. Purging cannot recall copies someone already made.

If a device is lost, revoke it from the owner and sync the remaining devices. Offline writers may still use an older roster. Revocation cannot make previously readable history private again.
