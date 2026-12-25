//! Parses property values, component tokens, lengths and colours.
use super::*;

/// The component values of `tokens`, each copied: what the shorthands
/// and the lists of keywords take one value from each of. White space
/// between two is optional, as CSS Syntax 3 has it, and white space
/// inside a function or a block splits nothing: `calc(1px + 2px) 3px` is
/// two values (M21), and so are `1px/**/2px` and `var(--a)var(--b)` once
/// substituted, which the reference browser takes as two.
pub(super) fn split_components(tokens: &[Token]) -> Vec<Vec<Token>> {
    components(tokens)
        .into_iter()
        .map(<[Token]>::to_vec)
        .collect()
}

/// The component values of `tokens` (CSS Syntax 3 §5.4.7), the white
/// space between them left out: each a token, or a function or block
/// with everything up to its closer, or to the end where it has none.
pub(crate) fn components(tokens: &[Token]) -> Vec<&[Token]> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if matches!(tokens[i], Token::Whitespace) {
            i += 1;
            continue;
        }
        let start = i;
        let mut nesting = Nesting::default();
        loop {
            nesting.step(&tokens[i]);
            i += 1;
            if nesting.is_top() || i == tokens.len() {
                break;
            }
        }
        out.push(&tokens[start..i]);
    }
    out
}

/// A function's name and its arguments, `component` being one: the
/// component values between its commas, each one value, there being at
/// least one; `None` when it is no function, is not closed, or an
/// argument is empty or more than one value.
pub(super) fn function_arguments(component: &[Token]) -> Option<(&str, Vec<&[Token]>)> {
    let (Token::Function(name), [inside @ .., Token::CloseParen]) =
        (component.first()?, &component[1..])
    else {
        return None;
    };
    let mut arguments = Vec::new();
    let mut nesting = Nesting::default();
    let mut start = 0;
    for (i, token) in inside.iter().enumerate() {
        if matches!(token, Token::Comma) && nesting.is_top() {
            arguments.push(&inside[start..i]);
            start = i + 1;
        } else {
            nesting.step(token);
        }
    }
    arguments.push(&inside[start..]);
    arguments
        .iter()
        .all(|a| components(a).len() == 1)
        .then_some((name.as_str(), arguments))
}

/// The blocks open at a token of a value, by CSS Syntax 3's component
/// values: a function or `(` until its `)`, a `[` until its `]`, a `{`
/// until its `}`; a closer with no block of its kind open closes none.
#[derive(Debug, Default)]
pub(crate) struct Nesting {
    open: Vec<u8>,
}

impl Nesting {
    /// Takes `token` into account.
    pub(crate) fn step(&mut self, token: &Token) {
        match token {
            Token::Function(_) | Token::OpenParen => self.open.push(b')'),
            Token::OpenSquare => self.open.push(b']'),
            Token::OpenCurly => self.open.push(b'}'),
            Token::CloseParen | Token::CloseSquare | Token::CloseCurly => {
                let closer = match token {
                    Token::CloseParen => b')',
                    Token::CloseSquare => b']',
                    _ => b'}',
                };
                if self.open.last() == Some(&closer) {
                    self.open.pop();
                }
            }
            _ => {}
        }
    }

    /// Whether no block is open.
    pub(crate) fn is_top(&self) -> bool {
        self.open.is_empty()
    }
}

/// The largest length, in CSS pixels, a declaration can set in either
/// direction. Layout arithmetic in `f32` stays finite and exact enough
/// well past it; Blink's layout unit stops at the same figure.
pub const MAX_LENGTH_PX: f32 = 33_554_431.0;

/// A length in CSS pixels (css-values-4 §6): the absolute units, the
/// font-relative `em`, `rem`, `ex` and `ch`, the viewport-percentage
/// `vw`, `vh`, `vmin` and `vmax`, or the unitless `0` (the one number
/// CSS allows without a unit for length properties). Anything else (a
/// nonzero unitless number, a percentage, an unknown unit) is not a
/// length. A non-finite value is rejected and a finite one clamped to
/// [`MAX_LENGTH_PX`] in magnitude — see the module doc for what an
/// infinity does to layout otherwise.
pub(super) fn parse_length_px(tokens: &[Token], bases: &LengthBases<'_>) -> Option<f32> {
    length(tokens, bases, Range::All)
}

/// The values a place takes: any, or none below zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Range {
    All,
    NonNegative,
}

impl Range {
    /// `v`, an infinity or a value past [`MAX_LENGTH_PX`] made the
    /// largest the place takes and one below its least made that
    /// (css-values-4 §10.9.2, §10.12): how a math function's value is
    /// fitted to its place, where a value written out of range is
    /// invalid.
    pub(crate) fn clamp(self, v: f64) -> f32 {
        let low = match self {
            Range::All => -f64::from(MAX_LENGTH_PX),
            Range::NonNegative => 0.0,
        };
        v.clamp(low, f64::from(MAX_LENGTH_PX)) as f32
    }

    /// Whether `v`, written as it is, is in the range.
    pub(super) fn holds(self, v: f32) -> bool {
        self == Range::All || v >= 0.0
    }
}

/// `value` of `unit` in CSS pixels, by the element's font and the
/// viewport for the relative units.
fn unit_px(value: f64, unit: LengthUnit, bases: &LengthBases<'_>) -> f64 {
    if let Some(px) = unit.absolute() {
        return value * px;
    }
    let r = bases.resolution;
    let (vw, vh) = (r.context.viewport_width, r.context.viewport_height);
    let viewport = |size: f32| {
        r.viewport_used.set(true);
        value * f64::from(size) / 100.0
    };
    let em = f64::from(bases.em);
    // The root's font, the initial one on the root itself.
    let root = r.root_font.unwrap_or(crate::computed::initial_font());
    // A unit of a font's figures or a line: what a web font's arrival
    // and a change of the root's font compute again.
    let used = || {
        if let Some(used) = r.fonts_used {
            used.set(true);
        }
    };
    let figures = |font: &FontProps, size: f32| match r.context.fonts {
        Some(fonts) => fonts.units(font, size),
        None => FontUnits::fallback(size),
    };
    if !matches!(
        unit,
        LengthUnit::Em
            | LengthUnit::Rem
            | LengthUnit::Vw
            | LengthUnit::Vh
            | LengthUnit::Vmin
            | LengthUnit::Vmax
            | LengthUnit::Cqw
            | LengthUnit::Cqh
            | LengthUnit::Cqi
            | LengthUnit::Cqb
            | LengthUnit::Cqmin
            | LengthUnit::Cqmax
    ) {
        used();
    }
    // The query containers' sizes, the small viewport's where there is
    // none (D72).
    let container = |pick: fn(f32, f32) -> f32| {
        let (width, height) = r.container_units();
        value * f64::from(pick(width, height)) / 100.0
    };
    let line = |(font, size): (&FontProps, f32)| match font.line_height {
        crate::computed::LineHeight::Normal => figures(font, size).normal_line_height,
        crate::computed::LineHeight::Number(n) => n * size,
        crate::computed::LineHeight::Px(px) => px,
    };
    let of = |figure: f32| value * f64::from(figure);
    match unit {
        LengthUnit::Em => value * em,
        LengthUnit::Rem => value * f64::from(r.rem),
        LengthUnit::Ex => of(figures(bases.font, bases.em).x_height),
        LengthUnit::Ch => of(figures(bases.font, bases.em).zero_advance),
        LengthUnit::Cap => of(figures(bases.font, bases.em).cap_height),
        LengthUnit::Ic => of(figures(bases.font, bases.em).ic_advance),
        LengthUnit::Lh => of(line(bases.line)),
        LengthUnit::Rex => of(figures(root, r.root_size).x_height),
        LengthUnit::Rch => of(figures(root, r.root_size).zero_advance),
        LengthUnit::Rcap => of(figures(root, r.root_size).cap_height),
        LengthUnit::Ric => of(figures(root, r.root_size).ic_advance),
        LengthUnit::Rlh => of(line((root, r.root_size))),
        LengthUnit::Vw => viewport(vw),
        LengthUnit::Vh => viewport(vh),
        LengthUnit::Vmin => viewport(vw.min(vh)),
        LengthUnit::Vmax => viewport(vw.max(vh)),
        LengthUnit::Cqw | LengthUnit::Cqi => container(|w, _| w),
        LengthUnit::Cqh | LengthUnit::Cqb => container(|_, h| h),
        LengthUnit::Cqmin => container(f32::min),
        LengthUnit::Cqmax => container(f32::max),
        _ => value,
    }
}

impl calc::Lengths for LengthBases<'_> {
    fn px(&self, value: f64, unit: LengthUnit) -> f64 {
        unit_px(value, unit, self)
    }
}

/// A math function (M21.2) in `tokens` for a place that takes `want`,
/// computed for the element: its percentages of `basis` when that is
/// known. `None` when `tokens` are not one math function, or it is not
/// one the place takes.
pub(super) fn math(
    tokens: &[Token],
    want: Want,
    bases: &LengthBases<'_>,
    basis: Option<f64>,
) -> Option<calc::Computed> {
    if !calc::is_math_function(tokens) {
        return None;
    }
    calc::parse(tokens, want).map(|parsed| parsed.compute(bases, basis))
}

/// A `<length>` in `range`, in CSS pixels: a dimension of one of the
/// units css-values-4 §6 defines that this engine takes — the absolute
/// ones, `em`, `rem`, `ex`, `ch`, `vw`, `vh`, `vmin` and `vmax` — the
/// unitless `0`, or a math function. A written length out of `range`,
/// or not finite, is no length; a math function's is fitted to it.
pub(super) fn length(tokens: &[Token], bases: &LengthBases<'_>, range: Range) -> Option<f32> {
    if let Some(calc::Computed::Value(v)) = math(tokens, Want::Length, bases, None) {
        return Some(range.clamp(v));
    }
    let px = match single_token(tokens)? {
        // A value past what an `f32` holds is no length, whatever its
        // unit would make of it.
        Token::Dimension { value, unit } if (*value as f32).is_finite() => {
            unit_px(*value, LengthUnit::of(unit)?, bases) as f32
        }
        Token::Number { value, .. } if *value == 0.0 => 0.0,
        _ => return None,
    };
    (px.is_finite() && range.holds(px)).then(|| px.clamp(-MAX_LENGTH_PX, MAX_LENGTH_PX))
}

/// [`parse_length_px`] for the properties that take no negative value
/// (`font-size`, `padding`, `border-width`): a negative one is an
/// invalid declaration, ignored.
pub(super) fn parse_non_negative_length_px(
    tokens: &[Token],
    bases: &LengthBases<'_>,
) -> Option<f32> {
    length(tokens, bases, Range::NonNegative)
}

/// A `<length-percentage>` in `range`: a length, a percentage kept as
/// written, or a math function, which is a length, a percentage, or an
/// expression with a percentage in it kept for layout (M21.2).
pub(super) fn length_percentage(
    tokens: &[Token],
    bases: &LengthBases<'_>,
    range: Range,
) -> Option<LengthPercentage> {
    length_percentage_of(tokens, bases, range, false)
}

/// [`length_percentage`] of a basis that may be negative, a
/// `<position>`'s where `signed` (gap batch E).
pub(super) fn length_percentage_of(
    tokens: &[Token],
    bases: &LengthBases<'_>,
    range: Range,
    signed: bool,
) -> Option<LengthPercentage> {
    let computed = calc::is_math_function(tokens)
        .then(|| calc::parse(tokens, Want::LengthPercentage))
        .flatten()
        .map(|p| if signed { p.of_a_signed_basis() } else { p })
        .map(|p| p.compute(bases, None));
    match computed {
        Some(calc::Computed::Value(v)) => return Some(LengthPercentage::Px(range.clamp(v))),
        // A percentage below zero is of a basis never below it, so it
        // is fitted to a non-negative range as a length is; an infinite
        // one is the largest a percentage holds (D78).
        Some(calc::Computed::Percent(p)) => {
            let p = p.clamp(-f64::from(f32::MAX), f64::from(f32::MAX)) as f32;
            return Some(LengthPercentage::Percent(match range {
                Range::All => p,
                Range::NonNegative => p.max(0.0),
            }));
        }
        Some(calc::Computed::Expression(e)) => {
            return Some(LengthPercentage::Calc(Arc::new(Calc::new(
                e,
                range == Range::NonNegative,
            ))));
        }
        None => {}
    }
    if let Some(Token::Percentage { value }) = single_token(tokens) {
        let p = *value as f32;
        return (p.is_finite() && range.holds(p)).then_some(LengthPercentage::Percent(p));
    }
    length(tokens, bases, range).map(LengthPercentage::Px)
}

/// A non-negative length or percentage, kept as written — `padding`.
pub(super) fn parse_non_negative_length_percentage(
    tokens: &[Token],
    bases: &LengthBases<'_>,
) -> Option<LengthPercentage> {
    length_percentage(tokens, bases, Range::NonNegative)
}

