//! A replayed run's clock and seed (the `replay` feature, never in a
//! release or dogfood build): under `MIREL_NET_ARCHIVE=replay` the
//! engine sets them once, from the archive, and every realm's `Date`
//! reads the time the archive was recorded at, advanced by the real time
//! since, so that timers still run; `Math.random` comes from the seed. A
//! replayed page then sees the same time and the same random numbers
//! each run (the lead, 2026-12-06: Verge's replays diverged on both).
//! `performance.now()`, the time origin and `crypto`'s random bytes are
//! the engine host's, which it fixes the same way.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// What a replayed run's realms read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Replay {
    /// The time the archive was recorded at, milliseconds since the Unix
    /// epoch: `Date.now()` at the run's start.
    pub start_ms: f64,
    /// The seed `Math.random` is drawn from.
    pub seed: u64,
}

/// The marker a release build's binary must not hold: this module is
/// in a build only with the `replay` feature (the release check looks
/// for it).
pub const MARK: &str = "mirel-replay-clock-and-seed";

static REPLAY: OnceLock<(Replay, Instant)> = OnceLock::new();

/// `Math.random`'s stream: each realm's generator (QuickJS-ng's) or
/// agent's (MirelJS's) is seeded with [`derive`]`(seed, MATH_RANDOM, n)`,
/// `n` its order among the process's realms or agents.
pub const MATH_RANDOM: u64 = 1;
/// `crypto`'s stream, the engine host's random bytes: never `Math.random`'s.
pub const CRYPTO: u64 = 2;

/// SplitMix64's step (Steele, Lea and Flood): a 64-bit mix of `x`.
pub fn splitmix64(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The seed of stream `stream`'s `index`th generator in a run seeded
/// `seed`: `splitmix64(splitmix64(seed ^ stream) ^ index)`. Stable: a
/// replay's numbers depend on it, and the engine host derives `crypto`'s
/// the same way with [`CRYPTO`].
pub fn derive(seed: u64, stream: u64, index: u64) -> u64 {
    splitmix64(splitmix64(seed ^ stream) ^ index)
}

/// The generators of `Math.random`'s stream made so far this process.
static MADE: AtomicU64 = AtomicU64::new(0);

/// Sets the run's clock and seed, once a process: whether it was set by
/// this call (a second call changes nothing).
pub fn set(replay: Replay) -> bool {
    let set = REPLAY.set((replay, Instant::now())).is_ok();
    if set {
        eprintln!(
            "{MARK}: Date from {} ms, Math.random from seed {}",
            replay.start_ms, replay.seed
        );
    }
    set
}

/// The run's clock and seed, if set.
pub fn get() -> Option<Replay> {
    REPLAY.get().map(|&(replay, _)| replay)
}

/// `Date.now()` in a replayed run: the archive's start, advanced by the
/// real time since the run set it, in whole milliseconds.
pub(crate) fn now_ms() -> Option<f64> {
    REPLAY
        .get()
        .map(|&(replay, at)| (replay.start_ms + at.elapsed().as_secs_f64() * 1000.0).floor())
}

/// The seed of the next `Math.random` generator a realm or an agent
/// makes, in order ([`derive`] with [`MATH_RANDOM`]).
pub(crate) fn next_math_seed() -> Option<u64> {
    let &(replay, _) = REPLAY.get()?;
    Some(derive(
        replay.seed,
        MATH_RANDOM,
        MADE.fetch_add(1, Ordering::SeqCst),
    ))
}

/// [`next_math_seed`] as QuickJS-ng's prelude takes it: a whole number a
/// script holds exactly (the low 32 bits, never 0, which its generator,
/// mulberry32, would stay at).
#[allow(dead_code)]
pub(crate) fn next_math_seed32() -> Option<f64> {
    next_math_seed().map(|seed| f64::from((seed as u32).max(1)))
}

/// Starts the order of `Math.random`'s generators again: for the tests.
#[cfg(test)]
pub(crate) fn restart_order() {
    MADE.store(0, Ordering::SeqCst);
}
