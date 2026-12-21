//! Scripts (M24, `docs/design/scripting.md`): a document's realm, the
//! host its scripts reach the document through, its console, and its
//! `script` elements prepared, fetched and run (HTML section 4.12.1.1).
//!
//! The host owns the document for the length of a run, moved in and
//! back: a script's changes go through `dom::Document`'s methods and
//! journal as any other change does. A realm is made at a document's
//! first script and kept with the document; one whose heap stays full
//! after a failed run is dropped, and the document runs no script again.
//! The host stays with the document between runs (M25), keeping what
//! scripts hold; after each run the subtrees they let go of are freed.

pub(crate) mod canvas;
#[cfg(test)]
mod canvas_tests;
mod caret;
mod cssom;
mod decoding;
pub(crate) mod event_source;
mod fetch;
mod host;
mod import_map;
pub(crate) mod lane;
mod layout_observers;
mod media_lists;
pub(crate) mod modules;
mod mutations;
pub(crate) mod ports;
mod range_rects;
pub(crate) mod rules;
pub(crate) mod service_workers;
#[cfg(test)]
mod service_workers_tests;
mod url;
#[cfg(test)]
mod wasm_tests;
pub(crate) mod webcrypto;
pub(crate) mod websocket;
pub(crate) mod workers;

#[cfg(test)]
pub(crate) use fetch::MAX_SCRIPT_FETCHES;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The most scripts that run nested, one inside another's call, the
/// outermost counted (M25): past it no further one runs, and the console
/// says so. Each level takes some 30 KiB of a realm's stack
/// (`js::MAX_SCRIPT_STACK`), whose 256 KiB, as it was, ran out at about
/// eight, measured: the cap stops a script that writes a script that
/// writes one before that.
pub const MAX_SCRIPT_NESTING: usize = 6;

use dom::{Document, NodeId};
use encoding::Encoding;
use js::{
    Completion, ConsoleKind, ConsoleLevel, ErrorKind, Limits, Realm, Script, ScriptEngine,
    ScriptError, StackFrame,
};
use net::csp::{Csp, Violation};
use net::{Destination, Request, Response, ResponseType, Url};

use crate::loader::{FetchId, LoadError, Network, Page, Target};

/// The most bytes an external script may hold; past it its fetch fails,
/// and it is a script that failed (M24.5).
pub const MAX_SCRIPT_BYTES: usize = 32 << 20;

/// The most entries a document's console keeps, the oldest dropped.
pub const MAX_CONSOLE_ENTRIES: usize = 1_000;
/// The most bytes of an entry's text, cut at a character boundary.
pub const MAX_CONSOLE_MESSAGE: usize = 16 << 10;

/// A line of a document's console (M24.7): what a script wrote, or an
/// error it reported; and since M36 its record for the DevTools panel.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConsoleEntry {
    pub level: ConsoleLevel,
    /// What the shell prints of it.
    pub text: String,
    /// What wrote it, and what kind of call it was.
    pub source: ConsoleSource,
    pub kind: ConsoleKind,
    /// When the engine took it, in milliseconds on its clock.
    pub time: u64,
    /// Where it was written, or the error was thrown: a URL, line and
    /// column, the URL empty when it has no place.
    pub url: String,
    pub line: u32,
    pub column: u32,
    /// The stack, innermost first, at most [`js::MAX_STACK_FRAMES`].
    pub stack: Vec<StackFrame>,
    /// The arguments' previews, a JSON array, or empty
    /// (docs/design/devtools.md, "The console").
    pub previews: String,
}

/// What wrote a console entry (M36).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ConsoleSource {
    /// A script, by the console's methods.
    #[default]
    Console,
    /// An exception or a rejection no script handled.
    Exception,
    /// A fetch that failed.
    Network,
    /// A policy's refusal or report (Content Security Policy).
    Policy,
    /// A worker, by the console's methods.
    Worker,
    /// The engine, of the document.
    Engine,
}

impl ConsoleEntry {
    /// An entry of `text` at `level`, written by `source`.
    pub fn of(source: ConsoleSource, level: ConsoleLevel, text: String) -> ConsoleEntry {
        ConsoleEntry {
            level,
            text,
            source,
            ..ConsoleEntry::default()
        }
    }

    /// The entry of a console call of a script's, written by `source`.
    /// Its place is its stack's first frame; the stack is kept for an
    /// error, an assertion or a trace.
    pub(crate) fn recorded(source: ConsoleSource, mut record: js::ConsoleRecord) -> ConsoleEntry {
        let (url, line, column) = record
            .stack
            .first()
            .map(|frame| (frame.url.clone(), frame.line, frame.column))
            .unwrap_or_default();
        if record.level != ConsoleLevel::Error && record.kind != ConsoleKind::Trace {
            record.stack.clear();
        }
        ConsoleEntry {
            level: record.level,
            text: cut(record.text),
            source,
            kind: record.kind,
            time: 0,
            url,
            line,
            column,
            stack: record.stack,
            previews: record.previews,
        }
    }

    /// The entry of `error`, reported unhandled: `None` for an error the
    /// console does not say.
    pub(crate) fn of_error(error: &ScriptError) -> Option<ConsoleEntry> {
        let text = report_text(error)?;
        Some(ConsoleEntry {
            level: ConsoleLevel::Error,
            text: cut(text),
            source: ConsoleSource::Exception,
            url: error.url.clone(),
            line: error.line,
            column: error.column,
            stack: error.stack.clone(),
            ..ConsoleEntry::default()
        })
    }
}

/// Where the shown document's scripting stands (M24.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptState {
    /// Scripting is off, as it is unless asked for (risk R2).
    Off,
    /// Scripts run; `errors` have been reported.
    Running { errors: usize },
    /// The document's realm ran out of memory and was dropped: no
    /// further script runs in it.
    Stopped { errors: usize },
}

use host::Outputs;
pub(crate) use host::{DocumentHost, ScriptScroll, fonts_key, notices_json};
pub(crate) use layout_observers::{Measured, meet};
pub(crate) use range_rects::{Slot, advance, drawn_chars, match_data, match_text, text_fragments};

/// `text`, cut to [`MAX_CONSOLE_MESSAGE`] bytes at a character boundary.
fn cut(mut text: String) -> String {
    if text.len() > MAX_CONSOLE_MESSAGE {
        let mut end = MAX_CONSOLE_MESSAGE;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// A script element's script on its way to being run (HTML section
/// 4.12.1.1): fetched, or inline and held by a style sheet.
enum Pending {
    /// Its fetch from `url` is on its way; `fallback` decodes it when
    /// neither a BOM nor its type names an encoding.
    Fetching {
        id: FetchId,
        url: Url,
        fallback: Encoding,
        element: NodeId,
        options: ScriptOptions,
    },
    /// Ready to run; `None` when its fetch failed (HTML: its result is
    /// null), which runs nothing.
    Ready(Option<Source>),
    /// A module script's graph on its way (D61), and its element, which
    /// has a `src` if `external`.
    Module {
        graph: u32,
        element: NodeId,
        external: bool,
    },
}

/// A script's fetch options (HTML's script fetch options), which its
/// `import()`s fetch with: its nonce, the credentials of its CORS
/// setting, its referrer policy and whether the parser inserted it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ScriptOptions {
    pub(crate) nonce: String,
    pub(crate) credentials: Option<net::Credentials>,
    pub(crate) referrer_policy: Option<net::ReferrerPolicy>,
    pub(crate) parser_inserted: bool,
}

impl ScriptOptions {
    /// The options a script's or a module graph's `request` was made
    /// with: a request not in `cors` mode (a classic script without
    /// `crossorigin`) has the same-origin credentials.
    pub(crate) fn of_request(request: &Request) -> ScriptOptions {
        let credentials = match request.mode {
            net::Mode::Cors => request.credentials,
            _ => net::Credentials::SameOrigin,
        };
        ScriptOptions {
            nonce: request.nonce.clone(),
            credentials: Some(credentials),
            referrer_policy: request.referrer_policy,
            parser_inserted: request.parser_inserted,
        }
    }

    /// An inline script `element`'s options.
    fn of_element(
        page: &Page,
        document: &Document,
        element: NodeId,
        parser_inserted: bool,
    ) -> ScriptOptions {
        ScriptOptions {
            nonce: page.checked_nonce(document, element),
            credentials: crate::loader::cors_settings(document.attr(element, "crossorigin")),
            referrer_policy: document
                .attr(element, "referrerpolicy")
                .and_then(net::ReferrerPolicy::parse),
            parser_inserted,
        }
    }

    /// `request`, an `import()`'s graph's, made with these options:
    /// `cors` mode, of their credentials (same-origin by default).
    pub(crate) fn apply(&self, mut request: Request) -> Request {
        request.nonce = self.nonce.clone();
        request.referrer_policy = self.referrer_policy;
        request.parser_inserted = self.parser_inserted;
        request.with_cors(self.credentials.unwrap_or(net::Credentials::SameOrigin))
    }
}

/// A classic script, ready to run.
pub(crate) struct Source {
    text: String,
    /// The URL its errors name: the document's for an inline script, the
    /// response's for a fetched one.
    url: String,
    /// The base URL its `import()`s resolve against: an inline script's
    /// document's when it was prepared, empty for `url`.
    base: String,
    /// Its fetch options, which its `import()`s fetch with.
    options: ScriptOptions,
    line: u32,
    muted: bool,
    /// Its element: `document.currentScript` while it runs (M25).
    element: Option<NodeId>,
    /// Whether it came from a file: while it runs, a `document.write`
    /// with no insertion point does nothing (HTML's ignore-destructive-
    /// writes counter).
    external: bool,
    /// Whether its fetch failed (M26): it runs nothing, and its element
    /// gets an `error` event.
    failed: bool,
    /// A module script's graph (D61), fetched whole, which runs as a
    /// module script rather than `text`.
    module: Option<u32>,
}

impl Source {
    /// The script of `element` whose fetch failed.
    fn failed(element: NodeId) -> Source {
        Source {
            text: String::new(),
            url: String::new(),
            base: String::new(),
            options: ScriptOptions::default(),
            line: 1,
            muted: false,
            element: Some(element),
            external: true,
            failed: true,
            module: None,
        }
    }

    /// The module script of `element` whose graph `graph` is fetched.
    fn module(graph: u32, element: NodeId, external: bool) -> Source {
        Source {
            text: String::new(),
            url: String::new(),
            base: String::new(),
            options: ScriptOptions::default(),
            line: 1,
            muted: false,
            element: Some(element),
            external,
            failed: false,
            module: Some(graph),
        }
    }
}

/// `document.readyState` (HTML section 3.1.5).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ReadyState {
    #[default]
    Loading,
    Interactive,
    Complete,
}

impl ReadyState {
    fn as_str(self) -> &'static str {
        match self {
            ReadyState::Loading => "loading",
            ReadyState::Interactive => "interactive",
            ReadyState::Complete => "complete",
        }
    }
}

/// What a document's scripts are lent for a run (M25): the document, its
/// page, its parser while it parses, the network for the scripts they
/// fetch, where its loading stands, and what the window reports.
pub(crate) struct Lent<'a> {
    pub(crate) document: &'a mut Document,
    /// The document's frames (G90): those of its realm's agent are lent
    /// to their realms while it runs, for its scripts to reach as
    /// themselves. `None` while it has none it could reach.
    pub(crate) frames: Option<&'a mut HashMap<NodeId, crate::frames::Frame>>,
    /// The shown document's images, for the layout scripts ask of (D65).
    pub(crate) images: Option<&'a mut crate::image_store::ImageStore>,
    /// The shown document's animations and transitions, which its
    /// `getComputedStyle` and layout queries sample (G46).
    pub(crate) animations: Option<&'a mut style::animation::Animations>,
    /// The shown document's styles as its last frame computed them, the
    /// before-change style of a run's first flush (D75).
    pub(crate) styled: Option<&'a mut Option<crate::CachedStyle>>,
    pub(crate) page: &'a mut Page,
    pub(crate) parser: Option<&'a mut html::Load>,
    pub(crate) network: &'a mut Network,
    pub(crate) ready: ReadyState,
    pub(crate) window: WindowEnv,
}

/// What the window reports to a run's scripts (M25.4): the viewport, the
/// medium styles are computed for and the fonts they measure with,
/// whether the user asked for D12's compatibility user agent string, and
/// the engine's clock (M26).
#[derive(Clone, Default)]
pub(crate) struct WindowEnv {
    pub(crate) viewport: (u32, u32),
    pub(crate) media: style::Media,
    /// The margins of the iframe the document is in (D60).
    pub(crate) frame_margins: style::FrameMargins,
    pub(crate) fonts: Option<text::FontCollection>,
    /// The fonts the document lays out with, its web fonts among them
    /// (D65).
    pub(crate) layout_fonts: Option<text::FontCollection>,
    /// The viewport's scroll offset and each scroll container's, as
    /// drawn (D65).
    pub(crate) scroll: Arc<(f32, paint::Offsets)>,
    /// The changes the engine took from the journal since its frame's
    /// styles and has not restyled yet, which a run's first flush
    /// restyles those styles by with the journal's (the site sweep's
    /// reddit); `None` when the next frame cascades whole (a sheet
    /// changed) or there are no styles. With the document's count of
    /// drains of its journal then ([`dom::Document::drains`]): an
    /// environment kept past a drain (a parser's slice, its scripts' run
    /// between) is not of the changes now, and its flush cascades whole.
    pub(crate) styles_pending: Option<(u64, Arc<Vec<dom::Change>>)>,
    /// Whether a smooth scroll is on its way to where it goes, which the
    /// scroll methods' promises wait for.
    pub(crate) scrolling: bool,
    /// The direction of each scroll container's last relative scroll,
    /// and what each snapping one is snapped to (D72).
    pub(crate) scrolled: Arc<crate::scroll_state::Scrolled>,
    pub(crate) snaps: Arc<crate::scroll_snap::Snaps>,
    /// The document's target element (`:target`), which snapping
    /// prefers among areas aligned together (CSS Scroll Snap 1).
    pub(crate) target: Option<NodeId>,
    /// The scroll containers the user or a script scrolled, which a
    /// `scroll-initial-target` no longer places (Scroll Snap 2).
    pub(crate) moved: Arc<HashSet<crate::scroll_state::Scroller>>,
    pub(crate) compat: bool,
    /// The user's languages, the most wanted first (M37).
    pub(crate) languages: Vec<String>,
    pub(crate) clock: Option<crate::Clock>,
    /// Whether the window is hidden: minimized or covered (M26).
    pub(crate) hidden: bool,
    /// The network's quality its fetches measured: the round trip in
    /// milliseconds and the throughput in megabits a second (2026-11-20,
    /// `navigator.connection`).
    pub(crate) connection: (f64, f64),
    /// When the user last activated the window's document (2026-11-20,
    /// `navigator.userActivation`), on the engine's clock: a press or a
    /// key other than Escape in it or in a frame of it.
    pub(crate) activation: Option<std::time::Duration>,
    /// Whether the document a frame's window is shown in changed since it
    /// last gave the frame its size (the frame-size gap): what the sweep
    /// counts a read of a size Chrome would have laid out anew by.
    pub(crate) owner_moved: bool,
    /// Whether the document's web fonts are loading (D54): a face asked
    /// for or on its way, or faces to lay out with not laid out yet.
    pub(crate) fonts_loading: bool,
    /// Whether a style or layout is to come that could ask for a face
    /// (D54): the document is laid out before its fonts say they are
    /// done.
    pub(crate) fonts_unsettled: bool,
    /// Whether the window has the system's focus, and whether the last
    /// input was a key, so that a focus a script gives is shown (M26.6).
    pub(crate) focused: bool,
    pub(crate) keyboard: bool,
    /// What the shown document's `img`s give a canvas to draw (M30).
    pub(crate) drawables: Option<canvas::SharedDrawables>,
    /// The engine's storage (M28), which its changes are told through,
    /// and the engine's number as one that hears of them with its tab's
    /// (M37).
    pub(crate) storage: Option<Arc<Mutex<crate::storage::Storage>>>,
    pub(crate) listener: (u64, u64),
    /// The areas themselves: the engine's storage's, or the browser's in
    /// a renderer (M34.1).
    pub(crate) areas: Option<Arc<dyn crate::storage::Areas>>,
    /// The tab's frames and the window's own (M33.2).
    pub(crate) frames: Option<crate::frames::FramesEnv>,
    /// Where the window's frame is in its tab (M33.2), its document
    /// apart: none at the top.
    pub(crate) partition: Option<net::Partition>,
    /// Its way to the GPU (M41): the engine's client.
    pub(crate) gpu: Option<Arc<crate::gpu::GpuClient>>,
    /// Who its dialogs are asked of (gap batch A, D43); no one while the
    /// window is hidden, or its document being unloaded.
    pub(crate) asker: Option<Arc<dyn crate::prompts::Asker>>,
    /// The session history as the document sees it.
    pub(crate) history: HistoryView,
}

/// A document's time origin (High Resolution Time): the engine's clock
/// when its navigation started, and that time in milliseconds since the
/// Unix epoch.
/// The wall clock, in milliseconds since the Unix epoch, a time origin
/// takes: the system's; a replay's under the `replay` feature, which
/// starts at its recording's start ([`net::transport::replay::wall_ms`]).
pub(crate) fn wall_epoch_ms() -> f64 {
    #[cfg(feature = "replay")]
    if let Some(ms) = net::transport::replay::wall_ms() {
        return ms;
    }
    std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
        * 1000.0
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TimeOrigin {
    pub(crate) at: Duration,
    pub(crate) epoch_ms: f64,
}

/// A document's navigation as Navigation Timing tells it: how it came
/// (0 a navigation, 1 a reload, 2 a traversal), its response's status,
/// and the engine's clock at each of its steps, none until the step has
/// come. The engine times no step of the fetch before its response: they
/// are said to be at the navigation's start.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct NavigationTiming {
    pub(crate) kind: u8,
    pub(crate) status: u16,
    pub(crate) response_start: Option<Duration>,
    pub(crate) response_end: Option<Duration>,
    pub(crate) interactive: Option<Duration>,
    pub(crate) content_loaded_start: Option<Duration>,
    pub(crate) content_loaded_end: Option<Duration>,
    pub(crate) complete: Option<Duration>,
    pub(crate) load_start: Option<Duration>,
    pub(crate) load_end: Option<Duration>,
    /// The HTTP version its response came over (2026-11-20), and when
    /// its first frame was drawn.
    pub(crate) protocol: Option<net::http::Version>,
    pub(crate) first_paint: Option<Duration>,
}

impl NavigationTiming {
    /// Its steps as `performance` gives them: milliseconds since `origin`
    /// to a tenth of one, as `performance.now()` is, or -1 for a step not
    /// come.
    pub(crate) fn answer(&self, origin: Duration) -> Vec<f64> {
        let since = |at: Option<Duration>| match at {
            Some(at) => (at.saturating_sub(origin).as_micros() / 100) as f64 / 10.0,
            None => -1.0,
        };
        vec![
            f64::from(self.kind),
            f64::from(self.status),
            since(self.response_start),
            since(self.response_end),
            since(self.interactive),
            since(self.content_loaded_start),
            since(self.content_loaded_end),
            since(self.complete),
            since(self.load_start),
            since(self.load_end),
            match self.protocol {
                None => 0.0,
                Some(net::http::Version::Http10) => 1.0,
                Some(net::http::Version::Http11) => 2.0,
                Some(net::http::Version::Http2) => 3.0,
            },
            since(self.first_paint),
        ]
    }
}

/// The most timers a document may have set at once (M26): past them
/// `setTimeout` throws a `RangeError`.
pub(crate) const MAX_TIMERS: usize = 100_000;

