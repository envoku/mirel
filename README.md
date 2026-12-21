# Mirel

A web browser written from scratch in Rust — built on neither Chromium nor
Gecko, with its own HTML, CSS, layout, rendering, networking, media, Web
Audio, WebAssembly (wasmi), and JavaScript engines.

## Running

Once the Rust toolchain is installed:

```sh
cargo run -p mirel-browser
```

Opens a window on `about:mirel` with the address field ready. Pass a URL,
domain, or file path to open it directly:

```sh
cargo run -p mirel-browser -- example.com
```

GPU rendering (`gpu` feature) is enabled by default; pass `--software` to
use the CPU backend. The default JavaScript backend is QuickJS-ng
(`rquickjs`), with the in-repo `mireljs` engine available behind the
`mireljs` feature in `crates/js`.

### Shortcuts

- `Ctrl+L` (`Cmd+L` on macOS): focus address field
- `Alt+Left` / `Alt+Right` (`Cmd+[` / `Cmd+]`): back / forward
- `F5`: reload
- `F12`: DevTools panel

## Workspace Layout

The workspace follows a strict layer DAG of crates under `crates/`:

- `shell` (`mirel-browser`) -> `ui`, `engine`, `devtools`, `profile`, `canvas`, `text`
- `engine` -> `render`, `paint`, `layout`, `style`, `text`, `net`, `html`, `css`, `images`, `canvas`, `svg`, `js`, `profile`, `devtools`, `media`, `audio`, `glsl`
- `mireljs` -> standalone safe-Rust JS engine (zero external dependencies, `std` only), optionally used by `js`

Read [`docs/architecture.md`](docs/architecture.md) before adding any
dependency edge — the layering contract there is binding. Design notes
live in [`docs/design/`](docs/design/), security notes in
[`docs/security.md`](docs/security.md), performance budgets in
[`docs/perf-budgets.md`](docs/perf-budgets.md), and the milestone plan in
[`docs/roadmap.md`](docs/roadmap.md).

## License

- Workspace: `AGPL-3.0-only` (see [`LICENSE`](LICENSE))
- `crates/mireljs`: `MPL-2.0` (see [`crates/mireljs/LICENSE`](crates/mireljs/LICENSE)), compatible with `AGPL-3.0-only`
