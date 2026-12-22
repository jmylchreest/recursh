#![allow(clippy::unwrap_used)]
use recursh_core::Event;
use recursh_store::{Error, Store};
use std::{fs, io::Write, thread};
use tempfile::tempdir;

fn row(writer: &str, i: i64) -> Event {
    Event {
        writer: writer.into(),
        id: i.to_string(),
        command: format!("echo journal-canary\necho {i}"),
        host: "laptop".into(),
        session: "session".into(),
        shell: "zsh".into(),
        version: "5.9".into(),
        executable: "/bin/zsh".into(),
        physical: None,
        user: None,
        logical: "/sensitive/path".into(),
        start_us: i,
        duration_us: Some(0),
        exit: 0,
    }
}
#[test]
fn concurrent_append_recovery_and_lock() {
    let dir = tempdir().unwrap();
    let store = Store::new(dir.path().join("local")).unwrap();
    let (id, key) = store.setup(b"synthetic test").unwrap();
    let id = store.set_active(&id, true).unwrap();
    let append = |i| store.capture(&id, &key, &row(id.writer(), i));
    let mut committed = Vec::new();
    let mut busy = Vec::new();
    thread::scope(|scope| {
        let writers: Vec<_> = (0..32)
            .map(|i| (i, scope.spawn(move || append(i))))
            .collect();
        for (i, writer) in writers {
            match writer.join().unwrap() {
                Ok(()) => committed.push(i),
                Err(Error::Busy) => busy.push(i),
                Err(e) => panic!("writer {i}: {e:?}"),
            }
        }
    });
    // A slow disk can exhaust the hook's lock budget. Check the exact
    // committed set before resubmitting rejected events without contention.
    let recorded = || {
        let history = store.history(&id, &key).unwrap();
        let mut ids: Vec<_> = history
            .recent("", 100, false, |_| true)
            .unwrap()
            .iter()
            .map(|event| event.id.parse::<i64>().unwrap())
            .collect();
        ids.sort_unstable();
        ids
    };
    assert_eq!(recorded(), committed);
    for i in busy {
        append(i).unwrap();
    }
    let file = dir.path().join("local/journal");
    let bytes = fs::read(&file).unwrap();
    for needle in ["journal-canary", "/sensitive/path", "laptop"] {
        assert!(!bytes.windows(needle.len()).any(|s| s == needle.as_bytes()));
    }
    fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap()
        .write_all(b"unfinished")
        .unwrap();
    assert_eq!(recorded(), (0..32).collect::<Vec<_>>());
    append(32).unwrap();
    assert_eq!(recorded(), (0..33).collect::<Vec<_>>());
    let mut bad = row(id.writer(), 34);
    bad.command = "password=canary".into();
    assert!(matches!(
        store.append(&id, &key, &bad),
        Err(Error::Policy(_))
    ));
    let mut damaged = fs::read(&file).unwrap();
    damaged[20] ^= 1;
    fs::write(&file, &damaged).unwrap();
    assert!(store.history(&id, &key).is_err());
    fs::write(&file, &damaged[..4]).unwrap();
    assert!(store.history(&id, &key).is_err());
    assert!(store.append(&id, &key, &row(id.writer(), 35)).is_err());
    let original = dir.path().join("original");
    fs::rename(&file, &original).unwrap();
    std::os::unix::fs::symlink(&original, &file).unwrap();
    assert!(matches!(
        store.append(&id, &key, &row(id.writer(), 36)),
        Err(Error::Io(_))
    ));
    let locked = store.set_active(&id, false).unwrap();
    assert!(!locked.active());
    assert!(matches!(
        store.append(&id, &key, &row(id.writer(), 36)),
        Err(Error::Changed)
    ));
}

#[test]
fn setup_race_preserves_one_identity_and_passphrase() {
    let dir = tempdir().unwrap();
    let store = Store::new(dir.path().join("local")).unwrap();
    let pass = b"synthetic passphrase";
    let (first, second) = thread::scope(|scope| {
        let other = scope.spawn(|| store.setup(pass));
        (store.setup(pass), other.join().unwrap())
    });
    assert_ne!(first.is_ok(), second.is_ok());
    let (id, key) = first.or(second).unwrap();
    store.validate(&id).unwrap();
    assert!(id.unwrap_key(b"wrong").is_err());
    let recovered = id.unwrap_key(pass).unwrap();
    store.history(&id, &recovered).unwrap();
    store.history(&id, &key).unwrap();
}

#[test]
fn journal_format_guard_accepts_legacy_and_rejects_future_versions() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("local");
    let store = Store::new(root.clone()).unwrap();
    let (id, key) = store.reserve().unwrap();
    store.finish(&id, Some(&key)).unwrap();
    let path = root.join("identity-v1");
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    data.as_object_mut().unwrap().remove("journal_version");
    fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
    store.validate(&id).unwrap();
    data["journal_version"] = 2.into();
    fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
    assert!(store.identity().is_err());
    assert!(store.append(&id, &key, &row(id.writer(), 1)).is_err());
    assert!(!root.join("journal").exists());
}

#[test]
#[ignore = "sustained synthetic journal contention"]
fn sustained_capture() {
    let dir = tempdir().unwrap();
    let store = Store::new(dir.path().join("local")).unwrap();
    let (id, key) = store.setup(b"synthetic").unwrap();
    let id = store.set_active(&id, true).unwrap();
    let start = std::sync::Barrier::new(32);
    let mut times = vec![];
    let mut busy = 0;
    thread::scope(|scope| {
        let tasks: Vec<_> = (0..32)
            .map(|w| {
                let (store, id, key, start) = (&store, &id, &key, &start);
                scope.spawn(move || {
                    start.wait();
                    (0..32)
                        .map(|i| {
                            let t = std::time::Instant::now();
                            let result = store.capture(id, key, &row(id.writer(), w * 32 + i));
                            (t.elapsed(), result)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for task in tasks {
            for (time, result) in task.join().unwrap() {
                times.push(time);
                match result {
                    Ok(()) => (),
                    Err(Error::Busy) => busy += 1,
                    Err(e) => panic!("{e:?}"),
                }
            }
        }
    });
    times.sort_unstable();
    let n = times.len();
    assert_eq!(store.history(&id, &key).unwrap().len(), n - busy);
    eprintln!(
        "{busy}/{n} busy, p95 {:?}, max {:?}",
        times[n * 95 / 100],
        times[n - 1]
    );
}
