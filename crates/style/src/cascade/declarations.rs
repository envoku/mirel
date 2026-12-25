//! Applies longhand and shorthand declarations, including CSS-wide keywords.
use super::*;

/// Applies one already-cascade-ordered declaration to `style`, ignoring
/// (never erroring on) any property name or value this engine doesn't
/// understand yet — the M3 forward-compatibility pattern: a browser
/// encounters unsupported properties on every real page, constantly.
/// Says whether it applied it, which is what [`supports`] answers (M17).
pub(super) fn apply_declaration(
    style: &mut ComputedStyle,
    name: &str,
    value: &[Token],
    bases: &LengthBases<'_>,
    parent: &ComputedStyle,
    border_color_set: &mut [bool; 4],
) -> bool {
    if let Some(keyword) = css_wide_keyword(value) {
        // `color`'s initial value is `CanvasText` by the scheme (D49).
        if name == "color" && matches!(keyword, CssWide::Initial) {
            style.color = crate::color::system("canvastext", bases.dark).unwrap_or(Color::BLACK);
            return true;
        }
        return apply_css_wide(style, name, keyword, parent, border_color_set);
    }
    if let Some(mapped) = logical::map(name, style.direction) {
        return apply_logical(style, mapped, value, bases, parent, border_color_set);
    }
    match name {
        name if timelines::is_timeline_property(name) => {
            timelines::apply(style, name, value, bases)
        }
        "color" => set(&mut style.color, color_of_color(value, parent, bases)),
        "direction" => set(&mut style.direction, parse_direction(value)),
        "color-scheme" => match color_scheme_of(value, parent) {
            Some(scheme) => {
                style.color_scheme = scheme;
                true
            }
            None => false,
        },
        "background-color" => {
            let applied = set(
                &mut style.background_color,
                color_value(value, bases.colors()),
            );
            if applied {
                keep_color_mix(style, mixes_current_color(value).then(|| Arc::from(value)));
            }
            applied
        }
        "background" => match backgrounds::parse_background(value, bases) {
            Some((color, layers)) => {
                style.background_color = color;
                style.background = (layers != Backgrounds::default()).then(|| Arc::new(layers));
                true
            }
            None => false,
        },
        "background-image" => set_background(
            style,
            backgrounds::parse_background_image(value, bases),
            |b, v| b.image = v,
        ),
        "background-repeat" => set_background(
            style,
            backgrounds::parse_background_repeat(value),
            |b, v| b.repeat = v,
        ),
        "background-position" => set_background(
            style,
            backgrounds::parse_background_position(value, bases),
            |b, v| b.set_positions(v),
        ),
        // Its longhands (Backgrounds 4, gap batch E; G40).
        "background-position-x" | "background-position-y" => {
            let x = name == "background-position-x";
            set_background(
                style,
                backgrounds::parse_background_position_axis(value, bases, x),
                |b, v| {
                    if x {
                        b.position_x = v;
                    } else {
                        b.position_y = v;
                    }
                },
            )
        }
        "background-size" => set_background(
            style,
            backgrounds::parse_background_size(value, bases),
            |b, v| b.size = v,
        ),
        "background-origin" => {
            set_background(style, backgrounds::parse_background_box(value), |b, v| {
                b.origin = v
            })
        }
        "background-clip" => {
            set_background(style, backgrounds::parse_background_box(value), |b, v| {
                b.clip = v
            })
        }
        "background-attachment" => set_background(
            style,
            backgrounds::parse_background_attachment(value),
            |b, v| b.attachment = v,
        ),
        // `border-radius` (Backgrounds 3 section 5, gap batch E, D50).
        "border-radius" => match parse_border_radius(value, bases) {
            Some(radii) => {
                style.radii = (radii != Radii::default()).then(|| Arc::new(radii));
                true
            }
            None => false,
        },
        "border-top-left-radius"
        | "border-top-right-radius"
        | "border-bottom-right-radius"
        | "border-bottom-left-radius" => match parse_corner_radius(value, bases) {
            Some(corner) => {
                style.radii_mut().0[corner_of(name)] = corner;
                true
            }
            None => false,
        },
        "border-image" => match border_image::parse_border_image(value, bases) {
            Some(image) => {
                style.border_image = (image != BorderImage::default()).then(|| Arc::new(image));
                true
            }
            None => false,
        },
        "border-image-source" => set_border_image(
            style,
            border_image::parse_border_image_source(value, bases),
            |b, v| b.source = v,
        ),
        "border-image-slice" => set_border_image(
            style,
            border_image::parse_border_image_slice(value, bases),
            |b, (slice, fill)| {
                b.slice = slice;
                b.fill = fill;
            },
        ),
        "border-image-width" => set_border_image(
            style,
            border_image::parse_border_image_width(value, bases),
            |b, v| b.width = v,
        ),
        "border-image-outset" => set_border_image(
            style,
            border_image::parse_border_image_outset(value, bases),
            |b, v| b.outset = v,
        ),
        "border-image-repeat" => set_border_image(
            style,
            border_image::parse_border_image_repeat(value),
            |b, v| b.repeat = v,
        ),
        // The first pass of `compute_style` applies it.
        "font-size" => parse_font_size(value, bases).is_some(),
        "font-family" => set_font(style, parse_font_family(value).map(Into::into), |f, v| {
            f.family = v
        }),
        // The size is the first pass's.
        "font" => match fonts::parse_font(value, parent.font().weight, bases) {
            Some(font) => {
                style.font = (font.props != FontProps::default()).then(|| Arc::new(font.props));
                true
            }
            None => false,
        },
        "font-weight" => set_font(
            style,
            fonts::parse_font_weight(value, parent.font().weight, bases),
            |f, v| f.weight = v,
        ),
        "font-style" => set_font(style, fonts::parse_font_style(value, bases), |f, v| {
            f.style = v
        }),
        "font-stretch" => set_font(style, fonts::parse_font_stretch(value, bases), |f, v| {
            f.stretch = v
        }),
        "font-variant" => set_font(style, fonts::parse_font_variant(value), |f, v| {
            f.variant = Arc::new(v)
        }),
        "font-variant-ligatures"
        | "font-variant-caps"
        | "font-variant-alternates"
        | "font-variant-numeric"
        | "font-variant-east-asian"
        | "font-variant-position"
        | "font-variant-emoji" => set_font(style, fonts::parse_variant(name, value), |f, v| {
            if let Some(field) = fonts::variant_field(Arc::make_mut(&mut f.variant), name) {
                *field = v;
            }
        }),
        "font-feature-settings" => set_font(
            style,
            fonts::parse_font_feature_settings(value, bases),
            |f, v| f.features = v,
        ),
        "font-kerning" => set_font(
            style,
            single_ident(value).and_then(FontKerning::from_name),
            |f, v| f.kerning = v,
        ),
        "line-height" => set_font(style, fonts::parse_line_height(value, bases), |f, v| {
            f.line_height = v
        }),
        "display" => match parse_display(value) {
            Some((display, flow_root)) => {
                style.display = display;
                style.flow_root = flow_root;
                true
            }
            None => false,
        },
        "text-align" => {
            let legacy = match parse_text_align(value) {
                Some(TextAlignValue::JustifyAll) => {
                    style.text_align = TextAlign::Justify;
                    style.text_align_last = TextAlignLast::Align(TextAlign::Justify);
                    crate::computed::LegacyAlign::None
                }
                Some(TextAlignValue::MatchParent) => {
                    style.text_align = parent.text_align.matched(parent.direction);
                    style.text_align_last = matched_last(parent);
                    parent.legacy_align
                }
                Some(TextAlignValue::Align(align)) => {
                    style.text_align = align;
                    style.text_align_last = TextAlignLast::Auto;
                    crate::computed::LegacyAlign::None
                }
                Some(TextAlignValue::Legacy(align, legacy)) => {
                    style.text_align = align;
                    style.text_align_last = TextAlignLast::Auto;
                    legacy
                }
                None => return false,
            };
            style.legacy_align = legacy;
            true
        }
        "text-align-all" => match parse_text_align(value) {
            Some(TextAlignValue::Align(align) | TextAlignValue::Legacy(align, _)) => {
                set(&mut style.text_align, Some(align))
            }
            Some(TextAlignValue::MatchParent) => set(
                &mut style.text_align,
                Some(parent.text_align.matched(parent.direction)),
            ),
            Some(TextAlignValue::JustifyAll) | None => false,
        },
        "text-align-last" => match single_ident(value).map(str::to_ascii_lowercase).as_deref() {
            Some("auto") => set(&mut style.text_align_last, Some(TextAlignLast::Auto)),
            _ => match parse_text_align(value) {
                Some(TextAlignValue::Align(align) | TextAlignValue::Legacy(align, _)) => set(
                    &mut style.text_align_last,
                    Some(TextAlignLast::Align(align)),
                ),
                Some(TextAlignValue::MatchParent) => {
                    set(&mut style.text_align_last, Some(matched_last(parent)))
                }
                Some(TextAlignValue::JustifyAll) | None => false,
            },
        },
        "text-justify" => set(&mut style.text_justify, parse_text_justify(value)),
        "text-transform" => match text::parse_text_transform(value) {
            Some((case, extra)) => {
                style.text_transform = case;
                if extra != style.text().transform_extra {
                    style.text_mut().transform_extra = extra;
                }
                true
            }
            None => false,
        },
        "white-space" => set(&mut style.white_space, parse_white_space(value)),
        "white-space-collapse" => set(
            &mut style.white_space.collapse,
            parse_white_space_collapse(value),
        ),
        "text-wrap-mode" => set(&mut style.white_space.wrap, parse_text_wrap_mode(value)),
        "text-wrap" => match text::parse_text_wrap(value) {
            Some((wrap, wrap_style)) => {
                style.white_space.wrap = wrap;
                if wrap_style != style.text().text_wrap_style {
                    style.text_mut().text_wrap_style = wrap_style;
                }
                true
            }
            None => false,
        },
        "text-wrap-style" => set_text(style, text::parse_text_wrap_style(value), |t, v| {
            t.text_wrap_style = v
        }),
        "text-indent" => set_text(style, text::parse_text_indent(value, bases), |t, v| {
            t.text_indent = v
        }),
        "tab-size" => set_text(style, text::parse_tab_size(value, bases), |t, v| {
            t.tab_size = v
        }),
        "line-break" => set_text(style, text::parse_line_break(value), |t, v| {
            t.line_break = v
        }),
        "hyphens" => set_text(style, text::parse_hyphens(value), |t, v| t.hyphens = v),
        "hyphenate-character" => set_text(style, text::parse_hyphenate_character(value), |t, v| {
            t.hyphenate_character = v
        }),
        "hyphenate-limit-chars" => set_text(
            style,
            text::parse_hyphenate_limit_chars(value, bases),
            |t, v| t.hyphenate_limit_chars = v,
        ),
        "hyphenate-limit-lines" => set_text(
            style,
            text::parse_hyphenate_limit_lines(value, bases),
            |t, v| t.hyphenate_limit_lines = v,
        ),
        "text-autospace" => set_text(style, text::parse_text_autospace(value), |t, v| {
            t.text_autospace = v
        }),
        "font-palette" => set_text(style, palette::parse_font_palette(value, bases), |t, v| {
            t.font_palette = v
        }),
        "text-spacing-trim" => set_text(style, text::parse_text_spacing_trim(value), |t, v| {
            t.text_spacing_trim = v
        }),
        "ruby-position" => set_text(style, text::parse_ruby_position(value), |t, v| {
            t.ruby_position = v
        }),
        "ruby-align" => set_text(style, text::parse_ruby_align(value), |t, v| {
            t.ruby_align = v
        }),
        "math-style" => set_text(style, text::parse_math_style(value), |t, v| {
            t.math_style = v
        }),
        "hanging-punctuation" => set_text(style, text::parse_hanging_punctuation(value), |t, v| {
            t.hanging_punctuation = v
        }),
        "word-space-transform" => {
            set_text(style, text::parse_word_space_transform(value), |t, v| {
                t.word_space_transform = v
            })
        }
        "text-fit" => set_text(style, text::parse_text_fit(value), |t, v| t.text_fit = v),
        "text-group-align" => set_text(style, text::parse_text_group_align(value), |t, v| {
            t.text_group_align = v
        }),
        "unicode-bidi" => set_text(style, text::parse_unicode_bidi(value), |t, v| {
            t.unicode_bidi = v
        }),
        "overflow-wrap" => set(&mut style.overflow_wrap, parse_overflow_wrap(value)),
        "word-break" => set(&mut style.word_break, parse_word_break(value)),
        "visibility" => set(&mut style.visibility, parse_visibility(value)),
        "text-shadow" => set_decoration(style, parse_shadows(value, bases, true), |d, v| {
            d.text_shadow = v
        }),
        "letter-spacing" => match text::parse_spacing(value, bases) {
            Some(spacing) => {
                style.letter_spacing = spacing.resolve(bases.em);
                let kept = spacing.has_percent().then_some(spacing);
                if kept != style.text().letter_spacing {
                    style.text_mut().letter_spacing = kept;
                }
                true
            }
            None => false,
        },
        "word-spacing" => match text::parse_spacing(value, bases) {
            Some(spacing) => {
                style.word_spacing = spacing.resolve(bases.em);
                let kept = spacing.has_percent().then_some(spacing);
                if kept != style.text().word_spacing {
                    style.text_mut().word_spacing = kept;
                }
                true
            }
            None => false,
        },
        "width" => set(&mut style.width, parse_size(value, bases)),
        // A percentage is kept as one (M10.1); layout resolves it against
        // the containing block's height when that is definite, and treats
        // it as `auto` otherwise (CSS2 §10.5).
        "height" => set(&mut style.height, parse_size(value, bases)),
        "margin" => set(&mut style.margin, parse_margin_shorthand(value, bases)),
        "margin-top" => set_margin_edge(&mut style.margin, TOP, value, bases),
        "margin-right" => set_margin_edge(&mut style.margin, RIGHT, value, bases),
        "margin-bottom" => set_margin_edge(&mut style.margin, BOTTOM, value, bases),
        "margin-left" => set_margin_edge(&mut style.margin, LEFT, value, bases),
        "padding" => set(&mut style.padding, parse_padding_shorthand(value, bases)),
        "padding-top" => set_padding_edge(&mut style.padding, TOP, value, bases),
        "padding-right" => set_padding_edge(&mut style.padding, RIGHT, value, bases),
        "padding-bottom" => set_padding_edge(&mut style.padding, BOTTOM, value, bases),
        "padding-left" => set_padding_edge(&mut style.padding, LEFT, value, bases),
        "border-width" => set(
            &mut style.border_width,
            parse_border_width_shorthand(value, bases),
        ),
        "border-top-width" => set_border_width(style, TOP, value, bases),
        "border-right-width" => set_border_width(style, RIGHT, value, bases),
        "border-bottom-width" => set_border_width(style, BOTTOM, value, bases),
        "border-left-width" => set_border_width(style, LEFT, value, bases),
        "border-color" => match parse_1_to_4(value, |g| parse_border_color(g, bases.colors())) {
            Some(values) => {
                for (side, value) in values.into_iter().enumerate() {
                    write_border_color(style, side, value, border_color_set);
                }
                true
            }
            None => false,
        },
        "border-top-color" => set_border_color(style, TOP, value, bases.colors(), border_color_set),
        "border-right-color" => {
            set_border_color(style, RIGHT, value, bases.colors(), border_color_set)
        }
        "border-bottom-color" => {
            set_border_color(style, BOTTOM, value, bases.colors(), border_color_set)
        }
        "border-left-color" => {
            set_border_color(style, LEFT, value, bases.colors(), border_color_set)
        }
        "border-style" => set(
            &mut style.border_style,
            parse_1_to_4(value, parse_border_style),
        ),
        "border-top-style" => set_border_style(style, TOP, value),
        "border-right-style" => set_border_style(style, RIGHT, value),
        "border-bottom-style" => set_border_style(style, BOTTOM, value),
        "border-left-style" => set_border_style(style, LEFT, value),
        // It resets the border image too (Backgrounds 3 section 4.4).
        "border" => {
            let applied = apply_border_shorthand(
                style,
                &[TOP, RIGHT, BOTTOM, LEFT],
                value,
                bases,
                border_color_set,
            );
            if applied {
                style.border_image = None;
            }
            applied
        }
        "border-top" => apply_border_shorthand(style, &[TOP], value, bases, border_color_set),
        "border-right" => apply_border_shorthand(style, &[RIGHT], value, bases, border_color_set),
        "border-bottom" => apply_border_shorthand(style, &[BOTTOM], value, bases, border_color_set),
        "border-left" => apply_border_shorthand(style, &[LEFT], value, bases, border_color_set),
        "overflow" => match parse_overflow_pair(value) {
            Some((x, y)) => {
                (style.overflow_x, style.overflow_y) = (x, y);
                true
            }
            None => false,
        },
        "overflow-x" => set(&mut style.overflow_x, parse_overflow(value)),
        "overflow-y" => set(&mut style.overflow_y, parse_overflow(value)),
        // A flow-relative side is the parent's direction's (D74).
        "float" => match parse_float(value, parent.direction) {
            Some((float, flow)) => {
                style.float = float;
                style.flow_relative.float = flow;
                true
            }
            None => false,
        },
        "clear" => match parse_clear(value, parent.direction) {
            Some((clear, flow)) => {
                style.clear = clear;
                style.flow_relative.clear = flow;
                true
            }
            None => false,
        },
        "resize" => set_effects(style, parse_resize(value), |e, v| e.resize = v),
        "appearance" => set_effects(
            style,
            single_ident(value).and_then(crate::computed::Appearance::from_keyword),
            |e, v| e.appearance = v,
        ),
        // The container properties (D72).
        "container-type" => set(
            &mut style.container_type,
            crate::container::parse_container_type(value),
        ),
        "container-name" => set(
            &mut style.container_names,
            crate::container::parse_container_name(value),
        ),
        "container" => match crate::container::parse_container(value) {
            Some((names, kind)) => {
                style.container_names = names;
                style.container_type = kind;
                true
            }
            None => false,
        },
        "position" => set(&mut style.position, parse_position(value)),
        // Kept as written (M11.3): a percentage is of the containing
        // block's height or width, which only layout knows.
        "top" | "right" | "bottom" | "left" => set(
            &mut style.inset[edge_index(name)],
            parse_length_percentage_or_auto(value, bases),
        ),
        // The four insets' shorthand (CSS Positioned Layout 3 section
        // 3.1.1), one to four values as `margin` takes them.
        "inset" => set(&mut style.inset, parse_margin_shorthand(value, bases)),
        "z-index" => set(&mut style.z_index, parse_z_index(value, bases)),
        "box-sizing" => set(&mut style.box_sizing, parse_box_sizing(value)),
        "min-width" => set(&mut style.min_width, parse_size(value, bases)),
        "min-height" => set(&mut style.min_height, parse_size(value, bases)),
        "max-width" => set(&mut style.max_width, parse_max_size(value, bases)),
        "max-height" => set(&mut style.max_height, parse_max_size(value, bases)),
        "table-layout" => set(&mut style.table_layout, parse_table_layout(value)),
        "border-collapse" => set(&mut style.border_collapse, parse_border_collapse(value)),
        "border-spacing" => set(
            &mut style.border_spacing,
            parse_border_spacing(value, bases),
        ),
        "caption-side" => set(&mut style.caption_side, parse_caption_side(value)),
        "outline" => apply_outline_shorthand(style, value, bases),
        "outline-style" => set_outline(style, parse_outline_style(value), |o, v| o.style = v),
        "outline-width" => set_outline(style, parse_border_width(value, bases), |o, v| o.width = v),
        "outline-color" => {
            set_outline(style, parse_outline_color(value, bases.colors()), |o, v| {
                o.color = v
            })
        }
        "outline-offset" => set_outline(style, parse_length_px(value, bases), |o, v| o.offset = v),
        "cursor" => match parse_cursor(value) {
            Some((cursor, images)) => {
                style.cursor = cursor;
                if !images.is_empty() || !style.image().cursor_images.is_empty() {
                    style.image_mut().cursor_images = images.into();
                }
                true
            }
            None => false,
        },
        "empty-cells" => set(&mut style.empty_cells, parse_empty_cells(value)),
        "vertical-align" => set(
            &mut style.vertical_align,
            parse_vertical_align(value, bases),
        ),
        "content" => set(&mut style.content, parse_content(value, bases)),
        "quotes" => set(&mut style.quotes, parse_quotes(value)),
        "flex-direction" => set(&mut style.flex_direction, parse_flex_direction(value)),
        "flex-wrap" => set(&mut style.flex_wrap, parse_flex_wrap(value)),
        "flex-flow" => parse_flex_flow(value)
            .map(|(d, w)| {
                style.flex_direction = d;
                style.flex_wrap = w;
            })
            .is_some(),
        "order" => set(&mut style.order, parse_order(value, bases)),
        "flex-grow" => set(&mut style.flex_grow, parse_flex_factor(value, bases)),
        "flex-shrink" => set(&mut style.flex_shrink, parse_flex_factor(value, bases)),
        "flex-basis" => set(&mut style.flex_basis, parse_flex_basis(value, bases)),
        "flex" => parse_flex(value, bases)
            .map(|(grow, shrink, basis)| {
                style.flex_grow = grow;
                style.flex_shrink = shrink;
                style.flex_basis = basis;
            })
            .is_some(),
        "justify-content" | "align-content" => {
            let justify = name == "justify-content";
            let words = idents(&split_components(value));
            let slot = if justify {
                &mut style.justify_content
            } else {
                &mut style.align_content
            };
            set(slot, words.and_then(|w| content_alignment(&w, justify)))
        }
        "align-items" | "align-self" => {
            let items = name == "align-items";
            let words = idents(&split_components(value));
            let slot = if items {
                &mut style.align_items
            } else {
                &mut style.align_self
            };
            set(slot, words.and_then(|w| self_alignment(&w, !items)))
        }
        "place-content" => parse_place_content(value)
            .map(|(align, justify)| {
                style.align_content = align;
                style.justify_content = justify;
            })
            .is_some(),
        "justify-items" => {
            let parent_items = parent.grid().justify_items;
            let words = idents(&split_components(value));
            set_grid(
                style,
                words.and_then(|w| grid::justify_items(&w, parent_items)),
                |g, v| g.justify_items = v,
            )
        }
        "justify-self" => {
            let words = idents(&split_components(value));
            set_grid(
                style,
                words.and_then(|w| grid::justify_self(&w, true)),
                |g, v| g.justify_self = v,
            )
        }
        "reading-flow" => set_grid(style, containment::parse_reading_flow(value), |g, v| {
            g.reading_flow = v
        }),
        "reading-order" => set_grid(
            style,
            containment::parse_reading_order(value, bases),
            |g, v| g.reading_order = v,
        ),
        "contain" => set_containment(style, containment::parse_contain(value), |c, v| {
            c.contain = v
        }),
        "content-visibility" => set_containment(
            style,
            containment::parse_content_visibility(value),
            |c, v| c.content_visibility = v,
        ),
        "contain-intrinsic-size" => set_containment(
            style,
            containment::parse_contain_intrinsic_size(value, bases),
            |c, v| c.intrinsic = v,
        ),
        // The logical longhands map as horizontal text maps them, the
        // only writing mode the engine lays out.
        "contain-intrinsic-width" | "contain-intrinsic-inline-size" => set_containment(
            style,
            containment::parse_contain_intrinsic_axis(value, bases),
            |c, v| c.intrinsic[0] = v,
        ),
        "contain-intrinsic-height" | "contain-intrinsic-block-size" => set_containment(
            style,
            containment::parse_contain_intrinsic_axis(value, bases),
            |c, v| c.intrinsic[1] = v,
        ),
        "place-items" => match parse_place_items(value, parent.grid().justify_items) {
            Some((align, justify)) => {
                style.align_items = align;
                set_grid(style, Some(justify), |g, v| g.justify_items = v)
            }
            None => false,
        },
        "place-self" => match parse_place_self(value) {
            Some((align, justify)) => {
                style.align_self = align;
                set_grid(style, Some(justify), |g, v| g.justify_self = v)
            }
            None => false,
        },
        "grid-template-columns" => set_grid(style, grid::parse_template(value, bases), |g, v| {
            g.template_columns = v
        }),
        "grid-template-rows" => set_grid(style, grid::parse_template(value, bases), |g, v| {
            g.template_rows = v
        }),
        "grid-template-areas" => set_grid(style, grid::parse_template_areas(value), |g, v| {
            g.template_areas = v
        }),
        "grid-template" => set_grid(
            style,
            grid::parse_grid_template(value, bases),
            |g, (rows, columns, areas)| {
                g.template_rows = rows;
                g.template_columns = columns;
                g.template_areas = areas;
            },
        ),
        "grid-auto-columns" => set_grid(style, grid::parse_auto_tracks(value, bases), |g, v| {
            g.auto_columns = v
        }),
        "grid-auto-rows" => set_grid(style, grid::parse_auto_tracks(value, bases), |g, v| {
            g.auto_rows = v
        }),
        "grid-auto-flow" => set_grid(style, grid::parse_auto_flow(value), |g, v| g.auto_flow = v),
        "grid" => set_grid(style, grid::parse_grid(value, bases), |g, v| {
            (g.template_rows, g.template_columns, g.template_areas) = v.template;
            g.auto_flow = v.auto_flow;
            g.auto_rows = v.auto_rows;
            g.auto_columns = v.auto_columns;
        }),
        "grid-row-start" => set_grid(style, grid::parse_grid_line(value, bases), |g, v| {
            g.row_start = v
        }),
        "grid-row-end" => set_grid(style, grid::parse_grid_line(value, bases), |g, v| {
            g.row_end = v
        }),
        "grid-column-start" => set_grid(style, grid::parse_grid_line(value, bases), |g, v| {
            g.column_start = v
        }),
        "grid-column-end" => set_grid(style, grid::parse_grid_line(value, bases), |g, v| {
            g.column_end = v
        }),
        "grid-row" => set_grid(
            style,
            grid::parse_grid_lines(value, bases),
            |g, (start, end)| {
                g.row_start = start;
                g.row_end = end;
            },
        ),
        "grid-column" => set_grid(
            style,
            grid::parse_grid_lines(value, bases),
            |g, (start, end)| {
                g.column_start = start;
                g.column_end = end;
            },
        ),
        "grid-area" => set_grid(
            style,
            grid::parse_grid_area(value, bases),
            |g, [rs, cs, re, ce]| {
                g.row_start = rs;
                g.column_start = cs;
                g.row_end = re;
                g.column_end = ce;
            },
        ),
        "row-gap" => set(&mut style.row_gap, parse_gap(value, bases)),
        "column-gap" => set(&mut style.column_gap, parse_gap(value, bases)),
        "gap" => parse_gap_shorthand(value, bases)
            .map(|(row, column)| {
                style.row_gap = row;
                style.column_gap = column;
            })
            .is_some(),
        "transform" => set_effects(style, effects::parse_transform(value, bases), |e, v| {
            e.transform = v
        }),
        "transform-origin" => set_effects(
            style,
            effects::parse_transform_origin(value, bases),
            |e, v| e.transform_origin = v,
        ),
        "transform-box" => set_effects(style, effects::parse_transform_box(value), |e, v| {
            e.transform_box = v
        }),
        "translate" => set_effects(style, effects::parse_translate(value, bases), |e, v| {
            e.translate = v
        }),
        "rotate" => set_effects(style, effects::parse_rotate(value, bases), |e, v| {
            e.rotate = v
        }),
        "scale" => set_effects(style, effects::parse_scale(value, bases), |e, v| {
            e.scale = v
        }),
        "transform-style" => set_effects(style, effects::parse_transform_style(value), |e, v| {
            e.transform_style = v
        }),
        "perspective" => set_effects(style, effects::parse_perspective(value, bases), |e, v| {
            e.perspective = v
        }),
        "perspective-origin" => set_effects(
            style,
            effects::parse_perspective_origin(value, bases),
            |e, v| e.perspective_origin = v,
        ),
        "backface-visibility" => {
            set_effects(style, effects::parse_backface_visibility(value), |e, v| {
                e.backface_visibility = v
            })
        }
        "overlay" => set_effects(style, effects::parse_overlay(value), |e, v| e.overlay = v),
        // `scroll-behavior` (CSSOM View section 13.1): `auto | smooth`.
        "scroll-behavior" => {
            let smooth = match single_ident(value).map(str::to_ascii_lowercase).as_deref() {
                Some("auto") => Some(false),
                Some("smooth") => Some(true),
                _ => None,
            };
            set_effects(style, smooth, |e, v| e.scroll_behavior_smooth = v)
        }
        // CSS UI 4 section 7.1 and HTML section 6.14 (gap batch H).
        "interactivity" => set(
            &mut style.interactivity_inert,
            top_layer::parse_interactivity(value),
        ),
        "pointer-events" => set(
            &mut style.pointer_events,
            top_layer::parse_pointer_events(value),
        ),
        "interest-delay-start" => set_effects(
            style,
            top_layer::parse_interest_delay(value, bases),
            |e, v| e.interest_delay[0] = v,
        ),
        "interest-delay-end" => set_effects(
            style,
            top_layer::parse_interest_delay(value, bases),
            |e, v| e.interest_delay[1] = v,
        ),
        "interest-delay" => set_effects(
            style,
            top_layer::parse_interest_delay_shorthand(value, bases),
            |e, v| e.interest_delay = v,
        ),
        "scroll-snap-type" => set_effects(style, parse_scroll_snap_type(value), |e, v| {
            e.scroll_snap_type = v
        }),
        "scroll-snap-align" => set_effects(style, parse_scroll_snap_align(value), |e, v| {
            e.scroll_snap_align = v
        }),
        "scroll-snap-stop" => {
            let always = match single_ident(value).map(str::to_ascii_lowercase).as_deref() {
                Some("normal") => Some(false),
                Some("always") => Some(true),
                _ => None,
            };
            set_effects(style, always, |e, v| e.scroll_snap_stop_always = v)
        }
        "scroll-initial-target" => {
            let nearest = match single_ident(value).map(str::to_ascii_lowercase).as_deref() {
                Some("none") => Some(false),
                Some("nearest") => Some(true),
                _ => None,
            };
            set_effects(style, nearest, |e, v| e.scroll_initial_target = v)
        }
        // Scroll Snap 1 section 6: lengths, and `auto` or lengths and
        // percentages not below zero.
        "scroll-margin" => {
            let values: Option<Vec<f32>> = split_components(value)
                .iter()
                .map(|g| parse_length_px(g, bases))
                .collect();
            set_effects(style, expand_1_to_4(&values.unwrap_or_default()), |e, v| {
                e.scroll_margin = v
            })
        }
        "scroll-padding" => {
            let values: Option<Vec<LengthPercentageAuto>> = split_components(value)
                .iter()
                .map(|g| parse_scroll_padding(g, bases))
                .collect();
            set_effects(style, expand_1_to_4(&values.unwrap_or_default()), |e, v| {
                e.scroll_padding = v
            })
        }
        "scroll-margin-top"
        | "scroll-margin-right"
        | "scroll-margin-bottom"
        | "scroll-margin-left" => {
            let side = side_of(name);
            set_effects(style, parse_length_px(value, bases), |e, v| {
                e.scroll_margin[side] = v
            })
        }
        "scroll-padding-top"
        | "scroll-padding-right"
        | "scroll-padding-bottom"
        | "scroll-padding-left" => {
            let side = side_of(name);
            set_effects(style, parse_scroll_padding(value, bases), |e, v| {
                e.scroll_padding[side] = v
            })
        }
        "box-shadow" => set_effects(style, parse_shadows(value, bases, false), |e, v| {
            e.box_shadow = v
        }),
        "filter" => set_effects(style, parse_filter(value, bases), |e, v| e.filter = v),
        "opacity" => set_effects(style, effects::parse_opacity(value, bases), |e, v| {
            e.opacity = v
        }),
        "will-change" => set_effects(style, effects::parse_will_change(value), |e, v| {
            e.will_change = v
        }),
        "transition-property" => {
            set_motion(style, motion::parse_transition_property(value), |m, v| {
                m.transition_property = v
            })
        }
        "transition-duration" => {
            set_motion(style, motion::parse_durations(value, bases), |m, v| {
                m.transition_duration = v
            })
        }
        "transition-timing-function" => {
            set_motion(style, motion::parse_easings(value, bases), |m, v| {
                m.transition_timing_function = v
            })
        }
        "transition-delay" => set_motion(style, motion::parse_delays(value, bases), |m, v| {
            m.transition_delay = v
        }),
        "transition-behavior" => set_motion(style, motion::parse_behaviors(value), |m, v| {
            m.transition_behavior = v
        }),
        "transition" => set_motion(style, motion::parse_transition(value, bases), |m, v| {
            m.transition_property = v.property;
            m.transition_duration = v.duration;
            m.transition_timing_function = v.timing_function;
            m.transition_delay = v.delay;
            m.transition_behavior = v.behavior;
        }),
        "animation-name" => set_motion(style, motion::parse_animation_names(value), |m, v| {
            m.animation_name = v
        }),
        "animation-duration" => set_motion(
            style,
            motion::parse_animation_durations(value, bases),
            |m, v| m.animation_duration = v,
        ),
        "animation-timing-function" => {
            set_motion(style, motion::parse_easings(value, bases), |m, v| {
                m.animation_timing_function = v
            })
        }
        "animation-iteration-count" => set_motion(
            style,
            motion::parse_iteration_counts(value, bases),
            |m, v| m.animation_iteration_count = v,
        ),
        "animation-direction" => set_motion(style, motion::parse_directions(value), |m, v| {
            m.animation_direction = v
        }),
        "animation-play-state" => set_motion(style, motion::parse_play_states(value), |m, v| {
            m.animation_play_state = v
        }),
        "animation-delay" => set_motion(style, motion::parse_delays(value, bases), |m, v| {
            m.animation_delay = v
        }),
        "animation-fill-mode" => set_motion(style, motion::parse_fill_modes(value), |m, v| {
            m.animation_fill_mode = v
        }),
        "animation-composition" => set_motion(style, motion::parse_compositions(value), |m, v| {
            m.animation_composition = v
        }),
        "animation" => set_motion(style, motion::parse_animation(value, bases), |m, v| {
            m.animation_name = v.name;
            m.animation_duration = v.duration;
            m.animation_timing_function = v.timing_function;
            m.animation_iteration_count = v.iteration_count;
            m.animation_direction = v.direction;
            m.animation_play_state = v.play_state;
            m.animation_delay = v.delay;
            m.animation_fill_mode = v.fill_mode;
            // The reset-only longhands of the shorthand (Animations 2,
            // Scroll-driven Animations 1 section 4).
            m.animation_composition = vec![crate::computed::Composite::Replace];
            m.animation_timeline = vec![crate::computed::Timeline::Auto];
            m.animation_range_start = vec![crate::computed::Edge::Normal];
            m.animation_range_end = vec![crate::computed::Edge::Normal];
        }),
        "break-before" => {
            set_fragmentation(style, fragmentation::parse_break_between(value), |f, v| {
                f.break_before = v
            })
        }
        "break-after" => {
            set_fragmentation(style, fragmentation::parse_break_between(value), |f, v| {
                f.break_after = v
            })
        }
        "break-inside" => {
            set_fragmentation(style, fragmentation::parse_break_inside(value), |f, v| {
                f.break_inside = v
            })
        }
        "page-break-before" => set_fragmentation(
            style,
            fragmentation::parse_page_break_between(value),
            |f, v| f.break_before = v,
        ),
        "page-break-after" => set_fragmentation(
            style,
            fragmentation::parse_page_break_between(value),
            |f, v| f.break_after = v,
        ),
        "page-break-inside" => set_fragmentation(
            style,
            fragmentation::parse_page_break_inside(value),
            |f, v| f.break_inside = v,
        ),
        "orphans" => set_fragmentation(
            style,
            fragmentation::parse_line_count(value, bases),
            |f, v| f.orphans = v,
        ),
        "widows" => set_fragmentation(
            style,
            fragmentation::parse_line_count(value, bases),
            |f, v| f.widows = v,
        ),
        "print-color-adjust" => set_fragmentation(
            style,
            fragmentation::parse_print_color_adjust(value),
            |f, v| f.print_color_adjust = v,
        ),
        "counter-reset" => set_lists(style, lists::parse_counter_reset(value, bases), |l, v| {
            l.counter_reset = v
        }),
        "counter-increment" => set_lists(
            style,
            lists::parse_counter_changes(value, bases, 1),
            |l, v| l.counter_increment = v,
        ),
        "counter-set" => set_lists(
            style,
            lists::parse_counter_changes(value, bases, 0),
            |l, v| l.counter_set = v,
        ),
        "list-style-type" => set_lists(style, lists::parse_list_style_type(value), |l, v| {
            l.list_style_type = v
        }),
        "list-style-position" => {
            set_lists(style, lists::parse_list_style_position(value), |l, v| {
                l.list_style_position = v
            })
        }
        "list-style-image" => set_lists(
            style,
            lists::parse_list_style_image(value, bases),
            |l, v| l.list_style_image = v,
        ),
        "list-style" => set_lists(
            style,
            lists::parse_list_style(value, bases),
            |l, (position, image, kind)| {
                l.list_style_position = position;
                l.list_style_image = image;
                l.list_style_type = kind;
            },
        ),
        "aspect-ratio" => set_image(style, images::parse_aspect_ratio(value, bases), |i, v| {
            i.aspect_ratio = v
        }),
        "object-fit" => set_image(style, images::parse_object_fit(value), |i, v| {
            i.object_fit = v
        }),
        "object-position" => set_image(
            style,
            images::parse_object_position(value, bases),
            |i, v| i.object_position = v,
        ),
        "image-orientation" => set_image(style, images::parse_image_orientation(value), |i, v| {
            i.image_orientation = v
        }),
        "image-rendering" => set_image(style, images::parse_image_rendering(value), |i, v| {
            i.image_rendering = v
        }),
        "text-decoration-line" => {
            set_decoration(style, decoration::parse_line(value), |d, v| d.line = v)
        }
        "text-decoration-style" => {
            set_decoration(style, decoration::parse_style(value), |d, v| d.style = v)
        }
        "text-decoration-color" => set_decoration(
            style,
            decoration::parse_color_or_current(value, bases.colors()),
            |d, v| d.color = v,
        ),
        "text-decoration-thickness" => {
            set_decoration(style, decoration::parse_thickness(value, bases), |d, v| {
                d.thickness = v
            })
        }
        "text-decoration" => set_decoration(
            style,
            decoration::parse_shorthand(value, bases),
            |d, (line, style, color, thickness)| {
                d.line = line;
                d.style = style;
                d.color = color;
                d.thickness = thickness;
            },
        ),
        "text-underline-offset" => set_decoration(
            style,
            decoration::parse_underline_offset(value, bases),
            |d, v| d.underline_offset = v,
        ),
        "text-underline-position" => set_decoration(
            style,
            decoration::parse_underline_position(value),
            |d, v| d.underline_position = v,
        ),
        // SVG's (M32); else not in the property set, or not a real
        // property: ignored, never an error.
        _ => svg::apply(style, name, value, bases).unwrap_or(false),
    }
}

