//! Viewport and element scrolling, touch panning, snap events and scroll goals.
use super::*;

impl Engine {
    /// Whether the viewport (`None`) or a scroll container is at the
    /// offset it was going to, no touch pans it, and, for one that snaps,
    /// no snap its last scroll is due is still to be made.
    pub(super) fn at_rest(&self, scroller: scroll_state::Scroller) -> bool {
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
    pub(super) fn snap_events(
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
    pub(super) fn fire_snap_event(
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
    pub(super) fn snap_scrolls(&mut self, width: f32) {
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
    pub(super) fn settle_scroll_states(&mut self, width: f32) {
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
    pub(super) fn settle_scrolls(&mut self) {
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
    pub(super) fn advance(&mut self, elapsed: Duration) -> bool {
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
    pub(super) fn viewport_takes_user_scrolls(&mut self) -> bool {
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
    pub(super) fn scroll_targets(&self, scroller: Option<NodeId>) -> (f32, f32) {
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
    pub(super) fn note_relative_scroll(&mut self, scroller: Option<NodeId>, before: (f32, f32)) {
        self.note_scroll(scroller, before, true);
    }

    /// [`Engine::note_relative_scroll`] of a scroll that is `relative`,
    /// or of an absolute one by a key, Home or End, which its snap goes
    /// in the direction of but `scroll-state(scrolled)` does not read.
    pub(super) fn note_scroll(
        &mut self,
        scroller: Option<NodeId>,
        before: (f32, f32),
        relative: bool,
    ) {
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
    pub(super) fn element_scroll_range_x(&mut self, node: NodeId) -> (f32, f32) {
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
    pub(super) fn snap_way(&mut self, scroller: scroll_state::Scroller, kind: i8) {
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

    /// Scrolls to the goal of a navigation within the document shown at
    /// once, when a frame has given it a viewport, as HTML's "scroll to
    /// the fragment" and "restore persisted state" do within the
    /// navigation: what runs before the next frame (its `popstate` and
    /// `hashchange`) reads the position. The next frames apply it again
    /// until the load is over.
    pub(super) fn scroll_now(&mut self) {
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
    pub(super) fn scroll_to_goal(&mut self, goal: &ScrollGoal) {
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
    pub(super) fn reveal(&mut self, node: NodeId, how: Reveal) {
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
