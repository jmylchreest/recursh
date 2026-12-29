//! Encrypted per-writer block directory for on-demand timeline loading.
//!
//! The authoritative journal is still scanned and hashed into each block's
//! authentication tag on open, so a corrupt committed journal always fails.
//! Unlike the eager loader, block payloads (`{start}.block`) are decrypted and
//! deserialized only when a query needs them, newest first, one block at a time.
use super::{BlockRead, Error, History, MAX_BYTES, seal};
use super::{Digest, Event, Identity, JournalBlock, Key, Result, Sha256, Store, load};
use recursh_core::EventRef;
use std::{
    collections::HashMap,
    io::{Seek, SeekFrom},
};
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

#[derive(Clone, Copy, Debug, Default)]
pub struct LoadStats {
    pub blocks_opened: usize,
    pub bytes_decrypted: u64,
    pub pruned_blocks: usize,
    pub skipped_by_summary: usize,
    pub fell_back_to_journal: usize,
}

/// On-demand reader backed by an authenticated per-writer block directory.
pub struct BlockDirectory<'a> {
    store: &'a Store,
    cache: Option<Store>,
    id: &'a Identity,
    key: &'a Key,
    end: u64,
    entries: Vec<BlockEntry>,
    rebuilt: Option<History>,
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

type Tag = (u64, u64, [u8; 32]);
impl BlockEntry {
    fn summarize(history: &History, before: usize, (start, len, tag): Tag) -> Result<Self> {
        let added = history.len() - before;
        let mut newest = i64::MIN;
        let mut summary = BlockSummary::default();
        for e in history.candidates().rev().take(added) {
            newest = newest.max(e.start_us);
            summary.insert_command(e.command);
        }
        let count = u32::try_from(added).map_err(|_| Error::Invalid)?;
        Ok(Self {
            start,
            len,
            newest,
            count,
            aad: tag,
            summary,
        })
    }
}

const PREFIX_FILE: &str = "timeline.fixed";

fn fixed_aad(writer: &str, end: u64, blocks: &[Tag]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"recursh-fixed-blocks-v1")
        .chain_update(dir_aad(writer, end, blocks))
        .finalize()
        .into()
}

fn fingerprint(id: &str) -> [u8; 8] {
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&Sha256::digest(id.as_bytes())[..8]);
    bytes
}

// Only the last block normally changes after capture. Fingerprint hits
// (including collisions) require the full cross-block identity check.
fn save_fixed(cache: &Store, key: &Key, aad: &[u8], entries: &[BlockEntry], history: &History) {
    if 5 + entries.len() as u64 * ENTRY_BYTES as u64 + history.len() as u64 * 8 + 28 > MAX_BYTES {
        return;
    }
    let mut ids = zeroize::Zeroizing::new(
        history
            .candidates()
            .map(|e| fingerprint(e.id))
            .collect::<Vec<_>>(),
    );
    ids.sort_unstable();
    let mut bytes = zeroize::Zeroizing::new(encode_dir(entries));
    bytes.extend_from_slice(ids.as_flattened());
    if let Ok(data) = seal(key, aad, &bytes) {
        let _ = cache.replace(PREFIX_FILE, &data);
    }
}

fn load_fixed(
    cache: &Store,
    key: &Key,
    aad: &[u8],
    blocks: &[Tag],
    tail: &History,
) -> Option<Vec<BlockEntry>> {
    let data = load(cache, PREFIX_FILE, key, aad)?;
    let (dir, ids) = data.split_at_checked(5 + blocks.len() * ENTRY_BYTES)?;
    let entries = decode_dir(dir, blocks)?;
    let (keys, rest) = ids.as_chunks::<8>();
    if !rest.is_empty()
        || keys.len() != entries.iter().map(|e| e.count as usize).sum::<usize>()
        || tail
            .candidates()
            .any(|e| keys.binary_search(&fingerprint(e.id)).is_ok())
    {
        return None;
    }
    Some(entries)
}

