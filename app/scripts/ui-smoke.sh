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
wm_pid=""
app_pid=""
cleanup() {
    if [[ -n "$app_pid" ]]; then
        kill "$app_pid" 2>/dev/null || true
        wait "$app_pid" 2>/dev/null || true
    fi
    if [[ -n "$wm_pid" ]]; then
        kill "$wm_pid" 2>/dev/null || true
        wait "$wm_pid" 2>/dev/null || true
    fi
    kill "$xvfb_pid" 2>/dev/null || true
    wait "$xvfb_pid" 2>/dev/null || true
}
trap cleanup EXIT
sleep 1
export DISPLAY="$display"

if command -v openbox >/dev/null 2>&1; then
    openbox --sm-disable >"$output/wm.log" 2>&1 &
    wm_pid=$!
    sleep 1
fi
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
    window="$(xdotool search --onlyvisible --name "Toloo" 2>/dev/null | head -n 1 || true)"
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

# Log geometry and map state before forcing the window into place.
xdotool getwindowgeometry "$window" >"$output/window.txt" 2>&1 || true
xwininfo -root -tree >"$output/tree.txt" 2>&1 || true
xwininfo -id "$window" >>"$output/window.txt" 2>&1 || true
xdotool windowmap "$window" 2>/dev/null || true
xdotool windowraise "$window" 2>/dev/null || true
xdotool windowsize "$window" 1120 760 2>/dev/null || true
xdotool windowmove "$window" 40 20 2>/dev/null || true
xdotool windowactivate "$window" 2>/dev/null || true

# Give the first snapshot/theme application time to settle.
sleep 2
import -window "$window" "$output/inbox.png"
identify -format '%w %h\n' "$output/inbox.png" | tee "$output/inbox.size"
# A solid-color capture compresses to a few hundred bytes; require real content.
size=$(stat -c '%s' "$output/inbox.png")
if [[ "$size" -lt 5000 ]]; then
    echo "native screenshot looks blank ($size bytes)" >&2
    exit 1
fi

# The fixture selects the first room, so one capture already shows the chat.
sleep 1
import -window "$window" "$output/inbox-settled.png"
import -window root "$output/root.png" || true

echo "captured $output/inbox.png"
