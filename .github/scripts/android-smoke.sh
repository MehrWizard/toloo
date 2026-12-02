#!/usr/bin/env bash
set -euxo pipefail

API_LEVEL="${1:?usage: android-smoke.sh <api-level>}"

adb install -r app-debug.apk
adb logcat -c || true
adb shell am start -W -n com.irandawn.toloo/.TolooActivity | tee start.txt
sleep 2
adb shell pidof com.irandawn.toloo > pid-2s.txt || true
adb exec-out screencap -p > screen-2s.png || true
adb shell dumpsys meminfo com.irandawn.toloo > meminfo-2s.txt || true
sleep 8
adb shell pidof com.irandawn.toloo > pid-10s.txt || true
adb exec-out screencap -p > screen-10s.png || true
adb shell dumpsys meminfo com.irandawn.toloo > meminfo-10s.txt || true
sleep 20
adb shell pidof com.irandawn.toloo > pid-30s.txt || true
adb shell dumpsys meminfo com.irandawn.toloo > meminfo-30s.txt || true
adb logcat -b crash -d > crash.txt || true
adb logcat -d -v threadtime > full-logcat.txt || true
grep -Ei 'AndroidRuntime|FATAL|DEBUG|signal|toloo|libc|backtrace' full-logcat.txt > filtered.txt || true
cat crash.txt || true
test -s pid-30s.txt
! grep -q 'com.irandawn.toloo' crash.txt
{
  echo "api=$API_LEVEL"
  echo "apk_size_bytes=$(cat apk-size.txt)"
  echo "pss_2s=$(grep -m1 'TOTAL PSS' meminfo-2s.txt || true)"
  echo "pss_10s=$(grep -m1 'TOTAL PSS' meminfo-10s.txt || true)"
  echo "pss_30s=$(grep -m1 'TOTAL PSS' meminfo-30s.txt || true)"
} | tee metrics.txt

adb logcat -c || true
adb shell am start -W -n com.irandawn.toloo/.RelayServiceSmokeActivity | tee smoke-start.txt
for i in $(seq 1 30); do
  if adb logcat -d -s TolooSmoke | grep -q 'relay smoke ready'; then break; fi
  sleep 1
done
adb logcat -d -s TolooSmoke | tee smoke-logcat.txt
grep -q 'relay smoke ready' smoke-logcat.txt

main_pids() {
  adb shell ps -A | awk '$NF == "com.irandawn.toloo" { print $2 }'
}
relay_pids() {
  adb shell ps -A | awk '$NF == "com.irandawn.toloo:relay" { print $2 }'
}
for i in $(seq 1 20); do
  if [ -n "$(relay_pids)" ]; then break; fi
  sleep 1
done
test -n "$(relay_pids)"
for i in $(seq 1 20); do
  if adb logcat -d -s TolooRelay | grep -q 'relay client bound'; then break; fi
  sleep 1
done
adb logcat -d -s TolooRelay | tee relay-client-logcat.txt
grep -q 'relay client bound' relay-client-logcat.txt

adb shell input keyevent KEYCODE_HOME
sleep 2
adb shell am kill com.irandawn.toloo || true
sleep 2
adb shell ps -A > processes-after-kill.txt || true
main_pids > main-pid-after-kill.txt
relay_pids > relay-pid-after-kill.txt
cat processes-after-kill.txt
if [ -s main-pid-after-kill.txt ]; then
  adb root
  adb wait-for-device
  for pid in $(cat main-pid-after-kill.txt); do
    adb shell kill -9 "$pid" || true
  done
  sleep 2
  adb shell ps -A > processes-after-kill.txt || true
  main_pids > main-pid-after-kill.txt
  relay_pids > relay-pid-after-kill.txt
fi
test ! -s main-pid-after-kill.txt
test -s relay-pid-after-kill.txt

adb forward tcp:17701 tcp:17701
python3 - <<'PY'
import base64
import os
import socket
import time

deadline = time.time() + 45
last = None
while time.time() < deadline:
    try:
        sock = socket.create_connection(("127.0.0.1", 17701), timeout=2)
        key = base64.b64encode(os.urandom(16)).decode()
        request = (
            "GET / HTTP/1.1\r\n"
            "Host: 127.0.0.1\r\n"
            "Upgrade: websocket\r\n"
            "Connection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\n"
            "Sec-WebSocket-Version: 13\r\n\r\n"
        )
        sock.sendall(request.encode())
        response = sock.recv(4096)
        sock.close()
        if b" 101 " in response.split(b"\r\n", 1)[0]:
            print("relay websocket handshake OK")
            break
        last = response[:200]
    except OSError as error:
        last = error
    time.sleep(1)
else:
    raise SystemExit(f"relay did not accept a websocket: {last}")
PY

adb logcat -c || true
adb shell am start -W -n com.irandawn.toloo/.TolooActivity \
  -a android.intent.action.MAIN -c android.intent.category.LAUNCHER \
  -f 0x10008000 | tee start-after-relay.txt
grep -q 'Activity: com.irandawn.toloo/.TolooActivity' start-after-relay.txt
sleep 6
adb shell ps -A > processes-after-relaunch.txt || true
adb logcat -d -v threadtime > after-relaunch-logcat.txt || true
main_pids > main-pid-after-relaunch.txt
test -s main-pid-after-relaunch.txt
! grep -q 'Toloo engine failed' after-relaunch-logcat.txt
python3 - <<'PY'
import base64
import os
import socket
import time

def upgrades():
    sock = socket.create_connection(("127.0.0.1", 17701), timeout=2)
    key = base64.b64encode(os.urandom(16)).decode()
    request = (
        "GET / HTTP/1.1\r\n"
        "Host: 127.0.0.1\r\n"
        "Upgrade: websocket\r\n"
        "Connection: Upgrade\r\n"
        f"Sec-WebSocket-Key: {key}\r\n"
        "Sec-WebSocket-Version: 13\r\n\r\n"
    )
    sock.sendall(request.encode())
    response = sock.recv(4096)
    sock.close()
    return b" 101 " in response.split(b"\r\n", 1)[0]

deadline = time.time() + 15
while time.time() < deadline:
    try:
        if upgrades():
            time.sleep(1)
            continue
        print("relay stopped accepting upgrades after relaunch")
        break
    except OSError:
        print("relay stopped accepting upgrades after relaunch")
        break
else:
    raise SystemExit("relay still answers websocket upgrades after relaunch")
PY
adb shell am force-stop com.irandawn.toloo || true
