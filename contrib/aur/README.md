# Arch Linux packages

Choose one package. Neither edits your shell configuration.

- `recursh` builds the current main branch with Cargo. Run `makepkg -si` in the `recursh` directory with Rust 1.97 or newer and access to the pinned Indicis revision.
- `recursh-bin` installs the Linux x86-64 archive. Once a release exists, download its attached `recursh-bin.PKGBUILD` as `PKGBUILD` in an empty directory and run `makepkg -si`.

The repository contains development recipes. Only the recipe attached to a release has the checksum of the published archive. To prepare a package from a trusted build, run the following from the repository root.

```sh
bash contrib/aur/render-bin.sh v0.0.1 target/distrib/recursh-cli-x86_64-unknown-linux-gnu.tar.xz > target/distrib/recursh-bin.PKGBUILD
```

Before submitting a recipe to the AUR, review it and regenerate `.SRCINFO` with `makepkg --printsrcinfo > .SRCINFO`.
