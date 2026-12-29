//! End-to-end 5-node integration test proving:
//! 1. Node 1 (owner) creates a group.
//! 2. Node 2 pairs via the older direct file-based `Join` + `Approve` path.
//! 3. Nodes 3, 4, and 5 pair via one bounded multi-join `recursh-relay` ticket
//!    with independent SPAKE2 handshakes and auto-approved roster updates.
//! 4. All 5 nodes capture commands (simulating shell hooks) and sync through
//!    the relay's bounded dead-drop mailbox.
//! 5. Every node searches and prefix-autocompletes commands from all 5 peers.

#![allow(
    clippy::unwrap_used,
    clippy::too_many_lines,
    clippy::items_after_statements,
    clippy::cast_possible_wrap
)]

use recursh_core::Event;
use recursh_relay::{Config, server::start_server};
use recursh_relay_proto::{PAIRING_TTL_SECS, PairingTicket, RelayEndpoint, TransportSecret};
use recursh_store::{
    Identity, Key, Store,
    exchange::Operation,
    identifier,
    relay::{
        PairingPayload, RelayClient, mailbox_pull_dir, mailbox_push_dir,
        run_pairing_joiner_with_roster, run_pairing_owner_with_approval,
    },
};
use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct Node {
    name: &'static str,
    _state_dir: tempfile::TempDir,
    data_dir: tempfile::TempDir,
    store: Store,
    id: Identity,
    key: Key,
}

impl Node {
    fn new(name: &'static str) -> Self {
        let state_dir = tempfile::tempdir().unwrap();
        let data_dir = tempfile::tempdir().unwrap();
        let store = Store::new(state_dir.path().join("state")).unwrap();
        let (id, key) = store.reserve().unwrap();
        store.finish(&id, Some(&key)).unwrap();
        store.provision(&id, &key).unwrap();
        Self {
            name,
            _state_dir: state_dir,
            data_dir,
            store,
            id,
            key,
        }
    }

    fn capture(&self, command: &str, start_us: i64) {
        let event = Event {
            writer: self.id.writer().into(),
            id: identifier().unwrap(),
            command: command.into(),
            logical: "/workspace/recursh".into(),
            physical: Some("/workspace/recursh".into()),
            user: Some("alice".into()),
            host: self.name.into(),
            session: format!("sess-{}", self.name),
            shell: "zsh".into(),
            version: "5.9".into(),
            executable: "/bin/zsh".into(),
            start_us,
            duration_us: Some(42_000),
            exit: 0,
        };
        self.store.capture(&self.id, &self.key, &event).unwrap();
    }

    fn data(&self) -> &Path {
        self.data_dir.path()
    }

    fn commands(&self) -> Vec<String> {
        let mut h = self.store.history(&self.id, &self.key).unwrap();
        self.store
            .include_shared(&self.id, &self.key, self.data(), &mut h)
            .unwrap();
        h.search("deploy-prod-", 100, true)
            .unwrap()
            .iter()
            .map(|e| e.command.to_owned())
            .collect()
    }

    fn suggest_prefix(&self, prefix: &str) -> Vec<String> {
        let mut h = self.store.history(&self.id, &self.key).unwrap();
        self.store
            .include_shared(&self.id, &self.key, self.data(), &mut h)
            .unwrap();
        h.search("", 1, false).unwrap();
        let mut matches = Vec::new();
        h.visit_prefix(prefix, |e| {
            if e.event().exit == 0 {
                matches.push(e.command.to_owned());
            }
        })
        .unwrap();
        matches.sort();
        matches.dedup();
        matches
    }
}

