# Pairing and offline recovery

Recursh works locally until you create or join a group. Each installation can belong to one group. The owner approves and revokes devices.

Use sample commands to test this experimental feature. Pairing lets other members **read and retain** commands you publish. Keep sensitive commands out of capture.

For optional relay-based discovery, PAKE pairing, and bounded dead-drop catch-up (which works alongside standard file-based pairing using the same signed roster), see [crates/relay/README.md](../crates/relay/README.md) and [relay.md](relay.md).

## Pair two installations

Run `recursh status --verbose` on each machine. Unlock both installations. Use a tool such as Syncthing to synchronise the **data** directories in both directions. Never share state, config, credentials or recovery keys. Keep the directories separate and avoid symlinks.

Recursh writes files for your transport to deliver. Wait for those files to arrive between steps.

| Where | Command | What to check |
| --- | --- | --- |
| Owner | `recursh devices create` | Read the full fingerprint from the owner's screen. |
| Second machine | `recursh devices join OWNER_FINGERPRINT` | Compare the second fingerprint with the owner over a trusted channel. |
| Owner | `recursh devices pending` | Verify the full fingerprint. Requests expire after 24 hours or a membership change. |
| Owner | `recursh devices approve REQUESTING_FINGERPRINT` | Approval grants access to future publications. |
| All other members | `recursh sync` | Run `recursh devices` to check membership. |

Run `echo shared-example` on the first machine, then `recursh sync`. Once the files arrive, try `recursh search shared-example` on the other machine.

## Identify devices and files

Run `recursh devices pair` for instructions specific to this installation. On a new machine, `recursh devices pair OWNER_FINGERPRINT` is equivalent to `devices join`. Always verify full fingerprints on both machines before approval.

`recursh devices` shows a table in a terminal and a line when piped, retaining full fingerprints either way. `recursh devices create` and `recursh devices approve` follow the same rule. Add `--json` to `recursh devices` or `recursh devices files` for a stable machine format. `recursh sync --status` shows the local backlog and the same listing, so it too is a table on a terminal and a line when piped. Complete means every batch in the last signed checkpoint is present here. It cannot confirm remote delivery or whether a newer checkpoint exists, and presence is not authentication: only the batches an inspection examined are checked against their hashes.

The local hostname comes from the OS. Recursh keeps peer names and execution times in encrypted private state, keyed by writer. Each inspection examines up to four batches per device, newest first, skipping any that exceed the remaining read allowance of 32 MiB per device and 64 MiB across the peers in one command. This device's own probes only verify, so they draw on a separate allowance and never delay a peer's names. The newest observed execution determines the displayed name. Both limits can defer examination to a later run, so a large initial sync, a large group or a hostname selector can need more than one inspection to catch up. No plaintext hostname is added to exchange files.

Only batches the pinned checkpoint still lists contribute a name, so purging or retiring an object also drops the hostname it carried. A name is therefore shown only while that device's signed checkpoint can be read; a rename keeps working because the batch that carried the old name is still listed. Revoking a writer deletes its cached names, both on the owner and on the revoked device once it learns of the removal. A batch whose contents no longer match its hash is reported as `unauthenticated` rather than complete, for this device as well as its peers, and stops consuming examination slots until the file changes again. Hostnames outside letters, digits, dot, dash and underscore are shown as a dash and cannot be used as a selector. An inspection pins the checkpoint it read and may rewrite that private name cache; it never writes to the shared data directory.

A dash indicates an unknown name or count. If a previously seen checkpoint disappears or rolls back, the status column identifies the problem and no hostname is shown, because nothing can vouch for it. `busy, retry` means an import holds the checkpoint lock; the listing stays read-only and never waits for it. Private aliases stay local. Use a fingerprint prefix of at least eight characters when names collide.

```sh
recursh devices info workstation-example
recursh devices files workstation-example
recursh devices files
```

These read-only commands accept observed hostnames. The file listing groups signed checkpoints and their current batches by writer and flags missing or unauthenticated batches. A peer with a damaged checkpoint reports its status instead of aborting the listing. The first part of each filename is the group owner's fingerprint. Each checkpoint includes the writer ID in its name, while each batch uses its content hash. Leave files in place so older clients and Syncthing can still find them.

## Control publication and search

New groups publish automatically. The hook tries to flush on the first eligible capture and on activity at least 60 seconds after a successful flush. No timer runs while the shell is idle.

| Command | Effect |
| --- | --- |
| `recursh sync` | Process membership changes and flush pending commands now. |
| `recursh sync --status` | Show the local backlog, mode and the device listing. This cannot confirm delivery. |
| `recursh sync --manual` | Wait for explicit sync before publishing, then report the backlog and device listing. |
| `recursh sync --auto` | Start automatic publication at the current journal end, then report the backlog and device listing. Older unsent commands stay private. |
| `recursh devices pair` | Show the pairing steps for this installation. |
| `recursh devices pair OWNER` | Request access, exactly as `devices join`. |
| `recursh devices info NAME` | Show identity, observed hostname and checkpoint detail. |
| `recursh devices files [NAME]` | List checkpoint and batch files by writer. Add `--json` for a machine format. |
| `recursh devices rename laptop` | Give this installation a local label. |
| `recursh devices rename DEVICE NAME` | Label a peer without changing recorded hostnames. |
| `recursh devices exclude NAME` | Hide a peer from local searches. The peer still receives publications. |
| `recursh devices include NAME` | Show that peer again. |

