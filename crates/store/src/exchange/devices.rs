use super::{
    BAD, Batch, Checkpoint, Error, Group, Public, Result, Roster, Session, Signed, check_pin,
    decode, digest, read, unpack,
};

use super::{Deserialize, Serialize, checkpoint::Inventory, encode, fs, open, seal};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::UNIX_EPOCH;

/// Batches one inspection may examine per device, the bytes one device may read
/// doing so, and the bytes one command may read across every peer. Any single
/// object fits the per-device budget, so no batch is permanently skipped. This
/// device's own probes only verify, so its whole allowance is the per-device
/// budget and never draws on the peer pool.
const PROBES: usize = 4;
const DEVICE_BYTES: u64 = super::MAX_OBJECT;
const INSPECTION_BYTES: u64 = 2 * super::MAX_OBJECT;

/// Read allowances for one command, spent once across every device it lists.
struct Allowance {
    peers: u64,
    local: u64,
}

impl Allowance {
    const fn new() -> Self {
        Self {
            peers: INSPECTION_BYTES,
            local: DEVICE_BYTES,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Observations {
    /// Content hash to hostname to the newest execution time in that batch.
    names: BTreeMap<String, BTreeMap<String, i64>>,
    /// Hashes already examined, with the modification time they had then. A
    /// transport that rewrites the file earns another examination, so damage
    /// after a first look cannot keep reporting as complete.
    seen: BTreeMap<String, u64>,
    /// Hashes that failed authentication, with the modification time observed
    /// then. An unchanged failure stops consuming probes.
    rejected: BTreeMap<String, u64>,
}

impl Observations {
    /// Names contributed by batches the pinned inventory still lists, so a
    /// purged or retired object cannot leave a hostname behind.
    fn retained(&self, objects: &BTreeSet<String>) -> BTreeMap<String, i64> {
        let mut names = BTreeMap::new();
        for (hash, hosts) in &self.names {
            if objects.contains(hash) {
                for (host, time) in hosts {
                    names
                        .entry(host.clone())
                        .and_modify(|newest: &mut i64| *newest = (*newest).max(*time))
                        .or_insert(*time);
                }
            }
        }
        names
    }
}

/// Where a listed device sits relative to this installation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Location {
    Local,
    Peer,
}

/// A device's standing in the group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Local,
    Pending,
    Revoked,
    Owner,
    Member,
}

/// Why a device row cannot be shown as complete. Kept typed so a wording change
/// in the exchange layer cannot silently degrade a status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    LocalOnly,
    Pending,
    Revoked,
    NoCheckpoint,
    Complete,
    Incomplete,
    Unauthenticated,
    OlderRoster,
    CheckpointMissing,
    CheckpointRollback,
    Busy,
    Unavailable,
}

/// Why a listed batch file is not usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchState {
    Present,
    Missing,
    Unauthenticated,
}

/// One device as this installation understands it.
///
/// Authorisation and redaction already ran, so the role, the exclusion flag and
/// the sanitised hostname are final and a renderer only decides how to present
/// them.
#[derive(Clone, Debug)]
pub struct DeviceRow {
    pub location: Location,
    pub fingerprint: String,
    pub writer: String,
    pub role: Role,
    /// The newest observed hostname, or `-` when none can be vouched for.
    pub host: String,
    /// Every observed hostname with the newest execution time that carried it.
    pub names: BTreeMap<String, i64>,
    pub batches: Option<usize>,
    pub missing: Option<usize>,
    pub status: Status,
    pub alias: Option<String>,
    pub excluded: bool,
}

/// The signed checkpoint behind a device row.
#[derive(Clone, Debug)]
pub struct CheckpointDetail {
    pub sequence: u64,
    pub issued: u64,
    pub batches: usize,
    pub missing: usize,
    pub older_membership: bool,
}

#[derive(Clone, Debug)]
pub struct DeviceDetail {
    pub row: DeviceRow,
    pub checkpoint: Option<CheckpointDetail>,
}

#[derive(Clone, Debug)]
pub struct BatchFile {
    pub name: String,
    pub state: BatchState,
}

