use super::{
    BAD, Batch, Deserialize, Error, Event, File, Group, HashSet, Public, Read, Result, Roster,
    Serialize, Session, Signed, Write, batch, check_pin, decode, digest, encode, fs, open, publish,
    read, seal, unpack,
};

#[derive(Serialize, Deserialize)]
struct Removal {
    owner: String,
    writer: String,
    event: String,
}

impl Session<'_> {
    pub(super) fn revoke(&self, group: Group, pin: &str) -> Result<String> {
        check_pin(pin)?;
        let mut roster = Roster::latest(&self.dir, &group.roster.owner, Some(&group.roster))?;
        if roster.members[0] != self.device.public || pin == roster.owner {
            return Err(Error::Exchange("only the owner can revoke another device"));
        }
        let target = self.resolve(Some(&group), Some(pin))?;
        if !roster.active(target) {
            return Err(Error::Exchange("already revoked"));
        }
        let forgotten = target.clone();
        roster
            .removed
            .push((roster.members.len(), target.writer.clone()));
        self.store.validate(self.id)?;
        roster.publish(&self.dir, &self.device)?;
        self.reseal(&roster, None)?;
        let mut next = group;
        if roster.members.len() != next.roster.members.len() {
            next.offset = self.store.end(self.key)?;
        }
        next.roster = roster;
        self.commit(&next)?;
        // A revoked writer must not keep a derived name in private state.
        self.forget_observations(&forgotten);
        Ok("Revoked. Other writers must sync to replace their batches. Offline copies may survive.".into())
    }
    pub(super) fn recovery_deletions(
        &self,
        source: &std::path::Path,
        p: &Public,
    ) -> Result<HashSet<String>> {
        let mut ids = HashSet::new();
        for dir in [Some(self.dir.as_path()), source.is_dir().then_some(source)]
            .into_iter()
            .flatten()
        {
            if !dir.try_exists()? {
                continue;
            }
            for entry in fs::read_dir(dir)? {
                let path = entry?.path();
                if path.extension().is_none_or(|x| x != "purge") {
                    continue;
                }
                let marker: Signed<Removal> = decode(&read(&path)?)?;
                if marker.body.writer != p.writer {
                    continue;
                }
                marker.verify(p)?;
                ids.insert(marker.body.event);
            }
        }
        Ok(ids)
    }
    pub(super) fn purged(&self, r: &Roster) -> Result<HashSet<(String, String)>> {
        let mut ids = HashSet::new();
        for entry in fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if !path.file_name().and_then(|n| n.to_str()).is_some_and(|s| {
                s.starts_with(&r.owner) && path.extension().is_some_and(|x| x == "purge")
            }) {
                continue;
            }
            let marker: Signed<Removal> = decode(&read(&path)?)?;
            let body = &marker.body;
            let sender = r
                .members
                .iter()
                .find(|p| p.writer == body.writer)
                .ok_or(BAD)?;
            marker.verify(sender)?;
            if body.owner != r.owner {
                return Err(BAD);
            }
            ids.insert((body.writer.clone(), body.event.clone()));
        }
        Ok(ids)
    }
    // Reissue only this writer's batches, retaining each original audience boundary.
    pub(super) fn reseal(&self, r: &Roster, remove: Option<&str>) -> Result<()> {
        let versions = r.versions(&self.device.public)?;
        let prefix = format!("{}-", r.owner);
        let paths = fs::read_dir(&self.dir)?
            .map(|e| e.map(|v| v.path()))
            .collect::<std::io::Result<Vec<_>>>()?;
        let mut retired = HashSet::new();
        let mut added = vec![];
        for path in paths {
            let Some(hash) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|s| s.strip_prefix(&prefix))
                .and_then(|s| s.strip_suffix(".batch"))
            else {
                continue;
            };
            let data = read(&path)?;
            if digest(&data) != hash {
                return Err(BAD);
            }
            let old: Signed<Batch> = decode(&data)?;
            if old.body.writer != self.device.public.writer {
                continue;
            }
            let count = *versions.get(&old.body.roster).ok_or(BAD)?;
            let mut events = unpack(&old, &self.device.public, &self.device.recipient)?;
            if let Some(event) = remove {
                let n = events.len();
                events.retain(|e| e.id != event);
                if events.len() == n {
                    continue;
                }
                let marker = self.device.sign(Removal {
                    owner: r.owner.clone(),
                    writer: self.id.writer().into(),
                    event: event.into(),
                })?;
                publish(
                    &self
                        .dir
                        .join(format!("{prefix}{}-{event}.purge", self.id.writer())),
                    &encode(&marker)?,
                )?;
            }
            if !events.is_empty() {
                let recipients = r.members[..count]
                    .iter()
                    .filter(|p| r.active(p))
                    .map(Public::recipient)
                    .collect::<Result<Vec<_>>>()?;
                let recovery = old
                    .body
                    .recovery
                    .map(|_| self.recovery_recipient())
                    .transpose()?;
                let replacement = batch(
                    &self.device,
                    old.body.roster,
                    &events,
                    &recipients,
                    recovery.as_ref(),
                )?;
                added.push(digest(&replacement));
                publish(
                    &self
                        .dir
                        .join(format!("{prefix}{}.batch", digest(&replacement))),
                    &replacement,
                )?;
            }
            retired.insert(hash.to_owned());
        }
        self.checkpoint(r, &retired, &added)?;
        for hash in retired {
            fs::remove_file(self.dir.join(format!("{prefix}{hash}.batch")))?;
        }
        Ok(())
    }
    pub(super) fn purge(&self, group: Option<&Group>, event: &str, dry: bool) -> Result<String> {
        if event.len() != 32 || !event.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(Error::Exchange(
                "use a full local event ID from history --json",
            ));
        }
        self.store.validate(self.id)?;
        let end = self.store.end(self.key)?;
        let mut found = false;
        self.store.visit(self.key, 0, end, |e| {
            found |= e.id == event;
            Ok(())
        })?;
        if !found {
            return self.store.remove_import(self.id, self.key, event, dry);
        }
        if dry {
            return Ok("Would purge one local execution and matching published copies".into());
        }
        if let Some(g) = group {
            let r = Roster::latest(&self.dir, &g.roster.owner, Some(&g.roster))?;
            if r.members.contains(&self.device.public) && r.active(&self.device.public) {
                self.reseal(&r, Some(event))?;
            }
        }
        self.erase(event, end)?;
        Ok("Purged one local execution. Backups and offline copies may survive.".into())
    }
    // Preserve byte offsets so an interrupted purge cannot shift the publication cursor.
    fn erase(&self, event: &str, end: u64) -> Result<()> {
        let mut input = std::io::BufReader::new(self.store.local_file("journal", false)?);
        let mut tmp = tempfile::NamedTempFile::new_in(&self.store.0)?;
        let mut pos = 0;
        while pos < end {
            let mut size = [0; 4];
            input.read_exact(&mut size)?;
            let len = u32::from_le_bytes(size) as usize;
            if len > crate::MAX_FRAME || len as u64 + 4 > end - pos {
                return Err(BAD);
            }
            let mut frame = vec![0; len];
            input.read_exact(&mut frame)?;
            let raw = open(self.key, &pos.to_le_bytes(), &frame)?;
            if raw.first() != Some(&0) && decode::<Event>(&raw)?.id == event {
                frame = seal(self.key, &pos.to_le_bytes(), &vec![0; raw.len()])?;
            }
            tmp.write_all(&size)?;
            tmp.write_all(&frame)?;
            pos += 4 + len as u64;
        }
        tmp.as_file().sync_all()?;
        // The exchange lock excludes other purges. Only captures can extend
        // the committed prefix while we prepare its replacement.
        let _lock = self.store.exclusive()?;
        self.store.validate(self.id)?;
        let tail = self.store.end(self.key)?.checked_sub(end).ok_or(BAD)?;
        if tail > 0 {
            if std::io::copy(&mut input.take(tail), &mut tmp)? != tail {
                return Err(BAD);
            }
            tmp.as_file().sync_all()?;
        }
        let mut next = self.id.clone();
        next.generation = next.generation.checked_add(1).ok_or(BAD)?;
        self.store.save(&next)?;
        tmp.persist(self.store.0.join("journal"))
            .map_err(|e| e.error)?;
        File::open(&self.store.0)?.sync_all()?;
        Ok(())
    }
}
