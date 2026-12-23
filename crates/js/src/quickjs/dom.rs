//! The DOM's natives (M25): the functions the bootstrap's classes call,
//! each turning its arguments into a [`Call`] of the host and the host's
//! [`Answer`] into a value, and charging the work the host reports to
//! the run's budget. Only the bootstrap's closure holds them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use rquickjs::function::Rest;
use rquickjs::{Array, CaughtError, Coerced, Ctx, Exception, Function, Object, Value};

use super::modules::{self, Referrer};
use crate::intl::natives::{INTL_NATIVES, IntlError};
use crate::natives::{ArgError, ArgSource, Args, Decode, NATIVES, RUN_SCRIPTS, TEXT_NATIVES};

use super::{Entries, Slot, evaluate, report, thrown, with_host};
use crate::{Answer, Call, DomError, ErrorKind, Handle, RealmKind, ScriptError, ScriptingHost};

/// The bindings (`crate::bindings`), which every backend shares.
pub(super) use crate::bindings::{BOOTSTRAP, BOOTSTRAP_NAME, CHUNKS};

/// This backend's prelude (J5.4a): what makes QuickJS-ng's errors,
/// functions' text and clock read as the reference browser's, run before
/// the bindings, which it gives the engine's stack state.
pub(super) const PRELUDE: &str = include_str!("prelude.js");
/// The name the prelude's frames carry in a stack, as its URL: one of
/// the bindings' (`bootstrap-`), which a stack leaves out.
pub(super) const PRELUDE_NAME: &str = "bootstrap-prelude";

/// Whether `url` names the bindings or the prelude, whose frames a stack
/// leaves out and which no page may import.
pub(super) fn is_bindings(url: &str) -> bool {
    url == PRELUDE_NAME || crate::bindings::is_bindings(url)
}

pub(super) use crate::natives::Budget;

/// A native's arguments as QuickJS-ng gives them, read by the table of
/// natives (`crate::natives`, J5.4b): an error QuickJS-ng's own reading
/// of a value throws is kept to be thrown as it is.
struct QuickArgs<'a, 'js> {
    ctx: &'a Ctx<'js>,
    values: &'a [Value<'js>],
    /// The realm's copied bytes, which [`ArgSource::take_bytes`] takes
    /// by token.
    stash: Option<&'a super::bytes_in::Stashed>,
    raised: Cell<Option<rquickjs::Error>>,
}

impl<'a, 'js> QuickArgs<'a, 'js> {
    fn new(
        ctx: &'a Ctx<'js>,
        values: &'a [Value<'js>],
        stash: Option<&'a super::bytes_in::Stashed>,
    ) -> Self {
        QuickArgs {
            ctx,
            values,
            stash,
            raised: Cell::new(None),
        }
    }

    fn value(&self, i: usize) -> Value<'js> {
        self.values
            .get(i)
            .cloned()
            .unwrap_or_else(|| Value::new_undefined(self.ctx.clone()))
    }

    /// `result`, its error kept to be thrown as it is.
    fn kept<T>(&self, result: rquickjs::Result<T>) -> Result<T, ArgError> {
        result.map_err(|error| {
            self.raised.set(Some(error));
            ArgError::Raised
        })
    }

    /// What the native throws for `error`.
    fn throw(&self, error: ArgError) -> rquickjs::Error {
        match error {
            ArgError::Type(message) => Exception::throw_type(self.ctx, message),
            ArgError::Internal(message) => Exception::throw_internal(self.ctx, message),
            ArgError::Raised => self.raised.take().unwrap_or(rquickjs::Error::Exception),
        }
    }

    /// `decode`'s call of the host, read from these arguments.
    fn decode(&self, decode: Decode) -> rquickjs::Result<Call> {
        decode(&Args::new(self)).map_err(|error| self.throw(error))
    }
}

impl ArgSource for QuickArgs<'_, '_> {
    fn count(&self) -> usize {
        self.values.len()
    }

    fn is_undefined(&self, i: usize) -> bool {
        self.value(i).is_undefined()
    }

    fn is_null(&self, i: usize) -> bool {
        self.value(i).is_null()
    }

    fn is_array(&self, i: usize) -> bool {
        self.value(i).is_array()
    }

    fn is_string(&self, i: usize) -> bool {
        self.value(i).is_string()
    }

    fn as_number(&self, i: usize) -> Option<f64> {
        self.value(i).as_number()
    }

    fn as_bool(&self, i: usize) -> Option<bool> {
        self.value(i).as_bool()
    }

    fn as_string(&self, i: usize) -> Result<Option<String>, ArgError> {
        match self.value(i).as_string() {
            Some(text) => self.kept(text.to_string()).map(Some),
            None => Ok(None),
        }
    }

