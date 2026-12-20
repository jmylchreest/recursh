# Security and desktop integration

## Trust boundary

Protect command content, paths and observed hostnames against an untrusted storage peer, lost locked storage and accidental publication. File counts, sizes, update timing and pseudonymous writer relationships may remain visible. A compromised unlocked endpoint, an enrolled reader or a shell's independent history file can expose plaintext. No promise of remote erasure or total secret detection.

See the [pairing, key slot and re-encryption lifecycle](defaults.md) and the [shared optional scanner](https://github.com/jmylchreest/indicis/blob/main/docs/secrets.md).

## Device keys and recovery

Prototype with the Rust [age multi-recipient API](https://docs.rs/age/latest/age/struct.Encryptor.html). Use the library's file-key wrapping and authenticated encryption. Encrypt each published segment locally for its writer, explicitly enrolled recipients for that sharing group and an optional offline recovery recipient. A writer needs only recipient public keys to publish. The storage service holds no private keys. Use a maintained signature library separately for writer authentication, covering format, group, writer, epoch, object identity and encrypted bytes. Encryption to public recipients alone does not authenticate who wrote the file.

- Pin an owner-approved device roster locally. Verify key changes out of band. Never trust an auto-discovered recipient key. Separate personal and work groups at capture time.
- Device B decrypts A's segment with B's own private identity. A and B can publish independently. New readers receive future segments only unless an authorised reader deliberately re-encrypts historical data with preserved provenance and event IDs.
- Revocation also triggers replacement of affected active objects and pending uploads with fresh keys. Removing a reader changes future recipient sets after writers learn the change. Offline writers may publish under stale policy. For sensitive groups require a current roster before publication and hold pending data locally if it expires. Old ciphertext and exported plaintext cannot be recalled.
- Test recovery on a clean device before relying on it. Loss of every authorised identity loses the history. Keep the recovery identity offline. Measure per-recipient overhead before considering group key management.
- For frequent writes benchmark an encrypted framed local journal separately from sealed distribution batches. Choose a reviewed library format with crash recovery and explicit truncation handling before enabling real capture. Never spill plaintext to scratch, debug logs or a persisted search cache.

## Local credentials and session lifetime

Use [platform unlock adapters](platforms.md). The CLI owns the key envelope and every membership operation. Keep only opaque identifiers in [lookup attributes](https://specifications.freedesktop.org/secret-service/latest/lookup-attributes.html). Evaluate access by other same-user processes before relying on unattended unlock.

When locked, clear decrypted index state, suspend reads and skip capture with a visible status unless an independently reviewed public-key-only recording path exists. No silent plaintext fallback. Test lock during query, failed unlock, logout and headless operation. Do not synchronise the Rosec vault as part of history.

Use shell hooks for actual command text. The [systemd OSC 3008 integration](https://github.com/systemd/systemd/blob/main/profile.d/80-systemd-osc-context.sh) signals shell and command boundaries to terminals. [Journal metadata](https://www.man7.org/linux/man-pages/man7/systemd.journal-fields.7.html) describes logging processes and does not reliably reconstruct typed pipelines, builtins or shell syntax. Never scrape or send history to journald. Consider a systemd user socket for an optional warm worker and timers for publishing or audit. Preserve existing hooks and shell exit status. No dependency on systemd for file exchange.

## Prevention and remediation

The Indicis provider currently returns Disabled. No detector is active. Make that visible in status and audit. Reject writes when policy requires scanning and the provider cannot perform it. The measures below are targets for a future active provider.

1. Apply leading-space opt-out, private session, directory and command deny rules before storage. Pass sensitive input through a private descriptor, avoid process arguments and logs. Scan command and metadata including multiline values, URL credentials, environment assignments, known token formats and private key markers. Default to dropping high-confidence matches. Scanner failure skips recording and increments a non-sensitive counter.
2. Run fast bounded in-process checks at write and import. Recheck before publishing previously staged data when rules change. Never run a subprocess on every command. Treat imported history as untrusted text.
3. Offer an offline audit of all authorised segments with versioned rules. Evaluate [Gitleaks stdin](https://github.com/gitleaks/gitleaks) as a batch adapter using synthetic fixtures. Disable network verification and raw reports. Output only event IDs, rule IDs, source IDs and counts. Test that neither stdout nor stderr, temporary files, crash reports or logs contain the synthetic canary. No secret values in filenames or CLI arguments.
4. Provide one user action, `purge --event ID`. Immediately invalidate results and caches, distribute a signed purge marker to authorised replicas, rewrite affected segments without the event and retire superseded ciphertext. Authorise only the original writer or delegated owner. Preserve minimal ID-only markers through replay and compaction to prevent reappearance. Ask before expanding to other matching events.
5. Report local completion, pending replicas, acknowledged replicas and inaccessible copies separately. Never interpret inaccessible records as purge targets. Prioritise markers before indexing restored data. Old backups, offline devices, native shell history and previous exports may survive. Rotate an exposed credential promptly.

### Aide regression cases

Adapt synthetic examples from [Aide scanner tests](https://github.com/jmylchreest/aide/blob/main/aide/pkg/secrets/redact_test.go) and [shell parsing](https://github.com/jmylchreest/aide/blob/main/aide/pkg/secrets/shell.go). Independently scan command, cwd and other fields so quoting cannot bleed between them. A standalone safe placeholder differs from a placeholder followed by literal text. Test mixed quoting, escaped whitespace, multiline assignments, curl argument forms, Basic credentials, repeated and encoded copies in metadata. Never expand shell variables or evaluate input. For a possible credential with uncertain boundaries, skip the entire execution before staging. Record only static reason codes. Test false positives on variable references, placeholders and ordinary flags. An uncertain retrospective finding is a review item, never an automatic purge.

## Fast index admission

Keep independent device keys. During initial setup generate the local keypair and create a sharing group. A trusted device approves a new public identity once. The main configuration holds public identifiers, a local credential reference, exclusions and freshness policy. Never put shared secret material in synced config. Keep the multi-recipient segment model described above. A shared long-lived decryption secret is unnecessary.

Publish a small signed descriptor per writer, group and recipient generation with the immutable index or batch digest, policy version and a bounded multi-recipient encrypted header containing the matching identifiers. Bind the header and payload to the same approved recipient set at production. Split generations when membership changes. Cache separate decisions for historical generations. Successful header decryption is an eligibility check, never proof that every block is intact.

1. At ingestion validate the signed descriptor against the pinned roster and local policy. Untrusted, disabled and revoked writers are ineligible. Checkpoint freshness remains independent of access.
2. On explicit unlock, try just the small header for each eligible generation. Validate its contents against the signed descriptor. Distinguish locked, no access, corrupt, pending, stale and ready. Check each actual segment when opening. Fail closed on inconsistency. Never prompt in Ctrl-R.
3. Maintain an in-memory set of ready partitions keyed by descriptor digest, roster generation, policy revision and unlock session. Intersect with query scope and freshness before opening cursors. On lock, revoke, purge or policy changes cancel affected queries, clear results and drop decrypted state. Never persist a positive access decision across a lock.
4. Measure cold unlock separately. Target under 1 ms p95 for warm eligibility across 100 writers, zero keyring calls and zero segment reads per keystroke. Test wrong recipients, malformed headers, expired policy, a lock during a query and mixed historical access.

## Lost device response

Use full-disk encryption, automatic screen locking and a key provider that actually locks with the session. Verify the lock signal and cache invalidation. Keep roster administration and recovery separate from everyday writer credentials. A stolen unlocked laptop or copied private identity can reveal every accessible historical segment. A session lock alone cannot guarantee protection.

From a trusted device revoke the lost writer and recipient, revoke storage credentials and transport peer access, issue a fresh roster and require acknowledgement before resuming sensitive publication. Reject new submissions under the stolen identity after the last known good checkpoint. Re-encrypt pending data for remaining recipients. For high-risk groups require short-lived authorisation to publish and queue locally on expiry. Rotate credentials present in exposed history, review recent batches and enrol the replacement as a new writer. A disconnected device cannot be remotely guaranteed to erase data. Stronger online-only unlock trades away offline access.

See [OWASP cryptographic storage guidance](https://cheatsheetseries.owasp.org/cheatsheets/Cryptographic_Storage_Cheat_Sheet.html) for key lifecycle and separation.
