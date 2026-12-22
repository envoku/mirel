//! MirelJS (MirelJS's design note, phase J5): the second backend,
//! behind the `mireljs` feature and `MIREL_JS_ENGINE=mireljs`;
//! QuickJS-ng stays the default.
//!
//! J5.1's skeleton: an agent of MirelJS's, its realms, a classic
//! script run in one with the host lent to its natives, and a stub
//! bootstrap of `console` and `document.title` over three natives
//! (`consoleMessage`, `title`, `setTitle`). The real bootstrap, every
//! other native, modules and tasks come with J5.2 to J5.6 (MirelJS's
//! docs/j5.md); until then a module is refused with a [`ScriptError`]
//! that says so, and a task runs nothing.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use mireljs::agent::{Agent as Sj, AgentOptions, Global, Local, Scope};
use mireljs::{JsResult, RealmId, Thrown};

use crate::intl::natives::{INTL_NATIVES, IntlError, IntlNative};
use crate::natives::{
    ArgError, ArgSource, Args, BytesHeld, Decode, NATIVES, RUN_SCRIPTS, TEXT_NATIVES, count_of,
    token_of,
};
use crate::wasm::{Bridge as WasmBridge, Raw, RunBudget, WASM_NATIVES, WasmError, WasmNative};

use crate::{
    Answer, Call, Completion, ConsoleKind, ConsoleLevel, ConsoleRecord, Death, DomError, ErrorKind,
    Field, Limits, Member, ModuleRequest, ModuleScript, Realm, RealmKind, Script, ScriptEngine,
    ScriptError, ScriptingHost, Task,
};

/// MirelJS, which the `mireljs` feature builds in.
#[derive(Debug, Clone, Copy, Default)]
pub struct MirelJs;

impl ScriptEngine for MirelJs {
    fn realm_of<H: ScriptingHost>(
        &self,
        kind: RealmKind,
        limits: Limits,
        stop: Option<Arc<AtomicBool>>,
    ) -> Result<Box<dyn Realm<H>>, ScriptError> {
        let agent = Agent::new(limits, stop);
        Ok(Box::new(MirelJsRealm::new(&kind, &agent, None)?))
    }
}

impl MirelJs {
    /// A new agent: one MirelJS agent its realms share, its heap under
    /// `limits`, one budget and one interrupt check, which `stop` stops.
    pub fn agent<H: ScriptingHost>(
        &self,
        limits: Limits,
        stop: Option<Arc<AtomicBool>>,
    ) -> Result<Agent<H>, ScriptError> {
        Ok(Agent::new(limits, stop))
    }

    /// A new realm of `kind` in `agent`, sharing its heap.
    pub fn realm_in<H: ScriptingHost>(
        &self,
        agent: &Agent<H>,
        kind: RealmKind,
        secure: bool,
    ) -> Result<Box<dyn Realm<H>>, ScriptError> {
        Ok(Box::new(MirelJsRealm::new(&kind, agent, Some(secure))?))
    }
}

/// An agent (HTML section 8.1.2.1, G90): the MirelJS agent its realms
/// share. A run never reaches a document with no realm yet (G90 phase 3
/// (b)) on MirelJS until J5.4: no realm is made by a reach.
pub struct Agent<H: ScriptingHost> {
    core: Rc<Core<H>>,
}

impl<H: ScriptingHost> Clone for Agent<H> {
    fn clone(&self) -> Self {
        Agent {
            core: Rc::clone(&self.core),
        }
    }
}

struct Core<H: ScriptingHost> {
    agent: RefCell<Sj>,
    limits: Limits,
    /// The interrupt checks left to the run under way.
    checks: Rc<Cell<u32>>,
    /// Whether the run under way was stopped for its budget.
    out_of_budget: Rc<Cell<bool>>,
    /// The work the host reported not yet a whole step ([`charge`]).
    work: Cell<u64>,
    realms: Cell<usize>,
    members: Rc<Cell<usize>>,
    unborn: RefCell<HashMap<u32, H>>,
    /// Its realms (G90), what their natives share, held weakly: each
    /// one's frame, global and entry points, for the agent's other realms.
    links: RefCell<Vec<std::rc::Weak<Shared<H>>>>,
    /// The frame of the realm whose run is under way, if named.
    entry: Cell<Option<u32>>,
    dead: Cell<Option<Death>>,
    /// The realms made as a run reached a frame's document (G90 phase 3
    /// (b)), by frame, until the frame's engine takes each.
    made: RefCell<HashMap<u32, MirelJsRealm<H>>>,
    /// The frame whose realm is being made, if one is: a reach meanwhile
    /// makes none.
    making: Cell<Option<u32>>,
    /// The heap the agent's realms may hold together, and whether a realm
    /// made or gone in a run leaves it to fit once the run ends.
    heap_limit: Cell<usize>,
    heap_unfit: Cell<bool>,
}

impl<H: ScriptingHost> Agent<H> {
    fn new(limits: Limits, stop: Option<Arc<AtomicBool>>) -> Agent<H> {
        let mut agent = Sj::new(AgentOptions {
            heap_limit: limits.heap,
            // The web platform's DOMException, atob and btoa (J5.2b).
            web_platform: Some("Window"),
            ..AgentOptions::default()
        });
        let checks = Rc::new(Cell::new(0));
        let out_of_budget = Rc::new(Cell::new(false));
        let (left, out) = (Rc::clone(&checks), Rc::clone(&out_of_budget));
        // A replayed run's clock and seed (the `replay` feature): `Date`
        // from the archive's time, `Math.random` from its seed.
        #[cfg(feature = "replay")]
        if let Some(replay) = crate::replay::get() {
            agent.set_clock(Some(Box::new(|| {
                crate::replay::now_ms().unwrap_or_default()
            })));
            let _ = replay;
            if let Some(seed) = crate::replay::next_math_seed() {
                agent.set_random_seed(seed);
            }
        }
        agent.set_interrupt(Some(Box::new(move || {
            if stop.as_ref().is_some_and(|s| s.load(Ordering::Relaxed)) {
                return true;
            }
            let n = left.get();
            if n == 0 {
                out.set(true);
                return true;
            }
            left.set(n - 1);
            false
        })));
        let agent = Agent {
            core: Rc::new(Core {
                agent: RefCell::new(agent),
                limits,
                checks,
                out_of_budget,
                work: Cell::new(0),
                realms: Cell::new(0),
                members: Rc::new(Cell::new(0)),
                unborn: RefCell::new(HashMap::new()),
                links: RefCell::new(Vec::new()),
                entry: Cell::new(None),
                dead: Cell::new(None),
                made: RefCell::new(HashMap::new()),
                making: Cell::new(None),
                heap_limit: Cell::new(limits.heap),
                heap_unfit: Cell::new(false),
            }),
        };
        // A module's `import.meta` (HTML's HostGetImportMetaProperties):
        // its `url`, its base URL, and `resolve`, which resolves against it.
        let (core, importing) = (Rc::downgrade(&agent.core), Rc::downgrade(&agent.core));
        agent.core.agent.borrow_mut().scope(|scope| {
            scope.set_import_meta_hook(move |scope, module, meta| {
                let Some(core) = core.upgrade() else {
                    return Ok(());
                };
                import_meta(scope, &core, module, meta)
            });
            // `import()` (HTML's HostLoadImportedModule): its module now
            // if the realm has it, else the graph the engine fetches.
            scope.set_import_hook(move |scope, request| {
                let shared = importing
                    .upgrade()
                    .and_then(|core| current_shared(&core, scope));
                let Some(shared) = shared else {
                    let e = type_thrown(scope, "Failed to fetch dynamically imported module");
                    return match e {
                        Thrown::Value(e) => scope.finish_import(request.id, Err(e)),
                        thrown => Err(thrown),
                    };
                };
                import_requested(scope, &shared, request)
            });
        });
        agent
    }

    /// A handle that does not keep the agent.
    pub fn downgrade(&self) -> WeakAgent<H> {
        WeakAgent(Rc::downgrade(&self.core))
    }

    /// Whether `other` is this very agent.
    pub fn same(&self, other: &Agent<H>) -> bool {
        Rc::ptr_eq(&self.core, &other.core)
    }

    /// Whether any realm is made in it.
    pub fn has_realms(&self) -> bool {
        self.core.realms.get() > 0
    }

    /// How many realms are made in it.
    pub fn realm_count(&self) -> usize {
        self.core.realms.get()
    }

    /// Lends the document of frame `frame`, which has no realm; no run
    /// reaches it on MirelJS yet, so it is taken back as lent.
    pub fn lend_unborn(&self, frame: u32, host: H) {
        self.core.unborn.borrow_mut().insert(frame, host);
    }

    /// The document lent for frame `frame`.
    pub fn take_unborn(&self, frame: u32) -> Option<H> {
        self.core.unborn.borrow_mut().remove(&frame)
    }

    /// The realm made for frame `frame`'s document as a run reached it
    /// (G90 phase 3 (b)), its document lent to it: the frame's engine's
    /// from now on.
    pub fn take_made(&self, frame: u32) -> Option<Box<dyn Realm<H>>> {
        let realm = self.core.made.borrow_mut().remove(&frame)?;
        Some(Box::new(realm))
    }

    /// Whether a run's reach made a realm for frame `frame`.
    pub fn has_made(&self, frame: u32) -> bool {
        self.core.made.borrow().contains_key(&frame)
    }

    /// Drops the realms reaches made that no frame's engine took, and
    /// gives back the documents still lent as unborn: how many realms
    /// went, and the documents.
    pub fn drop_unclaimed(&self) -> (usize, Vec<(u32, H)>) {
        let made = std::mem::take(&mut *self.core.made.borrow_mut());
        let dropped = made.len();
        drop(made);
        let unborn = std::mem::take(&mut *self.core.unborn.borrow_mut());
        (dropped, unborn.into_iter().collect())
    }

    /// The heap its realms may hold together ([`Core::fit_heap`]).
    pub fn heap_limit(&self) -> usize {
        self.core.heap_limit.get()
    }

    /// Whether more than one document is of it, or more than one realm.
    pub fn shared(&self) -> bool {
        self.core.members.get() > 1 || self.core.realms.get() > 1
    }

    /// A document's place in the agent, for as long as it is kept.
    pub fn join(&self) -> Member {
        self.core
            .members
            .set(self.core.members.get().saturating_add(1));
        Member(Rc::clone(&self.core.members))
    }
}

/// An agent not kept ([`Agent::downgrade`]).
pub struct WeakAgent<H: ScriptingHost>(std::rc::Weak<Core<H>>);

impl<H: ScriptingHost> WeakAgent<H> {
    /// The agent, while a realm of it lives.
    pub fn upgrade(&self) -> Option<Agent<H>> {
        self.0.upgrade().map(|core| Agent { core })
    }
}

/// A realm of MirelJS's: its global, its natives, the host lent to them
/// while a run of it is under way.
pub struct MirelJsRealm<H: ScriptingHost> {
    core: Rc<Core<H>>,
    realm: RealmId,
    host: Rc<RefCell<Option<H>>>,
    /// What its natives share: the bindings' entry points among it.
    shared: Rc<Shared<H>>,
    /// The frame it is a window of, set by the engine (`set_frame`).
    own_frame: Option<u32>,
}

impl<H: ScriptingHost> MirelJsRealm<H> {
    fn new(
        kind: &RealmKind,
        agent: &Agent<H>,
        secure: Option<bool>,
    ) -> Result<MirelJsRealm<H>, ScriptError> {
        let core = Rc::clone(&agent.core);
        let secure = secure.unwrap_or(core.limits.secure);
        let host: Rc<RefCell<Option<H>>> = Rc::new(RefCell::new(None));
        let made = core
            .agent
            .borrow_mut()
            .scope(|scope| Self::make_in(scope, &core, kind, secure, &host));
        let realm = Self::finish(&core, made?, host);
        core.fit_heap();
        Ok(realm)
    }

    /// Makes a realm of `kind` in the agent `scope` is of, its natives
    /// given `host`'s slot: the agent's first realm, or a new one, its
    /// bindings run to their end on no page's budget.
    fn make_in(
        scope: &mut Scope<'_>,
        core: &Rc<Core<H>>,
        kind: &RealmKind,
        secure: bool,
        host: &Rc<RefCell<Option<H>>>,
    ) -> Result<(RealmId, Rc<Shared<H>>), ScriptError> {
        let first = core.realms.get() == 0;
        let (checks, out) = (core.checks.get(), core.out_of_budget.get());
        core.out_of_budget.set(false);
        core.checks.set(u32::MAX);
        let made = (|| {
            let realm = if first {
                scope.current_realm()
            } else {
                scope.new_realm()
            }
            .map_err(|e| thrown_error(scope, e, ""))?;
            // Its bindings set up with collections held (J5.7c): what
            // they make is kept, about 4 MB of it, which collecting as it
            // grows would mark over and over; past the budget, collected.
            let shared = scope
                .holding_collection(SETUP_HOLD, |scope| {
                    scope.in_realm(realm, |scope| install(scope, host, core, kind, secure))
                })
                .map_err(|e| thrown_error(scope, e, ""))?;
            Ok((realm, shared))
        })();
        core.checks.set(checks);
        core.out_of_budget.set(out);
        made
    }

    /// A realm made ([`Self::make_in`]), counted and known to the agent.
    fn finish(
        core: &Rc<Core<H>>,
        (realm, shared): (RealmId, Rc<Shared<H>>),
        host: Rc<RefCell<Option<H>>>,
    ) -> MirelJsRealm<H> {
        core.realms.set(core.realms.get() + 1);
        core.links.borrow_mut().push(Rc::downgrade(&shared));
        MirelJsRealm {
            core: Rc::clone(core),
            realm,
            host,
            shared,
            own_frame: None,
        }
    }

    /// Runs `f` in the realm, `host` lent to the natives meanwhile.
    fn with_host<T>(
        &mut self,
        host: &mut H,
        f: impl FnOnce(&mut Scope<'_>, &str) -> T,
        url: &str,
    ) -> T {
        *self.host.borrow_mut() = Some(std::mem::take(host));
        self.core.out_of_budget.set(false);
        self.core.checks.set(self.core.limits.steps.max(1));
        // The realm whose run is under way is the agent's entry (G90).
        let entered = self.own_frame.or(self.shared.frame.get());
        let outer = self.core.entry.replace(entered);
        let (realm, shared) = (self.realm, Rc::clone(&self.shared));
        let r = self.core.agent.borrow_mut().scope(|scope| {
            scope.in_realm(realm, |scope| {
                // The window's names as the document now is (gap batch A).
                let _ = sync_named(scope, &shared);
                f(scope, url)
            })
        });
        self.core.entry.set(outer);
        *host = self.host.borrow_mut().take().unwrap_or_default();
        if self.core.heap_unfit.replace(false) {
            self.core.fit_heap();
        }
        r
    }
}

impl<H: ScriptingHost> Core<H> {
    /// Sets the heap its realms may hold together (G90): its first
    /// realm's limit, and [`crate::REALM_HEAP`] more for each after it, up
    /// to [`crate::MAX_AGENT_HEAP`] (or the first's, if more). Left to the
    /// run's end when the agent is in a run.
    fn fit_heap(&self) {
        let cap = crate::MAX_AGENT_HEAP.max(self.limits.heap);
        let more = self.realms.get().saturating_sub(1);
        let limit = self
            .limits
            .heap
            .saturating_add(crate::REALM_HEAP.saturating_mul(more))
            .min(cap);
        self.heap_limit.set(limit);
        match self.agent.try_borrow_mut() {
            Ok(mut agent) => agent.set_heap_limit(limit),
            Err(_) => self.heap_unfit.set(true),
        }
    }
}

impl<H: ScriptingHost> Drop for MirelJsRealm<H> {
    fn drop(&mut self) {
        self.core
            .realms
            .set(self.core.realms.get().saturating_sub(1));
        self.core.fit_heap();
        let own = Rc::as_ptr(&self.shared);
        self.core
            .links
            .borrow_mut()
            .retain(|link| link.strong_count() > 0 && link.as_ptr() != own);
    }
}

/// The engine's part of what the bindings take, their third argument
/// (J5.4a): MirelJS's errors, functions' text and clock read as the
/// reference browser's already, so it gives the console Error's own
/// stack state as V8 has it, which the console reads a stack with. A
/// page sees it changed only while a console call's previews run its
/// getters (J5.4c makes it MirelJS's own, out of a page's reach).
const ENGINE: &str = r#"(function () {
  'use strict';
  const E = Error;
  const own = Object.getOwnPropertyDescriptor;
  const pair = (get, set) => own({ get v() { return get(); }, set v(x) { set(x); } }, 'v');
  return {
    stackLimit: pair(() => E.stackTraceLimit, (n) => { E.stackTraceLimit = n; }),
    prepareStack: pair(
      () => { const d = own(E, 'prepareStackTrace'); return d === undefined ? undefined : d.value; },
      (f) => { if (f === undefined) { delete E.prepareStackTrace; } else { E.prepareStackTrace = f; } },
    ),
    errorStack: function () { return this.stack; },
    traceNulls() {},
  };
})()"#;

/// The natives' plain fields, which are values, not functions.
const PLAIN_FIELDS: &[&str] = &[
    "secure",
    "realmKind",
    "workerName",
    "traceNulls",
    "wasmModuleLimit",
];

/// Every native the bindings name (`native.name`), read from their
/// sources once a process: each one MirelJS does not give yet throws.
fn native_names() -> &'static [&'static str] {
    static NAMES: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| {
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
        let mut names = Vec::new();
        let sources = std::iter::once(crate::bindings::BOOTSTRAP)
            .chain(crate::bindings::CHUNKS.iter().map(|&(_, _, source)| source));
        for source in sources {
            let mut from = 0;
            while let Some(at) = source[from..].find("native.") {
                let start = from + at;
                let name_at = start + "native.".len();
                let tail = &source[name_at..];
                let end = tail.find(|c: char| !word(c)).unwrap_or(tail.len());
                let alone = source[..start]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !word(c) && c != '.');
                if alone && end > 0 {
                    names.push(&tail[..end]);
                }
                from = name_at + end;
            }
        }
        names.sort_unstable();
        names.dedup();
        names
    })
}

/// A native's argument as MirelJS gives it, read once, before the table
/// decodes it (J5.4b): an array's elements one level down.
enum Plain {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Plain>),
    Other,
}

/// A native's arguments, read for the table of natives
/// (`crate::natives`), and the bytes the realm's bindings copied for
/// them (G255 step 7a), which a native takes by token.
struct MirelArgs<'a> {
    values: Vec<Plain>,
    held: Option<&'a RefCell<BytesHeld>>,
}

impl<'a> MirelArgs<'a> {
    fn read<'s>(
        scope: &mut Scope<'s>,
        args: &[Local<'s>],
        is_array: Local<'s>,
        held: Option<&'a RefCell<BytesHeld>>,
    ) -> JsResult<'s, MirelArgs<'a>> {
        let mut values = Vec::with_capacity(args.len());
        for &arg in args {
            values.push(plain(scope, arg, Some(is_array))?);
        }
        Ok(MirelArgs { values, held })
    }

    fn get(&self, i: usize) -> &Plain {
        self.values.get(i).unwrap_or(&Plain::Undefined)
    }
}

