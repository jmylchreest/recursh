#![allow(clippy::unwrap_used)]
use recursh_core::{Event, History};
use recursh_store::{
    Identity, Key, Store,
    exchange::{
        BatchState, DeviceDetail, DeviceFiles, DeviceRow, Location, Operation, Output, Progress,
        Status,
    },
    identifier,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

struct Host {
    store: Store,
    id: Identity,
    key: Key,
    dir: PathBuf,
}
impl Host {
    fn new(base: &Path, name: &str) -> Self {
        let store = Store::new(base.join(name)).unwrap();
        let (id, key) = store.reserve().unwrap();
        store.finish(&id, Some(&key)).unwrap();
        store.provision(&id, &key).unwrap();
        Self {
            store,
            id,
            key,
            dir: base.join("exchange"),
        }
    }
    fn run(&self, op: Operation) -> Result<Output, recursh_store::Error> {
        self.store.exchange(&self.id, &self.key, &self.dir, op)
    }
    fn text(&self, op: Operation) -> String {
        match self.run(op).unwrap() {
            Output::Text(text) => text,
            other => panic!("expected text, got {other:?}"),
        }
    }
    fn rows(&self, op: Operation) -> Vec<DeviceRow> {
        match self.run(op).unwrap() {
            Output::Devices(rows) => rows,
            other => panic!("expected devices, got {other:?}"),
        }
    }
    fn detail(&self, op: Operation) -> DeviceDetail {
        match self.run(op).unwrap() {
            Output::Detail(detail) => detail,
            other => panic!("expected detail, got {other:?}"),
        }
    }
    fn files(&self, op: Operation) -> Vec<DeviceFiles> {
        match self.run(op).unwrap() {
            Output::Files(list) => list,
            other => panic!("expected files, got {other:?}"),
        }
    }
    fn progress(&self, op: Operation) -> Progress {
        match self.run(op).unwrap() {
            Output::Progress(progress) => progress,
            other => panic!("expected progress, got {other:?}"),
        }
    }
    fn peer(&self, op: Operation) -> DeviceRow {
        self.rows(op)
            .into_iter()
            .find(|row| row.location == Location::Peer)
            .expect("a peer row")
    }
    fn pin(&self) -> String {
        self.rows(Operation::Devices)[0].fingerprint.clone()
    }
    fn record(&self, command: &str) {
        self.record_at(command, "laptop", 10);
    }
    fn record_at(&self, command: &str, host: &str, start_us: i64) {
        let e = Event {
            writer: self.id.writer().into(),
            id: identifier().unwrap(),
            command: command.into(),
            host: host.into(),
            session: "session".into(),
            shell: "zsh".into(),
            version: "5.9".into(),
            executable: "/bin/zsh".into(),
            physical: None,
            user: None,
            logical: "/private".into(),
            start_us,
            duration_us: Some(123),
            exit: 0,
        };
        self.store.append(&self.id, &self.key, &e).unwrap();
    }
    fn count(&self, shared: bool) -> usize {
        let mut view = self.store.history(&self.id, &self.key).unwrap();
        if shared {
            self.store
                .include_shared(&self.id, &self.key, &self.dir, &mut view)
                .unwrap();
        }
        view.recent("", 100, false, |_| true).unwrap().len()
    }
}
#[test]
fn signed_pairing_and_repeatable_replication() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    let c = Host::new(tmp.path(), "c");
    a.record("echo private-history");
    a.run(Operation::CreateGroup).unwrap();
    b.run(Operation::Join(a.pin())).unwrap();
    assert!(b.run(Operation::Sync).is_err());
    assert!(a.run(Operation::Approve(c.pin())).is_err());
    a.run(Operation::Approve(b.pin())).unwrap();
    assert!(a.run(Operation::Approve(b.pin())).is_err());
    b.run(Operation::Sync).unwrap();
    a.record("echo shared-canary");
    b.record("echo second-canary");
    for h in [&a, &b, &b, &a] {
        h.run(Operation::Sync).unwrap();
    }
    let mut live =
        recursh_store::LiveHistory::new(&a.store, &a.id, &a.key, Some(a.dir.clone())).unwrap();
    assert_eq!(live.history().len(), 3);
    for _ in 0..3 {
        b.run(Operation::Sync).unwrap();
        live.refresh().unwrap();
        assert_eq!(live.history().len(), 3);
    }
    assert_eq!(a.count(true), 3);
    assert_eq!(b.count(true), 2);
    assert_eq!(b.count(false), 1);
    c.run(Operation::Join(a.pin())).unwrap();
    assert!(b.run(Operation::Approve(c.pin())).is_err());
    a.run(Operation::Approve(c.pin())).unwrap();
    c.run(Operation::Sync).unwrap();
    assert_eq!(c.count(true), 0);
    a.record("echo future-canary");
    a.run(Operation::Sync).unwrap();
    assert_eq!(c.count(true), 1);
    let mut batch = None;
    for entry in fs::read_dir(&a.dir).unwrap() {
        let path = entry.unwrap().path();
        assert!(!fs::read_to_string(&path).unwrap().contains("canary"));
        if path.extension().unwrap() == "batch" {
            batch = Some(path);
        }
    }
    fs::write(batch.unwrap(), b"corrupt").unwrap();
    assert!(
        b.store
            .include_shared(&b.id, &b.key, &b.dir, &mut History::default())
            .is_err()
    );
}
#[test]
fn restore_keeps_fresh_identity_and_never_republishes() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    let pin = b.pin();
    let kit = tmp.path().join("offline");
    let backup = tmp.path().join("snapshot");
    a.record("echo recovery-canary");
    assert!(a.run(Operation::Create(a.dir.join("leak"))).is_err());
    a.run(Operation::Create(kit.clone())).unwrap();
    a.run(Operation::Backup(backup.clone())).unwrap();
    let c = Host::new(tmp.path(), "c");
    a.run(Operation::CreateGroup).unwrap();
    a.record("echo recovered-from-directory");
    a.run(Operation::Sync).unwrap();
    c.run(Operation::Restore(kit.clone(), a.dir.clone()))
        .unwrap();
    assert_eq!(c.count(false), 1);
    assert!(!String::from_utf8_lossy(&fs::read(&backup).unwrap()).contains("recovery-canary"));
    a.run(Operation::Verify(kit.clone(), backup.clone()))
        .unwrap();
    b.run(Operation::Restore(kit.clone(), backup.clone()))
        .unwrap();
    assert_eq!(b.pin(), pin);
    assert_eq!(b.count(false), 1);
    b.run(Operation::CreateGroup).unwrap();
    assert!(b.text(Operation::Sync).starts_with("No new"));
    fs::write(&backup, b"damaged").unwrap();
    assert!(b.run(Operation::Verify(kit, backup)).is_err());
}

