#!/usr/bin/env bash
# Render the exact GitHub release archive's checksum before distributing the recipe.
set -euo pipefail
version=${1#v}
archive=${2:?provide a cargo-dist Linux x86_64 archive}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || exit 2
[[ ${archive##*/} == recursh-cli-x86_64-unknown-linux-gnu.tar.xz ]] || exit 2
sum=$(sha256sum "$archive")
sed -e "s/^pkgver=.*/pkgver=$version/" \
    -e "s/^sha256sums=.*/sha256sums=('${sum%% *}')/" \
    "$(dirname "$0")/recursh-bin/PKGBUILD"
