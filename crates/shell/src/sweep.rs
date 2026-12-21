//! The site sweep's capture of one site (the scoreboard, 2026-11-13):
//! `mirel-browser --sweep-site <URL> --sweep-out <dir>` loads the site
//! as the browser does, in a tab of renderer processes, sandboxed, on
//! the network, with no window and a context of its own that keeps
//! nothing, and writes what it saw to `<dir>`: `mirel.json`, and the
//! page at rest and three screens down as `mirel-top.png` and
//! `mirel-scrolled.png`, and at its top again once left alone as
//! `mirel-idle.png`. `tools/sweep/sweep.mjs` runs it beside the
//! reference browser.
//!
//! Every permission a page asks for is denied and every dialog
//! cancelled; nothing is typed and no link is followed. A site has
//! [`CAP`] in all; it has settled when no layout has run for
//! [`SETTLE`], or, given `--sweep-window <seconds>`, at that time from
//! the navigation, loaded; its renderer has hung when it has answered
//! nothing for [`HUNG`], a renderer's thread being what answers.

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use devtools::Json;
use engine::service::RemoteTab;
use engine::{ConsoleLevel, ConsoleSource, FrameTime, LoadError, LoadState, Url, View};

use crate::platform;

/// The viewport the sweep loads at, the reference browser's alike.
pub(crate) const SIZE: (u32, u32) = (1280, 800);
/// A site's time in all.
pub(crate) const CAP: Duration = Duration::from_secs(30);
/// No layout for this long: the page has settled.
pub(crate) const SETTLE: Duration = Duration::from_secs(2);
/// Nothing answered for this long: the renderer has hung.
pub(crate) const HUNG: Duration = Duration::from_secs(10);
/// How far the second screenshot is, in screens.
const SCREENS_DOWN: f32 = 3.0;

/// How long a page is left alone, no input, once scrolled, for what it
/// still does then (`idleCounters`).
const IDLE: Duration = Duration::from_secs(10);

/// How long no layout must have run for the page to be steady, and the
/// longest the sweep waits for it, before its steady window (the lead's
/// ruling, 2026-11-26: the target is judged on a page once steady, not
/// on the tail of its load).
const STEADY_QUIET: Duration = Duration::from_secs(5);
const STEADY_WAIT: Duration = Duration::from_secs(20);
/// The most console entries kept, and characters of each.
const MAX_ENTRIES: usize = 500;
const MAX_TEXT: usize = 300;

/// What the command line asked of the sweep.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Asked {
    pub(crate) url: Url,
    pub(crate) out: PathBuf,
    /// The self-test's: renderers that crash as they start.
    pub(crate) crash_renderers: bool,
    /// `--sweep-window`: the page taken as settled this long after the
    /// navigation, once loaded, whatever its layouts, so that a replayed
    /// run's counts cover the same time each run (2026-12-06: Verge's
    /// "settled", two seconds with no layout, came at its load in some
    /// runs and seven seconds later in others, its style time 0.05 s or
    /// 7.5 s).
    pub(crate) window: Option<Duration>,
}

/// `--sweep-site <URL> --sweep-out <dir> [--sweep-crash-renderers]
/// [--sweep-window <seconds>]`, or `None` when the command line is not
/// the sweep's. The window is more than none and less than [`CAP`].
pub(crate) fn asked(args: &[String]) -> Option<Result<Asked, String>> {
    let at = args.iter().position(|a| a == "--sweep-site")?;
    let url = match args.get(at + 1).map(|u| Url::parse(u)) {
        Some(Ok(url)) => url,
        _ => return Some(Err("--sweep-site takes a URL".to_owned())),
    };
    let out = match args.iter().position(|a| a == "--sweep-out") {
        Some(o) => match args.get(o + 1) {
            Some(dir) => PathBuf::from(dir),
            None => return Some(Err("--sweep-out takes a folder".to_owned())),
        },
        None => return Some(Err("--sweep-site needs --sweep-out <folder>".to_owned())),
    };
    if crate::rooted_without_drive(out.to_str().unwrap_or("")) {
        return Some(Err(crate::no_drive("--sweep-out", &out.to_string_lossy())));
    }
    let crash_renderers = args.iter().any(|a| a == "--sweep-crash-renderers");
    let window = match args.iter().position(|a| a == "--sweep-window") {
        Some(w) => match args.get(w + 1).and_then(|s| s.parse::<f64>().ok()) {
            Some(secs) if secs > 0.0 && secs < CAP.as_secs_f64() => {
                Some(Duration::from_secs_f64(secs))
            }
            _ => {
                return Some(Err(format!(
                    "--sweep-window takes seconds, more than 0 and less than {}",
                    CAP.as_secs()
                )));
            }
        },
        None => None,
    };
    Some(Ok(Asked {
        url,
        out,
        crash_renderers,
        window,
    }))
}

