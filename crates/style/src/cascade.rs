//! The cascade: origin sorting, specificity, inheritance, and property
//! parsing — turning a [`dom::Document`] plus its stylesheets into
//! [`Styles`], each element's computed style by its [`dom::NodeId`]
//! (roadmap M5, M13).
//!
//! Scope of this milestone, deliberately:
//!
//! * At-rules (M20): the style rules inside `@media`, `@supports` and
//!   `@layer` blocks, to any depth, apply as `crate::rule_set` says:
//!   `@media` lists evaluated against [`CascadeContext::media`] at each
//!   cascade, `@supports` decided once, and the declarations sorted by
//!   their cascade layers. Every other at-rule's rules are passed over.
//! * Colors: hex (`#rgb`/`#rgba`/`#rrggbb`/`#rrggbbaa`), CSS Color
//!   4's 148 names (M17; eighteen before), `rgb()` (M25), `hsl()` and
//!   `hwb()` (M30).
//! * Lengths (M10.1): `px`, the absolute units (`in`, `cm`, `mm`, `q`,
//!   `pt`, `pc`), `em`, `rem`, `ex`, `ch`, and the viewport units `vw`,
//!   `vh`, `vmin`, `vmax`. The relative ones resolve here, against the
//!   [`CascadeContext`] the caller gives: the viewport for the viewport
//!   units (zero when none is given, and [`Styles::uses_viewport_units`]
//!   says whether any were met, so a caller can recascade on a viewport
//!   change only when it matters), and a [`FontMeasure`] for `ex` and
//!   `ch` (half an em each without one, the fallbacks css-values-4
//!   allows). Percentages for `width`, `height`, `margin` and `padding`
//!   are kept as written: what they are percentages of is the containing
//!   block's, which only layout knows. `font-size: <percentage>` is of the
//!   parent's font size and resolves here.
//! * `display`: `block`, `inline`, `inline-block` and `none` (M5.1's
//!   own v1 scope, plus M10.4's `inline-block`), the table values of
//!   CSS2 §17.2 (M12), `flex` and `inline-flex` with the Compatibility
//!   Standard's `-webkit-` forms of the two (M17), and `grid` and
//!   `inline-grid` (M18).
//! * Flexbox (M17): `flex-direction`, `flex-wrap`, `flex-flow`, `order`,
//!   `flex-grow`, `flex-shrink`, `flex-basis` and `flex`; the alignment
//!   properties `justify-content`, `align-content`, `align-items` and
//!   `align-self` with the `place-*` shorthands; `row-gap`, `column-gap`
//!   and `gap`. A flex container's children are blockified. The
//!   `-webkit-` aliases the Compatibility Standard requires (§3.4.1) are
//!   the properties under a second name (`canonical_name`).
//! * Grid (M18): `grid-template-columns`, `grid-template-rows` and
//!   `grid-template-areas`, `grid-auto-columns`, `grid-auto-rows` and
//!   `grid-auto-flow`, the placement properties `grid-row-start`,
//!   `grid-row-end`, `grid-column-start` and `grid-column-end`, and the
//!   shorthands `grid-template`, `grid`, `grid-row`, `grid-column` and
//!   `grid-area`, parsed in `cascade::grid`; `justify-items` and
//!   `justify-self`, which `place-items` and `place-self` set too; and
//!   the legacy gap names `grid-row-gap`, `grid-column-gap` and
//!   `grid-gap`. A grid container's children are blockified, as a flex
//!   container's are.
//! * Sizes: `width`, `height` and the minimums and maximums take
//!   css-sizing-3's `min-content`, `max-content` and `fit-content`, and
//!   `min-width` and `min-height` start at `auto` (M17).
//! * `float`, `clear`, `position`, `top`/`right`/`bottom`/`left` and
//!   `z-index` (M11), with CSS2 §9.7's computed-value rules applied
//!   after the longhands: an absolutely positioned box does not float,
//!   and a box that floats or is absolutely positioned computes to the
//!   block-level `display` of §9.7's table
//!   ([`crate::computed::Display::blockified`]), as the root element
//!   always does (M16).
//! * The table properties (M12): `table-layout`, `border-collapse`,
//!   `border-spacing`, `caption-side`, `empty-cells` and
//!   `vertical-align`, the last parsed in full though read on table
//!   cells alone.
//!
//! * Custom properties (M21.1) and the substitution functions `var()`,
//!   `env()` (M21.3) and `attr()` (M21.5), by [`crate::custom`]: an
//!   element's custom properties are computed before its other values,
//!   which substitute them; a value that its property does not take once
//!   substituted is invalid at computed-value time, and the property
//!   `unset`.
//! * The transition and animation properties (M22): `transition-*` and
//!   `animation-*` with their shorthands and the Compatibility
//!   Standard's `-webkit-` names, their easing functions by
//!   [`crate::easing`]; a `::marker` takes them too.
//! * CSS animations (M22.2): with a [`CascadeContext::animations`], an
//!   element's `animation-name` runs the `@keyframes` rules in force by
//!   [`crate::animation`], and their values at the timeline's time apply
//!   between the normal declarations and the important ones
//!   (`cascade::animated`), on the element and on its `::before`,
//!   `::after` and `::marker`.
//! * CSS transitions (M22.1): a restyle, and a whole cascade from the
//!   styles it replaces ([`Stylesheets::cascade_from`]), is a change of
//!   style that starts, replaces and cancels transitions by Transitions 1
//!   §3, each element's style before it against its after-change style,
//!   which inherits from its parent's; their values apply after
//!   everything, but for a property an animation animates. An element
//!   shown by a transition of `display` alone is inert.
//!
//! What every property accepts: the CSS-wide keywords `inherit`,
//! `initial` and `unset` (css-cascade-5 §7.3), resolved against the
//! parent's computed value or the property's initial value. What no
//! length may be: non-finite, or beyond
//! [`crate::cascade::MAX_LENGTH_PX`] in magnitude (a `1e39px` would be
//! infinity in `f32`, and infinity minus infinity is the NaN that puts
//! text at the top-left corner); `font-size`, `padding` and
//! `border-width` may not be negative either.
//!
//! The selectors of every rule are parsed once per sheet, not once per
//! element: a thousand rules against ten thousand elements is ten
//! million matches, which is the work, not ten million parses. The
//! built-in user-agent sheet and its selectors are parsed once per
//! process.

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use css::Token;
use dom::{Change, Document, NodeId};

use crate::animate::{self, Longhand};
use crate::animation::{Animations, Property, SampleFrames, Timing, Transitioning, Value, Wanted};
use crate::calc::{self, LengthUnit, Want};
use crate::computed::{
    AlignPosition, BOTTOM, BaselinePosition, BorderCollapse, BorderSpacing, BorderStyle, BoxSizing,
    CaptionSide, Clear, Color, ComputedStyle, Content, ContentAlignment, ContentItem, Cursor,
    Direction, Display, Edges, EmptyCells, FlexBasis, FlexDirection, FlexWrap, Float, LEFT,
    LengthPercentage, LengthPercentageAuto, MarginEdges, MaxSize, Outline, OutlineStyle, Overflow,
    OverflowAlign, PaddingEdges, Position, Quotes, RIGHT, SelfAlignment, Size, TOP, TableLayout,
    TextAlign, TextAlignLast, TextJustify, VerticalAlign, WhiteSpace, WhiteSpaceCollapse,
};
use crate::computed::{
    AnimationPlayState, Backgrounds, BorderImage, Calc, Containment, Decoration, Effects, Filter,
    FontKerning, FontProps, Fragmentation, GridStyle, ImageStyle, InlineSide, JustifyItems, Lists,
    Motion, Overlay, Radii, Resize, ScrollSnapType, SnapAlign, SnapAxis, SnapStrictness, Svg,
    WillChange,
};
use crate::container::{ContainerSizes, Containers, Queried};
use crate::custom::{self, CustomProperties, DataType, Substituted, Substitutions};
use crate::invalidation::{Reach, SelectorFeatures, invalidate};
use crate::media::{ColorScheme, Media};
use crate::page::{PagePosition, PageStyle};
use crate::property::{PropertyRegistration, Registry};
use crate::rule_set::{InForce, KeyframesInForce, RuleSet};
use crate::selector_matching::{
    HighlightName, Matcher, PseudoArgument, PseudoElement, Selector, SelectorList, Specificity,
};

mod animated;
mod backgrounds;
mod border_image;
mod containment;
mod rule_matching;
use rule_matching::{
    container_holds, declarations_for, highlight_declarations, hint_declarations, scoping_roots,
    ua_important_declarations,
};
mod declarations;
pub use declarations::all_longhands;
#[cfg(test)]
use declarations::parse_border_width_shorthand;
pub(crate) use declarations::{CssWide, css_wide_keyword, is_inherited, side_of};
use declarations::{
    apply_css_wide, apply_declaration, expand_1_to_4, parse_border_width, parse_font_size,
    parse_margin_shorthand,
};
mod values;
#[cfg(test)]
use values::NAMED_COLORS;
pub(super) use values::{Colors, color_value, color_with};
pub use values::{
    MAX_FILTERS, MAX_LENGTH_PX, MAX_SHADOWS, declared_values, parse_color_text,
    parse_display_value, property_name, scroll_snap_value,
};
pub(crate) use values::{
    Nesting, Range, canonical_name, components, easings_apart, keyframe_easing, mix_again,
    number_apart, parse_color, style_apart,
};
use values::{
    TextAlignValue, apply_outline_shorthand, baseline_position, color_of_color, color_scheme_of,
    content_alignment, corner_of, edge_index, function_arguments, idents, integer, is_auto, is_url,
    keep_color_mix, length, length_percentage, length_percentage_of, matched_last, math,
    mixes_current_color, named_color, page_scheme, parse_border_collapse, parse_border_radius,
    parse_border_spacing, parse_border_style, parse_box_sizing, parse_caption_side, parse_clear,
    parse_content, parse_corner_radius, parse_cursor, parse_direction, parse_direction_value,
    parse_display, parse_empty_cells, parse_filter, parse_flex, parse_flex_basis,
    parse_flex_direction, parse_flex_factor, parse_flex_flow, parse_flex_wrap, parse_float,
    parse_font_family, parse_gap, parse_gap_shorthand, parse_length_percentage_or_auto,
    parse_length_px, parse_max_size, parse_non_negative_length_percentage,
    parse_non_negative_length_px, parse_order, parse_outline_color, parse_outline_style,
    parse_overflow, parse_overflow_pair, parse_overflow_wrap, parse_place_content,
    parse_place_items, parse_place_self, parse_position, parse_quotes, parse_resize,
    parse_scroll_snap_align, parse_scroll_snap_type, parse_shadows, parse_size, parse_table_layout,
    parse_text_align, parse_text_justify, parse_text_wrap_mode, parse_vertical_align,
    parse_visibility, parse_white_space, parse_white_space_collapse, parse_word_break,
    parse_z_index, positional, self_alignment, single_ident, single_token, split_components,
    split_top_level_commas, trim, uses_dark,
};

/// `contain`'s value, if `tokens` are one (CSS Containment 2 section 2).
pub(crate) fn parse_contain_value(tokens: &[Token]) -> Option<crate::computed::Contain> {
    containment::parse_contain(tokens)
}
mod decoration;
mod effects;
mod fonts;
pub use fonts::font_shorthand_families;
pub use fonts::{
    VARIANT_LONGHANDS, font_longhands, parse_variant, stretch_name, variant_field, variant_value,
    write_font_variant,
};
pub(crate) use fonts::{plain_angle, plain_number};
mod fragmentation;
mod gradients;
mod grid;
mod images;
mod lists;
mod logical;
mod motion;
mod page;
mod palette;
pub use palette::{
    PaletteValues, font_palette_specified, font_palette_text, interpolate_font_palette,
    palette_values_name,
};
mod presentational;
mod registered;
mod revert;
#[cfg(test)]
mod scoping_tests;
mod svg;
mod text;
pub mod timelines;

pub use motion::animation_part_texts as motion_animation_parts;
mod top_layer;

use animated::Animated;
pub(crate) use images::{is_frame_hint, is_img_hint};
pub(crate) use lists::is_list_hint;
pub use logical::longhands_of as logical_longhands;

/// The physical longhand a flow-relative longhand is in left-to-right
/// horizontal writing (D74): what its value is written as; `None` for any
/// other property.
pub fn physical_name(name: &str) -> Option<String> {
    logical::physical_longhand(name, Direction::Ltr)
}
pub(crate) use logical::{
    LONGHANDS as LOGICAL_LONGHANDS, Mapped as LogicalMapped, map as logical_map,
};
pub use presentational::FrameMargins;
pub(crate) use presentational::{
    is_presentational_hint, reaches_descendants as presentational_reaches_descendants,
};
pub(crate) use registered::{
    compute_alone as compute_registered_alone, number as registered_number,
};
use revert::{Mark, Rollbacks};
pub(crate) use revert::{Revert, revert_keyword};
pub(crate) use svg::is_svg_hint;

/// The built-in default stylesheet (M5.6), compiled in — loading it is
/// not resource fetching (no I/O at runtime), so it doesn't bend the
/// "parsers never fetch" rule.
const UA_STYLESHEET_SRC: &str = include_str!("../assets/ua.css");

/// Every element's [`ComputedStyle`] in one document, by [`NodeId`],
/// with those of its pseudo-elements that some rule styles (M16), and
/// the document node's, whose initial values the top-level elements
/// inherit from.
#[derive(Debug, Clone, Default)]
pub struct Styles {
    /// The declarations the elements restyled for their animations
    /// matched, by element, with the number of the sheets they were
    /// matched against (2c, 2026-11-26): what an element restyled for its
    /// animation alone takes, rather than matching every selector again.
    matched: MatchedKept,
    /// How many restyles took the declarations matched last, for the site
    /// sweep (2026-11-26).
    matches_kept: u64,
    /// By slot index: the node the styles were computed for, so that a
    /// later node in the same slot is not taken for it, and its styles.
    entries: Vec<Option<(NodeId, Computed)>>,
    /// The font size `rem` resolved against: the root element's, the
    /// first element under the document node.
    rem: f32,
    /// Whether any declaration used a viewport unit (`vw`, `vh`, `vmin`,
    /// `vmax`), so that these styles depend on the viewport the cascade
    /// was given and must be recomputed when it changes (M10.1). A
    /// restyle can set it and never clears it: a stale `true` costs a
    /// needless cascade on resize, a stale `false` would be wrong.
    pub uses_viewport_units: bool,
    /// Whether any declaration used a unit a font's figures give (`ex`,
    /// `ch`, `cap`, `ic`, `lh` and their root forms), so that these
    /// styles are computed again when a web font arrives (G12). Stale
    /// as `uses_viewport_units` is.
    pub uses_font_units: bool,
    /// Whether any element's style made it a size or a scroll-state
    /// container (D72), so that a layout of these styles measures them
    /// (G247): a page with none measures nothing. Stale as
    /// `uses_viewport_units` is, set and never cleared.
    pub has_containers: bool,
    /// Whether any element's style, or a pseudo-element's, snaps its
    /// scrolling or starts it at a target (Scroll Snap 1 and 2), so that
    /// a frame of these styles looks for snap containers (G247): a page
    /// with none looks for none. Set and never cleared, as
    /// `has_containers` is.
    pub has_snaps: bool,
    /// The root element's font, which the root units measure; `None`
    /// for the initial one.
    root_font: Option<Arc<FontProps>>,
    /// The answer each `@media` list gave, the UA sheet's then the
    /// author sheets', which decided the rules in force (M20).
    media: Vec<bool>,
    /// Whether the document was cascaded with scripts running (M24):
    /// then a `noscript` element, whose content is text, makes no box,
    /// its computed `display` left as it is, as the reference browser
    /// leaves it (M25).
    pub scripting: bool,
    /// The document's `color-scheme` meta element's value the styles
    /// were cascaded with (gap batch E, D49).
    page_scheme: Option<Arc<String>>,
    /// The user's colour scheme the styles were cascaded with, where
    /// some element's scheme was chosen by it: what a change of the
    /// preference restyles (D49). `None` where none was.
    preferred_dark: Option<bool>,
    /// The size containers' content boxes the styles were computed with,
    /// as the last layout laid them out (D72).
    container_sizes: ContainerSizes,
    /// The containers a size query or a container unit asked about, each
    /// with the content box it was given: what a layout's sizes are
    /// compared with (D72).
    queried: Queried,
}

impl Styles {
    /// The computed style of `node`: an element's, or the document
    /// node's initial values; `None` for a text node, a node not styled
    /// (detached), or a stale id.
    pub fn get(&self, node: NodeId) -> Option<&ComputedStyle> {
        self.computed(node).map(|computed| &*computed.style)
    }

    /// [`Styles::get`], the style shared (M35.9): what a box and its
    /// fragments hold rather than a copy of it.
    /// The bytes the styles hold (M35.5): an entry an element, and each
    /// distinct style once, however many elements share it.
    pub fn heap_bytes(&self) -> usize {
        let mut seen: std::collections::HashSet<*const ComputedStyle> =
            std::collections::HashSet::new();
        let mut styles = 0;
        let mut count = |style: &Arc<ComputedStyle>| {
            if seen.insert(Arc::as_ptr(style)) {
                styles += std::mem::size_of::<ComputedStyle>();
            }
        };
        let mut pseudo = 0;
        for (_, computed) in self.entries.iter().flatten() {
            count(&computed.style);
            if let Some(styles) = &computed.pseudo {
                pseudo += std::mem::size_of::<PseudoStyles>();
                for style in [
                    &styles.before,
                    &styles.after,
                    &styles.first_letter,
                    &styles.first_line,
                    &styles.marker,
                ]
                .into_iter()
                .flatten()
                {
                    count(style);
                }
            }
        }
        self.entries.capacity() * std::mem::size_of::<Option<(NodeId, Computed)>>()
            + styles
            + pseudo
    }

    pub fn shared(&self, node: NodeId) -> Option<&Arc<ComputedStyle>> {
        self.computed(node).map(|computed| &computed.style)
    }

    /// [`Styles::pseudo`], the style shared (M35.9).
    pub fn pseudo_shared(
        &self,
        node: NodeId,
        pseudo: PseudoElement,
    ) -> Option<&Arc<ComputedStyle>> {
        self.computed(node)?.pseudo.as_deref()?.shared(pseudo)
    }

    /// The computed style of the element `node`'s pseudo-element
    /// `pseudo`, when some rule styles it: `::before`, `::after`,
    /// `::first-letter` and `::first-line` are kept; the others are
    /// matched and set aside, nothing drawing them yet.
    pub fn pseudo(&self, node: NodeId, pseudo: PseudoElement) -> Option<&ComputedStyle> {
        self.computed(node)?.pseudo.as_deref()?.get(pseudo)
    }

    /// The styles of the element `node`'s pseudo-elements that some rule
    /// styles; `None` when none is.
    pub fn pseudo_styles(&self, node: NodeId) -> Option<&PseudoStyles> {
        self.computed(node)?.pseudo.as_deref()
    }

    fn computed(&self, node: NodeId) -> Option<&Computed> {
        match self.entries.get(node.index())? {
            Some((id, computed)) if *id == node => Some(computed),
            _ => None,
        }
    }

    fn set(&mut self, node: NodeId, computed: Computed) {
        dom::hook!("style::set");
        let container = computed.style.container_type;
        self.has_containers |= container.is_size() || container.scroll_state;
        if !self.has_snaps {
            let snaps = |style: &ComputedStyle| {
                let effects = style.effects();
                effects.scroll_snap_type.axis != SnapAxis::None || effects.scroll_initial_target
            };
            self.has_snaps = snaps(&computed.style)
                || computed
                    .pseudo
                    .as_deref()
                    .is_some_and(|pseudo| pseudo.any(snaps));
        }
        let index = node.index();
        if self.entries.len() <= index {
            self.entries.resize(index + 1, None);
        }
        self.entries[index] = Some((node, computed));
    }

    /// The size containers whose content boxes these styles depend on,
    /// a size query or a container unit having asked about them (D72):
    /// what a layout measures again.
    pub fn queried_containers(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.queried.keys().copied()
    }

    /// The containers of `sizes`, a layout's, whose content box is not
    /// the one these styles were computed with (D72): of those still
    /// styled, one gone from the document laid out nowhere and changing
    /// nothing.
    pub fn containers_changed(&self, sizes: &ContainerSizes) -> Vec<NodeId> {
        let mut changed: Vec<NodeId> = self
            .queried
            .iter()
            // Defence in depth: `forget` already drops a taken-out node,
            // on every path a test reaches (its sabotage MISSED for that).
            .filter(|&(&node, _)| self.computed(node).is_some())
            .filter(|&(&node, &used)| (sizes.get(node), sizes.scroll(node)) != used)
            .map(|(&node, _)| node)
            .collect();
        changed.sort_unstable();
        changed
    }

    /// Forgets `node`'s style, if it has one, and that a query asked its
    /// size (2026-12-05: Proton's logo badges, replaced as its islands
    /// rendered, stayed asked about, and each container pass after found
    /// their sizes changed, to the bound of 64).
    fn forget(&mut self, node: NodeId) {
        self.matched.0.remove(&node);
        self.queried.remove(&node);
        if let Some(entry) = self.entries.get_mut(node.index())
            && entry.as_ref().is_some_and(|(id, _)| *id == node)
        {
            *entry = None;
        }
    }
}

/// An element's computed style and those of its pseudo-elements, each
/// shared with the elements made of the same and with the boxes and
/// fragments made of it (M35.9).
#[derive(Debug, Clone, PartialEq, Default)]
struct Computed {
    style: Arc<ComputedStyle>,
    /// `None` when no rule styles any of them, as for most elements.
    pseudo: Option<Box<PseudoStyles>>,
    /// Whether the element's style without its animations, or an
    /// ancestor's, has `display: none` (M22.2): such an element runs no
    /// animation, nor do its pseudo-elements, and its children are
    /// restyled when this changes.
    display_none: bool,
    /// Whether the element is not rendered: its style, its transitions'
    /// values with it, or an ancestor's has `display: none` (M22.1). A
    /// change of style starts no transition for an element that was not
    /// rendered before it.
    unrendered: bool,
    /// The element's style without its transitions' values, when it
    /// differs from [`Computed::style`]: its after-change style
    /// (Transitions 1 §3), which its children's inherit from.
    after_change: Option<Arc<ComputedStyle>>,
    /// Whether one of the element's own declarations inherits a property
    /// no child otherwise inherits (`border-color: inherit`): it reads
    /// more of its parent than what it inherits, and is restyled for any
    /// change of its parent's (G254).
    reads_parent: bool,
}

/// What an element's style inherits from, and what is known of its
/// parent beside: the parent's [`Computed`].
#[derive(Clone, Copy)]
struct Parent<'p> {
    style: &'p ComputedStyle,
    /// The parent's after-change style, when it differs from its style.
    after_change: Option<&'p ComputedStyle>,
    display_none: bool,
    unrendered: bool,
}

impl<'p> Parent<'p> {
    fn of(computed: &'p Computed) -> Self {
        Parent {
            style: &computed.style,
            after_change: computed.after_change.as_deref(),
            display_none: computed.display_none,
            unrendered: computed.unrendered,
        }
    }
}

/// What a change of style knows of a target's style before it, the
/// before-change style (Transitions 1 §3, M22.1).
#[derive(Clone, Copy)]
enum Before<'o> {
    /// Nothing: the cascade starts and cancels no transition, applying
    /// those running as they stand — a first cascade's, a print's, a
    /// recascade's.
    Unknown,
    /// The style the last change left, `None` when there was none: the
    /// target was not rendered, or not in the document.
    Known(Option<&'o ComputedStyle>),
}

/// What a target's animations give its style at the timeline's time.
struct Animating<'a> {
    /// Those in effect, to apply.
    animated: Option<Animated<'a>>,
    /// What those current or in effect animate, which the engine acts as
    /// if `will-change` named (Web Animations §5.6).
    acts: WillChange,
    /// The longhands those in effect animate now: no transition's value
    /// is applied to them, and none starts for them.
    now: Vec<Longhand>,
    /// The longhands they animated in the target's last style, which no
    /// transition starts for either, as in the reference browser.
    before: Vec<Longhand>,
}

/// The styles of an element's pseudo-elements that some rule styles
/// (M16), each cascaded from its own rules with the element's style as
/// the parent it inherits from (Pseudo-Elements 4, tree-abiding
/// pseudo-elements; `::first-letter` and `::first-line` inherit
/// differently when laid out).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PseudoStyles {
    /// `::before`.
    pub before: Option<Arc<ComputedStyle>>,
    /// `::after`.
    pub after: Option<Arc<ComputedStyle>>,
    /// `::first-letter`.
    pub first_letter: Option<Arc<ComputedStyle>>,
    /// `::first-line`.
    pub first_line: Option<Arc<ComputedStyle>>,
    /// `::marker` (M21.6): a list item's alone, whether or not a rule
    /// styles it, none the user agent's.
    pub marker: Option<Arc<ComputedStyle>>,
    /// `::backdrop` (gap batch H): an element's in the top layer alone.
    pub backdrop: Option<Arc<ComputedStyle>>,
    /// `::details-content` (CSS Pseudo-Elements 4 section 5.1): a
    /// `details` element's alone, which the user agent's sheet styles;
    /// and its `::before` and `::after`, which inherit from it.
    pub details_content: Option<Arc<ComputedStyle>>,
    pub details_content_before: Option<Arc<ComputedStyle>>,
    pub details_content_after: Option<Arc<ComputedStyle>>,
}

impl PseudoStyles {
    /// The style of `pseudo`, if it is one kept and some rule styles it.
    pub fn get(&self, pseudo: PseudoElement) -> Option<&ComputedStyle> {
        self.shared(pseudo).map(|style| &**style)
    }

    /// [`PseudoStyles::get`], the style shared (M35.9).
    pub fn shared(&self, pseudo: PseudoElement) -> Option<&Arc<ComputedStyle>> {
        match pseudo {
            PseudoElement::Before => self.before.as_ref(),
            PseudoElement::After => self.after.as_ref(),
            PseudoElement::FirstLetter => self.first_letter.as_ref(),
            PseudoElement::FirstLine => self.first_line.as_ref(),
            PseudoElement::Marker => self.marker.as_ref(),
            PseudoElement::Backdrop => self.backdrop.as_ref(),
            PseudoElement::DetailsContent => self.details_content.as_ref(),
            PseudoElement::DetailsContentBefore => self.details_content_before.as_ref(),
            PseudoElement::DetailsContentAfter => self.details_content_after.as_ref(),
            PseudoElement::Placeholder
            | PseudoElement::Selection
            | PseudoElement::TextHighlight
            | PseudoElement::FileSelectorButton
            | PseudoElement::Picker
            | PseudoElement::PickerIcon
            | PseudoElement::Checkmark
            | PseudoElement::WebkitPrefixed
            | PseudoElement::Slotted
            | PseudoElement::Part
            | PseudoElement::Highlight => None,
        }
    }

