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
mod directory;
pub use directory::RecentQuery;
mod prefix;

// Each page authenticates its source, ordinal and whether a successor is required.
// Publish page zero last so a partially written set is always a cache miss.
const PAGE: usize = 4 * 1024 * 1024;
struct Pages<'a> {
    cache: &'a Store,
    key: &'a Key,
    name: &'a str,
    source: &'a [u8],
}
impl Pages<'_> {
    fn path(&self, i: usize) -> String {
        if i == 0 {
            self.name.to_owned()
        } else {
            format!("{}.{i}", self.name)
        }
    }
    fn domain(&self, i: usize) -> Vec<u8> {
        [b"pages-v1".as_slice(), self.source, &i.to_le_bytes()].concat()
    }
    fn read(&self) -> Option<Zeroizing<Vec<u8>>> {
        let mut bytes = Zeroizing::new(Vec::new());
        for i in 0..64 {
            let page = load(self.cache, &self.path(i), self.key, &self.domain(i))?;
            let (&more, data) = page.split_first()?;
            match more {
                0 if data.len() <= PAGE => {
                    bytes.extend_from_slice(data);
                    return Some(bytes);
                }
                1 if data.len() == PAGE => bytes.extend_from_slice(data),
                _ => return None,
            }
        }
        None
    }
    fn write(&self, bytes: &[u8]) -> Result<()> {
        let count = bytes.len().div_ceil(PAGE);
        if count > 64 {
            return Ok(());
        }
        for (i, chunk) in bytes.chunks(PAGE).enumerate().rev() {
            let name = self.path(i);
            let aad = self.domain(i);
            let mut data = Zeroizing::new(vec![u8::from(i + 1 < count)]);
            data.extend_from_slice(chunk);
            if load(self.cache, &name, self.key, &aad).as_deref() == Some(&*data) {
                continue;
            }
            self.cache.replace(&name, &seal(self.key, &aad, &data)?)?;
        }
        Ok(())
    }
}

enum BlockRead {
    Cached(u64),
    Decoded,
    Overlap,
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
        let pages = cache.as_ref().map(|cache| Pages {
            cache,
            key,
            name: "imports.block",
            source: &aad,
        });
        if let Some(data) = pages.as_ref().and_then(Pages::read)
            && let Some(reopened) = History::reopen_imports(id.writer(), &data)
        {
            return Ok(reopened);
        }
        let events: Vec<_> = Self::decode_imports(key, &source)?
            .into_values()
            .flatten()
            .collect();
        drop(source);
        if let Some(pages) = pages
            && events.len() >= 128
            && events.iter().all(|e| e.writer == id.writer())
        {
            let (packed, bytes) = History::pack_imports(&events)?;
            let _ = pages.write(&bytes);
            let _ = prefix::save(pages.cache, key, "imports.prefix", &aad, &events);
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
        self.journal_blocks(id, key, end, |start, aad, decode| {
            Self::load_block(cache.as_ref(), id, key, start, aad, decode, history).map(drop)
        })
    }

