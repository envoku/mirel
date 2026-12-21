//! Font loading, text shaping, and glyph rasterization.
//!
//! Owns everything between "a string at a font size" and "alpha masks at
//! pixel positions": system font discovery (fontdb), shaping (rustybuzz),
//! and glyph outlines (ab_glyph). Consumers: `render` and `layout`
//! (inline layout / line breaking).
//!
//! **Kerning and ligatures (roadmap M8.2)** already happen, as of M1's
//! original [`FontStore::shape`] — not new work, just worth stating
//! plainly so it isn't re-discovered as a surprise or re-implemented by
//! accident: `shape`/`measure`'s shared `shape_raw` helper calls
//! `rustybuzz::shape(&face, &[], buffer)` with an *empty* features list,
//! which does not mean "no features" — it means "no additional
//! overrides on top of the shaping engine's own defaults." HarfBuzz's
//! (and rustybuzz's) OpenType shaper
//! applies a standard default feature set per script that includes
//! `kern`, `liga`, `clig`, and `calt` unless a caller explicitly
//! disables them (passing a `Feature` with value `0`), which this crate
//! never does. `font-feature-settings` (CSS, to add/remove specific
//! features beyond the defaults) is M21 scope, per that item's own note.

#![forbid(unsafe_code)]

mod breaks;
pub mod edit;
mod faces;
mod hyphenate;
mod transform;
mod web;
mod woff;
mod woff2;

pub use breaks::{BreakRules, Strictness, WordBreaking, grapheme_boundaries, line_breaks};
pub use faces::{
    FaceId, FaceRecord, FaceSlant, Font, FontRequest, MAX_CHOICES, SYNTHETIC_SKEW, Slant,
    is_private_use, named_families,
};
pub use hyphenate::{HyphenLimits, hyphenates, hyphenation_points};
pub use transform::{Case, Transform, ends_word, transform};
pub use web::{DocumentFaces, FaceRule, FaceState, MAX_FONT_BYTES, MAX_FONT_FACES, is_font};

use std::collections::HashMap;
use std::fmt;
use std::ops::Range;
use std::sync::{Arc, Mutex, RwLock};

use ab_glyph::{Font as _, Glyph, GlyphId, Point, PxScale, ScaleFont as _};
// Re-exported: `Script` is already part of this crate's own public API
// (`itemize`, `FontCollection::font_for`/`shape`), so a consumer like
// `render` can name it as `text::Script` without taking its own direct
// `unicode-script` dependency just to spell the type its glyph-mask
// cache key needs (M8.1 — see `render::SoftwareBackend`).
pub use unicode_script::Script;
use unicode_script::UnicodeScript;

/// Errors produced by font loading and shaping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontError {
    /// No usable system font was found.
    NoFontFound,
    /// The font data could not be parsed.
    InvalidFont,
}

impl fmt::Display for FontError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FontError::NoFontFound => write!(f, "no usable system font found"),
            FontError::InvalidFont => write!(f, "the font data could not be parsed"),
        }
    }
}

impl std::error::Error for FontError {}

/// A shaped glyph positioned relative to its text run's origin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShapedGlyph {
    /// Glyph id in the font's glyph table.
    pub glyph_id: u16,
    /// Horizontal offset from the run origin (pixels).
    pub x: f32,
    /// Vertical offset from the baseline; positive is downward (pixels).
    pub y: f32,
}

/// A rasterized glyph: 8-bit alpha coverage and placement metadata.
#[derive(Debug, Clone)]
pub struct GlyphMask {
    /// Mask width in pixels.
    pub width: u32,
    /// Mask height in pixels.
    pub height: u32,
    /// Horizontal offset of the mask's left edge from the pen (pixels).
    pub left: i32,
    /// Vertical offset of the mask's top edge from the baseline
    /// (pixels, positive down — negative for ascenders).
    pub top: i32,
    /// 8-bit alpha coverage, row-major.
    pub coverage: Vec<u8>,
}

impl GlyphMask {
    /// An empty mask (e.g. for blank glyphs).
    pub fn empty() -> Self {
        GlyphMask {
            width: 0,
            height: 0,
            left: 0,
            top: 0,
            coverage: Vec::new(),
        }
    }
}

/// A font's vertical metrics, scaled to CSS pixels for one font size
/// (roadmap M7.1: "line height = max of font metrics
/// (ascent+descent+leading v1)").
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontMetrics {
    /// Height above the baseline.
    pub ascent: f32,
    /// Height below the baseline (a positive value, even though the
    /// font file's own `descender` is conventionally negative).
    pub descent: f32,
    /// Extra inter-line spacing the font itself recommends (OpenType's
    /// `lineGap` / hhea table) — the "leading" in "ascent+descent+leading".
    pub line_gap: f32,
}

impl FontMetrics {
    /// The full line height these metrics imply: ascent + descent +
    /// line_gap.
    pub fn line_height(&self) -> f32 {
        self.ascent + self.descent + self.line_gap
    }
}

/// The most shaping plans a font keeps (M35.8): one for each direction,
/// script and language its text has come in, which a page of every
/// script on the web does not reach. Past it a plan is made for the
/// call and not kept.
pub const MAX_SHAPE_PLANS: usize = 64;

/// The face rustybuzz shapes with, borrowing the bytes it was parsed
/// from.
type ShapingFace<'a> = rustybuzz::Face<'a>;

self_cell::self_cell!(
    /// A font's bytes and the shaping face parsed from them, kept
    /// together for the font's life (M35.8): parsing the face, its tables
    /// of substitutions and positions among it, was a part of every
    /// call that shaped.
    struct KeptFace {
        owner: Arc<Vec<u8>>,
        #[covariant]
        dependent: ShapingFace,
    }
);

/// What shaping keeps of a font (M35.8): its face, and its plans by the
/// direction, script and language they were made for, each costlier to
/// make than shaping a word with it.
struct Shaping {
    face: KeptFace,
    plans: RwLock<Vec<(PlanKey, Arc<rustybuzz::ShapePlan>)>>,
}

/// What a shaping plan is made for: the direction, script and language,
/// and the number of the shaping options.
type PlanKey = (
    rustybuzz::Direction,
    Option<rustybuzz::Script>,
    Option<rustybuzz::Language>,
    u16,
);

/// Shaping options and their number in the registry: how a font's text
/// is shaped past the face ([`Font::shaping`]).
#[derive(Clone, Copy)]
pub(crate) struct Options<'a> {
    number: u16,
    options: &'a faces::ShapeOptions,
}

/// The face's own shaping.
static PLAIN: std::sync::LazyLock<faces::ShapeOptions> =
    std::sync::LazyLock::new(faces::ShapeOptions::default);

impl Options<'_> {
    fn plain() -> Options<'static> {
        Options {
            number: 0,
            options: &PLAIN,
        }
    }
}

/// A loaded font, ready for shaping and rasterization. Cloning shares
/// the face data (an `Arc`) rather than copying it.
#[derive(Clone)]
pub struct FontStore {
    /// Raw face data.
    raw: Arc<Vec<u8>>,
    /// The shaping face and plans, shared by the clones.
    shaping: Arc<Shaping>,
    /// Face index within `raw` (nonzero for font collections).
    index: u32,
    /// The face's units per em, cached for shaping.
    units_per_em: f32,
    /// Vertical metrics, in font units (scaled to pixels on demand —
    /// see [`FontStore::metrics`]).
    ascender_units: f32,
    descender_units: f32,
    line_gap_units: f32,
    /// The OS/2 table's x-height, in font units, when the font gives one.
    x_height_units: Option<f32>,
    /// The OS/2 table's cap height, in font units, when the font gives
    /// one.
    cap_height_units: Option<f32>,
    /// The `post` table's underline position, the top of the line above
    /// the baseline (negative below it), and thickness, in font units,
    /// when the font gives them.
    underline_units: Option<(f32, f32)>,
    /// Whether the `head` table's flags ask for whole pixels per em in
    /// all of the scaler's arithmetic (bit 3), which FreeType honours
    /// when it hints an advance (see [`FontStore::advance`]).
    integer_ppem: bool,
    /// The `BASE` table's hanging and ideographic baselines, above the
    /// alphabetic one, in font units, when it gives them.
    baselines: (Option<f32>, Option<f32>),
    /// The MATH table's constants, by [`MathConstant`], in font units
    /// (percentages for the percentages), when the font has the table.
    math: Option<Arc<[i16; MathConstant::COUNT]>>,
    /// ab_glyph handle for outline rasterization.
    glyph_font: ab_glyph::FontArc,
}

/// A constant of a font's OpenType MATH table that MathML layout reads
/// (MathML Core section 3, gap batch H, D77): [`FontStore::math_constant`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathConstant {
    AxisHeight,
    FractionNumeratorShiftUp,
    FractionNumeratorDisplayStyleShiftUp,
    FractionDenominatorShiftDown,
    FractionDenominatorDisplayStyleShiftDown,
    FractionNumeratorGapMin,
    FractionNumDisplayStyleGapMin,
    FractionDenominatorGapMin,
    FractionDenomDisplayStyleGapMin,
    FractionRuleThickness,
    SubscriptShiftDown,
    SubscriptTopMax,
    SubscriptBaselineDropMin,
    SuperscriptShiftUp,
    SuperscriptBottomMin,
    SuperscriptBaselineDropMax,
    SubSuperscriptGapMin,
    SuperscriptBottomMaxWithSubscript,
    SpaceAfterScript,
    UpperLimitGapMin,
    UpperLimitBaselineRiseMin,
    LowerLimitGapMin,
    LowerLimitBaselineDropMin,
    OverbarVerticalGap,
    UnderbarVerticalGap,
    RadicalVerticalGap,
    RadicalDisplayStyleVerticalGap,
    RadicalRuleThickness,
    RadicalExtraAscender,
    RadicalKernBeforeDegree,
    RadicalKernAfterDegree,
    /// A percentage of the radical's height.
    RadicalDegreeBottomRaisePercent,
}

impl MathConstant {
    const COUNT: usize = MathConstant::RadicalDegreeBottomRaisePercent as usize + 1;

    /// Whether the constant is a percentage rather than a length.
    fn is_percentage(self) -> bool {
        self == MathConstant::RadicalDegreeBottomRaisePercent
    }

    /// The constants this enum names, read from `table`'s.
    fn read(table: &ttf_parser::math::Constants<'_>) -> [i16; MathConstant::COUNT] {
        [
            table.axis_height().value,
            table.fraction_numerator_shift_up().value,
            table.fraction_numerator_display_style_shift_up().value,
            table.fraction_denominator_shift_down().value,
            table.fraction_denominator_display_style_shift_down().value,
            table.fraction_numerator_gap_min().value,
            table.fraction_num_display_style_gap_min().value,
            table.fraction_denominator_gap_min().value,
            table.fraction_denom_display_style_gap_min().value,
            table.fraction_rule_thickness().value,
            table.subscript_shift_down().value,
            table.subscript_top_max().value,
            table.subscript_baseline_drop_min().value,
            table.superscript_shift_up().value,
            table.superscript_bottom_min().value,
            table.superscript_baseline_drop_max().value,
            table.sub_superscript_gap_min().value,
            table.superscript_bottom_max_with_subscript().value,
            table.space_after_script().value,
            table.upper_limit_gap_min().value,
            table.upper_limit_baseline_rise_min().value,
            table.lower_limit_gap_min().value,
            table.lower_limit_baseline_drop_min().value,
            table.overbar_vertical_gap().value,
            table.underbar_vertical_gap().value,
            table.radical_vertical_gap().value,
            table.radical_display_style_vertical_gap().value,
            table.radical_rule_thickness().value,
            table.radical_extra_ascender().value,
            table.radical_kern_before_degree().value,
            table.radical_kern_after_degree().value,
            table.radical_degree_bottom_raise_percent(),
        ]
    }
}

impl fmt::Debug for FontStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontStore")
            .field("index", &self.index)
            .field("units_per_em", &self.units_per_em)
            .field("bytes", &self.raw.len())
            .finish()
    }
}

impl FontStore {
    /// Loads the best available system font.
    ///
    /// Tries a family fallback list ending in the generic `sans-serif`,
    /// so this succeeds on any platform with fonts installed. Returns
    /// [`FontError::NoFontFound`] when nothing usable is installed — never
    /// panics.
    pub fn new() -> Result<Self, FontError> {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        Self::query(&db, PRIMARY_FAMILIES)
    }

    /// Loads the best match for `family_names` (falling back to the
    /// generic `sans-serif`) out of an already-populated database —
    /// the shared plumbing behind [`FontStore::new`] and
    /// [`FontCollection::new`]'s per-script fallback queries (roadmap
    /// M8.1), which need to issue more than one query against the
    /// *same* loaded font set rather than re-scanning the system fonts
    /// per query.
    fn query(db: &fontdb::Database, family_names: &[&str]) -> Result<Self, FontError> {
        let Some(face_id) = face_of(db, family_names) else {
            return Err(FontError::NoFontFound);
        };

        match db.with_face_data(face_id, |data, index| {
            FontStore::from_bytes(data.to_vec(), index)
        }) {
            Some(result) => result,
            None => Err(FontError::NoFontFound),
        }
    }

    /// Loads a font from raw face data at `index`.
    pub fn from_bytes(data: Vec<u8>, index: u32) -> Result<Self, FontError> {
        let ttf = ttf_parser::Face::parse(&data, index).map_err(|_| FontError::InvalidFont)?;
        let units_per_em = ttf.units_per_em() as f32;
        if units_per_em <= 0.0 {
            return Err(FontError::InvalidFont);
        }
        // Read everything out of `ttf` before `data` moves into the `Arc`
        // below (`ttf` borrows it).
        //
        // Vertical metrics (M8.5, corrected by M17): the browsers' —
        // `hhea`'s ascender, descender and line gap, the OS/2 table's
        // typographic ones only when the font sets its USE_TYPO_METRICS
        // bit, or when `hhea` has none, and then the Windows ones —
        // which is the choice ttf_parser's `ascender`, `descender` and
        // `line_gap` make. M8.5 preferred the typographic metrics
        // whenever a font had them, on the belief that browsers do; the
        // reference browser does not, and M17's acceptance pages, text
        // laid out on both sides in one font, found the lines apart.
        // ttf_parser's descender is conventionally <= 0 (how far below
        // the baseline); `.max(0.0)` guards the (rare, malformed-font)
        // case where that doesn't hold, so `descent` stays a sane
        // non-negative "height" rather than silently subtracting space.
        let ascender_units = f32::from(ttf.ascender());
        let descender_units = (-f32::from(ttf.descender())).max(0.0);
        let line_gap_units = f32::from(ttf.line_gap()).max(0.0);
        let x_height_units = ttf.x_height().map(f32::from).filter(|x| *x > 0.0);
        let cap_height_units = ttf.capital_height().map(f32::from).filter(|x| *x > 0.0);
        let underline_units = ttf
            .underline_metrics()
            .map(|line| (f32::from(line.position), f32::from(line.thickness)))
            .filter(|(_, thickness)| *thickness > 0.0);
        let baselines = ttf
            .raw_face()
            .table(ttf_parser::Tag::from_bytes(b"BASE"))
            .map_or((None, None), |base| {
                (
                    base_coordinate(base, *b"hang"),
                    base_coordinate(base, *b"ideo"),
                )
            });
        let integer_ppem = ttf
            .raw_face()
            .table(ttf_parser::Tag::from_bytes(b"head"))
            .and_then(|head| head.get(16..18))
            .is_some_and(|flags| flags[1] & 0x08 != 0);
        let math = ttf
            .tables()
            .math
            .and_then(|math| math.constants)
            .map(|constants| Arc::new(MathConstant::read(&constants)));

        // The glyphs are drawn from the face `index` names too, the one
        // the metrics were read from: a collection's (`.ttc`) first is
        // another font.
        let glyph_font = ab_glyph::FontVec::try_from_vec_and_index(data.clone(), index)
            .map(ab_glyph::FontArc::from)
            .map_err(|_| FontError::InvalidFont)?;
        let raw = Arc::new(data);
        let face = KeptFace::try_new(raw.clone(), |bytes| {
            rustybuzz::Face::from_slice(bytes, index).ok_or(FontError::InvalidFont)
        })?;
        Ok(FontStore {
            raw,
            shaping: Arc::new(Shaping {
                face,
                plans: RwLock::new(Vec::new()),
            }),
            index,
            units_per_em,
            ascender_units,
            descender_units,
            line_gap_units,
            x_height_units,
            cap_height_units,
            underline_units,
            integer_ppem,
            baselines,
            math,
            glyph_font,
        })
    }