    /// Whether any of the styles kept is one `test` holds of.
    fn any(&self, test: impl Fn(&ComputedStyle) -> bool) -> bool {
        [
            &self.before,
            &self.after,
            &self.first_letter,
            &self.first_line,
            &self.marker,
            &self.backdrop,
            &self.details_content,
            &self.details_content_before,
            &self.details_content_after,
        ]
        .into_iter()
        .flatten()
        .any(|style| test(style))
    }
}

/// What a style is computed for: an element, or one of the
/// pseudo-elements whose styles are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Element,
    Before,
    After,
    FirstLetter,
    FirstLine,
    Marker,
    Backdrop,
    DetailsContent,
    DetailsContentBefore,
    DetailsContentAfter,
    /// A custom highlight (gap batch H), whose style is asked for alone
    /// ([`Recascader::highlight`]), never kept with the element's: not
    /// among [`Target::ALL`], its declarations matched into the
    /// element's place.
    Highlight,
}

impl Target {
    /// The targets in the order [`Matched`] keeps them.
    const ALL: [Target; 10] = [
        Target::Element,
        Target::Before,
        Target::After,
        Target::FirstLetter,
        Target::FirstLine,
        Target::Marker,
        Target::Backdrop,
        Target::DetailsContent,
        Target::DetailsContentBefore,
        Target::DetailsContentAfter,
    ];

    /// Whether `content`'s `normal` computes to `none`: on `::before`
    /// and `::after` (CSS 2.2 section 12.2), `::details-content`'s among them;
    /// on `::marker` it stays.
    fn takes_content(self) -> bool {
        matches!(
            self,
            Target::Before
                | Target::After
                | Target::DetailsContentBefore
                | Target::DetailsContentAfter
        )
    }

    /// The pseudo-element it is, when its animations run (M22.2): the
    /// reference browser animates `::before`, `::after`, `::marker` and
    /// `::backdrop`, and not `::first-letter`, `::first-line` or a
    /// highlight.
    /// The pseudo-element it is, when a `::before` or an `::after`.
    #[cfg(any(debug_assertions, fuzzing, feature = "crosscheck"))]
    fn before_or_after(self) -> Option<PseudoElement> {
        match self {
            Target::Before => Some(PseudoElement::Before),
            Target::After => Some(PseudoElement::After),
            _ => None,
        }
    }

    fn animated(self) -> Option<PseudoElement> {
        match self {
            Target::Before => Some(PseudoElement::Before),
            Target::After => Some(PseudoElement::After),
            Target::Marker => Some(PseudoElement::Marker),
            Target::Backdrop => Some(PseudoElement::Backdrop),
            Target::Element
            | Target::FirstLetter
            | Target::FirstLine
            | Target::DetailsContent
            | Target::DetailsContentBefore
            | Target::DetailsContentAfter
            | Target::Highlight => None,
        }
    }

    /// The target a pseudo-element's style is kept as; `None` for the
    /// ones matched and set aside, which nothing draws yet.
    fn of(pseudo: PseudoElement) -> Option<Target> {
        match pseudo {
            PseudoElement::Before => Some(Target::Before),
            PseudoElement::After => Some(Target::After),
            PseudoElement::FirstLetter => Some(Target::FirstLetter),
            PseudoElement::FirstLine => Some(Target::FirstLine),
            PseudoElement::Marker => Some(Target::Marker),
            PseudoElement::Backdrop => Some(Target::Backdrop),
            PseudoElement::DetailsContent => Some(Target::DetailsContent),
            PseudoElement::DetailsContentBefore => Some(Target::DetailsContentBefore),
            PseudoElement::DetailsContentAfter => Some(Target::DetailsContentAfter),
            PseudoElement::Placeholder
            | PseudoElement::Selection
            | PseudoElement::TextHighlight
            | PseudoElement::FileSelectorButton
            | PseudoElement::Picker
            | PseudoElement::PickerIcon
            | PseudoElement::Checkmark
            | PseudoElement::WebkitPrefixed
            | PseudoElement::Slotted
            | PseudoElement::Part
            | PseudoElement::Highlight => None,
        }
    }

    /// Whether a declaration of the property `name` applies to the
    /// target (M16). `content` applies to `::before` and `::after` only.
    /// `::first-line` takes the properties Pseudo-Elements 4 §2.1.2
    /// lists that this engine has — the font's, colour, background,
    /// `text-transform`, letter and word spacing and `vertical-align` —
    /// and `::first-letter` those of §2.2.4: these, margins, padding and
    /// borders, and `float`, which every browser honours for a drop cap.
    /// `::marker` takes those Lists 3 §3.1.1 lets apply that this engine
    /// has (M21.6): the inherited properties of text — the font's,
    /// colour, `text-transform`, `white-space`, letter and word spacing
    /// and `quotes`, which its quote marks read — and `direction` and
    /// `content`. The element, `::before` and `::after` take every other
    /// property. Each takes the custom properties, which the cascade
    /// computes before these.
    fn applies(self, name: &str) -> bool {
        let line = matches!(
            name,
            "font-size"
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
                | "color"
                | "background-color"
                | "background"
                | "background-image"
                | "background-repeat"
                | "background-position"
                | "background-position-x"
                | "background-position-y"
                | "background-size"
                | "background-origin"
                | "background-clip"
                | "background-attachment"
                | "text-transform"
                | "letter-spacing"
                | "word-spacing"
                | "vertical-align"
                | "text-shadow"
        );
        match self {
            // A highlight takes the properties CSS Pseudo 4 section 3.2
            // lets apply that this engine has: its colours, its
            // decoration's and its shadow.
            Target::Highlight => matches!(
                name,
                "color"
                    | "background-color"
                    | "text-decoration"
                    | "text-decoration-line"
                    | "text-decoration-style"
                    | "text-decoration-color"
                    | "text-decoration-thickness"
                    | "text-underline-offset"
                    | "text-underline-position"
                    | "text-shadow"
            ),
            Target::FirstLine => line,
            Target::FirstLetter => {
                line || name == "float"
                    || (["margin", "padding", "border"]
                        .iter()
                        .any(|prefix| name.starts_with(prefix))
                        // A table's, not the box's border.
                        && !matches!(name, "border-collapse" | "border-spacing"))
            }
            Target::Marker => {
                matches!(
                    name,
                    "font-size"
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
                        | "color"
                        | "text-transform"
                        | "white-space"
                        | "white-space-collapse"
                        | "text-wrap-mode"
                        | "text-shadow"
                        | "letter-spacing"
                        | "word-spacing"
                        | "quotes"
                        | "direction"
                        | "unicode-bidi"
                        | "content"
                        | "line-height"
                        | "hyphens"
                        | "line-break"
                        | "overflow-wrap"
                        | "tab-size"
                        | "word-break"
                        | "cursor"
                ) || motion::is_motion_property(name)
                    || (name.starts_with("animation") && timelines::is_timeline_property(name))
            }
            // An element takes `content` too (M23.3): an image alone
            // replaces its content, which the box tree honours, and the
            // rest it ignores.
            Target::Element | Target::DetailsContent => true,
            Target::Before
            | Target::After
            | Target::Backdrop
            | Target::DetailsContentBefore
            | Target::DetailsContentAfter => true,
        }
    }
}

/// What a font can say about itself, for the units that need it
/// (Values 4 section 6.1.1). `style` has no font of its own (the
/// layering contract: `text` is a sibling, not a dependency), so the
/// caller lends one through this trait; without one, the units take
/// [`FontUnits::fallback`].
pub trait FontMeasure {
    /// The figures of the first available font of `font` at
    /// `font_size_px`, in CSS pixels.
    fn units(&self, font: &FontProps, font_size_px: f32) -> FontUnits;
}

/// A font's figures for the font-relative units, in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontUnits {
    /// `ex`: the x-height.
    pub x_height: f32,
    /// `ch`: the advance of the digit zero.
    pub zero_advance: f32,
    /// `cap`: the cap height.
    pub cap_height: f32,
    /// `ic`: the advance of the water ideograph, U+6C34.
    pub ic_advance: f32,
    /// A `normal` line's height, which `lh` is then.
    pub normal_line_height: f32,
}

impl FontUnits {
    /// The figures Values 4 allows when the font gives none: half an em
    /// for `ex` and `ch`, an em for `ic`, the em's ascent-like 0.7 for
    /// `cap`, and 1.2 ems for a normal line.
    pub fn fallback(font_size_px: f32) -> FontUnits {
        FontUnits {
            x_height: font_size_px * 0.5,
            zero_advance: font_size_px * 0.5,
            cap_height: font_size_px * 0.7,
            ic_advance: font_size_px,
            normal_line_height: font_size_px * 1.2,
        }
    }
}

/// Whether an element's `style` attribute styles it (M33.1): a document's
/// Content Security Policy may refuse it.
pub trait InlineStyles {
    /// Whether `element`'s `style` attribute, whose value is `value`,
    /// applies.
    fn allowed(&self, element: NodeId, value: &str) -> bool;
}

/// The top layer's say in its elements' `overlay` (CSS Position 4
/// sections 3.2 and 3.3, D76): an important declaration of the user
/// agent's, `auto` for an element in the top layer and `none` for one
/// whose removal from it is pending. A transition of `overlay` with
/// `allow-discrete` keeps the computed value `auto` until it ends, as
/// `display`'s keeps a box (Transitions 2 section 3.2), and the element
/// pending removal leaves the top layer once its computed `overlay` is
/// `none`: the removal waits for the transition.
pub trait TopLayer {
    /// The `overlay` the top layer declares for `element`, `None` for
    /// one it neither holds nor is removing.
    fn overlay(&self, element: NodeId) -> Option<Overlay>;
}

/// What the cascade resolves relative units against (M10.1), and what
/// it knows of the document from outside it (M16).
#[derive(Clone, Copy, Default)]
pub struct CascadeContext<'a> {
    /// The viewport's size in CSS pixels, for `vw`, `vh`, `vmin` and
    /// `vmax`. Zero when unknown: those units then resolve to zero.
    pub viewport_width: f32,
    pub viewport_height: f32,
    /// The font measures for `ex` and `ch`, or `None` for the fallbacks.
    pub fonts: Option<&'a dyn FontMeasure>,
    /// The language the protocol gave the document (HTTP's
    /// `Content-Language`, when it names one), `:lang()`'s last resort
    /// for an element no `lang` attribute or `meta` pragma gives one.
    pub language: Option<&'a str>,
    /// What `@media` lists are evaluated against (M20): a screen of no
    /// size by default. Its size is the caller's to keep with the
    /// viewport's above.
    pub media: Media,
    /// The animations the document runs and its timeline (M22.2), which
    /// the cascade keeps as it computes styles: an element's animations
    /// are matched to its `animation-name`, started and cancelled, and
    /// their values at the timeline's time applied. `None` runs none,
    /// the cascade of a test or a fuzz target. A [`Recascader`] reads
    /// them and changes nothing.
    pub animations: Option<&'a RefCell<Animations>>,
    /// What decides whether an element's `style` attribute applies
    /// (M33.1); `None` applies every one.
    pub inline_styles: Option<&'a dyn InlineStyles>,
    /// The margins of the iframe the document is in, which its `body`
    /// takes.
    pub frame_margins: FrameMargins,
    /// What the top layer declares of its elements' `overlay`; `None`
    /// when no element is in it.
    pub top_layer: Option<&'a dyn TopLayer>,
}

/// Resolves the computed style of every element under `document`'s
/// root, cascading the built-in UA stylesheet (lowest precedence) under
/// `author_sheets` (in document order) and each element's inline
/// `style` attribute (highest precedence short of `!important` — see
/// `tier`), with the viewport and font units resolved against
/// `context`. `CascadeContext::default()`, no viewport and no font, is
/// what a test or a fuzz target wants. An element outside the tree, a
/// detached one, is not styled. A caller that cascades the same sheets
/// again, or restyles, keeps them as [`Stylesheets`] instead.
pub fn cascade_document(
    document: &Document,
    author_sheets: &[css::Stylesheet],
    context: &CascadeContext<'_>,
) -> Styles {
    Stylesheets::new(author_sheets.to_vec()).cascade(document, context)
}

/// A shadow tree's sheets as [`Stylesheets::with_shadow_trees`] takes
/// them (D69): its root, its sheets in order, and each sheet's implicit
/// scoping root.
pub type ShadowTreeSheets = (NodeId, Vec<css::Stylesheet>, Vec<Option<NodeId>>);

/// A document's author stylesheets prepared for the cascade (M13.1):
/// each style rule's selectors parsed once, with the conditions and the
/// layer it is in (M20), and what the selectors depend on, the built-in
/// UA sheet's included, which says what a change to the document can
/// restyle. Made when the stylesheets change and kept for every cascade
/// and restyle until they do again.
#[derive(Debug)]
pub struct Stylesheets {
    sheets: Vec<css::Stylesheet>,
    rules: RuleSet,
    features: SelectorFeatures,
    /// The custom properties the document's scripts registered
    /// (`CSS.registerProperty`, D73), in order.
    registered: Vec<PropertyRegistration>,
    /// This set's own number, never another's in the process, a copy's
    /// included: what says the declarations a custom property map was
    /// computed from were these sheets' (M21.1, `crate::custom`).
    id: u64,
    /// Each shadow tree's rules (gap batch H, D69), by its shadow root:
    /// its sheets made a set once, shared by every tree of the same
    /// sheets, a component of a thousand instances having one.
    shadow: HashMap<NodeId, Arc<Stylesheets>>,
}

impl Clone for Stylesheets {
    /// A copy, with a number of its own: its declarations are elsewhere
    /// in memory.
    fn clone(&self) -> Self {
        Stylesheets {
            sheets: self.sheets.clone(),
            rules: self.rules.clone(),
            features: self.features.clone(),
            registered: self.registered.clone(),
            id: next_sheets_id(),
            shadow: self.shadow.clone(),
        }
    }
}

/// A number for a set of stylesheets, never given before in the process.
fn next_sheets_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Default for Stylesheets {
    fn default() -> Self {
        Stylesheets::new(Vec::new())
    }
}

impl Stylesheets {
    /// `sheets`, in document order, prepared.
    pub fn new(sheets: Vec<css::Stylesheet>) -> Self {
        let mut features = ua().features.clone();
        let rules = RuleSet::new(&sheets, &mut features);
        Stylesheets {
            sheets,
            rules,
            features,
            registered: Vec::new(),
            id: next_sheets_id(),
            shadow: HashMap::new(),
        }
    }

    /// These sheets with the custom properties a document's scripts
    /// registered, `registered`, in order (D73): each a registration of
    /// its name that wins over every `@property` rule's.
    pub fn with_registered(mut self, registered: Vec<PropertyRegistration>) -> Self {
        self.registered = registered;
        self
    }

    /// The custom properties the document's scripts registered, as
    /// [`Stylesheets::with_registered`] was given them.
    pub fn registered(&self) -> &[PropertyRegistration] {
        &self.registered
    }

    /// `sheets`, in document order, prepared, each with the implicit
    /// scoping root `roots` gives at its index, if any: what an `@scope`
    /// rule of it without roots of its own scopes to, the parent element
    /// of the node that owns the sheet (Cascade 6 section 2.5.1). One in
    /// a sheet with none scopes to the root element.
    pub fn with_scope_roots(sheets: Vec<css::Stylesheet>, roots: Vec<Option<NodeId>>) -> Self {
        let mut prepared = Stylesheets::new(sheets);
        prepared.rules.set_scope_roots(roots);
        prepared
    }

    /// Each sheet's implicit scoping root, by its index, as
    /// [`Stylesheets::with_scope_roots`] was given them.
    pub fn scope_roots(&self) -> &[Option<NodeId>] {
        self.rules.scope_roots()
    }

    /// These sheets with the shadow trees' (D69), `trees` each a shadow
    /// root, its sheets in order, its `<style>` and `<link>` elements'
    /// then its adopted ones, and each sheet's implicit scoping root as
    /// [`Stylesheets::with_scope_roots`] takes them, the host for none:
    /// a tree's rules match its own elements, and
    /// its host, `::slotted()` and `::part()` as CSS Scoping 1 says. The
    /// trees of the same sheets share one set, and what the sets'
    /// selectors depend on, the document's changes reach as these
    /// sheets' own.
    pub fn with_shadow_trees(self, trees: Vec<ShadowTreeSheets>) -> Self {
        self.with_shadow_trees_reusing(trees, None)
    }

    /// [`Stylesheets::with_shadow_trees`], a tree whose sheets and
    /// scoping roots are those of one of `previous`'s trees taking that
    /// tree's set rather than one made again: a page that adds components
    /// changes its trees' sheets at every change of the document, and
    /// made each distinct set's rules again each time (the reddit hang,
    /// 2026-11-26).
    pub fn with_shadow_trees_reusing(
        mut self,
        trees: Vec<ShadowTreeSheets>,
        previous: Option<&Stylesheets>,
    ) -> Self {
        let mut kept: Vec<&Arc<Stylesheets>> = Vec::new();
        for set in previous
            .into_iter()
            .flat_map(|previous| previous.shadow.values())
        {
            if !kept.iter().any(|other| Arc::ptr_eq(other, set)) {
                kept.push(set);
            }
        }
        let mut made: Vec<Arc<Stylesheets>> = Vec::new();
        for (root, sheets, roots) in trees {
            if sheets.is_empty() {
                continue;
            }
            let same = |set: &&Arc<Stylesheets>| set.sheets == sheets && set.scope_roots() == roots;
            let set = match made.iter().find(same) {
                Some(set) => set.clone(),
                None => {
                    let set = match kept.iter().copied().find(same) {
                        Some(set) => set.clone(),
                        None => Arc::new(Stylesheets::with_scope_roots(sheets, roots)),
                    };
                    self.features.absorb(&set.features);
                    made.push(set.clone());
                    set
                }
            };
            self.shadow.insert(root, set);
        }
        self
    }

    /// How many of the shadow trees' rule sets are `other`'s own, not
    /// made again: what a run's first style query kept of the last run's.
    pub fn shadow_sets_kept_from(&self, other: &Stylesheets) -> usize {
        self.shadow
            .iter()
            .filter(|(root, set)| other.shadow.get(root).is_some_and(|o| Arc::ptr_eq(o, set)))
            .count()
    }

    /// How many restyles of `styles` took the declarations matched last,
    /// and whether these sheets' containers are watched there, which keeps
    /// none (the site sweep, 2026-11-26).
    pub fn matches_kept(&self, styles: &Styles) -> (u64, bool) {
        (
            styles.matches_kept,
            self.rules.has_containers() || !styles.queried.is_empty(),
        )
    }

    /// Whether the shadow trees' sheets are `trees`, as
    /// [`Stylesheets::with_shadow_trees`] takes them.
    pub fn same_shadow_trees(&self, trees: &[ShadowTreeSheets]) -> bool {
        let given: Vec<&ShadowTreeSheets> = trees
            .iter()
            .filter(|(_, sheets, _)| !sheets.is_empty())
            .collect();
        given.len() == self.shadow.len()
            && given.iter().all(|(root, sheets, roots)| {
                self.shadow.get(root).is_some_and(|set| {
                    set.sheets == *sheets && set.scope_roots() == roots.as_slice()
                })
            })
    }

    /// The sheets, in document order.
    pub fn sheets(&self) -> &[css::Stylesheet] {
        &self.sheets
    }

    /// What the selectors, the UA sheet's among them, depend on.
    pub fn features(&self) -> &SelectorFeatures {
        &self.features
    }

    /// [`cascade_document`] with these sheets.
    pub fn cascade(&self, document: &Document, context: &CascadeContext<'_>) -> Styles {
        #[cfg(any(debug_assertions, fuzzing, feature = "crosscheck"))]
        crosscheck::begin();
        let styles = self.cascader(document, context).cascade(None);
        #[cfg(any(debug_assertions, fuzzing, feature = "crosscheck"))]
        crosscheck::check(self, document, context, &styles);
        styles
    }

    /// [`Stylesheets::cascade`] as a change of style from `before`, the
    /// styles the new ones replace (M22.1): each element's transitions
    /// started, replaced and cancelled as a restyle's are, so that a
    /// change of the sheets, of the viewport or of the medium starts
    /// transitions as a change of the document does.
    pub fn cascade_from(
        &self,
        document: &Document,
        context: &CascadeContext<'_>,
        before: &Styles,
    ) -> Styles {
        #[cfg(any(debug_assertions, fuzzing, feature = "crosscheck"))]
        crosscheck::begin();
        let styles = self.cascader(document, context).cascade(Some(before));
        #[cfg(any(debug_assertions, fuzzing, feature = "crosscheck"))]
        crosscheck::check(self, document, context, &styles);
        styles
    }

    /// Whether the rules in force under `media` differ from those
    /// `styles` were cascaded with: whether any `@media` list, the UA
    /// sheet's or these sheets', answers otherwise (M20). What a caller
    /// asks before reusing styles in a new environment, a resize or a
    /// change of the user's preferences; a few comparisons a list.
    pub fn media_changed(&self, styles: &Styles, media: &Media) -> bool {
        self.answers(media) != styles.media
            || styles
                .preferred_dark
                .is_some_and(|dark| dark != (media.preferences.color_scheme == ColorScheme::Dark))
    }

    /// What the `@page` rules in force under `media` say of a page at
    /// `position` (M20): their `size` and margins, cascaded as a style
    /// rule's declarations are, by origin and importance, then layer,
    /// then the specificity of the most specific of a rule's page
    /// selectors that matches, then order. `em` and `rem` in them are of
    /// `rem`, the root element's font size, from which the page context
    /// inherits (Paged Media 3 §6). A CSS-wide keyword leaves the
    /// descriptor to the print's own.
    pub fn page_style(&self, media: &Media, rem: f32, position: PagePosition) -> PageStyle {
        let ua = ua();
        let ua_pages = ua
            .rules
            .pages_in_force(std::slice::from_ref(&ua.sheet), &ua.rules.answers(media));
        let author_pages = self
            .rules
            .pages_in_force(&self.sheets, &self.rules.answers(media));
        let mut applied = Vec::new();
        let mut order = 0u32;
        for (base, pages) in [
            (TierBase::UserAgent, &ua_pages),
            (TierBase::AuthorSheet, &author_pages),
        ] {
            for page in pages {
                let specificity = page
                    .selectors
                    .iter()
                    .filter(|selector| selector.matches(position))
                    .map(|selector| selector.specificity())
                    .max();
                let Some(specificity) = specificity else {
                    continue;
                };
                for declaration in page.declarations {
                    let layer = if declaration.important {
                        page.important_layer
                    } else {
                        page.layer
                    };
                    applied.push((
                        tier(base, declaration.important),
                        layer,
                        specificity,
                        order,
                        declaration,
                    ));
                    order += 1;
                }
            }
        }
        applied
            .sort_by_key(|&(tier, layer, specificity, order, _)| (tier, layer, specificity, order));
        let context = CascadeContext {
            viewport_width: media.width,
            viewport_height: media.height,
            media: *media,
            ..CascadeContext::default()
        };
        let viewport_used = Cell::new(false);
        let substitutions = Substitutions::new(self.id);
        let resolution = Resolution {
            rem,
            root: false,
            page_scheme: None,
            context: &context,
            viewport_used: &viewport_used,
            fonts_used: None,
            root_font: None,
            root_size: rem,
            scheme_read: None,
            attributes: &[],
            substitutions: &substitutions,
            containers: None,
            units_from: None,
            containers_used: &viewport_used,
        };
        let bases = LengthBases {
            em: rem,
            font: crate::computed::initial_font(),
            line: (crate::computed::initial_font(), rem),
            resolution: &resolution,
            color: Color::BLACK,
            dark: false,
        };
        let mut style = PageStyle::default();
        for (.., declaration) in applied {
            let value = declaration.value.as_slice();
            let wide = css_wide_keyword(value).is_some();
            match declaration.name.as_str() {
                "size" if wide => style.size = PageStyle::default().size,
                "size" => {
                    if let Some(size) = page::parse_size(value, &bases) {
                        style.size = size;
                    }
                }
                "margin" if wide => style.margin = Default::default(),
                "margin" => {
                    if let Some(margins) = page::parse_page_margin(value, &bases) {
                        style.margin = margins.map(Some);
                    }
                }
                side @ ("margin-top" | "margin-right" | "margin-bottom" | "margin-left") => {
                    let index = edge_index(side.trim_start_matches("margin-"));
                    if wide {
                        style.margin[index] = None;
                    } else if let Some(margin) = page::parse_page_margin_side(value, &bases) {
                        style.margin[index] = Some(margin);
                    }
                }
                _ => {}
            }
        }
        style
    }

    /// The faces of the `@font-face` rules in force under `media`, in
    /// order (D54).
    pub fn font_faces(&self, media: &Media) -> Vec<crate::font_face::FontFaceRule> {
        self.rules
            .font_faces_in_force(&self.rules.answers(media))
            .into_iter()
            .cloned()
            .collect()
    }

