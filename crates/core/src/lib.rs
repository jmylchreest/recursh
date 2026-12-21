//! Shell execution records and the local Indicis search view.
pub mod paths;

use indicis::{
    Order, Record, Request, Segment, Segments,
    secrets::{Field, Input, Outcome, Provider},
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::OnceLock};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Event {
    pub writer: String,
    pub id: String,
    pub command: String,
    pub host: String,
    pub session: String,
    pub shell: String,
    pub version: String,
    pub executable: String,
    pub logical: String,
    pub physical: Option<String>,
    pub start_us: i64,
    pub duration_us: u64,
    pub exit: i32,
}

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("invalid history record or query")]
    Invalid,
    #[error("conflicting execution identity")]
    Conflict,
    #[error("capture excluded by privacy policy")]
    Private,
}

struct Rules;
impl Provider for Rules {
    fn scan(&self, input: Input<'_>) -> Outcome {
        static RULES: OnceLock<Regex> = OnceLock::new();
        let rules = RULES.get_or_init(|| Regex::new(
            r"(?i)(?:password|passwd|secret|token|api[_-]?key|access[_-]?key|authorization|--pass|--user|-u)\s*['\x22]?(?:[=:]|\s)\s*\S|://[^/\s]+:[^/\s]+@|-----BEGIN [A-Z ]*PRIVATE KEY-----|(?:gh[pousr]_|github_pat_|sk-|xox[baprs]-|AKIA)[\w-]{12,}"
        ).expect("valid built-in scanner rules"));
        match std::str::from_utf8(input.bytes) {
            Ok(s) if !rules.is_match(s) => Outcome::Clean,
            _ => Outcome::Ambiguous,
        }
    }
}

