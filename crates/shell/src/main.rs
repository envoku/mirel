//! The shell: the crate that talks to the OS for windows, input and
//! the clipboard; `net` alone opens connections and reads resources by
//! URL.
//!
//! Owns the window, the event loop, and the present pipeline (winit +
//! softbuffer). What the window shows and what input does to it is the
//! session's (`session.rs`): the toolbar above the page, the status
//! bubble over it, and the keys (`keys.rs`), the pointer, the input
//! method and the clipboard made calls on the engine and the toolbar
//! (M15, docs/design/navigation.md). This file takes winit's events into
//! the session's own types, presents its frames, and gives the window
//! the title, the pointer's shape and the input method's state the
//! session asks for. Each frame is drawn for the time on the shell's
//! clock (M13.4), and a frame is asked for only when the session wants
//! one: after input that changed something, or while a scroll animates.
//!
//! It runs as `mirel-browser [URL or path]` (M14, docs/design/net.md,
//! "The shell"): an argument naming an existing file loads that file,
//! and any other goes through the address field's rules; with none,
//! `about:mirel` shows with the address field focused (M15). The
//! user's preferences that pages may ask about (M20.3) come from the
//! command line where it gives them, and otherwise from the system:
//! the colour scheme from the window's theme, as it changes, and
//! reduced motion from `platform`, read again when the window regains
//! the focus, since no event says it changed. With
//! `--print-to-pdf <path>` it opens no window: it loads the page,
//! waits for it, prints it to the file and exits (M20.4), as the
//! reference browser's headless mode does. Each
//! finished fetch wakes the event loop with a user event, on which the
//! engine takes what arrived; a load the command line asked for that
//! fails shows the engine's error page, and is reported on standard
//! error.
//!
//! The same executable is each renderer (M34, docs/design/processes.md):
//! `--renderer <number>` runs it as one, for the browser that started it,
//! `--gpu` as the GPU process (M41, D38), and `--check-processes` starts
//! renderers as the browser does and says what became of them.
//! `--sweep-site <URL> --sweep-out <dir>` is the site sweep's capture
//! of one site (`sweep.rs`), with no window.

// `unsafe` in the platform module alone (M33.5), which allows it.
#![deny(unsafe_code)]

mod audio;
mod crashes;
mod devtools;
mod internal;
mod journey;
mod keys;
mod platform;
mod processes;
mod session;
mod startup;
#[cfg(not(feature = "single-process"))]
mod sweep;
mod windows;

use std::cell::RefCell;
use std::ffi::OsString;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use engine::address::Address;
use engine::{
    ColorScheme, Engine, FRAME_BUDGET, FrameTime, LoadState, Preferences, PrintOptions, Profile,
    Url, View,
};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{
    ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, StartCause, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::NamedKey;
use winit::window::{CursorIcon, Theme, Window, WindowId};

use keys::{Key, Modifiers, Platform};
use session::{Button, Clipboard, Session, Shape};
use windows::{Contexts, Kept};

/// Window configuration.
const WINDOW_WIDTH: u32 = 1280;
const WINDOW_HEIGHT: u32 = 800;

/// The user event a finished fetch wakes the event loop with.
#[derive(Debug, Clone, Copy)]
struct NetworkWake;

/// One of the browser's windows (M37): the OS's window, its surface, and
/// the session it shows, of the context that keeps `kept`.
///
/// The window lives behind an `Arc` because softbuffer's `Context` and
/// `Surface` each hold their own handle to it (raw-window-handle 0.6
/// provides the impls for `Arc<T>`).
struct Slot<V: View> {
    window: Option<Arc<Window>>,
    context: Option<softbuffer::Context<Arc<Window>>>,
    surface: Option<softbuffer::Surface<Arc<Window>, Arc<Window>>>,
    /// The size the surface was last given.
    surface_size: SurfaceSize,
    session: Session<V>,
    /// What the window was last given, so that it is given only what
    /// changed.
    shown: Shown,
    /// The window's theme, when the system says it.
    theme: Option<Theme>,
    /// When the last frame began.
    drawn: Option<Instant>,
    /// The last frame presented, when, and its size: kept while a
    /// journey runs, for its frames to be compared with what the
    /// screen showed.
    presented: Option<(Instant, u32, u32, Vec<u32>)>,
    kept: Kept,
}

/// What makes the session of a new window, in a context keeping what
/// [`Kept`] says.
type NewWindow<V> = Box<dyn FnMut(engine::Context, &Kept, &Contexts) -> Session<V>>;

/// The browser application: its windows, each a session (M37); the
/// contexts they share; and what makes a new one's session.
struct Browser<V: View> {
    /// A journey being driven through the first window (2026-11-27).
    journey: Option<journey::Driver>,
    slots: Vec<Slot<V>>,
    /// The clock frames are drawn by and clicks counted on: the time
    /// since the browser began.
    start: Instant,
    /// The preferences the command line gave.
    asked: Asked,
    contexts: Contexts,
    new_window: NewWindow<V>,
}

/// The size a surface was last given: it is given another only when
/// the window's changes, since a resize makes its buffers again.
#[derive(Debug, Default)]
struct SurfaceSize(Option<(NonZeroU32, NonZeroU32)>);

impl SurfaceSize {
    /// Whether the surface is to be resized to `size`, which it is
    /// taken to have from now on.
    fn wants(&mut self, size: (NonZeroU32, NonZeroU32)) -> bool {
        if self.0 == Some(size) {
            return false;
        }
        self.0 = Some(size);
        true
    }
}

/// The window's state the session decides.
#[derive(Debug, Default, PartialEq)]
struct Shown {
    title: String,
    shape: Option<Shape>,
    /// Whether the input method is on, and where the caret is.
    ime: Option<Option<(i32, i32, u32, u32)>>,
}

impl<V: View> Slot<V> {
    fn new(session: Session<V>, kept: Kept) -> Slot<V> {
        Slot {
            window: None,
            context: None,
            surface: None,
            surface_size: SurfaceSize::default(),
            session,
            shown: Shown::default(),
            theme: None,
            drawn: None,
            presented: None,
            kept,
        }
    }

    /// Gives the session the user's preferences as they now stand.
    fn read_preferences(&mut self, asked: Asked) {
        let preferences = preferences(asked, self.theme, platform::reduced_motion());
        self.session.set_preferences(preferences);
    }

    /// Opens the slot's OS window, with its surface; why not, if it
    /// could not be.
    fn open(&mut self, event_loop: &ActiveEventLoop, asked: Asked) -> Result<(), String> {
        let mut attributes = Window::default_attributes()
            .with_title(self.session.title())
            .with_inner_size(PhysicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT))
            .with_resizable(true);
        // A journey's window is the browser's, drawn and presented as
        // ever, off the user's screen: not minimized, which hides its
        // pages (2026-11-27).
        if JOURNEY_WINDOW.load(std::sync::atomic::Ordering::Relaxed) {
            attributes = attributes.with_position(PhysicalPosition::new(-3000, 0));
        }
        let window = event_loop
            .create_window(attributes)
            .map_err(|e| format!("window creation failed: {e}"))?;
        startup::mark("window");
        let window = Arc::new(window);
        let context = softbuffer::Context::new(window.clone())
            .map_err(|e| format!("softbuffer context creation failed: {e}"))?;
        let surface = softbuffer::Surface::new(&context, window.clone())
            .map_err(|e| format!("softbuffer surface creation failed: {e}"))?;
        let size = window.inner_size();
        self.session
            .set_scale(window.scale_factor() as f32, size.width, size.height);
        self.theme = window.theme();
        self.read_preferences(asked);
        self.context = Some(context);
        self.surface = Some(surface);
        self.surface_size = SurfaceSize::default();
        self.window = Some(window.clone());
        self.update();
        window.request_redraw();
        Ok(())
    }

    /// Renders one frame and presents it, then draws ahead in the time
    /// the frame's budget leaves (M19.4). Failures skip the frame
    /// (logged) rather than taking the process down.
    fn draw(&mut self, start: Instant) {
        let began = Instant::now();
        self.drawn = Some(began);
        let Some(window) = self.window.as_ref() else {
            return;
        };
        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        let size = window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return; // Zero-sized window (e.g. minimized).
        };
        if self.surface_size.wants((w, h))
            && let Err(e) = surface.resize(w, h)
        {
            self.surface_size = SurfaceSize::default();
            eprintln!("surface resize failed: {e}");
            return;
        }
        match surface.buffer_mut() {
            Ok(mut buffer) => {
                let time = FrameTime::at(start.elapsed());
                // The buffer holds the frame presented before unless it
                // is new: only what changed since is converted and
                // presented (2026-12-09).
                let fresh = buffer.age() == 0;
                let damage =
                    self.session
                        .draw_window(size.width, size.height, time, &mut buffer, fresh);
                if JOURNEY_WINDOW.load(std::sync::atomic::Ordering::Relaxed) {
                    self.presented =
                        Some((Instant::now(), size.width, size.height, buffer.to_vec()));
                }
                let presented = match damage {
                    session::Damage::All => buffer.present(),
                    session::Damage::Rects(rects) => {
                        let rects: Vec<softbuffer::Rect> = rects
                            .iter()
                            .filter_map(|&[x, y, w, h]| {
                                Some(softbuffer::Rect {
                                    x,
                                    y,
                                    width: NonZeroU32::new(w)?,
                                    height: NonZeroU32::new(h)?,
                                })
                            })
                            .collect();
                        buffer.present_with_damage(&rects)
                    }
                };
                if let Err(e) = presented {
                    eprintln!("present failed: {e}");
                }
                startup::presented(self.session.has_page_frame());
                self.session.draw_ahead(began + FRAME_BUDGET);
            }
            Err(e) => eprintln!("buffer acquisition failed: {e}"),
        }
    }

    /// Gives the window what the session now asks for — its title, the
    /// pointer's shape, the input method — and asks for a frame when
    /// the session wants one; prints what is to be reported.
    fn update(&mut self) {
        for report in self.session.take_reports() {
            eprintln!("mirel-browser: {report}");
        }
        let Some(window) = self.window.clone() else {
            return;
        };
        if self.session.title() != self.shown.title {
            self.shown.title = self.session.title().to_owned();
            window.set_title(&self.shown.title);
        }
        let shape = self.session.shape();
        if self.shown.shape != Some(shape) {
            self.shown.shape = Some(shape);
            window.set_cursor_visible(shape != Shape::Page(engine::Cursor::None));
            window.set_cursor(match shape {
                Shape::Arrow => CursorIcon::Default,
                Shape::Hand => CursorIcon::Pointer,
                Shape::Text => CursorIcon::Text,
                Shape::Page(cursor) => cursor_icon(cursor),
            });
        }
        // The session's CSS pixels as the window's device pixels.
        let scale = self.session.scale();
        let ime = self.session.ime_area().map(|(x, y, w, h)| {
            let (x, y, w, h) = (x * scale, y * scale, w * scale, h * scale);
            (
                x.round() as i32,
                y.round() as i32,
                w.ceil().max(1.0) as u32,
                h.ceil() as u32,
            )
        });
        let before = self.shown.ime.replace(ime);
        if before.is_none_or(|before| before.is_some() != ime.is_some()) {
            window.set_ime_allowed(ime.is_some());
        }
        if let Some((x, y, w, h)) = ime
            && before != Some(ime)
        {
            window.set_ime_cursor_area(PhysicalPosition::new(x, y), PhysicalSize::new(w, h));
        }
        if self.session.needs_frame() && frame_due(self.drawn, Instant::now()).is_none() {
            window.request_redraw();
        }
    }
}

