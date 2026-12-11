# toloo-app

The Toloo application for day-to-day usage: a Slint UI over `toloo-lib` in one
Rust process. No WebView, no JavaScript runtime, no FFI layer. The normative
protocol specification is in [`../specs/`](../specs/).

## Run

```sh
# Linux build/runtime libraries for the winit backend
sudo apt-get install -y libxkbcommon-dev libfontconfig1-dev \
  libwayland-dev libx11-xcb-dev libxcb1-dev libgl1-mesa-dev

cargo run -p toloo-app
# CPU renderer:
SLINT_BACKEND=winit-software cargo run -p toloo-app
```

Data lives in `$TOLOO_APP_DATA_DIR` (the old `$TOLOO_NATIVE_DATA_DIR` is still
accepted), or the platform data directory (`~/.local/share/toloo-app`,
`%APPDATA%/toloo-app`, `~/Library/Application Support/toloo-app`). An existing
`toloo-native` data directory is migrated on first launch. It contains
`config.vault.json`, `pool.jsonl`, and pool side files. The vault encrypts the
identity and room keys under a passphrase; a legacy plaintext `config.json` is
migrated on first launch.

## Architecture

- `ui/app.slint` — identity, relay, room, invite, and chat UI.
- `ui/rooms.slint` — two-tab inbox (`Messages` / `Mini Apps`), unified
  room+DM list, and the compose FAB.
- `ui/theme.slint` — generated palette that switches at runtime between Ember,
  Midnight, and Daylight; chat backgrounds come from `assets/patterns/`.
- `src/engine.rs` — owned engine thread with a Tokio current-thread runtime,
  `toloo-lib` pool/transports, relay polling, room commit authority, and
  snapshot generation.
- `src/lib.rs` — Slint bridge: commands out, snapshots in via a 10 Hz timer.
- `src/main.rs` — desktop entry point.
- `android_main` in `src/lib.rs` — Android entry point using
  `slint::android::init` and the app's internal data path.

The UI never handles transports or keys directly. The engine uses native
WebSocket/HTTP via `toloo-lib`; TLS currently uses the native `AcceptAny` mode
to support self-signed relays and still needs a per-relay pinning policy.

## Platform integration

- File import/export uses native dialogs (XDG portal on Linux, native pickers
  on Windows/macOS, Storage Access Framework on Android).
- Desktop notifications use `notify-rust` on Unix/macOS and WinRT toasts on
  Windows; Android uses notification channels and permission handling.
- The desktop relay host runs in-process. `Auto-start relay` persists the
  setting and restarts the host after unlock or app launch. On Android the
  host also runs in-process while the UI is open, but `RelayHostService` runs
  in a separate `:relay` foreground-service process with an Android
  Keystore-encrypted copy of the node/room config. When the UI process dies,
  the service acquires the cross-process pool lock and keeps hosting; on
  relaunch the UI stops the service and reclaims the pool, and hosting
  resumes in-process only when auto-start is enabled. The service copy is
  encrypted with a device-bound Android Keystore key rather than the vault
  passphrase, exists only while the host is configured, and is cleared when
  the host stops. Pool appends are flushed per batch and `fdatasync`'d at
  most every second or 4 MiB; compaction and shutdown sync immediately.
- Android uses a bounded pool (8,000 resident events, 500-event per-room tail)
  with a cold JSONL fallback; older chat is served on explicit full-history
  sync. Desktop keeps the full log resident. On unlock and every six hours the
  app assigns room classes and prunes expired chat from both tiers; room state
  is always retained.
- The active room syncs every 10 seconds using a per-room cursor. One
  background room is synced incrementally per minute; background syncs update
  room summaries but never replace the active chat.
- Direct messages use v2 static-static X25519 with cached pair keys. Contacts
  live in the encrypted config, incoming senders are added/updated
  automatically, and depth-2 acks drive delivered status. The active DM syncs
  every 10 seconds; the sidebar shows unread counts and previews.
- SOCKS5 routing is configurable in Settings as `host:port` or
  `socks5://host:port`. It uses a no-auth CONNECT and applies to both
  WebSocket and HTTP(S) relay connections.
- The engine and transport support room files and encrypted DM attachments up
  to 16 MiB. Files are split into 256 KiB pieces, uploaded with signed
  `blob.push` frames, and referenced by `room.blob`/`private.blob` metadata.
  Direct-message pieces use a random per-file ChaCha20-Poly1305 key; download
  verifies and decrypts each piece. Transfers support progress, cancellation,
  and cross-relay piece fallback. The shipped Slint UI is text-only: attach
  buttons, attachment cards, and the transfer banner are not exposed while
  media UX is out of scope.

## Android releases