impl Event {
    /// # Errors
    /// Rejects private commands and any field that does not pass screening.
    pub fn screen(&self) -> Result<(), Error> {
        if self.command.trim().is_empty() || self.command.starts_with(char::is_whitespace) {
            return Err(Error::Private);
        }
        for (field, value) in [
            (Field::Command, self.command.as_str()),
            (Field::Directory, &self.logical),
            (
                Field::Directory,
                self.physical.as_deref().unwrap_or_default(),
            ),
            (Field::Metadata, &self.host),
            (Field::Metadata, &self.session),
            (Field::Metadata, &self.shell),
            (Field::Metadata, &self.version),
            (Field::Metadata, &self.executable),
            (Field::Metadata, &self.id),
            (Field::Metadata, &self.writer),
        ] {
            if value.contains('\0')
                || Rules.scan(Input {
                    field,
                    bytes: value.as_bytes(),
                }) != Outcome::Clean
            {
                return Err(Error::Private);
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct History {
    index: std::cell::RefCell<Timeline>,
    rows: HashMap<(String, String), Event>,
}

#[derive(Default)]
struct Timeline {
    blocks: Vec<(i64, Segments)>,
    pending: Vec<Record>,
    staged: Vec<(i64, Segment)>,
}
impl Timeline {
    fn append(&mut self, segment: Segment, newest: i64) -> Result<(), Error> {
        self.staged.push((newest, segment));
        // Indicis limits each view to 256 layers. Seal full groups independently
        // so neither large journals nor repeated live refreshes hit that limit.
        if self.staged.len() == 256 {
            self.seal()?;
        }
        Ok(())
    }
    fn seal(&mut self) -> Result<(), Error> {
        let Some(newest) = self.staged.iter().map(|(time, _)| *time).max() else {
            return Ok(());
        };
        let mut segments = self.staged.drain(..).map(|(_, segment)| segment);
        let block = if segments.len() == 1 {
            let mut view = Segments::default();
            view.append(segments.next().ok_or(Error::Invalid)?)
                .map_err(|_| Error::Invalid)?;
            view
        } else {
            Segments::from_disjoint(segments).map_err(|_| Error::Invalid)?
        };
        let at = self.blocks.partition_point(|(t, _)| *t > newest);
        self.blocks.insert(at, (newest, block));
        Ok(())
    }
    fn flush(&mut self) -> Result<(), Error> {
        if !self.pending.is_empty() {
            let newest = self
                .pending
                .iter()
                .map(|r| r.time)
                .max()
                .ok_or(Error::Invalid)?;
            let segment = Segment::build(std::mem::take(&mut self.pending), [])
                .map_err(|_| Error::Invalid)?;
            self.append(segment, newest)?;
        }
        self.seal()
    }
}
fn record(event: &Event) -> Record {
    let mut r = Record::new(&event.writer, &event.id, &event.command);
    r.time = event.start_us;
    r
}

impl History {
    pub fn events(&self) -> impl ExactSizeIterator<Item = &Event> {
        self.rows.values()
    }

    /// # Errors
    /// Rejects invalid records or conflicting reuse of an execution ID.
    pub fn insert(&mut self, event: Event) -> Result<(), Error> {
        let key = (event.writer.clone(), event.id.clone());
        if let Some(old) = self.rows.get(&key) {
            return if old == &event {
                Ok(())
            } else {
                Err(Error::Conflict)
            };
        }
        let timeline = self.index.get_mut();
        timeline.pending.push(record(&event));
        if timeline.pending.len() >= 4096 {
            timeline.flush()?;
        }
        self.rows.insert(key, event);
        Ok(())
    }
    /// Add a verified, disjoint local journal block and optionally reuse its sealed index.
    /// # Errors
    /// Rejects duplicate keys or unindexable records.
    pub fn block(
        &mut self,
        events: Vec<Event>,
        cached: Option<&[u8]>,
    ) -> Result<Option<Vec<u8>>, Error> {
        if events.is_empty() {
            return Ok(None);
        }
        let (segment, bytes) = if let Some(s) =
            cached.and_then(|data| Segment::read_from(data).ok())
        {
            (s, None)
        } else {
            let s = Segment::build(events.iter().map(record), []).map_err(|_| Error::Invalid)?;
            let mut bytes = Vec::new();
            let encoded = s.write_to(&mut bytes).ok().map(|()| bytes);
            (s, encoded)
        };
        let newest = events
            .iter()
            .map(|e| e.start_us)
            .max()
            .ok_or(Error::Invalid)?;
        for event in events {
            if self
                .rows
                .insert((event.writer.clone(), event.id.clone()), event)
                .is_some()
            {
                return Err(Error::Conflict);
            }
        }
        self.index.get_mut().append(segment, newest)?;
        Ok(bytes)
    }

    /// # Errors
    /// Returns an error for invalid or over-budget Indicis requests.
    pub fn recent(
        &self,
        text: &str,
        limit: usize,
        distinct: bool,
        eligible: impl Fn(&Event) -> bool,
    ) -> Result<Vec<&Event>, Error> {
        let mut q = Request::literal(text);
        q.order = Order::Recent;
        q.limit = limit;
        q.distinct = distinct;
        let mut index = self.index.borrow_mut();
        index.flush()?;
        let mut rows: Vec<&Event> = Vec::new();
        for (newest, block) in &index.blocks {
            if rows.len() == limit && rows.last().is_some_and(|e| e.start_us > *newest) {
                break;
            }
            let keys = block
                .recent(
                    &q,
                    |writer, id| {
                        self.rows
                            .get(&(writer.to_owned(), id.to_owned()))
                            .is_some_and(&eligible)
                    },
                    || false,
                )
                .map_err(|_| Error::Invalid)?;
            if keys.is_empty() {
                continue;
            }
            let first = rows.is_empty();
            for key in keys {
                rows.push(
                    self.rows
                        .get(&(key.namespace, key.id))
                        .ok_or(Error::Invalid)?,
                );
            }
            if first {
                continue;
            }
            // A block's first N distinct matches suffice for the global top N.
            rows.sort_unstable_by_key(|e| (std::cmp::Reverse(e.start_us), &e.writer, &e.id));
            if distinct {
                let mut seen = std::collections::HashSet::new();
                rows.retain(|e| seen.insert(e.command.as_str()));
            }
            rows.truncate(limit);
        }
        Ok(rows)
    }
    pub fn top(&self, limit: usize, eligible: impl Fn(&Event) -> bool) -> Vec<(&str, usize)> {
        let mut counts = HashMap::new();
        for e in self.rows.values().filter(|e| eligible(e)) {
            *counts.entry(e.command.as_str()).or_default() += 1usize;
        }
        let mut result: Vec<_> = counts.into_iter().collect();
        result.sort_unstable_by_key(|&(text, n)| (std::cmp::Reverse(n), text));
        result.truncate(limit);
        result
    }
}

#[must_use]
pub fn display(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\n' => '↵',
            '\t' => '⇥',
            c if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') => {
                '�'
            }
            c => c,
        })
        .collect()
}
