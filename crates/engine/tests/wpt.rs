//! The web-platform-tests subset (M17, T1.1; its grid tests M18's): the
//! tests under `tests/wpt/`, which `examples/wpt.rs` chose and copied
//! from upstream, run as `wptrunner` would run them, against
//! `expectations.txt`.
//!
//! The directory is served from the `net` crate's test server on
//! 127.0.0.1, so a test and its stylesheets load through the engine's
//! own loader by their URLs. The testharness tests' server listens on a
//! second port too, another origin, and over TLS on a third, with a
//! certificate for the runner's hosts from a root made for the run that
//! only the runner's clients trust; the Python handlers of WPT the tests
//! need are written natively, and so is the `header` pipe. Each test is loaded in an engine of its
//! own, with the bundled font, at 800 by 600, on as many threads as
//! there are cores, its scripts run as a browser under `wptrunner` runs
//! them (M24). A test's animations and transitions are drawn at
//! their first frame, the document's timeline at zero (M22), as the
//! reference browser's capture of a test that does not wait shows them:
//! paused, or at a negative delay, they show the moment they ask for.
//! A page's clock is a hand's, moved by the runner: a test that keeps
//! `reftest-wait` on its root element (a crashtest, `test-wait`) is sent
//! `TestRendered` after its first frame and has its timers, animation
//! frames and rendering steps run, the clock moved on to each, until it
//! takes the class off, and two frames more, as `wptrunner` waits for
//! it (M26.11); one that never does fails after ten seconds of its time.
//!
//! - a reftest is rendered, and so is each of its references, and it
//!   passes when it matches one of the references it must match and none
//!   it must not, within its `fuzzy` metadata, by `wptrunner`'s
//!   comparison;
//! - a check-layout test is checked natively, as `check-layout-th.js`
//!   checks it: each element its selectors find, the element's parent,
//!   and the element's descendants, by their `data-*` attributes, within
//!   a pixel, the CSSOM View values computed from the engine's fragments;
//! - a crashtest must load and render without panicking;
//! - a testharness.js test (M27) runs the real `testharness.js` under
//!   the runner's own `testharnessreport.js`, which writes each
//!   subtest's result into the page, as `wptrunner`'s report hands them
//!   to its driver; an `.any.js` or `.window.js` test is served in the
//!   page wptserve makes of it for a window, a file's `.headers` are
//!   sent with it, and an `.asis` file is sent as the whole response,
//!   as wptserve sends them. The page's clock runs in real time while a
//!   fetch is in flight, its frames a frame apart, and moves on to its
//!   timers and frames otherwise; the
//!   harness keeps no timeout of its own, and a test still running
//!   after ten seconds of its time (a minute for a long one), or with
//!   nothing left to wait for, times out. Pages of other kinds that load
//!   the harness have the runner stand in for it, as before.
//!
//! The acceptance layouts of M17 to M20 (`tests/layouts/`, M17.10,
//! M18.7, M19's and M20.5) are check-layout pages too, their expectations
//! captured from the reference browser by `examples/layouts.rs`, and run
//! here the same way, every element of the body checked, each at 800 by
//! 600 or the size its `reference-size` asks for.
//!
//! `expectations.txt` names each test expected to fail, with the reason,
//! and each testharness subtest expected to fail as its test's path, a
//! tab, the subtest's name, a tab and the reason; a testharness test
//! whose harness does not finish is named as a whole. A test or subtest
//! that fails without being named fails the run, and so does one named
//! that passes, so that the file stays the true list of what does not
//! work and why. Every run writes `target/wpt/report.html`: each test
//! with its result, and a failing reftest's render, its reference's and
//! their difference side by side; and `target/wpt/testharness.txt`,
//! each testharness test and subtest that failed, for keeping the
//! expectations. `WPT_ONLY=css/css-text/,dom/` runs only the tests under
//! those prefixes.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use dom::{Document, NodeId};
use engine::differential::run_script;
use engine::{Engine, FrameTime, LoadState};
use layout::{Fragment, FragmentKind};
use net::test_server::{Reply, TestServer};
use style::computed::{Display, LEFT, Position, RIGHT, TOP};

const WIDTH: u32 = 800;
const HEIGHT: u32 = 600;

/// How long a page may take to load.
const LOAD: Duration = Duration::from_secs(30);

/// How long a page whose `timeout` is long may take to load: six times
/// [`LOAD`], as `wptrunner` gives such a test six times a test's time
/// (a minute against ten seconds). Range-mutations-dataChange.html and
/// html5lib_url.html, both long upstream, passed [`LOAD`] by a few
/// seconds alone and missed it in a whole run on a loaded host (gates of
/// 2026-11-25 and 26).
const LOAD_LONG: Duration = Duration::from_secs(180);

/// The load limit of a page, long or not.
fn load_limit(long: bool) -> Duration {
    if long { LOAD_LONG } else { LOAD }
}

#[test]
fn a_long_page_has_six_times_the_time_to_load() {
    assert_eq!(load_limit(false), LOAD);
    assert_eq!(load_limit(true), LOAD * 6);
}

/// How long, on its own clock, a test may wait before it is drawn.
const WAIT: Duration = Duration::from_secs(10);

/// A frame's time at sixty frames a second.
const FRAME: Duration = Duration::from_micros(16_667);

/// The vendored directory.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/wpt")
}

/// What the report and the images go in.
fn out_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/wpt")
}

/// One test of the manifest.
#[derive(Debug, Clone)]
enum Test {
    Reftest {
        path: String,
        /// Each reference, `true` for one the test must match.
        refs: Vec<(bool, String)>,
        /// The fuzziness by reference, an empty one applying to all:
        /// the allowed largest channel difference and number of
        /// differing pixels, each a range.
        fuzzy: Vec<(String, Fuzzy)>,
    },
    CheckLayout {
        path: String,
        selectors: Vec<String>,
        /// The viewport's size: 800 by 600, or the size an acceptance
        /// layout asks for.
        size: (u32, u32),
    },
    Crashtest {
        path: String,
    },
    Testharness {
        path: String,
        /// Whether its `timeout` is long.
        long: bool,
    },
}

type Fuzzy = ((u32, u32), (u32, u32));

impl Test {
    fn path(&self) -> &str {
        match self {
            Test::Reftest { path, .. }
            | Test::CheckLayout { path, .. }
            | Test::Crashtest { path }
            | Test::Testharness { path, .. } => path,
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Test::Reftest { .. } => "reftest",
            Test::CheckLayout { .. } => "check-layout",
            Test::Crashtest { .. } => "crashtest",
            Test::Testharness { .. } => "testharness",
        }
    }
}

/// The manifest `examples/wpt.rs` writes.
fn manifest() -> Vec<Test> {
    let text = fs::read_to_string(root().join("MANIFEST")).expect("the manifest is there");
    let mut tests = Vec::new();
    for line in text
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let mut fields = line.split('\t');
        let (Some(kind), Some(path)) = (fields.next(), fields.next()) else {
            panic!("a manifest line without a kind and a path: {line}");
        };
        let path = path.to_string();
        tests.push(match kind {
            "reftest" => {
                let mut refs = Vec::new();
                let mut fuzzy = Vec::new();
                for field in fields {
                    if let Some(reference) = field.strip_prefix("==") {
                        refs.push((true, reference.to_string()));
                    } else if let Some(reference) = field.strip_prefix("!=") {
                        refs.push((false, reference.to_string()));
                    } else if let Some(spec) = field.strip_prefix("fuzzy=") {
                        fuzzy.push(parse_fuzzy(spec).unwrap_or_else(|| {
                            panic!("a malformed fuzziness in the manifest: {line}")
                        }));
                    } else {
                        panic!("an unknown reftest field in the manifest: {line}");
                    }
                }
                Test::Reftest { path, refs, fuzzy }
            }
            "checklayout" => Test::CheckLayout {
                path,
                selectors: fields.map(str::to_string).collect(),
                size: (WIDTH, HEIGHT),
            },
            "crashtest" => Test::Crashtest { path },
            "testharness" => Test::Testharness {
                path,
                long: fields.any(|field| field == "timeout=long"),
            },
            _ => panic!("an unknown kind in the manifest: {line}"),
        });
    }
    tests
}

/// `ref:a-b;c-d`.
fn parse_fuzzy(spec: &str) -> Option<(String, Fuzzy)> {
    let (reference, ranges) = spec.rsplit_once(':')?;
    let (channel, pixels) = ranges.split_once(';')?;
    let range = |r: &str| -> Option<(u32, u32)> {
        let (low, high) = r.split_once('-')?;
        Some((low.parse().ok()?, high.parse().ok()?))
    };
    Some((reference.to_string(), (range(channel)?, range(pixels)?)))
}

/// `expectations.txt`: each test expected to fail, and why; a subtest
/// by its test's path and its name, a tab between.
fn expectations() -> BTreeMap<String, String> {
    let text = fs::read_to_string(root().join("expectations.txt")).unwrap_or_default();
    parse_expectations(&text).unwrap_or_else(|why| panic!("expectations.txt: {why}"))
}

/// The reason that keeps a page from being run at all: a page that,
/// given up on, would go on computing and starve the run's others (the
/// lead's ruling, 2026-11-24). It names the G item that removes it.
const NOT_RUN: &str = "not-run:";

/// Whether `reason` names a G item: `G` and its number.
fn names_a_g_item(reason: &str) -> bool {
    reason.match_indices('G').any(|(at, _)| {
        let before = reason[..at].chars().last();
        let digits = reason[at + 1..]
            .chars()
            .take_while(char::is_ascii_digit)
            .count();
        digits > 0 && !before.is_some_and(|c| c.is_ascii_alphanumeric())
    })
}

/// `expectations.txt`'s lines: each test or subtest named, with its
/// reason; a not-run line a whole page's, naming its G item.
fn parse_expectations(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (path, reason) = match line.split_once('\t') {
            Some((path, rest)) => {
                let (name, reason) = rest.split_once('\t').unwrap_or((rest, ""));
                (format!("{path}\t{}", unescape(name)), reason)
            }
            None => {
                let (path, reason) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
                (path.to_string(), reason)
            }
        };
        let path = path.as_str();
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(format!("{path} has no reason"));
        }
        if reason.starts_with(NOT_RUN) {
            if path.contains('\t') {
                return Err(format!("{path}: a subtest cannot be not-run, only a page"));
            }
            if !names_a_g_item(reason) {
                return Err(format!(
                    "{path}: a not-run line names the G item that removes it"
                ));
            }
        }
        if out.insert(path.to_string(), reason.to_string()).is_some() {
            return Err(format!("{path} is named twice"));
        }
    }
    Ok(out)
}

/// A not-run line must name the G item that removes it, and be a page's.
#[test]
fn a_not_run_line_names_the_g_item_that_removes_it() {
    let parse = |line: &str| parse_expectations(line).map(|m| m.len());
    assert_eq!(parse("a/b.html  not-run: hangs until G255 step 7"), Ok(1));
    assert_eq!(parse("a/b.html  not-run: (G7) a reason"), Ok(1));
    assert!(parse("a/b.html  not-run: hangs the run").is_err());
    assert!(parse("a/b.html  not-run: GPU work (MG3 is not one)").is_err());
    assert!(parse("a/b.html\tsub\tnot-run: G255").is_err());
    assert_eq!(parse("a/b.html  fails, no G item needed"), Ok(1));
}

