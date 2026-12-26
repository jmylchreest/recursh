//! Encrypted per-writer block directory for on-demand timeline loading.
//!
//! The authoritative journal is still scanned and hashed into each block's
//! authentication tag on open, so a corrupt committed journal always fails.
//! Unlike the eager loader, block payloads (`{start}.block`) are decrypted and
//! deserialized only when a query needs them, newest first, under a byte budget.
use super::{Digest, Event, Identity, JournalBlock, Key, Result, Sha256, Store, load};
#[cfg(test)]
use super::{Error, History, MAX_BYTES, seal};
use std::{
    collections::HashMap,
    io::{Seek, SeekFrom},
};
#[cfg(test)]
use std::{collections::HashSet, path::Path};

const DIR_FILE: &str = "timeline.dir";
const DIR_VERSION: u8 = 2;
const BLOOM_BYTES: usize = 1024;
const BLOOM_BITS: usize = BLOOM_BYTES * 8;
const ENTRY_BYTES: usize = 8 + 8 + 8 + 4 + 32 + BLOOM_BYTES; // start, len, newest, count, aad, bloom

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockSummary {
    bits: [u8; BLOOM_BYTES],
}

impl Default for BlockSummary {
    fn default() -> Self {
        Self {
            bits: [0u8; BLOOM_BYTES],
        }
    }
}

fn trigram_hashes(bytes: [u8; 3]) -> (usize, usize) {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x9e37_79b9_7f4a_7c15;
    for b in bytes {
        let lower = u64::from(b.to_ascii_lowercase());
        h1 ^= lower;
        h1 = h1.wrapping_mul(0x0100_0000_01b3);
        h2 = h2
            .wrapping_mul(0x0000_0100_0000_01b3)
            .wrapping_add(lower ^ 0x55);
    }
    #[allow(clippy::cast_possible_truncation)]
    (h1 as usize % BLOOM_BITS, (h2 as usize % BLOOM_BITS) | 1)
}

impl BlockSummary {
    #[cfg(test)]
    fn insert_command(&mut self, command: &str) {
        for window in command.as_bytes().windows(3) {
            let (h1, h2) = trigram_hashes([window[0], window[1], window[2]]);
            for k in 0..3 {
                let bit = h1.wrapping_add(k * h2) % BLOOM_BITS;
                self.bits[bit / 8] |= 1u8 << (bit % 8);
            }
        }
    }