#[test]
fn pending_installation_rejects_a_different_credential() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::new(tmp.path().join("reserved")).unwrap();
    let (id, key) = store.reserve().unwrap();
    assert!(store.reserve().is_err());
    assert!(store.finish(&id, Some(&Key::default())).is_err());
    let pending = store.pending().unwrap().unwrap();
    assert_eq!(pending.writer(), id.writer());
    store.finish(&pending, Some(&key)).unwrap();
    assert!(store.pending().unwrap().is_none());
}

#[test]
fn local_until_enrolled_then_automatic_and_revocable() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    let c = Host::new(tmp.path(), "c");
    let tick = |h: &Host| h.store.opportunistic(&h.id, &h.key, &h.dir).unwrap();
    a.record("private");
    tick(&a);
    assert!(!a.dir.exists());
    a.run(Operation::CreateGroup).unwrap();
    b.run(Operation::Join(a.pin())).unwrap();
    assert!(a.text(Operation::Pending).contains(&b.pin()));
    a.record("unsent");
    a.run(Operation::Approve(b.pin())).unwrap();
    tick(&b);
    a.run(Operation::Rename(Some(b.pin()), "laptop".into()))
        .unwrap();
    assert_eq!(
        a.detail(Operation::Info(Some("laptop".into())))
            .row
            .fingerprint,
        b.pin()
    );
    assert!(!b.rows(Operation::Devices).iter().any(|row| {
        row.alias.as_deref() == Some("laptop")
            || row.host == "laptop"
            || row.names.contains_key("laptop")
    }));
    a.record("visible");
    tick(&a);
    assert_eq!(b.count(true), 1);
    c.run(Operation::Join(a.pin())).unwrap();
    a.run(Operation::Approve(c.pin())).unwrap();
    tick(&c);
    b.run(Operation::Sync).unwrap();
    a.record("everyone");
    tick(&a);
    assert_eq!(c.count(true), 1);
    assert!(b.run(Operation::Revoke(c.pin())).is_err());
    let mut live =
        recursh_store::LiveHistory::new(&b.store, &b.id, &b.key, Some(b.dir.clone())).unwrap();
    assert!(!live.dialog_stale().unwrap());
    a.run(Operation::Revoke(b.pin())).unwrap();
    assert!(live.dialog_stale().unwrap());
    assert!(live.refresh().is_err());
    assert!(b.run(Operation::Sync).is_err());
    c.run(Operation::Sync).unwrap();
    assert_eq!(c.count(true), 1);
    a.record("remaining");
    a.run(Operation::Sync).unwrap();
    assert_eq!(c.count(true), 2);
}

