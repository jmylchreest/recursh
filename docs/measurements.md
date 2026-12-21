# Local measurements

Linux release builds, 21 December 2026. These synthetic runs used a shared machine. Unless stated otherwise, they measure local functions, excluding credential lookup, process startup and terminal painting. The OS page cache was not flushed.

## Search

```sh
cargo test --release -p recursh-store --lib million_rows -- --ignored --nocapture
```

The trial writes one synthetic encrypted journal with a bulk commit. Each execution has a unique ID. The 10,000 commands repeat across one million executions. The first result includes opening and searching for the latest 20 distinct matches. Warm timings use 100 queries including a single character and a miss.

## Binary cache

Both builds used Indicis 0.0.2. A profiling copy repeated the cache reopen three times in each process. The table shows the median time through the first 20 matches and the peak resident memory over the entire test, including cache construction.

| Layout | Reopen elapsed | Reopen CPU | Peak memory |
| --- | ---: | ---: | ---: |
| JSON cache and owned events (bc267bc) | 4.07 s | 3.10 s | 1,520 MiB |
| Binary cache and borrowed events | 1.51 s | 1.49 s | 475 MiB |

Machine load varied substantially. A separate single-reopen run took 5.86 s and 5.97 s respectively. The reduction in peak memory was consistent. Recursh still reads the committed journal ciphertext and decrypts all cache blocks. Text queries look up execution details only for matching keys.

## Earlier search strategies

The following runs predate Indicis 0.0.2.

| Strategy | First build | Cache reopen | Warm p50 on reopen | Warm p95 | Warm p99 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Layered timeline | 44.44 s | 32.72 s | 0.007 ms | 0.387 ms | 1.334 ms |
| Independent blocks | 18.95 s | 2.17 s | 0.035 ms | 0.651 ms | 1.742 ms |

Appending layers asked Indicis to find replacements in every older layer. Recursh already enforces immutable, unique writer and event pairs. Searching independent blocks avoids those comparisons. The merge uses the same timestamp, writer and event ordering. A block can be skipped only when its newest time is strictly older than the last selected execution. Ties require checking the block.

