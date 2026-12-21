# Mirel Browser — Master Roadmap

> Status: v1.0 · 2026-09-30 · Owner: the project (single-developer cadence unless noted)
> This is the canonical plan. `docs/architecture.md` is the binding layering
> contract; this document is the binding schedule, scope, and decision record.
> When work changes the plan, update this file in the same commit.

---

## 0. How to read this document

- **Work items are checkboxes with stable IDs** (`M17.3`, `T2.4`, `D1`).
  Never renumber existing IDs; retire them with `[x]` + `(done M17)` or
  `~~struck~~ (superseded by M18.2)`.
- **Every item is actionable**: it names a crate, an API, a spec section, or
  a measurable outcome. "Improve layout" is not an item; "implement margin
  collapsing between adjacent siblings per CSS2 §8.3.1" is.
- **Effort bands** (single developer, part-time cadence):
  - `S` — hours to a day
  - `M` — a few days to two weeks
  - `L` — two weeks to two months
  - `XL` — multiple months
  - `XR` — "year-scale": a quarter or more; usually split further before start
- **The vertical-slice rule** (already enforced since M1): every milestone
  ends demoable — `cargo build` green, `cargo test` green, `cargo clippy`
  clean, a smoke run of the window, and `docs/architecture.md` "Current
  state" updated. A milestone is not done until its Exit Criteria bullet
  list is literally checkable.
- **Spec citations are part of the item.** When an item says "per
  css-flexbox-1 §7", the acceptance test is conformance to that section,
  not to intuition.

---

## 1. Mission and non-negotiable goals

Build a from-scratch browser engine in Rust (no Chromium, no Gecko) that is:

1. **Secure** — memory-safe core by construction (Rust), hostile-input
   parsers that never panic, and a real isolation architecture before any
   untrusted scripting runs.
2. **Fast** — measurable frame budgets, incremental everything (style,
   layout, paint), GPU compositing when available.
3. **Lightweight** — small binary, small idle memory, no bundled
   telemetry or background services, fast cold start.
4. **Maximum compatibility** — spec-first parsing (WHATWG/W3C), graceful
   degradation everywhere, forward-compatible handling of unknown
   constructs (the M3 pattern: keep unknowns structurally, never drop).
5. **Chromium-level functionality** — see the parity tiers below; this is
   a ladder, not a boolean.

### 1.1 Priority order when goals conflict

**Security > Spec correctness > Performance > Compatibility > Feature count.**

Rationale: a browser that leaks memory or executes cross-origin data is a
liability regardless of features; spec correctness *is* the cheapest path
to compat in the long run; perf can be recovered later but a broken
security model cannot be patched in retroactively; and a smaller, correct
feature set always beats a large, wrong one.

### 1.2 Parity tiers — the operational meaning of "Chromium level"

