//! What the benchmarks share (M35.1, T4.2): the quick mode CI runs each
//! of them in, once on every push, to see that it still builds and
//! runs. Its numbers say nothing there; they are taken on the
//! maintainer's machine, by turns (T4.3, `docs/perf-budgets.md`).

/// Whether `MIREL_BENCH_QUICK` asks for the quick mode.
pub fn quick() -> bool {
    std::env::var_os("MIREL_BENCH_QUICK").is_some()
}

/// `n` rounds, or one in the quick mode.
#[allow(dead_code)]
pub fn rounds(n: usize) -> usize {
    if quick() { 1 } else { n }
}

/// `n` frames, or a tenth of them, at least one, in the quick mode.
#[allow(dead_code)]
pub fn frames(n: u32) -> u32 {
    if quick() { (n / 10).max(1) } else { n }
}

/// The hooks' table since the last (G247), headed `title`: printed when
/// the benchmarks are built with the engine's `hook-timing` feature.
#[allow(dead_code, unused_variables)]
pub fn hooks(title: &str) {
    #[cfg(feature = "hook-timing")]
    print!("{}", dom::hook_timing::take(title));
}

/// Runs `body`, a bench's own, on a thread of the engine's stack, which
/// a realm needs (G253): a bench's main thread has the system's, 1 MiB
/// on Windows, on which no realm is made.
#[allow(dead_code)]
pub fn on_engine_stack(body: fn()) {
    std::thread::Builder::new()
        .name("bench".to_owned())
        .stack_size(engine::STACK_SIZE)
        .spawn(body)
        .expect("a thread for the bench")
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}