    fn load_block(
        cache: Option<&Self>,
        id: &Identity,
        key: &Key,
        start: u64,
        aad: &[u8],
        decode: &dyn Fn() -> Result<Vec<Event>>,
        history: &mut History,
    ) -> Result<BlockRead> {
        let name = format!("{start}.block");
        if let Some(data) = cache.and_then(|c| load(c, &name, key, aad))
            && history.reopen(id.writer(), &data)?
        {
            return Ok(BlockRead::Cached(data.len() as u64 + 28));
        }
        let events = decode()?;
        if let Some(cache) = cache
            && events.len() >= 128
        {
            let _ = prefix::save(cache, key, &format!("{start}.prefix"), aad, &events);
            if let Some(data) = history.block(&events)?
                && data.len() as u64 + 28 <= MAX_BYTES
                && let Ok(sealed) = seal(key, aad, &data)
            {
                let _ = cache.replace(&name, &sealed);
            }
        } else {
            let expected = history.len() + events.len();
            for e in events {
                history.insert(e)?;
            }
            if history.len() != expected {
                return Ok(BlockRead::Overlap);
            }
        }
        Ok(BlockRead::Decoded)
    }
    fn journal_blocks(
        &self,
        id: &Identity,
        key: &Key,
        end: u64,
        mut visit: impl FnMut(u64, &[u8], &dyn Fn() -> Result<Vec<Event>>) -> Result<()>,
    ) -> Result<()> {
        if end == 0 {
            return Ok(());
        }
        let mut source = BufReader::with_capacity(128 * 1024, self.local_file("journal", false)?);
        let mut pos = 0;
        let mut consume =
            |block: &JournalBlock| visit(block.start, &block.aad, &|| block.decode(id, key));
        // Keep authentication on every hit. Overlap hashing with reads for large
        // journals, but bound both the worker count and the in-flight ciphertext.
        std::thread::scope(|scope| {
            let mut lanes = std::collections::VecDeque::new();
            if end >= 8 * 1024 * 1024 {
                let cpus = std::thread::available_parallelism().map_or(1, usize::from);
                for _ in 0..cpus.saturating_sub(1).min(3) {
                    let (send, jobs) = std::sync::mpsc::sync_channel::<JournalBlock>(1);
                    let (results, receive) = std::sync::mpsc::sync_channel(1);
                    if std::thread::Builder::new()
                        .spawn_scoped(scope, move || {
                            for mut block in jobs {
                                block.authenticate_source(id);
                                if results.send(block).is_err() {
                                    break;
                                }
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                    lanes.push_back((send, receive, false));
                }
            }
            let mut block = JournalBlock::default();
            // Drain results in submission order even if another worker finishes first.
            while pos < end {
                pos = block.read(&mut source, pos, end)?;
                if let Some((send, receive, busy)) = lanes.pop_front() {
                    let next = if busy {
                        receive.recv().map_err(|_| Error::Invalid)?
                    } else {
                        JournalBlock::default()
                    };
                    send.send(block).map_err(|_| Error::Invalid)?;
                    lanes.push_back((send, receive, true));
                    if busy {
                        consume(&next)?;
                    }
                    block = next;
                } else {
                    block.authenticate_source(id);
                    consume(&block)?;
                }
            }
            for (_, receive, busy) in lanes {
                if busy {
                    consume(&receive.recv().map_err(|_| Error::Invalid)?)?;
                }
            }
            Ok(())
        })
    }
}

#[derive(Default)]
struct JournalBlock {
    start: u64,
    ciphertext: Vec<u8>,
    frames: Vec<(u64, std::ops::Range<usize>)>,
    aad: [u8; 32],
}

impl JournalBlock {
    fn read(&mut self, source: &mut impl Read, mut pos: u64, end: u64) -> Result<u64> {
        self.start = pos;
        self.frames.clear();
        self.ciphertext.clear();
        while pos < end && self.frames.len() < 4096 && pos - self.start < 2 * 1024 * 1024 {
            let mut size = [0; 4];
            source.read_exact(&mut size)?;
            let len = u32::from_le_bytes(size) as usize;
            if len > MAX_FRAME || len as u64 + 4 > end - pos {
                return Err(Error::Invalid);
            }
            self.ciphertext.extend_from_slice(&size);
            let from = self.ciphertext.len();
            self.ciphertext.resize(from + len, 0);
            source.read_exact(&mut self.ciphertext[from..])?;
            self.frames.push((pos, from..from + len));
            pos += 4 + len as u64;
        }
        Ok(pos)
    }
    fn authenticate_source(&mut self, id: &Identity) {
        self.aad = Sha256::new()
            .chain_update(b"recursh-timeline-v4")
            .chain_update(id.writer())
            .chain_update(self.start.to_le_bytes())
            .chain_update(&self.ciphertext)
            .finalize()
            .into();
    }
    fn decode(&self, id: &Identity, key: &Key) -> Result<Vec<Event>> {
        let mut events = Vec::with_capacity(self.frames.len());
        for (offset, frame) in &self.frames {
            let raw = open(key, &offset.to_le_bytes(), &self.ciphertext[frame.clone()])?;
            if raw.first() == Some(&0) {
                continue;
            }
            let event: Event = serde_json::from_slice(&raw).map_err(|_| Error::Invalid)?;
            if event.writer != id.writer() {
                return Err(Error::Invalid);
            }
            events.push(event);
        }
        Ok(events)
    }
}

#[cfg(test)]
pub mod tests {
    use crate::{LiveHistory, Result, Store, identifier, seal};
    use recursh_core::Event;
    use std::{
        io::{BufWriter, Write},
        time::Instant,
    };

    #[test]
    fn cache_pages_require_a_complete_ordered_set() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let cache = Store::new(tmp.path().join("pages"))?;
        let key = crate::Key::default();
        let pages = super::Pages {
            cache: &cache,
            key: &key,
            name: "example",
            source: b"source",
        };
        let data = vec![42; super::PAGE + 100];
        pages.write(&data)?;
        assert_eq!(pages.read().ok_or(crate::Error::Invalid)?.len(), data.len());
        let first = std::fs::read(cache.0.join("example"))?;
        std::fs::write(cache.0.join("example.1"), &first)?;
        assert!(pages.read().is_none());
        pages.write(&data)?;
        assert_eq!(std::fs::read(cache.0.join("example"))?, first);
        assert_eq!(*pages.read().ok_or(crate::Error::Invalid)?, data);
        std::fs::remove_file(cache.0.join("example.1"))?;
        assert!(pages.read().is_none());
        Ok(())
    }

    pub fn populate(
        store: &Store,
        id: &crate::Identity,
        key: &crate::Key,
        count: i64,
        padding: &str,
    ) -> Result<()> {
        let mut file = BufWriter::new(store.local_file("journal", true)?);
        let mut pos = 0u64;
        for i in 0..count {
            let event = Event {
                writer: id.writer().into(),
                id: identifier()?,
                command: format!("echo synthetic {}{padding}", i % 10000),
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

    #[test]
    fn large_journal_preserves_order_and_rejects_corruption() -> Result<()> {
        use std::io::{Seek, SeekFrom};
        let tmp = tempfile::tempdir()?;
        let store = Store::new(tmp.path().join("state"))?;
        let (id, key) = store.reserve()?;
        store.finish(&id, Some(&key))?;
        populate(&store, &id, &key, 4097, &"x".repeat(2304))?;
        let end = store.end(&key)?;
        assert!(end > 8 * 1024 * 1024);
        let mut times = Vec::new();
        store.journal_blocks(&id, &key, end, |_, _, decode| {
            times.extend(decode()?.iter().map(|e| e.start_us));
            Ok(())
        })?;
        assert!(times.into_iter().eq(0..4097));
        let lookup = || store.visit_prefix(&id, &key, tmp.path(), "missing", |_, _| unreachable!());
        assert!(lookup()?);
        let mut file = store.local_file("journal", true)?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&u32::MAX.to_le_bytes())?;
        assert!(lookup().is_err());
        Ok(())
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
            populate(&store, &id, &key, count, "")?;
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
        populate(&store, &id, &key, 1_000_000, "")?;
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
