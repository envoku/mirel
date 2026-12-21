//! A tab whose page a renderer shows (M34.5): the same pixels as one
//! engine's, input and its answers, the console, the cookies kept in the
//! browser, and a renderer gone.

use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use net::test_server::{Reply, TestServer};

use super::{Launched, Launcher, RemoteTab, RendererProcess, ThreadLauncher};
use crate::ipc::{self, ToBrowser, ToRenderer};
use crate::view::View;
use crate::{Button, Engine, FrameTime, LoadError, LoadState, Url};

const WAIT: Duration = Duration::from_secs(30);
const SIZE: (u32, u32) = (320, 240);

fn fonts() -> text::FontCollection {
    text::FontCollection::from_bytes(text::TEST_FONT.to_vec(), 0).expect("the bundled font parses")
}

fn tab() -> RemoteTab {
    let launcher = Arc::new(ThreadLauncher::with_fonts(fonts()));
    let mut tab = RemoteTab::new(launcher, fonts());
    tab.set_viewport(SIZE.0, SIZE.1);
    let began = Instant::now();
    tab.set_clock(Arc::new(move || began.elapsed()));
    tab
}

/// Runs `test` on a thread of its own and fails if it has not finished
/// within `limit`: a test blocked in a call fails, not holds the machine.
fn within(limit: Duration, test: impl FnOnce() + Send + 'static) {
    let (done, finished) = mpsc::channel();
    let runner = thread::spawn(move || {
        test();
        let _ = done.send(());
    });
    match finished.recv_timeout(limit) {
        Ok(()) => runner.join().expect("the test ran"),
        Err(RecvTimeoutError::Disconnected) => {
            if let Err(panic) = runner.join() {
                std::panic::resume_unwind(panic);
            }
        }
        Err(RecvTimeoutError::Timeout) => panic!("the test still runs after {limit:?}"),
    }
}

/// Takes what the renderer says until `done` holds of the tab.
fn settle(tab: &mut RemoteTab, mut done: impl FnMut(&mut RemoteTab) -> bool) {
    let began = Instant::now();
    loop {
        tab.poll_network();
        tab.run_tasks();
        if done(tab) {
            return;
        }
        assert!(began.elapsed() < WAIT, "the tab gets there in time");
        thread::sleep(Duration::from_millis(2));
    }
}

/// The tab's page loaded, and its last frame at the tab's size once the
/// renderer has drawn no other for a while.
fn shown(tab: &mut RemoteTab) -> Vec<u8> {
    tab.frame_at(SIZE.0, SIZE.1, FrameTime::at(Duration::ZERO));
    settle(tab, |tab| *tab.load_state() == LoadState::Loaded);
    settle(tab, |tab| tab.needs_frame());
    let began = Instant::now();
    let mut last = Instant::now();
    let mut frame = Vec::new();
    while last.elapsed() < Duration::from_millis(300) {
        assert!(began.elapsed() < WAIT, "the page stops drawing in time");
        tab.poll_network();
        if tab.needs_frame() || frame.is_empty() {
            frame = tab
                .frame_at(SIZE.0, SIZE.1, FrameTime::at(Duration::ZERO))
                .to_vec();
            last = Instant::now();
        }
        thread::sleep(Duration::from_millis(5));
    }
    frame
}

fn serve(page: &'static str) -> TestServer {
    TestServer::plain(move |_| Reply::ok("text/html", page.as_bytes()))
}

#[test]
fn a_renderers_page_is_drawn_as_one_engine_draws_it() {
    let server = serve(
        "<body style='margin: 10px; background: #fed'>\
         <h1 style='color: navy'>Hello</h1><p>A renderer drew this.</p>\
         <div style='width: 50px; height: 30px; background: teal'></div>",
    );
    let mut remote = tab();
    remote.navigate(server.url("/"));
    let pixels = shown(&mut remote);

    let mut engine = Engine::with_fonts(fonts());
    engine.set_viewport(SIZE.0, SIZE.1);
    engine.navigate(server.url("/"));
    let began = Instant::now();
    while *engine.load_state() != LoadState::Loaded {
        engine.poll_network();
        assert!(began.elapsed() < WAIT);
        thread::sleep(Duration::from_millis(2));
    }
    let own = engine.frame_at(SIZE.0, SIZE.1, FrameTime::at(Duration::ZERO));
    assert_eq!(pixels.len(), own.len());
    assert!(pixels == own, "the same pixels");
    assert_eq!(remote.url(), Some(&server.url("/")));
    assert!(!remote.can_go_back());
}

#[test]
fn input_reaches_the_page_and_its_answers_come_back() {
    let server = serve(
        "<title>start</title><body style='margin: 0'>\
         <div id=d style='width: 100px; height: 100px'>x</div>\
         <script>document.getElementById('d').onclick = (e) => { document.title = 'clicked'; \
         console.log('click at', e.clientX) };</script>",
    );
    let mut tab = tab();
    tab.set_scripting(true);
    tab.navigate(server.url("/"));
    shown(&mut tab);
    assert_eq!(tab.title(), "start");
    tab.pointer_move(20.0, 20.0);
    tab.pointer_down(20.0, 20.0, Button::Primary, 1);
    tab.pointer_up(20.0, 20.0, Button::Primary, 1);
    settle(&mut tab, |tab| tab.title() == "clicked");
    let console: Vec<String> = tab.take_console().into_iter().map(|e| e.text).collect();
    assert_eq!(console, ["click at 20"]);
}

#[test]
fn the_keyboard_leaving_the_page_is_said_after_the_key() {
    let server = serve(
        "<input id=i>\
         <script>document.getElementById('i').focus();</script>",
    );
    let mut tab = tab();
    tab.set_scripting(true);
    tab.set_window_focus(true);
    tab.navigate(server.url("/"));
    shown(&mut tab);
    settle(&mut tab, |tab| tab.can_paste());
    assert!(!tab.take_focus_left());
    let tab_key = crate::Key::new("Tab", "Tab");
    assert_eq!(tab.key_down(&tab_key), crate::KeyOutcome::Taken, "for now");
    settle(&mut tab, |tab| tab.take_focus_left());
}

