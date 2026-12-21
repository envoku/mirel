//! The browser's renderers as processes of its executable (M34.2,
//! docs/design/processes.md): started, answering, ended and killed.

#![forbid(unsafe_code)]

use std::io::Read;
use std::process::{Command, Stdio};

use engine::ipc::{self, IPC_VERSION, ToBrowser, ToRenderer};

const BROWSER: &str = env!("CARGO_BIN_EXE_mirel-browser");

#[test]
fn the_browser_starts_renderers_and_ends_them() {
    let out = Command::new(BROWSER)
        .arg("--check-processes")
        .output()
        .expect("the check ran");
    let said = String::from_utf8_lossy(&out.stdout);
    let complained = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}{complained}");
    assert!(said.contains("renderer 1: Shutdown, exit code 0"), "{said}");
    // Killed: 1 on Windows, where the browser ends it so; a signal's end,
    // without a code, elsewhere. The check fails on a code of zero.
    assert!(
        said.contains("renderer 2: BadMessage(\"the check's\"), exit code "),
        "{said}"
    );
    assert!(!said.contains("renderer 2: BadMessage(\"the check's\"), exit code 0"));
}

#[test]
fn a_renderer_answers_the_hello_and_ends_with_its_input() {
    let mut renderer = Command::new(BROWSER)
        .args(["--renderer", "4"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("started");
    let to_renderer = ipc::Sender::<ToRenderer>::new(renderer.stdin.take().expect("a pipe"));
    let mut from_renderer = renderer.stdout.take().expect("a pipe");
    to_renderer
        .send(&ToRenderer::Hello {
            version: IPC_VERSION,
            process: 4,
        })
        .expect("sent");
    let answer = ipc::read_message::<ToBrowser>(&mut from_renderer).expect("read");
    assert_eq!(
        answer,
        Some(ToBrowser::Hello {
            version: IPC_VERSION
        })
    );
    to_renderer.close();
    assert!(matches!(
        ipc::read_message::<ToBrowser>(&mut from_renderer),
        Ok(None)
    ));
    assert!(renderer.wait().expect("ended").success());
}

#[test]
fn a_renderer_refuses_a_hello_of_another_version() {
    let mut renderer = Command::new(BROWSER)
        .args(["--renderer", "5"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("started");
    let to_renderer = ipc::Sender::<ToRenderer>::new(renderer.stdin.take().expect("a pipe"));
    to_renderer
        .send(&ToRenderer::Hello {
            version: IPC_VERSION + 1,
            process: 5,
        })
        .expect("sent");
    let status = renderer.wait().expect("ended");
    let mut said = String::new();
    renderer
        .stderr
        .take()
        .expect("a pipe")
        .read_to_string(&mut said)
        .expect("read");
    assert!(!status.success());
    assert!(said.contains("a hello of version"), "{said}");
}

/// Whether a process of number `id` runs, the browser's program: the
/// number another program's process took since is not it.
#[cfg(windows)]
fn runs(id: u32) -> bool {
    let image = std::path::Path::new(BROWSER)
        .file_name()
        .and_then(|name| name.to_str())
        .expect("the browser's file name");
    let list = Command::new("tasklist")
        .args([
            "/FI",
            &format!("PID eq {id}"),
            "/FI",
            &format!("IMAGENAME eq {image}"),
            "/NH",
        ])
        .output()
        .expect("tasklist ran");
    String::from_utf8_lossy(&list.stdout).contains(&format!(" {id} "))
}

#[cfg(windows)]
#[test]
fn a_renderer_ends_with_the_browser_that_started_it() {
    let out = Command::new(BROWSER)
        .args(["--check-processes", "orphan"])
        .output()
        .expect("the check ran");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    let (id, made) = said
        .trim()
        .strip_prefix("renderer 3: process ")
        .and_then(|rest| rest.split_once(" made "))
        .and_then(|(id, made)| Some((id.parse::<u32>().ok()?, made.parse::<u64>().ok()?)))
        .expect("its process's number and when it was made");
    // The renderer is its number and when it was made: a busy machine
    // gives the number to another process soon, another renderer of a
    // test beside this among them (2026-12-07: a full gate's run saw
    // the number run past the deadline). Thirty seconds guard a hang;
    // the time it took is said, and a second is already long.
    let began = std::time::Instant::now();
    while runs_made(id, made) && began.elapsed() < std::time::Duration::from_secs(30) {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let took = began.elapsed();
    assert!(
        !runs_made(id, made),
        "renderer process {id} (made {made}) outlived its browser by {took:?}"
    );
    if took > std::time::Duration::from_secs(1) {
        eprintln!("renderer process {id} took {took:?} to end after its browser");
    }
}

/// Whether the process of number `id` made at `made` (Windows' time,
/// hundreds of nanoseconds since 1601) runs: one given the number since
/// is not it. Asked of WMI, which needs no handle of the process, a
/// sandboxed renderer's among them; one made at `0`, unknown, is told by
/// its number and program alone.
#[cfg(windows)]
fn runs_made(id: u32, made: u64) -> bool {
    if made == 0 {
        return runs(id);
    }
    let asked = Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!(
                "$p = Get-CimInstance Win32_Process -Filter 'ProcessId = {id}';                  if ($p) {{ $p.CreationDate.ToFileTimeUtc() }}"
            ),
        ])
        .output()
        .expect("powershell ran");
    let said = String::from_utf8_lossy(&asked.stdout);
    // WMI's creation time is to the microsecond: the same process's is
    // within ten of Windows' hundreds of nanoseconds.
    said.trim()
        .parse::<u64>()
        .is_ok_and(|then| then.abs_diff(made) < 10)
}

#[cfg(windows)]
#[test]
fn a_renderer_runs_in_the_sandbox() {
    let out = Command::new(BROWSER)
        .args(["--check-processes", "sandbox"])
        .output()
        .expect("the check ran");
    let said = String::from_utf8_lossy(&out.stdout);
    let complained = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}{complained}");
    for refused in [
        "the user's file, read: refused",
        "the user's folder, listed: refused",
        "the temporary folder, written: refused",
        "the folder of the profile, written: refused",
        "a folder of the users, written at low integrity: refused",
        "the executable, written: refused",
        "a child process: refused",
        "more memory than a renderer may have: refused",
        "the desktop's global state, changed: refused",
    ] {
        assert!(said.contains(refused), "{refused}: {said}");
    }
    assert!(said.contains("the system's fonts, read: allowed"), "{said}");
}

#[cfg(windows)]
#[test]
fn a_renderers_crash_leaves_a_dump_the_browser_wrote() {
    let out = Command::new(BROWSER)
        .args(["--check-processes", "crash"])
        .output()
        .expect("the check ran");
    let said = String::from_utf8_lossy(&out.stdout);
    let complained = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}{complained}");
    assert!(
        said.contains("renderer 8 (panic): Ended, exit code 0x65, dump of "),
        "{said}"
    );
    assert!(said.contains("the check's panic"), "{said}");
    assert!(
        said.contains("renderer 9 (fault): Ended, exit code 0xc0000005, dump of "),
        "{said}"
    );
}

#[test]
fn a_renderer_killed_mid_animation_leaves_a_page_that_a_reload_brings_back() {
    let out = Command::new(BROWSER)
        .args(["--check-processes", "kill"])
        .output()
        .expect("the check ran");
    let said = String::from_utf8_lossy(&out.stdout);
    let complained = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}{complained}");
    assert!(said.contains("the page saying so: true"), "{said}");
}