/// A navigation a script asked for (`location`), which the engine starts
/// after the run: to `url`, in the current entry's place if `replace`;
/// or the document fetched again if `reload`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScriptNavigation {
    pub(crate) url: Option<Url>,
    pub(crate) replace: bool,
    pub(crate) reload: bool,
    /// A link was followed (M26): its activation behaviour, which
    /// navigates as a click on it does, rather than as `location` does.
    /// A form submitted does too (M26.9), with its body for a POST.
    pub(crate) link: bool,
    pub(crate) post: Option<crate::submit::Post>,
    /// The navigable a link or a form named (M33.2): its `target`, empty
    /// for the document's own.
    pub(crate) target: String,
    /// Whether a form was submitted (M33.1): its `form-action` decides.
    pub(crate) form: bool,
    /// The link or form followed, whose `referrerpolicy` and `rel` say
    /// what referrer goes (M33.3).
    pub(crate) element: Option<NodeId>,
}

/// The session history as a document's scripts see it (HTML section
/// 7.2.2): how many entries it has, the current one's index, the state
/// and scroll restoration mode of the entry the document is shown for,
/// and whether the document is the initial `about:blank`, whose entry a
/// push replaces.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct HistoryView {
    pub(crate) length: usize,
    pub(crate) index: usize,
    pub(crate) state: Option<Arc<str>>,
    pub(crate) manual: bool,
    pub(crate) initial: bool,
}

impl HistoryView {
    /// The view after `op`, as the engine will apply it: a push drops
    /// the entries after the current one, and the oldest past
    /// [`crate::navigation::MAX_ENTRIES`].
    pub(crate) fn after(&mut self, op: &HistoryOp) {
        match op {
            HistoryOp::Push { state, .. } if !self.initial => {
                self.length = (self.index + 2).min(crate::navigation::MAX_ENTRIES);
                self.index = self.length - 1;
                self.state = Some(state.clone());
            }
            HistoryOp::Push { state, .. } | HistoryOp::Replace { state, .. } => {
                self.state = Some(state.clone());
            }
            HistoryOp::Fragment { replace, .. } => {
                if !replace && !self.initial {
                    self.length = (self.index + 2).min(crate::navigation::MAX_ENTRIES);
                    self.index = self.length - 1;
                }
                self.state = None;
            }
            HistoryOp::ScrollRestoration(manual) => self.manual = *manual,
            HistoryOp::Traverse(_) => {}
        }
    }
}

/// What a document's scripts did to the session history (HTML section
/// 7.2.2), which the engine applies after the run, in order: an entry for
/// `url` with `state` pushed after the current one, of the same document,
/// or put in its place; the current entry's scroll restoration mode set;
/// a traversal by a delta queued; or a fragment navigated to. A new
/// entry's `scroll` is the viewport's offset when it was made, which the
/// entry it follows keeps, the scripts' scrolls after it apart.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum HistoryOp {
    Push {
        url: Url,
        state: Arc<str>,
        scroll: f32,
    },
    Replace {
        url: Url,
        state: Arc<str>,
    },
    ScrollRestoration(bool),
    Traverse(i32),
    /// A navigation of the document's to a fragment of its URL (HTML's
    /// "navigate to a fragment"), its URL already the document's and the
    /// fragment scrolled to by the scripts' host.
    Fragment {
        url: Url,
        replace: bool,
        scroll: f32,
    },
}

/// How a script is run.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct How {
    /// Its element, `document.currentScript`.
    pub(crate) element: Option<NodeId>,
    /// Whether it came from a file.
    pub(crate) external: bool,
    /// Whether it is a parser-inserted script run where the parser
    /// stopped after its end tag: the insertion point is defined there
    /// while it runs (HTML section 13.2.6.4.8).
    pub(crate) at_insertion_point: bool,
    /// The timer nesting level of the task it is (M26): 0 but for a
    /// timer's.
    pub(crate) nesting: u32,
}

/// What preparing a script element comes to (HTML section 4.12.1.1,
/// "prepare the script element").
pub(crate) enum Prepared {
    /// Not started, and nothing runs: an inline script with no text, or
    /// an element whose type is not a script's. It may be prepared again.
    NotYet,
    /// Started, and nothing runs: speculation rules (D61, section 2), a
    /// classic script with `nomodule` (modules being supported), legacy
    /// `for` and `event` attributes for another event, a `src` that is
    /// empty or does not parse, or a page that fetches nothing.
    Nothing,
    /// Started, and nothing runs, its `src` empty or not a URL: the
    /// element gets an `error` event (M26).
    Failed,
    /// Started, and refused by the document's policies, whose violations
    /// its page has (M33.1).
    Refused,
    /// An inline classic script.
    Inline(Source),
    /// A classic script to fetch.
    Fetch {
        request: Box<Request>,
        url: Url,
        fallback: Encoding,
    },
    /// A module script (D61): its graph to fetch by requests like
    /// `request`, an external one's its root's; an inline one's text,
    /// line and base URL.
    Module {
        request: Box<Request>,
        inline: Option<(String, u32, Url)>,
    },
    /// An inline import map's text (D61).
    ImportMap(String),
}

/// Prepares `element` as HTML section 4.12.1.1 does, its text starting
/// on the document's `line`, whoever inserted it; what runs, and when, is
/// its caller's to decide.
/// Whether `node` is a script element: HTML's, or SVG's (M32), which
/// runs as HTML's does.
pub(crate) fn is_script(document: &Document, node: NodeId) -> bool {
    document.tag(node) == Some("script") || document.svg_tag(node) == Some("script")
}

/// A script's child text content (HTML's script source text): its Text
/// children's data, in order, its other descendants' left out.
pub(crate) fn child_text(document: &Document, element: NodeId) -> String {
    document
        .children(element)
        .filter_map(|child| document.text(child))
        .collect()
}

pub(crate) fn prepare_element(
    page: &mut Page,
    document: &Document,
    element: NodeId,
    line: u32,
    parser_inserted: bool,
) -> Prepared {
    let Some(kind) = script_type(document, element) else {
        return Prepared::NotYet;
    };
    // An SVG script names its file by `href`, or XLink's (M32).
    let src = if document.svg_tag(element).is_some() {
        document
            .attr(element, "href")
            .or_else(|| document.attr(element, "xlink:href"))
    } else {
        document.attr(element, "src")
    };
    let text = child_text(document, element);
    if src.is_none() && text.is_empty() {
        return Prepared::NotYet;
    }
    // One not connected, as one the parser put in a body a script took
    // out, is not started (step 7).
    if !document.in_page(element) {
        return Prepared::NotYet;
    }
    match kind {
        ScriptType::Module => {
            return prepare_module(page, document, element, line, parser_inserted);
        }
        ScriptType::ImportMap => return prepare_import_map(page, document, element),
        ScriptType::SpeculationRules => return Prepared::Nothing,
        ScriptType::Classic => {}
    }
    if document.attr(element, "nomodule").is_some() || !for_the_window(document, element) {
        return Prepared::Nothing;
    }
    let Some(src) = src else {
        // By nonce, hash or 'unsafe-inline' (M33.1).
        let nonce = page.checked_nonce(document, element);
        let csp = page.csp(document);
        let violations = csp.inline_script_violations(&nonce, &text, parser_inserted);
        csp.record(&violations);
        if net::csp::enforced(violations).is_err() {
            return Prepared::Refused;
        }
        let options = ScriptOptions::of_element(page, document, element, parser_inserted);
        return Prepared::Inline(Source {
            text,
            url: page.url().map(Url::to_string).unwrap_or_default(),
            base: page
                .base_url(document)
                .map(|base| base.to_string())
                .unwrap_or_default(),
            options,
            line,
            muted: false,
            element: Some(element),
            external: false,
            failed: false,
            module: None,
        });
    };
    // An empty `src`, or one that does not parse, fires `error` (M26) and
    // is nothing more.
    let Some(url) = Some(src)
        .filter(|src| !src.is_empty())
        .and_then(|src| page.resolve(document, src))
    else {
        return Prepared::Failed;
    };
    let csp = page.csp(document).clone();
    let Some(mut request) = script_request(page, url.clone(), csp) else {
        return Prepared::Nothing;
    };
    // Its nonce and who inserted it, for its directive (M33.1), and its
    // integrity metadata (D62).
    request.nonce = page.checked_nonce(document, element);
    request.integrity = document
        .attr(element, "integrity")
        .unwrap_or_default()
        .to_owned();
    request.parser_inserted = parser_inserted;
    // Its `referrerpolicy` (M33.3), else the document's.
    request.referrer_policy = document
        .attr(element, "referrerpolicy")
        .and_then(net::ReferrerPolicy::parse);
    let request = crate::loader::with_cors_settings(request, document.attr(element, "crossorigin"));
    let fallback = document
        .attr(element, "charset")
        .and_then(Encoding::for_label)
        .unwrap_or(page.encoding());
    Prepared::Fetch {
        request: Box::new(request),
        url,
        fallback,
    }
}

/// Prepares the module script `element` (HTML section 4.12.1.1, D61):
/// its graph fetched by requests in `cors` mode, of credentials as its
/// `crossorigin` says (same-origin when absent), its nonce, integrity,
/// referrer policy and who inserted it; an inline one held to the
/// document's policies as a classic one is.
fn prepare_module(
    page: &mut Page,
    document: &Document,
    element: NodeId,
    line: u32,
    parser_inserted: bool,
) -> Prepared {
    let csp = page.csp(document).clone();
    let src = document.attr(element, "src");
    let (url, inline) = match src {
        None => {
            let text = child_text(document, element);
            let nonce = page.checked_nonce(document, element);
            let policies = page.csp(document);
            let violations = policies.inline_script_violations(&nonce, &text, parser_inserted);
            policies.record(&violations);
            if net::csp::enforced(violations).is_err() {
                return Prepared::Refused;
            }
            let Some(base) = page.base_url(document) else {
                return Prepared::Nothing;
            };
            (base.clone(), Some((text, line, base)))
        }
        Some(src) => match Some(src)
            .filter(|src| !src.is_empty())
            .and_then(|src| page.resolve(document, src))
        {
            Some(url) => (url, None),
            None => return Prepared::Failed,
        },
    };
    let Some(mut request) = script_request(page, url, csp) else {
        return Prepared::Nothing;
    };
    request.nonce = page.checked_nonce(document, element);
    if inline.is_none() {
        request.integrity = document
            .attr(element, "integrity")
            .unwrap_or_default()
            .to_owned();
    }
    request.parser_inserted = parser_inserted;
    request.referrer_policy = document
        .attr(element, "referrerpolicy")
        .and_then(net::ReferrerPolicy::parse);
    let credentials = crate::loader::cors_settings(document.attr(element, "crossorigin"))
        .unwrap_or(net::Credentials::SameOrigin);
    Prepared::Module {
        request: Box::new(request.with_cors(credentials)),
        inline,
    }
}

/// Prepares the import map `element` (D61): an inline one, held to the
/// document's policies as an inline script is; one with a `src` fails,
/// as HTML has it.
fn prepare_import_map(page: &mut Page, document: &Document, element: NodeId) -> Prepared {
    if document.attr(element, "src").is_some() {
        return Prepared::Failed;
    }
    let text = child_text(document, element);
    let nonce = page.checked_nonce(document, element);
    let csp = page.csp(document);
    let violations = csp.inline_violations(net::csp::Inline::Script, &nonce, &text);
    csp.record(&violations);
    if net::csp::enforced(violations).is_err() {
        return Prepared::Refused;
    }
    Prepared::ImportMap(text)
}

/// A module script found during a run (D61), whose graph the engine
/// fetches after it.
pub(crate) struct ModuleWanted {
    pub(crate) element: NodeId,
    pub(crate) request: Box<Request>,
    pub(crate) inline: Option<(String, u32, Url)>,
    pub(crate) place: Place,
}

/// Where a script fetched for an element waits to run (HTML section
/// 4.12.1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// The pending parsing-blocking script: a parser-inserted one with
    /// neither `async` nor `defer`.
    Blocking,
    /// Run in order once the document is parsed: parser-inserted `defer`.
    Deferred,
    /// Run as soon as it arrives: `async`, or inserted by a script with
    /// its "force async" flag.
    Soon,
    /// Run in order as soon as each and those before it have arrived: one
    /// a script inserted with `async` false.
    InOrder,
}

/// A script's fetch, found during a run, which the engine starts after
/// it.
pub(crate) struct Wanted {
    pub(crate) request: Box<Request>,
    pub(crate) url: Url,
    pub(crate) fallback: Encoding,
    pub(crate) element: NodeId,
    pub(crate) place: Place,
}

/// A document's scripts: its realm, once it has one, its console, and
/// the scripts on their way.
pub(crate) struct Scripts {
    realm: Option<Box<dyn Realm<DocumentHost>>>,
    /// The agent its realm is made in (G90): its origin's in the
    /// renderer, shared with the frames of that origin; `None` for a
    /// realm of an agent of its own.
    agent: Option<js::Agent<DocumentHost>>,
    /// The host's count of `document.open()`s last seen closed.
    reopened_seen: u64,
    /// The origin of the documents of its agent, for what it says of the
    /// agent's death.
    agent_origin: String,
    /// Its document is lent to its agent with no realm made (G90 phase 3
    /// (b)), for a run of another realm that may reach it.
    unborn_lent: bool,
    /// Its document's place in its agent, realm made or not.
    member: Option<js::Member>,
    /// Its host's count of calls answered when it was lent to its realm
    /// for another realm's run ([`Scripts::lend_out`]).
    lent_calls: u64,
    /// The frame its document is of, by its number in the tab, by which
    /// the realms of its agent find it.
    frame: Option<u32>,
    /// The host the realm's scripts reach the document through, lent
    /// the document for each run.
    host: DocumentHost,
    limits: Limits,
    /// The renderer's crypto lane (G255 step 7), which its realm and its
    /// workers reach.
    lane: Option<lane::Lane>,
    console: VecDeque<ConsoleEntry>,
    errors: usize,
    /// Its realm died: it runs nothing more.
    stopped: bool,
    /// It stopped since this was last asked.
    just_stopped: bool,
    /// The pending parsing-blocking script: the parser waits until it is
    /// ready and no style sheet blocks scripts.
    blocking: Option<Pending>,
    /// The scripts run in order once the document is parsed (`defer`).
    deferred: VecDeque<Pending>,
    /// The scripts run each as soon as it is ready (`async`).
    soon: Vec<Pending>,
    /// The scripts run in order as soon as possible: those scripts
    /// inserted with `async` false (M25).
    in_order: VecDeque<Pending>,
    /// Its parser was stopped: the scripts on their way are dropped, and
    /// none it meets after runs.
    aborted: bool,
    /// The last navigation its scripts asked for, for the engine to start.
    navigation: Option<ScriptNavigation>,
    /// What its scripts did to the session history, for the engine to
    /// apply, and the document's URL before they first changed it.
    history: Vec<HistoryOp>,
    history_base: Option<Url>,
    /// Whether a script focused an element since this was last asked.
    focused: bool,
    /// The scroll offsets scripts set (D65), the viewport's as `None`.
    scrolls: Vec<ScriptScroll>,
    /// The custom highlights its scripts registered (gap batch H).
    highlights: Vec<crate::highlights::Registered>,
    /// The live range of its selection, by its number, if it has one.
    selection: Option<u32>,
    /// What the snapping scroll containers its scripts scrolled or read
    /// were snapped to (CSS Scroll Snap 1), for the engine to keep.
    snapped: crate::scroll_snap::Snaps,
    /// What a script's validation reported, for the notice (M26.9b).
    notice: Option<String>,
    /// The drop-down whose list a script asked to show (gap batch H).
    picker: Option<NodeId>,
    /// The events to fire at elements when its scripts next run (M26):
    /// a script element's `error` for a `src` that cannot be fetched.
    events: VecDeque<(NodeId, &'static str)>,
    /// Whether its markup holds an event handler, as of a version of the
    /// document: one with none makes no realm for an event.
    handlers: Option<(u64, bool)>,
    /// Its scripts' fetches in flight (M27.1): the script's number of
    /// each, and its URL, by the engine's.
    fetching: HashMap<FetchId, (u32, Url)>,
    /// The answers that came, each a task from when it came (the
    /// networking task source), in that order.
    answers: VecDeque<(Duration, u32, Option<js::FetchAnswer>)>,
    /// The messages posted (M31), each a task from when it was (the
    /// posted message task source), in that order.
    posted: VecDeque<(Duration, js::Task)>,
    /// The faces scripts added to the document's fonts or took away
    /// (D54), which the engine applies after the run.
    pub(crate) font_changes: Vec<crate::web_fonts::FontChange>,
    /// The size the window took from the document its frame is shown in
    /// as a run asked (the frame-size gap), which the engine keeps.
    pub(crate) owner_viewport: Option<(u32, u32)>,
    /// The names of the window's child frames' elements, in tree order
    /// (M33.2), which its realm's frames by index and name follow.
    frame_list: Vec<String>,
    /// Whether the realm's code from strings asks the host (M33.1).
    code_guarded: bool,
    /// The reports of violations to send, and how many were queued
    /// (M33.1).
    reports: Vec<(Url, String)>,
    reports_queued: usize,
    /// The `<link rel=modulepreload>`s started (D61), and the graphs of
    /// those on their way.
    module_links: std::collections::HashSet<NodeId>,
    preloading: Vec<(u32, NodeId)>,
    /// The `javascript:` URLs its scripts navigated it to while it was
    /// loading, each to run as a task of its own.
    javascript_urls: VecDeque<Url>,
    /// `DOMContentLoaded`'s task, once queued ("the end", step 4): when,
    /// and the order the next timer set would take, so that the timers
    /// set before it run first and those set after it after.
    content_loaded: Option<(Duration, u64)>,
    /// `document.open()` stopped the navigation under way, for the
    /// engine to cancel.
    stop_navigation: bool,
    /// The string one of them ended with: the HTML of the document that
    /// replaces this one.
    javascript_result: Option<String>,
}

/// The most `javascript:` URLs a loading document keeps to run.
const MAX_JAVASCRIPT_URLS: usize = 64;

impl Default for Scripts {
    fn default() -> Scripts {
        Scripts::with_limits(Limits::default())
    }
}

/// The agent a run's realm is of, when another realm is made in it,
/// with how many documents of the frames of the document lent it lent to
/// their realms (G90): what the run reaches of theirs, their hosts
/// answer.
type Others = Option<(js::Agent<DocumentHost>, usize)>;

/// Lends the documents of `lent`'s frames, at any depth, whose realms are
/// of `agent` to them, for a run of `agent`'s.
fn lend_others(agent: Option<&js::Agent<DocumentHost>>, lent: &mut Lent<'_>) -> Others {
    let agent = agent.filter(|agent| agent.shared())?;
    let frames = lent.frames.as_deref_mut()?;
    // A frame another renderer shows is not this one's: the document left
    // here is no one's to reach (G90, 2026-11-20).
    let count = frames
        .values_mut()
        .filter(|frame| frame.remote.is_none())
        .map(|frame| frame.engine.lend_around(None, std::slice::from_ref(agent)))
        .sum();
    Some((agent.clone(), count))
}

/// Takes back what [`lend_others`] lent.
fn take_others_back(others: Others, lent: &mut Lent<'_>) {
    let Some((agent, count)) = others else {
        return;
    };
    if count == 0 {
        return;
    }
    if let Some(frames) = lent.frames.as_deref_mut() {
        for frame in frames.values_mut().filter(|frame| frame.remote.is_none()) {
            frame
                .engine
                .take_back_around(None, std::slice::from_ref(&agent));
        }
    }
}

/// The agents of a renderer's documents, by their origins (G90): each
/// document's realm is made in its origin's, so that the frames of one
/// origin reach each other. Not kept: an agent goes with its last realm.
pub(crate) type Agents =
    std::rc::Rc<std::cell::RefCell<HashMap<String, js::WeakAgent<DocumentHost>>>>;

impl Scripts {
    /// A document's scripts, its realm to be made with `limits`.
    pub(crate) fn with_limits(limits: Limits) -> Scripts {
        Scripts {
            realm: None,
            agent: None,
            lent_calls: 0,
            unborn_lent: false,
            member: None,
            agent_origin: String::new(),
            reopened_seen: 0,
            frame: None,
            host: DocumentHost::default(),
            limits,
            lane: None,
            console: VecDeque::new(),
            errors: 0,
            stopped: false,
            just_stopped: false,
            blocking: None,
            deferred: VecDeque::new(),
            soon: Vec::new(),
            in_order: VecDeque::new(),
            events: VecDeque::new(),
            handlers: None,
            snapped: HashMap::new(),
            focused: false,
            scrolls: Vec::new(),
            highlights: Vec::new(),
            selection: None,
            notice: None,
            picker: None,
            aborted: false,
            navigation: None,
            history: Vec::new(),
            history_base: None,
            fetching: HashMap::new(),
            answers: VecDeque::new(),
            posted: VecDeque::new(),
            font_changes: Vec::new(),
            owner_viewport: None,
            frame_list: Vec::new(),
            code_guarded: false,
            reports: Vec::new(),
            reports_queued: 0,
            module_links: std::collections::HashSet::new(),
            preloading: Vec::new(),
            javascript_urls: VecDeque::new(),
            content_loaded: None,
            stop_navigation: false,
            javascript_result: None,
        }
    }