#[test]
fn a_selection_is_copied_when_the_renderer_answers() {
    let server = serve(
        "<input id=i value='copy me'>\
         <script>const i = document.getElementById('i'); i.focus(); i.select();</script>",
    );
    let mut tab = tab();
    tab.set_scripting(true);
    tab.set_window_focus(true);
    tab.navigate(server.url("/"));
    shown(&mut tab);
    settle(&mut tab, |tab| tab.can_paste());
    assert_eq!(tab.copy(), None, "the answer comes later");
    let mut copied = None;
    settle(&mut tab, |tab| {
        copied = tab.take_copied();
        copied.is_some()
    });
    assert_eq!(copied, Some(("copy me".to_owned(), false)));
}

#[test]
fn cookies_and_storage_stay_in_the_browser() {
    let server = TestServer::plain(|_| {
        Reply::with_fields(
            200,
            &[("Content-Type", "text/html"), ("Set-Cookie", "a=1")],
            b"<script>document.cookie = 'b=2'; localStorage.k = 'v'; \
              console.log(document.cookie, localStorage.k)</script>",
        )
    });
    let mut tab = tab();
    tab.set_scripting(true);
    tab.navigate(server.url("/"));
    shown(&mut tab);
    let mut lines = Vec::new();
    settle(&mut tab, |tab| {
        lines.extend(tab.take_console().into_iter().map(|e| e.text));
        !lines.is_empty()
    });
    assert_eq!(lines, ["a=1; b=2 v"]);
}

#[test]
fn a_renderer_gone_leaves_the_page_saying_so() {
    let server = serve("<p>here</p>");
    let mut tab = tab();
    tab.navigate(server.url("/"));
    shown(&mut tab);
    tab.kill_renderer();
    settle(&mut tab, |tab| {
        *tab.load_state() == LoadState::Failed(LoadError::Lost)
    });
    assert!(
        tab.take_notice()
            .is_some_and(|notice| notice.contains("renderer"))
    );
}

#[test]
fn a_document_of_another_site_navigated_to_is_the_renderers_from_its_response() {
    let server = TestServer::plain(|request| {
        let port = request
            .header("Host")
            .and_then(|host| host.rsplit(':').next())
            .unwrap_or_default()
            .to_owned();
        match request.target.as_str() {
            "/a" => Reply::ok(
                "text/html",
                format!("<script>location.href = 'http://b.localhost:{port}/b'</script>").as_bytes(),
            ),
            "/b" => Reply::ok(
                "text/html",
                b"<script>fetch('/data').then(r => r.text()).then(t => console.log('b got', t))</script>",
            ),
            _ => Reply::ok("text/plain", b"data"),
        }
    });
    let mut tab = tab();
    tab.set_scripting(true);
    let a = Url::parse(&format!("http://a.localhost:{}/a", server.port())).expect("a URL");
    tab.navigate(a);
    let mut lines = Vec::new();
    settle(&mut tab, |tab| {
        lines.extend(tab.take_console().into_iter().map(|entry| entry.text));
        !lines.is_empty()
    });
    assert_eq!(lines, ["b got data"]);
    assert_eq!(tab.load_state(), &LoadState::Loaded);
}

/// A launcher whose renderer answers the hello and then sends what
/// `lie` makes of the view's frame number.
struct Lying(fn() -> Vec<ToBrowser>);

impl Launcher for Lying {
    fn launch(&self, _: u32) -> std::io::Result<Launched> {
        let ((browser_in, browser_out), (mut renderer_in, renderer_out)) = ipc::duplex();
        let lies = self.0;
        let breakers = [browser_out.breaker(), renderer_out.breaker()];
        thread::spawn(move || {
            let sender = ipc::Sender::<ToBrowser>::new(renderer_out);
            let _ = ipc::read_message::<ToRenderer>(&mut renderer_in);
            let _ = sender.send(&ToBrowser::Hello {
                version: ipc::IPC_VERSION,
            });
            // It lies once given its view, as a renderer would: the
            // browser has given it its site and frames by then.
            while let Ok(Some(message)) = ipc::read_message::<ToRenderer>(&mut renderer_in) {
                if matches!(message, ToRenderer::CreateView { .. }) {
                    break;
                }
            }
            for lie in lies() {
                let _ = sender.send(&lie);
            }
            // Read until the browser ends it.
            while let Ok(Some(_)) = ipc::read_message::<ToRenderer>(&mut renderer_in) {}
        });
        Ok(Launched {
            from_renderer: Box::new(browser_in),
            to_renderer: Box::new(browser_out),
            log: None,
            process: Box::new(Broken(breakers)),
        })
    }
}

struct Broken([ipc::PipeBreaker; 2]);

impl RendererProcess for Broken {
    fn kill(&mut self) {
        for breaker in &self.0 {
            breaker.break_pipe();
        }
    }
    fn id(&self) -> u32 {
        0
    }
    fn exit_code(&mut self) -> Option<i64> {
        None
    }
}

/// What the tab says once a renderer has told it `lies`.
fn lied_to(lies: fn() -> Vec<ToBrowser>) -> String {
    let mut tab = RemoteTab::new(Arc::new(Lying(lies)), fonts());
    tab.navigate(Url::parse("about:blank").expect("a URL"));
    settle(&mut tab, |tab| {
        *tab.load_state() == LoadState::Failed(LoadError::Lost)
    });
    tab.take_notice().unwrap_or_default()
}

#[test]
fn a_renderer_that_lies_about_its_frames_is_killed() {
    let past = lied_to(|| {
        vec![ToBrowser::Pixels {
            view: 1,
            frame: 1,
            width: 4,
            height: 4,
            first_row: 3,
            bytes: ipc::Bytes(vec![0; 32]),
        }]
    });
    assert!(past.contains("pixels past the frame"), "{past}");
    let huge = lied_to(|| {
        vec![ToBrowser::Frame {
            view: 1,
            frame: 1,
            width: 100_000,
            height: 100_000,
        }]
    });
    assert!(huge.contains("a frame of 100000 by 100000"), "{huge}");
    let other = lied_to(|| {
        vec![ToBrowser::Notice {
            view: 2,
            text: "not mine".into(),
        }]
    });
    assert!(other.contains("view 2, not the renderer's"), "{other}");
}

