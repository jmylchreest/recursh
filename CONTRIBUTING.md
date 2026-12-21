# Contributing to Recursh

Use Rust 1.97 or newer with rustfmt and Clippy. Run these commands from the repository root. Cargo fetches the exact [Indicis](https://github.com/jmylchreest/indicis) commit pinned in Cargo.lock.

```sh
./dev demo --plain     # Smoke test without opening a journal
cargo test -p recursh-core --locked
./dev check            # Formatting, Clippy and all workspace tests
```

For a quick edit cycle, run `cargo check --locked` or `cargo run --locked -- --help`. The CLI lives in `crates/cli`, event validation and search in `crates/core`, and storage and sharing in `crates/store`. Shell hooks live in `integrations`.

On Linux, `./dev shells` runs integration tests in disposable homes with isolated credentials. It needs Python 3, Zsh, Bash, Fish, keyutils, D-Bus and gnome-keyring. Use synthetic history in tests and examples.

## Changes to Indicis

Recursh builds directly from the public Indicis Git repository. Keep the full revision in `crates/core/Cargo.toml` and commit the matching `Cargo.lock`.

For a search engine bug or performance problem, check [Indicis issues](https://github.com/jmylchreest/indicis/issues) and [pull requests](https://github.com/jmylchreest/indicis/pulls) first. Share a minimal synthetic example, the pinned revision and expected behaviour. Send reusable fixes upstream with a regression test. Link any temporary workaround here to its upstream issue. Once the fix lands, update the pin, remove the workaround where possible and run `./dev check`.

Keep shell behaviour, history privacy and device permissions in Recursh. Never include real history or credentials in a report.

## Before opening a pull request

- Start a focused branch from main. Describe the change and how you tested it. Use a Conventional Commit title.
- Run `./dev check`. For dependency changes also run `cargo deny --locked check`. For shell changes run `./dev shells`.
- Update the relevant guide and [changelog](CHANGELOG.md). Keep private history, credentials and raw scanner reports out of commits and issues.

See the [roadmap](TODO/README.md), [acceptance cases](docs/plan.md), [storage formats](docs/formats.md) and [benchmarks](docs/measurements.md).

## Releases

Run **Prepare release PR** on main. Review the version and changelog, merge after CI passes, then push a matching `vMAJOR.MINOR.PATCH` tag. The release workflow checks the version, builds Linux x86-64 and macOS x86-64 and ARM64 archives, verifies checksums and publishes a GitHub Release. The Arch binary recipe is generated from the Linux archive. macOS binaries are unsigned.
