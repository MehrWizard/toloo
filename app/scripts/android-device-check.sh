#!/usr/bin/env bash
# Collect a physical-Android validation report for a Toloo APK.
#
# usage: android-device-check.sh <apk> [output-dir]
#
# This is intentionally not run in CI: it needs a connected device. It
# installs the APK, captures a cold start, screenshots, RSS samples, crash
# logs, IME/display/thermal properties, and a gfxinfo snapshot for manual
# review. It does not assert visual behavior.
set -euo pipefail

apk="${1:?usage: android-device-check.sh <apk> [output-dir]}"
out="${2:-android-device-report}"
package="com.irandawn.toloo"
activity="$package/.TolooActivity"
mkdir -p "$out"

command -v adb >/dev/null 2>&1 || {
    echo "adb is not installed" >&2
    exit 1
}
adb wait-for-device

if [[ -z "${ANDROID_SERIAL:-}" ]]; then
    count=$(adb devices | awk 'NR > 1 && $2 == "device" { n++ } END { print n + 0 }')
    if [[ "$count" -ne 1 ]]; then
        echo "connect exactly one device or set ANDROID_SERIAL (found $count)" >&2
        adb devices -l >&2
        exit 1
    fi
fi

{
    echo "manufacturer=$(adb shell getprop ro.product.manufacturer | tr -d '\r')"
    echo "model=$(adb shell getprop ro.product.model | tr -d '\r')"
    echo "device=$(adb shell getprop ro.product.device | tr -d '\r')"
    echo "sdk=$(adb shell getprop ro.build.version.sdk | tr -d '\r')"
    echo "release=$(adb shell getprop ro.build.version.release | tr -d '\r')"
    echo "abi=$(adb shell getprop ro.product.cpu.abi | tr -d '\r')"
    echo "fingerprint=$(adb shell getprop ro.build.fingerprint | tr -d '\r')"
    echo "serial=${ANDROID_SERIAL:-$(adb get-serialno)}"
} | tee "$out/device.txt"

adb shell wm size >"$out/display.txt" 2>&1 || true
adb shell wm density >>"$out/display.txt" 2>&1 || true
adb shell ime list -s >"$out/imes.txt" 2>&1 || true
adb shell settings get secure default_input_method >"$out/default-ime.txt" 2>&1 || true
adb shell dumpsys battery >"$out/battery.txt" 2>&1 || true
adb shell dumpsys thermalservice >"$out/thermal.txt" 2>&1 || true

adb install -r "$apk" | tee "$out/install.txt"
adb logcat -c || true
adb shell am force-stop "$package" || true
sleep 1

adb shell am start -W -n "$activity" | tee "$out/start.txt"
for delay in 2 10 30; do
    sleep "$delay"
    adb shell pidof "$package" >"$out/pid-${delay}s.txt" 2>&1 || true
    adb shell dumpsys meminfo "$package" >"$out/meminfo-${delay}s.txt" 2>&1 || true
    adb exec-out screencap -p >"$out/screen-${delay}s.png" 2>/dev/null || true
done

adb shell dumpsys gfxinfo "$package" >"$out/gfxinfo.txt" 2>&1 || true
adb shell dumpsys activity activities >"$out/activities.txt" 2>&1 || true
adb logcat -b crash -d >"$out/crash.txt" 2>&1 || true
adb logcat -d -v threadtime >"$out/logcat.txt" 2>&1 || true

{
    echo "device: $(grep '^model=' "$out/device.txt" | cut -d= -f2-)"
    echo "api: $(grep '^sdk=' "$out/device.txt" | cut -d= -f2-)"
    echo "start_total_ms: $(sed -n 's/^TotalTime: *//p' "$out/start.txt" | head -1)"
    echo "start_wait_ms: $(sed -n 's/^WaitTime: *//p' "$out/start.txt" | head -1)"
    echo "pss_2s: $(grep -m1 'TOTAL PSS' "$out/meminfo-2s.txt" || true)"
    echo "pss_10s: $(grep -m1 'TOTAL PSS' "$out/meminfo-10s.txt" || true)"
    echo "pss_30s: $(grep -m1 'TOTAL PSS' "$out/meminfo-30s.txt" || true)"
    echo "default_ime: $(tr -d '\r' <"$out/default-ime.txt" | tail -1)"
} | tee "$out/summary.txt"

if [[ -s "$out/crash.txt" ]]; then
    echo "crash log is not empty; see $out/crash.txt" >&2
    exit 1
fi

echo
echo "Wrote $out. Complete the manual checklist in docs/DEVICE_VALIDATION.md."