impl<V: View> Browser<V> {
    fn new(
        first: Session<V>,
        kept: Kept,
        contexts: Contexts,
        new_window: NewWindow<V>,
        asked: Asked,
        start: Instant,
    ) -> Self {
        Browser {
            journey: None,
            slots: vec![Slot::new(first, kept)],
            start,
            asked,
            contexts,
            new_window,
        }
    }

    /// Opens the windows the windows asked for (M37): each in the
    /// context its request names, one of those open or one made.
    fn open_asked(&mut self, event_loop: &ActiveEventLoop) {
        let mut asked = Vec::new();
        for (index, slot) in self.slots.iter_mut().enumerate() {
            for request in slot.session.take_window_requests() {
                asked.push((index, request, slot.kept.clone()));
            }
        }
        for (index, request, of) in asked {
            if self.slots.len() >= windows::MAX_WINDOWS {
                self.slots[index].session.tell(format!(
                    "The browser holds at most {} windows",
                    windows::MAX_WINDOWS
                ));
                continue;
            }
            let (kept, context) = match self.contexts.open_for(&request, &of) {
                Ok(opened) => opened,
                Err(why) => {
                    self.slots[index]
                        .session
                        .tell(format!("No window was opened: {why}"));
                    continue;
                }
            };
            give_downloads_folder(&context);
            let session = (self.new_window)(context, &kept, &self.contexts);
            let mut slot = Slot::new(session, kept);
            match slot.open(event_loop, self.asked) {
                Ok(()) => self.slots.push(slot),
                Err(why) => {
                    eprintln!("mirel-browser: {why}");
                    self.let_go(slot);
                }
            }
        }
    }

    /// Closes the windows whose sessions asked to close: the context of
    /// the last of a profile's is written out and let go of.
    fn close_asked(&mut self) {
        let mut index = 0;
        while index < self.slots.len() {
            if self.slots[index].session.wants_close() {
                let slot = self.slots.remove(index);
                self.let_go(slot);
            } else {
                index += 1;
            }
        }
    }

    /// Lets go of the window `slot`: when it was the last of its
    /// context's, what changed is written, and a download under way in
    /// it ends.
    fn let_go(&mut self, mut slot: Slot<V>) {
        if let Some(context) = self.contexts.closed(&slot.kept) {
            if let Err(e) = slot.session.flush_profile() {
                eprintln!("mirel-browser: the profile was not written: {e}");
            }
            context.downloads().cancel_all();
        }
    }

    /// Shares [`session::MAX_ALL_RENDERERS`] among the windows.
    fn share_renderers(&mut self) {
        let budget = session::MAX_ALL_RENDERERS / self.slots.len().max(1);
        for slot in &mut self.slots {
            slot.session.set_renderer_budget(budget);
        }
    }

    /// The window of `id`.
    fn slot(&mut self, id: WindowId) -> Option<&mut Slot<V>> {
        self.slots
            .iter_mut()
            .find(|slot| slot.window.as_ref().is_some_and(|window| window.id() == id))
    }
}

/// When a frame the page wants may be drawn, if not now: a frame's
/// budget after the last began, sixty a second as a display shows them,
/// since a software surface presents at once, with no vertical sync to
/// wait on (M31: a light page's animation frames came 270 a second).
fn frame_due(drawn: Option<Instant>, now: Instant) -> Option<Instant> {
    drawn
        .map(|drawn| drawn + FRAME_BUDGET)
        .filter(|&due| due > now)
}

impl<V: View> ApplicationHandler<NetworkWake> for Browser<V> {
    /// The time a session asked to be woken at has come (M22.3): the
    /// end of an animation's delay, which wants a frame.
    fn new_events(&mut self, _event_loop: &ActiveEventLoop, cause: StartCause) {
        if let StartCause::ResumeTimeReached { .. } = cause {
            for slot in &self.slots {
                if let Some(window) = &slot.window {
                    window.request_redraw();
                }
            }
        }
    }

    /// Opens and closes the windows asked for, runs each window's tasks
    /// that are due (M26), then waits for the next event, or, when no
    /// session wants a frame now but one will at a time, or has a task
    /// due later, until then: an animation waiting out its delay draws
    /// no frame before it ends, and a timer runs when it is due. The
    /// browser ends with its last window (M37).
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.open_asked(event_loop);
        self.close_asked();
        if self.slots.is_empty() {
            event_loop.exit();
            return;
        }
        self.share_renderers();
        let mut at: Option<Duration> = None;
        for slot in &mut self.slots {
            slot.session.tick();
            slot.update();
            // A frame wanted now waits for the next tick.
            let next = match slot.session.needs_frame() {
                true => frame_due(slot.drawn, Instant::now()).map(|due| due - self.start),
                false => slot.session.next_frame_at(),
            };
            let next = match (next, slot.session.next_task_at()) {
                (Some(frame), Some(task)) => Some(frame.min(task)),
                (frame, task) => frame.or(task),
            };
            at = match (at, next) {
                (Some(at), Some(next)) => Some(at.min(next)),
                (at, next) => at.or(next),
            };
        }
        // A journey's next step, through the first window.
        if let Some(driver) = &mut self.journey
            && let Some(slot) = self.slots.first_mut()
            && slot.window.is_some()
        {
            let mut steered = Steered {
                slot,
                start: self.start,
            };
            if let Some(wake) = driver.tick(&mut steered) {
                let wake = wake.saturating_duration_since(self.start);
                at = Some(at.map_or(wake, |at| at.min(wake)));
            }
            slot.update();
            if let Some(window) = &slot.window {
                window.request_redraw();
            }
            if driver.finished() {
                event_loop.exit();
                return;
            }
        }
        let flow = match at {
            Some(at) => ControlFlow::WaitUntil(self.start + at),
            None => ControlFlow::Wait,
        };
        event_loop.set_control_flow(flow);
    }

    /// A fetch finished: each window's views take what arrived.
    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _wake: NetworkWake) {
        for slot in &mut self.slots {
            slot.session.network();
            slot.update();
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let asked = self.asked;
        for slot in &mut self.slots {
            if slot.window.is_some() {
                continue; // Already running (e.g. resume after suspend).
            }
            if let Err(why) = slot.open(event_loop, asked) {
                eprintln!("{why}");
                event_loop.exit();
                return;
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let (start, asked) = (self.start, self.asked);
        let Some(slot) = self.slot(id) else {
            return;
        };
        let Some(window) = slot.window.clone() else {
            return;
        };
        match event {
            // The window closes; the browser with its last (M37).
            WindowEvent::CloseRequested => {
                slot.session.close_window();
                self.close_asked();
                if self.slots.is_empty() {
                    event_loop.exit();
                }
                return;
            }
            WindowEvent::RedrawRequested => slot.draw(start),
            WindowEvent::Resized(size) => {
                if let (Some(w), Some(h)) =
                    (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
                    && let Some(surface) = slot.surface.as_mut()
                    && slot.surface_size.wants((w, h))
                    && let Err(e) = surface.resize(w, h)
                {
                    slot.surface_size = SurfaceSize::default();
                    eprintln!("surface resize failed: {e}");
                }
                slot.session.resized(size.width, size.height);
                window.request_redraw();
            }
            // The window moved to a display of another scale, or the
            // display's changed (M32.4); its new size comes as a resize.
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                let size = window.inner_size();
                slot.session
                    .set_scale(scale_factor as f32, size.width, size.height);
                window.request_redraw();
            }
            WindowEvent::ThemeChanged(theme) => {
                slot.theme = Some(theme);
                slot.read_preferences(asked);
            }
            WindowEvent::Focused(focused) => {
                slot.session.set_window_focus(focused);
                if focused {
                    slot.read_preferences(asked);
                }
            }
            // Covered or minimized: the page is hidden (M26).
            WindowEvent::Occluded(occluded) => {
                slot.session.set_hidden(occluded);
                window.request_redraw();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                let state = modifiers.state();
                slot.session.modifiers(Modifiers {
                    shift: state.shift_key(),
                    ctrl: state.control_key(),
                    alt: state.alt_key(),
                    logo: state.super_key(),
                });
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let page = page_key(&event);
                match event.state {
                    ElementState::Pressed => {
                        slot.session.key_down(key_of(&event.logical_key), page);
                    }
                    ElementState::Released => slot.session.key_up(page),
                }
            }
            WindowEvent::Ime(ime) => match ime {
                Ime::Preedit(text, _) => slot.session.preedit(&text),
                Ime::Commit(text) => slot.session.commit(&text),
                Ime::Enabled | Ime::Disabled => slot.session.preedit(""),
            },
            WindowEvent::MouseWheel { delta, .. } => {
                // Positive deltas reveal content above (the content
                // moves down), so the scroll offset decreases; and to
                // the left likewise.
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(columns, lines) => {
                        (-columns * session::LINE_PX, -lines * session::LINE_PX)
                    }
                    // Device pixels, taken as CSS pixels by the scale.
                    MouseScrollDelta::PixelDelta(p) => {
                        let scale = slot.session.scale();
                        (-p.x as f32 / scale, -p.y as f32 / scale)
                    }
                };
                slot.session.wheel_both(dx, dy);
            }
            WindowEvent::CursorMoved { position, .. } => {
                slot.session
                    .pointer_moved(position.x as f32, position.y as f32);
            }
            WindowEvent::CursorLeft { .. } => slot.session.pointer_left(),
            WindowEvent::MouseInput { state, button, .. } => {
                let button = match button {
                    MouseButton::Left => Button::Left,
                    MouseButton::Middle => Button::Middle,
                    MouseButton::Right => Button::Right,
                    MouseButton::Back => Button::Back,
                    MouseButton::Forward => Button::Forward,
                    _ => Button::Other,
                };
                match state {
                    ElementState::Pressed => slot.session.press(button, start.elapsed()),
                    ElementState::Released => slot.session.release(button),
                }
            }
            _ => return,
        }
        slot.update();
    }
}

/// Whether the window is a journey's, placed off the user's screen.
static JOURNEY_WINDOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A journey's parsed steps, from `main` to the window that drives them.
type Journeyed = (journey::Asked, journey::Parsed);

thread_local! {
    static JOURNEYED: RefCell<Option<Journeyed>> = const { RefCell::new(None) };
}

/// A window steered by a journey: its session given input as the
/// window's events give it, its pages asked by the inspector.
struct Steered<'a, V: View> {
    slot: &'a mut Slot<V>,
    start: Instant,
}