    /// The keyframes of the `@keyframes` rule named `name` in force under
    /// `media`, processed, as a CSS animation's effect reads them (D75);
    /// `None` when no rule of the name is. The name is looked up as the
    /// cascade looks it up for the tree whose rule gave it, `tree` (a
    /// shadow root, D69): in that tree's sheets, then each host's tree
    /// outwards, then the document's (CSS Scoping 1 section 3.5).
    pub fn keyframes_named(
        &self,
        document: &Document,
        tree: Option<NodeId>,
        name: &str,
        media: &Media,
    ) -> Option<Vec<crate::keyframes::CssKeyframe>> {
        dom::hook!("style::keyframes_named");
        let processed = |rule: &KeyframesInForce<'_>| {
            rule.keyframes
                .keyframes
                .iter()
                .map(|keyframe| crate::keyframes::CssKeyframe {
                    offset: keyframe.offset,
                    easing: keyframe.easing.clone(),
                    composite: keyframe.composite,
                    declarations: rule.declarations(keyframe).cloned().collect(),
                })
                .collect()
        };
        let mut at = tree;
        let mut steps = 0;
        while let Some(root) = at.filter(|_| steps < dom::MAX_DEPTH) {
            if let Some(set) = self.shadow.get(&root)
                && set.rules.has_keyframes()
            {
                let answers = set.rules.answers(media);
                let in_force = set.rules.keyframes_in_force(&set.sheets, &answers);
                if let Some(rule) = in_force.get(name) {
                    return Some(processed(rule));
                }
            }
            at = document
                .shadow_host(root)
                .map(|host| document.root_of(host))
                .filter(|&outer| document.is_shadow_root(outer));
            steps += 1;
        }
        let answers = self.rules.answers(media);
        let in_force = self.rules.keyframes_in_force(&self.sheets, &answers);
        Some(processed(in_force.get(name)?))
    }

    /// The answers of the UA sheet's `@media` lists, then these sheets',
    /// then the shadow trees', by their roots.
    fn answers(&self, media: &Media) -> Vec<bool> {
        let mut answers = ua().rules.answers(media);
        answers.extend(self.rules.answers(media));
        answers.extend(self.shadow_answers(media));
        answers
    }

    /// The answers of the shadow trees' `@media` lists, by their roots.
    ///
    /// Each set's answered once, its trees taking them: a component of a
    /// thousand instances answered its lists a thousand times at each
    /// media check (the reddit hang, 2026-11-26).
    fn shadow_answers(&self, media: &Media) -> Vec<bool> {
        let mut roots: Vec<&NodeId> = self.shadow.keys().collect();
        roots.sort_unstable();
        let mut answered: HashMap<*const Stylesheets, Vec<bool>> = HashMap::new();
        let mut answers = Vec::new();
        for root in roots {
            let set = &self.shadow[root];
            let of_set = answered
                .entry(Arc::as_ptr(set))
                .or_insert_with(|| set.rules.answers(media));
            answers.extend_from_slice(of_set);
        }
        answers
    }

    /// A cascader over `document` with the rules in force under
    /// `context`'s medium, the `@keyframes` rules among them when the
    /// context runs animations (the user agent's sheet has none).
    fn cascader<'a>(
        &'a self,
        document: &'a Document,
        context: &'a CascadeContext<'a>,
    ) -> Cascader<'a> {
        let ua = ua();
        let ua_answers = ua.rules.answers(&context.media);
        let answers = self.rules.answers(&context.media);
        let ua_rules = ua
            .rules
            .in_force(std::slice::from_ref(&ua.sheet), &ua_answers);
        let author = self.rules.in_force(&self.sheets, &answers);
        let keyframes = if context.animations.is_some() && self.rules.has_keyframes() {
            self.rules.keyframes_in_force(&self.sheets, &answers)
        } else {
            HashMap::new()
        };
        // The registrations in force: the `@property` rules', then the
        // scripts', which win (D73).
        let registry = Registry::new(self.rules.properties_in_force(&answers), &self.registered);
        // The rules of an element's starting style, `@starting-style`'s
        // among them, where a sheet has one and transitions run.
        let starting = (context.animations.is_some() && self.rules.has_starting_style())
            .then(|| self.rules.in_force_of(&self.sheets, &answers, true));
        let mut media = ua_answers;
        media.extend(answers);
        media.extend(self.shadow_answers(&context.media));
        let mut cascader = Cascader::new(document, ua_rules, author, context, media, self.id);
        cascader.substitutions = Substitutions::new(self.id).with_registry(Arc::new(registry));
        cascader.keyframes = keyframes;
        cascader.shadow = ShadowRules::new(&self.shadow, &context.media);
        // Each shadow tree's `@keyframes` rules, its names its own (CSS
        // Scoping 1 section 3.5).
        if context.animations.is_some() {
            cascader.shadow_keyframes = self
                .shadow
                .iter()
                .filter(|(_, set)| set.rules.has_keyframes())
                .map(|(&root, set)| {
                    let answers = set.rules.answers(&context.media);
                    (root, set.rules.keyframes_in_force(&set.sheets, &answers))
                })
                .collect();
        }
        cascader.starting = starting;
        cascader
    }

    /// Brings `styles`, computed for `document` with these sheets and
    /// `context`, up to date after `changes`, the records of
    /// everything done to the document since in the order it was done
    /// (M13.1). The elements the changes can restyle, by the rules of
    /// [`crate::invalidation`], are restyled shallowest first, each
    /// from its parent's style; one whose style changed has its
    /// children restyled too, since they inherit from it, and one
    /// marked with its subtree has all of it restyled. The styles of
    /// nodes taken out of the tree are forgotten. Where that cannot
    /// give what a full cascade would — the journal overflowed, the
    /// root's font size, which `rem` reads, changed, or an `@media`
    /// list answers otherwise in `context` — the document is cascaded
    /// whole. The result is what a full cascade would give.
    pub fn restyle(
        &self,
        document: &Document,
        context: &CascadeContext<'_>,
        styles: &mut Styles,
        changes: &[Change],
    ) -> Restyle {
        self.restyle_animated(document, context, styles, changes, &[])
    }

    /// [`Stylesheets::restyle`], with the elements `animated` restyled
    /// too, as elements whose own style changed: those whose animations
    /// give something new at the timeline's time (M22.3). A node taken
    /// out of the document, put back or not, has its animations
    /// cancelled, as in the reference browser, where an element moved
    /// starts its animations again.
    pub fn restyle_animated(
        &self,
        document: &Document,
        context: &CascadeContext<'_>,
        styles: &mut Styles,
        changes: &[Change],
        animated: &[NodeId],
    ) -> Restyle {
        self.restyle_flushed(document, context, styles, changes, animated, None)
    }

    /// [`Stylesheets::restyle_animated`], an element `styles` has not met
    /// taking its before-change style from `flushed`, the styles a
    /// script's style flush computed since (CSS Transitions 1 section 3,
    /// G46): one a script styled before it changed it transitions from
    /// that style, as the reference browser has it.
    pub fn restyle_flushed(
        &self,
        document: &Document,
        context: &CascadeContext<'_>,
        styles: &mut Styles,
        changes: &[Change],
        animated: &[NodeId],
        flushed: Option<&Styles>,
    ) -> Restyle {
        dom::hook!("style::restyle_flushed");
        if let Some(animations) = context.animations
            && !animations.borrow().is_empty()
        {
            let taken_out: HashSet<NodeId> = changes
                .iter()
                .filter_map(|change| match change {
                    Change::Removed { child, .. } => Some(*child),
                    _ => None,
                })
                .flat_map(|child| document.subtree(child))
                .collect();
            if !taken_out.is_empty() {
                animations
                    .borrow_mut()
                    .retain(|node| !taken_out.contains(&node));
            }
        }
        #[cfg(feature = "crosscheck")]
        let before = styles.clone();
        #[cfg(any(debug_assertions, fuzzing, feature = "crosscheck"))]
        crosscheck::begin();
        let restyle =
            self.restyle_reaching(document, context, styles, changes, animated, &[], flushed);
        #[cfg(any(debug_assertions, fuzzing, feature = "crosscheck"))]
        crosscheck::check(self, document, context, styles);
        #[cfg(feature = "crosscheck")]
        if !restyle.full {
            crosscheck::against_everything(
                self, document, context, before, styles, changes, animated, flushed,
            );
        }
        restyle
    }

    /// The containers of `sizes`, a layout's, whose content box changed
    /// from the one `styles` were computed with, restyled with their
    /// subtrees against it (D72): what the engine does after a layout,
    /// at most [`crate::container::MAX_CONTAINER_PASSES`] times. `None`
    /// when no container's size changed.
    pub fn restyle_containers(
        &self,
        document: &Document,
        context: &CascadeContext<'_>,
        styles: &mut Styles,
        sizes: &ContainerSizes,
    ) -> Option<Restyle> {
        dom::hook!("style::restyle_containers");
        let changed = styles.containers_changed(sizes);
        styles.container_sizes = sizes.clone();
        if changed.is_empty() {
            return None;
        }
        #[cfg(any(debug_assertions, fuzzing, feature = "crosscheck"))]
        crosscheck::begin();
        let restyle = self.restyle_reaching(document, context, styles, &[], &[], &changed, None);
        #[cfg(any(debug_assertions, fuzzing, feature = "crosscheck"))]
        crosscheck::check(self, document, context, styles);
        Some(restyle)
    }

    /// [`Stylesheets::restyle_flushed`], with the elements `subtrees`
    /// restyled with everything under them too.
    #[allow(clippy::too_many_arguments)]
    fn restyle_reaching(
        &self,
        document: &Document,
        context: &CascadeContext<'_>,
        styles: &mut Styles,
        changes: &[Change],
        animated: &[NodeId],
        subtrees: &[NodeId],
        flushed: Option<&Styles>,
    ) -> Restyle {
        dom::hook!("style::restyle_reaching");
        let invalidation = invalidate(document, &self.features, changes);
        let mut cascader = self.cascader(document, context);
        cascader.root_font = styles.root_font.clone();
        cascader.container_sizes = styles.container_sizes.clone();
        let preferred_dark = context.media.preferences.color_scheme == ColorScheme::Dark;
        if invalidation.everything
            || cascader.media != styles.media
            || cascader.page_scheme != styles.page_scheme
            || styles
                .preferred_dark
                .is_some_and(|dark| dark != preferred_dark)
        {
            *styles = cascader.cascade(Some(styles));
            return Restyle::full(styles);
        }
        for removed in &invalidation.removed {
            for node in document.shadow_including_subtree(*removed) {
                styles.forget(node);
            }
        }
        // The flat tree changed (D68): a host's light children it no
        // longer holds, a shadow root attached with no slot for them or
        // a slot's assigned nodes others, are not styled, as a whole
        // cascade leaves them (G46: the frame's styles kept Reddit's
        // unassigned shreddit-player styled).
        for change in changes {
            let Change::FlatTree { node } = change else {
                continue;
            };
            let host = if document.shadow_root(*node).is_some() {
                Some(*node)
            } else if document.is_slot(*node) {
                document.shadow_host(document.root_node(*node, false))
            } else {
                None
            };
            let Some(host) = host else {
                continue;
            };
            let left: Vec<NodeId> = document
                .children(host)
                .filter(|&child| document.is_element(child) && !document.in_flat_tree(child))
                .collect();
            for child in left {
                for node in document.shadow_including_subtree(child) {
                    styles.forget(node);
                }
            }
        }
        let mut restyle = Restyle::default();
        // Whether a container's type, names or custom properties can
        // change what its subtree's queries or units answer (D72).
        let watches_containers = self.rules.has_containers() || !styles.queried.is_empty();
        // By depth, shallowest first: every ancestor's style is final
        // before a node is restyled from its parent's.
        let mut levels: BTreeMap<usize, Vec<NodeId>> = BTreeMap::new();
        let mut pending = invalidation.dirty;
        let mut depths = invalidation.depths;
        // An element restyled for its animation alone, no change reaching
        // it, takes the declarations it matched last (2c, 2026-11-26);
        // every element restyled for an animation keeps the ones it
        // matches now. Where containers are watched, not one with an
        // ancestor restyled now too: that container's type, names or
        // custom properties may answer its queries otherwise. A
        // container's size a layout changed restyles its subtree, which
        // is then pending (2026-12-05: Plex, its queries watched, matched
        // its 195 animated elements again at each frame).
        cascader.matched = std::mem::take(&mut styles.matched);
        cascader.sheets = self.id;
        if !plain() {
            cascader.keep_matched = animated.iter().copied().collect();
            let restyled = |node: NodeId| {
                animated.contains(&node) || pending.contains_key(&node) || subtrees.contains(&node)
            };
            cascader.animation_only = animated
                .iter()
                .copied()
                .filter(|&node| !pending.contains_key(&node) && !subtrees.contains(&node))
                .filter(|&node| {
                    !watches_containers || !document.flat_ancestors(node).any(&restyled)
                })
                .collect();
        }
        for &node in animated {
            if document.is_element(node) && styles.get(node).is_some() {
                pending.entry(node).or_insert(Reach::Element);
            }
        }
        for &node in subtrees {
            if document.is_element(node) && styles.get(node).is_some() {
                pending.insert(node, Reach::Subtree);
            }
        }
        // Through the flat tree (D68): what an element inherits from.
        for &node in pending.keys() {
            levels
                .entry(depths.depth(document, node).unwrap_or(0))
                .or_default()
                .push(node);
        }
        let first_element = document.document_element();
        let no_parent = Computed::default();
        while let Some((depth, nodes)) = levels.pop_first() {
            for node in nodes {
                let Some(reach) = pending.remove(&node) else {
                    continue; // listed twice
                };
                let parent = document
                    .flat_parent(node)
                    .and_then(|parent| styles.computed(parent))
                    .unwrap_or(&no_parent);
                // The root element resolves `rem` against the initial
                // font size, every other element against the root's.
                let rem = if Some(node) == first_element {
                    ComputedStyle::default().font_size_px
                } else {
                    styles.rem
                };
                // The style it had is its before-change style, if it was
                // rendered (M22.1).
                let old = styles.computed(node);
                // One these styles have not met takes the script's flush
                // of it, its pseudo-elements' styles with it (G46).
                let had = old.or_else(|| flushed.and_then(|f| f.computed(node)));
                let before =
                    Before::Known(had.filter(|had| !had.unrendered).map(|had| &*had.style));
                // A change to a pseudo-element's style counts as one to
                // the element's: how layout hears of it.
                let computed =
                    cascader.style_of(node, Parent::of(parent), rem, before, had, styles);
                restyle.computed += 1;
                let changed = old != Some(&computed);
                // What the queries of the elements under a container read
                // of it, its type, names and custom properties, changed:
                // all of them are restyled (D72).
                let container_changed = watches_containers
                    && changed
                    && old.is_none_or(|old| {
                        old.style.container_type != computed.style.container_type
                            || old.style.container_names != computed.style.container_names
                            || old.style.custom != computed.style.custom
                    });
                // What layout reads, the style and the pseudo-elements',
                // changed; or only what the cascade keeps beside them,
                // which the children read: the after-change style a
                // transition's start or end alone changes (M22.1).
                let shown = changed
                    && old.is_none_or(|old| {
                        old.style != computed.style || old.pseudo != computed.pseudo
                    });
                let composited = old
                    .filter(|_| shown)
                    .and_then(|old| composited_change(node, old, &computed));
                // Whether its children can be styled otherwise for it
                // (G254): a change of what none of them reads, a border's
                // colour at an animation's frame, restyles none but those
                // that read it whole.
                let children_read =
                    changed && old.is_none_or(|old| reaches_children(old, &computed));
                // An equal style leaves the one in place, whose effects
                // the layout's boxes carry: what a later composited
                // change finds them by (M22.4).
                let computed = match old {
                    Some(old) if changed && !shown => Computed {
                        style: old.style.clone(),
                        pseudo: old.pseudo.clone(),
                        ..computed
                    },
                    _ => computed,
                };
                if changed {
                    styles.set(node, computed);
                }
                match composited {
                    Some(composited) => restyle.composited.extend(composited),
                    None if shown => restyle.changed.push(node),
                    None => {}
                }
                if changed || reach == Reach::Subtree {
                    let child_reach = if reach == Reach::Subtree || container_changed {
                        Reach::Subtree
                    } else {
                        Reach::Element
                    };
                    // Each child when they can read the change, else those
                    // that read their parent whole, and any not styled yet.
                    let every = children_read || child_reach == Reach::Subtree;
                    let children: Vec<NodeId> = document
                        .flat_children(node)
                        .filter(|&child| document.is_element(child))
                        .filter(|&child| {
                            every || styles.computed(child).is_none_or(|c| c.reads_parent)
                        })
                        .collect();
                    for child in children {
                        match pending.get_mut(&child) {
                            Some(r) => *r = (*r).max(child_reach),
                            None => {
                                pending.insert(child, child_reach);
                                levels.entry(depth + 1).or_default().push(child);
                            }
                        }
                    }
                }
            }
        }
        styles.matched = std::mem::take(&mut cascader.matched);
        styles.matches_kept += cascader.kept_count;
        styles.uses_viewport_units |= cascader.viewport_used.get();
        styles.uses_font_units |= cascader.fonts_used.get();
        styles.queried.extend(cascader.queried.take());
        if cascader.scheme_read.get() {
            styles.preferred_dark = Some(preferred_dark);
        }
        let rem = first_element
            .and_then(|root| styles.get(root))
            .map_or(ComputedStyle::default().font_size_px, |s| s.font_size_px);
        let root_font = first_element
            .and_then(|root| styles.get(root))
            .and_then(|s| s.font.clone());
        // The root's font matters to the root units alone.
        if rem != styles.rem || (root_font != styles.root_font && styles.uses_font_units) {
            *styles = cascader.cascade(Some(styles));
            return Restyle::full(styles);
        }
        styles.root_font = root_font;
        restyle
    }
}

/// What layout asks of the cascade once it knows where an element's
/// content falls (M16): the style of an element or a pseudo-element
/// that inherits from something other than its parent or originating
/// element. A `::first-letter` inherits from the element its text is
/// in, or from the `::first-letter` around it (Pseudo-Elements 4
/// §2.2.3); a `::first-line` from the block whose line it is, and an
/// element on that line from it (§2.1.3). Only the box tree finds
/// these; `layout` defines no cascade of its own, so it asks through
/// this.
pub trait Recascade {
    /// The style of the element `element`, cascaded from its rules as
    /// [`Styles::get`]'s is, but inheriting from `parent`.
    fn element(&self, element: NodeId, parent: &ComputedStyle) -> ComputedStyle;

    /// The style of the element `element`'s `pseudo`, cascaded from its
    /// rules as [`Styles::pseudo`]'s is, but inheriting from `parent`;
    /// `None` when no rule styles it.
    fn pseudo_element(
        &self,
        element: NodeId,
        pseudo: PseudoElement,
        parent: &ComputedStyle,
    ) -> Option<ComputedStyle>;
}

/// [`Recascade`] over a document, the [`Stylesheets`] and context it was
/// cascaded with, and the styles that gave: an element's rules are
/// matched again for each question, which layout asks once per
/// `::first-letter` box and `::first-line`, and per inline box on a first
/// line's run — but for a pseudo-element of an element asked with the
/// element's own style as parent, whose style the cascade kept.
pub struct Recascader<'a> {
    sheets: &'a Stylesheets,
    document: &'a Document,
    styles: &'a Styles,
    context: &'a CascadeContext<'a>,
    /// Made when first asked: making it gathers the rules in force, the
    /// most of a recascade's cost where it is asked nothing (2026-12-10:
    /// GitHub's SVGs, whose trees were built at every frame of an
    /// animation of one of them, 8 ms a frame for none of their
    /// elements being an instance). Made later, it is the one made at
    /// once: what it is made from, the sheets, the document and the
    /// context, are lent for the recascader's life and change in none
    /// of it, and of the animations it reads only whether there are
    /// any, their state being read as each element is asked, by either.
    cascader: OnceCell<RefCell<Cascader<'a>>>,
}

impl Stylesheets {
    /// A [`Recascade`] over `document` and these sheets, with
    /// `context`, the cascade's, and `styles`, what it gave.
    pub fn recascader<'a>(
        &'a self,
        document: &'a Document,
        styles: &'a Styles,
        context: &'a CascadeContext<'a>,
    ) -> Recascader<'a> {
        Recascader {
            sheets: self,
            document,
            styles,
            context,
            cascader: OnceCell::new(),
        }
    }
}

/// A declaration block that applied to an element (M36, the DevTools'
/// element inspector): its origin, its selector and specificity, the
/// conditional and layer rules around it, and its declarations.
#[derive(Debug, Clone, PartialEq)]
pub struct MatchedRule {
    pub origin: RuleOrigin,
    /// The selector list as written, empty for a style attribute or
    /// presentational hints.
    pub selector: String,
    /// The highest specificity of the selectors of it that matched.
    pub specificity: (u32, u32, u32),
    /// The at-rules it is inside, outermost first: `@media ...`,
    /// `@supports ...`, `@layer ...`.
    pub conditions: Vec<String>,
    pub declarations: Vec<MatchedDeclaration>,
}

/// Where a matched rule is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleOrigin {
    /// The browser's own stylesheet.
    UserAgent,
    /// The document's stylesheet of this index among its sheets.
    Author(usize),
    /// HTML's presentational hints and SVG's presentation attributes.
    Hints,
    /// The element's `style` attribute.
    Inline,
}

/// A declaration of a matched rule: overridden when one later in the
/// cascade's order sets every longhand it sets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedDeclaration {
    pub name: String,
    pub value: String,
    pub important: bool,
    pub overridden: bool,
}

impl<'a> Recascader<'a> {
    /// The cascader, made when first asked.
    fn cascader(&self) -> &RefCell<Cascader<'a>> {
        self.cascader
            .get_or_init(|| RefCell::new(self.sheets.cascader(self.document, self.context)))
    }

    /// The declaration blocks that apply to `element` itself (its
    /// pseudo-elements aside), the first that wins first (M36): the
    /// style attribute's, then the rules by their cascade order, each
    /// declaration marked overridden where a later one sets what it
    /// sets.
    pub fn matched_rules(&self, element: NodeId) -> Vec<MatchedRule> {
        let mut cascader = self.cascader().borrow_mut();
        let cascader = &mut *cascader;
        let document = self.document;
        let svg = document.svg_tag(element).is_some();
        // Each block's declarations by cascade key: (tier, layer,
        // specificity, order, block, declaration).
        let mut blocks: Vec<MatchedRule> = Vec::new();
        let mut keys: Vec<(u8, u32, Specificity, u32, usize, usize)> = Vec::new();
        let mut order = 0u32;
        let ua = ua();
        for (in_force, author) in [(&cascader.ua, false), (&cascader.author, true)] {
            if author {
                let ua_important = ua_important_declarations(document, element);
                if !ua_important.is_empty() {
                    add_block(
                        &mut blocks,
                        &mut keys,
                        &mut order,
                        RuleOrigin::UserAgent,
                        String::new(),
                        Specificity::default(),
                        Vec::new(),
                        (TierBase::UserAgent, 0, 0),
                        &ua_important,
                    );
                }
                // The hints come before every author sheet's rules.
                let hints = hint_declarations(document, element, cascader.context.frame_margins);
                if !hints.is_empty() {
                    add_block(
                        &mut blocks,
                        &mut keys,
                        &mut order,
                        RuleOrigin::Hints,
                        String::new(),
                        Specificity::default(),
                        Vec::new(),
                        (TierBase::AuthorSheet, 0, 0),
                        &hints,
                    );
                }
            }
            in_force.candidates(document, element, &mut cascader.candidates);
            let candidates = std::mem::take(&mut cascader.candidates);
            for (place, specificity) in
                matching_rules(&mut cascader.matcher, (element, svg), in_force, &candidates)
            {
                let rule = &in_force[place as usize];
                let (sheet, selector, conditions) = if author {
                    self.sheets.rules.described(&self.sheets.sheets, rule.rule)
                } else {
                    ua.rules
                        .described(std::slice::from_ref(&ua.sheet), rule.rule)
                };
                let (origin, base) = if author {
                    (RuleOrigin::Author(sheet as usize), TierBase::AuthorSheet)
                } else {
                    (RuleOrigin::UserAgent, TierBase::UserAgent)
                };
                add_block(
                    &mut blocks,
                    &mut keys,
                    &mut order,
                    origin,
                    selector,
                    specificity,
                    conditions,
                    (base, rule.layer, rule.important_layer),
                    rule.declarations,
                );
            }
            cascader.candidates = candidates;
        }
        if let Some(style_attr) = document.attr(element, "style")
            && cascader
                .context
                .inline_styles
                .is_none_or(|inline| inline.allowed(element, style_attr))
            && let Ok(decls) = css::parse_style_attribute(style_attr)
        {
            add_block(
                &mut blocks,
                &mut keys,
                &mut order,
                RuleOrigin::Inline,
                String::new(),
                Specificity::default(),
                Vec::new(),
                (TierBase::AuthorInline, 0, 0),
                &decls,
            );
        }
        // From the winner down, a declaration is overridden when what it
        // sets is set already.
        keys.sort_by_key(|&(tier, layer, specificity, order, ..)| {
            (tier, layer, specificity, order)
        });
        let mut set: HashSet<String> = HashSet::new();
        for &(.., block, index) in keys.iter().rev() {
            let declaration = &mut blocks[block].declarations[index];
            let longhands: Vec<String> = match crate::animate::longhands_of(&declaration.name) {
                list if list.is_empty() => vec![declaration.name.clone()],
                list => list
                    .iter()
                    .map(|longhand| format!("{longhand:?}"))
                    .collect(),
            };
            let mut new = false;
            for longhand in longhands {
                new |= set.insert(longhand);
            }
            declaration.overridden = !new;
        }
        // The rules from the winner down, each by its first place in the
        // cascade's order: the style attribute first, then the most
        // specific, and so on.
        let mut ranked: Vec<(Option<CascadeKey>, MatchedRule)> = blocks
            .into_iter()
            .enumerate()
            .map(|(block, rule)| {
                let rank = keys
                    .iter()
                    .filter(|key| key.4 == block)
                    .map(|&(tier, layer, specificity, order, ..)| (tier, layer, specificity, order))
                    .min();
                (rank, rule)
            })
            .collect();
        ranked.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
        ranked.into_iter().map(|(_, rule)| rule).collect()
    }
}

/// A declaration's place in the cascade's order: its tier, layer,
/// specificity and order.
type CascadeKey = (u8, u32, Specificity, u32);

/// Adds the block of `declarations` to `blocks`, and each declaration's
/// cascade key to `keys`.
#[allow(clippy::too_many_arguments)]
fn add_block(
    blocks: &mut Vec<MatchedRule>,
    keys: &mut Vec<(u8, u32, Specificity, u32, usize, usize)>,
    order: &mut u32,
    origin: RuleOrigin,
    selector: String,
    specificity: Specificity,
    conditions: Vec<String>,
    (base, layer, important_layer): (TierBase, u32, u32),
    declarations: &[css::Declaration],
) {
    let block = blocks.len();
    for (index, decl) in declarations.iter().enumerate() {
        let layer = if decl.important {
            important_layer
        } else {
            layer
        };
        keys.push((
            tier(base, decl.important),
            layer,
            specificity,
            *order,
            block,
            index,
        ));
        *order += 1;
    }
    blocks.push(MatchedRule {
        origin,
        selector,
        specificity: (specificity.0, specificity.1, specificity.2),
        conditions,
        declarations: declarations
            .iter()
            .map(|decl| MatchedDeclaration {
                name: decl.name.clone(),
                value: crate::serialize::tokens(&decl.value),
                important: decl.important,
                overridden: false,
            })
            .collect(),
    });
}

/// The rules of `sheet` whose selectors match `element` itself, by their
/// places, each with the highest specificity of those that matched, of
/// `candidates` only, as [`collect_from_sheet`] tries them.
fn matching_rules<'a>(
    matcher: &mut Matcher<'a>,
    (element, svg): (NodeId, bool),
    sheet: &InForce<'a>,
    candidates: &[(u32, u32)],
) -> Vec<(u32, Specificity)> {
    let mut out = Vec::new();
    let mut next = 0;
    while next < candidates.len() {
        let place = candidates[next].0;
        let start = next;
        while next < candidates.len() && candidates[next].0 == place {
            next += 1;
        }
        let rule = &sheet[place as usize];
        if rule.svg_only && !svg {
            continue;
        }
        let roots = rule
            .scope
            .map(|scope| scoping_roots(matcher, sheet, scope, element));
        let list: &'a SelectorList = rule.list;
        let mut best: Option<Specificity> = None;
        for &(_, index) in &candidates[start..next] {
            let selector = &list.0[index as usize];
            if selector.pseudo_element.is_some() {
                continue;
            }
            let matches = match &roots {
                None => matcher.matches_element(element, selector),
                Some(roots) => roots.iter().any(|&(root, _)| {
                    matcher.set_rule_scope(Some(root));
                    let found = matcher.matches_element(element, selector);
                    matcher.set_rule_scope(None);
                    found
                }),
            };
            if matches {
                best = best.max(Some(selector.specificity));
            }
        }
        if let Some(specificity) = best {
            out.push((place, specificity));
        }
    }
    out
}

