#![allow(clippy::unwrap_used)]
use recursh_core::{Error, Event, History, display};

fn row(writer: &str, id: &str, start_us: i64, exit: i32) -> Event {
    Event {
        writer: writer.into(),
        id: id.into(),
        command: "kubectl logs -n production deployment/api".into(),
        host: "laptop".into(),
        session: "s".into(),
        shell: "zsh".into(),
        version: "5.9".into(),
        executable: "/bin/zsh".into(),
        physical: None,
        logical: "/repo".into(),
        start_us,
        duration_us: 123,
        exit,
    }
}

#[test]
fn filter_before_collapse_across_renames_duplicates_and_reordered_writers() {
    let mut history = History::default();
    let mut renamed = row("a", "2", 4, 0);
    renamed.host = "renamed".into();
    let mut other = row("c", "1", 2, 0);
    other.command = "docker logs api".into();
    for e in [
        renamed.clone(),
        other,
        row("b", "1", 3, 1),
        row("a", "1", 1, 0),
        renamed,
    ] {
        history.insert(e).unwrap();
    }
    let hits = history
        .recent("api logs", 10, true, |e| e.exit == 0 && e.host == "laptop")
        .unwrap();
    assert_eq!(hits.iter().map(|e| e.start_us).collect::<Vec<_>>(), [2, 1]);
    assert_eq!(
        history
            .recent("ctl prod", 1, true, |e| e.writer != "a")
            .unwrap()[0]
            .writer,
        "b"
    );
    assert_eq!(
        history.recent("--oops", 1, true, |_| true).unwrap().len(),
        0
    );
    assert_eq!(history.recent("", 10, false, |_| true).unwrap().len(), 4);
    assert_eq!(history.top(1, |_| true)[0].1, 3);
    assert!(matches!(
        history.insert(row("a", "1", 5, 0)),
        Err(Error::Conflict)
    ));
}

#[test]
fn screen_before_persistence_and_escape_before_display() {
    let mut e = row("a", "1", 1, 0);
    e.screen().unwrap();
    for input in [
        " echo private",
        "echo hi\nexport API_KEY=example",
        "curl https://me:pass@host",
        "echo '-----BEGIN PRIVATE KEY-----'",
        "echo token=abc",
    ] {
        e.command = input.into();
        assert!(e.screen().is_err());
    }
    e.command = "echo ok".into();
    e.logical = "/password=example".into();
    assert!(e.screen().is_err());
    assert_eq!(display("a\n\x1b[2J\r"), "a↵�[2J�");
}

#[test]
fn merge_disjoint_blocks_with_ties_repeats_and_filters() {
    let mut h = History::default();
    for i in (0..270).rev() {
        let mut e = row("a", &format!("{i:03}"), i % 10, i32::from(i % 2 != 0));
        e.command = format!("echo {}", i % 7);
        h.block(vec![e], None).unwrap();
    }
    let mut expected: Vec<_> = h.events().filter(|e| e.exit == 0).collect();
    expected.sort_by_key(|e| (std::cmp::Reverse(e.start_us), &e.id));
    let mut seen = std::collections::HashSet::new();
    expected.retain(|e| seen.insert(&e.command));
    let hits = h.recent("echo", 5, true, |e| e.exit == 0).unwrap();
    assert!(hits == expected[..5]);
}

#[test]
fn result_limit_does_not_bound_history_or_live_updates() {
    let mut history = History::default();
    let mut old = row("a", "old", 0, 0);
    old.command = "echo oldest".into();
    history.insert(old).unwrap();
    for i in 1..=10_000 {
        let mut event = row("b", &i.to_string(), i, 0);
        event.command = format!("echo recent-{i}");
        history.insert(event).unwrap();
    }
    let visible = history.recent("", 10_000, true, |_| true).unwrap();
    assert_eq!(visible.len(), 10_000);
    assert_eq!(visible.last().unwrap().start_us, 1);
    let hits = history.recent("oldest", 1, true, |_| true).unwrap();
    assert_eq!(hits[0].id, "old");
    let mut live = row("c", "live", 10_001, 1);
    live.command = "echo oldest".into();
    history.insert(live).unwrap();
    let hits = history.recent("oldest", 1, true, |_| true).unwrap();
    assert_eq!(hits[0].id, "live");
    let hits = history.recent("oldest", 1, true, |e| e.exit == 0).unwrap();
    assert_eq!(hits[0].id, "old");
    let hits = history.recent("oldest", 2, false, |_| true).unwrap();
    assert_eq!(
        hits.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        ["live", "old"]
    );
}