/// `v` read as a [`Plain`]; an array's elements too while `is_array` is
/// given (one level).
fn plain<'s>(
    scope: &mut Scope<'s>,
    v: Local<'s>,
    is_array: Option<Local<'s>>,
) -> JsResult<'s, Plain> {
    if scope.is_undefined(v) {
        return Ok(Plain::Undefined);
    }
    if scope.is_null(v) {
        return Ok(Plain::Null);
    }
    if let Some(b) = scope.as_bool(v) {
        return Ok(Plain::Bool(b));
    }
    if let Some(n) = scope.as_number(v) {
        return Ok(Plain::Number(n));
    }
    if let Some(text) = scope.string_text(v) {
        return Ok(Plain::String(text));
    }
    let Some(is_array) = is_array.filter(|_| scope.is_object(v)) else {
        return Ok(Plain::Other);
    };
    let undefined = scope.undefined();
    let array = scope.call(is_array, undefined, &[v])?;
    if scope.as_bool(array) != Some(true) {
        return Ok(Plain::Other);
    }
    let key = scope.key("length");
    let length = scope.get_property(v, key)?;
    let length = scope.as_number(length).unwrap_or(0.0).clamp(0.0, 1e7) as usize;
    let mut elements = Vec::with_capacity(length.min(4096));
    for i in 0..length {
        let key = scope.key(&i.to_string());
        let element = scope.get_property(v, key)?;
        elements.push(plain(scope, element, None)?);
    }
    Ok(Plain::Array(elements))
}

impl ArgSource for MirelArgs<'_> {
    fn count(&self) -> usize {
        self.values.len()
    }

    fn is_undefined(&self, i: usize) -> bool {
        matches!(self.get(i), Plain::Undefined)
    }

    fn is_null(&self, i: usize) -> bool {
        matches!(self.get(i), Plain::Null)
    }

    fn is_array(&self, i: usize) -> bool {
        matches!(self.get(i), Plain::Array(_))
    }

    fn is_string(&self, i: usize) -> bool {
        matches!(self.get(i), Plain::String(_))
    }

    fn as_number(&self, i: usize) -> Option<f64> {
        match self.get(i) {
            Plain::Number(n) => Some(*n),
            _ => None,
        }
    }

    fn as_bool(&self, i: usize) -> Option<bool> {
        match self.get(i) {
            Plain::Bool(b) => Some(*b),
            _ => None,
        }
    }

    fn as_string(&self, i: usize) -> Result<Option<String>, ArgError> {
        match self.get(i) {
            Plain::String(text) => Ok(Some(text.clone())),
            _ => Ok(None),
        }
    }

    fn array_numbers(&self, i: usize) -> Result<Option<Vec<f64>>, ArgError> {
        match self.get(i) {
            Plain::Array(elements) => Ok(Some(
                elements
                    .iter()
                    .map(|e| match e {
                        Plain::Number(n) => *n,
                        _ => 0.0,
                    })
                    .collect(),
            )),
            _ => Ok(None),
        }
    }

    fn array_strings(&self, i: usize) -> Result<Option<Vec<String>>, ArgError> {
        match self.get(i) {
            Plain::Array(elements) => elements
                .iter()
                .map(|e| match e {
                    Plain::String(text) => Ok(text.clone()),
                    _ => Err(ArgError::Type("not a string")),
                })
                .collect::<Result<Vec<String>, ArgError>>()
                .map(Some),
            _ => Ok(None),
        }
    }

    fn take_bytes(&self, number: f64) -> Option<Vec<u8>> {
        // The bytes the bindings copied (G255 step 7a, J5.4m), once.
        self.held?.borrow_mut().take(token_of(number)?)
    }
}

/// What a native throws for the table's refusal of its arguments: a
/// `TypeError` with its message (an internal refusal too: MirelJS has no
/// error of the engine's own kind).
fn arg_thrown<'s>(scope: &mut Scope<'s>, error: ArgError) -> Thrown<'s> {
    match scope.new_error(mireljs::ErrorKind::TypeError, message_of(error)) {
        Ok(e) => Thrown::Value(e),
        Err(thrown) => thrown,
    }
}

fn message_of(error: ArgError) -> &'static str {
    match error {
        ArgError::Type(message) | ArgError::Internal(message) => message,
        ArgError::Raised => "an argument could not be read",
    }
}

/// What a native throws for the host's refusal: a `DOMException` by its
/// name, or a `TypeError` or `RangeError` of ECMAScript's.
fn dom_thrown<'s>(scope: &mut Scope<'s>, error: &DomError) -> Thrown<'s> {
    let made = match error.name {
        "TypeError" => scope.new_error(mireljs::ErrorKind::TypeError, &error.message),
        "RangeError" => scope.new_error(mireljs::ErrorKind::RangeError, &error.message),
        name => scope.new_dom_exception(name, &error.message),
    };
    match made {
        Ok(e) => Thrown::Value(e),
        Err(thrown) => thrown,
    }
}

/// A `TypeError` that `what` is not on MirelJS yet.
fn not_yet_thrown<'s>(scope: &mut Scope<'s>, what: &str) -> Thrown<'s> {
    let message = format!("{what} is not on MirelJS yet");
    match scope.new_error(mireljs::ErrorKind::TypeError, &message) {
        Ok(e) => Thrown::Value(e),
        Err(thrown) => thrown,
    }
}

/// The host's answer as a value of MirelJS's.
fn answer_value<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    answer: Answer,
) -> JsResult<'s, Local<'s>> {
    let oom = |_| Thrown::Terminated;
    let proto = scope.get_global(&shared.array_proto);
    Ok(match answer {
        Answer::Nothing => scope.undefined(),
        Answer::Bool(b) => scope.boolean(b),
        Answer::Number(n) => scope.number(n),
        Answer::Node(Some(node)) => scope.number(node.0 as f64),
        Answer::Node(None) | Answer::MaybeString(None) | Answer::Fetched(None) => scope.null(),
        Answer::String(text) | Answer::MaybeString(Some(text)) => {
            scope.string(&text).map_err(oom)?
        }
        Answer::Nodes(nodes) => {
            let numbers: Vec<f64> = nodes.into_iter().map(|n| n.0 as f64).collect();
            number_array(scope, proto, &numbers)?
        }
        Answer::Numbers(numbers) => number_array(scope, proto, &numbers)?,
        Answer::Pins(pins) => {
            let array = scope.array(Some(proto)).map_err(oom)?;
            for (i, (node, connected)) in pins.into_iter().enumerate() {
                let (n, c) = (scope.number(node.0 as f64), scope.boolean(connected));
                let key = scope.key(&(2 * i).to_string());
                scope.set_property(array, key, n)?;
                let key = scope.key(&(2 * i + 1).to_string());
                scope.set_property(array, key, c)?;
            }
            array
        }
        Answer::Strings(texts) => {
            let array = scope.array(Some(proto)).map_err(oom)?;
            for (i, text) in texts.iter().enumerate() {
                let v = scope.string(text).map_err(oom)?;
                let key = scope.key(&i.to_string());
                scope.set_property(array, key, v)?;
            }
            array
        }
        Answer::Bytes(bytes) => scope.array_buffer_from(bytes)?,
        Answer::Pair(text, bytes) => {
            let array = scope.array(Some(proto)).map_err(oom)?;
            let (text, bytes) = (
                scope.string(&text).map_err(oom)?,
                scope.array_buffer_from(bytes)?,
            );
            let key = scope.key("0");
            scope.set_property(array, key, text)?;
            let key = scope.key("1");
            scope.set_property(array, key, bytes)?;
            array
        }
        Answer::Fetched(Some(answer)) => fetch_answer(scope, shared, &answer)?,
    })
}

fn number_array<'s>(
    scope: &mut Scope<'s>,
    proto: Local<'s>,
    numbers: &[f64],
) -> JsResult<'s, Local<'s>> {
    let array = scope.array(Some(proto)).map_err(|_| Thrown::Terminated)?;
    for (i, &n) in numbers.iter().enumerate() {
        let v = scope.number(n);
        let key = scope.key(&i.to_string());
        scope.set_property(array, key, v)?;
    }
    Ok(array)
}

/// `source`'s value, run as the classic script named `url`.
fn made<'s>(scope: &mut Scope<'s>, source: &str, url: &str) -> JsResult<'s, Local<'s>> {
    match scope.run_classic(source, url) {
        mireljs::Classic::Value(v) => Ok(v),
        mireljs::Classic::Threw(e) => Err(Thrown::Value(e)),
        mireljs::Classic::Unparsed { error, .. } => Err(Thrown::Value(error)),
        mireljs::Classic::Terminated => Err(Thrown::Terminated),
    }
}

/// `source`'s value, run as the classic script named `url` as the
/// platform's own code: its functions' text native code's (J5.2i), as
/// QuickJS-ng's backend reads its bindings without their source.
fn native_made<'s>(
    scope: &mut Scope<'s>,
    source: &'static str,
    url: &str,
) -> JsResult<'s, Local<'s>> {
    // Compiled once a process, each realm running the same code (J5.7a);
    // one that does not compile is run as it is, its SyntaxError thrown.
    let ran = match compiled_once(source) {
        Some(compiled) => scope.run_compiled(&compiled, url),
        None => scope.run_classic_native(source, url),
    };
    match ran {
        mireljs::Classic::Value(v) => Ok(v),
        mireljs::Classic::Threw(e) => Err(Thrown::Value(e)),
        mireljs::Classic::Unparsed { error, .. } => Err(Thrown::Value(error)),
        mireljs::Classic::Terminated => Err(Thrown::Terminated),
    }
}

/// The heap a realm's setup may grow by with collections held (J5.7c):
/// four times what Mirel's bindings make.
const SETUP_HOLD: usize = 16 << 20;

/// The bindings' script `source` compiled once a process as native code
/// (J5.7a): every realm of every agent, on any thread, runs the same
/// compiled code, as QuickJS-ng's backend reads its bindings' bytecode
/// once. `None` for a source that does not compile.
fn compiled_once(source: &'static str) -> Option<mireljs::Compiled> {
    static COMPILED: std::sync::OnceLock<
        std::sync::Mutex<HashMap<usize, Option<mireljs::Compiled>>>,
    > = std::sync::OnceLock::new();
    let cache = COMPILED.get_or_init(Default::default);
    let key = source.as_ptr() as usize;
    if let Some(found) = cache.lock().ok()?.get(&key) {
        return found.clone();
    }
    // Read from the bytes compiled at build time if they are there and
    // this MirelJS's (J5.7b), else compiled; outside the lock: two
    // threads may both make it the first time, the later one kept.
    let made = embedded(source).or_else(|| mireljs::Compiled::native(source).ok());
    cache.lock().ok()?.insert(key, made.clone());
    made
}

/// The bindings compiled for MirelJS at build time (`build.rs`).
mod built {
    include!(concat!(env!("OUT_DIR"), "/mireljs_bindings.rs"));
}

/// The bindings' script `source` as `build.rs` compiled it (J5.7b), by
/// its length and the hash of its text: `None` if it is not among them,
/// or if its bytes are refused (another MirelJS's stamp, or bytes that
/// do not hold a sound unit), which then is compiled as it is.
fn embedded(source: &str) -> Option<mireljs::Compiled> {
    let hash = source.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, b| {
        (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    let &(_, _, bytes) = built::COMPILED
        .iter()
        .find(|&&(h, len, _)| h == hash && len == source.len())?;
    mireljs::Compiled::from_bytes(bytes).ok()
}

/// A run's uncaught exception `e`, placed where it was thrown as the
/// reference browser places it in the window's `error` event (J5.2h):
/// its `throw`, not where the error was made.
fn placed<'s>(scope: &mut Scope<'s>, e: Local<'s>, url: &str) -> ScriptError {
    let mut error = thrown_error(scope, Thrown::Value(e), url);
    if let Some((at, line, column)) = scope.thrown_at(e) {
        error.url = at;
        error.line = line;
        error.column = column;
    }
    error
}

/// What the realm's natives share: the host lent while a run is under
/// way, the agent's budget, and the bindings' entry points once made.
struct Shared<H: ScriptingHost> {
    host: Rc<RefCell<Option<H>>>,
    core: Rc<Core<H>>,
    /// `Array.isArray`, the original, for reading arguments.
    is_array: Global,
    /// `Array.prototype`, the original: the arrays the natives make are
    /// the realm's arrays, as QuickJS-ng's are.
    array_proto: Global,
    /// `Object.prototype`, the original, for the objects they make.
    object_proto: Global,
    /// `String`, the original: the console's text of a value.
    string_fn: Global,
    /// The bootstrap's entry points (M26), which the natives call when
    /// the host wakes the bindings.
    entries: RefCell<Option<Global>>,
    /// Its global object, for the agent's other realms (G90 phase 2).
    global: Global,
    /// The frame its document is of, once the engine names it.
    frame: Cell<Option<u32>>,
    /// Its id in the agent, by which the agent's hooks find it.
    realm: RealmId,
    /// Whether it may import CSS modules: a window's, not a worker's.
    css: bool,
    /// Its modules (D61).
    modules: Modules,
    /// The bytes its bindings copied for its natives (G255 step 7a), and
    /// `ArrayBuffer.prototype`'s `byteLength` and `detached` getters as
    /// the realm began, which check a buffer before a copy (J5.4m).
    held: RefCell<BytesHeld>,
    byte_length: Global,
    detached: Global,
    /// The natives the bindings name that MirelJS has not: none since
    /// J5.6c, which the tests hold to.
    not_yet: RefCell<Vec<&'static str>>,
}

/// A realm's modules (D61): those the engine gave and the realm has not
/// compiled, those compiled, each one's base URL (what its imports
/// resolve against and its `import.meta.url`), and the failures kept, so
/// that a module that failed throws what it threw for every graph that
/// holds it. All by name ([`crate::module_name`]).
#[derive(Default)]
struct Modules {
    given: RefCell<HashMap<String, (String, String)>>,
    compiled: RefCell<HashMap<String, Rc<Global>>>,
    bases: RefCell<HashMap<String, String>>,
    failed: RefCell<HashMap<String, Rc<Global>>>,
    /// The inline modules named so far.
    inline: Cell<u32>,
    /// The `import()`s waiting for the graph the engine fetches, by the
    /// number the host was asked by.
    imports: RefCell<HashMap<u32, mireljs::ImportId>>,
    /// The numbers asked so far.
    asked: Cell<u32>,
    /// The URL of the script or module whose run is under way: the
    /// active script where no frame of the stack names one.
    current: RefCell<String>,
}

/// The natives and the bindings, installed in the realm `scope` is in
/// (J5.4b): the bootstrap run with MirelJS's natives, its `engine`
/// MirelJS's own. Every row of the table of the DOM's natives is the
/// host's call; console, the title and the clock beside them; every other
/// native the bindings name throws that it is not on MirelJS yet.
fn install<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    host: &Rc<RefCell<Option<H>>>,
    core: &Rc<Core<H>>,
    kind: &RealmKind,
    secure: bool,
) -> JsResult<'s, Rc<Shared<H>>> {
    let oom = |_| Thrown::Terminated;
    let natives = scope.object(None).map_err(oom)?;
    let is_array = made(scope, "Array.isArray", "mireljs-natives")?;
    let global_object = scope.global_object().map_err(oom)?;
    let array_proto = made(scope, "Array.prototype", "mireljs-natives")?;
    let object_proto = made(scope, "Object.prototype", "mireljs-natives")?;
    let string_fn = made(scope, "String", "mireljs-natives")?;
    let getter = |name: &str| {
        format!("Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, '{name}').get")
    };
    let byte_length = made(scope, &getter("byteLength"), "mireljs-natives")?;
    let detached = made(scope, &getter("detached"), "mireljs-natives")?;
    let shared = Rc::new(Shared {
        host: Rc::clone(host),
        core: Rc::clone(core),
        is_array: scope.global(is_array),
        array_proto: scope.global(array_proto),
        object_proto: scope.global(object_proto),
        string_fn: scope.global(string_fn),
        global: scope.global(global_object),
        frame: Cell::new(None),
        realm: scope.current_realm()?,
        css: matches!(kind, RealmKind::Window | RealmKind::DevTools),
        modules: Modules::default(),
        entries: RefCell::new(None),
        held: RefCell::default(),
        byte_length: scope.global(byte_length),
        detached: scope.global(detached),
        not_yet: RefCell::default(),
    });
    // The plain fields.
    let secure = scope.boolean(secure);
    let key = scope.key("secure");
    scope.set_property(natives, key, secure)?;
    let (realm_kind, worker) = match kind {
        RealmKind::Window => ("window", None),
        RealmKind::DevTools => ("devtools", None),
        RealmKind::ServiceWorker => ("serviceworker", None),
        RealmKind::DedicatedWorker { name } => ("worker", Some(name.as_str())),
    };
    let text = scope.string(realm_kind).map_err(oom)?;
    let key = scope.key("realmKind");
    scope.set_property(natives, key, text)?;
    if let Some(name) = worker {
        let text = scope.string(name).map_err(oom)?;
        let key = scope.key("workerName");
        scope.set_property(natives, key, text)?;
    }
    // The table of the DOM's natives: each the host's call.
    let mut given: Vec<&str> = PLAIN_FIELDS.to_vec();
    for &(name, decode) in NATIVES {
        let shared = Rc::clone(&shared);
        let f = scope.native_function(name, 0, move |scope, _, args| {
            dom_native(scope, &shared, name, decode, args)
        })?;
        let key = scope.key(name);
        scope.set_property(natives, key, f)?;
        given.push(name);
    }
    // The bytes the bindings copy for the natives (G255 step 7a), as
    // QuickJS-ng's backend copies them (J5.4m).
    for (name, f) in bytes_natives(scope, &shared)? {
        let key = scope.key(name);
        scope.set_property(natives, key, f)?;
        given.push(name);
    }
    // `Intl`'s natives (D63), the engine-neutral table's (J5.5b): pure
    // computation, which never reaches the host, its formatters kept per
    // realm as QuickJS-ng's backend keeps them.
    let cache: Rc<RefCell<crate::intl::Cache>> = Rc::default();
    for &(name, native) in INTL_NATIVES {
        let (shared, cache) = (Rc::clone(&shared), Rc::clone(&cache));
        let f = scope.native_function(name, 0, move |scope, _, args| {
            intl_native(scope, &shared, native, &cache, args)
        })?;
        let key = scope.key(name);
        scope.set_property(natives, key, f)?;
        given.push(name);
    }
    // UTF-8's natives, computed here, the bytes they decode taken by the
    // realm's held copies' tokens.
    for &(name, native) in TEXT_NATIVES {
        let own = Rc::clone(&shared);
        let f = scope.native_function(name, 0, move |scope, _, args| {
            let is_array = scope.get_global(&own.is_array);
            let read = MirelArgs::read(scope, args, is_array, Some(&own.held))?;
            match native(&Args::new(&read)) {
                Ok(answer) => answer_value(scope, &own, answer),
                Err(error) => Err(arg_thrown(scope, error)),
            }
        })?;
        let key = scope.key(name);
        scope.set_property(natives, key, f)?;
        given.push(name);
    }
    // WebAssembly's natives (M29), the engine-neutral table's and the
    // memories' buffers over their own bytes (J5.6c).
    for (name, f) in wasm_natives(scope, &shared)? {
        let key = scope.key(name);
        scope.set_property(natives, key, f)?;
        given.push(name);
    }
    // The console, the title and the clock.
    let own = Rc::clone(&shared);
    let console = scope.native_function("consoleMessage", 6, move |scope, _, args| {
        console_message(scope, &own, args)
    })?;
    let lent = Rc::clone(host);
    let title = scope.native_function("title", 0, move |scope, _, _| {
        let text = lent
            .borrow_mut()
            .as_mut()
            .map(|h| h.title())
            .unwrap_or_default();
        scope.string(&text).map_err(|_| Thrown::Terminated)
    })?;
    let lent = Rc::clone(host);
    let set_title = scope.native_function("setTitle", 1, move |scope, _, args| {
        let text = args.first().map(|&a| scope.to_text(a)).transpose()?;
        if let Some(h) = lent.borrow_mut().as_mut() {
            h.set_title(text.unwrap_or_default());
        }
        Ok(scope.undefined())
    })?;
    let wall_clock = scope.native_function("wallClock", 0, |scope, _, _| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |since| since.as_millis() as f64);
        Ok(scope.number(now))
    })?;
    for (name, f) in [
        ("consoleMessage", console),
        ("title", title),
        ("setTitle", set_title),
        ("wallClock", wall_clock),
    ] {
        let key = scope.key(name);
        scope.set_property(natives, key, f)?;
        given.push(name);
    }
    // What the bindings report exceptions and compile code with (M26),
    // what a structured clone cannot tell by script (M31), and the
    // binding chunks (D64): the inventory's other natives (J5.4c).
    let mut other = other_natives(scope, host, &shared)?;
    other.extend(frame_natives(scope, &shared)?);
    // The active script (HTML's GetActiveScriptOrModule): the first
    // script's or module's frame of the stack, past the bindings' and
    // code a string compiled, else the script whose run is under way; a
    // timer's string is compiled with it.
    let own = Rc::clone(&shared);
    let active_script = scope.native_function("activeScript", 0, move |scope, _, _| {
        let found = {
            let stack = scope.stack();
            (0..stack.depth())
                .filter_map(|level| stack.script_at(level))
                .find(|url| {
                    !url.is_empty()
                        && !crate::bindings::is_bindings(url)
                        && !url.contains(crate::MODULE_MARK)
                })
                .map(str::to_owned)
        };
        let url = found.unwrap_or_else(|| own.modules.current.borrow().clone());
        scope.string(&url).map_err(|_| Thrown::Terminated)
    })?;
    other.push(("activeScript", active_script));
    for (name, f) in other {
        let key = scope.key(name);
        scope.set_property(natives, key, f)?;
        given.push(name);
    }
    // Every other native the bindings name: not on MirelJS yet (none
    // since J5.6c, which the tests hold to).
    for &name in native_names() {
        if given.contains(&name) {
            continue;
        }
        shared.not_yet.borrow_mut().push(name);
        let f = scope.native_function(name, 0, move |scope, _, _| {
            Err(not_yet_thrown(scope, &format!("the native {name}")))
        })?;
        let key = scope.key(name);
        scope.set_property(natives, key, f)?;
    }
    // A window's `window` and `self` are its global; a worker's `self`
    // is its scope's (M31), which the bindings make. MirelJS's global
    // has no `performance`, and `SharedArrayBuffer` only when asked for.
    if matches!(kind, RealmKind::Window | RealmKind::DevTools) {
        let global = scope.global_object().map_err(oom)?;
        for name in ["window", "self"] {
            let key = scope.key(name);
            scope.set_property(global, key, global)?;
        }
    }
    let bootstrap = native_made(
        scope,
        crate::bindings::BOOTSTRAP,
        crate::bindings::BOOTSTRAP_NAME,
    )?;
    let engine = native_made(scope, ENGINE, "mireljs-engine")?;
    let global = scope.global_object().map_err(oom)?;
    let undefined = scope.undefined();
    let entries = scope.call(bootstrap, undefined, &[natives, global, engine])?;
    *shared.entries.borrow_mut() = Some(scope.global(entries));
    Ok(shared)
}