#[test]
fn purge_preserves_cursor_and_rejects_replayed_history() {
    let tmp = tempfile::tempdir().unwrap();
    let mut a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    a.run(Operation::CreateGroup).unwrap();
    b.run(Operation::Join(a.pin())).unwrap();
    a.run(Operation::Approve(b.pin())).unwrap();
    b.run(Operation::Sync).unwrap();
    a.record("remove");
    let id = a
        .store
        .history(&a.id, &a.key)
        .unwrap()
        .events()
        .next()
        .unwrap()
        .id
        .to_owned();
    a.record("retain");
    a.run(Operation::Sync).unwrap();
    let path = fs::read_dir(&a.dir)
        .unwrap()
        .map(|p| p.unwrap().path())
        .find(|p| p.extension().unwrap() == "batch")
        .unwrap();
    let old = fs::read(&path).unwrap();
    a.run(Operation::Purge(id.clone(), true)).unwrap();
    assert_eq!(b.count(true), 2);
    let mut peer =
        recursh_store::LiveHistory::new(&b.store, &b.id, &b.key, Some(b.dir.clone())).unwrap();
    assert_eq!(peer.history().len(), 2);
    a.run(Operation::Purge(id, false)).unwrap();
    peer.refresh().unwrap();
    assert_eq!(peer.history().len(), 1);
    a.id = a.store.identity().unwrap();
    assert_eq!(a.count(false), 1);
    assert_eq!(b.count(true), 1);
    fs::write(path, old).unwrap();
    assert_eq!(b.count(true), 1);
    a.record("later");
    a.run(Operation::Sync).unwrap();
    assert_eq!(b.count(true), 2);
}

#[test]
fn live_history_tracks_peer_publication_and_local_commits() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    a.run(Operation::CreateGroup).unwrap();
    b.run(Operation::Join(a.pin())).unwrap();
    a.run(Operation::Approve(b.pin())).unwrap();
    b.run(Operation::Sync).unwrap();
    let mut live =
        recursh_store::LiveHistory::new(&b.store, &b.id, &b.key, Some(b.dir.clone())).unwrap();
    assert!(!live.refresh().unwrap());
    b.record("local");
    assert!(live.refresh().unwrap());
    assert_eq!(live.history().len(), 1);
    a.record("remote");
    a.run(Operation::Sync).unwrap();
    assert!(live.refresh().unwrap());
    assert_eq!(live.history().len(), 2);
    assert_eq!(
        live.history().search("remote", 1, true).unwrap()[0].writer,
        a.id.writer()
    );
    assert!(!live.refresh().unwrap());
    live.set_scope(None).unwrap();
    assert!(live.history().search("remote", 1, true).unwrap().is_empty());
    assert_eq!(
        live.history().search("local", 1, true).unwrap()[0].writer,
        b.id.writer()
    );
    live.set_scope(Some(b.dir.clone())).unwrap();
    assert_eq!(
        live.history().search("remote", 1, true).unwrap()[0].writer,
        a.id.writer()
    );
    b.store.set_active(&b.id, false).unwrap();
    assert!(live.refresh().is_err());
}

