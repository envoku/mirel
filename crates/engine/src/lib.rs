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
mod document_loading;
#[cfg(test)]
mod documents_tests;
pub mod downloads;
#[cfg(test)]
mod downloads_tests;
mod editing;
mod focus;
mod focus_group;
mod frame_paint;
mod frames;
mod geometry;
pub mod gpu;
mod highlights;
#[cfg(test)]
mod history_tests;
pub mod idb;
mod image_loading;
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
mod page_navigation;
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
mod scrolling;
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
mod style_layout;
mod submit;
mod svg_drawing;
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
