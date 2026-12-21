# Pairing and offline recovery

The current protocol is experimental. Use synthetic history. One installation can join one group with one owner. There is no fixed device count. Each signed roster, encrypted batch and private membership record must fit within 32 MiB. Each recipient adds key wrapping work and increases the batch size. The practical group size depends on the encoded keys and history payload.

## Pair two installations

Each device runs its own local installation. Confirm `recursh status` reports unlocked. Use `recursh status --verbose` on both machines. Copy or synchronise the **data** directory in both directions with a directory transport such as Syncthing. Never share state, config, credential stores or offline keys. Avoid symlinks and overlapping directories.

1. On the owner, run `recursh devices create`. Read the full local fingerprint directly from the trusted screen.
2. Once the roster reaches the second machine, run `recursh devices join OWNER_FINGERPRINT` there. This creates a signed request for that specific group version. Compare the full fingerprint of the requesting device on a trusted channel.
3. Once the request reaches the owner, check `recursh devices pending` and the existing audience with `recursh devices`. Run `recursh devices approve REQUESTING_FINGERPRINT` only if you intend to grant the device future read and write access. A request expires after 24 hours and becomes unusable when the roster changes.
4. After the updated roster arrives, run `recursh sync` on the joining device and any other existing peers. Check `recursh devices` before publishing. A roster change advances the local publication cursor, keeping earlier unsent executions private. An invitation based on an older roster needs to be issued again.
5. Run some synthetic commands and then `recursh sync` on the writer. When the batch reaches the other installation, try `recursh search example`. Search, Ctrl-R, history and stats include verified peers by default after enrolment. Use `--local` or export `RECURSH_SCOPE=local` to narrow the scope. Use `--shared` to override a local default. If a shared read fails verification, use local scope while investigating.

Without creating or joining a group, all capture stays local. Creating a group makes this installation its owner. Joining pins the owner and requests approval. New groups use automatic publication. On the first eligible capture and again on activity at least 60 seconds after a successful flush, the hook tries to publish encrypted batches. Run `recursh sync` to process membership and flush immediately, especially before leaving a machine. It does not transfer files over the network. Check local progress with `recursh sync --status`. The last sync time does not confirm delivery.

Use `recursh sync --manual` to require a manual flush. Earlier installations remain manual. Enabling `recursh sync --auto` starts at the current journal end, leaving any unsent backlog private. A larger membership also starts a new publication window. Use a leading space or private mode for sensitive commands.

Use `recursh devices info` to inspect your identity and `recursh devices rename laptop` for a private label. Both commands also accept a device before the name or as the only argument to info. Select by unique alias or fingerprint prefix of at least eight characters. Approval and revocation require full fingerprints. Labels never change signed keys or recorded hostnames.

## Checkpoints and search controls

Each successful publication writes a signed writer inventory with a monotonic sequence, issue time, membership revision and batch digests. `recursh devices info NAME` reports the last available checkpoint and missing file count. Issue time is Unix seconds. Missing files can indicate an in-progress transfer. Global searches fail closed on missing listed objects or rollback of a previously observed checkpoint. Use `--local` while investigating. Readers verify batch content separately. A first-time reader cannot tell whether the transport has withheld an entire newer checkpoint. Legacy writers with no observed checkpoint have unknown completeness.

`recursh devices exclude NAME` removes a peer from this installation's search scope. `recursh devices include NAME` restores visibility. Neither changes publication recipients. Upgrade all writers together before relying on checkpoints. Older clients cannot update inventories.

## Trust and limits

Each installation generates separate Ed25519 signing and age recipient identities. The local journal key protects both private identities. The fingerprint binds the public keys and opaque writer ID. The hostname is display metadata. The owner signs a growing ordered roster. A member signs a request covering the pinned roster, its keys, a nonce and expiry. Local state pins the last accepted roster. Use the fingerprints on both machines, since a directory transport cannot vouch for identity.

Each immutable batch uses age authenticated encryption with a fresh file key wrapped for the approved recipients, plus the writer's recovery recipient if configured. The writer signs the ciphertext and membership reference. Shared reads validate content addresses and signatures against accepted rosters, screen events and deduplicate by writer and event ID. Membership, signing identifiers, object sizes and timing remain visible. Local search never automatically executes a result.

The owner can run `recursh devices revoke FINGERPRINT`. Writers stop addressing new batches to that device once they see the signed update. Each remaining writer replaces its own available batches on adoption, preserving earlier audience boundaries. Shared searches exclude revoked writers. An offline writer may continue using an old roster until it receives the update. A transport can delay or withhold objects.

`recursh audit` reports counts and flagged IDs without printing commands. Use `recursh history --json` to identify an original local event. Preview with `recursh purge --event ID --dry-run` and omit `--dry-run` to apply. A purge replaces that journal frame with encrypted padding and rewrites matching available published batches. Signed markers suppress replay of those events on shared reads while the markers are present. A purge cannot recall older copies, backups or restored imports. Restore and verify consult signed deletion markers from the local exchange and a supplied exchange source. Recovery from an isolated old snapshot without those markers can bring back deleted commands.

## Offline recovery

Generate one independent key per installation. Choose a new file on a private offline volume with Unix file permissions, outside the exchange and private state. The key file is a plaintext bearer credential. Keep it separate from backups. Anyone with both can recover covered history.

```sh
recursh recovery create /media/offline/recursh.key
recursh backup /media/backup/history-001.recursh
recursh recovery verify --recovery-key /media/offline/recursh.key
recursh recovery verify /media/backup/history-001.recursh --recovery-key /media/offline/recursh.key
```

Create writes a new key with owner-only permissions and saves its public recipient locally. It does not copy past history. Backup writes a new signed encrypted snapshot of the original local writer's entire committed journal. Choose a fresh filename for each snapshot. Verify checks the signature, decryption and records. Repeat backups as the journal grows. Earlier imports and other writers are outside this snapshot.

On a fresh unlocked installation, restore once from the snapshot.

```sh
recursh restore /media/backup/history-001.recursh --recovery-key /media/offline/recursh.key
```

Alternatively pass a copied exchange directory in place of the snapshot to verify or restore **that writer's published batches created after recovery was configured**. This excludes unsent events and other devices' records. There is no completeness check. Choose the most complete source before restoring. Restored executions are searchable read-only records and never enter the publication cursor. The replacement keeps its new identity and must pair separately.
