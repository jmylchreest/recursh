//! Disposable encrypted blocks. Source ciphertext, position and writer bind every hit.
use super::{Error, Event, History, Identity, Key, MAX_FRAME, Result, Store, open, seal};
use sha2::{Digest, Sha256};
use std::{
    io::{BufReader, Read},
    path::Path,
};
use zeroize::Zeroizing;
const MAX_BYTES: u64 = 32 * 1024 * 1024;
fn load(
    cache: &Store,
    name: &str,
    key: &Key,
    aad: &[u8],
) -> Option<(Vec<Event>, Zeroizing<Vec<u8>>)> {
    let file = cache.local_file(name, false).ok()?;
    if file.metadata().ok()?.len() > MAX_BYTES {
        return None;
    }
    let mut buf = Vec::new();
    file.take(MAX_BYTES).read_to_end(&mut buf).ok()?;
    let raw = open(key, aad, &buf).ok()?;
    let (size, body) = raw.split_at_checked(4)?;
    let (index, events) =
        body.split_at_checked(u32::from_le_bytes(size.try_into().ok()?) as usize)?;
    Some((
        serde_json::from_slice(events).ok()?,
        Zeroizing::new(index.to_vec()),
    ))
}
fn save(
    cache: &Store,
    name: &str,
    key: &Key,
    aad: &[u8],
    index: &[u8],
    events: &[Event],
) -> Result<()> {
    let n = u32::try_from(index.len()).map_err(|_| Error::Invalid)?;
    let mut data = Zeroizing::new(n.to_le_bytes().to_vec());
    data.extend_from_slice(index);
    serde_json::to_writer(&mut *data, events).map_err(|_| Error::Invalid)?;
    if data.len() as u64 + 28 <= MAX_BYTES {
        cache.replace(name, &seal(key, aad, &data)?)?;
    }
    Ok(())
}
impl Store {
    pub(super) fn load_blocks(
        &self,
        id: &Identity,
        key: &Key,
        end: u64,
        root: &Path,
        history: &mut History,
    ) -> Result<()> {
        let cache = Self::new(root.join("timeline-v1").join(id.writer())).ok();
        let mut source = BufReader::new(self.local_file("journal", false)?);
        let mut pos = 0;
        while pos < end {
            let start = pos;
            let mut frames = Vec::new();
            let mut hash = Sha256::new();
            hash.update(b"recursh-timeline-v1");
            hash.update(id.writer());
            hash.update(start.to_le_bytes());
            while pos < end && frames.len() < 4096 && pos - start < 2 * 1024 * 1024 {
                let mut size = [0; 4];
                source.read_exact(&mut size)?;
                let len = u32::from_le_bytes(size) as usize;
                if len > MAX_FRAME || len as u64 + 4 > end - pos {
                    return Err(Error::Invalid);
                }
                let mut frame = vec![0; len];
                source.read_exact(&mut frame)?;
                hash.update(size);
                hash.update(&frame);
                frames.push((pos, frame));
                pos += 4 + len as u64;
            }
            let name = format!("{start}.block");
            let aad = hash.finalize();
            if let Some((events, index)) = cache.as_ref().and_then(|c| load(c, &name, key, &aad)) {
                history.block(events, Some(&index))?;
                continue;
            }
            let mut events = Vec::with_capacity(frames.len());
            for (offset, frame) in frames {
                let raw = open(key, &offset.to_le_bytes(), &frame)?;
                if raw.first() == Some(&0) {
                    continue;
                }
                let event: Event = serde_json::from_slice(&raw).map_err(|_| Error::Invalid)?;
                if event.writer != id.writer() {
                    return Err(Error::Invalid);
                }
                events.push(event);
            }
            if let Some(cache) = &cache
                && events.len() >= 128
            {
                if let Some(index) = history.block(events.clone(), None)? {
                    let _ = save(cache, &name, key, &aad, &index, &events);
                }
            } else {
                for e in events {
                    history.insert(e)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{LiveHistory, Result, Store, identifier, seal};
    use recursh_core::Event;
    use std::{
        io::{BufWriter, Write},
        time::Instant,
    };

    // Bulk setup isolates search from per-command fsync. Durable capture is measured in tests/scale.rs.
    #[test]
    #[ignore = "million-row synthetic search benchmark"]
    fn million_rows() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = Store::new(tmp.path().join("state"))?;
        let (id, key) = store.reserve()?;
        store.finish(&id, Some(&key))?;
        let mut file = BufWriter::new(store.local_file("journal", true)?);
        let mut pos = 0u64;
        for i in 0..1_000_000i64 {
            let event = Event {
                writer: id.writer().into(),
                id: identifier()?,
                command: format!("echo synthetic {}", i % 10000),
                host: "test".into(),
                session: "test".into(),
                shell: "zsh".into(),
                version: "5".into(),
                executable: "zsh".into(),
                logical: "/bench".into(),
                physical: None,
                start_us: i,
                duration_us: 10,
                exit: 0,
            };
            let raw = serde_json::to_vec(&event).map_err(|_| crate::Error::Invalid)?;
            let frame = seal(&key, &pos.to_le_bytes(), &raw)?;
            let size = u32::try_from(frame.len()).map_err(|_| crate::Error::Invalid)?;
            file.write_all(&size.to_le_bytes())?;
            file.write_all(&frame)?;
            pos += 4 + u64::from(size);
        }
        file.flush()?;
        file.get_ref().sync_all()?;
        store.commit(&key, pos)?;
        for mode in ["build", "reopen"] {
            let start = Instant::now();
            let view =
                LiveHistory::cached(&store, &id, &key, None, Some(tmp.path().join("cache")))?;
            let h = view.history();
            assert_eq!(h.events().len(), 1_000_000);
            assert_eq!(h.recent("echo", 20, true, |_| true)?.len(), 20);
            let first = start.elapsed();
            let mut times = Vec::new();
            for q in ["echo", "synthetic 42", "e", "missing", "9999"]
                .into_iter()
                .cycle()
                .take(100)
            {
                let t = Instant::now();
                std::hint::black_box(h.recent(q, 20, true, |_| true)?);
                times.push(t.elapsed());
            }
            times.sort_unstable();
            writeln!(
                std::io::stdout(),
                "1M {mode} first {first:?} warm p50 {:?} p95 {:?} p99 {:?}",
                times[50],
                times[95],
                times[99]
            )?;
        }
        Ok(())
    }
}
