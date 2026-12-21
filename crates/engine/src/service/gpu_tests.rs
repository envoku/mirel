//! The browser's relay to the GPU process (M41 step 1, D38), over a GPU
//! process run as a thread.

use std::io::BufReader;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};

use std::time::{Duration, Instant};

use super::process::{Launched, Launcher, Serve, ThreadLauncher};
use super::{GpuRelay, MAX_GPU_RESTARTS, Watch};
use crate::gpu::wire::{self, FromGpu, GPU_VERSION, Reply, Request, ToGpu};
use crate::ipc::{self, Bytes, PipeReader, Sender, ToBrowser, ToRenderer};

/// A launcher of GPU processes as threads, counting them.
#[derive(Default)]
struct Counting {
    threads: ThreadLauncher,
    started: AtomicUsize,
}

impl Launcher for Counting {
    fn launch(&self, number: u32) -> std::io::Result<Launched> {
        self.threads.launch(number)
    }

    fn launch_gpu(&self) -> std::io::Result<Launched> {
        self.started.fetch_add(1, Ordering::Relaxed);
        self.threads.launch_gpu()
    }
}

/// A renderer as the relay sees it: where its replies go, and what it
/// hears.
struct Renderer {
    number: u32,
    sender: Sender<ToRenderer>,
    heard: mpsc::Receiver<ToRenderer>,
}

impl Renderer {
    fn new(number: u32) -> Renderer {
        let (writer, reader) = ipc::pipe();
        // What it hears, read on a thread, so that a reply that never
        // comes fails the test rather than holding it.
        let (heard, hear) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader: BufReader<PipeReader> = BufReader::new(reader);
            while let Ok(Some(message)) = ipc::read_message::<ToRenderer>(&mut reader) {
                let _ = heard.send(message);
            }
        });
        Renderer {
            number,
            sender: Sender::new(writer),
            heard: hear,
        }
    }

    /// Sends `requests` through the relay.
    fn ask(&self, relay: &GpuRelay, requests: &[Request]) -> Result<Option<ToBrowser>, String> {
        let message = ToBrowser::Gpu {
            bytes: Bytes(wire::requests(requests)),
        };
        relay.serve(self.number, message, &self.sender)
    }

    /// The replies of the next batch it hears.
    fn hear(&mut self) -> Vec<Reply> {
        match self.heard.recv_timeout(std::time::Duration::from_secs(30)) {
            Ok(ToRenderer::Gpu { bytes }) => wire::read_replies(&bytes.0).expect("a batch"),
            other => panic!("not a batch: {other:?}"),
        }
    }
}

fn adapter(call: u32, id: u32) -> Request {
    Request::RequestAdapter {
        call,
        id,
        power: 0,
        fallback: false,
    }
}

fn relay() -> (Arc<GpuRelay>, Arc<Counting>) {
    let launcher = Arc::new(Counting::default());
    (GpuRelay::new(launcher.clone(), false), launcher)
}

#[test]
fn the_relay_starts_the_gpu_process_and_carries_each_renderers_batches() {
    let (relay, launcher) = relay();
    assert!(!relay.running());
    let mut first = Renderer::new(1);
    let mut second = Renderer::new(2);
    // Not a GPU message: given back.
    let other = relay.serve(
        1,
        ToBrowser::Audio {
            samples: Bytes(Vec::new()),
        },
        &first.sender,
    );
    assert!(matches!(other, Ok(Some(ToBrowser::Audio { .. }))));
    assert!(!relay.running());
    assert_eq!(first.ask(&relay, &[adapter(1, 1)]), Ok(None));
    assert!(relay.running());
    assert!(matches!(
        &first.hear()[..],
        [Reply::Adapter { call: 1, .. }]
    ));
    // The second renderer's object numbers are its own: the relay stamps
    // each batch with the renderer's number.
    assert_eq!(second.ask(&relay, &[adapter(4, 1)]), Ok(None));
    assert!(matches!(
        &second.hear()[..],
        [Reply::Adapter { call: 4, .. }]
    ));
    assert_eq!(launcher.started.load(Ordering::Relaxed), 1);
}