/// What became of the site.
#[derive(Debug, Clone, PartialEq)]
enum Outcome {
    Ok,
    /// The renderer stopped: why, as the tab said it, and its dump's
    /// path when it left one.
    Crash(Option<String>, Option<String>),
    Hang,
    LoadError(String),
}

/// Loads `asked.url` and writes what came of it; the process's exit
/// code.
pub(crate) fn run(asked: &Asked) -> i32 {
    // The build the run is of, which the sweep's tools check against the
    // one they built (2026-12-10: an A/B had run a binary left over from
    // a build that failed). `MIREL_BUILD_ID` is set as it is built.
    eprintln!(
        "mirel build {}",
        option_env!("MIREL_BUILD_ID").unwrap_or("unmarked")
    );
    match capture(asked) {
        Ok(()) => 0,
        Err(why) => {
            eprintln!("mirel-browser: the sweep: {why}");
            let record = Json::object([
                ("outcome", Json::from("harness error")),
                ("error", Json::from(why)),
            ]);
            let _ = std::fs::create_dir_all(&asked.out);
            let _ = std::fs::write(asked.out.join("mirel.json"), record.write());
            1
        }
    }
}

fn capture(asked: &Asked) -> Result<(), String> {
    std::fs::create_dir_all(&asked.out).map_err(|e| format!("no folder: {e}"))?;
    let crashes = asked.out.join("crashes");
    let mut launcher = platform::ProcessLauncher::new()
        .map_err(|e| format!("no renderer can be started: {e}"))?
        .with_crashes(Some(crashes.clone()));
    // Its renderers time their phases, for `timesMs`; others never do.
    let mut arguments = Vec::new();
    if asked.crash_renderers {
        arguments.extend(["--crash-now".into(), "panic".into()]);
    }
    arguments.push("--sweep-phases".into());
    launcher = launcher.with_arguments(arguments);
    text::FontCollection::scan_system();
    let fonts = text::FontCollection::system().map_err(|e| format!("no fonts: {e}"))?;
    // A context of its own, which keeps nothing: no profile is read or
    // written, and the browser's own folder is not touched.
    let context = engine::Context::new();
    let mut tab = RemoteTab::in_context(Arc::new(launcher), fonts, &context);
    let (wake, woken) = mpsc::channel();
    tab.set_waker(Arc::new(move || {
        let _ = wake.send(());
    }));
    let began = Instant::now();
    tab.set_clock(Arc::new(move || began.elapsed()));
    tab.set_scripting(true);
    tab.set_scale_factor(1.0);
    tab.set_viewport(SIZE.0, SIZE.1);
    // The raster's size, which the renderers draw at, is told by a frame.
    tab.frame_at(SIZE.0, SIZE.1, FrameTime::at(Duration::ZERO));
    tab.navigate(asked.url.clone());

    let mut console = Vec::new();
    let mut first_paint = None;
    let mut load = None;
    let mut settled = None;
    let mut counters = Json::Null;
    let mut idle = Json::Null;
    let mut idle_cpu = Json::Null;
    let mut idle_pointer = Json::Null;
    let mut idle_cpu_pointer = Json::Null;
    let mut steady_from = Json::Null;
    let mut steady = Json::Null;
    let mut idle_cpu_steady = Json::Null;
    let mut steady_wait = Json::Null;
    let mut memory_idle = Json::Null;
    let mut parts_idle = Json::Null;
    let mut loop_turns = Json::Null;
    // The layouts the renderer last said it had run, and since when.
    let mut layouts: Option<(f64, Instant)> = None;
    // When a renderer last answered, or was first seen to run.
    let mut answered: Option<Instant> = None;
    let mut last_asked = began;
    let mut next_id = 1u64;
    let mut outcome = Outcome::Ok;
    let mut peaks = Peaks::default();
    while began.elapsed() < CAP {
        let _ = woken.recv_timeout(Duration::from_millis(50));
        step(&mut tab, began, &mut console);
        // The page's own frame, not the blank one the tab began with.
        let page = tab.url().is_some_and(|url| url.scheme() != "about");
        if first_paint.is_none() && page && tab.has_page_frame() {
            first_paint = Some(began.elapsed());
        }
        match tab.load_state() {
            LoadState::Loaded if load.is_none() => load = Some(began.elapsed()),
            LoadState::Failed(LoadError::Lost) => {
                let why = tab.take_notice();
                outcome = Outcome::Crash(why, stopped(&crashes));
                break;
            }
            LoadState::Failed(error) => {
                outcome = Outcome::LoadError(error.to_string());
                break;
            }
            _ => {}
        }
        peaks.sample(&tab);
        // The renderer's counts, asked for every quarter second: an
        // answer says its thread runs, and its layouts whether the page
        // has settled.
        for message in tab.take_inspected() {
            let Ok(answer) = Json::parse(&message) else {
                continue;
            };
            if let Some(result) = answer.get("result") {
                answered = Some(Instant::now());
                let count = result.get("layouts").and_then(Json::as_f64).unwrap_or(0.0);
                layouts = match layouts {
                    Some((last, since)) if last == count => Some((last, since)),
                    _ => Some((count, Instant::now())),
                };
                counters = result.clone();
            }
        }
        if tab.renderer_process().is_some() {
            answered.get_or_insert_with(Instant::now);
            if last_asked.elapsed() >= Duration::from_millis(250) {
                tab.inspect(format!("{{\"id\":{next_id},\"method\":\"page.sweep\"}}"));
                next_id += 1;
                last_asked = Instant::now();
            }
        }
        if answered.is_some_and(|at| at.elapsed() > HUNG) {
            outcome = Outcome::Hang;
            break;
        }
        if let Some(window) = asked.window {
            if let (Some(_), Some(load), Some(_)) = (first_paint, load, layouts)
                && began.elapsed() >= window
            {
                settled = Some(window.max(load));
                break;
            }
        } else if let (Some(_), Some(_), Some((_, since))) = (first_paint, load, layouts)
            && since.elapsed() >= SETTLE
        {
            // Settled once loaded: layouts that stopped before the load
            // (the counts of the view the tab showed before) settle it at
            // the load.
            let load = load.unwrap_or_default();
            settled = Some(since.duration_since(began).max(load));
            break;
        }
    }
    if outcome == Outcome::Ok && first_paint.is_none() {
        outcome = Outcome::Hang;
    }
    // The memory of all the tab's processes, at its load and, below,
    // once left alone.
    let memory_load = memory_total(&tab);
    // And what the page's renderer holds, by part (`page.memory`).
    let parts_load = ask(
        &mut tab,
        &woken,
        began,
        &mut console,
        (MEMORY_ASKED, "page.memory"),
    )
    .unwrap_or(Json::Null);
    let mut shots = Vec::new();
    if matches!(outcome, Outcome::Ok | Outcome::Hang) {
        shot(&mut tab, began, &asked.out.join("mirel-top.png"))?;
        shots.push("top");
    }
    if outcome == Outcome::Ok {
        tab.scroll_by(SCREENS_DOWN * SIZE.1 as f32);
        let until = Instant::now() + Duration::from_secs(6);
        while Instant::now() < until {
            let _ = woken.recv_timeout(Duration::from_millis(50));
            step(&mut tab, began, &mut console);
        }
        shot(&mut tab, began, &asked.out.join("mirel-scrolled.png"))?;
        shots.push("scrolled");
        // The counts again, of what the scroll's runs did too: the record
        // has the page's last.
        if let Some(result) = ask(
            &mut tab,
            &woken,
            began,
            &mut console,
            (next_id, "page.sweep"),
        ) {
            counters = result;
        }
        next_id += 1;
        // Then the page left alone, no input: what it still does, and
        // what wants its frames, the counts again after it, and the CPU
        // its processes used meanwhile.
        // A renderer is counted from when it is first seen: one a frame
        // brought meanwhile, or one the tab lists only now, would bring
        // the time of its whole life (the first baseline's weather, at
        // sixteen cores).
        let turns_before = ask_loop_turns(&mut tab, &woken, began, &mut console, 1);
        let idle_began = Instant::now();
        idle_cpu = left_alone(&mut tab, &woken, began, &mut console);
        memory_idle = memory_total(&tab);
        parts_idle = ask(
            &mut tab,
            &woken,
            began,
            &mut console,
            (MEMORY_ASKED + 1, "page.memory"),
        )
        .unwrap_or(Json::Null);
        let turns_after = ask_loop_turns(&mut tab, &woken, began, &mut console, 2);
        loop_turns = turn_rates(&turns_before, &turns_after, idle_began.elapsed());
        idle = ask(
            &mut tab,
            &woken,
            began,
            &mut console,
            (next_id, "page.sweep"),
        )
        .unwrap_or(Json::Null);
        next_id += 1;
        // Then the pointer resting over the page's middle, unmoved, for as
        // long again (the lead's ruling, 2026-11-26): what its hover
        // styles and pointer listeners cost a page left alone.
        tab.pointer_move(SIZE.0 as f32 / 2.0, SIZE.1 as f32 / 2.0);
        idle_cpu_pointer = left_alone(&mut tab, &woken, began, &mut console);
        idle_pointer = ask(
            &mut tab,
            &woken,
            began,
            &mut console,
            (next_id, "page.sweep"),
        )
        .unwrap_or(Json::Null);
        tab.pointer_leave();
        next_id += 1;
        // Then the page once steady: no layout for STEADY_QUIET, waited
        // on for STEADY_WAIT at most, then left alone IDLE more.
        let waited = Instant::now();
        let mut layouts: Option<f64> = None;
        let mut still = Instant::now();
        let mut quiet = false;
        while waited.elapsed() < STEADY_WAIT {
            let counts = ask(
                &mut tab,
                &woken,
                began,
                &mut console,
                (next_id, "page.sweep"),
            );
            next_id += 1;
            let now = counts
                .as_ref()
                .and_then(|counts| counts.get("layouts"))
                .and_then(Json::as_f64);
            if now != layouts {
                layouts = now;
                still = Instant::now();
            } else if still.elapsed() >= STEADY_QUIET {
                quiet = true;
                break;
            }
            let until = Instant::now() + Duration::from_millis(250);
            while Instant::now() < until {
                let _ = woken.recv_timeout(Duration::from_millis(50));
                step(&mut tab, began, &mut console);
            }
        }
        steady_wait = Json::object([
            ("waitedMs", Json::from(waited.elapsed().as_millis() as f64)),
            ("quiet", Json::from(quiet)),
            ("loaded", Json::from(load.is_some())),
        ]);
        steady_from = ask(
            &mut tab,
            &woken,
            began,
            &mut console,
            (next_id, "page.sweep"),
        )
        .unwrap_or(Json::Null);
        next_id += 1;
        idle_cpu_steady = left_alone(&mut tab, &woken, began, &mut console);
        steady = ask(
            &mut tab,
            &woken,
            began,
            &mut console,
            (next_id, "page.sweep"),
        )
        .unwrap_or(Json::Null);
        // And its top again: what the load's shot showed, once the page
        // has had its time (a site whose scripts fill it after the load
        // looked empty at it).
        tab.scroll_by(-SCREENS_DOWN * SIZE.1 as f32);
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until {
            let _ = woken.recv_timeout(Duration::from_millis(50));
            step(&mut tab, began, &mut console);
        }
        shot(&mut tab, began, &asked.out.join("mirel-idle.png"))?;
        shots.push("idle");
    }
    peaks.sample(&tab);
    let network = tab
        .network_log()
        .map_or(Json::Null, |log| log.sweep_summary());
    let (name, error, dump) = match &outcome {
        Outcome::Ok => ("ok", None, None),
        Outcome::Crash(why, dump) => ("renderer crash", why.clone(), dump.clone()),
        Outcome::Hang => ("hang", None, None),
        Outcome::LoadError(why) => ("load error", Some(why.clone()), None),
    };
    let millis =
        |at: Option<Duration>| at.map_or(Json::Null, |at| Json::from(at.as_millis() as f64));
    let record = Json::object([
        ("outcome", Json::from(name)),
        ("error", Json::from(error)),
        ("dump", Json::from(dump)),
        ("url", Json::from(asked.url.to_string())),
        // Where the site sent the tab, its redirects followed: the
        // reference browser may be sent elsewhere (another country's).
        ("finalUrl", Json::from(tab.url().map(Url::to_string))),
        (
            "timings",
            Json::object([
                ("firstPaint", millis(first_paint)),
                ("load", millis(load)),
                ("settled", millis(settled)),
            ]),
        ),
        ("console", Json::Array(console)),
        ("counters", counters),
        // The renderers the tab started over the whole run, and those
        // alive at its end: a site's churn of frames of other sites (a
        // removed frame's renderer goes after a grace period, 2026-11-19).
        (
            "renderers",
            Json::object([
                ("spawned", Json::from(tab.renderers_launched().0 as f64)),
                ("alive", Json::from(tab.renderers_launched().1 as f64)),
            ]),
        ),
        // The counts after [`IDLE`] more with no input: less `counters`,
        // what a page left alone does in that time.
        ("idleCounters", idle),
        ("idleSeconds", Json::from(IDLE.as_secs_f64())),
        // The share of a core the renderers, together, and the browser's
        // process used while the page was left alone.
        ("idleCpu", idle_cpu),
        // The counts after [`IDLE`] more with the pointer resting over the
        // page's middle (less `idleCounters`), and the CPU then.
        ("idlePointerCounters", idle_pointer),
        ("idleCpuPointer", idle_cpu_pointer),
        // The page once steady (no layout for 5 s, waited on 20 s at
        // most): the counts at its start and end, the CPU between, and
        // how long it took to go quiet, whether it did, and whether it
        // had loaded.
        ("steadyFromCounters", steady_from),
        ("steadyCounters", steady),
        ("idleCpuSteady", idle_cpu_steady),
        ("steadyWait", steady_wait),
        // The private bytes (commit) and working sets of the browser's
        // process and the tab's renderers, together, at the load and once
        // left alone.
        (
            "memoryTotal",
            Json::object([("load", memory_load), ("idle", memory_idle)]),
        ),
        // What the page's renderer holds by part, at the load and once
        // left alone: its scripts' heap, nodes, styles, layout, images,
        // layers, the display items and pixels kept of the last frame,
        // and the HTTP cache's bodies in memory.
        (
            "memoryParts",
            Json::object([("load", parts_load), ("idle", parts_idle)]),
        ),
        // Each renderer's loop turns a second while left alone, by its
        // number, and the most of them: a wait that never waits turns
        // thousands of times a second.
        ("loopTurns", loop_turns),
        ("network", network),
        ("memory", peaks.json()),
        (
            "screenshots",
            Json::Array(shots.into_iter().map(Json::from).collect()),
        ),
    ]);
    std::fs::write(asked.out.join("mirel.json"), record.write())
        .map_err(|e| format!("not written: {e}"))?;
    // The renderers end with the tab, and the context keeps nothing.
    drop(tab);
    Ok(())
}

