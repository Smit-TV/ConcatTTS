#!/usr/bin/env bash
# Run the add-on through an installed Linda's own speech stack, in a separate process:
# the package is extracted as NVDA installs it, Linda's synth handler loads the driver, and the audio
# goes to Linda's capture sink in a temporary directory. A running Linda is not touched: the test has
# its own HOME, configuration and runtime directories.
#   scripts/test_addon_in_linda.sh [path/to/linda]    (default: the linda on PATH)
set -euo pipefail
cd "$(dirname "$0")/.."
LINDA=$(readlink -f "${1:-$(command -v linda)}")
ROOT=$(dirname "$(dirname "$LINDA")")
PY=$(grep -aoE "/nix/store/[^' ]+/bin/python3" "$ROOT/bin/.linda-wrapped" | head -1)
ADDON=$(ls -t dist/concatTTS-*.nvda-addon | head -1)
WORK=$(mktemp -d)
trap '[ -n "${KEEP:-}" ] && echo "kept $WORK" || rm -rf "$WORK"' EXIT
mkdir -p "$WORK/home" "$WORK/runtime" "$WORK/capture" && chmod 700 "$WORK/runtime"
env -i PATH=/usr/bin:/bin HOME="$WORK/home" XDG_CONFIG_HOME="$WORK/home/.config" \
  XDG_STATE_HOME="$WORK/home/.state" XDG_CACHE_HOME="$WORK/home/.cache" XDG_DATA_HOME="$WORK/home/.data" \
  XDG_RUNTIME_DIR="$WORK/runtime" LINDA_AUDIO_SINK=capture LINDA_AUDIO_CAPTURE_DIR="$WORK/capture" \
  LANG=C.UTF-8 "$PY" -I -B tests/linda_addon_test.py "$ROOT/share/linda" "$PWD/$ADDON" "$WORK" 2>"$WORK/stderr.txt" \
  || { cat "$WORK/stderr.txt" >&2; exit 1; }
if grep -qiE "traceback|error" "$WORK/stderr.txt"; then cat "$WORK/stderr.txt" >&2; exit 1; fi
echo "ok: no errors logged"
