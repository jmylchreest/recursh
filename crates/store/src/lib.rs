//! Local v1 journal. Only bytes below the authenticated commit offset are visible.
mod cache;
pub use cache::RecentQuery;
pub mod exchange;
mod imports;
#[cfg(feature = "relay")]
pub mod relay;
use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, Payload},
};
use recursh_core::{Event, History};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub type Key = Zeroizing<[u8; 32]>;
type Result<T> = std::result::Result<T, Error>;
const MAX_FRAME: usize = 1024 * 1024;
/// Why a signed checkpoint could not be accepted. Callers that only display
/// freshness need the reason, not the message, so it stays a typed variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checkpoint {
    /// A checkpoint this installation already pinned has disappeared.
    Missing,
    /// A checkpoint arrived at or below the sequence already pinned.
    Rollback,
}
impl std::fmt::Display for Checkpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Missing => "previously seen checkpoint missing",
            Self::Rollback => "checkpoint rollback or conflict",
        })
    }
}
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Exchange(&'static str),
    #[error("{0}")]
    Checkpoint(Checkpoint),
    #[error("local storage unavailable: {0}")]
    Io(#[from] io::Error),
    #[error("invalid passphrase, key or damaged journal")]
    Invalid,
    #[error("installation or lock state changed")]
    Changed,
    #[error("journal busy, writer lock unavailable")]
    Busy,
    #[error("secure randomness unavailable")]
    Random,
    #[error(transparent)]
    Policy(#[from] recursh_core::Error),
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| Error::Random)?;
    Ok(bytes)
}
/// # Errors
/// Fails if the operating system cannot supply secure randomness.
pub fn identifier() -> Result<String> {
    Ok(hex::encode(random::<16>()?))
}

fn seal(key: &Key, aad: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    let nonce = random::<12>()?;
    let cipher = Aes256Gcm::new((&**key).into());
    let mut bytes = nonce.to_vec();
    bytes.extend(
        cipher
            .encrypt((&nonce).into(), Payload { msg: data, aad })
            .map_err(|_| Error::Invalid)?,
    );
    Ok(bytes)
}
fn open(key: &Key, aad: &[u8], data: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let (nonce, msg) = data.split_first_chunk::<12>().ok_or(Error::Invalid)?;
    Aes256Gcm::new((&**key).into())
        .decrypt(nonce.into(), Payload { msg, aad })
        .map(Zeroizing::new)
        .map_err(|_| Error::Invalid)
}
fn derive(password: &[u8], salt: &[u8]) -> Result<Key> {
    let mut key = Key::default();
    let params = argon2::Params::new(65536, 3, 1, Some(32)).map_err(|_| Error::Invalid)?;
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
        .hash_password_into(password, salt, &mut *key)
        .map_err(|_| Error::Invalid)?;
    Ok(key)
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Identity {
    #[serde(default = "journal_version")]
    journal_version: u32,
    writer: String,
    wrapped: Vec<u8>,
    #[serde(default)]
    system: bool,
    #[serde(default)]
    generation: u64,
    epoch: String,
    active: bool,
}
const fn journal_version() -> u32 {
    1
}
impl Identity {
    #[must_use]
    pub fn writer(&self) -> &str {
        &self.writer
    }
    #[must_use]
    pub const fn active(&self) -> bool {
        self.active
    }
    #[must_use]
    pub const fn system(&self) -> bool {
        self.system
    }
    #[must_use]
    pub fn account(&self) -> String {
        if self.system {
            return format!("recursh-system-{}", self.writer);
        }
        format!("recursh-{}-{}", self.writer, self.epoch)
    }
    /// # Errors
    /// Rejects incorrect passphrases and damaged key envelopes.
    pub fn unwrap_key(&self, password: &[u8]) -> Result<Key> {
        let wrapping = derive(password, self.writer.as_bytes())?;
        let raw = open(&wrapping, b"recursh-local-v1", &self.wrapped)?;
        let mut key = Key::default();
        if raw.len() != key.len() {
            return Err(Error::Invalid);
        }
        key.copy_from_slice(&raw);
        Ok(key)
    }
}

pub struct Store(PathBuf);
impl Store {
    /// # Errors
    /// Fails if the local directory is inaccessible, shared or a symlink.
    pub fn new(path: PathBuf) -> Result<Self> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&path)?;
        let meta = path.symlink_metadata()?;
        if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
            return Err(Error::Invalid);
        }
        Ok(Self(path))
    }
    fn replace(&self, name: &str, data: &[u8]) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(&self.0)?;
        tmp.write_all(data)?;
        tmp.as_file().sync_all()?;
        tmp.persist(self.0.join(name)).map_err(|e| e.error)?;
        File::open(&self.0)?.sync_all()?;
        Ok(())
    }
    fn local_file(&self, name: &str, write: bool) -> Result<File> {
        let file = OpenOptions::new()
            .read(!write)
            .write(write)
            .create(write)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.0.join(name))?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() > 1 || meta.mode() & 0o077 != 0 {
            return Err(Error::Invalid);
        }
        Ok(file)
    }
    fn metadata_bytes(&self, name: &str) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.local_file(name, false)?
            .take(4097)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 4096 {
            return Err(Error::Invalid);
        }
        Ok(bytes)
    }
    fn exclusive(&self) -> Result<File> {
        self.lock_for(Duration::from_secs(5))
    }
    fn lock_for(&self, budget: Duration) -> Result<File> {
        let file = self.local_file("lock", true)?;
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(fs::TryLockError::Error(e)) => return Err(e.into()),
                Err(_) if start.elapsed() >= budget => return Err(Error::Busy),
                // Stagger short retries so a burst of writers does not leave
                // the lock idle for a full backoff interval between commits.
                Err(_) => {
                    let delay = 1 + u64::from(getrandom::u32().unwrap_or(1) % 4);
                    thread::sleep(
                        Duration::from_millis(delay).min(budget.saturating_sub(start.elapsed())),
                    );
                }
            }
        }
    }
    fn save(&self, id: &Identity) -> Result<()> {
        self.replace(
            "identity-v1",
            &serde_json::to_vec(id).map_err(|_| Error::Invalid)?,
        )
    }
    /// Reserve a unique OS credential name before any potentially interactive call.
    /// # Errors
    /// Refuses to replace local state or a concurrent reservation.
    pub fn reserve(&self) -> Result<(Identity, Key)> {
        let _guard = self.exclusive()?;
        self.ensure_empty()?;
        let key = Zeroizing::new(random::<32>()?);
        let id = Identity {
            journal_version: journal_version(),
            writer: identifier()?,
            generation: 0,
            epoch: identifier()?,
            wrapped: seal(&key, b"credential-v1", b"")?,
            system: true,
            active: true,
        };
        self.replace(
            "pending",
            &serde_json::to_vec(&id).map_err(|_| Error::Invalid)?,
        )?;
        Ok((id, key))
    }

    /// # Errors
    /// Rejects a damaged reservation left behind by interrupted setup.
    pub fn pending(&self) -> Result<Option<Identity>> {
        if !self.0.join("pending").try_exists()? {
            return Ok(None);
        }
        let id: Identity =
            serde_json::from_slice(&self.metadata_bytes("pending")?).map_err(|_| Error::Invalid)?;
        if id.journal_version != journal_version()
            || !id.system
            || id.writer.len() != 32
            || !id.writer.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Error::Invalid);
        }
        Ok(Some(id))
    }

    fn ensure_empty(&self) -> Result<()> {
        for name in ["identity-v1", "journal", "pending", "device", "group"] {
            if self.0.join(name).try_exists()? {
                return Err(Error::Changed);
            }
        }
        Ok(())
    }

    /// # Errors
    /// Refuses to activate credentials for another pending installation.
    pub fn finish(&self, id: &Identity, key: Option<&Key>) -> Result<()> {
        let _guard = self.exclusive()?;
        if self.pending()?.as_ref() != Some(id) || self.0.join("identity-v1").try_exists()? {
            return Err(Error::Changed);
        }
        if let Some(key) = key {
            open(key, b"credential-v1", &id.wrapped)?;
            self.commit(key, 0)?;
            self.save(id)?;
        }
        fs::remove_file(self.0.join("pending"))?;
        Ok(())
    }

    /// # Errors
    /// Fails on an existing installation, lock contention or persistence errors.
    pub fn setup(&self, password: &[u8]) -> Result<(Identity, Key)> {
        let writer = identifier()?;
        let key = Zeroizing::new(random::<32>()?);
        let wrapped = seal(
            &derive(password, writer.as_bytes())?,
            b"recursh-local-v1",
            &*key,
        )?;
        let id = Identity {
            journal_version: journal_version(),
            writer,
            wrapped,
            system: false,
            generation: 0,
            epoch: identifier()?,
            active: false,
        };
        let _guard = self.exclusive()?;
        self.ensure_empty()?;
        self.commit(&key, 0)?;
        self.save(&id)?;
        Ok((id, key))
    }
    /// # Errors
    /// Fails if the installation is missing, inaccessible or malformed.
    pub fn identity(&self) -> Result<Identity> {
        let data = self.metadata_bytes("identity-v1")?;
        let id: Identity = serde_json::from_slice(&data).map_err(|_| Error::Invalid)?;
        if id.journal_version != journal_version() {
            return Err(Error::Exchange(
                "unsupported journal version, upgrade Recursh before opening this installation",
            ));
        }
        if [&id.writer, &id.epoch]
            .iter()
            .any(|s| s.len() != 32 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(Error::Invalid);
        }
        Ok(id)
    }
    /// # Errors
    /// Fails when another process changed lock state or replaced the installation.
    pub fn validate(&self, id: &Identity) -> Result<()> {
        if &self.identity()? != id {
            return Err(Error::Changed);
        }
        Ok(())
    }
    /// # Errors
    /// Rejects stale state and reports lock or persistence failures.
    pub fn set_active(&self, id: &Identity, active: bool) -> Result<Identity> {
        let _guard = self.exclusive()?;
        self.validate(id)?;
        let mut next = id.clone();
        next.active = active;
        if !active && !id.system {
            next.epoch = identifier()?;
        }
        self.save(&next)?;
        Ok(next)
    }
    fn import_stamp(&self) -> Result<Option<std::time::SystemTime>> {
        Ok(match fs::metadata(self.0.join("imports-v1")) {
            Ok(m) => Some(m.modified()?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        })
    }
    fn commit(&self, key: &Key, end: u64) -> Result<()> {
        self.replace("head", &seal(key, b"head-v1", &end.to_le_bytes())?)
    }
    fn end(&self, key: &Key) -> Result<u64> {
        let data = self.metadata_bytes("head")?;
        let raw = open(key, b"head-v1", &data)?;
        Ok(u64::from_le_bytes(
            raw.as_slice().try_into().map_err(|_| Error::Invalid)?,
        ))
    }
    /// # Errors
    /// Rejects unsafe input, stale credentials and incomplete previous commits.
    pub fn append(&self, id: &Identity, key: &Key, event: &Event) -> Result<()> {
        self.append_with(id, key, event, || self.lock_for(Duration::from_millis(650)))
    }

    /// Queue behind the current writer without polling. Only call from a hook
    /// with an external deadline, since the kernel lock can wait indefinitely.
    /// # Errors
    /// As for [`Self::append`]. Refuse a late handoff to leave time for durable writes.
    pub fn capture(&self, id: &Identity, key: &Key, event: &Event) -> Result<()> {
        self.append_with(id, key, event, || {
            let file = self.local_file("lock", true)?;
            let start = Instant::now();
            file.lock()?;
            if start.elapsed() >= Duration::from_millis(650) {
                return Err(Error::Busy);
            }
            Ok(file)
        })
    }

    fn append_with(
        &self,
        id: &Identity,
        key: &Key,
        event: &Event,
        acquire: impl FnOnce() -> Result<File>,
    ) -> Result<()> {
        if !id.active || event.writer != id.writer {
            return Err(Error::Changed);
        }
        event.screen()?;
        let raw = Zeroizing::new(serde_json::to_vec(event).map_err(|_| Error::Invalid)?);
        let _guard = acquire()?;
        self.validate(id)?;
        let offset = self.end(key)?;
        let frame = seal(key, &offset.to_le_bytes(), &raw)?;
        if frame.len() > MAX_FRAME {
            return Err(Error::Invalid);
        }
        let mut file = self.local_file("journal", true)?;
        if file.metadata()?.len() < offset {
            return Err(Error::Invalid);
        }
        // A killed append can leave an uncommitted tail after the last durable head.
        file.set_len(offset)?;
        file.seek(SeekFrom::Start(offset))?;
        file.write_all(
            &u32::try_from(frame.len())
                .map_err(|_| Error::Invalid)?
                .to_le_bytes(),
        )?;
        file.write_all(&frame)?;
        file.sync_all()?;
        self.commit(key, file.stream_position()?)
    }
    /// # Errors
    /// Rejects damaged records, incorrect keys and concurrent lock changes.
    pub fn history(&self, id: &Identity, key: &Key) -> Result<History> {
        self.validate(id)?;
        let end = self.end(key)?;
        let mut history = History::default();
        self.visit(key, 0, end, |event| Ok(history.insert(event)?))?;
        self.restored(key, &mut history)?;
        self.imported(key, &mut history)?;
        self.validate(id)?;
        Ok(history)
    }
    fn visit(
        &self,
        key: &Key,
        start: u64,
        end: u64,
        mut consume: impl FnMut(Event) -> Result<()>,
    ) -> Result<()> {
        if start > end {
            return Err(Error::Invalid);
        }
        if start == end {
            return Ok(());
        }
        let id = self.identity()?;
        let mut file = io::BufReader::new(self.local_file("journal", false)?);
        file.seek(SeekFrom::Start(start))?;
        let mut pos = start;
        while pos < end {
            let mut size = [0; 4];
            file.read_exact(&mut size)?;
            let n = u32::from_le_bytes(size) as usize;
            if n > MAX_FRAME || n as u64 + 4 > end - pos {
                return Err(Error::Invalid);
            }
            let mut frame = vec![0; n];
            file.read_exact(&mut frame)?;
            let raw = open(key, &pos.to_le_bytes(), &frame)?;
            if raw.first() == Some(&0) {
                pos += 4 + n as u64;
                continue;
            }
            let event: Event = serde_json::from_slice(&raw).map_err(|_| Error::Invalid)?;
            if event.writer != id.writer {
                return Err(Error::Invalid);
            }
            consume(event)?;
            pos += 4 + n as u64;
        }
        Ok(())
    }
}

