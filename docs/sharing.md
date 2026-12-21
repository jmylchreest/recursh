# Pairing and offline recovery

Recursh works locally until you create or join a group. Each installation can belong to one group. The owner approves and revokes devices.

Use sample commands to test this experimental feature. Pairing lets other members **read and retain** commands you publish. Keep sensitive commands out of capture.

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

## Control publication and search

New groups publish automatically. The hook tries to flush on the first eligible capture and on activity at least 60 seconds after a successful flush. No timer runs while the shell is idle.

| Command | Effect |
| --- | --- |
| `recursh sync` | Process membership changes and flush pending commands now. |
| `recursh sync --status` | Show the local backlog and mode. This cannot confirm delivery. |
| `recursh sync --manual` | Wait for explicit sync before publishing. |
| `recursh sync --auto` | Start automatic publication at the current journal end. Older unsent commands stay private. |
| `recursh devices rename laptop` | Give this installation a local label. |
| `recursh devices rename DEVICE NAME` | Label a peer without changing recorded hostnames. |
| `recursh devices exclude NAME` | Hide a peer from local searches. The peer still receives publications. |
| `recursh devices include NAME` | Show that peer again. |

A membership change starts a new publication window. Flush any backlog you intend to share with the existing group before approving a new member.

Search includes verified peers by default. Use `--local` for one query or set `RECURSH_SCOPE=local`. Use `--shared` to override that preference. You can select devices by unique label or fingerprint prefix of at least eight characters. Approval and revocation require full fingerprints.

## Missing results

Run `recursh devices info NAME` to check the writer's last signed inventory and missing file count. The issue time is in Unix seconds. Files may still be in transit. Wait for delivery and use local search while investigating.

A shared read stops if a listed object is missing or a checkpoint moves backwards. A new reader cannot tell whether a transport withheld a newer inventory. Older clients may have no inventory. Upgrade all writers together.

## Trust and limits

Each installation has its own Ed25519 signing key and age recipient key. Its fingerprint covers both public keys and the writer ID. The owner signs membership changes. Writers encrypt each batch for its approved audience and, if configured, their own recovery recipient. Readers verify signatures, screen records and deduplicate by writer and event ID.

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

If only the exchange survives, pass a copy of its directory instead of the snapshot. Recovery can read that writer's available batches published after recovery was enabled. It cannot confirm completeness. Choose the best source before restoring. Restored records are read-only and stay local. Pair the new installation separately.
