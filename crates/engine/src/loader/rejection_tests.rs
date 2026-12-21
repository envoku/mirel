//! Rejected promises (HTML section 8.1.5.7, the lead 2026-12-05):
//! `PromiseRejectionEvent`, `unhandledrejection` fired in a task after
//! the checkpoint that found the rejection, the console's report only
//! when no listener canceled it, and `rejectionhandled` for one handled
//! after it was told of. core-js takes a browser without the interface
//! for one whose Promise is broken, and puts its own in its place.

use crate::testing::*;

/// `script` run in a page, scripting on; the console's lines up to
/// `done`.
fn run(script: &str) -> Vec<String> {
    let page = format!("<!doctype html><script>{script}</script>");
    let server = serve(move |path| (path == "/page.html").then(|| html(&page)));
    let mut tab = Tab::new();
    tab.engine.set_scripting(true);
    tab.engine.navigate(server.url("/page.html"));
    tab.run_until(|lines| lines.iter().any(|l| l == "done"))
}

#[test]
fn a_promise_rejection_event_is_made_as_webidl_has_it() {
    let lines = run("const p = Promise.resolve(1);
         const e = new PromiseRejectionEvent('x', {promise: p, reason: 7});
         console.log([typeof PromiseRejectionEvent, e.promise === p, e.reason, e.cancelable,
           e instanceof Event, Object.prototype.toString.call(e)].join(' '));
         const none = new PromiseRejectionEvent('x', {promise: p});
         console.log('no reason ' + none.reason);
         for (const bad of [() => new PromiseRejectionEvent('x'),
             () => new PromiseRejectionEvent('x', {}),
             () => new PromiseRejectionEvent('x', {promise: 1})]) {
           try { bad(); console.log('no throw'); }
           catch (err) { console.log(err.constructor.name + ': ' + err.message); }
         }
         console.log('done');");
    let read = "Failed to construct 'PromiseRejectionEvent': \
                Failed to read the 'promise' property from 'PromiseRejectionEventInit': ";
    assert_eq!(
        lines,
        [
            "function true 7 false true [object PromiseRejectionEvent]".to_owned(),
            "no reason undefined".to_owned(),
            "TypeError: Failed to construct 'PromiseRejectionEvent': \
             2 arguments required, but only 1 present."
                .to_owned(),
            format!("TypeError: {read}Required member is undefined."),
            format!("TypeError: {read}The provided value is not of type 'object'."),
            "done".to_owned(),
        ]
    );
}

#[test]
fn an_unhandled_rejection_fires_after_the_checkpoint_and_a_cancel_keeps_it_quiet() {
    let lines = run("const order = [];
         const kept = {};
         addEventListener('unhandledrejection', (e) => {
           order.push('event ' + e.reason + ' ' + e.cancelable + ' ' +
             (e instanceof PromiseRejectionEvent) + ' ' + (e.promise === kept[e.reason]) +
             ' ' + e.isTrusted);
           if (e.reason === 'quiet') e.preventDefault();
         });
         kept.quiet = Promise.reject('quiet');
         kept.loud = Promise.reject('loud');
         // Handled by a task that runs before the one that would tell
         // of it: never told of.
         let timed;
         setTimeout(() => timed.catch(() => {}), 0);
         timed = Promise.reject('timer');
         // Handled in the same task, or by a microtask: never told of.
         Promise.reject('caught').catch(() => {});
         const later = Promise.reject('micro');
         queueMicrotask(() => later.catch(() => {}));
         queueMicrotask(() => order.push('microtask'));
         setTimeout(() => { console.log(order.join(', ')); console.log('done'); }, 100);");
    assert_eq!(
        lines,
        [
            "Uncaught (in promise) loud".to_owned(),
            "microtask, event quiet true true true true, event loud true true true true".to_owned(),
            "done".to_owned(),
        ]
    );
}

#[test]
fn a_rejection_handled_after_it_was_told_of_fires_rejectionhandled() {
    let lines = run("addEventListener('unhandledrejection', (e) => {
           console.log('unhandled ' + e.reason);
           setTimeout(() => e.promise.catch(() => {}), 0);
         });
         addEventListener('rejectionhandled', (e) => {
           console.log('handled ' + e.reason + ' ' + e.cancelable + ' ' +
             (e instanceof PromiseRejectionEvent));
           console.log('done');
         });
         onunhandledrejection = () => console.log('handler attribute');
         Promise.reject('r');");
    assert_eq!(
        lines,
        [
            "unhandled r",
            "handler attribute",
            "Uncaught (in promise) r",
            "handled r false true",
            "done"
        ]
    );
}

/// core-js 3.9's test of a browser's Promise (its `es.promise`): native
/// by its source, then broken unless `PromiseRejectionEvent` is there.
/// Taken broken, its own Promise replaces the page's, and the native
/// `then` it wraps throws "Promise object expected" (The Verge).
#[test]
fn core_js_takes_the_native_promise() {
    let lines = run(r"const NativePromise = Promise;
         const v8 = +((/Chrome\/(\d+)/.exec(navigator.userAgent) || [0, 0])[1]);
         const source = Function.prototype.toString.call(NativePromise);
         let forced = false;
         if (source === String(NativePromise)) {
           if (v8 === 66) forced = true;
           else if (typeof PromiseRejectionEvent != 'function') forced = true;
         }
         console.log('forced ' + forced + ', v8 51 on ' + (v8 >= 51) + ', native ' +
           /native code/.test(source));
         console.log('done');");
    assert_eq!(lines, ["forced false, v8 51 on true, native true", "done"]);
}