#[derive(Default, PartialEq, Eq)]
struct Revision {
    end: u64,
    stamp: Option<std::time::SystemTime>,
    imported: Option<std::time::SystemTime>,
    restored: bool,
}

/// A short-lived search index tied to one unlocked installation.
pub struct LiveHistory<'a> {
    store: &'a Store,
    id: &'a Identity,
    key: &'a Key,
    dir: Option<PathBuf>,
    cache: Option<PathBuf>,
    shared: exchange::SharedView,
    revision: Revision,
    history: History,
}
impl<'a> LiveHistory<'a> {
    /// # Errors
    /// Rejects invalid local history or an untrusted shared view.
    pub fn new(
        store: &'a Store,
        id: &'a Identity,
        key: &'a Key,
        dir: Option<PathBuf>,
    ) -> Result<Self> {
        Self::cached(store, id, key, dir, None)
    }
    /// Optionally reuse authenticated local timeline blocks.
    /// # Errors
    /// Rejects damaged source data even when a cache is present.
    pub fn cached(
        store: &'a Store,
        id: &'a Identity,
        key: &'a Key,
        dir: Option<PathBuf>,
        cache: Option<PathBuf>,
    ) -> Result<Self> {
        let mut live = Self {
            cache,
            store,
            id,
            key,
            dir,
            shared: exchange::SharedView::default(),
            revision: Revision::default(),
            history: History::default(),
        };
        live.refresh()?;
        Ok(live)
    }
    #[must_use]
    pub const fn history(&self) -> &History {
        &self.history
    }
    /// Rebuild when the picker switches between local and global history.
    /// # Errors
    /// Discard this view if the new scope cannot be verified.
    pub fn set_scope(&mut self, dir: Option<PathBuf>) -> Result<()> {
        *self = Self::cached(self.store, self.id, self.key, dir, self.cache.clone())?;
        Ok(())
    }
    fn revision(&self) -> Result<Revision> {
        self.store.validate(self.id)?;
        let stamp = self
            .dir
            .as_ref()
            .map(|path| fs::metadata(path)?.modified())
            .transpose()?;
        let restored = self.store.0.join("restored").try_exists()?;
        let end = self.store.end(self.key)?;
        if self.revision.end > end {
            return Err(Error::Changed);
        }
        let imported = self.store.import_stamp()?;
        Ok(Revision {
            end,
            stamp,
            imported,
            restored,
        })
    }
    /// A local append cannot withdraw a displayed result. A peer update can.
    /// # Errors
    /// Discard open dialogs if the installation changed or cannot be checked.
    pub fn dialog_stale(&self) -> Result<bool> {
        Ok(self.revision()?.stamp != self.revision.stamp)
    }
    /// Check for changes without invalidating borrowed search results.
    /// # Errors
    /// As with refresh, discard the view if validation fails.
    pub fn changed(&self) -> Result<bool> {
        Ok(self.revision()? != self.revision)
    }
    /// Read only complete new records. A changed exchange can also remove records.
    /// # Errors
    /// Discard this view on any authentication, storage or lock error.
    pub fn refresh(&mut self) -> Result<bool> {
        let next = self.revision()?;
        if next == self.revision {
            return Ok(false);
        }
        let end = next.end;
        let mut rebuild =
            next.imported != self.revision.imported || next.restored != self.revision.restored;
        if rebuild {
            self.history = History::default();
            self.shared = exchange::SharedView::default();
        }
        if let Some(dir) = &self.dir
            && (rebuild || next.stamp != self.revision.stamp)
        {
            rebuild |= self
                .store
                .session(self.id, self.key, dir)?
                .include(&mut self.history, &mut self.shared)?;
        }
        if rebuild {
            self.revision.end = 0;
            self.store.restored(self.key, &mut self.history)?;
            // Overlapping restored or shared records need per-event identity checks.
            if let Some(root) = &self.cache
                && self.history.is_empty()
                && next.imported.is_some()
            {
                self.history = self.store.cached_imports(self.id, self.key, root)?;
            } else {
                self.store.imported(self.key, &mut self.history)?;
            }
        }
        if self.revision.end == 0
            && end > 0
            && let Some(path) = &self.cache
        {
            self.store
                .load_blocks(self.id, self.key, end, path, &mut self.history)?;
        } else {
            self.store
                .visit(self.key, self.revision.end, end, |event| {
                    Ok(self.history.insert(event)?)
                })?;
        }
        self.store.validate(self.id)?;
        self.revision = next;
        Ok(true)
    }
}
