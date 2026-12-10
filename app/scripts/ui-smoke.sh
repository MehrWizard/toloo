#!/usr/bin/env bash
# Launch the native app in a virtual X server and capture the UI.
# Requires: Xvfb, xdotool, xrefresh, ImageMagick (import), Openbox, and a
# built target/debug/toloo-app.
#
# usage: ui-smoke.sh <fixture-dir> <output-dir> [display] [scene]
# scene: inbox (default), message-menu, room-menu, settings-<tab>, emoji,
#        mini-apps, selection, edit
set -euo pipefail

fixture="${1:?usage: ui-smoke.sh <fixture-dir> <output-dir> [display]}"
output="${2:?usage: ui-smoke.sh <fixture-dir> <output-dir> [display]}"
display="${3:-:99}"
scene="${4:-inbox}"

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
    for pid in "$app_pid" "$wm_pid"; do
        if [[ -n "$pid" ]]; then
            kill "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
        fi
    done
    kill "$xvfb_pid" 2>/dev/null || true
    wait "$xvfb_pid" 2>/dev/null || true
}
trap cleanup EXIT
sleep 1

export DISPLAY="$display"
export TOLOO_APP_DATA_DIR="$fixture"

if command -v openbox >/dev/null 2>&1; then
    openbox --sm-disable >"$output/wm.log" 2>&1 &
    wm_pid=$!
    sleep 1
fi

capture_with() {
    local backend="$1"
    local attempt="$output/$backend"
    mkdir -p "$attempt"

    echo "trying backend $backend"
    if [[ "$scene" == "edit" ]]; then
        export TOLOO_UI_FIXTURE_EDIT=1
    else
        unset TOLOO_UI_FIXTURE_EDIT || true
    fi
    if [[ "$scene" == "settings-notifications-on" ]]; then
        export TOLOO_UI_SETTINGS_TAB="notifications"
    elif [[ "$scene" == settings-* ]]; then
        export TOLOO_UI_SETTINGS_TAB="${scene#settings-}"
    else
        unset TOLOO_UI_SETTINGS_TAB || true
    fi
    SLINT_BACKEND="$backend" LIBGL_ALWAYS_SOFTWARE=1 \
        "$app_bin" >"$attempt/app.log" 2>&1 &
    app_pid=$!

    local window=""
    for _ in $(seq 1 80); do
        if ! kill -0 "$app_pid" 2>/dev/null; then
            echo "app exited with $backend" >&2
            cat "$attempt/app.log" >&2 || true
            return 1
        fi
        window="$(xdotool search --onlyvisible --name "Toloo" 2>/dev/null | head -n 1 || true)"
        if [[ -n "$window" ]]; then
            break
        fi
        sleep 0.25
    done
    if [[ -z "$window" ]]; then
        echo "no visible window with $backend" >&2
        cat "$attempt/app.log" >&2 || true
        kill "$app_pid" 2>/dev/null || true
        wait "$app_pid" 2>/dev/null || true
        app_pid=""
        return 1
    fi

    xdotool getwindowgeometry "$window" >"$attempt/window.txt" 2>&1 || true
    xwininfo -root -tree >"$attempt/tree.txt" 2>&1 || true
    xwininfo -id "$window" >>"$attempt/window.txt" 2>&1 || true
    xdotool windowmap "$window" 2>/dev/null || true
    xdotool windowraise "$window" 2>/dev/null || true

    local win_x win_y
    win_x=$(xwininfo -id "$window" | sed -n 's/.*Absolute upper-left X: *//p' | head -n 1)
    win_y=$(xwininfo -id "$window" | sed -n 's/.*Absolute upper-left Y: *//p' | head -n 1)
    win_x=${win_x:-0}
    win_y=${win_y:-0}

    sleep 3
    xrefresh -display "$display" >/dev/null 2>&1 || true
    sleep 1

    click_at() {
        xdotool mousemove $((win_x + $1)) $((win_y + $2)) click 1 2>/dev/null || true
        xdotool getmouselocation --shell >>"$attempt/clicks.txt" 2>&1 || true
        sleep 0.7
    }
    long_press_at() {
        xdotool mousemove $((win_x + $1)) $((win_y + $2)) 2>/dev/null || true
        xdotool mousedown 1 2>/dev/null || true
        sleep 0.75
        xdotool mouseup 1 2>/dev/null || true
        sleep 0.7
    }
    case "$scene" in
        inbox) ;;
        message-menu) click_at 528 166 ;;
        room-menu) click_at 278 177 ;;
        settings-*) ;;
        emoji) click_at 328 734 ;;
        mini-apps) click_at 215 76 ;;
        selection) long_press_at 326 115 ;;
        edit) ;;
        *)
            echo "unknown scene $scene" >&2
            return 1
            ;;
    esac
    sleep 1.2
    xrefresh -display "$display" >/dev/null 2>&1 || true
    sleep 0.5

    local shot="$output/$scene.png"
    case "$scene" in
        message-menu|room-menu)
            # Popups are separate X windows; capture the root so they appear.
            import -window root "$shot"
            ;;
        *)
            import -window "$window" "$shot"
            ;;
    esac
    # Some controls only receive the click after the window gains focus.
    # Retry once when the scene is still pixel-identical to the inbox.
    if [[ -n "${TOLOO_INBOX_REF:-}" && -f "$TOLOO_INBOX_REF" ]]; then
        if node "$root/app/scripts/same-screen.mjs" "$TOLOO_INBOX_REF" "$shot"; then
            echo "$scene did not change after the first click; retrying" >&2
            case "$scene" in
                mini-apps) click_at 215 76 ;;
                emoji) click_at 328 734 ;;
            esac
            sleep 1.2
            xrefresh -display "$display" >/dev/null 2>&1 || true
            import -window "$window" "$shot"
        fi
    fi
    import -window root "$attempt/root.png" 2>/dev/null || true
    xwd -root -silent -out "$attempt/root.xwd" 2>/dev/null || true

    local size
    size=$(stat -c '%s' "$shot")
    echo "$backend $scene screenshot: $size bytes"
    if [[ "$size" -ge 5000 ]]; then
        identify -format '%w %h\n' "$shot" | tee "$output/$scene.size"
        if [[ "$scene" == "inbox" ]]; then
            sleep 1
            import -window "$window" "$output/inbox-settled.png"
        fi
        return 0
    fi

    kill "$app_pid" 2>/dev/null || true
    wait "$app_pid" 2>/dev/null || true
    app_pid=""
    return 1
}

for backend in ${TOLOO_UI_BACKENDS:-winit-software winit}; do
    if capture_with "$backend"; then
        echo "captured $output/$scene.png with $backend"
        exit 0
    fi
done

echo "could not capture a non-blank native screenshot" >&2
for log in "$output"/*/app.log; do
    [[ -f "$log" ]] || continue
    echo "--- $log" >&2
    cat "$log" >&2 || true
done
exit 1