impl<'a> BlockDirectory<'a> {
    /// Authenticate the committed journal and load (or rebuild) the encrypted
    /// block directory. Exact hits leave all block payloads unopened.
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
        let raw_blocks = store.block_tags(id, key, end)?;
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
                rebuilt: None,
            });
        }

        let mut history = History::default();
        let mut entries = Vec::with_capacity(raw_blocks.len());
        let mut reused = false;
        // An identical repeated key is a no-op in a merged history. Opening
        // such blocks independently would expose the same execution twice.
        let disjoint = std::cell::Cell::new(true);
        let append = |history: &mut History, (start, len, tag): Tag| -> Result<BlockEntry> {
            let before = history.len();
            let source = Store::load_block(
                cache.as_ref(),
                id,
                key,
                start,
                &tag,
                &|| decode_checked(store, id, key, start, len, &tag),
                history,
            )?;
            if matches!(source, BlockRead::Overlap) {
                disjoint.set(false);
            }
            BlockEntry::summarize(history, before, (start, len, tag))
        };
        if let Some((&last, fixed)) = raw_blocks.split_last() {
            let prefix = fixed_aad(id.writer(), last.0, fixed);
            if !fixed.is_empty()
                && let Some(cache) = &cache
                && cache.0.join(PREFIX_FILE).exists()
            {
                let mut tail = History::default();
                let entry = append(&mut tail, last)?;
                if let Some(mut previous) = load_fixed(cache, key, &prefix, fixed, &tail) {
                    previous.push(entry);
                    entries = previous;
                    reused = true;
                }
            }
            if !reused {
                for &tag in fixed {
                    entries.push(append(&mut history, tag)?);
                }
                if disjoint.get()
                    && !fixed.is_empty()
                    && let Some(cache) = &cache
                {
                    save_fixed(cache, key, &prefix, &entries, &history);
                }
                entries.push(append(&mut history, last)?);
            }
        }
        if disjoint.get()
            && let Some(cache) = &cache
        {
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
            rebuilt: (!reused).then_some(history),
        })
    }

    /// Return the total number of blocks tracked by the directory.
    #[must_use]
    #[cfg(test)]
    pub const fn block_count(&self) -> usize {
        self.entries.len()
    }

    /// Query newest-first, opening candidate blocks on demand until strictly
    /// older blocks can be pruned by timestamp.
    ///
    /// # Errors
    /// Fails if a block cannot be verified or decoded.
    pub fn select(
        &self,
        text: &str,
        limit: usize,
        distinct: bool,
        eligible: impl Fn(&EventRef<'_>) -> bool,
    ) -> Result<(Vec<Event>, LoadStats)> {
        let mut stats = LoadStats::default();
        if limit == 0 || self.entries.is_empty() {
            return Ok((Vec::new(), stats));
        }

        let search = |history: &History| -> Result<Vec<Event>> {
            Ok(history
                .recent(text, limit, distinct, &eligible)?
                .into_iter()
                .map(owned)
                .collect())
        };
        if let Some(history) = &self.rebuilt {
            return Ok((search(history)?, stats));
        }
        let mut best: Vec<Event> = Vec::new();
        for (idx, entry) in self.entries.iter().enumerate() {
            if best.len() == limit && best.last().is_some_and(|e| e.start_us > entry.newest) {
                stats.pruned_blocks = self.entries.len() - idx;
                break;
            }
            if entry.count == 0 || (!text.is_empty() && !entry.summary.may_contain(text)) {
                stats.skipped_by_summary += 1;
                continue;
            }
            let (history, decrypted, fallback) = self.open_block(entry)?;
            stats.bytes_decrypted += decrypted;
            stats.blocks_opened += 1;
            stats.fell_back_to_journal += usize::from(fallback);
            let hits = search(&history)?;
            if hits.is_empty() {
                continue;
            }
            if best.is_empty() {
                best = hits;
                continue;
            }
            best.extend(hits);
            best.sort_unstable_by(|a, b| {
                b.start_us
                    .cmp(&a.start_us)
                    .then_with(|| a.writer.cmp(&b.writer))
                    .then_with(|| a.id.cmp(&b.id))
            });
            if distinct {
                let mut seen = HashSet::new();
                let keep: Vec<_> = best
                    .iter()
                    .map(|e| seen.insert(e.command.as_str()))
                    .collect();
                let mut keep = keep.into_iter();
                best.retain(|_| keep.next() == Some(true));
            }
            best.truncate(limit);
        }
        if stats.blocks_opened == 0 {
            History::validate_literal(text, limit)?;
        }
        Ok((best, stats))
    }

    fn open_block(&self, entry: &BlockEntry) -> Result<(History, u64, bool)> {
        let mut history = History::default();
        let source = Store::load_block(
            self.cache.as_ref(),
            self.id,
            self.key,
            entry.start,
            &entry.aad,
            &|| {
                decode_checked(
                    self.store,
                    self.id,
                    self.key,
                    entry.start,
                    entry.len,
                    &entry.aad,
                )
            },
            &mut history,
        )?;
        match source {
            BlockRead::Cached(bytes) => Ok((history, bytes, false)),
            BlockRead::Decoded | BlockRead::Overlap => Ok((history, entry.len, true)),
        }
    }

    /// Visit prefix candidates for shell autocompletion, skipping blocks
    /// whose conservative summary rules out the prefix.
    ///
    /// # Errors
    /// Fails if a candidate block cannot be verified or decoded.
    #[cfg(test)]
    pub fn visit_prefix(&self, prefix: &str, mut emit: impl FnMut(&str, i64)) -> Result<LoadStats> {
        let mut stats = LoadStats::default();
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
    #[must_use]
    #[cfg(test)]
    pub const fn end(&self) -> u64 {
        self.end
    }
}

fn owned(e: EventRef<'_>) -> Event {
    Event {
        writer: e.writer.into(),
        id: e.id.into(),
        command: e.command.into(),
        host: e.host.into(),
        user: e.user.map(str::to_owned),
        session: e.session.into(),
        shell: e.shell.into(),
        version: e.version.into(),
        executable: e.executable.into(),
        logical: e.logical.into(),
        physical: e.physical.map(str::to_owned),
        start_us: e.start_us,
        duration_us: e.duration_us,
        exit: e.exit,
    }
}

/// A most-recent literal search over the local journal.
#[derive(Clone, Copy)]
pub struct RecentQuery<'a> {
    pub text: &'a str,
    pub limit: usize,
    pub distinct: bool,
}

