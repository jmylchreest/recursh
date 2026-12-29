#![allow(clippy::unwrap_used)]
use recursh_core::{CandidateSet, Error, Event, History, display};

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
        user: None,
        logical: "/repo".into(),
        start_us,
        duration_us: Some(123),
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
    for eligible in [
        " echo allowed",
        "\techo allowed",
        "git push -u origin main",
        "systemctl --user status example.service",
        "sort -u file.txt",
        "diff -u a.txt b.txt",
        "python -u script.py",
    ] {
        e.command = eligible.into();
        e.screen().unwrap();
    }
    let creds = ["demo", "synthetic"].join(":");
    let spaced_creds = ["demo user", "synthetic"].join(":");
    for input in [
        String::new(),
        "   ".into(),
        "\t\n".into(),
        "echo hi\nexport API_KEY=example".into(),
        "curl https://me:pass@host".into(),
        "echo '-----BEGIN PRIVATE KEY-----'".into(),
        "echo token=abc".into(),
        "  echo token=abc".into(),
        format!("curl --user {creds} https://example.invalid"),
        format!("curl -u {creds} https://example.invalid"),
        format!("curl --user={creds} https://example.invalid"),
        format!("curl --user=\"{creds}\" https://example.invalid"),
        format!("curl --user '{creds}' https://example.invalid"),
        format!("curl -u '{creds}' https://example.invalid"),
        format!("curl -u{creds} https://example.invalid"),
        format!("curl --user \"{spaced_creds}\" https://example.invalid"),
        format!("git push -u origin main && curl --user {creds} https://example.invalid"),
        format!("systemctl --user status example.service; curl -u {creds} https://example.invalid"),
        format!("echo ok|curl -u {creds} https://example.invalid"),
        format!("  curl --user {creds} https://example.invalid"),
    ] {
        e.command = input;
        assert!(
            e.screen().is_err(),
            "expected screening for {:?}",
            e.command
        );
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
        h.block(&[e]).unwrap();
    }
    let mut expected: Vec<_> = h.events().filter(|e| e.exit == 0).collect();
    expected.sort_by_key(|e| (std::cmp::Reverse(e.start_us), e.id));
    let mut seen = std::collections::HashSet::new();
    expected.retain(|e| seen.insert(e.command));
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
        hits.iter().map(|e| e.id).collect::<Vec<_>>(),
        ["live", "old"]
    );
}

#[test]
fn packed_rows_preserve_metadata_and_live_identity() {
    let mut a = row("laptop", "0", -1, -1);
    a.user = Some("alex".into());
    a.physical = Some("/repo/界".into());
    a.logical = "/linked".into();
    a.duration_us = Some(u64::MAX);
    a.command = "echo 🌌\n世界".into();
    let mut b = row("laptop", "1", 1, 0);
    b.command = a.command.clone();
    b.host = String::new();
    b.duration_us = None;
    let mut c = row("laptop", "2", 2, 1);
    c.physical = Some(String::new());
    let events = [a, b, c];
    let payload = History::default().block(&events).unwrap().unwrap();
    let mut history = History::default();
    assert!(!history.reopen("other", &payload).unwrap());
    assert!(history.is_empty());
    assert!(history.reopen("laptop", &payload).unwrap());
    assert!(history.events().eq(events.iter().map(Event::view)));
    history.insert(events[0].clone()).unwrap();
    assert_eq!(history.len(), 3);
    let mut conflict = events[0].clone();
    conflict.host = "other".into();
    assert!(matches!(history.insert(conflict), Err(Error::Conflict)));
    let results = history
        .recent("世界", 5, true, |e| e.physical == Some("/repo/界"))
        .unwrap();
    assert!(results == [events[0].view()]);
    let fresh = row("peer", "0", 3, 0);
    history.insert(fresh.clone()).unwrap();
    assert!(
        history.search("", 10, false).unwrap()
            == [
                fresh.view(),
                events[2].view(),
                events[1].view(),
                events[0].view()
            ]
    );
    assert_eq!(history.top(2, |_| true).len(), 2);
}

#[test]
fn invalid_blocks_do_not_publish_rows() {
    let a = row("laptop", "aa", 2, 0);
    let b = row("laptop", "bb", 3, 0);
    let mut history = History::default();
    history.insert(b.clone()).unwrap();
    assert!(matches!(
        history.block(&[a.clone(), b]),
        Err(Error::Conflict)
    ));
    assert_eq!(history.len(), 1);
    history.insert(a.clone()).unwrap();
    let mut payload = History::default().block(&[a]).unwrap().unwrap();
    let mut reopened = History::default();
    for n in 0..payload.len() {
        assert!(!reopened.reopen("laptop", &payload[..n]).unwrap());
    }
    payload.extend_from_slice(&[0]);
    assert!(!reopened.reopen("laptop", &payload).unwrap());
    payload.pop();
    let start = payload.len() - 40;
    for bad in [0, u16::MAX] {
        payload[start..start + 2].copy_from_slice(&bad.to_le_bytes());
        assert!(!reopened.reopen("laptop", &payload).unwrap());
    }
    assert!(reopened.is_empty());
}

#[test]
fn prefix_stream_preserves_executions_and_pending_rows() -> Result<(), Error> {
    let mut h = History::default();
    let mut events = [
        row("a", "1", 1, 0),
        row("a", "2", 2, 1),
        row("a", "3", 3, 0),
    ];
    events[2].command = "Kubectl logs".into();
    h.block(&events)?;
    for count in [2, 3] {
        let mut stamps = Vec::new();
        h.visit_prefix("kubectl ", |e| stamps.push(e.start_us))?;
        stamps.sort_unstable();
        assert_eq!(stamps, (1..=count).collect::<Vec<_>>());
        if count == 2 {
            h.insert(row("b", "1", 3, 0))?;
            let mut other = row("b", "2", 4, 0);
            other.command = "git status".into();
            h.insert(other)?;
        }
    }
    Ok(())
}

#[test]
fn fuzzy_stream_narrows_sealed_rows_with_live_inserts() -> Result<(), Error> {
    let mut history = History::default();
    let mut other = row("a", "2", 2, 0);
    other.command = "git status".into();
    history.block(&[row("a", "1", 1, 0), other])?;
    history.insert(row("b", "1", 3, 0))?;
    let mut stamps = Vec::new();
    history.refine(&mut CandidateSet::default(), "kctl", |e| {
        stamps.push(e.start_us);
        true
    })?;
    stamps.sort_unstable();
    assert_eq!(stamps, [1, 3]);
    Ok(())
}