/// A subtest's name as `expectations.txt` writes it, in ASCII: each
/// `\u{HEX}` the character it names.
fn unescape(name: &str) -> String {
    let mut out = String::new();
    let mut rest = name;
    while let Some(at) = rest.find("\\u{") {
        out.push_str(&rest[..at]);
        let after = &rest[at + 3..];
        let named = after.split_once('}').and_then(|(hex, tail)| {
            let c = char::from_u32(u32::from_str_radix(hex, 16).ok()?)?;
            Some((c, tail))
        });
        match named {
            Some((c, tail)) => {
                out.push(c);
                rest = tail;
            }
            None => {
                out.push_str("\\u{");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The runner's host, as wptserve's `{{host}}` (M33): a name under
/// `localhost`, which the engine resolves to this machine, so that its
/// subdomains are hosts of the same site and `ALT_HOST`'s of another.
const HOST: &str = "web-platform.localhost";
const ALT_HOST: &str = "not-web-platform.localhost";

/// The client's configuration with the runner's hosts and their
/// subdomains at 127.0.0.1, where its one server listens: a name under
/// `localhost` would try `::1` first, which on Windows takes a while to
/// be refused at each new connection.
/// The connections every test's client shares (M38): each test has a
/// client of its own, its cookies and cache, but a test's requests go
/// on the connections earlier tests left open. With the preload
/// scanner a page asks for its scripts at once, on several connections;
/// a set of them for each of thousands of tests used up Windows'
/// ephemeral ports, which a closed connection holds for minutes.
static TRANSPORT: LazyLock<Arc<net::transport::Transport>> =
    LazyLock::new(|| Arc::new(net::transport::Transport::new(runner_hosts())));

/// The runner's hosts and their subdomains, as the test certificate
/// names them.
fn host_names() -> Vec<String> {
    let mut names = Vec::new();
    for site in [HOST, ALT_HOST] {
        for sub in ["", "www.", "www1.", "www2."] {
            names.push(format!("{sub}{site}"));
        }
    }
    names
}

/// The authority of the runner's `https:` server: a root made for the
/// run, which the runner's clients trust and nothing else does.
static AUTHORITY: LazyLock<net::test_server::TestAuthority> =
    LazyLock::new(net::test_server::TestAuthority::new);

fn runner_hosts() -> net::transport::Config {
    let mut config = net::transport::Config::default().trust(AUTHORITY.root.clone());
    let here = std::net::IpAddr::from([127, 0, 0, 1]);
    for name in host_names() {
        config = config.resolve(&name, here);
    }
    config
}

/// The ports a template names, as wptserve's `{{ports[scheme][i]}}`: the
/// harness's server and a second one serving the same for `http`, an
/// `https:` one for `https`.
#[derive(Clone, Debug, Default)]
struct Ports {
    http: Vec<u16>,
    https: Vec<u16>,
}

/// The run's ports, once its servers listen.
static PORTS: std::sync::OnceLock<Ports> = std::sync::OnceLock::new();

/// The URL the runner loads `path` at: on [`HOST`], the server's port;
/// for a test whose name says `.https`, over TLS, at the `https:`
/// server's, as wptserve serves one.
fn test_url(server: &TestServer, path: &str) -> net::Url {
    let port = server.url("/").port().expect("the server's port");
    let secure = PORTS.get().and_then(|ports| ports.https.first().copied());
    url_at(path, port, secure)
}

/// [`test_url`]'s URL of `path` given the server's `port` and the
/// `https:` server's, if any.
fn url_at(path: &str, port: u16, secure: Option<u16>) -> net::Url {
    let name = path.rsplit('/').next().unwrap_or(path);
    let (scheme, port) = match secure.filter(|_| name.contains(".https.")) {
        Some(secure) => ("https", secure),
        None => ("http", port),
    };
    net::Url::parse(&format!("{scheme}://{HOST}:{port}/{path}")).expect("a test's URL")
}

/// `text`, a `.sub` template, filled as wptserve fills one (M33): the
/// hosts and their subdomains, the ports (`ports`'s, and for what the
/// runner does not serve, the WebSockets, a port the engine never
/// connects to), the request's location (`https` when it came over TLS),
/// query (a parameter it does not have empty) and fields, a new UUID
/// each time one is asked for, and the variables a template sets
/// (`{{$id:...}}`) and reads (`{{$id}}`). What it does not know stays as
/// written.
fn substitute(
    text: &str,
    request: &net::test_server::ServerRequest,
    port: u16,
    ports: &Ports,
) -> String {
    static UUIDS: AtomicU64 = AtomicU64::new(1);
    let mut variables: HashMap<String, String> = HashMap::new();
    let host_of = |site: &str, sub: &str| match sub {
        "" => site.to_owned(),
        sub => format!("{sub}.{site}"),
    };
    let header = request.header("Host").unwrap_or(HOST);
    let scheme = if request.sni.is_some() {
        "https"
    } else {
        "http"
    };
    let (path, query) = request
        .target
        .split_once('?')
        .unwrap_or((request.target.as_str(), ""));
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("{{") {
        out.push_str(&rest[..at]);
        let Some(end) = rest[at..].find("}}") else {
            rest = &rest[at..];
            break;
        };
        let mut inner = rest[at + 2..at + end].trim();
        // `$name:expression` sets a variable to what the expression
        // gives; `$name` alone reads it.
        let mut set = None;
        if let Some(variable) = inner.strip_prefix('$') {
            match variable.split_once(':') {
                Some((name, expression)) => {
                    set = Some(name.to_owned());
                    inner = expression.trim();
                }
                None => {
                    let value = variables.get(variable).cloned().unwrap_or_default();
                    out.push_str(&value);
                    rest = &rest[at + end + 2..];
                    continue;
                }
            }
        }
        let key = |name: &str| {
            inner
                .strip_prefix(name)
                .and_then(|r| r.strip_prefix('['))
                .and_then(|r| r.strip_suffix(']'))
        };
        let filled = if inner == "host" {
            Some(HOST.to_owned())
        } else if let Some(sub) = key("domains") {
            Some(host_of(HOST, sub))
        } else if let Some(pair) = key("hosts") {
            pair.split_once("][").map(|(site, sub)| match site {
                "alt" => host_of(ALT_HOST, sub),
                _ => host_of(HOST, sub),
            })
        } else if let Some(pair) = key("ports") {
            pair.split_once("][").map(|(scheme, index)| {
                let index: usize = index.parse().unwrap_or(0);
                let list = match scheme {
                    "http" => &ports.http,
                    "https" => &ports.https,
                    _ => &Vec::new(),
                };
                list.get(index).copied().unwrap_or(1).to_string()
            })
        } else if let Some(part) = key("location") {
            let hostname = header.rsplit_once(':').map_or(header, |(name, _)| name);
            match part {
                "host" => Some(header.to_owned()),
                "hostname" => Some(hostname.to_owned()),
                "port" => Some(port.to_string()),
                "scheme" => Some(scheme.to_owned()),
                "server" => Some(format!("{scheme}://{header}")),
                "path" | "pathname" => Some(path.to_owned()),
                "query" => Some(if query.is_empty() {
                    String::new()
                } else {
                    format!("?{query}")
                }),
                _ => None,
            }
        } else if let Some(name) = key("GET") {
            let found = query.split('&').find_map(|pair| {
                let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                (form_decoded(key) == name).then(|| form_decoded(value))
            });
            Some(found.unwrap_or_default())
        } else if let Some(name) = key("headers") {
            request.header(name).map(str::to_owned)
        } else if inner == "uuid()" {
            let n = UUIDS.fetch_add(1, Ordering::Relaxed);
            Some(format!("00000000-0000-4000-8000-{n:012x}"))
        } else {
            None
        };
        match filled {
            Some(value) => {
                if let Some(name) = set {
                    variables.insert(name, value.clone());
                }
                out.push_str(&value);
            }
            None => out.push_str(&rest[at..at + end + 2]),
        }
        rest = &rest[at + end + 2..];
    }
    out.push_str(rest);
    out
}

/// `text` of a query, `application/x-www-form-urlencoded`: `+` a space,
/// each `%XX` its byte, read as UTF-8.
fn form_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (b'+', _) => {
                out.push(b' ');
                i += 1;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The content type a vendored file is served with, as wptserve guesses
/// it from the file's extension: a page with no charset, so that its
/// own `<meta>` decides its encoding.
fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("html" | "htm") => "text/html",
        Some("xht" | "xhtml") => "application/xhtml+xml",
        Some("css") => "text/css",
        Some("js" | "mjs") => "text/javascript",
        Some("png" | "apng") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("avif") => "image/avif",
        Some("txt") => "text/plain",
        Some("json") => "application/json",
        Some("xml") => "application/xml",
        // wptserve's own name for the type (G74).
        Some("event_stream") => "text/event-stream",
        _ => "application/octet-stream",
    }
}

/// The runner's `testharnessreport.js` (M27): it turns the harness's own
/// timeout and log off, as `wptrunner`'s does, and writes the results
/// into the page, a line each, for [`harness_results`] to read: the
/// harness's status and message, then each subtest's status, name and
/// message, tabs between, tabs and line breaks in them made spaces. Each
/// subtest is logged as it ends, for a test that never finishes to say
/// which did.
const REPORT: &str = r#"setup({explicit_timeout: true, output: false});
function clean(text) {
  return String(text === undefined || text === null ? "" : text).replace(/[\t\n\r]/g, " ");
}
add_result_callback(function (test) {
  console.log("wpt-done\t" + test.status + " " + clean(test.name));
});
add_completion_callback(function (tests, status) {
  var lines = [status.status + "\t" + clean(status.message)];
  for (var i = 0; i < tests.length; i++) {
    lines.push(tests[i].status + "\t" + clean(tests[i].name) + "\t" + clean(tests[i].message));
  }
  var out = document.createElement("pre");
  out.id = "wpt-results";
  out.textContent = lines.join("\n");
  (document.body || document.documentElement).appendChild(out);
});
"#;

/// The runner's `testdriver-vendor.js`: `test_driver.bless` made by a
/// click of the runner's (see [`bless`]), which gives the page the user's
/// activation as a real one does. The button is placed as testdriver's
/// own `bless` places it, and its centre asked for on the console. And
/// `test_driver.send_keys` made by the runner's presses of the keys it
/// asks for on the console (see [`send_keys`]), the element focused
/// first when it can take the focus, as WebDriver's Element Send Keys
/// does; it settles in the task after the last key's `keyup` reaches the
/// window, its default action done. And
/// `test_driver.click` made by a press and release at the point it asks
/// for, as `bless`'s are; it settles in the task after the release. And
/// `test_driver.action_sequence` for sequences of key, pointer and wheel
/// actions and pauses (see [`key_actions`]), tick by tick, a pointer's
/// points worked out as WebDriver works them out from their origins, a
/// touch's pointer a touch's, which pans what it goes down on; it
/// settles once the window has seen the event of each key's press and
/// release, each pointer move, press and release and each wheel turn, or
/// a second of the page's time after.
const VENDOR: &str = r#"(function () {
  if (!window.test_driver) {
    return;
  }
  var own = test_driver.bless;
  var count = 0;
  test_driver.bless = function (intent, action, context) {
    if (context) {
      return own.apply(this, arguments);
    }
    var button = document.createElement("button");
    button.innerHTML = "This test requires user interaction.<br />" +
      "Please click here to allow " + intent + ".";
    button.id = "wpt-test-driver-bless-" + (count += 1);
    (document.body || document.documentElement).appendChild(button);
    var clicked = new Promise(function (resolve) {
      button.addEventListener("click", resolve);
    });
    var rect = button.getBoundingClientRect();
    if (rect.bottom > innerHeight || rect.right > innerWidth) {
      button.scrollIntoView({behavior: "instant", block: "end", inline: "nearest"});
      rect = button.getBoundingClientRect();
    }
    console.log("wpt-bless\t" + (rect.left + rect.width / 2) + "\t" +
      (rect.top + rect.height / 2));
    return clicked.then(function () {
      button.remove();
      return typeof action === "function" ? action() : null;
    });
  };
  var names = {"\uE003": "Backspace", "\uE004": "Tab", "\uE006": "Enter",
    "\uE007": "Enter", "\uE00C": "Escape", "\uE00D": " ",
    "\uE00E": "PageUp", "\uE00F": "PageDown", "\uE010": "End",
    "\uE011": "Home", "\uE012": "ArrowLeft", "\uE013": "ArrowUp",
    "\uE014": "ArrowRight", "\uE015": "ArrowDown", "\uE017": "Delete"};
  window.test_driver_internal.send_keys = function (element, keys) {
    if (document.activeElement !== element && element !== document.body &&
        typeof element.focus === "function") {
      element.focus();
    }
    var last = keys.charAt(keys.length - 1);
    var name = names[last] || last;
    var done = new Promise(function (resolve) {
      window.addEventListener("keyup", function seen(event) {
        if (event.key === name) {
          window.removeEventListener("keyup", seen, true);
          // After the release's own default action, a click by Space.
          setTimeout(resolve, 0);
        }
      }, true);
    });
    console.log("wpt-keys\t" + keys);
    return done;
  };
  window.test_driver_internal.click = function (element, coords) {
    var done = new Promise(function (resolve) {
      window.addEventListener("mouseup", function seen() {
        window.removeEventListener("mouseup", seen, true);
        setTimeout(resolve, 0);
      }, true);
    });
    // The click's pointer goes there and stays, as WebDriver's element
    // click moves it.
    pointer = {x: coords.x, y: coords.y};
    console.log("wpt-bless\t" + coords.x + "\t" + coords.y);
    return done;
  };
  var modifiers = [0xE008, 0xE009, 0xE00A, 0xE03D, 0xE050, 0xE051, 0xE052, 0xE053];
  // Where the pointer is, as WebDriver keeps it from one sequence to the
  // next.
  var pointer = {x: 0, y: 0};
  // A point of a pointer move or a wheel scroll: from the viewport's top
  // left, the pointer's place, or the middle of the element's first box
  // as much of it as is in the viewport, as WebDriver's "get coordinates
  // relative to an origin" has it.
  function point(origin, x, y) {
    x = x || 0;
    y = y || 0;
    if (origin === "pointer") {
      return {x: pointer.x + x, y: pointer.y + y};
    }
    if (origin && typeof origin === "object" && typeof origin.getClientRects === "function") {
      var rects = origin.getClientRects();
      var r = rects.length ? rects[0] : origin.getBoundingClientRect();
      var left = Math.max(0, Math.min(r.left, r.right));
      var right = Math.min(innerWidth, Math.max(r.left, r.right));
      var top = Math.max(0, Math.min(r.top, r.bottom));
      var bottom = Math.min(innerHeight, Math.max(r.top, r.bottom));
      return {x: Math.floor((left + right) / 2) + x, y: Math.floor((top + bottom) / 2) + y};
    }
    return {x: x, y: y};
  }
  // Whether an input source is a touch's pointer.
  function touch(source) {
    return source.type === "pointer" && source.parameters &&
      source.parameters.pointerType === "touch";
  }
  window.test_driver_internal.action_sequence = function (actions) {
    var ticks = 0;
    for (var i = 0; i < actions.length; i++) {
      ticks = Math.max(ticks, actions[i].actions.length);
    }
    var steps = [];
    // The events each step makes the window hear, by type.
    var expected = {};
    function expect(type) {
      expected[type] = (expected[type] || 0) + 1;
    }
    for (var tick = 0; tick < ticks; tick++) {
      for (var j = 0; j < actions.length; j++) {
        var action = actions[j].actions[tick];
        if (!action) {
          continue;
        }
        if (action.type === "keyDown" || action.type === "keyUp") {
          var code = action.value.codePointAt(0);
          steps.push((action.type === "keyDown" ? "d" : "u") + code);
          if (modifiers.indexOf(code) < 0) {
            expect(action.type === "keyDown" ? "keydown" : "keyup");
          }
        } else if (action.type === "pointerMove") {
          var to = point(action.origin, action.x, action.y);
          // A mouse's move to where it is moves nothing: WebDriver's
          // "perform a pointer move" dispatches only a change of place.
          var moved = touch(actions[j]) || to.x !== pointer.x || to.y !== pointer.y;
          pointer = to;
          steps.push((touch(actions[j]) ? "tm" : "m") + to.x + "," + to.y);
          if (moved) expect("pointermove");
        } else if (action.type === "pointerDown" || action.type === "pointerUp") {
          var down = action.type === "pointerDown";
          if (touch(actions[j])) {
            steps.push((down ? "td" : "tu") + pointer.x + "," + pointer.y);
          } else {
            steps.push((down ? "p" : "r") + (action.button || 0) + "," + pointer.x + "," + pointer.y);
          }
          expect(down ? "pointerdown" : "pointerup");
        } else if (action.type === "scroll") {
          var at = point(action.origin, action.x, action.y);
          var dx = action.deltaX || 0;
          var dy = action.deltaY || 0;
          steps.push("w" + at.x + "," + at.y + "," + dx + "," + dy);
          if (dy !== 0) expect("wheel");
          if (dx !== 0) expect("wheel");
        }
      }
    }
    var types = Object.keys(expected);
    var done = new Promise(function (resolve) {
      if (types.length === 0) {
        // Steps that make no event (a move to where the pointer is)
        // are done once the page's time has moved on, as below: the
        // runner takes them after this task, before that.
        setTimeout(resolve, steps.length === 0 ? 0 : 1000);
        return;
      }
      var finished = false;
      function finish() {
        if (finished) return;
        finished = true;
        for (var k = 0; k < types.length; k++) {
          window.removeEventListener(types[k], count, true);
        }
        setTimeout(resolve, 0);
      }
      function count(event) {
        expected[event.type] -= 1;
        for (var k = 0; k < types.length; k++) {
          if (expected[types[k]] > 0) return;
        }
        finish();
      }
      for (var k = 0; k < types.length; k++) {
        window.addEventListener(types[k], count, true);
      }
      // A point out of the page, or a target that hears nothing, makes
      // fewer events than counted: the sequence settles all the same
      // once the page's time has moved on.
      setTimeout(finish, 1000);
    });
    console.log("wpt-actions\t" + steps.join("\t"));
    return done;
  };
})();
"#;

/// The page wptserve makes of the `.any.js` or `.window.js` test whose
/// source is `source`, served beside it as `name`, for a window: its
/// title and the scripts its `// META:` lines name, `self.GLOBAL` for an
/// `.any.js` one, the harness, then the test.
fn wrapper(name: &str, source: &str, any: bool) -> String {
    let mut head = String::new();
    for line in source.lines().map(str::trim) {
        let Some(meta) = line
            .strip_prefix("//")
            .and_then(|rest| rest.trim_start().strip_prefix("META:"))
        else {
            if line.is_empty() || line.starts_with("//") {
                continue;
            }
            break;
        };
        match meta.trim().split_once('=') {
            Some(("title", title)) => {
                let _ = writeln!(head, "<title>{}</title>", escape(title.trim()));
            }
            Some(("script", src)) => {
                let _ = writeln!(head, "<script src=\"{}\"></script>", escape(src.trim()));
            }
            _ => {}
        }
    }
    let global = if any {
        "<script>\nself.GLOBAL = {\n  isWindow: function() { return true; },\n  \
         isWorker: function() { return false; },\n  isShadowRealm: function() { return false; },\n};\n\
         </script>\n"
    } else {
        ""
    };
    format!(
        "<!doctype html>\n<meta charset=utf-8>\n{global}\
         <script src=\"/resources/testharness.js\"></script>\n\
         <script src=\"/resources/testharnessreport.js\"></script>\n{head}\
         <div id=log></div>\n<script src=\"{}\"></script>\n",
        escape(name)
    )
}

/// A test's text, its bytes that are no UTF-8 replaced: a test may hold
/// some on purpose (M31's encodings tests).
fn read_lossy(path: &Path) -> std::io::Result<String> {
    fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// The page wptserve makes of a test for a dedicated worker (M31): the
/// harness, which takes the tests the worker `script` runs and reports,
/// the worker loaded with the page's query, a variant's.
fn worker_page(script: &str, source: &str) -> String {
    let mut head = String::new();
    for line in source.lines().map(str::trim) {
        let Some(meta) = line
            .strip_prefix("//")
            .and_then(|rest| rest.trim_start().strip_prefix("META:"))
        else {
            if line.is_empty() || line.starts_with("//") {
                continue;
            }
            break;
        };
        if let Some(("title", title)) = meta.trim().split_once('=') {
            let _ = writeln!(head, "<title>{}</title>", escape(title.trim()));
        }
    }
    format!(
        "<!doctype html>\n<meta charset=utf-8>\n{head}\
         <script src=\"/resources/testharness.js\"></script>\n\
         <script src=\"/resources/testharnessreport.js\"></script>\n\
         <div id=log></div>\n\
         <script>\nfetch_tests_from_worker(new Worker(\"{}\" + location.search));\n</script>\n",
        escape(script)
    )
}

/// The script wptserve makes of an `.any.js` test for a dedicated worker
/// (M31): `self.GLOBAL`, the harness and the scripts its `// META:`
/// lines name, imported, then the test, then `done()`.
fn worker_script(name: &str, source: &str) -> String {
    let mut imports = String::new();
    for line in source.lines().map(str::trim) {
        let Some(meta) = line
            .strip_prefix("//")
            .and_then(|rest| rest.trim_start().strip_prefix("META:"))
        else {
            if line.is_empty() || line.starts_with("//") {
                continue;
            }
            break;
        };
        if let Some(("script", src)) = meta.trim().split_once('=') {
            let _ = writeln!(imports, "importScripts({:?});", src.trim());
        }
    }
    format!(
        "self.GLOBAL = {{\n  isWindow: function() {{ return false; }},\n  \
         isWorker: function() {{ return true; }},\n  \
         isShadowRealm: function() {{ return false; }},\n}};\n\
         importScripts(\"/resources/testharness.js\");\n{imports}\
         importScripts({name:?});\ndone();\n"
    )
}

/// The server of `root`, the vendored directory or the layouts'. With
/// `harness`, the testharness tests' (M27): `testharnessreport.js` is
/// the runner's, and an `.any.html` or `.window.html` page is made of
/// its test; without, the harness's scripts are not found, the runner
/// standing in for them. A file's `.headers` beside it are sent with it.
fn serve(root: PathBuf, harness: bool) -> TestServer {
    TestServer::plain(move |request| answer(&root, harness, request))
}

/// The testharness tests' server over TLS, with a certificate for the
/// runner's hosts that the test authority issued.
fn serve_tls(root: PathBuf) -> TestServer {
    let names = host_names();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let config = AUTHORITY.server(&names, net::test_server::VALID);
    TestServer::tls(config, move |request| answer(&root, true, request))
}

/// What a server of [`serve`] answers `request` with.
fn answer(root: &Path, harness: bool, request: &net::test_server::ServerRequest) -> Reply {
    let path = request.target.split(['?', '#']).next().unwrap_or("");
    let file = path.trim_start_matches('/');
    let safe = !file.split('/').any(|part| part == ".." || part.is_empty());
    let not_found = || {
        Reply::Send(
            b"HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: 9\r\n\r\nnot found"
                .to_vec(),
        )
    };
    if !safe {
        return not_found();
    }
    // The request's port, as its Host says, for a template (M33).
    let port = request
        .header("Host")
        .and_then(|host| host.rsplit_once(':'))
        .and_then(|(_, port)| port.parse().ok())
        .unwrap_or(80);
    let ports = PORTS.get().cloned().unwrap_or_else(|| Ports {
        http: vec![port],
        ..Ports::default()
    });
    if harness && let Some(reply) = handler(file, request) {
        return reply;
    }
    match (harness, file) {
        (true, "resources/testharnessreport.js") => {
            return Reply::ok("text/javascript", REPORT.as_bytes());
        }
        (true, "resources/testdriver-vendor.js") => {
            return Reply::ok("text/javascript", VENDOR.as_bytes());
        }
        (false, "resources/testharness.js" | "resources/testharnessreport.js") => {
            return not_found();
        }
        _ => {}
    }
    if harness && !root.join(file).is_file() {
        // A test for a dedicated worker (M31): its page, and an
        // `.any.js` one's script.
        let worker = file
            .strip_suffix(".any.worker.html")
            .map(|stem| (stem, ".any.js", ".any.worker.js"))
            .or_else(|| {
                file.strip_suffix(".worker.html")
                    .map(|stem| (stem, ".worker.js", ".worker.js"))
            });
        // The test's `.headers` go with the pages and scripts made of
        // it, as wptserve sends them (M33: a policy's tests).
        let headers_of = |test: &str| fs::read_to_string(root.join(format!("{test}.headers")));
        if let Some((stem, test, script)) = worker
            && let Ok(source) = read_lossy(&root.join(format!("{stem}{test}")))
        {
            let name = format!("{}{script}", stem.rsplit('/').next().unwrap_or(stem));
            let page = worker_page(&name, &source);
            let headers = headers_of(&format!("{stem}{test}")).ok();
            return reply("text/html; charset=utf-8", page.into_bytes(), headers);
        }
        if let Some(stem) = file.strip_suffix(".any.worker.js")
            && let Ok(source) = read_lossy(&root.join(format!("{stem}.any.js")))
        {
            let name = format!("{}.any.js", stem.rsplit('/').next().unwrap_or(stem));
            let script = worker_script(&name, &source);
            let headers = headers_of(&format!("{stem}.any.js")).ok();
            return reply("text/javascript", script.into_bytes(), headers);
        }
        for (page, script, any) in [
            (".any.html", ".any.js", true),
            (".window.html", ".window.js", false),
        ] {
            if let Some(stem) = file.strip_suffix(page)
                && let Ok(source) = read_lossy(&root.join(format!("{stem}{script}")))
            {
                let name = format!("{}{script}", stem.rsplit('/').next().unwrap_or(stem));
                let page = wrapper(&name, &source, any);
                let headers = headers_of(&format!("{stem}{script}")).ok();
                return reply("text/html; charset=utf-8", page.into_bytes(), headers);
            }
        }
    }
    let Ok(mut body) = fs::read(root.join(file)) else {
        return not_found();
    };
    // A template: by its name, or by the `sub` pipe its URL asks for.
    let sub_pipe =
        query_value(request, "pipe").is_some_and(|pipe| pipe.split('|').any(|step| step == "sub"));
    if file.contains(".sub.") || sub_pipe {
        body = substitute(&String::from_utf8_lossy(&body), request, port, &ports).into_bytes();
    }
    if file.ends_with(".asis") {
        return Reply::SendAndClose(body);
    }
    let headers = fs::read_to_string(root.join(format!("{file}.headers"))).or_else(|_| {
        fs::read_to_string(root.join(format!("{file}.sub.headers")))
            .map(|text| substitute(&text, request, port, &ports))
    });
    let mut headers = headers.ok();
    // wptserve's `header` pipe: `?pipe=header(Name,Value)`, each field
    // after the file's own.
    if let Some(pipe) = query_value(request, "pipe") {
        for step in pipe.split('|') {
            let field = step
                .strip_prefix("header(")
                .and_then(|rest| rest.strip_suffix(')'))
                .and_then(|args| args.split_once(','));
            if let Some((name, value)) = field {
                let text = headers.get_or_insert_with(String::new);
                let _ = writeln!(text, "{}: {}", name.trim(), value.trim());
            }
        }
    }
    reply(content_type(file), body, headers)
}

/// The value of the query parameter `name` of `request`, decoded.
fn query_value(request: &net::test_server::ServerRequest, name: &str) -> Option<String> {
    let query = request.target.split_once('?')?.1;
    let query = query.split('#').next().unwrap_or(query);
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (form_decoded(key) == name).then(|| form_decoded(value))
    })
}