impl Recascader<'_> {
    /// `cascade` of `element`'s matched declarations, resolved as the
    /// cascade resolves them: the root element's `rem` is the initial
    /// font size, every other element's the root's.
    fn with_matched<R>(
        &self,
        element: NodeId,
        cascade: impl FnOnce(&Matched<'_>, &Resolution<'_>) -> R,
    ) -> R {
        dom::hook!("style::with_matched");
        self.with_matched_for(element, None, cascade)
    }

    /// [`Recascader::with_matched`], or with `highlight` the declarations
    /// of the rules for `element`'s `::highlight()` of that name alone,
    /// in the element's place.
    fn with_matched_for<R>(
        &self,
        element: NodeId,
        highlight: Option<HighlightName>,
        cascade: impl FnOnce(&Matched<'_>, &Resolution<'_>) -> R,
    ) -> R {
        dom::hook!("style::with_matched_for");
        let mut cascader = self.cascader().borrow_mut();
        let cascader = &mut *cascader;
        let containers = Containers {
            document: self.document,
            styles: self.styles,
            sizes: &self.styles.container_sizes,
            queried: &cascader.queried,
            substitutions: &cascader.substitutions,
            viewport: (
                cascader.context.viewport_width,
                cascader.context.viewport_height,
            ),
            rem: self.styles.rem,
            fonts: cascader.context.fonts,
            own: None,
        };
        let matched = match highlight {
            None => declarations_for(
                self.document,
                (&mut cascader.matcher, &mut cascader.candidates),
                element,
                (&cascader.ua, &cascader.author, &cascader.shadow),
                (cascader.context.inline_styles, cascader.context.top_layer),
                cascader.context.frame_margins,
                Some(&containers),
            ),
            Some(name) => highlight_declarations(
                self.document,
                (&mut cascader.matcher, &mut cascader.candidates),
                element,
                (&cascader.ua, &cascader.author, &cascader.shadow),
                name,
                Some(&containers),
            ),
        };
        let rem = if self.document.document_element() == Some(element) {
            ComputedStyle::default().font_size_px
        } else {
            self.styles.rem
        };
        let resolution = Resolution {
            rem,
            root: self.document.document_element() == Some(element),
            page_scheme: cascader.page_scheme.as_deref().map(String::as_str),
            context: cascader.context,
            viewport_used: &cascader.viewport_used,
            fonts_used: Some(&cascader.fonts_used),
            root_font: self
                .styles
                .root_font
                .as_deref()
                .filter(|_| self.document.document_element() != Some(element)),
            root_size: rem,
            scheme_read: Some(&cascader.scheme_read),
            attributes: self.document.attrs(element).unwrap_or_default(),
            substitutions: &cascader.substitutions,
            containers: Some(&containers),
            units_from: self.document.flat_parent_element(element),
            containers_used: &cascader.containers_used,
        };
        cascade(&matched, &resolution)
    }
}

impl Recascader<'_> {
    /// The style of `element`'s `::highlight(name)` (CSS Pseudo 4 section
    /// 3.5, CSS Highlight API section 3, gap batch H), cascaded from its
    /// rules and inheriting from `parent`: the same highlight's style of
    /// the element's parent, as highlights inherit, or [`highlight_root`]
    /// for the root element. `None` when no rule styles it, the style
    /// then being `parent`'s inherited values.
    pub fn highlight(
        &self,
        element: NodeId,
        name: HighlightName,
        parent: &ComputedStyle,
    ) -> Option<ComputedStyle> {
        dom::hook!("style::highlight");
        self.with_matched_for(element, Some(name), |matched, resolution| {
            let applied = matched.of(Target::Element);
            (!applied.is_empty())
                .then(|| compute_style(applied, parent, Target::Highlight, resolution, None, None))
        })
    }
}

/// What the root element's highlights inherit from (CSS Pseudo 4
/// section 3.5): the root's own style, its `color` left as
/// `currentcolor`, so that a highlight that sets no colour draws its
/// text in the colour under it, as the reference browser does.
pub fn highlight_root(root: &ComputedStyle) -> ComputedStyle {
    let mut style = ComputedStyle::inherited_from(root);
    style.color = Color::CURRENT;
    style
}

impl Recascade for Recascader<'_> {
    fn element(&self, element: NodeId, parent: &ComputedStyle) -> ComputedStyle {
        let base = self.with_matched(element, |matched, resolution| {
            element_style(
                self.document,
                element,
                matched,
                parent,
                resolution,
                None,
                None,
            )
        });
        // Its animations and transitions at the timeline's time, as the
        // cascade applied them, none started, matched again or cancelled.
        let animating = self
            .cascader()
            .borrow()
            .sample((element, None), &base, None);
        let parent = Parent {
            style: parent,
            after_change: None,
            display_none: false,
            unrendered: false,
        };
        let animations = self.cascader().borrow().context.animations;
        changed_style(
            animations,
            (element, None),
            base,
            animating.as_ref(),
            parent,
            Before::Unknown,
            |_| true,
            |parent, animated, transitioned| {
                self.with_matched(element, |matched, resolution| {
                    element_style(
                        self.document,
                        element,
                        matched,
                        parent,
                        resolution,
                        animated,
                        transitioned,
                    )
                })
            },
            |_, _| None,
        )
        .0
    }

    fn pseudo_element(
        &self,
        element: NodeId,
        pseudo: PseudoElement,
        parent: &ComputedStyle,
    ) -> Option<ComputedStyle> {
        let target = Target::of(pseudo)?;
        // From the element's own style, it is what the cascade kept: no
        // rule need be matched again; but a `::before` or an `::after`
        // with no box is not kept, and is computed here, on demand.
        if self.styles.get(element) == Some(parent) {
            if let Some(kept) = self.styles.pseudo(element, pseudo) {
                return Some(kept.clone());
            }
            if !matches!(target, Target::Before | Target::After) {
                return None;
            }
        }
        // A list item's marker has a style whether a rule styles it or
        // not, and nothing else has one.
        let marker = target == Target::Marker;
        if marker
            && !self
                .styles
                .get(element)
                .is_some_and(|s| s.display.is_list_item())
        {
            return None;
        }
        // Its container units are of the element's inclusive ancestors,
        // as the cascade's `pseudo_resolution` has them (2026-12-06: the
        // crosscheck found `10cqw` on demand of the parent's container).
        let base = self.with_matched(element, |matched, resolution| {
            let resolution = &Resolution {
                units_from: Some(element),
                ..*resolution
            };
            let applied = matched.of_pseudo(target, element, parent, resolution.containers);
            (marker || !applied.is_empty())
                .then(|| compute_style(&applied, parent, target, resolution, None, None))
        })?;
        let Some(pseudo) = target.animated() else {
            return Some(base);
        };
        let target_of = (element, Some(pseudo));
        let animating = self.cascader().borrow().sample(target_of, &base, None);
        let parent = Parent {
            style: parent,
            after_change: None,
            display_none: false,
            unrendered: false,
        };
        let animations = self.cascader().borrow().context.animations;
        let style = changed_style(
            animations,
            target_of,
            base,
            animating.as_ref(),
            parent,
            Before::Unknown,
            |_| true,
            |parent, animated, transitioned| {
                self.with_matched(element, |matched, resolution| {
                    let resolution = &Resolution {
                        units_from: Some(element),
                        ..*resolution
                    };
                    let own = self.styles.get(element).unwrap_or(parent);
                    compute_style(
                        &matched.of_pseudo(target, element, own, resolution.containers),
                        parent,
                        target,
                        resolution,
                        animated,
                        transitioned,
                    )
                })
            },
            |_, _| None,
        )
        .0;
        Some(style)
    }
}

/// An element's style from its `matched` declarations, inheriting from
/// `parent`, with the values of its animations in effect, `animated`,
/// and of its running transitions, `transitioned`: its `dir` attribute
/// read, the root element's and a legend's `display` blockified.
fn element_style(
    document: &Document,
    element: NodeId,
    matched: &Matched<'_>,
    parent: &ComputedStyle,
    resolution: &Resolution<'_>,
    animated: Option<&Animated<'_>>,
    transitioned: Option<&[Transitioning]>,
) -> ComputedStyle {
    dom::hook!("style::element_style");
    // A MathML script, or a part of a fraction, inherits a smaller font
    // and the compact style (D77).
    let scripted;
    let parent = match script_level(document, element, parent) {
        Some(scripted_parent) => {
            scripted = scripted_parent;
            &scripted
        }
        None => parent,
    };
    let mut style = compute_style(
        matched.of(Target::Element),
        parent,
        Target::Element,
        resolution,
        animated,
        transitioned,
    );
    // The root element's box is a block container or a table, whatever
    // its `display` (CSS2 §9.7, css-display-3 §2.7): what the canvas
    // takes its background from, and every other box is inside.
    if document.document_element() == Some(element) {
        style.display = match style.display {
            // The root's `contents` is `block` (css-display-3 section
            // 2.5).
            Display::Contents => Display::Block,
            other => other.blockified(),
        };
        style.root = true;
    }
    // `math` is MathML's elements' alone: on another it computes to the
    // flow value (MathML Core section 2.1).
    if document.namespace(element) != Some(&dom::Namespace::MathMl) {
        style.display = style.display.without_math();
    } else {
        set_math_element(document, element, &mut style);
        // `semantics` shows its first child alone, the others being its
        // annotations (MathML Core section 3.7).
        if let Some(up) = document.parent_element(element)
            && document.namespace(up) == Some(&dom::Namespace::MathMl)
            && document.local_name(up) == Some("semantics")
            && document.element_children(up).next() != Some(element)
        {
            style.display = Display::None;
        }
    }
    // An element whose box is a replaced element's, a form control's or
    // a frame's, or SVG's other than its containers', makes none with
    // `contents`, as css-display-3's appendix B and the reference
    // browser have it.
    if style.display == Display::Contents && unboxes_to_nothing(document, element) {
        style.display = Display::None;
    }
    // A `legend` is blockified wherever it is, as in the reference
    // browser; a `fieldset` is marked for layout (HTML section 15.3.13).
    match document.tag(element) {
        Some("legend") => style.display = style.display.blockified(),
        Some("fieldset") => style.fieldset = true,
        _ => {}
    }
    if let Some(lang) = document.attr(element, "lang") {
        set_language(&mut style, lang);
    }
    top_layer::adjust(document, element, &mut style);
    // Whether it skips its contents (CSS Containment 2 section 4.1): an
    // `auto` one by its relevance to the user, which the engine keeps
    // as a state of the element (gap batch H).
    let skips = style.would_skip_contents(relevant(document, element));
    style.set_skips_contents(skips);
    style
}

/// Whether `element` is relevant to the user, as the engine last found
/// (CSS Containment 2 section 4.3).
fn relevant(document: &Document, element: NodeId) -> bool {
    document
        .state(element)
        .contains(dom::ElementState::RELEVANT)
}

/// The MathML Core layout the MathML element `element` takes (D77), its
/// attributes read for it: `mspace`'s `height` and `depth`, and its
/// `width` as its CSS width where no rule gives one, and `mfrac`'s
/// `linethickness`, each a length (MathML Core section 2.2.1), invalid
/// ones dropped.
fn set_math_element(document: &Document, element: NodeId, style: &mut ComputedStyle) {
    dom::hook!("style::set_math_element");
    use crate::computed::MathElement;
    let em = style.font_size_px;
    let length = |name: &str| {
        let tokens = css::tokenize(document.attr(element, name)?);
        let px = match single_token(&tokens)? {
            Token::Dimension { value, unit } => {
                let unit = LengthUnit::of(unit)?;
                match unit.absolute() {
                    Some(per) => value * per,
                    None if unit == LengthUnit::Em => value * f64::from(em),
                    // An `ex` is half an em here, as the font is not at
                    // hand.
                    None if unit == LengthUnit::Ex => value * f64::from(em) / 2.0,
                    None => return None,
                }
            }
            Token::Number { value, .. } if *value == 0.0 => 0.0,
            _ => return None,
        };
        px.is_finite().then_some(px as f32)
    };
    style.text_mut().math = match document.local_name(element).unwrap_or_default() {
        "mi" | "mn" | "mtext" | "ms" => MathElement::Token,
        "mo" => MathElement::Operator,
        "mspace" => {
            if style.width == Size::Auto
                && let Some(width) = length("width").filter(|w| *w >= 0.0)
            {
                style.width = Size::Px(width);
            }
            MathElement::Space {
                height: length("height").unwrap_or(0.0).max(0.0),
                depth: length("depth").unwrap_or(0.0).max(0.0),
            }
        }
        "mfrac" => MathElement::Fraction {
            thickness: length("linethickness").map(|t| t.max(0.0)),
        },
        "msqrt" => MathElement::Sqrt,
        "mroot" => MathElement::Root,
        "msub" => MathElement::Sub,
        "msup" => MathElement::Sup,
        "msubsup" => MathElement::SubSup,
        "munder" => MathElement::Under,
        "mover" => MathElement::Over,
        "munderover" => MathElement::UnderOver,
        _ => MathElement::Row,
    };
}

/// The style a MathML element inherits in place of `parent` when it is a
/// script or a part of a fraction (MathML Core section 4's UA sheet, its
/// `math-depth` and `math-style`, D77): every child of an `mfrac`, and
/// every child but the first of the scripted and the limit elements, is
/// `compact`, and set at `math-depth` one more than its parent's, a font
/// 71% of its parent's (the MATH table's scriptPercentScaleDown's
/// fallback), where its parent is compact, as `auto-add` makes it for a
/// fraction's, or always, as `add(1)` makes it for a script's; `mroot`'s
/// index two more. `None` for any other element, which inherits its
/// parent's style as it is.
fn script_level(
    document: &Document,
    element: NodeId,
    parent: &ComputedStyle,
) -> Option<ComputedStyle> {
    dom::hook!("style::script_level");
    use crate::computed::MathStyle;
    if document.namespace(element) != Some(&dom::Namespace::MathMl) {
        return None;
    }
    let up = document.parent_element(element)?;
    if document.namespace(up) != Some(&dom::Namespace::MathMl) {
        return None;
    }
    let first = document.element_children(up).next() == Some(element);
    let levels = match document.local_name(up)? {
        "mfrac" if parent.text().math_style == MathStyle::Compact => 1,
        "mfrac" => 0,
        "mroot" if !first => 2,
        "msub" | "msup" | "msubsup" | "munder" | "mover" | "munderover" if !first => 1,
        _ => return None,
    };
    let mut scripted = parent.clone();
    scripted.font_size_px *= 0.71f32.powi(levels);
    scripted.text_mut().math_style = MathStyle::Compact;
    Some(scripted)
}

/// Whether `element` makes no box at all with `display: contents`
/// (css-display-3 appendix B, D77): HTML's replaced elements, form
/// controls and frames, whose content is not their children's boxes;
/// and an SVG element but for those that only group others (`a`, `g`,
/// `switch`, `use`, `tspan`, `textPath` and an inner `svg`), the outer
/// `svg` among the others.
fn unboxes_to_nothing(document: &Document, element: NodeId) -> bool {
    dom::hook!("style::unboxes_to_nothing");
    if let Some(tag) = document.svg_tag(element) {
        let outer = document
            .parent_element(element)
            .is_none_or(|parent| document.svg_tag(parent).is_none());
        return outer
            || !matches!(
                tag,
                "a" | "g" | "switch" | "use" | "tspan" | "textPath" | "svg"
            );
    }
    matches!(
        document.tag(element),
        Some(
            "br" | "wbr"
                | "meter"
                | "progress"
                | "canvas"
                | "embed"
                | "object"
                | "audio"
                | "iframe"
                | "img"
                | "video"
                | "frame"
                | "frameset"
                | "input"
                | "textarea"
                | "select"
        )
    )
}

/// Takes `lang`, an element's `lang` attribute, as its content language,
/// which its descendants inherit: an empty one is unknown.
fn set_language(style: &mut ComputedStyle, lang: &str) {
    let lang = lang.trim().to_ascii_lowercase();
    let now = style.text().lang.as_deref();
    if now == Some(lang.as_str()) || (now.is_none() && lang.is_empty()) {
        return;
    }
    style.text_mut().lang = Some(Arc::from(lang));
}

/// The animations `motion` asks for (Animations 1 §2): an item of its
/// `animation-name` that names keyframes in force, with the other
/// properties' items at its place; an animation's effect is linear, its
/// timing function its keyframes'.
fn wanted<'k>(
    motion: &Motion,
    keyframes: impl Fn(&str) -> Option<KeyframesInForce<'k>>,
) -> Vec<Wanted> {
    motion
        .animations()
        .filter_map(|item| {
            let name = item.name?;
            let found = keyframes(name)?;
            Some(Wanted {
                name: Arc::clone(name),
                // The effect's timing is in milliseconds.
                duration_auto: item.duration.is_none(),
                timeline: item.timeline.clone(),
                range: [item.range_start.clone(), item.range_end.clone()],
                timing: Timing {
                    delay: item.delay * 1000.0,
                    duration: item.duration.unwrap_or(0.0) * 1000.0,
                    iterations: item.iteration_count,
                    direction: item.direction,
                    fill: item.fill_mode,
                    ..Timing::default()
                },
                easing: item.timing_function.clone(),
                paused: item.play_state == AnimationPlayState::Paused,
                composite: item.composition,
                longhands: Arc::from(found.keyframes.longhands.as_slice()),
            })
        })
        .collect()
}

/// What [`Stylesheets::restyle`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Restyle {
    /// The document was cascaded whole: every element counts as
    /// changed, and [`Restyle::changed`] is empty.
    pub full: bool,
    /// The elements whose computed style changed, a newly styled one
    /// among them, in the order they were restyled — but for those whose
    /// changes are composited.
    pub changed: Vec<NodeId>,
    /// The changes of style that are composited (M22.4): of an element,
    /// or a pseudo-element of it, in its transform or its opacity alone,
    /// leaving its box what it was to layout.
    pub composited: Vec<Composited>,
    /// How many elements had their style computed.
    pub computed: usize,
}

/// A composited change of style (M22.4): of an element's, or its
/// pseudo-element's, `transform`, `translate`, `rotate`, `scale` or
/// `opacity` alone, which leaves its box what it was to layout — a
/// stacking context or not, a containing block for absolutely and fixed
/// positioned boxes or not, flattening its 3D content or not. Nothing
/// inherits those properties, and layout reads none of them: the
/// caller can give the boxes the new effects rather than lay them out.
#[derive(Debug, Clone, PartialEq)]
pub struct Composited {
    pub node: NodeId,
    pub pseudo: Option<PseudoElement>,
    /// The effects the style it replaces had, which its boxes carry.
    pub old: Arc<Effects>,
    /// Its new effects.
    pub new: Arc<Effects>,
    /// Whether its transform changed, which can change the scrollable
    /// overflow its boxes are part of.
    pub transformed: bool,
    /// The style it replaces and the new one, which differ in these
    /// effects alone (T4.3, M35): a box that carries the very style
    /// takes the new one rather than a copy of its own.
    pub old_style: Arc<ComputedStyle>,
    pub new_style: Arc<ComputedStyle>,
}

/// The composited changes from `old` to `new`, the computed styles of the
/// element `node` before a change and after it, when every change is one;
/// `None` when any is not, an element's own or a pseudo-element's.
fn composited_change(node: NodeId, old: &Computed, new: &Computed) -> Option<Vec<Composited>> {
    if old.display_none != new.display_none || old.unrendered != new.unrendered {
        return None;
    }
    let mut out = Vec::new();
    // The after-change styles are the children's to read, not layout's.
    composited_style(node, None, &old.style, &new.style, &mut out)?;
    match (old.pseudo.as_deref(), new.pseudo.as_deref()) {
        (None, None) => {}
        (Some(a), Some(b)) => {
            // Every pseudo-element style kept, named so that one kept
            // later is not passed over.
            let PseudoStyles {
                before,
                after,
                first_letter,
                first_line,
                marker,
                backdrop,
                details_content,
                details_content_before,
                details_content_after,
            } = a;
            for (pseudo, a, b) in [
                (PseudoElement::Before, before, &b.before),
                (PseudoElement::After, after, &b.after),
                (PseudoElement::FirstLetter, first_letter, &b.first_letter),
                (PseudoElement::FirstLine, first_line, &b.first_line),
                (PseudoElement::Marker, marker, &b.marker),
                (PseudoElement::Backdrop, backdrop, &b.backdrop),
                (
                    PseudoElement::DetailsContent,
                    details_content,
                    &b.details_content,
                ),
                (
                    PseudoElement::DetailsContentBefore,
                    details_content_before,
                    &b.details_content_before,
                ),
                (
                    PseudoElement::DetailsContentAfter,
                    details_content_after,
                    &b.details_content_after,
                ),
            ] {
                match (a, b) {
                    (None, None) => {}
                    (Some(a), Some(b)) => composited_style(node, Some(pseudo), a, b, &mut out)?,
                    _ => return None,
                }
            }
        }
        _ => return None,
    }
    Some(out)
}

/// Adds to `out` the composited change from `old` to `new`, styles of
/// `node`'s `pseudo`, if they differ; `None` when they differ otherwise.
/// A style with no effects of its own is not composited from: no box
/// can be told to carry them.
fn composited_style(
    node: NodeId,
    pseudo: Option<PseudoElement>,
    old: &Arc<ComputedStyle>,
    new: &Arc<ComputedStyle>,
    out: &mut Vec<Composited>,
) -> Option<()> {
    if old == new {
        return Some(());
    }
    let (Some(a), Some(b)) = (&old.effects, &new.effects) else {
        return None;
    };
    let without = |style: &ComputedStyle| ComputedStyle {
        effects: None,
        ..style.clone()
    };
    let blank = |effects: &Effects| Effects {
        transform: Vec::new(),
        translate: None,
        rotate: None,
        scale: None,
        opacity: 1.0,
        // What a transition or an animation acts as if `will-change`
        // named (G33) is layout's only where it makes a stacking context
        // or a containing block, which the checks below compare.
        animated: WillChange::AUTO,
        ..effects.clone()
    };
    if without(old) != without(new) || blank(a) != blank(b) {
        return None;
    }
    // The rest of the effects equal, whether the box has a transform,
    // is a stacking context and contains its absolutely and fixed
    // positioned descendants is what layout reads of them, as a box the
    // transforms apply to or, for an `inline` element's, which may be an
    // inline box, as one they do not (css-transforms-1 section 3); and an
    // opacity can flatten its 3D content.
    let inline = old.display == Display::Inline || new.display == Display::Inline;
    let same_as = |transformable: bool| {
        a.is_stacking_context_of(transformable) == b.is_stacking_context_of(transformable)
            && a.contains_all_of(transformable) == b.contains_all_of(transformable)
    };
    let same_to_layout = a.has_transform() == b.has_transform()
        && same_as(true)
        && (!inline || same_as(false))
        && a.used_transform_style(old.overflow()) == b.used_transform_style(new.overflow());
    if !same_to_layout {
        return None;
    }
    out.push(Composited {
        node,
        pseudo,
        old: Arc::clone(a),
        new: Arc::clone(b),
        transformed: a.transform != b.transform
            || a.translate != b.translate
            || a.rotate != b.rotate
            || a.scale != b.scale,
        old_style: Arc::clone(old),
        new_style: Arc::clone(new),
    });
    Some(())
}

impl Restyle {
    /// A full cascade, which computed every element of `styles`.
    fn full(styles: &Styles) -> Self {
        Restyle {
            full: true,
            changed: Vec::new(),
            composited: Vec::new(),
            computed: styles.entries.iter().flatten().count().saturating_sub(1),
        }
    }
}

/// The built-in user-agent sheet, prepared once per process: the
/// sheet, its rules, and what their selectors depend on.
struct UserAgent {
    sheet: css::Stylesheet,
    rules: RuleSet,
    features: SelectorFeatures,
}

fn ua() -> &'static UserAgent {
    static UA: OnceLock<UserAgent> = OnceLock::new();
    UA.get_or_init(|| {
        let sheet = css::parse_stylesheet(UA_STYLESHEET_SRC)
            .expect("the built-in UA stylesheet (assets/ua.css) is valid CSS");
        let mut features = SelectorFeatures::default();
        let rules = RuleSet::user_agent(std::slice::from_ref(&sheet), &mut features);
        UserAgent {
            sheet,
            rules,
            features,
        }
    })
}

/// Whether an element's children, styled under `old`, its computed
/// style before a change, can be styled otherwise under `new` (G254):
/// through what they inherit of its style and of its after-change style
/// (which their own after-change styles are made from), its display (a
/// flex or a grid container's items are blockified), or whether it is
/// rendered. What a child that inherits a property no child otherwise
/// inherits reads of it the caller asks apart.
fn reaches_children(old: &Computed, new: &Computed) -> bool {
    let inherited = |style: &ComputedStyle| ComputedStyle::inherited_from(style);
    let after = |computed: &Computed| computed.after_change.as_deref().map(inherited);
    old.display_none != new.display_none
        || old.unrendered != new.unrendered
        || old.style.display != new.style.display
        || old.style.contents_in_items != new.style.contents_in_items
        || inherited(&old.style) != inherited(&new.style)
        || after(old) != after(new)
}

/// The most base styles a cascade keeps for the elements after made of
/// the same (M35.2): a few megabytes; past it they are forgotten and
/// computed again.
pub const MAX_KEPT_STYLES: usize = 4096;

/// How many distinct parent styles a cascade remembers, to number the
/// parents of equal styles alike, so that cousins share what they make.
const RECENT_PARENTS: usize = 8;

/// The longhands an animation of which may be set on the style made
/// without it (M35.2): those nothing else in a style is computed from,
/// what the compositor draws.
const COMPOSITED_LONGHANDS: [Longhand; 5] = [
    Longhand::Opacity,
    Longhand::Transform,
    Longhand::Translate,
    Longhand::Rotate,
    Longhand::Scale,
];

