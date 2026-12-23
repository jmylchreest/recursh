use super::{
    BAD, Batch, Error, Group, Public, Result, Roster, Session, Signed, check_pin, decode, digest,
    read, unpack,
};
use std::fmt::Write;

#[derive(Default)]
pub(super) struct Details {
    pub host: String,
    batches: usize,
    missing: usize,
    status: &'static str,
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

impl Session<'_> {
    pub(super) fn progress(&self, group: Option<&Group>) -> Result<String> {
        let mut message = self.store.summary(self.id, self.key)?.progress();
        if let Some(g) = group {
            message.push('\n');
            message.push_str(&self.overview(Some(g), true)?);
        }
        Ok(message)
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

    // Hostnames stay inside encrypted history. Inspect one recently delivered
    // batch instead of opening the entire journal on every status request.
    fn observed_host(&self, r: &Roster, p: &Public, hash: &str) -> Result<String> {
        let bytes = read(&self.dir.join(format!("{}-{hash}.batch", r.owner)))?;
        if digest(&bytes) != hash {
            return Err(BAD);
        }
        let signed: Signed<Batch> = decode(&bytes)?;
        let versions = r.versions(&self.device.public)?;
        let count = *versions.get(&signed.body.roster).ok_or(BAD)?;
        if !r.members[..count].contains(p) {
            return Err(BAD);
        }
        let events = unpack(&signed, p, &self.device.recipient)?;
        let latest = events.iter().max_by_key(|e| e.start_us).ok_or(BAD)?;
        Ok(label(latest.view().hostname()))
    }

    pub(super) fn details(&self, g: Option<&Group>, p: &Public) -> Result<Details> {
        let local = p == &self.device.public;
        let mut d = Details {
            host: if local {
                label(&gethostname::gethostname().to_string_lossy())
            } else {
                "-".into()
            },
            status: "local only",
            ..Details::default()
        };
        let Some(g) = g else { return Ok(d) };
        let r = &g.roster;
        if !r.members.contains(p) || !r.active(p) {
            d.status = Self::role(Some(g), p);
            return Ok(d);
        }
        let lock = self.store.local_file("checkpoint-lock", true)?;
        lock.lock()?;
        let Some(inv) = self.inventory(r, p)? else {
            d.status = "no checkpoint";
            return Ok(d);
        };
        drop(lock);
        d.batches = inv.objects.len();
        d.missing = self.missing(r, &inv)?;
        d.status = if d.missing > 0 {
            "incomplete"
        } else if inv.revision < r.revision() {
            "older roster"
        } else {
            "complete"
        };
        if !local
            && let Some(hash) = inv
                .objects
                .iter()
                .filter_map(|hash| {
                    let time = self
                        .dir
                        .join(format!("{}-{hash}.batch", r.owner))
                        .symlink_metadata()
                        .ok()?
                        .modified()
                        .ok()?;
                    Some((time, hash))
                })
                .max()
                .map(|(_, hash)| hash)
            && let Ok(host) = self.observed_host(r, p, hash)
        {
            d.host = host;
        }
        Ok(d)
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
            let Details {
                host,
                batches,
                missing,
                status,
            } = self.details(g, p).unwrap_or_else(|_| Details {
                host: "-".into(),
                status: "unavailable",
                ..Details::default()
            });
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
                    self.describe(g, p, &names)?
                ));
            }
        }
        Ok(lines.join("\n"))
    }

    // Keep membership and visibility changes independent of peer-supplied names.
    pub(super) fn lookup<'a>(
        &'a self,
        g: Option<&'a Group>,
        selector: Option<&str>,
    ) -> Result<&'a Public> {
        match self.resolve(g, selector) {
            Err(Error::Exchange("unknown device")) if selector.is_some_and(|v| v != "-") => {
                let mut found = None;
                for p in self.devices(g) {
                    if let Ok(d) = self.details(g, p)
                        && Some(d.host.as_str()) == selector
                        && found.replace(p).is_some()
                    {
                        return Err(Error::Exchange("ambiguous hostname, use a fingerprint"));
                    }
                }
                found.ok_or(Error::Exchange("unknown device"))
            }
            other => other,
        }
    }

    pub(super) fn files(&self, g: &Group, selector: Option<&str>) -> Result<String> {
        let devices = if selector.is_some() {
            vec![self.lookup(Some(g), selector)?]
        } else {
            self.devices(Some(g))
        };
        let r = &g.roster;
        let mut out = String::new();
        for p in devices {
            let d = self.details(Some(g), p)?;
            writeln!(out, "{}  {}  writer {}", d.host, p.fingerprint()?, p.writer)
                .map_err(|_| BAD)?;
            if !r.members.contains(p) || !r.active(p) {
                continue;
            }
            let lock = self.store.local_file("checkpoint-lock", true)?;
            lock.lock()?;
            let Some(inv) = self.inventory(r, p)? else {
                out.push_str("  no checkpoint\n");
                continue;
            };
            writeln!(out, "  {}-{}.checkpoint", r.owner, p.writer).map_err(|_| BAD)?;
            for hash in inv.objects {
                check_pin(&hash)?;
                let name = format!("{}-{hash}.batch", r.owner);
                let state = if self.dir.join(&name).try_exists()? {
                    ""
                } else {
                    "  missing"
                };
                writeln!(out, "  {name}{state}").map_err(|_| BAD)?;
            }
        }
        Ok(out.trim_end().to_owned())
    }
}