/// The realm of the agent's whose run is in `scope`, as its natives share
/// it.
fn current_shared<H: ScriptingHost>(
    core: &Core<H>,
    scope: &mut Scope<'_>,
) -> Option<Rc<Shared<H>>> {
    let realm = scope.current_realm().ok()?;
    core.links
        .borrow()
        .iter()
        .filter_map(std::rc::Weak::upgrade)
        .find(|link| link.realm == realm)
}

/// A module's `import.meta`: `url`, the base URL of its realm's record of
/// it, and `resolve`, a specifier resolved against that base by the host.
fn import_meta<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    core: &Core<H>,
    module: Local<'s>,
    meta: Local<'s>,
) -> JsResult<'s, ()> {
    let Some(shared) = current_shared(core, scope) else {
        return Ok(());
    };
    let url = scope.module_url(module);
    let base = shared
        .modules
        .bases
        .borrow()
        .get(&url)
        .cloned()
        .unwrap_or(url);
    let text = scope.string(&base).map_err(|_| Thrown::Terminated)?;
    let key = scope.key("url");
    scope.set_property(meta, key, text)?;
    let weak = Rc::downgrade(&shared);
    let resolve = scope.native_function("resolve", 1, move |scope, _, args| {
        let Some(shared) = weak.upgrade() else {
            return Ok(scope.undefined());
        };
        let specifier = match args.first() {
            Some(&a) => scope.to_text(a)?,
            None => "undefined".to_owned(),
        };
        let url = resolve_specifier(scope, &shared, &base, &specifier)?;
        scope.string(&url).map_err(|_| Thrown::Terminated)
    })?;
    let key = scope.key("resolve");
    scope.set_property(meta, key, resolve)
}

/// `specifier` of the script or module whose base URL is `base`, resolved
/// by the host: a URL, or the `TypeError` it throws. A name too long is
/// refused before the host is asked.
fn resolve_specifier<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    base: &str,
    specifier: &str,
) -> JsResult<'s, String> {
    if shared.core.out_of_budget.get() {
        return Err(Thrown::Terminated);
    }
    if specifier.len() > crate::MAX_SPECIFIER_BYTES {
        let message = format!(
            "Module specifiers are limited to {} bytes.",
            crate::MAX_SPECIFIER_BYTES
        );
        return Err(type_thrown(scope, &message));
    }
    let call = Call::ResolveModule {
        base: base.to_owned(),
        specifier: specifier.to_owned(),
    };
    let asked = shared
        .host
        .borrow_mut()
        .as_mut()
        .map(|host| (host.dom(call), host.take_work()));
    let Some((answer, work)) = asked else {
        return Err(type_thrown(
            scope,
            "Failed to fetch dynamically imported module",
        ));
    };
    charge(&shared.core, work);
    match answer {
        Ok(Answer::String(url)) if !crate::bindings::is_bindings(&url) => Ok(url),
        Ok(_) => Err(type_thrown(
            scope,
            &format!("Failed to resolve module specifier \"{specifier}\"."),
        )),
        Err(error) => Err(dom_thrown(scope, &error)),
    }
}

/// A `TypeError` with `message`, thrown.
fn type_thrown<'s>(scope: &mut Scope<'s>, message: &str) -> Thrown<'s> {
    match scope.new_error(mireljs::ErrorKind::TypeError, message) {
        Ok(e) => Thrown::Value(e),
        Err(thrown) => thrown,
    }
}

/// A `SyntaxError` with `message`, thrown.
fn syntax_thrown<'s>(scope: &mut Scope<'s>, message: &str) -> Thrown<'s> {
    match scope.new_error(mireljs::ErrorKind::SyntaxError, message) {
        Ok(e) => Thrown::Value(e),
        Err(thrown) => thrown,
    }
}

/// The kind of module a request's attributes ask for (HTML's "module
/// type allowed"): a key other than `type` is a static import's syntax
/// error; a type unknown, or CSS in a worker, a type error.
fn requested_kind<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    attributes: &[(String, String)],
) -> JsResult<'s, crate::ModuleKind> {
    let mut kind = crate::ModuleKind::Js;
    for (key, value) in attributes {
        if key != "type" {
            return Err(syntax_thrown(
                scope,
                &format!("Invalid attribute key \"{key}\"."),
            ));
        }
        kind = match crate::ModuleKind::of_type(value) {
            Some(crate::ModuleKind::Css) if !shared.css => {
                return Err(type_thrown(scope, "\"css\" is not a valid module type."));
            }
            Some(kind) => kind,
            None => {
                return Err(type_thrown(
                    scope,
                    &format!("\"{value}\" is not a valid module type."),
                ));
            }
        };
    }
    Ok(kind)
}

/// The module named `name` in the realm: compiled before, or compiled now
/// of what the engine gave (a JSON, CSS or text one made with its value
/// as its default export); a failure kept and thrown again.
fn module_named<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    name: &str,
) -> JsResult<'s, Local<'s>> {
    let compiled = shared.modules.compiled.borrow().get(name).cloned();
    if let Some(module) = compiled {
        return Ok(scope.get_global(&module));
    }
    let failed = shared.modules.failed.borrow().get(name).cloned();
    if let Some(error) = failed {
        return Err(Thrown::Value(scope.get_global(&error)));
    }
    let given = shared.modules.given.borrow_mut().remove(name);
    let (url, kind) = crate::module_of_name(name);
    let Some((base, text)) = given else {
        return Err(type_thrown(
            scope,
            &format!("Failed to load module script: {url}"),
        ));
    };
    let made = match kind {
        crate::ModuleKind::Js => scope.compile_module(&text, name),
        crate::ModuleKind::Json => scope.json_module(&text, name),
        crate::ModuleKind::Text => match scope.string(&text) {
            Ok(value) => scope.default_export_module(value, name),
            Err(_) => Err(Thrown::Terminated),
        },
        crate::ModuleKind::Css => css_module(scope, shared, &text, &base)
            .and_then(|sheet| scope.default_export_module(sheet, name)),
    };
    match made {
        Ok(module) => {
            let kept = Rc::new(scope.global(module));
            shared
                .modules
                .compiled
                .borrow_mut()
                .insert(name.to_owned(), kept);
            shared
                .modules
                .bases
                .borrow_mut()
                .insert(name.to_owned(), base);
            Ok(module)
        }
        Err(Thrown::Value(error)) => {
            let kept = Rc::new(scope.global(error));
            shared
                .modules
                .failed
                .borrow_mut()
                .insert(name.to_owned(), kept);
            Err(Thrown::Value(error))
        }
        Err(thrown) => Err(thrown),
    }
}

/// A CSS module's style sheet, constructed by the bindings of `text`, its
/// URLs resolved against `base`.
fn css_module<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    text: &str,
    base: &str,
) -> JsResult<'s, Local<'s>> {
    let entries = match shared.entries.borrow().as_ref() {
        Some(entries) => scope.get_global(entries),
        None => return Err(type_thrown(scope, "No style sheet can be made.")),
    };
    let key = scope.key("cssModule");
    let make = scope.get_property(entries, key)?;
    let (text, base) = (
        scope.string(text).map_err(|_| Thrown::Terminated)?,
        scope.string(base).map_err(|_| Thrown::Terminated)?,
    );
    let undefined = scope.undefined();
    scope.call(make, undefined, &[text, base])
}

/// Links module `root` of the realm: each import resolved against its
/// importer's base URL by the host, the module it names made of what the
/// engine gave.
fn link<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    root: Local<'s>,
) -> JsResult<'s, ()> {
    scope.link_module(root, |scope, referrer, request| {
        let referrer = scope.module_url(referrer);
        let base = shared
            .modules
            .bases
            .borrow()
            .get(&referrer)
            .cloned()
            .unwrap_or(referrer);
        let kind = requested_kind(scope, shared, &request.attributes)?;
        let url = resolve_specifier(scope, shared, &base, &request.specifier)?;
        module_named(scope, shared, &crate::module_name(&url, kind))
    })
}

/// The agent's realm whose frame is `frame`, if one is (G90 phase 2).
fn realm_of_frame<H: ScriptingHost>(core: &Core<H>, frame: u32) -> Option<Rc<Shared<H>>> {
    core.links
        .borrow()
        .iter()
        .filter_map(std::rc::Weak::upgrade)
        .find(|link| link.frame.get() == Some(frame))
}

/// A frame of the agent with no realm, reached by a run (G90 phase 3
/// (b)): its realm made now, of the document lent to the agent for it or
/// the blank the run's host makes for an `iframe` it inserted, named the
/// frame's, kept for the frame's engine; its global. `None` when there is
/// neither (another agent's frame: the cross-origin window answers), or
/// the frame's realm is being made. A realm that could not be made leaves
/// nothing: its document goes back, and the reach throws the error.
fn reach_frame<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    own: &Shared<H>,
    frame: u32,
) -> JsResult<'s, Option<Local<'s>>> {
    let core = Rc::clone(&own.core);
    if core.making.get().is_some() {
        return Ok(None);
    }
    let unborn = core.unborn.borrow_mut().remove(&frame);
    let from_unborn = unborn.is_some();
    let host = match unborn {
        Some(host) => host,
        None => match own
            .host
            .borrow_mut()
            .as_mut()
            .and_then(|h| h.blank_frame(frame))
        {
            Some(host) => host,
            None => return Ok(None),
        },
    };
    let mut host = host;
    let (secure, guarded) = host.reached_as();
    core.making.set(Some(frame));
    let slot: Rc<RefCell<Option<H>>> = Rc::new(RefCell::new(Some(host)));
    let made = MirelJsRealm::make_in(scope, &core, &RealmKind::Window, secure, &slot);
    let made = match made {
        Ok(made) => made,
        Err(error) => {
            core.making.set(None);
            if from_unborn && let Some(host) = slot.borrow_mut().take() {
                core.unborn.borrow_mut().insert(frame, host);
            }
            return Err(type_thrown(scope, &error.message));
        }
    };
    let mut realm = MirelJsRealm::finish(&core, made, slot);
    realm.set_frame(frame);
    realm.name_frame(Some(frame));
    // Code from strings asks the document's policies from the first call
    // (M33.1), as an eager realm's does once its document is lent.
    if guarded {
        let shared = Rc::clone(&realm.shared);
        let _ = scope.in_realm(realm.realm, |scope| entry(scope, &shared, "guardCode", &[]));
    }
    let global = scope.get_global(&realm.shared.global);
    core.making.set(None);
    core.made.borrow_mut().insert(frame, realm);
    core.fit_heap();
    Ok(Some(global))
}

/// The function a global left by its frame's navigation forwards by
/// ([`Task::Navigated`]), as QuickJS-ng's backend makes it: given the
/// frame's number, its window as the realm whose run is under way sees it
/// now (that realm's `liveWindowFor`), or null with no run. It holds the
/// agent weakly, so that it outlives the realm whose global holds it.
fn current_window_native<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    core: std::rc::Weak<Core<H>>,
) -> JsResult<'s, Local<'s>> {
    scope.native_function("currentWindow", 1, move |scope, _, args| {
        let Some(core) = core.upgrade() else {
            return Ok(scope.null());
        };
        let Some(frame) = frame_number(scope, args.first()) else {
            return Ok(scope.null());
        };
        let entered = core
            .entry
            .get()
            .and_then(|entry| realm_of_frame(&core, entry));
        let entries = entered.and_then(|link| {
            link.entries
                .borrow()
                .as_ref()
                .map(|entries| scope.get_global(entries))
        });
        let Some(entries) = entries else {
            return Ok(scope.null());
        };
        let key = scope.key("liveWindowFor");
        let live = scope.get_property(entries, key)?;
        let undefined = scope.undefined();
        let frame = scope.number(f64::from(frame));
        scope.call(live, undefined, &[frame])
    })
}

/// A frame's number from a native's argument, if it is one.
fn frame_number(scope: &mut Scope<'_>, v: Option<&Local<'_>>) -> Option<u32> {
    let n = scope.as_number(*v?)?;
    (n >= 0.0 && n <= f64::from(u32::MAX) && n.fract() == 0.0).then_some(n as u32)
}

/// The frame natives (G90 phase 2), as QuickJS-ng's backend has them:
/// `frameWindow`, a frame of the agent reached as itself, its realm's
/// global; `entryFrame`, the frame of the realm whose run is under way
/// (-1 for none named); `nodeOfAgent`, whether a value is a node of
/// another realm of the agent; `parentFrameElement`, the element of the
/// parent frame's document that shows a child, as the parent's realm
/// wraps it; and `postAsEntry`, a `postMessage` posted as the entry
/// realm posts it. A frame with no realm yet is not made here (phase 3,
/// with MirelJS's reach): its window answers as another agent's.
fn frame_natives<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Rc<Shared<H>>,
) -> JsResult<'s, Vec<(&'static str, Local<'s>)>> {
    let own = Rc::clone(shared);
    let frame_window = scope.native_function("frameWindow", 1, move |scope, _, args| {
        let Some(frame) = frame_number(scope, args.first()) else {
            return Ok(scope.null());
        };
        if let Some(link) = realm_of_frame(&own.core, frame) {
            return Ok(scope.get_global(&link.global));
        }
        Ok(match reach_frame(scope, &own, frame)? {
            Some(global) => global,
            None => scope.null(),
        })
    })?;
    let own = Rc::clone(shared);
    let entry_frame = scope.native_function("entryFrame", 0, move |scope, _, _| {
        Ok(scope.number(own.core.entry.get().map_or(-1.0, f64::from)))
    })?;
    let own = Rc::clone(shared);
    let node_of_agent = scope.native_function("nodeOfAgent", 1, move |scope, _, args| {
        let Some(&value) = args.first().filter(|&&v| scope.is_object(v)) else {
            return Ok(scope.boolean(false));
        };
        let others: Vec<Rc<Shared<H>>> = own
            .core
            .links
            .borrow()
            .iter()
            .filter_map(std::rc::Weak::upgrade)
            .filter(|link| !Rc::ptr_eq(link, &own))
            .collect();
        for link in others {
            let global = scope.get_global(&link.global);
            let key = scope.key("Node");
            let node = scope.get_property(global, key)?;
            if !scope.is_object(node) {
                continue;
            }
            let key = scope.key("prototype");
            let prototype = scope.get_property(node, key)?;
            let mut at = scope.proto(value);
            for _ in 0..64 {
                let Some(above) = at else {
                    break;
                };
                if scope.same(above, prototype) {
                    return Ok(scope.boolean(true));
                }
                at = scope.proto(above);
            }
        }
        Ok(scope.boolean(false))
    })?;
    let own = Rc::clone(shared);
    let parent_frame_element =
        scope.native_function("parentFrameElement", 2, move |scope, _, args| {
            let parent =
                frame_number(scope, args.first()).and_then(|f| realm_of_frame(&own.core, f));
            let entries =
                parent.and_then(|link| link.entries.borrow().as_ref().map(|e| scope.get_global(e)));
            let Some(entries) = entries else {
                return Ok(scope.null());
            };
            let key = scope.key("frameElement");
            let element = scope.get_property(entries, key)?;
            let child = match args.get(1) {
                Some(&child) => child,
                None => scope.undefined(),
            };
            let undefined = scope.undefined();
            scope.call(element, undefined, &[child])
        })?;
    let own = Rc::clone(shared);
    let post_as_entry = scope.native_function("postAsEntry", 2, move |scope, _, args| {
        let entry = own
            .core
            .entry
            .get()
            .and_then(|f| realm_of_frame(&own.core, f));
        let entries =
            entry.and_then(|link| link.entries.borrow().as_ref().map(|e| scope.get_global(e)));
        if let Some(entries) = entries {
            let key = scope.key("postToFrame");
            let post = scope.get_property(entries, key)?;
            let (frame, data) = match (args.first(), args.get(1)) {
                (Some(&f), Some(&d)) => (f, d),
                _ => return Ok(scope.undefined()),
            };
            let undefined = scope.undefined();
            scope.call(post, undefined, &[frame, data])?;
        }
        Ok(scope.undefined())
    })?;
    Ok(vec![
        ("frameWindow", frame_window),
        ("entryFrame", entry_frame),
        ("nodeOfAgent", node_of_agent),
        ("parentFrameElement", parent_frame_element),
        ("postAsEntry", post_as_entry),
    ])
}