#[test]
fn checkpoint_detects_missing_and_rollback() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    a.run(Operation::CreateGroup).unwrap();
    b.run(Operation::Join(a.pin())).unwrap();
    a.run(Operation::Approve(b.pin())).unwrap();
    b.run(Operation::Sync).unwrap();
    a.record("first");
    a.run(Operation::Sync).unwrap();
    assert_eq!(b.count(true), 1);
    let find = |ext: &str| {
        fs::read_dir(&a.dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().unwrap() == ext)
            .unwrap()
    };
    let batch = find("batch");
    let checkpoint = find("checkpoint");
    let first = fs::read(&checkpoint).unwrap();
    let data = fs::read(&batch).unwrap();
    fs::remove_file(&batch).unwrap();
    assert_eq!(
        b.detail(Operation::Info(Some(a.pin())))
            .checkpoint
            .expect("a checkpoint")
            .missing,
        1
    );
    assert!(
        b.store
            .include_shared(&b.id, &b.key, &b.dir, &mut History::default())
            .is_err()
    );
    fs::write(batch, data).unwrap();
    a.record("second");
    a.run(Operation::Sync).unwrap();
    assert_eq!(b.count(true), 2);
    let check_status = |expected: Status| {
        let progress = b.progress(Operation::Progress);
        let row = progress
            .devices
            .iter()
            .find(|row| row.location == Location::Peer)
            .expect("a peer row");
        assert_eq!(row.status, expected);
        assert_eq!((row.batches, row.missing), (None, None));
        assert_eq!(b.peer(Operation::Devices).status, expected);
        // A damaged checkpoint must not abort the listing for every device.
        let files = b.files(Operation::Files(None));
        assert!(
            files
                .iter()
                .any(|device| device.status == expected && device.checkpoint.is_none()),
            "{files:?}"
        );
    };
    fs::remove_file(&checkpoint).unwrap();
    check_status(Status::CheckpointMissing);
    fs::write(checkpoint, first).unwrap();
    check_status(Status::CheckpointRollback);
    assert!(
        b.store
            .include_shared(&b.id, &b.key, &b.dir, &mut History::default())
            .is_err()
    );
}

#[test]
fn late_signed_deletions_only_remove_restored_matches() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let mut c = Host::new(tmp.path(), "fresh");
    let kit = tmp.path().join("offline");
    let other = tmp.path().join("other");
    let backup = tmp.path().join("backup");
    a.run(Operation::Create(kit.clone())).unwrap();
    c.run(Operation::Create(other.clone())).unwrap();
    a.run(Operation::CreateGroup).unwrap();
    a.record("echo remove");
    a.record("echo keep");
    a.run(Operation::Sync).unwrap();
    a.run(Operation::Backup(backup.clone())).unwrap();
    c.run(Operation::Restore(kit.clone(), backup)).unwrap();
    c.record("echo local");
    let id = a
        .store
        .history(&a.id, &a.key)
        .unwrap()
        .events()
        .find(|e| e.command == "echo remove")
        .unwrap()
        .id
        .to_string();
    a.run(Operation::Purge(id, false)).unwrap();
    let marker = fs::read_dir(&a.dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|s| s == "purge"))
        .unwrap();
    let original = fs::read(&marker).unwrap();
    assert!(c.run(Operation::Reconcile(other, None)).is_err());
    let reconcile = || Operation::Reconcile(kit.clone(), None);
    fs::write(&marker, b"damaged").unwrap();
    assert!(c.run(reconcile()).is_err());
    assert_eq!(c.count(false), 3);
    fs::write(&marker, original).unwrap();
    c.run(reconcile()).unwrap();
    assert!(c.store.validate(&c.id).is_err());
    c.id = c.store.identity().unwrap();
    c.run(reconcile()).unwrap();
    let history = c.store.history(&c.id, &c.key).unwrap();
    assert_eq!(history.len(), 2);
    assert!(history.events().all(|e| e.command != "echo remove"));
}

#[test]
fn local_visibility_and_recovery_honour_deletions() {
    let tmp = tempfile::tempdir().unwrap();
    let mut a = Host::new(tmp.path(), "a");
    let mut b = Host::new(tmp.path(), "b");
    let c = Host::new(tmp.path(), "c");
    let kit = tmp.path().join("offline");
    let backup = tmp.path().join("backup");
    a.run(Operation::Create(kit.clone())).unwrap();
    a.run(Operation::CreateGroup).unwrap();
    b.run(Operation::Join(a.pin())).unwrap();
    a.run(Operation::Approve(b.pin())).unwrap();
    b.run(Operation::Sync).unwrap();
    a.record("old");
    a.run(Operation::Sync).unwrap();
    assert_eq!(b.count(true), 1);
    a.run(Operation::Backup(backup.clone())).unwrap();
    b.run(Operation::Visibility(a.pin(), false)).unwrap();
    b.id = b.store.identity().unwrap();
    assert_eq!(b.count(true), 0);
    b.run(Operation::Visibility(a.pin(), true)).unwrap();
    b.id = b.store.identity().unwrap();
    assert_eq!(b.count(true), 1);
    let id = a
        .store
        .history(&a.id, &a.key)
        .unwrap()
        .events()
        .next()
        .unwrap()
        .id
        .to_owned();
    a.run(Operation::Purge(id, false)).unwrap();
    a.id = a.store.identity().unwrap();
    assert_eq!(a.count(false), 0);
    assert_eq!(b.count(true), 0);
    c.run(Operation::Restore(kit, backup)).unwrap();
    assert_eq!(c.count(false), 0);
}