    /// Returns `false` only when no command in the block can contain every
    /// whitespace-separated token of `query` (ASCII case-insensitive).
    #[must_use]
    pub fn may_contain(&self, query: &str) -> bool {
        for token in query.split_whitespace() {
            if token.len() < 3 {
                continue;
            }
            for window in token.as_bytes().windows(3) {
                let (h1, h2) = trigram_hashes([window[0], window[1], window[2]]);
                for k in 0..3 {
                    let bit = h1.wrapping_add(k * h2) % BLOOM_BITS;
                    if (self.bits[bit / 8] & (1u8 << (bit % 8))) == 0 {
                        return false;
                    }
                }
            }
        }
        true
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockEntry {
    pub start: u64,
    pub len: u64,
    pub newest: i64,
    pub count: u32,
    pub aad: [u8; 32],
    pub summary: BlockSummary,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub struct LoadStats {
    pub blocks_total: usize,
    pub blocks_opened: usize,
    pub bytes_decrypted: u64,
    pub pruned_blocks: usize,
    pub skipped_by_summary: usize,
    pub directory_hit: bool,
    pub fell_back_to_journal: usize,
}

#[cfg(test)]
/// On-demand reader backed by an authenticated per-writer block directory.
pub struct BlockDirectory<'a> {
    store: &'a Store,
    cache: Option<Store>,
    id: &'a Identity,
    key: &'a Key,
    end: u64,
    entries: Vec<BlockEntry>,
    opened: HashMap<u64, History>,
    bytes_loaded: u64,
    pub directory_hit: bool,
}

fn dir_aad(writer: &str, end: u64, blocks: &[(u64, u64, [u8; 32])]) -> [u8; 32] {
    let mut h = Sha256::new()
        .chain_update(b"recursh-timeline-dir-v1")
        .chain_update(writer)
        .chain_update(end.to_le_bytes());
    for (start, len, aad) in blocks {
        h.update(start.to_le_bytes());
        h.update(len.to_le_bytes());
        h.update(aad);
    }
    h.finalize().into()
}

#[cfg(test)]
fn encode_dir(entries: &[BlockEntry]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + entries.len() * ENTRY_BYTES);
    out.push(DIR_VERSION);
    let count = u32::try_from(entries.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&count.to_le_bytes());
    for e in entries {
        out.extend_from_slice(&e.start.to_le_bytes());
        out.extend_from_slice(&e.len.to_le_bytes());
        out.extend_from_slice(&e.newest.to_le_bytes());
        out.extend_from_slice(&e.count.to_le_bytes());
        out.extend_from_slice(&e.aad);
        out.extend_from_slice(&e.summary.bits);
    }
    out
}

fn decode_dir(bytes: &[u8], expected: &[(u64, u64, [u8; 32])]) -> Option<Vec<BlockEntry>> {
    let (&version, rest) = bytes.split_first()?;
    if version != DIR_VERSION {
        return None;
    }
    let (count_bytes, mut body) = rest.split_first_chunk::<4>()?;
    let count = u32::from_le_bytes(*count_bytes) as usize;
    if count != expected.len() || body.len() != count * ENTRY_BYTES {
        return None;
    }
    let mut entries = Vec::with_capacity(count);
    for &(exp_start, exp_len, exp_aad) in expected {
        let (chunk, next) = body.split_first_chunk::<ENTRY_BYTES>()?;
        body = next;
        let start = u64::from_le_bytes(chunk[0..8].try_into().ok()?);
        let len = u64::from_le_bytes(chunk[8..16].try_into().ok()?);
        let newest = i64::from_le_bytes(chunk[16..24].try_into().ok()?);
        let row_count = u32::from_le_bytes(chunk[24..28].try_into().ok()?);
        let aad: [u8; 32] = chunk[28..60].try_into().ok()?;
        let bits: [u8; BLOOM_BYTES] = chunk[60..60 + BLOOM_BYTES].try_into().ok()?;
        if start != exp_start || len != exp_len || aad != exp_aad {
            return None;
        }
        entries.push(BlockEntry {
            start,
            len,
            newest,
            count: row_count,
            aad,
            summary: BlockSummary { bits },
        });
    }
    Some(entries)
}

#[cfg(test)]
impl<'a> BlockDirectory<'a> {
    /// Authenticate the committed journal and load (or rebuild) the encrypted
    /// block directory without opening block payloads.
    ///
    /// # Errors
    /// Fails if the journal cannot be verified or is corrupt.
    pub fn open(
        store: &'a Store,
        id: &'a Identity,
        key: &'a Key,
        end: u64,
        root: &Path,
    ) -> Result<Self> {
        let cache = Store::new(root.join("timeline-v1").join(id.writer())).ok();
        let mut raw_blocks = Vec::new();
        store.journal_blocks(id, key, end, |start, aad, _| {
            let mut tag = [0u8; 32];
            tag.copy_from_slice(aad);
            raw_blocks.push((start, 0u64, tag));
            Ok(())
        })?;
        // Compute each block's ciphertext length from adjacent start offsets.
        for i in 0..raw_blocks.len() {
            let next = if i + 1 < raw_blocks.len() {
                raw_blocks[i + 1].0
            } else {
                end
            };
            raw_blocks[i].1 = next.saturating_sub(raw_blocks[i].0);
        }

        let aad = dir_aad(id.writer(), end, &raw_blocks);
        if let Some(cached) = cache.as_ref().and_then(|c| load(c, DIR_FILE, key, &aad))
            && let Some(mut entries) = decode_dir(&cached, &raw_blocks)
        {
            entries.sort_unstable_by(|a, b| {
                b.newest.cmp(&a.newest).then_with(|| b.start.cmp(&a.start))
            });
            return Ok(Self {
                store,
                cache,
                id,
                key,
                end,
                entries,
                opened: HashMap::new(),
                bytes_loaded: 0,
                directory_hit: true,
            });
        }

        // Directory miss or invalid: build metadata from block caches or the
        // authoritative journal, persist the directory, and start with no
        // block payloads retained in memory.
        let mut entries = Vec::with_capacity(raw_blocks.len());
        for (start, len, tag) in raw_blocks {
            let name = format!("{start}.block");
            let mut temp = History::default();
            let loaded = cache
                .as_ref()
                .and_then(|c| load(c, &name, key, &tag))
                .and_then(|data| temp.reopen(id.writer(), &data).ok().filter(|&ok| ok))
                .is_some();
            if !loaded {
                let events = decode_single_block(store, id, key, start, start + len)?;
                if let Some(cache) = &cache
                    && events.len() >= 128
                    && let Some(data) = temp.block(&events)?
                    && data.len() as u64 + 28 <= MAX_BYTES
                    && let Ok(sealed) = seal(key, &tag, &data)
                {
                    let _ = cache.replace(&name, &sealed);
                } else {
                    for e in events {
                        temp.insert(e)?;
                    }
                }
            }
            let mut newest = i64::MIN;
            let mut summary = BlockSummary::default();
            for e in temp.events() {
                newest = newest.max(e.start_us);
                summary.insert_command(e.command);
            }
            let count = u32::try_from(temp.len()).map_err(|_| Error::Invalid)?;
            entries.push(BlockEntry {
                start,
                len,
                newest,
                count,
                aad: tag,
                summary,
            });
        }
        if let Some(cache) = &cache {
            let encoded = encode_dir(&entries);
            if encoded.len() as u64 + 28 <= MAX_BYTES
                && let Ok(sealed) = seal(key, &aad, &encoded)
            {
                let _ = cache.replace(DIR_FILE, &sealed);
            }
        }
        entries
            .sort_unstable_by(|a, b| b.newest.cmp(&a.newest).then_with(|| b.start.cmp(&a.start)));
        Ok(Self {
            store,
            cache,
            id,
            key,
            end,
            entries,
            opened: HashMap::new(),
            bytes_loaded: 0,
            directory_hit: false,
        })
    }

