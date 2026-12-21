//! Shadows and blurs (CSS Backgrounds 3 section 7, Filter Effects 1
//! section 13; gap batch E, D52, `docs/design/boxes-colour.md`): the
//! coverage of a box's shadow, worked out once by code both backends
//! share, so that they draw the same pixels.
//!
//! A shadow is its shape's coverage blurred by a Gaussian of standard
//! deviation half the blur radius (section 7.1.1), made as three box
//! blurs along each axis, as the reference browser's raster makes it,
//! then cut to outside the box (an outer shadow) or inside its padding
//! box (an inset one).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use crate::{Clip, Coverage, PixelRect, contours_coverage};
use paint::rounded::RoundedRect;

/// The largest standard deviation a blur is worked out at, in device
/// pixels: past it, the shadow is as soft as it gets, and the work, a
/// region three of them beyond the shape on each side, stays bounded.
pub const MAX_SIGMA: f32 = 256.0;

/// The largest standard deviation a shadow's blur (`box-shadow`,
/// `text-shadow`) is drawn at, in device pixels: the reference's, whose
/// blur mask clamps its device sigma there (Skia's `kMaxBlurDeviceSigma`
/// in `SkBlurMaskFilterImpl.cpp`), a blur radius of 256 at a scale of 1.
/// Past it a shadow is no softer there (2026-12-05: Plex's 512-pixel
/// glow spread twice as far here). A `filter`'s blur keeps
/// [`MAX_SIGMA`].
pub const MAX_SHADOW_SIGMA: f32 = 128.0;

/// The widths of the three box blurs whose succession approximates a
/// Gaussian of standard deviation `sigma` (Kovesi's "fast almost
/// Gaussian filtering"): odd, two sizes, the mean variance `sigma`'s.
pub(crate) fn boxes(sigma: f32) -> [usize; 3] {
    let s = f64::from(sigma);
    let ideal = (12.0 * s * s / 3.0 + 1.0).sqrt();
    let mut lower = ideal.floor() as i64;
    if lower % 2 == 0 {
        lower -= 1;
    }
    let lower = lower.max(1);
    let upper = lower + 2;
    let m = ((12.0 * s * s - 3.0 * (lower * lower) as f64 - 12.0 * lower as f64 - 9.0)
        / (-4.0 * lower as f64 - 4.0))
        .round() as i64;
    [0, 1, 2].map(|i| {
        if (i as i64) < m {
            lower as usize
        } else {
            upper as usize
        }
    })
}

/// One box blur of `width` (odd) along rows, values outside the buffer
/// `pad`.
fn blur_rows(src: &[f32], dst: &mut [f32], w: usize, h: usize, width: usize, pad: f32) {
    let r = width / 2;
    let scale = 1.0 / width as f32;
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let at = |i: isize| -> f32 {
            if i < 0 || i as usize >= w {
                pad
            } else {
                row[i as usize]
            }
        };
        let mut sum: f32 = (-(r as isize)..=r as isize).map(at).sum();
        for x in 0..w {
            dst[y * w + x] = sum * scale;
            sum += at(x as isize + r as isize + 1) - at(x as isize - r as isize);
        }
    }
}

/// [`blur_rows`] along columns.
fn blur_columns(src: &[f32], dst: &mut [f32], w: usize, h: usize, width: usize, pad: f32) {
    let r = width / 2;
    let scale = 1.0 / width as f32;
    for x in 0..w {
        let at = |i: isize| -> f32 {
            if i < 0 || i as usize >= h {
                pad
            } else {
                src[i as usize * w + x]
            }
        };
        let mut sum: f32 = (-(r as isize)..=r as isize).map(at).sum();
        for y in 0..h {
            dst[y * w + x] = sum * scale;
            sum += at(y as isize + r as isize + 1) - at(y as isize - r as isize);
        }
    }
}

/// `values`, `w` by `h`, blurred in place by a Gaussian of standard
/// deviation `sigma`, what lies outside them taken as `pad`.
pub(crate) fn gaussian(values: &mut [f32], w: usize, h: usize, sigma: f32, pad: f32) {
    if sigma <= 0.0 || w == 0 || h == 0 {
        return;
    }
    #[cfg(test)]
    BLURRED.with(|blurred| blurred.set(blurred.get() + w * h));
    let mut other = vec![0.0f32; values.len()];
    for width in boxes(sigma.min(MAX_SIGMA)) {
        if width <= 1 {
            continue;
        }
        blur_rows(values, &mut other, w, h, width, pad);
        blur_columns(&other, values, w, h, width, pad);
    }
}

