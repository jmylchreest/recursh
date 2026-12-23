//! Signed inventories pin the last observed publication independently of receipt time.
use super::{
    BAD, Batch, Deserialize, Error, File, HashSet, Public, Result, Roster, Serialize, Session,
    Signed, Write, decode, digest, encode, fs, now, read,
};
use std::collections::{BTreeSet, HashMap};

#[derive(Serialize, Deserialize)]
pub(super) struct Inventory {
    owner: String,
    writer: String,
    pub(super) revision: usize,
    sequence: u64,
    issued: u64,
    pub(super) objects: BTreeSet<String>,
}
impl Session<'_> {
    pub(super) fn inventory(&self, r: &Roster, p: &Public) -> Result<Option<Inventory>> {
        let name = format!("{}-{}.checkpoint", r.owner, p.writer);
        let path = self.dir.join(&name);
        let pin = self.store.0.join(&name);
        let previous = if pin.try_exists()? {
            Some(read(&pin)?)
        } else {
            None
        };
        if !path.try_exists()? {
            if previous.is_some() {
                return Err(Error::Exchange("previously seen checkpoint missing"));
            }
            return Ok(None);
        }
        let raw = read(&path)?;
        let signed: Signed<Inventory> = decode(&raw)?;
        signed.verify(p)?;
        let inv = signed.body;
        if inv.owner != r.owner
            || inv.writer != p.writer
            || inv.sequence == 0
            || inv.revision > r.revision()
        {
            return Err(BAD);
        }
        if previous.as_ref() != Some(&raw) {
            if let Some(bytes) = previous {
                let old: Signed<Inventory> = decode(&bytes)?;
                old.verify(p)?;
                if old.body.sequence >= inv.sequence {
                    return Err(Error::Exchange("checkpoint rollback or conflict"));
                }
            }
            self.store.validate(self.id)?;
            self.store.replace(&name, &raw)?;
        }
        Ok(Some(inv))
    }
    pub(super) fn missing(&self, r: &Roster, inv: &Inventory) -> Result<usize> {
        let mut missing = 0;
        for hash in &inv.objects {
            super::check_pin(hash)?;
            let path = self.dir.join(format!("{}-{hash}.batch", r.owner));
            if !path.try_exists()? {
                missing += 1;
            }
        }
        Ok(missing)
    }
    pub(super) fn report(&self, r: &Roster, p: &Public) -> Result<String> {
        if !r.active(p) {
            return Ok("revoked".into());
        }
        let Some(inv) = self.inventory(r, p)? else {
            return Ok("no checkpoint".into());
        };
        let missing = self.missing(r, &inv)?;
        let audience = if inv.revision < r.revision() {
            "  older membership"
        } else {
            ""
        };
        Ok(format!(
            "checkpoint {}  issued {}  {} batches  {missing} missing{audience}",
            inv.sequence,
            inv.issued,
            inv.objects.len()
        ))
    }
    pub(super) fn verified_sources(
        &self,
        r: &Roster,
        excluded: &HashSet<String>,
    ) -> Result<HashMap<String, HashSet<String>>> {
        let lock = self.store.local_file("checkpoint-lock", true)?;
        // A concurrent inventory pin or publication must not close an active picker.
        lock.lock()?;
        let mut sources = HashMap::new();
        for p in &r.members {
            if !excluded.contains(&p.writer)
                && r.active(p)
                && let Some(inv) = self.inventory(r, p)?
            {
                if self.missing(r, &inv)? > 0 {
                    return Err(Error::Exchange(
                        "incomplete history, wait for missing batches or use --local",
                    ));
                }
                sources.insert(p.writer.clone(), inv.objects.into_iter().collect());
            }
        }
        Ok(sources)
    }
    // The detached worker can plan from our atomic private pin without taking
    // either publication lock. Commit checks the live directory again.
    pub(super) fn pinned_objects(&self, r: &Roster) -> Result<BTreeSet<String>> {
        let name = format!("{}-{}.checkpoint", r.owner, self.id.writer());
        let signed: Signed<Inventory> = decode(&read(&self.store.0.join(name))?)?;
        signed.verify(&self.device.public)?;
        let inv = signed.body;
        if inv.owner != r.owner || inv.writer != self.id.writer() || inv.revision != r.revision() {
            return Err(BAD);
        }
        for hash in &inv.objects {
            super::check_pin(hash)?;
        }
        Ok(inv.objects)
    }

    pub(super) fn published_objects(&self, r: &Roster) -> Result<BTreeSet<String>> {
        let lock = self.store.local_file("checkpoint-lock", true)?;
        lock.try_lock().map_err(|_| Error::Busy)?;
        let Some(inv) = self.inventory(r, &self.device.public)? else {
            return Ok(BTreeSet::new());
        };
        if self.missing(r, &inv)? > 0 {
            return Err(Error::Exchange("missing previously published batches"));
        }
        Ok(inv.objects)
    }

    pub(super) fn checkpoint(
        &self,
        r: &Roster,
        retired: &HashSet<String>,
        new: &[String],
    ) -> Result<usize> {
        let lock = self.store.local_file("checkpoint-lock", true)?;
        lock.try_lock().map_err(|_| Error::Busy)?;
        let writer = self.id.writer();
        let name = format!("{}-{writer}.checkpoint", r.owner);
        let mut inv = if let Some(previous) = self.inventory(r, &self.device.public)? {
            previous
        } else {
            let mut objects = BTreeSet::new();
            // Adopt authenticated batches that predate checkpoints.
            for entry in fs::read_dir(&self.dir)? {
                let path = entry?.path();
                let Some(hash) = path
                    .file_name()
                    .and_then(|x| x.to_str())
                    .and_then(|n| n.strip_prefix(&format!("{}-", r.owner)))
                    .and_then(|n| n.strip_suffix(".batch"))
                else {
                    continue;
                };
                let bytes = read(&path)?;
                if digest(&bytes) != hash {
                    return Err(BAD);
                }
                let b: Signed<Batch> = decode(&bytes)?;
                if b.body.writer == writer {
                    b.verify(&self.device.public)?;
                    objects.insert(hash.to_owned());
                }
            }
            Inventory {
                owner: r.owner.clone(),
                writer: writer.into(),
                revision: r.revision(),
                sequence: 0,
                issued: 0,
                objects,
            }
        };
        inv.objects.retain(|hash| !retired.contains(hash));
        inv.objects.extend(new.iter().cloned());
        if self.missing(r, &inv)? > 0 {
            return Err(Error::Exchange("missing previously published batches"));
        }
        inv.sequence = inv.sequence.checked_add(1).ok_or(BAD)?;
        inv.revision = r.revision();
        inv.issued = now()?;
        let count = inv.objects.len();
        let bytes = encode(&self.device.sign(inv)?)?;
        if bytes.len() as u64 > super::MAX_OBJECT {
            return Err(super::LIMIT);
        }
        self.store.validate(self.id)?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.dir)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        temp.persist(self.dir.join(&name)).map_err(|e| e.error)?;
        File::open(&self.dir)?.sync_all()?;
        self.store.replace(&name, &bytes)?;
        Ok(count)
    }
}
