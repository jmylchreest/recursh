use super::*;
use std::time::Instant;

pub(super) fn peer(root: &Path, name: &str) -> Result<(Store, Identity, Key)> {
    let store = Store::new(root.join(name))?;
    let (id, key) = store.reserve()?;
    store.finish(&id, Some(&key))?;
    store.provision(&id, &key)?;
    Ok((store, id, key))
}

fn trial(rows: usize, padding: usize, limits: BatchLimits, compact: bool) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("exchange");
    let (a, aid, ak) = peer(tmp.path(), "a")?;
    let (b, bid, bk) = peer(tmp.path(), "b")?;
    let writer = a.session(&aid, &ak, &dir)?;
    let reader = b.session(&bid, &bk, &dir)?;
    a.exchange(&aid, &ak, &dir, Operation::CreateGroup)?;
    b.exchange(
        &bid,
        &bk,
        &dir,
        Operation::Join(writer.device.public.fingerprint()?),
    )?;
    a.exchange(
        &aid,
        &ak,
        &dir,
        Operation::Approve(reader.device.public.fingerprint()?),
    )?;
    b.exchange(&bid, &bk, &dir, Operation::Sync)?;
    crate::cache::tests::populate(
        &a,
        &aid,
        &ak,
        i64::try_from(rows).map_err(|_| BAD)?,
        &"x".repeat(padding),
    )?;
    let group = a.group(&ak)?.ok_or(MISSING)?;
    let start = Instant::now();
    writer.sync(group, limits)?;
    let publish_us = start.elapsed().as_micros();
    let start = Instant::now();
    let mut history = History::default();
    b.include_shared(&bid, &bk, &dir, &mut history)?;
    let read_us = start.elapsed().as_micros();
    assert_eq!(history.len(), rows);
    let (files, bytes) = batch_totals(&dir)?;
    if compact {
        let start = Instant::now();
        a.exchange(&aid, &ak, &dir, Operation::Compact { dry_run: false })?;
        let elapsed = start.elapsed().as_micros();
        let start = Instant::now();
        let mut rebuilt = History::default();
        b.include_shared(&bid, &bk, &dir, &mut rebuilt)?;
        let after = start.elapsed().as_micros();
        let (remaining, size) = batch_totals(&dir)?;
        assert_eq!(rebuilt.len(), rows);
        let ids = |h: &History| h.events().map(|e| e.id.to_owned()).collect::<HashSet<_>>();
        assert_eq!(ids(&rebuilt), ids(&history));
        writeln!(
            std::io::stdout(),
            "compact {rows} {files} {remaining} {bytes} {size} {elapsed} {read_us} {after}"
        )?;
        return Ok(());
    }
    writeln!(
        std::io::stdout(),
        "sync {rows} {padding} {} {} {files} {bytes} {publish_us} {read_us}",
        limits.rows,
        limits.bytes
    )?;
    Ok(())
}

fn batch_totals(dir: &Path) -> Result<(usize, u64)> {
    let mut files = 0;
    let mut bytes = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.path().extension().is_some_and(|ext| ext == "batch") {
            files += 1;
            bytes += entry.metadata()?.len();
        }
    }
    Ok((files, bytes))
}

#[test]
#[ignore = "synthetic fragmented history"]
fn compact_batches() -> Result<()> {
    for _ in 0..3 {
        for (count, rows) in [(512, 1), (4096, 12)] {
            trial(
                count,
                0,
                BatchLimits {
                    rows,
                    ..SYNC_LIMITS
                },
                true,
            )?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "synthetic two-device sync benchmark"]
fn sync_batch_sizes() -> Result<()> {
    for round in 0..5 {
        for (rows, padding) in [(1, 0), (48, 0), (4096, 0), (512, 4096)] {
            let mut policies = vec![
                BatchLimits {
                    rows: 12,
                    bytes: 4 * 1024 * 1024,
                },
                SYNC_LIMITS,
            ];
            if rows == 4096 {
                policies.extend([128, 512, 4096].map(|rows| BatchLimits {
                    rows,
                    bytes: 4 * 1024 * 1024,
                }));
            }
            if round % 2 == 1 {
                policies.reverse();
            }
            for limits in policies {
                trial(rows, padding, limits, false)?;
            }
        }
    }
    Ok(())
}

#[test]
fn chunk_boundaries_preserve_all_rows() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (store, id, key) = peer(tmp.path(), "local")?;
    let writer = store.session(&id, &key, &tmp.path().join("exchange"))?;
    crate::cache::tests::populate(&store, &id, &key, 1025, "")?;
    let end = store.end(&key)?;
    let mut seen = Vec::new();
    writer.chunks(0, end, SYNC_LIMITS, |events| {
        seen.push(events.len());
        assert!(encode(events)?.len() <= SYNC_LIMITS.bytes);
        Ok(())
    })?;
    assert_eq!(seen, [1024, 1]);
    writer.chunks(end, end, SYNC_LIMITS, |_| Err(BAD))?;
    Ok(())
}
