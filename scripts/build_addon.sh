#!/usr/bin/env bash
# Package the Linda (NVDA on Linux) synthesizer add-on: dist/concatTTS-<version>.nvda-addon
# Needs the voices built by scripts/fetch_and_build.sh and the Rust musl target
# (rustup target add x86_64-unknown-linux-musl): the engine is linked statically so that it runs
# whatever libraries Linda's Nix environment or the distribution provides.
set -euo pipefail
cd "$(dirname "$0")/.."
TARGET=x86_64-unknown-linux-musl
VERSION=$(sed -n 's/^version = //p' addon/manifest.ini)
STAGE=build/addon
OUT=dist/concatTTS-$VERSION.nvda-addon

for lang in en ru; do
  [ -f "voices/$lang/voice.bin" ] || { echo "voices/$lang is missing: run scripts/fetch_and_build.sh" >&2; exit 1; }
done

cargo build --release --target "$TARGET"
rm -rf "$STAGE" && mkdir -p "$STAGE" dist
cp -r addon/. "$STAGE/"
ENGINE="$STAGE/synthDrivers/concattts_engine"
mkdir -p "$ENGINE/voices"
install -m 755 "target/$TARGET/release/concat_tts" "$ENGINE/ctts"
# Every voice built under voices/ (en, ru, and any others such as test voices).
for dir in voices/*/; do
  [ -f "$dir/voice.bin" ] && cp -r "${dir%/}" "$ENGINE/voices/"
done
ls "$ENGINE/voices"
cp README.md "$ENGINE/README.md"
find "$STAGE" -name __pycache__ -prune -exec rm -rf {} +

rm -f "$OUT"
python3 -I - "$STAGE" "$OUT" <<'PY'
import os, sys, zipfile
stage, out = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    for root, dirs, files in os.walk(stage):
        dirs.sort()
        for name in sorted(files):
            path = os.path.join(root, name)
            z.write(path, os.path.relpath(path, stage))
PY
echo "built $OUT ($(du -h "$OUT" | cut -f1))"