/// The exchange files one device published, as this installation sees them.
#[derive(Clone, Debug)]
pub struct DeviceFiles {
    pub host: String,
    pub fingerprint: String,
    pub writer: String,
    pub status: Status,
    pub checkpoint: Option<String>,
    pub batches: Vec<BatchFile>,
}

/// Local publication state alongside the devices it covers.
#[derive(Clone, Debug)]
pub struct Progress {
    pub role: Role,
    pub automatic: Option<bool>,
    pub pending_bytes: Option<u64>,
    pub last_sync: Option<u64>,
    pub devices: Vec<DeviceRow>,
}

struct Snapshot {
    inventory: Inventory,
    missing: HashSet<String>,
    unauthenticated: HashSet<String>,
}

struct Details {
    host: String,
    names: BTreeMap<String, i64>,
    snapshot: Option<Snapshot>,
    status: Status,
}

fn label(host: &str) -> String {
    if !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        host.to_owned()
    } else {
        "-".into()
    }
}

/// A cheap change marker for an exchange object. Modification time when the
/// filesystem reports one, otherwise the length, so a rewritten object is
/// usually examined again even where times are unavailable. Neither is a
/// content check; the digest comparison in `observe` is.
fn stamp(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(meta.len(), |since| {
            u64::try_from(since.as_nanos()).unwrap_or(u64::MAX)
        })
}

pub(super) fn cache_key(p: &Public) -> String {
    format!("observed-hosts-v2-{}", p.writer)
}