/// A `font-size` (CSS2 §15.7): a non-negative length, or a percentage
/// of the parent's font size, which is `bases.em` here; or a keyword
/// (D60): an absolute size, the reference browser's at a `medium` of
/// 16px, or `larger` and `smaller`, the parent's by 1.2.
pub(super) fn parse_font_size(value: &[Token], bases: &LengthBases<'_>) -> Option<f32> {
    if let Some(word) = single_ident(value) {
        return Some(match word.to_ascii_lowercase().as_str() {
            "xx-small" => 9.0,
            "x-small" => 10.0,
            "small" => 13.0,
            "medium" => 16.0,
            "large" => 18.0,
            "x-large" => 24.0,
            "xx-large" => 32.0,
            "xxx-large" => 48.0,
            "larger" => bases.em * 1.2,
            "smaller" => bases.em / 1.2,
            _ => return None,
        });
    }
    if let Some(calc::Computed::Value(px)) = math(
        value,
        Want::LengthPercentage,
        bases,
        Some(f64::from(bases.em)),
    ) {
        return Some(Range::NonNegative.clamp(px));
    }
    if let Some(Token::Percentage { value }) = single_token(value) {
        let px = *value as f32 / 100.0 * bases.em;
        return (px.is_finite() && px >= 0.0).then(|| px.min(MAX_LENGTH_PX));
    }
    parse_non_negative_length_px(value, bases)
}

