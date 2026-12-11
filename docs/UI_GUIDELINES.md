# Toloo UI guidelines

Toloo is a chat client first. The UI should feel predictable before it feels
clever: one place to start a conversation, one place to read messages, and one
way to act on a message.

This document is the shared source of truth for the native (Slint) and web
(Solid) clients. `assets/contract.json` holds the machine-readable values;
`node assets/generate.mjs` emits the platform tokens.

## References

These are the external references we design against. They are guidelines, not
a component library: no third-party chat/emoji kit currently covers Toloo's
composer, encryption states, or relay settings.

- **Material Design 3 — Motion**: easing and duration bands, motion that
  clarifies hierarchy, and reduced-motion behavior.
  <https://m3.material.io/styles/motion/overview>
- **Apple Human Interface Guidelines — Motion**: short, purposeful transitions;
  honor Reduce Motion.
  <https://developer.apple.com/design/human-interface-guidelines/motion>
- **WCAG 2.2**: 2.3.3 Animation from Interactions, 2.2.2 Pause/Stop/Hide, and
  1.4.13 Content on Hover or Focus.
  <https://www.w3.org/WAI/WCAG22/Understanding/animation-from-interactions.html>
- **Nielsen Norman Group — response-time limits**: 0.1 s feels instant, 1 s
  keeps flow, 10 s loses attention. This is why optimistic sends and a 3–4 s
  sync cadence matter.
  <https://www.nngroup.com/articles/response-times-3-important-limits/>
- **IBM Carbon — Motion**: productive vs. expressive motion, and the rule that
  motion should never block input.
  <https://carbondesignsystem.com/elements/motion/overview/>
- **Telegram apps** are used as a familiarity reference for the inbox shell,
  compose action, and message actions. They are not a normative spec.

## Non-negotiable rules

1. **The inbox is one list.** Rooms and direct messages are sorted together by
   recency. There is no separate "Direct messages" header or second scroll
   area.
2. **One compose action.** A circular `+` anchored to the bottom-right of the
   conversation list opens New message, New room, Join room, and Import room
   key. The chat header has no create button.
3. **Tabs before search.** `Messages` and `Mini Apps` sit above the search
   field. Search only applies to the active tab.
4. **Avatars are rounded squares.** A palette-tinted square with a 28% corner
   radius keeps identicons legible at small sizes.
5. **Relay health is ambient.** The inbox header shows a signal icon and the
   best measured sync RTT (`≤150 ms` green, `≤400 ms` yellow, above that red).
   There is no separate relay status footer.
6. **Emoji search is multilingual.** Keywords include Persian, Arabic, Spanish,
   French, German, and English aliases; diacritics are ignored on the web.
7. **Actions are grouped.** Message menus start with five quick reactions,
   then Copy, then destructive/reporting actions, then author trust actions.
   Never ship protocol jargon such as "Attest +" in the UI.
8. **Tokens, not literals.** Colors, radii, motion durations, and breakpoints
   come from `assets/contract.json`. A hard-coded hex or duration in a client
   is a bug.
9. **Motion clarifies, never blocks.** Entrances use opacity + a small
   translate/scale, 120–180 ms, ease-out. No animation may delay input,
   scrolling, or message delivery.
10. **Reduced motion is a first-class mode.** Native `animations` and web
   `data-motion="reduced"` must collapse transitions to near-zero. The web
   client also honors `prefers-reduced-motion`.
11. **Text scales.** Message bodies use the theme text color at the contract
   size; no fixed-width bubbles. Long words wrap; the composer grows to a
   capped height.
12. **Hit targets stay usable.** Primary icon buttons are at least 36 px on
   desktop and 44 px on touch layouts; the composer and send button follow the
   shared touch target.
13. **Privacy settings are honest.** Notification privacy (sender name,
    message preview) changes the actual notification payload, not just a
    label.

## Shared tokens