/// The inventory's other natives (J5.4c), as QuickJS-ng's backend has
/// them: `chunk`, a binding chunk's function, compiled when first asked
/// for; `cloneKind`, what a structured clone cannot tell of an object by
/// script (1 a function, 2 a proxy, 3 a promise, 4 an error, else 0);
/// `describe`, a thrown value's report as the console words it;
/// `reportError` and `reportRejection`, such a report given to the host;
/// and `evaluate`, a string run as a classic script naming a URL, what it
/// throws thrown on (a module's base URL for its `import()`s waits for
/// MirelJS's modules here).
fn other_natives<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    host: &Rc<RefCell<Option<H>>>,
    shared: &Rc<Shared<H>>,
) -> JsResult<'s, Vec<(&'static str, Local<'s>)>> {
    let chunk = scope.native_function("chunk", 1, |scope, _, args| {
        let name = args.first().and_then(|&a| scope.string_text(a));
        let Some(&(_, url, source)) = crate::bindings::CHUNKS
            .iter()
            .find(|&&(chunk, _, _)| Some(chunk) == name.as_deref())
        else {
            let e = scope.new_error(mireljs::ErrorKind::TypeError, "no such bindings")?;
            return Err(Thrown::Value(e));
        };
        native_made(scope, source, url)
    })?;
    let clone_kind = scope.native_function("cloneKind", 1, |scope, _, args| {
        let kind = match args.first() {
            Some(&v) if scope.is_proxy(v) => 2.0,
            Some(&v) if scope.is_function(v) => 1.0,
            Some(&v) if scope.is_promise(v) => 3.0,
            Some(&v) if scope.is_error(v) => 4.0,
            _ => 0.0,
        };
        Ok(scope.number(kind))
    })?;
    let made_by = Rc::clone(shared);
    let describe = scope.native_function("describe", 1, move |scope, _, args| {
        let value = match args.first() {
            Some(&v) => v,
            None => scope.undefined(),
        };
        let error = thrown_error(scope, Thrown::Value(value), "");
        let proto = scope.get_global(&made_by.array_proto);
        let report = scope.array(Some(proto)).map_err(|_| Thrown::Terminated)?;
        let parts = [
            scope
                .string(&error.message)
                .map_err(|_| Thrown::Terminated)?,
            scope.string(&error.url).map_err(|_| Thrown::Terminated)?,
            scope.number(f64::from(error.line)),
            scope.number(f64::from(error.column)),
        ];
        for (i, part) in parts.into_iter().enumerate() {
            let key = scope.key(&i.to_string());
            scope.set_property(report, key, part)?;
        }
        Ok(report)
    })?;
    let lent = Rc::clone(host);
    let report_error = scope.native_function("reportError", 4, move |scope, _, args| {
        let (message, url, line, column) = report_head(scope, args)?;
        if let Some(h) = lent.borrow_mut().as_mut() {
            h.report(ScriptError {
                kind: ErrorKind::Exception,
                message,
                url,
                line,
                column,
                stack: Vec::new(),
            });
        }
        Ok(scope.undefined())
    })?;
    let lent = Rc::clone(host);
    let report_rejection = scope.native_function("reportRejection", 5, move |scope, _, args| {
        let (message, url, line, column) = report_head(scope, args)?;
        let mut stack = Vec::new();
        if let Some(&frames) = args.get(4) {
            let key = scope.key("length");
            let length = scope.get_property(frames, key)?;
            let length = scope.as_number(length).unwrap_or(0.0).max(0.0) as usize;
            for i in 0..length {
                let key = scope.key(&i.to_string());
                let frame = scope.get_property(frames, key)?;
                let mut part = |i: usize| -> JsResult<'_, Local<'_>> {
                    let key = scope.key(&i.to_string());
                    scope.get_property(frame, key)
                };
                let (function, url, line, column) = (part(0)?, part(1)?, part(2)?, part(3)?);
                stack.push(crate::StackFrame {
                    function: scope.to_text(function)?,
                    url: scope.to_text(url)?,
                    line: scope.as_number(line).unwrap_or(0.0) as u32,
                    column: scope.as_number(column).unwrap_or(0.0) as u32,
                });
            }
        }
        if let Some(h) = lent.borrow_mut().as_mut() {
            h.report(ScriptError {
                kind: ErrorKind::Rejection,
                message,
                url,
                line,
                column,
                stack,
            });
        }
        Ok(scope.undefined())
    })?;
    let evaluate = scope.native_function("evaluate", 3, |scope, _, args| {
        let source = args.first().map(|&a| scope.to_text(a)).transpose()?;
        let url = args.get(1).map(|&a| scope.to_text(a)).transpose()?;
        made(scope, &source.unwrap_or_default(), &url.unwrap_or_default())
    })?;
    Ok(vec![
        ("chunk", chunk),
        ("cloneKind", clone_kind),
        ("describe", describe),
        ("reportError", report_error),
        ("reportRejection", report_rejection),
        ("evaluate", evaluate),
    ])
}

/// A report's message, URL, line and column, its first four arguments.
fn report_head<'s>(
    scope: &mut Scope<'s>,
    args: &[Local<'s>],
) -> JsResult<'s, (String, String, u32, u32)> {
    let text = |scope: &mut Scope<'s>, i: usize| -> JsResult<'s, String> {
        match args.get(i) {
            Some(&a) => scope.to_text(a),
            None => Ok(String::new()),
        }
    };
    let number = |scope: &mut Scope<'s>, i: usize| -> u32 {
        args.get(i).and_then(|&a| scope.as_number(a)).unwrap_or(0.0) as u32
    };
    Ok((
        text(scope, 0)?,
        text(scope, 1)?,
        number(scope, 2),
        number(scope, 3),
    ))
}

/// A native of the table of the DOM's natives: its arguments decoded as
/// the table says, the host asked, the work charged to the budget, and
/// the answer made a value.
/// `bytesStash(buffer, offset, length)` and `bytesDrop(...tokens)` (G255
/// step 7a) on MirelJS (J5.4m): a binding copies a buffer's bytes where
/// its spec copies them, under a token its native takes them by, once;
/// what is not taken goes when the method ends (`bytesDrop`) or at the
/// next checkpoint. No `unsafe`: MirelJS lends a buffer's bytes.
fn bytes_natives<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Rc<Shared<H>>,
) -> JsResult<'s, Vec<(&'static str, Local<'s>)>> {
    let own = Rc::clone(shared);
    let stash = scope.native_function("bytesStash", 3, move |scope, _, args| {
        let number = |i: usize| {
            args.get(i)
                .and_then(|&a| scope.as_number(a))
                .unwrap_or(f64::NAN)
        };
        let (offset, length) = (number(1), number(2));
        let buffer = match args.first() {
            Some(&buffer) => buffer,
            None => scope.undefined(),
        };
        let bytes = copy_range(scope, &own, buffer, offset, length)?;
        let token = own.held.borrow_mut().put(bytes);
        match token {
            Some(token) => Ok(scope.number(f64::from(token))),
            None => Err(error_of(
                scope,
                mireljs::ErrorKind::Error,
                "too many bytes held",
            )),
        }
    })?;
    let own = Rc::clone(shared);
    let drop = scope.native_function("bytesDrop", 0, move |scope, _, args| {
        let tokens: Vec<u32> = args
            .iter()
            .filter_map(|&a| scope.as_number(a).and_then(token_of))
            .collect();
        let mut held = own.held.borrow_mut();
        for token in tokens {
            held.take(token);
        }
        Ok(scope.undefined())
    })?;
    Ok(vec![("bytesStash", stash), ("bytesDrop", drop)])
}

/// An error of `kind` thrown with `message`.
fn error_of<'s>(scope: &mut Scope<'s>, kind: mireljs::ErrorKind, message: &str) -> Thrown<'s> {
    match scope.new_error(kind, message) {
        Ok(e) => Thrown::Value(e),
        Err(thrown) => thrown,
    }
}

/// The bytes `buffer` holds from `offset` for `length`, copied now, as
/// QuickJS-ng's backend copies them: `buffer` an ArrayBuffer, not
/// shared, by the realm's own `byteLength` getter (a TypeError
/// otherwise); a detached one holds none; a range past its length as it
/// is now refused (a RangeError), never cut short.
fn copy_range<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    buffer: Local<'s>,
    offset: f64,
    length: f64,
) -> JsResult<'s, Vec<u8>> {
    use mireljs::ErrorKind::{RangeError, TypeError};
    let byte_length = scope.get_global(&shared.byte_length);
    match scope.call(byte_length, buffer, &[]) {
        Ok(_) => {}
        Err(Thrown::Value(_)) => {
            return Err(error_of(scope, TypeError, "not an ArrayBuffer's bytes"));
        }
        Err(thrown) => return Err(thrown),
    }
    let detached = scope.get_global(&shared.detached);
    let detached = match scope.call(detached, buffer, &[]) {
        Ok(v) => scope.as_bool(v).unwrap_or(true),
        Err(Thrown::Value(_)) => true,
        Err(thrown) => return Err(thrown),
    };
    let (Some(offset), Some(length)) = (count_of(offset), count_of(length)) else {
        return Err(error_of(scope, RangeError, "not a range of bytes"));
    };
    if detached {
        return if offset == 0 && length == 0 {
            Ok(Vec::new())
        } else {
            Err(error_of(
                scope,
                RangeError,
                "a detached buffer has no bytes",
            ))
        };
    }
    let copied = scope
        .with_array_buffer_bytes(buffer, |bytes| {
            offset
                .checked_add(length)
                .filter(|end| *end <= bytes.len())
                .map(|end| bytes[offset..end].to_vec())
        })
        .flatten();
    copied.ok_or_else(|| error_of(scope, RangeError, "a range past the buffer's bytes"))
}

/// Lets go of the bytes every realm of the agent copied and no native
/// took (G255 step 7a): at a microtask checkpoint, so that nothing copied
/// outlives the run of script that copied it.
fn clear_held<H: ScriptingHost>(core: &Core<H>) {
    for link in core.links.borrow().iter() {
        if let Some(shared) = link.upgrade() {
            shared.held.borrow_mut().clear();
        }
    }
}

/// The run's budget as WebAssembly's store charges it (J5.6c): the
/// agent's interrupt checks left to the run under way, counted down, as
/// [`charge`] counts the host's work.
struct MirelBudget<H: ScriptingHost> {
    core: std::rc::Weak<Core<H>>,
}

impl<H: ScriptingHost> RunBudget for MirelBudget<H> {
    fn left(&self) -> u32 {
        self.core.upgrade().map_or(0, |core| {
            if core.out_of_budget.get() {
                0
            } else {
                core.checks.get()
            }
        })
    }

    fn charge(&self, units: u64) {
        if let Some(core) = self.core.upgrade() {
            charge(&core, units);
        }
    }

    fn spend(&self) {
        if let Some(core) = self.core.upgrade() {
            core.checks.set(0);
            core.out_of_budget.set(true);
        }
    }
}

/// A memory's bytes as its `buffer` reads them: in place, lent by the
/// realm's WebAssembly (J5.6a's external store), the realm held weakly.
struct MemoryStore {
    bridge: std::rc::Weak<WasmBridge>,
    key: u32,
}

impl mireljs::ExternalStore for MemoryStore {
    fn lend(&self, f: &mut dyn FnMut(&mut [u8])) {
        if let Some(bridge) = self.bridge.upgrade() {
            crate::wasm::lend_memory(&bridge, self.key, f);
        }
    }
}

/// `v` as WebAssembly's natives read an argument: an array's values one
/// level down while `is_array` is given, a BigInt of more than 64 bits
/// undefined.
fn wasm_raw<'s>(
    scope: &mut Scope<'s>,
    v: Local<'s>,
    is_array: Option<Local<'s>>,
) -> JsResult<'s, Raw> {
    if let Some(n) = scope.as_number(v) {
        return Ok(Raw::Number(n));
    }
    if let Some(text) = scope.string_text(v) {
        return Ok(Raw::Str(text));
    }
    if scope.is_null(v) {
        return Ok(Raw::Null);
    }
    if let Some(b) = scope.as_bool(v) {
        return Ok(Raw::Bool(b));
    }
    if scope.is_bigint(v) {
        return Ok(scope.bigint_to_i64(v).map_or(Raw::Undefined, Raw::BigInt));
    }
    let Some(is_array) = is_array.filter(|_| scope.is_object(v)) else {
        return Ok(Raw::Undefined);
    };
    let undefined = scope.undefined();
    let array = scope.call(is_array, undefined, &[v])?;
    if scope.as_bool(array) != Some(true) {
        return Ok(Raw::Undefined);
    }
    let key = scope.key("length");
    let length = scope.get_property(v, key)?;
    let length = scope.as_number(length).unwrap_or(0.0).clamp(0.0, 1e7) as usize;
    let mut values = Vec::with_capacity(length.min(4096));
    for i in 0..length {
        let key = scope.key(&i.to_string());
        let value = scope.get_property(v, key)?;
        values.push(wasm_raw(scope, value, None)?);
    }
    Ok(Raw::List(values))
}

/// WebAssembly's answer as a value of MirelJS's.
fn wasm_value<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    raw: Raw,
) -> JsResult<'s, Local<'s>> {
    let oom = |_| Thrown::Terminated;
    Ok(match raw {
        Raw::Undefined => scope.undefined(),
        Raw::Null => scope.null(),
        Raw::Bool(b) => scope.boolean(b),
        Raw::Number(n) | Raw::Float(n) => scope.number(n),
        Raw::BigInt(n) => scope.bigint_from_i64(n).map_err(oom)?,
        Raw::Str(text) => scope.string(&text).map_err(oom)?,
        Raw::List(values) => {
            let proto = scope.get_global(&shared.array_proto);
            let array = scope.array(Some(proto)).map_err(oom)?;
            for (i, value) in values.into_iter().enumerate() {
                let value = wasm_value(scope, shared, value)?;
                let key = scope.key(&i.to_string());
                scope.set_property(array, key, value)?;
            }
            array
        }
        Raw::Bytes(bytes) => scope.array_buffer_from(bytes)?,
    })
}

/// What a WebAssembly native throws for the core's refusal.
fn wasm_thrown<'s>(scope: &mut Scope<'s>, error: WasmError) -> Thrown<'s> {
    let (kind, message) = match error {
        WasmError::Type(message) => (mireljs::ErrorKind::TypeError, message),
        WasmError::Range(message) => (mireljs::ErrorKind::RangeError, message),
        // QuickJS-ng's InternalError, which MirelJS has not.
        WasmError::Internal(message) => (mireljs::ErrorKind::Error, message),
    };
    match scope.new_error(kind, &message) {
        Ok(e) => Thrown::Value(e),
        Err(thrown) => thrown,
    }
}

/// A native of WebAssembly's engine-neutral table: its answer to `args`.
fn wasm_native<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    bridge: &WasmBridge,
    native: WasmNative,
    args: &[Local<'s>],
) -> JsResult<'s, Local<'s>> {
    let is_array = scope.get_global(&shared.is_array);
    let mut raw = Vec::with_capacity(args.len());
    for &arg in args {
        raw.push(wasm_raw(scope, arg, Some(is_array))?);
    }
    let answer = native(bridge, &raw);
    // A module that spent the run's budget ends the run here, as its
    // interrupt would at its next check, before the bindings could throw
    // and catch what the store answered.
    if shared.core.out_of_budget.get() {
        return Err(Thrown::Terminated);
    }
    match answer {
        Ok(answer) => wasm_value(scope, shared, answer),
        Err(error) => Err(wasm_thrown(scope, error)),
    }
}

/// WebAssembly's natives (M29) on MirelJS (J5.6c): the engine-neutral
/// table's, over a store made at the realm's first module and charged to
/// the agent's budget; `wasmModuleLimit`; and the memories' buffers,
/// which MirelJS makes over each memory's own bytes, lent in place (no
/// mirror, so `wasmSyncIn` has nothing to do), detached when the memory
/// grows.
fn wasm_natives<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Rc<Shared<H>>,
) -> JsResult<'s, Vec<(&'static str, Local<'s>)>> {
    let budget: Rc<dyn RunBudget> = Rc::new(MirelBudget {
        core: Rc::downgrade(&shared.core),
    });
    let bridge = Rc::new(WasmBridge::new(budget));
    let mut out = Vec::new();
    for &(name, native) in WASM_NATIVES {
        let (own, bridge) = (Rc::clone(shared), Rc::clone(&bridge));
        let f = scope.native_function(name, 0, move |scope, _, args| {
            wasm_native(scope, &own, &bridge, native, args)
        })?;
        out.push((name, f));
    }
    out.push((
        "wasmModuleLimit",
        scope.number(crate::wasm::MAX_WASM_MODULE_BYTES as f64),
    ));
    let lent = Rc::clone(&bridge);
    let buffer = scope.native_function("wasmMemoryBuffer", 1, move |scope, _, args| {
        let handle = args
            .first()
            .and_then(|&a| scope.as_number(a))
            .unwrap_or(f64::NAN);
        let len = match crate::wasm::with(&lent, |wasm| wasm.memory_lent(handle)) {
            Ok(len) => len,
            Err(error) => return Err(wasm_thrown(scope, error)),
        };
        let store: Rc<dyn mireljs::ExternalStore> = Rc::new(MemoryStore {
            bridge: Rc::downgrade(&lent),
            key: handle as u32,
        });
        scope.array_buffer_external(store, len)
    })?;
    out.push(("wasmMemoryBuffer", buffer));
    let sync_in = scope.native_function("wasmSyncIn", 2, |scope, _, _| Ok(scope.undefined()))?;
    out.push(("wasmSyncIn", sync_in));
    let detach = scope.native_function("wasmDetach", 1, |scope, _, args| {
        if let Some(&buffer) = args.first()
            && !scope.detach_external_array_buffer(buffer)
        {
            scope.detach_array_buffer(buffer);
        }
        Ok(scope.undefined())
    })?;
    out.push(("wasmDetach", detach));
    Ok(out)
}

/// An `Intl` native of the engine-neutral table: its answer to `args`,
/// or the `RangeError` or `TypeError` it throws.
fn intl_native<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    native: IntlNative,
    cache: &RefCell<crate::intl::Cache>,
    args: &[Local<'s>],
) -> JsResult<'s, Local<'s>> {
    let is_array = scope.get_global(&shared.is_array);
    let read = MirelArgs::read(scope, args, is_array, None)?;
    let answer = native(&Args::new(&read), &mut cache.borrow_mut());
    match answer {
        Ok(answer) => answer_value(scope, shared, answer),
        Err(IntlError::Arg(error)) => Err(arg_thrown(scope, error)),
        Err(IntlError::Range(message)) => {
            match scope.new_error(mireljs::ErrorKind::RangeError, &message) {
                Ok(e) => Err(Thrown::Value(e)),
                Err(thrown) => Err(thrown),
            }
        }
    }
}

