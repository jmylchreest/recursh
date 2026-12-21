use super::{Error, Event, History, Identity, Key, Read, Result, Store, open, seal};
use std::collections::BTreeMap;
use zeroize::Zeroizing;

const FILE: &str = "imports-v1";
const MAX: u64 = 128 * 1024 * 1024;
type Imported = BTreeMap<String, Option<Event>>;
impl Store {
    fn imports(&self, key: &Key) -> Result<Imported> {
        if !self.0.join(FILE).try_exists()? {
            return Ok(Imported::new());
        }
        let mut data = Vec::new();
        self.local_file(FILE, false)?
            .take(MAX + 1)
            .read_to_end(&mut data)?;
        if data.len() as u64 > MAX {
            return Err(Error::Invalid);
        }
        serde_json::from_slice(&open(key, FILE.as_bytes(), &data)?).map_err(|_| Error::Invalid)
    }
    pub(super) fn import_count(&self, key: &Key) -> Result<usize> {
        Ok(self.imports(key)?.into_values().flatten().count())
    }
    fn save_imports(&self, key: &Key, map: &Imported) -> Result<()> {
        let bytes = Zeroizing::new(serde_json::to_vec(map).map_err(|_| Error::Invalid)?);
        if bytes.len() as u64 + 28 > MAX {
            return Err(Error::Exchange("import exceeds 128 MiB"));
        }
        self.replace(FILE, &seal(key, FILE.as_bytes(), &bytes)?)
    }
    pub(super) fn imported(&self, key: &Key, history: &mut History) -> Result<()> {
        for event in self.imports(key)?.into_values().flatten() {
            history.insert(event)?;
        }
        Ok(())
    }
    /// Keep imports outside the journal publication cursor, even after enrolment.
    /// # Errors
    /// Rejects conflicting IDs, stale installations or damaged storage.
    pub fn import(&self, id: &Identity, key: &Key, events: Vec<Event>, dry: bool) -> Result<usize> {
        let lock = self.local_file("exchange-lock", true)?;
        lock.try_lock().map_err(|_| Error::Busy)?;
        self.validate(id)?;
        let mut map = self.imports(key)?;
        let before = map.len();
        for e in events {
            e.screen()?;
            if e.writer != id.writer() {
                return Err(Error::Invalid);
            }
            match map.get(&e.id) {
                Some(Some(old)) if old != &e => return Err(Error::Invalid),
                Some(_) => {}
                None => {
                    map.insert(e.id.clone(), Some(e));
                }
            }
        }
        let added = map.len() - before;
        self.validate(id)?;
        if !dry && added > 0 {
            self.save_imports(key, &map)?;
        }
        Ok(added)
    }
    pub(super) fn remove_import(
        &self,
        id: &Identity,
        key: &Key,
        event: &str,
        dry: bool,
    ) -> Result<String> {
        let mut map = self.imports(key)?;
        if !matches!(map.get(event), Some(Some(_))) {
            return Err(Error::Exchange("unknown local execution"));
        }
        if dry {
            return Ok("Would purge one imported execution".into());
        }
        map.insert(event.into(), None);
        let mut next = id.clone();
        next.generation = next.generation.checked_add(1).ok_or(Error::Invalid)?;
        self.save(&next)?;
        self.save_imports(key, &map)?;
        Ok("Purged one imported execution".into())
    }
}