    /// The font's MATH table constant `constant` at `font_size_px`
    /// (OpenType's MATH table, MathML Core section 3; D77), in CSS
    /// pixels, or a percentage for the percentages among them; `None`
    /// when the font has no MATH table, for MathML's fallbacks.
    pub fn math_constant(&self, constant: MathConstant, font_size_px: f32) -> Option<f32> {
        let units = f32::from(self.math.as_ref()?[constant as usize]);
        Some(if constant.is_percentage() {
            units
        } else {
            units * font_size_px / self.units_per_em
        })
    }

    /// The x-height at `font_size_px`, the height of a lowercase `x`
    /// above the baseline (what CSS's `ex` is): the OS/2 table's figure
    /// when the font gives one, else the `x` glyph's own outline, else
    /// half the font size, the fallback css-values-4 allows when nothing
    /// better is known.
    pub fn x_height(&self, font_size_px: f32) -> f32 {
        if let Some(units) = self.x_height_units {
            return units * font_size_px / self.units_per_em;
        }
        let id = self.glyph_font.glyph_id('x');
        if id.0 != 0
            && let Some(outline) = self
                .glyph_font
                .outline_glyph(id.with_scale(px_scale(&self.glyph_font, font_size_px.max(0.0))))
        {
            // Outline coordinates grow downward, the baseline at zero.
            let top = -outline.px_bounds().min.y;
            if top.is_finite() && top > 0.0 {
                return top;
            }
        }
        font_size_px * 0.5
    }

    /// The cap height at `font_size_px` (what CSS's `cap` is): the OS/2
    /// table's figure when the font gives one, else the `H` glyph's
    /// outline, else the ascent, as Values 4 section 6.1.1 allows.
    pub fn cap_height(&self, font_size_px: f32) -> f32 {
        if let Some(units) = self.cap_height_units {
            return units * font_size_px / self.units_per_em;
        }
        let id = self.glyph_font.glyph_id('H');
        if id.0 != 0
            && let Some(outline) = self
                .glyph_font
                .outline_glyph(id.with_scale(px_scale(&self.glyph_font, font_size_px.max(0.0))))
        {
            let top = -outline.px_bounds().min.y;
            if top.is_finite() && top > 0.0 {
                return top;
            }
        }
        self.ascender_units * font_size_px / self.units_per_em
    }

    /// The advance of the water ideograph, U+6C34, at `font_size_px`
    /// (what CSS's `ic` is); the font size when the font has none.
    pub fn ic_advance(&self, font_size_px: f32) -> f32 {
        if !self.has_glyph('\u{6C34}') {
            return font_size_px;
        }
        let advance = self.measure("\u{6C34}", font_size_px);
        if advance > 0.0 { advance } else { font_size_px }
    }

    /// The advance of the digit zero at `font_size_px` (what CSS's `ch`
    /// is); half the font size when the font has no zero.
    pub fn zero_advance(&self, font_size_px: f32) -> f32 {
        let advance = self.measure("0", font_size_px);
        if advance > 0.0 {
            advance
        } else {
            font_size_px * 0.5
        }
    }

    /// The hanging baseline's height above the alphabetic one at
    /// `font_size_px`, by the font's `BASE` table; `None` when it gives
    /// none.
    pub fn hanging_baseline(&self, font_size_px: f32) -> Option<f32> {
        Some(self.baselines.0? * font_size_px / self.units_per_em)
    }

    /// The ideographic baseline's height above the alphabetic one at
    /// `font_size_px`, as [`FontStore::hanging_baseline`].
    pub fn ideographic_baseline(&self, font_size_px: f32) -> Option<f32> {
        Some(self.baselines.1? * font_size_px / self.units_per_em)
    }

    /// The ab_glyph handle, for glyph rasterization.
    pub fn glyph_font(&self) -> &ab_glyph::FontArc {
        &self.glyph_font
    }

    /// Whether the font has a glyph for `c`.
    pub fn has_glyph(&self, c: char) -> bool {
        self.glyph_font.glyph_id(c).0 != 0
    }

    /// The advance of `c`'s glyph at `font_size_px`, scaled from the
    /// font's units and not hinted: the figure the reference browser's
    /// font metrics hold, its "average character width" among them (gap
    /// batch H). `None` when the font has no glyph for `c`.
    pub fn unhinted_advance(&self, c: char, font_size_px: f32) -> Option<f32> {
        use ab_glyph::Font as _;
        let id = self.glyph_font.glyph_id(c);
        if id.0 == 0 {
            return None;
        }
        Some(self.glyph_font.h_advance_unscaled(id) * font_size_px / self.units_per_em)
    }

    /// The font's underline at `font_size_px` (M21.7): where its top is
    /// below the baseline, and how thick it is, unrounded; `None` when
    /// the font says nothing of it.
    pub fn underline(&self, font_size_px: f32) -> Option<(f32, f32)> {
        let scale = font_size_px / self.units_per_em;
        self.underline_units
            .map(|(position, thickness)| (-position * scale, thickness * scale))
    }

    /// This font's vertical metrics at `font_size_px` (roadmap M7.1),
    /// each rounded to a whole pixel, half up, as the reference browser
    /// rounds them (M17): a line of normal height is a whole number of
    /// pixels tall, and its baseline a whole number below its top.
    pub fn metrics(&self, font_size_px: f32) -> FontMetrics {
        let scale = font_size_px / self.units_per_em;
        let px = |units: f32| (units * scale + 0.5).floor();
        FontMetrics {
            ascent: px(self.ascender_units),
            descent: px(self.descender_units),
            line_gap: px(self.line_gap_units),
        }
    }

    /// Shapes `text` at `font_size_px`, returning glyphs positioned
    /// relative to the run origin (baseline at y = 0).
    ///
    /// Returns an empty vector if the face cannot be constructed — never
    /// panics on untrusted input.
    pub fn shape(&self, text: &str, font_size_px: f32) -> Vec<ShapedGlyph> {
        self.shape_with(text, font_size_px, Options::plain())
    }

    /// [`FontStore::shape`] with shaping options.
    fn shape_with(&self, text: &str, font_size_px: f32, options: Options<'_>) -> Vec<ShapedGlyph> {
        // The white space at the ends of a run in visual order stays at
        // its end whichever way the rest reads (D55: kept spaces after a
        // right-to-left word): each part shaped apart, side by side.
        let core = text.trim_matches(char::is_whitespace);
        if !core.is_empty() && core.len() < text.len() {
            let start = text.len() - text.trim_start_matches(char::is_whitespace).len();
            let parts = [&text[..start], core, &text[start + core.len()..]];
            let mut out = Vec::new();
            let mut pen_x = 0.0f32;
            for part in parts.into_iter().filter(|part| !part.is_empty()) {
                out.extend(
                    self.shape_run(part, font_size_px, options)
                        .into_iter()
                        .map(|g| ShapedGlyph {
                            x: g.x + pen_x,
                            ..g
                        }),
                );
                pen_x += self.measure_with(part, font_size_px, options);
            }
            return out;
        }
        self.shape_run(text, font_size_px, options)
    }

    /// [`FontStore::shape`] of one run, shaped whole.
    fn shape_run(&self, text: &str, font_size_px: f32, options: Options<'_>) -> Vec<ShapedGlyph> {
        let Some((face, shaped)) = self.shape_raw(text, options) else {
            return Vec::new();
        };
        let mut pen_x = 0.0_f32;
        let mut out = Vec::with_capacity(shaped.len());
        for (info, pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
            out.push(ShapedGlyph {
                glyph_id: info.glyph_id as u16,
                x: pen_x + whole_pixels(pos.x_offset, font_size_px, self.units_per_em),
                // harfbuzz y_offset is positive-up; we store positive-down.
                y: -whole_pixels(pos.y_offset, font_size_px, self.units_per_em),
            });
            pen_x += self.advance(face, info, pos, font_size_px);
        }
        out
    }

    /// `text`'s total advance width at `font_size_px` (roadmap M7.2) —
    /// everything [`FontStore::shape`] computes except the per-glyph
    /// positions `layout`'s word-measurement doesn't need. `0.0` if the
    /// face can't be constructed, same never-panics guarantee as `shape`.
    pub fn measure(&self, text: &str, font_size_px: f32) -> f32 {
        self.measure_with(text, font_size_px, Options::plain())
    }

    /// [`FontStore::measure`] with shaping options.
    fn measure_with(&self, text: &str, font_size_px: f32, options: Options<'_>) -> f32 {
        let Some((face, shaped)) = self.shape_raw(text, options) else {
            return 0.0;
        };
        shaped
            .glyph_infos()
            .iter()
            .zip(shaped.glyph_positions())
            .map(|(info, pos)| self.advance(face, info, pos, font_size_px))
            .sum()
    }

    /// `text`'s clusters as one shaping of it makes them, in logical
    /// order: each one's start in bytes, its advance at `font_size_px`,
    /// and whether the text may be broken before it and each side shaped
    /// apart to the same glyphs (HarfBuzz's unsafe-to-break flag unset on
    /// all its glyphs). A face that would not shape gives none.
    fn clusters_with(
        &self,
        text: &str,
        font_size_px: f32,
        options: Options<'_>,
    ) -> Vec<(usize, f32, bool)> {
        let Some((face, shaped)) = self.shape_raw(text, options) else {
            return Vec::new();
        };
        let mut clusters: std::collections::BTreeMap<usize, (f32, bool)> =
            std::collections::BTreeMap::new();
        for (info, pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
            let cluster = clusters.entry(info.cluster as usize).or_insert((0.0, true));
            cluster.0 += self.advance(face, info, pos, font_size_px);
            cluster.1 &= !info.unsafe_to_break();
        }
        clusters
            .into_iter()
            .map(|(start, (advance, safe))| (start, advance, safe))
            .collect()
    }

    /// Where a caret may stand in `text` at `font_size_px` (M15): the x
    /// of each character boundary, from the run's start, one more than
    /// there are characters, the first 0 and the last the run's advance.
    /// They come from the shaper's clusters: a cluster's advance is
    /// shared evenly among the characters it covers, a ligature's
    /// among the letters it joins. The characters are taken in logical
    /// order, left to right; a run the shaper lays out right to left is
    /// not placed as it is drawn until bidirectional text comes to
    /// editing (M42). All zeros past the first if the face cannot be
    /// constructed.
    pub fn caret_stops(&self, text: &str, font_size_px: f32) -> Vec<f32> {
        self.caret_stops_with(text, font_size_px, Options::plain())
    }

    /// [`FontStore::caret_stops`] with shaping options.
    fn caret_stops_with(&self, text: &str, font_size_px: f32, options: Options<'_>) -> Vec<f32> {
        let count = text.chars().count();
        let mut stops = Vec::with_capacity(count + 1);
        stops.push(0.0);
        if let Some((face, shaped)) = self.shape_raw(text, options) {
            let mut advances: std::collections::BTreeMap<usize, f32> =
                std::collections::BTreeMap::new();
            for (info, pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
                *advances.entry(info.cluster as usize).or_default() +=
                    self.advance(face, info, pos, font_size_px);
            }
            let starts: Vec<usize> = advances.keys().copied().collect();
            let mut x = 0.0f32;
            for (k, &start) in starts.iter().enumerate() {
                let end = starts.get(k + 1).copied().unwrap_or(text.len());
                let Some(covered) = text.get(start..end) else {
                    continue;
                };
                let chars = covered.chars().count();
                let share = advances[&start] / chars.max(1) as f32;
                for _ in 0..chars {
                    x += share;
                    stops.push(x);
                }
            }
        }
        // A face that would not shape, or clusters that did not cover
        // every character, leave the rest where the last one ended.
        let last = stops.last().copied().unwrap_or(0.0);
        stops.resize(count + 1, last);
        stops
    }

    /// Shared rustybuzz plumbing for [`FontStore::shape`] and
    /// [`FontStore::measure`] — font-unit positions, unscaled, with the
    /// face they were shaped in, whose own advances
    /// [`FontStore::advance`] reads. The face is the font's own, parsed
    /// once, and the plan the one kept for the text's direction, script
    /// and language (M35.8).
    fn shape_raw(
        &self,
        text: &str,
        options: Options<'_>,
    ) -> Option<(&rustybuzz::Face<'_>, rustybuzz::GlyphBuffer)> {
        let face = self.shaping.face.borrow_dependent();
        let mut buffer = rustybuzz::UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        if let Some(language) = &options.options.language {
            buffer.set_language(language.clone());
        }
        // The text is in visual order already; a run with no letter that
        // reads right to left, digits of an Arabic script among them, is
        // shaped left to right, so that its spaces stay where they are.
        if buffer.direction() == rustybuzz::Direction::RightToLeft
            && !text.chars().any(|c| {
                matches!(
                    unicode_bidi::bidi_class(c),
                    unicode_bidi::BidiClass::R | unicode_bidi::BidiClass::AL
                )
            })
        {
            buffer.set_direction(rustybuzz::Direction::LeftToRight);
        }
        let plan = self.plan(face, &buffer, options);
        let shaped = rustybuzz::shape_with_plan(face, &plan, buffer);
        Some((face, shaped))
    }

