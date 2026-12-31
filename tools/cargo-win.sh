#!/bin/bash
# Windows-Fassung bauen (in WSL oder unter Linux, mit zig als Linker): bash tools/cargo-win.sh build --release
set -e
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
export PATH="$HOME/.local/bin:$PATH" CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/ableton-sync-win}"
# Pfade des Baurechners (samt Benutzername) nicht ins Programm schreiben
export RUSTFLAGS="--remap-path-prefix=$HOME=/bau ${RUSTFLAGS:-}"
cd "$here/.."
# Versionsangabe der EXE aus Cargo.toml
v=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sed "s/@VERSION@/$v/;s/@KOMMA@/${v//./,}/" symbol/ableton-sync.rc.vorlage > "$CARGO_TARGET_DIR.rc"
if ! cmp -s "$CARGO_TARGET_DIR.rc" symbol/ableton-sync.rc || [ ! -f symbol/ableton-sync.res ] || [ symbol/ableton-sync.ico -nt symbol/ableton-sync.res ]; then
    cp "$CARGO_TARGET_DIR.rc" symbol/ableton-sync.rc
    (cd symbol && zig rc ableton-sync.rc)
fi
sub="$1"; shift
[ "$sub" = "build" ] && sub=zigbuild
exec cargo-zigbuild "$sub" --target x86_64-pc-windows-gnu "$@"