impl<V: View> Steered<'_, V> {
    /// The page's part of a window's pixels: below the tab strip and
    /// the toolbar.
    fn page_of(&self, width: u32, height: u32, mut pixels: Vec<u32>) -> journey::Pixels {
        let scale = self.slot.session.scale();
        let top = ((self.slot.session.page_top() * scale).round() as u32).min(height);
        let page = pixels.split_off((top * width) as usize);
        journey::Pixels {
            width,
            height: height - top,
            scale,
            pixels: page.into_iter().map(|p| p & 0x00ff_ffff).collect(),
        }
    }
}

impl<V: View> journey::Driven for Steered<'_, V> {
    fn navigate(&mut self, url: &str) {
        self.slot.session.journey_navigate(url);
    }

    fn new_tab(&mut self, url: &str) {
        let url = Url::parse(url).ok();
        self.slot.session.new_tab(url, true);
    }

    fn switch_to(&mut self, index: usize) -> ::devtools::Json {
        self.slot.session.switch_to(index);
        ::devtools::Json::object(
            self.slot
                .session
                .switched()
                .iter()
                .map(|&(part, ms)| (part, ::devtools::Json::from((ms * 10.0).round() / 10.0))),
        )
    }

    fn ask(&mut self, id: u64, expression: &str) {
        self.slot.session.journey_ask(id, expression);
    }

    fn answers(&mut self) -> Vec<(u64, Result<::devtools::Json, String>)> {
        self.slot.session.journey_answers()
    }

    fn click(&mut self, x: f32, y: f32) {
        let session = &mut self.slot.session;
        let scale = session.scale();
        let top = session.page_top();
        session.pointer_moved(x * scale, (y + top) * scale);
        session.press(Button::Left, self.start.elapsed());
        session.release(Button::Left);
    }

    fn type_text(&mut self, text: &str) {
        self.slot.session.commit(text);
    }

    fn key(&mut self, name: &str) {
        let (shell, code) = match name {
            "Enter" => (Some(Key::Enter), "Enter"),
            "Tab" => (Some(Key::Tab), "Tab"),
            "Escape" => (Some(Key::Escape), "Escape"),
            "ArrowDown" => (Some(Key::Down), "ArrowDown"),
            "ArrowUp" => (Some(Key::Up), "ArrowUp"),
            "Backspace" => (Some(Key::Backspace), "Backspace"),
            _ => (None, ""),
        };
        let page = engine::Key {
            key: name.to_owned(),
            code: code.to_owned(),
            location: 0,
            repeat: false,
            text: (name == "Enter").then(|| "\r".to_owned()),
        };
        self.slot.session.key_down(shell, page.clone());
        self.slot.session.key_up(page);
    }

    fn scroll(&mut self, dy: f32) {
        self.slot.session.wheel_both(0.0, dy);
    }

    fn pixels(&mut self) -> Option<journey::Pixels> {
        let size = self.slot.window.as_ref()?.inner_size();
        let (width, height) = (size.width, size.height);
        let mut pixels = vec![0u32; width as usize * height as usize];
        self.slot.session.draw(
            width,
            height,
            FrameTime::at(self.start.elapsed()),
            &mut pixels,
        );
        Some(self.page_of(width, height, pixels))
    }

    fn presented(&mut self) -> Option<(journey::Pixels, Instant)> {
        let (at, width, height, pixels) = self.slot.presented.clone()?;
        Some((self.page_of(width, height, pixels), at))
    }

    fn shot(&mut self) -> Option<Vec<u8>> {
        let size = self.slot.window.as_ref()?.inner_size();
        let (width, height) = (size.width, size.height);
        let mut pixels = vec![0u32; width as usize * height as usize];
        self.slot.session.draw(
            width,
            height,
            FrameTime::at(self.start.elapsed()),
            &mut pixels,
        );
        let rgba: Vec<u8> = pixels
            .iter()
            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255])
            .collect();
        canvas::encode_png(&rgba, width, height)
    }

    fn errors(&mut self) -> Vec<String> {
        self.slot.session.journey_errors()
    }

    fn requests(&mut self) -> f64 {
        self.slot.session.journey_requests()
    }

    fn drawn_since(&mut self, at: Instant) -> bool {
        self.slot.drawn.is_some_and(|drawn| drawn > at) && self.slot.session.has_page_frame()
    }
}

/// The OS's cursor for a page's `cursor` (M26.4); `none` hides it.
fn cursor_icon(cursor: engine::Cursor) -> CursorIcon {
    use engine::Cursor;
    match cursor {
        Cursor::Auto | Cursor::Default | Cursor::None => CursorIcon::Default,
        Cursor::ContextMenu => CursorIcon::ContextMenu,
        Cursor::Help => CursorIcon::Help,
        Cursor::Pointer => CursorIcon::Pointer,
        Cursor::Progress => CursorIcon::Progress,
        Cursor::Wait => CursorIcon::Wait,
        Cursor::Cell => CursorIcon::Cell,
        Cursor::Crosshair => CursorIcon::Crosshair,
        Cursor::Text => CursorIcon::Text,
        Cursor::VerticalText => CursorIcon::VerticalText,
        Cursor::Alias => CursorIcon::Alias,
        Cursor::Copy => CursorIcon::Copy,
        Cursor::Move => CursorIcon::Move,
        Cursor::NoDrop => CursorIcon::NoDrop,
        Cursor::NotAllowed => CursorIcon::NotAllowed,
        Cursor::Grab => CursorIcon::Grab,
        Cursor::Grabbing => CursorIcon::Grabbing,
        Cursor::EResize => CursorIcon::EResize,
        Cursor::NResize => CursorIcon::NResize,
        Cursor::NeResize => CursorIcon::NeResize,
        Cursor::NwResize => CursorIcon::NwResize,
        Cursor::SResize => CursorIcon::SResize,
        Cursor::SeResize => CursorIcon::SeResize,
        Cursor::SwResize => CursorIcon::SwResize,
        Cursor::WResize => CursorIcon::WResize,
        Cursor::EwResize => CursorIcon::EwResize,
        Cursor::NsResize => CursorIcon::NsResize,
        Cursor::NeswResize => CursorIcon::NeswResize,
        Cursor::NwseResize => CursorIcon::NwseResize,
        Cursor::ColResize => CursorIcon::ColResize,
        Cursor::RowResize => CursorIcon::RowResize,
        Cursor::AllScroll => CursorIcon::AllScroll,
        Cursor::ZoomIn => CursorIcon::ZoomIn,
        Cursor::ZoomOut => CursorIcon::ZoomOut,
    }
}

/// What the command line says of the user's preferences.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Asked {
    /// `--prefers-color-scheme light|dark`.
    color_scheme: Option<ColorScheme>,
    /// `--prefers-reduced-motion`: less motion, whatever the system says.
    reduced_motion: bool,
}

/// The user's preferences: what the command line `asked`, and else what
/// the system says, the window's `theme` and `reduced_motion`, and else
/// no preference.
fn preferences(asked: Asked, theme: Option<Theme>, reduced_motion: Option<bool>) -> Preferences {
    let system = theme.map(|theme| match theme {
        Theme::Light => ColorScheme::Light,
        Theme::Dark => ColorScheme::Dark,
    });
    Preferences {
        color_scheme: asked.color_scheme.or(system).unwrap_or_default(),
        reduced_motion: asked.reduced_motion || reduced_motion.unwrap_or(false),
    }
}

/// How long `--print-to-pdf` waits for the page to load before it
/// prints what there is.
const PRINT_LOAD_LIMIT: Duration = Duration::from_secs(60);

/// `--print-to-pdf`: loads `start`, or `about:mirel`, with no window,
/// waits until it has loaded or failed, or for [`PRINT_LOAD_LIMIT`], and
/// prints it to `path` by the default print options; gives the exit
/// status, zero when the file is written. A page that failed to load
/// prints as the error page the window would show. It keeps nothing
/// but in a profile the command line names (M28), as the reference
/// browser's headless mode does.
fn print_to_pdf(
    start: Option<Url>,
    asked: Asked,
    scripts: bool,
    compat: bool,
    keep: &Keep,
    path: &Path,
) -> i32 {
    let mut engine = match Engine::new() {
        Ok(engine) => engine,
        Err(e) => {
            eprintln!("mirel-browser: engine initialization failed: {e}");
            return 1;
        }
    };
    let keep = if *keep == Keep::Default {
        &Keep::Nothing
    } else {
        keep
    };
    if let Some(why) = open_profile(&mut engine, keep, None) {
        eprintln!("mirel-browser: {why}");
    }
    engine.set_preferences(preferences(asked, None, platform::reduced_motion()));
    engine.set_scripting(scripts);
    engine.set_compat_user_agent(compat);
    let (wake, woken) = mpsc::channel();
    engine.set_waker(move || {
        // A receiver gone has nothing to wake.
        let _ = wake.send(());
    });
    let url = start.unwrap_or_else(|| Url::parse("about:mirel").expect("about:mirel parses"));
    engine.navigate(url);
    let deadline = Instant::now() + PRINT_LOAD_LIMIT;
    while *engine.load_state() == LoadState::Loading {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            eprintln!(
                "mirel-browser: the page has not loaded in {} s; printing what there is",
                PRINT_LOAD_LIMIT.as_secs()
            );
            break;
        }
        let _ = woken.recv_timeout(left.min(Duration::from_millis(100)));
        engine.poll_network();
        engine.run_tasks();
        session::print_console(&mut engine);
    }
    if let LoadState::Failed(error) = engine.load_state() {
        eprintln!("mirel-browser: {error}");
    }
    let pdf = match engine.print(&PrintOptions::default()) {
        Ok(pdf) => pdf,
        Err(e) => {
            eprintln!("mirel-browser: {e}");
            return 1;
        }
    };
    if let Err(e) = engine.flush_profile() {
        eprintln!("mirel-browser: the profile was not written: {e}");
    }
    match std::fs::write(path, pdf) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("mirel-browser: {}: {e}", path.display());
            1
        }
    }
}

/// Gives `engine` the profile `keep` names, `default` for the
/// platform's place (M28, docs/design/storage.md). What went wrong, to
/// say: the engine then keeps nothing this run, and a profile it could
/// not open is left as it is.
/// Where the dumps of renderers' crashes go (M34.4): beside the profile
/// kept, `default` when the command line names none; nowhere when
/// nothing is kept.
#[cfg(not(feature = "single-process"))]
fn crash_folder(keep: &Keep, default: Option<PathBuf>) -> Option<PathBuf> {
    match keep {
        Keep::Nothing => None,
        Keep::In(dir) => crashes::beside(dir),
        Keep::Default => default.and_then(|dir| crashes::beside(&dir)),
    }
}

