//! Optional feature-gated relay CLI subcommands (`recursh relay ...`).

use anyhow::{Context, Result};
use clap::Subcommand;
use recursh_core::paths::Root;
use recursh_relay_proto::{PAIRING_TTL_SECS, PairingTicket, RelayEndpoint, TransportSecret};
use recursh_store::{
    Identity, Key, Store,
    exchange::Operation,
    identifier,
    relay::{
        PairingPayload, RelayClient, TransportState, mailbox_pull_dir, mailbox_push_dir,
        run_pairing_joiner, run_pairing_joiner_with_roster, run_pairing_owner,
        run_pairing_owner_with_approval,
    },
};
use std::time::{SystemTime, UNIX_EPOCH};

/// Subcommands under `recursh relay`.
#[derive(Subcommand)]
pub enum RelayCommand {
    /// Show local transport epoch and active rotating topic prefix.
    Status,
    /// Open a single-use or multi-join PAKE pairing slot on a relay.
    Pair {
        /// Relay endpoint URL (`quic://host:port` or `tls://host:port`).
        #[arg(long)]
        server: String,
        /// Optional SPKI SHA-256 certificate pin (`spki-sha256:<hex>`).
        #[arg(long)]
        pin: Option<String>,
        /// Maximum number of devices allowed to join with this ticket (1..=16).
        #[arg(long, default_value_t = 1)]
        max_joins: u32,
        /// Automatically sign each verified joiner into the group roster.
        #[arg(long)]
        auto_approve: bool,
    },
    /// Redeem a `recursh://pair?...` URI via PAKE pairing.
    Join {
        /// Pairing URI printed by the owner's `recursh relay pair`.
        uri: String,
        /// Expect and install an owner-signed roster pushed during pairing.
        #[arg(long)]
        auto_approve: bool,
    },
    /// Announce on the current daily topic, discover peers, and sync via the dead-drop mailbox.
    Sync {
        /// Relay endpoint URL (`quic://host:port` or `tls://host:port`).
        #[arg(long)]
        server: String,
        /// Optional SPKI SHA-256 certificate pin (`spki-sha256:<hex>`).
        #[arg(long)]
        pin: Option<String>,
    },
    /// Promote an active group member (full 64-hex fingerprint) to co-owner.
    Promote {
        /// Full 64-hex device fingerprint.
        fingerprint: String,
    },
    /// Demote a promoted co-owner (full 64-hex fingerprint).
    Demote {
        /// Full 64-hex device fingerprint.
        fingerprint: String,
    },
    /// Generate and register an offline Ed25519 backup code for reclaiming ownership.
    RecoveryOwner,
    /// Reclaim co-owner authority on this installation using the offline backup code.
    ReclaimOwner {
        /// 64-hex offline recovery-owner backup code.
        backup_code: String,
    },
}

pub fn run(command: RelayCommand, store: &Store, id: &Identity, key: &Key) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("failed to start async runtime")?;
    rt.block_on(async move {
        match command {
            RelayCommand::Status => status(store, key),
            RelayCommand::Pair {
                server,
                pin,
                max_joins,
                auto_approve,
            } => pair(store, id, key, server, pin, max_joins, auto_approve).await,
            RelayCommand::Join { uri, auto_approve } => {
                join(store, id, key, &uri, auto_approve).await
            }
            RelayCommand::Sync { server, pin } => sync(store, id, key, server, pin).await,
            RelayCommand::Promote { fingerprint } => {
                let data_dir = Root::Data.resolve()?;
                store.owner_promote(id, key, &data_dir, &fingerprint)?;
                println!("Promoted {fingerprint} to co-owner.");
                Ok(())
            }
            RelayCommand::Demote { fingerprint } => {
                let data_dir = Root::Data.resolve()?;
                store.owner_demote(id, key, &data_dir, &fingerprint)?;
                println!("Demoted {fingerprint} from co-owner.");
                Ok(())
            }
            RelayCommand::RecoveryOwner => {
                let data_dir = Root::Data.resolve()?;
                let code = store.owner_set_recovery_key(id, key, &data_dir)?;
                println!("Store this recovery-owner backup code offline:");
                println!("{code}");
                println!();
                println!("If every owner machine is lost, run on a surviving member:");
                println!("  recursh relay reclaim-owner <BACKUP_CODE>");
                Ok(())
            }
            RelayCommand::ReclaimOwner { backup_code } => {
                let data_dir = Root::Data.resolve()?;
                store.owner_reclaim(id, key, &data_dir, &backup_code)?;
                println!("This installation is now a co-owner of the group.");
                Ok(())
            }
        }
    })
}

fn status(store: &Store, key: &Key) -> Result<()> {
    match TransportState::load(store, key)? {
        Some(state) => {
            let now = now_unix_secs();
            let topic = state.secret()?.current_topic(now)?;
            println!("transport_epoch: {}", state.transport_epoch);
            println!("active_topic: {}...", &topic.to_hex()[..16]);
            if let Some(list) = &state.relay_list {
                println!("relay_list_revision: {}", list.body.revision);
                for ep in &list.body.relays {
                    println!("  - {}", ep.url);
                }
            } else {
                println!("relay_list: none configured");
            }
        }
        None => {
            println!("relay transport not initialized; run `recursh relay pair` or `join`");
        }
    }
    Ok(())
}