    fn array_numbers(&self, i: usize) -> Result<Option<Vec<f64>>, ArgError> {
        let Some(array) = self.value(i).into_array() else {
            return Ok(None);
        };
        self.kept(
            array
                .iter::<Value<'_>>()
                .map(|value| value.map(|value| value.as_number().unwrap_or(0.0)))
                .collect(),
        )
        .map(Some)
    }

    fn array_strings(&self, i: usize) -> Result<Option<Vec<String>>, ArgError> {
        let Some(array) = self.value(i).into_array() else {
            return Ok(None);
        };
        self.kept(array.iter::<String>().collect()).map(Some)
    }

    fn take_bytes(&self, number: f64) -> Option<Vec<u8>> {
        super::bytes_in::token_of(number)
            .and_then(|token| self.stash.and_then(|stash| stash.borrow_mut().take(token)))
    }
}

/// Runs the bootstrap with the natives, which nothing else then holds;
/// gives its entry points, the functions the realm's tasks call (M26),
/// which a nested script's error reaches through `entries`; the module
/// loader's `state` gives the active script.
pub(super) fn install<'js, H: ScriptingHost>(
    ctx: &Ctx<'js>,
    kind: &RealmKind,
    secure: bool,
    (host, budget): (&Slot<H>, &Budget),
    entries: &Entries,
    (state, realms, entry, reach): (
        &Rc<modules::State>,
        &super::Realms<H>,
        &super::Entry,
        &Rc<super::Reach<H>>,
    ),
    console: Function<'js>,
) -> rquickjs::Result<Object<'js>> {
    let natives = Object::new(ctx.clone())?;
    natives.set("consoleMessage", console)?;
    // Whether the realm is a secure context's (M39).
    natives.set("secure", secure)?;
    // A sweep build's diagnosis of a page's null (`dump-scripts`), when
    // its process is asked for it (`MIREL_TRACE_NULLS`).
    #[cfg(feature = "dump-scripts")]
    if std::env::var_os("MIREL_TRACE_NULLS").is_some() {
        natives.set("traceNulls", true)?;
    }
    // The kind of global the bootstrap makes (M31).
    match kind {
        RealmKind::Window => natives.set("realmKind", "window")?,
        RealmKind::DevTools => natives.set("realmKind", "devtools")?,
        RealmKind::ServiceWorker => natives.set("realmKind", "serviceworker")?,
        RealmKind::DedicatedWorker { name } => {
            natives.set("realmKind", "worker")?;
            natives.set("workerName", name.as_str())?;
        }
    }
    // The nodes let go of while the realm's document is not lent (G90).
    let released = super::links_of(realms, ctx).map(|links| links.released);
    // The bytes its bindings copy for its natives (G255 step 7a).
    let stash = super::links_of(realms, ctx).map(|links| links.stash);
    if let Some(stash) = &stash {
        super::bytes_in::install(ctx, &natives, stash)?;
    }
    for &(name, decode) in NATIVES {
        let (host, budget, entries) = (host.clone(), budget.clone(), entries.clone());
        let released = released.clone();
        let stash = stash.clone();
        let state = state.clone();
        let runs_scripts = RUN_SCRIPTS.contains(&name);
        let native = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<Value<'js>> {
                if budget.exhausted.get() {
                    return Err(Exception::throw_internal(&ctx, "interrupted"));
                }
                let call = QuickArgs::new(&ctx, &args.0, stash.as_ref()).decode(decode)?;
                // No document lent: a call that needs none is answered all
                // the same, and one of a realm dropped answers as a
                // detached window's does (G90).
                if host.try_borrow().is_ok_and(|slot| slot.is_none()) {
                    if let Some(answer) = H::pure(&call) {
                        return answer.map_or_else(
                            |error| Err(throw(&ctx, &error)),
                            |answer| value(&ctx, answer),
                        );
                    }
                    if super::realm_gone(&ctx) {
                        return gone(&ctx, name);
                    }
                }
                // An object of this realm's collected in a run of another
                // realm of its agent, whose finalizer runs there while
                // this document is not lent (G90): its node is released
                // to the host when it next is, as HTML runs a registry's
                // cleanup as a task of its own realm.
                if let (Call::Released(handle), Some(released)) = (&call, &released)
                    && host.try_borrow().is_ok_and(|slot| slot.is_none())
                {
                    released.borrow_mut().push(*handle);
                    return Ok(Value::new_undefined(ctx));
                }
                let (answer, work, mutated, reacted) = with_host(&ctx, &host, |host| {
                    let answer = host.dom(call);
                    let work = host.take_work();
                    (
                        answer,
                        work,
                        host.take_mutation_wake(),
                        host.take_reaction_wake(),
                    )
                })?;
                budget.charge(work);
                sync_named(&ctx, &host, &entries)?;
                // Records were queued for mutation observers: the realm
                // queues its microtask to tell them (gap batch A).
                if mutated && let Some(entries) = entries.borrow().clone() {
                    entries
                        .restore(&ctx)?
                        .get::<_, Function<'_>>("mutationsQueued")?
                        .call::<_, ()>(())?;
                }
                // The custom element reactions the call queued are the
                // element queue of its `[CEReactions]` (D70): taken now,
                // run when it returns, after the scripts it made ready.
                if reacted {
                    reactions(&ctx, &entries, true)?;
                }
                let answer = match answer {
                    Ok(answer) => answer,
                    Err(error) => {
                        if reacted {
                            reactions(&ctx, &entries, false)?;
                        }
                        return Err(throw(&ctx, &error));
                    }
                };
                // A `write()` that opened the document implicitly erases the
                // window's and the opened nodes' listeners now, before the
                // scripts it wrote run: theirs are the new document's.
                let answer = match (name, answer) {
                    ("write", Answer::Nodes(erased)) if !erased.is_empty() => {
                        erase_opened(&ctx, &entries, &erased)?;
                        Answer::Nodes(Vec::new())
                    }
                    (_, answer) => answer,
                };
                if runs_scripts {
                    run_nested(&ctx, &host, &budget, &entries, &state)?;
                }
                if reacted {
                    reactions(&ctx, &entries, false)?;
                }
                value(&ctx, answer)
            },
        )?
        .with_name(name)?;
        natives.set(name, native)?;
    }
    // A frame of this realm's agent, its global object; `null` for one of
    // another agent (G90 phase 2), which only the cross-origin window
    // reaches. A document of the agent with no realm yet has one made
    // now, as this run first reaches it (G90 phase 3 (b)).
    let agent = realms.clone();
    let reaching = Rc::clone(reach);
    natives.set(
        "frameWindow",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, frame: f64| -> rquickjs::Result<Value<'js>> {
                if !(frame >= 0.0 && frame <= f64::from(u32::MAX)) {
                    return Ok(Value::new_null(ctx));
                }
                let frame = frame as u32;
                let found = match super::frame_global(&agent, &ctx, frame)? {
                    Some(global) => Some(global),
                    None => super::reach_frame(&reaching, &ctx, frame)?,
                };
                Ok(found.map_or_else(|| Value::new_null(ctx.clone()), Object::into_value))
            },
        )?,
    )?;
    // The frame of the realm whose run is under way, -1 for none named
    // (G90): a window's `postMessage` called from another realm of the
    // agent is that realm's post, HTML's incumbent's.
    let entered = Rc::clone(entry);
    natives.set(
        "entryFrame",
        Function::new(ctx.clone(), move || -> f64 {
            entered.get().map_or(-1.0, f64::from)
        })?,
    )?;
    // Whether a value is a node of another realm of the agent (G90).
    let others = realms.clone();
    natives.set(
        "nodeOfAgent",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, value: Value<'js>| -> rquickjs::Result<bool> {
                super::node_of_other_realm(&others, &ctx, &value)
            },
        )?,
    )?;
    // The element of frame `parent`'s document that shows frame `child`,
    // as `parent`'s realm wraps it, when `parent` is of this realm's
    // agent (G90): `frameElement`; null otherwise.
    let parents = realms.clone();
    natives.set(
        "parentFrameElement",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, parent: f64, child: f64| -> rquickjs::Result<Value<'js>> {
                if !(parent >= 0.0 && parent <= f64::from(u32::MAX)) {
                    return Ok(Value::new_null(ctx));
                }
                let Some(entries) = super::frame_entries(&parents, &ctx, parent as u32)? else {
                    return Ok(Value::new_null(ctx));
                };
                let element: Function<'js> = entries.get("frameElement")?;
                element.call((child,))
            },
        )?,
    )?;
    // Posts `args`, a `postMessage` call's arguments, to frame `frame` as
    // the realm whose run is under way posts to a frame: its window the
    // source, its objects serialized and transferred by it.
    let (entered, agent) = (Rc::clone(entry), realms.clone());
    natives.set(
        "postAsEntry",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, frame: f64, args: Value<'js>| -> rquickjs::Result<()> {
                let Some(entry) = entered.get() else {
                    return Ok(());
                };
                let Some(entries) = super::frame_entries(&agent, &ctx, entry)? else {
                    return Ok(());
                };
                let post: Function<'js> = entries.get("postToFrame")?;
                post.call::<_, Value<'js>>((frame, args))?;
                Ok(())
            },
        )?,
    )?;
    // `document.title` keeps M24's two methods of the host.
    let read = host.clone();
    natives.set(
        "title",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>| -> rquickjs::Result<String> {
                with_host(&ctx, &read, |host| host.title())
            },
        )?,
    )?;
    let write = host.clone();
    natives.set(
        "setTitle",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, title: Coerced<String>| -> rquickjs::Result<()> {
                with_host(&ctx, &write, |host| host.set_title(title.0))
            },
        )?,
    )?;
    install_errors(ctx, host, state, &natives)?;
    // The active script (HTML's GetActiveScriptOrModule), whose name a
    // timer's string is compiled with: empty for none.
    let active = state.clone();
    natives.set(
        "activeScript",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> String {
            modules::active(&ctx, 0).unwrap_or_else(|| active.current())
        })?,
    )?;
    super::wasm::install(ctx, &natives, budget)?;
    // ECMA-402's computations (D63), which never reach the host.
    install_intl(ctx, &natives)?;
    // UTF-8's, which never reach the host either.
    install_text(ctx, &natives, stash.clone())?;
    // `Date.now()`: the system's precise clock in whole milliseconds since
    // the Unix epoch, which never reaches the host.
    natives.set(
        "wallClock",
        Function::new(ctx.clone(), || -> f64 {
            // A replayed run's: the archive's time, advanced since.
            #[cfg(feature = "replay")]
            if let Some(now) = crate::replay::now_ms() {
                return now;
            }
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |since| since.as_millis() as f64)
        })?,
    )?;
    // A replayed run's seed for `Math.random`, which the prelude draws it
    // from.
    #[cfg(feature = "replay")]
    if let Some(seed) = crate::replay::next_math_seed32() {
        natives.set("replaySeed", seed)?;
    }
    // A binding chunk's function (D64), read when first asked for.
    natives.set(
        "chunk",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, name: String| -> rquickjs::Result<Function<'js>> {
                super::bytecode::chunk(&ctx, &name)
            },
        )?,
    )?;
    #[cfg(debug_assertions)]
    guard_natives(ctx, &natives)?;
    // The prelude first, which gives the bindings the engine's own stack
    // state (J5.4a).
    let prelude: Function<'js> = super::bytecode::prelude(ctx)?;
    let engine: Object<'js> = prelude.call((natives.clone(), ctx.globals()))?;
    let bootstrap: Function<'js> = super::bytecode::bootstrap(ctx)?;
    bootstrap.call::<_, Object<'js>>((natives, ctx.globals(), engine))
}

