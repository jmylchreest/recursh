#![allow(clippy::unwrap_used)]
use recursh_core::Event;
use recursh_store::{LiveHistory, Store, identifier};
use std::fmt::Write;
use std::{fs, time::Instant};

fn row(writer: &str, n: i64) -> Event {
    Event {
        writer: writer.into(),
        id: identifier().unwrap(),
        command: format!("echo synthetic-canary {}", n % 10000),
        shell: "zsh".into(),
        session: "bench".into(),
        host: "bench".into(),
        logical: "/bench".into(),
        physical: None,
        user: None,
        executable: "zsh".into(),
        version: "5".into(),
        exit: 0,
        start_us: n,
        duration_us: Some(1000),
    }
}

#[test]
fn import_cache_tracks_source_and_indexes_on_demand() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let store = Store::new(state.clone()).unwrap();
    let (id, key) = store.reserve().unwrap();
    store.finish(&id, Some(&key)).unwrap();
    let cache = tmp.path().join("cache");
    let load = || LiveHistory::cached(&store, &id, &key, None, Some(cache.clone()));
    let events = (0..4100).map(|n| row(id.writer(), n)).collect();
    store.import(&id, &key, events, false).unwrap();
    let source = state.join("imports-v1");
    let original = fs::read(&source).unwrap();
    assert_eq!(load().unwrap().history().len(), 4100);
    let path = cache
        .join("timeline-v1")
        .join(id.writer())
        .join("imports.block");
    let bytes = fs::read(&path).unwrap();
    assert!(!bytes.windows(16).any(|w| w == b"synthetic-canary"));
    store.append(&id, &key, &row(id.writer(), 4100)).unwrap();
    let live = load().unwrap();
    for _ in 0..2 {
        let matches = live.history().search("synthetic-canary", 5, true).unwrap();
        assert_eq!(
            matches.iter().map(|e| e.start_us).collect::<Vec<_>>(),
            [4100, 4099, 4098, 4097, 4096]
        );
    }
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::write(&path, b"corrupt cache").unwrap();
    assert_eq!(load().unwrap().history().len(), 4101);
    store
        .import(&id, &key, vec![row(id.writer(), 4101)], false)
        .unwrap();
    assert_eq!(load().unwrap().history().len(), 4102);
    fs::write(&source, original).unwrap();
    assert_eq!(load().unwrap().history().len(), 4101);
    fs::write(&source, b"corrupt import").unwrap();
    assert!(load().is_err());
    fs::remove_file(&source).unwrap();
    assert_eq!(load().unwrap().history().len(), 1);
}

#[test]
fn disposable_cache_checks_source_and_recovers() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::new(tmp.path().join("state")).unwrap();
    let (id, key) = store.reserve().unwrap();
    store.finish(&id, Some(&key)).unwrap();
    let cache = tmp.path().join("cache");
    for n in 0..128 {
        store.append(&id, &key, &row(id.writer(), n)).unwrap();
    }
    let load = || LiveHistory::cached(&store, &id, &key, None, Some(cache.clone()));
    for _ in 0..2 {
        assert_eq!(load().unwrap().history().len(), 128);
    }
    let path = cache.join("timeline-v1").join(id.writer()).join("0.block");
    let bytes = fs::read(&path).unwrap();
    assert!(!bytes.windows(16).any(|w| w == b"synthetic-canary"));
    fs::write(&path, b"unknown format").unwrap();
    assert_eq!(load().unwrap().history().len(), 128);
    let rebuilt = fs::read(&path).unwrap();
    assert_ne!(rebuilt, b"unknown format");
    let reopened = load().unwrap();
    let matches = reopened.history().search("canary 127", 1, true).unwrap();
    assert_eq!(matches[0].start_us, 127);
    assert_eq!(fs::read(&path).unwrap(), rebuilt);
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
    store.append(&id, &key, &row(id.writer(), 128)).unwrap();
    assert_eq!(load().unwrap().history().len(), 129);
    let journal = tmp.path().join("state/journal");
    let mut damaged = fs::read(&journal).unwrap();
    damaged[11] ^= 1;
    fs::write(journal, damaged).unwrap();
    assert!(load().is_err());
}
#[test]
#[ignore = "synthetic benchmark, run with --release --ignored --nocapture"]
fn timeline() {
    let n = std::env::var("RECURSH_BENCH_ROWS")
        .unwrap_or_else(|_| "100000".into())
        .parse::<i64>()
        .unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::new(tmp.path().join("state")).unwrap();
    let (id, key) = store.reserve().unwrap();
    store.finish(&id, Some(&key)).unwrap();
    let mut timings = Vec::new();
    for i in 0..n {
        let event = row(id.writer(), i);
        let t = Instant::now();
        store.append(&id, &key, &event).unwrap();
        timings.push(t.elapsed());
    }
    timings.sort_unstable();
    let mut output = format!(
        "{n} rows, durable append p95 {:?}",
        timings[timings.len() * 95 / 100]
    );
    for name in ["uncached", "build", "reopen"] {
        let t = Instant::now();
        let live = LiveHistory::cached(
            &store,
            &id,
            &key,
            None,
            (name != "uncached").then(|| tmp.path().join("cache")),
        )
        .unwrap();
        let h = live.history();
        assert_eq!(h.recent("echo", 20, true, |_| true).unwrap().len(), 20);
        write!(output, "\n{name} first result {:?}", t.elapsed()).unwrap();
        timings.clear();
        for query in ["echo", "canary 42", "a", "missing", "9999"]
            .into_iter()
            .cycle()
            .take(100)
        {
            let t = Instant::now();
            std::hint::black_box(h.recent(query, 20, true, |_| true).unwrap());
            timings.push(t.elapsed());
        }
        timings.sort_unstable();
        write!(
            output,
            " warm p50 {:?} p95 {:?} p99 {:?}",
            timings[50], timings[95], timings[99]
        )
        .unwrap();
    }
    std::io::Write::write_all(&mut std::io::stdout(), output.as_bytes()).unwrap();
}

#[test]
fn indexed_prefix_matches_fallback_and_checks_sources() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let cache = tmp.path().join("cache");
    let store = Store::new(state.clone()).unwrap();
    let (id, key) = store.reserve().unwrap();
    store.finish(&id, Some(&key)).unwrap();
    let events = (0..150)
        .map(|i| {
            let mut e = row(id.writer(), i);
            e.command = match i {
                0 => "écho".into(),
                1 => "écho denied".into(),
                2 => "écho\nmultiline".into(),
                3..=5 => format!("écho {i}"),
                _ => format!("other {i}"),
            };
            e.exit = i32::from(i == 1);
            e
        })
        .collect();
    store.import(&id, &key, events, false).unwrap();
    let lookup = || {
        let mut hits = Vec::new();
        assert!(
            store
                .visit_prefix(&id, &key, &cache, "écho", |_, stamp| hits.push(stamp))
                .unwrap()
        );
        hits.sort_unstable();
        hits
    };
    assert_eq!(lookup(), [3, 4, 5]);
    let path = cache
        .join("timeline-v1")
        .join(id.writer())
        .join("imports.prefix");
    assert!(
        !fs::read(&path)
            .unwrap()
            .windows(5)
            .any(|b| b == "écho".as_bytes())
    );
    assert_eq!(lookup(), [3, 4, 5]);
    fs::write(&path, b"damaged").unwrap();
    assert_eq!(lookup(), [3, 4, 5]);
    fs::write(state.join("imports-v1"), b"broken").unwrap();
    assert!(
        store
            .visit_prefix(&id, &key, &cache, "écho", |_, _| panic!())
            .is_err()
    );
}