fn dom_native<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    name: &str,
    decode: Decode,
    args: &[Local<'s>],
) -> JsResult<'s, Local<'s>> {
    if shared.core.out_of_budget.get() {
        return Err(Thrown::Terminated);
    }
    let is_array = scope.get_global(&shared.is_array);
    let read = MirelArgs::read(scope, args, is_array, Some(&shared.held))?;
    let call = match decode(&Args::new(&read)) {
        Ok(call) => call,
        Err(error) => return Err(arg_thrown(scope, error)),
    };
    if shared.host.borrow().is_none() {
        // No document lent: a call that needs none is answered all the
        // same.
        return match H::pure(&call) {
            Some(Ok(answer)) => answer_value(scope, shared, answer),
            Some(Err(error)) => Err(dom_thrown(scope, &error)),
            None => Err(not_yet_thrown(
                scope,
                &format!("{name} with no document lent"),
            )),
        };
    }
    let (answer, work, mutated, reacted) = {
        let mut slot = shared.host.borrow_mut();
        let Some(host) = slot.as_mut() else {
            return Ok(scope.undefined());
        };
        let answer = host.dom(call);
        (
            answer,
            host.take_work(),
            host.take_mutation_wake(),
            host.take_reaction_wake(),
        )
    };
    charge(&shared.core, work);
    sync_named(scope, shared)?;
    if mutated {
        entry(scope, shared, "mutationsQueued", &[])?;
    }
    if reacted {
        reactions(scope, shared, true)?;
    }
    let answer = match answer {
        Ok(answer) => answer,
        Err(error) => {
            if reacted {
                reactions(scope, shared, false)?;
            }
            return Err(dom_thrown(scope, &error));
        }
    };
    // What `document.write()`'s implicit open erased (HTML 8.4.2.1): the
    // window's listeners and those of the nodes it took out.
    let answer = match (name, answer) {
        ("write", Answer::Nodes(erased)) if !erased.is_empty() => {
            let proto = scope.get_global(&shared.array_proto);
            let numbers: Vec<f64> = erased.iter().map(|n| n.0 as f64).collect();
            let handles = number_array(scope, proto, &numbers)?;
            entry(scope, shared, "eraseOpened", &[handles])?;
            Answer::Nodes(Vec::new())
        }
        (_, answer) => answer,
    };
    if RUN_SCRIPTS.contains(&name) {
        run_nested(scope, shared)?;
    }
    if reacted {
        reactions(scope, shared, false)?;
    }
    answer_value(scope, shared, answer)
}

/// Gives the bindings the window's named properties that came or went
/// (gap batch A, D44), if any did: `namedSync(reset, [name, came, ...])`.
fn sync_named<'s, H: ScriptingHost>(scope: &mut Scope<'s>, shared: &Shared<H>) -> JsResult<'s, ()> {
    if shared.entries.borrow().is_none() {
        return Ok(());
    }
    let changes = shared
        .host
        .borrow_mut()
        .as_mut()
        .and_then(|host| host.take_named_changes());
    let Some((reset, changes)) = changes else {
        return Ok(());
    };
    let proto = scope.get_global(&shared.array_proto);
    let list = scope.array(Some(proto)).map_err(|_| Thrown::Terminated)?;
    for (i, (name, came)) in changes.iter().enumerate() {
        let (n, c) = (
            scope.string(name).map_err(|_| Thrown::Terminated)?,
            scope.boolean(*came),
        );
        let key = scope.key(&(2 * i).to_string());
        scope.set_property(list, key, n)?;
        let key = scope.key(&(2 * i + 1).to_string());
        scope.set_property(list, key, c)?;
    }
    let reset = scope.boolean(reset);
    entry(scope, shared, "namedSync", &[reset, list])
}

/// The custom element reactions a call queued (D70): taken into an
/// element queue of their own (`start`), or that queue run.
fn reactions<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    start: bool,
) -> JsResult<'s, ()> {
    let start = scope.boolean(start);
    entry(scope, shared, "reactionsQueued", &[start])
}

/// Runs the scripts the host has ready to run now, each nested in the
/// running script (HTML: before the call that made it ready returns),
/// its errors the page's, reported as a script's are (M26); the custom
/// elements a write's parse constructs and the reactions it queued
/// between them. A run past its budget is stopped whole.
fn run_nested<'s, H: ScriptingHost>(scope: &mut Scope<'s>, shared: &Shared<H>) -> JsResult<'s, ()> {
    loop {
        let script = shared
            .host
            .borrow_mut()
            .as_mut()
            .and_then(|host| host.take_script());
        let Some(script) = script else {
            let (construct, reacted) = shared
                .host
                .borrow_mut()
                .as_mut()
                .map_or((None, false), |host| {
                    (host.take_construct(), host.take_reaction_wake())
                });
            if let Some((name, is)) = construct {
                let name = scope.string(&name).map_err(|_| Thrown::Terminated)?;
                let is = match is {
                    Some(is) => scope.string(&is).map_err(|_| Thrown::Terminated)?,
                    None => scope.undefined(),
                };
                entry(scope, shared, "constructNested", &[name, is])?;
                continue;
            }
            if reacted {
                reactions(scope, shared, true)?;
                reactions(scope, shared, false)?;
                continue;
            }
            return Ok(());
        };
        let source = padded(&script.source, script.line);
        let error = match scope.run_classic(&source, &script.url) {
            mireljs::Classic::Value(_) => None,
            // A script stopped by the budget stops the one it is nested in.
            mireljs::Classic::Terminated => {
                if let Some(host) = shared.host.borrow_mut().as_mut() {
                    host.script_ran();
                }
                return Err(Thrown::Terminated);
            }
            mireljs::Classic::Threw(e) => {
                let error = placed(scope, e, &script.url);
                Some(report(scope, shared, e, error, false))
            }
            mireljs::Classic::Unparsed {
                error,
                line,
                column,
            } => {
                let reported = unparsed_error(scope, error, &script.url, line, column);
                Some(report(scope, shared, error, reported, false))
            }
        };
        if let Some(host) = shared.host.borrow_mut().as_mut() {
            if let Some(error) = error {
                host.report(error);
            }
            host.script_ran();
        }
    }
}

/// A script's source, its first line where its document has it.
fn padded(source: &str, line: u32) -> std::borrow::Cow<'_, str> {
    if line > 1 {
        std::borrow::Cow::Owned(format!("{}{}", "\n".repeat(line as usize - 1), source))
    } else {
        std::borrow::Cow::Borrowed(source)
    }
}

/// A source's syntax error as the host reports it: where it is.
fn unparsed_error<'s>(
    scope: &mut Scope<'s>,
    error: Local<'s>,
    url: &str,
    line: u32,
    column: u32,
) -> ScriptError {
    let mut reported = thrown_error(scope, Thrown::Value(error), url);
    reported.url = url.to_owned();
    reported.line = line;
    reported.column = column;
    reported
}

/// Reports a script's uncaught exception as HTML section 8.1.4.6 does
/// (M26): an `error` event at the window, which the bindings fire; the
/// error the host gives the console unless a listener canceled it, which
/// is [`ErrorKind::Handled`] then. A run its budget stopped fires nothing.
fn report<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    value: Local<'s>,
    mut error: ScriptError,
    muted: bool,
) -> ScriptError {
    if shared.core.out_of_budget.get() || error.kind != ErrorKind::Exception {
        return error;
    }
    let entries = match shared.entries.borrow().as_ref() {
        Some(entries) => scope.get_global(entries),
        None => return error,
    };
    let canceled = (|| -> JsResult<'s, bool> {
        let key = scope.key("report");
        let f = scope.get_property(entries, key)?;
        let args = [
            value,
            scope
                .string(&error.message)
                .map_err(|_| Thrown::Terminated)?,
            scope.string(&error.url).map_err(|_| Thrown::Terminated)?,
            scope.number(f64::from(error.line)),
            scope.number(f64::from(error.column)),
            scope.boolean(muted),
        ];
        let undefined = scope.undefined();
        let canceled = scope.call(f, undefined, &args)?;
        Ok(scope.as_bool(canceled) == Some(true))
    })();
    if let Ok(true) = canceled {
        error.kind = ErrorKind::Handled;
    }
    if muted && error.kind == ErrorKind::Exception {
        error.message = "Script error.".to_owned();
        error.url.clear();
        error.line = 0;
        error.column = 0;
        error.stack.clear();
    }
    error
}

/// A fetch's answer as the bindings' `fetched` takes it (M27.1), as
/// QuickJS-ng's backend makes it: its type, URL list, status, status
/// text, fields as names and values one after the other, and body, a
/// buffer or `null`.
fn fetch_answer<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    answer: &crate::FetchAnswer,
) -> JsResult<'s, Local<'s>> {
    let oom = |_| Thrown::Terminated;
    let (objects, arrays) = (
        scope.get_global(&shared.object_proto),
        scope.get_global(&shared.array_proto),
    );
    let object = scope.object(Some(objects)).map_err(oom)?;
    let urls = scope.array(Some(arrays)).map_err(oom)?;
    for (i, url) in answer.url_list.iter().enumerate() {
        let v = scope.string(url).map_err(oom)?;
        let key = scope.key(&i.to_string());
        scope.set_property(urls, key, v)?;
    }
    let headers = scope.array(Some(arrays)).map_err(oom)?;
    for (i, (name, value)) in answer.headers.iter().enumerate() {
        for (at, text) in [(2 * i, name), (2 * i + 1, value)] {
            let v = scope.string(text).map_err(oom)?;
            let key = scope.key(&at.to_string());
            scope.set_property(headers, key, v)?;
        }
    }
    let body = match &answer.body {
        Some(body) => scope.array_buffer_from(body.clone())?,
        None => scope.null(),
    };
    let members = [
        ("type", scope.string(answer.response_type).map_err(oom)?),
        ("urlList", urls),
        ("status", scope.number(f64::from(answer.status))),
        (
            "statusText",
            scope.string(&answer.status_text).map_err(oom)?,
        ),
        ("headers", headers),
        ("body", body),
    ];
    for (name, v) in members {
        let key = scope.key(name);
        scope.set_property(object, key, v)?;
    }
    Ok(object)
}

/// Calls the bindings' entry point `name`, if they gave one.
fn entry<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    name: &str,
    args: &[Local<'s>],
) -> JsResult<'s, ()> {
    let entries = match shared.entries.borrow().as_ref() {
        Some(entries) => scope.get_global(entries),
        None => return Ok(()),
    };
    let key = scope.key(name);
    let f = scope.get_property(entries, key)?;
    if scope.is_function(f) {
        let undefined = scope.undefined();
        scope.call(f, undefined, args)?;
    }
    Ok(())
}

/// Charges the work the host reports to the run's budget, as QuickJS-ng's
/// backend does: a step of [`Limits::steps`] (an interrupt check's worth,
/// about 10,000 operations) for every [`crate::WORK_PER_STEP`] units; the
/// run stops when none is left.
fn charge<H: ScriptingHost>(core: &Core<H>, work: u64) {
    let work = core.work.get().saturating_add(work);
    let steps = work / crate::WORK_PER_STEP;
    core.work.set(work % crate::WORK_PER_STEP);
    let left = u64::from(core.checks.get());
    if steps >= left && steps > 0 {
        core.checks.set(0);
        core.out_of_budget.set(true);
    } else {
        core.checks.set(u32::try_from(left - steps).unwrap_or(0));
    }
}

/// `consoleMessage(level, kind, previews, stack, args, first)`: a console
/// call's record for the host, its text the arguments from `first` as the
/// Console Standard's Formatter writes them ([`console_text`]).
fn console_message<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    args: &[Local<'s>],
) -> JsResult<'s, Local<'s>> {
    if args.len() < 6 {
        return Ok(scope.undefined());
    }
    let level = match scope.as_number(args[0]).map(|n| n as i64) {
        Some(1) => ConsoleLevel::Info,
        Some(2) => ConsoleLevel::Warn,
        Some(3) => ConsoleLevel::Error,
        Some(4) => ConsoleLevel::Debug,
        _ => ConsoleLevel::Log,
    };
    let kind = match scope.string_text(args[1]).as_deref() {
        Some("dir") => ConsoleKind::Dir,
        Some("table") => ConsoleKind::Table,
        Some("trace") => ConsoleKind::Trace,
        Some("group") => ConsoleKind::Group,
        Some("groupCollapsed") => ConsoleKind::GroupCollapsed,
        Some("groupEnd") => ConsoleKind::GroupEnd,
        Some("clear") => ConsoleKind::Clear,
        _ => ConsoleKind::Log,
    };
    let previews = scope.string_text(args[2]).unwrap_or_default();
    let stack = crate::stack_parse::parse_stack(&scope.string_text(args[3]).unwrap_or_default());
    let first = scope.as_number(args[5]).unwrap_or(0.0).max(0.0) as usize;
    let key = scope.key("length");
    let length = scope.get_property(args[4], key)?;
    let length = scope.as_number(length).unwrap_or(0.0).max(0.0) as usize;
    let mut logged = Vec::new();
    for i in first..length {
        let key = scope.key(&i.to_string());
        logged.push(scope.get_property(args[4], key)?);
    }
    let text = match console_text(scope, shared, &logged) {
        Some(text) => text,
        // A log of nothing logs nothing (Logger, step 1).
        None if matches!(
            kind,
            ConsoleKind::Log | ConsoleKind::Dir | ConsoleKind::Table | ConsoleKind::Trace
        ) =>
        {
            return Ok(scope.undefined());
        }
        None => String::new(),
    };
    if let Some(h) = shared.host.borrow_mut().as_mut() {
        h.console_record(ConsoleRecord {
            level,
            kind,
            text,
            previews,
            stack,
        });
    }
    Ok(scope.undefined())
}

/// The text of a console call with `args` (the Console Standard's
/// Formatter, as QuickJS-ng's backend has it, quickjs/console.rs), or
/// `None` when there are none. A first argument that is a string with
/// further arguments is a format: each `%s`, `%d`, `%i`, `%f`, `%o`, `%O`
/// or `%c` takes the next argument (`%c`'s styles are dropped) and `%%`
/// is a percent sign; the arguments left over follow, a space apart.
fn console_text<H: ScriptingHost>(
    scope: &mut Scope<'_>,
    shared: &Shared<H>,
    args: &[Local<'_>],
) -> Option<String> {
    let (&first, rest) = args.split_first()?;
    let Some(target) = scope.string_text(first).filter(|_| !rest.is_empty()) else {
        let printed: Vec<String> = args
            .iter()
            .map(|&arg| console_describe(scope, shared, arg))
            .collect();
        return Some(printed.join(" "));
    };
    let mut out = String::with_capacity(target.len());
    let mut next = rest.iter();
    let mut chars = target.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let Some(&spec) = chars.peek() else {
            out.push('%');
            break;
        };
        if spec == '%' {
            chars.next();
            out.push('%');
            continue;
        }
        if !matches!(spec, 's' | 'd' | 'i' | 'f' | 'o' | 'O' | 'c') {
            out.push('%');
            continue;
        }
        let Some(&arg) = next.next() else {
            out.push('%');
            continue;
        };
        chars.next();
        match spec {
            's' | 'o' | 'O' => out.push_str(&console_describe(scope, shared, arg)),
            'd' | 'i' | 'f' => {
                let parse = if spec == 'f' {
                    crate::console_parse::parse_float
                } else {
                    crate::console_parse::parse_int
                };
                // A symbol's text, `Symbol(...)`, parses to NaN, as its
                // number is on QuickJS-ng's backend.
                let n = parse(&console_describe(scope, shared, arg));
                let n = scope.number(n);
                out.push_str(&console_describe(scope, shared, n));
            }
            _ => {}
        }
    }
    for &arg in next {
        out.push(' ');
        out.push_str(&console_describe(scope, shared, arg));
    }
    Some(out)
}

/// `value` as the console writes it: `String(value)` by the realm's own
/// `String` (a symbol as `Symbol(description)`), and a value whose
/// conversion throws as `[object]`.
fn console_describe<H: ScriptingHost>(
    scope: &mut Scope<'_>,
    shared: &Shared<H>,
    value: Local<'_>,
) -> String {
    if let Some(text) = scope.string_text(value) {
        return text;
    }
    let string = scope.get_global(&shared.string_fn);
    let undefined = scope.undefined();
    match scope.call(string, undefined, &[value]) {
        Ok(text) => scope.string_text(text).unwrap_or_default(),
        Err(_) => "[object]".to_owned(),
    }
}

impl<H: ScriptingHost> Realm<H> for MirelJsRealm<H> {
    fn run(&mut self, script: &Script<'_>, host: &mut H) -> Result<Completion, ScriptError> {
        if let Some(death) = self.dead() {
            return Err(dead(death));
        }
        // Its first line where the document has it, as QuickJS's backend
        // pads an inline script; its jobs left to the checkpoint that
        // follows; its uncaught error reported through the bindings, an
        // `error` event at the window (M26).
        let source = padded(script.source, script.line);
        let (shared, muted) = (Rc::clone(&self.shared), script.muted);
        if !script.base.is_empty() {
            shared
                .modules
                .bases
                .borrow_mut()
                .insert(script.url.to_owned(), script.base.to_owned());
        }
        *shared.modules.current.borrow_mut() = script.url.to_owned();
        let budget = Rc::clone(&self.core.out_of_budget);
        self.with_host(
            host,
            |scope, url| match scope.run_classic(&source, url) {
                mireljs::Classic::Value(v) => {
                    let undefined = scope.undefined();
                    Ok(match scope.string_text(v) {
                        Some(s) => Completion::String(s),
                        None if scope.same(v, undefined) => Completion::Undefined,
                        None => Completion::Other,
                    })
                }
                mireljs::Classic::Threw(e) => {
                    let error = placed(scope, e, url);
                    Err(report(scope, &shared, e, error, muted))
                }
                mireljs::Classic::Unparsed {
                    error,
                    line,
                    column,
                } => {
                    let reported = unparsed_error(scope, error, url, line, column);
                    Err(report(scope, &shared, error, reported, muted))
                }
                mireljs::Classic::Terminated => Err(stopped(budget.get(), url)),
            },
            script.url,
        )
    }

    fn module_requests(
        &mut self,
        url: &str,
        source: &str,
    ) -> Result<Vec<ModuleRequest>, ScriptError> {
        if let Some(death) = self.dead() {
            return Err(dead(death));
        }
        // Compiled now and kept, as the module named `url`: its graph's
        // run takes it as it is.
        let shared = Rc::clone(&self.shared);
        let mut host = H::default();
        self.with_host(
            &mut host,
            |scope, url| {
                let module = match module_compiled(scope, &shared, url, source) {
                    Ok(module) => module,
                    Err(thrown) => return Err(thrown_error(scope, thrown, url)),
                };
                let requests = scope.module_requests(module);
                Ok(requests
                    .into_iter()
                    .map(|request| ModuleRequest {
                        kind: kind_of(&request.attributes),
                        specifier: request.specifier,
                    })
                    .collect())
            },
            url,
        )
    }

