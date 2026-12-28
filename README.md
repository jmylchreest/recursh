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

On x86-64, use `paru -S recursh-bin` for the [prebuilt release](https://aur.archlinux.org/packages/recursh-bin). Both PKGBUILDs are attached after release verification. See [Arch package configuration and previews](contrib/aur/README.md).

### Build from source

From the repository root, install with Rust 1.97 or newer.

```sh
cargo install --locked --path crates/cli
```

### Set up your shell

For search, run **one** of these commands in an interactive shell. Add it to your shell startup file to keep it.

```sh
eval "$(recursh init zsh)"    # Zsh
eval "$(recursh init bash)"   # Bash
recursh init fish | source    # Fish
```

First use creates an encrypted journal. Unlock uses Secret Service on Linux or Keychain on macOS. On a headless Linux machine, install `keyutils` and run `recursh unlock --passphrase` before loading the integration.

Type part of a command and press **Alt-R** to fill the line from history. Frequent, recent commands rank first. With zsh-autosuggestions or Bash’s ble.sh, suggestions appear as you type. See [shell suggestions](docs/local.md#shell-suggestions).

Run `echo hello-recursh`, press **Ctrl-R** and type `hello`.

```text
echo hello-recursh
[global] (laptop): hello
```

Ctrl-R opens the full list by default. Compact shows five matches and their ages above the prompt. Inline fits on one line. Press F2 to choose the opening layout or [configure the row count and columns](docs/local.md#settings).

| Key | Action |
| --- | --- |
| Tab | Complete the selected command in the picker, or accept a filter suggestion |
| Ctrl-Space / F3 | Toggle the full list |
| Shift-Tab | Cycle through expanded, compact and inline |
| ? | Inspect the selected command in the expanded list. Press c to copy it. Alt+? types a question mark |
| Home / End or Ctrl-A / Ctrl-E | Move to the start or end of the query |
| Left / Right | Move one character. At the end, Right inserts the selection in the shell |
| Ctrl-Left / Ctrl-Right or Alt-B / Alt-F | Move by word |
| Ctrl-W / Alt-D | Delete the previous or next word |
| Ctrl-U / Ctrl-K | Cut from the cursor to the start or end |
| Ctrl-Y | Restore the last cut or deleted word |
| F2 | Choose columns, age format, colours and motion. Press Enter to save |
| Ctrl-T | Hide or show result columns |
| Ctrl-R / Ctrl-S | Move to the next or previous match |
| Ctrl-F | Cycle through fuzzy, literal and smart case |
| Up / Down | Move in the direction of the arrow |
| Ctrl-O | Choose global, local or specific hosts |
| Ctrl-D | Show or hide repeated commands |
| Enter | Insert the selection for editing |
| Ctrl-G / Esc | Cancel and restore the original line. Esc dismisses suggestions first |

Try `gsts` to find `git status`. Ctrl-R favours close matches and matching case. Type an uppercase letter to require exact case. An empty query shows recent commands first.

Type `@` for hosts and scope or `$` for filters. Try `user:alex git` to search across hosts. Use the arrows to choose and press Tab or Enter to accept. Press Ctrl-O, mark hosts with Space and press Enter to filter without losing your query. [Picker settings](docs/local.md#settings) let you change the prompt, put results below it or fit everything on one line.

## Search from the command line

```sh
recursh search 'workspace cargo'
recursh search --project --failed --since 7d
recursh search 'cargo duration:100ms..2s exit:1..127'
recursh search 'git @laptop !fetch'
recursh status --verbose
```

Recursh records commands that start with a space. In Zsh or Bash, set `RECURSH_PRIVATE=1` to pause capture and `unset RECURSH_PRIVATE` to resume. In Fish, use `set -g RECURSH_PRIVATE 1` and `set -e RECURSH_PRIVATE`. Secret detection can miss credentials. Your shell may still write its own history, and its own space exclusion does not apply to Recursh.

## Guides

- [Settings, filters and imports](docs/local.md)
- [Pairing, sync and recovery](docs/sharing.md)
- [Security and limitations](docs/security.md)
- [Contributing](CONTRIBUTING.md), [roadmap](TODO/README.md) and [changes](CHANGELOG.md)

[MIT licence](LICENSE) © 2026 John Mylchreest
