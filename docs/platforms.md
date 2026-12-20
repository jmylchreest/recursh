# Portability, unlock and directories

## What moves

The entire XDG_DATA_HOME/APP directory is the exchange format. A peer can copy it byte for byte between operating systems. Only finalised, shareable objects enter it. Use lowercase ASCII opaque filenames, fixed path depth, versioned platform-independent serialisation and explicit path encodings inside encrypted records. Reject symlinks, traversal, case collisions, oversized files and unsupported versions. Stage writes in a private sibling on the same volume, or use a separate staging area and publish a verified manifest last when atomic moves are unavailable. Never rely on transport locks, permission bits or arrival order. Copying the root cannot convey membership, execute configuration or clone a writer.

The private journal and device state live outside this tree. A full backup must also account for local-only records and recovery material stored separately. On an empty machine initialise a fresh identity, verify its pairing request from a trusted device and explicitly grant historical access if needed. For disaster recovery keep a tested offline recovery credential separate from synced files. Never start writing as the original installation after restoring its journal.

### How wrapping helps

A signed pairing request proves possession of the new device key. Check the fingerprint independently before accepting. Wrapping makes the same encrypted data usable by multiple authorised devices without sharing an unlock password. A recipient added to a new age object can open it with its own identity. Existing sealed objects require an explicit backfill in this design. Do not promise in-place header edits.

For cheap historical grants, benchmark a second design before settling the format. Keep one independently encrypted archive key per group and membership generation with separate signed recipient envelopes. Use audited library interfaces. A trusted holder can grant a selected generation to a new device by adding a wrapped copy of its key without rewriting every segment. An entire generation is the smallest grant in this scheme. Use new encrypted packs for narrower grants. Compromise exposes that generation, so rotate on membership changes and re-encrypt active holdings on revocation. Reject stale or unsigned envelopes. Local passphrase changes only rewrap a local identity. No private signing identity or local password enters the exchange.

## Unlock without repeated prompts