    /// Queues `DOMContentLoaded`'s task at `now`, once.
    pub(crate) fn queue_content_loaded(&mut self, now: Duration) {
        if self.content_loaded.is_none() {
            self.content_loaded = Some((now, self.host.timers.mark()));
        }
    }

    /// Whether `DOMContentLoaded`'s task is the next to run at `now`: it
    /// is queued and due, and no timer set before it is due before it.
    pub(crate) fn content_loaded_due(&self, now: Duration) -> bool {
        self.content_loaded.is_some_and(|queued| {
            queued.0 <= now
                && self
                    .host
                    .timers
                    .next_key()
                    .is_none_or(|timer| queued <= timer)
        })
    }

    /// Takes `DOMContentLoaded`'s task, to run it.
    pub(crate) fn take_content_loaded(&mut self) {
        self.content_loaded = None;
    }

    /// The navigation the document's scripts asked for since this was
    /// last asked, if any: the last of them.
    pub(crate) fn take_navigation(&mut self) -> Option<ScriptNavigation> {
        self.navigation.take()
    }

    /// What the document's scripts did to the session history since this
    /// was last asked, in order.
    pub(crate) fn take_history(&mut self) -> Vec<HistoryOp> {
        self.history_base = None;
        std::mem::take(&mut self.history)
    }

    /// The document's URL before what its scripts did to the session
    /// history changed it, while that is not taken: the URL of the entry
    /// a document on its way is shown in.
    pub(crate) fn history_base(&self) -> Option<&Url> {
        self.history_base.as_ref()
    }

    /// What they did that is not yet taken: a document on its way keeps
    /// it until it is shown.
    pub(crate) fn pending_history(&self) -> &[HistoryOp] {
        &self.history
    }

    /// The HTML a `javascript:` URL the loading document ran ended with,
    /// if one did: the document that replaces it (HTML 7.4.2.3.2).
    pub(crate) fn take_javascript_result(&mut self) -> Option<String> {
        self.javascript_result.take()
    }

    /// What the snapping scroll containers scripts scrolled or read were
    /// snapped to since this was last asked (CSS Scroll Snap 1).
    pub(crate) fn take_snapped(&mut self) -> crate::scroll_snap::Snaps {
        std::mem::take(&mut self.snapped)
    }

    /// Whether a script focused an element since this was last asked.
    pub(crate) fn take_focused(&mut self) -> bool {
        std::mem::take(&mut self.focused)
    }

    /// The scroll offsets scripts set since this was last asked (D65).
    pub(crate) fn take_scrolls(&mut self) -> Vec<ScriptScroll> {
        std::mem::take(&mut self.scrolls)
    }

    /// The custom highlights the document's scripts registered (gap
    /// batch H), in the order registered.
    pub(crate) fn highlights(&self) -> &[crate::highlights::Registered] {
        &self.highlights
    }

    /// The live range of the document's selection, by its number, if
    /// its scripts gave it one.
    pub(crate) fn selection(&self) -> Option<u32> {
        self.selection
    }

    /// What a script's `reportValidity()` or a form's interactive
    /// validation said since this was last asked (M26.9b).
    pub(crate) fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    /// The drop-down whose list a script asked to show, if one did.
    pub(crate) fn take_picker(&mut self) -> Option<NodeId> {
        self.picker.take()
    }

    /// The parser stopped for a custom element (D70, HTML section
    /// 13.2.6.1): at [`html::Stop::Construct`] the realm constructs the
    /// element the start tag makes and gives it to the parser, at
    /// [`html::Stop::Reactions`] it runs the reactions the insertion
    /// queued. With no realm to run them the parser makes the element
    /// itself and the reactions are dropped.
    pub(crate) fn custom_elements(&mut self, lent: &mut Lent<'_>, stop: html::Stop) {
        dom::hook!("engine::scripts::custom_elements");
        let runs = !self.aborted && !self.stopped && self.realm.is_some();
        match stop {
            html::Stop::Construct if runs => {
                let wanted = lent.parser.as_ref().and_then(|load| {
                    load.custom_element().map(|(name, is)| {
                        let prefix = load.custom_prefix().map(str::to_owned);
                        (name.to_owned(), is.map(str::to_owned), prefix)
                    })
                });
                if let Some((name, is, prefix)) = wanted {
                    self.enter(lent, &js::Task::Construct { name, is, prefix }, 0);
                }
            }
            html::Stop::Reactions if runs => {
                self.enter(lent, &js::Task::Reactions, 0);
            }
            html::Stop::Reactions => {
                lent.document.take_reactions();
            }
            _ => {}
        }
    }

    /// Prepares the `script` element the parser has just closed (HTML
    /// section 4.12.1.1, "prepare the script element"), its text starting
    /// on the document's `line`. An inline classic script runs at once,
    /// the insertion point after its end tag, or, while a style sheet
    /// blocks scripts, is the pending parsing-blocking script; one with a
    /// `src` is fetched, and is that script, or waits for the end of the
    /// parse, or runs as soon as it comes, as its `defer` and `async`
    /// say.
    pub(crate) fn prepare(&mut self, lent: &mut Lent<'_>, element: NodeId, line: u32) {
        if self.aborted || self.stopped {
            return;
        }
        // The tree builder's microtask checkpoint at a script's end tag:
        // what the parser inserted, for mutation observers (gap batch A).
        if self.mutations_waiting(lent.document) {
            self.enter(lent, &js::Task::Mutations, 0);
        }
        let prepared = prepare_element(lent.page, lent.document, element, line, true);
        let violations = lent.page.take_violations();
        self.report_violations(lent.page, lent.document, violations, (Some(element), line));
        self.host
            .parser_prepared(element, !matches!(prepared, Prepared::NotYet));
        match prepared {
            Prepared::NotYet | Prepared::Nothing | Prepared::Refused => {}
            Prepared::Failed => self.events.push_back((element, "error")),
            Prepared::Module { request, inline } => {
                // The `<link rel=modulepreload>`s parsed before it start
                // first, as they did when inserted: the module one
                // fetched is in the map, its request the preload's.
                self.preload_modules(lent);
                let place = module_place(lent.document, element, true);
                let wanted = ModuleWanted {
                    element,
                    request,
                    inline,
                    place,
                };
                self.start_module(lent, wanted);
            }
            Prepared::ImportMap(text) => self.register_map(lent, &text, line),
            Prepared::Inline(source) => {
                if lent.page.blocks_scripts() {
                    self.blocking = Some(Pending::Ready(Some(source)));
                } else {
                    self.run_source(lent, &source, true);
                }
            }
            Prepared::Fetch {
                request,
                url,
                fallback,
            } => {
                let place = parser_place(lent.document, element);
                self.fetch(
                    lent,
                    Wanted {
                        request,
                        url,
                        fallback,
                        element,
                        place,
                    },
                );
            }
        }
    }

    /// Starts `wanted`'s fetch, and puts the script where it waits.
    fn fetch(&mut self, lent: &mut Lent<'_>, wanted: Wanted) {
        let options = ScriptOptions::of_request(&wanted.request);
        let id = lent
            .network
            .fetch(lent.page.id(), Target::Script, *wanted.request);
        let pending = Pending::Fetching {
            id,
            url: wanted.url,
            fallback: wanted.fallback,
            element: wanted.element,
            options,
        };
        match wanted.place {
            Place::Blocking => self.blocking = Some(pending),
            Place::Deferred => self.deferred.push_back(pending),
            Place::Soon => self.soon.push(pending),
            Place::InOrder => self.in_order.push_back(pending),
        }
    }

    /// Starts the graph of the module script `wanted` (D61), which waits
    /// where its place says; the realm, which finds its modules' imports,
    /// made first.
    fn start_module(&mut self, lent: &mut Lent<'_>, wanted: ModuleWanted) {
        if !self.ensure_realm(lent.page.is_secure_context()) {
            return;
        }
        let ModuleWanted {
            element,
            request,
            inline,
            place,
        } = wanted;
        let external = inline.is_none();
        let root = match inline {
            Some((text, line, base)) => modules::Root::Inline {
                text,
                line,
                base: Box::new(base),
            },
            None => modules::Root::Module(request.url.to_string()),
        };
        let graph = self.start_graph(modules::Purpose::Element, root, *request);
        let pending = Pending::Module {
            graph,
            element,
            external,
        };
        match place {
            Place::Soon => self.soon.push(pending),
            Place::InOrder => self.in_order.push_back(pending),
            Place::Deferred | Place::Blocking => self.deferred.push_back(pending),
        }
        self.advance_modules(lent);
    }

    /// Starts a module graph for `purpose` (D61), its modules' imports
    /// found by the realm.
    fn start_graph(
        &mut self,
        purpose: modules::Purpose,
        root: modules::Root,
        template: Request,
    ) -> u32 {
        let Scripts { realm, host, .. } = self;
        host.modules
            .start(purpose, root, template, &mut |url, text| {
                scan(realm, url, text)
            })
    }

    /// Goes on with the document's module graphs (D61): the `import()`s
    /// the last run wanted started, the modules that came taken in, their
    /// imports fetched; a graph fetched for an `import()` settles its
    /// promise in a task.
    fn advance_modules(&mut self, lent: &mut Lent<'_>) {
        for (id, name, options) in self.host.modules.take_wanted() {
            let url = js::module_of_name(&name).0;
            let request = Url::parse(url).ok().and_then(|url| {
                let csp = lent.page.csp(lent.document).clone();
                script_request(lent.page, url, csp)
            });
            match request {
                // With the options of the script that asked (HTML's
                // "fetch an import() module script graph").
                Some(request) => {
                    let request = self.host.script_options(options).apply(request);
                    let root = modules::Root::Module(name);
                    self.start_graph(modules::Purpose::Import(id), root, request);
                }
                None => self.posted.push_back((
                    Duration::ZERO,
                    js::Task::Imported {
                        id,
                        error: Some(format!(
                            "Failed to fetch dynamically imported module: {url}"
                        )),
                        url: name,
                        modules: Vec::new(),
                    },
                )),
            }
        }
        // A pinned `blob:` URL's module comes with its fetch: taken in
        // at once.
        loop {
            let Scripts { realm, host, .. } = self;
            let (modules, sources) = (&mut host.modules, &mut host.sources);
            modules.advance(&mut |name, text| {
                // A module's text is kept for what its errors name: never
                // muted, a module is fetched by CORS.
                if let (url, js::ModuleKind::Js) = js::module_of_name(name) {
                    sources.keep(url, 1, text);
                }
                scan(realm, name, text)
            });
            for text in self.host.modules.take_said() {
                self.push(ConsoleEntry::of(
                    ConsoleSource::Network,
                    ConsoleLevel::Error,
                    cut(text),
                ));
            }
            for (url, request) in self.host.modules.take_fetches() {
                let id = lent.network.fetch(lent.page.id(), Target::Script, request);
                self.host.modules.fetch_started(id, url);
            }
            if !self.host.modules.has_arrivals() {
                break;
            }
        }
        for id in self.host.modules.imports_done() {
            let task = js::Task::Imported {
                id,
                url: String::new(),
                modules: Vec::new(),
                error: None,
            };
            self.posted.push_back((Duration::ZERO, task));
        }
        // The module preloads that came: `load` at their links, or
        // `error`; their modules stay in the map.
        let (modules, events) = (&mut self.host.modules, &mut self.events);
        self.preloading.retain(|&(graph, link)| {
            let kind = match modules.progress(graph) {
                modules::Progress::Waiting => return true,
                modules::Progress::Ready => "load",
                modules::Progress::Failed => "error",
            };
            modules.drop_graph(graph);
            events.push_back((link, kind));
            false
        });
        // The element's graphs fetched, or failed: their scripts ready.
        let modules = &mut self.host.modules;
        for pending in self
            .deferred
            .iter_mut()
            .chain(&mut self.soon)
            .chain(&mut self.in_order)
        {
            let Pending::Module {
                graph,
                element,
                external,
            } = *pending
            else {
                continue;
            };
            match modules.progress(graph) {
                modules::Progress::Waiting => {}
                modules::Progress::Ready => {
                    *pending = Pending::Ready(Some(Source::module(graph, element, external)));
                }
                modules::Progress::Failed => {
                    modules.drop_graph(graph);
                    *pending = Pending::Ready(Some(Source::failed(element)));
                }
            }
        }
    }

    /// Fetches the modules the document's `<link rel=modulepreload>`s
    /// not yet started name (D61, HTML section 4.6.7.13): each by its
    /// `href`, `crossorigin`, `integrity` and `referrerpolicy`, as an
    /// external module script's; a `load` or `error` event at the link
    /// once it came or failed. An `as` that is not `script` is an error.
    pub(crate) fn preload_modules(&mut self, lent: &mut Lent<'_>) {
        if self.stopped || self.aborted {
            return;
        }
        let document = &*lent.document;
        let links: Vec<NodeId> = document
            .subtree(document.root())
            .filter(|&node| {
                document.tag(node) == Some("link")
                    && !self.module_links.contains(&node)
                    && document.attr(node, "rel").is_some_and(|rel| {
                        rel.split(|c: char| c.is_ascii_whitespace())
                            .any(|t| t.eq_ignore_ascii_case("modulepreload"))
                    })
            })
            .collect();
        for link in links {
            let document = &*lent.document;
            let Some(href) = document.attr(link, "href").filter(|href| !href.is_empty()) else {
                continue;
            };
            self.module_links.insert(link);
            if !document
                .attr(link, "as")
                .is_none_or(|kind| kind.is_empty() || kind.eq_ignore_ascii_case("script"))
            {
                self.events.push_back((link, "error"));
                continue;
            }
            let Some(url) = lent.page.resolve(document, href) else {
                continue;
            };
            if !self.ensure_realm(lent.page.is_secure_context()) {
                return;
            }
            let csp = lent.page.csp(lent.document).clone();
            let Some(mut request) = script_request(lent.page, url, csp) else {
                continue;
            };
            let document = &*lent.document;
            request.integrity = document
                .attr(link, "integrity")
                .unwrap_or_default()
                .to_owned();
            request.referrer_policy = document
                .attr(link, "referrerpolicy")
                .and_then(net::ReferrerPolicy::parse);
            let credentials = crate::loader::cors_settings(document.attr(link, "crossorigin"))
                .unwrap_or(net::Credentials::SameOrigin);
            let root = modules::Root::Module(request.url.to_string());
            let request = request.with_cors(credentials);
            let graph = self.start_graph(modules::Purpose::Preload, root, request);
            self.preloading.push((graph, link));
        }
        if self.host.modules.busy() {
            self.advance_modules(lent);
        }
    }

    /// A script navigated the loading document to `url`, a `javascript:`
    /// URL: it runs in a task of the document's (HTML's "navigate to a
    /// javascript: URL"), the parser going on after it.
    pub(crate) fn queue_javascript_url(&mut self, url: Url) {
        if self.javascript_urls.len() < MAX_JAVASCRIPT_URLS {
            self.javascript_urls.push_back(url);
        }
    }

    /// Runs `url`, a `javascript:` URL, in the loading document, held to
    /// its policies as the engine's own runs one: a string it ends with
    /// is the HTML of the document that replaces this one, as the
    /// reference browser has it, and the URLs after it are dropped.
    fn run_javascript_url(&mut self, lent: &mut Lent<'_>, url: &Url) {
        if self.stopped || lent.page.sandbox().has(crate::sandbox::Sandbox::SCRIPTS) {
            return;
        }
        let violations = lent.page.csp(lent.document).inline_violations(
            net::csp::Inline::Navigation,
            "",
            url.as_str(),
        );
        let refused = net::csp::enforced(violations.clone()).is_err();
        self.report_violations(lent.page, lent.document, violations, (None, 0));
        if refused {
            return;
        }
        let encoded = url.as_str().get("javascript:".len()..).unwrap_or_default();
        let source =
            String::from_utf8_lossy(&net::url::percent_decode(encoded.as_bytes())).into_owned();
        let page_url = lent.page.url().map(Url::to_string).unwrap_or_default();
        let script = Script {
            source: &source,
            url: &page_url,
            line: 1,
            muted: false,
            base: "",
            options: 0,
        };
        if let Some(Completion::String(html)) = self.run(lent, &script, How::default()) {
            self.javascript_result = Some(html);
            self.javascript_urls.clear();
        }
    }

    /// Whether the document's module graphs have work on their way, which
    /// the engine goes on with though its scripts are otherwise settled.
    pub(crate) fn modules_busy(&self) -> bool {
        !self.stopped && self.host.modules.busy()
    }

    /// HTML's "register an import map" for the parser's element, at
    /// `line`, of `text` (D61): its warnings on the console; one that is
    /// none an exception reported.
    fn register_map(&mut self, lent: &mut Lent<'_>, text: &str, line: u32) {
        let Some(base) = lent.page.base_url(lent.document) else {
            return;
        };
        match self.host.modules.register(text, &base) {
            modules::Registered::Map(warnings) => {
                for warning in warnings {
                    self.push(ConsoleEntry::of(
                        ConsoleSource::Engine,
                        ConsoleLevel::Warn,
                        cut(warning),
                    ));
                }
            }
            modules::Registered::Error(error) => self.throw(lent, &error, line),
        }
    }

    /// Reports `error`, an import map's that is none (D61), as an uncaught
    /// exception of the document's at `line`: a script that throws it.
    fn throw(&mut self, lent: &mut Lent<'_>, error: &import_map::MapError, line: u32) {
        let source = format!("throw new {}({})", error.name, json_string(&error.message));
        let url = lent.page.url().map(Url::to_string).unwrap_or_default();
        let script = Script {
            source: &source,
            url: &url,
            line,
            muted: false,
            base: "",
            options: 0,
        };
        self.run(lent, &script, How::default());
    }

