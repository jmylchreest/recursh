//! Synthetic history only. Run with one test thread to isolate measurements.
use super::Query;
use crate::{
    View,
    matching::{Matcher, Mode, Ranking},
};
use indicis::{
    Batch, Diagnostics, Engine, Record, Request, Resident, ResidentOptions, Selection,
    composition::{self, Collection, Fusion},
};
use recursh_core::{Event, History};
use serde_json::json;
use std::{hint::black_box, time::Instant};

fn measure<T>(mut run: impl FnMut() -> anyhow::Result<T>) -> anyhow::Result<(u128, u128)> {
    let mut samples = Vec::new();
    for _ in 0..21 {
        let start = Instant::now();
        black_box(run()?);
        samples.push(start.elapsed().as_micros());
    }
    samples.sort_unstable();
    Ok((samples[10], samples[19]))
}

fn count() -> anyhow::Result<usize> {
    Ok(std::env::var("RECURSH_BENCH_ROWS")
        .unwrap_or_else(|_| "100000".into())
        .parse()?)
}

fn command(i: usize) -> String {
    let tool = [
        "git status",
        "cargo test",
        "kubectl logs",
        "git checkout",
        "docker build",
    ][i % 5];
    format!("{tool} project{}", i % 16381)
}

#[test]
#[ignore = "resident engine comparison"]
fn benchmark_search_indexes() -> anyhow::Result<()> {
    let n = count()?;
    for analyzed in [false, true] {
        let weights = if analyzed {
            serde_json::from_value(
                json!({"policy":{"text":{"kind":"text","analyzer":"identifier-1"}}}),
            )?
        } else {
            indicis::Weights::default()
        };
        let mut records = Vec::new();
        for i in 0..n {
            let mut r = Record::new("device", i.to_string(), command(i));
            r.time = i64::try_from(i)?;
            if !analyzed {
                r.fields.insert("host".into(), format!("host{}", i % 32));
                r.numbers.insert("exit".into(), i64::from(i % 17 == 0));
            }
            records.push(r);
        }
        let start = Instant::now();
        let raw = Resident::from_batch(Batch {
            version: 1,
            records,
            weights,
            queries: vec![],
        })?;
        println!(
            "rows={n} analyzed={analyzed} resident_ms={}",
            start.elapsed().as_millis()
        );
        let requests = if analyzed {
            vec![("token", Request::literal("project1234"))]
        } else {
            vec![
                ("rare", Request::literal("project1234")),
                ("common", Request::literal("git")),
                (
                    "filtered",
                    serde_json::from_value(
                        json!({"text":"git","filter":{"all":[{"eq":["host","host3"]},{"range":["exit",1,1]},{"range":["time",0,n/2]}]}}),
                    )?,
                ),
                (
                    "subsequence",
                    serde_json::from_value(json!({"text":"gco","subsequence":true}))?,
                ),
            ]
        };
        let plans = if analyzed {
            vec![vec![], vec![Engine::Terms]]
        } else {
            vec![
                vec![],
                vec![Engine::Equality],
                vec![Engine::Trigram],
                vec![Engine::Trigram, Engine::Equality],
            ]
        };
        for engines in plans {
            let start = Instant::now();
            let view = if engines.is_empty() {
                raw.clone()
            } else {
                raw.clone().configured(ResidentOptions {
                    engines: engines.clone(),
                    trigram_fields: vec![],
                    prepare: false,
                    budget: 512 << 20,
                })?
            };
            let build = start.elapsed().as_millis();
            for (name, request) in &requests {
                let selection = Selection::default();
                let mut d = Diagnostics::default();
                let actual = view.search_with(request, &selection, Some(&mut d))?;
                assert_eq!(
                    serde_json::to_value(&actual)?,
                    serde_json::to_value(raw.search(request)?)?
                );
                let times = measure(|| Ok(view.search_with(request, &selection, None)?))?;
                println!(
                    "{engines:?} build_ms={build} index_bytes={} {name} hits={} visited={} used={:?} us={times:?}",
                    d.index_bytes, actual.total, d.rows_visited, d.engines
                );
            }
        }
    }
    Ok(())
}