    /// The plan for `buffer`'s direction, script and language: the one
    /// kept, or one made and kept, up to [`MAX_SHAPE_PLANS`].
    fn plan(
        &self,
        face: &rustybuzz::Face<'_>,
        buffer: &rustybuzz::UnicodeBuffer,
        options: Options<'_>,
    ) -> Arc<rustybuzz::ShapePlan> {
        // The buffer says a script it could not guess is the unknown
        // one; the plan `rustybuzz::shape` makes then is made for none.
        let script = Some(buffer.script()).filter(|script| *script != rustybuzz::script::UNKNOWN);
        let key: PlanKey = (
            buffer.direction(),
            script,
            buffer.language(),
            options.number,
        );
        let plans = &self.shaping.plans;
        if let Ok(kept) = plans.read()
            && let Some((_, plan)) = kept.iter().find(|(made, _)| *made == key)
        {
            return plan.clone();
        }
        let plan = Arc::new(rustybuzz::ShapePlan::new(
            face,
            key.0,
            key.1,
            key.2.as_ref(),
            &options.options.features,
        ));
        if let Ok(mut kept) = plans.write()
            && kept.len() < MAX_SHAPE_PLANS
            && !kept.iter().any(|(made, _)| *made == key)
        {
            kept.push((key, plan.clone()));
        }
        plan
    }

    /// A shaped glyph's advance at `font_size_px`, as the reference
    /// browser takes it with no subpixel positioning (M17, the flexbox
    /// note's "Vertical metrics" and what follows it): the font's own
    /// advance for the glyph hinted as FreeType hints it, and the
    /// shaper's adjustment to it — kerning — scaled at the size and
    /// rounded to a whole pixel, half up. A glyph the shaper gives no
    /// advance, a mark, has none.
    fn advance(
        &self,
        face: &rustybuzz::Face<'_>,
        info: &rustybuzz::GlyphInfo,
        pos: &rustybuzz::GlyphPosition,
        font_size_px: f32,
    ) -> f32 {
        if pos.x_advance == 0 {
            return 0.0;
        }
        let own = face
            .glyph_hor_advance(ttf_parser::GlyphId(info.glyph_id as u16))
            .map_or(0, i32::from);
        self.hinted(own, font_size_px)
            + whole_pixels(pos.x_advance - own, font_size_px, self.units_per_em)
    }

    /// `units` of advance at `font_size_px` as FreeType's hinting gives
    /// it: scaled in its 26.6 fixed point (`FT_DivFix`, `FT_MulFix`) at
    /// the pixels per em — the size, or the size rounded to a whole
    /// pixel when the font asks for that — and rounded to a whole pixel
    /// (`FT_PIX_ROUND`). In 128 bits, the size held below a trillion
    /// pixels and a size that is not a number taken as none, so that no
    /// size overflows it.
    fn hinted(&self, units: i32, font_size_px: f32) -> f32 {
        let size = if self.integer_ppem {
            (font_size_px + 0.5).floor()
        } else {
            font_size_px
        };
        let size26 = (f64::from(size) * 64.0).round().clamp(0.0, 64e12) as i128;
        let upem = self.units_per_em as i128;
        let x_scale = ((size26 << 16) + upem / 2) / upem;
        let product = i128::from(units) * x_scale;
        let scaled = product.signum() * ((product.abs() + 0x8000) >> 16);
        ((scaled + 32) >> 6) as f32
    }
}

/// The horizontal coordinate of the baseline `tag` in a `BASE` table
/// (OpenType's), in font units: the Latin script's, else the default
/// script's, else the first script's. `None` for a table that does not
/// give it or does not parse.
fn base_coordinate(base: &[u8], tag: [u8; 4]) -> Option<f32> {
    let word = |at: usize| -> Option<usize> {
        Some(usize::from(u16::from_be_bytes(
            base.get(at..at + 2)?.try_into().ok()?,
        )))
    };
    let axis = word(4)?;
    if axis == 0 {
        return None;
    }
    let (tags, scripts) = (axis + word(axis)?, axis + word(axis + 2)?);
    if tags == axis || scripts == axis {
        return None;
    }
    let index = (0..word(tags)?)
        .find(|&n| base.get(tags + 2 + n * 4..tags + 6 + n * 4) == Some(&tag[..]))?;
    let count = word(scripts)?;
    let record = |n: usize| -> Option<(&[u8], usize)> {
        let at = scripts + 2 + n * 6;
        Some((base.get(at..at + 4)?, word(at + 4)?))
    };
    let script = [b"latn", b"DFLT"]
        .iter()
        .find_map(|want| (0..count).find_map(|n| record(n).filter(|(t, _)| t == *want)))
        .or_else(|| record(0).filter(|_| count > 0))?;
    let script = scripts + script.1;
    let values = word(script)?;
    if values == 0 {
        return None;
    }
    let values = script + values;
    if index >= word(values + 2)? {
        return None;
    }
    let coordinate = values + word(values + 4 + index * 2)?;
    let coordinate = base.get(coordinate + 2..coordinate + 4)?;
    Some(f32::from(i16::from_be_bytes(coordinate.try_into().ok()?)))
}

/// `units` of a font scaled to `font_size_px` and rounded to a whole
/// pixel, half up, as the reference browser places glyphs with no
/// subpixel positioning (M17). No units are no pixels at any size, an
/// infinite one included.
fn whole_pixels(units: i32, font_size_px: f32, units_per_em: f32) -> f32 {
    if units == 0 {
        return 0.0;
    }
    (units as f32 * font_size_px / units_per_em + 0.5).floor()
}

/// The most pixels one glyph mask may hold: a glyph drawn at a size
/// where a single letter is 4096 pixels on a side. Past it the glyph
/// is not drawn, rather than the mask's allocation (a 50,000-pixel
/// font asks for gigabytes per letter) taking the process down.
pub const MAX_MASK_PIXELS: u64 = 4096 * 4096;

/// `ab_glyph`'s scale for a font size of `size_px`. A font size is the
/// em, as the shaper's advances are scaled; `ab_glyph`'s `PxScale` is
/// instead the height from the descender to the ascender, which is
/// larger than the em in most fonts (2,384 units to DejaVu Sans's
/// 2,048), so given the font size as it is, every glyph would be drawn
/// that much smaller than the room its advance leaves it. A font whose
/// units per em `ab_glyph` cannot read, or whose height is not positive,
/// keeps the font size.
fn px_scale(font: &ab_glyph::FontArc, size_px: f32) -> PxScale {
    let height = font.height_unscaled();
    let scale = font
        .units_per_em()
        .map(|units_per_em| size_px * height / units_per_em)
        .filter(|scale| scale.is_finite() && *scale > 0.0)
        .unwrap_or(size_px);
    PxScale::from(scale)
}

/// Rasterizes one glyph of `font` at `size_px`, the em, into an alpha
/// mask, at the size the shaper's advances are measured at.
///
/// The mask is positioned relative to the baseline at the pen position
/// (`left`/`top` carry the placement offsets). Returns an empty mask for
/// blank or unoutlineable glyphs, for a size that is not a finite
/// positive number, and for a glyph larger than [`MAX_MASK_PIXELS`].
pub fn rasterize_glyph(font: &ab_glyph::FontArc, glyph_id: u16, size_px: f32) -> GlyphMask {
    if !size_px.is_finite() || size_px <= 0.0 {
        return GlyphMask::empty();
    }
    let glyph = Glyph {
        id: GlyphId(glyph_id),
        scale: px_scale(font, size_px),
        position: Point { x: 0.0, y: 0.0 },
    };
    let Some(outlined) = font.outline_glyph(glyph) else {
        return GlyphMask::empty();
    };

    let bounds = outlined.px_bounds();
    if !(bounds.min.x.is_finite()
        && bounds.min.y.is_finite()
        && bounds.max.x.is_finite()
        && bounds.max.y.is_finite())
    {
        return GlyphMask::empty();
    }
    // Bounds are measured in `f64` and `i64`: `as i32` would saturate
    // and then wrap in the subtraction for a glyph wider than two
    // billion pixels, which a hostile font size can ask for.
    let left_i64 = (bounds.min.x as f64).floor() as i64;
    let top_i64 = (bounds.min.y as f64).floor() as i64;
    let width_i64 = ((bounds.max.x as f64).ceil() as i64 - left_i64).max(0);
    let height_i64 = ((bounds.max.y as f64).ceil() as i64 - top_i64).max(0);
    if width_i64 == 0 || height_i64 == 0 || width_i64 * height_i64 > MAX_MASK_PIXELS as i64 {
        return GlyphMask::empty();
    }
    let (Ok(left), Ok(top)) = (i32::try_from(left_i64), i32::try_from(top_i64)) else {
        return GlyphMask::empty();
    };
    let (width, height) = (width_i64 as u32, height_i64 as u32);

    let mut coverage = vec![0u8; width as usize * height as usize];
    // draw() reports u32 coordinates RELATIVE to the glyph's bounding box
    // (not absolute), so reconstruct absolute positions via the bbox min
    // before indexing the mask.
    let min_x = bounds.min.x;
    let min_y = bounds.min.y;
    outlined.draw(|x, y, v| {
        let px = (x as f32 + min_x).floor() as i32 - left;
        let py = (y as f32 + min_y).floor() as i32 - top;
        if px >= 0 && py >= 0 && (px as u32) < width && (py as u32) < height {
            let idx = py as usize * width as usize + px as usize;
            let a = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            if a > coverage[idx] {
                coverage[idx] = a;
            }
        }
    });

    GlyphMask {
        width,
        height,
        left,
        top,
        coverage,
    }
}

/// One curve of a glyph's outline (M19): points in CSS pixels from the
/// pen position on the baseline, y down. The curves of a contour follow
/// one another, each starting where the one before it ends, and a
/// contour ends where it started; a curve that starts elsewhere begins
/// the next contour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Curve {
    /// A straight line.
    Line((f32, f32), (f32, f32)),
    /// A quadratic Bézier curve, its control point in the middle.
    Quad((f32, f32), (f32, f32), (f32, f32)),
    /// A cubic Bézier curve, its two control points in the middle.
    Cubic((f32, f32), (f32, f32), (f32, f32), (f32, f32)),
}

/// The outline of one glyph of `font` at `size_px`, the em, as curves
/// in pixels from the pen (M19): what a raster draws when the glyph is
/// transformed in a way a mask cannot be, scaled unevenly say. `None`
/// for a glyph without an outline, or a size that is not a finite
/// positive number.
pub fn glyph_outline(font: &ab_glyph::FontArc, glyph_id: u16, size_px: f32) -> Option<Vec<Curve>> {
    if !size_px.is_finite() || size_px <= 0.0 {
        return None;
    }
    let outline = font.outline(GlyphId(glyph_id))?;
    let factor = font.as_scaled(px_scale(font, size_px)).scale_factor();
    let (h, v) = (factor.horizontal, factor.vertical);
    if !(h.is_finite() && v.is_finite()) {
        return None;
    }
    let at = |p: Point| (p.x * h, -p.y * v);
    Some(
        outline
            .curves
            .iter()
            .map(|curve| match *curve {
                ab_glyph::OutlineCurve::Line(a, b) => Curve::Line(at(a), at(b)),
                ab_glyph::OutlineCurve::Quad(a, b, c) => Curve::Quad(at(a), at(b), at(c)),
                ab_glyph::OutlineCurve::Cubic(a, b, c, d) => {
                    Curve::Cubic(at(a), at(b), at(c), at(d))
                }
            })
            .collect(),
    )
}

/// Splits `text` into maximal same-script runs (roadmap M8.1's
/// "itemization into shape runs"), as byte-offset ranges into it — the
/// unit [`FontCollection`] dispatches to a per-script font.
///
/// "Same script" bends slightly for `Common`/`Inherited` characters
/// (spaces, digits, punctuation, combining marks): per standard text-
/// itemization practice (matching HarfBuzz/ICU's own run iterators),
/// these don't start a run of their own — they merge into whichever
/// run they're adjacent to, so e.g. a space or a run of Western digits
/// in the middle of a Han sentence doesn't get split off into its own
/// `Common`-tagged run that would otherwise ping-pong font selection
/// back to the primary font mid-sentence. A run that's *entirely*
/// `Common`/`Inherited` (no strong-script character anywhere in it,
/// e.g. a lone "123") stays tagged `Common` — [`fallback_families_for`]
/// has no entry for it, so it resolves to the primary font, same as
/// today's one-font behavior.
pub fn itemize(text: &str) -> Vec<(Range<usize>, Script)> {
    let mut runs = Vec::new();
    for_each_run(text, |range, script| runs.push((range, script)));
    runs
}

/// Calls `run` with each of `text`'s runs as [`itemize`] splits it, in
/// order, without making a list of them (M35.8): what measuring a word
/// and finding its line's metrics do for every word.
fn for_each_run(text: &str, mut run: impl FnMut(Range<usize>, Script)) {
    let mut run_start = 0usize;
    let mut run_script = Script::Common;

    for (idx, ch) in text.char_indices() {
        let s = ch.script();
        if idx == 0 {
            run_script = s;
            continue;
        }
        // A so-far-unclaimed `Common` run accepts *any* real script
        // next (there's nothing for it to conflict with yet) — not
        // just another `Common`/`Inherited` character — which is what
        // lets a real script arriving after leading digits/punctuation
        // retroactively claim the run below, instead of splitting off
        // what's seen so far into a separate, pointless `Common` run.
        if s == run_script
            || s == Script::Common
            || s == Script::Inherited
            || run_script == Script::Common
        {
            if run_script == Script::Common && s != Script::Common && s != Script::Inherited {
                run_script = s;
            }
            continue;
        }
        run(run_start..idx, run_script);
        run_start = idx;
        run_script = s;
    }
    if !text.is_empty() {
        run(run_start..text.len(), run_script);
    }
}

/// Per-script system family names to try before falling back to the
/// primary font (roadmap M8.1). `None` means "use the primary font,
/// unchanged from before M8.1" — right for every script this engine
/// doesn't have a specific, system-realistic family list for, which is
/// most of them: ordinary system UI fonts (the ones [`FontStore::new`]
/// already finds) tend to cover Latin/Cyrillic/Greek and plenty more
/// well enough that a separate query would just find the same font
/// again.
///
/// Scope cut (M8.1 "v1", matching the roadmap item's own "Latin → CJK"
/// framing): only Han/Hiragana/Katakana/Hangul get a real fallback
/// list here — the concrete scenario the roadmap names, and the one
/// most likely to actually matter (a Latin-oriented primary font with
/// no CJK glyphs at all, vs. most other non-Latin scripts where the
/// primary font at least has *some* partial, if imperfect, coverage).
/// Extending this to Arabic, Devanagari, Thai, etc. is the same
/// mechanism — just more entries — once there's a concrete reason
/// (and a system to test family-name choices against) to tune lists
/// for them.
fn fallback_families_for(script: Script) -> Option<&'static [&'static str]> {
    match script {
        Script::Han => Some(&[
            "Microsoft YaHei",
            "SimSun",
            "PingFang SC",
            "Noto Sans CJK SC",
            "Noto Sans SC",
            "Noto Sans CJK",
        ]),
        Script::Hiragana | Script::Katakana => Some(&[
            "Yu Gothic",
            "MS Gothic",
            "Hiragino Sans",
            "Noto Sans CJK JP",
            "Noto Sans JP",
            "Noto Sans CJK",
        ]),
        Script::Hangul => Some(&[
            "Malgun Gothic",
            "Apple SD Gothic Neo",
            "Noto Sans CJK KR",
            "Noto Sans KR",
            "Noto Sans CJK",
        ]),
        _ => None,
    }
}

