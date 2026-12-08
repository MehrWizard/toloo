#!/usr/bin/env bash
# Launch the native app in a virtual X server and capture the UI.
# Requires: Xvfb, xdotool, ImageMagick (import), and a built target/debug/toloo-app.
set -euo pipefail

fixture="${1:?usage: ui-smoke.sh <fixture-dir> <output-dir> [display]}"
output="${2:?usage: ui-smoke.sh <fixture-dir> <output-dir> [display]}"
display="${3:-:99}"

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
app_bin="$root/target/debug/toloo-app"

mkdir -p "$output"
if [[ ! -x "$app_bin" ]]; then
    echo "missing $app_bin; build with cargo build -p toloo-app" >&2
    exit 1
fi

Xvfb "$display" -screen 0 1200x800x24 -ac >"$output/xvfb.log" 2>&1 &
xvfb_pid=$!
app_pid=""
cleanup() {
    if [[ -n "$app_pid" ]]; then
        kill "$app_pid" 2>/dev/null || true
        wait "$app_pid" 2>/dev/null || true
    fi
    kill "$xvfb_pid" 2>/dev/null || true
    wait "$xvfb_pid" 2>/dev/null || true
}
trap cleanup EXIT
sleep 1

export DISPLAY="$display"
export TOLOO_APP_DATA_DIR="$fixture"
# The software backend avoids depending on a GPU in CI.
export SLINT_BACKEND="${SLINT_BACKEND:-winit-software}"

"$app_bin" >"$output/app.log" 2>&1 &
app_pid=$!

window=""
for _ in $(seq 1 80); do
    if ! kill -0 "$app_pid" 2>/dev/null; then
        echo "native app exited before opening a window" >&2
        cat "$output/app.log" >&2 || true
        exit 1
    fi
    window="$(xdotool search --name "Toloo" 2>/dev/null | head -n 1 || true)"
    if [[ -n "$window" ]]; then
        break
    fi
    sleep 0.25
done
if [[ -z "$window" ]]; then
    echo "timed out waiting for the Toloo window" >&2
    cat "$output/app.log" >&2 || true
    exit 1
fi

# Give the first snapshot/theme application time to settle.
sleep 2
import -window root "$output/inbox.png"
identify -format '%w %h\n' "$output/inbox.png" | tee "$output/inbox.size"
if [[ "$(identify -format '%w %h' "$output/inbox.png")" != "1200 800" ]]; then
    echo "unexpected screenshot size" >&2
    exit 1
fi

# The fixture selects the first room, so one capture already shows the chat.
# Keep a second capture for review after the app has run a little longer.
sleep 1
import -window root "$output/inbox-settled.png"

echo "captured $output/inbox.png"