#[cfg(test)]
thread_local! {
    /// Whether the cascades made on this thread keep no style for the
    /// elements after and set no animation on a style (M35.2): the
    /// tests' reference, what is kept compared with.
    pub(crate) static PLAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How many base styles the cascades made on this thread computed
    /// rather than took from those kept.
    pub(crate) static AFRESH: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many elements took the declarations they matched last, for
    /// the tests (2c, 2026-11-26).
    pub(crate) static MATCHES_KEPT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many animated styles were made by setting their animations'
    /// values on the style made without them.
    pub(crate) static SET_ON: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Whether this cascade keeps nothing between elements: the tests'
/// reference alone.
fn plain() -> bool {
    #[cfg(test)]
    {
        PLAIN.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        false
    }
}

/// What an element's base style is made of (M35.2): the number of its
/// parent's style among the distinct ones met, whether it is the root,
/// its `dir`, the `rem` it resolves against, and each matched
/// declaration by address, with its tier, layer, specificity, scope
/// proximity and order.
#[derive(PartialEq, Eq, Hash)]
struct StyleKey {
    /// Whether the element makes no box with `display: contents` (D77).
    unboxes: bool,
    /// Whether the element is relevant to the user, which a
    /// `content-visibility: auto` reads (gap batch H).
    relevant: bool,
    parent: u32,
    root: bool,
    dir: Option<Box<str>>,
    lang: Option<Box<str>>,
    rem: u32,
    /// Each declaration's address, tier, layer, specificity with its
    /// context, scope proximity and order.
    declarations: Vec<(usize, u8, u32, [u32; 4], u32, u32)>,
}

/// The cascade's working state over one document: the matcher, with
/// its caches, and the rules in force.
struct Cascader<'a> {
    document: &'a Document,
    matcher: Matcher<'a>,
    ua: InForce<'a>,
    author: InForce<'a>,
    /// Each shadow tree's rules in force, by its root (D69).
    shadow: ShadowRules<'a>,
    /// The selectors an element is tried against, made again for each
    /// (M35.2): kept to spare an allocation an element.
    candidates: Vec<(u32, u32)>,
    /// The base styles made in this cascade, by what they are made of
    /// (M35.2), at most [`MAX_KEPT_STYLES`]: an element made of the same
    /// takes the one made, rather than computing it again. Off for the
    /// tests that compare.
    kept: HashMap<StyleKey, Arc<ComputedStyle>>,
    keeps: bool,
    /// Each parent's style's number, by node, and the last distinct
    /// parent styles with theirs.
    parent_numbers: HashMap<NodeId, u32>,
    recent_parents: VecDeque<(u32, ComputedStyle)>,
    /// Whether each declaration met, by address, reads an attribute.
    reads_attributes: HashMap<usize, bool>,
    /// Whether an animation of composited longhands alone is set on the
    /// style made without it rather than computing it again (M35.2). Off
    /// for the tests that compare.
    sets_composited: bool,
    context: &'a CascadeContext<'a>,
    /// The answers that left these rules in force, kept with the styles.
    media: Vec<bool>,
    /// Set when a viewport unit is met.
    viewport_used: Cell<bool>,
    /// Set when a unit a font's figures give is met.
    fonts_used: Cell<bool>,
    /// The root element's font, once it is computed.
    root_font: Option<Arc<FontProps>>,
    /// Set when the user's colour scheme chose an element's (D49).
    scheme_read: Cell<bool>,
    /// What the substitutions of this cascade share (M21.1).
    substitutions: Substitutions,
    /// The `@keyframes` rules in force by name, when the context runs
    /// animations (M22.2).
    keyframes: HashMap<&'a str, KeyframesInForce<'a>>,
    /// The shadow trees' `@keyframes` rules in force by name, by their
    /// roots (D69).
    shadow_keyframes: HashMap<NodeId, HashMap<&'a str, KeyframesInForce<'a>>>,
    /// The document's `color-scheme` meta element's value (gap batch E,
    /// D49), what `normal` is.
    page_scheme: Option<Arc<String>>,
    /// The size containers' content boxes the queries read (D72).
    container_sizes: ContainerSizes,
    /// The containers the queries and the container units asked about.
    queried: RefCell<Queried>,
    /// Set when an element's style meets a container unit.
    containers_used: Cell<bool>,
    /// The author rules of an element's starting style (Transitions 2
    /// section 3.1), `@starting-style`'s among them, where there are any.
    starting: Option<InForce<'a>>,
    /// The matches kept, taken from the styles for a restyle and given
    /// back after it, and the number of the sheets matched against now.
    matched: MatchedKept,
    sheets: u64,
    /// The elements restyled for their animations alone, which take their
    /// matches kept; and those restyled for their animations at all, whose
    /// matches made now are kept. Off for the tests that compare.
    animation_only: HashSet<NodeId>,
    keep_matched: HashSet<NodeId>,
    /// How many elements took their matches kept, in this restyle.
    kept_count: u64,
}

impl<'a> Cascader<'a> {
    /// A cascader with `ua` and `author`, rules of the stylesheets
    /// numbered `sheets`.
    fn new(
        document: &'a Document,
        ua: InForce<'a>,
        author: InForce<'a>,
        context: &'a CascadeContext<'a>,
        media: Vec<bool>,
        sheets: u64,
    ) -> Self {
        Cascader {
            document,
            matcher: Matcher::with_language(document, context.language),
            ua,
            author,
            shadow: ShadowRules::default(),
            candidates: Vec::new(),
            kept: HashMap::new(),
            keeps: !plain(),
            parent_numbers: HashMap::new(),
            recent_parents: VecDeque::new(),
            reads_attributes: HashMap::new(),
            sets_composited: !plain(),
            context,
            page_scheme: page_scheme(document),
            media,
            viewport_used: Cell::new(false),
            fonts_used: Cell::new(false),
            root_font: None,
            scheme_read: Cell::new(false),
            substitutions: Substitutions::new(sheets),
            keyframes: HashMap::new(),
            container_sizes: ContainerSizes::new(),
            queried: RefCell::new(Queried::new()),
            containers_used: Cell::new(false),
            shadow_keyframes: HashMap::new(),
            starting: None,
            matched: MatchedKept::default(),
            sheets,
            animation_only: HashSet::new(),
            keep_matched: HashSet::new(),
            kept_count: 0,
        }
    }

    /// The declarations `element` matches, its container queries asked
    /// of the containers `styles` hold (D72).
    fn match_element(
        &mut self,
        element: NodeId,
        styles: &Styles,
        viewport: (f32, f32),
        rem: f32,
    ) -> Matched<'a> {
        let containers = Containers {
            document: self.document,
            styles,
            sizes: &self.container_sizes,
            queried: &self.queried,
            substitutions: &self.substitutions,
            viewport,
            rem,
            fonts: self.context.fonts,
            own: None,
        };
        declarations_for(
            self.document,
            (&mut self.matcher, &mut self.candidates),
            element,
            (&self.ua, &self.author, &self.shadow),
            (self.context.inline_styles, self.context.top_layer),
            self.context.frame_margins,
            Some(&containers),
        )
    }

    /// The computed style of `element`, a child of `parent`, with `rem`
    /// the root element's font size, and `before` what is known of its
    /// style before this change. Its animations, and its
    /// pseudo-elements', are matched to what their styles ask for
    /// (M22.2), and their transitions started, replaced and cancelled as
    /// the change asks (M22.1).
    /// `styles` holds the styles of its ancestors, which its container
    /// queries and units read (D72).
    #[allow(clippy::too_many_arguments)]
    fn style_of(
        &mut self,
        element: NodeId,
        parent: Parent<'_>,
        rem: f32,
        before: Before<'_>,
        old: Option<&Computed>,
        styles: &Styles,
    ) -> Computed {
        dom::hook!("style::style_of");
        let viewport = (self.context.viewport_width, self.context.viewport_height);
        // Nor kept nor taken for one the top layer holds or is letting go,
        // whose `overlay` it declares without a change of the document.
        let keepable = !self.document.in_top_layer(element)
            && self
                .context
                .top_layer
                .is_none_or(|layer| layer.overlay(element).is_none());
        let kept_match = (keepable && self.animation_only.contains(&element))
            .then(|| self.matched.0.get(&element))
            .flatten()
            .filter(|(sheets, _)| *sheets == self.sheets)
            .map(|(_, matched)| Arc::clone(matched));
        if kept_match.is_some() {
            self.kept_count += 1;
            #[cfg(test)]
            MATCHES_KEPT.with(|kept| kept.set(kept.get() + 1));
        }
        let made;
        let matched: &Matched<'a> = match &kept_match {
            Some(kept) => kept,
            None => {
                made = self.match_element(element, styles, viewport, rem);
                if keepable
                    && self.keep_matched.contains(&element)
                    && let Some(owned) = made.owned()
                {
                    self.matched
                        .0
                        .insert(element, (self.sheets, Arc::new(owned)));
                } else {
                    self.matched.0.remove(&element);
                }
                &made
            }
        };
        let key = self.style_key(element, matched, parent.style, rem);
        let containers = Containers {
            document: self.document,
            styles,
            sizes: &self.container_sizes,
            queried: &self.queried,
            substitutions: &self.substitutions,
            viewport,
            rem,
            fonts: self.context.fonts,
            own: None,
        };
        let resolution = Resolution {
            rem,
            root: self.document.document_element() == Some(element),
            page_scheme: self.page_scheme.as_deref().map(String::as_str),
            context: self.context,
            viewport_used: &self.viewport_used,
            fonts_used: Some(&self.fonts_used),
            root_font: self
                .root_font
                .as_deref()
                .filter(|_| self.document.document_element() != Some(element)),
            root_size: rem,
            scheme_read: Some(&self.scheme_read),
            attributes: self.document.attrs(element).unwrap_or_default(),
            substitutions: &self.substitutions,
            containers: Some(&containers),
            units_from: self.document.flat_parent_element(element),
            containers_used: &self.containers_used,
        };
        // A pseudo-element's query containers are its originating
        // element's inclusive ancestors.
        let pseudo_resolution = Resolution {
            units_from: Some(element),
            ..resolution
        };
        self.containers_used.set(false);
        let kept = key.as_ref().and_then(|key| self.kept.get(key)).cloned();
        let (base, shared) = match kept {
            Some(kept) => ((*kept).clone(), Some(kept)),
            None => {
                #[cfg(test)]
                AFRESH.with(|afresh| afresh.set(afresh.get() + 1));
                let base = element_style(
                    self.document,
                    element,
                    matched,
                    parent.style,
                    &resolution,
                    None,
                    None,
                );
                // A style of container units is the element's own (D72).
                let shared = key.filter(|_| !self.containers_used.get()).map(|key| {
                    if self.kept.len() >= MAX_KEPT_STYLES {
                        self.kept.clear();
                    }
                    let shared = Arc::new(base.clone());
                    self.kept.insert(key, shared.clone());
                    shared
                });
                (base, shared)
            }
        };
        let important = matched
            .of(Target::Element)
            .iter()
            .any(|applied| applied.tier >= tier(TierBase::AuthorSheet, true));
        let sets_composited = self.sets_composited;
        let base_display = base.display;
        let display_none = parent.display_none || base_display == Display::None;
        // An element newly rendered has no before-change style: its
        // starting style stands for one (Transitions 2 section 3.1), its
        // `@starting-style` rules matched with the others, so that its
        // first style transitions from them.
        // One no style held before, which a cascade knows nothing of, is
        // newly rendered too.
        let starting_style;
        let newly = match before {
            Before::Known(None) => true,
            Before::Unknown => old.is_none(),
            Before::Known(Some(_)) => false,
        };
        let before = match (&before, &self.starting) {
            (_, Some(starting)) if newly && !display_none && transitions_run(&base) => {
                let containers = Containers {
                    document: self.document,
                    styles,
                    sizes: &self.container_sizes,
                    queried: &self.queried,
                    substitutions: &self.substitutions,
                    viewport,
                    rem,
                    fonts: self.context.fonts,
                    own: None,
                };
                let matched = declarations_for(
                    self.document,
                    (&mut self.matcher, &mut self.candidates),
                    element,
                    (&self.ua, starting, &self.shadow),
                    (self.context.inline_styles, self.context.top_layer),
                    self.context.frame_margins,
                    Some(&containers),
                );
                starting_style = element_style(
                    self.document,
                    element,
                    &matched,
                    parent.style,
                    &resolution,
                    None,
                    None,
                );
                // A starting style that renders nothing is none.
                if starting_style.display == Display::None {
                    Before::Known(None)
                } else {
                    Before::Known(Some(&starting_style))
                }
            }
            _ => before,
        };
        let animating = self.sample((element, None), &base, Some(!display_none));
        let (mut style, after_change) = changed_style(
            self.context.animations,
            (element, None),
            base,
            animating.as_ref(),
            parent,
            before,
            |style| !parent.unrendered && style.display != Display::None,
            |parent, animated, transitioned| {
                element_style(
                    self.document,
                    element,
                    matched,
                    parent,
                    &resolution,
                    animated,
                    transitioned,
                )
            },
            // An animation of composited longhands alone, none of them
            // declared important, is the base style with its values set
            // (M35.2): what `compute_style` makes, the animations applied
            // after every normal declaration, nothing computed from them.
            // A revert keyword in a keyframe reads the user agent's
            // declarations, which only `compute_style` keeps (D73).
            |base, animated| {
                if !sets_composited
                    || important
                    || !animated.sets_only(&COMPOSITED_LONGHANDS)
                    || animated.reverts()
                {
                    return None;
                }
                let mut style = base.clone();
                let font = style.font.clone();
                let bases = LengthBases {
                    em: style.font_size_px,
                    font: font.as_deref().unwrap_or(crate::computed::initial_font()),
                    line: (
                        font.as_deref().unwrap_or(crate::computed::initial_font()),
                        style.font_size_px,
                    ),
                    resolution: &resolution,
                    color: style.color,
                    dark: style.dark,
                };
                animated.apply(
                    &mut style,
                    parent.style,
                    Target::Element,
                    &bases,
                    &mut [false; 4],
                    None,
                );
                #[cfg(test)]
                SET_ON.with(|set| set.set(set.get() + 1));
                Some(style)
            },
        );
        // Shown by a transition of `display` alone, it is inert (Display 4
        // §2.9): hit testing passes over it.
        if base_display == Display::None && style.display != Display::None {
            style.inert = true;
        }
        let unrendered = parent.unrendered || style.display == Display::None;
        let element_parent = Parent {
            style: &style,
            after_change: after_change.as_deref(),
            display_none,
            unrendered,
        };
        // Their container units read the element as their first query
        // container, with its style, which `styles` do not have yet in a
        // fresh cascade (2026-12-06: the crosscheck found `10cqw` of a
        // `::before` measured against the container above).
        let pseudo_containers = Containers {
            own: Some((element, &style)),
            ..containers
        };
        let pseudo_resolution = Resolution {
            containers: Some(&pseudo_containers),
            ..pseudo_resolution
        };
        // Each pseudo-element some rule styles, from the element's style,
        // a list item's marker whether one does or not, as it is drawn
        // either way; with the animations and transitions of those that
        // run them, and those of the others cancelled.
        let pseudo = |target: Target| {
            let applied = matched.of_pseudo(target, element, &style, Some(&containers));
            let applied = &*applied;
            let styled = match target {
                Target::Marker => style.display.is_list_item(),
                // A `::backdrop` is an element's in the top layer alone
                // (CSS Position 4 section 4.1), which makes its box; one a
                // page styles is computed out of it too, for
                // `getComputedStyle`, as the reference browser computes it.
                Target::Backdrop => {
                    (!unrendered && self.document.in_top_layer(element))
                        || applied
                            .iter()
                            .any(|a| a.tier != tier(TierBase::UserAgent, false))
                }
                // A `::before` or an `::after` has a box only by its
                // `content`, which is not inherited and is `normal`, none
                // on these, where nothing sets it; or by the `all`
                // shorthand or an animation's keyframes, which can set it.
                // Else it is computed on demand alone
                // (`Recascade::pseudo_element`, `getComputedStyle`):
                // 2026-12-05, a universal `*::before, *::after` reset made
                // every element cascade three styles where one was drawn.
                Target::Before | Target::After => applied.iter().any(|a| {
                    matches!(
                        a.decl.name.as_str(),
                        "content" | "all" | "animation" | "animation-name"
                    )
                }),
                _ => !applied.is_empty(),
            };
            let pseudo = target.animated();
            #[cfg(any(debug_assertions, fuzzing, feature = "crosscheck"))]
            if !styled
                && let Some(skipped) = target.before_or_after()
                && !applied.is_empty()
            {
                let eager = compute_style(applied, &style, target, &pseudo_resolution, None, None);
                crosscheck::skipped(self.document, element, skipped, &style, eager, unrendered);
            }
            if !styled {
                if let Some(pseudo) = pseudo {
                    self.sample((element, Some(pseudo)), &style, Some(false));
                    if let Some(cell) = self.context.animations {
                        cell.borrow_mut()
                            .cancel_transitions((element, Some(pseudo)));
                    }
                }
                return None;
            }
            let mut base = compute_style(applied, &style, target, &pseudo_resolution, None, None);
            if target == Target::Backdrop {
                top_layer::adjust_backdrop(&mut base);
            }
            let Some(pseudo) = pseudo else {
                return Some(base);
            };
            // A `::before` or an `::after` is rendered when it has a box.
            let has_box = |style: &ComputedStyle| {
                !unrendered
                    && style.display != Display::None
                    && !(target.takes_content() && style.content == Content::None)
            };
            let animating = self.sample(
                (element, Some(pseudo)),
                &base,
                Some(!display_none && has_box(&base)),
            );
            let before = match before {
                Before::Unknown => Before::Unknown,
                Before::Known(_) => Before::Known(
                    old.filter(|old| !old.unrendered)
                        .and_then(|old| old.pseudo.as_deref())
                        .and_then(|old| old.get(pseudo)),
                ),
            };
            let (style, _) = changed_style(
                self.context.animations,
                (element, Some(pseudo)),
                base,
                animating.as_ref(),
                element_parent,
                before,
                has_box,
                |parent, animated, transitioned| {
                    compute_style(
                        applied,
                        parent,
                        target,
                        &pseudo_resolution,
                        animated,
                        transitioned,
                    )
                },
                |_, _| None,
            );
            Some(style)
        };
        // A `details` element's `::details-content`, which the user
        // agent's sheet styles, and the `::before` and `::after` of it some
        // rule styles, from its style (CSS Pseudo-Elements 4 section 5.1).
        let details = |target: Target, parent: &ComputedStyle| {
            let applied = matched.of_pseudo(target, element, &style, Some(&containers));
            compute_style(&applied, parent, target, &pseudo_resolution, None, None)
        };
        // A closed one's skips its contents by `content-visibility:
        // hidden` (CSS Containment 2 section 4.1; gap batch H).
        let content = (self.document.tag(element) == Some("details")).then(|| {
            let mut content = details(Target::DetailsContent, &style);
            let skips = content.would_skip_contents(false);
            content.set_skips_contents(skips);
            content
        });
        let nested = |target: Target| {
            let content = content.as_ref()?;
            (!matched.of(target).is_empty()).then(|| details(target, content))
        };
        let details_content_before = nested(Target::DetailsContentBefore).map(Arc::new);
        let details_content_after = nested(Target::DetailsContentAfter).map(Arc::new);
        let pseudo = PseudoStyles {
            before: pseudo(Target::Before).map(Arc::new),
            after: pseudo(Target::After).map(Arc::new),
            first_letter: pseudo(Target::FirstLetter).map(Arc::new),
            first_line: pseudo(Target::FirstLine).map(Arc::new),
            marker: pseudo(Target::Marker).map(Arc::new),
            backdrop: pseudo(Target::Backdrop).map(Arc::new),
            details_content: content.map(Arc::new),
            details_content_before,
            details_content_after,
        };
        let pseudo = (pseudo != PseudoStyles::default()).then(|| Box::new(pseudo));
        // The kept base style itself when nothing changed it, so that the
        // elements made of the same share one (M35.9).
        let style = match shared {
            Some(shared) if *shared == style => shared,
            _ => Arc::new(style),
        };
        let reads_parent = matched
            .of(Target::Element)
            .iter()
            .any(|applied| crate::invalidation::inherits_explicitly(&applied.decl));
        Computed {
            style,
            pseudo,
            display_none,
            unrendered,
            after_change,
            reads_parent,
        }
    }

    /// What `element`'s base style is made of, if it may be kept for the
    /// elements after (M35.2): not when one of its declarations is its
    /// own (an inline style's, a presentational hint's) or reads an
    /// attribute (`attr()`), which another element's may not be.
    fn style_key(
        &mut self,
        element: NodeId,
        matched: &Matched<'_>,
        parent: &ComputedStyle,
        rem: f32,
    ) -> Option<StyleKey> {
        dom::hook!("style::style_key");
        if !self.keeps {
            return None;
        }
        // A MathML element's style is its name's and its place's as well
        // (D77): none is made of its declarations alone.
        if self.document.namespace(element) == Some(&dom::Namespace::MathMl) {
            return None;
        }
        // Nor is the style of an element in the top layer, of one with an
        // `inert` attribute or of the root while a modal dialog blocks the
        // document: their place makes it (gap batch H).
        if self.document.in_top_layer(element)
            || self.document.attr(element, "inert").is_some()
            || (self.document.document_element() == Some(element)
                && self.document.topmost_modal().is_some())
        {
            return None;
        }
        let mut declarations = Vec::new();
        for applied in matched.of(Target::Element) {
            let identity = applied.identity()?;
            let reads = *self
                .reads_attributes
                .entry(identity)
                .or_insert_with(|| custom::reads_attributes(&applied.decl.value));
            if reads {
                return None;
            }
            let Specificity(a, b, c) = applied.specificity;
            declarations.push((
                identity,
                applied.tier,
                applied.layer,
                [a, b, c, applied.context],
                applied.proximity,
                applied.order,
            ));
        }
        let parent_node = self.document.flat_parent(element)?;
        let parent = self.parent_number(parent_node, parent);
        Some(StyleKey {
            parent,
            root: self.document.document_element() == Some(element),
            unboxes: unboxes_to_nothing(self.document, element),
            relevant: relevant(self.document, element),
            dir: self.document.attr(element, "dir").map(Box::from),
            lang: self.document.attr(element, "lang").map(Box::from),
            rem: rem.to_bits(),
            declarations,
        })
    }

    /// The number of `node`'s style, `style`, among the distinct parent
    /// styles this cascade met: that of an equal one among the last
    /// [`RECENT_PARENTS`], else a new one.
    fn parent_number(&mut self, node: NodeId, style: &ComputedStyle) -> u32 {
        if let Some(&number) = self.parent_numbers.get(&node) {
            return number;
        }
        let number = match self.recent_parents.iter().find(|(_, seen)| seen == style) {
            Some(&(number, _)) => number,
            None => {
                let number = self.parent_numbers.len() as u32;
                if self.recent_parents.len() == RECENT_PARENTS {
                    self.recent_parents.pop_front();
                }
                self.recent_parents.push_back((number, style.clone()));
                number
            }
        };
        self.parent_numbers.insert(node, number);
        number
    }

    /// The `@keyframes` rule in force named `name` for an animation whose
    /// `animation-name` the tree of `tree` gave, `None` the document's:
    /// that tree's, else the tree of its host's, and so out to the
    /// document's (CSS Scoping 1 section 3.5, D69).
    fn keyframes_named(&self, tree: Option<NodeId>, name: &str) -> Option<KeyframesInForce<'a>> {
        dom::hook!("style::keyframes_named");
        let mut at = tree;
        let mut steps = 0;
        while let Some(root) = at.filter(|_| steps < dom::MAX_DEPTH) {
            if let Some(&found) = self.shadow_keyframes.get(&root).and_then(|k| k.get(name)) {
                return Some(found);
            }
            at = self
                .document
                .shadow_host(root)
                .map(|host| self.document.root_of(host))
                .filter(|&outer| self.document.is_shadow_root(outer));
            steps += 1;
        }
        self.keyframes.get(name).copied()
    }

    /// What `target`'s animations give at the timeline's time, its style
    /// without them being `base`: those in effect to sample, what those
    /// current or in effect animate, and the longhands they animate now
    /// and did in the target's last style. When `update` says whether the
    /// target is rendered, its animations are first matched to what
    /// `base` asks for, none when it is not (Animations 1 §2), and what
    /// they animate now recorded. `None` when it has none and had none,
    /// as nearly every target, which costs a test.
    fn sample(
        &self,
        target: crate::animation::Target,
        base: &ComputedStyle,
        update: Option<bool>,
    ) -> Option<Animating<'a>> {
        dom::hook!("style::sample");
        let cell = self.context.animations?;
        let mut before = Vec::new();
        if let Some(rendered) = update {
            let any = !self.keyframes.is_empty() || !self.shadow_keyframes.is_empty();
            let wanted = match (rendered, base.motion.as_deref()) {
                (true, Some(motion)) if any => wanted(motion, |name| {
                    self.keyframes_named(motion.animation_names_tree, name)
                }),
                _ => Vec::new(),
            };
            let mut animations = cell.borrow_mut();
            if wanted.is_empty()
                && !animations.animates(target)
                && animations.animated_longhands(target).is_empty()
            {
                return None;
            }
            before = animations.animated_longhands(target).to_vec();
            animations.update(target, &wanted);
        }
        let names_tree = base.motion.as_deref().and_then(|m| m.animation_names_tree);
        let mut animations = cell.borrow_mut();
        let mut samples = Vec::new();
        let mut acts = WillChange::AUTO;
        let mut now = Vec::new();
        for sample in animations.samples(target) {
            let keyframes = match sample.frames {
                SampleFrames::Css(name) => match self.keyframes_named(names_tree, &name) {
                    Some(keyframes) => animated::Frames::Sheet(keyframes),
                    None => continue,
                },
                SampleFrames::Script(keyframes) => animated::Frames::Script(keyframes),
            };
            let progress = sample.progress;
            let longhands = &keyframes.keyframes().longhands;
            if sample.current || progress.progress.is_some() {
                for longhand in longhands {
                    if let Some(feature) = WillChange::feature(longhand.name()) {
                        acts = acts.with(feature);
                    }
                }
            }
            if let Some(p) = progress.progress {
                now.extend_from_slice(longhands);
                samples.push(animated::Sampled {
                    keyframes,
                    composite: sample.composite,
                    progress: p,
                    before: progress.before,
                    easing: sample.easing,
                });
            }
        }
        now.sort_unstable();
        now.dedup();
        if update.is_some() {
            animations.set_animated_longhands(target, now.clone());
        }
        if samples.is_empty() && acts.is_auto() && before.is_empty() && now.is_empty() {
            return None;
        }
        let animated = (!samples.is_empty()).then_some(Animated { samples });
        Some(Animating {
            animated,
            acts,
            now,
            before,
        })
    }

    /// Every element's style, cascaded afresh; when `old` holds the
    /// styles the new ones replace, a change of style of every element
    /// from those (M22.1).
    fn cascade(&mut self, old: Option<&Styles>) -> Styles {
        let document = self.document;
        self.viewport_used.set(false);
        self.scheme_read.set(false);
        // The containers' sizes as the last layout laid them out (D72).
        if let Some(old) = old {
            self.container_sizes = old.container_sizes.clone();
        }
        self.queried.borrow_mut().clear();
        let mut styles = Styles {
            rem: ComputedStyle::default().font_size_px,
            media: self.media.clone(),
            scripting: self.context.media.scripting,
            page_scheme: self.page_scheme.clone(),
            ..Styles::default()
        };
        styles.set(document.root(), Computed::default());
        // `rem` is the root element's font size: known once the root (the
        // first element under the document) is styled, and the initial
        // value for the root itself.
        let mut root_font_size: Option<f32> = None;
        // Preorder with an explicit stack: an element's children are styled
        // together, from its own finished style, before any grandchild is
        // reached, and no depth of tree costs stack.
        let mut pending = vec![document.root()];
        while let Some(node) = pending.pop() {
            // What the children need of their parent, its pseudo-elements'
            // styles aside.
            let parent = styles
                .computed(node)
                .map(|p| Computed {
                    style: p.style.clone(),
                    pseudo: None,
                    display_none: p.display_none,
                    unrendered: p.unrendered,
                    after_change: p.after_change.clone(),
                    reads_parent: p.reads_parent,
                })
                .unwrap_or_default();
            // The flat tree's children (D68): a host's shadow tree's, a
            // slot's assigned elements, in their places.
            let children: Vec<NodeId> = document
                .flat_children(node)
                .filter(|&child| document.is_element(child))
                .collect();
            for &child in &children {
                let rem = root_font_size.unwrap_or(ComputedStyle::default().font_size_px);
                let replaced = old.and_then(|old| old.computed(child));
                // An element the styles replaced do not hold is one they
                // did not see, not one not rendered: what came before it
                // is unknown (D75), as a script's flush may have seen it.
                let before = match replaced {
                    Some(old) => Before::Known((!old.unrendered).then_some(&*old.style)),
                    None => Before::Unknown,
                };
                let computed =
                    self.style_of(child, Parent::of(&parent), rem, before, replaced, &styles);
                if root_font_size.is_none() {
                    root_font_size = Some(computed.style.font_size_px);
                    styles.rem = computed.style.font_size_px;
                    self.root_font = computed.style.font.clone();
                    styles.root_font = self.root_font.clone();
                }
                styles.set(child, computed);
            }
            pending.extend(children.into_iter().rev());
        }
        styles.uses_viewport_units = self.viewport_used.get();
        styles.uses_font_units = self.fonts_used.get();
        styles.container_sizes = self.container_sizes.clone();
        styles.queried = self.queried.take();
        styles.preferred_dark = self
            .scheme_read
            .get()
            .then_some(self.context.media.preferences.color_scheme == ColorScheme::Dark);
        // The animations and transitions of elements the cascade did not
        // reach are those of elements out of the document: cancelled.
        if let Some(animations) = self.context.animations {
            animations
                .borrow_mut()
                .retain(|node| styles.get(node).is_some());
        }
        styles
    }
}