    /// Takes the result of fetch `id` for a script (HTML's "fetch a
    /// classic script"): the script, decoded, if it came with an ok status
    /// and a type a script may have; else a failure, which the console
    /// says. A result no script waits for changes nothing. A module's
    /// (D61) is taken in by the next [`Scripts::run_ready`].
    pub(crate) fn arrived(&mut self, id: FetchId, result: Result<Response, LoadError>) {
        if self.host.modules.owns(id) {
            self.host.modules.arrived(id, result);
            return;
        }
        let Some(pending) = self
            .blocking
            .iter_mut()
            .chain(&mut self.deferred)
            .chain(&mut self.soon)
            .chain(&mut self.in_order)
            .find(|pending| matches!(pending, Pending::Fetching { id: fetch, .. } if *fetch == id))
        else {
            return;
        };
        let Pending::Fetching {
            url,
            fallback,
            element,
            options,
            ..
        } = &*pending
        else {
            unreachable!("found fetching");
        };
        let (element, options) = (*element, options.clone());
        // A refusal by the policies says so itself (M33.1).
        let refused = matches!(result, Err(LoadError::Network(net::NetworkError::Csp(_))));
        let failed = match result
            .map_err(|error| error.to_string())
            .and_then(|response| script_source(&response, *fallback))
        {
            Ok(mut source) => {
                source.element = Some(element);
                source.options = options;
                *pending = Pending::Ready(Some(source));
                None
            }
            Err(why) => {
                let text = format!("Failed to load script {url}: {why}");
                *pending = Pending::Ready(Some(Source::failed(element)));
                (!refused).then_some(text)
            }
        };
        if let Some(text) = failed {
            self.push(ConsoleEntry::of(
                ConsoleSource::Network,
                ConsoleLevel::Error,
                text,
            ));
        }
    }

    /// Runs what is ready, as HTML's parser and event loop would: each
    /// script to run as soon as possible that has come; those to run in
    /// order as soon as possible, as far as they have come; the pending
    /// parsing-blocking script, once it is ready and no style sheet
    /// blocks scripts, with the insertion point where the parser stopped;
    /// and, the document `parsed`, its deferred scripts in order, each
    /// once it is ready and no style sheet blocks scripts. Whether the
    /// parser may go on.
    pub(crate) fn run_ready(&mut self, lent: &mut Lent<'_>, parsed: bool) -> bool {
        // What the parser inserted since, for mutation observers (gap
        // batch A).
        if self.mutations_waiting(lent.document) {
            self.enter(lent, &js::Task::Mutations, 0);
        }
        // The `javascript:` URLs its scripts navigated it to; one that
        // ended with a document's HTML ends this one's parsing.
        while let Some(url) = self.javascript_urls.pop_front() {
            self.run_javascript_url(lent, &url);
        }
        if self.javascript_result.is_some() {
            return false;
        }
        // The module graphs gone on with (D61), a module preload's
        // event queued.
        if !self.stopped && self.host.modules.busy() {
            self.advance_modules(lent);
        }
        while let Some((element, kind)) = self.events.pop_front() {
            self.dispatch(
                lent,
                js::Target::Node(handle(element)),
                js::EventInit::new("Event", kind),
            );
        }
        let mut ready = Vec::new();
        self.soon.retain_mut(|pending| match pending {
            Pending::Ready(source) => {
                ready.push(source.take());
                false
            }
            Pending::Fetching { .. } | Pending::Module { .. } => true,
        });
        for source in ready.into_iter().flatten() {
            self.run_source(lent, &source, false);
        }
        while let Some(Pending::Ready(source)) = self.in_order.front_mut() {
            let ready = source.take();
            self.in_order.pop_front();
            if let Some(source) = ready {
                self.run_source(lent, &source, false);
            }
        }
        if lent.page.blocks_scripts() {
            return self.blocking.is_none();
        }
        if let Some(Pending::Ready(source)) = &mut self.blocking {
            let ready = source.take();
            self.blocking = None;
            if let Some(source) = ready {
                self.run_source(lent, &source, true);
            }
        }
        while parsed && let Some(Pending::Ready(source)) = self.deferred.front_mut() {
            let ready = source.take();
            self.deferred.pop_front();
            if let Some(source) = ready {
                self.run_source(lent, &source, false);
            }
        }
        self.blocking.is_none()
    }

    /// Whether the scripts the parse's end waits for have run: the
    /// parsing-blocking one and the deferred ones, which
    /// `DOMContentLoaded` follows (M26).
    pub(crate) fn deferred_settled(&self) -> bool {
        self.blocking.is_none() && self.deferred.is_empty()
    }

    /// Whether a pending parsing-blocking script blocks the parser: an
    /// SVG document's XML parser meets no more scripts until it has run
    /// (M35).
    pub(crate) fn blocks_parser(&self) -> bool {
        self.blocking.is_some()
    }

    /// Whether no script, nor `javascript:` URL, is on its way: the load
    /// waits for them.
    pub(crate) fn settled(&self) -> bool {
        self.blocking.is_none()
            && self.deferred.is_empty()
            && self.soon.is_empty()
            && self.in_order.is_empty()
            && self.javascript_urls.is_empty()
    }

    /// The document's parser was stopped (HTML's "abort a parser"): the
    /// scripts on their way, whose fetches were aborted, are dropped, and
    /// none the parser meets from now on runs.
    pub(crate) fn abort(&mut self) {
        self.blocking = None;
        self.deferred.clear();
        self.soon.clear();
        self.in_order.clear();
        self.aborted = true;
        self.host.parser_was_aborted();
    }

    /// What `document.open()` did in a run (HTML section 8.4.2.1): the
    /// load's parser it replaced runs no deferred script and fetches no
    /// more of the document; a navigation under way stops, and one the
    /// scripts asked for before it is dropped.
    fn opened_document(&mut self, lent: &mut Lent<'_>, parser_aborted: bool, stop: bool) {
        if parser_aborted {
            self.blocking = None;
            self.deferred.clear();
            lent.network.cancel_document(lent.page.id());
        }
        if stop {
            self.navigation = None;
            self.stop_navigation = true;
        }
    }

    /// Whether `document.open()` stopped the navigation under way since
    /// this was last asked.
    pub(crate) fn take_stop_navigation(&mut self) -> bool {
        std::mem::take(&mut self.stop_navigation)
    }

    /// The `src` and `srcdoc` of its `iframe` as a run reached its blank
    /// before its frame was made (`blank_frame`); none otherwise.
    pub(crate) fn reached_source(&self) -> Option<&(Option<String>, Option<String>)> {
        self.host.reached_source.as_ref()
    }

    /// Whether `document.open()` ever opened the document.
    pub(crate) fn was_opened(&self) -> bool {
        self.host.reopened > 0
    }

    /// Whether `document.open()` left the document open, loading until
    /// `document.close()`.
    pub(crate) fn document_open(&self) -> bool {
        self.host.is_open()
    }

    /// Whether a document `document.open()` opened was closed since this
    /// was last asked: its load is over again, and its lifecycle's events
    /// come anew, as HTML's "the end" has them.
    pub(crate) fn take_reloaded(&mut self) -> bool {
        if self.host.reopened == self.reopened_seen || self.host.is_open() {
            return false;
        }
        self.reopened_seen = self.host.reopened;
        true
    }

    /// Says what the document's policies refused, or would have (M24.6,
    /// M33.1): each violation on the console, as a
    /// `securitypolicyviolation` event (a task) at `element` when it is
    /// connected and else at the document, and in a report to its
    /// policy's `report-uri`, at most [`MAX_REPORTS`] a document; `line`
    /// is where in the document it happened, 0 for no place.
    pub(crate) fn report_violations(
        &mut self,
        page: &Page,
        document: &Document,
        violations: Vec<Violation>,
        (element, line): (Option<NodeId>, u32),
    ) {
        for violation in violations {
            self.push(ConsoleEntry::of(
                ConsoleSource::Policy,
                violation_level(&violation),
                violation_text(&violation),
            ));
            self.announce(page, document, &violation, (element, line, 0));
        }
    }

    /// `violation`'s event and reports, as [`Scripts::report_violations`]
    /// makes them, its console line said already.
    fn announce(
        &mut self,
        page: &Page,
        document: &Document,
        violation: &Violation,
        (element, line, column): (Option<NodeId>, u32, u32),
    ) {
        {
            let target = element
                .filter(|&node| document.is_inclusive_ancestor(document.root(), node))
                .unwrap_or_else(|| document.root());
            let event = violation_event(violation, page, (line, column));
            self.post(
                Duration::ZERO,
                js::Task::Dispatch {
                    target: js::Target::Node(handle(target)),
                    event,
                },
            );
            self.queue_reports(violation, page, line);
        }
    }

    /// Queues `violation`'s report to each URL of its policy's
    /// `report-uri`, resolved against the document's URL.
    fn queue_reports(&mut self, violation: &Violation, page: &Page, line: u32) {
        let Some(document) = page.url() else {
            return;
        };
        for uri in &violation.report_uri {
            if self.reports_queued >= MAX_REPORTS {
                return;
            }
            if let Ok(url) = document.join(uri) {
                self.reports_queued += 1;
                self.reports.push((url, report_body(violation, page, line)));
            }
        }
    }

    /// The reports queued since the last time, each with the URL it goes
    /// to (M33.1).
    pub(crate) fn take_reports(&mut self) -> Vec<(Url, String)> {
        std::mem::take(&mut self.reports)
    }

    /// Runs `source`, a script element's; `at_insertion_point` for a
    /// parser-inserted one run where the parser stopped after it. An
    /// external script's element gets a `load` event after it runs, or an
    /// `error` event for a fetch that failed, which runs nothing (M26).
    fn run_source(&mut self, lent: &mut Lent<'_>, source: &Source, at_insertion_point: bool) {
        if source.failed {
            if let Some(element) = source.element {
                self.dispatch(
                    lent,
                    js::Target::Node(handle(element)),
                    js::EventInit::new("Event", "error"),
                );
            }
            return;
        }
        // A module script (D61): no `currentScript`, and its graph's
        // modules the realm was not given.
        if let Some(graph) = source.module {
            if let Some(run) = self.host.modules.take_run(graph) {
                // An inline one's text kept, as a classic script's, as it
                // runs: the document's other scripts share its URL.
                if let Some((text, line)) = &run.inline {
                    self.host.sources.keep(&run.url, *line, text);
                }
                let options = ScriptOptions::of_request(&run.template);
                let script = js::ModuleScript {
                    url: &run.url,
                    inline: run
                        .inline
                        .as_ref()
                        .map(|(text, line)| (text.as_str(), *line)),
                    modules: &run.modules,
                    options: self.host.options_number(options),
                };
                let how = How {
                    external: source.external,
                    ..How::default()
                };
                self.run_with(lent, how, |realm, host| {
                    realm.run_module(&script, host).map(|()| None)
                });
            }
            if source.external
                && let Some(element) = source.element
            {
                self.dispatch(
                    lent,
                    js::Target::Node(handle(element)),
                    js::EventInit::new("Event", "load"),
                );
            }
            return;
        }
        let script = Script {
            source: &source.text,
            url: &source.url,
            line: source.line,
            muted: source.muted,
            base: &source.base,
            options: self.host.options_number(source.options.clone()),
        };
        let how = How {
            element: source.element,
            external: source.external,
            at_insertion_point,
            nesting: 0,
        };
        self.run(lent, &script, how);
        if source.external
            && let Some(element) = source.element
        {
            self.dispatch(
                lent,
                js::Target::Node(handle(element)),
                js::EventInit::new("Event", "load"),
            );
        }
    }

    /// Makes the realm if there is none: whether there is one now. A
    /// realm that cannot be made stops the document's scripts.
    fn ensure_realm(&mut self, secure: bool) -> bool {
        dom::hook!("engine::scripts::ensure_realm");
        if self.stopped {
            return false;
        }
        if self.realm.is_none() {
            // The DevTools panel's page has its bridge (M36).
            let kind = if self.host.panel {
                js::RealmKind::DevTools
            } else {
                js::RealmKind::Window
            };
            let limits = js::Limits {
                secure,
                ..self.limits
            };
            let made = match &self.agent {
                Some(agent) => js::engine().realm_in(agent, kind, secure),
                None => js::engine().realm_of::<DocumentHost>(kind, limits, None),
            };
            match made {
                Ok(mut realm) => {
                    if let Some(frame) = self.frame {
                        realm.set_frame(frame);
                        realm.name_frame(Some(frame));
                    }
                    self.realm = Some(realm);
                    self.code_guarded = false;
                    // The most realms one agent held, for the site sweep.
                    if let Some(agent) = &self.agent {
                        let count = u32::try_from(agent.realm_count()).unwrap_or(u32::MAX);
                        let most = &mut self.host.sweep.most_realms_in_agent;
                        *most = (*most).max(count);
                    }
                }
                Err(error) => {
                    self.report(&error);
                    // A thread without room for scripts says so itself
                    // (G253); a realm that could not be made otherwise is
                    // out of memory.
                    if error.kind == ErrorKind::Stack {
                        self.halt();
                    } else {
                        self.stop();
                    }
                    return false;
                }
            }
            // The window's frames, made before it runs (M33.2).
            if !self.frame_list.is_empty() {
                self.apply_frame_list();
            }
        }
        true
    }

    /// Guards the realm's code from strings once the document's policies
    /// would refuse or report one (M33.1), before what runs next.
    fn guard_code(&mut self, lent: &mut Lent<'_>) {
        if self.code_guarded {
            return;
        }
        let Some(realm) = &mut self.realm else {
            return;
        };
        // A sweep build's corpus takes every document's code from strings
        // (`dump-scripts`), which the guard hands the host.
        if !cfg!(feature = "dump-scripts")
            && lent.page.csp(lent.document).eval_violations("").is_empty()
        {
            return;
        }
        let _ = realm.enter(&js::Task::GuardCode, &mut self.host);
        self.code_guarded = true;
    }

    /// The window's child frames are now named `names`, their elements'
    /// (M33.2): its realm's frames by index and name follow at once.
    pub(crate) fn set_frame_list(&mut self, names: Vec<String>) {
        if names != self.frame_list {
            self.frame_list = names;
            self.apply_frame_list();
        }
    }

    /// Makes the realm's frames by index and name, if it has one: none of
    /// it asks the host anything.
    fn apply_frame_list(&mut self) {
        if let Some(realm) = &mut self.realm {
            let task = js::Task::FrameList(self.frame_list.clone());
            let _ = realm.enter(&task, &mut self.host);
        }
    }

    /// Dispatches `event` at `target` as a task (M26): whether a listener
    /// canceled it, or `None` when nothing was dispatched, the document
    /// having no realm: one makes a realm only if its markup holds an
    /// event handler, there being no other listener. The caller does the
    /// event's default actions then, as a click's activation.
    /// Runs `task`: an event's dispatch as [`Scripts::dispatch`] does, any
    /// other in the realm the document has, if any (a `BroadcastChannel`
    /// message has no channel to go to in a document that has none).
    pub(crate) fn run_task(&mut self, lent: &mut Lent<'_>, task: js::Task) -> Option<bool> {
        match task {
            js::Task::Dispatch { target, event } => self.dispatch(lent, target, event),
            task => {
                self.realm.as_ref()?;
                Some(self.enter(lent, &task, 0))
            }
        }
    }

    pub(crate) fn dispatch(
        &mut self,
        lent: &mut Lent<'_>,
        target: js::Target,
        event: js::EventInit,
    ) -> Option<bool> {
        if self.realm.is_none()
            && (!has_handlers(lent.document, &mut self.handlers)
                || !self.ensure_realm(lent.page.is_secure_context()))
        {
            return None;
        }
        Some(self.enter(lent, &js::Task::Dispatch { target, event }, 0))
    }

    /// Runs one of the top layer's tasks (gap batch H): a realm made for
    /// it, as for a dispatch, when the document's handlers need one; its
    /// answer, `None` when no realm runs it.
    pub(crate) fn run_top_layer_task(
        &mut self,
        lent: &mut Lent<'_>,
        task: &js::Task,
    ) -> Option<bool> {
        if self.realm.is_none()
            && (!has_handlers(lent.document, &mut self.handlers)
                || !self.ensure_realm(lent.page.is_secure_context()))
        {
            return None;
        }
        Some(self.enter(lent, task, 0))
    }

    /// Whether an animation frame callback waits for the next frame.
    pub(crate) fn wants_frame(&self) -> bool {
        self.host.frame_wanted && !self.stopped
    }

    /// The bitmap of the canvas `node` and its generation (M30.3), if a
    /// script made its context.
    pub(crate) fn canvas_pixels(
        &mut self,
        node: NodeId,
    ) -> Option<(u64, std::sync::Arc<images::Image>)> {
        self.host.canvases.pixels(canvas::Owner::Element(node))
    }

    /// The bitmap of the canvas `node` as it is now, for a print.
    pub(crate) fn canvas_image(&self, node: NodeId) -> Option<std::sync::Arc<images::Image>> {
        self.host.canvases.image(node)
    }

    /// Shows `image` as the canvas `node`'s bitmap (M33): a comparison's
    /// fresh engine given the engine's.
    pub(crate) fn show_canvas(&mut self, node: NodeId, image: std::sync::Arc<images::Image>) {
        self.host.canvases.show(node, image);
    }

    /// Whether a canvas's bitmap changed since the last frame.
    pub(crate) fn canvases_changed(&self) -> bool {
        self.host.canvases.changed()
    }

    pub(crate) fn take_canvases_changed(&mut self) -> bool {
        self.host.canvases.take_changed()
    }

    /// Whether changes wait for mutation observers that no script's call
    /// took (gap batch A).
    pub(crate) fn mutations_waiting(&self, document: &Document) -> bool {
        !self.stopped && self.host.mutations_waiting(document)
    }

    /// Whether the document has resize or intersection observers that
    /// watch an element, so that frames measure (gap batch A).
    pub(crate) fn layout_observing(&self) -> bool {
        !self.stopped && self.host.layout_observers.observing()
    }

    /// How many times what the layout's observers watch changed.
    pub(crate) fn layout_generation(&self) -> u64 {
        self.host.layout_observers.generation()
    }

    /// The elements those observers watch, and their roots.
    pub(crate) fn layout_targets(&self) -> std::collections::HashSet<NodeId> {
        self.host.layout_observers.targets()
    }

    /// The observers' turn in a frame, after layout (D45): the entries
    /// `measured` makes, `skipped` the targets in contents an element
    /// skips, given to the realm as a task.
    pub(crate) fn observe_layout(
        &mut self,
        lent: &mut Lent<'_>,
        (measured, skipped): (
            &std::collections::HashMap<NodeId, Measured>,
            &std::collections::HashSet<NodeId>,
        ),
        viewport: (f32, f32),
        scale: f32,
        time: f64,
    ) {
        let document = &*lent.document;
        let told = self.host.layout_observers.observed(
            measured,
            viewport,
            scale,
            time,
            |ancestor, node| document.is_inclusive_ancestor(ancestor, node),
            (
                |node| document.owner_document(node) == document.root(),
                |node| skipped.contains(&node),
            ),
        );
        if let Some(told) = told {
            self.enter(lent, &js::Task::Observations(told), 0);
        }
    }

    /// Whether the document has `matchMedia()` lists, which each frame's
    /// update evaluates again (gap batch A).
    pub(crate) fn has_media_lists(&self) -> bool {
        !self.host.media_lists.is_empty() && !self.stopped
    }

    /// HTML's "evaluate media queries and report changes", in a frame's
    /// update before its animation frame callbacks: a `change` at each
    /// list whose answer for the window's medium changed.
    pub(crate) fn report_media(&mut self, lent: &mut Lent<'_>) {
        let changed = self.host.media_lists.changed(&lent.window.media);
        if !changed.is_empty() {
            self.enter(lent, &js::Task::MediaChanged(changed), 0);
        }
    }