#[test]
#[ignore = "large encrypted backup round trip"]
fn large_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    let kit = tmp.path().join("kit");
    let file = tmp.path().join("backup");
    a.run(Operation::Create(kit.clone())).unwrap();
    for _ in 0..70 {
        a.record(&"a".repeat(512 * 1024));
    }
    a.run(Operation::Backup(file.clone())).unwrap();
    assert!(file.metadata().unwrap().len() > 64 * 1024 * 1024);
    b.run(Operation::Restore(kit, file)).unwrap();
    assert_eq!(b.store.history(&b.id, &b.key).unwrap().len(), 70);
}
#[test]
fn missing_chunk_and_truncation_do_not_publish() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    let kit = tmp.path().join("kit");
    let file = tmp.path().join("backup");
    a.run(Operation::Create(kit.clone())).unwrap();
    a.record("echo command");
    a.run(Operation::Backup(file.clone())).unwrap();
    let bytes = fs::read(&file).unwrap();
    let n = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    for bad in [
        &bytes[..bytes.len() - 2],
        &[&bytes[..8], &bytes[12 + n..]].concat()[..],
    ] {
        fs::write(&file, bad).unwrap();
        assert!(
            b.run(Operation::Restore(kit.clone(), file.clone()))
                .is_err()
        );
        assert!(!tmp.path().join("b/restored").exists());
    }
    fs::write(&file, bytes).unwrap();
    b.run(Operation::Restore(kit, file)).unwrap();
    assert_eq!(b.count(false), 1);
}

#[test]
fn sync_splits_large_commands_and_flushes_the_tail_once() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    a.run(Operation::CreateGroup).unwrap();
    b.run(Operation::Join(a.pin())).unwrap();
    a.run(Operation::Approve(b.pin())).unwrap();
    b.run(Operation::Sync).unwrap();
    let commands = [
        "x".repeat(180 * 1024),
        "y".repeat(180 * 1024),
        "z".repeat(400 * 1024),
        "echo tail".into(),
    ];
    for command in &commands {
        a.record(command);
    }
    let batches = || {
        fs::read_dir(&a.dir)
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|ext| ext == "batch")
            })
            .count()
    };
    a.run(Operation::Sync).unwrap();
    assert_eq!(batches(), 4);
    a.run(Operation::Sync).unwrap();
    assert_eq!(batches(), 4);
    let mut history = History::default();
    b.store
        .include_shared(&b.id, &b.key, &b.dir, &mut history)
        .unwrap();
    assert_eq!(history.len(), commands.len());
    for command in commands {
        assert!(history.events().any(|row| row.command == command));
    }
}

fn published_files(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let p = entry.unwrap().path();
            let bytes = fs::read(&p).unwrap();
            (p, bytes)
        })
        .collect()
}

#[test]
fn compact_keeps_audiences_pending_commands_and_recovery_separate() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    let c = Host::new(tmp.path(), "c");
    a.run(Operation::CreateGroup).unwrap();
    let send = |command| {
        a.record(command);
        a.run(Operation::Sync).unwrap();
    };
    send("before-join-1");
    send("before-join-2");
    b.run(Operation::Join(a.pin())).unwrap();
    a.run(Operation::Approve(b.pin())).unwrap();
    b.run(Operation::Sync).unwrap();
    b.record("peer");
    b.run(Operation::Sync).unwrap();
    send("no-recovery-1");
    send("no-recovery-2");
    let kit = tmp.path().join("offline");
    a.run(Operation::Create(kit.clone())).unwrap();
    send("recoverable-1");
    send("recoverable-2");
    let mut live =
        recursh_store::LiveHistory::new(&b.store, &b.id, &b.key, Some(b.dir.clone())).unwrap();
    let commands = |h: &History| {
        h.events()
            .map(|e| e.command.to_owned())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let expected = commands(live.history());
    assert_eq!(expected.len(), 5);
    a.record("still-private");
    let before = published_files(&a.dir);
    assert_eq!(
        a.text(Operation::Compact { dry_run: true }),
        "Would compact 2 batches into 1"
    );
    assert_eq!(before, published_files(&a.dir));
    assert_eq!(
        a.text(Operation::Compact { dry_run: false }),
        "Compacted 2 batches into 1"
    );
    let after = published_files(&a.dir);
    assert_eq!(after.len() + 1, before.len());
    live.refresh().unwrap();
    assert_eq!(commands(live.history()), expected);
    assert_eq!(
        a.text(Operation::Compact { dry_run: false }),
        "Nothing to compact"
    );
    assert_eq!(published_files(&a.dir), after);
    c.run(Operation::Restore(kit, a.dir.clone())).unwrap();
    assert_eq!(c.count(false), 2);
    assert!(a.text(Operation::Sync).starts_with("Published 1 "));
    assert_eq!(b.count(true), 6);
}