/// The style of `target` after a change (M22.1, M22.2), from `base`,
/// its style without animations and transitions inheriting from
/// `parent`'s style, and `animating`, what its animations give: the
/// style with its animations' values, `compute` making it from the
/// parent's style the target inherits from, the animations and the
/// transitions; its after-change style, which inherits from the
/// parent's after-change style; its transitions started, replaced
/// and cancelled by Transitions 1 §3 when `before` is known; and the
/// style with the values of those running, but for a property an
/// animation animates. A target that `rendered` says is not rendered
/// by that style loses its transitions. The style, and its
/// after-change style when that differs.
#[allow(clippy::too_many_arguments)]
fn changed_style(
    animations: Option<&RefCell<Animations>>,
    target: crate::animation::Target,
    base: ComputedStyle,
    animating: Option<&Animating<'_>>,
    parent: Parent<'_>,
    before: Before<'_>,
    rendered: impl Fn(&ComputedStyle) -> bool,
    compute: impl Fn(&ComputedStyle, Option<&Animated<'_>>, Option<&[Transitioning]>) -> ComputedStyle,
    onto: impl Fn(&ComputedStyle, &Animated<'_>) -> Option<ComputedStyle>,
) -> (ComputedStyle, Option<Arc<ComputedStyle>>) {
    dom::hook!("style::changed_style");
    let acts = animating.map_or(WillChange::AUTO, |a| a.acts);
    let animated = animating.and_then(|a| a.animated.as_ref());
    let finish = |mut style: ComputedStyle| {
        if !acts.is_auto() {
            style.effects_mut().animated = acts;
        }
        style
    };
    let style = match animated {
        Some(animated) => finish(
            onto(&base, animated).unwrap_or_else(|| compute(parent.style, Some(animated), None)),
        ),
        None => finish(base),
    };
    let Some(cell) = animations else {
        return (style, None);
    };
    let after = parent
        .after_change
        .map(|parent| finish(compute(parent, animated, None)));
    if let Before::Known(before) = before {
        let skip = |longhand: Longhand| {
            animating.is_some_and(|a| a.now.contains(&longhand) || a.before.contains(&longhand))
        };
        cell.borrow_mut().update_transitions(
            target,
            before,
            after.as_ref().unwrap_or(&style),
            &skip,
        );
    }
    let transitioned: Vec<Transitioning> = {
        let animations = cell.borrow();
        if animations.transitions_of(target) {
            animations
                .transitioning(target)
                .into_iter()
                .filter(|t| match t.property {
                    Property::Longhand(longhand) => {
                        !animating.is_some_and(|a| a.now.contains(&longhand))
                    }
                    Property::Custom(_) => true,
                })
                .collect()
        } else {
            Vec::new()
        }
    };
    // A transition acts as `will-change` naming its property while it
    // runs (Web Animations 1 section 5.6, D76, G33), as an animation
    // does: a transform from `none` or an opacity from 1 makes the box
    // what it will be from the transition's start, and is composited.
    let transitions_act = transitioned
        .iter()
        .filter_map(|t| match &t.property {
            Property::Longhand(longhand) => WillChange::feature(longhand.name()),
            Property::Custom(_) => None,
        })
        .fold(WillChange::AUTO, WillChange::with);
    let mut transitioned_style = (!transitioned.is_empty()).then(|| {
        let mut style = finish(compute(parent.style, animated, Some(&transitioned)));
        if !transitions_act.is_auto() {
            let acting = style.effects().animated.with(transitions_act);
            style.effects_mut().animated = acting;
        }
        style
    });
    if !rendered(transitioned_style.as_ref().unwrap_or(&style)) {
        cell.borrow_mut().cancel_transitions(target);
        transitioned_style = None;
    }
    match transitioned_style {
        Some(shown) => (shown, Some(Arc::new(after.unwrap_or(style)))),
        None => {
            let after = after.filter(|after| *after != style).map(Arc::new);
            (style, after)
        }
    }
}

/// Whether `style` asks for a transition that runs: one of a combined
/// duration above zero (Transitions 1 section 3).
fn transitions_run(style: &ComputedStyle) -> bool {
    dom::hook!("style::transitions_run");
    style
        .motion()
        .transitions()
        .any(|t| t.duration.max(0.0) + t.delay > 0.0)
}

/// What one document's relative units resolve against, beyond the
/// element's own font size.
#[derive(Clone, Copy)]
struct Resolution<'a> {
    /// The root element's font size, for `rem`.
    rem: f32,
    /// Whether the style is the root element's (gap batch E).
    root: bool,
    /// The document's `color-scheme` meta element's value (D49).
    page_scheme: Option<&'a str>,
    context: &'a CascadeContext<'a>,
    /// Set when a viewport unit is met.
    viewport_used: &'a Cell<bool>,
    /// Set when a unit a font's figures give is met.
    fonts_used: Option<&'a Cell<bool>>,
    /// The root element's font, which the root units measure; `None`
    /// for the initial one, as on the root itself.
    root_font: Option<&'a FontProps>,
    /// The size the root units measure `root_font` at: the root's font
    /// size, `rem` but in the root's `line-height`.
    root_size: f32,
    /// Set when the user's colour scheme chooses the element's (D49).
    scheme_read: Option<&'a Cell<bool>>,
    /// The attributes of the element, or the originating element of the
    /// pseudo-element, the style is for: what `attr()` reads.
    attributes: &'a [(String, String)],
    /// What the substitutions of the cascade share (M21.1).
    substitutions: &'a Substitutions,
    /// What the container units read (D72), `None` where nothing is
    /// known of the document, and the element whose inclusive ancestors
    /// are the query containers: the element's parent, a pseudo-element's
    /// originating element.
    containers: Option<&'a Containers<'a>>,
    units_from: Option<NodeId>,
    /// Set when a container unit is met: the style is the element's own,
    /// not one another element of the same declarations may take.
    containers_used: &'a Cell<bool>,
}

impl Resolution<'_> {
    /// The width and height the container units measure (D72): the
    /// query containers' content boxes, the viewport's where there is
    /// none, which a resize computes again.
    fn container_units(&self) -> (f32, f32) {
        self.containers_used.set(true);
        self.viewport_used.set(true);
        match self.containers {
            Some(containers) => containers.unit_sizes(self.units_from),
            None => (self.context.viewport_width, self.context.viewport_height),
        }
    }
}

/// The bases a length in one element's declarations resolves against:
/// `em` is the element's own font size, except for `font-size` itself,
/// where it is the parent's.
#[derive(Clone, Copy)]
struct LengthBases<'a> {
    em: f32,
    /// The font `ex`, `ch`, `cap` and `ic` measure, at `em`: the
    /// element's, the parent's in the font properties.
    font: &'a FontProps,
    /// The font and size whose `line-height` `lh` is: the element's,
    /// the parent's in the font properties and `line-height`.
    line: (&'a FontProps, f32),
    resolution: &'a Resolution<'a>,
    /// The element's computed `color`, which `currentcolor` is in the
    /// other properties (gap batch E).
    color: Color,
    /// Whether the element uses the dark scheme (D49).
    dark: bool,
}

impl<'a> LengthBases<'a> {
    /// The bases of the font properties, `parent`'s: the font-relative
    /// units measure the parent's font (Values 4 section 6.1.1).
    fn of_parent(parent: &'a ComputedStyle, resolution: &'a Resolution<'a>) -> Self {
        LengthBases {
            em: parent.font_size_px,
            font: parent.font(),
            line: (parent.font(), parent.font_size_px),
            resolution,
            color: parent.color,
            dark: parent.dark,
        }
    }

    /// What the element's colours resolve against.
    fn colors(&self) -> Colors<'_> {
        Colors {
            current: self.color,
            dark: self.dark,
            lengths: Some(self),
        }
    }
}

/// A style rule in force, ready to match: its parsed selectors, its
/// declarations, and its cascade layer's place in the order of normal
/// declarations and of important ones (M20). A rule whose prelude does
/// not parse is dropped before this, per css-syntax-3 (M4.10).
pub(crate) struct ParsedRule<'s> {
    /// Its place among the rule set's rules: what describes it (M36).
    pub(crate) rule: u32,
    pub(crate) list: &'s SelectorList,
    /// The innermost `@scope` rule around it, by its place among the
    /// set's.
    pub(crate) scope: Option<u32>,
    /// The innermost `@container` block around it, by its place among
    /// the set's (D72).
    pub(crate) container: Option<u32>,
    pub(crate) declarations: &'s [css::Declaration],
    pub(crate) layer: u32,
    pub(crate) important_layer: u32,
    /// Whether every selector's subject is in SVG's namespace (the user
    /// agent's SVG rules, M32): no other element is tried against it.
    pub(crate) svg_only: bool,
}

/// The declarations that apply to an element and to each of its
/// pseudo-elements, unsorted, by [`Target`].
#[derive(Default)]
struct Matched<'a> {
    targets: [Vec<Applied<'a>>; 10],
}

impl<'a> Matched<'a> {
    fn of(&self, target: Target) -> &[Applied<'a>] {
        &self.targets[target as usize]
    }

    /// The declarations of the pseudo-element `target` of `element`,
    /// whose style is `own`: those of an `@container` block kept where
    /// it holds, the pseudo-element's query containers being the element
    /// and its ancestors (CSS Conditional 5 section 7.1, D72).
    fn of_pseudo(
        &self,
        target: Target,
        element: NodeId,
        own: &ComputedStyle,
        containers: Option<&Containers<'_>>,
    ) -> Cow<'_, [Applied<'a>]> {
        dom::hook!("style::of_pseudo");
        let applied = self.of(target);
        if applied.iter().all(|a| a.container().is_none()) {
            return Cow::Borrowed(applied);
        }
        let containers = containers.map(|c| Containers {
            own: Some((element, own)),
            ..*c
        });
        let mut held: HashMap<(usize, u32), bool> = HashMap::new();
        Cow::Owned(
            applied
                .iter()
                .filter(|a| match a.container() {
                    None => true,
                    Some((blocks, block)) => *held
                        .entry((blocks.as_ptr() as usize, block))
                        .or_insert_with(|| {
                            containers.as_ref().is_some_and(|containers| {
                                container_holds(blocks, block, Some(element), containers)
                            })
                        }),
                })
                .cloned()
                .collect(),
        )
    }

    /// The element's own declarations.
    fn element(&mut self) -> &mut Vec<Applied<'a>> {
        &mut self.targets[Target::Element as usize]
    }
}

/// A declaration plus everything needed to sort it into cascade order.
#[derive(Clone)]
struct Applied<'a> {
    /// See [`tier`] — encodes origin *and* importance in one order.
    tier: u8,
    /// The place of the rule's cascade layer among those of its origin
    /// and importance (Cascade 5 §6.4); zero for an inline style, which
    /// its tier puts above every layer.
    layer: u32,
    specificity: Specificity,
    /// How many generations up from the element its rule's scoping root
    /// is, [`UNSCOPED`] for a rule in no `@scope` (Cascade 6 section
    /// 6.5): after specificity, the nearer root wins.
    proximity: u32,
    /// Strictly increasing in the order this declaration was examined
    /// (UA sheet, then each author sheet, in document order) — the
    /// final tiebreak once tier and specificity are equal.
    order: u32,
    /// The `order` of its rule's first declaration: what `revert-rule`
    /// rolls back past (D73).
    rule: u32,
    /// The encapsulation context it comes from (Cascade 5 section 6.1,
    /// CSS Scoping 1 section 3.3, D69): how many shadow trees deep the
    /// tree of its rule is, the element's own for one not a rule's.
    context: u32,
    /// A stylesheet's declaration, borrowed, or an inline style's, parsed
    /// for the element.
    decl: Decl<'a>,
    /// What few declarations have besides (G247): kept apart, shared by a
    /// rule's, so that the many without are small to push and to sort.
    extra: Option<Arc<Extra<'a>>>,
}

/// The declarations elements matched, kept owned, by element, with the
/// number of the sheets they were matched against ([`Styles`]).
#[derive(Clone, Default)]
struct MatchedKept(HashMap<NodeId, (u64, Arc<Matched<'static>>)>);

impl std::fmt::Debug for MatchedKept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MatchedKept({} elements)", self.0.len())
    }
}

impl Matched<'_> {
    /// These declarations, owned, to keep beyond the rules they were
    /// matched from; `None` when one of them is in an `@container` block,
    /// whose answer is the element's own style's to give.
    fn owned(&self) -> Option<Matched<'static>> {
        let mut out = Matched::default();
        for (to, from) in out.targets.iter_mut().zip(&self.targets) {
            for applied in from {
                let extra = match &applied.extra {
                    None => None,
                    Some(extra) if extra.container.is_some() => return None,
                    Some(extra) => Some(Arc::new(Extra {
                        tree: extra.tree,
                        originating: extra.originating,
                        container: None,
                    })),
                };
                to.push(Applied {
                    tier: applied.tier,
                    layer: applied.layer,
                    specificity: applied.specificity,
                    proximity: applied.proximity,
                    order: applied.order,
                    rule: applied.rule,
                    context: applied.context,
                    decl: Decl::Own(Arc::new((*applied.decl).clone())),
                    extra,
                });
            }
        }
        Some(out)
    }
}

/// A declaration an [`Applied`] holds: a stylesheet's, borrowed, or one
/// made for the element.
#[derive(Clone)]
enum Decl<'a> {
    Sheet(&'a css::Declaration),
    Own(Arc<css::Declaration>),
}

impl std::ops::Deref for Decl<'_> {
    type Target = css::Declaration;

    fn deref(&self) -> &css::Declaration {
        match self {
            Decl::Sheet(declaration) => declaration,
            Decl::Own(declaration) => declaration,
        }
    }
}

/// What an [`Applied`] has besides, when it has any of it.
struct Extra<'a> {
    /// The shadow root of its rule's tree, `None` for the document's:
    /// where a name it gives, as `animation-name` does, is looked up
    /// first (CSS Scoping 1 section 3.5).
    tree: Option<NodeId>,
    /// For a `::part()` rule's declaration, the host the element is a
    /// part of in the rule's tree: its originating element, whose
    /// attributes `attr()` reads (Values 5 section 7.7, as the reference
    /// browser has it).
    originating: Option<NodeId>,
    /// For a pseudo-element's declaration, the `@container` block of its
    /// sheet's blocks it is in, if any: whether it holds is known once
    /// the element's own style is, the element being the pseudo-element's
    /// first query container (D72).
    container: Option<(&'a [crate::rule_set::ContainerBlock], u32)>,
}

impl<'a> Extra<'a> {
    /// The extra of `tree`, `originating` and `container`, none when
    /// each is.
    fn of(
        tree: Option<NodeId>,
        originating: Option<NodeId>,
        container: Option<(&'a [crate::rule_set::ContainerBlock], u32)>,
    ) -> Option<Arc<Extra<'a>>> {
        (tree.is_some() || originating.is_some() || container.is_some()).then(|| {
            Arc::new(Extra {
                tree,
                originating,
                container,
            })
        })
    }
}

impl<'a> Applied<'a> {
    /// The shadow root of its rule's tree ([`Extra::tree`]).
    fn tree(&self) -> Option<NodeId> {
        self.extra.as_ref().and_then(|extra| extra.tree)
    }

    /// Its `::part()` rule's originating element ([`Extra::originating`]).
    fn originating(&self) -> Option<NodeId> {
        self.extra.as_ref().and_then(|extra| extra.originating)
    }

    /// Its `@container` block ([`Extra::container`]).
    fn container(&self) -> Option<(&'a [crate::rule_set::ContainerBlock], u32)> {
        self.extra.as_ref().and_then(|extra| extra.container)
    }

    /// The declaration's place in memory, when it is a stylesheet's,
    /// which every element it applies to shares and which stays put
    /// while the stylesheets live (M21.1); `None` for an inline style's.
    fn identity(&self) -> Option<usize> {
        match &self.decl {
            Decl::Sheet(declaration) => Some(std::ptr::from_ref(*declaration) as usize),
            Decl::Own(_) => None,
        }
    }
}

/// Where a declaration came from, before importance is folded in.
#[derive(Clone, Copy)]
enum TierBase {
    UserAgent,
    AuthorSheet,
    AuthorInline,
}

/// The cascade order (css-cascade-5 §6), collapsed to a single `u8` so
/// declarations can be sorted by `(tier, layer, specificity, order)` and
/// applied ascending — later always overwrites earlier, no special
/// cases at apply time. Lowest to highest precedence: UA normal, author
/// normal (inline beats any selector-matched normal rule, regardless of
/// specificity), author `!important` (inline again beats sheet rules),
/// UA `!important` (`assets/ua.css`'s hidden input and a form inside a
/// table's parts, which no author rule shows).
fn tier(base: TierBase, important: bool) -> u8 {
    match (base, important) {
        (TierBase::UserAgent, false) => 0,
        (TierBase::AuthorSheet, false) => 1,
        (TierBase::AuthorInline, false) => 2,
        (TierBase::AuthorSheet, true) => 3,
        (TierBase::AuthorInline, true) => 4,
        (TierBase::UserAgent, true) => 5,
    }
}

/// The rules the cascade matches an element against: the user agent's,
/// the document's, and each shadow tree's by its root (D69).
type RulesInForce<'r, 'a> = (&'r InForce<'a>, &'r InForce<'a>, &'r ShadowRules<'a>);

/// Each shadow tree's rules in force, by its root (D69), made when the
/// cascade first matches an element of the tree: a restyle of a few
/// elements outside them makes none. A page of 430 shadow trees made
/// each tree's at every cascader, twice a frame for a spinner of five
/// elements' styles (the site sweep's reddit, 60 ms a frame).
///
/// The trees of one set share its rules in force, made once: a set's are
/// the same for each of its trees, and were made for each, a thousand
/// times for a component of a thousand instances (the reddit hang,
/// 2026-11-26).
#[derive(Default)]
pub(crate) struct ShadowRules<'a> {
    /// Each tree's set, by its place in `sets`.
    trees: HashMap<NodeId, usize>,
    sets: Vec<(&'a Stylesheets, OnceCell<InForce<'a>>)>,
    media: Option<&'a Media>,
}

impl<'a> ShadowRules<'a> {
    /// The trees of `sets`, their rules to be made under `media`.
    fn new(sets: &'a HashMap<NodeId, Arc<Stylesheets>>, media: &'a Media) -> ShadowRules<'a> {
        let mut distinct: Vec<(&'a Stylesheets, OnceCell<InForce<'a>>)> = Vec::new();
        let mut places: HashMap<*const Stylesheets, usize> = HashMap::new();
        let trees = sets
            .iter()
            .map(|(&root, set)| {
                let place = *places.entry(Arc::as_ptr(set)).or_insert_with(|| {
                    distinct.push((&**set, OnceCell::new()));
                    distinct.len() - 1
                });
                (root, place)
            })
            .collect();
        ShadowRules {
            trees,
            sets: distinct,
            media: Some(media),
        }
    }

    /// The rules in force of the tree whose root is `root`, made now if
    /// its set's were not; `None` for a tree with no sheets.
    pub(crate) fn get(&self, root: &NodeId) -> Option<&InForce<'a>> {
        let (set, made) = self.sets.get(*self.trees.get(root)?)?;
        let media = self.media?;
        Some(made.get_or_init(|| {
            let answers = set.rules.answers(media);
            set.rules.in_force(&set.sheets, &answers)
        }))
    }
}