/// The best match for `family_names` (falling back to the generic
/// `sans-serif`) in an already-populated database, if any.
fn face_of(db: &fontdb::Database, family_names: &[&str]) -> Option<fontdb::ID> {
    let families: Vec<fontdb::Family> = family_names
        .iter()
        .copied()
        .map(fontdb::Family::Name)
        .chain([fontdb::Family::SansSerif])
        .collect();
    db.query(&fontdb::Query {
        families: &families,
        weight: fontdb::Weight::NORMAL,
        style: fontdb::Style::Normal,
        stretch: fontdb::Stretch::Normal,
    })
}

/// A script's fallback font (M8.1): its face found in the system's
/// database when the collection is made, its file read when a text of
/// the script first needs it (M34). Each renderer process makes a
/// collection of its own, and the fallbacks, some 60 MB on Windows (the
/// CJK fonts), were read into every one for pages that never use them.
/// Scripts whose fallback is the same face share it.
struct Fallback {
    path: std::path::PathBuf,
    index: u32,
    font: std::sync::OnceLock<Option<FontStore>>,
}

impl Fallback {
    /// The font, read the first time it is asked for; `None` for a file
    /// gone or not a font.
    fn font(&self) -> Option<&FontStore> {
        self.font
            .get_or_init(|| {
                let data = std::fs::read(&self.path).ok()?;
                FontStore::from_bytes(data, self.index).ok()
            })
            .as_ref()
    }
}

/// A primary font plus resolved per-script fallback fonts (roadmap
/// M8.1) — e.g. a Latin-oriented primary font paired with a
/// CJK-capable fallback, each queried from the same loaded `fontdb`
/// database once at construction (not re-scanning system fonts per
/// script). The fallbacks' faces are resolved then, and their files read
/// when first needed ([`Fallback`]), shared by the collection's clones.
///
/// A system missing every family in a script's fallback list is not an
/// error — [`FontCollection::font_for`] just returns the primary font
/// for that script, same as if M8.1 didn't exist; this mirrors
/// `FontStore::shape`'s own "never panics on what it can't do" stance.
#[derive(Clone)]
pub struct FontCollection {
    primary: FontStore,
    fallbacks: HashMap<Script, Arc<Fallback>>,
    /// The faces chosen by the font properties (D53), the fallbacks
    /// among them, shared by the collection's clones.
    faces: Arc<faces::Faces>,
    /// A document's faces over the system's (D54), when this is the
    /// collection a document measures with.
    document: Option<Arc<DocumentFaces>>,
    /// The widths [`FontCollection::measure`] has given, shared by the
    /// collection's clones, in [`MEASURE_SHARDS`] parts by text, each
    /// behind its own lock.
    measures: Arc<[Mutex<Measures>]>,
    /// The primary font's file and face, when it was read from one: what
    /// [`FontCollection::files`] gives.
    primary_file: Option<(std::path::PathBuf, u32)>,
}

/// The scripts a collection has fallbacks for, in the order
/// [`FontFiles`] numbers them.
const FALLBACK_SCRIPTS: [Script; 4] = [
    Script::Han,
    Script::Hiragana,
    Script::Katakana,
    Script::Hangul,
];

/// The families the primary font is the first of found.
const PRIMARY_FAMILIES: &[&str] = &["Segoe UI", "DejaVu Sans", "Helvetica", "Arial"];

/// The files a collection's fonts are in (M35.6): what a process that
/// scanned the system's fonts gives another, which reads those files
/// alone rather than scanning the system's again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontFiles {
    /// The primary font's file and face index.
    pub primary: (String, u32),
    /// Each fallback's script, by its place among the scripts with
    /// fallbacks, and its file and face index.
    pub fallbacks: Vec<(u8, (String, u32))>,
    /// The system's faces, which a font's properties choose among (D53).
    pub faces: Vec<FaceRecord>,
}

/// The file and face index of the face `id` of `db`, when it is in one.
fn file_of(db: &fontdb::Database, id: fontdb::ID) -> Option<(std::path::PathBuf, u32)> {
    match db.face_source(id)? {
        (fontdb::Source::File(path), index) => Some((path, index)),
        (fontdb::Source::SharedFile(path, _), index) => Some((path, index)),
        _ => None,
    }
}

/// The fallbacks of `files`, each script's, handed out as faces of
/// `faces`, those of one face shared.
fn fallbacks_of(
    faces: &faces::Faces,
    files: impl Iterator<Item = (Script, std::path::PathBuf, u32)>,
) -> HashMap<Script, Arc<Fallback>> {
    let mut fallbacks = HashMap::new();
    for (script, path, index) in files {
        if let Some(fallback) = faces.loaded(faces.handed_out(path, index)) {
            fallbacks.insert(script, fallback);
        }
    }
    fallbacks
}

/// The most widths a collection keeps: a few megabytes of words. Past
/// it they are dropped and measured again as they are asked for, a
/// shard's at a time.
pub const MAX_MEASURES: usize = 1 << 16;

/// How many parts the kept widths are in, each with its own lock, so
/// that threads measuring different words do not wait on one lock
/// (M35.8, M35.3).
pub const MEASURE_SHARDS: usize = 16;

/// The kept widths' parts, empty.
fn no_measures() -> Arc<[Mutex<Measures>]> {
    (0..MEASURE_SHARDS)
        .map(|_| Mutex::new(Measures::default()))
        .collect()
}

/// A width's key beside its text: the chain, the face and the font
/// size.
fn measure_key(font: Font, size: u32) -> u128 {
    u128::from(font.chain) << 64 | u128::from(font.face.0) << 32 | u128::from(size)
}

/// The shard `text` at `size` is kept in: an FNV-1a hash of both.
fn shard_of(size: u32, text: &str) -> usize {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in size.to_le_bytes().iter().chain(text.as_bytes()) {
        hash = (hash ^ u32::from(*byte)).wrapping_mul(0x0100_0193);
    }
    hash as usize % MEASURE_SHARDS
}

/// [`FontCollection::measure`]'s widths by font size, then text (M35.8,
/// measured at M25.3: a word shaped again is about 25us, and a layout
/// asks for every word it lays out, the same words at every pass).
#[derive(Default)]
struct Measures {
    by_size: HashMap<u128, HashMap<Box<str>, f32>>,
    count: usize,
}

impl Measures {
    /// The width of `text` by `size`, a [`measure_key`].
    fn get(&self, size: u128, text: &str) -> Option<f32> {
        self.by_size.get(&size)?.get(text).copied()
    }

    /// Keeps `width`, all of the shard's dropped first when it has as
    /// many as a shard keeps.
    fn keep(&mut self, size: u128, text: &str, width: f32) {
        if self.count >= MAX_MEASURES / MEASURE_SHARDS {
            *self = Measures::default();
        }
        self.count += 1;
        self.by_size
            .entry(size)
            .or_default()
            .insert(text.into(), width);
    }
}

/// The system's fonts, once scanned ([`FontCollection::system`]).
static SYSTEM: std::sync::OnceLock<Result<FontCollection, FontError>> = std::sync::OnceLock::new();

impl FontCollection {
    /// Forgets the widths kept (M35.5): an idle renderer's trim; they
    /// are measured again as they are asked for.
    pub fn clear_measures(&self) {
        for shard in self.measures.iter() {
            *shard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Measures::default();
        }
    }

    /// A collection of one font, from its face data, with no per-script
    /// fallbacks: what a test wants, so that it measures and draws the
    /// same font on every machine rather than whichever system font
    /// [`FontCollection::new`] finds there.
    pub fn from_bytes(data: Vec<u8>, index: u32) -> Result<Self, FontError> {
        let style = faces::style_of(&data, index);
        Ok(FontCollection {
            primary: FontStore::from_bytes(data, index)?,
            fallbacks: HashMap::new(),
            faces: Arc::new(faces::Faces::new(None, None, style)),
            document: None,
            measures: no_measures(),
            primary_file: None,
        })
    }

    /// [`FontCollection::from_bytes`] with `monospace`'s face data the
    /// face of the `monospace` generic family: the tests' collection, its
    /// fixed-width text in a fixed-width font as a browser's is.
    #[doc(hidden)]
    pub fn from_bytes_with_monospace(
        data: Vec<u8>,
        index: u32,
        monospace: Vec<u8>,
    ) -> Result<Self, FontError> {
        let mut collection = Self::from_bytes(data, index)?;
        let face = FontStore::from_bytes(monospace, 0)?;
        Arc::get_mut(&mut collection.faces)
            .expect("a new collection's faces are its own")
            .keep_monospace(face);
        Ok(collection)
    }

    /// The files its fonts are in, for another process to read rather
    /// than scan the system's fonts (M35.6): `None` for a collection made
    /// from bytes, or one whose files are not named in Unicode.
    pub fn files(&self) -> Option<FontFiles> {
        let named = |path: &std::path::Path, index: u32| Some((path.to_str()?.to_owned(), index));
        let (path, index) = self.primary_file.as_ref()?;
        let mut fallbacks = Vec::new();
        for (place, script) in (0u8..).zip(FALLBACK_SCRIPTS) {
            if let Some(fallback) = self.fallbacks.get(&script) {
                fallbacks.push((place, named(&fallback.path, fallback.index)?));
            }
        }
        Some(FontFiles {
            primary: named(path, *index)?,
            fallbacks,
            faces: self.faces.records(),
        })
    }

    /// The collection whose fonts are in `files`, which another process
    /// found (M35.6): the primary font read now, the fallbacks when first
    /// needed, as [`FontCollection::new`]'s are.
    pub fn from_files(files: &FontFiles) -> Result<Self, FontError> {
        let (path, index) = &files.primary;
        let data = std::fs::read(path).map_err(|_| FontError::NoFontFound)?;
        let style = faces::style_of(&data, *index);
        let primary = FontStore::from_bytes(data, *index)?;
        let primary_file = (std::path::PathBuf::from(path), *index);
        let db = (!files.faces.is_empty()).then(|| faces::Faces::database_of(&files.faces));
        let faces = faces::Faces::new(db, Some(primary_file.clone()), style);
        let fallbacks = fallbacks_of(
            &faces,
            files.fallbacks.iter().filter_map(|(place, (path, index))| {
                let script = *FALLBACK_SCRIPTS.get(usize::from(*place))?;
                Some((script, std::path::PathBuf::from(path), *index))
            }),
        );
        Ok(FontCollection {
            primary,
            fallbacks,
            faces: Arc::new(faces),
            document: None,
            measures: no_measures(),
            primary_file: Some(primary_file),
        })
    }

    /// The system's fonts, scanned once a process (M35.6): the first
    /// call scans them, or waits for the scan [`FontCollection::scan_system`]
    /// began; the calls after share what it found.
    pub fn system() -> Result<Self, FontError> {
        SYSTEM.get_or_init(FontCollection::new).clone()
    }

    /// Begins the scan of the system's fonts on a thread of its own, for
    /// [`FontCollection::system`] to find done, or under way, when a
    /// process first needs them (M35.6).
    pub fn scan_system() {
        if SYSTEM.get().is_none() {
            let _ = std::thread::Builder::new()
                .name("fonts".to_owned())
                .spawn(|| drop(FontCollection::system()));
        }
    }

    /// Loads the primary font (same search as [`FontStore::new`]) plus
    /// whatever per-script fallbacks are available on this system.
    pub fn new() -> Result<Self, FontError> {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        let primary = FontStore::query(&db, PRIMARY_FAMILIES)?;
        let primary_id = face_of(&db, PRIMARY_FAMILIES);
        let primary_file = primary_id.and_then(|id| file_of(&db, id));
        let style = primary_id
            .and_then(|id| db.face(id))
            .map_or((400, false), |face| {
                (face.weight.0, face.style != fontdb::Style::Normal)
            });
        let files: Vec<_> = FALLBACK_SCRIPTS
            .into_iter()
            .filter_map(|script| {
                let families = fallback_families_for(script)?;
                let (path, index) = file_of(&db, face_of(&db, families)?)?;
                Some((script, path, index))
            })
            .collect();
        let faces = faces::Faces::new(Some(db), primary_file.clone(), style);
        let fallbacks = fallbacks_of(&faces, files.into_iter());
        Ok(FontCollection {
            primary,
            fallbacks,
            faces: Arc::new(faces),
            document: None,
            measures: no_measures(),
            primary_file,
        })
    }

    /// The font every script used before M8.1, and still the font for
    /// any script with no resolved fallback.
    pub fn primary(&self) -> &FontStore {
        &self.primary
    }

    /// The best available font for `script`: a resolved fallback
    /// (M8.1) if this system has one, else the primary font.
    pub fn font_for(&self, script: Script) -> &FontStore {
        self.fallbacks
            .get(&script)
            .and_then(|fallback| fallback.font())
            .unwrap_or(&self.primary)
    }

    /// The font CSS's matching chooses for `request` (D53).
    pub fn font(&self, request: &FontRequest<'_>) -> Font {
        let mut font = match &self.document {
            Some(document) => self.document_font(document, request),
            None => self.faces.choose(request),
        };
        let shaping = self.faces.shaping(request);
        if shaping != 0 {
            let links = self
                .faces
                .links(font.chain)
                .unwrap_or_else(|| Arc::from([]));
            font.chain = self.faces.chain(links, shaping);
        }
        font
    }

    /// Calls `with` with `font`'s shaping options.
    fn with_options<R>(&self, font: Font, with: impl FnOnce(Options<'_>) -> R) -> R {
        let number = self.faces.chain_shaping(font.chain);
        match self.faces.shaping_options(number) {
            Some(options) => with(Options {
                number,
                options: &options,
            }),
            None => with(Options::plain()),
        }
    }

    /// The face handed out as `id`: the primary font for 0, for one
    /// whose file is gone, and for a number never handed out.
    pub fn face(&self, id: FaceId) -> FaceRef<'_> {
        FaceRef {
            primary: &self.primary,
            loaded: self.faces.loaded(id),
        }
    }

    /// The face `font`'s text of `script` is in, and its number: the
    /// script's fallback where it has one, else the font's face.
    pub fn face_for(&self, font: Font, script: Script) -> (FaceId, FaceRef<'_>) {
        if let Some(fallback) = self.fallbacks.get(&script)
            && fallback.font().is_some()
        {
            let id = self.faces.id_of(fallback);
            return (
                id,
                FaceRef {
                    primary: &self.primary,
                    loaded: Some(fallback.clone()),
                },
            );
        }
        (font.face, self.face(font.face))
    }