    fn run_module(&mut self, script: &ModuleScript<'_>, host: &mut H) -> Result<(), ScriptError> {
        if let Some(death) = self.dead() {
            return Err(dead(death));
        }
        let shared = Rc::clone(&self.shared);
        for module in script.modules {
            if !shared.modules.compiled.borrow().contains_key(&module.url) {
                shared.modules.given.borrow_mut().insert(
                    module.url.clone(),
                    (module.base.clone(), module.text.clone()),
                );
            }
        }
        let budget = Rc::clone(&self.core.out_of_budget);
        self.with_host(
            host,
            |scope, url| {
                let ran = (|| -> JsResult<'_, Local<'_>> {
                    let root = match script.inline {
                        // An inline one, named apart, its first line where
                        // the document has it, its base the document's.
                        Some((text, line)) => {
                            let n = shared.modules.inline.get().wrapping_add(1);
                            shared.modules.inline.set(n);
                            let name = format!("{url}{}{n}", crate::MODULE_MARK);
                            let module = scope.compile_module(&padded(text, line), url)?;
                            let kept = Rc::new(scope.global(module));
                            shared.modules.compiled.borrow_mut().insert(name, kept);
                            module
                        }
                        None => {
                            if let Some(given) = script.modules.iter().find(|m| m.url == url) {
                                shared
                                    .modules
                                    .bases
                                    .borrow_mut()
                                    .insert(url.to_owned(), given.base.clone());
                            }
                            module_named(scope, &shared, url)?
                        }
                    };
                    link(scope, &shared, root)?;
                    scope.evaluate_module(root)
                })();
                match ran {
                    Ok(promise) => {
                        // Its evaluation's rejection, at once or after a
                        // top-level await, reported by the bindings.
                        entry(scope, &shared, "moduleEvaluated", &[promise])
                            .map_err(|thrown| thrown_error(scope, thrown, url))
                    }
                    Err(Thrown::Terminated) => Err(stopped(budget.get(), url)),
                    Err(Thrown::Value(e)) => {
                        let error = thrown_error(scope, Thrown::Value(e), url);
                        Err(report(scope, &shared, e, error, false))
                    }
                }
            },
            script.url,
        )
    }

    fn enter(&mut self, task: &Task, host: &mut H) -> Result<bool, ScriptError> {
        if let Some(death) = self.dead() {
            return Err(dead(death));
        }
        // A graph the engine fetched for an `import()` (D61): its modules
        // given, its import settled.
        if let Task::Imported {
            id,
            url,
            modules,
            error,
        } = task
        {
            for module in modules {
                if !self
                    .shared
                    .modules
                    .compiled
                    .borrow()
                    .contains_key(&module.url)
                {
                    self.shared.modules.given.borrow_mut().insert(
                        module.url.clone(),
                        (module.base.clone(), module.text.clone()),
                    );
                }
            }
            let (shared, budget) = (Rc::clone(&self.shared), Rc::clone(&self.core.out_of_budget));
            return self.with_host(
                host,
                |scope, at| {
                    imported(scope, &shared, *id, url, error.as_deref())
                        .map(|()| false)
                        .map_err(|thrown| match thrown {
                            Thrown::Terminated => stopped(budget.get(), at),
                            thrown => thrown_error(scope, thrown, at),
                        })
                },
                "",
            );
        }
        // A fetch's answer: `fetched(id, answer)`, called as QuickJS-ng's
        // backend calls it, not stepped.
        if let Task::Fetched { id, answer } = task {
            let (shared, budget) = (Rc::clone(&self.shared), Rc::clone(&self.core.out_of_budget));
            return self.with_host(
                host,
                |scope, url| {
                    let called = (|| -> JsResult<'_, ()> {
                        let answer = match answer {
                            Some(answer) => fetch_answer(scope, &shared, answer)?,
                            None => scope.null(),
                        };
                        let id = scope.number(f64::from(*id));
                        entry(scope, &shared, "fetched", &[id, answer])
                    })();
                    called.map(|()| false).map_err(|thrown| match thrown {
                        Thrown::Terminated => stopped(budget.get(), url),
                        thrown => thrown_error(scope, thrown, url),
                    })
                },
                "",
            );
        }
        // A navigation that left this realm's global (G90): the bindings'
        // `navigated(current, blank)`, `current` the function the global
        // forwards by, which a dropped realm's global outlives.
        if let Task::Navigated(blank) = task {
            let (shared, budget) = (Rc::clone(&self.shared), Rc::clone(&self.core.out_of_budget));
            let core = Rc::downgrade(&self.core);
            let blank = *blank;
            return self.with_host(
                host,
                |scope, url| {
                    let ran = (|| -> JsResult<'_, bool> {
                        let entries = match shared.entries.borrow().as_ref() {
                            Some(entries) => scope.get_global(entries),
                            None => return Ok(false),
                        };
                        let current = current_window_native(scope, core)?;
                        let blank = scope.boolean(blank);
                        // A plain call: `navigated` is no generator (QuickJS-ng's
                        // backend steps it, and its resume throws after it ran).
                        let key = scope.key("navigated");
                        let navigated = scope.get_property(entries, key)?;
                        let undefined = scope.undefined();
                        scope.call(navigated, undefined, &[current, blank])?;
                        Ok(false)
                    })();
                    ran.map_err(|thrown| match thrown {
                        Thrown::Terminated => stopped(budget.get(), url),
                        thrown => thrown_error(scope, thrown, url),
                    })
                },
                "",
            );
        }
        // The task's entry point, as the engine-neutral table has it
        // (J5.4d); a module graph given came above.
        let Some(call) = crate::tasks::task_call(task) else {
            return Err(not_yet("this task", ""));
        };
        let (shared, budget) = (Rc::clone(&self.shared), Rc::clone(&self.core.out_of_budget));
        self.with_host(
            host,
            |scope, url| {
                run_task(scope, &shared, &call).map_err(|thrown| match thrown {
                    Thrown::Terminated => stopped(budget.get(), url),
                    thrown => thrown_error(scope, thrown, url),
                })
            },
            "",
        )
    }

    fn checkpoint(&mut self, host: &mut H) -> Vec<ScriptError> {
        // MirelJS's runs drain their jobs as they end (J5.2 hands them
        // to this checkpoint); the bytes copied and not taken go before
        // and after.
        clear_held(&self.core);
        let _ = self.with_host(host, |scope, _| scope.run_jobs().is_ok(), "");
        clear_held(&self.core);
        Vec::new()
    }

    fn lend(&mut self, host: H) {
        *self.host.borrow_mut() = Some(host);
    }

    fn reclaim(&mut self) -> Option<H> {
        self.host.borrow_mut().take()
    }

    fn is_lent(&self) -> bool {
        self.host.borrow().is_some()
    }

    fn set_frame(&mut self, frame: u32) {
        self.own_frame = Some(frame);
    }

    fn name_frame(&mut self, frame: Option<u32>) {
        // One realm of the agent is a frame's at a time: the realm of the
        // document it showed before is no longer reached as its window.
        if frame.is_some() {
            for link in self.core.links.borrow().iter() {
                if let Some(link) = link.upgrade()
                    && link.frame.get() == frame
                {
                    link.frame.set(None);
                }
            }
        }
        self.shared.frame.set(frame);
    }

    fn heap(&self) -> usize {
        self.core.agent.borrow().heap_stats().bytes
    }

    fn collect(&mut self) {
        self.core.agent.borrow_mut().collect();
    }

    fn dead(&self) -> Option<Death> {
        self.core.dead.get()
    }
}

/// Runs a task's call as QuickJS-ng's backend does (M26): the entry point
/// makes a generator, which `resume` steps until it ends, the jobs its
/// steps queued run between them; what it ends with, for a dispatch,
/// whether the event was canceled.
fn run_task<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    call: &crate::tasks::TaskCall<'_>,
) -> JsResult<'s, bool> {
    let entries = match shared.entries.borrow().as_ref() {
        Some(entries) => scope.get_global(entries),
        None => return Ok(false),
    };
    let proto = scope.get_global(&shared.array_proto);
    let mut args = Vec::with_capacity(call.args.len());
    for &arg in &call.args {
        args.push(task_value(scope, proto, arg)?);
    }
    stepped(scope, entries, call.entry, &args)
}

/// Runs entry point `entry` of the bindings' `entries` with `args` as a
/// stepped task (M26): the generator it makes resumed until it ends, the
/// jobs its steps queued run between them.
fn stepped<'s>(
    scope: &mut Scope<'s>,
    entries: Local<'s>,
    entry: &str,
    args: &[Local<'s>],
) -> JsResult<'s, bool> {
    let key = scope.key(entry);
    let start = scope.get_property(entries, key)?;
    let undefined = scope.undefined();
    let run = scope.call(start, undefined, args)?;
    let key = scope.key("resume");
    let resume = scope.get_property(entries, key)?;
    loop {
        let step = scope.call(resume, undefined, &[run])?;
        if let Some(canceled) = scope.as_bool(step) {
            return Ok(canceled);
        }
        scope.run_jobs()?;
    }
}

/// A task's argument (`crate::tasks`) as a value of MirelJS's.
fn task_value<'s>(
    scope: &mut Scope<'s>,
    proto: Local<'s>,
    arg: crate::tasks::TaskArg<'_>,
) -> JsResult<'s, Local<'s>> {
    use crate::tasks::TaskArg;
    let oom = |_| Thrown::Terminated;
    Ok(match arg {
        TaskArg::Null | TaskArg::MaybeString(None) => scope.null(),
        TaskArg::Bool(b) => scope.boolean(b),
        TaskArg::Number(n) => scope.number(n),
        TaskArg::String(text) | TaskArg::MaybeString(Some(text)) => {
            scope.string(text).map_err(oom)?
        }
        TaskArg::Strings(texts) => {
            let array = scope.array(Some(proto)).map_err(oom)?;
            for (i, text) in texts.iter().enumerate() {
                let v = scope.string(text).map_err(oom)?;
                let key = scope.key(&i.to_string());
                scope.set_property(array, key, v)?;
            }
            array
        }
        TaskArg::Ids(ids) => {
            let numbers: Vec<f64> = ids.iter().map(|&id| f64::from(id)).collect();
            number_array(scope, proto, &numbers)?
        }
        TaskArg::MaybeBytes([]) => scope.null(),
        TaskArg::Bytes(bytes) | TaskArg::MaybeBytes(bytes) => {
            scope.array_buffer_from(bytes.to_vec())?
        }
        TaskArg::Init(fields) => {
            // An object with no prototype, so that no getter a page put on
            // `Object.prototype` answers for a member it leaves out.
            let init = scope.object(None).map_err(oom)?;
            for (name, field) in fields {
                let v = match field {
                    Field::Bool(b) | Field::Storage(b) => scope.boolean(*b),
                    Field::Number(n) => scope.number(*n),
                    Field::String(text) => scope.string(text).map_err(oom)?,
                    Field::Node(Some(handle)) => scope.number(handle.0 as f64),
                    Field::Node(None) | Field::Null => scope.null(),
                    Field::Window => scope.global_object().map_err(oom)?,
                };
                let key = scope.key(name);
                scope.set_property(init, key, v)?;
            }
            init
        }
    })
}

/// An `import()` asked of the realm: its specifier resolved against the
/// base URL of the script or module that called it; its module linked
/// and given now if the realm has it, or was given it, else asked of the
/// engine, which fetches its graph and settles it with the `Imported`
/// task. What refuses it rejects its promise.
fn import_requested<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    request: mireljs::ImportRequest<'s>,
) -> JsResult<'s, ()> {
    let id = request.id;
    let found = (|| -> JsResult<'s, Option<Local<'s>>> {
        // A key other than `type` is an `import()`'s type error.
        if let Some((key, _)) = request.request.attributes.iter().find(|(k, _)| k != "type") {
            return Err(type_thrown(
                scope,
                &format!("Invalid attribute key \"{key}\"."),
            ));
        }
        let kind = requested_kind(scope, shared, &request.request.attributes)?;
        let referrer = match request.referrer {
            Some(module) => scope.module_url(module),
            None => request.referrer_url.clone(),
        };
        let base = shared
            .modules
            .bases
            .borrow()
            .get(&referrer)
            .cloned()
            .unwrap_or(referrer);
        let url = resolve_specifier(scope, shared, &base, &request.request.specifier)?;
        let name = crate::module_name(&url, kind);
        let held = shared.modules.compiled.borrow().contains_key(&name)
            || shared.modules.given.borrow().contains_key(&name)
            || shared.modules.failed.borrow().contains_key(&name);
        if held {
            let module = module_named(scope, shared, &name)?;
            link(scope, shared, module)?;
            return Ok(Some(module));
        }
        let asked = shared.modules.asked.get().wrapping_add(1);
        shared.modules.asked.set(asked);
        let call = Call::ImportModule {
            id: asked,
            url: name,
            options: 0,
        };
        let refused = shared
            .host
            .borrow_mut()
            .as_mut()
            .map(|host| host.dom(call))
            .and_then(Result::err);
        if let Some(error) = refused {
            return Err(dom_thrown(scope, &error));
        }
        shared.modules.imports.borrow_mut().insert(asked, id);
        Ok(None)
    })();
    match found {
        Ok(Some(module)) => scope.finish_import(id, Ok(module)),
        Ok(None) => Ok(()),
        Err(Thrown::Value(e)) => scope.finish_import(id, Err(e)),
        Err(thrown) => Err(thrown),
    }
}

/// The graph of `import()` `asked` the engine fetched (or its failure):
/// its modules given, its root linked and given to the import, which
/// evaluates it; what refuses it rejects the import's promise.
fn imported<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    asked: u32,
    name: &str,
    error: Option<&str>,
) -> JsResult<'s, ()> {
    let Some(id) = shared.modules.imports.borrow_mut().remove(&asked) else {
        return Ok(());
    };
    let found = match error {
        Some(message) => Err(type_thrown(scope, message)),
        None => module_named(scope, shared, name).and_then(|module| {
            link(scope, shared, module)?;
            Ok(module)
        }),
    };
    match found {
        Ok(module) => scope.finish_import(id, Ok(module)),
        Err(Thrown::Value(e)) => scope.finish_import(id, Err(e)),
        Err(thrown) => Err(thrown),
    }
}

/// The module `url` of `source`, compiled once and kept as the module
/// named `url` (a module's static imports found as the engine fetches
/// its graph, D61).
fn module_compiled<'s, H: ScriptingHost>(
    scope: &mut Scope<'s>,
    shared: &Shared<H>,
    url: &str,
    source: &str,
) -> JsResult<'s, Local<'s>> {
    let compiled = shared.modules.compiled.borrow().get(url).cloned();
    if let Some(module) = compiled {
        return Ok(scope.get_global(&module));
    }
    let module = scope.compile_module(source, url)?;
    let kept = Rc::new(scope.global(module));
    shared
        .modules
        .compiled
        .borrow_mut()
        .insert(url.to_owned(), kept);
    Ok(module)
}

/// The kind a static import asks for, `None` where its attributes are
/// refused (which its graph's link throws).
fn kind_of(attributes: &[(String, String)]) -> Option<crate::ModuleKind> {
    let mut kind = crate::ModuleKind::Js;
    for (key, value) in attributes {
        if key != "type" {
            return None;
        }
        kind = crate::ModuleKind::of_type(value)?;
    }
    Some(kind)
}

/// A thrown value as the host reports it: `Name: message`, where it was
/// thrown and its stack.
fn thrown_error(scope: &mut Scope<'_>, thrown: Thrown<'_>, url: &str) -> ScriptError {
    let e: Local<'_> = match thrown {
        Thrown::Value(e) => e,
        Thrown::Terminated => return stopped(false, url),
    };
    let mut read = |name: &str| -> Option<String> {
        let key = scope.key(name);
        let v = scope.get_property(e, key).ok()?;
        let undefined = scope.undefined();
        if scope.same(v, undefined) {
            return None;
        }
        scope.to_text(v).ok()
    };
    let name = read("name");
    let message = read("message");
    let stack = read("stack").unwrap_or_default();
    let message = match (name, message) {
        (Some(n), Some(m)) if !m.is_empty() => format!("{n}: {m}"),
        (Some(n), _) => n,
        (None, _) => scope.to_text(e).unwrap_or_default(),
    };
    let frames = crate::stack_parse::parse_stack(&stack);
    let (at, line, column) = frames
        .first()
        .map(|f| (f.url.clone(), f.line, f.column))
        .unwrap_or_else(|| (url.to_owned(), 0, 0));
    ScriptError {
        kind: ErrorKind::Exception,
        message,
        url: at,
        line,
        column,
        stack: frames,
    }
}

fn stopped(budget: bool, url: &str) -> ScriptError {
    ScriptError {
        kind: ErrorKind::Budget,
        message: if budget {
            "the script ran out of its step budget".into()
        } else {
            "the script was stopped".into()
        },
        url: url.to_owned(),
        line: 0,
        column: 0,
        stack: Vec::new(),
    }
}

fn dead(death: Death) -> ScriptError {
    let _ = death;
    ScriptError {
        kind: ErrorKind::Dead,
        message: "the realm can run nothing more".into(),
        url: String::new(),
        line: 0,
        column: 0,
        stack: Vec::new(),
    }
}