| Tier | Name | Measurable definition |
|------|------|----------------------|
| T0 | Renders | Any static page (HTML+CSS from this engine's supported subset) paints correctly: text, boxes, images, links visible. |
| T1 | Top-100 readable | The landing pages of the global top-100 sites load and render legibly (layout imperfections allowed, no JS-required content). |
| T2 | Top-100 usable | Core interaction on top-100 sites works: links, forms, scrolling, JS-driven DOM updates. |
| T3 | Daily driver | A developer can use it as their only browser: tabs, history, logins, cookies, cache, downloads, service-worker sites (banks, docs, mail) function. |
| T4 | Developer grade | DevTools parity on the big five (console, DOM inspector, network, sources/debugger, performance). |
| T5 | Chromium parity | The long tail: WebRTC, WebGPU, WebAudio, PWAs installed, autofill, extensions API. This is the 100–500 engineer-year tier — entered only if the project survives that long. |

**The project's committed goal is T3 — "replaces Chrome daily."** Everything
below T3 is a checkpoint on the way there; T4–T5 are optional
continuations the engine has to *earn* (by surviving real usage), not
scope commitments. When this document says "the goal", it means T3.

Current status: **T0 achieved at M3** (HTML + CSS parse), and since M9
painting is cascade-styled over a real layout that scrolls and clips;
images, the last item on T0's list, come with M23.

### 1.3 Non-goals (explicit)

- No Chromium/Gecko/WebKit code reuse. Third-party *Rust* crates for
  non-engine concerns (TLS, image codecs, windowing) are fine and
  encouraged; the engine itself (parse/style/layout/paint) stays ours.
- No telemetry. Crash reporting, if ever added, is opt-in and local-first.
- No extension ecosystem before T4 (and only if there's a reason).

---

## 2. Current state (M0-M24)

- **M0 — Scaffold** (done 2026-09-30): 11-crate workspace, layer DAG,
  `docs/architecture.md` contract.
- **M1 — Vertical slice** (done): window (winit+softbuffer), hardcoded DOM
  → display list → tiny-skia raster; real font stack (fontdb, rustybuzz,
  ab_glyph).
- **M2 — HTML parsing** (done): tokenizer + tree builder (entities, attrs,
  void elements, auto-close, EOF recovery; no script/style raw-text mode
  yet).
- **M3 — CSS parsing** (done): css-syntax-3 token model + stylesheet
  parser (unknown at-rules kept raw for forward compat; preludes stored as
  token vectors for the selector engine).
- **M4 — Selectors v1** (done 2026-09-30): full selectors-4 subset parsed
  and matched right-to-left against a flattened DOM view (see
  `docs/architecture.md` "Current state" for the detailed list). Shipped
  with real correctness bugs fixed post-hoc — this code had never actually
  been compiled or run before landing (a stale `pub mod selector_matching
  {}` inline stub shadowed the real module, plus a dangling `[[bench]]`
  target, blocked the whole workspace from building at all). Once wired
  in and run, ~half the matcher tests failed: an off-by-one in the
  right-to-left walk, a tokenizer-fusion case `parse_an_b` didn't handle
  (`-` fuses into the preceding ident/dimension, unlike `+`), a 0-based
  vs. 1-indexed mismatch in every `nth-*` pseudo-class, and a missing
  `of S` renumbering semantic. Lesson for future milestones: "compiles"
  and "the vertical-slice rule is satisfied" are not the same claim —
  run the tests before checking a milestone off.

- **M5 — Cascade + computed values** (done 2026-09-30): `ComputedStyle`
  v1 (color, background-color, font-size with `em` resolved correctly,
  font-family, `display`, margin/padding/border-width per side, border-
  color/border-style), cascaded from the built-in UA stylesheet
  (`style/assets/ua.css`) under author stylesheets and inline `style`
  attributes — origin + `!important` + specificity + document order, all
  six precedence tiers tested individually. `paint`/`engine` now consume
  it for real; the M5.9 acceptance scenario (a color rule visibly
  changing the rendered frame buffer) has its own test at the full-
  pipeline level. See `docs/architecture.md` "Current state" for the
  full property/value-syntax scope and its documented gaps (no `rgb()`,
  only ~18 named colors, no per-side border color/style, no backgrounds
  or borders painted yet — that needs M6's real box model).

- **M6 — Box tree + block layout v1** (done 2026-10-01): real CSS2.1
  §10.3.3 width/margin resolution and CSS2 §8.3.1 margin collapsing,
  producing a positioned `Fragment` tree; `paint` v2 (M6.8) paints real
  backgrounds and borders from it. `ComputedStyle` gained `width`/
  `height` and `margin` became `auto`-capable (M6.3 needs it) — a
  necessary extension of M5's model, not scope creep; its own tests were
  updated. One real bug found via a full-pipeline test and fixed at the
  UA-stylesheet layer: `<style>`'s text was rendering as visible content
  (no rule made it `display: none`). See `docs/architecture.md` for the
  fuller writeup, including the v1 simplifications (inline/text content
  gets a flattened stand-in, not real line boxes — that's M7).

- **M7 — Inline layout + line breaking** (done 2026-10-01): real text
  flow — words measured through `text::FontStore` (which gained
  `metrics()`/`measure()`), greedy line breaking at whitespace
  opportunities, baseline alignment across mixed font sizes sharing a
  line, `text-align` (left/right/center). Block-in-inline handled
  without restructuring the box tree (ends the line, lays the block out
  on its own, resumes fresh — same visible effect, and critically never
  panics on content real pages can produce). `overflow-wrap: break-word`
  is a documented gap, not a silent one. See `docs/architecture.md` for
  the fuller writeup, including why exact text-position test assertions
  now derive their expected values from the actual loaded system font's
  metrics rather than a fixed guess.

- **M8 — Text maturity** (done 2026-10-01): per-script font fallback
  (M8.1: `text::itemize` run segmentation + a new `FontCollection`
  holding a primary font plus resolved Han/Hiragana/Katakana/Hangul
  fallbacks — the roadmap's own "Latin → CJK" scope, not every script);
  ligatures/kerning (M8.2) turned out to need no new code — rustybuzz's
  default shaping already applied them since M1, now documented rather
  than left to be rediscovered; UAX#9 bidirectional text (M8.3, crate
  `unicode-bidi`), wired into `layout::inline` per literal line, base
  direction from the computed `direction` property; `letter-spacing`/
  `word-spacing`/`text-transform`/`white-space` (M8.4); OS/2-preferred
  vertical metrics (M8.5); the M8.6 mixed-LTR/RTL-paragraph acceptance
  case has its own test at the `layout::inline` level, not just unit
  tests on `text::bidi_reorder` in isolation. `FontCollection` replaced
  `FontStore` as what both `layout` (measurement) and
  `render::SoftwareBackend` (actual shaping/rasterizing) use — doing
  that properly meant fixing a glyph-mask cache that had no font-
  identity in its key at all (harmless with one font; a silent
  wrong-glyph bug waiting for a second one), caught by reasoning through
  the render pipeline before adding the second font, not after. Two
  more real bugs caught by hand-tracing before trusting a test: a
  leading-`Common`-run "claim" check in `itemize` had the comparison
  backwards; a `white-space: normal` text box's literal `\n` fed
  straight into `bidi_reorder` was silently truncated (`unicode-bidi`
  treats `\n` as its own paragraph separator). See `docs/architecture.md`
  for the fuller writeup, including the documented scope cuts (bidi
  "level 1"; CJK-only fallback).

- **Review of M0–M8** (done 2026-10-01): before M9, the finished
  milestones were read for defects crate by crate and the parsers were
  fuzzed. Real defects in every layer, all fixed with regression tests
  and none changing a milestone's scope: three ways for a page to abort
  the process (nesting depth in `html` and `dom`; glyph masks and frame
  buffers sized from a hostile `font-size` or window), exponential
  selector matching and quadratic paths in the tokenizers and the tree
  builder, HTML conformance gaps (entities, bogus comments, implied end
  tags, `<pre>`), CSS nesting that lost the rules after a block,
  `inherit`/`initial`/`unset` unimplemented, a UA sheet that did not
  make `<div>` a block, pairwise margin collapsing that was wrong for
  three margins or an empty box, and 66 of the 95 text-dependent tests
  passing vacuously on a machine without a system font (`text` now
  bundles DejaVu Sans for the tests). The bounds introduced and the
  items deferred to the milestones they belong to are listed in
  `docs/architecture.md` "Current state". The fuzz targets live under
  `fuzz/` and run in CI (T2.1 started, T2.3 in its short form).

- **M9 — Viewport, scrolling, clipping** (done 2026-10-01): the fragment
  tree in document coordinates with element indices and line boxes
  (`layout::DocumentLayout`); the scroll offset applied at paint, with
  out-of-view items culled; `overflow` clipping as clip rects in the
  display list and a clip stack in `render`; scrolling and a drawn
  scrollbar in the engine (fixed-tick lerp; wheel, keys and scrollbar
  in the shell); hit testing and `link_at`; the cascade and the layout
  cached so a scroll reruns paint and raster only; and the M9.6 bench,
  8.7ms a frame on the debug build (115fps), 2.0ms in release. The one
  real finding on the way: shaping was most of a frame (the face parsed
  per call, D7's item), fixed with a shaped-run cache in `render`;
  layout's own cost (160ms for the bench page) is next for the perf
  track. See `docs/architecture.md` for the fuller writeup and the
  stated gaps (`overflow-x`/`overflow-y`, elements that scroll — M10.5,
  horizontal scrolling, hover — M26).

- **M10 — Box model completion** (done 2026-10-01, the first milestone
  with a design note, `docs/design/box-model.md`, written before the
  code and corrected to it after): the implied `html`/`head`/`body` and
  the raw-text states in the parser (M2's debt, paid first); every unit
  through a cascade context, percentages kept for layout; `box-sizing`,
  `min-*`/`max-*`, percentage heights; borders per side and by style,
  the canvas from the root; anonymous block boxes and block formatting
  context roots; `inline-block` with intrinsic widths and the baseline
  (M7.7), the strut and css-text-3's white space with it; scroll
  containers with scroll chaining and overlay scrollbars; the form
  controls as boxes; and the acceptance harness — ten box-only pages
  captured from a headless browser, compared byte for byte, all
  matching. See `docs/architecture.md` for the writeup and the stated
  gaps (inline decorations and the two painting differences — M11,
  `overflow-x`/`-y`, `line-height`, `vertical-align`).

- **M11 — Floats, positioning, stacking** (done 2026-10-01, designed in
  `docs/design/floats-positioning.md` and built in its twelve steps):
  the properties with CSS2 §9.7's rules; one paint-order walk read by
  paint and by hit testing; floats in a context per block formatting
  context, placed by §9.5.1 with lines shortened beside them, clearance
  and the dodge of a context root; relative, absolute, fixed and sticky
  positioning; CSS2 Appendix E's stacking order with `z-index`; an
  inline element's box per line with its padding, border and
  background, and unbreakable pieces in the line breaker; box edges
  snapped to pixels, border widths whole, mitres between colours
  blended by exact area; and eleven more reference pages, twenty-one
  matching the headless browser, one within a declared tolerance of two
  at its mitres. See `docs/architecture.md` for the writeup and the
  stated gaps (`line-height`, `vertical-align`, nested sticky, the
  browser's last bit of mitre blending, a double border in two colours).

- **M12 — Tables** (done 2026-10-02, designed in `docs/design/tables.md`
  and built in its eight steps): CSS2 chapter 17's display values and
  properties with the HTML standard's table rules in the UA sheet; a
  box kind per table part with CSS2 §17.2.1's anonymous table objects;
  the grid of css-tables-3 §3.4 with `colspan` and `rowspan`; the fixed
  algorithm and the automatic one as css-tables-3 §3.9 writes the
  browsers' practice down; row heights with `vertical-align` in cells
  and the table's baseline; captions; the separated model with
  `empty-cells`, and the collapsed model's conflict resolution with
  exact half borders and segments painted by the table; and five more
  reference pages, twenty-six matching exactly, which corrected how a
  rowspan's excess and a table's height are shared out and where the
  collapsed lines lie. See `docs/architecture.md` for the writeup and
  the stated gaps (presentational attributes, `visibility: collapse`,
  percentage row heights, the parser's table insertion modes).

- **M13 — Incremental engine** (done 2026-10-02, designed in
  `docs/design/incremental.md` and built in its ten steps): the
  document as a live arena of slots named by generational `NodeId`s
  (D16), with the DOM's mutations, their checks and a change journal;
  every stage moved onto it; restyle of the elements a change can
  reach, by the features the selectors depend on; a layout cache by
  node that lays out only the boxes a change reaches and their
  ancestors; a raster that redraws only where the display list
  changed, byte for byte a whole raster's; frames drawn for a time and
  a deadline, timed by stage, with time-based scrolling and the shell
  drawing only when a frame is wanted; `docs/perf-budgets.md` (T4.1);
  and the acceptance benchmark, 1,000 paragraphs appended one a frame
  to a page of 1,000 without laying the document out whole, 7ms a
  frame at the median in release. Incremental is held to from scratch
  by a differential check over random mutations, in the tests and in
  the `mutation` fuzz target. See `docs/architecture.md` for the
  writeup and the stated gaps (the box tree rebuilt and every fragment
  copied each pass — M35.9, text shaping's cost — M35.8, a scroll
  redrawn whole — M19).

- **M14 — `net` v1, URLs and HTTP/1.1** (done 2026-10-02, designed in
  `docs/design/net.md` and built in its nine steps): the Encoding
  Standard as a leaf crate, `encoding` (D18); the URL Standard's parser
  of our own, with UTS #46 through `idna` (D17); MIME types, MIME
  Sniffing and `data:` URLs; documents and stylesheets decoded from
  bytes by HTML's and css-syntax-3's encoding rules; HTTP/1.1 of our
  own over any stream (D5); connections with Local Network Access's
  address spaces refused on the address connected to (D19), TLS through
  rustls over aws-lc-rs with post-quantum key exchange and Mozilla's
  roots, failing closed (D4), a pool of six an origin, and aborts that
  end a waiting connection at once on every OS; `net::Client::fetch`
  with Fetch's schemes, redirects, bad ports and mixed content; and the
  engine's loader: `Engine::load` on threads of its own, render-blocking
  stylesheets in tree order with their imports, `<base>`, media and the
  preferred set, kept current through the journal. The shell runs as
  `mirel-browser [URL or path]`, and CI holds sockets and TLS to `net`
  (T3.4). A page of 1,000 paragraphs and three stylesheets from the
  local test server is shown 3.3ms after `load` in release, its first
  frame's layout taking the rest. See `docs/architecture.md` for the
  writeup and the stated gaps (parsing as bytes arrive — M24.8,
  images — M23, cookies and CORS — M27, the cache — M28.4, HTTP/2 —
  M38, revocation and Certificate Transparency — M33, the legacy CJK
  encodings — M42).

- **M15, navigation v1 and the address bar** (done 2026-10-02,
  designed in `docs/design/navigation.md` and built in its eight
  steps): the session history with a back-forward cache, HTML's
  navigate, traverse, reload and stop; the browser's own interface in
  a new `ui` crate (D9), its address field with its heuristics, the
  status bubble and the window's title; error pages, `about:mirel`,
  and the page's icon.

- **M16, selectors v2 and pseudo-elements** (done 2026-10-03, designed
  in `docs/design/selectors-pseudo.md`): `::before` and `::after` with
  `content`, `::first-line` and `::first-letter`, `::marker`,
  `::placeholder` and `::selection` recognised, the attribute flags,
  `:lang()`, the control states, and an ancestor filter for matching.

- **M17, flexbox** (done 2026-10-03, designed in
  `docs/design/flexbox.md`): css-flexbox-1's layout, the intrinsic size
  keywords for every box, baselines, and the web-platform-tests
  harness that M17 started (T1.1).

- **M18, grid** (done 2026-10-05, designed in `docs/design/grid.md`):
  css-grid-2's placement, track sizing, alignment and named areas;
  subgrid and masonry are G1 and G2.

- **M19, compositing, transforms and accelerated scroll** (done
  2026-10-06, designed in `docs/design/compositing.md`): 2D and 3D
  transforms, opacity groups, layers, composited scrolling, and a GPU
  backend on wgpu beside the software one (D3, D8).

- **M20, media queries and printing** (done 2026-10-07, designed in
  `docs/design/media.md`): Media Queries 4 and 5's preferences,
  `@supports`, cascade layers, and printing to a paginated PDF.

- **M21, custom properties, `calc()`, counters and generated content**
  (done 2026-10-07, designed in `docs/design/values.md`): `var()`,
  `calc()` and its relatives, `env()`, counters, `attr()`, list
  markers and text decoration.

- **M22, transitions and animations** (done 2026-10-08, designed in
  `docs/design/animations.md`): CSS transitions and animations on the
  document timeline, composited where they can be, reduced motion.

- **M23, images** (done 2026-10-09, designed in
  `docs/design/images.md`): a new `images` crate decoding PNG, APNG,
  JPEG, GIF and WebP, bounded and isolated; `img`, backgrounds,
  gradients, border images and image markers; SVG images are M32.1's.

- **M24, the JS engine** (done 2026-10-09, designed in
  `docs/design/scripting.md`): a new `js` crate, QuickJS-ng behind the
  engine's traits (D1); the HTML parser rewritten to run as bytes
  arrive; classic scripts, inline and external, with `defer` and
  `async`; Content Security Policy's `script-src`; scripts off unless
  `--enable-scripts` asks, until the isolation of M33 and M34 (R2).

- **M25, DOM scripting v1** (done 2026-10-10, designed in
  `docs/design/dom-scripting.md`): the DOM for scripts, node objects
  over the arena's nodes made in a bootstrap of JavaScript; selectors,
  markup and `document.write`; `classList`, `style`, `dataset`;
  `location`, `navigator` by D12, `screen` and `getComputedStyle`; the
  nodes scripts let go of freed.
- **M26, events and input** (done 2026-10-10, designed in
  `docs/design/events.md`): HTML's event loop in the engine, timers,
  animation frames and the rendering steps; the DOM's events and
  handlers; the document's lifecycle; the pointer, focus and the
  keyboard delivered to the page, the dynamic pseudo-classes; form
  controls shown and edited, their submission in every encoding and
  their constraint validation.
- **M27, fetch, the same-origin policy, CORS and cookies** (done
  2026-10-11, designed in `docs/design/fetch.md`): origins kept and
  sites by the Public Suffix List; `fetch()`, its classes and the
  bodies scripts make; CORS with its preflight; cookies by RFC
  6265bis; mixed content for what scripts fetch; `XMLHttpRequest`; an
  adversarial page that learns nothing across origins, kept as a test;
  the web-platform tests' testharness.js tests run.
- **M28, storage** (done 2026-10-11, designed in
  `docs/design/storage.md`): a profile on disk over `redb` (D10);
  `localStorage` and `sessionStorage` with their quota and the
  `storage` event; the cookies with an expiry kept; an HTTP cache in
  memory by RFC 9111's freshness, kept apart by site; what one origin
  keeps no other reads, before and after the profile is opened again.
- **M29, WebAssembly** (done 2026-10-11, designed in
  `docs/design/wasm.md`): `wasmi` 2.0 bridged into the realm (D21);
  the `WebAssembly` namespace, `Module`, `Instance`, `Memory`, `Table`,
  `Global`, their errors and the promise-returning and streaming
  forms; a module's calls into a page's script and back, resumed by
  the bootstrap; a memory's buffer a mirror kept at the calls' edges;
  a trap an error, a loop stopped by the run's budget as a script's
  is, the realm's memories and tables bounded; a compiled Rust
  function given numbers and giving them back.
- **M30, Canvas 2D** (done 2026-10-11, designed in
  `docs/design/canvas.md`): a `canvas` crate drawing with `tiny-skia`
  0.12 (D22): the 2D context's state, paths, fills and strokes,
  gradients and patterns, every composite operator, shadows, clipping,
  text in the engine's face, images, pixels in and out, PNG out;
  `<canvas>` a replaced element in a layer of its own, shown again
  without a layout, its texture written in place on the GPU backend;
  `OffscreenCanvas` and `ImageBitmap`; `crossorigin` and the
  origin-clean flag; the web-platform tests of `html/canvas`; a chart
  and a particle demo drawn, 2,000 particles at 27 ms a frame (sixty a
  second up to 1,000; the rest G81's).
- **M31, Web Workers v1** (done 2026-10-11, designed in
  `docs/design/workers.md`): dedicated workers, each a realm of its own
  on an operating-system thread, its global what Web IDL exposes to a
  dedicated worker; the structured clone in the reference browser's
  order and words, with transfer; `postMessage`, `MessageChannel` and
  `MessagePort` across realms through one router; a worker's script
  fetched same-origin, `close`, `terminate` and errors through every
  step; timers, `fetch`, XHR, `importScripts` and WebAssembly in a
  worker; `transferControlToOffscreen` and frames drawn from a worker;
  every crossing a message on a channel, the seam M34's processes
  replace; the web-platform tests of workers and messaging and a
  worker's variant of every `.any.js` test; a Mandelbrot demo whose
  workers keep its frames 16.7 ms apart.
- **M32, SVG v1** (done 2026-10-13, designed in `docs/design/svg.md`):
  namespaces in the DOM, foreign content in the HTML parser and in CSS;
  an XML parser of the engine's own; SVG's properties and presentation
  attributes in the cascade; a new `svg` crate (D23) building a render
  tree of shapes, paths, gradients, `use` and `symbol`, nested
  viewports, clip paths and text v1 and drawing it through `canvas`;
  inline `<svg>` a replaced element drawn again without a layout, hit
  and asked its geometry by scripts; SVG images wherever an image goes,
  drawn at the pixels they land on; SVG documents; SMIL rejected; the
  engine and the shell drawing at a display's scale; an icon set and a
  chart the same pictures at every ratio, in the engine and in the
  shell at this machine's 125%.
- **M33, Security hardening sweep** (done 2026-10-13, designed in
  `docs/design/hardening.md`): frames, each an engine of its own under
  its parent's (D24), with `srcdoc`, sandboxing, `X-Frame-Options` and
  `frame-ancestors`; what a frame keeps partitioned by the top-level
  site (D25); Content Security Policy in full, its violations and
  reports; Referrer Policy, HSTS (D26) and `Upgrade-Insecure-Requests`;
  Local Network Access's prompt; the profile encrypted at rest (D27);
  `unsafe` in the shell's platform module alone; 29 fuzz targets with
  committed seeds; the web-platform tests of CSP, sandboxing, referrers
  and iframes; an adversarial site of 56 attacks; and
  `docs/security.md`, the threat model.
- **M34, Multi-process architecture** (done 2026-10-15, designed in
  `docs/design/processes.md`): each site's documents in a renderer
  process of its own, the same executable, locked to its site and
  speaking a versioned protocol (`engine::ipc`) with the browser, which
  keeps the network, the cookies, the storage, the profile and the
  frames' tree and checks every message (D28 to D31); navigations of
  another site handed over at their response's head, the session
  history in segments, 16 renderers a tab and a spare; frames of
  another site shown by their site's renderer and composited by the
  browser (D32, D33); on Windows a restricted token at low integrity in
  a job (D2); a renderer's crash a page of the browser's and a dump
  beside the profile (D34); one process a build feature; and a
  compromised renderer refused all it may not ask.

Each milestone's fuller writeup and stated gaps are in
`docs/architecture.md` "Current state", and the gaps no milestone holds
on the G list (M39+, below).

Verified per the vertical-slice rule at each milestone, by the gate:
the workspace's tests (2,606 at M33, two ignored), clippy clean (`-D
warnings`, every target), `cargo deny`, the fuzz targets, and a smoke
run of the shell. Toolchain: 1.98.1, pinned by `rust-toolchain.toml`.
The checkout lives outside OneDrive since 2026-10-08
(`D:\09-Projects\Mirel-Suite\Mirel-Browser`), its `target` inside it
and ignored.

---

## 3. Phase map

| Phase | Milestones | Outcome | Rough effort |
|-------|-----------|---------|--------------|
| A — Engine Core | M4–M13 | Pixels correct for the CSS subset; restyle→layout→paint pipeline | XR |
| B — Web Loader | M14–M15 | Type a URL, see a page | L |
| C — CSS Completeness | M16–M23 | Flexbox, grid, transforms, animations, images | XR |
| D — Scripting | M24–M32 | JS executes; DOM APIs; fetch; storage; wasm; canvas | XR |
| E — Hardening & Isolation | M33–M35 | Security sweep; multi-process; perf pass | XR |
| F — Chrome & Platform | M36–M38 | Tabs, downloads, settings, devtools v0, HTTP/2 | XL |
| G — Long Tail | M39+ | WPT-driven compat; service workers; the forever list | ∞ |

Phases B and F can interleave with A/C internals where dependencies allow
(e.g., M14 net work is independent of layout milestones and may be pulled
forward). Phases D and E are strictly ordered: **no untrusted script runs
before E-grade isolation exists** (see risk R2).

---

# 4. Milestones

---

## M4 — Selectors v1  ·  `style` crate  ·  Effort: L  ·  Depends: M3

Goal: parse selector preludes into an AST and match them against the DOM.

- [x] M4.1 `style::selector_matching` module skeleton with types:
       `Selector { compounds: Vec<CompoundSelector>, combinators: Vec<Combinator> }`
       (match order right-to-left per selectors-4), `CompoundSelector { simple: Vec<SimpleSelector> }`,
       `SimpleSelector` enum.
- [x] M4.2 Simple selector parser over `Vec<css::Token>` (M3 prelude
       format): type (`div`), universal (`*`), id (`#x` — `Hash{is_id:true}`),
       class (`.x` = Delim('.') + Ident), namespace-less.
- [x] M4.3 Attribute selectors: `[attr]`, `[attr=v]`, `^=`, `$=`, `*=`,
       `~=`, `|=`, and the `i`/`s` case-sensitivity flags (selectors-4 §6.1).
- [x] M4.4 Combinators: descendant (Whitespace), child (`>`), next-sibling
       (`+`), later-sibling (`~`); whitespace-vs-descendant disambiguation
       in the token stream.
- [x] M4.5 Structural pseudo-classes: `:first-child`, `:last-child`,
       `:only-child`, `:first-of-type`, `:last-of-type`, `:only-of-type`,
       `:empty`, `:root`, `:nth-child(An+B [of S])`, `:nth-last-child`,
       `:nth-of-type`, `:nth-last-of-type` (An+B parser: `odd`, `even`,
       `2n+1`, `-n+3`, and the fused-token forms `n-1`/`2n-1` — `-` is a
       name-continuation code point, so an unspaced minus tokenizes into
       the *same* ident/dimension rather than splitting like `+` does).
       `of S` support is scoped to `:nth-child` only (nth-last-child/
       nth-of-type/nth-last-of-type reject `of` as a parse error rather
       than silently drop it).
- [x] M4.6 Logical combinators: `:not()`, `:is()`, `:where()` with nested
       selector lists; specificity rules per selectors-4 (the `:where`
       zero-specificity case).
- [x] M4.7 Dynamic pseudo-classes as parseable-but-unmatched stubs for now
       (`:hover`, `:focus`, `:active`, `:visited`, `:link`) — matched in M26
       when input events exist.
- [x] M4.8 Specificity: three-column (ids, classes+attrs+pseudo-classes,
       types) computed per compound; document ordering tiebreak
       (css-cascade-5 §6).
- [x] M4.9 Matching engine: right-to-left evaluation; ancestor and
       sibling traversal against `dom::Node` (via a `FlatDom` flattened
       view); `matches_selector(&FlatDom, idx, &Selector) -> bool`.
- [x] M4.10 Unknown selector recovery: an unparseable selector invalidates
       its rule (per css-syntax-3) but never the stylesheet. True at the
       `style`-crate level today (`parse_selector_list` invalidates the
       whole list on any bad member; `css` never inspects selectors, so a
       bad one can't touch the stylesheet); wiring an actual `Stylesheet`
       through this (drop the one bad rule, keep the rest) is M5's job,
       once `style` starts consuming `css::Stylesheet` for real.
- [x] M4.11 Test battery: 121 tests (98 unit tests across `parse`/
       `matcher`/`flat_dom` + a 6-function, ~30-row table-driven harness
       over real markup, `tests/selector_table.rs`, each row a
       (selector, HTML, expected-match-set) triple). Fuzz target
       `selector_parse` deferred to the T2 fuzzing-infra setup (T2.1) —
       tracked there, not blocking this milestone's exit.
- [x] M4.12 Micro-benchmark: hand-rolled (`benches/match.rs`, no
       criterion dependency yet — see T4.2 for when that lands), no
       `#[bench]` harness. Baseline recorded: ~200ms (release) matching
       1k selectors against a ~10k-element synthetic DOM — over the
       <100ms aspirational budget; expected for a naive matcher with no
       bloom-filter rejection or rule bucketing (M16.5, M35.2), not a
       regression to chase now.

Exit criteria: `style` crate compiles with the above API; all M3
stylesheets' rule preludes can be parsed or safely dropped; benchmark
recorded; vertical-slice rule satisfied.

**Post-hoc note:** this milestone's code was originally written and
committed to the working tree without ever being compiled — a stale
`pub mod selector_matching {}` inline stub in `lib.rs` silently shadowed
the real module, and a `[[bench]] name = "match"` with no `benches/
match.rs` blocked `cargo build` for the *entire workspace*, not just this
crate. Once wired in and actually run, roughly half the matcher tests
failed on real logic bugs (see the M4 entry in §2 above) that plain
compilation could never have caught. Going forward: a milestone isn't
"done" until its tests have actually executed green in this tree, not
just been written.

---

## M5 — Cascade + computed values  ·  `style` crate  ·  Effort: L  ·  Depends: M4

Goal: every element gets a `ComputedStyle` derived from stylesheets, not
from its tag.

- [x] M5.1 `ComputedStyle` v1 fields: `color`, `font_size_px`,
       `font_family`, `background_color`, `display` (block/inline/none v1),
       `margin[4]`, `padding[4]`, `border_width[4]` (+ color, style v1).
- [x] M5.2 Declaration→property parsing for each v1 field with spec
       initial values and inherited flags (`color`, `font-*` inherit;
       `margin`/`padding`/`background` don't — css-cascade-5 §7.1).
       `border-color`'s initial value (`currentcolor`) is resolved too,
       once the rest of the element's cascade is final.
- [x] M5.3 Cascade order: author origin only at first (user/UA origins
       land with the UA stylesheet in M5.6); within origin — `!important`
       wins over normal; then specificity; then document order
       (css-cascade-5 §6). Implemented as six precedence tiers (UA
       normal/author normal/inline normal/author important/inline
       important/UA important) rather than "user" as a separate origin —
       there's no user-stylesheet feature planned, so that word in the
       original item text was aspirational; UA+author is the real scope.
- [x] M5.4 Inline `style` attribute via `css::parse_style_attribute`
       (already built in M3) as the highest-specificity author origin
       (its own tier, above every selector-matched author-normal rule
       regardless of specificity — and again above author-`!important`
       when the inline declaration is itself `!important`).
- [x] M5.5 Inheritance walk: relative units resolved at compute time
       (`em` in v1, against the right basis — parent's font-size for an
       element's own `font-size`, this element's own for everything
       else). Not a separate `StyledTree`/`StyledNode` type as first
       sketched: `cascade::StyledDom` instead pairs the M4 `FlatDom` with
       a parallel `Vec<ComputedStyle>` (`styles[i]` styles
       `flat.nodes[i]`) — one indexed tree, walked once, rather than two
       independently-walked trees that would risk desyncing (a real risk:
       `FlatDom` and a fresh `dom::Node` walk don't share an index space
       unless both are written to agree on traversal order by
       construction). `FlatDom` gained an ordered `children: Vec<FlatChild>`
       per node (text and element children interleaved, exactly as
       written) to make this possible — a genuinely general structural
       addition, not an M5-only hack.
- [x] M5.6 Default/UA stylesheet: ship `assets/ua.css` (html, body, h1–h6,
       p, ul/ol/li, b/strong, i/em, a, blockquote basics) loaded through
       the same cascade at UA origin (UA < author; !important inverts).
       Compiled in via `include_str!` (no runtime file I/O). `b/strong`/
       `i/em`'s rules parse but have no visible effect yet —
       `font-weight`/`font-style` aren't in the v1 `ComputedStyle` field
       set (M8/M21 add them); kept in the sheet now so it's complete per
       this item's own list.
- [x] M5.7 Engine integration: `Engine::styled_dom()` runs the cascade;
       `Engine::frame()` calls `paint::paint_styled_document` (real
       cascaded colors/font-sizes, real `display: none`, margin-driven
       vertical spacing — no backgrounds/borders/width resolution yet,
       that needs M6's fragment geometry, per M6.8). The old tag-based
       `paint::paint_document` is kept, unused by `Engine` now but still
       compiled and tested, as the "fallback path retained" this item
       asks for.
- [x] M5.8 Tests: cascade order, inheritance, UA-vs-author precedence —
       done, thoroughly (each of the six cascade tiers has its own
       dedicated test in `style::cascade::tests`, not just aggregate
       coverage). "Visual golden tests" (stored reference images) are
       *not* what got built here — that's T1.2's Golden-rendering harness,
       a bigger, separate piece of CI infrastructure that hasn't started.
       What this milestone's own M5.9 asks for (a same-run buffer-diff,
       "screenshot-diff test harness v0") is done, at both `paint` and
       `engine` level.
- [x] M5.9 Acceptance: both scenarios have dedicated tests —
       `engine::tests::deleting_the_style_block_still_yields_ua_styling`
       and `engine::tests::adding_a_color_rule_visibly_changes_rendered_pixels`.

Exit criteria: tag-based styling in `paint` fully replaced by the cascade
(this is the first milestone where user CSS visibly changes the screen).
True for `Engine`'s actual pipeline; `paint::paint_document` itself still
exists (see M5.7's note) rather than being deleted, which is what M5.7
asked for and M5.8's wording didn't quite anticipate — a small
inconsistency in the original item text, resolved in `Engine`'s favor
since that's the concrete, testable exit criterion.

---

## M6 — Box tree + block layout v1  ·  `layout` crate  ·  Effort: XL  ·  Depends: M5

- [x] M6.1 `layout::box_tree`: `LayoutBox { style: ComputedStyle, children: Vec<LayoutBox>, kind }`
       built from the styled DOM; text nodes become anonymous boxes.
       `style` is an owned `ComputedStyle`, not `&ComputedStyle` as first
       sketched — a borrowed field threads a lifetime parameter through
       every consumer for what's currently a small, cheap-to-clone
       struct (same reasoning as M5.5's `StyledDom` deviation).
- [x] M6.2 Block formatting context v1: vertical stacking of block boxes;
       width resolution (`auto`, fixed px, percentage of containing block).
- [x] M6.3 Horizontal margin resolution incl. `auto` centering.
- [x] M6.4 Height: content height v1 = sum of children; `height` property
       honored; percentage heights deferred to M10 (the *parser*, in
       `style`, already never produces a `Percent` height — see its own
       M6 extension note).
- [x] M6.5 Margin collapsing per CSS2 §8.3.1: adjacent siblings
       (including the mixed-sign formula), parent-first-child,
       parent-last-child, empty blocks; negative margins. One scope
       limit: parent/child escaping is one level — a margin collapses
       with its *direct* parent/child, but the implementation doesn't
       chase it transitively through multiple ancestors the way real
       engines do for deeply-nested border/padding-free wrappers. A
       double-counting bug here (an escaping margin materializing once
       inside a child's position *and again* when the parent's own
       escaped value got placed by its own parent) was caught by hand-
       tracing a parent/first-child scenario *before* running the code —
       worth the time; it would have been a very confusing one to debug
       from a failing pixel test alone.
- [x] M6.6 Containing block + viewport: initial containing block = window
       inner size; resize propagates. This fell out of the existing
       architecture for free — `shell` already re-queries
       `window.inner_size()` and calls `Engine::frame` on every redraw
       (M1's design), and `frame` now threads that width through to
       `layout::layout` as the initial containing block; nothing new to
       build here beyond wiring layout into the existing pull.
- [x] M6.7 Layout output: fragment tree (positioned rectangles) that
       `paint` consumes; `Fragment { x, y, w, h, style, kind }` — `kind`
       (`Box` or `Text(String)`) added beyond the original sketch so one
       fragment type serves both backgrounds/borders and text runs,
       which `paint` needs to tell apart.
- [x] M6.8 `paint` v2 (`paint::paint_fragments`): background rects and
       borders painted from fragments. Per the "fallback path retained"
       precedent M5.7 set, this doesn't delete the earlier hacks —
       `paint_document` (M1) and `paint_styled_document` (M5) still
       exist, compiled and tested, just no longer what `Engine` calls.
- [x] M6.9 Layout unit tests with fixed-size assertions: 18 tests in
       `layout`, each hand-computed before running (see M6.5's note on
       the bug that caught) — at an 800px viewport rather than literally
       10k×10k (the algorithms are scale-independent; 800px numbers are
       far easier to hand-verify and the exit criterion is "exact
       fragment geometry," which this is, regardless of scale).
- [x] M6.10 Acceptance: `layout::block::tests::
       two_level_document_with_margins_padding_and_borders` and
       `engine::tests::fragments_resolve_real_box_model_geometry` both
       hand-compute an exact expected geometry (margins, padding,
       borders, text baselines) and assert it to the pixel.

---

## M7 — Inline layout + line breaking  ·  `layout`  ·  Effort: XL  ·  Depends: M6

- [x] M7.1 Inline formatting context: inline-level boxes flow into line
       boxes; line height = max of font metrics (`ascent+descent+leading`
       v1, no `line-height` property yet). `text::FontStore::metrics`
       added for this (ascent/descent/line-gap, scaled per font size).
- [x] M7.2 Text measurement through `text` crate: word widths via
       shaping; whitespace collapsing and wrapping per CSS Text §3.
       `text::FontStore::measure` added (shares its shaping call with
       `shape`, returns just the total advance — layout only needs
       widths, not per-glyph positions). Whitespace collapsing is
       `str::split_whitespace`, which already implements css-text-3 §3's
       `white-space: normal` collapsing exactly.
- [x] M7.3 Greedy line breaking at soft-wrap opportunities (space
       separated). `overflow-wrap: break-word` v1 is **not** implemented
       — a lone word wider than its container overflows unbroken,
       documented as a known gap rather than silently wrong (mid-word
       breaking is secondary to greedy breaking itself; real text rarely
       needs it outside unbroken URLs/tokens at narrow viewports).
- [x] M7.4 Baseline alignment of mixed-size runs on a line: the shared
       baseline sits at the tallest ascent present on the line.
- [x] M7.5 `text-align` (left/right/center) — justification deferred to
       M21, as this item already said. `style::ComputedStyle` gained
       `text_align` (inherited) to carry it.
- [x] M7.6 Block-in-inline v1: a block child inside inline context splits
       the run (spec edge: the reverse — inline spread across blocks — is
       M10). First implemented without restructuring the box tree:
       `layout::inline` ended the current line, laid the block out on
       its own and resumed a fresh line after. Since M10.4 the box tree
       builder does it the specification's way (CSS2 §9.2.1.1): the
       block is hoisted out and the inline split around it, so its
       margins collapse with its siblings' through the anonymous blocks.
- [x] M7.7 Vertical alignment of images/inline-blocks on the text
       baseline (with M10's inline-block). Done 2026-10-01 with M10.4:
       an inline-block's baseline is its last line box's, or its bottom
       margin edge when it has none or clips (CSS2 §10.8.1); images are
       M23's. Other `vertical-align` values are not read.
- [x] M7.8 Acceptance: multi-paragraph text at a narrow viewport wraps
       onto more lines than the same content at a wide one, verified at
       the full `engine` pipeline level
       (`engine::tests::narrow_viewport_wraps_text_onto_more_lines_than_a_wide_one`).
       The literal ask — comparing against *stored Firefox reference
       screenshots* — isn't what got built: that's a golden-image
       harness (T1.2, separate CI infrastructure, unstarted), the same
       gap M5.8/M6.9 already flagged for their own "golden"/"reference"
       wording. What's actually verified instead: hand-computed exact
       geometry (word wrapping, baseline alignment, text-align), the
       same technique M6.10 used, now including font metrics read from
       the real loaded system font rather than a guess.

---

## M8 — Text maturity  ·  `text`  ·  Effort: L  ·  Depends: M7

- [x] M8.1 Run segmentation: font fallback per-script (Latin → CJK via
       fontdb family query), itemization into shape runs. Landed:
       `text::itemize` (maximal same-script runs, `Common`/`Inherited`
       merged into the adjacent run per HarfBuzz/ICU convention) +
       `FontCollection` (primary font plus resolved Han/Hiragana/
       Katakana/Hangul fallbacks, queried from the same loaded `fontdb`
       database). Scope cut, honestly: only those four CJK scripts get
       a real fallback list — the roadmap's own "Latin → CJK" framing —
       not a family-name matrix for every script `unicode-script` can
       report (Arabic, Devanagari, Thai, etc. all fall through to the
       primary font, same as before this item). Reaches further than
       just `text`: `layout` now measures through `FontCollection`
       (word widths and line metrics reflect the font a run will
       actually use) and `render::SoftwareBackend` now shapes/
       rasterizes through it too — doing the latter correctly required
       fixing the glyph-mask cache key (see M8's own current-state
       note and `docs/architecture.md`), since a `glyph_id` is only
       meaningful relative to the font that produced it.
- [x] M8.2 Ligatures and kerning via rustybuzz features (respect
       `font-feature-settings` later — M21). Turned out to need no new
       code: `FontStore::shape`'s rustybuzz call has applied the
       default per-script feature set (`kern`/`liga`/`clig`/`calt`)
       since M1 — passing `&[]` as the *features* argument means "no
       *additional* overrides," not "no features." Documented in
       `text`'s module doc so this doesn't get rediscovered as a gap
       or reimplemented by accident.
- [x] M8.3 Bidirectional text level 1: paragraph direction + the UAX#9
       two-level algorithm (crate: `unicode-bidi`); base direction from
       `dir` attribute + first-strong detection. Landed as
       `text::bidi_reorder`, wired into `layout::inline::
       collect_inline_items` — one bidi paragraph per *literal line*
       (a line already split by `white-space: pre-line`'s forced
       breaks, or by a plain `\n` under `normal`), applied before
       word-splitting, direction from the computed `direction` property
       (itself from `dir`, inherited — `dir="auto"` isn't recognized
       yet, so first-strong detection is reachable in `text::
       bidi_reorder`'s own API but `layout` always passes an explicit
       direction today, never `None`). Scope cut, matching the item's
       own "level 1": reordering is per literal line, not aware of
       *soft* line-breaking the way a fully spec-correct implementation
       would need to be (M42 territory per the roadmap's own note).
- [x] M8.4 Letter/word spacing, `text-transform` (uppercase/lowercase —
       full Unicode via `unicode-case`), `white-space` property
       (normal/pre/pre-wrap/pre-line). Landed in `style::ComputedStyle`
       + `layout::inline`. One deviation worth naming: uppercase/
       lowercase/capitalize use Rust std's `str`/`char` case-conversion
       (already full-Unicode default case mapping) rather than the
       named `unicode-case` crate — same substantive result, one fewer
       dependency, no locale-tailored casing (e.g. Turkish dotless-i)
       either way.
- [x] M8.5 Vertical metrics correctness: use OS/2 vs hhea per font
       platform heuristics; subpixel/skia `IntRect` quantization policy
       documented. Landed: `FontStore::from_bytes` prefers OS/2's
       typographic ascender/descender/line-gap, falling back to `hhea`
       for fonts without a (new-enough) OS/2 table. Subpixel/`IntRect`
       quantization policy is still undocumented — carried forward,
       not forgotten; it matters more once M19's compositing/transform
       work is in play than it does for today's whole-pixel software
       rasterizer. Corrected by M17: the reference browser takes
       `hhea`'s metrics unless the font sets OS/2's USE_TYPO_METRICS,
       rounds each to a whole pixel and places glyphs at hinted,
       whole-pixel advances, and `text` now does too (the flexbox
       note, "Vertical metrics, found at step 11"). The quantization
       policy is written down since 2026-10-09: `docs/architecture.md`,
       "Pixels: where fractions become whole".
- [x] M8.6 Acceptance: a mixed LTR/RTL paragraph with an embedded number
       and punctuation orders correctly. Landed as
       `layout::inline::tests::bidi_reorders_mixed_direction_text_
       before_layout` — exercises the full pipeline (`ComputedStyle`
       → `collect_inline_items` → `bidi_reorder` → line packing), not
       just `text::bidi_reorder` in isolation; checks the digits stay
       forward and the fragment order differs from naive logical-order
       splitting (proving the integration actually ran).

---

## M9 — Viewport, scrolling, clipping  ·  `shell`/`render`/`engine`  ·  Effort: M  ·  Depends: M6

- [x] M9.1 Document coordinate system; viewport offset (scroll position)
       applied at paint time. Done 2026-10-01: `layout::DocumentLayout`
       (a fragment tree in document coordinates, each fragment with its
       element's index, plus the content height), `paint::Viewport`
       with `scroll_y` subtracted at paint and out-of-view items culled.
- [x] M9.2 Wheel/scrollbar input → scroll offset; smooth scroll basic
       (fixed-tick lerp; compositor-smooth later M19). Done 2026-10-01:
       `Engine::scroll_by`/`scroll_to`/`tick`; the scrollbar is drawn by
       the engine (D9) and dragged through `Engine::scrollbar`; the keys
       too (arrows, Page Up/Down, Home/End, space).
- [x] M9.3 `overflow: hidden|visible` clipping (clip rects in the display
       list; scroll containers v1 = document root only). Done
       2026-10-01: `overflow` parsed (one value; `scroll`/`auto` clip
       like `hidden` until M10.5), `PushClip`/`PopClip` at the padding
       box, a clip stack in `render`.
- [x] M9.4 Hit testing v1: (x, y) → element for link clicks + hover
       ( groundwork for M26). Done 2026-10-01: `Engine::hit_test` and
       `link_at`; the shell prints the href on click (navigation is
       M15); hover is M26's to wire.
- [x] M9.5 Full-frame presentation pipeline: restyle → layout → paint →
       raster on scroll without re-layout (scroll-only invalidation).
       Done 2026-10-01: the cascade cached per document, the layout per
       (document, width), `Engine::layout_runs` proving it; shaped runs
       cached in `render` across frames.
- [x] M9.6 Acceptance: a 10× viewport-height document scrolls at 60fps on
       the debug build (measure; record in `benches/scroll`). Done
       2026-10-01, `crates/engine/benches/scroll.rs` (128 paragraphs,
       8061px, 120 frames of 40px at 1280×800): 8.7ms/frame (115fps) on
       the debug build with dependencies optimised (the dev profile now
       does), 15.7ms (64fps) with nothing optimised, 2.0ms (490fps) in
       release. Layout itself is 170ms (debug) / 160ms (release) for
       that page — a face parse per measured word, D7's and M35's item.

---

## M10 — Box model completion  ·  `style`/`layout`  ·  Effort: L  ·  Depends: M6, M7

Designed before the code in `docs/design/box-model.md` (the decisions,
the stated gaps, the order of work, and what the code taught), done
2026-10-01 in ten commits. The parser's implied `html`/`head`/`body`
and raw-text states came first, as M2's debt the milestone could not
do without.

- [x] M10.1 Units: `em`, `rem`, `%` (margins/paddings vs widths vs font
       sizes resolution rules), `ex`, `ch`, `vh`, `vw`, `vmin`, `vmax`.
       Done 2026-10-01: a `style::CascadeContext` (viewport, and a
       `FontMeasure` the engine lends for `ex`/`ch`); `rem` against the
       root; percentages kept for layout, which resolves margins and
       paddings against the containing block's width (CSS2 §8.3, §8.4)
       and heights against a definite height only; the engine
       recascades on a resize only when viewport units were used.
- [x] M10.2 `box-sizing` (content|border-box). Done 2026-10-01: the given
       sizes converted to content-box values before the CSS2 algorithms.
- [x] M10.3 `min-width/max-width/min-height/max-height` incl. interaction
       with `height:auto`. Done 2026-10-01: CSS2 §10.4 and §10.7, the
       margins re-resolved for the clamped width; a box with a
       `min-height` is never self-collapsing.
- [x] M10.4 `display: inline-block`, `display: none` (skip from box tree),
       anonymous block boxing (block-in-inline both directions). Done
       2026-10-01: anonymous block boxes and hoisting in the box tree
       builder (CSS2 §9.2.1.1), block formatting context roots;
       `inline-block` with intrinsic widths (`layout::intrinsic`),
       shrink-to-fit, the baseline (M7.7); the strut and css-text-3's
       white space, which the reference cases needed. `display: none`
       was skipped since M6.
- [x] M10.5 `overflow: auto|scroll` element-level scroll containers
       (nested scrolling; hit test through scroll chains). Done
       2026-10-01: the scrollable height on the fragment (css-overflow-3
       §2.2), offsets in the engine by element, `Engine::wheel` chaining
       from the pointer outward to the viewport, hit testing through the
       offsets, overlay scrollbars drawn by paint (indicators until
       M26). `hidden` scrolls by program only.
- [x] M10.6 Default form control styling v0 (`input`, `button`, `select`,
       `textarea` render as styled boxes; no behavior yet). Done
       2026-10-01 in the UA sheet; `size`/`rows`/`cols` not read, no
       value shown.
- [x] M10.7 Acceptance: CSS box model intro pages (custom built) render
       pixel-identical to Firefox on 10 reference cases. Done
       2026-10-01: `crates/engine/tests/reference/`, ten box-only pages
       captured by `capture.sh` from a headless browser (the headless
       shell of the Chromium this build environment ships; the harness
       accepts any browser's capture, Firefox's included — the two agree
       on CSS2 box geometry) into committed fixtures, compared byte for
       byte by `tests/reference.rs`, all ten matching. Nothing of the
       browser enters the engine.

---

## M11 — Floats, positioning, stacking  ·  `layout`/`paint`  ·  Effort: XL  ·  Depends: M10

Designed in `docs/design/floats-positioning.md`, written before the
code and corrected to it after; built in its twelve steps on
2026-10-01, one commit each.

- [x] M11.1 Floats: `float: left|right`, line shortening, `clear`
       (clearance computation per CSS2 §9.5). Done 2026-10-01: the
       properties with §9.7's computed-value rules; a float context
       per block formatting context (`layout::float`), placement by
       §9.5.1 in order, a float waiting while the margins above it
       collapse and placed level with what resolves the flow position;
       lines run between the floats overlapping them; a context root's
       `auto` height reaches its lowest float (§10.6.7); clearance per
       §9.5.2, the margins above a cleared box resolved and its own
       inside the clearance.
- [x] M11.2 Block formatting contexts around floats (the "BFC dodge").
       Done 2026-10-01: a context root takes the room between the floats
       at its top, its `auto` width that room's, and moves down when it
       does not fit.
- [x] M11.3 `position: relative` (offsets, paint-time only). Done
       2026-10-01: the fragment and its subtree moved as the box is
       placed, in layout rather than paint so that hit testing and an
       absolutely positioned descendant see the moved box; an inline
       element's line boxes move each with their content.
- [x] M11.4 `position: absolute` (containing block resolution, static
       position, shrink-to-fit width per CSS2 §10.3.7). Done 2026-10-01:
       the static position recorded in flow and carried up to the
       nearest positioned ancestor's padding box, §10.3.7 and §10.6.4
       solved there, the fragment under the containing block's after
       the in-flow content; the initial containing block takes the rest.
- [x] M11.5 `position: fixed|sticky` (sticky = scroll-driven constraints,
       v1 without nested scroll edge cases). Done 2026-10-01: a fixed
       box is a root of the document's fragments painted and hit with
       the viewport's offset left out; a sticky box is laid out in flow
       and shifted in the paint-order walk to keep its insets from the
       visible edge of its nearest scrollport within its containing
       block (the parent's padding box, the border box kept inside it).
- [x] M11.6 `z-index`, stacking contexts, paint order per CSS2 Appendix E
       (negative z, floats, inline, positioned). Done 2026-10-01: one
       walk (`paint::order`) read by paint and by hit testing; the root
       and each positioned box with a `z-index` not `auto` a stacking
       context; its positioned descendants gathered once, then the
       negative layer, three passes over the in-flow content, the
       `auto`/`0` layer and the positive layer; an inline element's box
       per line with its decorations in the inline pass; box edges
       snapped to pixels, border widths used whole, mitres between
       colours blended by the exact area each side covers.
- [x] M11.7 Acceptance: classic two-column float layout + absolutely
       positioned overlays render correctly; stacking order tests. Done
       2026-10-01: eleven more pages under `crates/engine/tests/reference/`
       (two columns, floats beside rows, placement, clear, the dodge,
       relative, absolute, fixed, stacking, inline decorations,
       fractional lengths with multi-colour borders), all twenty-one
       matching the headless browser's captures, the last within a
       declared tolerance of two at its mitres, every other exact;
       fixed under scroll, sticky and hits through the stacking order
       are engine tests. The pages found three defects, fixed.

---

## M12 — Tables  ·  `layout`  ·  Effort: XL  ·  Depends: M10

- [x] M12.1 Table formatting model: row/rowgroup/column/columngroup
       boxes, anonymous table boxes (missing tr/td wrapping). Done
       2026-10-01: a box kind per display value, CSS2 §17.2.1's
       anonymous rows, cells, row groups and tables in the builder, the
       first header and footer groups moved to their places, and the
       display values and table properties in the cascade and the UA
       sheet.
- [x] M12.2 Fixed layout algorithm (CSS2 §17.5.2.1). Done 2026-10-02:
       column boxes, then the first row's cells, percentages of the
       width left after the spacing, the rest shared equally; no cell
       measured.
- [x] M12.3 Automatic layout algorithm (min/max content widths,
       percentage column distribution — CSS2 §17.5.2.2). Done
       2026-10-02, as css-tables-3 §3.9 writes the browsers' practice
       down: cell and column measures, a length `width` a column's
       maximum and constraint, spanning cells, percentages cut past the
       whole, MIN, MAX and CAPMIN, §3.9.3's sizing guesses, `margin:
       auto`, and the table's intrinsic contribution.
- [x] M12.4 `colspan`/`rowspan` with cell grid construction. Done
       2026-10-02: css-tables-3 §3.4's slots, a `rowspan` cut at its
       group's end and 0 meaning that end, the HTML standard's clamps;
       a rowspan's excess shared out as the browsers do.
- [x] M12.5 `border-collapse` (collapse model conflict resolution per
       CSS2 §17.6.2), `border-spacing` for the separated model. Done
       2026-10-02: every grid line's segments resolved by §17.6.2.1,
       exact half borders and the table's border inside its border box
       (css-tables-3 §3.7.1.1), segments painted by the table with each
       joint its winner's; spacing and `empty-cells` in the separated
       model.
- [x] M12.6 `vertical-align` in cells; caption placement. Done
       2026-10-02: top, middle, bottom and the row's baseline, the
       table's baseline its first row's for an `inline-table`; a row
       group's and a table's `height` shared out by groups and rows;
       captions above and below the table box in the wrapper.
- [x] M12.7 Acceptance: 5 real-world table screenshots (including
       nested tables and colspan-heavy cases) match reference renderers.
       Done 2026-10-02: five more pages under
       `crates/engine/tests/reference/` (the grid with captions and
       alignment, automatic widths, spans, the collapsed model, nested
       and CSS tables), all twenty-six matching the headless browser's
       captures exactly; hits through a table and the collapsed lines'
       pixels are engine tests. The pages found two defects and
       measuring the browser a third, fixed.

---

## M13 — Incremental engine v1  ·  `engine`/`style`/`layout`  ·  Effort: L  ·  Depends: M5–M12

- [x] M13.1 Dirty flags: style dirty bits per element (class/attr change →
       subtree or sibling invalidation v1 = conservative subtree). Done
       2026-10-02: the change journal turned into the elements to
       restyle by the features the selectors depend on — named classes,
       ids and attributes, sibling combinators, positions from either
       end, `:empty` — restyled by depth, children only where a style
       changed; a `<style>` change or the root's font size cascades
       whole.
- [x] M13.2 Layout invalidation: damage region propagation (content-size
       changes → ancestor reflow; position-only changes → paint-only).
       Done 2026-10-02: a layout cache by node for elements' block and
       table boxes, forgotten for what a change reaches and its
       ancestors; a box that only moved is placed again whole, and one
       a float can reach is laid out again. The box tree is rebuilt
       each pass.
- [x] M13.3 Paint invalidation: display-list diffing v1 (item-equality
       rect collection). Done 2026-10-02: the last frame kept and the
       new list compared with the last; the rectangles where they
       differ redrawn, byte for byte a whole raster's.
- [x] M13.4 Frame scheduler: input → frame pipeline with a frame budget
       (16.7ms target, deadline-aware: skip layout polish when over
       budget — document the policy). Done 2026-10-02: frames drawn
       for a time and a deadline the caller passes, each stage timed,
       scrolling animated by time, the shell drawing only when a frame
       is wanted. The policy, in `docs/perf-budgets.md`: a late frame
       skips nothing that changes what is shown, there being no layout
       polish to defer, only the animation frames it could not draw.
- [x] M13.5 `Engine::set_document` public API + repaint triggering. Done
       2026-10-02: `set_document`, `mutate` over the document's own
       mutation API, `needs_frame`.
- [x] M13.6 Acceptance: a DOM-mutation benchmark (append 1k nodes) runs
       without full-document relayout; measure and record. Done
       2026-10-02: `crates/engine/benches/mutation.rs`; each appended
       paragraph's frame lays out three boxes, 7ms at the median in
       release, recorded in `docs/perf-budgets.md`.

---

## M14 — `net` v1: URLs + HTTP/1.1  ·  `net`  ·  Effort: XL  ·  Depends: none (parallelizable from M4+)

- [x] M14.1 WHATWG URL parsing: scheme/host/port/path/query/fragment,
       percent-encoding, IDNA (`idna` crate), IPv4/IPv6 hosts,
       relative-resolution. Full test suite from the WHATWG
       `urltestdata.json`. Done 2026-10-02: `net::url`, our own (D17),
       against `urltestdata.json`, `toascii.json`, `IdnaTestV2.json` and
       `percent-encoding.json`, 3,660 cases; the `url` crate is gone.
- [x] M14.2 Fetch core: `net::fetch(url) -> Response { status, headers, body }`;
       redirect following (max 20, cross-scheme rules); `data:` and
       `file:` schemes. Done 2026-10-02: `net::Client::fetch(&Request)`,
       Fetch's scheme fetch for `about:blank`, `data:`, `file:`, `http:`
       and `https:`, and its redirect fetch, with every check run again
       on every hop.
- [x] M14.3 HTTP/1.1 over `rustls` (pure-Rust TLS 1.2/1.3, webpki roots):
       chunked transfer, keep-alive, connection reuse pool (per-origin,
       max 6). Done 2026-10-02: `net::http` over any stream (D5), rustls
       over aws-lc-rs (D4), six connections an origin, an idle one looked
       at before reuse, gzip and deflate.
- [x] M14.4 Certificate validation: WebPKI rules; no user-configurable
       cert bypass in v1 (security posture: fail closed). Done
       2026-10-02: rustls's WebPKI verifier against `webpki-roots`; a
       failure names its fault and cannot be accepted.
- [x] M14.5 MIME sniffing (WHATWG mime sniffing algorithm) + charset
       detection (`charset` detection: BOM → declared → UTF-8 fallback).
       Done 2026-10-02: `net::mime`, and HTML's encoding sniffing with
       the prescan and a re-parse on a late `<meta>`; css-syntax-3's
       stylesheet encoding.
- [x] M14.6 Resource loading pipeline in `engine`: HTML → inline subresource
       set (stylesheets, images) → parallel fetch → incremental document
       assembly (stylesheet arrives → restyle). Done 2026-10-02:
       `Engine::load`, `poll_network` and `load_state`; stylesheets in
       tree order with their imports, render-blocking before `<body>`,
       restyling as they arrive, and kept current through the journal.
       Images are M23's; parsing as bytes arrive moved to M24.8.
- [x] M14.7 Security v1 in net: private-address blocking posture decision
       (PNA later, M33), `blob:`/`javascript:` scheme rejection in fetch.
       Done 2026-10-02: D19, refused outright by Local Network Access's
       address spaces on the address connected to; every scheme but the
       five a network error; mixed content blocked.
- [x] M14.8 Tests: URL suite (1000+ cases), mock HTTP server harness
       (`httptest`-style, local only), TLS via self-signed test CA. Done
       2026-10-02: 3,660 URL cases; `net::test_server`, scripted HTTP and
       HTTPS on 127.0.0.1 with a root made as the tests run, which the
       engine's tests fetch from too.
- [x] M14.9 Fuzz: URL parser (T2 priority target — URL parsers are the
       #1 historical CVE source in browsers). Done 2026-10-02:
       `url_parse`, with `encoding_decode`, `mime_sniff` and
       `http_response`, run in CI with the other targets.

---

## M15 — Navigation v1 + address bar  ·  `shell`/`engine`  ·  Effort: L  ·  Depends: M14

- [x] M15.1 Navigation state machine: `about:blank`, `about:mirel`
       (built-in demo), user URL entry → fetch → parse → render; error
       pages (DNS fail, TLS fail, HTTP error classes). Done 2026-10-02:
       `Engine::navigate` and `follow_link`, HTML's history handling,
       responses dispatched by type, error, status and type pages built
       as trees, the initial `about:blank`.
- [x] M15.2 Session history: back/forward with in-memory bfcache v1
       (document snapshot, no JS state yet), same-document fragment
       navigation. Done 2026-10-02: 50 entries, the document's state as
       one value, six kept whole, fragments scrolled to through scroll
       containers, positions restored.
- [x] M15.3 Minimal chrome UI v0: a URL text box + back/forward buttons
       drawn in-engine (softbuffer UI; not native widgets — see D9).
       Done 2026-10-02: the `ui` crate's toolbar, address field and
       status bubble; the shell's keys, clipboard and input method.
- [x] M15.4 Address bar input heuristics v1: scheme-less input →
       `https://` prefix; "looks like a host" detection (single token,
       dot rules). Done 2026-10-02: `engine::address`, `http://` for
       local hosts, no search and no `http:` fallback.
- [x] M15.5 Page title → window title; favicon fetch (v0: no UI display).
       Done 2026-10-02: `Engine::title`, cleaned for the window; the
       icon fetched as an image and kept.
- [x] M15.6 Acceptance: navigate to a real static site over HTTPS
       (e.g., example.com) and read it. **This is the T1 gate-crasher
       milestone.** 2026-10-02: the engine's live test reads
       `https://example.com/`, run on a network whose TLS is intercepted
       by trusting its root; the browser pointed at the site from a
       direct connection waits for a run by hand. Done 2026-10-08: from
       a direct connection the browser shows the page, title and text,
       and both live tests pass; its background is `light-dark()` (G6).

---

## M16 — Selectors v2 + pseudo-elements  ·  `style`  ·  Effort: M  ·  Depends: M4, M26 (dynamic parts)

- [x] M16.1 `::before` / `::after` with `content` (strings, `attr()`,
       counters via M21; url() images via M23). Done 2026-10-02:
       `content` with strings, `attr()` and the quote keywords,
       `quotes`, HTML's `q` rules; generated boxes of every display at
       their quote depth, the element's to the pointer.
- [x] M16.2 `::first-line`, `::first-letter` (layout-aware pseudo styling).
       Done 2026-10-03: the first letter split by Pseudo-Elements 4's
       pattern into an inline box or a float; the first line's run
       restyled as the box tree is built and filled in those styles,
       through `style::Recascade`.
- [x] M16.3 `::selection`, `::placeholder`, `::marker` as recognized
       stubs. Done 2026-10-02: parsed, and their rules set aside
       unmatched until list items (M21.6) and selection (M26).
- [x] M16.4 Case-insensitive attribute flags end-to-end; `:lang()`;
       form pseudo-classes (`:disabled`, `:checked`, `:required` — stubs
       until M26 wires state). Done 2026-10-02: the `i` and `s` flags and
       HTML's case-insensitive attributes; `:lang()` by RFC 4647 against
       HTML's language; the form states from attributes, and `:link`.
- [x] M16.5 Selector matching performance pass: bloom-filter ancestor
       rejection (Blink-style) if micro-bench regresses >2× on 1k
       selectors × 10k DOM. Done 2026-10-03: 1.4–1.6 times the code as
       imported, so no filter; the pseudo-elements' cost measured and
       cut, and the computed style copied without allocating
       (`docs/perf-budgets.md`).
- [x] M16.6 Acceptance: pseudo-elements visible on the built-in demo page.
       Done 2026-10-03: `about:mirel`'s drop cap, first line in
       capitals, labelled cards and quotations in two languages' marks.

---

## M17 — Flexbox  ·  `layout`  ·  Effort: XL  ·  Depends: M10

Per css-flexbox-1 (all items cite the spec section in code comments).
Designed in `docs/design/flexbox.md` before the code and corrected to it
after; built in its thirteen steps.

- [x] M17.1 Flex container/item box tree integration; `display: flex |
       inline-flex`; item creation order and `order` property. Done
       2026-10-03: a `Flex` box, block-level or an atomic inline by its
       display, floated or positioned as any box; its children
       blockified into items, absolutely positioned ones aside; the
       items in `order`, their fragments, painting and hit testing too.
- [x] M17.2 Axis setup: `flex-direction`, `flex-wrap`, main/cross axis
       resolution; anonymous flex items. Done 2026-10-03: the four
       directions, `wrap` and `wrap-reverse`, `flex-flow`; a run of text
       that is not all white space an anonymous item.
- [x] M17.3 Base size resolution: `flex-basis` (`auto` → content or
       width), content-based min/max sizes (`min-content`, `max-content`
       intrinsic sizing v1). Done 2026-10-03: every basis; the automatic
       minimum size (§4.5); `min-content`, `max-content` and
       `fit-content` as widths and limits of blocks, floats,
       inline-blocks, positioned boxes and tables, and in the block axis
       as the automatic size; `min-width` and `min-height: auto`.
- [x] M17.4 Flexible lengths algorithm (§9.7): grow/shrink factors,
       hypothetical main size, resolved flexible lengths, min/max
       violations, inflexible item handling. Done 2026-10-03: §9.7 in
       `f64`, per line, with gaps; definite sizes (§9.8) through a
       height imposed on the item; each item's layouts and each box's
       content widths kept for the pass.
- [x] M17.5 Main axis alignment: `justify-content` (all 6 values),
       margins auto-absorption. Done 2026-10-03: every value of
       css-align-3 with `safe` and `unsafe` and the reference browsers'
       fallbacks; auto margins on both axes.
- [x] M17.6 Cross axis: `align-items`/`align-self`, `align-content`,
       single-line stretch; `flex-wrap: wrap` multi-line packing. Done
       2026-10-03: stretch with the item laid out again at its line's
       height; lines packed and stretched by `align-content`.
- [x] M17.7 Baseline alignment of flex items (first-baseline v1). Done
       2026-10-03: first and last baseline groups; a flex container's
       own baselines, for `inline-flex` on its line, an outer flex
       container and a table cell.
- [x] M17.8 Absolute-positioned flex children (containing block rules §9.2).
       Done 2026-10-03: placed in the static-position rectangle as the
       sole item would be (§4.1), by `justify-content` and `align-self`.
- [x] M17.9 Test matrix: the WPT flexbox subset (adopt the harness in T1
       this milestone) + 20 hand-built golden cases. Done 2026-10-03:
       350 tests of `css/css-flexbox`, chosen by rule; 342 pass, and the
       8 left are named with their reasons, none of them this
       milestone's. Twenty reference pages, 30 to 49, match the
       reference browser byte for byte.
- [x] M17.10 Acceptance: 5 real flex layouts (nav bar, card grid, holy
       grail) render correctly. Done 2026-10-03: a navigation bar, a card
       grid, the holy grail, media objects and an application shell, with
       text, every element of each (143 boxes) within a pixel of where
       the reference browser puts it; `about:mirel`'s cards laid out
       with flexbox.

---

## M18 — Grid  ·  `layout`  ·  Effort: XL  ·  Depends: M17

Per css-grid-1 (level 2 subgrid included):

- [x] M18.1 `display: grid`; explicit tracks: `grid-template-columns |
       rows` (`none`, fixed, `fr`, `minmax()`, `auto`, `repeat()` incl.
       `auto-fill`/`auto-fit`), line names, `gap`. Done 2026-10-03:
       `grid` and `inline-grid`, every track form with `fit-content()`,
       named areas, `grid-template` and `grid`, percentage gaps and the
       legacy gap names; the grid properties behind one pointer in the
       computed style, which grows by its eight bytes.
- [x] M18.2 Implicit tracks (`grid-auto-rows | columns`), auto-placement
       algorithm (sparse v1; dense v2). Done 2026-10-03: implicit
       tracks before and after the explicit grid, sized by patterns;
       §8.5 sparse and dense, by row and by column; lines limited to
       ±10,000.
- [x] M18.3 Item placement: line/area/span forms of
       `grid-column|row-start|end`, `grid-area`, z-order in grid. Done
       2026-10-03: every form, named and counted from either end, with
       §8.3.1's conflicts; items painted and hit in order-modified
       document order, `z-index` on items; absolutely positioned boxes
       in grid areas (§10).
- [x] M18.4 Track sizing algorithm (§12): base sizes, growth limits,
       intrinsic contributions, `fr` distribution, spanning items
       (single-span-only v1 for intrinsic sizing). Done 2026-10-03:
       §12 for one axis, spanning items of every span with §12.5.1's
       distribution, `fr` in definite and indefinite space, the
       automatic minimum (§6.6); where the reference browser parts from
       the draft is recorded in the design note.
- [x] M18.5 Alignment: `justify-items|self`, `align-items|self`,
       `place-*`, `justify|align-content`; safe/unsafe alignment. Done
       2026-10-03: every value with `safe` and `unsafe`, `auto`
       margins, distributed gaps, the arithmetic shared with flexbox in
       `layout::align`; first and last baseline groups in both axes,
       with shims, and a grid's own baselines.
- [x] M18.6 `subgrid` (grid-2) and `masonry` deferred — registered as
       G-track items, not blocking. Done 2026-10-03: G1 and G2 in the
       long tail.
- [x] M18.7 Acceptance: CSS grid garden-style suite + 5 real layouts
       (dashboard, photo gallery, form grid) render correctly. Done
       2026-10-03: a grid garden of twenty-four levels, a dashboard, a
       photo gallery, a form grid, a page of named areas and a calendar
       month, with text, every element of each (363 boxes) within a
       pixel of where the reference browser puts it; twenty reference
       pages, 50 to 69, byte for byte; 213 of the 217 web-platform
       tests of `css/css-grid` taken by the rule; `about:mirel`'s
       tiles laid out by grid.

---

## M19 — Compositing + transforms + accelerated scroll  ·  `render`  ·  Effort: XL  ·  Depends: M11, M13

- [x] M19.1 `transform` 2D: matrix, translate/rotate/scale/skew;
       `transform-origin`; percentage resolution. Done 2026-10-06:
       every 2D and 3D function, `transform-origin`, `transform-box`
       and the individual `translate`, `rotate` and `scale`, behind one
       pointer in the computed style; `style::transform`'s 4x4 matrix,
       exact at the right angles; a translated or scaled box drawn
       through the raster, its text rasterized at its scale.
- [x] M19.2 `opacity` as a group; `transform`+`opacity` layers →
       composited subtrees (layer tree + layerization policy doc).
       Done 2026-10-06: groups in the display list, drawn through or
       from a scratch; a turned, skewed or projective group, or one
       whose `will-change` asks, kept as a layer under its key and
       composited by its matrix; the policy in
       `docs/design/compositing.md`, `Engine::layers` reporting it.
- [x] M19.3 GPU backend v1 via `wgpu` (decision D3): display list →
       render passes; tiny-skia retained as fallback (software path is
       first-class forever — lightweight machines are a stated goal).
       Done 2026-10-06: `render::gpu` behind the `gpu` feature, four
       pipelines, the same layers as textures, the frame read back for
       softbuffer; the shell draws on it where there is an adapter,
       `--software` otherwise; an equivalence suite holds the two
       backends together.
- [x] M19.4 Composited scrolling: scrolling as a layer transform, no
       repaint on scroll for composited content. Done 2026-10-06: the
       document's content as layers of tiles translated by the
       offset, rounded to whole pixels, a margin drawn ahead after the
       frame; a scroll moves the last frame's pixels and draws the
       strip it uncovers, no tile rasterized in a scroll's frames; an
       element scroller with `will-change: scroll-position` the same.
- [x] M19.5 3D transforms + perspective (matrix decomposition,
       preserve-3d v1); `backface-visibility`. Done 2026-10-06:
       perspective on a parent's children, `preserve-3d` contexts with
       accumulated matrices painted by depth, hidden backfaces neither
       painted nor hit, projective composites and hit testing through
       the planar inverse; no plane splitting.
- [x] M19.6 `will-change` hint; layer memory budget + eviction
       (lightweight goal: hard cap configurable, default modest). Done
       2026-10-06: 64 MiB by default, `--layer-budget <MiB>`, the
       least recently composited let go, never one a frame shows, a
       group the budget cannot hold drawn through.
- [x] M19.7 Acceptance: 60fps scrolling + animated transform demos on
       integrated GPU; software path still passes all golden tests
       (rendering equivalence test suite). Done 2026-10-06 but for the
       integrated GPU, which this machine has not got: on the software
       backend a scroll of 1,000 paragraphs at 2.0–2.6ms a frame and a
       turned card composited, its frames inside the budget but for
       those its layout makes long; on the GPU backend, on Mesa's
       software Vulkan driver, the scroll inside the budget
       (`docs/perf-budgets.md`); every golden page passes on the
       software path, and the equivalence suite holds the GPU backend
       to it over every reference page and layout. The run on an
       integrated GPU is M19.8.
- [x] M19.8 M19.7's GPU half measured on an integrated GPU: the
       compositing benchmark's scroll and turned card inside 16.7ms a
       frame on the GPU backend (found at M19: the machine the
       milestone was built on has a software Vulkan driver alone).
       Done 2026-10-08 on Intel UHD Graphics: inside the budget but for
       each card's first, layout frame and one scroll frame in 360
       (17.1ms; `docs/perf-budgets.md`).

---

## M20 — Media queries + printing  ·  `style`  ·  Effort: M  ·  Depends: M5, M9

- [x] M20.1 `@media` evaluation: width/height/aspect-ratio/orientation/
       resolution features (the M3 parser already nests these rules — now
       evaluate them); dynamic re-evaluation on resize. Done 2026-10-07,
       designed in `docs/design/media.md`: `style::media`, Media Queries
       4's grammar and three-valued evaluation with Level 5's
       preferences, against `style::Media`; conditional rules at any
       depth in the cascade, `@import`'s conditions and the `media`
       attribute in the loader, every sheet fetched and only those whose
       media hold blocking; the answers kept with the styles and asked
       again before a frame, a resize across a breakpoint one cascade.
- [x] M20.2 `@supports` (declaration-level v1: parseable = supported);
       `@layer` ordering semantics. Done 2026-10-07: supported when the
       cascade takes the declaration, `selector()` when the selector
       parser and matcher take it; cascade layers in their three forms,
       through `@import`, ordered by their first appearance among the
       rules in force, `!important` reversing them.
- [x] M20.3 `prefers-color-scheme`, `prefers-reduced-motion` (OS wiring;
       the built-in interface's dark theme does not exist, its toolbar
       having one light theme until the settings, M37.3, corrected
       2026-10-07). Done 2026-10-07: `Engine::set_preferences`; the
       shell's `--prefers-color-scheme` and `--prefers-reduced-motion`,
       the colour scheme from winit's window theme and its changes, and
       reduced motion from Windows and macOS, read at start and when the
       window regains the focus; on Linux the options (the desktop
       portal is G9).
- [x] M20.4 Print media: `@media print` stylesheets, print layout
       (paginated block fragmentation v1), print-to-PDF via tiny-skia
       surface → pdf-writer crate. Done 2026-10-07: `@page` with its
       selectors, `size` and margins; the break properties, `orphans` and
       `widows`; `layout::paginate`, a pass over the laid-out fragments
       that breaks them between blocks and lines by Fragmentation 3's
       rules and moves what follows each break; `Engine::print`, each
       page drawn at 300 dots per inch on the software backend and
       written by `pdf-writer`; the shell's `--print-to-pdf`; the
       pagination held word by word to the reference browser's PDF.
- [x] M20.5 Acceptance: the built-in demo prints to a sane multi-page
       PDF; a responsive page relayouts at breakpoint widths. Done
       2026-10-07: `about:mirel` prints to three pages, every word
       where the reference browser's print puts it, and stacks its cards
       and widens its tiles at its breakpoints; a responsive page of
       layers and feature queries is laid out as the reference browser
       lays it out at 560, 800 and 1100 pixels.

---

## M21 — Custom properties, calc, counters, generated content  ·  `style`  ·  Effort: L  ·  Depends: M5

- [x] M21.1 Custom properties: `--x` parse (the M3 tokenizer already
       handles `--custom` idents), inheritance (computed-value = token
       stream), `var()` substitution with fallback + cycles = invalid at
       computed-value time (IACVT). Done 2026-10-07: `style::custom`, a
       copy-on-write trie shared with the parent where the declarations
       are the same; `var()` by Values 5's Appendix A on a stack of its
       own, its arguments `{}`-wrapped or not; substitution bounded by
       the memory its tokens take, a mebibyte a substitution and 256 MiB
       a cascade (`docs/design/values.md`).
- [x] M21.2 `calc()`: +, -, ×, ÷ with unit algebra (length/number/
       percentage type checking at compute time); `min()/max()/clamp()`.
       Done 2026-10-07: `style::calc`, typed by Typed OM's algebra, 32
       deep, an expression with a percentage kept for layout, in every
       property, shorthand, grid track and line, transform, `@page`
       value and media feature.
- [x] M21.3 `env()` stubs (safe-area, viewport). Done 2026-10-07: the
       safe-area insets 0, `preferred-text-scale` 1, the viewport
       segments undefined, as the reference browser has them; in
       properties (G18 for the rest).
- [x] M21.4 Counters: `counter-increment/reset`, `counter()`, `counters()`
       + `content` integration (M16). Done 2026-10-07: `counter-set` and
       `reversed()` too, a walk of the document ahead of the box tree by
       the reference browser's scoping where the tests hold it; the
       predefined counter styles of Counter Styles 3 §6
       (`style::counter_style`); the layout cache keyed on a fingerprint
       of the generated text in a box.
- [x] M21.5 Generated content: `content: url()` (needs M23), `attr()`
       (css-values-5's typed `attr()`; `content`'s string `attr()` is
       M16's, see `docs/design/selectors-pseudo.md`). Done 2026-10-07:
       the typed `attr()` in every property, its `<syntax>` subset;
       `content: url()` waits with images (M23.3).
- [x] M21.6 List styling: `list-style-type` (disc/decimal + 3 custom),
       `::marker` content. Done 2026-10-07: `display: list-item`,
       `::marker` styled for list items, every predefined style and a
       string, inside and outside markers, disc, circle and square drawn
       by the reference browser's measures, HTML's list rules and
       hints.
- [x] M21.7 `text-decoration` (underline position/thickness v1);
       `text-justify` + real justification (M7 debt). Done 2026-10-07:
       the properties of Text Decoration 3 and 4, propagated through the
       box tree, their lines placed as the reference browser places
       them; `text-align`'s values and longhands, `text-justify`, a
       line's slack shared across its gaps, or its characters too.
- [x] M21.8 Acceptance: theming demo (custom props drive colors),
       auto-numbered sections with counters. Done 2026-10-07:
       `about:mirel` themed by custom properties under each scheme and
       in print, its sections numbered by counters, held word by word
       to the reference browser's print; the theming demo, reference
       pages 98 and 99, both ways.

---

## M22 — Transitions + animations  ·  `style`/`render`  ·  Effort: XL  ·  Depends: M19, M13

- [x] M22.1 CSS transitions: property interpolation (lengths, colors,
       transforms, opacity), easing functions (the standard set + cubic
       bezier), start/end edge cases per css-transitions-1. Done
       2026-10-08: every longhand interpolated by its animation type
       (`style::animate`), transforms decomposed as Transforms 1 and 2
       say; the easing functions with `steps()` and `linear()`
       (`style::easing`); Transitions 1 §3 to the letter, with
       Transitions 2's `transition-behavior` and `display`
       (`docs/design/animations.md`).
- [x] M22.2 CSS animations: `@keyframes` (the M3 parser keeps unknown
       at-rules raw — now parse `@keyframes` properly), iteration/direction/
       fill/delay/play-state, animation events. Done 2026-10-08:
       `@keyframes` and `@-webkit-keyframes` by name, layer and order;
       Web Animations' timing model (`style::animation`); the events of
       Animations 2 and Transitions 2 queued at each frame,
       `Engine::animation_events`, dispatched with the event loop
       (M26.1).
- [x] M22.3 `requestAnimationFrame`-aligned ticking (real rAF needs JS —
       M25; here: the frame scheduler drives animation timelines). Done
       2026-10-08: a document timeline on `frame_at`, `tick` and
       `frame`, an animation starting at the first frame after it is
       made; `Engine::needs_frame` and `next_frame_at`, the shell
       waiting out a delay.
- [x] M22.4 Compositor-only animations (transform/opacity) run off the
       main layout path; everything else animates via style recalc.
       Done 2026-10-08: a change of a transform or an opacity alone that
       leaves the box what it was to layout is written into the
       fragments of the layout and its cache, the layout kept
       (`layout::composite`); on the engine's one thread, a thread of
       their own being G29.
- [x] M22.5 Reduced-motion respect (M20.3 dependency). Done 2026-10-08:
       the engine's own scrolling jumps under `reduce`; CSS animations
       and transitions run as written, the page's own query being its
       means of honouring the user, as in every browser (a user's
       setting to stop them is G30).
- [x] M22.6 Acceptance: a spinner (rotate) and a color-fade demo hit
       60fps; jank budget test (no frame > 20ms during a 10s animation).
       Done 2026-10-08: `tests/demos/`, ten seconds sixty a second
       (`benches/animation.rs`): no frame over 16.7ms on the software
       backend, the worst 6.1ms; on this machine's GPU backend,
       llvmpipe, which rasterizes on the CPU's cores, the medians
       within the budget and a single frame of 20 to 130ms in its
       raster in some runs, at no frame in particular, the code before
       the milestone's last changes alike; a real GPU is unmeasured
       here (M19.8). `tests/demos.rs` holds the work their frames do.

---

## M23 — Images  ·  `render`/`net`  ·  Effort: L  ·  Depends: M14

- [x] M23.1 Decode pipeline: PNG (png crate), JPEG (jpeg-decoder), GIF
       (incl. animation), WebP (image-webp), AVIF (ravif) — behind a
       `ImageDecoder` trait; decode off-main-thread. Done 2026-10-09: a
       new leaf crate, `images` (`docs/design/images.md`), PNG and APNG
       by `png`, JPEG by `zune-jpeg` (jpeg-decoder being in maintenance
       for it), GIF by `gif`, WebP by `image-webp`, behind `read_header`
       and `decode` rather than a trait; EXIF orientation; frames
       composed; every decode bounded and isolated, on the engine's
       decode threads. AVIF is G34: `ravif` only encodes. Animated
       images on the document timeline (step 7).
- [x] M23.2 `<img>` element: intrinsic sizing, `width/height` attrs +
       aspect-ratio box, `alt` text rendering, `object-fit` + `object-position`.
       Done 2026-10-09: a replaced box or its alt text with an icon, as
       the reference browser draws them; CSS Images 3's default sizing
       in block, inline, flex, grid and intrinsic sizing;
       `aspect-ratio`, `object-fit`, `object-position`,
       `image-orientation` and `image-rendering`.
- [x] M23.3 CSS images: `background-image`, border-image v1, gradients
       (linear/radial — gradient rasterization in tiny-skia/wgpu paths),
       `image-set`; `content: url()`, `list-style-image` and `<image>` in
       a typed `attr()`, keeping `attr()`'s taint: an attribute's value
       never a URL (M21, `docs/design/values.md` section 2). Done
       2026-10-09: every background longhand and the shorthand, layers,
       the canvas; `border-image` in full; gradients rendered by paint's
       own code into an image both backends draw; image markers and
       `content` images; the taint per value.
- [x] M23.4 SVG-as-image v1 (render an SVG file to a surface via M32
       subset: static shapes/text only). Moved to M32.1, which it
       depends on: an SVG image is broken until then. Done there
       2026-10-13.
- [x] M23.5 Lazy decoding + downscale-on-decode for huge images (memory
       cap posture, `decoding=async`). Done 2026-10-09: headers read on
       arrival, pixels decoded on first draw; 512 MiB of decoded pixels
       kept, those drawn longest ago dropped; an image drawn under half
       its size decoded to a box-filtered copy at twice it, `zune-jpeg`
       having no scaled decode; the GPU's textures under 256 MiB.
- [x] M23.6 Acceptance: a photo-grid page with mixed formats + gradients
       + an animated GIF renders at 60fps scroll. Done 2026-10-09:
       `tests/demos/photo-grid.html` scrolled 40px a frame sixty a second
       (`benches/images.rs`): a frame's median 0.43-0.44ms on the
       software backend and 1.64-1.68ms on the GPU's, the worst 6.8ms,
       nothing laid out; `tests/demos.rs` holds what holds whatever the
       machine. T4.3 within 10% (`docs/perf-budgets.md`, "Images (M23)").
       The web-platform-tests subset's image directories (the note's
       step 9), done once the checkout was on the machine: `css-images`,
       `css-backgrounds` and the `img` element, 402 tests more, 2,140 in
       all; the 31 failures that were M23's mended, the 31 left listed
       with their reasons.

---

## M24 — JS engine integration  ·  new `js` crate  ·  Effort: XR  ·  Depends: M13, M15, **E-track pre-work (see R2)**

> Decision D1 must be made here. Working assumption: **quickjs-ng** behind
> a `ScriptEngine` trait. The trait is the real deliverable: engine swaps
> (SpiderMonkey later) must not cost a rewrite.

- [x] M24.1 `js` crate: `ScriptEngine` trait (compile/eval/call,
       promise/tick integration, GC integration points, error sinks).
       Done 2026-10-09: a new leaf crate, `js`
       (`docs/design/scripting.md`), its `ScriptEngine` making `Realm`s
       that run a classic script, run the microtask checkpoint, report
       their heap, collect it and say when they are dead; errors by kind
       with where they were thrown, muted for another origin's script.
       Calling a function the page gave comes with M26.
- [x] M24.2 quickjs-ng bindings (fork or `rquickjs`-style FFI, vendored +
       pinned; security branch: track upstream CVEs quarterly — T1).
       Done 2026-10-09: QuickJS-ng 0.16.2 through `rquickjs` pinned at
       `=0.14.0`, its C source vendored by the crate and its checksum,
       QuickJS's own allocator kept so that the heap limit holds; `js`
       writes no `unsafe`.
- [x] M24.3 Script execution pipeline: `<script>` parsing (M2 debt:
       raw-text mode for script/style elements), external scripts via
       `net`, execution order (sync/defer), `async` v1. Done 2026-10-09:
       HTML's "prepare the script element" for classic scripts the
       parser inserts; external ones fetched as scripts, held to Fetch's
       type checks and decoded as HTML says; parser-blocking, deferred
       and async in their order, a loading style sheet holding the
       scripts after it; `Loaded` waiting for them; `javascript:` links.
- [x] M24.4 Embedding boundary: NO engine object graph references DOM
       internals — a `ScriptingHost` with explicit conversion at the
       boundary (this is the security-critical seam; reviewed by R2 rules).
       Done 2026-10-09: `ScriptingHost`'s methods take and give plain
       data, the host moved into a run and back; `js` depends on no
       crate of the engine's.
- [x] M24.5 Memory/time limits: instruction budget, heap cap, OOM =
       script failure not engine failure. Done 2026-10-09: a step
       budget of interrupt checks a run, a 256 MiB heap, a 256 KiB
       stack, 32 MiB a fetched script; a realm whose heap stays full is
       dropped and the page's scripts stop, the page as drawn.
- [x] M24.6 CSP `script-src` enforcement at the loader (M33 does full CSP;
       this blocks the obvious foot-gun from day one). Done 2026-10-09:
       `net::csp`, from the response's fields and the head's `<meta>`
       elements; `script-src-elem`, `script-src` and `default-src` for
       script URLs at every hop, inline scripts and `javascript:` URLs;
       nonces, hashes and `'strict-dynamic'` match nothing until M33.1.
- [x] M24.7 Acceptance: `console.log("hello")`, `document.title = "x"`
       from an inline script; a script-error page state. Done
       2026-10-09: with `--enable-scripts` (scripts are off otherwise,
       R2) the shell prints the page's console and its errors to the
       standard error and takes the title the script set;
       `Engine::scripts` gives running or stopped with the errors
       counted, and a realm out of memory says so in the status bubble.
- [x] M24.8 Streamed parsing (from M14.6, see `docs/design/net.md`):
       the tokenizer as HTML §13.2's state machine, resumable at any
       byte; the tree builder writing into the `dom::Document` as bytes
       arrive, with frames drawn as the document grows; the input
       stream's insertion point and the parser paused by scripts. Done
       2026-10-09 but the insertion point, which comes with
       `document.write` at M25.1: the tokenizer fed in pieces and held
       to html5lib's tests; bodies handed over as they arrive, decoded
       and sniffed as a stream; a document parsed a slice a poll, shown
       once it has a body and no blocking sheet, and growing as a change
       like any other; the parser pausing at every script.

---

## M25 — DOM scripting v1  ·  `js`/`dom`/`engine`  ·  Effort: XR  ·  Depends: M24

- [x] M25.1 DOM Core bindings: `document.getElementById/ querySelector(
       All)` (uses the M4 selector engine!), `createElement`, `createTextNode`,
       `appendChild/removeChild/insertBefore`, `textContent`, `innerHTML`
       (reparse via html crate — the parser is already hostile-input-safe).
       And `document.write`, with the input stream's insertion point,
       which M24.8's parser leaves to it. Done 2026-10-10
       (`docs/design/dom-scripting.md`): node objects made in a bootstrap
       of JavaScript over handles, one object a node, the host answering
       one `Call` at a time; the DOM's mutations with its checks and the
       reference browser's messages; live and static collections; the
       selectors, `:scope` among them; an HTML serializer and fragment
       parser in `html` for `innerHTML`, `outerHTML` and
       `insertAdjacentHTML`; scripts that scripts insert, run nested;
       `document.write` at the parser's insertion point, written
       scripts inline and external; the native work charged to the step
       budget, the DOM's data bounded, and detached nodes freed.
- [x] M25.2 Node properties: `parentNode/children/childNodes/firstChild/
       nextSibling`, `classList`, `setAttribute/getAttribute`, `style`
       object (set->restyle). Done 2026-10-10: and `dataset`, the
       reflected attributes pages read most, and listeners kept for
       M26 to call; `style` over the attribute, values kept as written
       (G50).
- [x] M25.3 Mutation -> engine invalidation: DOM writes trigger M13
       incremental restyle/layout (the whole incremental engine pays off
       here; benchmark it). Done 2026-10-10: a script's changes go
       through the journal to the next frame, held to a fresh engine's
       by the `dom_api` fuzz target; `benches/dom.rs` measures a table
       built, a class toggled and a cell edited by script. Its first
       finding, text shaped again at every pass, gave half of M35.8: a
       1,000-row table's layout from 1,135 ms to 68 ms
       (`docs/perf-budgets.md`).
- [x] M25.4 `window` v1: `location` (read + navigate), `navigator`
       (fingerprint-minimal: no lies beyond a fixed UA string policy —
       see D12), `screen`, `getComputedStyle`. Done 2026-10-10: a
       script's navigations with HTML's handling, one entry for a page
       that redirects by script; `navigator` and `screen` by D12, with
       `--compat-user-agent`; `getComputedStyle` over a copy of the
       cascade, serialized by `style::serialize` (G46 for what needs
       layout); `noscript` computing `inline` and making no box.
- [x] M25.5 Acceptance: a page that builds a table via JS then styles it
       via a class toggle renders correctly; DOM-mutation benchmark under
       frame budget. Done 2026-10-10, but for the budget: the table
       renders in the shell's window and its PDF as the reference
       browser would, and pages 119 to 122 match it exactly; the frame
       after a cell's text is edited is 4 ms at 100 rows, within the
       budget, but 46-58 ms at 1,000 rows, and a class toggle restyling
       every cell takes 20 ms at 100 rows and 105-116 ms at 1,000, where
       the reference browser's style and layout alone take 33 ms at
       1,000. What keeps them over is M35.9's (the box tree, the
       fragments, and now a table's cells) and M35.11's.

---

## M26 — Event loop, events, input  ·  `engine`  ·  Effort: L  ·  Depends: M25

- [x] M26.1 HTML event loop: task queue, microtask checkpoint, rendering
       steps (rAF callbacks -> style -> layout -> paint), per spec
       ordering.
       Done 2026-10-10: `Engine::run_tasks` and `next_task_at` over
       tasks kept per document, on a clock the engine is given (the
       shell's, a hand's in tests); the realm entered by `js::Task`, a
       microtask checkpoint after each task and after each listener of
       the engine's dispatches; `frame_at`'s rendering steps (`resize`,
       `scroll`, the animation events, the callbacks); the document's
       lifecycle events and a hidden page's throttling.
- [x] M26.2 Event dispatch: capture/bubble/target phases, listeners,
       `stopPropagation/preventDefault`, synthetic event creation from
       JS (`dispatchEvent`). Done 2026-10-10: the event classes,
       `AbortController`, listeners' options, the dispatch as a
       generator the realm steps, handlers as IDL and content
       attributes, the `error` event and `reportError`, activation
       hooks.
- [x] M26.3 User input: mouse (click/dblclick/mousedown/up/move),
       keyboard (keydown/up/keypress), focus chain (focus/blur, tab order
       v1), wheel, `change`/`input` on form controls. Done 2026-10-10:
       pointer and mouse events in the reference browser's order, clicks
       and their counts; focus, sequential navigation and the address
       field, the window's focus, `autofocus`; keys with their default
       actions, the scrolling keys and the wheel moved into the engine;
       editing with `beforeinput`, `input` and `change`.
- [x] M26.4 Now-dynamic pseudo-classes: `:hover`, `:active`, `:focus`
       (M4.7 debt paid). Done 2026-10-10: `dom`'s state flags journaled
       and restyled by where the selectors read them; `:focus-visible`,
       `:focus-within`, `:target`; `outline` and `cursor`.
- [x] M26.5 Timers: `setTimeout/setInterval` (clamped, background
       throttling policy), `Promise` + microtask ordering. Done
       2026-10-10: nesting clamped to 4ms past five, `MAX_TIMERS`, a
       hidden document's at most once a second; checked against the
       reference browser by M26.12's golden page.
- [x] M26.6 Link handling: `<a href>` click -> navigation; middle-click
       -> new-tab-less v1 (tabs are M37: queue a note). (M15 follows a
       click on a link from the shell, `docs/design/navigation.md`; this
       item makes the click an event a listener can cancel.) Done
       2026-10-10: a link followed as its click's activation behaviour,
       by the engine with scripts off; a middle click's notice; a
       `javascript:` URL's string result made the document.
- [x] M26.7 Form controls v1: what each control shows, a button's label,
       an `input`'s value or placeholder, a checkbox's and a radio's
       mark, a `select`'s chosen option and a `textarea`'s text (M10
       draws them as empty boxes); and how each is edited: focus,
       typing with a caret and a selection in text fields and
       textareas, checkboxes and radios toggled, an option chosen;
       each control's value, dirty flag and checkedness as HTML keeps
       them. Found at M24, on Google's page without scripts. Done
       2026-10-10: `dom`'s control records and the IDL; the boxes, marks
       and list boxes, sized by the reference browser's figures and
       stretching as its do; editing with a caret and a selection, the
       clipboard and an input method's commits; the select's list.
- [x] M26.8 Form submission (HTML 4.10.21): a submit button, or Enter in
       a text field (implicit submission), submits its form; the form
       data set built from its controls, encoded by `enctype`
       (`application/x-www-form-urlencoded`, `multipart/form-data`,
       `text/plain`) and sent by `method` to `action`, a GET as the
       URL's query and a POST as the request's body, through a
       navigation (net has had `Method::Post` and a request body since
       M14); `formaction`, `formmethod`, `formenctype` and
       `formtarget` on the button; constraint validation v1
       (`required`, `pattern`, `min`, `max`, `minlength`,
       `maxlength`), skipped under `novalidate`. Found at M24: no
       milestone held it. Done 2026-10-10: the entry list and the three
       encodings in `net`, POST navigations with their history and the
       resubmission page, implicit submission, reset; validation with
       `js::pattern_matches`, the `invalid` event and the form
       pseudo-classes. `formtarget` navigates this tab (M37).
- [x] M26.9 Acceptance: interactive todo-list page (add/remove/style
       entries) works end-to-end; and a search form, a text field and
       a button, typed into and submitted, its results page loaded.
       Done 2026-10-10: both through the shell's window (session
       tests), the search form with scripts on and off, by Enter and by
       its button; the to-do page in the real shell; pages 123-125 and
       a page of controls' boxes against the reference browser. T4.3 in
       `docs/perf-budgets.md`; the fuzz runs found a form's `:invalid`
       left stale, mended.

---

## M27 — fetch, SOP, CORS, cookies  ·  `net`/`js`  ·  Effort: XL  ·  Depends: M25, M14

- [x] M27.1 `fetch()` API: promises, Request/Response/Headers objects,
       streaming body v1 (full-buffer first), `FormData` basic.
       Done 2026-10-11 (`docs/design/fetch.md`): `Headers`, `Request`,
       `Response` and the `Body` mixin in the bootstrap; `Blob`,
       `File`, `FormData` and `URLSearchParams`; a script's request
       checked again by the engine (`scripts::fetch::request`),
       fetched on its pool (`Target::Fetch`) and answered as a task
       (`js::Task::Fetched`); aborts by signal; bodies whole (streams
       are G67); why a fetch failed said on the console only.
- [x] M27.2 URL same-origin computation; SOP enforcement matrix (document
       → script, DOM access, network reads vs writes).
       Done 2026-10-11: a document keeps its origin, opaque ones once;
       sites by the Public Suffix List (D20, the `psl` crate);
       `self.origin`, `isSecureContext`, `document.domain`; the matrix
       stated vector by vector in the design note, each enforced in
       `net` (tainting, the CORS check, `Response::exposed`, CORP) or
       closed by construction (no frames).
- [x] M27.3 CORS: preflight (OPTIONS), `Access-Control-*` handling, error
       events, credentialed vs bare requests (fetch-cors spec).
       Done 2026-10-11: the CORS check on every hop, the preflight and
       its cache (5 s by default, 7,200 at most), `Origin` and its
       tainting across redirects, exposed headers, the `crossorigin`
       attribute for scripts and stylesheets (an image's waits for
       canvas, M30), a script's errors unmuted by its response's type.
- [x] M27.4 Cookies v1: RFC6265bis parse/store/send, `HttpOnly`,
       `SameSite=Lax|Strict|None` (default Lax), `Secure`, jar per-origin
       in-memory (persistence in M28).
       Done 2026-10-11: `net::cookies`, RFC 6265bis-22's user agent
       (parsing, storage, the prefixes, the limits of 180 a domain and
       3,000 in all, retrieval, same-site by site); one jar for the
       engine, its clients sharing it; `document.cookie` and
       `navigator.cookieEnabled`; a `cookies` fuzz target.
- [x] M27.5 Mixed content: block active http subresources on https pages.
       (Stylesheets are blocked since M14, `docs/design/net.md`; this
       item covers the rest.)
       Done 2026-10-11: `fetch()` and XHR from an `https:` page to
       `http:` blocked on every hop, tested over TLS; a CORS-mode image
       is not upgraded but blocked (in `net`; no image asks so until
       M30).
- [x] M27.6 `XMLHttpRequest` (legacy, minimal but correct).
       Done 2026-10-11: on `fetch()`'s path, its states and events in
       the standard's order, the upload's, timeouts, aborts, the
       response types but `document` (G70), synchronous requests that
       block the page; `ProgressEvent`.
- [x] M27.7 Security tests: an adversarial test page attempting
       cross-origin reads must fail in every documented vector (this test
       page becomes a permanent regression artifact).
       Done 2026-10-11: `tests/security/cross-origin.html` makes 26
       reads of another site holding a secret and learns nothing, and
       by exactly the 11 CORS reads once that site allows it, as the
       reference browser does (`loader/security_tests.rs`). The
       web-platform tests of Fetch, XHR, `URLSearchParams` and `Blob`
       run under the real testharness.js, 1,124 of 1,469 subtests
       passing, each failure named; pages 126-127 match the reference
       browser; a page signs in by `fetch` through the shell's window
       and reads another origin by CORS with credentials (session
       test, and in the real shell). T4.3 and `benches/fetch.rs` in
       `docs/perf-budgets.md`.

---

## M28 — Storage v1  ·  `net`/`engine`  ·  Effort: M  ·  Depends: M27

- [x] M28.1 Profile/persistence layer (decision D10): on-disk layout,
       atomic writes, per-origin namespacing.
       Done 2026-10-11 (`docs/design/storage.md`): a leaf crate,
       `profile`, over `redb` 4.3.0: one file, `profile.redb`, in the
       platform's place or `--profile`'s; each origin's items keyed by
       its serialization and read as one range; every write one
       transaction, durable when it returns; a profile in use, of a
       newer schema, or damaged refused, `redb`'s own panics on damage
       caught; the engine writes what changed at most once a second,
       when dropped and when the window closes.
- [x] M28.2 `localStorage`/`sessionStorage` bindings.
       Done 2026-10-11: areas in the engine, local ones from the
       profile and written by the item, a tab's session ones in memory,
       a quota of 5,242,880 UTF-16 code units each; `Storage` with Web
       IDL's named properties, `QuotaExceededError`, `StorageEvent` and
       the `storage` event between the document shown and the one on
       its way; opaque origins, `file:` included, refused.
- [x] M28.3 Cookie persistence in the profile.
       Done 2026-10-11: the cookies with an expiry written as records
       of `net`'s encoding and restored at startup, held to the storage
       model's rules, the jar's orders and limits kept.
- [x] M28.4 Cache v0: in-memory subresource cache with TTL + `Cache-Control`
       basics (full conditional caching in M38).
       Done 2026-10-11: `net::cache`, RFC 9111's private cache for the
       `GET`s fetched whole, by site and URL with `Vary`'s variants,
       fresh by `max-age`, `Expires`, `Age`, `Date` and the 10%
       heuristic; Fetch's cache modes and `Request.cache`; unsafe
       methods invalidate; 64 MiB, least recently used first.
- [x] M28.5 Storage isolation tests (origin A can't read origin B, incl.
       after profile reload).
       Done 2026-10-11: `storage/isolation_tests.rs`, four origins in
       memory and on disk, before and after the profile is opened
       again; the cache kept apart by site. The web-platform tests of
       `webstorage`, 1,239 of 1,251 subtests passing; page 128 matches
       the reference browser; a page counts its visits across windows
       and in the real shell. `benches/storage.rs` and T4.3 in
       `docs/perf-budgets.md`.

---

## M29 — WebAssembly MVP  ·  `js`  ·  Effort: L  ·  Depends: M24

- [x] M29.1 WASM instantiation via the chosen engine's WASM support
       (quickjs-ng: none — D1 contingency: `wasmtime`/`wasmi` bridge, or
       this milestone forces the SpiderMonkey upgrade decision D1).
       Done 2026-10-11 (`docs/design/wasm.md`): the contingency, D21,
       `wasmi` 2.0, an interpreter in Rust, in `js` beside QuickJS-ng:
       one store a realm, made at its first module; its portable
       dispatch; modules validated whole and translated lazily; a
       module's call into a script's function stopped by `wasmi`'s
       resumable call and resumed by the bootstrap, the start function
       too, taken out of the module's bytes to be called so.
- [x] M29.2 `WebAssembly.Module/Instance/Memory` JS API surface.
       Done 2026-10-11: the namespace with `validate`, `compile`,
       `instantiate` and their streaming forms; `Module` and its
       reflection, `Instance`, `Memory`, `Table`, `Global`,
       `CompileError`, `LinkError`, `RuntimeError`; the interface's
       conversions, exported functions the same object wherever they
       come from; a memory's buffer a copy synced at the calls' edges
       (G79 to share it). The web-platform tests of `wasm/jsapi`, 879
       of 925 subtests passing, the rest proposals (G80) and shared
       memories (M31).
- [x] M29.3 Engine-crash isolation: trap = error, never engine death.
       Done 2026-10-11: traps `RuntimeError`s in the reference
       browser's words, a recursion too deep a `RangeError`; a module's
       work charged to the run's budget as fuel, a loop stopped as a
       script's is; the realm's memories and tables bounded to 256 MiB,
       instances to 1,000, calls nested to 64; a panic of `wasmi`'s
       caught, the realm's WebAssembly given up. The `wasm` fuzz
       target, `wasm-smith`'s modules and any bytes.
- [x] M29.4 Acceptance: a small WASM module (e.g., compiled Rust fn)
       round-trips numbers.
       Done 2026-10-11: `tests/wasm/numbers`, plain Rust built for
       `wasm32-unknown-unknown`, fetched and instantiated by a page in
       the engine and in the real shell: numbers in and out, a panic a
       trap, a call that never returns stopped and the page running
       on. Page 129 matches the reference browser. `benches/wasm.rs`
       and T4.3 in `docs/perf-budgets.md`.

---

## M30 — Canvas 2D  ·  `render`/`js`  ·  Effort: L  ·  Depends: M25

- [x] M30.1 Canvas 2D API: paths, fills/strokes (colors + gradients),
       text (through the `text` stack), images, transforms,
       `save/restore`, `clearRect/fillRect`.
       Done 2026-10-11 (`docs/design/canvas.md`): a crate of its own,
       `canvas`, below `engine`, drawing with `tiny-skia` 0.12 (D22)
       into a premultiplied bitmap; the whole 2D context of the HTML
       Standard but `filter`, its 74 members and `Path2D`,
       `CanvasGradient`, `CanvasPattern`, `ImageData`, `TextMetrics`
       and the geometry interfaces in the bootstrap, each call a
       `Call::Canvas` the host answers; text as the glyphs' outlines;
       `drawImage` from `img`, canvases and bitmaps, `crossorigin` and
       the origin-clean flag. `hsl()` and `hwb()` in `style` (G16).
- [x] M30.2 Pixel formats, `toDataURL` (PNG), `OffscreenCanvas` v0
       (no worker transfer until M31).
       Done 2026-10-11: `getImageData`, `putImageData` and
       `createImageData` in 8-bit sRGB; `toDataURL` and `toBlob` in
       PNG through `png`'s encoder; `OffscreenCanvas` with its context
       and `convertToBlob`, `ImageBitmap` and `createImageBitmap` from
       every source. Formats past 8 bits and colour spaces past sRGB:
       G81.
- [x] M30.3 Rasterization shares the software/wgpu backend split (M19);
       canvas-in-composited-layer.
       Done 2026-10-11: `Replaced::Canvas` with scripts on; its image
       named by the node and drawn at its bitmap's generation, a frame
       wanted at a change and nothing laid out; every canvas a layer
       (`LayerReason::Canvas`); the GPU backend writing a new
       generation into the canvas's texture in place. Drawing stays on
       the processor (G81 for the GPU).
- [x] M30.4 Acceptance: a chart + a particle demo render correctly at
       60fps.
       Done 2026-10-11, the rate in part: a chart and 2,000 particles
       drawn correctly in the engine and the real shell, pages 130 and
       131 matching the reference browser within an edge's tolerance;
       the chart from its load to its first frame in 32 ms; the
       particles 26.9 ms a frame on the GPU backend and 31.3 on the
       software one (37 and 32 a second, against 116 and 120 ms as
       elements), sixty a second up to 1,000 and 700. The rest, the
       calls and tiny-skia's fills, G81. The web-platform tests of
       `html/canvas` (2,180), the `canvas` fuzz target,
       `benches/canvas.rs` and T4.3 in `docs/perf-budgets.md`.

---

## M31 — Web Workers v1  ·  `engine`  ·  Effort: L  ·  Depends: M25, M28

- [x] M31.1 Dedicated workers: dedicated-thread JS realms, `postMessage`
       + structured clone, `onmessage`.
       Done 2026-10-11 (`docs/design/workers.md`): each worker a thread
       of its own making its realm there (`RealmKind::DedicatedWorker`,
       one bootstrap putting on its global only what Web IDL exposes to
       a dedicated worker); the structured clone in the bootstrap, in
       the reference browser's order and words, crossing realms as a
       string; `structuredClone`, `MessageEvent`, `window.postMessage`
       to the window itself; `MessageChannel` and `MessagePort` across
       realms through one router a document and its workers share.
- [x] M31.2 Worker script fetch (SOP applies), termination semantics,
       error propagation.
       Done 2026-10-11: the script fetched as a worker's (destination
       `worker`, same-origin mode, `data:` taken), another origin a
       `SecurityError`; `close()` ending the task, `terminate()` the
       stop flag and nothing more heard; an uncaught error at the
       worker's global, then its `Worker` object, then the window, in
       the reference browser's words; a worker's scope: timers, fetch
       and XHR on threads of its own, `importScripts`, `location`,
       `navigator`, canvases, WebAssembly and nested workers.
- [x] M31.3 Thread policy: workers are OS threads now; process isolation
       happens in M34 (document the migration seam).
       Done 2026-10-11: every crossing a `WorkerMessage` on a channel
       and a wake, the data already strings, the seam M34 turns into
       its IPC; a document's workers bounded (16 live, 8 deep), its
       messages (256 MiB, 512 MiB waiting) and ports (65,536).
- [x] M31.4 `OffscreenCanvas` transfer + render-from-worker v1 (if wgpu
       path exists; else software-surface handoff).
       Done 2026-10-11, the software-surface handoff:
       `transferControlToOffscreen()` and placeholders; an
       `OffscreenCanvas` transferred to a worker, its frames committed
       after each of the worker's tasks and shown at the next frame;
       `requestAnimationFrame` in a worker; golden page 132 matching
       the reference browser.
- [x] M31.5 Acceptance: worker-driven Mandelbrot page stays responsive.
       Done 2026-10-11: `tests/demos/mandelbrot.html`, the set
       computed by four workers in bands sent back in transferred
       buffers while the page's own square turns: in
       `benches/workers.rs` every frame 16.7 ms after the last while
       they compute (the set in 463 ms), where on the page's own
       thread frames come 100 ms apart (1,548 ms); in the real shell
       the set in 515 ms over 30 frames, once the shell drew a wanted
       frame no sooner than a frame's budget after the last (it drew
       270 a second); the same set, pixel for pixel, as the page's own
       thread computes (`tests/demos.rs`). A worker's start 25.9 ms, a
       message's round trip 0.17 ms, 4 MB there and back 89 ms:
       `docs/perf-budgets.md`, with T4.3.

---

## M32 — SVG v1  ·  new `svg` crate (below `css`, above `dom`)  ·  Effort: XL  ·  Depends: M23, M9

*(corrected: the `svg` crate is below `layout`, over `canvas`, `style`,
`text` and `dom`: it draws through the canvas crate and reads the
cascade's computed styles, and layout reads its `viewBox` grammar.)*

- [x] M32.1 SVG-as-image (M23.4 completion): static shapes (rect, circle,
       ellipse, line, polyline, polygon, path), fill/stroke, gradients,
       transforms, `viewBox`, text v1.
       Done 2026-10-13: the `svg` crate (D23): microsyntaxes, a render
       tree of groups, shapes and text runs from a document and its
       computed styles, drawn through `canvas` (which gained a
       gradient's spread and transform and a clip of a union);
       gradients with `href` templates, `use` and `symbol`, nested
       viewports, `clipPath`, `switch`; text v1 in the engine's face.
       An XML parser in `html` (entities bounded, no recovery, libxml2's
       words). SVG images in `img`, backgrounds by CSS Images 3's
       default sizing, markers, border images, print and `drawImage`,
       drawn at the size they land on; SVG documents with their
       scripts; golden pages 133 to 138 the reference browser's.
- [x] M32.2 Inline `<svg>` in HTML: layout integration (replaced-element
       sizing), CSS styling of SVG presentation attributes.
       Done 2026-10-13: namespaces in the DOM, foreign content in the
       tree builder (html5lib's tests of it), `@namespace` and
       namespace selectors, the user agent sheet split; the SVG
       properties and presentation attributes as hints of the author's
       level; an outer `<svg>` a replaced box sized as the reference
       browser sizes it, drawn again without a layout when only its
       content changes, hit to its shapes; `createElementNS` and SVG's
       interfaces, `getBBox()` and the geometry questions.
- [x] M32.3 SMIL: explicitly rejected (chromium has it; cost/benefit
       documented — revisit only at T4).
       Done 2026-10-13: rejected in `docs/design/svg.md` section 2, its
       interfaces absent, its elements drawing nothing; the web-platform
       tests that need it left out.
- [x] M32.4 Acceptance: an icon set + a statistical chart render at all
       DPIs.
       Done 2026-10-13: the engine and the shell draw at a display's
       scale (`devicePixelRatio`, the `resolution` feature, the pointer
       in CSS pixels); `tests/demos/svg-icons.html` (thirty icons,
       stroked and filled, inline and as images, at 16, 24 and 48
       pixels) and `tests/demos/svg-chart.html` (a chart as d3 writes
       one) drawn at ratios 1.25, 1.5, 2 and 3 the same pixels as the
       pages drawn that many times larger at 1 (`tests/demos.rs`); in
       the real shell at 125% the same as software on the GPU backend,
       once its scrolled layer was kept whole at the scale and an svg's
       drawing snapped to device pixels. `benches/svg.rs` and T4.3 in
       `docs/perf-budgets.md`.

---

## M33 — Security hardening sweep  ·  all crates  ·  Effort: XL  ·  Depends: M27

- [x] M33.1 CSP: fetch directives (`default-src`, `script-src`,
       `style-src`, `img-src`, `frame-src`, `connect-src`, ...),
       report-only mode, violation events, `nonce`/`hash` sources.
       Done 2026-10-13 (`docs/design/hardening.md`): every document's
       policies from fields and `<meta>`, enforced and report-only
       (`net::csp`, 64 at most, failing closed past them); the fetch
       directives for every destination with their fallbacks; inline
       scripts, styles, handlers and `javascript:` URLs by
       `'unsafe-inline'`, nonces (hidden from selectors under a header
       policy), hashes with `'unsafe-hashes'`, `'strict-dynamic'`;
       `eval`, `Function` and string timers by `'unsafe-eval'`,
       WebAssembly by `'wasm-unsafe-eval'`; `base-uri`, `form-action`,
       `frame-ancestors`, `sandbox`, `upgrade-insecure-requests`;
       violations as `securitypolicyviolation` events, console lines and
       `report-uri` reports; workers and frames under their own (steps
       6 to 8).
- [x] M33.2 Frame isolation: `X-Frame-Options`, `frame-ancestors`,
       iframe `sandbox` attribute (all flags), `srcdoc` (M24's raw-text
       debt: iframes parse nested documents through the same pipeline).
       Done 2026-10-13: `iframe` as a replaced box of 300 by 150 with
       its inset border, its frame an engine of its own under its
       parent's (D24), drawn into it as a canvas is, with `src`,
       `srcdoc` and `about:blank`, its parent's load waiting for it,
       100 frames a tab and 16 deep; input, focus, scrolling, scale and
       printing through it; `WindowProxy`, `postMessage`, names and
       targets, navigating frames; the sandbox's flags as the reference
       browser has them, CSP's `sandbox`, `X-Frame-Options` and
       `frame-ancestors`; what a frame keeps kept apart by the
       top-level site: its cookies' same-site context, partitioned
       cookies (CHIPS), storage, the cache, the pools and TLS sessions
       (D25). Every frame is cross-origin to every other until M34
       (G90) (steps 1 to 5).
- [x] M33.3 `Referrer-Policy`, HSTS (max-age/includeSubDomains, preload
       list shipped read-only), `Upgrade-Insecure-Requests`.
       Done 2026-10-13: referrers by every policy, from the field,
       `<meta>`, `referrerpolicy` and the defaults (step 9); HSTS kept
       in the profile, 10,000 hosts and a year each at most, with
       `includeSubDomains`; the preload list read from
       `crates/net/data/hsts_preload.txt` (D26), the reference
       browser's 95,136 hosts as of 2026-10-13, read once at the first
       lookup (12.8ms, on a fetch thread); `Upgrade-Insecure-Requests`
       sent on navigations; a form
       from a secure page to `http:` held on a warning page (step 10).
- [x] M33.4 Private Network Access: block public->local requests
       (pre-flight posture v1: block outright). Begun at M14 (D19):
       public→local and local→loopback requests are refused outright
       from then on; this item adds Local Network Access's permission
       prompt.
       Done 2026-10-13: a secure page's request across spaces waits for
       the user's answer on a bar under the toolbar (60 seconds at
       most), kept in the profile for the site; an insecure page's is
       refused at once; a frame asks as its top-level site when its
       origin or its element's `allow` lets it, a worker as its
       creator; `fetch`'s `targetAddressSpace` (step 11).
- [x] M33.5 Memory-safety audit pass: `unsafe` inventory across the
       workspace (target: unsafe exists only in FFI crates, each block
       has a written safety argument — policy lives in architecture.md).
       Done 2026-10-13: `#![forbid(unsafe_code)]` in every crate, test,
       bench, example and fuzz target but the shell, whose platform
       module alone writes it, four blocks each argued; a test and CI
       hold it (T3.2); the third-party inventory (261 of 379 locked
       packages write some) is `docs/security.md`'s, its example
       `unsafe_inventory` (step 13). Besides: the profile encrypted at
       rest, AES-256-GCM under a key DPAPI wraps on Windows (D27, step
       12).
- [x] M33.6 Parser fuzzing graduation (T2): continuous fuzzing, corpus
       committed, OSS-Fuzz application (Rust targets).
       Done 2026-10-13: `csp` made whole, `referrer`, `hsts` and
       `frames` new, `dom_api` making frames: 29 targets; each one's
       corpus minimized into `fuzz/seeds/` and committed (50,653 files,
       14.6 MB);
       CI fuzzes every target nightly from the seeds. The OSS-Fuzz
       application waits for the repository to be public (G99) (step
       14).
- [x] M33.7 Threat-model doc `docs/security.md`: assets, boundaries,
       trust levels; updated per milestone from here on.
       Done 2026-10-13: assets, adversaries, trust levels, each
       boundary and what holds it, the unsafe code, the fuzzing, the
       adversarial site, the limits (133 constants) and the known gaps
       (step 18).
- [x] M33.8 Adversarial test-site v2: the M27.7 page + CSP violations +
       cookie exfil attempts, all must fail closed.

---
       Done 2026-10-13: four pages beside M27.7's, 56 attacks on frames,
       CSP, cookies and storage and the network, each failing with the
       defences on and succeeding with its defence taken away (but the
       nine that reach across frames, G90); they found a parsing
       document's form sent as a GET, an iframe deaf to its frame's
       later documents and a frame's fragment fetched again, all mended
       (step 17).

## M34 — Multi-process architecture  ·  `shell`/`engine`  ·  Effort: XR  ·  Depends: M33, M31

The site-isolation milestone — the architecture.md crate seams become
process seams.

- [x] M34.1 Process model: browser process (chrome, net, profile,
       policy) + renderer processes (documents/frames); process-per-site-
       instance v1 (not per-tab — lightweight goal: process count capped,
       LRU eviction).
       Done 2026-10-15 (`docs/design/processes.md`, D28 to D33): the
       browser keeps the window, the network, the jar, the storage, the
       cache, the profile, the permissions and the frames' tree; each
       site's documents are engines in a renderer process locked to the
       site at its first document; a navigation whose response is of
       another site is handed over at its head to that site's renderer;
       the history in segments, one a run of a site's entries; frames of
       another site in their site's renderer, drawn in their parent's
       hole and composited by the browser, their messages, loads and
       input through it; at most 16 renderers a tab, the least recently
       shown let go first, and a spare.
- [x] M34.2 IPC design: message-passing over the existing internal
       boundaries; capability-scoped handles (a renderer gets exactly the
       interfaces it needs — no god-channel); schema versioned from day
       one.
       Done 2026-10-15: `engine::ipc`, an own codec with versioned
       messages (`IPC_VERSION`), frames of at most 16 MiB read as their
       bytes come, a hello in 10 seconds; the browser's services (the
       network, the storage, the frames) answer each message on its
       renderer's reader thread, checked against the renderer's lock
       and the frames granted it, a renderer that sends what it may not
       killed. Fuzzed by `ipc_decode`, its seeds partly a session's
       traffic.
- [x] M34.3 Renderer sandbox per-OS (decision D2): Windows job objects +
       restricted token v1; document the macOS/Linux equivalents
       (sandbox-exec/seccomp) for portability.
       Done 2026-10-15: on Windows a restricted token of the browser's
       (no privilege but traversal, groups deny-only but Users, Everyone
       and the logon session's, Users, Everyone and RESTRICTED
       restricting), low integrity, a job of one process, 4 GiB and the
       desktop's state closed, three pipes and a crash channel
       inherited; probes inside a renderer for each refusal.
       `docs/security.md` says what macOS and Linux need (G113).
- [x] M34.4 Crash isolation: renderer death = sad-tab + respawn, browser
       process survives; crash reporting local-only (minidump written,
       user chooses to share — nothing phones home).
       Done 2026-10-15: a renderer gone leaves the browser's own page
       saying so, in the tab or in a frame's hole, its parent's load not
       held, until a reload or a navigation brings it back in a new
       renderer; on Windows the browser writes a minidump of a renderer
       that crashed by an exception or a panic, beside the profile, the
       newest eight kept, nothing sent.
- [x] M34.5 The `Engine` type becomes a session proxy in the browser
       process; the render pipeline state lives in the renderer.
       Done 2026-10-15: the session drives a `View`, an `Engine` in one
       process or a `RemoteTab` whose answers are what its renderers
       last reported; a view's frames go to the browser as the rows
       that changed (shared surfaces are G125).
- [x] M34.6 Migration plan executed incrementally: single-process remains
       a build feature (`--features single-process`) for debugging and
       constrained machines — tested in CI both ways.
       Done 2026-10-15: many processes by default, `--features
       single-process` the one-process browser, both linted and tested
       by the gate and CI.
- [x] M34.7 Acceptance: kill -9 a renderer mid-animation; the tab shows a
       crash placeholder and recovers; a renderer compromise cannot read
       another site's cookies (test via the adversarial suite).
       Done 2026-10-15: a renderer process killed in an animation leaves
       the page saying so and a reload brings it back in a new one
       (`--check-processes kill`); the adversarial site's pages run
       again in a tab of renderers with the same outcomes, and a
       renderer speaking the protocol itself is refused 21 requests,
       killed for each; it found requests of no origin or in a
       navigation's mode reading another site's HTML, fixed. The cap
       measured found the fallback fonts read into each renderer, fixed
       (120 MB of its own to 5 MB). T4.3 and the fuzz runs: in
       `docs/perf-budgets.md` and the notes.

---

## M35 — Performance v1  ·  all  ·  Effort: XL  ·  Depends: M13, M19, M25

- [x] M35.1 Benchmarks committed: Speedometer-style interaction bench
       (subset), page-load bench on 20 saved pages, scroll/animation
       jank bench, memory footprints per page class. All recorded per
       milestone from now on (T4 track formalized).
       Done 2026-10-16 (`docs/design/performance.md`): `benches/pages.rs`,
       nineteen pages of the web's classes written for it and
       `about:mirel`, each to its first frame by stage, a maintainer's
       own from `MIREL_PAGES`; `benches/interaction.rs`, TodoMVC in
       plain DOM, a hundred items added, completed and deleted;
       `benches/jank.rs`, ten seconds scrolled while three animations
       run; `--check-processes memory`, each page in a renderer of its
       own. Every benchmark has a quick mode CI runs on each push (T4.2).
- [x] M35.2 Style: rule hash bucketing (rightmost compound), style
       sharing cache (sibling style reuse), state-bounded invalidation.
       At M26 the user agent sheet's 73 rules, 13 more for controls,
       `:any-link` and `:focus-visible`, are each tried on every
       element restyled: T4.3's restyles 9-16% slower.
       Done 2026-10-16: selectors in buckets by their subject's ID,
       class or tag; an ancestor filter of 4,096 bits for each parent;
       the places a selector failed at kept for the matcher's life; base
       styles kept by what they are made of, so that cousins share; an
       animation of composited longhands alone set on the base style.
       The 1,000-row table's class toggled, 33.0 to 16.8 ms of style.
- [x] M35.3 Layout: parallel block layout (rayon subtrees where
       independent — the DAG shape from architecture.md pays off here).
       Partly done 2026-10-16: a flex container's items, a grid's items
       and a table's cells laid out on a pool of eight threads from 32 of
       them; a block's children stay in order (G128). Eight threads lay
       the flex grid of 1,000 cards out 2.2 times faster (G134).
- [ ] M35.4 Paint/raster: parallel raster tiles, display-list retention.
       Not done: parallel raster was built and measured, then taken out,
       and the display list kept was measured not to pay (G132, G133).
- [x] M35.5 Memory: shared string/data arenas per pipeline stage;
       measure + cap the layer cache (M19.6) and the back-forward cache
       (M15, six documents for now); idle renderer memory trim.
       Done 2026-10-16: `Engine::memory`, what a document holds by
       part; the back-forward cache bounded at 256 MB as well as six
       documents, a document put away letting go of its decoded images;
       a renderer whose views are all hidden for 30 s trims; the layer
       cache's eviction without formatting; a renderer of one page of the
       twenty holds 27.6 MB of its own (30.6 before). The arenas are the
       shared styles and fragments; interning names is G129.
- [x] M35.6 Startup: cold start < 300ms to a blank tab on a mid laptop
       (measure; lazy-init everything non-critical).
       Done 2026-10-16: `--startup-trace`, the page frame of the blank
       tab at 94 ms on this machine (114 before), `STARTUP_BUDGET` 300 ms;
       the system's fonts scanned once a process, from `main`, a
       renderer reading the browser's font files rather than scanning;
       the profile read aside; the spare renderer after the first frame.
- [x] M35.7 Acceptance: numeric budgets published in
       `docs/perf-budgets.md`, regressions block milestone exit (T4).
       Done 2026-10-16: the budgets table in `docs/perf-budgets.md`;
       T4.3 against the base found two regressions of the milestone's
       own, fixed (step 15), and three rows past 10%, written as
       exceptions with their items (G139 to G141).
- [x] M35.8 Text measurement off layout's hot path: each font's
       shaping face kept rather than rebuilt per call, and a cache of
       word measures in layout (measured at M13: about 25µs a word,
       8µs of it the face, most of a 1,000-paragraph page's 700ms
       layout). The cache landed at M25, in `text::FontCollection`
       (`MAX_MEASURES` widths by size and text), when a table built by
       script spent a second a frame shaping its words again; the face
       kept is still to do.
       Done 2026-10-16: a font's shaping face and plans kept
       (`self_cell`, no `unsafe` of ours), a word measured afresh 14.6
       to 2.2 us; the measures in sixteen shards.
- [x] M35.9 Layout's work in proportion to the page on every pass
       (measured at M13): the box tree, rebuilt each pass and growing
       faster than the page (1.1ms at 1,000 paragraphs, 80ms at
       16,000), and the fragments, every one copied into each new
       layout since fragments hold absolute coordinates and copies of
       their styles (58ms of a 90ms pass at 10,000 paragraphs). A box
       tree updated in place, and fragments positioned relative to
       their parent that refer to their styles, so that a pass copies
       only what it laid out and a paint-only change only repaints.
       And a table's cells kept by the layout cache, which lays every
       cell out again with its table: at M25 a cell's text edited in a
       table of 1,000 rows cost 32 ms of cells measured and laid out,
       17 ms of box tree and 12 ms of fragments copied, a 46-58 ms
       frame.
       And the box tree and the layout made without recursion: a page
       nested to the parser's cap needs some 3.6 MiB of stack in
       release, 17 in a debug build and more under the address
       sanitizer, which overflowed Windows' 1 MiB main thread at M25; the
       shell's main thread has 32 MiB since (`engine::STACK_SIZE`).
       Done 2026-10-16 but the recursion (G127): `Arc<ComputedStyle>`
       from the cascade to the fragments; fragments relative to their
       parent, their children shared with the cache; a change that only
       repaints lays nothing out; items, cells and content widths kept by
       the cache; the box tree kept between passes. A paragraph appended
       to 1,000, 12.1 to 1.44 ms a frame; a card's title in a flex grid
       of 1,000, 190 to 6.9 ms; a cell's text in a 1,000-row table, 41.4
       to 19.5 ms, past the budget still (G142).
- [ ] M35.10 Compositing v2 (found at M19, `docs/design/compositing.md`
       section 2): the document's tiles drawn opaque over the canvas
       colour, so that a frame without them draws the page through at
       a whole raster's cost and composites them as copies, to the
       same pixels; a layer tree beside the tiles, so that a moving
       layer inside the document composites over them rather than
       drawing them again; raster at the device transform for a layer
       that does not animate, and a layer's raster scale kept through
       an animation.
       Not done (G130, G131): measured, a turned card's frame 1.9 ms and
       a moved card's 0.3 ms leave nothing to win that pays for its risk.
- [x] M35.11 A restyle's cost an element and a whole viewport's raster
       (measured at M25, `benches/dom.rs`): a class toggled on a table
       restyles its elements at 7-8 us each, more than the whole
       cascade's 6, and rasters the viewport again in software in about
       10 ms; a 100-row table's toggle is a 20 ms frame.
       Done 2026-10-16 with M35.2: the 1,000-row table's toggle 80.5 to
       47.3 ms a frame, past the budget still (G142); the viewport's
       raster on the software backend as it was.
- [x] M35.12 A realm's bindings loaded compiled: every realm compiles
       the DOM's bootstrap, 3,300 lines of JavaScript, 4.5 ms of the
       5 ms a realm now takes to make (0.12 ms before M25); 9,158 lines
       and 15.6 ms at M27, whose `fetch`, XHR and bodies added 5 ms.
       QuickJS writes and reads compiled code, but `rquickjs` reads it
       only through an `unsafe` function, and `js` writes no `unsafe`:
       a reviewed exception, or a safe reader, first.
       Done 2026-10-16: the bootstrap a module compiled once a process
       and its bytecode read by every realm, the one reviewed `unsafe`
       (`docs/security.md`); a realm in 5.3 ms (30.6 before).
---

## M36 — DevTools v0 + remaining storage  ·  new `devtools` crate  ·  Effort: XL  ·  Depends: M25, M34

- [x] M36.1 Console: log/warn/error objects, network + JS errors.
       Done 2026-10-21 (`docs/design/devtools.md`): a panel docked under
       the page (F12, Ctrl+Shift+I), the browser's own `devtools:` page
       drawn by the engine, in a sandboxed renderer of its own
       (`Lock::DevTools`) in many processes; its protocol is the
       `devtools` crate's JSON (D11: our own). Entries are records with
       their source, time, place, stack and each argument's preview
       (objects to three levels, no getter run); every Console Standard
       method; uncaught errors with their stacks; failed loads; an
       expression evaluated in the page, `$0` the node selected.
- [x] M36.2 DOM inspector: live tree, style inspection (matched rules +
       computed), attribute editing.
       Done 2026-10-21: the tree, read again when the document changes;
       the rules that matched (`Recascader::matched_rules`), their
       sheets, selectors, conditions and overridden declarations; the
       computed values; attributes and the style attribute edited; the
       node highlighted and picked in the page; a node in the console
       revealed in the tree.
- [x] M36.3 Network panel: request log, headers, timing, body preview.
       Done 2026-10-21: the client's observer (`net::observe`) tells the
       tab's log each hop's final request, redirect, head, body and end;
       the log keeps 1,000 requests and 1 MiB of each body, an opaque
       response's hidden.
- [x] M36.4 Storage UI + IndexedDB implementation (via D10 engine):
       `indexedDB.open/getAll/put/delete` + object stores + indexes,
       spec transactions v1.
       Done 2026-10-21: IndexedDB 3.0's API in windows (not workers,
       G149), keys encoded to sort as they order, the store held in
       memory and written to the profile (`SCHEMA` 3) at its flush; the
       storage panel lists and deletes `localStorage`,
       `sessionStorage`, cookies and databases, every site's usage, and
       clears a site; `navigator.storage.estimate()`.
- [x] M36.5 Acceptance: debug the todo-list demo entirely in-engine.
       Done 2026-10-21: `tests/demos/todo-idb.html`, the to-do list kept
       in IndexedDB with two bugs of its own, debugged through the
       panel's own controls in a session test: the error in the
       console, the entry revealed and its rules read and its style
       edited, the seed's request in the network log, the records in the
       storage panel.

---

## M37 — Browser chrome v1  ·  `shell`  ·  Effort: XL  ·  Depends: M15, M34

- [x] M37.1 Tab system: multiple renderers, tab strip UI (in-engine
       drawing — D9), per-tab history, crash placeholders.
       Done 2026-10-21 (`docs/design/chrome.md`): a strip drawn by the
       engine above the toolbar, each tab its own view and history, the
       tabs of a window in one context (its jar, cache, storage and
       downloads); the keys and the mouse of the reference browser; a
       hidden tab's renderers let go past 48 across them, its page
       loaded again when shown; tabs a page opens (`window.open`,
       `_blank`) with the user's activation; a stopped renderer's page
       with "Try again".
- [x] M37.2 Downloads: download manager, progress, open-folder,
       `Content-Disposition` handling, safe default paths. (Since M15 a
       response that would be a download leaves the page shown, with a
       notice, `docs/design/navigation.md`.)
       Done 2026-10-21: `Content-Disposition` read (RFC 6266 and 8187),
       a name made safe, saved under a partial name in the user's
       folder with the mark of the web, a file that runs code held until
       kept; saved by the network service as it streams in many
       processes; `about:downloads` (Ctrl+J) lists, cancels, keeps,
       opens and shows them.
- [x] M37.3 Settings: startup page, search-engine selection, JS/CSP
       toggles (no-scripts mode), dark mode, engine feature flags,
       languages (`Accept-Language`, fixed at `en-US,en;q=0.9` since
       M14).
       Done 2026-10-21: `about:settings`, kept in the profile (`SCHEMA`
       4): the start page and new tabs' page, the search engine the
       address field searches with, scripts, light or dark, the
       languages (`Accept-Language`, `navigator.languages`), third-party
       cookies (G93), the downloads folder, the GPU, and the session
       restored. A CSP toggle is not offered: it would remove a defence
       a page asked for.
- [x] M37.4 Error/network pages polish; `about:` pages (`about:mirel`
       = engine demo gallery — the M1 demo document graduates here).
       Done 2026-10-21: the made pages in light and dark with "Try
       again" where a retry may help; `about:mirel` links the engine's
       demonstrations, each under `about:mirel/<name>` with its scripts
       and images; `about:version`.
- [x] M37.5 Profile system: multi-profile v1 (per-profile cookie/storage
       jars).
       Done 2026-10-21: several windows, those of a profile sharing its
       context; Ctrl+N, Ctrl+Shift+N for a private window held in memory;
       `about:profiles` and `--profile-name`, the profiles folders beside
       the default's.
- [ ] M37.6 Acceptance: daily-driving dogfood sessions begin (T1 gate:
       the developer uses it for 30 minutes of real browsing weekly and
       files the failures).
       Ready 2026-10-21: a manual dogfood checklist and a session test of a day's
       browsing on local servers; the first session is the
       maintainer's, and ticks this.

---

## M38 — HTTP/2 + real cache  ·  `net`  ·  Effort: L  ·  Depends: M27

- [x] M38.1 HTTP/2: streams/priorities/flow-control, HPACK, connection
       coalescing (rustls ALPN).
       Done 2026-10-22 (`docs/design/http.md`): HPACK and frames, a
       connection's thread driving a session without a socket, streams
       up to 100 at once with flow control both ways, retries of what a
       connection that ended did not process, RFC 9218 priorities by
       destination; the connections a profile's tabs share, coalesced
       when the certificate covers the host and the address is among
       its own; the protocol in the network log.
- [x] M38.2 Cache: `Cache-Control` (max-age, no-store, no-cache,
       immutable), conditional requests (`ETag`/`If-None-Match`,
       `Last-Modified`), `Vary`, 304 handling, disk-backed via profile.
       Done 2026-10-22: revalidation with validators, a `304` freshening
       what is stored, the request's own directives, `must-revalidate`
       and `immutable`, documents through the cache, a reload asking
       again and Ctrl+Shift+R bypassing it, a traversal taking what is
       stored; kept sealed in the profile (`SCHEMA` 5), 64 MiB of bodies
       in memory and 256 MiB in the profile, each body read at its first
       use.
- [x] M38.3 Preload/scanner: speculative subresource discovery during
       HTML tokenization (the architecture doc predicted this — the
       tokenizer emits resource hints as it sees tags).
       Done 2026-10-22: a second tokenizer reads the text ahead of the
       parser, past a script that blocks it; its hints preloaded as the
       page's own requests would be made, held to its policies, and
       taken by them; `<link rel=preload>`, and the console's word for
       one nothing took.
- [x] M38.4 Acceptance: cached repeat-load of a 20-resource page makes
       zero network requests; HTTP/2 multiplexing verified against a
       test server.
       Done 2026-10-22: the page of twenty asks for none from another tab
       of its profile, nor after the profile is opened again; over
       HTTP/2, one connection and fifteen streams or more at once. The
       `http` bench: twenty resources held back 40 ms, 215.6 ms over
       HTTP/1.1 and 98.2 ms over HTTP/2; a blocked page, 348.9 ms
       without the scanner and 129.1 ms with it.

---

## M39 -- Service workers + Cache API  |  `engine`, `net`, `profile`  |  Effort: XL  |  Depends: M31, M34, M36

The gate (T3 usage demand) opened at the maintainer's word, 2026-10-22
(`docs/design/service-workers.md`).

- [x] M39.1 The Cache API: `CacheStorage` and `Cache` in windows and
       workers, by storage key, kept in the profile, within a quota,
       in `estimate()` and the DevTools storage panel.
       Done 2026-10-22: the standard's query and batches, sealed in the
       profile (`SCHEMA` 6), bodies read when matched, 512 MiB a key
       with an opaque response counted as 7 MiB, in secure contexts'
       windows, dedicated workers and service workers alone, a
       renderer's through the browser's storage service.
- [x] M39.2 Registration and lifecycle: `navigator.serviceWorker`, the
       standard's jobs (register, update, unregister), install and
       activate with `waitUntil`, `skipWaiting`, updates byte for byte
       and a day apart, registrations kept in the profile.
       Done 2026-10-22: the registry a state machine whose effects a
       driver thread of the context's does; Start Register's and the
       script's checks in the reference browser's words; a registration
       and its active version's scripts kept in the profile.
- [x] M39.3 The service worker: `ServiceWorkerGlobalScope` in a thread
       of a renderer of its site (D35), its events and lifetime,
       `Clients`, `postMessage` both ways, `claim`.
       Done 2026-10-22: a version a thread of a worker renderer of its
       site, started for an event and stopped after 30 s idle or an
       event past 5 minutes, 32 running at most; in one process a
       thread of its own; clients by ids of a UUID's form, controllers,
       `controllerchange`.
- [x] M39.4 Fetch interception: navigations by scope and the requests
       of controlled clients given to the worker as `FetchEvent`s,
       `respondWith` and the fallback to the network.
       Done 2026-10-22: requests carry their client and navigations
       their reserved client; Handle Fetch in the engine's network and
       the browser's network service, a version's response checked as
       the standard checks it, its redirects followed through it; Soft
       Update a day on.
- [x] M39.5 Acceptance: a site whose worker kept its pages opens with
       its server stopped, in another tab and after the profile is
       opened again; WPT's `service-workers` subset; a bench.
       Done 2026-10-22: the site whole from its worker, the server
       asked for nothing, in another tab and after the profile is
       opened again; its changed worker installs, waits and takes over
       on `skipWaiting`. WPT's directory is not run (G190); probes of
       the reference browser stand in. The `service_workers` bench: a
       page of twenty resources held back 10 ms, 56.3 ms with no
       worker, 58.8 ms through one passing each request on, 11.8 ms
       through one answering from its cache; a worker's start 40.7 ms.

---

## M40 -- Audio, video and Web Audio  |  `engine`, `media`, `audio`, `net`, `shell`  |  Effort: XL  |  Depends: M24, M27, M30, M34, M37

The gate opened at the maintainer's word, 2026-10-23
(`docs/design/audio-video.md`). The codecs (D36): Opus, Vorbis, FLAC,
MP3, PCM and AV1 in WebM, MP4, Ogg and WAV, through `symphonia`,
`opus-decoder` and `rav1d`; H.264 and AAC left out, as Chromium's
open-source build leaves them; VP8 and VP9 on the G list.

- [x] M40.1 Media decoding: a `media` crate demuxing the containers and
       decoding sound to samples and AV1 to RGBA pictures, seeking,
       resampling; decoding in the renderer, sound out of the browser
       (D37).
       Done 2026-10-23: `symphonia`'s readers helped where they fall
       short (MP4's `av1C` and `dOps`, Matroska's backward seeks, Ogg
       Opus's pre-skip, keyframes read from AV1's frame headers);
       `rav1d` vendored with an upstream fix and three of ours, one
       thread, a panic in it aborting the renderer; `media`'s `av1`
       module the second exception to the workspace's `unsafe` rule,
       12 blocks. One mixer a process, its sink the browser's output
       (WASAPI, 48 kHz stereo, the system converting) or the clock.
- [x] M40.2 Web Audio: an `audio` crate with the graph, the render
       quantum, the mixing rules, `AudioParam` automation and the
       nodes but `AudioWorklet`'s; `AudioContext` heard through the
       browser's audio output, `OfflineAudioContext`,
       `decodeAudioData()`.
       Done 2026-10-23: the reference's numbers for every node but the
       compressor, which follows the standard's outline (probe p5);
       Chromium's PeriodicWave tables matched; a context `suspended`
       until a task starts it, waiting for the tab's sticky activation.
- [x] M40.3 Media elements: `<video>` and `<audio>` fetched by ranges,
       the standard's load, play, pause, seek and end with their
       states, events and promises, the autoplay policy by sticky
       activation, `canPlayType()`, `MediaElementAudioSourceNode`.
       Done 2026-10-23: ranges of 16 MiB into a 64 MiB buffer, streamed
       heads checked as whole responses are, ORB's media states in the
       browser; probe p2's events and states met exactly for the three
       videos; a script's changes heard after it (G202).
- [x] M40.4 Video on screen and basic controls: pictures painted at the
       media clock, the poster, `object-fit`, a video drawn into a
       canvas, the controls' bar drawn and answered by the engine.
       Done 2026-10-23: the picture a layer of its own at the media
       clock; the controls answer the pointer and, focused, the space
       and arrows; a page whose scripts do not run plays too.
- [x] M40.5 Media Session and the keyboard's media keys; DRM
       explicitly never (`requestMediaKeySystemAccess()` refuses).
       Done 2026-10-23: the session the document's, the keys reaching
       its engine as keys (no session in the browser); every key
       system refused with the reference's error.
- [x] M40.6 Acceptance: a `<video controls>` clip played with its sound,
       paused, sought and ended as the reference's, by the pointer and
       the media key; Web Audio's graphs giving the reference's
       numbers; WPT's `webaudio` and media elements subsets; benches.
       Done 2026-10-23: 382 tests taken, the runner allowing autoplay as
       the reference is run; their failures named (most media element
       tests play H.264, D36), what they found fixed, among it a
       `<meta>` policy not reaching a media fetch started while
       parsing. The `playback` bench: an AV1 picture of 160 by 120
       0.7 ms, a quantum of a ten-node graph 0.03 ms, a frame of a page
       playing a video 0.5 ms.

---

## M41 -- WebGL and WebGPU  |  `engine`, `glsl`, `js`, `shell`  |  Effort: XL  |  Depends: M19.3, M30, M34, M37

The gate opened at the maintainer's word, 2026-10-26
(`docs/design/gpu.md`). The GPU is driven by a GPU process of its own
(D38), which runs `wgpu` and answers the renderers through the browser.
WebGPU is `wgpu`'s safe API, object by object (D39). WebGL is built in
the renderer on that WebGPU, its GLSL ES read by a front end of ours
and translated to WGSL (D40).

- [x] M41.1 The GPU process: launched by the browser, sandboxed, its
       restarts bounded; the renderers' requests relayed by the
       browser, each renderer a client with its own objects; a thread
       in one process; the adapter and its fallback.
       Done 2026-10-26: the same executable with `--gpu`, under the
       renderers' own restricted, low-integrity token on Windows, where
       a device opens; three starts in five minutes, then off; a full
       pipe holds its renderer rather than a bound of its own.
- [x] M41.2 WebGPU: `navigator.gpu`, adapters, devices, buffers and
       their mapping, textures, samplers, shader modules, layouts,
       bind groups, pipelines, command encoders, passes, render
       bundles, queries, error scopes and device loss.
       Done 2026-10-27: limits in `wgpu`'s buckets, validation in its
       words; render bundles replayed by the service, as `wgpu`'s panic
       at an invalid bundle; mapping and a canvas's configuration
       validated on the device's timeline (the CTS's findings).
- [x] M41.3 The canvas: `GPUCanvasContext`, WebGL's drawing buffer,
       their pixels read back to the page, images into textures,
       `OffscreenCanvas` in windows.
       Done 2026-10-26: presented after the frame's callbacks and shown
       a task or so later, as the rows come back from the GPU process;
       workers' contexts on the G list (G206).
- [x] M41.4 GLSL ES: a `glsl` crate reading the shading language 1.00
       and 3.00 as WebGL restricts it, its errors in the reference's
       form, lowered to naga's IR and WGSL.
       Done 2026-10-26: written as WGSL that naga reads and validates,
       not naga's IR by hand; uniforms laid out as std140 in one
       scheme; integer cube samplers as their faces' array (step 9).
- [x] M41.5 WebGL 1 and 2 over WebGPU: the state, buffers, textures,
       framebuffers, programs, draws, `readPixels`, the extensions
       named, WebGL 2's objects but transform feedback, context loss.
       Done 2026-10-27: each GL image a texture of its own, put
       together to be sampled; copies, mipmaps and blits drawn;
       multisampled renderbuffers resolved beside them.
- [x] M41.6 Acceptance: pages drawing with WebGL and WebGPU as the
       reference; subsets of the Khronos WebGL conformance suite and
       of the WebGPU conformance test suite; WPT's `webgl`; benches.
       Done 2026-10-28: Chrome's pixels to 3 a number, in one process
       and through a renderer and the GPU process; 241 Khronos tests
       and 36 CTS queries with their expectations, held on Windows;
       WPT's 13 `webgl` tests; the `gpu` bench. T4.3 held once
       WebGPU's and WebGL's bindings were read at their first use.

---

## M42+ -- The long tail (gated, in rough priority order)

Each gets a full milestone spec (per §4 template) **only when the
gate before it opens** — this document deliberately does not
gold-plate unstarted work.

- [ ] M42 Full bidi + ICU4X integration (writing modes, vertical text);
       the Encoding Standard's legacy CJK encodings (GBK/gb18030, Big5,
       EUC-JP, ISO-2022-JP, Shift_JIS, EUC-KR), sooner if a T1 page
       needs one (R1; `docs/design/net.md`).
- [ ] M43 WebRTC (gate: T4).
- [ ] M44 Accessibility (accessibility tree, platform APIs — critical
       for real users, gate: T3 exit).
- [ ] M45 i18n UI, input methods (IME).
- [ ] M46 Password manager, autofill (gate: T4, security-reviewed).
- [ ] M47+ WPT-driven everything: the forever list (T1 track becomes the
       primary driver — see track below).

The G-list below is worked through in batches, by the order of
the prioritised gap list (28 October 2026), each with a
design note first and the milestones' method:

- [x] GA Scripting essentials (`docs/design/scripting-essentials.md`,
       D41-D47): `URL` and `blob:` URLs (G68, G171's URLs),
       `TextEncoder` and `TextDecoder` (G69), `FileReader` (G75), the
       `CSS` namespace (G88), the bindings' `toString()` (G135),
       `matchMedia()` (G86), `requestIdleCallback()` and the resize and
       intersection observers (G65), mutation observers (G49),
       `BroadcastChannel` (G84), the window's named properties and
       G105's members (G54, G105), user prompts (G56). Opened at the
       maintainer's word, 28 October 2026. Done 29 October 2026: WPT's
       directories for them pulled (5,315 testharness tests, 1,714
       subtests expected to fail with reasons), the note's probe page
       the reference's lines but for two, and the gaps found G216-G223
       (the note's section 4).
- [x] GE Boxes and colour (`docs/design/boxes-colour.md`, D48-D52):
       `border-radius`, `box-shadow` and `filter` (G32), the colour
       functions past Color 3 and `color-mix()` (G16), `color-scheme`,
       `light-dark()` and the system colours (G6), Values 4's math
       functions (G15, part), `display: flow-root` (G23), the root's
       margins (G11), `aspect-ratio` on boxes not replaced (G36),
       `background-position-x` and `-y` (G40), conic gradients and
       gradients' interpolation methods (G37, part). Opened at the
       maintainer's word, 29 October 2026. Done 29 October 2026: WPT's
       css-color, css-color-adjust, css-display, aspect-ratio and
       filter-effects directories pulled, and the testharness.js tests
       of css-backgrounds, css-values and css-images (9,431 tests),
       every failure with its reason; colours held to the reference
       browser's on WPT's 1,503 computed cases, five reference pages
       (143-147); the gaps found G224-G232 (the note's section 4).
- [x] GD Text, the DOM and scripts (`docs/design/text-dom-scripts.md`,
       D53-D66), the priorities' groups D, F, C and B: the font
       properties (G22), web fonts and `visibility` (G12, part), line
       breaking (G10), `text-shadow` (G20, part), the tree builder's
       modes (G44), every kind of node (G47), presentational hints
       (G45), `document.open` (G48), ranges and traversal (G52),
       `moveBefore` (G66), module scripts and import maps (G41),
       Subresource Integrity (G43), `Intl` (G42), binding chunks (G163),
       a flush for scripts (G46), the CSSOM (G50), every computed value
       (G159, G232) and `currentcolor` kept (G226). Opened at the
       maintainer's word, 30 October 2026. Done 3 November 2026: WPT's
       directories for the batch pulled, the subset 12,069 tests, 9,284
       of them passing and 83,166 of 112,336 subtests, every failure
       with its reason; html5lib's tree tests 1,959 of 1,959; `Intl`
       compared with Chrome 156 over 200,000 outputs; every gap the
       batch found closed in it, at the maintainer's word of 30 October;
       what is left in the note's section 2.
- [x] GH Web components, the cascade and animations
       (`docs/design/components-cascade-animations.md`, D67-D78), the
       priorities' groups H, G and N with their neighbours: custom
       elements and shadow trees (G53), declarative shadow roots and the
       root's overflow (G31), nesting, `@container`, `@scope` and
       `@custom-media` (G8), `revert` and `revert-layer` (G7),
       `@property` (G14), `env()` beyond properties (G18), logical
       properties and `:dir()` (G24), `:has()` and the pseudo-elements
       G12 kept, the Web Animations API (G26), scroll-driven animations
       (G27), `@starting-style` and sizes from `auto` (G28), a user's
       setting that stops animations (G30), transitions composited from
       their start (G33), `display: contents`, ruby and `math` (G230), a
       second document (G47, G51, G70), relative colours (G224) and
       values past the finite (G228). Opened at the maintainer's word,
       3 November 2026.
       Done 4 November 2026 (the note's section 4): grown by the gaps it
       found to more than twice its size, it was capped at the
       maintainer's word, its rest G233 to G246.

Deferred from the milestones above, each with what it waits on:

- [ ] G1 `subgrid` (css-grid-2 §9): a grid item's tracks taken from its
       parent grid's, with the parent's line names and gaps. Deferred
       from M18.6; `docs/design/grid.md`, section 2.
- [ ] G2 Masonry (css-grid-3, now `grid-lanes`): one axis of tracks, the
       other packed item by item. Deferred from M18.6, the draft still
       moving.
- [ ] G3 Self-alignment of an absolutely positioned box in its
       inset-modified containing block (css-align-3 §6.1,
       css-position-3 §4): `justify-self` and `align-self` place a box
       whose insets leave it room, as the reference browsers do, in a
       grid area or a padding box alike. Positioning's (M11), found at
       M18, which uses the two properties only for a static position.
- [ ] G4 A layout that knows its pages (CSS Fragmentation): content laid
       out again in the room each page leaves, a float and the lines
       beside it across a break, flex and grid containers, tables and
       inline-blocks broken inside, pages of other widths, named pages
       (`page`) and multi-column layout. Deferred from M20.4, whose
       pagination moves laid-out content; `docs/design/media.md`,
       section 2.
- [ ] G5 Printing's next steps: a PDF of text and paths drawn from the
       display list, its fonts embedded and its text selectable, which
       would make a page a few kilobytes rather than 420 KiB; the
       page-margin boxes, running headers and `counter(page)`; and
       `print-color-adjust: economy`. Deferred from M20.4.
- [x] G6 The `color-scheme` property, the dark canvas and form controls
       a page asking for the dark scheme gets, `light-dark()` and the
       system colours (CSS Color Adjustment 1). Deferred from M20.3.
       Done in gap batch E (D49).
- [x] G7 `revert` and `revert-layer`, which roll a property back to an
       origin or a layer. Deferred from M20.2.
       Done in gap batch H (D73), with `revert-rule`.
- [x] G8 `@container`, `@scope`, CSS nesting (with `@media` inside a
       style rule) and custom media queries (`@custom-media`), which the
       cascade passes over. Deferred from M20.1.
       Done in gap batch H (D71, D72); `@custom-media` refused, as the
       reference browser refuses it.
- [ ] G9 The user's colour scheme and reduced motion on Linux from the
       XDG desktop portal, over D-Bus; and the resolution media feature
       at the display's scale factor, once the engine draws at it.
       Deferred from M20.3. The resolution at the display's scale: done
       at M32.
- [x] G10 Line breaking by UAX #14 (css-text-3 section 5): soft wrap
       opportunities after hyphens and the rest of the line-breaking
       classes, where M7.3 wraps at white space only; and `white-space:
       nowrap`, which M8.4 did not take. Found at M20.5. Done in gap
       batch D (D55, D56).
- [x] G11 The root element's margins (CSS2 section 8.3.1): a child's top
       margin collapses through the root's box here, which the root's
       box should not let it, so that the root's box starts below the
       margin. Found at M20. Done in gap batch E.
- [x] G12 What M20's web-platform-tests ask of the rest of the engine:
       the `visibility` property; `@font-face` and the page's fonts,
       which `font-format()` and `font-tech()` would answer; `:has()`;
       `::details-content` and the pseudo-elements of form controls; and
       the HTML parser's "in head noscript" insertion mode. Found at
       M20. Its fonts (with `font-format()` and `font-tech()` answered),
       `visibility` and the in head noscript mode done in gap batch D
       (D53, D54, D57); `:has()` and the pseudo-elements remain.
       Done in gap batch H (D74) but for `getComputedStyle` of the form
       controls' pseudo-elements, which is G240.
- [ ] G13 The print reftests of the web-platform-tests, which compare
       paginated renderings: the harness renders the screen alone.
       Deferred from M20.
- [x] G14 Registered custom properties: `@property` and
       `CSS.registerProperty()`, a syntax, an initial value and
       inheritance of a property's own, computed and animated by its
       type (CSS Properties and Values API 1). Deferred from M21.1;
       `docs/design/values.md`, section 2.
       Done in gap batch H (D73).
- [ ] G15 The other math functions: `round()`, `mod()`, `rem()`,
       `abs()`, `sign()`, the trigonometric functions, `pow()`,
       `sqrt()`, `hypot()`, `log()` and `exp()`; Values 5's
       `progress()`, `random()`, `calc-size()`, `if()`, `inherit()`,
       `@function` and the spread syntax. Deferred from M21.2. Values 4's
       functions done in gap batch E; Values 5's remain, with
       `calc-mix()`, `ident()`, `sibling-index()`, `sibling-count()` and
       `attr()`'s types.
- [x] G16 Colour functions, `rgb()`, `hsl()` and the rest, and
       `currentcolor` outside `text-decoration-color`; the engine takes
       hexadecimal and named colours alone. Found again at M21, and at
       M22, whose reference pages write theirs in hexadecimal. `rgb()`
       and `rgba()` landed at M25, which `getComputedStyle` gives a
       script to write back; `hsl()`, `hsla()` and `hwb()` since. `lab()`,
       `lch()`, `oklab()`, `oklch()`, `color()` and `color-mix()` remain,
       and `currentcolor` in the properties that do not yet take it.
       Done in gap batch E (D48); relative colours are G224.
- [ ] G17 `@counter-style` and `symbols()`, the complex predefined
       counter styles of Counter Styles 3 §7 (the longhand Chinese,
       Japanese and Korean styles, `ethiopic-numeric`) and `speak-as`.
       Deferred from M21.4.
- [x] G18 `env()` and `var()` outside properties, in media queries and
       `@page`'s descriptors; author-defined environment variables.
       Deferred from M21.3.
       Done in gap batch H (D73); `env()` in media queries refused, as
       the reference browser refuses it.
- [ ] G19 Markers on `::before` and `::after`, `display: inline
       list-item` and `flow-root list-item`, `marker-side`, and a
       marker beside a table placed off its first row as the reference
       browser places it. Deferred from M21.6.
- [ ] G20 The rest of text decoration: `text-decoration-skip-ink` and
       `-skip`, emphasis marks, `text-shadow`, the spelling and grammar
       lines, and `text-decoration` on `::first-line` and
       `::first-letter`. Deferred from M21.7. `text-shadow` done in gap
       batch D (D55).
- [ ] G21 Justification beyond expanding gaps and characters:
       compressing a line, the rules of Chinese, Japanese, Korean and the
       South-East Asian scripts (with G10), cursive elongation,
       `text-align` with a string; and `match-parent` on a right-to-left
       root. Deferred from M21.7.
- [x] G22 The fonts' remaining properties: `font-weight`, `font-style`,
       `font-feature-settings`, `line-height` and the `font` shorthand,
       which M5.6, M8.2 and M20's note pointed at M21 and none of its
       items holds. Registered at M21. Done in gap batch D (D53).
- [x] G23 `display: flow-root`, which the cascade does not take. Found
       at M21. Done in gap batch E.
- [x] G24 Logical properties (`padding-inline-start` and the rest) and
       `:dir()`, which HTML's rules give lists, so that a right-to-left
       list is padded on its right. Found at M21.6.
       Done in gap batch H (D74) for horizontal writing modes; vertical
       ones are its note's section 2.
- [ ] G25 A grid's rows sized a second time for an item's percentage of
       the first sizing's height (css-grid-2 §11), as the reference
       browser grows an `auto` row for an item's `min-height:
       calc(25px + 50%)`, where this engine takes the percentage of
       zero. Found at M21.
- [x] G26 The Web Animations API: `Element.animate()`,
       `getAnimations()`, the `Animation`, `KeyframeEffect`,
       `CSSAnimation` and `CSSTransition` objects, playback rates,
       seeking and reversing, iteration start, and the `add` and
       `accumulate` composite operations with Animations 2's
       `animation-composition`. Deferred from M22;
       `docs/design/animations.md`, section 2.
       Done in gap batch H (D75).
- [x] G27 Scroll-driven animations: `animation-timeline`, `scroll()`
       and `view()` timelines, `animation-range`, keyframe selectors of
       a timeline's ranges, and `animation-delay-start` and
       `-end`. Deferred from M22.
       Done in gap batch H (D75) but for triggers (G234) and what G236
       names.
- [x] G28 Entry transitions and sizes: `@starting-style`, `overlay`,
       and `interpolate-size` with `calc-size()` (G15), so that an
       element just shown transitions from a style and a size from
       `auto`. Deferred from M22.
       Done in gap batch H (D76) but for `calc-size()` (G233) and
       `overlay` with the top layer (G235).
- [ ] G29 A compositor thread: transform and opacity animations kept at
       their rate while a page's own work takes longer than a frame.
       Here they are composited without layout, on the engine's one
       thread. Deferred from M22.4.
- [x] G30 A user's setting to stop or slow animations (Transitions 1
       §10.1), their events still sent. Deferred from M22.5.
       Done in gap batch H (D76).
- [x] G31 What M22's web-platform-tests ask of the rest of the engine:
       shadow trees, declarative shadow roots among them, which no
       milestone holds; and the root's or the body's overflow carried
       to the viewport (css-overflow-3 §3.3), which tests since M17
       have asked for. Found at M22. *(M33: the viewport takes it for
       its scrollbar and the user's scrolling; the element still clips
       as its own box.)*
       Done in gap batch H (D68, D77).
- [x] G32 `border-radius`, `box-shadow` and `filter`, which no
       milestone holds: M22's spinner is a square ring for want of the
       first. Found at M22. Done in gap batch E (D50-D52); what remains
       of rounded corners is G231, `backdrop-filter` G227.
- [x] G33 A CSS transition's side effect (Web Animations 1 section 5.6): the
       box acting as if `will-change` named the property it transitions,
       so that a transition of a transform from `none`, or of an
       opacity from 1, is composited from its start rather than laid
       out where the box becomes a stacking context. Found at M22. Done
       in gap batch H (D76): a running transition acts as `will-change`
       naming its property, from its delay to its end, and what it acts
       as lays nothing out where the box is a stacking context and a
       containing block already.
- [ ] G34 AVIF, once an AV1 decoder meets `deny.toml` and builds on
       Windows without NASM: `ravif`, which M23.1 named, only encodes.
       Until then an AVIF image is broken, and an `image-set()` option
       of its type is skipped. Found at M23. The decoder is there since
       M40 (`rav1d`, vendored, through `media::av1`): what is left is
       AVIF's container (HEIF's boxes) and the image's planes. Decided
       2026-12-05 (`docs/design/avif.md`): that decoder, the container
       ours; then AVIF and WebP named in `Accept` together.
- [ ] G35 `srcset`, `sizes` and `<picture>`, and EXIF density correction
       (HTML 4.8.4.3.6): an `img`'s `src` is its fallback. Found at M23.
       `srcset` and `sizes` done 2026-12-05 (`engine/src/srcset.rs`):
       the choice Chrome makes, measured against its `currentSrc` at two
       widths and two scales, fetched by the element and the preload
       scanner alike, and `currentSrc`. Left: `<picture>`, `sizes=auto`,
       EXIF density.
- [ ] G36 `aspect-ratio` on boxes that are not replaced: it computes but
       sizes only replaced boxes. Found at M23. Blocks, inline-blocks
       and absolutely positioned boxes done in gap batch E; a flex or
       grid item's ratio in its container's own sizing remains.
- [ ] G37 Images 4: conic gradients, `<color-interpolation-method>`,
       `image()`, `cross-fade()`, `element()` and `image-resolution`.
       Found at M23. Conic gradients and interpolation methods done in
       gap batch E; a conic stop at a calculation of an angle and a
       percentage, and a hard conic stop's anti-aliasing, remain with
       the rest.
- [ ] G38 Colour management: embedded ICC profiles, `gAMA`, `cHRM` and
       `cICP` are not applied; decoded pixels are taken as sRGB. Found
       at M23.
- [ ] G39 Progressive display of an image not yet completely loaded,
       which HTML allows; an image is shown whole or not at all. Found
       at M23.
- [x] G40 Backgrounds 4's `background-position-x` and `-y`. Found at M23.
       Done in gap batch E; the two kept as one list of pairs, an
       axis's list the longer of the two, and the logical keywords
       (`x-start` and the rest) remain.
- [ ] G41 Module scripts, import maps and speculation rules: a `script`
       of those types is recognized and not run. Found at M24. Module
       scripts and import maps done in gap batch D (D61); speculation
       rules remain.
- [ ] G42 `Intl` and `Temporal`, which QuickJS-ng does not implement.
       Found at M24. `Intl` done in gap batch D (D63); `Temporal`
       remains.
- [x] G43 Subresource Integrity: a `script`'s `integrity` is not
       checked. Found at M24. Done in gap batch D (D62).
- [x] G44 The tree builder's missing insertion modes: the table modes,
       the active formatting elements and the adoption agency, foster
       parenting, templates and foreign content beyond self-closing
       elements; comments and doctypes in the tree ("in head noscript" is
       G12's). Found at M24. Foreign content: done at M32 (html5lib's
       tests of it pass but for those of the table, select and frameset
       modes). Done in gap batch D (D57).
- [x] G45 HTML's presentational attributes and elements (HTML section
       15, Rendering), as hints the cascade takes below the author's
       rules, as M21.6 does for lists and M23 for images: `<center>` and
       `align` on blocks, headings, tables and cells, with
       `text-align`'s `-webkit-center` and `match-parent` that they
       need; `bgcolor`, `background`, `text`, `link`, `vlink` and
       `alink` on `body`; the table attributes `border`, `cellpadding`,
       `cellspacing`, `width`, `height`, `bgcolor`, `nowrap` and
       `valign` (a gap stated at M12); `hspace`, `vspace` and `border`
       on images; and `<font>`'s `color`, `face` and `size`. Old pages
       and pages served to browsers without scripts lean on them:
       Google's basic page is laid out uncentred without them. Found at
       M24. Done in gap batch D (D60).
- [x] G46 A style and layout flush for scripts: `getComputedStyle`
       that starts transitions, shows animations and sees the sheets a
       running script added; the resolved values of `width`, `height`
       and the rest, which are the used values; CSSOM View's layout
       queries (`offsetWidth`, `clientWidth`, `getBoundingClientRect`,
       `scrollTop`, `scrollTo`, `innerText`). Found at M25. Done in gap
       batch D (D65). Since 2026-11-13 (the site sweep's reddit) a run's
       first flush starts from the frame's styles restyled by the run's
       own changes and its animated elements, not a whole cascade, when
       no sheet, viewport or media state changed since: a query starts
       no transition of its own, but its base may be the frame's styles,
       its animated values as of the timeline's time; a debug and
       fuzzing check holds it to a whole cascade.
- [x] G47 More kinds of node: `Comment`, `DocumentFragment`,
       `DocumentType`, `ProcessingInstruction`, `CDATASection`, `Attr`
       and `attributes`, with `createComment`, `createDocumentFragment`
       and `template`'s content, which the parser's comments and
       doctypes (G44) would make too. Found at M25. Done in gap batch D
       (D58) but for a template's contents' own owner document, which
       waits on a second document in a realm (`createHTMLDocument`,
       `DOMParser`).
       Done in gap batch H (D67).
- [x] G48 `document.open` and `document.close`, and a `document.write`
       with no insertion point replacing the document (a `javascript:`
       URL's string result is M26.6's). Found at M25. Done in gap batch
       D (D59).
- [x] G49 `MutationObserver`, which M13 expected of M24 or M25. Found
       at M25. Done in gap batch A (D42).
- [x] G50 CSSOM's serialization of specified values and of shorthands
       in `style` and `cssText`, which keep the text they were given;
       `document.styleSheets` and the CSSOM's rule objects. Found at
       M25. Done in gap batch D (D66).
- [x] G51 Namespaces: `createElementNS`, and MathML's elements as their
       own interfaces (SVG's are M32's). Found at M25. `createElementNS`,
       the namespaced attribute methods for XLink's and XML's, and
       `MathMLElement`: done at M32; attributes of other namespaces,
       `[ns|attr]` selectors and MathML's own interfaces remain.
       Done in gap batch H (D67).
- [x] G52 Traversal and ranges: `TreeWalker`, `NodeIterator`, `Range`,
       `Selection`, `compareDocumentPosition`, `isEqualNode`,
       `normalize`. Found at M25. Done in gap batch D (D59).
- [x] G53 Custom elements and shadow trees. Found at M25.
       Done in gap batch H (D68 to D70).
- [x] G54 The window's named properties (HTML 7.2.2.3): an element by
       its id as a global (`toggler.className`), which most of the
       selector invalidation reftests use. Found at M25. Done in gap
       batch A (D44).
- [ ] G55 A viewport for `--print-to-pdf`'s load: the page's scripts
       read a 0 by 0 window, the shell's window giving the engine its
       size only when one is shown. Found at M25.
- [x] G56 Dialogs the user answers: `alert`, `confirm` and `prompt`,
       which log and answer as suppressed dialogs do. Found at M26.
       Done in gap batch A (D43): the browser's sheet over the tab, the
       renderer waiting; the one-process build still answers at once.
- [ ] G57 Leaving a page: `beforeunload`'s prompt, and asking before a
       form is sent again (the resubmission page stands in). Found at
       M26.
- [ ] G58 Pointer capture (`setPointerCapture` and its events); touch
       and pen input; drag and drop. Found at M26.
- [ ] G59 Editing hosts: `contenteditable`, `designMode`,
       `document.execCommand`, and selecting and copying a page's own
       text. Found at M26.
- [ ] G60 Input methods: composition events, and the text an input
       method composes shown before it commits, in the page as in the
       address field. Found at M26.
- [ ] G61 Pickers: the `file` control (choosing a file, the files in a
       form's body), `color`, `range`, the date and time types, and an
       image button's picture and the point clicked; text fields until
       then. Found at M26.
- [ ] G62 Undo and redo in text controls. Found at M26.
- [ ] G63 `dirname`, and the direction of a control's text. Found at
       M26.
- [ ] G64 A validation message beside its control, as the reference
       browser draws it; the status bubble says it now. Found at M26.
- [x] G65 Observers and idle callbacks: `IntersectionObserver`,
       `ResizeObserver`, `requestIdleCallback` (`MutationObserver` is
       G49's); a `dialog` form's method. Found at M26.
       `requestIdleCallback`, `ResizeObserver` and
       `IntersectionObserver` done in gap batch A (D45); the `dialog`
       form's method done in gap batch H, with the top layer.
- [x] G66 DOM's `moveBefore`, a move that keeps a node's state. Found at
       M26, by a crashtest that threw on it. Done in gap batch D (D59).
- [ ] G67 Streams: `ReadableStream` and the rest of the Streams Standard,
       `Response.body` and `Request.body`, a request body streamed,
       `Blob.stream()`, progress events as bytes arrive. Named at M27
       (`docs/design/fetch.md`), 111 web-platform subtests. Step 1 done
       (2026-12-07, a binding chunk, `bootstrap_streams.js`): readable
       streams with their default and byte controllers, default and
       BYOB readers, teeing, async iteration and `from()`; writable and
       transform streams; piping; the queuing strategies; the encoding
       standard's text streams; a body's stream over its whole bytes,
       `new Response(stream)`, a request's streamed body (half duplex)
       and `Blob.stream()`; WPT `streams/` taken. Left for step 2: a
       stream transferred by `postMessage`, the tentative owning type, a
       stream of another realm, a body's bytes streamed as they arrive,
       and the three transform orderings its expectations name.
- [x] G68 The `URL` class and its setters, `URL.createObjectURL` and
       `blob:` URLs. Named at M27, 134 web-platform subtests. Done in
       gap batch A (`docs/design/scripting-essentials.md`, D41); a
       navigation to a `blob:` URL is G171's.
- [x] G69 `TextEncoder` and `TextDecoder`. Named at M27. Done in gap
       batch A, the streaming forms left with Streams (G67).
- [x] G70 XHR's `document` response type and `responseXML`, a `Document`
       sent as a body, `DOMParser`: an XML parser and a second
       document. Named at M27.
       Done in gap batch H (D67).
- [ ] G71 HTTP authentication: a 401 or 407 answered with credentials,
       and a URL's credentials (refused by `fetch` and XHR until then).
       Named at M27.
- [ ] G72 The Cookie Store API (`cookieStore`). Named at M27.
- [ ] G73 Requests that outlive their page: `keepalive`,
       `navigator.sendBeacon`, `fetchLater`. Named at M27.
- [ ] G74 WebSockets and server-sent events (`EventSource`). Named at
       M27. WebSockets done 2026-11-21 (windows and workers, through
       the browser in a renderer); `EventSource` done 2026-11-22
       (windows and workers, docs/design/fetch.md); the web-platform
       tests' handlers to come.
- [x] G75 `FileReader`. Found at M27, by the web-platform tests of
       `FileAPI/blob` (39 subtests). Done in gap batch A.
- [ ] G76 HTML's `formdata` event, and the constructing entry list's
       `InvalidStateError`. Found at M27.
- [ ] G77 A response whose header section ends at the connection's
       close, without its empty line, read as the reference browser
       reads it (`net` takes it as truncated). Found at M27, by XHR's
       `.asis` tests.
- [ ] G78 Lone surrogates kept in `localStorage` and `sessionStorage`
       keys and values, as the reference browser keeps them: here every
       string a script hands the engine is well formed, a lone
       surrogate U+FFFD. Named at M28, 12 web-platform subtests.
- [ ] G79 A WebAssembly memory's bytes shared with the script's
       `ArrayBuffer`, not copied at the calls' edges, and the memory's
       own fixed-length and resizable buffers
       (`toFixedLengthBuffer`, `toResizableBuffer`). Named at M29: a
       call with a megabyte's memory seen costs 1.6 ms, and the `js`
       crate writes no `unsafe` to lend the bytes.
- [ ] G80 WebAssembly's proposals past what `wasmi` has: SIMD and
       relaxed SIMD, memory64 and 64-bit tables, exception handling,
       GC and typed function references, JavaScript promise
       integration, the JS string builtins, the type reflection
       interface. Named at M29: the core specification's suite, Wasm
       3.0's, needs memory64 and GC to run; 46 subtests of
       `wasm/jsapi`.
- [ ] G81 The 2D canvas past M30: its calls batched in the bootstrap, a
       command buffer sent once a frame, and its drawing on the GPU,
       which 2,000 particles at sixty frames a second need (26.9 ms a
       frame at M30: 14 ms of calls at 0.8 to 1.8 us each, 5.3 ms of
       tiny-skia's fills); `filter`; colour spaces past sRGB, pixel
       formats past 8 bits and the HDR attributes; `TextMetrics`'s
       proposed members and `fillTextCluster`; a style given as a
       colour object. Named at M30 (`docs/design/canvas.md`, section
       2), with 191 of the web-platform subtests it leaves failing.
- [ ] G82 Shared workers (`SharedWorker`, `SharedWorkerGlobalScope`,
       `onconnect`) and service workers' own globals (M39's). Named at
       M31 (`docs/design/workers.md`, section 2).
- [ ] G83 `SharedArrayBuffer` and `Atomics.wait` between threads, with
       `crossOriginIsolated` and the headers that give it (COOP and
       COEP), and WebAssembly's shared memories with them. Named at M31.
- [ ] G84 `BroadcastChannel`. Named at M31. Documents' done in gap
       batch A (D46), across renderers too; a dedicated worker's
       channels remain.
- [ ] G85 Workers past M31: an `ImageBitmap` in a transfer list; a
       placeholder canvas's `toDataURL` and `toBlob` of the frame its
       worker sent; a cross-origin `importScripts` script's errors
       muted; `WorkerNavigator`'s `hardwareConcurrency` and the
       navigator members neither global has here; a page with workers
       kept by the back-forward cache, its workers suspended; messages'
       bytes crossing without base64 (MESSAGE_COST); a length-tracking
       view's clone tracking its buffer (QuickJS-ng keeps whether a
       view tracks from script); `MessageEvent`'s `userActivation`.
       Named at M31.
- [x] G86 `matchMedia()` and `MediaQueryList`: `matches`, `media` and
       its `change` events as the viewport and the preferences change.
       M20's note left them to M24 and M25, which did not take them
       up. Found 2026-10-12 in Google's account bar, which calls
       `matchMedia` as it starts and fails without it (with `URL`,
       G68). Done in gap batch A.
- [ ] G87 SVG past v1 (M32): filters, masks, markers, patterns, `<image>`
       and `foreignObject`'s HTML; `textPath`, `rotate`, `textLength`,
       vertical and bidirectional text, `lang`'s localized forms, text
       in a `clipPath`, a `tspan`'s own opacity; the SVG DOM's animated
       values (`SVGAnimatedLength`, `SVGTransformList`, `baseVal`),
       `getNumberOfChars()`, `pathLength`; `context-fill` and
       `context-stroke`; `vector-effect`'s stroke box; `<view>`,
       fragment identifiers and linked parameters of an SVG image;
       references into another document (`use`, paint servers,
       markers); 3D transforms of SVG content (drawn flattened); a
       gradient's `transform` property; a group's `fill-box`; a use's
       instance as a shadow tree to selectors; a template in a place
       nothing renders; the `svg` element's `load` event; an svg's tree
       kept per svg rather than per document version, its drawing
       counted in the image store's budget, an SVG image's drawings
       kept per size, its text drawn by print and `drawImage`; an SVG
       document's scripts with a `src` in order, its error page with
       the rendering up to the error, its encoding told. Named at M32.
- [ ] G88 The `CSS` namespace object: `CSS.supports()`, `CSS.escape()`
       and the rest. Found at M32 by the probes of SVG's properties.
       `supports()` and `escape()` done in gap batch A; the rest
       (`registerProperty()`, the typed OM's factories) remains.
- [ ] G89 What M32's web-platform tests found outside SVG: a border
       image and a list marker of an image of no natural size (an SVG
       of a ratio alone) sized by the border image area and the
       marker's default rather than 300 by 150; an SVG image's media
       queries told its page's color scheme; `attr()` with a type
       (css-values-5); a `::before` or `::after` of `display:
       list-item` a list item; a lazy `img` whose `src` changes in the
       load event; an element replaced by `content: url()` after its
       first frame; an image's `min-height` through its ratio in a
       container's min-content width; a scrolled layer's tiles at a
       display's scale (it is kept whole there, and repaints as it
       scrolls). Found at M32.
- [ ] G90 Same-origin scripting across frames: a parent reaching into
       its own origin's frame (`contentDocument`,
       `contentWindow.document`, `parent.someFunction()`),
       `document.domain` relaxing it, `opener`; `storage` events to
       other frames' documents of the same key. Every frame is
       cross-origin to every other until M34's site instances share a
       runtime (D24). Found at M33. Siblings of one origin under
       another's parent too (a frame of `b` reading its `b` sibling
       under `a`), found by a test's flake (0cf862e1d); closed in every
       case, tested over parents, siblings and grandchildren of one and
       of other origins, with navigation's familiar-with rule
       (`frames.rs`, `frame_script_tests.rs`). Gmail, Docs and editors
       in iframe mode read their own origin's frames: the site sweep
       counts it. Phases 1 and 2 of
       `docs/design/same-origin-frames.md` built (2026-11-19): frames
       of one origin in a renderer share an agent and reach each other
       as themselves, cross-origin, other-origin same-site and opaque
       sandboxed frames closed as before; phases 3 to 6 to come
       (the synchronous initial `about:blank`, the agent's event loop,
       nodes moving between documents, counters and WPT).
- [ ] G91 A frame's layers composited on the GPU: its pixels are drawn
       in software and uploaded. With M34's out-of-process frames.
       Found at M33. With G110's rest: the renderers' pages drawn on the
       GPU through M41's GPU process.
- [ ] G92 The joint session history: a frame's navigations as entries
       of the tab's history. Found at M33.
- [x] G93 Blocking third-party cookies as a setting (D25). With M37.3's
       settings. Found at M33. Done at M37: `about:settings`.
- [ ] G94 Trusted Types (`require-trusted-types-for`,
       `trusted-types`). Found at M33.
- [ ] G95 `report-to` and the Reporting API (`Reporting-Endpoints`),
       which carries other reports too. Found at M33.
- [ ] G96 Permissions Policy past Local Network Access's features: the
       `Permissions-Policy` field, `allow` for the other features.
       Found at M33.
- [ ] G97 The Permissions API (`navigator.permissions.query`). Found at
       M33.
- [ ] G98 The profile's key on macOS and Linux (Keychain, Secret
       Service): unwrapped there (D27). Found at M33.
- [ ] G99 The OSS-Fuzz application and continuous fuzzing on its
       machines, for when the repository is public;
       `docs/security.md` says what it would hold. Found at M33.
- [ ] G100 Revocation and Certificate Transparency: the reference
       browser checks neither online; it enforces CT and revokes by
       lists it pushes to itself, which go stale without an update
       service, a CT check with a stale list to be switched off after
       70 days as its own is. With T6.3's auto-update. Found at M33.
- [ ] G101 Encrypted Client Hello, which needs a DNS client of the
       browser's own for HTTPS records (DNS over HTTPS). Found at M33.
- [ ] G102 `<frame>`, `<frameset>`, and HTML in `<object>` and
       `<embed>`. Found at M33.
- [ ] G103 `loading=lazy` frames, `credentialless`, the `csp` attribute
       (embedded enforcement), `allowfullscreen` and the Fullscreen
       API. Found at M33.
- [ ] G104 CSP's edges the web-platform tests found: a nonce hidden
       only when the parser inserted its element; a script whose
       attribute names `<link` still nonceable, and a nonce given twice
       honoured; a violation's line and column zero, a worker's firing
       no event, and an icon's named by a `<link>` reaching no
       listener; a report-only violation beside an enforced hash
       reported as enforced; a violation reported for a script
       `'strict-dynamic'`'s hash allows; a string a timer was refused
       still making a timer; U+000B in a directive's value; a frame's
       own subresources not upgraded by its parent's
       `upgrade-insecure-requests`, its navigations alone. Found at
       M33.
- [ ] G105 Interfaces the M33 pages and tests found missing:
       `document.scripts`, `document.links`, `document.styleSheets`
       and `cssRules`, `baseURI`; named access to an element by its id
       on `window` (G54's); `getComputedStyle` by a hyphenated name for
       `background-image`; an image `new Image()` makes, which fetches
       nothing (one `createElement` makes does). Found at M33. In gap
       batch A: `scripts`, `links`, `baseURI`, named access, and
       `background-image`'s computed value (`url()`s and `none`; a
       gradient's not yet), which was what the hyphenated name lacked;
       `new Image()` was found to fetch as `createElement`'s does.
       `styleSheets` and `cssRules` remain (G50).
- [ ] G106 Frames' edges: a `javascript:` URL as a frame's `src` is not
       run; a target naming a frame of a document still parsing finds
       none, and the navigation goes to the top; popups (`window.open`,
       `_blank` as a new tab, `opener`, `allow-popups-to-escape-sandbox`)
       wait for M37's tabs. Found at M33.
- [ ] G107 The web-platform tests M33 added that fail undiagnosed: 41
       entries across 35 tests, each named in `expectations.txt` as not
       diagnosed at M33. Found at M33.
- [ ] G108 Referrer Policy's and the mixed form's edges:
       `document.referrer` is the referrer the first hop sent; a
       stylesheet's own requests carry the document's URL, and a
       worker's its own by the default policy, its response's field not
       read; a form submitted into another frame by its target, or
       redirected to `http:`, is not held on the warning page. Found at
       M33.
- [ ] G109 The profile's encryption's edges: the pages `redb` freed when
       a profile of schema 1 was sealed keep their values in the clear
       until written again; a profile opened with a wrap that cannot
       unwrap its key starts over with a new one, its values lost.
       Found at M33.
- [x] G110 A GPU process: renderers draw in software, the GPU's driver
       being a large surface to give a sandboxed process; the one
       process keeps the GPU backend. Found at M34. Done at M41 for
       WebGL and WebGPU (`docs/design/gpu.md`); the pages' own drawing
       on the GPU through it is G91's.
- [ ] G111 The network denied to a renderer: a low-box (AppContainer)
       token without `internetClient`; a renderer taken over can open a
       socket of its own, though it holds no cookie to send. Found at
       M34.
- [ ] G112 The reference browser's lockdown: a token admitting nothing
       after a start under another, untrusted integrity, a desktop of
       the renderers' own, win32k closed, the mitigation policies.
       Found at M34.
- [ ] G113 The sandbox on macOS (a Seatbelt profile by `sandbox_init`)
       and Linux (seccomp-BPF in new user, PID and network namespaces),
       and the crash dumps there. Found at M34.
- [ ] G114 A sandboxed frame in a process of its own, as the reference
       browser isolates one. Found at M34.
- [x] G115 Input hit-tested by the browser: not needed, the browser
       hit-tests the pointer itself by the frames' holes (M34).
- [ ] G116 A remote frame under a transform, an opacity or a filter:
       its hole is found by its colour, which those change. Found at
       M34.
- [ ] G117 `history.state` and form state kept by the browser: lost
       with a discarded segment's renderer. Found at M34.
- [ ] G118 A soft cap: past `MAX_RENDERERS` showing something, a
       frame of a new site stays empty. Found at M34.
- [ ] G119 Cross-origin isolation: `Cross-Origin-Opener-Policy`,
       `Cross-Origin-Embedder-Policy`, `crossOriginIsolated`, and
       `Origin-Agent-Cluster`'s processes by origin. Found at M34.
- [ ] G120 A hung renderer, noticed and offered to be stopped; only a
       dead one is noticed, and a panic on a renderer's thread other
       than its main loop is not reported. Found at M34.
- [ ] G121 ORB's JavaScript parse, done by sniffing for what is not
       script. Found at M34.
- [ ] G122 Frames across renderers: a remote frame's window answers
       `postMessage` and `location` alone (its `length`, `frames` and
       document are not read across renderers), ports are not carried
       between renderers, the wheel is not given back to the parent
       when a frame does not scroll, sequential focus does not enter a
       remote frame. Found at M34.
- [ ] G123 The URL a renderer reports for its page is shown as it says:
       error pages and the browser's made pages commit under the URL
       they were asked for, in the renderer that asked, so a renderer
       taken over can show another site's URL over its own content.
       The browser's own error and made pages, then the URL held to the
       lock. Found at M34.
- [ ] G124 `--print-to-pdf` runs its page in the browser's own process,
       unsandboxed. Found at M34.
- [ ] G125 Shared surfaces (D32): a view's frames go through the pipe
       as rows; a click reaches its frame in 25 ms through renderers,
       1.5 ms in one engine. Found at M34.
- [ ] G126 On Windows Server (CI's runners), the first two of a
       worker's XHRs in `xhr/responseurl-after-abort.any.worker.html`
       never answer, every run; never on Windows 10, alone, loaded or
       on four cores. Suspected: a connection reused from the pool
       whose poll is not armed again (mio on Windows clears a socket's
       interest on an event and sets it again only on WouldBlock).
       Named `either:` in the expectations. Found 2026-10-15.
- [ ] G127 The box tree's build, layout and paint's walk without
       recursion: a page nested to `dom::MAX_DEPTH` needs the shell's
       32 MiB of stack (`engine::STACK_SIZE`); an explicit stack is
       every algorithm of the layout crate rewritten. Found at M35.
- [ ] G128 A block's in-flow children laid out in parallel: floats,
       margins that collapse and the space they share make each depend
       on the one before; only flex items, grid items and table cells
       are laid out on the pool. Found at M35.
- [ ] G129 The DOM's tag and attribute names interned and matched by
       atom: they are strings, hashed for the rule index and the
       ancestor filter. Found at M35.
- [ ] G130 Raster at the device transform for a layer that does not
       animate, and a layer's raster scale kept through an animation
       (`compositing.md` section 2): a layer is rasterized at its own
       scale and resampled. Found at M19, registered at M35.
- [ ] G131 Compositing v2 (M35.10): the document's tiles drawn opaque
       and composited as copies, and a `will-change` layer composited
       over the document's tiles rather than into them. Measured at M35
       (software): a turned card's frame 1.9 ms, a moved card's 0.3 ms,
       a scroll's 0.7 ms; opaque tiles would save 0.2 ms of a scroll,
       and layers above the tiles need z-order overlap rules and the
       composite split from the raster. Found at M35.
- [ ] G132 Raster on a pool of threads (M35.4): built at M35 and taken
       out, since a raster's time is the walk of the whole list for the
       extents and the damage, and the glyph masks, not the tiles'
       drawing; a glyph cache the workers share and extents found for
       the region a frame draws first. Found at M35.
- [ ] G133 The display list kept while nothing that paints changed
       (M35.4): a frame follows a change, and the list is 0.3-0.5 ms of
       the 1,000-paragraph page's frame; keying a kept list on every
       input risks a stale frame. Found at M35.
- [ ] G134 Layout on eight threads lays the flex grid of 1,000 cards out
       2.2 times faster, not more; the cause is not found (the locks of
       the memo and the cache taken a few times an item, the font
       shards, the system allocator). Found at M35.
- [ ] G135 A binding's `toString` shows its JavaScript
       ("createElement(localName) {"), where the reference browser
       says "function createElement() { [native code] }": libraries
       that test for native functions take ours for polyfills. Bytecode
       written without its source would give QuickJS's form. Found at
       M35. Done in gap batch A (D47): so written, and on one line.
- [ ] G136 On Windows a name under `localhost` resolves to `[::1]`
       first, and a refused `[::1]` connection takes 2 s there: every
       connection to a server listening on 127.0.0.1 alone waits 250 ms
       for its second address and leaves a thread for 2 s (the
       web-platform tests' harness). Found at M35.
- [ ] G137 Startup past the window: the session's toolbar needs the
       fonts and the window is made after the session, so the browser
       waits for its font scan (about 17 ms) before the window rather
       than while it opens; a renderer takes 26 ms to reach `main`.
       Found at M35.
- [ ] G138 An index of fragments by node: a change that only repaints
       walks the layout twice to find and write its fragments, 1.05 ms
       on the 1,000-paragraph page. Found at M35.
- [ ] G139 Pagination over relative fragments: it makes the tree
       absolute and relative again by two walks, 3.1 -> 4.1 ms of the
       media bench's print at M35 (T4.3's exception), the print's
       layout, pagination and paint 54 -> 37 ms. Found at M35.
- [ ] G140 TodoMVC's frame after its 100 items are deleted, 2.94 ->
       3.39 ms at M35 by turns (layout 0.10 -> 0.22 ms, raster 2.82 ->
       3.21 ms; T4.3's exception), the cause not found. Found at M35.
- [ ] G141 An opacity on 1,000 paragraphs rasterizes the same display
       lists 1.3 ms slower (4.8 -> 6.0 ms) once its fragments share the
       cascade's styles rather than copy them, the frame 22.8 -> 15.4 ms;
       the allocator's state, not found further (T4.3's exception).
       Found at M35.
- [ ] G142 A table of 1,000 rows: a cell's text edited is a 19.5 ms
       frame at M35, its layout visiting every cell to take it from the
       cache; its class toggled 47.3 ms, its 5,002 elements restyled and
       the table laid out again. The table's grid kept between passes,
       and a restyle that keeps what a class cannot reach. Found at M35.
- [ ] G143 A box with generated content, a first letter or a first line
       in its subtree is built again at every pass (M35's box tree kept
       passes over them): a paragraph appended to the pseudo benchmark's
       page with every pseudo-element styled, 27.2 ms. Found at M35.
- [ ] G144 On macOS (CI's runners), once in a week's runs,
       `workers/interfaces/WorkerUtils/importScripts/report-error-setTimeout-same-origin.sub.any.worker.html`
       reported ERROR: the SyntaxError it means to raise taken by the
       worker's own harness for an uncaught one, though the test allows
       them. Not reproduced. Found at M35. Seen again at M37 and M38
       (`report-error-same-origin`, `report-error-setTimeout-cross-origin`,
       ERROR the same way).
- [ ] G145 DevTools' sources panel and debugger (T4's fourth tool):
       breakpoints, stepping, scopes and source maps need QuickJS-ng's
       debugger interface, which `rquickjs` does not expose. Found at
       M36.
- [ ] G146 DevTools' performance panel (T4's fifth tool): the frame
       statistics M13 keeps are not recorded over time. Found at M36.
- [ ] G147 The DevTools panel undocked into a window of its own,
       resized by a drag, or docked at the side: the window is one
       surface until M37's tabs and windows. Found at M36.
- [ ] G148 A site's storage evicted under pressure, and persistent
       storage (`navigator.storage.persist()`, which gives false): the
       profile does not evict. Found at M36.
- [ ] G149 IndexedDB in workers: a worker's global has no `indexedDB`,
       its host reaching no storage areas. Found at M36.
- [ ] G150 IndexedDB across realms: transactions of two realms of one
       origin (frames in one renderer) are not ordered against each
       other; `versionchange` is told to the connections of the same
       realm alone; `blocked` is fired but the upgrade goes on rather
       than wait. Found at M36.
- [ ] G151 An IndexedDB string key's lone surrogates become U+FFFD as
       the key crosses to the store as JSON. Found at M36.
- [ ] G152 A console call written over several lines is placed at its
       last line (QuickJS's place for a call), where the reference
       browser places it at its first. Found at M36.
- [ ] G153 A console call in a `catch` whose heap is still spent may
       itself run out of memory (its previews are the bindings' script);
       it falls back to its text alone. Found at M36.
- [ ] G154 The styles pane counts an invalid declaration as setting its
       longhands, so it marks the earlier ones it would override as
       overridden. Found at M36.
- [ ] G155 The element highlight resolves percentages of margins and
       padding against the border box's width and takes auto margins as
       0, where the reference draws the used values. Found at M36.
- [ ] G156 The network log is kept across navigations (the reference's
       "preserve log" on, with no switch): the new document's request
       comes before the router knows of the navigation. Found at M36.
- [ ] G157 The storage panel shows an IndexedDB value as the structured
       clone's wire text, not as a preview. Found at M36.
- [ ] G158 `navigator.storage` is defined on every window's
       `navigator`, not only a secure context's, and a worker has none.
       Found at M36.
- [x] G159 `getComputedStyle` (and so the computed pane) lacks
       properties `serialize::COMPUTED_PROPERTIES` does not list,
       `text-decoration` among them. Found at M36. Done in gap batch D
       (D66).
- [ ] G160 A console argument's preview may run a `Proxy`'s traps (the
       page's own code, under its budget); getters are not run. Found at
       M36.
- [ ] G161 The element tree's updates are coarse: a change of the
       document is told once and the panel reads again all it has open,
       rather than the changed nodes' parents. Found at M36.
- [ ] G162 A console call costs about 17us (a thousand 17.6 ms, 1.06 ms
       before M36): its stack for its place and its arguments' previews
       are made by the bindings' script at every call. Previews made by
       a native, or only while the panel is open with the text kept
       otherwise (T4.3's exception). Found at M36.
- [x] G163 A realm made 5.55 -> 6.42 ms at M36 (a worker's start 7.21
       -> 7.93 ms): the bindings' 81 KB more script (the console,
       IndexedDB, `navigator.storage`) run in every realm. Interfaces
       made when first reached (T4.3's exception). Found at M36. Done in
       gap batch D (D64).
- [ ] G164 A tab discarded past `MAX_ALL_RENDERERS` keeps its URL and
       title, not its history or its `sessionStorage`, as the reference
       browser's does. Found at M37.
- [ ] G165 QuickJS checks a script's native stack against where its
       runtime began (rquickjs refreshes it only with its `parallel`
       feature): a deep caller can make a script's stack overflow early.
       Found at M37. At M38 Windows CI's timing ran a sandboxed frame's
       script out of it in a debug build, whose frames are larger; a
       debug build now has twice the stack (512 KiB).
- [ ] G166 Tabs a page opens are `noopener`: `window.open` gives back
       `null`, `opener` is `null`, no `sessionStorage` copy, no referrer;
       a form posted to a new tab is posted in the tab itself. Found at
       M37.
- [ ] G167 A renderer reports a tab its page opens with the activation
       it keeps: a compromised one opens tabs of the web without the
       user (bounded by `MAX_OPENING`). Found at M37.
- [ ] G168 The one-process build holds a download whole in memory
       before saving it. Found at M37.
- [ ] G169 A download is decided by the response's head alone: one a
       renderer sniffs to be binary (no `Content-Type`) is shown, not
       saved. Found at M37.
- [ ] G170 Downloads go to `%USERPROFILE%\Downloads` (or `~/Downloads`),
       not the known folder where the user moved it. Found at M37.
- [ ] G171 `blob:` URLs (`URL.createObjectURL`) and so downloads made by
       a page's script. Found at M37. The URLs are G68's, done in gap
       batch A; a navigation to one and the downloads remain here.
- [ ] G172 The downloads list is not kept in the profile. Found at M37.
- [ ] G173 Workers' `navigator.languages` stays `en-US`. Found at M37.
- [ ] G174 The status bubble and the permission bar stay light in the
       dark appearance. Found at M37.
- [ ] G175 `about:mirel`'s demonstrations have an opaque origin, so the
       to-do list kept in IndexedDB is not among them. Found at M37.
- [ ] G176 A frame whose renderer stopped has no "Try again": its page
       takes no input. Found at M37.
- [ ] G177 Several windows: the session restored is the tabs of the
       window that changed last; the renderers' budget is shared
       evenly, not by use; renderer numbers start again in each
       context. Found at M37.
- [ ] G178 A profile open in another browser process is refused, not
       handed to it with the request. Found at M37.
- [ ] G179 The windows' event handling (the shell's `Browser`) has no
       test of its own: the session tests stop at the session. Found at
       M37.
- [ ] G180 A name under `.localhost` goes to the system's resolver
       (about 260 ms on Windows, and possibly the network's DNS), where
       browsers answer `localhost` and its subdomains with loopback
       themselves (RFC 6761). Found at M38.
- [ ] G181 The preload scanner and its preloads run on the engine's
       thread: about 17 us a preload, a page of 100 sheets a server
       answers at once 7.0 -> 8.7 ms (T4.3's exception). The scanner on
       a thread of its own, and preloads issued in a batch. Found at M38.
- [ ] G182 A use of a cached response is not written to the profile:
       across a restart, the least recently used are told by when they
       were stored or freshened. Found at M38.
- [ ] G183 `HTMLLinkElement.as` reflects any string rather than the
       known values alone; `<link rel=preload>` as `font`, `fetch`,
       `track` and the others is not preloaded (the engine fetches no
       fonts; a script's `fetch()` carries its own init). Found at M38.
- [ ] G184 `MessagePort`s do not cross to or from a service worker
       (a `DataCloneError`), and a page's messages from its service
       workers are dispatched at once, not held until
       `startMessages()`, `onmessage` or its load. Found at M39.
- [ ] G185 A service worker's version keeps no policies of its own:
       its script's Content Security Policy and referrer policy are
       not kept, and it runs under none. Found at M39.
- [ ] G186 What a service worker is not given: a synchronous
       `XMLHttpRequest`'s request and a dedicated worker's; dedicated
       workers are not clients, nor do `about:blank` and `srcdoc`
       frames take their parent's controller. Found at M39.
- [ ] G187 Worker renderers are not counted toward
       `MAX_ALL_RENDERERS`: each site with a running version has one.
       Found at M39.
- [ ] G188 A renderer's document's client id is the browser's, given at
       its commit, not the `resultingClientId` its navigation's
       `FetchEvent` had (in one process they are the same). Found at
       M39.
- [ ] G189 DevTools for service workers: "Update" and "Stop" in the
       storage panel, a registration's clients, a version's console
       (it goes nowhere), and the network panel's mark of a response
       a worker gave. Found at M39.
- [ ] G190 The web-platform tests' `service-workers` directory is not
       run: its tests are testharness.js tests against wptserve's
       handlers, neither of which the runner has. Found at M39.
- [ ] G191 A service worker's response has no bound of its own: its
       realm's heap holds it, and `ipc::MAX_MESSAGE` from a worker
       renderer. Found at M39.
- [ ] G192 VP8 and VP9: no decoder of them in Rust is mature enough
       for untrusted bytes (D36); `canPlayType()` says `""` of them.
       Most of WPT's media element tests play H.264 or VP9. Found at
       M40.
- [ ] G193 Media Source Extensions (`MediaSource`, `SourceBuffer`) and
       WebCodecs, each a milestone's. Found at M40.
- [ ] G194 `AudioWorklet` and `ScriptProcessorNode`: script on the
       rendering thread, a realm of its own there. Found at M40.
- [ ] G195 Web Audio's devices and space: the HRTF panning model (its
       impulse responses are the reference's data), `setSinkId()` and
       choosing a device, and a device of more than two channels
       (stereo is played to it). Found at M40.
- [ ] G196 Text tracks: `<track>`, WebVTT, `TextTrack` and its cues,
       `TrackEvent`, `textTracks` beyond an empty list. Found at M40.
- [ ] G197 Fullscreen, picture-in-picture, `requestVideoFrameCallback()`,
       `getVideoPlaybackQuality()`, `audioTracks` and `videoTracks`.
       Found at M40.
- [ ] G198 `preservesPitch` is kept and reflected but has no effect:
       sound at another rate moves its pitch. Found at M40.
- [ ] G199 The operating system's media controls (Windows's System
       Media Transport Controls, macOS's Now Playing) and media keys
       pressed while another window has focus. Found at M40.
- [ ] G200 Audio output on macOS and Linux (CoreAudio, PulseAudio or
       ALSA): their mixer's sink keeps time by the system's clock and
       plays nothing. Found at M40.
- [ ] G201 A media panel in DevTools: a pipeline's state and the
       decoders' figures. Found at M40.
- [ ] G202 The media element's resource selection runs whole when
       invoked, or when the engine hears a script's change after the
       script, rather than awaiting a stable state: `networkState` and
       the events' order differ from the standard's in about twenty of
       WPT's tests. Found at M40.
- [ ] G203 Web Audio against WPT: a buffer source's loops with a
       duration, a negative `playbackRate`, sub-sample starts and
       stitching, a start with no buffer, its buffer read as it renders
       rather than acquired when set (and settable twice); `AudioParam`
       events in the past and a cancelled curve; an oscillator detuned
       past Nyquist not silenced; `renderSizeHint`, `playbackStats` and
       incremental `startRendering()`; `decodeAudioData()` of a detached
       buffer a `TypeError`; the compressor's numbers, which follow the
       standard's outline, not the reference's kernel. Found at M40.
- [ ] G204 Media's loose ends: a 5.1 WAV is not decoded; a `<source>`'s
       media query is not matched again as the environment changes; no
       FLAC fixture (one written here was refused by the reference's
       demuxer and by `symphonia`'s alike); seven of WPT's tests fail
       undiagnosed; a renderer's own process sending its sound,
       and WASAPI, are covered by no test (CI's runners have no
       device). Found at M40.
- [ ] G205 A direct channel and shared memory between renderers and
       the GPU process: requests are relayed by the browser and their
       bytes copied. Found at M41.
- [ ] G206 WebGL and WebGPU in workers: `navigator.gpu` there, and
       their contexts on an `OffscreenCanvas` in a worker (null now).
       Found at M41.
- [ ] G207 WebGL 2's transform feedback (its objects exist; beginning
       it is `INVALID_OPERATION`) and WebGPU's timestamp queries.
       Found at M41.
- [ ] G208 WebGL's extensions past those named: compressed formats other
       than S3TC, `EXT_disjoint_timer_query`, `WEBGL_multi_draw`,
       `OVR_multiview2`, `KHR_parallel_shader_compile`,
       `WEBGL_debug_renderer_info`, `WEBGL_debug_shaders`. Found at M41.
- [ ] G209 WebXR (`xrCompatible` is always false), and a GPU panel in
       DevTools. Found at M41.
- [ ] G210 WebGPU's loose ends: optional features past those `wgpu`
       gives on the adapter; HDR canvases (`toneMapping` `"extended"`);
       the standard's per-stage storage limits
       (`maxStorageBuffersInVertexStage` and the like), which `wgpu`
       has not; external textures; `copyExternalImageToTexture` into
       formats other than rgba8unorm and bgra8unorm; objects a page lets
       go dropped only when their document goes; an uncaptured error
       not said in the console. Found at M41.
- [ ] G211 WebGL's textures' loose ends: `UNPACK_COLORSPACE_CONVERSION`
       (images are not converted), RGB DXT1's transparent texels, a
       depth texture sampled in WebGL 1 as (d, 0, 0, 1), depth uploads
       with data in 16 bits only, 3D mipmaps from every other slice,
       stencil blits, multisampled depth blits, compressed uploads from
       a pixel unpack buffer. Found at M41.
- [ ] G212 WebGL's context loss: a context lost with the GPU process
       fails its draws quietly until its next call; `restoreContext()`
       restores a context whose lost event's default was not prevented.
       Found at M41.
- [ ] G213 GLSL ES's loose ends: gradients of shadow samplers (level 0),
       `row_major` inside structs of blocks, integer textures' wrap
       modes (clamped), samplers in structs; the preprocessor's
       character set in skipped lines, a comment before `#version`, a
       line continuation in a comment; sequence operators on arrays.
       Found at M41.
- [ ] G214 The Khronos WebGL suite past the subset: framebuffer
       attachment queries and completeness rules the engine does not
       check, a vertex array's buffers kept after their deletion, a WebGL
       canvas drawn into a 2D canvas with and without
       `preserveDrawingBuffer`, an `<img>`'s rendered width (its box's),
       and the suite's other 727 tests and the WebGPU CTS's other
       queries, run in CI on a GPU. Found at M41.
- [ ] G215 The engine's GPU tests share one GPU service thread in the
       test process, as pages share the GPU process: under load (runs of
       70-105 s against 45) a page's `readPixels` waits behind other
       tests' work past its test's 30 s (M41's acceptance pages, 3 of 15
       loaded runs). The WebGPU CTS subset flips subtests too (mapAsync,
       labels, buffer creation, bind groups, error scopes): 3 of 6 runs
       at M41's last commit, 2 of 5 in gap batch A. Found after M41.
- [ ] G216 `BroadcastChannel` in workers: a dedicated worker's global
       has none (gap batch A gave documents theirs, D46), so the worker
       halves of WPT's channel tests fail. Found in gap batch A.
- [ ] G217 `getComputedStyle`'s `background-image`: a `url()` is given
       made absolute, but a gradient layer reads `none`. Found in gap
       batch A.
- [ ] G218 A renderer's console lines of a document navigated away
       while it is still loading are lost: its scripts go before their
       lines are taken. Found in gap batch A.
- [ ] G219 IntersectionObserver's edges: v2's `trackVisibility` (no
       occlusion test, `isVisible` always false), a frame's target
       against the top-level viewport, roots scrolled by script
       (`scrollTop`, G46) or by `overflow-x`/`overflow-y` alone (no
       longhands, M10's stated gap), a root margin's rounding, and the
       root bounds of an unclipped root or one that is not the
       target's containing block. Found in gap batch A.
- [ ] G220 The window's named properties as Web IDL has them: gap batch
       A defines accessors on the window (D44 as corrected), so `in`,
       own-property checks and `Window.prototype` see them where the
       named properties object would not, several matches are a
       snapshot rather than a live collection, and a name never shadows
       a frame's. Found in gap batch A.
- [ ] G221 ResizeObserver's edges: an inline or `display: none` target
       observed at 0x0, fragments, vertical writing modes, scrollbars
       taken from the content box, SVG boxes, `zoom`, and an error in
       the observation loop's depth. Found in gap batch A.
- [ ] G222 Idle callbacks' deadlines: a callback's `timeout` while the
       event loop is busy, and a deadline shortened by a frame or timer
       asked for from inside a callback. Found in gap batch A.
- [ ] G223 A `blob:` URL is resolved when a worker's script is fetched,
       not when `new Worker()` or `importScripts()` parses it: revoked
       at once after, it is gone (the URL Standard binds the entry at
       parse time). Found in gap batch A.
- [x] G224 Relative colour syntax (`rgb(from red r g b)` and the
       other functions' `from`) and Color 5's `contrast-color()`, and
       `color()`'s custom profiles (`@color-profile`). Found in gap
       batch E (its note's section 2).
       Done in gap batch H (D78).
- [ ] G225 Gamut mapping: a colour past sRGB is clipped channel by
       channel when drawn, as the reference browser draws it, not
       mapped by OKLCH chroma reduction as css-color-4 section 13 asks
       (`lch(100% 110 60)` should be white). Found in gap batch E.
- [x] G226 `currentcolor` kept as a keyword in computed values: it is
       resolved when a colour computes (D48), so a property that
       inherits a value holding it explicitly (`background-color:
       inherit` under a `color-mix()` with `currentcolor`) takes the
       parent's colour, not its own. Found in gap batch E. Done in gap
       batch D (D66).
- [ ] G227 `backdrop-filter`. Found in gap batch E (its note's section
       2).
- [x] G228 Infinite and NaN calculations kept as such where the value
       is serialized (`calc(infinity)`, `oklch(0.5 calc(infinity) 0)`),
       and a relative length in a colour's component (`sign(1em -
       10px)`), which needs the element's lengths when the colour
       computes; the engine clamps the first and refuses the second.
       Found in gap batch E.
       Done in gap batch H (D78).
- [ ] G229 A box out of flow inside an opacity group is clipped by an
       overflow clip between it and the group that its containing
       block is outside of (CSS2 11.1.1): the clip chain of a group's
       members. Found in gap batch E (css-color's
       `clip-opacity-out-of-flow`).
- [x] G230 `display: contents`, `ruby`, `run-in` and `math`. Found in
       gap batch E (its note's section 2).
       Done in gap batch H (D77); `run-in` refused, as the reference
       browser refuses it.
- [ ] G231 Rounded corners past what gap batch E draws: dashes and dots
       along a corner, outlines following `border-radius`, hit testing
       by the curve, and a corner's inner radius larger than the box
       inside it (the reference browsers clip there differently).
       Found in gap batch E (its note's section 2).
- [x] G232 `getComputedStyle`'s gradients: `background-image` and
       `border-image-source` with a gradient serialize as nothing
       (G159's largest part, some 1,100 WPT subtests). Found in gap
       batch E. Done in gap batch D (D66).
- [ ] G233 `calc-size()` and `interpolate-size`: sizes to and from
       `auto` and the other intrinsic keywords, in layout and in
       interpolation (some 3,300 WPT subtests). Found in gap batch H
       (step 13, capped).
- [ ] G234 Animation triggers' behaviour: `TimelineTrigger` and
       `AnimationTrigger`, and animations held and played by
       `animation-trigger` and `timeline-trigger` with their ranges,
       which parse and compute already. Found in gap batch H (step 12,
       capped).
- [ ] G235 `overlay` and the top layer together: the cascade is given
       the top layer (`style::TopLayer`) nowhere yet, so an element
       leaving the top layer goes at once rather than when an
       `allow-discrete` transition of `overlay` ends. Found in gap
       batch H (step 13, capped).
- [ ] G236 What scroll-driven animations still lack: timeline-range
       keyframe selectors (`entry 0%`), sticky subjects of view
       timelines, timelines declared on `::before` and `::after`, the
       quirks-mode `body` as a scroll timeline's source, and the main
       page's `document.compatMode`, always `CSS1Compat`. Found in gap
       batch H (step 12, capped).
- [ ] G237 CSS anchor positioning: `anchor-name`, `position-anchor`,
       `anchor()`, `anchor-size()`, `position-area`, `position-try` and a
       popover's implicit anchor, none of which the engine has;
       `container-type: anchored` answers as for an element not anchor
       positioned. Found in gap batch H.
- [ ] G238 `unicode-bidi` in layout: `isolate`, `embed`, `bidi-override`,
       `isolate-override` and `plaintext` acting on the bidirectional
       algorithm, which computes them only, so that `<bdo>` overrides.
       Found in gap batch H.
- [ ] G239 `field-sizing` (content-sized form controls) and
       `overflow-clip-margin`. Found in gap batch H.
- [ ] G240 `element.pseudo()` and `CSSPseudoElement`; the highlight
       pseudo-elements past `::selection` and `::highlight()`
       (`::target-text`, `::spelling-error`, `::grammar-error`,
       `::search-text`), which parse and match nothing; and
       `getComputedStyle` of the form controls' pseudo-elements, the
       rest of G12. Found in gap batch H.
- [ ] G241 Positioning's corners: absolutely positioned replaced
       elements' minimum and maximum sizes, `position: relative` on
       table parts and in inline containing blocks, inline-level
       absolute boxes' static positions beside floats, and sticky boxes
       nested, in inlines, transformed, on the root scroller and
       scrolled to by focus. Found in gap batch H.
- [ ] G242 Buttons: their content centred and their `display` variants
       as the reference browser lays them out. Found in gap batch H.
- [ ] G243 Markers of `::before` and `::after` list items
       (`::before::marker`), and a marker's hit area as tall as its
       line. Found in gap batch H.
- [ ] G244 Scroll anchoring (CSS Scroll Anchoring 1), and the viewport's
       scrollbar taking room. Found in gap batch H.
- [ ] G245 The reftests of `css/css-position`, `html/rendering` and
       `css/css-pseudo` whose expected failures say what differs rather
       than a cause diagnosed. Found in gap batch H.
- [ ] G246 Some 230 expected WPT failures whose reasons named gap
       batch H's steps, which the batch built, and which still fail:
       each now says what the test sees and cites this gap, its cause
       to be found. Found in gap batch H.
- [x] G247 What gap batch H costs: T4.3 against 13b332993 found the
       first frame's style of a gallery of 1000 figures 2.4 times as
       slow (5.1 to 12.3 ms), of a grid of 1000 cards 1.8 times, a table
       of 1000 rows built by a script twice as slow (97 to 191 ms), the
       layout of paragraphs appended one a frame 1.7 times, and a page
       of 110 scripts 1.6 times; the per-element and per-node work the
       batch added (pseudo-element targets, container and `:has()`
       bookkeeping, shadow scoping, custom element reactions, tree
       groups) to be made free where a page needs none of it. The
       medians are in the T4.3 run of the batch. Found in gap batch H's
       acceptance, left by the maintainer's word. Done: five steps
       taken by the hooks' timing (`docs/perf-budgets.md`, "Gap batch H
       (G247)"), the rows still past 10% written there by cause, the
       features' own costs measured by the `features` bench.
- [ ] G248 Six WPT tests that pass or fail by the machine's timing, each
       `either:` until found: in `execution-timing/077.html` two async
       `data:` scripts run as their fetches end, which can end out of
       order where the reference browser's end as they were asked
       (Linux, once in nine nights); in
       `mediaElementAudioSourceToScriptProcessorTest.html` the
       comparison 50 ms after `ended` can come before the script
       processor's last buffer or two (macOS, three in nine); in
       `audio_loop_base.html` the runner's ten seconds of page time can
       pass before the audio, played at the real clock, loops twice
       (always when run alone), as in `audio_loop_seek_to_eos.html`; in
       `WorkerPerformanceNow.html` a worker's `performance.now()` reads
       the real clock and the page's the runner's, which the worker can
       get ahead of (macOS); in
       `cross-origin-transfer-resizable-arraybuffer.html` the runner can
       find nothing left to wait for before the cross-origin frame has
       loaded (always here, never on CI's Windows runner). Found by CI's
       runs and the gate. track-active-cues.html too (2026-11-13), its
       whole test timed out twice in CI's last 200 runs (October,
       November), seventh of the ten: its video is H.264 and its `error`
       ends it, but the runner moves the page's clock on while no fetch
       is in flight, a frame at a time for the playing video, while the
       decoder's probe runs in real time; the engine telling the runner
       of a media resource still probed would let it hold the clock.
       Range-mutations-dataChange.html and all-prop-revert-layer.html
       timed out only under a gate's load, never in CI (some 13s both,
       alone or beside the engine's tests), and are not marked.
- [ ] G249 The fuzz targets that make a realm for every input, dom_api
       and script, take 0.8 and 0.5s an input under the address
       sanitizer (a one-byte input), against 0.03s for those that make
       none: their corpora load in half an hour or more (dom_api's 2,826
       inputs, minimized, 1,875s), so that five minutes of fuzzing at a
       batch's exit is mostly loading. The realm's bindings made lazily
       (G247) to shorten it; the realm is not to be shared between
       inputs. Found by G247's corpus minimization. Measured 2026-11-13
       (a 100-input sample of dom_api's corpus): 0.643s an input by
       default, 0.241s with ASAN_OPTIONS malloc_context_size=2 (MSVC's
       sanitizer unwinds 30 frames a malloc, most of the time; 0 and 1
       no faster, 4 at 0.346s), the fuzz runner's default now; the other
       allocator options nothing, a build without comparisons traced
       0.219s (dropped: it fuzzes worse). A one-byte input takes 0.19s
       of it, the two engines' realms made: the rest is the bindings
       made lazily. dom_api's corpus minimized again, 4,537 to 3,156
       inputs, loads in 779s, from some 48 minutes; script's, 220 to
       137, in 19s.
- [ ] G250 Node objects' groups held otherwise (D70): an object holds
       its tree's group and a group only its roots', so that a node a
       script makes and puts into another tree moves no object between
       groups. A script-built table's script stage is x1.42 its base's
       for it (`docs/perf-budgets.md`, "Gap batch H (G247)"), about 5us
       an insert of a fresh node. About two days, with the lifetime
       tests G247 added. Waits for the site sweep to say whether
       building the DOM from a script is what pages feel. Found by G247.
- [ ] G251 The GPU backend's frame of the grid garden page scrolled came
       out once, under a gate's load, with 3 pixels of a caption's glyph
       unlike the software backend's (at 455,385 to 455,387: ec e8 dc
       against 88 6a 3d), the equivalence test failing; alone it passed
       three times in three. Output that differs only under load is more
       likely the GPU path's own nondeterminism (a glyph atlas upload or
       cache raced, or a scroll offset read at another moment) than a
       test's timing: the test stays as it is, not quarantined. The
       images were kept from the run. Found by G247's gate. Looked at
       (2026-11-13): the three pixels are the page's brown background
       (8a6a3c) where the card's light fill (f3efe4) and a glyph's edge
       are, a colour nowhere near them: the card's layer was left partly
       transparent there, not a glyph drawn otherwise. Not made again: 3
       runs alone and 12 beside the engine's tests looping passed. A
       failing frame is now drawn again whole on the GPU, its layers and
       glyphs let go of, and the failure says whether that one matches,
       which tells a raced upload from a drawing that stays wrong.
- [x] G252 The differential tests' comparison with a fresh engine
       (`differential::compare_with_fresh`) carries the scroll offsets
       over, so that where a page's scroll containers rest (a snap, a
       `scroll-initial-target`) is never compared: an engine that failed
       to snap after a change drew as the fresh one did. The offsets to
       be compared, or the fresh engine's left its own; any difference
       that turns up looked at before the site sweep. Found by G247 (C's
       snapping test, which asserts the offsets itself). Done: after its
       frame the fresh engine's resting offsets (its targets, the
       viewport's and each scroll container's) are compared with the
       engine's, and which containers the user or a script has moved is
       carried over with the offsets, so that an initial target does not
       take them back. A fresh engine re-snaps an offset carried over at
       its frame, so a snap missed at once already drew otherwise; a
       smooth snap's did not, its pixels the engine's: that case is
       tested, and an engine that stops snapping after a change fails it
       in the comparison (rests at 70, a fresh engine at 60). No test of
       the engine's differs.
- [x] G253 A page's scripts recurse deep enough, and no page ends its
       renderer by recursion: `js::MAX_SCRIPT_STACK` was 256 KiB, fewer
       than a hundred frames (a call takes some 3.5 KiB, QuickJS's
       frame, measured); 16 MiB now, some 3,000 on Windows, the most
       `rquickjs` keeps a limit at (past it, none). Every thread that
       runs scripts has `engine::STACK_SIZE`, 40 MiB, its scripts' and
       16 MiB under them, half as much again as the deepest native work
       a script's call starts at its limit (measured in a debug build);
       a realm is made only where the thread says it has that
       (`js::remaining_stack`, the crate's second reviewed `unsafe`),
       none elsewhere. Shadow trees' slots let hosts nest past
       `dom::MAX_DEPTH` in the flat tree, and the boxes' recursion ended
       the process: boxes are built to that depth of the flat tree and
       nest no deeper than `layout::MAX_BOX_DEPTH`. Every other walk of
       such a page ends or throws (tested). If a page needs browsers'
       ten thousand frames, QuickJS's limit set past `rquickjs` is the
       lever. Found by G247 (D1 tipped `scope-deep.html` on CI).
- [x] G254 An animated or transitioned property that no child inherits
       and that changes no layout costs a restyle of the element's
       subtree and a layout at every frame: a `border-color` animation
       on 1,000 cards restyles 3,002 elements and lays out 4,005 boxes a
       frame, some 86us an element (the base does the same). A hover's
       colour transition on a long page relays it out at each frame.
       Descendants restyled only when what they can depend on changed
       (an inherited property, a custom property, the font size);
       colours alone (`color`, `background-color`, the borders',
       outline's and decoration's colours, a shadow's colour, `fill`,
       `stroke`) repainted without a layout. Differential tests of each,
       a layout-changing animation still laid out, one hovered link one
       element restyled and no box laid out. Taken out of the freeze by
       the lead: hovers on every site meet it. Found by G247. Done in
       part: an element's children are restyled for a change of it only
       when they can read it (what they inherit, its display, whether it
       is rendered, or anything for a child that inherits explicitly); a
       border colour's animation on a card of two children restyles 1
       element a frame, not 3. Measured, a hover's colour transition
       restyles 1 element and lays out its 4 boxes' chain a frame, not
       the page; drawing colours without a layout is deferred
       (`docs/perf-budgets.md`).

- [ ] G255 Web Crypto: `crypto.subtle`, `SubtleCrypto` and `CryptoKey`
       over aws-lc-rs (docs/design/webcrypto.md). Taken out of the freeze
       by the lead as a beta blocker: Proton, the user's mail, refuses a
       browser without it, and 1Password needs it. First push: the gate
       and Proton's load-time steps (digests, AES-GCM, HMAC, HKDF,
       PBKDF2, RSASSA public keys); the rest of Chrome 157's algorithms,
       wrapping, a key's structured clone, Wycheproof and WPT to come.
       After step 7: MLKEM768-X25519, the hybrid KEM Chrome 158 ships
       (X-Wing: ML-KEM-768 and X25519, a SHA3-256 combiner, its 32-byte
       seed expanded by SHAKE256), a NotSupportedError until then (step
       5c's ruling); SHAKE256 by one native call, aws-lc-rs 1.18.1 having
       none (approved by the lead), held to WPT's hybrid_kem_vectors.js
       and the X-Wing draft's vectors.
- [ ] G256 The GPU's work for a page is unbounded: a draw may ask for
       2^31-1 instances, and a shader may loop as long as it likes, which
       on Windows ends in the driver's reset (TDR), the user's whole
       screen blanked, not only the tab. Chrome's GPU process has a
       watchdog thread, which ends it and starts another when a task runs
       past its time (about 10 s), and ANGLE and Dawn hold a draw's and a
       submission's work to limits of their own. Found by the WebGL fuzz
       target's timeout (CI 47696468229, 2026-12-07); the lead's ruling:
       mid-high, after the dogfood items and before extensions. The
       watchdog covers the loader's turn too (render::gpu::loader_turn,
       2026-12-08): a driver stuck making an instance, looking for an
       adapter or opening a device holds it, and every other device
       asked for in that process waits behind it.
       Step 1 done (2026-12-11): the browser's relay watches the GPU
       process, which says each batch handled; one that leaves a batch
       unanswered 10 s of waking time, idle, or 30 s at work, is ended
       as a crash would end it (time asleep not counted), and the
       loader's turn is waited for 10 s at most by a page's adapter or
       device. Left: step 2, the work bounded (draw counts, shader
       loops) and a device lost to a driver reset made a context lost.
- [ ] G257 CSS masks: `mask-image` (and `-webkit-mask-image`), with
       `mask-size`, `mask-position`, `mask-repeat` and `mask-mode`, are
       neither parsed nor painted, so an element meant to fade shows
       whole. Plex's hero fades its posters and its backdrop with
       `-webkit-mask-image: linear-gradient(...)` (five rules at least),
       which Mirel draws full-bright with a hard edge (dogfood journeys,
       2026-12-07). A mask is a group composited through the image's
       alpha (or luminance), as D51's rounded clips and D52's filters
       already composite groups. The lead's ruling (2026-12-08): after
       G256, before G227.
- [x] G258 A frame drawn from the last one could differ from a whole
       raster, leaving stale pixels until the next whole frame: in and
       around filtered, turned and masked groups. Widening the random
       edit test found it (2026-12-09); six causes, each shrunk to a
       minimal list and fixed in render:
       (1) a group drawn in its own coordinates, or a layer kept whole,
       took its items' reach without what the filters around them
       carry (a drop shadow cut at its pixmap's edge);
       (2) a filtered group's scratch was cut to the region being
       redrawn, and a path across that edge anti-aliased otherwise;
       (3) a masked group's scratch, sized by its items, cut the
       mask's clip where an item far off put the edge;
       (4) a clip's end inside a masked group popped the mask's clip,
       where damage took the group's own clips as its floor;
       (5) a shadow's reach under a turned group was taken along the
       group's axes, not its whole length through the turn;
       (6) a layer's transition was not grown by the filters around
       it, and an item a part of a pixel short of a clip's edge was
       no damage though both draw in that pixel.
       Every group's scratch is now placed by one function,
       render::group_scratch, from the group and its clip alone,
       never the region a redraw asks for. Tests: the minimal lists,
       a random test whose edits land inside filtered, turned and
       masked groups made on purpose, a check that two redraw regions
       place every scratch alike, one that an item put in a group
       changes only what damage says, and shadows under random turned
       and skewed matrices. 300 seeds in CI; 5,000 run by hand
       (MIREL_RENDER_SEEDS, MIREL_RENDER_CLASSIFY) left only G259's
       two classes.
- [ ] G259 Pixels that depend on where a scratch or a layer begins. A
       turned group drawn in its own coordinates, and a layer kept
       whole, are placed where their items reach; an item put in or
       taken out elsewhere moves that origin, and what is resampled
       through it moves with it: a turned group inside samples its
       texels a last bit elsewhere (a stale pixel a level apart,
       random edits' seed 602), and a pattern in a turned will-change
       layer made again at another origin comes out elsewhere, 255
       levels apart (damaged, so not stale, but it jumps; an item put
       in, seed 2119). Both are tests marked to fail until this is
       fixed (render, g259_*). The idea: origins snapped to a fixed
       grid in the layer's own coordinates, so that a reach which
       grows moves the origin by whole grid steps or not at all, with
       an audit of what resampling reads from the origin. First step
       (the lead, 2026-12-09): measure whether any of the 71
       will-change layers holding a pattern on GitHub's repository
       page (the only daily-site page with such a layer, replays)
       lies at a fraction of a pixel; if none does, this drops behind
       G256. Otherwise after item 3 (c) and item 4, ahead of G256.
       Measured (2026-12-11, replay): all 71 do, at x -0.308, +0.04
       and +0.2 of a pixel (y whole), none turned, none animating.
       What they cost: 36 ms a load, 22.3 ms of composites (124,
       578,000 pixels resampled) and 13.8 ms of updates (45 rasters),
       in 5 of the window's 34 frames: 22% of that page's 162 ms of
       raster, under 0.5% of github.com's paint. The jump of 255
       levels needs a turned will-change layer holding a pattern with
       an item put in beside it, which these are not. The lead's
       ruling: exactness alone, after G256.
- [ ] G260 SubtleCrypto.supports and an AES-KW wrap of an HMAC key
       whose raw bytes are no multiple of 8 of 16 or more (an HMAC key
       of 1 to 15 bytes, or of 100 bits): `supports` says the wrap
       works, the oracle finds no wrap that does. AES-KW takes whole
       multiples of 8 bytes, 16 or more; a JWK's text is as long as its
       usages make it. Either `supports` is too generous there or the
       oracle, which tries one usage set per key, is still short of a
       key that wraps. Found while fixing the nightly's crypto_supports
       crash (CI 48367919447, 2026-12-09); the oracle leaves the case
       out, counted, until this is settled, and a test marked to fail
       (crypto, g260_*) says when it is. The lead's ruling: after item 3
       (c).
- [ ] G261 A blurred shadow whose box is resized is damaged whole. A
       wide shadow's coverage is worked out on a coarse grid whose
       origin is the shape's reach, and kept whole keyed by the shape
       (shadow::shadow_coverage, worked_out_coarse), so a box resized
       at one edge moves the grid, and the blur's sums come out a last
       bit apart everywhere, not only near the edge moved: no strips
       of it can be drawn again to the bit. On the Verge's third frame
       (replays, 2026-12-10) one sigma 20 shadow whose box went from
       557 to 341 pixels tall, below the fold, damages about 368,000
       pixels, two of the four tiles drawn whole for 3% of the pixels
       changed. The idea: the grid and the kept coverage anchored to
       the raster's own coordinates, so that a shape's edges move the
       work near them alone, with a test that strips of a resized
       shadow redrawn are a whole raster's. The risk: Plex's cards
       share kept coverage by shape (29 s of a 33 s load before it),
       which anchoring must keep. The lead's ruling: after G260.
- [ ] G262 An SVG's text is drawn in the engine's own fonts alone. The
       render tree shapes `<text>` with the fonts the engine started
       with (`svg::text`, the collection's primary font at a size):
       neither `font-family` nor the document's `@font-face` faces
       reach it, so a page's SVG text in a web font is drawn in the
       default sans. Found 2026-12-10 while scoping the SVG trees'
       rebuilds (no font's load can change a tree today). The idea: the
       document's fonts, matched by the text's computed family, weight
       and style as layout's text is, and a face's load then making
       the trees that use it stale. Low priority: wrong rendering, but
       rare on the user's sites. The lead's ruling: after G261.
- [ ] G263 One stroke of GitHub's illustrations takes 80 ms to draw. Of
       the twelve shapes of each of the two (1280 by 840 and 1022 by 764
       pixels), one stroked shape is 81 to 87 ms of a whole drawing at
       1280 wide and 11 ms at 1022 (replays, 2026-12-10), the rest under
       13 ms together: a first paint pays it, and every drawing after a
       change before it. The idea: profile the stroker on it (dashes, the
       path's length, how finely its curves are flattened) and cut what
       it does that the pixels do not need. The lead's ruling: after
       G262.
       Note (2026-12-11): e250886bd's "frames in the window 639 ->
       1,977" are the sweep's counts of frames by what wanted each, a
       frame wanted twice counted twice, not frames drawn.
- [ ] G264 Frames are paced at a fixed 16 ms, not the display's
       refresh. A view draws at most once each 16 ms (renderer/host.rs,
       FRAME_INTERVAL) and when the browser has taken its last frame:
       on a 60 Hz display the browser's taking paces it, but a 120 or
       144 Hz display is held to 62.5 frames a second. The idea: the
       interval taken from the display the window is on (its refresh
       rate as the compositor reports it), changed when the window
       moves to another. Low priority. The lead's ruling: after G263.
- [x] G265 A laptop woken from sleep with input unanswered said its
       page unresponsive at once. The tab timed input the renderer had
       not taken on the session's clock, which on Windows runs on while
       the machine sleeps, so an hour asleep counted as an hour waited
       and the bar came up on the wake. Found while writing G256's watch
       (2026-12-11); the lead's ruling: user-visible on this laptop, done
       after G256 step 1 and before step 2. Done (2026-12-11): the GPU
       watch's late-look rule, shared (service::awake): while input is
       unanswered the tab looks at its clock each second, and a look
       more than 5 s after the last says the machine slept, so the
       input's 15 s begin again from the wake.
- [ ] G268 The GPU watch's tests run on real time: each sleeps and
       looks whether the watch ended the process, held to the lead's
       rule of 2026-12-11 (every time a second and three times from its
       bound) after CI's macOS runner ran a 200 ms sleep past a 300 ms
       bound (CI 48760939551). They take seconds each, and a runner held
       longer still fails them. The idea: the watch's ticks driven by the
       test as its clock is, each look one the test asks for and waits
       on, so that no test sleeps.

### Known gaps (not G items: the list is frozen)

Gaps found while the G list is frozen. Each becomes work only when the
site sweep or the dogfood sessions show a site breaking on it.

- Done 2026-12-05: `PromiseRejectionEvent`, and `unhandledrejection`
  and `rejectionhandled` fired as HTML 8.1.5.7 has them (the console's
  report only when no listener cancels). Without the interface, core-js
  takes a browser's Promise for a broken one and puts its own in its
  place; The Verge's ads then threw "Promise object expected".

- Done 2026-12-05: an `img`'s `loading=lazy`, held until its box nears
  the viewport (Chrome's 1250-pixel distance).

- A size container measured on one container pass and not the next:
  Proton's nine logo badges (`inline-flex aspect-square`, a 32-pixel
  `@container/logo-badge` with a `cqi` border on its image) had no size
  on alternate passes, and every layout went to the 64-pass bound. The
  passes now stop where they come round to earlier sizes (Proton:
  4,577 layouts to 368, 11 s of layout to 0.9 s), but why a badge
  goes unmeasured is not found: a page made of the same rules settles.
  Found 2026-12-05 on Proton's replay.

- `window.stop()` is missing: a script cannot stop its document's
  loads, nor its EventSources (WPT `xhr/open-after-stop`,
  `eventsource/eventsource-request-cancellation`). Found by G74.

- `getComputedStyle` returns a `url()` as written, not absolute, for
  inline `<style>` sheets and shadow trees' alike; Chrome resolves it
  against the sheet's base when parsing. Both paths are to be fixed
  together. Would matter to, say, a lazy-loader running `new URL()` on
  a computed `background-image`. Found by the G46 flush work.
- No test for `:target` after a hash navigation in the fast-path flush
  (G46): the flush tests' documents have no URL to navigate within.
  `:target` is element state, which the journal carries.
- A `<style>`'s sheet replaced (its text changed) reads, through the
  sheet object a script held, the rules of the sheet that replaced it:
  the native side finds a sheet by its owner, not its serial. The
  reference browser keeps the old sheet's rules. Found by the rule
  list's kept rules (bbc).
- A new tab can report its first, blank document loaded after its
  navigation began (`service::tab`): the browser shows it loaded for a
  moment before the page's own load. A state could carry the number of
  the navigation it is of. Found by CI's Linux run of a tab test
  (e6e406cf0, which waits for the page's title instead).
- The WebGPU CTS subset fails now and then on cases that differ from
  run to run (`error_scope:simple`, `labels`, buffer mapping), a flake
  older than the idle work: run alternately, HEAD and the change were
  each clean five and four times (2026-11-18). Cause unknown; it goes
  to the lead if CI's runs start failing on it.
- The 2D context's backing-store and `ImageData` size caps are the
  engine's own, not checked against Chrome's (backlog).
- Nested `:is()`/`&` matching is exponential in depth; a hostile page
  can hang its own renderer. (A rule nested twenty deep in lists of
  four, on a document nested as deep: 1.7 s at depth 20, doubling a
  level; the matcher keeps no memo of a list's answer for an element.
  To be fixed with style invalidation and matching, whose acceptance
  gains a fuzz case of matching depth.)
- An iframe a script inserts, reaches and removes in one task reads as
  open (`closed` false, its `parent`) for the rest of that task; from
  the next it reads as a removed frame's. Chrome's is closed at once.
  (Reached in the task that inserts it, it is its initial about:blank
  since G90 phase 3 (b)'s `blank_frame`, 2026-11-19.)
- A window a script holds follows its frame across navigations through
  the global its old document left (G90 phase 3, 2026-11-19), not one
  WindowProxy: the frame's own new `window` is another object; the
  held object keeps the old page's own `var` globals (of the holder's
  origin) and the language's, as its own keys; its prototype is the
  forwarder; a function of the old page reads the frame's current
  `document`, where Chrome's reads the old one; an object of the old
  page's realm that needs its document (a `DOMParser` made from it, its
  nodes) fails after ("the realm is gone"), where Chrome's still works
  (`docs/design/same-origin-frames.md`, "As built").
- A frame's initial about:blank's `Window` is not reused by the first
  document of its origin it navigates to (HTML's reuse of the initial
  about:blank's `Window`): listeners a script added to the blank's
  window before that load are lost, where Chrome keeps them (WPT
  xslt-strict-dynamic-blocked). The sweep counts each such loss
  (`blankWindowStateLost`), to rank it: HTML's model commits that first
  document into the blank's realm.
- A function of a removed frame's window that a script kept (the
  clean-realm pattern) answers as a detached window's for URL parsing,
  timers (an id, never fired) and promise-returning calls (rejected),
  but throws `InvalidStateError` for what needs its document, which
  Chrome's detached document still answers (its DOM, its `title`).
- An external script `document.write` puts in a document that
  `document.open()` opened does not block its parser: what is written
  after it runs before it has (an inline script calling a function it
  defines throws), where Chrome waits for it (WPT execution-timing
  071 and 101). The document's own load blocks as it should.
- A removed frame's window that a script kept answers as Chrome's does
  for `closed` (true), `parent`, `top` and `frameElement` (null) and
  `length` (0), but its `document`, `location` and the rest throw ("the
  realm is gone"), where Chrome keeps them readable with nothing
  running: windows do not outlive their documents until G90 phase 3's
  WindowProxy work (a known deviation, failing closed; 2026-11-19).
- `selectionchange` is not fired at the document when a script changes
  the selection (`getSelection().selectAllChildren(...)`), in a frame's
  realm made by its own script or as it is reached alike (found by the
  G90 phase 3 (b) behaviour battery, 2026-11-19).
- In a tab of renderers, a parent's `load` may fire before a frame of
  another site has committed its document in its own renderer (Chrome's
  waits for its frames): a script of the parent's at `load` then reaches
  the frame's initial about:blank, of its own origin, as Chrome would
  before the commit. A compatibility gap, not a security one: the blank
  is the parent's origin's (found by the adversarial framing test,
  2026-11-19).
- A node of a frame's document given to another document's method is
  refused with NotSupportedError, said on the console and counted by
  the sweep, until nodes move between documents (G90 phase 5); a
  frame's `requestAnimationFrame` callbacks run without their parent's
  document lent (phase 4), and one calling into its same-origin parent
  throws.
- QuickJS-ng js_parse_skip_parens_token leaves a pending SyntaxError;
  mitigated by clear_stale; not reported upstream, by the user's
  choice. (Its look past a parenthesized expression reads a regular
  expression after `)` as a division and gives up on what follows
  without clearing the error; left, a later `import()` failed with it,
  on Google Maps. A debug build panics for anything else pending where
  it clears.)

---

# 5. Cross-cutting tracks (never "done", run through every phase)

## T1 — Compatibility & testing
- [x] T1.1 WPT runner harness (pull web-platform-tests, run subset,
       triage UI) — **start at M4**, becomes the main compat driver by M17.
       Done 2026-10-03 (M17): `examples/wpt.rs` pulls a directory's tests
       by a rule of what the engine has; `tests/wpt.rs` runs reftests,
       check-layout tests and crashtests against `expectations.txt`, and
       writes `target/wpt/report.html`, with a failing reftest's render
       beside its reference's.
- [x] T1.2 Golden-rendering harness: fixed test pages -> frame buffers ->
       compare vs reference (Firefox) with tolerance; runs in CI.
       Done 2026-10-01 (M10.7) as `tests/reference.rs`: pages captured
       from a headless reference browser, Chrome rather than Firefox
       (the box model's note), compared byte for byte or within a
       tolerance a page declares; 132 pages at M31, 123 to 127 and
       132 run on the reference browser's virtual time, M27's two
       waiting for their fetches, M28's served over `http:` for its
       storage, and M31's waiting for its worker.
       It is one of the workspace's tests, which CI runs (`cargo
       test`) and the gate runs on the machine while CI's runs are
       stopped by the account's billing.
- [ ] T1.3 Adversarial test-site (built in-repo): every attack pattern
       gets a page; the suite must fail closed. Extended at M27, M33.
       Started 2026-10-11 (M27.7): `tests/security/cross-origin.html`,
       26 cross-origin reads that must learn nothing, run against a
       victim that allows nothing and one that allows the page by
       CORS (`loader/security_tests.rs`).
- [ ] T1.4 Top-100 crawl fixture: saved HAR + DOM snapshots of the top
       sites (refreshed quarterly), render-diff reports.
- [ ] T1.5 CI matrix: Windows/macOS/Linux, debug + release, single-
       process + multi-process (M34 on).

## T2 — Fuzzing
- [ ] T2.1 cargo-fuzz targets: `url_parse` (M14), `css_tokenize` (M3 —
       start now), `css_parse` (M3), `selector_parse` (M4),
       `html_tokenizer` + `html_parse` (M2), `font_data` (M1).
       Started 2026-10-01: `fuzz/` has `html_parse`, `css_stylesheet`
       (tokenizer, stylesheet and style attribute), `selector_parse`,
       `style_document` and `pipeline`; `mutation` since M13,
       `url_parse`, `encoding_decode`, `mime_sniff` and `http_response`
       since M14, `media_query` since M20, when `pipeline` began to
       paginate and print, `values` since M21, which holds math
       functions, substitution, typed `attr()`, counters and generated
       text to their bounds, and `animations` since M22, which holds
       easing functions, timing, interpolation and frames drawn at a
       series of times to theirs; `dom_api` since M25 (T2.4), and
       `input` since M26, which uses pages of controls through the
       engine's input, the engine's clock moved by hand, both compared
       with a fresh engine given the state no markup holds; `cookies`
       since M27, which holds every cookie a store keeps to the rules,
       the jar to its limits and the header to the cookies that match;
       `font_data` waits for its milestone.
- [ ] T2.2 Seed corpora from WPT + real-site captures; corpus committed.
- [ ] T2.3 Coverage-guided runs in CI nightly; crash → reproducer test
       before anything else. Since 2026-10-01 CI runs every target for a
       minute a push and half an hour weekly, the corpus carried in the
       actions cache (`media_query`, left out of the list at M20, and
       `values` joined it at M21, `animations` at M22).
- [x] T2.4 Structured fuzzing for the JS boundary (M24+): API call
       sequences, not just strings. Done 2026-10-10 (M25): the
       `dom_api` target, calls drawn from M25's surface written out as
       scripts, run as the page is parsed and after frames, the
       document validated and the frame held to a fresh engine's; in
       CI's matrix. M26 gave it events, listeners, timers, animation
       frames and the controls' state among its calls; M27 `fetch()`
       and XHR of `data:` URLs, settled after each run, the bodies and
       `document.cookie`.

## T3 — Security cadence
- [ ] T3.1 Quarterly dependency audit (`cargo audit`), pinned Cargo.lock,
       `cargo deny` (advisories + licenses).
- [x] T3.2 `unsafe` review gate: any PR adding `unsafe` carries a safety
       argument in code (enforced by convention + grep in CI).
       Done 2026-10-13 (M33.5): `#![forbid(unsafe_code)]` everywhere but
       the shell's platform module, each block argued, held by the
       shell's test and CI's grep.
- [ ] T3.3 `docs/security.md` updated with every milestone (threat model
       lives there from M33 on; before that, in architecture.md notes).
       Begun 2026-10-13 (M33.7): each milestone's documents step updates
       it.
- [x] T3.4 Secret-handling rule: no network egress anywhere except the
       `net` crate's fetch path. CI grep-enforced. Done 2026-10-02
       (M14): CI's check job fails when `TcpStream`, `UdpSocket`,
       `ToSocketAddrs` or `rustls` appears under `crates/` or `fuzz/`
       outside `crates/net`.

## T4 — Performance
- [x] T4.1 `docs/perf-budgets.md` exists from M13; every milestone exit
       includes the numbers. Done: written at M13, a section of
       numbers for every milestone since.
- [ ] T4.2 Criterion benches in-repo (`benches/`), run in CI, tracked.
       Half done: the benches are in-repo, plain binaries
       (`harness = false`) run by hand, their numbers kept in
       `docs/perf-budgets.md`; Criterion and CI runs are not.
- [x] T4.3 Regression rule: >10% regression on any tracked bench blocks
       exit (unless a written exception with a follow-up item). Done:
       applied at every milestone's exit since M15, the code before and
       after it timed by turns (`t43.sh`), each exception written in
       `docs/perf-budgets.md` with its follow-up.

## T5 — Documentation
- [ ] T5.1 architecture.md "Current state" updated every milestone
       (already the rule).
- [ ] T5.2 Every crate's module docs cite the spec sections implemented
       (M3 pattern: deviations documented in the module header).
- [ ] T5.3 ADRs: every D-register decision gets a short written record
       (context → options → choice → consequences) in `docs/adr/`.

## T6 — Release engineering
- [ ] T6.1 Versioning: semver on the workspace, changelog per milestone.
- [ ] T6.2 Signed release artifacts (Windows: code-sign when a cert is
       available; unsigned + hash-published before).
- [ ] T6.3 Auto-update (opt-in, delta or full) — T3-gated design.

---

# 6. Decision register

| ID | Decision | Trigger | Options (working lean) | Default lean |
|----|----------|---------|------------------------|--------------|
| D1 | JS engine | M24 | quickjs-ng / SpiderMonkey (mozjs) / V8 (rusty_v8) / Boa | quickjs-ng behind a `ScriptEngine` trait; trait designed for swap; decided at M24: QuickJS-ng 0.16.2 through `rquickjs` 0.14.0 in a leaf crate, `js`, behind its `ScriptEngine` and `Realm` traits, for its interrupt handler and heap limit, which Boa has not (see `docs/design/scripting.md`) |
| D2 | Renderer sandbox mechanism | M34 | Win job objects+tokens / AppContainer / others per-OS | Job objects + restricted token v1 |
| D3 | GPU backend | M19 | wgpu / keep software only | wgpu, software path permanent fallback; decided at M19: `render::gpu` on wgpu behind the `gpu` feature, on by default, the shell drawing on it where there is an adapter and the software backend otherwise or with `--software`, both behind `RenderBackend` (see `docs/design/compositing.md`) |
| D4 | TLS | M14 | rustls / native-tls | rustls (pure Rust, no OpenSSL linkage); decided at M14: the `aws-lc-rs` provider for X25519MLKEM768, Mozilla's roots from `webpki-roots`, no bypass (see `docs/design/net.md`) |
| D5 | HTTP client | M14 | hyper / custom over rustls | custom-lite first (control + learning), hyper if maintenance bites; decided at M14: our own HTTP/1.1 on threads, no async runtime, each connection waiting in a `mio` poll of its own that an abort wakes (see `docs/design/net.md`) |
| D6 | Image codecs | M23 | image crate ensemble / per-format crates | per-format crates behind a trait (faster, auditable) |
| D7 | Text/i18n | M8/M42 | rustybuzz+unicode crates / harfbuzz FFI / ICU4X | rustybuzz now, ICU4X at M42 |
| D8 | 2D rasterizer | M19 | tiny-skia forever / vello (wgpu-native) / both | both behind the existing `RenderBackend` trait; decided at M19: tiny-skia for the software backend and four wgpu pipelines of our own for the GPU backend, not vello: the two share their glyph masks and polygon coverage, so that text and mitres come out the same in both and the equivalence suite can hold them within two levels inside a shape (see `docs/design/compositing.md`) |
| D9 | Chrome UI toolkit | M15/M37 | in-engine (softbuffer) / egui / native | in-engine (no extra toolkit; the engine is the toolkit); decided at M15: a `ui` crate beside `engine`, under `shell`, drawing with `paint`, `render` and `text`, and touching no OS (see `docs/design/navigation.md`) |
| D10 | Profile storage engine | M28 | redb / sled / SQLite / custom files | redb (pure Rust, embedded, single-file); decided at M28 as written: `redb` 4.3.0 behind a leaf crate of its own, `profile`, which forbids `unsafe`, each origin's `localStorage` items and the cookies with an expiry in one file, every write one transaction (see `docs/design/storage.md`) |
| D11 | DevTools protocol | M36 | custom in-engine UI only / CDP-compatible | custom first; CDP-compat only if external tools wanted; decided at M36 as written: JSON requests, answers and events of the panel's own (`{"id", "method", "params"}`), a leaf crate `devtools` with its bounded parser, the panel an engine page of the browser's (see `docs/design/devtools.md`) |
| D12 | UA string & fingerprint policy | M25 | honest UA / Chrome-mimic | honest minimal UA + minimal API surface (compat escape hatch flag exists but is not default); decided at M25 as written: `Mozilla/5.0 (compatible; MirelBrowser/<version>)` in requests and `navigator.userAgent`, `navigator`'s values HTML's for the Gecko mode or fixed, `screen` the viewport; the shell's `--compat-user-agent` gives the reference browser's string and HTML's Chrome mode (see `docs/design/dom-scripting.md`) |
| D13 | Process granularity | M34 | per-tab / per-site-instance / hybrid | per-site-instance with LRU cap |
| D14 | Quirks mode | M40s | full quirks emulation / standards-only + limited quirk stylesheet | limited quirk stylesheet (uqlist-style) driven by T1 data |
| D15 | HTTP/3 (QUIC) | M47+ | quinn / skip | quinn when HTTP/2 coverage demonstrably costs compat |
| D16 | DOM storage and node identity | M13 | owned tree with ids on nodes / reference-counted nodes / preorder indices remapped per change / arena of slots with generational ids | arena with generational `NodeId`s; the owned `Node` kept as a tree literal (see `docs/design/incremental.md`) |
| D17 | URL parser | M14 | the `url` crate / our own | our own WHATWG URL parser in `net`, UTS #46 through the `idna` crate (see `docs/design/net.md`) |
| D18 | Character encodings | M14 | `encoding_rs` / our own | our own `encoding` crate, a leaf beside `dom`; `encoding_rs` is Gecko code (§1.3); CJK legacy encodings with M42 or a T1 page (see `docs/design/net.md`) |
| D19 | Requests from public pages to local addresses, before M33 | M14 | allow until M33.4 / refuse outright now | refuse outright now, by Local Network Access's address spaces, checked on the address connected to (see `docs/design/net.md`) |
| D20 | The Public Suffix List | M27 | the `psl` crate / the list vendored with a matcher of our own | the `psl` crate (2.1.241, `no_std`, `forbid(unsafe_code)`), a matcher generated from the list; a bump of the crate keeps it current (see `docs/design/fetch.md`) |
| D21 | WebAssembly | M29 | a `wasmi` bridge / a `wasmtime` bridge / the change of JavaScript engine D1 left open | `wasmi` 2.0 in `js` beside QuickJS-ng: an interpreter, validating every module, metered by fuel, bounded by a resource limiter, calls resumable at a host function; no JIT before M34's sandbox (see `docs/design/wasm.md`) |
| D22 | The 2D canvas's rasterizer | M30 | `tiny-skia` on the processor / the GPU through `wgpu` / a rasterizer of our own | `tiny-skia` 0.12 in a `canvas` crate below `engine`: a port of Skia, the reference browser's, on every machine and read back without a stall; the bitmap shown as an image by both backends; drawing on the GPU left to G81 (see `docs/design/canvas.md`) |
| D23 | SVG's renderer | M32 | `resvg` and `usvg` / an `svg` crate of our own drawing through `canvas` | an `svg` crate of our own: a render tree from the engine's DOM and its cascade's computed styles, drawn through the canvas crate's `tiny-skia` context, so that an inline `<svg>` is styled by the page's CSS and its shapes hit; `resvg` brings its own XML, CSS, fonts and a second `tiny-skia` (see `docs/design/svg.md`) |
| D24 | Frames | M33 | a tab of navigables in one engine / a process per frame now / an engine of its own for each frame, under its parent's | an engine for each frame, drawn into its parent as a canvas is and reached through a frame tree the tab shares, so that M34 can move it into a process of its own behind the same seam; its price, every frame cross-origin to every other until then, is G90 (see `docs/design/hardening.md`) |
| D25 | Third-party cookies | M33 | blocked / all partitioned / sent, the rest partitioned | the reference browser's: a frame of another site sends and reads its `SameSite=None; Secure` cookies, and its partitioned cookies, storage, cache, pools and TLS sessions are kept by the top-level site; blocking them as a setting is G93 |
| D26 | The HSTS preload list | M33 | none / fetched at run time / Chromium's, generated into a file of the repository and read-only | Chromium's list, its `force-https` entries generated by `crates/net/examples/hsts_preload.rs` into `crates/net/data/hsts_preload.txt` and read once; fetched 2026-10-13, 95,136 hosts, its notice kept with them, 11 left out at the maintainer's choice; a copy goes stale without an update service (T6.3) |
| D27 | The profile's encryption | M33 | none / a password of the user's / a data key the operating system wraps | AES-256-GCM under a data key the operating system wraps for the user (DPAPI on Windows); Keychain and Secret Service are G98 |
| D35 | Where a service worker runs | M39 | the browser process / the renderer of the tab that needs it / a renderer of its own for its site | a thread in a worker renderer of its site, started by the context when a worker must run and ended when none has run for 30 seconds, sandboxed as any renderer; the registrations, the jobs and the Cache API's entries are the browser's, in the context; in one process, threads behind the same trait (`docs/design/service-workers.md`) |
| D36 | What media plays | M40 | every codec the reference plays, H.264 and AAC by the platform's decoders / the codecs of Chromium's open-source build, by crates / codecs written here | the codecs of Chromium's open-source build: Opus, Vorbis, FLAC, MP3 and PCM through `symphonia` and `opus-decoder`, AV1 through `rav1d` (its C interface in one argued module of a `media` crate), in WebM, MP4, Ogg and WAV; H.264 and AAC left out, as patent-encumbered; VP8 and VP9 later, no Rust decoder being mature (`docs/design/audio-video.md`) |
| D37 | Where media decodes and sounds | M40 | all in the browser process / all in the renderer / decoded in the renderer, sounded by the browser | demuxed and decoded in the renderer, a thread an element, sandboxed; a renderer's sound (its elements' and its `AudioContext`s') mixed there and sent to the browser, whose audio output in the shell's platform module (WASAPI on Windows) alone opens a device; the media clock the sound the output played, else the system's clock |
| D38 | Where the GPU is driven | M41 | the browser process / each renderer / a GPU process of its own | a GPU process, the same executable, started at the first WebGL or WebGPU context and sandboxed as far as the device allows; the renderers its clients through the browser, each with its own objects; a thread in one process; three restarts in five minutes, then off (`docs/design/gpu.md`) |
| D39 | How WebGPU is made | M41 | `wgpu-core`'s id API / `wgpu`'s safe API object by object / an implementation of our own | `wgpu`'s safe API in the GPU process, objects in tables by numbers the renderer gives, passes recorded in the renderer and replayed, validation and error scopes `wgpu`'s, its shader runtime checks kept |
| D40 | How WebGL is made | M41 | on the system's OpenGL / on ANGLE / on WebGPU in the renderer | on WebGPU, in the renderer: its state kept there, its GLSL ES read by a `glsl` crate of ours into naga's IR and WGSL, so that the GPU process meets WebGPU alone |
| D41 | Where `blob:` URLs resolve | GA | the browser's network service / the renderer that made them / a store shared by every process | a store a process (the engine's in one, each renderer's), keyed by URL with its creator's storage key, answered by a wrapper of the engine's fetcher before a request leaves the renderer; a navigation to one left with G171 (`docs/design/scripting-essentials.md`) |
| D42 | Where mutation records come from | GA | the journal the style and layout read / the bindings' calls / the DOM's own changes | the DOM's changes, queued by the `dom` crate while an observer is registered and grouped by the engine's operations (a binding's call one record, the parser's insertions one each); registrations kept by the engine for the document |
| D43 | How user prompts are asked | GA | suppressed / a native dialog of the platform / the browser's own UI | the browser's UI over the tab's content, the page's script waiting: a renderer's view asks the browser and waits, while the one-process build answers at once, having no nested loop (section 4); sandboxed frames without `allow-modals`, unloading documents and hidden tabs answered at once |
| D44 | How the window's named properties are made | GA | own properties kept in step with the DOM / a proxy for the global / a proxy in the window's prototype chain | accessors on the window kept in step with the `dom` crate's index of ids and names, since a `Proxy` in the global's prototype chain swallows QuickJS's `ReferenceError`s (section 4; Web IDL's object is G220) |
| D45 | When resize and intersection observations run | GA | after each change / on a timer / in the frame's update | right after the frame is drawn, the engine's update running before layout (section 4), their geometry from one walk of the frame's paint order |
| D46 | How a `BroadcastChannel` message crosses | GA | the network service / a renderer's own / the browser relaying by storage key | the engine's context in one process; the browser between renderers, holding each to its storage key, as it relays storage areas' changes |
| D47 | What a binding's `toString()` says | GA | its script / bytecode without source / `[native code]` by a set of the bindings' functions | `function NAME() { [native code] }` for the functions the bindings make, their bytecode written without source so that QuickJS says so itself (section 4); other functions as QuickJS writes them |
| D48 | How a colour is kept | GE | sRGB channels alone / the colour as written, converted when drawn / its space and components with its sRGB channels | its space, components and alpha, with the sRGB channels worked out once when it is made; serialized in its own form, clipped to sRGB when drawn (`docs/design/boxes-colour.md`) |
| D49 | Where the colour scheme takes effect | GE | the page's paint / the cascade's computed values / the user agent stylesheet alone | the computed values: system colours, `light-dark()` and `color`'s initial `CanvasText` resolved by each element's used scheme; the canvas by the root's; controls by system colours in the user agent stylesheet |
| D50 | How a rounded box is drawn | GE | a rounded-rectangle item each backend draws / curves in the display list / flattened paths | flattened paths, a new `Path` item filled by the nonzero rule with the exact-area coverage both backends share; boxes without radii keep their items |
| D51 | How a rounded clip is made | GE | a mask applied to every item / a clip path in the backends / a group composited through a mask | a group drawn into a scratch and composited through the rounded rectangle's coverage, the axis-aligned clip around it in force |
| D52 | How blurs, shadows and filters are drawn | GE | tiny-skia and wgpu's own / shared code on the CPU for all / shared masks for shadows, each backend filtering groups | shadows as masks shared by the backends (a Gaussian of three box blurs, cached); filters on a group's scratch, colour matrices in sRGB each applied and clamped alone, the GPU blurring in render passes |
| D53 | How a box's font is chosen and drawn | GD | the system's one face / a face a run, chosen at raster time / a face a box, chosen in layout and named in the display list | the font properties computed into a shared `FontSpec`; faces matched by CSS Fonts 4, synthesized where missing, known by a `FaceId` the display list carries |
| D54 | Where web fonts live | GD | in the process's collection / per document over the system's / per renderer | per document, `DocumentFonts` over the system collection, fetched when first needed, the fallback drawn until they arrive |
| D55 | How lines break | GD | at white space only / a hand-written UAX #14 / ICU4X's segmenter | ICU4X's line segmenter with compiled data, `white-space` as CSS Text 4's longhands |
| D56 | How a text shadow is drawn | GD | a filtered group a run / the glyphs' coverage blurred / not at all | the run's glyph coverage blurred by render's Gaussian and tinted, a `TextShadow` item |
| D57 | How the tree builder is built | GD | patches on the skeleton modes / the standard's machine | HTML 13.2.6's insertion modes, active formatting elements, the adoption agency and foster parenting |
| D58 | How new kinds of node are kept | GD | in the arena / script-side objects / both | comments, doctypes, processing instructions and fragments in the arena, template content an owned fragment; `Attr` a script object |
| D59 | Where ranges live | GD | in the bootstrap / in the DOM crate | live ranges in `dom::Document`, moved by every mutation; traversal in the bootstrap |
| D60 | How presentational attributes apply | GD | in the UA sheet / as the cascade's hints | as hints, beside M21.6's and M23's |
| D61 | How module graphs load | GD | QuickJS's own loader / fetched by the engine, served to QuickJS | fetched by the engine, served by an rquickjs loader that refuses the bootstrap's names |
| D62 | What Subresource Integrity checks | GD | scripts / scripts, sheets, preloads and fetch | scripts, sheets, preloads, module preloads and fetch's option, by `aws-lc-rs` |
| D63 | Where `Intl` comes from | GD | a polyfill / ICU4X natives | ICU4X's formatters with compiled data, as a chunk read at first use |
| D64 | How bindings stay cheap | GD | one bootstrap / chunks read at first use | M41's lazy GPU bindings generalized to named chunks |
| D65 | What scripts measure | GD | a copy of the styles / the shown page's styles and layout | the shown page's, lent to the run, laid out when stale |
| D66 | How the CSSOM keeps sheets | GD | rebuilt from text / an editable rule list an owner keeps | an editable rule list, kept until the owner's text changes; specified values serialized canonically; `currentcolor` a computed keyword |
| D67 | Where a realm's other documents live | GH | an arena a document / fragments of the page's tree / documents in the page's arena | documents in the page's arena, each a `Document` node with its own subtree; an owner kept for nodes not in a tree; template contents in an inert document |
| D68 | How shadow trees are kept | GH | a host's hidden children / a copied flat tree / shadow roots in the arena and the flat tree a view | shadow roots as nodes linked to their hosts; the flat tree a view the cascade, layout and hit testing walk; events retargeted on DOM's path |
| D69 | How a shadow tree's styles apply | GH | the page's rule set filtered / a rule set a tree, shared by its instances | a rule set a tree; `:host`, `::slotted`, `::part` across; the outer tree's normal and the inner tree's important declarations winning |
| D70 | Where custom elements live | GH | the host / the bindings, with the host reporting reactions | the bindings' registry and reactions, run before a native's call returns; parser elements upgraded in tree order |
| D71 | How nesting, `@scope` and `@custom-media` reach the cascade | GH | matched nested / desugared when the sheet is built | desugared: `&` as `:is()` of the parent, scope roots and limits kept on rules, custom media resolved across sheets |
| D72 | How container queries are answered | GH | before layout from guesses / interleaved style and layout / restyle after layout, bounded passes | the last layout's container sizes; containers whose answers change restyled and laid out again, a bounded number of passes |
| D73 | How `revert` and registered properties cascade | GH | dropped / kept by origin and layer | declarations kept ordered by origin and layer for revert keywords; registered properties computed by their syntax |
| D74 | How `:has()` is matched and invalidated | GH | every change restyles all / anchors found from a change's ancestors and siblings | searched per anchor, invalidated through the anchors a change can reach |
| D75 | How scripts reach animations | GH | separate script animations / views of one store | one store of CSS and script animations, scripts holding views by number; scroll timelines read the engine's scroll offsets |
| D76 | How entry transitions and sizes from `auto` work | GH | not at all / `@starting-style` as a before-change style, `calc-size()` resolved a frame at a time | as that; a transition acts as `will-change`; a user preference stops animations |
| D77 | Which boxes `display`'s new values make | GH | none / contents, ruby and MathML Core's layout | contents walks its flat children; ruby annotations as inline boxes; MathML Core for the elements Chrome lays out; `run-in` refused as Chrome refuses it |
| D78 | How relative colours and non-finite values compute | GH | refused / computed from the origin's channels, infinity kept | relative colours from their origin's channels; infinity and NaN kept to serialization; relative lengths in channels |
| D79 | The global allocator | G247 | the system's / mimalloc, its secure mode or its commit options / the Windows segment heap by the manifest | the system's: mimalloc made the median T4.3 row 12% faster but doubled the peak working set and tripled the commit, and with its commit options still went 13% over the working set and 49% over the commit on `grid`; the segment heap was smaller and 11% slower (`docs/perf-budgets.md`, the allocator trial) |
| D80 | The default user agent string | the site sweep | D12's minimal string / the reference browser's, this browser named after it | the reference browser's string with `Mirel/<version>` appended, as Edge appends its own to Chrome's tokens, and `navigator`'s Chrome mode, by default: sites gate on the string's shape, and the browser is to be judged on its rendering; D12's string by `--minimal-user-agent` (the lead's decision, 2026-11-13; `docs/design/dom-scripting.md`) |

---

# 7. Risks (top-of-mind register — reviewed each milestone)

- **R1 — Infinite compat tail.** The web's surface area is unbounded;
  the tier ladder (§1.2) exists to keep scope honest. Mitigation: T1
  fixtures decide what "compat" means at each tier; no scope without a
  failing real page.
- **R2 — Scripting before isolation.** JS before M33/M34 hardening is
  the single most dangerous window. Mitigation: M24 runs only in a
  strict-CSP, no-cookie, in-memory default profile until M33 lands; the
  `ScriptEngine` boundary is reviewed as security code.
  Since M34 (2026-10-15, the maintainer's choice) scripts run by
  default in the many-process build's window, each page in a renderer
  process of its site, sandboxed on Windows; `--disable-scripts` turns
  them off. The one-process build and `--print-to-pdf`, whose pages are
  the browser's own process's, run them only when `--enable-scripts`
  asks.
- **R3 — Single-developer throughput.** Phases marked XR are
  year-scale at hobby cadence. Mitigation: milestones stay vertical and
  demoable (motivation + integration risk control); parallel tracks
  (net vs layout) allow context switching.
- **R4 — FFI rot.** quickjs-ng / wgpu / rustls move; pinned versions
  rot. Mitigation: T3.1 quarterly audit; upgrade windows scheduled, not
  surprise.
- **R5 — GPU variance.** wgpu across Windows drivers is historically
  uneven. Mitigation: software path is permanent and CI-tested (D3/D8);
  GPU is an accelerator, never a requirement.
- **R6 — OneDrive workspace.** Builds already go to a target dir outside
  the sync root; keep it that way; consider relocating the repo off
  OneDrive entirely when M34 work starts (process spawning under a
  synced folder is a known annoyance).
- **R8 - Linux's main thread and scripts.** A realm is made only on a
  thread with room for its scripts' stack and the native work under it
  (G253, 40 MiB); Linux gives a main thread what its limits say, 8 MiB
  by default, and no link argument changes it. The many-process build
  runs each renderer's engine on a thread of its own, so pages' scripts
  run; the one-process build and `--print-to-pdf`, whose engine is the
  window's main thread, run none on Linux, and say why on the console.
  Accepted while the browser is Windows-first; the way out is the
  engine on a thread of its own there too.
- **R7 — Scope capture by this document.** The roadmap is a map, not a
  contract for its own sake: amend it whenever reality argues. Every
  amendment updates §9.

---

# 8. Spec reference library

| Area | Spec / source |
|------|--------------|
| HTML parsing | WHATWG HTML Standard §13 (tree construction) |
| DOM | WHATWG DOM |
| URL | WHATWG URL + `urltestdata.json` |
| MIME sniffing | WHATWG MIME Sniffing |
| CSS syntax | css-syntax-3 |
| Selectors | selectors-4 (+CSS2 §5 pseudo-classes) |
| Cascade | css-cascade-5 (+css-values-4 for units) |
| Box model | CSS2 §8 |
| Visual formatting | CSS2 §9–10 (floats, positioning, sizing) |
| Tables | CSS2 §17 |
| Flexbox | css-flexbox-1 |
| Grid | css-grid-1/-2 |
| Transforms | css-transforms-1/-2 |
| Compositing | compositing-1, filter-effects-1 |
| Text | css-text-3/-4, css-writing-modes-4, UAX#9 |
| Custom props | css-variables-1 (+IACVT, css-cascade-5 §7) |
| Animations | css-transitions-1, web-animations-1, css-animations-1 |
| Media queries | mediaqueries-4, css-conditional-3/5 |
| Images | css-images-3/4 |
| Fonts | css-fonts-4/5, OpenType spec |
| Fetch/CORS | fetch (+CORS section), RFC6265bis (cookies) |
| CSP | CSP3 |
| Sandbox/process | Chromium security architecture docs (reference, not code) |
| ECMAScript | ECMA-262; WebIDL for bindings; webassembly spec |
| Storage | storage, IndexedDB |
| Tests | web-platform-tests, csswg test suites |
| PDF output | pdf-writer crate docs (ISO 32000 reference only as needed) |

---

# 9. Document maintenance

- One roadmap edit per milestone commit (check the boxes you finished,
  update §2 Current state, and amend anything reality disproved).
- New work items get the next free ID in their section; never reuse IDs.
- New decisions append to §6 with an ADR note (T5.3).
- A milestone may be inserted (e.g., "M17.5 — interactive forms") without
  renumbering; gaps in numbering are acceptable, renumbering is not.

*v1.0 — initial full ladder, written at M3+ (CSS parsing complete,
selectors next).*