/// Writes `v` into `slot` when there is one: whether a declaration's
/// value parsed, for [`apply_declaration`]'s answer.
fn set<T>(slot: &mut T, v: Option<T>) -> bool {
    v.map(|v| *slot = v).is_some()
}

/// [`set`] for the font properties behind [`ComputedStyle::font`]
/// (D53).
fn set_font<T>(
    style: &mut ComputedStyle,
    v: Option<T>,
    update: impl FnOnce(&mut FontProps, T),
) -> bool {
    v.map(|v| update(style.font_mut(), v)).is_some()
}

/// [`set`] for the grid properties (M18), which live behind
/// [`ComputedStyle::grid`]: `update` writes `v`, when there is one, into
/// the style's own copy of them.
fn set_grid<T>(
    style: &mut ComputedStyle,
    v: Option<T>,
    update: impl FnOnce(&mut GridStyle, T),
) -> bool {
    v.map(|v| update(style.grid_mut(), v)).is_some()
}

/// Copies grid properties from `src`, a parent's style or the initial
/// one, by `copy`: nothing to do when neither has any set, both being
/// the initial values.
fn copy_grid(
    style: &mut ComputedStyle,
    src: &ComputedStyle,
    copy: impl FnOnce(&mut GridStyle, &GridStyle),
) {
    if style.grid.is_none() && src.grid.is_none() {
        return;
    }
    let src = src.grid().clone();
    copy(style.grid_mut(), &src);
}