    /// Calls `run` with each run of `text` in one face, in order, and
    /// the face: a code point a face of `font`'s chain covers and has
    /// is in that face (`unicode-range`, CSS Fonts 4 section 5.2), the
    /// rest in [`FontCollection::face_for`]'s by script. A chain's face
    /// not had yet is asked for when a code point needs it.
    fn for_each_face_run(
        &self,
        font: Font,
        text: &str,
        mut run: impl FnMut(Range<usize>, FaceId, FaceRef<'_>),
    ) {
        let Some(links) = self.chain_of(font) else {
            for_each_run(text, |range, script| {
                let (id, face) = self.face_for(font, script);
                run(range, id, face);
            });
            return;
        };
        let pick = |c: char| -> Option<Font> {
            for link in links.iter().filter(|link| link.covers(c)) {
                match link.font {
                    Some(face) if self.face(face.face).has_glyph(c) => return Some(face),
                    Some(_) => {}
                    None => {
                        if let Some(document) = &self.document {
                            document.want(link.pending);
                        }
                    }
                }
            }
            None
        };
        let mut flush = |range: Range<usize>, chosen: Option<Font>| match chosen {
            Some(face) => run(range, face.face, self.face(face.face)),
            None => for_each_run(&text[range.clone()], |sub, script| {
                let (id, face) = self.face_for(font, script);
                run(sub.start + range.start..sub.end + range.start, id, face);
            }),
        };
        let mut start = 0;
        let mut current = None;
        for (i, c) in text.char_indices() {
            let chosen = pick(c);
            match current {
                Some(previous) if previous == chosen => {}
                Some(previous) => {
                    flush(start..i, previous);
                    start = i;
                    current = Some(chosen);
                }
                None => current = Some(chosen),
            }
        }
        if let Some(previous) = current {
            flush(start..text.len(), previous);
        }
    }

    /// `text`'s total advance width at `font_size_px`, itemizing it
    /// into per-script runs (M8.1) and measuring each with
    /// [`FontCollection::font_for`]'s pick rather than always the
    /// primary font — the fallback-aware counterpart to
    /// [`FontStore::measure`], and what [`layout`][crate] should call
    /// instead of it so a CJK word's measured width (and therefore
    /// line-wrapping) reflects the font it'll actually be shown in.
    /// Each width is kept, up to [`MAX_MEASURES`] of them, and given again
    /// without shaping when the same text is asked for at the same size.
    pub fn measure(&self, text: &str, font_size_px: f32) -> f32 {
        self.measure_in(Font::default(), text, font_size_px)
    }

    /// [`FontCollection::measure`] in `font` (D53). A made-up bold or
    /// slant leaves the advances as they are.
    pub fn measure_in(&self, font: Font, text: &str, font_size_px: f32) -> f32 {
        let size = font_size_px.to_bits();
        let key = measure_key(font, size);
        let shard = &self.measures[shard_of(size, text)];
        let kept = shard
            .lock()
            .ok()
            .and_then(|measures| measures.get(key, text));
        if let Some(width) = kept {
            return width;
        }
        let mut width = 0.0;
        self.with_options(font, |options| {
            self.for_each_face_run(font, text, |range, _, face| {
                width += face.measure_with(&text[range], font_size_px, options);
            });
        });
        if let Ok(mut measures) = shard.lock() {
            measures.keep(key, text, width);
        }
        width
    }

    /// `text`'s widths in `font` measured once (2026-11-21): the width of
    /// any piece of it, in O(log n), that [`FontCollection::measure_in`]
    /// of that piece alone gives, wherever the piece may be shaped apart
    /// to the same glyphs, and `None` elsewhere ([`Widths::of`]). What a
    /// line breaker measures of a long word, cut a line at a time, is
    /// then linear in the word, not quadratic.
    pub fn widths_in(&self, font: Font, text: &str, font_size_px: f32) -> Widths {
        let mut widths = Widths {
            len: text.len(),
            ..Widths::default()
        };
        let mut x = 0.0f32;
        let mut anchors_before = 0u32;
        self.with_options(font, |options| {
            self.for_each_face_run(font, text, |range, _, face| {
                let run = &text[range.clone()];
                // The run's anchors, the characters that settle a piece's
                // script and direction as the whole run's: a letter of a
                // script of its own, strong in its direction. A piece
                // that holds none of the run's is itemized and shaped
                // otherwise (its punctuation, spaces and digits take the
                // script after them), and is measured whole.
                let anchors: Vec<usize> = run
                    .char_indices()
                    .filter(|&(_, c)| is_anchor(c))
                    .map(|(i, _)| range.start + i)
                    .collect();
                // A run of no script of its own is itemized the same whole
                // or in pieces.
                let own = run
                    .chars()
                    .any(|c| !matches!(c.script(), Script::Common | Script::Inherited));
                let anchored_from = |at: usize| !own || anchors.last().is_some_and(|&a| a >= at);
                let anchored_before = |at: usize| !own || anchors.first().is_some_and(|&a| a < at);
                let index = u32::try_from(widths.own.len()).unwrap_or(u32::MAX);
                widths.own.push(own);
                for (start, advance, safe) in face.clusters_with(run, font_size_px, options) {
                    let at = range.start + start;
                    let mut flags = 0u8;
                    if at == range.start {
                        // A run's own start, shaped apart in any case: a
                        // piece may end here, the run before whole in it.
                        flags |= Widths::ENDS;
                        if anchored_from(at) {
                            flags |= Widths::STARTS;
                        }
                    } else if safe {
                        if anchored_from(at) {
                            flags |= Widths::STARTS;
                        }
                        if anchored_before(at) {
                            flags |= Widths::ENDS;
                        }
                    }
                    widths.at.push(at);
                    widths.x.push(x);
                    widths.flags.push(flags);
                    widths.run.push(index);
                    let within = anchors.partition_point(|&a| a < at);
                    widths
                        .anchors
                        .push(anchors_before + u32::try_from(within).unwrap_or(u32::MAX));
                    x += advance;
                }
                anchors_before += u32::try_from(anchors.len()).unwrap_or(u32::MAX);
            });
        });
        widths.at.push(text.len());
        widths.x.push(x);
        widths.flags.push(Widths::STARTS | Widths::ENDS);
        widths.run.push(u32::MAX);
        widths.anchors.push(anchors_before);
        widths
    }

    /// The primary font's x-height at `font_size_px` (see
    /// [`FontStore::x_height`]).
    pub fn x_height(&self, font_size_px: f32) -> f32 {
        self.primary().x_height(font_size_px)
    }

    /// The primary font's underline at `font_size_px` (see
    /// [`FontStore::underline`]).
    pub fn underline(&self, font_size_px: f32) -> Option<(f32, f32)> {
        self.primary().underline(font_size_px)
    }

    /// The primary font's advance for the digit zero at `font_size_px`
    /// (see [`FontStore::zero_advance`]).
    pub fn zero_advance(&self, font_size_px: f32) -> f32 {
        self.primary().zero_advance(font_size_px)
    }

    /// The advance of the digit zero at `font_size_px` in the font CSS's
    /// matching chooses for `families` (CSS Values 4's `ch`); the
    /// primary font's for none.
    pub fn zero_advance_in(&self, font_size_px: f32, families: &str) -> f32 {
        if families.is_empty() {
            return self.zero_advance(font_size_px);
        }
        let font = self.font(&FontRequest {
            families,
            ..FontRequest::default()
        });
        let advance = self.measure_in(font, "0", font_size_px);
        if advance > 0.0 {
            advance
        } else {
            font_size_px * 0.5
        }
    }

    /// The unhinted advance of `c` at `font_size_px` in the face `font`
    /// draws it in, a web font's chain's or a fallback's as the text's
    /// (see [`FontStore::unhinted_advance`]).
    pub fn unhinted_advance_in(&self, font: Font, c: char, font_size_px: f32) -> Option<f32> {
        let mut buffer = [0; 4];
        let text: &str = c.encode_utf8(&mut buffer);
        let mut advance = None;
        self.for_each_face_run(font, text, |_, _, face| {
            advance = advance.or_else(|| face.unhinted_advance(c, font_size_px));
        });
        advance
    }

    /// The line-height-relevant metrics across *every* script actually
    /// present in `text` at `font_size_px` (M8.1) — the max
    /// ascent/descent/line-gap over each per-script font `text`'s
    /// content dispatches to, extending `layout::inline::flush_line`'s
    /// existing "shared baseline sits at the tallest metrics on the
    /// line" rule (M7.4) to mixed scripts/fonts, not just mixed sizes.
    /// Matters even for a single-script word: today, *every* word's
    /// line-height contribution comes from the one primary font
    /// regardless of its own script, which is already subtly wrong for
    /// e.g. a Han word if a resolved CJK fallback's vertical metrics
    /// differ from the Latin primary font's — this is what fixes that,
    /// not just the literal mixed-script-in-one-word case.
    ///
    /// Zeroed metrics for empty `text` — matching `flush_line`'s own
    /// zero-initialized fold starting point, so composing this via
    /// `.max()` across words never needs a special empty case.
    pub fn metrics_for_text(&self, text: &str, font_size_px: f32) -> FontMetrics {
        self.metrics_in(Font::default(), text, font_size_px)
    }

    /// [`FontCollection::metrics_for_text`] in `font` (D53).
    pub fn metrics_in(&self, font: Font, text: &str, font_size_px: f32) -> FontMetrics {
        let mut metrics = FontMetrics {
            ascent: 0.0,
            descent: 0.0,
            line_gap: 0.0,
        };
        self.for_each_face_run(font, text, |_, _, face| {
            let m = face.metrics(font_size_px);
            metrics = FontMetrics {
                ascent: metrics.ascent.max(m.ascent),
                descent: metrics.descent.max(m.descent),
                line_gap: metrics.line_gap.max(m.line_gap),
            };
        });
        metrics
    }

    /// Shapes `text` at `font_size_px`, itemizing it into per-script
    /// runs (M8.1) and shaping each with [`FontCollection::font_for`]'s
    /// pick — the fallback-aware counterpart to [`FontStore::shape`].
    /// Each glyph's `x`/`y` are adjusted to be relative to the whole
    /// `text`'s origin (continuing the pen position across runs), so a
    /// caller can treat the result exactly like one `FontStore::shape`
    /// call's output — except each glyph now carries the script whose
    /// font actually produced it, which a renderer *must* key any
    /// glyph-mask cache on once more than one font is in play: a
    /// `glyph_id` is only meaningful relative to the specific font that
    /// produced it, and two unrelated fonts routinely reuse the same
    /// small integer id for unrelated glyphs.
    pub fn shape(&self, text: &str, font_size_px: f32) -> Vec<(Script, ShapedGlyph)> {
        let mut out = Vec::new();
        let mut pen_x = 0.0f32;
        for (range, script) in itemize(text) {
            let face = self.face_for(Font::default(), script).1;
            let run_text = &text[range];
            for g in face.shape(run_text, font_size_px) {
                out.push((
                    script,
                    ShapedGlyph {
                        glyph_id: g.glyph_id,
                        x: g.x + pen_x,
                        y: g.y,
                    },
                ));
            }
            pen_x += face.measure(run_text, font_size_px);
        }
        out
    }

    /// [`FontCollection::shape`] in `font` (D53), each glyph with the
    /// face it is of, which drawing reads its outline from.
    pub fn shape_in(
        &self,
        font: Font,
        text: &str,
        font_size_px: f32,
    ) -> Vec<(FaceId, ShapedGlyph)> {
        let mut out = Vec::new();
        let mut pen_x = 0.0f32;
        self.with_options(font, |options| {
            self.for_each_face_run(font, text, |range, id, face| {
                let run_text = &text[range];
                for g in face.shape_with(run_text, font_size_px, options) {
                    out.push((
                        id,
                        ShapedGlyph {
                            glyph_id: g.glyph_id,
                            x: g.x + pen_x,
                            y: g.y,
                        },
                    ));
                }
                pen_x += face.measure_with(run_text, font_size_px, options);
            });
        });
        out
    }

    /// Where a caret may stand in `text` at `font_size_px` (M15), as
    /// [`FontStore::caret_stops`] has it, the runs itemized and each
    /// measured in the font [`FontCollection::font_for`] picks, as
    /// [`FontCollection::shape`] places them: one stop per character
    /// boundary, the last at the whole text's advance.
    pub fn caret_stops(&self, text: &str, font_size_px: f32) -> Vec<f32> {
        self.caret_stops_in(Font::default(), text, font_size_px)
    }

    /// [`FontCollection::caret_stops`] in `font` (D53).
    pub fn caret_stops_in(&self, font: Font, text: &str, font_size_px: f32) -> Vec<f32> {
        let mut stops = vec![0.0];
        let mut pen_x = 0.0f32;
        self.with_options(font, |options| {
            self.for_each_face_run(font, text, |range, _, face| {
                let run_text = &text[range];
                let run = face.caret_stops_with(run_text, font_size_px, options);
                stops.extend(run.iter().skip(1).map(|x| x + pen_x));
                pen_x += face.measure_with(run_text, font_size_px, options);
            });
        });
        stops
    }
}

/// A face of a collection's ([`FontCollection::face`]): one handed out,
/// read when first needed, or the primary font.
pub struct FaceRef<'a> {
    primary: &'a FontStore,
    loaded: Option<Arc<Fallback>>,
}

impl std::ops::Deref for FaceRef<'_> {
    type Target = FontStore;

    fn deref(&self) -> &FontStore {
        self.loaded
            .as_ref()
            .and_then(|face| face.font())
            .unwrap_or(self.primary)
    }
}

/// A base text direction, for [`bidi_reorder`] — this crate's own copy
/// rather than a shared type: `text` sits *below* `style` in the layer
/// stack (see `docs/architecture.md`), so it can't name
/// `style::computed::Direction` without creating an upward dependency.
/// `layout` (which depends on both) converts at the boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Ltr,
    Rtl,
}

/// Reorders `text` into visual order — left-to-right as written, this
/// produces what should actually be *displayed* left-to-right — per
/// UAX#9's bidirectional algorithm (roadmap M8.3), via the `unicode-bidi`
/// crate. `base_direction` is the explicit direction (from `dir`/
/// `direction`), if any; `None` lets the algorithm determine it itself
/// via first-strong detection (UAX#9 P2/P3) — exactly what passing `None`
/// as `unicode_bidi::BidiInfo::new`'s paragraph level means.
///
/// Scope cut (M8.3 "level 1"): this treats all of `text` as a single
/// paragraph and reorders it as one unit. Reordering that correctly
/// interacts with *line breaking* (a bidi run can legitimately span a
/// soft-wrap point, and per UAX#9 reordering is properly a per-displayed-
/// line operation, not a per-paragraph one) is real complexity the
/// roadmap itself defers further (M42, "full bidi + ICU4X integration").
/// `layout::inline` calls this once per text box, before word-splitting
/// — correct for the common case this scope targets (one direction, or
/// one embedded opposite-direction run, within what ends up as a
/// single text node), not guaranteed correct across arbitrary nested
/// differently-styled spans within one bidi run.
///
/// `unicode-bidi` splits the text into paragraphs at every Bidi class B
/// character (LF, CR, NEL, U+2029 and the information separators), and
/// each paragraph is reordered on its own; nothing after the first one
/// is dropped.
pub fn bidi_reorder(text: &str, base_direction: Option<Direction>) -> String {
    // ASCII has no right-to-left letters and no embeddings: unless the
    // paragraph is right to left, it stays in order.
    if text.is_ascii() && base_direction != Some(Direction::Rtl) {
        return text.to_string();
    }
    by_paragraphs(text, base_direction)
}