#[test]
fn a_renderer_draws_no_frame_while_the_browser_has_not_taken_the_last() {
    let server = serve(
        "<style>@keyframes k { from { margin-left: 0 } to { margin-left: 200px } }          div { width: 20px; height: 20px; background: red;          animation: k 1s linear infinite }</style><div></div>",
    );
    let mut tab = tab();
    tab.navigate(server.url("/"));
    tab.frame_at(SIZE.0, SIZE.1, FrameTime::at(Duration::ZERO));
    settle(&mut tab, |tab| {
        *tab.load_state() == LoadState::Loaded && tab.needs_frame()
    });
    // The browser reads on but takes nothing for half a second, some
    // thirty frames of the animation: the renderer draws the one it may
    // and waits.
    tab.hold_frames(true);
    let before = tab.frames_received();
    let began = Instant::now();
    while began.elapsed() < Duration::from_millis(500) {
        tab.poll_network();
        thread::sleep(Duration::from_millis(5));
    }
    let came = tab.frames_received() - before;
    assert!(came <= 1, "{came} frames came untaken");
    // Taken, the next come.
    tab.hold_frames(false);
    settle(&mut tab, |tab| tab.frames_received() >= before + 3);
}

#[test]
fn a_hidden_tab_draws_nothing_and_its_timers_slow_to_one_a_second() {
    // A tab put aside, its page animating and its interval due each
    // 10 ms: though the browser takes every frame it can, none comes,
    // and the interval runs about once a second, as in the reference
    // browser. Shown again, it draws.
    let server = serve(
        "<style>@keyframes k { from { margin-left: 0 } to { margin-left: 200px } }         div { width: 20px; height: 20px; background: red;         animation: k 1s linear infinite }</style><div></div><script>         setInterval(function () { console.log('tick'); }, 10);         </script>",
    );
    let mut tab = tab();
    tab.set_scripting(true);
    tab.navigate(server.url("/"));
    tab.frame_at(SIZE.0, SIZE.1, FrameTime::at(Duration::ZERO));
    settle(&mut tab, |tab| {
        *tab.load_state() == LoadState::Loaded && tab.needs_frame()
    });
    tab.set_hidden(true);
    let _ = tab.take_console();
    let before = tab.frames_received();
    let began = Instant::now();
    let mut ticks = 0;
    while began.elapsed() < Duration::from_millis(2500) {
        tab.poll_network();
        tab.run_tasks();
        let _ = tab.frame_at(SIZE.0, SIZE.1, FrameTime::at(began.elapsed()));
        ticks += tab
            .take_console()
            .iter()
            .filter(|entry| entry.text == "tick")
            .count();
        thread::sleep(Duration::from_millis(5));
    }
    let came = tab.frames_received() - before;
    assert!(came <= 1, "{came} frames came while hidden");
    assert!((1..=4).contains(&ticks), "{ticks} ticks in 2.5 s hidden");
    tab.set_hidden(false);
    settle(&mut tab, |tab| {
        let _ = tab.frame_at(SIZE.0, SIZE.1, FrameTime::at(Duration::ZERO));
        tab.frames_received() >= before + 3
    });
}

#[test]
fn a_renderer_that_lies_about_frames_is_killed() {
    let forged = lied_to(|| {
        vec![ToBrowser::PostFrame {
            from: None,
            to: 1,
            task: ipc::WireTask::Message {
                data: "x".into(),
                origin: "https://victim.test".into(),
                target_origin: "*".into(),
            },
        }]
    });
    assert!(
        forged.contains("a message from https://victim.test"),
        "{forged}"
    );
    let unknown = lied_to(|| {
        vec![ToBrowser::NewFrame {
            call: 1,
            parent: 999,
        }]
    });
    assert!(unknown.contains("frame 999 is not renderer"), "{unknown}");
    let dropped = lied_to(|| vec![ToBrowser::FrameDropped { key: 999 }]);
    assert!(
        dropped.contains("frame 999, not of the renderer's pages"),
        "{dropped}"
    );
    let policy = lied_to(|| {
        vec![ToBrowser::FramePolicy {
            key: 999,
            sandbox: 0,
        }]
    });
    assert!(
        policy.contains("frame 999, not of the renderer's pages"),
        "{policy}"
    );
}

/// What `take` gives of `tab` until it gives something.
fn taken(tab: &mut RemoteTab, take: fn(&mut RemoteTab) -> Vec<String>) -> Vec<String> {
    let mut messages = Vec::new();
    settle(tab, |tab| {
        messages.extend(take(tab));
        !messages.is_empty()
    });
    messages
}

#[test]
fn the_devtools_panel_and_the_page_it_inspects_speak_through_the_browser() {
    let server = serve("<title>Inspected</title><p>A page.");
    let mut page = tab();
    page.navigate(server.url("/"));
    settle(&mut page, |tab| *tab.load_state() == LoadState::Loaded);
    let mut panel = RemoteTab::devtools_panel(&page);
    panel.set_viewport(SIZE.0, SIZE.1);
    // The panel, in a renderer of its own, asks which page it inspects.
    let mut asked = Vec::new();
    settle(&mut panel, |tab| {
        asked.extend(tab.take_devtools());
        asked.iter().any(|message| message.contains("page.info"))
    });
    let asked: Vec<String> = asked
        .into_iter()
        .filter(|message| message.contains("page.info"))
        .collect();
    let request = devtools::Request::parse(&asked[0]).expect("a request");
    assert_eq!(request.method, "page.info");
    // Its state may come after its first messages.
    settle(&mut panel, |tab| {
        tab.url().map(Url::as_str) == Some(devtools::PANEL_URL)
    });
    // The page's renderer answers.
    page.inspect(asked[0].clone());
    let answers = taken(&mut page, |tab| tab.take_inspected());
    let answer = devtools::Json::parse(&answers[0]).expect("JSON");
    assert_eq!(
        answer.get("id").and_then(devtools::Json::as_u64),
        Some(request.id)
    );
    let result = answer.get("result").expect("a result");
    assert_eq!(
        result.get("title").and_then(devtools::Json::as_str),
        Some("Inspected")
    );
    // The browser's event reaches the panel's page, which asks again.
    panel.devtools_send(devtools::event(
        "page.navigated",
        devtools::Json::object([]),
    ));
    let mut again = Vec::new();
    settle(&mut panel, |tab| {
        again.extend(tab.take_devtools());
        again.iter().any(|message| message.contains("page.info"))
    });
    let again = again
        .iter()
        .find(|message| message.contains("page.info"))
        .expect("asked again");
    let again = devtools::Request::parse(again).expect("a request");
    assert_eq!(
        (again.method.as_str(), again.id > request.id),
        ("page.info", true)
    );
    // Each end hears and speaks as its own kind of tab alone.
    page.devtools_send("{}".to_owned());
    panel.inspect(asked[0].clone());
    thread::sleep(Duration::from_millis(100));
    page.poll_network();
    panel.poll_network();
    assert!(page.take_devtools().is_empty() && panel.take_inspected().is_empty());
    // The panel's renderer holds a lock of its own.
    let locks: Vec<_> = panel
        .renderers()
        .into_iter()
        .map(|(_, lock)| lock)
        .collect();
    assert_eq!(locks, [Some("devtools:".to_owned())]);
}