/// A profile read, and the directory it is in; `None` when nothing is
/// kept; or why there is none, as the browser says it.
type ReadProfile = Result<Option<(PathBuf, Profile)>, String>;

/// Gives `engine` the profile `keep` names, `default` the place for it
/// when the command line names none; why there is none, if there is not.
fn open_profile(engine: &mut impl View, keep: &Keep, default: Option<PathBuf>) -> Option<String> {
    use_profile(engine, read_profile(keep, default))
}

/// Reads the profile `keep` names, `default` the place for it when the
/// command line names none.
fn read_profile(keep: &Keep, default: Option<PathBuf>) -> ReadProfile {
    let dir = match keep {
        Keep::Nothing => return Ok(None),
        Keep::In(dir) => dir.clone(),
        Keep::Default => match default {
            Some(dir) => dir,
            None => return Err("no place for the profile; keeping nothing this time".to_owned()),
        },
    };
    // Its values sealed under a key the system keeps for the user (D27).
    match Profile::open_with(&dir, platform::key_wrap()) {
        Ok(profile) => Ok(Some((dir, profile))),
        Err(e) => Err(unkept(&dir, &e.to_string())),
    }
}

/// Reads the profile `keep` names on a thread of its own, while the
/// fonts are scanned and the window's process starts (M35.6); what the
/// function returned gives, waiting for it.
fn read_profile_aside(keep: &Keep) -> impl FnOnce() -> ReadProfile + use<> {
    let aside = keep.clone();
    let reading = std::thread::Builder::new()
        .name("profile".to_owned())
        .spawn(move || read_profile(&aside, platform::profile_directory()));
    let keep = keep.clone();
    move || match reading {
        Ok(reading) => reading
            .join()
            .unwrap_or_else(|_| Err("the profile was not read; keeping nothing this time".into())),
        Err(_) => read_profile(&keep, platform::profile_directory()),
    }
}

/// Gives `engine` the profile `read`, or says why there is none.
fn use_profile(engine: &mut impl View, read: ReadProfile) -> Option<String> {
    match read {
        Ok(None) => None,
        Ok(Some((dir, profile))) => engine
            .set_profile(profile)
            .err()
            .map(|e| unkept(&dir, &e.to_string())),
        Err(why) => Some(why),
    }
}

/// Why the profile in `dir` is not kept.
fn unkept(dir: &Path, why: &str) -> String {
    format!(
        "the profile in {}: {why}; keeping nothing this time",
        dir.display()
    )
}

/// The session's key for winit's, or nothing for a modifier key, whose
/// state comes on its own.
fn key_of(key: &winit::keyboard::Key) -> Option<Key> {
    use winit::keyboard::Key as Winit;
    Some(match key {
        Winit::Named(named) => match named {
            NamedKey::Enter => Key::Enter,
            NamedKey::Escape => Key::Escape,
            NamedKey::Backspace => Key::Backspace,
            NamedKey::Delete => Key::Delete,
            NamedKey::Insert => Key::Insert,
            NamedKey::ArrowLeft => Key::Left,
            NamedKey::ArrowRight => Key::Right,
            NamedKey::ArrowUp => Key::Up,
            NamedKey::ArrowDown => Key::Down,
            NamedKey::Home => Key::Home,
            NamedKey::End => Key::End,
            NamedKey::PageUp => Key::PageUp,
            NamedKey::PageDown => Key::PageDown,
            NamedKey::Space => Key::Space,
            NamedKey::Tab => Key::Tab,
            NamedKey::F4 => Key::F4,
            NamedKey::F5 => Key::F5,
            NamedKey::F6 => Key::F6,
            NamedKey::F12 => Key::F12,
            NamedKey::Shift
            | NamedKey::Control
            | NamedKey::Alt
            | NamedKey::AltGraph
            | NamedKey::Super
            | NamedKey::Meta
            | NamedKey::Hyper
            | NamedKey::Fn
            | NamedKey::FnLock
            | NamedKey::CapsLock
            | NamedKey::NumLock
            | NamedKey::ScrollLock
            | NamedKey::Symbol
            | NamedKey::SymbolLock => return None,
            _ => Key::Other,
        },
        Winit::Character(text) => Key::Char(text.to_string()),
        Winit::Unidentified(_) | Winit::Dead(_) => Key::Other,
    })
}

/// The page's key for winit's (M26.6): UI Events' `key` value, a named
/// key's name or a character's text, and its `code`, the physical key's
/// name, which winit gives as UI Events does but the logo key's.
fn page_key(event: &KeyEvent) -> engine::Key {
    use winit::keyboard::{Key as Winit, KeyLocation, PhysicalKey};
    let key = match &event.logical_key {
        Winit::Character(text) => text.to_string(),
        Winit::Named(NamedKey::Space) => " ".to_owned(),
        Winit::Named(NamedKey::Super) => "Meta".to_owned(),
        Winit::Named(named) => format!("{named:?}"),
        Winit::Dead(_) => "Dead".to_owned(),
        Winit::Unidentified(_) => "Unidentified".to_owned(),
    };
    let code = match event.physical_key {
        PhysicalKey::Code(code) => match format!("{code:?}").as_str() {
            "SuperLeft" => "MetaLeft".to_owned(),
            "SuperRight" => "MetaRight".to_owned(),
            name => name.to_owned(),
        },
        PhysicalKey::Unidentified(_) => String::new(),
    };
    let location = match event.location {
        KeyLocation::Standard => 0,
        KeyLocation::Left => 1,
        KeyLocation::Right => 2,
        KeyLocation::Numpad => 3,
    };
    engine::Key {
        key,
        code,
        location,
        repeat: event.repeat,
        text: event.text.as_ref().map(|text| text.to_string()),
    }
}

/// The OS's clipboard, through `arboard`, opened when first used and
/// kept open: on X11 what was copied lasts as long as the clipboard
/// that copied it, unless a clipboard manager takes it.
#[derive(Default)]
struct SystemClipboard(Option<arboard::Clipboard>);

impl SystemClipboard {
    fn open(&mut self) -> Result<&mut arboard::Clipboard, String> {
        if self.0.is_none() {
            self.0 = Some(arboard::Clipboard::new().map_err(|error| error.to_string())?);
        }
        self.0.as_mut().ok_or_else(|| "it did not open".to_owned())
    }
}

impl Clipboard for SystemClipboard {
    fn get(&mut self) -> Result<String, String> {
        self.open()?.get_text().map_err(|error| error.to_string())
    }

    fn set(&mut self, text: &str) -> Result<(), String> {
        self.open()?
            .set_text(text)
            .map_err(|error| error.to_string())
    }
}

/// What the command line asks for: the page to show, and the options.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CommandLine {
    /// `None` for `about:mirel`, or the URL to load.
    start: Option<Url>,
    /// `--layer-budget <MiB>`: how much the engine may hold in layers
    /// (M19.6), in bytes, when given.
    layer_budget: Option<usize>,
    /// `--software`: draw in software even where there is a GPU
    /// (M19.3, roadmap D3). Renderers draw in software (G110): the one
    /// process alone draws on the GPU.
    #[cfg_attr(not(feature = "single-process"), allow(dead_code))]
    software: bool,
    /// The user's preferences given (M20.3).
    asked: Asked,
    /// `--print-to-pdf <path>`: the file to print the page to, with no
    /// window (M20.4).
    print_to: Option<PathBuf>,
    /// `--enable-scripts` or `--disable-scripts`: whether pages' scripts
    /// run (M24), when the command line says. When it does not, they
    /// run where each page is in a renderer process of its site's (M34):
    /// the window of the many-process build. In one process, and in
    /// `--print-to-pdf`'s page, which the browser's own process shows
    /// (G124), they wait to be asked for (roadmap risk R2).
    scripts: Option<bool>,
    /// Whether to send the reference browser's user agent string, this
    /// browser named after it, the default (D80); `--minimal-user-agent`
    /// sends D12's minimal one instead. `--compat-user-agent`, which
    /// asked for it before it was the default, is still taken.
    compat: bool,
    /// Where the browsing keeps what it keeps (M28).
    profile: Keep,
}

/// Whether the network's archive (the `replay` feature, net's
/// `MIREL_NET_ARCHIVE`) may be used with `profile`: a temporary one
/// only, so that no recording holds a profile's cookies and no replay
/// leaves anything in one.
#[cfg(feature = "replay")]
fn archive_allowed(named: bool, profile: &Keep) -> Result<(), String> {
    if named && *profile != Keep::Nothing {
        return Err("MIREL_NET_ARCHIVE needs --temporary-profile".to_owned());
    }
    Ok(())
}

/// The profile the command line asks for (M28).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Keep {
    /// The platform's place for it, or none for `--print-to-pdf`.
    Default,
    /// `--profile <dir>`.
    In(PathBuf),
    /// `--temporary-profile`: nothing kept.
    Nothing,
}

