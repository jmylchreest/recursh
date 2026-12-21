//! Shell execution records and the local Indicis search view.
mod packed;
pub mod paths;
mod rows;
use packed::Packed;
use zeroize::Zeroizing;

use indicis::{
    Order, Record, Request, Segment, Segments,
    secrets::{Field, Input, Outcome, Provider},
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::OnceLock};

pub type Event = Execution<String>;
pub type EventRef<'a> = Execution<&'a str>;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Execution<S> {
    pub writer: S,
    pub id: S,
    pub command: S,
    pub host: S,
    pub session: S,
    pub shell: S,
    pub version: S,
    pub executable: S,
    pub logical: S,
    pub physical: Option<S>,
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
    #[must_use]
    pub fn view(&self) -> EventRef<'_> {
        EventRef {
            writer: &self.writer,
            id: &self.id,
            command: &self.command,
            host: &self.host,
            session: &self.session,
            shell: &self.shell,
            version: &self.version,
            executable: &self.executable,
            logical: &self.logical,
            physical: self.physical.as_deref(),
            start_us: self.start_us,
            duration_us: self.duration_us,
            exit: self.exit,
        }
    }
    /// # Errors
    /// Rejects private commands and any field that does not pass screening.
    pub fn screen(&self) -> Result<(), Error> {
        self.view().screen()
    }
}
impl EventRef<'_> {
    /// # Errors
    /// Rejects private commands and any field that does not pass screening.
    pub fn screen(&self) -> Result<(), Error> {
        if self.command.trim().is_empty() || self.command.starts_with(char::is_whitespace) {
            return Err(Error::Private);
        }
        for (field, value) in [
            (Field::Command, self.command),
            (Field::Directory, self.logical),
            (Field::Directory, self.physical.unwrap_or_default()),
            (Field::Metadata, self.host),
            (Field::Metadata, self.session),
            (Field::Metadata, self.shell),
            (Field::Metadata, self.version),
            (Field::Metadata, self.executable),
            (Field::Metadata, self.id),
            (Field::Metadata, self.writer),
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
    rows: rows::Rows,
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
    pub fn events(&self) -> impl Iterator<Item = EventRef<'_>> {
        self.rows.iter()
    }
    #[must_use]
    pub const fn len(&self) -> usize {
        self.rows.len()
    }
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// # Errors
    /// Rejects invalid records or conflicting reuse of an execution ID.
    pub fn insert(&mut self, event: Event) -> Result<(), Error> {
        if let Some(old) = self.rows.get(&event.writer, &event.id) {
            return if old == event.view() {
                Ok(())
            } else {
                Err(Error::Conflict)
            };
        }
        let timeline = self.index.get_mut();
        timeline.pending.push(record(&event));
        if timeline.pending.len() >= packed::MAX_ROWS {
            timeline.flush()?;
        }
        self.rows.insert(event)
    }

    /// Index a verified journal block and return its disposable cache payload.
    /// # Errors
    /// Rejects duplicate keys or unindexable records.
    pub fn block(&mut self, events: &[Event]) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
        if events.is_empty() {
            return Ok(None);
        }
        let packed = Packed::build(events)?;
        let segment = Segment::build(events.iter().map(record), []).map_err(|_| Error::Invalid)?;
        let mut data = Zeroizing::new(vec![0; 4]);
        let encoded = segment.write_to(&mut *data).is_ok();
        let n = u32::try_from(data.len() - 4).map_err(|_| Error::Invalid)?;
        data[..4].copy_from_slice(&n.to_le_bytes());
        if encoded {
            packed.write(&mut data)?;
        }
        let newest = self.rows.add(packed)?;
        self.index.get_mut().append(segment, newest)?;
        Ok(encoded.then_some(data))
    }

    /// Reuse an authenticated block. A cache miss leaves history untouched.
    /// # Errors
    /// Rejects overlapping execution identities or invalid search layers.
    pub fn reopen(&mut self, writer: &str, data: &[u8]) -> Result<bool, Error> {
        let Some((size, body)) = data.split_first_chunk::<4>() else {
            return Ok(false);
        };
        let Some((index, metadata)) = body.split_at_checked(u32::from_le_bytes(*size) as usize)
        else {
            return Ok(false);
        };
        let Some(packed) = Packed::read(metadata) else {
            return Ok(false);
        };
        if packed.keys().any(|(w, _, _)| w != writer) {
            return Ok(false);
        }
        let Ok(segment) = Segment::read_from(index) else {
            return Ok(false);
        };
        let newest = self.rows.add(packed)?;
        self.index.get_mut().append(segment, newest)?;
        Ok(true)
    }

    /// # Errors
    /// Returns an error for invalid or over-budget Indicis requests.
    pub fn recent(
        &self,
        text: &str,
        limit: usize,
        distinct: bool,
        eligible: impl Fn(&EventRef<'_>) -> bool,
    ) -> Result<Vec<EventRef<'_>>, Error> {
        self.select(text, limit, distinct, |writer, id| {
            self.rows.get(writer, id).as_ref().is_some_and(&eligible)
        })
    }

    /// Text-only search can let Indicis rank and collapse candidates before
    /// resolving any metadata. Only the returned keys need a row lookup.
    /// # Errors
    /// Returns an error for invalid or over-budget requests.
    pub fn search(
        &self,
        text: &str,
        limit: usize,
        distinct: bool,
    ) -> Result<Vec<EventRef<'_>>, Error> {
        self.select(text, limit, distinct, |_, _| true)
    }

    fn select(
        &self,
        text: &str,
        limit: usize,
        distinct: bool,
        allow: impl Fn(&str, &str) -> bool,
    ) -> Result<Vec<EventRef<'_>>, Error> {
        let mut q = Request::literal(text);
        q.order = Order::Recent;
        q.limit = limit;
        q.distinct = distinct;
        let mut index = self.index.borrow_mut();
        index.flush()?;
        let mut rows: Vec<EventRef<'_>> = Vec::new();
        for (newest, block) in &index.blocks {
            if rows.len() == limit && rows.last().is_some_and(|e| e.start_us > *newest) {
                break;
            }
            let keys = block
                .recent(&q, &allow, || false)
                .map_err(|_| Error::Invalid)?;
            if keys.is_empty() {
                continue;
            }
            let first = rows.is_empty();
            for key in keys {
                rows.push(
                    self.rows
                        .get(&key.namespace, &key.id)
                        .ok_or(Error::Invalid)?,
                );
            }
            if first {
                continue;
            }
            // A block's first N distinct matches suffice for the global top N.
            rows.sort_unstable_by_key(|e| (std::cmp::Reverse(e.start_us), e.writer, e.id));
            if distinct {
                let mut seen = std::collections::HashSet::new();
                rows.retain(|e| seen.insert(e.command));
            }
            rows.truncate(limit);
        }
        Ok(rows)
    }
    pub fn top(
        &self,
        limit: usize,
        eligible: impl Fn(&EventRef<'_>) -> bool,
    ) -> Vec<(&str, usize)> {
        let mut counts = HashMap::new();
        for e in self.events().filter(eligible) {
            *counts.entry(e.command).or_default() += 1usize;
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
