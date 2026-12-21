//! A dedicated worker's realm (M31, HTML section 10.2): its global as
//! the reference browser has it (scratchpad m31 `w-scope.js`, Chrome
//! 154), the window's interfaces left out, and the stop flag that
//! `terminate()` sets; on each engine of the build (J5.6d).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use crate::tests::{Recorder, logged, script};
use crate::{ErrorKind, Limits, QuickJs, Realm, RealmKind, ScriptEngine};

/// The engines of the build: QuickJS-ng, and MirelJS with its feature.
const ENGINES: &[&str] = &[
    "quickjs",
    #[cfg(feature = "mireljs")]
    "mireljs",
];

/// A worker's realm on `engine`.
fn worker(engine: &str, stop: Option<Arc<AtomicBool>>) -> Box<dyn Realm<Recorder>> {
    let kind = RealmKind::DedicatedWorker {
        name: "probe".to_owned(),
    };
    match engine {
        #[cfg(feature = "mireljs")]
        "mireljs" => crate::mireljs::MirelJs.realm_of(kind, Limits::worker(), stop),
        _ => QuickJs.realm_of(kind, Limits::worker(), stop),
    }
    .expect("a realm")
}

/// The console's lines after running `source` in a worker's realm: the
/// same on each engine.
fn in_worker(source: &str) -> Vec<String> {
    let mut lines = ENGINES.iter().map(|&engine| {
        let mut realm = worker(engine, None);
        let mut host = Recorder::default();
        realm.run(&script(source), &mut host).expect("it runs");
        assert!(realm.checkpoint(&mut host).is_empty(), "{engine}");
        let lines: Vec<String> = host.console.into_iter().map(|(_, text)| text).collect();
        (engine, lines)
    });
    let (_, first) = lines.next().expect("an engine");
    for (engine, other) in lines {
        assert_eq!(other, first, "{engine} differs from quickjs");
    }
    first
}

#[track_caller]
fn check(lines: &[String], want: &[&str]) {
    for line in want {
        assert!(lines.iter().any(|l| l == line), "no {line:?} in {lines:#?}");
    }
}

/// The probe's look at the global, as `w-scope.js` takes it.
const SCOPE: &str = r#"
var chain = [];
for (var p = Object.getPrototypeOf(self); p; p = Object.getPrototypeOf(p)) {
  chain.push(p.constructor ? p.constructor.name : "?");
}
console.log("self=" + String(self));
console.log("chain=" + chain.join(","));
var names = ["fetch", "XMLHttpRequest", "OffscreenCanvas", "structuredClone", "WebAssembly",
  "document", "window", "Blob", "File", "URLSearchParams", "ImageData", "Path2D",
  "createImageBitmap", "queueMicrotask", "reportError", "setTimeout", "setInterval", "atob",
  "btoa", "performance", "name", "DOMException", "Event", "EventTarget", "MessageEvent",
  "ErrorEvent", "CustomEvent", "DOMMatrix", "DOMPoint", "ImageBitmap",
  "OffscreenCanvasRenderingContext2D", "CanvasGradient", "CanvasPattern", "TextMetrics",
  "FormData", "Headers", "Request", "Response", "AbortController", "localStorage",
  "sessionStorage", "onmessage", "onmessageerror", "onerror", "onlanguagechange", "onoffline",
  "ononline", "onrejectionhandled", "onunhandledrejection", "WorkerGlobalScope",
  "DedicatedWorkerGlobalScope", "SharedArrayBuffer", "alert", "print", "getComputedStyle",
  "HTMLElement", "Node", "Image", "Window", "Location", "Navigator", "Storage", "UIEvent",
  "MouseEvent", "CanvasRenderingContext2D", "HTMLCanvasElement", "importScripts", "location",
  "navigator", "WorkerLocation", "WorkerNavigator", "Worker", "postMessage", "close",
  "MessageChannel", "MessagePort"];
