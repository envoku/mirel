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

mod damage;
/// The PDF a document prints to (M20.4): its pages' rasters as images.
pub mod pdf;
mod software;
pub(crate) use damage::group_scratch;
use damage::{
    Entry, Shift, bounds, copy_pixels, damaged, entries, extent, filter_spread, merge, moved_by,
    reach, reach_at, scratch_read, shift_pixels,
};
mod raster;
#[cfg(test)]
use damage::{align, increasing};
#[cfg(any(test, feature = "gpu"))]
use raster::clip_polygon;
#[cfg(test)]
use raster::rounded;
#[cfg(feature = "gpu")]
use raster::shadow_item_coverage;
pub(crate) use raster::text_shadow_coverage;
#[cfg(feature = "gpu")]
pub(crate) use raster::tint_matrix;
use raster::{
    Coverage, Tiled, apply_filters, apply_mask, blend_coverage, blit, blit_mask, composite_pixmap,
    contours_coverage, effects_key, fill_band, fill_contours_by_area, fill_polygon,
    fill_polygon_by_area, fill_shadow, mapped_mask, resample,
};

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

/// How many edits apart two lists may be for [`damage::align`] to match their
/// items one by one (M19): past this many, the items between their
/// shared start and end are all taken as changed, which is right if
/// more than it need be, and the cost of looking stays bounded.
const MAX_DIFF_EDITS: usize = 512;

/// How far along the other list [`damage::align`] looks for a rectangle
/// [`damage::resized`] among the items left out between two pairs matched.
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

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
