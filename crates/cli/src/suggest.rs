use super::{Action, Identity, Key, Store, View, config::Config, history_scope};
use anyhow::Result;
use recursh_core::paths::Root;
use std::{
    collections::HashMap,
    io::{self, Read, Write},
};

pub fn run(action: &Action, store: &Store, id: &Identity, key: &Key) -> Result<()> {
    let mut prefix = String::new();
    io::stdin().take(4097).read_to_string(&mut prefix)?;
    if prefix.is_empty()
        || prefix.len() > 4096
        || prefix.starts_with(char::is_whitespace)
        || std::env::var_os("RECURSH_PRIVATE").is_some()
    {
        return Ok(());
    }
    let config = Config::load()?;
    let global = config.global();
    let now = i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1000)?;
    let mut scores = HashMap::new();
    if global
        && config.search.hosts.is_empty()
        && !store.enrolled(id, key)?
        && let Ok(root) = Root::Cache.resolve()
        && store.visit_prefix(id, key, &root, &prefix, |cmd, stamp| {
            score(&mut scores, cmd, stamp, now);
        })?
    {
        return output(scores);
    }
    scores.clear();
    let (global, dir) = history_scope(action, store, id, key)?;
    let live = recursh_store::LiveHistory::cached(store, id, key, dir, Root::Cache.resolve().ok())?;
    let mut view = View {
        host: config.search.hosts,
        picker_host: Some(gethostname::gethostname().to_string_lossy().into_owned()),
        ..View::default()
    };
    view.scope.shared = global;
    live.history().visit_prefix(&prefix, |e| {
        if e.command.len() <= prefix.len() || e.command.len() > 4096 {
            return;
        }
        let e = e.event();
        if view.eligible(&e) && e.exit <= 0 && recursh_core::display(e.command) == e.command {
            score(&mut scores, e.command, e.start_us, now);
        }
    })?;
    if !live.changed()? {
        output(scores)?;
    }
    Ok(())
}
type Scores = HashMap<String, (u64, i64)>;
const DAY: i64 = 86_400_000_000;
fn score(scores: &mut Scores, cmd: &str, stamp: i64, now: i64) {
    let days = now.saturating_sub(stamp).max(0) / DAY;
    let weight = if stamp == 0 {
        1
    } else {
        match days {
            0 => 16,
            1..=6 => 8,
            7..=29 => 4,
            30..=89 => 2,
            _ => 1,
        }
    };
    let Some(entry) = scores.get_mut(cmd) else {
        scores.insert(cmd.to_owned(), (weight, stamp.max(0)));
        return;
    };
    entry.0 += weight;
    entry.1 = entry.1.max(stamp);
}

fn output(scores: Scores) -> Result<()> {
    if let Some((cmd, _)) = scores
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)))
    {
        io::stdout().write_all(cmd.as_bytes())?;
    }
    Ok(())
}
