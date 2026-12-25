//! Style resolution, cached restyles and document layout.
use super::*;

impl Engine {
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
    pub(super) fn media(&self, viewport: (u32, u32)) -> Media {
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
    pub(super) fn css_size(&self, width: u32, height: u32) -> (u32, u32) {
        let css = |v: u32| (v as f32 / self.scale).round() as u32;
        (css(width), css(height))
    }

    /// The document cascaded whole for `viewport`, its animations and
    /// transitions kept in `animations`: as a change of style from
    /// `before`, the styles it replaces, when there are some (M22.1).
    pub(super) fn cascade(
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
    pub(super) fn cached_styles(&mut self) -> &Styles {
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
    pub(super) fn lay_out(&mut self, viewport_width: f32) {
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
}