pub(super) fn row(i: usize, text: String, now: i64) -> Event {
    Event {
        writer: "a".into(),
        id: i.to_string(),
        command: text,
        host: format!("host{}", i % 32),
        user: None,
        session: "test".into(),
        shell: "sh".into(),
        version: String::new(),
        executable: String::new(),
        logical: "/elsewhere".into(),
        physical: None,
        start_us: now,
        duration_us: None,
        exit: i32::from(i % 17 == 0),
    }
}

#[test]
#[ignore = "picker full-query latency"]
fn benchmark_search_picker() -> anyhow::Result<()> {
    let n = count()?;
    let mut history = History::default();
    for i in 0..n {
        history.insert(row(i, command(i), i64::try_from(i)?))?;
    }
    history.search("", 1, false)?;
    for ranking in [Ranking::Balanced, Ranking::Relevance, Ranking::Frequency] {
        let view = View {
            limit: 20,
            ranking: Some(ranking),
            ..View::default()
        };
        for text in [
            "git",
            "gco",
            "project1234",
            "git @host3",
            "git @host3 exit:1",
        ] {
            let q = view.filters.parse(text)?;
            let m = Matcher::new(Mode::Fuzzy, &q.text);
            let hits = view.results(&history, &q, &m, false)?;
            let times = measure(|| view.results(&history, &q, &m, false))?;
            println!(
                "rows={n} {ranking:?} {text} hits={} us={times:?}",
                hits.len()
            );
        }
    }
    Ok(())
}

const COMMANDS: &[(&str, usize, bool, bool)] = &[
    ("git status", 12, true, false),
    ("git stash list", 1, false, false),
    ("git checkout main", 6, true, false),
    ("git checkout feature", 2, false, false),
    ("cargo test --workspace", 8, true, false),
    ("cargo test --lib", 3, false, true),
    ("cargo build --release", 6, true, false),
    ("docker build .", 2, false, false),
    ("docker compose up", 7, true, true),
    ("kubectl logs api", 5, true, false),
    ("kubectl get pods", 3, true, true),
    ("make deploy", 4, true, false),
    ("./deploy staging", 1, false, false),
    ("npm run deploy", 10, false, false),
    ("rg TODO src", 4, true, false),
    ("ssh staging", 7, false, true),
    ("git log --oneline", 4, true, false),
    ("git diff --stat", 6, true, true),
    ("git push origin main", 2, true, true),
    ("echo git status", 2, false, false),
    ("env RUST_LOG=debug cargo test", 1, false, true),
    ("sudo docker build .", 1, false, false),
    ("history | grep kubectl", 1, false, false),
    ("printf '%s' 'git checkout main'", 1, false, false),
    ("man ssh", 1, false, false),
    ("git stash pop", 1, false, true),
    ("docker ps", 1, false, true),
];

// One intended command per task, including exact commands, abbreviations,
// argument lookups, and repeated commands used in different contexts.
const TASKS: &[(&str, usize)] = &[
    ("git status", 0),
    ("git sta", 0),
    ("gst", 0),
    ("git stash", 25),
    ("git che", 2),
    ("gco", 2),
    ("checkout feature", 3),
    ("git log", 16),
    ("cargo te", 4),
    ("test lib", 5),
    ("cargo bu", 6),
    ("build release", 6),
    ("docker b", 7),
    ("dcu", 8),
    ("docker ps", 26),
    ("logs api", 9),
    ("kubectl", 10),
    ("deploy", 11),
    ("npm dep", 13),
    ("ssh", 15),
    ("TODO", 14),
    ("git diff", 17),
    ("push main", 18),
    ("staging", 15),
    ("git stash list", 1),
    ("deploy staging", 12),
    ("cargo test --lib", 5),
];

