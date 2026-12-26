# Arch Linux packages

Choose one package. Both provide `recursh` and conflict with each other. Neither edits your shell configuration.

- `paru -S recursh-git` builds the latest `main` on x86-64 or aarch64 with Rust 1.97 or newer. Rebuild to pick up new commits. The build computes the version from stable Git tags. An exact tag yields its release version. Later commits use the next patch followed by dev and the distance from the tag.
- `paru -S recursh-bin` installs the x86-64 Linux binary from a GitHub release. The release workflow pins the archive checksum and publishes the recipe.

Follow the [shell setup instructions](../../README.md#set-up-your-shell) to enable Ctrl-R.

## Maintaining the recipes

Edit [the inline config](../../.github/workflows/aur.yml) to change either package. The shared defaults
keep the description, license and runtime dependencies consistent. The Cargo
preset generates the Git build and tests. Its seed sets the initial metadata
version. The pinned version helper calculates the installed version at build time.

The Arch packages preview generates both PKGBUILDs and their .SRCINFO files.
The protected aur environment only accepts release tags. A stable release
publishes changed recipes to the AUR and attaches both PKGBUILDs to GitHub.
New upstream commits alone need no AUR push.

For a local build, download either recursh-bin.PKGBUILD or recursh-git.PKGBUILD
from a release that includes it, rename it to PKGBUILD in an empty directory,
review it and run `makepkg -si`.