    /// Return the total number of blocks tracked by the directory.
    #[must_use]
    pub const fn block_count(&self) -> usize {
        self.entries.len()
    }

    /// Query newest-first, opening candidate blocks on demand until strictly
    /// older blocks can be pruned or the byte budget is reached.
    ///
    /// # Errors
    /// Fails if a block cannot be verified or decoded.
    pub fn select(
        &mut self,
        text: &str,
        limit: usize,
        distinct: bool,
        byte_budget: u64,
        eligible: impl Fn(&Event) -> bool,
    ) -> Result<(Vec<Event>, LoadStats)> {
        let mut stats = LoadStats {
            blocks_total: self.entries.len(),
            directory_hit: self.directory_hit,
            ..LoadStats::default()
        };
        if limit == 0 || self.entries.is_empty() {
            return Ok((Vec::new(), stats));
        }

        let mut best: Vec<Event> = Vec::new();
        for idx in 0..self.entries.len() {
            let entry = &self.entries[idx];
            if best.len() == limit && best.last().is_some_and(|e| e.start_us > entry.newest) {
                stats.pruned_blocks = self.entries.len() - idx;
                break;
            }
            if !text.is_empty() && !entry.summary.may_contain(text) {
                stats.skipped_by_summary += 1;
                continue;
            }
            let entry = entry.clone();
            if !self.opened.contains_key(&entry.start) {
                // Always allow at least one block when a budget is set so the
                // caller can still inspect the newest history.
                if byte_budget > 0 && self.bytes_loaded > 0 && self.bytes_loaded >= byte_budget {
                    stats.pruned_blocks = self.entries.len() - idx;
                    break;
                }
                let (history, decrypted, fallback) = self.open_block(&entry)?;
                self.bytes_loaded += decrypted;
                stats.bytes_decrypted += decrypted;
                stats.blocks_opened += 1;
                stats.fell_back_to_journal += usize::from(fallback);
                self.opened.insert(entry.start, history);
            }
            let Some(history) = self.opened.get(&entry.start) else {
                continue;
            };
            let hits = history.recent(text, limit, distinct, |e| {
                let owned = Event {
                    writer: e.writer.to_owned(),
                    id: e.id.to_owned(),
                    command: e.command.to_owned(),
                    host: e.host.to_owned(),
                    user: e.user.map(str::to_owned),
                    session: e.session.to_owned(),
                    shell: e.shell.to_owned(),
                    version: e.version.to_owned(),
                    executable: e.executable.to_owned(),
                    logical: e.logical.to_owned(),
                    physical: e.physical.map(str::to_owned),
                    start_us: e.start_us,
                    duration_us: e.duration_us,
                    exit: e.exit,
                };
                eligible(&owned)
            })?;
            if hits.is_empty() {
                continue;
            }
            for e in hits {
                best.push(Event {
                    writer: e.writer.to_owned(),
                    id: e.id.to_owned(),
                    command: e.command.to_owned(),
                    host: e.host.to_owned(),
                    user: e.user.map(str::to_owned),
                    session: e.session.to_owned(),
                    shell: e.shell.to_owned(),
                    version: e.version.to_owned(),
                    executable: e.executable.to_owned(),
                    logical: e.logical.to_owned(),
                    physical: e.physical.map(str::to_owned),
                    start_us: e.start_us,
                    duration_us: e.duration_us,
                    exit: e.exit,
                });
            }
            best.sort_unstable_by(|a, b| {
                b.start_us
                    .cmp(&a.start_us)
                    .then_with(|| a.writer.cmp(&b.writer))
                    .then_with(|| a.id.cmp(&b.id))
            });
            if distinct {
                let mut seen = HashSet::new();
                best.retain(|e| seen.insert(e.command.clone()));
            }
            best.truncate(limit);
        }
        Ok((best, stats))
    }

