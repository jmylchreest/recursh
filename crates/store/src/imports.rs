use super::{Error, Event, History, Identity, Key, Read, Result, Store, open, seal};
use std::collections::BTreeMap;
use zeroize::Zeroizing;

const FILE: &str = "imports-v1";
const MAX: u64 = 128 * 1024 * 1024;
type Imported = BTreeMap<String, Option<Event>>;
impl Store {
    fn imports(&self, key: &Key) -> Result<Imported> {
        Self::decode_imports(key, &self.import_bytes()?)
    }
    pub(super) fn import_bytes(&self) -> Result<Vec<u8>> {
        if !self.0.join(FILE).try_exists()? {
            return Ok(Vec::new());
        }
        let mut data = Vec::new();
        self.local_file(FILE, false)?
            .take(MAX + 1)
            .read_to_end(&mut data)?;
        if data.is_empty() || data.len() as u64 > MAX {
            return Err(Error::Invalid);
        }
        Ok(data)
    }
    pub(super) fn decode_imports(key: &Key, data: &[u8]) -> Result<Imported> {
        if data.is_empty() {
            return Ok(Imported::new());
        }
        let raw = open(key, FILE.as_bytes(), data)?;
        if let Some(v2) = raw.strip_prefix(b"imports-v2\n") {
            return serde_json::from_slice(v2).map_err(|_| Error::Invalid);
        }
        // Older native imports used zero for missing durations, including
        // indistinguishable sub-second extended Zsh records.
        let mut legacy: Imported = serde_json::from_slice(&raw).map_err(|_| Error::Invalid)?;
        for e in legacy.values_mut().flatten() {
            if e.exit == -1 && e.duration_us == Some(0) {
                e.duration_us = None;
            }
        }
        Ok(legacy)
    }
    pub(super) fn import_count(&self, key: &Key) -> Result<usize> {
        Ok(self.imports(key)?.into_values().flatten().count())
    }
    fn save_imports(&self, key: &Key, map: &Imported) -> Result<()> {
        let mut bytes = Zeroizing::new(b"imports-v2\n".to_vec());
        serde_json::to_writer(&mut *bytes, map).map_err(|_| Error::Invalid)?;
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
        let mut enriched = false;
        for e in events {
            e.screen()?;
            if e.writer != id.writer() {
                return Err(Error::Invalid);
            }
            match map.get_mut(&e.id) {
                Some(Some(old))
                    if old.exit == -1 && old.duration_us.is_none() && e.duration_us == Some(0) =>
                {
                    old.duration_us = e.duration_us;
                    if old != &e {
                        return Err(Error::Invalid);
                    }
                    enriched = true;
                }
                Some(Some(old)) if old != &e => return Err(Error::Invalid),
                Some(_) => {}
                None => {
                    map.insert(e.id.clone(), Some(e));
                }
            }
        }
        let added = map.len() - before;
        self.validate(id)?;
        if !dry && (added > 0 || enriched) {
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
        let _guard = self.exclusive()?;
        self.validate(id)?;
        self.save(&next)?;
        self.save_imports(key, &map)?;
        Ok("Purged one imported execution".into())
    }
}