/// Sorts `applied` into cascade order and folds it into a fresh
/// `ComputedStyle` inherited from `parent`, for `target`, in three passes
/// (M21): the custom properties, which the other values substitute; then
/// `font-size`, which the other lengths' `em` is of; then the rest. The
/// values of the target's animations in effect, `animated`, apply in each
/// pass after the normal declarations and before the important ones, the
/// animations' origin, and those of its running transitions,
/// `transitioned`, after everything, the transitions' (Cascade 5 §6.1,
/// M22.1, M22.2).
fn compute_style(
    applied: &[Applied<'_>],
    parent: &ComputedStyle,
    target: Target,
    resolution: &Resolution<'_>,
    animated: Option<&Animated<'_>>,
    transitioned: Option<&[Transitioning]>,
) -> ComputedStyle {
    dom::hook!("style::compute_style");
    let transitioned = transitioned.unwrap_or_default();
    // `overlay` is the user agent's alone (CSS Position 4 section 3.2):
    // an author's declaration of it, important or not, is valid but
    // ignored, as the reference browser ignores it; an author only
    // transitions the value the user agent's sheet gives (D76).
    let mut sorted: Vec<&Applied<'_>> = applied
        .iter()
        .filter(|a| {
            a.decl.name != "overlay"
                || a.tier == tier(TierBase::UserAgent, false)
                || a.tier == tier(TierBase::UserAgent, true)
        })
        .collect();
    // Origin and importance, then the context (Cascade 5 section 6.1):
    // for normal declarations the outer tree's win, for important ones
    // the inner's; then whether the element's own, the layer, the
    // specificity, the scope proximity and the order.
    sorted.sort_by_key(|a| {
        let (rank, context) = match a.tier {
            0 => (0, 0),
            1 | 2 => (1, u32::MAX - a.context),
            3 | 4 => (2, a.context),
            _ => (3, 0),
        };
        (
            rank,
            context,
            a.tier,
            a.layer,
            a.specificity,
            Reverse(a.proximity),
            a.order,
        )
    });
    // Where the important declarations begin.
    let important = sorted.partition_point(|a| a.tier < tier(TierBase::AuthorSheet, true));
    // Where the revert keywords roll back to, which each pass keeps its
    // state at (D73).
    let rollbacks = Rollbacks::of(&sorted, important, animated.is_some_and(Animated::reverts));

    let mut style = ComputedStyle::inherited_from(parent);

    // The custom properties first (M21.1), on every target: the other
    // values substitute them. An element that declares none keeps its
    // parent's, which it inherited. Each is kept with its place, the
    // animations' at the important declarations' start, for the revert
    // keywords, which take away the declarations of their name from
    // where they roll back to.
    type Placed<'d> = ((usize, bool), custom::Declaration<'d>);
    fn custom_of<'d>(applied: &[&'d Applied<'_>], first: usize) -> Vec<Placed<'d>> {
        dom::hook!("style::custom_of");
        applied
            .iter()
            .enumerate()
            .filter(|(_, a)| custom::is_custom_property_name(&a.decl.name))
            .map(|(n, a)| {
                let declaration = custom::Declaration {
                    name: &a.decl.name,
                    value: &a.decl.value,
                    identity: a.identity(),
                    animated: false,
                    attr: false,
                };
                ((first + n, false), declaration)
            })
            .collect()
    }
    // The names registered with a syntax, whose animations' values are
    // interpolated by it once the declared ones are computed (D73).
    let typed = |name: &str| {
        resolution
            .substitutions
            .registry
            .get(name)
            .is_some_and(|r| !r.syntax.is_universal())
    };
    let mut placed = custom_of(&sorted[..important], 0);
    if let Some(animated) = animated {
        let animations = animated.custom_declarations(&typed);
        placed.extend(animations.into_iter().map(|d| ((important, true), d)));
    }
    placed.extend(custom_of(&sorted[important..], important));
    for (n, a) in sorted.iter().enumerate().filter(|_| !rollbacks.is_empty()) {
        let Some(keyword) = revert_keyword(&a.decl.value) else {
            continue;
        };
        if !custom::is_custom_property_name(&a.decl.name) {
            continue;
        }
        let mark = rollbacks.mark(&sorted, n, keyword);
        placed.retain(|&(place, ref declaration)| {
            *declaration.name != *a.decl.name
                || rollbacks.counts_before(mark, place)
                || (if place.1 { important } else { place.0 }) > n
        });
    }
    let mut declared: Vec<custom::Declaration<'_>> = placed.into_iter().map(|(_, d)| d).collect();
    // A transition of a custom property gives its value at the step, or
    // the guaranteed-invalid value, which `initial` is. It reads an
    // attribute as the value it steps to did, or, interpolated by its
    // type below, as either did (Values 5 section 7.7.3).
    let initial = [Token::Ident("initial".into())];
    for transition in transitioned {
        if let (
            Property::Custom(name),
            Value::Custom(start, start_attr),
            Value::Custom(end, end_attr),
        ) = (&transition.property, &transition.start, &transition.end)
        {
            let (value, attr) = if transition.progress < 0.5 {
                (start, *start_attr)
            } else {
                (end, *end_attr)
            };
            let interpolated = || match (start, end) {
                (Some(start), Some(end)) => {
                    typed(name)
                        && crate::property::interpolate(start, end, transition.progress).is_some()
                }
                _ => false,
            };
            declared.push(custom::Declaration {
                name,
                value: value.as_deref().unwrap_or(&initial),
                identity: None,
                animated: false,
                attr: attr || ((*start_attr || *end_attr) && interpolated()),
            });
        }
    }
    // A registered property takes its initial value where nothing
    // declares it on the root, and where it is not inherited (D73).
    if !declared.is_empty() || !resolution.substitutions.registry.is_empty() {
        style.custom = resolution.substitutions.compute(
            &declared,
            parent.custom.as_ref(),
            resolution.attributes,
        );
    }

    // `font-size` next: every other length's `em` resolves against
    // *this* element's own font-size, which itself must already be
    // final before those are processed. Its own `em` (and `%`) is the
    // parent's font size.
    let mut sizes: Vec<(Mark, f32)> = Vec::new();
    // The registered custom properties in a cycle with the font or the
    // line, and the declarations that read them, by their places (D73).
    let mut cyclic: Vec<&str> = Vec::new();
    let mut invalid: Vec<usize> = Vec::new();
    for (n, a) in sorted.iter().enumerate() {
        rollbacks.keep(&mut sizes, n, Some(false), &style.font_size_px);
        if n == important
            && let Some(animated) = animated
        {
            let reverted = Rollbacks::kept(&sizes, rollbacks.user_agent(&sorted)).copied();
            animated.font_size(&mut style, parent, resolution, reverted);
            rollbacks.keep(&mut sizes, n, Some(true), &style.font_size_px);
        }
        // The `font` shorthand sets the size too (D53).
        let shorthand = match &*a.decl.name {
            "font-size" | "all" => false,
            "font" => true,
            _ => continue,
        };
        // A registered property of the font's units read is a cycle: the
        // declaration is invalid at computed-value time, `unset`, and so
        // is the property (D73).
        let units: &[&str] = if resolution.root {
            &FONT_UNITS_ON_ROOT
        } else {
            &FONT_UNITS
        };
        let read = reads_cycle(
            &a.decl.value,
            &declared,
            style.custom.as_deref(),
            resolution,
            units,
        );
        if !read.is_empty() {
            cyclic.extend(read);
            invalid.push(n);
            style.font_size_px = parent.font_size_px;
            continue;
        }
        let specified = specified(a, style.custom.as_ref(), resolution);
        if let Some(keyword) = specified.revert() {
            // The size where the keyword rolls back to; `unset`, which is
            // `inherit`, where nothing was.
            let mark = rollbacks.mark(&sorted, n, keyword);
            style.font_size_px = Rollbacks::kept(&sizes, mark)
                .copied()
                .unwrap_or(parent.font_size_px);
            continue;
        }
        if let Some(px) = declared_font_size(specified, shorthand, parent, resolution) {
            style.font_size_px = px;
        }
    }
    if important == sorted.len()
        && let Some(animated) = animated
    {
        rollbacks.keep(&mut sizes, important, Some(false), &style.font_size_px);
        let reverted = Rollbacks::kept(&sizes, rollbacks.user_agent(&sorted)).copied();
        animated.font_size(&mut style, parent, resolution, reverted);
    }
    for transition in transitioned {
        if let (Property::Longhand(Longhand::FontSize), Value::Style(start), Value::Style(end)) =
            (&transition.property, &transition.start, &transition.end)
        {
            animate::blend(
                Longhand::FontSize,
                start,
                end,
                transition.progress,
                &mut style,
            );
        }
    }
    // The rest of the font and `line-height` next, as the pass below
    // applies them: the font-relative units of every other property
    // measure the element's font and line (Values 4 section 6.1.1).
    // The pass below applies them again, in their order with any
    // animation. On the root, `rem` in `line-height` is the root's own
    // size, the root units the initial font's.
    let line_resolution_on_root;
    let line_resolution = if resolution.root && target == Target::Element {
        line_resolution_on_root = Resolution {
            rem: style.font_size_px,
            ..*resolution
        };
        &line_resolution_on_root
    } else {
        resolution
    };
    for pass in [FontPass::Font, FontPass::Line] {
        let font = style.font.clone();
        let own = LengthBases {
            em: style.font_size_px,
            font: font.as_deref().unwrap_or(crate::computed::initial_font()),
            line: (parent.font(), parent.font_size_px),
            resolution: match pass {
                FontPass::Font => resolution,
                FontPass::Line => line_resolution,
            },
            color: parent.color,
            dark: style.dark,
        };
        let of_parent = LengthBases::of_parent(parent, resolution);
        let mut kept: Vec<(Mark, ComputedStyle)> = Vec::new();
        for (n, a) in sorted.iter().enumerate() {
            rollbacks.keep(&mut kept, n, None, &style);
            let name = canonical_name(&a.decl.name);
            if FontPass::of(name) != Some(pass) || !target.applies(name) {
                continue;
            }
            let bases = font_bases(name, &own, &of_parent, &own);
            // `line-height` reading a registered property of the line's
            // units is a cycle (D73).
            let units: &[&str] = if resolution.root {
                &["lh", "rlh"]
            } else {
                &["lh"]
            };
            let read = match name {
                "line-height" => reads_cycle(
                    &a.decl.value,
                    &declared,
                    style.custom.as_deref(),
                    resolution,
                    units,
                ),
                _ => Vec::new(),
            };
            if !read.is_empty() || invalid.contains(&n) {
                cyclic.extend(read);
                if !invalid.contains(&n) {
                    invalid.push(n);
                }
                apply_css_wide(&mut style, name, CssWide::Unset, parent, &mut [false; 4]);
                continue;
            }
            let specified = specified(a, style.custom.as_ref(), resolution);
            if let Some(keyword) = specified.revert() {
                let mark = rollbacks.mark(&sorted, n, keyword);
                let reverted = Rollbacks::kept(&kept, mark);
                apply_revert(&mut style, name, reverted, parent, &mut [false; 4]);
                continue;
            }
            apply_specified(&mut style, name, specified, bases, parent, &mut [false; 4]);
        }
        // A transition of `line-height` moves what `lh` is.
        for transition in transitioned.iter().filter(|_| pass == FontPass::Line) {
            if let (
                Property::Longhand(Longhand::LineHeight),
                Value::Style(start),
                Value::Style(end),
            ) = (&transition.property, &transition.start, &transition.end)
                && target.applies("line-height")
            {
                animate::blend(
                    Longhand::LineHeight,
                    start,
                    end,
                    transition.progress,
                    &mut style,
                );
            }
        }
    }
    // On the root element `rem` and the root units are the initial
    // font's in the font properties alone; past them, the root's own
    // (Values 4 section 6.1.1).
    let root_resolution;
    let root_font = style.font.clone();
    let font_resolution = resolution;
    let resolution = if resolution.root && target == Target::Element {
        root_resolution = Resolution {
            rem: style.font_size_px,
            root_font: Some(
                root_font
                    .as_deref()
                    .unwrap_or(crate::computed::initial_font()),
            ),
            root_size: style.font_size_px,
            ..*resolution
        };
        &root_resolution
    } else {
        resolution
    };

    // A registered custom property in a cycle with the font or the line
    // is invalid at computed-value time: `unset` (D73).
    if !cyclic.is_empty()
        && let Some(custom) = style.custom.clone()
    {
        let registry = &resolution.substitutions.registry;
        let values: Vec<(&str, Arc<[Token]>)> = cyclic
            .iter()
            .filter_map(|&name| {
                let registration = registry.get(name)?;
                let inherited = parent.custom.as_ref().and_then(|m| m.get(name)).cloned();
                let value = if registration.inherits {
                    inherited.or_else(|| registration.initial.clone())
                } else {
                    registration.initial.clone()
                };
                value.map(|value| (name, value))
            })
            .collect();
        style.custom = Some(Arc::new(custom.with_values(values)));
    }

    // The registered custom properties the element declares, computed by
    // their syntaxes against its font, its line and the viewport (D73),
    // before any other value substitutes them; those it inherits are
    // its parent's computed values. Those of a colour of `currentcolor`
    // are computed once the element's colour is.
    let registry = &resolution.substitutions.registry;
    let mut current_colored: Vec<&str> = Vec::new();
    if !registry.is_empty()
        && let Some(custom) = style.custom.clone()
    {
        let font = style.font.clone();
        let font = font.as_deref().unwrap_or(crate::computed::initial_font());
        let bases = LengthBases {
            em: style.font_size_px,
            font,
            line: (font, style.font_size_px),
            resolution,
            color: style.color,
            dark: style.dark,
        };
        let mut values: Vec<(&str, Arc<[Token]>)> = Vec::new();
        // An initial value of the viewport's units, against this one.
        for registration in registry.iter().filter(|r| r.viewport) {
            let name = registration.name.as_str();
            if custom.get(name) != registration.initial.as_ref() {
                continue;
            }
            if let Some(initial) = &registration.initial_text
                && let Some(computed) = registered::compute(&registration.syntax, initial, &bases)
            {
                values.push((name, Arc::from(computed)));
            }
        }
        for declaration in &declared {
            let name = declaration.name;
            let Some(registration) = registry.get(name).filter(|r| !r.syntax.is_universal()) else {
                continue;
            };
            if values.iter().any(|(n, _)| *n == name) {
                continue;
            }
            let Some(value) = custom.get(name) else {
                continue;
            };
            // A colour of `currentcolor` waits for the element's colour.
            if registered::reads_current_color(&registration.syntax, value) {
                current_colored.push(name);
                continue;
            }
            let computed = registered::compute(&registration.syntax, value, &bases)
                .map(Arc::from)
                .or_else(|| registration.initial.clone());
            if let Some(computed) = computed
                && *computed != **value
            {
                values.push((name, computed));
            }
        }
        if !values.is_empty() {
            let mut changed: Vec<&str> = values.iter().map(|(name, _)| *name).collect();
            let mut map = Arc::new(custom.with_values(values));
            // A property not registered with a syntax that the element declares
            // and that reads one of them substitutes its computed value, through
            // a chain of such properties a few deep.
            for _ in 0..MAX_RESUBSTITUTION {
                let mut more: Vec<(&str, Arc<[Token]>)> = Vec::new();
                for (at, declaration) in declared.iter().enumerate() {
                    let name = declaration.name;
                    let last = !declared[at + 1..].iter().any(|d| d.name == name);
                    if !last
                        || registry.get(name).is_some_and(|r| !r.syntax.is_universal())
                        || !custom::var_names(declaration.value).any(|n| changed.contains(&n))
                    {
                        continue;
                    }
                    if let Substituted::Value(value) = resolution.substitutions.substitute(
                        declaration.value,
                        None,
                        Some(&map),
                        resolution.attributes,
                        true,
                    ) {
                        more.push((name, value));
                    }
                }
                if more.is_empty() {
                    break;
                }
                changed = more.iter().map(|(name, _)| *name).collect();
                map = Arc::new(map.with_values(more));
            }
            style.custom = Some(map);
        }
        // Then the animations' values of them, interpolated by their
        // types, below the important declarations; then the transitions'.
        let animations = animated.map(|a| a.typed_custom(&typed)).unwrap_or_default();
        let important_names: Vec<&str> = sorted[important..]
            .iter()
            .map(|a| &*a.decl.name)
            .filter(|name| typed(name))
            .collect();
        for mix in animations {
            if important_names.contains(&mix.name) {
                continue;
            }
            let Some(registration) = registry.get(mix.name) else {
                continue;
            };
            let current = style.custom.clone();
            let underlying = current.as_ref().and_then(|m| m.get(mix.name)).cloned();
            let inherited = parent
                .custom
                .as_ref()
                .and_then(|m| m.get(mix.name))
                .cloned();
            // A keyframe's value computed, `None` for the underlying one.
            let endpoint = |value: Option<&[Token]>| -> Option<Arc<[Token]>> {
                let Some(tokens) = value else {
                    return underlying.clone();
                };
                let unset = || {
                    if registration.inherits {
                        inherited.clone().or_else(|| registration.initial.clone())
                    } else {
                        registration.initial.clone()
                    }
                };
                match css_wide_keyword(tokens) {
                    Some(CssWide::Initial) => return registration.initial.clone(),
                    Some(CssWide::Inherit) => {
                        return inherited.clone().or_else(|| registration.initial.clone());
                    }
                    Some(CssWide::Unset) => return unset(),
                    None if revert_keyword(tokens).is_some() => return unset(),
                    None => {}
                }
                let substituted = match resolution.substitutions.substitute(
                    tokens,
                    None,
                    current.as_ref(),
                    resolution.attributes,
                    true,
                ) {
                    Substituted::Value(value) => value,
                    _ => return unset(),
                };
                registered::compute(&registration.syntax, &substituted, &bases)
                    .map(Arc::from)
                    .or_else(unset)
            };
            // Whether a keyframe's value reads an attribute, by its own
            // `attr()` or a `var()` of a value that did; the underlying
            // one as it does (Values 5 section 7.7.3).
            let reads = |value: Option<&[Token]>| match value {
                None => current
                    .as_ref()
                    .is_some_and(|m| m.is_attr_tainted(mix.name)),
                Some(tokens) => {
                    custom::reads_attributes(tokens)
                        || custom::var_names(tokens)
                            .any(|name| current.as_ref().is_some_and(|m| m.is_attr_tainted(name)))
                }
            };
            let (from, to) = (endpoint(mix.from), endpoint(mix.to));
            let stepped = || {
                if mix.p < 0.5 {
                    (from.clone(), reads(mix.from))
                } else {
                    (to.clone(), reads(mix.to))
                }
            };
            let (value, attr) = match (&from, &to) {
                (Some(a), Some(b)) => match crate::property::interpolate(a, b, mix.p) {
                    Some(value) => (Some(Arc::from(value)), reads(mix.from) || reads(mix.to)),
                    None => stepped(),
                },
                _ => stepped(),
            };
            if let (Some(map), Some(value)) = (current.as_ref(), value) {
                let mut map = map.with_values(vec![(mix.name, value)]);
                map.set_attr_tainted(mix.name, attr);
                style.custom = Some(Arc::new(map));
            }
        }
        for transition in transitioned {
            if let (
                Property::Custom(name),
                Value::Custom(Some(start), _),
                Value::Custom(Some(end), _),
            ) = (&transition.property, &transition.start, &transition.end)
                && typed(name)
                && let Some(value) = crate::property::interpolate(start, end, transition.progress)
                && let Some(map) = style.custom.clone()
            {
                style.custom = Some(Arc::new(map.with_values(vec![(name, Arc::from(value))])));
            }
        }
    }

    // `direction` next (D74): what the flow-relative properties below
    // name the physical ones by, whatever their order with it. The user
    // agent's sheet sets it from `dir` (HTML section 15.3.5); the pass
    // below applies it again where it stands, to the same value.
    let mut directions = Vec::new();
    for (n, a) in sorted.iter().enumerate() {
        rollbacks.keep(&mut directions, n, None, &style.direction);
        if a.decl.name != "direction" || !target.applies("direction") {
            continue;
        }
        let specified = specified(a, style.custom.as_ref(), resolution);
        if let Some(keyword) = specified.revert() {
            let mark = rollbacks.mark(&sorted, n, keyword);
            style.direction = Rollbacks::kept(&directions, mark)
                .copied()
                .unwrap_or(parent.direction);
            continue;
        }
        let direction = match specified {
            Specified::Written(value) => parse_direction_value(value, parent),
            Specified::Substituted(value) => {
                Some(parse_direction_value(&value, parent).unwrap_or(parent.direction))
            }
            Specified::Invalid => Some(parent.direction),
            Specified::Ignored => None,
        };
        if let Some(direction) = direction {
            style.direction = direction;
        }
    }

    // `color-scheme` next (gap batch E, D49): the scheme the element's
    // system colours and `light-dark()` resolve by.
    let mut schemes = Vec::new();
    for (n, a) in sorted.iter().enumerate() {
        rollbacks.keep(&mut schemes, n, None, &style.color_scheme);
        if a.decl.name != "color-scheme" || !target.applies("color-scheme") {
            continue;
        }
        let specified = specified(a, style.custom.as_ref(), resolution);
        if let Some(keyword) = specified.revert() {
            let mark = rollbacks.mark(&sorted, n, keyword);
            style.color_scheme = Rollbacks::kept(&schemes, mark)
                .cloned()
                .unwrap_or_else(|| parent.color_scheme.clone());
            continue;
        }
        let scheme = match specified {
            Specified::Written(value) => color_scheme_of(value, parent),
            Specified::Substituted(value) => {
                Some(color_scheme_of(&value, parent).unwrap_or(parent.color_scheme.clone()))
            }
            Specified::Invalid => Some(parent.color_scheme.clone()),
            Specified::Ignored => None,
        };
        if let Some(scheme) = scheme {
            style.color_scheme = scheme;
        }
    }
    style.dark = uses_dark(
        style.color_scheme.as_deref().map(String::as_str),
        resolution,
    );
    // The root's `color` is the initial `CanvasText`, by its scheme.
    if resolution.root {
        style.color = crate::color::system("canvastext", style.dark).unwrap_or(Color::BLACK);
    }

    // `color` next (gap batch E): `currentcolor` in every other
    // property is the element's computed `color`, its own `currentcolor`
    // the parent's.
    // Each declaration's colour is kept, by its place, for the pass
    // below, which does not substitute and parse it again.
    let mut current = style.color;
    let mut declared: Vec<(usize, Color)> = Vec::new();
    let mut colors = Vec::new();
    // A relative length in its components is of the element's font, final
    // now (D78).
    let font = style.font.clone();
    let font = font.as_deref().unwrap_or(crate::computed::initial_font());
    let color_bases = LengthBases {
        em: style.font_size_px,
        font,
        line: (font, style.font_size_px),
        resolution,
        color: parent.color,
        dark: style.dark,
    };
    for (n, a) in sorted.iter().enumerate() {
        rollbacks.keep(&mut colors, n, None, &current);
        if !matches!(&*a.decl.name, "color" | "all") || !target.applies("color") {
            continue;
        }
        let specified = specified(a, style.custom.as_ref(), resolution);
        if let Some(keyword) = specified.revert() {
            let mark = rollbacks.mark(&sorted, n, keyword);
            current = Rollbacks::kept(&colors, mark)
                .copied()
                .unwrap_or(parent.color);
            declared.push((n, current));
            continue;
        }
        let color = match specified {
            Specified::Written(value) => color_of_color(value, parent, &color_bases),
            Specified::Substituted(value) => {
                Some(color_of_color(&value, parent, &color_bases).unwrap_or(parent.color))
            }
            Specified::Invalid => Some(parent.color),
            Specified::Ignored => None,
        };
        if let Some(c) = color {
            current = c;
            declared.push((n, c));
        }
    }
    // The registered colours of `currentcolor`, against the element's
    // colour now known (D73).
    if !current_colored.is_empty()
        && let Some(custom) = style.custom.clone()
    {
        let font = style.font.clone();
        let font = font.as_deref().unwrap_or(crate::computed::initial_font());
        let bases = LengthBases {
            em: style.font_size_px,
            font,
            line: (font, style.font_size_px),
            resolution,
            color: current,
            dark: style.dark,
        };
        let registry = &resolution.substitutions.registry;
        let values: Vec<(&str, Arc<[Token]>)> = current_colored
            .iter()
            .filter_map(|&name| {
                let registration = registry.get(name)?;
                let value = custom.get(name)?;
                let computed = registered::compute(&registration.syntax, value, &bases)?;
                Some((name, Arc::from(computed)))
            })
            .collect();
        style.custom = Some(Arc::new(custom.with_values(values)));
    }
    // Kept only where an animation or a transition may move `color`.
    let moves = animated.is_some()
        || transitioned.iter().any(|t| {
            matches!(
                t.property,
                Property::Longhand(Longhand::Color) | Property::Custom(_)
            )
        });
    let start = moves.then(|| style.clone());
    let mut border_color_set = [false; 4];
    let apply_all = |style: &mut ComputedStyle, border_color_set: &mut [bool; 4], color| {
        let font = style.font.clone();
        let font = font.as_deref().unwrap_or(crate::computed::initial_font());
        let bases = LengthBases {
            em: style.font_size_px,
            font,
            line: (font, style.font_size_px),
            resolution,
            color,
            dark: style.dark,
        };
        // The font properties' and `line-height`'s on the root are the
        // initial font's.
        let of_parent = LengthBases {
            color,
            ..LengthBases::of_parent(parent, font_resolution)
        };
        let line = LengthBases {
            line: (parent.font(), parent.font_size_px),
            resolution: line_resolution,
            ..bases
        };
        // The style at each place a revert keyword rolls back to.
        let mut kept: Vec<(Mark, ComputedStyle)> = Vec::new();
        for (n, a) in sorted.iter().enumerate() {
            rollbacks.keep(&mut kept, n, Some(false), style);
            if n == important
                && let Some(animated) = animated
            {
                let reverted = Rollbacks::kept(&kept, rollbacks.user_agent(&sorted));
                animated.apply(style, parent, target, &bases, border_color_set, reverted);
                rollbacks.keep(&mut kept, n, Some(true), style);
            }
            let name = canonical_name(&a.decl.name);
            if custom::is_custom_property_name(name) || !target.applies(name) {
                continue;
            }
            if name == "color" || name == "all" {
                if let Some(&(_, c)) = declared.iter().find(|(at, _)| *at == n) {
                    style.color = c;
                }
                if name == "color" {
                    continue;
                }
            }
            // A declaration in a cycle with the font or the line (D73).
            if invalid.contains(&n) {
                apply_css_wide(style, name, CssWide::Unset, parent, border_color_set);
                continue;
            }
            let specified = specified(a, style.custom.as_ref(), resolution);
            if let Some(keyword) = specified.revert() {
                let mark = rollbacks.mark(&sorted, n, keyword);
                let reverted = Rollbacks::kept(&kept, mark);
                apply_revert(style, name, reverted, parent, border_color_set);
                continue;
            }
            apply_specified(
                style,
                name,
                specified,
                font_bases(name, &bases, &of_parent, &line),
                parent,
                border_color_set,
            );
        }
        if important == sorted.len()
            && let Some(animated) = animated
        {
            rollbacks.keep(&mut kept, important, Some(false), style);
            let reverted = Rollbacks::kept(&kept, rollbacks.user_agent(&sorted));
            animated.apply(style, parent, target, &bases, border_color_set, reverted);
        }
        for transition in transitioned {
            if let (Property::Longhand(longhand), Value::Style(start), Value::Style(end)) =
                (&transition.property, &transition.start, &transition.end)
                && *longhand != Longhand::FontSize
                && target.applies(longhand.name())
            {
                animate::blend(*longhand, start, end, transition.progress, style);
                let side = match longhand {
                    Longhand::BorderTopColor => Some(TOP),
                    Longhand::BorderRightColor => Some(RIGHT),
                    Longhand::BorderBottomColor => Some(BOTTOM),
                    Longhand::BorderLeftColor => Some(LEFT),
                    _ => None,
                };
                if let Some(side) = side {
                    border_color_set[side] = true;
                }
            }
        }
    };
    apply_all(&mut style, &mut border_color_set, current);
    // An animation or a transition of `color` changes what
    // `currentcolor` is: the rest are computed again with it.
    if let Some(start) = start
        && style.color != current
    {
        let color = style.color;
        style = start;
        border_color_set = [false; 4];
        apply_all(&mut style, &mut border_color_set, color);
    }
    // `normal` computes to `none` on `::before` and `::after`. On an
    // element `content` is an image alone, which replaces what it shows
    // (M23.3), or `normal`.
    if target.takes_content() && style.content == Content::Normal {
        style.content = Content::None;
    }
    if target == Target::Element
        && !matches!(&style.content, Content::Items(items) if matches!(**items, [ContentItem::Image(_)]))
    {
        style.content = Content::Normal;
    }
    for (side, set) in border_color_set.into_iter().enumerate() {
        if !set {
            // `border-color`'s initial value is `currentcolor` (css-color-4
            // section 4.4).
            style.border_color[side] = Color::CURRENT;
        }
    }
    // Every `currentcolor`, the inherited ones among them, is the
    // element's own `color`, final now (D66, G226).
    style.resolve_current_color();
    // CSS2 §9.7, the relationships between `display`, `position` and
    // `float` (M11): an absolutely positioned box does not float, and
    // a float or an absolutely positioned box takes the block-level
    // `display` of §9.7's table (M12: an inline table becomes a table,
    // a table-internal box a block), so the box tree sees a block
    // container or a table. (The root element's `float` is `none` too;
    // the box tree builder keeps the top-level boxes in flow.)
    if style.position.is_out_of_flow() {
        style.float = Float::None;
        style.flow_relative.float = None;
    }
    style.inline_out_of_flow = style.position.is_out_of_flow()
        && matches!(
            style.display,
            Display::Inline
                | Display::InlineBlock
                | Display::InlineTable
                | Display::InlineFlex
                | Display::InlineGrid
                | Display::InlineListItem
                | Display::Ruby
                | Display::Math
        );
    if style.float != Float::None || style.position.is_out_of_flow() {
        style.display = style.display.blockified();
    }
    // The children of a flex or a grid container are its items,
    // blockified (css-display-3 §2.7, css-flexbox-1 §4, M17; css-grid-2
    // §6.1, M18): an element and its `::before` and `::after`, whose
    // parent here is the element. A `::first-letter` or `::first-line`
    // is not one, nor is an element inheriting from a `::first-line`,
    // whose `display` is never a flex or a grid container's.
    // A parent of `display: contents` makes no box: the box its children
    // are in is the nearest ancestor's that makes one (css-display-3
    // section 2.5, D77), which the parent's style records.
    let in_items = parent.display.has_items()
        || (parent.display == Display::Contents && parent.contents_in_items);
    if matches!(target, Target::Element | Target::Before | Target::After) && in_items {
        style.display = style.display.blockified();
    }
    style.contents_in_items = style.display == Display::Contents && in_items;
    // `math` on a pseudo-element computes to the flow value (MathML Core
    // section 2.1).
    if matches!(target, Target::Before | Target::After | Target::Marker) {
        style.display = style.display.without_math();
    }
    // A marker (Lists 3 section 3.1, as the reference browser computes
    // it): an outside one an inline block, an inside one inline, neither
    // indented and each aligned at its start, whatever its list item's
    // text says.
    if target == Target::Marker {
        style.display = match parent.lists().list_style_position {
            crate::computed::ListStylePosition::Outside => Display::InlineBlock,
            crate::computed::ListStylePosition::Inside => Display::Inline,
        };
        style.text_align = crate::computed::TextAlign::Start;
        style.legacy_align = crate::computed::LegacyAlign::None;
        if style.text().text_indent != crate::computed::TextIndent::default() {
            style.text_mut().text_indent = crate::computed::TextIndent::default();
        }
    }
    // A spacing of a percentage is of the element's own font size, which
    // an inherited one is resolved against again.
    if let Some(text) = style.text.as_deref() {
        let em = style.font_size_px;
        let letter = text.letter_spacing.as_ref().map(|s| s.resolve(em));
        let word = text.word_spacing.as_ref().map(|s| s.resolve(em));
        if let Some(px) = letter {
            style.letter_spacing = px;
        }
        if let Some(px) = word {
            style.word_spacing = px;
        }
    }
    if style
        .text
        .as_deref()
        .is_some_and(|t| *t == crate::computed::TextProps::default())
    {
        style.text = None;
    }
    // Grid and effects properties set back to their initial values leave
    // no copy of them behind, so that two styles alike compare equal. The
    // initial values are made only for a style that holds a copy: most
    // hold none, and `Motion`'s alone allocates thirteen lists.
    if style
        .grid
        .as_deref()
        .is_some_and(|g| *g == GridStyle::default())
    {
        style.grid = None;
    }
    if style
        .effects
        .as_deref()
        .is_some_and(|e| *e == Effects::default())
    {
        style.effects = None;
    }
    if style
        .fragmentation
        .as_deref()
        .is_some_and(|f| *f == Fragmentation::default())
    {
        style.fragmentation = None;
    }
    if style
        .lists
        .as_deref()
        .is_some_and(|l| *l == Lists::default())
    {
        style.lists = None;
    }
    if style
        .decoration
        .as_deref()
        .is_some_and(|d| *d == Decoration::default())
    {
        style.decoration = None;
    }
    // The tree `animation-name` was given in, a shadow tree's, where its
    // names are looked up first (CSS Scoping 1 section 3.5, D69).
    if style
        .motion
        .as_deref()
        .is_some_and(|m| m.animation_name.iter().any(Option::is_some))
        && let Some(tree) = sorted
            .iter()
            .rev()
            .find(|a| matches!(canonical_name(&a.decl.name), "animation-name" | "animation"))
            .and_then(|a| a.tree())
    {
        style.motion_mut().animation_names_tree = Some(tree);
    }
    if style
        .motion
        .as_deref()
        .is_some_and(|m| *m == Motion::default())
    {
        style.motion = None;
    }
    style.fix_overflow();
    if style.svg.as_deref().is_some_and(|s| *s == Svg::default()) {
        style.svg = None;
    }
    if style
        .radii
        .as_deref()
        .is_some_and(|r| *r == Radii::default())
    {
        style.radii = None;
    }
    style
}

