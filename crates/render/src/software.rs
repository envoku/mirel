//! Software backend display-list execution, layers, retained frames and redraw.
use super::raster::Texels;
use super::*;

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
    pub(super) fn is_held(&self, key: &GroupKey, layer: Option<LayerReason>) -> bool {
        layer.is_some() && self.layers.contains(key) && !self.doubled.contains(key)
    }

    /// Draws `items` onto `pixmap` from `state`, as a whole raster does:
    /// each through the groups it is in, a group held as a layer
    /// composited from it, and a group that needs a scratch of its own
    /// composited from one (M19).
    pub(super) fn draw_items(
        &mut self,
        pixmap: &mut tiny_skia::Pixmap,
        items: &[DisplayItem],
        state: State,
    ) {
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
    pub(super) fn update_layers(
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
    pub(super) fn update_layer(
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
    pub(super) fn update_whole(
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
    pub(super) fn update_tiles(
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
    pub(super) fn prepaint(&mut self, until: Instant) -> u32 {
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
    pub(super) fn draw(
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
    pub(super) fn redraw(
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
