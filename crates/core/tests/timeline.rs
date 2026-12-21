//! Measure decoded cache blocks and searches without filesystem or encryption costs.
#![allow(clippy::unwrap_used)]
use recursh_core::{Event, History};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};

fn event(i: usize, interleaved: bool) -> Event {
    let n = if interleaved {
        (i % 4096) * 4096 + i / 4096
    } else {
        i
    };
    let command = [
        "git status",
        "cargo test --package",
        "kubectl logs deployment/api",
        "git checkout",
    ][i % 4];
    Event {
        writer: format!("device-{:025}", i / 4096 % 3),
        id: format!("{i:032x}"),
        command: format!("{command} project-{}", i % 16381),
        host: "laptop".into(),
        session: "session".into(),
        shell: "zsh".into(),
        version: "5.9".into(),
        executable: "/bin/zsh".into(),
        physical: None,
        user: None,
        logical: "/work".into(),
        start_us: i64::try_from(n / 2).unwrap(),
        duration_us: Some(123),
        exit: i32::from(i.is_multiple_of(17)),
    }
}

#[test]
#[ignore = "synthetic cached timeline benchmark, run with --release --ignored --nocapture"]
fn cached_timeline() {
    let count =
        std::env::var("RECURSH_BENCH_ROWS").map_or(100_000, |s| s.parse::<usize>().unwrap());
    let interleaved = std::env::var_os("RECURSH_BENCH_INTERLEAVED").is_some();
    let mut history = History::default();
    let mut open = Duration::ZERO;
    for first in (0..count).step_by(4096) {
        let events: Vec<_> = (first..count.min(first + 4096))
            .map(|i| event(i, interleaved))
            .collect();
        let bytes = History::default().block(&events).unwrap().unwrap();
        let start = Instant::now();
        assert!(history.reopen(&events[0].writer, &bytes).unwrap());
        open += start.elapsed();
    }
    let start = Instant::now();
    let first = history.search("", 10000, true).unwrap();
    let elapsed = start.elapsed();
    println!(
        "rows={count} interleaved={interleaved} open_us={} first_us={} total_us={} hits={}",
        open.as_micros(),
        elapsed.as_micros(),
        (open + elapsed).as_micros(),
        first.len()
    );
    let mut digest = DefaultHasher::new();
    for (query, limit, distinct, failed) in [
        ("", 10000, true, false),
        ("git", 10000, true, false),
        ("project-123", 10000, true, false),
        ("missing", 10000, true, false),
        ("", 10000, false, false),
        ("git", 10000, true, true),
        ("git", 20, true, false),
    ] {
        let mut times = Vec::new();
        for pass in 0..11 {
            let start = Instant::now();
            let hits = if failed {
                history.recent(query, limit, distinct, |e| e.exit != 0)
            } else {
                history.search(query, limit, distinct)
            }
            .unwrap();
            times.push(start.elapsed());
            if pass == 0 {
                for hit in &hits {
                    hit.id.hash(&mut digest);
                }
            }
            std::hint::black_box(hits);
        }
        times.sort_unstable();
        println!(
            "{query:?} limit={limit} distinct={distinct} failed={failed} median_us={} digest={:x}",
            times[5].as_micros(),
            digest.finish()
        );
    }
}
