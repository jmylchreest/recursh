# recursh-relay

`recursh-relay` is an optional, untrusted discovery, blind relay, and bounded dead-drop mailbox server for Recursh. It requires no user accounts and never sees plaintext history, owner fingerprints, or private keys.

For the full protocol and threat model, see [docs/relay.md](../../docs/relay.md).

## Running alongside standard pairing

`recursh-relay` is **not** mutually exclusive with standard file-based pairing (`recursh devices create`, `join`, and `approve` over Syncthing, rsync, or S3). Both mechanisms write to the exact same owner-signed `Roster`:

- You can create a group with `recursh devices create`, pair one machine via Syncthing, and pair additional machines via `recursh relay pair` and `recursh relay join`.
- You can sync encrypted batches through both the relay dead-drop mailbox and a shared directory at the same time.
- Server URLs are never part of device fingerprints, so migrating to a different relay never requires re-pairing.

This mixed pairing flow is exercised by the 5-node test in [five_node_mesh.rs](tests/five_node_mesh.rs).

## Run the relay server

### From source

```sh
cargo build --release --locked --bin recursh-relay
./target/release/recursh-relay
```

Without `--tls-cert` and `--tls-key`, the server generates a self-signed Ed25519 certificate at startup and logs its SPKI pin:

```text
INFO recursh_relay: server certificate pin spki_pin="spki-sha256:..."
```

Pass that pin to clients with `--pin` when using the auto-generated certificate.

### With Docker

Build from the repository root using [Dockerfile](Dockerfile):

```sh
docker build -f crates/relay/Dockerfile -t recursh-relay .
```

Run in stateless live mode (default, zero persistent storage):

```sh
docker run --rm -p 4433:4433/udp -p 4434:4434/tcp recursh-relay
```

Run with opt-in bounded dead-drop mailbox mode enabled:

```sh
docker run --rm \
  -p 4433:4433/udp \
  -p 4434:4434/tcp \
  -v recursh-mailbox:/var/lib/recursh-relay/mailbox \
  recursh-relay \
  --listen 0.0.0.0:4433 \
  --tcp-listen 0.0.0.0:4434 \
  --mailbox-dir /var/lib/recursh-relay/mailbox \
  --mailbox-max-mib 512 \
  --mailbox-topic-mib 32 \
  --mailbox-ttl-days 14
```

To supply your own TLS certificate and key (for example from Let's Encrypt), mount them read-only and pass `--tls-cert` and `--tls-key`.

## Configuration flags

| Flag | Default | Purpose |
| --- | --- | --- |
| `--listen` | `0.0.0.0:4433` | Primary QUIC/UDP listen address. |
| `--tcp-listen` | `0.0.0.0:4434` | Fallback TLS/TCP listen address for networks that block UDP. |
| `--no-tcp` | off | Disable the TLS/TCP fallback listener. |
| `--tls-cert` | auto | Path to PEM certificate chain (requires `--tls-key`). |
| `--tls-key` | auto | Path to PEM private key (requires `--tls-cert`). |
| `--mailbox-dir` | disabled | Directory enabling opt-in bounded dead-drop mailbox storage. |
| `--mailbox-max-mib` | `512` | Global mailbox disk budget in MiB with oldest-first eviction. |
| `--mailbox-topic-mib` | `32` | Per-topic mailbox budget in MiB with oldest-first eviction. |
| `--mailbox-ttl-days` | `14` | Maximum retention window for mailbox objects in days. |
| `--pow-min-bits` | `10` | Minimum proof-of-work difficulty in leading zero bits. |
| `--pow-max-bits` | `20` | Maximum adaptive proof-of-work difficulty under load. |
| `--rate-limit-per-min` | `120` | Per-IP request limit per minute. |

Control logging verbosity with `RUST_LOG` (default `info`). Public instances log only aggregate counters and never record IP-to-topic mappings.

### Open public hosting recommendations

- Run with a valid TLS certificate and keep both `4433/udp` and `4434/tcp` open.
- Leave `--mailbox-dir` disabled unless you explicitly want to offer bounded offline catch-up storage.
- If mailbox mode is enabled, keep `--mailbox-max-mib`, `--mailbox-topic-mib`, and `--mailbox-ttl-days` bounded so abandoned devices evict automatically.
- Increase `--pow-min-bits` (for example `12` to `14`) if you see spam traffic.

## Build the client with relay support

Relay networking is optional and gated behind the `relay` Cargo feature so local, Syncthing, rsync, and S3 builds do not pull in QUIC or TLS dependencies:

```sh
cargo build --release --locked -p recursh-cli --features relay
```

## Pair devices via the relay

### Single device (manual approval)

On the owner machine:

```sh
recursh relay pair --server quic://relay.example.org:4433 --pin spki-sha256:...
```

This prints a `recursh://pair?...` URI and a short code. On the joining machine:

```sh
recursh relay join "recursh://pair?..."
```

Both sides complete a SPAKE2 PAKE handshake over the untrusted relay and print the same 6-digit SAS code. The joining machine saves the group `transport_secret`.

### Multiple devices (4 to 5 machines with auto-approval)

Use `--max-joins` (up to `16`) and `--auto-approve` on the owner to issue one short-lived ticket for a small fleet. Each joining device runs its own independent SPAKE2 handshake and receives the newly signed `Roster`:

```sh
# Owner
recursh relay pair \
  --server quic://relay.example.org:4433 \
  --pin spki-sha256:... \
  --max-joins 4 \
  --auto-approve
```

On each of the 4 joining machines:

```sh
recursh relay join "recursh://pair?..." --auto-approve
```

For unattended automation or CI, prefer running one single-use `--max-joins 1` ticket per host so a leaked ticket can only redeem a single slot.

## Sync and status

```sh
recursh relay status
recursh relay sync --server quic://relay.example.org:4433 --pin spki-sha256:...
```

`recursh relay sync` announces on the daily rotating opaque topic ID, discovers online peers, pulls and decrypts any unseen envelopes from the dead-drop mailbox into the local data directory, runs the standard `recursh sync` verification and flush, and pushes new local exchange objects back to the mailbox when enabled.

Every mailbox envelope is encrypted with AES-256-GCM using a key derived from the group `transport_secret` before upload, so the relay server sees only opaque ciphertext, size, and SHA-256 hash on disk (no filenames, owner fingerprints, roster JSON, or checkpoints).

## Multiple owners and owner recovery

The original `owner` fingerprint stays the group's permanent ID for filenames and existing batch hashes, while additional trusted machines can be promoted to co-owners (`extra_owners` in the signed roster). Any active owner can approve, revoke, promote, and demote devices:

```sh
recursh relay promote <FULL_64_HEX_FINGERPRINT>
recursh relay demote <FULL_64_HEX_FINGERPRINT>
```

To recover if every owner machine is permanently lost, register an offline Ed25519 recovery-owner backup code (separate from the per-writer history decryption key):

```sh
recursh relay recovery-owner
```

Store the printed 64-hex code offline. If all owner machines fail, run on any active surviving member:

```sh
recursh relay reclaim-owner <BACKUP_CODE>
```

That machine signs the next roster revision using the backup code and promotes itself to co-owner. Surviving peers verify the signature against the registered `recovery_owner` public key and accept it automatically.
