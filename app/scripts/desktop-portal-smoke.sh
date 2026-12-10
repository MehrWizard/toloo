#!/usr/bin/env bash
# Synthetic desktop check: run the Linux app under Xvfb with a real
# xdg-desktop-portal-gtk backend and a notification daemon.
#
# usage: desktop-portal-smoke.sh <fixture-dir> <output-dir> <open|save>
# Must run inside a D-Bus session (dbus-run-session).
set -euo pipefail

fixture="${1:?usage: desktop-portal-smoke.sh <fixture-dir> <output-dir> <open|save>}"
output="${2:?usage: desktop-portal-smoke.sh <fixture-dir> <output-dir> <open|save>}"
mode="${3:?usage: desktop-portal-smoke.sh <fixture-dir> <output-dir> <open|save>}"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
app_bin="$root/target/debug/toloo-app"

mkdir -p "$output"
[[ -x "$app_bin" ]] || {
    echo "missing $app_bin; build with cargo build -p toloo-app" >&2
    exit 1
}
[[ -n "${DBUS_SESSION_BUS_ADDRESS:-}" ]] || {
    echo "run inside dbus-run-session" >&2
    exit 1
}

display="${TOLOO_PORTAL_DISPLAY:-:95}"
export DISPLAY="$display"
export XDG_CURRENT_DESKTOP="${XDG_CURRENT_DESKTOP:-GNOME}"
export XDG_SESSION_TYPE=x11
export XDG_RUNTIME_DIR="$output/runtime"
mkdir -p "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
export TOLOO_APP_DATA_DIR="$fixture"
export SLINT_BACKEND=winit-software

portal_bin="$(command -v xdg-desktop-portal || true)"
portal_gtk_bin="$(command -v xdg-desktop-portal-gtk || true)"
[[ -z "$portal_bin" && -x /usr/libexec/xdg-desktop-portal ]] && portal_bin=/usr/libexec/xdg-desktop-portal
[[ -z "$portal_gtk_bin" && -x /usr/libexec/xdg-desktop-portal-gtk ]] && portal_gtk_bin=/usr/libexec/xdg-desktop-portal-gtk
[[ -n "$portal_bin" && -n "$portal_gtk_bin" ]] || {
    echo "xdg-desktop-portal and xdg-desktop-portal-gtk are required" >&2
    exit 1
}

pids=()
cleanup() {
    for pid in "${pids[@]}"; do
        kill "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
    done
}
trap cleanup EXIT

Xvfb "$display" -screen 0 1200x800x24 -ac >"$output/xvfb.log" 2>&1 &
pids+=($!)
sleep 1
openbox --sm-disable >"$output/openbox.log" 2>&1 &
pids+=($!)
sleep 1

dunst >"$output/dunst.log" 2>&1 &
pids+=($!)
"$portal_gtk_bin" >"$output/portal-gtk.log" 2>&1 &
pids+=($!)
"$portal_bin" >"$output/portal.log" 2>&1 &
pids+=($!)
sleep 2

dbus-monitor --session "interface='org.freedesktop.portal.FileChooser'" >"$output/filechooser.log" 2>&1 &
monitor_file=$!
dbus-monitor --session "interface='org.freedesktop.Notifications'" >"$output/notifications.log" 2>&1 &
monitor_notify=$!
pids+=("$monitor_file" "$monitor_notify")

TOLOO_UI_TEST_NOTIFICATION=1 TOLOO_UI_TEST_FILE_DIALOG="$mode" \
    "$app_bin" >"$output/app.log" 2>&1 &
app_pid=$!
pids+=("$app_pid")

window=""
for _ in $(seq 1 80); do
    if ! kill -0 "$app_pid" 2>/dev/null; then
        echo "app exited before opening a window" >&2
        cat "$output/app.log" >&2 || true
        exit 1
    fi
    window="$(xdotool search --onlyvisible --name "Toloo" 2>/dev/null | head -n 1 || true)"
    [[ -n "$window" ]] && break
    sleep 0.25
done
[[ -n "$window" ]] || {
    echo "no Toloo window" >&2
    exit 1
}
sleep 3
import -window root "$output/$mode-window.png" 2>/dev/null || true

wait_for() {
    local log="$1" needle="$2" label="$3"
    for _ in $(seq 1 60); do
        if grep -q "$needle" "$log"; then
            echo "portal smoke: $label OK"
            return 0
        fi
        sleep 0.5
    done
    echo "portal smoke: missing $label" >&2
    cat "$log" >&2 || true
    return 1
}

if [[ "$mode" == "open" ]]; then
    wait_for "$output/notifications.log" "member=Notify" "desktop notification"
    grep -q "Notification path OK" "$output/notifications.log"
    wait_for "$output/filechooser.log" "member=OpenFile" "FileChooser.OpenFile"
else
    wait_for "$output/filechooser.log" "member=SaveFile" "FileChooser.SaveFile"
fi

# Cancel the portal dialog and let the app log the result.
xdotool key --clearmodifiers Escape 2>/dev/null || true
sleep 1
kill "$app_pid" 2>/dev/null || true
wait "$app_pid" 2>/dev/null || true

# The request is the assertion; cancelling is best-effort because the portal
# dialog may not take keyboard focus under Xvfb.
