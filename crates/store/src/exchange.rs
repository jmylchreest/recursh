//! Opt-in directory exchange. Only signed public documents and sealed batches
//! cross the boundary. The trust anchor and publication cursor stay local.
use super::{Checkpoint, Error, Event, History, Identity, Key, Result, Store, open, random, seal};
mod admin;
mod checkpoint;
mod compact;
mod devices;
pub use admin::{Summary, SyncState};
pub use devices::{
    BatchFile, BatchState, CheckpointDetail, DeviceDetail, DeviceFiles, DeviceRow, Location,
    Progress, Role, Status,
};
mod maintenance;
mod snapshot;
use age::{pq, secrecy::ExposeSecret};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

#[derive(Clone, Copy)]
struct BatchLimits {
    rows: usize,
    bytes: usize,
}

// Bound the amount a purge or audience change must rewrite per object.
const SYNC_LIMITS: BatchLimits = BatchLimits {
    rows: 1024,
    bytes: 320 * 1024,
};

const MAX_OBJECT: u64 = 32 * 1024 * 1024;
const BAD: Error = Error::Exchange("invalid or unauthenticated exchange object");
const MISSING: Error = Error::Exchange("no trusted group, use devices create or devices join");
const LIMIT: Error = Error::Exchange("exchange object exceeds the size limit");
const SECRET: &[u8] = b"recursh-device-v1";
const GROUP: &[u8] = b"recursh-membership-v1";
const RESTORED: &[u8] = b"recursh-restored-v1";

fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| BAD)?
        .as_secs())
}
fn encode<T: Serialize + ?Sized>(v: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(v).map_err(|_| BAD)
}
fn decode<T: DeserializeOwned>(v: &[u8]) -> Result<T> {
    serde_json::from_slice(v).map_err(|_| BAD)
}
fn digest(v: &[u8]) -> String {
    hex::encode(Sha256::digest(v))
}
fn regular(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(BAD);
    }
    Ok(file)
}
fn read(path: &Path) -> Result<Vec<u8>> {
    let file = regular(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_OBJECT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_OBJECT {
        return Err(LIMIT);
    }
    Ok(bytes)
}
fn publish(path: &Path, data: &[u8]) -> Result<()> {
    if data.len() as u64 > MAX_OBJECT {
        return Err(LIMIT);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    if let Err(e) = tmp.persist_noclobber(path)
        && (e.error.kind() != std::io::ErrorKind::AlreadyExists || read(path)? != data)
    {
        return Err(e.error.into());
    }
    File::open(parent)?.sync_all()?;
    Ok(())
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
struct Public {
    writer: String,
    signing: [u8; 32],
    recipient: String,
}
impl Public {
    fn fingerprint(&self) -> Result<String> {
        Ok(digest(&encode(self)?))
    }
    fn recipient(&self) -> Result<pq::Recipient> {
        self.recipient.parse().map_err(|_| BAD)
    }
    fn verify(&self, message: &[u8], signature: &[u8]) -> Result<()> {
        VerifyingKey::from_bytes(&self.signing)
            .map_err(|_| BAD)?
            .verify_strict(message, &Signature::from_slice(signature).map_err(|_| BAD)?)
            .map_err(|_| BAD)
    }
}

struct Device {
    signing: SigningKey,
    recipient: pq::Identity,
    public: Public,
}
impl Device {
    fn new(writer: &str, signing: SigningKey, recipient: pq::Identity) -> Self {
        let public = Public {
            writer: writer.into(),
            signing: signing.verifying_key().to_bytes(),
            recipient: recipient.to_public().to_string(),
        };
        Self {
            signing,
            recipient,
            public,
        }
    }
    fn save(&self, store: &Store, key: &Key) -> Result<()> {
        let mut raw = Zeroizing::new(self.signing.to_bytes().to_vec());
        raw.extend_from_slice(self.recipient.to_string().expose_secret().as_bytes());
        store.replace("device", &seal(key, SECRET, &raw)?)
    }
    fn load(store: &Store, id: &Identity, key: &Key) -> Result<Self> {
        let raw = open(key, SECRET, &read(&store.0.join("device"))?)?;
        let (seed, secret) = raw.split_at_checked(32).ok_or(BAD)?;
        Ok(Self::new(
            id.writer(),
            SigningKey::from_bytes(seed.try_into().map_err(|_| BAD)?),
            std::str::from_utf8(secret)
                .map_err(|_| BAD)?
                .parse()
                .map_err(|_| BAD)?,
        ))
    }
    fn sign<T: Serialize>(&self, body: T) -> Result<Signed<T>> {
        let signature = hex::encode(self.signing.sign(&encode(&body)?).to_bytes());
        Ok(Signed { body, signature })
    }
}
#[derive(Serialize, Deserialize)]
struct Signed<T> {
    body: T,
    signature: String,
}
impl<T: Serialize> Signed<T> {
    fn verify(&self, signer: &Public) -> Result<()> {
        signer.verify(
            &encode(&self.body)?,
            &hex::decode(&self.signature).map_err(|_| BAD)?,
        )
    }
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Serialize, Deserialize, Clone)]
struct Roster {
    owner: String,
    members: Vec<Public>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    removed: Vec<(usize, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    extra_owners: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recovery_owner: Option<[u8; 32]>,
    #[serde(default, skip_serializing_if = "is_zero")]
    meta_rev: usize,
}
impl Roster {
    const fn revision(&self) -> usize {
        self.members.len() + self.removed.len() + self.meta_rev
    }
    fn active(&self, p: &Public) -> bool {
        !self.removed.iter().any(|(_, writer)| writer == &p.writer)
    }
    fn is_owner(&self, p: &Public) -> bool {
        if !self.active(p) {
            return false;
        }
        if self.members.first().is_some_and(|m| m == p) {
            return true;
        }
        p.fingerprint()
            .is_ok_and(|fp| self.extra_owners.iter().any(|o| o == &fp))
    }
    fn verify_signed(&self, signed: &Signed<Self>, previous: Option<&Self>) -> Result<()> {
        let authority = previous.unwrap_or(self);
        for member in &authority.members {
            if authority.is_owner(member) && signed.verify(member).is_ok() {
                return Ok(());
            }
        }
        if let Some(recovery_pk) = authority.recovery_owner
            && let Ok(key) = VerifyingKey::from_bytes(&recovery_pk)
            && let Ok(sig_bytes) = hex::decode(&signed.signature)
            && let Ok(sig) = Signature::from_slice(&sig_bytes)
            && key.verify_strict(&encode(&signed.body)?, &sig).is_ok()
        {
            return Ok(());
        }
        Err(BAD)
    }
    const fn size(&self) -> usize {
        self.members.len() - self.removed.len()
    }

    fn validate(&self) -> Result<()> {
        if self.members.is_empty() || self.members[0].fingerprint()? != self.owner {
            return Err(BAD);
        }
        let mut last = 0;
        let mut seen = HashSet::new();
        for (count, writer) in &self.removed {
            if *count < last
                || !seen.insert(writer)
                || !self
                    .members
                    .get(1..*count)
                    .is_some_and(|m| m.iter().any(|p| &p.writer == writer))
            {
                return Err(BAD);
            }
            last = *count;
        }
        let mut writers = HashSet::new();
        let mut signing = HashSet::new();
        let mut recipients = HashSet::new();
        let mut fingerprints = HashSet::new();
        for p in &self.members {
            if p.writer.len() != 32
                || !p.writer.bytes().all(|b| b.is_ascii_hexdigit())
                || !writers.insert(&p.writer)
                || !signing.insert(p.signing)
                || !recipients.insert(&p.recipient)
            {
                return Err(BAD);
            }
            fingerprints.insert(p.fingerprint()?);
            p.recipient()?;
        }
        let mut seen_owners = HashSet::new();
        for fp in &self.extra_owners {
            if fp.len() != 64
                || !fp.bytes().all(|b| b.is_ascii_hexdigit())
                || !seen_owners.insert(fp)
                || !fingerprints.contains(fp)
            {
                return Err(BAD);
            }
        }
        Ok(())
    }
    fn hash(&self) -> Result<String> {
        Ok(digest(&encode(self)?))
    }
    // Every accepted roster is a prefix. Hash each member once, closing the
    // JSON array on a cloned digest to preserve existing signed batch IDs.
    fn versions(&self, device: &Public) -> Result<HashMap<String, usize>> {
        let joined = self
            .members
            .iter()
            .position(|p| p == device)
            .ok_or(MISSING)?;
        let empty = encode(&Self {
            owner: self.owner.clone(),
            members: Vec::new(),
            removed: vec![],
            extra_owners: vec![],
            recovery_owner: None,
            meta_rev: 0,
        })?;
        let mut prefix = Sha256::new();
        prefix.update(empty.strip_suffix(b"]}").ok_or(BAD)?);
        let mut versions = HashMap::new();
        let mut removed = 0;
        for (i, member) in self.members.iter().enumerate() {
            if i > 0 {
                prefix.update(b",");
            }
            prefix.update(encode(member)?);
            loop {
                if i >= joined {
                    let mut hash = prefix.clone();
                    hash.update(b"]");
                    if removed > 0 {
                        hash.update(br#","removed":"#);
                        hash.update(encode(&self.removed[..removed])?);
                    }
                    versions.insert(hex::encode(hash.chain_update(b"}").finalize()), i + 1);
                }
                if self
                    .removed
                    .get(removed)
                    .is_none_or(|(count, _)| *count != i + 1)
                {
                    break;
                }
                removed += 1;
            }
        }
        Ok(versions)
    }
    fn path(&self, dir: &Path) -> PathBuf {
        dir.join(format!("{}-{}.roster", self.owner, self.revision()))
    }
    fn publish(&self, dir: &Path, device: &Device) -> Result<()> {
        self.validate()?;
        publish(&self.path(dir), &encode(&device.sign(self)?)?)
    }
    fn latest(dir: &Path, owner: &str, pinned: Option<&Self>) -> Result<Self> {
        check_pin(owner)?;
        let mut current = pinned.cloned();
        if let Some(old) = &current {
            let signed: Signed<Self> = decode(&read(&old.path(dir))?)?;
            old.verify_signed(&signed, None)?;
            if signed.body.hash()? != old.hash()? {
                return Err(BAD);
            }
        }
        loop {
            let count = current.as_ref().map_or(1, |r| r.revision() + 1);
            let path = dir.join(format!("{owner}-{count}.roster"));
            if !path.try_exists()? {
                break;
            }
            let signed: Signed<Self> = decode(&read(&path)?)?;
            let r = &signed.body;
            if r.owner != owner
                || r.members.is_empty()
                || r.revision() != count
                || current.as_ref().is_some_and(|old| {
                    !r.members.starts_with(&old.members)
                        || !r.removed.starts_with(&old.removed)
                        || r.meta_rev < old.meta_rev
                        || r.removed
                            .get(old.removed.len())
                            .is_some_and(|(n, _)| *n != old.members.len())
                })
            {
                return Err(BAD);
            }
            if r.members[0].fingerprint()? != owner {
                return Err(BAD);
            }
            r.verify_signed(&signed, current.as_ref())?;
            r.validate()?;
            current = Some(signed.body);
        }
        current.ok_or(MISSING)
    }
}
fn check_pin(pin: &str) -> Result<()> {
    if pin.len() != 64 || !pin.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(Error::Exchange(
            "compare full device fingerprints on both screens",
        ));
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Request {
    roster: String,
    member: Public,
    expires: u64,
    nonce: String,
}
#[derive(Serialize, Deserialize)]
struct Group {
    roster: Roster,
    offset: u64,
    #[serde(default)]
    automatic: bool,
    #[serde(default)]
    last_sync: Option<u64>,
    #[serde(default)]
    last_compact_scan: Option<u64>,
}
#[derive(Serialize, Deserialize)]
struct Batch {
    recovery: Option<String>,
    roster: String,
    writer: String,
    ciphertext: String,
}
#[derive(Serialize, Deserialize)]
struct Kit {
    device: Public,
    secret: String,
}
impl Drop for Kit {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.secret);
    }
}

/// What an operation produced. Listings stay typed so a renderer decides the
/// columns, the line format and any machine format.
#[derive(Debug)]
pub enum Output {
    Text(String),
    Devices(Vec<DeviceRow>),
    Detail(DeviceDetail),
    Files(Vec<DeviceFiles>),
    Progress(Progress),
}

pub enum Operation {
    Devices,
    Files(Option<String>),
    Pairing,
    CreateGroup,
    Join(String),
    Approve(String),
    Info(Option<String>),
    Rename(Option<String>, String),
    Pending,
    Revoke(String),
    Visibility(String, bool),
    Progress,
    Automatic(bool),
    Tick,
    Purge(String, bool),
    CheckKey(PathBuf),
    Sync,
    Compact { dry_run: bool },
    Create(PathBuf),
    Backup(PathBuf),
    Verify(PathBuf, PathBuf),
    Restore(PathBuf, PathBuf),
    Reconcile(PathBuf, Option<PathBuf>),
}

impl Store {
    /// Provision signing and decryption identities on the first unlocked use.
    /// # Errors
    /// Rejects stale credentials or damaged private state.
    pub fn provision(&self, id: &Identity, key: &Key) -> Result<()> {
        let _lock = self.exclusive()?;
        self.validate(id)?;
        self.end(key)?;
        if self.0.join("device").try_exists()? {
            Device::load(self, id, key)?;
        } else {
            if self.0.join("group").try_exists()? {
                return Err(BAD);
            }
            Device::new(
                id.writer(),
                SigningKey::from_bytes(&random()?),
                pq::Identity::generate(),
            )
            .save(self, key)?;
        }
        Ok(())
    }
    /// Whether the pinned group includes this installation as an active member.
    /// # Errors
    /// Rejects unreadable local membership state.
    pub fn enrolled(&self, id: &Identity, key: &Key) -> Result<bool> {
        self.validate(id)?;
        Ok(self.group(key)?.is_some_and(|g| {
            g.roster
                .members
                .iter()
                .any(|p| p.writer == id.writer() && g.roster.active(p))
        }))
    }
    /// Resolve a local alias or fingerprint against pinned device identities.
    /// # Errors
    /// Rejects unknown and ambiguous devices.
    pub fn writer_for(&self, id: &Identity, key: &Key, name: &str) -> Result<String> {
        self.validate(id)?;
        let session = Session {
            store: self,
            id,
            key,
            device: Device::load(self, id, key)?,
            dir: PathBuf::new(),
        };
        Ok(session
            .resolve(self.group(key)?.as_ref(), Some(name))?
            .writer
            .clone())
    }
    fn group(&self, key: &Key) -> Result<Option<Group>> {
        let path = self.0.join("group");
        if !path.try_exists()? {
            return Ok(None);
        }
        Ok(Some(decode(&open(key, GROUP, &read(&path)?)?)?))
    }
    fn save_group(&self, key: &Key, group: &Group) -> Result<()> {
        let data = seal(key, GROUP, &encode(group)?)?;
        if data.len() as u64 > MAX_OBJECT {
            return Err(LIMIT);
        }
        self.replace("group", &data)
    }
}

fn batch(
    device: &Device,
    roster: String,
    events: &[Event],
    recipients: &[pq::Recipient],
    recovery: Option<&pq::Recipient>,
) -> Result<Vec<u8>> {
    let encryptor = age::Encryptor::with_recipients(
        recipients
            .iter()
            .chain(recovery)
            .map(|r| r as &dyn age::Recipient),
    )
    .map_err(|_| BAD)?;
    let mut ciphertext = Vec::new();
    let mut stream = encryptor.wrap_output(&mut ciphertext)?;
    serde_json::to_writer(&mut stream, events).map_err(|_| BAD)?;
    stream.finish()?;
    let signed = device.sign(Batch {
        recovery: recovery.map(|r| digest(r.to_string().as_bytes())),
        roster,
        writer: device.public.writer.clone(),
        ciphertext: hex::encode(ciphertext),
    })?;
    encode(&signed)
}

fn unpack(signed: &Signed<Batch>, sender: &Public, recipient: &pq::Identity) -> Result<Vec<Event>> {
    signed.verify(sender)?;
    if signed.body.writer != sender.writer {
        return Err(BAD);
    }
    let encrypted = hex::decode(&signed.body.ciphertext).map_err(|_| BAD)?;
    let data = Zeroizing::new(age::decrypt(recipient, &encrypted).map_err(|_| BAD)?);
    let events: Vec<Event> = decode(&data)?;
    for e in &events {
        if e.writer != sender.writer
            || e.id.len() != 32
            || !e.id.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(BAD);
        }
        e.screen()?;
    }
    Ok(events)
}

fn private_destination(file: &Path, dir: &Path, state: &Path) -> Result<()> {
    let parent = file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()?;
    if parent.starts_with(dir) || parent.starts_with(state) || file.try_exists()? {
        return Err(Error::Exchange(
            "choose a new offline file outside Recursh state and exchange directories",
        ));
    }
    Ok(())
}
fn kit_read(file: &Path) -> Result<Kit> {
    if file.symlink_metadata()?.permissions().mode() & 0o077 != 0 {
        return Err(Error::Exchange("recovery key must be private (chmod 600)"));
    }
    let bytes = Zeroizing::new(read(file)?);
    decode(&bytes)
}

#[derive(Default)]
pub(super) struct SharedView {
    roster: String,
    sources: HashMap<String, HashSet<String>>,
    purged: HashSet<(String, String)>,
    seen: HashMap<String, (u64, i64, i64)>,
}

pub(super) struct Session<'a> {
    store: &'a Store,
    id: &'a Identity,
    key: &'a Key,
    dir: PathBuf,
    device: Device,
}
impl Session<'_> {
    fn cursor(&self, roster: Roster) -> Result<Group> {
        Ok(Group {
            roster,
            offset: self.store.end(self.key)?,
            automatic: self.store.group(self.key)?.is_none_or(|g| g.automatic),
            last_sync: None,
            last_compact_scan: None,
        })
    }
    fn commit(&self, group: &Group) -> Result<()> {
        self.store.validate(self.id)?;
        self.store.save_group(self.key, group)
    }
    fn invite(&self, owner: &str, previous: Option<&Group>) -> Result<String> {
        if let Some(g) = previous
            && (g.roster.owner != owner || g.roster.members.contains(&self.device.public))
        {
            return Err(Error::Changed);
        }
        let roster = Roster::latest(&self.dir, owner, previous.map(|g| &g.roster))?;
        if roster.members.contains(&self.device.public) {
            return Err(Error::Exchange("already approved, run sync"));
        }
        let request = Request {
            roster: roster.hash()?,
            member: self.device.public.clone(),
            expires: now()? + 86400,
            nonce: super::identifier()?,
        };
        let pin = self.device.public.fingerprint()?;
        let path = self.dir.join(format!("{pin}-{}.request", request.roster));
        let signed = self.device.sign(request)?;
        let group = self.cursor(roster)?;
        self.commit(&group)?;
        let data = encode(&signed)?;
        if path.try_exists()? {
            let old: Signed<Request> = decode(&read(&path)?)?;
            old.verify(&self.device.public)?;
            if old.body.expires < now()? {
                fs::remove_file(&path)?;
            }
        }
        if !path.try_exists()? {
            publish(&path, &data)?;
        }
        Ok(format!(
            "Compare this fingerprint on the owner before pairing: {pin}"
        ))
    }
    fn pair(&self, pin: &str, group: &Group) -> Result<Vec<DeviceRow>> {
        check_pin(pin)?;
        let mut roster = Roster::latest(&self.dir, &group.roster.owner, Some(&group.roster))?;
        if !roster.is_owner(&self.device.public) {
            return Err(Error::Exchange("only an owner may approve devices"));
        }
        let hash = roster.hash()?;
        let req: Signed<Request> = decode(&read(&self.dir.join(format!("{pin}-{hash}.request")))?)?;
        let request = &req.body;
        req.verify(&request.member)?;
        if request.member.fingerprint()? != pin
            || request.roster != hash
            || request.expires < now()?
            || request.expires > now()? + 86400
        {
            return Err(BAD);
        }
        roster.members.push(request.member.clone());
        let next = self.cursor(roster)?;
        self.store.validate(self.id)?;
        next.roster.publish(&self.dir, &self.device)?;
        self.commit(&next)?;
        self.rows(Some(&next))
    }

    fn create_group(&self) -> Result<Vec<DeviceRow>> {
        let owner = self.device.public.fingerprint()?;
        let roster = Roster {
            owner,
            members: vec![self.device.public.clone()],
            removed: vec![],
            extra_owners: vec![],
            recovery_owner: None,
            meta_rev: 0,
        };
        let next = self.cursor(roster)?;
        next.roster.publish(&self.dir, &self.device)?;
        self.commit(&next)?;
        self.rows(Some(&next))
    }

    fn sync(&self, mut group: Group, limits: BatchLimits) -> Result<(String, usize)> {
        let roster = Roster::latest(&self.dir, &group.roster.owner, Some(&group.roster))?;
        if !roster.members.contains(&self.device.public) {
            return Err(Error::Exchange("waiting for owner approval"));
        }
        if !roster.active(&self.device.public) {
            group.roster = roster;
            group.automatic = false;
            self.commit(&group)?;
            return Err(Error::Exchange("membership revoked"));
        }
        if roster.removed.len() > group.roster.removed.len() {
            self.reseal(&roster, None)?;
        }
        if roster.members.len() != group.roster.members.len() {
            // A wider audience must never receive an earlier unpublished backlog.
            group = self.cursor(roster)?;
            self.commit(&group)?;
            return Ok((
                "Membership updated. Only future executions will be shared.".into(),
                0,
            ));
        }
        group.roster = roster.clone();
        group.last_sync = Some(now()?);
        let end = self.store.end(self.key)?;
        let recipients = roster
            .members
            .iter()
            .filter(|p| roster.active(p))
            .map(Public::recipient)
            .collect::<Result<Vec<_>>>()?;
        let hash = roster.hash()?;
        let recovery = if self.store.0.join("recovery").try_exists()? {
            Some(self.recovery_recipient()?)
        } else {
            None
        };
        let mut published = vec![];
        let mut count = 0;
        self.chunks(group.offset, end, limits, |chunk| {
            count += chunk.len();
            let data = batch(
                &self.device,
                hash.clone(),
                chunk,
                &recipients,
                recovery.as_ref(),
            )?;
            published.push(digest(&data));
            self.store.validate(self.id)?;
            publish(
                &self
                    .dir
                    .join(format!("{}-{}.batch", roster.owner, digest(&data))),
                &data,
            )?;
            Ok(())
        })?;
        let objects = self.checkpoint(&roster, &HashSet::new(), &published)?;
        group.offset = end;
        self.commit(&group)?;
        if count == 0 {
            return Ok(("No new local executions".into(), objects));
        }
        Ok((
            format!(
                "Published {} executions for {} devices",
                count,
                recipients.len()
            ),
            objects,
        ))
    }

    pub(super) fn include(&self, history: &mut History, previous: &mut SharedView) -> Result<bool> {
        // Keep a local reader on one inventory through its last batch read.
        let view = self.store.local_file("compaction-view", true)?;
        view.lock_shared()?;
        let group = self.store.group(self.key)?.ok_or(MISSING)?;
        let roster = Roster::latest(&self.dir, &group.roster.owner, Some(&group.roster))?;
        if !roster.active(&self.device.public) {
            return Err(Error::Exchange("membership revoked"));
        }
        let excluded = self.excluded()?;
        let sources = self.verified_sources(&roster, &excluded)?;
        let purged = self.purged(&roster)?;
        let fingerprint = roster.hash()?;
        // A changed audience or a retired object can invalidate existing rows.
        // Only append to the view when every prior source is still eligible.
        let mut reset = previous.roster != fingerprint
            || previous.purged != purged
            || previous.sources.len() != sources.len()
            || previous
                .sources
                .iter()
                .any(|(writer, old)| sources.get(writer).is_none_or(|new| !old.is_subset(new)));
        let versions = roster.versions(&self.device.public)?;
        let prefix = format!("{}-", roster.owner);
        let mut seen = HashMap::new();
        for entry in fs::read_dir(&self.dir)? {
            use std::os::unix::fs::MetadataExt;
            let entry = entry?;
            let name = entry.file_name();
            if let Some(hash) = name
                .to_str()
                .and_then(|s| s.strip_prefix(&prefix))
                .and_then(|s| s.strip_suffix(".batch"))
            {
                check_pin(hash)?;
                let meta = entry.metadata()?;
                seen.insert(
                    hash.to_owned(),
                    (meta.ino(), meta.ctime(), meta.ctime_nsec()),
                );
            }
        }
        reset |= previous.seen.keys().any(|hash| !seen.contains_key(hash));
        if reset && !previous.roster.is_empty() {
            *history = History::default();
        }
        let mut pending = Vec::new();
        for (hash, stamp) in &seen {
            if !reset && previous.seen.get(hash) == Some(stamp) {
                continue;
            }
            let data = read(&self.dir.join(format!("{prefix}{hash}.batch")))?;

            if digest(&data) != *hash {
                return Err(BAD);
            }
            let signed: Signed<Batch> = decode(&data)?;
            let Some(&count) = versions.get(&signed.body.roster) else {
                continue;
            };
            let sender = roster.members[..count]
                .iter()
                .find(|p| p.writer == signed.body.writer)
                .ok_or(BAD)?;
            if sender == &self.device.public
                || excluded.contains(&sender.writer)
                || !roster.active(sender)
            {
                continue;
            }
            if sources
                .get(&sender.writer)
                .is_some_and(|set| !set.contains(hash))
            {
                // A batch may arrive before the checkpoint that authorises it.
                pending.push(hash.clone());
                continue;
            }
            for event in unpack(&signed, sender, &self.device.recipient)? {
                if !purged.contains(&(event.writer.clone(), event.id.clone())) {
                    history.insert(event)?;
                }
            }
        }
        self.store.validate(self.id)?;
        for hash in pending {
            seen.remove(&hash);
        }
        let rebuilt = reset && !previous.roster.is_empty();
        *previous = SharedView {
            roster: fingerprint,
            sources,
            purged,
            seen,
        };
        Ok(rebuilt)
    }

    fn create(&self, file: &Path) -> Result<String> {
        private_destination(file, &self.dir, &self.store.0.canonicalize()?)?;
        if self.store.0.join("recovery").try_exists()? {
            return Err(Error::Exchange("recovery recipient already configured"));
        }
        let key = pq::Identity::generate();
        let kit = Kit {
            device: self.device.public.clone(),
            secret: key.to_string().expose_secret().into(),
        };
        publish(file, &Zeroizing::new(encode(&kit)?))?;
        let checked = kit_read(file)?
            .secret
            .parse::<pq::Identity>()
            .map_err(|_| BAD)?;
        if checked.to_public().to_string() != key.to_public().to_string() {
            return Err(BAD);
        }
        self.store.replace(
            "recovery",
            &seal(
                self.key,
                b"recovery-v1",
                key.to_public().to_string().as_bytes(),
            )?,
        )?;
        Ok("Offline recovery key created. Create and verify a separate encrypted backup.".into())
    }
    fn recovery_recipient(&self) -> Result<pq::Recipient> {
        let recipient = open(
            self.key,
            b"recovery-v1",
            &read(&self.store.0.join("recovery"))?,
        )?;
        std::str::from_utf8(&recipient)
            .map_err(|_| BAD)?
            .parse()
            .map_err(|_| BAD)
    }
}