/// The tab stepped for [`IDLE`] with no input: the share of a core its
/// processes used meanwhile. A renderer is counted from when it is first
/// seen: one a frame brought meanwhile, or one the tab lists only now,
/// would bring the time of its whole life.
fn left_alone(
    tab: &mut RemoteTab,
    woken: &mpsc::Receiver<()>,
    began: Instant,
    console: &mut Vec<Json>,
) -> Json {
    let mut first = cpu_times(tab);
    let from = Instant::now();
    let mut sampled = from;
    while from.elapsed() < IDLE {
        let _ = woken.recv_timeout(Duration::from_millis(50));
        step(tab, began, console);
        if sampled.elapsed() >= Duration::from_millis(500) {
            sampled = Instant::now();
            for (pid, at) in cpu_times(tab) {
                if !first.iter().any(|(p, _)| *p == pid) {
                    first.push((pid, at));
                }
            }
        }
    }
    idle_shares(&first, &cpu_times(tab), from.elapsed())
}

/// Takes what the renderers said, runs what is due, refuses what the
/// page asks for, draws a frame when one is wanted, and keeps the
/// console.
/// The ids `page.memory` is asked by, past any the counts' polling
/// reaches, and apart from the loop turns' ([`LOOP_ASK`]).
const MEMORY_ASKED: u64 = 1 << 41;