/// The command line parsed: at most one URL or path, and the options
/// in any order around it. An argument naming an existing file is that
/// file's `file:` URL; any other goes through the address field's
/// rules (`engine::address`, M15.4), so `example.com` is
/// `https://example.com/`. The file comes first: on Windows,
/// `C:\page.html` parses as a URL too, of the scheme `c`.
fn command_line(args: impl Iterator<Item = OsString>) -> Result<CommandLine, String> {
    let mut line = CommandLine {
        start: None,
        layer_budget: None,
        software: false,
        asked: Asked::default(),
        print_to: None,
        scripts: None,
        compat: true,
        profile: Keep::Default,
    };
    let mut page: Option<OsString> = None;
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        if arg == "--software" {
            line.software = true;
            continue;
        }
        if arg == "--enable-scripts" || arg == "--disable-scripts" {
            if line.scripts.is_some() {
                return Err("--enable-scripts and --disable-scripts: one at most".to_owned());
            }
            line.scripts = Some(arg == "--enable-scripts");
            continue;
        }
        if arg == "--compat-user-agent" || arg == "--minimal-user-agent" {
            line.compat = arg == "--compat-user-agent";
            continue;
        }
        // Read by `main` before the rest (M35.6).
        if arg == "--startup-trace" {
            continue;
        }
        if arg == "--profile" || arg == "--temporary-profile" {
            if line.profile != Keep::Default {
                return Err("--profile and --temporary-profile: one at most".to_owned());
            }
            line.profile = if arg == "--temporary-profile" {
                Keep::Nothing
            } else {
                let dir = args
                    .next()
                    .ok_or_else(|| "--profile takes the directory of the profile".to_owned())?;
                Keep::In(PathBuf::from(dir))
            };
            continue;
        }
        // A profile by its name (M37), in the profiles' folder.
        if arg == "--profile-name" {
            if line.profile != Keep::Default {
                return Err(
                    "--profile, --profile-name and --temporary-profile: one at most".to_owned(),
                );
            }
            let name = args
                .next()
                .ok_or_else(|| "--profile-name takes the name of a profile".to_owned())?;
            let name = name
                .to_str()
                .ok_or_else(|| "a profile's name is text".to_owned())?;
            if name != windows::DEFAULT_NAME {
                let contexts = Contexts::new(platform::profile_directory(), Box::new(no_profile));
                line.profile = Keep::In(contexts.folder_of(name)?);
            }
            continue;
        }
        if arg == "--print-to-pdf" {
            let path = args
                .next()
                .ok_or_else(|| "--print-to-pdf takes the path of the file to write".to_owned())?;
            line.print_to = Some(PathBuf::from(path));
            continue;
        }
        if arg == "--prefers-reduced-motion" {
            line.asked.reduced_motion = true;
            continue;
        }
        if arg == "--prefers-color-scheme" {
            let value = args
                .next()
                .ok_or_else(|| "--prefers-color-scheme takes light or dark".to_owned())?;
            line.asked.color_scheme = Some(match value.to_str() {
                Some("light") => ColorScheme::Light,
                Some("dark") => ColorScheme::Dark,
                _ => {
                    return Err(format!("{}: not light or dark", value.to_string_lossy()));
                }
            });
            continue;
        }
        if arg == "--layer-budget" {
            let value = args
                .next()
                .ok_or_else(|| "--layer-budget takes a size in MiB".to_owned())?;
            let mib: usize = value
                .to_str()
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| format!("{}: not a size in MiB", value.to_string_lossy()))?;
            line.layer_budget = Some(
                mib.checked_mul(1 << 20)
                    .ok_or_else(|| format!("{mib} MiB: too large"))?,
            );
            continue;
        }
        if page.replace(arg).is_some() {
            return Err("one URL or path at most".to_owned());
        }
    }
    line.start = match page {
        Some(arg) => start_page(arg)?,
        None => None,
    };
    Ok(line)
}

/// The page an argument names (see [`command_line`]).
fn start_page(arg: OsString) -> Result<Option<Url>, String> {
    let path = Path::new(&arg);
    if path.exists() {
        let absolute =
            std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
        return Url::from_file_path(&absolute)
            .map(Some)
            .ok_or_else(|| format!("{}: no file: URL names this path", path.display()));
    }
    let not_found = || format!("{}: not an address, and no such file", path.display());
    let text = arg.to_str().ok_or_else(not_found)?;
    match engine::address::parse(text) {
        Address::Url(url) => Ok(Some(url)),
        Address::Empty => Ok(None),
        Address::Unsupported(scheme) => Err(format!("{scheme}: addresses cannot be opened")),
        Address::NotAnAddress => Err(not_found()),
    }
}

/// Whether `path`, on Windows, is rooted with no drive: `/d/x`, as Git
/// Bash writes one, or `\x`, both of which Windows reads as a folder at
/// the root of the current drive (2026-12-05: a replay archive's
/// `/d/...` became `D:\d\...`). A UNC path has its root. Elsewhere no
/// path is.
pub(crate) fn rooted_without_drive(path: &str) -> bool {
    cfg!(windows)
        && ((path.starts_with('/') && !path.starts_with("//"))
            || (path.starts_with('\\') && !path.starts_with("\\\\")))
}

/// The refusal of `path`, given to `flag`, for its missing drive.
pub(crate) fn no_drive(flag: &str, path: &str) -> String {
    format!("{flag} {path}: a path with no drive (a Git Bash path?); give it as D:/...")
}

/// The refusal of the archive `MIREL_NET_ARCHIVE` names, if its folder
/// has no drive: a run asked to replay never goes on live without it.
#[cfg(feature = "replay")]
fn archive_folder_refused(named: Option<&str>) -> Option<String> {
    let (_, dir) = named?.split_once(':')?;
    rooted_without_drive(dir).then(|| no_drive("MIREL_NET_ARCHIVE", dir))
}

fn main() {
    // An archive named with no drive: refused before anything starts,
    // the sweep's capture and a journey's included, so that no run
    // asked to replay goes on live (2026-12-05).
    #[cfg(feature = "replay")]
    if let Some(why) = archive_folder_refused(std::env::var("MIREL_NET_ARCHIVE").ok().as_deref()) {
        eprintln!("mirel-browser: {why}");
        std::process::exit(2);
    }
    // A replay's clock and seed, from its archive, before any page runs;
    // a renderer takes its browser's start instead, on its command line.
    #[cfg(feature = "replay")]
    if std::env::args().nth(1).as_deref() != Some("--renderer") {
        engine::replay_begin();
    }
    // The system's time zone for `Intl` (D63), in the browser and its
    // renderers alike, before any page runs.
    if let Some((zone, region)) = platform::time_zone() {
        engine::set_windows_time_zone(&zone, &region);
    }
    // Its Windows build, which the client hints' `platformVersion` names.
    if let Some(build) = platform::windows_build() {
        engine::set_windows_build(build);
    }
    // Its memory, which `navigator.deviceMemory` tells rounded.
    if let Some(bytes) = platform::physical_memory() {
        engine::set_physical_memory(bytes);
    }
    // A renderer (M34) or the check of renderers: no window, no page.
    match std::env::args_os().nth(1) {
        Some(first) if first == "--renderer" => std::process::exit(processes::renderer()),
        Some(first) if first == "--gpu" => std::process::exit(processes::gpu()),
        Some(first) if first == "--check-processes" => {
            let what = std::env::args_os().nth(2);
            std::process::exit(processes::check(what.as_deref().and_then(|w| w.to_str())))
        }
        _ => {}
    }
    // The site sweep's capture of one site (the scoreboard): no window.
    #[cfg(not(feature = "single-process"))]
    {
        let args: Vec<String> = std::env::args().collect();
        match sweep::asked(&args) {
            Some(Ok(asked)) => std::process::exit(sweep::run(&asked)),
            Some(Err(why)) => {
                eprintln!("mirel-browser: {why}");
                std::process::exit(2);
            }
            None => {}
        }
    }
    if std::env::args_os().any(|arg| arg == "--startup-trace") {
        startup::begin();
        startup::mark("main");
    }
    // A journey (2026-11-27): its file read, its window put off the
    // screen, and its arguments none of the command line's.
    let all: Vec<String> = std::env::args().collect();
    match journey::asked(&all) {
        Some(Ok(asked)) => {
            let parsed = std::fs::read_to_string(&asked.file)
                .map_err(|e| e.to_string())
                .and_then(|text| journey::parse(&text));
            match parsed {
                Ok(parsed) => {
                    JOURNEY_WINDOW.store(true, std::sync::atomic::Ordering::Relaxed);
                    JOURNEYED.with(|journeyed| *journeyed.borrow_mut() = Some((asked, parsed)));
                }
                Err(why) => {
                    eprintln!("mirel-browser: the journey: {why}");
                    std::process::exit(2);
                }
            }
        }
        Some(Err(why)) => {
            eprintln!("mirel-browser: {why}");
            std::process::exit(2);
        }
        None => {}
    }
    let mut rest: Vec<OsString> = std::env::args_os().skip(1).collect();
    for flag in ["--journey", "--journey-out"] {
        if let Some(at) = rest.iter().position(|arg| arg == flag) {
            rest.drain(at..(at + 2).min(rest.len()));
        }
    }
    let line = match command_line(rest.into_iter()) {
        Ok(line) => line,
        Err(message) => {
            eprintln!("mirel-browser: {message}");
            eprintln!(
                "usage: mirel-browser [--software] [--layer-budget <MiB>] \
                 [--prefers-color-scheme light|dark] [--prefers-reduced-motion] \
                 [--enable-scripts | --disable-scripts] [--minimal-user-agent] \
                 [--print-to-pdf <path>] [--startup-trace] \
                 [--profile <dir> | --profile-name <name> | --temporary-profile] \
                 [URL or path]"
            );
            std::process::exit(2);
        }
    };
    // Record and replay (2026-12-05): with a temporary profile only.
    #[cfg(feature = "replay")]
    if let Err(why) = archive_allowed(
        std::env::var_os("MIREL_NET_ARCHIVE").is_some(),
        &line.profile,
    ) {
        eprintln!("mirel-browser: {why}");
        std::process::exit(2);
    }
    let start = line.start.clone();
    let asked = line.asked;
    if let Some(path) = &line.print_to {
        std::process::exit(print_to_pdf(
            start,
            asked,
            line.scripts.unwrap_or(false),
            line.compat,
            &line.profile,
            path,
        ));
    }

    // The system's fonts scanned while the rest starts (M35.6).
    text::FontCollection::scan_system();
    show(&line);
}

/// Shows the page in a tab whose pages renderer processes show (M34,
/// docs/design/processes.md), each site's its own, sandboxed.
#[cfg(not(feature = "single-process"))]
fn show(line: &CommandLine) {
    let profile = read_profile_aside(&line.profile);
    let crashes = crash_folder(&line.profile, platform::profile_directory());
    let launcher = match platform::ProcessLauncher::new() {
        Ok(launcher) => launcher.with_crashes(crashes),
        Err(e) => {
            eprintln!("mirel-browser: no renderer can be started: {e}");
            std::process::exit(1);
        }
    };
    startup::mark("launcher");
    // The system's fonts, as scanned once (M35.6): no engine is made to
    // borrow them.
    let fonts = match text::FontCollection::system() {
        Ok(fonts) => fonts,
        Err(e) => {
            eprintln!("engine initialization failed: {e}");
            return;
        }
    };
    startup::mark("fonts");
    // The window's tabs share one context, the profile's (M37); the
    // renderers' sound goes to the browser's output (M40).
    let context = engine::Context::new();
    context.set_audio_output(audio::output());
    let launcher: Arc<dyn engine::service::Launcher> = Arc::new(launcher);
    // The GPU process started once the window has its first frame, off
    // this thread: a page's first WebGL context does not wait for it, and
    // the first paint is not delayed by it (the lead's ruling, 2026-11-24).
    {
        let (context, launcher) = (context.clone(), launcher.clone());
        let _ = std::thread::Builder::new()
            .name("gpu-start".to_owned())
            .spawn(move || {
                startup::first_frame(Duration::from_secs(10));
                context.warm_gpu(&launcher);
                startup::mark("gpu process asked");
            });
    }
    let make = move |context: &engine::Context| {
        engine::service::RemoteTab::in_context(launcher.clone(), fonts.clone(), context)
    };
    run(make, line, profile, context);
}