/// [`bidi_reorder`] by the algorithm, whatever the text.
fn by_paragraphs(text: &str, base_direction: Option<Direction>) -> String {
    if text.is_empty() {
        return String::new();
    }
    let level = base_direction.map(|d| match d {
        Direction::Ltr => unicode_bidi::Level::ltr(),
        Direction::Rtl => unicode_bidi::Level::rtl(),
    });
    let info = unicode_bidi::BidiInfo::new(text, level);
    if info.paragraphs.is_empty() {
        return text.to_string(); // no strong/explicit content at all
    }
    info.paragraphs
        .iter()
        .map(|para| info.reorder_line(para, para.range.clone()))
        .collect()
}

/// The face data of DejaVu Sans, bundled under `fonts/` for the tests of
/// this crate and of the crates above it: every test measures and draws
/// the same font on every machine, and a machine without system fonts
/// still runs them. Not part of the library's own font loading.
#[doc(hidden)]
pub const TEST_FONT: &[u8] = include_bytes!("../fonts/DejaVuSans.ttf");

/// The face data of DejaVu Sans Mono, bundled beside [`TEST_FONT`]: the
/// tests' `monospace` ([`FontCollection::from_bytes_with_monospace`]).
#[doc(hidden)]
pub const TEST_MONO_FONT: &[u8] = include_bytes!("../fonts/DejaVuSansMono.ttf");

/// A run's widths measured once ([`FontCollection::widths_in`]): each
/// cluster's start, the advance before it, and whether a piece may start
/// or end there and be measured from these.
#[derive(Debug, Clone, Default)]
pub struct Widths {
    len: usize,
    at: Vec<usize>,
    x: Vec<f32>,
    flags: Vec<u8>,
    /// Each boundary's run, and the anchors before it in the text.
    run: Vec<u32>,
    anchors: Vec<u32>,
    /// Whether each run has a script of its own.
    own: Vec<bool>,
}

impl Widths {
    /// A piece may start here: what follows is shaped apart to the same
    /// glyphs, and itemized as the whole was.
    const STARTS: u8 = 1;
    /// A piece may end here.
    const ENDS: u8 = 2;

    /// The width of `text[range]`, as measuring it alone gives it, where
    /// the piece is shaped apart to the whole's glyphs: its ends at
    /// cluster boundaries safe to break and its runs itemized as the
    /// whole's; `None` elsewhere, where it is to be measured. The
    /// advances are whole pixels, so that a difference of their sums is
    /// the sum of the piece's.
    pub fn of(&self, range: Range<usize>) -> Option<f32> {
        if range.start > range.end || range.end > self.len {
            return None;
        }
        if range.start == range.end {
            return Some(0.0);
        }
        let start = self.at.binary_search(&range.start).ok()?;
        let end = self.at.binary_search(&range.end).ok()?;
        if self.flags[start] & Self::STARTS == 0 || self.flags[end] & Self::ENDS == 0 {
            return None;
        }
        // A piece within one run of a script of its own holds one of its
        // anchors, or is itemized otherwise.
        let run = self.run[start];
        if end > start
            && self.run[end - 1] == run
            && self.own.get(run as usize).copied().unwrap_or(false)
            && self.anchors[end] == self.anchors[start]
        {
            return None;
        }
        Some(self.x[end] - self.x[start])
    }

    /// The width of `range` from the cluster boundaries nearest its ends:
    /// what a line breaker takes where [`Widths::of`] gives none and it
    /// will measure no more.
    pub fn near(&self, range: Range<usize>) -> f32 {
        let Some(last) = self.at.len().checked_sub(1) else {
            return 0.0;
        };
        let start = self.at.partition_point(|&at| at < range.start).min(last);
        let end = self
            .at
            .partition_point(|&at| at < range.end)
            .min(last)
            .max(start);
        self.x[end] - self.x[start]
    }
}