/// Debug builds: every native the bootstrap is given, wrapped so that one
/// that returns, not throwing, with an exception left pending panics,
/// naming it. An error thrown and then dropped (`unwrap_or_default` on a
/// conversion that throws) leaves its exception for whatever runs next
/// to throw, far from its cause: the fetch native's "not a string" on
/// MDN, 2026-11-18.
/// The guard is given its native as a bound argument
/// (`Function.prototype.bind`), so that the native is held in the realm's
/// heap like any value, collected with it, and called through the guard
/// after the realm drops as before: a function of a realm dropped that
/// another realm holds runs the same native as in a release build (G90).
#[cfg(debug_assertions)]
fn guard_natives<'js>(ctx: &Ctx<'js>, natives: &Object<'js>) -> rquickjs::Result<()> {
    use rquickjs::function::This;
    let names = natives
        .keys::<String>()
        .collect::<rquickjs::Result<Vec<String>>>()?;
    let bind: Function<'js> = ctx
        .globals()
        .get::<_, Object<'js>>("Function")?
        .get::<_, Object<'js>>("prototype")?
        .get("bind")?;
    for name in names {
        let Ok(native) = natives.get::<_, Function<'js>>(name.as_str()) else {
            continue;
        };
        let named = name.clone();
        let guard = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, native: Function<'js>, args: Rest<Value<'js>>| {
                // One pending before the call is not this native's: the
                // stale one QuickJS-ng's parser can leave ([`clear_stale`]).
                super::clear_stale(&ctx, super::Stale::Native);
                let result = native.call::<_, Value<'js>>((Rest(args.0),));
                if result.is_ok() && ctx.has_exception() {
                    let pending = ctx.catch();
                    panic!("the native {named} returned with an exception pending: {pending:?}");
                }
                result
            },
        )?
        .with_name(name.as_str())?;
        let guarded: Function<'js> =
            bind.call((This(guard), Value::new_undefined(ctx.clone()), native))?;
        natives.set(name.as_str(), guarded)?;
    }
    Ok(())
}

