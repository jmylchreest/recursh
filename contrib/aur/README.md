# Arch Linux packages

Choose one package. Both provide `recursh` and conflict with each other. Neither edits your shell configuration.

- `paru -S recursh-bin` installs the x86-64 Linux binary from a GitHub release. The release workflow pins the archive checksum and publishes the recipe after the release succeeds.
- `paru -S recursh-git` builds the latest `main` on x86-64 or aarch64 with Rust 1.97 or newer. Rebuild to pick up new commits. The build computes the version from the workspace version, commit count and short hash.

Follow the [shell setup instructions](../../README.md) to enable Ctrl-R.

## Maintaining the recipes

Update the Git package on the AUR when the recipe changes. Copy `recursh-git/PKGBUILD` into its AUR checkout, run `makepkg --printsrcinfo > .SRCINFO` and commit both files. New upstream commits alone need no AUR push.

For the binary package, the GitHub `aur` environment allows only `v*` tags and holds `AUR_SSH_KEY`, `AUR_USERNAME` and `AUR_EMAIL`. Use the release attachment for local builds. To render a recipe manually from a trusted build, run this from the repository root.

```sh
bash contrib/aur/render-bin.sh v0.0.1 target/distrib/recursh-cli-x86_64-unknown-linux-gnu.tar.xz > target/distrib/recursh-bin.PKGBUILD
```
