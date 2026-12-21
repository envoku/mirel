//! The site sweep's capture (`--sweep-site`, the scoreboard) against
//! three pages of a local server, with no network: one that loads, one
//! whose renderers crash as they start, and one whose script waits on a
//! synchronous request the server holds past the sweep's patience.

#![forbid(unsafe_code)]
// The one-process build has no sweep: its renderers are what it captures.
#![cfg(not(feature = "single-process"))]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use devtools::Json;
use net::test_server::{Reply, TestServer};

const BROWSER: &str = env!("CARGO_BIN_EXE_mirel-browser");

fn server() -> TestServer {
    TestServer::plain(|request| match request.target.as_str() {
        "/ok.html" => Reply::ok(
            "text/html",
            b"<!DOCTYPE html><title>ok</title><style>body { background: #0a8; height: 5000px }\
              </style><p>A page that loads.</p><script>\
              onscroll = () => { onscroll = null; setTimeout(() => notOnScroll()); };\
              notInThisEngine();</script>",
        ),
        "/hang.html" => Reply::ok(
            "text/html",
            b"<!DOCTYPE html><p>Waiting</p><script>\
              var request = new XMLHttpRequest(); request.open('GET', '/slow', false);\
              request.send();</script>",
        ),
        "/slow" => {
            // Longer than the sweep waits for an answer from the renderer.
            std::thread::sleep(Duration::from_secs(25));
            Reply::ok("text/plain", b"late")
        }
        _ => Reply::with_fields(404, &[("Content-Type", "text/plain")], b"no"),
    })
}

/// The sweep's record of `path`, captured into a folder of the test's.
fn sweep(server: &TestServer, path: &str, crash: bool) -> (Json, PathBuf) {
    let out = std::env::temp_dir().join(format!(
        "mirel-sweep-{}-{}{}",
        std::process::id(),
        path.trim_start_matches('/').replace('.', "-"),
        if crash { "-crash" } else { "" }
    ));
    let _ = std::fs::remove_dir_all(&out);
    let mut command = Command::new(BROWSER);
    command
        .arg("--sweep-site")
        .arg(server.url(path).as_str())
        .arg("--sweep-out")
        .arg(&out);
    if crash {
        command.arg("--sweep-crash-renderers");
    }
    let ran = command.output().expect("the sweep ran");
    let text = std::fs::read_to_string(out.join("mirel.json"))
        .unwrap_or_else(|e| panic!("no record ({e}): {}", String::from_utf8_lossy(&ran.stderr)));
    (Json::parse(&text).expect("a record"), out)
}

fn field<'a>(record: &'a Json, name: &str) -> &'a Json {
    record.get(name).unwrap_or(&Json::Null)
}

fn png(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|bytes| bytes.starts_with(b"\x89PNG"))
}

