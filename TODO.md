# TODO — Current Roadmap

The original spec-gap tracker (Feb 2026) is retired; all Relay-conformance
gaps it tracked were implemented or consciously removed. History lives in
git. Current remaining work, in priority order:

## 0.2.6 uiprobe UI probing

- [x] Add a detached `spike/uiprobe` crate using uiprobe 0.18.8 against the
      pinned Slint 1.18.1.
- [x] Add a feature-gated, engine-free fixture window and CI startup sweep at
      1120x760, 900x700, and 640x480 plus a click-everything smoke pass.
- [x] Gate the uiprobe job; it currently reports **0 findings**.
- [x] Fix the issues it found: text inputs now expose the placeholder as an
      accessible label, and settled offscreen phone panes are hidden so they
      are not reported as outside the window.
- [x] Wire uiprobe hooks for the file picker, clipboard, and data directory;
      the hooks scenario exercises the picker and clipboard.
- [x] Enable the coverage gate. Scenarios now open both room menus, both
      message-menu variants, the compose menu, every sheet, the settings tabs
      in both vault/notification states, the emoji panel, phone navigation,
      selection, and both lock modes. It inventories 94 interactive elements,
      reaches all of them, and reports 0 uncovered.
- [x] Replace the broad allow entries. One narrow exception remains: "Remove
      identity from this device" sits below the settings sheet's scroll fold
      and is not reachable without pointer scrolling.

## 0.2.2 Native smoke follow-up

- [x] Native Xvfb UI smoke with a seeded fixture vault, visible-window check,
      non-blank capture requirement, software/OpenGL fallback, and uploaded
      screenshots plus logs.
- [x] Fixed delivery state leaking onto peer messages (only own messages show
      `sent`/`failed`).
- [x] Native pixel baselines: fixed identity/room/peer keys, a fixtures-gated
      deterministic clock, a short room/DM history, stable appearance settings,
      and one inbox baseline per theme (six scenes) at a 0.2% budget.

## 0.2.1 UI polish

- [x] Emoji: 470+ entries, multilingual aliases (fa/ar/es/fr/de), unit-tested
      search normalization, emoji-font stacks, and larger native grid cells.
- [x] Rounded-square avatars with palette-tinted backgrounds on both clients.
- [x] Rebuilt message bubbles (softer radius, tighter meta, no hard border).
- [x] Composer placeholder centering and multiline alignment on native/web.
- [x] Six named themes with palette swatches in the picker.
- [x] Faster motion (90/140/200 ms) and spring-out easing.
- [x] Replaced the malformed settings icon and refreshed the shared icon set.
- [x] Removed the relay footer; the inbox header now shows signal + best sync
      RTT, colored green/yellow/red.
- [x] Mini Apps uses a centered apps icon instead of the off-center logo mark.
- [x] Deterministic UI fixture and pixel baselines for inbox, emoji, all six
      themes, and all four backgrounds in CI (0.15% budget).
- [x] Native Xvfb UI smoke: the seeded fixture launches with the software
      backend and uploads screenshots/logs from CI.
- [x] Native pixel baseline for the deterministic inbox fixture.
- [x] DM previews/unread now populate after auto-unlocked reload.
- [ ] Native screenshots beyond the captured scenes (e.g. settings toggles
      mid-interaction) remain optional.
- [ ] Real-device animation/IME checks remain open; the capture harness and
      checklist are in `app/scripts/android-device-check.sh` and
      `docs/DEVICE_VALIDATION.md`.

## 0.2.0 UI foundation

- [x] Shared appearance tokens: three themes (Ember, Midnight, Daylight),
      four chat backgrounds (Plain, Dots, Grid, Waves), and motion durations
      in `assets/contract.json`; native `Theme.apply` switches palettes at
      runtime and web switches `data-theme`.
- [x] Inbox shell: `Messages` / `Mini Apps` tabs above search, one unified
      room + DM list sorted by recency, the `DIRECT MESSAGES` bar removed,
      and a single bottom-right compose FAB replacing both header `+`
      buttons. Import moved into the FAB menu.
- [x] Message actions: quick-reaction row, Copy, Edit/Delete for own
      messages, Report, Block, Trust, and Distrust, replacing protocol
      jargon and the flat menu.
- [x] Appearance settings: theme, chat background, RTL, and motion controls.
- [x] Notification privacy: sender-name and message-preview toggles on both
      clients, applied to the real notification payload.
- [x] Motion: web view/modal/menu/row entrances and a native motion setting;
      both clients honor reduced motion.