impl Store {
    pub(super) fn block_tags(
        &self,
        id: &Identity,
        key: &Key,
        end: u64,
    ) -> Result<Vec<(u64, u64, [u8; 32])>> {
        let mut blocks = Vec::new();
        self.journal_blocks(id, key, end, |start, aad, _| {
            let mut tag = [0; 32];
            tag.copy_from_slice(aad);
            blocks.push((start, 0, tag));
            Ok(())
        })?;
        let mut next = end;
        for (start, len, _) in blocks.iter_mut().rev() {
            *len = next - *start;
            next = *start;
        }
        Ok(blocks)
    }

    /// Returns None for small journals, a changed snapshot or additional local sources.
    /// # Errors
    /// Rejects damaged journals and changes to the installation during search.
    pub fn local_recent(
        &self,
        id: &Identity,
        key: &Key,
        root: &Path,
        query: RecentQuery<'_>,
        eligible: impl Fn(&EventRef<'_>) -> bool,
    ) -> Result<Option<Vec<Event>>> {
        self.validate(id)?;
        let other_sources = || -> Result<bool> {
            Ok(self.import_stamp()?.is_some() || self.0.join("restored").try_exists()?)
        };
        if other_sources()? {
            return Ok(None);
        }
        let end = self.end(key)?;
        // Small journals typically fit in a single block. The regular loader can
        // search it directly without a directory read or a second pass.
        if end < 1024 * 1024 {
            return Ok(None);
        }
        let directory = BlockDirectory::open(self, id, key, end, root)?;
        let (rows, _) = directory.select(query.text, query.limit, query.distinct, eligible)?;
        self.validate(id)?;
        Ok((self.end(key)? == directory.end && !other_sources()?).then_some(rows))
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

pub(super) fn decode_checked(
    store: &Store,
    id: &Identity,
    key: &Key,
    start: u64,
    len: u64,
    tag: &[u8; 32],
) -> Result<Vec<Event>> {
    let mut file = store.local_file("journal", false)?;
    file.seek(SeekFrom::Start(start))?;
    let mut block = JournalBlock::default();
    let mut reader = std::io::BufReader::with_capacity(128 * 1024, file);
    let end = start + len;
    let read_end = block.read(&mut reader, start, end)?;
    block.authenticate_source(id);
    if read_end != end || &block.aad != tag {
        return Err(Error::Changed);
    }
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
        assert!(dir.rebuilt.is_some());
        assert_eq!(dir.block_count(), 3);
        assert_eq!(dir.end(), end);

        // Second open hits the encrypted directory.
        let dir = BlockDirectory::open(&store, &id, &key, end, &cache_root)?;
        assert!(dir.rebuilt.is_none());

        for (query, distinct) in [
            ("", true),
            ("", false),
            ("echo", true),
            ("echo synthetic 999", true),
            ("missing", true),
        ] {
            let expected = eager.history().search(query, 20, distinct)?;
            let (actual, _) = dir.select(query, 20, distinct, |_| true)?;
            assert!(
                actual.iter().map(Event::view).eq(expected),
                "mismatch for query={query:?} distinct={distinct}"
            );
        }

        // Broad query on a fresh directory should prune older blocks.
        let fresh = BlockDirectory::open(&store, &id, &key, end, &cache_root)?;
        let (_, report) = fresh.select("", 20, true, |_| true)?;
        assert_eq!(report.blocks_opened, 1);
        assert_eq!(report.pruned_blocks, 2);

        // Missing query on a fresh directory should skip all blocks via the Bloom summary.
        let fresh_miss = BlockDirectory::open(&store, &id, &key, end, &cache_root)?;
        let (hits, report) = fresh_miss.select("nonexistent-command-xyz", 20, true, |_| true)?;
        assert!(hits.is_empty());
        assert_eq!(report.blocks_opened, 0);
        assert_eq!(report.skipped_by_summary, 3);
        assert!(
            fresh_miss
                .select(&"x".repeat(4097), 20, true, |_| true)
                .is_err()
        );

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

        let rebuilt = BlockDirectory::open(&store, &id, &key, end, &cache_root)?;
        assert!(rebuilt.rebuilt.is_none());
        let (hits, _) = rebuilt.select("", 20, true, |_| true)?;
        assert_eq!(hits.len(), 20);

        // Remove newest .block cache file: must fall back to decoding just that block.
        let newest_start = rebuilt.entries[0].start;
        let block_path = cache_root
            .join("timeline-v1")
            .join(id.writer())
            .join(format!("{newest_start}.block"));
        std::fs::remove_file(&block_path)?;
        let missing_block = BlockDirectory::open(&store, &id, &key, end, &cache_root)?;
        let (hits, report) = missing_block.select("", 20, true, |_| true)?;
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
    fn local_page_after_append_preserves_filters_and_ties() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = Store::new(tmp.path().join("state"))?;
        let root = tmp.path().join("cache");
        let (id, key) = store.reserve()?;
        store.finish(&id, Some(&key))?;
        populate(&store, &id, &key, 5000, "")?;
        let query = RecentQuery {
            text: "synthetic",
            limit: 3,
            distinct: true,
        };
        let read = || {
            store
                .local_recent(&id, &key, &root, query, |e| e.exit == 0)?
                .ok_or(Error::Invalid)
        };
        let first = read()?;
        let mut event = first[0].clone();
        event.id = crate::identifier()?;
        event.exit = 1;
        event.start_us += 1;
        store.append(&id, &key, &event)?;
        let updated = BlockDirectory::open(&store, &id, &key, store.end(&key)?, &root)?;
        assert!(updated.rebuilt.is_none());
        assert!(read()? == first);
        assert!(
            store
                .local_recent(&id, &key, &root, query, |_| true)?
                .ok_or(Error::Invalid)?[0]
                == event
        );
        let mut tied = event;
        tied.start_us = 4095;
        tied.command = "echo synthetic tied".into();
        tied.id = "0000".into();
        tied.exit = 0;
        store.append(&id, &key, &tied)?;
        let filtered = || {
            store
                .local_recent(&id, &key, &root, RecentQuery { limit: 1, ..query }, |e| {
                    e.start_us <= 4095
                })?
                .ok_or(Error::Invalid)
        };
        assert!(filtered()? == [tied.clone()]);
        assert!(filtered()? == [tied.clone()]);
        store.import(&id, &key, vec![tied], false)?;
        assert!(
            store
                .local_recent(&id, &key, &root, query, |_| true)?
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn same_length_purge_invalidates_both_directories() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = Store::new(tmp.path().join("state"))?;
        let root = tmp.path().join("cache");
        let (id, key) = store.reserve()?;
        store.finish(&id, Some(&key))?;
        store.provision(&id, &key)?;
        populate(&store, &id, &key, 5000, "")?;
        let query = RecentQuery {
            text: "synthetic",
            limit: 1,
            distinct: false,
        };
        let read = |id: &Identity| {
            store
                .local_recent(id, &key, &root, query, |e| e.start_us == 1)?
                .ok_or(Error::Invalid)
        };
        let first = read(&id)?;
        let end = store.end(&key)?;
        store.exchange(
            &id,
            &key,
            tmp.path(),
            crate::exchange::Operation::Purge(first[0].id.clone(), false),
        )?;
        assert_eq!(end, store.end(&key)?);
        assert!(read(&id).is_err());
        let current = store.identity()?;
        assert!(read(&current)?.is_empty());
        assert!(read(&current)?.is_empty());
        Ok(())
    }

    #[test]
    fn repeated_identity_in_a_short_tail_is_still_one_execution() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = Store::new(tmp.path().join("state"))?;
        let root = tmp.path().join("cache");
        let (id, key) = store.reserve()?;
        store.finish(&id, Some(&key))?;
        populate(&store, &id, &key, 4096, "")?;
        let query = RecentQuery {
            text: "",
            limit: 3,
            distinct: false,
        };
        let read = || {
            store
                .local_recent(&id, &key, &root, query, |e| e.start_us == 1)?
                .ok_or(Error::Invalid)
        };
        let first = read()?;
        let mut event = first[0].clone();
        store.append(&id, &key, &event)?;
        event.start_us = 5000;
        event.id = crate::identifier()?;
        store.append(&id, &key, &event)?;
        assert!(read()? == first);
        assert!(read()? == first);
        Ok(())
    }

    #[test]
    fn appended_conflict_with_older_block_requires_full_validation() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = Store::new(tmp.path().join("state"))?;
        let root = tmp.path().join("cache");
        let (id, key) = store.reserve()?;
        store.finish(&id, Some(&key))?;
        populate(&store, &id, &key, 5000, "")?;
        let query = RecentQuery {
            text: "",
            limit: 1,
            distinct: false,
        };
        let mut old = store
            .local_recent(&id, &key, &root, query, |e| e.start_us == 1)?
            .ok_or(Error::Invalid)?
            .remove(0);
        old.command = "echo conflicting execution".into();
        store.append(&id, &key, &old)?;
        assert!(
            store
                .local_recent(&id, &key, &root, query, |_| true)
                .is_err()
        );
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
        let dir = BlockDirectory::open(&store, &id, &key, end, &cache_root)?;
        let (hits, stats) = dir.select("", 20, true, |_| true)?;
        let od_elapsed = t1.elapsed();
        assert!(hits.iter().map(Event::view).eq(eager_hits.iter().copied()));
        writeln!(
            std::io::stdout(),
            "rows={count} eager_first={eager_elapsed:?} on_demand_first={od_elapsed:?} dir_hit={} blocks={}/{} pruned={} bytes_decrypted={}",
            dir.rebuilt.is_none(),
            stats.blocks_opened,
            dir.block_count(),
            stats.pruned_blocks,
            stats.bytes_decrypted
        )?;

        for query in ["echo", "echo synthetic 999", "nonexistent-command-xyz"] {
            let t = Instant::now();
            let (qh, qs) = dir.select(query, 20, true, |_| true)?;
            writeln!(
                std::io::stdout(),
                "  select={query:?} hits={} elapsed={:?} opened={}/{} pruned={} skipped_summary={} bytes_decrypted={}",
                qh.len(),
                t.elapsed(),
                qs.blocks_opened,
                dir.block_count(),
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
                dir.block_count(),
                ps.skipped_by_summary,
                ps.bytes_decrypted
            )?;
        }
        let mut appended = hits[0].clone();
        appended.start_us += 1;
        appended.id = crate::identifier()?;
        store.append(&id, &key, &appended)?;
        let start = Instant::now();
        let updated = store
            .local_recent(
                &id,
                &key,
                &cache_root,
                RecentQuery {
                    text: "",
                    limit: 20,
                    distinct: true,
                },
                |_| true,
            )?
            .ok_or(Error::Invalid)?;
        let elapsed = start.elapsed();
        assert!(updated[0] == appended);
        writeln!(std::io::stdout(), "after_append={elapsed:?}")?;

        Ok(())
    }
}
