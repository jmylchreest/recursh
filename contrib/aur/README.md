# Arch Linux packages

Choose one package. Both provide `recursh` and conflict with each other. Neither edits your shell configuration.

- `paru -S recursh-git` builds the latest `main` on x86-64 or aarch64 with Rust 1.97 or newer. Rebuild to pick up new commits. The build computes the version from stable Git tags. An exact tag yields its release version. Later commits use the next patch followed by dev and the distance from the tag.
- `paru -S recursh-bin` installs the x86-64 Linux binary from a GitHub release. The release workflow pins the archive checksum and publishes the recipe.
- `paru -S recursh-relay-bin` installs the standalone x86-64 Linux `recursh-relay` server binary from a GitHub release (separate from `recursh-bin` and `recursh-git`, does not conflict with them).

Follow the [shell setup instructions](../../README.md#set-up-your-shell) to enable Ctrl-R.

## Maintaining the recipes

Edit `jobs.stable.with.config` in [aur.yml](../../.github/workflows/aur.yml).
The preview reuses the package list and configuration through the YAML
anchors `&packages` and `&recipes`. The defaults apply to both packages.
Both variants provide `recursh=$pkgver` and conflict with each other and
`recursh` because they share the same base name. The generator detects
the directory inside the release archive from its filename and contents. The Cargo
preset generates the Git build and tests. Its seed sets the initial metadata
version. The pinned version helper calculates the installed version at build time.

### Preview a change

Packaging and workflow PRs preview both recipes against GitHub's latest
stable release. Run **Arch packages** manually to choose another release.

```sh
gh workflow run aur.yml
gh workflow run aur.yml -f tag=v0.0.6
gh workflow run aur.yml -f validate=full
```

Download the `aur-ready-<tag>` workflow artifact to inspect both PKGBUILDs
and their .SRCINFO files. Previews have read-only access. The default
`metadata` check validates the binary archive and probes the Git version.
Choose `build` to compile and run package checks or `full` to also test
installation, variant switching and removal on supported architectures.

### Publish a Git recipe change

Changes to `contrib/aur/**`, `.github/workflows/aur.yml` or `LICENSE` on
`main` run the `vcs` job. It reuses `&recipes` and publishes only
`recursh-git` through the protected `aur` environment. The publisher
skips unchanged recipes and changes limited to the seed version.

### Publish a release

After the Linux archive is published, the release workflow passes its exact
tag to the stable job. That job generates both recipes once and verifies
the release digest. Separate jobs then attach the PKGBUILDs to GitHub
and publish changed recipes to the AUR through the protected `aur` environment.
The recipes can appear shortly after the release. If preparation fails,
fix the cause and rerun the failed jobs. New upstream commits alone need
no AUR push.

For a local build, download either recursh-bin.PKGBUILD or recursh-git.PKGBUILD
from a release that includes it, rename it to PKGBUILD in an empty directory,
review it and run `makepkg -si`.