- [x] UI guidelines and references in `docs/UI_GUIDELINES.md`.
- [x] Expanded parity tests (tabs, themes, patterns, motion, icon
      safety), browser E2E for the inbox shell/appearance/message menu, and
      optional E2E screenshots via `TOLOO_E2E_ARTIFACTS`.
- [x] Pixel-diff baselines for the deterministic web fixture across all six
      themes and four chat backgrounds, plus the deterministic native inbox;
      all are gates. Real-device motion/IME frame checks remain open.

## Documentation & repository hygiene

- [x] Move the normative specification into `specs/`, including the pending
      local edits from the old standalone spec repository.
- [x] Archive retired Python/JS/TS prototypes, the old spec snapshot, branding
      drafts, and the old binary archive out of tree with README notes.
- [x] Document the isolated-compositor rule for native GUI tests and
      screenshots.
- [x] Rename source directories to `app/`, `cli/`, `core/`, `lib/`, `wasm/`,
      and `web/`; product/package names remain `toloo-*`.
- [x] Consolidate all benchmark code, scripts, templates, and assets under
      `bench/`; results and the dashboard now live only in
      `MehrWizard/toloo-benchmarks`.
- [x] Keep README, TODO, component docs, and spec indexes current with each
      release (recurring release checklist; refreshed here).

## Client tier (constrained devices — Galaxy J5 2016 class)

- [x] `PoolConfig` tiered storage: resident-event cap, cold-log fallback,
      and tail-bounded queries are implemented and covered by pool tests.
- [x] Bound `Pool::open` replay: with tiered storage enabled, the hot log is
      trimmed in two streaming passes before loading. Room-state events and
      per-room chat tails stay resident; older chat moves to cold storage.
      Cold full-history queries now filter by room and event type.
- [x] Native Android opens a bounded pool (8,000 resident events, 500-event
      per-room tail) with the cold JSONL fallback; desktop remains unlimited.
- [x] Room-class retention defaults and per-room overrides are implemented
      (`RoomClass`, `get_room_retention`, `prune_retention_configured`).
- [x] Native client assigns room classes (owned rooms = personal, public join
      rule = public, otherwise private) and runs hot+cold retention pruning on
      unlock and every six hours. The CLI relay also runs a six-hour retention
      worker. Room-state events are retention-proof.
- [x] Client UI: background rooms as sync cursors only. Native and web keep
      per-room cursors; native syncs the active room every 10s, web syncs the
      active room/DMs every 12s, and both sync one background room per minute.
      Background refreshes update summaries without replacing the active chat.
      Cursors are in-memory, so a restart performs one tail resync.
- [x] Client UI: per-room LRU tail windows + batched foreground ingest.
      Native caches room summaries and up to eight 300-message windows keyed
      by pool shard versions; sync responses and locally authored commits use
      `Pool::put_batch` instead of per-envelope writes.
- [x] Client UI: virtualized message list. Slint `ListView` instantiates only
      visible message rows while preserving autoscroll and message selection.

## Toloo app (2026-11-01)

### Chat stabilization

- [x] Native: persistent `VecModel`s with per-id reconciliation, coalesced
      snapshot application, snapshot revisions, cached avatars, per-room
      composer drafts, and optimistic pending/failed message snapshots.
- [x] Native: stick-to-bottom scrolling, new-message pill, day separators,
      lighter message bodies, larger action targets, menu clamping, and
      persistent phone panes.
- [x] Native: `room.react`/`room.edit` ingestion, reaction chips, quick-react
      menu, and edit-in-composer flow with an explicit editing banner.
- [x] Web: stable message references to avoid DOM churn, room-generation
      guards, stick-to-bottom/new-message pill, day separators, read marks only
      at the bottom, and room/DM state cleanup on navigation.
- [x] Web: emoji insertion at the cursor, composer refocus after send/close,
      DM emoji parity, and a shared emoji list.
- [x] Verification: native reconciliation/reaction/edit tests and browser E2E
      for emoji/focus, day separators, scroll-up while receiving, and the
      new-message pill.
- [x] Move native relay I/O off the command loop: room sync/publish, key-holder
      commits, and private-message sync/send now run through a network worker
      and return results to the engine event loop. Room switches and composer
      input no longer wait behind relay timeouts. Blob transfers retain their
      existing synchronous path because the UI is text-only.
- [x] Native: restore per-room and per-DM scroll offsets on switch, falling
      back to the bottom for keys without a saved position. Verified in a caged
      niri session for rooms and encrypted DMs.
- [x] Native and web: auto-growing multiline composer, viewport re-pinning
      when the IME/emoji panel/composer changes height, stable drag selection,
      Telegram-style emoji categories with search, one compose action for new
      messages/rooms/joins, and categorized settings tabs.