/// Whether `c` settles a run's script and direction ([`Widths`]): a
/// letter of a script of its own (not common or inherited), strong in its
/// direction.
fn is_anchor(c: char) -> bool {
    use unicode_bidi::BidiClass;
    !matches!(c.script(), Script::Common | Script::Inherited)
        && matches!(
            unicode_bidi::bidi_class(c),
            BidiClass::L | BidiClass::R | BidiClass::AL
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_store() -> FontStore {
        FontStore::from_bytes(TEST_FONT.to_vec(), 0).expect("the bundled test font parses")
    }

    fn plans_kept(store: &FontStore) -> usize {
        store.shaping.plans.read().expect("not poisoned").len()
    }

    /// The face and plans a font keeps shape as rustybuzz shapes with a
    /// face and plan made afresh (M35.8): every glyph, cluster and
    /// position the same, for text of either direction, of scripts with
    /// and without a shaper of their own, with marks, and of no script.
    #[test]
    fn a_kept_face_and_plan_shape_as_fresh_ones_do() {
        let store = test_store();
        let texts = [
            "word",
            "fi ffl office",
            "123 !?",
            "",
            "\u{5d0}\u{5d1}\u{5d2} \u{5e9}\u{5dc}\u{5d5}\u{5dd}",
            "\u{627}\u{644}\u{639}\u{631}\u{628}\u{64a}\u{629}",
            "\u{5b57}\u{6f22}",
            "a\u{301}e\u{308}",
            "\u{928}\u{92e}\u{938}\u{94d}\u{924}\u{947}",
        ];
        let fresh_face = rustybuzz::Face::from_slice(TEST_FONT, 0).expect("a face");
        for _ in 0..2 {
            for text in texts {
                let mut buffer = rustybuzz::UnicodeBuffer::new();
                buffer.push_str(text);
                let fresh = rustybuzz::shape(&fresh_face, &[], buffer);
                let (_, kept) = store.shape_raw(text, Options::plain()).expect("shaped");
                let glyphs =
                    |shaped: &rustybuzz::GlyphBuffer| -> Vec<(u32, u32, i32, i32, i32, i32)> {
                        shaped
                            .glyph_infos()
                            .iter()
                            .zip(shaped.glyph_positions())
                            .map(|(info, pos)| {
                                (
                                    info.glyph_id,
                                    info.cluster,
                                    pos.x_advance,
                                    pos.y_advance,
                                    pos.x_offset,
                                    pos.y_offset,
                                )
                            })
                            .collect()
                    };
                assert_eq!(glyphs(&kept), glyphs(&fresh), "{text:?}");
            }
        }
    }

    /// A font keeps a plan for each direction, script and language its
    /// text comes in, shared by its clones (M35.8).
    #[test]
    fn a_font_keeps_a_plan_for_each_direction_and_script() {
        let store = test_store();
        store.measure("one", 16.0);
        store.measure("two words", 24.0);
        assert_eq!(plans_kept(&store), 1, "Latin, left to right");
        store.measure("\u{5d0}\u{5d1}", 16.0);
        assert_eq!(plans_kept(&store), 2, "and Hebrew, right to left");
        let clone = store.clone();
        clone.measure("three", 16.0);
        clone.measure("\u{5d2}", 16.0);
        assert_eq!(plans_kept(&store), 2, "the clone's are the font's");
    }

    /// Past [`MAX_SHAPE_PLANS`] a plan is made for the call and not kept,
    /// and shapes as one kept would.
    #[test]
    fn past_the_most_plans_kept_a_plan_is_made_and_not_kept() {
        let store = test_store();
        let latin = store.measure("word", 16.0);
        let plan = store.shaping.plans.read().expect("not poisoned")[0]
            .1
            .clone();
        {
            let mut kept = store.shaping.plans.write().expect("not poisoned");
            kept.clear();
            for n in 0..MAX_SHAPE_PLANS {
                let language: rustybuzz::Language = format!("x-{n}").parse().expect("a language");
                kept.push((
                    (rustybuzz::Direction::LeftToRight, None, Some(language), 0),
                    plan.clone(),
                ));
            }
        }
        assert_eq!(store.measure("word", 16.0), latin);
        assert_eq!(plans_kept(&store), MAX_SHAPE_PLANS);
    }

    /// A font collection (OpenType's `ttcf`) of `fonts`, each an sfnt
    /// whose tables are moved to where it lands in the collection.
    fn collection(fonts: &[&[u8]]) -> Vec<u8> {
        let mut out = b"ttcf".to_vec();
        out.extend_from_slice(&[0, 1, 0, 0]);
        out.extend_from_slice(&(fonts.len() as u32).to_be_bytes());
        let mut at = 12 + 4 * fonts.len();
        let mut placed = Vec::new();
        for font in fonts {
            out.extend_from_slice(&(at as u32).to_be_bytes());
            placed.push(at);
            at += font.len().next_multiple_of(4);
        }
        for (font, base) in fonts.iter().zip(placed) {
            let mut font = font.to_vec();
            if font.len() >= 12 {
                let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
                for t in 0..tables {
                    let field = 12 + 16 * t + 8;
                    let offset = u32::from_be_bytes(font[field..field + 4].try_into().unwrap());
                    font[field..field + 4].copy_from_slice(&(offset + base as u32).to_be_bytes());
                }
            }
            font.resize(font.len().next_multiple_of(4), 0);
            out.extend_from_slice(&font);
        }
        out
    }

    #[test]
    fn a_collections_glyphs_come_from_the_font_its_index_names() {
        // The first is no font at all: drawing from it would fail.
        let ttc = collection(&[&[0; 12], TEST_FONT]);
        assert!(FontStore::from_bytes(ttc.clone(), 0).is_err());
        let store = FontStore::from_bytes(ttc, 1).expect("the second font parses");
        let face = ttf_parser::Face::parse(TEST_FONT, 0).expect("the bundled font parses");
        let id = face.glyph_index('m').expect("the glyph");
        let mask = rasterize_glyph(store.glyph_font(), id.0, 16.0);
        let alone = rasterize_glyph(test_store().glyph_font(), id.0, 16.0);
        assert!(mask.width > 0 && mask.height > 0);
        assert_eq!((mask.width, mask.height), (alone.width, alone.height));
    }

    fn test_fonts() -> FontCollection {
        FontCollection::from_bytes(TEST_FONT.to_vec(), 0).expect("the bundled test font parses")
    }

    #[test]
    fn the_tests_monospace_is_the_bundled_fixed_width_face() {
        let fonts = FontCollection::from_bytes_with_monospace(
            TEST_FONT.to_vec(),
            0,
            TEST_MONO_FONT.to_vec(),
        )
        .expect("the bundled fonts parse");
        let request = |families| FontRequest {
            families,
            ..FontRequest::default()
        };
        let width = |families, text| fonts.measure_in(fonts.font(&request(families)), text, 16.0);
        for mono in ["monospace", "ui-monospace"] {
            assert_eq!(width(mono, " "), width(mono, "m"));
            assert_eq!(width(mono, "i"), width(mono, "m"));
        }
        assert!(width("sans-serif", "i") < width("sans-serif", "m"));
        // A collection of one font has no other.
        let one = test_fonts();
        assert_eq!(one.font(&request("monospace")), Font::default());
    }

    #[test]
    fn a_width_kept_is_the_one_measured_for_its_text_and_size() {
        let fonts = test_fonts();
        let store = test_store();
        let words = ["Row", "cell", "Row,", "", "\u{5b57}x", "fi"];
        for _ in 0..2 {
            for word in words {
                for size in [16.0, 32.5] {
                    assert_eq!(fonts.measure(word, size), store.measure(word, size));
                }
            }
        }
        // Each text at each size once, shared by the collection's clones.
        let clone = fonts.clone();
        assert_eq!(clone.measure("Row", 16.0), store.measure("Row", 16.0));
        let count: usize = fonts
            .measures
            .iter()
            .map(|shard| shard.lock().expect("not poisoned").count)
            .sum();
        assert_eq!(count, words.len() * 2);
        let size = 16.0f32.to_bits();
        let shard = fonts.measures[shard_of(size, "cell")]
            .lock()
            .expect("not poisoned");
        let key = measure_key(
            Font {
                face: FaceId(0),
                ..Font::default()
            },
            size,
        );
        assert_eq!(shard.get(key, "cell"), Some(store.measure("cell", 16.0)));
        assert_eq!(
            shard.get(
                measure_key(
                    Font {
                        face: FaceId(0),
                        ..Font::default()
                    },
                    15.0f32.to_bits()
                ),
                "cell"
            ),
            None
        );
        assert_eq!(
            shard.get(
                measure_key(
                    Font {
                        face: FaceId(1),
                        ..Font::default()
                    },
                    size
                ),
                "cell"
            ),
            None
        );
    }

    /// The widths are spread over the shards, so that threads measuring
    /// different words take different locks (M35.8).
    #[test]
    fn the_widths_kept_are_spread_over_the_shards() {
        let used: std::collections::HashSet<usize> = (0..1000)
            .map(|i| shard_of(16.0f32.to_bits(), &format!("word{i}")))
            .collect();
        assert_eq!(used.len(), MEASURE_SHARDS);
        assert_ne!(shard_of(1, "a"), shard_of(2, "a"), "the size is hashed too");
    }

    #[test]
    fn the_widths_kept_are_dropped_when_there_are_as_many_as_are_kept() {
        let mut measures = Measures::default();
        for i in 0..MAX_MEASURES / MEASURE_SHARDS {
            measures.keep(1, &i.to_string(), 1.0);
        }
        assert_eq!(measures.count, MAX_MEASURES / MEASURE_SHARDS);
        assert_eq!(measures.get(1, "0"), Some(1.0));
        measures.keep(2, "next", 2.0);
        assert_eq!(measures.count, 1);
        assert_eq!(measures.get(1, "0"), None);
        assert_eq!(measures.get(2, "next"), Some(2.0));
    }

    /// A glyph is drawn at the size its advance is measured at, the em:
    /// its mask covers its outline's bounding box scaled by the font
    /// size over the units per em, give or take the pixels the box's
    /// edges are rounded out to and the coverage that rounds to none.
    #[test]
    fn glyphs_are_drawn_at_the_size_the_shaper_measures() {
        let store = test_store();
        let face = ttf_parser::Face::parse(TEST_FONT, 0).expect("the bundled font parses");
        for size in [11.0_f32, 16.0, 40.0] {
            let scale = size / face.units_per_em() as f32;
            for c in ['m', 'W', 'H', 'o', 'l'] {
                let id = face.glyph_index(c).expect("the glyph");
                let bbox = face.glyph_bounding_box(id).expect("an outline");
                let mask = rasterize_glyph(store.glyph_font(), id.0, size);
                let left = bbox.x_min as f32 * scale;
                let right = bbox.x_max as f32 * scale;
                let top = -(bbox.y_max as f32) * scale;
                let bottom = -(bbox.y_min as f32) * scale;
                let (mask_left, mask_top) = (mask.left as f32, mask.top as f32);
                let mask_right = mask_left + mask.width as f32;
                let mask_bottom = mask_top + mask.height as f32;
                for (what, drawn, outline) in [
                    ("left", mask_left, left),
                    ("right", mask_right, right),
                    ("top", mask_top, top),
                    ("bottom", mask_bottom, bottom),
                ] {
                    assert!(
                        (drawn - outline).abs() <= 1.0,
                        "{c:?} at {size}px: {what} drawn at {drawn}, outline at {outline}"
                    );
                }
            }
        }
    }

    #[test]
    fn caret_stops_stand_at_every_character_boundary() {
        let fonts = test_fonts();
        for text in [
            "",
            "a",
            "Hello, world",
            "café ünïcode",
            "office ﬁ ffi",
            "日本語 mixed",
        ] {
            let stops = fonts.caret_stops(text, 15.0);
            assert_eq!(stops.len(), text.chars().count() + 1, "{text:?}");
            assert_eq!(stops[0], 0.0);
            assert!(
                stops.windows(2).all(|pair| pair[0] <= pair[1]),
                "{text:?}: {stops:?}"
            );
            let whole = fonts.measure(text, 15.0);
            assert!((stops[stops.len() - 1] - whole).abs() < 0.01, "{text:?}");
        }
        // Each boundary of plain text is where the text up to it ends.
        let text = "Hello, world";
        let stops = fonts.caret_stops(text, 15.0);
        for (n, (i, _)) in text.char_indices().enumerate() {
            let prefix = fonts.measure(&text[..i], 15.0);
            assert!(
                (stops[n] - prefix).abs() < 0.5,
                "at {i}: {} vs {prefix}",
                stops[n]
            );
        }
    }

    #[test]
    fn the_base_tables_baselines_are_read() {
        // OpenType's BASE: a horizontal axis of two baselines for the
        // default script, hanging 512 and ideographic -128 units.
        let mut base = vec![0, 1, 0, 0, 0, 8, 0, 0];
        base.extend([0, 4, 0, 14]);
        base.extend([0, 2]);
        base.extend(b"hang");
        base.extend(b"ideo");
        base.extend([0, 1]);
        base.extend(b"DFLT");
        base.extend([0, 8]);
        base.extend([0, 6, 0, 0, 0, 0]);
        base.extend([0, 0, 0, 2, 0, 8, 0, 12]);
        base.extend([0, 1, 2, 0]);
        base.extend([0, 1, 0xFF, 0x80]);
        assert_eq!(base_coordinate(&base, *b"hang"), Some(512.0));
        assert_eq!(base_coordinate(&base, *b"ideo"), Some(-128.0));
        assert_eq!(base_coordinate(&base, *b"romn"), None);
        for cut in 0..base.len() {
            assert_eq!(base_coordinate(&base[..cut], *b"ideo"), None);
        }
        // A font with none.
        let font = FontStore::from_bytes(TEST_FONT.to_vec(), 0).expect("parses");
        assert_eq!(font.hanging_baseline(20.0), None);
    }

    #[test]
    fn kerning_and_features_are_shaped_as_the_font_asks() {
        let fonts = FontCollection::from_bytes(TEST_FONT.to_vec(), 0).expect("parses");
        let font = |kerning: bool, features: &[([u8; 4], u32)]| {
            fonts.font(&FontRequest {
                kerning,
                features,
                ..FontRequest::default()
            })
        };
        let plain = font(true, &[]);
        assert_eq!(plain.chain, 0);
        let unkerned = font(false, &[]);
        assert_ne!(unkerned.chain, 0);
        assert_eq!(font(false, &[]).chain, unkerned.chain, "handed out once");
        // DejaVu Sans kerns "AV" closer.
        let (kerned, apart) = (
            fonts.measure_in(plain, "AVAV", 40.0),
            fonts.measure_in(unkerned, "AVAV", 40.0),
        );
        assert!(kerned < apart, "{kerned} {apart}");
        // A feature set after `font-kerning: none` wins.
        let back = font(false, &[(*b"kern", 1)]);
        assert_eq!(fonts.measure_in(back, "AVAV", 40.0), kerned);
        // The glyphs are placed alike.
        let last = |font| fonts.shape_in(font, "AVAV", 40.0)[3].1.x;
        assert!(last(plain) < last(unkerned));
        let stops = fonts.caret_stops_in(unkerned, "AVAV", 40.0);
        assert_eq!(stops[4], apart);
    }

    #[test]
    fn shape_hello_advances_reasonably() {
        let store = test_store();
        let glyphs = store.shape("Hello", 28.0);
        assert!(!glyphs.is_empty(), "shaping produced no glyphs");
        let advance = glyphs.last().map(|g| g.x).unwrap_or(0.0);
        // "Hello" at 28px spans roughly 20–300px. A units mix-up (e.g.
        // dividing by 64, or failing to scale) lands far outside this band.
        assert!(
            advance > 20.0 && advance < 300.0,
            "suspicious total advance: {advance}px"
        );
    }

    #[test]
    fn measure_is_at_least_as_wide_as_shapes_last_glyph_start() {
        let store = test_store();
        let glyphs = store.shape("Hello", 28.0);
        let last = glyphs.last().expect("non-empty");
        // `shape`'s `ShapedGlyph.x` is where that glyph's pen *starts* —
        // it doesn't include that glyph's own advance, so the true total
        // width `measure` computes must be at least that large (strictly
        // larger, for any glyph with a non-zero advance of its own).
        assert!(store.measure("Hello", 28.0) >= last.x);
    }

    #[test]
    fn measure_hello_is_in_the_same_reasonable_band_as_shape() {
        let store = test_store();
        let advance = store.measure("Hello", 28.0);
        // Same band as `shape_hello_advances_reasonably` above — both
        // describe the same text at the same size.
        assert!(
            advance > 20.0 && advance < 300.0,
            "suspicious total advance: {advance}px"
        );
    }

    #[test]
    fn measure_scales_with_font_size_a_glyph_at_a_time_in_whole_pixels() {
        // Each of the four glyphs is rounded at its size (M17), so twice
        // the size is twice the width within half a pixel a glyph at
        // each size.
        let store = test_store();
        let at_10 = store.measure("word", 10.0);
        let at_20 = store.measure("word", 20.0);
        assert!(at_10 > 0.0);
        assert_eq!((at_10.fract(), at_20.fract()), (0.0, 0.0));
        assert!(
            (at_20 - at_10 * 2.0).abs() <= 4.0 * 1.5,
            "{at_20} should be about twice {at_10}"
        );
    }

    #[test]
    fn glyphs_are_placed_as_the_reference_browser_places_them_with_no_subpixel_positioning() {
        // Widths the reference browser gives runs of DejaVu Sans (M17):
        // each glyph's own advance hinted at a whole pixel per em, the
        // kerning rounded on its own. At 20px `z` is 1075 units, 10.498
        // pixels exactly but 10.5 in FreeType's fixed point, so 11; at
        // 10.5px a run is as wide as at 11; "AV" and "To" kern.
        let store = test_store();
        for (text, size, width) in [
            ("The quick brown fox jumps over the lazy dog", 16.0, 358.0),
            ("The quick brown fox jumps over the lazy dog", 20.0, 449.0),
            ("Navigation", 13.0, 71.0),
            ("AVAWAy To", 16.0, 86.0),
            ("AVAWAy To", 12.0, 62.0),
            ("lazy", 10.5, 23.0),
            ("Zebra puzzle", 15.5, 103.0),
        ] {
            assert_eq!(store.measure(text, size), width, "{text:?} at {size}px");
        }
        // The glyphs' own positions add up to the same, and a size that
        // is not a number measures nothing.
        let glyphs = store.shape("To", 16.0);
        assert_eq!(
            glyphs[1].x,
            store.measure("To", 16.0) - store.measure("o", 16.0)
        );
        assert_eq!(store.measure("Ab", f32::NAN), 0.0);
        assert!(store.measure("Ab", f32::INFINITY).is_finite());
        // A combining mark adds nothing to the width, as there, and its
        // offset is on whole pixels too: the acute over `x` is 90 units
        // left of the pen, 0.7 pixels at 16px, so one.
        let marked = store.shape("x\u{301}", 16.0);
        assert_eq!(store.measure("x\u{301}", 16.0), store.measure("x", 16.0));
        assert_eq!((marked[0].x, marked[1].x), (0.0, 8.0));
    }

    #[test]
    fn metrics_are_hheas_rounded_to_whole_pixels_as_the_reference_browser_has_them() {
        // DejaVu Sans does not set OS/2's USE_TYPO_METRICS: its `hhea`
        // ascender 1901 and descender 483 (of 2048) are taken, not its
        // typographic 1556, 492 and 410, and each is rounded at the
        // size, half up. The lines and baselines the reference browser
        // gives it, as measured (M17).
        let store = test_store();
        for (size, ascent, descent) in [
            (1.0, 1.0, 0.0),
            (3.0, 3.0, 1.0),
            (7.0, 6.0, 2.0),
            (10.5, 10.0, 2.0),
            (12.0, 11.0, 3.0),
            (13.0, 12.0, 3.0),
            (16.0, 15.0, 4.0),
            (21.0, 19.0, 5.0),
            (24.0, 22.0, 6.0),
            (48.0, 45.0, 11.0),
        ] {
            let m = store.metrics(size);
            assert_eq!(
                (m.ascent, m.descent, m.line_gap),
                (ascent, descent, 0.0),
                "at {size}px"
            );
        }
    }

    #[test]
    fn a_math_tables_constants_are_read_where_a_font_has_one() {
        // D77: the bundled font has a MATH table, read in pixels by the
        // size, a percentage as it is.
        let font = FontStore::from_bytes(TEST_FONT.to_vec(), 0).expect("parses");
        let axis = font.math_constant(MathConstant::AxisHeight, 16.0);
        assert!(axis.is_some_and(|a| a > 2.0 && a < 8.0), "{axis:?}");
        let twice = font.math_constant(MathConstant::AxisHeight, 32.0);
        assert_eq!(twice, axis.map(|a| a * 2.0));
        let raise = font.math_constant(MathConstant::RadicalDegreeBottomRaisePercent, 16.0);
        assert!(raise.is_some_and(|r| r > 10.0 && r <= 100.0), "{raise:?}");
        let rule = font.math_constant(MathConstant::FractionRuleThickness, 16.0);
        assert!(rule.is_some_and(|t| t > 0.0 && t < 4.0), "{rule:?}");
    }

    #[test]
    fn the_underline_is_the_post_tables_below_the_baseline() {
        let face = ttf_parser::Face::parse(TEST_FONT, 0).expect("the bundled font parses");
        let line = face.underline_metrics().expect("the bundled font has one");
        let font = FontStore::from_bytes(TEST_FONT.to_vec(), 0).expect("parses");
        let scale = 20.0 / f32::from(face.units_per_em());
        let (top, thickness) = font.underline(20.0).expect("an underline");
        assert_eq!(top, -f32::from(line.position) * scale);
        assert_eq!(thickness, f32::from(line.thickness) * scale);
        assert!(top > 0.0 && thickness > 0.0);
    }

    #[test]
    fn metrics_scale_with_font_size_and_are_non_negative() {
        let store = test_store();
        let small = store.metrics(10.0);
        let big = store.metrics(20.0);
        assert!(small.ascent >= 0.0);
        assert!(small.descent >= 0.0);
        assert!(small.line_gap >= 0.0);
        assert!(
            big.ascent > small.ascent,
            "ascent should grow with font size"
        );
        assert_eq!(
            small.line_height(),
            small.ascent + small.descent + small.line_gap
        );
    }

    #[test]
    fn itemize_pure_latin_text_is_one_run() {
        let runs = itemize("hello world");
        assert_eq!(runs, vec![(0..11, Script::Latin)]);
    }

    #[test]
    fn itemize_splits_latin_and_han() {
        let text = "hello世界";
        let runs = itemize(text);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].1, Script::Latin);
        assert_eq!(&text[runs[0].0.clone()], "hello");
        assert_eq!(runs[1].1, Script::Han);
        assert_eq!(&text[runs[1].0.clone()], "世界");
    }

    #[test]
    fn itemize_merges_common_characters_into_the_adjacent_run() {
        // Digits, spaces, and punctuation (`Common`) don't split a run
        // on their own — this stays a single Latin run end to end.
        let text = "hello, world! 123";
        let runs = itemize(text);
        assert_eq!(runs, vec![(0..text.len(), Script::Latin)]);
    }

    #[test]
    fn itemize_leading_common_text_is_claimed_by_the_first_real_script() {
        // Leading digits with no preceding script get retroactively
        // claimed by whatever real script follows, rather than
        // splitting off into their own pointless `Common` run.
        let text = "123世界";
        let runs = itemize(text);
        assert_eq!(runs, vec![(0..text.len(), Script::Han)]);
    }

    #[test]
    fn itemize_a_lone_common_run_with_no_strong_script_stays_common() {
        assert_eq!(itemize("123"), vec![(0..3, Script::Common)]);
    }

    #[test]
    fn itemize_inherited_characters_do_not_claim_an_unclaimed_common_run() {
        // A combining mark (`Inherited`) is not a *strong* script —
        // unlike `itemize_leading_common_text_is_claimed_by_the_first_
        // real_script`, it must not retroactively claim a still-`Common`
        // run the way a real script (e.g. Han) does.
        let text = " \u{0301}"; // space, then a combining acute accent
        assert_eq!(itemize(text), vec![(0..text.len(), Script::Common)]);
    }

    #[test]
    fn itemize_empty_input_is_empty() {
        assert_eq!(itemize(""), Vec::new());
    }

    #[test]
    fn fallback_families_cover_the_scoped_cjk_scripts() {
        for script in [
            Script::Han,
            Script::Hiragana,
            Script::Katakana,
            Script::Hangul,
        ] {
            assert!(
                fallback_families_for(script).is_some(),
                "{script:?} should have a fallback list"
            );
        }
    }

    #[test]
    fn fallback_families_has_no_entry_outside_the_scoped_scripts() {
        for script in [
            Script::Latin,
            Script::Common,
            Script::Cyrillic,
            Script::Greek,
            Script::Arabic,
            Script::Hebrew,
        ] {
            assert!(
                fallback_families_for(script).is_none(),
                "{script:?} should fall through to the primary font"
            );
        }
    }

    #[test]
    fn font_collection_measure_matches_primary_for_pure_latin_text() {
        let fonts = test_fonts();
        // Latin has no fallback entry, so `FontCollection::measure`
        // must agree exactly with plain `FontStore::measure` on the
        // primary font.
        assert_eq!(
            fonts.measure("hello world", 16.0),
            fonts.primary().measure("hello world", 16.0)
        );
    }

    #[test]
    fn font_collection_measure_sums_per_run_widths_with_the_right_font_each() {
        let fonts = test_fonts();
        let text = "hello世界";
        // Independently assembled from the same public building blocks
        // `FontCollection::measure` itself uses, so this still catches
        // a regression where it stopped itemizing/dispatching at all
        // (e.g. a "simplification" to always measure against the
        // primary font) on a machine with a real CJK fallback font —
        // not just restating the implementation.
        let expected: f32 = itemize(text)
            .iter()
            .map(|(range, script)| fonts.font_for(*script).measure(&text[range.clone()], 16.0))
            .sum();
        assert_eq!(fonts.measure(text, 16.0), expected);
    }

    #[test]
    fn font_collection_metrics_for_text_matches_primary_for_pure_latin_text() {
        let fonts = test_fonts();
        assert_eq!(
            fonts.metrics_for_text("hello", 16.0),
            fonts.primary().metrics(16.0)
        );
    }

    /// The bundled font with its `hhea` ascender doubled: a font of other
    /// metrics, for a fallback.
    fn taller_font() -> FontStore {
        let mut data = TEST_FONT.to_vec();
        let hhea = ttf_parser::RawFace::parse(TEST_FONT, 0)
            .expect("a face")
            .table_records
            .into_iter()
            .find(|record| record.tag == ttf_parser::Tag::from_bytes(b"hhea"))
            .expect("an hhea table")
            .offset as usize;
        let ascender = i16::from_be_bytes([data[hhea + 4], data[hhea + 5]]);
        data[hhea + 4..hhea + 6].copy_from_slice(&(ascender * 2).to_be_bytes());
        FontStore::from_bytes(data, 0).expect("the taller font parses")
    }

    /// A line's metrics are the largest of every font its text's runs
    /// go to (M8.1), however the runs come (M35.8 walks them without a
    /// list).
    #[test]
    fn a_texts_metrics_are_the_largest_of_its_runs_fonts() {
        let mut fonts = test_fonts();
        let taller = taller_font();
        let tall = taller.metrics(16.0);
        let own = fonts.primary().metrics(16.0);
        assert!(tall.ascent > own.ascent);
        let font = std::sync::OnceLock::new();
        let _ = font.set(Some(taller));
        fonts.fallbacks.insert(
            Script::Han,
            Arc::new(Fallback {
                path: std::path::PathBuf::new(),
                index: 0,
                font,
            }),
        );
        assert_eq!(fonts.metrics_for_text("ab", 16.0), own);
        assert_eq!(fonts.metrics_for_text("\u{5b57}", 16.0), tall);
        for mixed in ["a\u{5b57}", "\u{5b57}a", "a\u{5b57}b"] {
            let m = fonts.metrics_for_text(mixed, 16.0);
            assert_eq!(m.ascent, tall.ascent.max(own.ascent), "{mixed:?}");
            assert_eq!(m.descent, tall.descent.max(own.descent), "{mixed:?}");
        }
    }

    /// Text of no script is shaped with a plan made for none, as
    /// `rustybuzz::shape` makes it, not for the unknown script.
    #[test]
    fn text_of_no_script_keeps_a_plan_for_none() {
        let store = test_store();
        store.measure("123 !?", 16.0);
        let kept = store.shaping.plans.read().expect("not poisoned");
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0.1, None);
    }

    #[test]
    fn font_collection_metrics_for_text_is_zeroed_for_empty_input() {
        let fonts = test_fonts();
        let m = fonts.metrics_for_text("", 16.0);
        assert_eq!(m.ascent, 0.0);
        assert_eq!(m.descent, 0.0);
        assert_eq!(m.line_gap, 0.0);
    }

    #[test]
    fn font_collection_shape_matches_primary_for_pure_latin_text() {
        let fonts = test_fonts();
        let via_collection: Vec<ShapedGlyph> = fonts
            .shape("hello", 16.0)
            .into_iter()
            .map(|(_, g)| g)
            .collect();
        assert_eq!(via_collection, fonts.primary().shape("hello", 16.0));
    }

    #[test]
    fn font_collection_shape_tags_each_glyph_with_its_run_script() {
        let fonts = test_fonts();
        let glyphs = fonts.shape("hello世界", 16.0);
        if glyphs.is_empty() {
            return; // no measurable glyphs for this system font
        }
        // "hello世界" itemizes into a Latin run then a Han run (see
        // `itemize_splits_latin_and_han`) — shaping never drops a
        // character (an unsupported one still maps to *some* glyph,
        // typically `.notdef`), so every shaped glyph must carry one of
        // exactly those two tags, with at least one of each present.
        assert!(
            glyphs
                .iter()
                .all(|(s, _)| *s == Script::Latin || *s == Script::Han),
            "{glyphs:?}"
        );
        assert!(
            glyphs.iter().any(|(s, _)| *s == Script::Latin),
            "{glyphs:?}"
        );
        assert!(glyphs.iter().any(|(s, _)| *s == Script::Han), "{glyphs:?}");
    }

    #[test]
    fn font_collection_shape_continues_the_pen_position_across_runs() {
        let fonts = test_fonts();
        let width = fonts.measure("hello世界", 16.0);
        if width <= 0.0 {
            return;
        }
        let glyphs = fonts.shape("hello世界", 16.0);
        let last_x = glyphs.last().map(|(_, g)| g.x).unwrap_or(0.0);
        // Same "pen-start, not full advance" relationship as
        // `FontStore::shape` within a single run (see
        // `measure_is_at_least_as_wide_as_shapes_last_glyph_start`),
        // just carried across the run boundary: the last glyph's own
        // pen-start must land strictly before the text's total
        // measured width, not reset back near 0 by a dropped offset.
        assert!(
            last_x < width,
            "last glyph (x={last_x}) must start before the total width ({width})"
        );
    }

    #[test]
    fn bidi_reorder_leaves_pure_ltr_text_unchanged() {
        assert_eq!(bidi_reorder("hello world", None), "hello world");
        assert_eq!(
            bidi_reorder("hello world", Some(Direction::Ltr)),
            "hello world"
        );
    }

    #[test]
    fn bidi_reorder_reverses_a_pure_rtl_run() {
        // Hebrew "shalom" (hello). A single-direction run's visual order
        // is exactly its logical order reversed — no weak/neutral
        // characters here to complicate the result.
        let hebrew = "שלום";
        let reversed: String = hebrew.chars().rev().collect();
        assert_eq!(bidi_reorder(hebrew, Some(Direction::Rtl)), reversed);
    }

    #[test]
    fn bidi_reorder_auto_detects_rtl_via_first_strong() {
        let hebrew = "שלום";
        // `None` (no explicit `dir`) must resolve the same way as
        // explicit `Rtl` for text that *is* unambiguously RTL — that's
        // what UAX#9's first-strong detection (P2/P3) is for.
        assert_eq!(
            bidi_reorder(hebrew, None),
            bidi_reorder(hebrew, Some(Direction::Rtl))
        );
    }

    #[test]
    fn bidi_reorder_keeps_embedded_digits_in_forward_order() {
        // Digits are internally LTR even inside an RTL run (UAX#9's
        // weak-type resolution) — "123" must never come out as "321",
        // regardless of exactly how the surrounding Hebrew words move.
        let mixed = "שלום 123 עולם";
        let out = bidi_reorder(mixed, Some(Direction::Rtl));
        let find = |s: &str, needle: char| s.find(needle);
        let (p1, p2, p3) = (find(&out, '1'), find(&out, '2'), find(&out, '3'));
        assert!(
            p1.is_some() && p2.is_some() && p3.is_some(),
            "all three digits present: {out:?}"
        );
        assert!(
            p1 < p2 && p2 < p3,
            "digits must stay in forward order within {out:?}"
        );
    }

    #[test]
    fn bidi_reorder_empty_input_is_empty() {
        assert_eq!(bidi_reorder("", None), "");
        assert_eq!(bidi_reorder("", Some(Direction::Ltr)), "");
    }

    #[test]
    fn rasterize_nonblank_glyph_has_coverage() {
        let store = test_store();
        let glyphs = store.shape("A", 28.0);
        let Some(g) = glyphs.first() else {
            return;
        };
        let mask = rasterize_glyph(store.glyph_font(), g.glyph_id, 28.0);
        assert!(mask.width > 0 && mask.height > 0, "glyph mask is empty");
        assert!(
            mask.coverage.iter().any(|&a| a > 0),
            "glyph mask has no coverage"
        );
    }

    #[test]
    fn a_system_font_loads_or_the_machine_has_none_installed() {
        // The one test that asks the system: a machine with any font
        // at all must find one. The others use the bundled font.
        match FontCollection::new() {
            Ok(fonts) => assert!(fonts.primary().measure("x", 16.0) > 0.0),
            Err(FontError::NoFontFound) => {
                eprintln!("no system font installed; the bundled font covers the rest")
            }
            Err(e) => panic!("a system font was found but failed to load: {e}"),
        }
    }

    #[test]
    fn x_height_and_zero_advance_come_from_the_font() {
        // DejaVu Sans: an x-height a little over half the em (the OS/2
        // table says 1120 of 2048 units), and a zero as wide as `measure`
        // says. Both scale with the size.
        let fonts = test_fonts();
        let ex = fonts.x_height(16.0);
        assert!((8.0..10.4).contains(&ex), "{ex}");
        assert_eq!(fonts.x_height(32.0), ex * 2.0);
        assert_eq!(fonts.zero_advance(16.0), fonts.measure("0", 16.0));
        assert!(fonts.zero_advance(16.0) > 0.0);
        // A hostile size does not break either.
        assert!(fonts.x_height(0.0) >= 0.0);
        assert!(fonts.zero_advance(-1.0).is_finite());
    }

    #[test]
    fn rasterize_refuses_sizes_that_would_allocate_gigabytes() {
        let store = test_store();
        let glyph_id = store.shape("M", 16.0)[0].glyph_id;
        for size in [1e9, 50_000.0, f32::INFINITY, f32::NAN, -16.0, 0.0] {
            let mask = rasterize_glyph(store.glyph_font(), glyph_id, size);
            assert_eq!(mask.width, 0, "size {size}");
            assert!(mask.coverage.is_empty(), "size {size}");
        }
        // A large but affordable size still draws.
        let mask = rasterize_glyph(store.glyph_font(), glyph_id, 1000.0);
        assert!(mask.width > 100 && (mask.width as u64) * (mask.height as u64) <= MAX_MASK_PIXELS);
    }

    #[test]
    fn bidi_reorder_keeps_every_paragraph() {
        // Every Bidi class B character starts a new paragraph; the text
        // after it used to be dropped.
        for sep in ['\n', '\r', '\u{85}', '\u{2029}', '\u{1c}'] {
            let text = format!("one{sep}two three");
            assert_eq!(
                bidi_reorder(&text, Some(Direction::Ltr)),
                text,
                "separator {sep:?}"
            );
        }
        assert_eq!(bidi_reorder("one\u{2029}two", None), "one\u{2029}two");
    }

    #[test]
    fn ascii_reorders_only_in_a_right_to_left_paragraph() {
        for text in [
            "a (1) b-c, 2.5% [x]",
            "1 a",
            "one\u{1c}two\tthree\r",
            " .,;",
            "",
        ] {
            for direction in [None, Some(Direction::Ltr)] {
                assert_eq!(
                    bidi_reorder(text, direction),
                    by_paragraphs(text, direction),
                    "{text:?} {direction:?}"
                );
            }
        }
        assert_eq!(bidi_reorder("1 a", Some(Direction::Rtl)), "a 1");
    }

    #[test]
    fn spaces_at_the_ends_of_a_right_to_left_run_stay_at_its_ends() {
        let store = test_store();
        use ab_glyph::Font as _;
        let space = store.glyph_font().glyph_id(' ').0;
        let glyphs = store.shape("\u{5d0}\u{5d1}. ", 16.0);
        assert_ne!(glyphs.first().map(|g| g.glyph_id), Some(space));
        assert_eq!(glyphs.last().map(|g| g.glyph_id), Some(space));
        assert!(glyphs.windows(2).all(|w| w[0].x <= w[1].x));
        assert_eq!(store.shape("   ", 16.0).len(), 3);
    }

    #[test]
    fn a_run_of_digits_of_an_arabic_script_is_shaped_left_to_right() {
        // Its glyphs from the left in the text's order, the space last.
        let store = test_store();
        let glyphs = store.shape("\u{661}\u{662}. ", 16.0);
        let font = store.glyph_font();
        use ab_glyph::Font as _;
        let ids: Vec<u16> = ['\u{661}', '\u{662}', '.', ' ']
            .iter()
            .map(|&c| font.glyph_id(c).0)
            .collect();
        assert_eq!(glyphs.iter().map(|g| g.glyph_id).collect::<Vec<_>>(), ids);
        assert!(glyphs.windows(2).all(|w| w[0].x <= w[1].x));
    }

    #[test]
    fn the_files_of_the_system_fonts_make_the_same_collection_without_a_scan() {
        // M35.6: what a browser gives its renderers. A machine with no
        // system font has nothing to show here.
        let Ok(fonts) = FontCollection::system() else {
            return;
        };
        let files = fonts.files().expect("the system's fonts are in files");
        let read = FontCollection::from_files(&files).expect("read");
        assert_eq!(read.files(), Some(files.clone()));
        assert_eq!(read.measure("Mirel", 16.0), fonts.measure("Mirel", 16.0));
        assert_eq!(read.fallbacks.len(), fonts.fallbacks.len());
        // Scanned once a process: its collections share their widths.
        let again = FontCollection::system().expect("scanned");
        assert!(Arc::ptr_eq(&fonts.measures, &again.measures));
        // A file gone is no collection; a script past those with
        // fallbacks is passed over.
        let gone = FontFiles {
            primary: ("no such font file".to_owned(), 0),
            fallbacks: Vec::new(),
            faces: Vec::new(),
        };
        assert_eq!(
            FontCollection::from_files(&gone).err(),
            Some(FontError::NoFontFound)
        );
        let mut stray = files;
        stray.fallbacks.push((200, stray.primary.clone()));
        let read = FontCollection::from_files(&stray).expect("read");
        assert_eq!(read.fallbacks.len(), fonts.fallbacks.len());
    }

    #[test]
    fn a_collection_from_bytes_has_no_files() {
        assert_eq!(test_fonts().files(), None);
    }

    #[test]
    fn a_fallback_is_read_when_first_needed_and_shared_by_the_scripts_of_its_face() {
        // A machine with no system font has nothing to show here.
        let Ok(fonts) = FontCollection::new() else {
            return;
        };
        assert!(
            fonts
                .fallbacks
                .values()
                .all(|fallback| fallback.font.get().is_none()),
            "nothing read before it is needed"
        );
        if let Some(han) = fonts.fallbacks.get(&Script::Han) {
            let font = fonts.font_for(Script::Han);
            let read = han.font.get().expect("read once asked for");
            assert_eq!(read.is_some(), !std::ptr::eq(font, fonts.primary()));
        }
        if let (Some(a), Some(b)) = (
            fonts.fallbacks.get(&Script::Hiragana),
            fonts.fallbacks.get(&Script::Katakana),
        ) && (&a.path, a.index) == (&b.path, b.index)
        {
            assert!(Arc::ptr_eq(a, b), "one face, read once");
        }
    }
}