#[test]
fn the_tabs_network_log_is_the_browsers_and_hides_what_the_page_could_not_read() {
    let images = TestServer::plain(|_| Reply::ok("image/png", b"another origin's image"));
    let image = images.url("/i.png");
    let html = format!("<img src='{image}'>");
    let server = TestServer::plain(move |_| Reply::ok("text/html", html.as_bytes()));
    let page = server.url("/");
    let mut remote = tab();
    remote.navigate(page.clone());
    settle(&mut remote, |tab| *tab.load_state() == LoadState::Loaded);
    let log = remote.network_log().expect("a log");
    let find = |url: &Url| {
        let list = log.list();
        list.as_array().and_then(|entries| {
            entries
                .iter()
                .find(|e| e.get("url").and_then(devtools::Json::as_str) == Some(url.as_str()))
                .cloned()
        })
    };
    // The document, which the browser fetched for the renderer: logged
    // as the fetch ends, which may be after the page says it loaded.
    settle(&mut remote, |_| find(&page).is_some());
    assert!(find(&page).is_some(), "{:?}", log.list());
    // The image, another origin's, fetched without CORS: the page could
    // not read it, and neither does the panel.
    settle(&mut remote, |_| {
        find(&image).is_some_and(|e| e.get("end") != Some(&devtools::Json::Null))
    });
    let entry = find(&image).expect("the image");
    assert_eq!(entry.get("hidden"), Some(&devtools::Json::Bool(true)));
    let id = entry
        .get("id")
        .and_then(devtools::Json::as_u64)
        .expect("an id");
    let whole = log.entry(id).expect("the entry");
    assert_eq!(whole.get("body"), Some(&devtools::Json::Null));
}

#[test]
fn a_renderers_page_keeps_its_indexed_db_in_the_browser() {
    let server = serve(
        "<script>
         const open = indexedDB.open('db', 1);
         open.onupgradeneeded = () => open.result.createObjectStore('s').put('kept', 'k');
         open.onsuccess = () => {
           open.result.transaction('s').objectStore('s').get('k').onsuccess = (e) =>
             console.log('got ' + e.target.result);
         };
         </script>",
    );
    let mut remote = tab();
    remote.set_scripting(true);
    remote.navigate(server.url("/"));
    let mut lines = Vec::new();
    settle(&mut remote, |tab| {
        lines.extend(tab.take_console().into_iter().map(|entry| entry.text));
        lines.iter().any(|line| line == "got kept")
    });
    // The renderer keeps no storage of its own: the request crossed to
    // the browser's, through its storage service.
}

#[test]
fn a_renderers_page_keeps_its_caches_in_the_browser() {
    // M39: the Cache API's requests cross to the browser's storage, the
    // bodies both ways.
    let server = serve(
        "<script>
         (async () => {
           const c = await caches.open('c');
           await c.put('k', new Response(new Uint8Array([0, 1, 255, 128]), {headers: {'x-v': '1'}}));
           const r = await caches.match('k');
           const bytes = new Uint8Array(await r.arrayBuffer());
           console.log('got ' + Array.from(bytes).join(',') + ' ' + r.headers.get('x-v'));
         })();
         </script>",
    );
    let mut remote = tab();
    remote.set_scripting(true);
    remote.navigate(server.url("/"));
    let mut lines = Vec::new();
    settle(&mut remote, |tab| {
        lines.extend(tab.take_console().into_iter().map(|entry| entry.text));
        lines.iter().any(|line| line == "got 0,1,255,128 1")
    });
}

#[test]
fn a_renderers_page_registers_a_service_worker_through_the_browser() {
    // M39: the page's requests cross to the browser's registry, which
    // tells the page of its job and of its worker's states.
    let server = TestServer::plain(|request| {
        match request.target.as_str() {
        "/sw.js" => Reply::with_fields(
            200,
            &[("Content-Type", "text/javascript")],
            b"self.oninstall = (e) => e.waitUntil(Promise.resolve());",
        ),
        _ => Reply::ok(
            "text/html",
            b"<script>
             (async () => {
               const reg = await navigator.serviceWorker.register('sw.js');
               const w = reg.installing;
               const states = [];
               w.onstatechange = () => states.push(w.state);
               const ready = await navigator.serviceWorker.ready;
               while (!states.includes('activated')) await new Promise(r => setTimeout(r, 20));
               const all = await navigator.serviceWorker.getRegistrations();
               console.log('registered ' + (ready === reg) + ' ' + states.join(',') + ' ' + all.length);
             })().catch(e => console.log('failed ' + e.name + ': ' + e.message));
             </script>",
        ),
    }
    });
    let mut remote = tab();
    remote.set_scripting(true);
    remote.navigate(server.url("/"));
    let mut lines = Vec::new();
    settle(&mut remote, |tab| {
        lines.extend(tab.take_console().into_iter().map(|entry| entry.text));
        lines
            .iter()
            .any(|line| line.starts_with("registered") || line.starts_with("failed"))
    });
    assert!(
        lines.contains(&"registered true installed,activating,activated 1".to_owned()),
        "{lines:?}"
    );
}