- [x] Optional passphrase: new native and web identities use an encrypted vault
      unlocked by a device key, with passphrase enable/remove controls in
      Security settings. Existing passphrase vaults still unlock normally.
- [x] Native/web parity contract test covering settings sections and tabs,
      generated emoji data, theme tokens, icons, and breakpoints.
- [x] Add a physical-device capture harness and validation runbook for IME,
      notifications, dialogs, relay lifecycle, RSS, thermal, and gfxinfo.
- [ ] Execute the physical Android validation; OEM IME/GPU behavior still
      needs hardware.

- [x] `toloo-app` crate: Slint UI + engine thread over `toloo-lib`; native
      WS/HTTP transports, local Pool, config persistence, room authority.
- [x] Desktop build and engine tests (identity, restore, create room, send,
      committed status, WS and HTTP relay sync).
- [x] `native.yml` (App workflow): desktop release builds + experimental
      Android APK job; release workflow now ships app binaries instead of
      Tauri.
- [x] Remove the Tauri app from `main`; its last snapshot is preserved as the
      `toloo-app-legacy` tag.
- [x] Install and exercise release APKs on physical Android 8+ devices:
      IME, emoji keyboard, selection handles, Back navigation, and upgrades.
- [x] Android emulator CI coverage: API 26 and API 35 x86_64 jobs cover
      install/launch, screenshots/logcat, APK size, RSS samples at 2/10/30
      seconds, and the relay-service process-death handoff. The workflow is
      implemented; its first GitHub Actions run is still pending.
- [ ] Physical Android device validation: API 26-class hardware is still
      required for GPU-driver coverage, OEM background-process killing,
      representative RSS/thermal/multi-hour behavior, and target-device
      benchmarks.
- [x] Android release signing/AAB and store packaging: tagged CI builds now
      produce signed APKs plus a signed AAB, derive `versionName` from the
      tag and `versionCode` from semver, and optionally upload the AAB to the
      Play internal track via `PLAY_SERVICE_ACCOUNT_JSON`. Without the secret
      the upload job skips and the AAB ships as a release asset. Android
      packaging is CI-only by policy, so the first tagged run is the build
      verification.
- [x] Encrypted local vault: setup/unlock passphrase, plaintext config
      migration, and room keys encrypted with the identity.
- [x] Native file open/save dialogs, desktop notifications, relay-host
      auto-start, and Android foreground-service lifecycle cleanup.
- [x] Native moderation actions and UI: delete, flag, block/unblock, attest.
- [x] Native private messages/DM UI: v2 encrypted messages with cached pair
      keys, contact auto-discovery, depth-2 delivery acks, unread/read marks,
      encrypted composer, sidebar rows, and a new-DM sheet.
- [x] Blob transfer design and relay support: signed `0x02` upload frames
      carry a `blob.push` envelope plus one piece; pieces are stored by hash
      with a per-blob manifest; `blob.fetch` returns one piece for a piece
      hash or a stored-piece list for a blob hash. WebSocket JSON responses
      now use text frames. Covered by pool, handler, WebSocket, and HTTP
      transport tests.
- [x] Text-only launch UI: the native and web clients expose text chat only;
      attach buttons, attachment cards, and the transfer banner are removed.
      Blob core/transport/engine/client APIs, metadata handling, and transport
      tests remain for a future media UI.
- [x] Native room file attachment plumbing: desktop/Android file pickers,
      16 MiB cap, 256 KiB split + `blob.push` uploads over WS/HTTP, committed
      `room.blob` metadata plus a referencing message, and verified download
      with a native save dialog. Engine round-trip and the Android SAF path are
      retained; the shipped UI is text-only, so attachment cards/save controls
      are not exposed.
- [x] Native encrypted DM/private blob attachment plumbing: a random per-file
      key encrypts each 256 KiB piece with ChaCha20-Poly1305, `private.blob`
      metadata carries the manifest/key/plain size, and download
      verifies/decrypts/saves. Private metadata syncs alongside messages; the
      encrypted round-trip is engine-tested. The shipped UI is text-only.
- [x] Blob transfer polish: upload/download progress, cancellation, and
      resumable piece fetching across relays. `toloo-lib` has a shared
      `BlobTransferControl` wired through multi-relay upload and
      per-piece download, so pieces already fetched from one relay are kept
      when another relay supplies the remainder; cancellation is checked
      between pieces. Native and browser clients expose transfer
      snapshot/cancel APIs, and cancelled transfers abort without publishing
      metadata. The shipped UI is text-only, so progress banners are not
      shown. Covered by relay-resume and cancellation transport tests and
      engine tests.
