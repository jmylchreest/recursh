# Runtime and recovery decisions

## Default process lifetime

Use a short-lived process per completed command and per interactive search. Hold the search view only while the picker is open. A shell hook captures start time and original working directory in shell-local state and submits the completion once via a private descriptor. Restore the original exit status. An interrupted shell may lose an unfinished execution. No credential, command or passphrase in process arguments. Never block the prompt indefinitely. Record a non-sensitive skipped-event count when possible.

No resident Recursh worker by default. [Atuin's daemon](https://docs.atuin.sh/main/reference/daemon/) is optional and provides scheduled sync, history writes and indexed interactive search. Its non-daemon local SQLite search does not incur our encrypted journal opening cost. Compare first search, repeated Ctrl-R, shell overhead, peak RSS and lock contention separately. No timer in a short-lived process can guarantee a final idle flush. Offer explicit sync, opportunistic flush on the next hook and best-effort exit flush.

## Unlock and concurrency

- Linux and WSL use [Secret Service via libsecret](https://gnome.pages.gitlab.gnome.org/libsecret/method.Service.search.html) or a compatible Rust D-Bus client. Look up the exact installation and key generation without requesting unlock. Locked objects can match a search. Require a successful secret retrieval. Treat missing, ambiguous, locked, timed-out and denied as distinct outcomes. Do not automatically provision a replacement identity when the store is offline.
- macOS is a first-release platform. Use a local generic password in login Keychain via Security.framework. Use a stable service and installation account identifier, avoid synchronising the item and request noninteractive access in hooks. Test signed binaries, upgrades, locked Keychain, sleep, fast user switching, SSH and both CPU architectures. Only explicit setup or unlock may request user interaction. [Apple Keychain Services](https://developer.apple.com/documentation/security/keychain-services)
- Obtain credentials before entering a journal write lock. Reads can run concurrently. Initialise an installation with an exclusive local reservation and a durable pending ID. Release the reservation lock before interaction, then reacquire and compare the pending ID before atomic activation. Recover interrupted setup with the same ID. Never silently choose between duplicate secret entries.
- Use a cross-process advisory lock on a stable local lock file for append, dictionary insert, sequence allocation, key generation switch and purge commits. No long keychain, user prompt or network wait inside the lock. Under lock re-read the writer epoch, lock generation and roster version. Discard stale work and retry within a bounded budget. A second writer must see the first writer's dictionary addition. A killed writer must leave a recoverable tail. Never use a synced lock file for distributed exclusion.
- Readers pin a committed snapshot. Before displaying or exporting results check the access generation again. Explicit lock, purge and revocation invalidate active views. A lock signal cannot retract previously displayed text or make an in-flight operation vanish. Checkpoint generations handle concurrent updates, and explicit application lock must inhibit fresh auto-unlocks. Treat an unavailable session signal as unknown. A desktop lock and a locked keychain are distinct.
- Exercise 32 concurrent shell completions, two first-run initialisers, lock during retrieval, simultaneous purge and search, duplicate delivery, killed writers and rotation during publish. Require no duplicate IDs or silent losses, bounded prompt delay and accurate reporting of skipped events.

## Memory and confinement

Keep keys in short-lived zeroising buffers, minimise plaintext copies and avoid caching decrypted history across prompts. Disable core dumps where supported. On Linux evaluate [mlock](https://man7.org/linux/man-pages/man2/mlock.2.html) for small key buffers within system limits and [MADV_DONTDUMP](https://man7.org/linux/man-pages/man2/madvise.2.html) for dedicated sensitive pages. Protecting one buffer does not cover UI strings, scanner allocations, crash handlers or hibernation images.

[Landlock](https://www.kernel.org/doc/html/latest/userspace-api/landlock.html) can restrict future filesystem operations and some network actions on compatible Linux kernels. It does not encrypt RAM, revoke existing file descriptors or isolate a process from every same-user observer. Probe the ABI. Separate local access from publishing, open only necessary resources, close inherited descriptors and explicitly test credential-service IPC. Do not assume that filesystem rules block abstract Unix sockets or all network protocols. WSL availability varies. Keep security properties independent of Landlock on macOS and Windows.

Only consider an opt-in session worker if measurements justify it. Require a private authenticated local endpoint, explicit lifetime and idle bounds, lock notifications, cancellation, memory accounting and an independent threat review. A worker that caches every decrypted command increases exposure even if its keys are locked in RAM.

## When only the synced folder survives

| Remaining capability | Recovery |
| --- | --- |
| Trusted administrator and authorised historical reader survive | Pair a fresh identity and grant accessible generations. These roles can live on different devices. |
| Offline decryption credential survives | Verify the archive against a separately pinned owner fingerprint and restore only generations with matching recipient envelopes. Rebuild local state and start a new group if administrative authority is lost. |
| Only an administrative signing credential survives | It can authorise membership. Without a historical decryption path it cannot restore earlier commands. |
| Only synced ciphertext survives | No decryption. Pairing two fresh installations creates a new trust relationship only. |

Plan an explicit offline recovery kit containing the recovery identity, owner verification material, group identifier and a record of covered generations. Keep it outside replication. Verify recovery after rotation on a blank installation. If password-only disaster recovery is desired, provision a separate passphrase-wrapped recovery identity in advance and analyse offline password guessing risk. The local login password alone cannot recreate a random lost key. A signature authenticates a surviving snapshot but cannot establish that the snapshot is current.
