//! The browser's relay to the GPU process (M41 step 1, D38): it starts
//! the GPU process at a renderer's first request, forwards each
//! renderer's batches stamped with the renderer's number, which it
//! alone gives, and each reply to its renderer. It reads nothing else of
//! them. A renderer the GPU process refused is refused its next message,
//! and so killed; a GPU process that ends loses every renderer's GPU,
//! and another starts at the next request, [`MAX_GPU_RESTARTS`] times in
//! [`RESTART_WINDOW`], after which the GPU is off for the session.
//!
//! A GPU process that leaves a batch unanswered is watched (G256): one
//! stuck in its driver, at the loader's turn, or in work that does not
//! end holds every renderer's GPU. Past [`GPU_HANG`] of the browser's
//! waking time without a batch handled, it is ended, as a crash would end
//! it, unless it used the CPU in the last look, which lets it be to
//! [`GPU_HANG_CAP`]. Time the machine slept is not counted: a look that
//! comes far later than it was due lets go of what was waited.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::awake::{LOOK_EVERY, Looks, SLEPT_AFTER};
use super::process::{HELLO_TIMEOUT, Launcher, RendererProcess, Serve};
use crate::gpu::wire::{self, FromGpu, GPU_VERSION, Reply, ToGpu};
use crate::ipc::{self, Bytes, Sender, ToBrowser, ToRenderer};

/// How many times the GPU process may start in [`RESTART_WINDOW`].
pub const MAX_GPU_RESTARTS: usize = 3;

/// The window [`MAX_GPU_RESTARTS`] counts starts in.
pub const RESTART_WINDOW: Duration = Duration::from_secs(5 * 60);

/// How long the GPU process may leave a batch unanswered, the machine
/// awake, before the watch looks whether it works on it (Chrome's GPU
/// watchdog waits about as long).
pub const GPU_HANG: Duration = Duration::from_secs(10);

/// The longest it may, working or not.
pub const GPU_HANG_CAP: Duration = Duration::from_secs(30);

/// The CPU time it uses in a look's interval that says it works.
const WORKING_CPU: Duration = Duration::from_millis(10);

/// The watch's times and clock: [`Watch::default`]'s, or the tests'.
#[derive(Clone)]
pub struct Watch {
    /// How often it looks.
    pub tick: Duration,
    /// [`GPU_HANG`].
    pub hang: Duration,
    /// [`GPU_HANG_CAP`].
    pub cap: Duration,
    /// A look this long after the last says the machine slept (or the
    /// watch was held): what was waited is let go.
    pub slept: Duration,
    /// The time now.
    pub clock: Arc<dyn Fn() -> Instant + Send + Sync>,
}

impl Default for Watch {
    fn default() -> Watch {
        Watch {
            tick: LOOK_EVERY,
            hang: GPU_HANG,
            cap: GPU_HANG_CAP,
            slept: SLEPT_AFTER,
            clock: Arc::new(Instant::now),
        }
    }
}

/// The GPU process, while it runs.
struct Running {
    sender: Sender<ToGpu>,
    /// Shared with its sender, which kills it when it reads none of
    /// what it is sent.
    process: Arc<Mutex<Box<dyn RendererProcess>>>,
    /// Its number among the starts, so that its reader's end is told
    /// apart from a later process's.
    generation: u64,
}

#[derive(Default)]
struct State {
    running: Option<Running>,
    generation: u64,
    /// When it last started, the latest last.
    starts: VecDeque<Instant>,
    /// Why the GPU is off for the session, once it is.
    off: Option<String>,
    /// Where each renderer that asked hears its replies.
    renderers: HashMap<u32, Sender<ToRenderer>>,
    /// The renderers the GPU process refused, and why.
    refused: HashMap<u32, String>,
    /// The renderers whose GPU was lost and who have not asked since.
    lost: HashSet<u32>,
    /// The batches sent the GPU process that it has not said it handled.
    pending: u64,
    /// The waking time since it last handled one, while some are pending.
    waited: Duration,
    /// Its CPU time at the watch's last look.
    cpu: Option<Duration>,
    /// Whether the watch said it lets a working process be.
    let_be: bool,
}

pub struct GpuRelay {
    launcher: Arc<dyn Launcher>,
    fallback_only: bool,
    state: Arc<Mutex<State>>,
    watch: Watch,
}

fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A batch of one [`Reply::Lost`], as the GPU process would send it.
fn lost(why: &str) -> ToRenderer {
    ToRenderer::Gpu {
        bytes: Bytes(wire::replies(&[Reply::Lost {
            why: why.to_owned(),
        }])),
    }
}