/// The renderer's answer to `method` (its counts, `page.sweep`, or what
/// it holds, `page.memory`), asked as request `id` and waited for two
/// seconds at most, the tab stepped meanwhile.
fn ask(
    tab: &mut RemoteTab,
    woken: &mpsc::Receiver<()>,
    began: Instant,
    console: &mut Vec<Json>,
    (id, method): (u64, &str),
) -> Option<Json> {
    tab.inspect(format!("{{\"id\":{id},\"method\":\"{method}\"}}"));
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until {
        let _ = woken.recv_timeout(Duration::from_millis(50));
        step(tab, began, console);
        for message in tab.take_inspected() {
            let Ok(answer) = Json::parse(&message) else {
                continue;
            };
            if answer.get("id").and_then(Json::as_f64) == Some(id as f64)
                && let Some(result) = answer.get("result")
            {
                return Some(result.clone());
            }
        }
    }
    None
}

fn step(tab: &mut RemoteTab, began: Instant, console: &mut Vec<Json>) {
    tab.poll_network();
    tab.run_tasks();
    refuse_prompts(tab);
    if tab.needs_frame() {
        tab.frame_at(SIZE.0, SIZE.1, FrameTime::at(began.elapsed()));
    }
    take_console(tab, console);
}

/// Denies every permission a page asks for and cancels every dialog.
fn refuse_prompts(tab: &mut RemoteTab) {
    if let Some(prompt) = tab.permission_prompt() {
        tab.answer_prompt(prompt.id, Some(false));
    }
    if let Some(dialog) = tab.dialog() {
        tab.answer_dialog(dialog.id, None);
    }
}