for (var i = 0; i < names.length; i++) {
  console.log("typeof " + names[i] + "=" + typeof self[names[i]]);
}
var where = function (n) {
  var o = self;
  var d;
  while (o && !(d = Object.getOwnPropertyDescriptor(o, n))) {
    o = Object.getPrototypeOf(o);
  }
  return d ? (o.constructor ? o.constructor.name : "own") + ":" +
    Object.keys(d).sort().join(",") : "none";
};
var own = ["onmessage", "self", "name", "onerror", "performance", "location", "navigator",
  "importScripts", "postMessage", "close"];
for (var j = 0; j < own.length; j++) {
  console.log("where " + own[j] + "=" + where(own[j]));
}
console.log("name=" + self.name);
console.log("self is global=" + (self === globalThis));
try { setTimeout(); } catch (e) { console.log("setTimeout=" + e.message); }
try { structuredClone(self); } catch (e) { console.log("clone self=" + e.message); }
try { new WorkerGlobalScope(); } catch (e) { console.log("construct=" + e.message); }
"#;

#[test]
fn a_workers_global_is_as_the_reference_browser_has_it() {
    let lines = in_worker(SCOPE);
    let mut want = vec![
        "self=[object DedicatedWorkerGlobalScope]",
        "chain=DedicatedWorkerGlobalScope,WorkerGlobalScope,EventTarget,Object",
        "where onmessage=DedicatedWorkerGlobalScope:configurable,enumerable,get,set",
        "where self=WorkerGlobalScope:configurable,enumerable,get,set",
        "where name=DedicatedWorkerGlobalScope:configurable,enumerable,get,set",
        "where onerror=WorkerGlobalScope:configurable,enumerable,get,set",
        "where performance=WorkerGlobalScope:configurable,enumerable,get,set",
        "where location=WorkerGlobalScope:configurable,enumerable,get,set",
        "where navigator=WorkerGlobalScope:configurable,enumerable,get,set",
        "where importScripts=WorkerGlobalScope:configurable,enumerable,value,writable",
        "where postMessage=DedicatedWorkerGlobalScope:configurable,enumerable,value,writable",
        "where close=DedicatedWorkerGlobalScope:configurable,enumerable,value,writable",
        "name=probe",
        "self is global=true",
        "setTimeout=Failed to execute 'setTimeout' on 'WorkerGlobalScope': \
         1 argument required, but only 0 present.",
        "clone self=Failed to execute 'structuredClone' on 'WorkerGlobalScope': \
         #<DedicatedWorkerGlobalScope> could not be cloned.",
        "construct=Failed to construct 'WorkerGlobalScope': Illegal constructor",
    ];
    let typeofs = [
        ("fetch", "function"),
        ("XMLHttpRequest", "function"),
        ("OffscreenCanvas", "function"),
        ("structuredClone", "function"),
        ("WebAssembly", "object"),
        ("document", "undefined"),
        ("window", "undefined"),
        ("Blob", "function"),
        ("File", "function"),
        ("URLSearchParams", "function"),
        ("ImageData", "function"),
        ("Path2D", "function"),
        ("createImageBitmap", "function"),
        ("queueMicrotask", "function"),
        ("reportError", "function"),
        ("setTimeout", "function"),
        ("setInterval", "function"),
        ("atob", "function"),
        ("btoa", "function"),
        ("performance", "object"),
        ("name", "string"),
        ("DOMException", "function"),
        ("Event", "function"),
        ("EventTarget", "function"),
        ("MessageEvent", "function"),
        ("ErrorEvent", "function"),
        ("CustomEvent", "function"),
        ("DOMMatrix", "function"),
        ("DOMPoint", "function"),
        ("ImageBitmap", "function"),
        ("OffscreenCanvasRenderingContext2D", "function"),
        ("CanvasGradient", "function"),
        ("CanvasPattern", "function"),
        ("TextMetrics", "function"),
        ("FormData", "function"),
        ("Headers", "function"),
        ("Request", "function"),
        ("Response", "function"),
        ("AbortController", "function"),
        ("localStorage", "undefined"),
        ("sessionStorage", "undefined"),
        ("onmessage", "object"),
        ("onmessageerror", "object"),
        ("onerror", "object"),
        ("onlanguagechange", "object"),
        ("onoffline", "undefined"),
        ("ononline", "undefined"),
        ("onrejectionhandled", "object"),
        ("onunhandledrejection", "object"),
        ("WorkerGlobalScope", "function"),
        ("DedicatedWorkerGlobalScope", "function"),
        ("SharedArrayBuffer", "undefined"),
        ("alert", "undefined"),
        ("print", "undefined"),
        ("getComputedStyle", "undefined"),
        ("HTMLElement", "undefined"),
        ("Node", "undefined"),
        // The window's own, which the probe did not ask about.
        ("Image", "undefined"),
        ("Window", "undefined"),
        ("Location", "undefined"),
        ("Navigator", "undefined"),
        ("Storage", "undefined"),
        ("UIEvent", "undefined"),
        ("MouseEvent", "undefined"),
        ("CanvasRenderingContext2D", "undefined"),
        ("HTMLCanvasElement", "undefined"),
        ("importScripts", "function"),
        ("location", "object"),
        ("navigator", "object"),
        ("WorkerLocation", "function"),
        ("WorkerNavigator", "function"),
        ("Worker", "function"),
        ("postMessage", "function"),
        ("close", "function"),
        ("MessageChannel", "function"),
        ("MessagePort", "function"),
    ];
    let typeofs: Vec<String> = typeofs
        .iter()
        .map(|(name, kind)| format!("typeof {name}={kind}"))
        .collect();
    want.extend(typeofs.iter().map(String::as_str));
    check(&lines, &want);
}