    fn open_block(&self, entry: &BlockEntry) -> Result<(History, u64, bool)> {
        let name = format!("{}.block", entry.start);
        let mut history = History::default();
        if let Some(cache) = &self.cache
            && let Ok(file) = cache.local_file(&name, false)
            && let Ok(meta) = file.metadata()
            && meta.len() <= MAX_BYTES
            && let Some(data) = load(cache, &name, self.key, &entry.aad)
            && history.reopen(self.id.writer(), &data)?
        {
            return Ok((history, meta.len(), false));
        }
        let events = decode_single_block(
            self.store,
            self.id,
            self.key,
            entry.start,
            (entry.start + entry.len).min(self.end),
        )?;
        for e in events {
            history.insert(e)?;
        }
        Ok((history, entry.len, true))
    }

    /// Visit prefix candidates for shell autocompletion, skipping blocks
    /// whose conservative summary rules out the prefix.
    ///
    /// # Errors
    /// Fails if a candidate block cannot be verified or decoded.
    pub fn visit_prefix(&self, prefix: &str, mut emit: impl FnMut(&str, i64)) -> Result<LoadStats> {
        let mut stats = LoadStats {
            blocks_total: self.entries.len(),
            directory_hit: self.directory_hit,
            ..LoadStats::default()
        };
        for entry in &self.entries {
            if !entry.summary.may_contain(prefix) {
                stats.skipped_by_summary += 1;
                continue;
            }
            let (history, decrypted, fallback) = self.open_block(entry)?;
            stats.bytes_decrypted += decrypted;
            stats.blocks_opened += 1;
            stats.fell_back_to_journal += usize::from(fallback);
            history
                .visit_prefix(prefix, |cand| {
                    if cand.command.len() > prefix.len() && cand.command.len() <= 4096 {
                        emit(cand.command, cand.start_us);
                    }
                })
                .map_err(Error::from)?;
        }
        Ok(stats)
    }