/// The natives the bootstrap reports exceptions and compiles code with
/// (M26): `describe`, a thrown value's report as the console words it
/// (its message, URL, line and column); `reportError`, such a report
/// given to the host; and `evaluate`, a string run as a classic script
/// naming a URL, what it throws thrown on (a timer's string, an event
/// handler's text, a script `importScripts` took), with the base URL its
/// `import()`s resolve against when it is not the URL.
fn install_errors<'js, H: ScriptingHost>(
    ctx: &Ctx<'js>,
    host: &Slot<H>,
    state: &Rc<modules::State>,
    natives: &Object<'js>,
) -> rquickjs::Result<()> {
    // What a structured clone cannot tell of an object by script (M31):
    // 1 a function, 2 a proxy, 3 a promise, 4 an error, else 0.
    natives.set(
        "cloneKind",
        Function::new(ctx.clone(), |value: Value<'js>| -> i32 {
            if value.is_proxy() {
                2
            } else if value.is_function() {
                1
            } else if value.is_promise() {
                3
            } else if value.is_error() {
                4
            } else {
                0
            }
        })?,
    )?;
    natives.set(
        "describe",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, value: Value<'js>| -> rquickjs::Result<Array<'js>> {
                let error = thrown(&ctx, value, "", false);
                let report = Array::new(ctx.clone())?;
                report.set(0, error.message)?;
                report.set(1, error.url)?;
                report.set(2, error.line)?;
                report.set(3, error.column)?;
                Ok(report)
            },
        )?,
    )?;
    // A rejection `unhandledrejection` did not cancel (HTML 8.1.5.7): to
    // the console as the tracker saw it, its stack's frames each
    // `[function, url, line, column]`.
    let rejecting = host.clone();
    natives.set(
        "reportRejection",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  message: String,
                  url: String,
                  line: f64,
                  column: f64,
                  frames: Array<'js>|
                  -> rquickjs::Result<()> {
                let mut stack = Vec::new();
                for frame in frames.iter::<Array<'js>>() {
                    let frame = frame?;
                    stack.push(crate::StackFrame {
                        function: frame.get(0)?,
                        url: frame.get(1)?,
                        line: frame.get::<f64>(2)? as u32,
                        column: frame.get::<f64>(3)? as u32,
                    });
                }
                with_host(&ctx, &rejecting, |host| {
                    host.report(ScriptError {
                        kind: ErrorKind::Rejection,
                        message,
                        url,
                        line: line as u32,
                        column: column as u32,
                        stack,
                    });
                })
            },
        )?,
    )?;
    let reporting = host.clone();
    natives.set(
        "reportError",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  message: String,
                  url: String,
                  line: f64,
                  column: f64|
                  -> rquickjs::Result<()> {
                with_host(&ctx, &reporting, |host| {
                    host.report(ScriptError {
                        kind: ErrorKind::Exception,
                        message,
                        url,
                        line: line as u32,
                        column: column as u32,
                        stack: Vec::new(),
                    });
                })
            },
        )?,
    )?;
    let state = state.clone();
    natives.set(
        "evaluate",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  source: String,
                  url: String,
                  base: rquickjs::function::Opt<String>|
                  -> rquickjs::Result<Value<'js>> {
                let Some(base) = base.0 else {
                    return evaluate(&ctx, &source, &url, 1)
                        .map_err(|caught| rethrow(&ctx, caught));
                };
                let outer = state.current();
                let replaced = state.note(&url, Referrer { base, options: 0 });
                state.ran(&url);
                let result = evaluate(&ctx, &source, &url, 1);
                state.ran(&outer);
                if let Some(replaced) = replaced {
                    state.note(&url, replaced);
                }
                result.map_err(|caught| rethrow(&ctx, caught))
            },
        )?,
    )?;
    Ok(())
}

