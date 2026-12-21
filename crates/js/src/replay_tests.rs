//! A replayed run's clock and seed (the `replay` feature): `Date` from the
//! archive's time, advanced since; `Math.random` from the seed, each
//! realm's (QuickJS-ng) or agent's (MirelJS) generator seeded by its
//! order, the same numbers every run, on both engines. Run apart and in
//! one test (`cargo test -p js --features replay replay_tests`): the
//! clock and the order are the process's.

use crate::Completion;
use crate::replay::{self, CRYPTO, MATH_RANDOM, Replay};
use crate::tests::{Recorder, realm, script};
#[cfg(feature = "mireljs")]
use crate::{Limits, RealmKind};

const START: f64 = 1_600_000_000_000.0;

const PROBE: &str = "var t = Date.now(), d = new Date().getTime(); \
                     [t >= 1600000000000 && t < 1600000600000, d >= t && d < t + 600000, \
                      typeof Date(), Math.random(), Math.random(), Math.random()].join('|')";

fn ran(mut realm: Box<dyn crate::Realm<Recorder>>) -> String {
    let mut host = Recorder::default();
    match realm.run(&script(PROBE), &mut host).expect("it runs") {
        Completion::String(text) => text,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_replay_reads_the_archives_time_and_draws_from_its_seed() {
    // The derivation, stable (the engine host's crypto stream uses it).
    assert_eq!(replay::splitmix64(0), 0xe220_a839_7b1d_cdaf);
    assert_eq!(replay::derive(42, MATH_RANDOM, 0), 0xd800_5cdd_08a0_d146);
    assert_eq!(replay::derive(42, CRYPTO, 0), 0x0ac9_8e55_dbe3_3168);
    let _ = replay::set(Replay {
        start_ms: START,
        seed: 42,
    });
    assert_eq!(replay::get().map(|r| r.start_ms), Some(START));
    // A second setting changes nothing.
    assert!(!replay::set(Replay {
        start_ms: 0.0,
        seed: 7
    }));
    // QuickJS-ng: each realm's numbers, mulberry32 from its seed in order.
    replay::restart_order();
    assert_eq!(
        [ran(realm()), ran(realm())],
        [
            "true|true|string|0.007263652049005032|0.10713461437262595|0.8498403546400368",
            "true|true|string|0.3190743450541049|0.31447820691391826|0.2555849857162684",
        ]
    );
    // MirelJS: each agent's, the same again in the same order.
    #[cfg(feature = "mireljs")]
    {
        use crate::ScriptEngine;
        let make = || {
            crate::mireljs::MirelJs
                .realm_of::<Recorder>(RealmKind::Window, Limits::default(), None)
                .expect("a realm")
        };
        replay::restart_order();
        let first = ran(make());
        replay::restart_order();
        let again = ran(make());
        assert_eq!(first, again);
        assert!(first.starts_with("true|true|string|"), "{first}");
    }
}