#[test]
fn a_tab_keeps_at_most_the_cap_of_renderer_processes() {
    let server = net::test_server::TestServer::plain(|_| {
        net::test_server::Reply::ok("text/html", b"<p>a site</p>")
    });
    let out = Command::new(BROWSER)
        .args(["--check-processes", "cap", &server.port().to_string()])
        .output()
        .expect("the check ran");
    let said = String::from_utf8_lossy(&out.stdout);
    let complained = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}{complained}");
    assert!(said.contains("site 19: 16 renderers"), "{said}");
}

/// `navigator.deviceMemory` (2026-11-20): the renderer reads the
/// physical memory in its sandbox as the browser does, and tells it
/// rounded as the reference does. On Windows alone, where the shell reads
/// it (GlobalMemoryStatusEx); elsewhere it is not read, and the engine
/// tells the reference's value for none (CI 44792575288).
#[cfg(windows)]
#[test]
fn a_renderer_reads_the_device_memory_in_its_sandbox() {
    let server = net::test_server::TestServer::plain(|_| {
        net::test_server::Reply::ok(
            "text/html",
            b"<script>document.title = String(navigator.deviceMemory)</script>",
        )
    });
    let out = Command::new(BROWSER)
        .args([
            "--check-processes",
            "devicememory",
            &server.port().to_string(),
        ])
        .output()
        .expect("the check ran");
    let said = String::from_utf8_lossy(&out.stdout);
    let complained = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}{complained}");
    assert!(said.starts_with("device memory: renderer says "), "{said}");
}

