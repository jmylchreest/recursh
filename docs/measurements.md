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

### Indicis 0.0.6

On already indexed history, Recursh streams prefix candidates and can narrow fresh fuzzy queries using one required ASCII word of at least three bytes. Recursh still checks every word, applies scope and metadata filters, and ranks matching executions. Pending rows and unindexed imports use the existing scan. The local encrypted prefix cache still takes precedence.

A back-to-back 100,000-command Zsh run measured median query edits of 20.83 ms on the previous binary and 21.81 ms on the updated build. Navigation p95 was 0.13 ms and 0.08 ms respectively. At one million rows the updated warm cache measured 552 ms for the wide prefix, 475 ms for the narrow prefix and 474 ms for a miss, with no timeouts in 30 attempts. These end-to-end tests cover imported history and the local cache. They do not isolate the new candidate stream.

In a separate in-memory comparison, 25 blocks each held four repetitions of 1,000 distinct commands (`git status project-0000` through `git status project-0999`). The prefix `git status project-099` returned 1,000 executions. Across 21 runs, summing the same timestamps took a median 1.89 ms by row scan and 0.68 ms by candidate stream. This excludes loading, decryption and ranking.