/// The Python handlers of WPT the tests here ask for, written natively:
/// what each answers at `file`, or `None` for a file served as it is.
/// The two XHR subframes are made by `.py` handlers that the checkout
/// does not hold; theirs are made here from what their tests say they
/// do.
fn handler(file: &str, request: &net::test_server::ServerRequest) -> Option<Reply> {
    if let Some(name) = file.strip_prefix("eventsource/resources/") {
        return event_source_handler(name, request, &[]);
    }
    let name = file.rsplit('/').next().unwrap_or(file);
    match name {
        // `/common/redirect.py` and its copies: `status` (302 by
        // default) to `location`.
        "redirect.py" => {
            let status = query_value(request, "status")
                .and_then(|s| s.parse().ok())
                .unwrap_or(302);
            let location = query_value(request, "location").unwrap_or_default();
            Some(Reply::with_fields(status, &[("Location", &location)], b""))
        }
        // A module exporting the request's `Referer`.
        "referrer-checker.py" => {
            let referrer = request.header("Referer").unwrap_or("");
            let body = format!("export const referrer = '{referrer}';");
            Some(Reply::with_fields(
                200,
                &[
                    ("Content-Type", "text/javascript"),
                    ("Access-Control-Allow-Origin", "*"),
                ],
                body.as_bytes(),
            ))
        }
        // A module that comes after `ms` milliseconds (500 by default).
        "delayed-modulescript.py" => {
            let ms = query_value(request, "ms")
                .and_then(|ms| ms.parse::<f64>().ok())
                .filter(|ms| ms.is_finite() && *ms >= 0.0)
                .unwrap_or(500.0);
            let body = b"export let delayedLoaded = true;";
            Some(Reply::After(
                Duration::from_secs_f64(ms.min(10_000.0) / 1000.0),
                Box::new(Reply::ok("text/javascript", body)),
            ))
        }
        "xmlhttprequest-sync-block-defer-scripts-subframe.html"
        | "xmlhttprequest-sync-not-hang-scriptloader-subframe.html" => {
            let defer = name.contains("block-defer");
            Some(xhr_subframe(defer, query_value(request, "part")))
        }
        _ => None,
    }
}

/// The value of the cookie `name` the request sent, if it sent one.
fn cookie_value(request: &net::test_server::ServerRequest, name: &str) -> Option<String> {
    request
        .headers
        .iter()
        .filter(|(field, _)| field.eq_ignore_ascii_case("Cookie"))
        .flat_map(|(_, value)| value.split(';'))
        .find_map(|pair| {
            let (key, value) = pair.trim().split_once('=')?;
            (key == name).then(|| value.to_owned())
        })
}

