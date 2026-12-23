use super::{
    BAD, Batch, Error, Group, Public, Result, Roster, Session, Signed, check_pin, decode, digest,
    read, unpack,
};
use std::fmt::Write;

use super::{Deserialize, Serialize, checkpoint::Inventory, encode, open, seal};
use std::collections::{BTreeMap, HashSet};

#[derive(Default, Serialize, Deserialize)]
struct Observations {
    names: BTreeMap<String, i64>,
    seen: HashSet<String>,
}

struct Snapshot {
    inventory: Inventory,
    missing: HashSet<String>,
}

struct Details {
    host: String,
    names: BTreeMap<String, i64>,
    snapshot: Result<Option<Snapshot>>,
    status: &'static str,
}

impl Details {
    fn counts(&self) -> (String, String) {
        match &self.snapshot {
            Ok(Some(s)) => (
                s.inventory.objects.len().to_string(),
                s.missing.len().to_string(),
            ),
            _ => ("-".into(), "-".into()),
        }
    }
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

fn cache_key(p: &Public) -> String {
    format!("observed-hosts-v1-{}", p.writer)
}

impl Session<'_> {
    pub(super) fn progress(&self, group: Option<&Group>) -> Result<String> {
        let Some(g) = group else {
            return Ok("local only".into());
        };
        let role = Self::role(group, &self.device.public);
        let status = if matches!(role, "pending" | "revoked") {
            role.into()
        } else {
            let pending = self.store.end(self.key)?.checked_sub(g.offset).ok_or(BAD)?;
            super::admin::progress(g.automatic, g.last_sync, pending)
        };
        let overview = self.overview(group, true)?;
        self.store.validate(self.id)?;
        Ok(format!("{status}\n{overview}"))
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

    fn snapshot(
        &self,
        r: &Roster,
        p: &Public,
        observations: &mut Observations,
    ) -> Result<Option<Snapshot>> {
        let lock = self.store.local_file("checkpoint-lock", true)?;
        lock.lock()?;
        let Some(inventory) = self.inventory(r, p)? else {
            return Ok(None);
        };
        drop(lock);
        let mut missing = HashSet::new();
        let mut candidates = Vec::new();
        for hash in &inventory.objects {
            check_pin(hash)?;
            let path = self.dir.join(format!("{}-{hash}.batch", r.owner));
            match path.symlink_metadata() {
                Ok(meta) if meta.is_file() => {
                    if p != &self.device.public && !observations.seen.contains(hash) {
                        candidates.push((meta.modified().ok(), hash));
                    }
                }
                Ok(_) => return Err(BAD),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    missing.insert(hash.clone());
                }
                Err(e) => return Err(e.into()),
            }
        }
        // Bound cold-start work. Modification time only orders probes. Signed
        // execution times determine the displayed name even after late delivery.
        let mut changed = false;
        if candidates.len() > 4 {
            candidates.select_nth_unstable_by(4, |a, b| b.cmp(a));
        }
        if !candidates.is_empty()
            && r.members.contains(&self.device.public)
            && r.active(&self.device.public)
        {
            let versions = r.versions(&self.device.public)?;
            for (_, hash) in candidates.into_iter().take(4) {
                if self
                    .observe(r, p, hash, &mut observations.names, &versions)
                    .is_ok()
                {
                    changed |= observations.seen.insert(hash.clone());
                }
            }
        }
        if changed {
            observations.seen.retain(|h| inventory.objects.contains(h));
            let key = cache_key(p);
            let bytes = seal(self.key, key.as_bytes(), &encode(observations)?)?;
            self.store.validate(self.id)?;
            self.store.replace(&key, &bytes)?;
        }
        Ok(Some(Snapshot { inventory, missing }))
    }

    fn details(&self, g: Option<&Group>, p: &Public) -> Details {
        let local = p == &self.device.public;
        let mut host = if local {
            label(&gethostname::gethostname().to_string_lossy())
        } else {
            "-".into()
        };
        let mut observed = Observations::default();
        let mut status = "local only";
        let mut snapshot = Ok(None);
        if let Some(g) = g {
            let r = &g.roster;
            if !r.members.contains(p) || !r.active(p) {
                status = Self::role(Some(g), p);
            } else {
                if !local {
                    let key = cache_key(p);
                    observed = read(&self.store.0.join(&key))
                        .and_then(|b| open(self.key, key.as_bytes(), &b))
                        .and_then(|b| decode(&b))
                        .unwrap_or_default();
                }
                snapshot = self.snapshot(r, p, &mut observed);
                status = match &snapshot {
                    Err(Error::Exchange("previously seen checkpoint missing")) => {
                        "checkpoint missing"
                    }
                    Err(Error::Exchange("checkpoint rollback or conflict")) => {
                        "checkpoint rollback or conflict"
                    }
                    Err(_) => "inventory unavailable",
                    Ok(None) => "no checkpoint",
                    Ok(Some(s)) if !s.missing.is_empty() => "incomplete",
                    Ok(Some(s)) if s.inventory.revision < r.revision() => "older roster",
                    Ok(Some(_)) => "complete",
                };
                if let Some((latest, _)) = observed.names.iter().max_by_key(|(_, time)| *time) {
                    host.clone_from(latest);
                }
            }
        }
        Details {
            host,
            names: observed.names,
            snapshot,
            status,
        }
    }