    /// Runs the animation frame callbacks (M26) for a frame at `now`, in
    /// milliseconds on the document's clock.
    pub(crate) fn run_frames(&mut self, lent: &mut Lent<'_>, now: f64) {
        if !self.wants_frame() {
            return;
        }
        self.host.frame_wanted = false;
        self.enter(lent, &js::Task::AnimationFrames(now), 0);
    }

    /// The document's time origin, if it has one.
    pub(crate) fn origin(&self) -> Option<TimeOrigin> {
        self.host.origin
    }

    /// The styles the last run's scripts flushed, with the document's
    /// version they are of: the before-change style of a frame's cascade
    /// when they are newer than the frame's (D75).
    pub(crate) fn flushed_styles(&self) -> Option<(u64, &style::Styles)> {
        self.host.flushed_styles()
    }

    /// Runs `script` in the document's realm, made if it has none, with
    /// what the run needs lent to the host, then the microtask checkpoint
    /// that follows a script (HTML section 8.1.4.4); its errors and those
    /// of the jobs the checkpoint runs go to the console, and the scripts
    /// it inserted or wrote that are to be fetched are fetched. What it
    /// ended with, unless it failed or the document runs no scripts.
    pub(crate) fn run(
        &mut self,
        lent: &mut Lent<'_>,
        script: &Script<'_>,
        how: How,
    ) -> Option<Completion> {
        // Kept for what its errors name: a muted one's name nothing.
        if !script.muted {
            self.host
                .sources
                .keep(script.url, script.line, script.source);
        }
        self.run_with(lent, how, |realm, host| realm.run(script, host).map(Some))
    }

    /// Runs what `run` runs in the realm as [`Scripts::run`] runs a
    /// classic script: a module script too (D61).
    fn run_with(
        &mut self,
        lent: &mut Lent<'_>,
        how: How,
        run: impl FnOnce(
            &mut dyn Realm<DocumentHost>,
            &mut DocumentHost,
        ) -> Result<Option<Completion>, ScriptError>,
    ) -> Option<Completion> {
        if !self.ensure_realm(lent.page.is_secure_context()) {
            return None;
        }
        self.guard_code(lent);
        let _script = crate::phases::enter(crate::phases::Phase::Script);
        let realm = self.realm.as_mut()?;
        let host = &mut self.host;
        let insertion_point = how.at_insertion_point
            && lent
                .parser
                .as_deref_mut()
                .and_then(html::Load::parser)
                .map(html::Parser::push_insertion_point)
                .is_some();
        host.in_flight = self.fetching.len();
        let others = lend_others(self.agent.as_ref(), lent);
        host.lend(lent, how, self.blocking.is_some());
        let result = run(realm.as_mut(), host);
        let errors = realm.checkpoint(host);
        // Out of memory too when a crypto job would have passed the heap
        // (G255 step 7, the lead's ruling).
        let dead =
            realm.dead().is_some() || host.lane.as_ref().is_some_and(|lane| lane.out_of_memory);
        // The sweep of the trees held for custom elements, and the
        // collection the document's growth asks for, before the host
        // frees what they released.
        let collect = host.collection_due();
        realm.sweep(host, collect);
        host.sweep();
        let mut outputs = host.give_back(lent);
        take_others_back(others, lent);
        if insertion_point
            && let Some(parser) = lent.parser.as_deref_mut().and_then(html::Load::parser)
        {
            parser.pop_insertion_point();
        }
        self.outputs_before(lent, &mut outputs);
        let completion = match result {
            Ok(completion) => completion,
            Err(error) => {
                self.report(&error);
                None
            }
        };
        for error in &errors {
            self.report(error);
        }
        self.outputs_after(lent, outputs);
        if dead {
            self.stop();
        }
        completion
    }

    /// What a run gave back, its first part (the console, the policies'
    /// refusals, the errors counted), said before the run's own result.
    fn outputs_before(&mut self, lent: &mut Lent<'_>, outputs: &mut Outputs) {
        // What the run reached of documents not lent to it (G90 phase 4),
        // for the site sweep.
        self.host.sweep.documents_not_lent += js::take_unlent_calls();
        for entry in std::mem::take(&mut outputs.console) {
            self.push(entry);
        }
        // What its policies refused while it ran, in order (M33.1).
        // The host said them on the console as they came.
        for (violation, element, (line, column)) in std::mem::take(&mut outputs.violations) {
            self.announce(
                lent.page,
                lent.document,
                &violation,
                (element, line, column),
            );
        }
        let violations = lent.page.take_violations();
        self.report_violations(lent.page, lent.document, violations, (None, 0));
        self.errors += outputs.errors;
    }

    /// The rest of what a run gave back: what it started, wanted and
    /// changed of the document's state.
    fn outputs_after(&mut self, lent: &mut Lent<'_>, outputs: Outputs) {
        self.start_wanted(lent, outputs.wanted, outputs.modules, &outputs.order);
        self.after_modules(lent, outputs.thrown);
        self.start_fetches(lent, outputs.fetches, outputs.aborted);
        self.start_sockets(lent);
        self.start_sources(lent);
        self.start_media(lent);
        self.font_changes.extend(outputs.fonts);
        if outputs.viewport.is_some() {
            self.owner_viewport = outputs.viewport;
        }
        self.posted.extend(outputs.messages);
        self.drop_tasks_of(&outputs.terminated);
        self.events.extend(outputs.events);
        self.focused |= outputs.focused;
        self.scrolls.extend(outputs.scrolls);
        if let Some(highlights) = outputs.highlights {
            self.highlights = highlights;
        }
        if let Some(selection) = outputs.selection {
            self.selection = selection;
        }
        self.snapped.extend(outputs.snapped);
        if outputs.notice.is_some() {
            self.notice = outputs.notice;
        }
        if outputs.picker.is_some() {
            self.picker = outputs.picker;
        }
        self.opened_document(lent, outputs.parser_aborted, outputs.stop_navigation);
        if outputs.navigation.is_some() {
            self.navigation = outputs.navigation;
        }
        self.history.extend(outputs.history);
        if self.history_base.is_none() {
            self.history_base = outputs.url_before_history;
        }
    }

    /// Lends the document's host to its realm while a run of another
    /// realm of its agent is under way (G90): what that run asks of this
    /// document, through its objects, the host answers. Whether it was.
    pub(crate) fn lend_out(&mut self, lent: &mut Lent<'_>) -> bool {
        // Lent already (a lending within another's take-back): its host
        // is the realm's, and stays.
        let Some(realm) = self.realm.as_mut().filter(|realm| !realm.is_lent()) else {
            return false;
        };
        self.host.in_flight = self.fetching.len();
        self.host
            .lend(lent, How::default(), self.blocking.is_some());
        self.lent_calls = self.host.calls;
        realm.lend(std::mem::take(&mut self.host));
        true
    }

    /// Lends the document, whose realm is not made, to its agent for a run
    /// of another of the agent's realms (G90 phase 3 (b)): if the run
    /// reaches it, its realm is made then, and the document lent to it.
    /// Whether it was.
    pub(crate) fn lend_unborn(&mut self, lent: &mut Lent<'_>) -> bool {
        if !self.may_lend_unborn() {
            return false;
        }
        let (Some(agent), Some(frame)) = (self.agent.clone(), self.frame) else {
            return false;
        };
        self.host.in_flight = self.fetching.len();
        self.host
            .lend(lent, How::default(), self.blocking.is_some());
        self.lent_calls = self.host.calls;
        agent.lend_unborn(frame, std::mem::take(&mut self.host));
        self.unborn_lent = true;
        true
    }

    /// Whether its document, with no realm, may be lent to its agent
    /// ([`Scripts::lend_unborn`]).
    pub(crate) fn may_lend_unborn(&self) -> bool {
        self.realm.is_none()
            && !self.unborn_lent
            && !self.stopped
            && self.agent.is_some()
            && self.frame.is_some()
    }

    /// Whether its document is lent to its agent with no realm.
    pub(crate) fn is_lent_unborn(&self) -> bool {
        self.unborn_lent
    }

    /// Takes back what [`Scripts::lend_unborn`] lent: from the realm the
    /// run made for it as it reached it, which is its own from now on,
    /// or as lent. Whether the run did anything of it.
    pub(crate) fn take_back_unborn(&mut self, lent: &mut Lent<'_>) -> bool {
        if !std::mem::take(&mut self.unborn_lent) {
            return false;
        }
        let (Some(agent), Some(frame)) = (self.agent.clone(), self.frame) else {
            return false;
        };
        if let Some(realm) = agent.take_made(frame) {
            self.realm = Some(realm);
            // Guarded as it was made, if its policies say so.
            self.code_guarded = !lent.page.csp(lent.document).eval_violations("").is_empty();
            let count = u32::try_from(agent.realm_count()).unwrap_or(u32::MAX);
            let most = &mut self.host.sweep.most_realms_in_agent;
            *most = (*most).max(count);
            return self.take_back(lent);
        }
        let Some(host) = agent.take_unborn(frame) else {
            return false;
        };
        self.host = host;
        let touched = self.host.touched_since(self.lent_calls);
        let mut outputs = self.host.give_back(lent);
        if touched {
            self.outputs_before(lent, &mut outputs);
            self.outputs_after(lent, outputs);
        }
        touched
    }

    /// Takes `realm` as its own: the realm a run of its agent made for its
    /// frame's initial `about:blank` as the run reached the `iframe` it
    /// inserted, before the frame was made (G90 phase 3 (b)). The blank
    /// that run made and changed is the document from now on; the page
    /// stays the engine's, of the same origin and policies.
    pub(crate) fn adopt_made(
        &mut self,
        lent: &mut Lent<'_>,
        mut realm: Box<dyn js::Realm<DocumentHost>>,
    ) -> bool {
        if self.realm.is_some() || self.unborn_lent {
            return false;
        }
        let Some(mut host) = realm.reclaim() else {
            return false;
        };
        host.forget_page();
        self.realm = Some(realm);
        self.code_guarded = !lent.page.csp(lent.document).eval_violations("").is_empty();
        if let Some(agent) = &self.agent {
            let count = u32::try_from(agent.realm_count()).unwrap_or(u32::MAX);
            let most = &mut host.sweep.most_realms_in_agent;
            *most = (*most).max(count);
        }
        self.host = host;
        let mut outputs = self.host.give_back(lent);
        self.outputs_before(lent, &mut outputs);
        self.outputs_after(lent, outputs);
        true
    }

    /// Whether it has a realm its document may be lent to, not lent now
    /// ([`Scripts::lend_out`]): what a lending asks before it gathers
    /// what it lends.
    pub(crate) fn may_lend(&self) -> bool {
        self.realm.as_ref().is_some_and(|realm| !realm.is_lent())
    }

    /// Whether its document is lent to its realm ([`Scripts::lend_out`]).
    pub(crate) fn is_lent(&self) -> bool {
        self.realm.as_ref().is_some_and(|realm| realm.is_lent())
    }

    /// Takes back what [`Scripts::lend_out`] lent, and does what the
    /// other realm's run did of this document as its own runs' would be:
    /// whether it did anything of it.
    pub(crate) fn take_back(&mut self, lent: &mut Lent<'_>) -> bool {
        let Some(host) = self.realm.as_mut().and_then(|realm| realm.reclaim()) else {
            return false;
        };
        self.host = host;
        let touched = self.host.touched_since(self.lent_calls);
        let mut outputs = self.host.give_back(lent);
        if touched {
            self.outputs_before(lent, &mut outputs);
            self.outputs_after(lent, outputs);
        }
        touched
    }

    /// Starts the scripts a run wanted, classic `wanted` and `modules`,
    /// in the order the run found them (`order`, true for a module):
    /// those to run in order as soon as possible keep it.
    fn start_wanted(
        &mut self,
        lent: &mut Lent<'_>,
        wanted: Vec<Wanted>,
        modules: Vec<ModuleWanted>,
        order: &[bool],
    ) {
        let (mut wanted, mut modules) = (wanted.into_iter(), modules.into_iter());
        for &module in order {
            match module {
                true => {
                    if let Some(module) = modules.next() {
                        self.start_module(lent, module);
                    }
                }
                false => {
                    if let Some(classic) = wanted.next() {
                        self.fetch(lent, classic);
                    }
                }
            }
        }
        for classic in wanted {
            self.fetch(lent, classic);
        }
        for module in modules {
            self.start_module(lent, module);
        }
    }

    /// What a run left for the module graphs (D61): the import maps that
    /// were none reported, and the `import()`s it made fetched.
    fn after_modules(&mut self, lent: &mut Lent<'_>, thrown: Vec<(import_map::MapError, u32)>) {
        for (error, line) in thrown {
            self.throw(lent, &error, line);
        }
        if !self.stopped && self.host.modules.busy() {
            self.advance_modules(lent);
        }
    }

    /// Runs `task` in the document's realm (M26) as [`Scripts::run`]
    /// runs a script, `nesting` the timer nesting level of the task it
    /// is, then the microtask checkpoint; nothing if the document has no
    /// realm or runs no scripts. Whether the event it dispatched was
    /// canceled.
    pub(crate) fn enter(&mut self, lent: &mut Lent<'_>, task: &js::Task, nesting: u32) -> bool {
        if self.stopped {
            return false;
        }
        // A node freed since its event was queued has no one to hear it:
        // a detached tree is freed only once no script has an object for
        // any node of it, and its listeners went with those objects (the
        // site sweep's ddg: a preload `<link>` taken out, its `load` come
        // after). Its handle names no node, or another in its place.
        if let js::Task::Dispatch {
            target: js::Target::Node(node),
            ..
        } = task
            && dom::NodeId::from_bits(node.0).is_none_or(|id| !lent.document.contains(id))
        {
            return false;
        }
        // What the page does, counted for the site sweep.
        let kind = match task {
            js::Task::Timer(_) => 0,
            js::Task::AnimationFrames(_) => 1,
            js::Task::Dispatch { .. } => 2,
            js::Task::Fetched { .. } => 3,
            js::Task::Message { .. } => 4,
            js::Task::Observations(_) => 6,
            _ => 5,
        };
        self.host.sweep.tasks[kind] += 1;
        if kind == 5 {
            *self
                .host
                .sweep
                .other_tasks
                .entry(task_kind(task))
                .or_default() += 1;
        }
        self.guard_code(lent);
        let Some(realm) = self.realm.as_mut() else {
            return false;
        };
        let host = &mut self.host;
        let how = How {
            nesting,
            ..How::default()
        };
        host.in_flight = self.fetching.len();
        let others = lend_others(self.agent.as_ref(), lent);
        host.lend(lent, how, self.blocking.is_some());
        let result = {
            let _script = crate::phases::enter(crate::phases::Phase::Script);
            realm.enter(task, host)
        };
        let errors = realm.checkpoint(host);
        let dead =
            realm.dead().is_some() || host.lane.as_ref().is_some_and(|lane| lane.out_of_memory);
        let collect = host.collection_due();
        realm.sweep(host, collect);
        host.sweep();
        let mut outputs = host.give_back(lent);
        take_others_back(others, lent);
        self.outputs_before(lent, &mut outputs);
        let canceled = match result {
            Ok(canceled) => canceled,
            Err(error) => {
                self.report(&error);
                false
            }
        };
        for error in &errors {
            self.report(error);
        }
        self.outputs_after(lent, outputs);
        if dead {
            self.stop();
        }
        canceled
    }

    /// The document as the service workers' client (M39), as
    /// [`workers::DocumentWorkers::service_client`] makes it.
    pub(crate) fn service_client(
        &self,
        key: &crate::storage::AreaKey,
        page: u64,
        url: net::Url,
        nested: bool,
    ) -> crate::service_worker::page::Client {
        self.host
            .workers
            .service_client(key, page, url.clone(), url, nested)
    }

    /// The document is left for another, whose response came (M39): it is
    /// the service workers' client no more.
    pub(crate) fn leave_service_workers(&self) {
        self.host
            .workers
            .service_gone
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Gives the document what the service workers told it (M39), as its
    /// own host would.
    pub(crate) fn tell_service_worker(&self, task: String) {
        self.host
            .workers
            .inbox()
            .send(workers::WorkerMessage::ServiceWorker(task));
    }

    /// Its id as the service workers' client (M39).
    pub(crate) fn service_id(&self) -> String {
        self.host.workers.service_id.clone()
    }

    /// Its id as the service workers' client is `id` (M39 step 6).
    pub(crate) fn set_service_id(&mut self, id: String) {
        self.host.workers.set_service_id(id);
    }

    /// Takes what the document's workers sent (M31): their messages,
    /// errors and ends queued as tasks from `now`, their console lines
    /// put in the document's console.
    pub(crate) fn take_worker_messages(&mut self, now: Duration) {
        // And what the crypto lane did for it (G255 step 7), its keys made
        // the realm's as each settles.
        if let Some(lane) = &mut self.host.lane {
            for (json, bytes) in lane.settled(&mut self.host.crypto_keys) {
                self.posted.push_back((now, js::Task::Crypto(json, bytes)));
            }
        }
        while let Some(message) = self.host.workers.mailbox.try_take() {
            let (id, event) = match message {
                workers::WorkerMessage::FromWorker(id, event) => (id, event),
                workers::WorkerMessage::Frame((number, size, image)) => {
                    self.host.canvases.placeholder_frame(number, size, image);
                    continue;
                }
                workers::WorkerMessage::Port(port, data) => {
                    let task = js::Task::Message {
                        target: js::MessageTarget::Port(port),
                        data,
                        origin: String::new(),
                    };
                    self.posted.push_back((now, task));
                    continue;
                }
                // What the service workers' host told the document (M39).
                workers::WorkerMessage::ServiceWorker(text) => {
                    self.posted.push_back((now, js::Task::ServiceWorker(text)));
                    continue;
                }
                // What the document's Web Audio told it (M40).
                workers::WorkerMessage::Audio(text, bytes) => {
                    self.posted.push_back((now, js::Task::Audio(text, bytes)));
                    continue;
                }
                // What the GPU process told its WebGPU (M41).
                workers::WorkerMessage::Gpu(text, bytes) => {
                    self.posted.push_back((now, js::Task::Gpu(text, bytes)));
                    continue;
                }
                // A WebGPU canvas's frame, its bitmap now (M41).
                workers::WorkerMessage::GpuFrame(handle, frame) => {
                    let owner = if handle < 0.0 {
                        canvas::Owner::Offscreen((-handle) as u32)
                    } else {
                        match dom::NodeId::from_bits(handle as u64) {
                            Some(node) => canvas::Owner::Element(node),
                            None => continue,
                        }
                    };
                    self.host.canvases.gpu_frame(owner, &frame);
                    continue;
                }
                // What its media elements told it (M40).
                workers::WorkerMessage::Media(text) => {
                    self.posted.push_back((now, js::Task::Media(text)));
                    continue;
                }
                _ => continue,
            };
            match self.host.workers.workers.receive(id, event) {
                workers::Received::Task(task) => self.posted.push_back((now, task)),
                workers::Received::Console(entry) => self.push(entry),
                workers::Received::Nothing => {}
            }
        }
    }

    /// The user activated the document (M40): its audio contexts waiting
    /// for it start.
    pub(crate) fn audio_activated(&mut self) {
        if self.host.audio.waiting() {
            self.host.audio.activated();
        }
    }

    /// Whether the document has a worker that has not ended (M31).
    pub(crate) fn has_workers(&self) -> bool {
        self.host.workers.workers.any()
    }

    /// Whether an audio context of the document renders now.
    pub(crate) fn renders_sound(&self) -> bool {
        !self.stopped && self.host.audio.rendering()
    }

    /// The sizes the placeholder canvases are to take (M31.4), taken.
    pub(crate) fn take_placeholder_resizes(&mut self) -> Vec<(NodeId, (u32, u32))> {
        self.host.canvases.take_resizes()
    }

    /// The document's live workers, for the tests.
    #[cfg(test)]
    pub(crate) fn live_workers(&self) -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
        self.host.workers.workers.live()
    }