fn fused(text: &str, rule: Fusion) -> anyhow::Result<Vec<String>> {
    let m = Matcher::new(Mode::Fuzzy, text);
    let mut matched: Vec<_> = COMMANDS
        .iter()
        .enumerate()
        .rev()
        .filter_map(|(id, (cmd, ..))| Some((id, m.penalty(cmd)?)))
        .collect();
    let mut inputs = Vec::new();
    for (name, weight) in [
        ("text", 4.),
        ("cwd", 2.),
        ("recent", 2.),
        ("frequency", 1.5),
        ("session", 1.),
    ] {
        matched.sort_by_key(|&(i, _)| std::cmp::Reverse(i));
        match name {
            "text" => matched.sort_by_key(|&(_, score)| score),
            "frequency" => matched.sort_by_key(|&(i, _)| std::cmp::Reverse(COMMANDS[i].1)),
            _ => {}
        }
        let ranked = matched
            .iter()
            .filter(|(i, _)| match name {
                "cwd" => COMMANDS[*i].2,
                "session" => COMMANDS[*i].3,
                _ => true,
            })
            .enumerate()
            .map(|(r, (i, _))| composition::Candidate {
                id: COMMANDS[*i].0.into(),
                score: 1. / f64::from(u32::try_from(r + 1).expect("small fixture")),
            })
            .collect();
        inputs.push(composition::Ranking {
            engine: name.into(),
            weight: if matches!(rule, Fusion::Rrf) {
                1.
            } else {
                weight
            },
            ranked,
        });
    }
    let mut hits = composition::compose(
        &[Collection {
            source: "local".into(),
            fusion: rule,
            inputs,
        }],
        0,
    )?;
    hits.sort_by_key(|h| h.id != text);
    Ok(hits.into_iter().map(|h| h.id).collect())
}

#[test]
#[ignore = "synthetic command judgements"]
fn benchmark_search_quality() -> anyhow::Result<()> {
    let mut history = History::default();
    let now = i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1000)?;
    let cwd = std::env::current_dir()?.to_string_lossy().into_owned();
    for (i, &(cmd, n, local, current)) in COMMANDS.iter().enumerate() {
        for _ in 0..n {
            let mut event = row(
                history.len(),
                cmd.into(),
                now - i64::try_from(COMMANDS.len() - i)? * 600_000_000,
            );
            if local {
                event.logical.clone_from(&cwd);
            }
            if current {
                event.session = "active".into();
            }
            history.insert(event)?;
        }
    }
    for rule in [
        None,
        Some(Fusion::Rrf),
        Some(Fusion::WeightedRrf),
        Some(Fusion::Sum),
        Some(Fusion::Max),
    ] {
        let mut metrics = [0_u32; 2];
        let mut rr = 0.;
        let view = View {
            limit: 10,
            ranking: Some(Ranking::Balanced),
            ..View::default()
        };
        let run = |text: &str| -> anyhow::Result<Vec<String>> {
            if let Some(fusion) = rule {
                return fused(text, fusion);
            }
            let q = Query {
                text: text.into(),
                ..Query::default()
            };
            Ok(view
                .results(&history, &q, &Matcher::new(Mode::Fuzzy, text), false)?
                .into_iter()
                .map(|e| e.command.to_owned())
                .collect())
        };
        for &(text, i) in TASKS {
            let hits = run(text)?;
            if let Some(rank) = hits.iter().take(10).position(|s| s == COMMANDS[i].0) {
                metrics[0] += u32::from(rank == 0);
                metrics[1] += u32::from(rank < 5);
                rr += 1. / f64::from(u32::try_from(rank + 1)?);
            }
        }
        println!(
            "{rule:?} top1/top5={metrics:?}/{} MRR10={:.3}",
            TASKS.len(),
            rr / f64::from(u32::try_from(TASKS.len())?)
        );
    }
    Ok(())
}