/// `auto`, a length, or a percentage — the margins (M10.1) and the
/// insets (M11). A percentage is kept as written for layout to resolve
/// against the containing block.
pub(super) fn parse_length_percentage_or_auto(
    tokens: &[Token],
    bases: &LengthBases<'_>,
) -> Option<LengthPercentageAuto> {
    if is_auto(tokens) {
        return Some(LengthPercentageAuto::Auto);
    }
    length_percentage(tokens, bases, Range::All).map(|v| match v {
        LengthPercentage::Px(px) => LengthPercentageAuto::Px(px),
        LengthPercentage::Percent(p) => LengthPercentageAuto::Percent(p),
        LengthPercentage::Calc(c) => LengthPercentageAuto::Calc(c),
    })
}

pub(super) fn is_auto(tokens: &[Token]) -> bool {
    single_ident(tokens).is_some_and(|s| s.eq_ignore_ascii_case("auto"))
}

/// `display` as its text is (css-display-3 section 2), the value it
/// computes to before blockification and whether its box is a flow root:
/// for a script's specified value, written as the computed one is
/// ([`crate::serialize`]); `None` for a value the engine does not take.
pub fn parse_display_value(tokens: &[Token]) -> Option<(Display, bool)> {
    parse_display(tokens)
}

pub(super) fn parse_display(tokens: &[Token]) -> Option<(Display, bool)> {
    if let Some(multi) = parse_multi_keyword_display(tokens) {
        return Some(multi);
    }
    let display = match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "block" => Some(Display::Block),
        "inline" => Some(Display::Inline),
        "inline-block" => Some(Display::InlineBlock),
        "none" => Some(Display::None),
        "table" => Some(Display::Table),
        "inline-table" => Some(Display::InlineTable),
        "table-row-group" => Some(Display::TableRowGroup),
        "table-header-group" => Some(Display::TableHeaderGroup),
        "table-footer-group" => Some(Display::TableFooterGroup),
        "table-row" => Some(Display::TableRow),
        "table-column-group" => Some(Display::TableColumnGroup),
        "table-column" => Some(Display::TableColumn),
        "table-cell" => Some(Display::TableCell),
        "table-caption" => Some(Display::TableCaption),
        // The `-webkit-` forms are the Compatibility Standard's (§3.4.5).
        "flex" | "-webkit-flex" => Some(Display::Flex),
        "inline-flex" | "-webkit-inline-flex" => Some(Display::InlineFlex),
        "grid" => Some(Display::Grid),
        "inline-grid" => Some(Display::InlineGrid),
        // css-display-3 section 2.5 and its internal ruby values (D77).
        "contents" => Some(Display::Contents),
        "ruby-base" => Some(Display::RubyBase),
        "ruby-text" => Some(Display::RubyText),
        "ruby-base-container" => Some(Display::RubyBaseContainer),
        "ruby-text-container" => Some(Display::RubyTextContainer),
        // `run-in` is not taken: the reference browser does not take it
        // (D77), alone or with an inside value.
        _ => None,
    }?;
    Some((display, false))
}

/// `display`'s multi-keyword values (css-display-3 section 2, gap batch
/// E's `flow-root` and D77's): an outside value (`block` or `inline`)
/// and an inside one (`flow`, `flow-root`, `table`, `flex`, `grid`,
/// `ruby`, `math`), each at most once in either order, the outside one
/// `block` where it is left out but for `ruby` and `math`, which are
/// inline; or a list item, `list-item` with an outside value and `flow`
/// or `flow-root`. A lone keyword that is a legacy or a box value is
/// [`parse_display`]'s. The value and whether it is a flow root.
fn parse_multi_keyword_display(tokens: &[Token]) -> Option<(Display, bool)> {
    let mut outside = None::<bool>;
    let mut inside = None::<&'static str>;
    let mut list_item = false;
    let mut count = 0;
    for token in tokens {
        let Token::Ident(word) = token else {
            if matches!(token, Token::Whitespace) {
                continue;
            }
            return None;
        };
        count += 1;
        match word.to_ascii_lowercase().as_str() {
            "block" | "inline" if outside.is_none() => {
                outside = Some(word.eq_ignore_ascii_case("inline"));
            }
            "list-item" if !list_item => list_item = true,
            other if inside.is_none() => {
                inside = Some(match other {
                    "flow" => "flow",
                    "flow-root" => "flow-root",
                    "table" => "table",
                    "flex" => "flex",
                    "grid" => "grid",
                    "ruby" => "ruby",
                    "math" => "math",
                    _ => return None,
                });
            }
            _ => return None,
        }
    }
    // A single keyword of these is a legacy value or `flow-root`'s,
    // `flow`'s, `ruby`'s and `math`'s own: the table there names them.
    if count == 1 && !list_item && !matches!(inside, Some("flow" | "flow-root" | "ruby" | "math")) {
        return None;
    }
    let inline = outside.unwrap_or(matches!(inside, Some("ruby" | "math")) && !list_item);
    if list_item {
        return match inside {
            None | Some("flow") => Some((Display::list_item(inline), false)),
            Some("flow-root") => Some((Display::list_item(inline), true)),
            _ => None,
        };
    }
    Some(match (inside?, inline) {
        ("flow", false) => (Display::Block, false),
        ("flow", true) => (Display::Inline, false),
        ("flow-root", false) => (Display::Block, true),
        ("flow-root", true) => (Display::InlineBlock, false),
        ("table", false) => (Display::Table, false),
        ("table", true) => (Display::InlineTable, false),
        ("flex", false) => (Display::Flex, false),
        ("flex", true) => (Display::InlineFlex, false),
        ("grid", false) => (Display::Grid, false),
        ("grid", true) => (Display::InlineGrid, false),
        ("ruby", false) => (Display::BlockRuby, false),
        ("ruby", true) => (Display::Ruby, false),
        ("math", false) => (Display::BlockMath, false),
        _ => (Display::Math, false),
    })
}

/// `table-layout` (M12).
pub(super) fn parse_table_layout(tokens: &[Token]) -> Option<TableLayout> {
    match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "auto" => Some(TableLayout::Auto),
        "fixed" => Some(TableLayout::Fixed),
        _ => None,
    }
}

/// `border-collapse` (M12).
pub(super) fn parse_border_collapse(tokens: &[Token]) -> Option<BorderCollapse> {
    match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "separate" => Some(BorderCollapse::Separate),
        "collapse" => Some(BorderCollapse::Collapse),
        _ => None,
    }
}

/// `border-spacing` (M12): one or two non-negative lengths, horizontal
/// then vertical, one value standing for both (CSS2 §17.6.1). No
/// percentage.
pub(super) fn parse_border_spacing(
    tokens: &[Token],
    bases: &LengthBases<'_>,
) -> Option<BorderSpacing> {
    let groups = split_components(tokens);
    let (horizontal, vertical) = match groups.as_slice() {
        [one] => {
            let v = parse_non_negative_length_px(one, bases)?;
            (v, v)
        }
        [first, second] => (
            parse_non_negative_length_px(first, bases)?,
            parse_non_negative_length_px(second, bases)?,
        ),
        _ => return None,
    };
    Some(BorderSpacing {
        horizontal,
        vertical,
    })
}

/// `outline-style` (CSS UI 4 section 5.3).
pub(super) fn parse_outline_style(tokens: &[Token]) -> Option<OutlineStyle> {
    OutlineStyle::from_keyword(single_ident(tokens)?)
}

/// `outline-color`: a colour, or `auto` or `currentcolor`, `None` (CSS
/// UI 4 section 5.4); the reference browser's focus ring colour is
/// `-webkit-focus-ring-color`.
pub(super) fn parse_outline_color(tokens: &[Token], colors: Colors) -> Option<Option<Color>> {
    match single_ident(tokens) {
        Some(ident)
            if ident.eq_ignore_ascii_case("auto") || ident.eq_ignore_ascii_case("currentcolor") =>
        {
            Some(None)
        }
        _ => color_value(tokens, colors).map(Some),
    }
}

/// The `outline` shorthand (CSS UI 4 section 5.1): a colour, a style and
/// a width, each at most once, in any order; those left out are reset.
pub(super) fn apply_outline_shorthand(
    style: &mut ComputedStyle,
    tokens: &[Token],
    bases: &LengthBases<'_>,
) -> bool {
    let groups = split_components(tokens);
    if groups.is_empty() {
        return false;
    }
    let mut width = None;
    let mut outline_style = None;
    let mut color = None;
    for g in groups {
        if width.is_none()
            && let Some(w) = parse_border_width(&g, bases)
        {
            width = Some(w);
        } else if outline_style.is_none()
            && let Some(s) = parse_outline_style(&g)
        {
            outline_style = Some(s);
        } else if color.is_none()
            && let Some(c) = parse_outline_color(&g, bases.colors())
        {
            color = Some(c);
        } else {
            return false;
        }
    }
    let initial = Outline::default();
    let outline = style.outline_mut();
    outline.width = width.unwrap_or(initial.width);
    outline.style = outline_style.unwrap_or(initial.style);
    outline.color = color.flatten();
    true
}

/// `cursor` (CSS UI 4 section 4.1): `[ <url> [<x> <y>]? , ]*` and a
/// keyword; the images are not shown, so the keyword is the value.
pub(super) fn parse_cursor(
    tokens: &[Token],
) -> Option<(Cursor, Vec<crate::computed::CursorImage>)> {
    let mut parts = tokens.split(|token| matches!(token, Token::Comma));
    let last = parts.next_back()?;
    let mut images = Vec::new();
    for image in parts {
        let words: Vec<&Token> = trim(image)
            .iter()
            .filter(|t| !matches!(t, Token::Whitespace))
            .collect();
        let url = match words.first() {
            Some(Token::Url { value, bad: false }) => value.clone(),
            Some(Token::Function(name)) if name.eq_ignore_ascii_case("url") => match words.get(1) {
                Some(Token::String { value, bad: false }) => value.clone(),
                _ => return None,
            },
            _ => return None,
        };
        let rest = match words.first() {
            Some(Token::Function(_)) => &words[3.min(words.len())..],
            _ => &words[1..],
        };
        let number = |t: &Token| match t {
            Token::Number { value, .. } if value.is_finite() => Some(*value as f32),
            _ => None,
        };
        let hotspot = match rest {
            [] => None,
            [x, y] => Some([number(x)?, number(y)?]),
            _ => return None,
        };
        if images.len() < MAX_CURSOR_IMAGES {
            images.push((Arc::from(url.as_str()), hotspot));
        }
    }
    Some((Cursor::from_keyword(single_ident(last)?)?, images))
}

/// The most images a `cursor` keeps.
const MAX_CURSOR_IMAGES: usize = 16;

/// `caption-side` (M12): `top` or `bottom`; css-logical's `inline-start`
/// and `inline-end` are not accepted.
pub(super) fn parse_caption_side(tokens: &[Token]) -> Option<CaptionSide> {
    match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "top" => Some(CaptionSide::Top),
        "bottom" => Some(CaptionSide::Bottom),
        _ => None,
    }
}

/// `empty-cells` (M12).
pub(super) fn parse_empty_cells(tokens: &[Token]) -> Option<EmptyCells> {
    match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "show" => Some(EmptyCells::Show),
        "hide" => Some(EmptyCells::Hide),
        _ => None,
    }
}

/// `vertical-align` (M12): the eight keywords of CSS2 §10.8.1, a
/// length (negative allowed) or a percentage, the last kept as written
/// since it is of the line height.
pub(super) fn parse_vertical_align(
    tokens: &[Token],
    bases: &LengthBases<'_>,
) -> Option<VerticalAlign> {
    if let Some(ident) = single_ident(tokens) {
        return match ident.to_ascii_lowercase().as_str() {
            "baseline" => Some(VerticalAlign::Baseline),
            "sub" => Some(VerticalAlign::Sub),
            "super" => Some(VerticalAlign::Super),
            "top" => Some(VerticalAlign::Top),
            "text-top" => Some(VerticalAlign::TextTop),
            "middle" => Some(VerticalAlign::Middle),
            "bottom" => Some(VerticalAlign::Bottom),
            "text-bottom" => Some(VerticalAlign::TextBottom),
            "-webkit-baseline-middle" => Some(VerticalAlign::BaselineMiddle),
            _ => None,
        };
    }
    length_percentage(tokens, bases, Range::All).map(|v| match v {
        LengthPercentage::Px(px) => VerticalAlign::Length(px),
        LengthPercentage::Percent(p) => VerticalAlign::Percent(p),
        LengthPercentage::Calc(c) => VerticalAlign::Calc(c),
    })
}

/// The edge array index of `top`, `right`, `bottom` or `left`.
pub(super) fn edge_index(name: &str) -> usize {
    match name {
        "top" => TOP,
        "right" => RIGHT,
        "bottom" => BOTTOM,
        _ => LEFT,
    }
}

/// `direction` (Writing Modes 4 section 2.1, D74): `ltr` or `rtl`.
pub(super) fn parse_direction(tokens: &[Token]) -> Option<Direction> {
    match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "ltr" => Some(Direction::Ltr),
        "rtl" => Some(Direction::Rtl),
        _ => None,
    }
}

/// A `direction` declaration's value, a CSS-wide keyword's among them,
/// for an element whose parent's style is `parent`: `None` when it is
/// not one the property takes.
pub(super) fn parse_direction_value(tokens: &[Token], parent: &ComputedStyle) -> Option<Direction> {
    match css_wide_keyword(tokens) {
        Some(CssWide::Initial) => Some(Direction::Ltr),
        Some(CssWide::Inherit | CssWide::Unset) => Some(parent.direction),
        None => parse_direction(tokens),
    }
}

