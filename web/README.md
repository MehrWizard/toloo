# toloo-web

SolidJS browser client for Toloo. Protocol work runs in the shared
[`toloo-wasm`](../wasm/) core; WebSocket/HTTP transport, IndexedDB
storage, and UI live in TypeScript. The normative specification is in
[`../specs/`](../specs/).

## Development

Requirements: Rust + `wasm32-unknown-unknown`, `wasm-bindgen-cli` 0.2.126,
Node 22+.

```sh
# from the repository root
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.126 --locked

cd web
npm install
npm run dev      # builds/copies the wasm package, then starts Vite on :5173
npm test         # transport, vault, CSP, and service-worker build tests
npm run build    # wasm + tsc + production bundle + sw.js in dist/
npm run preview  # serve dist/ to exercise the service worker
```

The service worker is registered only in production builds. `npm run dev`
serves modules directly and intentionally leaves it disabled.

For a local relay:

```sh
# from the repository root
cargo run -p toloo-cli -- keygen > /tmp/toloo-relay-id.json
cargo run -p toloo-cli -- relay \
  --host 127.0.0.1 --port 17701 \
  --http-port 17702 --http-path /toloo \
  --identity /tmp/toloo-relay-id.json \
  --db /tmp/toloo-web-pool
```

Then add `ws://127.0.0.1:17701` or `http://127.0.0.1:17702/toloo` in
Settings. An `http://localhost:5173` page accepts only `http`/`ws`; an `https`
deployment accepts only `https`/`wss`. The HTTP endpoint emits CORS preflight
and response headers for browser use.

## Deployment CSP

Production builds inject a CSP meta tag from `src/lib/csp.ts`. The default
secure build pairs `connect-src 'self' https: wss:` with HTTPS deployments; an
HTTP/LAN deployment must opt in to the matching insecure pair:

```sh
TOLOO_WEB_CSP_INSECURE=1 npm run build
```

That build uses `connect-src 'self' http: ws:`. The Vite dev server does not
inject a CSP. Scripts are same-origin and use `wasm-unsafe-eval`; inline style
attributes are allowed because the UI positions menus and the emoji keyboard
dynamically.

## Layers

- **`src/lib/wasm.ts`** — typed bridge over the generated JSON contract.
- **`src/lib/transport.ts`** — WebSocket/HTTP relay adapters and the strict
  page-scheme policy. WebSocket connections persist and serialize requests;
  HTTP uses one POST per request.
- **`src/lib/db.ts`** — IndexedDB stores for the encrypted vault, relays,
  rooms, and envelopes.
- **`src/lib/vault.ts`** — encrypted identity/room-key payload.
- **`src/lib/client.ts`** — unlock/setup, sync, batch verification, envelope
  storage, membership, room authority auto-commit, direct messages, and
  message actions.
- **`src/components/`** — onboarding, sidebar, chat, DM thread, settings, and
  room modals.
- **`scripts/service-worker.mjs` + `sw-template.js`** — post-build precache
  generation for `dist/sw.js`; `public/manifest.webmanifest` supplies the PWA
  metadata.
- **`e2e/`** — dependency-free Chromium DevTools Protocol harness that drives
  two isolated browser profiles against a real local relay.

## Browser E2E

The end-to-end test covers identity setup, relay configuration, the two-tab
inbox shell, theme/background/motion settings, room create/share, join, send,
key-holder commit, cross-client receipt, message-action labels, and an
encrypted DM text exchange. It also asserts the attachment UI is absent and
checks the FAB/composer layout bounds. Set `TOLOO_E2E_ARTIFACTS=/path` to save
`inbox.png` and `chat.png` for visual review. It starts
`toloo relay` and a static server itself; no external network is used. It
requires Chrome/Chromium on `PATH` or `CHROME_BIN`, plus a built CLI and HTTP
web bundle:

```sh
# repository root
cargo build -p toloo-cli

# web/
TOLOO_WEB_CSP_INSECURE=1 npm run build
npm run test:e2e
```

The test relay uses `ws://` on an HTTP page, so E2E requires the insecure CSP
build. Core CI runs this flow first, then rebuilds the secure bundle for the
uploaded artifact.

## Visual regression

`npm run test:visual` captures the deterministic gallery fixture at
1200×800 and compares it with `e2e/baselines/`. Build the fixture first:

```sh
TOLOO_GALLERY=1 npm run build:visual
npm run test:visual
```

If a baseline is missing the script writes one and exits successfully; review
and commit `e2e/baselines/*.png`. CI fails when more than 0.15% of pixels
change and uploads the current capture plus a highlighted diff.

## Current scope and limitations

- Identity and room private keys are encrypted in IndexedDB with a random
  device key by default, so a reload does not prompt. Enabling a passphrase in
  Security settings switches the vault to passphrase unlocking; plaintext
  vault records from older versions are migrated on setup.
- A browser with a room key commits pending joins/messages while its tab is
  open (polling every 12 seconds). If the key-holder tab is offline, events
  stay uncommitted; the relay now exposes those events through `pool.exchange`
  and `events.sync` per spec §7.7.3.
- The active room and DMs sync every 12 seconds using per-room cursors. One
  background room syncs incrementally per minute; background refreshes update
  summaries without replacing the active chat. Cursors are in-memory, so a
  reload performs one tail resync.
- The inbox shares the design contract with native: three themes, four chat
  backgrounds, shared motion tokens, and the same `Messages` / `Mini Apps`
  tabs. Motion honors both the appearance setting and
  `prefers-reduced-motion`.
- Group chat, room creation/join, invites, member counts, notifications
  (including sender/preview privacy toggles), and moderation actions work. Direct messages use the cached static-static v2
  pair key; add a contact with their signing and encryption public keys to
  start a conversation. Delivery acks are generated automatically.
- Room messages support reactions and edits. Reactions aggregate unique
  senders per emoji and use a quick picker; the protocol has no unreact event,
  so a sender's reaction cannot be removed. Edits apply only when signed by
  the original author, show an `edited` marker, and update room previews.
  The client retains the same blob transfer layer as the native client:
  room files are split into pieces, encrypted DM files use a per-file
  ChaCha20-Poly1305 key, and downloads verify every piece. Transfers use
  binary WebSocket frames or HTTP octet-stream bodies with progress, cancel,
  and cross-relay fallback. The shipped UI is text-only and does not expose
  attach buttons, attachment cards, or the transfer banner.
- Production builds install a service worker that precaches the app shell
  (HTML, JS, CSS, wasm, icons) in a content-hashed cache. Offline reloads open
  the UI and local IndexedDB data; relay syncs resume when connectivity
  returns. Navigations are network-first with a cached fallback, while hashed
  assets are cache-first. A new build activates on the next navigation after
  the current page closes.
- The hosted client is CA-TLS dependent; self-signed certificates are a native
  client concern. HTTP hosting is dev/LAN only.
- The room creator is not counted in `members` by the core membership
  algorithm; only committed channel -2 joins are replayed.