/// Throws again what was caught, as it was: an exception the budget's
/// stop made goes on uncatchable.
fn rethrow<'js>(ctx: &Ctx<'js>, caught: CaughtError<'js>) -> rquickjs::Error {
    match caught {
        CaughtError::Exception(exception) => ctx.throw(exception.into_value()),
        CaughtError::Value(value) => ctx.throw(value),
        CaughtError::Error(error) => error,
    }
}

/// Runs the scripts the host has ready to run now, each nested in the
/// running script (HTML: before the call that made it ready returns),
/// its errors the page's, reported as a script's are (M26). A run past
/// its budget is stopped whole.
/// Gives the bootstrap the window's named properties that came or went
/// (gap batch A, D44), if any did: `namedSync(reset, [name, came, ...])`.
pub(super) fn sync_named<'js, H: ScriptingHost>(
    ctx: &Ctx<'js>,
    host: &Slot<H>,
    entries: &Entries,
) -> rquickjs::Result<()> {
    // Not before the bootstrap has made its entry points.
    let Some(entries) = entries.borrow().clone() else {
        return Ok(());
    };
    let Some((reset, changes)) = with_host(ctx, host, |host| host.take_named_changes())? else {
        return Ok(());
    };
    let list = Array::new(ctx.clone())?;
    for (i, (name, came)) in changes.iter().enumerate() {
        list.set(2 * i, rquickjs::String::from_str(ctx.clone(), name)?)?;
        list.set(2 * i + 1, *came)?;
    }
    entries
        .restore(ctx)?
        .get::<_, Function<'_>>("namedSync")?
        .call::<_, ()>((reset, list))
}