/// The physical side a flow-relative value of `float` or `clear` is
/// in a box whose containing block's direction is `direction`.
fn inline_side(word: &str, direction: Direction) -> Option<(bool, InlineSide)> {
    let side = match word {
        "inline-start" => InlineSide::Start,
        "inline-end" => InlineSide::End,
        _ => return None,
    };
    let left = (side == InlineSide::Start) == (direction == Direction::Ltr);
    Some((left, side))
}

/// `float` (M11.1), with the flow-relative values (CSS Logical 1 section
/// 3, D74) made the physical side `direction`, the parent's, makes them.
pub(super) fn parse_float(
    tokens: &[Token],
    direction: Direction,
) -> Option<(Float, Option<InlineSide>)> {
    let word = single_ident(tokens)?.to_ascii_lowercase();
    if let Some((left, side)) = inline_side(&word, direction) {
        return Some((if left { Float::Left } else { Float::Right }, Some(side)));
    }
    let float = match word.as_str() {
        "none" => Float::None,
        "left" => Float::Left,
        "right" => Float::Right,
        _ => return None,
    };
    Some((float, None))
}

/// `clear` (M11.1), its flow-relative values as `float`'s.
pub(super) fn parse_clear(
    tokens: &[Token],
    direction: Direction,
) -> Option<(Clear, Option<InlineSide>)> {
    let word = single_ident(tokens)?.to_ascii_lowercase();
    if let Some((left, side)) = inline_side(&word, direction) {
        return Some((if left { Clear::Left } else { Clear::Right }, Some(side)));
    }
    let clear = match word.as_str() {
        "none" => Clear::None,
        "left" => Clear::Left,
        "right" => Clear::Right,
        "both" => Clear::Both,
        _ => return None,
    };
    Some((clear, None))
}

/// `resize` (CSS UI 4 section 5.1), with the flow-relative `block` and
/// `inline` (CSS Logical 1 section 3).
pub(super) fn parse_resize(tokens: &[Token]) -> Option<Resize> {
    Some(match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "none" => Resize::None,
        "both" => Resize::Both,
        "horizontal" => Resize::Horizontal,
        "vertical" => Resize::Vertical,
        "block" => Resize::Block,
        "inline" => Resize::Inline,
        _ => return None,
    })
}

/// `position` (M11.3 to M11.5).
pub(super) fn parse_position(tokens: &[Token]) -> Option<Position> {
    match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "static" => Some(Position::Static),
        "relative" => Some(Position::Relative),
        "absolute" => Some(Position::Absolute),
        "fixed" => Some(Position::Fixed),
        "sticky" => Some(Position::Sticky),
        _ => None,
    }
}

/// `z-index` (M11.6): `auto`, or an integer; `Some(None)` is `auto`.
pub(super) fn parse_z_index(tokens: &[Token], bases: &LengthBases<'_>) -> Option<Option<i32>> {
    if is_auto(tokens) {
        return Some(None);
    }
    integer(tokens, bases).map(Some)
}

/// A lone `<integer>`, one beyond what an `i32` holds clamped to it
/// (css-values-4 §5: a value outside the range an implementation
/// supports is clamped, not dropped); or a math function, whose number
/// is rounded to the nearest integer, a half towards positive infinity
/// (§10.9).
pub(super) fn integer(tokens: &[Token], bases: &LengthBases<'_>) -> Option<i32> {
    let value = match math(tokens, Want::Number, bases, None) {
        Some(calc::Computed::Value(v)) => (v + 0.5).floor(),
        _ => match single_token(tokens)? {
            Token::Number {
                value,
                is_integer: true,
            } => *value,
            _ => return None,
        },
    };
    Some(value.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32)
}

/// `box-sizing` (M10.2).
pub(super) fn parse_box_sizing(tokens: &[Token]) -> Option<BoxSizing> {
    match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "content-box" => Some(BoxSizing::ContentBox),
        "border-box" => Some(BoxSizing::BorderBox),
        _ => None,
    }
}

/// A size keyword of css-sizing-3 §3.2 (M17), shared by [`Size`] and
/// [`MaxSize`].
fn size_keyword(name: &str) -> Option<Size> {
    match name.to_ascii_lowercase().as_str() {
        "min-content" => Some(Size::MinContent),
        "max-content" => Some(Size::MaxContent),
        "fit-content" => Some(Size::FitContent),
        _ => None,
    }
}

/// `width`, `height`, `min-width` and `min-height` (M10.3, M17): `auto`,
/// a non-negative length or percentage, or `min-content`,
/// `max-content` or `fit-content` (css-sizing-3 §3.2).
pub(super) fn parse_size(tokens: &[Token], bases: &LengthBases<'_>) -> Option<Size> {
    if let Some(name) = single_ident(tokens) {
        if name.eq_ignore_ascii_case("auto") {
            return Some(Size::Auto);
        }
        return size_keyword(name);
    }
    parse_non_negative_length_percentage(tokens, bases).map(|v| match v {
        LengthPercentage::Px(px) => Size::Px(px),
        LengthPercentage::Percent(p) => Size::Percent(p),
        LengthPercentage::Calc(c) => Size::Calc(c),
    })
}

/// `max-width` and `max-height` (M10.3, M17): `none`, a non-negative
/// length or percentage, or an intrinsic keyword.
pub(super) fn parse_max_size(tokens: &[Token], bases: &LengthBases<'_>) -> Option<MaxSize> {
    if let Some(name) = single_ident(tokens) {
        if name.eq_ignore_ascii_case("none") {
            return Some(MaxSize::None);
        }
        return size_keyword(name).map(|keyword| match keyword {
            Size::MinContent => MaxSize::MinContent,
            Size::MaxContent => MaxSize::MaxContent,
            _ => MaxSize::FitContent,
        });
    }
    parse_non_negative_length_percentage(tokens, bases).map(|v| match v {
        LengthPercentage::Px(px) => MaxSize::Px(px),
        LengthPercentage::Percent(p) => MaxSize::Percent(p),
        LengthPercentage::Calc(c) => MaxSize::Calc(c),
    })
}

/// `flex-direction` (css-flexbox-1 §5.1, M17).
pub(super) fn parse_flex_direction(tokens: &[Token]) -> Option<FlexDirection> {
    match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "row" => Some(FlexDirection::Row),
        "row-reverse" => Some(FlexDirection::RowReverse),
        "column" => Some(FlexDirection::Column),
        "column-reverse" => Some(FlexDirection::ColumnReverse),
        _ => None,
    }
}

/// `flex-wrap` (css-flexbox-1 §5.2, M17).
pub(super) fn parse_flex_wrap(tokens: &[Token]) -> Option<FlexWrap> {
    match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "nowrap" => Some(FlexWrap::NoWrap),
        "wrap" => Some(FlexWrap::Wrap),
        "wrap-reverse" => Some(FlexWrap::WrapReverse),
        _ => None,
    }
}

/// `flex-flow` (css-flexbox-1 §5.3, M17): a direction, a wrap, or both
/// in either order, each at most once; the one left out takes its
/// initial value.
pub(super) fn parse_flex_flow(tokens: &[Token]) -> Option<(FlexDirection, FlexWrap)> {
    let groups = split_components(tokens);
    if groups.is_empty() {
        return None;
    }
    // Each part at most once: a third is always a repeat.
    let (mut direction, mut wrap) = (None, None);
    for g in &groups {
        if direction.is_none()
            && let Some(d) = parse_flex_direction(g)
        {
            direction = Some(d);
        } else if wrap.is_none()
            && let Some(w) = parse_flex_wrap(g)
        {
            wrap = Some(w);
        } else {
            return None;
        }
    }
    Some((
        direction.unwrap_or(FlexDirection::Row),
        wrap.unwrap_or(FlexWrap::NoWrap),
    ))
}

/// `order` (css-flexbox-1 §5.4, M17): an integer.
pub(super) fn parse_order(tokens: &[Token], bases: &LengthBases<'_>) -> Option<i32> {
    integer(tokens, bases)
}

/// A flex factor (`flex-grow`, `flex-shrink`; css-flexbox-1 §7.2): a
/// number not below zero, as large as `f32` holds.
fn flex_factor(value: f64) -> Option<f32> {
    (value.is_finite() && value >= 0.0).then(|| value.min(f32::MAX as f64) as f32)
}

/// A flex factor in `tokens`: `None` when they are not a number,
/// `Some(None)` when they are one no factor can be. A math function's
/// number is fitted to a factor's range (M21.2).
fn factor(tokens: &[Token], bases: &LengthBases<'_>) -> Option<Option<f32>> {
    if let Some(Token::Number { value, .. }) = single_token(tokens) {
        return Some(flex_factor(*value));
    }
    match math(tokens, Want::Number, bases, None)? {
        calc::Computed::Value(v) => Some(Some(v.clamp(0.0, f64::from(f32::MAX)) as f32)),
        _ => None,
    }
}

/// `flex-grow` and `flex-shrink` alone.
pub(super) fn parse_flex_factor(tokens: &[Token], bases: &LengthBases<'_>) -> Option<f32> {
    factor(tokens, bases)?
}

/// `flex-basis` (css-flexbox-1 §7.2.3, M17): `content`, or what `width`
/// takes.
pub(super) fn parse_flex_basis(tokens: &[Token], bases: &LengthBases<'_>) -> Option<FlexBasis> {
    if single_ident(tokens).is_some_and(|s| s.eq_ignore_ascii_case("content")) {
        return Some(FlexBasis::Content);
    }
    parse_size(tokens, bases).map(FlexBasis::Size)
}

/// The `flex` shorthand (css-flexbox-1 §7.1, M17): `none`, `auto`, or
/// a grow factor followed at once by an optional shrink factor, and a
/// basis before or after them. A unitless zero is a factor unless two
/// came before it. The grow and shrink factors left out are `1`, and a
/// basis left out is `0%`: the draft says `0`, but the
/// web-platform-tests and the browsers have `0%`.
pub(super) fn parse_flex(
    tokens: &[Token],
    bases: &LengthBases<'_>,
) -> Option<(f32, f32, FlexBasis)> {
    if let Some(keyword) = single_ident(tokens) {
        match keyword.to_ascii_lowercase().as_str() {
            "none" => return Some((0.0, 0.0, FlexBasis::Size(Size::Auto))),
            "auto" => return Some((1.0, 1.0, FlexBasis::Size(Size::Auto))),
            _ => {}
        }
    }
    let groups = split_components(tokens);
    if groups.is_empty() || groups.len() > 3 {
        return None;
    }
    let (mut grow, mut shrink, mut basis) = (None, None, None);
    let mut after_grow = false;
    for g in &groups {
        if let Some(value) = factor(g, bases)
            && !(grow.is_some() && shrink.is_some())
        {
            if grow.is_none() {
                grow = Some(value?);
                after_grow = true;
                continue;
            }
            if after_grow {
                shrink = Some(value?);
                after_grow = false;
                continue;
            }
            // A factor that is neither the grow factor nor the shrink
            // factor right after it.
            return None;
        }
        after_grow = false;
        if basis.is_some() {
            return None;
        }
        basis = Some(parse_flex_basis(g, bases)?);
    }
    Some((
        grow.unwrap_or(1.0),
        shrink.unwrap_or(1.0),
        basis.unwrap_or(FlexBasis::Size(Size::Percent(0.0))),
    ))
}

/// A positional alignment keyword (css-align-3 §4.1).
fn align_position(name: &str) -> Option<AlignPosition> {
    match name.to_ascii_lowercase().as_str() {
        "center" => Some(AlignPosition::Center),
        "start" => Some(AlignPosition::Start),
        "end" => Some(AlignPosition::End),
        "self-start" => Some(AlignPosition::SelfStart),
        "self-end" => Some(AlignPosition::SelfEnd),
        "flex-start" => Some(AlignPosition::FlexStart),
        "flex-end" => Some(AlignPosition::FlexEnd),
        "left" => Some(AlignPosition::Left),
        "right" => Some(AlignPosition::Right),
        _ => None,
    }
}

/// The identifiers of `groups`, one per group, or `None` when a group
/// is anything else.
pub(super) fn idents(groups: &[Vec<Token>]) -> Option<Vec<String>> {
    groups
        .iter()
        .map(|g| single_ident(g).map(str::to_ascii_lowercase))
        .collect()
}

/// `baseline`, `first baseline` or `last baseline` (css-align-3 §4.2).
pub(super) fn baseline_position(words: &[String]) -> Option<BaselinePosition> {
    match words {
        [b] if b == "baseline" => Some(BaselinePosition::First),
        [f, b] if f == "first" && b == "baseline" => Some(BaselinePosition::First),
        [l, b] if l == "last" && b == "baseline" => Some(BaselinePosition::Last),
        _ => None,
    }
}

/// `[ safe | unsafe ]? <position>`, the position one of `allowed`
/// (css-align-3 §4.4).
pub(super) fn positional(
    words: &[String],
    allowed: &[AlignPosition],
) -> Option<(AlignPosition, OverflowAlign)> {
    let (overflow, position) = match words {
        [p] => (OverflowAlign::Default, p),
        [o, p] if o == "safe" => (OverflowAlign::Safe, p),
        [o, p] if o == "unsafe" => (OverflowAlign::Unsafe, p),
        _ => return None,
    };
    let position = align_position(position).filter(|p| allowed.contains(p))?;
    Some((position, overflow))
}