| Token group | Values |
| --- | --- |
| Themes | Ember Orange (default), Midnight Blue, Daylight Sand, Forest Green, Plum Violet, Rose Red |
| Chat backgrounds | Plain, Dots, Grid, Waves |
| Motion | fast 90 ms, base 140 ms, slow 200 ms, spring-out curve |
| Breakpoints | phone ≤ 699 px, tablet ≤ 1023 px |
| Sidebar tabs | Messages, Mini Apps |

Adding a theme or pattern means editing `assets/contract.json`, running the
generator, and letting the parity test check both clients. Do not add a
platform-only option without updating the narrow `platforms` list in the
contract.

## What is automated today

- **Contract parity** (`node --test assets/contract.test.mjs`): settings
  sections/tabs, sidebar tabs, themes, chat patterns, motion tokens, emoji
  data, icons, and breakpoints must match in generated native and web output.
- **Icon safety**: every SVG must render without `currentColor`, which native
  SVG rasterization resolves to black.
- **Browser E2E** (`npm run test:e2e`): checks the two-tab inbox, absence of
  the legacy Direct messages bar and header compose button, the FAB menu,
  layout bounds (FAB inside the sidebar, no horizontal overflow, composer not
  clipped), theme/pattern/motion persistence, quick reactions, and the
  message-menu labels.
- **Theme picker** shows palette swatches plus the color-bearing theme name.
- **Latency indicator** is covered by layout tests; its value comes from real
  sync round-trips.
- **Emoji search** unit tests cover English, Persian, Spanish, and diacritics.
- **Pixel baselines** (`npm run test:visual`): a fixed-data gallery page is
  captured at 1200×800 for the inbox and emoji scenes and compared with
  committed baselines. CI fails above a 0.15% changed-pixel budget. Rebuild the
  fixture with `TOLOO_GALLERY=1 npm run build:visual`; `test:visual` creates
  missing baselines, which must be reviewed and committed.
- **Screenshots**: set `TOLOO_E2E_ARTIFACTS=/path` to capture `inbox.png` and
  `chat.png` from the E2E run for visual review.
- **uiprobe structural gate**: `App → uiprobe geometry/smoke` runs the real
  Slint window on the testing backend at three sizes, checks geometry,
  overlap, zero-size and accessible-label invariants, clicks every control,
  and runs a coverage gate. File picker, clipboard, and data-directory calls
  go through `uiprobe-hooks`. Scenarios open the room, message, and compose
  menus, every sheet, each settings tab and state, the emoji panel, phone
  navigation, selection mode, and both lock modes; all 94 interactive
  elements are reached. One narrow allow entry covers a control below the
  settings scroll fold. Custom controls expose `accessible-action-default` so
  the gate activates them the way assistive technology would.
- **Native smoke + baseline**: `App → Native UI smoke (Xvfb)` seeds the
  deterministic fixture vault, launches the Slint app with
  `SLINT_BACKEND=winit-software`, and compares one inbox scene per theme with
  `app/tests/baselines/native-inbox-<theme>.png` at a 0.2% budget. It also
  gates the message menu, room menu, all five settings tabs (including a
  notifications-enabled variant), emoji panel, Mini Apps, selection mode, and
  edit mode scenes. It uploads every capture, baseline, and diff.
- **Reduced motion**: the E2E toggles the appearance setting and asserts the
  document attribute; the CSS test asserts both the explicit and system
  overrides exist.

## What is not automated yet

- Native screenshots for additional states such as selection mode, edit mode,
  and each Settings tab. The six theme inboxes and five interaction scenes are
  gated.
- Real Android IME animation frames and OEM keyboard transitions. Emulator
  coverage verifies layout and focus, not vendor animation quirks.
- GPU-driven frame pacing and 60 fps guarantees on low-end hardware.
- Screen-reader traversal quality beyond labels and roles.

When a visual bug is reported, fix the shared token or a shared component
first. A platform-specific override is the last resort and needs a comment
explaining why parity cannot hold.