#[test]
fn a_windows_global_has_no_workers_interfaces() {
    let lines = logged(
        "console.log(typeof WorkerGlobalScope, typeof DedicatedWorkerGlobalScope, \
         self === window, String(self), typeof document, typeof Image, \
         typeof WorkerLocation, typeof importScripts, typeof Worker)",
    );
    assert_eq!(
        lines,
        ["undefined undefined true [object Window] object function undefined undefined function"]
    );
}

#[test]
fn a_workers_realm_has_no_step_budget_but_stops_when_told() {
    assert_eq!(Limits::worker().steps, u32::MAX);
    for &engine in ENGINES {
        let stop = Arc::new(AtomicBool::new(false));
        let mut realm = worker(engine, Some(stop.clone()));
        let mut host = Recorder::default();
        let setter = {
            let stop = stop.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(20));
                stop.store(true, Ordering::Relaxed);
            })
        };
        let error = realm
            .run(&script("for (var i = 0; i < 1e9; i++) {}"), &mut host)
            .expect_err("it is stopped");
        assert_eq!(error.kind, ErrorKind::Budget, "{engine}");
        setter.join().expect("the setter ends");
    }
}

#[test]
fn a_workers_name_is_replaceable() {
    // As a test's `for (var name in ...)` sets it.
    let lines = in_worker("name = 'mine'; console.log(name, self.name);");
    assert_eq!(lines, ["mine mine"]);
}

/// A look at `queueMicrotask`: where it is, its shape, its refusals and
/// its order among promise jobs.
const MICROTASK: &str = "var d = Object.getOwnPropertyDescriptor(self, 'queueMicrotask'); \
     var proto = typeof WorkerGlobalScope === 'function' \
       && !!Object.getOwnPropertyDescriptor(WorkerGlobalScope.prototype, 'queueMicrotask'); \
     var order = []; Promise.resolve().then(() => order.push('p1')); \
     queueMicrotask(() => order.push('q1')); Promise.resolve().then(() => order.push('p2')); \
     console.log(!!d, d ? [d.writable, d.enumerable, d.configurable].join(' ') : '-', proto, \
       queueMicrotask.name, queueMicrotask.length, String(queueMicrotask)); \
     for (const f of [() => queueMicrotask(1), () => queueMicrotask()]) \
       { try { f(); } catch (e) { console.log(e.name + ': ' + e.message); } } \
     Promise.resolve().then(() => {}).then(() => console.log(order.join(' ')));";