#[test]
fn a_page_that_loads_is_captured_with_its_timings_counts_and_screenshots() {
    let server = server();
    let (record, out) = sweep(&server, "/ok.html", false);
    assert_eq!(field(&record, "outcome").as_str(), Some("ok"), "{record:?}");
    let timings = field(&record, "timings");
    for name in ["firstPaint", "load", "settled"] {
        assert!(
            field(timings, name).as_f64().is_some(),
            "{name}: {record:?}"
        );
    }
    // Settled once loaded, however early its layouts stopped.
    assert!(
        field(timings, "settled").as_f64() >= field(timings, "load").as_f64(),
        "{record:?}"
    );
    assert_eq!(
        field(&record, "finalUrl").as_str(),
        Some(server.url("/ok.html").as_str())
    );
    let missing = field(field(&record, "counters"), "missing");
    assert_eq!(
        field(missing, "notInThisEngine").as_u64(),
        Some(1),
        "{record:?}"
    );
    // Counted after the scroll too: the record has the page's last counts.
    assert_eq!(
        field(missing, "notOnScroll").as_u64(),
        Some(1),
        "{record:?}"
    );
    // Then left alone: a page with nothing running draws no frame and
    // runs no task in that time.
    let idle = field(&record, "idleCounters");
    let counters = field(&record, "counters");
    let delta = |name: &str| {
        field(idle, name).as_f64().unwrap_or(f64::NAN)
            - field(counters, name).as_f64().unwrap_or(f64::NAN)
    };
    assert_eq!(delta("frames"), 0.0, "{record:?}");
    let tasks = |of: &Json| {
        field(field(of, "tasks"), "timers")
            .as_f64()
            .unwrap_or(f64::NAN)
            + field(field(of, "tasks"), "animationFrames")
                .as_f64()
                .unwrap_or(f64::NAN)
    };
    assert_eq!(tasks(idle) - tasks(counters), 0.0, "{record:?}");
    let console = field(&record, "console").as_array().expect("entries");
    assert!(
        console
            .iter()
            .any(|e| field(e, "source").as_str() == Some("exception")),
        "{record:?}"
    );
    assert!(field(field(&record, "network"), "requests").as_u64() >= Some(1));
    let memory = field(&record, "memory");
    assert!(
        field(memory, "browserPeakWorkingSet").as_f64() > Some(0.0),
        "{record:?}"
    );
    assert!(png(&out.join("mirel-top.png")));
    assert!(png(&out.join("mirel-scrolled.png")));
    // The memory of all its processes, at the load and left alone.
    for when in ["load", "idle"] {
        let at = field(field(&record, "memoryTotal"), when);
        // The private bytes are unknown on macOS, as its `ps` says none.
        let private = field(at, "private").as_f64();
        assert!(
            private.map_or(cfg!(target_os = "macos"), |p| p > 0.0),
            "{record:?}"
        );
        assert!(field(at, "workingSet").as_f64() > Some(0.0), "{record:?}");
        assert!(field(at, "processes").as_f64() >= Some(2.0), "{record:?}");
    }
    // What the page's renderer holds by part, at the load and left
    // alone (`page.memory`): a script's heap and nodes at least.
    for when in ["load", "idle"] {
        let parts = field(field(&record, "memoryParts"), when);
        assert!(field(parts, "jsHeap").as_f64() > Some(0.0), "{record:?}");
        assert!(field(parts, "dom").as_f64() > Some(0.0), "{record:?}");
        assert!(
            field(parts, "framePixels").as_f64() > Some(0.0),
            "{record:?}"
        );
    }
    // Its renderers' loops left alone turn a few times a second, not
    // thousands (a wait that never waits).
    let most = field(field(&record, "loopTurns"), "most").as_f64();
    assert!(most.is_some_and(|most| most < 1000.0), "{record:?}");
    // The share of a core its processes used left alone: none on macOS,
    // whose processes' CPU times the shell does not read.
    let cpu = field(&record, "idleCpu");
    if !(cfg!(target_os = "macos") && matches!(cpu, Json::Null)) {
        assert!(field(cpu, "renderers").as_f64().is_some(), "{record:?}");
        assert!(field(cpu, "browser").as_f64().is_some(), "{record:?}");
    }
    // And the page's top once left alone, as the record lists.
    assert!(png(&out.join("mirel-idle.png")));
    let shots = field(&record, "screenshots").write();
    assert!(shots.contains("\"idle\""), "{shots}");
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn a_renderer_that_crashes_is_said_so() {
    let server = server();
    let (record, out) = sweep(&server, "/ok.html", true);
    assert_eq!(
        field(&record, "outcome").as_str(),
        Some("renderer crash"),
        "{record:?}"
    );
    // And why, as the tab said it: what a crash with no dump is known by.
    assert!(
        field(&record, "error")
            .as_str()
            .is_some_and(|why| why.contains("renderer stopped")),
        "{record:?}"
    );
    assert!(!out.join("mirel-top.png").exists());
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn a_renderer_that_answers_nothing_has_hung() {
    let server = server();
    let (record, out) = sweep(&server, "/hang.html", false);
    assert_eq!(
        field(&record, "outcome").as_str(),
        Some("hang"),
        "{record:?}"
    );
    let _ = std::fs::remove_dir_all(&out);
}

/// The replay clock (2026-12-07): a page replayed from an archive sees
/// its time origin at the recording's start and the same `crypto`
/// values each replay, so that replays of one archive agree.
#[cfg(feature = "replay")]
#[test]
fn a_replay_starts_its_clock_at_the_recording_and_seeds_crypto() {
    let server = TestServer::plain(|_| {
        Reply::ok(
            "text/html",
            b"<!DOCTYPE html><script>\
              var r = crypto.getRandomValues(new Uint32Array(2));\
              console.log('origin ' + Math.round(performance.timeOrigin) + ' rand ' + r[0] + ' '\
              + r[1] + ' uuid ' + crypto.randomUUID() + ' math ' + Math.random()\
              + ' date ' + (Date.now() - performance.timeOrigin < 5000));</script>",
        )
    });
    let archive = std::env::temp_dir().join(format!("mirel-replay-clock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&archive);
    let said = |mode: &str, run: &str| {
        let out =
            std::env::temp_dir().join(format!("mirel-replay-clock-{}-{run}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out);
        Command::new(BROWSER)
            .env(
                "MIREL_NET_ARCHIVE",
                format!("{mode}:{}", archive.to_string_lossy()),
            )
            .args(["--temporary-profile", "--sweep-window", "4", "--sweep-site"])
            .arg(server.url("/").as_str())
            .arg("--sweep-out")
            .arg(&out)
            .output()
            .expect("the sweep ran");
        let text = std::fs::read_to_string(out.join("mirel.json")).expect("a record");
        let record = Json::parse(&text).expect("a record");
        let line = record
            .get("console")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .find_map(|entry| {
                let text = entry.get("text")?.as_str()?;
                text.starts_with("origin ").then(|| text.to_owned())
            })
            .expect("the page said its clock");
        let _ = std::fs::remove_dir_all(&out);
        line
    };
    let live = said("record", "live");
    let start = std::fs::read_to_string(archive.join("meta.tsv")).expect("the start kept");
    let start: f64 = start
        .trim()
        .strip_prefix("start_ms\t")
        .and_then(|ms| ms.parse().ok())
        .expect("start_ms");
    let first = said("replay", "first");
    let second = said("replay", "second");
    // Past the origin, which runs in real time from the start and so
    // differs by the milliseconds a run takes to begin, the replays agree.
    let values = |line: &str| {
        line.split_whitespace()
            .skip(2)
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert_eq!(values(&first), values(&second), "replays agree");
    assert_ne!(
        values(&first),
        values(&live),
        "a replay's values are its own"
    );
    let origin: f64 = first
        .split_whitespace()
        .nth(1)
        .and_then(|ms| ms.parse().ok())
        .expect("the origin");
    // `Date` runs from the same start, and `Math.random` is the seed's.
    assert!(first.ends_with(" date true"), "{first}");
    // The origin is the recording's start and the real time since the
    // replay began, which is short.
    assert!(
        (0.0..2_000.0).contains(&(origin - start)),
        "{origin} against {start}"
    );
    let _ = std::fs::remove_dir_all(&archive);
}