/// The console's entries since last taken, as records.
fn take_console(tab: &mut RemoteTab, into: &mut Vec<Json>) {
    for entry in tab.take_console() {
        if into.len() >= MAX_ENTRIES {
            continue;
        }
        let level = match entry.level {
            ConsoleLevel::Error => "error",
            ConsoleLevel::Warn => "warn",
            ConsoleLevel::Info => "info",
            ConsoleLevel::Debug => "debug",
            ConsoleLevel::Log => "log",
        };
        let source = match entry.source {
            ConsoleSource::Console => "console",
            ConsoleSource::Exception => "exception",
            ConsoleSource::Network => "network",
            ConsoleSource::Policy => "policy",
            ConsoleSource::Worker => "worker",
            ConsoleSource::Engine => "engine",
        };
        let text: String = entry.text.chars().take(MAX_TEXT).collect();
        into.push(Json::object([
            ("level", Json::from(level)),
            ("source", Json::from(source)),
            ("text", Json::from(text)),
        ]));
    }
}

/// The dump of the renderer that stopped, if one was written.
fn stopped(crashes: &Path) -> Option<String> {
    std::fs::read_dir(crashes)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|e| e == "dmp"))
        .map(|path| path.display().to_string())
}

/// The frame drawn now, written as a PNG.
fn shot(tab: &mut RemoteTab, began: Instant, path: &Path) -> Result<(), String> {
    let pixels = tab
        .frame_at(SIZE.0, SIZE.1, FrameTime::at(began.elapsed()))
        .to_vec();
    let png = canvas::encode_png(&pixels, SIZE.0, SIZE.1).ok_or("the frame would not encode")?;
    std::fs::write(path, png).map_err(|e| format!("not written: {e}"))
}

