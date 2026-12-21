//! Drawing a render tree through a 2D canvas (SVG 2 section 13): each
//! group under its transform, one with an opacity below 1 drawn into a
//! layer of its own and composited at it, as the reference browser
//! does; each shape's fill and stroke in `paint-order`.

use std::sync::{Arc, Mutex};

use canvas::{Canvas, FillRule, Matrix, Path, Source};

use crate::tree::{Clip, Group, Item, Paint, Shape, Tree};
use crate::{MAX_SVG_LAYER_PIXELS, MAX_SVG_LAYERS};

/// Draws `tree` on `canvas`, its viewport's CSS pixels mapped to the
/// canvas's by `base` (a scale for the pixels it lands on, a
/// translation for where it lands).
pub fn draw(tree: &Tree, canvas: &mut Canvas, base: &Matrix) {
    draw_within(tree, canvas, base, MAX_SVG_LAYER_PIXELS);
}

/// A drawing as it stood after the first `count` children of its
/// tree's root ([`draw_keeping`]): a tree whose first `count` are the
/// same is drawn from it, the rest alone ([`draw_after`]; 2026-12-10,
/// GitHub: two illustrations drawn whole at every frame, one stroke of
/// 80 ms among them, for eight squares fading at their end).
#[derive(Debug, Clone)]
pub struct Prefix {
    /// The root's children drawn.
    pub count: usize,
    /// The pixels the layers took drawing them, against the bounds.
    layer_pixels: u64,
    /// The canvas's bytes then ([`Canvas::bytes`]).
    pixels: Arc<[u8]>,
}

impl Prefix {
    /// The bytes it keeps.
    pub fn len(&self) -> usize {
        self.pixels.len()
    }

    /// Whether it keeps none.
    pub fn is_empty(&self) -> bool {
        self.pixels.is_empty()
    }
}

/// The first of the root's children where `new` differs from `old`,
/// drawn by the same `base`: `Some(0)` where the trees' sizes or the
/// root's own transform, opacity or clip differ, `None` where nothing
/// does.
pub fn first_change(old: &Tree, new: &Tree) -> Option<usize> {
    let (was, is) = (&old.root, &new.root);
    if old.width != new.width
        || old.height != new.height
        || was.node != is.node
        || was.transform != is.transform
        || was.opacity != is.opacity
        || was.clip != is.clip
    {
        return Some(0);
    }
    match was
        .children
        .iter()
        .zip(&is.children)
        .position(|(a, b)| a != b)
    {
        Some(at) => Some(at),
        None if was.children.len() != is.children.len() => {
            Some(was.children.len().min(is.children.len()))
        }
        None => None,
    }
}

/// The root's matrix under `base`, where its children draw straight on
/// the canvas, one by one, as [`draw`] draws them: a root drawn whole
/// in a layer (an opacity below 1), clipped, or not drawn has none.
fn plain_root(tree: &Tree, base: &Matrix) -> Option<Matrix> {
    let root = &tree.root;
    let ctm = base.then(&root.transform);
    (root.opacity >= 1.0 && root.clip.is_none() && ctm.is_finite()).then_some(ctm)
}

/// What [`draw_with`] did: whether it drew from the prefix it was
/// given, and the prefix it kept, if it kept one.
#[derive(Debug)]
pub struct Drawn {
    /// Drawn from the prefix given, the root's children after it alone.
    pub from: bool,
    /// The drawing as it stood after the root's first `keep` children.
    pub kept: Option<Prefix>,
}

/// [`draw`] on `canvas`, a new one of the drawing's size: from `from`,
/// where given, the drawing of a tree whose root's first `from.count`
/// children are `tree`'s, by the same `base` on a canvas of the same
/// size, the rest of the children drawn on it alone; and, where `keep`
/// comes after where it started, the drawing kept as it stood after
/// the first `keep`. Where the root is not drawn child by child (an
/// opacity below 1, a clip), drawn whole, nothing kept.
pub fn draw_with(
    tree: &Tree,
    canvas: &mut Canvas,
    base: &Matrix,
    from: Option<&Prefix>,
    keep: usize,
) -> Drawn {
    draw_with_within(tree, canvas, base, from, keep, MAX_SVG_LAYER_PIXELS)
}

