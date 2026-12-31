#!/bin/bash
# Baut für tools/update-probe.ps1 (in WSL) nach $1: 1.0.0.exe, 1.0.1.exe und 1.0.2.exe, die nach dem Probelauf abstürzt.
# Nur diese Testbauten kennen eine andere Update-Adresse (Merkmal „testbau“).
set -e
cd "$(dirname "$0")/.."
mkdir -p "$1"; ziel=$(cd "$1" && pwd)
export CARGO_TARGET_DIR="$HOME/ableton-sync-testbau"
bau="$HOME/ableton-sync-testbau-quelle"
rm -rf "$bau"; mkdir -p "$bau"
cp -r Cargo.toml Cargo.lock build.rs src symbol examples tests tools "$bau/"
for v in 1.0.0 1.0.1 1.0.2; do
    sed -i "0,/^version = .*/s//version = \"$v\"/" "$bau/Cargo.toml"
    [ $v = 1.0.2 ] && sed -i 's|^    let mut sperre = Sperre::neu();|    if hat("--still") \|\| !hat(update::PROBE) { std::process::exit(7) }\n&|' "$bau/src/main.rs"
    bash "$bau/tools/cargo-win.sh" build --release --features testbau --bin ableton-sync
    cp "$CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/ableton-sync.exe" "$ziel/$v.exe"
done
bash tools/cargo-win.sh build --release --example updateserver --example testserver
cp "$CARGO_TARGET_DIR"/x86_64-pc-windows-gnu/release/examples/{updateserver,testserver}.exe "$ziel/"