/// M35.1: the memory of each class of page, the page-load benchmark's
/// pages, each shown in a renderer of its own.
#[test]
fn what_a_renderer_holds_is_said_for_each_class_of_page() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../engine/benches/pages");
    let mut pages: Vec<String> = std::fs::read_dir(&root)
        .expect("the benchmark's pages")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".html"))
        .collect();
    pages.sort();
    let served = root.clone();
    let server = net::test_server::TestServer::plain(move |request| {
        let path = request.target.split('?').next().unwrap_or("");
        let file = served.join(path.trim_start_matches('/'));
        let kind = match file.extension().and_then(|kind| kind.to_str()) {
            Some("html") => "text/html",
            Some("css") => "text/css",
            Some("png") => "image/png",
            _ => "application/octet-stream",
        };
        match std::fs::read(&file) {
            Ok(bytes) if !path.contains("..") => net::test_server::Reply::ok(kind, &bytes),
            _ => net::test_server::Reply::with_fields(404, &[], b""),
        }
    });
    let out = Command::new(BROWSER)
        .args(["--check-processes", "memory", &server.port().to_string()])
        .args(&pages)
        .output()
        .expect("the check ran");
    let said = String::from_utf8_lossy(&out.stdout);
    let complained = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}{complained}");
    for page in &pages {
        let line = said
            .lines()
            .find(|line| line.starts_with(&format!("{page}: renderer process ")))
            .unwrap_or_else(|| panic!("no line for {page}: {said}"));
        assert!(!line.ends_with("working set 0 KB"), "{line}");
    }
    assert!(said.contains("browser process: private "), "{said}");
}

#[test]
fn a_renderer_process_shows_a_page_for_the_browser() {
    let out = Command::new(BROWSER)
        .args(["--check-processes", "page"])
        .output()
        .expect("the check ran");
    let said = String::from_utf8_lossy(&out.stdout);
    let complained = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}{complained}");
    assert!(said.starts_with("page: about:mirel Loaded, "), "{said}");
}

#[test]
fn the_devtools_panel_is_shown_by_a_renderer_process_of_its_own() {
    let out = Command::new(BROWSER)
        .args(["--check-processes", "devtools"])
        .output()
        .expect("the check ran");
    let said = String::from_utf8_lossy(&out.stdout);
    let complained = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}{complained}");
    assert!(
        said.starts_with("devtools: panel Loaded in renderer process Some("),
        "{said}"
    );
    assert!(said.contains(" locked devtools:, asked "), "{said}");
    assert!(said.contains(r#""method":"page.info""#), "{said}");
    assert!(said.contains(r#""title":"Mirel Browser""#), "{said}");
}

#[test]
fn the_gpu_process_is_started_through_the_relay_and_answers_for_an_adapter() {
    // M41, D38: the same executable with `--gpu`, sandboxed as a renderer
    // is on Windows; an adapter or none, as the machine has (CI's Windows
    // runners have none the GPU service takes).
    let out = Command::new(BROWSER)
        .args(["--check-processes", "gpu"])
        .output()
        .expect("the check ran");
    let said = String::from_utf8_lossy(&out.stdout);
    let complained = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}{complained}");
    assert!(
        said.starts_with("gpu process: running\nadapter: "),
        "{said}"
    );
    // With an adapter, a device under the GPU process's sandbox, and a
    // buffer its queue wrote read back (M41 step 2).
    if !said.contains("adapter: none") {
        assert!(
            said.ends_with("device: made\nbuffer: read [1, 2, 3, 4]\nmapped: ok\n"),
            "{said}"
        );
    }
}

#[test]
fn the_webgl_acceptance_pages_draw_through_a_renderer_and_the_gpu_process() {
    // M41.6: the pages of engine::webgl::acceptance in a renderer, drawn
    // by the GPU process, give the reference browser's lines; where the
    // machine has no adapter, the pages say "no gl".
    let out = Command::new(BROWSER)
        .args(["--check-processes", "webgl"])
        .output()
        .expect("the check ran");
    let said = String::from_utf8_lossy(&out.stdout);
    let complained = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}{complained}");
    assert!(said.starts_with("webgl: renderer process Some("), "{said}");
    assert!(
        said.ends_with("acceptance: the reference's\n") || said.ends_with("\nno gl\n"),
        "{said}"
    );
}

/// The replay clock's code is in a build with the `replay` feature
/// alone (2026-12-07): the js crate's marker is in the browser's binary
/// exactly when the feature is on, never in a release or dogfood build.
#[test]
fn the_replay_clock_is_in_a_replay_build_alone() {
    let binary = std::fs::read(BROWSER).expect("the browser's binary");
    let mark: &[u8] = b"mirel-replay-clock-and-seed";
    let held = binary.windows(mark.len()).any(|window| window == mark);
    assert_eq!(held, cfg!(feature = "replay"));
}