/// `queueMicrotask` as Chrome 158.0.8127.108 has it (the j56d probe), the
/// bindings' own on each engine (J5.6d): a window's own and enumerable, a
/// worker's on `WorkerGlobalScope.prototype`, refusing in Web IDL's words,
/// in order with promise jobs.
#[test]
fn queue_microtask_is_the_reference_browsers() {
    let native = "queueMicrotask 1 function queueMicrotask() { [native code] }";
    let refusals = |iface: &str| {
        [
            format!(
                "TypeError: Failed to execute 'queueMicrotask' on '{iface}': \
                 parameter 1 is not of type 'Function'."
            ),
            format!(
                "TypeError: Failed to execute 'queueMicrotask' on '{iface}': \
                 1 argument required, but only 0 present."
            ),
        ]
    };
    let [not_function, none] = refusals("Window");
    assert_eq!(
        logged(MICROTASK),
        [
            format!("true true true true false {native}"),
            not_function,
            none,
            "p1 q1 p2".to_owned(),
        ]
    );
    let [not_function, none] = refusals("WorkerGlobalScope");
    assert_eq!(
        in_worker(MICROTASK),
        [
            format!("false - true {native}"),
            not_function,
            none,
            "p1 q1 p2".to_owned(),
        ]
    );
}

/// UTF-8 as a body's `text()` and `json()`, a Blob's `text()` and
/// `TextEncoder` give it, the crate's natives on each engine: each
/// ill-formed subsequence one U+FFFD, a leading byte order mark dropped
/// and a second kept, a lone surrogate written as U+FFFD, as Chrome
/// 158.0.8127.108 gives them (the j56e probe).
#[test]
fn utf8_is_the_reference_browsers() {
    let lines = in_worker(
        "var cases = [[0x61, 0xf0, 0x80, 0x80, 0x62], [0xe2, 0x82], [0xed, 0xa0, 0x80], \
           [0xef, 0xbb, 0xbf, 0x68, 0x69], [0xef, 0xbb, 0xbf, 0xef, 0xbb, 0xbf, 0x21], \
           [0xc0, 0xaf, 0xf5, 0x41], [0xf4, 0x90, 0x80, 0x80], \
           [0xe2, 0x82, 0xac, 0xf0, 0x9f, 0x98, 0x80], [0x80, 0xbf, 0xfe, 0xff]]; \
         var codes = (s) => Array.from(s, (c) => c.codePointAt(0) > 0xffff \
           ? [c.charCodeAt(0), c.charCodeAt(1)].map((u) => u.toString(16)).join(' ') \
           : c.charCodeAt(0).toString(16)).join(' '); \
         Promise.all(cases.map((b) => Promise.all([new Response(new Uint8Array(b)).text(), \
             new Blob([new Uint8Array(b)]).text()]))) \
           .then((all) => all.forEach(([t, u]) => console.log(codes(t) + (t === u ? '' : ' blob ' + codes(u))))); \
         ['a\\ud800b', '\\udc00', '\\ud83d\\ude00', '\\u20ac', 'x\\ud800'] \
           .forEach((s) => console.log(Array.from(new TextEncoder().encode(s)).join(','))); \
         new Response('{\"a\":\"\\u20ac\"}').json().then((v) => console.log('json ' + codes(v.a)));",
    );
    assert_eq!(
        lines,
        [
            "97,239,191,189,98",
            "239,191,189",
            "240,159,152,128",
            "226,130,172",
            "120,239,191,189",
            "json 20ac",
            "61 fffd fffd fffd 62",
            "fffd",
            "fffd fffd fffd",
            "68 69",
            "feff 21",
            "fffd fffd fffd 41",
            "fffd fffd fffd fffd",
            "20ac d83d de00",
            "fffd fffd fffd fffd",
        ]
    );
}