/// `justify-content` (`justify`) or `align-content` (css-align-3 §5.1,
/// M17), from its words: `justify-content` takes `left` and `right`
/// and no baseline.
pub(super) fn content_alignment(words: &[String], justify: bool) -> Option<ContentAlignment> {
    use AlignPosition::*;
    if let [w] = words {
        match w.as_str() {
            "normal" => return Some(ContentAlignment::Normal),
            "space-between" => return Some(ContentAlignment::SpaceBetween),
            "space-around" => return Some(ContentAlignment::SpaceAround),
            "space-evenly" => return Some(ContentAlignment::SpaceEvenly),
            "stretch" => return Some(ContentAlignment::Stretch),
            _ => {}
        }
    }
    if !justify && let Some(b) = baseline_position(words) {
        return Some(ContentAlignment::Baseline(b));
    }
    let allowed: &[AlignPosition] = if justify {
        &[Center, Start, End, FlexStart, FlexEnd, Left, Right]
    } else {
        &[Center, Start, End, FlexStart, FlexEnd]
    };
    positional(words, allowed).map(|(p, o)| ContentAlignment::Position(p, o))
}

/// `align-items`, or `align-self` with `auto` (css-align-3 §6, M17),
/// from its words.
pub(super) fn self_alignment(words: &[String], allow_auto: bool) -> Option<SelfAlignment> {
    use AlignPosition::*;
    if let [w] = words {
        match w.as_str() {
            "auto" if allow_auto => return Some(SelfAlignment::Auto),
            "normal" => return Some(SelfAlignment::Normal),
            "stretch" => return Some(SelfAlignment::Stretch),
            _ => {}
        }
    }
    if let Some(b) = baseline_position(words) {
        return Some(SelfAlignment::Baseline(b));
    }
    positional(
        words,
        &[Center, Start, End, SelfStart, SelfEnd, FlexStart, FlexEnd],
    )
    .map(|(p, o)| SelfAlignment::Position(p, o))
}

/// A two-part alignment shorthand's words split at the first place
/// where both halves parse: `first(words[..k])` and `second(words[k..])`,
/// the second `None` when it is left out.
fn split_pair<A, B>(
    words: &[String],
    first: impl Fn(&[String]) -> Option<A>,
    second: impl Fn(&[String]) -> Option<B>,
) -> Option<(A, Option<B>)> {
    (1..=words.len()).find_map(|k| {
        let a = first(&words[..k])?;
        if k == words.len() {
            return Some((a, None));
        }
        Some((a, Some(second(&words[k..])?)))
    })
}

/// `place-content` (css-align-3 §5.2, M17): `align-content`, then
/// `justify-content`, which when left out is the first value, or
/// `start` when that is a baseline.
pub(super) fn parse_place_content(
    tokens: &[Token],
) -> Option<(ContentAlignment, ContentAlignment)> {
    let words = idents(&split_components(tokens))?;
    let (align, justify) = split_pair(
        &words,
        |w| content_alignment(w, false),
        |w| content_alignment(w, true),
    )?;
    let justify = justify.unwrap_or(match align {
        ContentAlignment::Baseline(_) => {
            ContentAlignment::Position(AlignPosition::Start, OverflowAlign::Default)
        }
        other => other,
    });
    Some((align, justify))
}

/// `place-items` (css-align-3 §6.3, M17; the justify half since M18):
/// the `align-items` value, then the `justify-items` value, the first
/// value again when it is left out, a bare `legacy` computing against
/// `parent`, the parent's `justify-items`.
pub(super) fn parse_place_items(
    tokens: &[Token],
    parent: JustifyItems,
) -> Option<(SelfAlignment, JustifyItems)> {
    let words = idents(&split_components(tokens))?;
    let (align, justify) = split_pair(
        &words,
        |w| self_alignment(w, false),
        |w| grid::justify_items(w, parent),
    )?;
    let justify = match justify {
        Some(justify) => justify,
        None => grid::justify_items(&words, parent)?,
    };
    Some((align, justify))
}

/// `place-self` (css-align-3 §6.2.1, M17; the justify half since M18):
/// the `align-self` value, then the `justify-self` value, the first
/// value again when it is left out.
pub(super) fn parse_place_self(tokens: &[Token]) -> Option<(SelfAlignment, SelfAlignment)> {
    let words = idents(&split_components(tokens))?;
    let (align, justify) = split_pair(
        &words,
        |w| self_alignment(w, true),
        |w| grid::justify_self(w, true),
    )?;
    let justify = match justify {
        Some(justify) => justify,
        None => grid::justify_self(&words, true)?,
    };
    Some((align, justify))
}

/// `row-gap` and `column-gap` (CSS Gaps 1 §2, M17): `normal`, or a
/// non-negative length or percentage. The outer `Option` is "parsed at
/// all"; the inner is `None` for `normal`.
pub(super) fn parse_gap(
    tokens: &[Token],
    bases: &LengthBases<'_>,
) -> Option<Option<LengthPercentage>> {
    if is_normal(tokens) {
        return Some(None);
    }
    parse_non_negative_length_percentage(tokens, bases).map(Some)
}

/// The `gap` shorthand: the row gap, then the column gap, which is the
/// row gap when left out.
pub(super) fn parse_gap_shorthand(
    tokens: &[Token],
    bases: &LengthBases<'_>,
) -> Option<(Option<LengthPercentage>, Option<LengthPercentage>)> {
    match split_components(tokens).as_slice() {
        [row] => {
            let row = parse_gap(row, bases)?;
            Some((row.clone(), row))
        }
        [row, column] => Some((parse_gap(row, bases)?, parse_gap(column, bases)?)),
        _ => None,
    }
}

/// The name a property `name` (lowercase) is known by: an alias's
/// property, every other name as it is (M25, a script's `style`).
pub fn property_name(name: &str) -> &str {
    canonical_name(name)
}

/// The name a property is known by here: a `-webkit-` alias the
/// Compatibility Standard requires (§3.4.1), or a legacy gap name
/// css-align-3 §8.3 requires (M18), as the property itself, every other
/// name as it is.
pub(crate) fn canonical_name(name: &str) -> &str {
    match name {
        "grid-row-gap" => "row-gap",
        "grid-column-gap" => "column-gap",
        "grid-gap" => "gap",
        "-webkit-align-content" => "align-content",
        "-webkit-align-items" => "align-items",
        "-webkit-align-self" => "align-self",
        "-webkit-flex" => "flex",
        "-webkit-flex-basis" => "flex-basis",
        "-webkit-flex-direction" => "flex-direction",
        "-webkit-flex-flow" => "flex-flow",
        "-webkit-flex-grow" => "flex-grow",
        "-webkit-flex-shrink" => "flex-shrink",
        "-webkit-flex-wrap" => "flex-wrap",
        "-webkit-justify-content" => "justify-content",
        "-webkit-order" => "order",
        "-webkit-box-sizing" => "box-sizing",
        "-webkit-appearance" => "appearance",
        "word-wrap" => "overflow-wrap",
        "-webkit-transform" => "transform",
        "-webkit-transform-origin" => "transform-origin",
        "-webkit-transform-style" => "transform-style",
        "-webkit-perspective" => "perspective",
        "-webkit-perspective-origin" => "perspective-origin",
        "-webkit-backface-visibility" => "backface-visibility",
        // Color Adjust 1's legacy name.
        "-webkit-print-color-adjust" => "print-color-adjust",
        // The Compatibility Standard's for transitions and animations
        // (M22).
        "-webkit-transition" => "transition",
        "-webkit-transition-delay" => "transition-delay",
        "-webkit-transition-duration" => "transition-duration",
        "-webkit-transition-property" => "transition-property",
        "-webkit-transition-timing-function" => "transition-timing-function",
        "-webkit-animation" => "animation",
        "-webkit-animation-name" => "animation-name",
        "-webkit-animation-duration" => "animation-duration",
        "-webkit-animation-timing-function" => "animation-timing-function",
        "-webkit-animation-iteration-count" => "animation-iteration-count",
        "-webkit-animation-direction" => "animation-direction",
        "-webkit-animation-play-state" => "animation-play-state",
        "-webkit-animation-delay" => "animation-delay",
        "-webkit-animation-fill-mode" => "animation-fill-mode",
        // The rest of the aliases the reference browser keeps, each the
        // name of the property it writes (a probe of Chrome 156).
        "-webkit-filter" => "filter",
        "-webkit-box-shadow" => "box-shadow",
        "-webkit-border-radius" => "border-radius",
        "-webkit-border-top-left-radius" => "border-top-left-radius",
        "-webkit-border-top-right-radius" => "border-top-right-radius",
        "-webkit-border-bottom-left-radius" => "border-bottom-left-radius",
        "-webkit-border-bottom-right-radius" => "border-bottom-right-radius",
        "-webkit-background-size" => "background-size",
        "-webkit-background-origin" => "background-origin",
        "-webkit-background-clip" => "background-clip",
        "-webkit-clip-path" => "clip-path",
        "-webkit-font-feature-settings" => "font-feature-settings",
        "-webkit-column-count" => "column-count",
        "-webkit-column-gap" => "column-gap",
        "-webkit-column-width" => "column-width",
        "-webkit-columns" => "columns",
        "-webkit-column-rule" => "column-rule",
        "-webkit-column-rule-color" => "column-rule-color",
        "-webkit-column-rule-style" => "column-rule-style",
        "-webkit-column-rule-width" => "column-rule-width",
        "-webkit-column-span" => "column-span",
        "-webkit-shape-outside" => "shape-outside",
        "-webkit-shape-margin" => "shape-margin",
        "-webkit-shape-image-threshold" => "shape-image-threshold",
        "-webkit-text-emphasis" => "text-emphasis",
        "-webkit-text-emphasis-color" => "text-emphasis-color",
        "-webkit-text-emphasis-style" => "text-emphasis-style",
        "-webkit-text-emphasis-position" => "text-emphasis-position",
        "-webkit-opacity" => "opacity",
        "-webkit-mask" => "mask",
        "-webkit-mask-image" => "mask-image",
        "-webkit-mask-size" => "mask-size",
        "-webkit-mask-position" => "mask-position",
        "-webkit-mask-repeat" => "mask-repeat",
        "-webkit-mask-clip" => "mask-clip",
        "-webkit-mask-origin" => "mask-origin",
        "-webkit-mask-composite" => "mask-composite",
        "-webkit-user-select" => "user-select",
        "-webkit-text-size-adjust" => "text-size-adjust",
        "-webkit-margin-start" => "margin-inline-start",
        "-webkit-margin-end" => "margin-inline-end",
        "-webkit-padding-start" => "padding-inline-start",
        "-webkit-padding-end" => "padding-inline-end",
        "-webkit-logical-width" => "inline-size",
        "-webkit-logical-height" => "block-size",
        "-webkit-min-logical-width" => "min-inline-size",
        "-webkit-max-logical-width" => "max-inline-size",
        "-webkit-border-start" => "border-inline-start",
        "-webkit-border-end" => "border-inline-end",
        other => other,
    }
}

/// A keyframe's `animation-timing-function` (Animations 1 §3.2, M22),
/// read apart from any element: a math function's lengths against the
/// initial font size and the default viewport; a list's first item.
pub(crate) fn keyframe_easing(tokens: &[Token]) -> Option<crate::easing::Easing> {
    easings_apart(tokens)?.into_iter().next()
}

/// A list of easing functions read apart from any element, as
/// [`keyframe_easing`] reads one; `None` when it does not parse.
pub(crate) fn easings_apart(tokens: &[Token]) -> Option<Vec<crate::easing::Easing>> {
    apart(|bases| motion::parse_easings(tokens, bases))
}

/// A `<number>` read apart from any element, a math function's among
/// them, as [`keyframe_easing`] reads an easing; `None` when it is none.
pub(crate) fn number_apart(tokens: &[Token]) -> Option<f64> {
    match tokens {
        [Token::Number { value, .. }] => Some(*value),
        _ if calc::is_math_function(tokens) => {
            apart(
                |bases| match calc::parse(tokens, calc::Want::Number)?.compute(bases, None) {
                    calc::Computed::Value(n) => Some(n),
                    _ => None,
                },
            )
        }
        _ => None,
    }
}

/// The initial style with the declarations of `text` applied, read
/// apart from any element as [`keyframe_easing`] reads an easing: what
/// a composite operation adds a value onto as its zero (D75).
pub(crate) fn style_apart(text: &str) -> ComputedStyle {
    let parent = ComputedStyle::default();
    let mut style = ComputedStyle::default();
    let declarations = css::parse_style_attribute(text).unwrap_or_default();
    apart(|bases| {
        for declaration in &declarations {
            apply_declaration(
                &mut style,
                canonical_name(&declaration.name),
                &declaration.value,
                bases,
                &parent,
                &mut [true; 4],
            );
        }
    });
    style
}

