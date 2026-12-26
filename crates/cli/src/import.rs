use super::{Event, Identity, Key, Store};
use anyhow::{Context, Result, ensure};
use clap::{Args, ValueEnum};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read, Write},
    path::PathBuf,
};

#[derive(Clone, Copy, ValueEnum)]
enum Source {
    Atuin,
    Zsh,
    Bash,
    Fish,
}
#[derive(Args)]
pub struct Options {
    #[arg(value_enum)]
    source: Source,
    /// UTF-8 history file or Atuin NDJSON export. Omit to read a pipe.
    file: Option<PathBuf>,
    #[arg(long)]
    dry_run: bool,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Row {
    id: String,
    command: String,
    cwd: String,
    hostname: String,
    session: String,
    shell: Option<String>,
    timestamp: String,
    duration_ns: Option<i64>,
    exit: Option<i32>,
    deleted_at: Option<String>,
    #[serde(skip)]
    start: i64,
}
fn seconds(s: &str) -> Result<i64> {
    s.parse::<i64>()?
        .checked_mul(1_000_000)
        .context("timestamp out of range")
}
fn rows(source: Source, text: &str) -> Result<Vec<Row>> {
    let mut result = Vec::new();
    let mut lines = text.lines().peekable();
    let mut stamp = 0;
    while let Some(line) = lines.next() {
        if line.is_empty() {
            continue;
        }
        let mut row = Row {
            command: line.into(),

            ..Row::default()
        };
        match source {
            Source::Atuin => {
                row = serde_json::from_str(line)
                    .map_err(|_| anyhow::anyhow!("expected atuin history list --style ndjson"))?;
                if row.deleted_at.is_some()
                    || row.exit.is_some_and(|exit| exit < 0)
                    || row.duration_ns.is_some_and(|d| d < 0)
                {
                    continue;
                }
                row.start = i64::try_from(
                    time::OffsetDateTime::parse(
                        &row.timestamp,
                        &time::format_description::well_known::Rfc3339,
                    )?
                    .unix_timestamp_nanos()
                        / 1000,
                )?;
            }
            Source::Fish => {
                let Some(cmd) = line.strip_prefix("- cmd: ") else {
                    continue;
                };
                let mut chars = cmd.chars();
                row.command.clear();
                while let Some(ch) = chars.next() {
                    if ch == '\\' {
                        match chars.next() {
                            Some('n') => row.command.push('\n'),
                            Some('\\') => row.command.push('\\'),
                            other => {
                                row.command.push('\\');
                                row.command.extend(other);
                            }
                        }
                    } else {
                        row.command.push(ch);
                    }
                }
                if let Some(t) = lines.peek().and_then(|l| l.trim().strip_prefix("when: ")) {
                    row.start = seconds(t)?;
                }
            }
            Source::Bash => {
                if let Some(t) = line
                    .strip_prefix('#')
                    .filter(|t| t.len() >= 9 && t.bytes().all(|b| b.is_ascii_digit()))
                {
                    stamp = seconds(t)?;
                    continue;
                }
                row.start = stamp;
                if stamp > 0 {
                    while let Some(next) = lines.next_if(|l| {
                        !l.strip_prefix('#')
                            .is_some_and(|t| t.len() >= 9 && t.bytes().all(|b| b.is_ascii_digit()))
                    }) {
                        row.command.push('\n');
                        row.command.push_str(next);
                    }
                }
            }
            Source::Zsh => {
                if let Some((meta, cmd)) = line.strip_prefix(": ").and_then(|v| v.split_once(';'))
                    && let Some((t, d)) = meta.split_once(':')
                    && t.bytes().all(|b| b.is_ascii_digit())
                {
                    row.start = seconds(t)?;
                    row.duration_ns = Some(d.parse::<i64>()?.saturating_mul(1_000_000_000));
                    row.command = cmd.into();
                }
                while row.command.ends_with('\\') {
                    let Some(next) = lines.next() else { break };
                    row.command.pop();
                    row.command.push('\n');
                    row.command.push_str(next);
                }
            }
        }
        result.push(row);
    }
    Ok(result)
}
impl Options {
    pub fn run(self, store: &Store, id: &Identity, key: &Key) -> Result<()> {
        let mut text = String::new();
        let input: Box<dyn Read> = if let Some(path) = self.file {
            Box::new(File::open(path)?)
        } else {
            ensure!(
                !std::io::IsTerminal::is_terminal(&io::stdin()),
                "supply a file or pipe a history export"
            );
            Box::new(io::stdin())
        };
        input.take(64 * 1024 * 1024 + 1).read_to_string(&mut text)?;
        ensure!(text.len() <= 64 * 1024 * 1024, "source exceeds 64 MiB");
        let name = match self.source {
            Source::Atuin => "atuin",
            Source::Bash => "bash",
            Source::Fish => "fish",
            Source::Zsh => "zsh",
        };
        let mut seen = HashMap::new();
        let mut events = Vec::new();
        let mut excluded = 0;
        let mut screened = 0;
        for row in rows(self.source, &text)? {
            let mut h = Sha256::new();
            h.update(name);
            h.update([0]);
            if row.id.is_empty() {
                h.update(row.start.to_le_bytes());
                h.update(&row.command);
                let n = seen.entry(h.clone().finalize()).or_insert(0u64);
                h.update(n.to_le_bytes());
                *n += 1;
            } else {
                h.update(row.id);
            }
            let event = Event {
                writer: id.writer().into(),
                id: hex::encode(&h.finalize()[..16]),
                command: row.command,
                logical: row.cwd,
                physical: None,
                user: None,
                host: row.hostname,
                session: row.session,
                shell: row.shell.unwrap_or_else(|| name.into()),
                version: String::new(),
                executable: String::new(),
                start_us: row.start,
                duration_us: row
                    .duration_ns
                    .and_then(|ns| u64::try_from(ns).ok())
                    .map(|ns| ns / 1000),
                exit: row.exit.unwrap_or(-1),
            };
            if event.command.trim().is_empty() {
                excluded += 1;
            } else if event.screen().is_err() {
                screened += 1;
            } else {
                events.push(event);
            }
        }
        let total = events.len();
        let n = store.import(id, key, events, self.dry_run)?;
        writeln!(
            io::stdout(),
            "{} {n} local executions   {} duplicates   {excluded} excluded   {screened} screened",
            if self.dry_run {
                "Would import"
            } else {
                "Imported"
            },
            total - n
        )?;
        Ok(())
    }
}