- [x] Native background sync for non-active rooms and DMs: one room is synced
      incrementally per minute, and inactive DMs fetch private events once per
      minute; the active room/DM keep their 10-second cadence.
- [x] Android background relay hosting after process death: `RelayHostService`
      runs in the `:relay` process and keeps an Android Keystore-encrypted
      copy of the node/room config. The UI binds through a death recipient,
      stops the service relay before opening the pool, and the service
      acquires a cross-process `flock` and reopens the pool when the UI
      process dies. App relaunch reclaims the pool and stops the service.
      CI on API 26/35 kills the UI process, verifies the service survives and
      completes a WebSocket handshake, then verifies relaunch stops it (the
      workflow is implemented; first run pending). Service-process restart
      relies on the encrypted store; hosting resumes
      in-process after relaunch only when auto-start is enabled. Force-stop,
      reboot, and OEM process killers remain physical-device coverage.
- [x] Document the desktop portal/dialog/notification validation procedure
      in `docs/DEVICE_VALIDATION.md`.
- [x] Add a synthetic Xvfb desktop job with a real session bus,
      `xdg-desktop-portal-gtk`, Dunst, and DBus assertions for
      `FileChooser.OpenFile`, `FileChooser.SaveFile`, and `Notifications.Notify`.
- [ ] Execute the desktop validation on a real interactive Linux portal,
      macOS, and Windows; synthetic portal coverage does not replace that.
- [ ] iOS build/test support — deferred and excluded from builds/tests until
      an Apple Developer Program membership exists. Requirements: paid
      membership for Ad Hoc/TestFlight/App Store and real-device distribution;
      a macOS/Xcode build path (GitHub-hosted macOS runners suffice); an iOS
      app target plus validation of the pinned Slint 1.18.1 iOS backend; and a
      signed IPA for real-device farms. Simulator builds need no paid account.
      A free Apple ID is not viable: 3 devices, 3 apps per device, 10 App IDs,
      profiles expiring after 7 days, and no Ad Hoc/TestFlight/App Store
      distribution.
- [x] Android API 24–25 alternative is explicitly out of scope for Slint;
      it would require native Android UI + FFI or another WebView shell.

## Networking

- [x] SOCKS5 client-side routing: hand-rolled no-auth CONNECT in
      `toloo-lib`, applied to WebSocket and HTTP(S) clients; CLI global
      `--socks5` flag and a persisted native Settings field.
- [x] Batched fsync policy in the pool append path: appends are flushed to the
      OS per batch, `fdatasync` runs at most every second or after 4 MiB of
      unsynced data (configurable via `PoolConfig` and relay flags), and
      compaction/shutdown force a sync. Verified at the syscall level with an
      `LD_PRELOAD` trace.

## Shared core & browser (2026-11-01)

- [x] Extract portable `toloo-core` (no I/O, no tokio, no TLS) and make
      `toloo-lib` re-export it; native runtime keeps pool/transport/requests/
      trust/keystore. `toloo-lib` crypto deps are now feature-gated.
- [x] `toloo-wasm` release target: JSON contract, `wasm-bindgen` exports,
      `PairKeyCache`, wasm32 tests (Node) and a generated-package smoke test.
- [x] Wasm client protocol surface: all event builders, all request builders,
      chain verification/batching, private v2 with cached pair keys,
      membership (shared core algorithm), room rules, discovery URI/file,
      PoW solve/verify, hashing/base64, envelope metadata.
- [x] Core CI workflow: native workspace tests/checks + wasm tests/build.
- [x] SolidJS browser client (`web/`): onboarding, identity persistence,
      relay settings, create/join rooms, verified sync, IndexedDB envelope
      store, membership display, chat/send, invites, responsive UI.
- [x] Browser store layer (IndexedDB) and JS transport (WebSocket/HTTP) using
      wasm `envelopeInfo`/`buildMembership`/`RoomRules`. Transport policy:
      `https:` pages use only `https/wss`; `http:` pages use only `http/ws`;
      enforced in the adapter + covered by unit tests.
- [x] Relay conformance fix: `pool.exchange`/`events.sync` now return
      uncommitted room events so browser key holders can discover and commit
      pending joins/messages (§7.7.3).
- [x] Browser-compatible HTTP relay endpoint: CORS preflight/response headers,
      plus `toloo relay --http-port <port> --http-path <path>` for local HTTP
      testing.
- [x] Retire `toloo-js`; the legacy client is archived out of tree and the
      browser client uses `toloo-wasm` + `toloo-web`.
- [x] Web client: direct-message conversations with cached pair keys, encrypted
      send/receive, contact key storage, delivery acks, and private-event sync.
