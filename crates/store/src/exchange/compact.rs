//! Compaction only consumes objects in the writer's signed checkpoint.
use super::{
    BAD, Batch, Error, Event, File, Group, HashSet, Public, Result, Roster, SYNC_LIMITS, Session,
    Signed, batch, decode, digest, encode, fs, publish, read,
};

#[derive(Default)]
struct Pack {
    objects: Vec<String>,
    rows: Vec<Event>,
    bytes: usize,
}

const MIN_FILES: usize = 128;
// Keep automatic rewrites small. Larger batches remain available to manual compaction.
const MAX_AUTO_FILES: usize = 256;
const MAX_AUTO_BYTES: usize = 16 * 1024;
const DAY: u64 = 86_400;

struct Plan {
    stage: Option<tempfile::TempDir>,
    roster: Roster,
    objects: std::collections::BTreeSet<String>,
    pin: Option<String>,
    eligible: usize,
    retired: HashSet<String>,
    replacements: Vec<String>,
}

fn due(last: Option<u64>, now: u64) -> bool {
    last.is_none_or(|t| t > now || now - t >= DAY)
}

impl Session<'_> {
    // Tick runs in the detached publisher. Only that helper joins this thread.
    pub(super) fn background_compaction(&self, objects: usize, last: Option<u64>) {
        if objects < MIN_FILES || !super::now().is_ok_and(|t| due(last, t)) {
            return;
        }
        std::thread::scope(|scope| {
            let worker = std::thread::Builder::new()
                .name("recursh-compact".into())
                .spawn_scoped(scope, || {
                    if rustix::process::nice(10).is_ok() {
                        let _ = self.compact_online();
                    }
                });
            if let Ok(handle) = worker {
                let _ = handle.join();
            }
        });
    }

    fn compact_online(&self) -> Result<()> {
        let worker = self.store.local_file("compaction-worker", true)?;
        worker.try_lock().map_err(|_| Error::Busy)?;
        let group = self.store.group(self.key)?.ok_or(BAD)?;
        if !group.automatic || !due(group.last_compact_scan, super::now()?) {
            return Ok(());
        }
        let plan = self.prepare(&group, false, true)?;
        self.commit_online(plan)
    }

    fn commit_online(&self, plan: Plan) -> Result<()> {
        // Foreground sync, membership changes and live readers take precedence.
        let lock = self.store.local_file("exchange-lock", true)?;
        lock.try_lock().map_err(|_| Error::Busy)?;
        let view = self.store.local_file("compaction-view", true)?;
        view.try_lock().map_err(|_| Error::Busy)?;
        let mut group = self.store.group(self.key)?.ok_or(BAD)?;
        let now = super::now()?;
        if !group.automatic
            || !due(group.last_compact_scan, now)
            || group.roster.hash()? != plan.roster.hash()?
            || Roster::latest(&self.dir, &group.roster.owner, Some(&group.roster))?.hash()?
                != plan.roster.hash()?
            || self.published_objects(&group.roster)? != plan.objects
            || self.recovery_pin()? != plan.pin
        {
            return Err(Error::Changed);
        }
        if plan.eligible >= MIN_FILES {
            self.apply_plan(plan)?;
        }
        group.last_compact_scan = Some(now);
        self.commit(&group)
    }

    fn recovery_pin(&self) -> Result<Option<String>> {
        self.store
            .0
            .join("recovery")
            .try_exists()?
            .then(|| {
                self.recovery_recipient()
                    .map(|r| digest(r.to_string().as_bytes()))
            })
            .transpose()
    }

    pub(super) fn compact(&self, group: &Group, dry_run: bool) -> Result<String> {
        let plan = self.prepare(group, dry_run, false)?;
        let view = self.store.local_file("compaction-view", true)?;
        if !dry_run {
            view.lock()?;
        }
        self.apply_plan(plan)
    }

    fn prepare(&self, group: &Group, dry_run: bool, online: bool) -> Result<Plan> {
        let roster = Roster::latest(&self.dir, &group.roster.owner, Some(&group.roster))?;
        if !roster.members.contains(&self.device.public) || !roster.active(&self.device.public) {
            return Err(Error::Exchange("not an active member"));
        }
        let audience = roster.hash()?;
        if group.roster.hash()? != audience {
            return Err(Error::Exchange(
                "membership changed, sync before compacting",
            ));
        }
        let objects = if online {
            self.pinned_objects(&roster)?
        } else {
            self.published_objects(&roster)?
        };
        let recipients = roster
            .members
            .iter()
            .filter(|p| roster.active(p))
            .map(Public::recipient)
            .collect::<Result<Vec<_>>>()?;
        let recovery = self
            .store
            .0
            .join("recovery")
            .try_exists()?
            .then(|| self.recovery_recipient())
            .transpose()?;
        let pin = recovery.as_ref().map(|r| digest(r.to_string().as_bytes()));
        let mut retired = HashSet::new();
        let mut replacements = Vec::new();
        // Stage privately so a later corrupt input cannot publish a partial plan.
        let stage = (!dry_run)
            .then(|| tempfile::tempdir_in(&self.store.0))
            .transpose()?;
        let flush = |pack: Pack| -> Result<()> {
            if pack.objects.len() < 2 {
                return Ok(());
            }
            let data = batch(
                &self.device,
                audience.clone(),
                &pack.rows,
                &recipients,
                recovery.as_ref(),
            )?;
            if data.len() as u64 > super::MAX_OBJECT {
                return Err(super::LIMIT);
            }
            let hash = digest(&data);
            if let Some(dir) = &stage {
                fs::write(dir.path().join(&hash), data)?;
            }
            replacements.push(hash);
            retired.extend(pack.objects);
            Ok(())
        };
        let eligible =
            self.plan_packs(&roster, &objects, &audience, pin.as_deref(), online, flush)?;
        Ok(Plan {
            stage,
            roster,
            objects,
            pin,
            eligible,
            retired,
            replacements,
        })
    }

    fn apply_plan(&self, plan: Plan) -> Result<String> {
        let Plan {
            stage,
            retired,
            replacements,
            roster,
            ..
        } = plan;
        let path = |hash: &str| self.dir.join(format!("{}-{hash}.batch", roster.owner));
        if retired.is_empty() {
            return Ok("Nothing to compact".into());
        }
        let dry_run = stage.is_none();
        if let Some(dir) = stage {
            for hash in &replacements {
                self.store.validate(self.id)?;
                let data = read(&dir.path().join(hash))?;
                if digest(&data) != *hash {
                    return Err(BAD);
                }
                publish(&path(hash), &data)?;
            }
            // Readers follow the old checkpoint until all replacements are durable.
            self.checkpoint(&roster, &retired, &replacements)?;
            for hash in &retired {
                fs::remove_file(path(hash))?;
            }
            File::open(&self.dir)?.sync_all()?;
        }
        Ok(format!(
            "{} {} batches into {}",
            if dry_run {
                "Would compact"
            } else {
                "Compacted"
            },
            retired.len(),
            replacements.len()
        ))
    }

    fn plan_packs(
        &self,
        roster: &Roster,
        objects: &std::collections::BTreeSet<String>,
        audience: &str,
        pin: Option<&str>,
        online: bool,
        mut flush: impl FnMut(Pack) -> Result<()>,
    ) -> Result<usize> {
        let mut pack = Pack::default();
        let purged = self.purged(roster)?;
        let path = |hash: &str| self.dir.join(format!("{}-{hash}.batch", roster.owner));
        let mut eligible = 0;
        for hash in objects {
            if online && eligible >= MAX_AUTO_FILES {
                break;
            }
            let data = read(&path(hash))?;
            if digest(&data) != *hash {
                return Err(BAD);
            }
            let signed: Signed<Batch> = decode(&data)?;
            if signed.body.roster != audience || signed.body.recovery.as_deref() != pin {
                continue;
            }
            let rows = super::unpack(&signed, &self.device.public, &self.device.recipient)?;
            // Half-full inputs always fit together. Leave larger files intact.
            if rows.is_empty() || rows.len() > SYNC_LIMITS.rows / 2 {
                continue;
            }
            let bytes = encode(&rows)?.len();
            if bytes > SYNC_LIMITS.bytes / 2 || (online && bytes > MAX_AUTO_BYTES) {
                continue;
            }
            if rows
                .iter()
                .any(|e| purged.contains(&(e.writer.clone(), e.id.clone())))
            {
                return Err(Error::Exchange(
                    "finish purging deleted records before compacting",
                ));
            }
            if pack.rows.len() + rows.len() > SYNC_LIMITS.rows
                || pack.bytes + bytes - 1 > SYNC_LIMITS.bytes
            {
                flush(std::mem::take(&mut pack))?;
            }
            pack.bytes += bytes - usize::from(!pack.rows.is_empty());
            eligible += 1;
            pack.objects.push(hash.clone());
            pack.rows.extend(rows);
        }
        flush(pack)?;
        Ok(eligible)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{BatchLimits, Operation, benchmark::peer};
    use super::*;
    use crate::LiveHistory;

    #[test]
    fn scan_schedule() {
        assert!(due(None, 0));
        assert!(!due(Some(50), 50 + DAY - 1));
        assert!(due(Some(50), 50 + DAY));
        assert!(due(Some(50), 20));
    }

    #[test]
    fn command_recorded_during_compaction_stays_pending() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("exchange");
        let (a, id, key) = peer(tmp.path(), "writer")?;
        a.exchange(&id, &key, &dir, Operation::CreateGroup)?;
        let writer = a.session(&id, &key, &dir)?;
        let group = || a.group(&key)?.ok_or(BAD);
        crate::cache::tests::populate(&a, &id, &key, 128, "")?;
        writer.sync(
            group()?,
            BatchLimits {
                rows: 1,
                ..SYNC_LIMITS
            },
        )?;
        let before = group()?.offset;
        let plan = writer.prepare(&group()?, false, true)?;
        let mut event: Event =
            decode(&encode(&a.history(&id, &key)?.events().next().ok_or(BAD)?)?)?;
        event.id = crate::identifier()?;
        event.command = "echo pending".into();
        a.append(&id, &key, &event)?;
        writer.commit_online(plan)?;
        assert_eq!(group()?.offset, before);
        assert!(a.end(&key)? > before);
        assert_eq!(a.history(&id, &key)?.len(), 129);
        assert_eq!(writer.published_objects(&group()?.roster)?.len(), 1);
        assert!(matches!(
            a.exchange(&id, &key, &dir, Operation::Sync)?,
            crate::exchange::Output::Text(message) if message.starts_with("Published 1 ")
        ));
        Ok(())
    }

    #[test]
    fn online_compaction_yields_to_readers_and_newer_publications() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("exchange");
        let (a, id, key) = peer(tmp.path(), "a")?;
        let (b, bid, bk) = peer(tmp.path(), "b")?;
        let writer = a.session(&id, &key, &dir)?;
        let reader = b.session(&bid, &bk, &dir)?;
        let run = |op| a.exchange(&id, &key, &dir, op);
        let group = || a.group(&key)?.ok_or(BAD);
        run(Operation::CreateGroup)?;
        b.exchange(
            &bid,
            &bk,
            &dir,
            Operation::Join(writer.device.public.fingerprint()?),
        )?;
        run(Operation::Approve(reader.device.public.fingerprint()?))?;
        b.exchange(&bid, &bk, &dir, Operation::Sync)?;
        crate::cache::tests::populate(&a, &id, &key, 127, "")?;
        writer.sync(
            group()?,
            BatchLimits {
                rows: 1,
                ..SYNC_LIMITS
            },
        )?;
        let mut live = LiveHistory::new(&b, &bid, &bk, Some(dir.clone()))?;
        assert_eq!(live.history().len(), 127);
        let mut next = group()?;
        next.last_sync = None;
        writer.commit(&next)?;
        a.opportunistic(&id, &key, &dir)?;
        assert!(group()?.last_compact_scan.is_none());

        let mut event: Event =
            decode(&encode(&a.history(&id, &key)?.events().next().ok_or(BAD)?)?)?;
        event.id = crate::identifier()?;
        event.command = "echo newly-published".into();
        let stale = writer.prepare(&group()?, false, true)?;
        a.append(&id, &key, &event)?;
        run(Operation::Sync)?;
        assert!(matches!(writer.commit_online(stale), Err(Error::Changed)));
        let view = a.local_file("compaction-view", true)?;
        view.lock_shared()?;
        assert!(matches!(writer.compact_online(), Err(Error::Busy)));
        drop(view);
        assert!(group()?.last_compact_scan.is_none());
        let plan = writer.prepare(&group()?, false, true)?;
        run(Operation::Automatic(false))?;
        assert!(matches!(writer.commit_online(plan), Err(Error::Changed)));
        assert_eq!(writer.published_objects(&group()?.roster)?.len(), 128);
        run(Operation::Automatic(true))?;
        let busy = a.local_file("compaction-worker", true)?;
        busy.lock()?;
        assert!(matches!(writer.compact_online(), Err(Error::Busy)));
        drop(busy);
        a.opportunistic(&id, &key, &dir)?;
        assert!(group()?.last_compact_scan.is_some());
        assert_eq!(writer.published_objects(&group()?.roster)?.len(), 1);
        live.refresh()?;
        assert_eq!(live.history().len(), 128);
        assert!(
            live.history()
                .events()
                .any(|e| e.command == "echo newly-published")
        );
        Ok(())
    }
}