#[test]
fn compact_fails_closed_and_handles_out_of_order_delivery() {
    let tmp = tempfile::tempdir().unwrap();
    let mut a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    a.run(Operation::CreateGroup).unwrap();
    b.run(Operation::Join(a.pin())).unwrap();
    a.run(Operation::Approve(b.pin())).unwrap();
    b.run(Operation::Sync).unwrap();
    for cmd in ["echo one", "echo two", "echo three"] {
        a.record(cmd);
        a.run(Operation::Sync).unwrap();
    }
    let before = published_files(&a.dir);
    let is_batch = |p: &Path| p.extension().is_some_and(|ext| ext == "batch");
    let (path, bytes) = before.iter().find(|(p, _)| is_batch(p)).unwrap();
    fs::write(path, b"corrupt").unwrap();
    let corrupt = published_files(&a.dir);
    assert!(a.run(Operation::Compact { dry_run: false }).is_err());
    assert_eq!(published_files(&a.dir), corrupt);
    fs::remove_file(path).unwrap();
    assert!(a.run(Operation::Compact { dry_run: false }).is_err());
    fs::write(path, bytes).unwrap();
    assert_eq!(b.count(true), 3);
    a.run(Operation::Compact { dry_run: false }).unwrap();
    let after = published_files(&a.dir);
    let (new, data) = after.iter().find(|(p, _)| is_batch(p)).unwrap();
    // The checkpoint arrives before the replacement, with old files still present.
    for (p, d) in &before {
        if is_batch(p) {
            fs::write(p, d).unwrap();
        }
    }
    fs::remove_file(new).unwrap();
    assert!(
        b.store
            .include_shared(&b.id, &b.key, &b.dir, &mut History::default())
            .is_err()
    );
    fs::write(new, data).unwrap();
    assert_eq!(b.count(true), 3);
    let id = a
        .store
        .history(&a.id, &a.key)
        .unwrap()
        .events()
        .next()
        .unwrap()
        .id
        .to_owned();
    a.run(Operation::Purge(id, false)).unwrap();
    a.id = a.store.identity().unwrap();
    assert_eq!(b.count(true), 2);
}

#[test]
fn interrupted_compaction_keeps_one_view_across_checkpoint_switch() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    a.run(Operation::CreateGroup).unwrap();
    b.run(Operation::Join(a.pin())).unwrap();
    a.run(Operation::Approve(b.pin())).unwrap();
    b.run(Operation::Sync).unwrap();
    for cmd in ["echo first", "echo second"] {
        a.record(cmd);
        a.run(Operation::Sync).unwrap();
    }
    let before = published_files(&a.dir);
    let mut live =
        recursh_store::LiveHistory::new(&b.store, &b.id, &b.key, Some(b.dir.clone())).unwrap();
    let ids = |history: &History| {
        history
            .events()
            .map(|e| e.id.to_string())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let expected = ids(live.history());
    assert_eq!(expected.len(), 2);
    a.run(Operation::Compact { dry_run: false }).unwrap();
    let after = published_files(&a.dir);
    // Simulate a stop after writing the replacement but before switching the inventory.
    for (path, bytes) in &before {
        fs::write(path, bytes).unwrap();
    }
    live.refresh().unwrap();
    assert_eq!(ids(live.history()), expected);
    assert_eq!(b.count(true), 2);
    // The new checkpoint is durable but old files have yet to be unlinked.
    for (path, bytes) in &after {
        fs::write(path, bytes).unwrap();
    }
    live.refresh().unwrap();
    assert_eq!(ids(live.history()), expected);
    assert_eq!(b.count(true), 2);
    assert_eq!(
        a.text(Operation::Compact { dry_run: false }),
        "Nothing to compact"
    );
}

