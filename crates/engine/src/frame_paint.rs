//! Frame rasterization, damage accounting and animation timeline measurements.
use super::*;

impl Engine {
    /// Adds what the raster just drawn anew to the damage the session has
    /// not taken: its rectangles' rows, or not known when it drew the
    /// frame whole, moved its pixels for a scroll, or is another size.
    fn note_frame_damage(&mut self, width: u32, height: u32) {
        let known =
            self.frame_damage_size == (width, height) && self.backend.layered().moved.is_none();
        self.frame_damage_size = (width, height);
        self.frame_damage = match (self.frame_damage.take(), self.backend.redrawn()) {
            (Some(mut rows), render::Redrawn::Rects(rects)) if known => {
                rows.extend(rects.iter().map(|r| (r.y0, r.y1.min(height))));
                Some(rows)
            }
            _ => None,
        };
    }

    /// [`Engine::frame_at`], with the rows of the frame its rasters drew
    /// anew since the frame given before, `[from, to)` each, or `None`
    /// when that is not known: a frame drawn whole, scrolled or resized,
    /// or the inspector's highlight over it.
    pub fn frame_with_damage(
        &mut self,
        width: u32,
        height: u32,
        time: FrameTime,
    ) -> (&[u8], Option<view::RowDamage>) {
        if self.highlighted.is_some() {
            self.frame_damage = None;
            return (self.frame_at(width, height, time), None);
        }
        let drawn = !self.frame_at(width, height, time).is_empty();
        let damage = self.frame_damage.replace(Vec::new());
        if !drawn {
            return (&[], damage);
        }
        (self.backend.last_frame(), damage)
    }

    /// What the last frame's raster drew anew (M13.3): the whole frame,
    /// or the rectangles where its display list differed from the
    /// frame's before — none when it did not.
    pub fn redrawn(&self) -> &render::Redrawn {
        self.backend.redrawn()
    }

    /// What the last frame did with the layers (M19): which groups it
    /// composited from a layer, which layers it drew into and how many
    /// tiles it drew ahead of a scroll.
    pub fn layered(&self) -> render::Layered {
        self.backend.layered()
    }

    /// The layers the backend holds (M19), in a fixed order: the
    /// compositing note's policy, as the backend decided it for the
    /// last frame, with what each costs.
    pub fn layers(&self) -> Vec<render::LayerInfo> {
        self.backend.layers()
    }

    /// Which rasterizer the session draws on (M19.3).
    pub fn backend(&self) -> Backend {
        self.backend.backend()
    }

    /// How many bytes of layer pixmaps the backend holds (M19.6).
    pub fn layer_bytes(&self) -> usize {
        self.backend.layer_bytes()
    }

    /// Measures the shown document's progress-based timelines in its
    /// layout, when it has one, at the scroll offsets shown (D75): each
    /// one's scroll container, how far it is scrolled and its ranges;
    /// one that cannot be measured is inactive. Without a layout they
    /// keep what they had.
    fn measure_timelines(&mut self) {
        dom::hook!("engine::measure_timelines");
        let kinds = self.shown.animations.get_mut().progress_timelines();
        if kinds.is_empty() {
            return;
        }
        let Some(cached) = self.shown.layout.as_ref() else {
            return;
        };
        let offsets = paint::Offsets {
            y: self
                .shown
                .element_scroll
                .iter()
                .map(|(node, scroll)| (*node, scroll.y))
                .collect(),
            x: self
                .shown
                .element_scroll
                .iter()
                .map(|(node, scroll)| (*node, scroll.x))
                .collect(),
            viewport_x: self.shown.scroll_x,
        };
        let scene = timelines::Scene {
            document: &self.shown.document,
            styles: self.shown.styled.as_ref().map(|cached| &cached.styles),
            layout: &cached.layout,
            viewport: (self.viewport.0 as f32, self.viewport.1 as f32),
            scroll: (self.shown.scroll_y, self.shown.scroll_x),
            offsets: &offsets,
        };
        let measured: Vec<(usize, Option<style::animation::Measured>)> = kinds
            .iter()
            .map(|(index, kind)| (*index, scene.measure(kind)))
            .collect();
        let animations = self.shown.animations.get_mut();
        let mut moved = false;
        for (index, measured) in measured {
            moved |= animations.set_measured(index, measured);
        }
        // A timeline that moved changes what its animations show, and
        // their finished states: a frame is wanted to take them.
        if moved {
            self.changed = true;
        }
    }

