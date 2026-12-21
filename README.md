# Recursh

Search encrypted shell history with Ctrl-R. Type the parts you remember in any order. For example, `workspace cargo` finds `cargo test --workspace`.

Recursh shows the latest match for each command and picks up new commands from other open shells. Press Enter to put a result back on the command line. You can edit it before you run it.

History stays on your machine unless you [pair devices](docs/sharing.md). Search runs locally with [Indicis](https://github.com/jmylchreest/indicis). You don't need an account or a background service.

## Try it

Recursh is experimental. Keep your existing history and try it with sample commands first. The CLI targets Linux and macOS. Bash integration needs Bash 5 or newer. Windows support is limited to the core library.

### Arch Linux (AUR)

Install [recursh-git](https://aur.archlinux.org/packages/recursh-git) to build the latest `main` on x86-64 or ARM64.

```sh
paru -S recursh-git
```

On x86-64, use `paru -S recursh-bin` for the [prebuilt release](https://aur.archlinux.org/packages/recursh-bin). See [Arch package details](contrib/aur/README.md).

### Build from source

From the repository root, install with Rust 1.97 or newer.

```sh
cargo install --locked --path crates/cli
```

### Set up your shell

Run `recursh recap --demo` to try Recursh with fictional data before enabling history capture.

For search, run **one** of these commands in an interactive shell. Add it to your shell startup file to keep it.

```sh
eval "$(recursh init zsh)"    # Zsh
eval "$(recursh init bash)"   # Bash
recursh init fish | source    # Fish
```

First use creates an encrypted journal. Unlock uses Secret Service on Linux or Keychain on macOS. On a headless Linux machine, install `keyutils` and run `recursh unlock --passphrase` before loading the integration.

Run `echo hello-recursh`, press **Ctrl-R** and type `hello`.

```text
echo hello-recursh
[global] (laptop): hello
```

| Key | Action |
| --- | --- |
| Tab | Switch between one match and the full list |
| Ctrl-R / Ctrl-S | Find an older or newer match |
| Up / Down | Move in the direction of the arrow |
| Ctrl-O | Choose global, local or a hostname |
| Ctrl-D | Show or hide repeated commands |
| Right Arrow / Enter | Insert the selection for editing |
| Ctrl-G / Esc | Cancel and restore the original line |

The prompt shows the active scope and the selected command’s host. Press Ctrl-O, type part of a hostname and press Enter to filter without losing your query. [Picker settings](docs/local.md#settings) let you change the prompt, put results below it or fit everything on one line.

## Search from the command line

```sh
recursh search 'workspace cargo'
recursh search --project --failed --since 7d
recursh search 'git @laptop !fetch'
recursh status --verbose
```

Start a command with a space to skip capture. In Zsh or Bash, set `RECURSH_PRIVATE=1` to pause capture and `unset RECURSH_PRIVATE` to resume. In Fish, use `set -g RECURSH_PRIVATE 1` and `set -e RECURSH_PRIVATE`. Secret detection can miss credentials. Your shell may still write its own history.

## Guides

- [Settings, filters, imports and recaps](docs/local.md)
- [Pairing, sync and recovery](docs/sharing.md)
- [Security and limitations](docs/security.md)
- [Contributing](CONTRIBUTING.md), [roadmap](TODO/README.md) and [changes](CHANGELOG.md)

[MIT licence](LICENSE) © 2026 John Mylchreest