/// A response of `status` with its reason, `fields` and a body, its
/// length said.
fn answer_with(status: u16, reason: &str, fields: &[(String, String)], body: &[u8]) -> Reply {
    let mut bytes = format!("HTTP/1.1 {status} {reason}\r\n").into_bytes();
    for (name, value) in fields {
        bytes.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    bytes.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
    bytes.extend_from_slice(body);
    Reply::Send(bytes)
}

/// The Python handlers of `eventsource/resources/` (G74), written
/// natively from their sources, by name: `extra` are fields `cors.py`
/// adds before it runs another. `None` for a file served as it is.
fn event_source_handler(
    name: &str,
    request: &net::test_server::ServerRequest,
    extra: &[(String, String)],
) -> Option<Reply> {
    let get = |key: &str| query_value(request, key);
    let stream = |mut fields: Vec<(String, String)>| {
        fields.insert(
            0,
            ("Content-Type".to_owned(), "text/event-stream".to_owned()),
        );
        fields.extend(extra.iter().cloned());
        fields
    };
    let set_cookie =
        |name: &str, value: &str| ("Set-Cookie".to_owned(), format!("{name}={value}; Path=/"));
    let delete_cookie = |name: &str| {
        (
            "Set-Cookie".to_owned(),
            format!("{name}=; Path=/; Max-Age=0"),
        )
    };
    Some(match name {
        // `mime`, `message`, `newline=none` and `sleep` in milliseconds.
        "message.py" => {
            let mime = get("mime").unwrap_or_else(|| "text/event-stream".to_owned());
            let message = get("message").unwrap_or_else(|| "data: data".to_owned());
            let newline = if get("newline").as_deref() == Some("none") {
                ""
            } else {
                "\n\n"
            };
            let body = format!("{message}{newline}\n");
            let mut fields = vec![("Content-Type".to_owned(), mime)];
            fields.extend(extra.iter().cloned());
            let reply = answer_with(200, "OK", &fields, body.as_bytes());
            let sleep = get("sleep")
                .and_then(|ms| ms.parse::<u64>().ok())
                .unwrap_or(0);
            match sleep {
                0 => reply,
                ms => Reply::After(Duration::from_millis(ms.min(10_000)), Box::new(reply)),
            }
        }
        // A stream that never ends: its messages every two seconds, a
        // minute of them here, in chunks.
        "message2.py" => {
            let text = "data:msg\ndata: msg\n\n:\nfalsefield:msg\n\nfalsefield:msg\nData:data\n\ndata\n\ndata:end\n\n";
            let chunk = format!("{:X}\r\n{text}\r\n", text.len()).into_bytes();
            let mut head = String::from("HTTP/1.1 200 OK\r\n");
            for (name, value) in stream(vec![("Cache-Control".to_owned(), "no-cache".to_owned())]) {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            head.push_str("Transfer-Encoding: chunked\r\n\r\n");
            let mut pieces = vec![(Duration::ZERO, head.into_bytes())];
            for i in 0..30 {
                let wait = if i == 0 {
                    Duration::ZERO
                } else {
                    Duration::from_secs(2)
                };
                pieces.push((wait, chunk.clone()));
            }
            pieces.push((Duration::ZERO, b"0\r\n\r\n".to_vec()));
            Reply::Pieces(pieces)
        }
        // `status` (404 by default), its reason `HAHAHAHA`.
        "status-error.py" => {
            let status = get("status").and_then(|s| s.parse().ok()).unwrap_or(404);
            let body: &[u8] = if matches!(status, 204 | 205) {
                b""
            } else {
                b"data: data\n\n"
            };
            answer_with(status, "HAHAHAHA", &stream(Vec::new()), body)
        }
        // Opened, then reconnected, then closed with a 204, by a cookie.
        "reconnect-fail.py" => {
            let cookie = format!("recon_fail_{}", get("id").unwrap_or_default());
            match cookie_value(request, &cookie).as_deref() {
                Some("opened") => answer_with(
                    200,
                    "RECONNECT",
                    &stream(vec![set_cookie(&cookie, "reconnected")]),
                    b"data: reconnected\n\n",
                ),
                Some("reconnected") => answer_with(
                    204,
                    "NO CONTENT (CLOSE)",
                    &stream(vec![delete_cookie(&cookie)]),
                    b"",
                ),
                _ => answer_with(
                    200,
                    "OPEN",
                    &stream(vec![set_cookie(&cookie, "opened")]),
                    b"retry: 2\ndata: opened\n\n",
                ),
            }
        }
        // `status` the first time (204 by default), 200 the next.
        "status-reconnect.py" => {
            let status = get("status").unwrap_or_else(|| "204".to_owned());
            let cookie = format!("request{}", get("id").unwrap_or_else(|| status.clone()));
            if cookie_value(request, &cookie).as_deref() == Some(status.as_str()) {
                answer_with(
                    200,
                    "OK",
                    &stream(vec![delete_cookie(&cookie)]),
                    b"data: data\n\n",
                )
            } else {
                let mut body = b"retry: 2\n".to_vec();
                if get("ok_first").is_some() {
                    body.extend_from_slice(b"data: ok\n\n");
                }
                let code = status.parse().unwrap_or(204);
                answer_with(
                    code,
                    "TEST",
                    &stream(vec![set_cookie(&cookie, &status)]),
                    &body,
                )
            }
        }
        // The request's `Last-Event-ID` sent back, or an ID to send.
        "last-event-id.py" => {
            let body = match request.header("Last-Event-ID").filter(|id| !id.is_empty()) {
                Some(id) => format!("data: {id}\n\n"),
                None => {
                    let id = get("idvalue").unwrap_or_else(|| "\u{2026}".to_owned());
                    format!("id: {id}\nretry: 200\ndata: hello\n\n")
                }
            };
            answer_with(200, "OK", &stream(Vec::new()), body.as_bytes())
        }
        "last-event-id2.py" => {
            let body: &[u8] = match get("type").and_then(|t| t.parse().ok()).unwrap_or(1) {
                1 => b"id: 1\ndata: 1\n\ndata: 2\n\nid: 2\ndata:3\n\ndata:4\n\n",
                2 => b"id: 1\ndata: 1\n\nid:\ndata:2\n\ndata:3\n\n",
                3 => b"id: 1\ndata: 1\n\nid\ndata:2\n\ndata:3\n\n",
                _ => b"data: invalid_test\n\n",
            };
            answer_with(200, "OK", &stream(Vec::new()), body)
        }
        // CORS fields, then `run`: another handler, or the redirect.
        "cors.py" => {
            let origin = get("origin")
                .or_else(|| request.header("Origin").map(str::to_owned))
                .unwrap_or_default();
            let credentials = get("credentials").unwrap_or_else(|| "true".to_owned());
            let cors = vec![
                ("Access-Control-Allow-Origin".to_owned(), origin),
                ("Access-Control-Allow-Credentials".to_owned(), credentials),
            ];
            match get("run").as_deref() {
                Some("status-reconnect") => {
                    return event_source_handler("status-reconnect.py", request, &cors);
                }
                Some("message") => return event_source_handler("message.py", request, &cors),
                Some("cache-control") => {
                    let value = request.header("Cache-Control").unwrap_or("");
                    let mut fields = stream(Vec::new());
                    fields.extend(cors);
                    answer_with(200, "OK", &fields, format!("data: {value}\n\n").as_bytes())
                }
                Some("redirect") => {
                    let status = get("status").and_then(|s| s.parse().ok()).unwrap_or(302);
                    let mut fields =
                        vec![("Location".to_owned(), get("location").unwrap_or_default())];
                    fields.extend(cors);
                    answer_with(status, "Redirect", &fields, b"")
                }
                _ => answer_with(200, "OK", &cors, b""),
            }
        }
        // A cookie set, sent back, then expired, by the last event ID.
        "cors-cookie.py" => {
            let last = request.header("Last-Event-Id").unwrap_or("").to_owned();
            let ident = get("ident").unwrap_or_else(|| "test".to_owned());
            let cookie = if cookie_value(request, &ident).is_some() {
                "COOKIE"
            } else {
                "NO_COOKIE"
            };
            let origin = get("origin")
                .or_else(|| request.header("Origin").map(str::to_owned))
                .unwrap_or_default();
            let credentials = get("credentials").unwrap_or_else(|| "true".to_owned());
            let mut fields = Vec::new();
            if origin != "none" {
                fields.push(("Access-Control-Allow-Origin".to_owned(), origin));
            }
            if credentials != "none" {
                fields.push(("Access-Control-Allow-Credentials".to_owned(), credentials));
            }
            let body = match last.as_str() {
                "" => {
                    fields.push(("Content-Type".to_owned(), "text/event-stream".to_owned()));
                    fields.push(set_cookie(&ident, "COOKIE"));
                    format!("id: 1\nretry: 200\ndata: first {cookie}\n\n")
                }
                "1" => {
                    fields.push(("Content-Type".to_owned(), "text/event-stream".to_owned()));
                    fields.push(delete_cookie(&ident));
                    format!("id: 2\ndata: second {cookie}\n\n")
                }
                _ => {
                    fields.push(("Content-Type".to_owned(), "stop".to_owned()));
                    format!("data: {last}{cookie}\n\n")
                }
            };
            answer_with(200, "OK", &fields, body.as_bytes())
        }
        _ => return None,
    })
}

/// The subframes of `xhr/xmlhttprequest-sync-block-defer-scripts.html`
/// (`defer`) and `xhr/xmlhttprequest-sync-not-hang-scriptloader.html`:
/// the page, and by `part` its scripts and the slow resource their
/// synchronous XHR fetches. In the first, a defer script's synchronous
/// XHR must hold back the next defer script, which posts what the first
/// set; in the second, an async script a defer script adds before its
/// synchronous XHR must still run and post `done`.
fn xhr_subframe(defer: bool, part: Option<String>) -> Reply {
    let script = |text: &str| Reply::ok("text/javascript", text.as_bytes());
    let sync_xhr = "var xhr = new XMLHttpRequest();\n\
                    xhr.open('GET', location.pathname + '?part=slow', false);\n\
                    xhr.send();\n";
    match (defer, part.as_deref()) {
        (_, Some("slow")) => Reply::After(
            Duration::from_millis(200),
            Box::new(Reply::ok("text/plain", b"slow")),
        ),
        (true, None) => Reply::ok(
            "text/html; charset=utf-8",
            b"<!doctype html>\n<script>var x = 0;</script>\n\
              <script defer src='?part=first'></script>\n\
              <script defer src='?part=second'></script>\n",
        ),
        (true, Some("first")) => script(&format!("{sync_xhr}x = 1;\n")),
        (true, Some("second")) => script("parent.postMessage(x, '*');\n"),
        (false, None) => Reply::ok(
            "text/html; charset=utf-8",
            b"<!doctype html>\n<script defer src='?part=defer'></script>\n",
        ),
        (false, Some("defer")) => script(&format!(
            "var s = document.createElement('script');\n\
             s.src = '?part=async';\n\
             document.head.appendChild(s);\n{sync_xhr}"
        )),
        (false, Some("async")) => script("parent.postMessage('done', '*');\n"),
        _ => Reply::with_fields(404, &[("Content-Type", "text/plain")], b"not found"),
    }
}

/// A response of `body` as `content_type`, with the fields of a
/// `.headers` file's text, each in place of one of its name before.
fn reply(content_type: &str, body: Vec<u8>, headers: Option<String>) -> Reply {
    let mut fields = vec![("Content-Type".to_string(), content_type.to_string())];
    for (name, value) in headers
        .iter()
        .flat_map(|text| text.lines())
        .filter_map(|line| line.split_once(':'))
    {
        let (name, value) = (name.trim(), value.trim());
        fields.retain(|(old, _)| !old.eq_ignore_ascii_case(name));
        fields.push((name.to_string(), value.to_string()));
    }
    let mut bytes = b"HTTP/1.1 200 OK\r\n".to_vec();
    for (name, value) in &fields {
        bytes.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    bytes.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
    bytes.extend_from_slice(&body);
    Reply::Send(bytes)
}

/// A page's clock, in nanoseconds since it was made: moved by the runner,
/// and, once it runs, by real time too between the runner's moves, as a
/// browser's clock runs while its page waits on the network or spins in
/// a script (`performance.now()` moving on as it reads it).
#[derive(Clone, Default)]
struct HandClock {
    at: Arc<AtomicU64>,
    /// When the runner last moved it, while it runs.
    since: Arc<Mutex<Option<Instant>>>,
}

impl HandClock {
    fn now(&self) -> Duration {
        let at = Duration::from_nanos(self.at.load(Ordering::Relaxed));
        let since = *self.since.lock().unwrap_or_else(|e| e.into_inner());
        at + since.map_or(Duration::ZERO, |since| since.elapsed())
    }

    fn set(&self, at: Duration) {
        let mut since = self.since.lock().unwrap_or_else(|e| e.into_inner());
        // What it has run since it was last moved counts too: it never
        // goes back.
        let ran = since.map_or(Duration::ZERO, |since| since.elapsed());
        let base = Duration::from_nanos(self.at.load(Ordering::Relaxed)) + ran;
        let to = at.max(base);
        let nanos = u64::try_from(to.as_nanos()).unwrap_or(u64::MAX);
        self.at.store(nanos, Ordering::Relaxed);
        if since.is_some() {
            *since = Some(Instant::now());
        }
    }

    /// From now on it runs in real time between the runner's moves.
    fn run(&self) {
        let now = self.now();
        *self.since.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        self.set(now);
    }
}

/// A page loaded: its engine, what its waker sends, and its clock.
struct Loaded {
    engine: Engine,
    woken: Receiver<()>,
    clock: HandClock,
}

/// An engine with the bundled font and a hand's clock that has loaded
/// `path` from `server` within `limit`; or why it could not.
fn load_waking(server: &TestServer, path: &str, limit: Duration) -> Result<Loaded, String> {
    let mut engine = Engine::with_fonts(
        text::FontCollection::from_bytes_with_monospace(
            text::TEST_FONT.to_vec(),
            0,
            text::TEST_MONO_FONT.to_vec(),
        )
        .expect("the bundled font parses"),
    );
    engine.set_scripting(true);
    // Sound starts without a user's activation, as the reference
    // browser is run for the tests (M40).
    engine.set_autoplay(true);
    engine.set_network(net::Client::new(runner_hosts()).with_transport(TRANSPORT.clone()));
    let clock = HandClock::default();
    let hand = clock.clone();
    engine.set_clock(Arc::new(move || hand.now()));
    let (wake, woken) = channel();
    engine.set_waker(move || {
        let _ = wake.send(());
    });
    // The window's size while the page loads and its scripts run, as the
    // reference browser is run: 800 by 600.
    engine.set_viewport(WIDTH, HEIGHT);
    engine.navigate(test_url(server, path));
    let deadline = Instant::now() + limit;
    loop {
        engine.poll_network();
        match engine.load_state() {
            LoadState::Loaded => {
                return Ok(Loaded {
                    engine,
                    woken,
                    clock,
                });
            }
            LoadState::Failed(error) => return Err(format!("{path} failed to load: {error}")),
            LoadState::Loading => {}
        }
        let left = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| format!("{path} took more than {limit:?} to load"))?;
        let _ = woken.recv_timeout(left);
    }
}

/// An engine with the bundled font that has loaded `path` from `server`,
/// or why it could not.
fn load(server: &TestServer, path: &str) -> Result<Engine, String> {
    load_waking(server, path, LOAD).map(|loaded| loaded.engine)
}

/// Where the page's clock goes from `now`: to the next frame, a frame's
/// time on when one is wanted now (`frame_wanted`), else when its
/// animations next change (`next_frame`), or to the next task due,
/// whichever comes first, and a millisecond on at least; `None` when
/// neither is.
/// Whether the page wants a frame at its time `now`: one now, or one at
/// a time it said it would want one that has come, as the end of a
/// transition's or an animation's delay, which a browser's frame
/// scheduler draws then.
fn frame_due(engine: &Engine, now: Duration) -> bool {
    engine.needs_frame() || engine.next_frame_at().is_some_and(|at| at <= now)
}

fn next_time(
    now: Duration,
    frame_wanted: bool,
    next_frame: Option<Duration>,
    next_task: Option<Duration>,
) -> Option<Duration> {
    let frame = if frame_wanted {
        Some(now + FRAME)
    } else {
        next_frame
    };
    [frame, next_task]
        .into_iter()
        .flatten()
        .min()
        .map(|at| at.max(now + Duration::from_millis(1)))
}

#[test]
fn a_harness_is_held_to_the_expectations_subtest_by_subtest() {
    let harness = |status, tests: &[(&str, u8)]| Harness {
        status,
        message: "why".to_string(),
        tests: tests
            .iter()
            .map(|(name, status)| (name.to_string(), *status, "said".to_string()))
            .collect(),
    };
    let expected = |keys: &[&str]| -> BTreeMap<String, String> {
        keys.iter()
            .map(|key| (key.to_string(), "a reason".to_string()))
            .collect()
    };
    let ran = harness(0, &[("a", 0), ("b", 1), ("c", 1)]);
    // Each failing subtest named: nothing unexpected.
    assert!(harness_unexpected("t.html", &ran, &expected(&["t.html\tb", "t.html\tc"])).is_empty());
    // One not named, one named that passes, one named that did not run,
    // and the whole test named though its harness finished.
    let unexpected = harness_unexpected(
        "t.html",
        &ran,
        &expected(&["t.html", "t.html\ta", "t.html\tb", "t.html\tgone"]),
    );
    assert_eq!(unexpected.len(), 4, "{unexpected:?}");
    assert!(unexpected[0].starts_with("PASS t.html: its harness finished"));
    assert!(unexpected[1].starts_with("PASS t.html\ta:"));
    assert!(unexpected[2].starts_with("FAIL t.html\tc: said"));
    assert!(unexpected[3].starts_with("GONE t.html\tgone:"));
    // Named whole as one that may pass or not: its harness finishing is
    // not unexpected, and its subtests are held as any are.
    let mut either = expected(&["t.html\tb", "t.html\tc"]);
    either.insert("t.html".to_string(), "either: timing".to_string());
    assert!(harness_unexpected("t.html", &ran, &either).is_empty());
    either.remove("t.html\tc");
    assert_eq!(harness_unexpected("t.html", &ran, &either).len(), 1);
    // A harness that did not finish: the test named whole, or it is
    // unexpected.
    let error = harness(1, &[("a", 0)]);
    assert!(harness_unexpected("t.html", &error, &expected(&["t.html"])).is_empty());
    assert_eq!(
        harness_unexpected("t.html", &error, &expected(&[])),
        ["ERROR t.html: why"]
    );
}

#[test]
fn an_expectation_names_a_subtest_in_ascii() {
    assert_eq!(
        unescape("sort: \\u{FFFD}=x&\\u{1F308}"),
        "sort: \u{FFFD}=x&\u{1F308}"
    );
    // What names no character stays as it is.
    assert_eq!(unescape("a \\u{zz} b \\u{D800}"), "a \\u{zz} b \\u{D800}");
}

#[test]
fn a_template_is_filled_as_wptserve_fills_it() {
    let request = net::test_server::ServerRequest {
        method: "GET".to_string(),
        target: "/dir/t.sub.html?logs=%5B%22a+b%22%5D&x=1".to_string(),
        headers: vec![
            ("Host".to_string(), format!("{HOST}:8000")),
            ("X-Y".to_string(), "z".to_string()),
        ],
        body: Vec::new(),
        connection: 0,
        index: 0,
        sni: None,
        stream: 0,
    };
    let filled = substitute(
        "{{host}} {{domains[www1]}} {{hosts[alt][]}} {{hosts[][www2]}} \
         {{ports[http][0]}} {{ports[https][0]}} {{location[server]}} \
         {{location[path]}}{{location[query]}} {{GET[logs]}} [{{GET[none]}}] \
         {{headers[x-y]}} {{$id:uuid()}} {{$id}} {{unknown}}",
        &request,
        8000,
        &Ports {
            http: vec![8000, 8001],
            https: vec![8443],
        },
    );
    let words: Vec<&str> = filled.split(' ').collect();
    assert_eq!(
        &words[..9],
        [
            HOST,
            &format!("www1.{HOST}"),
            ALT_HOST,
            &format!("www2.{HOST}"),
            "8000",
            "8443",
            &format!("http://{HOST}:8000"),
            "/dir/t.sub.html?logs=%5B%22a+b%22%5D&x=1",
            "[\"a",
        ]
    );
    assert_eq!(words[9], "b\"]");
    assert_eq!(words[10], "[]");
    assert_eq!(words[11], "z");
    assert_eq!(
        words[12], words[13],
        "a variable is the value it was set to"
    );
    assert!(words[12].starts_with("00000000-0000-4000-8000-"));
    assert_eq!(words[14], "{{unknown}}");
    assert_eq!(form_decoded("a%2Fb+c%zz"), "a/b c%zz");
    // Over TLS the location is `https:`; the second port is its own.
    let tls = net::test_server::ServerRequest {
        sni: Some(HOST.to_string()),
        ..request
    };
    let ports = Ports {
        http: vec![8000, 8001],
        https: vec![8443],
    };
    assert_eq!(
        substitute(
            "{{location[server]}} {{ports[http][1]}} {{ports[ws][0]}}",
            &tls,
            8443,
            &ports
        ),
        format!("https://{HOST}:8000 8001 1")
    );
}

#[test]
fn a_test_named_https_is_loaded_over_tls() {
    assert_eq!(
        url_at("d/t.https.any.html", 80, Some(443)).as_str(),
        format!("https://{HOST}/d/t.https.any.html")
    );
    assert_eq!(
        url_at("d/https.html", 8000, Some(8443)).as_str(),
        format!("http://{HOST}:8000/d/https.html")
    );
    assert_eq!(
        url_at("d/t.https.html", 8000, None).as_str(),
        format!("http://{HOST}:8000/d/t.https.html")
    );
}

#[test]
fn test_drivers_bless_is_a_users_click() {
    // The runner's `test_driver.bless` (see `VENDOR`): a trusted click on
    // its button, then the action, the button gone.
    let dir = out_dir().join("bless-test");
    fs::create_dir_all(dir.join("resources")).expect("a directory");
    for file in ["testharness.js", "testdriver.js"] {
        fs::copy(
            root().join("resources").join(file),
            dir.join("resources").join(file),
        )
        .expect("a copy");
    }
    fs::write(
        dir.join("t.html"),
        "<!doctype html><body>\
         <script src=/resources/testharness.js></script>\
         <script src=/resources/testharnessreport.js></script>\
         <script src=/resources/testdriver.js></script>\
         <script src=/resources/testdriver-vendor.js></script>\
         <script>\
         promise_test(async () => {\
           let trusted = null;\
           addEventListener('click', (e) => { trusted = e.isTrusted; }, true);\
           const value = await test_driver.bless('a test', () => 7);\
           assert_equals(value, 7);\
           assert_true(trusted, 'a trusted click');\
           assert_equals(document.querySelector('button'), null);\
         }, 'bless');\
         </script>",
    )
    .expect("a page");
    let server = serve(dir.clone(), true);
    let outcome = run_testharness(&server, "t.html", false);
    let _ = fs::remove_dir_all(&dir);
    assert!(outcome.passed, "{}", outcome.message);
}

#[test]
fn the_python_handlers_answer_as_wptserve_does() {
    let get = |target: &str, headers: &[(&str, &str)]| net::test_server::ServerRequest {
        method: "GET".to_string(),
        target: target.to_string(),
        headers: headers
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect(),
        body: Vec::new(),
        connection: 0,
        index: 0,
        sni: None,
        stream: 0,
    };
    let text = |reply: Option<Reply>| match reply {
        Some(Reply::Send(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
        Some(Reply::After(wait, reply)) => match *reply {
            Reply::Send(bytes) => format!("{wait:?} {}", String::from_utf8_lossy(&bytes)),
            other => format!("{other:?}"),
        },
        other => format!("{other:?}"),
    };
    let redirect = text(handler(
        "common/redirect.py",
        &get(
            "/common/redirect.py?location=http%3A%2F%2Fa%2Fb%3Fc&status=307",
            &[],
        ),
    ));
    assert!(redirect.starts_with("HTTP/1.1 307 "), "{redirect}");
    assert!(
        redirect.contains("Location: http://a/b?c\r\n"),
        "{redirect}"
    );
    let referrer = text(handler(
        "m/resources/referrer-checker.py",
        &get(
            "/m/resources/referrer-checker.py?name=x",
            &[("Referer", "http://r/")],
        ),
    ));
    assert!(
        referrer.contains("Access-Control-Allow-Origin: *"),
        "{referrer}"
    );
    assert!(
        referrer.ends_with("export const referrer = 'http://r/';"),
        "{referrer}"
    );
    let delayed = text(handler(
        "m/resources/delayed-modulescript.py",
        &get("/m/resources/delayed-modulescript.py?ms=20", &[]),
    ));
    assert!(delayed.starts_with("20ms HTTP/1.1 200"), "{delayed}");
    assert!(
        delayed.ends_with("export let delayedLoaded = true;"),
        "{delayed}"
    );
    let page = text(handler(
        "xhr/xmlhttprequest-sync-block-defer-scripts-subframe.html",
        &get(
            "/xhr/xmlhttprequest-sync-block-defer-scripts-subframe.html",
            &[],
        ),
    ));
    assert!(page.contains("<script defer src='?part=first'>"), "{page}");
    assert!(handler("x/redirect.pyc", &get("/x/redirect.pyc", &[])).is_none());
    // The `header` pipe adds its fields to a file's.
    let piped = text(Some(answer(
        &root(),
        true,
        &get(
            "/resources/testharness.js?pipe=header(Access-Control-Allow-Origin,*)",
            &[],
        ),
    )));
    assert!(
        piped.contains("\r\nAccess-Control-Allow-Origin: *\r\n"),
        "{piped}"
    );
    // The EventSource handlers (G74): a status with wptserve's reason,
    // an ID sent back, a reconnection's cookie state.
    let error = text(handler(
        "eventsource/resources/status-error.py",
        &get("/eventsource/resources/status-error.py?status=204", &[]),
    ));
    assert!(error.starts_with("HTTP/1.1 204 HAHAHAHA\r\n"), "{error}");
    assert!(error.ends_with("Content-Length: 0\r\n\r\n"), "{error}");
    let echoed = text(handler(
        "eventsource/resources/last-event-id.py",
        &get(
            "/eventsource/resources/last-event-id.py",
            &[("Last-Event-ID", "7")],
        ),
    ));
    assert!(echoed.ends_with("\r\n\r\ndata: 7\n\n"), "{echoed}");
    let opened = text(handler(
        "eventsource/resources/reconnect-fail.py",
        &get("/eventsource/resources/reconnect-fail.py?id=9", &[]),
    ));
    assert!(
        opened.contains("Set-Cookie: recon_fail_9=opened; Path=/\r\n"),
        "{opened}"
    );
    let closed = text(handler(
        "eventsource/resources/reconnect-fail.py",
        &get(
            "/eventsource/resources/reconnect-fail.py?id=9",
            &[("Cookie", "recon_fail_9=reconnected")],
        ),
    ));
    assert!(
        closed.starts_with("HTTP/1.1 204 NO CONTENT (CLOSE)\r\n"),
        "{closed}"
    );
}

#[test]
fn the_clock_moves_on_to_the_next_frame_or_task() {
    let ms = Duration::from_millis;
    assert_eq!(
        next_time(ms(100), true, None, Some(ms(500))),
        Some(ms(100) + FRAME)
    );
    assert_eq!(
        next_time(ms(100), false, Some(ms(300)), Some(ms(200))),
        Some(ms(200))
    );
    assert_eq!(
        next_time(ms(100), false, Some(ms(150)), Some(ms(200))),
        Some(ms(150))
    );
    assert_eq!(
        next_time(ms(100), false, None, Some(ms(50))),
        Some(ms(101)),
        "a task overdue: a millisecond on"
    );
    assert_eq!(next_time(ms(100), false, None, None), None);
}

#[test]
fn a_running_clock_moves_in_real_time_between_moves_and_never_back() {
    let clock = HandClock::default();
    clock.set(Duration::from_millis(100));
    // A hand's clock stands still.
    thread::sleep(Duration::from_millis(5));
    assert_eq!(clock.now(), Duration::from_millis(100));
    clock.run();
    thread::sleep(Duration::from_millis(5));
    let ran = clock.now();
    assert!(ran >= Duration::from_millis(105), "{ran:?}");
    // A move behind where it ran to leaves it there.
    clock.set(Duration::from_millis(101));
    assert!(clock.now() >= ran);
    clock.set(Duration::from_secs(2));
    assert!(clock.now() >= Duration::from_secs(2));
}

/// Whether the root element's `class` holds `class`.
fn waits(engine: &Engine, class: &str) -> bool {
    let document = engine.document();
    document
        .document_element()
        .and_then(|root| document.attr(root, "class"))
        .is_some_and(|classes| classes.split_ascii_whitespace().any(|c| c == class))
}

/// Runs the page's event loop until its root element no longer has
/// `class` (`reftest-wait`, or a crashtest's `test-wait`), as `wptrunner`
/// waits for it: the tasks due and the network's replies taken, a frame
/// drawn by time when one is wanted, its rendering steps and animation
/// frame callbacks with it, and the clock moved on to the next frame
/// wanted or task due; or to what the network sends, waited for. After
/// the first frame, `TestRendered` is dispatched at the root element,
/// bubbling, as the harness dispatches it; after the class goes, two
/// frames more. Fails past [`WAIT`] of the page's time, or with nothing
/// left to wait for.
fn wait_for(loaded: &mut Loaded, path: &str, class: &str) -> Result<(), String> {
    let Loaded {
        engine,
        woken,
        clock,
    } = loaded;
    if !waits(engine, class) {
        return Ok(());
    }
    let nothing = || format!("{path} kept {class} on, with nothing to wait for");
    let deadline = Instant::now() + LOAD;
    let mut rendered = false;
    while waits(engine, class) {
        let now = clock.now();
        if now > WAIT {
            return Err(format!("{path} kept {class} on for {WAIT:?}"));
        }
        engine.poll_network();
        engine.run_tasks();
        if frame_due(engine, now) || !rendered {
            engine.frame_at(WIDTH, HEIGHT, FrameTime::at(now));
        }
        if !rendered {
            rendered = true;
            run_script(
                engine,
                "document.documentElement.dispatchEvent(\
                 new Event('TestRendered', { bubbles: true }));",
            );
            continue;
        }
        if !waits(engine, class) {
            break;
        }
        // The clock waits for the network and the decoders, as a
        // testharness test's does (M33): an image a timer's screenshot
        // waits for is there however fast the machine fetched it.
        if engine.fetching() || engine.decoding() {
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(nothing)?;
            let _ = woken.recv_timeout(left.min(Duration::from_millis(100)));
            continue;
        }
        match next_time(
            now,
            engine.needs_frame(),
            engine.next_frame_at(),
            engine.next_task_at(),
        ) {
            Some(at) => clock.set(at),
            // Only the network can change anything now.
            None => {
                let left = deadline
                    .checked_duration_since(Instant::now())
                    .ok_or_else(nothing)?;
                woken
                    .recv_timeout(left.min(Duration::from_secs(2)))
                    .map_err(|_| nothing())?;
            }
        }
    }
    // Two frames more, as `wptrunner` waits two animation frames after
    // the class goes before it takes the screenshot: what the page
    // queued for them, its events and callbacks, is drawn.
    for _ in 0..2 {
        let now = clock.now() + FRAME;
        clock.set(now);
        engine.poll_network();
        engine.run_tasks();
        engine.frame_at(WIDTH, HEIGHT, FrameTime::at(now));
    }
    Ok(())
}

/// The RGB pixels of the page at `path`, drawn once what it draws is
/// decoded (M23): a frame asks for its images' pixels, and the one after
/// they are decoded draws them.
fn render(server: &TestServer, path: &str) -> Result<Vec<u8>, String> {
    let mut loaded = load_waking(server, path, LOAD)?;
    wait_for(&mut loaded, path, "reftest-wait")?;
    let Loaded {
        mut engine, woken, ..
    } = loaded;
    let deadline = Instant::now() + LOAD;
    let rgba = loop {
        let rgba = engine.frame(WIDTH, HEIGHT);
        if !engine.decoding() {
            break rgba;
        }
        while engine.decoding() {
            engine.poll_network();
            if !engine.decoding() {
                break;
            }
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| format!("{path}'s images took more than {LOAD:?} to decode"))?;
            let _ = woken.recv_timeout(left);
        }
    };
    Ok(rgba.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect())
}

/// The largest channel difference and the number of differing pixels.
fn differences(a: &[u8], b: &[u8]) -> (u32, u32) {
    let mut largest = 0u32;
    let mut pixels = 0u32;
    for (a, b) in a.chunks(3).zip(b.chunks(3)) {
        let d = a
            .iter()
            .zip(b)
            .map(|(a, b)| u32::from(a.abs_diff(*b)))
            .max()
            .unwrap_or(0);
        if d > 0 {
            pixels += 1;
            largest = largest.max(d);
        }
    }
    (largest, pixels)
}

/// Whether two renders count as equal under `fuzzy`, as `wptrunner`
/// decides (`RefTestImplementation.check_pass`): exactly equal without
/// fuzziness, else differences within both ranges — or none at all,
/// when a range allows none.
fn equal(largest: u32, pixels: u32, fuzzy: Option<Fuzzy>) -> bool {
    match fuzzy {
        None | Some(((0, 0), (0, 0))) => pixels == 0,
        Some(((channel_low, channel_high), (pixels_low, pixels_high))) => {
            (pixels == 0 && pixels_low == 0)
                || (largest == 0 && channel_low == 0)
                || ((channel_low..=channel_high).contains(&largest)
                    && (pixels_low..=pixels_high).contains(&pixels))
        }
    }
}

/// How long in real time a page may run before the runner gives up on
/// it, whatever it is doing: past its own waits (`LOAD`, and the harness's
/// on the page's clock), which a page cannot pass unless one call into
/// the engine never returns. A page given up on still computes until the
/// process ends, starving the others on CI's runners (CI 45294459933):
/// one known to is not run (`not-run:` in expectations.txt).
const GIVE_UP: Duration = Duration::from_secs(90);

/// The pages that leave work running after they end (G255 step 7): a
/// PBKDF2 derivation of 512 MiB at 100,000 iterations, length -8 wrapped
/// to 2^32 - 8 bits, which Chrome times out on too. Its lane is abandoned
/// as the page's engine goes, and computes until the process ends. Run
/// last, the cores they keep are lost for the run's last minutes alone.
const LEAVES_WORK: [&str; 2] = [
    "WebCryptoAPI/derive_bits_keys/derived_bits_length.https.any.html",
    "WebCryptoAPI/derive_bits_keys/derived_bits_length.https.any.worker.html",
];

/// Runs `run` on each of `items` on `threads` threads, and gives the
/// results in the items' order. A run past `limit` of real time is given
/// up from outside it: its result is `gave_up`'s, and its thread, which
/// nothing can stop, is left to the process's end, a new thread taking
/// its place. No page, however it blocks, holds the run (the lead's
/// ruling, 2026-11-24: WebCryptoAPI's derived_bits_length asks a 512 MiB
/// PBKDF2 derivation, synchronous in the renderer until G255 step 7).
fn run_all<T, R>(
    items: Vec<T>,
    threads: usize,
    limit: Duration,
    run: impl Fn(&T) -> R + Send + Sync + 'static,
    gave_up: impl Fn(&T) -> R,
) -> Vec<R>
where
    T: Send + Sync + 'static,
    R: Send + 'static,
{
    struct Slots<R> {
        results: Vec<Option<R>>,
        started: Vec<Option<Instant>>,
    }
    let count = items.len();
    let items = Arc::new(items);
    let run = Arc::new(run);
    let next = Arc::new(AtomicUsize::new(0));
    let slots = Arc::new((
        Mutex::new(Slots {
            results: (0..count).map(|_| None).collect(),
            started: vec![None; count],
        }),
        std::sync::Condvar::new(),
    ));
    let spawn = || {
        let (items, run, next, slots) = (items.clone(), run.clone(), next.clone(), slots.clone());
        // The engine's stack, which its scripts need (G253).
        thread::Builder::new()
            .stack_size(engine::STACK_SIZE)
            .spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(i) else {
                        break;
                    };
                    slots.0.lock().unwrap_or_else(|e| e.into_inner()).started[i] =
                        Some(Instant::now());
                    let result = run(item);
                    let mut held = slots.0.lock().unwrap_or_else(|e| e.into_inner());
                    // A run given up keeps the result it was given, and
                    // one that ends after the results were taken has no
                    // place left (CI 45294459933).
                    if let Some(slot) = held.results.get_mut(i)
                        && slot.is_none()
                    {
                        *slot = Some(result);
                    }
                    drop(held);
                    slots.1.notify_all();
                }
            })
            .expect("a runner's thread");
    };
    for _ in 0..threads.max(1) {
        spawn();
    }
    let mut held = slots.0.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if held.results.iter().all(Option::is_some) {
            break;
        }
        for i in 0..count {
            let late =
                held.results[i].is_none() && held.started[i].is_some_and(|at| at.elapsed() > limit);
            if late {
                held.results[i] = Some(gave_up(&items[i]));
                spawn();
            }
        }
        held = slots
            .1
            .wait_timeout(held, Duration::from_millis(250))
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    held.results
        .drain(..)
        .map(|r| r.expect("every item ran"))
        .collect()
}