    /// Expose the authenticated end offset this directory covers.
    #[cfg(test)]
    #[must_use]
    pub const fn end(&self) -> u64 {
        self.end
    }
}

pub(super) fn load_summaries(
    cache: &Store,
    id: &Identity,
    key: &Key,
    end: u64,
    raw_blocks: &[(u64, u64, [u8; 32])],
) -> Option<HashMap<u64, BlockSummary>> {
    let aad = dir_aad(id.writer(), end, raw_blocks);
    let cached = load(cache, DIR_FILE, key, &aad)?;
    let entries = decode_dir(&cached, raw_blocks)?;
    Some(entries.into_iter().map(|e| (e.start, e.summary)).collect())
}

pub(super) fn decode_single_block(
    store: &Store,
    id: &Identity,
    key: &Key,
    start: u64,
    block_end: u64,
) -> Result<Vec<Event>> {
    let mut file = store.local_file("journal", false)?;
    file.seek(SeekFrom::Start(start))?;
    let mut block = JournalBlock::default();
    let mut reader = std::io::BufReader::with_capacity(128 * 1024, file);
    block.read(&mut reader, start, block_end)?;
    block.decode(id, key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LiveHistory, cache::tests::populate};
    use std::io::Write;
    use std::time::Instant;

    #[test]
    fn on_demand_matches_eager_and_handles_damage() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let state = tmp.path().join("state");
        let cache_root = tmp.path().join("cache");
        let store = Store::new(state)?;
        let (id, key) = store.reserve()?;
        store.finish(&id, Some(&key))?;
        // 12,000 rows => 3 blocks of 4096/4096/3808.
        populate(&store, &id, &key, 12_000, "")?;
        let end = store.end(&key)?;

        // First open builds cache & directory.
        let eager = LiveHistory::cached(&store, &id, &key, None, Some(cache_root.clone()))?;
        let dir = BlockDirectory::open(&store, &id, &key, end, &cache_root)?;
        assert!(!dir.directory_hit);
        assert_eq!(dir.block_count(), 3);
        assert_eq!(dir.end(), end);

        // Second open hits the encrypted directory.
        let mut dir = BlockDirectory::open(&store, &id, &key, end, &cache_root)?;
        assert!(dir.directory_hit);

        for (query, distinct) in [
            ("", true),
            ("", false),
            ("echo", true),
            ("echo synthetic 999", true),
            ("missing", true),
        ] {
            let expected: Vec<_> = eager
                .history()
                .recent(query, 20, distinct, |_| true)?
                .into_iter()
                .map(|e| (e.writer.to_owned(), e.id.to_owned(), e.start_us))
                .collect();
            let (actual, report) = dir.select(query, 20, distinct, 0, |_| true)?;
            let got: Vec<_> = actual
                .into_iter()
                .map(|e| (e.writer, e.id, e.start_us))
                .collect();
            assert_eq!(
                got, expected,
                "mismatch for query={query:?} distinct={distinct}"
            );
            assert_eq!(report.blocks_total, 3);
        }

        // Broad query on a fresh directory should prune older blocks.
        let mut fresh = BlockDirectory::open(&store, &id, &key, end, &cache_root)?;
        let (_, report) = fresh.select("", 20, true, 0, |_| true)?;
        assert_eq!(report.blocks_opened, 1);
        assert_eq!(report.pruned_blocks, 2);

        // Missing query on a fresh directory should skip all blocks via the Bloom summary.
        let mut fresh_miss = BlockDirectory::open(&store, &id, &key, end, &cache_root)?;
        let (hits, report) = fresh_miss.select("nonexistent-command-xyz", 20, true, 0, |_| true)?;
        assert!(hits.is_empty());
        assert_eq!(report.blocks_opened, 0);
        assert_eq!(report.skipped_by_summary, 3);

        // visit_prefix on a missing prefix should also skip every block.
        let mut visited = 0usize;
        let ps = fresh_miss.visit_prefix("nonexistent-prefix-xyz", |_, _| visited += 1)?;
        assert_eq!(visited, 0);
        assert_eq!(ps.blocks_opened, 0);
        assert_eq!(ps.skipped_by_summary, 3);

        // Store::visit_prefix uses the authenticated directory summaries when present
        // and matches results across valid and corrupt directory states.
        let mut with_dir = Vec::new();
        assert!(
            store.visit_prefix(&id, &key, &cache_root, "echo synthetic 999", |cmd, ts| {
                with_dir.push((cmd.to_owned(), ts));
            })?
        );
        let mut miss_count = 0usize;
        assert!(
            store.visit_prefix(&id, &key, &cache_root, "nonexistent-prefix-xyz", |_, _| {
                miss_count += 1;
            })?
        );
        assert_eq!(miss_count, 0);

        // Corrupt timeline.dir: must safely rebuild and match results.
        let dir_path = cache_root
            .join("timeline-v1")
            .join(id.writer())
            .join(DIR_FILE);
        std::fs::write(&dir_path, b"corrupt directory bytes")?;
        let mut without_dir = Vec::new();
        assert!(
            store.visit_prefix(&id, &key, &cache_root, "echo synthetic 999", |cmd, ts| {
                without_dir.push((cmd.to_owned(), ts));
            })?
        );
        with_dir.sort();
        without_dir.sort();
        assert_eq!(with_dir, without_dir);
        assert_ne!(with_dir.len(), 0);

        let mut rebuilt = BlockDirectory::open(&store, &id, &key, end, &cache_root)?;
        assert!(!rebuilt.directory_hit);
        let (hits, _) = rebuilt.select("", 20, true, 0, |_| true)?;
        assert_eq!(hits.len(), 20);

        // Remove newest .block cache file: must fall back to decoding just that block.
        let newest_start = rebuilt.entries[0].start;
        let block_path = cache_root
            .join("timeline-v1")
            .join(id.writer())
            .join(format!("{newest_start}.block"));
        std::fs::remove_file(&block_path)?;
        let mut missing_block = BlockDirectory::open(&store, &id, &key, end, &cache_root)?;
        let (hits, report) = missing_block.select("", 20, true, 0, |_| true)?;
        assert_eq!(hits.len(), 20);
        assert_eq!(report.fell_back_to_journal, 1);

        // Corrupt committed journal: open MUST fail.
        let mut jf = store.local_file("journal", true)?;
        jf.seek(SeekFrom::Start(0))?;
        jf.write_all(&u32::MAX.to_le_bytes())?;
        assert!(BlockDirectory::open(&store, &id, &key, end, &cache_root).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "on-demand vs eager timeline benchmark"]
    fn benchmark_on_demand() -> Result<()> {
        let count: i64 = std::env::var("RECURSH_BENCH_ROWS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(100_000);
        let tmp = tempfile::tempdir()?;
        let store = Store::new(tmp.path().join("state"))?;
        let cache_root = tmp.path().join("cache");
        let (id, key) = store.reserve()?;
        store.finish(&id, Some(&key))?;
        populate(&store, &id, &key, count, "")?;
        let end = store.end(&key)?;

        // Warm both eager caches and directory.
        let _ = LiveHistory::cached(&store, &id, &key, None, Some(cache_root.clone()))?;
        let _ = BlockDirectory::open(&store, &id, &key, end, &cache_root)?;

        // Measure eager reopen + first 20 distinct hits.
        let t0 = Instant::now();
        let eager = LiveHistory::cached(&store, &id, &key, None, Some(cache_root.clone()))?;
        let eager_hits = eager.history().search("", 20, true)?;
        let eager_elapsed = t0.elapsed();
        assert_eq!(eager_hits.len(), 20);

        // Measure on-demand open + first 20 distinct hits.
        let t1 = Instant::now();
        let mut dir = BlockDirectory::open(&store, &id, &key, end, &cache_root)?;
        let (hits, stats) = dir.select("", 20, true, 0, |_| true)?;
        let od_elapsed = t1.elapsed();
        assert_eq!(hits.len(), 20);
        writeln!(
            std::io::stdout(),
            "rows={count} eager_first={eager_elapsed:?} on_demand_first={od_elapsed:?} dir_hit={} blocks={}/{} pruned={} bytes_decrypted={}",
            stats.directory_hit,
            stats.blocks_opened,
            stats.blocks_total,
            stats.pruned_blocks,
            stats.bytes_decrypted
        )?;

        for query in ["echo", "echo synthetic 999", "nonexistent-command-xyz"] {
            let t = Instant::now();
            let (qh, qs) = dir.select(query, 20, true, 0, |_| true)?;
            writeln!(
                std::io::stdout(),
                "  select={query:?} hits={} elapsed={:?} opened={}/{} pruned={} skipped_summary={} bytes_decrypted={}",
                qh.len(),
                t.elapsed(),
                qs.blocks_opened,
                qs.blocks_total,
                qs.pruned_blocks,
                qs.skipped_by_summary,
                qs.bytes_decrypted
            )?;
        }
        for prefix in ["echo syn", "echo synthetic 999", "nonexistent-prefix-xyz"] {
            let t = Instant::now();
            let mut n = 0usize;
            let ps = dir.visit_prefix(prefix, |_, _| n += 1)?;
            writeln!(
                std::io::stdout(),
                "  prefix={prefix:?} hits={n} elapsed={:?} opened={}/{} skipped_summary={} bytes_decrypted={}",
                t.elapsed(),
                ps.blocks_opened,
                ps.blocks_total,
                ps.skipped_by_summary,
                ps.bytes_decrypted
            )?;
        }
        Ok(())
    }
}
