//! Rasterization backends: display list in, pixels out.
//!
//! Owns the pixel pipeline. `SoftwareBackend` (tiny-skia + CPU) is the
//! default and the fallback forever (roadmap D3); `gpu::GpuBackend`
//! (M19.3), behind the `gpu` feature, draws the same lists on wgpu and
//! composites the same layers. Only this crate (and `shell`) touches
//! pixel buffers — per the layering contract in `docs/architecture.md`.

#![forbid(unsafe_code)]

#[cfg(feature = "gpu")]
pub mod gpu;

/// Shadows and blurs (gap batch E, D52).
pub(crate) mod shadow;

/// The PDF a document prints to (M20.4): its pages' rasters as images.
pub mod pdf;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::{Duration, Instant};

use images::Orientation;
use paint::filter::{FilterOp, filter_reach};
use paint::rounded::RoundedRect;
use paint::{DisplayItem, DisplayList, GroupKey, ImageRef, LayerReason, Rgba8, TILE_HEIGHT};
use style::transform::Matrix;
use text::{
    Curve, FaceId, Font, FontCollection, FontError, GlyphMask, MAX_MASK_PIXELS, ShapedGlyph,
    glyph_outline, rasterize_glyph,
};

/// The most pixels one frame may have: an 8192-by-8192 frame is 256 MiB
/// of pixels. A larger request gets an empty buffer rather than an
/// allocation that takes the process down; no window is that large.
pub const MAX_FRAME_PIXELS: u64 = 8192 * 8192;

/// How many bytes of glyph coverage the mask cache holds before it is
/// emptied. Every distinct (font, glyph, size) is an entry, and a page
/// can ask for as many sizes as it likes; the cache is a speed-up, not
/// a store, so it starts again when it is full.
const MASK_CACHE_BUDGET: usize = 64 << 20;

/// How many shaped glyphs the run cache holds before it is emptied: a
/// million glyphs is some sixteen megabytes of positions, far more text
/// than a viewport shows, and the cache is a speed-up, not a store.
const SHAPE_CACHE_GLYPHS: usize = 1 << 20;

/// Past this many pixels across or down, tiny-skia fills without
/// anti-aliasing what it would otherwise anti-alias (its supersampling
/// works in 16-bit coordinates), so that a fill clipped to part of the
/// frame could differ from the same fill whole: a frame that large is
/// always rasterized whole.
const MAX_PARTIAL_SIDE: u32 = 8191;

/// At most this many damaged rectangles are redrawn one by one; more
/// are redrawn as the one rectangle around them all.
const MAX_DAMAGE_RECTS: usize = 32;

/// At most this many damaged rectangles are merged where they touch
/// first; more are the one rectangle around them all at once, the
/// merging's cost growing as the cube of their number.
const MAX_MERGED_RECTS: usize = 256;

/// How many edits apart two lists may be for [`align`] to match their
/// items one by one (M19): past this many, the items between their
/// shared start and end are all taken as changed, which is right if
/// more than it need be, and the cost of looking stays bounded.
const MAX_DIFF_EDITS: usize = 512;

/// How far along the other list [`align`] looks for a rectangle
/// [`resized`] among the items left out between two pairs matched.
const RESIZE_LOOK: usize = 64;

/// How many bytes of layer pixmaps the backend holds unless told
/// otherwise (M19.6): sixteen frames of 1280 by 800, modest on purpose.
pub const DEFAULT_LAYER_BUDGET: usize = 64 << 20;

/// An axis-aligned clip in pixel coordinates: a pixel is inside when
/// its centre is, `x0 <= px + 0.5 < x1` and likewise for `y`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Clip {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

impl Clip {
    fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Clip {
            x0: x,
            y0: y,
            x1: x + w,
            y1: y + h,
        }
    }

    fn intersect(self, other: Clip) -> Clip {
        Clip {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }

    /// Whether no pixel at all is inside (a NaN edge counts as empty).
    fn is_empty(self) -> bool {
        !(self.x1 > self.x0 && self.y1 > self.y0)
    }

    /// The pixel columns inside, `min..max`, within `0..width`.
    fn columns(self, width: i64) -> (i64, i64) {
        (
            ((self.x0 - 0.5).ceil().max(0.0) as i64).min(width),
            ((self.x1 - 0.5).ceil().max(0.0) as i64).min(width),
        )
    }

    /// The pixel rows inside, `min..max`, within `0..height`.
    fn rows(self, height: i64) -> (i64, i64) {
        (
            ((self.y0 - 0.5).ceil().max(0.0) as i64).min(height),
            ((self.y1 - 0.5).ceil().max(0.0) as i64).min(height),
        )
    }

    /// The pixels inside, within a `width` by `height` frame: those a
    /// glyph drawn under the clip can change.
    fn pixels(self, width: u32, height: u32) -> Option<PixelRect> {
        let (x0, x1) = self.columns(width as i64);
        let (y0, y1) = self.rows(height as i64);
        PixelRect::new(x0, y0, x1, y1)
    }
}

/// A rectangle of whole pixels: columns `x0..x1` of rows `y0..y1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl PixelRect {
    /// The rectangle from `(x0, y0)` to `(x1, y1)`, those taken as they
    /// are; `None` when it holds no pixel.
    fn new(x0: i64, y0: i64, x1: i64, y1: i64) -> Option<Self> {
        let fit = |v: i64| v.clamp(0, u32::MAX as i64) as u32;
        let rect = PixelRect {
            x0: fit(x0),
            y0: fit(y0),
            x1: fit(x1),
            y1: fit(y1),
        };
        (rect.x1 > rect.x0 && rect.y1 > rect.y0).then_some(rect)
    }

    /// The pixels whose centres `[x0, x1)` by `[y0, y1)` holds, within a
    /// `width` by `height` frame: the ones an image covers (M23.2).
    fn centred(x0: f32, y0: f32, x1: f32, y1: f32, width: u32, height: u32) -> Option<Self> {
        let rect = PixelRect::new(
            (x0 - 0.5).ceil() as i64,
            (y0 - 0.5).ceil() as i64,
            (x1 - 0.5).ceil() as i64,
            (y1 - 0.5).ceil() as i64,
        )?;
        rect.intersect(PixelRect {
            x0: 0,
            y0: 0,
            x1: width,
            y1: height,
        })
    }

    /// The pixels `[x0, x1)` by `[y0, y1)` reaches into, the edges
    /// rounded outwards and the whole kept within a `width` by
    /// `height` frame; `None` when it reaches into none.
    fn around(x0: f32, y0: f32, x1: f32, y1: f32, width: u32, height: u32) -> Option<Self> {
        let rect = PixelRect::new(
            x0.floor() as i64,
            y0.floor() as i64,
            x1.ceil() as i64,
            y1.ceil() as i64,
        )?;
        rect.intersect(PixelRect {
            x0: 0,
            y0: 0,
            x1: width,
            y1: height,
        })
    }

    /// How many pixels it holds.
    pub fn area(self) -> u64 {
        (self.x1 - self.x0) as u64 * (self.y1 - self.y0) as u64
    }

    fn intersect(self, other: PixelRect) -> Option<PixelRect> {
        PixelRect::new(
            self.x0.max(other.x0) as i64,
            self.y0.max(other.y0) as i64,
            self.x1.min(other.x1) as i64,
            self.y1.min(other.y1) as i64,
        )
    }

    /// Whether `other` is all inside this one.
    fn contains(self, other: PixelRect) -> bool {
        self.x0 <= other.x0 && self.y0 <= other.y0 && other.x1 <= self.x1 && other.y1 <= self.y1
    }

    /// Whether the two overlap or share an edge.
    fn touches(self, other: PixelRect) -> bool {
        self.x0 <= other.x1 && other.x0 <= self.x1 && self.y0 <= other.y1 && other.y0 <= self.y1
    }

    /// The rectangle around both.
    fn union(self, other: PixelRect) -> PixelRect {
        PixelRect {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    /// The same pixels as a clip.
    fn clip(self) -> Clip {
        Clip {
            x0: self.x0 as f32,
            y0: self.y0 as f32,
            x1: self.x1 as f32,
            y1: self.y1 as f32,
        }
    }
}

/// What the last raster drew anew (M13.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Redrawn {
    /// The whole frame: there was no last frame of its size, or the
    /// damage covered half of it or more.
    Whole,
    /// These rectangles, each cleared and drawn again; none when the
    /// list was the last one's.
    Rects(Vec<PixelRect>),
}

/// A group being drawn into (M19): the groups around it composed into
/// one matrix, from the group's coordinates to the raster's; whether
/// the group's pixels are resampled into the raster from a pixmap of
/// its own, a scratch or a layer, rather than drawn where a raster of
/// them would put them, which [`State::is_resampled`] decides; its
/// opacity and, when it is a layer, its key: its items draw otherwise
/// under another opacity, or into another layer, whose pixels lie
/// otherwise, though nothing else changed (M22.4); and how many clips
/// were in force when it began, since a clip the group leaves open
/// ends with it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct GroupState {
    matrix: Matrix,
    resampled: bool,
    opacity: f32,
    layer: Option<GroupKey>,
    clips: usize,
    /// How far, in raster pixels, the filters of this group and those
    /// around it carry an item's pixels past the item (gap batch E).
    spread: f32,
    /// A fingerprint of the group's filter and mask (gap batch E): a
    /// change of either changes how every item in it draws.
    effects: u64,
}

/// The state a raster carries through a list (M9.3, M19): the clips in
/// force, each already intersected with the ones under it and mapped
/// to the raster's coordinates, so that the innermost is the whole clip
/// and the frame is the clip when none is; and the groups being drawn
/// into.
#[derive(Debug, Clone, PartialEq)]
struct State {
    frame: Clip,
    clips: Vec<Clip>,
    groups: Vec<GroupState>,
}

impl State {
    fn new(width: u32, height: u32) -> Self {
        State {
            frame: Clip::new(0.0, 0.0, width as f32, height as f32),
            clips: Vec::new(),
            groups: Vec::new(),
        }
    }

    /// The state of a walk over a group's items in the group's own
    /// coordinates, which reach any distance either way.
    fn unbounded() -> Self {
        State {
            frame: Clip::new(-1e9, -1e9, 2e9, 2e9),
            clips: Vec::new(),
            groups: Vec::new(),
        }
    }

    /// The state of a raster into a scratch or a layer whose
    /// coordinates are the list's mapped by `base`, which only
    /// translates and scales.
    fn based(width: u32, height: u32, base: Matrix) -> Self {
        State::new(width, height).with_base(base)
    }

    /// The state with the coordinates `base` maps to begun.
    fn with_base(self, base: Matrix) -> Self {
        let mut state = self;
        state.groups.push(GroupState {
            matrix: base,
            resampled: false,
            opacity: 1.0,
            layer: None,
            clips: 0,
            spread: 0.0,
            effects: 0,
        });
        state
    }

    /// [`State::based`] for a group a rounded rectangle clips (gap batch
    /// E, D51): the rectangle, in the group's coordinates, the clip in
    /// force from the start.
    fn masked(width: u32, height: u32, base: Matrix, mask: Option<&RoundedRect>) -> Self {
        let mut state = State::based(width, height, base);
        if let Some(mask) = mask {
            let r = mask.rect;
            let clip = state
                .map(r.x, r.y, r.w, r.h)
                .unwrap_or(Clip::new(0.0, 0.0, 0.0, 0.0));
            state.clips.push(state.clip().intersect(clip));
            // The mask's clip is the group's own: a clip's end inside
            // never reaches past it, as damage takes it (2026-12-09).
            if let Some(group) = state.groups.last_mut() {
                group.clips = state.clips.len();
            }
        }
        state
    }

    /// How far the filters of the groups being drawn into carry an
    /// item's pixels past it, in raster pixels.
    fn spread(&self) -> f32 {
        self.groups.last().map_or(0.0, |g| g.spread)
    }

    /// The clip in force.
    fn clip(&self) -> Clip {
        self.clips.last().copied().unwrap_or(self.frame)
    }

    /// From the list's coordinates here to the raster's; `None` outside
    /// every group, where they are the same.
    fn matrix(&self) -> Option<Matrix> {
        self.groups.last().map(|g| g.matrix)
    }

    /// Whether a group resampled from a pixmap of its own is being
    /// walked into: its items are drawn there, and sampled from there
    /// into the raster.
    fn resampling(&self) -> bool {
        self.groups.last().is_some_and(|g| g.resampled)
    }

    /// The scale and translation the items here are drawn through, as
    /// `(sx, sy, tx, ty)`: the identity outside every group. A raster
    /// draws only through groups that have one; inside a scratch group
    /// it draws nothing here.
    fn through(&self) -> (f32, f32, f32, f32) {
        self.matrix()
            .and_then(|m| m.scale_and_translation())
            .unwrap_or((1.0, 1.0, 0.0, 0.0))
    }

    /// Whether a group with `matrix` and `opacity` is composited from a
    /// scratch of its own: its matrix does more than translate and
    /// scale, or its opacity is below one.
    fn needs_scratch(matrix: &Matrix, opacity: f32) -> bool {
        !(matrix.translates_and_scales_only() && opacity >= 1.0)
    }

    /// Whether a group with `matrix`, a layer when `layer` says so, is
    /// resampled from a pixmap of its own: a scratch, when the matrix
    /// does more than translate and scale; a layer, when it is kept and
    /// its matrix is not a translation by whole pixels, which lays the
    /// layer over the raster pixel for pixel. A group with an opacity
    /// alone is drawn through into a scratch in the raster's own
    /// coordinates, which resamples nothing. A layer the backend's
    /// budget refuses is drawn as a group that is no layer, which this
    /// cannot know: it then errs towards more reach, which only costs.
    fn is_resampled(matrix: &Matrix, layer: Option<LayerReason>) -> bool {
        !matrix.translates_and_scales_only()
            || (layer.is_some() && whole_pixel_translation(matrix).is_none())
    }

    /// The rectangle at `(x, y)` of size `w` by `h` in the list's
    /// coordinates here, in the raster's: exact under groups drawn
    /// through, the bounds of its image inside a scratch group. `None`
    /// when it has no image.
    fn map(&self, x: f32, y: f32, w: f32, h: f32) -> Option<Clip> {
        match self.matrix() {
            None => Some(Clip::new(x, y, w, h)),
            Some(m) => match m.scale_and_translation() {
                Some((sx, sy, tx, ty)) => Some(Clip::new(x * sx + tx, y * sy + ty, w * sx, h * sy)),
                None => m
                    .bounds(x, y, w, h)
                    .map(|(x0, y0, x1, y1)| Clip { x0, y0, x1, y1 }),
            },
        }
    }

    /// Takes `item` into account: a clip or a group begins or ends, or
    /// for a drawing nothing changes. An unmatched end is ignored, and
    /// a clip's end never reaches past the group it is in.
    fn apply(&mut self, item: &DisplayItem) {
        match item {
            DisplayItem::PushClip { x, y, w, h } => {
                // A clip with no image clips everything.
                let clip = self
                    .map(*x, *y, *w, *h)
                    .unwrap_or(Clip::new(0.0, 0.0, 0.0, 0.0));
                self.clips.push(self.clip().intersect(clip));
            }
            DisplayItem::PopClip => {
                let floor = self.groups.last().map_or(0, |g| g.clips);
                if self.clips.len() > floor {
                    self.clips.pop();
                }
            }
            DisplayItem::PushGroup {
                matrix,
                opacity,
                key,
                layer,
                filters,
                mask,
            } => {
                let composed = self.matrix().map_or(*matrix, |m| m.then(matrix));
                let resampled = self.resampling() || State::is_resampled(matrix, *layer);
                let own = filters
                    .as_deref()
                    .map_or(0.0, |f| filter_spread(f, &composed));
                self.groups.push(GroupState {
                    matrix: composed,
                    resampled,
                    opacity: *opacity,
                    layer: layer.map(|_| *key),
                    clips: self.clips.len(),
                    spread: self.spread() + own,
                    effects: effects_key(filters.as_deref(), mask.as_deref()),
                });
            }
            DisplayItem::PopGroup => {
                if let Some(group) = self.groups.pop() {
                    self.clips.truncate(group.clips);
                }
            }
            _ => {}
        }
    }
}

/// The index of the [`DisplayItem::PopGroup`] that ends the group
/// `items[start]` begins, or `items.len()` when none does.
fn group_end(items: &[DisplayItem], start: usize) -> usize {
    let mut depth = 0usize;
    for (i, item) in items.iter().enumerate().skip(start + 1) {
        match item {
            DisplayItem::PushGroup { .. } => depth += 1,
            DisplayItem::PopGroup if depth == 0 => return i,
            DisplayItem::PopGroup => depth -= 1,
            _ => {}
        }
    }
    items.len()
}

/// The whole pixels `matrix` translates by, as `(dx, dy)`, when it
/// does nothing else: a pixmap drawn through it is a copy of its
/// pixels, moved.
fn whole_pixel_translation(matrix: &Matrix) -> Option<(i64, i64)> {
    let (sx, sy, tx, ty) = matrix.scale_and_translation()?;
    let whole = |v: f32| v.fract() == 0.0 && v.abs() < 1e9;
    (sx == 1.0 && sy == 1.0 && whole(tx) && whole(ty)).then_some((tx as i64, ty as i64))
}

/// The frame a raster left, kept to draw the next one by (M13.3).
struct Retained {
    list: DisplayList,
    pixmap: tiny_skia::Pixmap,
}

/// What the last raster did with the layers (M19): the groups it
/// composited from a layer, those whose layer it drew into, with how
/// many pixmaps of each — a whole layer is one, a layer of tiles as
/// many tiles as were drawn — how many tiles were drawn ahead of a
/// scroll since, and, for a frame that scrolled, the whole pixels it
/// moved the last frame's pixels by (M19.4).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layered {
    pub composited: Vec<GroupKey>,
    pub rasterized: Vec<(GroupKey, u32)>,
    pub prepainted: u32,
    pub moved: Option<(i64, i64)>,
}

/// A layer a backend holds (M19): its group, why it is a layer, how
/// many bytes of pixmaps it holds and in how many tiles, none for a
/// layer kept whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerInfo {
    pub key: GroupKey,
    pub reason: LayerReason,
    pub bytes: usize,
    pub tiles: u32,
}

/// Which rasterizer a backend is (M19.3, roadmap D3): the software
/// one, the fallback forever, or the GPU one where the machine has an
/// adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Software,
    Gpu,
}

impl fmt::Display for Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Backend::Software => "software",
            Backend::Gpu => "GPU",
        })
    }
}

/// A rasterizer: display list + viewport size in, framebuffer out.
pub trait RenderBackend {
    /// Which backend this is.
    fn backend(&self) -> Backend;

    /// Rasterizes `list` into a `width` x `height` RGBA8 frame (row-major,
    /// 4 bytes per pixel, alpha-premultiplied as produced by tiny-skia —
    /// everything Milestone-1 draws is opaque, so premultiplied and
    /// straight alpha coincide), lent out until the next call: the
    /// backend keeps it. The frame is the list's whole raster, however
    /// the backend comes by it: it may draw again only what changed
    /// since the last frame (M13.3), and keep groups that are layers
    /// from frame to frame (M19), but the bytes are the same. A size
    /// the backend refuses gives an empty frame.
    fn rasterize(&mut self, list: &DisplayList, width: u32, height: u32) -> &[u8];

    /// [`RenderBackend::rasterize`] with the list given rather than
    /// lent: a backend that keeps the last frame's list to draw the
    /// next one by (M13.3) keeps it without a copy, which for a list
    /// with the margin's content around the viewport (M19.4) is much
    /// of what a frame that changed little costs.
    fn rasterize_owned(&mut self, list: DisplayList, width: u32, height: u32) -> &[u8] {
        self.rasterize(&list, width, height)
    }

    /// Does the work the last frame could do without, until `until`
    /// (M19.4): the tiles of a scrolled layer's margin, next to what
    /// the viewport shows, nearest it first, one begun only while there
    /// is time for it and room under the budget without letting
    /// anything go. What a caller does once the frame is presented, in
    /// the time before the next; what is left waits for a later call or
    /// for a frame that shows it. How many tiles it drew.
    fn draw_ahead(&mut self, until: Instant) -> u32 {
        let _ = until;
        0
    }

    /// Sets how many bytes of layer pixmaps the backend may hold
    /// (M19.6); a backend without layers holds none.
    fn set_layer_budget(&mut self, bytes: usize) {
        let _ = bytes;
    }

    /// How many bytes of layer pixmaps the backend holds.
    fn layer_bytes(&self) -> usize {
        0
    }

    /// What the backend keeps of the frames it drew, in bytes: the
    /// display items (the last frame's and its layers', each item's own
    /// size, not what it points to) and the last frame's pixels it draws
    /// the next by. A memory report's (the site sweep's).
    fn kept_bytes(&self) -> (usize, usize) {
        (0, 0)
    }

    /// The layers the backend holds, in a fixed order by key.
    fn layers(&self) -> Vec<LayerInfo> {
        Vec::new()
    }

    /// What the last raster did with the layers.
    fn layered(&self) -> Layered {
        Layered::default()
    }

    /// The frame the last raster gave, as it gave it.
    fn last_frame(&self) -> &[u8];

    /// Empties the glyph-mask and shaped-run caches: what a new
    /// document calls for, since the text it draws is not the last
    /// one's.
    fn clear_glyph_cache(&mut self) {}

    /// Forgets the last frame and the layers (M19): the next raster
    /// draws the whole frame and every layer anew, as a new document
    /// calls for.
    fn forget_frame(&mut self) {}

    /// Forgets the last frame but keeps the layers: the next raster
    /// draws the whole frame from them.
    #[doc(hidden)]
    fn forget_last_frame(&mut self) {}

    /// What the last raster drew anew (M13.3): the whole frame, for a
    /// backend that draws every frame whole.
    fn redrawn(&self) -> &Redrawn {
        static WHOLE: Redrawn = Redrawn::Whole;
        &WHOLE
    }
}

/// Where a backend keeps a layer's pixels: a pixmap in the software
/// backend, a texture on the GPU (M19.3).
trait Pixels {
    /// The bytes it holds, what the budget counts.
    fn bytes(&self) -> usize;
    /// Its width and height in texels.
    fn size(&self) -> (u32, u32);
}

impl Pixels for tiny_skia::Pixmap {
    fn bytes(&self) -> usize {
        self.data().len()
    }

    fn size(&self) -> (u32, u32) {
        (self.width(), self.height())
    }
}

/// What a raster did with a group's layer (M19).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kept {
    /// None is held: the group is drawn as one that is no layer.
    No,
    /// The layer is held, drawn again where its items changed.
    Updated,
    /// A layer held before is made anew, at another place or of
    /// another size: its texels are drawn through another translation,
    /// and may differ from the last ones by a hair wherever they were
    /// resampled or placed by rounding, so its reach is damage outside
    /// it, as a layer that comes or goes is.
    Remade,
}

/// A layer (M19): a group's pixels kept from frame to frame under its
/// key, in the group's own coordinates, with the items they are of.
struct Layer<P> {
    reason: LayerReason,
    items: Vec<DisplayItem>,
    store: Store<P>,
    /// The last frame to composite the layer, or make it.
    used: u64,
}

/// Where a layer keeps its pixels.
enum Store<P> {
    /// One pixmap of the group's whole reach, drawn at `scale`, whose
    /// top-left texel is at `origin` in the group's coordinates so
    /// scaled.
    Whole {
        pixels: P,
        origin: (f32, f32),
        scale: (f32, f32),
    },
    /// Tiles (M19.4): strips `width` pixels across from `left`, each
    /// [`TILE_HEIGHT`] tall, by their row, row `r` holding the texels
    /// from `r * TILE_HEIGHT` down.
    Tiles {
        left: i32,
        width: u32,
        rows: BTreeMap<i32, Tile<P>>,
    },
}

/// One tile of a layer, and the last frame to composite it, or make
/// it.
struct Tile<P> {
    pixels: P,
    used: u64,
}

impl<P: Pixels> Layer<P> {
    /// The bytes of pixels it holds.
    fn bytes(&self) -> usize {
        match &self.store {
            Store::Whole { pixels, .. } => pixels.bytes(),
            Store::Tiles { rows, .. } => rows.values().map(|t| t.pixels.bytes()).sum(),
        }
    }

    /// How many tiles it holds; none when kept whole.
    fn tiles(&self) -> u32 {
        match &self.store {
            Store::Whole { .. } => 0,
            Store::Tiles { rows, .. } => rows.len() as u32,
        }
    }

    /// Where its pixels are, how large and at what scale: a whole
    /// layer's origin, size and scale, a layer of tiles' left edge and
    /// width; a layer whose shape changed was made anew.
    fn shape(&self) -> (f32, f32, u32, u32, (f32, f32)) {
        match &self.store {
            Store::Whole {
                pixels,
                origin,
                scale,
            } => {
                let (w, h) = pixels.size();
                (origin.0, origin.1, w, h, *scale)
            }
            Store::Tiles { left, width, .. } => (*left as f32, 0.0, *width, 0, (1.0, 1.0)),
        }
    }
}

/// The layers a backend holds (M19), by their groups' keys, and the
/// bytes of pixels they hold against the budget (M19.6).
struct Layers<P> {
    held: HashMap<GroupKey, Layer<P>>,
    bytes: usize,
    budget: usize,
}

impl<P: Pixels> Layers<P> {
    fn new() -> Self {
        Layers {
            held: HashMap::new(),
            bytes: 0,
            budget: DEFAULT_LAYER_BUDGET,
        }
    }

    /// Lets every layer go.
    fn clear(&mut self) {
        self.held.clear();
        self.bytes = 0;
    }

    /// Whether a layer is held under `key`.
    fn contains(&self, key: &GroupKey) -> bool {
        self.held.contains_key(key)
    }

    fn get_mut(&mut self, key: &GroupKey) -> Option<&mut Layer<P>> {
        self.held.get_mut(key)
    }

    /// Takes the layer held under `key` out, its bytes off the count.
    fn remove(&mut self, key: &GroupKey) -> Option<Layer<P>> {
        let layer = self.held.remove(key)?;
        self.bytes -= layer.bytes();
        Some(layer)
    }

    /// Holds `layer` under `key`, in place of any held there.
    fn insert(&mut self, key: GroupKey, layer: Layer<P>) {
        self.remove(&key);
        self.bytes += layer.bytes();
        self.held.insert(key, layer);
    }

    /// Lets the layer of `key` go.
    fn drop(&mut self, key: GroupKey) {
        self.remove(&key);
    }

    /// The bytes of pixels held.
    fn bytes(&self) -> usize {
        self.bytes
    }

    /// How many bytes may be held.
    fn budget(&self) -> usize {
        self.budget
    }

    fn set_budget(&mut self, bytes: usize) {
        self.budget = bytes;
    }

    /// Makes room for `bytes` more of layer pixels, beside `held`
    /// bytes kept outside the count for the moment (M19.6): the layers
    /// and tiles the frame `frame` has not used go, least recently used
    /// first, until the budget holds it. Whether it does.
    fn reserve(&mut self, bytes: usize, held: usize, frame: u64) -> bool {
        while self.bytes + held + bytes > self.budget {
            if !self.evict_oldest(frame) {
                return false;
            }
        }
        true
    }

    /// Lets layers and tiles go, least recently used first, until the
    /// budget holds what is left (M19.6): what a lowered budget calls
    /// for, after the frame that found it so.
    fn trim(&mut self) {
        while self.bytes > self.budget && self.evict_oldest(u64::MAX) {}
    }

    /// Lets the layer or tile least recently used go, among those used
    /// before the frame `before`; whether there was one.
    fn evict_oldest(&mut self, before: u64) -> bool {
        let mut oldest: Option<(u64, GroupKey, Option<i32>)> = None;
        let mut consider = |used: u64, key: GroupKey, row: Option<i32>| {
            if used >= before {
                return;
            }
            // Ties by the key, then the row, so that the order is fixed
            // (M35.5: no longer by the key's name, formatted each time).
            if oldest
                .as_ref()
                .is_none_or(|&(u, k, r)| (used, key, row) < (u, k, r))
            {
                oldest = Some((used, key, row));
            }
        };
        for (key, layer) in &self.held {
            match &layer.store {
                Store::Whole { .. } => consider(layer.used, *key, None),
                Store::Tiles { rows, .. } => {
                    for (row, tile) in rows {
                        consider(tile.used, *key, Some(*row));
                    }
                }
            }
        }
        let Some((_, key, row)) = oldest else {
            return false;
        };
        match row {
            None => self.drop(key),
            Some(row) => {
                let mut empty = false;
                if let Some(layer) = self.held.get_mut(&key)
                    && let Store::Tiles { rows, .. } = &mut layer.store
                {
                    if let Some(tile) = rows.remove(&row) {
                        self.bytes -= tile.pixels.bytes();
                    }
                    empty = rows.is_empty();
                }
                if empty {
                    self.drop(key);
                }
            }
        }
        true
    }

    /// The layers held, in a fixed order by key.
    fn info(&self) -> Vec<LayerInfo> {
        let mut layers: Vec<LayerInfo> = self
            .held
            .iter()
            .map(|(key, layer)| LayerInfo {
                key: *key,
                reason: layer.reason,
                bytes: layer.bytes(),
                tiles: layer.tiles(),
            })
            .collect();
        layers.sort_by_key(|layer| format!("{:?}", layer.key));
        layers
    }

    /// Marks the layers the frame `frame`'s `items` use (M19.6), walked
    /// from `state`: a layer whose group is listed, and the tiles of it
    /// the raster shows, are this frame's, which the budget's eviction
    /// leaves alone, so that making room for one layer never costs
    /// another the frame needs.
    fn mark(&mut self, items: &[DisplayItem], state: &State, frame: u64) {
        let mut state = state.clone();
        let mut i = 0;
        while i < items.len() {
            let item = &items[i];
            if let DisplayItem::PushGroup {
                matrix,
                key,
                layer: Some(_),
                ..
            } = item
            {
                let end = group_end(items, i);
                let composed = state.matrix().map_or(*matrix, |m| m.then(matrix));
                let clip = state.clip();
                if let Some(layer) = self.held.get_mut(key) {
                    layer.used = frame;
                    if let Store::Tiles { rows, .. } = &mut layer.store
                        && let Some((_, y0, _, y1)) = visible_in(&composed, clip)
                    {
                        for row in tile_rows(y0, y1) {
                            if let Some(tile) = rows.get_mut(&row) {
                                tile.used = frame;
                            }
                        }
                    }
                }
                let mut inner = state.clone();
                inner.apply(item);
                self.mark(&items[i + 1..end], &inner, frame);
                i = end + 1;
                continue;
            }
            state.apply(item);
            i += 1;
        }
    }
}

/// The rows of tiles that hold any texel row from `y0` to `y1`, as a
/// range, empty when there is none.
/// The area of a layer's coordinates the tile of `row` holds, in a
/// layer of tiles `width` wide from `left` (M19.4).
fn tile_area(left: i32, width: u32, row: i32) -> Clip {
    let top = row as f32 * TILE_HEIGHT as f32;
    Clip {
        x0: left as f32,
        y0: top,
        x1: left as f32 + width as f32,
        y1: top + TILE_HEIGHT as f32,
    }
}

fn tile_rows(y0: f32, y1: f32) -> RangeInclusive<i32> {
    let tall = TILE_HEIGHT as f32;
    if !(y0.is_finite() && y1.is_finite()) || y1 <= y0 {
        return RangeInclusive::new(1, 0);
    }
    let row = |y: f32| (y / tall).floor().clamp(-1e8, 1e8) as i32;
    row(y0.floor())..=row(y1.ceil() - 1.0)
}

/// What of the plane of a group lands in the rectangle at `(x, y)` of
/// size `w` by `h` in the raster, in the group's own coordinates, as
/// `(x0, y0, x1, y1)`, under `inverse`, from the raster's coordinates
/// to the group's (M19): the bounds of the rectangle's corners mapped
/// back. A corner past the horizon of a plane a perspective turns,
/// whose point of the plane would be behind the eye, makes the region
/// reach any distance, since the plane's points just short of the
/// horizon come from infinitely far off; when every corner is past it,
/// the rectangle is all beyond it and nothing of the plane lands.
fn landing_of(inverse: &Matrix, x: f32, y: f32, w: f32, h: f32) -> Option<(f32, f32, f32, f32)> {
    const FAR: f32 = 1e9;
    let corners =
        [(x, y), (x + w, y), (x, y + h), (x + w, y + h)].map(|(cx, cy)| inverse.project(cx, cy));
    if corners.iter().all(Option::is_none) {
        return None;
    }
    if corners.iter().any(Option::is_none) {
        return Some((-FAR, -FAR, FAR, FAR));
    }
    inverse.bounds(x, y, w, h)
}

/// What of a group whose coordinates `composed` maps to the raster's
/// can show under `clip`, in the group's own coordinates, as `(x0, y0,
/// x1, y1)`: the clip's bounds back through the matrix. `None` when
/// nothing can.
fn visible_in(composed: &Matrix, clip: Clip) -> Option<(f32, f32, f32, f32)> {
    if clip.is_empty() {
        return None;
    }
    let inverse = composed.inverse()?;
    let (x0, y0, x1, y1) = landing_of(
        &inverse,
        clip.x0,
        clip.y0,
        clip.x1 - clip.x0,
        clip.y1 - clip.y0,
    )?;
    ([x0, y0, x1, y1].iter().all(|v| v.is_finite()) && x1 > x0 && y1 > y0)
        .then_some((x0, y0, x1, y1))
}

/// The CPU rasterizer: tiny-skia for geometry, cached glyph masks for text.
///
/// It keeps the last frame and its list (M13.3). The next list is
/// compared with the last: the items both share at the start and at
/// the end draw alike, and the damage is what the items between can
/// have touched, in either list — with, where the clips in force when
/// the shared end begins differ, those clips, under which the shared
/// end draws. A frame of the same size whose damage covers less than
/// half of it is drawn by clearing each damaged rectangle and drawing
/// every item that meets it again, only inside it. An item all inside
/// the rectangle is drawn as a whole raster draws it; one across its
/// edge is kept inside by what cannot change the pixels it draws
/// there: a rectangle is clipped to whole pixels (tiny-skia
/// supersamples each pixel from the edges within it alone), a glyph and
/// an anti-aliased polygon write only the pixels inside, and a quad is
/// drawn on a copy whose inside is copied back. The bytes are a whole
/// raster's.
pub struct SoftwareBackend {
    /// The fonts, the shaped runs and the glyph masks.
    text: GlyphCache,
    /// The last frame and its list (M13.3).
    retained: Option<Retained>,
    /// A frame-sized copy a quad across a damaged rectangle's edge is
    /// drawn on.
    scratch: Option<tiny_skia::Pixmap>,
    /// What the last raster drew anew.
    redrawn: Redrawn,
    /// The layers (M19), by their groups' keys, under the budget.
    layers: Layers<tiny_skia::Pixmap>,
    /// Which raster this is, counting them: what a layer's and a tile's
    /// `used` are against.
    frame: u64,
    /// What the last raster did with the layers.
    layered: Layered,
    /// The groups whose key the last list gave to two groups: neither
    /// is composited from the layer under it, since a layer holds one.
    doubled: HashSet<GroupKey>,
    /// The tiles of the margin around the viewport not yet drawn, as
    /// the layer's key and the row, with how far the row is from the
    /// viewport's middle in rows; drawn ahead after the frame, nearest
    /// first.
    deferred: Vec<(GroupKey, i32, i32)>,
    /// How long the last tile drawn ahead took: one is not begun with
    /// less time than that left.
    tile_time: Duration,
    /// The images drawn turned (M23.2).
    turned: Turned,
}

/// The layer keys two or more groups of `items` give: none of those
/// groups is composited from a layer, which holds one.
pub(crate) fn doubled_keys(items: &[DisplayItem]) -> HashSet<GroupKey> {
    let mut seen = HashSet::new();
    let mut doubled = HashSet::new();
    for item in items {
        if let DisplayItem::PushGroup {
            key,
            layer: Some(_),
            ..
        } = item
            && !seen.insert(*key)
        {
            doubled.insert(*key);
        }
    }
    doubled
}

/// The most images turned for `image-orientation: none` or cut to a
/// slice kept at once, and the most bytes they may hold: past either
/// they are all turned and cut again as they are drawn.
const MAX_TURNED: usize = 64;
const MAX_TURNED_BYTES: usize = 64 << 20;

/// The images a backend draws turned for `image-orientation: none`
/// (M23.2) or cut to a border image's slices (M23.3), kept while they
/// are drawn; few are, and the others are drawn from their decoded
/// pixels as they are.
#[derive(Default)]
struct Turned {
    pixels: HashMap<TurnedKey, Arc<[u8]>>,
    bytes: usize,
}

/// What names a turned or cut image: its number, frame, turn and crop.
type TurnedKey = (u64, u32, Orientation, Option<[u32; 4]>);

/// The whole pixels of `crop`, fractions of an image `w` by `h` (M23.3):
/// left, top, right and bottom, at least one pixel each way; `None` for
/// an empty one.
pub(crate) fn crop_pixels(crop: [f32; 4], w: u32, h: u32) -> Option<[u32; 4]> {
    if !(crop[2] > crop[0] && crop[3] > crop[1]) || w == 0 || h == 0 {
        return None;
    }
    let edge = |v: f32, len: u32| (v * len as f32).round().clamp(0.0, len as f32) as u32;
    let (x0, y0) = (edge(crop[0], w).min(w - 1), edge(crop[1], h).min(h - 1));
    let (x1, y1) = (edge(crop[2], w).max(x0 + 1), edge(crop[3], h).max(y0 + 1));
    Some([x0, y0, x1, y1])
}

/// The pixels of the rectangle `[x0, y0, x1, y1]` of `pixels`, an image
/// `w` wide.
fn cut(pixels: &[u8], w: u32, [x0, y0, x1, y1]: [u32; 4]) -> Vec<u8> {
    let row = w as usize * 4;
    let len = (x1 - x0) as usize * 4;
    let mut out = Vec::with_capacity(len * (y1 - y0) as usize);
    for y in y0 as usize..y1 as usize {
        let start = y * row + x0 as usize * 4;
        out.extend_from_slice(&pixels[start..start + len]);
    }
    out
}

impl Turned {
    /// The pixels `image` draws, turned and cut as it says, with their
    /// width and height; `None` until it is decoded, for a frame it has
    /// not, or for an empty crop.
    fn pixels(&mut self, image: &ImageRef) -> Option<(Arc<[u8]>, u32, u32)> {
        let decoded = image.pixels.as_deref()?;
        // A still image's one frame, whatever the number says: a canvas's
        // bitmap (M30.3) names its generation there.
        let frame = match decoded.frames.as_slice() {
            [only] => only,
            frames => frames.get(image.frame as usize)?,
        };
        let (w, h) = image.orientation.size(decoded.width, decoded.height);
        let crop = match image.crop {
            Some(crop) => Some(crop_pixels(crop, w, h)?),
            None => None,
        };
        if image.orientation == Orientation::Normal && crop.is_none() {
            return Some((Arc::clone(&frame.pixels), w, h));
        }
        let key = (image.id, image.frame, image.orientation, crop);
        if !self.pixels.contains_key(&key)
            && (self.pixels.len() >= MAX_TURNED || self.bytes >= MAX_TURNED_BYTES)
        {
            self.pixels.clear();
            self.bytes = 0;
        }
        let bytes = &mut self.bytes;
        let kept = self.pixels.entry(key).or_insert_with(|| {
            let turned: Arc<[u8]> = if image.orientation == Orientation::Normal {
                Arc::clone(&frame.pixels)
            } else {
                Arc::from(
                    image
                        .orientation
                        .apply(&frame.pixels, decoded.width, decoded.height),
                )
            };
            let kept = match crop {
                Some(r) => Arc::from(cut(&turned, w, r)),
                None => turned,
            };
            *bytes += kept.len();
            kept
        });
        let (w, h) = crop.map_or((w, h), |[x0, y0, x1, y1]| (x1 - x0, y1 - y0));
        Some((Arc::clone(kept), w, h))
    }
}

/// How far, in texels, a sample is moved back before its nearest texel
/// is taken (M23.3): a sample on the edge between two texels takes the
/// lower one, as the reference browser's does.
pub(crate) const NEAREST_NUDGE: f32 = 1.0 / 1024.0;

/// Fills the pixels of `pixmap` whose centres are in `r` with `source`
/// stretched over `dest` (M23.2): blended between texel centres, or the
/// nearest texel where `sharp`, a sample between two the lower
/// ([`NEAREST_NUDGE`]); past `dest`, the image again where it `repeat`s
/// (M23.3), its edge texels otherwise.
fn draw_image(
    pixmap: &mut tiny_skia::Pixmap,
    source: tiny_skia::PixmapRef<'_>,
    dest: Clip,
    r: Clip,
    sharp: bool,
    repeat: bool,
) {
    // The pixels whose centres are in `r`, as whole pixels: tiny-skia
    // rounds a fractional edge its own way, which a part of the frame
    // drawn again would not repeat.
    let Some(pixels) = PixelRect::centred(r.x0, r.y0, r.x1, r.y1, pixmap.width(), pixmap.height())
    else {
        return;
    };
    let Some(rect) = tiny_skia::Rect::from_ltrb(
        pixels.x0 as f32,
        pixels.y0 as f32,
        pixels.x1 as f32,
        pixels.y1 as f32,
    ) else {
        return;
    };
    let (sx, sy) = (
        (dest.x1 - dest.x0) / source.width() as f32,
        (dest.y1 - dest.y0) / source.height() as f32,
    );
    let nudge = if sharp { NEAREST_NUDGE } else { 0.0 };
    let transform = tiny_skia::Transform::from_row(
        sx,
        0.0,
        0.0,
        sy,
        dest.x0 + sx * nudge,
        dest.y0 + sy * nudge,
    );
    let quality = if sharp {
        tiny_skia::FilterQuality::Nearest
    } else {
        tiny_skia::FilterQuality::Bilinear
    };
    let paint = tiny_skia::Paint {
        shader: tiny_skia::Pattern::new(
            source,
            if repeat {
                tiny_skia::SpreadMode::Repeat
            } else {
                tiny_skia::SpreadMode::Pad
            },
            quality,
            1.0,
            transform,
        ),
        anti_alias: false,
        ..tiny_skia::Paint::default()
    };
    pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
}

/// The most tiles a pattern with gaps between them is drawn as one by
/// one: past it, the gaps are left out and the tiles drawn as one fill.
const MAX_SPACED_TILES: i64 = 4096;

/// One fill of a [`DisplayItem::Pattern`] in the raster (M23.3): the
/// tile the image is stretched over, the part of the raster filled, and
/// whether the image repeats past the tile there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TileFill {
    pub(crate) tile: Clip,
    pub(crate) fill: Clip,
    pub(crate) repeat: bool,
}

/// The fills a pattern over `area` takes, its tile `tile`, `gap` and
/// `repeat` as the item has them, in the raster's coordinates through
/// the scale and translation `(sx, sy, tx, ty)`, inside `clip`: one
/// that repeats the image over the area, cut to the tile's column or
/// row along an axis that does not repeat; or, where tiles have gaps
/// between them, one a tile, up to [`MAX_SPACED_TILES`].
pub(crate) fn pattern_fills(
    area: [f32; 4],
    tile: [f32; 4],
    gap: [f32; 2],
    repeat: [bool; 2],
    clip: Clip,
    (sx, sy, tx, ty): (f32, f32, f32, f32),
) -> Vec<TileFill> {
    let area = Clip::new(
        area[0] * sx + tx,
        area[1] * sy + ty,
        area[2] * sx,
        area[3] * sy,
    )
    .intersect(clip);
    let t = Clip::new(
        tile[0] * sx + tx,
        tile[1] * sy + ty,
        tile[2] * sx,
        tile[3] * sy,
    );
    let finite = |c: &Clip| [c.x0, c.y0, c.x1, c.y1].iter().all(|v| v.is_finite());
    if area.is_empty() || t.is_empty() || !finite(&area) || !finite(&t) {
        return Vec::new();
    }
    let mut fill = area;
    if !repeat[0] {
        fill.x0 = fill.x0.max(t.x0);
        fill.x1 = fill.x1.min(t.x1);
    }
    if !repeat[1] {
        fill.y0 = fill.y0.max(t.y0);
        fill.y1 = fill.y1.min(t.y1);
    }
    if fill.is_empty() {
        return Vec::new();
    }
    let (tw, th) = (t.x1 - t.x0, t.y1 - t.y0);
    let (gx, gy) = (gap[0] * sx, gap[1] * sy);
    let spaced = (repeat[0] && gx > 0.0) || (repeat[1] && gy > 0.0);
    // The tiles along an axis that meet the fill: just the first where it
    // does not repeat.
    let span = |on: bool, start: f32, step: f32, lo: f32, hi: f32| -> (i64, i64) {
        if !on || step <= 0.0 {
            return (0, 0);
        }
        (
            ((lo - start) / step).floor() as i64 - 1,
            ((hi - start) / step).ceil() as i64 + 1,
        )
    };
    let (x0, x1) = span(repeat[0], t.x0, tw + gx, fill.x0, fill.x1);
    let (y0, y1) = span(repeat[1], t.y0, th + gy, fill.y0, fill.y1);
    let count = (x1 - x0 + 1).saturating_mul(y1 - y0 + 1);
    if !spaced || count > MAX_SPACED_TILES {
        return vec![TileFill {
            tile: t,
            fill,
            repeat: repeat[0] || repeat[1],
        }];
    }
    let mut fills = Vec::new();
    for j in y0..=y1 {
        for i in x0..=x1 {
            let x = t.x0 + i as f32 * (tw + gx);
            let y = t.y0 + j as f32 * (th + gy);
            let one = Clip {
                x0: x,
                y0: y,
                x1: x + tw,
                y1: y + th,
            };
            let part = one.intersect(fill);
            if !part.is_empty() {
                fills.push(TileFill {
                    tile: one,
                    fill: part,
                    repeat: false,
                });
            }
        }
    }
    fills
}

/// The text a backend draws (M19.3): the fonts, the shaped runs and the
/// glyph masks, cached, which the software backend blits and the GPU
/// backend keeps in its atlas, from the same rasterizer, so that text
/// is the same coverage in both.
pub struct GlyphCache {
    fonts: FontCollection,
    /// Glyph mask cache, keyed by how the glyph is drawn, its id and
    /// the font size's bits. The face is part of the key (M8.1, D53): a
    /// `glyph_id` is only meaningful relative to the face that produced
    /// it, and two unrelated faces routinely reuse the same small
    /// integer id for unrelated glyphs.
    masks: HashMap<(Drawn, u16, u32), GlyphMask>,
    /// The masks of glyphs scaled unevenly (M19), by how they are drawn,
    /// glyph id, font size bits and the two scales' bits: their outlines
    /// filled through the scale, which a mask at another size cannot
    /// stand in for. Counted and emptied with `masks`.
    outlined: HashMap<(Drawn, u16, u32, u32, u32), GlyphMask>,
    /// Coverage bytes held in `masks` and `outlined`, against
    /// [`MASK_CACHE_BUDGET`].
    cached_bytes: usize,
    /// Shaped runs by font and size (bits) and text (M9.5): a scroll draws
    /// the same runs frame after frame, and shaping them anew was most
    /// of a frame — the text stack of today parses the face on every
    /// call (decision D7). Bounded by [`SHAPE_CACHE_GLYPHS`]; emptied
    /// with the mask cache. Keyed too by the font's chain and shaping
    /// options, which place other glyphs.
    shaped: HashMap<(Drawn, u16, u32), HashMap<String, Run>>,
    /// Glyphs held in `shaped`, against [`SHAPE_CACHE_GLYPHS`].
    cached_glyphs: usize,
}

/// How a glyph is drawn (D53): its face, and the bold and slant made
/// up for the font asked for, the skew's bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Drawn {
    pub(crate) face: FaceId,
    bold: bool,
    skew: u32,
}

impl Drawn {
    /// A glyph of `face` in `font`.
    fn of(font: Font, face: FaceId) -> Self {
        Drawn {
            face,
            bold: font.bold,
            skew: font.skew().to_bits(),
        }
    }

    /// What is made up: the bold, and the skew.
    fn synthesis(self) -> (bool, f32) {
        (self.bold, f32::from_bits(self.skew))
    }
}

/// What a shaped run is kept by: the face and its synthesis, the chain
/// with its shaping options, and the size.
fn run_key(font: Font, size: f32) -> (Drawn, u16, u32) {
    (Drawn::of(font, font.face), font.chain, size.to_bits())
}

/// A shaped run, and how far its ink reaches.
struct Run {
    glyphs: Vec<(Drawn, ShapedGlyph)>,
    /// The ink's extent from the run's origin, from its glyphs' masks:
    /// `None` until a raster asks, then `Some(None)` for a run that
    /// inks nothing.
    ink: Option<Option<Ink>>,
}

/// The extent of a run's glyph masks from its origin, in pixels.
#[derive(Debug, Clone, Copy)]
struct Ink {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl GlyphCache {
    /// A cache over `fonts`, empty.
    pub fn new(fonts: FontCollection) -> Self {
        GlyphCache {
            fonts,
            masks: HashMap::new(),
            outlined: HashMap::new(),
            cached_bytes: 0,
            shaped: HashMap::new(),
            cached_glyphs: 0,
        }
    }

    /// Empties the glyph-mask and shaped-run caches.
    pub fn clear(&mut self) {
        self.masks.clear();
        self.outlined.clear();
        self.cached_bytes = 0;
        self.shaped.clear();
        self.cached_glyphs = 0;
    }

    /// Glyph masks cached right now.
    pub fn masks_len(&self) -> usize {
        self.masks.len()
    }

    /// Shaped runs cached right now.
    pub fn runs_len(&self) -> usize {
        self.shaped.values().map(HashMap::len).sum()
    }

    /// The shaped glyphs of `text` in `font` at `size`, from the run
    /// cache or shaped now and kept.
    fn shaped(&mut self, font: Font, text: &str, size: f32) -> Vec<(Drawn, ShapedGlyph)> {
        let key = run_key(font, size);
        if let Some(run) = self.shaped.get(&key).and_then(|runs| runs.get(text)) {
            return run.glyphs.clone();
        }
        // Itemized + per-script fallback-dispatched (M8.1), in the
        // face the font chose (D53); see `FontCollection::shape_in`.
        let glyphs: Vec<(Drawn, ShapedGlyph)> = self
            .fonts
            .shape_in(font, text, size)
            .into_iter()
            .map(|(face, g)| (Drawn::of(font, face), g))
            .collect();
        if self.cached_glyphs + glyphs.len() > SHAPE_CACHE_GLYPHS {
            self.shaped.clear();
            self.cached_glyphs = 0;
        }
        self.cached_glyphs += glyphs.len();
        self.shaped.entry(key).or_default().insert(
            text.to_string(),
            Run {
                glyphs: glyphs.clone(),
                ink: None,
            },
        );
        glyphs
    }

    /// How far the ink of `text` in `font` at `size` reaches from its
    /// origin: the union of its glyphs' masks where
    /// [`SoftwareBackend::draw_text`] puts them, before the origin's
    /// rounding.
    fn ink(&mut self, font: Font, text: &str, size: f32) -> Option<Ink> {
        let key = run_key(font, size);
        if let Some(ink) = self
            .shaped
            .get(&key)
            .and_then(|runs| runs.get(text))
            .and_then(|run| run.ink)
        {
            return ink;
        }
        let mut ink: Option<Ink> = None;
        for (drawn, g) in self.shaped(font, text, size) {
            let mask = self.mask_for(drawn, g.glyph_id, size);
            if mask.width == 0 || mask.height == 0 {
                continue;
            }
            let (left, top) = (g.x + mask.left as f32, g.y + mask.top as f32);
            let glyph = Ink {
                left,
                top,
                right: left + mask.width as f32,
                bottom: top + mask.height as f32,
            };
            ink = Some(match ink {
                None => glyph,
                Some(i) => Ink {
                    left: i.left.min(glyph.left),
                    top: i.top.min(glyph.top),
                    right: i.right.max(glyph.right),
                    bottom: i.bottom.max(glyph.bottom),
                },
            });
        }
        // A mask past the budget may have emptied the caches since.
        if let Some(run) = self
            .shaped
            .get_mut(&key)
            .and_then(|runs| runs.get_mut(text))
        {
            run.ink = Some(ink);
        }
        ink
    }

    pub(crate) fn mask_for(&mut self, drawn: Drawn, glyph_id: u16, size: f32) -> &GlyphMask {
        let key = (drawn, glyph_id, size.to_bits());
        if !self.masks.contains_key(&key) {
            let face = self.fonts.face(drawn.face);
            // A made-up bold or slant is the outline's, filled (D53).
            let mask = match drawn.synthesis() {
                (false, 0.0) => rasterize_glyph(face.glyph_font(), glyph_id, size),
                synthesis => outline_mask(face.glyph_font(), glyph_id, size, (1.0, 1.0), synthesis),
            };
            drop(face);
            let bytes = mask.coverage.len();
            if self.cached_bytes + bytes > MASK_CACHE_BUDGET {
                self.clear();
            }
            self.cached_bytes += bytes;
            self.masks.insert(key, mask);
        }
        &self.masks[&key]
    }

    /// The mask of a glyph scaled by `(sx, sy)`, two different scales
    /// (M19): its outline at `size` filled through the scale, from the
    /// pen at a whole pixel, as [`outline_mask`] makes it.
    pub(crate) fn scaled_mask(
        &mut self,
        drawn: Drawn,
        glyph_id: u16,
        size: f32,
        (sx, sy): (f32, f32),
    ) -> &GlyphMask {
        let key = (drawn, glyph_id, size.to_bits(), sx.to_bits(), sy.to_bits());
        if !self.outlined.contains_key(&key) {
            let face = self.fonts.face(drawn.face);
            let mask = outline_mask(
                face.glyph_font(),
                glyph_id,
                size,
                (sx, sy),
                drawn.synthesis(),
            );
            drop(face);
            let bytes = mask.coverage.len();
            if self.cached_bytes + bytes > MASK_CACHE_BUDGET {
                self.clear();
            }
            self.cached_bytes += bytes;
            self.outlined.insert(key, mask);
        }
        &self.outlined[&key]
    }
}

impl SoftwareBackend {
    /// Creates the backend, loading a system font plus whatever
    /// per-script fallbacks are available (M8.1).
    pub fn new() -> Result<Self, FontError> {
        Ok(Self::with_fonts(FontCollection::new()?))
    }

    /// Creates the backend over fonts already loaded.
    pub fn with_fonts(fonts: FontCollection) -> Self {
        SoftwareBackend {
            text: GlyphCache::new(fonts),
            retained: None,
            scratch: None,
            redrawn: Redrawn::Whole,
            layers: Layers::new(),
            frame: 0,
            layered: Layered::default(),
            doubled: HashSet::new(),
            deferred: Vec::new(),
            tile_time: Duration::ZERO,
            turned: Turned::default(),
        }
    }

    /// Glyph masks cached right now.
    #[doc(hidden)]
    pub fn glyph_cache_len(&self) -> usize {
        self.text.masks_len()
    }

    /// Shaped runs cached right now.
    #[doc(hidden)]
    pub fn shape_cache_len(&self) -> usize {
        self.text.runs_len()
    }

    /// Draws `text` in `font` with its baseline's left end at `origin`,
    /// in the raster's coordinates, its glyphs scaled by `scale` (M19): the run
    /// is shaped at `size` and its glyphs placed from the scaled
    /// origin; a glyph is rasterized at the size the scale makes when
    /// the scale is the same both ways, which is as sharp as text of
    /// that size, and its outline is filled through the scale
    /// otherwise.
    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        &mut self,
        pixmap: &mut tiny_skia::Pixmap,
        (text, font): (&str, Font),
        origin: (f32, f32),
        size: f32,
        color: &Rgba8,
        clip: Clip,
        scale: (f32, f32),
    ) {
        let (x, y) = origin;
        let (sx, sy) = scale;
        let glyphs = self.text.shaped(font, text, size);
        for (drawn, g) in glyphs {
            let (gx, gy) = (x + g.x * sx, y + g.y * sy);
            let mask = if sx == sy {
                self.text.mask_for(drawn, g.glyph_id, size * sx)
            } else {
                self.text.scaled_mask(drawn, g.glyph_id, size, scale)
            };
            let base_x = gx + mask.left as f32;
            let base_y = gy + mask.top as f32;
            blit_mask(pixmap, mask, color, base_x, base_y, clip);
        }
    }

    /// Draws `list` whole onto `pixmap`, which is clear.
    fn draw_all(&mut self, pixmap: &mut tiny_skia::Pixmap, list: &DisplayList) {
        let state = State::new(pixmap.width(), pixmap.height());
        self.draw_items(pixmap, &list.items, state);
    }

    /// Whether the group `key`, a layer when `layer` says so, is
    /// composited from the layer held under its key (M19).
    fn is_held(&self, key: &GroupKey, layer: Option<LayerReason>) -> bool {
        layer.is_some() && self.layers.contains(key) && !self.doubled.contains(key)
    }

    /// Draws `items` onto `pixmap` from `state`, as a whole raster does:
    /// each through the groups it is in, a group held as a layer
    /// composited from it, and a group that needs a scratch of its own
    /// composited from one (M19).
    fn draw_items(&mut self, pixmap: &mut tiny_skia::Pixmap, items: &[DisplayItem], state: State) {
        self.draw_items_in(pixmap, items, state, None, None);
    }

    /// [`Self::draw_items`], passing over, when `cull` is given, each
    /// item whose extent in the coordinates of `items`, as
    /// [`Self::extents`] gives them, does not meet the area of those
    /// coordinates that `pixmap` holds: a tile of a layer, of which a
    /// frame or the time after it draws several from one list, each
    /// list a margin's height longer than what one tile shows (M19.4).
    /// The extents are what the partial redraw trusts to say where an
    /// item can change a pixel, so the tile comes out the same. When
    /// `need` is given, only its pixels of `pixmap` are read after, and
    /// an item whose [`bounds`] do not meet it is passed over, a group
    /// in it composited there alone: a group's scratch in a redraw of
    /// part of a frame, laid where the whole group's lies but read only
    /// where the region and what its filters read from it are.
    fn draw_items_in(
        &mut self,
        pixmap: &mut tiny_skia::Pixmap,
        items: &[DisplayItem],
        mut state: State,
        cull: Option<(&[Option<Clip>], Clip)>,
        need: Option<PixelRect>,
    ) {
        let (width, height) = (pixmap.width(), pixmap.height());
        let mut i = 0;
        while i < items.len() {
            let item = &items[i];
            if let DisplayItem::PushGroup {
                matrix,
                opacity,
                key,
                layer,
                mask,
                filters,
            } = item
                && (State::needs_scratch(matrix, *opacity)
                    || mask.is_some()
                    || filters.is_some()
                    || self.is_held(key, *layer))
            {
                let end = group_end(items, i);
                let composed = state.matrix().map_or(*matrix, |m| m.then(matrix));
                let held = self.is_held(key, *layer).then_some(*key);
                self.composite(
                    pixmap,
                    &items[i + 1..end],
                    composed,
                    *opacity,
                    state.clip(),
                    need.as_ref().map(std::slice::from_ref),
                    held,
                    mask.as_deref(),
                    filters.as_deref(),
                );
                i = end + 1;
                continue;
            }
            let clip = state.clip();
            let through = state.through();
            let drawn = !matches!(
                item,
                DisplayItem::PushClip { .. }
                    | DisplayItem::PopClip
                    | DisplayItem::PushGroup { .. }
                    | DisplayItem::PopGroup
            );
            let missed = drawn
                && need.is_some_and(|need| {
                    bounds(&mut self.text, item, &state, width, height)
                        .is_none_or(|b| b.intersect(need).is_none())
                });
            state.apply(item);
            let out = missed
                || drawn
                    && cull.is_some_and(|(extents, area)| {
                        !extents[i].is_some_and(|e| {
                            e.x0 < area.x1 && e.x1 > area.x0 && e.y0 < area.y1 && e.y1 > area.y0
                        })
                    });
            if !out {
                self.draw(pixmap, item, clip, through);
            }
            i += 1;
        }
    }

    /// The extent of each item of `items` in their own coordinates,
    /// by [`extent`] from where it is in the list, for
    /// [`Self::draw_items_in`] to cull by; `None` for a clip or a
    /// group's ends and for the items of a group composited whole.
    fn extents(&mut self, items: &[DisplayItem]) -> Vec<Option<Clip>> {
        let mut extents = vec![None; items.len()];
        let mut state = State::unbounded();
        let mut i = 0;
        while i < items.len() {
            let item = &items[i];
            if let DisplayItem::PushGroup {
                matrix,
                opacity,
                key,
                layer,
                mask,
                filters,
            } = item
                && (State::needs_scratch(matrix, *opacity)
                    || mask.is_some()
                    || filters.is_some()
                    || self.is_held(key, *layer))
            {
                i = group_end(items, i) + 1;
                continue;
            }
            extents[i] = extent(&mut self.text, item, &state);
            state.apply(item);
            i += 1;
        }
        extents
    }

    /// Composites the group `items`, whose coordinates `matrix` maps to
    /// `pixmap`'s, over `pixmap` with `opacity` under `clip`: from the
    /// layer `held` names, when one is (M19), else from a scratch. When
    /// the matrix only translates and scales, the scratch is in the
    /// pixmap's coordinates and the items are drawn through the matrix
    /// into it, so that the pixels are those a raster of them there
    /// would give, and the scratch is laid over the pixmap pixel for
    /// pixel; otherwise the scratch is in the group's own coordinates,
    /// and is resampled into the pixmap through the matrix, bilinearly.
    /// Only the pixels of `only`'s rectangles, which do not overlap, are
    /// written when it is given (M13.3), from one scratch drawn and
    /// filtered once for them all (2026-12-10: once for each, a blurred
    /// group the Verge's tile was redrawn in five rectangles of cost 24
    /// ms five times). A group whose scratch would have more pixels than
    /// a frame may is not drawn.
    #[allow(clippy::too_many_arguments)]
    fn composite(
        &mut self,
        pixmap: &mut tiny_skia::Pixmap,
        items: &[DisplayItem],
        matrix: Matrix,
        opacity: f32,
        clip: Clip,
        only: Option<&[PixelRect]>,
        held: Option<GroupKey>,
        mask: Option<&RoundedRect>,
        filters: Option<&[FilterOp]>,
    ) {
        let (width, height) = (pixmap.width(), pixmap.height());
        let Some(whole) = clip.pixels(width, height) else {
            return;
        };
        let spread = filters.map_or([0.0; 4], filter_reach);
        // The regions written, each a rectangle of `only` in the clip.
        let withins: Vec<PixelRect> = match only {
            Some(rects) => rects.iter().filter_map(|r| whole.intersect(*r)).collect(),
            None => vec![whole],
        };
        if withins.is_empty() {
            return;
        }
        if let Some(key) = held
            && self.composite_layer(pixmap, key, matrix, opacity, withins[0])
        {
            for &one in &withins[1..] {
                self.composite_layer(pixmap, key, matrix, opacity, one);
            }
            return;
        }
        // Laid over at no opacity, a pixel comes out as it was (`over`
        // keeps it to the bit), so nothing need be drawn (2026-12-10:
        // Proton keeps a group the viewport's size at opacity 0, whose
        // scratch was made and filled whole on every redraw).
        if opacity == 0.0 {
            return;
        }
        if matrix.translates_and_scales_only() {
            let (sx, sy, _, _) = matrix
                .scale_and_translation()
                .unwrap_or((1.0, 1.0, 0.0, 0.0));
            // Where the scratch lies is the group's and its clip's alone
            // (2026-12-09): the region a redraw asks for is cut from what
            // shows after.
            let Some((shown, (x0, y0, w, h))) = group_scratch(
                &mut self.text,
                items,
                matrix,
                mask,
                filters,
                whole,
                (width, height),
            ) else {
                return;
            };
            #[cfg(test)]
            SCRATCHES.with(|s| {
                s.borrow_mut()
                    .push((items.as_ptr() as usize, (x0, y0, w, h)))
            });
            let showns: Vec<PixelRect> = withins
                .iter()
                .filter_map(|one| shown.intersect(*one))
                .collect();
            let Some(around) = showns.iter().copied().reduce(PixelRect::union) else {
                return;
            };
            let Some(mut scratch) = tiny_skia::Pixmap::new(w, h) else {
                return;
            };
            // A redraw of part of a frame reads the scratch where it
            // writes and as far past as the filters read; what lies
            // further is not drawn.
            let need = only.and_then(|_| {
                let read = scratch_read(
                    Clip {
                        x0: around.x0 as f32 - x0 as f32,
                        y0: around.y0 as f32 - y0 as f32,
                        x1: around.x1 as f32 - x0 as f32,
                        y1: around.y1 as f32 - y0 as f32,
                    },
                    filters,
                    &matrix,
                );
                PixelRect::around(read.x0, read.y0, read.x1, read.y1, w, h)
            });
            let base = Matrix::translate(-(x0 as f32), -(y0 as f32), 0.0).then(&matrix);
            self.draw_items_in(
                &mut scratch,
                items,
                State::masked(w, h, base, mask),
                None,
                need,
            );
            if let Some(filters) = filters {
                apply_filters(&mut scratch, filters, (sx, sy));
            }
            apply_mask(&mut scratch, mask, &base);
            for shown in showns {
                blit(pixmap, &scratch, (x0, y0), opacity, shown);
            }
            return;
        }
        // The group's own coordinates: its items' reach there, within
        // what can land in the clip (never the region a redraw asks
        // for, 2026-12-09), two pixels more all round for the
        // resampling.
        let Some(inverse) = matrix.inverse() else {
            return;
        };
        let (wx, wy) = (whole.x0 as f32, whole.y0 as f32);
        let (ww, wh) = ((whole.x1 - whole.x0) as f32, (whole.y1 - whole.y0) as f32);
        let Some((lx0, ly0, lx1, ly1)) = landing_of(&inverse, wx, wy, ww, wh) else {
            return;
        };
        let landing = Clip {
            x0: lx0 - 2.0,
            y0: ly0 - 2.0,
            x1: lx1 + 2.0,
            y1: ly1 + 2.0,
        };
        let Some(reach) = reach(&mut self.text, items) else {
            return;
        };
        // The scratch is the whole reach, so that a region of it
        // composited alone (M13.3) samples the same texels from the
        // same place as the whole, to the bit; only a reach with more
        // pixels than a frame may have is cut to what can land in the
        // region.
        let reach = Clip {
            x0: reach.x0 - spread[0],
            y0: reach.y0 - spread[1],
            x1: reach.x1 + spread[2],
            y1: reach.y1 + spread[3],
        };
        let mut corners = whole_reach(reach);
        if !fits_a_frame(corners) {
            let cut = reach.intersect(landing);
            if cut.is_empty() {
                return;
            }
            corners = whole_reach(cut);
            if !fits_a_frame(corners) {
                return;
            }
        }
        let (gx0, gy0, gx1, gy1) = corners;
        let (gw, gh) = ((gx1 - gx0) as f64, (gy1 - gy0) as f64);
        if gw < 1.0 || gh < 1.0 {
            return;
        }
        let (gw, gh) = (gw as u32, gh as u32);
        // Where the scratch can land, mapped on through the matrix, a
        // texel more all round for the bilinear sampling and a pixel
        // for rounding: past it every sample is of texels beyond the
        // scratch, which are clear, and a pixel laid over with nothing
        // is as it was, so a region it does not meet is passed over
        // (2026-12-10: a turned, blurred image the Verge keeps below
        // the fold was drawn and filtered, 24 ms, for every tile and
        // every region drawn again, wherever they were).
        let lands = landing_of(
            &matrix,
            gx0 - 1.0,
            gy0 - 1.0,
            gx1 - gx0 + 2.0,
            gy1 - gy0 + 2.0,
        )
        .and_then(|(x0, y0, x1, y1)| {
            PixelRect::around(x0 - 1.0, y0 - 1.0, x1 + 1.0, y1 + 1.0, width, height)
        });
        let withins: Vec<PixelRect> = withins
            .into_iter()
            .filter(|one| lands.is_some_and(|lands| one.intersect(lands).is_some()))
            .collect();
        let Some(within) = withins.iter().copied().reduce(PixelRect::union) else {
            return;
        };
        let Some(mut scratch) = tiny_skia::Pixmap::new(gw, gh) else {
            return;
        };
        // A redraw of part of a frame samples the texels its region
        // lands on, two more all round, and as far past as the filters
        // read; what lies further is not drawn.
        let need = only.and_then(|_| {
            let read = scratch_read(
                Clip {
                    x0: within.x0 as f32,
                    y0: within.y0 as f32,
                    x1: within.x1 as f32,
                    y1: within.y1 as f32,
                },
                filters,
                &matrix,
            );
            let (lx0, ly0, lx1, ly1) = landing_of(
                &inverse,
                read.x0,
                read.y0,
                read.x1 - read.x0,
                read.y1 - read.y0,
            )?;
            PixelRect::around(
                lx0 - gx0 - 2.0,
                ly0 - gy0 - 2.0,
                lx1 - gx0 + 2.0,
                ly1 - gy0 + 2.0,
                gw,
                gh,
            )
        });
        let base = Matrix::translate(-gx0, -gy0, 0.0);
        self.draw_items_in(
            &mut scratch,
            items,
            State::masked(gw, gh, base, mask),
            None,
            need,
        );
        if let Some(filters) = filters {
            apply_filters(&mut scratch, filters, (1.0, 1.0));
        }
        apply_mask(&mut scratch, mask, &base);
        for within in withins {
            composite_pixmap(
                pixmap,
                &scratch,
                (gx0, gy0),
                &matrix,
                &inverse,
                opacity,
                within,
            );
        }
    }

    /// Composites the layer held under `key`, if one is, over `pixmap`
    /// by `matrix`, from the layer's coordinates to the pixmap's, at
    /// `opacity`, writing the pixels of `within` alone (M19): a whole
    /// layer as one pixmap, a layer of tiles each tile the region
    /// meets, marking what it used for the budget. Whether one was.
    fn composite_layer(
        &mut self,
        pixmap: &mut tiny_skia::Pixmap,
        key: GroupKey,
        matrix: Matrix,
        opacity: f32,
        within: PixelRect,
    ) -> bool {
        let frame = self.frame;
        let Some(layer) = self.layers.get_mut(&key) else {
            return false;
        };
        layer.used = frame;
        if let Some(inverse) = matrix.inverse() {
            match &mut layer.store {
                Store::Whole {
                    pixels: src,
                    origin,
                    scale,
                } => {
                    let matrix = unscaled(&matrix, *scale);
                    if let Some(inverse) = matrix.inverse() {
                        composite_pixmap(pixmap, src, *origin, &matrix, &inverse, opacity, within);
                    }
                }
                Store::Tiles { left, width, rows } => {
                    if whole_pixel_translation(&matrix).is_some() {
                        for (row, tile) in rows.iter_mut() {
                            let origin = (*left as f32, *row as f32 * TILE_HEIGHT as f32);
                            if composite_pixmap(
                                pixmap,
                                &tile.pixels,
                                origin,
                                &matrix,
                                &inverse,
                                opacity,
                                within,
                            ) {
                                tile.used = frame;
                            }
                        }
                    } else {
                        // Resampled across the tiles as one, so that the
                        // seams between them sample both sides.
                        let tiled = Tiled {
                            rows,
                            left: *left,
                            width: *width,
                        };
                        let (x0, y0, x1, y1) = tiled.reach();
                        if let Some((fx0, fy0, fx1, fy1)) = matrix.bounds(x0, y0, x1 - x0, y1 - y0)
                            && let Some(landed) = PixelRect::around(
                                fx0 - 1.0,
                                fy0 - 1.0,
                                fx1 + 1.0,
                                fy1 + 1.0,
                                pixmap.width(),
                                pixmap.height(),
                            )
                            .and_then(|r| r.intersect(within))
                        {
                            resample(pixmap, &tiled, &inverse, opacity, landed);
                            for tile in rows.values_mut() {
                                tile.used = frame;
                            }
                        }
                    }
                }
            }
        }
        if !self.layered.composited.contains(&key) {
            self.layered.composited.push(key);
        }
        true
    }

    /// Brings the layers of the groups among `items` up to date (M19):
    /// a group that is a layer is rasterized into its layer where its
    /// own items changed, inner groups first so that an outer one's
    /// raster finds them, and a layer the budget has no room for is let
    /// go, its group drawn as one that is no layer. `frame` is the walk's
    /// state in the raster's coordinates, for what can show; `local` in
    /// the coordinates of the layer being walked into, or the raster's
    /// outside every layer, where `extra` collects the rectangles whose
    /// pixels change for reasons the lists cannot tell: a group held as
    /// a layer that was not before, or the other way, is drawn another
    /// way, which can differ by a hair, so its reach is one. `seen` is
    /// the keys met: a key met twice names no layer, since a layer
    /// holds one group.
    fn update_layers(
        &mut self,
        items: &[DisplayItem],
        frame: &State,
        local: &State,
        seen: &mut HashSet<GroupKey>,
        extra: &mut Vec<Clip>,
    ) {
        let mut frame = frame.clone();
        let mut local = local.clone();
        let mut i = 0;
        while i < items.len() {
            let item = &items[i];
            if let DisplayItem::PushGroup {
                matrix,
                key,
                layer: Some(reason),
                ..
            } = item
            {
                let end = group_end(items, i);
                let inner = &items[i + 1..end];
                let composed = frame.matrix().map_or(*matrix, |m| m.then(matrix));
                let outward = local.matrix().map_or(*matrix, |m| m.then(matrix));
                let clip = frame.clip();
                // Whether it was held, asked before a group inside it of
                // the same key drops the layer.
                let was = self.layers.contains(key);
                let mut inner_frame = frame.clone();
                inner_frame.apply(item);
                let mut inner_extra = Vec::new();
                self.update_layers(
                    inner,
                    &inner_frame,
                    &State::unbounded(),
                    seen,
                    &mut inner_extra,
                );
                // A key two groups share is known before (`doubled_keys`):
                // the first group of it is drawn another way too, and its
                // reach is damage like the others'.
                let kept = if !self.doubled.contains(key) && seen.insert(*key) {
                    self.update_layer(*key, *reason, inner, &composed, clip, &inner_extra)
                } else {
                    self.layers.drop(*key);
                    self.doubled.insert(*key);
                    Kept::No
                };
                let held = kept != Kept::No;
                // The group's reach outside it, where it is drawn
                // another way now, or from a layer made anew, two
                // pixels more for the resampling; and what changed
                // inside it, which an outer layer's pixels of it hold
                // too.
                // Grown by the filters around the group here, which carry
                // its pixels as far (2026-12-09: a layer made where a group
                // of a key doubled had been drawn through, in a drop
                // shadow's group, left the shadow's copy of it stale).
                let s = local.spread();
                let grown = |c: Clip| Clip {
                    x0: c.x0 - s,
                    y0: c.y0 - s,
                    x1: c.x1 + s,
                    y1: c.y1 + s,
                };
                if (was != held || kept == Kept::Remade)
                    && let Some(reach) = reach(&mut self.text, inner)
                    && let Some(mapped) = outward_clip(&outward, reach)
                {
                    extra.push(grown(mapped));
                }
                for r in inner_extra {
                    if let Some(mapped) = outward_clip(&outward, r) {
                        extra.push(grown(mapped));
                    }
                }
                i = end + 1;
                continue;
            }
            frame.apply(item);
            local.apply(item);
            i += 1;
        }
    }

    /// Brings the layer of the group `key` up to date with `items`, its
    /// content in its own coordinates, which `composed` maps to the
    /// raster's, where `clip` is in force, `extra` being rectangles of
    /// it whose pixels changed for reasons its lists cannot tell: a
    /// scrolled group's as tiles (M19.4), another's as one pixmap.
    /// Whether the layer is held, and whether it was made anew.
    fn update_layer(
        &mut self,
        key: GroupKey,
        reason: LayerReason,
        items: &[DisplayItem],
        composed: &Matrix,
        clip: Clip,
        extra: &[Clip],
    ) -> Kept {
        let Some(visible) = visible_in(composed, clip) else {
            self.layers.drop(key);
            return Kept::No;
        };
        let mut old = self.layers.remove(&key);
        if old.as_ref().is_some_and(|layer| layer.reason != reason) {
            old = None;
        }
        let shape = old.as_ref().map(Layer::shape);
        // Tiles are drawn at a pixel to a pixel: a scrolled group under a
        // display's scale (M32.4) is kept whole at its scale instead, or
        // drawn through when too large to keep, rather than drawn small
        // and stretched (its scrolling then repaints, recorded).
        let kept = match reason {
            LayerReason::Scrolled if raster_scale(composed) == (1.0, 1.0) => {
                self.update_tiles(key, reason, old, items, visible, extra)
            }
            LayerReason::Scrolled
            | LayerReason::Transformed
            | LayerReason::WillChange
            | LayerReason::Canvas => self.update_whole(key, reason, old, items, composed, extra),
        };
        match kept {
            Some(layer) => {
                let remade = shape.is_some_and(|shape| shape != layer.shape());
                self.layers.insert(key, layer);
                if remade { Kept::Remade } else { Kept::Updated }
            }
            None => Kept::No,
        }
    }

    /// The layer of the group `key` kept whole: one pixmap of the
    /// items' reach, a clear texel all round, drawn at the scale of
    /// `composed`, its matrix to the raster, and drawn again where the
    /// items changed since `old`, whose pixmap is kept when the reach
    /// is where it was and the scale what it was. `None` when the
    /// items draw nothing, or the budget has no room.
    fn update_whole(
        &mut self,
        key: GroupKey,
        reason: LayerReason,
        old: Option<Layer<tiny_skia::Pixmap>>,
        items: &[DisplayItem],
        composed: &Matrix,
        extra: &[Clip],
    ) -> Option<Layer<tiny_skia::Pixmap>> {
        let scale = raster_scale(composed);
        let (sx, sy) = scale;
        let reach = reach_at(&mut self.text, items, scale)?;
        let corners = whole_reach(reach);
        if !fits_a_frame(corners) {
            return None;
        }
        let (gx0, gy0, gx1, gy1) = corners;
        let (gw, gh) = ((gx1 - gx0) as f64, (gy1 - gy0) as f64);
        if gw < 1.0 || gh < 1.0 {
            return None;
        }
        let (gw, gh) = (gw as u32, gh as u32);
        let origin = (gx0, gy0);
        let base = Matrix::translate(-gx0, -gy0, 0.0).then(&Matrix::scale(sx, sy, 1.0));
        let extra: Vec<PixelRect> = extra
            .iter()
            .filter_map(|r| {
                PixelRect::around(
                    r.x0 * sx - gx0,
                    r.y0 * sy - gy0,
                    r.x1 * sx - gx0,
                    r.y1 * sy - gy0,
                    gw,
                    gh,
                )
            })
            .collect();
        if let Some(Layer {
            store:
                Store::Whole {
                    pixels: mut pixmap,
                    origin: was,
                    scale: was_at,
                },
            items: were,
            ..
        }) = old
            && was == origin
            && was_at == scale
            && pixmap.width() == gw
            && pixmap.height() == gh
        {
            let same = were == items;
            if !same || !extra.is_empty() {
                let partial = gw <= MAX_PARTIAL_SIDE && gh <= MAX_PARTIAL_SIDE;
                let mut rects = damaged(&mut self.text, &were, items, gw, gh, Some(base));
                rects.extend(extra);
                let rects = merge(rects);
                let area: u64 = rects.iter().map(|r| r.area()).sum();
                if partial && area * 2 < gw as u64 * gh as u64 {
                    self.redraw(&mut pixmap, items, &rects, Some(base));
                } else {
                    pixmap.fill(tiny_skia::Color::TRANSPARENT);
                    self.draw_items(&mut pixmap, items, State::based(gw, gh, base));
                }
                if !rects.is_empty() {
                    self.layered.rasterized.push((key, 1));
                }
            }
            return Some(Layer {
                reason,
                // The items unchanged are kept rather than copied.
                items: if same { were } else { items.to_vec() },
                store: Store::Whole {
                    pixels: pixmap,
                    origin,
                    scale,
                },
                used: self.frame,
            });
        }
        if !self
            .layers
            .reserve(gw as usize * gh as usize * 4, 0, self.frame)
        {
            return None;
        }
        let mut pixmap = tiny_skia::Pixmap::new(gw, gh)?;
        self.draw_items(&mut pixmap, items, State::based(gw, gh, base));
        self.layered.rasterized.push((key, 1));
        Some(Layer {
            reason,
            items: items.to_vec(),
            store: Store::Whole {
                pixels: pixmap,
                origin,
                scale,
            },
            used: self.frame,
        })
    }

    /// The layer of the scrolled group `key` kept as tiles (M19.4):
    /// strips as wide as what of the group can show, `visible`, the
    /// tiles that meet it drawn now, those within a `visible`'s height
    /// above and below it, the margin, left for the time after the
    /// frame, and those further off let go. The tiles of `old` are
    /// kept when the strips are where they were, drawn again where the
    /// items changed. `None` when the budget has no room for a tile the
    /// raster shows.
    fn update_tiles(
        &mut self,
        key: GroupKey,
        reason: LayerReason,
        old: Option<Layer<tiny_skia::Pixmap>>,
        items: &[DisplayItem],
        (vx0, vy0, vx1, vy1): (f32, f32, f32, f32),
        extra: &[Clip],
    ) -> Option<Layer<tiny_skia::Pixmap>> {
        let (left, right) = (vx0.floor(), vx1.ceil());
        if !(left.is_finite() && right.is_finite())
            || right - left < 1.0
            || right - left > MAX_PARTIAL_SIDE as f32
            || left.abs() > 1e8
        {
            return None;
        }
        let (left, width) = (left as i32, (right - left) as u32);
        let tall = TILE_HEIGHT;
        let now = tile_rows(vy0, vy1);
        let span = vy1 - vy0;
        let margin = tile_rows(vy0 - span, vy1 + span);
        let tile_bytes = width as usize * tall as usize * 4;
        let base = |row: i32| Matrix::translate(-(left as f32), -(row as f32 * tall as f32), 0.0);
        let area = |row: i32| tile_area(left, width, row);
        // The items' extents, found once for all the tiles drawn whole.
        let mut extents: Option<Vec<Option<Clip>>> = None;
        let mut rows: BTreeMap<i32, Tile<tiny_skia::Pixmap>> = BTreeMap::new();
        let mut drawn = 0u32;
        // The items, kept rather than copied when they are unchanged.
        let mut kept_items = None;
        if let Some(Layer {
            store:
                Store::Tiles {
                    left: had_left,
                    width: had_width,
                    rows: had,
                },
            items: were,
            ..
        }) = old
            && had_left == left
            && had_width == width
        {
            rows = had
                .into_iter()
                .filter(|(row, _)| margin.contains(row))
                .collect();
            let same = were == items;
            if (!same || !extra.is_empty()) && !rows.is_empty() {
                // The damage over the rows held, end to end, in the
                // coordinates of the first, cut to each tile.
                let first = *rows.keys().next().expect("a row");
                let last = *rows.keys().next_back().expect("a row");
                let height = ((last - first + 1) as u32).saturating_mul(tall);
                let top = first as f32 * tall as f32;
                let mut rects = damaged(
                    &mut self.text,
                    &were,
                    items,
                    width,
                    height,
                    Some(base(first)),
                );
                rects.extend(extra.iter().filter_map(|r| {
                    PixelRect::around(
                        r.x0 - left as f32,
                        r.y0 - top,
                        r.x1 - left as f32,
                        r.y1 - top,
                        width,
                        height,
                    )
                }));
                // Each tile's rectangles merged where they touch, and
                // drawn again one by one while they are less than half
                // of it (2026-12-10: their union was, so that the
                // Verge's tiles, a few strips and a border apart, were
                // drawn whole).
                let mut per_row: BTreeMap<i32, Vec<PixelRect>> = BTreeMap::new();
                for rect in rects {
                    for offset in tile_rows(rect.y0 as f32, rect.y1 as f32) {
                        let row = first + offset;
                        if !rows.contains_key(&row) {
                            continue;
                        }
                        let ty = offset as i64 * tall as i64;
                        let Some(cut) = PixelRect::new(
                            rect.x0 as i64,
                            rect.y0 as i64 - ty,
                            rect.x1 as i64,
                            (rect.y1 as i64 - ty).min(tall as i64),
                        ) else {
                            continue;
                        };
                        per_row.entry(row).or_default().push(cut);
                    }
                }
                let partial = width <= MAX_PARTIAL_SIDE;
                for (row, cuts) in per_row {
                    let tile = rows.get_mut(&row).expect("a row held");
                    let cuts = merge(cuts);
                    let damage: u64 = cuts.iter().map(|r| r.area()).sum();
                    if partial && damage * 2 < width as u64 * tall as u64 {
                        self.redraw(&mut tile.pixels, items, &cuts, Some(base(row)));
                    } else {
                        tile.pixels.fill(tiny_skia::Color::TRANSPARENT);
                        let extents = extents.get_or_insert_with(|| self.extents(items));
                        self.draw_items_in(
                            &mut tile.pixels,
                            items,
                            State::based(width, tall, base(row)),
                            Some((extents, area(row))),
                            None,
                        );
                    }
                    drawn += 1;
                }
            }
            if same {
                kept_items = Some(were);
            }
        }
        // The tiles the raster shows, which it cannot do without.
        let mut held: usize = rows.values().map(|t| t.pixels.bytes()).sum();
        for row in now.clone() {
            if let Some(tile) = rows.get_mut(&row) {
                tile.used = self.frame;
                continue;
            }
            if !self.layers.reserve(tile_bytes, held, self.frame) {
                return None;
            }
            let mut pixmap = tiny_skia::Pixmap::new(width, tall)?;
            let extents = extents.get_or_insert_with(|| self.extents(items));
            self.draw_items_in(
                &mut pixmap,
                items,
                State::based(width, tall, base(row)),
                Some((extents, area(row))),
                None,
            );
            held += tile_bytes;
            drawn += 1;
            rows.insert(
                row,
                Tile {
                    pixels: pixmap,
                    used: self.frame,
                },
            );
        }
        // The margin's tiles missing, for the time after the frame.
        let middle = (*now.start() as i64 + *now.end() as i64) / 2;
        for row in margin {
            if !rows.contains_key(&row) {
                self.deferred.push((
                    key,
                    row,
                    (row as i64 - middle).unsigned_abs().min(i32::MAX as u64) as i32,
                ));
            }
        }
        if drawn > 0 {
            self.layered.rasterized.push((key, drawn));
        }
        Some(Layer {
            reason,
            items: kept_items.unwrap_or_else(|| items.to_vec()),
            store: Store::Tiles { left, width, rows },
            used: self.frame,
        })
    }

    /// Draws the tiles of the margin not yet drawn, nearest the
    /// viewport first, while there is time for one more before
    /// `until`, as long as the last one took, and room under the budget
    /// without letting anything go (M19.4); the rest are kept for a
    /// later call. How many it drew.
    fn prepaint(&mut self, until: Instant) -> u32 {
        let mut deferred = std::mem::take(&mut self.deferred);
        deferred.sort_by_key(|(_, _, distance)| *distance);
        let mut drawn = 0;
        // Each layer's items' extents, found once for its tiles.
        let mut extents: HashMap<GroupKey, Vec<Option<Clip>>> = HashMap::new();
        let mut rest = deferred.into_iter();
        for (key, row, distance) in rest.by_ref() {
            let now = Instant::now();
            if now + self.tile_time >= until {
                self.deferred.push((key, row, distance));
                break;
            }
            let Some(mut layer) = self.layers.remove(&key) else {
                continue;
            };
            if let Store::Tiles { left, width, rows } = &mut layer.store
                && !rows.contains_key(&row)
            {
                let (left, width) = (*left, *width);
                let tile_bytes = width as usize * TILE_HEIGHT as usize * 4;
                if self.layers.bytes() + layer.bytes() + tile_bytes > self.layers.budget() {
                    self.layers.insert(key, layer);
                    self.deferred.push((key, row, distance));
                    break;
                }
                if let Some(mut pixmap) = tiny_skia::Pixmap::new(width, TILE_HEIGHT) {
                    let base =
                        Matrix::translate(-(left as f32), -(row as f32 * TILE_HEIGHT as f32), 0.0);
                    if let std::collections::hash_map::Entry::Vacant(empty) = extents.entry(key) {
                        empty.insert(self.extents(&layer.items));
                    }
                    self.draw_items_in(
                        &mut pixmap,
                        &layer.items,
                        State::based(width, TILE_HEIGHT, base),
                        Some((&extents[&key], tile_area(left, width, row))),
                        None,
                    );
                    if let Store::Tiles { rows, .. } = &mut layer.store {
                        rows.insert(
                            row,
                            Tile {
                                pixels: pixmap,
                                used: self.frame,
                            },
                        );
                    }
                    drawn += 1;
                    self.tile_time = now.elapsed();
                }
            }
            self.layers.insert(key, layer);
        }
        self.deferred.extend(rest);
        self.layered.prepainted += drawn;
        drawn
    }

    /// The frame of `list`, `width` by `height`, drawn as
    /// [`RenderBackend::rasterize`] says, from the last frame where it
    /// can be; `None` for a size refused. The caller keeps it, and the
    /// list, as the last frame.
    fn draw_frame(
        &mut self,
        list: &DisplayList,
        width: u32,
        height: u32,
    ) -> Option<tiny_skia::Pixmap> {
        self.redrawn = Redrawn::Whole;
        self.frame += 1;
        self.layered = Layered::default();
        self.deferred.clear();
        self.doubled = doubled_keys(&list.items);
        let last = self.retained.take();
        if width as u64 * height as u64 > MAX_FRAME_PIXELS {
            return None;
        }
        // The layers first (M19): this frame's are marked, so that the
        // budget never lets one go for another, then each is drawn
        // where its items changed, and the groups whose layer came or
        // went are damage.
        let base = State::new(width, height);
        self.layers.mark(&list.items, &base, self.frame);
        let mut seen = HashSet::new();
        let mut transitions = Vec::new();
        self.update_layers(&list.items, &base, &base, &mut seen, &mut transitions);
        let transitions: Vec<PixelRect> = transitions
            .into_iter()
            .filter_map(|r| PixelRect::around(r.x0, r.y0, r.x1, r.y1, width, height))
            .collect();
        // The last frame, when it is this size, drawn again where the
        // lists differ; otherwise a frame drawn whole, on a new pixmap,
        // which comes cleared.
        let partial = width <= MAX_PARTIAL_SIDE && height <= MAX_PARTIAL_SIDE;
        // A frame drawn whole reuses the last one's pixmap, cleared,
        // when it is the size: a new one is four bytes a pixel the
        // system must find and zero again, at every frame of a scroll.
        let mut spare = None;
        let redrawn = last
            .filter(|r| r.pixmap.width() == width && r.pixmap.height() == height)
            .and_then(
                |Retained {
                     list: old,
                     mut pixmap,
                 }| {
                    if !partial {
                        spare = Some(pixmap);
                        return None;
                    }
                    // A scroll moves the last frame's pixels along, and
                    // what remains is drawn again (M19.4).
                    let (shift, mut rects) =
                        match self.scroll_damage(&old.items, &list.items, width, height) {
                            Some((shift, rects)) => (Some(shift), rects),
                            None => (
                                None,
                                damaged(
                                    &mut self.text,
                                    &old.items,
                                    &list.items,
                                    width,
                                    height,
                                    None,
                                ),
                            ),
                        };
                    rects.extend(transitions);
                    let rects = merge(rects);
                    let area: u64 = rects.iter().map(|r| r.area()).sum();
                    if area * 2 >= width as u64 * height as u64 {
                        spare = Some(pixmap);
                        return None;
                    }
                    if let Some(shift) = shift {
                        shift_pixels(&mut pixmap, shift);
                        self.layered.moved = Some((shift.dx, shift.dy));
                    }
                    self.redraw(&mut pixmap, &list.items, &rects, None);
                    self.redrawn = Redrawn::Rects(rects);
                    Some(pixmap)
                },
            );
        let pixmap = match redrawn {
            Some(pixmap) => pixmap,
            None => {
                let mut pixmap = match spare {
                    Some(mut pixmap) => {
                        pixmap.fill(tiny_skia::Color::TRANSPARENT);
                        pixmap
                    }
                    None => tiny_skia::Pixmap::new(width, height)?,
                };
                self.draw_all(&mut pixmap, list);
                pixmap
            }
        };
        self.layers.trim();
        Some(pixmap)
    }

    /// How `b` differs from `a`, the lists of two frames of a `width`
    /// by `height` raster, when it scrolls (M19.4): when the only
    /// groups whose state changed between them are scrolled layers the
    /// backend holds, all moved by the same whole pixels under the same
    /// clip, the move, and the damage that remains once the last
    /// frame's pixels in that clip, the region, are moved along with
    /// them: the strip the move uncovers; what changed inside the
    /// groups, where it is now; and everything else the region holds,
    /// where it is and where the move took its pixels, but for a
    /// rectangle under the groups that covers the region, whose pixels
    /// are its own colour wherever they move. `None` when the frame is
    /// no such scroll, or a group that stays has changed inside, which
    /// the damage of a whole list then finds.
    fn scroll_damage(
        &mut self,
        a: &[DisplayItem],
        b: &[DisplayItem],
        width: u32,
        height: u32,
    ) -> Option<(Shift, Vec<PixelRect>)> {
        let (top_a, top_b) = (entries(a), entries(b));
        if top_a.len() != top_b.len() {
            return None;
        }
        let frame = State::new(width, height);
        // The move, the clip it is under, and the groups that make it.
        let mut shift: Option<Shift> = None;
        let mut moving = Vec::new();
        let mut state = frame.clone();
        for (&ea, &eb) in top_a.iter().zip(&top_b) {
            match (ea, eb) {
                (Entry::Item(i), Entry::Item(j)) => {
                    let clips = |item: &DisplayItem| {
                        matches!(item, DisplayItem::PushClip { .. } | DisplayItem::PopClip)
                    };
                    if (clips(&a[i]) || clips(&b[j])) && a[i] != b[j] {
                        return None;
                    }
                    state.apply(&b[j]);
                }
                (Entry::Group(i, ei), Entry::Group(j, ej)) => {
                    let (
                        DisplayItem::PushGroup {
                            matrix: was,
                            opacity: oa,
                            key: ka,
                            layer: la,
                            mask: None,
                            filters: None,
                        },
                        DisplayItem::PushGroup {
                            matrix: now,
                            opacity: ob,
                            key: kb,
                            layer: lb,
                            mask: None,
                            filters: None,
                        },
                    ) = (&a[i], &b[j])
                    else {
                        return None;
                    };
                    if (oa, ka, la) != (ob, kb, lb) {
                        return None;
                    }
                    if was == now {
                        // A group that stays: as it was, inside too.
                        if a[i..ei] != b[j..ej] {
                            return None;
                        }
                        continue;
                    }
                    let held = *lb == Some(LayerReason::Scrolled) && self.is_held(kb, *lb);
                    let moved = moved_by(was, now)?;
                    let region = state.clip().pixels(width, height)?;
                    if !held {
                        return None;
                    }
                    let this = Shift {
                        region,
                        dx: moved.0,
                        dy: moved.1,
                    };
                    if shift.is_some_and(|s| s != this) {
                        return None;
                    }
                    shift = Some(this);
                    moving.push((i, ei, j, ej, *now));
                }
                _ => return None,
            }
        }
        let shift = shift?;
        let Shift { region, dx, dy } = shift;
        let (rw, rh) = (
            (region.x1 - region.x0) as i64,
            (region.y1 - region.y0) as i64,
        );
        if dx.abs() >= rw || dy.abs() >= rh {
            return None;
        }
        let mut rects = Vec::new();
        // The strip the move uncovers, across and down.
        let (x0, y0, x1, y1) = (
            region.x0 as i64,
            region.y0 as i64,
            region.x1 as i64,
            region.y1 as i64,
        );
        if dy > 0 {
            rects.extend(PixelRect::new(x0, y0, x1, y0 + dy));
        } else if dy < 0 {
            rects.extend(PixelRect::new(x0, y1 + dy, x1, y1));
        }
        if dx > 0 {
            rects.extend(PixelRect::new(x0, y0, x0 + dx, y1));
        } else if dx < 0 {
            rects.extend(PixelRect::new(x1 + dx, y0, x1, y1));
        }
        // What changed inside the groups that moved, where it is now.
        for &(i, ei, j, ej, now) in &moving {
            rects.extend(damaged(
                &mut self.text,
                &a[i + 1..ei],
                &b[j + 1..ej],
                width,
                height,
                Some(now),
            ));
        }
        // Everything else in the region, in either list: where the move
        // took its pixels and where it is now. A rectangle is one colour
        // along the move, so of one only the ends the move uncovered or
        // covered differ: the backdrop under the groups and a scrollbar's
        // track the move does not reach out of are not damage.
        let frame_rect = PixelRect {
            x0: 0,
            y0: 0,
            x1: width,
            y1: height,
        };
        let moved = |r: PixelRect| {
            PixelRect::new(
                r.x0 as i64 + dx,
                r.y0 as i64 + dy,
                r.x1 as i64 + dx,
                r.y1 as i64 + dy,
            )
            .and_then(|g| g.intersect(frame_rect))
        };
        // The pixels a rectangle whose edges are at `e`, `(x0, y0, x1,
        // y1)`, changes when it moves along one axis: the two strips
        // across it the move sweeps its edges over, to the pixels the
        // edges cover in part, anti-aliased, but no further.
        let ends = |e: Clip| -> Vec<PixelRect> {
            let swept = |a: f32, d: f32| (a.min(a + d), a.max(a + d));
            let strips = if dx == 0 {
                let ((a0, a1), (b0, b1)) = (swept(e.y0, dy as f32), swept(e.y1, dy as f32));
                [
                    PixelRect::around(e.x0, a0, e.x1, a1, width, height),
                    PixelRect::around(e.x0, b0, e.x1, b1, width, height),
                ]
            } else {
                let ((a0, a1), (b0, b1)) = (swept(e.x0, dx as f32), swept(e.x1, dx as f32));
                [
                    PixelRect::around(a0, e.y0, a1, e.y1, width, height),
                    PixelRect::around(b0, e.y0, b1, e.y1, width, height),
                ]
            };
            strips.into_iter().flatten().collect()
        };
        for (list, top, side) in [(a, &top_a, 0), (b, &top_b, 1)] {
            let starts: Vec<usize> = moving
                .iter()
                .map(|m| if side == 0 { m.0 } else { m.2 })
                .collect();
            let mut state = frame.clone();
            for &entry in top.iter() {
                let (reach, solid) = match entry {
                    Entry::Item(i) => {
                        let item = &list[i];
                        let reach = bounds(&mut self.text, item, &state, width, height);
                        let solid = match item {
                            DisplayItem::Rect { .. } => extent(&mut self.text, item, &state),
                            _ => None,
                        };
                        state.apply(item);
                        (reach, solid)
                    }
                    Entry::Group(i, _) if starts.contains(&i) => continue,
                    Entry::Group(i, ei) => {
                        let DisplayItem::PushGroup { matrix, .. } = &list[i] else {
                            continue;
                        };
                        let composed = state.matrix().map_or(*matrix, |m| m.then(matrix));
                        let reach = reach(&mut self.text, &list[i + 1..ei])
                            .and_then(|r| outward_clip(&composed, r))
                            .and_then(|c| {
                                let c = c.intersect(state.clip());
                                PixelRect::around(c.x0, c.y0, c.x1, c.y1, width, height)
                            });
                        (reach, None)
                    }
                };
                let Some(reach) = reach else {
                    continue;
                };
                if !reach.touches(region) {
                    continue;
                }
                if let Some(edges) = solid.filter(|_| dx == 0 || dy == 0) {
                    rects.extend(ends(edges));
                } else {
                    rects.push(reach);
                    rects.extend(moved(reach));
                }
            }
        }
        // The items outside the groups that changed, wherever they are.
        let mut sa = frame.clone();
        let mut sb = frame;
        for (&ea, &eb) in top_a.iter().zip(&top_b) {
            if let (Entry::Item(i), Entry::Item(j)) = (ea, eb) {
                if a[i] != b[j] {
                    rects.extend(bounds(&mut self.text, &a[i], &sa, width, height));
                    rects.extend(bounds(&mut self.text, &b[j], &sb, width, height));
                }
                sa.apply(&a[i]);
                sb.apply(&b[j]);
            }
        }
        Some((shift, rects))
    }

    /// Draws one item under `clip`, through the scale and translation
    /// `(sx, sy, tx, ty)` of the groups it is in, as a whole raster does.
    fn draw(
        &mut self,
        pixmap: &mut tiny_skia::Pixmap,
        item: &DisplayItem,
        clip: Clip,
        (sx, sy, tx, ty): (f32, f32, f32, f32),
    ) {
        let point = |(x, y): (f32, f32)| (x * sx + tx, y * sy + ty);
        #[cfg(test)]
        DRAWN.with(|d| d.set(d.get() + 1));
        match item {
            DisplayItem::PushClip { .. }
            | DisplayItem::PopClip
            | DisplayItem::PushGroup { .. }
            | DisplayItem::PopGroup => {}
            DisplayItem::Rect { x, y, w, h, color } => {
                let r = Clip::new(x * sx + tx, y * sy + ty, w * sx, h * sy).intersect(clip);
                if r.is_empty() {
                    return;
                }
                let Some(rect) = tiny_skia::Rect::from_ltrb(r.x0, r.y0, r.x1, r.y1) else {
                    return;
                };
                let path = tiny_skia::PathBuilder::from_rect(rect);
                let mut paint = tiny_skia::Paint::default();
                paint.set_color(tiny_skia::Color::from_rgba8(
                    color.r, color.g, color.b, color.a,
                ));
                paint.anti_alias = true;
                pixmap.fill_path(
                    &path,
                    &paint,
                    tiny_skia::FillRule::Winding,
                    tiny_skia::Transform::identity(),
                    None,
                );
            }
            DisplayItem::Border {
                x,
                y,
                w,
                h,
                widths: [top, right, bottom, left],
                color,
            } => {
                let outer = Clip::new(x * sx + tx, y * sy + ty, w * sx, h * sy);
                let inner = Clip {
                    x0: outer.x0 + left * sx,
                    y0: outer.y0 + top * sy,
                    x1: outer.x1 - right * sx,
                    y1: outer.y1 - bottom * sy,
                };
                fill_band(pixmap, outer.intersect(clip), inner.intersect(clip), color);
            }
            DisplayItem::Text {
                text,
                x,
                y,
                size,
                color,
                font,
            } => {
                if clip.is_empty() {
                    return;
                }
                self.draw_text(
                    pixmap,
                    (text, *font),
                    point((*x, *y)),
                    *size,
                    color,
                    clip,
                    (sx, sy),
                );
            }
            // No anti-aliasing for a quad: quads that share an
            // edge must tile it without a seam (a border's bands in
            // one colour). A polygon is anti-aliased by the exact
            // area of each pixel it covers: its mitres to sides of
            // another colour blend by their share of the pixel, as
            // a browser's do (M11), and its axis-aligned edges lie
            // on whole pixels, where the area is all or nothing.
            DisplayItem::Quad { points, color } => {
                fill_polygon(pixmap, &points.map(point), color, clip);
            }
            DisplayItem::Polygon { points, color } => {
                let frame = PixelRect {
                    x0: 0,
                    y0: 0,
                    x1: pixmap.width(),
                    y1: pixmap.height(),
                };
                let points: Vec<(f32, f32)> = points.iter().map(|p| point(*p)).collect();
                fill_polygon_by_area(pixmap, &points, color, clip, frame);
            }
            DisplayItem::Path { contours, color } => {
                let frame = PixelRect {
                    x0: 0,
                    y0: 0,
                    x1: pixmap.width(),
                    y1: pixmap.height(),
                };
                let contours: Vec<Vec<(f32, f32)>> = contours
                    .iter()
                    .map(|c| c.iter().map(|p| point(*p)).collect())
                    .collect();
                fill_contours_by_area(pixmap, &contours, color, clip, frame);
            }
            DisplayItem::Shadow { .. } => {
                let frame = PixelRect {
                    x0: 0,
                    y0: 0,
                    x1: pixmap.width(),
                    y1: pixmap.height(),
                };
                fill_shadow(pixmap, item, clip, (sx, sy, tx, ty), frame);
            }
            DisplayItem::TextShadow { color, .. } => {
                let frame = PixelRect {
                    x0: 0,
                    y0: 0,
                    x1: pixmap.width(),
                    y1: pixmap.height(),
                };
                let size = (pixmap.width(), pixmap.height());
                if let Some(coverage) =
                    text_shadow_coverage(&mut self.text, item, clip, (sx, sy, tx, ty), size)
                {
                    blend_coverage(pixmap, &coverage, color, frame);
                }
            }
            DisplayItem::Image {
                x,
                y,
                w,
                h,
                image,
                sharp,
            } => {
                let dest = Clip::new(x * sx + tx, y * sy + ty, w * sx, h * sy);
                let r = dest.intersect(clip);
                if r.is_empty() || dest.is_empty() {
                    return;
                }
                let Some((pixels, iw, ih)) = self.turned.pixels(image) else {
                    return;
                };
                let Some(source) = tiny_skia::PixmapRef::from_bytes(&pixels, iw, ih) else {
                    return;
                };
                draw_image(pixmap, source, dest, r, *sharp, false);
            }
            DisplayItem::Pattern {
                x,
                y,
                w,
                h,
                tile,
                gap,
                repeat,
                image,
                sharp,
            } => {
                let fills = pattern_fills(
                    [*x, *y, *w, *h],
                    *tile,
                    *gap,
                    *repeat,
                    clip,
                    (sx, sy, tx, ty),
                );
                if fills.is_empty() {
                    return;
                }
                let Some((pixels, iw, ih)) = self.turned.pixels(image) else {
                    return;
                };
                let Some(source) = tiny_skia::PixmapRef::from_bytes(&pixels, iw, ih) else {
                    return;
                };
                for one in fills {
                    draw_image(pixmap, source, one.tile, one.fill, *sharp, one.repeat);
                }
            }
        }
    }

    /// Draws `items` again inside `rects` of `pixmap`, which holds
    /// their last raster, in coordinates the lists' mapped by `base`,
    /// if given: the rectangles, which do not overlap, are cleared,
    /// then every item that can change a pixel in one is drawn again
    /// there (see the type's documentation), every clip and its end met
    /// whatever its place, so that the pixels inside come out as a
    /// whole raster's. A group composited from a layer or a scratch is
    /// composited again, inside each rectangle alone (M19). The items
    /// are walked once for all the rectangles (2026-12-10: once each,
    /// five rectangles of a tile cost more than the tile drawn whole).
    fn redraw(
        &mut self,
        pixmap: &mut tiny_skia::Pixmap,
        items: &[DisplayItem],
        rects: &[PixelRect],
        base: Option<Matrix>,
    ) {
        let (width, height) = (pixmap.width(), pixmap.height());
        let row = width as usize * 4;
        for rect in rects {
            let (x0, x1) = (rect.x0 as usize * 4, rect.x1 as usize * 4);
            for y in rect.y0 as usize..rect.y1 as usize {
                pixmap.data_mut()[y * row + x0..y * row + x1].fill(0);
            }
        }
        let Some(around) = rects.iter().copied().reduce(PixelRect::union) else {
            return;
        };
        let mut state = match base {
            Some(base) => State::based(width, height, base),
            None => State::new(width, height),
        };
        let mut i = 0;
        while i < items.len() {
            let item = &items[i];
            if let DisplayItem::PushGroup {
                matrix,
                opacity,
                key,
                layer,
                mask,
                filters,
            } = item
                && (State::needs_scratch(matrix, *opacity)
                    || mask.is_some()
                    || filters.is_some()
                    || self.is_held(key, *layer))
            {
                let end = group_end(items, i);
                let composed = state.matrix().map_or(*matrix, |m| m.then(matrix));
                let held = self.is_held(key, *layer).then_some(*key);
                self.composite(
                    pixmap,
                    &items[i + 1..end],
                    composed,
                    *opacity,
                    state.clip(),
                    Some(rects),
                    held,
                    mask.as_deref(),
                    filters.as_deref(),
                );
                i = end + 1;
                continue;
            }
            i += 1;
            let clip = state.clip();
            let through = state.through();
            let bounds = bounds(&mut self.text, item, &state, width, height);
            state.apply(item);
            let Some(bounds) = bounds else {
                continue;
            };
            if bounds.intersect(around).is_none() {
                continue;
            }
            for &rect in rects {
                if bounds.intersect(rect).is_some() {
                    self.redraw_item(pixmap, item, bounds, rect, clip, through);
                }
            }
        }
    }

    /// Draws `item`, which reaches `bounds` in `pixmap`, under `clip`
    /// and through `through`, inside `rect` alone, for [`Self::redraw`].
    fn redraw_item(
        &mut self,
        pixmap: &mut tiny_skia::Pixmap,
        item: &DisplayItem,
        bounds: PixelRect,
        rect: PixelRect,
        clip: Clip,
        through: (f32, f32, f32, f32),
    ) {
        let (width, height) = (pixmap.width(), pixmap.height());
        let inside = rect.clip();
        if rect.contains(bounds) {
            self.draw(pixmap, item, clip, through);
            return;
        }
        match item {
            DisplayItem::Rect { .. }
            | DisplayItem::Border { .. }
            | DisplayItem::Text { .. }
            | DisplayItem::TextShadow { .. }
            | DisplayItem::Image { .. }
            | DisplayItem::Pattern { .. } => {
                self.draw(pixmap, item, clip.intersect(inside), through);
            }
            DisplayItem::Polygon { points, color } => {
                let (sx, sy, tx, ty) = through;
                let points: Vec<(f32, f32)> = points
                    .iter()
                    .map(|(x, y)| (x * sx + tx, y * sy + ty))
                    .collect();
                fill_polygon_by_area(pixmap, &points, color, clip, rect);
            }
            DisplayItem::Path { contours, color } => {
                let (sx, sy, tx, ty) = through;
                let contours: Vec<Vec<(f32, f32)>> = contours
                    .iter()
                    .map(|c| c.iter().map(|(x, y)| (x * sx + tx, y * sy + ty)).collect())
                    .collect();
                fill_contours_by_area(pixmap, &contours, color, clip, rect);
            }
            DisplayItem::Shadow { .. } => {
                fill_shadow(pixmap, item, clip, through, rect);
            }
            DisplayItem::Quad { .. } => {
                // Drawn on a copy of what is under it, of which
                // only the part inside the rectangle comes back.
                let mut scratch = match self.scratch.take() {
                    Some(s) if s.width() == width && s.height() == height => s,
                    _ => match tiny_skia::Pixmap::new(width, height) {
                        Some(s) => s,
                        None => return,
                    },
                };
                copy_pixels(pixmap, &mut scratch, bounds);
                self.draw(&mut scratch, item, clip, through);
                if let Some(back) = bounds.intersect(rect) {
                    copy_pixels(&scratch, pixmap, back);
                }
                self.scratch = Some(scratch);
            }
            DisplayItem::PushClip { .. }
            | DisplayItem::PopClip
            | DisplayItem::PushGroup { .. }
            | DisplayItem::PopGroup => {}
        }
    }
}

/// How far `item`, drawn from `state`, reaches in the raster's
/// coordinates, before the pixel grid, within the clip in force;
/// `None` when it draws nothing. The item's reach in the group's
/// coordinates is mapped to the raster's, grown first by what the
/// group's own raster can add there and after by what the raster
/// can add here: a rectangle and a polygon reach exactly as far as
/// their raster does; a quad and a run of text are given a pixel
/// more all round against rounding, the run's glyphs placed from the
/// extent of their masks, and the run another under a scale, which
/// the masks' rounding does not follow exactly; inside a scratch
/// group, a texel more all round before the mapping, which is how
/// far the resampling reaches, and a pixel after. Text whose origin
/// is not a number may land anywhere in the clip.
fn extent(text: &mut GlyphCache, item: &DisplayItem, state: &State) -> Option<Clip> {
    // An image still coming draws nothing until its pixels come, when
    // the item is another (2026-12-10: the Verge's lead image, 680 by
    // 544, put in before its pixels, damaged all it would cover).
    if matches!(
        item,
        DisplayItem::Image { image, .. } | DisplayItem::Pattern { image, .. }
            if image.pixels.is_none()
    ) {
        return None;
    }
    let clip = state.clip();
    let in_scratch = state.resampling();
    let scaled = state.through() != (1.0, 1.0, 0.0, 0.0);
    let grown = |r: Clip, by: f32| Clip {
        x0: r.x0 - by,
        y0: r.y0 - by,
        x1: r.x1 + by,
        y1: r.y1 + by,
    };
    let hull = |points: &[(f32, f32)]| {
        let (x0, y0, x1, y1) = hull_of(points);
        [x0, y0, x1, y1]
            .iter()
            .all(|v| v.is_finite())
            .then_some(Clip { x0, y0, x1, y1 })
    };
    // The reach in the group's coordinates, the texels to add there
    // and the pixels to add after the mapping.
    let (reach, texels, pixels) = match item {
        DisplayItem::PushClip { .. }
        | DisplayItem::PopClip
        | DisplayItem::PushGroup { .. }
        | DisplayItem::PopGroup => return None,
        DisplayItem::Rect { x, y, w, h, .. }
        | DisplayItem::Border { x, y, w, h, .. }
        | DisplayItem::Image { x, y, w, h, .. }
        | DisplayItem::Pattern { x, y, w, h, .. } => (Clip::new(*x, *y, *w, *h), 0.0, 0.0),
        DisplayItem::Text {
            text: run,
            x,
            y,
            size,
            font,
            ..
        } => {
            if !x.is_finite() || !y.is_finite() {
                return (!clip.is_empty()).then_some(clip);
            }
            let ink = text.ink(*font, run, *size)?;
            let reach = Clip {
                x0: x + ink.left,
                y0: y + ink.top,
                x1: x + ink.right,
                y1: y + ink.bottom,
            };
            (reach, 1.0, 1.0 + if scaled { 1.0 } else { 0.0 })
        }
        DisplayItem::Quad { points, .. } => match hull(points) {
            Some(reach) => (reach, 0.0, 1.0),
            // tiny-skia fills no such path; were it to, its pixels
            // would be in the clip.
            None => return (!clip.is_empty()).then_some(clip),
        },
        DisplayItem::Polygon { points, .. } => (hull(points)?, 0.0, 0.0),
        DisplayItem::Path { contours, .. } => {
            let all: Vec<(f32, f32)> = contours.iter().flatten().copied().collect();
            (hull(&all)?, 0.0, 0.0)
        }
        // Its run's ink, and the blur's reach as a box shadow's.
        DisplayItem::TextShadow {
            text: run,
            x,
            y,
            size,
            font,
            sigma,
            ..
        } => {
            if !x.is_finite() || !y.is_finite() {
                return (!clip.is_empty()).then_some(clip);
            }
            let ink = text.ink(*font, run, *size)?;
            let e = shadow::reach(*sigma * 4.0);
            let reach = Clip {
                x0: x + ink.left - e,
                y0: y + ink.top - e,
                x1: x + ink.right + e,
                y1: y + ink.bottom + e,
            };
            (reach, 1.0, 1.0 + if scaled { 1.0 } else { 0.0 })
        }
        DisplayItem::Shadow {
            shape,
            sigma,
            inset,
            boxed,
            ..
        } => {
            let r = if *inset { boxed.rect } else { shape.rect };
            let e = if *inset {
                0.0
            } else {
                shadow::reach(*sigma * 4.0)
            };
            let corners = [
                (r.x - e, r.y - e),
                (r.x + r.w + e, r.y - e),
                (r.x + r.w + e, r.y + r.h + e),
                (r.x - e, r.y + r.h + e),
            ];
            (hull(&corners)?, 0.0, 1.0)
        }
    };
    let texels = texels + if in_scratch { 1.0 } else { 0.0 };
    let pixels = pixels + if in_scratch { 1.0 } else { 0.0 };
    let reach = grown(reach, texels);
    let mapped = state.map(reach.x0, reach.y0, reach.x1 - reach.x0, reach.y1 - reach.y0)?;
    // A clip inside a scratch group cuts the group's pixels before they
    // are resampled, which reaches a pixel past it; a filter around the
    // item reads it as far past the clip as it reaches.
    let clip = if in_scratch { grown(clip, 1.0) } else { clip };
    let clip = grown(clip, state.spread());
    // The clip's pixels, not its edges: a clip anti-aliases a pixel it
    // covers in part, so an item short of the clip's edge, within that
    // pixel, still draws there (2026-12-09: a translucent rectangle a
    // third of a pixel left of a clip's edge, in an inverted group, put
    // seven levels in the pixel both partly cover).
    let clip = Clip {
        x0: clip.x0.floor(),
        y0: clip.y0.floor(),
        x1: clip.x1.ceil(),
        y1: clip.y1.ceil(),
    };
    let extent = grown(mapped, pixels).intersect(clip);
    (!extent.is_empty()).then_some(extent)
}

/// How far, in raster pixels and in any direction, a group's filters
/// `ops` carry its items' pixels when the group's coordinates go to the
/// raster's through `composed`, and so how far from a pixel what they
/// give there reads what is under them: their reach, as far as the
/// matrix stretches it.
fn filter_spread(ops: &[FilterOp], composed: &Matrix) -> f32 {
    let [left, top, right, bottom] = filter_reach(ops);
    match composed.scale_and_translation() {
        Some((sx, sy, _, _)) => left.max(top).max(right).max(bottom) * sx.abs().max(sy.abs()),
        // Turned or skewed: a shadow's offset across the group's axes
        // lands up to its whole length from the item, in any direction
        // the raster's axes take, as far as the matrix stretches anything
        // (2026-12-09: a drop shadow of (-24, 45) under a turn of 25
        // degrees landed 51 pixels off, past a damage grown by 45).
        None => left.max(right).hypot(top.max(bottom)) * stretch(composed),
    }
}

/// What of a group's scratch, in raster pixels, the pixels `shown` of
/// it are worked out from when the group's coordinates go to the
/// raster's through `composed`: `shown` grown by its filters'
/// [`filter_spread`], which bounds how far a blur's boxes read
/// ([`shadow::reads`]), and a pixel more, for the whole pixels a
/// blur's boxes at the scratch's scale and a shadow's offset round to.
fn scratch_read(shown: Clip, filters: Option<&[FilterOp]>, composed: &Matrix) -> Clip {
    let by = filters.map_or(0.0, |f| filter_spread(f, composed) + 1.0);
    Clip {
        x0: shown.x0 - by,
        y0: shown.y0 - by,
        x1: shown.x1 + by,
        y1: shown.y1 + by,
    }
}

/// Whether `items` hold a group drawn through a matrix that does more
/// than translate and scale: one resampled.
fn resamples_inside(items: &[DisplayItem]) -> bool {
    items.iter().any(|item| {
        matches!(item, DisplayItem::PushGroup { matrix, .. }
            if !matrix.translates_and_scales_only())
    })
}

/// Where a test's scratch lay: the group, named by where its items lie
/// in the list's memory, and the scratch's place and size.
#[cfg(test)]
type ScratchPlaced = (usize, (i64, i64, u32, u32));

#[cfg(test)]
thread_local! {
    /// How many items the software backend has drawn, for the tests.
    static DRAWN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The scratches the software backend placed, for the tests.
    static SCRATCHES: std::cell::RefCell<Vec<ScratchPlaced>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Where the scratch of a group drawn through `matrix`, which only
/// translates and scales, lies in a `size` raster under the group's
/// clip `clip`, and the pixels of the clip it can change (2026-12-09):
/// every backend's, every raster's, the one place it is found. No edge
/// of the scratch may cut anything drawn into it but where the clip
/// does, so that a raster of part of a frame (whose region this never
/// sees) and one of the whole, or of the same group with an item put in
/// or taken out elsewhere, draw the same pixels. Its items' reach, each
/// item's extent grown by the filters' spread around it, cuts none of
/// them; a mask's clip is the mask's bounds, which the region then
/// holds whole; and a group with a resampled group inside, whose
/// texels lie where the scratch begins, takes the clip's whole. A
/// filter's reach grows the clip the other way, for what a shadow
/// carries in from past it.
pub(crate) fn group_scratch(
    text: &mut GlyphCache,
    items: &[DisplayItem],
    matrix: Matrix,
    mask: Option<&RoundedRect>,
    filters: Option<&[FilterOp]>,
    clip: PixelRect,
    size: (u32, u32),
) -> Option<(PixelRect, (i64, i64, u32, u32))> {
    let (sx, sy, _, _) = matrix
        .scale_and_translation()
        .unwrap_or((1.0, 1.0, 0.0, 0.0));
    let spread = filters.map_or([0.0; 4], filter_reach);
    let grow = [
        spread[0] * sx.abs(),
        spread[1] * sy.abs(),
        spread[2] * sx.abs(),
        spread[3] * sy.abs(),
    ];
    let (shown, reached) = scratch_region(text, items, matrix, grow, clip, size)?;
    let back = |v: f32| v.max(0.0).ceil() as i64;
    let (x0, y0, w, h) = if resamples_inside(items) {
        let (x0, y0) = (
            i64::from(clip.x0) - back(grow[2]),
            i64::from(clip.y0) - back(grow[3]),
        );
        let (x1, y1) = (
            i64::from(clip.x1) + back(grow[0]),
            i64::from(clip.y1) + back(grow[1]),
        );
        if ((x1 - x0) as u64).saturating_mul((y1 - y0) as u64) > MAX_FRAME_PIXELS {
            return None;
        }
        (x0, y0, (x1 - x0) as u32, (y1 - y0) as u32)
    } else if let Some(region) = mask.and_then(|m| masked_region(m, &matrix, grow, clip)) {
        region
    } else {
        reached
    };
    // What shows lies in the scratch.
    let shown = PixelRect::new(x0, y0, x0 + i64::from(w), y0 + i64::from(h))?.intersect(shown)?;
    Some((shown, (x0, y0, w, h)))
}

/// Where a group drawn through `matrix`, which only translates and
/// scales, goes in a `size` raster, its items' reach alone, for
/// [`group_scratch`]: the pixels of `within` it changes,
/// and its scratch's place and size, the raster's region whose pixels
/// hold what those read, past the raster's edges too. That is its items'
/// reach grown by its filter's `grow` (left, top, right and bottom, in
/// pixels), where it meets `within` grown as far the other way: a drop
/// shadow's pixel is what lies its offset back (gap batch E, D52).
/// `None` when nothing shows, or the scratch would have more pixels
/// than a frame may.
fn scratch_region(
    text: &mut GlyphCache,
    items: &[DisplayItem],
    matrix: Matrix,
    grow: [f32; 4],
    within: PixelRect,
    (width, height): (u32, u32),
) -> Option<(PixelRect, (i64, i64, u32, u32))> {
    let mut state = State::unbounded().with_base(matrix);
    let mut reach: Option<Clip> = None;
    for item in items {
        if let Some(e) = extent(text, item, &state) {
            let s = state.spread();
            let e = Clip {
                x0: e.x0 - s,
                y0: e.y0 - s,
                x1: e.x1 + s,
                y1: e.y1 + s,
            };
            reach = Some(reach.map_or(e, |r| Clip {
                x0: r.x0.min(e.x0),
                y0: r.y0.min(e.y0),
                x1: r.x1.max(e.x1),
                y1: r.y1.max(e.y1),
            }));
        }
        state.apply(item);
    }
    let reach = reach?;
    let reach = Clip {
        x0: reach.x0 - grow[0],
        y0: reach.y0 - grow[1],
        x1: reach.x1 + grow[2],
        y1: reach.y1 + grow[3],
    };
    let shown = PixelRect::around(reach.x0, reach.y0, reach.x1, reach.y1, width, height)?
        .intersect(within)?;
    let back = |v: f32| v.max(0.0).ceil() as i64;
    let x0 = (reach.x0.floor() as i64).max(i64::from(within.x0) - back(grow[2]));
    let y0 = (reach.y0.floor() as i64).max(i64::from(within.y0) - back(grow[3]));
    let x1 = (reach.x1.ceil() as i64).min(i64::from(within.x1) + back(grow[0]));
    let y1 = (reach.y1.ceil() as i64).min(i64::from(within.y1) + back(grow[1]));
    if x1 <= x0
        || y1 <= y0
        || ((x1 - x0) as u64).saturating_mul((y1 - y0) as u64) > MAX_FRAME_PIXELS
    {
        return None;
    }
    Some((shown, (x0, y0, (x1 - x0) as u32, (y1 - y0) as u32)))
}

/// The pixels `item`, drawn from `state`, can change in a `width` by
/// `height` frame: its [`extent`] on the pixel grid; `None` when it
/// changes none.
fn bounds(
    text: &mut GlyphCache,
    item: &DisplayItem,
    state: &State,
    width: u32,
    height: u32,
) -> Option<PixelRect> {
    let extent = extent(text, item, state)?;
    let s = state.spread();
    PixelRect::around(
        extent.x0 - s,
        extent.y0 - s,
        extent.x1 + s,
        extent.y1 + s,
        width,
        height,
    )
}

/// How far `items`, in their own coordinates, reach: the union of
/// their extents, walked without bounds; `None` when they draw
/// nothing.
fn reach(text: &mut GlyphCache, items: &[DisplayItem]) -> Option<Clip> {
    reach_at(text, items, (1.0, 1.0))
}

/// How far `items` reach drawn at `scale`, in their own coordinates so
/// scaled (M19): [`reach`] through the scale, under which text is
/// rasterized at the size the scale makes.
fn reach_at(text: &mut GlyphCache, items: &[DisplayItem], (sx, sy): (f32, f32)) -> Option<Clip> {
    let mut reach: Option<Clip> = None;
    let mut state = State::unbounded();
    if (sx, sy) != (1.0, 1.0) {
        state.groups.push(GroupState {
            matrix: Matrix::scale(sx, sy, 1.0),
            resampled: false,
            opacity: 1.0,
            layer: None,
            clips: 0,
            spread: 0.0,
            effects: 0,
        });
    }
    for item in items {
        if let Some(extent) = extent(text, item, &state) {
            // What a filter around the item carries its pixels to, as
            // `bounds` and a scratch's region count it: a drop shadow's
            // offset, a blur's reach. Without it, a group drawn in its
            // own coordinates (a turned one, a layer kept whole) cut a
            // shadow inside it at the edge of its other items' reach,
            // so that an item put in or taken out far away drew the
            // shadow anew (2026-12-09).
            let s = state.spread();
            let extent = Clip {
                x0: extent.x0 - s,
                y0: extent.y0 - s,
                x1: extent.x1 + s,
                y1: extent.y1 + s,
            };
            reach = Some(match reach {
                None => extent,
                Some(r) => Clip {
                    x0: r.x0.min(extent.x0),
                    y0: r.y0.min(extent.y0),
                    x1: r.x1.max(extent.x1),
                    y1: r.y1.max(extent.y1),
                },
            });
        }
        state.apply(item);
    }
    reach.filter(|r| !r.is_empty())
}

/// What drawing `b` over the raster `a` drew can change, in a
/// `width` by `height` raster whose coordinates are the lists'
/// mapped by `base`, if given: the items of either list that
/// [`align`] does not match with one of the other, each through the
/// groups it is in (M19), can change the pixels they reach; and an
/// item matched can, in both lists, while the clips and groups in
/// force differ between the two where it is — a group's matrix or
/// opacity having changed, say, under which the item draws
/// elsewhere. A group begun before a change is one scratch drawn
/// again whole, but what did not change in it comes out the same,
/// so the items of it that are matched are not damage. A rectangle
/// matched with one of the same colour that [`resized`] it, under the
/// same groups and clips, changes only [`resized_damage`]'s strips.
/// The rectangles overlap as they may.
fn damaged(
    text: &mut GlyphCache,
    a: &[DisplayItem],
    b: &[DisplayItem],
    width: u32,
    height: u32,
    base: Option<Matrix>,
) -> Vec<PixelRect> {
    let state = || match base {
        Some(base) => State::based(width, height, base),
        None => State::new(width, height),
    };
    let (mut sa, mut sb) = (state(), state());
    let mut rects = Vec::new();
    let (mut i, mut j) = (0, 0);
    for (pi, pj) in align(a, b).into_iter().chain([(a.len(), b.len())]) {
        while i < pi {
            rects.extend(bounds(text, &a[i], &sa, width, height));
            sa.apply(&a[i]);
            i += 1;
        }
        while j < pj {
            rects.extend(bounds(text, &b[j], &sb, width, height));
            sb.apply(&b[j]);
            j += 1;
        }
        if pi == a.len() {
            break;
        }
        if sa != sb {
            rects.extend(bounds(text, &a[pi], &sa, width, height));
            rects.extend(bounds(text, &b[pj], &sb, width, height));
        } else if a[pi] != b[pj] {
            rects.extend(resized_damage(text, &a[pi], &b[pj], &sa, width, height));
        }
        sa.apply(&a[pi]);
        sb.apply(&b[pj]);
        i += 1;
        j += 1;
    }
    rects
}

/// Whether `b` is `a` resized (2026-12-09): two rectangles filled with
/// one colour, which [`align`] matches as one item, so that a page's
/// background grown by content added below it is not the whole page
/// changed, nor every item after it unmatched.
fn resized(a: &DisplayItem, b: &DisplayItem) -> bool {
    matches!(
        (a, b),
        (
            DisplayItem::Rect { color: ca, .. },
            DisplayItem::Rect { color: cb, .. },
        ) if ca == cb
    )
}

/// What drawing the rectangle `b` where `a`, of the same colour, was
/// drawn changes, both under `state`: where an edge of one is not where
/// the other's is, the strip between the two edges across both, grown
/// by a pixel for the edges' anti-aliasing. Inside both, and outside
/// both, the pixels are those of one colour drawn over the same. Both
/// whole where that does not hold or is not shown to: the state's
/// matrix does more than translate and scale, so that the rectangles
/// are not axis-aligned in the raster; a group around them resamples;
/// or a group's filter or mask is around them, whose pixels a filter may
/// carry elsewhere.
fn resized_damage(
    text: &mut GlyphCache,
    a: &DisplayItem,
    b: &DisplayItem,
    state: &State,
    width: u32,
    height: u32,
) -> Vec<PixelRect> {
    let whole = |text: &mut GlyphCache| {
        bounds(text, a, state, width, height)
            .into_iter()
            .chain(bounds(text, b, state, width, height))
            .collect::<Vec<_>>()
    };
    if state.groups.iter().any(|g| g.resampled || g.effects != 0)
        || state
            .matrix()
            .is_some_and(|m| !m.translates_and_scales_only())
    {
        return whole(text);
    }
    let (Some(ea), Some(eb)) = (extent(text, a, state), extent(text, b, state)) else {
        return whole(text);
    };
    // Two apart are two rectangles' worth, less than the strips across
    // both would be.
    if ea.x1 <= eb.x0 || eb.x1 <= ea.x0 || ea.y1 <= eb.y0 || eb.y1 <= ea.y0 {
        return whole(text);
    }
    let (x0, y0) = (ea.x0.min(eb.x0), ea.y0.min(eb.y0));
    let (x1, y1) = (ea.x1.max(eb.x1), ea.y1.max(eb.y1));
    let by = 1.0;
    let strip = |sx0: f32, sy0: f32, sx1: f32, sy1: f32| {
        PixelRect::around(sx0 - by, sy0 - by, sx1 + by, sy1 + by, width, height)
    };
    let mut rects = Vec::new();
    if ea.x0 != eb.x0 {
        rects.extend(strip(ea.x0.min(eb.x0), y0, ea.x0.max(eb.x0), y1));
    }
    if ea.x1 != eb.x1 {
        rects.extend(strip(ea.x1.min(eb.x1), y0, ea.x1.max(eb.x1), y1));
    }
    if ea.y0 != eb.y0 {
        rects.extend(strip(x0, ea.y0.min(eb.y0), x1, ea.y0.max(eb.y0)));
    }
    if ea.y1 != eb.y1 {
        rects.extend(strip(x0, ea.y1.min(eb.y1), x1, ea.y1.max(eb.y1)));
    }
    rects
}

/// How much wider a made-up bold's stroke is than nothing, at a font
/// size of `size`: the reference browser's (Skia's fake bold), a 24th of
/// the size up to 9 pixels, a 32nd from 36, and between them in step.
fn fake_bold(size: f32) -> f32 {
    let (small, large) = (9.0, 36.0);
    let ratio = if size <= small {
        1.0 / 24.0
    } else if size >= large {
        1.0 / 32.0
    } else {
        let t = (size - small) / (large - small);
        1.0 / 24.0 + (1.0 / 32.0 - 1.0 / 24.0) * t
    };
    size * ratio
}

/// The mask of the glyph `glyph_id` of `font` at `size`, its outline
/// filled through the scale `(sx, sy)` with the pen at a whole pixel
/// (M19): coverage from tiny-skia's anti-aliased fill of the outline's
/// contours, placed like a mask [`rasterize_glyph`] makes. With the
/// made-up `(bold, skew)` of a font whose face lacks them (D53): the
/// outline slanted by the skew, x moved right by that much of its height
/// above the baseline, and emboldened as the reference browser does,
/// stroked as well as filled by [`fake_bold`] of the size. Empty for a
/// glyph without an outline, or one larger than [`MAX_MASK_PIXELS`].
fn outline_mask(
    font: &ab_glyph::FontArc,
    glyph_id: u16,
    size: f32,
    (sx, sy): (f32, f32),
    (bold, skew): (bool, f32),
) -> GlyphMask {
    let Some(curves) = glyph_outline(font, glyph_id, size) else {
        return GlyphMask::empty();
    };
    // Outline y grows downward, the baseline at zero.
    let map = |(x, y): (f32, f32)| ((x - skew * y) * sx, y * sy);
    let stroke = if bold {
        fake_bold(size) * (sx + sy) / 2.0
    } else {
        0.0
    };
    let mut pb = tiny_skia::PathBuilder::new();
    let mut at: Option<(f32, f32)> = None;
    for curve in curves {
        let (start, end) = match curve {
            Curve::Line(a, b) => (a, b),
            Curve::Quad(a, _, c) => (a, c),
            Curve::Cubic(a, _, _, d) => (a, d),
        };
        if at != Some(start) {
            if at.is_some() {
                pb.close();
            }
            let (x, y) = map(start);
            pb.move_to(x, y);
        }
        match curve {
            Curve::Line(_, b) => {
                let (bx, by) = map(b);
                pb.line_to(bx, by)
            }
            Curve::Quad(_, b, c) => {
                let ((bx, by), (cx, cy)) = (map(b), map(c));
                pb.quad_to(bx, by, cx, cy)
            }
            Curve::Cubic(_, b, c, d) => {
                let ((bx, by), (cx, cy), (dx, dy)) = (map(b), map(c), map(d));
                pb.cubic_to(bx, by, cx, cy, dx, dy)
            }
        }
        at = Some(end);
    }
    if at.is_some() {
        pb.close();
    }
    let Some(path) = pb.finish() else {
        return GlyphMask::empty();
    };
    let bounds = path.bounds();
    let reach = stroke / 2.0;
    let (left, top) = (
        (bounds.left() - reach).floor() as f64,
        (bounds.top() - reach).floor() as f64,
    );
    let (right, bottom) = (
        (bounds.right() + reach).ceil() as f64,
        (bounds.bottom() + reach).ceil() as f64,
    );
    let (width, height) = ((right - left).max(0.0), (bottom - top).max(0.0));
    if !(left.is_finite() && top.is_finite() && width >= 1.0 && height >= 1.0)
        || width * height > MAX_MASK_PIXELS as f64
    {
        return GlyphMask::empty();
    }
    let (Ok(left), Ok(top)) = (i32::try_from(left as i64), i32::try_from(top as i64)) else {
        return GlyphMask::empty();
    };
    let (width, height) = (width as u32, height as u32);
    let Some(mut pixmap) = tiny_skia::Pixmap::new(width, height) else {
        return GlyphMask::empty();
    };
    let mut paint = tiny_skia::Paint::default();
    paint.set_color(tiny_skia::Color::WHITE);
    paint.anti_alias = true;
    let to_mask = tiny_skia::Transform::from_translate(-(left as f32), -(top as f32));
    pixmap.fill_path(&path, &paint, tiny_skia::FillRule::Winding, to_mask, None);
    if stroke > 0.0 {
        let pen = tiny_skia::Stroke {
            width: stroke,
            ..tiny_skia::Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &pen, to_mask, None);
    }
    GlyphMask {
        width,
        height,
        left,
        top,
        coverage: pixmap
            .data()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|px| px[3])
            .collect(),
    }
}

/// The least and greatest `x` and `y` of `points`.
fn hull_of(points: &[(f32, f32)]) -> (f32, f32, f32, f32) {
    points.iter().fold(
        (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ),
        |(x0, y0, x1, y1), &(x, y)| (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
    )
}

/// The scale a whole layer whose matrix to the raster is `matrix` is
/// drawn at (M19), so that a box scaled up in a layer is as sharp as
/// one drawn through, its text rasterized at the size the scale makes:
/// when the matrix scales the plane's axes and then turns or reflects
/// the plane, keeping its axes square to each other, the lengths it
/// gives the axes, after which the layer is turned or reflected
/// texel for pixel; rounded to a sixty-fourth, so that a rotation,
/// whose lengths are one but for the last bit, is drawn at one. One
/// for any other matrix: a skew, whose axes lengthen without the plane
/// being magnified, and a projective matrix, whose scale differs
/// across the plane, are resampled from a raster at one. A matrix that
/// moves or turns the layer is a composite; one that scales it anew
/// draws it again at the new scale, so that the frame is a whole
/// raster's whatever came before; keeping the scale through an
/// animation, as the reference browser does for `will-change:
/// transform`, is for M22 to weigh.
fn raster_scale(matrix: &Matrix) -> (f32, f32) {
    let Some([a, b, c, d, _, _]) = matrix.to_2d() else {
        return (1.0, 1.0);
    };
    let (sx, sy) = (a.hypot(b), c.hypot(d));
    let square = (a * c + b * d).abs() <= 1e-4 * sx * sy;
    if !(square && sx.is_finite() && sy.is_finite() && sx > 0.0 && sy > 0.0) {
        return (1.0, 1.0);
    }
    let rounded = |v: f32| ((v * 64.0).round() / 64.0).clamp(1.0 / 64.0, 64.0);
    (rounded(sx), rounded(sy))
}

/// `matrix`, from a group's coordinates to the raster's, applied to a
/// layer drawn at `scale`: the scale taken out first, exactly when the
/// matrix is that scale and a translation, so that a layer drawn at its
/// scale is laid over the raster pixel for pixel when the translation
/// is whole.
fn unscaled(matrix: &Matrix, (sx, sy): (f32, f32)) -> Matrix {
    if (sx, sy) == (1.0, 1.0) {
        return *matrix;
    }
    match matrix.scale_and_translation() {
        Some((a, d, tx, ty)) if (a, d) == (sx, sy) => Matrix::translate(tx, ty, 0.0),
        _ => matrix.then(&Matrix::scale(1.0 / sx, 1.0 / sy, 1.0)),
    }
}

/// The corners of a pixmap that holds all of `reach` with a clear
/// texel all round, `(x0, y0, x1, y1)` on whole texels: the resampling
/// then blends the content's edges with nothing rather than with the
/// edge texel again, which padding the pixmap with would give, and the
/// edges come out anti-aliased.
fn whole_reach(reach: Clip) -> (f32, f32, f32, f32) {
    (
        reach.x0.floor() - 1.0,
        reach.y0.floor() - 1.0,
        reach.x1.ceil() + 1.0,
        reach.y1.ceil() + 1.0,
    )
}

/// The scratch of a group masked by `mask` and drawn through `matrix`,
/// which only translates and scales, its filters reaching `grow` (left,
/// top, right, bottom): the mask's bounds, where they meet the group's
/// clip `whole` grown as far the other way, as a scratch's region is
/// (2026-12-09). Its items are clipped to the mask and its pixels
/// outside it masked away, so no others are needed; and the region is
/// the same whatever the items reach, where one found from their reach
/// cut the mask's clip at an edge that moved with an item far off, and
/// the clip's edge came out a level apart. `None` when the mask's
/// bounds are not finite or the region would have no pixel or more
/// than a frame may.
fn masked_region(
    mask: &RoundedRect,
    matrix: &Matrix,
    grow: [f32; 4],
    whole: PixelRect,
) -> Option<(i64, i64, u32, u32)> {
    let r = mapped_mask(mask, matrix)?.rect;
    let (rx0, ry0, rx1, ry1) = (
        r.x.min(r.x + r.w),
        r.y.min(r.y + r.h),
        r.x.max(r.x + r.w),
        r.y.max(r.y + r.h),
    );
    if ![rx0, ry0, rx1, ry1]
        .iter()
        .all(|v| v.is_finite() && v.abs() < 1e8)
    {
        return None;
    }
    let back = |v: f32| v.max(0.0).ceil() as i64;
    let x0 = (rx0.floor() as i64).max(i64::from(whole.x0) - back(grow[2]));
    let y0 = (ry0.floor() as i64).max(i64::from(whole.y0) - back(grow[3]));
    let x1 = (rx1.ceil() as i64).min(i64::from(whole.x1) + back(grow[0]));
    let y1 = (ry1.ceil() as i64).min(i64::from(whole.y1) + back(grow[1]));
    if x1 <= x0
        || y1 <= y0
        || ((x1 - x0) as u64).saturating_mul((y1 - y0) as u64) > MAX_FRAME_PIXELS
    {
        return None;
    }
    Some((x0, y0, (x1 - x0) as u32, (y1 - y0) as u32))
}

/// How far `matrix` stretches anything in the plane, at most: the
/// largest singular value of its 2D part.
fn stretch(matrix: &Matrix) -> f32 {
    let m = &matrix.0;
    let (a, b, c, d) = (m[0], m[1], m[4], m[5]);
    let t = a * a + b * b + c * c + d * d;
    let det = a * d - b * c;
    ((t + (t * t - 4.0 * det * det).max(0.0).sqrt()) / 2.0).sqrt()
}

/// Whether a pixmap with these corners has no more pixels than a frame
/// may.
fn fits_a_frame((x0, y0, x1, y1): (f32, f32, f32, f32)) -> bool {
    [x0, y0, x1, y1].iter().all(|v| v.is_finite())
        && (x1 - x0) as f64 * (y1 - y0) as f64 <= MAX_FRAME_PIXELS as f64
}

/// The bounds of `reach` through `matrix`, two pixels more all round
/// for what a resampling adds; `None` when it has no image.
fn outward_clip(matrix: &Matrix, reach: Clip) -> Option<Clip> {
    let (x0, y0, x1, y1) =
        matrix.bounds(reach.x0, reach.y0, reach.x1 - reach.x0, reach.y1 - reach.y0)?;
    Some(Clip {
        x0: x0 - 2.0,
        y0: y0 - 2.0,
        x1: x1 + 2.0,
        y1: y1 + 2.0,
    })
}

/// The pairs `(i, j)` with `a[i]` and `b[j]` one item, matched in
/// order, as many as can be: the lists' shared start and end, and
/// between them a longest common subsequence of equal items (Myers,
/// 1986). The items of either list left out are what changed between
/// them. Lists more than [`MAX_DIFF_EDITS`] edits apart match their
/// shared start and end, and between them what [`anchored`] matches.
/// A rectangle [`resized`] is one item where the lists are in step
/// around it: in the shared start or end when the pair after it is
/// equal, and among what is left out between two pairs matched, in
/// order, with the first one ahead of it (at most [`RESIZE_LOOK`]
/// along) resized (2026-12-10: not in the subsequence, where a grid
/// of rectangles of one colour slid one place along, every rectangle
/// matched with its neighbour, damaged).
fn align(a: &[DisplayItem], b: &[DisplayItem]) -> Vec<(usize, usize)> {
    let start = shared(a.iter().zip(b));
    let most = a.len().min(b.len()) - start;
    let end = shared(a.iter().rev().zip(b.iter().rev()).take(most));
    let mut pairs: Vec<(usize, usize)> = (0..start).map(|k| (k, k)).collect();
    let (x, y) = (&a[start..a.len() - end], &b[start..b.len() - end]);
    if !x.is_empty() && !y.is_empty() {
        pairs.extend(
            myers(x, y)
                .unwrap_or_else(|| anchored(x, y))
                .into_iter()
                .map(|(i, j)| (i + start, j + start)),
        );
    }
    pairs.extend((0..end).map(|k| (a.len() - end + k, b.len() - end + k)));
    let mut all = Vec::with_capacity(pairs.len());
    let (mut i, mut j) = (0, 0);
    for (pi, pj) in pairs.into_iter().chain([(a.len(), b.len())]) {
        let mut from = j;
        for (x, item) in a.iter().enumerate().take(pi).skip(i) {
            if let Some(y) = (from..pj).take(RESIZE_LOOK).find(|&y| resized(item, &b[y])) {
                all.push((x, y));
                from = y + 1;
            }
        }
        if pi < a.len() {
            all.push((pi, pj));
        }
        (i, j) = (pi + 1, pj + 1);
    }
    all
}

/// The pairs of equal items of `x` and `y` matched in order where the
/// lists are more than [`MAX_DIFF_EDITS`] edits apart (2026-12-10, the
/// Verge's third frame: 696 items put in below a block moved, every
/// item of the page taken as changed): of the items each list has once
/// and the other once too, equal (an [`item_key`] only finds them), the
/// longest run in order in both; and between each two of those what
/// [`myers`] matches within its limit. Where it is past its limit there
/// too, the items between are left out, taken as changed.
fn anchored(x: &[DisplayItem], y: &[DisplayItem]) -> Vec<(usize, usize)> {
    let mut seen: HashMap<u64, (u32, usize, u32, usize)> = HashMap::new();
    for (i, item) in x.iter().enumerate() {
        let e = seen.entry(item_key(item)).or_insert((0, 0, 0, 0));
        e.0 += 1;
        e.1 = i;
    }
    for (j, item) in y.iter().enumerate() {
        if let Some(e) = seen.get_mut(&item_key(item)) {
            e.2 += 1;
            e.3 = j;
        }
    }
    let mut once: Vec<(usize, usize)> = seen
        .values()
        .filter(|&&(cx, i, cy, j)| cx == 1 && cy == 1 && x[i] == y[j])
        .map(|&(_, i, _, j)| (i, j))
        .collect();
    once.sort_unstable();
    let mut pairs = Vec::new();
    let (mut i, mut j) = (0, 0);
    for (ai, aj) in increasing(&once).into_iter().chain([(x.len(), y.len())]) {
        if i < ai && j < aj {
            pairs.extend(
                myers(&x[i..ai], &y[j..aj])
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(p, q)| (p + i, q + j)),
            );
        }
        if ai < x.len() {
            pairs.push((ai, aj));
        }
        (i, j) = (ai + 1, aj + 1);
    }
    pairs
}

/// The longest run of `pairs`, sorted by their first, whose seconds
/// rise too (patience sorting, O(n log n)).
fn increasing(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    // `tails[k]`: of the runs k + 1 long so far, the one ending at the
    // lowest second, by its last pair's place; `before`, each pair's
    // place before it in its run.
    let mut tails: Vec<usize> = Vec::new();
    let mut before = vec![None; pairs.len()];
    for (n, &(_, j)) in pairs.iter().enumerate() {
        let k = tails.partition_point(|&t| pairs[t].1 < j);
        if k > 0 {
            before[n] = Some(tails[k - 1]);
        }
        if k == tails.len() {
            tails.push(n);
        } else {
            tails[k] = n;
        }
    }
    let mut run = Vec::with_capacity(tails.len());
    let mut at = tails.last().copied();
    while let Some(n) = at {
        run.push(pairs[n]);
        at = before[n];
    }
    run.reverse();
    run
}

/// A key for [`anchored`] to find items by: two items equal have one
/// key (a zero of either sign taken as one), two of one key may not be
/// equal. What it reads of an item is what tells most apart cheaply.
fn item_key(item: &DisplayItem) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::mem::discriminant(item).hash(&mut hasher);
    let mut numbers = |values: &[f32]| {
        for v in values {
            (v + 0.0).to_bits().hash(&mut hasher);
        }
    };
    match item {
        DisplayItem::Rect { x, y, w, h, color } => {
            numbers(&[*x, *y, *w, *h]);
            [color.r, color.g, color.b, color.a].hash(&mut hasher);
        }
        DisplayItem::Text {
            text, x, y, size, ..
        }
        | DisplayItem::TextShadow {
            text, x, y, size, ..
        } => {
            numbers(&[*x, *y, *size]);
            text.hash(&mut hasher);
        }
        DisplayItem::Quad { points, .. } => numbers(&[points[0].0, points[0].1, points[2].0]),
        DisplayItem::Polygon { points, .. } => {
            numbers(&[points.len() as f32]);
            if let Some(&(px, py)) = points.first() {
                numbers(&[px, py]);
            }
        }
        DisplayItem::Path { contours, .. } => {
            numbers(&[contours.len() as f32]);
            if let Some(&(px, py)) = contours.first().and_then(|c| c.first()) {
                numbers(&[px, py]);
            }
        }
        DisplayItem::Shadow { shape, .. } => {
            numbers(&[shape.rect.x, shape.rect.y, shape.rect.w, shape.rect.h]);
        }
        DisplayItem::Border { x, y, w, h, .. }
        | DisplayItem::PushClip { x, y, w, h }
        | DisplayItem::Image { x, y, w, h, .. }
        | DisplayItem::Pattern { x, y, w, h, .. } => numbers(&[*x, *y, *w, *h]),
        DisplayItem::PushGroup { opacity, .. } => numbers(&[*opacity]),
        DisplayItem::PopClip | DisplayItem::PopGroup => {}
    }
    hasher.finish()
}

/// How many of `pairs` lead them as one item each for [`align`]:
/// equal, or a rectangle [`resized`] when the pair after it is equal or
/// there is none.
fn shared<'a>(pairs: impl Iterator<Item = (&'a DisplayItem, &'a DisplayItem)>) -> usize {
    let mut pairs = pairs.peekable();
    let mut count = 0;
    while let Some((x, y)) = pairs.next() {
        if x != y && !(resized(x, y) && pairs.peek().is_none_or(|(x, y)| x == y)) {
            break;
        }
        count += 1;
    }
    count
}

/// Myers's shortest edit script between `x` and `y`, as the pairs it
/// matches, in order; `None` past [`MAX_DIFF_EDITS`] edits.
fn myers(x: &[DisplayItem], y: &[DisplayItem]) -> Option<Vec<(usize, usize)>> {
    let (n, m) = (x.len() as isize, y.len() as isize);
    let max = (n + m).min(MAX_DIFF_EDITS as isize);
    // `v[k]` is the furthest `x` reached on the diagonal `k = x - y`,
    // kept for `k` from `-max - 1` to `max + 1`; its state before each
    // step `d` is kept for the walk back, the diagonals `-d - 1` to
    // `d + 1` of it.
    let at = |k: isize| (k + max + 1) as usize;
    let mut v = vec![0isize; (2 * max + 3) as usize];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let mut shortest = None;
    'steps: for d in 0..=max {
        trace.push(v[at(-d - 1)..=at(d + 1)].to_vec());
        for k in (-d..=d).step_by(2) {
            let mut px = if k == -d || (k != d && v[at(k - 1)] < v[at(k + 1)]) {
                v[at(k + 1)]
            } else {
                v[at(k - 1)] + 1
            };
            let mut py = px - k;
            while px < n && py < m && x[px as usize] == y[py as usize] {
                px += 1;
                py += 1;
            }
            v[at(k)] = px;
            if px >= n && py >= m {
                shortest = Some(d);
                break 'steps;
            }
        }
    }
    let shortest = shortest?;
    let mut pairs = Vec::new();
    let (mut px, mut py) = (n, m);
    for d in (0..=shortest).rev() {
        let v = &trace[d as usize];
        let vk = |k: isize| v[(k + d + 1) as usize];
        let k = px - py;
        let prev_k = if k == -d || (k != d && vk(k - 1) < vk(k + 1)) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = vk(prev_k);
        let prev_y = prev_x - prev_k;
        while px > prev_x && py > prev_y {
            px -= 1;
            py -= 1;
            pairs.push((px as usize, py as usize));
        }
        if d > 0 {
            px = prev_x;
            py = prev_y;
        }
    }
    pairs.reverse();
    Some(pairs)
}

/// A scroll of a frame (M19.4): the region of the raster the scrolled
/// layers fill, and the whole pixels their composites moved by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shift {
    region: PixelRect,
    dx: i64,
    dy: i64,
}

/// One entry of a list's top level, outside every group: an item, or a
/// group, by the indices of its [`DisplayItem::PushGroup`] and of the
/// [`DisplayItem::PopGroup`] that ends it, or the list's end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Item(usize),
    Group(usize, usize),
}

/// The entries of `items`' top level, in order; an unmatched
/// [`DisplayItem::PopGroup`] is an item, as a raster ignores it.
fn entries(items: &[DisplayItem]) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < items.len() {
        if let DisplayItem::PushGroup { .. } = items[i] {
            let end = group_end(items, i);
            out.push(Entry::Group(i, end));
            i = end + 1;
        } else {
            out.push(Entry::Item(i));
            i += 1;
        }
    }
    out
}

/// The whole pixels `now` moves the plane by beyond `was`, when the
/// two are the same but for their translations, and those differ by
/// whole pixels.
fn moved_by(was: &Matrix, now: &Matrix) -> Option<(i64, i64)> {
    let (a, b) = (was.0, now.0);
    let same = (0..16).all(|k| k == 12 || k == 13 || a[k] == b[k]);
    let whole = |v: f32| v.fract() == 0.0 && v.abs() < 1e7;
    let (dx, dy) = (b[12] - a[12], b[13] - a[13]);
    (same && whole(dx) && whole(dy)).then_some((dx as i64, dy as i64))
}

/// Moves the pixels of `shift`'s region of `pixmap` by its whole
/// pixels, those that land in the region: the last frame's composite of
/// the scrolled layers, where the scroll takes it (M19.4). The strip
/// the move uncovers keeps what it had, for the damage to draw again.
fn shift_pixels(pixmap: &mut tiny_skia::Pixmap, Shift { region, dx, dy }: Shift) {
    let width = pixmap.width() as usize;
    let (x0, x1) = (region.x0 as i64, region.x1 as i64);
    let (y0, y1) = (region.y0 as i64, region.y1 as i64);
    let (cx0, cx1) = ((x0 + dx).max(x0), (x1 + dx).min(x1));
    if cx1 <= cx0 {
        return;
    }
    let len = (cx1 - cx0) as usize * 4;
    let data = pixmap.data_mut();
    let mut row = |y: i64| {
        let from = ((y - dy) as usize * width + (cx0 - dx) as usize) * 4;
        let to = (y as usize * width + cx0 as usize) * 4;
        data.copy_within(from..from + len, to);
    };
    // Rows read before they are written over: from the bottom when the
    // pixels move down.
    if dy > 0 {
        for y in (y0 + dy..y1).rev() {
            row(y);
        }
    } else {
        for y in y0..y1 + dy {
            row(y);
        }
    }
}

/// `rects` with every two that overlap or share an edge replaced by the
/// rectangle around them, until none do; more than
/// [`MAX_DAMAGE_RECTS`] left then, or more than [`MAX_MERGED_RECTS`] to
/// begin with, become the one around them all (2026-12-10: the cap was
/// before the merging, so that the Verge's tile of 5 rectangles, made
/// of more than 32 that touch, was drawn whole). So do rectangles the
/// one around them holds less than twice over: an item across several
/// is drawn in each, and close together that costs more than the few
/// pixels between them (2026-12-11: Plex's rows of cards, an item
/// drawn up to five times).
fn merge(mut rects: Vec<PixelRect>) -> Vec<PixelRect> {
    let all = |rects: &[PixelRect]| rects.iter().copied().reduce(PixelRect::union);
    if rects.len() > MAX_MERGED_RECTS {
        return all(&rects).into_iter().collect();
    }
    'merging: loop {
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                if rects[i].touches(rects[j]) {
                    rects[i] = rects[i].union(rects[j]);
                    rects.swap_remove(j);
                    continue 'merging;
                }
            }
        }
        let around = all(&rects);
        let area: u64 = rects.iter().map(|r| r.area()).sum();
        if rects.len() > MAX_DAMAGE_RECTS || around.is_some_and(|a| a.area() < 2 * area) {
            return around.into_iter().collect();
        }
        return rects;
    }
}

/// Copies the pixels of `rect` from `from` to `to`, two pixmaps of one
/// size.
fn copy_pixels(from: &tiny_skia::Pixmap, to: &mut tiny_skia::Pixmap, rect: PixelRect) {
    let row = from.width() as usize * 4;
    let (x0, x1) = (rect.x0 as usize * 4, rect.x1 as usize * 4);
    for y in rect.y0 as usize..rect.y1 as usize {
        let span = y * row + x0..y * row + x1;
        to.data_mut()[span.clone()].copy_from_slice(&from.data()[span]);
    }
}

impl RenderBackend for SoftwareBackend {
    fn backend(&self) -> Backend {
        Backend::Software
    }

    fn rasterize(&mut self, list: &DisplayList, width: u32, height: u32) -> &[u8] {
        match self.draw_frame(list, width, height) {
            Some(pixmap) => {
                let retained = self.retained.insert(Retained {
                    list: list.clone(),
                    pixmap,
                });
                retained.pixmap.data()
            }
            None => &[],
        }
    }

    fn rasterize_owned(&mut self, list: DisplayList, width: u32, height: u32) -> &[u8] {
        match self.draw_frame(&list, width, height) {
            Some(pixmap) => self
                .retained
                .insert(Retained { list, pixmap })
                .pixmap
                .data(),
            None => &[],
        }
    }

    fn set_layer_budget(&mut self, bytes: usize) {
        self.layers.set_budget(bytes);
    }

    fn layer_bytes(&self) -> usize {
        self.layers.bytes()
    }

    fn kept_bytes(&self) -> (usize, usize) {
        let item = std::mem::size_of::<DisplayItem>();
        let layered: usize = self
            .layers
            .held
            .values()
            .map(|layer| layer.items.len())
            .sum();
        let (listed, pixels) = self.retained.as_ref().map_or((0, 0), |kept| {
            (kept.list.items.len(), kept.pixmap.data().len())
        });
        ((listed + layered) * item, pixels)
    }

    fn layers(&self) -> Vec<LayerInfo> {
        self.layers.info()
    }

    fn layered(&self) -> Layered {
        self.layered.clone()
    }

    fn draw_ahead(&mut self, until: Instant) -> u32 {
        self.prepaint(until)
    }

    fn clear_glyph_cache(&mut self) {
        self.text.clear();
    }

    fn forget_frame(&mut self) {
        self.retained = None;
        self.layers.clear();
        self.deferred.clear();
    }

    fn forget_last_frame(&mut self) {
        self.retained = None;
    }

    fn redrawn(&self) -> &Redrawn {
        &self.redrawn
    }

    fn last_frame(&self) -> &[u8] {
        self.retained.as_ref().map_or(&[], |r| r.pixmap.data())
    }
}

/// Fills `outer` less `inner`, which lies inside it, with `color`,
/// anti-aliased as one shape (M19): the two rectangles as one path
/// filled even-odd, so that a pixel at a corner of the band takes the
/// share of it the band covers, once. A rectangle whose edges lie on
/// whole pixels is filled as [`DisplayItem::Rect`] fills it, pixel for
/// pixel.
fn fill_band(pixmap: &mut tiny_skia::Pixmap, outer: Clip, inner: Clip, color: &Rgba8) {
    let Some(outer) = (!outer.is_empty())
        .then(|| tiny_skia::Rect::from_ltrb(outer.x0, outer.y0, outer.x1, outer.y1))
        .flatten()
    else {
        return;
    };
    let mut pb = tiny_skia::PathBuilder::new();
    pb.push_rect(outer);
    if !inner.is_empty()
        && let Some(inner) = tiny_skia::Rect::from_ltrb(inner.x0, inner.y0, inner.x1, inner.y1)
    {
        pb.push_rect(inner);
    }
    let Some(path) = pb.finish() else {
        return;
    };
    let mut paint = tiny_skia::Paint::default();
    paint.set_color(tiny_skia::Color::from_rgba8(
        color.r, color.g, color.b, color.a,
    ));
    paint.anti_alias = true;
    pixmap.fill_path(
        &path,
        &paint,
        tiny_skia::FillRule::EvenOdd,
        tiny_skia::Transform::identity(),
        None,
    );
}

/// Fills the polygon `points`, clipped to `clip`, without
/// anti-aliasing: a pixel is painted when its centre is inside.
fn fill_polygon(pixmap: &mut tiny_skia::Pixmap, points: &[(f32, f32)], color: &Rgba8, clip: Clip) {
    let polygon = clip_polygon(points, clip);
    if polygon.len() < 3 {
        return;
    }
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(polygon[0].0, polygon[0].1);
    for &(px, py) in &polygon[1..] {
        pb.line_to(px, py);
    }
    pb.close();
    let Some(path) = pb.finish() else {
        return;
    };
    let mut paint = tiny_skia::Paint::default();
    paint.set_color(tiny_skia::Color::from_rgba8(
        color.r, color.g, color.b, color.a,
    ));
    paint.anti_alias = false;
    pixmap.fill_path(
        &path,
        &paint,
        tiny_skia::FillRule::Winding,
        tiny_skia::Transform::identity(),
        None,
    );
}

/// Fills the simple polygon `points`, clipped to `clip`, anti-aliased
/// by exact area: each pixel takes the colour in the share of it the
/// polygon covers, blended over what is there. The coverage comes from
/// the signed-area accumulation of the polygon's edges (the way font
/// rasterizers compute it): every edge adds, to the pixels of each row
/// it crosses, the area it sweeps and the cover it carries to the
/// pixels right of it, and a running sum along the row gives each
/// pixel's covered area, exact for a polygon that does not cross
/// itself whichever way it winds. Only the pixels of `write` are
/// written, each as it would be were all of them (M13.3).
fn fill_polygon_by_area(
    pixmap: &mut tiny_skia::Pixmap,
    points: &[(f32, f32)],
    color: &Rgba8,
    clip: Clip,
    write: PixelRect,
) {
    fill_contours_by_area(
        pixmap,
        std::slice::from_ref(&points.to_vec()),
        color,
        clip,
        write,
    );
}

/// [`fill_polygon_by_area`] for several contours, filled by the nonzero
/// rule (gap batch E).
fn fill_contours_by_area(
    pixmap: &mut tiny_skia::Pixmap,
    contours: &[Vec<(f32, f32)>],
    color: &Rgba8,
    clip: Clip,
    write: PixelRect,
) {
    let Some(coverage) = contours_coverage(contours, clip, (pixmap.width(), pixmap.height()))
    else {
        return;
    };
    blend_coverage(pixmap, &coverage, color, write);
}

/// `color` blended into `pixmap` by `coverage`, the pixels of `write`
/// alone.
fn blend_coverage(
    pixmap: &mut tiny_skia::Pixmap,
    coverage: &Coverage,
    color: &Rgba8,
    write: PixelRect,
) {
    let pw = pixmap.width() as i64;
    let data = pixmap.data_mut();
    for row in 0..coverage.height {
        let py = coverage.y0 + row as i64;
        if !(write.y0 as i64..write.y1 as i64).contains(&py) {
            continue;
        }
        for col in 0..coverage.width {
            let covered = coverage.values[row * coverage.width + col];
            let px = coverage.x0 + col as i64;
            if covered <= 0.0 || !(write.x0 as i64..write.x1 as i64).contains(&px) {
                continue;
            }
            let idx = (py * pw + px) as usize * 4;
            let a = covered * color.a as f32 / 255.0;
            blend(&mut data[idx..idx + 4], color, a);
        }
    }
}

/// The coverage of a polygon's pixels (see [`contours_coverage`]): the
/// share of each pixel of the `width` by `height` block at `(x0, y0)`
/// the polygon covers, row-major, in `[0, 1]`.
struct Coverage {
    x0: i64,
    y0: i64,
    width: usize,
    height: usize,
    values: Vec<f32>,
}

/// A fingerprint of a group's `filters` and `mask`, 0 for neither: the
/// bits of their numbers hashed.
fn effects_key(filters: Option<&[FilterOp]>, mask: Option<&RoundedRect>) -> u64 {
    use std::hash::{Hash, Hasher};
    if filters.is_none() && mask.is_none() {
        return 0;
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for op in filters.unwrap_or_default() {
        let numbers: Vec<f32> = match op {
            FilterOp::Matrix(m) => m.to_vec(),
            FilterOp::Blur(sigma) => vec![-1.0, *sigma],
            FilterOp::DropShadow { x, y, sigma, color } => vec![
                -2.0,
                *x,
                *y,
                *sigma,
                f32::from(color.r),
                f32::from(color.g),
                f32::from(color.b),
                f32::from(color.a),
            ],
        };
        numbers.iter().for_each(|v| v.to_bits().hash(&mut hasher));
    }
    if let Some(m) = mask {
        [m.rect.x, m.rect.y, m.rect.w, m.rect.h]
            .iter()
            .chain(m.radii.iter().flat_map(|(h, v)| [h, v]))
            .for_each(|v| v.to_bits().hash(&mut hasher));
    }
    hasher.finish() | 1
}

/// A group's scratch run through its filter `ops` (gap batch E, D52), in
/// order, their lengths scaled by `(sx, sy)` to the scratch's pixels:
/// what the GPU backend's passes do, by the same arithmetic.
fn apply_filters(scratch: &mut tiny_skia::Pixmap, ops: &[FilterOp], (sx, sy): (f32, f32)) {
    let (w, h) = (scratch.width() as usize, scratch.height() as usize);
    let scale = (sx.abs() + sy.abs()) / 2.0;
    for op in ops {
        match op {
            FilterOp::Matrix(m) => {
                for px in scratch.data_mut().as_chunks_mut::<4>().0 {
                    *px = matrix_pixel(m, *px);
                }
            }
            FilterOp::Blur(sigma) => {
                let mut planes = planes_of(scratch.data(), w * h);
                for plane in &mut planes {
                    shadow::gaussian(plane, w, h, sigma * scale, 0.0);
                }
                write_planes(scratch.data_mut(), &planes);
            }
            FilterOp::DropShadow { x, y, sigma, color } => {
                let tint = tint_matrix(*color);
                let mut shade: Vec<u8> = scratch
                    .data()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|px| matrix_pixel(&tint, *px))
                    .collect();
                let mut planes = planes_of(&shade, w * h);
                for plane in &mut planes {
                    shadow::gaussian(plane, w, h, sigma * scale, 0.0);
                }
                write_planes(&mut shade, &planes);
                // The shadow moved by whole pixels, the group over it.
                let (dx, dy) = ((x * sx).round() as i64, (y * sy).round() as i64);
                let data = scratch.data_mut();
                for py in 0..h as i64 {
                    for px in 0..w as i64 {
                        let (qx, qy) = (px - dx, py - dy);
                        let under = if qx >= 0 && qy >= 0 && qx < w as i64 && qy < h as i64 {
                            let at = (qy as usize * w + qx as usize) * 4;
                            [shade[at], shade[at + 1], shade[at + 2], shade[at + 3]]
                        } else {
                            [0; 4]
                        };
                        let at = (py as usize * w + px as usize) * 4;
                        let over = 255 - u32::from(data[at + 3]);
                        for c in 0..4 {
                            data[at + c] = (u32::from(data[at + c])
                                + (u32::from(under[c]) * over + 127) / 255)
                                .min(255) as u8;
                        }
                    }
                }
            }
        }
    }
}

/// The matrix that makes a pixel `color` in the pixel's alpha: a drop
/// shadow's tint.
pub(crate) fn tint_matrix(color: Rgba8) -> [f32; 20] {
    let mut m = [0.0f32; 20];
    m[4] = f32::from(color.r) / 255.0;
    m[9] = f32::from(color.g) / 255.0;
    m[14] = f32::from(color.b) / 255.0;
    m[18] = f32::from(color.a) / 255.0;
    m
}

/// A premultiplied pixel through a colour matrix on its unpremultiplied
/// colour, clamped, premultiplied again, as the GPU's filter pass does.
fn matrix_pixel(m: &[f32; 20], px: [u8; 4]) -> [u8; 4] {
    let a = f32::from(px[3]) / 255.0;
    let c = if a > 0.0 {
        [0, 1, 2].map(|i| (f32::from(px[i]) / 255.0 / a).min(1.0))
    } else {
        [0.0; 3]
    };
    let v = [c[0], c[1], c[2], a];
    let out = [0, 1, 2, 3].map(|r| {
        (m[r * 5] * v[0]
            + m[r * 5 + 1] * v[1]
            + m[r * 5 + 2] * v[2]
            + m[r * 5 + 3] * v[3]
            + m[r * 5 + 4])
            .clamp(0.0, 1.0)
    });
    let alpha = out[3];
    [
        (out[0] * alpha * 255.0).round() as u8,
        (out[1] * alpha * 255.0).round() as u8,
        (out[2] * alpha * 255.0).round() as u8,
        (alpha * 255.0).round() as u8,
    ]
}

/// The four channels of premultiplied pixels as planes of `0..=1`.
fn planes_of(data: &[u8], n: usize) -> [Vec<f32>; 4] {
    let mut planes = [
        vec![0.0f32; n],
        vec![0.0f32; n],
        vec![0.0f32; n],
        vec![0.0f32; n],
    ];
    for (i, px) in data.as_chunks::<4>().0.iter().enumerate() {
        for c in 0..4 {
            planes[c][i] = f32::from(px[c]) / 255.0;
        }
    }
    planes
}

/// [`planes_of`] back into pixels, each colour at most its alpha.
fn write_planes(data: &mut [u8], planes: &[Vec<f32>; 4]) {
    for (i, px) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let a = (planes[3][i].clamp(0.0, 1.0) * 255.0).round() as u8;
        for c in 0..3 {
            px[c] = ((planes[c][i].clamp(0.0, 1.0) * 255.0).round() as u8).min(a);
        }
        px[3] = a;
    }
}

/// The shadow `item` drawn into `pixmap` through `(sx, sy, tx, ty)`,
/// under `clip`, writing the pixels of `write` alone (gap batch E, D52).
fn fill_shadow(
    pixmap: &mut tiny_skia::Pixmap,
    item: &DisplayItem,
    clip: Clip,
    through: (f32, f32, f32, f32),
    write: PixelRect,
) {
    let Some(coverage) =
        shadow_item_coverage(item, clip, through, (pixmap.width(), pixmap.height()))
    else {
        return;
    };
    let DisplayItem::Shadow { color, .. } = item else {
        return;
    };
    blend_coverage(pixmap, &coverage, color, write);
}

/// The coverage of the text shadow `item` (D56) in a `size` raster,
/// through `(sx, sy, tx, ty)` under `clip`: its glyphs' masks where the
/// run draws them, blurred. What both backends draw.
pub(crate) fn text_shadow_coverage(
    text: &mut GlyphCache,
    item: &DisplayItem,
    clip: Clip,
    (sx, sy, tx, ty): (f32, f32, f32, f32),
    size: (u32, u32),
) -> Option<Coverage> {
    let DisplayItem::TextShadow {
        text: run,
        x,
        y,
        size: font_size,
        font,
        sigma,
        ..
    } = item
    else {
        return None;
    };
    let sigma = (sigma * (sx.abs() + sy.abs()) / 2.0).clamp(0.0, shadow::MAX_SHADOW_SIGMA);
    let e = shadow::reach(sigma) as i64;
    let (ox, oy) = (x * sx + tx, y * sy + ty);
    if !ox.is_finite() || !oy.is_finite() {
        return None;
    }
    // The glyphs' masks, where they go.
    let mut placed: Vec<(Drawn, u16, i64, i64)> = Vec::new();
    let mut ink: Option<(i64, i64, i64, i64)> = None;
    for (drawn, g) in text.shaped(*font, run, *font_size) {
        let mask = if sx == sy {
            text.mask_for(drawn, g.glyph_id, font_size * sx)
        } else {
            text.scaled_mask(drawn, g.glyph_id, *font_size, (sx, sy))
        };
        if mask.width == 0 || mask.height == 0 {
            continue;
        }
        let gx = (ox + g.x * sx + mask.left as f32).floor() as i64;
        let gy = (oy + g.y * sy + mask.top as f32).floor() as i64;
        let (w, h) = (mask.width as i64, mask.height as i64);
        ink = Some(match ink {
            None => (gx, gy, gx + w, gy + h),
            Some((a, b, c, d)) => (a.min(gx), b.min(gy), c.max(gx + w), d.max(gy + h)),
        });
        placed.push((drawn, g.glyph_id, gx, gy));
    }
    let (ix0, iy0, ix1, iy1) = ink?;
    let visible = clip.pixels(size.0, size.1)?;
    // What shows: the ink and the blur's reach, in the raster and clip.
    let sx0 = (ix0 - e).max(i64::from(visible.x0)).max(0);
    let sy0 = (iy0 - e).max(i64::from(visible.y0)).max(0);
    let sx1 = (ix1 + e).min(i64::from(visible.x1)).min(i64::from(size.0));
    let sy1 = (iy1 + e).min(i64::from(visible.y1)).min(i64::from(size.1));
    if sx0 >= sx1 || sy0 >= sy1 {
        return None;
    }
    // The work: the ink and the blur's reach whatever the clip, so that
    // a pixel comes out the same in a part of the raster as in the whole.
    let (wx0, wy0) = (ix0 - e, iy0 - e);
    let (w, h) = ((ix1 - ix0 + 2 * e) as usize, (iy1 - iy0 + 2 * e) as usize);
    if (w as u64) * (h as u64) > MAX_FRAME_PIXELS {
        return None;
    }
    let mut values = vec![0.0f32; w * h];
    for (drawn, glyph, gx, gy) in placed {
        let mask = if sx == sy {
            text.mask_for(drawn, glyph, font_size * sx)
        } else {
            text.scaled_mask(drawn, glyph, *font_size, (sx, sy))
        };
        for row in 0..mask.height as i64 {
            let vy = gy + row - wy0;
            if vy < 0 || vy >= h as i64 {
                continue;
            }
            for col in 0..mask.width as i64 {
                let vx = gx + col - wx0;
                if vx < 0 || vx >= w as i64 {
                    continue;
                }
                let c = f32::from(mask.coverage[(row * mask.width as i64 + col) as usize]) / 255.0;
                let at = vy as usize * w + vx as usize;
                values[at] = (values[at] + c).min(1.0);
            }
        }
    }
    shadow::gaussian(&mut values, w, h, sigma, 0.0);
    let (cw, ch) = ((sx1 - sx0) as usize, (sy1 - sy0) as usize);
    let mut out = vec![0.0f32; cw * ch];
    let mut any = false;
    for row in 0..ch {
        for col in 0..cw {
            let at = (sy0 - wy0) as usize + row;
            let v = values[at * w + (sx0 - wx0) as usize + col].clamp(0.0, 1.0);
            any |= v > 0.0;
            out[row * cw + col] = v;
        }
    }
    any.then_some(Coverage {
        x0: sx0,
        y0: sy0,
        width: cw,
        height: ch,
        values: out,
    })
}

/// The coverage of the shadow `item` in a `size` raster, through
/// `(sx, sy, tx, ty)` under `clip`: what both backends draw.
fn shadow_item_coverage(
    item: &DisplayItem,
    clip: Clip,
    (sx, sy, tx, ty): (f32, f32, f32, f32),
    size: (u32, u32),
) -> Option<Coverage> {
    let DisplayItem::Shadow {
        shape,
        sigma,
        inset,
        boxed,
        ..
    } = item
    else {
        return None;
    };
    let shape = mapped_by(shape, (sx, sy, tx, ty));
    let boxed = mapped_by(boxed, (sx, sy, tx, ty));
    let sigma = sigma * (sx.abs() + sy.abs()) / 2.0;
    shadow::shadow_coverage(&shape, sigma, *inset, &boxed, clip, size)
}

/// `mask` in the group's coordinates, mapped by `base` into a scratch's,
/// which only translates and scales: its rectangle and radii.
fn mapped_mask(mask: &RoundedRect, base: &Matrix) -> Option<RoundedRect> {
    Some(mapped_by(mask, base.scale_and_translation()?))
}

/// `r` scaled by `(sx, sy)` and moved by `(tx, ty)`.
fn mapped_by(mask: &RoundedRect, (sx, sy, tx, ty): (f32, f32, f32, f32)) -> RoundedRect {
    let r = mask.rect;
    RoundedRect {
        rect: paint::Rect {
            x: r.x * sx + tx,
            y: r.y * sy + ty,
            w: r.w * sx,
            h: r.h * sy,
        },
        radii: mask.radii.map(|(h, v)| (h * sx.abs(), v * sy.abs())),
    }
}

/// Multiplies a group's scratch by the coverage of its rounded `mask`,
/// in the group's coordinates, `base` mapping them to the scratch's (gap
/// batch E, D51): what is outside the rounded rectangle goes, its curve
/// anti-aliased by the exact area.
fn apply_mask(scratch: &mut tiny_skia::Pixmap, mask: Option<&RoundedRect>, base: &Matrix) {
    let Some(mask) = mask else {
        return;
    };
    let (w, h) = (scratch.width(), scratch.height());
    let data = scratch.data_mut();
    let coverage = mapped_mask(mask, base).and_then(|m| {
        contours_coverage(
            &[m.contour()],
            Clip::new(0.0, 0.0, w as f32, h as f32),
            (w, h),
        )
    });
    let Some(coverage) = coverage else {
        data.fill(0);
        return;
    };
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            let (cx, cy) = (x - coverage.x0, y - coverage.y0);
            let covered = if cx >= 0
                && cy >= 0
                && (cx as usize) < coverage.width
                && (cy as usize) < coverage.height
            {
                coverage.values[cy as usize * coverage.width + cx as usize]
            } else {
                0.0
            };
            if covered >= 1.0 {
                continue;
            }
            let at = (y as usize * w as usize + x as usize) * 4;
            for c in &mut data[at..at + 4] {
                *c = (f32::from(*c) * covered).round() as u8;
            }
        }
    }
}

/// The coverage of closed contours, each cut to `clip`, in a `width` by
/// `height` raster, by exact area: the share of each pixel they cover,
/// over the pixels of their bounds within the raster; `None` where they
/// cover none. Their edges are accumulated together, so that a contour
/// inside another the other way round is a hole (gap batch E, D50).
fn contours_coverage(
    contours: &[Vec<(f32, f32)>],
    clip: Clip,
    (width, height): (u32, u32),
) -> Option<Coverage> {
    let clipped: Vec<Vec<(f32, f32)>> = contours
        .iter()
        .map(|c| clip_polygon(c, clip))
        .filter(|c| c.len() >= 3)
        .collect();
    if clipped.is_empty()
        || clipped
            .iter()
            .flatten()
            .any(|p| !p.0.is_finite() || !p.1.is_finite())
    {
        return None;
    }
    let polygon: Vec<(f32, f32)> = clipped.iter().flatten().copied().collect();
    let (pw, ph) = (width as i64, height as i64);
    // The pixels the contours can touch: their bounds, within the frame.
    let min_x = polygon
        .iter()
        .map(|p| p.0)
        .fold(f32::INFINITY, f32::min)
        .floor() as i64;
    let min_y = polygon
        .iter()
        .map(|p| p.1)
        .fold(f32::INFINITY, f32::min)
        .floor() as i64;
    let max_x = polygon
        .iter()
        .map(|p| p.0)
        .fold(f32::NEG_INFINITY, f32::max)
        .ceil() as i64;
    let max_y = polygon
        .iter()
        .map(|p| p.1)
        .fold(f32::NEG_INFINITY, f32::max)
        .ceil() as i64;
    let (x0, y0) = (min_x.max(0), min_y.max(0));
    let (x1, y1) = (max_x.min(pw), max_y.min(ph));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (bw, bh) = ((x1 - x0) as usize, (y1 - y0) as usize);
    // One extra column: an edge's cover spills into the pixel after it.
    let stride = bw + 2;
    let mut acc = vec![0.0f32; stride * bh];
    for contour in &clipped {
        for i in 0..contour.len() {
            let (ax, ay) = contour[i];
            let (bx, by) = contour[(i + 1) % contour.len()];
            accumulate_edge(
                &mut acc,
                stride,
                bh,
                (ax - x0 as f32, ay - y0 as f32),
                (bx - x0 as f32, by - y0 as f32),
            );
        }
    }
    let mut values = vec![0.0f32; bw * bh];
    for row in 0..bh {
        let mut sum = 0.0f32;
        for col in 0..bw {
            sum += acc[row * stride + col];
            values[row * bw + col] = sum.abs().min(1.0);
        }
    }
    Some(Coverage {
        x0,
        y0,
        width: bw,
        height: bh,
        values,
    })
}

/// Adds one edge of a polygon to the accumulation buffer `acc` of
/// `stride` columns and `height` rows, in that buffer's coordinates:
/// for each row the edge crosses, the signed area it sweeps across the
/// pixels it passes through, so that the running sum along the row is
/// the covered area of each pixel. Points left of the buffer are
/// clamped to its left edge, which keeps their cover and drops the area
/// outside, and rows above or below it are skipped.
fn accumulate_edge(acc: &mut [f32], stride: usize, height: usize, p0: (f32, f32), p1: (f32, f32)) {
    if (p0.1 - p1.1).abs() <= f32::EPSILON {
        return;
    }
    let (dir, (x0, y0), (x1, y1)) = if p0.1 < p1.1 {
        (1.0, p0, p1)
    } else {
        (-1.0, p1, p0)
    };
    let dxdy = (x1 - x0) / (y1 - y0);
    let mut x = x0;
    if y0 < 0.0 {
        x -= y0 * dxdy;
    }
    let first_row = y0.max(0.0).floor() as usize;
    let last_row = (y1.ceil().max(0.0) as usize).min(height);
    let right = (stride - 1) as f32;
    for row in first_row..last_row {
        let line = row * stride;
        let dy = ((row + 1) as f32).min(y1) - (row as f32).max(y0);
        let xnext = x + dxdy * dy;
        let d = dy * dir;
        let (xa, xb) = if x < xnext { (x, xnext) } else { (xnext, x) };
        let (xa, xb) = (xa.clamp(0.0, right), xb.clamp(0.0, right));
        let xa_floor = xa.floor();
        let xa_i = xa_floor as usize;
        let xb_ceil = xb.ceil();
        let xb_i = (xb_ceil as usize).min(stride - 1);
        if xb_i <= xa_i + 1 {
            // Within one pixel column: its area left of the edge's
            // middle goes to it, the rest carries to the next.
            let xmf = 0.5 * (xa + xb) - xa_floor;
            acc[line + xa_i] += d - d * xmf;
            acc[line + xa_i + 1] += d * xmf;
        } else {
            // Across several columns: the triangles at each end and
            // the parallelogram slices between.
            let s = (xb - xa).recip();
            let xaf = xa - xa_floor;
            let a0 = 0.5 * s * (1.0 - xaf) * (1.0 - xaf);
            let xbf = xb - xb_ceil + 1.0;
            let am = 0.5 * s * xbf * xbf;
            acc[line + xa_i] += d * a0;
            if xb_i == xa_i + 2 {
                acc[line + xa_i + 1] += d * (1.0 - a0 - am);
            } else {
                let a1 = s * (1.5 - xaf);
                acc[line + xa_i + 1] += d * (a1 - a0);
                for col in xa_i + 2..xb_i - 1 {
                    acc[line + col] += d * s;
                }
                let a2 = a1 + (xb_i - xa_i - 3) as f32 * s;
                acc[line + xb_i - 1] += d * (1.0 - a2 - am);
            }
            acc[line + xb_i] += d * am;
        }
        x = xnext;
    }
}

/// Clips a polygon to `clip` (Sutherland–Hodgman against the four
/// edges). A convex input stays convex, and a simple one stays a
/// simple fill under the winding rule; fewer than three points means
/// nothing is left.
fn clip_polygon(points: &[(f32, f32)], clip: Clip) -> Vec<(f32, f32)> {
    let mut polygon = points.to_vec();
    polygon = clip_against(
        &polygon,
        |p| p.0 >= clip.x0,
        |a, b| intersect_x(a, b, clip.x0),
    );
    polygon = clip_against(
        &polygon,
        |p| p.0 <= clip.x1,
        |a, b| intersect_x(a, b, clip.x1),
    );
    polygon = clip_against(
        &polygon,
        |p| p.1 >= clip.y0,
        |a, b| intersect_y(a, b, clip.y0),
    );
    polygon = clip_against(
        &polygon,
        |p| p.1 <= clip.y1,
        |a, b| intersect_y(a, b, clip.y1),
    );
    polygon
}

/// One Sutherland–Hodgman pass: the part of `input` on the `inside`
/// side of an edge, `intersect` giving where a segment crosses it.
fn clip_against(
    input: &[(f32, f32)],
    inside: impl Fn((f32, f32)) -> bool,
    intersect: impl Fn((f32, f32), (f32, f32)) -> (f32, f32),
) -> Vec<(f32, f32)> {
    let mut output = Vec::with_capacity(input.len() + 1);
    for i in 0..input.len() {
        let current = input[i];
        let previous = input[(i + input.len() - 1) % input.len()];
        let (cur_in, prev_in) = (inside(current), inside(previous));
        if cur_in {
            if !prev_in {
                output.push(intersect(previous, current));
            }
            output.push(current);
        } else if prev_in {
            output.push(intersect(previous, current));
        }
    }
    output
}

/// Where the segment `a`-`b` crosses the vertical line `x`.
fn intersect_x(a: (f32, f32), b: (f32, f32), x: f32) -> (f32, f32) {
    let t = if b.0 == a.0 {
        0.0
    } else {
        (x - a.0) / (b.0 - a.0)
    };
    (x, a.1 + (b.1 - a.1) * t)
}

/// Where the segment `a`-`b` crosses the horizontal line `y`.
fn intersect_y(a: (f32, f32), b: (f32, f32), y: f32) -> (f32, f32) {
    let t = if b.1 == a.1 {
        0.0
    } else {
        (y - a.1) / (b.1 - a.1)
    };
    (a.0 + (b.0 - a.0) * t, y)
}

/// Composites the texels of `src`, a scratch or the tiles of a layer in
/// the group's coordinates, into the pixels of `region` of `dst`,
/// through `inverse`, from the raster's coordinates to the group's
/// (M19): each pixel's centre is mapped back, and where it lands within
/// the source's reach, the source is sampled bilinearly between texel
/// centres, the texels beyond the reach standing in as the source
/// says, and the sample blended over the pixel at `opacity`,
/// premultiplied. The mapping is of the raster's point alone, the
/// whole-texel origin of the source taken off after, so that the same
/// pixel samples the same place whatever the origin, and a region
/// composited on its own comes out as the whole does.
fn resample(
    dst: &mut tiny_skia::Pixmap,
    src: &impl Texels,
    inverse: &Matrix,
    opacity: f32,
    region: PixelRect,
) {
    let (rx0, ry0, rx1, ry1) = src.reach();
    let stride = dst.width() as usize;
    let data = dst.data_mut();
    for y in region.y0..region.y1 {
        for x in region.x0..region.x1 {
            let Some((qx, qy)) = inverse.project(x as f32 + 0.5, y as f32 + 0.5) else {
                continue;
            };
            if !(qx >= rx0 && qy >= ry0 && qx < rx1 && qy < ry1) {
                continue;
            }
            let (sx, sy) = (qx - 0.5, qy - 0.5);
            let (fx, fy) = (sx.floor(), sy.floor());
            let (wx, wy) = (sx - fx, sy - fy);
            let (ix, iy) = (fx as i64, fy as i64);
            let mut c = [0.0f32; 4];
            for (dx, dy, weight) in [
                (0, 0, (1.0 - wx) * (1.0 - wy)),
                (1, 0, wx * (1.0 - wy)),
                (0, 1, (1.0 - wx) * wy),
                (1, 1, wx * wy),
            ] {
                let t = src.texel(ix + dx, iy + dy);
                for (k, channel) in c.iter_mut().enumerate() {
                    *channel += t[k] * weight;
                }
            }
            let i = (y as usize * stride + x as usize) * 4;
            over(&mut data[i..i + 4], c, opacity);
        }
    }
}

/// Lays the premultiplied colour `src`, at `opacity`, over the
/// premultiplied pixel `px`: source-over on every channel, rounded.
fn over(px: &mut [u8], src: [f32; 4], opacity: f32) {
    let a = src[3] * opacity / 255.0;
    for (k, channel) in src.iter().enumerate() {
        px[k] = rounded(channel * opacity + px[k] as f32 * (1.0 - a));
    }
}

/// `v` to the nearest byte, a half away from zero, as `v.round() as
/// u8` gives it, saturating, without the call `f32::round` makes into
/// the C library on most targets: every blended pixel takes four.
fn rounded(v: f32) -> u8 {
    if v.is_nan() || v < 0.5 {
        return 0;
    }
    if v >= 255.5 {
        return 255;
    }
    let whole = v as u32;
    (whole + u32::from(v - whole as f32 >= 0.5)) as u8
}

/// A source of texels for [`resample`]: where it reaches in its own
/// coordinates, as `(x0, y0, x1, y1)`, outside which nothing is drawn,
/// and the texel at a point, which stands in beyond its edges.
trait Texels {
    fn reach(&self) -> (f32, f32, f32, f32);
    fn texel(&self, x: i64, y: i64) -> [f32; 4];
}

/// A pixmap whose top-left texel is at `origin`, a whole texel: its
/// edge texels stand in beyond its edges.
struct Placed<'a> {
    pixmap: &'a tiny_skia::Pixmap,
    origin: (f32, f32),
}

impl Texels for Placed<'_> {
    fn reach(&self) -> (f32, f32, f32, f32) {
        let (ox, oy) = self.origin;
        (
            ox,
            oy,
            ox + self.pixmap.width() as f32,
            oy + self.pixmap.height() as f32,
        )
    }

    fn texel(&self, x: i64, y: i64) -> [f32; 4] {
        let (sw, sh) = (self.pixmap.width() as i64, self.pixmap.height() as i64);
        let tx = (x - self.origin.0 as i64).clamp(0, sw - 1) as usize;
        let ty = (y - self.origin.1 as i64).clamp(0, sh - 1) as usize;
        texel_of(self.pixmap, tx, ty)
    }
}

/// The tiles of a layer (M19.4): `width` texels across from `left`, and
/// the rows held, from the first to the last; a row not held is clear,
/// and the texels at the sides stand in beyond them.
struct Tiled<'a> {
    rows: &'a BTreeMap<i32, Tile<tiny_skia::Pixmap>>,
    left: i32,
    width: u32,
}

impl Texels for Tiled<'_> {
    fn reach(&self) -> (f32, f32, f32, f32) {
        let tall = TILE_HEIGHT as f32;
        let first = self.rows.keys().next().copied().unwrap_or(0) as f32;
        let last = self.rows.keys().next_back().copied().unwrap_or(-1) as f32;
        (
            self.left as f32,
            first * tall,
            self.left as f32 + self.width as f32,
            (last + 1.0) * tall,
        )
    }

    fn texel(&self, x: i64, y: i64) -> [f32; 4] {
        let tall = TILE_HEIGHT as i64;
        let tx = (x - self.left as i64).clamp(0, self.width as i64 - 1) as usize;
        let row = y.div_euclid(tall);
        let Some(tile) = i32::try_from(row).ok().and_then(|row| self.rows.get(&row)) else {
            return [0.0; 4];
        };
        texel_of(&tile.pixels, tx, (y - row * tall) as usize)
    }
}

/// The texel at column `x` of row `y` of `pixmap`, as floats.
fn texel_of(pixmap: &tiny_skia::Pixmap, x: usize, y: usize) -> [f32; 4] {
    let i = (y * pixmap.width() as usize + x) * 4;
    let source = pixmap.data();
    [
        source[i] as f32,
        source[i + 1] as f32,
        source[i + 2] as f32,
        source[i + 3] as f32,
    ]
}

/// Draws `src`, whose top-left texel is at `origin` in its own
/// coordinates, which `matrix` maps to `dst`'s and `inverse` back, over
/// `dst` at `opacity`, writing the pixels of `within` alone: a copy of
/// its pixels, moved, when the matrix is a translation by whole pixels
/// and the origin is whole, else each pixel sampled as [`resample`]
/// does. Whether any pixel was reached.
fn composite_pixmap(
    dst: &mut tiny_skia::Pixmap,
    src: &tiny_skia::Pixmap,
    origin: (f32, f32),
    matrix: &Matrix,
    inverse: &Matrix,
    opacity: f32,
    within: PixelRect,
) -> bool {
    let (sw, sh) = (src.width() as i64, src.height() as i64);
    if let Some((dx, dy)) = whole_pixel_translation(matrix)
        && origin.0.fract() == 0.0
        && origin.1.fract() == 0.0
    {
        let at = (origin.0 as i64 + dx, origin.1 as i64 + dy);
        let Some(region) =
            PixelRect::new(at.0, at.1, at.0 + sw, at.1 + sh).and_then(|r| r.intersect(within))
        else {
            return false;
        };
        blit(dst, src, at, opacity, region);
        return true;
    }
    let Some((fx0, fy0, fx1, fy1)) = matrix.bounds(origin.0, origin.1, sw as f32, sh as f32) else {
        return false;
    };
    let Some(landed) = PixelRect::around(
        fx0 - 1.0,
        fy0 - 1.0,
        fx1 + 1.0,
        fy1 + 1.0,
        dst.width(),
        dst.height(),
    )
    .and_then(|r| r.intersect(within)) else {
        return false;
    };
    resample(
        dst,
        &Placed {
            pixmap: src,
            origin,
        },
        inverse,
        opacity,
        landed,
    );
    true
}

/// Lays `src`, its top-left pixel at `at` in `dst`'s coordinates, over
/// `dst` at `opacity`, pixel for pixel, writing the pixels of `region`
/// alone, which is inside both: a clear texel, which premultiplied is
/// nothing at all, leaves the pixel as it is, an opaque one at full
/// opacity is copied, and any other is laid over as [`over`] does. The
/// clear texels are most of a layer of tiles, the gaps between the
/// document's boxes (M19).
fn blit(
    dst: &mut tiny_skia::Pixmap,
    src: &tiny_skia::Pixmap,
    at: (i64, i64),
    opacity: f32,
    region: PixelRect,
) {
    if region.x1 <= region.x0 {
        return;
    }
    let (dw, sw) = (dst.width() as usize, src.width() as usize);
    let source = src.data();
    let data = dst.data_mut();
    let span = (region.x1 - region.x0) as usize * 4;
    let sx = (region.x0 as i64 - at.0) as usize;
    let copies = opacity >= 1.0;
    for y in region.y0..region.y1 {
        let sy = (y as i64 - at.1) as usize;
        let s = (sy * sw + sx) * 4;
        let d = (y as usize * dw + region.x0 as usize) * 4;
        let (from, to) = (&source[s..s + span], &mut data[d..d + span]);
        let mut i = 0;
        while i < span {
            match from[i + 3] {
                0 => i += 4,
                255 if copies => {
                    // A run of opaque texels, copied at once.
                    let start = i;
                    i += 4;
                    while i < span && from[i + 3] == 255 {
                        i += 4;
                    }
                    to[start..i].copy_from_slice(&from[start..i]);
                }
                _ => {
                    let texel = [
                        from[i] as f32,
                        from[i + 1] as f32,
                        from[i + 2] as f32,
                        from[i + 3] as f32,
                    ];
                    over(&mut to[i..i + 4], texel, opacity);
                    i += 4;
                }
            }
        }
    }
}

/// Blends `color` at the coverage `a`, in `[0, 1]`, over the
/// premultiplied pixel `px`: source-over on every channel, so that a
/// pixel of a clear scratch (M19) comes out premultiplied as a pixmap's
/// must be, and an opaque frame's pixel is the straight blend it was.
fn blend(px: &mut [u8], color: &Rgba8, a: f32) {
    let over = |dst: u8, src: u8| rounded(dst as f32 * (1.0 - a) + src as f32 * a);
    px[0] = over(px[0], color.r);
    px[1] = over(px[1], color.g);
    px[2] = over(px[2], color.b);
    px[3] = over(px[3], 255);
}

/// Alpha-composites a glyph mask onto the pixmap at `(base_x, base_y)`
/// (the mask's top-left, in pixel coordinates), touching only pixels
/// inside `clip` (M9.3).
fn blit_mask(
    pixmap: &mut tiny_skia::Pixmap,
    mask: &GlyphMask,
    color: &Rgba8,
    base_x: f32,
    base_y: f32,
    clip: Clip,
) {
    if mask.width == 0 || mask.height == 0 {
        return;
    }
    let pw = pixmap.width() as i64;
    let ph = pixmap.height() as i64;
    let (min_x, max_x) = clip.columns(pw);
    let (min_y, max_y) = clip.rows(ph);
    let origin_x = base_x.floor() as i64;
    let origin_y = base_y.floor() as i64;
    if origin_x >= max_x
        || origin_y >= max_y
        || origin_x + mask.width as i64 <= min_x
        || origin_y + mask.height as i64 <= min_y
    {
        return;
    }

    let data = pixmap.data_mut();
    let ca = color.a as f32 / 255.0;
    for row in 0..mask.height as i64 {
        let py = origin_y + row;
        if py < min_y || py >= max_y {
            continue;
        }
        for col in 0..mask.width as i64 {
            let px = origin_x + col;
            if px < min_x || px >= max_x {
                continue;
            }
            let alpha = mask.coverage[(row * mask.width as i64 + col) as usize] as f32 / 255.0;
            if alpha <= 0.0 {
                continue;
            }
            let a = alpha * ca;
            let idx = (py * pw + px) as usize * 4;
            blend(&mut data[idx..idx + 4], color, a);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paint::Rgba8;

    /// A backend over the bundled test font: the same glyphs on every
    /// machine, and a machine without fonts still runs the tests.
    fn test_backend() -> SoftwareBackend {
        SoftwareBackend::with_fonts(
            FontCollection::from_bytes(text::TEST_FONT.to_vec(), 0)
                .expect("the bundled font parses"),
        )
    }

    #[test]
    fn rasterizes_rects() {
        let mut backend = test_backend();
        let list = DisplayList {
            items: vec![
                DisplayItem::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                    color: Rgba8::rgb(0x11, 0x22, 0x33),
                },
                DisplayItem::Rect {
                    x: 4.0,
                    y: 4.0,
                    w: 2.0,
                    h: 2.0,
                    color: Rgba8::rgb(0xff, 0xff, 0xff),
                },
            ],
        };
        let buf = backend.rasterize(&list, 10, 10);
        assert_eq!(buf.len(), 10 * 10 * 4);
        assert_eq!(&buf[0..4], &[0x11, 0x22, 0x33, 0xff]);
        // Center pixel is white.
        let center = (5 * 10 + 5) as usize * 4;
        assert_eq!(&buf[center..center + 4], &[0xff, 0xff, 0xff, 0xff]);
    }

    /// The pixel at `(x, y)` of a `width`-wide RGBA8 buffer.
    fn px(buf: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
        let i = (y * width + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    const WHITE: [u8; 4] = [0xff, 0xff, 0xff, 0xff];
    const BLACK: [u8; 4] = [0, 0, 0, 0xff];

    fn white_frame(w: f32, h: f32) -> DisplayItem {
        DisplayItem::Rect {
            x: 0.0,
            y: 0.0,
            w,
            h,
            color: Rgba8::rgb(0xff, 0xff, 0xff),
        }
    }

    /// An opaque image `width` by `height` of the colours `pixels` gives,
    /// numbered `id`, as decoded: premultiplied RGBA.
    pub(crate) fn picture(id: u64, width: u32, height: u32, pixels: &[[u8; 4]]) -> ImageRef {
        let bytes: Vec<u8> = pixels.iter().flatten().copied().collect();
        ImageRef {
            id,
            frame: 0,
            orientation: Orientation::Normal,
            crop: None,
            pixels: Some(Arc::new(images::Image {
                width,
                height,
                frames: vec![images::Frame {
                    pixels: Arc::from(bytes),
                    delay: 100,
                }],
                plays: images::Plays::Times(1),
            })),
        }
    }

    const RED: [u8; 4] = [0xff, 0, 0, 0xff];
    const GREEN: [u8; 4] = [0, 0x80, 0, 0xff];
    const BLUE: [u8; 4] = [0, 0, 0xff, 0xff];

    fn image(x: f32, y: f32, w: f32, h: f32, image: ImageRef, sharp: bool) -> DisplayItem {
        DisplayItem::Image {
            x,
            y,
            w,
            h,
            image,
            sharp,
        }
    }

    #[test]
    fn a_sharp_sample_between_two_texels_takes_the_lower() {
        let mut backend = test_backend();
        // Four texels a row, drawn two pixels wide: each pixel's centre
        // falls between two texels, and takes the first of them.
        let row = picture(1, 4, 1, &[RED, GREEN, BLUE, WHITE]);
        let mut all = vec![white_frame(8.0, 8.0)];
        all.push(image(0.0, 0.0, 2.0, 1.0, row.clone(), true));
        // Half as large again: the second and fifth pixels' centres are
        // on the edges after the first and third texels.
        all.push(image(0.0, 2.0, 6.0, 1.0, row, true));
        let buf = backend
            .rasterize(&DisplayList { items: all }, 8, 8)
            .to_vec();
        assert_eq!([px(&buf, 8, 0, 0), px(&buf, 8, 1, 0)], [RED, BLUE]);
        let line: Vec<_> = (0..6).map(|x| px(&buf, 8, x, 2)).collect();
        assert_eq!(line, [RED, RED, GREEN, BLUE, BLUE, WHITE]);
    }

    #[test]
    fn a_cropped_image_draws_its_part_alone_repeated_or_not() {
        let mut backend = test_backend();
        // Four by one: red, green, blue, white; the middle two cut out.
        let row = picture(1, 4, 1, &[RED, GREEN, BLUE, WHITE]);
        let middle = ImageRef {
            crop: Some([0.25, 0.0, 0.75, 1.0]),
            ..row.clone()
        };
        let first = ImageRef {
            crop: Some([0.0, 0.0, 0.5, 1.0]),
            ..row.clone()
        };
        let mut all = vec![white_frame(8.0, 8.0)];
        all.push(image(0.0, 0.0, 4.0, 1.0, middle.clone(), true));
        all.push(image(4.0, 0.0, 4.0, 1.0, first, true));
        all.push(DisplayItem::Pattern {
            x: 0.0,
            y: 2.0,
            w: 8.0,
            h: 1.0,
            tile: [0.0, 2.0, 2.0, 1.0],
            gap: [0.0; 2],
            repeat: [true, false],
            image: middle,
            sharp: true,
        });
        let buf = backend
            .rasterize(&DisplayList { items: all }, 8, 8)
            .to_vec();
        let line = |y| (0..8).map(|x| px(&buf, 8, x, y)).collect::<Vec<_>>();
        assert_eq!(line(0), [GREEN, GREEN, BLUE, BLUE, RED, RED, GREEN, GREEN]);
        assert_eq!(
            line(2),
            [GREEN, BLUE, GREEN, BLUE, GREEN, BLUE, GREEN, BLUE]
        );
        // Edges on whole pixels, one at least; none for an empty crop.
        assert_eq!(crop_pixels([0.0, 0.0, 0.5, 1.0], 3, 1), Some([0, 0, 2, 1]));
        assert_eq!(crop_pixels([0.1, 0.1, 0.3, 0.3], 1, 1), Some([0, 0, 1, 1]));
        assert_eq!(crop_pixels([0.9, 0.0, 1.0, 1.0], 4, 4), Some([3, 0, 4, 4]));
        assert_eq!(crop_pixels([0.5, 0.0, 0.5, 1.0], 4, 4), None);
    }

    #[test]
    fn an_image_is_drawn_stretched_over_its_rectangle_once_it_has_pixels() {
        let mut backend = test_backend();
        let four = picture(1, 2, 2, &[RED, GREEN, BLUE, WHITE]);
        let draw = |backend: &mut SoftwareBackend, items: Vec<DisplayItem>| {
            let mut all = vec![white_frame(8.0, 8.0)];
            all.extend(items);
            backend
                .rasterize(&DisplayList { items: all }, 8, 8)
                .to_vec()
        };
        // Each texel over two by two pixels, the nearest taken.
        let buf = draw(
            &mut backend,
            vec![image(2.0, 2.0, 4.0, 4.0, four.clone(), true)],
        );
        assert_eq!(px(&buf, 8, 2, 2), RED);
        assert_eq!(px(&buf, 8, 3, 3), RED);
        assert_eq!(px(&buf, 8, 4, 2), GREEN);
        assert_eq!(px(&buf, 8, 2, 5), BLUE);
        assert_eq!(px(&buf, 8, 5, 5), WHITE);
        assert_eq!(px(&buf, 8, 1, 1), WHITE);
        assert_eq!(px(&buf, 8, 6, 2), WHITE);
        // Texel for pixel, blended or not, each pixel is its texel.
        let buf = draw(
            &mut backend,
            vec![image(0.0, 0.0, 2.0, 2.0, four.clone(), false)],
        );
        assert_eq!(
            [px(&buf, 8, 0, 0), px(&buf, 8, 1, 0), px(&buf, 8, 0, 1)],
            [RED, GREEN, BLUE]
        );
        // Blended between texel centres when stretched.
        let buf = draw(
            &mut backend,
            vec![image(0.0, 0.0, 8.0, 2.0, four.clone(), false)],
        );
        let middle = px(&buf, 8, 3, 0);
        assert!(middle[0] > 0 && middle[1] > 0, "{middle:?}");
        // Clipped.
        let buf = draw(
            &mut backend,
            vec![
                DisplayItem::PushClip {
                    x: 0.0,
                    y: 0.0,
                    w: 3.0,
                    h: 3.0,
                },
                image(0.0, 0.0, 4.0, 4.0, four.clone(), true),
                DisplayItem::PopClip,
            ],
        );
        assert_eq!(px(&buf, 8, 2, 0), GREEN);
        assert_eq!(px(&buf, 8, 3, 0), WHITE, "clipped");
        // Turned before it is drawn: a quarter turn clockwise puts the
        // left column, bottom first, along the top.
        let mut turned = picture(2, 2, 2, &[RED, GREEN, BLUE, WHITE]);
        turned.orientation = Orientation::Rotate90;
        let buf = draw(&mut backend, vec![image(0.0, 0.0, 2.0, 2.0, turned, true)]);
        assert_eq!(
            [px(&buf, 8, 0, 0), px(&buf, 8, 1, 0), px(&buf, 8, 0, 1)],
            [BLUE, RED, WHITE]
        );
        // A pixel is the image's where its centre is inside the image.
        let buf = draw(
            &mut backend,
            vec![image(0.4, 0.0, 2.0, 2.0, four.clone(), true)],
        );
        assert_eq!([px(&buf, 8, 0, 0), px(&buf, 8, 1, 0)], [RED, GREEN]);
        assert_eq!(px(&buf, 8, 2, 0), WHITE);
        // Nothing before it is decoded.
        let mut coming = four.clone();
        coming.pixels = None;
        let buf = draw(&mut backend, vec![image(0.0, 0.0, 8.0, 8.0, coming, true)]);
        assert_eq!(px(&buf, 8, 4, 4), WHITE);
    }

    fn pattern(
        area: [f32; 4],
        tile: [f32; 4],
        gap: [f32; 2],
        repeat: [bool; 2],
        image: ImageRef,
    ) -> DisplayItem {
        DisplayItem::Pattern {
            x: area[0],
            y: area[1],
            w: area[2],
            h: area[3],
            tile,
            gap,
            repeat,
            image,
            sharp: true,
        }
    }

    #[test]
    fn a_pattern_repeats_its_tile_over_its_area_and_no_further() {
        let mut backend = test_backend();
        let two = picture(1, 2, 1, &[RED, BLUE]);
        let draw = |backend: &mut SoftwareBackend, item: DisplayItem| {
            backend
                .rasterize(
                    &DisplayList {
                        items: vec![white_frame(16.0, 8.0), item],
                    },
                    16,
                    8,
                )
                .to_vec()
        };
        // Both ways, from a tile at (1, 1): each pixel's texel by its
        // place in the tile.
        let buf = draw(
            &mut backend,
            pattern(
                [0.0, 0.0, 16.0, 8.0],
                [1.0, 1.0, 2.0, 1.0],
                [0.0; 2],
                [true; 2],
                two.clone(),
            ),
        );
        assert_eq!(
            [px(&buf, 16, 0, 0), px(&buf, 16, 1, 0), px(&buf, 16, 2, 5)],
            [BLUE, RED, BLUE]
        );
        // Along x alone: the tile's row, cut to the area.
        let buf = draw(
            &mut backend,
            pattern(
                [4.0, 0.0, 6.0, 8.0],
                [1.0, 3.0, 2.0, 1.0],
                [0.0; 2],
                [true, false],
                two.clone(),
            ),
        );
        assert_eq!(
            [px(&buf, 16, 4, 3), px(&buf, 16, 5, 3), px(&buf, 16, 9, 3)],
            [BLUE, RED, RED]
        );
        assert_eq!(
            [px(&buf, 16, 3, 3), px(&buf, 16, 10, 3), px(&buf, 16, 5, 2)],
            [WHITE; 3]
        );
        // Spaced: a gap of two between tiles.
        let buf = draw(
            &mut backend,
            pattern(
                [0.0, 0.0, 16.0, 1.0],
                [0.0, 0.0, 2.0, 1.0],
                [2.0, 0.0],
                [true, false],
                two.clone(),
            ),
        );
        assert_eq!(
            [
                px(&buf, 16, 0, 0),
                px(&buf, 16, 1, 0),
                px(&buf, 16, 2, 0),
                px(&buf, 16, 3, 0),
                px(&buf, 16, 4, 0)
            ],
            [RED, BLUE, WHITE, WHITE, RED]
        );
        // One tile, alone.
        let buf = draw(
            &mut backend,
            pattern(
                [0.0, 0.0, 16.0, 8.0],
                [3.0, 2.0, 4.0, 2.0],
                [0.0; 2],
                [false; 2],
                two,
            ),
        );
        assert_eq!(
            [
                px(&buf, 16, 3, 2),
                px(&buf, 16, 6, 3),
                px(&buf, 16, 7, 2),
                px(&buf, 16, 3, 4)
            ],
            [RED, BLUE, WHITE, WHITE]
        );
    }

    #[test]
    fn a_pattern_of_too_many_spaced_tiles_is_one_fill() {
        let fills = pattern_fills(
            [0.0, 0.0, 10_000.0, 10_000.0],
            [0.0, 0.0, 1.0, 1.0],
            [0.5, 0.5],
            [true; 2],
            Clip::new(0.0, 0.0, 10_000.0, 10_000.0),
            (1.0, 1.0, 0.0, 0.0),
        );
        assert_eq!(fills.len(), 1);
        assert!(fills[0].repeat);
        let fills = pattern_fills(
            [0.0, 0.0, 10.0, 1.0],
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 0.0],
            [true, false],
            Clip::new(0.0, 0.0, 10.0, 1.0),
            (1.0, 1.0, 0.0, 0.0),
        );
        assert_eq!(fills.len(), 5);
    }

    #[test]
    fn an_image_given_its_pixels_is_drawn_again_where_it_is() {
        let mut backend = test_backend();
        let four = picture(1, 2, 2, &[RED, GREEN, BLUE, WHITE]);
        let mut coming = four.clone();
        coming.pixels = None;
        let list = |picture: ImageRef| DisplayList {
            items: vec![
                white_frame(32.0, 32.0),
                image(4.0, 4.0, 8.0, 8.0, picture, true),
            ],
        };
        backend.rasterize(&list(coming), 32, 32);
        let buf = backend.rasterize(&list(four), 32, 32).to_vec();
        assert_eq!(px(&buf, 32, 4, 4), RED);
        assert_eq!(px(&buf, 32, 11, 11), WHITE);
        match backend.redrawn() {
            Redrawn::Rects(rects) => {
                assert!(rects.iter().all(|r| r.x0 >= 4 && r.x1 <= 12), "{rects:?}")
            }
            other => panic!("drawn again in part, not {other:?}"),
        }
    }

    #[test]
    fn a_clip_keeps_a_rect_inside_it_and_an_unmatched_pop_is_harmless() {
        let mut backend = test_backend();
        let list = DisplayList {
            items: vec![
                white_frame(10.0, 10.0),
                DisplayItem::PopClip, // nothing to pop: ignored
                DisplayItem::PushClip {
                    x: 3.0,
                    y: 3.0,
                    w: 4.0,
                    h: 4.0,
                },
                DisplayItem::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                    color: Rgba8::rgb(0, 0, 0),
                },
                DisplayItem::PopClip,
            ],
        };
        let buf = backend.rasterize(&list, 10, 10);
        for y in 0..10 {
            for x in 0..10 {
                let inside = (3..7).contains(&x) && (3..7).contains(&y);
                assert_eq!(
                    px(buf, 10, x, y),
                    if inside { BLACK } else { WHITE },
                    "({x}, {y})"
                );
            }
        }
    }

    #[test]
    fn nested_clips_intersect_and_end_with_their_pop() {
        let mut backend = test_backend();
        let black = |x: f32, y: f32, w: f32, h: f32| DisplayItem::Rect {
            x,
            y,
            w,
            h,
            color: Rgba8::rgb(0, 0, 0),
        };
        let list = DisplayList {
            items: vec![
                white_frame(10.0, 10.0),
                DisplayItem::PushClip {
                    x: 0.0,
                    y: 0.0,
                    w: 5.0,
                    h: 5.0,
                },
                DisplayItem::PushClip {
                    x: 3.0,
                    y: 3.0,
                    w: 5.0,
                    h: 5.0,
                },
                black(0.0, 0.0, 10.0, 10.0), // only 3..5 x 3..5
                DisplayItem::PopClip,
                black(0.0, 0.0, 1.0, 10.0), // the outer clip: column 0, rows 0..5
                DisplayItem::PopClip,
                black(9.0, 9.0, 1.0, 1.0), // no clip: the corner
            ],
        };
        let buf = backend.rasterize(&list, 10, 10);
        for y in 0..10 {
            for x in 0..10 {
                let expect = ((3..5).contains(&x) && (3..5).contains(&y))
                    || (x == 0 && y < 5)
                    || (x == 9 && y == 9);
                assert_eq!(
                    px(buf, 10, x, y),
                    if expect { BLACK } else { WHITE },
                    "({x}, {y})"
                );
            }
        }
    }

    #[test]
    fn a_clip_keeps_text_inside_it() {
        // A 16px "M" with its baseline at 12 covers most of a 10 x 10
        // frame; clipped to the middle 4 x 4, only those pixels change.
        let mut backend = test_backend();
        let text = DisplayItem::Text {
            text: "M".to_string(),
            x: -2.0,
            y: 12.0,
            size: 16.0,
            color: Rgba8::rgb(0, 0, 0),
            font: Default::default(),
        };
        let unclipped = backend
            .rasterize(
                &DisplayList {
                    items: vec![white_frame(10.0, 10.0), text.clone()],
                },
                10,
                10,
            )
            .to_vec();
        let clipped = backend.rasterize(
            &DisplayList {
                items: vec![
                    white_frame(10.0, 10.0),
                    DisplayItem::PushClip {
                        x: 3.0,
                        y: 3.0,
                        w: 4.0,
                        h: 4.0,
                    },
                    text,
                    DisplayItem::PopClip,
                ],
            },
            10,
            10,
        );
        let mut inked_inside = 0;
        let mut inked_outside_unclipped = 0;
        for y in 0..10 {
            for x in 0..10 {
                let inside = (3..7).contains(&x) && (3..7).contains(&y);
                if inside {
                    assert_eq!(px(clipped, 10, x, y), px(&unclipped, 10, x, y));
                    inked_inside += (px(clipped, 10, x, y) != WHITE) as u32;
                } else {
                    assert_eq!(px(clipped, 10, x, y), WHITE, "({x}, {y}) outside the clip");
                    inked_outside_unclipped += (px(&unclipped, 10, x, y) != WHITE) as u32;
                }
            }
        }
        assert!(inked_inside > 0, "the glyph reaches into the clip");
        assert!(
            inked_outside_unclipped > 0,
            "without the clip the glyph inks outside it"
        );
    }

    #[test]
    fn shaped_runs_are_cached_across_frames_bounded_and_cleared() {
        let mut backend = test_backend();
        let item = |text: &str, size: f32| DisplayItem::Text {
            text: text.to_string(),
            x: 0.0,
            y: 10.0,
            size,
            color: Rgba8::rgb(0, 0, 0),
            font: Default::default(),
        };
        let list = DisplayList {
            items: vec![
                item("hello", 16.0),
                item("hello", 16.0),
                item("hello", 20.0),
            ],
        };
        let first = backend.rasterize(&list, 40, 20).to_vec();
        assert_eq!(backend.shape_cache_len(), 2, "one run per (text, size)");
        let second = backend.rasterize(&list, 40, 20);
        assert_eq!(first, second, "a cached run draws the same pixels");
        assert_eq!(backend.shape_cache_len(), 2);
        // Past the glyph budget the cache starts again.
        backend.text.cached_glyphs = SHAPE_CACHE_GLYPHS - 1;
        backend.rasterize(
            &DisplayList {
                items: vec![item("another", 16.0)],
            },
            40,
            20,
        );
        assert_eq!(backend.shape_cache_len(), 1);
        assert!(backend.text.cached_glyphs <= SHAPE_CACHE_GLYPHS);
        backend.clear_glyph_cache();
        assert_eq!(
            (backend.shape_cache_len(), backend.text.cached_glyphs),
            (0, 0)
        );
    }

    #[test]
    fn a_filtered_group_is_drawn_through_its_operations() {
        // Gap batch E, D52.
        use paint::filter::FilterOp;
        let mut backend = test_backend();
        let filtered = |ops: Vec<FilterOp>| DisplayList {
            items: vec![
                white_frame(60.0, 60.0),
                DisplayItem::PushGroup {
                    matrix: Matrix::IDENTITY,
                    opacity: 1.0,
                    key: group_key(),
                    layer: None,
                    mask: None,
                    filters: Some(ops.into()),
                },
                DisplayItem::Rect {
                    x: 20.0,
                    y: 20.0,
                    w: 20.0,
                    h: 20.0,
                    color: Rgba8::rgb(255, 0, 0),
                },
                DisplayItem::PopGroup,
            ],
        };
        let ops = |filters: &[style::computed::Filter]| {
            paint::filter::filter_ops(filters, |c| Rgba8 {
                r: (c.r * 255.0) as u8,
                g: (c.g * 255.0) as u8,
                b: (c.b * 255.0) as u8,
                a: (c.a * 255.0) as u8,
            })
        };
        use style::computed::Filter as F;
        // An inverted red is cyan; gray red is a gray.
        let buf = backend
            .rasterize(&filtered(ops(&[F::Invert(1.0)])), 60, 60)
            .to_vec();
        assert_eq!(px(&buf, 60, 30, 30), [0, 255, 255, 255]);
        assert_eq!(px(&buf, 60, 5, 5), WHITE, "nothing drawn stays nothing");
        let buf = backend
            .rasterize(&filtered(ops(&[F::Grayscale(1.0)])), 60, 60)
            .to_vec();
        assert_eq!(px(&buf, 60, 30, 30), [54, 54, 54, 255]);
        // A matrix takes a translucent colour unpremultiplied: half red
        // inverted is half cyan, over white.
        let half = DisplayList {
            items: vec![
                white_frame(60.0, 60.0),
                DisplayItem::PushGroup {
                    matrix: Matrix::IDENTITY,
                    opacity: 1.0,
                    key: group_key(),
                    layer: None,
                    mask: None,
                    filters: Some(ops(&[F::Invert(1.0)]).into()),
                },
                DisplayItem::Rect {
                    x: 20.0,
                    y: 20.0,
                    w: 20.0,
                    h: 20.0,
                    color: Rgba8 {
                        r: 255,
                        g: 0,
                        b: 0,
                        a: 128,
                    },
                },
                DisplayItem::PopGroup,
            ],
        };
        let buf = backend.rasterize(&half, 60, 60).to_vec();
        let p = px(&buf, 60, 30, 30);
        assert!(
            p[0] < 130 && p[0] > 124 && p[1] == 255 && p[2] == 255,
            "{p:?}"
        );
        // A blur reaches past the square, and fades its edge.
        let buf = backend
            .rasterize(&filtered(ops(&[F::Blur(8.0)])), 60, 60)
            .to_vec();
        assert_eq!(px(&buf, 60, 30, 30)[0], 255);
        assert!(px(&buf, 60, 17, 30)[1] < 255, "past the edge");
        assert_eq!(px(&buf, 60, 2, 30), WHITE, "far past it");
        // A drop shadow under it, moved by its offset.
        let shadow = F::DropShadow {
            color: style::computed::Color::rgb8(0, 0, 255),
            x: 10.0,
            y: 10.0,
            blur: 0.0,
        };
        let buf = backend
            .rasterize(&filtered(ops(&[shadow])), 60, 60)
            .to_vec();
        assert_eq!(px(&buf, 60, 30, 30), [255, 0, 0, 255], "the box over it");
        assert_eq!(px(&buf, 60, 45, 45), [0, 0, 255, 255], "the shadow");
        assert_eq!(px(&buf, 60, 15, 15), WHITE);
        // A blurred square moved: what is redrawn is what a whole frame
        // gives, the blur's reach past the square among the damage.
        let moved = |x: f32| DisplayList {
            items: vec![
                white_frame(60.0, 60.0),
                DisplayItem::PushGroup {
                    matrix: Matrix::IDENTITY,
                    opacity: 1.0,
                    key: group_key(),
                    layer: None,
                    mask: None,
                    filters: Some(ops(&[F::Blur(6.0)]).into()),
                },
                DisplayItem::Rect {
                    x,
                    y: 20.0,
                    w: 10.0,
                    h: 10.0,
                    color: Rgba8::rgb(0, 0, 0),
                },
                DisplayItem::PopGroup,
            ],
        };
        backend.rasterize(&moved(10.0), 60, 60);
        let incremental = backend.rasterize(&moved(30.0), 60, 60).to_vec();
        let whole = test_backend().rasterize(&moved(30.0), 60, 60).to_vec();
        assert_eq!(incremental, whole);
        // A box wholly off the frame casts its shadow onto it, and a
        // box moved off it takes its shadow along.
        let off = |at: f32| DisplayList {
            items: vec![
                white_frame(60.0, 60.0),
                DisplayItem::PushGroup {
                    matrix: Matrix::IDENTITY,
                    opacity: 1.0,
                    key: group_key(),
                    layer: None,
                    mask: None,
                    filters: Some(ops(&[shadow]).into()),
                },
                DisplayItem::Rect {
                    x: at,
                    y: at,
                    w: 20.0,
                    h: 20.0,
                    color: Rgba8::rgb(255, 0, 0),
                },
                DisplayItem::PopGroup,
            ],
        };
        let mut backend = test_backend();
        let buf = backend.rasterize(&off(-25.0), 60, 60).to_vec();
        assert_eq!(px(&buf, 60, 0, 0), [0, 0, 255, 255], "the shadow");
        assert_eq!(px(&buf, 60, 6, 6), WHITE);
        let buf = backend.rasterize(&off(-31.0), 60, 60).to_vec();
        assert_eq!(px(&buf, 60, 0, 0), WHITE, "gone with the box");
    }

    #[test]
    fn a_wide_spread_shadow_costs_what_shows() {
        // The pipeline fuzz target's timeout input (2026-12-06): two
        // words with `box-shadow: 0 0 0 999px red`, drawn at its widths
        // and scroll offsets, each frame whole. Worked out whole, about
        // 4M pixels a shadow, it took over 30 s under the fuzzer; cut to
        // what shows, a few milliseconds. In a debug build here: 2.0 to
        // 2.4 s worked out whole, 0.03 to 0.04 s cut; the bound between,
        // over ten times the one and a quarter of the other.
        let shadow = |x: f32| DisplayItem::Shadow {
            shape: Box::new(RoundedRect {
                rect: paint::Rect {
                    x: x - 999.0,
                    y: 8.0 - 999.0,
                    w: 9.5 + 1998.0,
                    h: 18.0 + 1998.0,
                },
                radii: [(0.0, 0.0); 4],
            }),
            sigma: 0.0,
            inset: false,
            boxed: Box::new(RoundedRect {
                rect: paint::Rect {
                    x,
                    y: 8.0,
                    w: 9.5,
                    h: 18.0,
                },
                radii: [(0.0, 0.0); 4],
            }),
            color: Rgba8::rgb(255, 0, 0),
        };
        let began = std::time::Instant::now();
        let mut backend = test_backend();
        // Each frame's words a fraction of a pixel along, as each width
        // lays them out: a new shadow each, none kept from another.
        let mut along = 0.0f32;
        for width in [1u32, 97, 800] {
            for scroll in [0.0f32, 30.0, 1000.0] {
                along += 0.03125;
                let list = DisplayList {
                    items: vec![
                        white_frame(width as f32, 64.0),
                        group(Matrix::translate(0.0, -scroll, 0.0), 1.0),
                        shadow(8.0 + along),
                        shadow(30.0 + along),
                        DisplayItem::PopGroup,
                    ],
                };
                backend.forget_frame();
                let pixels = backend.rasterize(&list, width, 64);
                // Red where the spread reaches, over the whole frame.
                assert_eq!(&pixels[..4], &[255, 0, 0, 255]);
            }
        }
        let took = began.elapsed();
        assert!(took < std::time::Duration::from_millis(500), "{took:?}");
    }

    #[test]
    fn a_shadow_under_a_scale_is_blurred_at_the_scale() {
        // Gap batch E, D52: a shadow drawn through a group scaling by two
        // is the shadow of twice the size and twice the blur.
        let mut backend = test_backend();
        let shadow = |at: f32, size: f32, sigma: f32| DisplayItem::Shadow {
            shape: Box::new(RoundedRect {
                rect: paint::Rect {
                    x: at,
                    y: at,
                    w: size,
                    h: size,
                },
                radii: [(0.0, 0.0); 4],
            }),
            sigma,
            inset: false,
            boxed: Box::new(RoundedRect {
                rect: paint::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 1.0,
                    h: 1.0,
                },
                radii: [(0.0, 0.0); 4],
            }),
            color: Rgba8::rgb(0, 0, 0),
        };
        let scaled = DisplayList {
            items: vec![
                white_frame(100.0, 100.0),
                group(Matrix::scale(2.0, 2.0, 1.0), 1.0),
                shadow(10.0, 20.0, 3.0),
                DisplayItem::PopGroup,
            ],
        };
        let plain = DisplayList {
            items: vec![white_frame(100.0, 100.0), shadow(20.0, 40.0, 6.0)],
        };
        let a = backend.rasterize(&scaled, 100, 100).to_vec();
        let b = backend.rasterize(&plain, 100, 100).to_vec();
        assert_eq!(a, b);
    }

    #[test]
    fn a_masked_group_shows_inside_its_rounded_rectangle_alone() {
        // Gap batch E, D51: a red square under a mask of radius 10 at
        // (10, 10) 40 by 40, over white; scaled by two by a group around.
        let mut backend = test_backend();
        let red = Rgba8::rgb(255, 0, 0);
        let masked = |outer: Matrix| DisplayList {
            items: vec![
                white_frame(120.0, 120.0),
                group(outer, 1.0),
                DisplayItem::PushGroup {
                    matrix: Matrix::IDENTITY,
                    opacity: 1.0,
                    key: group_key(),
                    layer: None,
                    mask: Some(Box::new(RoundedRect {
                        rect: paint::Rect {
                            x: 10.0,
                            y: 10.0,
                            w: 40.0,
                            h: 40.0,
                        },
                        radii: [(10.0, 10.0); 4],
                    })),
                    filters: None,
                },
                DisplayItem::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 60.0,
                    h: 60.0,
                    color: red,
                },
                DisplayItem::PopGroup,
                DisplayItem::PopGroup,
            ],
        };
        let buf = backend
            .rasterize(&masked(Matrix::IDENTITY), 120, 120)
            .to_vec();
        assert_eq!(px(&buf, 120, 30, 30), [255, 0, 0, 0xff], "inside");
        assert_eq!(px(&buf, 120, 5, 30), WHITE, "outside the rectangle");
        assert_eq!(px(&buf, 120, 11, 11), WHITE, "outside the curve");
        assert_eq!(
            px(&buf, 120, 11, 30),
            [255, 0, 0, 0xff],
            "inside the straight edge"
        );
        let edge = px(&buf, 120, 12, 12);
        assert!(edge[1] > 0 && edge[1] < 255, "the curve blends: {edge:?}");
        // Under a scale the mask scales with the content.
        let buf = backend.rasterize(&masked(Matrix::scale(2.0, 2.0, 1.0)), 120, 120);
        assert_eq!(px(buf, 120, 24, 24), WHITE, "outside the scaled curve");
        assert_eq!(px(buf, 120, 60, 60), [255, 0, 0, 0xff]);
    }

    #[test]
    fn a_paths_inner_contour_the_other_way_round_is_a_hole() {
        // Gap batch E, D50: a 10-pixel square band round a 4-pixel hole.
        let mut backend = test_backend();
        let black = Rgba8::rgb(0, 0, 0);
        let square = |a: f32, b: f32| vec![(a, a), (b, a), (b, b), (a, b)];
        let mut hole = square(3.0, 7.0);
        hole.reverse();
        let list = DisplayList {
            items: vec![
                white_frame(10.0, 10.0),
                DisplayItem::Path {
                    contours: vec![square(0.0, 10.0), hole],
                    color: black,
                },
            ],
        };
        let buf = backend.rasterize(&list, 10, 10);
        assert_eq!(px(buf, 10, 1, 1), BLACK);
        assert_eq!(px(buf, 10, 5, 5), WHITE, "the hole");
        assert_eq!(px(buf, 10, 8, 5), BLACK);
        // The same way round, the inner contour does not cut it.
        let list = DisplayList {
            items: vec![
                white_frame(10.0, 10.0),
                DisplayItem::Path {
                    contours: vec![square(0.0, 10.0), square(3.0, 7.0)],
                    color: black,
                },
            ],
        };
        let buf = backend.rasterize(&list, 10, 10);
        assert_eq!(px(buf, 10, 5, 5), BLACK);
    }

    #[test]
    fn polygons_are_anti_aliased_where_quads_are_not() {
        // The same triangle, half of a 10 by 10 square along its
        // diagonal, as a quad and as a polygon: the quad's pixels are
        // all black or white, each by its centre; the polygon's along
        // the diagonal are the two blended by the exact area covered,
        // half, and its whole-pixel edges stay exact.
        let mut backend = test_backend();
        let black = Rgba8::rgb(0, 0, 0);
        let triangle = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)];
        let list = DisplayList {
            items: vec![
                white_frame(10.0, 10.0),
                DisplayItem::Quad {
                    points: [triangle[0], triangle[1], triangle[2], triangle[2]],
                    color: black,
                },
            ],
        };
        let buf = backend.rasterize(&list, 10, 10);
        for y in 0..10 {
            for x in 0..10 {
                let p = px(buf, 10, x, y);
                assert!(p == BLACK || p == WHITE, "({x}, {y}): {p:?}");
            }
        }
        let list = DisplayList {
            items: vec![
                white_frame(10.0, 10.0),
                DisplayItem::Polygon {
                    points: triangle.to_vec(),
                    color: black,
                },
            ],
        };
        let buf = backend.rasterize(&list, 10, 10);
        assert_eq!(px(buf, 10, 8, 2), BLACK, "well inside");
        assert_eq!(px(buf, 10, 2, 8), WHITE, "well outside");
        assert_eq!(
            px(buf, 10, 9, 0),
            BLACK,
            "the edge on whole pixels is exact"
        );
        for (x, y) in [(5, 5), (2, 2), (8, 8)] {
            assert_eq!(
                px(buf, 10, x, y),
                [128, 128, 128, 0xff],
                "({x}, {y}) half covered"
            );
        }
        // A pixel the edge crosses off its diagonal takes its exact
        // share: along the edge of the triangle (0, 0), (10, 0),
        // (10, 5), a slope of one half, the pixels alternate a quarter
        // and three quarters covered.
        let list = DisplayList {
            items: vec![
                white_frame(10.0, 10.0),
                DisplayItem::Polygon {
                    points: vec![(0.0, 0.0), (10.0, 0.0), (10.0, 5.0)],
                    color: black,
                },
            ],
        };
        let buf = backend.rasterize(&list, 10, 10);
        for (x, y, value) in [(0, 0, 191), (1, 0, 64), (2, 1, 191), (3, 1, 64), (2, 0, 0)] {
            assert_eq!(px(buf, 10, x, y), [value, value, value, 0xff], "({x}, {y})");
        }
    }

    #[test]
    fn quads_tile_without_seams_and_respect_the_clip() {
        // Two triangles (as degenerate quads) that share the diagonal of
        // a 10 by 10 square: every pixel is black, no seam along it.
        let mut backend = test_backend();
        let black = Rgba8::rgb(0, 0, 0);
        let list = DisplayList {
            items: vec![
                white_frame(10.0, 10.0),
                DisplayItem::Quad {
                    points: [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (10.0, 10.0)],
                    color: black,
                },
                DisplayItem::Quad {
                    points: [(0.0, 0.0), (10.0, 10.0), (0.0, 10.0), (0.0, 10.0)],
                    color: black,
                },
            ],
        };
        let buf = backend.rasterize(&list, 10, 10);
        for y in 0..10 {
            for x in 0..10 {
                assert_eq!(px(buf, 10, x, y), BLACK, "({x}, {y})");
            }
        }
        // Clipped to the middle, a quad covering everything paints only
        // there, and the polygon clipper keeps the corners right.
        let list = DisplayList {
            items: vec![
                white_frame(10.0, 10.0),
                DisplayItem::PushClip {
                    x: 3.0,
                    y: 3.0,
                    w: 4.0,
                    h: 4.0,
                },
                DisplayItem::Quad {
                    points: [(-5.0, -5.0), (15.0, -5.0), (15.0, 15.0), (-5.0, 15.0)],
                    color: black,
                },
                DisplayItem::PopClip,
            ],
        };
        let buf = backend.rasterize(&list, 10, 10);
        for y in 0..10 {
            for x in 0..10 {
                let inside = (3..7).contains(&x) && (3..7).contains(&y);
                assert_eq!(
                    px(buf, 10, x, y),
                    if inside { BLACK } else { WHITE },
                    "({x}, {y})"
                );
            }
        }
        let clipped = clip_polygon(
            &[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)],
            Clip::new(2.0, 2.0, 5.0, 5.0),
        );
        let mut corners = clipped.clone();
        corners.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
        assert_eq!(
            corners,
            vec![(2.0, 2.0), (2.0, 7.0), (7.0, 2.0), (7.0, 7.0)]
        );
        assert!(
            clip_polygon(
                &[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)],
                Clip::new(5.0, 5.0, 1.0, 1.0)
            )
            .len()
                < 3
        );
    }

    /// A small deterministic generator: xorshift64, so that a failing
    /// case names the seed that replays it.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }

        /// A coordinate from `lo` to `hi`: mostly anywhere between,
        /// sometimes a whole pixel or a hair off one, where rounding
        /// decides.
        fn coord(&mut self, lo: f32, hi: f32) -> f32 {
            let v = lo + (self.next() % 65536) as f32 / 65536.0 * (hi - lo);
            match self.below(6) {
                0 => v.round(),
                1 => v.round() + 1.0 / 4096.0,
                2 => v.round() - 1.0 / 4096.0,
                _ => v,
            }
        }

        fn color(&mut self) -> Rgba8 {
            let a = [255, 255, 200, 128, 30][self.below(5)];
            Rgba8 {
                r: self.next() as u8,
                g: self.next() as u8,
                b: self.next() as u8,
                a,
            }
        }
    }

    /// A key for a group in a test: every group the same one.
    fn group_key() -> GroupKey {
        let document = dom::Document::from_node(&dom::Node::document(Vec::new()));
        GroupKey::Box((document.root(), None))
    }

    /// A key no other group in any test has.
    fn fresh_key() -> GroupKey {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        GroupKey::Document(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }

    /// A random item for a `w` by `h` frame, of every kind, reaching
    /// past the frame's edges now and then: the groups (M19) translate,
    /// scale, rotate or fade, and nest or go unmatched as the clips do.
    fn random_item(rng: &mut Rng, w: f32, h: f32) -> DisplayItem {
        let (x, y) = (rng.coord(-8.0, w), rng.coord(-8.0, h));
        match rng.below(13) {
            10 => {
                let (dx, dy) = (rng.coord(-20.0, 20.0), rng.coord(-20.0, 20.0));
                let (matrix, opacity) = match rng.below(5) {
                    0 => (Matrix::translate(dx, dy, 0.0), 1.0),
                    1 => (
                        Matrix::translate(dx, dy, 0.0).then(&Matrix::scale(
                            rng.coord(0.5, 2.5),
                            rng.coord(0.5, 2.5),
                            1.0,
                        )),
                        1.0,
                    ),
                    2 => (
                        Matrix::translate(x, y, 0.0)
                            .then(&Matrix::rotate_z(rng.coord(-180.0, 180.0)))
                            .then(&Matrix::translate(-x, -y, 0.0)),
                        1.0,
                    ),
                    3 => (Matrix::translate(dx, dy, 0.0), rng.coord(0.2, 0.95)),
                    _ => (
                        Matrix::translate(x, y, 0.0)
                            .then(&Matrix::rotate_z(rng.coord(-180.0, 180.0)))
                            .then(&Matrix::scale(rng.coord(0.5, 2.0), 1.0, 1.0))
                            .then(&Matrix::translate(-x, -y, 0.0)),
                        rng.coord(0.2, 0.95),
                    ),
                };
                // A layer now and then (M19), of every reason, under a
                // key the test's lists share, so that one list's layer
                // serves the next.
                let layer = [
                    None,
                    None,
                    Some(LayerReason::Transformed),
                    Some(LayerReason::WillChange),
                    Some(LayerReason::Scrolled),
                ][rng.below(5)];
                DisplayItem::PushGroup {
                    matrix,
                    opacity,
                    key: GroupKey::Document(rng.below(6) as u32),
                    layer,
                    mask: None,
                    filters: None,
                }
            }
            11..=12 => DisplayItem::PopGroup,
            0..=1 => DisplayItem::Rect {
                x,
                y,
                w: rng.coord(0.0, w / 3.0),
                h: rng.coord(0.0, h / 3.0),
                color: rng.color(),
            },
            2 => DisplayItem::Border {
                x,
                y,
                w: rng.coord(0.0, w / 3.0),
                h: rng.coord(0.0, h / 3.0),
                widths: [
                    rng.coord(0.0, 6.0),
                    rng.coord(0.0, 6.0),
                    rng.coord(0.0, 6.0),
                    rng.coord(0.0, 6.0),
                ],
                color: rng.color(),
            },
            3 => DisplayItem::Text {
                text: ["Ag", "hello", "M", "x y z", "\u{5d0}\u{5d1}"][rng.below(5)].to_string(),
                x,
                y: rng.coord(4.0, h + 8.0),
                size: [8.0, 12.5, 16.0, 23.0][rng.below(4)],
                color: rng.color(),
                font: Default::default(),
            },
            // A run's shadow (D56), its blur reaching past its ink.
            4 => DisplayItem::TextShadow {
                text: ["Ag", "hello", "M", "x y z"][rng.below(4)].to_string(),
                x,
                y: rng.coord(4.0, h + 8.0),
                size: [8.0, 12.5, 16.0, 23.0][rng.below(4)],
                font: Default::default(),
                sigma: [0.0, 1.0, 3.5][rng.below(3)],
                color: rng.color(),
            },
            5 => {
                let (dx, dy) = (rng.coord(1.0, 20.0), rng.coord(1.0, 12.0));
                let skew = rng.coord(-6.0, 6.0);
                DisplayItem::Quad {
                    points: [
                        (x, y),
                        (x + dx, y),
                        (x + dx + skew, y + dy),
                        (x + skew, y + dy),
                    ],
                    color: rng.color(),
                }
            }
            6 => {
                let points = (0..3 + rng.below(3))
                    .map(|k| {
                        let angle = k as f32 * 1.3;
                        let r = rng.coord(2.0, 14.0);
                        (x + r * angle.cos(), y + r * angle.sin())
                    })
                    .collect();
                DisplayItem::Polygon {
                    points,
                    color: rng.color(),
                }
            }
            7..=8 => DisplayItem::PushClip {
                x,
                y,
                w: rng.coord(0.0, w),
                h: rng.coord(0.0, h),
            },
            // An image (M23.2) now and then, turned or not, its pixels
            // there or still coming.
            _ if rng.below(2) == 0 => {
                let mut picture = picture(
                    rng.below(3) as u64,
                    3,
                    2,
                    &[RED, GREEN, BLUE, WHITE, BLACK, [0x40, 0x20, 0x10, 0x80]],
                );
                picture.orientation = [
                    Orientation::Normal,
                    Orientation::Rotate90,
                    Orientation::FlipHorizontal,
                ][rng.below(3)];
                if rng.below(5) == 0 {
                    picture.pixels = None;
                }
                if rng.below(2) == 0 {
                    DisplayItem::Image {
                        x,
                        y,
                        w: rng.coord(0.0, w / 2.0),
                        h: rng.coord(0.0, h / 2.0),
                        image: picture,
                        sharp: rng.below(2) == 0,
                    }
                } else {
                    DisplayItem::Pattern {
                        x,
                        y,
                        w: rng.coord(0.0, w / 2.0),
                        h: rng.coord(0.0, h / 2.0),
                        tile: [
                            x + rng.coord(-6.0, 6.0),
                            y + rng.coord(-6.0, 6.0),
                            rng.coord(1.0, 9.0),
                            rng.coord(1.0, 9.0),
                        ],
                        gap: [
                            [0.0, rng.coord(0.0, 3.0)][rng.below(2)],
                            [0.0, rng.coord(0.0, 3.0)][rng.below(2)],
                        ],
                        repeat: [rng.below(3) > 0, rng.below(3) > 0],
                        image: picture,
                        sharp: rng.below(2) == 0,
                    }
                }
            }
            _ => DisplayItem::PopClip,
        }
    }

    /// `n` random items over a background: a white frame, nothing, or
    /// a translucent rectangle over part of it, so that what a raster
    /// starts from shows.
    fn random_list(rng: &mut Rng, n: usize, w: u32, h: u32) -> DisplayList {
        let background = match rng.below(4) {
            0 | 1 => white_frame(w as f32, h as f32),
            2 => DisplayItem::PopClip,
            _ => DisplayItem::Rect {
                x: rng.coord(0.0, w as f32 / 2.0),
                y: rng.coord(0.0, h as f32 / 2.0),
                w: w as f32 / 2.0,
                h: h as f32 / 2.0,
                color: Rgba8 {
                    r: 90,
                    g: 200,
                    b: 20,
                    a: 128,
                },
            },
        };
        let mut items = vec![background];
        items.extend((0..n).map(|_| random_item(rng, w as f32, h as f32)));
        // Now and then the last items filtered (gap batch E, D52): a
        // drop shadow moved either way, past the frame's edge too, or a
        // colour matrix; blurs are another test's, a blur's sums being
        // exact only to a level wherever its scratch starts.
        if rng.below(3) == 0 {
            use paint::filter::FilterOp;
            let from = 1 + rng.below(items.len());
            let op = if rng.below(3) == 0 {
                paint::filter::filter_ops(&[style::computed::Filter::Invert(1.0)], |_| {
                    Rgba8::rgb(0, 0, 0)
                })[0]
                    .clone()
            } else {
                FilterOp::DropShadow {
                    x: rng.coord(-(w as f32), w as f32).round(),
                    y: rng.coord(-(h as f32), h as f32).round(),
                    sigma: 0.0,
                    color: rng.color(),
                }
            };
            items.insert(
                from,
                DisplayItem::PushGroup {
                    matrix: Matrix::IDENTITY,
                    opacity: 1.0,
                    key: fresh_key(),
                    layer: None,
                    mask: None,
                    filters: Some(vec![op].into()),
                },
            );
            items.push(DisplayItem::PopGroup);
        }
        DisplayList { items }
    }

    #[test]
    fn redrawing_a_rectangle_gives_a_whole_rasters_pixels_there_and_touches_nothing_else() {
        // Whatever the frame held, drawing a list again inside a
        // rectangle of whole pixels leaves there what a whole raster of
        // the list has, byte for byte, and every pixel outside as it
        // was (M13.3): what each damaged rectangle relies on, for every
        // kind of item across its edge or inside it.
        let (w, h) = (96u32, 64u32);
        let mut backend = test_backend();
        for seed in 1..=1500u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
            let n = 1 + rng.below(12);
            let list = random_list(&mut rng, n, w, h);
            let n = rng.below(8);
            let before = random_list(&mut rng, n, w, h);
            let x0 = rng.below(w as usize) as u32;
            let y0 = rng.below(h as usize) as u32;
            let rect = PixelRect {
                x0,
                y0,
                x1: x0 + 1 + rng.below((w - x0) as usize) as u32,
                y1: y0 + 1 + rng.below((h - y0) as usize) as u32,
            };
            // The layers are brought to `list` again after the raster
            // of `before`, as a raster of `list` would bring them, so
            // that the redraw composites them as the whole raster did:
            // a group held as a layer and one drawn otherwise differ
            // where the layer is resampled; and a layer drawn again
            // where its items changed must come out as one drawn anew.
            backend.forget_frame();
            let whole = backend.rasterize(&list, w, h).to_vec();
            backend.forget_last_frame();
            let old = backend.rasterize(&before, w, h).to_vec();
            let mut pixmap = tiny_skia::Pixmap::new(w, h).expect("a frame");
            pixmap.data_mut().copy_from_slice(&old);
            backend.frame += 1;
            backend.doubled = doubled_keys(&list.items);
            let base = State::new(w, h);
            let frame = backend.frame;
            backend.layers.mark(&list.items, &base, frame);
            let (mut seen, mut extra) = (HashSet::new(), Vec::new());
            backend.update_layers(&list.items, &base, &base, &mut seen, &mut extra);
            backend.redraw(&mut pixmap, &list.items, &[rect], None);
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let inside = (rect.x0 as usize..rect.x1 as usize).contains(&x)
                        && (rect.y0 as usize..rect.y1 as usize).contains(&y);
                    let expect = if inside { &whole } else { &old };
                    assert_eq!(
                        px(pixmap.data(), w as usize, x, y),
                        px(expect, w as usize, x, y),
                        "seed {seed}: ({x}, {y}), {} {rect:?}, list {:?}",
                        if inside { "inside" } else { "outside" },
                        list.items
                    );
                }
            }
        }
    }

    /// How many seeds a random test of the damage runs: 300, or as many
    /// as MIREL_RENDER_SEEDS says (a long run's, by hand).
    fn seeds() -> u64 {
        std::env::var("MIREL_RENDER_SEEDS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(300)
    }

    /// Whether the random tests of the damage classify what differs
    /// rather than stop at it (MIREL_RENDER_CLASSIFY, a long run's, by
    /// hand): a frame a level apart at most counts as a resampling's
    /// last bit (G259), anything more fails.
    fn classify() -> bool {
        std::env::var_os("MIREL_RENDER_CLASSIFY").is_some()
    }

    /// How many pixels of two rasters differ.
    fn pixels_apart(a: &[u8], b: &[u8]) -> usize {
        a.chunks(4).zip(b.chunks(4)).filter(|(x, y)| x != y).count()
    }

    /// The most two rasters' channels differ by.
    fn most_apart(a: &[u8], b: &[u8]) -> i32 {
        a.iter()
            .zip(b)
            .map(|(x, y)| (i32::from(*x) - i32::from(*y)).abs())
            .max()
            .unwrap_or(0)
    }

    /// A frame drawn from `before`'s, then `after`'s, by one backend, and
    /// a whole raster of `after` by another.
    fn after_and_whole(
        before: &[DisplayItem],
        after: &[DisplayItem],
        w: u32,
        h: u32,
    ) -> (Vec<u8>, Vec<u8>) {
        let mut retained = test_backend();
        retained.rasterize(
            &DisplayList {
                items: before.to_vec(),
            },
            w,
            h,
        );
        let drawn = retained
            .rasterize(
                &DisplayList {
                    items: after.to_vec(),
                },
                w,
                h,
            )
            .to_vec();
        let mut whole = test_backend();
        (
            drawn,
            whole
                .rasterize(
                    &DisplayList {
                        items: after.to_vec(),
                    },
                    w,
                    h,
                )
                .to_vec(),
        )
    }

    #[test]
    fn a_filters_reach_under_any_matrix_holds_what_it_draws() {
        // 2026-12-09: a drop shadow of (-24, 45) in a group turned 25
        // degrees landed 51 pixels from its item, past a damage grown by
        // the shadow's reach along the group's own axes, 45. Under
        // turned, skewed and scaled matrices, shadows offset any way,
        // blurs and both chained: every pixel an item put in changes,
        // its shadow's too, lies in the damage of putting it in.
        let (w, h) = (160u32, 120u32);
        let mut changed = 0;
        for seed in 1..=400u64 {
            let mut rng = Rng(seed.wrapping_mul(0xd1b5_4a32_d192_ed03));
            let (a, b) = (rng.coord(-1.6, 1.6), rng.coord(-1.6, 1.6));
            let (c, d) = (rng.coord(-1.6, 1.6), rng.coord(-1.6, 1.6));
            if (a * d - b * c).abs() < 0.2 {
                continue;
            }
            let (cx, cy) = (rng.coord(30.0, 130.0), rng.coord(20.0, 100.0));
            let mut m = [0.0f32; 16];
            m[0] = a;
            m[1] = b;
            m[4] = c;
            m[5] = d;
            m[10] = 1.0;
            m[12] = cx;
            m[13] = cy;
            m[15] = 1.0;
            use paint::filter::FilterOp;
            let shadow = FilterOp::DropShadow {
                x: rng.coord(-40.0, 40.0).round(),
                y: rng.coord(-40.0, 40.0).round(),
                sigma: [0.0, 0.0, 1.5, 3.0][rng.below(4)],
                color: Rgba8 {
                    r: 20,
                    g: 40,
                    b: 200,
                    a: 255,
                },
            };
            let filters = match rng.below(3) {
                0 => vec![shadow],
                1 => vec![FilterOp::Blur(rng.coord(0.5, 3.0))],
                _ => vec![shadow, FilterOp::Blur(rng.coord(0.5, 2.0))],
            };
            let mut list = |with: bool| {
                let mut items = vec![
                    white_frame(w as f32, h as f32),
                    DisplayItem::PushGroup {
                        matrix: Matrix(m),
                        opacity: 1.0,
                        key: group_key(),
                        layer: None,
                        mask: None,
                        filters: None,
                    },
                    DisplayItem::PushGroup {
                        matrix: Matrix::IDENTITY,
                        opacity: 1.0,
                        key: group_key(),
                        layer: None,
                        mask: None,
                        filters: Some(filters.clone().into()),
                    },
                ];
                if with {
                    items.push(DisplayItem::Rect {
                        x: rng.coord(-20.0, 10.0),
                        y: rng.coord(-20.0, 10.0),
                        w: 12.0,
                        h: 9.0,
                        color: Rgba8 {
                            r: 200,
                            g: 30,
                            b: 30,
                            a: 255,
                        },
                    });
                }
                items.push(DisplayItem::PopGroup);
                items.push(DisplayItem::PopGroup);
                items
            };
            let (before, after) = (list(false), list(true));
            let (mut one, mut other) = (test_backend(), test_backend());
            let was = one
                .rasterize(
                    &DisplayList {
                        items: before.clone(),
                    },
                    w,
                    h,
                )
                .to_vec();
            let now = other
                .rasterize(
                    &DisplayList {
                        items: after.clone(),
                    },
                    w,
                    h,
                )
                .to_vec();
            let damage = damaged(&mut one.text, &before, &after, w, h, None);
            for y in 0..h {
                for x in 0..w {
                    let k = ((y * w + x) * 4) as usize;
                    if was[k..k + 4] != now[k..k + 4] {
                        changed += 1;
                        assert!(
                            damage
                                .iter()
                                .any(|r| (r.x0..r.x1).contains(&x) && (r.y0..r.y1).contains(&y)),
                            "seed {seed}: ({x}, {y}) changed outside the damage {damage:?} under {m:?} with {filters:?}"
                        );
                    }
                }
            }
        }
        assert!(changed > 10_000, "{changed} pixels changed in all");
    }

    #[test]
    fn a_shadow_in_a_turned_group_is_drawn_whatever_else_the_group_holds() {
        // 2026-12-09 (random edits, seed 149): a turned group, drawn in
        // its own coordinates, its scratch the reach of its items, which
        // did not count what a filter inside carries them to: the drop
        // shadow of a text's shadow, 33 pixels from it, was cut at the
        // scratch's edge, unless an item far off (a quad, off the frame)
        // stretched the reach past it. Taking that quad out drew the
        // shadow anew where no damage was.
        let (w, h) = (160u32, 120u32);
        let turned = |m: [f32; 16]| DisplayItem::PushGroup {
            matrix: Matrix(m),
            opacity: 1.0,
            key: group_key(),
            layer: None,
            mask: None,
            filters: None,
        };
        let mut after = vec![
            turned([
                0.8482219, 0.529641, 0.0, 0.0, -0.529641, 0.8482219, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0,
                50.582535, -43.964653, 0.0, 1.0,
            ]),
            DisplayItem::PushGroup {
                matrix: Matrix::IDENTITY,
                opacity: 1.0,
                key: group_key(),
                layer: None,
                mask: None,
                filters: Some(
                    vec![paint::filter::FilterOp::DropShadow {
                        x: -33.0,
                        y: 0.0,
                        sigma: 0.0,
                        color: Rgba8 {
                            r: 79,
                            g: 229,
                            b: 134,
                            a: 30,
                        },
                    }]
                    .into(),
                ),
            },
            DisplayItem::TextShadow {
                text: "Ag".into(),
                x: 111.0,
                y: 88.69562,
                size: 8.0,
                font: Default::default(),
                sigma: 1.0,
                color: Rgba8 {
                    r: 141,
                    g: 60,
                    b: 218,
                    a: 200,
                },
            },
            turned([
                -0.23124467,
                0.9728956,
                0.0,
                0.0,
                -0.9728956,
                -0.23124467,
                0.0,
                0.0,
                0.0,
                0.0,
                1.0,
                0.0,
                38.914803,
                19.251083,
                0.0,
                1.0,
            ]),
        ];
        let mut before = after.clone();
        before.push(DisplayItem::Quad {
            points: [(108.0, 24.0), (122.0, 24.0), (122.0, 33.3), (108.0, 33.3)],
            color: Rgba8 {
                r: 230,
                g: 155,
                b: 174,
                a: 255,
            },
        });
        after.push(DisplayItem::PopGroup);
        before.push(DisplayItem::PopGroup);
        let (mut one, mut other) = (test_backend(), test_backend());
        let shown = one
            .rasterize(
                &DisplayList {
                    items: before.clone(),
                },
                w,
                h,
            )
            .to_vec();
        assert!(
            shown
                == other.rasterize(
                    &DisplayList {
                        items: after.clone()
                    },
                    w,
                    h
                ),
            "the quad, off the frame, changed the pixels"
        );
        let (drawn, whole) = after_and_whole(&before, &after, w, h);
        assert!(
            drawn == whole,
            "the frame drawn from the last is not a whole raster's"
        );
    }

    #[test]
    fn a_path_across_a_redraws_edge_in_a_filtered_group_is_drawn_as_whole() {
        // 2026-12-09 (random edits, seed 166): a rectangle moved in an
        // inverted group, the damage across a translucent quad drawn
        // after it; the group's scratch was cut to the damage, whose
        // edge cut the quad, which tiny-skia then anti-aliased as no
        // whole raster does: two pixels a whole alpha off.
        let (w, h) = (160u32, 120u32);
        let invert = paint::filter::filter_ops(&[style::computed::Filter::Invert(1.0)], |_| {
            Rgba8::rgb(0, 0, 0)
        });
        let list = |y: f32| {
            vec![
                DisplayItem::PushGroup {
                    matrix: Matrix::IDENTITY,
                    opacity: 1.0,
                    key: group_key(),
                    layer: None,
                    mask: None,
                    filters: Some(invert.clone().into()),
                },
                DisplayItem::Rect {
                    x: 73.0,
                    y,
                    w: 41.999756,
                    h: 9.830811,
                    color: Rgba8 {
                        r: 39,
                        g: 195,
                        b: 22,
                        a: 128,
                    },
                },
                DisplayItem::Quad {
                    points: [
                        (82.000244, 39.999756),
                        (88.00049, 39.999756),
                        (93.00049, 48.99951),
                        (87.000244, 48.99951),
                    ],
                    color: Rgba8 {
                        r: 185,
                        g: 64,
                        b: 194,
                        a: 30,
                    },
                },
                DisplayItem::PopGroup,
            ]
        };
        let (drawn, whole) = after_and_whole(&list(34.658203), &list(27.128906), w, h);
        assert!(
            drawn == whole,
            "the frame drawn from the last is not a whole raster's"
        );
    }

    fn turned_group(
        m: [f32; 16],
        opacity: f32,
        key: u32,
        layer: Option<LayerReason>,
    ) -> DisplayItem {
        DisplayItem::PushGroup {
            matrix: Matrix(m),
            opacity,
            key: GroupKey::Document(key),
            layer,
            mask: None,
            filters: None,
        }
    }

    #[test]
    fn a_layer_made_where_a_doubled_key_was_drawn_through_damages_its_shadow_too() {
        // 2026-12-09 (random edits, seed 4289): two groups sharing a key
        // in a drop shadow's group; the second taken out, the first is a
        // layer now, laid at a fraction of a pixel where it was drawn
        // through. The damage of the change was its reach, not grown by
        // the shadow around it: the shadow's copy, 28 levels apart, was
        // left as it was.
        let (w, h) = (160u32, 120u32);
        let shadow = DisplayItem::PushGroup {
            matrix: Matrix::IDENTITY,
            opacity: 1.0,
            key: group_key(),
            layer: None,
            mask: None,
            filters: Some(
                vec![paint::filter::FilterOp::DropShadow {
                    x: 19.0,
                    y: -23.0,
                    sigma: 0.0,
                    color: Rgba8 {
                        r: 252,
                        g: 113,
                        b: 95,
                        a: 255,
                    },
                }]
                .into(),
            ),
        };
        let mut moved = [0.0f32; 16];
        moved[0] = 1.0;
        moved[5] = 1.0;
        moved[10] = 1.0;
        moved[12] = 11.702881;
        moved[13] = 15.0;
        moved[15] = 1.0;
        let mut scaled = moved;
        scaled[0] = 2.0;
        scaled[5] = 1.9997559;
        scaled[12] = 9.000244;
        scaled[13] = 5.4260254;
        let start = vec![
            shadow,
            turned_group(moved, 1.0, 4, Some(LayerReason::Transformed)),
            DisplayItem::Polygon {
                points: vec![
                    (21.369263, 37.0),
                    (10.490348, 45.96961),
                    (4.0754175, 39.361164),
                    (5.655408, 34.778446),
                    (9.162813, 34.807808),
                ],
                color: Rgba8 {
                    r: 73,
                    g: 185,
                    b: 64,
                    a: 255,
                },
            },
            DisplayItem::PopGroup,
        ];
        let mut before = start.clone();
        before.push(turned_group(scaled, 1.0, 4, Some(LayerReason::WillChange)));
        let mut after = start;
        after.push(DisplayItem::Quad {
            points: [
                (99.0, 14.000244),
                (108.000244, 14.000244),
                (113.0, 23.425308),
                (103.999756, 23.425308),
            ],
            color: Rgba8 {
                r: 90,
                g: 202,
                b: 83,
                a: 200,
            },
        });
        let (drawn, whole) = after_and_whole(&before, &after, w, h);
        assert!(
            drawn == whole,
            "the frame drawn from the last is not a whole raster's"
        );
    }

    #[test]
    fn an_item_short_of_a_clips_edge_in_the_clips_pixel_is_damage() {
        // 2026-12-09 (an item put in, seed 2808): a clip whose edge is a
        // third of the way into a pixel, a translucent rectangle ending a
        // sixth of the way into it: apart, so no damage, but both cover
        // the pixel in part, and drawing it multiplies the two, seven
        // levels through an inverted group.
        let (w, h) = (160u32, 120u32);
        let invert = paint::filter::filter_ops(&[style::computed::Filter::Invert(1.0)], |_| {
            Rgba8::rgb(0, 0, 0)
        });
        let before = vec![
            DisplayItem::PushClip {
                x: 149.43848,
                y: 9.999756,
                w: 92.214355,
                h: 5.000244,
            },
            DisplayItem::PushGroup {
                matrix: Matrix::IDENTITY,
                opacity: 1.0,
                key: group_key(),
                layer: None,
                mask: None,
                filters: Some(invert.into()),
            },
        ];
        let mut after = before.clone();
        after.push(DisplayItem::Rect {
            x: 144.0,
            y: 12.999756,
            w: 5.1576996,
            h: 3.9997559,
            color: Rgba8 {
                r: 221,
                g: 240,
                b: 65,
                a: 30,
            },
        });
        let (drawn, whole) = after_and_whole(&before, &after, w, h);
        assert!(
            drawn == whole,
            "the frame drawn from the last is not a whole raster's"
        );
    }

    #[test]
    #[should_panic(expected = "G259")]
    fn g259_a_turned_scratch_samples_where_its_items_reach() {
        // G259, expected to fail until it is fixed (then this test fails
        // the other way: take the marker off). Random edits' seed 602: a
        // translucent turned group draws in its own coordinates into a
        // scratch where its items reach; a rectangle off the frame taken
        // out moves it, and the turned groups inside sample their texels
        // a last bit elsewhere: a pixel a level apart, where no damage
        // is.
        let (w, h) = (160u32, 120u32);
        let start = vec![
            turned_group(
                [
                    0.5057732, 0.8626665, 0.0, 0.0, -0.8626665, 0.5057732, 0.0, 0.0, 0.0, 0.0, 1.0,
                    0.0, 42.075893, -69.542786, 0.0, 1.0,
                ],
                0.7514969,
                1,
                None,
            ),
            turned_group(
                [
                    -0.9975644,
                    -0.069752224,
                    0.0,
                    0.0,
                    0.069752224,
                    -0.9975644,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.99999994,
                    0.0,
                    125.81979,
                    5.174706,
                    0.0,
                    1.0,
                ],
                1.0,
                4,
                None,
            ),
            turned_group(
                [
                    -0.9861018,
                    0.16614228,
                    0.0,
                    0.0,
                    -0.16614228,
                    -0.9861018,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    1.0,
                    0.0,
                    123.066986,
                    29.705635,
                    0.0,
                    1.0,
                ],
                1.0,
                0,
                None,
            ),
            DisplayItem::Text {
                text: "hello".into(),
                x: 133.84998,
                y: 87.000244,
                size: 16.0,
                color: Rgba8 {
                    r: 84,
                    g: 192,
                    b: 131,
                    a: 255,
                },
                font: Default::default(),
            },
            DisplayItem::PopGroup,
        ];
        let mut before = start.clone();
        before.push(DisplayItem::Rect {
            x: 94.999756,
            y: 30.0,
            w: 26.0,
            h: 9.999756,
            color: Rgba8 {
                r: 119,
                g: 133,
                b: 116,
                a: 128,
            },
        });
        let (drawn, whole) = after_and_whole(&before, &start, w, h);
        assert!(
            drawn == whole,
            "G259: the frame drawn from the last is a level apart"
        );
    }

    #[test]
    #[should_panic(expected = "G259")]
    fn g259_a_pattern_in_a_layer_made_again_keeps_its_place() {
        // G259, expected to fail until it is fixed (then take the marker
        // off). An item put in, seed 2119: a rectangle put in a layer
        // inside a turned will-change layer grows the outer one's reach;
        // made again at another origin, the pattern in it comes out
        // elsewhere, 255 levels apart, far from the rectangle. Damaged
        // whole, so nothing goes stale; but a pattern jumps when nothing
        // about it changed.
        let (w, h) = (160u32, 120u32);
        let start = vec![
            turned_group(
                [
                    0.64278764,
                    0.76604444,
                    0.0,
                    0.0,
                    -0.76604444,
                    0.64278764,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    1.0,
                    0.0,
                    85.063934,
                    26.609344,
                    0.0,
                    1.0,
                ],
                1.0,
                2,
                Some(LayerReason::WillChange),
            ),
            DisplayItem::Pattern {
                x: 74.80542,
                y: 1.9997559,
                w: 65.0,
                h: 56.986084,
                tile: [80.805176, -3.0004883, 4.9556885, 1.2438965],
                gap: [0.0, 1.3586426],
                repeat: [false, true],
                image: picture(
                    2,
                    3,
                    2,
                    &[RED, GREEN, BLUE, WHITE, BLACK, [0x40, 0x20, 0x10, 0x80]],
                ),
                sharp: false,
            },
            turned_group(
                [
                    0.94552,
                    -0.32556412,
                    0.0,
                    0.0,
                    0.32556412,
                    0.94552,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    1.0,
                    0.0,
                    -34.968822,
                    11.031326,
                    0.0,
                    1.0,
                ],
                1.0,
                0,
                Some(LayerReason::Scrolled),
            ),
        ];
        let mut after = start.clone();
        let put = DisplayItem::Rect {
            x: 2.0,
            y: 76.000244,
            w: 13.000244,
            h: 18.39531,
            color: Rgba8 {
                r: 22,
                g: 208,
                b: 83,
                a: 255,
            },
        };
        after.push(put);
        let (mut one, mut other) = (test_backend(), test_backend());
        let was = one
            .rasterize(
                &DisplayList {
                    items: start.clone(),
                },
                w,
                h,
            )
            .to_vec();
        let now = other
            .rasterize(
                &DisplayList {
                    items: after.clone(),
                },
                w,
                h,
            )
            .to_vec();
        let lists = damaged(&mut one.text, &start, &after, w, h, None);
        let jumped = (0..h).any(|y| {
            (0..w).any(|x| {
                let k = ((y * w + x) * 4) as usize;
                was[k..k + 4] != now[k..k + 4]
                    && !lists
                        .iter()
                        .any(|r| (r.x0..r.x1).contains(&x) && (r.y0..r.y1).contains(&y))
            })
        });
        assert!(
            !jumped,
            "G259: the pattern moved outside what the rectangle reaches"
        );
    }

    #[test]
    fn a_redraw_in_a_blurred_group_draws_what_reaches_its_region_alone() {
        // 2026-12-10: a redraw of part of a frame drew every item of a
        // filtered group into its scratch, laid where the whole group's
        // lies, though only the region and what the filters read from
        // around it are read after (Proton's paint, 36% more a frame).
        // A translucent rectangle of a grid of 160 recoloured, in a
        // group blurred, shadowed or both, kept, scaled or turned: the
        // frame from the last is a whole raster's, and draws at most 64
        // of the grid, under a filter reaching a few pixels, or some
        // fewer than all of it, under a shadow reaching two columns
        // (whose region, grown by its reach every way, is most of the
        // grid). The shadow of (48, 0) falls from the rectangle
        // two to the left in the group's coordinates, and under the
        // quarter turn from the one two above in the raster's: a region
        // grown across alone, by the offset as the group has it, misses
        // it.
        use paint::filter::FilterOp;
        let (w, h) = (480u32, 400u32);
        let shadow = |x: f32, y: f32, sigma: f32| FilterOp::DropShadow {
            x,
            y,
            sigma,
            color: Rgba8::rgb(0, 0, 0),
        };
        let filters = [
            (vec![FilterOp::Blur(3.0)], 64),
            (vec![shadow(7.0, -5.0, 2.5)], 64),
            (vec![FilterOp::Blur(1.5), shadow(7.0, -5.0, 2.5)], 64),
            (vec![shadow(48.0, 0.0, 0.0)], 159),
            (vec![shadow(48.0, 0.0, 1.0), FilterOp::Blur(0.5)], 159),
        ];
        let turned = |degrees: f32| {
            Matrix::translate(240.0, 200.0, 0.0)
                .then(&Matrix::rotate_z(degrees))
                .then(&Matrix::translate(-240.0, -200.0, 0.0))
        };
        let matrices = [
            Matrix::IDENTITY,
            Matrix::scale(1.5, 1.25, 1.0),
            turned(20.0),
            turned(90.0),
        ];
        let rect = |i: usize, shade: u8| DisplayItem::Rect {
            x: 48.0 + (i % 16) as f32 * 24.0,
            y: 80.0 + (i / 16) as f32 * 24.0,
            w: 14.0,
            h: 14.0,
            color: Rgba8 {
                a: 160,
                ..Rgba8::rgb(shade, (40 + i * 5 % 200) as u8, (200 - i % 160) as u8)
            },
        };
        for (filters, most) in &filters {
            for matrix in matrices {
                let mut items = vec![DisplayItem::PushGroup {
                    matrix,
                    opacity: 1.0,
                    key: fresh_key(),
                    layer: None,
                    mask: None,
                    filters: Some(filters.clone().into()),
                }];
                items.extend((0..160).map(|i| rect(i, 30)));
                items.push(DisplayItem::PopGroup);
                let mut list = DisplayList { items };
                let mut retained = test_backend();
                retained.rasterize(&list, w, h);
                list.items[1 + 72] = rect(72, 250);
                DRAWN.with(|d| d.set(0));
                let pixels = retained.rasterize(&list, w, h).to_vec();
                let drawn = DRAWN.with(std::cell::Cell::get);
                let mut whole = test_backend();
                let want = whole.rasterize(&list, w, h).to_vec();
                assert!(
                    pixels == want,
                    "{filters:?} through {matrix:?}: {} pixels apart",
                    pixels_apart(&pixels, &want)
                );
                assert!(
                    drawn <= *most,
                    "{filters:?} through {matrix:?}: {drawn} of 160 drawn"
                );
            }
        }
    }

    #[test]
    fn a_group_at_no_opacity_draws_nothing_and_changes_no_pixel() {
        // 2026-12-10: Proton's group the viewport's size at opacity 0.
        // A frame with it over a grid, drawn whole and from the last
        // after a rectangle under it changes, is the frame without it,
        // and nothing of it is drawn.
        let (w, h) = (160u32, 120u32);
        let rect = |i: usize, shade: u8| DisplayItem::Rect {
            x: 8.0 + (i % 8) as f32 * 18.0,
            y: 8.0 + (i / 8) as f32 * 18.0,
            w: 12.0,
            h: 12.0,
            color: Rgba8::rgb(shade, 90, 160),
        };
        let grid = |shade: u8| -> Vec<DisplayItem> {
            (0..30)
                .map(|i| rect(i, if i == 12 { shade } else { 40 }))
                .collect()
        };
        let with = |shade: u8, matrix: Matrix| {
            let mut items = grid(shade);
            items.push(DisplayItem::PushGroup {
                matrix,
                opacity: 0.0,
                key: fresh_key(),
                layer: None,
                mask: None,
                filters: None,
            });
            items.push(DisplayItem::Rect {
                x: 0.0,
                y: 0.0,
                w: w as f32,
                h: h as f32,
                color: Rgba8::rgb(250, 10, 10),
            });
            items.push(DisplayItem::PopGroup);
            DisplayList { items }
        };
        for matrix in [Matrix::IDENTITY, Matrix::rotate_z(10.0)] {
            let mut retained = test_backend();
            let mut plain = test_backend();
            assert_eq!(
                retained.rasterize(&with(40, matrix), w, h).to_vec(),
                plain
                    .rasterize(&DisplayList { items: grid(40) }, w, h)
                    .to_vec()
            );
            DRAWN.with(|d| d.set(0));
            let pixels = retained.rasterize(&with(220, matrix), w, h).to_vec();
            assert_eq!(DRAWN.with(std::cell::Cell::get), 1, "{matrix:?}");
            plain.forget_frame();
            let want = plain
                .rasterize(&DisplayList { items: grid(220) }, w, h)
                .to_vec();
            assert!(pixels == want, "{matrix:?}");
        }
    }

    #[test]
    fn a_turned_group_that_cannot_land_in_a_redrawn_region_is_not_drawn() {
        // 2026-12-10, the Verge's turned and blurred image below the
        // fold: a frame from the last after a rectangle across the
        // frame from the group changes is a whole raster's, and draws
        // the frame's background and the rectangle alone.
        let (w, h) = (160u32, 120u32);
        let key = fresh_key();
        let list = |shade: u8| DisplayList {
            items: vec![
                white_frame(w as f32, h as f32),
                rect(4.0, 4.0, 10.0, 10.0, Rgba8::rgb(shade, 20, 20)),
                DisplayItem::PushGroup {
                    matrix: Matrix::translate(130.0, 95.0, 0.0)
                        .then(&Matrix::rotate_z(20.0))
                        .then(&Matrix::translate(-130.0, -95.0, 0.0)),
                    opacity: 1.0,
                    key,
                    layer: None,
                    mask: None,
                    filters: Some(vec![FilterOp::Blur(2.0)].into()),
                },
                rect(115.0, 87.0, 30.0, 16.0, Rgba8::rgb(20, 40, 220)),
                DisplayItem::PopGroup,
            ],
        };
        let mut retained = test_backend();
        retained.rasterize(&list(30), w, h);
        DRAWN.with(|d| d.set(0));
        let pixels = retained.rasterize(&list(220), w, h).to_vec();
        assert_eq!(DRAWN.with(std::cell::Cell::get), 2);
        let mut whole = test_backend();
        assert!(pixels == whole.rasterize(&list(220), w, h));
    }

    #[test]
    fn a_turned_groups_fringe_is_drawn_again_wherever_a_region_meets_it() {
        // 2026-12-10: a turned group is passed over only where its
        // footprint, a texel and a pixel more all round, meets no region
        // drawn again. A pixel under it changed at every half pixel
        // across its edge, from well outside to inside, each frame drawn
        // from the last: the bilinear fringe past its edge is the group's
        // too, and each frame is a whole raster's. A quarter turn keeps
        // the footprint's bounds tight on every side, where a third of
        // one leaves them wide of the group's sides.
        let (w, h) = (160u32, 120u32);
        let key = fresh_key();
        let list = |x: f32, shade: u8, angle: f32| DisplayList {
            items: vec![
                white_frame(w as f32, h as f32),
                rect(x, 55.0, 1.0, 1.0, Rgba8::rgb(shade, 200, 40)),
                DisplayItem::PushGroup {
                    matrix: Matrix::translate(80.0, 55.0, 0.0)
                        .then(&Matrix::rotate_z(angle))
                        .then(&Matrix::translate(-80.0, -55.0, 0.0)),
                    opacity: 1.0,
                    key,
                    layer: None,
                    mask: None,
                    filters: None,
                },
                rect(60.0, 40.0, 40.0, 30.0, Rgba8::rgb(20, 40, 220)),
                DisplayItem::PopGroup,
            ],
        };
        let mut retained = test_backend();
        let mut whole = test_backend();
        for angle in [30.0, 90.0] {
            for step in 0..80 {
                let x = 30.0 + step as f32 * 0.5;
                retained.rasterize(&list(x, 0, angle), w, h);
                let pixels = retained.rasterize(&list(x, 250, angle), w, h).to_vec();
                whole.forget_frame();
                assert!(
                    pixels == whole.rasterize(&list(x, 250, angle), w, h),
                    "{angle} degrees, x {x}"
                );
            }
        }
    }

    #[test]
    fn a_blurs_boxes_read_no_further_than_its_reach() {
        // What the cull of a scratch grows its region by, a filter's
        // reach, holds every value a blur's boxes read.
        for tenth in 0..=4000 {
            let sigma = tenth as f32 / 10.0;
            assert!(
                shadow::reads(sigma) as f32 <= shadow::reach(sigma),
                "sigma {sigma}: reads {} past a reach of {}",
                shadow::reads(sigma),
                shadow::reach(sigma)
            );
        }
    }

    /// A group of one of the kinds a damage is hardest across, chosen
    /// rather than met by chance: turned, through a scratch or as a
    /// layer; filtered by a drop shadow, an inversion or a colour
    /// matrix; masked by a rounded rectangle.
    fn hard_group(rng: &mut Rng, w: f32, h: f32) -> DisplayItem {
        let (x, y) = (rng.coord(0.0, w), rng.coord(0.0, h));
        let angle = rng.coord(-180.0, 180.0);
        match rng.below(3) {
            0 => DisplayItem::PushGroup {
                matrix: Matrix::translate(x, y, 0.0)
                    .then(&Matrix::rotate_z(angle))
                    .then(&Matrix::translate(-x, -y, 0.0)),
                opacity: if rng.below(2) == 0 {
                    1.0
                } else {
                    rng.coord(0.3, 0.95)
                },
                key: GroupKey::Document(rng.below(4) as u32),
                layer: [
                    None,
                    Some(LayerReason::Transformed),
                    Some(LayerReason::WillChange),
                ][rng.below(3)],
                mask: None,
                filters: None,
            },
            1 => {
                use paint::filter::FilterOp;
                let op = match rng.below(3) {
                    0 => FilterOp::DropShadow {
                        x: rng.coord(-w / 2.0, w / 2.0).round(),
                        y: rng.coord(-h / 2.0, h / 2.0).round(),
                        sigma: 0.0,
                        color: rng.color(),
                    },
                    1 => paint::filter::filter_ops(&[style::computed::Filter::Invert(1.0)], |_| {
                        Rgba8::rgb(0, 0, 0)
                    })[0]
                        .clone(),
                    _ => paint::filter::filter_ops(
                        &[style::computed::Filter::Grayscale(1.0)],
                        |_| Rgba8::rgb(0, 0, 0),
                    )[0]
                    .clone(),
                };
                DisplayItem::PushGroup {
                    matrix: Matrix::IDENTITY,
                    opacity: 1.0,
                    key: fresh_key(),
                    layer: None,
                    mask: None,
                    filters: Some(vec![op].into()),
                }
            }
            _ => DisplayItem::PushGroup {
                matrix: Matrix::IDENTITY,
                opacity: 1.0,
                key: fresh_key(),
                layer: None,
                mask: Some(Box::new(RoundedRect {
                    rect: paint::Rect {
                        x: rng.coord(0.0, w / 2.0),
                        y: rng.coord(0.0, h / 2.0),
                        w: rng.coord(10.0, w),
                        h: rng.coord(10.0, h),
                    },
                    radii: [(rng.coord(0.0, 20.0), rng.coord(0.0, 20.0)); 4],
                })),
                filters: None,
            },
        }
    }

    #[test]
    fn a_frame_after_edits_in_filtered_turned_and_masked_groups_is_a_whole_raster() {
        // 2026-12-09: the edits of the test above, made inside groups
        // nested one to three deep of the kinds a damage is hardest
        // across, chosen rather than met by chance; each frame drawn
        // from the last and held to a whole raster of its list.
        let (w, h) = (160u32, 120u32);
        let mut retained = test_backend();
        let mut whole = test_backend();
        let (mut frames, mut level, mut other) = (0, Vec::new(), Vec::new());
        for seed in 1..=seeds() {
            let (mut rng, items, from, to) = hard_list(seed, w, h);
            let mut list = DisplayList { items };
            retained.forget_frame();
            retained.rasterize(&list, w, h);
            let mut inside = to;
            for step in 0..12 {
                // Mostly inside the groups, now and then anywhere.
                let at = if rng.below(4) > 0 && inside > from + 1 {
                    from + 1 + rng.below(inside - from - 1)
                } else {
                    1 + rng.below(list.items.len() - 1)
                };
                match rng.below(5) {
                    0 => list.items[at] = random_item(&mut rng, w as f32, h as f32),
                    1 => {
                        list.items
                            .insert(at, random_item(&mut rng, w as f32, h as f32));
                        inside += 1;
                    }
                    2 if list.items.len() > 2 => {
                        list.items.remove(at);
                        inside = inside.saturating_sub(1);
                    }
                    3 => {
                        if let DisplayItem::Rect { x, y, .. } = &mut list.items[at] {
                            *x += rng.coord(-8.0, 8.0);
                            *y += rng.coord(-8.0, 8.0);
                        } else {
                            list.items[at] = random_item(&mut rng, w as f32, h as f32);
                        }
                    }
                    _ => {
                        let item = list.items.remove(at);
                        let to = 1 + rng.below(list.items.len());
                        list.items.insert(to, item);
                    }
                }
                let pixels = retained.rasterize(&list, w, h).to_vec();
                whole.forget_frame();
                let want = whole.rasterize(&list, w, h).to_vec();
                frames += 1;
                if classify() && pixels != want {
                    let apart = most_apart(&pixels, &want);
                    let n = pixels_apart(&pixels, &want);
                    if apart <= 1 {
                        level.push((seed, step, apart, n));
                    } else {
                        other.push((seed, step, apart, n));
                    }
                    // Drawn whole again, the next frame from a right one.
                    retained.forget_frame();
                    retained.rasterize(&list, w, h);
                    continue;
                }
                assert!(
                    pixels == want,
                    "seed {seed}, step {step}: {:?} differs from a whole raster of {:?}",
                    retained.redrawn(),
                    list.items
                );
            }
        }
        if classify() {
            eprintln!(
                "CLASSIFY edits: {frames} frames; {} stale a level apart (seed, step, level, pixels) {level:?}; more {other:?}",
                level.len()
            );
            assert!(
                other.is_empty(),
                "frames more than a level apart: {other:?}"
            );
        }
    }

    /// A list of the structured random test's kind, for `seed`: random
    /// items around one to three hard groups nested, and where the
    /// groups' items begin and end.
    fn hard_list(seed: u64, w: u32, h: u32) -> (Rng, Vec<DisplayItem>, usize, usize) {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5bd1_e995);
        let mut items = vec![white_frame(w as f32, h as f32)];
        items.extend((0..rng.below(4)).map(|_| random_item(&mut rng, w as f32, h as f32)));
        let depth = 1 + rng.below(3);
        let from = items.len();
        for _ in 0..depth {
            items.push(hard_group(&mut rng, w as f32, h as f32));
            items.extend((0..1 + rng.below(4)).map(|_| random_item(&mut rng, w as f32, h as f32)));
        }
        let to = items.len();
        items.extend((0..depth).map(|_| DisplayItem::PopGroup));
        items.extend((0..rng.below(3)).map(|_| random_item(&mut rng, w as f32, h as f32)));
        (rng, items, from, to)
    }

    #[test]
    fn a_groups_scratch_lies_where_the_group_and_its_clip_put_it() {
        // 2026-12-09: a redraw of one region and of another place each
        // group's scratch alike, and draw the same pixels where the
        // regions meet, which are a whole raster's: where a scratch
        // lies is never the region's.
        let (w, h) = (160u32, 120u32);
        let mut backend = test_backend();
        let (mut regions, mut level, mut other) = (0, Vec::new(), Vec::new());
        for seed in 1..=seeds() {
            let (mut rng, items, _, _) = hard_list(seed, w, h);
            let list = DisplayList { items };
            backend.forget_frame();
            let whole = backend.rasterize(&list, w, h).to_vec();
            let region = |rng: &mut Rng| {
                let x0 = rng.below(w as usize) as u32;
                let y0 = rng.below(h as usize) as u32;
                PixelRect {
                    x0,
                    y0,
                    x1: x0 + 1 + rng.below((w - x0) as usize) as u32,
                    y1: y0 + 1 + rng.below((h - y0) as usize) as u32,
                }
            };
            let (a, b) = (region(&mut rng), region(&mut rng));
            let mut drawn = |rect: PixelRect| {
                let mut pixmap = tiny_skia::Pixmap::new(w, h).expect("a frame");
                pixmap.data_mut().copy_from_slice(&whole);
                SCRATCHES.with(|s| s.borrow_mut().clear());
                backend.redraw(&mut pixmap, &list.items, &[rect], None);
                let placed = SCRATCHES.with(|s| std::mem::take(&mut *s.borrow_mut()));
                (pixmap.data().to_vec(), placed)
            };
            let (pa, sa) = drawn(a);
            let (pb, sb) = drawn(b);
            for (name, at) in &sa {
                for (other, there) in &sb {
                    assert!(
                        name != other || at == there,
                        "seed {seed}: a group's scratch at {at:?} for {a:?}, {there:?} for {b:?}"
                    );
                }
            }
            if let Some(both) = a.intersect(b) {
                regions += 1;
                let (mut apart, mut n) = (0, 0);
                for y in both.y0..both.y1 {
                    for x in both.x0..both.x1 {
                        let k = ((y * w + x) * 4) as usize;
                        let off = most_apart(&pa[k..k + 4], &pb[k..k + 4])
                            .max(most_apart(&pa[k..k + 4], &whole[k..k + 4]));
                        if off > 0 {
                            n += 1;
                        }
                        apart = apart.max(off);
                    }
                }
                if classify() && apart > 0 {
                    if apart <= 1 {
                        level.push((seed, apart, n));
                    } else {
                        other.push((seed, apart, n));
                    }
                } else {
                    assert!(
                        apart == 0,
                        "seed {seed}: drawn apart in {a:?} and {b:?}, by {apart}"
                    );
                }
            }
        }
        if classify() {
            eprintln!(
                "CLASSIFY regions: {regions} pairs met; {} a level apart (seed, level, pixels) {level:?}; more {other:?}",
                level.len()
            );
            assert!(
                other.is_empty(),
                "regions more than a level apart: {other:?}"
            );
        }
    }

    #[test]
    fn an_item_put_in_a_group_changes_only_what_damage_says() {
        // 2026-12-09: a rectangle put in one of the hard groups, inside
        // the clip but mostly outside what the group's items reach (seed
        // 34's case): two whole rasters, before and after, differ only
        // inside the damage a frame drawn from the last redraws, its
        // lists' and its layers' (a layer made again at another size is
        // damage whole).
        let (w, h) = (160u32, 120u32);
        let (mut one, mut other, mut retained) = (test_backend(), test_backend(), test_backend());
        let (mut puts, mut remakes, mut level, mut worse) = (0, 0, Vec::new(), Vec::new());
        for seed in 1..=seeds() {
            let (mut rng, mut items, from, to) = hard_list(seed, w, h);
            let before = items.clone();
            let at = from + 1 + rng.below(to - from);
            let x = rng.coord(0.0, w as f32 - 8.0);
            let y = rng.coord(0.0, h as f32 - 8.0);
            let put = DisplayItem::Rect {
                x,
                y,
                w: rng.coord(1.0, 20.0),
                h: rng.coord(1.0, 20.0),
                color: rng.color(),
            };
            items.insert(at, put);
            one.forget_frame();
            other.forget_frame();
            let was = one
                .rasterize(
                    &DisplayList {
                        items: before.clone(),
                    },
                    w,
                    h,
                )
                .to_vec();
            let now = other
                .rasterize(
                    &DisplayList {
                        items: items.clone(),
                    },
                    w,
                    h,
                )
                .to_vec();
            retained.forget_frame();
            retained.rasterize(
                &DisplayList {
                    items: before.clone(),
                },
                w,
                h,
            );
            retained.rasterize(
                &DisplayList {
                    items: items.clone(),
                },
                w,
                h,
            );
            let Redrawn::Rects(damage) = retained.redrawn().clone() else {
                continue;
            };
            let lists = damaged(&mut one.text, &before, &items, w, h, None);
            let inside = |rects: &[PixelRect], x: u32, y: u32| {
                rects
                    .iter()
                    .any(|r| (r.x0..r.x1).contains(&x) && (r.y0..r.y1).contains(&y))
            };
            let (mut stale, mut stale_n, mut remade) = (0, 0, false);
            for y in 0..h {
                for x in 0..w {
                    let k = ((y * w + x) * 4) as usize;
                    if was[k..k + 4] != now[k..k + 4] {
                        if !inside(&damage, x, y) {
                            stale = stale.max(most_apart(&was[k..k + 4], &now[k..k + 4]));
                            stale_n += 1;
                        } else if !inside(&lists, x, y) {
                            remade = true;
                        }
                    }
                }
            }
            puts += 1;
            if remade {
                remakes += 1;
            }
            if classify() && stale > 0 {
                if stale <= 1 {
                    level.push((seed, stale, stale_n));
                } else {
                    worse.push((seed, stale, stale_n));
                }
            } else {
                assert!(
                    stale == 0,
                    "seed {seed}: changed outside the damage {damage:?} by {stale}, {:?} put in at {at} of {before:?}",
                    items[at]
                );
            }
        }
        if classify() {
            eprintln!(
                "CLASSIFY puts: {puts} put in; {remakes} whole-layer remakes at a moved origin; {} stale a level apart (seed, level, pixels) {level:?}; more {worse:?}",
                level.len()
            );
            assert!(
                worse.is_empty(),
                "stale pixels more than a level apart: {worse:?}"
            );
        }
    }

    #[test]
    fn a_frame_after_edits_is_a_whole_raster_and_mostly_redrawn_in_part() {
        // Random lists edited a step at a time — an item changed, put
        // in, taken out or moved, a clip among them — each frame drawn
        // from the last, and held to a whole raster of its list.
        let (w, h) = (160u32, 120u32);
        let mut retained = test_backend();
        let mut whole = test_backend();
        let (mut partial, mut none, mut whole_frames) = (0, 0, 0);
        for seed in 1..=300u64 {
            let mut rng = Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d));
            let n = 4 + rng.below(16);
            let mut list = random_list(&mut rng, n, w, h);
            retained.forget_frame();
            retained.rasterize(&list, w, h);
            for step in 0..12 {
                let at = 1 + rng.below(list.items.len());
                match rng.below(5) {
                    0 if at < list.items.len() => {
                        list.items[at] = random_item(&mut rng, w as f32, h as f32);
                    }
                    1 => list
                        .items
                        .insert(at, random_item(&mut rng, w as f32, h as f32)),
                    2 if at < list.items.len() => {
                        list.items.remove(at);
                    }
                    3 if at < list.items.len() => {
                        let item = list.items.remove(at);
                        let to = 1 + rng.below(list.items.len());
                        list.items.insert(to, item);
                    }
                    _ => {}
                }
                let pixels = retained.rasterize(&list, w, h);
                whole.forget_frame();
                assert!(
                    pixels == whole.rasterize(&list, w, h),
                    "seed {seed}, step {step}: {:?} differs from a whole raster of {:?}",
                    retained.redrawn(),
                    list.items
                );
                match retained.redrawn() {
                    Redrawn::Rects(rects) if rects.is_empty() => none += 1,
                    Redrawn::Rects(_) => partial += 1,
                    Redrawn::Whole => whole_frames += 1,
                }
            }
        }
        // Of the frames an edit changed, most were drawn in part.
        assert!(
            partial > 2 * whole_frames && none > 0,
            "{partial} frames drawn in part, {whole_frames} whole, {none} not drawn"
        );
    }

    #[test]
    fn a_frame_after_rectangles_resized_and_blocks_put_in_is_a_whole_raster() {
        // 2026-12-09: random lists whose rectangles are resized, their
        // colour kept, and into which blocks of items are put, each
        // frame drawn from the last and held to a whole raster of its
        // list: a rectangle resized is matched as one item, its damage
        // the strips where its edges moved.
        let (w, h) = (160u32, 120u32);
        let mut retained = test_backend();
        let mut whole = test_backend();
        let mut resized_frames = 0;
        for seed in 1..=300u64 {
            let mut rng = Rng(seed.wrapping_mul(0x6c62_272e_07bb_0142));
            let n = 4 + rng.below(16);
            // Random lists, the last items of a third of them in a
            // filtered group: inside one a resized rectangle is damaged
            // whole, the filter carrying its pixels elsewhere.
            let mut list = random_list(&mut rng, n, w, h);
            retained.forget_frame();
            retained.rasterize(&list, w, h);
            for step in 0..12 {
                let at = 1 + rng.below(list.items.len());
                let rects: Vec<usize> = (0..list.items.len())
                    .filter(|&i| matches!(list.items[i], DisplayItem::Rect { .. }))
                    .collect();
                if rng.below(3) > 0 && !rects.is_empty() {
                    let at = rects[rng.below(rects.len())];
                    if let DisplayItem::Rect {
                        x, y, w: rw, h: rh, ..
                    } = &mut list.items[at]
                    {
                        match rng.below(4) {
                            0 => *x += rng.coord(-8.0, 8.0),
                            1 => *y += rng.coord(-8.0, 8.0),
                            2 => *rw = (*rw + rng.coord(-8.0, 8.0)).max(0.0),
                            _ => *rh = (*rh + rng.coord(-8.0, 8.0)).max(0.0),
                        }
                    }
                    resized_frames += 1;
                } else {
                    for _ in 0..3 {
                        list.items
                            .insert(at, random_item(&mut rng, w as f32, h as f32));
                    }
                }
                let pixels = retained.rasterize(&list, w, h);
                whole.forget_frame();
                assert!(
                    pixels == whole.rasterize(&list, w, h),
                    "seed {seed}, step {step}: {:?} differs from a whole raster of {:?}",
                    retained.redrawn(),
                    list.items
                );
            }
        }
        assert!(
            resized_frames > 1000,
            "{resized_frames} frames after a resize"
        );
    }

    #[test]
    fn a_page_grown_by_content_added_below_redraws_only_what_shows_of_it() {
        // 2026-12-09, the Verge's page: its background rectangle, the
        // list's first item, grew as content was added below, and the
        // 700 items added put the lists past the edit limit, so every
        // item was taken as changed and the frame drawn whole. The
        // background resized is one item matched; what changes is the
        // strip it grew into, of which the frame shows a few rows.
        let (w, h) = (160u32, 120u32);
        let row = |i: u32, y: f32| {
            rect(
                4.0 + (i % 20) as f32 * 7.0,
                y,
                5.0,
                3.0,
                Rgba8::rgb(i as u8, (i >> 8) as u8, 7),
            )
        };
        let shown: Vec<DisplayItem> = (0..600)
            .map(|i| row(i, 4.0 + (i / 20) as f32 * 3.0))
            .collect();
        let background = |h: f32| rect(0.0, 0.0, 160.0, h, Rgba8::rgb(255, 255, 255));
        let mut before = vec![background(110.0)];
        before.extend(shown.iter().cloned());
        let mut after = vec![background(400.0)];
        after.extend(shown.iter().cloned());
        after.extend((600..1300).map(|i| row(i, 130.0 + (i / 20) as f32)));
        let (before, after) = (DisplayList { items: before }, DisplayList { items: after });
        let mut retained = test_backend();
        retained.rasterize(&before, w, h);
        let pixels = retained.rasterize(&after, w, h).to_vec();
        let mut whole = test_backend();
        assert!(
            pixels == whole.rasterize(&after, w, h),
            "the frame is a whole raster's"
        );
        let Redrawn::Rects(rects) = retained.redrawn() else {
            panic!("the frame drawn whole");
        };
        let area: u64 = rects.iter().map(|r| r.area()).sum();
        assert!(
            area <= w as u64 * 13,
            "more than the rows the background grew into: {rects:?}"
        );
    }

    #[test]
    fn a_page_past_the_edit_limit_redraws_what_changed_of_it_alone() {
        // 2026-12-10, the Verge's third frame: its background grew, the
        // block after it moved up out of sight, and 700 items were put
        // in below, past the edit limit, so that every item was taken
        // as changed and every tile drawn whole. The items each list has
        // once anchor the rest; the background is one item resized.
        let (w, h) = (160u32, 120u32);
        let row = |i: u32, y: f32| {
            rect(
                4.0 + (i % 20) as f32 * 7.0,
                y,
                5.0,
                3.0,
                Rgba8::rgb(i as u8, (i >> 8) as u8, 7),
            )
        };
        let shown: Vec<DisplayItem> = (0..600)
            .map(|i| row(i, 4.0 + (i / 20) as f32 * 3.0))
            .collect();
        let background = |h: f32| rect(0.0, 0.0, 160.0, h, Rgba8::rgb(255, 255, 255));
        let block = |y: f32| DisplayItem::PushClip {
            x: 4.0,
            y,
            w: 60.0,
            h: 20.0,
        };
        let mut before = vec![background(110.0), block(400.0)];
        before.push(rect(4.0, 0.0, 9.0, 9.0, Rgba8::rgb(1, 2, 3)));
        before.push(DisplayItem::PopClip);
        before.extend(shown.iter().cloned());
        let mut after = vec![background(400.0), block(300.0)];
        after.push(rect(4.0, 0.0, 9.0, 9.0, Rgba8::rgb(1, 2, 3)));
        after.push(DisplayItem::PopClip);
        after.extend(shown.iter().take(300).cloned());
        // One row shown recoloured: what the frame shows changed.
        after.push(row(300, 4.0 + 15.0 * 3.0));
        if let Some(DisplayItem::Rect { color, .. }) = after.last_mut() {
            *color = Rgba8::rgb(200, 0, 0);
        }
        after.extend(shown.iter().skip(301).cloned());
        after.extend((600..1300).map(|i| row(i, 130.0 + (i / 20) as f32)));
        let (before, after) = (DisplayList { items: before }, DisplayList { items: after });
        let mut retained = test_backend();
        retained.rasterize(&before, w, h);
        let pixels = retained.rasterize(&after, w, h).to_vec();
        let mut whole = test_backend();
        assert!(
            pixels == whole.rasterize(&after, w, h),
            "the frame is a whole raster's"
        );
        let Redrawn::Rects(rects) = retained.redrawn() else {
            panic!("the frame drawn whole");
        };
        let area: u64 = rects.iter().map(|r| r.area()).sum();
        assert!(
            area <= w as u64 * 16,
            "more than the rows the background grew into and the row recoloured: {rects:?}"
        );
    }

    #[test]
    fn a_frame_past_the_edit_limit_is_a_whole_raster() {
        // 2026-12-10: long random lists, the last of them in a
        // filtered group now and then, into which more items are put
        // than the edit limit, rectangles resized and items taken out
        // too: each frame drawn from the last is a whole raster's, the
        // anchored match standing in for Myers's.
        let (w, h) = (160u32, 120u32);
        let mut retained = test_backend();
        let mut whole = test_backend();
        for seed in 1..=24u64 {
            let mut rng = Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d));
            let n = 300 + rng.below(300);
            let mut list = random_list(&mut rng, n, w, h);
            retained.forget_frame();
            retained.rasterize(&list, w, h);
            for step in 0..3 {
                for _ in 0..MAX_DIFF_EDITS + 40 {
                    let at = 1 + rng.below(list.items.len());
                    list.items
                        .insert(at, random_item(&mut rng, w as f32, h as f32));
                }
                for _ in 0..40 {
                    let at = 1 + rng.below(list.items.len() - 1);
                    match &mut list.items[at] {
                        DisplayItem::Rect { w: rw, h: rh, .. } => {
                            *rw = (*rw + rng.coord(-8.0, 8.0)).max(0.0);
                            *rh = (*rh + rng.coord(-8.0, 8.0)).max(0.0);
                        }
                        DisplayItem::PushClip { .. }
                        | DisplayItem::PopClip
                        | DisplayItem::PushGroup { .. }
                        | DisplayItem::PopGroup => {}
                        _ => {
                            list.items.remove(at);
                        }
                    }
                }
                let pixels = retained.rasterize(&list, w, h);
                whole.forget_frame();
                assert!(
                    pixels == whole.rasterize(&list, w, h),
                    "seed {seed}, step {step}: {:?} differs from a whole raster",
                    retained.redrawn()
                );
            }
        }
    }

    #[test]
    fn an_image_still_coming_damages_nothing_until_its_pixels_come() {
        // 2026-12-10, the Verge's lead image put in before its pixels:
        // it draws nothing, so nothing is redrawn for it; once they
        // come, its area is.
        let (w, h) = (96u32, 64u32);
        let arrived = picture(1, 3, 2, &[RED, GREEN, BLUE, WHITE, BLACK, RED]);
        let mut coming = arrived.clone();
        coming.pixels = None;
        let with = |image: Option<ImageRef>| {
            let mut items = vec![
                white_frame(w as f32, h as f32),
                rect(2.0, 2.0, 4.0, 4.0, Rgba8::rgb(0, 0, 0)),
            ];
            items.extend(image.map(|image| DisplayItem::Image {
                x: 10.0,
                y: 8.0,
                w: 60.0,
                h: 40.0,
                image,
                sharp: false,
            }));
            DisplayList { items }
        };
        let mut retained = test_backend();
        let mut whole = test_backend();
        retained.rasterize(&with(None), w, h);
        for (image, most) in [(coming, 0), (arrived, 62 * 42)] {
            let list = with(Some(image));
            let pixels = retained.rasterize(&list, w, h).to_vec();
            whole.forget_frame();
            assert!(pixels == whole.rasterize(&list, w, h));
            let Redrawn::Rects(rects) = retained.redrawn() else {
                panic!("the frame drawn whole");
            };
            let area: u64 = rects.iter().map(|r| r.area()).sum();
            assert!(area <= most && area >= most / 2, "{rects:?}");
        }
    }

    #[test]
    fn many_small_changes_apart_are_redrawn_in_no_more_than_the_cap() {
        // 2026-12-10: merge() merges where rectangles touch before it
        // caps them; 40 changes apart, in a band of the frame, are
        // still at most [`MAX_DAMAGE_RECTS`] redrawn, and the frame is a
        // whole raster's.
        let (w, h) = (160u32, 120u32);
        let list = |shade: u8| {
            let mut items = vec![white_frame(w as f32, h as f32)];
            items.extend((0..40).map(|i| {
                rect(
                    2.0 + (i % 20) as f32 * 8.0,
                    2.0 + (i / 20) as f32 * 8.0,
                    3.0,
                    3.0,
                    Rgba8::rgb(shade, i as u8, 9),
                )
            }));
            DisplayList { items }
        };
        let mut retained = test_backend();
        retained.rasterize(&list(10), w, h);
        let pixels = retained.rasterize(&list(240), w, h).to_vec();
        let Redrawn::Rects(rects) = retained.redrawn() else {
            panic!("the frame drawn whole");
        };
        assert!(
            rects.len() <= MAX_DAMAGE_RECTS,
            "{} rectangles",
            rects.len()
        );
        let mut whole = test_backend();
        assert!(pixels == whole.rasterize(&list(240), w, h));
    }

    #[test]
    fn changes_close_together_are_redrawn_as_one_rectangle() {
        // 2026-12-11, Plex's rows of cards: ten small changes a pixel
        // or two apart, under twenty items across them all, are drawn
        // again in the one rectangle around them, each item once, not
        // once in each; and the frame is a whole raster's.
        let (w, h) = (160u32, 120u32);
        let list = |shade: u8| {
            let mut items = vec![white_frame(w as f32, h as f32)];
            items.extend((0..20).map(|i| {
                rect(
                    0.0,
                    40.0 + i as f32 * 0.25,
                    150.0,
                    2.0,
                    Rgba8::rgb(9, i as u8, 90),
                )
            }));
            items.extend((0..10).map(|i| {
                rect(
                    10.0 + i as f32 * 5.0,
                    41.0,
                    3.0,
                    3.0,
                    Rgba8::rgb(shade, i as u8, 9),
                )
            }));
            DisplayList { items }
        };
        let mut retained = test_backend();
        retained.rasterize(&list(10), w, h);
        DRAWN.with(|d| d.set(0));
        let pixels = retained.rasterize(&list(240), w, h).to_vec();
        let drawn = DRAWN.with(std::cell::Cell::get);
        assert!(drawn <= 31, "{drawn} draws for 31 items");
        let mut whole = test_backend();
        assert!(pixels == whole.rasterize(&list(240), w, h));
    }

    #[test]
    fn the_longest_rising_run_of_pairs_is_found() {
        assert_eq!(
            increasing(&[(0, 3), (1, 1), (2, 2), (3, 0), (4, 4)]),
            vec![(1, 1), (2, 2), (4, 4)]
        );
        assert_eq!(increasing(&[]), Vec::new());
        assert_eq!(increasing(&[(0, 5), (1, 4), (2, 3)]).len(), 1);
        let rising: Vec<(usize, usize)> = (0..50).map(|k| (k, k * 2)).collect();
        assert_eq!(increasing(&rising), rising);
    }

    #[test]
    fn a_rectangle_clipped_to_whole_pixels_draws_the_same_pixels_inside() {
        // What a damaged rectangle's redraw relies on for a rectangle
        // across its edge (M13.3): tiny-skia supersamples each pixel
        // from the edges within it, so an edge moved to a pixel
        // boundary changes no pixel inside it. Random rectangles,
        // opaque and translucent, their edges on, near and off whole
        // pixels, under clips of their own.
        let (w, h) = (48u32, 32u32);
        let mut backend = test_backend();
        for seed in 1..=20_000u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
            let item = DisplayItem::Rect {
                x: rng.coord(-6.0, 50.0),
                y: rng.coord(-6.0, 34.0),
                w: rng.coord(0.0, 30.0),
                h: rng.coord(0.0, 20.0),
                color: rng.color(),
            };
            let frame = Clip::new(0.0, 0.0, w as f32, h as f32);
            let clip = match rng.below(2) {
                0 => frame,
                _ => frame.intersect(Clip::new(
                    rng.coord(-2.0, 40.0),
                    rng.coord(-2.0, 30.0),
                    rng.coord(0.0, 48.0),
                    rng.coord(0.0, 32.0),
                )),
            };
            let x0 = rng.below(w as usize) as u32;
            let y0 = rng.below(h as usize) as u32;
            let rect = PixelRect {
                x0,
                y0,
                x1: x0 + 1 + rng.below((w - x0) as usize) as u32,
                y1: y0 + 1 + rng.below((h - y0) as usize) as u32,
            };
            let mut whole = tiny_skia::Pixmap::new(w, h).expect("a frame");
            whole.fill(tiny_skia::Color::from_rgba8(40, 90, 200, 255));
            let mut clipped = whole.clone();
            backend.draw(&mut whole, &item, clip, (1.0, 1.0, 0.0, 0.0));
            backend.draw(
                &mut clipped,
                &item,
                clip.intersect(rect.clip()),
                (1.0, 1.0, 0.0, 0.0),
            );
            for y in rect.y0 as usize..rect.y1 as usize {
                for x in rect.x0 as usize..rect.x1 as usize {
                    assert_eq!(
                        px(clipped.data(), w as usize, x, y),
                        px(whole.data(), w as usize, x, y),
                        "seed {seed}: ({x}, {y}) of {item:?} under {clip:?} in {rect:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_quad_across_a_rectangles_edge_is_drawn_whole_and_copied_back() {
        // Clipped to the rectangle, this quad's slanted edges would be
        // edges from new end points, which tiny-skia snaps to its grid
        // differently: a pixel inside comes out otherwise. Drawn whole
        // on a copy, of which the inside comes back, it is a whole
        // raster's.
        let (w, h) = (48, 32);
        let points = [
            (34.000244, 18.231445),
            (48.67418, 18.231445),
            (55.940536, 29.231201),
            (41.2666, 29.231201),
        ];
        let black = Rgba8::rgb(0, 0, 0);
        let rect = PixelRect {
            x0: 35,
            y0: 11,
            x1: 46,
            y1: 25,
        };
        let frame = Clip::new(0.0, 0.0, w as f32, h as f32);
        let mut whole = tiny_skia::Pixmap::new(w, h).expect("a frame");
        fill_polygon(&mut whole, &points, &black, frame);
        let mut clipped = tiny_skia::Pixmap::new(w, h).expect("a frame");
        fill_polygon(&mut clipped, &points, &black, frame.intersect(rect.clip()));
        assert_ne!(
            px(clipped.data(), w as usize, 35, 20),
            px(whole.data(), w as usize, 35, 20),
            "clipping the quad changes a pixel inside"
        );
        let list = DisplayList {
            items: vec![DisplayItem::Quad {
                points,
                color: black,
            }],
        };
        let mut backend = test_backend();
        let mut pixmap = tiny_skia::Pixmap::new(w, h).expect("a frame");
        backend.redraw(&mut pixmap, &list.items, &[rect], None);
        for y in 0..h as usize {
            for x in 0..w as usize {
                let inside = (35..46).contains(&x) && (11..25).contains(&y);
                let expect = if inside {
                    px(whole.data(), w as usize, x, y)
                } else {
                    [0, 0, 0, 0]
                };
                assert_eq!(px(pixmap.data(), w as usize, x, y), expect, "({x}, {y})");
            }
        }
    }

    #[test]
    fn the_same_list_redraws_nothing_and_a_new_size_redraws_everything() {
        let mut backend = test_backend();
        let list = DisplayList {
            items: vec![
                white_frame(20.0, 20.0),
                DisplayItem::Rect {
                    x: 2.5,
                    y: 3.25,
                    w: 4.0,
                    h: 4.0,
                    color: Rgba8::rgb(9, 9, 9),
                },
            ],
        };
        let first = backend.rasterize(&list, 20, 20).to_vec();
        assert_eq!(backend.redrawn(), &Redrawn::Whole);
        assert_eq!(backend.rasterize(&list, 20, 20), first);
        assert_eq!(backend.redrawn(), &Redrawn::Rects(Vec::new()));
        // One rectangle moved: the pixels it left and those it reached,
        // apart enough not to be the one rectangle around them.
        let mut moved = list.clone();
        moved.items[1] = DisplayItem::Rect {
            x: 12.5,
            y: 13.25,
            w: 4.0,
            h: 4.0,
            color: Rgba8::rgb(9, 9, 9),
        };
        backend.rasterize(&moved, 20, 20);
        assert_eq!(
            backend.redrawn(),
            &Redrawn::Rects(vec![
                PixelRect {
                    x0: 2,
                    y0: 3,
                    x1: 7,
                    y1: 8
                },
                PixelRect {
                    x0: 12,
                    y0: 13,
                    x1: 17,
                    y1: 18
                },
            ])
        );
        backend.rasterize(&moved, 21, 20);
        assert_eq!(backend.redrawn(), &Redrawn::Whole);
        // Damage over half the frame: drawn whole.
        let mut wide = moved.clone();
        wide.items.push(DisplayItem::Rect {
            x: 0.0,
            y: 0.0,
            w: 21.0,
            h: 11.0,
            color: Rgba8::rgb(1, 2, 3),
        });
        backend.rasterize(&wide, 21, 20);
        assert_eq!(backend.redrawn(), &Redrawn::Whole);
    }

    #[test]
    fn a_clip_that_changed_under_a_shared_end_damages_what_it_held() {
        // The lists differ only in a clip's extent; the rectangle after
        // it is the same item in both, drawn under either clip: the
        // damage is what it draws under each, the wider clip's 9 by 5.
        let mut backend = test_backend();
        let list = |clip_w: f32| DisplayList {
            items: vec![
                white_frame(20.0, 20.0),
                DisplayItem::PushClip {
                    x: 0.0,
                    y: 0.0,
                    w: clip_w,
                    h: 20.0,
                },
                DisplayItem::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 20.0,
                    h: 5.0,
                    color: Rgba8::rgb(0, 0, 0),
                },
                DisplayItem::PopClip,
            ],
        };
        backend.rasterize(&list(4.0), 20, 20);
        let pixels = backend.rasterize(&list(9.0), 20, 20);
        let mut whole = test_backend();
        assert_eq!(pixels, whole.rasterize(&list(9.0), 20, 20));
        assert_eq!(
            backend.redrawn(),
            &Redrawn::Rects(vec![PixelRect {
                x0: 0,
                y0: 0,
                x1: 9,
                y1: 5
            }])
        );
    }

    #[test]
    fn zero_sized_viewport_returns_empty() {
        let mut backend = test_backend();
        let buf = backend.rasterize(&DisplayList::default(), 0, 0);
        assert!(buf.is_empty());
    }

    #[test]
    fn a_text_shadow_is_the_runs_ink_moved_and_blurred() {
        // D56: the shadow alone, in red; sharp, then blurred.
        let mut backend = test_backend();
        let shadow = |sigma: f32| DisplayList {
            items: vec![DisplayItem::TextShadow {
                text: "l".into(),
                x: 10.0,
                y: 30.0,
                size: 32.0,
                font: Font::default(),
                sigma,
                color: Rgba8::rgb(255, 0, 0),
            }],
        };
        let reds = |buf: &[u8]| -> Vec<(usize, u8)> {
            buf.chunks(4)
                .enumerate()
                .filter(|(_, p)| p[3] > 0)
                .map(|(i, p)| (i, p[3]))
                .collect()
        };
        let sharp = reds(backend.rasterize(&shadow(0.0), 40, 40));
        let text = DisplayList {
            items: vec![DisplayItem::Text {
                text: "l".into(),
                x: 10.0,
                y: 30.0,
                size: 32.0,
                color: Rgba8::rgb(255, 0, 0),
                font: Font::default(),
            }],
        };
        let drawn = reds(backend.rasterize(&text, 40, 40));
        assert_eq!(sharp, drawn, "unblurred, the run's own coverage");
        let soft = reds(backend.rasterize(&shadow(2.0), 40, 40));
        assert!(
            soft.len() > sharp.len() * 2,
            "spread: {} {}",
            soft.len(),
            sharp.len()
        );
        let peak = |v: &[(usize, u8)]| v.iter().map(|p| p.1).max().unwrap_or(0);
        assert!(peak(&soft) < peak(&sharp), "softer");
    }

    #[test]
    fn a_made_up_bold_is_wider_and_a_made_up_slant_leans_right() {
        use ab_glyph::Font as _;
        let mut backend = test_backend();
        let id = backend.text.fonts.primary().glyph_font().glyph_id('l').0;
        let mut mask = |font: Font| {
            backend
                .text
                .mask_for(Drawn::of(font, FaceId(0)), id, 32.0)
                .clone()
        };
        let plain = mask(Font::default());
        let bold = mask(Font {
            bold: true,
            ..Font::default()
        });
        let ink = |m: &GlyphMask| m.coverage.iter().map(|c| u32::from(*c)).sum::<u32>();
        assert!(bold.width > plain.width, "{} {}", bold.width, plain.width);
        assert!(ink(&bold) > ink(&plain) * 11 / 10);
        let slanted = mask(Font {
            slanted: true,
            ..Font::default()
        });
        // The bar of an l: its top row's ink right of its bottom row's.
        let middle = |m: &GlyphMask, row: u32| {
            let cells = &m.coverage[(row * m.width) as usize..((row + 1) * m.width) as usize];
            let (sum, weight) = cells.iter().enumerate().fold((0.0, 0.0), |(s, w), (x, c)| {
                (s + x as f32 * f32::from(*c), w + f32::from(*c))
            });
            sum / weight
        };
        let (top, bottom) = (middle(&slanted, 1), middle(&slanted, slanted.height - 2));
        assert!(top > bottom + 3.0, "{top} {bottom}");
        assert!((middle(&plain, 1) - middle(&plain, plain.height - 2)).abs() < 1.0);
        assert!(fake_bold(32.0) < 32.0 / 24.0 && fake_bold(32.0) > 32.0 / 32.0);
        assert_eq!((fake_bold(6.0), fake_bold(64.0)), (6.0 / 24.0, 2.0));
    }

    #[test]
    fn a_text_item_is_drawn_in_the_font_layout_chose() {
        // D53: the bold made up for a face that has none.
        let mut backend = test_backend();
        let item = |font: Font| DisplayList {
            items: vec![DisplayItem::Text {
                text: "lll".into(),
                x: 2.0,
                y: 30.0,
                size: 32.0,
                color: Rgba8::rgb(0, 0, 0),
                font,
            }],
        };
        let ink = |buf: &[u8]| buf.chunks(4).map(|p| u32::from(p[3])).sum::<u32>();
        let plain = ink(backend.rasterize(&item(Font::default()), 64, 40));
        let bold = Font {
            bold: true,
            ..Font::default()
        };
        let bold = ink(backend.rasterize(&item(bold), 64, 40));
        assert!(bold > plain * 11 / 10, "{bold} {plain}");
    }

    #[test]
    fn mask_cache_does_not_collide_across_scripts() {
        // M8.1: a `glyph_id` is only meaningful relative to the font
        // that produced it, so the *same* (glyph_id, size) from two
        // different scripts — which `FontCollection::font_for` may
        // resolve to two different fonts — must not alias onto one
        // cache entry. The glyph id itself doesn't need to be real;
        // this is about the cache key, not what gets rasterized.
        let mut backend = test_backend();
        let drawn = |face| Drawn::of(Font::default(), FaceId(face));
        backend.text.mask_for(drawn(0), 1, 16.0);
        backend.text.mask_for(drawn(1), 1, 16.0);
        assert_eq!(
            backend.text.masks.len(),
            2,
            "same (glyph_id, size) from two scripts must not share a cache slot"
        );
    }

    #[test]
    fn a_frame_past_the_pixel_cap_is_refused_not_allocated() {
        let mut backend = test_backend();
        assert!(
            backend
                .rasterize(&DisplayList::default(), 100_000, 100_000)
                .is_empty()
        );
        assert!(
            backend
                .rasterize(&DisplayList::default(), u32::MAX, 1)
                .is_empty()
        );
        assert_eq!(
            backend.rasterize(&DisplayList::default(), 8192, 8192).len(),
            8192 * 8192 * 4
        );
    }

    #[test]
    fn the_glyph_cache_is_bounded_and_can_be_cleared() {
        let mut backend = test_backend();
        let item = |size: f32| DisplayItem::Text {
            text: "M".to_string(),
            x: 0.0,
            y: 10.0,
            size,
            color: Rgba8::rgb(0, 0, 0),
            font: Default::default(),
        };
        // Each 2000px `M` is a mask of over a megabyte; sixty of them
        // pass the budget, and the cache starts again rather than grow.
        let sizes: Vec<DisplayItem> = (0..60).map(|i| item(2000.0 + i as f32)).collect();
        backend.rasterize(&DisplayList { items: sizes }, 8, 8);
        assert!(
            backend.glyph_cache_len() < 60,
            "the cache was emptied at the budget"
        );
        assert!(backend.text.cached_bytes <= MASK_CACHE_BUDGET);
        backend.rasterize(
            &DisplayList {
                items: vec![item(16.0)],
            },
            8,
            8,
        );
        assert!(backend.glyph_cache_len() >= 1);
        backend.clear_glyph_cache();
        assert_eq!(backend.glyph_cache_len(), 0);
        assert_eq!(backend.text.cached_bytes, 0);
    }

    /// The pixels of `list` rasterized whole on a `w` by `h` frame.
    fn raster(list: &DisplayList, w: u32, h: u32) -> Vec<u8> {
        test_backend().rasterize(list, w, h).to_vec()
    }

    fn rect(x: f32, y: f32, w: f32, h: f32, color: Rgba8) -> DisplayItem {
        DisplayItem::Rect { x, y, w, h, color }
    }

    fn group(matrix: Matrix, opacity: f32) -> DisplayItem {
        DisplayItem::PushGroup {
            matrix,
            opacity,
            key: group_key(),
            layer: None,
            mask: None,
            filters: None,
        }
    }

    /// The pixels where two frames differ, as `(x, y, a, b)`.
    fn differing(a: &[u8], b: &[u8], w: usize, h: usize) -> Vec<(usize, usize, [u8; 4], [u8; 4])> {
        let mut out = Vec::new();
        for y in 0..h {
            for x in 0..w {
                if px(a, w, x, y) != px(b, w, x, y) {
                    out.push((x, y, px(a, w, x, y), px(b, w, x, y)));
                }
            }
        }
        out
    }

    #[test]
    fn a_plane_turned_past_its_horizon_in_the_frame_is_drawn() {
        // A box turned about the y axis under a short perspective: the
        // plane's horizon falls inside the frame, so the frame's far
        // corners map back to no point of the plane. What of it lands
        // in the frame reaches any distance then, and the box is drawn,
        // a layer or not, rather than nothing.
        let (w, h) = (200u32, 100u32);
        let turned = Matrix::perspective_at(100.0, 0.0, 50.0)
            .then(&Matrix::translate(40.0, 50.0, 0.0))
            .then(&Matrix::rotate(0.0, 1.0, 0.0, 60.0))
            .then(&Matrix::translate(-40.0, -50.0, 0.0))
            .flattened();
        let inverse = turned.inverse().expect("invertible");
        assert!(
            inverse.bounds(0.0, 0.0, w as f32, h as f32).is_none(),
            "the horizon is in the frame"
        );
        assert!(landing_of(&inverse, 0.0, 0.0, w as f32, h as f32).is_some());
        let red = Rgba8::rgb(255, 0, 0);
        for layer in [None, Some(LayerReason::Transformed)] {
            let list = DisplayList {
                items: vec![
                    DisplayItem::PushGroup {
                        matrix: turned,
                        opacity: 1.0,
                        key: fresh_key(),
                        layer,
                        mask: None,
                        filters: None,
                    },
                    rect(20.0, 30.0, 40.0, 40.0, red),
                    DisplayItem::PopGroup,
                ],
            };
            let frame = raster(&list, w, h);
            let (cx, cy) = turned.project(40.0, 50.0).expect("the centre projects");
            assert_eq!(
                px(&frame, w as usize, cx as usize, cy as usize),
                [255, 0, 0, 255],
                "{layer:?}"
            );
        }
        // A rectangle all past the horizon lands nothing.
        let past = (0..w)
            .map(|x| x as f32)
            .find(|&x| inverse.project(x, 0.0).is_none() && inverse.project(x, h as f32).is_none());
        if let Some(x) = past {
            let beyond = w as f32 - x;
            assert!(landing_of(&inverse, x, 0.0, beyond, h as f32).is_none());
        }
    }

    #[test]
    fn a_scaled_layer_is_drawn_at_its_scale_and_looks_as_drawn_through() {
        // A group scaled by one and a half (M19): as a layer it is
        // rasterized at that scale, its text at the size the scale
        // makes, and laid over the frame pixel for pixel, so that it
        // looks as the group drawn through does, rather than resampled
        // up from a raster at one; its pixmap is the scaled reach's.
        let (w, h) = (160u32, 100u32);
        let black = Rgba8::rgb(0, 0, 0);
        let content = |layer| DisplayList {
            items: vec![
                rect(0.0, 0.0, 160.0, 100.0, Rgba8::rgb(255, 255, 255)),
                DisplayItem::PushGroup {
                    matrix: Matrix::translate(6.0, 4.0, 0.0).then(&Matrix::scale(1.5, 1.5, 1.0)),
                    opacity: 1.0,
                    key: group_key(),
                    layer,
                    mask: None,
                    filters: None,
                },
                rect(0.0, 0.0, 80.0, 40.0, Rgba8::rgb(200, 220, 240)),
                DisplayItem::Border {
                    x: 0.0,
                    y: 0.0,
                    w: 80.0,
                    h: 40.0,
                    widths: [2.0; 4],
                    color: Rgba8::rgb(40, 60, 90),
                },
                DisplayItem::Text {
                    text: "Ag scaled".to_string(),
                    x: 6.0,
                    y: 26.0,
                    size: 14.0,
                    color: black,
                    font: Default::default(),
                },
                DisplayItem::PopGroup,
            ],
        };
        let through = raster(&content(None), w, h);
        let mut backend = test_backend();
        let layered = backend
            .rasterize(&content(Some(LayerReason::WillChange)), w, h)
            .to_vec();
        let layers = backend.layers();
        assert_eq!(layers.len(), 1);
        // The reach, 120 by 60 at the scale, a clear texel all round.
        assert_eq!(layers[0].bytes, 122 * 62 * 4);
        let off: Vec<_> = differing(&through, &layered, w as usize, h as usize)
            .into_iter()
            .filter(|(_, _, a, b)| a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 1))
            .collect();
        assert!(off.is_empty(), "{off:?}");
        // Moved by a whole pixel, it is composited, not drawn again.
        let mut moved = content(Some(LayerReason::WillChange));
        moved.items[1] = DisplayItem::PushGroup {
            matrix: Matrix::translate(9.0, 4.0, 0.0).then(&Matrix::scale(1.5, 1.5, 1.0)),
            opacity: 1.0,
            key: group_key(),
            layer: Some(LayerReason::WillChange),
            mask: None,
            filters: None,
        };
        backend.rasterize(&moved, w, h);
        assert!(backend.layered().rasterized.is_empty());
        assert_eq!(backend.layered().composited, vec![group_key()]);
    }

    #[test]
    fn a_layer_is_drawn_at_the_scale_its_matrix_magnifies_the_plane_by() {
        let scaled = Matrix::translate(3.0, 4.0, 0.0).then(&Matrix::scale(1.5, 0.75, 1.0));
        assert_eq!(raster_scale(&scaled), (1.5, 0.75));
        // A rotation is drawn at one, an even scale with it at the scale.
        assert_eq!(raster_scale(&Matrix::rotate_z(30.0)), (1.0, 1.0));
        let turned = Matrix::rotate_z(30.0).then(&Matrix::scale(2.0, 2.0, 1.0));
        assert_eq!(raster_scale(&turned), (2.0, 2.0));
        // An uneven scale turned is drawn at its scales, then turned;
        // a skew lengthens an axis without magnifying the plane, and a
        // projective matrix has no one scale.
        let uneven = Matrix::rotate_z(30.0).then(&Matrix::scale(2.0, 1.0, 1.0));
        assert_eq!(raster_scale(&uneven), (2.0, 1.0));
        assert_eq!(raster_scale(&Matrix::skew(45.0, 0.0)), (1.0, 1.0));
        let projective = Matrix::perspective(Some(200.0))
            .then(&Matrix::rotate(0.0, 1.0, 0.0, 30.0))
            .flattened();
        assert_eq!(raster_scale(&projective), (1.0, 1.0));
        // A mirror scaled is drawn at the scale, then reflected; the
        // scale is rounded to a sixty-fourth.
        assert_eq!(raster_scale(&Matrix::scale(-2.0, 2.0, 1.0)), (2.0, 2.0));
        assert_eq!(
            raster_scale(&Matrix::scale(4.0 / 3.0, 1.0, 1.0)),
            (85.0 / 64.0, 1.0)
        );
        // Taken out again exactly, the layer at its scale is laid over
        // the raster by the translation alone.
        assert_eq!(
            unscaled(&scaled, (1.5, 0.75)),
            Matrix::translate(3.0, 4.0, 0.0)
        );
    }

    #[test]
    fn the_rounding_of_a_blend_is_f32_rounds_saturated() {
        let mut v = -3.0f32;
        while v < 260.0 {
            assert_eq!(rounded(v), v.round() as u8, "{v}");
            // Each half and the floats either side of it.
            for w in [v + 0.5, (v + 0.5).next_up(), (v + 0.5).next_down()] {
                assert_eq!(rounded(w), w.round() as u8, "{w}");
            }
            v += 0.125;
        }
        for w in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e30, -0.0] {
            assert_eq!(rounded(w), w.round() as u8, "{w}");
        }
    }

    #[test]
    fn a_scroll_moves_the_last_frames_pixels_and_draws_what_remains() {
        // M19.4: a page of two scrolled layers of tiles over a backdrop,
        // with boxes that do not scroll between and over them and a
        // scrollbar's thumb, scrolled by whole pixels a frame, its
        // content and its fixed boxes changed now and then: each frame
        // drawn from the last is a whole raster's, and a scroll moves
        // the last frame's pixels rather than drawing them all again.
        let (w, h) = (120u32, 96u32);
        let mut retained = test_backend();
        let mut whole = test_backend();
        // The frames scrolled by a few pixels, and those of them drawn
        // by moving the last one's pixels.
        let (mut moved, mut small) = (0, 0);
        for seed in 1..=60u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
            let content = |rng: &mut Rng| -> Vec<DisplayItem> {
                (0..6 + rng.below(10))
                    .map(|_| match rng.below(4) {
                        0 => DisplayItem::Text {
                            text: ["Ag", "hello", "M w"][rng.below(3)].to_string(),
                            x: rng.coord(0.0, 100.0),
                            y: rng.coord(10.0, 400.0).round(),
                            size: [12.0, 16.0][rng.below(2)],
                            color: rng.color(),
                            font: Default::default(),
                        },
                        1 => DisplayItem::Border {
                            x: rng.coord(0.0, 90.0).round(),
                            y: rng.coord(0.0, 380.0).round(),
                            w: rng.coord(4.0, 40.0).round(),
                            h: rng.coord(4.0, 40.0).round(),
                            widths: [1.0, 2.0, 1.0, 3.0],
                            color: rng.color(),
                        },
                        _ => rect(
                            rng.coord(0.0, 100.0),
                            rng.coord(0.0, 400.0),
                            rng.coord(2.0, 50.0),
                            rng.coord(2.0, 30.0),
                            rng.color(),
                        ),
                    })
                    .collect()
            };
            let mut pieces = [content(&mut rng), content(&mut rng)];
            let mut fixed = rect(
                rng.coord(0.0, 80.0),
                rng.coord(0.0, 60.0),
                30.0,
                20.0,
                rng.color(),
            );
            let mut scroll = 0.0f32;
            // A backdrop on even seeds, a clear frame under the content
            // on odd ones; a fixed label, which is no rectangle, over it.
            let backdrop = seed % 2 == 0;
            let list = |pieces: &[Vec<DisplayItem>; 2], fixed: &DisplayItem, scroll: f32| {
                let mut items = Vec::new();
                if backdrop {
                    items.push(rect(
                        0.0,
                        0.0,
                        w as f32,
                        h as f32,
                        Rgba8::rgb(250, 250, 240),
                    ));
                }
                items.push(DisplayItem::Text {
                    text: "fixed".to_string(),
                    x: 4.0,
                    y: 60.0,
                    size: 12.0,
                    color: Rgba8::rgb(30, 30, 30),
                    font: Default::default(),
                });
                for (n, piece) in pieces.iter().enumerate() {
                    items.push(DisplayItem::PushGroup {
                        matrix: Matrix::translate(0.0, -scroll, 0.0),
                        opacity: 1.0,
                        key: GroupKey::Document(n as u32),
                        layer: Some(LayerReason::Scrolled),
                        mask: None,
                        filters: None,
                    });
                    items.extend(piece.iter().cloned());
                    items.push(DisplayItem::PopGroup);
                    if n == 0 {
                        items.push(fixed.clone());
                    }
                }
                items.push(rect(
                    w as f32 - 6.0,
                    scroll / 4.0,
                    6.0,
                    12.0,
                    Rgba8::rgb(90, 90, 90),
                ));
                DisplayList { items }
            };
            retained.forget_frame();
            retained.rasterize(&list(&pieces, &fixed, scroll), w, h);
            for step in 0..14 {
                match rng.below(6) {
                    0 => {
                        let piece = &mut pieces[rng.below(2)];
                        let at = rng.below(piece.len());
                        piece[at] = content(&mut rng).remove(0);
                    }
                    1 => {
                        fixed = rect(
                            rng.coord(0.0, 80.0),
                            rng.coord(0.0, 60.0),
                            30.0,
                            20.0,
                            rng.color(),
                        )
                    }
                    _ => {}
                }
                let was = scroll;
                scroll =
                    (scroll + [-37.0, -5.0, 0.0, 3.0, 24.0, 61.0][rng.below(6)]).clamp(0.0, 300.0);
                let current = list(&pieces, &fixed, scroll);
                let pixels = retained.rasterize(&current, w, h).to_vec();
                whole.forget_frame();
                let expect = whole.rasterize(&current, w, h).to_vec();
                let diff = differing(&pixels, &expect, w as usize, h as usize);
                assert!(
                    diff.is_empty(),
                    "seed {seed}, step {step}: {:?} {:?} differs at {:?}",
                    retained.layered().moved,
                    retained.redrawn(),
                    &diff[..diff.len().min(8)]
                );
                if scroll != was && (scroll - was).abs() <= 5.0 {
                    small += 1;
                    if retained.layered().moved.is_some() {
                        moved += 1;
                    }
                }
            }
        }
        assert!(
            moved * 4 > small * 3,
            "{moved} of {small} frames scrolled by a few pixels moved the last one's pixels"
        );
    }

    #[test]
    fn a_border_is_one_band_whose_corners_are_covered_once() {
        // A border moved half a pixel each way: its edges fall between
        // pixels, and the pixel at its corner is a quarter covered, as
        // the band covers it, not the 7/16 two strips over each other
        // would give; the pixels along its edge are half covered, those
        // inside the band whole, and the padding box not at all.
        let red = Rgba8::rgb(255, 0, 0);
        let list = DisplayList {
            items: vec![
                group(Matrix::translate(0.5, 0.5, 0.0), 1.0),
                DisplayItem::Border {
                    x: 0.0,
                    y: 0.0,
                    w: 12.0,
                    h: 12.0,
                    widths: [3.0; 4],
                    color: red,
                },
                DisplayItem::PopGroup,
            ],
        };
        let frame = raster(&list, 16, 16);
        let alpha = |x: usize, y: usize| px(&frame, 16, x, y)[3] as i32;
        assert!((alpha(0, 0) - 64).abs() <= 8, "corner {}", alpha(0, 0));
        assert!((alpha(12, 12) - 64).abs() <= 8, "corner {}", alpha(12, 12));
        assert!((alpha(6, 0) - 128).abs() <= 8, "edge {}", alpha(6, 0));
        assert!((alpha(0, 6) - 128).abs() <= 8, "edge {}", alpha(0, 6));
        assert_eq!((alpha(6, 1), alpha(1, 6), alpha(2, 2)), (255, 255, 255));
        assert!((alpha(3, 6) - 128).abs() <= 8, "inner edge {}", alpha(3, 6));
        assert_eq!(alpha(6, 6), 0);
        // On whole pixels it is the four strips it was, pixel for pixel.
        let band = DisplayList {
            items: vec![DisplayItem::Border {
                x: 2.0,
                y: 1.0,
                w: 10.0,
                h: 9.0,
                widths: [1.0, 2.0, 3.0, 4.0],
                color: red,
            }],
        };
        let strips = DisplayList {
            items: vec![
                rect(2.0, 1.0, 10.0, 1.0, red),
                rect(2.0, 7.0, 10.0, 3.0, red),
                rect(2.0, 1.0, 4.0, 9.0, red),
                rect(10.0, 1.0, 2.0, 9.0, red),
            ],
        };
        assert_eq!(raster(&band, 16, 16), raster(&strips, 16, 16));
    }

    #[test]
    fn a_group_drawn_through_gives_the_pixels_of_a_raster_of_its_items_there() {
        // M19: a group that only translates and scales is drawn into the
        // frame, its items mapped, so that a box moved or scaled matches
        // a box laid out there, byte for byte.
        let (w, h) = (64u32, 48u32);
        let red = Rgba8::rgb(255, 0, 0);
        let list = |items: Vec<DisplayItem>| {
            let mut all = vec![white_frame(w as f32, h as f32)];
            all.extend(items);
            DisplayList { items: all }
        };
        // Moved by (10, 6), fractional edge and all.
        let moved = list(vec![
            group(Matrix::translate(10.0, 6.0, 0.0), 1.0),
            rect(5.5, 4.0, 20.0, 10.0, red),
            DisplayItem::PopGroup,
        ]);
        let direct = list(vec![rect(15.5, 10.0, 20.0, 10.0, red)]);
        assert_eq!(raster(&moved, w, h), raster(&direct, w, h));
        // Scaled by 2 about the origin.
        let scaled = list(vec![
            group(Matrix::scale(2.0, 2.0, 1.0), 1.0),
            rect(5.0, 4.0, 10.0, 5.0, red),
            DisplayItem::PopGroup,
        ]);
        let direct = list(vec![rect(10.0, 8.0, 20.0, 10.0, red)]);
        assert_eq!(raster(&scaled, w, h), raster(&direct, w, h));
        // A clip inside the group is mapped with it.
        let clipped = list(vec![
            group(Matrix::scale(2.0, 2.0, 1.0), 1.0),
            DisplayItem::PushClip {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 5.0,
            },
            rect(0.0, 0.0, 30.0, 30.0, red),
            DisplayItem::PopClip,
            DisplayItem::PopGroup,
        ]);
        let direct = list(vec![rect(0.0, 0.0, 20.0, 10.0, red)]);
        assert_eq!(raster(&clipped, w, h), raster(&direct, w, h));
        // Groups nest, the matrices composing from the inside out.
        let nested = list(vec![
            group(Matrix::translate(10.0, 0.0, 0.0), 1.0),
            group(Matrix::scale(2.0, 2.0, 1.0), 1.0),
            rect(1.0, 1.0, 4.0, 4.0, red),
            DisplayItem::PopGroup,
            DisplayItem::PopGroup,
        ]);
        let direct = list(vec![rect(12.0, 2.0, 8.0, 8.0, red)]);
        assert_eq!(raster(&nested, w, h), raster(&direct, w, h));
        // Text in a group scaled by 2 is rasterized at twice its size:
        // the glyph of 32px text, placed from the mapped origin.
        let text = |x: f32, y: f32, size: f32| DisplayItem::Text {
            text: "M".to_string(),
            x,
            y,
            size,
            color: Rgba8::rgb(0, 0, 0),
            font: Default::default(),
        };
        let scaled = list(vec![
            group(Matrix::scale(2.0, 2.0, 1.0), 1.0),
            text(4.0, 20.0, 16.0),
            DisplayItem::PopGroup,
        ]);
        let direct = list(vec![text(8.0, 40.0, 32.0)]);
        let (a, b) = (raster(&scaled, w, h), raster(&direct, w, h));
        assert_eq!(differing(&a, &b, w as usize, h as usize), []);
        assert_ne!(a, raster(&list(vec![]), w, h), "the glyph is drawn");
    }

    #[test]
    fn an_opacity_group_is_composited_as_one() {
        // css-color-4 §3.2 (M19): the group's items do not show through
        // one another; the whole is blended at the opacity.
        let (w, h) = (48u32, 32u32);
        let list = DisplayList {
            items: vec![
                white_frame(w as f32, h as f32),
                group(Matrix::IDENTITY, 0.5),
                rect(10.0, 10.0, 20.0, 15.0, Rgba8::rgb(255, 0, 0)),
                rect(20.0, 10.0, 20.0, 15.0, Rgba8::rgb(0, 0, 255)),
                DisplayItem::PopGroup,
            ],
        };
        let pixels = raster(&list, w, h);
        let near = |got: [u8; 4], want: [u8; 4]| {
            got.iter()
                .zip(want.iter())
                .all(|(g, w)| (*g as i32 - *w as i32).abs() <= 1)
        };
        let at = |x, y| px(&pixels, w as usize, x, y);
        assert!(near(at(15, 15), [255, 128, 128, 255]), "{:?}", at(15, 15));
        assert!(
            near(at(25, 15), [128, 128, 255, 255]),
            "where the two overlap, the later one alone at half: {:?}",
            at(25, 15)
        );
        assert_eq!(at(5, 5), [255, 255, 255, 255]);
    }

    #[test]
    fn a_rotated_group_is_composited_from_a_scratch_and_a_right_angle_is_exact() {
        // M19: a 20 by 10 box at (20, 10) turned a quarter about its
        // centre (30, 15) is the 10 by 20 box at (25, 5), pixel for
        // pixel, the resampling landing on whole pixels.
        let (w, h) = (64u32, 48u32);
        let red = Rgba8::rgb(255, 0, 0);
        let about = Matrix::translate(30.0, 15.0, 0.0)
            .then(&Matrix::rotate_z(90.0))
            .then(&Matrix::translate(-30.0, -15.0, 0.0));
        let rotated = DisplayList {
            items: vec![
                white_frame(w as f32, h as f32),
                group(about, 1.0),
                rect(20.0, 10.0, 20.0, 10.0, red),
                DisplayItem::PopGroup,
            ],
        };
        let direct = DisplayList {
            items: vec![
                white_frame(w as f32, h as f32),
                rect(25.0, 5.0, 10.0, 20.0, red),
            ],
        };
        let (a, b) = (raster(&rotated, w, h), raster(&direct, w, h));
        assert_eq!(differing(&a, &b, w as usize, h as usize), []);
        // Turned by 45 degrees, the box's corners are where the matrix
        // puts them: its centre stays red, the old corners are white.
        let about = Matrix::translate(30.0, 15.0, 0.0)
            .then(&Matrix::rotate_z(45.0))
            .then(&Matrix::translate(-30.0, -15.0, 0.0));
        let turned = DisplayList {
            items: vec![
                white_frame(w as f32, h as f32),
                group(about, 1.0),
                rect(20.0, 10.0, 20.0, 10.0, red),
                DisplayItem::PopGroup,
            ],
        };
        let pixels = raster(&turned, w, h);
        assert_eq!(px(&pixels, w as usize, 30, 15), [255, 0, 0, 255]);
        assert_eq!(px(&pixels, w as usize, 30, 20), [255, 0, 0, 255]);
        assert_eq!(px(&pixels, w as usize, 38, 11), [255, 255, 255, 255]);
        assert_eq!(px(&pixels, w as usize, 22, 19), [255, 255, 255, 255]);
    }

    /// A reference for a group composited from a scratch: `items`
    /// rasterized in their own coordinates on a clear pixmap at
    /// `(ox, oy)`, then each pixel of a `w` by `h` frame over `under`
    /// taken from the point `matrix` maps to its centre, sampled
    /// bilinearly between texel centres, clamped to the scratch, and
    /// blended over at `opacity`; `None` where the frame is left alone.
    fn reference_composite(
        items: &[DisplayItem],
        (ox, oy, sw, sh): (f32, f32, u32, u32),
        matrix: Matrix,
        opacity: f32,
        under: &[u8],
        w: u32,
        h: u32,
    ) -> Vec<u8> {
        let mut backend = test_backend();
        let mut scratch = tiny_skia::Pixmap::new(sw, sh).unwrap();
        let base = Matrix::translate(-ox, -oy, 0.0);
        backend.draw_items(&mut scratch, items, State::based(sw, sh, base));
        let inverse = matrix.inverse().unwrap();
        let texel = |x: i64, y: i64| -> [f32; 4] {
            let x = x.clamp(0, sw as i64 - 1) as usize;
            let y = y.clamp(0, sh as i64 - 1) as usize;
            let p = px(scratch.data(), sw as usize, x, y);
            p.map(|c| c as f32 / 255.0)
        };
        let mut out = under.to_vec();
        for y in 0..h as usize {
            for x in 0..w as usize {
                let (gx, gy) = inverse.project(x as f32 + 0.5, y as f32 + 0.5).unwrap();
                // Inside the scratch's rectangle, as the fill of it is.
                let (lx, ly) = (gx - ox, gy - oy);
                if lx < 0.0 || ly < 0.0 || lx >= sw as f32 || ly >= sh as f32 {
                    continue;
                }
                let (sx, sy) = (lx - 0.5, ly - 0.5);
                let (x0, y0) = (sx.floor(), sy.floor());
                let (fx, fy) = (sx - x0, sy - y0);
                let (x0, y0) = (x0 as i64, y0 as i64);
                let mut c = [0.0f32; 4];
                for (dx, dy, wgt) in [
                    (0, 0, (1.0 - fx) * (1.0 - fy)),
                    (1, 0, fx * (1.0 - fy)),
                    (0, 1, (1.0 - fx) * fy),
                    (1, 1, fx * fy),
                ] {
                    let t = texel(x0 + dx, y0 + dy);
                    for k in 0..4 {
                        c[k] += t[k] * wgt;
                    }
                }
                let i = (y * w as usize + x) * 4;
                for k in 0..4 {
                    let src = c[k] * opacity;
                    let dst = out[i + k] as f32 / 255.0;
                    out[i + k] = ((src + dst * (1.0 - c[3] * opacity)) * 255.0).round() as u8;
                }
            }
        }
        out
    }

    #[test]
    fn a_scratch_composite_samples_as_the_reference_does() {
        // The backend's composite of a turned group against a reference
        // written out in full: where they differ says how tiny-skia
        // samples. A translucent box with fractional edges, turned by
        // 30 degrees, over a white frame.
        let (w, h) = (64u32, 48u32);
        let color = Rgba8 {
            r: 122,
            g: 238,
            b: 153,
            a: 200,
        };
        let about = Matrix::translate(30.0, 20.0, 0.0)
            .then(&Matrix::rotate_z(30.0))
            .then(&Matrix::translate(-30.0, -20.0, 0.0));
        let items = vec![rect(21.4, 14.8, 18.6, 11.2, color)];
        let list = DisplayList {
            items: vec![
                white_frame(w as f32, h as f32),
                group(about, 1.0),
                items[0].clone(),
                DisplayItem::PopGroup,
            ],
        };
        let got = raster(&list, w, h);
        let white = raster(
            &DisplayList {
                items: vec![white_frame(w as f32, h as f32)],
            },
            w,
            h,
        );
        let want = reference_composite(&items, (20.0, 13.0, 22, 15), about, 1.0, &white, w, h);
        let diff = differing(&got, &want, w as usize, h as usize);
        let big: Vec<&(usize, usize, [u8; 4], [u8; 4])> = diff
            .iter()
            .filter(|(_, _, a, b)| {
                a.iter()
                    .zip(b)
                    .any(|(x, y)| (*x as i32 - *y as i32).abs() > 2)
            })
            .collect();
        assert!(
            big.is_empty(),
            "{big:?}; {} pixels differ in all",
            diff.len()
        );
    }

    #[test]
    fn a_layer_is_drawn_once_and_composited_after_wherever_its_matrix_puts_it() {
        // M19: a group that is a layer is rasterized into its layer the
        // first time and composited from it after; a new matrix or
        // opacity draws nothing into it, and the frame is a fresh
        // raster's, whether the matrix moves it by whole pixels, by a
        // fraction, or turns it.
        let (w, h) = (48u32, 40u32);
        let mut backend = test_backend();
        let key = fresh_key();
        let list = |matrix: Matrix, opacity: f32| DisplayList {
            items: vec![
                white_frame(w as f32, h as f32),
                DisplayItem::PushGroup {
                    matrix,
                    opacity,
                    key,
                    layer: Some(LayerReason::WillChange),
                    mask: None,
                    filters: None,
                },
                rect(4.0, 4.0, 10.0, 10.0, Rgba8::rgb(0, 0, 255)),
                DisplayItem::Text {
                    text: "Ag".to_string(),
                    x: 4.0,
                    y: 30.0,
                    size: 12.0,
                    color: Rgba8::rgb(0, 0, 0),
                    font: Default::default(),
                },
                DisplayItem::PopGroup,
            ],
        };
        let first = list(Matrix::translate(10.0, 10.0, 0.0), 1.0);
        let pixels = backend.rasterize(&first, w, h).to_vec();
        assert_eq!(backend.layered().rasterized, vec![(key, 1)]);
        assert_eq!(backend.layered().composited, vec![key]);
        assert_eq!(px(&pixels, w as usize, 15, 15), [0, 0, 255, 255]);
        let layers = backend.layers();
        assert_eq!(layers.len(), 1);
        assert_eq!(
            (layers[0].key, layers[0].reason),
            (key, LayerReason::WillChange)
        );
        assert_eq!(layers[0].tiles, 0);
        assert!(layers[0].bytes > 0 && backend.layer_bytes() == layers[0].bytes);
        for (matrix, opacity) in [
            (Matrix::translate(20.0, 12.0, 0.0), 1.0),
            (Matrix::translate(20.5, 12.25, 0.0), 1.0),
            (Matrix::translate(20.0, 12.0, 0.0), 0.5),
            (
                Matrix::translate(24.0, 20.0, 0.0)
                    .then(&Matrix::rotate_z(30.0))
                    .then(&Matrix::translate(-9.0, -9.0, 0.0)),
                0.8,
            ),
            (Matrix::scale(1.5, 1.5, 1.0), 1.0),
            (
                Matrix::translate(3.0, 1.0, 0.0).then(&Matrix::scale(1.5, 1.5, 1.0)),
                1.0,
            ),
        ] {
            let moved = list(matrix, opacity);
            let pixels = backend.rasterize(&moved, w, h).to_vec();
            let layered = backend.layered();
            // A new scale draws the layer again at it, once.
            let scaled = matrix.at(0, 0) == 1.5 && matrix.at(0, 3) == 0.0;
            assert_eq!(layered.rasterized.is_empty(), !scaled, "{layered:?}");
            assert_eq!(layered.composited, vec![key]);
            let mut fresh = test_backend();
            assert_eq!(
                pixels,
                fresh.rasterize(&moved, w, h).to_vec(),
                "{matrix:?} {opacity}"
            );
        }
    }

    #[test]
    fn a_group_whose_opacity_alone_changed_is_drawn_again() {
        // What an animation of an opacity changes at each frame (M22.4):
        // the group's opacity, its matrix and its items as they were.
        // The items draw otherwise under it, a layer or not, and the
        // frame is a fresh raster's.
        let (w, h) = (48u32, 40u32);
        for layer in [None, Some(LayerReason::WillChange)] {
            let mut backend = test_backend();
            let key = fresh_key();
            let list = |opacity: f32| DisplayList {
                items: vec![
                    white_frame(w as f32, h as f32),
                    DisplayItem::PushGroup {
                        matrix: Matrix::translate(10.0, 10.0, 0.0),
                        opacity,
                        key,
                        layer,
                        mask: None,
                        filters: None,
                    },
                    rect(4.0, 4.0, 10.0, 10.0, Rgba8::rgb(0, 0, 255)),
                    DisplayItem::PopGroup,
                ],
            };
            backend.rasterize(&list(1.0), w, h);
            for opacity in [0.5, 0.2, 1.0, 0.0] {
                let pixels = backend.rasterize(&list(opacity), w, h).to_vec();
                assert!(
                    matches!(backend.redrawn(), Redrawn::Rects(rects) if !rects.is_empty()),
                    "{layer:?} {opacity}: {:?}",
                    backend.redrawn()
                );
                assert_eq!(
                    pixels,
                    test_backend().rasterize(&list(opacity), w, h).to_vec(),
                    "{layer:?} {opacity}"
                );
            }
        }
    }

    #[test]
    fn a_group_drawn_into_another_layer_than_the_last_frames_is_drawn_again() {
        // A fixed box among the document's content cuts it into scrolled
        // groups (M19); one held from a frame that had it comes back with
        // a box that the last frame drew into the first group's layer.
        // The box's items and the groups' states are what they were but
        // for the layer they are drawn into, whose tiles start elsewhere:
        // the box's own layer is resampled into them otherwise, and the
        // frame must be a fresh raster's.
        let (w, h) = (160u32, 120u32);
        let (first, second) = (fresh_key(), fresh_key());
        let (turned, skewed) = (fresh_key(), fresh_key());
        let scrolled = |key: GroupKey, dy: f32| DisplayItem::PushGroup {
            matrix: Matrix::translate(0.0, dy, 0.0),
            opacity: 1.0,
            key,
            layer: Some(LayerReason::Scrolled),
            mask: None,
            filters: None,
        };
        let layer = |key: GroupKey, m: [f32; 16], opacity: f32, text: &str, y: f32| {
            [
                DisplayItem::PushGroup {
                    matrix: Matrix(m),
                    opacity,
                    key,
                    layer: Some(LayerReason::Transformed),
                    mask: None,
                    filters: None,
                },
                DisplayItem::Text {
                    text: text.to_string(),
                    x: 4.0,
                    y,
                    size: 10.0,
                    color: Rgba8::rgb(0, 0, 0),
                    font: Default::default(),
                },
                DisplayItem::PopGroup,
            ]
        };
        let ib = layer(
            turned,
            [
                0.9396926,
                0.34202015,
                0.0,
                0.0,
                -0.34202015,
                0.9396926,
                0.0,
                0.0,
                0.0,
                0.0,
                1.0,
                0.0,
                40.015938,
                4.0583344,
                0.0,
                1.0,
            ],
            0.6,
            "ib",
            119.0,
        );
        let last = layer(
            skewed,
            [
                1.0, 0.0, 0.0, 0.0, 0.17632698, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -23.010666,
                -4.0, 0.0, 1.0,
            ],
            0.3,
            "last",
            130.0,
        );
        let background = white_frame(w as f32, h as f32);
        let held = DisplayList {
            items: vec![scrolled(second, 0.0), DisplayItem::PopGroup],
        };
        let mut items = vec![background.clone(), scrolled(first, -16.0)];
        items.extend(ib.clone());
        items.extend(last.clone());
        items.push(DisplayItem::PopGroup);
        let one = DisplayList { items };
        let mut items = vec![background, scrolled(first, -16.0)];
        items.extend(ib);
        items.extend([DisplayItem::PopGroup, scrolled(second, -16.0)]);
        items.extend(last);
        items.push(DisplayItem::PopGroup);
        let cut = DisplayList { items };
        let mut backend = test_backend();
        for (step, list) in [&held, &one, &cut].into_iter().enumerate() {
            let pixels = backend.rasterize(list, w, h).to_vec();
            assert!(
                pixels == test_backend().rasterize(list, w, h),
                "step {step}: {:?}",
                backend.redrawn()
            );
        }
    }

    #[test]
    fn a_list_given_draws_what_a_list_lent_does() {
        // The engine gives each frame's list to the backend, which keeps
        // it as the last frame's without a copy: the frames, drawn in
        // part from the one before as lists given and lent alternate,
        // are a fresh raster's.
        let (w, h) = (60u32, 40u32);
        let list = |step: u8| DisplayList {
            items: vec![
                white_frame(w as f32, h as f32),
                rect(
                    4.0 + step as f32 * 3.0,
                    6.0,
                    10.0,
                    12.0,
                    Rgba8::rgb(200, step * 20, 40),
                ),
                rect(30.0, 20.0, 8.0, 8.0, Rgba8::rgb(0, 0, 255)),
            ],
        };
        let mut backend = test_backend();
        for step in 0..8 {
            let pixels = if step % 2 == 0 {
                backend.rasterize_owned(list(step), w, h).to_vec()
            } else {
                backend.rasterize(&list(step), w, h).to_vec()
            };
            if step > 0 {
                assert!(
                    matches!(backend.redrawn(), Redrawn::Rects(_)),
                    "{step}: {:?}",
                    backend.redrawn()
                );
            }
            assert_eq!(
                pixels,
                test_backend().rasterize(&list(step), w, h),
                "{step}"
            );
        }
        assert!(backend.rasterize_owned(list(0), 10_000, 10_000).is_empty());
    }

    #[test]
    fn a_scrolled_layer_is_tiles_that_a_scroll_composites_and_time_draws_ahead() {
        // M19.4: a scrolled group is kept as tiles of the rows the
        // raster shows, with the rows a viewport's height either side
        // drawn after the frame while there is time; a scroll by whole
        // pixels composites the tiles, drawing into none while the
        // rows it shows are held, and the frame is a fresh raster's.
        let (w, h) = (40u32, 64u32);
        let mut backend = test_backend();
        let key = fresh_key();
        let list = |scroll: f32| {
            let mut items = vec![
                white_frame(w as f32, h as f32),
                DisplayItem::PushGroup {
                    matrix: Matrix::translate(0.0, -scroll, 0.0),
                    opacity: 1.0,
                    key,
                    layer: Some(LayerReason::Scrolled),
                    mask: None,
                    filters: None,
                },
            ];
            for i in 0..40 {
                let y = i as f32 * 50.0;
                items.push(rect(
                    4.0,
                    y + 2.0,
                    20.0,
                    30.0,
                    Rgba8::rgb(i * 6, 0, 255 - i * 6),
                ));
            }
            items.push(DisplayItem::PopGroup);
            DisplayList { items }
        };
        backend.rasterize(&list(0.0), w, h);
        let layers = backend.layers();
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].reason, LayerReason::Scrolled);
        assert_eq!(layers[0].tiles, 1, "the row the frame shows alone");
        assert_eq!(backend.layered().rasterized, vec![(key, 1)]);
        assert_eq!(backend.layered().prepainted, 0);
        // With no time, nothing is drawn ahead, and the margin's rows
        // wait; with time after the frame, they are drawn.
        assert_eq!(backend.draw_ahead(Instant::now()), 0);
        assert_eq!(backend.layers()[0].tiles, 1);
        let far = Instant::now() + std::time::Duration::from_secs(5);
        let ahead = backend.draw_ahead(far);
        assert!(ahead >= 1);
        assert_eq!(backend.layered().prepainted, ahead);
        assert_eq!(
            backend.layers()[0].tiles,
            1 + ahead,
            "{:?}",
            backend.layers()
        );
        assert_eq!(backend.draw_ahead(far), 0, "the margin is drawn");
        backend.rasterize(&list(0.0), w, h);
        assert!(backend.layered().rasterized.is_empty());
        // A scroll within the rows held, each frame followed by the
        // rows the margin reaches next drawn ahead: composited, nothing
        // drawn into the rows shown.
        let mut prepainted = 0;
        for scroll in [30.0, 100.0, 140.0, 250.0, 300.0] {
            let pixels = backend.rasterize(&list(scroll), w, h).to_vec();
            let layered = backend.layered();
            assert!(layered.rasterized.is_empty(), "{scroll}: {layered:?}");
            assert_eq!(layered.composited, vec![key]);
            prepainted += backend.draw_ahead(far);
            let mut fresh = test_backend();
            assert_eq!(
                pixels,
                fresh.rasterize(&list(scroll), w, h).to_vec(),
                "{scroll}"
            );
        }
        assert!(prepainted >= 1);
        // A scroll far off: the rows it shows, two across a tile's
        // edge, are drawn now, and the rows far behind let go.
        let pixels = backend.rasterize(&list(1500.0), w, h).to_vec();
        assert_eq!(backend.layered().rasterized, vec![(key, 2)]);
        let mut fresh = test_backend();
        assert_eq!(pixels, fresh.rasterize(&list(1500.0), w, h).to_vec());
        assert!(backend.layers()[0].tiles <= 3, "{:?}", backend.layers());
        // A change in the content draws again in the tiles it reaches,
        // and nowhere else: one rectangle's colour, in the row shown.
        let mut changed = list(1500.0);
        changed.items[2 + 30] = rect(4.0, 1502.0, 20.0, 30.0, Rgba8::rgb(0, 255, 0));
        let pixels = backend.rasterize(&changed, w, h).to_vec();
        assert_eq!(backend.layered().rasterized, vec![(key, 1)]);
        assert_eq!(px(&pixels, w as usize, 10, 10), [0, 255, 0, 255]);
        let mut fresh = test_backend();
        assert_eq!(pixels, fresh.rasterize(&changed, w, h).to_vec());
    }

    #[test]
    fn a_scrolled_layers_tiles_drawn_again_from_the_last_are_a_whole_raster() {
        // 2026-12-10: a tile's damaged rectangles are drawn again one by
        // one, not as their union. Random items in a scrolled layer, a
        // few changed, put in or resized a frame, scrolled now and then:
        // each frame is a fresh raster's.
        let (w, h) = (96u32, 80u32);
        let key = fresh_key();
        let list = |content: &[DisplayItem], scroll: f32| {
            let mut items = vec![
                white_frame(w as f32, h as f32),
                DisplayItem::PushGroup {
                    matrix: Matrix::translate(0.0, -scroll, 0.0),
                    opacity: 1.0,
                    key,
                    layer: Some(LayerReason::Scrolled),
                    mask: None,
                    filters: None,
                },
            ];
            items.extend(content.iter().cloned());
            items.push(DisplayItem::PopGroup);
            DisplayList { items }
        };
        for seed in 1..=60u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x51);
            let mut content: Vec<DisplayItem> = (0..60)
                .map(|_| random_item(&mut rng, w as f32, 400.0))
                .collect();
            let mut scroll = rng.coord(0.0, 300.0).round();
            let mut backend = test_backend();
            backend.rasterize(&list(&content, scroll), w, h);
            for step in 0..8 {
                for _ in 0..1 + rng.below(4) {
                    let at = rng.below(content.len());
                    match rng.below(3) {
                        0 => content[at] = random_item(&mut rng, w as f32, 400.0),
                        1 => {
                            if let DisplayItem::Rect { w: rw, h: rh, .. } = &mut content[at] {
                                *rw = (*rw + rng.coord(-8.0, 8.0)).max(0.0);
                                *rh = (*rh + rng.coord(-8.0, 8.0)).max(0.0);
                            }
                        }
                        _ => content.insert(at, random_item(&mut rng, w as f32, 400.0)),
                    }
                }
                if rng.below(3) == 0 {
                    scroll = rng.coord(0.0, 300.0).round();
                }
                let pixels = backend.rasterize(&list(&content, scroll), w, h).to_vec();
                let mut fresh = test_backend();
                assert!(
                    pixels == fresh.rasterize(&list(&content, scroll), w, h).to_vec(),
                    "seed {seed}, step {step}: {:?}",
                    backend.layered()
                );
            }
        }
    }

    #[test]
    fn the_budget_caps_the_layers_and_a_frame_without_room_draws_through() {
        // M19.6: a thousand groups that are layers hold no more than
        // the budget allows, the frame is a fresh raster's all the
        // same, and a budget of nothing keeps no layer at all.
        let (w, h) = (64u32, 64u32);
        let mut items = vec![white_frame(w as f32, h as f32)];
        for i in 0..1000u32 {
            items.push(DisplayItem::PushGroup {
                matrix: Matrix::translate((i % 50) as f32, (i / 50) as f32 * 3.0, 0.0),
                opacity: 1.0,
                key: GroupKey::Document(i),
                layer: Some(LayerReason::WillChange),
                mask: None,
                filters: None,
            });
            items.push(rect(
                0.0,
                0.0,
                6.0,
                6.0,
                Rgba8::rgb((i * 7) as u8, (i * 3) as u8, 9),
            ));
            items.push(DisplayItem::PopGroup);
        }
        let list = DisplayList { items };
        let mut unbounded = test_backend();
        let want = unbounded.rasterize(&list, w, h).to_vec();
        assert_eq!(unbounded.layers().len(), 1000);
        let mut capped = test_backend();
        capped.set_layer_budget(20_000);
        assert_eq!(capped.rasterize(&list, w, h), &want[..]);
        assert!(capped.layer_bytes() <= 20_000, "{}", capped.layer_bytes());
        let held = capped.layers().len();
        assert!(held > 0 && held < 1000, "{held}");
        // The same list again: the same layers held, none let go for
        // another, and the frame the same.
        assert_eq!(capped.rasterize(&list, w, h), &want[..]);
        assert_eq!(capped.layers().len(), held);
        let mut none = test_backend();
        none.set_layer_budget(0);
        assert_eq!(none.rasterize(&list, w, h), &want[..]);
        assert!(none.layers().is_empty());
        assert_eq!(none.layer_bytes(), 0);
    }

    #[test]
    fn the_layer_let_go_is_the_one_used_longest_ago_ties_by_key() {
        // M35.5: by the frame each was last used, before the frame
        // given; ties by the key, not by its name.
        struct Held;
        impl Pixels for Held {
            fn bytes(&self) -> usize {
                10
            }
            fn size(&self) -> (u32, u32) {
                (1, 1)
            }
        }
        let mut layers = Layers::<Held>::new();
        for (key, used) in [(3, 5), (1, 7), (2, 5), (0, 9)] {
            let layer = Layer {
                reason: LayerReason::WillChange,
                items: Vec::new(),
                store: Store::Whole {
                    pixels: Held,
                    origin: (0.0, 0.0),
                    scale: (1.0, 1.0),
                },
                used,
            };
            layers.insert(GroupKey::Document(key), layer);
        }
        let held = |layers: &Layers<Held>| {
            let mut keys: Vec<GroupKey> = layers.held.keys().copied().collect();
            keys.sort();
            keys
        };
        let mut gone = Vec::new();
        loop {
            let before = held(&layers);
            if !layers.evict_oldest(9) {
                break;
            }
            let after = held(&layers);
            gone.extend(before.into_iter().filter(|key| !after.contains(key)));
        }
        let document = GroupKey::Document;
        assert_eq!(gone, [document(2), document(3), document(1)]);
        assert_eq!(held(&layers), [document(0)], "used in the frame");
        assert_eq!(layers.bytes(), 10);
    }

    #[test]
    fn eviction_takes_the_least_recently_used_and_never_a_tile_the_frame_shows() {
        // M19.6: under a budget of two tiles, a scrolled layer keeps
        // the row the frame shows and one more, the one used last; a
        // whole layer used by this frame is never let go for a tile.
        let (w, h) = (16u32, 32u32);
        let key = fresh_key();
        let other = fresh_key();
        let list = |scroll: f32| {
            let mut items = vec![
                white_frame(w as f32, h as f32),
                DisplayItem::PushGroup {
                    matrix: Matrix::translate(0.0, -scroll, 0.0),
                    opacity: 1.0,
                    key,
                    layer: Some(LayerReason::Scrolled),
                    mask: None,
                    filters: None,
                },
            ];
            for i in 0..20 {
                items.push(rect(
                    2.0,
                    i as f32 * 100.0,
                    8.0,
                    8.0,
                    Rgba8::rgb(i * 10, 0, 0),
                ));
            }
            items.push(DisplayItem::PopGroup);
            items.push(DisplayItem::PushGroup {
                matrix: Matrix::translate(8.0, 8.0, 0.0),
                opacity: 1.0,
                key: other,
                layer: Some(LayerReason::WillChange),
                mask: None,
                filters: None,
            });
            items.push(rect(0.0, 0.0, 4.0, 4.0, Rgba8::rgb(0, 0, 255)));
            items.push(DisplayItem::PopGroup);
            DisplayList { items }
        };
        let tile = w as usize * TILE_HEIGHT as usize * 4;
        let mut backend = test_backend();
        backend.set_layer_budget(2 * tile + 1024);
        let far = Instant::now() + std::time::Duration::from_secs(5);
        backend.rasterize(&list(0.0), w, h);
        backend.draw_ahead(far);
        let tiles = |backend: &SoftwareBackend| {
            backend
                .layers()
                .iter()
                .find(|l| l.key == key)
                .map_or(0, |l| l.tiles)
        };
        assert!(tiles(&backend) <= 2, "{:?}", backend.layers());
        assert!(backend.layers().iter().any(|l| l.key == other));
        // Row by row down the content: the budget holds, the frame is
        // right, and the whole layer stays.
        for scroll in [300.0, 600.0, 900.0, 300.0] {
            let pixels = backend.rasterize(&list(scroll), w, h).to_vec();
            backend.draw_ahead(far);
            assert!(backend.layer_bytes() <= 2 * tile + 1024);
            assert!(
                tiles(&backend) >= 1 && tiles(&backend) <= 2,
                "{:?}",
                backend.layers()
            );
            assert!(backend.layers().iter().any(|l| l.key == other));
            let mut fresh = test_backend();
            assert_eq!(
                pixels,
                fresh.rasterize(&list(scroll), w, h).to_vec(),
                "{scroll}"
            );
        }
        // Under a budget below one tile, the scrolled group is drawn
        // through, and the frame is still right.
        backend.set_layer_budget(tile / 2);
        let pixels = backend.rasterize(&list(300.0), w, h).to_vec();
        backend.draw_ahead(far);
        assert_eq!(tiles(&backend), 0);
        let mut fresh = test_backend();
        assert_eq!(pixels, fresh.rasterize(&list(300.0), w, h).to_vec());
    }

    #[test]
    fn a_key_two_groups_share_names_no_layer_and_a_layer_that_comes_or_goes_is_damage() {
        // Two groups under one key are drawn as groups that are no
        // layers, since a layer holds one; and a group that becomes a
        // layer, or stops being one, with a matrix that resamples, is
        // drawn again where it is, as a fresh raster has it.
        let (w, h) = (40u32, 30u32);
        let key = fresh_key();
        let twice = DisplayList {
            items: vec![
                white_frame(w as f32, h as f32),
                DisplayItem::PushGroup {
                    matrix: Matrix::translate(2.0, 2.0, 0.0),
                    opacity: 1.0,
                    key,
                    layer: Some(LayerReason::WillChange),
                    mask: None,
                    filters: None,
                },
                rect(0.0, 0.0, 8.0, 8.0, Rgba8::rgb(255, 0, 0)),
                DisplayItem::PopGroup,
                DisplayItem::PushGroup {
                    matrix: Matrix::translate(20.0, 2.0, 0.0),
                    opacity: 1.0,
                    key,
                    layer: Some(LayerReason::WillChange),
                    mask: None,
                    filters: None,
                },
                rect(0.0, 0.0, 8.0, 8.0, Rgba8::rgb(0, 255, 0)),
                DisplayItem::PopGroup,
            ],
        };
        let mut backend = test_backend();
        let pixels = backend.rasterize(&twice, w, h).to_vec();
        assert_eq!(px(&pixels, w as usize, 5, 5), [255, 0, 0, 255]);
        assert_eq!(px(&pixels, w as usize, 23, 5), [0, 255, 0, 255]);
        assert!(backend.layered().composited.is_empty());
        let fractional = |layer: Option<LayerReason>| DisplayList {
            items: vec![
                white_frame(w as f32, h as f32),
                DisplayItem::PushGroup {
                    matrix: Matrix::translate(2.5, 2.5, 0.0),
                    opacity: 1.0,
                    key,
                    layer,
                    mask: None,
                    filters: None,
                },
                rect(0.0, 0.0, 8.0, 8.0, Rgba8::rgb(255, 0, 0)),
                DisplayItem::PopGroup,
            ],
        };
        let mut backend = test_backend();
        backend.rasterize(&fractional(None), w, h);
        let pixels = backend
            .rasterize(&fractional(Some(LayerReason::WillChange)), w, h)
            .to_vec();
        let mut fresh = test_backend();
        assert_eq!(
            pixels,
            fresh.rasterize(&fractional(Some(LayerReason::WillChange)), w, h)
        );
        let pixels = backend.rasterize(&fractional(None), w, h).to_vec();
        let mut fresh = test_backend();
        assert_eq!(pixels, fresh.rasterize(&fractional(None), w, h));
    }

    #[test]
    fn alignment_matches_the_most_items_in_order_and_tile_rows_hold_the_texels() {
        let items: Vec<DisplayItem> = (0..8)
            .map(|i| rect(i as f32, 0.0, 1.0, 1.0, Rgba8::rgb(i, 0, 0)))
            .collect();
        // Two taken from the start, two added at the end: the six in
        // the middle match.
        let a: Vec<DisplayItem> = items[..6].to_vec();
        let b: Vec<DisplayItem> = items[2..8].to_vec();
        assert_eq!(
            align(&a, &b),
            (2..6).map(|i| (i, i - 2)).collect::<Vec<_>>()
        );
        // One moved from the start to the end: the rest match.
        let mut moved = a.clone();
        let first = moved.remove(0);
        moved.push(first);
        assert_eq!(
            align(&a, &moved),
            (1..6).map(|i| (i, i - 1)).collect::<Vec<_>>()
        );
        assert_eq!(align(&a, &a), (0..6).map(|i| (i, i)).collect::<Vec<_>>());
        assert_eq!(align(&a, &[]), Vec::new());
        // Past the edit limit, the shared start and end, and of the
        // items between, each in both once, a run in order in both: of
        // a list reversed, one or two. (Colours all different:
        // rectangles of one colour are one item resized.)
        let many: Vec<DisplayItem> = (0..MAX_DIFF_EDITS as u32 + 4)
            .map(|i| {
                rect(
                    0.0,
                    i as f32,
                    1.0,
                    1.0,
                    Rgba8::rgb(i as u8, (i >> 8) as u8, 1),
                )
            })
            .collect();
        let mut other = many.clone();
        other.reverse();
        other[0] = many[0].clone();
        let pairs = align(&many, &other);
        assert_eq!(pairs[0], (0, 0));
        assert!(pairs.len() <= 3, "{pairs:?}");
        assert!(pairs.windows(2).all(|p| p[0].0 < p[1].0 && p[0].1 < p[1].1));
        assert!(pairs.iter().all(|&(i, j)| many[i] == other[j]));
        // A grid of one colour: one rectangle recoloured, the last item
        // changed. Every other rectangle is matched with itself, none
        // slid one along onto its neighbour as one resized.
        let cell = |i: usize| rect(i as f32 * 4.0, 0.0, 2.0, 2.0, Rgba8::rgb(0, 0, 0));
        let mut a: Vec<DisplayItem> = (0..8).map(cell).collect();
        a.push(rect(0.0, 9.0, 1.0, 1.0, Rgba8::rgb(1, 2, 3)));
        let mut b = a.clone();
        b[3] = rect(12.0, 0.0, 2.0, 2.0, Rgba8::rgb(9, 9, 9));
        b[8] = rect(0.0, 9.0, 1.0, 1.0, Rgba8::rgb(3, 2, 1));
        let others = |out: &[usize]| {
            (0..9)
                .filter(|k| !out.contains(k))
                .map(|k| (k, k))
                .collect::<Vec<_>>()
        };
        assert_eq!(align(&a, &b), others(&[3, 8]));
        // A rectangle of it resized: matched in the shared start, the
        // pair after it equal, and between two pairs matched.
        let mut grown = a.clone();
        grown[5] = rect(20.0, 0.0, 3.0, 2.5, Rgba8::rgb(0, 0, 0));
        assert_eq!(align(&a, &grown), others(&[]));
        grown[1] = rect(4.0, 0.0, 2.0, 2.0, Rgba8::rgb(9, 9, 9));
        grown[8] = rect(0.0, 9.0, 1.0, 1.0, Rgba8::rgb(3, 2, 1));
        assert_eq!(align(&a, &grown), others(&[1, 8]));
        assert_eq!(tile_rows(0.0, 256.0), 0..=0);
        assert_eq!(tile_rows(0.0, 256.5), 0..=1);
        assert_eq!(tile_rows(-0.5, 10.0), -1..=0);
        assert!(tile_rows(300.0, 300.0).is_empty());
        assert!(tile_rows(10.0, f32::NAN).is_empty());
        assert_eq!(tile_rows(1000.0, 1001.0), 3..=3);
    }
}