/// The private bytes (commit) and working sets of the browser's own
/// process and every renderer of the tab, each summed; null where none
/// could be read.
fn memory_total(tab: &RemoteTab) -> Json {
    let mut pids = tab.renderer_processes();
    pids.push(std::process::id());
    let read: Vec<platform::ProcessMemory> = pids
        .into_iter()
        .filter_map(platform::process_memory)
        .collect();
    if read.is_empty() {
        return Json::Null;
    }
    // Unknown where any process's is (macOS's): null, not a part's sum.
    let private: Option<u64> = read.iter().map(|m| m.private).sum();
    let working: u64 = read.iter().map(|m| m.working_set).sum();
    Json::object([
        (
            "private",
            private.map_or(Json::Null, |p| Json::from(p as f64)),
        ),
        ("workingSet", Json::from(working as f64)),
        ("processes", Json::from(read.len() as f64)),
    ])
}

/// Ids of the sweep's own asks of every renderer, apart from its counts'.
const LOOP_ASK: u64 = 1 << 40;

/// Each of the tab's renderers' loop turns so far, by its number, as
/// they answer within a second.
fn ask_loop_turns(
    tab: &mut RemoteTab,
    woken: &mpsc::Receiver<()>,
    began: Instant,
    console: &mut Vec<Json>,
    ask: u64,
) -> Vec<(u32, f64)> {
    let id = LOOP_ASK + ask;
    let _ = tab.take_inspected_by();
    tab.inspect_every_renderer(&format!("{{\"id\":{id},\"method\":\"page.loop\"}}"));
    let mut turns: Vec<(u32, f64)> = Vec::new();
    let until = Instant::now() + Duration::from_secs(1);
    while Instant::now() < until {
        let _ = woken.recv_timeout(Duration::from_millis(50));
        step(tab, began, console);
        for (renderer, message) in tab.take_inspected_by() {
            let Ok(answer) = Json::parse(&message) else {
                continue;
            };
            if answer.get("id").and_then(Json::as_f64) != Some(id as f64) {
                continue;
            }
            let count = answer
                .get("result")
                .and_then(|r| r.get("turns"))
                .and_then(Json::as_f64);
            if let Some(count) = count
                && !turns.iter().any(|(r, _)| *r == renderer)
            {
                turns.push((renderer, count));
            }
        }
    }
    turns
}

