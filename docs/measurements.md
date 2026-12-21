# Local measurements

Linux release builds, 21 December 2026. These runs predate the current Indicis pin. These are individual synthetic runs on a shared machine. They measure local functions, excluding credential lookup, process startup and terminal painting. The OS page cache was not flushed.

## Search

```sh
cargo test --release -p recursh-store --lib million_rows -- --ignored --nocapture
```

The trial writes one synthetic encrypted journal with a bulk commit. Each execution has a unique ID. The 10,000 commands repeat across one million executions. The first result includes opening and searching for the latest 20 distinct matches. Warm timings use 100 queries including a single character and a miss.

| Strategy | First build | Cache reopen | Warm p50 on reopen | Warm p95 | Warm p99 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Layered timeline | 44.44 s | 32.72 s | 0.007 ms | 0.387 ms | 1.334 ms |
| Independent blocks | 18.95 s | 2.17 s | 0.035 ms | 0.651 ms | 1.742 ms |

Appending layers asked Indicis to find replacements in every older layer. Recursh already enforces immutable, unique writer and event pairs. Searching independent blocks avoids those comparisons. The merge uses the same timestamp, writer and event ordering. A block can be skipped only when its newest time is strictly older than the last selected execution. Ties require checking the block.

The upstream benchmark and proposed improvement are in [Indicis issue #3](https://github.com/jmylchreest/indicis/issues/3). First-open latency and peak memory still need work. Every open reads the committed ciphertext and loads event metadata. Next compare authenticated lazy pages against this baseline. Keep the filter-before-deduplication and tie tests.

Use `cargo test --release -p recursh-store --test scale timeline -- --ignored --nocapture` for the separate 100,000-row test with per-record durable writes. Override the count with `RECURSH_BENCH_ROWS`. This exercises the storage API, not the whole shell hook.

In a separate 100k run with the original layered merge, the storage API took 19.7 ms p95 per durable append. Reopening took 719 ms. Warm p95 was 0.177 ms. The run took about 15 minutes, dominated by synchronous writes. Do not compare those absolute numbers with the bulk-loaded million-row case as a scaling ratio.
