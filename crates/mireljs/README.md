# MirelJS

A JavaScript engine written from scratch in safe Rust with zero external
dependencies (`std` only), living inside the `mirel` workspace at
`crates/mireljs`.

## Goals

- Correct first: measured against Test262, the official ECMAScript
  conformance suite.
- Safe: index-based heap so the interpreter, garbage collector, and value
  representation require no `unsafe` code.
- Embeddable: no dependency on Mirel Browser; DOM bindings, realms per
  agent, and the event loop live on the embedder side behind the public
  API.
- Fast: register bytecode interpreter with shapes and inline caches.

## Status

Active workspace crate (`137` Rust files, `~92.8K` lines of code). Mirel
Browser still defaults to QuickJS-ng (`rquickjs`) and enables `mireljs`
via the `mireljs` feature in `crates/js`.

## Building and Testing

From the workspace root:

```sh
cargo test -p mireljs
cargo clippy -p mireljs --all-targets -- -D warnings
```

The workspace toolchain is configured at the repository root. Fuzz
targets live under `crates/mireljs/fuzz/` and are excluded from the main
workspace (nightly + `cargo-fuzz`).

## Documentation

Design notes and milestone documents live under `docs/` (`design.md`,
`j2.md`–`j6.md`, `bench.md`, `chrome-surface.md`).

## License

Mozilla Public License 2.0 — see [`LICENSE`](LICENSE). Changes to
`crates/mireljs` files remain under `MPL-2.0`.
