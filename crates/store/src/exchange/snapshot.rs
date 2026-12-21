//! Single-file snapshots. Publish only after the authenticated inventory is complete.
use super::{
    BAD, Batch, BatchLimits, Error, Event, File, History, Key, LIMIT, MAX_OBJECT, Path, Public,
    RESTORED, Read, Result, Session, Signed, Store, Write, Zeroizing, batch, decode, digest,
    encode, fs, kit_read, open, pq, read, regular, seal, unpack,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tempfile::NamedTempFile;

const BACKUP: &[u8; 8] = b"RSHBAK02";
const LOCAL: &[u8; 8] = b"RSHLOC02";
const BACKUP_LIMITS: BatchLimits = BatchLimits {
    rows: 16384,
    bytes: 4 * 1024 * 1024,
};

#[derive(Default, Serialize, Deserialize, PartialEq)]
struct Inventory {
    format: String,
    hashes: Vec<String>,
}
impl Inventory {
    fn new(magic: &[u8]) -> Self {
        Self {
            format: hex::encode(magic),
            hashes: Vec::new(),
        }
    }
    fn add(&mut self, data: &[u8]) -> Result<()> {
        if self.hashes.len() >= 400_000 {
            return Err(LIMIT);
        }
        self.hashes.push(digest(data));
        Ok(())
    }
}
fn frame(out: &mut File, data: &[u8]) -> Result<()> {
    if data.is_empty() || data.len() as u64 > MAX_OBJECT {
        return Err(LIMIT);
    }
    out.write_all(&u32::try_from(data.len()).map_err(|_| LIMIT)?.to_le_bytes())?;
    out.write_all(data)?;
    Ok(())
}
fn stream(
    path: &Path,
    magic: &[u8],
    mut consume: impl FnMut(&[u8]) -> Result<()>,
    verify: impl FnOnce(&[u8]) -> Result<Inventory>,
) -> Result<bool> {
    let mut f = regular(path)?;
    let mut header = [0; 8];
    f.read_exact(&mut header)?;
    if header != magic {
        return Ok(false);
    }
    let mut inv = Inventory::new(magic);
    loop {
        let mut len = [0; 4];
        f.read_exact(&mut len)?;
        let n = u32::from_le_bytes(len);
        if n == 0 {
            break;
        }
        if u64::from(n) > MAX_OBJECT {
            return Err(LIMIT);
        }
        let mut data = vec![0; n as usize];
        f.read_exact(&mut data)?;
        inv.add(&data)?;
        consume(&data)?;
    }
    let mut bytes = Vec::new();
    f.take(MAX_OBJECT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_OBJECT || verify(&bytes)? != inv {
        return Err(BAD);
    }
    Ok(true)
}

impl Session<'_> {
    pub(super) fn chunks(
        &self,
        start: u64,
        end: u64,
        limits: BatchLimits,
        mut emit: impl FnMut(&[Event]) -> Result<()>,
    ) -> Result<()> {
        let mut rows = Vec::new();
        let mut size = 2; // JSON array brackets
        self.store.visit(self.key, start, end, |event| {
            event.screen()?;
            let len = encode(&event)?.len();
            // Never split a command. A large frame can occupy a batch alone.
            if !rows.is_empty() && (rows.len() >= limits.rows || size + 1 + len > limits.bytes) {
                emit(&rows)?;
                rows.clear();
                size = 2;
            }
            size += usize::from(!rows.is_empty()) + len;
            rows.push(event);
            Ok(())
        })?;
        if !rows.is_empty() {
            emit(&rows)?;
        }
        Ok(())
    }

    pub(super) fn backup(&self, path: &Path) -> Result<String> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut tmp = NamedTempFile::new_in(parent)?;
        tmp.write_all(BACKUP)?;
        let mut inv = Inventory::new(BACKUP);
        let recipients = [self.recovery_recipient()?];
        let mut count = 0;
        self.chunks(0, self.store.end(self.key)?, BACKUP_LIMITS, |events| {
            let data = batch(&self.device, "backup-v2".into(), events, &recipients, None)?;
            inv.add(&data)?;
            frame(tmp.as_file_mut(), &data)?;
            count += events.len();
            Ok(())
        })?;
        let chunks = inv.hashes.len();
        tmp.write_all(&[0; 4])?;
        tmp.write_all(&encode(&self.device.sign(inv)?)?)?;
        tmp.as_file().sync_all()?;
        let size = tmp.as_file().metadata()?.len();
        self.store.validate(self.id)?;
        tmp.persist_noclobber(path).map_err(|e| e.error)?;
        File::open(parent)?.sync_all()?;
        Ok(format!(
            "Backed up {count} local executions ({chunks} chunks, {size} bytes)"
        ))
    }
    pub(super) fn reconcile(&self, file: &Path, source: Option<&Path>) -> Result<String> {
        let kit = kit_read(file)?;
        if source.is_some_and(|p| !p.is_dir()) {
            return Err(Error::Exchange("expected an exchange directory"));
        }
        let deletions = self.recovery_deletions(source.unwrap_or(file), &kit.device)?;
        let dest = self.store.0.join("restored");
        let mut tmp = NamedTempFile::new_in(&self.store.0)?;
        tmp.write_all(LOCAL)?;
        let mut inv = Inventory::new(LOCAL);
        let mut removed = 0;
        self.store.restored_chunks(self.key, |mut events| {
            if events.iter().any(|e| e.writer != kit.device.writer) {
                return Err(Error::Exchange(
                    "recovery key belongs to a different writer",
                ));
            }
            let count = events.len();
            events.retain(|e| !deletions.contains(&e.id));
            removed += count - events.len();
            if !events.is_empty() {
                let raw = Zeroizing::new(encode(&events)?);
                let data = seal(self.key, LOCAL, &raw)?;
                inv.add(&data)?;
                frame(tmp.as_file_mut(), &data)?;
            }
            Ok(())
        })?;
        if removed == 0 {
            return Ok("No restored executions to remove".into());
        }
        tmp.write_all(&[0; 4])?;
        tmp.write_all(&seal(self.key, b"restored-inventory-v2", &encode(&inv)?)?)?;
        tmp.as_file().sync_all()?;
        // Invalidate existing views before the replacement becomes readable.
        let _guard = self.store.exclusive()?;
        self.store.validate(self.id)?;
        let mut next = self.id.clone();
        next.generation = next.generation.checked_add(1).ok_or(BAD)?;
        self.store.save(&next)?;
        tmp.persist(dest).map_err(|e| e.error)?;
        File::open(&self.store.0)?.sync_all()?;
        Ok(format!("Removed {removed} restored executions"))
    }

    pub(super) fn recover(&self, file: &Path, backup: &Path, restore: bool) -> Result<String> {
        let kit = kit_read(file)?;
        let secret = kit.secret.parse::<pq::Identity>().map_err(|_| BAD)?;
        let deletions = self.recovery_deletions(backup, &kit.device)?;
        let dest = self.store.0.join("restored");
        let mut tmp = if restore {
            if self.device.public.writer == kit.device.writer || dest.try_exists()? {
                return Err(Error::Exchange(
                    "restore requires a different installation without a previous restore",
                ));
            }
            let mut f = NamedTempFile::new_in(&self.store.0)?;
            f.write_all(LOCAL)?;
            Some(f)
        } else {
            None
        };
        let mut inv = Inventory::new(LOCAL);
        let mut seen = HashMap::new();
        let mut suppressed = 0;
        recover_source(backup, &kit.device, &secret, |events| {
            let mut kept = Vec::new();
            for e in events {
                let hash = digest(&Zeroizing::new(encode(&e)?));
                if let Some(old) = seen.insert(e.id.clone(), hash.clone()) {
                    if old != hash {
                        return Err(BAD);
                    }
                } else if deletions.contains(&e.id) {
                    suppressed += 1;
                } else if tmp.is_some() {
                    kept.push(e);
                }
            }
            if let Some(f) = tmp.as_mut()
                && !kept.is_empty()
            {
                let raw = Zeroizing::new(encode(&kept)?);
                let data = seal(self.key, LOCAL, &raw)?;
                inv.add(&data)?;
                frame(f.as_file_mut(), &data)?;
            }
            Ok(())
        })?;
        self.store.validate(self.id)?;
        if let Some(mut f) = tmp {
            f.write_all(&[0; 4])?;
            f.write_all(&seal(self.key, b"restored-inventory-v2", &encode(&inv)?)?)?;
            f.as_file().sync_all()?;
            f.persist_noclobber(dest).map_err(|e| e.error)?;
            File::open(&self.store.0)?.sync_all()?;
        }
        Ok(format!(
            "{} {} executions from {}   {suppressed} suppressed by signed deletions",
            if restore { "Restored" } else { "Verified" },
            seen.len() - suppressed,
            kit.device.fingerprint()?
        ))
    }
}