/// The loop turns a second of each renderer that answered both times,
/// `over` apart, by its number, and the most of them; null where none.
fn turn_rates(before: &[(u32, f64)], after: &[(u32, f64)], over: Duration) -> Json {
    if over.is_zero() {
        return Json::Null;
    }
    let rates: Vec<(u32, f64)> = after
        .iter()
        .filter_map(|(renderer, at)| {
            let (_, was) = before.iter().find(|(r, _)| r == renderer)?;
            Some((
                *renderer,
                ((at - was).max(0.0) / over.as_secs_f64()).round(),
            ))
        })
        .collect();
    if rates.is_empty() {
        return Json::Null;
    }
    let most = rates.iter().map(|(_, r)| *r).fold(0.0, f64::max);
    Json::object([
        (
            "perSecond",
            Json::Object(
                rates
                    .iter()
                    .map(|(renderer, rate)| (renderer.to_string(), Json::from(*rate)))
                    .collect(),
            ),
        ),
        ("most", Json::from(most)),
    ])
}

/// The CPU time each of the tab's renderers and the browser's own
/// process has used, by process id, the browser's as 0.
fn cpu_times(tab: &RemoteTab) -> Vec<(u32, Duration)> {
    let mut times: Vec<(u32, Duration)> = tab
        .renderer_processes()
        .into_iter()
        .filter_map(|pid| Some((pid, platform::process_cpu_time(pid)?)))
        .collect();
    if let Some(own) = platform::process_cpu_time(std::process::id()) {
        times.push((0, own));
    }
    times
}

/// The shares of a core used between `before` and `after`, `over` apart:
/// the renderers' together, a renderer that came meanwhile counted from
/// nothing, and the browser's; null where none could be read.
fn idle_shares(before: &[(u32, Duration)], after: &[(u32, Duration)], over: Duration) -> Json {
    if after.is_empty() || over.is_zero() {
        return Json::Null;
    }
    let used = |pid: u32, at: Duration| {
        let was = before
            .iter()
            .find(|(p, _)| *p == pid)
            .map_or(Duration::ZERO, |(_, t)| *t);
        at.saturating_sub(was)
    };
    let renderers: Duration = after
        .iter()
        .filter(|(pid, _)| *pid != 0)
        .map(|(pid, at)| used(*pid, *at))
        .sum();
    let browser = after
        .iter()
        .find(|(pid, _)| *pid == 0)
        .map(|(_, at)| used(0, *at));
    let share =
        |d: Duration| Json::from((d.as_secs_f64() / over.as_secs_f64() * 1000.0).round() / 1000.0);
    Json::object([
        ("renderers", share(renderers)),
        ("browser", browser.map_or(Json::Null, share)),
    ])
}

/// The peaks of the browser's process and the tab's renderers' (the
/// largest of each), their working sets and commit, as the system says.
#[derive(Default)]
struct Peaks {
    renderer_working_set: u64,
    renderer_commit: u64,
    browser_working_set: u64,
    browser_commit: u64,
}

impl Peaks {
    fn sample(&mut self, tab: &RemoteTab) {
        for pid in tab.renderer_processes() {
            if let Some(memory) = platform::process_memory(pid) {
                self.renderer_working_set = self.renderer_working_set.max(memory.peak_working_set);
                self.renderer_commit = self.renderer_commit.max(memory.peak_private.unwrap_or(0));
            }
        }
        if let Some(memory) = platform::process_memory(std::process::id()) {
            self.browser_working_set = self.browser_working_set.max(memory.peak_working_set);
            self.browser_commit = self.browser_commit.max(memory.peak_private.unwrap_or(0));
        }
    }