impl Store {
    pub(super) fn session<'a>(
        &'a self,
        id: &'a Identity,
        key: &'a Key,
        dir: &Path,
    ) -> Result<Session<'a>> {
        self.validate(id)?;
        let device = Device::load(self, id, key)?;
        fs::create_dir_all(dir)?;
        let dir = dir.canonicalize()?;
        let private = self.0.canonicalize()?;
        if dir.starts_with(&private) || private.starts_with(&dir) {
            return Err(Error::Exchange(
                "state and exchange directories must be separate",
            ));
        }
        Ok(Session {
            store: self,
            id,
            key,
            dir,
            device,
        })
    }

    /// Execute an explicit exchange or offline recovery operation.
    /// # Errors
    /// Rejects untrusted objects, conflicting membership or unavailable storage.
    pub fn exchange(&self, id: &Identity, key: &Key, dir: &Path, op: Operation) -> Result<Output> {
        let lock = self.local_file("exchange-lock", true)?;
        if matches!(op, Operation::Tick) {
            lock.try_lock().map_err(|_| Error::Busy)?;
        } else {
            // Explicit foreground operations wait for an in-flight background flush.
            lock.lock()?;
        }
        let group = self.group(key)?;
        let local = matches!(
            op,
            Operation::Progress
                | Operation::Visibility(..)
                | Operation::Devices
                | Operation::Files(_)
                | Operation::Pairing
                | Operation::Info(_)
                | Operation::Rename(..)
                | Operation::CheckKey(_)
                | Operation::Backup(_)
                | Operation::Restore(..)
                | Operation::Reconcile(..)
                | Operation::Verify(..)
                | Operation::Automatic(_)
        ) || (group.is_none() && matches!(op, Operation::Purge(..)));
        let s = if local {
            self.validate(id)?;
            Session {
                store: self,
                id,
                key,
                dir: dir.to_owned(),
                device: Device::load(self, id, key)?,
            }
        } else {
            self.session(id, key, dir)?
        };
        match op {
            Operation::Visibility(pin, visible) => s
                .visibility(&group.ok_or(MISSING)?, &pin, visible)
                .map(Output::Text),
            Operation::Info(pin) => s.detail(group.as_ref(), pin.as_deref()).map(Output::Detail),
            Operation::Rename(pin, name) => s
                .rename(group.as_ref(), pin.as_deref(), &name)
                .map(Output::Detail),
            Operation::Pending => s.pending(&group.ok_or(MISSING)?).map(Output::Text),
            Operation::Revoke(pin) => s.revoke(group.ok_or(MISSING)?, &pin).map(Output::Text),
            Operation::Purge(event, dry) => s.purge(group.as_ref(), &event, dry).map(Output::Text),
            Operation::CheckKey(path) => s.check_key(&path).map(Output::Text),
            Operation::Progress => s.progress(group.as_ref()).map(Output::Progress),
            Operation::Files(selector) => s
                .files(&group.ok_or(MISSING)?, selector.as_deref())
                .map(Output::Files),
            Operation::Pairing => s.pairing(group.as_ref()).map(Output::Text),
            Operation::Automatic(auto) => {
                let mut g = group.ok_or(MISSING)?;
                if auto && !g.automatic {
                    g.offset = self.end(key)?;
                    g.last_sync = None;
                }
                g.automatic = auto;
                s.commit(&g)?;
                // Report the committed mode in the same shape as `sync --status`.
                let current = self.group(key)?;
                s.progress(current.as_ref()).map(Output::Progress)
            }
            Operation::Tick => {
                let g = group.ok_or(MISSING)?;
                if g.due()? {
                    let last_scan = g.last_compact_scan;
                    let (message, objects) = s.sync(g, SYNC_LIMITS)?;
                    drop(lock);
                    s.background_compaction(objects, last_scan);
                    Ok(Output::Text(message))
                } else {
                    Ok(Output::Text(String::new()))
                }
            }
            Operation::Devices => s.rows(group.as_ref()).map(Output::Devices),
            Operation::CreateGroup => {
                if group.is_some() {
                    return Err(Error::Changed);
                }
                s.create_group().map(Output::Devices)
            }
            Operation::Join(owner) => s.invite(&owner, group.as_ref()).map(Output::Text),
            Operation::Approve(pin) => s.pair(&pin, &group.ok_or(MISSING)?).map(Output::Devices),
            Operation::Compact { dry_run } => {
                s.compact(&group.ok_or(MISSING)?, dry_run).map(Output::Text)
            }
            Operation::Sync => s
                .sync(group.ok_or(MISSING)?, SYNC_LIMITS)
                .map(|(message, _)| Output::Text(message)),
            Operation::Create(path) => s.create(&path).map(Output::Text),
            Operation::Backup(path) => s.backup(&path).map(Output::Text),
            Operation::Verify(file, backup) => s.recover(&file, &backup, false).map(Output::Text),
            Operation::Reconcile(file, source) => {
                s.reconcile(&file, source.as_deref()).map(Output::Text)
            }
            Operation::Restore(file, backup) => s.recover(&file, &backup, true).map(Output::Text),
        }
    }
    /// Merge verified peer batches into an ephemeral search view.
    /// # Errors
    /// Reports untrusted batches or missing membership.
    pub fn include_shared(
        &self,
        id: &Identity,
        key: &Key,
        dir: &Path,
        history: &mut History,
    ) -> Result<()> {
        self.session(id, key, dir)?
            .include(history, &mut SharedView::default())
            .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_snapshot_is_readable() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::new(dir.path().join("local"))?;
        let (id, key) = store.reserve()?;
        store.finish(&id, Some(&key))?;
        store.provision(&id, &key)?;
        let kit = dir.path().join("kit");
        let path = dir.path().join("legacy");
        let session = store.session(&id, &key, &dir.path().join("exchange"))?;
        session.create(&kit)?;
        publish(
            &path,
            &batch(
                &session.device,
                "backup-v1".into(),
                &[],
                &[session.recovery_recipient()?],
                None,
            )?,
        )?;
        assert!(
            session
                .recover(&kit, &path, false)?
                .starts_with("Verified 0")
        );
        store.replace("restored", &seal(&key, RESTORED, b"[]")?)?;
        assert!(store.history(&id, &key)?.is_empty());
        Ok(())
    }

    #[test]
    fn signed_roster_grows_past_64_without_granting_old_batches() -> Result<()> {
        const ORIGINAL: usize = 64;
        let devices = (0..=ORIGINAL)
            .map(|_| {
                Ok(Device::new(
                    &crate::identifier()?,
                    SigningKey::from_bytes(&random()?),
                    pq::Identity::generate(),
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut roster = Roster {
            owner: devices[0].public.fingerprint()?,
            removed: vec![],
            extra_owners: vec![],
            recovery_owner: None,
            meta_rev: 0,
            members: devices[..ORIGINAL]
                .iter()
                .map(|d| d.public.clone())
                .collect(),
        };
        roster.validate()?;
        let recipients = roster
            .members
            .iter()
            .filter(|p| roster.active(p))
            .map(Public::recipient)
            .collect::<Result<Vec<_>>>()?;
        let signed: Signed<Batch> =
            decode(&batch(&devices[0], roster.hash()?, &[], &recipients, None)?)?;
        for device in &devices[..ORIGINAL] {
            assert!(unpack(&signed, &devices[0].public, &device.recipient)?.is_empty());
        }
        let outsider = &devices[ORIGINAL];
        assert!(unpack(&signed, &devices[0].public, &outsider.recipient).is_err());
        let dir = tempfile::tempdir()?;
        roster.publish(dir.path(), &devices[0])?;
        let mut expanded = roster.clone();
        expanded.members.push(outsider.public.clone());
        expanded.publish(dir.path(), &devices[0])?;
        let latest = Roster::latest(dir.path(), &roster.owner, Some(&roster))?;
        assert_eq!(latest.members.len(), 65);
        let versions = latest.versions(&outsider.public)?;
        assert!(!versions.contains_key(&roster.hash()?));
        assert_eq!(versions.get(&latest.hash()?), Some(&65));
        assert_eq!(
            latest.versions(&devices[0].public)?.get(&roster.hash()?),
            Some(&64)
        );
        let mut recipients = recipients;
        recipients.push(outsider.public.recipient()?);
        let new_batch = decode(&batch(&devices[0], latest.hash()?, &[], &recipients, None)?)?;
        unpack(&new_batch, &devices[0].public, &outsider.recipient)?;
        roster.members.push(devices[0].public.clone());
        assert!(roster.validate().is_err());
        Ok(())
    }
}

impl Store {
    /// Export this installation's public device identity (no private keys) as JSON.
    ///
    /// # Errors
    /// Fails if the installation identity cannot be validated or loaded.
    pub fn public_identity_json(&self, id: &Identity, key: &Key) -> Result<String> {
        self.validate(id)?;
        let device = Device::load(self, id, key)?;
        String::from_utf8(encode(&device.public)?).map_err(|_| BAD)
    }

    /// Export the current owner-signed roster JSON from `dir`.
    ///
    /// # Errors
    /// Fails if no trusted group exists or the roster file cannot be read.
    pub fn roster_export_json(&self, id: &Identity, key: &Key, dir: &Path) -> Result<String> {
        let s = self.session(id, key, dir)?;
        let group = self.group(key)?.ok_or(MISSING)?;
        let roster = Roster::latest(&s.dir, &group.roster.owner, Some(&group.roster))?;
        let signed: Signed<Roster> = decode(&read(&roster.path(&s.dir))?)?;
        roster.verify_signed(&signed, None)?;
        String::from_utf8(encode(&signed)?).map_err(|_| BAD)
    }

    /// Ensure an owner group exists, append `member_public_json` if not already a
    /// member, publish the newly signed roster to `dir`, commit locally, and
    /// return the signed roster JSON.
    ///
    /// # Errors
    /// Fails if the caller is not an active owner or the member record is invalid.
    pub fn roster_add_member(
        &self,
        id: &Identity,
        key: &Key,
        dir: &Path,
        member_public_json: &str,
    ) -> Result<String> {
        let lock = self.local_file("exchange-lock", true)?;
        lock.lock()?;
        fs::create_dir_all(dir)?;
        let s = self.session(id, key, dir)?;
        let mut roster = if let Some(group) = self.group(key)? {
            Roster::latest(&s.dir, &group.roster.owner, Some(&group.roster))?
        } else {
            let owner = s.device.public.fingerprint()?;
            let r = Roster {
                owner,
                members: vec![s.device.public.clone()],
                removed: vec![],
                extra_owners: vec![],
                recovery_owner: None,
                meta_rev: 0,
            };
            r.publish(&s.dir, &s.device)?;
            let g = s.cursor(r.clone())?;
            s.commit(&g)?;
            r
        };
        if !roster.is_owner(&s.device.public) {
            return Err(Error::Exchange("only an owner may approve devices"));
        }
        let member: Public = decode(member_public_json.as_bytes())?;
        member.recipient()?;
        if !roster.members.iter().any(|p| p == &member) {
            roster.members.push(member);
            roster.validate()?;
            roster.publish(&s.dir, &s.device)?;
            let next = s.cursor(roster.clone())?;
            s.commit(&next)?;
        }
        let signed: Signed<Roster> = decode(&read(&roster.path(&s.dir))?)?;
        roster.verify_signed(&signed, None)?;
        String::from_utf8(encode(&signed)?).map_err(|_| BAD)
    }

    /// Verify an owner-signed roster JSON received over a PAKE-protected pairing
    /// channel, write it into `dir`, and initialize or update the local trust anchor.
    ///
    /// # Errors
    /// Rejects invalid signatures, rollbacks, or rosters that omit this device.
    pub fn roster_install(
        &self,
        id: &Identity,
        key: &Key,
        dir: &Path,
        signed_roster_json: &str,
    ) -> Result<()> {
        let lock = self.local_file("exchange-lock", true)?;
        lock.lock()?;
        fs::create_dir_all(dir)?;
        let s = self.session(id, key, dir)?;
        let signed: Signed<Roster> = decode(signed_roster_json.as_bytes())?;
        let roster = &signed.body;
        roster.validate()?;
        let prev_group = self.group(key)?;
        roster.verify_signed(&signed, prev_group.as_ref().map(|g| &g.roster))?;
        if !roster.members.contains(&s.device.public) || !roster.active(&s.device.public) {
            return Err(Error::Exchange(
                "roster does not include this device as active",
            ));
        }
        let path = roster.path(&s.dir);
        let raw = encode(&signed)?;
        if !path.try_exists()? {
            publish(&path, &raw)?;
        }
        if let Some(prev) = &prev_group
            && roster.revision() < prev.roster.revision()
        {
            return Err(Error::Checkpoint(Checkpoint::Rollback));
        }
        let next = s.cursor(roster.clone())?;
        s.commit(&next)
    }

    /// Promote an active member (by full 64-hex fingerprint) to co-owner.
    ///
    /// # Errors
    /// Fails if the caller is not an active owner or the target is not active.
    pub fn owner_promote(
        &self,
        id: &Identity,
        key: &Key,
        dir: &Path,
        member_fp: &str,
    ) -> Result<()> {
        check_pin(member_fp)?;
        let lock = self.local_file("exchange-lock", true)?;
        lock.lock()?;
        let s = self.session(id, key, dir)?;
        let group = self.group(key)?.ok_or(MISSING)?;
        let mut roster = Roster::latest(&s.dir, &group.roster.owner, Some(&group.roster))?;
        if !roster.is_owner(&s.device.public) {
            return Err(Error::Exchange("only an owner may promote co-owners"));
        }
        let target = roster
            .members
            .iter()
            .find(|p| p.fingerprint().ok().as_deref() == Some(member_fp))
            .ok_or(Error::Exchange("device is not a member of this group"))?;
        if !roster.active(target) {
            return Err(Error::Exchange("cannot promote a revoked device"));
        }
        if member_fp == roster.owner || roster.extra_owners.iter().any(|o| o == member_fp) {
            return Ok(());
        }
        roster.extra_owners.push(member_fp.to_owned());
        roster.meta_rev = roster.meta_rev.saturating_add(1);
        roster.publish(&s.dir, &s.device)?;
        let next = s.cursor(roster)?;
        s.commit(&next)
    }

    /// Demote a promoted co-owner (by full 64-hex fingerprint).
    ///
    /// # Errors
    /// Fails if the caller is not an active owner or tries to demote the primary owner.
    pub fn owner_demote(
        &self,
        id: &Identity,
        key: &Key,
        dir: &Path,
        member_fp: &str,
    ) -> Result<()> {
        check_pin(member_fp)?;
        let lock = self.local_file("exchange-lock", true)?;
        lock.lock()?;
        let s = self.session(id, key, dir)?;
        let group = self.group(key)?.ok_or(MISSING)?;
        let mut roster = Roster::latest(&s.dir, &group.roster.owner, Some(&group.roster))?;
        if !roster.is_owner(&s.device.public) {
            return Err(Error::Exchange("only an owner may demote co-owners"));
        }
        if member_fp == roster.owner {
            return Err(Error::Exchange("cannot demote the primary group owner"));
        }
        let before = roster.extra_owners.len();
        roster.extra_owners.retain(|o| o != member_fp);
        if roster.extra_owners.len() == before {
            return Ok(());
        }
        roster.meta_rev = roster.meta_rev.saturating_add(1);
        roster.publish(&s.dir, &s.device)?;
        let next = s.cursor(roster)?;
        s.commit(&next)
    }

    /// Generate and register an offline Ed25519 recovery-owner backup code on the
    /// group roster. Returns the hex-encoded secret seed to store offline.
    ///
    /// # Errors
    /// Fails if the caller is not an active owner or randomness is unavailable.
    pub fn owner_set_recovery_key(&self, id: &Identity, key: &Key, dir: &Path) -> Result<String> {
        let lock = self.local_file("exchange-lock", true)?;
        lock.lock()?;
        let s = self.session(id, key, dir)?;
        let group = self.group(key)?.ok_or(MISSING)?;
        let mut roster = Roster::latest(&s.dir, &group.roster.owner, Some(&group.roster))?;
        if !roster.is_owner(&s.device.public) {
            return Err(Error::Exchange("only an owner may set the recovery key"));
        }
        let seed = Zeroizing::new(random::<32>()?);
        let signing = SigningKey::from_bytes(&seed);
        roster.recovery_owner = Some(signing.verifying_key().to_bytes());
        roster.meta_rev = roster.meta_rev.saturating_add(1);
        roster.publish(&s.dir, &s.device)?;
        let next = s.cursor(roster)?;
        s.commit(&next)?;
        Ok(hex::encode(*seed))
    }

    /// Reclaim co-owner authority on this installation using the offline
    /// recovery-owner backup code (64 hex characters).
    ///
    /// # Errors
    /// Fails if the backup code does not match `recovery_owner` or this device is not active.
    pub fn owner_reclaim(
        &self,
        id: &Identity,
        key: &Key,
        dir: &Path,
        backup_code_hex: &str,
    ) -> Result<()> {
        let seed_vec = Zeroizing::new(hex::decode(backup_code_hex.trim()).map_err(|_| BAD)?);
        let seed: [u8; 32] = seed_vec.as_slice().try_into().map_err(|_| BAD)?;
        let signing = SigningKey::from_bytes(&seed);
        let lock = self.local_file("exchange-lock", true)?;
        lock.lock()?;
        let s = self.session(id, key, dir)?;
        let group = self.group(key)?.ok_or(MISSING)?;
        let mut roster = Roster::latest(&s.dir, &group.roster.owner, Some(&group.roster))?;
        let Some(expected_pk) = roster.recovery_owner else {
            return Err(Error::Exchange(
                "no recovery owner key configured on this group",
            ));
        };
        if signing.verifying_key().to_bytes() != expected_pk {
            return Err(Error::Exchange("recovery owner backup code does not match"));
        }
        if !roster.members.contains(&s.device.public) || !roster.active(&s.device.public) {
            return Err(Error::Exchange(
                "this device is not an active member of the group",
            ));
        }
        let own_fp = s.device.public.fingerprint()?;
        if !roster.extra_owners.iter().any(|o| o == &own_fp) && own_fp != roster.owner {
            roster.extra_owners.push(own_fp);
        }
        roster.meta_rev = roster.meta_rev.saturating_add(1);
        roster.validate()?;
        let signature = hex::encode(signing.sign(&encode(&roster)?).to_bytes());
        let signed = Signed {
            body: roster.clone(),
            signature,
        };
        publish(&roster.path(&s.dir), &encode(&signed)?)?;
        let next = s.cursor(roster)?;
        s.commit(&next)
    }
}

#[cfg(test)]
mod benchmark;