/// What the skeleton does not run yet, and says so.
fn not_yet(what: &str, url: &str) -> ScriptError {
    ScriptError {
        kind: ErrorKind::Exception,
        message: format!("MirelJS runs no {what} yet (J5.1's skeleton)"),
        url: url.to_owned(),
        line: 0,
        column: 0,
        stack: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use mireljs::agent::{Agent as Sj, AgentOptions, Local, Scope};

    use super::MirelJs;
    use crate::tests::Recorder;
    use crate::{
        Completion, ConsoleLevel, ErrorKind, Limits, Realm, RealmKind, Script, ScriptEngine,
    };

    fn script(source: &str) -> Script<'_> {
        Script {
            source,
            url: "https://example.com/page.html",
            line: 1,
            muted: false,
            base: "",
            options: 0,
        }
    }

    #[test]
    fn a_pages_script_runs_with_console_and_the_documents_title() {
        let mut realm = MirelJs
            .realm_of::<Recorder>(RealmKind::Window, Limits::default(), None)
            .expect("a realm");
        let mut host = Recorder {
            title: "before".into(),
            ..Recorder::default()
        };
        let done = realm
            .run(
                &script("console.log('hi', 1 + 1); console.warn('w'); document.title = 'x' + document.title; window === self && document.title"),
                &mut host,
            )
            .expect("ran");
        assert_eq!(done, Completion::String("xbefore".into()));
        assert_eq!(host.title, "xbefore");
        assert_eq!(
            host.console,
            vec![
                (ConsoleLevel::Log, "hi 2".to_owned()),
                (ConsoleLevel::Warn, "w".to_owned())
            ]
        );
    }

    #[test]
    fn a_scripts_error_and_its_budget_are_reported() {
        let mut realm = MirelJs
            .realm_of::<Recorder>(RealmKind::Window, Limits::default(), None)
            .expect("a realm");
        let mut host = Recorder::default();
        let err = realm
            .run(&script("\nnull.x"), &mut host)
            .expect_err("threw");
        assert_eq!(err.kind, ErrorKind::Exception);
        assert!(err.message.starts_with("TypeError: "), "{}", err.message);
        assert_eq!(err.line, 2);
        let err = realm
            .run(&script("for (;;) {}"), &mut host)
            .expect_err("stopped");
        assert_eq!(err.kind, ErrorKind::Budget);
        // The realm runs again after.
        assert!(realm.run(&script("1"), &mut host).is_ok());
    }

    /// The j54a probe's script (Chrome 158.0.8127.108 ran it from
    /// `http://127.0.0.1:PORT/probe.js`, its last line writing the facts
    /// to the page), which this runs from the same URL.
    const SHIMS_PROBE: &str = r#"function where() { return new Error('x').stack; }
function desc(d) { return d ? ('value' in d ? 'data ' + typeof d.value : 'accessor') + ' ' + (d.writable ? 'w' : '-') + (d.enumerable ? 'e' : '-') + (d.configurable ? 'c' : '-') : 'none'; }
var facts = {
  stack: where(),
  stackOwn: desc(Object.getOwnPropertyDescriptor(new Error('y'), 'stack')),
  stackProto: desc(Object.getOwnPropertyDescriptor(Error.prototype, 'stack')),
  stackSetNumber: (function () { var e = new Error('z'); e.stack = 5; return typeof e.stack + ' ' + e.stack; })(),
  nativeText: Math.max.toString(),
  functionText: (function named(a) { return a; }).toString(),
  toStringText: Function.prototype.toString.toString(),
  boundText: Function.prototype.toString.call(function f() {}.bind(null)),
  dateShape: [Date.length, Date.name, Date.prototype.constructor === Date, typeof Date.now(), Date.now() % 1 === 0, typeof Date(), Object.getOwnPropertyNames(Date).join(' ')].join(),
  errorKeys: Object.getOwnPropertyNames(Error).join(),
  stackTraceLimit: Error.stackTraceLimit + ' ' + desc(Object.getOwnPropertyDescriptor(Error, 'stackTraceLimit')),
  prepareStackTrace: String('prepareStackTrace' in Error),
};
"#;

    /// What Chrome 158.0.8127.108 gave for it.
    const SHIMS_CHROME: &str = r#"{
 "stack": "Error: x\n    at where (http://127.0.0.1:PORT/probe.js:1:27)\n    at http://127.0.0.1:PORT/probe.js:4:10",
 "stackOwn": "accessor --c",
 "stackProto": "none",
 "stackSetNumber": "number 5",
 "nativeText": "function max() { [native code] }",
 "functionText": "function named(a) { return a; }",
 "toStringText": "function toString() { [native code] }",
 "boundText": "function () { [native code] }",
 "dateShape": "7,Date,true,number,true,string,length name prototype now parse UTC",
 "errorKeys": "length,name,prototype,captureStackTrace,isError,stackTraceLimit",
 "stackTraceLimit": "10 data number wec",
 "prepareStackTrace": "false"
}"#;

    /// The probe's facts, as JSON, in `scope`'s realm.
    fn shims_facts(scope: &mut Scope<'_>) -> String {
        let source = format!("{SHIMS_PROBE}JSON.stringify(facts, null, 1)");
        match scope.run_classic(&source, "http://127.0.0.1:PORT/probe.js") {
            mireljs::Classic::Value(v) => scope.to_text(v).unwrap_or_default(),
            _ => panic!("the probe ran"),
        }
    }

    /// `source`'s value, run as the classic script at `url`.
    fn shims_made<'s>(scope: &mut Scope<'s>, source: &str, url: &str) -> Local<'s> {
        match scope.run_classic(source, url) {
            mireljs::Classic::Value(v) => v,
            _ => panic!("{url} ran"),
        }
    }

    /// J5.4a: the bindings, the same for every engine, run on MirelJS
    /// with none of QuickJS-ng's shims (quickjs/prelude.js): with the
    /// real bootstrap loaded, an error's stack, functions' text, `Date`
    /// and Error's own properties are MirelJS's own, and read as Chrome
    /// 158.0.8127.108 gives them (the j54a probe). The natives are stubs
    /// and the engine's stack state a stand-in until J5.4b gives
    /// MirelJS's own.
    #[test]
    fn the_bindings_run_on_mireljs_with_none_of_quickjss_shims() {
        let mut agent = Sj::new(AgentOptions {
            web_platform: Some("Window"),
            ..AgentOptions::default()
        });
        agent.scope(|scope| {
            let before = shims_facts(scope);
            let bootstrap = shims_made(scope, crate::bindings::BOOTSTRAP, "bootstrap");
            let natives = shims_made(
                scope,
                "new Proxy({}, { get: () => function () {} })",
                "test-natives",
            );
            let engine = shims_made(
                scope,
                "({ stackLimit: Object.getOwnPropertyDescriptor({ get v() { return Error.stackTraceLimit; },                  set v(n) { Error.stackTraceLimit = n; } }, 'v'),                  prepareStack: Object.getOwnPropertyDescriptor({ get v() { return undefined; }, set v(f) {} }, 'v'),                  errorStack: function () { return this.stack; }, traceNulls() {} })",
                "test-engine",
            );
            let global = scope.global_object().expect("the global");
            let undefined = scope.undefined();
            let entries = scope.call(bootstrap, undefined, &[natives, global, engine]);
            assert!(entries.is_ok(), "the bootstrap loaded");
            let after = shims_facts(scope);
            assert_eq!(after, before, "the bootstrap changed none of them");
            assert_eq!(after, SHIMS_CHROME);
        });
    }

    /// What `source` ends with on MirelJS, run with the QuickJS tests'
    /// host (`dom_tests.rs`): an `html` element with a `body` holding a
    /// `p` and a text node.
    fn on_the_tree(source: &str) -> (Completion, Recorder) {
        let mut realm = MirelJs
            .realm_of::<Recorder>(RealmKind::Window, Limits::default(), None)
            .expect("a realm");
        let mut host = Recorder::default();
        let html = host.tree.element(0, "html");
        let body = host.tree.element(html, "body");
        host.tree.element(body, "p");
        host.tree.text(body, "text");
        let done = realm.run(&script(source), &mut host).expect("it runs");
        assert!(realm.checkpoint(&mut host).is_empty());
        (done, host)
    }

    fn tree_string(source: &str) -> String {
        match on_the_tree(source).0 {
            Completion::String(text) => text,
            other => panic!("{source} ended with {other:?}"),
        }
    }

    /// J5.4b: the table of the DOM's natives on MirelJS, the bindings the
    /// same as QuickJS-ng's: the tree read through the host, nodes moved,
    /// and the host's refusals thrown in the reference browser's words, as
    /// `dom_tests.rs` has them of QuickJS-ng, the same sources and answers.
    #[test]
    fn the_dom_natives_reach_the_host_as_on_quickjs() {
        assert_eq!(
            tree_string(
                "var html = document.documentElement, body = html.firstChild; \
                 var p = body.firstChild, t = body.lastChild; \
                 [html.tagName, html.localName, body.nodeName, p.nodeType, t.nodeType, \
                  t.data, t.nodeName, document.nodeName, document.nodeType, \
                  p.nextSibling === t, t.previousSibling === p, p.previousSibling, \
                  t.nextSibling, body.parentNode === html, html.parentNode === document, \
                  document.parentNode, document.ownerDocument, p.ownerDocument === document, \
                  body.textContent, document.textContent].join(',')"
            ),
            "HTML,html,BODY,1,3,text,#text,#document,9,true,true,,,true,true,,,true,text,"
        );
        let (done, host) = on_the_tree(
            "var body = document.documentElement.firstChild; \
             var b = document.createElement('B'); \
             body.appendChild(b); \
             var t = b.appendChild(document.createTextNode('x')); \
             body.removeChild(body.firstChild); \
             [body.firstChild.nodeName, b.previousSibling.nodeName, \
              b.nextSibling, body.textContent, t === b.firstChild].join()",
        );
        assert_eq!(
            done,
            Completion::String("#text,#text,,textx,true".to_owned())
        );
        let body = host.tree.children(1)[0];
        assert_eq!(host.tree.children(body).len(), 2);
        for (source, expected) in [
            (
                "try { document.createElement('a b') } catch (e) { \
                 [e instanceof DOMException, e.name, e.message].join('|') }",
                "true|InvalidCharacterError|Failed to execute 'createElement' on 'Document': bad name",
            ),
            (
                "var html = document.documentElement; \
                 try { html.firstChild.appendChild(html) } catch (e) { e.name + '|' + e.message }",
                "HierarchyRequestError|Failed to execute 'appendChild' on 'Node': no",
            ),
            (
                "try { document.documentElement.removeChild(document.createElement('i')) } \
                 catch (e) { e.name + '|' + e.code }",
                "NotFoundError|8",
            ),
        ] {
            assert_eq!(tree_string(source), expected, "{source}");
        }
    }

    /// J5.6c: every native the bindings name is on MirelJS, in a window
    /// and a worker; none throws that it is not (WebAssembly's, J5.6c,
    /// and the bytes copied for the natives, J5.4m, the last).
    #[test]
    fn every_native_the_bindings_name_is_on_mireljs() {
        for kind in [
            RealmKind::Window,
            RealmKind::DedicatedWorker {
                name: String::new(),
            },
        ] {
            let agent = super::Agent::new(Limits::default(), None);
            let realm = super::MirelJsRealm::<Recorder>::new(&kind, &agent, None).expect("a realm");
            assert_eq!(
                *realm.shared.not_yet.borrow(),
                Vec::<&str>::new(),
                "{kind:?}"
            );
        }
        // WebAssembly answers where it threw that it was not here.
        assert_eq!(
            tree_string("String(WebAssembly.validate(new Uint8Array(8)))"),
            "false"
        );
    }

    /// J5.7b: the bindings come compiled from the build, each script's
    /// bytes read and accepted by this MirelJS, the same as compiling
    /// it; a script not among them is compiled.
    #[test]
    fn the_bindings_come_compiled_from_the_build() {
        let scripts = std::iter::once(crate::bindings::BOOTSTRAP)
            .chain(crate::bindings::CHUNKS.iter().map(|&(_, _, source)| source));
        for source in scripts {
            let built = super::embedded(source).expect("compiled at build time");
            let fresh = mireljs::Compiled::native(source).expect("it compiles");
            assert_eq!(built.to_bytes(), fresh.to_bytes());
        }
        assert!(super::embedded("(function () {})").is_none());
    }

    /// J5.4m: bytes a binding copied and no native took go at the
    /// microtask checkpoint, jobs or none.
    #[test]
    fn copied_bytes_go_at_the_checkpoint() {
        let agent = super::Agent::new(Limits::default(), None);
        let mut realm = super::MirelJsRealm::<Recorder>::new(&RealmKind::Window, &agent, None)
            .expect("a realm");
        let mut host = Recorder::default();
        let held = |realm: &super::MirelJsRealm<Recorder>| realm.shared.held.borrow().len();
        realm
            .shared
            .held
            .borrow_mut()
            .put(vec![1, 2, 3])
            .expect("held");
        realm.run(&script("1"), &mut host).expect("it runs");
        assert!(realm.checkpoint(&mut host).is_empty());
        assert_eq!(held(&realm), 0);
        realm
            .run(
                &script("Promise.resolve().then(() => 1).then(() => 2)"),
                &mut host,
            )
            .expect("it runs");
        realm.shared.held.borrow_mut().put(vec![4]).expect("held");
        assert!(realm.checkpoint(&mut host).is_empty());
        assert_eq!(held(&realm), 0);
    }

    /// J5.4m: a buffer's bytes copied for a native as QuickJS-ng's backend
    /// copies them: a typed array's, a part of one's, a DataView's and a
    /// buffer's, a detached buffer's none, and what is no buffer refused,
    /// each call settling as it settles there (none on the test's host).
    #[test]
    fn copied_bytes_reach_the_natives_as_on_quickjs() {
        let source = "var detached = new ArrayBuffer(2); detached.transfer(); \
             var given = [new Uint8Array([1, 2, 3]), new Uint8Array(Uint8Array.of(9, 8, 7, 6, 5, 4).buffer, 2, 3), \
               new DataView(Uint8Array.of(1, 2, 3, 4, 5, 6).buffer, 1, 4), Uint8Array.of(4, 5, 6).buffer, detached, 'text', {}]; \
             given.forEach((b, i) => { try { crypto.subtle.digest('SHA-256', b).then( \
               () => console.log(i + ' digested'), (e) => console.log(i + ' ' + e.name + ': ' + e.message)); } \
               catch (e) { console.log(i + ' threw ' + e.name + ': ' + e.message); } }); \
             'called'";
        let mirel = MirelJs
            .realm_of::<Recorder>(RealmKind::Window, Limits::default(), None)
            .expect("a realm");
        let [quick, mirel] = [crate::tests::realm(), mirel].map(|mut realm| {
            let mut host = Recorder::default();
            realm.run(&script(source), &mut host).expect("it runs");
            assert!(realm.checkpoint(&mut host).is_empty());
            let lines: Vec<String> = host.console.into_iter().map(|(_, text)| text).collect();
            (lines, host.crypto_buffers)
        });
        assert_eq!(mirel, quick);
        let (lines, buffers) = mirel;
        assert!(
            lines.iter().all(|line| !line.contains("not on MirelJS")),
            "{lines:?}"
        );
        // The bytes as each binding copied them, a detached buffer's none.
        let bytes: Vec<Vec<u8>> = buffers.into_iter().flatten().collect();
        assert_eq!(
            bytes,
            [
                vec![1, 2, 3],
                vec![7, 6, 5],
                vec![2, 3, 4, 5],
                vec![4, 5, 6],
                vec![]
            ]
        );
    }

    /// A run's completion and its reports, each its kind, message, URL,
    /// line and column.
    type Ran = (Completion, Vec<(ErrorKind, String, String, u32, u32)>);

    /// What `source` does on QuickJS-ng's realm and on MirelJS's, over
    /// the tests' tree: each one's completion and what its host was
    /// reported.
    fn on_both(source: &str) -> [Ran; 2] {
        let mirel = MirelJs
            .realm_of::<Recorder>(RealmKind::Window, Limits::default(), None)
            .expect("a realm");
        [crate::tests::realm(), mirel].map(|mut realm| {
            let mut host = Recorder::default();
            let html = host.tree.element(0, "html");
            let body = host.tree.element(html, "body");
            host.tree.element(body, "p");
            let done = realm.run(&script(source), &mut host).expect("it runs");
            let reported = host
                .reported
                .iter()
                .map(|e| (e.kind, e.message.clone(), e.url.clone(), e.line, e.column))
                .collect();
            (done, reported)
        })
    }

    /// J5.4c: the inventory's other natives on MirelJS, which answer and
    /// report as QuickJS-ng's backend does for the same sources: a
    /// structured clone (`cloneKind`) and its refusals, and errors reported
    /// (`describe`, `reportError`). `evaluate` runs a timer's string and a
    /// handler's text, which come with MirelJS's tasks (J5.4d), and is
    /// tested with them.
    #[test]
    fn the_other_natives_answer_as_on_quickjs() {
        for source in [
            "JSON.stringify(structuredClone({ a: [1, { b: 'c' }], d: null, e: new Date(0) }))",
            "try { structuredClone(function f() {}) } catch (e) { e.name + ': ' + e.message }",
            "try { structuredClone(new Proxy({}, {})) } catch (e) { e.name + ': ' + e.message }",
        ] {
            let [quick, mirel] = on_both(source);
            assert_eq!(mirel, quick, "{source}");
        }
        // An error reported where it was made, as Chrome 158.0.8127.108
        // places it (the j54c probe: `new` at column 13), where QuickJS-ng
        // says the constructor's name (17): Chrome's answer is the one.
        // A value not an error is reported with no place on either
        // backend, where Chrome gives the call's (1:35): the bindings'.
        let [quick, mirel] =
            on_both("reportError(new RangeError('r')); reportError('s'); 'reported'");
        let url = "https://example.com/page.html".to_owned();
        assert_eq!(
            mirel,
            (
                Completion::String("reported".into()),
                vec![
                    (
                        ErrorKind::Exception,
                        "RangeError: r".into(),
                        url.clone(),
                        1,
                        13
                    ),
                    (ErrorKind::Exception, "s".into(), String::new(), 0, 0),
                ]
            )
        );
        assert_eq!(quick.1.first().map(|r| r.4), Some(13));
    }

    /// J5.4d: the host's tasks run on MirelJS as on QuickJS-ng, through
    /// the same table of entry points: an event dispatched to a node,
    /// bubbling and canceled by its listener, one to the window with its
    /// `view`, and a timer with its argument. Each backend's answers, the
    /// timers it set and what its listeners saw are the same.
    #[test]
    fn the_hosts_tasks_run_as_on_quickjs() {
        use crate::{EventInit, Field, Handle, Target, Task};
        let mirel = MirelJs
            .realm_of::<Recorder>(RealmKind::Window, Limits::default(), None)
            .expect("a realm");
        let ran = [crate::tests::realm(), mirel].map(|mut realm| {
            let mut host = Recorder::default();
            let html = host.tree.element(0, "html");
            let body = host.tree.element(html, "body");
            realm
                .run(
                    &script(
                        "var log = []; var body = document.documentElement.firstChild; \
                         body.addEventListener('click', function (e) { \
                           log.push([e.type, e.bubbles, e.target === body, e.clientX].join(' ')); \
                           e.preventDefault(); }); \
                         addEventListener('resize', function (e) { \
                           log.push(e.type + ' ' + (e.view === window)); }); \
                         setTimeout(function (a) { log.push('timer ' + a); }, 5, 'x'); 1",
                    ),
                    &mut host,
                )
                .expect("it runs");
            let timers = host.timers.clone();
            let click = EventInit::new("MouseEvent", "click")
                .with("bubbles", Field::Bool(true))
                .with("cancelable", Field::Bool(true))
                .with("clientX", Field::Number(12.0));
            let canceled = realm
                .enter(
                    &Task::Dispatch {
                        target: Target::Node(Handle(body as u64)),
                        event: click,
                    },
                    &mut host,
                )
                .expect("the click");
            let resize = EventInit::new("UIEvent", "resize").with("view", Field::Window);
            let kept = realm
                .enter(
                    &Task::Dispatch {
                        target: Target::Window,
                        event: resize,
                    },
                    &mut host,
                )
                .expect("the resize");
            let timer = timers.first().map_or(0, |t| t.0);
            realm
                .enter(&Task::Timer(timer), &mut host)
                .expect("the timer");
            let log = realm
                .run(&script("log.join('|')"), &mut host)
                .expect("it runs");
            (canceled, kept, timers, log)
        });
        let [quick, mirel] = ran;
        assert_eq!(mirel, quick);
        assert_eq!(
            mirel,
            (
                true,
                false,
                vec![(1, 5)],
                Completion::String("click true true 12|resize true|timer x".into())
            )
        );
    }

    /// J5.4e: a script's uncaught exception is reported through the
    /// bindings on MirelJS as on QuickJS-ng (HTML 8.1.4.6): an `error`
    /// event at the window, its message and place; canceled, the error is
    /// handled; not canceled, it is the page's. The same sources and
    /// answers on both backends.
    #[test]
    fn an_uncaught_error_fires_the_windows_error_event_as_on_quickjs() {
        let mirel = MirelJs
            .realm_of::<Recorder>(RealmKind::Window, Limits::default(), None)
            .expect("a realm");
        let ran = [crate::tests::realm(), mirel].map(|mut realm| {
            let mut host = Recorder::default();
            let html = host.tree.element(0, "html");
            host.tree.element(html, "body");
            let mut kinds = Vec::new();
            for source in [
                "var log = []; addEventListener('error', function (e) { \
                   log.push([e.message, e.lineno, e.colno, e.error && e.error.name].join(' ')); \
                   if (e.error && e.error.name === 'TypeError') e.preventDefault(); }); 1",
                "null.x",
                "\nthrow new RangeError('r')",
            ] {
                let done = realm.run(&script(source), &mut host);
                kinds.push(
                    done.map_or_else(|e| format!("{:?} {}", e.kind, e.line), |_| "ok".into()),
                );
            }
            let log = realm
                .run(&script("log.join('|')"), &mut host)
                .expect("it runs");
            (kinds, log)
        });
        let [quick, mirel] = ran;
        assert_eq!(mirel.0, quick.0);
        assert_eq!(mirel.0, ["ok", "Handled 1", "Exception 2"]);
        // What each listener saw, as Chrome 158.0.8127.108 gives it (the
        // j54e probe): a property of null at the property (1:6), a throw at
        // its `throw` (2:1), MirelJS's `thrown_at` (J5.2h); QuickJS-ng
        // says 1:1 and 2:11.
        assert_eq!(
            mirel.1,
            Completion::String(
                "Uncaught TypeError: Cannot read properties of null (reading 'x') 1 6 TypeError|\
                 Uncaught RangeError: r 2 1 RangeError"
                    .into()
            )
        );
    }

    /// J5.4f (G90 phase 2): a realm reaches a frame of its agent as
    /// itself, its document through the host the frame's realm is lent,
    /// as QuickJS-ng's backend does (frame_tests's own source and answer).
    #[test]
    fn a_frame_of_the_agent_is_reached_as_itself() {
        use crate::Task;
        let agent = MirelJs
            .agent::<Recorder>(Limits::default(), None)
            .expect("an agent");
        let mut top = MirelJs
            .realm_in(&agent, RealmKind::Window, true)
            .expect("a realm");
        let mut child = MirelJs
            .realm_in(&agent, RealmKind::Window, true)
            .expect("another");
        top.name_frame(Some(0));
        child.name_frame(Some(5));
        let mut child_host = Recorder {
            frames: Some((5, Vec::new())),
            title: "bee".into(),
            ..Recorder::default()
        };
        child
            .run(&script("var made = 'in the frame'"), &mut child_host)
            .expect("it runs");
        child.lend(child_host);
        let mut host = Recorder {
            frames: Some((0, vec![5])),
            ..Recorder::default()
        };
        top.enter(&Task::FrameList(vec![String::new()]), &mut host)
            .expect("the window's frames");
        let done = top
            .run(
                &script(
                    "var w = frames[0]; \
                     [typeof w.TextEncoder, w.TextEncoder === TextEncoder, w.made, \
                      w.document.title, w.Array === Array].join()",
                ),
                &mut host,
            )
            .expect("it runs");
        assert_eq!(
            done,
            Completion::String("function,false,in the frame,bee,false".into())
        );
        assert!(child.reclaim().is_some());
    }

    /// J5.4g: a fetch's answer as the bindings' `fetched` takes it, made
    /// as QuickJS-ng's backend makes it (`answer_object`): an object of
    /// the realm's, its type, URL list and fields as the realm's arrays,
    /// its status and text, and its body a buffer of its bytes, or null.
    #[test]
    fn a_fetchs_answer_is_made_as_on_quickjs() {
        let agent = MirelJs
            .agent::<Recorder>(Limits::default(), None)
            .expect("an agent");
        let mut realm =
            super::MirelJsRealm::new(&RealmKind::Window, &agent, None).expect("a realm");
        let shared = std::rc::Rc::clone(&realm.shared);
        let mut host = Recorder::default();
        let answers = [
            crate::FetchAnswer {
                response_type: "cors",
                url_list: vec!["https://a.test/x".into(), "https://a.test/y".into()],
                status: 201,
                status_text: "Created".into(),
                headers: vec![("content-type".into(), "text/plain".into())],
                body: Some(b"hi".to_vec()),
            },
            crate::FetchAnswer {
                response_type: "opaque",
                url_list: Vec::new(),
                status: 0,
                status_text: String::new(),
                headers: Vec::new(),
                body: None,
            },
        ];
        let texts = realm.with_host(
            &mut host,
            |scope, _| {
                answers.map(|answer| {
                    let made = super::fetch_answer(scope, &shared, &answer)
                        .unwrap_or_else(|_| panic!("made"));
                    let global = scope.global_object().expect("the global");
                    let key = scope.key("answer");
                    scope
                        .set_property(global, key, made)
                        .unwrap_or_else(|_| panic!("set"));
                    match scope.run_classic(
                        "JSON.stringify([Object.getPrototypeOf(answer) === Object.prototype, \
                         answer.type, answer.urlList, Array.isArray(answer.urlList), \
                         answer.headers, answer.status, answer.statusText, \
                         answer.body && new Uint8Array(answer.body).join()])",
                        "test",
                    ) {
                        mireljs::Classic::Value(v) => {
                            scope.to_text(v).unwrap_or_else(|_| panic!("text"))
                        }
                        _ => panic!("it ran"),
                    }
                })
            },
            "",
        );
        assert_eq!(
            texts,
            [
                r#"[true,"cors",["https://a.test/x","https://a.test/y"],true,["content-type","text/plain"],201,"Created","104,105"]"#,
                r#"[true,"opaque",[],true,[],0,"",null]"#,
            ]
        );
    }

    fn given(url: &str, text: &str) -> crate::ModuleSource {
        crate::ModuleSource {
            url: url.to_owned(),
            base: url.to_owned(),
            text: text.to_owned(),
        }
    }

    fn inline_module<'a>(
        text: &'a str,
        modules: &'a [crate::ModuleSource],
    ) -> crate::ModuleScript<'a> {
        crate::ModuleScript {
            url: "https://example.com/page.html",
            inline: Some((text, 1)),
            modules,
            options: 0,
        }
    }

    /// Both backends' realms, QuickJS-ng's first.
    fn both_realms() -> [Box<dyn crate::Realm<Recorder>>; 2] {
        let mirel = MirelJs
            .realm_of::<Recorder>(RealmKind::Window, Limits::default(), None)
            .expect("a realm");
        [crate::tests::realm(), mirel]
    }

    /// J5.4h: module scripts on MirelJS as on QuickJS-ng (module_tests's
    /// sources): static imports found as the engine fetches a graph; a
    /// graph linked and each module run once, `import.meta`'s `url` and
    /// `resolve`; a module not given, an export it has not and a bare
    /// specifier refused at link; an exception evaluating one and a
    /// top-level await's rejection reported as uncaught.
    #[test]
    fn module_scripts_run_as_on_quickjs() {
        let ran = both_realms().map(|mut realm| {
            let mut out: Vec<String> = Vec::new();
            let found = realm
                .module_requests(
                    "https://example.com/a.js",
                    "import x from './x.js'; export * from './y.js'; import './x.js';\n\
                     import('./dynamic.js'); export { z } from './z.js';",
                )
                .expect("it parses");
            out.push(format!("{found:?}"));
            let error = realm
                .module_requests("https://example.com/b.js", "import {")
                .expect_err("a syntax error");
            out.push(format!("{:?} {}", error.kind, error.message.starts_with("SyntaxError")));
            let mut host = Recorder::default();
            let modules = [
                given(
                    "https://example.com/lib/a.js",
                    "console.log('a', import.meta.url); export const a = 1;",
                ),
                given(
                    "https://example.com/lib/b.js",
                    "import { a } from './a.js'; console.log('b', a); export default 2;",
                ),
            ];
            let first = "import b from './lib/b.js'; import { a } from './lib/a.js';\n\
                         console.log('inline', a + b, import.meta.url, import.meta.resolve('./c.js'),\n\
                         Object.keys(import.meta).join(), Object.getPrototypeOf(import.meta), this);";
            realm
                .run_module(&inline_module(first, &modules), &mut host)
                .expect("it runs");
            assert!(realm.checkpoint(&mut host).is_empty());
            realm
                .run_module(
                    &inline_module("import { a } from './lib/a.js'; console.log('again', a)", &[]),
                    &mut host,
                )
                .expect("it runs");
            let external = crate::ModuleScript {
                url: "https://example.com/lib/b.js",
                inline: None,
                modules: &[],
                options: 0,
            };
            realm.run_module(&external, &mut host).expect("it runs");
            assert!(realm.checkpoint(&mut host).is_empty());
            out.extend(std::mem::take(&mut host.console).into_iter().map(|(_, t)| t));
            let refused = [
                ("import x from './x.js'", vec![]),
                (
                    "import { nope } from './a2.js'",
                    vec![given("https://example.com/a2.js", "export const a = 1;")],
                ),
                ("import 'lodash'", vec![]),
            ];
            for (source, modules) in &refused {
                let error = realm
                    .run_module(&inline_module(source, modules), &mut host)
                    .expect_err("refused");
                let message = error.message.split(':').next().unwrap_or_default().to_owned();
                out.push(format!("{:?} {message}", error.kind));
            }
            realm
                .run_module(
                    &inline_module(
                        "import { a } from './a2.js';\nthrow new Error('boom ' + a)",
                        &[],
                    ),
                    &mut host,
                )
                .expect("it links");
            realm
                .run_module(
                    &inline_module("await null;\n\nthrow new TypeError('later')", &[]),
                    &mut host,
                )
                .expect("it links");
            assert!(realm.checkpoint(&mut host).is_empty());
            out.extend(
                host.reported
                    .iter()
                    .map(|e| format!("{} {} {}", e.message, e.url, e.line)),
            );
            out
        });
        let [quick, mirel] = ran;
        assert_eq!(mirel, quick);
    }

    /// J5.4h: `import()` on MirelJS as on QuickJS-ng (module_tests's
    /// source): the host asked for the graphs, a bare specifier refused,
    /// a fetch's failure rejecting its import, a graph given later
    /// settling its import, and the same module imported again without a
    /// fetch.
    #[test]
    fn import_waits_for_the_graph_the_engine_fetches_as_on_quickjs() {
        use crate::Task;
        let ran = both_realms().map(|mut realm| {
            let mut host = Recorder::default();
            let mut out: Vec<String> = Vec::new();
            let source = "import('./m.js').then(m => console.log('m', m.default, m[Symbol.toStringTag]));\n\
                          import('./gone.js').catch(e => console.log(String(e)));\n\
                          import('nope').catch(e => console.log(e.name));";
            realm.run(&script(source), &mut host).expect("it runs");
            assert!(realm.checkpoint(&mut host).is_empty());
            out.extend(std::mem::take(&mut host.console).into_iter().map(|(_, t)| t));
            out.push(format!("{:?}", host.imports));
            let gone = Task::Imported {
                id: 2,
                url: "https://example.com/gone.js".to_owned(),
                modules: Vec::new(),
                error: Some(
                    "Failed to fetch dynamically imported module: https://example.com/gone.js"
                        .to_owned(),
                ),
            };
            realm.enter(&gone, &mut host).expect("it runs");
            assert!(realm.checkpoint(&mut host).is_empty());
            let found = Task::Imported {
                id: 1,
                url: "https://example.com/m.js".to_owned(),
                modules: vec![
                    given(
                        "https://example.com/m.js",
                        "import { n } from './n.js'; export default n + 1;",
                    ),
                    given("https://example.com/n.js", "export const n = 6;"),
                ],
                error: None,
            };
            realm.enter(&found, &mut host).expect("it runs");
            assert!(realm.checkpoint(&mut host).is_empty());
            let again =
                "import('./m.js').then(m => import('./n.js').then(n => console.log(m.default, n.n)))";
            realm.run(&script(again), &mut host).expect("it runs");
            assert!(realm.checkpoint(&mut host).is_empty());
            out.extend(std::mem::take(&mut host.console).into_iter().map(|(_, t)| t));
            out.push(format!("{}", host.imports.len()));
            out
        });
        let [quick, mirel] = ran;
        assert_eq!(mirel, quick);
        assert_eq!(
            mirel,
            [
                "TypeError",
                "[(1, \"https://example.com/m.js\"), (2, \"https://example.com/gone.js\")]",
                "TypeError: Failed to fetch dynamically imported module: https://example.com/gone.js",
                "m 7 Module",
                "7 6",
                "2",
            ]
        );
    }

    /// J5.4i: a console call's text on MirelJS as on QuickJS-ng (the
    /// Console Standard's Formatter): `%s`, `%d`, `%i`, `%f`, `%o`, `%O`,
    /// `%c` and `%%`, the arguments left over, and a call of nothing.
    #[test]
    fn the_console_formats_as_on_quickjs() {
        let ran = both_realms().map(|mut realm| {
            let mut host = Recorder::default();
            realm
                .run(
                    &script(
                        "console.log('%s is %d years and %f%%', 'x', '42.9px', '3.5e1'); \
                         console.log('a', 1, {}, [1, 2], null, undefined, Symbol('s'), 1n); \
                         console.log('%c styled', 'color: red'); \
                         console.log('%o and %O', { a: 1 }, [3]); \
                         console.log('%i', Symbol('q')); \
                         console.log('%s and %s', 'one'); \
                         console.log('100%'); \
                         console.log(); \
                         console.warn('w %s', 'arg', 'left', 'over'); \
                         console.info({ toString() { throw 1; } });",
                    ),
                    &mut host,
                )
                .expect("it runs");
            host.console
        });
        let [quick, mirel] = ran;
        assert_eq!(mirel, quick);
        assert_eq!(mirel.len(), 9);
    }

    /// J5.4j (G90 phase 3 (b)), as QuickJS-ng's backend does (frame_tests's
    /// source and answer): a document of the agent with no realm, lent to
    /// the agent, has its realm made as a run first reaches it, the
    /// document lent to it; the agent's heap grows with it; the frame's
    /// engine takes the realm after, and the next reach is the same
    /// window. A frame of no document lent is another agent's.
    #[test]
    fn a_frame_with_no_realm_has_one_made_as_it_is_reached() {
        use crate::Task;
        let agent = MirelJs
            .agent::<Recorder>(Limits::default(), None)
            .expect("an agent");
        let mut top = MirelJs
            .realm_in(&agent, RealmKind::Window, true)
            .expect("a realm");
        top.name_frame(Some(0));
        let child_host = Recorder {
            frames: Some((5, Vec::new())),
            title: "bee".into(),
            ..Recorder::default()
        };
        agent.lend_unborn(5, child_host);
        let mut host = Recorder {
            frames: Some((0, vec![5])),
            ..Recorder::default()
        };
        top.enter(&Task::FrameList(vec![String::new()]), &mut host)
            .expect("the window's frames");
        assert_eq!(agent.realm_count(), 1);
        let done = top
            .run(
                &script(
                    "var w = frames[0]; \
                     [typeof w.TextEncoder, w.TextEncoder === TextEncoder, \
                      String(w.TextEncoder).includes('[native code]'), \
                      w.document.title, w.Array === Array, frames[0] === w].join()",
                ),
                &mut host,
            )
            .expect("it runs");
        assert_eq!(
            done,
            Completion::String("function,false,true,bee,false,true".into())
        );
        assert_eq!(agent.realm_count(), 2);
        assert_eq!(
            agent.heap_limit(),
            Limits::default().heap + crate::REALM_HEAP
        );
        assert!(agent.take_unborn(5).is_none(), "lent to its realm");
        let mut child = agent.take_made(5).expect("made");
        let mut child_host = child.reclaim().expect("its document, lent to it");
        assert_eq!(child_host.title, "bee");
        assert_eq!(
            child
                .run(&script("String(typeof TextEncoder)"), &mut child_host)
                .expect("it runs"),
            Completion::String("function".into())
        );
        let mut host = Recorder {
            frames: Some((0, vec![9])),
            ..Recorder::default()
        };
        top.enter(&Task::FrameList(vec![String::new()]), &mut host)
            .expect("the window's frames");
        let done = top
            .run(
                &script("try { frames[0].document; 'read' } catch (e) { e.name }"),
                &mut host,
            )
            .expect("it runs");
        assert_ne!(done, Completion::String("read".into()));
        assert_eq!(agent.realm_count(), 2);
        assert!(!agent.has_made(9));
    }

    /// Realms made by reach and dropped, their frames gone, then the
    /// agent: two taken and dropped, two unclaimed, the agent's count and
    /// heap back to its first realm's.
    #[test]
    fn realms_made_by_reach_go_with_their_frames_and_their_agent() {
        use crate::Task;
        let agent = MirelJs
            .agent::<Recorder>(Limits::default(), None)
            .expect("an agent");
        let mut top = MirelJs
            .realm_in(&agent, RealmKind::Window, true)
            .expect("a realm");
        top.name_frame(Some(0));
        let frames: Vec<u32> = (1..=4).collect();
        for &frame in &frames {
            agent.lend_unborn(
                frame,
                Recorder {
                    frames: Some((frame, Vec::new())),
                    ..Recorder::default()
                },
            );
        }
        let mut host = Recorder {
            frames: Some((0, frames.clone())),
            ..Recorder::default()
        };
        top.enter(&Task::FrameList(vec![String::new(); 4]), &mut host)
            .expect("the window's frames");
        top.run(
            &script(
                "var kept = [0, 1, 2, 3].map(i => frames[i]); \
                 kept.forEach((w, i) => { w.mine = { i, back: window }; }); 0",
            ),
            &mut host,
        )
        .expect("it runs");
        assert_eq!(agent.realm_count(), 5);
        for frame in [1, 2] {
            let mut realm = agent.take_made(frame).expect("made");
            assert!(realm.reclaim().is_some());
            drop(realm);
        }
        let (dropped, unborn) = agent.drop_unclaimed();
        assert_eq!((dropped, unborn.len()), (2, 0));
        assert_eq!(agent.realm_count(), 1);
        assert_eq!(agent.heap_limit(), Limits::default().heap);
        drop(top);
        drop(agent);
    }

    /// J5.4l: a frame that went on to another document of the agent
    /// (G90 phase 3, `Task::Navigated`): a window of the old document that
    /// a script holds answers from then on as the frame's window, its
    /// platform properties and its document the new one's, its page's own
    /// `var` its own; on MirelJS as on QuickJS-ng, the same source and
    /// answer.
    #[test]
    fn a_navigated_frames_old_window_answers_as_its_new_one_as_on_quickjs() {
        use crate::Task;
        macro_rules! navigated {
            ($engine:expr) => {{
                let engine = $engine;
                let agent = engine
                    .agent::<Recorder>(Limits::default(), None)
                    .expect("an agent");
                let mut top = engine
                    .realm_in(&agent, RealmKind::Window, true)
                    .expect("a realm");
                let mut old = engine
                    .realm_in(&agent, RealmKind::Window, true)
                    .expect("the old document's realm");
                top.name_frame(Some(0));
                old.name_frame(Some(5));
                let mut old_host = Recorder {
                    frames: Some((5, Vec::new())),
                    title: "old".into(),
                    ..Recorder::default()
                };
                old.run(&script("var mine = 'kept'"), &mut old_host)
                    .expect("it runs");
                old.lend(old_host);
                let mut host = Recorder {
                    frames: Some((0, vec![5])),
                    ..Recorder::default()
                };
                top.enter(&Task::FrameList(vec![String::new()]), &mut host)
                    .expect("the window's frames");
                top.run(&script("var w = frames[0]; w.document.title"), &mut host)
                    .expect("it runs");
                // The frame goes on to a new document, of a realm of its own.
                let mut new = engine
                    .realm_in(&agent, RealmKind::Window, true)
                    .expect("the new document's realm");
                new.name_frame(Some(5));
                new.lend(Recorder {
                    frames: Some((5, Vec::new())),
                    title: "new".into(),
                    ..Recorder::default()
                });
                let mut old_host = old.reclaim().expect("lent");
                // Its result aside, as the engine takes it (QuickJS-ng's
                // backend reports a resume of no generator after it ran).
                let _ = old.enter(&Task::Navigated(false), &mut old_host);
                old.lend(old_host);
                let done = top
                    .run(
                        &script(
                            "[w.document.title, w.mine, frames[0] === w, \
                             frames[0].document.title].join()",
                        ),
                        &mut host,
                    )
                    .expect("it runs");
                assert!(new.reclaim().is_some());
                done
            }};
        }
        let mirel = navigated!(MirelJs);
        assert_eq!(mirel, Completion::String("new,kept,true,new".into()));
    }
}