/// How far from a value [`gaussian`] of `sigma` reads the values it is
/// worked out from, across and down: its boxes' half widths, each pass
/// reading that far past the last. A filter's region is grown by
/// [`reach`] for it, which is never less (the tests hold it).
#[cfg(test)]
pub(crate) fn reads(sigma: f32) -> usize {
    if sigma <= 0.0 {
        return 0;
    }
    boxes(sigma.min(MAX_SIGMA))
        .iter()
        .filter(|&&width| width > 1)
        .map(|width| width / 2)
        .sum()
}

/// How far a blur of `sigma` reaches: three standard deviations, whole.
pub(crate) fn reach(sigma: f32) -> f32 {
    (3.0 * sigma.clamp(0.0, MAX_SIGMA)).ceil()
}

/// `r` moved by `(dx, dy)`.
fn moved(r: &RoundedRect, dx: f32, dy: f32) -> RoundedRect {
    let mut out = *r;
    out.rect.x += dx;
    out.rect.y += dy;
    out
}

/// The coverage of `shape` in a `w` by `h` buffer whose origin is at
/// `(x0, y0)`.
fn shape_values(shape: &RoundedRect, x0: f32, y0: f32, w: usize, h: usize) -> Vec<f32> {
    let mut values = vec![0.0f32; w * h];
    let local = moved(shape, -x0, -y0);
    let clip = Clip::new(0.0, 0.0, w as f32, h as f32);
    if let Some(c) = contours_coverage(&[local.contour()], clip, (w as u32, h as u32)) {
        for row in 0..c.height {
            for col in 0..c.width {
                let (x, y) = (c.x0 as usize + col, c.y0 as usize + row);
                values[y * w + x] = c.values[row * c.width + col];
            }
        }
    }
    values
}

/// The most pixels a shadow is worked out whole over to be kept: past
/// it (a page-sized box's), only what shows is worked out, each draw.
const WHOLE_MOST: usize = 4 << 20;

/// The most a shadow kept whole may cost over working out what shows of
/// it, its blur's reach around: past it, only what shows is worked out
/// (2026-12-06: a `0 0 0 999px` spread around a word, two thousand
/// pixels square, was worked out whole for a frame 64 high, and the
/// pipeline fuzz target timed out).
const KEEP_OVER_SHOWN: f64 = 4.0;

/// The most coverage values the kept shadows hold, the process's threads'
/// together (the renderer's, and the GPU service's where it draws
/// shadows): past it they are all let go (64 MiB of them).
const KEPT_MOST: usize = 16 << 20;

/// A shadow as kept: its shape and box, moved to the whole's origin,
/// their bits; its blur's; and whether it is inset.
type Key = ([u32; 26], bool);

/// The shadows worked out whole in this process, by their [`Key`], and
/// the values they hold.
#[derive(Default)]
struct Kept {
    shadows: HashMap<Key, Option<Arc<Coverage>>>,
    values: usize,
    /// How often each was worked out, for the tests.
    #[cfg(test)]
    worked: HashMap<Key, usize>,
}

static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Mutex::default);

