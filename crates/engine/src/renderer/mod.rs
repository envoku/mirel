//! A renderer (M34.1, docs/design/processes.md): the engines of one
//! site, run for the browser over a channel. [`run`] is a renderer's
//! whole life: the shell's `--renderer` gives it the process's standard
//! input and output, and the engine's tests a thread's pipes. It
//! answers the browser's hello, numbers its opaque origins from the
//! space its number gives, and serves the browser's orders until it is
//! told to end or its input ends.

use std::io::{Read, Write};
use std::sync::{Arc, mpsc};

/// How many times this renderer process's loop has turned: what the
/// site sweep asks of each renderer (`page.loop`), so that a wait that
/// never waits shows in its report, not in a CPU graph (a frame of no
/// size turned one 160,000 times a second, 2026-11-18). Each turn takes
/// a message or a due task or frame; one left alone turns rarely.
static LOOP_TURNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// [`LOOP_TURNS`]: none in a process that runs no renderer's loop.
pub(crate) fn loop_turns() -> u64 {
    LOOP_TURNS.load(std::sync::atomic::Ordering::Relaxed)
}

use crate::ipc::{self, IPC_VERSION, Sender, ToBrowser, ToRenderer};

mod host;
pub(crate) mod link;
mod workers;

use host::Host;
pub use host::MAX_SURFACE_PIXELS;
use link::Link;

/// The stack of the thread that compiles the bindings as a renderer
/// starts: room past the 1 MiB QuickJS's parser may use of it.
const BINDINGS_STACK: usize = 8 << 20;

/// Where renderer `process`'s opaque origins are numbered from: each
/// process its own space of 2^40, the browser's the first.
pub fn opaque_origins_of(process: u32) -> u64 {
    (u64::from(process) + 1) << 40
}

/// What the renderer's main thread is woken by.
/// The renderer's audio sink: its blocks sent to the browser, what was
/// played as the browser says.
pub(crate) struct BrowserSink(pub(crate) Arc<Link>);

impl crate::AudioSink for BrowserSink {
    fn write(&self, samples: &[f32]) {
        self.0.audio(samples);
    }

    fn played(&self) -> u64 {
        self.0.audio_played()
    }
}

/// Whether `input` is a pointer move that `next`, a move of the same
/// view's pointer, makes stale.
fn superseded(input: &Input, next: Option<&Input>) -> bool {
    let view_moved = |input: &Input| match input {
        Input::Message(message) => match **message {
            ToRenderer::Input {
                view,
                input: ipc::Input::PointerMove { .. },
            } => Some(view),
            _ => None,
        },
        _ => None,
    };
    view_moved(input).is_some_and(|view| next.and_then(view_moved) == Some(view))
}

enum Input {
    Message(Box<ToRenderer>),
    /// The browser's channel ended, or said what is no message.
    Closed(Option<String>),
    /// An engine has something to take: a fetch's result, a worker's
    /// message.
    Wake,
}

/// Runs a renderer over `input`, what the browser writes, and `output`,
/// what it reads, until the browser ends it. An error says why it ended
/// otherwise: a hello of another version, a message out of place, or a
/// channel that failed.
pub fn run(
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
) -> Result<(), String> {
    run_in(input, output, None, true)
}

/// [`run`], its views drawing with `fonts` rather than the system's: the
/// tests' bundled font.
pub fn run_with(
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    fonts: Option<text::FontCollection>,
) -> Result<(), String> {
    run_in(input, output, fonts, false)
}

