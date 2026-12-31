#!/bin/bash
# Baut in dist/ alles, was ein Release braucht (in WSL): bash tools/fertigstellen.sh
set -e
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
python3 tools/symbol.py
bash tools/cargo-win.sh build --release --bin ableton-sync
rm -rf dist && mkdir dist
cp "${CARGO_TARGET_DIR:-$HOME/ableton-sync-win}/x86_64-pc-windows-gnu/release/ableton-sync.exe" dist/AbletonSync.exe
# Die andere Update-Adresse gibt es nur in Testbauten
if grep -q ABLETON_SYNC_UPDATE_TEST dist/AbletonSync.exe; then
    echo "Das ist ein Testbau, kein Release." >&2
    exit 1
fi
python3 tools/lizenzen.py
(cd dist && sha256sum AbletonSync.exe LIZENZEN-DRITTER.md > SHA256SUMS && cat SHA256SUMS)
