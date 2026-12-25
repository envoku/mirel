//! Display-list bounds, scratch regions, damage and matching retained items.
use super::*;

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
pub(super) fn extent(text: &mut GlyphCache, item: &DisplayItem, state: &State) -> Option<Clip> {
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
pub(super) fn filter_spread(ops: &[FilterOp], composed: &Matrix) -> f32 {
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
pub(super) fn scratch_read(shown: Clip, filters: Option<&[FilterOp]>, composed: &Matrix) -> Clip {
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
pub(super) fn bounds(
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
pub(super) fn reach(text: &mut GlyphCache, items: &[DisplayItem]) -> Option<Clip> {
    reach_at(text, items, (1.0, 1.0))
}

/// How far `items` reach drawn at `scale`, in their own coordinates so
/// scaled (M19): [`reach`] through the scale, under which text is
/// rasterized at the size the scale makes.
pub(super) fn reach_at(
    text: &mut GlyphCache,
    items: &[DisplayItem],
    (sx, sy): (f32, f32),
) -> Option<Clip> {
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
pub(super) fn damaged(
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
pub(super) fn resized(a: &DisplayItem, b: &DisplayItem) -> bool {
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
pub(super) fn align(a: &[DisplayItem], b: &[DisplayItem]) -> Vec<(usize, usize)> {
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
pub(super) fn increasing(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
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
pub(super) struct Shift {
    pub(super) region: PixelRect,
    pub(super) dx: i64,
    pub(super) dy: i64,
}

/// One entry of a list's top level, outside every group: an item, or a
/// group, by the indices of its [`DisplayItem::PushGroup`] and of the
/// [`DisplayItem::PopGroup`] that ends it, or the list's end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Entry {
    Item(usize),
    Group(usize, usize),
}

/// The entries of `items`' top level, in order; an unmatched
/// [`DisplayItem::PopGroup`] is an item, as a raster ignores it.
pub(super) fn entries(items: &[DisplayItem]) -> Vec<Entry> {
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
pub(super) fn moved_by(was: &Matrix, now: &Matrix) -> Option<(i64, i64)> {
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
pub(super) fn shift_pixels(pixmap: &mut tiny_skia::Pixmap, Shift { region, dx, dy }: Shift) {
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
pub(super) fn merge(mut rects: Vec<PixelRect>) -> Vec<PixelRect> {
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
pub(super) fn copy_pixels(from: &tiny_skia::Pixmap, to: &mut tiny_skia::Pixmap, rect: PixelRect) {
    let row = from.width() as usize * 4;
    let (x0, x1) = (rect.x0 as usize * 4, rect.x1 as usize * 4);
    for y in rect.y0 as usize..rect.y1 as usize {
        let span = y * row + x0..y * row + x1;
        to.data_mut()[span.clone()].copy_from_slice(&from.data()[span]);
    }
}