/// The longhands `declarations` set, each with its computed value as
/// `getComputedStyle` writes it, the declarations applied onto `base`
/// apart from any element, and the custom properties' values as their
/// tokens: what `getKeyframes` gives of a CSS animation's keyframe or of
/// a computed value (Animations 2 section 4.1). Each property once, at
/// its first place, its last declaration's value.
pub fn declared_values(
    base: &ComputedStyle,
    declarations: &[css::Declaration],
) -> Vec<(String, String)> {
    let mut style = base.clone();
    let mut names: Vec<String> = Vec::new();
    let mut custom: Vec<(String, String)> = Vec::new();
    apart(|bases| {
        for declaration in declarations {
            let name = canonical_name(&declaration.name);
            if custom::is_custom_property_name(name) {
                custom.retain(|(n, _)| n != name);
                custom.push((
                    name.to_owned(),
                    crate::serialize::tokens(&declaration.value),
                ));
                continue;
            }
            // Its `var()`s of the element's custom properties.
            let specified = substituted(
                &declaration.value,
                None,
                name,
                base.custom.as_ref(),
                bases.resolution,
            );
            let value: &[Token] = match &specified {
                Specified::Written(value) => value,
                Specified::Substituted(value) => value,
                Specified::Invalid | Specified::Ignored => continue,
            };
            // The font size has a pass of its own in the cascade.
            if name == "font-size" {
                let Some(size) =
                    declared_font_size(Specified::Written(value), false, base, bases.resolution)
                else {
                    continue;
                };
                style.font_size_px = size;
            } else if !apply_declaration(&mut style, name, value, bases, base, &mut [true; 4]) {
                continue;
            }
            for longhand in crate::animate::longhands_of(name) {
                if longhand.is_animatable() && !names.iter().any(|n| n == longhand.name()) {
                    names.push(longhand.name().to_owned());
                }
            }
        }
    });
    let mut out: Vec<(String, String)> = names
        .into_iter()
        .filter_map(|name| {
            let value = crate::serialize::computed_value(&style, &name)?;
            Some((name, value))
        })
        .collect();
    out.extend(custom);
    out
}

/// `f` of the bases a value is read with apart from any element: a math
/// function's lengths against the initial font size and the default
/// viewport.
fn apart<T>(f: impl FnOnce(&LengthBases<'_>) -> T) -> T {
    let context = CascadeContext::default();
    let viewport_used = Cell::new(false);
    let substitutions = Substitutions::new(0);
    let initial = ComputedStyle::default().font_size_px;
    let resolution = Resolution {
        rem: initial,
        root: false,
        page_scheme: None,
        context: &context,
        viewport_used: &viewport_used,
        fonts_used: None,
        root_font: None,
        root_size: initial,
        scheme_read: None,
        attributes: &[],
        substitutions: &substitutions,
        containers: None,
        units_from: None,
        containers_used: &viewport_used,
    };
    let bases = LengthBases {
        em: initial,
        font: crate::computed::initial_font(),
        line: (crate::computed::initial_font(), initial),
        resolution: &resolution,
        color: Color::BLACK,
        dark: false,
    };
    f(&bases)
}

/// `overflow` (M9.3): the four keywords, one value for both axes. The
/// two-value form of css-overflow-3 (`overflow: hidden visible`) and
/// `clip` are not accepted yet.
/// The `overflow` shorthand's one or two keywords: across, then down.
pub(super) fn parse_overflow_pair(tokens: &[Token]) -> Option<(Overflow, Overflow)> {
    let words: Vec<&Token> = tokens
        .iter()
        .filter(|t| !matches!(t, Token::Whitespace))
        .collect();
    let one = |t: &Token| parse_overflow(std::slice::from_ref(t));
    match words[..] {
        [x] => one(x).map(|x| (x, x)),
        [x, y] => Some((one(x)?, one(y)?)),
        _ => None,
    }
}

pub(super) fn parse_overflow(tokens: &[Token]) -> Option<Overflow> {
    match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "visible" => Some(Overflow::Visible),
        "hidden" => Some(Overflow::Hidden),
        "scroll" => Some(Overflow::Scroll),
        "auto" => Some(Overflow::Auto),
        "clip" => Some(Overflow::Clip),
        _ => None,
    }
}

/// A `text-align` value (css-text-3 §7.1, M21.7): one of
/// `text-align-all`'s, `match-parent`, or `justify-all`, which only the
/// shorthand takes.
pub(super) enum TextAlignValue {
    Align(TextAlign),
    MatchParent,
    JustifyAll,
    /// `-webkit-left`, `-webkit-right`, `-webkit-center` (D60).
    Legacy(TextAlign, crate::computed::LegacyAlign),
}

pub(super) fn parse_text_align(tokens: &[Token]) -> Option<TextAlignValue> {
    Some(match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "start" => TextAlignValue::Align(TextAlign::Start),
        "end" => TextAlignValue::Align(TextAlign::End),
        "left" => TextAlignValue::Align(TextAlign::Left),
        "right" => TextAlignValue::Align(TextAlign::Right),
        "center" => TextAlignValue::Align(TextAlign::Center),
        "justify" => TextAlignValue::Align(TextAlign::Justify),
        "match-parent" => TextAlignValue::MatchParent,
        "-webkit-left" => {
            TextAlignValue::Legacy(TextAlign::Left, crate::computed::LegacyAlign::Left)
        }
        "-webkit-right" => {
            TextAlignValue::Legacy(TextAlign::Right, crate::computed::LegacyAlign::Right)
        }
        "-webkit-center" => {
            TextAlignValue::Legacy(TextAlign::Center, crate::computed::LegacyAlign::Center)
        }
        "justify-all" => TextAlignValue::JustifyAll,
        _ => return None,
    })
}

/// `text-align-last: match-parent`: the parent's value, `start` and
/// `end` made `left` or `right` by its direction; `auto` stays.
pub(super) fn matched_last(parent: &ComputedStyle) -> TextAlignLast {
    match parent.text_align_last {
        TextAlignLast::Auto => TextAlignLast::Auto,
        TextAlignLast::Align(align) => TextAlignLast::Align(align.matched(parent.direction)),
    }
}

/// `text-justify` (css-text-3 §7.4, M21.7); `distribute` is
/// `inter-character`.
pub(super) fn parse_text_justify(tokens: &[Token]) -> Option<TextJustify> {
    match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "auto" => Some(TextJustify::Auto),
        "none" => Some(TextJustify::None),
        "inter-word" => Some(TextJustify::InterWord),
        "inter-character" | "distribute" => Some(TextJustify::InterCharacter),
        _ => None,
    }
}

/// `white-space` (CSS Text 4 section 3): one of its six keywords, or a
/// `white-space-collapse` value and a `text-wrap-mode` one, in either
/// order, each at most once, the one left out initial.
pub(super) fn parse_white_space(tokens: &[Token]) -> Option<WhiteSpace> {
    let words = split_components(tokens);
    if let [one] = words.as_slice() {
        let keyword = match single_ident(one)?.to_ascii_lowercase().as_str() {
            "normal" => Some(WhiteSpace::NORMAL),
            "pre" => Some(WhiteSpace::PRE),
            "pre-wrap" => Some(WhiteSpace::PRE_WRAP),
            "pre-line" => Some(WhiteSpace::PRE_LINE),
            "nowrap" => Some(WhiteSpace::NOWRAP),
            "break-spaces" => Some(WhiteSpace::BREAK_SPACES),
            _ => None,
        };
        if keyword.is_some() {
            return keyword;
        }
    }
    let (mut collapse, mut wrap) = (None, None);
    for word in &words {
        if let Some(c) = parse_white_space_collapse(word) {
            if collapse.replace(c).is_some() {
                return None;
            }
        } else if wrap.replace(parse_text_wrap_mode(word)?).is_some() {
            return None;
        }
    }
    (!words.is_empty()).then(|| WhiteSpace {
        collapse: collapse.unwrap_or(WhiteSpaceCollapse::Collapse),
        wrap: wrap.unwrap_or(true),
    })
}

/// `white-space-collapse`.
pub(super) fn parse_white_space_collapse(tokens: &[Token]) -> Option<WhiteSpaceCollapse> {
    Some(match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "collapse" => WhiteSpaceCollapse::Collapse,
        "preserve" => WhiteSpaceCollapse::Preserve,
        "preserve-breaks" => WhiteSpaceCollapse::PreserveBreaks,
        "break-spaces" => WhiteSpaceCollapse::BreakSpaces,
        "preserve-spaces" => WhiteSpaceCollapse::PreserveSpaces,
        _ => return None,
    })
}

/// `text-wrap-mode`: whether lines wrap.
pub(super) fn parse_text_wrap_mode(tokens: &[Token]) -> Option<bool> {
    match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "wrap" => Some(true),
        "nowrap" => Some(false),
        _ => None,
    }
}

/// `overflow-wrap`.
pub(super) fn parse_overflow_wrap(tokens: &[Token]) -> Option<crate::computed::OverflowWrap> {
    use crate::computed::OverflowWrap as O;
    Some(match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "normal" => O::Normal,
        "anywhere" => O::Anywhere,
        "break-word" => O::BreakWord,
        _ => return None,
    })
}

/// `word-break`.
pub(super) fn parse_word_break(tokens: &[Token]) -> Option<crate::computed::WordBreak> {
    use crate::computed::WordBreak as W;
    Some(match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "normal" => W::Normal,
        "break-all" => W::BreakAll,
        "keep-all" => W::KeepAll,
        "break-word" => W::BreakWord,
        "auto-phrase" => W::AutoPhrase,
        "manual" => W::Manual,
        _ => return None,
    })
}

/// `visibility`.
pub(super) fn parse_visibility(tokens: &[Token]) -> Option<crate::computed::Visibility> {
    use crate::computed::Visibility as V;
    Some(match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "visible" => V::Visible,
        "hidden" => V::Hidden,
        "collapse" => V::Collapse,
        _ => return None,
    })
}

fn is_normal(tokens: &[Token]) -> bool {
    single_ident(tokens).is_some_and(|s| s.eq_ignore_ascii_case("normal"))
}

pub(super) fn parse_border_style(tokens: &[Token]) -> Option<BorderStyle> {
    match single_ident(tokens)?.to_ascii_lowercase().as_str() {
        "none" => Some(BorderStyle::None),
        "hidden" => Some(BorderStyle::Hidden),
        "solid" => Some(BorderStyle::Solid),
        "double" => Some(BorderStyle::Double),
        "dashed" => Some(BorderStyle::Dashed),
        "dotted" => Some(BorderStyle::Dotted),
        "groove" => Some(BorderStyle::Groove),
        "ridge" => Some(BorderStyle::Ridge),
        "inset" => Some(BorderStyle::Inset),
        "outset" => Some(BorderStyle::Outset),
        _ => None,
    }
}

/// A `font-family` list (CSS Fonts 4 section 2.1), written as the
/// reference browser writes it (`crate::font_family`): what the text
/// crate chooses faces by.
pub(super) fn parse_font_family(tokens: &[Token]) -> Option<String> {
    crate::font_family::parse_list(tokens).map(|list| crate::font_family::write_list(&list))
}

/// `color-scheme`'s value (Color Adjust 1 section 2.1): `normal`, or
/// one or more scheme words and `only` at most once, kept as written
/// with `only` last; `None` where it is not one. A CSS-wide keyword is
/// the parent's or `normal`.
pub(super) fn color_scheme_of(
    tokens: &[Token],
    parent: &ComputedStyle,
) -> Option<Option<Arc<String>>> {
    match css_wide_keyword(tokens) {
        Some(CssWide::Initial) => return Some(None),
        Some(_) => return Some(parent.color_scheme.clone()),
        None => {}
    }
    let mut words: Vec<&str> = Vec::new();
    let mut only = false;
    let idents: Vec<&Token> = tokens
        .iter()
        .filter(|t| !matches!(t, Token::Whitespace))
        .collect();
    let last = idents.len().saturating_sub(1);
    for (i, token) in idents.into_iter().enumerate() {
        let Token::Ident(word) = token else {
            return None;
        };
        // `only` first or last, once.
        if word.eq_ignore_ascii_case("only") && !only && (i == 0 || i == last) {
            only = true;
            continue;
        }
        let lower = word.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "normal"
                | "only"
                | "default"
                | "inherit"
                | "initial"
                | "unset"
                | "revert"
                | "revert-layer"
        ) || words.len() >= MAX_SCHEME_WORDS
        {
            return single_ident(tokens)
                .filter(|w| w.eq_ignore_ascii_case("normal"))
                .map(|_| None);
        }
        words.push(word);
    }
    if words.is_empty() {
        return None;
    }
    let mut text = words.join(" ");
    if only {
        text.push_str(" only");
    }
    Some(Some(Arc::new(text)))
}

/// The page's supported colour schemes (HTML 4.2.5.4): the first
/// `meta` named `color-scheme` in the document's head whose content is
/// a `color-scheme` value other than `normal`.
pub(super) fn page_scheme(document: &Document) -> Option<Arc<String>> {
    let root = document.document_element()?;
    let head = document
        .element_children(root)
        .find(|&n| document.tag(n) == Some("head"))?;
    document.subtree(head).find_map(|n| {
        if document.tag(n) != Some("meta")
            || !document
                .attr(n, "name")
                .is_some_and(|name| name.trim().eq_ignore_ascii_case("color-scheme"))
        {
            return None;
        }
        let tokens = css::tokenize(document.attr(n, "content")?);
        css_wide_keyword(&tokens)
            .is_none()
            .then(|| color_scheme_of(&tokens, &ComputedStyle::default()))
            .flatten()
            .flatten()
    })
}

