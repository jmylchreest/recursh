//! Disposable encrypted blocks. Source ciphertext, position and writer bind every hit.
use super::{Error, Event, History, Identity, Key, MAX_FRAME, Result, Store, open, seal};
use sha2::{Digest, Sha256};
use std::{
    io::{BufReader, Read},
    path::Path,
};
use zeroize::Zeroizing;
const MAX_BYTES: u64 = 32 * 1024 * 1024;
fn load(cache: &Store, name: &str, key: &Key, aad: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let file = cache.local_file(name, false).ok()?;
    if file.metadata().ok()?.len() > MAX_BYTES {
        return None;
    }
    let mut buf = Vec::new();
    file.take(MAX_BYTES).read_to_end(&mut buf).ok()?;
    open(key, aad, &buf).ok()
}
impl Store {
    pub(super) fn cached_imports(&self, id: &Identity, key: &Key, root: &Path) -> Result<History> {
        let source = self.import_bytes()?;
        let mut history = History::default();
        if source.is_empty() {
            return Ok(history);
        }
        let cache = Self::new(root.join("timeline-v1").join(id.writer())).ok();
        let aad = Sha256::new()
            .chain_update(b"recursh-import-rows-v4")
            .chain_update(id.writer())
            .chain_update(&source)
            .finalize();
        let name = "imports.block";
        if let Some(data) = cache.as_ref().and_then(|c| load(c, name, key, &aad))
            && let Some(reopened) = History::reopen_imports(id.writer(), &data)
        {
            return Ok(reopened);
        }
        let events: Vec<_> = Self::decode_imports(key, &source)?
            .into_values()
            .flatten()
            .collect();
        drop(source);
        if let Some(cache) = cache
            && events.len() >= 128
            && events.iter().all(|e| e.writer == id.writer())
        {
            let (packed, bytes) = History::pack_imports(&events)?;
            if bytes.len() as u64 + 28 <= MAX_BYTES
                && let Ok(sealed) = seal(key, &aad, &bytes)
            {
                let _ = cache.replace(name, &sealed);
            }
            return Ok(packed);
        }
        for event in events {
            history.insert(event)?;
        }
        Ok(history)
    }

