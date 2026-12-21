#!/usr/bin/env bash
# Run a disposable Secret Service. Never use the developer's session bus.
set -euo pipefail
bin=$(realpath "$1")
shells=$(realpath "$(dirname "$0")/shells.py")
root=$(mktemp -d "${TMPDIR:?set TMPDIR to a private directory}/recursh.XXXXXXXX")
trap 'rm -rf -- "$root"' EXIT
env -i PATH=/usr/bin:/bin HOME="$root" TMPDIR="$root" XDG_RUNTIME_DIR="$root" \
  dbus-run-session -- bash -eu -c '
    printf synthetic | gnome-keyring-daemon --unlock --components=secrets >/dev/null
    "$1" __hook initialize
    "$1" status | grep -E "Secret Service +unlocked"
    "$1" devices
    "$1" recovery create "$HOME/kit"
    "$1" recovery verify --recovery-key "$HOME/kit"
    "$1" backup "$HOME/snapshot"
    "$1" recovery verify "$HOME/snapshot" --recovery-key "$HOME/kit"
    "$1" lock
    "$1" __hook initialize
    "$1" status | grep -E "Secret Service +locked"
    "$1" unlock
    export XDG_STATE_HOME="$HOME/owner"
    "$1" __hook initialize
    owner=$("$1" devices create | sed -n "1p" | cut -d" " -f2)
    export XDG_STATE_HOME="$HOME/peer"
    "$1" __hook initialize
    "$1" devices join "$owner"
    peer=$("$1" devices | sed -n "1p" | cut -d" " -f2)
    XDG_STATE_HOME="$HOME/owner" "$1" devices approve "$peer"
    "$1" sync
    printf "%s\0" "echo shared-example" /work /work laptop session 5.9 /bin/zsh 10 20 | { cat; printf 0; } | "$1" __hook capture
    "$1" sync
    export XDG_STATE_HOME="$HOME/owner"
    "$1" search --shared shared-example | grep shared-example
    "$1" search shared-example | grep shared-example
    test -z "$("$1" search --local shared-example)"
    test -z "$(RECURSH_SCOPE=local "$1" search shared-example)"
    RECURSH_SCOPE=local "$1" search --shared shared-example | grep shared-example
    "$1" status | grep -E "Secret Service +unlocked"
    python3 "$2" "$1"
    if [[ -n $3 ]]; then
        export PATH="$(dirname "$1"):$PATH" XDG_STATE_HOME="$HOME/powershell"
        "$3" -NoProfile -File "$(dirname "$2")/powershell.ps1"
    fi
' _ "$bin" "$shells" "${2:-}"