/// The vendored tree served as the runner serves its testharness tests,
/// its pages made and its results written into them the same way, for
/// the reference browser to run the same pages and say its own results
/// (G255 step 6: Chrome 157's on WebCryptoAPI). Run alone:
/// `cargo test --test wpt -- --ignored --nocapture serve_for_the_reference_browser`;
/// it says its port and serves for MIREL_WPT_SERVE_SECS (an hour).
#[test]
#[ignore]
fn serve_for_the_reference_browser() {
    let harness = serve(root(), true);
    let _ = PORTS.set(Ports {
        http: vec![harness.port()],
        ..Ports::default()
    });
    println!("serving on {}", harness.port());
    let secs = std::env::var("MIREL_WPT_SERVE_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3600);
    thread::sleep(Duration::from_secs(secs));
}

/// The runner gives up on a run past its limit and goes on with the
/// rest, the run that never returns left behind.
#[test]
fn a_run_past_its_limit_is_given_up_and_the_rest_go_on() {
    let items: Vec<u32> = (0..6).collect();
    let started = Instant::now();
    let results = run_all(
        items,
        2,
        Duration::from_millis(300),
        |&n| {
            if n == 2 {
                // Never returns, as a renderer's call that blocks.
                loop {
                    thread::park();
                }
            }
            n * 10
        },
        |&n| 1000 + n,
    );
    assert_eq!(results, [0, 10, 1002, 30, 40, 50]);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
}

/// What running a test gave.
struct Outcome {
    passed: bool,
    message: String,
    /// For a failing reftest: the test's render and the closest
    /// reference's, with the reference's path.
    images: Option<(Vec<u8>, Vec<u8>, String)>,
    /// For a testharness test whose harness wrote its results.
    harness: Option<Harness>,
}

impl Outcome {
    fn pass() -> Self {
        Outcome {
            passed: true,
            message: String::new(),
            images: None,
            harness: None,
        }
    }

    fn fail(message: String) -> Self {
        Outcome {
            passed: false,
            message,
            images: None,
            harness: None,
        }
    }
}

/// What the runner's `testharnessreport.js` wrote: the harness's status
/// and message, and each subtest's name, status and message. A status
/// is testharness.js's: 0 for an harness that finished (OK) or a subtest
/// that passed.
struct Harness {
    status: u8,
    message: String,
    tests: Vec<(String, u8, String)>,
}

/// testharness.js's names of a harness's statuses.
const HARNESS_STATUSES: [&str; 4] = ["OK", "ERROR", "TIMEOUT", "PRECONDITION_FAILED"];

/// testharness.js's names of a subtest's statuses.
const SUBTEST_STATUSES: [&str; 5] = ["PASS", "FAIL", "TIMEOUT", "NOTRUN", "PRECONDITION_FAILED"];

fn status_name(names: &[&'static str], status: u8) -> &'static str {
    names.get(usize::from(status)).copied().unwrap_or("UNKNOWN")
}

/// The page's time a testharness test may take, as `wptrunner` gives
/// it: ten seconds, a minute for one whose `timeout` is long.
const HARNESS_WAIT: Duration = Duration::from_secs(10);
const HARNESS_WAIT_LONG: Duration = Duration::from_secs(60);

/// wptrunner's `--timeout-multiplier` for a runner slower than the
/// machines the tests were written for, from
/// `MIREL_WPT_TIMEOUT_MULTIPLIER` (1 to 10; 1 when unset): CI sets it
/// on macOS, whose runner takes the whole run about 2.5 times as long
/// as the reference machine (1,090 s against 430 s). It stretches the
/// wait only of a test whose page plays media or renders sound, which
/// run at the output's clock in real time however slowly the rest of
/// the page runs: `preserves-pitch.html` plays 3.5 s of sound at six
/// rates, and on that runner its load and seeks, taken 2.5 times as
/// long, left its last rate short of its ten seconds (CI 44740188267;
/// here it ends in 5.5 s of page time, 3.6 s of it after the load).
fn timeout_multiplier() -> u32 {
    multiplier_of(
        std::env::var("MIREL_WPT_TIMEOUT_MULTIPLIER")
            .ok()
            .as_deref(),
    )
}

/// The multiplier a value of `MIREL_WPT_TIMEOUT_MULTIPLIER` names.
fn multiplier_of(value: Option<&str>) -> u32 {
    value
        .and_then(|value| value.trim().parse::<u32>().ok())
        .map_or(1, |n| n.clamp(1, 10))
}

#[test]
fn the_timeout_multiplier_is_a_whole_number_from_one_to_ten() {
    assert_eq!(multiplier_of(None), 1);
    assert_eq!(multiplier_of(Some("3")), 3);
    assert_eq!(multiplier_of(Some(" 2 ")), 2);
    assert_eq!(multiplier_of(Some("0")), 1);
    assert_eq!(multiplier_of(Some("50")), 10);
    assert_eq!(multiplier_of(Some("2.5")), 1);
    assert_eq!(multiplier_of(Some("")), 1);
}
/// The real time a page with workers is given before each move of its
/// clock (M31).
const WORKER_SLICE: Duration = Duration::from_millis(20);

/// The most real time a page with workers waits out a move of its clock
/// (M33).
const WORKER_WAIT: Duration = Duration::from_secs(1);

/// The results the report wrote into the page, once it has; a subtest
/// that names one of the servers' ports, which each run's servers
/// choose, has it as `PORT` (M33).
fn harness_results(engine: &Engine) -> Option<Harness> {
    // The page's port, and the run's others.
    let mut ports: Vec<String> = engine
        .url()
        .and_then(net::Url::port)
        .map(|port| port.to_string())
        .into_iter()
        .collect();
    if let Some(run) = PORTS.get() {
        ports.extend(run.http.iter().chain(&run.https).map(u16::to_string));
    }
    let document = engine.document();
    let out = document
        .subtree(document.root())
        .find(|&id| document.attr(id, "id") == Some("wpt-results"))?;
    let text = document.text_content(out);
    let mut lines = text.split('\n');
    let (status, message) = lines.next()?.split_once('\t')?;
    let tests = lines
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let status = fields.next()?.parse().ok()?;
            let name = without_ports(fields.next()?, &ports);
            Some((name, status, fields.next().unwrap_or("").to_string()))
        })
        .collect();
    Some(Harness {
        status: status.parse().ok()?,
        message: message.to_string(),
        tests,
    })
}

/// `name` with each of `ports` that stands as a URL's port, after a `:`
/// and before no digit, written `PORT`: a port's digits elsewhere in it
/// are the test's own (CI found html5lib's `<?z0123456789>` named
/// `<?z012PORT89>` when a server drew port 3456).
fn without_ports(name: &str, ports: &[String]) -> String {
    let mut out = String::with_capacity(name.len());
    let mut rest = name;
    'scan: while let Some(at) = rest.find(':') {
        out.push_str(&rest[..=at]);
        rest = &rest[at + 1..];
        for port in ports {
            if let Some(after) = rest.strip_prefix(port.as_str())
                && !after.starts_with(|c: char| c.is_ascii_digit())
            {
                out.push_str("PORT");
                rest = after;
                continue 'scan;
            }
        }
    }
    out.push_str(rest);
    out
}