Atuin documents a [local encryption key](https://docs.atuin.sh/main/guide/sync/) and a [persisted server session](https://docs.atuin.sh/18.17/configuration/config/). Local history queries use its SQLite history store. Here the local journal is encrypted too.

- Prefer an already unlocked OS credential service. Use explicit foreground unlock when no suitable store is available. A session worker is deferred pending benchmarks. Restrict its local socket or named pipe to the user. Do not export keys in environment variables or shell command lines. Limit idle lifetime and invalidate results on lock, logout or explicit lock. An unlocked account or compromised peer remains a risk.
- No background worker required for OS-backed one-shot operations. With neither service nor worker, allow explicit interactive unlock per foreground invocation and report locked status to hooks. No prompts from hooks, silent plaintext fallback or claims of automatic lock detection on unsupported platforms.
- Default to Linux Zsh, with Bash and Fish next. Use Secret Service when present. Treat each [WSL distribution](https://learn.microsoft.com/en-us/windows/wsl/interop) as its own installation. Keep mutable files on its Linux filesystem. Support WSL without systemd or a desktop keyring. Never assume a Windows lock event reaches Linux. Test idle expiry, suspend and guest shutdown.
- Native Windows uses per-user local app data with sibling exchange, state, config and cache roots. Consider [user-scoped DPAPI](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata) for local custody. Avoid machine-wide scope. Plan PowerShell 7 and [PSReadLine](https://learn.microsoft.com/powershell/module/psreadline/set-psreadlineoption) first, then validate Windows PowerShell 5.1 separately. Chain existing hooks and key bindings. Capture acceptance, completion and failure separately. Preserve exit state and represent unknown outcomes explicitly. Warn about independent plaintext shell histories. Never change their settings without consent.
- Support macOS on Apple Silicon and Intel with Zsh and login Keychain from the first release. Test noninteractive access, SSH and headless failure. Verify the same sealed fixtures across Unix, WSL and Windows. Exercise offline pairing, clean recovery and revoked-device restore. These are targets, not validated implementations.

## Directory dictionary and index

Capture the working directory before execution so a cd command is attributed to its origin. Store the absolute physical directory when obtainable plus the original logical shell path when different. Prefer native cwd data and avoid repeated filesystem walks. Never resolve paths on the receiving machine. Preserve an unresolved marker on permission errors, deleted directories or inaccessible shares. No blocking network resolution from a prompt hook.

Intern each distinct physical path once within writer, protection group and filesystem namespace. Reference it by directory ID from executions. Keep logical aliases separately per event so historical symlink targets stay accurate. Index physical paths and logical aliases, and keep directory-to-event postings for filtering, counts and recency. Exact directory search uses physical identity when available. Support explicit logical and component-boundary subtree searches. Avoid plain string prefix confusion between repo and repo-old. Purge orphaned aliases and postings.

Preserve native path semantics and round-trippable non-UTF-8 Unix names. Respect volume-specific Windows case rules, UNC paths and junctions. PowerShell provider locations such as Registry are typed locations with no filesystem realpath. Use the shell location rather than assuming the process cwd is identical. Never merge equal path strings across machines or equate a WSL mount with a Windows volume automatically. Offer explicit workspace mapping, such as a named project spanning different roots. Test symlink retargeting, same basename on different hosts, drive-relative paths, unavailable UNC shares, case-sensitive volumes and failed cd.

## Recovery on a replacement machine

Treat the synced root as an encrypted archive. It is insufficient by itself to unlock history or prove which membership version is latest. Rebuild the following state after confirming authenticity with a trusted administrator or offline recovery material:

1. Create fresh local writer and recipient identities, including a new sequence namespace. An existing hostname is only a label. Never infer identity from a matching name.
2. Re-pair using the verified fingerprint. Choose historical access explicitly. A trusted holder must grant each allowed generation or supply repacked history. If all devices are lost, recovery requires a separately backed-up decryption identity covering the relevant generations. Administrative recovery is a separate capability. Without that authority, restore readable records into a fresh group.
3. Validate the pinned roster, signed checkpoints, replacement manifests and purge markers before accepting batches. Compare current checkpoints with another peer if possible. Report old snapshots and incomplete coverage. Rebuild host aliases from observed names, directory and shell dictionaries, postings, statistics and caches while preserving original execution IDs.
4. Retire or revoke the old writer independently. Local-only events, unpublished changes, personal aliases and local preferences require separate backups. Without an authorised reader or recovery key the archive remains unreadable.

Test a blank replacement, same hostname, missing recovery key, partial backfill, stale snapshot and a device with no remaining administrator. A copied directory alone must never grant access.

## Session unlock flow

At setup the CLI generates a local random wrapping key and saves it as a secret in the user's credential store. Use a random opaque lookup reference and keep the wrapped device identity in private state. With Windows user-scoped DPAPI, protect local key material directly. No login password or raw private key is copied to the sync directory.

At first use query the service without an interactive unlock. If the user has already unlocked the relevant item and the application has access, retrieve the wrapping secret, unlock the device identity and open authorised archive keys. Drop transient material promptly. Request the credential per invocation and retain it only for the foreground operation. See [runtime decisions](runtime.md). A screen lock does not necessarily lock a keyring. Invalidate worker state on lock and explicitly inhibit automatic reopening until the session is unlocked. If the service is unavailable, locked or requests consent, return a distinct status from hooks. Only an explicit foreground unlock can present an interactive prompt.

An unlocked service can grant other applications in the same user session access. It does not authenticate the local caller as the intended binary in every implementation. See [Secret Service locking](https://specifications.freedesktop.org/secret-service/latest/unlocking.html) and [prompt handling](https://specifications.freedesktop.org/secret-service/latest/prompts.html).

## Shell dictionary

Use one logical command index across shells in each writer and protection partition. Distinct installations, including separate WSL distributions, retain their existing boundaries. Add execution postings keyed by shell ID, executable ID and session ID. Filter before command deduplication and top-K. Default to all eligible shells with visible source labels. Offer current-shell-only filtering and a mismatch warning on selection. Never auto-run or translate a cross-shell command.

Intern a shell descriptor once per distinct combination of family, version, observed executable path, resolved executable path when available and invocation mode. Reference it from the session and allow a per-event override. A nested shell or exec replacement starts a new descriptor binding. Store the shell hosting the hook, not the program launched by the command. For a Zsh command invoking Bash, Zsh is the source. Use shell integration metadata and native process information where available. Neither SHELL nor argv[0] alone proves the active interpreter. Preserve unknowns for old imports and unavailable executable paths. Never capture the complete environment, startup arguments, environment variables or shell configuration.

Expose shell family, version and executable in structured output, templates, filters and statistics. Keep command bytes shared across shells, but preserve counts and recency per execution. Test identical commands in Bash and Zsh with Bash newest, filtering to Zsh, distinct executables with the same basename, symlinked interpreters, nested shells, PowerShell on Windows and records with unknown metadata.