/// [`set`] for the transform, opacity and will-change properties (M19),
/// which live behind [`ComputedStyle::effects`].
fn set_effects<T>(
    style: &mut ComputedStyle,
    v: Option<T>,
    update: impl FnOnce(&mut Effects, T),
) -> bool {
    v.map(|v| update(style.effects_mut(), v)).is_some()
}

/// [`set`] for the containment properties (gap batch H), which live
/// behind [`ComputedStyle::containment`].
fn set_containment<T>(
    style: &mut ComputedStyle,
    v: Option<T>,
    update: impl FnOnce(&mut Containment, T),
) -> bool {
    dom::hook!("style::set_containment");
    v.map(|v| update(style.containment_mut(), v)).is_some()
}

/// [`copy_grid`] for the containment properties.
fn copy_containment(
    style: &mut ComputedStyle,
    src: &ComputedStyle,
    copy: impl FnOnce(&mut Containment, &Containment),
) {
    dom::hook!("style::copy_containment");
    if style.containment.is_none() && src.containment.is_none() {
        return;
    }
    let src = src.containment().clone();
    copy(style.containment_mut(), &src);
}

/// [`set`] for the break properties, `orphans`, `widows` and
/// `print-color-adjust` (M20), which live behind
/// [`ComputedStyle::fragmentation`].
fn set_fragmentation<T>(
    style: &mut ComputedStyle,
    v: Option<T>,
    update: impl FnOnce(&mut Fragmentation, T),
) -> bool {
    v.map(|v| update(style.fragmentation_mut(), v)).is_some()
}

/// [`copy_grid`] for the fragmentation properties.
fn copy_fragmentation(
    style: &mut ComputedStyle,
    src: &ComputedStyle,
    copy: impl FnOnce(&mut Fragmentation, &Fragmentation),
) {
    if style.fragmentation.is_none() && src.fragmentation.is_none() {
        return;
    }
    let src = src.fragmentation().clone();
    copy(style.fragmentation_mut(), &src);
}

/// [`set_grid`] for the counter and list properties.
fn set_lists<T>(
    style: &mut ComputedStyle,
    v: Option<T>,
    update: impl FnOnce(&mut Lists, T),
) -> bool {
    v.map(|v| update(style.lists_mut(), v)).is_some()
}

/// [`set_grid`] for the background properties (M23.3).
fn set_background<T>(
    style: &mut ComputedStyle,
    v: Option<T>,
    update: impl FnOnce(&mut Backgrounds, T),
) -> bool {
    v.map(|v| update(style.background_mut(), v)).is_some()
}

/// [`set_grid`] for the border image properties (M23.3).
fn set_border_image<T>(
    style: &mut ComputedStyle,
    v: Option<T>,
    update: impl FnOnce(&mut BorderImage, T),
) -> bool {
    v.map(|v| update(style.border_image_mut(), v)).is_some()
}

/// [`set_grid`] for the image properties (M23.2).
fn set_image<T>(
    style: &mut ComputedStyle,
    v: Option<T>,
    update: impl FnOnce(&mut ImageStyle, T),
) -> bool {
    v.map(|v| update(style.image_mut(), v)).is_some()
}

/// [`set_grid`] for the text decoration properties.
fn set_decoration<T>(
    style: &mut ComputedStyle,
    v: Option<T>,
    update: impl FnOnce(&mut Decoration, T),
) -> bool {
    v.map(|v| update(style.decoration_mut(), v)).is_some()
}