#[test]
fn device_overview_and_checkpoint_files() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    a.run(Operation::CreateGroup).unwrap();
    assert!(a.text(Operation::Pairing).contains(&a.pin()));
    b.run(Operation::Join(a.pin())).unwrap();
    assert!(b.text(Operation::Pairing).contains(&b.pin()));
    a.run(Operation::Approve(b.pin())).unwrap();
    b.run(Operation::Sync).unwrap();
    b.record("echo sample");
    b.run(Operation::Sync).unwrap();
    let peer = a.peer(Operation::Devices);
    assert_eq!(peer.host, "laptop");
    assert_eq!(peer.status, Status::Complete);
    assert!(
        a.progress(Operation::Progress)
            .devices
            .iter()
            .any(|row| row.host == "laptop")
    );
    let host = Some("laptop".to_owned());
    assert_eq!(
        a.detail(Operation::Info(host.clone())).row.fingerprint,
        b.pin()
    );
    let files = a.files(Operation::Files(host));
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].writer, b.id.writer());
    let filename = files[0].batches[0].name.clone();
    fs::remove_file(a.dir.join(&filename)).unwrap();
    assert_eq!(a.peer(Operation::Devices).status, Status::Incomplete);
    assert!(
        a.files(Operation::Files(Some("laptop".into())))[0]
            .batches
            .iter()
            .any(|batch| batch.state == BatchState::Missing)
    );
}

#[test]
fn retained_names_follow_execution_time_and_reject_collisions() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    let c = Host::new(tmp.path(), "c");
    a.run(Operation::CreateGroup).unwrap();
    for peer in [&b, &c] {
        peer.run(Operation::Join(a.pin())).unwrap();
        a.run(Operation::Approve(peer.pin())).unwrap();
        peer.run(Operation::Sync).unwrap();
    }
    b.run(Operation::Sync).unwrap(); // Accept the expanded roster before recording.
    for (name, time) in [
        ("old-example", 10),
        ("new-example", 30),
        ("late-example", 20),
    ] {
        b.record_at(name, name, time);
        b.run(Operation::Sync).unwrap();
        let detail = a.detail(Operation::Info(Some("old-example".into())));
        assert_eq!(
            detail.row.host,
            if time == 10 {
                "old-example"
            } else {
                "new-example"
            }
        );
    }
    let cache = tmp
        .path()
        .join("a")
        .join(format!("observed-hosts-v2-{}", b.id.writer()));
    let sealed = fs::read(&cache).unwrap();
    assert!(!String::from_utf8_lossy(&sealed).contains("new-example"));
    a.rows(Operation::Devices);
    assert_eq!(fs::read(&cache).unwrap(), sealed);
    c.record_at("other", "old-example", 50);
    c.run(Operation::Sync).unwrap();
    assert!(a.run(Operation::Info(Some("old-example".into()))).is_err());
    assert_eq!(
        a.detail(Operation::Info(Some(b.pin()))).row.host,
        "new-example"
    );
}

#[test]
fn observed_names_do_not_outlive_the_batches_that_carried_them() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    a.run(Operation::CreateGroup).unwrap();
    b.run(Operation::Join(a.pin())).unwrap();
    a.run(Operation::Approve(b.pin())).unwrap();
    b.run(Operation::Sync).unwrap();
    b.record_at("gone", "purged-example", 10);
    b.run(Operation::Sync).unwrap();
    assert_eq!(a.peer(Operation::Devices).host, "purged-example");
    let id = b
        .store
        .history(&b.id, &b.key)
        .unwrap()
        .events()
        .next()
        .unwrap()
        .id
        .to_owned();
    b.run(Operation::Purge(id, false)).unwrap();
    let rows = a.rows(Operation::Devices);
    assert!(
        !rows
            .iter()
            .any(|row| row.host == "purged-example" || row.names.contains_key("purged-example")),
        "{rows:?}"
    );
    assert!(
        a.run(Operation::Info(Some("purged-example".into())))
            .is_err()
    );
}