    fn json(&self) -> Json {
        let bytes = |n: u64| {
            if n == 0 {
                Json::Null
            } else {
                Json::from(n as f64)
            }
        };
        Json::object([
            ("rendererPeakWorkingSet", bytes(self.renderer_working_set)),
            ("rendererPeakCommit", bytes(self.renderer_commit)),
            ("browserPeakWorkingSet", bytes(self.browser_working_set)),
            ("browserPeakCommit", bytes(self.browser_commit)),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with no drive, as Git Bash writes one, is refused on
    /// Windows, named (2026-12-05).
    #[test]
    fn a_sweep_folder_with_no_drive_is_refused() {
        let args = |out: &str| {
            [
                "x",
                "--sweep-site",
                "https://example.com/",
                "--sweep-out",
                out,
            ]
            .map(str::to_owned)
            .to_vec()
        };
        assert!(matches!(asked(&args("D:/out")), Some(Ok(_))));
        if cfg!(windows) {
            let Some(Err(why)) = asked(&args("/d/out")) else {
                panic!("/d/out taken");
            };
            assert!(why.contains("/d/out"), "{why}");
        }
    }

    /// `--sweep-window` takes seconds within the site's cap; without it
    /// the page settles as it stops laying out.
    #[test]
    fn a_sweep_window_is_seconds_within_the_cap() {
        let args = |rest: &[&str]| {
            [
                "x",
                "--sweep-site",
                "https://example.com/",
                "--sweep-out",
                "D:/out",
            ]
            .iter()
            .chain(rest)
            .map(|s| (*s).to_owned())
            .collect::<Vec<_>>()
        };
        let window = |rest: &[&str]| asked(&args(rest)).map(|a| a.map(|a| a.window));
        assert_eq!(window(&[]), Some(Ok(None)));
        assert_eq!(
            window(&["--sweep-window", "20"]),
            Some(Ok(Some(Duration::from_secs(20))))
        );
        assert_eq!(
            window(&["--sweep-window", "2.5"]),
            Some(Ok(Some(Duration::from_millis(2500))))
        );
        for bad in [
            &["--sweep-window"][..],
            &["--sweep-window", "0"],
            &["--sweep-window", "30"],
            &["--sweep-window", "x"],
        ] {
            assert!(matches!(window(bad), Some(Err(_))), "{bad:?}");
        }
    }

    #[test]
    fn the_share_of_a_core_left_alone_is_the_time_used_over_the_time() {
        let s = Duration::from_secs;
        let ms = Duration::from_millis;
        let before = [(7, s(1)), (8, s(2)), (0, s(3))];
        // Renderer 7 used 500 ms, 9 came and used 250 ms, 8 is gone, and
        // the browser used 100 ms, in ten seconds.
        let after = [(7, s(1) + ms(500)), (9, ms(250)), (0, s(3) + ms(100))];
        let shares = idle_shares(&before, &after, s(10));
        assert_eq!(shares.get("renderers").and_then(Json::as_f64), Some(0.075));
        assert_eq!(shares.get("browser").and_then(Json::as_f64), Some(0.01));
        assert_eq!(idle_shares(&before, &[], s(10)), Json::Null);
    }

    #[test]
    fn a_renderers_loop_turns_a_second_are_its_turns_over_the_time() {
        let before = [(1, 100.0), (2, 50.0)];
        // Renderer 1 turned 20 times in ten seconds, 2 spun, 3 came.
        let after = [(1, 120.0), (2, 1_600_050.0), (3, 9.0)];
        let rates = turn_rates(&before, &after, Duration::from_secs(10));
        let per = rates.get("perSecond").expect("rates");
        assert_eq!(per.get("1").and_then(Json::as_f64), Some(2.0));
        assert_eq!(per.get("2").and_then(Json::as_f64), Some(160_000.0));
        assert_eq!(per.get("3"), None, "not seen before");
        assert_eq!(rates.get("most").and_then(Json::as_f64), Some(160_000.0));
        assert_eq!(
            turn_rates(&before, &[], Duration::from_secs(10)),
            Json::Null
        );
    }

    #[test]
    fn a_process_cpu_time_is_read_and_grows_with_work() {
        let own = std::process::id();
        let first = platform::process_cpu_time(own);
        if !cfg!(any(windows, target_os = "linux")) {
            return;
        }
        let first = first.expect("read");
        let began = Instant::now();
        let mut n = 0u64;
        while began.elapsed() < Duration::from_millis(200) {
            n = std::hint::black_box(n.wrapping_add(1));
        }
        let second = platform::process_cpu_time(own).expect("read again");
        assert!(second > first, "{first:?} then {second:?}");
    }
}
