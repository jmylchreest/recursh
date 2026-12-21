# Local measurements

Linux release builds, 21 December 2026. These synthetic runs used a shared machine. They measure local functions, excluding credential lookup, process startup and terminal painting. The OS page cache was not flushed.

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
