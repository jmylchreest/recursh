# Installation, pairing and storage decisions

These are requirements for the first implementation.

## First launch

Install a shell hook explicitly. Require no config file, account or network. Set the display name from the OS hostname on each invocation unless overridden. Preserve the observed name separately in each encrypted event. Use a new random signing and recipient identity per installation and keep it through renames. Never derive a credential, path namespace or access decision from a hostname. Restoring the shared folder alone cannot clone the installation.

Follow the [XDG specification](https://specifications.freedesktop.org/basedir/latest/). Use absolute paths, treat empty or relative base values as unset, and substitute the eventual binary name for APP.

| Location | Default | Contents |
| --- | --- | --- |
| XDG_CONFIG_HOME/APP | ~/.config/APP | Optional config.toml, output presets, scanner rules |
| XDG_DATA_HOME/APP | ~/.local/share/APP | Entire portable exchange root. Sealed encrypted objects, signed manifests, public invitations and signed membership updates only |
| XDG_STATE_HOME/APP | ~/.local/state/APP | Private installation state, local key handles, pinned roster, counters, replay protection, encrypted local-only journal and pending operations |
| XDG_CACHE_HOME/APP | ~/.cache/APP | Disposable encrypted index partitions |
| XDG_RUNTIME_DIR/APP | Private session directory if available | Optional user socket and locks. Disable the worker if unavailable. |

Use owner-only directories and files. The entire data root can be shared. Never put private material, mutable files, unapproved local history or executable settings there. Only enabling publication copies eligible records from local state to the portable root. For local-only installations back up the private journal separately. See [platform and path rules](platforms.md). Allow explicit paths, display alias, group and format overrides. Precedence is CLI, application environment, file, defaults. No private keys or passwords in these settings. Prefer an unlocked OS credential store. If unavailable, offer interactive local passphrase setup. Never prompt inside a recording hook or silently persist unencrypted history.

## Pair and revoke

1. Enabling sharing creates a signed public invitation in the exchange folder with a random request ID, expiry, device public keys and proof of possession. The advertised name is optional and visible to anyone reading the folder. Use a short fingerprint by default on untrusted storage. A request confers no access.
2. `devices list --pending` lists discovered invitations. `pair laptop` resolves a unique advertised alias or asks for the fingerprint. Unlock the local credential via the OS credential store or a local terminal prompt. Compare both identities on the two screens using verified fingerprints or QR before approval. A local password alone cannot authenticate a peer. Never send it to the peer or store it in the folder.
3. Require the group administrator to sign the new roster, verify the requesting device's acceptance, consume the invitation once and persist the highest accepted version. Use one administrator initially with offline recovery. Ordinary paired devices cannot add another reader. A new member sees subsequent history, with explicit opt-in for historical backfill. Pairing joins a sharing group, so preview the full audience first.
4. `revoke DEVICE` removes membership for both reading and writing. Immediately invalidate cached access, stop uploads under the old roster, and issue a new signed generation excluding the device. Re-encrypt pending batches, all affected current shared indexes and retained active history with fresh data keys. Rebuild private caches from authorised inputs. Simply deleting a recipient slot cannot protect an old data key already obtained.
5. Stage and verify replacement generations before switching the signed checkpoint. An authorised remaining holder must be able to repack an absent writer's data. Preserve original signed event provenance, immutable IDs and purge markers in administrator-signed replacement manifests. Track unavailable objects, retries, acknowledgement and retirement separately. Resume safely after interruption. Report outstanding peers and old ciphertext rather than claiming completion on enqueue.
6. A disconnected writer cannot observe revocation immediately. After reconnect it must refresh policy before publishing. For strict revocation use an online authority for each release of data or suspend shared publication while disconnected. Independent folder transport cannot enforce instantaneous global revocation. Remove storage access separately. Revocation cannot recall downloaded history.

## CLI key slots and portability

Separate two kinds of key wrapping. Use an established [age recipient implementation](https://docs.rs/age/latest/age/) to encrypt sealed objects to multiple device recipients. Manage local unlock slots separately. A versioned local envelope references independent ways to unlock the device identity, such as Secret Service, locally passphrase-protected storage or explicit offline recovery. Do not mix age passphrase and device recipients in one age file. Require successful test unlock before removing the last working slot.

Define a provider interface to enumerate opaque slots, create, unlock, rotate, remove and lock. Bind each slot to the installation and version. Distinguish unavailable, locked, rejected and corrupt. Use maintained library implementations and review the envelope format before storing live secrets. All wrapping, pairing and recovery belong to the CLI. A future WASM adapter is optional and has no bearing on the format. Keep an ordinary reader's unlock slots separate from the administrative recovery credential.

Test a copied invitation, spoofed names, stale roster rollback, two devices with identical names, interruption midway through revocation, a queued pre-revocation upload, a locked provider and a peer that already copied old data.

## Repeated commands and statistics

After scanning, intern exact command bytes once per writer and sharing-policy partition in the logical store. Use opaque dictionary IDs. Store each execution as an independent event referencing the command, directory, session, shell descriptor (including executable), writer, observed hostname, timestamp, duration and outcome. Intern directories in a separately indexed dictionary as specified in [platform and path rules](platforms.md). Intern other repeated metadata within its own partition. Verify equality on lookup. Do not trim whitespace, fold case, normalise quoted strings or publish guessable hashes. Preserve commands across shell sessions. Serialise concurrent interning to avoid duplicate definitions.

Include encrypted dictionary dependencies in signed checkpoints. Delay visibility of an event if a dependency is missing. Periodic snapshots, backfill and separate encryption groups can require physical copies. Never grant an entire old dictionary when sharing a subset. Repack only authorised entries. Purging an execution removes its reference and updates counts. Reclaim command text after the last live reference is removed. Offer an explicit preview to purge all matching executions of a sensitive command.

- `stats top` counts eligible executions by exact full command. Offer separate executable grouping for parsed simple invocations, with unclassified shell expressions clearly labelled.
- `stats repeats` counts consecutive repeats within the same writer and session. A run of four contributes three repeats. An intervening different command ends the run, even if filtered from display. Show longest run separately.
- Apply source permissions, purge and time bounds before counting. Never count replayed event IDs twice. Merge identical text across approved writers for display. Order ties by latest eligible execution then exact bytes. Report partial coverage when writers are unavailable.

## Output contract

Return typed records from application services. A common renderer accepts record streams, schema version, selected fields, ordering, time zone, time and duration formats, colour policy and named templates. Share fields across history, hosts, status, stats, audit and purge. Permit per-command presets. Support table, plain, JSON, streaming NDJSON, CSV and explicit NUL-delimited command output. Preserve machine-readable timestamps and numeric durations. Keep field names stable across locales. Handle broken pipes and escaping. Write diagnostics to stderr and data to stdout. No terminal escapes in structured output.

Apply authorisation and redaction before rendering. Templates can reference only approved fields and never run shell code. Audit records expose IDs and rule names only. Test multiline commands, non-ASCII text, CSV quotes, missing fields, terminal escapes, locked hosts, cancellation and empty streams. Snapshot each format and round-trip structured records.