#[test]
fn unauthenticated_batches_are_reported_and_never_starve_discovery() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    a.run(Operation::CreateGroup).unwrap();
    b.run(Operation::Join(a.pin())).unwrap();
    a.run(Operation::Approve(b.pin())).unwrap();
    b.run(Operation::Sync).unwrap();
    for (command, host, time) in [
        ("one", "kept-one", 10),
        ("two", "kept-two", 20),
        ("three", "bad-one", 30),
        ("four", "bad-two", 40),
        ("five", "bad-three", 50),
        ("six", "bad-four", 60),
    ] {
        b.record_at(command, host, time);
        b.run(Operation::Sync).unwrap();
    }
    // Damage the four most recently written batches so they lead the probe order.
    let mut published: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(&a.dir)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            (path.metadata().unwrap().modified().unwrap(), path)
        })
        .filter(|(_, path)| path.extension().is_some_and(|ext| ext == "batch"))
        .collect();
    published.sort_by_key(|(modified, _)| *modified);
    assert_eq!(published.len(), 6);
    for (_, path) in published.iter().rev().take(4) {
        let mut bytes = fs::read(path).unwrap();
        bytes.push(0);
        fs::write(path, bytes).unwrap();
    }
    assert_eq!(a.peer(Operation::Devices).status, Status::Unauthenticated);
    // The rejected batches stop consuming probes, so a later inspection reaches
    // the batches that were never examined.
    assert_eq!(a.peer(Operation::Devices).status, Status::Unauthenticated);
    assert!(a.run(Operation::Info(Some("kept-one".into()))).is_ok());
    assert!(a.run(Operation::Info(Some("kept-two".into()))).is_ok());
    assert!(a.run(Operation::Info(Some("bad-one".into()))).is_err());
    assert!(
        a.files(Operation::Files(Some(b.pin())))[0]
            .batches
            .iter()
            .any(|batch| batch.state == BatchState::Unauthenticated)
    );
}

#[test]
fn an_unwritable_name_cache_does_not_hide_a_valid_inventory() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    a.run(Operation::CreateGroup).unwrap();
    b.run(Operation::Join(a.pin())).unwrap();
    a.run(Operation::Approve(b.pin())).unwrap();
    b.run(Operation::Sync).unwrap();
    b.record_at("sample", "blocked-example", 10);
    b.run(Operation::Sync).unwrap();
    // A directory where the cache belongs makes every replacement fail.
    fs::create_dir(
        tmp.path()
            .join("a")
            .join(format!("observed-hosts-v2-{}", b.id.writer())),
    )
    .unwrap();
    let peer = a.peer(Operation::Devices);
    assert_eq!(peer.host, "blocked-example");
    assert_eq!(peer.status, Status::Complete);
    assert!(
        !a.files(Operation::Files(Some(b.pin())))[0]
            .batches
            .is_empty()
    );
}

#[test]
fn a_damaged_local_batch_is_reported_instead_of_complete() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    a.run(Operation::CreateGroup).unwrap();
    b.run(Operation::Join(a.pin())).unwrap();
    a.run(Operation::Approve(b.pin())).unwrap();
    b.run(Operation::Sync).unwrap();
    a.record_at("mine", "local-example", 10);
    a.run(Operation::Sync).unwrap();
    let healthy = a.rows(Operation::Devices);
    let local = healthy
        .iter()
        .find(|row| row.location == Location::Local)
        .expect("a local row");
    assert_eq!(local.status, Status::Complete);
    // The local row keeps the operating system hostname, never a recorded one.
    assert!(
        !healthy
            .iter()
            .any(|row| row.host == "local-example" || row.names.contains_key("local-example"))
    );
    let path = fs::read_dir(&a.dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "batch"))
        .unwrap();
    let mut bytes = fs::read(&path).unwrap();
    bytes.push(0);
    fs::write(&path, bytes).unwrap();
    assert!(
        a.rows(Operation::Devices)
            .iter()
            .any(|row| row.status == Status::Unauthenticated)
    );
    assert!(a.files(Operation::Files(None)).iter().any(|device| {
        device
            .batches
            .iter()
            .any(|batch| batch.state == BatchState::Unauthenticated)
    }));
}

#[test]
fn a_revoked_installation_drops_its_own_derived_names() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Host::new(tmp.path(), "a");
    let b = Host::new(tmp.path(), "b");
    a.run(Operation::CreateGroup).unwrap();
    b.run(Operation::Join(a.pin())).unwrap();
    a.run(Operation::Approve(b.pin())).unwrap();
    b.run(Operation::Sync).unwrap();
    b.record_at("mine", "revoked-example", 10);
    b.run(Operation::Sync).unwrap();
    let cache = tmp
        .path()
        .join("b")
        .join(format!("observed-hosts-v2-{}", b.id.writer()));
    b.rows(Operation::Devices);
    assert!(cache.exists());
    a.run(Operation::Revoke(b.pin())).unwrap();
    // A failed sync records the removal before it reports the revocation.
    assert!(b.run(Operation::Sync).is_err());
    assert!(
        b.rows(Operation::Devices)
            .iter()
            .any(|row| row.status == Status::Revoked)
    );
    assert!(!cache.exists());
}