#[test]
fn a_tab_answers_the_storage_panel_from_the_browsers_storage() {
    let server = serve("<script>localStorage.setItem('k', 'v'); console.log('set')</script>");
    let mut remote = tab();
    remote.set_scripting(true);
    remote.navigate(server.url("/"));
    let mut lines = Vec::new();
    settle(&mut remote, |tab| {
        lines.extend(tab.take_console().into_iter().map(|entry| entry.text));
        lines.iter().any(|line| line == "set")
    });
    // The write crosses to the browser's storage on its own way: the
    // console's line may come first (CI, M38).
    let wanted = r#"{"id":5,"result":[["k","v"]]}"#;
    let mut answer = String::new();
    settle(&mut remote, |tab| {
        answer = tab.storage_inspect(r#"{"id":5,"method":"storage.local"}"#);
        answer == wanted
    });
    assert_eq!(answer, wanted);
}

#[test]
fn a_renderers_page_asks_the_browser_for_tabs_and_to_close() {
    // M37: a link of target `_blank`, and `window.close()`, reach the
    // browser; only a tab a script opened is closed by it.
    let server = TestServer::plain(|request| match request.target.as_str() {
        "/" => Reply::ok(
            "text/html",
            b"<body style='margin:0'><a href=/next target=_blank \
              style='display:block;height:40px'>blank</a>\
              <button style='display:block;height:40px' onclick='window.close()'>close</button>",
        ),
        _ => Reply::ok("text/html", b"<title>next</title>"),
    });
    let mut tab = tab();
    tab.set_scripting(true);
    tab.navigate(server.url("/"));
    shown(&mut tab);
    let click = |tab: &mut RemoteTab, y: f32| {
        tab.pointer_move(10.0, y);
        tab.pointer_down(10.0, y, Button::Primary, 1);
        tab.pointer_up(10.0, y, Button::Primary, 1);
    };
    click(&mut tab, 20.0);
    let mut opened = Vec::new();
    settle(&mut tab, |tab| {
        opened.extend(tab.take_opened());
        !opened.is_empty()
    });
    assert_eq!(
        opened,
        [crate::OpenTab {
            url: server.url("/next"),
            show: true,
            by_script: false
        }]
    );
    click(&mut tab, 60.0);
    thread::sleep(Duration::from_millis(200));
    settle(&mut tab, |_| true);
    assert!(!tab.take_close_request(), "the user's own tab");
    tab.set_opened_by_script(true);
    click(&mut tab, 60.0);
    settle(&mut tab, |tab| tab.take_close_request());
}

#[test]
fn the_browser_saves_a_download_its_renderer_never_has() {
    // M37: the body streamed to the downloads folder by the browser;
    // the page shown stays.
    let folder = std::env::temp_dir().join(format!("mirel-tab-download-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let body: Vec<u8> = (0..300_000u32).map(|n| (n % 251) as u8).collect();
    let served = body.clone();
    let server = TestServer::plain(move |request| match request.target.as_str() {
        "/" => Reply::ok("text/html", b"<title>page</title>"),
        _ => Reply::with_fields(200, &[("Content-Type", "application/zip")], &served),
    });
    let mut tab = tab();
    tab.downloads()
        .expect("a tab saves")
        .set_folder(folder.clone());
    tab.navigate(server.url("/"));
    shown(&mut tab);
    tab.navigate(server.url("/files/archive.zip"));
    let saved = folder.join("archive.zip");
    settle(&mut tab, |_| saved.exists());
    assert_eq!(std::fs::read(&saved).unwrap(), body);
    assert_eq!(tab.url(), Some(&server.url("/")), "the page shown stays");
    let notices = tab.downloads().unwrap().take_notices();
    assert_eq!(notices, ["Saving archive.zip", "Saved archive.zip"]);
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_frame_sandboxed_without_downloads_saves_nothing() {
    let folder = std::env::temp_dir().join(format!("mirel-tab-sandboxed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let server = TestServer::plain(|request| match request.target.as_str() {
        "/" => Reply::ok(
            "text/html",
            b"<iframe sandbox src=/files/blocked.zip></iframe>\
              <iframe sandbox='allow-downloads' src=/files/allowed.zip></iframe>",
        ),
        _ => Reply::with_fields(200, &[("Content-Type", "application/zip")], b"PK"),
    });
    let mut tab = tab();
    tab.downloads()
        .expect("a tab saves")
        .set_folder(folder.clone());
    tab.navigate(server.url("/"));
    let allowed = folder.join("allowed.zip");
    settle(&mut tab, |_| allowed.exists());
    thread::sleep(Duration::from_millis(200));
    settle(&mut tab, |_| true);
    assert!(!folder.join("blocked.zip").exists());
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_renderers_link_with_a_download_attribute_is_saved_by_the_browser() {
    let folder = std::env::temp_dir().join(format!("mirel-tab-attribute-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let server = TestServer::plain(|request| match request.target.as_str() {
        "/" => Reply::ok(
            "text/html",
            b"<body style='margin:0'><a href=/files/raw.txt download=kept.txt \
              style='display:block;height:40px'>save</a>",
        ),
        _ => Reply::ok("text/plain", b"raw"),
    });
    let mut tab = tab();
    tab.downloads()
        .expect("a tab saves")
        .set_folder(folder.clone());
    tab.navigate(server.url("/"));
    shown(&mut tab);
    tab.pointer_move(10.0, 20.0);
    tab.pointer_down(10.0, 20.0, Button::Primary, 1);
    tab.pointer_up(10.0, 20.0, Button::Primary, 1);
    let saved = folder.join("kept.txt");
    settle(&mut tab, |_| saved.exists());
    assert_eq!(std::fs::read(&saved).unwrap(), b"raw");
    assert_eq!(tab.url(), Some(&server.url("/")));
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn the_browsers_own_page_is_in_a_renderer_locked_to_it_and_talks_through_the_bridge() {
    // M37: about:downloads in a renderer of its own, locked Internal,
    // whose page's requests reach the browser and whose answers come
    // back.
    let mut tab = tab();
    tab.set_scripting(false);
    tab.navigate(crate::Url::parse(crate::internal::DOWNLOADS).unwrap());
    let mut asked = Vec::new();
    settle(&mut tab, |tab| {
        asked.extend(tab.take_devtools());
        !asked.is_empty()
    });
    assert!(asked[0].contains("downloads.list"), "{asked:?}");
    let locks: Vec<_> = tab.renderers().into_iter().map(|(_, lock)| lock).collect();
    assert_eq!(locks, [Some("internal".to_owned())]);
    let request = devtools::Request::parse(&asked[0]).unwrap();
    let going = devtools::Json::parse(
        "[{\"id\":1,\"name\":\"a.zip\",\"url\":\"https://a.test/a.zip\",\"received\":1,\
         \"total\":9,\"state\":\"in progress\",\"why\":null}]",
    )
    .unwrap();
    tab.devtools_send(devtools::result(request.id, going));
    settle(&mut tab, |tab| tab.title() == "Downloads (1 in progress)");
}

#[test]
fn a_tabs_requests_and_pages_take_the_contexts_languages() {
    // M37: the browser's client sends the settings' languages, and the
    // renderer's pages read them.
    let server = TestServer::plain(|_| {
        Reply::ok(
            "text/html",
            b"<script>document.title = navigator.languages.join()</script>",
        )
    });
    let context = crate::Context::new();
    context.update_settings(|settings| {
        settings.languages = vec!["de".to_owned(), "en".to_owned()];
    });
    let launcher = Arc::new(ThreadLauncher::with_fonts(fonts()));
    let mut tab = RemoteTab::in_context(launcher, fonts(), &context);
    tab.set_viewport(SIZE.0, SIZE.1);
    tab.set_scripting(true);
    tab.set_languages(context.settings().languages);
    tab.navigate(server.url("/"));
    settle(&mut tab, |tab| tab.title() == "de,en");
    let sent = server.requests()[0]
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("Accept-Language"))
        .map(|(_, value)| value.clone());
    assert_eq!(sent.as_deref(), Some("de,en;q=0.9"));
}

#[test]
fn the_tabs_of_a_context_share_its_connections() {
    // M38: the browser's clients of a profile's tabs share the context's
    // transport, so the second tab takes the first's idle connection.
    // An icon of the page's own, so that no `/favicon.ico` of the first
    // tab's is still on the connection as the second asks (CI's Linux
    // run found the second tab opening one of its own then).
    let server = serve("<link rel=icon href=\"data:,\"><title>t</title>");
    let context = crate::Context::new();
    let launcher = Arc::new(ThreadLauncher::with_fonts(fonts()));
    let mut first = RemoteTab::in_context(launcher.clone(), fonts(), &context);
    first.navigate(server.url("/"));
    settle(&mut first, |tab| *tab.load_state() == LoadState::Loaded);
    // Loaded may come before the response's connection is back in the
    // pool (CI's Linux run found the second tab opening its own then).
    settle(&mut first, |_| context.transport().idle_connections() == 1);
    let mut second = RemoteTab::in_context(launcher, fonts(), &context);
    second.navigate(server.url("/"));
    // Its page's own title too: its renderer may say its first, blank
    // document loaded after the navigation began (CI's Linux run found
    // the test ending before the second tab had asked).
    settle(&mut second, |tab| {
        *tab.load_state() == LoadState::Loaded && tab.title() == "t"
    });
    assert_eq!(server.requests().len(), 2, "a request a tab");
    assert_eq!(server.connections(), 1);
}

#[test]
fn a_renderers_reload_may_bypass_the_cache() {
    // M38: the tab asks its renderer for a reload bypassing the cache.
    let server = serve("<title>t</title>");
    let mut remote = tab();
    remote.navigate(server.url("/"));
    settle(&mut remote, |tab| *tab.load_state() == LoadState::Loaded);
    View::reload_bypassing_cache(&mut remote);
    settle(&mut remote, |_| {
        server
            .requests()
            .iter()
            .filter(|request| request.target == "/")
            .count()
            == 2
    });
    let last = server
        .requests()
        .into_iter()
        .rfind(|request| request.target == "/")
        .expect("the reload");
    assert_eq!(last.header("Cache-Control"), Some("no-cache"));
}

/// A launcher whose renderer, a real one, is given nothing after its
/// view until it has said that view's state: its empty first entry,
/// loaded, before the navigation the tab sent (the race CI's runners
/// met). A notice follows that state, so a tab that has the notice has
/// taken it; the rest goes once `release` hears. The first `plain`
/// renderers it starts are given everything as it comes.
struct Early {
    release: std::sync::Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    plain: std::sync::atomic::AtomicUsize,
}

impl Early {
    fn new(plain: usize) -> (Early, std::sync::mpsc::Sender<()>) {
        let (go, release) = std::sync::mpsc::channel();
        let early = Early {
            release: std::sync::Mutex::new(Some(release)),
            plain: plain.into(),
        };
        (early, go)
    }
}

impl Launcher for Early {
    fn launch(&self, _: u32) -> std::io::Result<Launched> {
        use std::sync::atomic::Ordering;
        use std::sync::mpsc;
        let plain = self
            .plain
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok();
        let release = match plain {
            true => None,
            false => Some(
                self.release
                    .lock()
                    .expect("one held renderer")
                    .take()
                    .expect("one held renderer"),
            ),
        };
        let ((browser_in, browser_out), (mut down_in, up_out)) = ipc::duplex();
        let ((mut from_renderer, to_renderer), (renderer_in, renderer_out)) = ipc::duplex();
        let breakers = [browser_out.breaker(), up_out.breaker()];
        thread::spawn(move || crate::renderer::run_with(renderer_in, renderer_out, Some(fonts())));
        let (said, heard) = mpsc::channel();
        thread::spawn(move || {
            let down = ipc::Sender::<ToRenderer>::new(to_renderer);
            let mut held = release.map(|release| (heard, release));
            while let Ok(Some(message)) = ipc::read_message::<ToRenderer>(&mut down_in) {
                let view = matches!(message, ToRenderer::CreateView { .. });
                let _ = down.send(&message);
                if view && let Some((heard, release)) = held.take() {
                    let _ = heard.recv_timeout(WAIT);
                    let _ = release.recv_timeout(WAIT);
                }
            }
        });
        thread::spawn(move || {
            let up = ipc::Sender::<ToBrowser>::new(up_out);
            let mut said = (!plain).then_some(said);
            while let Ok(Some(message)) = ipc::read_message::<ToBrowser>(&mut from_renderer) {
                let state = match &message {
                    ToBrowser::State { view, .. } => Some(*view),
                    _ => None,
                };
                let _ = up.send(&message);
                if let Some(view) = state
                    && let Some(said) = said.take()
                {
                    let _ = up.send(&ToBrowser::Notice {
                        view,
                        text: "said".into(),
                    });
                    let _ = said.send(());
                }
            }
        });
        Ok(Launched {
            from_renderer: Box::new(browser_in),
            to_renderer: Box::new(browser_out),
            log: None,
            process: Box::new(Broken(breakers)),
        })
    }
}

#[test]
fn a_new_views_state_before_its_navigation_is_not_the_tabs_load() {
    // Main's CI 45201820834: the tab took the empty entry's load for the
    // page's, and a reload asked then reloaded nothing.
    let server = serve("<title>t</title>");
    let (launcher, go) = Early::new(0);
    let mut remote = RemoteTab::new(Arc::new(launcher), fonts());
    remote.set_viewport(SIZE.0, SIZE.1);
    remote.navigate(server.url("/"));
    settle(&mut remote, |tab| tab.take_notice().is_some());
    assert_eq!(remote.load_state(), &LoadState::Loading);
    go.send(()).expect("the renderer waits");
    settle(&mut remote, |tab| *tab.load_state() == LoadState::Loaded);
    View::reload_bypassing_cache(&mut remote);
    settle(&mut remote, |_| {
        server
            .requests()
            .iter()
            .filter(|request| request.target == "/")
            .count()
            == 2
    });
}

#[test]
fn a_new_views_load_stopped_before_it_took_the_navigation_is_over() {
    // Its view may say nothing more: it said its blank loaded already.
    let server = serve("<title>t</title>");
    let (launcher, go) = Early::new(0);
    let mut remote = RemoteTab::new(Arc::new(launcher), fonts());
    remote.set_viewport(SIZE.0, SIZE.1);
    remote.navigate(server.url("/"));
    settle(&mut remote, |tab| tab.take_notice().is_some());
    remote.stop();
    go.send(()).expect("the renderer waits");
    settle(&mut remote, |tab| *tab.load_state() == LoadState::Loaded);
}

#[test]
fn a_page_restored_in_a_new_renderer_is_not_loaded_by_its_blank() {
    // The renderer gone, a reload restores the page in a new one, whose
    // view says its initial blank loaded before it takes the restore.
    let server = serve("<title>t</title>");
    let (launcher, go) = Early::new(1);
    let mut remote = RemoteTab::new(Arc::new(launcher), fonts());
    remote.set_viewport(SIZE.0, SIZE.1);
    remote.navigate(server.url("/"));
    settle(&mut remote, |tab| *tab.load_state() == LoadState::Loaded);
    remote.kill_renderer();
    settle(&mut remote, |tab| {
        *tab.load_state() == LoadState::Failed(LoadError::Lost)
    });
    remote.reload();
    settle(&mut remote, |tab| {
        tab.take_notice().as_deref() == Some("said")
    });
    assert_eq!(remote.load_state(), &LoadState::Loading);
    go.send(()).expect("the renderer waits");
    settle(&mut remote, |tab| *tab.load_state() == LoadState::Loaded);
    // The restore's may be the cache's; the reload's is the network's.
    let pages = || {
        server
            .requests()
            .iter()
            .filter(|request| request.target == "/")
            .count()
    };
    let before = pages();
    View::reload_bypassing_cache(&mut remote);
    settle(&mut remote, |_| pages() == before + 1);
}

#[test]
fn a_websocket_goes_through_the_browser_with_its_cookies_and_messages_in_pieces() {
    // Past the link's piece both ways (`MAX_CHUNK`).
    const BIG: usize = ipc::MAX_CHUNK * 2 + 1;
    let (heads, head) = std::sync::mpsc::channel();
    let (port, server) = net::test_server::sockets::serve_socket(None, move |seen, mut peer| {
        heads.send(seen).expect("the test waits");
        let (first, payload) = peer.frame();
        assert_eq!(first, 0x81);
        assert_eq!(payload.len(), BIG + 1);
        assert!(payload.iter().all(|&b| b == b'x'));
        let mut out = vec![0x82, 127];
        out.extend_from_slice(&(BIG as u64).to_be_bytes());
        out.extend(std::iter::repeat_n(7u8, BIG));
        peer.write(&out);
        peer.write(&[0x88, 0x02, 0x03, 0xe8]);
        let (first, _) = peer.frame();
        assert_eq!(first, 0x88);
        peer.shutdown();
    });
    let page = format!(
        "<script>const w = new WebSocket('ws://127.0.0.1:{port}/live'); w.binaryType = 'arraybuffer';\
         w.onopen = () => w.send('x'.repeat({BIG}) + 'x');\
         w.onmessage = (e) => console.log('message', e.data.byteLength, new Uint8Array(e.data)[{BIG} - 1]);\
         w.onclose = (e) => console.log('close', e.code, e.wasClean);</script>"
    );
    let server_page = TestServer::plain(move |_| {
        Reply::with_fields(
            200,
            &[("Content-Type", "text/html"), ("Set-Cookie", "session=1")],
            page.as_bytes(),
        )
    });
    let mut tab = tab();
    tab.set_scripting(true);
    tab.navigate(server_page.url("/"));
    shown(&mut tab);
    let mut lines = Vec::new();
    settle(&mut tab, |tab| {
        lines.extend(tab.take_console().into_iter().map(|e| e.text));
        lines.len() >= 2
    });
    server.join().unwrap();
    assert_eq!(
        lines,
        [format!("message {BIG} 7"), "close 1000 true".to_owned()]
    );
    let head = head.recv_timeout(WAIT).unwrap();
    // The browser's jar's cookie for the host, whatever its port.
    assert!(head.contains("\r\nCookie: session=1\r\n"), "{head}");
    assert!(head.starts_with("GET /live HTTP/1.1\r\n"), "{head}");
}

#[test]
fn a_tab_takes_a_bounded_share_of_its_renderers_messages_a_turn() {
    // The lead's ruling, 2026-11-26: a renderer flooding the browser keeps
    // no turn to itself; the tab takes a bounded share and is woken for
    // the rest.
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::process::Budget;

    let mut tab = tab();
    let woken = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&woken);
    tab.set_waker(Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
    }));
    let budget = Arc::new(Budget::default());
    let sender = tab.test_sender();
    for _ in 0..1000 {
        let held = budget.charge(16).expect("within its budget");
        let message = Box::new(ToBrowser::InputTaken { view: 0 });
        sender
            .send((99, super::Event::Message(message, held)))
            .expect("sent");
    }
    tab.run_tasks();
    let left = budget.untaken();
    assert!(
        (744..1000).contains(&left),
        "{left} of 1000 left after one turn"
    );
    assert!(woken.load(Ordering::SeqCst) >= 1, "woken for the rest");
    for _ in 0..10 {
        tab.run_tasks();
    }
    assert_eq!(budget.untaken(), 0, "all taken in later turns");
}

#[test]
fn a_hostile_renderers_untaken_messages_are_dropped_in_one_turn() {
    // The lead, 2026-11-26: a renderer ended as a bad message source is
    // heard no more; the thousands it sent before are dropped unread, not
    // taken 256 a turn ahead of its end.
    use super::process::Budget;

    let mut tab = tab();
    let budget = Arc::new(Budget::default());
    let sender = tab.test_sender();
    for _ in 0..1000 {
        let held = budget.charge(16).expect("within its budget");
        let message = Box::new(ToBrowser::FocusLeft { view: 0 });
        sender
            .send((99, super::Event::Message(message, held)))
            .expect("sent");
    }
    budget.end_as_hostile();
    tab.run_tasks();
    assert_eq!(budget.untaken(), 0, "all dropped in one turn");
}

#[test]
fn a_frames_damage_is_the_rows_the_renderer_sent_and_nothing_else_changed() {
    within(Duration::from_secs(20), frames_damage_is_the_rows_sent);
}

fn frames_damage_is_the_rows_sent() {
    // 2026-12-09: the window converts and presents the rows a frame says
    // changed. A clock ticking at the top of the page: each frame's
    // damage is a band about its text, and every row outside it is the
    // frame before's. The page never stops drawing, so not `shown`.
    let server = serve(
        "<body style='margin:0;font:16px serif'><p id=t style='margin:0'>0</p>\
         <div style='height:200px;background:#08f'></div>\
         <script>let n = 0; setInterval(() => \
         { document.getElementById('t').textContent = String(++n); }, 60);</script>",
    );
    let mut tab = tab();
    tab.set_scripting(true);
    tab.navigate(server.url("/"));
    let row = SIZE.0 as usize * 4;
    tab.frame_at(SIZE.0, SIZE.1, FrameTime::at(Duration::ZERO));
    settle(&mut tab, |tab| *tab.load_state() == LoadState::Loaded);
    let mut before = tab
        .frame_at(SIZE.0, SIZE.1, FrameTime::at(Duration::ZERO))
        .to_vec();
    let mut seen = 0;
    let began = Instant::now();
    while seen < 3 {
        assert!(began.elapsed() < WAIT, "the clock ticks in time");
        tab.poll_network();
        tab.run_tasks();
        if !tab.needs_frame() {
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        let (pixels, damage) = tab.frame_with_damage(SIZE.0, SIZE.1, FrameTime::at(Duration::ZERO));
        let pixels = pixels.to_vec();
        let Some(rows) = damage else {
            before = pixels;
            continue;
        };
        if pixels == before {
            assert!(
                rows.is_empty()
                    || rows.iter().all(|&(a, b)| {
                        pixels[a as usize * row..b as usize * row]
                            == before[a as usize * row..b as usize * row]
                    })
            );
            continue;
        }
        let covered = |y: usize| {
            rows.iter()
                .any(|&(a, b)| (a as usize..b as usize).contains(&y))
        };
        for y in 0..SIZE.1 as usize {
            if !covered(y) {
                assert_eq!(
                    pixels[y * row..(y + 1) * row],
                    before[y * row..(y + 1) * row],
                    "row {y} changed outside the damage {rows:?}"
                );
            }
        }
        // The first frames may still draw the blue box; a tick's damage
        // is its band once the box is there.
        let drawn = |frame: &[u8]| frame[100 * row..100 * row + 4] != [255; 4];
        if drawn(&before) {
            let height: u32 = rows.iter().map(|&(a, b)| b - a).sum();
            assert!(height < SIZE.1 / 4, "the damage is the frame: {rows:?}");
            seen += 1;
        }
        before = pixels;
    }
}

#[test]
fn a_frame_at_another_size_has_its_damage_not_known() {
    within(Duration::from_secs(20), frame_at_another_size_has_no_damage);
}

fn frame_at_another_size_has_no_damage() {
    // 2026-12-09: a frame the renderer drew at a new size changed what
    // it changed at the old one's rows and more; until one whole frame
    // at the new size is given, none says what changed.
    let server = serve("<body style='margin:0;background:#08f'><p>x</p>");
    let mut tab = tab();
    tab.navigate(server.url("/"));
    let _ = shown(&mut tab);
    let (_, damage) = tab.frame_with_damage(SIZE.0, SIZE.1, FrameTime::at(Duration::ZERO));
    assert_eq!(damage, Some(Vec::new()), "the same view at the same size");
    let wider = (SIZE.0 + 40, SIZE.1);
    tab.set_viewport(wider.0, wider.1);
    let (_, damage) = tab.frame_with_damage(wider.0, wider.1, FrameTime::at(Duration::ZERO));
    assert_eq!(damage, None, "not drawn at the new size yet");
    let mut whole = false;
    let began = Instant::now();
    while !whole {
        assert!(began.elapsed() < WAIT, "the renderer draws at the new size");
        tab.poll_network();
        tab.run_tasks();
        if !tab.needs_frame() {
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        let (pixels, damage) =
            tab.frame_with_damage(wider.0, wider.1, FrameTime::at(Duration::ZERO));
        assert_eq!(
            damage, None,
            "a frame at the new size, its damage not known"
        );
        // The new columns at the right are white until the renderer draws
        // them blue.
        let right = (wider.0 as usize - 1) * 4;
        whole = pixels.len() == (wider.0 * wider.1 * 4) as usize
            && pixels[right..right + 4] != [255; 4];
    }
    let (_, damage) = tab.frame_with_damage(wider.0, wider.1, FrameTime::at(Duration::ZERO));
    assert_eq!(damage, Some(Vec::new()), "known again after a whole frame");
}