Each flush groups pending commands into batches of up to 1,024 executions or 320 KiB of JSON before encryption, whichever fills first. A single larger execution travels alone. The last batch goes out with the same flush even if it contains just one command. Existing files stay in place.

A membership change starts a new publication window. Flush any backlog you intend to share with the existing group before approving a new member.

Search includes verified peers by default. Use `--local` for one query or set `RECURSH_SCOPE=local`. Use `--shared` to override that preference. You can select devices by unique label or fingerprint prefix of at least eight characters. Approval and revocation require full fingerprints.

## Compact small publications

Frequent syncs can leave many small files. With automatic sync enabled, the detached publisher checks for compaction after a successful scheduled sync. It starts a lower-priority worker once this writer has at least 128 published files and waits 24 hours between completed scans. There is no separate timer. Manual sync mode skips background compaction.

The worker looks for 128 to 256 eligible batches of at most 16 KiB each in encoded JSON. It prepares encrypted replacements while you continue to search and record commands. It defers if a local reader or publisher is busy at the switch, or if the inventory, membership or recovery recipient has changed. New shared reads can wait briefly during the switch. Commands recorded during compaction remain pending for the next sync.

For a broader manual pass, run the preview on the installation that published the files. Wait for your transport to finish synchronising before applying the plan.

```sh
recursh sync --compact --dry-run
recursh sync --compact
```

The preview checks the current signed inventory and reports how many files could be combined. It leaves published files untouched. The second command recalculates the plan and applies it. Neither command publishes pending local history or changes the automatic sync schedule.

Only batches listed in this writer’s checkpoint with the current membership and matching recovery recipient are eligible. Inputs above 512 executions or 160 KiB of encoded JSON are left alone. Compaction keeps whole input batches together and skips groups that would replace just one file. Run it separately on each writer as needed.

Allow space for temporary encrypted copies in private state and new files in the shared directory. Recursh publishes the replacements, updates the signed checkpoint, then removes the superseded files. A stopped operation can leave extra files. Peers may temporarily report missing history while a transport delivers the changes. Use a transport that propagates deletions to reclaim space on other devices. Compaction does not shrink the local journal or erase copies from transport backups.

## Missing results

Run `recursh devices info NAME` to check the writer's last signed inventory and missing file count. The issue time is in Unix seconds. Files may still be in transit. Wait for delivery and use local search while investigating.

A shared read stops if a listed object is missing or a checkpoint moves backwards. A new reader cannot tell whether a transport withheld a newer inventory. Older clients may have no inventory. Upgrade all writers together.

## Trust and limits

Each installation has its own Ed25519 signing key and age recipient key. Its fingerprint covers both public keys and the writer ID. An active owner signs membership changes (the original owner stays the group ID, and additional co-owners can be promoted or recovered with an offline `recovery_owner` backup code; see [crates/relay/README.md](../crates/relay/README.md#multiple-owners-and-owner-recovery)). Writers encrypt each batch for its approved audience and, if configured, their own recovery recipient. Readers verify signatures, screen records and deduplicate by writer and event ID.

The transport can see membership, signing identifiers, sizes and timing. Each roster, batch and private membership record must fit in 32 MiB. There is no fixed device count.

To remove a member, the owner runs `recursh devices revoke FINGERPRINT`. Each remaining writer must receive the update. It then stops addressing new batches to that device and replaces its available older batches within their original audience. Shared search excludes revoked writers. Offline devices can continue using an older roster.

## Remove a recorded command

Rotate exposed credentials first. Use `recursh audit` for flagged IDs or `recursh history --local --json` to identify a local execution. JSON contains plaintext commands.

```sh
recursh purge --event ID --dry-run
recursh purge --event ID
```

Purge replaces the local frame with encrypted padding and rewrites affected available batches. Signed deletion markers suppress replay while present. Copies, backups and restored imports may survive. Restoring an old snapshot without the relevant markers can bring back deleted commands.

## Offline recovery

Create a separate key for each writer. Choose unused filenames outside state and the exchange. Store the key on a private offline volume with Unix permissions. **Anyone with the key and backup can read the history.**

```sh
recursh recovery create /media/offline/recursh.key
recursh recovery verify --recovery-key /media/offline/recursh.key
recursh backup /media/backup/history-001.recursh
recursh recovery verify /media/backup/history-001.recursh --recovery-key /media/offline/recursh.key
```

Creating the key protects future publications. The backup covers the original writer's entire committed local journal, including earlier captures. Imports and other writers need separate backups. Repeat the backup and verification with a new filename as history grows.

New snapshots store encrypted chunks and a signed list of their hashes in one file. Backup reports the execution count, chunk count and file size. Verification checks the full list. Restore publishes local history only after verification. This version reads earlier snapshots. Older clients cannot read new snapshots or restored files.

On a fresh unlocked installation, restore once.

```sh
recursh restore /media/backup/history-001.recursh --recovery-key /media/offline/recursh.key
```

A restore checks signed deletions available at restore time. If markers arrive later, run `recursh recovery reconcile --recovery-key /media/offline/recursh.key` with the original trusted kit. Optionally pass a copy of the exchange directory as an argument. This removes matching records from the local restored copy after checking the signatures. It leaves the backup unchanged. Reopen any active pickers after reconciliation.

If only the exchange survives, pass a copy of its directory instead of the snapshot. Recovery can read that writer's available batches published after recovery was enabled. It cannot confirm completeness. Choose the best source before restoring. Restored records are read-only and stay local. Pair the new installation separately.
