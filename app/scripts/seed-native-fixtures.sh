#!/usr/bin/env bash
# Seed one deterministic native fixture per theme.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
fixtures="${1:?usage: seed-native-fixtures.sh <fixture-root>}"
mkdir -p "$fixtures"

cd "$root"
for theme in ember midnight daylight forest plum rose; do
    rm -rf "$fixtures/$theme"
    echo "seeding native theme: $theme"
    TOLOO_SEED_DIR="$fixtures/$theme" \
    TOLOO_SEED_THEME="$theme" \
    TOLOO_SEED_PATTERN="dots" \
        cargo test -p toloo-app seed_ui_fixture_deterministic -- --ignored --nocapture
done

rm -rf "$fixtures/notifications"
echo "seeding native fixture: notifications enabled"
TOLOO_SEED_DIR="$fixtures/notifications" \
TOLOO_SEED_THEME="ember" \
TOLOO_SEED_PATTERN="dots" \
TOLOO_SEED_NOTIFY="1" \
    cargo test -p toloo-app seed_ui_fixture_deterministic -- --ignored --nocapture