/// The corner a `border-*-radius` longhand names, in [`Radii`]'s order.
pub(super) fn corner_of(name: &str) -> usize {
    match name {
        "border-top-left-radius" => 0,
        "border-top-right-radius" => 1,
        "border-bottom-right-radius" => 2,
        _ => 3,
    }
}

/// A `border-*-radius` longhand: one or two non-negative lengths or
/// percentages, horizontal then vertical.
pub(super) fn parse_corner_radius(
    tokens: &[Token],
    bases: &LengthBases<'_>,
) -> Option<[LengthPercentage; 2]> {
    let groups = split_components(tokens);
    let values: Vec<LengthPercentage> = groups
        .iter()
        .map(|g| parse_non_negative_length_percentage(g, bases))
        .collect::<Option<_>>()?;
    match values.as_slice() {
        [one] => Some([one.clone(), one.clone()]),
        [h, v] => Some([h.clone(), v.clone()]),
        _ => None,
    }
}

/// `border-radius`: one to four horizontal radii, then after a `/` one
/// to four vertical ones, each list expanded as `margin`'s is from the
/// top-left corner clockwise; no `/`, the vertical ones the same.
pub(super) fn parse_border_radius(tokens: &[Token], bases: &LengthBases<'_>) -> Option<Radii> {
    let mut halves = tokens.split(|t| matches!(t, Token::Delim('/')));
    let horizontal = halves.next()?;
    let vertical = halves.next();
    if halves.next().is_some() {
        return None;
    }
    let list = |part: &[Token]| -> Option<[LengthPercentage; 4]> {
        let values: Vec<LengthPercentage> = split_components(part)
            .iter()
            .map(|g| parse_non_negative_length_percentage(g, bases))
            .collect::<Option<_>>()?;
        expand_1_to_4(&values)
    };
    let h = list(horizontal)?;
    let v = match vertical {
        Some(part) => list(part)?,
        None => h.clone(),
    };
    Some(Radii(std::array::from_fn(|i| [h[i].clone(), v[i].clone()])))
}

/// `box-shadow` (Backgrounds 3 section 7.1, gap batch E, D52): `none`,
/// or shadows separated by commas, each two to four lengths, the offsets,
/// the blur radius, never negative, and the spread, with a colour and
/// `inset` before or after them, each at most once. At most
/// [`MAX_SHADOWS`]; a longer list is no value. `text-shadow` (D56) when
/// `text`: no spread and no `inset`.
pub(super) fn parse_shadows(
    tokens: &[Token],
    bases: &LengthBases<'_>,
    text: bool,
) -> Option<Vec<crate::computed::Shadow>> {
    if single_ident(tokens).is_some_and(|w| w.eq_ignore_ascii_case("none")) {
        return Some(Vec::new());
    }
    let mut shadows = Vec::new();
    for item in split_top_level_commas(tokens) {
        let parts = split_components(item);
        let mut lengths: Vec<f32> = Vec::new();
        let mut calculated: Vec<bool> = Vec::new();
        let mut color = None;
        let mut inset = false;
        // Where the lengths stand: one run, nothing between them.
        let mut run_ended = false;
        for part in &parts {
            if !text && single_ident(part).is_some_and(|w| w.eq_ignore_ascii_case("inset")) {
                if inset {
                    return None;
                }
                inset = true;
                run_ended |= !lengths.is_empty();
            } else if let Some(px) = length(part, bases, Range::All) {
                if run_ended {
                    return None;
                }
                lengths.push(px);
                calculated.push(crate::calc::is_math_function(part));
            } else if color.is_none()
                && let Some(c) = color_value(part, bases.colors())
            {
                color = Some(c);
                run_ended |= !lengths.is_empty();
            } else {
                return None;
            }
        }
        let [x, y, blur, spread] = match lengths.as_slice() {
            [x, y] => [*x, *y, 0.0, 0.0],
            [x, y, b] => [*x, *y, *b, 0.0],
            [x, y, b, s] if !text => [*x, *y, *b, *s],
            _ => return None,
        };
        // A negative blur is invalid, a calculation's clamped to 0.
        let blur = match (blur < 0.0, calculated.get(2)) {
            (true, Some(true)) => 0.0,
            (true, _) => return None,
            (false, _) => blur,
        };
        shadows.push(crate::computed::Shadow {
            // A colour left out is `currentcolor` (D66).
            color: color.unwrap_or(Color::CURRENT.resolve(bases.color)),
            x,
            y,
            blur,
            spread,
            inset,
        });
    }
    (shadows.len() <= MAX_SHADOWS).then_some(shadows)
}

/// `filter` (Filter Effects 1 section 5 and 13, gap batch E, D52):
/// `none`, or filter functions separated by white space, at most
/// [`MAX_FILTERS`]; a `url()` (SVG's filters, G87) is not one here.
pub(super) fn parse_filter(tokens: &[Token], bases: &LengthBases<'_>) -> Option<Vec<Filter>> {
    use crate::computed::Filter as F;
    if single_ident(tokens).is_some_and(|w| w.eq_ignore_ascii_case("none")) {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    for part in split_components(tokens) {
        let [Token::Function(name), arguments @ .., Token::CloseParen] = trim(&part) else {
            return None;
        };
        let name = name.to_ascii_lowercase();
        let args = trim(arguments);
        // An amount: a number or a percentage, never negative (a
        // calculation's clamped to 0), its default when left out; at
        // most 1 where `capped`.
        let amount = |default: f32, capped: bool| -> Option<f32> {
            let v = if args.is_empty() {
                default
            } else {
                match single_token(args) {
                    Some(Token::Number { value, .. }) => *value as f32,
                    Some(Token::Percentage { value }) => *value as f32 / 100.0,
                    _ => match math(args, Want::NumberOrPercentage, bases, None)? {
                        calc::Computed::Value(v) => v.max(0.0) as f32,
                        calc::Computed::Percent(p) => p.max(0.0) as f32 / 100.0,
                        calc::Computed::Expression(_) => return None,
                    },
                }
            };
            if !v.is_finite() || v < 0.0 {
                return None;
            }
            Some(if capped { v.min(1.0) } else { v })
        };
        out.push(match name.as_str() {
            "blur" => F::Blur(if args.is_empty() {
                0.0
            } else {
                length(args, bases, Range::NonNegative)?
            }),
            "brightness" => F::Brightness(amount(1.0, false)?),
            "contrast" => F::Contrast(amount(1.0, false)?),
            "grayscale" => F::Grayscale(amount(1.0, true)?),
            "invert" => F::Invert(amount(1.0, true)?),
            "opacity" => F::Opacity(amount(1.0, true)?),
            "saturate" => F::Saturate(amount(1.0, false)?),
            "sepia" => F::Sepia(amount(1.0, true)?),
            "hue-rotate" => F::HueRotate(if args.is_empty() {
                0.0
            } else {
                angle_degrees(args, bases)?
            }),
            "drop-shadow" => {
                let shadow = parse_shadows(args, bases, false)?;
                let [s] = shadow.as_slice() else {
                    return None;
                };
                let lengths = split_components(args)
                    .iter()
                    .filter(|p| length(p, bases, Range::All).is_some())
                    .count();
                if s.inset || lengths > 3 {
                    return None;
                }
                F::DropShadow {
                    color: s.color,
                    x: s.x,
                    y: s.y,
                    blur: s.blur,
                }
            }
            _ => return None,
        });
    }
    (!out.is_empty() && out.len() <= MAX_FILTERS).then_some(out)
}

/// An `<angle>` in degrees, or `0`, or a math function of one.
fn angle_degrees(tokens: &[Token], bases: &LengthBases<'_>) -> Option<f32> {
    if let Some(calc::Computed::Value(v)) = math(tokens, Want::Angle, bases, None) {
        return Some(v as f32);
    }
    match single_token(tokens)? {
        Token::Number { value, .. } if *value == 0.0 => Some(0.0),
        Token::Dimension { value, unit } => Some(match unit.to_ascii_lowercase().as_str() {
            "deg" => *value as f32,
            "grad" => (*value * 0.9) as f32,
            "rad" => value.to_degrees() as f32,
            "turn" => (*value * 360.0) as f32,
            _ => return None,
        }),
        _ => None,
    }
}

/// The most functions a `filter` takes.
pub const MAX_FILTERS: usize = 32;

/// The most shadows a `box-shadow` takes: each is a blur the backends
/// work out, and a page asking for more is asking for too much.
pub const MAX_SHADOWS: usize = 64;

/// The most words a `color-scheme` keeps.
const MAX_SCHEME_WORDS: usize = 16;

/// Whether an element of `scheme` uses the dark scheme (D49): it names
/// `dark`, and the user prefers it or it names no `light`; `normal` is
/// the page's, its `color-scheme` meta element's.
pub(super) fn uses_dark(scheme: Option<&str>, resolution: &Resolution<'_>) -> bool {
    let Some(words) = scheme.or(resolution.page_scheme) else {
        return false;
    };
    let has = |name: &str| words.split(' ').any(|w| w.eq_ignore_ascii_case(name));
    if !has("dark") {
        return false;
    }
    if !has("light") {
        return true;
    }
    if let Some(read) = resolution.scheme_read {
        read.set(true);
    }
    resolution.context.media.preferences.color_scheme == ColorScheme::Dark
}

/// What a colour resolves against (gap batch E): the element's
/// `currentcolor`, whether it uses the dark scheme (D49), and its lengths,
/// which a relative length in a colour's component is resolved by (D78).
#[derive(Clone, Copy)]
pub(crate) struct Colors<'a> {
    pub(crate) current: Color,
    pub(crate) dark: bool,
    pub(crate) lengths: Option<&'a dyn calc::Lengths>,
}

/// Whether `tokens` mix `currentcolor` in a `color-mix()`, take it as a
/// relative colour's origin or contrast with it (D78): a value kept
/// unresolved for the element where it is used (Color 5 sections 3.1, 4
/// and 6).
pub(super) fn mixes_current_color(tokens: &[Token]) -> bool {
    tokens.iter().any(|t| match t {
        Token::Function(name) => {
            name.eq_ignore_ascii_case("color-mix") || name.eq_ignore_ascii_case("contrast-color")
        }
        Token::Ident(word) => word.eq_ignore_ascii_case("from"),
        _ => false,
    }) && tokens
        .iter()
        .any(|t| matches!(t, Token::Ident(name) if name.eq_ignore_ascii_case("currentcolor")))
}

/// Keeps `mix` as `style`'s `background-color` mixing `currentcolor`, or
/// none; a style with no other background keeps none.
pub(super) fn keep_color_mix(style: &mut ComputedStyle, mix: Option<Arc<[Token]>>) {
    if mix.is_some() || style.background().color_mix.is_some() {
        style.background_mut().color_mix = mix;
    }
}

/// The colour `mix`, a value mixing `currentcolor`, is for an element
/// whose `color` is `current`.
pub(crate) fn mix_again(mix: &[Token], current: Color, dark: bool) -> Option<Color> {
    color_value(
        mix,
        Colors {
            current,
            dark,
            lengths: None,
        },
    )
}

/// A colour, `currentcolor` being `colors.current`, the system colours and
/// `light-dark()` by its scheme, in `color-mix()` too (gap batch E).
/// `currentcolor` alone keeps its keyword (D66, G226), resolved for now
/// to `colors.current` and again once the element's `color` is final
/// ([`ComputedStyle::resolve_current_color`]); in a function it is the
/// colour it is.
pub(crate) fn color_value(tokens: &[Token], colors: Colors) -> Option<Color> {
    if single_ident(tokens).is_some_and(|w| w.eq_ignore_ascii_case("currentcolor")) {
        return Some(Color::CURRENT.resolve(colors.current));
    }
    color_in(tokens, Some(colors.current), colors.dark, colors.lengths)
}

/// `color`'s value: its `currentcolor` the parent's colour; `inherit`
/// the parent's, `initial` `CanvasText` by the element's scheme (D49).
/// A relative length in it is the element's (D78).
pub(super) fn color_of_color(
    tokens: &[Token],
    parent: &ComputedStyle,
    bases: &LengthBases<'_>,
) -> Option<Color> {
    match css_wide_keyword(tokens) {
        Some(CssWide::Initial) => crate::color::system("canvastext", bases.dark),
        Some(_) => Some(parent.color),
        None => color_in(tokens, Some(parent.color), bases.dark, Some(bases)),
    }
}

/// A colour, without an element: no `currentcolor`, the light scheme.
pub(crate) fn parse_color(tokens: &[Token]) -> Option<Color> {
    color_with(tokens, None, false)
}

/// [`color_in`] without an element's lengths, which a relative length in
/// a component then makes invalid.
pub(crate) fn color_with(tokens: &[Token], current: Option<Color>, dark: bool) -> Option<Color> {
    color_in(tokens, current, dark, None)
}