    /// The scroll offsets of the frame: the viewport's and each scroll
    /// container's, rounded to whole pixels (M19), since a composited
    /// scroll is snapped to the pixel grid as the reference browser
    /// snaps it; the animation keeps its fraction. Hit testing and the
    /// display list read the same offsets.
    /// The offsets across are in the same [`paint::Offsets`], the
    /// viewport's with them.
    pub(super) fn drawn_offsets(&self) -> (f32, paint::Offsets) {
        let scrolls = &self.shown.element_scroll;
        let offsets = paint::Offsets {
            y: scrolls
                .iter()
                .map(|(node, scroll)| (*node, scroll.y.round()))
                .collect(),
            x: scrolls
                .iter()
                .filter(|(_, scroll)| scroll.x != 0.0)
                .map(|(node, scroll)| (*node, scroll.x.round()))
                .collect(),
            viewport_x: self.shown.scroll_x.round(),
        };
        (self.shown.scroll_y.round(), offsets)
    }

    /// Draws the frame for `time` (M13.4): the scroll animations are
    /// advanced to `time.now` — by the time since the last frame drawn
    /// while one ran, or by one frame of [`FRAME_BUDGET`] for one begun
    /// since — the document's timeline moves to `time.now` less the time
    /// of the first frame drawn for a time while it was shown, its
    /// origin (M22.3), and the frame is drawn as [`Engine::frame`] draws
    /// it, overrunning when it ends past `time.deadline`. The pixels are
    /// lent out until the next frame; [`Engine::frame_stats`] says what
    /// it took. What it shows is a function of the document, the
    /// viewport, the scroll inputs and the times passed in.
    pub fn frame_at(&mut self, width: u32, height: u32, time: FrameTime) -> &[u8] {
        let wanted = self.frame_wanted_by();
        if wanted == 0 {
            self.frame_causes_before[FRAME_CAUSES.len()] += 1;
        }
        for (at, count) in self
            .frame_causes_before
            .iter_mut()
            .take(FRAME_CAUSES.len())
            .enumerate()
        {
            *count += u64::from(wanted >> at & 1);
        }
        if self.pointer.is_some() && (self.changed || self.animating()) {
            self.update_hover();
        }
        // The timeline moves before the frame's callbacks run, so that
        // what they read of the animations is at the frame's time (HTML's
        // "update animations and send events" comes first).
        // A document whose scripts run has its timeline at its time
        // origin, so that `document.timeline.currentTime` is the frame
        // callbacks' time (Web Animations 1 section 4.2.1, D75); another
        // at its first frame's.
        let origin = match self.timeline_origin() {
            Some(origin) => origin,
            None => *self.shown.timeline_origin.insert(time.now),
        };
        let timeline = time.now.saturating_sub(origin).as_secs_f64();
        self.shown.animations.get_mut().set_time(timeline);
        // The progress-based timelines, from the last frame's layout at
        // the scroll offsets now (Scroll-driven Animations 1 section 2.1).
        self.measure_timelines();
        let scripts_began = Instant::now();
        self.update_the_rendering(width, height, time.now);
        let scripts = scripts_began.elapsed();
        if self.animating() {
            let elapsed = self
                .animation_clock
                .map_or(FRAME_BUDGET, |then| time.now.saturating_sub(then));
            self.advance(elapsed);
        }
        self.animation_clock = self.animating().then_some(time.now);
        // The frames drawn into it are drawn for its time (M33.2).
        self.drawing_at = Some(time);
        let budget = time.deadline.saturating_sub(time.now);
        let mut empty = self.draw(width, height, budget).is_empty();
        // An element of `content-visibility: auto` met for the first time
        // is found relevant or not as drawn, at its scroll offsets, and
        // drawn again so before the observers look (gap batch H).
        if self.first_relevance() {
            empty = self.draw(width, height, budget).is_empty();
        }
        // A frame that drew nothing (past the cap) took nothing.
        if !empty {
            self.stats.scripts = scripts;
        }
        // Laid out: the resize and intersection observers' turn (gap
        // batch A, D45), their callbacks' changes the next frame's; then
        // which `content-visibility: auto` elements are relevant to the
        // user (gap batch H), their changes the next frame's too.
        self.observe_layout(time.now);
        self.release_lazy_images();
        self.update_relevance();
        // The focus fixup ends the rendering update, after the animation
        // frame callbacks and the observers (HTML section 8.1.7.3).
        self.focus_fixup();
        self.drawing_at = None;
        if empty {
            return &[];
        }
        // The inspector's highlight over it (M36.2).
        if self.highlighted.is_some() && self.overlaid(width, height).is_some() {
            return &self.overlay;
        }
        self.backend.last_frame()
    }