/// The properties applied ahead of the rest, so that the rest's
/// font-relative units measure the element's font and line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FontPass {
    /// The font's family, weight, slant, width and features.
    Font,
    /// `line-height`, which `lh` is.
    Line,
}

impl FontPass {
    /// The pass the property `name` is applied in ahead, if any.
    fn of(name: &str) -> Option<FontPass> {
        match name {
            "font-family"
            | "font"
            | "font-weight"
            | "font-style"
            | "font-stretch"
            | "font-feature-settings" => Some(FontPass::Font),
            "line-height" => Some(FontPass::Line),
            _ => None,
        }
    }
}

/// The bases the property `name` reads its lengths against: the font
/// longhands the parent's (Values 4 section 6.1.1), `line-height` the
/// element's but for `lh`, the parent's line, and the rest `own`.
fn font_bases<'b, 'a>(
    name: &str,
    own: &'b LengthBases<'a>,
    of_parent: &'b LengthBases<'a>,
    line: &'b LengthBases<'a>,
) -> &'b LengthBases<'a> {
    match name {
        "font-weight" | "font-style" | "font-stretch" | "font-feature-settings" => of_parent,
        "line-height" => line,
        _ => own,
    }
}

/// Applies the declaration of `name` as `specified` gives it. A value
/// substituted that its property does not take is invalid at
/// computed-value time, the property `unset`: its inherited or initial
/// value, not a value it beat in the cascade (Values 5 Appendix A). A
/// shorthand leaves each of its longhands so.
fn apply_specified(
    style: &mut ComputedStyle,
    name: &str,
    specified: Specified<'_>,
    bases: &LengthBases<'_>,
    parent: &ComputedStyle,
    border_color_set: &mut [bool; 4],
) {
    match specified {
        Specified::Written(value) => {
            apply_declaration(style, name, value, bases, parent, border_color_set);
        }
        Specified::Substituted(value) => {
            if !apply_declaration(style, name, &value, bases, parent, border_color_set) {
                apply_css_wide(style, name, CssWide::Unset, parent, border_color_set);
            }
        }
        Specified::Invalid => {
            apply_css_wide(style, name, CssWide::Unset, parent, border_color_set);
        }
        Specified::Ignored => {}
    }
}

/// The font size a `font-size` declaration whose value is `specified`
/// gives an element whose parent's style is `parent`: its own `em` and
/// percentage of the parent's; `unset`, which is `inherit`, when it is
/// invalid at computed-value time; `None` when it is ignored. Of a
/// `font` declaration when `shorthand`.
fn declared_font_size(
    specified: Specified<'_>,
    shorthand: bool,
    parent: &ComputedStyle,
    resolution: &Resolution<'_>,
) -> Option<f32> {
    let parent_bases = LengthBases::of_parent(parent, resolution);
    let font_size = |value: &[Token]| match css_wide_keyword(value) {
        Some(CssWide::Initial) => Some(ComputedStyle::default().font_size_px),
        // `font-size` is inherited, so `unset` means `inherit`.
        Some(CssWide::Inherit | CssWide::Unset) => Some(parent.font_size_px),
        None if shorthand => {
            fonts::parse_font(value, parent.font().weight, &parent_bases).map(|f| f.size)
        }
        None => parse_font_size(value, &parent_bases),
    };
    match specified {
        Specified::Written(value) => font_size(value),
        // Invalid at computed-value time: `unset`, which is `inherit`.
        Specified::Substituted(value) => Some(font_size(&value).unwrap_or(parent.font_size_px)),
        Specified::Invalid => Some(parent.font_size_px),
        Specified::Ignored => None,
    }
}

/// A declaration's value as the cascade applies it (M21.1).
enum Specified<'v> {
    /// The value as written, with no substitution function in it.
    Written(&'v [Token]),
    /// The value with its substitution functions replaced: one its
    /// property does not take is invalid at computed-value time.
    Substituted(Arc<[Token]>),
    /// The substitution gave the guaranteed-invalid value: invalid at
    /// computed-value time.
    Invalid,
    /// A substitution function in it is invalid by its grammar: the
    /// declaration is invalid at parse time, ignored.
    Ignored,
}

/// The units relative to an element's font, which its `font-size` may
/// not read a registered custom property of (D73).
const FONT_UNITS: [&str; 7] = ["em", "ex", "ch", "cap", "ic", "lh", "rlh"];

/// [`FONT_UNITS`] on the root element, whose own font the root units
/// are.
const FONT_UNITS_ON_ROOT: [&str; 12] = [
    "em", "ex", "ch", "cap", "ic", "lh", "rlh", "rem", "rex", "rch", "rcap", "ric",
];

/// The custom properties registered with a syntax that `value`, an
/// element's declaration of `font-size` or `line-height`, reads through
/// `var()` and that the element declares, among `declared`, with a unit
/// of `units` in its value, `custom`'s: such a property computes against
/// the very font or line the declaration gives, a cycle that makes both
/// invalid at computed-value time (Properties and Values API section
/// 2.4, D73). A property the element inherits is computed already; one
/// not registered is followed to what it reads. Empty for no cycle.
fn reads_cycle<'d>(
    value: &'d [Token],
    declared: &[custom::Declaration<'d>],
    custom: Option<&CustomProperties>,
    resolution: &Resolution<'_>,
    units: &[&str],
) -> Vec<&'d str> {
    dom::hook!("style::reads_cycle");
    let registry = &resolution.substitutions.registry;
    let mut cyclic = Vec::new();
    if registry.is_empty() || !custom::has_substitution(value) {
        return cyclic;
    }
    let mut names: Vec<&str> = custom::var_names(value).collect();
    let mut seen: HashSet<&str> = HashSet::new();
    while let Some(name) = names.pop() {
        if !seen.insert(name) || seen.len() > MAX_CYCLE_WALK {
            continue;
        }
        let Some(declaration) = declared.iter().rev().find(|d| d.name == name) else {
            continue;
        };
        if registry.get(name).is_some_and(|r| !r.syntax.is_universal()) {
            let relative = custom.and_then(|m| m.get(name)).is_some_and(|tokens| {
                tokens.iter().any(|t| {
                    matches!(t, Token::Dimension { unit, .. }
                        if units.iter().any(|u| unit.eq_ignore_ascii_case(u)))
                })
            });
            if relative {
                cyclic.push(declaration.name);
            }
            continue;
        }
        names.extend(custom::var_names(declaration.value));
    }
    cyclic
}

/// How many custom properties [`reads_cycle`] follows from one value.
const MAX_CYCLE_WALK: usize = 1024;

/// How deep a chain of properties not registered is followed to give
/// each the computed value of a registered one it reads (D73).
const MAX_RESUBSTITUTION: usize = 8;

impl Specified<'_> {
    /// The revert keyword the value is, written or substituted (D73).
    fn revert(&self) -> Option<Revert> {
        match self {
            Specified::Written(value) => revert_keyword(value),
            Specified::Substituted(value) => revert_keyword(value),
            Specified::Invalid | Specified::Ignored => None,
        }
    }
}

/// Applies a revert keyword of the property `name` (D73): its value as
/// the style `reverted` has it, which the cascade rolls back to; `unset`
/// where there is none, the cascade rolling back past every declaration.
fn apply_revert(
    style: &mut ComputedStyle,
    name: &str,
    reverted: Option<&ComputedStyle>,
    parent: &ComputedStyle,
    border_color_set: &mut [bool; 4],
) {
    dom::hook!("style::apply_revert");
    match reverted {
        Some(reverted) => {
            apply_css_wide(style, name, CssWide::Inherit, reverted, border_color_set);
        }
        None => {
            apply_css_wide(style, name, CssWide::Unset, parent, border_color_set);
        }
    }
}

/// The value of `a` as the cascade applies it, its substitution functions
/// replaced against the custom properties `custom`.
fn specified<'v>(
    a: &'v Applied<'_>,
    custom: Option<&Arc<CustomProperties>>,
    resolution: &Resolution<'_>,
) -> Specified<'v> {
    // A `::part()` rule's `attr()` reads its originating host's.
    let of_host;
    let resolution = match (a.originating(), resolution.containers) {
        (Some(host), Some(containers)) => {
            of_host = Resolution {
                attributes: containers.document.attrs(host).unwrap_or_default(),
                ..*resolution
            };
            &of_host
        }
        _ => resolution,
    };
    substituted(
        &a.decl.value,
        a.identity(),
        canonical_name(&a.decl.name),
        custom,
        resolution,
    )
}

/// `value`, a declaration's of the property `name` whose place in memory
/// is `identity`, as the cascade applies it: its substitution functions
/// replaced against the custom properties `custom`, a `var()` of an
/// animation-tainted one the guaranteed-invalid value in a property that
/// is not animatable (Variables 1 §3, M22).
fn substituted<'v>(
    value: &'v [Token],
    identity: Option<usize>,
    name: &str,
    custom: Option<&Arc<CustomProperties>>,
    resolution: &Resolution<'_>,
) -> Specified<'v> {
    if !custom::has_substitution(value) {
        return Specified::Written(value);
    }
    let animatable = custom.is_none_or(|m| !m.has_taint())
        || crate::animate::longhands_of(name)
            .iter()
            .any(|longhand| longhand.is_animatable());
    match resolution.substitutions.substitute(
        value,
        identity,
        custom,
        resolution.attributes,
        animatable,
    ) {
        // An attribute's value never becomes a URL (Values 5's attr()
        // taint, M23.3).
        Substituted::Value(_) if custom::url_from_attribute(value, custom) => Specified::Invalid,
        Substituted::Value(value) => Specified::Substituted(value),
        Substituted::Invalid => Specified::Invalid,
        Substituted::Ignored => Specified::Ignored,
    }
}

/// Whether the cascade accepts the declaration `name: value` (M17): a
/// property this engine knows, by its name or a `-webkit-` alias, and a
/// value that property's parser takes, a CSS-wide keyword included.
/// `name` and `value` are a declaration's as `css` parses one: the name
/// lowercased, a custom property's aside, the value's tokens trimmed and
/// without `!important`. The cascade's own parsers answer, so the answer
/// is what the cascade does with the declaration. A relative length
/// resolves against a 16px font in a viewport of no size,
/// `CascadeContext::default()`'s, which no answer depends on.
///
/// A custom property (M21.1) takes what [`crate::custom`] says its value
/// may be. A value with a substitution function in it is taken, where the
/// function is valid by its grammar, for any property this engine knows:
/// whether its property takes what it substitutes to is known only then
/// (Values 5 Appendix A).
pub fn supports(name: &str, value: &[Token]) -> bool {
    if custom::is_custom_property_name(name) {
        return custom::is_valid_custom_declaration(value);
    }
    let parent = ComputedStyle::default();
    // A revert keyword is a CSS-wide keyword too (D73), and a value with
    // a substitution function in it any value.
    if revert_keyword(value).is_some() || custom::has_substitution(value) {
        return custom::check(value)
            && apply_css_wide(
                &mut ComputedStyle::default(),
                canonical_name(name),
                CssWide::Initial,
                &parent,
                &mut [false; 4],
            );
    }
    with_default_bases(|bases| {
        apply_declaration(
            &mut ComputedStyle::default(),
            canonical_name(name),
            value,
            bases,
            &parent,
            &mut [false; 4],
        )
    })
}

/// Runs `f` with the bases a value is read against when no element's
/// are at hand: a 16px font in a viewport of no size,
/// `CascadeContext::default()`'s.
fn with_default_bases<R>(f: impl FnOnce(&LengthBases<'_>) -> R) -> R {
    let context = CascadeContext::default();
    let viewport_used = Cell::new(false);
    let substitutions = Substitutions::new(0);
    let resolution = Resolution {
        rem: 16.0,
        root: false,
        page_scheme: None,
        context: &context,
        viewport_used: &viewport_used,
        fonts_used: None,
        root_font: None,
        root_size: 16.0,
        scheme_read: None,
        attributes: &[],
        substitutions: &substitutions,
        containers: None,
        units_from: None,
        containers_used: &viewport_used,
    };
    f(&LengthBases {
        em: 16.0,
        font: crate::computed::initial_font(),
        line: (crate::computed::initial_font(), 16.0),
        resolution: &resolution,
        color: Color::BLACK,
        dark: false,
    })
}

/// Whether `tokens`, one component value, or a `<transform-list>`'s
/// values, are of the data type `data` as this engine reads it (M21.5:
/// what `attr()`'s `type()` asks of an attribute's value). A math
/// function is of a numeric type when it is typed so; a length is one of
/// the units this engine knows, or `0`; a color is one `color` takes. No
/// answer depends on what a relative length resolves to.
pub(crate) fn matches_type(data: DataType, tokens: &[Token]) -> bool {
    let math = |want| calc::is_math_function(tokens) && calc::parse(tokens, want).is_some();
    let measure = |measure| {
        matches!(single_token(tokens), Some(Token::Dimension { unit, .. })
            if calc::measure(unit) == Some(measure))
    };
    with_default_bases(|bases| match data {
        DataType::Length => length(tokens, bases, Range::All).is_some(),
        DataType::LengthPercentage => length_percentage(tokens, bases, Range::All).is_some(),
        DataType::Number => {
            matches!(single_token(tokens), Some(Token::Number { .. })) || math(Want::Number)
        }
        DataType::Integer => {
            matches!(
                single_token(tokens),
                Some(Token::Number {
                    is_integer: true,
                    ..
                })
            ) || math(Want::Number)
        }
        DataType::Percentage => {
            matches!(single_token(tokens), Some(Token::Percentage { .. })) || math(Want::Percentage)
        }
        DataType::Angle => measure(calc::Measure::Angle) || math(Want::Angle),
        DataType::Time => measure(calc::Measure::Time) || math(Want::Time),
        // Never negative (Values 4 section 7.4).
        DataType::Resolution => {
            (measure(calc::Measure::Resolution)
                && !matches!(single_token(tokens), Some(Token::Dimension { value, .. }) if *value < 0.0))
                || math(Want::Resolution)
        }
        // `currentcolor` among them.
        DataType::Color => color_with(tokens, Some(Color::CURRENT), false).is_some(),
        DataType::CustomIdent => {
            matches!(single_token(tokens), Some(Token::Ident(word)) if custom::is_custom_ident(word))
        }
        DataType::String => matches!(single_token(tokens), Some(Token::String { bad: false, .. })),
        DataType::TransformFunction => {
            effects::parse_transform(tokens, bases).is_some_and(|functions| functions.len() == 1)
        }
        DataType::TransformList => {
            single_ident(tokens).is_none()
                && effects::parse_transform(tokens, bases).is_some_and(|f| !f.is_empty())
        }
        // An image, `none` not among them (Images 3 section 2).
        DataType::Image => backgrounds::image(tokens, bases).is_some(),
        DataType::Url => is_url(tokens),
    })
}

#[cfg(test)]
#[path = "cascade_tests.rs"]
mod tests;

/// The check of each `::before` and `::after` the cascade did not keep,
/// for having no declaration that could give it a box (2026-12-06):
/// computed as the cascade would have, it has no box; and computed on
/// demand ([`Recascade::pseudo_element`], what `getComputedStyle` asks),
/// it is the same style. Built into debug and fuzzing builds, which
/// panic at a difference, and into a release build with the
/// `crosscheck` feature, which says the first few on stderr and, now and
/// then, how many it checked.
/// The elements the restyle crosscheck found styled otherwise than a
/// whole cascade gives, on this thread since the last call: what the
/// WPT runner takes after each page (2026-12-09).
#[cfg(feature = "crosscheck")]
pub fn crosscheck_take_differed() -> u64 {
    crosscheck::take_differed()
}

#[cfg(any(debug_assertions, fuzzing, feature = "crosscheck"))]
mod crosscheck {
    use super::*;

    /// A pseudo-element not kept: its element, its style's parent and
    /// the style the cascade would have computed.
    type Skipped = (NodeId, PseudoElement, ComputedStyle, ComputedStyle);

    thread_local! {
        static SKIPPED: RefCell<Vec<Skipped>> = const { RefCell::new(Vec::new()) };
    }
    static CHECKED: AtomicU64 = AtomicU64::new(0);
    static DIFFERED: AtomicU64 = AtomicU64::new(0);

    /// A cascade begins: what an earlier one left unchecked goes.
    pub(super) fn begin() {
        SKIPPED.with(|skipped| skipped.borrow_mut().clear());
    }

    /// `element`'s `pseudo` was not kept; `eager` is the style the cascade
    /// would have computed for it, from `parent`. It must have no box.
    pub(super) fn skipped(
        document: &Document,
        element: NodeId,
        pseudo: PseudoElement,
        parent: &ComputedStyle,
        eager: ComputedStyle,
        unrendered: bool,
    ) {
        if !unrendered && eager.display != Display::None && eager.content != Content::None {
            differs(format!(
                "{pseudo:?} of {} not kept, but it has a box: content {:?}",
                named(document, element),
                eager.content
            ));
        }
        SKIPPED.with(|skipped| {
            skipped
                .borrow_mut()
                .push((element, pseudo, parent.clone(), eager))
        });
    }

    /// The pseudo-elements the cascade that gave `styles` did not keep,
    /// each computed on demand and compared with what it would have
    /// computed. One whose element's style the cascade changed again (a
    /// container's pass) is not compared: its style is another's; nor
    /// one an animation acts on.
    pub(super) fn check(
        sheets: &Stylesheets,
        document: &Document,
        context: &CascadeContext<'_>,
        styles: &Styles,
    ) {
        let skipped = SKIPPED.with(|skipped| std::mem::take(&mut *skipped.borrow_mut()));
        if skipped.is_empty() {
            return;
        }
        let recascade = sheets.recascader(document, styles, context);
        // One an animation or a script's effect acts on is computed on
        // demand with its values, which the cascade would have kept
        // too; the style computed here for the check has none.
        let animated: HashSet<NodeId> = context
            .animations
            .map(|animations| animations.borrow().targets().into_iter().collect())
            .unwrap_or_default();
        for (element, pseudo, parent, eager) in skipped {
            if styles.get(element) != Some(&parent)
                || styles.pseudo(element, pseudo).is_some()
                || animated.contains(&element)
            {
                continue;
            }
            let demanded = recascade.pseudo_element(element, pseudo, &parent);
            let checked = CHECKED.fetch_add(1, Ordering::Relaxed) + 1;
            if demanded.as_ref() != Some(&eager) {
                let what = match &demanded {
                    Some(demanded) => crate::serialize::COMPUTED_PROPERTIES
                        .iter()
                        .find_map(|&name| {
                            let (a, b) = (
                                crate::serialize::computed_value(demanded, name),
                                crate::serialize::computed_value(&eager, name),
                            );
                            (a != b).then(|| format!("{name}: {a:?} against {b:?}"))
                        })
                        .unwrap_or_else(|| "a value no property serializes".to_owned()),
                    None => "none on demand".to_owned(),
                };
                differs(format!(
                    "{pseudo:?} of {} on demand differs from the cascade's: {what}",
                    named(document, element)
                ));
            }
            if checked.is_power_of_two() && checked >= 1024 {
                eprintln!(
                    "pseudo-element crosscheck: {checked} checked, {} differ",
                    DIFFERED.load(Ordering::Relaxed)
                );
            }
        }
        SKIPPED.with(|skipped| skipped.borrow_mut().clear());
    }

    fn named(document: &Document, element: NodeId) -> String {
        format!(
            "{element:?} ({:?} id={:?} class={:?})",
            document.tag(element),
            document.attr(element, "id"),
            document.attr(element, "class"),
        )
    }

    #[cfg(feature = "crosscheck")]
    thread_local! {
        /// The elements found styled otherwise on this thread since it
        /// was last taken ([`take_differed`]): a page's, where each page
        /// runs on a thread of its own (the WPT runner's).
        static THREAD_DIFFERED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    /// The elements found styled otherwise on this thread since the last
    /// call, and none from now.
    #[cfg(feature = "crosscheck")]
    pub(super) fn take_differed() -> u64 {
        THREAD_DIFFERED.with(|count| count.replace(0))
    }

    #[cfg(feature = "crosscheck")]
    static RESTYLES_CHECKED: AtomicU64 = AtomicU64::new(0);
    #[cfg(feature = "crosscheck")]
    static RESTYLES_DIFFERED: AtomicU64 = AtomicU64::new(0);

    /// A restyle narrowed to what `changes` reach, checked against a
    /// whole cascade of the document from the styles `before` it
    /// (2026-12-08, the lead's ruling on narrowing `:has()`'s reach):
    /// any element styled otherwise is a stale style, counted and
    /// printed, the first twenty whole. An element an animation acts on
    /// is not compared: the check's restyle runs without them, so as to
    /// start no transition twice.
    #[cfg(feature = "crosscheck")]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn against_everything(
        sheets: &Stylesheets,
        document: &Document,
        context: &CascadeContext<'_>,
        before: Styles,
        narrowed: &Styles,
        changes: &[Change],
        animated: &[NodeId],
        flushed: Option<&Styles>,
    ) {
        let mut skip: HashSet<NodeId> = animated.iter().copied().collect();
        if let Some(animations) = context.animations {
            skip.extend(animations.borrow().targets());
        }
        let quiet = CascadeContext {
            animations: None,
            ..*context
        };
        let root = document.root();
        // A whole cascade, not the restyle machinery again: restyling
        // every element by the same invalidation gave `:has()` the same
        // stale answers (2026-12-09: WPT's is-pseudo-containing-complex-
        // in-has failed 32 subtests while this said nothing differed).
        // The fonts' root and the containers' sizes are the restyle's.
        let _ = (changes, flushed);
        // The check's own work counts for nothing the tests measure.
        #[cfg(test)]
        let made = crate::rule_set::IN_FORCE_MADE.with(std::cell::Cell::get);
        let mut cascader = sheets.cascader(document, &quiet);
        cascader.root_font = before.root_font.clone();
        cascader.container_sizes = before.container_sizes.clone();
        let everything = cascader.cascade(Some(&before));
        #[cfg(test)]
        crate::rule_set::IN_FORCE_MADE.with(|count| count.set(made));
        let checked = RESTYLES_CHECKED.fetch_add(1, Ordering::Relaxed) + 1;
        let mut differ = 0;
        for node in document.shadow_including_subtree(root) {
            if skip.contains(&node) {
                continue;
            }
            let (a, b) = (narrowed.get(node), everything.get(node));
            let what = if a != b {
                match (a, b) {
                    (Some(a), Some(b)) => crate::serialize::COMPUTED_PROPERTIES
                        .iter()
                        .find_map(|&name| {
                            let (x, y) = (
                                crate::serialize::computed_value(a, name),
                                crate::serialize::computed_value(b, name),
                            );
                            (x != y).then(|| format!("{name}: {x:?} narrowed, {y:?} everywhere"))
                        })
                        .unwrap_or_else(|| "a value no property serializes".to_owned()),
                    (a, b) => format!(
                        "styled {} narrowed, {} everywhere",
                        a.is_some(),
                        b.is_some()
                    ),
                }
            } else if narrowed.pseudo_styles(node) != everything.pseudo_styles(node) {
                "its pseudo-elements".to_owned()
            } else {
                continue;
            };
            differ += 1;
            THREAD_DIFFERED.with(|count| count.set(count.get() + 1));
            let all = RESTYLES_DIFFERED.fetch_add(1, Ordering::Relaxed) + 1;
            if all <= 20 {
                eprintln!(
                    "restyle crosscheck: {} differs: {what}",
                    named(document, node)
                );
            }
        }
        if differ > 0 || checked.is_power_of_two() {
            eprintln!(
                "restyle crosscheck: {checked} restyles checked, {} elements differ",
                RESTYLES_DIFFERED.load(Ordering::Relaxed)
            );
        }
    }

    fn differs(line: String) {
        #[cfg(any(debug_assertions, fuzzing))]
        panic!("{line}");
        #[cfg(not(any(debug_assertions, fuzzing)))]
        if DIFFERED.fetch_add(1, Ordering::Relaxed) < 5 {
            eprintln!("pseudo-element crosscheck: {line}");
        }
    }

    #[cfg(all(test, feature = "crosscheck"))]
    mod tests {
        use super::*;

        #[test]
        fn a_planted_stale_has_answer_is_reported_and_a_true_one_is_not() {
            // 2026-12-09: the check once restyled every element through
            // the same invalidation, and so gave a stale `:has()` the same
            // answer. Styles computed before the element its search finds
            // was taken out, passed off as the restyle's, are reported;
            // a whole cascade's are not.
            let node =
                html::parse_document("<div id=scope class=green><p id=e class=e>x</p></div>")
                    .expect("parsed");
            let mut document = Document::from_node(&node);
            let sheets = Stylesheets::new(vec![
                css::parse_stylesheet("div { color: #808080 } .green:has(.e) { color: #008000 }")
                    .expect("valid"),
            ]);
            let context = CascadeContext::default();
            let stale = sheets.cascade(&document, &context);
            let find = |document: &Document, id: &str| {
                document
                    .subtree(document.root())
                    .find(|&n| document.attr(n, "id") == Some(id))
                    .expect("there")
            };
            let (scope, e) = (find(&document, "scope"), find(&document, "e"));
            document.remove_child(scope, e).expect("removed");
            let before = RESTYLES_DIFFERED.load(Ordering::Relaxed);
            against_everything(
                &sheets,
                &document,
                &context,
                stale.clone(),
                &stale,
                &[],
                &[],
                None,
            );
            assert!(
                RESTYLES_DIFFERED.load(Ordering::Relaxed) > before,
                "the stale answer was not reported"
            );
            let fresh = sheets.cascade(&document, &context);
            let before = RESTYLES_DIFFERED.load(Ordering::Relaxed);
            against_everything(&sheets, &document, &context, stale, &fresh, &[], &[], None);
            assert_eq!(RESTYLES_DIFFERED.load(Ordering::Relaxed), before);
        }
    }
}
