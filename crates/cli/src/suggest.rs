use super::{Action, Identity, Key, Store, View, config::Config, open_history};
use anyhow::Result;
use recursh_core::EventRef;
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
    let (live, global) = open_history(action, store, id, key)?;
    let mut view = View {
        host: Config::load()?.search.hosts,
        picker_host: Some(gethostname::gethostname().to_string_lossy().into_owned()),
        ..View::default()
    };
    view.scope.shared = global;
    let now = i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1000)?;
    if let Some(hit) = best(
        live.history().events().filter(|e| view.eligible(e)),
        &prefix,
        now,
    ) && !live.changed()?
    {
        io::stdout().write_all(hit.as_bytes())?;
    }
    Ok(())
}

const DAY: i64 = 86_400_000_000;
fn best<'a>(events: impl Iterator<Item = EventRef<'a>>, prefix: &str, now: i64) -> Option<&'a str> {
    let mut scores = HashMap::new();
    for e in events {
        if e.command.len() <= prefix.len()
            || !e.command.starts_with(prefix)
            || e.command.len() > 4096
            || e.exit > 0
            || e.command.chars().any(char::is_control)
            || recursh_core::display(e.command) != e.command
        {
            continue;
        }
        let days = now.saturating_sub(e.start_us).max(0) / DAY;
        let weight = if e.start_us == 0 {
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
        let entry = scores.entry(e.command).or_insert((0u64, 0i64));
        entry.0 += weight;
        entry.1 = entry.1.max(e.start_us);
    }
    scores
        .into_iter()
        .map(|(cmd, rank)| (rank, cmd))
        .max()
        .map(|(_, cmd)| cmd)
}