    /// Renders the current document into an RGBA8 framebuffer for a
    /// `width` x `height` viewport at the current scroll offset, with
    /// the scrollbar when the document is taller than the viewport. A
    /// viewport over `render::MAX_FRAME_PIXELS` gets an empty buffer
    /// rather than an allocation the machine cannot make. No animation
    /// is advanced, and the timeline keeps its time: [`Engine::tick`]
    /// moves them for a caller without a clock, and [`Engine::frame_at`]
    /// draws by time; the animations waiting for a frame start at the
    /// timeline's time. The frame overruns past [`FRAME_BUDGET`].
    ///
    /// A pure function of (document, stylesheets, size, scroll): no
    /// platform state, no side effects outside the caches.
    pub fn frame(&mut self, width: u32, height: u32) -> Vec<u8> {
        self.draw(width, height, FRAME_BUDGET).to_vec()
    }

    /// The viewport's size before a frame is drawn at it (M25): the
    /// window's size a page's scripts read, and its media queries match,
    /// while it loads. Each frame sets it to the size it is drawn at.
    pub fn set_viewport(&mut self, width: u32, height: u32) {
        self.viewport = (width, height);
    }

    /// What the last frame took, stage by stage (M13.4).
    pub fn frame_stats(&self) -> FrameStats {
        self.stats
    }

