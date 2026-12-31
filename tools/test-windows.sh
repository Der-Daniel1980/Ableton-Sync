#!/bin/bash
# Baut Tests und Beispiele für Windows (in WSL) und legt sie nach $1: lib.exe, abgleich.exe, bedienung.exe, pruefen.exe, testserver.exe
set -e
cd "$(dirname "$0")/.."
mkdir -p "$1"
bash tools/cargo-win.sh test --no-run --message-format=json 2>/dev/null | grep '"executable":"' | while read -r z; do
    p=$(grep -oE '"executable":"[^"]+"' <<<"$z" | cut -d'"' -f4)
    n=$(basename "$p" .exe); n=${n%-*}
    # lib und Hauptprogramm heißen gleich, gebraucht wird nur die lib
    case "$z" in *'"kind":["lib"]'*) n=lib ;; *'"kind":["bin"]'*) continue ;; esac
    # Bei wenig freiem Speicher scheitert das Kopieren aus WSL manchmal beim ersten Mal
    cp "$p" "$1/$n.exe" || { sleep 2; cp "$p" "$1/$n.exe"; }
done
bash tools/cargo-win.sh build --release --examples 2>&1 | grep -E "^error|-->" || true
cp "$HOME"/ableton-sync-win/x86_64-pc-windows-gnu/release/examples/{pruefen,testserver}.exe "$1/"
