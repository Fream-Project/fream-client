#!/bin/bash
# End-to-end tests of screen sharing / Remote Play video and viewer input, without touching the real desktop.
# Needs: mutter, gst-launch-1.0 (videotestsrc, ximagesink, avdec_h264, jpegdec), python3 with dbus, gi (Gtk 3,
# WebKit2 4.1, Gst), Xlib and websockets, node + the client's node_modules (esbuild).
# Usage: tests/stream-e2e/run.sh [out dir]          (from client/; exit code 0 = everything passed)
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
CLIENT="$(cd "$HERE/../.." && pwd)"
OUT="${1:-$(mktemp -d /tmp/fream-stream-e2e.XXXXXX)}"
mkdir -p "$OUT"
export FREAM_CAPTURE_BIN="${FREAM_CAPTURE_BIN:-$CLIENT/fream-capture/target/release/fream-capture}"
cargo build --release --manifest-path "$CLIENT/fream-capture/Cargo.toml" -q || exit 1
node "$HERE/viewer/build.mjs" "$OUT/bundle.js" || exit 1
fails=0
result() { if [ "$1" -eq 0 ]; then echo "== $2: PASS"; else echo "== $2: FAIL"; fails=$((fails + 1)); fi; }

for sc in alttab black static; do
  for codec in h264 jpeg; do
    [ "$sc" = black ] && [ "$codec" = jpeg ] && continue
    echo "== capture $sc ($codec)"
    "$HERE/headless.sh" python3 -I "$HERE/capture_scenario.py" "$sc" "$codec" "$OUT/cap-$sc-$codec" 2>/dev/null | grep -v "^  \[" 
    python3 -I "$HERE/check_capture.py" "$OUT/cap-$sc-$codec"; result $? "capture $sc $codec"
  done
done

viewer() {
  echo "== viewer $1 ($2)"
  "$HERE/headless.sh" python3 -I "$HERE/viewer_replay.py" "$1" "$OUT/$2" "$OUT/bundle.js" "$OUT/viewer-$1-$3.json" >/dev/null 2>&1
  python3 -I "$HERE/check_viewer.py" "$OUT/viewer-$1-$3.json"; result $? "viewer $1 $3"
}
viewer replay cap-alttab-h264 h264
viewer replay cap-alttab-jpeg jpeg
viewer loss cap-alttab-h264 h264
viewer black-flagged cap-black-h264 h264
viewer black-unflagged cap-black-h264 h264
viewer inputs cap-alttab-h264 h264
viewer corrupt cap-black-h264 h264

echo "== results in $OUT"
[ "$fails" -eq 0 ] && echo "ALL PASSED" || echo "$fails FAILED"
exit $fails