#[cfg(test)]
thread_local! {
    /// The pixels this thread's shadows were worked out over, for the
    /// tests of what a shadow costs.
    static WORKED_PIXELS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn kept() -> std::sync::MutexGuard<'static, Kept> {
    KEPT.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
thread_local! {
    /// How many values were blurred on this thread, for the tests.
    static BLURRED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn key(shape: &RoundedRect, boxed: &RoundedRect, sigma: f32, inset: bool) -> Key {
    let mut bits = [0u32; 26];
    let mut at = 0;
    for r in [shape, boxed] {
        for v in [r.rect.x, r.rect.y, r.rect.w, r.rect.h] {
            bits[at] = v.to_bits();
            at += 1;
        }
        for (h, v) in r.radii {
            bits[at] = h.to_bits();
            bits[at + 1] = v.to_bits();
            at += 2;
        }
    }
    bits[at] = sigma.to_bits();
    (bits, inset)
}

/// The coverage of a shadow in a `size` raster, under `clip`: `shape`,
/// in raster coordinates, blurred by `sigma` device pixels and cut to
/// outside `boxed` (an outer shadow) or, `inset`, its hole blurred and
/// cut to inside `boxed`. `None` where nothing shows.
///
/// It is worked out whole, everywhere it shows, about the pixel its
/// reach starts at, and kept: the same shadow drawn again, at another
/// whole pixel or frame (a page's like cards), is cut from it to what
/// shows (2026-12-05: Plex spent 29 s of a 33 s load blurring its
/// cards' shadows again at each frame). One too large to keep is
/// worked out where it shows alone.
pub(crate) fn shadow_coverage(
    shape: &RoundedRect,
    sigma: f32,
    inset: bool,
    boxed: &RoundedRect,
    clip: Clip,
    size: (u32, u32),
) -> Option<Coverage> {
    let sigma = sigma.clamp(0.0, MAX_SHADOW_SIGMA);
    let e = reach(sigma);
    let frame = PixelRect {
        x0: 0,
        y0: 0,
        x1: size.0,
        y1: size.1,
    };
    let visible = clip.pixels(size.0, size.1)?.intersect(frame)?;
    // What shows: around the shape as far as the blur reaches, or inside
    // the box for an inset shadow.
    let around = if inset { boxed.rect } else { shape.rect };
    let pad = if inset { 0.0 } else { e };
    let (x0, y0) = ((around.x - pad).floor(), (around.y - pad).floor());
    let (x1, y1) = (
        (around.x + around.w + pad).ceil(),
        (around.y + around.h + pad).ceil(),
    );
    let (sw, sh) = (x1 - x0, y1 - y0);
    if !(sw >= 1.0 && sh >= 1.0) {
        return None;
    }
    let shows = PixelRect::around(around.x - pad, around.y - pad, x1, y1, size.0, size.1)?
        .intersect(visible)?;
    // Kept whole only where that saves a blur, and costs not much more
    // than what shows; an unblurred shadow is its shape, cut, as cheap
    // to work out again as to cut from a kept one.
    let reach_around = |n: u32| f64::from(n) + 2.0 * f64::from(e);
    let shown = reach_around(shows.x1 - shows.x0) * reach_around(shows.y1 - shows.y0);
    let whole_area = f64::from(sw) * f64::from(sh);
    if sigma > 0.0 && whole_area <= WHOLE_MOST as f64 && whole_area <= KEEP_OVER_SHOWN * shown {
        let shape = moved(shape, -x0, -y0);
        let boxed = moved(boxed, -x0, -y0);
        let whole = PixelRect::new(0, 0, sw as i64, sh as i64)?;
        let key = key(&shape, &boxed, sigma, inset);
        let found = kept().shadows.get(&key).cloned();
        let whole = match found {
            Some(whole) => whole,
            None => {
                let made = worked_out(&shape, sigma, inset, &boxed, whole).map(Arc::new);
                let mut store = kept();
                let values = made.as_ref().map_or(0, |c| c.values.len());
                if store.values + values > KEPT_MOST {
                    store.shadows.clear();
                    store.values = 0;
                }
                store.values += values;
                #[cfg(test)]
                {
                    *store.worked.entry(key).or_default() += 1;
                }
                store.shadows.insert(key, made.clone());
                made
            }
        };
        let whole: Arc<Coverage> = whole?;
        return cut(&whole, x0 as i64, y0 as i64, visible);
    }
    worked_out(shape, sigma, inset, boxed, shows)
}

/// [`worked_out`] for a wide blur: the shape's coverage on a grid whose
/// step is the blur over [`COARSE_STEPS`], each cell's the mean of its
/// pixels', blurred there, and read back at each pixel's centre between
/// the four cells around it; the box cut pixel by pixel.
fn worked_out_coarse(
    shape: &RoundedRect,
    sigma: f32,
    inset: bool,
    boxed: &RoundedRect,
    shows: PixelRect,
) -> Option<Coverage> {
    let e = reach(sigma);
    let step = (sigma / COARSE_STEPS).floor().max(1.0);
    let (wx0, wy0) = (shows.x0 as f32 - e, shows.y0 as f32 - e);
    let (sw, sh) = (
        (shows.x1 - shows.x0) as usize,
        (shows.y1 - shows.y0) as usize,
    );
    // The grid over the work (what shows and the reach beyond), a cell
    // more each way for the reading between cells.
    let (cw, ch) = (
        ((sw as f32 + 2.0 * e) / step).ceil() as usize + 2,
        ((sh as f32 + 2.0 * e) / step).ceil() as usize + 2,
    );
    let local = scaled(&moved(shape, -wx0, -wy0), 1.0 / step);
    let mut cells = shape_values(&local, 0.0, 0.0, cw, ch);
    if inset {
        for v in &mut cells {
            *v = 1.0 - *v;
        }
    }
    gaussian(
        &mut cells,
        cw,
        ch,
        sigma / step,
        if inset { 1.0 } else { 0.0 },
    );
    let cut = shape_values(boxed, shows.x0 as f32, shows.y0 as f32, sw, sh);
    let at = |x: f32, y: f32| {
        // The cell centres around `(x, y)`, in cells.
        let (u, v) = ((x / step - 0.5).max(0.0), (y / step - 0.5).max(0.0));
        let (i, j) = (u.floor() as usize, v.floor() as usize);
        let (fu, fv) = (u - u.floor(), v - v.floor());
        let cell = |i: usize, j: usize| cells[j.min(ch - 1) * cw + i.min(cw - 1)];
        let top = cell(i, j) * (1.0 - fu) + cell(i + 1, j) * fu;
        let bottom = cell(i, j + 1) * (1.0 - fu) + cell(i + 1, j + 1) * fu;
        top * (1.0 - fv) + bottom * fv
    };
    let mut out = vec![0.0f32; sw * sh];
    let mut any = false;
    for row in 0..sh {
        for col in 0..sw {
            // The pixel's centre in the work's coordinates.
            let (x, y) = (col as f32 + e + 0.5, row as f32 + e + 0.5);
            let box_cover = cut[row * sw + col];
            let keep = if inset { box_cover } else { 1.0 - box_cover };
            // Under the box (an outer shadow) or outside it (an inset
            // one) nothing shows: not read between the cells (a page's
            // glow behind its content, 2026-12-07: Plex's load spent a
            // seventh of its time reading it there at each draw).
            if keep == 0.0 {
                continue;
            }
            let v = at(x, y).clamp(0.0, 1.0) * keep;
            any |= v > 0.0;
            out[row * sw + col] = v;
        }
    }
    any.then_some(Coverage {
        x0: i64::from(shows.x0),
        y0: i64::from(shows.y0),
        width: sw,
        height: sh,
        values: out,
    })
}

/// The part of `whole`, moved by `(dx, dy)`, within `visible`; `None`
/// where none of it shows.
fn cut(whole: &Coverage, dx: i64, dy: i64, visible: PixelRect) -> Option<Coverage> {
    let (gx0, gy0) = (whole.x0 + dx, whole.y0 + dy);
    let x0 = gx0.max(i64::from(visible.x0));
    let y0 = gy0.max(i64::from(visible.y0));
    let x1 = (gx0 + whole.width as i64).min(i64::from(visible.x1));
    let y1 = (gy0 + whole.height as i64).min(i64::from(visible.y1));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let mut values = Vec::with_capacity(w * h);
    for row in 0..h {
        let from = (y0 - gy0) as usize + row;
        let start = from * whole.width + (x0 - gx0) as usize;
        values.extend_from_slice(&whole.values[start..start + w]);
    }
    values.iter().any(|&v| v > 0.0).then_some(Coverage {
        x0,
        y0,
        width: w,
        height: h,
        values,
    })
}

/// From this blur up, a shadow is worked out on a coarser grid: a blur
/// that wide leaves nothing finer than the grid's steps (2026-12-05:
/// Plex's two glows, 512-pixel blurs over the page, took ~490 ms a
/// frame worked out pixel by pixel).
const COARSE_SIGMA: f32 = 16.0;

/// The blur, in the coarse grid's steps, a coarse shadow is worked out
/// at: its grid's step is the blur over this, whole.
const COARSE_STEPS: f32 = 8.0;

/// `r` scaled by `f` about the origin.
fn scaled(r: &RoundedRect, f: f32) -> RoundedRect {
    RoundedRect {
        rect: paint::Rect {
            x: r.rect.x * f,
            y: r.rect.y * f,
            w: r.rect.w * f,
            h: r.rect.h * f,
        },
        radii: r.radii.map(|(h, v)| (h * f, v * f)),
    }
}

/// The shadow's coverage over the pixels `shows`: worked out with the
/// blur's reach beyond them, so that each holds what the whole would.
fn worked_out(
    shape: &RoundedRect,
    sigma: f32,
    inset: bool,
    boxed: &RoundedRect,
    shows: PixelRect,
) -> Option<Coverage> {
    #[cfg(test)]
    WORKED_PIXELS
        .with(|n| n.set(n.get() + (shows.x1 - shows.x0) as usize * (shows.y1 - shows.y0) as usize));
    if sigma >= COARSE_SIGMA {
        return worked_out_coarse(shape, sigma, inset, boxed, shows);
    }
    let e = reach(sigma);
    // The work: what shows, and the blur's reach beyond it.
    let (wx0, wy0) = (shows.x0 as f32 - e, shows.y0 as f32 - e);
    let (w, h) = (
        (shows.x1 - shows.x0) as usize + 2 * e as usize,
        (shows.y1 - shows.y0) as usize + 2 * e as usize,
    );
    let mut values = shape_values(shape, wx0, wy0, w, h);
    if inset {
        for v in &mut values {
            *v = 1.0 - *v;
        }
    }
    gaussian(&mut values, w, h, sigma, if inset { 1.0 } else { 0.0 });
    let cut = shape_values(boxed, wx0, wy0, w, h);
    let (sw, sh) = (
        (shows.x1 - shows.x0) as usize,
        (shows.y1 - shows.y0) as usize,
    );
    let mut out = vec![0.0f32; sw * sh];
    let mut any = false;
    for row in 0..sh {
        for col in 0..sw {
            let at = (row + e as usize) * w + col + e as usize;
            let box_cover = cut[at];
            let v = values[at].clamp(0.0, 1.0) * if inset { box_cover } else { 1.0 - box_cover };
            any |= v > 0.0;
            out[row * sw + col] = v;
        }
    }
    any.then_some(Coverage {
        x0: i64::from(shows.x0),
        y0: i64::from(shows.y0),
        width: sw,
        height: sh,
        values: out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_spread_is_worked_out_where_it_shows() {
        // The pipeline fuzz target's timeout (2026-12-06): `0 0 0 999px`
        // around a word, drawn in a frame 800 by 64, blurred or not. It
        // is worked out over what shows and its blur's reach, not over
        // its two thousand pixels square.
        let rect = |x: f32, y: f32, w: f32, h: f32| RoundedRect {
            rect: paint::Rect { x, y, w, h },
            radii: [(0.0, 0.0); 4],
        };
        let boxed = rect(8.0, 8.0, 9.5, 18.0);
        let shape = rect(8.0 - 999.0, 8.0 - 999.0, 9.5 + 1998.0, 18.0 + 1998.0);
        for sigma in [0.0f32, 2.0] {
            let before = WORKED_PIXELS.with(std::cell::Cell::get);
            let clip = Clip::new(0.0, 0.0, 800.0, 64.0);
            let got = shadow_coverage(&shape, sigma, false, &boxed, clip, (800, 64));
            let worked = WORKED_PIXELS.with(std::cell::Cell::get) - before;
            assert!(got.is_some(), "{sigma}: it shows");
            let reach = 2 * reach(sigma) as usize;
            assert!(
                worked <= (800 + reach) * (64 + reach),
                "{sigma}: worked out over {worked} pixels"
            );
        }
        // An unblurred one, all of it showing, is not kept: worked out
        // again, it costs what cutting a kept one would.
        let (small, small_box) = (rect(10.25, 10.0, 20.0, 20.0), rect(12.25, 12.0, 16.0, 16.0));
        let clip = Clip::new(0.0, 0.0, 100.0, 100.0);
        assert!(shadow_coverage(&small, 0.0, false, &small_box, clip, (100, 100)).is_some());
        let e = reach(0.0);
        let (x0, y0) = ((10.25 - e).floor(), (10.0 - e).floor());
        let key = key(
            &moved(&small, -x0, -y0),
            &moved(&small_box, -x0, -y0),
            0.0,
            false,
        );
        assert!(!kept().worked.contains_key(&key), "kept");
    }

    #[test]
    fn three_boxes_have_the_gaussians_variance() {
        for sigma in [0.5f32, 1.0, 2.0, 5.0, 12.5, 40.0] {
            let b = boxes(sigma);
            let variance: f64 = b.iter().map(|&w| ((w * w) as f64 - 1.0) / 12.0).sum();
            assert!(b.iter().all(|w| w % 2 == 1), "{b:?}");
            assert!(
                (variance.sqrt() - f64::from(sigma)).abs() < 0.6,
                "{sigma}: {b:?} {}",
                variance.sqrt()
            );
        }
    }

    #[test]
    fn a_blur_keeps_its_total_and_spreads_an_edge() {
        let (w, h) = (40usize, 1usize);
        let mut v: Vec<f32> = (0..w).map(|x| if x < 20 { 1.0 } else { 0.0 }).collect();
        let before: f32 = v.iter().sum();
        gaussian(&mut v, w, h, 3.0, 0.0);
        // Rows alone here, the columns of one row padded with zero: the
        // total shrinks by the columns' share, a third at each pass.
        assert!(v[19] > 0.0 && v[19] < 1.0 && v[20] > 0.0);
        assert!(v[0] < before);
        // A wide buffer padded with what it holds keeps its values.
        let mut flat = vec![1.0f32; 64];
        gaussian(&mut flat, 8, 8, 2.0, 1.0);
        assert!(flat.iter().all(|v| (v - 1.0).abs() < 1e-5));
    }

    #[test]
    fn an_outer_shadow_shows_outside_the_box_alone() {
        let r = |x: f32, y: f32, w: f32, h: f32| RoundedRect {
            rect: paint::Rect { x, y, w, h },
            radii: [(0.0, 0.0); 4],
        };
        let boxed = r(20.0, 20.0, 40.0, 40.0);
        let shape = r(25.0, 25.0, 40.0, 40.0);
        let c = shadow_coverage(
            &shape,
            2.0,
            false,
            &boxed,
            Clip::new(0.0, 0.0, 100.0, 100.0),
            (100, 100),
        )
        .expect("a shadow");
        let at = |x: i64, y: i64| c.values[((y - c.y0) as usize) * c.width + (x - c.x0) as usize];
        assert_eq!(at(40, 40), 0.0, "under the box");
        assert!(at(62, 40) > 0.9, "beside it, in the shadow");
        assert!(at(66, 40) > 0.0 && at(66, 40) < 0.6, "its blurred edge");
        assert!(c.x0 >= 0 && c.x0 + c.width as i64 <= 100);
        // An inset one inside the box alone.
        let shape = r(30.0, 30.0, 30.0, 30.0);
        let c = shadow_coverage(
            &shape,
            0.0,
            true,
            &boxed,
            Clip::new(0.0, 0.0, 100.0, 100.0),
            (100, 100),
        )
        .expect("a shadow");
        let at = |x: i64, y: i64| c.values[((y - c.y0) as usize) * c.width + (x - c.x0) as usize];
        assert_eq!(at(25, 40), 1.0);
        assert_eq!(at(45, 45), 0.0);
        assert!(c.x0 >= 20 && c.x0 + c.width as i64 <= 60);
    }

    /// A shadow kept whole and cut to what shows has, pixel for pixel,
    /// what working it out where it shows gives, wherever it is drawn:
    /// at another whole pixel, under a clip; outer and inset, at
    /// fractional positions.
    #[test]
    fn a_kept_shadow_cut_to_what_shows_is_the_one_worked_out_there() {
        let r = |x: f32, y: f32, w: f32, h: f32, radius: f32| RoundedRect {
            rect: paint::Rect { x, y, w, h },
            radii: [(radius, radius); 4],
        };
        for (inset, sigma) in [(false, 3.5f32), (false, 0.0), (true, 2.0), (false, 9.0)] {
            for (x, y) in [(40.0f32, 30.0f32), (41.0, 77.0), (40.25, 30.5)] {
                let boxed = r(x, y, 60.0, 40.0, 6.0);
                let shape = r(x + 2.0, y + 4.0, 60.0, 40.0, 6.0);
                for (all, clip) in [
                    (true, Clip::new(0.0, 0.0, 200.0, 200.0)),
                    (false, Clip::new(20.0, 10.0, 150.0, 95.0)),
                ] {
                    let got = shadow_coverage(&shape, sigma, inset, &boxed, clip, (200, 200));
                    let visible = clip.pixels(200, 200).unwrap();
                    let around = if inset { boxed.rect } else { shape.rect };
                    let pad = if inset { 0.0 } else { reach(sigma) };
                    let shows = PixelRect::around(
                        around.x - pad,
                        around.y - pad,
                        (around.x + around.w + pad).ceil(),
                        (around.y + around.h + pad).ceil(),
                        200,
                        200,
                    )
                    .and_then(|s| s.intersect(visible));
                    let want = shows.and_then(|s| worked_out(&shape, sigma, inset, &boxed, s));
                    let read = |c: &Option<Coverage>| {
                        c.as_ref()
                            .map(|c| (c.x0, c.y0, c.width, c.height, c.values.clone()))
                    };
                    // Cut where the clip cuts the reach, the whole has the
                    // shape beyond it that the part leaves out: equal
                    // where the clip takes all of it.
                    if all {
                        assert_eq!(read(&got), read(&want), "{inset} {sigma} at {x},{y}");
                    } else {
                        let (g, w) = (got.unwrap(), want.unwrap());
                        assert_eq!(
                            (g.x0, g.y0, g.width, g.height),
                            (w.x0, w.y0, w.width, w.height)
                        );
                    }
                }
            }
        }
    }

    /// Like shadows, drawn at other whole pixels and again at each frame,
    /// are worked out once.
    #[test]
    fn like_shadows_are_worked_out_once() {
        // Of a size no other test draws, so that their shadows, kept in
        // the same process, do not count.
        let r = |x: f32, y: f32| RoundedRect {
            rect: paint::Rect {
                x,
                y,
                w: 31.0,
                h: 19.0,
            },
            radii: [(4.0, 4.0); 4],
        };
        let key_of = |x: f32, y: f32| {
            let e = reach(4.0);
            let (x0, y0) = ((x - e).floor(), (y + 2.0 - e).floor());
            key(
                &moved(&r(x, y + 2.0), -x0, -y0),
                &moved(&r(x, y), -x0, -y0),
                4.0,
                false,
            )
        };
        for frame in 0..3 {
            for card in 0..40 {
                let (x, y) = (
                    10.0 + 35.0 * (card % 10) as f32,
                    10.0 + 25.0 * (card / 10) as f32,
                );
                let c = shadow_coverage(
                    &r(x, y + 2.0),
                    4.0,
                    false,
                    &r(x, y),
                    Clip::new(0.0, 0.0, 400.0, 200.0),
                    (400, 200),
                );
                assert!(c.is_some(), "frame {frame}, card {card}");
            }
        }
        // One kept for all, worked out once: each draw after found it.
        let store = kept();
        assert_eq!(key_of(10.0, 10.0), key_of(45.0, 35.0));
        assert_eq!(store.worked.get(&key_of(10.0, 10.0)), Some(&1));
    }

    /// A wide blur worked out on the coarse grid stays within a hundredth
    /// of the one worked out pixel by pixel, outer and inset, rounded
    /// and square, and the grid's work is a fraction of the pixels'.
    #[test]
    fn a_wide_blur_on_the_coarse_grid_is_the_fine_ones_within_a_hundredth() {
        let r = |x: f32, y: f32, w: f32, h: f32, radius: f32| RoundedRect {
            rect: paint::Rect { x, y, w, h },
            radii: [(radius, radius); 4],
        };
        for (inset, sigma, radius) in [
            (false, 16.0f32, 0.0f32),
            (false, 24.0, 12.0),
            (true, 20.0, 8.0),
        ] {
            let boxed = r(150.5, 140.0, 200.0, 120.0, radius);
            let shape = r(155.5, 150.0, 200.0, 120.0, radius);
            let around = if inset { boxed.rect } else { shape.rect };
            let pad = if inset { 0.0 } else { reach(sigma) };
            let shows = PixelRect::around(
                around.x - pad,
                around.y - pad,
                (around.x + around.w + pad).ceil(),
                (around.y + around.h + pad).ceil(),
                600,
                600,
            )
            .unwrap();
            let coarse = worked_out_coarse(&shape, sigma, inset, &boxed, shows).unwrap();
            // The fine one: the same arithmetic, its grid the pixels.
            let fine = {
                let e = reach(sigma);
                let (wx0, wy0) = (shows.x0 as f32 - e, shows.y0 as f32 - e);
                let (sw, sh) = (
                    (shows.x1 - shows.x0) as usize,
                    (shows.y1 - shows.y0) as usize,
                );
                let (w, h) = (sw + 2 * e as usize, sh + 2 * e as usize);
                let mut values = shape_values(&shape, wx0, wy0, w, h);
                if inset {
                    for v in &mut values {
                        *v = 1.0 - *v;
                    }
                }
                gaussian(&mut values, w, h, sigma, if inset { 1.0 } else { 0.0 });
                let cut = shape_values(&boxed, wx0, wy0, w, h);
                let mut out = vec![0.0f32; sw * sh];
                for row in 0..sh {
                    for col in 0..sw {
                        let at = (row + e as usize) * w + col + e as usize;
                        let c = cut[at];
                        out[row * sw + col] =
                            values[at].clamp(0.0, 1.0) * if inset { c } else { 1.0 - c };
                    }
                }
                out
            };
            let worst = coarse
                .values
                .iter()
                .zip(&fine)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(worst < 0.01, "{inset} {sigma} {radius}: {worst}");
        }
    }

    /// A glow of the widest blur over a page-sized box (Plex's) blurs a
    /// grid, not every pixel: under a hundredth of the values the pixels
    /// would be.
    #[test]
    fn a_wide_glow_blurs_a_coarse_grid() {
        let page = RoundedRect {
            rect: paint::Rect {
                x: 0.0,
                y: 0.0,
                w: 1280.0,
                h: 3000.0,
            },
            radii: [(0.0, 0.0); 4],
        };
        let before = BLURRED.with(|blurred| blurred.get());
        let c = shadow_coverage(
            &page,
            MAX_SIGMA,
            false,
            &page,
            Clip::new(0.0, 0.0, 1280.0, 800.0),
            (1280, 800),
        );
        assert!(
            c.is_none(),
            "an outer glow under its box shows nowhere in it"
        );
        let blurred = BLURRED.with(|blurred| blurred.get()) - before;
        let e = reach(MAX_SIGMA) as usize;
        let fine = (1280 + 2 * e) * (800 + 2 * e);
        assert!(blurred > 0 && blurred * 100 < fine, "{blurred} of {fine}");
    }

    /// Two blurs of the same reach on the same shape are kept apart: each
    /// drawn is its own.
    #[test]
    fn blurs_of_one_reach_are_kept_apart() {
        let r = |x: f32, y: f32| RoundedRect {
            rect: paint::Rect {
                x,
                y,
                w: 37.0,
                h: 23.0,
            },
            radii: [(3.0, 3.0); 4],
        };
        // Of one reach, and three boxes not alike.
        assert_eq!(reach(2.01), reach(2.31));
        assert_ne!(boxes(2.01), boxes(2.31));
        let clip = Clip::new(0.0, 0.0, 120.0, 120.0);
        let draw = |sigma: f32| {
            shadow_coverage(
                &r(40.0, 42.0),
                sigma,
                false,
                &r(40.0, 40.0),
                clip,
                (120, 120),
            )
            .unwrap()
            .values
        };
        let (a, b) = (draw(2.01), draw(2.31));
        assert_ne!(a, b);
        assert_eq!(draw(2.01), a);
    }

    /// A shadow's blur past the reference's largest is drawn at it: the
    /// same pixels as at 128, and softer below it.
    #[test]
    fn a_shadows_blur_is_no_softer_past_the_references_largest() {
        let r = |w: f32, h: f32| RoundedRect {
            rect: paint::Rect {
                x: 600.0,
                y: 300.0,
                w,
                h,
            },
            radii: [(0.0, 0.0); 4],
        };
        let clip = Clip::new(0.0, 0.0, 1600.0, 900.0);
        let draw = |sigma: f32| {
            shadow_coverage(
                &r(200.0, 100.0),
                sigma,
                false,
                &r(150.0, 80.0),
                clip,
                (1600, 900),
            )
            .map(|c| (c.x0, c.y0, c.width, c.height, c.values))
        };
        assert_eq!(draw(256.0), draw(MAX_SHADOW_SIGMA));
        assert_eq!(draw(1000.0), draw(MAX_SHADOW_SIGMA));
        assert_ne!(draw(64.0), draw(MAX_SHADOW_SIGMA));
    }
}
