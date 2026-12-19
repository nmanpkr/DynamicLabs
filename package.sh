#!/usr/bin/env bash
# Builds the Linux download: dist/dynamics-lab-<version>-linux-x64.tar.gz
# The program needs a glibc at least as new as this machine's, so build releases on Ubuntu 22.04.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
# A separate target folder leaves the everyday build (and a running copy of it) alone.
export CARGO_TARGET_DIR="$PWD/dist/build"
# The remaps keep local paths out of the program.
export RUSTFLAGS="-C strip=debuginfo --remap-path-prefix=$cargo_home=cargo --remap-path-prefix=$PWD=dynamics-lab"
cargo build --release --locked

version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
name="dynamics-lab-$version-linux-x64"
stage="dist/$name"
archive="$name.tar.gz"
binary="$CARGO_TARGET_DIR/release/dynamics-lab"
if grep -qaF -e "$HOME/" -e "$PWD" "$binary"; then
    echo "The program contains a local path; not packaging it." >&2
    exit 1
fi
rm -rf "$stage" "dist/$archive" "dist/$archive.sha256"
mkdir -p "$stage"
install -m 755 "$binary" "$stage/dynamics-lab"
install -m 644 assets/START-HERE-linux.txt "$stage/START-HERE.txt"
install -m 644 LICENSE LICENSE-MIT LICENSE-APACHE THIRD_PARTY_NOTICES.md CREDITS.md AI_DISCLOSURE.md "$stage"
cp -r LICENSES "$stage"
tar -C dist --sort=name --owner=0 --group=0 --numeric-owner --mode=u+rwX,go+rX,go-w -czf "dist/$archive" "$name"
(cd dist && sha256sum "$archive" > "$archive.sha256")
# Start this version's release notes from the template, keeping any draft already written.
notes="dist/release-notes-$version.md"
[ -e "$notes" ] || sed "s/{{VERSION}}/$version/g" docs/release-notes-template.md > "$notes"
glibc="$(objdump -T "$binary" | grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -n 1)"
printf '%s\nNeeds %s or newer\nRelease notes draft: %s\n' "$(cat "dist/$archive.sha256")" "$glibc" "$notes"
