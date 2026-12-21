//! The bindings (J5.3): the JavaScript that builds the web platform's
//! interfaces over the natives, run in each new realm before any page's
//! script. Engine-neutral: each backend compiles these same sources and
//! gives them its natives (`quickjs/dom.rs` today), so a binding is
//! written once for every engine a build has.

/// The bootstrap, run in each new realm before any page's script.
pub(crate) const BOOTSTRAP: &str = include_str!("bindings/bootstrap.js");
/// The name the bootstrap's frames carry in a stack, as its URL.
pub(crate) const BOOTSTRAP_NAME: &str = "bootstrap";
/// The binding chunks (D64), each read into a realm at its first use: a
/// function of the bootstrap's names it uses. By the name the bootstrap
/// asks for it by (`native.chunk`), the name its frames carry in a stack,
/// and its source: WebGPU and WebGL's (M41), `Intl`, IndexedDB and
/// `navigator.storage`, Web Audio, WebAssembly, the 2D canvas and
/// `OffscreenCanvas`, and the Web Animations API (D75).
pub(crate) const CHUNKS: [(&str, &str, &str); 8] = [
    (
        "gpu",
        "bootstrap-gpu",
        include_str!("bindings/bootstrap_gpu.js"),
    ),
    (
        "intl",
        "bootstrap-intl",
        include_str!("bindings/bootstrap_intl.js"),
    ),
    (
        "idb",
        "bootstrap-idb",
        include_str!("bindings/bootstrap_idb.js"),
    ),
    (
        "audio",
        "bootstrap-audio",
        include_str!("bindings/bootstrap_audio.js"),
    ),
    (
        "wasm",
        "bootstrap-wasm",
        include_str!("bindings/bootstrap_wasm.js"),
    ),
    (
        "canvas",
        "bootstrap-canvas",
        include_str!("bindings/bootstrap_canvas.js"),
    ),
    (
        "animations",
        "bootstrap-animations",
        include_str!("bindings/bootstrap_animations.js"),
    ),
    (
        "streams",
        "bootstrap-streams",
        include_str!("bindings/bootstrap_streams.js"),
    ),
];

/// Whether `url` names the bootstrap or one of its chunks, whose frames
/// a stack leaves out and which no page may import.
pub(crate) fn is_bindings(url: &str) -> bool {
    url == BOOTSTRAP_NAME || CHUNKS.iter().any(|&(_, name, _)| name == url)
}
