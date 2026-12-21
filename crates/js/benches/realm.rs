//! A realm made on each engine of the build, paired as J5.7's bar has it
//! (the lead, 2026-12-08): a MirelJS realm at or under QuickJS-ng's,
//! measured in the same run, rounds alternating, cold and warm. Warm: a
//! realm made after the engine's first, in one process. Cold: each
//! engine's first realm in a process of its own, the processes taking
//! turns.
//!
//! `harness = false` (see `Cargo.toml`): a plain binary, run by hand:
//!
//! ```text
//! cargo bench -p js --features mireljs --bench realm
//! ```
#![forbid(unsafe_code)]

use std::process::Command;
use std::time::Instant;

use js::{Engine, Limits, ScriptEngine, ScriptingHost};

/// The rounds of each measure.
const ROUNDS: usize = 9;
/// The realms a warm round makes on each engine, its median the round's.
const WARM: usize = 5;
/// A realm's stack, as the engine gives its script threads.
const STACK: usize = 40 << 20;

#[derive(Default)]
struct Host;

impl ScriptingHost for Host {
    fn console(&mut self, _: js::ConsoleLevel, _: String) {}

    fn title(&mut self) -> String {
        String::new()
    }

    fn set_title(&mut self, _: String) {}
}

/// Milliseconds to make one realm of `engine`.
fn made(engine: &str) -> f64 {
    let engine = Engine::named(engine).expect("an engine of the build");
    let start = Instant::now();
    let realm = engine
        .realm::<Host>(Limits::default())
        .expect("a realm is made");
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    drop(realm);
    ms
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// A cold realm of `engine`: this binary run again to make one first.
fn cold(engine: &str) -> f64 {
    let me = std::env::current_exe().expect("the bench's path");
    let out = Command::new(me)
        .args(["--cold", engine])
        .output()
        .expect("the bench runs again");
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .expect("a time")
}

fn bench() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(at) = args.iter().position(|a| a == "--cold") {
        println!("{}", made(&args[at + 1]));
        return;
    }
    let engines = ["quickjs", "mireljs"];
    let mut colds = [Vec::new(), Vec::new()];
    let mut warms = [Vec::new(), Vec::new()];
    // Each engine's first realm out of the way of the warm rounds.
    for engine in engines {
        made(engine);
    }
    for round in 0..ROUNDS {
        // The order turns each round, so neither engine is always first.
        let order = if round % 2 == 0 { [0, 1] } else { [1, 0] };
        for i in order {
            colds[i].push(cold(engines[i]));
            warms[i].push(median((0..WARM).map(|_| made(engines[i])).collect()));
        }
    }
    for (name, runs) in [("cold", colds), ("warm", warms)] {
        let [quick, mirel] = runs.map(median);
        println!(
            "a realm made, {name}: quickjs {quick:.1} ms, mireljs {mirel:.1} ms, \
             mireljs/quickjs {:.2}",
            mirel / quick
        );
    }
}

fn main() {
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(bench)
        .expect("the bench's thread")
        .join()
        .expect("the bench ends");
}