    /// Drops the tasks not yet run of the workers `terminated`: their
    /// objects hear nothing more.
    fn drop_tasks_of(&mut self, terminated: &[u32]) {
        if terminated.is_empty() {
            return;
        }
        self.posted.retain(|(_, task)| {
            let worker = match task {
                js::Task::Message {
                    target: js::MessageTarget::Worker(worker),
                    ..
                }
                | js::Task::WorkerError { worker, .. }
                | js::Task::WorkerEnded(worker) => *worker,
                _ => return true,
            };
            !terminated.contains(&worker)
        });
    }

    /// Gives the document its time origin, unless it has one.
    pub(crate) fn set_time_origin(&mut self, origin: TimeOrigin) {
        self.host.origin.get_or_insert(origin);
    }

    /// The document's navigation's times (Navigation Timing), which the
    /// engine sets as its steps come.
    pub(crate) fn navigation_timing(&mut self) -> &mut NavigationTiming {
        &mut self.host.navigation_timing
    }

    /// When the document's next task is due (M26): its next timer, or a
    /// fetch's answer (M27.1), which is due from when it came.
    pub(crate) fn next_task_at(&self) -> Option<Duration> {
        if self.stopped {
            return None;
        }
        let answer = self.answers.front().map(|(came, ..)| *came);
        let posted = self.posted.front().map(|(at, _)| *at);
        let content_loaded = self.content_loaded.map(|(at, _)| at);
        [self.host.timers.next_due(), answer, posted, content_loaded]
            .into_iter()
            .flatten()
            .min()
    }

    /// What the user did with the media element `node`'s controls (M40).
    pub(crate) fn media_control(
        &mut self,
        node: NodeId,
        action: crate::playback::Control,
        document: &Document,
        page: &Page,
        network: &mut Network,
    ) {
        let inbox = self.host.workers.inbox();
        let env = crate::playback::Env {
            document,
            page: Some(page),
            inbox: Some(inbox.clone()),
            activated: true,
        };
        self.host.media.control(node, action, &env);
        let id = page.id();
        self.host
            .media
            .start_pending(|request| network.media(id, request), Some(&inbox));
    }

    /// Hears its media elements' pipelines without a realm (M40): a
    /// document whose scripts do not run still plays, its events
    /// heard by none.
    pub(crate) fn hear_media_unscripted(&mut self, document: &Document, page: &Page) {
        let inbox = self.host.workers.inbox();
        let env = crate::playback::Env {
            document,
            page: Some(page),
            inbox: Some(inbox),
            activated: false,
        };
        let mut kept = VecDeque::new();
        for (at, task) in std::mem::take(&mut self.posted) {
            let js::Task::Media(text) = task else {
                kept.push_back((at, task));
                continue;
            };
            let Ok(told) = devtools::Json::parse(&text) else {
                continue;
            };
            let number = |name: &str| told.get(name).and_then(devtools::Json::as_f64);
            if let (Some(node), Some(generation), Some(report)) =
                (number("node"), number("generation"), told.get("report"))
                && let Some(node) = NodeId::from_bits(node as u64)
            {
                let _ = self
                    .host
                    .media
                    .report(node, generation as u64, report, &env);
            }
        }
        self.posted = kept;
    }

    /// A media key pressed on the document (M40 step 8): whether it did
    /// something.
    pub(crate) fn media_key(
        &mut self,
        key: &str,
        document: &Document,
        page: &Page,
        network: &mut Network,
    ) -> bool {
        let inbox = self.host.workers.inbox();
        let env = crate::playback::Env {
            document,
            page: Some(page),
            inbox: Some(inbox.clone()),
            activated: true,
        };
        let done = self.host.media.media_key(key, &env);
        let id = page.id();
        self.host
            .media
            .start_pending(|request| network.media(id, request), Some(&inbox));
        done
    }

    /// What the document's media elements show (M40).
    pub(crate) fn media_states(&self) -> Vec<(NodeId, layout::MediaState)> {
        self.host.media.states()
    }

    /// Whether a media element's load is under way, its resource neither
    /// read nor failed (2026-11-20, `Players::loading`).
    pub(crate) fn media_loading(&self) -> bool {
        self.host.media.loading()
    }

    /// Whether a WebSocket's handshake or an EventSource's connection is
    /// being made (G74): the network has yet to answer it.
    pub(crate) fn connecting(&self) -> bool {
        self.host.sockets.connecting() || self.host.event_sources.connecting()
    }

    /// Whether a media element plays, its time running in real time.
    pub(crate) fn media_playing(&self) -> bool {
        !self.stopped && self.host.media.playing()
    }

    /// The media players: for the tests.
    #[cfg(test)]
    pub(crate) fn media_mut(&mut self) -> &mut crate::playback::Players {
        &mut self.host.media
    }

    /// Whether a frame is wanted for them, and that it was asked for.
    pub(crate) fn media_wants_frame(&self) -> bool {
        self.host.media.wants_frame()
    }

    pub(crate) fn take_media_changed(&mut self) -> bool {
        self.host.media.take_changed()
    }

    /// The picture the video `node` shows now, and its number.
    pub(crate) fn video_pixels(&mut self, node: NodeId) -> Option<(u32, Arc<images::Image>)> {
        self.host.media.video_pixels(node)
    }

    /// Starts the media fetches the run's loads asked for (M40), and
    /// sends what its WebGPU calls queued (M41).
    /// Opens the WebSockets the run made (G74).
    fn start_sockets(&mut self, lent: &mut Lent<'_>) {
        for wanted in std::mem::take(&mut self.host.sockets.wanted) {
            let mut request = wanted.request;
            // Its policies were checked of its `ws:` URL as it was made.
            request.csp = None;
            if request.referrer_policy.is_none() {
                request.referrer_policy = Some(lent.page.referrer_policy(lent.document));
            }
            lent.network.open_socket(
                lent.page.id(),
                u64::from(wanted.id),
                request,
                wanted.protocols,
            );
        }
    }

    /// Takes what WebSocket `id`'s connection did (G74), which came at
    /// `now`: the events it fires, queued as tasks; what the console is
    /// to say of it, said.
    pub(crate) fn socket_arrived(
        &mut self,
        id: u64,
        update: crate::loader::SocketUpdate,
        now: Duration,
    ) {
        let Ok(id) = u32::try_from(id) else {
            return;
        };
        self.host.sockets.arrived(id, update);
        for said in std::mem::take(&mut self.host.sockets.said) {
            self.push(ConsoleEntry::of(
                ConsoleSource::Network,
                ConsoleLevel::Error,
                cut(said),
            ));
        }
        while let Some((json, bytes)) = self.host.sockets.tasks.pop_front() {
            self.posted.push_back((now, js::Task::Socket(json, bytes)));
        }
    }

    /// Opens the EventSources' connections the run made (G74), held to
    /// the document's policies as they stand.
    fn start_sources(&mut self, lent: &mut Lent<'_>) {
        for wanted in std::mem::take(&mut self.host.event_sources.wanted) {
            let mut request = wanted.request;
            request.csp = Some(lent.page.csp(lent.document).clone());
            if request.referrer_policy.is_none() {
                request.referrer_policy = Some(lent.page.referrer_policy(lent.document));
            }
            lent.network.open_source(
                lent.page.id(),
                u64::from(wanted.id),
                request,
                wanted.control,
            );
        }
    }

    /// Takes what EventSource `id`'s connection did (G74), which came at
    /// `now`: the events it fires, queued as tasks; what the console is
    /// to say of it, said.
    pub(crate) fn source_arrived(
        &mut self,
        id: u64,
        update: crate::loader::event_source::SourceUpdate,
        now: Duration,
    ) {
        let Ok(id) = u32::try_from(id) else {
            return;
        };
        self.host.event_sources.arrived(id, update);
        for said in std::mem::take(&mut self.host.event_sources.said) {
            self.push(ConsoleEntry::of(
                ConsoleSource::Network,
                ConsoleLevel::Error,
                cut(said),
            ));
        }
        while let Some(json) = self.host.event_sources.tasks.pop_front() {
            self.posted.push_back((now, js::Task::Source(json)));
        }
    }

    fn start_media(&mut self, lent: &mut Lent<'_>) {
        self.host.flush_gpu();
        if !self.host.media.fetch_pending() {
            return;
        }
        // The policies the document has now: a script parsed after a
        // `<meta>` policy runs before the page looks again (WPT's
        // media-src-blocked.sub.html).
        lent.page.update_policies(lent.document, lent.network);
        let page = lent.page.id();
        let inbox = self.host.workers.inbox();
        let network = &mut *lent.network;
        self.host
            .media
            .start_pending(|request| network.media(page, request), Some(&inbox));
    }

    /// What `changes` to the document mean to its media elements (M40):
    /// loads, resources selected, pauses; and the fetches they start.
    pub(crate) fn media_changed(
        &mut self,
        changes: &[dom::Change],
        document: &Document,
        page: &mut Page,
        network: &mut Network,
        activated: bool,
    ) {
        let inbox = self.host.workers.inbox();
        let env = crate::playback::Env {
            document,
            page: Some(page),
            inbox: Some(inbox.clone()),
            activated,
        };
        self.host.media.changed(changes, &env);
        // The policies the document has now, as a run's fetches have.
        if self.host.media.fetch_pending() {
            page.update_policies(document, network);
        }
        let id = page.id();
        self.host
            .media
            .start_pending(|request| network.media(id, request), Some(&inbox));
    }

    /// Starts the fetches a run asked for, on the document's page, and
    /// aborts those whose signals did (M27.1).
    fn start_fetches(
        &mut self,
        lent: &mut Lent<'_>,
        fetches: Vec<(u32, Request)>,
        aborted: Vec<u32>,
    ) {
        for (id, mut request) in fetches {
            let url = request.url.clone();
            // Held to the document's policies as they stand (M33.1).
            request.csp = Some(lent.page.csp(lent.document).clone());
            let fetch = lent.network.fetch(lent.page.id(), Target::Fetch, request);
            self.fetching.insert(fetch, (id, url));
        }
        for id in aborted {
            if let Some(fetch) = self
                .fetching
                .iter()
                .find(|(_, (of, _))| *of == id)
                .map(|(fetch, _)| *fetch)
            {
                self.fetching.remove(&fetch);
                lent.network.abort(fetch);
            }
        }
    }

    /// Takes the result of fetch `id` for a script's `fetch()`, which
    /// came at `now`: what the script may see of it, or a network error,
    /// queued as a task; why it failed goes to the console.
    pub(crate) fn fetch_arrived(
        &mut self,
        id: FetchId,
        result: Result<Response, LoadError>,
        now: Duration,
    ) {
        if let Some((script, url)) = self.fetching.remove(&id) {
            let answer = match result {
                Ok(response) => Some(fetch::answer(&response)),
                Err(error) => {
                    self.push(ConsoleEntry::of(
                        ConsoleSource::Network,
                        ConsoleLevel::Error,
                        cut(fetch::failure_text(&url, error)),
                    ));
                    None
                }
            };
            // In the order they came; those that came at one time, as
            // a hand's clock gives, in the order they were asked for.
            let at = self
                .answers
                .partition_point(|(came, of, _)| (*came, *of) <= (now, script));
            self.answers.insert(at, (now, script, answer));
        }
    }

    /// The task due first, taken: a timer's, with the nesting level of
    /// the task that runs it, or a fetch's answer, at level 0.
    pub(crate) fn take_next_task(&mut self) -> Option<(js::Task, u32)> {
        let timer = self.host.timers.next_due();
        let answer = self.answers.front().map(|(came, ..)| *came);
        // A message posted no later than the next timer and answer runs
        // first (M31).
        if let Some(&(at, _)) = self.posted.front()
            && timer.is_none_or(|due| at <= due)
            && answer.is_none_or(|came| at <= came)
        {
            let (_, task) = self.posted.pop_front()?;
            // An `import()`'s graph (D61): its modules given the realm
            // now, as a module script's are when it runs.
            if let js::Task::Imported {
                id, error: None, ..
            } = task
            {
                let Some((url, modules)) = self.host.modules.take_import(id) else {
                    return self.take_next_task();
                };
                let (modules, error) = match modules {
                    Ok(modules) => (modules, None),
                    Err(error) => (Vec::new(), Some(error)),
                };
                let task = js::Task::Imported {
                    id,
                    url,
                    modules,
                    error,
                };
                return Some((task, 0));
            }
            return Some((task, 0));
        }
        if answer.is_some_and(|came| timer.is_none_or(|due| came <= due)) {
            let (_, id, answer) = self.answers.pop_front()?;
            return Some((
                js::Task::Fetched {
                    id,
                    answer: answer.map(Box::new),
                },
                0,
            ));
        }
        let (id, nesting) = self.host.timers.take_next()?;
        Some((js::Task::Timer(id), nesting))
    }

    /// Whether the back-forward cache may keep the document: not when
    /// its realm died, nor while it has workers (M31), which end with it
    /// as it goes, nor while an `AudioContext` of its is open (M40), nor
    /// while a crypto job of its is on the lane (G255 step 7): it goes,
    /// and its job's lane with it, rather than the tab's next pages
    /// waiting behind a page not shown.
    pub(crate) fn keepable(&self) -> bool {
        !self.stopped
            && self.host.lane.as_ref().is_none_or(|lane| lane.jobs == 0)
            && !self.host.workers.workers.any()
            && !self.host.sockets.any()
            && !self.host.event_sources.any()
            && !self.host.audio.sounding()
            && !self.host.media.playing()
    }

    /// Collects the realm's garbage, as when the document is kept.
    pub(crate) fn collect(&mut self) {
        if let Some(realm) = &mut self.realm {
            realm.collect();
        }
    }

    /// The bytes of heap the realm holds; none without one.
    pub(crate) fn heap(&self) -> usize {
        self.realm.as_ref().map_or(0, |realm| realm.heap())
    }

    /// The document started again (M24.8): its realm goes, and the next
    /// script runs in a new one; its console stays, since what was run
    /// was run.
    pub(crate) fn restart(&mut self) {
        *self = Scripts {
            console: std::mem::take(&mut self.console),
            agent: self.agent.take(),
            frame: self.frame,
            agent_origin: std::mem::take(&mut self.agent_origin),
            member: self.member.take(),
            ..Scripts::with_limits(self.limits)
        };
        // Its old realm's jobs went with its old host.
        if let Some(lane) = self.lane.take() {
            self.use_lane(&lane);
        }
    }

    /// [`Self::use_lane`], unless it has one.
    pub(crate) fn ensure_lane(&mut self, lane: &lane::Lane) {
        if self.lane.is_none() {
            self.use_lane(lane);
        }
    }

    /// Runs its realm's PBKDF2 and RSA generation, and its workers', on
    /// `lane`, the renderer's (G255 step 7).
    pub(crate) fn use_lane(&mut self, lane: &lane::Lane) {
        self.host.lane = Some(webcrypto::Laned::new(lane.client(), self.limits.heap));
        self.host.workers.workers.lane = Some(lane.clone());
        self.lane = Some(lane.clone());
    }

    /// Makes its realm, when it does, in `agent`, named frame `frame`
    /// (G90): before its realm is made.
    pub(crate) fn join_agent(
        &mut self,
        agent: js::Agent<DocumentHost>,
        frame: u32,
        origin: String,
    ) {
        self.member = Some(agent.join());
        self.agent = Some(agent);
        self.frame = Some(frame);
        self.agent_origin = origin;
    }

    /// Its document is not its frame's any more (another took its place):
    /// the realms of its agent no longer find it by the frame (G90).
    pub(crate) fn leave_frame(&mut self) {
        if let Some(realm) = &mut self.realm {
            realm.name_frame(None);
        }
    }

    /// Its frame was removed (HTML's "destroy a child navigable"): a
    /// window of it a script kept answers as a closed one before its
    /// realm goes (2026-11-19).
    pub(crate) fn detach(&mut self) {
        if let Some(realm) = &mut self.realm
            && !realm.is_lent()
        {
            let _ = realm.enter(&js::Task::Detach, &mut self.host);
        }
    }

    /// Its frame went on to another document and this one goes (G90
    /// phase 3): its global, if a script of the agent holds it, answers
    /// as the frame's window from now on, before its realm goes.
    pub(crate) fn navigated(&mut self, blank: bool) {
        if let Some(realm) = &mut self.realm
            && !realm.is_lent()
        {
            let _ = realm.enter(&js::Task::Navigated(blank), &mut self.host);
        }
    }

    /// Its frame is shown by another renderer from now on (M34, G90,
    /// 2026-11-20): its global, if a script of the agent holds it,
    /// answers as the frame's window, another origin's, and its realm
    /// goes, not kept unnamed, so that nothing reaches this document.
    pub(crate) fn retire(&mut self) {
        self.navigated(false);
        if self.realm.as_ref().is_some_and(|realm| !realm.is_lent()) {
            self.halt();
            // Retired, not stopped for want of memory: the tab says
            // nothing (2026-11-21, Twitch: every cross-origin frame that
            // went to its own renderer put "Scripts stopped on this page:
            // out of memory" on the tab).
            self.just_stopped = false;
        }
    }

    /// Its document is its frame's again (back from the history).
    pub(crate) fn return_to_frame(&mut self) {
        if let (Some(realm), Some(frame)) = (&mut self.realm, self.frame) {
            realm.name_frame(Some(frame));
        }
    }

    /// The agent its realm is of, if it is made in a shared one.
    pub(crate) fn agent(&self) -> Option<&js::Agent<DocumentHost>> {
        self.agent.as_ref()
    }

    /// Whether its realm is made.
    #[cfg(test)]
    pub(crate) fn has_realm(&self) -> bool {
        self.realm.is_some()
    }

    fn stop(&mut self) {
        // A heap its origin's documents share (G90) says so, and how many
        // share it: their death is the agent's, not one page's leak alone.
        let shared = self.agent.as_ref().map_or(0, js::Agent::realm_count);
        self.halt();
        let text = if shared > 1 {
            format!(
                "Scripts stopped on this page: out of memory, in the heap the {shared} \
                 documents of {} in this tab share",
                self.agent_origin
            )
        } else {
            "Scripts stopped on this page: out of memory".to_owned()
        };
        self.push(ConsoleEntry::of(
            ConsoleSource::Engine,
            ConsoleLevel::Error,
            text,
        ));
    }

    /// Stops the page's scripts for good: [`Self::stop`] but for its
    /// word, for a cause reported already.
    fn halt(&mut self) {
        self.realm = None;
        // Its crypto jobs go with it.
        self.host.lane = None;
        self.host.forget_objects();
        self.host.timers.clear_all();
        self.host.workers.workers.terminate_all();
        self.stopped = true;
        self.just_stopped = true;
    }

    /// Reports `error` as HTML section 8.1.4.6 does, to the console: an
    /// uncaught exception and where it was thrown, or a rejection with no
    /// handler; a dead realm's refusal is not an error of the page's.
    pub(crate) fn report(&mut self, error: &ScriptError) {
        let host = &mut self.host;
        let callee = host.sources.callee(&error.url, error.line, error.column);
        host.sweep.note_error(error.kind, &error.message, callee);
        let Some(entry) = ConsoleEntry::of_error(error) else {
            return;
        };
        self.errors += 1;
        self.push(entry);
    }

    /// Queues `task`, which another frame posted (M33.2), from `at`.
    pub(crate) fn post(&mut self, at: Duration, task: js::Task) {
        self.posted.push_back((at, task));
    }