- [x] Web client: encrypted local vault for identity/room keys, with
      setup/unlock and migration from plaintext IndexedDB records.
- [x] Web client: notifications (Notification API, permission toggle, room
      and DM delivery) and moderation UI (flag, delete, block/unblock, attest).
- [x] Web client: offline/service-worker shell: production builds generate a
      content-versioned `sw.js` that precaches the app HTML/JS/CSS/wasm/icons,
      serves navigations network-first with a cached shell fallback, and uses
      cache-first for immutable assets. Includes a web app manifest; verified
      with a fully offline reload in Chromium.
- [x] Web client: message reactions/edits UI: `room.react`/`room.edit` wasm
      builders are wired through the client; the chat shows aggregated unique
      emoji reactions with a quick picker, applies only the original author's
      latest edit with an `edited` marker, updates sidebar previews, and
      persists both across reloads. Verified end-to-end in Chromium.
- [x] Web client: blob upload/download implementation. Binary WebSocket and
      HTTP/CORS transfer paths, room and encrypted DM metadata, verified piece
      download, progress/cancel, and cross-relay fallback remain in the client
      library. The shipped UI is text-only (see above), so the browser E2E now
      covers room chat and encrypted DM text instead of media flows.
- [x] Deployment CSP for `toloo-web`: production builds inject a
      scheme-paired CSP (`connect-src 'self' https: wss:` by default;
      `TOLOO_WEB_CSP_INSECURE=1` builds for HTTP/LAN use `http: ws:`). Scripts
      stay same-origin with `wasm-unsafe-eval`; Vite dev remains CSP-free.
      Verified the wasm client, offline shell, and chat interactions under the
      secure policy.
- [x] Index uncommitted room events instead of scanning all shards in
      `get_pending`: a per-room `(ts, id, slot)` index now serves
      `get_pending`/`get_uncommitted`, is cleaned when an event is removed or
      committed, and is rebuilt with the other secondary indexes. Covered by
      ordering, type-filter, limit, batch-insert, and commit-replacement
      tests.
- [x] Blob split/reassemble helpers in wasm: `splitBlob` returns the manifest
      plus base64url pieces, `assembleBlob` verifies and rejoins them, and
      `makeBlobPush`/`encodeBlobPushFrame`/`decodeBlobPieceFrame`/
      `requestBlobFetch(hash)` cover the transfer pieces. Covered by contract
      and generated-package smoke tests.
- [x] SIMD-vs-scalar wasm comparison: `wasm/bench-simd.mjs` builds isolated
      scalar and `+simd128` packages and measures `envelopeInfo`/`verifyChain`
      on 256 B–12 KiB envelopes. Nine interleaved rounds on the host put every
      operation within ±2% (no meaningful end-to-end gain) while SIMD grew the
      wasm binary by 6.2% (665 → 706 KiB). The shipped web package stays
      scalar; the `simd` feature remains available for parser-heavy workloads.
- [ ] Benchmarks on real target devices (older phones).

## Verification

- [x] Transport unit tests (`web/src/lib/transport.test.ts`), web build
      in core CI.
- [x] Automated browser E2E tests: a dependency-free Chromium CDP harness
      starts the real CLI relay and two isolated browser profiles, then covers
      identity setup → relay configuration → room create/share → join → send →
      key-holder commit → cross-client receipt → encrypted DM text. It also
      asserts the attachment UI is absent. Runs in the core CI workflow
      against an HTTP test build before the secure bundle is rebuilt.

## CI & Benchmarking (Complete)

- [x] GitHub Actions benchmark workflow (`.github/workflows/benchmark.yml`)
      — 5 platforms (linux-x86, linux-arm, windows, macos-x86, macos-arm)
      with `continue-on-error: true` and `if: always()` resilience
- [x] Aggregation into the external `toloo-benchmarks` results files with per-platform `mean_ns`, `median_ns`, `std_dev_ns`
- [x] Static HTML benchmark visualization (`bench/templates/index.html.template` + `bench/scripts/substitute_template.py`)
      — log-scale bars, parity detection, CSS hover tooltips, equal-width columns
- [x] Cross-repo push to `MehrWizard/toloo-benchmarks` with per-commit results
- [x] Opt-in same-host A/B (`baseline_ref` input) on linux-x86, with a Criterion
      comparison report in the job summary and artifact
- [x] Baseline comparison with 10%/20% regression thresholds (non-blocking)
- [x] Cross-protocol benchmarks: `bench/` (`toloo-bench`) measures Signal
      (libsignal X3DH + Double Ratchet), Matrix (ruma signatures, vodozemac
      Olm) and Nostr (Schnorr, NIP-44). Feature-gated (`protocols`), Linux x86
      CI job, measured rows + 1:1 card on the dashboard, `est` tags for the
      remaining reference estimates.
