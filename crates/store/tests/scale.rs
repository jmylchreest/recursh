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
        executable: "zsh".into(),
        version: "5".into(),
        exit: 0,
        start_us: n,
        duration_us: 1000,
    }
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