    pub(super) fn load_blocks(
        &self,
        id: &Identity,
        key: &Key,
        end: u64,
        root: &Path,
        history: &mut History,
    ) -> Result<()> {
        // Keep the original path so each v4 write replaces its predecessor.
        // The authenticated domain below, not the directory, selects the format.
        let cache = Self::new(root.join("timeline-v1").join(id.writer())).ok();
        let mut source = BufReader::new(self.local_file("journal", false)?);
        let mut pos = 0;
        let mut ciphertext = Vec::new();
        let mut frames = Vec::new();
        while pos < end {
            let start = pos;
            frames.clear();
            ciphertext.clear();
            let mut hash = Sha256::new();
            hash.update(b"recursh-timeline-v4");
            hash.update(id.writer());
            hash.update(start.to_le_bytes());
            while pos < end && frames.len() < 4096 && pos - start < 2 * 1024 * 1024 {
                let mut size = [0; 4];
                source.read_exact(&mut size)?;
                let len = u32::from_le_bytes(size) as usize;
                if len > MAX_FRAME || len as u64 + 4 > end - pos {
                    return Err(Error::Invalid);
                }
                ciphertext.extend_from_slice(&size);
                let from = ciphertext.len();
                ciphertext.resize(from + len, 0);
                source.read_exact(&mut ciphertext[from..])?;
                frames.push((pos, from..from + len));
                pos += 4 + len as u64;
            }
            let name = format!("{start}.block");
            hash.update(&ciphertext);
            let aad = hash.finalize();
            if let Some(data) = cache.as_ref().and_then(|c| load(c, &name, key, &aad))
                && history.reopen(id.writer(), &data)?
            {
                continue;
            }
            let mut events = Vec::with_capacity(frames.len());
            for (offset, frame) in &frames {
                let raw = open(key, &offset.to_le_bytes(), &ciphertext[frame.clone()])?;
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
                if let Some(data) = history.block(&events)?
                    && data.len() as u64 + 28 <= MAX_BYTES
                    && let Ok(sealed) = seal(key, &aad, &data)
                {
                    let _ = cache.replace(&name, &sealed);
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

    fn populate(store: &Store, id: &crate::Identity, key: &crate::Key, count: i64) -> Result<()> {
        let mut file = BufWriter::new(store.local_file("journal", true)?);
        let mut pos = 0u64;
        for i in 0..count {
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
                user: None,
                start_us: i,
                duration_us: Some(10),
                exit: 0,
            };
            let raw = serde_json::to_vec(&event).map_err(|_| crate::Error::Invalid)?;
            let frame = seal(key, &pos.to_le_bytes(), &raw)?;
            let size = u32::try_from(frame.len()).map_err(|_| crate::Error::Invalid)?;
            file.write_all(&size.to_le_bytes())?;
            file.write_all(&frame)?;
            pos += 4 + u64::from(size);
        }
        file.flush()?;
        file.get_ref().sync_all()?;
        store.commit(key, pos)
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "run under keyctl session with RECURSH_BENCH_BIN"]
    fn suggestion_latency() -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::process::{Command, Stdio};
        let bin = std::env::var("RECURSH_BENCH_BIN")?;
        for count in [10_000, 100_000, 1_000_000] {
            let tmp = tempfile::tempdir()?;
            let root = tmp.path();
            let store = Store::new(root.join("recursh"))?;
            let (id, key) = store.setup(b"synthetic benchmark")?;
            store.set_active(&id, true)?;
            let mut add = Command::new("/usr/bin/keyctl")
                .args(["padd", "user", &id.account(), "@s"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()?;
            add.stdin
                .take()
                .ok_or("no keyring pipe")?
                .write_all(&*key)?;
            assert!(add.wait()?.success());
            populate(&store, &id, &key, count)?;
            let invoke = |args: &[&str]| {
                let mut cmd = Command::new(&bin);
                cmd.env_clear()
                    .env("HOME", root)
                    .env("XDG_STATE_HOME", root)
                    .args(args);
                cmd
            };
            let first = Instant::now();
            assert!(
                invoke(&["history", "--limit", "1"])
                    .output()?
                    .status
                    .success()
            );
            writeln!(
                std::io::stdout(),
                "{count} cold history {:?}",
                first.elapsed()
            )?;
            for prefix in ["echo syn", "echo synthetic 999", "missing"] {
                let mut times = Vec::new();
                let mut failures = 0;
                for _ in 0..10 {
                    let start = Instant::now();
                    let mut proc = invoke(&["__hook", "suggest"])
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .spawn()?;
                    proc.stdin
                        .take()
                        .ok_or("no pipe")?
                        .write_all(prefix.as_bytes())?;
                    let result = proc.wait_with_output()?;
                    times.push(start.elapsed());
                    if result.status.code() == Some(124) {
                        failures += 1;
                        continue;
                    }
                    assert!(result.status.success());
                    assert_eq!(
                        result.stdout.starts_with(prefix.as_bytes()),
                        prefix != "missing"
                    );
                }
                times.sort_unstable();
                writeln!(
                    std::io::stdout(),
                    "{count} {prefix} p50 {:?} max {:?} timeouts {failures}",
                    times[4],
                    times[9]
                )?;
            }
        }
        Ok(())
    }

    // Bulk setup isolates search from per-command fsync. Durable capture is measured in tests/scale.rs.
    #[test]
    #[ignore = "million-row synthetic search benchmark"]
    fn million_rows() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = Store::new(tmp.path().join("state"))?;
        let (id, key) = store.reserve()?;
        store.finish(&id, Some(&key))?;
        populate(&store, &id, &key, 1_000_000)?;
        for mode in ["build", "reopen"] {
            let start = Instant::now();
            let view =
                LiveHistory::cached(&store, &id, &key, None, Some(tmp.path().join("cache")))?;
            let h = view.history();
            assert_eq!(h.len(), 1_000_000);
            assert_eq!(h.search("echo", 20, true)?.len(), 20);
            let first = start.elapsed();
            let mut times = Vec::new();
            for q in ["echo", "synthetic 42", "e", "missing", "9999"]
                .into_iter()
                .cycle()
                .take(100)
            {
                let t = Instant::now();
                std::hint::black_box(h.search(q, 20, true)?);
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