- [x] Private-message v2: static-static X25519 with cached pair keys, a
      random 32-byte per-message salt, and v1 decrypt compatibility. The 1:1
      card reports cached steady state plus pair-setup first-message costs.
      No forward secrecy (documented); sender static-key compromise exposes
      outbound history.
- [x] First-message economics: `signal_inbound` / `olm_inbound` measure
      responder pre-key processing; the 1:1 card shows setup-inclusive
      send → receive numbers.
- [x] Retire `toloo-js` instead of migrating it: the browser client moves to
      `toloo-wasm` (v2 native) + SolidJS. The retired client and old spec
      snapshot are archived out of tree.
- [x] Add a deterministic v2 private-message vector to
      `specs/E-test-vectors.md`: fixed Alice/Bob keys and a fixed test-only
      salt now cover pair-key derivation, salt hash, key/nonce, ciphertext,
      signed envelope, and Bob's decrypt path. `toloo vectors` emits the same
      values, with stability and tamper tests.
- [x] Faster crypto backend: X25519, ChaCha20-Poly1305, and Ed25519 signing use
      `aws-lc-rs` (assembly + runtime CPU detection; already linked via rustls)
      with the dalek/RustCrypto fallback when TLS/aws-lc is disabled. Ed25519
      verification stays on dalek (faster single verify + Pippenger batch).
      Table-driven base64url, a canonical-string fast path, and in-place AEAD
      removed the remaining per-message overhead. Matching a ratchet per
      message would require a session layer.
- [x] Future cross-protocol coverage: measured IRC (`irc-proto`) and XMPP
      (`minidom`) line/stanza build, serialize, and parse operations with no
      per-message crypto, plus OpenMLS add-member commit/merge against Toloo
      commit wrap/verify. The dashboard now drops `est` tags when IRC/XMPP
      measurements exist and includes a Room Commit card.

## Codebase audit (2026-10-29)

Findings verified against the current tree. Fix in this order: P0 (correctness /
security) before touching performance.

### P0 — Correctness & security (fixed)

- [x] **`toloo relay` panics on startup.** Fixed: `BatchProcessor::new` no
      longer spawns; `run_relay` starts the task from inside its `LocalSet`
      (`BatchProcessor::start`). Verified: relay listens, idle CPU 0%.
      Regression test: `batch_processor_starts_inside_local_set_and_processes`.
- [x] **pool.exchange signature-verification bypass / pool poisoning.**
      Fixed: `verify_chains_batch` returns per-envelope verdicts and the
      handler stores only `Ok` envelopes; `validate_pubkey_field` rejects
      non-decompressible pubkeys at parse. Regression tests:
      `pool_exchange_stores_only_verified_envelopes`,
      `parse_envelope_rejects_invalid_point_pubkey`.
- [x] **Depth ≥ 2 offers never batch-verify.** Fixed: `verify_chains_batch`
      batches every layer of every chain (payload/sig/key per layer) and
      attributes failures per envelope. Regression test:
      `verify_chains_batch_verifies_all_layers`.
- [x] **`unsafe impl Sync for Shard` is unsound.** Fixed: `events` is now
      `RwLock<Vec<…>>`; all `unsafe` access removed from `pool.rs`; writers
      release the events lock before taking index locks. The concurrent
      put/query test now runs on sound code.
- [x] **Spill path is racy and does not bound memory.** Fixed: spill holds
      each shard's `write_mutex`, sets spilled slots to `None` (dropping the
      envelopes), rebuilds indexes from survivors; `append_event` takes
      `spill_lock` in tiered mode so a concurrent append cannot be lost.
      Existing `tiered_storage_spills_to_cold` test passes.
- [x] **CLI `send` panicked** — `make_room_message(..., 0, ...)` uses channel 0,
      which is reserved for announcements. Changed to channel 1. Found while
      verifying the P0 fixes end-to-end.
- [x] **Client ignored binary WS frames** — the relay sends responses and the
      `{"done":true}` terminator as binary frames, but `pool_exchange_ws` only
      parsed `Message::Text`, so `toloo sync` hung. Now accepts both.

### P1 — Hot-path performance

- [x] **One canonicalization per envelope.** `canonical_datum_bytes_direct`
      and `canonical_envelope_bytes_direct` write canonical JSON without a
      `Value` tree; parse caches the datum bytes, verify recomputes them
      (tamper detection), and `put` reuses them for both the datum_id and the
      log line. Per-envelope serializations dropped from ~6-7 to 2.
