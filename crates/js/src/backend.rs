//! The script engine a process runs: MirelJS (pure safe Rust).
//!
//! `MIREL_JS_ENGINE`, read once per process: unset, empty or `mireljs`
//! selects MirelJS; any other name is refused.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};

use crate::mireljs;
use crate::{
    ErrorKind, Limits, Member, Realm, RealmKind, ScriptEngine, ScriptError, ScriptingHost,
};

/// The engine a process runs when `MIREL_JS_ENGINE` is unset.
pub const DEFAULT_ENGINE: &str = "mireljs";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Backend {
    MirelJs,
    /// `MIREL_JS_ENGINE` named no backend of this build.
    Refused,
}

/// A script engine: one of the backends this build has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Engine(Backend);

impl Engine {
    /// The engine `name` names, or why it is refused.
    pub fn named(name: &str) -> Result<Engine, String> {
        match name {
            "mireljs" => Ok(Engine(Backend::MirelJs)),
            other => Err(format!(
                "MIREL_JS_ENGINE names no script engine: {other:?} (this build has mireljs)"
            )),
        }
    }

    /// A new agent (G90): one heap under `limits`, one job queue, one
    /// budget and one interrupt check, which `stop` stops.
    pub fn agent<H: ScriptingHost>(
        &self,
        limits: Limits,
        stop: Option<Arc<AtomicBool>>,
    ) -> Result<Agent<H>, ScriptError> {
        match self.0 {
            Backend::MirelJs => mireljs::MirelJs.agent(limits, stop).map(Agent::MirelJs),
            Backend::Refused => Err(refused()),
        }
    }

    /// A new realm of `kind` in `agent`, sharing its heap.
    pub fn realm_in<H: ScriptingHost>(
        &self,
        agent: &Agent<H>,
        kind: RealmKind,
        secure: bool,
    ) -> Result<Box<dyn Realm<H>>, ScriptError> {
        match (self.0, agent) {
            (Backend::MirelJs, Agent::MirelJs(agent)) => {
                mireljs::MirelJs.realm_in(agent, kind, secure)
            }
            (Backend::Refused, _) => Err(refused()),
        }
    }
}

impl ScriptEngine for Engine {
    fn realm_of<H: ScriptingHost>(
        &self,
        kind: RealmKind,
        limits: Limits,
        stop: Option<Arc<AtomicBool>>,
    ) -> Result<Box<dyn Realm<H>>, ScriptError> {
        match self.0 {
            Backend::MirelJs => mireljs::MirelJs.realm_of(kind, limits, stop),
            Backend::Refused => Err(refused()),
        }
    }
}

fn chosen() -> &'static Result<Engine, String> {
    static CHOSEN: OnceLock<Result<Engine, String>> = OnceLock::new();
    CHOSEN.get_or_init(|| {
        let name = std::env::var("MIREL_JS_ENGINE").unwrap_or_default();
        Engine::named(if name.is_empty() {
            DEFAULT_ENGINE
        } else {
            &name
        })
    })
}

/// The script engine this process runs.
pub fn engine() -> Engine {
    match chosen() {
        Ok(engine) => *engine,
        Err(_) => Engine(Backend::Refused),
    }
}

fn refused() -> ScriptError {
    let message = match chosen() {
        Err(why) => why.clone(),
        Ok(_) => "no script engine".into(),
    };
    ScriptError {
        kind: ErrorKind::Exception,
        message,
        url: String::new(),
        line: 0,
        column: 0,
        stack: Vec::new(),
    }
}

/// An agent (HTML section 8.1.2.1, G90) of the process's engine.
pub enum Agent<H: ScriptingHost> {
    MirelJs(mireljs::Agent<H>),
}

impl<H: ScriptingHost> Clone for Agent<H> {
    fn clone(&self) -> Self {
        match self {
            Agent::MirelJs(a) => Agent::MirelJs(a.clone()),
        }
    }
}

impl<H: ScriptingHost> Agent<H> {
    pub fn downgrade(&self) -> WeakAgent<H> {
        match self {
            Agent::MirelJs(a) => WeakAgent::MirelJs(a.downgrade()),
        }
    }

    pub fn same(&self, other: &Agent<H>) -> bool {
        match (self, other) {
            (Agent::MirelJs(a), Agent::MirelJs(b)) => a.same(b),
        }
    }

    pub fn has_realms(&self) -> bool {
        match self {
            Agent::MirelJs(a) => a.has_realms(),
        }
    }

    pub fn realm_count(&self) -> usize {
        match self {
            Agent::MirelJs(a) => a.realm_count(),
        }
    }

    pub fn lend_unborn(&self, frame: u32, host: H) {
        match self {
            Agent::MirelJs(a) => a.lend_unborn(frame, host),
        }
    }

    pub fn take_unborn(&self, frame: u32) -> Option<H> {
        match self {
            Agent::MirelJs(a) => a.take_unborn(frame),
        }
    }

    pub fn take_made(&self, frame: u32) -> Option<Box<dyn Realm<H>>> {
        match self {
            Agent::MirelJs(a) => a.take_made(frame),
        }
    }

    pub fn has_made(&self, frame: u32) -> bool {
        match self {
            Agent::MirelJs(a) => a.has_made(frame),
        }
    }

    pub fn drop_unclaimed(&self) -> (usize, Vec<(u32, H)>) {
        match self {
            Agent::MirelJs(a) => a.drop_unclaimed(),
        }
    }

    pub fn heap_limit(&self) -> usize {
        match self {
            Agent::MirelJs(a) => a.heap_limit(),
        }
    }

    pub fn shared(&self) -> bool {
        match self {
            Agent::MirelJs(a) => a.shared(),
        }
    }

    pub fn join(&self) -> Member {
        match self {
            Agent::MirelJs(a) => a.join(),
        }
    }
}

/// An agent not kept ([`Agent::downgrade`]).
pub enum WeakAgent<H: ScriptingHost> {
    MirelJs(mireljs::WeakAgent<H>),
}

impl<H: ScriptingHost> WeakAgent<H> {
    pub fn upgrade(&self) -> Option<Agent<H>> {
        match self {
            WeakAgent::MirelJs(w) => w.upgrade().map(Agent::MirelJs),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_ENGINE, Engine, engine};
    use crate::{ErrorKind, Limits, RealmKind, ScriptEngine};

    #[test]
    fn only_the_builds_engines_are_accepted() {
        assert_eq!(Engine::named(DEFAULT_ENGINE), Ok(engine()));
        assert!(Engine::named("mireljs").is_ok());
        for refused in ["v8", "quickjs", "QuickJS", " quickjs", "MirelJS", ""] {
            let why = Engine::named(refused).unwrap_err();
            assert!(why.starts_with("MIREL_JS_ENGINE"), "{why}");
        }
    }

    #[test]
    fn a_refused_engine_makes_nothing() {
        let refused = Engine(super::Backend::Refused);
        let err = refused
            .realm_of::<crate::tests::Recorder>(RealmKind::Window, Limits::default(), None)
            .err()
            .expect("refused");
        assert_eq!(err.kind, ErrorKind::Exception);
        assert!(
            refused
                .agent::<crate::tests::Recorder>(Limits::default(), None)
                .is_err()
        );
    }
}
