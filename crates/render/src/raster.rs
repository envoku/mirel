//! Software raster primitives, coverage, filters, masks and compositing.
use super::*;

/// Fills `outer` less `inner`, which lies inside it, with `color`,
/// anti-aliased as one shape (M19): the two rectangles as one path
/// filled even-odd, so that a pixel at a corner of the band takes the
/// share of it the band covers, once. A rectangle whose edges lie on
/// whole pixels is filled as [`DisplayItem::Rect`] fills it, pixel for
/// pixel.
pub(super) fn fill_band(pixmap: &mut tiny_skia::Pixmap, outer: Clip, inner: Clip, color: &Rgba8) {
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
pub(super) fn fill_polygon(
    pixmap: &mut tiny_skia::Pixmap,
    points: &[(f32, f32)],
    color: &Rgba8,
    clip: Clip,
) {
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
pub(super) fn fill_polygon_by_area(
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
pub(super) fn fill_contours_by_area(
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
pub(super) fn blend_coverage(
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
pub(super) struct Coverage {
    pub(super) x0: i64,
    pub(super) y0: i64,
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) values: Vec<f32>,
}

/// A fingerprint of a group's `filters` and `mask`, 0 for neither: the
/// bits of their numbers hashed.
pub(super) fn effects_key(filters: Option<&[FilterOp]>, mask: Option<&RoundedRect>) -> u64 {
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
pub(super) fn apply_filters(
    scratch: &mut tiny_skia::Pixmap,
    ops: &[FilterOp],
    (sx, sy): (f32, f32),
) {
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
pub(super) fn fill_shadow(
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
pub(super) fn shadow_item_coverage(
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
pub(super) fn mapped_mask(mask: &RoundedRect, base: &Matrix) -> Option<RoundedRect> {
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
pub(super) fn apply_mask(
    scratch: &mut tiny_skia::Pixmap,
    mask: Option<&RoundedRect>,
    base: &Matrix,
) {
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
pub(super) fn contours_coverage(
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
pub(super) fn clip_polygon(points: &[(f32, f32)], clip: Clip) -> Vec<(f32, f32)> {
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
pub(super) fn resample(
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
pub(super) fn rounded(v: f32) -> u8 {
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
pub(super) trait Texels {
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
pub(super) struct Tiled<'a> {
    pub(super) rows: &'a BTreeMap<i32, Tile<tiny_skia::Pixmap>>,
    pub(super) left: i32,
    pub(super) width: u32,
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
pub(super) fn composite_pixmap(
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
pub(super) fn blit(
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
pub(super) fn blit_mask(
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