/// The custom element reactions a call queued (D70): taken into an
/// element queue of their own (`start`), or that queue run.
fn reactions<'js>(ctx: &Ctx<'js>, entries: &Entries, start: bool) -> rquickjs::Result<()> {
    if let Some(entries) = entries.borrow().clone() {
        entries
            .restore(ctx)?
            .get::<_, Function<'_>>("reactionsQueued")?
            .call::<_, ()>((start,))?;
    }
    Ok(())
}

/// The bootstrap's erasing of what `document.write()`'s implicit open
/// opened (HTML 8.4.2.1): the window's listeners and those of `erased`,
/// as `document.open()` erases them, before the written scripts run.
fn erase_opened(ctx: &Ctx<'_>, entries: &Entries, erased: &[Handle]) -> rquickjs::Result<()> {
    let Some(entries) = entries.borrow().clone() else {
        return Ok(());
    };
    let handles = Array::new(ctx.clone())?;
    for (at, handle) in erased.iter().enumerate() {
        handles.set(at, handle.0 as f64)?;
    }
    entries
        .restore(ctx)?
        .get::<_, Function<'_>>("eraseOpened")?
        .call::<_, ()>((handles,))
}

fn run_nested<'js, H: ScriptingHost>(
    ctx: &Ctx<'js>,
    host: &Slot<H>,
    budget: &Budget,
    entries: &Entries,
    state: &modules::State,
) -> rquickjs::Result<()> {
    loop {
        let Some(script) = with_host(ctx, host, |host| host.take_script())? else {
            // What a write put in may stop for a custom element its
            // definition constructs, or for the reactions its insertion
            // queued (D70), before it parses on.
            let (construct, reacted) = with_host(ctx, host, |host| {
                (host.take_construct(), host.take_reaction_wake())
            })?;
            if let Some((name, is)) = construct {
                if let Some(entries) = entries.borrow().clone() {
                    entries
                        .restore(ctx)?
                        .get::<_, Function<'_>>("constructNested")?
                        .call::<_, ()>((name, is))?;
                }
                continue;
            }
            if reacted {
                reactions(ctx, entries, true)?;
                reactions(ctx, entries, false)?;
                continue;
            }
            return Ok(());
        };
        // The script it runs in is the active one again after it, an
        // inline one's record with it.
        let outer = state.current();
        let base = match script.base.is_empty() {
            true => script.url.clone(),
            false => script.base.clone(),
        };
        let options = script.options;
        let replaced = state.note(&script.url, Referrer { base, options });
        state.ran(&script.url);
        let result = evaluate(ctx, &script.source, &script.url, script.line);
        state.ran(&outer);
        if let Some(replaced) = replaced {
            state.note(&script.url, replaced);
        }
        let caught = match result {
            Ok(_) => None,
            // A script stopped by the budget is no error of its own: the
            // stop, uncatchable, goes on up through the script it is
            // nested in, which is stopped too.
            Err(caught) if budget.exhausted.get() => {
                with_host(ctx, host, |host| host.script_ran())?;
                return Err(rethrow(ctx, caught));
            }
            Err(caught) => Some(report(
                ctx,
                entries,
                &budget.exhausted,
                caught,
                &script.url,
                false,
            )),
        };
        with_host(ctx, host, |host| {
            if let Some(error) = caught {
                host.report(error);
            }
            host.script_ran();
        })?;
    }
}

/// `Intl`'s natives (D63), from the engine-neutral table (J5.5a): pure
/// computation, which never reaches the host, its formatters kept per
/// realm.
fn install_intl<'js>(ctx: &Ctx<'js>, natives: &Object<'js>) -> rquickjs::Result<()> {
    let cache: Rc<RefCell<crate::intl::Cache>> = Rc::default();
    for &(name, native) in INTL_NATIVES {
        let cache = cache.clone();
        let function = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<Value<'js>> {
                let source = QuickArgs::new(&ctx, &args.0, None);
                let answer = native(&Args::new(&source), &mut cache.borrow_mut());
                match answer {
                    Ok(answer) => value(&ctx, answer),
                    Err(IntlError::Arg(error)) => Err(source.throw(error)),
                    Err(IntlError::Range(message)) => Err(Exception::throw_range(&ctx, &message)),
                }
            },
        )?;
        natives.set(name, function)?;
    }
    Ok(())
}

/// UTF-8's natives (`crate::natives::TEXT_NATIVES`): computed here, the
/// bytes they decode taken by the stash's token.
fn install_text<'js>(
    ctx: &Ctx<'js>,
    natives: &Object<'js>,
    stash: Option<super::bytes_in::Stashed>,
) -> rquickjs::Result<()> {
    for &(name, native) in TEXT_NATIVES {
        let stash = stash.clone();
        let function = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<Value<'js>> {
                let source = QuickArgs::new(&ctx, &args.0, stash.as_ref());
                match native(&Args::new(&source)) {
                    Ok(answer) => value(&ctx, answer),
                    Err(error) => Err(source.throw(error)),
                }
            },
        )?;
        natives.set(name, function)?;
    }
    Ok(())
}