impl GpuRelay {
    pub fn new(launcher: Arc<dyn Launcher>, fallback_only: bool) -> Arc<GpuRelay> {
        GpuRelay::watched(launcher, fallback_only, Watch::default())
    }

    /// [`GpuRelay::new`], its GPU process watched by `watch`.
    pub fn watched(
        launcher: Arc<dyn Launcher>,
        fallback_only: bool,
        watch: Watch,
    ) -> Arc<GpuRelay> {
        Arc::new(GpuRelay {
            launcher,
            fallback_only,
            state: Arc::default(),
            watch,
        })
    }

    /// Starts the GPU process off the caller's thread, if it does not
    /// run, so that its backends, instance and adapter are made before a
    /// page asks (about 1.6 s on this machine's GPU, which a page's first
    /// WebGL context waited for): the lead's ruling of 2026-11-24. Quiet
    /// when it cannot: a page's first request starts it then, as before.
    pub fn warm(self: &Arc<Self>) {
        if self.running() {
            return;
        }
        let relay = self.clone();
        let _ = std::thread::Builder::new()
            .name("gpu-warm".to_owned())
            .spawn(move || {
                let mut state = lock(&relay.state);
                let _ = relay.sender(&mut state);
            });
    }

    /// Renderer `renderer` is gone: its objects in the GPU process go.
    pub fn renderer_gone(&self, renderer: u32) {
        let mut state = lock(&self.state);
        state.renderers.remove(&renderer);
        state.refused.remove(&renderer);
        state.lost.remove(&renderer);
        if let Some(running) = &state.running {
            let _ = running.sender.send(&ToGpu::Gone { client: renderer });
        }
    }

    /// Whether the GPU process runs.
    pub fn running(&self) -> bool {
        lock(&self.state).running.is_some()
    }

    /// Ends the GPU process, as a crash would (the tests').
    pub fn kill(&self) {
        if let Some(running) = lock(&self.state).running.as_mut() {
            lock(&running.process).kill();
        }
    }

    /// The GPU process, started if it does not run: its sender, or why
    /// there is none.
    fn sender(&self, state: &mut State) -> Result<Sender<ToGpu>, String> {
        if let Some(running) = &state.running {
            return Ok(running.sender.clone());
        }
        if let Some(why) = &state.off {
            return Err(why.clone());
        }
        let now = Instant::now();
        while state
            .starts
            .front()
            .is_some_and(|start| now.duration_since(*start) > RESTART_WINDOW)
        {
            state.starts.pop_front();
        }
        if state.starts.len() >= MAX_GPU_RESTARTS {
            let why = format!("the GPU process ended {MAX_GPU_RESTARTS} times");
            state.off = Some(why.clone());
            return Err(why);
        }
        state.starts.push_back(now);
        let launched = self
            .launcher
            .launch_gpu()
            .map_err(|error| format!("no GPU process: {error}"))?;
        let process = Arc::new(Mutex::new(launched.process));
        let unread = process.clone();
        let sender: Sender<ToGpu> = Sender::queued(
            "gpu-writer",
            launched.to_renderer,
            super::process::MOST_UNREAD_BYTES,
            move || lock(&unread).kill(),
        )
        .map_err(|error| {
            lock(&process).kill();
            format!("no writer to the GPU process: {error}")
        })?;
        state.generation += 1;
        let generation = state.generation;
        let (hello, heard) = std::sync::mpsc::channel();
        let shared = self.state.clone();
        let ended = self.state.clone();
        let read = ipc::spawn_reader::<FromGpu, _>(
            "gpu-relay",
            launched.from_renderer,
            {
                let mut said_hello = false;
                move |message| {
                    if !said_hello {
                        said_hello = true;
                        let _ = hello.send(matches!(
                            message,
                            FromGpu::Hello { version } if version == GPU_VERSION
                        ));
                        return;
                    }
                    deliver(&shared, message);
                }
            },
            move |_| end(&ended, generation),
        );
        if let Err(error) = read {
            lock(&process).kill();
            return Err(format!("no reader of the GPU process: {error}"));
        }
        let _ = sender.send(&ToGpu::Hello {
            version: GPU_VERSION,
            fallback_only: self.fallback_only,
        });
        if heard.recv_timeout(HELLO_TIMEOUT) != Ok(true) {
            lock(&process).kill();
            return Err("the GPU process did not answer its hello".to_owned());
        }
        state.running = Some(Running {
            sender: sender.clone(),
            process,
            generation,
        });
        state.pending = 0;
        state.waited = Duration::ZERO;
        state.cpu = None;
        state.let_be = false;
        let watched = self.state.clone();
        let watch = self.watch.clone();
        let _ = std::thread::Builder::new()
            .name("gpu-watch".to_owned())
            .spawn(move || watch_over(&watched, generation, &watch));
        Ok(sender)
    }
}