- [x] **Canonical serializer without `serde_json::Value`.** Direct writers
      handle flattened `extra` fields, nested envelopes, UTF-16 key order,
      and string escaping; byte-for-byte tested against the Value path.
- [x] **`signable_bytes_verify` no longer clones a thread-local buffer.**
      The thread-local buffer was removed; verification writes directly into
      one right-sized Vec.
- [x] **Persistence opens the log once per batch.** `append_events` writes
      all lines from a single `put_batch` call under one file handle.
- [x] **Spill check is O(shards), not O(events).** Each shard tracks a `live`
      atomic; the global `spill_lock` is only taken when the threshold is
      crossed.
- [x] **Event-log I/O runs on a writer thread.** `Pool::open` spawns a
      persistence thread that owns a buffered hot-log handle; `put`/
      `put_batch` enqueue appends, and spill/compact are serialized through
      the same channel (spill now drains to `max - max/4` so the rewrite is
      amortized instead of running on every insert at capacity). Blob fetches
      run via `spawn_blocking`. Meta-file rewrites (`persist_meta`) remain
      synchronous — they are rare moderation operations.
      Durability: each append is flushed to the OS, but `fdatasync` is batched
      (default at most once per second or per 4 MiB); compaction and shutdown
      sync before returning. A crash can lose at most that recent window.
- [x] **`build_membership` is cached** by the latest committed channel -2
      tc; returns `Arc<MembershipState>` and invalidates on new membership
      commits (tested).
- [x] **Rate-limit check is index-backed** — `count_author_events_since`
      ranges over `by_author_room_tc` instead of scanning the whole pool.
- [x] **`system.fetch` uses `by_id` lookups** instead of a full scan.
      `latest_tc` uses a BTreeMap range (O(log n)).
- [x] **`get_wanted` range/filter correctness.** Specific-room queries now
      use a per-room index (`DashMap<Arc<str>, BTreeMap<tc, idx>>`) with a
      borrowed `&str` lookup — no room-key allocation per call — and a
      range bounded by the room. The previous open-ended range leaked events
      from lexicographically later rooms. The all-rooms branch and type
      filter no longer use `take(limit*2)`, so filtered results cannot be
      silently dropped (regression test added). `get_by_datum_ids` falls back
      to a single scan for small pools, where 16 shard hashes per id cost
      more than one pass.
- [x] **`PoolEntry` clones are allocation-free.** `id` is now an interned
      `Arc<str>`; every field is an `Arc`, so returning owned entries from
      `select`/`get_room_channel*` costs only refcount bumps.
- [x] **HTTP header parse is buffered** (`BufReader` + `read_until`), not one
      syscall per byte.
- [x] **WS frame copy (accepted limitation).** tungstenite 0.28 exposes
      `Message::Text` as immutable `Utf8Bytes`; simd-json needs a mutable
      slice, so one copy remains. HTTP passes its body buffer directly.
      Revisit if tungstenite exposes mutable text or we switch to binary
      frames end-to-end.
- [x] **`parse_envelope_ref` avoids deep-cloning offer values** in
      pool.exchange. The `maybe_commit` `env.clone()` remains (needed for
      the wrap-failure fallback).
- [x] **`MAX_OFFERS` (256) caps pool.exchange verification work.**
- [x] **`hkdf_sha256` uses stack buffers** instead of a Vec per block.
- [x] **Benchmark integrity:** `verify_chain` no longer skips depth-1
      verification on a cached layer (the depth-1 bench was measuring a
      no-op); `get_by_id` now benches the protocol's 100-id system.fetch cap.
- [x] **Ordered per-channel index (Phase 8).** `by_room_channel` is a
      `BTreeSet` ordered exactly like `cmp_committed_first`; room.sync
      ranges stop after `limit`, and `get_wanted` takes only the first/last
      `limit` candidates per room. Queries return `Arc<PoolEntry>` so row
      clones are refcount bumps. Local: get_room_channel_1k 61→11 µs,
      get_wanted 66→1.3 µs.

### P2 — Infrastructure polish

- [x] `BatchProcessor` busy-spun with `yield_now` when idle; `submit`
      deep-cloned the envelope. Fixed with tokio mpsc + blocking `recv()`
      and ownership transfer (needed to make the P0 startup fix usable).
- [x] `process_pool_exchange_batch` now merges offer arrays across requests:
      all offered chains are signature-verified in one batch, duplicate datum
      IDs are stored once, per-request offered-ID exclusions are preserved, and
      wants are served after every merged offer is stored. Handler- and
      batch-level tests cover cross-request offer visibility.