impl Session<'_> {
    pub(super) fn progress(&self, group: Option<&Group>) -> Result<Progress> {
        let Some(g) = group else {
            return Ok(Progress {
                role: Role::Local,
                automatic: None,
                pending_bytes: None,
                last_sync: None,
                devices: Vec::new(),
            });
        };
        let role = Self::role(group, &self.device.public);
        let publishing = !matches!(role, Role::Pending | Role::Revoked);
        let pending_bytes = if publishing {
            Some(self.store.end(self.key)?.checked_sub(g.offset).ok_or(BAD)?)
        } else {
            None
        };
        let devices = self.rows(group)?;
        self.store.validate(self.id)?;
        Ok(Progress {
            role,
            automatic: publishing.then_some(g.automatic),
            pending_bytes,
            last_sync: if publishing { g.last_sync } else { None },
            devices,
        })
    }
    pub(super) fn pairing(&self, group: Option<&Group>) -> Result<String> {
        let pin = self.device.public.fingerprint()?;
        let Some(g) = group else {
            return Ok(format!(
                "This device  {pin}\nShare the data directory with Syncthing. On the first machine run recursh devices create.\nTo join an existing group verify the owner's fingerprint and run recursh devices pair <owner-fingerprint>."
            ));
        };
        let owner = &g.roster.owner;
        if *owner == pin {
            Ok(format!(
                "Share the data directory with the new device. On that device run\n  recursh devices pair {pin}\nHere run recursh devices pending, compare the full fingerprint on both machines, then run\n  recursh devices approve <verified-fingerprint>\nAfter delivery run recursh sync on the new device."
            ))
        } else if !g.roster.members.contains(&self.device.public) {
            Ok(format!(
                "Pending approval  {pin}\nCompare this fingerprint on the owner, then run recursh sync after approval."
            ))
        } else {
            Ok(format!(
                "Only the owner can approve devices. Run recursh devices pair on the owner.\nOwner  {owner}"
            ))
        }
    }

    /// Drop derived names for a writer that must no longer be described.
    pub(super) fn forget_observations(&self, p: &Public) {
        let _ = fs::remove_file(self.store.0.join(cache_key(p)));
    }

    // Only authenticated history can contribute names to the private cache.
    fn observe(
        &self,
        r: &Roster,
        p: &Public,
        hash: &str,
        names: &mut BTreeMap<String, i64>,
        versions: &super::HashMap<String, usize>,
    ) -> Result<()> {
        let bytes = read(&self.dir.join(format!("{}-{hash}.batch", r.owner)))?;
        if digest(&bytes) != hash {
            return Err(BAD);
        }
        let signed: Signed<Batch> = decode(&bytes)?;
        let Some(&count) = versions.get(&signed.body.roster) else {
            // An immutable batch from before this installation joined.
            return Ok(());
        };
        if !r.members[..count].contains(p) {
            return Err(BAD);
        }
        let events = unpack(&signed, p, &self.device.recipient)?;
        for e in events {
            let host = label(e.view().hostname());
            if host != "-" {
                names
                    .entry(host)
                    .and_modify(|t| *t = (*t).max(e.start_us))
                    .or_insert(e.start_us);
            }
        }
        Ok(())
    }

    /// Examine the newest unexamined batches, recording the names they carry
    /// and the ones that fail authentication. Reports whether anything changed.
    /// `budget` is the read allowance for this device's share of one command.
    fn examine(
        &self,
        r: &Roster,
        p: &Public,
        mut candidates: Vec<(u64, String, u64)>,
        observations: &mut Observations,
        unauthenticated: &mut HashSet<String>,
        budget: &mut u64,
    ) -> Result<bool> {
        // Bound cold-start work. Modification time only orders probes. Signed
        // execution times determine the displayed name even after late delivery.
        if candidates.len() > PROBES {
            candidates.select_nth_unstable_by(PROBES, |a, b| b.cmp(a));
        }
        if candidates.is_empty()
            || !r.members.contains(&self.device.public)
            || !r.active(&self.device.public)
        {
            return Ok(false);
        }
        let local = p == &self.device.public;
        let mut allowance = (*budget).min(DEVICE_BYTES);
        let selected: Vec<_> = candidates.into_iter().take(PROBES).collect();
        // Hashing the roster is the expensive step, so skip it when the
        // allowance cannot cover a single candidate.
        if !selected.iter().any(|(_, _, size)| *size <= allowance) {
            return Ok(false);
        }
        let versions = r.versions(&self.device.public)?;
        let mut changed = false;
        for (observed, hash, size) in selected {
            // Skip an object the remaining allowance cannot cover rather than
            // stopping: a smaller, older batch may still fit and still matter.
            if size > allowance {
                continue;
            }
            allowance -= size;
            *budget -= size;
            let mut names = BTreeMap::new();
            if self.observe(r, p, &hash, &mut names, &versions).is_ok() {
                unauthenticated.remove(&hash);
                changed |= observations.rejected.remove(&hash).is_some();
                changed |= observations.seen.insert(hash.clone(), observed) != Some(observed);
                // The local hostname comes from the OS, so only the digest check
                // matters for our own batches.
                if !local && observations.names.get(&hash) != Some(&names) {
                    if names.is_empty() {
                        observations.names.remove(&hash);
                    } else {
                        observations.names.insert(hash.clone(), names);
                    }
                    changed = true;
                }
            } else {
                changed |= observations.seen.remove(&hash).is_some();
                changed |= observations.names.remove(&hash).is_some();
                changed |= observations.rejected.insert(hash.clone(), observed) != Some(observed);
                unauthenticated.insert(hash);
            }
        }
        Ok(changed)
    }

    fn snapshot(
        &self,
        r: &Roster,
        p: &Public,
        observations: &mut Observations,
        budget: &mut u64,
    ) -> Result<Option<Snapshot>> {
        let lock = self.store.local_file("checkpoint-lock", true)?;
        // A read-only listing must not queue behind an in-flight import.
        lock.try_lock().map_err(|_| Error::Busy)?;
        let Some(inventory) = self.inventory(r, p)? else {
            return Ok(None);
        };
        drop(lock);
        let mut missing = HashSet::new();
        let mut unauthenticated = HashSet::new();
        let mut candidates = Vec::new();
        for hash in &inventory.objects {
            check_pin(hash)?;
            let path = self.dir.join(format!("{}-{hash}.batch", r.owner));
            match path.symlink_metadata() {
                Ok(meta) if meta.is_file() => {
                    let observed = stamp(&meta);
                    if observations.rejected.get(hash) == Some(&observed) {
                        unauthenticated.insert(hash.clone());
                    } else if observations.seen.get(hash) != Some(&observed) {
                        candidates.push((observed, hash.clone(), meta.len()));
                    }
                }
                Ok(_) => return Err(BAD),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    missing.insert(hash.clone());
                }
                Err(e) => return Err(e.into()),
            }
        }
        let changed = self.examine(r, p, candidates, observations, &mut unauthenticated, budget)?;
        let pruned = observations
            .seen
            .keys()
            .any(|h| !inventory.objects.contains(h))
            || observations
                .rejected
                .keys()
                .any(|h| !inventory.objects.contains(h))
            || observations
                .names
                .keys()
                .any(|h| !inventory.objects.contains(h));
        if changed || pruned {
            observations
                .seen
                .retain(|h, _| inventory.objects.contains(h));
            observations
                .rejected
                .retain(|h, _| inventory.objects.contains(h));
            observations
                .names
                .retain(|h, _| inventory.objects.contains(h));
            let key = cache_key(p);
            // Best effort. A cache failure must not hide a valid inventory, so
            // the next inspection simply examines the same batches again.
            let _ = encode(observations)
                .and_then(|plain| seal(self.key, key.as_bytes(), &plain))
                .and_then(|bytes| self.store.validate(self.id).map(|()| bytes))
                .and_then(|bytes| self.store.replace(&key, &bytes));
        }
        Ok(Some(Snapshot {
            inventory,
            missing,
            unauthenticated,
        }))
    }

    fn details(&self, g: Option<&Group>, p: &Public, allowance: &mut Allowance) -> Details {
        let local = p == &self.device.public;
        let mut host = if local {
            label(&gethostname::gethostname().to_string_lossy())
        } else {
            "-".into()
        };
        let mut observed = Observations::default();
        let mut status = Status::LocalOnly;
        let mut snapshot = None;
        if let Some(g) = g {
            let r = &g.roster;
            if !r.members.contains(p) {
                status = Status::Pending;
            } else if !r.active(p) {
                // A revoked writer keeps nothing derived from its history.
                self.forget_observations(p);
                status = Status::Revoked;
            } else {
                let key = cache_key(p);
                observed = read(&self.store.0.join(&key))
                    .and_then(|b| open(self.key, key.as_bytes(), &b))
                    .and_then(|b| decode(&b))
                    .unwrap_or_default();
                // Our own probes only verify, so they draw on the separate
                // allowance and cannot starve the peer names a reader acts on.
                let budget = if local {
                    &mut allowance.local
                } else {
                    &mut allowance.peers
                };
                match self.snapshot(r, p, &mut observed, budget) {
                    Ok(Some(s)) => {
                        status = if !s.missing.is_empty() {
                            Status::Incomplete
                        } else if !s.unauthenticated.is_empty() {
                            Status::Unauthenticated
                        } else if s.inventory.revision < r.revision() {
                            Status::OlderRoster
                        } else {
                            Status::Complete
                        };
                        snapshot = Some(s);
                    }
                    Ok(None) => status = Status::NoCheckpoint,
                    Err(Error::Checkpoint(Checkpoint::Missing)) => {
                        status = Status::CheckpointMissing;
                    }
                    Err(Error::Checkpoint(Checkpoint::Rollback)) => {
                        status = Status::CheckpointRollback;
                    }
                    Err(Error::Busy) => status = Status::Busy,
                    Err(_) => status = Status::Unavailable,
                }
            }
        }
        // A name is only shown when a signed inventory still vouches for the
        // batch that carried it. Without one there is no way to tell a purged
        // object from a late delivery, so the row reports its status instead.
        let names = if local {
            BTreeMap::new()
        } else {
            snapshot
                .as_ref()
                .map_or_else(BTreeMap::new, |s| observed.retained(&s.inventory.objects))
        };
        if let Some((latest, _)) = names.iter().max_by_key(|(_, time)| *time) {
            host.clone_from(latest);
        }
        Details {
            host,
            names,
            snapshot,
            status,
        }
    }

    fn row(
        &self,
        g: Option<&Group>,
        p: &Public,
        d: Details,
        names: &super::HashMap<String, String>,
        excluded: &HashSet<String>,
    ) -> Result<DeviceRow> {
        let Details {
            host,
            names: observed,
            snapshot,
            status,
        } = d;
        Ok(DeviceRow {
            location: if p == &self.device.public {
                Location::Local
            } else {
                Location::Peer
            },
            fingerprint: p.fingerprint()?,
            writer: p.writer.clone(),
            role: Self::role(g, p),
            host,
            names: observed,
            batches: snapshot.as_ref().map(|s| s.inventory.objects.len()),
            missing: snapshot.as_ref().map(|s| s.missing.len()),
            status,
            alias: names.get(&p.writer).cloned(),
            excluded: excluded.contains(&p.writer),
        })
    }

    pub(super) fn rows(&self, g: Option<&Group>) -> Result<Vec<DeviceRow>> {
        let names = self.store.names(self.key)?;
        let excluded = self.excluded()?;
        let mut allowance = Allowance::new();
        let mut rows = Vec::new();
        for p in self.devices(g) {
            let details = self.details(g, p, &mut allowance);
            rows.push(self.row(g, p, details, &names, &excluded)?);
        }
        Ok(rows)
    }

    // Keep membership and visibility changes independent of peer-supplied names.
    fn lookup<'a>(
        &'a self,
        g: Option<&'a Group>,
        selector: Option<&str>,
        allowance: &mut Allowance,
    ) -> Result<(&'a Public, Details)> {
        match self.resolve(g, selector) {
            Ok(p) => Ok((p, self.details(g, p, allowance))),
            Err(Error::Exchange("unknown device")) => {
                let name = selector.ok_or(BAD)?;
                let mut found = None;
                for p in self.devices(g) {
                    let d = self.details(g, p, allowance);
                    if name != "-"
                        && (name == d.host || d.names.contains_key(name))
                        && found.replace((p, d)).is_some()
                    {
                        return Err(Error::Exchange("ambiguous hostname, use a fingerprint"));
                    }
                }
                found.ok_or(Error::Exchange("unknown device"))
            }
            Err(e) => Err(e),
        }
    }

    pub(super) fn detail(&self, g: Option<&Group>, selector: Option<&str>) -> Result<DeviceDetail> {
        let mut allowance = Allowance::new();
        let (p, d) = self.lookup(g, selector, &mut allowance)?;
        let checkpoint = d.snapshot.as_ref().map(|s| CheckpointDetail {
            sequence: s.inventory.sequence,
            issued: s.inventory.issued,
            batches: s.inventory.objects.len(),
            missing: s.missing.len(),
            older_membership: g.is_some_and(|g| s.inventory.revision < g.roster.revision()),
        });
        let names = self.store.names(self.key)?;
        let excluded = self.excluded()?;
        Ok(DeviceDetail {
            row: self.row(g, p, d, &names, &excluded)?,
            checkpoint,
        })
    }

    pub(super) fn files(&self, g: &Group, selector: Option<&str>) -> Result<Vec<DeviceFiles>> {
        let mut allowance = Allowance::new();
        if selector.is_some() {
            let (p, d) = self.lookup(Some(g), selector, &mut allowance)?;
            return Ok(vec![Self::device_files(&g.roster, p, d)?]);
        }
        let mut out = Vec::new();
        for p in self.devices(Some(g)) {
            let details = self.details(Some(g), p, &mut allowance);
            out.push(Self::device_files(&g.roster, p, details)?);
        }
        Ok(out)
    }

    fn device_files(r: &Roster, p: &Public, d: Details) -> Result<DeviceFiles> {
        let Details {
            host,
            snapshot,
            status,
            ..
        } = d;
        let checkpoint = snapshot
            .as_ref()
            .map(|_| format!("{}-{}.checkpoint", r.owner, p.writer));
        let batches = snapshot.as_ref().map_or_else(Vec::new, |s| {
            s.inventory
                .objects
                .iter()
                .map(|hash| BatchFile {
                    name: format!("{}-{hash}.batch", r.owner),
                    state: if s.missing.contains(hash) {
                        BatchState::Missing
                    } else if s.unauthenticated.contains(hash) {
                        BatchState::Unauthenticated
                    } else {
                        BatchState::Present
                    },
                })
                .collect()
        });
        Ok(DeviceFiles {
            host,
            fingerprint: p.fingerprint()?,
            writer: p.writer.clone(),
            status,
            checkpoint,
            batches,
        })
    }
}