/// An answer as a script's value.
fn value<'js>(ctx: &Ctx<'js>, answer: Answer) -> rquickjs::Result<Value<'js>> {
    let handle = |handle: Handle| Value::new_float(ctx.clone(), handle.0 as f64);
    Ok(match answer {
        Answer::Nothing => Value::new_undefined(ctx.clone()),
        Answer::Bool(value) => Value::new_bool(ctx.clone(), value),
        Answer::Number(value) => Value::new_number(ctx.clone(), value),
        Answer::Node(Some(node)) => handle(node),
        Answer::Node(None) | Answer::MaybeString(None) => Value::new_null(ctx.clone()),
        Answer::Nodes(nodes) => {
            let array = Array::new(ctx.clone())?;
            for (i, node) in nodes.into_iter().enumerate() {
                array.set(i, handle(node))?;
            }
            array.into_value()
        }
        Answer::String(text) | Answer::MaybeString(Some(text)) => {
            rquickjs::String::from_str(ctx.clone(), &text)?.into_value()
        }
        Answer::Fetched(None) => Value::new_null(ctx.clone()),
        Answer::Fetched(Some(answer)) => crate::quickjs::answer_object(ctx, &answer)?.into_value(),
        Answer::Numbers(numbers) => {
            let array = Array::new(ctx.clone())?;
            for (i, number) in numbers.into_iter().enumerate() {
                array.set(i, number)?;
            }
            array.into_value()
        }
        Answer::Pins(pins) => {
            let array = Array::new(ctx.clone())?;
            for (i, (node, connected)) in pins.into_iter().enumerate() {
                array.set(2 * i, handle(node))?;
                array.set(2 * i + 1, connected)?;
            }
            array.into_value()
        }
        Answer::Strings(texts) => {
            let array = Array::new(ctx.clone())?;
            for (i, text) in texts.iter().enumerate() {
                array.set(i, rquickjs::String::from_str(ctx.clone(), text)?)?;
            }
            array.into_value()
        }
        Answer::Bytes(bytes) => rquickjs::ArrayBuffer::new(ctx.clone(), bytes)?.into_value(),
        Answer::Pair(text, bytes) => {
            let array = Array::new(ctx.clone())?;
            array.set(0, rquickjs::String::from_str(ctx.clone(), &text)?)?;
            array.set(1, rquickjs::ArrayBuffer::new(ctx.clone(), bytes)?)?;
            array.into_value()
        }
    })
}

/// The natives a realm dropped (its frame removed or navigated from) answers
/// with nothing: a cleanup of what went with its document, a timer that
/// never fires (the bootstrap gives the script its id, as a detached
/// window's `setTimeout` does), a report no one reads.
const GONE_NOTHING: &[&str] = &[
    "setTimer",
    "clearTimer",
    "released",
    "consoleMessage",
    "abortFetch",
    "dropRange",
    "dropIterator",
    "mutationDisconnect",
    "resizeUnobserve",
    "intersectionUnobserve",
    "mediaForget",
    "blobUrlRevoke",
    "portClose",
    "workerTerminate",
    "frameSweep",
    "devtoolsSend",
    "idbWake",
];

/// The natives a realm dropped refuses with a `TypeError`: those of
/// promise-returning calls, whose bootstrap code gives the script a
/// promise rejected with it, as a detached window's `fetch()` rejects; and
/// a URL resolved against the gone document (a request's, first).
const GONE_REJECTED: &[&str] = &[
    "resolveUrl",
    "resolveUrlUtf8",
    "resolveUrlFromDocument",
    "fetch",
    "fetchNow",
    "caches",
    "idb",
    "serviceWorker",
    "storageUsage",
    "media",
    "audio",
    "gpu",
    "importScript",
];

/// What the native `name` of a realm dropped answers (G90), its document
/// gone, its function held by another realm of its agent (an `iframe`
/// made, its window's `URL` or `fetch` taken, the `iframe` removed): as
/// a detached window's does, by kind. A call that needs no document is
/// answered before this (`ScriptingHost::pure`); a cleanup or a timer
/// does nothing ([`GONE_NOTHING`]); a promise-returning call throws a
/// `TypeError` its promise rejects with ([`GONE_REJECTED`]); the rest
/// throw `InvalidStateError`, where the reference browser's detached
/// document may still answer. Never the internal error of a document not
/// lent, which counts as an alarm (`take_unlent_calls`).
fn gone<'js>(ctx: &Ctx<'js>, name: &str) -> rquickjs::Result<Value<'js>> {
    if GONE_NOTHING.contains(&name) {
        return Ok(Value::new_undefined(ctx.clone()));
    }
    if GONE_REJECTED.contains(&name) {
        let message = match name {
            "fetch" | "fetchNow" => "Failed to fetch",
            _ => "The window's document is no longer active.",
        };
        return Err(Exception::throw_type(ctx, message));
    }
    Err(super::gone_error(ctx))
}