    pub(super) fn overview(&self, g: Option<&Group>, table: bool) -> Result<String> {
        let names = self.store.names(self.key)?;
        let mut lines = Vec::new();
        if table {
            lines.push(format!(
                "{:<5} {:<18} {:<8} {:<12} {:>7} {:>7}  STATUS",
                "", "HOSTNAME", "ROLE", "ID", "BATCHES", "MISSING"
            ));
        }
        let excluded = self.excluded()?;
        for p in self.devices(g) {
            let role = Self::role(g, p);
            let details = self.details(g, p);
            let (batches, missing) = details.counts();
            let Details { host, status, .. } = details;
            if table {
                let location = if p == &self.device.public {
                    "Local"
                } else {
                    "Peer"
                };
                let alias = names
                    .get(&p.writer)
                    .map_or(String::new(), |n| format!("  alias={n}"));
                let hidden = if excluded.contains(&p.writer) {
                    "  excluded"
                } else {
                    ""
                };
                lines.push(format!("{location:<5} {host:<18} {role:<8} {:.12} {batches:>7} {missing:>7}  {status}{alias}{hidden}",p.fingerprint()?));
            } else {
                lines.push(format!(
                    "{}  host={host}  batches={batches}  missing={missing}  {status}",
                    self.describe(g, p, &names, &excluded)?
                ));
            }
        }
        Ok(lines.join("\n"))
    }

    // Keep membership and visibility changes independent of peer-supplied names.
    fn lookup<'a>(
        &'a self,
        g: Option<&'a Group>,
        selector: Option<&str>,
    ) -> Result<(&'a Public, Details)> {
        match self.resolve(g, selector) {
            Ok(p) => Ok((p, self.details(g, p))),
            Err(Error::Exchange("unknown device")) => {
                let name = selector.ok_or(BAD)?;
                let mut found = None;
                for p in self.devices(g) {
                    let d = self.details(g, p);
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

    pub(super) fn info(&self, g: Option<&Group>, selector: Option<&str>) -> Result<String> {
        let (p, d) = self.lookup(g, selector)?;
        let line = self.describe(g, p, &self.store.names(self.key)?, &self.excluded()?)?;
        let status = if let Some(s) = d.snapshot? {
            let inv = s.inventory;
            let audience = if g.is_some_and(|g| inv.revision < g.roster.revision()) {
                "  older membership"
            } else {
                ""
            };
            format!(
                "checkpoint {}  issued {}  {} batches  {} missing{audience}",
                inv.sequence,
                inv.issued,
                inv.objects.len(),
                s.missing.len()
            )
        } else {
            d.status.to_owned()
        };
        Ok(format!(
            "{line}\nHostname {}\nWriter   {}\nSync     {status}",
            d.host, p.writer
        ))
    }

    pub(super) fn files(&self, g: &Group, selector: Option<&str>) -> Result<String> {
        let mut out = String::new();
        if selector.is_some() {
            let (p, d) = self.lookup(Some(g), selector)?;
            write_files(&mut out, &g.roster, p, d)?;
        } else {
            for p in self.devices(Some(g)) {
                write_files(&mut out, &g.roster, p, self.details(Some(g), p))?;
            }
        }
        Ok(out.trim_end().to_owned())
    }
}

fn write_files(out: &mut String, r: &Roster, p: &Public, d: Details) -> Result<()> {
    writeln!(out, "{}  {}  writer {}", d.host, p.fingerprint()?, p.writer).map_err(|_| BAD)?;
    let Some(s) = d.snapshot? else {
        writeln!(out, "  {}", d.status).map_err(|_| BAD)?;
        return Ok(());
    };
    writeln!(out, "  {}-{}.checkpoint", r.owner, p.writer).map_err(|_| BAD)?;
    for hash in s.inventory.objects {
        let state = if s.missing.contains(&hash) {
            "  missing"
        } else {
            ""
        };
        writeln!(out, "  {}-{hash}.batch{state}", r.owner).map_err(|_| BAD)?;
    }
    Ok(())
}