Android packages are built by `native.yml` (experimental APK CI) and by
`release.yml` on `v*` tags. Tagged builds produce signed per-ABI/universal APKs
and a signed Android App Bundle (`bundleRelease`). `versionName` comes from
`app/Cargo.toml`, or from the release tag in `release.yml`; `versionCode` is
derived as `major*1_000_000 + minor*1_000 + patch`, so releases only need the
normal version bump.

Signing secrets:

- `ANDROID_KEYSTORE_BASE64` — base64 of the release `.jks`
- `ANDROID_KEYSTORE_PASSWORD`
- alias is fixed to `toloo`

Google Play publishing is optional. Set `PLAY_SERVICE_ACCOUNT_JSON` to a
service-account JSON with the Play Developer API enabled and app-level release
permissions. On tagged builds the AAB is uploaded to the `internal` track with
status `completed`; without the secret the job skips publishing and the AAB is
still attached to the GitHub release. The package must already exist in Play
Console, so the first AAB may need a manual upload.

To set it up, enable the Google Play Android Developer API in a Google Cloud
project, create a service account, invite its email in Play Console with
release permissions for the app, and store the downloaded JSON key as the
`PLAY_SERVICE_ACCOUNT_JSON` repository secret.

## Tests

The `App → Native UI smoke (Xvfb)` CI job seeds the deterministic ignored
`seed_ui_fixture_deterministic` vault one environment per theme, launches the
Slint app in a virtual X server, captures each inbox, and compares them with
`app/tests/baselines/native-inbox-<theme>.png` at a 0.2% budget. The same job
gates all five settings tabs plus the message menu, room menu, emoji panel,
Mini Apps, selection, and edit scenes. Run it locally with:

```sh
cargo build -p toloo-app
bash app/scripts/seed-native-fixtures.sh /tmp/toloo-ui
bash app/scripts/native-scenes.sh /tmp/toloo-ui /tmp/toloo-ui-shots
```

If a baseline is missing, the script writes it; review and commit the matching
`app/tests/baselines/native-*.png` file.

`App → uiprobe geometry/smoke` runs the engine-free fixture window on Slint's
testing backend at three window sizes and runs a click-everything smoke pass.

`App → Desktop portal smoke (Xvfb)` validates the Linux portal file dialog and
notification path against `xdg-desktop-portal-gtk` and Dunst.

Physical Android validation is captured with
`app/scripts/android-device-check.sh` and follows
[`docs/DEVICE_VALIDATION.md`](../docs/DEVICE_VALIDATION.md).

```sh
cargo test -p toloo-app
# Optional live relay transport test:
TOLOO_TEST_RELAY=ws://127.0.0.1:17701 cargo test -p toloo-app syncs_via_configured_relay
TOLOO_TEST_RELAY=http://127.0.0.1:17702/toloo cargo test -p toloo-app syncs_via_configured_relay
```

## Licensing

Slint is available under GPL-3.0-only, a royalty-free option, or a commercial
license. Confirm which applies to Toloo before distributing binaries. This is
independent of the protocol crate licenses.

## Android

Slint Android requires **API 26 minimum**, Skia/OpenGL ES (or Vulkan), Java 17,
and the Android SDK/NDK (CI uses NDK 27.0.12077973). Android packaging uses
Gradle (`app/android/`) with a Kotlin `NativeActivity` and AndroidX
SplashScreen. Signed release APKs are built by `.github/workflows/release.yml`
and the `App` workflow (`.github/workflows/native.yml`). CI signs with the
project's release keystore from the `ANDROID_KEYSTORE_BASE64` and
`ANDROID_KEYSTORE_PASSWORD` Actions secrets:

```sh
# Download the versioned APK from the App workflow or GitHub Release, then:
adb install -r toloo-app-<version>-android-arm64-v8a.apk     # modern phones
adb install -r toloo-app-<version>-android-armeabi-v7a.apk   # 32-bit ARM devices
# Universal fallback (both ABIs, slower install):
adb install -r toloo-app-<version>-android-universal.apk
```

Release APKs have been installed and exercised on physical Android 8+ devices
as part of release validation. Continue checking current builds on API
26-class hardware, including upgrades and this app's IME/touch behavior. Slint
has no documented Android software renderer, which is why the
`SLINT_BACKEND=software` plan is not applicable here. The Kotlin activity holds
Android's native SplashScreen until Rust reports the first engine snapshot,
with a 1.5-second safety release. Prefer the per-ABI APKs for the shortest
install.

`android-smoke.yml` builds an x86_64 debug APK and runs it on API 26 and API
35 emulators, recording screenshots, logcat, APK size, and RSS samples. A
debug-only `RelayServiceSmokeActivity` then kills the UI process and the test
asserts the `:relay` service process survives, accepts a WebSocket upgrade,
and is stopped when the app relaunches. Those emulator jobs use SwiftShader
and are not a substitute for physical-device GPU, IME, OEM-kill, thermal, or
benchmark validation.