/// Shows the page in an engine of the browser's own process (M34.6,
/// D30): the one-process build.
#[cfg(feature = "single-process")]
fn show(line: &CommandLine) {
    let profile = read_profile_aside(&line.profile);
    // The bindings compiled while the window opens (M35.12), as a
    // renderer compiles them as it starts.
    let _ = std::thread::Builder::new()
        .name("bindings".to_owned())
        .stack_size(8 << 20)
        .spawn(engine::warm_bindings);
    // The settings' GPU choice (M37), read from the profile before the
    // engine is made.
    let read = profile();
    let gpu = match &read {
        Ok(Some((_, profile))) => profile
            .settings()
            .ok()
            .and_then(|records| {
                records
                    .first()
                    .map(|bytes| engine::settings::Settings::from_bytes(bytes).gpu)
            })
            .unwrap_or(true),
        _ => true,
    };
    let wanted = if line.software || !gpu {
        engine::Backend::Software
    } else {
        engine::Backend::Gpu
    };
    let (engine, fallback) = match Engine::new_on(wanted) {
        Ok(made) => made,
        Err(e) => {
            eprintln!("engine initialization failed: {e}");
            return;
        }
    };
    if let Some(why) = fallback {
        eprintln!("mirel-browser: {why}; drawing in software");
    }
    // The window's tabs share one context, the profile's (M37); each tab
    // after the first draws on the backend the first had.
    let context = engine::Context::new();
    context.set_audio_output(audio::output());
    // The engines' sound, mixed in this process, goes straight to the
    // output (M40).
    engine::audio_output::set_audio_sink(engine::AudioOutput::source(&*audio::output()));
    let backend = engine.backend();
    let fonts = View::fonts(&engine).clone();
    let mut first = Some(engine);
    let make = move |context: &engine::Context| {
        let mut engine = first.take().unwrap_or_else(|| {
            Engine::new_on(backend)
                .map(|(engine, _)| engine)
                .unwrap_or_else(|_| Engine::with_fonts(fonts.clone()))
        });
        engine.join(context);
        engine
    };
    run(make, line, move || read, context);
}

/// The views of every window's tabs (M37), each in the context it is
/// given.
type Views<V> = Rc<RefCell<dyn FnMut(&engine::Context) -> V>>;

/// Shows the pages of the views `make` makes, one a tab, in windows
/// until the last is closed: the first's with the profile `profile`
/// reads, which its first view has before its first navigation, the
/// others of their own (M37).
fn run<V: View + 'static>(
    mut make: impl FnMut(&engine::Context) -> V + 'static,
    line: &CommandLine,
    profile: impl FnOnce() -> ReadProfile,
    context: engine::Context,
) {
    let (start, asked) = (line.start.clone(), line.asked);
    let event_loop = match EventLoop::<NetworkWake>::with_user_event().build() {
        Ok(event_loop) => event_loop,
        Err(e) => {
            eprintln!("event loop creation failed: {e}");
            std::process::exit(1);
        }
    };
    startup::mark("event loop");

    // The proxy is sent across threads but need not be shared between
    // them on every platform, so a lock makes it so.
    let proxy = Mutex::new(event_loop.create_proxy());
    let waker: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let proxy = proxy.lock().unwrap_or_else(PoisonError::into_inner);
        // An event loop gone has no one to wake.
        let _ = proxy.send_event(NetworkWake);
    });
    // The views' tasks and the frames read one clock (M26).
    let began = Instant::now();
    let clock: engine::Clock = Arc::new(move || began.elapsed());
    let (layer_budget, compat) = (line.layer_budget, line.compat);
    // Every tab's view as the command line asks; the window's theme is
    // known once there is a window.
    let configured = move |context: &engine::Context| {
        let mut view = make(context);
        if let Some(bytes) = layer_budget {
            view.set_layer_budget(bytes);
        }
        view.set_scrollbar_across(true);
        view.set_preferences(preferences(asked, None, platform::reduced_motion()));
        view.set_compat_user_agent(compat);
        view.set_waker(waker.clone());
        view.set_clock(clock.clone());
        view
    };
    let views: Views<V> = Rc::new(RefCell::new(configured));
    let mut engine = (views.borrow_mut())(&context);
    let read = profile();
    let folder = match &read {
        Ok(Some((dir, _))) => Some(dir.clone()),
        _ => None,
    };
    let unkept = use_profile(&mut engine, read);
    if let Some(why) = &unkept {
        eprintln!("mirel-browser: {why}");
    }
    let folder = folder.filter(|_| unkept.is_none());
    give_downloads_folder(&context);
    startup::mark("profile");
    let settings = context.settings();
    let restore = start.is_none() && settings.start == engine::settings::Start::Restore;
    // The windows' contexts, by the profiles they keep (M37).
    let kept = match folder {
        Some(folder) => Kept::Folder(folder),
        None => Kept::Nothing,
    };
    let mut contexts = Contexts::new(platform::profile_directory(), Box::new(open_folder));
    contexts.add(kept.clone(), context.clone());
    // The command line's word stands over the settings' (M37).
    let forced = session::Forced {
        scripts: line.scripts,
        color_scheme: asked.color_scheme.is_some(),
    };
    let mut session = window_session(&views, engine, context, start, &kept, &contexts, forced);
    // The tabs open when the browser last ended.
    if restore {
        let urls = settings
            .session
            .iter()
            .filter_map(|url| engine::Url::parse(url).ok())
            .collect();
        session.restore(urls);
    }
    startup::mark("session");

    let new_window: NewWindow<V> = Box::new(move |context, kept, contexts| {
        let engine = (views.borrow_mut())(&context);
        window_session(&views, engine, context, None, kept, contexts, forced)
    });
    let mut browser = Browser::new(session, kept, contexts, new_window, asked, began);
    if let Some((asked, parsed)) = JOURNEYED.with(|journeyed| journeyed.borrow_mut().take()) {
        browser.journey = Some(journey::Driver::new(parsed, asked.out));
    }
    let ran = event_loop.run_app(&mut browser);
    // The windows open when the browser ended: what changed since the
    // last write is written now, and a download under way ends (M37).
    for slot in std::mem::take(&mut browser.slots) {
        browser.let_go(slot);
    }
    if ran.is_err() {
        std::process::exit(1);
    }
}

/// The session of a window (M37) showing `engine` in `context`, which
/// keeps `kept`, its tabs' views made by `views`: the command line's
/// word `forced` over the settings, and a private window marked.
fn window_session<V: View + 'static>(
    views: &Views<V>,
    engine: V,
    context: engine::Context,
    start: Option<Url>,
    kept: &Kept,
    contexts: &Contexts,
    forced: session::Forced,
) -> Session<V> {
    let made = views.clone();
    let tabs = context.clone();
    let maker = Box::new(move || (made.borrow_mut())(&tabs));
    let clipboard = Box::new(SystemClipboard::default());
    let mut session = Session::new(
        engine,
        maker,
        context,
        clipboard,
        Platform::current(),
        start,
    );
    session.set_forced(forced);
    session.set_private(*kept == Kept::Private);
    session.set_profiles(contexts.name_of(kept), contexts.root());
    session.set_profile_folder(match kept {
        Kept::Folder(folder) => Some(folder.clone()),
        _ => None,
    });
    session
}

/// Downloads go to the user's folder (M37), unless the settings chose
/// another.
fn give_downloads_folder(context: &engine::Context) {
    if context.settings().downloads_folder.is_none()
        && let Some(folder) = platform::downloads_folder()
    {
        context.downloads().set_folder(folder);
    }
}

/// Opens the profile in `folder`, its values sealed under a key the
/// system keeps for the user (D27).
fn open_folder(folder: &Path) -> Result<Profile, String> {
    Profile::open_with(folder, platform::key_wrap()).map_err(|e| unkept(folder, &e.to_string()))
}

