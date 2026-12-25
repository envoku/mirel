//! SVG render trees, invalidation, rasterization and retained prefix caching.
use super::*;

impl Engine {
    /// The render tree of the outer `<svg>` `node` for a viewport `size`
    /// CSS pixels big (M32), as the document and its styles stand: built
    /// again when either has changed, or the size.
    pub(super) fn svg_tree(&mut self, node: NodeId, size: (f32, f32)) -> Option<Arc<svg::Tree>> {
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
    pub(super) fn svg_trees(&mut self, wanted: &[(NodeId, (f32, f32))]) {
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
    pub(super) fn svgs_touched(&mut self, nodes: impl IntoIterator<Item = NodeId>) {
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
    pub(super) fn svgs_changed(&mut self, changes: &[Change]) {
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
    pub(super) fn svg_pixels(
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
    pub(super) fn let_go_svg_prefixes(&mut self, keep: NodeId, most: usize) {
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
}