/// [`run_with`]; with `sound`, the process's sound goes to the browser
/// (a renderer's own process: in a thread, as the tests run renderers,
/// the process's mixer is not the renderer's to take).
fn run_in(
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    fonts: Option<text::FontCollection>,
    sound: bool,
) -> Result<(), String> {
    // The bindings compiled while the renderer waits for its first page
    // (M35.12): every realm it makes reads them; one asked for first
    // waits for the compile rather than compiling again.
    let _ = std::thread::Builder::new()
        .name("renderer-bindings".to_owned())
        .stack_size(BINDINGS_STACK)
        .spawn(js::warm_bindings);
    let sender = Sender::<ToBrowser>::new(output);
    let link = Link::new(sender.clone());
    let (queue, inputs) = mpsc::channel();
    let closing = queue.clone();
    let waking = queue.clone();
    let (routing, ending) = (link.clone(), link.clone());
    ipc::spawn_reader::<ToRenderer, _>(
        "renderer-reader",
        input,
        move |message| match routing.route(message) {
            Ok(Some(message)) => {
                let _ = queue.send(Input::Message(Box::new(message)));
            }
            Ok(None) => {}
            Err(why) => {
                let _ = queue.send(Input::Closed(Some(why)));
            }
        },
        move |reason| {
            ending.close();
            let _ = closing.send(Input::Closed(reason.map(|reason| reason.to_string())));
        },
    )
    .map_err(|error| format!("no reader thread: {error}"))?;

    let first = loop {
        match inputs.recv() {
            Ok(Input::Message(message)) => break *message,
            Ok(Input::Wake) => {}
            Ok(Input::Closed(None)) | Err(_) => return Ok(()),
            Ok(Input::Closed(Some(why))) => return Err(why),
        }
    };
    match first {
        ToRenderer::Hello { version, process } if version == IPC_VERSION => {
            net::start_opaque_origins_at(opaque_origins_of(process));
            sender
                .send(&ToBrowser::Hello {
                    version: IPC_VERSION,
                })
                .map_err(|_| "the browser is gone".to_owned())?;
        }
        ToRenderer::Hello { version, .. } => {
            return Err(format!("a hello of version {version}, not {IPC_VERSION}"));
        }
        message => return Err(format!("{message:?} before the hello")),
    }

    // The renderer's sound goes to the browser (M40, D37).
    if sound {
        crate::audio_output::set_audio_sink(Arc::new(BrowserSink(link.clone())));
    }
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let _ = waking.send(Input::Wake);
    });
    let mut host = Host::new(link, fonts, wake);
    loop {
        LOOP_TURNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let first = match host.wait() {
            Some(wait) => match inputs.recv_timeout(wait) {
                Ok(input) => Some(input),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            },
            None => match inputs.recv() {
                Ok(input) => Some(input),
                Err(_) => return Ok(()),
            },
        };
        // What came meanwhile is taken before the views' turn. A pointer
        // move the next message moves on again in the same view is
        // dropped, as a browser coalesces the moves of a frame: a page
        // slower than the pointer handles where it is, not each place it
        // was, and does not fall behind its input.
        let mut batch: std::collections::VecDeque<Input> = first.into_iter().collect();
        loop {
            batch.extend(std::iter::from_fn(|| inputs.try_recv().ok()));
            let Some(input) = batch.pop_front() else {
                break;
            };
            if superseded(&input, batch.front()) {
                continue;
            }
            match input {
                Input::Message(message) => {
                    if !host.handle(*message)? {
                        return Ok(());
                    }
                }
                Input::Wake => {}
                Input::Closed(None) => return Ok(()),
                Input::Closed(Some(why)) => return Err(why),
            }
        }
        host.turn();
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, superseded};
    use crate::ipc::{self, ToRenderer};

    fn at(view: u32, input: ipc::Input) -> Input {
        Input::Message(Box::new(ToRenderer::Input { view, input }))
    }

    fn moved(view: u32, x: f32) -> Input {
        at(view, ipc::Input::PointerMove { x, y: 0.0 })
    }

    #[test]
    fn a_move_gives_way_only_to_the_same_views_next_move() {
        assert!(superseded(&moved(1, 1.0), Some(&moved(1, 2.0))));
        assert!(!superseded(&moved(1, 1.0), Some(&moved(2, 2.0))));
        assert!(!superseded(&moved(1, 1.0), None));
        assert!(!superseded(&moved(1, 1.0), Some(&Input::Wake)));
        let leave = at(1, ipc::Input::PointerLeave {});
        assert!(!superseded(&moved(1, 1.0), Some(&leave)));
        assert!(!superseded(&leave, Some(&moved(1, 1.0))));
    }
}