/// Opens no profile: the command line's, which only names folders.
fn no_profile(folder: &Path) -> Result<Profile, String> {
    Err(format!("{} is not opened here", folder.display()))
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "replay")]
    #[test]
    fn the_network_archive_is_used_with_a_temporary_profile_only() {
        let keep = |args: &[&str]| {
            command_line(args.iter().map(OsString::from))
                .unwrap()
                .profile
        };
        assert!(archive_allowed(true, &keep(&["--temporary-profile"])).is_ok());
        assert!(archive_allowed(true, &keep(&[])).is_err());
        assert!(archive_allowed(true, &keep(&["--profile", "p"])).is_err());
        assert!(archive_allowed(true, &keep(&["--profile-name", "Default"])).is_err());
        assert!(archive_allowed(false, &keep(&[])).is_ok());
        // A folder with no drive is refused, named; one with its drive
        // is not (2026-12-05).
        if cfg!(windows) {
            let refused = archive_folder_refused(Some("replay:/d/x")).expect("refused");
            assert!(refused.contains("/d/x"), "{refused}");
            assert!(archive_folder_refused(Some(r"record:\x")).is_some());
        }
        assert!(archive_folder_refused(Some("replay:D:/x")).is_none());
        assert!(archive_folder_refused(None).is_none());
    }

    /// `line` without its string literals and its line comment.
    fn code_of(line: &str) -> String {
        let (mut code, mut quoted, mut escaped) = (String::new(), false, false);
        for c in line.chars() {
            match (quoted, c) {
                (false, '"') => quoted = true,
                (false, _) => code.push(c),
                (true, _) if escaped => escaped = false,
                (true, '\\') => escaped = true,
                (true, '"') => quoted = false,
                (true, _) => {}
            }
        }
        code.split("//").next().unwrap_or_default().to_owned()
    }

    /// Whether `code`, a line with its strings and comment cut off,
    /// writes `unsafe`: a block, a function, a trait or an impl, an
    /// extern block, or an unsafe attribute; not a word that only begins
    /// with it, as CSP's `'unsafe-inline'`.
    fn writes_unsafe(code: &str) -> bool {
        if code.contains(concat!("#[", "unsafe(")) {
            return true;
        }
        let mut rest = code;
        while let Some(at) = rest.find("unsafe") {
            let before = rest[..at].chars().next_back();
            let after = &rest[at + "unsafe".len()..];
            rest = after;
            let word = |c: char| c.is_alphanumeric() || c == '_' || c == '-' || c == '\'';
            if before.is_some_and(word) || after.starts_with(word) {
                continue;
            }
            let next = after.trim_start();
            if ["{", "fn", "impl", "trait", "extern"]
                .iter()
                .any(|kind| next.starts_with(kind))
            {
                return true;
            }
        }
        false
    }

    /// The `.rs` files under `dir`.
    fn sources(dir: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                sources(&path, files);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }

    /// T3.2 (M33.5, docs/architecture.md): the workspace writes `unsafe`
    /// in the shell's platform module alone, each block with its
    /// `// SAFETY:` argument just above it; every other crate root, test,
    /// bench, example and fuzz target forbids it.
    #[test]
    fn unsafe_is_written_in_the_platform_module_alone_each_block_argued() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = Vec::new();
        sources(&root.join("crates"), &mut files);
        sources(&root.join("fuzz").join("fuzz_targets"), &mut files);
        assert!(files.len() > 100, "the workspace's sources found");
        // M35.12's reading of the bindings' bytecode, reviewed, is the one
        // block outside the platform module, and its crate denies `unsafe`
        // rather than forbidding it so that the module may allow it.
        const BYTECODE: &str = "crates/js/src/quickjs/bytecode.rs";
        // M40's AV1 decoder, reached through its C interface (D36): the
        // media crate denies `unsafe` but in that module.
        const AV1: &str = "crates/media/src/av1.rs";
        const AV1_BLOCKS: usize = 12;
        // G253's question of the calling thread's stack's bounds, one
        // block for each system that answers it, reviewed: the js crate's
        // second module that allows `unsafe`.
        const STACK: &str = "crates/js/src/stack.rs";
        // The scripts' sampler's reading of a runtime's frames, built with
        // the `js-sampler` feature alone (never shipped), reviewed: the js
        // crate's third module that allows `unsafe`.
        const SAMPLER: &str = "crates/js/src/quickjs/sampler.rs";
        // A WebAssembly memory's buffer read in place as a call enters
        // the store (twitch's player), reviewed: the js crate's fourth.
        const WASM: &str = "crates/js/src/quickjs/wasm.rs";
        // A buffer's bytes copied in place for a native where its
        // binding's spec copies them (G255 step 7a, the lead's ruling),
        // never a shared one's, the range checked against the buffer's
        // length as it is: the js crate's fifth, one block, reviewed.
        const BYTES_IN: &str = "crates/js/src/quickjs/bytes_in.rs";
        // A realm's context given QuickJS-ng's base64 intrinsic, which
        // its runtime's second context lacked (G90), and a realm's
        // context made and entered under a run's held lock (G90 phase 3
        // (b)): three blocks, reviewed.
        const CONTEXT: &str = "crates/js/src/quickjs/context.rs";
        // Web Crypto's calls into aws-lc's C library where aws-lc-rs
        // has none (G255, the lead's ruling): AES-GCM at any IV and tag
        // length, RSA's keys (generated, parsed, checked, their parts and
        // PKCS #1) and RSASSA-PKCS1-v1_5's and RSA-PSS's signing and
        // verification outside aws-lc-rs's ranges, an X25519 key's PKCS #8,
        // and an ML-KEM key made from its seed (G255 step 5c: seven blocks
        // and the one declaration the library's bindings leave out); the
        // crypto crate denies `unsafe` but in that module.
        const NATIVE: &str = "crates/crypto/src/native.rs";
        const NATIVE_BLOCKS: usize = 41;
        let mut native_blocks = 0;
        let mut context_blocks = 0;
        let mut stack_blocks = 0;
        let mut sampler_blocks = 0;
        let mut wasm_blocks = 0;
        let mut bytes_in_blocks = 0;
        let mut blocks = 0;
        let mut bytecode_blocks = 0;
        let mut av1_blocks = 0;
        for file in &files {
            let name = file
                .strip_prefix(&root)
                .unwrap_or(file)
                .to_string_lossy()
                .replace('\\', "/");
            // M29's module is a crate of its own, built to WebAssembly
            // and run in the interpreter, whose exports `no_mangle` marks.
            if name.starts_with("crates/engine/tests/wasm/") {
                continue;
            }
            let text = std::fs::read_to_string(file).unwrap_or_default();
            let lines: Vec<&str> = text.lines().collect();
            for (n, line) in lines.iter().enumerate() {
                let code = code_of(line);
                if !writes_unsafe(&code) {
                    continue;
                }
                assert!(
                    name == "crates/shell/src/platform.rs"
                        || name == BYTECODE
                        || name == AV1
                        || name == STACK
                        || name == SAMPLER
                        || name == WASM
                        || name == BYTES_IN
                        || name == CONTEXT
                        || name == NATIVE,
                    "unsafe in {name} at line {}",
                    n + 1
                );
                // Its argument: the nearest comment above it, a statement
                // of a few lines at most between, begins `// SAFETY:`.
                let comment = |line: &str| line.trim_start().starts_with("//");
                let above = lines[..n]
                    .iter()
                    .rev()
                    .take(4)
                    .position(|line| comment(line));
                let argued = above.is_some_and(|skip| {
                    lines[..n - skip]
                        .iter()
                        .rev()
                        .take_while(|line| comment(line))
                        .last()
                        .is_some_and(|first| first.trim_start().starts_with("// SAFETY:"))
                });
                assert!(
                    argued,
                    "{name}:{}: an unsafe block without its argument",
                    n + 1
                );
                if name == BYTECODE {
                    bytecode_blocks += 1;
                } else if name == AV1 {
                    av1_blocks += 1;
                } else if name == STACK {
                    stack_blocks += 1;
                } else if name == SAMPLER {
                    sampler_blocks += 1;
                } else if name == WASM {
                    wasm_blocks += 1;
                } else if name == BYTES_IN {
                    bytes_in_blocks += 1;
                } else if name == CONTEXT {
                    context_blocks += 1;
                } else if name == NATIVE {
                    native_blocks += 1;
                } else {
                    blocks += 1;
                }
            }
            let root_file = name.ends_with("/src/lib.rs")
                || name.starts_with("fuzz/")
                || ["tests", "benches", "examples"].iter().any(|kind| {
                    let parts: Vec<&str> = name.split('/').collect();
                    parts.len() == 4 && parts[2] == *kind
                });
            let denies = [
                "crates/js/src/lib.rs",
                "crates/media/src/lib.rs",
                "crates/crypto/src/lib.rs",
            ];
            if root_file && denies.contains(&name.as_str()) {
                assert!(
                    text.contains("\n#![deny(unsafe_code)]\n"),
                    "{name} does not deny unsafe code"
                );
            } else if root_file {
                assert!(
                    text.contains("#![forbid(unsafe_code)]"),
                    "{name} does not forbid unsafe code"
                );
            }
        }
        assert!(blocks >= 4, "the platform module's blocks found: {blocks}");
        assert_eq!(bytecode_blocks, 1, "the bytecode's one reviewed block");
        assert_eq!(av1_blocks, AV1_BLOCKS, "the AV1 module's reviewed blocks");
        assert_eq!(stack_blocks, 3, "the stack module's reviewed blocks");
        assert_eq!(sampler_blocks, 2, "the sampler's reviewed blocks");
        assert_eq!(wasm_blocks, 1, "the WebAssembly memory's reviewed block");
        assert_eq!(bytes_in_blocks, 1, "the bytes in's reviewed block");
        assert_eq!(context_blocks, 3, "the realm's context's reviewed blocks");
        assert_eq!(native_blocks, NATIVE_BLOCKS, "Web Crypto's reviewed blocks");
        // The shell denies it but where the platform module allows it.
        let shell = std::fs::read_to_string(root.join("crates/shell/src/main.rs")).unwrap();
        assert!(shell.contains("\n#![deny(unsafe_code)]\n"));
    }

    use super::*;

    #[test]
    fn the_main_threads_stack_is_the_engines() {
        // The build script cannot read `engine::STACK_SIZE` (G253): its own
        // copy is held to it here.
        let script = include_str!("../build.rs");
        let line = format!(
            "const STACK_SIZE: usize = {} << 20;",
            engine::STACK_SIZE >> 20
        );
        assert!(script.contains(&line), "build.rs lacks {line:?}");
        assert_eq!(engine::STACK_SIZE % (1 << 20), 0);
    }

    #[cfg(not(feature = "single-process"))]
    #[test]
    fn the_crashes_dumps_go_beside_the_profile_kept() {
        let profile = PathBuf::from("data").join("Profile");
        let beside = Some(PathBuf::from("data").join("Crashes"));
        assert_eq!(crash_folder(&Keep::Default, Some(profile.clone())), beside);
        assert_eq!(crash_folder(&Keep::In(profile.clone()), None), beside);
        assert_eq!(crash_folder(&Keep::Default, None), None);
        assert_eq!(crash_folder(&Keep::Nothing, Some(profile)), None);
    }

    #[test]
    fn a_wanted_frame_waits_for_a_frames_budget_after_the_last() {
        let drawn = Instant::now();
        assert_eq!(frame_due(None, drawn), None);
        let soon = drawn + Duration::from_millis(5);
        assert_eq!(frame_due(Some(drawn), soon), Some(drawn + FRAME_BUDGET));
        assert_eq!(frame_due(Some(drawn), drawn + FRAME_BUDGET), None);
    }

    fn start(args: &[&str]) -> Result<Option<Url>, String> {
        command_line(args.iter().map(OsString::from)).map(|line| line.start)
    }

    #[test]
    fn the_surface_is_resized_only_when_the_window_is() {
        let size = |w, h| (NonZeroU32::new(w).unwrap(), NonZeroU32::new(h).unwrap());
        let mut surface = SurfaceSize::default();
        assert!(surface.wants(size(800, 600)), "a new surface has no size");
        assert!(!surface.wants(size(800, 600)));
        assert!(!surface.wants(size(800, 600)));
        assert!(surface.wants(size(1024, 600)));
        assert!(!surface.wants(size(1024, 600)));
        // After a failed resize the size is forgotten, and tried again.
        surface = SurfaceSize::default();
        assert!(surface.wants(size(1024, 600)));
    }

    #[test]
    fn the_compatible_user_agent_is_sent_unless_the_minimal_one_is_asked_for() {
        let compat =
            |args: &[&str]| command_line(args.iter().map(OsString::from)).map(|l| l.compat);
        assert_eq!(compat(&[]), Ok(true));
        assert_eq!(compat(&["--compat-user-agent", "example.com"]), Ok(true));
        assert_eq!(compat(&["--minimal-user-agent", "example.com"]), Ok(false));
    }

    #[test]
    fn the_command_line_may_turn_scripts_on_or_off() {
        let line = |args: &[&str]| command_line(args.iter().map(OsString::from));
        let scripts = |args: &[&str]| line(args).map(|l| l.scripts);
        assert_eq!(scripts(&[]), Ok(None));
        assert_eq!(scripts(&["--enable-scripts"]), Ok(Some(true)));
        assert_eq!(
            scripts(&["example.com", "--disable-scripts"]),
            Ok(Some(false))
        );
        assert!(scripts(&["--enable-scripts", "--disable-scripts"]).is_err());
        // With neither, the settings decide (M37).
    }

    #[test]
    fn the_layer_budget_option_is_in_mebibytes_anywhere_on_the_line() {
        let line = |args: &[&str]| command_line(args.iter().map(OsString::from));
        assert_eq!(
            line(&["--layer-budget", "16", "https://example.com/"]),
            Ok(CommandLine {
                start: Some(Url::parse("https://example.com/").unwrap()),
                layer_budget: Some(16 << 20),
                software: false,
                asked: Asked::default(),
                print_to: None,
                scripts: None,
                compat: true,
                profile: Keep::Default,
            })
        );
        assert_eq!(
            line(&["https://example.com/", "--layer-budget", "0", "--software"]),
            Ok(CommandLine {
                start: Some(Url::parse("https://example.com/").unwrap()),
                layer_budget: Some(0),
                software: true,
                asked: Asked::default(),
                print_to: None,
                scripts: None,
                compat: true,
                profile: Keep::Default,
            })
        );
        assert_eq!(
            line(&["--layer-budget"]),
            Err("--layer-budget takes a size in MiB".to_owned())
        );
        assert_eq!(
            line(&["--layer-budget", "lots"]),
            Err("lots: not a size in MiB".to_owned())
        );
        assert_eq!(
            line(&["a", "--layer-budget", "1", "b"]),
            Err("one URL or path at most".to_owned())
        );
    }

    #[test]
    fn the_preferences_given_override_the_systems() {
        let asked = |args: &[&str]| command_line(args.iter().map(OsString::from)).map(|l| l.asked);
        assert_eq!(asked(&[]), Ok(Asked::default()));
        assert_eq!(
            asked(&[
                "--prefers-color-scheme",
                "dark",
                "example.com",
                "--prefers-reduced-motion"
            ]),
            Ok(Asked {
                color_scheme: Some(ColorScheme::Dark),
                reduced_motion: true,
            })
        );
        assert_eq!(
            asked(&["--prefers-color-scheme", "light"]).map(|a| a.color_scheme),
            Ok(Some(ColorScheme::Light))
        );
        assert_eq!(
            asked(&["--prefers-color-scheme"]),
            Err("--prefers-color-scheme takes light or dark".to_owned())
        );
        assert_eq!(
            asked(&["--prefers-color-scheme", "Dark"]),
            Err("Dark: not light or dark".to_owned())
        );

        // Given, they stand; not given, the system's; without either,
        // no preference.
        let none = Asked::default();
        let dark = Asked {
            color_scheme: Some(ColorScheme::Dark),
            reduced_motion: true,
        };
        assert_eq!(preferences(none, None, None), Preferences::default());
        assert_eq!(
            preferences(none, Some(Theme::Dark), Some(true)),
            Preferences {
                color_scheme: ColorScheme::Dark,
                reduced_motion: true,
            }
        );
        assert_eq!(
            preferences(none, Some(Theme::Light), Some(false)),
            Preferences::default()
        );
        assert_eq!(
            preferences(dark, Some(Theme::Light), Some(false)),
            Preferences {
                color_scheme: ColorScheme::Dark,
                reduced_motion: true,
            }
        );
    }

    #[test]
    fn print_to_pdf_writes_the_page_it_loads_and_says_what_failed() {
        let line = |args: &[&str]| command_line(args.iter().map(OsString::from));
        assert_eq!(
            line(&["--print-to-pdf", "out.pdf", "example.com"]).map(|l| l.print_to),
            Ok(Some(PathBuf::from("out.pdf")))
        );
        assert_eq!(
            line(&["--print-to-pdf"]).map(|l| l.print_to),
            Err("--print-to-pdf takes the path of the file to write".to_owned())
        );
        let dir = std::env::temp_dir().join(format!("mirel-print-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let page = dir.join("page.html");
        std::fs::write(&page, "<style>@page { margin: 0 }</style><p>Printed</p>").unwrap();
        let url = Url::from_file_path(&std::fs::canonicalize(&page).unwrap()).unwrap();
        let out = dir.join("page.pdf");
        assert_eq!(
            print_to_pdf(
                Some(url),
                Asked::default(),
                false,
                false,
                &Keep::Default,
                &out
            ),
            0
        );
        let pdf = std::fs::read(&out).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        let letter = b"/MediaBox [0 0 612 792]";
        assert!(pdf.windows(letter.len()).any(|w| w == letter));
        // A file that cannot be written.
        let url = Url::from_file_path(&std::fs::canonicalize(&page).unwrap()).unwrap();
        assert_eq!(
            print_to_pdf(
                Some(url),
                Asked::default(),
                false,
                false,
                &Keep::Default,
                &dir.join("no/such/dir/x.pdf")
            ),
            1
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn print_to_pdf_keeps_what_it_keeps_in_the_profile_named_alone() {
        use net::test_server::{Reply, TestServer};
        let server = TestServer::plain(|_| {
            Reply::with_fields(
                200,
                &[
                    ("Content-Type", "text/html"),
                    ("Set-Cookie", "kept=1; Max-Age=3600"),
                ],
                b"<p>kept</p>",
            )
        });
        let dir = std::env::temp_dir().join(format!("mirel-print-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let profile = dir.join("profile");
        let out = dir.join("page.pdf");
        let print = |keep: &Keep| {
            print_to_pdf(
                Some(server.url("/")),
                Asked::default(),
                false,
                false,
                keep,
                &out,
            )
        };
        assert_eq!(print(&Keep::Default), 0);
        assert!(!profile.exists());
        assert_eq!(print(&Keep::In(profile.clone())), 0);
        // Sealed under the key the platform keeps (D27): a copy opened
        // without it reads nothing.
        #[cfg(windows)]
        {
            let copy = dir.join("copy");
            std::fs::create_dir_all(&copy).unwrap();
            std::fs::copy(profile.join(profile::FILE), copy.join(profile::FILE)).unwrap();
            let unwrapped = Profile::open(&copy).unwrap();
            assert!(unwrapped.cookies().unwrap().is_empty());
        }
        let kept = Profile::open_with(&profile, platform::key_wrap()).unwrap();
        assert_eq!(kept.cookies().unwrap().len(), 1);
        drop(kept);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_profile_is_the_platforms_one_given_or_none() {
        let keep = |args: &[&str]| command_line(args.iter().map(OsString::from)).map(|l| l.profile);
        assert_eq!(keep(&[]), Ok(Keep::Default));
        assert_eq!(
            keep(&["--profile", "p", "example.com"]),
            Ok(Keep::In(PathBuf::from("p")))
        );
        assert_eq!(keep(&["--temporary-profile"]), Ok(Keep::Nothing));
        assert_eq!(
            keep(&["--profile"]),
            Err("--profile takes the directory of the profile".to_owned())
        );
        for both in [
            ["--profile", "p", "--temporary-profile"],
            ["--temporary-profile", "--profile", "p"],
        ] {
            assert_eq!(
                keep(&both),
                Err("--profile and --temporary-profile: one at most".to_owned())
            );
        }
    }

    #[test]
    fn a_profile_may_be_named_on_the_command_line() {
        let keep = |args: &[&str]| command_line(args.iter().map(OsString::from)).map(|l| l.profile);
        let root = platform::profile_directory()
            .and_then(|dir| dir.parent().map(|parent| parent.join("Profiles")));
        if let Some(root) = root {
            assert_eq!(
                keep(&["--profile-name", "Work"]),
                Ok(Keep::In(root.join("Work")))
            );
        }
        assert_eq!(keep(&["--profile-name", "Default"]), Ok(Keep::Default));
        assert!(keep(&["--profile-name", "../x"]).is_err());
        assert!(keep(&["--profile-name"]).is_err());
        assert!(keep(&["--temporary-profile", "--profile-name", "Work"]).is_err());
    }

    #[test]
    fn a_profile_read_aside_is_the_one_read_in_place() {
        // M35.6: read while the browser starts, given before the first
        // navigation; held by one engine, refused to a second.
        let dir = std::env::temp_dir().join(format!("mirel-shell-aside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut engine = Engine::new().unwrap();
        let read = read_profile_aside(&Keep::In(dir.clone()))();
        assert!(matches!(&read, Ok(Some((at, _))) if *at == dir));
        assert_eq!(use_profile(&mut engine, read), None);
        assert!(dir.join("profile.redb").is_file());
        assert!(matches!(read_profile_aside(&Keep::Nothing)(), Ok(None)));
        let refused = read_profile_aside(&Keep::In(dir.clone()))();
        assert_eq!(
            refused.err(),
            Some(format!(
                "the profile in {}: another browser has it open; keeping nothing this time",
                dir.display()
            ))
        );
        drop(engine);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_profile_is_opened_or_why_not_said() {
        let dir = std::env::temp_dir().join(format!("mirel-shell-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut engine = Engine::new().unwrap();
        assert_eq!(
            open_profile(&mut engine, &Keep::Nothing, Some(dir.clone())),
            None
        );
        assert!(!dir.exists());
        assert_eq!(
            open_profile(&mut engine, &Keep::Default, Some(dir.clone())),
            None
        );
        assert!(dir.join("profile.redb").is_file());
        // Held by the first engine, it is refused to a second.
        let mut second = Engine::new().unwrap();
        assert_eq!(
            open_profile(&mut second, &Keep::In(dir.clone()), None),
            Some(format!(
                "the profile in {}: another browser has it open; keeping nothing this time",
                dir.display()
            ))
        );
        assert_eq!(
            open_profile(&mut second, &Keep::Default, None),
            Some("no place for the profile; keeping nothing this time".to_owned())
        );
        drop(engine);
        assert_eq!(
            open_profile(&mut second, &Keep::In(dir.clone()), None),
            None
        );
        drop(second);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_argument_shows_the_built_in_page() {
        assert_eq!(start(&[]), Ok(None));
    }

    #[test]
    fn an_absolute_url_is_loaded() {
        assert_eq!(
            start(&["https://example.com/a?b#c"]),
            Ok(Some(Url::parse("https://example.com/a?b#c").unwrap()))
        );
    }

    #[test]
    fn an_existing_file_is_loaded_by_its_file_url() {
        let dir = std::env::temp_dir().join(format!("mirel-shell-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a page#1.html");
        std::fs::write(&file, "<p>x</p>").unwrap();
        let url = start(&[file.to_str().unwrap()]).unwrap().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(url.scheme(), "file");
        assert!(
            url.as_str().ends_with("/a%20page%231.html"),
            "{}",
            url.as_str()
        );
        assert_eq!(url.fragment(), None);
    }

    #[test]
    fn an_address_without_a_scheme_is_loaded_as_the_address_field_would() {
        assert_eq!(
            start(&["example.com"]),
            Ok(Some(Url::parse("https://example.com/").unwrap()))
        );
        assert_eq!(
            start(&["localhost:8080"]),
            Ok(Some(Url::parse("http://localhost:8080/").unwrap()))
        );
        assert!(start(&["mailto:someone@example.com"]).is_err());
    }

    #[test]
    fn anything_else_is_refused() {
        assert!(start(&["no such page.html"]).is_err());
        assert!(start(&["https://example.com/", "https://example.org/"]).is_err());
    }
}
