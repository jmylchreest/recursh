//! Disposable v4 metadata. Eleven dictionary offsets per row, followed by
//! timestamp, duration, exit code and duration presence. Zero denotes an absent physical path or user.
use super::{Error, Event, EventRef};
use std::collections::HashMap;
use zeroize::Zeroizing;

pub const MAX_ROWS: usize = 4096;
const FIELDS: usize = 11;
const START: usize = FIELDS * 2;
const ROW_BYTES: usize = FIELDS * 2 + 8 + 8 + 4 + 1;

pub struct Packed {
    text: Zeroizing<String>,
    ends: Vec<u32>,
    rows: Zeroizing<Vec<u8>>,
}

fn word(n: usize) -> Result<u32, Error> {
    u32::try_from(n).map_err(|_| Error::Invalid)
}

fn take_word(bytes: &mut &[u8]) -> Option<usize> {
    let (head, rest) = bytes.split_first_chunk::<4>()?;
    *bytes = rest;
    Some(u32::from_le_bytes(*head) as usize)
}

impl Packed {
    pub fn build(events: &[Event]) -> Result<Self, Error> {
        if events.is_empty() || events.len() > MAX_ROWS {
            return Err(Error::Invalid);
        }
        let mut text = Zeroizing::new(String::new());
        let mut ends = vec![0];
        let mut rows = Zeroizing::new(Vec::with_capacity(events.len() * ROW_BYTES));
        let mut ids = HashMap::new();
        for e in events {
            for value in [
                Some(&e.writer),
                Some(&e.id),
                Some(&e.command),
                Some(&e.host),
                Some(&e.session),
                Some(&e.shell),
                Some(&e.version),
                Some(&e.executable),
                Some(&e.logical),
                e.physical.as_ref(),
                e.user.as_ref(),
            ] {
                let n = if let Some(s) = value {
                    let next = u16::try_from(ends.len()).map_err(|_| Error::Invalid)?;
                    *ids.entry(s).or_insert_with(|| {
                        text.push_str(s);
                        ends.push(text.len());
                        next
                    })
                } else {
                    0
                };
                rows.extend_from_slice(&n.to_le_bytes());
            }
            rows.extend_from_slice(&e.start_us.to_le_bytes());
            rows.extend_from_slice(&e.duration_us.unwrap_or_default().to_le_bytes());
            rows.extend_from_slice(&e.exit.to_le_bytes());
            rows.push(u8::from(e.duration_us.is_some()));
        }
        Ok(Self {
            text,
            ends: ends.into_iter().map(word).collect::<Result<_, _>>()?,
            rows,
        })
    }

    pub fn write(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        out.extend_from_slice(&word(self.len())?.to_le_bytes());
        out.extend_from_slice(&word(self.ends.len() - 1)?.to_le_bytes());
        for end in &self.ends[1..] {
            out.extend_from_slice(&end.to_le_bytes());
        }
        out.extend_from_slice(self.text.as_bytes());
        out.extend_from_slice(&self.rows);
        Ok(())
    }

    // Validate all ranges once, before exposing any borrowed views. Bounds on
    // row count also bound the dictionary, regardless of serialized lengths.
    pub fn read(mut bytes: &[u8]) -> Option<Self> {
        let count = take_word(&mut bytes)?;
        let strings = take_word(&mut bytes)?;
        if !(1..=MAX_ROWS).contains(&count) || !(1..=count * FIELDS).contains(&strings) {
            return None;
        }
        let mut ends = Vec::with_capacity(strings + 1);
        ends.push(0);
        for _ in 0..strings {
            let end = take_word(&mut bytes)?;
            ends.push(word(end).ok()?);
        }
        let (text, rows) = bytes.split_at_checked(*ends.last()? as usize)?;
        if rows.len() != count * ROW_BYTES {
            return None;
        }
        let text = std::str::from_utf8(text).ok()?;
        if ends
            .windows(2)
            .any(|pair| pair[0] > pair[1] || !text.is_char_boundary(pair[0] as usize))
        {
            return None;
        }
        for row in rows.as_chunks::<ROW_BYTES>().0 {
            for (i, pair) in row[..FIELDS * 2].as_chunks::<2>().0.iter().enumerate() {
                let id = usize::from(u16::from_le_bytes(*pair));
                if id > strings || (id == 0 && i < 9) {
                    return None;
                }
            }
        }
        Some(Self {
            text: Zeroizing::new(text.to_owned()),
            ends,
            rows: Zeroizing::new(rows.to_vec()),
        })
    }

    pub fn len(&self) -> usize {
        self.rows.len() / ROW_BYTES
    }

    fn field(&self, row: &[u8], i: usize) -> &str {
        let n = usize::from(u16::from_le_bytes([row[i * 2], row[i * 2 + 1]]));
        &self.text[self.ends[n - 1] as usize..self.ends[n] as usize]
    }

    pub fn keys(&self) -> impl Iterator<Item = (&str, &str, i64)> {
        self.rows
            .as_chunks::<ROW_BYTES>()
            .0
            .iter()
            .map(|r| (self.field(r, 0), self.field(r, 1), start(r)))
    }

    pub fn candidate(&self, i: usize) -> (&str, &str, &str, i64) {
        let r = &self.rows[i * ROW_BYTES..][..ROW_BYTES];
        (
            self.field(r, 0),
            self.field(r, 1),
            self.field(r, 2),
            start(r),
        )
    }
    pub fn get(&self, i: usize) -> EventRef<'_> {
        let r = &self.rows[i * ROW_BYTES..][..ROW_BYTES];
        let field = |n| self.field(r, n);
        EventRef {
            writer: field(0),
            id: field(1),
            command: field(2),
            host: field(3),
            user: (r[20] != 0 || r[21] != 0).then(|| field(10)),
            session: field(4),
            shell: field(5),
            version: field(6),
            executable: field(7),
            logical: field(8),
            physical: (r[18] != 0 || r[19] != 0).then(|| field(9)),
            start_us: start(r),
            duration_us: (r[ROW_BYTES - 1] == 1)
                .then(|| u64::from_le_bytes(std::array::from_fn(|j| r[START + 8 + j]))),
            exit: i32::from_le_bytes(std::array::from_fn(|j| r[START + 16 + j])),
        }
    }
}
fn start(row: &[u8]) -> i64 {
    i64::from_le_bytes(std::array::from_fn(|i| row[START + i]))
}