    /// Makes the document the DevTools panel's page (M36), before its
    /// realm is made: its window has the bridge to the browser.
    pub(crate) fn make_panel(&mut self) {
        self.host.panel = true;
    }

    /// Runs the DevTools console's `expression` (M36) with `$0` the node
    /// `selected`: its answer, a JSON object of its value's preview or
    /// its exception's; `None` when the document runs no scripts or the
    /// run gave none (its budget ran out).
    pub(crate) fn evaluate(
        &mut self,
        lent: &mut Lent<'_>,
        expression: String,
        selected: Option<NodeId>,
    ) -> Option<String> {
        if !self.ensure_realm(lent.page.is_secure_context()) {
            return None;
        }
        self.host.evaluating = true;
        let task = js::Task::Evaluate {
            expression,
            selected: selected.map(handle),
        };
        self.enter(lent, &task, 0);
        self.host.evaluating = false;
        self.host.evaluated.take()
    }

    /// What the DevTools panel's page sent the browser since this was
    /// last asked.
    pub(crate) fn take_devtools(&mut self) -> Vec<String> {
        std::mem::take(&mut self.host.devtools_out)
    }

    /// Makes the document's ports and workers' known to the tab's
    /// `router` (M33.2), so that a port may go to another frame: before
    /// its realm is made, while it has none.
    pub(crate) fn use_router(&mut self, router: ports::SharedRouter) {
        // The router it has already keeps its inbox, which the service
        // workers may have been given (M39).
        if self.realm.is_none()
            && !self.host.workers.workers.any()
            && !self.host.workers.uses(&router)
        {
            let lane = self.host.workers.workers.lane.take();
            self.host.workers = workers::DocumentWorkers::with_router(router);
            // Its workers' crypto lane stays the renderer's (G255 step 7).
            self.host.workers.workers.lane = lane;
        }
    }

    /// Queues the event `kind`, a simple one, at `element` as a task: a
    /// link's `load` or `error`.
    pub(crate) fn element_event(&mut self, element: NodeId, kind: &'static str) {
        self.post(
            Duration::ZERO,
            js::Task::Dispatch {
                target: js::Target::Node(handle(element)),
                event: js::EventInit::new("Event", kind),
            },
        );
    }

    /// Holds the event handler content attributes the parser set on
    /// `elements` to the document's policies as it sets them (HTML's
    /// attribute change steps, CSP 3 section 4.2.3): a refusal is said and
    /// reported at its element then, and not again when a script first
    /// reaches the element and its handler is made.
    pub(crate) fn check_parsed_handlers(
        &mut self,
        page: &mut Page,
        document: &Document,
        elements: &[NodeId],
    ) {
        for &element in elements {
            let Some(attrs) = document.attrs(element) else {
                continue;
            };
            let window = matches!(document.tag(element), Some("body" | "frameset"));
            for (name, value) in attrs {
                if !is_handler_attribute(name, window) {
                    continue;
                }
                let violations = page.csp(document).inline_violations(
                    net::csp::Inline::ScriptAttribute,
                    "",
                    value,
                );
                if violations.is_empty() {
                    continue;
                }
                if self.host.parsed_handlers.len() < MAX_PARSED_HANDLERS {
                    self.host.parsed_handlers.insert((element, value.clone()));
                }
                for violation in violations {
                    self.say(violation_level(&violation), violation_text(&violation));
                    self.announce(page, document, &violation, (Some(element), 0, 0));
                }
            }
        }
    }

    /// Writes `text` to the console at `level`: what the engine says of
    /// the document (M33.2: an iframe left empty).
    pub(crate) fn say(&mut self, level: ConsoleLevel, text: String) {
        self.push(ConsoleEntry::of(ConsoleSource::Engine, level, text));
    }

    /// Writes `entry` to the console: what the engine says of a resource
    /// of the document's (M36).
    pub(crate) fn log(&mut self, entry: ConsoleEntry) {
        self.push(entry);
    }

    fn push(&mut self, entry: ConsoleEntry) {
        if entry.source == ConsoleSource::Policy && entry.level == ConsoleLevel::Error {
            self.host.sweep.policy_refusals += 1;
        }
        if self.console.len() == MAX_CONSOLE_ENTRIES {
            self.console.pop_front();
        }
        self.console.push_back(entry);
    }

    /// What the site sweep counted of the document (`crate::sweep`).
    pub(crate) fn sweep(&self) -> &crate::sweep::SweepCounts {
        &self.host.sweep
    }

    /// The shadow trees' rule sets runs' first style queries kept of the
    /// last run's sheets (2026-11-26): for the tests.
    #[cfg(test)]
    pub(crate) fn shadow_sets_kept(&self) -> u64 {
        self.host.shadow_sets_kept
    }

    /// How many runs' first style queries kept the last run's sheets
    /// whole: for the tests.
    #[cfg(test)]
    pub(crate) fn sheets_kept(&self) -> u64 {
        self.host.sheets_kept
    }

    /// How many flushes started from the frame's styles: for the tests.
    #[cfg(test)]
    pub(crate) fn flushes_from_frame(&self) -> u64 {
        self.host.flushes_from_frame
    }

    /// How many times a script's ask brought the styles up to date: for
    /// the tests.
    #[cfg(test)]
    pub(crate) fn style_flushes(&self) -> u64 {
        self.host.style_flushes
    }

    /// How many times its document was laid out to size a frame shown in
    /// it (the frame-size gap): for the tests.
    #[cfg(test)]
    pub(crate) fn frame_box_layouts(&self) -> u64 {
        self.host.frame_box_layouts
    }

    /// How many times a rule list read its sheet's rules: for the tests.
    #[cfg(test)]
    pub(crate) fn rule_reads(&self) -> u64 {
        self.host.rule_reads
    }

    /// The console's entries since it was last taken.
    pub(crate) fn take_console(&mut self) -> Vec<ConsoleEntry> {
        self.console.drain(..).collect()
    }

    /// Where the document's scripting stands, scripting being on.
    pub(crate) fn state(&self) -> ScriptState {
        if self.stopped {
            ScriptState::Stopped {
                errors: self.errors,
            }
        } else {
            ScriptState::Running {
                errors: self.errors,
            }
        }
    }

    /// Whether the realm died since this was last asked.
    pub(crate) fn take_just_stopped(&mut self) -> bool {
        std::mem::take(&mut self.just_stopped)
    }
}

/// The handle a script holds `node` by (M25).
/// A number for a new `BroadcastChannel` (gap batch A): from a start of
/// the process's own, so that a renderer's do not meet another's, and
/// below 2^53, so that a script's number holds it.
pub(crate) fn broadcast_id() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::LazyLock;
    use std::sync::atomic::{AtomicU64, Ordering};
    static START: LazyLock<u64> = LazyLock::new(|| {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(u64::from(std::process::id()));
        (hasher.finish() >> 12) << 20
    });
    static NEXT: AtomicU64 = AtomicU64::new(0);
    (*START + NEXT.fetch_add(1, Ordering::Relaxed)) & ((1 << 53) - 1)
}

/// The static imports of the module `text` at `url` (D61), as `realm`
/// declares it apart; `None` without a realm or when it does not parse.
fn scan(
    realm: &mut Option<Box<dyn Realm<DocumentHost>>>,
    url: &str,
    text: &str,
) -> Option<Vec<js::ModuleRequest>> {
    realm.as_mut()?.module_requests(url, text).ok()
}

pub(crate) fn handle(node: NodeId) -> js::Handle {
    js::Handle(node.to_bits())
}

/// The most parser-set handlers kept as told of their refusal: past it,
/// a refusal is told again when a script reaches its element.
const MAX_PARSED_HANDLERS: usize = 4096;

/// The event types of GlobalEventHandlers' handlers, and of
/// DocumentAndElementEventHandlers', in order: what an element's `on...`
/// attribute sets (the bindings' list).
const ELEMENT_HANDLERS: &[&str] = &[
    "abort",
    "animationcancel",
    "animationend",
    "animationiteration",
    "animationstart",
    "auxclick",
    "beforeinput",
    "beforematch",
    "beforetoggle",
    "blur",
    "cancel",
    "canplay",
    "canplaythrough",
    "change",
    "click",
    "close",
    "command",
    "contextlost",
    "contextmenu",
    "contextrestored",
    "copy",
    "cuechange",
    "cut",
    "dblclick",
    "drag",
    "dragend",
    "dragenter",
    "dragleave",
    "dragover",
    "dragstart",
    "drop",
    "durationchange",
    "emptied",
    "ended",
    "error",
    "focus",
    "formdata",
    "gotpointercapture",
    "input",
    "invalid",
    "keydown",
    "keypress",
    "keyup",
    "load",
    "loadeddata",
    "loadedmetadata",
    "loadstart",
    "lostpointercapture",
    "mousedown",
    "mouseenter",
    "mouseleave",
    "mousemove",
    "mouseout",
    "mouseover",
    "mouseup",
    "paste",
    "pause",
    "play",
    "playing",
    "pointercancel",
    "pointerdown",
    "pointerenter",
    "pointerleave",
    "pointermove",
    "pointerout",
    "pointerover",
    "pointerup",
    "progress",
    "ratechange",
    "reset",
    "resize",
    "scroll",
    "scrollend",
    "scrollsnapchange",
    "scrollsnapchanging",
    "securitypolicyviolation",
    "seeked",
    "seeking",
    "select",
    "selectionchange",
    "selectstart",
    "slotchange",
    "stalled",
    "submit",
    "suspend",
    "timeupdate",
    "toggle",
    "transitioncancel",
    "transitionend",
    "transitionrun",
    "transitionstart",
    "volumechange",
    "waiting",
    "webkitanimationend",
    "webkitanimationiteration",
    "webkitanimationstart",
    "webkittransitionend",
    "wheel",
];

/// WindowEventHandlers' event types, in order, which a `body`'s or a
/// `frameset`'s `on...` attribute sets on its window.
const WINDOW_HANDLERS: &[&str] = &[
    "afterprint",
    "beforeprint",
    "beforeunload",
    "hashchange",
    "languagechange",
    "message",
    "messageerror",
    "offline",
    "online",
    "pagehide",
    "pagereveal",
    "pageshow",
    "pageswap",
    "popstate",
    "rejectionhandled",
    "storage",
    "unhandledrejection",
    "unload",
];

/// Whether the attribute `name` is an event handler content attribute,
/// of a `body` or a `frameset` when `window`.
fn is_handler_attribute(name: &str, window: bool) -> bool {
    let Some(kind) = name.strip_prefix("on") else {
        return false;
    };
    ELEMENT_HANDLERS.binary_search(&kind).is_ok()
        || (window && WINDOW_HANDLERS.binary_search(&kind).is_ok())
}

/// The elements the parser inserted among `changes`, with what they
/// hold: every element of `document` when the journal overflowed.
pub(crate) fn parsed_elements(document: &Document, changes: &[dom::Change]) -> Vec<NodeId> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut add = |node: NodeId| {
        for at in document.subtree(node) {
            if document.is_element(at) && seen.insert(at) {
                out.push(at);
            }
        }
    };
    for change in changes {
        match *change {
            dom::Change::Everything => {
                add(document.root());
                break;
            }
            dom::Change::Inserted { child, .. } => add(child),
            _ => {}
        }
    }
    out
}

/// Whether an element of `document` has an attribute that may be an
/// event handler, an `on...` one, as of the version `seen` was taken at.
fn has_handlers(document: &Document, seen: &mut Option<(u64, bool)>) -> bool {
    let version = document.version();
    if let Some((at, has)) = *seen
        && at == version
    {
        return has;
    }
    let has = document.subtree(document.root()).any(|node| {
        document
            .attrs(node)
            .is_some_and(|attrs| attrs.iter().any(|(name, _)| name.starts_with("on")))
    });
    *seen = Some((version, has));
    has
}

/// Where the module script `element` waits (D61): as soon as its graph
/// is fetched with `async`; else, inserted by the parser, once the
/// document is parsed, in order; inserted by a script, in order as soon
/// as possible.
pub(crate) fn module_place(document: &Document, element: NodeId, parser_inserted: bool) -> Place {
    if document.attr(element, "async").is_some() {
        Place::Soon
    } else if parser_inserted {
        Place::Deferred
    } else {
        Place::InOrder
    }
}

/// Where a parser-inserted script fetched for `element` waits: by its
/// `async` and `defer` attributes.
pub(crate) fn parser_place(document: &Document, element: NodeId) -> Place {
    if document.attr(element, "async").is_some() {
        Place::Soon
    } else if document.attr(element, "defer").is_some() {
        Place::Deferred
    } else {
        Place::Blocking
    }
}

/// The console's text for `error`, as HTML section 8.1.4.6 reports it;
/// none for a dead realm's refusal, which is no error of the page's, nor
/// for an exception a listener of the `error` event canceled (M26).
pub(crate) fn report_text(error: &ScriptError) -> Option<String> {
    let text = match error.kind {
        ErrorKind::Dead | ErrorKind::Handled => return None,
        ErrorKind::Rejection => format!("Uncaught (in promise) {}", error.message),
        ErrorKind::Budget | ErrorKind::Stack => error.message.clone(),
        ErrorKind::Exception | ErrorKind::Heap => format!("Uncaught {}", error.message),
    };
    Some(if error.url.is_empty() {
        text
    } else {
        format!("{text} at {}:{}:{}", error.url, error.line, error.column)
    })
}

/// The console's text for a policy's refusal of `what`.
pub(crate) fn refusal_text(what: &str, violation: &Violation) -> String {
    format!("Content-Security-Policy refused {what}: {violation}")
}

/// What the console says of `violation` (M33.1): a refusal, or what a
/// report-only policy would have refused.
pub(crate) fn violation_text(violation: &Violation) -> String {
    match violation.disposition {
        net::csp::Disposition::Enforce => refusal_text(&violation.what, violation),
        net::csp::Disposition::Report => format!(
            "Content-Security-Policy (report-only) would refuse {}: {violation}",
            violation.what
        ),
    }
}

/// The console's level for `violation`: an error for a refusal, a
/// warning for a report.
/// The most reports of violations a document sends (M33.1).
pub(crate) const MAX_REPORTS: usize = 100;

/// A URL as a report or an event gives it (CSP's "strip URL for use in
/// reports"): without its fragment; anything that is no URL as it is
/// (`inline`, `eval`, `wasm-eval`).
fn report_url(text: &str) -> String {
    match Url::parse(text) {
        Ok(url) => url.without_fragment().to_owned(),
        Err(_) => text.to_owned(),
    }
}

/// What a report names of a blocked URL (CSP's "strip URL for use in
/// reports"): one of a scheme other than HTTP's or a WebSocket's,
/// `data:` and `blob:` among them, by its scheme alone (WPT's
/// media-src-blocked-data-url.html, M40).
fn blocked_report_url(text: &str) -> String {
    match Url::parse(text) {
        // A WebSocket's URL is named whole, as the reference names it.
        Ok(url) if !matches!(url.scheme(), "http" | "https" | "ws" | "wss") => {
            url.scheme().to_owned()
        }
        _ => report_url(text),
    }
}

/// What a report or an event names of `violation`'s blocked URL: as
/// [`blocked_report_url`] gives it, but a frame's or an object's of
/// another origin by its origin alone, as the reference browser strips
/// those (crbug.com/633306; WPT's frame-src-blocked-path-matching).
fn blocked_of(violation: &Violation, page: &Page) -> String {
    if matches!(violation.effective.as_str(), "frame-src" | "object-src")
        && let Ok(url) = Url::parse(&violation.blocked)
        && matches!(url.scheme(), "http" | "https")
        && url.origin() != *page.origin()
    {
        return url.origin().serialization();
    }
    blocked_report_url(&violation.blocked)
}

/// Whether `violation` was of something at a URL, a request, rather
/// than of the document's own content: then it names no source file.
fn of_a_request(violation: &Violation) -> bool {
    !matches!(violation.blocked.as_str(), "inline" | "eval" | "wasm-eval")
}

/// The `securitypolicyviolation` event of `violation` in the document
/// of `page`, at `line` and `column` (CSP section 5.3, M33.1): bubbling
/// and composed, its violated directive the effective one, as the
/// reference browser has it.
fn violation_event(
    violation: &Violation,
    page: &Page,
    (line, column): (u32, u32),
) -> js::EventInit {
    let document = page
        .url()
        .map(|url| report_url(url.as_str()))
        .unwrap_or_default();
    let source = match of_a_request(violation) {
        true => String::new(),
        false => document.clone(),
    };
    let status = match page.url().map(Url::scheme) {
        Some("http" | "https") => 200.0,
        _ => 0.0,
    };
    js::EventInit::new("SecurityPolicyViolationEvent", "securitypolicyviolation")
        .with("bubbles", js::Field::Bool(true))
        .with("composed", js::Field::Bool(true))
        .with("documentURI", js::Field::String(document))
        .with("referrer", js::Field::String(page.referrer().to_owned()))
        .with("blockedURI", js::Field::String(blocked_of(violation, page)))
        .with(
            "violatedDirective",
            js::Field::String(violation.effective.clone()),
        )
        .with(
            "effectiveDirective",
            js::Field::String(violation.effective.clone()),
        )
        .with(
            "originalPolicy",
            js::Field::String(violation.policy.clone()),
        )
        .with("sourceFile", js::Field::String(source))
        .with("sample", js::Field::String(violation.sample.clone()))
        .with(
            "disposition",
            js::Field::String(violation.disposition.name().to_owned()),
        )
        .with("statusCode", js::Field::Number(status))
        .with("lineNumber", js::Field::Number(f64::from(line)))
        .with("columnNumber", js::Field::Number(f64::from(column)))
}

/// `violation`'s report, as `report-uri` sends it (CSP section 5.2,
/// `application/csp-report`): the reference browser's JSON.
fn report_body(violation: &Violation, page: &Page, line: u32) -> String {
    let document = page
        .url()
        .map(|url| report_url(url.as_str()))
        .unwrap_or_default();
    let source = match of_a_request(violation) {
        true => String::new(),
        false => document.clone(),
    };
    let status = match page.url().map(Url::scheme) {
        Some("http" | "https") => 200,
        _ => 0,
    };
    let text = [
        ("document-uri", document),
        ("referrer", page.referrer().to_owned()),
        ("violated-directive", violation.effective.clone()),
        ("effective-directive", violation.effective.clone()),
        ("original-policy", violation.policy.clone()),
        ("disposition", violation.disposition.name().to_owned()),
        ("blocked-uri", blocked_of(violation, page)),
    ]
    .iter()
    .map(|(name, value)| format!("\"{name}\":{}", json_string(value)))
    .collect::<Vec<_>>()
    .join(",");
    format!(
        "{{\"csp-report\":{{{text},\"line-number\":{line},\"source-file\":{},\
         \"status-code\":{status},\"script-sample\":{}}}}}",
        json_string(&source),
        json_string(&violation.sample)
    )
}

/// `text` as a JSON string.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(crate) fn violation_level(violation: &Violation) -> ConsoleLevel {
    match violation.disposition {
        net::csp::Disposition::Enforce => ConsoleLevel::Error,
        net::csp::Disposition::Report => ConsoleLevel::Warn,
    }
}

/// `document.title`'s getter (HTML section 3.1.7): the text of the
/// first `title` element in tree order, its ASCII white space stripped
/// and collapsed; empty without one.
pub(crate) fn document_title(document: &Document) -> String {
    document_title_of(document, document.root())
}