#[test]
fn a_port_is_named_only_where_it_stands_as_one() {
    let ports = ["3456".to_owned(), "8000".to_owned()];
    assert_eq!(
        without_ports("<body><?z0123456789>", &ports),
        "<body><?z0123456789>"
    );
    assert_eq!(
        without_ports("to http://a.localhost:3456/x and :80001 and :8000", &ports),
        "to http://a.localhost:PORT/x and :80001 and :PORT"
    );
    assert_eq!(without_ports("::3456	", &ports), "::PORT	");
}

/// Runs the testharness test at `path` until its harness writes its
/// results, as [`wait_for`] runs a page's event loop: the network's
/// replies taken and the tasks due run, a frame drawn by time when one
/// is wanted, and the clock moved on to the next frame or task, but only
/// once no fetch is in flight, so that a page waiting on the server is
/// not timed out by its own timers running ahead.
fn run_testharness(server: &TestServer, path: &str, long: bool) -> Outcome {
    let mut loaded = match load_waking(server, path, load_limit(long)) {
        Ok(loaded) => loaded,
        Err(error) => return Outcome::fail(error),
    };
    let Loaded {
        engine,
        woken,
        clock,
    } = &mut loaded;
    let wait = if long {
        HARNESS_WAIT_LONG
    } else {
        HARNESS_WAIT
    };
    let started = Instant::now();
    // Whether the page played media or rendered sound in real time:
    // its wait is then the slow runner's, `timeout_multiplier` times as
    // long.
    let mut real_time = false;
    // When the page's clock last moved, in real time.
    let mut moved = Instant::now();
    // What the console said, but for the runner.
    let mut said = Vec::new();
    // The page's time runs on while it waits, and its frames come a frame
    // apart, as a browser's do: not at every poll.
    clock.run();
    let mut last_frame: Option<Duration> = None;
    loop {
        let now = clock.now();
        engine.poll_network();
        engine.run_tasks();
        bless(engine, now, &mut said);
        if frame_due(engine, now) && last_frame.is_none_or(|last| now >= last + FRAME) {
            engine.frame_at(WIDTH, HEIGHT, FrameTime::at(now));
            // An animation frame's callbacks may ask for keys or clicks.
            bless(engine, now, &mut said);
            last_frame = Some(now);
        }
        if let Some(harness) = harness_results(engine) {
            let passed = harness.status == 0 && harness.tests.iter().all(|(_, s, _)| *s == 0);
            let failed = harness.tests.iter().filter(|(_, s, _)| *s != 0).count();
            let message = match harness.status {
                0 => format!("{failed} of {} subtests failed", harness.tests.len()),
                status => format!(
                    "harness {}: {}",
                    status_name(&HARNESS_STATUSES, status),
                    harness.message
                ),
            };
            return Outcome {
                passed,
                message,
                images: None,
                harness: Some(harness),
            };
        }
        real_time |= engine.plays_media() || engine.renders_sound();
        let times = if real_time { timeout_multiplier() } else { 1 };
        let wait = wait * times;
        if now > wait {
            return unfinished(
                engine,
                said,
                format!("TIMEOUT: still running after {wait:?} of its time"),
            );
        }
        let left = (started + LOAD * times).checked_duration_since(Instant::now());
        let Some(left) = left else {
            return unfinished(
                engine,
                said,
                format!("TIMEOUT: still running after {:?}", LOAD * times),
            );
        };
        // While a fetch is in flight the page's clock runs in real time,
        // its frames and timers falling as they come.
        if engine.fetching() {
            let frame_due = engine.needs_frame().then(|| {
                last_frame.map_or(Duration::ZERO, |last| (last + FRAME).saturating_sub(now))
            });
            let wait = frame_due.unwrap_or(Duration::from_millis(100));
            let _ = woken.recv_timeout(left.min(wait).max(Duration::from_millis(1)));
            continue;
        }
        let next = next_time(
            now,
            engine.needs_frame(),
            engine.next_frame_at(),
            engine.next_task_at(),
        )
        .map(|at| match last_frame {
            // The next frame a frame after the last.
            Some(last) if engine.needs_frame() => at.max(last + FRAME),
            _ => at,
        });
        // A page's workers run in real time (M31): what they send is
        // taken for a slice of real time before the page's clock moves
        // on, however often they send; and a move longer than a slice is
        // waited out in real time, up to a second (M33), so that a worker
        // the page's own timeout waits for has the time it would have. So
        // does a page whose `AudioContext` renders, at the output's clock.
        let slice = moved.elapsed();
        if engine.has_workers() || engine.renders_sound() || engine.crypto_busy() {
            let jump = next.map_or(Duration::ZERO, |at| at.saturating_sub(now));
            let real = jump.clamp(WORKER_SLICE, WORKER_WAIT);
            if slice < real {
                let _ = woken.recv_timeout(real - slice);
                continue;
            }
        }
        match next {
            Some(at) => {
                clock.set(at);
                moved = Instant::now();
            }
            // Only the network, a decoder, a worker, a graph or the crypto
            // lane can change anything now; a worker, a graph or the lane
            // may take its time.
            None => {
                let quiet =
                    if engine.has_workers() || engine.renders_sound() || engine.crypto_busy() {
                        left
                    } else {
                        left.min(Duration::from_secs(1))
                    };
                if woken.recv_timeout(quiet).is_err() {
                    return unfinished(
                        engine,
                        said,
                        "TIMEOUT: nothing left to wait for".to_string(),
                    );
                }
            }
        }
    }
}

/// Makes the clicks the runner's `test_driver.bless` asks for on the
/// console (see [`VENDOR`]), at the page's time `now`, as a user's press
/// and release of the primary button at the point it names: the user's
/// activation for the page. What else the console said is kept in `said`.
fn bless(engine: &mut Engine, now: Duration, said: &mut Vec<String>) {
    for entry in engine.take_console() {
        if let Some(keys) = entry.text.strip_prefix("wpt-keys\t") {
            engine.frame_at(WIDTH, HEIGHT, FrameTime::at(now));
            send_keys(engine, keys);
            continue;
        }
        if let Some(actions) = entry.text.strip_prefix("wpt-actions\t") {
            engine.frame_at(WIDTH, HEIGHT, FrameTime::at(now));
            key_actions(engine, actions, now);
            continue;
        }
        let point = entry.text.strip_prefix("wpt-bless\t").and_then(|point| {
            let (x, y) = point.split_once('\t')?;
            Some((x.parse::<f32>().ok()?, y.parse::<f32>().ok()?))
        });
        let Some((x, y)) = point else {
            said.push(entry.text);
            continue;
        };
        // Laid out as it is now, so that the press finds the button.
        engine.frame_at(WIDTH, HEIGHT, FrameTime::at(now));
        engine.pointer_down(x, y, engine::Button::Primary, 1);
        engine.pointer_up(x, y, engine::Button::Primary, 1);
    }
}

/// Presses and releases each key of `keys`, WebDriver's: its special
/// keys by their code points (Tab, Enter, Escape, the arrows and the
/// rest the vendor names), its modifier keys held down to the end, every
/// other character a key that types it.
fn send_keys(engine: &mut Engine, keys: &str) {
    let mut modifiers = engine::Modifiers::default();
    for c in keys.chars() {
        if webdriver_modifier(c, &mut modifiers, true) {
            continue;
        }
        engine.set_modifiers(modifiers);
        let key = webdriver_key(c);
        engine.key_down(&key);
        engine.key_up(&key);
    }
    engine.set_modifiers(engine::Modifiers::default());
}

/// Performs the actions of a `test_driver.action_sequence` the vendor
/// flattened tick by tick (see [`VENDOR`]), at the page's time `now`:
/// each a `d` for a key's press or a `u` for its release, then the key's
/// code point, WebDriver's, in decimal; an `m` for a pointer move, then
/// the point; a `p` for a pointer button's press or an `r` for its
/// release, then WebDriver's button number and the point; a `w` for a
/// wheel's turn, then the point and the amounts across and down; a `t`
/// for a touch's, then `d` for its going down, `m` for its move or `u`
/// for its lifting, then the point. A
/// modifier key is held from its press to its release, and none past the
/// sequence's end; a press where the last release of the same button
/// was is the next of a run of quick ones, as a double click's second.
fn key_actions(engine: &mut Engine, actions: &str, now: Duration) {
    let mut modifiers = engine::Modifiers::default();
    let mut released: Option<(u32, f32, f32)> = None;
    let mut count = 1;
    // Where the viewport's scrollbar thumb was taken, down from its top,
    // while the primary button holds it, as the shell drags it.
    let mut thumb: Option<f32> = None;
    for action in actions.split('\t') {
        let numbers = |rest: &str| -> Vec<f32> {
            rest.split(',')
                .filter_map(|n| n.parse::<f32>().ok())
                .collect()
        };
        match action.split_at_checked(1) {
            Some(("m", rest)) => {
                if let [x, y] = numbers(rest)[..] {
                    engine.frame_at(WIDTH, HEIGHT, FrameTime::at(now));
                    match (thumb, engine.scrollbar()) {
                        (Some(grab), Some(bar)) if bar.h > bar.thumb_h => {
                            engine.scroll_to_fraction((y - grab) / (bar.h - bar.thumb_h));
                        }
                        _ => engine.pointer_move(x, y),
                    }
                }
                continue;
            }
            Some((kind @ ("p" | "r"), rest)) => {
                if let [button, x, y] = numbers(rest)[..] {
                    let number = button as u32;
                    let button = match number {
                        1 => engine::Button::Auxiliary,
                        2 => engine::Button::Secondary,
                        3 => engine::Button::Back,
                        4 => engine::Button::Forward,
                        _ => engine::Button::Primary,
                    };
                    engine.frame_at(WIDTH, HEIGHT, FrameTime::at(now));
                    // The viewport's scrollbar is the browser's, not the
                    // page's: a press on its thumb takes it, as the shell
                    // takes it, and the release lets it go.
                    if kind == "p"
                        && number == 0
                        && let Some(bar) = engine.scrollbar()
                        && bar.thumb_contains(x, y)
                    {
                        thumb = Some(y - bar.thumb_y);
                        engine.hold_scrollbar(true);
                        continue;
                    }
                    if kind == "r" && number == 0 && thumb.take().is_some() {
                        engine.hold_scrollbar(false);
                        continue;
                    }
                    if kind == "p" {
                        count = match released {
                            Some((b, rx, ry)) if b == number && rx == x && ry == y => count + 1,
                            _ => 1,
                        };
                        engine.pointer_down(x, y, button, count);
                    } else {
                        engine.pointer_up(x, y, button, count);
                        released = Some((number, x, y));
                    }
                }
                continue;
            }
            // A touch's: it goes down, moves, panning what it is on,
            // and is lifted.
            Some(("t", rest)) => {
                let Some((kind, rest)) = rest.split_at_checked(1) else {
                    continue;
                };
                if let [x, y] = numbers(rest)[..] {
                    engine.frame_at(WIDTH, HEIGHT, FrameTime::at(now));
                    match kind {
                        "d" => engine.touch_down(x, y),
                        "m" => engine.touch_move(x, y),
                        _ => engine.touch_up(x, y),
                    }
                }
                continue;
            }
            Some(("w", rest)) => {
                if let [x, y, dx, dy] = numbers(rest)[..] {
                    engine.frame_at(WIDTH, HEIGHT, FrameTime::at(now));
                    // A precise wheel, its scroll at once, as the reference
                    // browser takes WebDriver's.
                    if dy != 0.0 {
                        engine.wheel_precise(x, y, dy);
                    }
                    if dx != 0.0 {
                        engine.wheel_across_precise(x, y, dx);
                    }
                }
                continue;
            }
            _ => {}
        }
        let (down, code) = match action.split_at_checked(1) {
            Some(("d", code)) => (true, code),
            Some(("u", code)) => (false, code),
            _ => continue,
        };
        let Some(c) = code.parse::<u32>().ok().and_then(char::from_u32) else {
            continue;
        };
        if webdriver_modifier(c, &mut modifiers, down) {
            engine.set_modifiers(modifiers);
            continue;
        }
        let key = webdriver_key(c);
        if down {
            engine.key_down(&key);
        } else {
            engine.key_up(&key);
        }
    }
    engine.set_modifiers(engine::Modifiers::default());
}

/// Sets the modifier WebDriver's code point `c` names, if it names one,
/// in `modifiers`, to `down`; whether it does.
fn webdriver_modifier(c: char, modifiers: &mut engine::Modifiers, down: bool) -> bool {
    let held = match c {
        '\u{E008}' | '\u{E050}' => &mut modifiers.shift,
        '\u{E009}' | '\u{E051}' => &mut modifiers.ctrl,
        '\u{E00A}' | '\u{E052}' => &mut modifiers.alt,
        '\u{E03D}' | '\u{E053}' => &mut modifiers.meta,
        _ => return false,
    };
    *held = down;
    true
}

/// The key WebDriver's code point `c` names: its special keys (Tab,
/// Enter, Escape, the arrows and the rest the vendor names) by their
/// code points, every other character a key that types it.
fn webdriver_key(c: char) -> engine::Key {
    let named = |key: &str| engine::Key::new(key, key);
    match c {
        '\u{E003}' => named("Backspace"),
        '\u{E004}' => named("Tab"),
        '\u{E006}' | '\u{E007}' => named("Enter"),
        '\u{E00C}' => named("Escape"),
        '\u{E00D}' => engine::Key {
            text: Some(" ".to_owned()),
            ..engine::Key::new(" ", "Space")
        },
        '\u{E00E}' => named("PageUp"),
        '\u{E00F}' => named("PageDown"),
        '\u{E010}' => named("End"),
        '\u{E011}' => named("Home"),
        '\u{E012}' => named("ArrowLeft"),
        '\u{E013}' => named("ArrowUp"),
        '\u{E014}' => named("ArrowRight"),
        '\u{E015}' => named("ArrowDown"),
        '\u{E017}' => named("Delete"),
        c => engine::Key {
            text: Some(c.to_string()),
            ..engine::Key::new(&c.to_string(), "")
        },
    }
}

