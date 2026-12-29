# Contributing to Recursh

Use Rust 1.97 or newer with rustfmt and Clippy. Run these commands from the repository root. Cargo fetches the exact [Indicis](https://github.com/jmylchreest/indicis) commit pinned in Cargo.lock.

```sh
./dev picker           # Compare picker styles with disposable history
./dev demo --plain     # Smoke test without opening a journal
cargo test -p recursh-core --locked
./dev check            # Formatting, Clippy and all workspace tests
```

Run `./dev picker` to mirror one query and cursor across inline, compact and expanded prompts. A true-colour terminal with at least 26 rows shows all four Aurora effects with padding and spacing. Fine keeps its padding down to 16 rows. `Fine RGB` indicates a pixel image and `Fine 2x2` indicates quadrant glyphs. Use `./dev picker --single` for the full expanded picker with your settings. Try `git sta`, press Ctrl-F to change matching mode or F3 to switch layouts. Escape closes the preview. It uses a temporary history store. Pressing Enter in F2 saves your real picker settings. Selecting a command closes the preview without running it. Use `NO_COLOR=1 ./dev picker` to try plain text.

For a quick edit cycle, run `cargo check --locked` or `cargo run --locked -- --help`. The CLI lives in `crates/cli`, event validation and search in `crates/core`, and storage and sharing in `crates/store`. Shell hooks live in `integrations`.

On Linux, `./dev shells` runs integration tests in disposable homes with isolated credentials. It needs Python 3, Zsh, Bash, Fish, keyutils, D-Bus and gnome-keyring. Use synthetic history in tests and examples.

Run `./dev navigation` on Linux to measure the release build in a Zsh pseudo-terminal. It times edits against 10,000 synthetic commands (100,000 with `--large`), checks the selected row during key repeats and reversals, and verifies the final shell buffer. Times include widget output up to the selected directory, excluding terminal painting.

To measure index loading and search separately from disk and encryption, run the synthetic history benchmark. It reports the first query and median warm searches in microseconds. Set `RECURSH_BENCH_ROWS` to change the default of 100,000 executions.

```sh
cargo test --locked --release -p recursh-core --test timeline -- --ignored --nocapture
RECURSH_BENCH_INTERLEAVED=1 cargo test --locked --release -p recursh-core --test timeline -- --ignored --nocapture
```

## Git hooks

Run `./dev hooks` to enable Husky and import project decisions. The CLI test dependency `husky-rs` also sets the local Git hooks path to `.husky` when built. If you manage your own hooks, set `NO_HUSKY_HOOKS=1` before building test targets.

The pre-commit hook checks formatting and Clippy when Rust files or Cargo inputs change. It runs Gitleaks on the staged diff when installed. Gitleaks is required when committing shared Aide records.

Aide is optional. With a local store, the hook exports and stages decisions before scanning. Checkout, merge and rewrite hooks import decisions. Only decisions, their deletion markers and the manifest are shared. Memories and session data stay local.

Use `./.aide/bin/aide share show` to preview the policy. Run `./scripts/aide-share export` to review the staged changes before committing. Set `AIDE_HOOKS=0` to skip Aide in Git hooks only.

## Changes to Indicis

Recursh builds directly from the public Indicis Git repository. Keep the full revision in the workspace `Cargo.toml` and commit the matching `Cargo.lock`.

For a search engine bug or performance problem, check [Indicis issues](https://github.com/jmylchreest/indicis/issues) and [pull requests](https://github.com/jmylchreest/indicis/pulls) first. Share a minimal synthetic example, the pinned revision and expected behaviour. Send reusable fixes upstream with a regression test. Link any temporary workaround here to its upstream issue. Once the fix lands, update the pin, remove the workaround where possible and run `./dev check`.

Keep shell behaviour, history privacy and device permissions in Recursh. Never include real history or credentials in a report.

## Before opening a pull request

- Start a focused branch from main. Describe the change and how you tested it. Use a Conventional Commit title.
- Run `./dev check`. For dependency changes also run `cargo deny --locked check`. For shell changes run `./dev shells`.
- Update the relevant guide and [changelog](CHANGELOG.md). Keep private history, credentials and raw scanner reports out of commits and issues.

See the [open issues](https://github.com/jmylchreest/recursh/issues), [acceptance cases](docs/plan.md), [storage formats](docs/formats.md) and [benchmarks](docs/measurements.md).

## Releases

Run **Prepare release PR** on main. The job uses GitHub’s built-in token with write access to contents and pull requests. Keep the repository’s default workflow permissions read-only and enable **Allow GitHub Actions to create and approve pull requests** under **Settings → Actions → General**.

On the generated PR, select **Approve workflows to run** when prompted to start CI. Review the version and changelog, merge after CI passes, then push a matching `vMAJOR.MINOR.PATCH` tag. The release workflow checks the version, builds Linux x86-64 and macOS x86-64 and ARM64 archives, verifies checksums and publishes a GitHub Release. The Arch binary recipe is generated from the Linux archive. macOS binaries are unsigned.