/// The title of `of`, the page's document or another (D67), as
/// [`document_title`] reads the page's.
pub(crate) fn document_title_of(document: &Document, of: NodeId) -> String {
    let Some(title) = document
        .subtree(of)
        .find(|&node| document.tag(node) == Some("title"))
    else {
        return String::new();
    };
    let text: String = document
        .children(title)
        .filter_map(|child| document.text(child))
        .collect();
    text.split(|c: char| c.is_ascii_whitespace())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether `element`'s legacy `for` and `event` attributes, when it has
/// both, name the window's load event; a script with others is not run
/// ("prepare the script element", step 21).
fn for_the_window(document: &Document, element: NodeId) -> bool {
    let (Some(event), Some(target)) = (
        document.attr(element, "event"),
        document.attr(element, "for"),
    ) else {
        return true;
    };
    let trim = |s: &str| {
        s.trim_matches(|c: char| c.is_ascii_whitespace())
            .to_ascii_lowercase()
    };
    trim(target) == "window" && matches!(trim(event).as_str(), "onload" | "onload()")
}

/// The request for a classic script at `url`: no-cors, made by the
/// page's document, its body held to [`MAX_SCRIPT_BYTES`], checked
/// against the document's `csp` at each hop; none for a page with no
/// URL, which fetches nothing.
fn script_request(page: &Page, url: Url, csp: Csp) -> Option<Request> {
    Some(
        Request::get(url, Destination::Script)
            .initiated_by(page.initiator()?)
            .with_body_limit(MAX_SCRIPT_BYTES)
            .with_csp(csp),
    )
}

/// The script a response to a script's fetch is (HTML's "fetch a
/// classic script"), or why it is none: it needs an ok status and a type
/// Fetch lets a script have. It is decoded by its BOM, else its type's
/// `charset`, else `fallback`; its errors are muted when the response is
/// CORS-cross-origin (HTML): opaque, its request having left the
/// document's origin without CORS (M27).
fn script_source(response: &Response, fallback: Encoding) -> Result<Source, String> {
    if !response.ok() {
        return Err(format!("status {}", response.status));
    }
    if net::mime::blocked_as_script(response.mime_type.as_ref(), &response.headers) {
        return Err(match &response.mime_type {
            Some(mime_type) => format!("{} is not a script's type", mime_type.essence()),
            None => "no type, under nosniff".to_owned(),
        });
    }
    let encoding = net::mime::legacy_extract_encoding(response.mime_type.as_ref(), fallback);
    let (text, _) = encoding::decode(&response.body, encoding);
    let muted = matches!(
        response.response_type,
        ResponseType::Opaque | ResponseType::OpaqueRedirect
    );
    Ok(Source {
        text,
        url: response.url().to_string(),
        // A muted script's `import()`s resolve against about:blank (HTML's
        // "create a classic script").
        base: if muted { "about:blank" } else { "" }.to_owned(),
        options: ScriptOptions::default(),
        line: 1,
        muted,
        element: None,
        external: true,
        failed: false,
        module: None,
    })
}

/// What a `script` element is (HTML section 4.12.1.1, "prepare the
/// script element", step 9 on).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScriptType {
    Classic,
    Module,
    ImportMap,
    SpeculationRules,
}

/// The type of the script `element` is, by its `type` and `language`
/// attributes; `None` when it is not a script at all.
pub(crate) fn script_type(document: &Document, element: NodeId) -> Option<ScriptType> {
    script_type_of(
        document.attr(element, "type"),
        document.attr(element, "language"),
    )
}

/// The type of a script whose `type` and `language` attributes are
/// these (M38: the preload scanner's hints have no element).
pub(crate) fn script_type_of(
    type_attr: Option<&str>,
    language: Option<&str>,
) -> Option<ScriptType> {
    let block_type = match (type_attr, language) {
        (Some(""), _) | (None, Some("")) | (None, None) => "text/javascript".to_owned(),
        (Some(value), _) => value.to_owned(),
        (None, Some(language)) => format!("text/{language}"),
    };
    let stripped = type_attr.map(|value| value.trim_matches(|c: char| c.is_ascii_whitespace()));
    if is_javascript_essence(&block_type) || stripped.is_some_and(is_javascript_essence) {
        return Some(ScriptType::Classic);
    }
    match block_type.to_ascii_lowercase().as_str() {
        "module" => Some(ScriptType::Module),
        "importmap" => Some(ScriptType::ImportMap),
        "speculationrules" => Some(ScriptType::SpeculationRules),
        _ => None,
    }
}

/// Whether `value` is a JavaScript MIME type essence match: one of the
/// essences, in any case, with no parameters (MIME Sniffing section 4.6).
fn is_javascript_essence(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    net::MimeType::parse(&lower).is_some_and(|mime| mime.essence() == lower && mime.is_javascript())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_strings_escape_quotes_backslashes_and_controls() {
        assert_eq!(
            json_string("a\"b\\c\nd\u{1}"),
            "\"a\\\"b\\\\c\\u000ad\\u0001\""
        );
        assert_eq!(json_string("caf\u{e9}"), "\"caf\u{e9}\"");
    }

    fn parsed(source: &str) -> Document {
        Document::from_node(&html::parse_document(source).expect("parsing never fails"))
    }

    /// Runs `script` as the engine runs one, `document` lent, of a page
    /// given to the engine and parsed whole.
    fn run(
        scripts: &mut Scripts,
        document: &mut Document,
        script: &Script<'_>,
    ) -> Option<Completion> {
        let mut page = Page::given(0);
        let mut network = Network::new();
        let mut lent = Lent {
            document,
            frames: None,
            images: None,
            animations: None,
            styled: None,
            page: &mut page,
            parser: None,
            network: &mut network,
            ready: ReadyState::Complete,
            window: WindowEnv::default(),
        };
        scripts.run(&mut lent, script, How::default())
    }

    fn script(source: &str) -> Script<'_> {
        Script {
            source,
            url: "https://example.com/",
            line: 1,
            muted: false,
            base: "",
            options: 0,
        }
    }

    /// `document.title` set to `value` in `document`, as a script's host
    /// sets it.
    fn set_document_title(document: &mut Document, value: &str) {
        let mut host = DocumentHost::default();
        host.document = std::mem::take(document);
        host.set_document_title(value);
        host.sweep();
        *document = std::mem::take(&mut host.document);
    }

    #[test]
    fn the_title_reads_and_writes_as_html_says() {
        let mut document = parsed("<title>  a \n b </title><p>x");
        assert_eq!(document_title(&document), "a b");
        set_document_title(&mut document, "new");
        assert_eq!(document_title(&document), "new");
        // None yet: one is made last in the head.
        let mut document = parsed("<meta charset=utf-8><p>x");
        assert_eq!(document_title(&document), "");
        set_document_title(&mut document, "  made  ");
        assert_eq!(document_title(&document), "made");
        let head = document
            .subtree(document.root())
            .find(|&n| document.tag(n) == Some("head"))
            .unwrap();
        let last = document.last_child(head).unwrap();
        assert_eq!(document.tag(last), Some("title"));
        // The empty string leaves the title element empty.
        set_document_title(&mut document, "");
        assert_eq!(document.children(last).count(), 0);
        // No document element: nothing.
        let mut empty = Document::new();
        set_document_title(&mut empty, "x");
        assert_eq!(empty.len(), 1);
        // The text replaced is freed, nothing holding it.
        let mut document = parsed("<title>old</title>");
        let before = document.len();
        set_document_title(&mut document, "new");
        assert_eq!(document.len(), before);
        document.validate().unwrap();
    }

    #[test]
    fn the_realms_garbage_is_due_as_the_documents_nodes_double() {
        // Objects of trees out of the document hold each other and go only
        // with the collector's pass: it is asked for as the nodes grow.
        let mut host = DocumentHost::default();
        host.document = parsed("<p>x");
        let grow = |host: &mut DocumentHost, to: usize| {
            while host.document.len() < to {
                host.document.create_element("p").unwrap();
            }
        };
        assert!(!host.collection_due());
        grow(&mut host, 1 << 14);
        assert!(host.collection_due());
        assert!(!host.collection_due());
        grow(&mut host, (1 << 15) - 1);
        assert!(!host.collection_due());
        grow(&mut host, 1 << 15);
        assert!(host.collection_due());
    }

    #[test]
    fn the_host_checks_what_the_bindings_check_and_replaces_the_document_element() {
        use js::{Call, Handle, ScriptingHost};
        let mut host = DocumentHost::default();
        host.document = parsed("<p>x");
        let html = host.document.document_element().unwrap();
        let handle = |node: NodeId| Handle(node.to_bits());
        let error = host
            .dom(Call::SetAttribute(handle(html), "a b".into(), "1".into()))
            .expect_err("a bad name");
        assert_eq!(error.name, "InvalidCharacterError");
        let error = host
            .dom(Call::CreateElement("1a".into(), None))
            .expect_err("a bad name");
        assert_eq!(error.name, "InvalidCharacterError");
        // The document's element may be replaced by another element.
        let made = match host.dom(Call::CreateElement("html".into(), None)) {
            Ok(js::Answer::Node(Some(made))) => made,
            other => panic!("{other:?}"),
        };
        let root = handle(host.document.root());
        host.dom(Call::Replace {
            parent: root,
            node: made,
            child: handle(html),
        })
        .expect("replaced");
        assert_eq!(
            host.document.document_element().map(|e| e.to_bits()),
            Some(made.0)
        );
        host.sweep();
        assert!(!host.document.contains(html), "the old element is freed");
        host.document.validate().unwrap();
    }

    #[test]
    fn a_script_reads_and_writes_the_document_and_logs() {
        let mut document = parsed("<title>Before</title>");
        let mut scripts = Scripts::default();
        let done = run(
            &mut scripts,
            &mut document,
            &script(
                "console.log('hello', 1); document.title = document.title + ' and after'; 'ok'",
            ),
        );
        assert_eq!(done, Some(Completion::String("ok".to_owned())));
        assert_eq!(document_title(&document), "Before and after");
        let console = scripts.take_console();
        assert_eq!(console.len(), 1);
        assert_eq!(console[0].text, "hello 1");
        assert!(scripts.take_console().is_empty());
        assert_eq!(scripts.state(), ScriptState::Running { errors: 0 });
    }

    #[test]
    fn errors_go_to_the_console_and_the_next_script_runs() {
        let mut document = parsed("<p>x");
        let mut scripts = Scripts::default();
        let inline = Script {
            source: "\nmissing()",
            url: "https://example.com/page.html",
            line: 4,
            muted: false,
            base: "",
            options: 0,
        };
        assert_eq!(run(&mut scripts, &mut document, &inline), None);
        assert!(run(&mut scripts, &mut document, &script("1")).is_some());
        let console = scripts.take_console();
        assert_eq!(
            console[0].text,
            "Uncaught ReferenceError: missing is not defined at https://example.com/page.html:5:1"
        );
        assert_eq!(console[0].level, ConsoleLevel::Error);
        // A rejection is told of in a task of its own, its report after
        // `unhandledrejection` (loader/rejection_tests.rs).
        assert_eq!(scripts.state(), ScriptState::Running { errors: 1 });
    }

    #[test]
    fn a_realm_out_of_memory_stops_the_documents_scripts() {
        let mut document = parsed("<p>x");
        let mut scripts = Scripts::with_limits(Limits {
            heap: 8 << 20,
            ..Limits::default()
        });
        run(
            &mut scripts,
            &mut document,
            &script("var kept = []; for (let i = 0; ; i++) kept.push('x'.repeat(1000) + i);"),
        );
        assert!(matches!(scripts.state(), ScriptState::Stopped { .. }));
        assert!(scripts.take_just_stopped());
        assert!(!scripts.take_just_stopped());
        assert_eq!(run(&mut scripts, &mut document, &script("1")), None);
        let console = scripts.take_console();
        assert_eq!(
            console.last().unwrap().text,
            "Scripts stopped on this page: out of memory"
        );
        // The document is the engine's again.
        assert_eq!(document.text_content(document.root()), "x");
    }

    #[test]
    fn the_console_keeps_its_last_entries_each_cut() {
        let mut document = parsed("<p>x");
        let mut scripts = Scripts::default();
        run(
            &mut scripts,
            &mut document,
            &script(
                "for (let i = 0; i < 1004; i++) console.log(i); \
                 console.log('y'.repeat(20000)); console.log('y'.repeat(16383) + '\\u00e9');",
            ),
        );
        let console = scripts.take_console();
        assert_eq!(console.len(), MAX_CONSOLE_ENTRIES);
        assert_eq!(console[0].text, "6");
        assert_eq!(console[998].text.len(), MAX_CONSOLE_MESSAGE);
        // Cut short of the character that would cross the limit.
        assert_eq!(console[999].text.len(), MAX_CONSOLE_MESSAGE - 1);
    }

    #[test]
    fn a_script_that_runs_too_long_is_stopped_and_said_so() {
        let mut document = parsed("<p>x");
        let mut scripts = Scripts::with_limits(Limits {
            steps: 10,
            ..Limits::default()
        });
        assert_eq!(
            run(&mut scripts, &mut document, &script("for (;;) {}")),
            None
        );
        let console = scripts.take_console();
        assert!(
            console[0]
                .text
                .starts_with("Script ran too long and was stopped at https://example.com/:1:"),
            "{}",
            console[0].text
        );
        // The realm lives on.
        assert!(run(&mut scripts, &mut document, &script("1")).is_some());
        assert_eq!(scripts.state(), ScriptState::Running { errors: 1 });
    }

    #[test]
    fn a_dead_realms_refusal_is_no_error_of_the_pages() {
        let mut scripts = Scripts::default();
        scripts.report(&ScriptError {
            kind: ErrorKind::Dead,
            message: "dead".to_owned(),
            url: String::new(),
            line: 0,
            column: 0,
            stack: Vec::new(),
        });
        assert!(scripts.take_console().is_empty());
        assert_eq!(scripts.state(), ScriptState::Running { errors: 0 });
    }

    #[test]
    fn a_restart_makes_a_new_realm_and_keeps_the_console() {
        let mut document = parsed("<p>x");
        let mut scripts = Scripts::with_limits(Limits {
            heap: 8 << 20,
            ..Limits::default()
        });
        let source = "console.log(typeof seen); var seen = 1; missing()";
        run(&mut scripts, &mut document, &script(source));
        scripts.restart();
        assert_eq!(scripts.state(), ScriptState::Running { errors: 0 });
        run(&mut scripts, &mut document, &script(source));
        let console: Vec<String> = scripts.take_console().into_iter().map(|e| e.text).collect();
        assert_eq!(console[0], "undefined");
        assert_eq!(console[2], "undefined");
        // The limits stay.
        run(
            &mut scripts,
            &mut document,
            &script(
                "var kept = []; for (let i = 0; i < 20000; i++) kept.push('x'.repeat(1000) + i);",
            ),
        );
        assert!(matches!(scripts.state(), ScriptState::Stopped { .. }));
    }

    #[test]
    fn a_scripts_request_is_no_cors_from_the_document_and_bounded() {
        let url = Url::parse("https://example.com/page.html").unwrap();
        let page = Page::fetched(
            1,
            url.clone(),
            encoding::UTF_8,
            None,
            net::AddressSpace::Public,
        );
        let script = Url::parse("https://example.com/a.js").unwrap();
        let csp = Csp::none(url.origin());
        let request = script_request(&page, script.clone(), csp.clone()).expect("a request");
        assert_eq!(request.url, script);
        assert_eq!(request.destination, Destination::Script);
        assert_eq!(request.mode, net::Mode::NoCors);
        assert_eq!(request.body_limit, Some(MAX_SCRIPT_BYTES));
        assert!(request.csp.is_some());
        assert_eq!(request.origin, Some(url.origin()));
        assert_eq!(request.initiator.map(|i| i.url), Some(url));
        assert!(script_request(&Page::given(2), script, csp).is_none());
    }

    #[test]
    fn a_scripts_errors_are_muted_when_its_response_is_cors_cross_origin() {
        let response = |response_type| Response {
            url_list: vec![Url::parse("https://example.com/a.js").unwrap()],
            status: 200,
            status_message: Vec::new(),
            headers: net::HeaderList::new(),
            body: b"1".to_vec(),
            mime_type: None,
            address_space: None,
            response_type,
            cors_exposed: Vec::new(),
            protocol: None,
        };
        let muted = |response_type| {
            script_source(&response(response_type), encoding::UTF_8)
                .unwrap()
                .muted
        };
        assert!(!muted(ResponseType::Basic));
        assert!(!muted(ResponseType::Cors));
        assert!(muted(ResponseType::Opaque));
        assert!(muted(ResponseType::OpaqueRedirect));
    }

    #[test]
    fn a_script_elements_type_is_its_type_or_language() {
        let types = |source: &str| {
            let document = parsed(source);
            document
                .subtree(document.root())
                .filter(|&n| document.tag(n) == Some("script"))
                .map(|n| script_type(&document, n))
                .collect::<Vec<_>>()
        };
        use ScriptType::*;
        assert_eq!(
            types(
                "<script></script><script type=''></script><script type=' TEXT/JavaScript '></script>\
                 <script language=javascript></script><script language=''></script>\
                 <script type=application/x-ecmascript language=vbscript></script>"
            ),
            [Some(Classic); 6]
        );
        assert_eq!(
            types(
                "<script type='text/javascript;charset=utf-8'></script><script type=text/plain></script>\
                 <script language=vbscript></script><script type=module></script>\
                 <script type=ImportMap></script><script type=speculationrules></script>"
            ),
            [
                None,
                None,
                None,
                Some(Module),
                Some(ImportMap),
                Some(SpeculationRules)
            ]
        );
    }
}

#[cfg(test)]
mod handler_tests {
    use super::*;

    #[test]
    fn handler_attributes_are_the_bindings_event_types() {
        assert!(ELEMENT_HANDLERS.windows(2).all(|w| w[0] < w[1]));
        assert!(WINDOW_HANDLERS.windows(2).all(|w| w[0] < w[1]));
        assert!(is_handler_attribute("onclick", false));
        assert!(is_handler_attribute("onpaste", false));
        assert!(!is_handler_attribute("onfoo", false));
        assert!(!is_handler_attribute("click", false));
        assert!(!is_handler_attribute("onhashchange", false));
        assert!(is_handler_attribute("onhashchange", true));
    }
}

/// A task's kind, as the site sweep names the ones it counts as "other"
/// (2026-11-26).
fn task_kind(task: &js::Task) -> &'static str {
    match task {
        js::Task::WorkerError { .. } => "workerError",
        js::Task::WorkerEnded { .. } => "workerEnded",
        js::Task::FrameList { .. } => "frameList",
        js::Task::GuardCode => "guardCode",
        js::Task::Detach => "detach",
        js::Task::Navigated { .. } => "navigated",
        js::Task::DevTools { .. } => "devTools",
        js::Task::Evaluate { .. } => "evaluate",
        js::Task::Idb => "idb",
        js::Task::ServiceWorker { .. } => "serviceWorker",
        js::Task::Gpu { .. } => "gpu",
        js::Task::Audio { .. } => "audio",
        js::Task::Media { .. } => "media",
        js::Task::Animations { .. } => "animations",
        js::Task::Broadcast { .. } => "broadcast",
        js::Task::Mutations => "mutations",
        js::Task::Construct { .. } => "construct",
        js::Task::Reactions => "reactions",
        js::Task::PopState { .. } => "popState",
        js::Task::MediaChanged { .. } => "mediaChanged",
        js::Task::CloseRequest { .. } => "closeRequest",
        js::Task::LightDismiss { .. } => "lightDismiss",
        js::Task::Interest { .. } => "interest",
        js::Task::Imported { .. } => "imported",
        js::Task::Socket { .. } => "socket",
        js::Task::Source { .. } => "source",
        js::Task::Crypto { .. } => "crypto",
        _ => "else",
    }
}