The upstream benchmark is in [Indicis issue #3](https://github.com/jmylchreest/indicis/issues/3). Recursh now opens groups of up to 256 disjoint segments and merges across groups.

Use `cargo test --release -p recursh-store --test scale timeline -- --ignored --nocapture` for the separate 100,000-row test with per-record durable writes. Override the count with `RECURSH_BENCH_ROWS`. This exercises the storage API, not the whole shell hook.

In a separate 100k run with the original layered merge, the storage API took 19.7 ms p95 per durable append. Reopening took 719 ms. Warm p95 was 0.177 ms. The run took about 15 minutes, dominated by synchronous writes. Do not compare those absolute numbers with the bulk-loaded million-row case as a scaling ratio.

## Shell suggestions and the interactive picker

On Linux, build the release binary and run the benchmark under a disposable session keyring.

```sh
cargo build --release --locked --bin recursh
RECURSH_BENCH_BIN="$PWD/target/release/recursh" keyctl session - cargo test --release --locked -p recursh-store --lib suggestion_latency -- --ignored --nocapture
```

These medians include process startup, key lookup and output. Each cell covers ten calls on a warm synthetic journal with 10,000 distinct commands. The wide prefix matches all executions. The narrow prefix matches commands beginning with `echo synthetic 999`.

| Executions | Wide before | Wide indexed | Narrow before | Narrow indexed | Miss indexed |
| --- | ---: | ---: | ---: | ---: | ---: |
| 10,000 | 27 ms | 11 ms | 24 ms | 8 ms | 8 ms |
| 100,000 | 234 ms | 61 ms | 209 ms | 52 ms | 53 ms |
| 1,000,000 | timeout | 555 ms | timeout | 472 ms | 473 ms |

All 30 original million-row calls reached the one-second deadline. All 30 indexed calls completed. The fast path still reads and hashes the committed source. A cold index build can exceed the deadline.

The 100,000-command Zsh navigation trial measured 20.52 ms median query edits and 0.11 ms p95 navigation. Its broad query matches most commands. A bitmap skips rejected rows as fuzzy queries narrow.

### Parallel journal verification

Using the same Linux hook benchmark above, the installed serial build and a prototype with three hashing workers gave these warm medians over ten calls per prefix. Neither build timed out. The fixture uses synthetic local journal rows, with no shared history or imports.

| Executions | Prefix | Serial | Parallel |
| --- | --- | ---: | ---: |
| 100,000 | Wide | 25.5 ms | 19.0 ms |
| 100,000 | Narrow | 21.0 ms | 16.6 ms |
| 100,000 | Miss | 22.5 ms | 16.0 ms |
| 1,000,000 | Wide | 213.1 ms | 133.0 ms |
| 1,000,000 | Narrow | 189.1 ms | 113.5 ms |
| 1,000,000 | Miss | 197.4 ms | 123.7 ms |

The reader still verifies every committed byte. For journals of at least 8 MiB it overlaps the reads with hashing, using up to three extra threads and four blocks of ciphertext. This trades CPU and memory for latency. Hardware and load differ between trials, so use this paired run for comparison.

### Indicis 0.0.6

On already indexed history, Recursh streams prefix candidates and can narrow fresh fuzzy queries using one required ASCII word of at least three bytes. Recursh still checks every word, applies scope and metadata filters, and ranks matching executions. Pending rows and unindexed imports use the existing scan. The local encrypted prefix cache still takes precedence.

A back-to-back 100,000-command Zsh run measured median query edits of 20.83 ms on the previous binary and 21.81 ms on the updated build. Navigation p95 was 0.13 ms and 0.08 ms respectively. At one million rows the updated warm cache measured 552 ms for the wide prefix, 475 ms for the narrow prefix and 474 ms for a miss, with no timeouts in 30 attempts. These end-to-end tests cover imported history and the local cache. They do not isolate the new candidate stream.

In a separate in-memory comparison, 25 blocks each held four repetitions of 1,000 distinct commands (`git status project-0000` through `git status project-0999`). The prefix `git status project-099` returned 1,000 executions. Across 21 runs, summing the same timestamps took a median 1.89 ms by row scan and 0.68 ms by candidate stream. This excludes loading, decryption and ranking.

## Directory sync batch sizes

Run the two-device benchmark with synthetic journals in a private temporary directory.

```sh
cargo test --release --locked -p recursh-store --lib sync_batch_sizes -- --ignored --nocapture
```

Each output row lists the execution count, extra command bytes, row and byte limits, batch file count, total batch bytes, publication microseconds and peer read microseconds. Each trial starts with a newly paired group. The timed writer processes a pending journal after pairing, including encryption, durable publication, checkpoint and cursor updates. The reader opens a fresh shared view and verifies the execution count. Pairing, capture and network transport are outside the timings.

Linux local directory, five trials per policy with alternating order. Times are medians in milliseconds. The baseline uses 12 rows. The adaptive policy stops at 1,024 rows or 320 KiB of encoded JSON. The other policies use a 4 MiB ceiling.

| Pending commands | Row limit | Files | Batch bytes | Publish (ms) | Read (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 12 | 1 | 7,461 | 6.68 | 2.61 |
| 1 | Adaptive | 1 | 7,455 | 6.42 | 2.39 |
| 48 | 12 | 4 | 53,566 | 14.84 | 4.22 |
| 48 | Adaptive | 1 | 32,727 | 8.34 | 3.34 |
| 4,096 | 12 | 342 | 4,602,776 | 846.34 | 222.37 |
| 4,096 | 128 | 32 | 2,454,242 | 173.38 | 70.79 |
| 4,096 | 512 | 8 | 2,287,912 | 111.60 | 57.78 |
| 4,096 | Adaptive | 4 | 2,260,020 | 89.21 | 55.52 |
| 4,096 | 4,096 | 1 | 2,239,443 | 73.44 | 59.67 |
| 512 with 4 KiB extra each | 12 | 43 | 4,769,629 | 241.64 | 98.69 |
| 512 with 4 KiB extra each | Adaptive | 7 | 4,520,839 | 142.46 | 80.94 |

One file bought a further 16 ms on publication of 4,096 short commands, but saved less than 1% in bytes over four files. The smaller groups limit how much unrelated history a single purge must rewrite. Large individual events stay intact. The policy changes grouping only within each flush. Many isolated captures separated by more than a minute can still create many small files.

## Compaction of published batches

```sh
cargo test --release --locked -p recursh-store --lib compact_batches -- --ignored --nocapture
```

These are medians of three local directory trials using two paired synthetic devices. The fixture forces one or twelve commands per original file to model fragmented history. Each trial reads into a fresh peer view before and after compaction and checks that every event ID survived. Size covers encrypted batch files only. The measurements exclude network transfer and initial publication.

| Executions | Files before → after | Bytes before → after | Peer read before → after | Compaction |
| --- | --- | --- | --- | --- |
| 512 | 512 → 1 | 3,823,806 → 284,131 | 250.37 → 10.95 ms | 209.91 ms |
| 4,096 | 342 → 5 | 4,600,488 → 2,266,981 | 215.54 → 58.34 ms | 233.19 ms |

Compaction groups whole files, so its output can differ from an initial publication of the same executions. A peer must download replacement objects even if it already has the original commands. The benchmark measures full reads, not incremental refreshes.