- [x] Client caches the rustls configuration instead of rebuilding it per
      connection and per HTTP request: standard and accept-any `ClientConfig`s
      are process-wide `OnceLock`s, the accept-any `TlsConnector` is cached,
      and its signature schemes are precomputed. Config identity is tested.
- [x] Relay WebSocket accepts now use an explicit 1 MiB message/frame cap via
      `accept_async_with_config`, shared with the existing HTTP body limit, in
      place of tungstenite's 64 MiB default. The cap is unit-tested.
- [x] Upgrade `simd-json` 0.8 → 0.19. Host parse throughput is effectively
      flat (about 2.00 → 2.05 µs for the small envelope benchmark), but 0.19
      adds runtime CPU detection, removes the broken scalar-fallback feature,
      and builds with SIMD on both aarch64 and armv7 Android, so Android now
      keeps the SIMD parser instead of forcing serde_json. All tests pass.

## Design decision: embedded relay TLS

The app relay host uses the persistent node identity from the encrypted
vault, and its port/protocol/auto-start settings persist; it does not generate
a fresh relay keypair per start. The embedded host currently serves plaintext
`ws`/`http` only (`EndpointConfig.tls = None`), so TLS is normally terminated
by a reverse proxy or tunnel. `toloo-lib` already has deterministic self-signed
certificate generation (`make_self_signed_acceptor_from_key`), but it has no
call sites.

Remaining decision: either wire a stable self-signed TLS endpoint into the
embedded host (persisted key/cert, fingerprint advertised in endpoint
descriptors) or keep TLS termination external and document that as the
supported deployment model.

## Tests not run yet

These are intentionally skipped, with the reason and the condition that would
unblock them.

- **iOS build, simulator, and real-device tests** — excluded until an Apple
  Developer Program membership exists; there is also no iOS app target yet.
  A free Apple ID only signs 3 personal devices with 7-day profiles and cannot
  produce Ad Hoc/TestFlight/App Store builds, so a device farm cannot install
  the app.
- **Physical Android GPU/renderer coverage** — the CI emulators use
  SwiftShader; no API 26-class hardware is available to exercise vendor GPU
  drivers.
- **OEM background-process killing and real LMK behavior** — the CI test kills
  one UI process and checks the service survives; OEM task killers, battery
  savers, and low-memory kills need real devices.
- **Service-process death/restart and device reboot** — CI kills only the UI
  process; START_STICKY service-process restarts, force-stop, and reboot
  recovery need real-device coverage.
- **Representative RSS, thermal, battery, and multi-hour soak results** — CI
  samples RSS for 30 seconds on shared emulator capacity, which is useful for
  regressions but not for target-device numbers.
- **Target-device benchmarks** — no representative older phone is available;
  device clouds do not expose a controllable benchmark/ADB harness.
- **Real IME, notification-channel, rotation, upgrade, and (when media UI
  returns) SAF picker UX on OEM builds** — these require a human on a physical
  Android device.
- **Linux portal, macOS, and Windows file dialogs/notifications** — hosted
  runners are non-interactive desktops; the caged Linux UI session has no
  xdg-desktop-portal backend.
- **End-to-end TLS through the embedded app relay host** — the embedded host
  is deliberately plaintext `ws`/`http` with TLS terminated externally; TLS
  client behavior is covered by `toloo-lib` transport tests, not app CI.
- **Device-cloud automation (TestingBot, etc.)** — not used. The trial
  credentials were rejected, and Appium/live sessions cannot exercise
  process-death continuity or reliable on-device benchmarks. These remain
  optional manual supplements, not CI.
- **`seed_ui_fixture` Rust test** — ignored because it needs
  `TOLOO_SEED_DIR` and a caged niri session; it seeds a GUI fixture for
  manual/screenshot testing rather than asserting protocol behavior.

## Device testing strategy

- Automated Android coverage runs on GitHub Actions emulators (x86_64 with
  KVM, API 26 compatibility plus a current API). This covers install/launch,
  screenshots/logs, APK size, RSS samples, and scripted process-death checks.
- Emulators use SwiftShader and shared runner capacity, so GPU-driver behavior,
  OEM/background process killing, representative RSS/thermal/long-session
  behavior, and target-device benchmarks still require physical hardware or a
  release validation pass.
- External device clouds (TestingBot, BrowserStack, AWS Device Farm, etc.) are
  optional manual supplements for spot-checking real devices. They are not part
  of CI or benchmark numbers, and their credentials are never stored in the
  repository. Manual/live sessions cannot replace scripted process-death or
  on-device benchmark coverage.

## Notes

- `Trust/attestations`, `room.flag`, and blob pieces are implemented stubs,
  intentionally kept for future work; their designs are postponed.
