use super::{
    Error, Event, EventRef,
    packed::{MAX_ROWS, Packed},
};
use std::collections::HashMap;

enum Batch {
    Live(Vec<Event>),
    Packed(Packed),
}
impl Batch {
    fn candidate(&self, index: usize) -> Candidate<'_> {
        let (writer, id, command, start_us) = match self {
            Self::Packed(p) => p.candidate(index),
            Self::Live(rows) => {
                let e = rows[index].view();
                (e.writer, e.id, e.command, e.start_us)
            }
        };
        Candidate {
            writer,
            id,
            command,
            start_us,
            batch: self,
            index,
        }
    }

    fn get(&self, i: usize) -> EventRef<'_> {
        match self {
            Self::Live(rows) => rows[i].view(),
            Self::Packed(p) => p.get(i),
        }
    }
    fn len(&self) -> usize {
        match self {
            Self::Live(rows) => rows.len(),
            Self::Packed(p) => p.len(),
        }
    }
}

/// A borrowed ranking key. Resolve the remaining columns only for displayed
/// rows or when a filter needs them.
#[derive(Clone, Copy)]
pub struct Candidate<'a> {
    pub writer: &'a str,
    pub id: &'a str,
    pub command: &'a str,
    pub start_us: i64,
    batch: &'a Batch,
    index: usize,
}
impl<'a> Candidate<'a> {
    #[must_use]
    pub fn event(self) -> EventRef<'a> {
        self.batch.get(self.index)
    }
}

type Locations = HashMap<Box<str>, (usize, usize)>;

#[derive(Default)]
pub struct Rows {
    batches: Vec<Batch>,
    writers: HashMap<Box<str>, Locations>,
    count: usize,
}

/// One bit per execution. Reuse only for refinements of the same history.
/// Appending rows is safe because unused bits start set.
#[derive(Default)]
pub struct CandidateSet(Vec<Vec<u64>>);

impl CandidateSet {
    pub(crate) const fn fresh(&self) -> bool {
        self.0.is_empty()
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

impl Rows {
    pub fn refine<'a>(
        &'a self,
        set: &mut CandidateSet,
        mut keep: impl FnMut(Candidate<'a>) -> bool,
    ) {
        set.0.resize_with(self.batches.len(), Vec::new);
        for (batch, words) in self.batches.iter().zip(&mut set.0) {
            let len = batch.len();
            words.resize(len.div_ceil(64), u64::MAX);
            for (n, word) in words.iter_mut().enumerate() {
                let mut bits = *word;
                while bits != 0 {
                    let bit = bits.trailing_zeros();
                    let index = n * 64 + bit as usize;
                    if index >= len {
                        break;
                    }
                    if !keep(batch.candidate(index)) {
                        *word &= !(1u64 << bit);
                    }
                    bits &= bits - 1;
                }
            }
        }
    }

    pub fn candidates(&self) -> impl DoubleEndedIterator<Item = Candidate<'_>> {
        self.batches
            .iter()
            .flat_map(|batch| (0..batch.len()).map(move |index| batch.candidate(index)))
    }
    pub fn iter(&self) -> impl Iterator<Item = EventRef<'_>> {
        self.batches
            .iter()
            .flat_map(|b| (0..b.len()).map(move |i| b.get(i)))
    }
    pub const fn len(&self) -> usize {
        self.count
    }
    pub fn candidate(&self, writer: &str, id: &str) -> Option<Candidate<'_>> {
        let &(batch, i) = self.writers.get(writer)?.get(id)?;
        Some(self.batches[batch].candidate(i))
    }
    pub fn get(&self, writer: &str, id: &str) -> Option<EventRef<'_>> {
        let &(batch, i) = self.writers.get(writer)?.get(id)?;
        Some(self.batches[batch].get(i))
    }
    fn register(&mut self, writer: &str, id: &str, at: (usize, usize)) -> Result<(), Error> {
        if !self.writers.contains_key(writer) {
            self.writers.insert(writer.into(), HashMap::new());
        }
        let keys = self.writers.get_mut(writer).ok_or(Error::Invalid)?;
        match keys.entry(id.into()) {
            std::collections::hash_map::Entry::Occupied(_) => Err(Error::Conflict),
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(at);
                self.count += 1;
                Ok(())
            }
        }
    }
    pub fn insert(&mut self, event: Event) -> Result<(), Error> {
        if !matches!(self.batches.last(), Some(Batch::Live(_))) {
            self.batches.push(Batch::Live(Vec::new()));
        }
        let b = self.batches.len() - 1;
        self.register(&event.writer, &event.id, (b, self.batches[b].len()))?;
        let Batch::Live(rows) = &mut self.batches[b] else {
            return Err(Error::Invalid);
        };
        rows.push(event);
        if rows.len() == MAX_ROWS {
            self.batches[b] = Batch::Packed(Packed::build(rows)?);
        }
        Ok(())
    }
    pub fn add(&mut self, p: Packed) -> Result<i64, Error> {
        let b = self.batches.len();
        let mut newest = i64::MIN;
        for (i, (writer, id, time)) in p.keys().enumerate() {
            if let Err(err) = self.register(writer, id, (b, i)) {
                // No location may outlive a rejected batch.
                for (w, k, _) in p.keys().take(i) {
                    if let Some(keys) = self.writers.get_mut(w) {
                        keys.remove(k);
                    }
                }
                self.count -= i;
                return Err(err);
            }
            newest = newest.max(time);
        }
        self.batches.push(Batch::Packed(p));
        Ok(newest)
    }
}
