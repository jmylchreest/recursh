use super::{
    BAD, Error, Group, HashMap, HashSet, Identity, Key, Operation, Path, Public, Request, Result,
    Roster, Serialize, Session, Signed, Store, decode, encode, fs, kit_read, now, open, pq, read,
    seal,
};

const NAMES: &[u8] = b"recursh-local-aliases-v1";

#[derive(Serialize)]
pub struct Summary {
    pub executions: usize,
    pub imported: usize,
    pub journal_bytes: u64,
    pub recovery: bool,
    pub alias: Option<String>,
    members: usize,
    membership: &'static str,
    automatic: bool,
    pending_bytes: u64,
    last_sync: Option<u64>,
}
impl Summary {
    #[must_use]
    pub fn sharing(&self) -> String {
        if self.members == 0 {
            return self.membership.into();
        }
        format!("{}  {} active", self.membership, self.members)
    }
    #[must_use]
    pub fn progress(&self) -> String {
        if self.members == 0 || matches!(self.membership, "pending" | "revoked") {
            return self.membership.into();
        }
        let mode = if self.automatic {
            "automatic"
        } else {
            "manual"
        };
        let last = self.last_sync.map_or_else(
            || "never".into(),
            |t| format!("{}s ago", now().unwrap_or(t).saturating_sub(t)),
        );
        format!(
            "{mode}  {} bytes pending  last sync {last}",
            self.pending_bytes
        )
    }
}
impl Group {
    pub(super) fn due(&self) -> Result<bool> {
        let t = now()?;
        Ok(self.automatic && self.last_sync.is_none_or(|last| t < last || t - last >= 60))
    }
}
impl Store {
    pub(super) fn names(&self, key: &Key) -> Result<HashMap<String, String>> {
        let path = self.0.join("aliases");
        if !path.try_exists()? {
            return Ok(HashMap::new());
        }
        decode(&open(key, NAMES, &read(&path)?)?)
    }
    /// Return local counters without contacting the exchange.
    /// # Errors
    /// Rejects stale identities or unreadable state.
    pub fn summary(&self, id: &Identity, key: &Key) -> Result<Summary> {
        self.validate(id)?;
        let journal_bytes = self.end(key)?;
        let mut executions = 0;
        self.visit(key, 0, journal_bytes, |_| {
            executions += 1;
            Ok(())
        })?;
        let mut stats = Summary {
            executions,
            imported: self.import_count(key)?,
            journal_bytes,
            recovery: self.0.join("recovery").try_exists()?,
            alias: self.names(key)?.remove(id.writer()),
            members: 0,
            membership: "local only",
            automatic: false,
            pending_bytes: 0,
            last_sync: None,
        };
        if let Some(g) = self.group(key)? {
            let r = g.roster;
            stats.members = r.size();
            stats.membership = match r.members.iter().position(|p| p.writer == id.writer()) {
                None => "pending",
                Some(0) => "owner",
                Some(i) if r.active(&r.members[i]) => "member",
                Some(_) => "revoked",
            };
            stats.automatic = g.automatic;
            stats.last_sync = g.last_sync;
            stats.pending_bytes = journal_bytes.checked_sub(g.offset).ok_or(BAD)?;
        }
        self.validate(id)?;
        Ok(stats)
    }
    /// # Errors
    /// Rejects unreadable membership state.
    pub fn publication_due(&self, key: &Key) -> Result<bool> {
        self.group(key)?.map_or(Ok(false), |g| g.due())
    }
    /// Attempt a due flush after a durable capture.
    /// # Errors
    /// Returns publication errors independently of local capture.
    pub fn opportunistic(&self, id: &Identity, key: &Key, dir: &Path) -> Result<()> {
        if let Some(g) = self.group(key)?
            && g.due()?
        {
            self.exchange(id, key, dir, Operation::Tick)?;
        }
        Ok(())
    }
}
impl Session<'_> {
    pub(super) fn devices<'a>(&'a self, g: Option<&'a Group>) -> Vec<&'a Public> {
        let mut list = vec![&self.device.public];
        if let Some(g) = g {
            list.extend(
                g.roster
                    .members
                    .iter()
                    .filter(|p| **p != self.device.public),
            );
        }
        list
    }
    pub(super) fn resolve<'a>(
        &'a self,
        g: Option<&'a Group>,
        selector: Option<&str>,
    ) -> Result<&'a Public> {
        let Some(value) = selector else {
            return Ok(&self.device.public);
        };
        let names = self.store.names(self.key)?;
        let mut found = None;
        for p in self.devices(g) {
            if names.get(&p.writer).is_some_and(|n| n == value)
                || (value.len() >= 8 && p.fingerprint()?.starts_with(value))
            {
                if found.is_some() {
                    return Err(Error::Exchange("ambiguous device"));
                }
                found = Some(p);
            }
        }
        found.ok_or(Error::Exchange("unknown device"))
    }
    pub(super) fn excluded(&self) -> Result<HashSet<String>> {
        let path = self.store.0.join("excluded");
        if !path.try_exists()? {
            return Ok(HashSet::new());
        }
        decode(&open(self.key, b"excluded-v1", &read(&path)?)?)
    }
    pub(super) fn visibility(&self, g: &Group, pin: &str, visible: bool) -> Result<String> {
        let p = self.resolve(Some(g), Some(pin))?;
        if p == &self.device.public || !g.roster.active(p) {
            return Err(Error::Exchange("select an active peer"));
        }
        let mut hidden = self.excluded()?;
        if visible {
            hidden.remove(&p.writer);
        } else {
            hidden.insert(p.writer.clone());
        }
        let _lock = self.store.exclusive()?;
        self.store.validate(self.id)?;
        self.store.replace(
            "excluded",
            &seal(self.key, b"excluded-v1", &encode(&hidden)?)?,
        )?;
        let mut next = self.id.clone();
        next.generation = next.generation.checked_add(1).ok_or(BAD)?;
        self.store.save(&next)?;
        Ok(if visible {
            "Included in search"
        } else {
            "Excluded from search"
        }
        .into())
    }
    pub(super) fn role(g: Option<&Group>, p: &Public) -> &'static str {
        match g {
            None => "local",
            Some(group) if !group.roster.members.contains(p) => "pending",
            Some(group) if !group.roster.active(p) => "revoked",
            Some(group) if p == &group.roster.members[0] => "owner",
            _ => "member",
        }
    }
    pub(super) fn describe(
        &self,
        g: Option<&Group>,
        p: &Public,
        names: &HashMap<String, String>,
    ) -> Result<String> {
        let role = Self::role(g, p);
        let location = if p == &self.device.public {
            "Local"
        } else {
            "Peer"
        };
        let name = names.get(&p.writer).map_or("-", String::as_str);
        let suffix = if self.excluded()?.contains(&p.writer) {
            "  excluded"
        } else {
            ""
        };
        Ok(format!(
            "{location} {}  {role:<8}  {name}{suffix}",
            p.fingerprint()?
        ))
    }
    pub(super) fn list(&self, g: Option<&Group>) -> Result<String> {
        let names = self.store.names(self.key)?;
        let lines = self
            .devices(g)
            .into_iter()
            .map(|p| self.describe(g, p, &names))
            .collect::<Result<Vec<_>>>()?;
        Ok(lines.join("\n"))
    }
    pub(super) fn info(&self, g: Option<&Group>, selector: Option<&str>) -> Result<String> {
        let p = self.lookup(g, selector)?;
        let host = self.details(g, p)?.host;
        let line = self.describe(g, p, &self.store.names(self.key)?)?;
        let status = if let Some(group) = g {
            let lock = self.store.local_file("checkpoint-lock", true)?;
            lock.try_lock().map_err(|_| Error::Busy)?;
            self.report(&group.roster, p)?
        } else {
            "local only".into()
        };
        Ok(format!(
            "{line}\nHostname {host}\nWriter   {}\nSync     {status}",
            p.writer
        ))
    }
    pub(super) fn rename(
        &self,
        g: Option<&Group>,
        selector: Option<&str>,
        name: &str,
    ) -> Result<String> {
        let p = self.resolve(g, selector)?;
        let mut names = self.store.names(self.key)?;
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            || names.iter().any(|(w, n)| w != &p.writer && n == name)
            || (name.len() >= 8 && name.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(Error::Exchange(
                "choose a unique short name using letters, digits, dot, dash or underscore",
            ));
        }
        names.insert(p.writer.clone(), name.into());
        self.store
            .replace("aliases", &seal(self.key, NAMES, &encode(&names)?)?)?;
        self.info(g, Some(name))
    }
    pub(super) fn pending(&self, g: &Group) -> Result<String> {
        let r = Roster::latest(&self.dir, &g.roster.owner, Some(&g.roster))?;
        if r.members[0] != self.device.public {
            return Err(Error::Exchange("only the owner can review requests"));
        }
        let hash = r.hash()?;
        let suffix = format!("-{hash}.request");
        let mut lines = vec![];
        let t = now()?;
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(pin) = name.to_str().and_then(|s| s.strip_suffix(&suffix)) else {
                continue;
            };
            let request: Signed<Request> = decode(&read(&entry.path())?)?;
            let q = &request.body;
            request.verify(&q.member)?;
            if q.member.fingerprint()? != pin || q.roster != hash || q.expires > t + 86400 {
                return Err(BAD);
            }
            if q.expires >= t {
                lines.push(format!("{pin}  expires in {}s", q.expires - t));
            }
        }
        lines.sort();
        if lines.is_empty() {
            return Ok("No pending requests".into());
        }
        Ok(lines.join("\n"))
    }
    pub(super) fn check_key(&self, path: &Path) -> Result<String> {
        let kit = kit_read(path)?;
        let key = kit.secret.parse::<pq::Identity>().map_err(|_| BAD)?;
        if kit.device != self.device.public
            || key.to_public().to_string() != self.recovery_recipient()?.to_string()
        {
            return Err(BAD);
        }
        Ok("Recovery key matches this installation".into())
    }
}