async fn pair(
    store: &Store,
    id: &Identity,
    key: &Key,
    server: String,
    pin: Option<String>,
    max_joins: u32,
    auto_approve: bool,
) -> Result<()> {
    let state = if let Some(s) = TransportState::load(store, key)? {
        s
    } else {
        let s = TransportState::fresh(0)?;
        s.save(store, key)?;
        s
    };
    let data_dir = Root::Data.resolve()?;
    let public_json = store.public_identity_json(id, key)?;
    let ticket = PairingTicket::generate(server.clone(), pin.clone())?;
    let owner_token = (max_joins > 1).then(identifier).transpose()?;
    let uri = ticket.to_uri();
    let approve_flag = if auto_approve { " --auto-approve" } else { "" };
    let join_hint = if max_joins > 1 {
        "Run this on each joining machine:"
    } else {
        "Run this on the joining machine:"
    };
    println!("Pairing URI: {uri}");
    println!("Short code:  {}", ticket.secret);
    println!("Max joins:   {max_joins}");
    println!();
    println!("{join_hint}");
    println!("  recursh relay join '{uri}'{approve_flag}");
    println!();
    println!("Waiting up to {PAIRING_TTL_SECS}s for peer(s)...");

    let client = RelayClient::new(RelayEndpoint { url: server, pin });
    let mut joined = 0u32;
    while joined < max_joins {
        let mut stream = if joined == 0 {
            client
                .open_multi_pair_channel(
                    ticket.channel_id.clone(),
                    PAIRING_TTL_SECS,
                    max_joins,
                    owner_token.clone(),
                )
                .await?
        } else {
            let tok = owner_token
                .clone()
                .context("missing owner token for multi-join slot")?;
            client
                .accept_next_pair_channel(ticket.channel_id.clone(), tok)
                .await?
        };
        let owner_payload = PairingPayload {
            public_json: public_json.clone(),
            transport_secret_hex: Some(state.transport_secret_hex.clone()),
            relay_list: state.relay_list.clone(),
            signed_roster_json: store.roster_export_json(id, key, &data_dir).ok(),
        };
        if auto_approve {
            let (peer, sas, _) =
                run_pairing_owner_with_approval(&mut stream, &ticket, &owner_payload, |pub_json| {
                    store.roster_add_member(id, key, &data_dir, pub_json)
                })
                .await?;
            joined += 1;
            println!("Paired {joined}/{max_joins} (auto-approved). SAS: {sas}");
            let _ = peer;
        } else {
            let (peer, sas) = run_pairing_owner(&mut stream, &ticket, &owner_payload).await?;
            joined += 1;
            println!("PAKE session {joined}/{max_joins} established. SAS: {sas}");
            println!("Peer identity: {}", peer.public_json);
        }
    }
    Ok(())
}

async fn join(
    store: &Store,
    id: &Identity,
    key: &Key,
    uri: &str,
    auto_approve: bool,
) -> Result<()> {
    let data_dir = Root::Data.resolve()?;
    let public_json = store.public_identity_json(id, key)?;
    let ticket = PairingTicket::from_uri(uri)?;
    let client = RelayClient::new(RelayEndpoint {
        url: ticket.server_url.clone(),
        pin: ticket.pin.clone(),
    });
    let mut stream = client.join_pair_channel(ticket.channel_id.clone()).await?;
    let joiner_payload = PairingPayload {
        public_json,
        transport_secret_hex: None,
        relay_list: None,
        signed_roster_json: None,
    };
    let (owner, sas, roster_json) = if auto_approve {
        let (o, s, r) =
            run_pairing_joiner_with_roster(&mut stream, &ticket, &joiner_payload).await?;
        (o, s, Some(r))
    } else {
        let (o, s) = run_pairing_joiner(&mut stream, &ticket, &joiner_payload).await?;
        let r = o.signed_roster_json.clone();
        (o, s, r)
    };
    println!("PAKE session established. SAS: {sas}");
    if let Some(secret_hex) = owner.transport_secret_hex {
        let state = TransportState {
            transport_secret_hex: secret_hex,
            transport_epoch: owner
                .relay_list
                .as_ref()
                .map_or(0, |r| r.body.transport_epoch),
            relay_list: owner.relay_list,
        };
        state.save(store, key)?;
        println!("Saved group transport secret locally.");
    }
    if let Some(roster) = roster_json {
        store.roster_install(id, key, &data_dir, &roster)?;
        println!("Installed owner-signed roster locally.");
        println!();
        println!("Next, sync with the relay:");
        if let Some(pin) = &ticket.pin {
            println!(
                "  recursh relay sync --server '{}' --pin '{pin}'",
                ticket.server_url
            );
        } else {
            println!("  recursh relay sync --server '{}'", ticket.server_url);
        }
    }
    Ok(())
}

async fn sync(
    store: &Store,
    id: &Identity,
    key: &Key,
    server: String,
    pin: Option<String>,
) -> Result<()> {
    let data_dir = Root::Data.resolve()?;
    let state = TransportState::load(store, key)?
        .context("relay transport not initialized; run `recursh relay pair` or `join` first")?;
    let secret: TransportSecret = state.secret()?;
    let now = now_unix_secs();
    let topics = secret.candidate_topics(now)?;
    let active = topics[0];

    let client = RelayClient::new(RelayEndpoint { url: server, pin });
    let expires_at = client
        .announce(active, id.writer().to_owned(), Vec::new())
        .await?;
    let peers = client.discover(topics.clone()).await?;
    println!(
        "Announced (expires at {expires_at}). Discovered {} peer(s).",
        peers.len()
    );
    if let Ok(pulled) = mailbox_pull_dir(&client, &secret, topics.clone(), &data_dir).await {
        println!("Mailbox pulled {pulled} new object(s).");
    }
    let _ = store.exchange(id, key, &data_dir, Operation::Sync);
    if let Ok(pushed) = mailbox_push_dir(&client, &secret, active, &data_dir).await {
        println!("Mailbox pushed {pushed} new object(s).");
    }
    Ok(())
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