/// A colour, `currentcolor` being `current` (none without an element), the
/// system colours and `light-dark()` by the `dark` scheme, a relative
/// length in a component resolved by `lengths`; a relative colour of
/// every function (css-color-5 section 4, D78) from any colour these
/// take.
fn color_in(
    tokens: &[Token],
    current: Option<Color>,
    dark: bool,
    lengths: Option<&dyn calc::Lengths>,
) -> Option<Color> {
    let tokens = trim(tokens);
    if let [Token::Function(name), arguments @ .., Token::CloseParen] = tokens {
        let mut origin = |part: &[Token]| color_in(part, current, dark, lengths);
        if crate::color::is_relative(arguments) {
            return crate::color::relative(name, arguments, &mut origin, lengths);
        }
        let math = |hue_first| crate::color::computed_math(arguments, hue_first, lengths);
        return match name.to_ascii_lowercase().as_str() {
            "rgb" | "rgba" => parse_rgb(&math(false)?),
            "hsl" | "hsla" => parse_hsl(&math(true)?, false),
            "hwb" => parse_hsl(&math(true)?, true),
            "color-mix" => crate::color::parse_mix(arguments, &mut origin, lengths),
            // `contrast-color()` (css-color-5 section 6, D78): white or
            // black, whichever stands out more against the colour.
            "contrast-color" => Some(crate::color::contrast(&origin(arguments)?)),
            // `light-dark()` (Color 5 section 5): two colours, the one
            // of the element's scheme taken.
            "light-dark" => {
                let parts = split_top_level_commas(arguments);
                let [light, darker] = parts.as_slice() else {
                    return None;
                };
                let light = origin(light)?;
                let darker = origin(darker)?;
                Some(if dark { darker } else { light })
            }
            other => crate::color::parse_function(other, arguments, lengths),
        };
    }
    match single_token(tokens)? {
        Token::Hash { value, .. } => parse_hex_color(value),
        Token::Ident(name) if name.eq_ignore_ascii_case("currentcolor") => current,
        Token::Ident(name) => named_color(name).or_else(|| crate::color::system(name, dark)),
        _ => None,
    }
}