/// [`draw_with`], its layers taking at most `budget` pixels.
pub(crate) fn draw_with_within(
    tree: &Tree,
    canvas: &mut Canvas,
    base: &Matrix,
    from: Option<&Prefix>,
    keep: usize,
    budget: u64,
) -> Drawn {
    let children = &tree.root.children;
    let Some(ctm) = plain_root(tree, base) else {
        draw_within(tree, canvas, base, budget);
        return Drawn {
            from: false,
            kept: None,
        };
    };
    let mut drawer = Drawer {
        base: *base,
        layer_pixels: 0,
        budget,
    };
    let mut start = 0;
    if let Some(from) = from.filter(|from| from.count <= children.len())
        && canvas.set_bytes(&from.pixels)
    {
        start = from.count;
        drawer.layer_pixels = from.layer_pixels;
    }
    let keep = Some(keep).filter(|&keep| keep > start && keep <= children.len());
    let mut kept = None;
    for (at, item) in children.iter().enumerate().skip(start) {
        if Some(at) == keep {
            kept = canvas.bytes().map(|bytes| Prefix {
                count: at,
                layer_pixels: drawer.layer_pixels,
                pixels: Arc::from(bytes),
            });
        }
        drawer.item(item, canvas, &ctm, 1.0, 0);
    }
    if keep == Some(children.len()) {
        kept = canvas.bytes().map(|bytes| Prefix {
            count: children.len(),
            layer_pixels: drawer.layer_pixels,
            pixels: Arc::from(bytes),
        });
    }
    Drawn {
        from: start > 0,
        kept,
    }
}

/// [`draw`], its layers taking at most `budget` pixels.
pub(crate) fn draw_within(tree: &Tree, canvas: &mut Canvas, base: &Matrix, budget: u64) {
    let mut drawer = Drawer {
        base: *base,
        layer_pixels: 0,
        budget,
    };
    drawer.group(&tree.root, canvas, base, 1.0, 0);
}

struct Drawer {
    base: Matrix,
    /// The pixels layers took so far, against `budget`.
    layer_pixels: u64,
    /// The most pixels layers take ([`MAX_SVG_LAYER_PIXELS`]).
    budget: u64,
}

impl Drawer {
    fn group(
        &mut self,
        group: &Group,
        canvas: &mut Canvas,
        ctm: &Matrix,
        alpha: f64,
        depth: usize,
    ) {
        let ctm = ctm.then(&group.transform);
        if group.opacity <= 0.0 || alpha <= 0.0 || !ctm.is_finite() {
            return;
        }
        if let Some(clip) = &group.clip {
            canvas.save();
            canvas.state_mut().transform = ctm;
            match clip {
                Clip::Rect([x, y, w, h]) => {
                    let mut rect = Path::new();
                    rect.rect(*x, *y, *w, *h, &Matrix::IDENTITY);
                    canvas.clip(Some(&rect), FillRule::Winding);
                }
                Clip::Paths(paths) => canvas.clip_union(paths),
            }
            self.content(group, canvas, &ctm, alpha, depth);
            canvas.restore();
        } else {
            self.content(group, canvas, &ctm, alpha, depth);
        }
    }

    /// A group's children under `ctm`, its own transform taken: in a
    /// layer composited at its opacity, or past the bounds each at it.
    fn content(
        &mut self,
        group: &Group,
        canvas: &mut Canvas,
        ctm: &Matrix,
        alpha: f64,
        depth: usize,
    ) {
        let ctm = *ctm;
        let area = u64::from(canvas.width()) * u64::from(canvas.height());
        let layered = group.opacity < 1.0
            && depth < MAX_SVG_LAYERS
            && self.layer_pixels + area <= self.budget;
        if !layered {
            // Past the bounds, the opacity goes to each child, recorded.
            for item in &group.children {
                self.item(item, canvas, &ctm, alpha * group.opacity, depth);
            }
            return;
        }
        self.layer_pixels += area;
        let mut layer = Canvas::new(canvas.width(), canvas.height(), false);
        for item in &group.children {
            self.item(item, &mut layer, &ctm, 1.0, depth + 1);
        }
        composite(canvas, &layer, alpha * group.opacity);
    }