    /// Draws a frame and times its stages, overrunning past `budget`.
    pub(super) fn draw(&mut self, width: u32, height: u32, budget: Duration) -> &[u8] {
        let _paint = phases::enter(phases::Phase::Paint);
        let start = Instant::now();
        // The document's first frame (2026-11-20, `chrome.loadTimes()`).
        if self.shown.scripts.navigation_timing().first_paint.is_none() {
            let now = self.now();
            self.shown.scripts.navigation_timing().first_paint = Some(now);
        }
        let wanted = self.frame_wanted_by();
        self.frames_drawn += 1;
        if wanted == 0 {
            self.frame_causes[FRAME_CAUSES.len()] += 1;
        }
        for (at, count) in self
            .frame_causes
            .iter_mut()
            .take(FRAME_CAUSES.len())
            .enumerate()
        {
            *count += u64::from(wanted >> at & 1);
        }
        if width as u64 * height as u64 > render::MAX_FRAME_PIXELS {
            self.stats = FrameStats::default();
            return &[];
        }
        self.changed = false;
        self.shown.scripts.take_canvases_changed();
        self.sync_media();
        // Drawn in device pixels, laid out in CSS pixels (M32.4).
        let (device_width, device_height) = (width, height);
        let (width, height) = self.css_size(width, height);
        self.viewport = (width, height);
        // The frame's animations (M22.3): those made since the last frame
        // start at its time, and the elements whose animations give
        // something new at it are restyled with the document's changes;
        // those the style stage makes start at its time too.
        let reduced = self.preferences.reduced_motion;
        let animations = self.shown.animations.get_mut();
        if !animations.is_empty() {
            animations.start_pending();
            // Under reduced motion what plays is at its end (D76).
            animations.set_reduced_motion(reduced);
            if reduced {
                animations.update_timelines();
            }
            let moved = animations.sample();
            self.shown.animated.extend(moved);
        }
        // A frame the animations alone want, with no other change, whose
        // restyle reaches nothing in view, before and after, shows the
        // last frame's pixels again (the site sweep: a spinner nobody
        // sees, drawn at every frame).
        let animation_only = 1
            << FRAME_CAUSES
                .iter()
                .position(|c| *c == "animation")
                .unwrap_or(0);
        let unseen = (wanted == animation_only
            && self.shown.pending.is_empty()
            && self.shown.layout.is_some()
            && self.last_drawn.is_some()
            && self.goal.is_none())
        .then(|| self.unseen_targets())
        .flatten()
        .filter(|targets| {
            let known = self.unseen_last.as_ref().is_some_and(|(last, runs, at)| {
                last == targets && *runs == self.layout_runs && self.last_drawn.as_ref() == Some(at)
            });
            known || self.unseen(targets)
        });
        // The measure lays the document out, restyle and all, before the
        // layouts are counted: a verdict known without it lays it out
        // here, so that the frame stands as one measured would.
        if unseen.is_some() {
            self.layout(width as f32);
        }
        let layouts_before = self.layout_runs;
        self.cached_styles();
        let animations = self.shown.animations.get_mut();
        animations.styles_seen();
        animations.start_pending();
        // What the restyle changed, a timing a script set or an
        // animation it started, is sampled for its events as well, so
        // that they are queued with this frame's, as the reference
        // browser's next update of its animations finds them (M26.11).
        // The values are the restyle's already.
        let _ = animations.sample();
        self.events = animations.take_events();
        if self.scripts_run() {
            self.pending_events.extend(self.events.iter().cloned());
        }
        let style_time = start.elapsed();
        let stage = Instant::now();
        self.layout(width as f32);
        let layout_time = stage.elapsed();
        // What the next frame's animations see of the scroll containers:
        // this layout's (section 2.1, the timelines' snapshot).
        self.measure_timelines();
        // The document may be shorter at this width than where the
        // offset was; so may a scroll container's content.
        let max = self.max_scroll();
        self.shown.scroll_target = self.shown.scroll_target.clamp(0.0, max);
        self.shown.scroll_y = self.shown.scroll_y.clamp(0.0, max);
        if self.shown.scroll_x != 0.0 || self.shown.scroll_target_x != 0.0 {
            let max = self.max_scroll_x();
            self.shown.scroll_target_x = self.shown.scroll_target_x.clamp(0.0, max);
            self.shown.scroll_x = self.shown.scroll_x.clamp(0.0, max);
        }
        let mut elements = std::mem::take(&mut self.shown.element_scroll);
        {
            let layout = self.layout(width as f32);
            for (node, scroll) in elements.iter_mut() {
                let fragment = fragment_of(&layout.roots, *node);
                // A box no longer a scroll container keeps its offset, as
                // the reference browser keeps it, for when it is one
                // again (a scroll timeline then finds it where it was);
                // nothing draws or scrolls by it meanwhile.
                if fragment.is_some_and(|f| !f.clips() || !f.style.overflow().scrolls()) {
                    continue;
                }
                let max = fragment.map_or(0.0, Fragment::max_scroll);
                scroll.target = scroll.target.clamp(0.0, max);
                scroll.y = scroll.y.clamp(0.0, max);
                if scroll.x != 0.0 || scroll.target_x != 0.0 {
                    let (min, max) = fragment.map_or((0.0, 0.0), geometry::scroll_range_x);
                    scroll.target_x = scroll.target_x.clamp(min, max);
                    scroll.x = scroll.x.clamp(min, max);
                }
            }
        }
        self.shown.element_scroll = elements;
        if let Some(goal) = self.goal.clone() {
            // Applied before painting, so that no frame shows the
            // document elsewhere first, and again at each frame until
            // the document's load is over, since a late stylesheet can
            // move what it scrolls to.
            self.scroll_to_goal(&goal);
            if self.shown.page.settled() {
                self.goal = None;
            }
        }
        // The scroll containers that snap rest on their snap positions,
        // and the scroll-state queries answer as the offsets now stand.
        self.snap_scrolls(width as f32);
        self.settle_scroll_states(width as f32);
        let (scroll_y, offsets) = self.drawn_offsets();
        let drawn_at = self.drawn_at((device_width, device_height), scroll_y);
        if let Some(targets) = unseen
            && self.layout_runs == layouts_before
            && self.last_drawn.as_ref() == Some(&drawn_at)
            && self.backend.last_frame().len() == device_width as usize * device_height as usize * 4
            && self.unseen(&targets)
        {
            self.frames_unpainted += 1;
            self.unseen_last = Some((targets, self.layout_runs, drawn_at));
            let total = start.elapsed();
            self.stats = FrameStats {
                style: style_time,
                layout: layout_time,
                paint: Duration::ZERO,
                raster: Duration::ZERO,
                total,
                overran: total > budget,
                scripts: Duration::ZERO,
            };
            return self.backend.last_frame();
        }
        self.last_drawn = Some(drawn_at);
        self.unseen_last = None;
        let stage = Instant::now();
        let viewport = Viewport {
            width: width as f32,
            height: height as f32,
            scroll_y,
        };
        let scrollbar = self.scrollbar();
        let across = self.scrollbar_across();
        self.layout(width as f32);
        // The custom highlights over its text (gap batch H).
        let overlays = self.highlight_overlays(viewport, &offsets);
        let layout = &self.shown.layout.as_ref().expect("just laid out").layout;
        let painting = highlights::Painting {
            images: &self.shown.images,
            overlays: &overlays,
        };
        let mut list = paint_fragments_with(&layout.roots, viewport, &offsets, &painting);
        // A frame's canvas is clear where its document gives it no
        // background, its parent's showing through (M33.2), as in the
        // reference browser.
        if self.frame.is_frame() && paint::canvas_color(&layout.roots).is_none() {
            list.items.remove(0);
        }
        let caret = self.caret_items();
        list.items.extend(caret);
        let popup = self.popup_items();
        list.items.extend(popup);
        if let Some(bar) = across {
            list.items.push(DisplayItem::Rect {
                x: 0.0,
                y: bar.y,
                w: bar.w,
                h: bar.h,
                color: SCROLLBAR_TRACK,
            });
            list.items.push(DisplayItem::Rect {
                x: bar.thumb_x,
                y: bar.y + 2.0,
                w: bar.thumb_w,
                h: bar.h - 4.0,
                color: SCROLLBAR_THUMB,
            });
        }
        if let Some(bar) = scrollbar {
            list.items.push(DisplayItem::Rect {
                x: bar.x,
                y: 0.0,
                w: bar.w,
                h: bar.h,
                color: SCROLLBAR_TRACK,
            });
            list.items.push(DisplayItem::Rect {
                x: bar.x + 2.0,
                y: bar.thumb_y,
                w: bar.w - 4.0,
                h: bar.thumb_h,
                color: SCROLLBAR_THUMB,
            });
        }
        // The page under the display's scale (M32.4): its images and SVG
        // drawn at the pixels they land on.
        paint::scaled(
            &mut list.items,
            self.scale,
            paint::GroupKey::Document(u32::MAX),
        );
        self.show_pixels(&mut list.items, device_width as f32, device_height as f32);
        let paint = stage.elapsed();
        let stage = Instant::now();
        self.backend
            .rasterize_owned(list, device_width, device_height);
        self.note_frame_damage(device_width, device_height);
        let raster = stage.elapsed();
        let total = start.elapsed();
        self.stats = FrameStats {
            style: style_time,
            layout: layout_time,
            paint,
            raster,
            total,
            overran: total > budget,
            scripts: Duration::ZERO,
        };
        self.backend.last_frame()
    }

    /// Does the work the last frame could do without, until `until`
    /// (M19.4): the tiles of the document's layer, and of any other
    /// scrolled layer, that the rows next to the viewport need, so that
    /// a scroll's next frames composite them rather than draw them. For
    /// the caller to call once the frame is presented, with the time
    /// before the next one (M13.4 reserved it for such work); what it
    /// leaves waits for a later call or for a frame that shows it. How
    /// many tiles it drew.
    pub fn draw_ahead(&mut self, until: Instant) -> u32 {
        self.backend.draw_ahead(until)
    }
}