/// [`set`] for the text properties behind [`ComputedStyle::text`].
fn set_text<T>(
    style: &mut ComputedStyle,
    v: Option<T>,
    update: impl FnOnce(&mut crate::computed::TextProps, T),
) -> bool {
    v.map(|v| update(style.text_mut(), v)).is_some()
}

/// [`copy_grid`] for the text properties behind [`ComputedStyle::text`].
fn copy_text(
    style: &mut ComputedStyle,
    src: &ComputedStyle,
    copy: impl FnOnce(&mut crate::computed::TextProps, &crate::computed::TextProps),
) {
    if style.text.is_none() && src.text.is_none() {
        return;
    }
    let src = src.text().clone();
    copy(style.text_mut(), &src);
}

/// [`set_grid`] for the transition and animation properties (M22).
fn set_motion<T>(
    style: &mut ComputedStyle,
    v: Option<T>,
    update: impl FnOnce(&mut Motion, T),
) -> bool {
    v.map(|v| update(style.motion_mut(), v)).is_some()
}

/// [`copy_grid`] for the transition and animation properties.
fn copy_motion(
    style: &mut ComputedStyle,
    src: &ComputedStyle,
    copy: impl FnOnce(&mut Motion, &Motion),
) {
    if style.motion.is_none() && src.motion.is_none() {
        return;
    }
    let src = src.motion().clone();
    copy(style.motion_mut(), &src);
}

/// [`copy_grid`] for the text decoration properties.
fn copy_decoration(
    style: &mut ComputedStyle,
    src: &ComputedStyle,
    copy: impl FnOnce(&mut Decoration, &Decoration),
) {
    if style.decoration.is_none() && src.decoration.is_none() {
        return;
    }
    let src = src.decoration().clone();
    copy(style.decoration_mut(), &src);
}

/// [`copy_grid`] for the counter and list properties.
fn copy_lists(
    style: &mut ComputedStyle,
    src: &ComputedStyle,
    copy: impl FnOnce(&mut Lists, &Lists),
) {
    if style.lists.is_none() && src.lists.is_none() {
        return;
    }
    let src = src.lists().clone();
    copy(style.lists_mut(), &src);
}

/// [`copy_grid`] for the background properties (M23.3).
fn copy_background(
    style: &mut ComputedStyle,
    src: &ComputedStyle,
    copy: impl FnOnce(&mut Backgrounds, &Backgrounds),
) {
    if style.background.is_none() && src.background.is_none() {
        return;
    }
    let src = src.background().clone();
    copy(style.background_mut(), &src);
}

/// [`copy_grid`] for the border image properties (M23.3).
fn copy_border_image(
    style: &mut ComputedStyle,
    src: &ComputedStyle,
    copy: impl FnOnce(&mut BorderImage, &BorderImage),
) {
    if style.border_image.is_none() && src.border_image.is_none() {
        return;
    }
    let src = src.border_image().clone();
    copy(style.border_image_mut(), &src);
}

/// [`copy_grid`] for the image properties (M23.2).
fn copy_image(
    style: &mut ComputedStyle,
    src: &ComputedStyle,
    copy: impl FnOnce(&mut ImageStyle, &ImageStyle),
) {
    if style.image.is_none() && src.image.is_none() {
        return;
    }
    let src = src.image().clone();
    copy(style.image_mut(), &src);
}

/// [`copy_grid`] for the effects properties.
/// [`set`] for the outline properties (M26.4), which live behind
/// [`ComputedStyle::outline`].
fn set_outline<T>(
    style: &mut ComputedStyle,
    v: Option<T>,
    update: impl FnOnce(&mut Outline, T),
) -> bool {
    v.map(|v| update(style.outline_mut(), v)).is_some()
}

/// Copies an outline property from `src`, leaving the group unmade when
/// neither has one.
fn copy_outline(
    style: &mut ComputedStyle,
    src: &ComputedStyle,
    copy: impl FnOnce(&mut Outline, &Outline),
) {
    if style.outline.is_none() && src.outline.is_none() {
        return;
    }
    let src = src.outline().clone();
    copy(style.outline_mut(), &src);
}

fn copy_effects(
    style: &mut ComputedStyle,
    src: &ComputedStyle,
    copy: impl FnOnce(&mut Effects, &Effects),
) {
    if style.effects.is_none() && src.effects.is_none() {
        return;
    }
    let src = src.effects().clone();
    copy(style.effects_mut(), &src);
}

/// Writes a `border-*-width` longhand: a width keyword or a length; a
/// value that fails to parse — a negative one included, which CSS2
/// §8.5.1 forbids — leaves that side untouched, exactly like any other
/// declaration this engine can't make sense of.
fn set_border_width(
    style: &mut ComputedStyle,
    side: usize,
    tokens: &[Token],
    bases: &LengthBases<'_>,
) -> bool {
    set(
        &mut style.border_width[side],
        parse_border_width(tokens, bases),
    )
}

/// Writes a `border-*-color` longhand.
fn set_border_color(
    style: &mut ComputedStyle,
    side: usize,
    tokens: &[Token],
    colors: Colors,
    color_set: &mut [bool; 4],
) -> bool {
    let Some(value) = parse_border_color(tokens, colors) else {
        return false;
    };
    write_border_color(style, side, value, color_set);
    true
}

/// A `border-*-color` value: a colour, or `None` for `currentcolor`
/// (M33), which the cascade resolves once `color` is final.
fn parse_border_color(tokens: &[Token], colors: Colors) -> Option<Option<Color>> {
    match single_ident(tokens) {
        Some(ident) if ident.eq_ignore_ascii_case("currentcolor") => Some(None),
        _ => color_value(tokens, colors).map(Some),
    }
}

/// Writes one side's `border-*-color`, `None` being `currentcolor`.
fn write_border_color(
    style: &mut ComputedStyle,
    side: usize,
    value: Option<Color>,
    color_set: &mut [bool; 4],
) {
    if let Some(color) = value {
        style.border_color[side] = color;
    }
    color_set[side] = value.is_some();
}

/// Writes a `border-*-style` longhand.
fn set_border_style(style: &mut ComputedStyle, side: usize, tokens: &[Token]) -> bool {
    set(&mut style.border_style[side], parse_border_style(tokens))
}

/// A `<line-width>` (CSS2 §8.5.1): `thin`, `medium`, `thick`, or a
/// non-negative length.
pub(super) fn parse_border_width(tokens: &[Token], bases: &LengthBases<'_>) -> Option<f32> {
    if let Some(ident) = single_ident(tokens) {
        return match ident.to_ascii_lowercase().as_str() {
            "thin" => Some(1.0),
            "medium" => Some(3.0),
            "thick" => Some(5.0),
            _ => None,
        };
    }
    parse_non_negative_length_px(tokens, bases)
}

/// The `border-width` shorthand: one to four `<line-width>`s.
pub(super) fn parse_border_width_shorthand(
    tokens: &[Token],
    bases: &LengthBases<'_>,
) -> Option<Edges> {
    parse_1_to_4(tokens, |g| parse_border_width(g, bases))
}

/// One to four space-separated values parsed by `one`, expanded to the
/// four sides per CSS2 §8.3's rule; one bad value drops the whole
/// shorthand.
fn parse_1_to_4<T: Copy>(tokens: &[Token], one: impl Fn(&[Token]) -> Option<T>) -> Option<[T; 4]> {
    let groups = split_components(tokens);
    let values: Option<Vec<T>> = groups.iter().map(|g| one(g)).collect();
    expand_1_to_4(&values?)
}

/// Like [`set_edge`], for a `padding-*` longhand, which also takes a
/// percentage (CSS2 §8.4: never negative either).
fn set_padding_edge(
    edges: &mut PaddingEdges,
    which: usize,
    tokens: &[Token],
    bases: &LengthBases<'_>,
) -> bool {
    set(
        &mut edges[which],
        parse_non_negative_length_percentage(tokens, bases),
    )
}

/// The CSS-wide keywords (css-cascade-5 §7.3), which every property
/// accepts in place of its own value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CssWide {
    Inherit,
    Initial,
    Unset,
}

/// The CSS-wide keyword `tokens` are, alone but for white space.
pub(crate) fn css_wide_keyword(tokens: &[Token]) -> Option<CssWide> {
    match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "inherit" => Some(CssWide::Inherit),
        "initial" => Some(CssWide::Initial),
        "unset" => Some(CssWide::Unset),
        _ => None,
    }
}

/// The longhands `all` sets: every one the engine computes but
/// `direction` and `unicode-bidi` (Cascade 5 section 3.1), the
/// flow-relative ones as the physical ones they name (D74).
pub fn all_longhands() -> impl Iterator<Item = &'static str> {
    crate::serialize::COMPUTED_PROPERTIES
        .iter()
        .copied()
        .filter(|name| !matches!(*name, "direction" | "unicode-bidi"))
        .filter(|name| !LOGICAL_LONGHANDS.contains(name))
}

/// Whether `name` is an inherited property (css-cascade-5 §7.1 and
/// each property's own definition): what `unset` means for it.
pub(crate) fn is_inherited(name: &str) -> bool {
    matches!(
        name,
        "color"
            | "color-scheme"
            | "font-size"
            | "font-family"
            | "font"
            | "font-weight"
            | "font-style"
            | "font-stretch"
            | "font-variant"
            | "font-variant-caps"
            | "font-variant-ligatures"
            | "font-variant-alternates"
            | "font-variant-numeric"
            | "font-variant-east-asian"
            | "font-variant-position"
            | "font-variant-emoji"
            | "font-feature-settings"
            | "font-kerning"
            | "line-height"
            | "text-align"
            | "text-transform"
            | "white-space"
            | "white-space-collapse"
            | "text-wrap-mode"
            | "text-wrap"
            | "text-wrap-style"
            | "text-indent"
            | "tab-size"
            | "line-break"
            | "hyphens"
            | "hyphenate-character"
            | "hyphenate-limit-chars"
            | "hyphenate-limit-lines"
            | "text-autospace"
            | "font-palette"
            | "text-spacing-trim"
            | "ruby-position"
            | "ruby-align"
            | "math-style"
            | "hanging-punctuation"
            | "word-space-transform"
            | "text-fit"
            | "overflow-wrap"
            | "word-break"
            | "visibility"
            | "interactivity"
            | "pointer-events"
            | "text-shadow"
            | "letter-spacing"
            | "word-spacing"
            | "border-collapse"
            | "border-spacing"
            | "caption-side"
            | "cursor"
            | "empty-cells"
            | "quotes"
            | "direction"
            | "orphans"
            | "widows"
            | "print-color-adjust"
            | "list-style"
            | "list-style-type"
            | "list-style-position"
            | "list-style-image"
            | "text-underline-offset"
            | "text-underline-position"
            | "text-align-all"
            | "text-align-last"
            | "text-justify"
            | "image-orientation"
            | "image-rendering"
    ) || svg::is_inherited(name)
}

