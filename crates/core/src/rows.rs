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

type Locations = HashMap<Box<str>, (usize, usize)>;

#[derive(Default)]
pub struct Rows {
    batches: Vec<Batch>,
    writers: HashMap<Box<str>, Locations>,
    count: usize,
}

impl Rows {
    pub fn iter(&self) -> impl Iterator<Item = EventRef<'_>> {
        self.batches
            .iter()
            .flat_map(|b| (0..b.len()).map(move |i| b.get(i)))
    }
    pub const fn len(&self) -> usize {
        self.count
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