/// A testharness test that did not finish, `why`, with the subtests that
/// did, as the report logged them, and the last of what else its
/// console said (`said`, then what is left on it).
fn unfinished(engine: &mut Engine, mut said: Vec<String>, why: String) -> Outcome {
    said.extend(engine.take_console().into_iter().map(|entry| entry.text));
    let (done, said): (Vec<String>, Vec<String>) = said
        .into_iter()
        .partition(|text| text.starts_with("wpt-done\t"));
    let done: Vec<&str> = done
        .iter()
        .map(|text| text.trim_start_matches("wpt-done\t"))
        .collect();
    let said: Vec<String> = said
        .iter()
        .rev()
        .take(5)
        .rev()
        .map(|text| text.chars().take(200).collect())
        .collect();
    Outcome::fail(format!(
        "{why}; finished: [{}]; said: {said:?}",
        done.join(" | ")
    ))
}

fn run_reftest(
    server: &TestServer,
    path: &str,
    refs: &[(bool, String)],
    fuzzy: &[(String, Fuzzy)],
) -> Outcome {
    let test = match render(server, path) {
        Ok(test) => test,
        Err(error) => return Outcome::fail(error),
    };
    let fuzziness = |reference: &str| {
        fuzzy
            .iter()
            .find(|(r, _)| r == reference)
            .or_else(|| fuzzy.iter().find(|(r, _)| r.is_empty()))
            .map(|(_, f)| *f)
    };
    let mut matched = !refs.iter().any(|(must_match, _)| *must_match);
    let mut messages = Vec::new();
    let mut closest: Option<(u32, Vec<u8>, String)> = None;
    for (must_match, reference) in refs {
        let rendered = match render(server, reference) {
            Ok(rendered) => rendered,
            Err(error) => return Outcome::fail(error),
        };
        let (largest, pixels) = differences(&test, &rendered);
        let same = equal(largest, pixels, fuzziness(reference));
        if *must_match {
            if same {
                matched = true;
            } else {
                messages.push(format!(
                    "{pixels} pixels differ from {reference}, by up to {largest}"
                ));
                if closest.as_ref().is_none_or(|(p, _, _)| pixels < *p) {
                    closest = Some((pixels, rendered, reference.clone()));
                }
            }
        } else if same {
            return Outcome::fail(format!(
                "renders the same as {reference}, which it must not"
            ));
        }
    }
    if matched {
        return Outcome::pass();
    }
    Outcome {
        passed: false,
        message: messages.join("; "),
        images: closest.map(|(_, reference, name)| (test, reference, name)),
        harness: None,
    }
}

/// An element's boxes, from the engine's fragments: its first box
/// fragment's border box, or the union of its inline boxes on their
/// lines, in document coordinates, and the left border's width.
#[derive(Debug, Clone, Copy)]
struct Boxes {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    border_left: f32,
    border_top: f32,
    border_right: f32,
    border_bottom: f32,
    inline: bool,
}

/// The boxes of every element that has one.
fn boxes(layout: &layout::DocumentLayout) -> HashMap<NodeId, Boxes> {
    let mut out: HashMap<NodeId, Boxes> = HashMap::new();
    for placed in layout.placed() {
        let f = placed.fragment;
        if f.generated.is_some() {
            continue;
        }
        let inline = match f.kind {
            FragmentKind::Box => false,
            FragmentKind::InlineBox => true,
            FragmentKind::Text(_) | FragmentKind::Marker(_) | FragmentKind::Replaced(_) => continue,
        };
        match out.get_mut(&f.node) {
            None => {
                out.insert(f.node, own(f, placed.x, placed.y, inline));
            }
            Some(b) if b.inline && inline => {
                let (x, y) = (placed.x, placed.y);
                let (right, bottom) = ((b.x + b.w).max(x + f.w), (b.y + b.h).max(y + f.h));
                b.x = b.x.min(x);
                b.y = b.y.min(y);
                b.w = right - b.x;
                b.h = bottom - b.y;
            }
            Some(_) => {}
        }
    }
    out
}

/// The boxes of `f`, at `(x, y)` on the page.
fn own(f: &Fragment, x: f32, y: f32, inline: bool) -> Boxes {
    let border = f.style.used_border_width();
    Boxes {
        x,
        y,
        w: f.w,
        h: f.h,
        border_left: border[LEFT],
        border_top: border[TOP],
        border_right: border[RIGHT],
        border_bottom: border[style::computed::BOTTOM],
        inline,
    }
}

/// A rounding as a browser's integer CSSOM values have it: half up,
/// for a size as for a position. The reference browser's `offsetWidth`
/// and `clientWidth` are the size rounded, wherever the box starts —
/// not the distance between its two edges rounded, which M17's layouts
/// found a pixel apart for a box a third of a pixel into one.
fn round(v: f32) -> f64 {
    (f64::from(v) + 0.5).floor()
}

/// The values `check-layout-th.js` reads, for one page.
struct Checker<'e> {
    document: &'e Document,
    boxes: HashMap<NodeId, Boxes>,
    styles: &'e style::Styles,
}

impl Checker<'_> {
    /// CSSOM View's `offsetParent`: none for the root, the body, an
    /// element with no box, or a fixed one no ancestor is a containing
    /// block for, as one whose transform properties or `will-change`
    /// make it so is (M19); else the nearest ancestor that is a
    /// containing block for absolutely positioned descendants, by its
    /// position or, as the reference browser has it, by those
    /// properties, or is a cell or a table when the element is not
    /// positioned, or is the body.
    fn offset_parent(&self, id: NodeId) -> Option<NodeId> {
        let tag = |n: NodeId| self.document.tag(n).unwrap_or("").to_ascii_lowercase();
        let position = |n: NodeId| self.styles.get(n).map(|s| s.position);
        // Whether the element's effects make it a containing block for
        // every descendant (`all`) or for the absolutely positioned
        // ones; the transform properties apply to a box that is not an
        // inline one alone.
        let contains = |n: NodeId, all: bool| {
            let transformable = self.boxes.get(&n).is_some_and(|b| !b.inline);
            self.styles.get(n).is_some_and(|s| {
                if all {
                    s.effects().contains_all_of(transformable)
                } else {
                    s.effects().contains_absolutes_of(transformable)
                }
            })
        };
        if !self.boxes.contains_key(&id) || matches!(tag(id).as_str(), "html" | "body") {
            return None;
        }
        if position(id) == Some(Position::Fixed)
            && !self
                .document
                .ancestors(id)
                .any(|a| self.document.is_element(a) && contains(a, true))
        {
            return None;
        }
        let positioned = position(id).is_some_and(|p| p != Position::Static);
        for ancestor in self.document.ancestors(id) {
            if !self.document.is_element(ancestor) {
                continue;
            }
            let t = tag(ancestor);
            if position(ancestor).is_some_and(|p| p != Position::Static)
                || contains(ancestor, false)
                || t == "body"
                || (!positioned && matches!(t.as_str(), "td" | "th" | "table"))
            {
                return Some(ancestor);
            }
        }
        None
    }

    /// `offsetLeft` and `offsetTop`: the border box from the offset
    /// parent's padding box, or from the document when there is none or
    /// it is the body.
    fn offset(&self, id: NodeId) -> (f64, f64) {
        let Some(b) = self.boxes.get(&id) else {
            return (0.0, 0.0);
        };
        let parent = self
            .offset_parent(id)
            .filter(|&p| {
                self.document
                    .tag(p)
                    .is_some_and(|t| !t.eq_ignore_ascii_case("body"))
            })
            .and_then(|p| self.boxes.get(&p));
        match parent {
            Some(p) => (
                round(b.x - p.x - p.border_left),
                round(b.y - p.y - p.border_top),
            ),
            None => (round(b.x), round(b.y)),
        }
    }

    /// The value a `data-*` expectation is checked against, as a number
    /// or, for the display, a keyword.
    fn value(&self, id: NodeId, attribute: &str) -> Value {
        let b = self.boxes.get(&id).copied();
        let number = |f: &dyn Fn(Boxes) -> f64| Value::Number(b.map_or(0.0, f));
        match attribute {
            "data-expected-width" => number(&|b| round(b.w)),
            "data-expected-height" => number(&|b| round(b.h)),
            "data-offset-x" => Value::Number(self.offset(id).0),
            "data-offset-y" => Value::Number(self.offset(id).1),
            "data-expected-client-width" => number(&|b| {
                if b.inline {
                    0.0
                } else {
                    round(b.w - b.border_left - b.border_right)
                }
            }),
            "data-expected-client-height" => number(&|b| {
                if b.inline {
                    0.0
                } else {
                    round(b.h - b.border_top - b.border_bottom)
                }
            }),
            "data-expected-bounding-client-rect-width" => number(&|b| f64::from(b.w)),
            "data-expected-bounding-client-rect-height" => number(&|b| f64::from(b.h)),
            "data-total-x" => Value::Number(
                self.offset(id).0
                    + b.filter(|b| !b.inline)
                        .map_or(0.0, |b| round(b.border_left)),
            ),
            "data-total-y" => Value::Number(
                self.offset(id).1 + b.filter(|b| !b.inline).map_or(0.0, |b| round(b.border_top)),
            ),
            "data-expected-display" => Value::Keyword(
                self.styles
                    .get(id)
                    .map_or("none", |s| display_name(s.display)),
            ),
            other => panic!("the rule lets no {other} through"),
        }
    }

    /// The failures among `id`'s expectations, each described.
    fn check(&self, id: NodeId, failures: &mut Vec<String>) {
        for (name, expected) in self.document.attrs(id).unwrap_or(&[]) {
            if !name.starts_with("data-") || name.starts_with("data-test") {
                continue;
            }
            let actual = self.value(id, name);
            let ok = match &actual {
                Value::Number(actual) => expected
                    .trim()
                    .parse::<f64>()
                    .is_ok_and(|expected| (actual - expected).abs() < 1.0),
                Value::Keyword(actual) => actual == expected,
            };
            if !ok {
                failures.push(format!(
                    "{} {name}: {actual} where {expected} was expected",
                    describe(self.document, id)
                ));
            }
        }
    }
}

enum Value {
    Number(f64),
    Keyword(&'static str),
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Number(n) => write!(f, "{n}"),
            Value::Keyword(k) => f.write_str(k),
        }
    }
}

/// `display`'s keyword for a computed value.
fn display_name(display: Display) -> &'static str {
    match display {
        Display::Block => "block",
        Display::Inline => "inline",
        Display::InlineBlock => "inline-block",
        Display::None => "none",
        Display::Table => "table",
        Display::InlineTable => "inline-table",
        Display::TableRowGroup => "table-row-group",
        Display::TableHeaderGroup => "table-header-group",
        Display::TableFooterGroup => "table-footer-group",
        Display::TableRow => "table-row",
        Display::TableColumnGroup => "table-column-group",
        Display::TableColumn => "table-column",
        Display::TableCell => "table-cell",
        Display::TableCaption => "table-caption",
        Display::Flex => "flex",
        Display::InlineFlex => "inline-flex",
        Display::Grid => "grid",
        Display::InlineGrid => "inline-grid",
        Display::ListItem => "list-item",
        Display::InlineListItem => "inline list-item",
        Display::Contents => "contents",
        Display::Ruby => "ruby",
        Display::BlockRuby => "block ruby",
        Display::RubyBase => "ruby-base",
        Display::RubyText => "ruby-text",
        Display::RubyBaseContainer => "ruby-base-container",
        Display::RubyTextContainer => "ruby-text-container",
        Display::Math => "math",
        Display::BlockMath => "block math",
    }
}

/// An element as a failure names it: its tag, id and classes.
fn describe(document: &Document, id: NodeId) -> String {
    let mut out = format!("<{}", document.tag(id).unwrap_or("?"));
    for attribute in ["id", "class"] {
        if let Some(value) = document.attr(id, attribute) {
            let _ = write!(out, " {attribute}=\"{value}\"");
        }
    }
    out.push('>');
    out
}

fn run_check_layout(
    server: &TestServer,
    path: &str,
    selectors: &[String],
    (width, height): (u32, u32),
) -> Outcome {
    let mut engine = match load(server, path) {
        Ok(engine) => engine,
        Err(error) => return Outcome::fail(error),
    };
    // A frame first: it sets the viewport the layout is for.
    engine.frame(width, height);
    let boxes = boxes(engine.layout(width as f32));
    engine.styles();
    let document = engine.document().clone();
    let styles = engine.styles().clone();
    let checker = Checker {
        document: &document,
        boxes,
        styles: &styles,
    };
    let mut failures = Vec::new();
    for selector in selectors {
        let Ok(list) = style::parse_selector_list(&css::tokenize(selector)) else {
            return Outcome::fail(format!("the selector {selector} does not parse"));
        };
        let found: Vec<NodeId> = document
            .subtree(document.root())
            .filter(|&n| {
                document.is_element(n) && style::matches_selector_list(&document, n, &list)
            })
            .collect();
        for node in found {
            if let Some(parent) = document.parent_element(node) {
                checker.check(parent, &mut failures);
            }
            for n in document.subtree(node) {
                if document.is_element(n) {
                    checker.check(n, &mut failures);
                }
            }
        }
    }
    if failures.is_empty() {
        Outcome::pass()
    } else {
        Outcome::fail(failures.join("; "))
    }
}

fn run_crashtest(server: &TestServer, path: &str) -> Outcome {
    let ran = load_waking(server, path, LOAD).and_then(|mut loaded| {
        wait_for(&mut loaded, path, "test-wait")?;
        loaded.engine.frame(WIDTH, HEIGHT);
        Ok(())
    });
    match ran {
        Ok(()) => Outcome::pass(),
        Err(error) => Outcome::fail(error),
    }
}

/// Runs one test, a panic being a failure; a testharness test from
/// `harness`, the server that serves the harness.
/// The known stale pages' counts, `wpt/stale.txt`'s.
#[cfg(feature = "style-crosscheck")]
fn stale_counts() -> BTreeMap<String, u64> {
    let text = fs::read_to_string(root().join("stale.txt")).expect("wpt/stale.txt");
    text.lines()
        .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
        .map(|line| {
            let mut fields = line.split('\t');
            let path = fields.next().expect("a page").to_owned();
            let count = fields
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or_else(|| panic!("wpt/stale.txt: no count for {path}"));
            (path, count)
        })
        .collect()
}

/// What the stale pages `found` say against the counts `known`, of the
/// pages `ran`: a page more stale than known, or not known, fails; one
/// known and less stale, or run and not stale at all, asks for its
/// number lowered.
fn stale_unexpected(
    found: &BTreeMap<String, u64>,
    known: &BTreeMap<String, u64>,
    ran: &[&str],
) -> Vec<String> {
    let mut out = Vec::new();
    for (path, &count) in found {
        match known.get(path) {
            None => out.push(format!(
                "STALE {path}: {count} element(s) restyled otherwise than a whole cascade styles them"
            )),
            Some(&was) if count > was => out.push(format!(
                "STALE {path}: {count} element(s) restyled stale, {was} known"
            )),
            Some(&was) if count < was => out.push(format!(
                "STALE {path}: {count} element(s) restyled stale, fewer than {was}: lower its number in wpt/stale.txt"
            )),
            Some(_) => {}
        }
    }
    for &path in ran {
        if let Some(&was) = known.get(path)
            && !found.contains_key(path)
        {
            out.push(format!(
                "STALE {path}: none restyled stale, {was} known: take it out of wpt/stale.txt"
            ));
        }
    }
    out
}

#[test]
fn a_stale_page_fails_unless_known_and_a_known_one_less_stale_asks_its_number_lowered() {
    let map = |pairs: &[(&str, u64)]| -> BTreeMap<String, u64> {
        pairs.iter().map(|(p, n)| ((*p).to_owned(), *n)).collect()
    };
    let known = map(&[("k.html", 4)]);
    let ran = ["k.html", "n.html"];
    // As known: nothing said.
    assert!(stale_unexpected(&map(&[("k.html", 4)]), &known, &ran).is_empty());
    // One more on a known page, or any on another: failures.
    assert_eq!(
        stale_unexpected(&map(&[("k.html", 5)]), &known, &ran).len(),
        1
    );
    assert_eq!(
        stale_unexpected(&map(&[("k.html", 4), ("n.html", 1)]), &known, &ran).len(),
        1
    );
    // Fewer, or none: the number to lower.
    assert!(stale_unexpected(&map(&[("k.html", 3)]), &known, &ran)[0].contains("lower"));
    assert!(stale_unexpected(&map(&[]), &known, &ran)[0].contains("take it out"));
    // A known page not run says nothing.
    assert!(stale_unexpected(&map(&[]), &known, &["n.html"]).is_empty());
}