/// Applies `name: <keyword>`: the parent's computed value for
/// `inherit`, the initial value for `initial`, whichever the property's
/// inheritance says for `unset`. `font-size` is handled in the first
/// pass of [`compute_style`] and ignored here. Says whether `name` is a
/// property this engine knows.
pub(super) fn apply_css_wide(
    style: &mut ComputedStyle,
    name: &str,
    keyword: CssWide,
    parent: &ComputedStyle,
    border_color_set: &mut [bool; 4],
) -> bool {
    let initial = ComputedStyle::default();
    let from_parent = match keyword {
        CssWide::Inherit => true,
        CssWide::Initial => false,
        CssWide::Unset => is_inherited(name),
    };
    let src = if from_parent { parent } else { &initial };
    // A flow-relative property's physical ones, by the element's
    // direction (D74).
    if let Some(mapped) = logical::map(name, style.direction) {
        return match mapped {
            logical::Mapped::One(physical) => {
                apply_css_wide(style, &physical, keyword, parent, border_color_set)
            }
            logical::Mapped::Pair([start, end]) | logical::Mapped::Both([start, end]) => {
                apply_css_wide(style, &start, keyword, parent, border_color_set)
                    && apply_css_wide(style, &end, keyword, parent, border_color_set)
            }
        };
    }
    if timelines::is_timeline_property(name) {
        timelines::copy(style, src, name);
        return true;
    }
    match name {
        // Every longhand but `direction` and `unicode-bidi` (Cascade 5
        // section 3.1).
        // `color` and `font-size` are the cascade's first passes'.
        "all" => {
            for longhand in all_longhands().filter(|l| !matches!(*l, "color" | "font-size")) {
                apply_css_wide(style, longhand, keyword, parent, border_color_set);
            }
        }
        "color" => style.color = src.color,
        "color-scheme" => style.color_scheme = src.color_scheme.clone(),
        "direction" => style.direction = src.direction,
        "background-color" => {
            style.background_color = src.background_color;
            keep_color_mix(style, src.background().color_mix.clone());
        }
        "background" => {
            style.background_color = src.background_color;
            style.background = src.background.clone();
        }
        "background-image" => copy_background(style, src, |b, s| b.image = s.image.clone()),
        "background-repeat" => copy_background(style, src, |b, s| b.repeat = s.repeat.clone()),
        "background-position" => copy_background(style, src, |b, s| {
            b.position_x = s.position_x.clone();
            b.position_y = s.position_y.clone();
        }),
        "background-position-x" => {
            copy_background(style, src, |b, s| b.position_x = s.position_x.clone())
        }
        "background-position-y" => {
            copy_background(style, src, |b, s| b.position_y = s.position_y.clone())
        }
        "background-size" => copy_background(style, src, |b, s| b.size = s.size.clone()),
        "background-origin" => copy_background(style, src, |b, s| b.origin = s.origin.clone()),
        "background-clip" => copy_background(style, src, |b, s| b.clip = s.clip.clone()),
        "background-attachment" => {
            copy_background(style, src, |b, s| b.attachment = s.attachment.clone())
        }
        "border-image" => style.border_image = src.border_image.clone(),
        "border-radius" => style.radii = src.radii.clone(),
        "border-top-left-radius"
        | "border-top-right-radius"
        | "border-bottom-right-radius"
        | "border-bottom-left-radius" => {
            let corner = corner_of(name);
            style.radii_mut().0[corner] = src.radii().0[corner].clone();
        }
        "border-image-source" => copy_border_image(style, src, |b, s| b.source = s.source.clone()),
        "border-image-slice" => copy_border_image(style, src, |b, s| {
            b.slice = s.slice;
            b.fill = s.fill;
        }),
        "border-image-width" => copy_border_image(style, src, |b, s| b.width = s.width.clone()),
        "border-image-outset" => copy_border_image(style, src, |b, s| b.outset = s.outset),
        "border-image-repeat" => copy_border_image(style, src, |b, s| b.repeat = s.repeat),
        "font-size" => {} // the first pass, see `compute_style`
        "font-family" => style.font_mut().family = src.font().family.clone(),
        // Its size is the first pass's.
        "font" => {
            style.font = src.font.clone();
        }
        "font-weight" => style.font_mut().weight = src.font().weight,
        "font-style" => style.font_mut().style = src.font().style,
        "font-stretch" => style.font_mut().stretch = src.font().stretch,
        "font-variant" => style.font_mut().variant = src.font().variant.clone(),
        "font-variant-ligatures"
        | "font-variant-caps"
        | "font-variant-alternates"
        | "font-variant-numeric"
        | "font-variant-east-asian"
        | "font-variant-position"
        | "font-variant-emoji" => {
            let value = fonts::variant_value(&src.font().variant, name).map(str::to_owned);
            let font = style.font_mut();
            if let (Some(value), Some(field)) = (
                value,
                fonts::variant_field(Arc::make_mut(&mut font.variant), name),
            ) {
                *field = value;
            }
        }
        "font-feature-settings" => style.font_mut().features = src.font().features.clone(),
        "font-kerning" => style.font_mut().kerning = src.font().kerning,
        "line-height" => style.font_mut().line_height = src.font().line_height,
        "display" => {
            style.display = src.display;
            style.flow_root = src.flow_root;
        }
        "text-align" => {
            style.text_align = src.text_align;
            style.text_align_last = src.text_align_last;
            style.legacy_align = src.legacy_align;
        }
        "text-align-all" => style.text_align = src.text_align,
        "text-align-last" => style.text_align_last = src.text_align_last,
        "text-justify" => style.text_justify = src.text_justify,
        "text-transform" => {
            style.text_transform = src.text_transform;
            copy_text(style, src, |t, s| t.transform_extra = s.transform_extra);
        }
        "white-space" => style.white_space = src.white_space,
        "white-space-collapse" => style.white_space.collapse = src.white_space.collapse,
        "text-wrap-mode" => style.white_space.wrap = src.white_space.wrap,
        "text-wrap" => {
            style.white_space.wrap = src.white_space.wrap;
            copy_text(style, src, |t, s| t.text_wrap_style = s.text_wrap_style);
        }
        "text-wrap-style" => copy_text(style, src, |t, s| t.text_wrap_style = s.text_wrap_style),
        "text-indent" => copy_text(style, src, |t, s| t.text_indent = s.text_indent.clone()),
        "tab-size" => copy_text(style, src, |t, s| t.tab_size = s.tab_size),
        "line-break" => copy_text(style, src, |t, s| t.line_break = s.line_break),
        "hyphens" => copy_text(style, src, |t, s| t.hyphens = s.hyphens),
        "hyphenate-character" => copy_text(style, src, |t, s| {
            t.hyphenate_character = s.hyphenate_character.clone()
        }),
        "hyphenate-limit-chars" => copy_text(style, src, |t, s| {
            t.hyphenate_limit_chars = s.hyphenate_limit_chars
        }),
        "hyphenate-limit-lines" => copy_text(style, src, |t, s| {
            t.hyphenate_limit_lines = s.hyphenate_limit_lines
        }),
        "text-autospace" => copy_text(style, src, |t, s| t.text_autospace = s.text_autospace),
        "font-palette" => copy_text(style, src, |t, s| t.font_palette = s.font_palette.clone()),
        "text-spacing-trim" => {
            copy_text(style, src, |t, s| t.text_spacing_trim = s.text_spacing_trim)
        }
        "ruby-position" => copy_text(style, src, |t, s| t.ruby_position = s.ruby_position),
        "ruby-align" => copy_text(style, src, |t, s| t.ruby_align = s.ruby_align),
        "math-style" => copy_text(style, src, |t, s| t.math_style = s.math_style),
        "hanging-punctuation" => copy_text(style, src, |t, s| {
            t.hanging_punctuation = s.hanging_punctuation
        }),
        "word-space-transform" => copy_text(style, src, |t, s| {
            t.word_space_transform = s.word_space_transform
        }),
        "text-fit" => copy_text(style, src, |t, s| t.text_fit = s.text_fit),
        "text-group-align" => copy_text(style, src, |t, s| t.text_group_align = s.text_group_align),
        "unicode-bidi" => copy_text(style, src, |t, s| t.unicode_bidi = s.unicode_bidi),
        "overflow-wrap" => style.overflow_wrap = src.overflow_wrap,
        "word-break" => style.word_break = src.word_break,
        "visibility" => style.visibility = src.visibility,
        "text-shadow" => copy_decoration(style, src, |d, s| d.text_shadow = s.text_shadow.clone()),
        "letter-spacing" => {
            style.letter_spacing = src.letter_spacing;
            copy_text(style, src, |t, s| {
                t.letter_spacing = s.letter_spacing.clone()
            });
        }
        "word-spacing" => {
            style.word_spacing = src.word_spacing;
            copy_text(style, src, |t, s| t.word_spacing = s.word_spacing.clone());
        }
        "width" => style.width = src.width.clone(),
        "height" => style.height = src.height.clone(),
        "margin" => style.margin = src.margin.clone(),
        "margin-top" => style.margin[TOP] = src.margin[TOP].clone(),
        "margin-right" => style.margin[RIGHT] = src.margin[RIGHT].clone(),
        "margin-bottom" => style.margin[BOTTOM] = src.margin[BOTTOM].clone(),
        "margin-left" => style.margin[LEFT] = src.margin[LEFT].clone(),
        "padding" => style.padding = src.padding.clone(),
        "padding-top" => style.padding[TOP] = src.padding[TOP].clone(),
        "padding-right" => style.padding[RIGHT] = src.padding[RIGHT].clone(),
        "padding-bottom" => style.padding[BOTTOM] = src.padding[BOTTOM].clone(),
        "padding-left" => style.padding[LEFT] = src.padding[LEFT].clone(),
        "border-width" => style.border_width = src.border_width,
        "border-top-width" => style.border_width[TOP] = src.border_width[TOP],
        "border-right-width" => style.border_width[RIGHT] = src.border_width[RIGHT],
        "border-bottom-width" => style.border_width[BOTTOM] = src.border_width[BOTTOM],
        "border-left-width" => style.border_width[LEFT] = src.border_width[LEFT],
        "border-style" => style.border_style = src.border_style,
        "border-top-style" => style.border_style[TOP] = src.border_style[TOP],
        "border-right-style" => style.border_style[RIGHT] = src.border_style[RIGHT],
        "border-bottom-style" => style.border_style[BOTTOM] = src.border_style[BOTTOM],
        "border-left-style" => style.border_style[LEFT] = src.border_style[LEFT],
        "border-top-color" | "border-right-color" | "border-bottom-color" | "border-left-color" => {
            let side = match name {
                "border-top-color" => TOP,
                "border-right-color" => RIGHT,
                "border-bottom-color" => BOTTOM,
                _ => LEFT,
            };
            if from_parent {
                style.border_color[side] = parent.border_color[side];
            }
            border_color_set[side] = from_parent;
        }
        "border-top" | "border-right" | "border-bottom" | "border-left" => {
            let side = match name {
                "border-top" => TOP,
                "border-right" => RIGHT,
                "border-bottom" => BOTTOM,
                _ => LEFT,
            };
            style.border_width[side] = src.border_width[side];
            style.border_style[side] = src.border_style[side];
            if from_parent {
                style.border_color[side] = parent.border_color[side];
            }
            border_color_set[side] = from_parent;
        }
        "overflow" => (style.overflow_x, style.overflow_y) = (src.overflow_x, src.overflow_y),
        "overflow-x" => style.overflow_x = src.overflow_x,
        "overflow-y" => style.overflow_y = src.overflow_y,
        "box-sizing" => style.box_sizing = src.box_sizing,
        "min-width" => style.min_width = src.min_width.clone(),
        "max-width" => style.max_width = src.max_width.clone(),
        "min-height" => style.min_height = src.min_height.clone(),
        "max-height" => style.max_height = src.max_height.clone(),
        "float" => {
            style.float = src.float;
            style.flow_relative.float = src.flow_relative.float;
        }
        "clear" => {
            style.clear = src.clear;
            style.flow_relative.clear = src.flow_relative.clear;
        }
        "resize" => copy_effects(style, src, |e, s| e.resize = s.resize),
        "appearance" => copy_effects(style, src, |e, s| e.appearance = s.appearance),
        "container-type" => style.container_type = src.container_type,
        "container-name" => style.container_names = src.container_names.clone(),
        "container" => {
            style.container_type = src.container_type;
            style.container_names = src.container_names.clone();
        }
        "position" => style.position = src.position,
        "top" | "right" | "bottom" | "left" => {
            let side = edge_index(name);
            style.inset[side] = src.inset[side].clone();
        }
        "inset" => style.inset = src.inset.clone(),
        "z-index" => style.z_index = src.z_index,
        "table-layout" => style.table_layout = src.table_layout,
        "border-collapse" => style.border_collapse = src.border_collapse,
        "border-spacing" => style.border_spacing = src.border_spacing,
        "caption-side" => style.caption_side = src.caption_side,
        "outline" => copy_outline(style, src, |o, s| {
            o.style = s.style;
            o.width = s.width;
            o.color = s.color;
        }),
        "outline-style" => copy_outline(style, src, |o, s| o.style = s.style),
        "outline-width" => copy_outline(style, src, |o, s| o.width = s.width),
        "outline-color" => copy_outline(style, src, |o, s| o.color = s.color),
        "outline-offset" => copy_outline(style, src, |o, s| o.offset = s.offset),
        "cursor" => {
            style.cursor = src.cursor;
            let images = &src.image().cursor_images;
            if !images.is_empty() || !style.image().cursor_images.is_empty() {
                style.image_mut().cursor_images = Arc::clone(images);
            }
        }
        "empty-cells" => style.empty_cells = src.empty_cells,
        "vertical-align" => style.vertical_align = src.vertical_align.clone(),
        "content" => style.content = src.content.clone(),
        "quotes" => style.quotes = src.quotes.clone(),
        "flex-direction" => style.flex_direction = src.flex_direction,
        "flex-wrap" => style.flex_wrap = src.flex_wrap,
        "flex-flow" => {
            style.flex_direction = src.flex_direction;
            style.flex_wrap = src.flex_wrap;
        }
        "order" => style.order = src.order,
        "reading-flow" => copy_grid(style, src, |g, s| g.reading_flow = s.reading_flow),
        "reading-order" => copy_grid(style, src, |g, s| g.reading_order = s.reading_order),
        "contain" => copy_containment(style, src, |c, s| c.contain = s.contain),
        "content-visibility" => copy_containment(style, src, |c, s| {
            c.content_visibility = s.content_visibility
        }),
        "contain-intrinsic-size" => copy_containment(style, src, |c, s| c.intrinsic = s.intrinsic),
        "contain-intrinsic-width" | "contain-intrinsic-inline-size" => {
            copy_containment(style, src, |c, s| c.intrinsic[0] = s.intrinsic[0])
        }
        "contain-intrinsic-height" | "contain-intrinsic-block-size" => {
            copy_containment(style, src, |c, s| c.intrinsic[1] = s.intrinsic[1])
        }
        "flex-grow" => style.flex_grow = src.flex_grow,
        "flex-shrink" => style.flex_shrink = src.flex_shrink,
        "flex-basis" => style.flex_basis = src.flex_basis.clone(),
        "flex" => {
            style.flex_grow = src.flex_grow;
            style.flex_shrink = src.flex_shrink;
            style.flex_basis = src.flex_basis.clone();
        }
        "justify-content" => style.justify_content = src.justify_content,
        "align-content" => style.align_content = src.align_content,
        "place-content" => {
            style.align_content = src.align_content;
            style.justify_content = src.justify_content;
        }
        "align-items" => style.align_items = src.align_items,
        "align-self" => style.align_self = src.align_self,
        // `justify-items`' initial value, `legacy`, computes against the
        // parent's (css-align-3 §6.1).
        "justify-items" | "place-items" => {
            if name == "place-items" {
                style.align_items = src.align_items;
            }
            let value = if from_parent {
                parent.grid().justify_items
            } else {
                JustifyItems::legacy_under(parent.grid().justify_items)
            };
            if style.grid.is_some() || value != JustifyItems::NORMAL {
                style.grid_mut().justify_items = value;
            }
        }
        "justify-self" | "place-self" => {
            if name == "place-self" {
                style.align_self = src.align_self;
            }
            copy_grid(style, src, |g, s| g.justify_self = s.justify_self);
        }
        "grid-template-columns" => copy_grid(style, src, |g, s| {
            g.template_columns = s.template_columns.clone()
        }),
        "grid-template-rows" => {
            copy_grid(style, src, |g, s| g.template_rows = s.template_rows.clone())
        }
        "grid-template-areas" => copy_grid(style, src, |g, s| {
            g.template_areas = s.template_areas.clone()
        }),
        "grid-template" => copy_grid(style, src, |g, s| {
            g.template_columns = s.template_columns.clone();
            g.template_rows = s.template_rows.clone();
            g.template_areas = s.template_areas.clone();
        }),
        "grid-auto-columns" => {
            copy_grid(style, src, |g, s| g.auto_columns = s.auto_columns.clone())
        }
        "grid-auto-rows" => copy_grid(style, src, |g, s| g.auto_rows = s.auto_rows.clone()),
        "grid-auto-flow" => copy_grid(style, src, |g, s| g.auto_flow = s.auto_flow),
        "grid" => copy_grid(style, src, |g, s| {
            g.template_columns = s.template_columns.clone();
            g.template_rows = s.template_rows.clone();
            g.template_areas = s.template_areas.clone();
            g.auto_columns = s.auto_columns.clone();
            g.auto_rows = s.auto_rows.clone();
            g.auto_flow = s.auto_flow;
        }),
        "grid-row-start" => copy_grid(style, src, |g, s| g.row_start = s.row_start.clone()),
        "grid-row-end" => copy_grid(style, src, |g, s| g.row_end = s.row_end.clone()),
        "grid-column-start" => {
            copy_grid(style, src, |g, s| g.column_start = s.column_start.clone())
        }
        "grid-column-end" => copy_grid(style, src, |g, s| g.column_end = s.column_end.clone()),
        "grid-row" => copy_grid(style, src, |g, s| {
            g.row_start = s.row_start.clone();
            g.row_end = s.row_end.clone();
        }),
        "grid-column" => copy_grid(style, src, |g, s| {
            g.column_start = s.column_start.clone();
            g.column_end = s.column_end.clone();
        }),
        "grid-area" => copy_grid(style, src, |g, s| {
            g.row_start = s.row_start.clone();
            g.row_end = s.row_end.clone();
            g.column_start = s.column_start.clone();
            g.column_end = s.column_end.clone();
        }),
        "transform" => copy_effects(style, src, |e, s| e.transform = s.transform.clone()),
        "transform-origin" => copy_effects(style, src, |e, s| {
            e.transform_origin = s.transform_origin.clone()
        }),
        "transform-box" => copy_effects(style, src, |e, s| e.transform_box = s.transform_box),
        "translate" => copy_effects(style, src, |e, s| e.translate = s.translate.clone()),
        "rotate" => copy_effects(style, src, |e, s| e.rotate = s.rotate),
        "scale" => copy_effects(style, src, |e, s| e.scale = s.scale),
        "transform-style" => copy_effects(style, src, |e, s| e.transform_style = s.transform_style),
        "perspective" => copy_effects(style, src, |e, s| e.perspective = s.perspective),
        "perspective-origin" => copy_effects(style, src, |e, s| {
            e.perspective_origin = s.perspective_origin.clone()
        }),
        "backface-visibility" => copy_effects(style, src, |e, s| {
            e.backface_visibility = s.backface_visibility
        }),
        "overlay" => copy_effects(style, src, |e, s| e.overlay = s.overlay),
        "scroll-behavior" => copy_effects(style, src, |e, s| {
            e.scroll_behavior_smooth = s.scroll_behavior_smooth
        }),
        "interactivity" => style.interactivity_inert = src.interactivity_inert,
        "pointer-events" => style.pointer_events = src.pointer_events,
        "interest-delay-start" => {
            copy_effects(style, src, |e, s| e.interest_delay[0] = s.interest_delay[0])
        }
        "interest-delay-end" => {
            copy_effects(style, src, |e, s| e.interest_delay[1] = s.interest_delay[1])
        }
        "interest-delay" => copy_effects(style, src, |e, s| e.interest_delay = s.interest_delay),
        "scroll-snap-type" => {
            copy_effects(style, src, |e, s| e.scroll_snap_type = s.scroll_snap_type)
        }
        "scroll-snap-align" => {
            copy_effects(style, src, |e, s| e.scroll_snap_align = s.scroll_snap_align)
        }
        "scroll-snap-stop" => copy_effects(style, src, |e, s| {
            e.scroll_snap_stop_always = s.scroll_snap_stop_always
        }),
        "scroll-initial-target" => copy_effects(style, src, |e, s| {
            e.scroll_initial_target = s.scroll_initial_target
        }),
        "scroll-margin" => copy_effects(style, src, |e, s| e.scroll_margin = s.scroll_margin),
        "scroll-padding" => copy_effects(style, src, |e, s| {
            e.scroll_padding = s.scroll_padding.clone()
        }),
        "scroll-margin-top"
        | "scroll-margin-right"
        | "scroll-margin-bottom"
        | "scroll-margin-left" => {
            let side = side_of(name);
            copy_effects(style, src, |e, s| {
                e.scroll_margin[side] = s.scroll_margin[side]
            })
        }
        "scroll-padding-top"
        | "scroll-padding-right"
        | "scroll-padding-bottom"
        | "scroll-padding-left" => {
            let side = side_of(name);
            copy_effects(style, src, |e, s| {
                e.scroll_padding[side] = s.scroll_padding[side].clone()
            })
        }
        "opacity" => copy_effects(style, src, |e, s| e.opacity = s.opacity),
        "box-shadow" => copy_effects(style, src, |e, s| e.box_shadow = s.box_shadow.clone()),
        "filter" => copy_effects(style, src, |e, s| e.filter = s.filter.clone()),
        "will-change" => copy_effects(style, src, |e, s| e.will_change = s.will_change),
        "transition-property" => copy_motion(style, src, |m, s| {
            m.transition_property = s.transition_property.clone()
        }),
        "transition-duration" => copy_motion(style, src, |m, s| {
            m.transition_duration = s.transition_duration.clone()
        }),
        "transition-timing-function" => copy_motion(style, src, |m, s| {
            m.transition_timing_function = s.transition_timing_function.clone()
        }),
        "transition-delay" => copy_motion(style, src, |m, s| {
            m.transition_delay = s.transition_delay.clone()
        }),
        "transition-behavior" => copy_motion(style, src, |m, s| {
            m.transition_behavior = s.transition_behavior.clone()
        }),
        "transition" => copy_motion(style, src, |m, s| {
            m.transition_property = s.transition_property.clone();
            m.transition_duration = s.transition_duration.clone();
            m.transition_timing_function = s.transition_timing_function.clone();
            m.transition_delay = s.transition_delay.clone();
            m.transition_behavior = s.transition_behavior.clone();
        }),
        "animation-name" => copy_motion(style, src, |m, s| {
            m.animation_name = s.animation_name.clone()
        }),
        "animation-duration" => copy_motion(style, src, |m, s| {
            m.animation_duration = s.animation_duration.clone()
        }),
        "animation-timing-function" => copy_motion(style, src, |m, s| {
            m.animation_timing_function = s.animation_timing_function.clone()
        }),
        "animation-iteration-count" => copy_motion(style, src, |m, s| {
            m.animation_iteration_count = s.animation_iteration_count.clone()
        }),
        "animation-direction" => copy_motion(style, src, |m, s| {
            m.animation_direction = s.animation_direction.clone()
        }),
        "animation-play-state" => copy_motion(style, src, |m, s| {
            m.animation_play_state = s.animation_play_state.clone()
        }),
        "animation-delay" => copy_motion(style, src, |m, s| {
            m.animation_delay = s.animation_delay.clone()
        }),
        "animation-fill-mode" => copy_motion(style, src, |m, s| {
            m.animation_fill_mode = s.animation_fill_mode.clone()
        }),
        "animation-composition" => copy_motion(style, src, |m, s| {
            m.animation_composition = s.animation_composition.clone()
        }),
        "animation" => copy_motion(style, src, |m, s| {
            m.animation_name = s.animation_name.clone();
            m.animation_duration = s.animation_duration.clone();
            m.animation_timing_function = s.animation_timing_function.clone();
            m.animation_iteration_count = s.animation_iteration_count.clone();
            m.animation_direction = s.animation_direction.clone();
            m.animation_play_state = s.animation_play_state.clone();
            m.animation_delay = s.animation_delay.clone();
            m.animation_fill_mode = s.animation_fill_mode.clone();
            m.animation_composition = s.animation_composition.clone();
            m.animation_timeline = s.animation_timeline.clone();
            m.animation_range_start = s.animation_range_start.clone();
            m.animation_range_end = s.animation_range_end.clone();
        }),
        "break-before" | "page-break-before" => {
            copy_fragmentation(style, src, |f, s| f.break_before = s.break_before)
        }
        "break-after" | "page-break-after" => {
            copy_fragmentation(style, src, |f, s| f.break_after = s.break_after)
        }
        "break-inside" | "page-break-inside" => {
            copy_fragmentation(style, src, |f, s| f.break_inside = s.break_inside)
        }
        "orphans" => copy_fragmentation(style, src, |f, s| f.orphans = s.orphans),
        "counter-reset" => copy_lists(style, src, |l, s| l.counter_reset = s.counter_reset.clone()),
        "counter-increment" => copy_lists(style, src, |l, s| {
            l.counter_increment = s.counter_increment.clone()
        }),
        "counter-set" => copy_lists(style, src, |l, s| l.counter_set = s.counter_set.clone()),
        "list-style-type" => copy_lists(style, src, |l, s| {
            l.list_style_type = s.list_style_type.clone()
        }),
        "list-style-position" => copy_lists(style, src, |l, s| {
            l.list_style_position = s.list_style_position
        }),
        "list-style-image" => copy_lists(style, src, |l, s| {
            l.list_style_image = s.list_style_image.clone()
        }),
        "list-style" => copy_lists(style, src, |l, s| {
            l.list_style_type = s.list_style_type.clone();
            l.list_style_position = s.list_style_position;
            l.list_style_image = s.list_style_image.clone();
        }),
        "aspect-ratio" => copy_image(style, src, |i, s| i.aspect_ratio = s.aspect_ratio),
        "object-fit" => copy_image(style, src, |i, s| i.object_fit = s.object_fit),
        "object-position" => copy_image(style, src, |i, s| {
            i.object_position = s.object_position.clone()
        }),
        "image-orientation" => {
            copy_image(style, src, |i, s| i.image_orientation = s.image_orientation)
        }
        "image-rendering" => copy_image(style, src, |i, s| i.image_rendering = s.image_rendering),
        "text-decoration-line" => copy_decoration(style, src, |d, s| d.line = s.line),
        "text-decoration-style" => copy_decoration(style, src, |d, s| d.style = s.style),
        "text-decoration-color" => copy_decoration(style, src, |d, s| d.color = s.color),
        "text-decoration-thickness" => {
            copy_decoration(style, src, |d, s| d.thickness = s.thickness.clone())
        }
        "text-decoration" => copy_decoration(style, src, |d, s| {
            d.line = s.line;
            d.style = s.style;
            d.color = s.color;
            d.thickness = s.thickness.clone();
        }),
        "text-underline-offset" => copy_decoration(style, src, |d, s| {
            d.underline_offset = s.underline_offset.clone()
        }),
        "text-underline-position" => copy_decoration(style, src, |d, s| {
            d.underline_position = s.underline_position
        }),
        "widows" => copy_fragmentation(style, src, |f, s| f.widows = s.widows),
        "print-color-adjust" => copy_fragmentation(style, src, |f, s| {
            f.print_color_adjust = s.print_color_adjust
        }),
        "row-gap" => style.row_gap = src.row_gap.clone(),
        "column-gap" => style.column_gap = src.column_gap.clone(),
        "gap" => {
            style.row_gap = src.row_gap.clone();
            style.column_gap = src.column_gap.clone();
        }
        "border-color" => {
            // The parent's border color is a real color; the initial
            // value is `currentcolor`, resolved once the cascade is done.
            if from_parent {
                style.border_color = parent.border_color;
            }
            *border_color_set = [from_parent; 4];
        }
        "border" => {
            style.border_width = src.border_width;
            style.border_style = src.border_style;
            style.border_image = src.border_image.clone();
            if from_parent {
                style.border_color = parent.border_color;
            }
            *border_color_set = [from_parent; 4];
        }
        // SVG's (M32); else a property this engine does not know:
        // ignored, as ever.
        _ => return svg::copy(style, src, name),
    }
    true
}