fn copy_dir_files(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            let dest = to.join(entry.file_name());
            if !dest.exists() {
                std::fs::copy(entry.path(), dest).unwrap();
            }
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn owner_fingerprint_from_file(data_dir: &Path) -> String {
    for entry in std::fs::read_dir(data_dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        if let Some(stem) = name.strip_suffix("-1.roster") {
            return stem.to_owned();
        }
    }
    panic!("owner roster file not found");
}

#[tokio::test]
async fn five_node_mixed_pairing_sync_deaddrop_and_autocomplete() {
    let mailbox_dir = tempfile::tempdir().unwrap();
    let cfg = Config {
        quic_listen: "127.0.0.1:0".parse().unwrap(),
        tcp_listen: Some("127.0.0.1:0".parse().unwrap()),
        mailbox_dir: Some(PathBuf::from(mailbox_dir.path())),
        mailbox_max_bytes: 8 * 1024 * 1024,
        mailbox_topic_bytes: 4 * 1024 * 1024,
        pow_min_bits: 4,
        pow_max_bits: 8,
        rate_limit_per_min: 1000,
        idle_timeout: Duration::from_secs(10),
        ..Config::default()
    };
    let server = start_server(cfg).await.unwrap();
    let pin = server.spki_pin.clone();
    let server_url = format!("tls://{}", server.tcp_addr.unwrap());
    let endpoint = RelayEndpoint {
        url: server_url.clone(),
        pin: pin.clone(),
    };

    // Create 5 completely isolated installations.
    let node1 = Node::new("owner-box");
    let node2 = Node::new("direct-box");
    let node3 = Node::new("relay-box-3");
    let node4 = Node::new("relay-box-4");
    let node5 = Node::new("relay-box-5");

    // 1. Node 1 creates the group (owner).
    node1
        .store
        .exchange(&node1.id, &node1.key, node1.data(), Operation::CreateGroup)
        .unwrap();
    let owner_fp = owner_fingerprint_from_file(node1.data());

    // 2. Node 2 joins via the older direct file-based mechanism (Syncthing-style copy).
    copy_dir_files(node1.data(), node2.data());
    node2
        .store
        .exchange(
            &node2.id,
            &node2.key,
            node2.data(),
            Operation::Join(owner_fp.clone()),
        )
        .unwrap();
    copy_dir_files(node2.data(), node1.data());
    let node2_pub_json = node2
        .store
        .public_identity_json(&node2.id, &node2.key)
        .unwrap();
    let node2_fp: String = {
        let mut h = sha2::Sha256::new();
        use sha2::Digest;
        h.update(node2_pub_json.as_bytes());
        hex::encode(h.finalize())
    };
    node1
        .store
        .exchange(
            &node1.id,
            &node1.key,
            node1.data(),
            Operation::Approve(node2_fp),
        )
        .unwrap();
    copy_dir_files(node1.data(), node2.data());
    node2
        .store
        .exchange(&node2.id, &node2.key, node2.data(), Operation::Sync)
        .unwrap();

    // 3. Nodes 3, 4, and 5 join via ONE bounded multi-join relay ticket (--max-joins 3 --auto-approve).
    let transport_secret = TransportSecret::generate().unwrap();
    let ticket = PairingTicket::generate(server_url, pin).unwrap();
    let owner_token = identifier().unwrap();
    let owner_client = RelayClient::new(endpoint.clone());
    let owner_pub_json = node1
        .store
        .public_identity_json(&node1.id, &node1.key)
        .unwrap();
    let owner_secret_hex = transport_secret.to_hex();

    let relay_joiners = [&node3, &node4, &node5];
    let mut owner_sas_codes = Vec::new();
    let mut joiner_sas_codes = Vec::new();

    for (idx, joiner) in relay_joiners.iter().enumerate() {
        let joiner_client = RelayClient::new(endpoint.clone());
        let joiner_ticket = ticket.clone();
        let joiner_pub = joiner
            .store
            .public_identity_json(&joiner.id, &joiner.key)
            .unwrap();
        let join_handle = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let mut stream = joiner_client
                .join_pair_channel(joiner_ticket.channel_id.clone())
                .await
                .unwrap();
            let payload = PairingPayload {
                public_json: joiner_pub,
                transport_secret_hex: None,
                relay_list: None,
                signed_roster_json: None,
            };
            run_pairing_joiner_with_roster(&mut stream, &joiner_ticket, &payload)
                .await
                .unwrap()
        });

        let mut owner_stream = if idx == 0 {
            owner_client
                .open_multi_pair_channel(
                    ticket.channel_id.clone(),
                    PAIRING_TTL_SECS,
                    3,
                    Some(owner_token.clone()),
                )
                .await
                .unwrap()
        } else {
            owner_client
                .accept_next_pair_channel(ticket.channel_id.clone(), owner_token.clone())
                .await
                .unwrap()
        };

        let owner_payload = PairingPayload {
            public_json: owner_pub_json.clone(),
            transport_secret_hex: Some(owner_secret_hex.clone()),
            relay_list: None,
            signed_roster_json: None,
        };
        let (_peer, o_sas, _) =
            run_pairing_owner_with_approval(&mut owner_stream, &ticket, &owner_payload, |pj| {
                node1
                    .store
                    .roster_add_member(&node1.id, &node1.key, node1.data(), pj)
            })
            .await
            .unwrap();
        let (got_owner, j_sas, roster_json) = join_handle.await.unwrap();
        assert_eq!(o_sas, j_sas, "SPAKE2 SAS mismatch for {}", joiner.name);
        assert_eq!(
            got_owner.transport_secret_hex.as_deref(),
            Some(owner_secret_hex.as_str())
        );
        joiner
            .store
            .roster_install(&joiner.id, &joiner.key, joiner.data(), &roster_json)
            .unwrap();
        owner_sas_codes.push(o_sas);
        joiner_sas_codes.push(j_sas);
    }
    // Every joiner got an independent SPAKE2 session key and SAS.
    assert_eq!(owner_sas_codes, joiner_sas_codes);

    // 4. All 5 nodes capture commands (simulating shell hooks) AFTER final roster approval.
    let now = now_secs();
    let topic = transport_secret.current_topic(now).unwrap();
    let topics = transport_secret.candidate_topics(now).unwrap();

    // Push the latest owner roster to the dead-drop mailbox so node2 catches up too.
    mailbox_push_dir(&owner_client, &transport_secret, topic, node1.data())
        .await
        .unwrap();

    let all_nodes = [&node1, &node2, &node3, &node4, &node5];
    let base_us = (now as i64) * 1_000_000;
    let shared_cmds = [
        "deploy-prod-alpha --region eu",
        "deploy-prod-beta --region us",
        "deploy-prod-gamma --canary",
        "deploy-prod-delta --rollback",
        "deploy-prod-epsilon --verify",
    ];

    // First sync everyone to the final 5-member roster so all captures are sealed to all 5 members.
    for node in &all_nodes {
        let client = RelayClient::new(endpoint.clone());
        mailbox_pull_dir(&client, &transport_secret, topics.clone(), node.data())
            .await
            .unwrap();
        node.store
            .exchange(&node.id, &node.key, node.data(), Operation::Sync)
            .unwrap();
    }

    // Now each node captures its own command via the hook path and pushes to dead-drop.
    for (idx, (node, cmd)) in all_nodes.iter().zip(shared_cmds.iter()).enumerate() {
        node.capture(cmd, base_us + (idx as i64) * 1_000_000);
        node.store
            .exchange(&node.id, &node.key, node.data(), Operation::Sync)
            .unwrap();
        let client = RelayClient::new(endpoint.clone());
        mailbox_push_dir(&client, &transport_secret, topic, node.data())
            .await
            .unwrap();
    }

    // 5. Prove dead-drop files on the relay's disk are opaque AES-256-GCM ciphertext.
    let mut disk_blobs = 0usize;
    for topic_dir in std::fs::read_dir(mailbox_dir.path()).unwrap() {
        let topic_dir = topic_dir.unwrap();
        for blob in std::fs::read_dir(topic_dir.path()).unwrap() {
            let bytes = std::fs::read(blob.unwrap().path()).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains("deploy-prod"), "command leaked on disk");
            assert!(!text.contains(".roster"), "roster filename leaked on disk");
            assert!(
                !text.contains(&owner_fp),
                "owner fingerprint leaked on disk"
            );
            disk_blobs += 1;
        }
    }
    assert!(disk_blobs > 0, "expected encrypted blobs on mailbox disk");

    // 6. Every node pulls from the dead-drop mailbox and verifies search + prefix autocomplete
    //    covers commands captured on ALL 5 nodes (including direct-paired node2!).
    let mut expected: Vec<String> = shared_cmds.iter().map(|s| (*s).to_owned()).collect();
    expected.sort();

    for node in &all_nodes {
        let client = RelayClient::new(endpoint.clone());
        mailbox_pull_dir(&client, &transport_secret, topics.clone(), node.data())
            .await
            .unwrap();
        let all_cmds = node.commands();
        for cmd in &shared_cmds {
            assert!(
                all_cmds.iter().any(|c| c == cmd),
                "node {} missing command {cmd:?}; saw {all_cmds:?}",
                node.name
            );
        }
        let suggestions = node.suggest_prefix("deploy-prod-");
        assert_eq!(
            suggestions, expected,
            "prefix autocomplete mismatch on node {}",
            node.name
        );
    }

    // 7. Verify co-owner promotion + offline recovery-owner backup code takeover.
    let node3_pub_json = node3
        .store
        .public_identity_json(&node3.id, &node3.key)
        .unwrap();
    let node3_fp = {
        let mut h = sha2::Sha256::new();
        use sha2::Digest;
        h.update(node3_pub_json.as_bytes());
        hex::encode(h.finalize())
    };
    node1
        .store
        .owner_promote(&node1.id, &node1.key, node1.data(), &node3_fp)
        .unwrap();
    let backup_code = node1
        .store
        .owner_set_recovery_key(&node1.id, &node1.key, node1.data())
        .unwrap();
    copy_dir_files(node1.data(), node4.data());
    node4
        .store
        .exchange(&node4.id, &node4.key, node4.data(), Operation::Sync)
        .unwrap();
    node4
        .store
        .owner_reclaim(&node4.id, &node4.key, node4.data(), &backup_code)
        .unwrap();
    node4
        .store
        .owner_demote(&node4.id, &node4.key, node4.data(), &node3_fp)
        .unwrap();
    copy_dir_files(node4.data(), node2.data());
    node2
        .store
        .exchange(&node2.id, &node2.key, node2.data(), Operation::Sync)
        .unwrap();

    for node in [&node2, &node4] {
        let mut hits = node.commands();
        hits.sort();
        assert_eq!(hits, expected);
        assert_eq!(node.suggest_prefix("deploy-prod-"), expected);
    }
    server.shutdown();
}
