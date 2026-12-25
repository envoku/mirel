//! The engine glue: document + pipeline orchestration.
//!
//! `Engine` owns the session state — the document, its stylesheets, the
//! scroll position (M9) and the render backend — and drives the
//! per-frame pipeline (`style` -> `layout` -> `paint` -> `render`).
//! Documents enter as HTML source through `html::parse_document` and
//! are held as a [`dom::Document`] (M13), whose nodes keep their
//! [`NodeId`]s; `<style>` element contents are parsed into
//! [`css::Stylesheet`]s and cascaded by `style::cascade_document` (M5)
//! into `style::Styles`; `layout::build_box_tree` +
//! `layout::layout_document` (M6, M9.1) resolve the document and its
//! styles into a real, positioned fragment tree in document
//! coordinates — actual box-model geometry (width/margin resolution,
//! margin collapsing), not a per-tag guess or a flat vertical list —
//! which `paint::paint_fragments` consumes each frame for the current
//! [`paint::Viewport`]. As the engine grows, this crate gains navigation
//! and resource orchestration (`net`). It owns no platform state:
//! windowing is `shell`'s job.
//!
//! The cascade is computed once per document and the layout once per
//! (document, viewport width) (M9.5): a scroll, or another frame at the
//! same width, reruns paint and raster only, and [`Engine::layout_runs`]
//! counts the layouts actually done, so a test can prove it. The
//! document changes in place through [`Engine::mutate`] (M13.5), which
//! reads the document's journal afterwards: a change is seen by the
//! next frame, which restyles the elements it reaches (M13.1) and lays
//! out the boxes it reaches, taking the others from the layout cache
//! (M13.2); [`Engine::boxes_laid_out`] and [`Engine::boxes_reused`]
//! count which. The rasterizer keeps the last frame and draws again
//! only where the new display list differs from the last one (M13.3);
//! [`Engine::redrawn`] says where. A frame is drawn for a time the
//! caller passes, [`Engine::frame_at`] (M13.4), which also gives it a
//! deadline; [`Engine::frame_stats`] says what each stage took and
//! whether it overran, and [`Engine::needs_frame`] whether one is
//! wanted. Scrolling (M9.2) is a target the shown offset approaches by
//! a fixed fraction of the distance every sixtieth of a second of that
//! time, however many frames share it, or every [`Engine::tick`] for a
//! caller without a clock; compositor-smooth scrolling is M19. The
//! scrollbar is
//! in-engine chrome (decision D9): drawn into the frame after the
//! document, its geometry exposed through [`Engine::scrollbar`] for the
//! shell to map presses and drags. Hit testing (M9.4) answers with the
//! [`NodeId`] of the element under a viewport point, the groundwork for
//! M26's events; [`Engine::link_at`] walks the document's parent links
//! up from it to the nearest `<a href>`.
//!
//! Elements scroll too (M10.5): a box whose `overflow` is `auto` or
//! `scroll` is a scroll container (a `hidden` one as well, by program
//! only), its offset kept here by the element's id and reset when a
//! document loads — layout knows nothing of it, paint moves the content
//! inside the clip, hit testing adds it on the way down. The wheel
//! ([`Engine::wheel`]) goes to the innermost container under the pointer
//! that can still move that way, then to its ancestors, then to the
//! viewport: scroll chaining. Each container animates as the viewport
//! does.
//!
//! Documents also come by URL (M14.6, docs/design/net.md, "The engine's
//! loader"). [`Engine::navigate`] fetches one through `net` on a thread
//! of its own, at most 32 fetches in flight; each result comes back over a
//! channel and calls the waker the shell gives with
//! [`Engine::set_waker`], and [`Engine::poll_network`] takes them on
//! the engine's thread. The page shown stays until the new document and
//! the stylesheets the parser met before its `<body>` have arrived or
//! failed, so a page first appears styled. A document's stylesheets
//! come from its `<link>` and `<style>` elements in tree order, each
//! with its `@import`s before it, and are found again when the journal
//! says an element that owns one changed; a sheet that arrives later
//! restyles the page. [`Engine::load_state`] says where
//! the latest load stands. A document given to the engine as source or
//! as a tree has no URL and fetches nothing.
//!
//! Navigation keeps a session history (M15, docs/design/navigation.md):
//! a new engine shows the initial `about:blank`, each navigation pushes
//! an entry or replaces the current one, and [`Engine::go_back`],
//! [`Engine::go_forward`], [`Engine::reload`] and [`Engine::stop`] act
//! on it as HTML's traversal, reload and "stop loading" do. A document
//! left with nothing on its way is kept whole, with its cascade, layout
//! and scroll offsets, by the back-forward cache of six, and shown again
//! without being fetched; any other is fetched again for its entry,
//! which is shown at its saved scroll position.
//!
//! CSS animations and transitions run on the document's timeline (M22,
//! docs/design/animations.md): its time is a frame's [`FrameTime::now`]
//! less that of the first frame drawn for a time while the document was
//! shown, [`Engine::tick`] moves it on by a frame for a caller without a
//! clock, and it never goes back. A frame starts the animations and
//! transitions made since the last one at its time and restyles the
//! elements whose animations give something new at it;
//! [`Engine::needs_frame`] is true while one plays, and
//! [`Engine::next_frame_at`] says when the end of a delay will want a
//! frame. The cascade keeps them (see `style::animation`), every change
//! of style, a change of the sheets or of the medium among them, a
//! change that transitions; a print takes them as they stand.

#![forbid(unsafe_code)]

pub mod address;
pub mod audio_output;
mod blob_urls;
pub mod caches;
mod content_visibility;
mod context;
#[cfg(test)]
mod context_tests;
pub mod differential;
#[cfg(test)]
mod documents_tests;
pub mod downloads;
#[cfg(test)]
mod downloads_tests;
mod editing;
mod focus;
mod focus_group;
mod frames;
mod geometry;
pub mod gpu;
mod highlights;
#[cfg(test)]
mod history_tests;
pub mod idb;
mod image_store;
mod input;
mod inspect;
pub mod internal;
#[cfg(test)]
mod internal_tests;
pub mod ipc;
mod keys;
mod loader;
#[cfg(test)]
mod made_pages_tests;
mod navigation;
pub mod network_log;
mod pages;
mod permissions;
mod phases;
mod playback;
mod print;
mod prompts;
pub mod renderer;
mod sandbox;
#[cfg(test)]
mod sanitizer_tests;
mod scripts;
mod scroll_snap;
mod scroll_state;
mod select;
pub mod service;
pub mod service_worker;
pub mod settings;
#[cfg(test)]
mod settings_tests;
#[cfg(test)]
mod shadow_tests;
mod srcset;
mod storage;
mod submit;
mod svg_images;
mod sweep;
#[cfg(test)]
mod tables_tests;
#[cfg(test)]
mod testing;
mod timelines;
mod top_layer;
mod view;
mod web_fonts;
mod webaudio;
pub mod webgl;
mod webgpu;

/// Times this process's parse, script, style, layout and paint for the
/// site sweep's `page.sweep` (`timesMs`); untimed, they cost nothing.
pub fn time_phases() {
    phases::time();
}

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub use audio_output::{AudioOutput, AudioSink};
pub use context::Context;
pub use dom::ElementState;
pub use downloads::{Download, DownloadState, Downloads};
pub use frames::{MAX_FRAME_DEPTH, MAX_FRAME_HEAP, MAX_FRAMES, OpenTab};
pub use image_store::MAX_DECODE_THREADS;
pub use inspect::MAX_INSPECTED_MESSAGES;
pub use js::{ConsoleKind, MAX_PREVIEW_BYTES, MAX_STACK_FRAMES, StackFrame};
pub use js::{ConsoleLevel, set_windows_time_zone, warm_bindings};

/// The system's Windows build (2026-11-20), read once as each process of
/// the executable starts, as its time zone is: `platformVersion`, which
/// the client hints give. None elsewhere, or where it could not be read.
static WINDOWS_BUILD: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

/// Tells the engine the system's Windows build, once.
pub fn set_windows_build(build: u32) {
    let _ = WINDOWS_BUILD.set(build);
}

/// The system's physical memory in bytes (2026-11-20), read once as
/// each process of the executable starts, as its Windows build is:
/// `navigator.deviceMemory`, which tells it rounded.
static PHYSICAL_MEMORY: std::sync::OnceLock<u64> = std::sync::OnceLock::new();

/// Tells the engine the system's physical memory, in bytes, once.
pub fn set_physical_memory(bytes: u64) {
    let _ = PHYSICAL_MEMORY.set(bytes);
}

/// `navigator.deviceMemory`: the physical memory told, in GB, as the
/// reference gives it; where none was told, what the reference's
/// rounding makes of none, which its read gives where it fails.
pub(crate) fn device_memory() -> f64 {
    approximate_device_memory(PHYSICAL_MEMORY.get().copied().unwrap_or(0))
}

/// The reference's approximation of `bytes` of memory (Device Memory,
/// Chrome's `approximated_device_memory.cc` with its 2026 bounds): its
/// megabytes to the nearer power of two, the lower where both are as
/// near, in GB, from 2 to 32 on a desktop.
pub fn approximate_device_memory(bytes: u64) -> f64 {
    let mb = (bytes / (1024 * 1024)).max(1);
    let lower = 1u64 << (63 - mb.leading_zeros());
    let upper = lower * 2;
    let nearest = if mb - lower <= upper - mb {
        lower
    } else {
        upper
    };
    (nearest as f64 / 1024.0).clamp(2.0, 32.0)
}

/// The client hints' `platformVersion`: Windows' contract version for
/// its build (`net::client_hints`), or empty where none was told.
pub(crate) fn platform_version() -> String {
    WINDOWS_BUILD
        .get()
        .map(|build| net::client_hints::windows_platform_version(*build))
        .unwrap_or_default()
}
pub use keys::{Key, KeyOutcome};
pub use loader::{LoadError, LoadState};
pub use net::{Client, NetworkError, Url};

/// A replay's start, in milliseconds since the Unix epoch, when this
/// process replays an archive (the replay clock, 2026-12-07): what a
/// browser gives its renderers, which their sandbox keeps from the
/// archive's folder.
#[cfg(feature = "replay")]
pub fn replay_start_ms() -> Option<f64> {
    net::transport::replay::replaying().map(|replaying| replaying.start_ms)
}

/// Takes `start_ms` as this process's replay start, given by its browser,
/// and begins the replay's clock with it ([`replay_begin`]).
#[cfg(feature = "replay")]
pub fn replay_start_from(start_ms: f64) {
    net::transport::replay::start_from(start_ms);
    replay_begin();
}

/// Begins a replay's clock and seed in this process, when it replays an
/// archive: its pages' `Date` and `Math.random` (the `js` crate's) with
/// the time origin and `crypto` bytes the host takes ([`net`]'s), all of
/// one start and seed. What a process does as it starts.
#[cfg(feature = "replay")]
pub fn replay_begin() {
    if let Some(replaying) = net::transport::replay::replaying() {
        js::replay::set(js::replay::Replay {
            start_ms: replaying.start_ms,
            seed: replaying.seed,
        });
    }
}
pub use permissions::{PROMPT_TIMEOUT, Permission, PermissionPrompt};
pub use print::{PrintError, PrintOptions, PrintedPage};
pub use profile::{KeyWrap, Profile};
pub use prompts::{DialogKind, MAX_PROMPT_CHARS, UserDialog};
pub use scripts::{
    ConsoleEntry, ConsoleSource, MAX_CONSOLE_ENTRIES, MAX_CONSOLE_MESSAGE, MAX_SCRIPT_BYTES,
    ScriptState,
};
pub use storage::{FLUSH_INTERVAL, STORAGE_QUOTA, StorageDriver};
use style::animation::PlaybackEvent;
pub use style::animation::{AnimationEvent, EventKind, Running as RunningAnimation};
pub use style::computed::Cursor;
pub use style::{ColorScheme, MediaType, Preferences};
pub use view::View;

use dom::{Change, Document, NodeId};
use image_store::{Decoder, ImageStore};
use layout::{DocumentLayout, Fragment, FragmentKind, LayoutCache};
use loader::{Incoming, Network, Page, PageId, Target};
use navigation::{History, StateId};
use paint::{
    DisplayItem, SCROLLBAR_THUMB, SCROLLBAR_TRACK, Step, Viewport, padding_box,
    paint_fragments_with, paint_order, scrollbar_thumb,
};
pub use render::Backend;
use render::{RenderBackend, SoftwareBackend};
use style::animation::Animations;
use style::computed::Overflow;
use style::{CascadeContext, FontMeasure, Media, Styles, Stylesheets};
use text::FontError;

/// How much of the remaining distance to the scroll target the scroll
/// animation covers in one frame of sixty a second, [`FRAME_BUDGET`]
/// (M9.2's lerp, measured in time since M13.4): a 1000px scroll settles
/// in about twenty such frames, a third of a second.
const SCROLL_TICK_FRACTION: f32 = 1.0 / 3.0;
/// Within this distance of the target, the animation lands on it.
const SCROLL_SNAP_PX: f32 = 0.5;

/// The stack a thread that runs the engine needs: its scripts' own
/// (`js::MAX_SCRIPT_STACK`, some 3,000 frames on Windows), the native work a
/// script's call starts under them (`js::NATIVE_STACK`: a page nested as
/// deep as the parser lets, `dom::MAX_DEPTH`, is built into boxes and
/// laid out by recursion, about 7 KiB a level in release and 33 KiB in a
/// debug build), and the engine's own frames above where its realm
/// begins (G253). A realm is made only on a thread with room for it.
/// Windows gives a program's main thread 1 MiB, which a page of 160
/// nested elements overflowed (found at M25); the shell's main thread is
/// given this much (its build script), a renderer process runs its
/// engine on a thread of it, as workers run theirs, and the engine's
/// tests hold a page at the cap to it. It is reserved, not committed:
/// a thread's pages are taken as it uses them.
pub const STACK_SIZE: usize = 40 << 20;

const _: () = assert!(STACK_SIZE >= js::MAX_SCRIPT_STACK + js::NATIVE_STACK + (8 << 20));

/// The clock the engine's tasks, timers and scripts read (M26,
/// `docs/design/events.md`): the time since a start of the caller's. The
/// shell gives the one its frames' times come from; tests give one they
/// move by hand.
pub type Clock = Arc<dyn Fn() -> Duration + Send + Sync>;

/// How long [`Engine::run_tasks`] runs tasks before it leaves the rest
/// for its next call, so that a page's timers cannot keep the window
/// from drawing.
pub const TASK_SLICE: Duration = Duration::from_millis(50);

/// A mouse button (M26.5), by UI Events' `button` numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    /// The main button, usually the left.
    Primary,
    /// The middle button, or the wheel's.
    Auxiliary,
    /// The context menu's, usually the right.
    Secondary,
    Back,
    Forward,
}

impl Button {
    /// Its `button` number.
    fn number(self) -> i16 {
        match self {
            Button::Primary => 0,
            Button::Auxiliary => 1,
            Button::Secondary => 2,
            Button::Back => 3,
            Button::Forward => 4,
        }
    }

    /// Its bit in `buttons`.
    fn bit(self) -> u16 {
        match self {
            Button::Primary => 1,
            Button::Secondary => 2,
            Button::Auxiliary => 4,
            Button::Back => 8,
            Button::Forward => 16,
        }
    }
}

/// The modifier keys held (M26.5), which the pointer's and the keys'
/// events say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
}

/// What the notice says of a tab a script asked for without the user's
/// activation (M37), which is not opened.
pub const POPUP_BLOCKED: &str =
    "A popup was blocked: the page asked for a new tab the user did not ask for";

/// The least time between two timers of a hidden document (M26): its
/// timers run once a second at most, as the reference browser throttles
/// a hidden page's.
pub const HIDDEN_TIMER_PERIOD: Duration = Duration::from_secs(1);

/// The time a frame may take: one of sixty a second (M13.4,
/// `docs/perf-budgets.md`). The scroll animation's rate is given per
/// such a frame too.
pub const FRAME_BUDGET: Duration = Duration::from_nanos(16_666_667);

/// When a frame is drawn, on the caller's clock (M13.4): any clock that
/// does not go backwards, the times only compared with each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameTime {
    /// The time the frame is drawn for: what it shows is advanced to it.
    pub now: Duration,
    /// When the frame should be done; one done later has overrun. Work
    /// that could wait for a later frame would stop at it, but there is
    /// none yet (see `docs/perf-budgets.md`).
    pub deadline: Duration,
}

impl FrameTime {
    /// A frame drawn for `now`, given [`FRAME_BUDGET`].
    pub fn at(now: Duration) -> Self {
        FrameTime {
            now,
            deadline: now + FRAME_BUDGET,
        }
    }
}

/// What a document holds, by part, in bytes (M35.5, [`Engine::memory`]):
/// from the sizes each part knows, not from the allocator, so that a
/// page of a given kind costs the same on every machine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DocumentMemory {
    /// Its nodes and their data.
    pub nodes: usize,
    /// Its computed styles, each distinct one once.
    pub styles: usize,
    /// Its layout, the layout cache's entries and the box tree kept,
    /// each list of fragments once.
    pub layout: usize,
    /// Its images as fetched and decoded, and its gradients.
    pub images: usize,
    /// The layers and tiles the backend holds for it.
    pub layers: usize,
    /// Its realm's heap.
    pub heap: usize,
}

impl DocumentMemory {
    /// All of it.
    pub fn total(&self) -> usize {
        self.nodes + self.styles + self.layout + self.images + self.layers + self.heap
    }
}

/// How long a renderer's views are all hidden before it trims (M35.5).
pub const IDLE_TRIM_AFTER: Duration = Duration::from_secs(30);

/// What a frame took, stage by stage (M13.4), on the engine's own clock,
/// which it reads for nothing else.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// Bringing the computed styles up to date: a restyle, a whole
    /// cascade, or nothing.
    pub style: Duration,
    /// Bringing the layout up to date.
    pub layout: Duration,
    /// Building the display list.
    pub paint: Duration,
    /// Rasterizing it, until its pixels are done.
    pub raster: Duration,
    /// The whole frame: the stages and what holds them together.
    pub total: Duration,
    /// Whether the frame took longer than its deadline allowed.
    pub overran: bool,
    /// The scripts the frame ran before it was drawn (`frame_at`'s):
    /// its animation frame callbacks, `matchMedia()` lists and events,
    /// with the styles and layouts they flushed; apart from `total`.
    /// Amazon's took 80% of its frames' time, which no stage named.
    pub scripts: Duration,
}
/// The scrollbar track's width, in px, at the viewport's right edge.
pub const SCROLLBAR_WIDTH: f32 = 12.0;

/// A browsing session: the document shown, the session history and the
/// documents it keeps, the network, and the rasterizer.
pub struct Engine {
    /// The rasterizer (M19.3, roadmap D3): the software backend unless
    /// the session was made on the GPU's.
    backend: Box<dyn RenderBackend>,
    /// Loaded once and reused every frame — `text::FontCollection::new()`
    /// runs real system-font queries plus file reads/parses (the primary
    /// font and, since M8.1, its per-script fallbacks), not something to
    /// redo per frame. The backend holds a clone of the same collection
    /// (a `FontCollection` clones by sharing its face data).
    layout_fonts: text::FontCollection,
    /// The document shown, with everything made from it.
    shown: Shown,
    /// The session history (M15): its entries, the current one, whose
    /// document is the one shown, and the documents kept for others.
    history: History<Box<Shown>>,
    /// The fetches, the threads they run on and the client they share.
    network: Network,
    /// The navigation whose document is not shown yet, if one is under
    /// way.
    navigation: Option<Navigation>,
    load_state: LoadState,
    /// The last document whose load completed, loaded or failed (M33.8):
    /// what a frame's element hears `load` for, though the document's own
    /// `load` listener navigate on at once.
    completed: Option<PageId>,
    /// How many times a document `document.open()` opened was closed,
    /// its load over again: each is told to a frame's element as a load
    /// of `completed`'s document anew.
    completions: u64,
    /// The waker the caller gave, kept to wake the caller while a parse
    /// has more to do (M24.8).
    waker: Option<loader::Waker>,
    /// Whether requests and `navigator` give D12's compatibility user
    /// agent string (M25).
    compat_user_agent: bool,
    /// Whether scripts run: off unless asked (M24, risk R2).
    scripting: bool,
    /// Whether a document's text is scanned ahead of its parser for
    /// what to preload (M38): on but in benches that compare.
    preload_scanner: bool,
    /// Its way to the GPU (M41, D38): a renderer's client through the
    /// browser, else one of a service in this process.
    gpu: Option<Arc<gpu::GpuClient>>,
    /// What a document's realm may use, the defaults but in tests.
    script_limits: js::Limits,
    /// The agents of the documents of this engine and its frames, by
    /// origin (G90), which its child engines share.
    agents: scripts::Agents,
    /// The crypto lane its documents and their workers share, and its
    /// child engines (G255 step 7): the renderer's.
    lane: scripts::lane::Lane,
    /// What the user should be told of a navigation that showed no page:
    /// a download not saved (M15).
    notice: Option<String>,
    /// The number the next page is given.
    next_page: PageId,
    /// Where the next frames scroll the viewport to, once there is a
    /// layout to find it in: an entry's saved offset, shown again.
    goal: Option<ScrollGoal>,
    /// How many full cascades have run: what proves a resize without
    /// viewport units does not.
    style_runs: u64,
    /// How many element styles restyles have computed (M13.1): what
    /// proves a change restyles what it touches and no more.
    restyled_elements: u64,
    /// The site sweep's split of that style work and the full cascades'
    /// ([`StyleSplit`]).
    style_split: StyleSplit,
    /// How many layouts have run: what proves a scroll does not.
    layout_runs: u64,
    /// The frames drawn, by what wanted each ([`FRAME_CAUSES`]; a frame
    /// wanted by none was the caller's): what the site sweep says a page
    /// left alone still draws, and why.
    frame_causes: [u64; FRAME_CAUSES.len() + 1],
    /// The frames drawn: [`Engine::frame_causes`] counts each by every
    /// cause that wanted it, a frame of two causes twice (2026-12-11:
    /// the sweep's "frames", their sum, read as 79 frames a second).
    frames_drawn: u64,
    /// How many recascades the outer `<svg>`s' trees were built under:
    /// what proves a frame's are built under one, not one each.
    svg_recascades: u64,
    /// How many outer `<svg>` drawings have been drawn (M32): what
    /// proves one rebuilt the same is not drawn again.
    svg_draws: u64,
    /// How many outer `<svg>` trees have been built: what proves one
    /// that read nothing that changed is not built again.
    svg_builds: u64,
    /// How many outer `<svg>` drawings were drawn from a kept prefix:
    /// what proves a change to a drawing's last children draws them
    /// alone.
    svg_prefix_draws: u64,
    /// The rows of the frame its rasters drew anew since the session last
    /// took them ([`Engine::frame_with_damage`]), each `[from, to)`;
    /// `None` when not known: a frame drawn whole, scrolled, or resized
    /// (2026-12-09).
    frame_damage: Option<Vec<(u32, u32)>>,
    /// The size of the frame they are rows of.
    frame_damage_size: (u32, u32),
    /// What the last frame drawn was drawn at: a frame of the animations
    /// alone, all of whose changes are out of view, at the same, shows
    /// that frame's pixels again rather than paint and raster them.
    last_drawn: Option<DrawnAt>,
    /// How many frames showed the last frame's pixels so.
    frames_unpainted: u64,
    /// The last frame left unpainted, its animations' targets all out of
    /// view after its restyle: the targets, the layouts run then, and
    /// what it was drawn at. The next frame's targets, the same, on the
    /// same layout and drawn alike, were out of view before its restyle
    /// as this one found them after, and are not measured again (2c,
    /// 2026-11-26: each measure walked the page's whole paint order).
    unseen_last: Option<(HashSet<NodeId>, u64, DrawnAt)>,
    /// The last hit test's point, what it was made on, and its answer:
    /// asked again of the same point on the same layout, scroll and
    /// document, it answers at once (2c, 2026-11-26: a pointer resting
    /// over a page asked for its cursor and its link, each through
    /// `frame_under` too, four walks of the paint order every frame).
    hit_memo: Option<(HitKey, Hit)>,
    /// What each frame was wanted by before its rendering steps ran, by
    /// [`FRAME_CAUSES`], then none (2b, 2026-11-26): a frame callback's
    /// want is spent by them, and the frame's own count says "asked".
    frame_causes_before: [u64; FRAME_CAUSES.len() + 1],
    /// What the media queries last answered as the styles had them from:
    /// asked again of the same medium, viewport, document, sheets and
    /// whole cascade, they answer the same, and are not evaluated (2c,
    /// 2026-11-26: reddit's frames evaluated every shadow tree's).
    media_held: Option<MediaKey>,
    /// What the observers last measured their targets on, and the
    /// elements whose transforms were patched since (2c, 2026-11-26):
    /// the same again, none of those a target or around one, they are
    /// not measured.
    observed_on: Option<ObservedOn>,
    moved_since_observed: HashSet<NodeId>,
    /// The container sizes the layout's passes take in place of those
    /// they measure, from those: a test's, to make them go round.
    #[cfg(test)]
    container_sizes_given: Option<ContainerSizesGiven>,
    /// What the held lazy images were last measured on: the same again,
    /// they are not.
    lazy_on: Option<(u64, u64, DrawnAt)>,
    /// How many times the media queries were evaluated, for the tests.
    #[cfg(test)]
    media_checks: u64,
    /// The walks of the paint order the unseen check and hit testing
    /// made, for the tests.
    #[cfg(test)]
    walks: (u64, u64),
    /// What the site sweep counted of the documents this engine showed
    /// and left (`sweep`); the shown one's are its scripts'.
    sweep_left: sweep::SweepCounts,
    /// The tests' way to reach a document of the agent not lent (G90):
    /// this engine lends nothing, its document nor its frames.
    #[cfg(test)]
    pub(crate) withhold_lending: bool,
    /// The margins of the iframe this engine's frame is in, which the
    /// document's `body` takes.
    pub(crate) frame_margins: style::FrameMargins,
    /// How many restyles left the layout standing (M22.4): their changes
    /// reached nothing layout reads, or only the transforms and
    /// opacities of boxes, which were written into it.
    layouts_kept: u64,
    /// How many boxes placed in flow the layouts have laid out, and how
    /// many they took from the cache instead: what proves a change lays
    /// out what it reaches and no more.
    boxes_laid_out: u64,
    boxes_reused: u64,
    /// The last frame's size: what scrolling is clamped to.
    viewport: (u32, u32),
    /// The display's scale (M32.4): device pixels to a CSS pixel, 1
    /// unless the shell says otherwise.
    scale: f32,
    /// The user's preferences that media queries ask about (M20).
    preferences: Preferences,
    /// The medium the shown document is styled for: `screen` unless
    /// emulated otherwise.
    media_type: MediaType,
    /// The time of the last frame drawn while a scroll offset was on its
    /// way to its target (M13.4): the next frame advances the animation
    /// by the time since. `None` when none was, so that an animation
    /// begun since starts with one frame's step, however long the
    /// engine was idle.
    animation_clock: Option<Duration>,
    /// What the last frame took (M13.4).
    stats: FrameStats,
    /// Whether the document was replaced or changed, or a scroll offset
    /// set, since the last frame.
    changed: bool,
    /// The animation and transition events the last frame queued, with
    /// those queued between it and the frame before (M22.2).
    events: Vec<AnimationEvent>,
    /// The threads images are read and decoded on (M23).
    decoder: Decoder,
    /// The number the next image is given.
    next_image: u64,
    /// The number the last set of web fonts was given (D54).
    next_font_set: u64,
    /// The clock tasks, timers and scripts read (M26).
    clock: Clock,
    /// The profile what the browsing keeps is written to, and the Web
    /// Storage areas (M28), which scripts reach through their host.
    storage: Arc<Mutex<storage::Storage>>,
    /// The tab's number in its context (M37), whose `sessionStorage`
    /// areas the engine's documents use, and the engine's own number as
    /// one that hears of changes in `storage` events.
    tab: u64,
    listener: u64,
    /// Whether a script opened the tab (M37).
    opened_by_script: bool,
    /// The user's scripting setting while an internal page, whose
    /// scripts always run, is shown (M37).
    own_scripting: Option<bool>,
    /// The user's languages, the most wanted first (M37).
    languages: Vec<String>,
    /// Whether the viewport's scrollbar across is drawn and taken.
    scrollbar_across: bool,
    /// Where the tab's downloads are saved (M37): its context's.
    downloads: downloads::Downloads,
    /// The context the engine joined (M37), whose settings a profile
    /// given it holds.
    context: Option<Context>,
    /// The service workers of the engine's own storage, until it joins a
    /// context (M39).
    own_service_workers: Option<service_worker::ServiceWorkers>,
    /// The Web Storage areas the browser keeps, in a renderer (M34.1); the
    /// storage's own otherwise.
    areas: Option<Arc<dyn storage::Areas>>,
    /// Who its documents' dialogs are asked of (gap batch A, D43): the
    /// browser, in a renderer; no one otherwise.
    asker: Option<Arc<dyn prompts::Asker>>,
    /// The `storage` events queued (M28), and the `BroadcastChannel`
    /// messages (gap batch A), each at the page it goes to.
    storage_events: VecDeque<(PageId, js::Task)>,
    /// The traversals of the session history the shown document's scripts
    /// asked for (`history.go`), each run as a task of its own, by HTML's
    /// session history traversal queue.
    traversals: VecDeque<isize>,
    /// Whether the window is hidden (M26): minimized or covered.
    hidden: bool,
    /// A frame's (the frame-size gap): the version of the document it is
    /// shown in as that one's engine last drove it, and as it last gave
    /// it its size, laid out; a run's read of the size between the two
    /// is of one Chrome would have laid out anew.
    owner_version: Option<u64>,
    owner_pushed: Option<u64>,
    /// The size the document it is shown in first gave the frame, which
    /// its first rendering steps compare with: a frame shown at another
    /// size than that (one made in a `display: none` subtree, 0 by 0,
    /// then shown) hears `resize`, as in the reference browser.
    first_size: Option<(u32, u32)>,
    /// When a hidden document's timer last ran.
    hidden_ran: Option<Duration>,
    /// The animation and transition events the frames queued that the
    /// next frame's rendering steps dispatch (M26).
    pending_events: Vec<AnimationEvent>,
    /// What a document wrote to its console as it was left (M26), for
    /// the next [`Engine::take_console`].
    departed: Vec<ConsoleEntry>,
    /// In a renderer (M34): its link to the browser, and the fetcher of
    /// its frame, which a response handed over is told to; and the frames
    /// of other renderers dropped since the renderer last asked.
    link: Option<Arc<renderer::link::Link>>,
    fetcher: Option<Arc<renderer::link::RemoteFetcher>>,
    dropped_remote: Vec<u32>,
    /// Its last navigation was handed to the renderer of its document's
    /// site (M34): a frame's, its parent's `load` waits until the browser
    /// says it is another renderer's, and then for that frame's load.
    handed_over: bool,
    /// Where the pointer is over the page, in its coordinates, while it
    /// is (M26.4).
    pointer: Option<(f32, f32)>,
    /// The buttons held, as `buttons` has them, and the modifier keys
    /// (M26.5).
    buttons: u16,
    modifiers: Modifiers,
    /// Whether the navigation under way sends a form's POST (M26.9): the
    /// entry its document gets is a posted one.
    posting: bool,
    /// The submission a mixed form page holds back, for its "Send
    /// anyway" (M33.3): dropped by any other navigation.
    pending_form: Option<PendingForm>,
    /// Whether the reload being started bypasses the HTTP cache (M38).
    bypassing_cache: bool,
    /// Whether an error page's "Try again" is the owner's to do (M37):
    /// the page a tab shows for a renderer gone, whose reload is the
    /// tab's. Then whether it was asked for since the owner last asked.
    retry_by_owner: bool,
    retry_asked: bool,
    /// Whether the window has the system's focus, and whether the last
    /// input was a key rather than the pointer (M26.6).
    window_focused: bool,
    keyboard: bool,
    /// Whether the press or release under way is a touch's, whose
    /// pointer events say so.
    touching: bool,
    /// Where the engine is among its tab's frames (M33.2): the top, or a
    /// frame's document under another engine's.
    frame: frames::FrameContext,
    /// The time of the frame being drawn, for the frames drawn into it.
    drawing_at: Option<FrameTime>,
    /// Whether the engine shows the DevTools panel's page (M36); and, for
    /// a page inspected, its answers and events for the panel.
    panel: bool,
    inspected: Vec<String>,
    /// The node the element inspector selected (M36): the console's `$0`.
    selected: Option<NodeId>,
    /// The node the inspector highlights in the page, whether it picks
    /// the node under the pointer, whether the press that picked is down,
    /// the document's version the panel last read, and the frame with
    /// the highlight drawn over it.
    highlighted: Option<NodeId>,
    picking: bool,
    picked_press: bool,
    dom_told: Option<u64>,
    overlay: Vec<u8>,
}

/// The frames' elements in tree order ([`Shown::frame_order`]), with the
/// document's version and the frames' elements, sorted, it is of.
type FrameOrder = (u64, Vec<NodeId>, Vec<NodeId>);

/// A document and everything the engine made from it (M15): what the
/// back-forward cache keeps whole, so that a document shown again needs
/// no cascade and no layout.
struct Shown {
    document: Document,
    /// The document's stylesheets, element by element, with what is
    /// fetched for them, and its URL.
    page: Page,
    /// The stylesheets that apply, prepared for the cascade.
    stylesheets: Stylesheets,
    /// The cascade of the document, computed on first use and dropped
    /// when its stylesheets change, or when the viewport changes and the
    /// document used viewport units (M10.1); a change to the document
    /// restyles it (M13.1).
    styled: Option<CachedStyle>,
    /// The changes made to the document since the cached cascade, in
    /// order, for the next frame to restyle by.
    pending: Vec<Change>,
    /// The document's drains of its journal ([`Document::drains`]) the
    /// cached cascade and `pending` account for: fewer than the
    /// document's while changes taken are on their way to `pending`
    /// (a script run between), when a script's flush may not restyle
    /// the frame's styles by `pending` alone.
    pending_drains: u64,
    /// Whether the stylesheets changed since the cached cascade, which
    /// the next frame cascades the document whole for, as a change of
    /// style from the cached one (M22.1).
    recascade: bool,
    /// The layout of the document for one viewport width, dropped when
    /// the document changes, or the width changes (M9.5).
    layout: Option<CachedLayout>,
    /// The boxes' layouts the next layout may take rather than redo
    /// (M13.2): forgotten where a change reaches, and all of them when
    /// the document is cascaded whole.
    layout_cache: LayoutCache,
    /// The scroll offset shown, and the one being approached.
    scroll_y: f32,
    scroll_target: f32,
    /// The scroll offset across shown, and the one being approached.
    scroll_x: f32,
    scroll_target_x: f32,
    /// Each scroll container's offset (M10.5), by its element's id; one
    /// never scrolled has no entry, and one freed loses its entry.
    element_scroll: HashMap<NodeId, ElementScroll>,
    /// The direction of each scroll container's last relative scroll
    /// that moved it, what `scroll-state(scrolled)` reads (D72).
    scrolled: scroll_state::Scrolled,
    /// What each snapping scroll container is snapped to (CSS Scroll
    /// Snap 1), and the direction of the relative scrolls since it was,
    /// which its next snap goes in.
    snaps: scroll_snap::Snaps,
    snap_direction: scroll_state::Scrolled,
    /// The snap targets each snap container's last `scrollsnapchange`
    /// and `scrollsnapchanging` told (CSS Scroll Snap 2 section 4).
    snap_told: HashMap<scroll_state::Scroller, scroll_snap::Targets>,
    snap_telling: HashMap<scroll_state::Scroller, scroll_snap::Targets>,
    /// The scroll containers the user or a script scrolled, which a
    /// `scroll-initial-target` no longer places (Scroll Snap 2 section
    /// 3).
    moved: HashSet<scroll_state::Scroller>,
    /// A touch's pan under way (see [`Engine::touch_down`]).
    pan: Option<Pan>,
    /// The scroll containers a pan moved whose scroll has not ended: their
    /// `scrollend` waits for the touch to be lifted and their snap.
    unended: HashSet<scroll_state::Scroller>,
    /// The scroll containers a precise scroll (a touchpad's, WebDriver's
    /// wheel) moved at once since their last snap: until that snap, the
    /// scroll is on its way, which the scripts' reads of the offsets do
    /// not snap.
    precise_unsnapped: HashSet<scroll_state::Scroller>,
    /// The initial `about:blank` of a new engine, which the first
    /// navigation replaces (HTML's "is initial about:blank").
    initial: bool,
    /// Whether the back-forward cache may keep the document when it is
    /// left: HTML's "salvageable", which aborting its fetches ends. No
    /// page the browser made is kept.
    salvageable: bool,
    /// For an error page, the error it says.
    failure: Option<LoadError>,
    /// Whether the browser made the page: `about:mirel`, or a page in
    /// place of a response. Only such a page may open `about:` pages.
    made: bool,
    /// The document's icon, once it has arrived.
    icon: Option<Icon>,
    /// The animations the document runs and its timeline (M22.3), which
    /// the cascade keeps.
    animations: RefCell<Animations>,
    /// The caller's time of the first frame drawn for a time while the
    /// document was shown: its timeline's origin.
    timeline_origin: Option<Duration>,
    /// The elements whose animations gave something new at the last
    /// frame's time, for the style stage to restyle.
    animated: Vec<NodeId>,
    /// The document's images (M23).
    images: ImageStore,
    /// Its web fonts (D54), when its sheets have `@font-face` rules or
    /// its scripts added faces.
    web_fonts: Option<web_fonts::WebFonts>,
    /// The faces its scripts added to `document.fonts` (D54), by their
    /// numbers, in order.
    script_fonts: Vec<web_fonts::ScriptFace>,
    /// What its `img`s give a canvas to draw, shared with its scripts'
    /// host (M30).
    drawables: scripts::canvas::SharedDrawables,
    /// Its outer `<svg>`s' render trees and drawings (M32).
    svgs: HashMap<NodeId, SvgDrawing>,
    /// How many frames' display lists the drawings were looked at for:
    /// the clock a kept prefix ages by ([`SVG_PREFIX_FRAMES`]).
    svgs_painted: u64,
    /// When on the timeline the next frame of an animated image the last
    /// frame showed in the viewport comes (M23.1).
    next_image_frame: Option<f64>,
    /// The document's parse, while its body is still arriving or its
    /// parse has more to do (M24.8).
    parsing: Option<Box<loader::Parsing>>,
    /// An SVG document's script elements its XML parser has yet to meet,
    /// while it parses (M32, M35): `Some` until it has met each and none
    /// blocks it.
    unreached: Option<VecDeque<NodeId>>,
    /// The document's scripts (M24).
    scripts: scripts::Scripts,
    /// Its lifecycle events fired so far (M26).
    lifecycle: Lifecycle,
    /// The viewport size and the scroll offsets of the last frame drawn
    /// for a time: a frame that finds them changed fires `resize` and
    /// `scroll` (M26).
    rendered: Option<Rendered>,
    /// The `img` elements told whether their image came, each with the
    /// URL it was told of (M26).
    told: HashMap<NodeId, String>,
    /// The elements hovered, the one under the pointer and its ancestors
    /// (M26.4), and the one the URL's fragment indicates.
    hovered: Vec<NodeId>,
    target: Option<NodeId>,
    /// The element each button went down on, by its number (M26.5); the
    /// elements active while the primary one is held; and whether the
    /// mouse events stand down, a `pointerdown` having been canceled,
    /// until the buttons are all up.
    pressed: [Option<NodeId>; 5],
    active: Vec<NodeId>,
    no_mouse: bool,
    /// The element a Space press is to click when it comes up (M26.6),
    /// and the version of the document the styles were last brought up
    /// to.
    space: Option<NodeId>,
    styled_at: u64,
    /// The text control a press began a selection in, which the pointer
    /// drags while the primary button is held (M26.8).
    selecting: Option<NodeId>,
    /// A drop-down's list while it is open (M26.8).
    popup: Option<select::Popup>,
    /// The frames of its `iframe`s (M33.2), by element.
    frames: HashMap<NodeId, frames::Frame>,
    /// The frames' elements in tree order, as the document's version and
    /// its frames last were: each poll of the network and run of the
    /// tasks walked the whole document for it, frames or not (the site
    /// sweep's reddit: a millisecond a wake).
    frame_order: std::cell::RefCell<Option<FrameOrder>>,
    /// How many times that order was found by a walk: for the tests.
    #[cfg(test)]
    frame_order_walks: std::cell::Cell<u64>,
    /// The `iframe` whose frame the pointer is over, and the one a press
    /// began in while a button is held (M33.2).
    pointer_frame: Option<NodeId>,
    pressed_frame: Option<NodeId>,
    /// What the user's light dismiss, close requests and interest
    /// invokers keep (gap batch H).
    overlays: top_layer::Overlays,
    /// When the user last activated the document (2026-11-20, HTML's
    /// last activation timestamp), which `navigator.userActivation`
    /// tells; a document of its own each, none at first.
    activation: Option<Duration>,
    /// The `content-visibility: auto` elements the rendering updates
    /// have met (gap batch H), and whether each was last found
    /// relevant to the user.
    relevance: HashMap<NodeId, bool>,
    /// What the last layout holds of the elements the rendering updates
    /// watch for their relevance and their sizes, with the layout's run:
    /// found again when the document is laid out again.
    watched: Option<(u64, content_visibility::Watched)>,
}

/// The lifecycle events a document has had (HTML section 8.4.6, "the
/// end"): `readystatechange` as its parse ends, `DOMContentLoaded`, and
/// those of its load.
#[derive(Debug, Clone, Copy, Default)]
struct Lifecycle {
    interactive: bool,
    content_loaded: bool,
    loaded: bool,
}

/// What a frame was drawn at, for the next one's rendering steps.
#[derive(Debug, Clone, Default)]
struct Rendered {
    size: (u32, u32),
    /// The viewport's offset down and across.
    scroll_y: f32,
    scroll_x: f32,
    /// Each scroll container's, down and across.
    element_scroll: HashMap<NodeId, (f32, f32)>,
}

impl Shown {
    /// The next frame cascades the document whole; the styles kept are
    /// stale until then.
    fn set_recascade(&mut self) {
        self.recascade = true;
        if let Some(styled) = self.styled.as_mut() {
            styled.stale = true;
        }
    }

    /// What a rendering of `size` would see of the offsets as they are.
    fn rendered_now(&self, size: (u32, u32)) -> Rendered {
        Rendered {
            size,
            scroll_y: self.scroll_y,
            scroll_x: self.scroll_x,
            element_scroll: self
                .element_scroll
                .iter()
                .map(|(&node, scroll)| (node, (scroll.y, scroll.x)))
                .collect(),
        }
    }

    /// The sizes and scroll states of `layout`'s containers (D72), for a
    /// viewport of `viewport`'s size, at the offsets shown.
    fn container_states(
        &self,
        layout: &DocumentLayout,
        viewport: (f32, f32),
    ) -> style::container::ContainerSizes {
        // No element made a container: nothing to measure (G247).
        if !self
            .styled
            .as_ref()
            .is_some_and(|styled| styled.styles.has_containers)
        {
            return style::container::ContainerSizes::new();
        }
        let scrolled = &self.element_scroll;
        scroll_state::container_states(
            layout,
            &scroll_state::Inputs {
                viewport,
                viewport_scroll: (self.scroll_x, self.scroll_y),
                offsets: &|node| scrolled.get(&node).map_or((0.0, 0.0), |s| (s.x, s.y)),
                scrolled: &self.scrolled,
                snaps: &self.snaps,
            },
        )
    }

    /// `document` with `page` its stylesheets, nothing made from it yet,
    /// at the top.
    fn new(mut document: Document, page: Page) -> Shown {
        document.take_changes();
        let pending_drains = document.drains();
        let stylesheets = page.stylesheets(&document);
        let mut scripts = scripts::Scripts::default();
        if page.is_panel() {
            scripts.make_panel();
        }
        Shown {
            frame_order: std::cell::RefCell::new(None),
            #[cfg(test)]
            frame_order_walks: std::cell::Cell::new(0),
            document,
            page,
            stylesheets,
            styled: None,
            pending: Vec::new(),
            pending_drains,
            recascade: false,
            layout: None,
            layout_cache: LayoutCache::new(),
            scroll_y: 0.0,
            scroll_target: 0.0,
            scroll_x: 0.0,
            scroll_target_x: 0.0,
            element_scroll: HashMap::new(),
            scrolled: HashMap::new(),
            snaps: HashMap::new(),
            snap_direction: HashMap::new(),
            snap_told: HashMap::new(),
            snap_telling: HashMap::new(),
            moved: HashSet::new(),
            pan: None,
            unended: HashSet::new(),
            precise_unsnapped: HashSet::new(),
            initial: false,
            salvageable: true,
            failure: None,
            made: false,
            icon: None,
            animations: RefCell::new(Animations::new()),
            timeline_origin: None,
            animated: Vec::new(),
            images: ImageStore::default(),
            web_fonts: None,
            script_fonts: Vec::new(),
            drawables: Default::default(),
            svgs: HashMap::new(),
            svgs_painted: 0,
            next_image_frame: None,
            parsing: None,
            unreached: None,
            scripts,
            lifecycle: Lifecycle::default(),
            rendered: None,
            told: HashMap::new(),
            hovered: Vec::new(),
            target: None,
            pressed: [None; 5],
            active: Vec::new(),
            no_mouse: false,
            space: None,
            styled_at: 0,
            selecting: None,
            popup: None,
            frames: HashMap::new(),
            pointer_frame: None,
            pressed_frame: None,
            overlays: top_layer::Overlays::default(),
            activation: None,
            relevance: HashMap::new(),
            watched: None,
        }
    }

    /// What the document holds, its layers aside, which the backend
    /// holds (M35.5).
    fn memory(&self) -> DocumentMemory {
        let layout = match &self.layout {
            Some(cached) => self.layout_cache.heap_bytes(&cached.layout),
            None => self.layout_cache.heap_bytes(&DocumentLayout::default()),
        };
        DocumentMemory {
            nodes: self.document.heap_bytes(),
            styles: self
                .styled
                .as_ref()
                .map_or(0, |styled| styled.styles.heap_bytes()),
            layout,
            images: self.images.heap_bytes(),
            layers: 0,
            heap: self.scripts.heap(),
        }
    }

    /// Dispatches `event` at `target` in this document, with what the
    /// run needs lent (M26): whether a listener canceled it.
    fn fire(
        &mut self,
        network: &mut loader::Network,
        window: scripts::WindowEnv,
        ready: scripts::ReadyState,
        target: js::Target,
        event: js::EventInit,
    ) -> Option<bool> {
        let mut lent = scripts::Lent {
            document: &mut self.document,
            frames: Some(&mut self.frames),
            images: None,
            animations: Some(self.animations.get_mut()),
            styled: Some(&mut self.styled),
            page: &mut self.page,
            parser: self.parsing.as_mut().map(|parsing| &mut parsing.load),
            network,
            ready,
            window,
        };
        self.scripts.dispatch(&mut lent, target, event)
    }

    /// Runs one of the top layer's tasks in this document (gap batch H),
    /// with what the run needs lent: its answer, `None` when no realm
    /// runs it.
    fn run_top_layer_task(
        &mut self,
        network: &mut loader::Network,
        window: scripts::WindowEnv,
        ready: scripts::ReadyState,
        task: js::Task,
    ) -> Option<bool> {
        let mut lent = scripts::Lent {
            document: &mut self.document,
            frames: Some(&mut self.frames),
            images: None,
            animations: Some(self.animations.get_mut()),
            styled: Some(&mut self.styled),
            page: &mut self.page,
            parser: self.parsing.as_mut().map(|parsing| &mut parsing.load),
            network,
            ready,
            window,
        };
        self.scripts.run_top_layer_task(&mut lent, &task)
    }

    /// Tells the animations this document's scripts hold what a frame's
    /// update of them did (D75), `text` as the bindings read it, with
    /// what the run needs lent.
    fn tell_animations(
        &mut self,
        network: &mut loader::Network,
        window: scripts::WindowEnv,
        ready: scripts::ReadyState,
        text: String,
    ) {
        let mut lent = scripts::Lent {
            document: &mut self.document,
            frames: Some(&mut self.frames),
            images: None,
            animations: Some(self.animations.get_mut()),
            styled: Some(&mut self.styled),
            page: &mut self.page,
            parser: self.parsing.as_mut().map(|parsing| &mut parsing.load),
            network,
            ready,
            window,
        };
        self.scripts.run_task(&mut lent, js::Task::Animations(text));
    }

    /// Runs the DevTools console's `expression` in this document (M36),
    /// with what the run needs lent: its answer, as JSON.
    fn evaluate(
        &mut self,
        network: &mut loader::Network,
        window: scripts::WindowEnv,
        ready: scripts::ReadyState,
        expression: String,
        selected: Option<NodeId>,
    ) -> Option<String> {
        let mut lent = scripts::Lent {
            document: &mut self.document,
            frames: Some(&mut self.frames),
            images: None,
            animations: Some(self.animations.get_mut()),
            styled: Some(&mut self.styled),
            page: &mut self.page,
            parser: self.parsing.as_mut().map(|parsing| &mut parsing.load),
            network,
            ready,
            window,
        };
        self.scripts.evaluate(&mut lent, expression, selected)
    }
}

/// A navigation under way: the URL navigated to, its document's load,
/// and what showing it does to the session history.
struct Navigation {
    url: Url,
    incoming: Incoming,
    handling: Handling,
    /// When it started: its document's time origin (M26).
    started: scripts::TimeOrigin,
    /// What a frame's local document takes from its creator (M33.2).
    creator: Option<loader::Creator>,
    /// The sandboxing flags its document is made with, its response's
    /// own apart (M33.2): its frame's when it began.
    sandbox: sandbox::Sandbox,
    /// The referrer its request was made with (M33.3), as its first hop
    /// sent it: `document.referrer`.
    referrer: String,
}

/// The document that starts a navigation (M27): its origin, which the
/// request carries, and whether the user's activation of one of its
/// links or controls started it.
struct NavigationSource {
    origin: net::Origin,
    activated: bool,
    /// Its document's policies (M33.1): `upgrade-insecure-requests` for
    /// its navigations, and for a form's, `form-action` at each hop.
    csp: Option<net::csp::Csp>,
    form: bool,
    /// Its document's URL as the referrer, and the referrer policy
    /// (M33.3); none for a link with `rel=noreferrer`.
    referrer: Option<Url>,
    referrer_policy: net::ReferrerPolicy,
}

/// A form's submission a mixed form page holds back (M33.3).
struct PendingForm {
    url: Url,
    post: Option<submit::Post>,
    source: NavigationSource,
}

/// What a navigation's document does to the session history when it is
/// shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Handling {
    /// A new entry after the current one (HTML's "push").
    Push,
    /// A new entry in the current one's place (HTML's "replace").
    Replace,
    /// The current entry's document, fetched again.
    Reload,
    /// The document of the entry at this index, fetched again since none
    /// was kept: a traversal.
    Traverse(usize),
}

/// Where the viewport is to be scrolled once the document is laid out.
#[derive(Debug, Clone, PartialEq)]
enum ScrollGoal {
    /// An entry's saved offset.
    Offset(f32),
    /// The part of the document a URL's fragment indicates (HTML's
    /// "scroll to the fragment").
    Fragment(String),
}

/// How [`Engine::reveal`] brings an element into view.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Reveal {
    /// A fragment's indicated part: its top at the scrollport's top, and
    /// across as near as it shows; smoothly, when its container's
    /// `scroll-behavior` says so, for a navigation within the document.
    Fragment(bool),
    /// A focus's, a typed character's: left where it shows whole,
    /// centred where it does not show, brought to the nearer edge where
    /// it shows in part, as the reference browser reveals them.
    IfNeeded,
}

/// Where a box goes in a scrollport along one axis, as CSSOM View's
/// `ScrollLogicalPosition` says, and the reference browser's "if needed".
#[derive(Debug, Clone, Copy, PartialEq)]
enum Align {
    Start,
    Nearest,
    IfNeeded,
}

impl Align {
    /// How far a scrollport `[start, length]` moves to put a box `[start,
    /// length]` where it says, along one axis.
    fn delta(self, item: (f32, f32), port: (f32, f32)) -> f32 {
        let (start, end) = (item.0 - port.0, item.0 + item.1 - port.0 - port.1);
        let hidden = item.0 + item.1 <= port.0 || item.0 >= port.0 + port.1;
        match self {
            Align::Start => start,
            Align::IfNeeded if hidden => (start + end) / 2.0,
            // Nearest: no move when it is in, else the edge nearer.
            _ if start >= 0.0 && end <= 0.0 => 0.0,
            _ if start < 0.0 && item.1 <= port.1 => start,
            _ if start < 0.0 => end.max(start),
            _ if item.1 <= port.1 => end,
            _ => start,
        }
    }
}

/// What a fragment indicates in a document (HTML's "indicated part").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Indicated {
    /// The top of the document.
    Top,
    Element(NodeId),
}

/// The most bytes an icon is kept with: no icon needs more.
pub const MAX_ICON_BYTES: usize = 1 << 20;

/// The status bubble's notice when a document's realm runs out of
/// memory (M24.7).
const SCRIPTS_STOPPED: &str = "Scripts stopped on this page: out of memory";

/// The tokens a document is parsed by between polls while its bytes
/// arrive (M24.8): the window draws between slices.
const PARSE_SLICE: usize = 4096;

/// Preloads what the scanner found in `parsing`'s text since it last
/// looked (M38), for `page`; scripts when `scripting` and its sandbox
/// let them run; an `img`'s `srcset` chosen for `media` (G35). Not inlined: its requests would widen the parse's
/// frame, below which the document's scripts run (G165).
#[inline(never)]
fn preload_hints(
    network: &mut loader::Network,
    page: &mut loader::Page,
    document: &Document,
    parsing: &mut loader::Parsing,
    scripting: bool,
    media: &Media,
) {
    let hints = parsing.load.take_hints();
    if !hints.is_empty() {
        let scripting = scripting && !page.sandbox().has(sandbox::Sandbox::SCRIPTS);
        parsing
            .hints
            .preload(hints, page, document, scripting, media, network);
    }
}

/// The page of a document parsed from `head`'s response with `load`,
/// its encoding as the load has found it (M24.8), what it takes from a
/// `creator` for a frame's local document (M33.2).
fn parsed_page(
    id: PageId,
    head: &net::Response,
    load: &html::Load,
    creator: Option<&loader::Creator>,
    sandbox: sandbox::Sandbox,
) -> Page {
    let address_space = head.address_space.unwrap_or(net::AddressSpace::Public);
    let encoding = load.encoding().unwrap_or(encoding::UTF_8);
    // An XML document's type is its response's (DOM's content type).
    let content_type = load
        .is_xml()
        .then(|| loader::computed_type(head).essence().to_owned());
    let page = Page::fetched(
        id,
        head.url().clone(),
        encoding,
        load.undecodable(),
        address_space,
    )
    .with_language(loader::content_language(head))
    .with_content_type(content_type)
    .with_csp(net::csp::Csp::from_headers(&head.headers, head.url()))
    .with_referrer_policy(net::ReferrerPolicy::from_headers(&head.headers));
    match creator {
        Some(creator) => page.inheriting(creator),
        None => page,
    }
    .with_sandbox(sandbox)
}

/// Whether `document` has a body: HTML's "allows adding render-blocking
/// elements" no longer holds (section 3.1.6).
fn has_body(document: &Document) -> bool {
    document.document_element().is_some_and(|html| {
        document
            .element_children(html)
            .any(|child| document.tag(child) == Some("body"))
    })
}

/// A document's icon (docs/design/navigation.md, "The icon"): fetched
/// and kept, not shown until images are decoded (M23).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icon {
    /// Where it came from, after any redirects.
    pub url: Url,
    /// Its computed MIME type's essence: an image type.
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

/// A link under the pointer (docs/design/navigation.md, "Links"): an `a`
/// element with an `href`, in the document shown when it was found, and
/// the URL its `href` parses to.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    page: PageId,
    node: NodeId,
    url: Url,
}

impl Link {
    /// The URL the link goes to: its `href` parsed against the
    /// document's base URL, with the document's encoding.
    pub fn url(&self) -> &Url {
        &self.url
    }

    /// The link's element.
    pub fn node(&self) -> NodeId {
        self.node
    }

    /// A link a renderer found (M34.5), known to the browser by its URL
    /// alone: no page of the browser's has it.
    pub(crate) fn remote(url: Url) -> Link {
        Link {
            page: PageId::MAX,
            node: NodeId::from_bits(0).expect("the first slot's first node"),
            url,
        }
    }
}

/// A touch's pan under way (see [`Engine::touch_down`]): where the touch
/// is, the scroll containers around where it went down, innermost last,
/// and the offset, across and down, of each one (the viewport as `None`)
/// it has moved, as it was when it began to.
#[derive(Debug, Clone, Default)]
struct Pan {
    at: (f32, f32),
    chain: Vec<NodeId>,
    from: HashMap<scroll_state::Scroller, (f32, f32)>,
    /// Whether the touch has moved: a pan's, no tap's.
    panned: bool,
}

/// The direction, across and down, from `from` to `to`: -1 left or up,
/// 1 right or down, 0 none.
fn way(from: (f32, f32), to: (f32, f32)) -> [i8; 2] {
    let sign = |a: f32, b: f32| match b.partial_cmp(&a) {
        Some(std::cmp::Ordering::Greater) => 1,
        Some(std::cmp::Ordering::Less) => -1,
        _ => 0,
    };
    [sign(from.0, to.0), sign(from.1, to.1)]
}

/// A scroll container's offset shown, and the one being approached:
/// down, then across.
#[derive(Debug, Clone, Copy, Default)]
struct ElementScroll {
    y: f32,
    target: f32,
    x: f32,
    target_x: f32,
}

struct CachedLayout {
    width: f32,
    /// The viewport height the layout was given; it matters only when
    /// the layout says it depends on it.
    height: f32,
    layout: DocumentLayout,
    /// An empty stand-in for a layout cleared as it was made, which the
    /// next call makes again.
    fallback: bool,
}

struct CachedStyle {
    /// The viewport the cascade resolved its units against.
    viewport: (u32, u32),
    styles: Styles,
    /// The document's version the styles are of, which a script's flush
    /// compares with its own (D75).
    version: u64,
    /// The page's count of CSSOM changes the styles were made at
    /// (`Page::sheets_generation`).
    sheets_generation: u64,
    /// The elements animations acted on when the styles were last made
    /// or restyled: a script's flush restyles them too, an animation
    /// that has finished since having left its value in them.
    animated: Vec<NodeId>,
    /// The document's fonts the styles were made with
    /// ([`scripts::fonts_key`]): a script's flush does not take styles
    /// whose font-relative units measured others.
    fonts: (usize, usize, usize),
    /// Whether the next frame is to cascade the document whole
    /// ([`Shown::set_recascade`]): something they did not see changed,
    /// and a script's flush does not take them.
    stale: bool,
}

/// What may want a frame ([`Engine::needs_frame`]), as the site sweep
/// names each in its count of the frames drawn: the document changed,
/// a canvas drawn, a medium's frame, a scroll on its way, scroll events
/// due, an animation, a frame callback, an event for the rendering
/// steps, a frame's own, a focus fixup, a pan's scroll to end.
pub(crate) const FRAME_CAUSES: [&str; 11] = [
    "changed",
    "canvas",
    "media",
    "scrolling",
    "scrollEvents",
    "animation",
    "frameCallback",
    "renderingEvent",
    "frames",
    "focusFixup",
    "unended",
];

/// The engine's fonts, lent to the cascade for the font-relative units.
struct FontMeasurer<'a>(&'a text::FontCollection);

/// An outer `<svg>`'s render tree (M32), as the document and its styles
/// stood (`key`) for a viewport `size` CSS pixels big, and its last
/// drawing: its size in raster pixels, its frame and its pixels.
struct SvgDrawing {
    key: SvgKey,
    size: (f32, f32),
    /// Whether nothing it read has changed since it was built
    /// ([`Engine::svgs_touched`], [`Engine::svgs_changed`]).
    fresh: bool,
    /// What it read from outside its subtree.
    reads: svg::Reads,
    tree: Arc<svg::Tree>,
    drawn: Option<SvgPixels>,
    /// The drawing of the tree this one's replaced, kept until this one
    /// is drawn: when that comes out the same pixels, it is that frame
    /// still, so that the display list is the last one's and nothing is
    /// drawn again (the site sweep's reddit: a spinner's circles moved
    /// each frame inside an icon that showed none of them, and the
    /// raster drew 800,000 pixels a frame). With it, the tree it was
    /// drawn from, whose first children that this one's are kept
    /// ([`SvgDrawing::prefix`]).
    previous: Option<(SvgPixels, Arc<svg::Tree>)>,
    /// The drawing as it stood after the first of its root's children,
    /// those before the first that changed, kept while the drawing
    /// changes after them ([`svg::draw_keeping`]).
    prefix: Option<SvgPrefix>,
}

/// An outer `<svg>`'s drawing: its size in raster pixels, its frame and
/// its pixels.
type SvgPixels = ((u32, u32), u32, Arc<images::Image>);

/// A drawing kept as it stood after its root's first children: the tree
/// and the raster and matrix it was drawn from, and the frame
/// ([`Shown::svgs_painted`]) it was last drawn from.
struct SvgPrefix {
    prefix: Arc<svg::Prefix>,
    tree: Arc<svg::Tree>,
    raster: (u32, u32),
    base: canvas::Matrix,
    used: u64,
}

/// The frames a kept prefix not drawn from stays: past them its drawing
/// has stopped changing, and it is let go.
const SVG_PREFIX_FRAMES: u64 = 60;

/// The most bytes a drawing is kept for as a prefix: a larger drawing's
/// is not kept.
const MAX_SVG_PREFIX_RASTER: u64 = 16 << 20;

/// The most bytes the kept prefixes of a document take, the least lately
/// drawn from let go past it.
const MAX_SVG_PREFIX_BYTES: usize = 64 << 20;

/// Whether a drawing drawn from a kept prefix is drawn whole too and
/// compared: in debug and test builds, where one that differs fails.
const CHECK_SVG_PREFIXES: bool = cfg!(debug_assertions);

/// Outer `<svg>`s by their viewports' sizes, in CSS pixels.
type SvgsWanted = Vec<(NodeId, (f32, f32))>;

/// What an outer `<svg>`'s tree was built under, besides the elements
/// it read: the whole cascades run (the root element's font size
/// changed among them, which its `rem`s read), the document's fonts
/// ([`scripts::fonts_key`]) and the viewport.
type SvgKey = (u64, (usize, usize, usize), (u32, u32));

/// Whether a tree judged fresh is built anyway and compared with the one
/// kept: in debug and test builds, where one kept stale fails.
const CHECK_KEPT_SVG_TREES: bool = cfg!(debug_assertions);

/// Lands an outer `<svg>`'s drawing, `[x, y, w, h]` under `matrix`, on
/// whole device pixels where the matrix only translates and scales it,
/// as replaced content is snapped (M32.4): its raster then drawn a pixel
/// to a pixel, as sharp at a display's scale as at 1, and alike on
/// either backend, whose samplings of an image between pixels differ by
/// half of one.
fn snap_svg(matrix: &style::transform::Matrix, [x, y, w, h]: [&mut f32; 4]) {
    let Some([a, _, _, d, e, f]) = matrix
        .to_2d()
        .filter(|_| matrix.translates_and_scales_only())
    else {
        return;
    };
    let snap = |v: f32, scale: f32, offset: f32| ((v * scale + offset).round() - offset) / scale;
    let (x0, y0) = (snap(*x, a, e), snap(*y, d, f));
    let (x1, y1) = (snap(*x + *w, a, e), snap(*y + *h, d, f));
    (*x, *y, *w, *h) = (x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0));
}

/// Moved on by each drawing of an outer `<svg>`, in any document of any
/// engine: the frame its image is shown as, so that a new drawing is
/// never taken for the last, nor another document's of a node of the
/// same number (the GPU's textures are kept by image and frame).
static SVG_FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The raster size an `<svg>` landing on `(w, h)` raster pixels is
/// drawn at: whole pixels, at least one each way, and at most
/// `svg::MAX_SVG_PIXELS` in all, the largest that fits kept in its
/// ratio (the shown image then stretched to its place).
/// `tree` drawn whole by `base` on a raster `raster` big.
fn svg_drawn(
    tree: &svg::Tree,
    base: &canvas::Matrix,
    raster: (u32, u32),
) -> Option<Arc<images::Image>> {
    let mut bitmap = canvas::Canvas::new(raster.0, raster.1, false);
    svg::draw(tree, &mut bitmap, base);
    bitmap.snapshot()
}

fn svg_raster_size((w, h): (f32, f32)) -> (u32, u32) {
    let (w, h) = (f64::from(w.max(1.0)), f64::from(h.max(1.0)));
    let most = svg::MAX_SVG_PIXELS as f64;
    // Within the bound, whole pixels below it; else up to whole ones.
    let side = |v: f64| {
        let v = if w * h > most {
            (v * (most / (w * h)).sqrt()).floor()
        } else {
            v.ceil()
        };
        (v.max(1.0) as u32).min(canvas::MAX_CANVAS_SIDE)
    };
    (side(w), side(h))
}

/// The size in raster pixels each way that `image`, one tile `tile` of
/// it in the coordinates `matrix` maps to the raster's, is drawn at
/// (M23.5): the whole image's, of which a slice is drawn, as its pixels
/// lie before they are turned.
fn drawn_size(
    matrix: &style::transform::Matrix,
    tile: [f32; 4],
    image: &paint::ImageRef,
) -> (f32, f32) {
    let (mut w, mut h) = matrix
        .bounds(tile[0], tile[1], tile[2], tile[3])
        .map_or((tile[2], tile[3]), |(l, t, r, b)| (r - l, b - t));
    if let Some([x0, y0, x1, y1]) = image.crop {
        w /= (x1 - x0).max(f32::EPSILON);
        h /= (y1 - y0).max(f32::EPSILON);
    }
    if image.orientation.swaps_sides() {
        (w, h) = (h, w);
    }
    (w, h)
}

/// The stylesheets `page` gives, its shadow trees' with them (D69),
/// the sets of `previous`'s trees of the same sheets kept.
fn stylesheets_of(page: &loader::Page, document: &Document, previous: &Stylesheets) -> Stylesheets {
    page.stylesheets_reusing(document, Some(previous))
}

/// Whether `stylesheets` are those `page` gives in `document`: its
/// sheets, their scoping roots, the properties its scripts registered,
/// and its shadow trees' sheets (D69).
fn same_sheets(page: &loader::Page, document: &Document, stylesheets: &Stylesheets) -> bool {
    page.sheets() == stylesheets.sheets()
        && page.scope_roots(document) == stylesheets.scope_roots()
        && page.registered_properties() == stylesheets.registered()
        && stylesheets.same_shadow_trees(&page.shadow_sheets(document))
}

/// Whether `change` may change the images the document's `img` elements
/// show: nodes in or out, a `src`, or an `href` that may be a base URL's.
fn may_touch_images(change: &Change) -> bool {
    match change {
        Change::Inserted { .. } | Change::Removed { .. } | Change::Everything => true,
        Change::AttributeChanged { name, .. } => matches!(name.as_str(), "src" | "href" | "poster"),
        Change::TextChanged { .. }
        | Change::StateChanged { .. }
        | Change::ControlChanged { .. }
        | Change::Moved { .. }
        | Change::FlatTree { .. } => false,
    }
}

/// Whether layout reads `change` whatever the styles: a change of the
/// document's structure or text, of a table's spans (M22.4), of what a
/// form control shows (M26.7), or of a canvas's size (M33).
fn read_by_layout(change: &Change) -> bool {
    match change {
        Change::AttributeChanged { name, .. } => {
            matches!(
                name.as_str(),
                "colspan" | "rowspan" | "span" | "src" | "alt" | "width" | "height"
            ) || layout::shown_by_controls(name)
        }
        _ => true,
    }
}

/// Whether `node` is drawn within an outer `<svg>` rather than laid out
/// (M32): a node inside one, the outer `<svg>` itself apart.
fn in_svg_content(document: &Document, node: NodeId) -> bool {
    // From the parent up: an outer svg's own is no SVG element.
    let mut at = document.parent(node);
    while let Some(n) = at {
        if layout::is_outer_svg(document, n) {
            return true;
        }
        if document.svg_tag(n).is_none() {
            return false;
        }
        at = document.parent(n);
    }
    false
}

/// The nodes `changes` moved (`moveBefore`, D59), which keep what they
/// hold where a node taken out loses it.
pub(crate) fn moved_nodes(changes: &[Change]) -> HashSet<NodeId> {
    changes
        .iter()
        .filter_map(|change| match change {
            Change::Moved { child, .. } => Some(*child),
            _ => None,
        })
        .collect()
}

/// Whether `change` is within an outer `<svg>`'s content (M32), which
/// its drawing shows and layout does not read.
fn change_in_svg(document: &Document, change: &Change) -> bool {
    match change {
        Change::Inserted { parent, .. } | Change::Removed { parent, .. } => {
            layout::is_outer_svg(document, *parent) || in_svg_content(document, *parent)
        }
        Change::AttributeChanged { element, .. }
        | Change::StateChanged { element, .. }
        | Change::ControlChanged { element } => in_svg_content(document, *element),
        Change::TextChanged { node } | Change::FlatTree { node } => in_svg_content(document, *node),
        Change::Everything | Change::Moved { .. } => false,
    }
}

/// What a cascade of a document knows from outside it: the `viewport`,
/// the engine's fonts as `fonts` measures them, the `language` its
/// response gave, the `media` it is shown on, and the `animations` it
/// runs.
fn cascade_context<'a>(
    viewport: (u32, u32),
    fonts: &'a FontMeasurer<'a>,
    page: &'a Page,
    media: Media,
    animations: &'a RefCell<Animations>,
    frame_margins: style::FrameMargins,
) -> CascadeContext<'a> {
    CascadeContext {
        viewport_width: viewport.0 as f32,
        viewport_height: viewport.1 as f32,
        fonts: Some(fonts),
        language: page.language(),
        media,
        animations: Some(animations),
        // Its `style` attributes as its policies allow them (M33.1).
        inline_styles: Some(page),
        frame_margins,
        top_layer: None,
    }
}

impl FontMeasure for FontMeasurer<'_> {
    fn units(&self, font: &style::computed::FontProps, font_size_px: f32) -> style::FontUnits {
        font_units(self.0, font, font_size_px)
    }
}

/// The changes in `document`'s journal from `before` on: all of it when
/// it overflowed since.
/// The style work a session has done, as the site sweep reports it
/// (2026-12-08: Proton's style time was all in its frames' restyles,
/// which one count lumped with the container queries' and which left
/// the full cascades out).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StyleSplit {
    /// Elements the frames' restyles computed a style for.
    pub frames: u64,
    /// Elements restyled as container queries' containers took sizes.
    pub containers: u64,
    /// Whole cascades run.
    pub cascades: u64,
    /// The nodes the documents held at those cascades.
    pub cascade_nodes: u64,
}

impl StyleSplit {
    /// Counts a whole cascade of a document of `nodes` nodes.
    fn cascaded(&mut self, nodes: usize) {
        self.cascades += 1;
        self.cascade_nodes += nodes as u64;
    }

    /// Adds `other`'s, a frame's.
    pub(crate) fn add(&mut self, other: StyleSplit) {
        self.frames += other.frames;
        self.containers += other.containers;
        self.cascades += other.cascades;
        self.cascade_nodes += other.cascade_nodes;
    }
}

fn changes_since(document: &Document, before: usize) -> &[dom::Change] {
    let changes = document.changes();
    match changes.first() {
        Some(dom::Change::Everything) => changes,
        _ => changes.get(before..).unwrap_or(changes),
    }
}

/// The figures of the first available font of `font` among `fonts` at
/// `font_size_px` (Values 4 section 6.1.1): its x-height, its zero's
/// advance (by the font's chain, as text is), its cap height, its water
/// ideograph's advance and its normal line's height.
pub(crate) fn font_units(
    fonts: &text::FontCollection,
    font: &style::computed::FontProps,
    font_size_px: f32,
) -> style::FontUnits {
    let chosen = layout::font::font_of_props(fonts, Some(font));
    let face = fonts.face(chosen.face);
    let zero = fonts.measure_in(chosen, "0", font_size_px);
    style::FontUnits {
        x_height: face.x_height(font_size_px),
        zero_advance: if zero > 0.0 { zero } else { font_size_px * 0.5 },
        cap_height: face.cap_height(font_size_px),
        ic_advance: face.ic_advance(font_size_px),
        normal_line_height: face.metrics(font_size_px).line_height(),
    }
}

/// The scrollbar's geometry for the last frame (M9.2), in viewport
/// pixels: the track at the right edge and the thumb within it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scrollbar {
    /// The track: `x` is its left edge, `w` its width, `h` the viewport's
    /// height (it starts at the top).
    pub x: f32,
    pub w: f32,
    pub h: f32,
    /// The thumb's top and height within the track.
    pub thumb_y: f32,
    pub thumb_h: f32,
}

/// The scrollbar across, at the bottom edge, for the last frame, in
/// viewport pixels: the track from the left edge, as wide as the
/// viewport less the scrollbar down when there is one, and the thumb.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollbarAcross {
    /// The track: `y` is its top edge, `h` its height, `w` its width.
    pub y: f32,
    pub h: f32,
    pub w: f32,
    /// The thumb's left edge and width within the track.
    pub thumb_x: f32,
    pub thumb_w: f32,
}

impl ScrollbarAcross {
    /// Whether a viewport point is on the track (thumb included).
    pub fn contains(&self, x: f32, y: f32) -> bool {
        y >= self.y && y < self.y + self.h && x >= 0.0 && x < self.w
    }

    /// Whether a viewport point is on the thumb.
    pub fn thumb_contains(&self, x: f32, y: f32) -> bool {
        self.contains(x, y) && x >= self.thumb_x && x < self.thumb_x + self.thumb_w
    }
}

impl Scrollbar {
    /// Whether a viewport point is on the track (thumb included).
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= 0.0 && y < self.h
    }

    /// Whether a viewport point is on the thumb.
    pub fn thumb_contains(&self, x: f32, y: f32) -> bool {
        self.contains(x, y) && y >= self.thumb_y && y < self.thumb_y + self.thumb_h
    }
}

impl Engine {
    /// Creates a session showing the initial `about:blank`, with the
    /// system's fonts, drawing in software.
    pub fn new() -> Result<Self, FontError> {
        Ok(Self::with_fonts(text::FontCollection::system()?))
    }

    /// Creates a session with the system's fonts on `backend` (M19.3):
    /// the GPU's where the machine has an adapter and the build has
    /// the backend, else the software's, with why the GPU's could not
    /// be had. [`Engine::backend`] says which it is on.
    pub fn new_on(backend: Backend) -> Result<(Self, Option<String>), FontError> {
        let fonts = text::FontCollection::system()?;
        match backend {
            Backend::Software => Ok((Self::with_fonts(fonts), None)),
            Backend::Gpu => match Self::on_gpu(fonts.clone()) {
                Ok(engine) => Ok((engine, None)),
                Err(why) => Ok((Self::with_fonts(fonts), Some(why))),
            },
        }
    }

    /// Creates a session with `fonts` on the GPU backend (M19.3), or
    /// says why there is none to be had.
    #[cfg(feature = "gpu")]
    pub fn on_gpu(fonts: text::FontCollection) -> Result<Self, String> {
        let backend =
            render::gpu::GpuBackend::with_fonts(fonts.clone()).map_err(|e| e.to_string())?;
        Ok(Self::with_backend(fonts, Box::new(backend)))
    }

    /// Creates a session with `fonts` on the GPU backend (M19.3), or
    /// says why there is none to be had: this build has none.
    #[cfg(not(feature = "gpu"))]
    pub fn on_gpu(fonts: text::FontCollection) -> Result<Self, String> {
        let _ = fonts;
        Err("this build has no GPU backend".to_owned())
    }

    /// Creates a session showing the initial `about:blank`, as HTML's
    /// new navigable does (M15), with fonts already loaded (a test's
    /// bundled font, say), drawing in software. Layout and the
    /// rasterizer share the collection by cloning its handles.
    pub fn with_fonts(fonts: text::FontCollection) -> Self {
        Self::with_backend(fonts.clone(), Box::new(SoftwareBackend::with_fonts(fonts)))
    }

    /// Creates a session showing the initial `about:blank` with
    /// `fonts`, drawing on `backend`, which must be over the same
    /// fonts.
    pub fn with_backend(fonts: text::FontCollection, backend: Box<dyn RenderBackend>) -> Self {
        // The checks constraint validation needs from above dom (M26.9b).
        dom::validity::install(dom::validity::Checks {
            pattern: js::pattern_matches,
            url: |text| Url::parse(text).is_ok(),
        });
        let mut network = Network::new();
        let mut page = Page::given(0);
        let document = parsed_or_empty("");
        page.begin(&document, &mut network, &Media::default());
        let mut shown = Shown::new(document, page);
        shown.initial = true;
        let blank = Url::parse("about:blank").expect("about:blank parses");
        let mut storage = storage::Storage::new();
        storage.set_cache(network.cache());
        let storage = Arc::new(Mutex::new(storage));
        let listener = storage
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .listen();
        let own_service_workers = Some(scripts::service_workers::in_process(
            storage.clone(),
            network.client(),
        ));
        if let Some(workers) = &own_service_workers {
            network.intercept_with(workers.downgrade());
        }
        Engine {
            backend,
            decoder: Decoder::new(Some(fonts.clone())),
            layout_fonts: fonts,
            shown,
            history: History::new(Some(blank)),
            network,
            navigation: None,
            load_state: LoadState::Loaded,
            completed: None,
            completions: 0,
            waker: None,
            compat_user_agent: true,
            scripting: false,
            preload_scanner: true,
            gpu: gpu::local_client(),
            script_limits: js::Limits::default(),
            agents: scripts::Agents::default(),
            lane: scripts::lane::Lane::default(),
            notice: None,
            next_page: 1,
            goal: None,
            style_runs: 0,
            restyled_elements: 0,
            style_split: StyleSplit::default(),
            layout_runs: 0,
            frame_causes: [0; FRAME_CAUSES.len() + 1],
            frames_drawn: 0,
            svg_recascades: 0,
            svg_draws: 0,
            svg_builds: 0,
            svg_prefix_draws: 0,
            frame_damage: None,
            frame_damage_size: (0, 0),
            last_drawn: None,
            frames_unpainted: 0,
            unseen_last: None,
            hit_memo: None,
            frame_causes_before: [0; FRAME_CAUSES.len() + 1],
            media_held: None,
            observed_on: None,
            moved_since_observed: HashSet::new(),
            #[cfg(test)]
            container_sizes_given: None,
            lazy_on: None,
            #[cfg(test)]
            media_checks: 0,
            #[cfg(test)]
            walks: (0, 0),
            sweep_left: sweep::SweepCounts::default(),
            #[cfg(test)]
            withhold_lending: false,
            frame_margins: style::FrameMargins::default(),
            layouts_kept: 0,
            boxes_laid_out: 0,
            boxes_reused: 0,
            viewport: (0, 0),
            scale: 1.0,
            preferences: Preferences::default(),
            media_type: MediaType::Screen,
            animation_clock: None,
            stats: FrameStats::default(),
            changed: true,
            events: Vec::new(),
            next_image: 0,
            next_font_set: 0,
            clock: {
                let made = Instant::now();
                Arc::new(move || made.elapsed())
            },
            storage,
            tab: 0,
            listener,
            opened_by_script: false,
            own_scripting: None,
            languages: vec!["en-US".to_owned(), "en".to_owned()],
            scrollbar_across: false,
            downloads: downloads::Downloads::new(),
            context: None,
            own_service_workers,
            areas: None,
            asker: None,
            storage_events: VecDeque::new(),
            traversals: VecDeque::new(),
            hidden: false,
            owner_version: None,
            owner_pushed: None,
            first_size: None,
            hidden_ran: None,
            pending_events: Vec::new(),
            departed: Vec::new(),
            link: None,
            fetcher: None,
            dropped_remote: Vec::new(),
            handed_over: false,
            pointer: None,
            buttons: 0,
            modifiers: Modifiers::default(),
            posting: false,
            pending_form: None,
            bypassing_cache: false,
            retry_by_owner: false,
            retry_asked: false,
            window_focused: true,
            keyboard: false,
            touching: false,
            frame: frames::FrameContext::top(),
            drawing_at: None,
            panel: false,
            inspected: Vec::new(),
            selected: None,
            highlighted: None,
            picking: false,
            picked_press: false,
            dom_told: None,
            overlay: Vec::new(),
        }
    }

    /// The fonts the engine draws with, for the browser's own interface
    /// to draw with too (M15): a clone shares their handles.
    pub fn fonts(&self) -> &text::FontCollection {
        &self.layout_fonts
    }

    /// Replaces the session document by parsing HTML `source` and
    /// installing it as [`Engine::set_document`] does. A source the
    /// parser refuses leaves the session as it was.
    pub fn load_document(&mut self, source: &str) {
        if let Ok(parsed) = html::parse_document(source) {
            self.set_document(Document::from_node(&parsed));
        }
    }

    /// Makes `document` the session document (M13.5), the only entry
    /// of a new session history, with no URL (M15): its `<style>`
    /// elements are parsed into stylesheets, the cascade and layout
    /// caches, the layout cache's boxes among them, and the glyph cache
    /// start over, every scroll offset is dropped and the document
    /// starts at the top. Its journal of changes is emptied, since the
    /// engine has seen nothing of it yet. The document has no URL and
    /// fetches nothing, so its `<link>` elements and `@import` rules
    /// bring no sheets. A navigation under way, the fetches of the page
    /// shown and the documents the history kept are dropped, and the
    /// load state is [`LoadState::Loaded`].
    pub fn set_document(&mut self, document: Document) {
        self.cancel_navigation();
        let mut page = Page::given(self.new_page_id());
        let media = self.media(self.viewport);
        page.begin(&document, &mut self.network, &media);
        let left = self.show(Shown::new(document, page));
        self.network.cancel(left.page.id(), None);
        self.history = History::new(None);
        self.goal = None;
        self.load_state = LoadState::Loaded;
        // Its `srcdoc` frames (M33.2), which its load waits for; one with
        // a `src` fetches nothing.
        self.update_frames();
        if !self.shown.frames.is_empty() {
            self.load_state = LoadState::Loading;
        }
    }

    /// Shows `shown` in place of the document shown, which it returns:
    /// the frame and the glyph cache start over, and the scroll
    /// animation's clock.
    fn show(&mut self, shown: Shown) -> Shown {
        let left = std::mem::replace(&mut self.shown, shown);
        self.shown.scripts.ensure_lane(&self.lane);
        self.sweep_left.add(left.scripts.sweep());
        // The tab knows the frame's document's origin, and its ports are
        // the tab's (M33.2).
        let mut tree = frames::lock(&self.frame.tree);
        tree.set_document(
            self.frame.id,
            self.shown.page.origin().clone(),
            self.shown.page.sandbox(),
        );
        let router = tree.router();
        drop(tree);
        self.shown.scripts.use_router(router);
        // A document shown again from the cache has its frames already
        // (M33.2); a new one's are made after it is shown.
        if !self.shown.frames.is_empty() {
            self.sync_frame_children();
        }
        let origin = self.time_origin();
        self.shown.scripts.set_time_origin(origin);
        self.backend.clear_glyph_cache();
        self.backend.forget_frame();
        self.animation_clock = None;
        self.events.clear();
        self.changed = true;
        left
    }

    /// Leaves `left`, the document of document state `state`: its
    /// fetches are aborted, and the back-forward cache keeps it if it is
    /// salvageable — no fetch was aborted for it, now or by a stop — and
    /// an entry still has its state. Its realm goes with it, its garbage
    /// collected, unless the realm died (M24).
    fn leave(&mut self, mut left: Shown, state: StateId) {
        let aborted = self.network.cancel(left.page.id(), None);
        let decoding = self.decoder.busy(left.page.id());
        self.decoder.forget(left.page.id());
        // A frame's history keeps no document, and a document is kept
        // with its frames only when they loaded (M33.2).
        let kept = left.salvageable
            && !aborted
            && !decoding
            && !left.initial
            && left.parsing.is_none()
            && left.scripts.keepable()
            && !self.frame.is_frame()
            && left.frames.values().all(frames::Frame::settled)
            // The browser's own pages are made again (M37): their scripts
            // run whatever the setting the page coming back has.
            && !left.page.url().is_some_and(internal::is_internal);
        self.unload(&mut left, kept);
        // A frame's document left goes: a script holding its window
        // finds the frame's next document through it (G90 phase 3).
        if !kept && self.frame.is_frame() {
            // Its initial blank's window, whose state a script set is not
            // kept for a document of its origin (HTML reuses that
            // `Window`): counted for the sweep.
            let blank = left.initial && left.page.origin() == self.shown.page.origin();
            left.scripts.navigated(blank);
            self.sweep_left.blank_window_state_lost += left.scripts.sweep().blank_window_state_lost;
        }
        if kept {
            left.scripts.collect();
            // Its decoded images go, decoded again if it is shown, and
            // what it holds then is what the cache counts (M35.5).
            left.images.let_go_of_pixels();
            let bytes = left.memory().total();
            // What the cache lets go is dropped here.
            drop(self.history.keep(state, Box::new(left), bytes));
        } else {
            self.network.set_partition(left.page.id(), None);
            self.network.set_csp(left.page.id(), None);
            self.network.set_referrer_policy(left.page.id(), None);
            self.network.set_local_network(left.page.id(), None);
        }
    }

    /// HTML's "unload a document" for `left`, a document no longer shown
    /// (M26): `pagehide`, saying whether the cache keeps it, and `unload`
    /// if not; what it writes to its console as it goes reaches the
    /// engine's.
    fn unload(&mut self, left: &mut Shown, kept: bool) {
        // Its frames' documents first, as HTML unloads a document's
        // descendants (M33.2); they stop with it.
        for frame in left.frames.values_mut() {
            frame.engine.unload_shown(kept);
            if !kept {
                frame.engine.stop();
            }
            self.departed.extend(frame.engine.take_console());
        }
        // What the engine said to a document whose scripts do not run
        // is the tab's too (M33.2: a sandboxed one's).
        if !self.scripting || left.made || left.page.sandbox().has(sandbox::Sandbox::SCRIPTS) {
            let lines = left.scripts.take_console();
            let lines = self.frame_lines(lines, left.page.url());
            self.departed.extend(lines);
            return;
        }
        // A document being unloaded asks nothing (D43).
        let mut window = self.window_env();
        window.asker = None;
        let ready = if left.lifecycle.loaded {
            scripts::ReadyState::Complete
        } else {
            scripts::ReadyState::Interactive
        };
        left.fire(
            &mut self.network,
            window.clone(),
            ready,
            js::Target::Window,
            js::EventInit::new("PageTransitionEvent", "pagehide")
                .with("bubbles", js::Field::Bool(true))
                .with("cancelable", js::Field::Bool(true))
                .with("persisted", js::Field::Bool(kept)),
        );
        if !kept {
            left.fire(
                &mut self.network,
                window,
                ready,
                js::Target::Window,
                js::EventInit::new("Event", "unload"),
            );
        }
        left.document.take_changes();
        let lines = left.scripts.take_console();
        let lines = self.frame_lines(lines, left.page.url());
        self.departed.extend(lines);
    }

    fn new_page_id(&mut self) -> PageId {
        let id = self.next_page;
        self.next_page += 1;
        id
    }

    /// Navigates to `url`, as the user asks with the address field or
    /// the command line (docs/design/navigation.md, "Navigating"): HTML's
    /// navigate, with no source document. The new entry replaces the
    /// current one when `url` is the current entry's URL, or the
    /// document shown is the initial `about:blank`; otherwise it is
    /// pushed after it. The document is fetched on a thread of its own,
    /// in place of any navigation under way, which is aborted; the page
    /// shown stays until the new document has arrived and so have the
    /// stylesheets the parser met before its `<body>`, or they have
    /// failed. [`Engine::poll_network`] takes the results, and
    /// [`Engine::load_state`] says where the navigation stands.
    pub fn navigate(&mut self, url: Url) {
        self.navigate_replacing(url, false, None);
    }

    /// [`Engine::navigate`], the new entry in the current one's place when
    /// `replace`, as `location.replace` asks (M25), started by the
    /// document `source` names, if any, rather than by the user (M27).
    fn navigate_replacing(&mut self, url: Url, replace: bool, source: Option<NavigationSource>) {
        let current = self.history.current().url.clone();
        let handling = if replace || self.shown.initial || current.as_ref() == Some(&url) {
            Handling::Replace
        } else {
            Handling::Push
        };
        // A URL that differs from the current entry's only in having a
        // fragment is a navigation to that fragment, unless the page
        // shown is an error page, which no fragment could name a part
        // of: there the user wants the URL tried again.
        let same_document = url.fragment().is_some()
            && self.shown.failure.is_none()
            && current
                .as_ref()
                .is_some_and(|current| current.without_fragment() == url.without_fragment());
        if same_document {
            self.navigate_to_fragment(url, handling, None);
        } else {
            self.start_navigation_with(url, handling, None, source);
        }
    }

    /// The document shown, as the source of a navigation it starts (M27):
    /// by the user's activation of one of its links or controls, or not.
    fn navigation_source(&self, activated: bool) -> NavigationSource {
        NavigationSource {
            origin: self.shown.page.origin().clone(),
            activated,
            csp: Some(self.shown.page.policies().clone()),
            form: false,
            referrer: self.shown.page.url().cloned(),
            referrer_policy: self.shown.page.referrer_policy(&self.shown.document),
        }
    }

    /// `source` as element `element`'s `referrerpolicy` and `rel` have it
    /// (M33.3): a link's own policy, and no referrer for `noreferrer`.
    fn element_referrer(&self, mut source: NavigationSource, element: NodeId) -> NavigationSource {
        let document = &self.shown.document;
        if let Some(policy) = document
            .attr(element, "referrerpolicy")
            .and_then(net::ReferrerPolicy::parse)
        {
            source.referrer_policy = policy;
        }
        if loader::has_token(document.attr(element, "rel"), "noreferrer") {
            source.referrer = None;
        }
        source
    }

    /// Whether the shown document's `form-action` lets a form be
    /// submitted to `url` (M33.1): its violations on the console.
    pub(crate) fn form_action_allows(&mut self, url: &Url) -> bool {
        let violations = self
            .shown
            .page
            .csp(&self.shown.document)
            .form_action_violations((url, url), 0);
        let allowed = net::csp::enforced(violations.clone()).is_ok();
        let Shown {
            scripts,
            page,
            document,
            ..
        } = &mut self.shown;
        scripts.report_violations(page, document, violations, (None, 0));
        allowed
    }

    /// HTML's "navigate to a fragment": a new entry for `url`, pushed or
    /// put in the current one's place, with the current entry's document
    /// state, so the document stays and only its URL changes; it scrolls
    /// to the fragment at once, as laid out now, as the reference browser
    /// does, and again at the next frame. Nothing is fetched, and a
    /// navigation under way goes on, unless it fetches the current
    /// entry's document again for a reload or a traversal, which the
    /// new entry would leave without a place.
    ///
    /// The new entry's state is null: `popstate` is fired with it, and
    /// `hashchange` is queued when the fragment changed (HTML's "update
    /// document for history step application"). A script's navigation,
    /// `scripted` with the scroll position it left, was scrolled to and
    /// told in `popstate` by its scripts' host and bindings as it
    /// happened.
    fn navigate_to_fragment(&mut self, url: Url, handling: Handling, scripted: Option<f32>) {
        self.cancel_same_document_navigation();
        let old = self.history.current().clone();
        self.history.current_mut().scroll = scripted.unwrap_or(self.shown.scroll_target);
        if handling == Handling::Push {
            self.history.push(Some(url.clone()), old.state);
        } else {
            self.history.replace(Some(url.clone()), old.state);
        }
        self.history.current_mut().manual = old.manual;
        let fragment = url.fragment().unwrap_or_default().to_owned();
        self.shown.page.set_url(url.clone());
        if scripted.is_none() {
            // The part indicated takes the focus when it can, else the
            // viewport does; and it is the sequential focus navigation
            // starting point either way (HTML's "scroll to the fragment",
            // gap batch H).
            if let Some(Indicated::Element(node)) = indicated_part(&self.shown.document, &fragment)
            {
                self.cached_styles();
                let styles = self.shown.styled.as_ref().map(|styled| &styled.styles);
                let takes = focus::focus_area(&self.shown.document, styles, node);
                self.focus(takes.then_some(node), false, false);
                self.shown.document.set_starting_point(node);
            }
            // An element indicated in the document shown is scrolled to
            // as its containers' `scroll-behavior` says (HTML's "scroll to
            // the fragment"), its scroll ending with `scrollend`.
            match indicated_part(&self.shown.document, &fragment) {
                Some(Indicated::Element(node)) if self.shown.layout.is_some() => {
                    self.goal = None;
                    self.reveal(node, Reveal::Fragment(true));
                }
                _ => {
                    self.goal = Some(ScrollGoal::Fragment(fragment));
                    self.scroll_now();
                }
            }
        }
        self.changed = true;
        self.update_target();
        if scripted.is_none() {
            self.pop_state(None);
        }
        self.queue_hashchange(old.url.as_ref(), Some(&url));
    }

    /// Follows `link`, a click on it having activated it (HTML's "follow
    /// the hyperlink", docs/design/navigation.md, "Links"): its `href`
    /// is parsed again as it now stands, and the page navigates to it,
    /// as [`Engine::navigate`] does, unless the link's document is no
    /// longer shown or the element has left it (HTML's "cannot
    /// navigate"), or the page may not navigate to that URL:
    ///
    /// - `http:`, `https:` and `about:blank` from any page;
    /// - `file:` only from a `file:` page;
    /// - other `about:` pages only from a page the browser made;
    /// - `data:` from no page, as the browsers refuse it;
    /// - `javascript:` runs its script in the document shown, with
    ///   scripting on (M24), and does nothing otherwise;
    /// - any other scheme would go to another program, which this
    ///   version cannot do.
    ///
    /// A refusal leaves a notice saying why, but for `javascript:`.
    pub fn follow_link(&mut self, link: &Link) {
        // A link to be saved (M37).
        if self.download_link(link.node) {
            return;
        }
        // A link clicked with Ctrl (Cmd on macOS) opens in a new tab,
        // behind this one, or shown with Shift (M37).
        if self.modifiers.ctrl || self.modifiers.meta {
            if let Some(url) = self.link_url(link) {
                let show = self.modifiers.shift;
                self.open_tab(url, show, false);
            }
            return;
        }
        let document = &self.shown.document;
        if link.page != self.shown.page.id() || !connected(document, link.node) {
            return;
        }
        let Some(href) = document.attr(link.node, "href") else {
            return;
        };
        let Some(url) = self.shown.page.resolve(document, href) else {
            return;
        };
        if url.scheme() == "javascript" {
            if self.scripts_run() {
                self.run_javascript_url(&url);
            }
            return;
        }
        let scheme = self.shown.page.url().map(Url::scheme);
        match refusal(&url, scheme, self.shown.made, self.frame.depth > 0) {
            Some(why) => self.notice = Some(why),
            None => {
                let source = self.navigation_source(true);
                let source = self.element_referrer(source, link.node);
                // Another frame named by its target (M33.2).
                let target = frames::element_target(&self.shown.document, link.node);
                match self.other_navigable(&target, &url, true) {
                    Ok(frames::Chosen::Frame(frame)) => {
                        self.navigate_other(frame, url, false, None, source.origin);
                    }
                    Ok(frames::Chosen::Here) => self.navigate_replacing(url, false, Some(source)),
                    Ok(frames::Chosen::NewTab) => self.open_tab(url, true, false),
                    Err(line) => self.shown.scripts.say(js::ConsoleLevel::Error, line),
                }
            }
        }
    }

    /// Starts the navigation the shown document's scripts asked for
    /// (`location`, M25.4), as a followed link's is, with HTML's handling:
    /// in the current entry's place for `replace`, and while the document
    /// has not loaded completely; a reload fetches it again.
    fn script_navigation(&mut self, navigation: scripts::ScriptNavigation) {
        let Some(url) = navigation.url.filter(|_| !navigation.reload) else {
            self.reload();
            return;
        };
        if url.scheme() == "javascript" {
            self.run_javascript_url(&url);
            return;
        }
        let scheme = self.shown.page.url().map(Url::scheme);
        match refusal(&url, scheme, self.shown.made, self.frame.depth > 0) {
            Some(why) => self.notice = Some(why),
            // A followed link navigates as a click on it does (M26), and
            // a submitted form, with its body (M26.9); a script's is no
            // activation by the user (M27); its target may be another
            // frame (M33.2).
            None if navigation.form && !self.form_action_allows(&url) => {}
            None if navigation.link => {
                let mut source = NavigationSource {
                    form: navigation.form,
                    ..self.navigation_source(false)
                };
                if let Some(element) = navigation.element {
                    source = self.element_referrer(source, element);
                }
                // A link to be saved, and one a click with Ctrl activated,
                // which opens in a new tab (M37), as the engine's own
                // activation does.
                if let Some(element) = navigation.element
                    && !navigation.form
                    && self.download_link(element)
                {
                    return;
                }
                let modified = self.modifiers.ctrl || self.modifiers.meta;
                if navigation.element.is_some() && !navigation.form && modified {
                    let show = self.modifiers.shift;
                    self.open_tab(url, show, false);
                    return;
                }
                match self.other_navigable(&navigation.target, &url, false) {
                    Ok(frames::Chosen::Frame(frame)) => {
                        self.navigate_other(frame, url, false, navigation.post, source.origin);
                    }
                    Ok(frames::Chosen::Here) if navigation.form => {
                        self.submit_to(url, navigation.post, source);
                    }
                    Ok(frames::Chosen::Here) => self.navigate_with(url, navigation.post, source),
                    // A new tab by the user's activation alone (M37); a form
                    // posted to one is posted here (a gap).
                    Ok(frames::Chosen::NewTab) if navigation.post.is_some() => {
                        self.submit_to(url, navigation.post, source);
                    }
                    Ok(frames::Chosen::NewTab) => {
                        let now = self.now();
                        if frames::lock(&self.frame.tree).consume_activation(now) {
                            self.open_tab(url, true, false);
                        } else {
                            self.notice = Some(POPUP_BLOCKED.to_owned());
                        }
                    }
                    Err(line) => self.shown.scripts.say(js::ConsoleLevel::Error, line),
                }
            }
            None => {
                let replace = navigation.replace || self.load_state != LoadState::Loaded;
                let source = self.navigation_source(false);
                self.navigate_replacing(url, replace, Some(source));
            }
        }
    }

    /// Starts the navigation the scripts of the document on its way asked
    /// for: in place of the navigation that brought it, with its handling,
    /// so that a page that sends its reader on by script leaves one entry.
    /// Its `javascript:` URLs and reloads wait for it to be shown: they do
    /// nothing. A form it submits goes with its body, held to its
    /// `form-action`; one that would leave a secure document for `http:`
    /// is not sent, the warning page needing a document shown (M33.8).
    fn incoming_navigation(&mut self, navigation: scripts::ScriptNavigation) {
        let Some(url) = navigation.url.filter(|_| !navigation.reload) else {
            return;
        };
        // A link or a script of the document on its way to a fragment of
        // its own URL: HTML's "navigate to a fragment" in it, not a new
        // navigation in its place (which would bring it again and again).
        // Its URL is the new one, its entry's once shown, where it is
        // scrolled to the fragment, and `hashchange` is queued at its
        // window.
        let now = self.now();
        if url.fragment().is_some()
            && navigation.post.is_none()
            && !navigation.form
            && let Some(Navigation {
                incoming: Incoming::Parsing { page, parsing, .. },
                ..
            }) = &mut self.navigation
            && let Some(old) = page.url().cloned()
            && old.without_fragment() == url.without_fragment()
        {
            page.set_url(url.clone());
            if old.fragment() != url.fragment() {
                let event = js::EventInit::new("HashChangeEvent", "hashchange")
                    .with("oldURL", js::Field::String(old.to_string()))
                    .with("newURL", js::Field::String(url.to_string()));
                parsing.scripts.post(
                    now,
                    js::Task::Dispatch {
                        target: js::Target::Window,
                        event,
                    },
                );
            }
            return;
        }
        let Some(current) = &self.navigation else {
            return;
        };
        let handling = current.handling;
        let source = current.url.scheme().to_owned();
        // The document on its way runs it, in a task of its own.
        if url.scheme() == "javascript" {
            if let Some(Navigation {
                incoming: Incoming::Parsing { parsing, .. },
                ..
            }) = &mut self.navigation
            {
                parsing.scripts.queue_javascript_url(url);
            }
            return;
        }
        let from = NavigationSource {
            origin: current.url.origin(),
            activated: false,
            csp: None,
            form: navigation.form,
            referrer: None,
            referrer_policy: net::ReferrerPolicy::default(),
        };
        if navigation.form
            && let Some(Navigation {
                incoming: Incoming::Parsing { page, document, .. },
                ..
            }) = &mut self.navigation
        {
            let refused =
                net::csp::enforced(page.csp(document).form_action_violations((&url, &url), 0))
                    .is_err();
            let mixed = page.is_secure_context() && !url.is_potentially_trustworthy();
            if refused || mixed {
                return;
            }
        }
        // A link or form of the document on its way may name another
        // frame (M33.2), chosen as that document would.
        if navigation.link
            && refusal(&url, Some(&source), false, false).is_none()
            && let Some(Navigation {
                incoming: Incoming::Parsing { page, .. },
                ..
            }) = &self.navigation
        {
            let origin = page.origin().clone();
            let at = page.url().cloned();
            match self.navigable_for(page, &navigation.target, &url, false) {
                Ok(frames::Chosen::Frame(frame)) => {
                    self.navigate_other(frame, url, false, navigation.post, origin);
                    return;
                }
                // A page on its way opens no tab: no user activated it.
                Ok(frames::Chosen::NewTab) => {
                    self.notice = Some(POPUP_BLOCKED.to_owned());
                    return;
                }
                Ok(frames::Chosen::Here) => {}
                Err(line) => {
                    let entry = ConsoleEntry::of(
                        scripts::ConsoleSource::Engine,
                        js::ConsoleLevel::Error,
                        line,
                    );
                    let lines = self.frame_lines(vec![entry], at.as_ref());
                    self.departed.extend(lines);
                    return;
                }
            }
        }
        match refusal(&url, Some(&source), false, false) {
            Some(why) => self.notice = Some(why),
            None => self.start_navigation_with(url, handling, navigation.post, Some(from)),
        }
    }

    /// Runs a `javascript:` URL in the document shown (HTML section 7.4,
    /// "evaluate a javascript: URL"): what follows the scheme,
    /// percent-decoded as UTF-8, run as a classic script with a budget of
    /// its own, its errors naming the document. A string it ends with
    /// would replace the document, which waits for M26.6.
    fn run_javascript_url(&mut self, url: &Url) {
        // A sandboxed document runs none (M33.2).
        if self.shown.page.sandbox().has(sandbox::Sandbox::SCRIPTS) {
            return;
        }
        // By 'unsafe-inline', or its hash with 'unsafe-hashes' (M33.1).
        let violations = self.shown.page.csp(&self.shown.document).inline_violations(
            net::csp::Inline::Navigation,
            "",
            url.as_str(),
        );
        let refused = violations
            .iter()
            .any(|violation| violation.disposition == net::csp::Disposition::Enforce);
        let Shown {
            scripts,
            page,
            document,
            ..
        } = &mut self.shown;
        scripts.report_violations(page, document, violations, (None, 0));
        if refused {
            return;
        }
        let encoded = url.as_str().get("javascript:".len()..).unwrap_or_default();
        let source =
            String::from_utf8_lossy(&net::url::percent_decode(encoded.as_bytes())).into_owned();
        if let Some(js::Completion::String(html)) = self.run_classic(&source) {
            self.show_javascript_result(html);
        }
    }

    /// A `javascript:` URL's result (HTML section 7.4.2.3.2, M26.5): a
    /// string it ended with is a new document of that HTML at the same
    /// URL, in the current entry's place, as a response with that body
    /// would be, its scripts run.
    fn show_javascript_result(&mut self, html: String) {
        let Some(url) = self.shown.page.url().cloned() else {
            return;
        };
        // It takes the document's policies (M33.1).
        let creator = self.shown.page.creator(&self.shown.document);
        self.javascript_document(url, creator, html, Handling::Replace);
    }

    /// The document a `javascript:` URL's result `html` makes at `url`,
    /// with `creator`'s policies, in place of the one that ran it: the
    /// navigation on its way, if any, cancelled.
    fn javascript_document(
        &mut self,
        url: Url,
        creator: loader::Creator,
        html: String,
        handling: Handling,
    ) {
        self.cancel_navigation();
        let response = net::Response {
            url_list: vec![url.clone()],
            status: 200,
            status_message: b"OK".to_vec(),
            headers: net::HeaderList::default(),
            body: Vec::new(),
            mime_type: net::MimeType::parse("text/html;charset=utf-8"),
            address_space: None,
            response_type: net::ResponseType::Basic,
            cors_exposed: Vec::new(),
            protocol: None,
        };
        let id = self.new_page_id();
        self.navigation = Some(Navigation {
            url,
            incoming: Incoming::Receiving {
                id,
                head: Box::new(response),
                body: html.into_bytes(),
                sniffed: false,
            },
            handling,
            started: self.time_origin(),
            creator: Some(creator),
            sandbox: self.creation_sandbox(),
            referrer: String::new(),
        });
        self.load_state = LoadState::Loading;
        self.sniff_incoming(true);
    }

    /// Runs `source` in the document shown as a classic script with a
    /// budget of its own, its errors naming the document, and takes what
    /// it changed: what a `javascript:` URL runs, and a script
    /// [`differential::run_script`] is given.
    fn run_classic(&mut self, source: &str) -> Option<js::Completion> {
        let document = self
            .shown
            .page
            .url()
            .map(Url::to_string)
            .unwrap_or_default();
        let script = js::Script {
            source,
            url: &document,
            line: 1,
            muted: false,
            base: "",
            options: 0,
        };
        let ready = self.ready_state();
        let window = self.window_env();
        let shown = &mut self.shown;
        let mut lent = scripts::Lent {
            document: &mut shown.document,
            frames: Some(&mut shown.frames),
            images: Some(&mut shown.images),
            animations: Some(shown.animations.get_mut()),
            styled: Some(&mut shown.styled),
            page: &mut shown.page,
            parser: shown.parsing.as_mut().map(|parsing| &mut parsing.load),
            network: &mut self.network,
            ready,
            window: window.clone(),
        };
        let completion = shown
            .scripts
            .run(&mut lent, &script, scripts::How::default());
        self.scripts_ran();
        completion
    }

    /// Lends its document to its realm when that is of one of `agents`,
    /// and its frames' at any depth whose realms are, but `except`'s and
    /// those within it (G90): for a run of another realm of theirs to
    /// reach. How many it lent.
    pub(crate) fn lend_around(
        &mut self,
        except: Option<NodeId>,
        agents: &[js::Agent<scripts::DocumentHost>],
    ) -> usize {
        #[cfg(test)]
        if self.withhold_lending {
            return 0;
        }
        if agents.is_empty() {
            return 0;
        }
        let mut count: usize = self
            .shown
            .frames
            .iter_mut()
            .filter(|(node, frame)| Some(**node) != except && frame.remote.is_none())
            .map(|(_, frame)| frame.engine.lend_around(None, agents))
            .sum();
        if self.of_agents(agents) && self.shown.scripts.may_lend() {
            let ready = self.ready_state();
            let window = self.window_env();
            let shown = &mut self.shown;
            let mut lent = scripts::Lent {
                document: &mut shown.document,
                frames: None,
                images: Some(&mut shown.images),
                animations: Some(shown.animations.get_mut()),
                styled: Some(&mut shown.styled),
                page: &mut shown.page,
                parser: shown.parsing.as_mut().map(|parsing| &mut parsing.load),
                network: &mut self.network,
                ready,
                window,
            };
            count += usize::from(shown.scripts.lend_out(&mut lent));
        } else if self.of_agents(agents) && self.shown.scripts.may_lend_unborn() {
            // No realm: lent to the agent, which makes one if the run
            // reaches it (G90 phase 3 (b)).
            let ready = self.ready_state();
            let window = self.window_env();
            let shown = &mut self.shown;
            let mut lent = scripts::Lent {
                document: &mut shown.document,
                frames: None,
                images: Some(&mut shown.images),
                animations: Some(shown.animations.get_mut()),
                styled: Some(&mut shown.styled),
                page: &mut shown.page,
                parser: shown.parsing.as_mut().map(|parsing| &mut parsing.load),
                network: &mut self.network,
                ready,
                window,
            };
            count += usize::from(shown.scripts.lend_unborn(&mut lent));
        }
        count + usize::from(self.lend_incoming(agents))
    }

    /// Lends the document on its way, parsing before it is shown, to its
    /// realm when that is of one of `agents` (G90): its scripts run as
    /// the frame's document's, and its frame's window is its realm's.
    fn lend_incoming(&mut self, agents: &[js::Agent<scripts::DocumentHost>]) -> bool {
        let lendable = matches!(
            &self.navigation,
            Some(Navigation {
                incoming: Incoming::Parsing { parsing, .. },
                ..
            }) if parsing.scripts.may_lend()
                && parsing
                    .scripts
                    .agent()
                    .is_some_and(|own| agents.iter().any(|agent| agent.same(own)))
        );
        if !lendable {
            return false;
        }
        let window = self.incoming_window_env();
        let Some(Navigation {
            incoming:
                Incoming::Parsing {
                    page,
                    document,
                    parsing,
                },
            ..
        }) = &mut self.navigation
        else {
            return false;
        };
        let loader::Parsing {
            load,
            scripts,
            animations,
            ..
        } = &mut **parsing;
        let mut lent = scripts::Lent {
            document,
            frames: None,
            images: None,
            animations: Some(animations),
            styled: None,
            page,
            parser: Some(load),
            network: &mut self.network,
            ready: scripts::ReadyState::Loading,
            window,
        };
        scripts.lend_out(&mut lent)
    }

    /// Takes back what [`Engine::lend_incoming`] lent: what the run did of
    /// it is done as its own next run's would be.
    fn take_back_incoming(&mut self) {
        let Some(Navigation {
            incoming:
                Incoming::Parsing {
                    page,
                    document,
                    parsing,
                },
            ..
        }) = &mut self.navigation
        else {
            return;
        };
        let loader::Parsing {
            load,
            scripts,
            animations,
            ..
        } = &mut **parsing;
        if !scripts.is_lent() {
            return;
        }
        let mut lent = scripts::Lent {
            document,
            frames: None,
            images: None,
            animations: Some(animations),
            styled: None,
            page,
            parser: Some(load),
            network: &mut self.network,
            ready: scripts::ReadyState::Loading,
            window: scripts::WindowEnv::default(),
        };
        scripts.take_back(&mut lent);
    }

    /// Takes back what [`Engine::lend_around`] lent, and does what the
    /// run did of its documents as their own runs' would be.
    pub(crate) fn take_back_around(
        &mut self,
        except: Option<NodeId>,
        agents: &[js::Agent<scripts::DocumentHost>],
    ) {
        if agents.is_empty() {
            return;
        }
        // Its frames' first: what its own document's take-back does (a
        // frame dropped, a script run) finds them its own again.
        for (node, frame) in &mut self.shown.frames {
            if Some(*node) != except && frame.remote.is_none() {
                frame.engine.take_back_around(None, agents);
            }
        }
        self.take_back_incoming();
        if self.of_agents(agents) && self.shown.scripts.is_lent() {
            let ready = self.ready_state();
            let shown = &mut self.shown;
            let mut lent = scripts::Lent {
                document: &mut shown.document,
                frames: None,
                images: Some(&mut shown.images),
                animations: Some(shown.animations.get_mut()),
                styled: Some(&mut shown.styled),
                page: &mut shown.page,
                parser: shown.parsing.as_mut().map(|parsing| &mut parsing.load),
                network: &mut self.network,
                ready,
                window: scripts::WindowEnv::default(),
            };
            if shown.scripts.take_back(&mut lent) {
                self.scripts_ran();
            }
        } else if self.of_agents(agents) && self.shown.scripts.is_lent_unborn() {
            let ready = self.ready_state();
            let shown = &mut self.shown;
            let mut lent = scripts::Lent {
                document: &mut shown.document,
                frames: None,
                images: Some(&mut shown.images),
                animations: Some(shown.animations.get_mut()),
                styled: Some(&mut shown.styled),
                page: &mut shown.page,
                parser: shown.parsing.as_mut().map(|parsing| &mut parsing.load),
                network: &mut self.network,
                ready,
                window: scripts::WindowEnv::default(),
            };
            if shown.scripts.take_back_unborn(&mut lent) {
                self.scripts_ran();
            }
        }
    }

    /// Whether its document's realm is of one of `agents`.
    fn of_agents(&self, agents: &[js::Agent<scripts::DocumentHost>]) -> bool {
        self.shown
            .scripts
            .agent()
            .is_some_and(|own| agents.iter().any(|agent| agent.same(own)))
    }

    /// What the window reports to a run's scripts (M25.4).
    fn window_env(&self) -> scripts::WindowEnv {
        // Every change the document's journal gave up is in `pending` by
        // now, or a whole cascade is to come ([`Engine::document_changed`]
        // takes them before it runs anything).
        debug_assert!(
            self.shown.styled.is_none()
                || self.shown.recascade
                || self.shown.pending_drains == self.shown.document.drains(),
            "a run's window made with changes taken and not yet pending"
        );
        scripts::WindowEnv {
            viewport: self.viewport,
            media: self.media(self.viewport),
            frame_margins: self.frame_margins,
            fonts: Some(self.layout_fonts.clone()),
            layout_fonts: Some(self.document_fonts().clone()),
            scroll: Arc::new(self.drawn_offsets()),
            styles_pending: (self.shown.styled.is_some()
                && !self.shown.recascade
                && self.shown.pending_drains == self.shown.document.drains())
            .then(|| {
                (
                    self.shown.document.drains(),
                    Arc::new(self.shown.pending.clone()),
                )
            }),
            // A touch's pan or the thumb held is a scroll on its way too,
            // which the scripts' reads do not snap, and so is a precise
            // scroll with its snap to come.
            scrolling: self.animating()
                || self.shown.pan.is_some()
                || self
                    .shown
                    .precise_unsnapped
                    .iter()
                    .any(|scroller| self.shown.snaps.contains_key(scroller)),
            scrolled: Arc::new(self.shown.scrolled.clone()),
            snaps: Arc::new(self.shown.snaps.clone()),
            target: self.shown.target,
            moved: Arc::new(self.shown.moved.clone()),
            compat: self.compat_user_agent,
            languages: self.languages.clone(),
            clock: Some(self.clock.clone()),
            hidden: self.hidden,
            connection: self.network.quality(),
            activation: self.shown.activation,
            owner_moved: self.owner_version.is_some() && self.owner_version != self.owner_pushed,
            fonts_loading: self.fonts_loading(),
            fonts_unsettled: self.fonts_unsettled(),
            focused: self.window_focused,
            keyboard: self.keyboard,
            storage: Some(self.storage.clone()),
            listener: (self.listener, self.tab),
            areas: Some(match &self.areas {
                Some(areas) => areas.clone(),
                None => Arc::new(storage::TabAreas {
                    storage: self.storage.clone(),
                    tab: self.tab,
                }),
            }),
            drawables: Some(self.shown.drawables.clone()),
            frames: Some(frames::FramesEnv {
                tree: self.frame.tree.clone(),
                id: self.frame.id,
                wake: self.waker.clone(),
            }),
            partition: self.frame_partition(),
            gpu: self.gpu.clone(),
            asker: self.asker.clone().filter(|_| !self.hidden),
            history: self.history_view(),
        }
    }

    /// What the window reports to the scripts of the document on its way:
    /// the session history as it will be once it is shown.
    fn incoming_window_env(&self) -> scripts::WindowEnv {
        scripts::WindowEnv {
            history: self.incoming_history_view(),
            ..self.window_env()
        }
    }

    /// The session history as the shown document's scripts see it.
    fn history_view(&self) -> scripts::HistoryView {
        let entry = self.history.current();
        scripts::HistoryView {
            length: self.history.entries().len(),
            index: self.history.current_index(),
            state: entry.classic.clone(),
            manual: entry.manual,
            initial: self.shown.initial,
        }
    }

    /// The session history as the scripts of the document on its way see
    /// it: as it will be once the document is shown in its entry, with
    /// what they did to it since applied.
    fn incoming_history_view(&self) -> scripts::HistoryView {
        let mut view = self.history_view();
        view.initial = false;
        let Some(navigation) = &self.navigation else {
            return view;
        };
        match navigation.handling {
            Handling::Push if !self.shown.initial => {
                view.length = (view.index + 2).min(navigation::MAX_ENTRIES);
                view.index = view.length - 1;
                view.state = None;
                view.manual = false;
            }
            Handling::Push | Handling::Replace => {
                view.state = None;
                view.manual = false;
            }
            Handling::Reload => {}
            Handling::Traverse(index) => {
                view.index = index;
                if let Some(entry) = self.history.entries().get(index) {
                    view.state = entry.classic.clone();
                    view.manual = entry.manual;
                }
            }
        }
        if let Some(scripts) = self.incoming_scripts() {
            for op in scripts.pending_history() {
                view.after(op);
            }
        }
        view
    }

    /// What the shown document's scripts did to the session history
    /// (HTML section 7.2.2), in order: a state pushed or put in the
    /// current entry's place, a fragment navigated to, the scroll
    /// restoration mode set; and the traversals they asked for, each
    /// queued as a task.
    fn apply_history(&mut self, ops: Vec<scripts::HistoryOp>) {
        for op in ops {
            match op {
                scripts::HistoryOp::Push { url, state, scroll } => {
                    self.update_history(url, state, Some(scroll));
                }
                scripts::HistoryOp::Replace { url, state } => {
                    self.update_history(url, state, None);
                }
                scripts::HistoryOp::Fragment {
                    url,
                    replace,
                    scroll,
                } => {
                    let handling = match replace || self.shown.initial {
                        true => Handling::Replace,
                        false => Handling::Push,
                    };
                    self.navigate_to_fragment(url, handling, Some(scroll));
                }
                scripts::HistoryOp::ScrollRestoration(manual) => {
                    self.history.current_mut().manual = manual;
                }
                scripts::HistoryOp::Traverse(delta) => {
                    self.traversals.push_back(delta as isize);
                }
            }
        }
    }

    /// HTML's "URL and history update steps" for `pushState` and
    /// `replaceState`, the document already at `url`: a new entry of the
    /// current one's document state, with `state` and the current one's
    /// scroll restoration mode, pushed after it, the current one keeping
    /// the scroll position `pushed` gives, or put in its place for `None`
    /// or when the document is the initial `about:blank`. Nothing is
    /// fetched, scrolled or fired; a reload or a traversal under way,
    /// which the new entry would leave without a place, is canceled.
    fn update_history(&mut self, url: Url, state: Arc<str>, pushed: Option<f32>) {
        self.cancel_same_document_navigation();
        let current = self.history.current().clone();
        match pushed.filter(|_| !self.shown.initial) {
            None => {
                let entry = self.history.current_mut();
                entry.url = Some(url.clone());
                entry.classic = Some(state);
            }
            Some(scroll) => {
                self.history.current_mut().scroll = scroll;
                self.history.push(Some(url.clone()), current.state);
                let entry = self.history.current_mut();
                entry.classic = Some(state);
                entry.manual = current.manual;
            }
        }
        self.shown.page.set_url(url);
    }

    /// Cancels a navigation under way that fetches the current entry's
    /// document again, for a reload or a traversal: a same-document
    /// change of the current entry leaves it without a place.
    fn cancel_same_document_navigation(&mut self) {
        if matches!(
            self.navigation
                .as_ref()
                .map(|navigation| navigation.handling),
            Some(Handling::Reload | Handling::Traverse(_))
        ) {
            self.cancel_navigation();
        }
    }

    /// Fires `popstate` at the shown document's window with `state`, as
    /// a traversal or a fragment navigation between its entries does
    /// (HTML's "update document for history step application"), its
    /// scripts on.
    fn pop_state(&mut self, state: Option<Arc<str>>) {
        if !self.scripts_run() || self.shown.made {
            return;
        }
        let ready = self.ready_state();
        let window = self.window_env();
        let shown = &mut self.shown;
        let mut lent = scripts::Lent {
            document: &mut shown.document,
            frames: Some(&mut shown.frames),
            images: Some(&mut shown.images),
            animations: Some(shown.animations.get_mut()),
            styled: Some(&mut shown.styled),
            page: &mut shown.page,
            parser: shown.parsing.as_mut().map(|parsing| &mut parsing.load),
            network: &mut self.network,
            ready,
            window,
        };
        let task = js::Task::PopState(state.map(|state| state.to_string()));
        shown.scripts.run_task(&mut lent, task);
        self.scripts_ran();
    }

    /// Queues `hashchange` at the shown document's window, the URL having
    /// gone from `old` to `new`, when their fragments differ (HTML's
    /// "update document for history step application", step 5.4).
    fn queue_hashchange(&mut self, old: Option<&Url>, new: Option<&Url>) {
        let (Some(old), Some(new)) = (old, new) else {
            return;
        };
        if old.fragment() == new.fragment() || !self.scripts_run() || self.shown.made {
            return;
        }
        let now = self.now();
        let event = js::EventInit::new("HashChangeEvent", "hashchange")
            .with("oldURL", js::Field::String(old.to_string()))
            .with("newURL", js::Field::String(new.to_string()));
        self.shown.scripts.post(
            now,
            js::Task::Dispatch {
                target: js::Target::Window,
                event,
            },
        );
    }

    /// Dispatches `event` at `target` in the document shown, with scripts
    /// on (M26), as a task: its changes are taken after. Whether a
    /// listener canceled it; `None` when nothing was dispatched, scripts
    /// being off or the document having no listener at all.
    /// The shown document's animations brought to the frame's time and
    /// its replaced animations removed, then what that owes the promises
    /// its scripts hold told to them, their microtasks run after (Web
    /// Animations 1 section 4.2, D75).
    fn update_animations(&mut self) {
        let animations = self.shown.animations.get_mut();
        animations.update_timelines();
        animations.remove_replaced();
        let notices = animations.take_notices();
        if !notices.is_empty() {
            let text =
                devtools::Json::object([("notices", scripts::notices_json(notices))]).write();
            self.tell_animations(text);
        }
    }

    /// Tells the shown document's scripts `text` of their animations
    /// (D75).
    fn tell_animations(&mut self, text: String) {
        if !self.scripts_run() || self.shown.made {
            return;
        }
        let ready = self.ready_state();
        let window = self.window_env();
        self.shown
            .tell_animations(&mut self.network, window, ready, text);
        self.scripts_ran();
    }

    fn fire(&mut self, target: js::Target, event: js::EventInit) -> Option<bool> {
        if !self.scripts_run() || self.shown.made {
            return None;
        }
        let ready = self.ready_state();
        let window = self.window_env();
        let canceled = self
            .shown
            .fire(&mut self.network, window, ready, target, event);
        self.scripts_ran();
        canceled
    }

    /// The cursor over the viewport point (CSS UI 4 section 4.1, M26.4):
    /// the `cursor` of the element there; `auto` an I-beam over a text
    /// control, the arrow elsewhere and off the page.
    /// What the answers of the hit tests ([`Engine::cursor_at`],
    /// [`Engine::link_at`]) depend on, other than the point: the
    /// document's version, the layouts run and the frames drawn, one of
    /// which changes whenever what is under a point may have (a scroll
    /// or an animation draws a frame). A caller keeps an answer while it
    /// holds.
    pub fn hit_stamp(&self) -> (u64, u64, u64) {
        (
            self.shown.document.version(),
            self.layout_runs,
            self.frames_drawn,
        )
    }

    pub fn cursor_at(&mut self, x: f32, y: f32) -> Cursor {
        if let Some((node, fx, fy)) = self.frame_under(x, y)
            && let Some(child) = self.frame_engine(node)
        {
            return child.cursor_at(fx, fy);
        }
        let Some(node) = self.hit_test(x, y) else {
            return Cursor::Default;
        };
        let cursor = self
            .cached_styles()
            .get(node)
            .map_or(Cursor::Auto, |style| style.cursor);
        match cursor {
            Cursor::Auto if dom::forms::is_text_control(&self.shown.document, node) => Cursor::Text,
            Cursor::Auto => Cursor::Default,
            other => other,
        }
    }

    /// HTML's focus fixup (section 6.6.4) at the end of a rendering
    /// update (M26.6): an element focused that can no longer take the
    /// focus, disabled or no longer rendered by the frame's styles, loses
    /// it, with `blur`. Those it is not focusable by are brought up to
    /// what the frame's callbacks and observers changed, and the layout
    /// with them, before it does.
    fn focus_fixup(&mut self) {
        let Some(focused) = self.shown.document.focused() else {
            return;
        };
        let Some(styled) = &self.shown.styled else {
            return;
        };
        if focus::focusable(&self.shown.document, Some(&styled.styles), focused) {
            return;
        }
        // Not by the frame's styles: by the styles as they now are, which
        // an element a script inserted, or a popover shown, since has,
        // before it loses the focus.
        self.cached_styles();
        // A scroller keeps the focus while it can scroll (gap batch H), as
        // laid out by those styles.
        let (width, _) = self.viewport;
        if width > 0 {
            self.layout(width as f32);
        }
        let Some(styled) = &self.shown.styled else {
            return;
        };
        let laid = self
            .shown
            .layout
            .as_ref()
            .map(|cached| focus::Laid::of(&cached.layout));
        if !focus::focusable_in(
            &self.shown.document,
            Some(&styled.styles),
            laid.as_ref(),
            focused,
        ) {
            self.focus(None, false, false);
        }
    }

    /// HTML's "flush autofocus candidates" (section 6.6.5) at a rendering
    /// (M26.6), before the animation frame callbacks: unless the document
    /// has processed autofocus, with something focused it has, and none
    /// is taken; else the candidates the document keeps, in the order
    /// they were inserted, are taken from the first: the first that is a
    /// focusable area as styled now, or has a focus delegate, gets the
    /// focus, shown, and the document has processed autofocus. Those that
    /// cannot are dropped.
    fn autofocus(&mut self) {
        let document = &mut self.shown.document;
        if document.autofocus_processed() || document.autofocus_candidates().is_empty() {
            return;
        }
        if document.focused().is_some() {
            document.set_autofocus_processed();
            return;
        }
        self.cached_styles();
        let document = &self.shown.document;
        let styles = self.shown.styled.as_ref().map(|styled| &styled.styles);
        let mut dropped = Vec::new();
        let mut found = None;
        for candidate in document.autofocus_candidates() {
            dropped.push(candidate);
            let target = match focus::focus_area(document, styles, candidate) {
                true => Some(candidate),
                false => focus::focus_delegate(document, styles, candidate),
            };
            if target.is_some() {
                found = target;
                break;
            }
        }
        for candidate in dropped {
            self.shown.document.drop_autofocus_candidate(candidate);
        }
        if let Some(target) = found {
            self.shown.document.set_autofocus_processed();
            self.focus(Some(target), true, true);
        }
    }

    /// The document node as an event's target.
    fn document_target(&self) -> js::Target {
        js::Target::Node(scripts::handle(self.shown.document.root()))
    }

    /// The shown document's lifecycle events (HTML section 8.4.6, "the
    /// end", M26), each once, as its load goes on and in the reference
    /// browser's order: `readystatechange` as its parse ends, before its
    /// deferred scripts run; `DOMContentLoaded` once they have; and, once
    /// it has loaded, `readystatechange` again, `load` at the window, its
    /// target the document, and `pageshow`.
    fn lifecycle(&mut self) {
        if !self.scripts_run()
            || self.shown.made
            || self.shown.parsing.is_some()
            || self.shown.unreached.is_some()
            || self.shown.scripts.document_open()
        {
            return;
        }
        let document = self.document_target();
        if !self.shown.lifecycle.interactive {
            self.shown.lifecycle.interactive = true;
            // Its parse over, its response has all come (Navigation
            // Timing's responseEnd, which the engine does not time apart).
            let now = self.now();
            let timing = self.shown.scripts.navigation_timing();
            timing.response_end.get_or_insert(now);
            timing.interactive = Some(now);
            self.fire(document, js::EventInit::new("Event", "readystatechange"));
        }
        // `DOMContentLoaded` is a task queued once the deferred scripts
        // have run: the timers they set run first.
        if !self.shown.lifecycle.content_loaded && self.shown.scripts.deferred_settled() {
            let now = self.now();
            self.shown.scripts.queue_content_loaded(now);
            if self.shown.scripts.content_loaded_due(now) {
                self.content_loaded();
            }
        }
        if !self.shown.lifecycle.loaded
            && self.shown.lifecycle.content_loaded
            && self.load_state == LoadState::Loaded
        {
            self.shown.lifecycle.loaded = true;
            let now = self.now();
            self.shown.scripts.navigation_timing().complete = Some(now);
            self.fire(document, js::EventInit::new("Event", "readystatechange"));
            let now = self.now();
            self.shown.scripts.navigation_timing().load_start = Some(now);
            self.fire(js::Target::Window, js::EventInit::new("Event", "load"));
            let now = self.now();
            self.shown.scripts.navigation_timing().load_end = Some(now);
            // A `<link rel=preload>` nothing took (M38), as the reference
            // browser says.
            for url in self.network.unused_preloads(self.shown.page.id()) {
                let mut entry = ConsoleEntry::of(
                    scripts::ConsoleSource::Network,
                    js::ConsoleLevel::Warn,
                    format!(
                        "The resource {url} was preloaded using link preload but not used \
                         by the window's load event."
                    ),
                );
                entry.url = url;
                self.shown.scripts.log(entry);
            }
            self.fire(
                js::Target::Window,
                js::EventInit::new("PageTransitionEvent", "pageshow")
                    .with("bubbles", js::Field::Bool(true))
                    .with("cancelable", js::Field::Bool(true))
                    .with("persisted", js::Field::Bool(false)),
            );
        }
    }

    /// Runs `DOMContentLoaded`'s task: the event at the document, and
    /// the load's events after it if the load is over.
    fn content_loaded(&mut self) {
        self.shown.scripts.take_content_loaded();
        if self.shown.lifecycle.content_loaded {
            return;
        }
        self.shown.lifecycle.content_loaded = true;
        let document = self.document_target();
        let now = self.now();
        self.shown.scripts.navigation_timing().content_loaded_start = Some(now);
        self.fire(
            document,
            js::EventInit::new("Event", "DOMContentLoaded").with("bubbles", js::Field::Bool(true)),
        );
        let now = self.now();
        self.shown.scripts.navigation_timing().content_loaded_end = Some(now);
        self.lifecycle();
    }

    /// Says whether the window is hidden, minimized or covered (HTML
    /// section 6.2, M26): the document gets `visibilitychange`; while
    /// hidden it draws no animation frame callbacks, and its timers run
    /// once every [`HIDDEN_TIMER_PERIOD`] at most.
    pub fn set_hidden(&mut self, hidden: bool) {
        if self.hidden == hidden {
            return;
        }
        self.for_each_frame(&mut |frame| frame.set_hidden(hidden));
        self.hidden = hidden;
        self.hidden_ran = None;
        let document = self.document_target();
        self.fire(
            document,
            js::EventInit::new("Event", "visibilitychange").with("bubbles", js::Field::Bool(true)),
        );
    }

    /// Whether the viewport (`None`) or a scroll container is at the
    /// offset it was going to, no touch pans it, and, for one that snaps,
    /// no snap its last scroll is due is still to be made.
    fn at_rest(&self, scroller: scroll_state::Scroller) -> bool {
        if self
            .shown
            .pan
            .as_ref()
            .is_some_and(|pan| pan.from.contains_key(&scroller))
            || (self.shown.snaps.contains_key(&scroller)
                && self.shown.snap_direction.contains_key(&scroller))
        {
            return false;
        }
        match scroller {
            None => {
                self.shown.scroll_y == self.shown.scroll_target
                    && self.shown.scroll_x == self.shown.scroll_target_x
            }
            Some(node) => self
                .shown
                .element_scroll
                .get(&node)
                .is_none_or(|s| s.y == s.target && s.x == s.target_x),
        }
    }

    /// The snap events the frame owes (CSS Scroll Snap 2 section 4), as
    /// the reference browser sends them: a `scrollsnapchanging` for each
    /// snap container whose areas it would come to rest on are not those
    /// the last one told (none for one first seen), and a
    /// `scrollsnapchange` for each at rest whose areas are not those the
    /// last one told (none told before the first, nor after it stopped
    /// snapping). Each with its areas, across and down.
    fn snap_events(
        &mut self,
    ) -> (
        Vec<(scroll_state::Scroller, scroll_snap::Targets)>,
        HashMap<scroll_state::Scroller, scroll_snap::Targets>,
    ) {
        let mut scrollers: Vec<scroll_state::Scroller> = self
            .shown
            .snaps
            .keys()
            .chain(self.shown.snap_told.keys())
            .copied()
            .collect();
        scrollers.sort_by_key(|scroller| scroller.map(|node| node.to_bits()));
        scrollers.dedup();
        let mut changing = Vec::new();
        let mut change = HashMap::new();
        for scroller in scrollers {
            if scroller.is_some_and(|node| !self.shown.document.contains(node)) {
                self.shown.snap_told.remove(&scroller);
                self.shown.snap_telling.remove(&scroller);
                continue;
            }
            let areas = self
                .shown
                .snaps
                .get(&scroller)
                .map_or([None, None], |snap| snap.areas);
            match self.shown.snap_telling.insert(scroller, areas) {
                Some(told) if told != areas => changing.push((scroller, areas)),
                _ => {}
            }
            let told = self
                .shown
                .snap_told
                .get(&scroller)
                .copied()
                .unwrap_or_default();
            if told != areas && self.at_rest(scroller) {
                self.shown.snap_told.insert(scroller, areas);
                change.insert(scroller, areas);
            }
        }
        (changing, change)
    }

    /// Fires the snap event `kind` at the viewport's document (`None`),
    /// where it bubbles, or at a snap container, naming its `areas`,
    /// across and down (CSS Scroll Snap 2 section 4).
    fn fire_snap_event(
        &mut self,
        scroller: scroll_state::Scroller,
        kind: &str,
        [across, down]: scroll_snap::Targets,
    ) {
        let target = match scroller {
            None => self.document_target(),
            Some(node) => js::Target::Node(scripts::handle(node)),
        };
        let node = |area: Option<scroll_snap::SnapTarget>| {
            js::Field::Node(area.map(|area| scripts::handle(area.node)))
        };
        let event = js::EventInit::new("SnapEvent", kind)
            .with("bubbles", js::Field::Bool(scroller.is_none()))
            .with("snapTargetBlock", node(down))
            .with("snapTargetInline", node(across));
        self.fire(target, event);
    }

    /// HTML's "update the rendering" before a frame at `now` (section
    /// 8.1.7.3, M26), in its order: `resize` at the window when the size
    /// changed since the last frame, `scroll` at the document and at each
    /// element that scrolled, the animation and transition events the
    /// last frames queued, then the animation frame callbacks, given the
    /// frame's time on the document's clock. The first frame fires none
    /// of the first two: it sets what the next compares with.
    fn update_the_rendering(&mut self, width: u32, height: u32, now: Duration) {
        // The window's size is the frame's from now on, in CSS pixels.
        let (width, height) = self.css_size(width, height);
        self.viewport = (width, height);
        let events = std::mem::take(&mut self.pending_events);
        self.autofocus();
        if !self.scripts_run() || self.shown.made {
            return;
        }
        let rendered = self.shown.rendered_now((width, height));
        let last = self.shown.rendered.replace(rendered.clone());
        // The snap events the frame owes (CSS Scroll Snap 2 section 4):
        // `scrollsnapchanging` where what a scroll goes to rest on
        // changed, `scrollsnapchange` where a container at rest is
        // snapped to other areas, before its `scrollend`.
        let (changing, mut change) = self.snap_events();
        for (scroller, areas) in changing {
            self.fire_snap_event(scroller, "scrollsnapchanging", areas);
        }
        // The scroll containers whose scroll ended in the frame.
        let mut ended: HashSet<scroll_state::Scroller> = HashSet::new();
        // A frame's first: against the size it was first given.
        if last.is_none() && self.first_size.is_some_and(|size| size != rendered.size) {
            self.fire(js::Target::Window, js::EventInit::new("Event", "resize"));
        }
        if let Some(last) = last {
            if last.size != rendered.size {
                self.fire(js::Target::Window, js::EventInit::new("Event", "resize"));
            }
            // A scroll that has arrived ends: `scrollend` after its last
            // `scroll` (CSSOM View section 13.3).
            if last.scroll_y != rendered.scroll_y || last.scroll_x != rendered.scroll_x {
                let document = self.document_target();
                self.fire(
                    document,
                    js::EventInit::new("Event", "scroll").with("bubbles", js::Field::Bool(true)),
                );
                if self.at_rest(None) {
                    ended.insert(None);
                }
            }
            let mut scrolled: Vec<NodeId> = rendered
                .element_scroll
                .iter()
                .filter(|&(node, at)| {
                    last.element_scroll.get(node).copied().unwrap_or_default() != *at
                })
                .map(|(&node, _)| node)
                .collect();
            // In the flat tree's order, as the reference browser sends
            // them for the scrolls of one frame.
            if scrolled.len() > 1 {
                let document = &self.shown.document;
                let order: HashMap<NodeId, usize> = document
                    .flat_subtree(document.root())
                    .into_iter()
                    .enumerate()
                    .map(|(i, node)| (node, i))
                    .collect();
                scrolled.sort_by_key(|node| (order.get(node).copied(), node.to_bits()));
            }
            for node in scrolled {
                if self.shown.document.contains(node) {
                    self.fire(
                        js::Target::Node(scripts::handle(node)),
                        js::EventInit::new("Event", "scroll"),
                    );
                    if self.at_rest(Some(node)) {
                        ended.insert(Some(node));
                    }
                }
            }
        }
        // A pan's scroll ends once the touch is lifted and its snap has
        // been made and has arrived, whether or not the snap moved it.
        let unended: Vec<scroll_state::Scroller> = self.shown.unended.iter().copied().collect();
        for scroller in unended {
            if self.at_rest(scroller) {
                self.shown.unended.remove(&scroller);
                ended.insert(scroller);
            }
        }
        let mut ended: Vec<scroll_state::Scroller> = ended.into_iter().collect();
        ended.sort_by_key(|scroller| scroller.map(|node| node.to_bits()));
        for scroller in ended {
            if let Some(areas) = change.remove(&scroller) {
                self.fire_snap_event(scroller, "scrollsnapchange", areas);
            }
            if scroller.is_some_and(|node| !self.shown.document.contains(node)) {
                continue;
            }
            match scroller {
                None => {
                    let document = self.document_target();
                    self.fire(
                        document,
                        js::EventInit::new("Event", "scrollend")
                            .with("bubbles", js::Field::Bool(true)),
                    );
                }
                Some(node) => {
                    self.fire(
                        js::Target::Node(scripts::handle(node)),
                        js::EventInit::new("Event", "scrollend"),
                    );
                }
            }
        }
        // The snaps a layout or a style changed, which no scroll ends.
        let mut change: Vec<_> = change.into_iter().collect();
        change.sort_by_key(|(scroller, _)| scroller.map(|node| node.to_bits()));
        for (scroller, areas) in change {
            self.fire_snap_event(scroller, "scrollsnapchange", areas);
        }
        // The animations' update (HTML's "update animations and send
        // events", Web Animations 1 section 4.2; D75): the pending tasks
        // of those ready run at the frame's time and their finished
        // states are updated, what that owes the promises scripts hold is
        // carried out, its microtasks the finish notifications, the
        // replaced animations are removed, and the events are sent: the
        // CSS ones the last frame queued, then the playback events.
        self.update_animations();
        // Both kinds by their scheduled times, then by their animations'
        // composite order: transitions, CSS animations, then the others.
        let playback = self.shown.animations.get_mut().take_playback_events();
        // An event by its scheduled time and its class.
        type Queued = (f64, u8, Result<AnimationEvent, PlaybackEvent>);
        let mut queue: Vec<Queued> = events
            .into_iter()
            .map(|event| {
                let class = u8::from(!matches!(
                    event.kind,
                    EventKind::TransitionRun
                        | EventKind::TransitionStart
                        | EventKind::TransitionEnd
                        | EventKind::TransitionCancel
                ));
                (event.scheduled, class, Ok(event))
            })
            .chain(
                playback
                    .into_iter()
                    .map(|event| (event.scheduled, event.rank.0, Err(event))),
            )
            .collect();
        queue.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (_, _, event) in queue {
            match event {
                Ok(event) => {
                    if self.shown.document.contains(event.node) {
                        self.fire(
                            js::Target::Node(scripts::handle(event.node)),
                            animation_event(&event),
                        );
                    }
                }
                Err(event) => {
                    // On a progress-based timeline the times are
                    // percentages (Web Animations 2 section 6.11).
                    let progress = self
                        .shown
                        .animations
                        .get_mut()
                        .state(event.animation)
                        .is_some_and(|s| s.progress);
                    let text = devtools::Json::object([(
                        "event",
                        devtools::Json::object([
                            ("id", devtools::Json::from(event.animation)),
                            ("type", devtools::Json::from(event.kind.name())),
                            ("currentTime", json_time(event.current_time)),
                            ("timelineTime", json_time(event.timeline_time)),
                            ("progress", devtools::Json::Bool(progress)),
                        ]),
                    )])
                    .write();
                    self.tell_animations(text);
                }
            }
        }
        let media = self.shown.scripts.has_media_lists();
        if !self.hidden && (media || self.shown.scripts.wants_frame()) {
            let origin = self
                .shown
                .scripts
                .origin()
                .map_or(Duration::ZERO, |origin| origin.at);
            let time = now.saturating_sub(origin).as_secs_f64() * 1000.0;
            let ready = self.ready_state();
            let window = self.window_env();
            let shown = &mut self.shown;
            let mut lent = scripts::Lent {
                document: &mut shown.document,
                frames: Some(&mut shown.frames),
                images: Some(&mut shown.images),
                animations: Some(shown.animations.get_mut()),
                styled: Some(&mut shown.styled),
                page: &mut shown.page,
                parser: shown.parsing.as_mut().map(|parsing| &mut parsing.load),
                network: &mut self.network,
                ready,
                window,
            };
            // The lists of `matchMedia()` first (gap batch A).
            shown.scripts.report_media(&mut lent);
            shown.scripts.run_frames(&mut lent, time);
            self.scripts_ran();
        }
    }

    /// Gives the engine the clock its tasks, timers and scripts read
    /// (M26): the shell's, which its frames' times come from too.
    pub fn set_clock(&mut self, clock: Clock) {
        self.for_each_frame(&mut |frame| frame.clock = clock.clone());
        self.clock = clock;
    }

    /// The clock now.
    fn now(&self) -> Duration {
        (self.clock)()
    }

    /// The engine's time, for the tests.
    #[cfg(test)]
    pub(crate) fn clock_now(&self) -> Duration {
        self.now()
    }

    /// A time origin for a document made now: the clock, and the time
    /// since the Unix epoch.
    fn time_origin(&self) -> scripts::TimeOrigin {
        scripts::TimeOrigin {
            at: self.now(),
            epoch_ms: scripts::wall_epoch_ms(),
        }
    }

    /// Runs the tasks that are due (HTML's event loop, M26.1): the timers
    /// of the document shown and of the one on its way, the soonest due
    /// first, each followed by its microtask checkpoint and by what the
    /// engine does after any run, until none is due or [`TASK_SLICE`] has
    /// passed, the rest being left for the next call. Whether a frame is
    /// wanted.
    pub fn run_tasks(&mut self) -> bool {
        // What other frames asked of this one (M33.2).
        self.take_frame_tasks();
        let start = self.now();
        loop {
            let now = self.now();
            if now.saturating_sub(start) >= TASK_SLICE {
                self.wake();
                break;
            }
            self.queue_storage_events();
            if let Some((page, task)) = self.storage_events.pop_front() {
                self.fire_storage_event(page, task);
                continue;
            }
            if let Some(delta) = self.traversals.pop_front() {
                self.traverse(delta);
                continue;
            }
            if self.shown.scripts.content_loaded_due(now) {
                self.content_loaded();
                continue;
            }
            // An interest invoker's delay passed (gap batch H).
            if self.interest_due().is_some_and(|due| due <= now) {
                self.run_interest();
                continue;
            }
            let shown = self.shown_task_at().filter(|due| *due <= now);
            let incoming = self
                .incoming_scripts()
                .and_then(scripts::Scripts::next_task_at)
                .filter(|due| *due <= now);
            match (shown, incoming) {
                (None, None) => break,
                (Some(shown), Some(incoming)) if shown <= incoming => self.run_shown_timer(),
                (Some(_), None) => self.run_shown_timer(),
                (_, Some(_)) => self.run_incoming_timer(),
            }
        }
        // The frames' tasks (M33.2).
        self.run_frame_tasks();
        self.keep();
        self.needs_frame()
    }

    /// Gives the network the shown document's policies as they stand,
    /// its `<meta>` elements' taken in, for the requests it makes next
    /// (M33.1).
    fn sync_csp(&mut self) {
        let csp = self.shown.page.csp(&self.shown.document).clone();
        self.network.set_csp(self.shown.page.id(), Some(csp));
        let policy = self.shown.page.referrer_policy(&self.shown.document);
        self.network
            .set_referrer_policy(self.shown.page.id(), Some(policy));
    }

    /// Says on the console what the shown document's policies refused,
    /// or would have, at its requests' hops (M33.1).
    fn report_violations(&mut self) {
        let violations = self.shown.page.take_violations();
        if !violations.is_empty() {
            let Shown {
                scripts,
                page,
                document,
                ..
            } = &mut self.shown;
            scripts.report_violations(page, document, violations, (None, 0));
        }
        self.send_reports();
    }

    /// Sends the reports the shown document's violations made (M33.1):
    /// each a POST of `application/csp-report`, its answer unread.
    fn send_reports(&mut self) {
        let id = self.shown.page.id();
        let origin = self.shown.page.origin().clone();
        let initiator = self.shown.page.initiator();
        for (url, body) in self.shown.scripts.take_reports() {
            let mut request = net::Request::post(
                url,
                net::Destination::Report,
                body.into_bytes(),
                "application/csp-report",
            );
            request.initiator.clone_from(&initiator);
            request.origin = Some(origin.clone());
            // Held to no fetch directive (a report's has none).
            request.csp = Some(net::csp::Csp::none(origin.clone()));
            self.network.fetch(id, Target::Report, request);
        }
    }

    /// When the next task is due (M26): the soonest timer of the
    /// document shown or of the one on its way, for the caller to wake
    /// at and call [`Engine::run_tasks`].
    pub fn next_task_at(&self) -> Option<Duration> {
        let shown = self.shown_task_at();
        let incoming = self
            .incoming_scripts()
            .and_then(scripts::Scripts::next_task_at);
        let storage = self.storage();
        let flush = storage.flush_at(&self.network.cookies());
        let events = (!self.storage_events.is_empty()
            || storage.has_changes(self.listener)
            || !self.traversals.is_empty())
        .then_some(Duration::ZERO);
        drop(storage);
        let frames = self
            .frames_next_task_at()
            .or_else(|| self.frame_tasks_waiting().then_some(Duration::ZERO));
        [shown, incoming, flush, events, frames, self.interest_due()]
            .into_iter()
            .flatten()
            .min()
    }

    /// The engine's storage, locked.
    fn storage(&self) -> MutexGuard<'_, storage::Storage> {
        self.storage.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues a `storage` event (HTML 12.2.1, M28) for each change of an
    /// area taken, at each document alive of its origin other than the
    /// one that made it: the one shown and the one on its way; a
    /// `sessionStorage` area's only in its own tab (M37). In a renderer,
    /// a change this engine's document made goes to the browser too, for
    /// the other renderers.
    fn queue_storage_events(&mut self) {
        self.queue_broadcasts();
        let changes = self.storage().take_changes(self.listener);
        if changes.is_empty() {
            return;
        }
        let mut pages = vec![(self.shown.page.id(), self.shown.page.origin().clone())];
        if let Some(Navigation {
            incoming: Incoming::Parsing { page, .. },
            ..
        }) = &self.navigation
        {
            pages.push((page.id(), page.origin().clone()));
        }
        let text = |value: Option<String>| value.map_or(js::Field::Null, js::Field::String);
        for change in changes {
            if change.source == storage::Source::Engine(self.listener)
                && let Some(link) = &self.link
            {
                link.storage_changed(self.frame.key, &change);
            }
            if let storage::Scope::Session(tab) = change.scope
                && tab != self.tab
            {
                continue;
            }
            let own = change.source == storage::Source::Engine(self.listener);
            let event = js::EventInit::new("StorageEvent", "storage")
                .with("key", text(change.key))
                .with("oldValue", text(change.old))
                .with("newValue", text(change.new))
                .with("url", js::Field::String(change.url))
                .with("storageArea", js::Field::Storage(change.scope.is_local()));
            for (page, origin) in &pages {
                if !(own && *page == change.page)
                    && !origin.is_opaque()
                    && origin.serialization() == change.origin
                {
                    self.storage_events.push_back((
                        *page,
                        js::Task::Dispatch {
                            target: js::Target::Window,
                            event: event.clone(),
                        },
                    ));
                }
            }
        }
    }

    /// Queues the `BroadcastChannel` messages that came for this engine
    /// (gap batch A, D46) at each of its documents of their storage key,
    /// the one shown and the one on its way; tells the browser of its own
    /// documents' in a renderer.
    fn queue_broadcasts(&mut self) {
        let messages = self.storage().take_broadcasts(self.listener);
        if messages.is_empty() {
            return;
        }
        let mut pages = vec![(self.shown.page.id(), self.area_key(&self.shown.page))];
        if let Some(Navigation {
            incoming: Incoming::Parsing { page, .. },
            ..
        }) = &self.navigation
        {
            pages.push((page.id(), self.area_key(page)));
        }
        for message in messages {
            if message.source == storage::Source::Engine(self.listener)
                && let Some(link) = &self.link
            {
                link.broadcast(self.frame.key, &message);
            }
            for (page, key) in &pages {
                if key.as_ref() == Some(&message.key) {
                    let task = js::Task::Broadcast {
                        name: message.name.clone(),
                        data: message.data.clone(),
                        sender: message.sender,
                        origin: message.key.origin.serialization(),
                    };
                    self.storage_events.push_back((*page, task));
                }
            }
        }
    }

    /// The storage key of the document of `page` (M33.2): its origin and,
    /// in a frame of a cross-site context, the top-level site; none for
    /// an opaque origin.
    fn area_key(&self, page: &Page) -> Option<storage::AreaKey> {
        if page.origin().is_opaque() || page.sandbox().has(sandbox::Sandbox::ORIGIN) {
            return None;
        }
        let partition = self.frame_partition().map(|frame| net::Partition {
            cross_site: frame.cross_site || !frame.top.same_site(page.origin()),
            top: frame.top,
        });
        Some(storage::AreaKey {
            origin: page.origin().clone(),
            partition,
        })
    }

    /// Runs `task`, a `storage` event's dispatch or a `BroadcastChannel`
    /// message, in the document of `page`, the one shown or the one on
    /// its way, if it is still alive.
    fn fire_storage_event(&mut self, page: PageId, task: js::Task) {
        if self.shown.page.id() == page {
            if !self.scripts_run() || self.shown.made {
                return;
            }
            let ready = self.ready_state();
            let window = self.window_env();
            let shown = &mut self.shown;
            let mut lent = scripts::Lent {
                document: &mut shown.document,
                frames: Some(&mut shown.frames),
                images: Some(&mut shown.images),
                animations: Some(shown.animations.get_mut()),
                styled: Some(&mut shown.styled),
                page: &mut shown.page,
                parser: shown.parsing.as_mut().map(|parsing| &mut parsing.load),
                network: &mut self.network,
                ready,
                window,
            };
            shown.scripts.run_task(&mut lent, task);
            self.scripts_ran();
            return;
        }
        let media = self.media(self.viewport);
        let window = self.incoming_window_env();
        let Some(Navigation {
            incoming:
                Incoming::Parsing {
                    page: incoming,
                    document,
                    parsing,
                },
            ..
        }) = &mut self.navigation
        else {
            return;
        };
        if incoming.id() != page
            || !self.scripting
            || incoming.sandbox().has(sandbox::Sandbox::SCRIPTS)
        {
            return;
        }
        let loader::Parsing {
            load,
            scripts,
            animations,
            ..
        } = &mut **parsing;
        let mut lent = scripts::Lent {
            document,
            frames: None,
            images: None,
            animations: Some(animations),
            styled: None,
            page: incoming,
            parser: Some(load),
            network: &mut self.network,
            ready: scripts::ReadyState::Loading,
            window,
        };
        scripts.run_task(&mut lent, task);
        let asked = scripts.take_navigation();
        let changes = document.take_changes();
        if changes
            .iter()
            .any(|change| loader::may_touch_sheets(document, change))
        {
            incoming.rescan(document, &mut self.network, Some(&media));
            // A `<link rel=preload>` a script made (M38).
            loader::preload::preload_links(document, incoming, &mut self.network);
        }
        if let Some(navigation) = asked {
            self.incoming_navigation(navigation);
        }
    }

    /// Saves `response` of `url`, whose body is `essence`, into the
    /// downloads folder (M37), on a thread of its own.
    fn save(&mut self, url: &Url, response: &net::Response, essence: &str) {
        let name = response
            .headers
            .get(b"Content-Disposition")
            .and_then(|value| net::content_disposition(&value).filename);
        let total = Some(response.body.len() as u64);
        match self.downloads.start(url, name.as_deref(), essence, total) {
            Ok(mut sink) => {
                let body = response.body.clone();
                let spawned = std::thread::Builder::new()
                    .name("download".to_owned())
                    .spawn(move || {
                        if sink.write(&body) {
                            sink.finish();
                        }
                    });
                if spawned.is_err() {
                    self.notice = Some(format!("{url} was not saved: no thread"));
                }
            }
            Err(why) => self.notice = Some(format!("{url} was not saved: {why}")),
        }
    }

    /// Saves what the link `node` goes to if it has a `download`
    /// attribute and goes to its document's own origin or to `data:`
    /// (HTML's "allowed to download", M37): whether it did; another
    /// origin's is followed as a link, as the reference browser does. A
    /// sandbox without `allow-downloads` saves nothing, and says so.
    fn download_link(&mut self, node: NodeId) -> bool {
        let document = &self.shown.document;
        if !connected(document, node) {
            return false;
        }
        let Some(name) = document.attr(node, "download") else {
            return false;
        };
        let name = Some(name.trim().to_owned()).filter(|name| !name.is_empty());
        let Some(href) = document.attr(node, "href") else {
            return false;
        };
        let Some(url) = self.shown.page.resolve(document, href) else {
            return false;
        };
        let origin = self.shown.page.origin().clone();
        if url.scheme() != "data" && (origin.is_opaque() || url.origin() != origin) {
            return false;
        }
        if self.shown.page.sandbox().has(sandbox::Sandbox::DOWNLOADS) {
            self.shown.scripts.say(
                js::ConsoleLevel::Error,
                "Download is disallowed. The frame initiating or instantiating the download is \
                 sandboxed, but the flag 'allow-downloads' is not set."
                    .to_owned(),
            );
            return true;
        }
        if let Some(link) = &self.link {
            link.download(self.frame.key, url, name);
            return true;
        }
        let request =
            net::Request::get(url, net::Destination::Document).from_document(origin, true);
        let client = self.network.client();
        downloads::fetch(self.downloads.clone(), client, request, name);
        true
    }

    /// The tab's downloads (M37): its context's.
    pub fn downloads(&self) -> &downloads::Downloads {
        &self.downloads
    }

    /// The URL a link goes to, if a new tab may open it (M37): resolved
    /// against its document, of a scheme a tab starts on.
    fn link_url(&self, link: &Link) -> Option<Url> {
        let document = &self.shown.document;
        if link.page != self.shown.page.id() || !connected(document, link.node) {
            return None;
        }
        let href = document.attr(link.node, "href")?;
        let url = self.shown.page.resolve(document, href)?;
        frames::opens_in_tab(&url).then_some(url)
    }

    /// Asks the browser to open `url` in a new tab (M37), shown at once
    /// if `show`, by a script if `by_script`: the tab's own frame tree
    /// keeps the request for the tab's top engine to give.
    fn open_tab(&mut self, url: Url, show: bool, by_script: bool) {
        if frames::opens_in_tab(&url) {
            frames::lock(&self.frame.tree).open(frames::OpenTab {
                url,
                show,
                by_script,
            });
        }
    }

    /// The tabs the tab's documents asked the browser to open since this
    /// was last asked (M37).
    pub fn take_opened(&mut self) -> Vec<frames::OpenTab> {
        frames::lock(&self.frame.tree).take_opened()
    }

    /// Whether the "Try again" of the page [`Engine::show_stopped`] shows
    /// was followed since this was last asked (M37): its owner brings
    /// the page back.
    pub fn take_retry(&mut self) -> bool {
        std::mem::take(&mut self.retry_asked)
    }

    /// Whether the tab's top-level document asked to close it since this
    /// was last asked (M37), whoever opened it.
    pub(crate) fn take_close_asked(&mut self) -> bool {
        frames::lock(&self.frame.tree).take_close_asked()
    }

    /// Whether a script opened the tab (M37): its `window.close()` closes
    /// it.
    pub fn set_opened_by_script(&mut self, by_script: bool) {
        self.opened_by_script = by_script;
    }

    /// Makes the engine a tab of `context` (M37): its cookies, cache,
    /// HSTS hosts, permissions and storage the context's from now on,
    /// and a tab number of its own for its `sessionStorage`. For an
    /// engine that has fetched nothing yet.
    pub fn join(&mut self, context: &Context) {
        self.network.join(context);
        self.downloads = context.downloads().clone();
        self.context = Some(context.clone());
        self.own_service_workers = None;
        self.network
            .intercept_with(context.service_workers().downgrade());
        let tab = context.new_tab();
        self.share_storage(context.shared_storage().clone(), tab);
    }

    /// The user's languages from now on, the most wanted first (M37): a
    /// document's `navigator.languages`, read when its realm is made.
    pub fn set_languages(&mut self, languages: Vec<String>) {
        if languages.is_empty() {
            return;
        }
        self.for_each_frame(&mut |frame| frame.set_languages(languages.clone()));
        self.languages = languages;
    }

    /// The engine's tab number in its context (M37).
    pub fn tab(&self) -> u64 {
        self.tab
    }

    /// Uses `storage` from now on, as tab `tab`, hearing of its changes.
    pub(crate) fn share_storage(&mut self, storage: Arc<Mutex<storage::Storage>>, tab: u64) {
        let listener = self.listener;
        self.storage().forget(listener);
        self.storage = storage;
        self.tab = tab;
        let listener = self.storage().listen();
        self.listener = listener;
        if let Some(waker) = self.waker.clone() {
            let listener = self.listener;
            self.storage().set_waker(listener, waker);
        }
    }

    /// Keeps what the browsing keeps in `profile` from now on (M28,
    /// docs/design/storage.md): its cookies join the jar now, and what
    /// changes is written to it within [`FLUSH_INTERVAL`] of a change,
    /// as the engine's tasks run, and when the engine is dropped. An
    /// engine given none keeps nothing. Fails, and does not use it, when
    /// the profile cannot be read.
    pub fn set_profile(&mut self, profile: Profile) -> Result<(), profile::Error> {
        let cookies = self.network.cookies();
        self.storage().set_hsts(self.network.hsts());
        self.storage()
            .set_permissions(self.network.permissions().clone());
        self.storage().set_cache(self.network.cache());
        self.storage().set_profile(profile, &cookies)?;
        storage::load_cache(&self.storage, &self.network.cache());
        // The settings it holds are its context's (M37).
        if let Some(context) = &self.context {
            context.read_settings();
        }
        Ok(())
    }

    /// The prompt the shell is to show (M33.4): a site's request waits
    /// for the user to let it reach the local network or this machine.
    pub fn permission_prompt(&self) -> Option<PermissionPrompt> {
        self.network.permissions().prompt()
    }

    /// The user's answer to the prompt `id` (M33.4): `Some(allow)`, kept
    /// for its site, or `None` for one dismissed, which refuses the
    /// requests waiting and keeps nothing.
    pub fn answer_prompt(&mut self, id: u64, answer: Option<bool>) {
        self.network.permissions().answer(id, answer);
    }

    /// Writes to the profile what changed since it was last written: the
    /// shell's call when its window closes (M28).
    pub fn flush_profile(&mut self) -> Result<(), profile::Error> {
        let now = self.now();
        let cookies = self.network.cookies();
        self.storage().flush(&cookies, now)
    }

    /// Writes the profile when a change has waited out the interval
    /// since the last write (M28); a write that fails is tried again an
    /// interval on, and its error is the next [`Engine::flush_profile`]'s.
    fn keep(&mut self) {
        let now = self.now();
        let cookies = self.network.cookies();
        let mut storage = self.storage();
        if storage.flush_at(&cookies).is_some_and(|at| at <= now) {
            let _ = storage.flush(&cookies, now);
        }
    }

    /// When the shown document's next timer is due: no sooner than
    /// [`HIDDEN_TIMER_PERIOD`] after the last while the window is hidden.
    fn shown_task_at(&self) -> Option<Duration> {
        let due = self.shown.scripts.next_task_at()?;
        match self.hidden_ran {
            Some(ran) if self.hidden => Some(due.max(ran + HIDDEN_TIMER_PERIOD)),
            _ => Some(due),
        }
    }

    /// The scripts of the document on its way, while it is parsed.
    fn incoming_scripts(&self) -> Option<&scripts::Scripts> {
        match &self.navigation {
            Some(Navigation {
                incoming: Incoming::Parsing { parsing, .. },
                ..
            }) => Some(&parsing.scripts),
            _ => None,
        }
    }

    /// Runs the shown document's timer due first as a task.
    fn run_shown_timer(&mut self) {
        let Some((task, nesting)) = self.shown.scripts.take_next_task() else {
            return;
        };
        if self.hidden {
            self.hidden_ran = Some(self.now());
        }
        let ready = self.ready_state();
        let window = self.window_env();
        let shown = &mut self.shown;
        let mut lent = scripts::Lent {
            document: &mut shown.document,
            frames: Some(&mut shown.frames),
            images: Some(&mut shown.images),
            animations: Some(shown.animations.get_mut()),
            styled: Some(&mut shown.styled),
            page: &mut shown.page,
            parser: shown.parsing.as_mut().map(|parsing| &mut parsing.load),
            network: &mut self.network,
            ready,
            window,
        };
        shown.scripts.enter(&mut lent, &task, nesting);
        self.scripts_ran();
    }

    /// Runs the timer due first of the document on its way as
    /// a task, as its parse runs its scripts: a navigation it asks for
    /// takes the navigation's place, and the sheets it makes are found.
    fn run_incoming_timer(&mut self) {
        let media = self.media(self.viewport);
        let window = self.incoming_window_env();
        let Some(Navigation {
            incoming:
                Incoming::Parsing {
                    page,
                    document,
                    parsing,
                },
            ..
        }) = &mut self.navigation
        else {
            return;
        };
        let loader::Parsing {
            load,
            scripts,
            animations,
            ..
        } = &mut **parsing;
        let Some((task, nesting)) = scripts.take_next_task() else {
            return;
        };
        let mut lent = scripts::Lent {
            document,
            frames: None,
            images: None,
            animations: Some(animations),
            styled: None,
            page,
            parser: Some(load),
            network: &mut self.network,
            ready: scripts::ReadyState::Loading,
            window,
        };
        scripts.enter(&mut lent, &task, nesting);
        let asked = scripts.take_navigation();
        let changes = document.take_changes();
        if changes
            .iter()
            .any(|change| loader::may_touch_sheets(document, change))
        {
            page.rescan(document, &mut self.network, Some(&media));
            // A `<link rel=preload>` a script made (M38).
            loader::preload::preload_links(document, page, &mut self.network);
        }
        if let Some(navigation) = asked {
            self.incoming_navigation(navigation);
        }
    }

    /// The shown document's `readyState` (HTML section 3.1.5): `loading`
    /// while it is parsed, `interactive` until its load event, then
    /// `complete` (M26: as its lifecycle events have it).
    fn ready_state(&self) -> scripts::ReadyState {
        // A document `document.open()` opened is loading until closed.
        if self.shown.parsing.is_some()
            || self.shown.unreached.is_some()
            || self.shown.scripts.document_open()
        {
            scripts::ReadyState::Loading
        } else if self.shown.lifecycle.loaded
            || (!self.scripts_run() && self.load_state == LoadState::Loaded)
        {
            scripts::ReadyState::Complete
        } else {
            scripts::ReadyState::Interactive
        }
    }

    /// Fetches `url`'s document, for `handling` once it is shown. The
    /// browser's own `about:` pages are made at once instead: HTML leaves
    /// every `about:` URL but `about:blank` to the user agent, and this
    /// one has `about:mirel`, and an error page for any other.
    fn start_navigation(&mut self, url: Url, handling: Handling) {
        self.start_navigation_with(url, handling, None, None);
    }

    /// [`Engine::start_navigation`], a POST of `post` when given (M26.9),
    /// started by the document `source` names, if any (M27): its origin
    /// goes with the request, for `Origin`, `Sec-Fetch-*` and cookies.
    fn start_navigation_with(
        &mut self,
        url: Url,
        handling: Handling,
        post: Option<submit::Post>,
        source: Option<NavigationSource>,
    ) {
        self.cancel_navigation();
        self.posting = post.is_some();
        let pending_form = self.pending_form.take();
        // The browser's own pages (M37), of a tab's top-level document.
        if internal::is_internal(&url) && !self.frame.is_frame() {
            self.show_internal(url, handling);
            return;
        }
        self.leave_internal();
        if url.scheme() == "about" && url.path_str() != "blank" {
            // A mixed form page's links, followed from that page alone
            // (M33.3): "Send anyway" sends what it held back, in its
            // entry's place; "Go back" goes back.
            if self.shown.made && source.is_some() {
                match (url.path_str().as_str(), pending_form) {
                    ("mirel-send-form", Some(form)) => {
                        self.start_navigation_with(
                            form.url,
                            Handling::Replace,
                            form.post,
                            Some(form.source),
                        );
                        return;
                    }
                    ("mirel-go-back", _) => {
                        self.go_back();
                        return;
                    }
                    // An error page's "Try again" (M37).
                    ("mirel-reload", _) => {
                        match self.retry_by_owner {
                            true => self.retry_asked = true,
                            false => self.reload(),
                        }
                        return;
                    }
                    _ => {}
                }
            }
            // A demonstration (M37): a page of an opaque origin like any
            // other, its scripts and images its own, from a response of
            // the engine's own.
            if let Some(markup) = url.path_str().strip_prefix("mirel/").and_then(pages::demo) {
                self.answer_navigation(url, &markup, None, handling);
                return;
            }
            let shown = if url.path_str() == "mirel" {
                let mut page = Page::fetched(
                    self.new_page_id(),
                    url.clone(),
                    encoding::UTF_8,
                    None,
                    net::AddressSpace::Public,
                );
                let document = parsed_or_empty(pages::ABOUT_MIREL);
                let media = self.media(self.viewport);
                page.begin(&document, &mut self.network, &media);
                let mut shown = Shown::new(document, page);
                shown.salvageable = false;
                shown.made = true;
                shown
            } else {
                let error = LoadError::Network(NetworkError::BadScheme("about".to_owned()));
                self.made(pages::error(&url, &error), Some(error))
            };
            self.commit(shown, Some(url), handling);
            return;
        }
        let id = self.new_page_id();
        // A frame's navigation is an iframe's, made from its container's
        // document for mixed content and the address spaces (M33.2).
        let destination = if self.frame.is_frame() {
            net::Destination::Iframe
        } else {
            net::Destination::Document
        };
        let request = match post {
            Some(post) => {
                net::Request::post(url.clone(), destination, post.body, &post.content_type)
            }
            None => net::Request::get(url.clone(), destination),
        };
        let (mut request, form, referrer) = match source {
            Some(source) => {
                // What its first hop sends as the referrer (M33.3).
                let referrer = source
                    .referrer
                    .as_ref()
                    .and_then(|from| {
                        net::referrer::determine(from, &source.origin, source.referrer_policy, &url)
                    })
                    .unwrap_or_default();
                let mut request = request.from_document(source.origin, source.activated);
                // Its document's policies go with it (M33.1), and its
                // referrer (M33.3).
                request.csp = source.csp;
                request.form_submission = source.form;
                request.referrer = source
                    .referrer
                    .map_or(net::Referrer::None, |url| net::Referrer::Url(Box::new(url)));
                request.referrer_policy = Some(source.referrer_policy);
                (request, source.form, referrer)
            }
            // The user's own navigation has none.
            None => {
                let mut request = request;
                request.referrer = net::Referrer::None;
                (request, false, String::new())
            }
        };
        if let Some(container) = self.frame.container.clone() {
            if request.origin.is_none() {
                request.origin = Some(container.origin.clone());
            }
            request.initiator = Some(container);
            // Its site for cookies is its ancestors' (M33.2), and its
            // container's `frame-src` decides (M33.1), but for a form's,
            // which its own `form-action` does.
            request.partition = self.frame_partition();
            if !form {
                request.csp.clone_from(&self.frame.container_csp);
            }
            // Its container's document asks for it (M33.4).
            request.local_network = self.frame_local_network(&url);
        }
        // The HTTP cache by how the navigation came (M38): a reload
        // revalidates the document, one bypassing the cache neither reads
        // it nor lets the document's subresources read it, and a
        // traversal takes what is stored, stale or not.
        request.cache = match handling {
            Handling::Reload if self.bypassing_cache => {
                self.network.bypass_cache(id);
                net::CacheMode::Reload
            }
            Handling::Reload => net::CacheMode::NoCache,
            Handling::Traverse(_) => net::CacheMode::ForceCache,
            Handling::Push | Handling::Replace => net::CacheMode::Default,
        };
        // A navigation a document started names it as its client (M39).
        if request.origin.is_some() || matches!(handling, Handling::Reload) {
            request.client = Some(self.shown.scripts.service_id());
        }
        self.network.fetch(id, Target::Document, request);
        self.navigation = Some(Navigation {
            url,
            incoming: Incoming::Fetching(id),
            handling,
            started: self.time_origin(),
            creator: None,
            sandbox: self.creation_sandbox(),
            referrer,
        });
        self.load_state = LoadState::Loading;
    }

    /// `page`, the DevTools panel's when the engine shows the panel and
    /// it is under the panel's URL (M36).
    fn panel_page(&self, page: Page) -> Page {
        if self.panel
            && page.url().is_some_and(|url| {
                url.as_str() == devtools::PANEL_URL || internal::is_internal(url)
            })
        {
            page.into_panel()
        } else {
            page
        }
    }

    /// Shows the browser's page saying a renderer stopped (M34.4, D34),
    /// under `url`: `why` it did, and the file a dump of it was written
    /// to, if one was. The browser's own engine shows it, for a tab or a
    /// frame whose renderer is gone.
    /// With `retry`, it has a "Try again", which the owner does
    /// ([`Engine::take_retry`]).
    pub fn show_stopped(&mut self, url: Option<Url>, why: &str, dump: Option<&str>, retry: bool) {
        self.cancel_navigation();
        self.retry_by_owner = true;
        let shown = self.made(
            pages::stopped(url.as_ref(), why, dump, retry),
            Some(LoadError::Lost),
        );
        self.commit(shown, url, Handling::Replace);
    }

    /// A page the browser made, `document`, with no URL of its own so
    /// that nothing in it resolves against the URL it is shown under,
    /// and never kept by the back-forward cache; `failure` for an error
    /// page.
    fn made(&mut self, document: Document, failure: Option<LoadError>) -> Shown {
        let mut page = Page::given(self.new_page_id());
        let media = self.media(self.viewport);
        page.begin(&document, &mut self.network, &media);
        let mut shown = Shown::new(document, page);
        shown.salvageable = false;
        shown.failure = failure;
        shown.made = true;
        shown
    }

    /// Takes the response to the shown document's icon: kept when its
    /// status is ok, its computed type an image type and its body no
    /// larger than [`MAX_ICON_BYTES`]. HTML's `load` event does not wait
    /// for it, and neither does the load state.
    fn icon_arrived(&mut self, page: PageId, result: Result<net::Response, LoadError>) {
        if page != self.shown.page.id() {
            return;
        }
        let Ok(response) = result else {
            return;
        };
        let computed = loader::computed_type(&response);
        if response.ok() && computed.is_image() && response.body.len() <= MAX_ICON_BYTES {
            self.shown.icon = Some(Icon {
                url: response.url().clone(),
                mime_type: computed.essence().to_owned(),
                bytes: response.body,
            });
        }
    }

    /// The document's icon (HTML's `icon` link type, else
    /// `/favicon.ico`), once it has arrived; none for a document without
    /// one, or whose icon failed.
    pub fn icon(&self) -> Option<&Icon> {
        self.shown.icon.as_ref()
    }

    /// The document's title, as `document.title` reads it: the text of
    /// the first `title` element in tree order, its own text children
    /// joined, with ASCII whitespace stripped from its ends and each run
    /// of it inside collapsed to one space. Empty when there is none.
    pub fn title(&self) -> String {
        scripts::document_title(&self.shown.document)
    }

    /// Runs scripts from now on, or not (M24): they are off unless asked
    /// for, since no untrusted script is to run before the isolation of
    /// M33 and M34 (roadmap risk R2). A document already loaded keeps how
    /// it was parsed; the `scripting` media feature follows at once.
    /// Scans documents ahead of their parser for what to preload (M38),
    /// or not; on by default.
    pub fn set_preload_scanner(&mut self, on: bool) {
        self.for_each_frame(&mut |frame| frame.set_preload_scanner(on));
        self.preload_scanner = on;
    }

    /// Lets pages start sound without the user's activation, or not
    /// (M40): the web-platform tests' runner's, as the reference browser
    /// is run for them (`--autoplay-policy=no-user-gesture-required`).
    pub fn set_autoplay(&mut self, on: bool) {
        frames::lock(&self.frame.tree).set_autoplay(on);
    }

    /// Its documents reach the GPU through `client` (M41): a renderer's,
    /// whose requests the browser relays to the GPU process.
    pub fn set_gpu(&mut self, client: Arc<gpu::GpuClient>) {
        self.gpu = Some(client);
    }

    /// Its client of the GPU service: the one given, else one of a
    /// service in this process, whose thread starts at its first
    /// request; `None` without the `gpu` feature.
    pub fn gpu(&self) -> Option<Arc<gpu::GpuClient>> {
        self.gpu.clone()
    }

    pub fn set_scripting(&mut self, on: bool) {
        // An internal page's scripts run whatever the setting (M37).
        if self.own_scripting.is_some() {
            self.own_scripting = Some(on);
            return;
        }
        self.for_each_frame(&mut |frame| frame.set_scripting(on));
        self.scripting = on;
        let media = self.media(self.viewport);
        if self
            .shown
            .styled
            .as_ref()
            .is_some_and(|cached| self.shown.stylesheets.media_changed(&cached.styles, &media))
        {
            self.changed = true;
        }
    }

    /// Whether scripts run.
    pub fn scripting(&self) -> bool {
        self.own_scripting.unwrap_or(self.scripting)
    }

    /// Whether the shown document's scripts run: scripting is on, and
    /// its sandbox does not stop them (M33.2).
    fn scripts_run(&self) -> bool {
        self.scripting && !self.shown.page.sandbox().has(sandbox::Sandbox::SCRIPTS)
    }

    /// Sends the compatible user agent string in requests and
    /// `navigator`, Chrome's with this browser named after it (D80), the
    /// default; off, D12's minimal one and Gecko's `navigator`. Takes the
    /// place of the client: a test's own goes.
    pub fn set_compat_user_agent(&mut self, on: bool) {
        self.compat_user_agent = on;
        let agent = if on {
            net::USER_AGENT
        } else {
            net::MINIMAL_USER_AGENT
        };
        self.network
            .set_client(net::Client::default().with_user_agent(agent));
        let client = self.network.client();
        self.for_each_frame(&mut |frame| {
            frame.compat_user_agent = on;
            frame.network.share_client(client.clone());
        });
    }

    /// The shown document's console since it was last taken (M24.7):
    /// what its scripts wrote, and the errors they reported; after what
    /// a document left wrote as it was left (M26).
    pub fn take_console(&mut self) -> Vec<ConsoleEntry> {
        let mut entries = std::mem::take(&mut self.departed);
        let own = self.shown.scripts.take_console();
        let own = self.frame_lines(own, self.shown.page.url());
        entries.extend(own);
        entries.extend(self.take_frame_console());
        // When it was taken, on the engine's clock (M36).
        let now = self.now().as_millis() as u64;
        for entry in &mut entries {
            if entry.time == 0 {
                entry.time = now;
            }
        }
        entries
    }

    /// Where the shown document's scripting stands (M24.7).
    pub fn scripts(&self) -> ScriptState {
        if self.scripts_run() {
            self.shown.scripts.state()
        } else {
            ScriptState::Off
        }
    }

    /// What the user should be told of the latest navigation that
    /// showed no page, once: a download this version cannot save. The
    /// shell shows it in the status bubble.
    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take().or_else(|| self.take_frame_notice())
    }

    /// Whether a crypto job of its documents or their workers waits or
    /// runs on the renderer's lane (G255 step 7): work off its thread, as
    /// a worker's is, which its owner gives real time.
    pub fn crypto_busy(&self) -> bool {
        self.lane.busy()
    }

    /// Whether the renderer's crypto lane left dead work running past its
    /// bound since this was last asked (G255 step 7): its site's next
    /// documents go to a new renderer.
    pub fn take_retire(&mut self) -> bool {
        self.lane.take_retire()
    }

    /// Runs its documents' crypto jobs on the lane `with` runs them on,
    /// the renderer's, which its views share (G255 step 7).
    pub fn share_lane(&mut self, with: &Engine) {
        self.lane = with.lane.clone();
        self.shown.scripts.use_lane(&self.lane);
    }

    /// Aborts the navigation under way, if there is one.
    fn cancel_navigation(&mut self) {
        self.handed_over = false;
        if let Some(navigation) = self.navigation.take() {
            self.network.cancel(navigation.incoming.id(), None);
        }
    }

    /// Goes back one entry in the session history, if there is one
    /// before the current one: [`Engine::traverse`] by -1.
    pub fn go_back(&mut self) {
        self.traverse(-1);
    }

    /// The URLs of the session history's entries (an entry of a document
    /// given as source as `about:blank`), and the current one's index
    /// (M34.1): what the browser keeps of a renderer's segment.
    pub(crate) fn history_urls(&self) -> (Vec<Url>, usize) {
        let blank = || Url::parse("about:blank").expect("about:blank parses");
        let urls = self
            .history
            .entries()
            .iter()
            .map(|entry| entry.url.clone().unwrap_or_else(blank))
            .collect();
        (urls, self.history.current_index())
    }

    /// Drops the entries after the current one (M34.1): the browser's
    /// history goes on in another renderer.
    pub(crate) fn drop_forward(&mut self) {
        self.history.drop_forward();
    }

    /// Makes the session history `urls`, the current entry the one at
    /// `index`, which is loaded (M34.1): a segment restored in a new
    /// renderer.
    pub(crate) fn restore_history(&mut self, urls: Vec<Url>, index: usize) {
        if urls.is_empty() {
            return;
        }
        let index = index.min(urls.len() - 1);
        let url = urls[index].clone();
        self.history
            .restore(urls.into_iter().map(Some).collect(), index);
        self.start_navigation(url, Handling::Traverse(index));
    }

    /// Goes forward one entry, if there is one after the current one.
    pub fn go_forward(&mut self) {
        self.traverse(1);
    }

    /// Whether there is an entry before the current one.
    pub fn can_go_back(&self) -> bool {
        self.history.can_go_back()
    }

    /// Whether there is an entry after the current one.
    pub fn can_go_forward(&self) -> bool {
        self.history.can_go_forward()
    }

    /// Makes the entry `delta` away from the current one current, as
    /// HTML's "traverse the history by a delta" does; a delta past
    /// either end does nothing, and 0 reloads. A navigation under way is
    /// aborted, and the current entry's scroll position saved. An entry
    /// of the same document state shows the same document, at the
    /// entry's URL; another shows the document the back-forward cache
    /// kept for it, whole, or, when it kept none, its URL is fetched
    /// again for it. Either way the entry's scroll position is restored.
    pub fn traverse(&mut self, delta: isize) {
        if delta == 0 {
            self.reload();
            return;
        }
        let Some((index, entry)) = self.history.by_delta(delta) else {
            return;
        };
        let (state, url, scroll) = (entry.state, entry.url.clone(), entry.scroll);
        if !url.as_ref().is_some_and(internal::is_internal) {
            self.leave_internal();
        }
        self.cancel_navigation();
        self.history.current_mut().scroll = self.shown.scroll_target;
        let left_state = self.history.current().state;
        let left_url = self.history.current().url.clone();
        if state == left_state {
            self.history.go_to(index);
            let (classic, manual) = {
                let entry = self.history.current();
                (entry.classic.clone(), entry.manual)
            };
            if let Some(url) = &url {
                self.shown.page.set_url(url.clone());
            }
            // An entry whose scroll restoration mode is manual leaves the
            // scroll position where it is.
            if !manual {
                self.goal = Some(ScrollGoal::Offset(scroll));
                self.scroll_now();
            }
            self.changed = true;
            self.settle_load_state();
            self.update_target();
            // Another entry of the document's (HTML's "update document
            // for history step application"): its state is the
            // document's, fired in `popstate`, and a changed fragment is
            // told in `hashchange` after.
            self.pop_state(classic);
            self.queue_hashchange(left_url.as_ref(), url.as_ref());
        } else if let Some(kept) = self.history.take_kept(state) {
            self.history.go_to(index);
            let left = self.show(*kept);
            self.leave(left, left_state);
            if !self.history.current().manual {
                self.goal = Some(ScrollGoal::Offset(scroll));
            }
            self.settle_load_state();
            // Shown again from the cache (M26).
            self.fire(
                js::Target::Window,
                js::EventInit::new("PageTransitionEvent", "pageshow")
                    .with("bubbles", js::Field::Bool(true))
                    .with("cancelable", js::Field::Bool(true))
                    .with("persisted", js::Field::Bool(true)),
            );
        } else if let Some(url) = url {
            if self.history.entry_mut(index).posted {
                self.resubmission(url, Handling::Traverse(index));
            } else {
                self.start_navigation(url, Handling::Traverse(index));
            }
        }
    }

    /// The page shown in place of a document a form's POST made, which
    /// would be sent again (M26.9, G57): the reference browser asks first,
    /// and with no dialog to ask in, this says why nothing was sent.
    fn resubmission(&mut self, url: Url, handling: Handling) {
        let shown = self.made(pages::resubmission(&url), None);
        self.commit(shown, Some(url), handling);
    }

    /// Fetches the current entry's URL again and shows the new document
    /// in the same entry, at its scroll position, as HTML's reload does.
    /// A document given to the engine has no URL, and is not reloaded.
    /// [`Engine::reload`], bypassing the HTTP cache (M38): the document
    /// and its subresources fetched from the network whatever is stored,
    /// as the reference browser's Ctrl+Shift+R does.
    pub fn reload_bypassing_cache(&mut self) {
        self.bypassing_cache = true;
        self.reload();
        self.bypassing_cache = false;
    }

    pub fn reload(&mut self) {
        if let Some(url) = self.history.current().url.clone() {
            // A form's POST is not sent again by itself (M26.9).
            if self.history.current().posted {
                self.resubmission(url, Handling::Reload);
                return;
            }
            self.start_navigation(url, Handling::Reload);
        }
    }

    /// HTML's "stop loading": the navigation under way is aborted, and so
    /// are the shown document's own fetches. Its stylesheets aborted
    /// that way count as failed, and the load is over. A document whose
    /// fetches were aborted is not kept by the back-forward cache.
    pub fn stop(&mut self) {
        self.cancel_navigation();
        self.for_each_frame(&mut |frame| frame.stop());
        if let Some(parsing) = &mut self.shown.parsing {
            parsing.load.end();
            self.wake();
        }
        self.shown.scripts.abort();
        self.shown.unreached = None;
        if self.shown.page.abort(&mut self.network) {
            self.shown.salvageable = false;
            self.sheets_changed();
        }
        self.settle_load_state();
    }

    /// Takes every fetch result that has arrived and applies it: a
    /// document is parsed, and shown once its blocking stylesheets have
    /// arrived or failed; a stylesheet takes its place among the
    /// document's, which restyles it. Says whether a frame is wanted,
    /// as [`Engine::needs_frame`] does. The shell calls it when the
    /// waker wakes it.
    pub fn poll_network(&mut self) -> bool {
        self.take_worker_messages();
        while let Some(taken) = self.network.take() {
            match taken {
                loader::Taken::Arrived(arrived) => self.arrived(arrived),
                loader::Taken::Socket(socket) => self.socket_arrived(socket),
                loader::Taken::Source(source) => self.source_arrived(source),
                loader::Taken::Head { page, response } => self.document_head(page, response),
                loader::Taken::Body { page, bytes } => self.document_body(page, &bytes),
            }
        }
        // The `<link rel=preload>`s whose fetches ended.
        for (link, loaded) in self.network.take_settled_links(self.shown.page.id()) {
            let kind = if loaded { "load" } else { "error" };
            self.shown.scripts.element_event(link, kind);
        }
        self.parse_incoming();
        self.parse_shown();
        self.run_scripts();
        self.report_violations();
        while let Some(finished) = self.decoder.take() {
            self.image_read(finished);
        }
        // The frames' (M33.2).
        self.poll_frames();
        self.needs_frame()
    }

    /// The shown document's live workers, for the tests (M31).
    #[cfg(test)]
    pub(crate) fn live_workers(&self) -> Arc<std::sync::atomic::AtomicUsize> {
        self.shown.scripts.live_workers()
    }

    /// Takes what the workers of the document shown and of the one on
    /// its way sent (M31), queued as their tasks.
    /// Gives document `page` of frame `frame`, this engine's or one of
    /// its frames', what the service workers told it through the browser
    /// (M39); whether it was there.
    pub(crate) fn service_worker_task(&mut self, frame: u32, page: PageId, task: &str) -> bool {
        let mut found = false;
        let mut give = |engine: &mut Engine| {
            if found || engine.frame.key != frame || engine.shown.page.id() != page {
                return;
            }
            engine.shown.scripts.tell_service_worker(task.to_owned());
            found = true;
        };
        give(self);
        self.for_each_frame(&mut give);
        found
    }

    /// The storage areas the engine's documents reach: the browser's in a
    /// renderer, the engine's storage's otherwise.
    fn areas(&self) -> Arc<dyn storage::Areas> {
        match &self.areas {
            Some(areas) => areas.clone(),
            None => Arc::new(storage::TabAreas {
                storage: self.storage.clone(),
                tab: self.tab,
            }),
        }
    }

    /// The document of `page` as the service workers' client (M39): its
    /// id if a registration of its URL controls it, so that its requests
    /// go to it first; none for a document that may have none.
    fn service_worker_client(&self, page: &Page, scripts: &scripts::Scripts) -> Option<String> {
        let url = page.url()?.clone();
        if !matches!(url.scheme(), "http" | "https")
            || !page.is_secure_context()
            || page.origin().is_opaque()
            || page.sandbox().has(sandbox::Sandbox::ORIGIN)
        {
            return None;
        }
        let key = self.area_key(page)?;
        let client = scripts.service_client(&key, page.id(), url, self.frame.is_frame());
        let answer = self.areas().service_worker(&client, r#"{"op":"commit"}"#);
        // Its id as the registry knows it: the browser's, in a renderer.
        let result = devtools::Json::parse(&answer).ok()?.get("result")?.clone();
        let controlled = result
            .get("controller")
            .is_some_and(|controller| *controller != devtools::Json::Null);
        let id = result
            .get("id")
            .and_then(devtools::Json::as_str)?
            .to_owned();
        controlled.then_some(id)
    }

    fn take_worker_messages(&mut self) {
        let now = self.now();
        self.shown.scripts.take_worker_messages(now);
        // A document whose scripts do not run hears its media itself.
        if !self.scripts_run() {
            let shown = &mut self.shown;
            shown
                .scripts
                .hear_media_unscripted(&shown.document, &shown.page);
        }
        // A placeholder canvas takes the size its worker gave its
        // offscreen (M31.4).
        let resizes = self.shown.scripts.take_placeholder_resizes();
        if !resizes.is_empty() {
            for (node, (width, height)) in resizes {
                let _ = self
                    .shown
                    .document
                    .set_attribute(node, "width", &width.to_string());
                let _ = self
                    .shown
                    .document
                    .set_attribute(node, "height", &height.to_string());
            }
            self.scripts_ran();
        }
        if let Some(Navigation {
            incoming: Incoming::Parsing { parsing, .. },
            ..
        }) = &mut self.navigation
        {
            parsing.scripts.take_worker_messages(now);
        }
    }

    /// Whether an image a frame drew is being decoded (M23.5): a frame
    /// drawn once it is shows it, as one drawn now does not. The waker
    /// wakes the caller when it is done.
    pub fn decoding(&self) -> bool {
        self.shown.images.decoding() || self.frames_busy(Engine::decoding)
    }

    /// Fetches the images the shown document's `img` elements show that
    /// are not yet wanted (M23.1). A page with no URL fetches nothing,
    /// nor does one the browser made.
    fn request_images(&mut self) {
        if self.shown.made {
            return;
        }
        self.sync_csp();
        let Some(initiator) = self.shown.page.initiator() else {
            return;
        };
        // An `img`'s `srcset` chooses for the viewport and the display's
        // scale (G35).
        let media = self.media(self.viewport);
        let lazy = self.scripts_run();
        let shown = &mut self.shown;
        let wanted = shown.images.scan(
            &shown.document,
            &shown.page,
            &media,
            lazy,
            &mut self.next_image,
        );
        for (url, cross, referrer_policy) in wanted {
            let key = cross.key(&url);
            let mut request = net::Request::get(url, net::Destination::Image)
                .initiated_by(initiator.clone())
                .with_body_limit(images::MAX_IMAGE_BYTES);
            // Its `referrerpolicy` (M33.3), else the document's.
            request.referrer_policy = referrer_policy;
            // `crossorigin` asks in CORS mode (M30): an answer another
            // origin does not allow is a network error, a broken image.
            match cross {
                image_store::CrossOrigin::None => {}
                image_store::CrossOrigin::Anonymous => {
                    request.mode = net::Mode::Cors;
                    request.credentials = net::Credentials::SameOrigin;
                }
                image_store::CrossOrigin::UseCredentials => {
                    request.mode = net::Mode::Cors;
                    request.credentials = net::Credentials::Include;
                }
            }
            self.network
                .fetch(shown.page.id(), Target::Image { url: key }, request);
        }
        self.share_drawables();
        // An element showing an image that came before it was made is
        // told now (M26).
        for url in self.shown.images.known() {
            self.tell_images(&url);
        }
    }

    /// Fetches the images the shown document's styles name that are not
    /// yet wanted (M23.3), as [`Engine::request_images`] does its `img`s'.
    fn request_css_images(&mut self) {
        if self.shown.made {
            return;
        }
        self.sync_csp();
        let Some(initiator) = self.shown.page.initiator() else {
            return;
        };
        let shown = &mut self.shown;
        let Some(styled) = &shown.styled else {
            return;
        };
        let wanted = shown.images.scan_styles(
            &shown.document,
            &styled.styles,
            &shown.page,
            &mut self.next_image,
        );
        for url in wanted {
            let key = url.as_str().to_owned();
            let request = net::Request::get(url, net::Destination::Image)
                .initiated_by(initiator.clone())
                .with_body_limit(images::MAX_IMAGE_BYTES);
            self.network
                .fetch(shown.page.id(), Target::Image { url: key }, request);
        }
    }

    /// Takes the response to one of the shown document's images: its
    /// header is read next, off this thread.
    fn image_arrived(&mut self, page: PageId, url: &str, result: Result<net::Response, LoadError>) {
        if page != self.shown.page.id() {
            return;
        }
        self.resource_failed(url, &result);
        // An opaque response, another origin's without CORS, taints a
        // canvas that draws it (M30).
        let clean = result
            .as_ref()
            .is_ok_and(|response| response.response_type != net::ResponseType::Opaque);
        // An SVG image (M32): typed so, or typed nothing an image is known
        // by and beginning like one.
        let svg = result.as_ref().is_ok_and(|response| {
            let mime = response.mime_type.as_ref().map(|m| m.essence().to_owned());
            svg_images::is_svg(mime.as_deref(), &response.body)
        });
        match self
            .shown
            .images
            .fetched(url, result.ok().map(|response| response.body), clean, svg)
        {
            Some(work) => self.decoder.start(page, url.to_owned(), work),
            None => self.image_changed(url),
        }
    }

    /// Says on the shown document's console that the image or stylesheet
    /// at `url` could not be had (M36), as the reference browser does: a
    /// network error, or an error status.
    fn resource_failed(&mut self, url: &str, result: &Result<net::Response, LoadError>) {
        let text = match result {
            // The policy's own line says why, as in the reference browser.
            Err(LoadError::Network(NetworkError::Csp(_))) => return,
            Err(error) => format!("Failed to load resource: {url}: {error}"),
            Ok(response) if response.status >= 400 => format!(
                "Failed to load resource: the server responded with a status of {} ({url})",
                response.status
            ),
            Ok(_) => return,
        };
        let mut entry = ConsoleEntry::of(
            scripts::ConsoleSource::Network,
            js::ConsoleLevel::Error,
            text,
        );
        entry.url = url.to_owned();
        self.shown.scripts.log(entry);
    }

    /// Takes a decode thread's result for the shown document.
    fn image_read(&mut self, finished: image_store::Finished) {
        if finished.page != self.shown.page.id() {
            return;
        }
        let image_store::Finished {
            url, done, bytes, ..
        } = finished;
        let now = self.shown.animations.borrow().time();
        if self.shown.images.done(&url, done, Some(bytes), now) {
            self.image_changed(&url);
        } else {
            // New pixels to draw; nothing to lay out.
            self.changed = true;
            self.share_drawables();
        }
    }

    /// What the shown document's `img`s give a canvas to draw (M30),
    /// shared with its scripts' host.
    fn share_drawables(&mut self) {
        let drawables = self.shown.images.drawables();
        let mut shared = self
            .shown
            .drawables
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        shared.page = Some(self.shown.page.id());
        shared.update(drawables);
    }

    /// An image's size or brokenness changed: the boxes showing it are
    /// laid out again.
    fn image_changed(&mut self, url: &str) {
        self.share_drawables();
        self.tell_images(url);
        let users = self.shown.images.users(url);
        if !users.is_empty() {
            self.shown
                .layout_cache
                .invalidate(&self.shown.document, &[], &users);
            self.shown.layout = None;
        }
        // A marker's or a `content`'s image (M23.3): which boxes show it
        // is not kept, and such an arrival is rare: all are laid out.
        if self.shown.images.lays_out(url) {
            self.shown.layout_cache.clear();
            self.shown.layout = None;
        }
        self.changed = true;
        self.update_load_state();
    }

    /// Tells the `img` elements showing `url` whether it came, once it is
    /// known (M26): `load` once its size is, `error` if it is broken;
    /// each element once for each URL.
    fn tell_images(&mut self, url: &str) {
        let Some(broken) = self.shown.images.outcome(url) else {
            return;
        };
        let kind = if broken { "error" } else { "load" };
        for node in self.shown.images.users(url) {
            if self.shown.document.tag(node) != Some("img")
                || self.shown.told.get(&node).is_some_and(|told| told == url)
            {
                continue;
            }
            self.shown.told.insert(node, url.to_owned());
            self.fire(
                js::Target::Node(scripts::handle(node)),
                js::EventInit::new("Event", kind),
            );
        }
    }

    /// The pixels of the shown document's image numbered `id`, if
    /// decoded; asked for the first time, they are decoded off this
    /// thread (M23.5), and a frame drawn once they are shows them.
    fn image_pixels(&mut self, id: u64) -> Option<std::sync::Arc<images::Image>> {
        let url = self.shown.images.url_of(id)?.to_owned();
        let (pixels, work) = self.shown.images.pixels(&url);
        if let Some(work) = work {
            self.decoder.start(self.shown.page.id(), url, work);
        }
        pixels
    }

    /// Presses the controls of the media element `target`, if it has
    /// them and the press at `(x, y)` in the viewport is on one (M40):
    /// play and pause, mute, or the timeline, which seeks where pressed.
    fn press_media_controls(&mut self, target: NodeId, x: f32, y: f32) {
        let document = &self.shown.document;
        let audio = match document.tag(target) {
            Some("video") => false,
            Some("audio") => true,
            _ => return,
        };
        if document.attr(target, "controls").is_none() {
            return;
        }
        let (width, _) = self.viewport;
        let scroll_y = self.shown.scroll_y;
        let layout = self.layout(width as f32);
        // Its content: the replaced fragment, where paint drew them.
        let Some(placed) = layout.placed().find(|p| {
            p.fragment.node == target
                && matches!(p.fragment.kind, layout::FragmentKind::Replaced(_))
        }) else {
            return;
        };
        let content = paint::Rect {
            x: placed.x,
            y: placed.y,
            w: placed.fragment.w,
            h: placed.fragment.h,
        };
        let controls = paint::controls(content, audio);
        let y = y + scroll_y;
        let inside = |r: paint::Rect| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h;
        let action = if inside(controls.play) {
            playback::Control::Play
        } else if inside(controls.mute) {
            playback::Control::Mute
        } else if inside(controls.timeline) && controls.timeline.w > 0.0 {
            playback::Control::Seek(f64::from((x - controls.timeline.x) / controls.timeline.w))
        } else {
            return;
        };
        let shown = &mut self.shown;
        shown.scripts.media_control(
            target,
            action,
            &shown.document,
            &shown.page,
            &mut self.network,
        );
        self.changed = true;
    }

    /// What the media elements show as of this frame (M40): a box whose
    /// picture's size changed is laid out again.
    fn sync_media(&mut self) {
        self.shown.scripts.take_media_changed();
        let states = self.shown.scripts.media_states();
        let resized = self.shown.images.set_media(states);
        if !resized.is_empty() {
            self.shown
                .layout_cache
                .invalidate(&self.shown.document, &[], &resized);
            self.shown.layout = None;
        }
    }

    /// Gives each image `items` draw its pixels where they are decoded,
    /// and has the others decoded (M23.2); and an animation the frame its
    /// timeline is at (M23.1). Notes when the next frame comes of those
    /// in the viewport, `width` by `height`, through their groups'
    /// matrices, or whose place cannot be told; one elsewhere moves on
    /// unseen.
    fn show_pixels(&mut self, items: &mut [DisplayItem], width: f32, height: f32) {
        dom::hook!("engine::show_pixels");
        let now = self.shown.animations.borrow().time();
        let frame = self.shown.images.next_frame();
        // First the size each image is drawn at and whether in view, so
        // that a decode asked for knows how large (M23.5).
        let mut seen = Vec::new();
        // Each image's drawn size, for an `<svg>`'s drawing (M32).
        let mut sizes = Vec::new();
        // The outer `<svg>`s shown, their drawings landed on whole device
        // pixels on the way (M32.4).
        let mut svgs = Vec::new();
        let mut groups = vec![style::transform::Matrix::IDENTITY];
        for item in items.iter_mut() {
            let (image, rect, tile) = match item {
                DisplayItem::PushGroup { matrix, .. } => {
                    let outer = groups.last().expect("the viewport's");
                    groups.push(outer.then(matrix));
                    continue;
                }
                DisplayItem::PopGroup => {
                    if groups.len() > 1 {
                        groups.pop();
                    }
                    continue;
                }
                DisplayItem::Image {
                    x, y, w, h, image, ..
                } => {
                    if let Some(node) = paint::svg_node(image.id) {
                        snap_svg(groups.last().expect("the viewport's"), [x, y, w, h]);
                        svgs.push(node);
                    }
                    // A frame's drawing lands on whole pixels too (M33.2).
                    if paint::frame_node(image.id).is_some() {
                        snap_svg(groups.last().expect("the viewport's"), [x, y, w, h]);
                    }
                    (&*image, [*x, *y, *w, *h], [*x, *y, *w, *h])
                }
                DisplayItem::Pattern {
                    x,
                    y,
                    w,
                    h,
                    tile,
                    image,
                    ..
                } => (&*image, [*x, *y, *w, *h], *tile),
                _ => continue,
            };
            let matrix = groups.last().expect("the viewport's");
            seen.push(
                matrix
                    .bounds(rect[0], rect[1], rect[2], rect[3])
                    .is_none_or(|(l, t, r, b)| l < width && r > 0.0 && t < height && b > 0.0),
            );
            let size = drawn_size(matrix, tile, image);
            sizes.push(size);
            if paint::canvas_node(image.id).is_none()
                && paint::svg_node(image.id).is_none()
                && paint::frame_node(image.id).is_none()
                && paint::video_node(image.id).is_none()
            {
                self.shown.images.drew(image.id, frame, size);
            }
        }
        // The drawings of outer `<svg>`s no longer shown are let go, and
        // the prefixes kept of those that stopped changing.
        if !self.shown.svgs.is_empty() {
            self.shown.svgs.retain(|node, _| svgs.contains(node));
            self.shown.svgs_painted += 1;
            let painted = self.shown.svgs_painted;
            for drawing in self.shown.svgs.values_mut() {
                if drawing
                    .prefix
                    .as_ref()
                    .is_some_and(|kept| kept.used + SVG_PREFIX_FRAMES < painted)
                {
                    drawing.prefix = None;
                }
            }
        }
        // The outer `<svg>`s' trees that changed, built under one
        // recascade before they are drawn.
        let svg_wanted: Vec<(NodeId, (f32, f32))> = items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Image { image, w, h, .. }
                | DisplayItem::Pattern { image, w, h, .. } => {
                    paint::svg_node(image.id).map(|node| (node, (*w, *h)))
                }
                _ => None,
            })
            .collect();
        if !svg_wanted.is_empty() {
            self.svg_trees(&svg_wanted);
        }
        // Which frames the page shows is found again: one whose `iframe`
        // is not rendered has no item, and is out of view.
        for frame in self.shown.frames.values_mut() {
            frame.in_view = false;
        }
        let mut next: Option<f64> = None;
        let mut seen = seen.into_iter();
        let mut sizes = sizes.into_iter();
        for item in items {
            let (image, place) = match item {
                DisplayItem::Image { image, w, h, .. } => (image, (*w, *h)),
                DisplayItem::Pattern { image, w, h, .. } => (image, (*w, *h)),
                _ => continue,
            };
            let seen = seen.next().unwrap_or(true);
            let size = sizes.next().unwrap_or(place);
            // An outer `<svg>`'s drawing (M32), at the size it lands on.
            if let Some(node) = paint::svg_node(image.id) {
                if let Some((frame, pixels)) = self.svg_pixels(node, place, size) {
                    image.pixels = Some(pixels);
                    image.frame = frame;
                }
                continue;
            }
            // A frame's document (M33.2), drawn at the size it lands on,
            // when any of it shows: one out of view keeps its last drawing.
            if let Some(node) = paint::frame_node(image.id) {
                if let Some(frame) = self.shown.frames.get_mut(&node) {
                    frame.in_view |= seen;
                }
                if !seen {
                    if let Some((frame, pixels)) = self.frame_drawn(node) {
                        image.pixels = Some(pixels);
                        image.frame = frame;
                    }
                    continue;
                }
                let time = self.drawing_at;
                if let Some((frame, pixels)) = self.frame_pixels(node, place, size, time) {
                    image.pixels = Some(pixels);
                    image.frame = frame;
                }
                continue;
            }
            // A video's picture now (M40), its number as the frame.
            if let Some(node) = paint::video_node(image.id) {
                if let Some((number, pixels)) = self.shown.scripts.video_pixels(node) {
                    image.pixels = Some(pixels);
                    image.frame = number;
                }
                continue;
            }
            // A canvas's bitmap (M30.3), its generation as the frame.
            if let Some(node) = paint::canvas_node(image.id) {
                if let Some((generation, pixels)) = self.shown.scripts.canvas_pixels(node) {
                    image.pixels = Some(pixels);
                    image.frame = generation as u32;
                }
                continue;
            }
            if image.pixels.is_none() {
                image.pixels = self.image_pixels(image.id);
            }
            let Some(pixels) = image.pixels.as_deref().filter(|p| p.is_animated()) else {
                continue;
            };
            let Some(started) = self.shown.images.started(image.id) else {
                continue;
            };
            let (shown, change) = images::frame_at(pixels, (now - started) * 1000.0);
            image.frame = shown as u32;
            if let Some(change) = change.filter(|_| seen) {
                let at = started + change / 1000.0;
                next = Some(next.map_or(at, |n| n.min(at)));
            }
        }
        self.shown.next_image_frame = next;
        self.shown.images.keep_within_budget(frame);
    }

    /// Gives a page's scripts what its WebSocket did (G74); a page gone
    /// drops it, which closes the connection.
    fn socket_arrived(&mut self, socket: loader::SocketArrived) {
        let now = self.now();
        let loader::SocketArrived { page, id, update } = socket;
        if page == self.shown.page.id() {
            self.shown.scripts.socket_arrived(id, update, now);
        } else if let Some(Navigation {
            incoming:
                Incoming::Parsing {
                    page: incoming,
                    parsing,
                    ..
                },
            ..
        }) = &mut self.navigation
            && incoming.id() == page
        {
            parsing.scripts.socket_arrived(id, update, now);
        }
    }

    /// Gives a page's scripts what its EventSource's connection did
    /// (G74); a page gone drops it, which closes the connection.
    fn source_arrived(&mut self, source: loader::SourceArrived) {
        let now = self.now();
        let loader::SourceArrived { page, id, update } = source;
        if page == self.shown.page.id() {
            self.shown.scripts.source_arrived(id, update, now);
        } else if let Some(Navigation {
            incoming:
                Incoming::Parsing {
                    page: incoming,
                    parsing,
                    ..
                },
            ..
        }) = &mut self.navigation
            && incoming.id() == page
        {
            parsing.scripts.source_arrived(id, update, now);
        }
    }

    /// Applies one fetch's result.
    fn arrived(&mut self, arrived: loader::Arrived) {
        let loader::Arrived {
            id,
            page,
            target,
            result,
        } = arrived;
        match target {
            Target::Document => self.document_arrived(page, result),
            Target::Icon => self.icon_arrived(page, result),
            // A preload's waits in the network for a request (M38).
            Target::Report | Target::Preload => {}
            Target::Image { url } => self.image_arrived(page, &url, result),
            Target::Font { set, face } => self.font_arrived(page, (set, face), result),
            Target::Fetch => {
                // A task, run when tasks are (M27.1).
                let now = self.now();
                if page == self.shown.page.id() {
                    self.shown.scripts.fetch_arrived(id, result, now);
                } else if let Some(Navigation {
                    incoming:
                        Incoming::Parsing {
                            page: incoming,
                            parsing,
                            ..
                        },
                    ..
                }) = &mut self.navigation
                    && incoming.id() == page
                {
                    parsing.scripts.fetch_arrived(id, result, now);
                }
            }
            Target::Script => {
                // What is ready runs as the poll goes on.
                if page == self.shown.page.id() {
                    self.shown.scripts.arrived(id, result);
                } else if let Some(Navigation {
                    incoming:
                        Incoming::Parsing {
                            page: incoming,
                            parsing,
                            ..
                        },
                    ..
                }) = &mut self.navigation
                    && incoming.id() == page
                {
                    parsing.scripts.arrived(id, result);
                }
            }
            Target::Sheet { owner, path } => {
                if page == self.shown.page.id() {
                    // Its URL: the response's, or for a failure, a link's
                    // own (an import's failure is named by its sheet's).
                    let url = match &result {
                        Ok(response) => Some(response.url().to_string()),
                        Err(_) => self
                            .shown
                            .document
                            .attr(owner, "href")
                            .filter(|_| path.is_empty())
                            .and_then(|href| self.shown.page.resolve(&self.shown.document, href))
                            .map(|url| url.to_string()),
                    };
                    self.resource_failed(url.as_deref().unwrap_or_default(), &result);
                    let ok = result.as_ref().is_ok_and(loader::is_stylesheet);
                    let wanted = self.shown.page.awaits(owner, &path, id);
                    if self
                        .shown
                        .page
                        .sheet_arrived(owner, &path, id, result, &mut self.network)
                    {
                        self.sheets_changed();
                    }
                    // A link element hears whether its sheet came (M26).
                    if wanted && path.is_empty() && self.shown.document.tag(owner) == Some("link") {
                        let kind = if ok { "load" } else { "error" };
                        self.fire(
                            js::Target::Node(scripts::handle(owner)),
                            js::EventInit::new("Event", kind),
                        );
                    }
                    self.update_load_state();
                } else {
                    self.incoming_sheet_arrived(page, owner, &path, id, result);
                }
            }
        }
    }

    /// Takes the result of fetch `id` for a sheet of the document on its
    /// way, as [`Engine::arrived`] does the shown one's: a link element
    /// of a document being parsed hears whether its sheet came (M26), and
    /// the document is shown if it is now ready.
    fn incoming_sheet_arrived(
        &mut self,
        page: PageId,
        owner: NodeId,
        path: &[usize],
        id: loader::FetchId,
        result: Result<net::Response, LoadError>,
    ) {
        let window = self.incoming_window_env();
        let scripting = self.scripting;
        let mut asked = None;
        match &mut self.navigation {
            Some(Navigation {
                incoming: Incoming::Waiting { page: incoming, .. },
                ..
            }) if incoming.id() == page => {
                incoming.sheet_arrived(owner, path, id, result, &mut self.network);
            }
            Some(Navigation {
                incoming:
                    Incoming::Parsing {
                        page: incoming,
                        document,
                        parsing,
                    },
                ..
            }) if incoming.id() == page => {
                let ok = result.as_ref().is_ok_and(loader::is_stylesheet);
                let wanted = incoming.awaits(owner, path, id);
                incoming.sheet_arrived(owner, path, id, result, &mut self.network);
                if scripting
                    && !incoming.sandbox().has(sandbox::Sandbox::SCRIPTS)
                    && wanted
                    && path.is_empty()
                    && document.tag(owner) == Some("link")
                {
                    let loader::Parsing {
                        load,
                        scripts,
                        animations,
                        ..
                    } = &mut **parsing;
                    let mut lent = scripts::Lent {
                        document,
                        frames: None,
                        images: None,
                        animations: Some(animations),
                        styled: None,
                        page: incoming,
                        parser: Some(load),
                        network: &mut self.network,
                        ready: scripts::ReadyState::Loading,
                        window,
                    };
                    let kind = if ok { "load" } else { "error" };
                    scripts.dispatch(
                        &mut lent,
                        js::Target::Node(scripts::handle(owner)),
                        js::EventInit::new("Event", kind),
                    );
                    asked = scripts.take_navigation();
                }
            }
            _ => return,
        }
        if let Some(navigation) = asked {
            self.incoming_navigation(navigation);
            return;
        }
        self.commit_if_ready();
    }

    /// The head of the response to the navigation under way's document
    /// fetch: its body is to come (M24.8).
    fn document_head(&mut self, page: PageId, response: net::Response) {
        // A frame's response refused to be framed goes no further (M33.2).
        let fetching = matches!(
            &self.navigation,
            Some(Navigation { incoming: Incoming::Fetching(id), .. }) if *id == page
        );
        if fetching && self.refuse_framing(page, &response) {
            return;
        }
        if let Some(navigation) = &mut self.navigation
            && matches!(navigation.incoming, Incoming::Fetching(id) if id == page)
        {
            navigation.incoming = Incoming::Receiving {
                id: page,
                head: Box::new(response),
                body: Vec::new(),
                sniffed: false,
            };
        }
    }

    /// A piece of the body of a document being fetched: of the navigation
    /// under way's, kept until it is known to be HTML and then parsed as
    /// it comes; or of the document shown, still arriving (M24.8).
    fn document_body(&mut self, page: PageId, bytes: &[u8]) {
        if self.shown.page.id() == page
            && let Some(parsing) = &mut self.shown.parsing
        {
            parsing.load.push(bytes);
            return;
        }
        let Some(navigation) = &mut self.navigation else {
            return;
        };
        match &mut navigation.incoming {
            Incoming::Receiving {
                id, body, sniffed, ..
            } if *id == page => {
                body.extend_from_slice(bytes);
                if !*sniffed && body.len() >= loader::RESOURCE_HEADER {
                    self.sniff_incoming(false);
                }
            }
            Incoming::Parsing {
                page: incoming,
                parsing,
                ..
            } if incoming.id() == page => {
                parsing.load.push(bytes);
            }
            _ => {}
        }
    }

    /// Whether the navigation under way's response, received so far, or
    /// whole if `ended`, is HTML: then it is parsed from here on as it
    /// arrives, into a document that is shown once it has a body and its
    /// blocking sheets (M24.8). Otherwise it is taken whole when it ends.
    fn sniff_incoming(&mut self, ended: bool) {
        let Some(Navigation {
            incoming:
                Incoming::Receiving {
                    id,
                    head,
                    body,
                    sniffed,
                },
            ..
        }) = &mut self.navigation
        else {
            return;
        };
        let mut response = (**head).clone();
        response.body = std::mem::take(body);
        let Some(streamed) = loader::streams(&response, ended) else {
            *body = response.body;
            *sniffed = true;
            return;
        };
        let id = *id;
        // Its flags, its frame's and its response's (M33.2): a sandboxed
        // document is parsed as with scripts off.
        let sandbox = self
            .navigation
            .as_ref()
            .map_or(sandbox::Sandbox::NONE, |navigation| navigation.sandbox)
            .with(sandbox::Sandbox::from_csp(&net::csp::Csp::from_headers(
                &response.headers,
                response.url(),
            )));
        let scripting = self.scripting && !sandbox.has(sandbox::Sandbox::SCRIPTS);
        let mut load = match streamed {
            loader::Streamed::Html(transport) => html::Load::new(transport, scripting),
            loader::Streamed::Xml(transport) => html::Load::xml(transport),
        };
        load.set_scanning(self.preload_scanner);
        load.push(&response.body);
        if ended {
            load.end();
        }
        response.body = Vec::new();
        let creator = self
            .navigation
            .as_ref()
            .and_then(|navigation| navigation.creator.clone());
        let referrer = self
            .navigation
            .as_ref()
            .map(|navigation| navigation.referrer.clone())
            .unwrap_or_default();
        let mut page = parsed_page(id, &response, &load, creator.as_ref(), sandbox)
            .with_referrer(referrer.clone());
        page = self.panel_page(page);
        // A frame's document's requests are made where it is (M33.2).
        let partition = self.partition_for(page.origin());
        self.network.set_partition(id, partition);
        self.place_local_network(&mut page);
        // The document shown is left: a client no more (M39).
        self.shown.scripts.leave_service_workers();
        let mut scripts = scripts::Scripts::with_limits(self.script_limits);
        scripts.use_lane(&self.lane);
        if page.is_panel() {
            scripts.make_panel();
        }
        // Its realm, made as it parses, is its origin's agent's (G90).
        let (agent, _) = self.agent_for(page.origin());
        scripts.join_agent(agent, self.frame.id, page.origin().serialization());
        scripts.use_router(frames::lock(&self.frame.tree).router());
        // Its id the one its navigation reserved (M39 step 6).
        if let Some(reserved) = self.network.take_reserved(id) {
            scripts.set_service_id(reserved);
        }
        // The new one is a client, its controller decided now (M39): its
        // requests go to its service worker first.
        let client = self.service_worker_client(&page, &scripts);
        self.network.set_service_client(id, client);
        let now = self.now();
        if let Some(navigation) = &mut self.navigation {
            scripts.set_time_origin(navigation.started);
            let timing = scripts.navigation_timing();
            timing.kind = match navigation.handling {
                Handling::Reload => 1,
                Handling::Traverse(_) => 2,
                Handling::Push | Handling::Replace => 0,
            };
            timing.status = response.status;
            timing.protocol = response.protocol;
            timing.response_start = Some(now);
            navigation.incoming = Incoming::Parsing {
                page: Box::new(page),
                document: Box::new(Document::new()),
                parsing: Box::new(loader::Parsing {
                    load,
                    head: response,
                    scripts,
                    creator,
                    sandbox,
                    referrer,
                    hints: loader::preload::Hints::default(),
                    animations: style::animation::Animations::new(),
                }),
            };
        }
        self.wake();
    }

    /// Parses a slice of the navigation under way's document: the sheets
    /// the parser makes are found and fetched as they come, those before
    /// `<body>` blocking, and the document is shown once it may be. A
    /// `<meta>` that changes the encoding starts it again (M24.8).
    fn parse_incoming(&mut self) {
        let media = self.media(self.viewport);
        let window = self.incoming_window_env();
        let scripting = self.scripting;
        let Some(Navigation {
            incoming:
                Incoming::Parsing {
                    page,
                    document,
                    parsing,
                },
            ..
        }) = &mut self.navigation
        else {
            return;
        };
        // What the scanner found ahead of the parser (M38), before the
        // parser waits for its pending parsing-blocking script (M24.3).
        // A realm that dies says so once its document is shown.
        preload_hints(
            &mut self.network,
            page,
            document,
            parsing,
            scripting,
            &media,
        );
        let loader::Parsing {
            load,
            scripts,
            animations,
            ..
        } = &mut **parsing;
        let mut lent = scripts::Lent {
            document,
            frames: None,
            images: None,
            animations: Some(animations),
            styled: None,
            page,
            parser: Some(load),
            network: &mut self.network,
            ready: scripts::ReadyState::Loading,
            window: window.clone(),
        };
        let go_on = scripts.run_ready(&mut lent, false);
        // A `javascript:` URL it ran made the document that replaces it.
        if let Some(html) = scripts.take_javascript_result() {
            let (url, creator) = (page.url().cloned(), page.creator(document));
            // What it wrote is the tab's, as a document's that is left.
            let lines = scripts.take_console();
            let lines = self.frame_lines(lines, url.as_ref());
            self.departed.extend(lines);
            let handling = self
                .navigation
                .as_ref()
                .map_or(Handling::Replace, |n| n.handling);
            if let Some(url) = url {
                self.javascript_document(url, creator, html, handling);
            }
            return;
        }
        if let Some(navigation) = scripts.take_navigation() {
            self.incoming_navigation(navigation);
            return;
        }
        if !go_on {
            return;
        }
        let mut asked = None;
        let before = document.changes().len();
        let progress = parsing.load.parse(document, PARSE_SLICE);
        if scripting && matches!(progress, html::Progress::Parsed(_)) {
            let elements = scripts::parsed_elements(document, changes_since(document, before));
            parsing
                .scripts
                .check_parsed_handlers(page, document, &elements);
        }
        match progress {
            html::Progress::Restarted => {
                // The sheets found so far go, the document fetch stays.
                page.rescan(&Document::new(), &mut self.network, None);
                **page = parsed_page(
                    page.id(),
                    &parsing.head,
                    &parsing.load,
                    parsing.creator.as_ref(),
                    parsing.sandbox,
                )
                .with_referrer(parsing.referrer.clone());
                **document = Document::new();
                parsing.scripts.restart();
                self.wake();
            }
            html::Progress::Parsed(stop) => {
                if let html::Stop::Script { element, line } = stop
                    && self.scripting
                    && !page.sandbox().has(sandbox::Sandbox::SCRIPTS)
                {
                    // The sheets the parser made before the script are
                    // found first: one on its way blocks it, and its
                    // `getComputedStyle` reads them (M25).
                    page.hide_nonces(document);
                    let changes = document.take_changes();
                    if changes
                        .iter()
                        .any(|change| loader::may_touch_sheets(document, change))
                    {
                        page.rescan(document, &mut self.network, Some(&media));
                    }
                    // A media element parsed, or given its `src` (M40).
                    if changes.iter().any(may_touch_images) {
                        let activated = frames::lock(&self.frame.tree).may_start_sound();
                        parsing.scripts.media_changed(
                            &changes,
                            document,
                            page,
                            &mut self.network,
                            activated,
                        );
                    }
                    let loader::Parsing {
                        load,
                        scripts,
                        animations,
                        ..
                    } = &mut **parsing;
                    let mut lent = scripts::Lent {
                        document,
                        frames: None,
                        images: None,
                        animations: Some(animations),
                        styled: None,
                        page,
                        parser: Some(load),
                        network: &mut self.network,
                        ready: scripts::ReadyState::Loading,
                        window: window.clone(),
                    };
                    scripts.prepare(&mut lent, element, line);
                    asked = scripts.take_navigation();
                }
                // A custom element to construct, or the reactions of one
                // inserted (D70).
                if matches!(stop, html::Stop::Construct | html::Stop::Reactions) {
                    let loader::Parsing {
                        load,
                        scripts,
                        animations,
                        ..
                    } = &mut **parsing;
                    let mut lent = scripts::Lent {
                        document,
                        frames: None,
                        images: None,
                        animations: Some(animations),
                        styled: None,
                        page,
                        parser: Some(load),
                        network: &mut self.network,
                        ready: scripts::ReadyState::Loading,
                        window: window.clone(),
                    };
                    scripts.custom_elements(&mut lent, stop);
                }
                page.hide_nonces(document);
                let changes = document.take_changes();
                if changes
                    .iter()
                    .any(|change| loader::may_touch_sheets(document, change))
                {
                    page.rescan(document, &mut self.network, Some(&media));
                    // A `<link rel=preload>` a script made (M38).
                    loader::preload::preload_links(document, page, &mut self.network);
                    // A `<link rel=modulepreload>` parsed (D61).
                    if self.scripting && !page.sandbox().has(sandbox::Sandbox::SCRIPTS) {
                        let loader::Parsing {
                            load,
                            scripts,
                            animations,
                            ..
                        } = &mut **parsing;
                        let mut lent = scripts::Lent {
                            document,
                            frames: None,
                            images: None,
                            animations: Some(animations),
                            styled: None,
                            page,
                            parser: Some(load),
                            network: &mut self.network,
                            ready: scripts::ReadyState::Loading,
                            window: window.clone(),
                        };
                        scripts.preload_modules(&mut lent);
                    }
                }
                if changes.iter().any(may_touch_images) {
                    let activated = frames::lock(&self.frame.tree).may_start_sound();
                    parsing.scripts.media_changed(
                        &changes,
                        document,
                        page,
                        &mut self.network,
                        activated,
                    );
                }
                if matches!(
                    stop,
                    html::Stop::Slice
                        | html::Stop::Script { .. }
                        | html::Stop::Construct
                        | html::Stop::Reactions
                ) {
                    self.wake();
                }
            }
        }
        if let Some(navigation) = asked {
            self.incoming_navigation(navigation);
            return;
        }
        self.commit_if_ready();
    }

    /// Parses a slice of the document shown, still arriving: what the
    /// parser adds is a change like any other, restyled and laid out by
    /// the next frame, its sheets and images fetched (M24.8).
    fn parse_shown(&mut self) {
        let media = self.media(self.viewport);
        let window = self.window_env();
        let scripting = self.scripting;
        let Shown {
            document,
            frames,
            page,
            parsing: Some(parsing),
            scripts: queue,
            images,
            animations,
            styled,
            ..
        } = &mut self.shown
        else {
            return;
        };
        // What the scanner found ahead of the parser (M38); the parser
        // waits for its pending parsing-blocking script (M24.3).
        preload_hints(
            &mut self.network,
            page,
            document,
            parsing,
            scripting,
            &media,
        );
        let mut lent = scripts::Lent {
            document,
            frames: Some(frames),
            images: Some(images),
            animations: Some(animations.get_mut()),
            styled: Some(styled),
            page,
            parser: Some(&mut parsing.load),
            network: &mut self.network,
            ready: scripts::ReadyState::Loading,
            window: window.clone(),
        };
        if !queue.run_ready(&mut lent, false) {
            if let Some(html) = queue.take_javascript_result() {
                self.show_javascript_result(html);
                return;
            }
            self.scripts_ran();
            return;
        }
        let Some(parsing) = &mut self.shown.parsing else {
            return;
        };
        let before = self.shown.document.changes().len();
        let progress = {
            let _parse = phases::enter(phases::Phase::Parse);
            parsing.load.parse(&mut self.shown.document, PARSE_SLICE)
        };
        if self.scripting && matches!(progress, html::Progress::Parsed(_)) {
            let document = &self.shown.document;
            let elements = scripts::parsed_elements(document, changes_since(document, before));
            self.shown
                .scripts
                .check_parsed_handlers(&mut self.shown.page, document, &elements);
        }
        match progress {
            html::Progress::Restarted => {
                // Shown already: the document starts again in place.
                let head = parsing.head.clone();
                let page = parsed_page(
                    self.shown.page.id(),
                    &head,
                    &parsing.load,
                    parsing.creator.as_ref(),
                    parsing.sandbox,
                )
                .with_referrer(parsing.referrer.clone());
                self.shown
                    .page
                    .rescan(&Document::new(), &mut self.network, None);
                let parsing = self.shown.parsing.take();
                let mut shown = Shown::new(Document::new(), page);
                shown.parsing = parsing;
                shown.scripts = std::mem::take(&mut self.shown.scripts);
                shown.scripts.restart();
                let _ = self.show(shown);
                self.wake();
            }
            html::Progress::Parsed(stop) => {
                if matches!(stop, html::Stop::Script { .. }) && self.scripts_run() {
                    // The parser's changes are taken before the script is
                    // prepared: the sheets it made may block it, and its
                    // `getComputedStyle` reads them (M25).
                    self.scripts_ran();
                }
                if let html::Stop::Script { element, line } = stop
                    && self.scripts_run()
                    && let Shown {
                        document,
                        frames,
                        page,
                        parsing: Some(parsing),
                        scripts: queue,
                        images,
                        animations,
                        styled,
                        ..
                    } = &mut self.shown
                {
                    let mut lent = scripts::Lent {
                        document,
                        frames: Some(frames),
                        images: Some(images),
                        animations: Some(animations.get_mut()),
                        styled: Some(styled),
                        page,
                        parser: Some(&mut parsing.load),
                        network: &mut self.network,
                        ready: scripts::ReadyState::Loading,
                        window: window.clone(),
                    };
                    queue.prepare(&mut lent, element, line);
                }
                // A custom element to construct, or the reactions of one
                // inserted (D70).
                if matches!(stop, html::Stop::Construct | html::Stop::Reactions)
                    && let Shown {
                        document,
                        frames,
                        page,
                        parsing: Some(parsing),
                        scripts: queue,
                        images,
                        animations,
                        styled,
                        ..
                    } = &mut self.shown
                {
                    let mut lent = scripts::Lent {
                        document,
                        frames: Some(frames),
                        images: Some(images),
                        animations: Some(animations.get_mut()),
                        styled: Some(styled),
                        page,
                        parser: Some(&mut parsing.load),
                        network: &mut self.network,
                        ready: scripts::ReadyState::Loading,
                        window: window.clone(),
                    };
                    queue.custom_elements(&mut lent, stop);
                }
                self.scripts_ran();
                match stop {
                    html::Stop::Done => {
                        self.shown.parsing = None;
                        self.update_load_state();
                    }
                    html::Stop::Slice
                    | html::Stop::Script { .. }
                    | html::Stop::Construct
                    | html::Stop::Reactions => self.wake(),
                    html::Stop::Input => {}
                }
            }
        }
    }

    /// Runs the shown document's scripts that are ready once its parse
    /// is over: those run as soon as possible, and the deferred ones in
    /// order (M24.3). The load is over once none is left.
    fn run_scripts(&mut self) {
        // An `import()`'s graph (D61) goes on with the load over.
        if self.shown.parsing.is_some()
            || (self.shown.scripts.settled() && !self.shown.scripts.modules_busy())
        {
            return;
        }
        let ready = self.ready_state();
        let window = self.window_env();
        let shown = &mut self.shown;
        let mut lent = scripts::Lent {
            document: &mut shown.document,
            frames: Some(&mut shown.frames),
            images: Some(&mut shown.images),
            animations: Some(shown.animations.get_mut()),
            styled: Some(&mut shown.styled),
            page: &mut shown.page,
            parser: None,
            network: &mut self.network,
            ready,
            window: window.clone(),
        };
        shown.scripts.run_ready(&mut lent, true);
        self.scripts_ran();
        // The XML parser a script blocked goes on once it has run (M35).
        if self.shown.unreached.is_some() && !self.shown.scripts.blocks_parser() {
            self.reach_scripts();
        }
        self.update_load_state();
    }

    /// After the shown document's scripts ran: their changes are taken as
    /// any change is, and a realm that died says so.
    fn scripts_ran(&mut self) {
        // The size the window took from the document its frame is shown
        // in (the frame-size gap): the window's until the next.
        if let Some(size) = self.shown.scripts.owner_viewport.take() {
            self.viewport = size;
            self.first_size.get_or_insert(size);
        }
        // A document `document.open()` opened and its `close()` ended
        // loads again: its lifecycle's events anew, and a frame's element
        // hears `load` (HTML's "the end").
        if self.shown.scripts.take_reloaded() {
            self.shown.lifecycle = Lifecycle::default();
            self.completions += 1;
        }
        // What the parser and the scripts inserted hides its nonces.
        self.shown.page.hide_nonces(&mut self.shown.document);
        // A `<style>` its policies refused hears `error` (M33.1), as a
        // task, after what runs now.
        let now = self.now();
        for node in self.shown.page.take_refused_styles() {
            let task = js::Task::Dispatch {
                target: js::Target::Node(scripts::handle(node)),
                event: js::EventInit::new("Event", "error"),
            };
            self.shown.scripts.post(now, task);
        }
        let changes = self.shown.document.take_changes();
        if !changes.is_empty() {
            self.document_changed(changes);
        }
        // A script's focus reaches interest invokers as the user's does.
        self.interest_changed();
        // A sheet a script changed through the CSSOM (D66).
        if self.shown.page.take_cssom_edited() {
            self.sheets_changed();
        }
        // What the scripts did to the fonts, after the sheets they put
        // in are found: a face a `load()` asks for is a rule's of those.
        let fonts = std::mem::take(&mut self.shown.scripts.font_changes);
        if !fonts.is_empty() {
            self.script_fonts_changed(fonts);
        }
        // The faces of the sheets the scripts put in are made now, for
        // `document.fonts` to see without waiting for a frame.
        if self.shown.recascade || self.shown.web_fonts.is_none() {
            self.update_web_fonts();
        }
        // The faces a canvas's text asked for are fetched (D54).
        self.request_fonts();
        // A script's scroll is at once (CSSOM View's "auto" behavior),
        // or animated over the frames to come when smooth.
        let scrolls = self.shown.scripts.take_scrolls();
        // A script's scroll before the first rendering is one the first
        // frame's `scroll` and `scrollend` tell of: that frame compares
        // with the offsets it scrolled from.
        if !scrolls.is_empty() && self.shown.rendered.is_none() && !self.shown.made {
            self.shown.rendered = Some(self.shown.rendered_now(self.viewport));
        }
        for scroll in scrolls {
            let instant = !scroll.smooth;
            let before = self.scroll_targets(scroll.node);
            match scroll.node {
                None => {
                    if let Some(y) = scroll.y {
                        if instant {
                            self.set_scroll(y);
                        } else {
                            self.scroll_to(y);
                        }
                    }
                    if let Some(x) = scroll.x {
                        self.scroll_to_x(x, instant);
                    }
                }
                Some(node) => {
                    if let Some(y) = scroll.y {
                        if instant {
                            self.set_element_scroll(node, y);
                        } else {
                            self.scroll_element_to(node, y);
                        }
                    }
                    if let Some(x) = scroll.x {
                        self.scroll_element_to_x(node, x, instant);
                    }
                }
            }
            if scroll.relative {
                self.note_relative_scroll(scroll.node, before);
            }
            if !scroll.resnap {
                self.shown.moved.insert(scroll.node);
            }
        }
        // What the scripts' scrolls and reads snapped to (CSS Scroll Snap
        // 1): kept, so that the frames follow the areas they chose.
        let snapped = self.shown.scripts.take_snapped();
        self.shown.snaps.extend(snapped);
        if let Some(notice) = self.shown.scripts.take_notice() {
            self.notice = Some(notice);
        }
        // A drop-down's `showPicker()` (gap batch H): its list shown.
        if let Some(select) = self.shown.scripts.take_picker()
            && self.shown.document.contains(select)
        {
            self.open_popup(select, false);
        }
        // `document.open()` stops a navigation under way (HTML section
        // 8.4.2.1); one its scripts ask for after it goes on.
        if self.shown.scripts.take_stop_navigation() {
            self.cancel_navigation();
        }
        let history = self.shown.scripts.take_history();
        if !history.is_empty() {
            self.apply_history(history);
        }
        if let Some(navigation) = self.shown.scripts.take_navigation() {
            self.script_navigation(navigation);
        }
        if self.shown.scripts.take_just_stopped() {
            self.notice = Some(SCRIPTS_STOPPED.to_owned());
        }
    }

    /// Takes the response to the document fetch of the navigation under
    /// way (docs/design/navigation.md, "What a response becomes"): a
    /// network error shows an error page; a document is parsed and its
    /// stylesheets fetched; an error status with nothing in it, or a type
    /// this version cannot show, shows the browser's page saying so; a
    /// download or a 204 or 205 ends the navigation with the page shown
    /// as it was.
    fn document_arrived(&mut self, page: PageId, result: Result<net::Response, LoadError>) {
        // A document parsed as it arrives ends with what came, even if the
        // fetch failed after it began (M24.8).
        if self.shown.page.id() == page
            && let Some(parsing) = &mut self.shown.parsing
        {
            parsing.load.end();
            self.wake();
            return;
        }
        if let Some(Navigation {
            incoming:
                Incoming::Parsing {
                    page: incoming,
                    parsing,
                    ..
                },
            ..
        }) = &mut self.navigation
            && incoming.id() == page
        {
            parsing.load.end();
            self.wake();
            return;
        }
        // A frame's response that came whole, refused to be framed (M33.2).
        if let Ok(response) = &result
            && matches!(
                &self.navigation,
                Some(Navigation { incoming: Incoming::Fetching(id), .. }) if *id == page
            )
            && self.refuse_framing(page, response)
        {
            return;
        }
        if result.is_ok() {
            self.sniff_incoming(true);
            if matches!(
                &self.navigation,
                Some(Navigation { incoming: Incoming::Parsing { page: incoming, .. }, .. })
                    if incoming.id() == page
            ) {
                return;
            }
        }
        let Some(navigation) = self.navigation.take() else {
            return;
        };
        // A streamed response is its head as it came, with the body that
        // arrived after it in pieces.
        let result = match (result, &navigation.incoming) {
            (Ok(_), Incoming::Receiving { head, body, .. }) => {
                let mut response = (**head).clone();
                response.body = body.clone();
                Ok(response)
            }
            (result, _) => result,
        };
        if !matches!(
            navigation.incoming,
            Incoming::Fetching(id) | Incoming::Receiving { id, .. } if id == page
        ) {
            self.navigation = Some(navigation);
            return;
        }
        let Navigation {
            url,
            handling,
            started,
            creator,
            sandbox,
            referrer,
            ..
        } = navigation;
        let response = match result {
            Ok(response) => response,
            // Handed to the renderer of its site (M34.1): the page shown
            // here stays, as for a 204.
            Err(LoadError::Network(NetworkError::Moved)) => {
                self.handed_over = true;
                self.settle_load_state();
                return;
            }
            Err(error) => {
                let shown = self.made(pages::error(&url, &error), Some(error));
                self.commit(shown, Some(url), handling);
                return;
            }
        };
        let at = response.url().clone();
        let outcome = {
            let _parse = phases::enter(phases::Phase::Parse);
            loader::outcome(&response)
        };
        match outcome {
            loader::Outcome::Document(parsed) => {
                let address_space = response.address_space.unwrap_or(net::AddressSpace::Public);
                // Every kind of document has its response's policies
                // (M33.1), but one that inherits its creator's.
                let csp = net::csp::Csp::from_headers(&response.headers, &at);
                let mut incoming =
                    Page::fetched(page, at, parsed.encoding, parsed.undecodable, address_space)
                        .with_language(parsed.language)
                        .with_content_type(parsed.content_type)
                        .with_csp(csp)
                        .with_referrer_policy(net::ReferrerPolicy::from_headers(&response.headers))
                        .with_referrer(referrer.clone());
                if let Some(creator) = &creator {
                    incoming = incoming.inheriting(creator);
                }
                let csp = net::csp::Csp::from_headers(&response.headers, response.url());
                incoming = incoming.with_sandbox(sandbox.with(sandbox::Sandbox::from_csp(&csp)));
                incoming = self.panel_page(incoming);
                let partition = self.partition_for(incoming.origin());
                self.network.set_partition(page, partition);
                self.place_local_network(&mut incoming);
                let media = self.media(self.viewport);
                incoming.begin(&parsed.document, &mut self.network, &media);
                self.navigation = Some(Navigation {
                    url,
                    incoming: Incoming::Waiting {
                        page: Box::new(incoming),
                        document: Box::new(parsed.document),
                    },
                    handling,
                    started,
                    creator,
                    sandbox,
                    referrer,
                });
                self.commit_if_ready();
            }
            loader::Outcome::Status => {
                let document = pages::status(&at, response.status, &response.status_message);
                let shown = self.made(document, None);
                self.commit(shown, Some(at), handling);
            }
            loader::Outcome::Unshowable(essence) => {
                let shown = self.made(pages::unshowable(&at, &essence), None);
                self.commit(shown, Some(at), handling);
            }
            // A sandboxed frame starts none (M33.2).
            loader::Outcome::Download(_) if sandbox.has(sandbox::Sandbox::DOWNLOADS) => {
                self.shown.scripts.say(
                    js::ConsoleLevel::Error,
                    "Download is disallowed. The frame initiating or instantiating the download \
                     is sandboxed, but the flag 'allow-downloads' is not set."
                        .to_owned(),
                );
                self.settle_load_state();
            }
            // In a renderer, the browser saved it from its response (M37).
            loader::Outcome::Download(_) if self.link.is_some() => self.settle_load_state(),
            loader::Outcome::Download(essence) => {
                self.save(&at, &response, &essence);
                self.settle_load_state();
            }
            loader::Outcome::Nothing => self.settle_load_state(),
        }
    }

    /// Shows the incoming document once its blocking stylesheets have
    /// arrived or failed.
    fn commit_if_ready(&mut self) {
        // A document being parsed is shown once it is no longer
        // render-blocked (HTML section 3.1.6): it has a body, or is parsed
        // whole, and its blocking sheets have come.
        let parsed_ready = matches!(
            &self.navigation,
            Some(Navigation { incoming: Incoming::Parsing { page, document, parsing }, .. })
                if page.blocking_settled() && (has_body(document) || parsing.load.is_done())
        );
        if parsed_ready {
            let Some(Navigation {
                incoming:
                    Incoming::Parsing {
                        page,
                        document,
                        parsing,
                    },
                handling,
                ..
            }) = self.navigation.take()
            else {
                unreachable!("checked above");
            };
            // Its entry is at the URL it came from, before its scripts
            // pushed states.
            let url = parsing.scripts.history_base().or(page.url()).cloned();
            let mut parsing = parsing;
            let mut shown = Shown::new(*document, *page);
            shown.scripts = std::mem::take(&mut parsing.scripts);
            *shown.animations.get_mut() = std::mem::take(&mut parsing.animations);
            shown.parsing = Some(parsing);
            self.commit(shown, url, handling);
            return;
        }
        let ready = matches!(
            &self.navigation,
            Some(Navigation { incoming: Incoming::Waiting { page, .. }, .. })
                if page.blocking_settled()
        );
        if !ready {
            return;
        }
        let Some(Navigation {
            incoming: Incoming::Waiting { page, document },
            handling,
            ..
        }) = self.navigation.take()
        else {
            unreachable!("checked above");
        };
        let url = page.url().cloned();
        let mut shown = Shown::new(*document, *page);
        // An SVG document's scripts (M32), which no HTML parser met: the
        // XML parser meets them in tree order once it is shown, and its
        // parse is not over until it has.
        if self.scripting
            && !shown.page.sandbox().has(sandbox::Sandbox::SCRIPTS)
            && shown.page.content_type() == Some("image/svg+xml")
        {
            let document = &shown.document;
            shown.unreached = Some(
                document
                    .subtree(document.root())
                    .filter(|&node| scripts::is_script(document, node))
                    .collect(),
            );
        }
        self.commit(shown, url, handling);
        if self.shown.unreached.is_some() {
            self.reach_scripts();
            self.run_scripts();
            self.update_load_state();
        }
    }

    /// Prepares the scripts the XML parser has yet to reach, in tree
    /// order, as it meets them (M32: an SVG document's, parsed whole):
    /// an inline one runs at once, and at one that is then the pending
    /// parsing-blocking script, one to fetch, the parser blocks until it
    /// has come and run (M35), as XML's parser does. One a script before
    /// it took out of the document is not met. With none left and none
    /// blocking, the parse is over.
    fn reach_scripts(&mut self) {
        let window = self.window_env();
        let ready = self.ready_state();
        while !self.shown.scripts.blocks_parser() {
            let Some(element) = self.shown.unreached.as_mut().and_then(VecDeque::pop_front) else {
                self.shown.unreached = None;
                return;
            };
            if !connected(&self.shown.document, element) {
                continue;
            }
            let shown = &mut self.shown;
            let mut lent = scripts::Lent {
                document: &mut shown.document,
                frames: Some(&mut shown.frames),
                images: Some(&mut shown.images),
                animations: Some(shown.animations.get_mut()),
                styled: Some(&mut shown.styled),
                page: &mut shown.page,
                parser: None,
                network: &mut self.network,
                ready,
                window: window.clone(),
            };
            shown.scripts.prepare(&mut lent, element, 1);
            self.scripts_ran();
        }
    }

    /// Shows a navigation's document, `shown`, at `url`, and puts it in
    /// the session history as `handling` says: in a new entry pushed or
    /// put in the current one's place, the document left kept or
    /// dropped; or in the entry reloaded or traversed to, at its saved
    /// scroll position.
    fn commit(&mut self, mut shown: Shown, url: Option<Url>, handling: Handling) {
        // Its realm is made in its origin's agent (G90), when it runs a
        // script: a document that runs none has no realm, and the frames
        // and parent of its origin do not reach it until one is made as
        // it is reached (phase 3). Made for each such document at once,
        // a page of many frames paid a realm's making for each.
        if shown.scripts.agent().is_none() {
            let (agent, _) = self.agent_for(shown.page.origin());
            let origin = shown.page.origin().serialization();
            shown.scripts.join_agent(agent, self.frame.id, origin);
        }
        // The document it replaces is no more its frame's; one back from
        // the history is again (G90).
        self.shown.scripts.leave_frame();
        shown.scripts.return_to_frame();
        self.commit_shown(shown, url, handling);
    }

    /// The agent of `origin`'s documents in this renderer, made if there
    /// is none, and whether there was one (G90).
    fn agent_for(&mut self, origin: &net::Origin) -> (js::Agent<scripts::DocumentHost>, bool) {
        let key = format!("{origin:?}");
        let kept = self
            .agents
            .borrow()
            .get(&key)
            .and_then(js::WeakAgent::upgrade);
        if let Some(agent) = kept {
            return (agent, true);
        }
        let agent = js::engine()
            .agent::<scripts::DocumentHost>(self.script_limits, None)
            .expect("an agent's runtime");
        self.agents.borrow_mut().insert(key, agent.downgrade());
        (agent, false)
    }

    fn commit_shown(&mut self, shown: Shown, url: Option<Url>, handling: Handling) {
        // The inspector's nodes were the old document's (M36).
        self.selected = None;
        self.highlighted = None;
        self.picking = false;
        self.dom_told = None;
        self.history.current_mut().scroll = self.shown.scroll_target;
        let left_state = self.history.current().state;
        // A new document at a URL with a fragment is scrolled to it.
        let mut goal = url
            .as_ref()
            .and_then(Url::fragment)
            .map(|fragment| ScrollGoal::Fragment(fragment.to_owned()));
        let posted = std::mem::take(&mut self.posting);
        match handling {
            Handling::Push => {
                let state = self.history.new_state();
                self.history.push(url, state);
                self.history.current_mut().posted = posted;
            }
            Handling::Replace => {
                let state = self.history.new_state();
                self.history.replace(url, state);
                self.history.current_mut().posted = posted;
            }
            // A manual scroll restoration mode leaves the new document's
            // position its own.
            Handling::Reload => {
                let entry = self.history.current_mut();
                entry.url = url;
                entry.posted |= posted;
                if !entry.manual {
                    goal = Some(ScrollGoal::Offset(entry.scroll));
                }
            }
            Handling::Traverse(index) => {
                self.history.go_to(index);
                let entry = self.history.entry_mut(index);
                entry.url = url;
                entry.posted |= posted;
                if !entry.manual {
                    goal = Some(ScrollGoal::Offset(entry.scroll));
                }
            }
        }
        let left = self.show(shown);
        self.sync_csp();
        if !self.shown.made
            && let Some(request) = self.shown.page.icon_request(&self.shown.document)
        {
            self.network
                .fetch(self.shown.page.id(), Target::Icon, request);
        }
        self.request_images();
        self.update_frames();
        if handling == Handling::Reload {
            // The entry's state has the new document; the old one is
            // gone, not kept.
            let mut left = left;
            self.unload(&mut left, false);
            // A frame's window held finds the reloaded document through
            // the global the old one left (G90 phase 3).
            if self.frame.is_frame() {
                left.scripts.navigated(false);
            }
            self.network.cancel(left.page.id(), None);
        } else {
            self.leave(left, left_state);
        }
        self.goal = goal;
        // What its scripts did to the session history while it was on its
        // way, now that it has its entry.
        let history = self.shown.scripts.take_history();
        if !history.is_empty() {
            self.apply_history(history);
        }
        self.settle_load_state();
    }

    /// The load is done once its document is shown and parsed, every
    /// stylesheet and image it asked for has arrived or failed, and its
    /// deferred and async scripts have run, as the load event waits.
    fn update_load_state(&mut self) {
        if self.load_state == LoadState::Loading
            && self.navigation.is_none()
            && self.shown.parsing.is_none()
            && self.shown.unreached.is_none()
            && self.shown.scripts.settled()
            && self.shown.page.settled()
            && self.shown.images.settled()
            && self.frames_settled()
        {
            // The images the styles name are waited for too (M23.3): the
            // styles are computed now, if no frame has, to find them.
            self.cached_styles();
            if self.shown.images.settled() {
                self.load_state = LoadState::Loaded;
                self.completed = Some(self.shown.page.id());
            }
        }
        self.update_target();
        self.lifecycle();
    }

    /// The load state as the document shown and the navigation under way
    /// make it, after a document is shown or a load stopped: failed while
    /// an error page is shown.
    fn settle_load_state(&mut self) {
        self.load_state = if self.navigation.is_some()
            || self.shown.parsing.is_some()
            || self.shown.unreached.is_some()
            || !self.shown.page.settled()
            || !self.shown.images.settled()
            || !self.frames_settled()
        {
            LoadState::Loading
        } else if let Some(failure) = &self.shown.failure {
            self.completed = Some(self.shown.page.id());
            LoadState::Failed(failure.clone())
        } else {
            // Loaded once the images its styles name are in (M23.3).
            self.load_state = LoadState::Loading;
            self.update_load_state();
            return;
        };
    }

    /// Takes the stylesheets that apply as they now stand: when they
    /// differ from those the cascade has, the next frame cascades the
    /// whole document.
    pub(crate) fn sheets_changed(&mut self) {
        if !same_sheets(
            &self.shown.page,
            &self.shown.document,
            &self.shown.stylesheets,
        ) {
            self.shown.stylesheets = stylesheets_of(
                &self.shown.page,
                &self.shown.document,
                &self.shown.stylesheets,
            );
            self.shown.set_recascade();
            self.shown.pending.clear();
            self.shown.layout = None;
            self.changed = true;
        }
    }

    /// Where the latest navigation stands: failed while the error page
    /// it ended in is shown. A document given to the engine, and the
    /// initial `about:blank`, are loaded.
    pub fn load_state(&self) -> &LoadState {
        &self.load_state
    }

    /// The current entry's URL: the URL of the document shown, which a
    /// fragment navigation changes; none for a document given to the
    /// engine.
    pub fn url(&self) -> Option<&Url> {
        self.history.current().url.as_ref()
    }

    /// The name of the encoding the document shown is in, when the
    /// engine cannot decode it yet: a legacy CJK encoding, until a page
    /// needs one or M42 brings them (docs/design/net.md). Its bytes were
    /// decoded as UTF-8, which keeps its ASCII and shows the rest as
    /// U+FFFD; the shell says so.
    pub fn undecodable_encoding(&self) -> Option<&'static str> {
        self.shown
            .page
            .undecodable()
            .map(|encoding| encoding.name())
    }

    /// Calls `waker`, from a fetch's thread, whenever a fetch finishes:
    /// the shell's way to be woken to call [`Engine::poll_network`].
    pub fn set_waker(&mut self, waker: impl Fn() + Send + Sync + 'static) {
        let waker: loader::Waker = std::sync::Arc::new(waker);
        self.downloads.set_waker(waker.clone());
        self.use_waker(waker.clone());
        self.for_each_frame(&mut |frame| frame.use_waker(waker.clone()));
    }

    /// Wakes the caller with `waker` from now on: [`Engine::set_waker`]'s,
    /// a frame's its parent's (M33.2).
    fn use_waker(&mut self, waker: loader::Waker) {
        self.network.set_waker(waker.clone());
        self.decoder.set_waker(waker.clone());
        let listener = self.listener;
        self.storage().set_waker(listener, waker.clone());
        self.waker = Some(waker);
    }

    /// Wakes the caller to poll again: a parse has more to do, and the
    /// window draws between its slices.
    fn wake(&self) {
        if let Some(waker) = &self.waker {
            waker();
        }
    }

    /// Fetches from now on with `client`, in place of the one the
    /// engine makes at its first fetch, `Client::default()`: a test's
    /// client trusts its server's root, say. Fetches in flight finish
    /// with the client they began with.
    /// Makes this the engine of a renderer's frame the browser numbers
    /// `key` (M34): its fetches, cookies and storage the browser's, asked
    /// for by that number; its frames numbered by the browser too; what
    /// its tree posts to frames of other renderers sent through `link`.
    pub(crate) fn set_link(&mut self, link: Arc<renderer::link::Link>, key: u32) {
        use renderer::link::{RemoteAreas, RemoteCookies, RemoteFetcher};
        let fetcher = Arc::new(RemoteFetcher::new(link.clone(), key));
        self.set_remote_network(
            fetcher.clone(),
            Arc::new(RemoteCookies::new(link.clone(), key)),
        );
        self.set_remote_storage(Arc::new(RemoteAreas::new(link.clone(), key)));
        self.frame.key = key;
        let forwarding = link.clone();
        {
            let mut tree = frames::lock(&self.frame.tree);
            tree.set_key(self.frame.id, key);
            tree.set_forward(Arc::new(move |from, to, task| {
                let _ = forwarding.send(&ipc::ToBrowser::PostFrame {
                    from,
                    to,
                    task: ipc::WireTask::from_task(task),
                });
            }));
        }
        self.fetcher = Some(fetcher);
        self.link = Some(link);
    }

    /// The next fetch of a document of `url` takes the response the
    /// browser holds as `handover` (M34.1).
    pub(crate) fn hand_over(&mut self, url: &Url, handover: u64) {
        if let Some(fetcher) = &self.fetcher {
            fetcher.hand_over(url.clone(), handover);
        }
    }

    /// Reaches its Web Storage areas through the browser (M34.1): the
    /// engine of a renderer, whose storage is the browser's.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn set_remote_storage(&mut self, areas: Arc<dyn storage::Areas>) {
        self.areas = Some(areas.clone());
        self.for_each_frame(&mut |frame| frame.areas = Some(areas.clone()));
    }

    /// Asks its documents' dialogs of `asker` (gap batch A, D43).
    pub(crate) fn set_asker(&mut self, asker: Arc<dyn prompts::Asker>) {
        self.asker = Some(asker.clone());
        self.for_each_frame(&mut |frame| frame.asker = Some(asker.clone()));
    }

    /// Fetches, and reaches `document.cookie`, through the browser (M34.1):
    /// the engine of a renderer, whose network is the browser's.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn set_remote_network(
        &mut self,
        fetcher: Arc<dyn loader::Fetcher>,
        cookies: Arc<dyn loader::Cookies>,
    ) {
        self.network.set_remote(fetcher, cookies);
        let client = self.network.client();
        self.for_each_frame(&mut |frame| frame.network.share_client(client.clone()));
    }

    /// Fetches from now on with `client`, its transport its own (its
    /// resolver rules, trust and timeouts) though the engine joined a
    /// context: a test's network.
    pub fn set_network(&mut self, client: Client) {
        self.network.set_own_client(client);
        let client = self.network.client();
        self.for_each_frame(&mut |frame| frame.network.share_client(client.clone()));
    }

    /// Whether the document shown has a worker that has not ended (M31):
    /// a runner on a hand's clock waits for what it sends, which comes in
    /// real time.
    pub fn has_workers(&self) -> bool {
        self.shown.scripts.has_workers() || self.frames_busy(Engine::has_workers)
    }

    /// Whether the document shown has an audio context rendering: a
    /// runner on a hand's clock lets real time pass with its own, as an
    /// `AudioContext` renders at the output's clock and an offline one
    /// on a thread of its own, and waits for what it tells.
    pub fn renders_sound(&self) -> bool {
        self.shown.scripts.renders_sound() || self.frames_busy(Engine::renders_sound)
    }

    /// Whether a media element of the document shown plays: its time
    /// runs at the output's clock, in real time, whatever a runner on a
    /// hand's clock does with the page's (2026-11-20, CI 44740188267).
    pub fn plays_media(&self) -> bool {
        self.shown.scripts.media_playing() || self.frames_busy(Engine::plays_media)
    }

    /// Whether a fetch is in flight (M27): a runner on a hand's clock
    /// waits for the network before it moves the clock on. A WebSocket's
    /// handshake and an EventSource's connection count until answered
    /// (G74: a CSP test's own timeout ran out first under load). A media
    /// element's load counts until its resource is read or fails, its
    /// fetch and pipeline being apart from the network (2026-11-20: WPT
    /// on a slow runner moved the clock past one still coming).
    pub fn fetching(&self) -> bool {
        self.network.in_flight() > 0
            || self.shown.scripts.media_loading()
            || self.shown.scripts.connecting()
            || self.frames_busy(Engine::fetching)
    }

    /// The current document.
    pub fn document(&self) -> &Document {
        &self.shown.document
    }

    /// Lends the document to `f` to change through its mutation API,
    /// and returns what `f` returns (M13.5). The engine then reads the
    /// document's journal. When a change could touch a stylesheet — a
    /// `<link>` or `<style>` inserted, removed or changed, or a
    /// `<style>`'s text — the document's sheets are found again: an
    /// element's sheet is kept while what made it is unchanged, made
    /// again or fetched again otherwise, and dropped with the element.
    /// If the sheets that apply changed, the next frame cascades the
    /// whole document and lays it out afresh; otherwise the next frame
    /// restyles the elements the changes reach (M13.1) and lays out the
    /// boxes the changes and those restyles reach (M13.2), or keeps the
    /// layout when they reach nothing layout reads, a change of a
    /// transform or an opacity alone written into it (M22.4). The
    /// scroll offsets of freed elements are dropped, and
    /// [`Engine::needs_frame`] says a frame is wanted; the document's
    /// own scroll offset stays, clamped to the new layout by the next
    /// frame. When it records none — a value set to the one already
    /// there, say — nothing is redone.
    pub fn mutate<R>(&mut self, f: impl FnOnce(&mut Document) -> R) -> R {
        let result = f(&mut self.shown.document);
        let changes = self.shown.document.take_changes();
        if !changes.is_empty() {
            self.document_changed(changes);
        }
        result
    }

    /// What `changes` to the document invalidate: the cascade, whole
    /// when the stylesheets changed and by restyle otherwise, the
    /// layout, and the scroll offsets of freed elements.
    fn document_changed(&mut self, changes: Vec<Change>) {
        // The changes are accounted for first, before anything here runs
        // a script (a module preloaded, a load event): in `pending`, for
        // the next frame and a run's flush to restyle by, or a whole
        // cascade to come. A sheet they change clears them below.
        if self.shown.styled.is_some()
            && !self.shown.recascade
            && self.shown.pending.first() != Some(&Change::Everything)
        {
            // Past the journal's own bound, the changes count as all.
            if self.shown.pending.len() + changes.len() > dom::MAX_JOURNAL {
                self.shown.pending = vec![Change::Everything];
            } else {
                self.shown.pending.extend(changes.iter().cloned());
            }
        }
        self.shown.pending_drains += 1;
        // An element taken out of the document, put back or not, loses
        // its animations (M22.2): one put back starts them again, as in
        // the reference browser.
        let animations = self.shown.animations.get_mut();
        if !animations.is_empty() {
            let document = &self.shown.document;
            // A node moved (`moveBefore`) keeps them.
            let moved = moved_nodes(&changes);
            let taken_out: HashSet<NodeId> = changes
                .iter()
                .filter_map(|change| match change {
                    Change::Removed { child, .. } if !moved.contains(child) => Some(*child),
                    _ => None,
                })
                .flat_map(|child| document.subtree(child))
                .collect();
            animations.retain(|node| document.contains(node) && !taken_out.contains(&node));
        }
        let mut sheets = None;
        if changes
            .iter()
            .any(|change| loader::may_touch_sheets(&self.shown.document, change))
        {
            self.shown
                .page
                .rescan(&self.shown.document, &mut self.network, None);
            // A `<link rel=preload>` put in or changed (M38), one a
            // script made while the page was parsed too.
            if !self.shown.made {
                loader::preload::preload_links(
                    &self.shown.document,
                    &mut self.shown.page,
                    &mut self.network,
                );
            }
            // A `<link rel=modulepreload>` (D61), fetched into the
            // module map of the document's realm.
            if self.scripts_run() {
                let ready = self.ready_state();
                let window = self.window_env();
                let shown = &mut self.shown;
                let mut lent = scripts::Lent {
                    document: &mut shown.document,
                    frames: Some(&mut shown.frames),
                    images: Some(&mut shown.images),
                    animations: Some(shown.animations.get_mut()),
                    styled: Some(&mut shown.styled),
                    page: &mut shown.page,
                    parser: shown.parsing.as_mut().map(|parsing| &mut parsing.load),
                    network: &mut self.network,
                    ready,
                    window,
                };
                shown.scripts.preload_modules(&mut lent);
            }
            self.update_load_state();
            sheets = (!same_sheets(
                &self.shown.page,
                &self.shown.document,
                &self.shown.stylesheets,
            ))
            .then_some(());
        }
        if changes.iter().any(may_touch_images) {
            self.request_images();
        }
        // A media element's `src`, its `<source>` children, or the element
        // in or out (M40).
        if changes.iter().any(may_touch_images) && !self.shown.made {
            let activated = frames::lock(&self.frame.tree).may_start_sound();
            let shown = &mut self.shown;
            shown.scripts.media_changed(
                &changes,
                &shown.document,
                &mut shown.page,
                &mut self.network,
                activated,
            );
        }
        // A frame whose `iframe` went out and was freed with its subtree
        // before this heard of it (nothing of the scripts held it) is
        // dropped all the same: its node is gone, so the changes below
        // no longer name an `iframe`, and it ran on, timers and realm
        // and all (2026-11-19). The frames, not the document, are walked.
        if changes
            .iter()
            .any(|change| matches!(change, Change::Removed { .. }))
        {
            let gone: Vec<NodeId> = self
                .shown
                .frames
                .keys()
                .copied()
                .filter(|&node| !self.shown.document.is_connected(node))
                .collect();
            for node in gone {
                self.drop_frame(node);
            }
        }
        // An `iframe` in, out or navigated (M33.2): one taken out loses
        // its frame, put back or not.
        if changes
            .iter()
            .any(|change| frames::may_touch_frames(&self.shown.document, change))
        {
            for node in frames::removed_frames(&self.shown.document, &changes) {
                self.drop_frame(node);
            }
            // A `src` or `srcdoc` set navigates its frame, to the same
            // source too (HTML's "process the iframe attributes").
            for change in &changes {
                if let Change::AttributeChanged { element, name, .. } = change
                    && (name == "src" || name == "srcdoc")
                    && let Some(frame) = self.shown.frames.get_mut(element)
                {
                    frame.source_set = true;
                }
            }
            self.update_frames();
        }
        // A change layout reads whatever the styles drops the layout now,
        // between frames, as every change did before M22: only the others
        // wait for the restyle to say what they reach (M22.4). One within
        // an outer `<svg>` its drawing shows (M32).
        let document = &self.shown.document;
        let read = changes
            .iter()
            .any(|change| read_by_layout(change) && !change_in_svg(document, change));
        if sheets.is_some() || read {
            self.shown.layout = None;
        }
        if sheets.is_some() {
            self.shown.stylesheets = stylesheets_of(
                &self.shown.page,
                &self.shown.document,
                &self.shown.stylesheets,
            );
            self.shown.set_recascade();
            self.shown.pending.clear();
        }
        let document = &self.shown.document;
        self.shown
            .element_scroll
            .retain(|node, _| document.contains(*node));
        self.changed = true;
    }

    /// Whether a frame is wanted: the document was replaced or changed,
    /// or a scroll offset set, since the last frame, or a scroll offset,
    /// the document's or a scroll container's, is on its way to its
    /// target, or an animation plays in its active phase or waits for a
    /// frame to start it (M22.3), or, with scripts on, an animation
    /// frame callback or an animation event waits for the next frame's
    /// rendering steps (M26), or a pan's scroll waits for its
    /// `scrollend`. A new viewport size is the caller's to know: the
    /// frame takes it.
    pub fn needs_frame(&self) -> bool {
        self.frame_wanted_by() != 0
    }

    /// What wants a frame, a bit each of [`FRAME_CAUSES`]: none, no frame.
    fn frame_wanted_by(&self) -> u32 {
        let scripted = self.scripts_run() && !self.hidden;
        [
            self.changed,
            self.shown.scripts.canvases_changed(),
            self.shown.scripts.media_wants_frame(),
            self.animating(),
            self.scroll_events_due(),
            self.shown.animations.borrow().needs_frame(),
            scripted && self.shown.scripts.wants_frame(),
            scripted && !self.pending_events.is_empty(),
            self.frames_need_frame(),
            self.focus_fixup_due(),
            !self.shown.unended.is_empty(),
        ]
        .iter()
        .enumerate()
        .filter(|(_, wanted)| **wanted)
        .fold(0, |bits, (at, _)| bits | 1 << at)
    }

    /// Whether the element focused can no longer take the focus by the
    /// last frame's styles, which the next frame's focus fixup makes it
    /// lose: a host made `display: none` by its `:focus`, which the focus
    /// in its shadow tree gives it, styled so only in the frame after.
    fn focus_fixup_due(&self) -> bool {
        let (Some(focused), Some(styled)) = (self.shown.document.focused(), &self.shown.styled)
        else {
            return false;
        };
        if focus::focusable(&self.shown.document, Some(&styled.styles), focused) {
            return false;
        }
        // A scroller that can scroll, by the last frame's layout, keeps it.
        let laid = self
            .shown
            .layout
            .as_ref()
            .map(|cached| focus::Laid::of(&cached.layout));
        !focus::focusable_in(
            &self.shown.document,
            Some(&styled.styles),
            laid.as_ref(),
            focused,
        )
    }

    /// When a frame is next wanted, on the clock [`Engine::frame_at`] is
    /// given, when none is now (M22.3): the end of the soonest delay of a
    /// playing animation, which shows nothing new before then, or the
    /// next frame of an animated image in view (M23.1), so that a caller
    /// waits for it rather than drawing frames. `None` when a
    /// frame is wanted now, when none will be without a change, or when
    /// no frame was drawn for a time.
    pub fn next_frame_at(&self) -> Option<Duration> {
        if self.needs_frame() {
            return None;
        }
        let frames = self.frames_next_frame_at();
        let own = self.timeline_origin().and_then(|origin| {
            // An animated image's next frame too (M23.1).
            let animation = self.shown.animations.borrow().next_change();
            let at = match (animation, self.shown.next_image_frame) {
                (Some(a), Some(b)) => a.min(b),
                (a, b) => a.or(b)?,
            };
            Some(origin + Duration::try_from_secs_f64(at).unwrap_or(Duration::MAX))
        });
        // The frames' too (M33.2).
        [own, frames].into_iter().flatten().min()
    }

    /// The time on the engine's clock at which the shown document's
    /// timeline is at zero: its time origin when its scripts run, so that
    /// `document.timeline.currentTime` is the frame callbacks' time (Web
    /// Animations 1 section 4.2.1, D75), else its first frame's; `None`
    /// before that frame. What the frames sample at and what
    /// [`Engine::next_frame_at`] waits by, alike: a delay a document
    /// whose scripts run waits out wakes its frame too.
    fn timeline_origin(&self) -> Option<Duration> {
        match self.shown.scripts.origin() {
            Some(origin) if self.scripts_run() => Some(origin.at),
            _ => self.shown.timeline_origin,
        }
    }

    /// Finishes every transition running, as a script's `finish()` of
    /// each would (Web Animations 1 §4.4.13): the next frame ends it, its
    /// element showing the value it was going to, and a frame is wanted.
    /// The differential check does so before it compares the engine with
    /// a fresh one, which runs none (M22).
    pub fn finish_transitions(&mut self) {
        if self.shown.animations.get_mut().finish_transitions() {
            self.changed = true;
        }
    }

    /// Whether an offset moved since the last frame's rendering steps,
    /// whose `scroll` and `scrollend` the next frame's fire: the last
    /// step of a smooth scroll is drawn in the frame that takes it.
    fn scroll_events_due(&self) -> bool {
        if !self.scripts_run() || self.hidden {
            return false;
        }
        let Some(last) = self.shown.rendered.as_ref() else {
            return false;
        };
        last.scroll_y != self.shown.scroll_y
            || last.scroll_x != self.shown.scroll_x
            || self.shown.element_scroll.iter().any(|(node, scroll)| {
                last.element_scroll.get(node).copied().unwrap_or_default() != (scroll.y, scroll.x)
            })
    }

    /// Whether a scroll offset is on its way to its target.
    fn animating(&self) -> bool {
        self.shown.scroll_y != self.shown.scroll_target
            || self.shown.scroll_x != self.shown.scroll_target_x
            || self
                .shown
                .element_scroll
                .values()
                .any(|s| s.y != s.target || s.x != s.target_x)
    }

    /// The animation and transition events of the last frame (M22.2):
    /// those its animation frame queued, at each change of phase of an
    /// animation or a transition (Animations 2 §5.1, Transitions 2 §5.1),
    /// and those of the animations and transitions cancelled since the
    /// frame before, in the order they were queued. Nothing dispatches
    /// them yet (M26.1).
    pub fn animation_events(&self) -> &[AnimationEvent] {
        &self.events
    }

    /// The CSS animations and transitions the document shown runs, with
    /// their targets, phases and times: for the tests.
    pub fn animations(&self) -> Vec<RunningAnimation> {
        self.shown.animations.borrow().running()
    }

    /// The document's stylesheets that apply, in cascade order: those
    /// of its `<link>` and `<style>` elements in tree order, the rules of
    /// the sheets each imports in place of its `@import` rules, and each
    /// inside the `@media`, `@supports` and `@layer` blocks its element's
    /// `media` and its imports' conditions make (M20).
    pub fn stylesheets(&self) -> &[css::Stylesheet] {
        self.shown.stylesheets.sheets()
    }

    /// The document's elements' computed styles, by node, as the frames
    /// use them: the cascade of its stylesheets over the built-in UA
    /// stylesheet (see `style::cascade_document`) against the last
    /// frame's viewport and the engine's fonts, computed if the cached
    /// one is stale.
    pub fn styles(&mut self) -> &Styles {
        self.cached_styles()
    }

    /// The medium the document is shown on (M20): a screen of the size
    /// of `viewport`, a CSS pixel to a pixel, with the user's
    /// preferences.
    fn media(&self, viewport: (u32, u32)) -> Media {
        Media {
            media_type: self.media_type,
            preferences: self.preferences,
            // A sandbox that stops the document's scripts turns scripting
            // off for it (HTML section 8.1.3.4, M33.2).
            scripting: self.scripts_run(),
            resolution: self.scale,
            ..Media::screen(viewport.0 as f32, viewport.1 as f32)
        }
    }

    /// The display's scale (M32.4): how many device pixels a CSS pixel
    /// takes, the window's scale factor. A frame's size is in device
    /// pixels; the viewport, layout and every position the engine takes
    /// or gives are in CSS pixels. The page is drawn under the scale, its
    /// images and SVG drawn at the pixels they land on; the `resolution`
    /// media feature and `devicePixelRatio` say it. A value not finite
    /// or not above 0 changes nothing; one is kept within [1/4, 8].
    pub fn set_scale_factor(&mut self, scale: f32) {
        if scale.is_finite() && scale > 0.0 {
            let scale = scale.clamp(0.25, 8.0);
            if scale != self.scale {
                self.scale = scale;
                self.changed = true;
            }
        }
    }

    /// The display's scale.
    pub fn scale_factor(&self) -> f32 {
        self.scale
    }

    /// The viewport's size in CSS pixels, as the last frame or the shell
    /// set it.
    pub fn viewport(&self) -> (u32, u32) {
        self.viewport
    }

    /// A frame's size in device pixels as the viewport's in CSS pixels.
    fn css_size(&self, width: u32, height: u32) -> (u32, u32) {
        let css = |v: u32| (v as f32 / self.scale).round() as u32;
        (css(width), css(height))
    }

    /// The document cascaded whole for `viewport`, its animations and
    /// transitions kept in `animations`: as a change of style from
    /// `before`, the styles it replaces, when there are some (M22.1).
    fn cascade(
        &self,
        viewport: (u32, u32),
        animations: &RefCell<Animations>,
        before: Option<&Styles>,
    ) -> Styles {
        let fonts = FontMeasurer(crate::web_fonts::fonts_of(
            self.shown.web_fonts.as_ref(),
            &self.layout_fonts,
        ));
        let context = cascade_context(
            viewport,
            &fonts,
            &self.shown.page,
            self.media(viewport),
            animations,
            self.frame_margins,
        );
        let (sheets, document) = (&self.shown.stylesheets, &self.shown.document);
        match before {
            Some(before) => sheets.cascade_from(document, &context, before),
            None => sheets.cascade(document, &context),
        }
    }

    /// How many full cascades this session has run.
    pub fn style_runs(&self) -> u64 {
        self.style_runs
    }

    /// How many element styles this session's restyles have computed
    /// (M13.1).
    pub fn restyled_elements(&self) -> u64 {
        self.restyled_elements
    }

    /// This session's style work, split as the site sweep reports it.
    pub fn style_split(&self) -> StyleSplit {
        self.style_split
    }

    /// Lays the current document out against a `viewport_width`-wide
    /// initial containing block (M6.6) and returns its fragments in
    /// tree order, flat — a fresh computation for inspection; the
    /// frame pipeline uses [`Engine::layout`].
    pub fn fragments(&self, viewport_width: f32) -> Vec<Fragment> {
        let viewport = (viewport_width as u32, self.viewport.1);
        // The animations as they stand, changed by nothing done here.
        let animations = RefCell::new(self.shown.animations.borrow().clone());
        let styles = self.cascade(viewport, &animations, None);
        let fonts = FontMeasurer(crate::web_fonts::fonts_of(
            self.shown.web_fonts.as_ref(),
            &self.layout_fonts,
        ));
        let context = cascade_context(
            viewport,
            &fonts,
            &self.shown.page,
            self.media(viewport),
            &animations,
            self.frame_margins,
        );
        let recascade = self
            .shown
            .stylesheets
            .recascader(&self.shown.document, &styles, &context);
        let boxes = layout::build_box_tree_showing(
            &self.shown.document,
            &styles,
            &recascade,
            &self.shown.images,
        );
        layout::flatten(
            layout::layout_document_in(
                &boxes,
                viewport_width,
                Some(self.viewport.1 as f32),
                self.document_fonts(),
            )
            .roots,
        )
    }

    /// The cached cascade for the current viewport: computed whole when
    /// none is cached, when the viewport changed and the document's
    /// styles depend on it (M10.1), or when an `@media` list answers
    /// otherwise for the medium now, a resize across a breakpoint
    /// (M20); restyled when the document changed since (M13.1), or an
    /// element's animations give something new (M22.3). Either drops the
    /// cached layout, and brings the
    /// layout cache up to date: emptied by a whole cascade, its entries
    /// the changes and the restyled elements reach forgotten by a
    /// restyle (M13.2).
    fn cached_styles(&mut self) -> &Styles {
        let _style = phases::enter(phases::Phase::Style);
        let media = self.media(self.viewport);
        let key: MediaKey = (
            media,
            self.viewport,
            self.shown.document.version(),
            self.shown.page.sheets_generation(),
            self.style_runs,
        );
        let held = self.media_held == Some(key);
        let asked = !held && !self.shown.recascade && self.shown.styled.is_some();
        let stale = self.shown.recascade
            || self.shown.styled.as_ref().is_none_or(|cached| {
                (cached.styles.uses_viewport_units && cached.viewport != self.viewport)
                    || (!held && self.shown.stylesheets.media_changed(&cached.styles, &media))
            });
        #[cfg(test)]
        {
            self.media_checks += u64::from(asked);
        }
        #[cfg(not(test))]
        let _ = asked;
        self.media_held = (!stale).then_some(key);
        if stale {
            // A change of style from the styles cached, when there are
            // some: a change of the sheets, the viewport or the medium
            // starts transitions as a change of the document does.
            // The scripts' last flush is the before-change style when it
            // is newer than the frame's styles: a style change event of
            // its own (CSS Transitions 1 section 3, D75).
            let before = self.shown.styled.take();
            let flushed = self
                .shown
                .scripts
                .flushed_styles()
                .filter(|(version, _)| {
                    before
                        .as_ref()
                        .is_none_or(|cached| cached.version < *version)
                })
                .map(|(_, styles)| styles);
            let styles = self.cascade(
                self.viewport,
                &self.shown.animations,
                flushed.or(before.as_ref().map(|cached| &cached.styles)),
            );
            self.shown.recascade = false;
            self.style_runs += 1;
            self.style_split.cascaded(self.shown.document.len());
            self.shown.pending.clear();
            self.shown.pending_drains = self.shown.document.drains();
            let fonts = scripts::fonts_key(Some(self.document_fonts()));
            self.shown.animated.clear();
            self.shown.layout = None;
            self.shown.layout_cache.clear();
            self.shown.styled = Some(CachedStyle {
                viewport: self.viewport,
                styles,
                version: self.shown.document.version(),
                sheets_generation: self.shown.page.sheets_generation(),
                animated: self.shown.animations.get_mut().targets(),
                fonts,
                stale: false,
            });
            self.request_css_images();
        } else if !self.shown.pending.is_empty() || !self.shown.animated.is_empty() {
            let changes = std::mem::take(&mut self.shown.pending);
            let animated = std::mem::take(&mut self.shown.animated);
            let fonts = FontMeasurer(crate::web_fonts::fonts_of(
                self.shown.web_fonts.as_ref(),
                &self.layout_fonts,
            ));
            let context = cascade_context(
                self.viewport,
                &fonts,
                &self.shown.page,
                self.media(self.viewport),
                &self.shown.animations,
                self.frame_margins,
            );
            let cached = self.shown.styled.as_mut().expect("not stale");
            // The scripts' last flush, newer than these styles, is the
            // before-change style of an element they have not met (G46).
            let flushed = self
                .shown
                .scripts
                .flushed_styles()
                .filter(|(version, _)| cached.version < *version)
                .map(|(_, styles)| styles);
            let restyle = self.shown.stylesheets.restyle_flushed(
                &self.shown.document,
                &context,
                &mut cached.styles,
                &changes,
                &animated,
                flushed,
            );
            // Styles that did not depend on the viewport stand for this
            // one; any computed now used it.
            cached.viewport = self.viewport;
            cached.version = self.shown.document.version();
            cached.animated = self.shown.animations.get_mut().targets();
            if restyle.full {
                self.style_runs += 1;
                self.style_split.cascaded(self.shown.document.len());
                self.shown.layout_cache.clear();
                self.shown.layout = None;
            } else {
                self.restyled_elements += restyle.computed as u64;
                self.style_split.frames += restyle.computed as u64;
                self.svgs_changed(&changes);
                self.svgs_touched(
                    restyle
                        .changed
                        .iter()
                        .copied()
                        .chain(restyle.composited.iter().map(|c| c.node)),
                );
                // The layout stands when nothing changed that layout
                // reads — the document's structure or text, a table's
                // spans, a style but in its composited properties — and
                // the composited changes are written into it (M22.4).
                // What changes within an outer `<svg>` its drawing shows
                // (M32).
                let document = &self.shown.document;
                let read = changes
                    .iter()
                    .any(|change| read_by_layout(change) && !change_in_svg(document, change));
                let laid = |node: &NodeId| !in_svg_content(document, *node);
                let changed: Vec<NodeId> = restyle.changed.into_iter().filter(laid).collect();
                let composited: Vec<style::Composited> = restyle
                    .composited
                    .into_iter()
                    .filter(|c| laid(&c.node))
                    .collect();
                let kept = !read && self.patch_layout(&changed, &composited);
                if kept {
                    self.layouts_kept += 1;
                    // The fragments carry the new styles; the boxes kept
                    // carry the old, and are made again (M35.9: found by
                    // the mutation fuzz target, a colour's transition
                    // finished then a box taken whole from the old tree).
                    let written: Vec<NodeId> = changed
                        .iter()
                        .copied()
                        .chain(composited.iter().map(|c| c.node))
                        .collect();
                    self.shown
                        .layout_cache
                        .forget_boxes(&self.shown.document, &written);
                } else {
                    let mut restyled = changed;
                    restyled.extend(composited.iter().map(|c| c.node));
                    self.shown
                        .layout_cache
                        .invalidate(&self.shown.document, &changes, &restyled);
                    self.shown.layout = None;
                }
            }
            self.request_css_images();
        }
        self.shown.styled_at = self.shown.document.version();
        &self.shown.styled.as_ref().expect("just computed").styles
    }

    /// Writes the composited changes `composited`, and the changes of the
    /// styles of the elements `changed` when they are in what painting
    /// reads alone, into the layout shown and the layout cache, all in
    /// one walk of each (M22.4, M35.9, `layout::composite`): says whether
    /// there is a layout and it stands, every composited change having
    /// found the boxes it reaches, every change of style being one that
    /// only repaints, and the scrollable overflow as it was. When it does
    /// not, the caller lays the document out again.
    fn patch_layout(&mut self, changed: &[NodeId], composited: &[style::Composited]) -> bool {
        // The elements the changes are of and every element around them
        // in the flat tree: the walks go no further (2026-11-26).
        let document = &self.shown.document;
        let mut within: HashSet<NodeId> = HashSet::from([document.root()]);
        for node in changed
            .iter()
            .copied()
            .chain(composited.iter().map(|change| change.node))
        {
            if within.insert(node) {
                for around in document.flat_ancestors(node) {
                    if !within.insert(around) {
                        break;
                    }
                }
            }
        }
        let (Some(cached), Some(styled)) = (self.shown.layout.as_mut(), self.shown.styled.as_ref())
        else {
            return false;
        };
        let mut restyled = Vec::new();
        for &node in changed {
            if let Some(new) = styled.styles.shared(node) {
                restyled.push(layout::StyleChange {
                    node,
                    pseudo: None,
                    new,
                });
            }
            use style::selector_matching::PseudoElement::{After, Before};
            for pseudo in [Before, After] {
                if let Some(new) = styled.styles.pseudo_shared(node, pseudo) {
                    restyled.push(layout::StyleChange {
                        node,
                        pseudo: Some(pseudo),
                        new,
                    });
                }
            }
        }
        let changes: Vec<layout::EffectsChange<'_>> = composited
            .iter()
            .map(|change| layout::EffectsChange {
                node: change.node,
                pseudo: change.pseudo,
                old: &change.old,
                new: &change.new,
                transformed: change.transformed,
                styles: Some((&change.old_style, &change.new_style)),
            })
            .collect();
        // One patch for both: the lists of children the layout shares
        // with the cache are copied once (M35.9). A layout that does not
        // stand is made again, the entries the changes reach forgotten.
        // The elements whose transforms moved, for the observers.
        self.moved_since_observed.extend(
            composited
                .iter()
                .filter(|change| change.transformed)
                .map(|change| change.node),
        );
        let mut patch = layout::Patch::new(&changes)
            .restyled(&restyled)
            .within(within);
        let done = cached.layout.composite(&mut patch, cached.width) == layout::Composited::Done;
        if done {
            self.shown.layout_cache.composite(&mut patch);
        }
        done
    }

    /// The document's layout for `viewport_width`, computed once per
    /// document and width (M9.5) and reused by every frame, scroll and
    /// hit test at that width. Computing it takes from the layout cache
    /// what the changes since did not reach (M13.2).
    pub fn layout(&mut self, viewport_width: f32) -> &DocumentLayout {
        // A face of the system's that a `local()` source names arrives as
        // the layout asks for it: the layout is made again with it, at
        // most `MAX_FONT_RELAYOUTS` times, the rest left to the next
        // frame (a chain of fallbacks each bringing in another).
        self.lay_out(viewport_width);
        for _ in 0..web_fonts::MAX_FONT_RELAYOUTS {
            if !self.fonts_relayout() {
                break;
            }
            self.lay_out(viewport_width);
        }
        // Were a layout still cleared as it was made, a frame of nothing,
        // laid out again at the next, not a renderer ended.
        if self.shown.layout.is_none() {
            debug_assert!(false, "a layout cleared as it was made");
            self.changed = true;
        }
        self.push_frame_sizes();
        // An empty layout of the viewport's size, which every reader
        // takes (no NaN to poison their sums): made again at the next.
        let height = self.viewport.1 as f32;
        let cached = self.shown.layout.get_or_insert_with(|| CachedLayout {
            width: viewport_width,
            height,
            layout: DocumentLayout::default(),
            fallback: true,
        });
        &cached.layout
    }

    /// The frame-size gap: each frame of this renderer shown here takes
    /// its `iframe`'s content box as the window's layout just made it, CSS
    /// pixels, rounded as a frame is drawn (0 by 0 with no box): the size
    /// its scripts read until a draw or a run of its agent sizes it again.
    /// A frame of another agent is sized no other way, never by a layout
    /// its own scripts force here.
    fn push_frame_sizes(&mut self) {
        if self.shown.frames.is_empty() {
            return;
        }
        let Some(cached) = self.shown.layout.as_ref() else {
            return;
        };
        // Only the window's own layout, made of something.
        if cached.fallback || cached.width != self.viewport.0 as f32 {
            return;
        }
        let version = self.shown.document.version();
        let side = |v: f32| v.round().clamp(0.0, frames::MAX_FRAME_SIDE) as u32;
        for (node, frame) in &mut self.shown.frames {
            if frame.remote.is_some() {
                continue;
            }
            let size = fragment_of(&cached.layout.roots, *node)
                .and_then(|f| f.children.first())
                .map_or((0, 0), |content| (side(content.w), side(content.h)));
            frame.engine.viewport = size;
            frame.engine.first_size.get_or_insert(size);
            frame.engine.owner_pushed = Some(version);
        }
    }

    /// Whether faces a `local()` found as the layout asked for them want
    /// it made again.
    fn fonts_relayout(&self) -> bool {
        self.shown
            .web_fonts
            .as_ref()
            .is_some_and(|web| web.relayout)
    }

    /// Computes [`Engine::layout`]'s layout, kept in the shown document;
    /// what it asks for after (fonts, images) may want it made again.
    fn lay_out(&mut self, viewport_width: f32) {
        let _layout = phases::enter(phases::Phase::Layout);
        // A viewport change can invalidate the cascade, and with it the
        // layout — so the cascade is checked first.
        self.cached_styles();
        let viewport_height = self.viewport.1 as f32;
        let stale = self.shown.layout.as_ref().is_none_or(|cached| {
            cached.fallback
                || cached.width != viewport_width
                || (cached.layout.depends_on_viewport_height && cached.height != viewport_height)
        });
        if stale {
            self.update_web_fonts();
        }
        // Faces a `local()` found as the last layout asked for them want
        // it made again with them.
        let stale = self.fonts_relayout()
            || self.shown.layout.as_ref().is_none_or(|cached| {
                cached.fallback
                    || cached.width != viewport_width
                    || (cached.layout.depends_on_viewport_height
                        && cached.height != viewport_height)
            });
        if let Some(web) = &mut self.shown.web_fonts {
            web.relayout = false;
        }
        // Laid out again, at most so many times, for the size containers
        // whose sizes changed what their queries and units answer, their
        // subtrees restyled with the sizes laid out each time (D72).
        let mut pass = 0;
        // The container sizes each pass laid out, to stop at a cycle; and
        // whether the pass under way is the last, a cycle's.
        let mut seen: Vec<style::container::ContainerSizes> = Vec::new();
        let mut ending = false;
        while stale && pass <= style::container::MAX_CONTAINER_PASSES {
            let styles = &self.shown.styled.as_ref().expect("just computed").styles;
            let fonts = FontMeasurer(crate::web_fonts::fonts_of(
                self.shown.web_fonts.as_ref(),
                &self.layout_fonts,
            ));
            let context = cascade_context(
                self.viewport,
                &fonts,
                &self.shown.page,
                self.media(self.viewport),
                &self.shown.animations,
                self.frame_margins,
            );
            let recascade =
                self.shown
                    .stylesheets
                    .recascader(&self.shown.document, styles, &context);
            // The boxes of what no change reached are taken whole from
            // the tree the last pass kept (M35.9).
            let boxes = layout::build_box_tree_kept(
                &self.shown.document,
                styles,
                &recascade,
                &self.shown.images,
                &self.shown.layout_cache,
            );
            let layout = layout::layout_document_cached(
                &boxes,
                viewport_width,
                Some(viewport_height),
                self.document_fonts(),
                &self.shown.layout_cache,
            );
            drop(recascade);
            self.shown.layout_cache.keep_boxes(boxes);
            self.layout_runs += 1;
            let (laid_out, reused) = self.shown.layout_cache.counts();
            self.boxes_laid_out += laid_out as u64;
            self.boxes_reused += reused as u64;
            let sizes = self
                .shown
                .container_states(&layout, (viewport_width, viewport_height));
            #[cfg(test)]
            let sizes = match &mut self.container_sizes_given {
                Some(given) => given(sizes),
                None => sizes,
            };
            self.shown.layout = Some(CachedLayout {
                width: viewport_width,
                height: viewport_height,
                layout,
                fallback: false,
            });
            pass += 1;
            if ending {
                break;
            }
            let styled = self.shown.styled.as_mut().expect("just computed");
            // Past the bound, the styles stand as this layout has them.
            if pass > style::container::MAX_CONTAINER_PASSES
                || styled.styles.queried_containers().next().is_none()
            {
                break;
            }
            // Come round to sizes an earlier pass laid out, the passes end
            // on the styles of the sizes that measured more containers:
            // these, when those the styles stand on measured fewer, the
            // styles made from them and laid out once more (2026-12-05:
            // Proton's badges, unmeasured on alternate passes, would else
            // have been drawn from the viewport's fallback sizes).
            if style::container::cycled(&seen, &sizes) {
                let fuller = seen
                    .last()
                    .is_some_and(|last| sizes.measured() > last.measured());
                if !fuller {
                    break;
                }
                ending = true;
            }
            seen.push(sizes.clone());
            let Some(restyle) = self.shown.stylesheets.restyle_containers(
                &self.shown.document,
                &context,
                &mut styled.styles,
                &sizes,
            ) else {
                break;
            };
            if restyle.full {
                self.style_runs += 1;
                self.style_split.cascaded(self.shown.document.len());
                self.shown.layout_cache.clear();
            } else {
                self.restyled_elements += restyle.computed as u64;
                self.style_split.containers += restyle.computed as u64;
                let mut restyled = restyle.changed;
                restyled.extend(restyle.composited.iter().map(|c| c.node));
                self.svgs_touched(restyled.iter().copied());
                self.shown
                    .layout_cache
                    .invalidate(&self.shown.document, &[], &restyled);
            }
        }
        if pass > 0 {
            self.request_fonts();
            self.request_css_images();
        }
    }

    /// Gives the document the margins of the iframe its frame is in,
    /// which its `body` takes (D60): a change restyles it.
    pub(crate) fn set_frame_margins(&mut self, margins: style::FrameMargins) {
        if self.frame_margins != margins {
            self.frame_margins = margins;
            self.shown.set_recascade();
            self.changed = true;
        }
    }

    /// How many layouts this session has run.
    pub fn layout_runs(&self) -> u64 {
        self.layout_runs
    }

    /// How many restyles this session has kept the layout through
    /// (M22.4): their changes reached nothing layout reads, or only the
    /// transforms and opacities of boxes, which were written into it.
    pub fn layouts_kept(&self) -> u64 {
        self.layouts_kept
    }

    /// How many boxes placed in flow this session's layouts have laid
    /// out (M13.2): those a change reached, or that the layout cache
    /// could not hold.
    pub fn boxes_laid_out(&self) -> u64 {
        self.boxes_laid_out
    }

    /// How many boxes placed in flow this session's layouts have taken
    /// from the layout cache, each with its subtree, instead of laying
    /// them out (M13.2).
    pub fn boxes_reused(&self) -> u64 {
        self.boxes_reused
    }

    /// Adds what the raster just drawn anew to the damage the session has
    /// not taken: its rectangles' rows, or not known when it drew the
    /// frame whole, moved its pixels for a scroll, or is another size.
    fn note_frame_damage(&mut self, width: u32, height: u32) {
        let known =
            self.frame_damage_size == (width, height) && self.backend.layered().moved.is_none();
        self.frame_damage_size = (width, height);
        self.frame_damage = match (self.frame_damage.take(), self.backend.redrawn()) {
            (Some(mut rows), render::Redrawn::Rects(rects)) if known => {
                rows.extend(rects.iter().map(|r| (r.y0, r.y1.min(height))));
                Some(rows)
            }
            _ => None,
        };
    }

    /// [`Engine::frame_at`], with the rows of the frame its rasters drew
    /// anew since the frame given before, `[from, to)` each, or `None`
    /// when that is not known: a frame drawn whole, scrolled or resized,
    /// or the inspector's highlight over it.
    pub fn frame_with_damage(
        &mut self,
        width: u32,
        height: u32,
        time: FrameTime,
    ) -> (&[u8], Option<view::RowDamage>) {
        if self.highlighted.is_some() {
            self.frame_damage = None;
            return (self.frame_at(width, height, time), None);
        }
        let drawn = !self.frame_at(width, height, time).is_empty();
        let damage = self.frame_damage.replace(Vec::new());
        if !drawn {
            return (&[], damage);
        }
        (self.backend.last_frame(), damage)
    }

    /// What the last frame's raster drew anew (M13.3): the whole frame,
    /// or the rectangles where its display list differed from the
    /// frame's before — none when it did not.
    pub fn redrawn(&self) -> &render::Redrawn {
        self.backend.redrawn()
    }

    /// What the last frame did with the layers (M19): which groups it
    /// composited from a layer, which layers it drew into and how many
    /// tiles it drew ahead of a scroll.
    pub fn layered(&self) -> render::Layered {
        self.backend.layered()
    }

    /// The layers the backend holds (M19), in a fixed order: the
    /// compositing note's policy, as the backend decided it for the
    /// last frame, with what each costs.
    pub fn layers(&self) -> Vec<render::LayerInfo> {
        self.backend.layers()
    }

    /// Which rasterizer the session draws on (M19.3).
    pub fn backend(&self) -> Backend {
        self.backend.backend()
    }

    /// How many bytes of layer pixmaps the backend holds (M19.6).
    pub fn layer_bytes(&self) -> usize {
        self.backend.layer_bytes()
    }

    /// What the document shown holds, by part (M35.5): its nodes, its
    /// styles, its layout and what the layout cache keeps, its images,
    /// the backend's layers, and its realm's heap, from the sizes each
    /// part knows.
    pub fn memory(&self) -> DocumentMemory {
        DocumentMemory {
            layers: self.backend.layer_bytes(),
            ..self.shown.memory()
        }
    }

    /// Lets go of what an engine whose view is hidden can make again
    /// when it is shown (M35.5): the backend's layers and its glyphs,
    /// the fonts' measures, and its realm's garbage. What a renderer
    /// whose views are all hidden calls after [`IDLE_TRIM_AFTER`]. It
    /// asks for no frame, which would make what it let go again: the
    /// next frame, when one is wanted, draws whole. Its decoded images
    /// it keeps, those drawn latest, within `HIDDEN_DECODED_BYTES` (64
    /// MiB), as the reference keeps them
    /// but under memory pressure: let go, a tab shown again drew them
    /// blank until they were decoded again (the user's "images go blank
    /// and come back"); a view shown again waits for those let go.
    pub fn trim(&mut self) {
        self.backend.forget_frame();
        self.backend.clear_glyph_cache();
        self.shown.images.keep_while_hidden();
        self.layout_fonts.clear_measures();
        self.shown.scripts.collect();
    }

    /// [`Engine::trim`], and its decoded images too: under memory
    /// pressure. A view shown again waits for those it draws
    /// ([`Engine::redecoding`]).
    pub fn trim_hard(&mut self) {
        self.trim();
        self.shown.images.let_go_of_pixels();
    }

    /// Whether an image the last frame drew had been decoded and is not
    /// now, in it or a frame of it: the next frame would draw it blank
    /// until it is decoded again.
    pub fn redecoding(&self) -> bool {
        self.shown.images.decoding_again() || self.frames_busy(Engine::redecoding)
    }

    /// Whether the engine's view is hidden.
    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// The user's preferences that media queries ask about (M20.3).
    pub fn preferences(&self) -> Preferences {
        self.preferences
    }

    /// Sets the user's preferences, as the shell reads them from the
    /// operating system or its own options (M20.3). A frame is wanted
    /// when an `@media` list of the document shown answers otherwise
    /// for them, and cascades the document again; a page that asks
    /// nothing of them is left alone. The engine reads one itself:
    /// under reduced motion its scrolls jump to their targets, one on
    /// its way there included (M22.5); and its animations and
    /// transitions stop at their ends, their events still sent (D76, G30),
    /// besides what the page's own `prefers-reduced-motion` query does.
    pub fn set_preferences(&mut self, preferences: Preferences) {
        self.for_each_frame(&mut |frame| frame.set_preferences(preferences));
        self.preferences = preferences;
        let media = self.media(self.viewport);
        if self
            .shown
            .styled
            .as_ref()
            .is_some_and(|cached| self.shown.stylesheets.media_changed(&cached.styles, &media))
        {
            self.changed = true;
        }
        self.settle_scrolls();
    }

    /// The medium the document shown is styled for.
    pub fn media_type(&self) -> MediaType {
        self.media_type
    }

    /// Styles the document shown for another medium on the screen, as a
    /// browser's developer tools emulate one: `print` draws the window
    /// with what the page's print styles say, at the window's size and
    /// unpaginated, as the reference browser draws a page told to with
    /// its `mediaTypeOverride` (M20, the reference pages). A frame is
    /// wanted when an `@media` list of the document answers otherwise;
    /// [`Engine::print`] is unaffected.
    pub fn set_media_type(&mut self, media_type: MediaType) {
        self.for_each_frame(&mut |frame| frame.set_media_type(media_type));
        self.media_type = media_type;
        let media = self.media(self.viewport);
        if self
            .shown
            .styled
            .as_ref()
            .is_some_and(|cached| self.shown.stylesheets.media_changed(&cached.styles, &media))
        {
            self.changed = true;
        }
    }

    /// Sets how many bytes of layer pixmaps the backend may hold
    /// (M19.6), [`render::DEFAULT_LAYER_BUDGET`] unless set: the layers
    /// least recently composited go when a frame needs more, and a
    /// frame that cannot hold its layers draws them through.
    pub fn set_layer_budget(&mut self, bytes: usize) {
        self.backend.set_layer_budget(bytes);
    }

    /// Measures the shown document's progress-based timelines in its
    /// layout, when it has one, at the scroll offsets shown (D75): each
    /// one's scroll container, how far it is scrolled and its ranges;
    /// one that cannot be measured is inactive. Without a layout they
    /// keep what they had.
    fn measure_timelines(&mut self) {
        dom::hook!("engine::measure_timelines");
        let kinds = self.shown.animations.get_mut().progress_timelines();
        if kinds.is_empty() {
            return;
        }
        let Some(cached) = self.shown.layout.as_ref() else {
            return;
        };
        let offsets = paint::Offsets {
            y: self
                .shown
                .element_scroll
                .iter()
                .map(|(node, scroll)| (*node, scroll.y))
                .collect(),
            x: self
                .shown
                .element_scroll
                .iter()
                .map(|(node, scroll)| (*node, scroll.x))
                .collect(),
            viewport_x: self.shown.scroll_x,
        };
        let scene = timelines::Scene {
            document: &self.shown.document,
            styles: self.shown.styled.as_ref().map(|cached| &cached.styles),
            layout: &cached.layout,
            viewport: (self.viewport.0 as f32, self.viewport.1 as f32),
            scroll: (self.shown.scroll_y, self.shown.scroll_x),
            offsets: &offsets,
        };
        let measured: Vec<(usize, Option<style::animation::Measured>)> = kinds
            .iter()
            .map(|(index, kind)| (*index, scene.measure(kind)))
            .collect();
        let animations = self.shown.animations.get_mut();
        let mut moved = false;
        for (index, measured) in measured {
            moved |= animations.set_measured(index, measured);
        }
        // A timeline that moved changes what its animations show, and
        // their finished states: a frame is wanted to take them.
        if moved {
            self.changed = true;
        }
    }

    /// The scroll offsets of the frame: the viewport's and each scroll
    /// container's, rounded to whole pixels (M19), since a composited
    /// scroll is snapped to the pixel grid as the reference browser
    /// snaps it; the animation keeps its fraction. Hit testing and the
    /// display list read the same offsets.
    /// The offsets across are in the same [`paint::Offsets`], the
    /// viewport's with them.
    fn drawn_offsets(&self) -> (f32, paint::Offsets) {
        let scrolls = &self.shown.element_scroll;
        let offsets = paint::Offsets {
            y: scrolls
                .iter()
                .map(|(node, scroll)| (*node, scroll.y.round()))
                .collect(),
            x: scrolls
                .iter()
                .filter(|(_, scroll)| scroll.x != 0.0)
                .map(|(node, scroll)| (*node, scroll.x.round()))
                .collect(),
            viewport_x: self.shown.scroll_x.round(),
        };
        (self.shown.scroll_y.round(), offsets)
    }

    /// Draws the frame for `time` (M13.4): the scroll animations are
    /// advanced to `time.now` — by the time since the last frame drawn
    /// while one ran, or by one frame of [`FRAME_BUDGET`] for one begun
    /// since — the document's timeline moves to `time.now` less the time
    /// of the first frame drawn for a time while it was shown, its
    /// origin (M22.3), and the frame is drawn as [`Engine::frame`] draws
    /// it, overrunning when it ends past `time.deadline`. The pixels are
    /// lent out until the next frame; [`Engine::frame_stats`] says what
    /// it took. What it shows is a function of the document, the
    /// viewport, the scroll inputs and the times passed in.
    pub fn frame_at(&mut self, width: u32, height: u32, time: FrameTime) -> &[u8] {
        let wanted = self.frame_wanted_by();
        if wanted == 0 {
            self.frame_causes_before[FRAME_CAUSES.len()] += 1;
        }
        for (at, count) in self
            .frame_causes_before
            .iter_mut()
            .take(FRAME_CAUSES.len())
            .enumerate()
        {
            *count += u64::from(wanted >> at & 1);
        }
        if self.pointer.is_some() && (self.changed || self.animating()) {
            self.update_hover();
        }
        // The timeline moves before the frame's callbacks run, so that
        // what they read of the animations is at the frame's time (HTML's
        // "update animations and send events" comes first).
        // A document whose scripts run has its timeline at its time
        // origin, so that `document.timeline.currentTime` is the frame
        // callbacks' time (Web Animations 1 section 4.2.1, D75); another
        // at its first frame's.
        let origin = match self.timeline_origin() {
            Some(origin) => origin,
            None => *self.shown.timeline_origin.insert(time.now),
        };
        let timeline = time.now.saturating_sub(origin).as_secs_f64();
        self.shown.animations.get_mut().set_time(timeline);
        // The progress-based timelines, from the last frame's layout at
        // the scroll offsets now (Scroll-driven Animations 1 section 2.1).
        self.measure_timelines();
        let scripts_began = Instant::now();
        self.update_the_rendering(width, height, time.now);
        let scripts = scripts_began.elapsed();
        if self.animating() {
            let elapsed = self
                .animation_clock
                .map_or(FRAME_BUDGET, |then| time.now.saturating_sub(then));
            self.advance(elapsed);
        }
        self.animation_clock = self.animating().then_some(time.now);
        // The frames drawn into it are drawn for its time (M33.2).
        self.drawing_at = Some(time);
        let budget = time.deadline.saturating_sub(time.now);
        let mut empty = self.draw(width, height, budget).is_empty();
        // An element of `content-visibility: auto` met for the first time
        // is found relevant or not as drawn, at its scroll offsets, and
        // drawn again so before the observers look (gap batch H).
        if self.first_relevance() {
            empty = self.draw(width, height, budget).is_empty();
        }
        // A frame that drew nothing (past the cap) took nothing.
        if !empty {
            self.stats.scripts = scripts;
        }
        // Laid out: the resize and intersection observers' turn (gap
        // batch A, D45), their callbacks' changes the next frame's; then
        // which `content-visibility: auto` elements are relevant to the
        // user (gap batch H), their changes the next frame's too.
        self.observe_layout(time.now);
        self.release_lazy_images();
        self.update_relevance();
        // The focus fixup ends the rendering update, after the animation
        // frame callbacks and the observers (HTML section 8.1.7.3).
        self.focus_fixup();
        self.drawing_at = None;
        if empty {
            return &[];
        }
        // The inspector's highlight over it (M36.2).
        if self.highlighted.is_some() && self.overlaid(width, height).is_some() {
            return &self.overlay;
        }
        self.backend.last_frame()
    }

    /// Renders the current document into an RGBA8 framebuffer for a
    /// `width` x `height` viewport at the current scroll offset, with
    /// the scrollbar when the document is taller than the viewport. A
    /// viewport over `render::MAX_FRAME_PIXELS` gets an empty buffer
    /// rather than an allocation the machine cannot make. No animation
    /// is advanced, and the timeline keeps its time: [`Engine::tick`]
    /// moves them for a caller without a clock, and [`Engine::frame_at`]
    /// draws by time; the animations waiting for a frame start at the
    /// timeline's time. The frame overruns past [`FRAME_BUDGET`].
    ///
    /// A pure function of (document, stylesheets, size, scroll): no
    /// platform state, no side effects outside the caches.
    pub fn frame(&mut self, width: u32, height: u32) -> Vec<u8> {
        self.draw(width, height, FRAME_BUDGET).to_vec()
    }

    /// The viewport's size before a frame is drawn at it (M25): the
    /// window's size a page's scripts read, and its media queries match,
    /// while it loads. Each frame sets it to the size it is drawn at.
    pub fn set_viewport(&mut self, width: u32, height: u32) {
        self.viewport = (width, height);
    }

    /// What the last frame took, stage by stage (M13.4).
    pub fn frame_stats(&self) -> FrameStats {
        self.stats
    }

    /// Draws a frame and times its stages, overrunning past `budget`.
    fn draw(&mut self, width: u32, height: u32, budget: Duration) -> &[u8] {
        let _paint = phases::enter(phases::Phase::Paint);
        let start = Instant::now();
        // The document's first frame (2026-11-20, `chrome.loadTimes()`).
        if self.shown.scripts.navigation_timing().first_paint.is_none() {
            let now = self.now();
            self.shown.scripts.navigation_timing().first_paint = Some(now);
        }
        let wanted = self.frame_wanted_by();
        self.frames_drawn += 1;
        if wanted == 0 {
            self.frame_causes[FRAME_CAUSES.len()] += 1;
        }
        for (at, count) in self
            .frame_causes
            .iter_mut()
            .take(FRAME_CAUSES.len())
            .enumerate()
        {
            *count += u64::from(wanted >> at & 1);
        }
        if width as u64 * height as u64 > render::MAX_FRAME_PIXELS {
            self.stats = FrameStats::default();
            return &[];
        }
        self.changed = false;
        self.shown.scripts.take_canvases_changed();
        self.sync_media();
        // Drawn in device pixels, laid out in CSS pixels (M32.4).
        let (device_width, device_height) = (width, height);
        let (width, height) = self.css_size(width, height);
        self.viewport = (width, height);
        // The frame's animations (M22.3): those made since the last frame
        // start at its time, and the elements whose animations give
        // something new at it are restyled with the document's changes;
        // those the style stage makes start at its time too.
        let reduced = self.preferences.reduced_motion;
        let animations = self.shown.animations.get_mut();
        if !animations.is_empty() {
            animations.start_pending();
            // Under reduced motion what plays is at its end (D76).
            animations.set_reduced_motion(reduced);
            if reduced {
                animations.update_timelines();
            }
            let moved = animations.sample();
            self.shown.animated.extend(moved);
        }
        // A frame the animations alone want, with no other change, whose
        // restyle reaches nothing in view, before and after, shows the
        // last frame's pixels again (the site sweep: a spinner nobody
        // sees, drawn at every frame).
        let animation_only = 1
            << FRAME_CAUSES
                .iter()
                .position(|c| *c == "animation")
                .unwrap_or(0);
        let unseen = (wanted == animation_only
            && self.shown.pending.is_empty()
            && self.shown.layout.is_some()
            && self.last_drawn.is_some()
            && self.goal.is_none())
        .then(|| self.unseen_targets())
        .flatten()
        .filter(|targets| {
            let known = self.unseen_last.as_ref().is_some_and(|(last, runs, at)| {
                last == targets && *runs == self.layout_runs && self.last_drawn.as_ref() == Some(at)
            });
            known || self.unseen(targets)
        });
        // The measure lays the document out, restyle and all, before the
        // layouts are counted: a verdict known without it lays it out
        // here, so that the frame stands as one measured would.
        if unseen.is_some() {
            self.layout(width as f32);
        }
        let layouts_before = self.layout_runs;
        self.cached_styles();
        let animations = self.shown.animations.get_mut();
        animations.styles_seen();
        animations.start_pending();
        // What the restyle changed, a timing a script set or an
        // animation it started, is sampled for its events as well, so
        // that they are queued with this frame's, as the reference
        // browser's next update of its animations finds them (M26.11).
        // The values are the restyle's already.
        let _ = animations.sample();
        self.events = animations.take_events();
        if self.scripts_run() {
            self.pending_events.extend(self.events.iter().cloned());
        }
        let style_time = start.elapsed();
        let stage = Instant::now();
        self.layout(width as f32);
        let layout_time = stage.elapsed();
        // What the next frame's animations see of the scroll containers:
        // this layout's (section 2.1, the timelines' snapshot).
        self.measure_timelines();
        // The document may be shorter at this width than where the
        // offset was; so may a scroll container's content.
        let max = self.max_scroll();
        self.shown.scroll_target = self.shown.scroll_target.clamp(0.0, max);
        self.shown.scroll_y = self.shown.scroll_y.clamp(0.0, max);
        if self.shown.scroll_x != 0.0 || self.shown.scroll_target_x != 0.0 {
            let max = self.max_scroll_x();
            self.shown.scroll_target_x = self.shown.scroll_target_x.clamp(0.0, max);
            self.shown.scroll_x = self.shown.scroll_x.clamp(0.0, max);
        }
        let mut elements = std::mem::take(&mut self.shown.element_scroll);
        {
            let layout = self.layout(width as f32);
            for (node, scroll) in elements.iter_mut() {
                let fragment = fragment_of(&layout.roots, *node);
                // A box no longer a scroll container keeps its offset, as
                // the reference browser keeps it, for when it is one
                // again (a scroll timeline then finds it where it was);
                // nothing draws or scrolls by it meanwhile.
                if fragment.is_some_and(|f| !f.clips() || !f.style.overflow().scrolls()) {
                    continue;
                }
                let max = fragment.map_or(0.0, Fragment::max_scroll);
                scroll.target = scroll.target.clamp(0.0, max);
                scroll.y = scroll.y.clamp(0.0, max);
                if scroll.x != 0.0 || scroll.target_x != 0.0 {
                    let (min, max) = fragment.map_or((0.0, 0.0), geometry::scroll_range_x);
                    scroll.target_x = scroll.target_x.clamp(min, max);
                    scroll.x = scroll.x.clamp(min, max);
                }
            }
        }
        self.shown.element_scroll = elements;
        if let Some(goal) = self.goal.clone() {
            // Applied before painting, so that no frame shows the
            // document elsewhere first, and again at each frame until
            // the document's load is over, since a late stylesheet can
            // move what it scrolls to.
            self.scroll_to_goal(&goal);
            if self.shown.page.settled() {
                self.goal = None;
            }
        }
        // The scroll containers that snap rest on their snap positions,
        // and the scroll-state queries answer as the offsets now stand.
        self.snap_scrolls(width as f32);
        self.settle_scroll_states(width as f32);
        let (scroll_y, offsets) = self.drawn_offsets();
        let drawn_at = self.drawn_at((device_width, device_height), scroll_y);
        if let Some(targets) = unseen
            && self.layout_runs == layouts_before
            && self.last_drawn.as_ref() == Some(&drawn_at)
            && self.backend.last_frame().len() == device_width as usize * device_height as usize * 4
            && self.unseen(&targets)
        {
            self.frames_unpainted += 1;
            self.unseen_last = Some((targets, self.layout_runs, drawn_at));
            let total = start.elapsed();
            self.stats = FrameStats {
                style: style_time,
                layout: layout_time,
                paint: Duration::ZERO,
                raster: Duration::ZERO,
                total,
                overran: total > budget,
                scripts: Duration::ZERO,
            };
            return self.backend.last_frame();
        }
        self.last_drawn = Some(drawn_at);
        self.unseen_last = None;
        let stage = Instant::now();
        let viewport = Viewport {
            width: width as f32,
            height: height as f32,
            scroll_y,
        };
        let scrollbar = self.scrollbar();
        let across = self.scrollbar_across();
        self.layout(width as f32);
        // The custom highlights over its text (gap batch H).
        let overlays = self.highlight_overlays(viewport, &offsets);
        let layout = &self.shown.layout.as_ref().expect("just laid out").layout;
        let painting = highlights::Painting {
            images: &self.shown.images,
            overlays: &overlays,
        };
        let mut list = paint_fragments_with(&layout.roots, viewport, &offsets, &painting);
        // A frame's canvas is clear where its document gives it no
        // background, its parent's showing through (M33.2), as in the
        // reference browser.
        if self.frame.is_frame() && paint::canvas_color(&layout.roots).is_none() {
            list.items.remove(0);
        }
        let caret = self.caret_items();
        list.items.extend(caret);
        let popup = self.popup_items();
        list.items.extend(popup);
        if let Some(bar) = across {
            list.items.push(DisplayItem::Rect {
                x: 0.0,
                y: bar.y,
                w: bar.w,
                h: bar.h,
                color: SCROLLBAR_TRACK,
            });
            list.items.push(DisplayItem::Rect {
                x: bar.thumb_x,
                y: bar.y + 2.0,
                w: bar.thumb_w,
                h: bar.h - 4.0,
                color: SCROLLBAR_THUMB,
            });
        }
        if let Some(bar) = scrollbar {
            list.items.push(DisplayItem::Rect {
                x: bar.x,
                y: 0.0,
                w: bar.w,
                h: bar.h,
                color: SCROLLBAR_TRACK,
            });
            list.items.push(DisplayItem::Rect {
                x: bar.x + 2.0,
                y: bar.thumb_y,
                w: bar.w - 4.0,
                h: bar.thumb_h,
                color: SCROLLBAR_THUMB,
            });
        }
        // The page under the display's scale (M32.4): its images and SVG
        // drawn at the pixels they land on.
        paint::scaled(
            &mut list.items,
            self.scale,
            paint::GroupKey::Document(u32::MAX),
        );
        self.show_pixels(&mut list.items, device_width as f32, device_height as f32);
        let paint = stage.elapsed();
        let stage = Instant::now();
        self.backend
            .rasterize_owned(list, device_width, device_height);
        self.note_frame_damage(device_width, device_height);
        let raster = stage.elapsed();
        let total = start.elapsed();
        self.stats = FrameStats {
            style: style_time,
            layout: layout_time,
            paint,
            raster,
            total,
            overran: total > budget,
            scripts: Duration::ZERO,
        };
        self.backend.last_frame()
    }

    /// Does the work the last frame could do without, until `until`
    /// (M19.4): the tiles of the document's layer, and of any other
    /// scrolled layer, that the rows next to the viewport need, so that
    /// a scroll's next frames composite them rather than draw them. For
    /// the caller to call once the frame is presented, with the time
    /// before the next one (M13.4 reserved it for such work); what it
    /// leaves waits for a later call or for a frame that shows it. How
    /// many tiles it drew.
    pub fn draw_ahead(&mut self, until: Instant) -> u32 {
        self.backend.draw_ahead(until)
    }

    // ---- Scrolling (M9.2) ---------------------------------------------------

    /// The scroll offset the current frame shows, in px.
    pub fn scroll_y(&self) -> f32 {
        self.shown.scroll_y
    }

    /// The scroll offset being approached (equal to [`Engine::scroll_y`]
    /// once the animation has settled).
    pub fn scroll_target(&self) -> f32 {
        self.shown.scroll_target
    }

    /// The furthest the last frame's viewport can scroll: the document's
    /// height past the viewport's, never negative. Zero before the first
    /// frame, since there is no viewport to measure against yet.
    pub fn max_scroll(&mut self) -> f32 {
        let (width, height) = self.viewport;
        if width == 0 {
            return 0.0;
        }
        (geometry::document_height(self.layout(width as f32)) - height as f32).max(0.0)
    }

    /// The scroll offset across the current frame shows, in px.
    pub fn scroll_x(&self) -> f32 {
        self.shown.scroll_x
    }

    /// The furthest the last frame's viewport can scroll across: how far
    /// the document's boxes reach right past the viewport's width (the
    /// document is laid out to that width, and what is wider overflows
    /// to the right), never negative.
    pub fn max_scroll_x(&mut self) -> f32 {
        let (width, _) = self.viewport;
        if width == 0 {
            return 0.0;
        }
        (geometry::document_width(self.layout(width as f32)) - width as f32).max(0.0)
    }

    /// Scrolls across to `x`, animated as [`Engine::scroll_to`] is, or at
    /// once when `instant`; clamped to the document, a NaN ignored.
    pub fn scroll_to_x(&mut self, x: f32, instant: bool) {
        if x.is_nan() {
            return;
        }
        self.goal = None;
        let max = self.max_scroll_x();
        self.shown.scroll_target_x = x.clamp(0.0, max);
        if instant {
            self.changed |= self.shown.scroll_x != self.shown.scroll_target_x;
            self.shown.scroll_x = self.shown.scroll_target_x;
        }
        self.settle_scrolls();
    }

    /// Scrolls by `dy` px (down when positive), animated over the next
    /// ticks, or at once under reduced motion (M22.5); the target is
    /// clamped to the document.
    pub fn scroll_by(&mut self, dy: f32) {
        let before = self.scroll_targets(None);
        let target = self.shown.scroll_target + dy;
        self.scroll_to(target);
        self.note_relative_scroll(None, before);
    }

    /// Scrolls to offset `y`, animated over the next ticks, or at once
    /// under reduced motion (M22.5); clamped to the document (so an
    /// infinite `y` means the bottom or the top), and a NaN is ignored.
    pub fn scroll_to(&mut self, y: f32) {
        if y.is_nan() {
            return;
        }
        // The user has scrolled: a position being restored is given up.
        self.goal = None;
        let max = self.max_scroll();
        self.shown.scroll_target = y.clamp(0.0, max);
        self.settle_scrolls();
    }

    /// Puts each scroll container that a `scroll-initial-target` places,
    /// and that neither the user nor a script has scrolled, where it
    /// places it (Scroll Snap 2 section 3); then each snapping scroll
    /// container's offset, the viewport's among them, on its snap
    /// positions (CSS Scroll Snap 1, see [`scroll_snap`]): after a scroll
    /// since the last frame, where the scroll was going, in its direction
    /// for a relative one; else back on the areas it was snapped to,
    /// which a layout may have moved. A container that was at rest is put
    /// there at once, or, for a snap afresh that is not a scroll's own,
    /// smoothly when its `scroll-behavior` says so; one moving to a
    /// target has its target moved. One a touch pans is not snapped until
    /// the touch is lifted, but what it would come to rest on is kept,
    /// which `scrollsnapchanging` tells.
    fn snap_scrolls(&mut self, width: f32) {
        dom::hook!("engine::snap_scrolls");
        // No element snaps or starts scrolled to a target: no snap
        // container to look for (G247).
        if !self
            .shown
            .styled
            .as_ref()
            .is_some_and(|styled| styled.styles.has_snaps)
        {
            self.shown.snaps.clear();
            self.shown.snap_direction.clear();
            self.shown.precise_unsnapped.clear();
            return;
        }
        let viewport = (width, self.viewport.1 as f32);
        let layout = self.layout(width);
        let initial = scroll_snap::initial_targets(layout, viewport);
        let containers = scroll_snap::snap_containers(layout, viewport);
        for (scroller, at) in initial {
            if !self.shown.moved.contains(&scroller) && self.scroll_targets(scroller) != at {
                self.move_scroll_target(scroller, at, false);
            }
        }
        let document = &self.shown.document;
        let target = scroll_snap::chain(document, self.shown.target);
        let focus = scroll_snap::chain(document, document.focused());
        let prefer = scroll_snap::Prefer {
            target: &target,
            focus: &focus,
        };
        let mut snaps = HashMap::new();
        for container in containers {
            let scroller = container.scroller;
            let target = self.scroll_targets(scroller);
            let snap = self.shown.snaps.get(&scroller).copied();
            if let Some(&from) = self
                .shown
                .pan
                .as_ref()
                .and_then(|pan| pan.from.get(&scroller))
            {
                let direction = way(from, target).map(|way| way * 2);
                let (_, areas) = container.select(target, from, direction, &prefer);
                snaps.insert(scroller, scroll_snap::Snap { areas, at: from });
                continue;
            }
            let direction = self
                .shown
                .snap_direction
                .remove(&scroller)
                .unwrap_or_default();
            let (at, areas) = container.settle(snap, target, direction, &prefer);
            if at != target {
                // Following the areas it was snapped to is at once, as the
                // reference browser follows them.
                let followed = snap.is_some_and(|snap| snap.at == target && snap.areas == areas);
                let smooth = container.smooth
                    && direction == [0, 0]
                    && !followed
                    && !self.preferences.reduced_motion;
                self.move_scroll_target(scroller, at, smooth);
            }
            snaps.insert(
                scroller,
                scroll_snap::Snap {
                    areas,
                    at: self.scroll_targets(scroller),
                },
            );
        }
        self.shown.snaps = snaps;
        self.shown.snap_direction.clear();
        self.shown.precise_unsnapped.clear();
    }

    /// Moves the target of the viewport (`None`) or a scroll container to
    /// `to`, across and down, and the offset shown with it when it was at
    /// its target and the move is not `smooth`, which the frames to come
    /// animate.
    fn move_scroll_target(&mut self, scroller: Option<NodeId>, to: (f32, f32), smooth: bool) {
        self.changed = true;
        let shown = &mut self.shown;
        match scroller {
            None => {
                if shown.scroll_x == shown.scroll_target_x && !smooth {
                    shown.scroll_x = to.0;
                }
                if shown.scroll_y == shown.scroll_target && !smooth {
                    shown.scroll_y = to.1;
                }
                shown.scroll_target_x = to.0;
                shown.scroll_target = to.1;
            }
            Some(node) => {
                let scroll = shown.element_scroll.entry(node).or_default();
                if scroll.x == scroll.target_x && !smooth {
                    scroll.x = to.0;
                }
                if scroll.y == scroll.target && !smooth {
                    scroll.y = to.1;
                }
                scroll.target_x = to.0;
                scroll.target = to.1;
            }
        }
    }

    /// Restyles the containers whose scroll states (D72) are no longer
    /// those their queries were answered with, the offsets having moved,
    /// a scroll gone another way or a snap moved since, and lays the
    /// document out again for them: a scroll changes no layout itself,
    /// so the layout's own passes would not see it.
    fn settle_scroll_states(&mut self, width: f32) {
        dom::hook!("engine::settle_scroll_states");
        let Some(styled) = self.shown.styled.as_ref() else {
            return;
        };
        let asks = styled.styles.queried_containers().any(|node| {
            styled
                .styles
                .get(node)
                .is_some_and(|style| style.container_type.scroll_state)
        });
        if !asks {
            return;
        }
        let viewport = (width, self.viewport.1 as f32);
        self.layout(width);
        let Some(cached) = self.shown.layout.as_ref() else {
            return;
        };
        let sizes = self.shown.container_states(&cached.layout, viewport);
        let styled = self.shown.styled.as_ref().expect("styled above");
        if styled.styles.containers_changed(&sizes).is_empty() {
            return;
        }
        let fonts = FontMeasurer(crate::web_fonts::fonts_of(
            self.shown.web_fonts.as_ref(),
            &self.layout_fonts,
        ));
        let context = cascade_context(
            self.viewport,
            &fonts,
            &self.shown.page,
            self.media(self.viewport),
            &self.shown.animations,
            self.frame_margins,
        );
        let styled = self.shown.styled.as_mut().expect("styled above");
        let Some(restyle) = self.shown.stylesheets.restyle_containers(
            &self.shown.document,
            &context,
            &mut styled.styles,
            &sizes,
        ) else {
            return;
        };
        if restyle.full {
            self.style_runs += 1;
            self.style_split.cascaded(self.shown.document.len());
            self.shown.layout_cache.clear();
        } else {
            self.restyled_elements += restyle.computed as u64;
            self.style_split.containers += restyle.computed as u64;
            let mut restyled = restyle.changed;
            restyled.extend(restyle.composited.iter().map(|c| c.node));
            self.svgs_touched(restyled.iter().copied());
            self.shown
                .layout_cache
                .invalidate(&self.shown.document, &[], &restyled);
        }
        self.shown.layout = None;
        self.layout(width);
    }

    /// Under reduced motion, puts every scroll offset, the document's
    /// and each scroll container's, at its target at once (M22.5): the
    /// engine's own motion is kept to what is essential (Media Queries
    /// 5 §12.1), and no frame is wanted for a scroll but the one that
    /// shows where it went.
    fn settle_scrolls(&mut self) {
        if !self.preferences.reduced_motion {
            return;
        }
        let shown = &mut self.shown;
        if shown.scroll_y != shown.scroll_target || shown.scroll_x != shown.scroll_target_x {
            shown.scroll_y = shown.scroll_target;
            shown.scroll_x = shown.scroll_target_x;
            self.changed = true;
        }
        for scroll in shown.element_scroll.values_mut() {
            if scroll.y != scroll.target || scroll.x != scroll.target_x {
                scroll.y = scroll.target;
                scroll.x = scroll.target_x;
                self.changed = true;
            }
        }
    }

    /// Jumps to offset `y` at once, no animation (a thumb drag follows
    /// the pointer); clamped to the document.
    pub fn set_scroll(&mut self, y: f32) {
        self.scroll_to(y);
        self.changed |= self.shown.scroll_y != self.shown.scroll_target;
        self.shown.scroll_y = self.shown.scroll_target;
    }

    /// Jumps to the fraction `f` of the scroll range (0 is the top, 1
    /// the bottom), as a thumb drag asks.
    pub fn scroll_to_fraction(&mut self, f: f32) {
        let max = self.max_scroll();
        self.set_scroll(f.clamp(0.0, 1.0) * max);
    }

    /// Advances the scroll animations and the document's timeline by one
    /// frame of [`FRAME_BUDGET`], for a caller without a clock (see
    /// [`Engine::frame_at`]). Returns whether another frame is wanted:
    /// an offset has not reached its target, an animation plays, or an
    /// animated image in view has frames to come.
    pub fn tick(&mut self) -> bool {
        let animations = self.shown.animations.get_mut();
        let time = animations.time();
        animations.set_time(time + FRAME_BUDGET.as_secs_f64());
        self.advance(FRAME_BUDGET)
            || self.shown.animations.get_mut().needs_frame()
            || self.shown.next_image_frame.is_some()
    }

    /// Advances the scroll animations by `elapsed`: each shown offset,
    /// the viewport's and every scroll container's, covers
    /// [`SCROLL_TICK_FRACTION`] of its distance to its target in every
    /// [`FRAME_BUDGET`] of it, so that how far it gets depends on the
    /// time alone, not on how many frames shared it, and lands on the
    /// target within [`SCROLL_SNAP_PX`]. Returns whether an offset has
    /// not reached its target.
    fn advance(&mut self, elapsed: Duration) -> bool {
        let frames = elapsed.as_secs_f64() / FRAME_BUDGET.as_secs_f64();
        let keep = (1.0 - f64::from(SCROLL_TICK_FRACTION)).powf(frames) as f32;
        let mut moving = approach(&mut self.shown.scroll_y, self.shown.scroll_target, keep);
        moving |= approach(&mut self.shown.scroll_x, self.shown.scroll_target_x, keep);
        for scroll in self.shown.element_scroll.values_mut() {
            moving |= approach(&mut scroll.y, scroll.target, keep);
            moving |= approach(&mut scroll.x, scroll.target_x, keep);
        }
        moving
    }

    /// The scrollbar for the last frame's viewport, or `None` when the
    /// document fits in it (or no frame has been drawn), or the user
    /// does not scroll it.
    pub fn scrollbar(&mut self) -> Option<Scrollbar> {
        dom::hook!("engine::scrollbar");
        let (width, height) = self.viewport;
        let max = self.max_scroll();
        if max <= 0.0 || !self.viewport_takes_user_scrolls() {
            return None;
        }
        let (width, height) = (width as f32, height as f32);
        let (thumb_y, thumb_h) = scrollbar_thumb(height, max, self.shown.scroll_y);
        Some(Scrollbar {
            x: width - SCROLLBAR_WIDTH,
            w: SCROLLBAR_WIDTH,
            h: height,
            thumb_y,
            thumb_h,
        })
    }

    /// The scrollbar across for the last frame's viewport, or `None` when
    /// the document is no wider than it, or the user does not scroll it,
    /// or it is a page the browser made, which is not meant to be.
    pub fn scrollbar_across(&mut self) -> Option<ScrollbarAcross> {
        let (width, height) = self.viewport;
        if self.shown.made || !self.scrollbar_across {
            return None;
        }
        let max = self.max_scroll_x();
        if max <= 0.0 || !self.viewport_takes_user_scrolls() {
            return None;
        }
        let down = self.scrollbar().map_or(0.0, |bar| bar.w);
        let track = (width as f32 - down).max(0.0);
        let (thumb_x, thumb_w) = scrollbar_thumb(track, max, self.shown.scroll_x);
        Some(ScrollbarAcross {
            y: height as f32 - SCROLLBAR_WIDTH,
            h: SCROLLBAR_WIDTH,
            w: track,
            thumb_x,
            thumb_w,
        })
    }

    /// Whether the viewport's scrollbar across is drawn and taken: a
    /// window's is (the shell's), a test's capture has none, as the
    /// reference browser's captures have no scrollbars.
    pub fn set_scrollbar_across(&mut self, on: bool) {
        self.changed |= self.scrollbar_across != on;
        self.scrollbar_across = on;
    }

    /// Scrolls across by `dx` px (right when positive), animated as
    /// [`Engine::scroll_by`] is.
    pub fn scroll_across_by(&mut self, dx: f32) {
        let before = self.scroll_targets(None);
        let target = self.shown.scroll_target_x + dx;
        self.scroll_to_x(target, false);
        self.note_relative_scroll(None, before);
    }

    /// Jumps across to the fraction `f` of the range (0 the left edge, 1
    /// the right), as a drag of the thumb across asks.
    pub fn scroll_x_to_fraction(&mut self, f: f32) {
        let max = self.max_scroll_x();
        self.scroll_to_x(f.clamp(0.0, 1.0) * max, true);
    }

    /// Whether the user scrolls the viewport (M33.2): not when the
    /// overflow it takes, the root element's, or the body's when the
    /// root's is `visible` (css-overflow-3 section 3.3), is `hidden` or
    /// `clip`. A fragment still scrolls it, as a program does an
    /// `overflow: hidden` box.
    fn viewport_takes_user_scrolls(&mut self) -> bool {
        let document = &self.shown.document;
        let Some(root) = document.document_element() else {
            return true;
        };
        let body = document
            .element_children(root)
            .find(|&child| document.tag(child) == Some("body"));
        let styles = self.cached_styles();
        let overflow = |node: NodeId| styles.get(node).map(|style| style.overflow());
        let taken = match overflow(root) {
            Some(Overflow::Visible) | None => body.and_then(overflow),
            own => own,
        };
        !matches!(taken, Some(Overflow::Hidden | Overflow::Clip))
    }

    // ---- Element scrolling (M10.5) ------------------------------------------

    /// The scroll offset a scroll container shows, in px: zero for an
    /// element never scrolled, or not a scroll container at all.
    pub fn element_scroll(&self, node: NodeId) -> f32 {
        self.shown.element_scroll.get(&node).map_or(0.0, |s| s.y)
    }

    /// The offset a scroll container is approaching.
    pub fn element_scroll_target(&self, node: NodeId) -> f32 {
        self.shown
            .element_scroll
            .get(&node)
            .map_or(0.0, |s| s.target)
    }

    /// The furthest the element's content can scroll in the last
    /// frame's layout: its scrollable height past its padding box
    /// (`layout::Fragment::max_scroll`); zero for an element that is
    /// not a scroll container, or before the first frame.
    pub fn element_max_scroll(&mut self, node: NodeId) -> f32 {
        let (width, _) = self.viewport;
        if width == 0 {
            return 0.0;
        }
        fragment_of(&self.layout(width as f32).roots, node).map_or(0.0, Fragment::max_scroll)
    }

    /// Scrolls the element's content to offset `y`, animated over the
    /// next ticks, or at once under reduced motion, and clamped to its
    /// content, as [`Engine::scroll_to`] does for the viewport; a NaN
    /// is ignored. An `overflow: hidden` box scrolls this way too, by
    /// program only (CSS2 §11.1.1).
    pub fn scroll_element_to(&mut self, node: NodeId, y: f32) {
        if y.is_nan() {
            return;
        }
        self.goal = None;
        let max = self.element_max_scroll(node);
        self.shown.element_scroll.entry(node).or_default().target = y.clamp(0.0, max);
        self.settle_scrolls();
    }

    /// Scrolls the element's content by `dy` px (down when positive),
    /// animated over the next ticks, or at once under reduced motion.
    pub fn scroll_element_by(&mut self, node: NodeId, dy: f32) {
        let before = self.scroll_targets(Some(node));
        let target = self.element_scroll_target(node) + dy;
        self.scroll_element_to(node, target);
        self.note_relative_scroll(Some(node), before);
    }

    /// Scrolls the element's content across by `dx` px (right when
    /// positive), animated as [`Engine::scroll_element_by`] is.
    pub fn scroll_element_across_by(&mut self, node: NodeId, dx: f32) {
        let before = self.scroll_targets(Some(node));
        self.scroll_element_to_x(node, before.0 + dx, false);
        self.note_relative_scroll(Some(node), before);
    }

    /// The offsets, across and down, the viewport (`None`) or a scroll
    /// container is approaching.
    fn scroll_targets(&self, scroller: Option<NodeId>) -> (f32, f32) {
        match scroller {
            None => (self.shown.scroll_target_x, self.shown.scroll_target),
            Some(node) => self
                .shown
                .element_scroll
                .get(&node)
                .map_or((0.0, 0.0), |s| (s.target_x, s.target)),
        }
    }

    /// Records that a relative scroll (a `scrollBy()`, a wheel, a key)
    /// of the viewport (`None`) or a scroll container moved it from
    /// `before`, across and down, to where it now goes: the direction of
    /// each axis it moved in, which `scroll-state(scrolled)` reads (CSS
    /// Conditional 5 section 7.4.4, D72) and its next snap goes in. A
    /// scroll that moved nothing changes nothing.
    fn note_relative_scroll(&mut self, scroller: Option<NodeId>, before: (f32, f32)) {
        self.note_scroll(scroller, before, true);
    }

    /// [`Engine::note_relative_scroll`] of a scroll that is `relative`,
    /// or of an absolute one by a key, Home or End, which its snap goes
    /// in the direction of but `scroll-state(scrolled)` does not read.
    fn note_scroll(&mut self, scroller: Option<NodeId>, before: (f32, f32), relative: bool) {
        let after = self.scroll_targets(scroller);
        let moved = way(before, after);
        if moved == [0, 0] {
            return;
        }
        self.shown.moved.insert(scroller);
        if relative {
            let scrolled = self.shown.scrolled.entry(scroller).or_default();
            for (axis, &way) in moved.iter().enumerate() {
                if way != 0 {
                    scrolled[axis] = way;
                }
            }
        }
        let pending = self.shown.snap_direction.entry(scroller).or_default();
        for (axis, &way) in moved.iter().enumerate() {
            if way != 0 {
                pending[axis] = way;
            }
        }
        self.changed = true;
    }

    /// Jumps the element's content to offset `y` at once, no animation.
    pub fn set_element_scroll(&mut self, node: NodeId, y: f32) {
        self.scroll_element_to(node, y);
        if let Some(scroll) = self.shown.element_scroll.get_mut(&node) {
            self.changed |= scroll.y != scroll.target;
            scroll.y = scroll.target;
        }
    }

    /// The offset across a scroll container's content is shown at.
    pub fn element_scroll_x(&self, node: NodeId) -> f32 {
        self.shown.element_scroll.get(&node).map_or(0.0, |s| s.x)
    }

    /// The furthest the element's content can scroll across in the last
    /// frame's layout: its scrollable width past its padding box; zero
    /// for an element that is not a scroll container.
    pub fn element_max_scroll_x(&mut self, node: NodeId) -> f32 {
        self.element_scroll_range_x(node).1
    }

    /// The least and the most the element's content can scroll across:
    /// from 0 left to right, to 0 right to left, where the scroll origin
    /// is its right edge ([`geometry::scroll_range_x`]).
    fn element_scroll_range_x(&mut self, node: NodeId) -> (f32, f32) {
        let (width, _) = self.viewport;
        if width == 0 {
            return (0.0, 0.0);
        }
        fragment_of(&self.layout(width as f32).roots, node)
            .map_or((0.0, 0.0), geometry::scroll_range_x)
    }

    /// Scrolls the element's content across to `x`, animated as
    /// [`Engine::scroll_element_to`] is, or at once when `instant`.
    pub fn scroll_element_to_x(&mut self, node: NodeId, x: f32, instant: bool) {
        if x.is_nan() {
            return;
        }
        self.goal = None;
        let (min, max) = self.element_scroll_range_x(node);
        let scroll = self.shown.element_scroll.entry(node).or_default();
        scroll.target_x = x.clamp(min, max);
        if instant {
            self.changed |= scroll.x != scroll.target_x;
            scroll.x = scroll.target_x;
        }
        self.settle_scrolls();
    }

    /// A wheel turn of `dy` px (down when positive) at the viewport
    /// point `(x, y)`: scroll chaining — the innermost scroll container
    /// under the pointer whose target can still move that way takes it,
    /// else the next one out, else the viewport. Only `overflow: auto`
    /// and `scroll` containers take the wheel.
    pub fn wheel(&mut self, x: f32, y: f32, dy: f32) {
        self.wheel_taken(x, y, dy, false);
    }

    /// [`Engine::wheel`] of a precise device, a touchpad's or a WebDriver
    /// wheel action's as the reference browser takes one: the scroll it
    /// makes is applied at once, not animated over the frames to come.
    pub fn wheel_precise(&mut self, x: f32, y: f32, dy: f32) {
        self.wheel_taken(x, y, dy, true);
    }

    /// A wheel turn of `dx` px across (right when positive) at the
    /// viewport point `(x, y)`, chained as [`Engine::wheel`] chains one
    /// down: the innermost scroll container under the pointer that can
    /// still move that way, else the viewport.
    pub fn wheel_across(&mut self, x: f32, y: f32, dx: f32) {
        self.wheel_across_taken(x, y, dx, false);
    }

    /// [`Engine::wheel_across`] of a precise device, applied at once as
    /// [`Engine::wheel_precise`] is.
    pub fn wheel_across_precise(&mut self, x: f32, y: f32, dx: f32) {
        self.wheel_across_taken(x, y, dx, true);
    }

    fn wheel_across_taken(&mut self, x: f32, y: f32, dx: f32, precise: bool) {
        if !dx.is_finite() || dx == 0.0 {
            return;
        }
        self.close_popup();
        if let Some((node, fx, fy)) = self.frame_under(x, y) {
            self.with_frame(node, |child| child.wheel_across_taken(fx, fy, dx, precise));
            return;
        }
        if let Some(target) = self.pointer_at(x, y) {
            let event = self
                .mouse_event("WheelEvent", "wheel", target, 0, 0, None)
                .with("deltaX", js::Field::Number(f64::from(dx)));
            if self.fire(js::Target::Node(scripts::handle(target)), event) == Some(true) {
                return;
            }
        }
        for node in self.scroll_chain_at(x, y).into_iter().rev() {
            let (min, max) = self.element_scroll_range_x(node);
            let target = self
                .shown
                .element_scroll
                .get(&node)
                .map_or(0.0, |s| s.target_x);
            if (dx > 0.0 && target < max) || (dx < 0.0 && target > min) {
                self.scroll_element_across_by(node, dx);
                self.snap_way(Some(node), 2);
                if precise {
                    self.precise_scroll_done(Some(node));
                }
                return;
            }
        }
        if self.viewport_takes_user_scrolls() {
            self.scroll_across_by(dx);
            self.snap_way(None, 2);
            if precise {
                self.precise_scroll_done(None);
            }
        }
    }

    /// Finishes a precise scroll of the viewport (`None`) or a scroll
    /// container at once: its offsets jump to the targets the scroll set,
    /// with no layout in between; it snaps with the next frame, in its
    /// direction, its `scrollend` waiting for that snap, as a pan's does.
    fn precise_scroll_done(&mut self, scroller: scroll_state::Scroller) {
        let shown = &mut self.shown;
        match scroller {
            None => {
                self.changed |= shown.scroll_y != shown.scroll_target
                    || shown.scroll_x != shown.scroll_target_x;
                shown.scroll_y = shown.scroll_target;
                shown.scroll_x = shown.scroll_target_x;
            }
            Some(node) => {
                if let Some(scroll) = shown.element_scroll.get_mut(&node) {
                    self.changed |= scroll.y != scroll.target || scroll.x != scroll.target_x;
                    scroll.y = scroll.target;
                    scroll.x = scroll.target_x;
                }
            }
        }
        shown.precise_unsnapped.insert(scroller);
        shown.unended.insert(scroller);
    }

    /// A touch went down at the viewport point `(x, y)` (as a
    /// touchscreen's): a press of the primary button there, its pointer
    /// events a touch's, which [`Engine::touch_move`] turns into a pan of
    /// what it is on once it moves, and [`Engine::touch_up`] ends, a tap
    /// clicking as a press's release does.
    pub fn touch_down(&mut self, x: f32, y: f32) {
        let chain = self.scroll_chain_at(x, y);
        self.touching = true;
        self.pointer_down(x, y, Button::Primary, 1);
        self.touching = false;
        self.shown.pan = Some(Pan {
            at: (x, y),
            chain,
            from: HashMap::new(),
            panned: false,
        });
    }

    /// The touch moved to `(x, y)`: `pointermove`, and the content under
    /// it follows it at once, in each axis the innermost scroll container
    /// around where it went down that can still move that way, else the
    /// viewport, none of them snapped until the touch is lifted. The
    /// press it began is a pan's from now: `pointercancel`, and no click.
    pub fn touch_move(&mut self, x: f32, y: f32) {
        let Some(pan) = self.shown.pan.as_mut() else {
            return;
        };
        let delta = [pan.at.0 - x, pan.at.1 - y];
        if delta == [0.0, 0.0] {
            return;
        }
        pan.at = (x, y);
        let chain = pan.chain.clone();
        if !std::mem::replace(&mut pan.panned, true) {
            self.cancel_press(x, y);
        }
        self.touch_event("pointermove", x, y, -1);
        for (axis, delta) in delta.into_iter().enumerate() {
            if delta == 0.0 || !delta.is_finite() {
                continue;
            }
            let mut scroller = None;
            for &node in chain.iter().rev() {
                let target = self.scroll_targets(Some(node));
                let (min, max) = if axis == 0 {
                    self.element_scroll_range_x(node)
                } else {
                    (0.0, self.element_max_scroll(node))
                };
                let at = [target.0, target.1][axis];
                if (delta > 0.0 && at < max) || (delta < 0.0 && at > min) {
                    scroller = Some(Some(node));
                    break;
                }
            }
            let Some(scroller) =
                scroller.or_else(|| self.viewport_takes_user_scrolls().then_some(None))
            else {
                continue;
            };
            let before = self.scroll_targets(scroller);
            if let Some(pan) = self.shown.pan.as_mut() {
                pan.from.entry(scroller).or_insert(before);
            }
            match (scroller, axis) {
                (None, 0) => self.scroll_to_x(before.0 + delta, true),
                (None, _) => self.set_scroll(before.1 + delta),
                (Some(node), 0) => self.scroll_element_to_x(node, before.0 + delta, true),
                (Some(node), _) => self.set_element_scroll(node, before.1 + delta),
            }
            // What `scroll-state(scrolled)` reads; the snap waits.
            let moved = way(before, self.scroll_targets(scroller));
            if moved != [0, 0] {
                self.shown.moved.insert(scroller);
                let scrolled = self.shown.scrolled.entry(scroller).or_default();
                if moved[axis] != 0 {
                    scrolled[axis] = moved[axis];
                }
            }
        }
    }

    /// The touch was lifted at `(x, y)`: a tap's release, which clicks,
    /// or a pan's end, each scroll container it moved snapping in the
    /// pan's direction (CSS Scroll Snap 1 section 6.2), its `scrollend`
    /// once that is done.
    pub fn touch_up(&mut self, x: f32, y: f32) {
        let panned = self.shown.pan.as_ref().is_some_and(|pan| pan.panned);
        self.end_pan();
        if !panned {
            self.touching = true;
            self.pointer_up(x, y, Button::Primary, 1);
            self.touching = false;
        }
    }

    /// The press a touch began, a pan's now: let go with no release,
    /// `pointercancel` at what it pressed, as a touch's pan cancels it.
    fn cancel_press(&mut self, x: f32, y: f32) {
        self.buttons &= !Button::Primary.bit();
        let pressed = self.shown.pressed[Button::Primary.number() as usize].take();
        self.set_flag(ElementState::ACTIVE, Vec::new());
        self.shown.selecting = None;
        if self.buttons == 0 {
            self.shown.no_mouse = false;
        }
        if let Some(target) = pressed.filter(|&node| self.shown.document.contains(node)) {
            self.pointer_at(x, y);
            let event = self.touch_pointer_event("pointercancel", target, -1);
            self.fire(js::Target::Node(scripts::handle(target)), event);
        }
    }

    /// Ends a pan, a touch's or the scrollbar's: each scroll container
    /// it moved snaps in its direction, as a wheel's scroll does, its
    /// `scrollend` once that is done.
    fn end_pan(&mut self) {
        if let Some(pan) = self.shown.pan.take() {
            for (scroller, from) in pan.from {
                let to = self.scroll_targets(scroller);
                let direction = way(from, to).map(|way| way * 2);
                self.shown.snap_direction.insert(scroller, direction);
                self.shown.unended.insert(scroller);
            }
            self.changed = true;
        }
    }

    /// The user took (`held`) or let go of the viewport's scrollbar
    /// thumb, which [`Engine::scroll_to_fraction`] moves meanwhile: a pan
    /// of the viewport, not snapped until it is let go (CSS Scroll Snap 1
    /// section 6.2), as the reference browser snaps a thumb's drag.
    pub fn hold_scrollbar(&mut self, held: bool) {
        if !held {
            self.end_pan();
            return;
        }
        let at = self.scroll_targets(None);
        self.shown.moved.insert(None);
        self.shown.pan = Some(Pan {
            at: (0.0, 0.0),
            chain: Vec::new(),
            from: HashMap::from([(None, at)]),
            panned: true,
        });
    }

    /// Fires the pointer event `kind` of a touch at `(x, y)` at the
    /// element there, its button `button` (-1 for none).
    fn touch_event(&mut self, kind: &str, x: f32, y: f32, button: i16) {
        let Some(target) = self.pointer_at(x, y) else {
            return;
        };
        let event = self.touch_pointer_event(kind, target, button);
        self.fire(js::Target::Node(scripts::handle(target)), event);
    }

    /// A touch's pointer event `kind` at `target`, its button `button`.
    fn touch_pointer_event(&mut self, kind: &str, target: NodeId, button: i16) -> js::EventInit {
        self.mouse_event("PointerEvent", kind, target, button, 0, None)
            .with("pointerId", js::Field::Number(2.0))
            .with("pointerType", js::Field::String("touch".to_owned()))
    }

    /// [`Engine::wheel`], saying whether the wheel was taken: its event
    /// canceled, or something scrolled. Over a frame (M33.2), the frame
    /// takes it first, and what it cannot take goes to the scroll chain
    /// around its `iframe`.
    fn wheel_taken(&mut self, x: f32, y: f32, dy: f32, precise: bool) -> bool {
        if !dy.is_finite() || dy == 0.0 {
            return false;
        }
        // A scroll closes an open list, as the reference browser's does.
        self.close_popup();
        if let Some((node, fx, fy)) = self.frame_under(x, y) {
            if self
                .with_frame(node, |child| child.wheel_taken(fx, fy, dy, precise))
                .unwrap_or(false)
            {
                return true;
            }
        } else if let Some(target) = self.pointer_at(x, y) {
            // A `wheel` event first (M26.5): canceled, nothing scrolls.
            let event = self
                .mouse_event("WheelEvent", "wheel", target, 0, 0, None)
                .with("deltaY", js::Field::Number(f64::from(dy)));
            if self.fire(js::Target::Node(scripts::handle(target)), event) == Some(true) {
                return true;
            }
        }
        for node in self.scroll_chain_at(x, y).into_iter().rev() {
            let max = self.element_max_scroll(node);
            let target = self.element_scroll_target(node);
            if (dy > 0.0 && target < max) || (dy < 0.0 && target > 0.0) {
                self.scroll_element_by(node, dy);
                self.snap_way(Some(node), 2);
                if precise {
                    self.precise_scroll_done(Some(node));
                }
                return true;
            }
        }
        if !self.viewport_takes_user_scrolls() {
            return false;
        }
        let before = self.shown.scroll_target;
        self.scroll_by(dy);
        self.snap_way(None, 2);
        if precise {
            self.precise_scroll_done(None);
        }
        self.shown.scroll_target != before
    }

    /// Makes the snap a relative scroll of the viewport (`None`) or of a
    /// scroll container is due the snap of `kind`, as
    /// [`scroll_snap::SnapContainer::select`] takes its direction: 2 a
    /// wheel's, which may go back to where it was, 3 a page's by a key,
    /// which passes no area it has not shown whole; a key's or a
    /// script's otherwise snaps past where it was.
    fn snap_way(&mut self, scroller: scroll_state::Scroller, kind: i8) {
        if let Some(direction) = self.shown.snap_direction.get_mut(&scroller) {
            for way in direction {
                *way = way.signum() * kind;
            }
        }
    }

    /// The scroll containers that take the wheel under the viewport
    /// point, outermost first: the ones around the element hit there.
    fn scroll_chain_at(&mut self, x: f32, y: f32) -> Vec<NodeId> {
        let Some((_, chain)) = self.hit(x, y) else {
            return Vec::new();
        };
        let layout = self.layout(self.viewport.0 as f32);
        chain
            .into_iter()
            .filter(|node| {
                fragment_of(&layout.roots, *node).is_some_and(|f| {
                    matches!(f.style.overflow(), Overflow::Auto | Overflow::Scroll)
                })
            })
            .collect()
    }

    // ---- Lazy images (HTML 4.8.4.3.4, 2026-12-05) ---------------------------

    /// The `img`s `loading=lazy` holds, measured from the frame just laid
    /// out (HTML's "will lazy load element steps"): each whose box comes
    /// within [`image_store::LAZY_IMAGE_MARGIN`] of the viewport, any way,
    /// is let go and fetched; one with no box stays held. Measured again
    /// only when the layout, the document or the scroll changed.
    fn release_lazy_images(&mut self) {
        let held = self.shown.images.lazy_held();
        if held.is_empty() || self.shown.made {
            return;
        }
        let (scroll_y, _) = self.drawn_offsets();
        let on = (
            self.layout_runs,
            self.shown.document.version(),
            self.drawn_at((0, 0), scroll_y),
        );
        if self.lazy_on.as_ref() == Some(&on) {
            return;
        }
        self.lazy_on = Some(on);
        let measured = self.measure(&held);
        let (width, height) = (self.viewport.0 as f32, self.viewport.1 as f32);
        let margin = image_store::LAZY_IMAGE_MARGIN;
        let near: Vec<NodeId> = measured
            .into_iter()
            .filter(|(_, at)| {
                let [x, y, w, h] = at.bounds;
                x <= width + margin && x + w >= -margin && y <= height + margin && y + h >= -margin
            })
            .map(|(node, _)| node)
            .collect();
        if near.is_empty() {
            return;
        }
        self.shown.images.release_lazy(near);
        self.request_images();
    }

    // ---- Resize and intersection observers (gap batch A, D45) --------------

    /// Measures what the shown document's resize and intersection
    /// observers watch, from the frame just laid out, and gives their
    /// realm the entries that makes.
    fn observe_layout(&mut self, now: Duration) {
        if !self.scripts_run() || self.shown.made || !self.shown.scripts.layout_observing() {
            return;
        }
        let targets = self.shown.scripts.layout_targets();
        // Measured again only when what the observations read could have
        // changed (2c, 2026-11-26: plex's 277 observed placeholders were
        // measured, a walk of the whole page, at each spinner's frame).
        let (scroll_y, _) = self.drawn_offsets();
        let on = ObservedOn {
            generation: self.shown.scripts.layout_generation(),
            layouts: self.layout_runs,
            version: self.shown.document.version(),
            at: self.drawn_at((0, 0), scroll_y),
            hidden: self.hidden,
        };
        let moved = std::mem::take(&mut self.moved_since_observed);
        let reached = !moved.is_empty() && {
            let document = &self.shown.document;
            targets.iter().any(|&target| {
                moved.contains(&target)
                    || document
                        .flat_ancestors(target)
                        .any(|around| moved.contains(&around))
            })
        };
        if !self.frame.is_frame() && !reached && self.observed_on.as_ref() == Some(&on) {
            return;
        }
        self.observed_on = Some(on);
        let measured = self.measure(&targets);
        // The targets in contents an element skips (`content-visibility`,
        // gap batch H): each flat ancestor's answer remembered, so that
        // the targets' walks up meet each node once (G253).
        let skipped: HashSet<NodeId> = match self.shown.styled.as_ref() {
            Some(styled) => {
                let document = &self.shown.document;
                let skips = |node: NodeId| {
                    styled
                        .styles
                        .get(node)
                        .is_some_and(|style| style.skips_contents())
                };
                // Whether a node's flat ancestors skip what is under them.
                let mut under: HashMap<NodeId, bool> = HashMap::new();
                let mut skipped_under = |node: NodeId| {
                    let mut path = Vec::new();
                    let mut at = document.flat_parent(node);
                    let mut found = false;
                    while let Some(here) = at {
                        if let Some(&known) = under.get(&here) {
                            found = known || skips(here);
                            break;
                        }
                        path.push(here);
                        at = document.flat_parent(here);
                    }
                    for &on in path.iter().rev() {
                        under.insert(on, found);
                        found = found || skips(on);
                    }
                    found
                };
                targets
                    .iter()
                    .copied()
                    .filter(|&target| skipped_under(target))
                    .collect()
            }
            None => HashSet::new(),
        };
        let origin = self
            .shown
            .scripts
            .origin()
            .map_or(Duration::ZERO, |origin| origin.at);
        let time = now.saturating_sub(origin).as_secs_f64() * 1000.0;
        let viewport = (self.viewport.0 as f32, self.viewport.1 as f32);
        let scale = self.scale;
        let ready = self.ready_state();
        let window = self.window_env();
        let shown = &mut self.shown;
        let mut lent = scripts::Lent {
            document: &mut shown.document,
            frames: Some(&mut shown.frames),
            images: Some(&mut shown.images),
            animations: Some(shown.animations.get_mut()),
            styled: Some(&mut shown.styled),
            page: &mut shown.page,
            parser: shown.parsing.as_mut().map(|parsing| &mut parsing.load),
            network: &mut self.network,
            ready,
            window,
        };
        shown
            .scripts
            .observe_layout(&mut lent, (&measured, &skipped), viewport, scale, time);
        self.scripts_ran();
    }

    /// Each of `targets` as the frame laid it out (D45): its border box's
    /// size, border and padding, its bounds in viewport coordinates
    /// through the transforms around it, and the clips around it; from
    /// one walk of the whole paint order, not only what is in view. An
    /// element with no box is not there.
    /// The elements the frame's animations restyle, as what they draw
    /// reaches: each one the animations give something new and what
    /// inherits from it, the outer `<svg>` for what is drawn within one;
    /// `None` past [`MAX_UNSEEN_TARGETS`].
    fn unseen_targets(&self) -> Option<HashSet<NodeId>> {
        let document = &self.shown.document;
        let mut targets = HashSet::new();
        for &node in &self.shown.animated {
            if !document.contains(node) {
                continue;
            }
            if in_svg_content(document, node) {
                let outer = document
                    .ancestors(node)
                    .find(|&n| layout::is_outer_svg(document, n))?;
                targets.insert(outer);
            } else {
                targets.extend(
                    document
                        .flat_subtree(node)
                        .into_iter()
                        .filter(|&n| document.is_element(n)),
                );
            }
            if targets.len() > MAX_UNSEEN_TARGETS {
                return None;
            }
        }
        Some(targets)
    }

    /// Whether nothing `targets` draw, at the layout and styles now, is
    /// in the viewport: each has no box, or its boxes through the
    /// transforms around them, with what overflows them and what their
    /// shadows and outlines reach, lie outside it. A filter is taken as
    /// reaching it.
    fn unseen(&mut self, targets: &HashSet<NodeId>) -> bool {
        let measured = self.measure(targets);
        let (width, height) = (self.viewport.0 as f32, self.viewport.1 as f32);
        let (Some(cached), Some(styled)) = (self.shown.layout.as_ref(), self.shown.styled.as_ref())
        else {
            return false;
        };
        use style::selector_matching::PseudoElement::{After, Before};
        for (node, at) in &measured {
            let styles = &styled.styles;
            let mut reach = 0.0f32;
            let own = styles.shared(*node).into_iter();
            let pseudos = [Before, After]
                .into_iter()
                .filter_map(|p| styles.pseudo_shared(*node, p));
            for style in own.chain(pseudos) {
                match ink_reach(style) {
                    Some(r) => reach = reach.max(r),
                    None => return false,
                }
            }
            if let Some(f) = fragment_of(&cached.layout.roots, *node) {
                let [across, down] = geometry::overflow(f);
                reach += across.max(down).max(geometry::overflow_left(f));
            }
            let [x, y, w, h] = at.bounds;
            let (sw, sh) = at.size;
            let scale = [w / sw.max(f32::EPSILON), h / sh.max(f32::EPSILON), 1.0]
                .into_iter()
                .filter(|s| s.is_finite())
                .fold(1.0, f32::max);
            let m = reach * scale;
            if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) {
                return false;
            }
            if x - m < width && x + w + m > 0.0 && y - m < height && y + h + m > 0.0 {
                return false;
            }
        }
        true
    }

    /// What a frame drawn now is drawn at ([`DrawnAt`]).
    fn drawn_at(&self, raster: (u32, u32), scroll_y: f32) -> DrawnAt {
        let mut elements: Vec<(u64, u32, u32)> = self
            .shown
            .element_scroll
            .iter()
            .map(|(node, scroll)| {
                (
                    node.to_bits(),
                    scroll.y.round().to_bits(),
                    scroll.x.round().to_bits(),
                )
            })
            .collect();
        elements.sort_unstable();
        DrawnAt {
            raster,
            viewport: self.viewport,
            scale: self.scale.to_bits(),
            scroll: (scroll_y.to_bits(), self.shown.scroll_x.round().to_bits()),
            elements,
        }
    }

    fn measure(&mut self, targets: &HashSet<NodeId>) -> HashMap<NodeId, scripts::Measured> {
        let (width, height) = self.viewport;
        if targets.is_empty() || width == 0 {
            return HashMap::new();
        }
        let (scroll_y, offsets) = self.drawn_offsets();
        let viewport = Viewport {
            width: width as f32,
            height: height as f32,
            scroll_y,
        };
        #[cfg(test)]
        {
            self.walks.0 += 1;
        }
        let layout = self.layout(width as f32);
        geometry::measure(layout, viewport, &offsets, targets)
    }

    // ---- Hit testing (M9.4) -------------------------------------------------

    /// The node under the viewport point `(x, y)` at the current scroll
    /// offset: the last fragment in paint order whose box contains the
    /// point (a text fragment's box is its line, and answers with its
    /// containing element; an anonymous box's with the element it
    /// names, or the document node at the top level). Content clipped
    /// away by an ancestor's `overflow` is not hit. `None` over nothing
    /// — the viewport background, or the scrollbar, which the shell
    /// checks first.
    pub fn hit_test(&mut self, x: f32, y: f32) -> Option<NodeId> {
        self.hit(x, y).map(|(node, _)| node)
    }

    /// The element under the viewport point and the clipping boxes
    /// around it, outermost first (the box itself last, when the point
    /// is inside its padding box): what [`Engine::hit_test`] answers
    /// with and what the wheel chains through (M10.5).
    ///
    /// The steps of [`paint_order`] are read in paint order and the last
    /// one under the point wins (M11): a box's or a text's step counts
    /// when its rectangle holds the point and so does the innermost clip
    /// in force, since content clipped away is not hit. The steps are
    /// in viewport coordinates with every scroll offset applied, so the
    /// point is compared as it is — inside a group (M19), the point
    /// mapped by the inverse of the group's matrix, the inverses
    /// composing from the outside in, since the steps inside are in the
    /// group's own coordinates; a group whose matrix cannot be inverted,
    /// or that maps the point behind its eye, is passed over whole. A
    /// scrollbar step is passed over: the bar is an indicator over its
    /// container, not a control.
    fn hit(&mut self, x: f32, y: f32) -> Option<(NodeId, Vec<NodeId>)> {
        let (width, height) = self.viewport;
        if width == 0 || !x.is_finite() || !y.is_finite() {
            return None;
        }
        // Laid out first: the key is of the layout the answer is made on.
        self.layout(width as f32);
        let (scroll_y, offsets) = self.drawn_offsets();
        let key = HitKey {
            point: (x.to_bits(), y.to_bits()),
            version: self.shown.document.version(),
            layouts: (self.layout_runs, self.layouts_kept),
            at: self.drawn_at((0, 0), scroll_y),
        };
        if let Some((known, answer)) = &self.hit_memo
            && *known == key
        {
            return answer.clone();
        }
        let viewport = Viewport {
            width: width as f32,
            height: height as f32,
            scroll_y,
        };
        #[cfg(test)]
        {
            self.walks.1 += 1;
        }
        let layout = self.layout(width as f32);
        let (mut hit, in_svg, _) = geometry::hit(layout, viewport, &offsets, x, y);
        // A point on an outer `<svg>` hits the shape under it (M32), or
        // the svg.
        if let (Some((node, _)), Some((svg, (x, y), (w, h)))) = (&mut hit, in_svg)
            && *node == svg
            && let Some(tree) = self.svg_tree(svg, (w, h))
            && let Some(shape) = tree.hit(f64::from(x), f64::from(y))
        {
            *node = shape;
        }
        self.hit_memo = Some((key, hit.clone()));
        hit
    }

    /// The render tree of the outer `<svg>` `node` for a viewport `size`
    /// CSS pixels big (M32), as the document and its styles stand: built
    /// again when either has changed, or the size.
    fn svg_tree(&mut self, node: NodeId, size: (f32, f32)) -> Option<Arc<svg::Tree>> {
        self.svg_trees(&[(node, size)]);
        self.shown
            .svgs
            .get(&node)
            .map(|drawing| Arc::clone(&drawing.tree))
    }

    /// [`Engine::svg_tree`] of each of `wanted`, those that read
    /// something that changed, or whose size did, built again under one
    /// recascade: a page of thousands of icons (the site sweep's reddit)
    /// made one for each, over its whole sheets, at every frame its
    /// document changed. A tree reads the elements of its subtree, those
    /// its references found and theirs, and the root element; their
    /// styles, the cascade, the fonts and the viewport (2026-12-10:
    /// GitHub's, every one built again at every frame that an animation
    /// in one of them changed).
    fn svg_trees(&mut self, wanted: &[(NodeId, (f32, f32))]) {
        self.cached_styles();
        let key: SvgKey = (
            self.style_runs,
            scripts::fonts_key(Some(self.document_fonts())),
            self.viewport,
        );
        let (stale, kept): (SvgsWanted, SvgsWanted) =
            wanted.iter().copied().partition(|(node, size)| {
                self.shown.svgs.get(node).is_none_or(|drawing| {
                    !drawing.fresh || drawing.key != key || drawing.size != *size
                })
            });
        let kept = if CHECK_KEPT_SVG_TREES {
            kept
        } else {
            Vec::new()
        };
        if stale.is_empty() && kept.is_empty() {
            return;
        }
        type Built = (NodeId, (f32, f32), Arc<svg::Tree>, svg::Reads);
        let built: Vec<Built> = {
            let Some(styled) = self.shown.styled.as_ref() else {
                return;
            };
            let styles = &styled.styles;
            let fonts = FontMeasurer(crate::web_fonts::fonts_of(
                self.shown.web_fonts.as_ref(),
                &self.layout_fonts,
            ));
            let context = cascade_context(
                self.viewport,
                &fonts,
                &self.shown.page,
                self.media(self.viewport),
                &self.shown.animations,
                self.frame_margins,
            );
            let recascade =
                self.shown
                    .stylesheets
                    .recascader(&self.shown.document, styles, &context);
            let context = svg::Context {
                document: &self.shown.document,
                styles,
                recascade: Some(&recascade),
                fonts: Some(&self.layout_fonts),
            };
            for &(node, size) in &kept {
                let tree = svg::build(context, node, f64::from(size.0), f64::from(size.1));
                let drawing = &self.shown.svgs[&node];
                assert!(
                    *drawing.tree == tree,
                    "the tree of the svg {node:?} was kept, and it read something that changed"
                );
            }
            if stale.is_empty() {
                return;
            }
            self.svg_recascades += 1;
            self.svg_builds += stale.len() as u64;
            stale
                .into_iter()
                .map(|(node, size)| {
                    let (tree, reads) =
                        svg::build_reading(context, node, f64::from(size.0), f64::from(size.1));
                    (node, size, Arc::new(tree), reads)
                })
                .collect()
        };
        for (node, size, tree, reads) in built {
            // Built again the same, as it is whenever something else on
            // the page changed (2026-12-08: GitHub's four illustrations,
            // the same pixels drawn again at each of 389 frames, six
            // seconds of its paint): its drawing stands. What it is drawn
            // from, its colours (`currentColor` among them), paints,
            // geometry and size, are the tree's; the raster's size is
            // checked as it is drawn.
            if let Some(drawing) = self.shown.svgs.get_mut(&node)
                && drawing.size == size
                && *drawing.tree == *tree
            {
                drawing.key = key;
                drawing.fresh = true;
                drawing.reads = reads;
                continue;
            }
            let (previous, prefix) = match self.shown.svgs.get_mut(&node) {
                Some(drawing) => (
                    match &drawing.drawn {
                        Some(drawn) => Some((drawn.clone(), Arc::clone(&drawing.tree))),
                        None => drawing.previous.take(),
                    },
                    drawing.prefix.take(),
                ),
                None => (None, None),
            };
            self.shown.svgs.insert(
                node,
                SvgDrawing {
                    key,
                    size,
                    fresh: true,
                    reads,
                    tree,
                    drawn: None,
                    previous,
                    prefix,
                },
            );
        }
    }

    /// Marks the trees that read any of `nodes`, elements restyled or
    /// changed, as stale: an element of a tree's subtree, or one its
    /// references found or in one. The root element's font size, which
    /// a tree's `rem`s are of, is the cascade's: one that changed
    /// cascades the document whole, a cascade the key counts.
    fn svgs_touched(&mut self, nodes: impl IntoIterator<Item = NodeId>) {
        let svgs = &mut self.shown.svgs;
        if svgs.is_empty() {
            return;
        }
        let document = &self.shown.document;
        let targets: HashSet<NodeId> = svgs
            .values()
            .flat_map(|drawing| drawing.reads.targets.iter().copied())
            .collect();
        for node in nodes {
            let mut at = Some(node);
            while let Some(n) = at {
                if let Some(drawing) = svgs.get_mut(&n) {
                    drawing.fresh = false;
                }
                if targets.contains(&n) {
                    for drawing in svgs.values_mut() {
                        if drawing.reads.targets.contains(&n) {
                            drawing.fresh = false;
                        }
                    }
                }
                at = document.parent(n);
            }
        }
    }

    /// Marks the trees that `changes`, the document's, can change as
    /// stale: those of the elements they changed ([`Engine::svgs_touched`]),
    /// those that looked up an id another element now has or one has no
    /// more, and those whose references found an element now taken out.
    fn svgs_changed(&mut self, changes: &[Change]) {
        if self.shown.svgs.is_empty() {
            return;
        }
        let mut touched = Vec::new();
        let mut ids: Vec<&str> = Vec::new();
        let mut removed = Vec::new();
        let document = &self.shown.document;
        for change in changes {
            match change {
                Change::Inserted { parent, child } | Change::Moved { parent, child } => {
                    touched.push(*parent);
                    if document.contains(*child) {
                        ids.extend(
                            document
                                .subtree(*child)
                                .filter_map(|node| document.attr(node, "id")),
                        );
                    }
                }
                Change::Removed { parent, child, .. } => {
                    touched.push(*parent);
                    removed.push(*child);
                }
                Change::AttributeChanged { element, name, old } => {
                    touched.push(*element);
                    if name == "id" {
                        ids.extend(old.as_deref());
                        ids.extend(document.attr(*element, "id"));
                    }
                }
                Change::TextChanged { node } | Change::FlatTree { node } => touched.push(*node),
                Change::StateChanged { element, .. } | Change::ControlChanged { element } => {
                    touched.push(*element);
                }
                Change::Everything => {
                    for drawing in self.shown.svgs.values_mut() {
                        drawing.fresh = false;
                    }
                    return;
                }
            }
        }
        for drawing in self.shown.svgs.values_mut() {
            let named = ids
                .iter()
                .any(|id| drawing.reads.ids.iter().any(|read| read == id));
            // A target taken out, or in what was taken out: its chain of
            // parents ends at what was.
            let out = !removed.is_empty()
                && drawing.reads.targets.iter().any(|&target| {
                    std::iter::successors(Some(target), |&n| document.parent(n))
                        .any(|n| removed.contains(&n))
                });
            if named || out {
                drawing.fresh = false;
            }
        }
        self.svgs_touched(touched);
    }

    /// The drawing of the outer `<svg>` `node` placed `place` CSS pixels
    /// big and landing on `drawn` raster pixels (M32): its frame and its
    /// pixels, drawn again when its tree or the size has changed.
    fn svg_pixels(
        &mut self,
        node: NodeId,
        place: (f32, f32),
        drawn: (f32, f32),
    ) -> Option<(u32, Arc<images::Image>)> {
        let tree = self.svg_tree(node, place)?;
        let raster = svg_raster_size(drawn);
        let painted = self.shown.svgs_painted;
        let drawing = self.shown.svgs.get_mut(&node)?;
        if let Some((size, frame, pixels)) = &drawing.drawn
            && *size == raster
        {
            return Some((*frame, Arc::clone(pixels)));
        }
        let mut bitmap = canvas::Canvas::new(raster.0, raster.1, false);
        let base = canvas::Matrix::new(
            f64::from(raster.0) / f64::from(place.0.max(f32::EPSILON)),
            0.0,
            0.0,
            f64::from(raster.1) / f64::from(place.1.max(f32::EPSILON)),
            0.0,
            0.0,
        );
        // Drawn from the prefix kept, where the tree's first children
        // are those it was drawn from, the rest alone (2026-12-10,
        // GitHub: two illustrations drawn whole at every frame, a stroke
        // of 80 ms among them, for eight squares fading at their end).
        let from = drawing.prefix.as_ref().filter(|kept| {
            kept.raster == raster
                && kept.base == base
                && svg::first_change(&kept.tree, &tree).is_none_or(|at| at >= kept.prefix.count)
        });
        // Kept anew as it stands before the first child that changed
        // since the drawing before, where that is after where it starts.
        let keep = drawing
            .previous
            .as_ref()
            .and_then(|(_, old)| svg::first_change(old, &tree))
            .filter(|_| u64::from(raster.0) * u64::from(raster.1) * 4 <= MAX_SVG_PREFIX_RASTER)
            .unwrap_or(0);
        let drew = svg::draw_with(
            &tree,
            &mut bitmap,
            &base,
            from.map(|kept| &*kept.prefix),
            keep,
        );
        let after = drew.from;
        let kept_new = drew.kept.is_some();
        match drew.kept {
            Some(prefix) => {
                drawing.prefix = Some(SvgPrefix {
                    prefix: Arc::new(prefix),
                    tree: Arc::clone(&tree),
                    raster,
                    base,
                    used: painted,
                });
            }
            None if after => {
                if let Some(kept) = &mut drawing.prefix {
                    kept.used = painted;
                }
            }
            None => drawing.prefix = None,
        }
        self.svg_draws += 1;
        self.svg_prefix_draws += u64::from(after);
        let pixels = bitmap.snapshot()?;
        if after && CHECK_SVG_PREFIXES {
            let whole = svg_drawn(&tree, &base, raster)?;
            assert!(
                whole == pixels,
                "the drawing of the svg {node:?} drawn from its kept prefix differs from it drawn whole"
            );
        }
        // The same pixels as the drawing before: its frame still.
        if let Some((previous, _)) = drawing.previous.take()
            && previous.0 == raster
            && previous.2 == pixels
        {
            let (frame, pixels) = (previous.1, Arc::clone(&previous.2));
            drawing.drawn = Some(previous);
            if kept_new {
                self.let_go_svg_prefixes(node, MAX_SVG_PREFIX_BYTES);
            }
            return Some((frame, pixels));
        }
        let frame = SVG_FRAMES
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .wrapping_add(1);
        drawing.drawn = Some((raster, frame, Arc::clone(&pixels)));
        if kept_new {
            self.let_go_svg_prefixes(node, MAX_SVG_PREFIX_BYTES);
        }
        Some((frame, pixels))
    }

    /// Lets go of the kept prefixes past `most` bytes in all, the least
    /// lately drawn from first, `keep`'s last.
    fn let_go_svg_prefixes(&mut self, keep: NodeId, most: usize) {
        let svgs = &mut self.shown.svgs;
        let mut total: usize = svgs
            .values()
            .filter_map(|drawing| drawing.prefix.as_ref())
            .map(|kept| kept.prefix.len())
            .sum();
        while total > most {
            let Some((&node, _)) = svgs
                .iter()
                .filter_map(|(node, drawing)| Some((node, drawing.prefix.as_ref()?)))
                .min_by_key(|(node, kept)| (**node == keep, kept.used))
            else {
                return;
            };
            if let Some(kept) = svgs
                .get_mut(&node)
                .and_then(|drawing| drawing.prefix.take())
            {
                total -= kept.prefix.len();
            }
        }
    }

    /// The link under the viewport point, if any (M9.4, M15): the
    /// nearest `<a>` with an `href` at or above the element there, and
    /// the URL its `href` parses to against the document's base URL,
    /// with the document's encoding, as HTML's "follow the hyperlink"
    /// parses it. An `href` that does not parse is no link to follow.
    pub fn link_at(&mut self, x: f32, y: f32) -> Option<Link> {
        if let Some((node, fx, fy)) = self.frame_under(x, y) {
            return self.frame_engine(node)?.link_at(fx, fy);
        }
        let hit = self.hit_test(x, y)?;
        let document = &self.shown.document;
        let (node, href) = std::iter::successors(Some(hit), |&node| document.parent_element(node))
            .find_map(|node| {
                (document.tag(node) == Some("a"))
                    .then(|| document.attr(node, "href").map(|href| (node, href)))
                    .flatten()
            })?;
        let url = self.shown.page.resolve(document, href)?;
        Some(Link {
            page: self.shown.page.id(),
            node,
            url,
        })
    }

    /// Scrolls to the goal of a navigation within the document shown at
    /// once, when a frame has given it a viewport, as HTML's "scroll to
    /// the fragment" and "restore persisted state" do within the
    /// navigation: what runs before the next frame (its `popstate` and
    /// `hashchange`) reads the position. The next frames apply it again
    /// until the load is over.
    fn scroll_now(&mut self) {
        if self.viewport.0 == 0 {
            return;
        }
        let Some(goal) = self.goal.clone() else {
            return;
        };
        let from = self.shown.scroll_y;
        self.scroll_to_goal(&goal);
        // The root's `scroll-behavior: smooth` makes it a smooth scroll
        // (CSSOM View's "perform a scroll"): from where it was, over the
        // frames to come, with no goal to snap to.
        if self.shown.scroll_y != from && self.root_scrolls_smoothly() {
            self.shown.scroll_y = from;
            self.goal = None;
            self.changed = true;
            self.settle_scrolls();
        }
    }

    /// Whether the document element's `scroll-behavior` is `smooth`,
    /// which the viewport's scrolls follow.
    fn root_scrolls_smoothly(&mut self) -> bool {
        let Some(root) = self.shown.document.document_element() else {
            return false;
        };
        self.cached_styles()
            .get(root)
            .is_some_and(|style| style.effects().scroll_behavior_smooth)
    }

    /// Scrolls to `goal`, at once: an entry's saved offset, or the part
    /// of the document a fragment indicates.
    fn scroll_to_goal(&mut self, goal: &ScrollGoal) {
        match goal {
            ScrollGoal::Offset(y) => {
                let y = y.clamp(0.0, self.max_scroll());
                self.shown.scroll_y = y;
                self.shown.scroll_target = y;
            }
            ScrollGoal::Fragment(fragment) => {
                match indicated_part(&self.shown.document, fragment) {
                    Some(Indicated::Top) => {
                        self.shown.scroll_y = 0.0;
                        self.shown.scroll_target = 0.0;
                    }
                    Some(Indicated::Element(node)) => self.reveal(node, Reveal::Fragment(false)),
                    None => {}
                }
            }
        }
    }

    /// Scrolls `node` into view as CSSOM View's "scroll a target into
    /// view" does (section 7.1), as the scripts' host does for
    /// `scrollIntoView`: each scroll container around it, innermost
    /// first, then the viewport, so that its border box, grown by its
    /// `scroll-margin`, is where `how` puts it in the scrollport less the
    /// container's `scroll-padding` (the root's for the viewport). A
    /// container that snaps comes to rest on its snap positions, the
    /// areas of `node` and of what holds it preferred there (CSS Scroll
    /// Snap 1). An element with no box is not scrolled to.
    fn reveal(&mut self, node: NodeId, how: Reveal) {
        let (width, height) = self.viewport;
        if width == 0 {
            return;
        }
        let document = &self.shown.document;
        let root = document.document_element();
        let body = root.and_then(|r| {
            document
                .element_children(r)
                .find(|&c| document.tag(c) == Some("body"))
        });
        let around: Vec<NodeId> = document
            .flat_ancestors(node)
            .filter(|&a| document.is_element(a))
            .collect();
        let prefer_target = scroll_snap::chain(document, Some(node));
        let focus = scroll_snap::chain(document, document.focused());
        let (scroll_y, offsets) = self.drawn_offsets();
        self.layout(width as f32);
        let Some(cached) = self.shown.layout.as_ref() else {
            return;
        };
        let layout = &cached.layout;
        let document = &self.shown.document;
        // The root's overflow is the viewport's (css-overflow-3 section
        // 3.3), and so is the body's when the root's is `visible`.
        let root_visible = root.is_some_and(|r| {
            fragment_of(&layout.roots, r).is_none_or(|f| f.style.overflow() == Overflow::Visible)
        });
        let containers: Vec<NodeId> = around
            .into_iter()
            .filter(|&a| {
                Some(a) != root
                    && !(root_visible && Some(a) == body)
                    && fragment_of(&layout.roots, a)
                        .is_some_and(|f| f.clips() && f.style.overflow().scrolls())
            })
            .collect();
        let mut targets: HashSet<NodeId> = containers.iter().copied().collect();
        targets.insert(node);
        let viewport = Viewport {
            width: width as f32,
            height: height as f32,
            scroll_y,
        };
        let measured = geometry::measure(layout, viewport, &offsets, &targets);
        let Some(m) = measured.get(&node) else {
            return;
        };
        let snappers = scroll_snap::snap_containers(layout, (width as f32, height as f32));
        let styles = |node: NodeId| fragment_of(&layout.roots, node).map(|f| f.style.clone());
        let margin = styles(node).map_or([0.0; 4], |s| s.effects().scroll_margin);
        // The target's border box in viewport coordinates, moved as each
        // scroll moves it and cut to the scrollport of each scroll
        // container it is scrolled in, grown by its `scroll-margin` in
        // each, as the scripts' host carries it.
        let mut element = m.bounds;
        // Each container, its padding box and its style.
        type Port = (Option<NodeId>, [f32; 4], Option<Arc<style::ComputedStyle>>);
        let mut ports: Vec<Port> = Vec::new();
        for &c in &containers {
            let Some(cm) = measured.get(&c) else {
                continue;
            };
            let [top, right, bottom, left] = cm.border;
            ports.push((
                Some(c),
                [
                    cm.bounds[0] + left,
                    cm.bounds[1] + top,
                    (cm.bounds[2] - left - right).max(0.0),
                    (cm.bounds[3] - top - bottom).max(0.0),
                ],
                styles(c),
            ));
        }
        ports.push((
            None,
            [0.0, 0.0, width as f32, height as f32],
            root.and_then(styles),
        ));
        let mut moves = Vec::new();
        let mut snapped = Vec::new();
        for (container, scrollport, style) in ports {
            let target = [
                element[0] - margin[3],
                element[1] - margin[0],
                element[2] + margin[1] + margin[3],
                element[3] + margin[0] + margin[2],
            ];
            let port = scrollport;
            // The scrollport less its `scroll-padding`; a sticky box's own
            // place is where it sticks, which no padding moves.
            let stuck = std::iter::once(node)
                .chain(document.flat_ancestors(node))
                .take_while(|&a| Some(a) != container)
                .any(|a| {
                    fragment_of(&layout.roots, a)
                        .is_some_and(|f| f.style.position == style::computed::Position::Sticky)
                });
            let padding = style
                .as_ref()
                .filter(|_| !stuck)
                .map(|s| s.effects().scroll_padding.clone());
            let side = |i: usize, size: f32| {
                padding
                    .as_ref()
                    .map_or(0.0, |p| p[i].resolve(size, 0.0).max(0.0))
            };
            let pad = [
                side(0, port[3]),
                side(1, port[2]),
                side(2, port[3]),
                side(3, port[2]),
            ];
            let port = [
                port[0] + pad[3],
                port[1] + pad[0],
                (port[2] - pad[1] - pad[3]).max(0.0),
                (port[3] - pad[0] - pad[2]).max(0.0),
            ];
            let (now, (min_x, max_x), max_y) = match container {
                None => (
                    (self.shown.scroll_x, self.shown.scroll_y),
                    (
                        0.0,
                        crate::scroll_state::viewport_max(layout, (width as f32, height as f32)).0,
                    ),
                    crate::scroll_state::viewport_max(layout, (width as f32, height as f32)).1,
                ),
                Some(c) => {
                    let f = fragment_of(&layout.roots, c);
                    (
                        self.shown
                            .element_scroll
                            .get(&c)
                            .map_or((0.0, 0.0), |s| (s.x, s.y)),
                        f.map_or((0.0, 0.0), geometry::scroll_range_x),
                        f.map_or(0.0, |f| f.max_scroll()),
                    )
                }
            };
            let (block, inline) = match how {
                Reveal::Fragment(_) => (Align::Start, Align::Nearest),
                Reveal::IfNeeded => (Align::IfNeeded, Align::IfNeeded),
            };
            let mut y =
                (now.1 + block.delta((target[1], target[3]), (port[1], port[3]))).clamp(0.0, max_y);
            let mut x = (now.0 + inline.delta((target[0], target[2]), (port[0], port[2])))
                .clamp(min_x, max_x);
            if let Some(snapping) = snappers.iter().find(|c| c.scroller == container) {
                let prefer = scroll_snap::Prefer {
                    target: &prefer_target,
                    focus: &focus,
                };
                let ((sx, sy), areas) = snapping.select((x, y), now, [0, 0], &prefer);
                (x, y) = (sx, sy);
                snapped.push((container, scroll_snap::Snap { areas, at: (x, y) }));
            }
            element[0] -= x - now.0;
            element[1] -= y - now.1;
            let left = element[0].max(scrollport[0]);
            let top = element[1].max(scrollport[1]);
            let right = (element[0] + element[2]).min(scrollport[0] + scrollport[2]);
            let bottom = (element[1] + element[3]).min(scrollport[1] + scrollport[3]);
            element = [left, top, (right - left).max(0.0), (bottom - top).max(0.0)];
            let smooth = match how {
                Reveal::Fragment(smooth) => {
                    smooth && style.is_some_and(|s| s.effects().scroll_behavior_smooth)
                }
                Reveal::IfNeeded => false,
            };
            if (x, y) != now {
                moves.push((container, (x, y), smooth));
            }
        }
        self.shown.snaps.extend(snapped);
        // Moved as a fragment's goal moves it, which a later layout may
        // move again: no user's scroll, which would give the goal up.
        // The targets are written unclamped: the frame's clamp of every
        // offset and target to its range, after each layout and before
        // paint, keeps them in it (G252).
        let smoothly = !self.preferences.reduced_motion;
        for (container, (x, y), smooth) in moves {
            self.shown.moved.insert(container);
            self.changed = true;
            let at_once = !(smooth && smoothly);
            match container {
                None => {
                    let shown = &mut self.shown;
                    (shown.scroll_target_x, shown.scroll_target) = (x, y);
                    if at_once {
                        (shown.scroll_x, shown.scroll_y) = (x, y);
                    }
                }
                Some(c) => {
                    let scroll = self.shown.element_scroll.entry(c).or_default();
                    (scroll.target_x, scroll.target) = (x, y);
                    if at_once {
                        (scroll.x, scroll.y) = (x, y);
                    }
                }
            }
        }
    }
}

/// Whether `node` is in the document's tree: its ancestors reach the
/// document node. A node removed stays valid, detached.
fn connected(document: &Document, node: NodeId) -> bool {
    document.contains(node)
        && std::iter::successors(Some(node), |&node| document.parent(node)).last()
            == Some(document.root())
}

/// HTML's "select the indicated part" for a document at a URL whose
/// fragment is `fragment`: the top of the document for an empty one;
/// else the first element in tree order whose ID is the fragment, or
/// the first `a` whose `name` is; else the same two for the fragment
/// percent-decoded and decoded as UTF-8; else the top of the document
/// for `top` in any case; else nothing.
fn indicated_part(document: &Document, fragment: &str) -> Option<Indicated> {
    if fragment.is_empty() {
        return Some(Indicated::Top);
    }
    if let Some(element) = potential_indicated_element(document, fragment) {
        return Some(Indicated::Element(element));
    }
    let decoded =
        String::from_utf8_lossy(&net::url::percent_decode(fragment.as_bytes())).into_owned();
    if let Some(element) = potential_indicated_element(document, &decoded) {
        return Some(Indicated::Element(element));
    }
    decoded
        .eq_ignore_ascii_case("top")
        .then_some(Indicated::Top)
}

/// HTML's "find a potential indicated element": the first element in
/// tree order whose ID is `fragment`, else the first `a` whose `name`
/// is.
fn potential_indicated_element(document: &Document, fragment: &str) -> Option<NodeId> {
    let root = document.root();
    document
        .subtree(root)
        .find(|&node| document.is_element(node) && document.attr(node, "id") == Some(fragment))
        .or_else(|| {
            document.subtree(root).find(|&node| {
                document.tag(node) == Some("a") && document.attr(node, "name") == Some(fragment)
            })
        })
}

/// Why a page whose URL's scheme is `source` may not navigate to `url`
/// (docs/design/navigation.md, "Links"; M25 for scripts): `http:`,
/// `https:` and `about:blank` from any page, `file:` from a `file:` page,
/// other `about:` pages from a page the browser `made`, `data:` from
/// none, and no scheme another program would open; `None` when it may.
/// `javascript:` is its caller's.
fn refusal(url: &Url, source: Option<&str>, made: bool, framed: bool) -> Option<String> {
    match url.scheme() {
        "http" | "https" => None,
        // A frame's document may be a data: one; the top's never, as the
        // reference browser refuses a page's navigation of the top to one.
        "data" if framed => None,
        "about" if url.path_str() == "blank" => None,
        "about" if made => None,
        "about" => Some("This page may not open the browser's own pages".to_owned()),
        "file" if source == Some("file") => None,
        "file" => Some("This page may not open files on this computer".to_owned()),
        "data" => Some(
            "This page may not open a data: address; type it into the address field to open it"
                .to_owned(),
        ),
        scheme => Some(format!(
            "{scheme}: links open in another program, which this version cannot do"
        )),
    }
}

/// The document HTML `source` parses to, or an empty one if the parser
/// refuses it.
pub(crate) fn parsed_or_empty(source: &str) -> Document {
    html::parse_document(source)
        .map_or_else(|_| Document::new(), |parsed| Document::from_node(&parsed))
}

/// What the layout's observers last measured their targets on: what is
/// observed, the layouts run, the document's version, the scroll offsets
/// as drawn, and whether the document was hidden.
#[derive(Debug, Clone, PartialEq)]
struct ObservedOn {
    generation: u64,
    layouts: u64,
    version: u64,
    at: DrawnAt,
    hidden: bool,
}

/// A test's container sizes in place of a layout's own, from them.
#[cfg(test)]
pub(crate) type ContainerSizesGiven =
    Box<dyn FnMut(style::container::ContainerSizes) -> style::container::ContainerSizes>;

/// What the media queries' answers are made from: the medium, the
/// viewport, the document's version, the sheets' generation, and how many
/// whole cascades there were.
type MediaKey = (style::media::Media, (u32, u32), u64, u64, u64);

/// A hit test's answer: the element under the point and the clipping
/// boxes around it, outermost first.
type Hit = Option<(NodeId, Vec<NodeId>)>;

/// What a hit test's answer was made on: the point, the document's
/// version, the layouts run and kept (a composite patch moves boxes
/// without a layout run), and the scroll offsets as drawn.
#[derive(Debug, Clone, PartialEq)]
struct HitKey {
    point: (u32, u32),
    version: u64,
    layouts: (u64, u64),
    at: DrawnAt,
}

/// The box fragment of the element `node`, if it has one of its own: a
/// box its `::before` or `::after` generated is not (M16).
/// What a frame was drawn at, the pixels a frame at the same show when
/// nothing in view changed: the raster's size, the viewport's, the
/// display's scale and the scroll offsets, rounded as drawn.
#[derive(Debug, Clone, PartialEq)]
struct DrawnAt {
    raster: (u32, u32),
    viewport: (u32, u32),
    scale: u32,
    scroll: (u32, u32),
    elements: Vec<(u64, u32, u32)>,
}

/// The most elements a frame's animations may reach for it to be told
/// unseen: past them it is painted, as any frame.
const MAX_UNSEEN_TARGETS: usize = 64;

/// How far past its border box `style` may draw, in its own pixels:
/// its outer box shadows, its text shadows and its outline, and a pixel
/// for anti-aliasing; `None` for a filter, whose reach is not told here.
fn ink_reach(style: &style::computed::ComputedStyle) -> Option<f32> {
    if !style.effects().filter.is_empty() {
        return None;
    }
    let shadow =
        |s: &style::computed::Shadow| s.x.abs().max(s.y.abs()) + s.spread.max(0.0) + 1.5 * s.blur;
    let boxes = style
        .effects()
        .box_shadow
        .iter()
        .filter(|s| !s.inset)
        .map(shadow)
        .fold(0.0, f32::max);
    let texts = style
        .decoration()
        .text_shadow
        .iter()
        .map(shadow)
        .fold(0.0, f32::max);
    let outline = match style.outline().style {
        style::computed::OutlineStyle::None => 0.0,
        style::computed::OutlineStyle::Auto => 2.0 + style.outline().offset.max(0.0),
        _ => style.used_outline_width() + style.outline().offset.max(0.0),
    };
    Some(boxes.max(texts).max(outline) + 1.0)
}

fn fragment_of(fragments: &[Fragment], node: NodeId) -> Option<&Fragment> {
    for f in fragments {
        if matches!(f.kind, FragmentKind::Box) && f.node == node && f.generated.is_none() {
            return Some(f);
        }
        if let Some(found) = fragment_of(&f.children, node) {
            return Some(found);
        }
    }
    None
}

/// One step of a scroll animation: `y` moves to `keep` of its distance
/// from `target`, landing on it within [`SCROLL_SNAP_PX`]. Returns
/// whether it is still short of it.
fn approach(y: &mut f32, target: f32, keep: f32) -> bool {
    *y = target - (target - *y) * keep;
    if (target - *y).abs() <= SCROLL_SNAP_PX {
        *y = target;
        return false;
    }
    true
}

impl Drop for Engine {
    /// Writes the profile, then aborts the fetches in flight, so that
    /// their threads end soon rather than read on for an engine gone.
    fn drop(&mut self) {
        let _ = self.flush_profile();
        self.network.cancel_all();
        let listener = self.listener;
        self.storage().forget(listener);
    }
}

/// How far an arrow key scrolls the page (M26.6): 40px, as the shell's
/// keys did.
const SCROLL_STEP: f32 = 40.0;

/// Whether a key clicks the element focused (M26.6), as the reference
/// browser's keys do: Enter a link, a button or a button-like `input`;
/// Space, on its release, a button, a button-like `input`, a checkbox or
/// a radio button.
fn key_clicks(document: &Document, element: NodeId, space: bool) -> bool {
    let kind = document
        .attr(element, "type")
        .unwrap_or("")
        .to_ascii_lowercase();
    match document.tag(element) {
        Some("a" | "area") => !space && document.attr(element, "href").is_some(),
        Some("button") => true,
        Some("input") => match kind.as_str() {
            "button" | "submit" | "reset" | "image" => true,
            "checkbox" | "radio" => space,
            _ => false,
        },
        // The summary of its `details`, as a button (gap batch H).
        Some("summary") => document.summary_details(element).is_some(),
        _ => false,
    }
}

/// A `FocusEvent` of `kind` (M26.6): bubbling for `focusin` and
/// `focusout`, never cancelable, `related` its related target.
fn focus_event(kind: &str, bubbles: bool, related: Option<NodeId>) -> js::EventInit {
    js::EventInit::new("FocusEvent", kind)
        .with("bubbles", js::Field::Bool(bubbles))
        .with("composed", js::Field::Bool(true))
        .with("view", js::Field::Window)
        .with(
            "relatedTarget",
            js::Field::Node(related.map(scripts::handle)),
        )
}

/// The event an animation's or a transition's change of phase queued,
/// as a script sees it (M26): an AnimationEvent or a TransitionEvent,
/// bubbling and not cancelable, with its name, elapsed time and
/// pseudo-element.
/// A time of an `AnimationPlaybackEvent`'s, in milliseconds, or `null`.
fn json_time(time: Option<f64>) -> devtools::Json {
    time.map_or(devtools::Json::Null, devtools::Json::from)
}

fn animation_event(event: &AnimationEvent) -> js::EventInit {
    let transition = matches!(
        event.kind,
        EventKind::TransitionRun
            | EventKind::TransitionStart
            | EventKind::TransitionEnd
            | EventKind::TransitionCancel
    );
    let (interface, name) = if transition {
        ("TransitionEvent", "propertyName")
    } else {
        ("AnimationEvent", "animationName")
    };
    let pseudo = match event.pseudo {
        Some(style::selector_matching::PseudoElement::Before) => "::before",
        Some(style::selector_matching::PseudoElement::After) => "::after",
        Some(style::selector_matching::PseudoElement::Marker) => "::marker",
        _ => "",
    };
    js::EventInit::new(interface, event.kind.name())
        .with("bubbles", js::Field::Bool(true))
        .with(name, js::Field::String(event.name.to_string()))
        .with("elapsedTime", js::Field::Number(event.elapsed))
        .with("pseudoElement", js::Field::String(pseudo.to_owned()))
        .with("animation", js::Field::Number(event.animation as f64))
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
