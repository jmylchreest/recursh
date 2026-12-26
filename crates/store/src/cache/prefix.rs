//! Sorted literal prefixes for unfiltered, unpaired suggestions. The authoritative
//! ciphertext is checked on every lookup, including misses.
use super::{Digest, Error, Event, Identity, Key, Pages, Path, Result, Sha256, Store, Zeroizing};

fn domain(source: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"recursh-suggest-v1")
        .chain_update(source)
        .finalize()
        .into()
}

pub(super) fn save(
    cache: &Store,
    key: &Key,
    name: &str,
    aad: &[u8],
    events: &[Event],
) -> Result<()> {
    let mut rows: Vec<_> = events
        .iter()
        .filter(|e| {
            e.exit <= 0
                && e.command.len() <= 4096
                && !e.command.chars().any(char::is_control)
                && recursh_core::display(&e.command) == e.command
        })
        .collect();
    rows.sort_unstable_by_key(|e| e.command.as_str());
    let mut data = Zeroizing::new(Vec::new());
    let mut offset = 4 * (rows.len() + 1);
    for e in &rows {
        data.extend_from_slice(
            &u32::try_from(offset)
                .map_err(|_| Error::Invalid)?
                .to_le_bytes(),
        );
        offset += 8 + e.command.len();
    }
    data.extend_from_slice(
        &u32::try_from(offset)
            .map_err(|_| Error::Invalid)?
            .to_le_bytes(),
    );
    for e in rows {
        data.extend_from_slice(&e.start_us.to_le_bytes());
        data.extend_from_slice(e.command.as_bytes());
    }
    Pages {
        cache,
        key,
        name,
        source: &domain(aad),
    }
    .write(&data)
}

fn matches(bytes: &[u8], prefix: &str, emit: &mut impl FnMut(&str, i64)) -> Result<()> {
    let offset = |i: usize| -> Result<usize> {
        let word = bytes
            .get(i * 4..)
            .and_then(|s| s.first_chunk::<4>())
            .ok_or(Error::Invalid)?;
        Ok(u32::from_le_bytes(*word) as usize)
    };
    let row = |i: usize| {
        let (stamp, text) = bytes
            .get(offset(i)?..offset(i + 1)?)
            .and_then(<[u8]>::split_first_chunk::<8>)
            .ok_or(Error::Invalid)?;
        Ok::<_, Error>((
            std::str::from_utf8(text).map_err(|_| Error::Invalid)?,
            i64::from_le_bytes(*stamp),
        ))
    };
    let header = offset(0)?;
    if header < 4 || header > bytes.len() || !header.is_multiple_of(4) {
        return Err(Error::Invalid);
    }
    let count = header / 4 - 1;
    let (mut lo, mut hi) = (0, count);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if row(mid)?.0 <= prefix {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    for i in lo..count {
        let (cmd, stamp) = row(i)?;
        if !cmd.starts_with(prefix) {
            break;
        }
        emit(cmd, stamp);
    }
    Ok(())
}

impl Store {
    /// Visit successful or unknown-status completions. Returns false if a
    /// restored history requires the full identity-aware merge.
    /// # Errors
    /// Discard all candidates on a source, lock or revision error.
    pub fn visit_prefix(
        &self,
        id: &Identity,
        key: &Key,
        root: &Path,
        prefix: &str,
        mut emit: impl FnMut(&str, i64),
    ) -> Result<bool> {
        self.validate(id)?;
        if self.0.join("restored").try_exists()? {
            return Ok(false);
        }
        let end = self.end(key)?;
        let Ok(cache) = Self::new(root.join("timeline-v1").join(id.writer())) else {
            return Ok(false);
        };
        let mut block =
            |name: &str, aad: &[u8], decode: &dyn Fn() -> Result<Vec<Event>>| -> Result<()> {
                let pages = Pages {
                    cache: &cache,
                    key,
                    name,
                    source: &domain(aad),
                };
                if let Some(data) = pages.read() {
                    return matches(&data, prefix, &mut emit);
                }
                let events = decode()?;
                if events.len() >= 128 {
                    let _ = save(&cache, key, name, aad, &events);
                }
                for event in events {
                    let cmd = &event.command;
                    if event.exit <= 0
                        && cmd.len() > prefix.len()
                        && cmd.starts_with(prefix)
                        && cmd.len() <= 4096
                        && recursh_core::display(cmd) == *cmd
                    {
                        emit(cmd, event.start_us);
                    }
                }
                Ok(())
            };
        let imported = self.import_stamp()?;
        let source = self.import_bytes()?;
        if !source.is_empty() {
            let aad = Sha256::new()
                .chain_update(b"recursh-import-rows-v4")
                .chain_update(id.writer())
                .chain_update(&source)
                .finalize();
            block("imports.prefix", &aad, &|| {
                Ok(Self::decode_imports(key, &source)?
                    .into_values()
                    .flatten()
                    .collect())
            })?;
        }
        let mut raw_blocks = Vec::new();
        self.journal_blocks(id, key, end, |start, aad, _| {
            let mut tag = [0u8; 32];
            tag.copy_from_slice(aad);
            raw_blocks.push((start, 0u64, tag));
            Ok(())
        })?;
        for i in 0..raw_blocks.len() {
            let next = if i + 1 < raw_blocks.len() {
                raw_blocks[i + 1].0
            } else {
                end
            };
            raw_blocks[i].1 = next.saturating_sub(raw_blocks[i].0);
        }
        let summaries = super::directory::load_summaries(&cache, id, key, end, &raw_blocks);
        for (start, len, aad) in raw_blocks {
            if summaries
                .as_ref()
                .and_then(|map| map.get(&start))
                .is_some_and(|summary| !summary.may_contain(prefix))
            {
                continue;
            }
            block(&format!("{start}.prefix"), &aad, &|| {
                super::directory::decode_single_block(self, id, key, start, start + len)
            })?;
        }
        self.validate(id)?;
        Ok(self.end(key)? == end
            && self.import_stamp()? == imported
            && !self.0.join("restored").try_exists()?)
    }
}