/// Applies a flow-relative declaration as the physical ones `mapped`
/// names (D74): a longhand as its physical longhand; a shorthand's one or
/// two values to its start and end, or its whole value to both sides, all
/// or, when one is invalid, none.
fn apply_logical(
    style: &mut ComputedStyle,
    mapped: logical::Mapped,
    value: &[Token],
    bases: &LengthBases<'_>,
    parent: &ComputedStyle,
    border_color_set: &mut [bool; 4],
) -> bool {
    dom::hook!("style::apply_logical");
    let groups;
    let (names, values): ([String; 2], [&[Token]; 2]) = match mapped {
        logical::Mapped::One(physical) => {
            return apply_declaration(style, &physical, value, bases, parent, border_color_set);
        }
        logical::Mapped::Both(sides) => (sides, [value, value]),
        logical::Mapped::Pair(sides) => {
            groups = split_components(value);
            match groups.as_slice() {
                [one] => (sides, [one.as_slice(), one.as_slice()]),
                [start, end] => (sides, [start.as_slice(), end.as_slice()]),
                _ => return false,
            }
        }
    };
    let mut trial = style.clone();
    let mut set = *border_color_set;
    let applied = names
        .iter()
        .zip(values)
        .all(|(name, value)| apply_declaration(&mut trial, name, value, bases, parent, &mut set));
    if applied {
        *style = trial;
        *border_color_set = set;
    }
    applied
}

