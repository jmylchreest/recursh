# Contributing to Recursh

Work from the repository root. Run `./.aide/bin/aide decision context` first when using Aide. Record architectural changes in this project's Aide store and update the relevant design document in the same pull request. Keep private Aide data out of Git.

## Before review

- Use a focused branch, imperative Conventional Commits and a squash pull request against an up-to-date main. Include the motivation and test results.
- Update the [changelog](CHANGELOG.md) for user-visible changes. Read docs at the same tag as the code. Keep examples synthetic and diagrams in source form.
- Check spelling with `typos`, repository links with `lychee --offline README.md CONTRIBUTING.md CHANGELOG.md 'docs/**/*.md'` and staged content with `gitleaks git --pre-commit --redact --staged`. Never include real shell histories, tokens or raw scanner findings.

The repository currently contains specifications only. Review examples against the [acceptance cases](docs/plan.md) and include platform, lock and recovery implications. No history capture or live credential tests are required for documentation changes.

## First implementation

Start a Rust 2024 workspace with a declared minimum compiler, shared dependencies and inherited lints under `crates/`. Separate the domain library from a thin CLI and commit the binary workspace lockfile. Use default rustfmt, Clippy all, pedantic, nursery and cargo groups, and deny undocumented unsafe blocks and production unwraps. Keep domain code synchronous, use Tokio only at async boundaries, typed library errors, application context and structured tracing without command content.

Add Cargo Dependabot, stable and MSRV checks across Linux, macOS and Windows, nextest, doctests, cargo-deny, weekly audit, coverage and separate sanitizer jobs with the first crate. Use synthetic property tests for replication, snapshots for renderers and measured regression baselines for prompt latency. Configure release-plz and cargo-dist when there is a package to release.

## Repository settings

Protect main with required pull requests, current status checks and stale approval dismissal where the GitHub plan supports it. Pin Actions to full SHAs with version comments. Keep workflow permissions empty and grant minimum per-job access. Use vMAJOR.MINOR.PATCH tags and keep development snapshots distinct from stable releases.