/// Throws the exception a failed call is: one of ECMAScript's errors,
/// or a `DOMException` of the realm's own class, whatever a page did to
/// the global one.
pub(super) fn throw(ctx: &Ctx<'_>, error: &DomError) -> rquickjs::Error {
    match error.name {
        "TypeError" => Exception::throw_type(ctx, &error.message),
        "RangeError" => Exception::throw_range(ctx, &error.message),
        name => Exception::throw_dom(ctx, name, &error.message),
    }
}

#[cfg(test)]
mod tests {
    use rquickjs::{Array, Context, Runtime, Value};

    use super::{Args, NATIVES, QuickArgs};
    use crate::Call;

    /// Bytes by token: taken once; a token taken, never held or no whole
    /// number is an internal error, never a read; a string as before.
    #[test]
    fn bytes_by_token_are_taken_once() {
        let runtime = Runtime::new().expect("a runtime");
        let context = Context::full(&runtime).expect("a context");
        context.with(|ctx| {
            let stash = super::super::bytes_in::Stashed::default();
            let token = stash.borrow_mut().put(vec![7, 8]).expect("held");
            let number = |n: f64| Value::new_number(ctx.clone(), n);
            fn read<'js>(
                ctx: &rquickjs::Ctx<'js>,
                values: &[Value<'js>],
                stash: Option<&super::super::bytes_in::Stashed>,
            ) -> Option<Option<Vec<u8>>> {
                let args = QuickArgs::new(ctx, values, stash);
                let got = Args::new(&args).bytes(0).map_err(|e| args.throw(e));
                if got.is_err() {
                    assert!(ctx.has_exception());
                    let _ = ctx.catch();
                }
                got.ok()
            }
            let held = [number(f64::from(token))];
            assert_eq!(read(&ctx, &held, Some(&stash)), Some(Some(vec![7, 8])));
            assert_eq!(read(&ctx, &held, Some(&stash)), None);
            assert_eq!(read(&ctx, &[number(99.0)], Some(&stash)), None);
            assert_eq!(read(&ctx, &[number(0.5)], Some(&stash)), None);
            let other = stash.borrow_mut().put(vec![1]).expect("held");
            assert_eq!(read(&ctx, &[number(f64::from(other))], None), None);
            let text = rquickjs::String::from_str(ctx.clone(), "\u{1}\u{ff}")
                .expect("a string")
                .into_value();
            assert_eq!(read(&ctx, &[text], Some(&stash)), Some(Some(vec![1, 255])));
            assert_eq!(
                read(&ctx, &[Value::new_null(ctx.clone())], Some(&stash)),
                Some(None)
            );
        });
    }

    /// `fetch`'s native given the arguments a script's `fetch()` gives
    /// (no destination) and an XHR's `send()` gives (no integrity either):
    /// decoded, and no exception left behind (one left pending surfaced
    /// later in whatever ran next, as "not a string" on MDN and
    /// Cloudflare's consent banner).
    #[test]
    fn a_fetch_without_its_last_arguments_leaves_no_exception() {
        let runtime = Runtime::new().expect("a runtime");
        let context = Context::full(&runtime).expect("a context");
        context.with(|ctx| {
            let decode = NATIVES
                .iter()
                .find(|(name, _)| *name == "fetch")
                .expect("the fetch native")
                .1;
            let text = |s: &str| {
                rquickjs::String::from_str(ctx.clone(), s)
                    .expect("a string")
                    .into_value()
            };
            let mut values: Vec<Value<'_>> = vec![
                Value::new_int(ctx.clone(), 7),
                text("GET"),
                text("https://example.com/"),
                Array::new(ctx.clone()).expect("an array").into_value(),
                Value::new_null(ctx.clone()),
                text("cors"),
                text("same-origin"),
                text("follow"),
                Value::new_bool(ctx.clone(), false),
                text("default"),
                text("about:client"),
                text(""),
                text(""),
                text(""),
            ];
            for given in [14, 13] {
                values.truncate(given);
                let args = QuickArgs::new(&ctx, &values, None);
                let Ok(Call::Fetch(call)) = args.decode(decode) else {
                    panic!("{given} arguments: not decoded");
                };
                assert_eq!(
                    (call.integrity.as_str(), call.destination.as_str()),
                    ("", "")
                );
                assert!(!ctx.has_exception(), "{given} arguments: an exception left");
            }
            // A destination that is there but no string is refused, as ever.
            values.push(text(""));
            values.push(Value::new_int(ctx.clone(), 1));
            let args = QuickArgs::new(&ctx, &values, None);
            assert!(args.decode(decode).is_err());
            assert!(ctx.has_exception());
            let _ = ctx.catch();
        });
    }
}