/// The pages the style crosscheck found restyled stale, with how many
/// elements (the `style-crosscheck` feature).
#[cfg(feature = "style-crosscheck")]
static STALE: std::sync::Mutex<Vec<(String, u64)>> = std::sync::Mutex::new(Vec::new());

fn run(server: &TestServer, harness: &TestServer, test: &Test) -> Outcome {
    let ran = panic::catch_unwind(AssertUnwindSafe(|| match test {
        Test::Reftest { path, refs, fuzzy } => run_reftest(server, path, refs, fuzzy),
        Test::CheckLayout {
            path,
            selectors,
            size,
        } => run_check_layout(server, path, selectors, *size),
        Test::Crashtest { path } => run_crashtest(server, path),
        Test::Testharness { path, long } => run_testharness(harness, path, *long),
    }));
    ran.unwrap_or_else(|payload| {
        let message = payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        Outcome::fail(format!("panicked: {message}"))
    })
}

fn write_png(path: &Path, rgb: &[u8]) {
    let file = File::create(path).expect("the output directory is writable");
    let mut encoder = png::Encoder::new(file, WIDTH, HEIGHT);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut w| w.write_image_data(rgb))
        .expect("the image is written");
}

/// The differing pixels in red over the reference, dimmed.
fn difference_image(test: &[u8], reference: &[u8]) -> Vec<u8> {
    test.chunks(3)
        .zip(reference.chunks(3))
        .flat_map(|(t, r)| {
            if t == r {
                [r[0] / 2 + 0x40, r[1] / 2 + 0x40, r[2] / 2 + 0x40]
            } else {
                [0xff, 0x00, 0x00]
            }
        })
        .collect()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `s` in printable ASCII, as `expectations.txt` writes a subtest's
/// name: any other character as `\u{HEX}`.
fn ascii(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if (' '..='~').contains(&c) {
            out.push(c);
        } else {
            out.push_str(&format!("\\u{{{:X}}}", u32::from(c)));
        }
    }
    out
}

/// Writes `target/wpt/results.tsv`: a line for each test, and for each
/// subtest of a testharness test, its status, path, name (empty for the
/// test) and message, tab-separated and in ASCII: what the expectations
/// are written from.
fn write_results(results: &[(Test, Outcome)]) {
    let mut out = String::new();
    for (test, outcome) in results {
        let path = test.path();
        match &outcome.harness {
            Some(harness) => {
                let status = status_name(&HARNESS_STATUSES, harness.status);
                let message = ascii(&harness.message);
                out.push_str(&format!("{status}\t{path}\t\t{message}\n"));
                for (name, status, message) in &harness.tests {
                    let status = status_name(&SUBTEST_STATUSES, *status);
                    out.push_str(&format!(
                        "{status}\t{path}\t{}\t{}\n",
                        ascii(name),
                        ascii(message)
                    ));
                }
            }
            None => {
                let status = if outcome.passed { "PASS" } else { "FAIL" };
                let message = ascii(&outcome.message);
                out.push_str(&format!("{status}\t{path}\t\t{message}\n"));
            }
        }
    }
    let _ = fs::write(out_dir().join("results.tsv"), out);
}

/// Writes `target/wpt/report.html` and a failing reftest's images.
fn report(results: &[(Test, Outcome)], expected: &BTreeMap<String, String>) {
    let out = out_dir();
    let _ = fs::remove_dir_all(&out);
    fs::create_dir_all(&out).expect("the output directory is created");
    let passed = results.iter().filter(|(_, o)| o.passed).count();
    let mut html = format!(
        "<!doctype html><meta charset=utf-8><title>web-platform-tests</title>\
         <style>body{{font:14px sans-serif;margin:2em}}td{{padding:2px 8px;vertical-align:top}}\
         .pass{{color:#070}}.fail{{color:#b00}}.expected{{color:#a60}}\
         img{{width:400px;border:1px solid #ccc}}</style>\
         <h1>web-platform-tests</h1><p>{passed} of {} passed.</p><table>",
        results.len()
    );
    for (i, (test, outcome)) in results.iter().enumerate() {
        let path = test.path();
        let (class, word) = match (outcome.passed, expected.get(path)) {
            (true, None) => ("pass", "PASS".to_string()),
            (true, Some(_)) => ("fail", "UNEXPECTED PASS".to_string()),
            (false, Some(reason)) => ("expected", format!("FAIL (expected: {})", escape(reason))),
            (false, None) => ("fail", "FAIL".to_string()),
        };
        let _ = write!(
            html,
            "<tr><td class={class}>{word}</td><td>{}</td><td>{}<br>{}",
            test.kind(),
            escape(path),
            escape(&outcome.message)
        );
        if let Some(harness) = &outcome.harness {
            for (name, status, message) in &harness.tests {
                if *status == 0 {
                    continue;
                }
                let named = expected.contains_key(&format!("{path}\t{name}"));
                let _ = write!(
                    html,
                    "<br><span class={}>{}</span> {}: {}",
                    if named { "expected" } else { "fail" },
                    status_name(&SUBTEST_STATUSES, *status),
                    escape(name),
                    escape(message)
                );
            }
        }
        if let Some((rendered, reference, name)) = &outcome.images {
            let stem = format!("{i:04}");
            write_png(&out.join(format!("{stem}-test.png")), rendered);
            write_png(&out.join(format!("{stem}-ref.png")), reference);
            write_png(
                &out.join(format!("{stem}-diff.png")),
                &difference_image(rendered, reference),
            );
            let _ = write!(
                html,
                "<br><img src={stem}-test.png title=test> <img src={stem}-ref.png title=\"{}\"> \
                 <img src={stem}-diff.png title=difference>",
                escape(name)
            );
        }
        html.push_str("</td></tr>");
    }
    html.push_str("</table>");
    fs::write(out.join("report.html"), html).expect("the report is written");
    // Each testharness test that failed, and each subtest, a line each
    // with tabs between, for keeping expectations.txt: the path, the
    // subtest's name (none for the whole test), the status and the
    // message.
    let mut failures = String::new();
    for (test, outcome) in results {
        if !matches!(test, Test::Testharness { .. }) || outcome.passed {
            continue;
        }
        let path = test.path();
        match &outcome.harness {
            Some(harness) if harness.status == 0 => {
                for (name, status, message) in &harness.tests {
                    if *status != 0 {
                        let status = status_name(&SUBTEST_STATUSES, *status);
                        let _ = writeln!(failures, "{path}\t{name}\t{status}\t{message}");
                    }
                }
            }
            _ => {
                let _ = writeln!(failures, "{path}\t\tFAIL\t{}", outcome.message);
            }
        }
    }
    fs::write(out.join("testharness.txt"), failures).expect("the failures are written");
}

#[test]
fn the_web_platform_tests_subset_runs_as_expected() {
    // WebGL's tests want an adapter: where there is none (CI's Windows
    // runners) they are left out, as the engine's GPU tests say so.
    let gpu = engine::gpu::adapter_here();
    if !gpu {
        eprintln!("no adapter here: webgl/ is not run");
    }
    let tests: Vec<Test> = manifest()
        .into_iter()
        .filter(|t| gpu || !t.path().starts_with("webgl/"))
        .collect();
    let expected = expectations();
    for key in expected.keys() {
        let path = key.split('\t').next().unwrap_or(key);
        assert!(
            tests.iter().any(|t| t.path() == path),
            "expectations.txt names {path}, which is not in the manifest"
        );
    }
    // WPT_ONLY, path prefixes separated by commas, runs only the tests
    // under them, held to their expectations as in a whole run.
    // A filter that selects no page fails, so that a typo (prefixes
    // separated by spaces, 2026-12-06) never passes as a run; `none`, a
    // quick gate's way of running no page, alone selects none.
    let tests: Vec<Test> = match std::env::var("WPT_ONLY") {
        Ok(only) => {
            let chosen: Vec<Test> = tests
                .into_iter()
                .filter(|t| {
                    only.split(',')
                        .any(|prefix| t.path().starts_with(prefix.trim()))
                })
                .collect();
            assert!(
                !chosen.is_empty() || only.trim() == "none",
                "WPT_ONLY={only:?} selects no page: prefixes are separated by commas"
            );
            chosen
        }
        Err(_) => tests,
    };
    // The pages not run, each said, never silently.
    let (not_run, tests): (Vec<Test>, Vec<Test>) = tests.into_iter().partition(|t| {
        expected
            .get(t.path())
            .is_some_and(|reason| reason.starts_with(NOT_RUN))
    });
    for test in &not_run {
        eprintln!(
            "web-platform-tests: not run: {}: {}",
            test.path(),
            expected[test.path()]
        );
    }
    // Those that leave work running, last.
    let (last, mut tests): (Vec<Test>, Vec<Test>) = tests
        .into_iter()
        .partition(|t| LEAVES_WORK.contains(&t.path()));
    tests.extend(last);
    let server = Arc::new(serve(root(), false));
    let harness = Arc::new(serve(root(), true));
    // A second port of the same, a distinct origin, and the same over
    // TLS, for the templates' `{{ports[http][1]}}` and `{{ports[https][0]}}`.
    let second = serve(root(), true);
    let secure = serve_tls(root());
    let _ = PORTS.set(Ports {
        http: vec![harness.port(), second.port()],
        https: vec![secure.port()],
    });
    // As many pages at once as the machine has threads, or as
    // `QUIET_JOBS` allows where it is set (the quiet machine's worker
    // count, 2026-12-07: a gate's sixteen at once pegged the machine).
    let threads = std::env::var("QUIET_JOBS")
        .ok()
        .and_then(|jobs| jobs.parse::<usize>().ok())
        .filter(|&jobs| jobs > 0)
        .unwrap_or_else(|| thread::available_parallelism().map_or(1, |n| n.get()))
        .min(tests.len().max(1));
    let limit = GIVE_UP * timeout_multiplier();
    let outcomes = run_all(
        tests.clone(),
        threads,
        limit,
        move |test| {
            // Each page on its thread: the style crosscheck's count of
            // elements restyled otherwise than a whole cascade, its own.
            #[cfg(feature = "style-crosscheck")]
            style::crosscheck_take_differed();
            let outcome = run(&server, &harness, test);
            #[cfg(feature = "style-crosscheck")]
            {
                let differed = style::crosscheck_take_differed();
                if differed > 0 {
                    STALE
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push((test.path().to_owned(), differed));
                }
            }
            outcome
        },
        move |_| Outcome::fail(format!("TIMEOUT: still running after {limit:?}; given up")),
    );
    let results: Vec<(Test, Outcome)> = tests.into_iter().zip(outcomes).collect();
    report(&results, &expected);
    write_results(&results);
    let mut unexpected = Vec::new();
    let mut subtests = (0, 0);
    for (test, outcome) in &results {
        if let Some(harness) = &outcome.harness {
            subtests.0 += harness.tests.len();
            subtests.1 += harness.tests.iter().filter(|(_, s, _)| *s == 0).count();
            unexpected.extend(harness_unexpected(test.path(), harness, &expected));
            continue;
        }
        match (outcome.passed, expected.contains_key(test.path())) {
            (false, false) => unexpected.push(format!("FAIL {}: {}", test.path(), outcome.message)),
            (true, true) if !either(&expected, test.path()) => unexpected.push(format!(
                "PASS {}: it passes, so expectations.txt must no longer name it",
                test.path()
            )),
            _ => {}
        }
    }
    // A page the crosscheck found restyled stale fails unless
    // `wpt/stale.txt` names it with as many elements: a known gap, its
    // reason there; more fails, fewer asks for the number lowered
    // (2026-12-09).
    #[cfg(feature = "style-crosscheck")]
    {
        let known = stale_counts();
        let found: BTreeMap<String, u64> = STALE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .cloned()
            .collect();
        let ran: Vec<&str> = results.iter().map(|(test, _)| test.path()).collect();
        unexpected.extend(stale_unexpected(&found, &known, &ran));
    }
    let passed = results.iter().filter(|(_, o)| o.passed).count();
    eprintln!(
        "web-platform-tests: {passed} of {} passed ({} of {} testharness subtests), \
         {} expected to fail, {} not run; report in {}",
        results.len(),
        subtests.1,
        subtests.0,
        expected.len() - not_run.len(),
        not_run.len(),
        out_dir().join("report.html").display()
    );
    assert!(
        unexpected.is_empty(),
        "{} unexpected results:\n{}",
        unexpected.len(),
        unexpected.join("\n")
    );
}

/// Whether the test or subtest `key` may pass as well as fail: its reason
/// says `either:`, its outcome depending on the machine's timing.
fn either(expected: &BTreeMap<String, String>, key: &str) -> bool {
    expected
        .get(key)
        .is_some_and(|reason| reason.starts_with("either:"))
}

/// What is unexpected of the testharness test at `path` whose harness
/// wrote `harness`: a harness that did not finish, unless the test is
/// named whole; one that did, if it is, unless its reason says
/// `either:`; each subtest that failed and is not named, or passed and
/// is; and each subtest named that did not run.
fn harness_unexpected(
    path: &str,
    harness: &Harness,
    expected: &BTreeMap<String, String>,
) -> Vec<String> {
    let whole = expected.contains_key(path);
    if harness.status != 0 {
        return match whole {
            true => Vec::new(),
            false => vec![format!(
                "{} {path}: {}",
                status_name(&HARNESS_STATUSES, harness.status),
                harness.message
            )],
        };
    }
    let mut unexpected = Vec::new();
    if whole && !either(expected, path) {
        unexpected.push(format!(
            "PASS {path}: its harness finished, so expectations.txt must name its failing \
             subtests rather than the test"
        ));
    }
    for (name, status, message) in &harness.tests {
        match (
            *status == 0,
            expected.contains_key(&format!("{path}\t{name}")),
        ) {
            (false, false) => unexpected.push(format!(
                "{} {path}\t{name}: {message}",
                status_name(&SUBTEST_STATUSES, *status)
            )),
            (true, true) if !either(expected, &format!("{path}\t{name}")) => {
                unexpected.push(format!(
                    "PASS {path}\t{name}: it passes, so expectations.txt must no longer name it"
                ));
            }
            _ => {}
        }
    }
    let prefix = format!("{path}\t");
    for key in expected.keys().filter(|key| key.starts_with(&prefix)) {
        if !harness
            .tests
            .iter()
            .any(|(name, ..)| key[prefix.len()..] == *name)
        {
            unexpected.push(format!(
                "GONE {key}: expectations.txt names a subtest that did not run"
            ));
        }
    }
    unexpected
}

/// The viewport's size an acceptance layout asks for with its
/// `<meta name="reference-size" content="WxH">` (M20), as
/// `examples/layouts.rs` captures it, else 800 by 600.
fn size_of(source: &str) -> (u32, u32) {
    let needle = "<meta name=\"reference-size\" content=\"";
    let Some(at) = source.find(needle) else {
        return (WIDTH, HEIGHT);
    };
    let size = source[at + needle.len()..].split('"').next().unwrap_or("");
    size.split_once('x')
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .unwrap_or_else(|| panic!("the page's size {size:?} is not WxH"))
}

#[test]
fn the_acceptance_layouts_lay_out_as_the_reference_browser_lays_them_out() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/layouts");
    let mut pages: Vec<String> = fs::read_dir(&dir)
        .expect("the layouts are there")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|name| name.ends_with(".html"))
        .collect();
    pages.sort();
    assert_eq!(
        pages.len(),
        20,
        "M17's navigation bar, card grid, holy grail, media objects and application shell, \
         M18's grid garden, dashboard, photo gallery, form grid, page of named areas and calendar, \
         M19's carousel, rotated panels, modal and fixed header in a transform, \
         M20's responsive page at three widths, M26's form controls and the fieldsets"
    );
    let server = serve(dir.clone(), false);
    let mut failures = Vec::new();
    for page in &pages {
        // A page without its expectations would pass on nothing.
        let source = fs::read_to_string(dir.join(page)).expect("the page reads");
        assert!(
            source.matches("data-expected-width").count() >= 10,
            "{page} has not been captured"
        );
        let test = Test::CheckLayout {
            path: page.clone(),
            selectors: vec!["body".to_string()],
            size: size_of(&source),
        };
        let outcome = run(&server, &server, &test);
        if !outcome.passed {
            failures.push(format!("{page}: {}", outcome.message.replace("; ", "\n  ")));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