/// `tokens` split at their commas outside any function or parentheses.
pub(super) fn split_top_level_commas(tokens: &[Token]) -> Vec<&[Token]> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (i, token) in tokens.iter().enumerate() {
        match token {
            Token::Function(_) | Token::OpenParen => depth += 1,
            Token::CloseParen => depth = depth.saturating_sub(1),
            Token::Comma if depth == 0 => {
                out.push(&tokens[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&tokens[start..]);
    out
}

/// The arguments of `rgb()` or `rgba()`, the same function (css-color-4
/// section 5.1): the legacy syntax, three numbers or three percentages and
/// an optional alpha separated by commas, or the modern one, three
/// numbers or percentages, mixed, and an optional alpha after `/`,
/// separated by white space, `none` as zero. A number is out of 255, a
/// percentage out of 100, each clamped; an alpha a number out of 1 or a
/// percentage. M25: what `getComputedStyle` gives a script to write back.
fn parse_rgb(arguments: &[Token]) -> Option<Color> {
    let legacy = arguments.iter().any(|token| matches!(token, Token::Comma));
    let mut channels: Vec<&Token> = Vec::new();
    let mut alpha = None;
    if legacy {
        for (i, part) in arguments
            .split(|token| matches!(token, Token::Comma))
            .enumerate()
        {
            let value = single_token(part)?;
            match i {
                0..=2 => channels.push(value),
                3 => alpha = Some(value),
                _ => return None,
            }
        }
        // The legacy syntax takes no `none`, and its channels all of one
        // kind.
        let percent = matches!(channels.first(), Some(Token::Percentage { .. }));
        if channels.iter().any(|token| {
            !matches!(
                (percent, token),
                (true, Token::Percentage { .. }) | (false, Token::Number { .. })
            )
        }) || alpha.is_some_and(|token| matches!(token, Token::Ident(_)))
        {
            return None;
        }
    } else {
        let words: Vec<&Token> = arguments
            .iter()
            .filter(|token| !matches!(token, Token::Whitespace))
            .collect();
        match words.as_slice() {
            [r, g, b] => channels.extend([*r, *g, *b]),
            [r, g, b, Token::Delim('/'), a] => {
                channels.extend([*r, *g, *b]);
                alpha = Some(*a);
            }
            _ => return None,
        }
    }
    if channels.len() != 3 {
        return None;
    }
    let channel = |token: &Token| -> Option<f32> {
        let value = match token {
            Token::Number { value, .. } => value / 255.0,
            Token::Percentage { value } => value / 100.0,
            Token::Ident(none) if none.eq_ignore_ascii_case("none") => 0.0,
            _ => return None,
        };
        Some(value.clamp(0.0, 1.0) as f32)
    };
    let a = match alpha {
        None => 1.0,
        Some(Token::Number { value, .. }) => value.clamp(0.0, 1.0),
        Some(Token::Percentage { value }) => (value / 100.0).clamp(0.0, 1.0),
        Some(Token::Ident(none)) if none.eq_ignore_ascii_case("none") => 0.0,
        Some(_) => return None,
    };
    let rgb = [
        channel(channels[0])?,
        channel(channels[1])?,
        channel(channels[2])?,
    ];
    Some(Color::legacy(
        crate::color::Space::Legacy,
        rgb.map(f64::from),
        a,
        nones(&channels, alpha),
    ))
}

/// The bits of [`Color`]'s `missing` for the components and the alpha
/// that are `none`.
fn nones(components: &[&Token], alpha: Option<&Token>) -> u8 {
    let none = |token: &Token| matches!(token, Token::Ident(n) if n.eq_ignore_ascii_case("none"));
    let mut bits = 0;
    for (i, token) in components.iter().enumerate() {
        if none(token) {
            bits |= 1 << i;
        }
    }
    if alpha.is_some_and(none) {
        bits |= 1 << 3;
    }
    bits
}

/// The arguments of `hsl()` or `hsla()`, the same function, or of `hwb()`
/// when `whiteness` (css-color-4 sections 7 and 8; M30, which canvas
/// code writes as often as hexadecimal): a hue, a number of degrees or an
/// angle, and two percentages, separated by commas with an optional
/// alpha (the legacy syntax, which `hwb()` has not), or by white space
/// with an optional alpha after `/`, numbers then taken as percentages
/// and `none` as zero.
fn parse_hsl(arguments: &[Token], whiteness: bool) -> Option<Color> {
    let legacy = arguments.iter().any(|token| matches!(token, Token::Comma));
    let mut parts: Vec<&Token> = Vec::new();
    let mut alpha = None;
    if legacy {
        if whiteness {
            return None;
        }
        for (i, part) in arguments
            .split(|token| matches!(token, Token::Comma))
            .enumerate()
        {
            let value = single_token(part)?;
            match i {
                0..=2 => parts.push(value),
                3 => alpha = Some(value),
                _ => return None,
            }
        }
        // The legacy syntax takes percentages for the two and no `none`.
        if parts.len() != 3
            || parts[1..]
                .iter()
                .any(|token| !matches!(token, Token::Percentage { .. }))
            || alpha.is_some_and(|token| matches!(token, Token::Ident(_)))
            || matches!(parts[0], Token::Ident(_))
        {
            return None;
        }
    } else {
        let words: Vec<&Token> = arguments
            .iter()
            .filter(|token| !matches!(token, Token::Whitespace))
            .collect();
        match words.as_slice() {
            [h, s, l] => parts.extend([*h, *s, *l]),
            [h, s, l, Token::Delim('/'), a] => {
                parts.extend([*h, *s, *l]);
                alpha = Some(*a);
            }
            _ => return None,
        }
    }
    let degrees = match parts[0] {
        Token::Number { value, .. } => *value,
        Token::Dimension { value, unit } => match unit.to_ascii_lowercase().as_str() {
            "deg" => *value,
            "grad" => value * 0.9,
            "rad" => value.to_degrees(),
            "turn" => value * 360.0,
            _ => return None,
        },
        Token::Ident(none) if none.eq_ignore_ascii_case("none") => 0.0,
        _ => return None,
    };
    let fraction = |token: &Token| -> Option<f64> {
        let value = match token {
            Token::Percentage { value } | Token::Number { value, .. } => value / 100.0,
            Token::Ident(none) if none.eq_ignore_ascii_case("none") => 0.0,
            _ => return None,
        };
        Some(value.clamp(0.0, 1.0))
    };
    let (first, second) = (fraction(parts[1])?, fraction(parts[2])?);
    let a = match alpha {
        None => 1.0,
        Some(Token::Number { value, .. }) => value.clamp(0.0, 1.0),
        Some(Token::Percentage { value }) => (value / 100.0).clamp(0.0, 1.0),
        Some(Token::Ident(none)) if none.eq_ignore_ascii_case("none") => 0.0,
        Some(_) => return None,
    };
    // The colour keeps its own components, and which are `none`, for a
    // mix (gap batch E).
    let space = if whiteness {
        crate::color::Space::Hwb
    } else {
        crate::color::Space::Hsl
    };
    Some(Color::legacy(
        space,
        [degrees.rem_euclid(360.0), first * 100.0, second * 100.0],
        a,
        nones(&parts, alpha),
    ))
}

/// A colour written as CSS writes one, with the functions and names the
/// engine knows (M30: for a canvas's styles); `None` for any other text.
pub fn parse_color_text(text: &str) -> Option<Color> {
    let mut tokens = css::tokenize(text);
    // A function the text leaves open is closed at its end, as CSS
    // Syntax 3 closes one at the end of its input (section 5.4.9).
    let open = tokens.iter().fold(0usize, |open, token| match token {
        Token::Function(_) | Token::OpenParen => open + 1,
        Token::CloseParen => open.saturating_sub(1),
        _ => open,
    });
    tokens.extend(std::iter::repeat_n(Token::CloseParen, open));
    parse_color(&tokens)
}

/// `content` (CSS 2.2 §12.2, M16): `normal`, `none`, or one or more
/// of a string, `url()` and the four quote keywords; and after them,
/// css-content-3's `/` and alternative text of strings, accepted and set
/// aside, as nothing reads it. An `attr()` is a substitution function
/// since M21.5, replaced before this reads the value: by a string of the
/// attribute's value, an empty one when there is none, without a type.
/// A `url()` is left out until images (M23). `counter()` and
/// `counters()` (M21.4) are kept as such, for the box tree to write
/// with the counters the box sees; the alternative text takes them too,
/// as css-content-3 says.
pub(super) fn parse_content(tokens: &[Token], bases: &LengthBases<'_>) -> Option<Content> {
    if let Some(keyword) = single_ident(tokens) {
        if keyword.eq_ignore_ascii_case("normal") {
            return Some(Content::Normal);
        }
        if keyword.eq_ignore_ascii_case("none") {
            return Some(Content::None);
        }
    }
    let mut items = Vec::new();
    // Whether anything came before the `/`, and after it.
    let (mut parts, mut alternative) = (0, None);
    for part in components(tokens) {
        let item = match part {
            [Token::Delim('/')] if parts > 0 && alternative.is_none() => {
                alternative = Some(0);
                continue;
            }
            [Token::String { value, bad: false }] => Some(ContentItem::Text(value.clone())),
            [Token::Function(_), ..] if lists::counter_item(part).is_some() => {
                lists::counter_item(part)
            }
            _ if alternative.is_some() => return None,
            // An image (M23.3), one an `image-set()` with no option this
            // engine shows leaves out.
            part if backgrounds::image(part, bases).is_some() => {
                backgrounds::image(part, bases)?.map(ContentItem::Image)
            }
            [Token::Ident(keyword)] => Some(match keyword.to_ascii_lowercase().as_str() {
                "open-quote" => ContentItem::OpenQuote,
                "close-quote" => ContentItem::CloseQuote,
                "no-open-quote" => ContentItem::NoOpenQuote,
                "no-close-quote" => ContentItem::NoCloseQuote,
                _ => return None,
            }),
            _ => return None,
        };
        match &mut alternative {
            Some(count) => *count += 1,
            None => {
                parts += 1;
                items.extend(item);
            }
        }
    }
    if parts == 0 || alternative == Some(0) {
        return None;
    }
    Some(Content::Items(Arc::from(items)))
}

/// `tokens` without the white space at their ends.
pub(super) fn trim(mut tokens: &[Token]) -> &[Token] {
    while let [Token::Whitespace, rest @ ..] = tokens {
        tokens = rest;
    }
    while let [rest @ .., Token::Whitespace] = tokens {
        tokens = rest;
    }
    tokens
}

/// `quotes` (CSS 2.2 §12.3.1, css-content-3 for `auto`): `auto`,
/// `none`, or pairs of strings, opening mark then closing mark.
pub(super) fn parse_quotes(tokens: &[Token]) -> Option<Quotes> {
    if let Some(keyword) = single_ident(tokens) {
        return match keyword.to_ascii_lowercase().as_str() {
            "auto" => Some(Quotes::Auto),
            "none" => Some(Quotes::None),
            _ => None,
        };
    }
    let strings = tokens
        .iter()
        .filter(|token| !matches!(token, Token::Whitespace))
        .map(|token| match token {
            Token::String { value, bad: false } => Some(value.clone()),
            _ => None,
        })
        .collect::<Option<Vec<String>>>()?;
    if strings.is_empty() || strings.len() % 2 != 0 {
        return None;
    }
    let pairs: Vec<(String, String)> = strings
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[open, close]| (open.clone(), close.clone()))
        .collect();
    Some(Quotes::Pairs(Arc::from(pairs)))
}

/// Whether `tokens` are one `<url>`: `url()` with the address bare or a
/// string (Values 4 section 4.5).
pub(super) fn is_url(tokens: &[Token]) -> bool {
    let tokens: Vec<&Token> = tokens
        .iter()
        .filter(|t| !matches!(t, Token::Whitespace))
        .collect();
    match tokens.as_slice() {
        [Token::Url { bad: false, .. }] => true,
        [
            Token::Function(name),
            Token::String { bad: false, .. },
            Token::CloseParen,
        ] => name.eq_ignore_ascii_case("url"),
        _ => false,
    }
}

pub(super) fn single_token(tokens: &[Token]) -> Option<&Token> {
    let mut it = tokens.iter().filter(|t| !matches!(t, Token::Whitespace));
    let first = it.next()?;
    match it.next() {
        None => Some(first),
        Some(_) => None,
    }
}

/// A `scroll-snap-type`, `scroll-snap-align`, `scroll-snap-stop` or
/// `scroll-initial-target` value as a declaration block keeps it: at its
/// shortest, as its computed value is written (a `proximity` and a
/// second alignment saying the first again left out); `None` for one not
/// valid.
pub fn scroll_snap_value(name: &str, tokens: &[Token]) -> Option<String> {
    let mut style = ComputedStyle::default();
    let parent = ComputedStyle::default();
    let taken = with_default_bases(|bases| {
        apply_declaration(&mut style, name, tokens, bases, &parent, &mut [false; 4])
    });
    taken
        .then(|| crate::serialize::computed_value(&style, name))
        .flatten()
}

/// `scroll-snap-type` (Scroll Snap 1 section 5.1): `none`, or an axis
/// (`pair` among them, Scroll Snap 2's, as the reference browser takes
/// it) and, after it, a strictness, `proximity` when none is given.
pub(super) fn parse_scroll_snap_type(tokens: &[Token]) -> Option<ScrollSnapType> {
    let words: Option<Vec<String>> = tokens
        .iter()
        .filter(|t| !matches!(t, Token::Whitespace))
        .map(|t| match t {
            Token::Ident(word) => Some(word.to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    let words = words?;
    let axis = |word: &str| {
        Some(match word {
            "x" => SnapAxis::X,
            "y" => SnapAxis::Y,
            "block" => SnapAxis::Block,
            "inline" => SnapAxis::Inline,
            "both" => SnapAxis::Both,
            "pair" => SnapAxis::Pair,
            _ => return None,
        })
    };
    let strictness = |word: &str| match word {
        "mandatory" => Some(SnapStrictness::Mandatory),
        "proximity" => Some(SnapStrictness::Proximity),
        _ => None,
    };
    match &words[..] {
        [none] if none == "none" => Some(ScrollSnapType::NONE),
        [a] => Some(ScrollSnapType {
            axis: axis(a)?,
            strictness: SnapStrictness::Proximity,
        }),
        [a, s] => Some(ScrollSnapType {
            axis: axis(a)?,
            strictness: strictness(s)?,
        }),
        _ => None,
    }
}

/// `scroll-snap-align` (section 6.3): one or two of `none`, `start`,
/// `end` and `center`, the block axis's then the inline one's, one alone
/// for both.
pub(super) fn parse_scroll_snap_align(tokens: &[Token]) -> Option<[SnapAlign; 2]> {
    let aligns: Option<Vec<SnapAlign>> = tokens
        .iter()
        .filter(|t| !matches!(t, Token::Whitespace))
        .map(|t| match t {
            Token::Ident(word) => match word.to_ascii_lowercase().as_str() {
                "none" => Some(SnapAlign::None),
                "start" => Some(SnapAlign::Start),
                "end" => Some(SnapAlign::End),
                "center" => Some(SnapAlign::Center),
                _ => None,
            },
            _ => None,
        })
        .collect();
    match aligns?[..] {
        [one] => Some([one, one]),
        [block, inline] => Some([block, inline]),
        _ => None,
    }
}

pub(super) fn single_ident(tokens: &[Token]) -> Option<&str> {
    match single_token(tokens)? {
        Token::Ident(s) => Some(s.as_str()),
        _ => None,
    }
}

/// `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa` (css-color-4 §4.2.1) — any
/// other length, or any non-hex-digit character, is invalid.
fn parse_hex_color(hex: &str) -> Option<Color> {
    let digit = |c: u8| (c as char).to_digit(16);
    let bytes = hex.as_bytes();
    let one = |i: usize| -> Option<f32> { Some(digit(*bytes.get(i)?)? as f32 / 15.0) };
    let two = |i: usize| -> Option<f32> {
        let hi = digit(*bytes.get(i)?)?;
        let lo = digit(*bytes.get(i + 1)?)?;
        Some((hi * 16 + lo) as f32 / 255.0)
    };
    match hex.len() {
        3 => Some(Color::rgba(one(0)?, one(1)?, one(2)?, 1.0)),
        4 => Some(Color::rgba(one(0)?, one(1)?, one(2)?, one(3)?)),
        6 => Some(Color::rgba(two(0)?, two(2)?, two(4)?, 1.0)),
        8 => Some(Color::rgba(two(0)?, two(2)?, two(4)?, two(6)?)),
        _ => None,
    }
}

/// The named colours of CSS Color 4 §6.1 (M17: all 148, where M5 had
/// eighteen), by name in ASCII order for a binary search: the table's
/// RGB values as the standard gives them. `transparent` is the one
/// keyword besides them; `currentcolor` is not a colour here.
pub(super) const NAMED_COLORS: [(&str, [u8; 3]); 148] = [
    ("aliceblue", [240, 248, 255]),
    ("antiquewhite", [250, 235, 215]),
    ("aqua", [0, 255, 255]),
    ("aquamarine", [127, 255, 212]),
    ("azure", [240, 255, 255]),
    ("beige", [245, 245, 220]),
    ("bisque", [255, 228, 196]),
    ("black", [0, 0, 0]),
    ("blanchedalmond", [255, 235, 205]),
    ("blue", [0, 0, 255]),
    ("blueviolet", [138, 43, 226]),
    ("brown", [165, 42, 42]),
    ("burlywood", [222, 184, 135]),
    ("cadetblue", [95, 158, 160]),
    ("chartreuse", [127, 255, 0]),
    ("chocolate", [210, 105, 30]),
    ("coral", [255, 127, 80]),
    ("cornflowerblue", [100, 149, 237]),
    ("cornsilk", [255, 248, 220]),
    ("crimson", [220, 20, 60]),
    ("cyan", [0, 255, 255]),
    ("darkblue", [0, 0, 139]),
    ("darkcyan", [0, 139, 139]),
    ("darkgoldenrod", [184, 134, 11]),
    ("darkgray", [169, 169, 169]),
    ("darkgreen", [0, 100, 0]),
    ("darkgrey", [169, 169, 169]),
    ("darkkhaki", [189, 183, 107]),
    ("darkmagenta", [139, 0, 139]),
    ("darkolivegreen", [85, 107, 47]),
    ("darkorange", [255, 140, 0]),
    ("darkorchid", [153, 50, 204]),
    ("darkred", [139, 0, 0]),
    ("darksalmon", [233, 150, 122]),
    ("darkseagreen", [143, 188, 143]),
    ("darkslateblue", [72, 61, 139]),
    ("darkslategray", [47, 79, 79]),
    ("darkslategrey", [47, 79, 79]),
    ("darkturquoise", [0, 206, 209]),
    ("darkviolet", [148, 0, 211]),
    ("deeppink", [255, 20, 147]),
    ("deepskyblue", [0, 191, 255]),
    ("dimgray", [105, 105, 105]),
    ("dimgrey", [105, 105, 105]),
    ("dodgerblue", [30, 144, 255]),
    ("firebrick", [178, 34, 34]),
    ("floralwhite", [255, 250, 240]),
    ("forestgreen", [34, 139, 34]),
    ("fuchsia", [255, 0, 255]),
    ("gainsboro", [220, 220, 220]),
    ("ghostwhite", [248, 248, 255]),
    ("gold", [255, 215, 0]),
    ("goldenrod", [218, 165, 32]),
    ("gray", [128, 128, 128]),
    ("green", [0, 128, 0]),
    ("greenyellow", [173, 255, 47]),
    ("grey", [128, 128, 128]),
    ("honeydew", [240, 255, 240]),
    ("hotpink", [255, 105, 180]),
    ("indianred", [205, 92, 92]),
    ("indigo", [75, 0, 130]),
    ("ivory", [255, 255, 240]),
    ("khaki", [240, 230, 140]),
    ("lavender", [230, 230, 250]),
    ("lavenderblush", [255, 240, 245]),
    ("lawngreen", [124, 252, 0]),
    ("lemonchiffon", [255, 250, 205]),
    ("lightblue", [173, 216, 230]),
    ("lightcoral", [240, 128, 128]),
    ("lightcyan", [224, 255, 255]),
    ("lightgoldenrodyellow", [250, 250, 210]),
    ("lightgray", [211, 211, 211]),
    ("lightgreen", [144, 238, 144]),
    ("lightgrey", [211, 211, 211]),
    ("lightpink", [255, 182, 193]),
    ("lightsalmon", [255, 160, 122]),
    ("lightseagreen", [32, 178, 170]),
    ("lightskyblue", [135, 206, 250]),
    ("lightslategray", [119, 136, 153]),
    ("lightslategrey", [119, 136, 153]),
    ("lightsteelblue", [176, 196, 222]),
    ("lightyellow", [255, 255, 224]),
    ("lime", [0, 255, 0]),
    ("limegreen", [50, 205, 50]),
    ("linen", [250, 240, 230]),
    ("magenta", [255, 0, 255]),
    ("maroon", [128, 0, 0]),
    ("mediumaquamarine", [102, 205, 170]),
    ("mediumblue", [0, 0, 205]),
    ("mediumorchid", [186, 85, 211]),
    ("mediumpurple", [147, 112, 219]),
    ("mediumseagreen", [60, 179, 113]),
    ("mediumslateblue", [123, 104, 238]),
    ("mediumspringgreen", [0, 250, 154]),
    ("mediumturquoise", [72, 209, 204]),
    ("mediumvioletred", [199, 21, 133]),
    ("midnightblue", [25, 25, 112]),
    ("mintcream", [245, 255, 250]),
    ("mistyrose", [255, 228, 225]),
    ("moccasin", [255, 228, 181]),
    ("navajowhite", [255, 222, 173]),
    ("navy", [0, 0, 128]),
    ("oldlace", [253, 245, 230]),
    ("olive", [128, 128, 0]),
    ("olivedrab", [107, 142, 35]),
    ("orange", [255, 165, 0]),
    ("orangered", [255, 69, 0]),
    ("orchid", [218, 112, 214]),
    ("palegoldenrod", [238, 232, 170]),
    ("palegreen", [152, 251, 152]),
    ("paleturquoise", [175, 238, 238]),
    ("palevioletred", [219, 112, 147]),
    ("papayawhip", [255, 239, 213]),
    ("peachpuff", [255, 218, 185]),
    ("peru", [205, 133, 63]),
    ("pink", [255, 192, 203]),
    ("plum", [221, 160, 221]),
    ("powderblue", [176, 224, 230]),
    ("purple", [128, 0, 128]),
    ("rebeccapurple", [102, 51, 153]),
    ("red", [255, 0, 0]),
    ("rosybrown", [188, 143, 143]),
    ("royalblue", [65, 105, 225]),
    ("saddlebrown", [139, 69, 19]),
    ("salmon", [250, 128, 114]),
    ("sandybrown", [244, 164, 96]),
    ("seagreen", [46, 139, 87]),
    ("seashell", [255, 245, 238]),
    ("sienna", [160, 82, 45]),
    ("silver", [192, 192, 192]),
    ("skyblue", [135, 206, 235]),
    ("slateblue", [106, 90, 205]),
    ("slategray", [112, 128, 144]),
    ("slategrey", [112, 128, 144]),
    ("snow", [255, 250, 250]),
    ("springgreen", [0, 255, 127]),
    ("steelblue", [70, 130, 180]),
    ("tan", [210, 180, 140]),
    ("teal", [0, 128, 128]),
    ("thistle", [216, 191, 216]),
    ("tomato", [255, 99, 71]),
    ("turquoise", [64, 224, 208]),
    ("violet", [238, 130, 238]),
    ("wheat", [245, 222, 179]),
    ("white", [255, 255, 255]),
    ("whitesmoke", [245, 245, 245]),
    ("yellow", [255, 255, 0]),
    ("yellowgreen", [154, 205, 50]),
];

/// A named colour, in any ASCII case, or `transparent`.
pub(super) fn named_color(name: &str) -> Option<Color> {
    let name = name.to_ascii_lowercase();
    if name == "transparent" {
        return Some(Color::TRANSPARENT);
    }
    // The reference browser's focus ring (M26.4).
    if name == "-webkit-focus-ring-color" {
        return Some(Color::rgb8(16, 16, 16));
    }
    let at = NAMED_COLORS
        .binary_search_by(|(known, _)| known.cmp(&name.as_str()))
        .ok()?;
    let [r, g, b] = NAMED_COLORS[at].1;
    Some(Color::rgb8(r, g, b))
}
