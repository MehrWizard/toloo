#!/usr/bin/env bash
# Capture and baseline one native inbox scene per theme.
set -euo pipefail

fixtures="${1:?usage: native-scenes.sh <fixture-root> <output-root>}"
output="${2:?usage: native-scenes.sh <fixture-root> <output-root>}"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
mkdir -p "$output"

display="${TOLOO_UI_DISPLAY:-:97}"
for theme in ember midnight daylight forest plum rose; do
    echo "capturing native theme: $theme"
    bash "$root/app/scripts/ui-smoke.sh" \
        "$fixtures/$theme" "$output/$theme" "$display"
    node "$root/app/scripts/native-baseline.mjs" \
        "$output/$theme/inbox.png" "$output/$theme" "inbox-$theme"
done

for scene in message-menu room-menu \
    settings-identity settings-appearance settings-notifications \
    settings-notifications-on settings-security settings-relays \
    emoji mini-apps selection edit; do
    echo "capturing native scene: $scene"
    backends="winit-software winit"
    if [[ "$scene" == "emoji" || "$scene" == "message-menu" ]]; then
        # Color emoji need the OpenGL renderer; softbuffer produces masks.
        backends="winit"
    fi
    ref=""
    if [[ "$scene" == "mini-apps" || "$scene" == "emoji" ]]; then
        ref="$output/ember/inbox.png"
    fi
    fixture="$fixtures/ember"
    if [[ "$scene" == "settings-notifications-on" ]]; then
        fixture="$fixtures/notifications"
    fi
    TOLOO_UI_BACKENDS="$backends" TOLOO_INBOX_REF="$ref" \
        bash "$root/app/scripts/ui-smoke.sh" \
            "$fixture" "$output/$scene" "$display" "$scene"
    node "$root/app/scripts/native-baseline.mjs" \
        "$output/$scene/$scene.png" "$output/$scene" "$scene"
done