/// Like [`set_edge`], for a `margin-*` longhand (which additionally
/// accepts `auto`).
fn set_margin_edge(
    edges: &mut MarginEdges,
    which: usize,
    tokens: &[Token],
    bases: &LengthBases<'_>,
) -> bool {
    set(
        &mut edges[which],
        parse_length_percentage_or_auto(tokens, bases),
    )
}

/// Expands a 1–4 value list into `[top, right, bottom, left]` per CSS2
/// §8.3's box-shorthand expansion rule (shared by `margin`, `padding`,
/// and `border-width` — only the per-value parser differs).
pub(super) fn expand_1_to_4<T: Clone>(values: &[T]) -> Option<[T; 4]> {
    let [a, b, c, d] = match values {
        [a] => [a, a, a, a],
        [a, b] => [a, b, a, b],
        [a, b, c] => [a, b, c, b],
        [a, b, c, d] => [a, b, c, d],
        _ => return None,
    };
    Some([a.clone(), b.clone(), c.clone(), d.clone()])
}

/// Expands the `padding` box shorthand — like [`parse_box_shorthand`],
/// but each value may also be a percentage.
fn parse_padding_shorthand(tokens: &[Token], bases: &LengthBases<'_>) -> Option<PaddingEdges> {
    let groups = split_components(tokens);
    let values: Option<Vec<LengthPercentage>> = groups
        .iter()
        .map(|g| parse_non_negative_length_percentage(g, bases))
        .collect();
    expand_1_to_4(&values?)
}

/// A `scroll-padding` side: `auto`, or a length or percentage not
/// below zero.
fn parse_scroll_padding(tokens: &[Token], bases: &LengthBases<'_>) -> Option<LengthPercentageAuto> {
    if is_auto(tokens) {
        return Some(LengthPercentageAuto::Auto);
    }
    parse_non_negative_length_percentage(tokens, bases).map(|v| match v {
        LengthPercentage::Px(px) => LengthPercentageAuto::Px(px),
        LengthPercentage::Percent(p) => LengthPercentageAuto::Percent(p),
        LengthPercentage::Calc(c) => LengthPercentageAuto::Calc(c),
    })
}

/// The side a `-top`, `-right`, `-bottom` or `-left` property names.
pub(crate) fn side_of(name: &str) -> usize {
    if name.ends_with("-top") {
        TOP
    } else if name.ends_with("-right") {
        RIGHT
    } else if name.ends_with("-bottom") {
        BOTTOM
    } else {
        LEFT
    }
}

/// Expands the `margin` box shorthand — like [`parse_box_shorthand`],
/// but each value may also be a percentage or `auto`.
pub(super) fn parse_margin_shorthand(
    tokens: &[Token],
    bases: &LengthBases<'_>,
) -> Option<MarginEdges> {
    let groups = split_components(tokens);
    let values: Option<Vec<LengthPercentageAuto>> = groups
        .iter()
        .map(|g| parse_length_percentage_or_auto(g, bases))
        .collect();
    expand_1_to_4(&values?)
}

/// The `border` shorthand and the `border-{side}` ones: any order, any
/// subset, of a width, a style keyword, and a color, written to every
/// side in `sides`. Using a shorthand always resets the parts it
/// doesn't mention to their initial value (real shorthand semantics):
/// `medium` for the width, `none` for the style, and an omitted color
/// re-enables the `currentcolor` default applied once the whole cascade
/// for this element is done (see [`compute_style`]).
fn apply_border_shorthand(
    style: &mut ComputedStyle,
    sides: &[usize],
    tokens: &[Token],
    bases: &LengthBases<'_>,
    border_color_set: &mut [bool; 4],
) -> bool {
    let mut width = None;
    let mut border_style = None;
    let mut color = None;
    let groups = split_components(tokens);
    if groups.is_empty() {
        return false; // `border: ;` has no component: an invalid declaration, ignored
    }
    for g in groups {
        if width.is_none()
            && let Some(w) = parse_border_width(&g, bases)
        {
            width = Some(w);
        } else if border_style.is_none()
            && let Some(s) = parse_border_style(&g)
        {
            border_style = Some(s);
        } else if color.is_none()
            && let Some(c) = parse_border_color(&g, bases.colors())
        {
            color = Some(c);
        } else {
            return false; // an unrecognized (or repeated) part: drop the whole shorthand
        }
    }
    for &side in sides {
        style.border_width[side] = width.unwrap_or(3.0);
        style.border_style[side] = border_style.unwrap_or(BorderStyle::None);
        write_border_color(style, side, color.flatten(), border_color_set);
    }
    true
}