/// Watches the GPU process of `generation` until it ends: one that has
/// left a batch unanswered past `watch.hang` of waking time, idle in the
/// last look or past `watch.cap`, is ended.
fn watch_over(state: &Mutex<State>, generation: u64, watch: &Watch) {
    let began = (watch.clock)();
    let mut looks = Looks::new(watch.slept);
    looks.look(Duration::ZERO);
    loop {
        std::thread::sleep(watch.tick);
        let gap = looks.look((watch.clock)().saturating_duration_since(began));
        let mut state = lock(state);
        let state = &mut *state;
        let Some(running) = state
            .running
            .as_ref()
            .filter(|running| running.generation == generation)
        else {
            return;
        };
        if state.pending == 0 {
            state.waited = Duration::ZERO;
            state.cpu = None;
            continue;
        }
        let cpu = lock(&running.process).cpu_time();
        let working = matches!(
            (state.cpu, cpu),
            (Some(before), Some(now)) if now.saturating_sub(before) >= WORKING_CPU
        );
        state.cpu = cpu;
        // Far later than due: the machine slept, or the watch was held.
        // What was waited is let go, and the wait begins again.
        let Some(gap) = gap else {
            state.waited = Duration::ZERO;
            continue;
        };
        state.waited += gap;
        if state.waited < watch.hang {
            continue;
        }
        if working && state.waited < watch.cap {
            if !state.let_be {
                state.let_be = true;
                eprintln!(
                    "the GPU process has left a batch unanswered {} s, at work: let be",
                    state.waited.as_secs()
                );
            }
            continue;
        }
        eprintln!(
            "the GPU process left a batch unanswered {} s, {}: ended",
            state.waited.as_secs(),
            if working {
                "at work past the cap"
            } else {
                "idle"
            }
        );
        lock(&running.process).kill();
        return;
    }
}

/// A message of the GPU process's, for its renderer.
fn deliver(state: &Mutex<State>, message: FromGpu) {
    let mut state = lock(state);
    match message {
        FromGpu::Client { client, bytes } => {
            if let Some(renderer) = state.renderers.get(&client) {
                let _ = renderer.send(&ToRenderer::Gpu { bytes });
            }
        }
        FromGpu::Bad { client, why } => {
            if let Some(renderer) = state.renderers.get(&client) {
                let _ = renderer.send(&lost(&why));
            }
            state.refused.insert(client, why);
        }
        // A batch handled: the wait begins again.
        FromGpu::Done { .. } => {
            state.pending = state.pending.saturating_sub(1);
            state.waited = Duration::ZERO;
            state.let_be = false;
        }
        // A second hello is no reply to anyone.
        FromGpu::Hello { .. } => {}
    }
}

/// The GPU process of `generation` ended: every renderer that asked
/// loses its GPU.
fn end(state: &Mutex<State>, generation: u64) {
    let mut state = lock(state);
    if state
        .running
        .as_ref()
        .is_none_or(|running| running.generation != generation)
    {
        return;
    }
    state.running = None;
    state.pending = 0;
    state.waited = Duration::ZERO;
    let numbers: Vec<u32> = state.renderers.keys().copied().collect();
    for number in numbers {
        if let Some(renderer) = state.renderers.get(&number) {
            let _ = renderer.send(&lost("the GPU process ended"));
        }
        state.lost.insert(number);
    }
}

impl Serve for GpuRelay {
    fn serve(
        &self,
        renderer: u32,
        message: ToBrowser,
        reply: &Sender<ToRenderer>,
    ) -> Result<Option<ToBrowser>, String> {
        let ToBrowser::Gpu { bytes } = message else {
            return Ok(Some(message));
        };
        let mut state = lock(&self.state);
        if let Some(why) = state.refused.get(&renderer) {
            return Err(format!("the GPU process refused it: {why}"));
        }
        // A renderer that lost its GPU starts again with nothing: what it
        // asks of objects it had is refused by the new process.
        state.lost.remove(&renderer);
        state.renderers.insert(renderer, reply.clone());
        let sender = match self.sender(&mut state) {
            Ok(sender) => sender,
            Err(why) => {
                let _ = reply.send(&lost(&why));
                return Ok(None);
            }
        };
        if sender
            .send(&ToGpu::Client {
                client: renderer,
                bytes,
            })
            .is_err()
        {
            let _ = reply.send(&lost("the GPU process ended"));
        } else {
            // Sent: the watch waits for its handling.
            state.pending += 1;
        }
        Ok(None)
    }
}
