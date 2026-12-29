//! Shell execution records and the local Indicis search view.
mod packed;
pub mod paths;
mod rows;
use packed::Packed;
pub use rows::{Candidate, CandidateSet};
use zeroize::Zeroizing;

use indicis::{
    CandidateQuery, Order, Record, Request, Segment, Segments,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<S>,
    pub session: S,
    pub shell: S,
    pub version: S,
    pub executable: S,
    pub logical: S,
    pub physical: Option<S>,
    pub start_us: i64,
    pub duration_us: Option<u64>,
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
        let rules = RULES.get_or_init(|| {
            Regex::new(
                r#"(?i)(?:password|passwd|secret|token|api[_-]?key|access[_-]?key|authorization|--pass)\s*['"]?(?:[=:]|\s)\s*\S|(?:^|[\s;&|(])(?:--user(?:\s*=|\s+)|-u(?:\s*=|\s+)?)(?:'[^'\n:]+:[^'\n]*'|"[^"\n:]+:[^"\n]*"|[^'"\s:;&|]+:[^'"\s;&|]*)|://[^/\s]+:[^/\s]+@|-----BEGIN [A-Z ]*PRIVATE KEY-----|(?:gh[pousr]_|github_pat_|sk-|xox[baprs]-|AKIA)[\w-]{12,}"#,
            )
            .expect("valid built-in scanner rules")
        });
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
            user: self.user.as_deref(),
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
impl<'a> EventRef<'a> {
    // Preserve the original Atuin field for existing journal identities and exact host filters.
    fn origin(&self) -> (&'a str, Option<&'a str>) {
        if self.user.is_none()
            && self.executable.is_empty()
            && self.version.is_empty()
            && let Some((host, user)) = self.host.split_once(':')
            && !host.is_empty()
            && !user.is_empty()
            && !user.contains(':')
        {
            return (host, Some(user));
        }
        (self.host, self.user)
    }
    #[must_use]
    pub fn hostname(&self) -> &'a str {
        self.origin().0
    }
    #[must_use]
    pub fn username(&self) -> Option<&'a str> {
        self.origin().1
    }
    #[must_use]
    pub fn matches_host(&self, name: &str) -> bool {
        self.host == name || self.hostname() == name
    }

    /// # Errors
    /// Rejects private commands and any field that does not pass screening.
    pub fn screen(&self) -> Result<(), Error> {
        if self.command.trim().is_empty() {
            return Err(Error::Private);
        }
        for (field, value) in [
            (Field::Command, self.command),
            (Field::Directory, self.logical),
            (Field::Directory, self.physical.unwrap_or_default()),
            (Field::Metadata, self.host),
            (Field::Metadata, self.user.unwrap_or_default()),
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
    unindexed_imports: usize,
    staged: Vec<(i64, Segment)>,
}
impl Timeline {
    fn append(&mut self, segment: Segment, newest: i64) -> Result<(), Error> {
        self.staged.push((newest, segment));
        // Indicis 0.3 repacks larger groups. Keep the cached indexes intact
        // and let recent searches skip whole groups by timestamp.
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
    borrowed_record(event.view())
}
fn borrowed_record(event: EventRef<'_>) -> Record {
    let mut r = Record::new(event.writer, event.id, event.command);
    r.time = event.start_us;
    r
}

impl History {
    // The history contains authorised rows. Apply view filters and ranking
    // to each execution, including duplicates, in the caller.
    fn stream<'a>(
        &'a self,
        query: CandidateQuery<'_>,
        mut visit: impl FnMut(Candidate<'a>),
    ) -> Result<bool, Error> {
        let mut index = self.index.borrow_mut();
        if index.unindexed_imports != 0 || (index.blocks.is_empty() && index.staged.is_empty()) {
            return Ok(false);
        }
        index.seal()?;
        for (_, block) in &index.blocks {
            for key in block.candidates(query, |_, _| true, || false) {
                let (writer, id) = key.map_err(|_| Error::Invalid)?;
                visit(self.rows.candidate(writer, id).ok_or(Error::Invalid)?);
            }
        }
        // A live tail should not force a scan of every sealed execution.
        // The fuzzy caller verifies all words, including on unindexed rows.
        for record in &index.pending {
            if let CandidateQuery::Prefix(prefix) = query
                && !record.text.starts_with(prefix)
            {
                continue;
            }
            visit(
                self.rows
                    .candidate(&record.namespace, &record.id)
                    .ok_or(Error::Invalid)?,
            );
        }
        Ok(true)
    }

    /// Visit all executions with a literal command prefix.
    /// # Errors
    /// Returns an error for inconsistent index keys.
    pub fn visit_prefix<'a>(
        &'a self,
        prefix: &str,
        mut visit: impl FnMut(Candidate<'a>),
    ) -> Result<(), Error> {
        if !self.stream(CandidateQuery::Prefix(prefix), &mut visit)? {
            self.candidates()
                .filter(|row| row.command.starts_with(prefix))
                .for_each(visit);
        }
        Ok(())
    }

    /// Narrow by one required fuzzy word. The caller verifies all words and case.
    /// # Errors
    /// Returns an error for inconsistent index keys.
    pub fn refine<'a>(
        &'a self,
        set: &mut CandidateSet,
        word: &str,
        mut keep: impl FnMut(Candidate<'a>) -> bool,
    ) -> Result<(), Error> {
        // Prefer the existing rejection bitmap on incremental edits.
        if set.fresh()
            && word.len() >= 3
            && word.is_ascii()
            && self.stream(CandidateQuery::Subsequence(word), |row| {
                keep(row);
            })?
        {
            return Ok(());
        }
        self.rows.refine(set, keep);
        Ok(())
    }
    pub fn candidates(&self) -> impl DoubleEndedIterator<Item = Candidate<'_>> {
        self.rows.candidates()
    }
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

    /// Prepare imported rows for prefix and fuzzy scans. Build the text index
    /// only if an indexed search actually needs it.
    /// # Errors
    /// Rejects oversized fields or duplicate identities.
    pub fn pack_imports(events: &[Event]) -> Result<(Self, Zeroizing<Vec<u8>>), Error> {
        let mut history = Self::default();
        let mut data = Zeroizing::new(Vec::new());
        for chunk in events.chunks(packed::MAX_ROWS) {
            let batch = Packed::build(chunk)?;
            let start = data.len();
            data.extend_from_slice(&[0; 4]);
            batch.write(&mut data)?;
            let size = u32::try_from(data.len() - start - 4).map_err(|_| Error::Invalid)?;
            data[start..start + 4].copy_from_slice(&size.to_le_bytes());
            history.rows.add(batch)?;
        }
        history.index.get_mut().unindexed_imports = events.len();
        Ok((history, data))
    }
    #[must_use]
    pub fn reopen_imports(writer: &str, mut bytes: &[u8]) -> Option<Self> {
        let mut history = Self::default();
        while !bytes.is_empty() {
            let (length, body) = bytes.split_first_chunk::<4>()?;
            let (block, rest) = body.split_at_checked(u32::from_le_bytes(*length) as usize)?;
            let batch = Packed::read(block)?;
            if batch.keys().any(|(w, _, _)| w != writer) {
                return None;
            }
            history.rows.add(batch).ok()?;
            bytes = rest;
        }
        history.index.get_mut().unindexed_imports = history.len();
        Some(history)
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

    /// Check the same request limits when block summaries excluded every segment.
    /// # Errors
    /// Rejects invalid or over-budget literal requests.
    pub fn validate_literal(text: &str, limit: usize) -> Result<(), Error> {
        let mut query = Request::literal(text);
        query.order = Order::Recent;
        query.limit = limit;
        Segments::default()
            .recent(&query, |_, _| true, || false)
            .map(drop)
            .map_err(|_| Error::Invalid)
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
        if index.unindexed_imports > 0 {
            let mut imports = self.events().take(index.unindexed_imports);
            while index.unindexed_imports > 0 {
                let n = index.unindexed_imports.min(packed::MAX_ROWS);
                let mut newest = i64::MIN;
                let records = imports
                    .by_ref()
                    .take(n)
                    .inspect(|e| newest = newest.max(e.start_us))
                    .map(borrowed_record);
                let segment = Segment::build(records, []).map_err(|_| Error::Invalid)?;
                index.append(segment, newest)?;
                index.unindexed_imports -= n;
            }
        }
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