    fn item(&mut self, item: &Item, canvas: &mut Canvas, ctm: &Matrix, alpha: f64, depth: usize) {
        match item {
            Item::Group(group) => self.group(group, canvas, ctm, alpha, depth),
            Item::Shape(shape) => self.shape(shape, canvas, ctm, alpha * shape.opacity),
        }
    }

    fn shape(&self, shape: &Shape, canvas: &mut Canvas, ctm: &Matrix, alpha: f64) {
        if alpha <= 0.0 {
            return;
        }
        canvas.save();
        canvas.state_mut().transform = *ctm;
        canvas.state_mut().anti_alias = shape.anti_alias;
        let fill = |canvas: &mut Canvas| {
            if let Some(fill) = &shape.fill {
                let state = canvas.state_mut();
                set_paint(&mut state.fill, &fill.paint, None);
                state.set_global_alpha(alpha * fill.opacity);
                if state.global_alpha > 0.0 {
                    canvas.fill(Some(&shape.path), fill.rule);
                }
            }
        };
        let stroke = |canvas: &mut Canvas| {
            let Some(stroke) = &shape.stroke else {
                return;
            };
            let state = canvas.state_mut();
            state.set_global_alpha(alpha * stroke.opacity);
            state.set_line_width(stroke.width);
            state.line_cap = stroke.cap;
            state.line_join = stroke.join;
            state.set_miter_limit(stroke.miter_limit);
            state.dash.set(&stroke.dashes);
            state.dash.offset = stroke.offset;
            if state.global_alpha <= 0.0 {
                return;
            }
            if stroke.non_scaling {
                // Traced where the drawing is placed: the path taken
                // there, the transforms within it left out, a gradient
                // kept where it was.
                let Some(inverse) = self.base.invert() else {
                    return;
                };
                let host = inverse.then(ctm);
                let state = canvas.state_mut();
                set_paint(&mut state.stroke, &stroke.paint, Some(&host));
                state.transform = self.base;
                canvas.stroke(Some(&shape.path.transformed(&host)));
            } else {
                set_paint(&mut canvas.state_mut().stroke, &stroke.paint, None);
                canvas.stroke(Some(&shape.path));
            }
        };
        if shape.stroke_first {
            stroke(canvas);
            fill(canvas);
        } else {
            fill(canvas);
            stroke(canvas);
        }
        canvas.restore();
    }
}

/// `paint` as the canvas paints with it; a gradient's coordinates
/// mapped by `within` first, where the path is.
fn set_paint(slot: &mut canvas::Paint, paint: &Paint, within: Option<&Matrix>) {
    *slot = match paint {
        Paint::Color(color) => canvas::Paint::Color(*color),
        Paint::Gradient(gradient) => {
            let mut gradient = gradient.clone();
            if let Some(m) = within {
                gradient.transform = m.then(&gradient.transform);
            }
            canvas::Paint::Gradient(Arc::new(Mutex::new(gradient)))
        }
    };
}

/// `layer`, a canvas of `canvas`'s size, composited on it at `alpha`.
fn composite(canvas: &mut Canvas, layer: &Canvas, alpha: f64) {
    let Some(bytes) = layer.bytes() else {
        return;
    };
    let source = Source {
        pixels: Arc::from(bytes),
        width: layer.width(),
        height: layer.height(),
        origin_clean: true,
    };
    canvas.save();
    let state = canvas.state_mut();
    state.transform = Matrix::IDENTITY;
    state.set_global_alpha(alpha);
    state.image_smoothing = false;
    let (w, h) = (f64::from(layer.width()), f64::from(layer.height()));
    canvas.draw_image(&source, None, [0.0, 0.0, w, h]);
    canvas.restore();
}