fn recover_source(
    path: &Path,
    device: &Public,
    secret: &pq::Identity,
    mut emit: impl FnMut(Vec<Event>) -> Result<()>,
) -> Result<()> {
    if path.is_dir() {
        let pin = digest(secret.to_public().to_string().as_bytes());
        let mut found = false;
        for entry in fs::read_dir(path)? {
            let p = entry?.path();
            if p.extension().is_none_or(|s| s != "batch") {
                continue;
            }
            let signed: Signed<Batch> = decode(&read(&p)?)?;
            if signed.body.writer == device.writer && signed.body.recovery.as_ref() == Some(&pin) {
                let rows = unpack(&signed, device, secret)?;
                found |= !rows.is_empty();
                emit(rows)?;
            }
        }
        return if found {
            Ok(())
        } else {
            Err(Error::Exchange("no matching recoverable batches"))
        };
    }
    let mut chunk = |data: &[u8], version: &str| {
        let signed: Signed<Batch> = decode(data)?;
        if signed.body.roster != version {
            return Err(BAD);
        }
        emit(unpack(&signed, device, secret)?)
    };
    if !stream(
        path,
        BACKUP,
        |data| chunk(data, "backup-v2"),
        |data| {
            let signed: Signed<Inventory> = decode(data)?;
            signed.verify(device)?;
            Ok(signed.body)
        },
    )? {
        chunk(&read(path)?, "backup-v1")?;
    }
    Ok(())
}
impl Store {
    pub(crate) fn restored(&self, key: &Key, history: &mut History) -> Result<()> {
        if !self.0.join("restored").try_exists()? {
            return Ok(());
        }
        self.restored_chunks(key, |events| {
            for event in events {
                history.insert(event)?;
            }
            Ok(())
        })
    }

    fn restored_chunks(
        &self,
        key: &Key,
        mut emit: impl FnMut(Vec<Event>) -> Result<()>,
    ) -> Result<()> {
        let path = self.0.join("restored");
        let mut add = |domain: &[u8], data: &[u8]| emit(decode(&open(key, domain, data)?)?);
        if !stream(
            &path,
            LOCAL,
            |data| add(LOCAL, data),
            |data| decode(&open(key, b"restored-inventory-v2", data)?),
        )? {
            add(RESTORED, &read(&path)?)?;
        }
        Ok(())
    }
}