#[test]
fn a_renderer_the_gpu_process_refuses_loses_its_gpu_and_is_refused_by_the_relay() {
    let (relay, _) = relay();
    let mut renderer = Renderer::new(7);
    renderer.ask(&relay, &[Request::Drop { id: 3 }]).unwrap();
    let [Reply::Lost { why }] = &renderer.hear()[..] else {
        panic!("not lost");
    };
    assert_eq!(why, "object 3 dropped, which it does not have");
    // Its next message is refused, which kills it.
    let refused = renderer.ask(&relay, &[adapter(1, 1)]);
    assert_eq!(
        refused,
        Err("the GPU process refused it: object 3 dropped, which it does not have".to_owned())
    );
    // Another renderer is served.
    let mut other = Renderer::new(8);
    other.ask(&relay, &[adapter(1, 1)]).unwrap();
    assert!(matches!(&other.hear()[..], [Reply::Adapter { .. }]));
    // Gone, its number is forgotten.
    relay.renderer_gone(7);
    let mut again = Renderer::new(7);
    again.ask(&relay, &[adapter(2, 1)]).unwrap();
    assert!(matches!(
        &again.hear()[..],
        [Reply::Adapter { call: 2, .. }]
    ));
}

#[test]
fn a_gpu_process_that_ends_loses_every_renderers_gpu_and_three_ends_turn_it_off() {
    let (relay, launcher) = relay();
    let mut first = Renderer::new(1);
    let mut second = Renderer::new(2);
    for start in 1..=MAX_GPU_RESTARTS {
        first.ask(&relay, &[adapter(1, 1)]).unwrap();
        first.hear();
        second.ask(&relay, &[adapter(1, 1)]).unwrap();
        second.hear();
        assert_eq!(launcher.started.load(Ordering::Relaxed), start);
        relay.kill();
        for renderer in [&mut first, &mut second] {
            let [Reply::Lost { why }] = &renderer.hear()[..] else {
                panic!("not lost");
            };
            assert_eq!(why, "the GPU process ended");
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while relay.running() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    // A fourth start within the window is not made: the GPU is off.
    first.ask(&relay, &[adapter(1, 1)]).unwrap();
    let [Reply::Lost { why }] = &first.hear()[..] else {
        panic!("not lost");
    };
    assert_eq!(
        why,
        &format!("the GPU process ended {MAX_GPU_RESTARTS} times")
    );
    assert_eq!(launcher.started.load(Ordering::Relaxed), MAX_GPU_RESTARTS);
}

#[test]
fn without_a_gpu_process_a_renderer_hears_its_gpu_lost() {
    // A launcher with no GPU process.
    let relay = GpuRelay::new(Arc::new(NoGpu), false);
    let mut renderer = Renderer::new(1);
    renderer.ask(&relay, &[adapter(1, 1)]).unwrap();
    let [Reply::Lost { why }] = &renderer.hear()[..] else {
        panic!("not lost");
    };
    assert!(why.starts_with("no GPU process"), "{why}");
}

struct NoGpu;

impl Launcher for NoGpu {
    fn launch(&self, _: u32) -> std::io::Result<Launched> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

#[test]
fn a_renderers_page_reaches_the_gpu_process_through_the_browser() {
    // The whole way (M41, D38): a page's WebGPU in a renderer, its
    // requests relayed by the browser to a GPU process (threads here),
    // the answers back to the page.
    use std::time::{Duration, Instant};

    use net::test_server::{Reply as Served, TestServer};

    use crate::view::View;

    let fonts = || {
        text::FontCollection::from_bytes(text::TEST_FONT.to_vec(), 0)
            .expect("the bundled font parses")
    };
    let page = TestServer::plain(|_| {
        Served::ok(
            "text/html",
            br#"<script>(async () => {
  const adapter = await navigator.gpu.requestAdapter();
  if (adapter === null) { console.log('no adapter'); return; }
  const device = await adapter.requestDevice();
  const buffer = device.createBuffer({size: 8, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST});
  device.queue.writeBuffer(buffer, 0, new Uint32Array([41, 42]));
  await buffer.mapAsync(GPUMapMode.READ);
  console.log('read ' + Array.from(new Uint32Array(buffer.getMappedRange())).join(','));
})().then(() => console.log('done'), (e) => console.log('failed ' + e));</script>"#,
        )
    });
    let launcher = Arc::new(Counting {
        threads: ThreadLauncher::with_fonts(fonts()),
        started: AtomicUsize::new(0),
    });
    let mut tab = super::RemoteTab::new(launcher.clone(), fonts());
    tab.set_scripting(true);
    tab.navigate(page.url("/"));
    let began = Instant::now();
    let mut lines = Vec::new();
    while !lines
        .iter()
        .any(|l: &String| l == "done" || l.starts_with("failed"))
    {
        assert!(began.elapsed() < Duration::from_secs(30), "{lines:?}");
        tab.poll_network();
        tab.run_tasks();
        lines.extend(tab.take_console().into_iter().map(|entry| entry.text));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(launcher.started.load(Ordering::Relaxed), 1);
    if lines[0] == "no adapter" {
        eprintln!("no adapter here: the page's buffer is not checked");
        return;
    }
    assert_eq!(lines, ["read 41,42", "done"]);
}

/// A GPU process, as a thread, that says hello and then says it handled
/// each batch only when the test lets it, with the CPU time the test
/// says: one stuck, one at work, one slow (G256).
struct Stalling {
    started: AtomicUsize,
    /// What lets the GPU process now running say a batch handled.
    release: std::sync::Mutex<Option<mpsc::Sender<()>>>,
    cpu: Arc<dyn Fn() -> Option<Duration> + Send + Sync>,
}

struct StallingProcess {
    breakers: [ipc::PipeBreaker; 2],
    cpu: Arc<dyn Fn() -> Option<Duration> + Send + Sync>,
}

impl super::process::RendererProcess for StallingProcess {
    fn kill(&mut self) {
        for breaker in &self.breakers {
            breaker.break_pipe();
        }
    }

    fn id(&self) -> u32 {
        0
    }

    fn exit_code(&mut self) -> Option<i64> {
        None
    }

    fn cpu_time(&self) -> Option<Duration> {
        (self.cpu)()
    }
}

impl Stalling {
    fn new(cpu: Arc<dyn Fn() -> Option<Duration> + Send + Sync>) -> Arc<Stalling> {
        Arc::new(Stalling {
            started: AtomicUsize::new(0),
            release: std::sync::Mutex::new(None),
            cpu,
        })
    }

    /// Lets the GPU process running say one batch handled.
    fn release(&self) {
        if let Some(release) = self.release.lock().unwrap().as_ref() {
            let _ = release.send(());
        }
    }
}

impl Launcher for Stalling {
    fn launch(&self, _: u32) -> std::io::Result<Launched> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    fn launch_gpu(&self) -> std::io::Result<Launched> {
        self.started.fetch_add(1, Ordering::Relaxed);
        let ((browser_in, browser_out), (gpu_in, gpu_out)) = ipc::duplex();
        let breakers = [browser_out.breaker(), gpu_out.breaker()];
        let (release, released) = mpsc::channel::<()>();
        *self.release.lock().unwrap() = Some(release);
        std::thread::spawn(move || {
            let mut from = BufReader::new(gpu_in);
            let to: Sender<FromGpu> = Sender::new(gpu_out);
            while let Ok(Some(message)) = ipc::read_message::<ToGpu>(&mut from) {
                match message {
                    ToGpu::Hello { .. } => {
                        let _ = to.send(&FromGpu::Hello {
                            version: GPU_VERSION,
                        });
                    }
                    ToGpu::Client { client, .. } => {
                        if released.recv().is_err() {
                            return;
                        }
                        let _ = to.send(&FromGpu::Done { client });
                    }
                    ToGpu::Gone { .. } => {}
                }
            }
        });
        Ok(Launched {
            from_renderer: Box::new(browser_in),
            to_renderer: Box::new(browser_out),
            log: None,
            process: Box::new(StallingProcess {
                breakers,
                cpu: self.cpu.clone(),
            }),
        })
    }
}

/// A watch of the tests' times, on `clock`. Every time a test checks
/// against the watch's bounds is at least a second and at least three
/// times from the bound, whichever is more (the lead's rule of
/// 2026-12-11, after CI's macOS runner ran a sleep 100 ms long): a time
/// t checked short of a bound B has B >= max(t + 1 s, 3t), one checked
/// past it has t >= max(B + 1 s, 3B).
fn quick_watch(clock: Arc<dyn Fn() -> Instant + Send + Sync>) -> Watch {
    Watch {
        tick: Duration::from_millis(20),
        hang: Duration::from_millis(1200),
        cap: Duration::from_secs(11),
        slept: Duration::from_secs(1),
        clock,
    }
}

/// How long a test waits for the watch to end a GPU process it should.
const ENDS_WITHIN: Duration = Duration::from_secs(30);

/// Whether the relay's GPU process still runs `after` from now.
fn running_after(relay: &GpuRelay, after: Duration) -> bool {
    std::thread::sleep(after);
    relay.running()
}

/// Waits for the relay's GPU process to end, up to `most`.
fn ends_within(relay: &GpuRelay, most: Duration) -> bool {
    let deadline = Instant::now() + most;
    while relay.running() {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

#[test]
fn a_gpu_process_that_leaves_a_batch_unanswered_idle_is_ended_and_started_again() {
    // G256: one stuck in its driver holds every renderer's GPU; past the
    // watch's bound, idle, it is ended as a crash would end it.
    let launcher = Stalling::new(Arc::new(|| Some(Duration::from_millis(5))));
    let relay = GpuRelay::watched(launcher.clone(), false, quick_watch(Arc::new(Instant::now)));
    let mut renderer = Renderer::new(1);
    renderer.ask(&relay, &[adapter(1, 1)]).unwrap();
    assert!(relay.running());
    assert!(
        running_after(&relay, Duration::from_millis(200)),
        "ended before its bound"
    );
    assert!(ends_within(&relay, ENDS_WITHIN), "never ended");
    let [Reply::Lost { why }] = &renderer.hear()[..] else {
        panic!("not lost");
    };
    assert_eq!(why, "the GPU process ended");
    // Its next request starts another.
    renderer.ask(&relay, &[adapter(2, 1)]).unwrap();
    assert!(relay.running());
    assert_eq!(launcher.started.load(Ordering::Relaxed), 2);
    launcher.release();
}

#[test]
fn a_gpu_process_at_work_is_let_be_to_the_cap() {
    // One whose CPU time grows works on what it was sent: let be past
    // the bound, ended at the cap.
    let used = Arc::new(AtomicUsize::new(0));
    let cpu = {
        let used = used.clone();
        Arc::new(move || {
            Some(Duration::from_millis(
                50 * used.fetch_add(1, Ordering::Relaxed) as u64,
            ))
        })
    };
    let launcher = Stalling::new(cpu);
    let relay = GpuRelay::watched(launcher.clone(), false, quick_watch(Arc::new(Instant::now)));
    let renderer = Renderer::new(1);
    renderer.ask(&relay, &[adapter(1, 1)]).unwrap();
    // Past the bound (1.2 s), short of the cap (11 s): let be.
    assert!(
        running_after(&relay, Duration::from_millis(3600)),
        "ended at work"
    );
    assert!(ends_within(&relay, ENDS_WITHIN), "never ended at the cap");
    launcher.release();
}

#[test]
fn a_gpu_process_waited_on_across_the_machines_sleep_is_not_ended() {
    // A laptop asleep an hour with a batch out: the hour is no wait.
    let slept = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let clock = {
        let slept = slept.clone();
        let began = Instant::now();
        Arc::new(move || {
            began + began.elapsed() + Duration::from_secs(slept.load(Ordering::Relaxed))
        })
    };
    let launcher = Stalling::new(Arc::new(|| Some(Duration::from_millis(5))));
    let relay = GpuRelay::watched(launcher.clone(), false, quick_watch(clock));
    let renderer = Renderer::new(1);
    renderer.ask(&relay, &[adapter(1, 1)]).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    slept.store(3600, Ordering::Relaxed);
    assert!(
        running_after(&relay, Duration::from_millis(200)),
        "ended for the hour asleep"
    );
    // Answered then, it is not ended at all.
    launcher.release();
    assert!(
        running_after(&relay, Duration::from_millis(600)),
        "ended once answered"
    );
}

#[test]
fn a_gpu_process_that_answers_slowly_but_within_its_bound_is_never_ended() {
    // Each batch handled in less than the bound, the wait begins again
    // at each: four seconds of them, past three bounds, never ended.
    // Each is answered 50 ms after it is sent, more than a second short
    // of the bound: 200 ms of 300 was too near it on CI's macOS runner,
    // whose sleeps run long (CI 48760939551).
    let launcher = Stalling::new(Arc::new(|| Some(Duration::from_millis(5))));
    let relay = GpuRelay::watched(launcher.clone(), false, quick_watch(Arc::new(Instant::now)));
    let renderer = Renderer::new(1);
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(4) {
        renderer.ask(&relay, &[adapter(1, 1)]).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        launcher.release();
        assert!(relay.running(), "ended though it answered");
    }
    assert_eq!(launcher.started.load(Ordering::Relaxed), 1);
}
