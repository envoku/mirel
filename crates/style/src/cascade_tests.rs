use super::*;
use crate::computed::{
    AnimationDirection, AnimationFillMode, AnimationPlayState, TextTransform, TransitionProperty,
};
use crate::selector_matching::{matches_selector, matches_selector_list, parse_selector_list};

fn sheet(src: &str) -> css::Stylesheet {
    css::parse_stylesheet(src).expect("test stylesheets are valid")
}

#[test]
fn an_attributes_value_never_becomes_a_url() {
    // Values 5's attr() taint (M23.3): directly, through a custom
    // property, and parsed as CSS by `type(*)`.
    let images = |html: &str, css: &str| {
        let sheet = css::parse_stylesheet(css).expect("never fails");
        style_of(html, &[sheet], "div").background().image.clone()
    };
    let html = "<div data-u='a.png' data-v='url(a.png)' data-c='red'>x</div>";
    let none = vec![None];
    assert_eq!(
        images(html, "div { background-image: image-set(attr(data-u)) }"),
        none
    );
    assert_eq!(
        images(
            html,
            "div { --u: attr(data-u); background-image: image-set(var(--u)) }"
        ),
        none
    );
    assert_eq!(
        images(
            html,
            "div { --u: attr(data-u); --w: var(--u); background-image: image-set(var(--w)) }"
        ),
        none
    );
    assert_eq!(
        images(
            html,
            "body { --u: attr(data-u) } div { background-image: image-set(var(--u)) }"
        ),
        none
    );
    // A chain written last to first is followed to its end.
    assert_eq!(
        images(
            html,
            "div { --a: var(--b); --b: var(--c); --c: attr(data-u);
                 background-image: image-set(var(--a)) }"
        ),
        none
    );
    assert_eq!(
        images(html, "div { background-image: attr(data-v type(*)) }"),
        none
    );
    // A string of the sheet's own is a URL as it should be, and an
    // attribute may give what is not one.
    assert_eq!(
        images(
            html,
            "div { --u: \"a.png\"; background-image: image-set(var(--u)) }"
        ),
        vec![Some(crate::computed::Image::Url {
            url: Arc::from("a.png"),
            resolution: 1.0
        })]
    );
    let sheet = css::parse_stylesheet("div { background: url(b.png) attr(data-c type(<color>)) }")
        .expect("never fails");
    let div = style_of(html, &[sheet], "div");
    assert_eq!(div.background_color, Color::rgb8(255, 0, 0));
    assert_eq!(div.background().image.len(), 1);
    assert!(
        div.background().image[0].is_some(),
        "the sheet's own URL stands"
    );
    assert_eq!(
        images(
            html,
            "div { --s: image-set(attr(data-u)); background-image: var(--s) }"
        ),
        none
    );
}

#[test]
fn the_border_image_properties_apply_and_border_resets_them() {
    use crate::computed::{BorderImageRepeat, SliceSide};
    let p = |css: &str| {
        let sheet = css::parse_stylesheet(css).expect("never fails");
        style_of("<div><p>x</p></div>", &[sheet], "p")
    };
    let set = p("p { border-image: url(a.png) 10 / 2 round; border-image-slice: 20% fill }");
    let image = set.border_image();
    assert!(image.source.is_some() && image.fill);
    assert_eq!(image.slice, [SliceSide::Percent(20.0); 4]);
    assert_eq!(image.repeat, [BorderImageRepeat::Round; 2]);
    assert!(
        p("p { border-image: url(a.png) } p { border: 1px solid }")
            .border_image
            .is_none()
    );
    assert!(
        p("p { border-image: url(a.png) } p { border-top: 1px solid }")
            .border_image
            .is_some(),
        "a side's shorthand leaves it"
    );
    assert!(p("p { border-image: none }").border_image.is_none());
    // Not inherited, but taken when asked for.
    assert!(p("div { border-image: url(a.png) }").border_image.is_none());
    let inherited = p("div { border-image: url(a.png) 7 } p { border-image-slice: inherit }");
    assert_eq!(inherited.border_image().slice, [SliceSide::Number(7.0); 4]);
    assert!(inherited.border_image().source.is_none());
}

#[test]
fn the_background_shorthand_sets_the_colour_and_resets_it() {
    // M17: a later shorthand without a colour resets an earlier
    // `background-color`; since M23.3 it sets the layers too, and one
    // the engine cannot honour is dropped whole.
    let colour = |css: &str| {
        let sheet = css::parse_stylesheet(css).expect("never fails");
        style_of("<p>x</p>", &[sheet], "p").background_color
    };
    assert_eq!(colour("p { background: green }"), Color::rgb8(0, 128, 0));
    assert_eq!(
        colour("p { background-color: red; background: none }"),
        ComputedStyle::default().background_color
    );
    assert_eq!(
        colour("p { background: green; background: url(a.png) red }"),
        Color::rgb8(255, 0, 0)
    );
    assert_eq!(
        colour("p { background: green; background: url(a.png) url(b.png) }"),
        Color::rgb8(0, 128, 0)
    );
    let sheet = css::parse_stylesheet(
        "p { background-image: url(a.png); background-position: right; background: blue }",
    )
    .expect("never fails");
    let p = style_of("<p>x</p>", &[sheet], "p");
    assert!(p.background.is_none(), "the shorthand resets the layers");
    let sheet =
        css::parse_stylesheet("p { background: url(a.png) } p { background-repeat: inherit }")
            .expect("never fails");
    let p = style_of("<p>x</p>", &[sheet], "p");
    assert_eq!(p.background().image.len(), 1);
    assert_eq!(
        p.background().repeat,
        ComputedStyle::default().background().repeat
    );
}

#[test]
fn supports_answers_what_the_cascade_does_with_a_declaration() {
    // M17: the cascade's own parsers, every property and alias it
    // knows, the CSS-wide keywords; nothing it would drop.
    let supports = |name: &str, value: &str| {
        let declarations =
            css::parse_style_attribute(&format!("{name}: {value}")).expect("never fails");
        let [d] = declarations.as_slice() else {
            panic!("one declaration in {name}: {value}");
        };
        super::supports(&d.name, &d.value)
    };
    for (name, value) in [
        ("display", "flex"),
        ("color", "rgb(0 0 0 / 50%)"),
        ("display", "-webkit-inline-flex"),
        ("width", "10px"),
        ("width", "fit-content"),
        ("margin", "auto 5%"),
        ("border", "1px solid lightblue"),
        ("-webkit-flex", "1"),
        ("flex-flow", "column wrap"),
        ("place-items", "center"),
        ("gap", "10px 5%"),
        ("font-size", "12px"),
        ("font-size", "150%"),
        ("color", "inherit"),
        ("align-self", "unset"),
        ("display", "grid"),
        ("display", "inline-grid"),
        (
            "grid-template-columns",
            "repeat(auto-fill, minmax(10em, 1fr))",
        ),
        ("grid-template", "'a b' 1fr / auto 1fr"),
        ("grid", "auto-flow dense / 10px"),
        ("grid-area", "a / 2 / span 3"),
        ("justify-items", "legacy center"),
        ("justify-self", "safe right"),
        ("grid-gap", "1px"),
        ("grid-row-gap", "inherit"),
        ("transform", "none"),
        ("transform", "translate(10px, 5%) rotate(45deg) scale(1.5)"),
        (
            "transform",
            "perspective(500px) rotateY(30deg) matrix3d(1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1)",
        ),
        ("-webkit-transform", "skewX(10deg)"),
        ("transform-origin", "left top 10px"),
        ("-webkit-transform-origin", "bottom"),
        ("transform-box", "content-box"),
        ("translate", "10px 20%"),
        ("rotate", "x 45deg"),
        ("scale", "2 50%"),
        ("transform-style", "preserve-3d"),
        ("-webkit-transform-style", "flat"),
        ("perspective", "none"),
        ("-webkit-perspective", "800px"),
        ("perspective-origin", "right 10px bottom 20px"),
        ("-webkit-perspective-origin", "25% 75%"),
        ("backface-visibility", "hidden"),
        ("-webkit-backface-visibility", "visible"),
        ("opacity", "0.5"),
        ("opacity", "50%"),
        ("will-change", "transform, opacity"),
        ("will-change", "scroll-position"),
        ("will-change", "left"),
        ("transform", "inherit"),
        ("opacity", "unset"),
    ] {
        assert!(supports(name, value), "{name}: {value}");
    }
    for (name, value) in [
        ("transform", "rotate(45)"),
        ("transform", "translate(10px 20px)"),
        ("transform", "bogus(1)"),
        ("transform-origin", "top 50px"),
        ("transform-box", "padding-box"),
        ("rotate", "0"),
        ("scale", "1px"),
        ("perspective", "-1px"),
        ("perspective", "500"),
        ("perspective-origin", "right 10px bottom"),
        ("opacity", "1px"),
        ("will-change", "none"),
        ("will-change", "transform, auto"),
    ] {
        assert!(!supports(name, value), "{name}: {value}");
    }
    for (name, value) in [
        ("background", "green"),
        ("background", "none"),
        ("background", "none lightblue"),
        // M21.2: the math functions, a negative width among them,
        // which is clamped, not invalid.
        ("width", "calc(10px + 1em)"),
        ("width", "calc(10px - 20px)"),
        ("margin", "min(1px, 2%) clamp(1px, 2em, 3px)"),
        ("z-index", "calc(2.5)"),
        ("opacity", "calc(100% / 3)"),
        (
            "transform",
            "rotate(calc(1turn / 4)) translate(calc(50% - 1px))",
        ),
        (
            "grid-template-columns",
            "repeat(calc(2), minmax(calc(10px * 2), 1fr))",
        ),
    ] {
        assert!(supports(name, value), "{name}: {value}");
    }
    for (name, value) in [
        ("background", "url(a.png) green"),
        ("background", "left top green"),
        ("background-image", "image-set(\"a.png\" 2x)"),
    ] {
        assert!(supports(name, value), "{name}: {value}");
    }
    for (name, value) in [
        ("background", "green, red"),
        ("background", "green red"),
        ("background", "url(a.png) url(b.png)"),
    ] {
        assert!(!supports(name, value), "{name}: {value}");
    }
    for (name, value) in [
        ("grid-template-columns", "subgrid"),
        ("grid-template-rows", "masonry"),
        ("display", "grid-lanes"),
        ("display", "-webkit-box"),
        ("width", "-5px"),
        ("width", "calc(10px + 1s)"),
        ("width", "sin(1deg)"),
        ("color", "lab(0% 0 0 0)"),
        ("writing-mode", "vertical-rl"),
        ("bogus", "inherit"),
        ("font-size", "-1px"),
        ("flex-grow", "-1"),
        ("justify-content", "baseline"),
        ("border", "1px solid red 2px"),
    ] {
        assert!(!supports(name, value), "{name}: {value}");
    }
}

/// Runs `f` with the length bases of a 16px element whose root is
/// 16px, in an 800 by 600 viewport, with no font.
pub(super) fn with_bases<R>(f: impl FnOnce(&LengthBases<'_>) -> R) -> R {
    let context = CascadeContext {
        viewport_width: 800.0,
        viewport_height: 600.0,
        fonts: None,
        language: None,
        media: Media::screen(800.0, 600.0),
        animations: None,
        inline_styles: None,
        frame_margins: FrameMargins::default(),
        top_layer: None,
    };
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

/// Styles `html` and returns the computed style of the element found
/// by `selector` (the first match, in document order).
fn style_of(html: &str, sheets: &[css::Stylesheet], selector: &str) -> ComputedStyle {
    let document = Document::from_node(&html::parse_document(html).expect("never fails"));
    let styles = cascade_document(&document, sheets, &CascadeContext::default());
    let list = parse_selector_list(&css::tokenize(selector)).expect("valid selector");
    document
        .subtree(document.root())
        .find(|&id| matches_selector(&document, id, &list.0[0]))
        .and_then(|id| styles.get(id).cloned())
        .unwrap_or_else(|| panic!("no element matched {selector:?}"))
}

/// Styles `html` and returns the style of the pseudo-element `pseudo`
/// of the first element `selector` matches, if some rule styles it.
fn pseudo_of(
    html: &str,
    sheets: &[css::Stylesheet],
    selector: &str,
    pseudo: PseudoElement,
) -> Option<ComputedStyle> {
    let document = Document::from_node(&html::parse_document(html).expect("never fails"));
    let styles = cascade_document(&document, sheets, &CascadeContext::default());
    let list = parse_selector_list(&css::tokenize(selector)).expect("valid selector");
    let element = document
        .subtree(document.root())
        .find(|&id| matches_selector(&document, id, &list.0[0]))
        .unwrap_or_else(|| panic!("no element matched {selector:?}"));
    styles.pseudo(element, pseudo).cloned()
}

/// [`pseudo_of`] on demand, as `getComputedStyle` asks: the kept one,
/// or one computed from the element's style.
fn pseudo_demanded(
    html: &str,
    sheets: &[css::Stylesheet],
    selector: &str,
    pseudo: PseudoElement,
) -> Option<ComputedStyle> {
    let document = Document::from_node(&html::parse_document(html).expect("never fails"));
    let sheets = Stylesheets::new(sheets.to_vec());
    let context = CascadeContext::default();
    let styles = sheets.cascade(&document, &context);
    let list = parse_selector_list(&css::tokenize(selector)).expect("valid selector");
    let element = document
        .subtree(document.root())
        .find(|&id| matches_selector(&document, id, &list.0[0]))
        .unwrap_or_else(|| panic!("no element matched {selector:?}"));
    sheets
        .recascader(&document, &styles, &context)
        .pseudo_element(element, pseudo, styles.get(element)?)
}

/// The content of `p::before` with `declaration` in `p`, from a
/// rule that also gives it the content "before".
fn content(html: &str, declaration: &str) -> Content {
    let sheets = [sheet(&format!(
        "p::before {{ content: 'before' }} p::before {{ content: {declaration} }}"
    ))];
    pseudo_of(html, &sheets, "p", PseudoElement::Before)
        .expect("styled")
        .content
}

fn items(items: &[ContentItem]) -> Content {
    Content::Items(Arc::from(items.to_vec()))
}

fn text(text: &str) -> ContentItem {
    ContentItem::Text(text.to_owned())
}

/// The first element named `tag`, in tree order.
fn first(document: &Document, tag: &str) -> NodeId {
    document
        .subtree(document.root())
        .find(|&id| document.tag(id) == Some(tag))
        .unwrap_or_else(|| panic!("no {tag}"))
}

#[test]
fn styles_are_kept_by_node_and_answer_nothing_for_text_detached_or_stale_nodes() {
    let node = html::parse_document("<p class=a>x</p><p>y</p>").expect("never fails");
    let mut document = Document::from_node(&node);
    let sheet = css::parse_stylesheet(".a { color: #ff0000 }").unwrap();
    let styles = cascade_document(&document, &[sheet], &CascadeContext::default());
    assert_eq!(styles.get(document.root()), Some(&ComputedStyle::default()));
    let paragraphs: Vec<NodeId> = document
        .subtree(document.root())
        .filter(|&id| document.tag(id) == Some("p"))
        .collect();
    assert_eq!(
        styles.get(paragraphs[0]).unwrap().color,
        Color::rgb8(255, 0, 0)
    );
    assert_ne!(
        styles.get(paragraphs[1]).unwrap().color,
        Color::rgb8(255, 0, 0)
    );
    let text = document.first_child(paragraphs[0]).unwrap();
    assert_eq!(
        styles.get(text),
        None,
        "a text node has no style of its own"
    );
    // A node created after the cascade has none, nor does a new node
    // in the slot of one freed since: the styles are a record of the
    // nodes the cascade saw, and a slot's generation tells them apart.
    let late = document.create_element("p").unwrap();
    assert_eq!(styles.get(late), None);
    let body = document.parent(paragraphs[1]).unwrap();
    document.remove_child(body, paragraphs[1]).unwrap();
    document.free(paragraphs[1]).unwrap();
    let reused = [
        document.create_element("p").unwrap(),
        document.create_element("p").unwrap(),
    ]
    .into_iter()
    .find(|id| id.index() == paragraphs[1].index())
    .expect("the freed slot is reused");
    assert_eq!(styles.get(reused), None, "a new node in a styled slot");
}

/// Wraps four plain pixel values as `MarginEdges` (test convenience).
fn px4(edges: [f32; 4]) -> MarginEdges {
    edges.map(LengthPercentageAuto::Px)
}

#[test]
fn ua_stylesheet_parses_and_applies_with_no_author_sheets() {
    let s = style_of("<html><body><p>x</p></body></html>", &[], "p");
    assert_eq!(s.display, Display::Block); // from ua.css
    assert_eq!(s.margin, px4([16.0, 0.0, 16.0, 0.0]));
}

#[test]
fn author_beats_ua_at_equal_specificity_tier() {
    // ua.css sets `p { margin: 16px 0; }`; author overrides fully.
    let sheets = [sheet("p { margin: 5px; }")];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.margin, px4([5.0; 4]));
}

#[test]
fn specificity_breaks_ties_within_author_normal() {
    let sheets = [sheet("p { color: red; } p.a { color: blue; }")];
    let s = style_of("<p class='a'>x</p>", &sheets, "p");
    assert_eq!(s.color, Color::rgb8(0, 0, 255));
}

#[test]
fn later_source_order_wins_at_equal_specificity() {
    let sheets = [sheet("p { color: red; } p { color: blue; }")];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.color, Color::rgb8(0, 0, 255));
}

#[test]
fn low_specificity_important_beats_high_specificity_normal() {
    let sheets = [sheet("p { color: red !important; } p#x { color: blue; }")];
    let s = style_of("<p id='x'>x</p>", &sheets, "p");
    assert_eq!(s.color, Color::rgb8(255, 0, 0));
}

#[test]
fn author_normal_beats_ua_normal() {
    // The UA sheet makes `p` a block; a normal author rule overrides
    // it (the opposite of the `!important` case below).
    let sheets = [sheet("p { display: inline; }")];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.display, Display::Inline);
}

#[test]
fn rules_of_svgs_subjects_alone_are_marked_and_still_apply_to_svg() {
    use crate::serialize::computed_value;
    // M32: a rule whose every selector's subject is in SVG's
    // namespace is tried against SVG elements alone (T4.3 found the
    // user agent's SVG rules tried against every element).
    let author = [sheet(
        "@namespace svg url(http://www.w3.org/2000/svg);
             svg|rect, svg|g > svg|circle { stroke-width: 7 }
             svg|rect, p { color: red }
             rect { color: blue }
             svg|*:not(svg|svg) p { color: green }",
    )];
    let mut features = SelectorFeatures::default();
    let set = RuleSet::new(&author, &mut features);
    let marked: Vec<bool> = set
        .in_force(&author, &[])
        .iter()
        .map(|r| r.svg_only)
        .collect();
    assert_eq!(marked, [true, false, false, false]);
    let html = "<p id=p>x</p><svg><rect id=r></rect><g><circle id=c></circle></g></svg>";
    let r = style_of(html, &author, "#r");
    assert_eq!(computed_value(&r, "stroke-width").unwrap(), "7px");
    let c = style_of(html, &author, "#c");
    assert_eq!(computed_value(&c, "stroke-width").unwrap(), "7px");
    assert_eq!(style_of(html, &author, "#p").color, Color::rgb8(255, 0, 0));
}

#[test]
fn ua_important_beats_author_important() {
    // css-cascade-5 §6.1: UA `!important` is the strongest tier of
    // all. `assets/ua.css` uses none, so a UA sheet of the test's own
    // stands in for the built-in one.
    let ua = sheet("p { color: red !important; display: block; }");
    let author = [sheet(
        "p { color: blue !important; display: inline !important; }",
    )];
    let document = Document::from_node(&html::parse_document("<p>x</p>").expect("never fails"));
    let ua = [ua];
    let mut features = SelectorFeatures::default();
    let ua_set = RuleSet::new(&ua, &mut features);
    let author_set = RuleSet::new(&author, &mut features);
    let context = CascadeContext::default();
    let styles = Cascader::new(
        &document,
        ua_set.in_force(&ua, &[]),
        author_set.in_force(&author, &[]),
        &context,
        Vec::new(),
        0,
    )
    .cascade(None);
    let p = styles.get(first(&document, "p")).expect("styled");
    assert_eq!(p.color, Color::rgb8(255, 0, 0));
    // A normal UA declaration still loses to an important author one.
    assert_eq!(p.display, Display::Inline);
}

#[test]
fn css_wide_keywords_resolve_against_parent_or_initial() {
    let sheets = [sheet(
        "div { color: red; margin: 5px; }
             a { color: inherit; }
             p { margin: initial; display: unset; }
             span { color: unset; }
             b { color: initial; }",
    )];
    let html = "<div><a href=x>link</a><p>para</p><span>s</span><b>bold</b></div>";
    // `a` is UA blue; `inherit` takes the div's red instead.
    assert_eq!(style_of(html, &sheets, "a").color, Color::rgb8(255, 0, 0));
    // `p`'s UA margin (16px 0) resets to the initial 0.
    assert_eq!(style_of(html, &sheets, "p").margin, px4([0.0; 4]));
    // `display` is not inherited, so `unset` is `initial` (inline).
    assert_eq!(style_of(html, &sheets, "p").display, Display::Inline);
    // `color` is inherited, so `unset` is `inherit` (red).
    assert_eq!(
        style_of(html, &sheets, "span").color,
        Color::rgb8(255, 0, 0)
    );
    // `initial` for `color` is black, whatever the parent says.
    assert_eq!(style_of(html, &sheets, "b").color, Color::BLACK);
    // `font-size: inherit` through the first pass.
    let sheets = [sheet("div { font-size: 30px; } p { font-size: inherit; }")];
    assert_eq!(
        style_of("<div><p>x</p></div>", &sheets, "p").font_size_px,
        30.0
    );
    // A `font-variant` longhand's `initial` is its own, not what the
    // element inherited.
    let sheets = [sheet(
        "div { font-variant-caps: small-caps; } p { font-variant-caps: initial; }",
    )];
    let html = "<div><p>x</p><a>y</a></div>";
    assert_eq!(style_of(html, &sheets, "p").font().variant.caps, "normal");
    assert_eq!(
        style_of(html, &sheets, "a").font().variant.caps,
        "small-caps"
    );
}

#[test]
fn an_empty_border_value_is_ignored() {
    let sheets = [sheet("p { border: 1px solid red; border: ; }")];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.border_width, [1.0; 4]);
    assert_eq!(s.border_style, [BorderStyle::Solid; 4]);
    let sheets = [sheet("p { border: 1px solid red; border: !important; }")];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.border_width, [1.0; 4]);
}

#[test]
fn lengths_are_finite_bounded_and_non_negative_where_the_spec_says() {
    let sheets = [sheet(
        "p { margin: 0; font-size: 1e39px; padding: -5px; border-width: -1px; width: 1e30px;
                 margin-top: -1e39px; letter-spacing: 1e20px; }",
    )];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.font_size_px, 16.0, "an infinite font-size is ignored");
    assert_eq!(
        s.padding,
        [const { LengthPercentage::Px(0.0) }; 4],
        "negative padding is ignored"
    );
    assert_eq!(
        s.border_width, [3.0; 4],
        "negative border-width is ignored: medium stays"
    );
    assert_eq!(s.width, Size::Px(MAX_LENGTH_PX));
    assert_eq!(
        s.margin[TOP],
        LengthPercentageAuto::Px(0.0),
        "an infinite margin is ignored"
    );
    assert_eq!(s.letter_spacing, MAX_LENGTH_PX);
    let sheets = [sheet("p { font-size: -16px; }")];
    assert_eq!(style_of("<p>x</p>", &sheets, "p").font_size_px, 16.0);
    // A percentage is kept as written, or as a math function makes
    // it, and is a length in range once it is resolved; a math
    // function's `NaN` is 0 (M21), its infinity the largest a
    // percentage holds (D78).
    let sheets = [sheet(
        "p { width: 1e38%; padding-left: calc(1% * infinity); margin-left: calc(1% * NaN); }",
    )];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.width, Size::Percent(1e38));
    assert_eq!(
        s.width.length_percentage().map(|w| w.resolve(800.0)),
        Some(MAX_LENGTH_PX)
    );
    assert_eq!(s.padding[LEFT], LengthPercentage::Percent(f32::MAX));
    assert_eq!(s.padding[LEFT].resolve(800.0), MAX_LENGTH_PX);
    assert_eq!(s.padding[LEFT].resolve(0.0), 0.0);
    assert_eq!(s.margin[LEFT], LengthPercentageAuto::Percent(0.0));
}

#[test]
fn inline_style_beats_any_selector_matched_normal_rule() {
    let sheets = [sheet("#x { color: blue; }")]; // higher specificity than any selector could beat via inline... except inline always wins anyway
    let s = style_of("<p id='x' style='color: red'>x</p>", &sheets, "p");
    assert_eq!(s.color, Color::rgb8(255, 0, 0));
}

#[test]
fn author_important_beats_inline_normal() {
    let sheets = [sheet("p { color: blue !important; }")];
    let s = style_of("<p style='color: red'>x</p>", &sheets, "p");
    assert_eq!(s.color, Color::rgb8(0, 0, 255));
}

#[test]
fn inline_important_beats_author_important() {
    let sheets = [sheet("p { color: blue !important; }")];
    let s = style_of("<p style='color: red !important'>x</p>", &sheets, "p");
    assert_eq!(s.color, Color::rgb8(255, 0, 0));
}

#[test]
fn color_and_font_size_inherit_but_margin_does_not() {
    let sheets = [sheet("div { color: red; font-size: 20px; margin: 10px; }")];
    let s = style_of("<div><span>x</span></div>", &sheets, "span");
    assert_eq!(s.color, Color::rgb8(255, 0, 0));
    assert_eq!(s.font_size_px, 20.0);
    assert_eq!(s.margin, px4([0.0; 4])); // initial, not inherited
}

#[test]
fn em_on_font_size_resolves_against_parent() {
    let sheets = [sheet("div { font-size: 20px; } span { font-size: 2em; }")];
    let s = style_of("<div><span>x</span></div>", &sheets, "span");
    assert_eq!(s.font_size_px, 40.0);
}

#[test]
fn em_on_other_properties_resolves_against_self() {
    let sheets = [sheet("p { font-size: 10px; margin: 2em; }")];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.margin, px4([20.0; 4]));
}

#[test]
fn box_shorthand_expands_one_to_four_values() {
    // `padding`/`border-width`'s shorthand (`margin`'s own, which
    // additionally allows `auto` per value, is tested separately
    // below).
    assert_eq!(
        with_bases(|b| parse_border_width_shorthand(&css::tokenize("10px"), b)),
        Some([10.0; 4])
    );
    assert_eq!(
        with_bases(|b| parse_border_width_shorthand(&css::tokenize("10px 20px"), b)),
        Some([10.0, 20.0, 10.0, 20.0])
    );
    assert_eq!(
        with_bases(|b| parse_border_width_shorthand(&css::tokenize("10px 20px 30px"), b)),
        Some([10.0, 20.0, 30.0, 20.0])
    );
    assert_eq!(
        with_bases(|b| parse_border_width_shorthand(&css::tokenize("10px 20px 30px 40px"), b)),
        Some([10.0, 20.0, 30.0, 40.0])
    );
    assert_eq!(
        with_bases(|b| parse_border_width_shorthand(&css::tokenize("10px 20px 30px 40px 50px"), b)),
        None
    );
}

#[test]
fn margin_shorthand_expands_and_allows_auto_per_value() {
    use LengthPercentageAuto::{Auto, Px};
    assert_eq!(
        with_bases(|b| parse_margin_shorthand(&css::tokenize("10px auto"), b)),
        Some([Px(10.0), Auto, Px(10.0), Auto])
    );
    assert_eq!(
        with_bases(|b| parse_margin_shorthand(&css::tokenize("0 auto"), b)),
        Some([Px(0.0), Auto, Px(0.0), Auto])
    );
}

#[test]
fn margin_auto_reaches_computed_style() {
    let sheets = [sheet("p { margin: 0 auto; }")];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.margin[LEFT], LengthPercentageAuto::Auto);
    assert_eq!(s.margin[RIGHT], LengthPercentageAuto::Auto);
    assert_eq!(s.margin[TOP], LengthPercentageAuto::Px(0.0));
}

#[test]
fn text_align_parses_and_inherits() {
    let sheets = [sheet("div { text-align: center; }")];
    let s = style_of("<div><span>x</span></div>", &sheets, "span");
    assert_eq!(s.text_align, TextAlign::Center, "inherited from div");
}

#[test]
fn text_align_unknown_value_is_ignored() {
    let sheets = [sheet("p { text-align: middle; }")];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.text_align, TextAlign::Start); // initial value, untouched
}

#[test]
fn text_align_sets_its_longhands_and_matches_the_parent() {
    // css-text-3 §7 (M21.7).
    let of = |css_src: &str, selector: &str| {
        let s = style_of(
            "<div dir=rtl><p>x</p></div><ol><li>y</li></ol>",
            &[sheet(css_src)],
            selector,
        );
        (s.text_align, s.text_align_last, s.text_justify)
    };
    let auto = TextAlignLast::Auto;
    let justify = TextAlignLast::Align(TextAlign::Justify);
    for (value, expected) in [
        ("start", TextAlign::Start),
        ("END", TextAlign::End),
        ("left", TextAlign::Left),
        ("right", TextAlign::Right),
        ("center", TextAlign::Center),
        ("justify", TextAlign::Justify),
    ] {
        assert_eq!(
            of(
                &format!("p {{ text-align-last: right; text-align: {value} }}"),
                "p"
            ),
            (expected, auto, TextJustify::Auto),
            "{value}"
        );
    }
    assert_eq!(
        of("p { text-align: justify-all }", "p"),
        (TextAlign::Justify, justify, TextJustify::Auto)
    );
    // `match-parent`: the parent's, its start the right in a
    // right-to-left parent; the list item's is the user agent's.
    assert_eq!(
        of("p { text-align: match-parent }", "p").0,
        TextAlign::Right
    );
    assert_eq!(
        of(
            "div { text-align: end; text-align-last: start } p { text-align: match-parent }",
            "p"
        ),
        (
            TextAlign::Left,
            TextAlignLast::Align(TextAlign::Right),
            TextJustify::Auto
        )
    );
    assert_eq!(of("", "li").0, TextAlign::Left);
    // The longhands alone, and `text-justify`.
    assert_eq!(
        of(
            "p { text-align-all: center; text-align-last: justify; text-justify: distribute }",
            "p"
        ),
        (TextAlign::Center, justify, TextJustify::InterCharacter)
    );
    assert_eq!(
        of("p { text-align-all: justify-all; text-justify: none }", "p"),
        (TextAlign::Start, auto, TextJustify::None)
    );
    // Inherited, all three.
    assert_eq!(
        of(
            "div { text-align: justify-all; text-justify: inter-word }",
            "p"
        ),
        (TextAlign::Justify, justify, TextJustify::InterWord)
    );
}

#[test]
fn text_transform_parses_and_inherits() {
    let sheets = [sheet("div { text-transform: uppercase; }")];
    let s = style_of("<div><span>x</span></div>", &sheets, "span");
    assert_eq!(s.text_transform, TextTransform::Uppercase);
}

#[test]
fn positioning_properties_parse_and_are_not_inherited() {
    let html = "<div><p>x</p></div>";
    let sheets = [sheet(
        "div { float: left; clear: both; position: relative; top: 10px; right: 5%;
                   bottom: auto; left: 2em; z-index: 3; }",
    )];
    let div = style_of(html, &sheets, "div");
    assert_eq!(div.float, Float::Left);
    assert_eq!(div.clear, Clear::Both);
    assert_eq!(div.position, Position::Relative);
    assert_eq!(div.inset[TOP], LengthPercentageAuto::Px(10.0));
    assert_eq!(div.inset[RIGHT], LengthPercentageAuto::Percent(5.0));
    assert_eq!(div.inset[BOTTOM], LengthPercentageAuto::Auto);
    assert_eq!(div.inset[LEFT], LengthPercentageAuto::Px(32.0));
    assert_eq!(div.z_index, Some(3));
    let p = style_of(html, &sheets, "p");
    assert_eq!(p.float, Float::None);
    assert_eq!(p.clear, Clear::None);
    assert_eq!(p.position, Position::Static);
    assert_eq!(p.inset, [const { LengthPercentageAuto::Auto }; 4]);
    assert_eq!(p.z_index, None);
    // Every keyword, whatever its case; an unknown one leaves the
    // value alone; `z-index` takes an integer or `auto`, nothing
    // else.
    for (value, expected) in [
        ("none", Position::Static),
        ("RELATIVE", Position::Relative),
        ("absolute", Position::Absolute),
        ("fixed", Position::Fixed),
        ("sticky", Position::Sticky),
        ("stuck", Position::Static),
    ] {
        let sheets = [sheet(&format!("p {{ position: {value}; }}"))];
        assert_eq!(style_of(html, &sheets, "p").position, expected, "{value}");
    }
    for (value, expected) in [
        ("none", Clear::None),
        ("LEFT", Clear::Left),
        ("right", Clear::Right),
        ("both", Clear::Both),
        ("all", Clear::None),
    ] {
        let sheets = [sheet(&format!("p {{ clear: {value}; }}"))];
        assert_eq!(style_of(html, &sheets, "p").clear, expected, "{value}");
    }
    for (value, expected) in [
        ("auto", None),
        ("-1", Some(-1)),
        ("0", Some(0)),
        ("2147483647", Some(i32::MAX)),
        // Beyond an `i32`, clamped (css-values-4 §5); `1e10` is a
        // number, not an integer.
        ("2147483648", Some(i32::MAX)),
        ("-17014118346", Some(i32::MIN)),
        ("1.5", None),
        ("1e10", None),
        ("10px", None),
    ] {
        let sheets = [sheet(&format!("p {{ z-index: {value}; }}"))];
        assert_eq!(style_of(html, &sheets, "p").z_index, expected, "{value}");
    }
    // The css-wide keywords.
    let sheets = [sheet(
        "div { position: absolute; top: 4px; z-index: 2; }
             p { position: inherit; top: inherit; z-index: inherit; }",
    )];
    let p = style_of(html, &sheets, "p");
    assert_eq!(p.position, Position::Absolute);
    assert_eq!(p.inset[TOP], LengthPercentageAuto::Px(4.0));
    assert_eq!(p.z_index, Some(2));
    let sheets = [sheet(
        "p { float: right; float: unset; clear: left; clear: initial; }",
    )];
    let p = style_of(html, &sheets, "p");
    assert_eq!((p.float, p.clear), (Float::None, Clear::None));
}

#[test]
fn floats_and_absolutely_positioned_boxes_follow_css2_section_9_7() {
    // An absolutely positioned box does not float; a float or an
    // absolutely positioned box that is inline-level is a block.
    let html = "<div><span>x</span></div>";
    let span = |css: &str| style_of(html, &[sheet(css)], "span");
    let s = span("span { float: left; }");
    assert_eq!((s.float, s.display), (Float::Left, Display::Block));
    let s = span("span { position: absolute; float: right; }");
    assert_eq!((s.float, s.display), (Float::None, Display::Block));
    let s = span("span { position: fixed; display: inline-block; }");
    assert_eq!(s.display, Display::Block);
    // A relatively positioned inline stays inline; a float that is
    // `display: none` stays none.
    let s = span("span { position: relative; }");
    assert_eq!(s.display, Display::Inline);
    let s = span("span { float: left; display: none; }");
    assert_eq!(s.display, Display::None);
    // §9.7's table for the table values (M12): an inline table
    // becomes a table, a table-internal box a block, a table stays
    // a table, and none of it applies to a box in flow.
    let s = span("span { float: left; display: inline-table; }");
    assert_eq!(s.display, Display::Table);
    let s = span("span { position: absolute; display: table-cell; }");
    assert_eq!(s.display, Display::Block);
    let s = span("span { float: right; display: table-row-group; }");
    assert_eq!(s.display, Display::Block);
    let s = span("span { float: right; display: table; }");
    assert_eq!(s.display, Display::Table);
    let s = span("span { position: relative; display: table-cell; }");
    assert_eq!(s.display, Display::TableCell);
}

#[test]
fn overflow_parses_its_five_keywords_and_is_not_inherited() {
    for (value, expected) in [
        ("visible", Overflow::Visible),
        ("hidden", Overflow::Hidden),
        ("scroll", Overflow::Scroll),
        ("auto", Overflow::Auto),
        ("clip", Overflow::Clip),
        ("HIDDEN", Overflow::Hidden),
    ] {
        let sheets = [sheet(&format!("div {{ overflow: {value}; }}"))];
        assert_eq!(
            style_of("<div><p>x</p></div>", &sheets, "div").overflow(),
            expected,
            "{value}"
        );
        assert_eq!(
            style_of("<div><p>x</p></div>", &sheets, "p").overflow(),
            Overflow::Visible,
            "overflow is not inherited ({value})"
        );
    }
    // An unknown keyword leaves the initial value; two are the axes',
    // `visible` beside a scrolling axis computing to `auto` and
    // `clip` to `hidden`.
    let sheets = [sheet(
        "div { overflow: clipped; } p { overflow: hidden visible; }",
    )];
    assert_eq!(
        style_of("<div><p>x</p></div>", &sheets, "div").overflow(),
        Overflow::Visible
    );
    let p = style_of("<div><p>x</p></div>", &sheets, "p");
    assert_eq!(
        (p.overflow_x, p.overflow_y),
        (Overflow::Hidden, Overflow::Auto)
    );
    assert_eq!(p.overflow(), Overflow::Auto);
    // A clip beside a scrolling axis stays: a single-axis scroll
    // container, as the reference browser has it.
    let sheets = [sheet("p { overflow-y: scroll; overflow-x: clip }")];
    let p = style_of("<div><p>x</p></div>", &sheets, "p");
    assert_eq!(
        (p.overflow_x, p.overflow_y),
        (Overflow::Clip, Overflow::Scroll)
    );
    let sheets = [sheet("p { overflow-y: clip }")];
    let p = style_of("<div><p>x</p></div>", &sheets, "p");
    assert_eq!(
        (p.overflow_x, p.overflow_y),
        (Overflow::Visible, Overflow::Clip)
    );
    assert_eq!(p.overflow(), Overflow::Clip);
    // `inherit` reads the parent, `initial`/`unset` the initial value.
    let sheets = [sheet("div { overflow: hidden; } p { overflow: inherit; }")];
    assert_eq!(
        style_of("<div><p>x</p></div>", &sheets, "p").overflow(),
        Overflow::Hidden
    );
    let sheets = [sheet(
        "div { overflow: hidden; } p { overflow: hidden; } p { overflow: unset; }",
    )];
    assert_eq!(
        style_of("<div><p>x</p></div>", &sheets, "p").overflow(),
        Overflow::Visible
    );
}

#[test]
fn box_sizing_and_the_min_and_max_sizes_parse() {
    let sheets = [sheet(
        "p { box-sizing: border-box; min-width: 10px; max-width: 50%; min-height: 2em;
                 max-height: none; }",
    )];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.box_sizing, BoxSizing::BorderBox);
    assert_eq!(s.min_width, Size::Px(10.0));
    assert_eq!(s.max_width, MaxSize::Percent(50.0));
    assert_eq!(s.min_height, Size::Px(32.0));
    assert_eq!(s.max_height, MaxSize::None);
    // Negative sizes and unknown keywords are ignored; `max-width:
    // none` undoes an earlier value; the properties are not
    // inherited and take the css-wide keywords.
    let sheets = [sheet(
        "div { max-width: 100px; box-sizing: border-box; }
             p { min-width: -1px; max-height: -5%; box-sizing: padding-box; max-width: 40px; }
             p { max-width: none; }",
    )];
    let s = style_of("<div><p>x</p></div>", &sheets, "p");
    assert_eq!(s.min_width, Size::Auto);
    assert_eq!(s.max_height, MaxSize::None);
    assert_eq!(s.box_sizing, BoxSizing::ContentBox);
    assert_eq!(s.max_width, MaxSize::None);
    let sheets = [sheet("div { max-width: 100px; } p { max-width: inherit; }")];
    assert_eq!(
        style_of("<div><p>x</p></div>", &sheets, "p").max_width,
        MaxSize::Px(100.0)
    );
}

#[test]
fn white_space_is_the_shorthand_of_collapse_and_wrap_mode() {
    let ws = |css: &str| {
        let sheets = [sheet(&format!("p {{ {css} }}"))];
        style_of("<p>x</p>", &sheets, "p").white_space
    };
    let pair = |collapse, wrap| WhiteSpace { collapse, wrap };
    for (value, expected) in [
        ("normal", WhiteSpace::NORMAL),
        ("pre", WhiteSpace::PRE),
        ("pre-wrap", WhiteSpace::PRE_WRAP),
        ("pre-line", WhiteSpace::PRE_LINE),
        ("nowrap", WhiteSpace::NOWRAP),
        ("break-spaces", WhiteSpace::BREAK_SPACES),
        (
            "preserve-spaces",
            pair(WhiteSpaceCollapse::PreserveSpaces, true),
        ),
        (
            "nowrap preserve-breaks",
            pair(WhiteSpaceCollapse::PreserveBreaks, false),
        ),
        ("wrap", WhiteSpace::NORMAL),
    ] {
        assert_eq!(ws(&format!("white-space: {value}")), expected, "{value}");
    }
    for invalid in ["wrap wrap", "pre nowrap", "collapse preserve", "bogus"] {
        assert_eq!(
            ws(&format!("white-space: pre; white-space: {invalid}")),
            WhiteSpace::PRE,
            "{invalid}"
        );
    }
    assert_eq!(
        ws("white-space: pre; text-wrap-mode: wrap"),
        WhiteSpace::PRE_WRAP
    );
    assert_eq!(
        ws("white-space-collapse: preserve-breaks"),
        WhiteSpace::PRE_LINE
    );
    assert_eq!(
        ws("text-wrap: balance; white-space-collapse: preserve"),
        WhiteSpace::PRE_WRAP
    );
    assert_eq!(ws("text-wrap: nowrap"), WhiteSpace::NOWRAP);
    assert_eq!(
        ws("white-space: pre; text-wrap: balance"),
        WhiteSpace::PRE_WRAP
    );
    // Inherited, longhand by longhand.
    let sheets = [sheet("div { white-space: pre } p { text-wrap-mode: wrap }")];
    assert_eq!(
        style_of("<div><p>x</p></div>", &sheets, "p").white_space,
        WhiteSpace::PRE_WRAP
    );
}

#[test]
fn text_breaking_visibility_and_text_shadow_are_computed_and_inherited() {
    use crate::computed::{OverflowWrap, Visibility, WordBreak};
    let sheets = [sheet(
        "div { overflow-wrap: anywhere; word-break: keep-all; visibility: hidden; \
             text-shadow: 1px 2px red, blue 0 0 3px } \
             i { word-wrap: break-word; word-break: break-all; visibility: visible } \
             b { visibility: collapse; text-shadow: none } \
             u { text-shadow: 1px 2px 3px 4px } s { text-shadow: inset 1px 1px }",
    )];
    let html = "<div><p>x</p><i>y</i><b>z</b><u>u</u><s>s</s></div>";
    let p = style_of(html, &sheets, "p");
    assert_eq!(
        (p.overflow_wrap, p.word_break, p.visibility),
        (
            OverflowWrap::Anywhere,
            WordBreak::KeepAll,
            Visibility::Hidden
        )
    );
    assert_eq!(p.decoration().text_shadow.len(), 2);
    assert_eq!(p.decoration().text_shadow[1].blur, 3.0);
    let i = style_of(html, &sheets, "i");
    assert_eq!(
        (i.overflow_wrap, i.word_break, i.visibility),
        (
            OverflowWrap::BreakWord,
            WordBreak::BreakAll,
            Visibility::Visible
        )
    );
    let unset = [sheet("div { visibility: hidden } p { visibility: unset }")];
    assert_eq!(
        style_of("<div><p>x</p></div>", &unset, "p").visibility,
        Visibility::Hidden
    );
    let b = style_of(html, &sheets, "b");
    assert_eq!(b.visibility, Visibility::Collapse);
    assert!(b.decoration().text_shadow.is_empty());
    // A spread or `inset` is no text shadow: the inherited one stands.
    for tag in ["u", "s"] {
        assert_eq!(
            style_of(html, &sheets, tag).decoration().text_shadow.len(),
            2,
            "{tag}"
        );
    }
    let value = |name| crate::serialize::computed_value(&p, name).unwrap();
    assert_eq!(
        value("text-shadow"),
        "rgb(255, 0, 0) 1px 2px 0px, rgb(0, 0, 255) 0px 0px 3px"
    );
    assert_eq!(value("overflow-wrap"), "anywhere");
    assert_eq!(value("word-break"), "keep-all");
    assert_eq!(value("visibility"), "hidden");
    let pre_line = style_of(
        "<p>x</p>",
        &[sheet("p { white-space: preserve-breaks nowrap }")],
        "p",
    );
    let value = |name| crate::serialize::computed_value(&pre_line, name).unwrap();
    assert_eq!(value("white-space"), "preserve-breaks nowrap");
    assert_eq!(value("white-space-collapse"), "preserve-breaks");
    assert_eq!(value("text-wrap-mode"), "nowrap");
}

#[test]
fn letter_and_word_spacing_accept_lengths_and_normal() {
    let sheets = [sheet(
        "p { letter-spacing: 2px; word-spacing: 1em; font-size: 10px; }",
    )];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.letter_spacing, 2.0);
    assert_eq!(s.word_spacing, 10.0); // 1em at font-size: 10px

    let sheets = [sheet(
        "div { letter-spacing: 5px; } p { letter-spacing: normal; }",
    )];
    let s = style_of("<div><p>x</p></div>", &sheets, "p");
    assert_eq!(
        s.letter_spacing, 0.0,
        "`normal` resets, it doesn't just fail to parse"
    );
}

#[test]
fn dir_attribute_sets_direction_and_inherits() {
    let s = style_of(r#"<div dir="rtl"><span>x</span></div>"#, &[], "span");
    assert_eq!(
        s.direction,
        Direction::Rtl,
        "inherited from the div's dir attribute"
    );

    let s = style_of(r#"<p dir="ltr">x</p>"#, &[], "p");
    assert_eq!(s.direction, Direction::Ltr);

    // Unrecognized (e.g. `auto`, which v1 doesn't content-sniff for)
    // leaves the inherited/initial value alone rather than erroring.
    let s = style_of(r#"<p dir="auto">x</p>"#, &[], "p");
    assert_eq!(s.direction, Direction::Ltr);
}

#[test]
fn width_accepts_auto_px_and_percent() {
    let auto = style_of("<p>x</p>", &[], "p");
    assert_eq!(auto.width, Size::Auto); // initial value

    let sheets = [sheet("p { width: 200px; }")];
    assert_eq!(style_of("<p>x</p>", &sheets, "p").width, Size::Px(200.0));

    let sheets = [sheet("p { width: 50%; }")];
    assert_eq!(
        style_of("<p>x</p>", &sheets, "p").width,
        Size::Percent(50.0)
    );
}

#[test]
fn height_margins_and_padding_keep_percentages_for_layout() {
    let sheets = [sheet("p { height: 300px; }")];
    assert_eq!(style_of("<p>x</p>", &sheets, "p").height, Size::Px(300.0));
    // A percentage is kept as written (M10.1): only layout knows the
    // containing block it is a percentage of.
    let sheets = [sheet(
        "p { height: 50%; margin: 5% auto; padding: 10% 2px; }",
    )];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.height, Size::Percent(50.0));
    assert_eq!(
        s.margin,
        [
            LengthPercentageAuto::Percent(5.0),
            LengthPercentageAuto::Auto,
            LengthPercentageAuto::Percent(5.0),
            LengthPercentageAuto::Auto,
        ]
    );
    assert_eq!(
        s.padding,
        [
            LengthPercentage::Percent(10.0),
            LengthPercentage::Px(2.0),
            LengthPercentage::Percent(10.0),
            LengthPercentage::Px(2.0),
        ]
    );
    // Padding takes no negative percentage; a margin may be negative.
    let sheets = [sheet("p { padding: -5%; margin: -5%; }")];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.padding, [const { LengthPercentage::Px(0.0) }; 4]);
    assert_eq!(s.margin[TOP], LengthPercentageAuto::Percent(-5.0));
}

/// A font that answers `ex` with 0.4em, `ch` with 0.6em, `cap` with
/// 0.7em, `ic` with 0.9em and a normal line with 1.25em, so a test
/// can tell the trait's answer from the fallbacks; a family named
/// `wide` twice each.
struct StubFont;

impl FontMeasure for StubFont {
    fn units(&self, font: &FontProps, size: f32) -> FontUnits {
        let k = if font.family.contains("wide") {
            2.0
        } else {
            1.0
        };
        // A fixed-width family's zero is narrower.
        let zero = if &*font.family == "monospace" {
            0.5
        } else {
            0.6
        };
        FontUnits {
            x_height: size * 0.4 * k,
            zero_advance: size * zero * k,
            cap_height: size * 0.7 * k,
            ic_advance: size * 0.9 * k,
            normal_line_height: size * 1.25 * k,
        }
    }
}

/// A context with [`StubFont`] in an 800 by 600 viewport.
fn stub_context() -> CascadeContext<'static> {
    CascadeContext {
        viewport_width: 800.0,
        viewport_height: 600.0,
        fonts: Some(&StubFont),
        language: None,
        media: Media::screen(800.0, 600.0),
        animations: None,
        inline_styles: None,
        frame_margins: FrameMargins::default(),
        top_layer: None,
    }
}

#[test]
fn the_font_relative_units_measure_the_elements_font_and_line() {
    let context = stub_context();
    let sheets = [sheet(
        "html { font-size: 20px; line-height: 30px; font-family: wide }
             body { font-family: serif; line-height: 2lh }
             p { width: 1ch; font-size: 10px; line-height: 2; font-family: wide;
                 margin: 1cap 1ic 1lh 1rlh; padding: 1rex 1rch 1rcap 1ric }
             span { font-size: 2ex; font-weight: calc(1em / 1px) }",
    )];
    let html = "<p>x<span>y</span></p>";
    let p = style_of_in(html, &sheets, "p", &context);
    use LengthPercentageAuto::Px;
    assert_eq!(p.width, Size::Px(12.0), "ch of its own wide font, after it");
    assert_eq!(
        p.margin,
        [Px(14.0), Px(18.0), Px(20.0), Px(30.0)],
        "cap, ic and lh its own, rlh the root's line"
    );
    assert_eq!(
        p.padding,
        [16.0, 24.0, 28.0, 36.0].map(LengthPercentage::Px),
        "the root's font at the root's size"
    );
    // `lh` in `line-height` is the parent's line.
    let body = style_of_in(html, &sheets, "body", &context);
    assert_eq!(
        body.font().line_height,
        crate::computed::LineHeight::Px(60.0)
    );
    // In the font properties the units are the parent's.
    let span = style_of_in(html, &sheets, "span", &context);
    assert_eq!(span.font_size_px, 16.0, "2ex of the parent's wide 10px");
    assert_eq!(span.font().weight, 10.0, "em of the parent's 10px");
    // On the root the root units are the initial font's in its font
    // properties.
    let sheets = [sheet(
        "html { font-size: 20px; line-height: 2rlh; margin: 1rlh }",
    )];
    let root = style_of_in(html, &sheets, "html", &context);
    assert_eq!(
        root.font().line_height,
        crate::computed::LineHeight::Px(40.0),
        "2 of 1.25 * 16"
    );
    assert_eq!(root.margin[TOP], Px(40.0), "its own line elsewhere");
}

#[test]
fn a_color_mix_of_currentcolor_is_inherited_unresolved() {
    let sheets = [sheet(
        "div { color: red; background-color: color-mix(in srgb, currentColor 50%, lime) }
             p { color: blue; background-color: inherit }
             span { color: lime }",
    )];
    let html = "<div><p>x<span>y</span></p></div>";
    let channels = |c: Color| [c.r, c.g, c.b].map(|v| (v * 100.0).round() / 100.0);
    assert_eq!(
        channels(style_of(html, &sheets, "div").background_color),
        [0.5, 0.5, 0.0]
    );
    // The child mixes its own colour, not its parent's mix.
    assert_eq!(
        channels(style_of(html, &sheets, "p").background_color),
        [0.0, 0.5, 0.5]
    );
    // An element that sets none has none.
    assert_eq!(style_of(html, &sheets, "span").background().color_mix, None);
    // A relative colour from it and a contrast with it likewise
    // (D78).
    for (value, own, child) in [
        (
            "rgb(from currentcolor calc(255 - r) g b)",
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 1.0],
        ),
        ("contrast-color(currentcolor)", [1.0; 3], [0.0; 3]),
    ] {
        let sheets = [sheet(&format!(
            "div {{ color: black; background-color: {value} }}
                 p {{ color: white; background-color: inherit }}"
        ))];
        let html = "<div><p>x</p></div>";
        let of = |selector| channels(style_of(html, &sheets, selector).background_color);
        assert_eq!(of("div"), own, "{value}");
        assert_eq!(of("p"), child, "{value}: the child's own colour");
    }
}

#[test]
fn font_weight_and_style_take_em_of_the_parent() {
    let sheets = [sheet(
        "div { font-size: 10px } p { font-size: 100px; font-weight: calc(1em / 1px);
             font-style: oblique calc(1em / 1px * 1deg) }",
    )];
    let p = style_of("<div><p>x</p></div>", &sheets, "p");
    assert_eq!(p.font().weight, 10.0);
    assert_eq!(p.font().style, crate::computed::FontStyle::Oblique(10.0));
}

/// [`style_of`] with a cascade context.
fn style_of_in(
    html: &str,
    sheets: &[css::Stylesheet],
    selector: &str,
    context: &CascadeContext<'_>,
) -> ComputedStyle {
    let document = Document::from_node(&html::parse_document(html).expect("never fails"));
    let styles = cascade_document(&document, sheets, context);
    let list = parse_selector_list(&css::tokenize(selector)).expect("valid selector");
    document
        .subtree(document.root())
        .find(|&id| matches_selector_list(&document, id, &list))
        .and_then(|id| styles.get(id).cloned())
        .expect("the selector matches an element")
}

#[test]
fn relative_units_resolve_against_the_context() {
    let context = stub_context();
    let sheets = [sheet(
        "html { font-size: 20px }
             p { font-size: 10px; margin: 2rem 1ex 1ch 1em; padding: 10vw 10vh 10vmin 10vmax;
                 width: 1in; letter-spacing: 12pt; }",
    )];
    let s = style_of_in("<p>x</p>", &sheets, "p", &context);
    use LengthPercentageAuto::Px;
    assert_eq!(
        s.margin,
        [Px(40.0), Px(4.0), Px(6.0), Px(10.0)],
        "rem of the root's 20px, ex and ch from the font, em of its own 10px"
    );
    assert_eq!(
        s.padding,
        [
            LengthPercentage::Px(80.0),
            LengthPercentage::Px(60.0),
            LengthPercentage::Px(60.0),
            LengthPercentage::Px(80.0),
        ],
        "vw, vh, vmin, vmax of 800 by 600"
    );
    assert_eq!(s.width, Size::Px(96.0), "an inch is 96px");
    assert_eq!(s.letter_spacing, 16.0, "12pt is 16px");
    for (value, px) in [
        ("2.54cm", 96.0),
        ("25.4mm", 96.0),
        ("40q", 96.0 / 2.54),
        ("1pc", 16.0),
    ] {
        let sheets = [sheet(&format!("p {{ width: {value} }}"))];
        let w = style_of_in("<p>x</p>", &sheets, "p", &context).width;
        let Size::Px(got) = w else {
            panic!("{value} is a length");
        };
        assert!((got - px).abs() < 1e-3, "{value}: {got} != {px}");
    }
}

#[test]
fn ch_is_the_zero_of_the_elements_own_font_family() {
    let context = CascadeContext {
        fonts: Some(&StubFont),
        ..CascadeContext::default()
    };
    let sheets = [sheet(
        "p { font-size: 10px; width: 10ch }              .mono { font-family: monospace } span { width: 10ch } \
             .short { font: 10px monospace }",
    )];
    let html = "<p>x</p><p class=mono><span>y</span></p><p class=short>z</p>";
    let px = |selector| match style_of_in(html, &sheets, selector, &context).width {
        Size::Px(px) => px,
        other => panic!("{other:?}"),
    };
    assert_eq!(px("p"), 60.0, "the primary font's zero");
    assert_eq!(px(".mono"), 50.0, "the family the element declares");
    assert_eq!(px("span"), 50.0, "the family it inherits");
    assert_eq!(px(".short"), 50.0, "the family the shorthand sets");
}

#[test]
fn rem_is_the_root_font_size_and_the_initial_value_on_the_root() {
    let sheets = [sheet(
        "html { font-size: 2rem } body { margin: 1rem } p { font-size: 150% }",
    )];
    assert_eq!(
        style_of("<p>x</p>", &sheets, "html").font_size_px,
        32.0,
        "on the root, rem is the initial 16px"
    );
    assert_eq!(
        style_of("<p>x</p>", &sheets, "body").margin[TOP],
        LengthPercentageAuto::Px(32.0)
    );
    assert_eq!(
        style_of("<p>x</p>", &sheets, "p").font_size_px,
        48.0,
        "a percentage font size is of the parent's, the body's, which \
             it inherits from the root"
    );
    // The root's other properties take its own font size.
    let sheets = [sheet(":root { font-size: 50px; margin-left: 2rem }")];
    assert_eq!(
        style_of("<p>x</p>", &sheets, "html").margin[LEFT],
        LengthPercentageAuto::Px(100.0)
    );
}

#[test]
fn viewport_and_font_units_fall_back_without_a_context_and_say_when_used() {
    // No context: the viewport is zero and the font units are half
    // an em (css-values-4 §6.1.1's fallbacks).
    let sheets = [sheet("p { width: 10vw; margin: 1ex 1ch 0 0 }")];
    let document = Document::from_node(&html::parse_document("<p>x</p>").expect("parses"));
    let styles = cascade_document(&document, &sheets, &CascadeContext::default());
    assert!(styles.uses_viewport_units);
    let p = styles.get(first(&document, "p")).expect("styled");
    assert_eq!(p.width, Size::Px(0.0));
    assert_eq!(p.margin[TOP], LengthPercentageAuto::Px(8.0));
    assert_eq!(p.margin[RIGHT], LengthPercentageAuto::Px(8.0));
    // A document without viewport units says so, so a resize need
    // not recascade it.
    let sheets = [sheet("p { width: 10em; margin: 1rem }")];
    let styles = cascade_document(&document, &sheets, &CascadeContext::default());
    assert!(!styles.uses_viewport_units);
    // The units of a font or a line are said to be used, em and rem not.
    let context = stub_context();
    let styles = cascade_document(&document, &sheets, &context);
    assert!(!styles.uses_font_units);
    let sheets = [sheet("p { width: 1cap }")];
    assert!(cascade_document(&document, &sheets, &context).uses_font_units);
    // A unit nobody knows is not a length; an infinite one is
    // rejected even through a viewport unit.
    let sheets = [sheet("p { width: 10furlong; margin-top: 1e39vw }")];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.width, Size::Auto);
    assert_eq!(
        s.margin[TOP],
        LengthPercentageAuto::Px(16.0),
        "the UA sheet's margin stands"
    );
}

#[test]
fn border_shorthand_sets_width_style_and_color_in_any_order() {
    let sheets = [sheet("p { border: 2px solid red; }")];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.border_width, [2.0; 4]);
    assert_eq!(s.border_style, [BorderStyle::Solid; 4]);
    assert_eq!(s.border_color, [Color::rgb8(255, 0, 0); 4]);

    // Order-independence.
    let sheets = [sheet("p { border: red solid 2px; }")];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.border_width, [2.0; 4]);
    assert_eq!(s.border_color, [Color::rgb8(255, 0, 0); 4]);
    // An omitted width is `medium`.
    let sheets = [sheet("p { border: solid; }")];
    assert_eq!(style_of("<p>x</p>", &sheets, "p").border_width, [3.0; 4]);
}

#[test]
fn aspect_ratio_and_one_axis_of_a_background_position_are_computed_values() {
    // Gap batch E (G36, G40): the reference browser's computed values.
    let sheets = [sheet(
        "p { aspect-ratio: 16 / 9; background-position: 10px 20%, right }              i { aspect-ratio: auto 2 / 1 }",
    )];
    let html = "<p>x<i>y</i><b>z</b></p>";
    let value = |selector: &str, name: &str| {
        crate::serialize::computed_value(&style_of(html, &sheets, selector), name)
    };
    assert_eq!(value("p", "aspect-ratio").as_deref(), Some("16 / 9"));
    assert_eq!(value("i", "aspect-ratio").as_deref(), Some("auto 2 / 1"));
    assert_eq!(value("b", "aspect-ratio").as_deref(), Some("auto"));
    assert_eq!(
        value("p", "background-position-x").as_deref(),
        Some("10px, 100%")
    );
    assert_eq!(
        value("p", "background-position-y").as_deref(),
        Some("20%, 50%")
    );
    assert_eq!(value("b", "background-position-x").as_deref(), Some("0%"));
    // A position's percentages wait for their basis, which may be
    // negative, before they are compared.
    let sheets = [sheet("p { background-position: min(0%, 100%) 0 }")];
    let p = style_of(html, &sheets, "p");
    assert!(matches!(
        p.background().position_x[0],
        LengthPercentage::Calc(_)
    ));
}

#[test]
fn currentcolor_keeps_its_keyword_and_is_inherited_as_it() {
    // D66, G226: the keyword is inherited, explicitly or by an
    // inherited property, and is the inheriting element's colour.
    let html = "<div style=\"color: red; border-color: currentcolor; \
                    background-color: currentcolor; text-shadow: 1px 1px; \
                    box-shadow: currentcolor 1px 1px; \
                    background-image: linear-gradient(currentcolor, red)\">\
                    <p style=\"color: blue; border-color: inherit; \
                    background-color: inherit; box-shadow: inherit; \
                    background-image: inherit\">x</p></div>";
    let blue = Color::rgb8(0, 0, 255);
    let p = style_of(html, &[], "p");
    assert_eq!(p.border_color.map(Color::used), [blue; 4]);
    assert!(p.border_color_is_current(TOP));
    assert_eq!(p.background_color.used(), blue);
    assert_eq!(p.decoration().text_shadow[0].color.used(), blue);
    assert_eq!(p.effects().box_shadow[0].color.used(), blue);
    let Some(Some(crate::computed::Image::Gradient(g))) = p.background().image.first() else {
        panic!("a gradient");
    };
    assert_eq!(
        g.items[0],
        crate::computed::GradientItem::Stop(Color::CURRENT.resolve(blue), None)
    );
    let div = style_of(html, &[], "div");
    assert_eq!(div.border_color[TOP].used(), Color::rgb8(255, 0, 0));
    // A colour mixed from it is the colour it is where it computes
    // (section 2 of the note).
    let html = "<div style=\"color: red; \
                    border-color: color-mix(in srgb, currentcolor, red)\">\
                    <p style=\"color: blue; border-color: inherit\">x</p></div>";
    let p = style_of(html, &[], "p");
    let top = p.border_color[TOP];
    assert_eq!((top.r, top.g, top.b), (1.0, 0.0, 0.0));
    assert!(!p.border_color_is_current(TOP));
}

#[test]
fn currentcolor_is_the_elements_colour_in_every_colour_property() {
    // Gap batch E: the reference browser's computed values.
    let sheets = [sheet(
        "div { color: rgb(0, 128, 0) } \
             p { background-color: currentcolor; \
                 border: 1px solid color-mix(in srgb, currentcolor, blue); \
                 outline-color: color-mix(in srgb, currentColor 50%, red); \
                 text-decoration-color: color-mix(in srgb, currentcolor, white) } \
             span { color: currentcolor; background: linear-gradient(currentcolor, red) } \
             b { color: color-mix(in srgb, currentcolor, blue) } \
             i { color: blue; background-color: currentcolor }",
    )];
    let html = "<div><p>x<span>y</span><b>z</b><i>w</i></p></div>";
    // The element's own colour, not the one it inherits.
    let i = style_of(html, &sheets, "i");
    assert_eq!(
        i.background_color,
        Color::CURRENT.resolve(Color::rgb8(0, 0, 255))
    );
    let p = style_of(html, &sheets, "p");
    let value = |s: &ComputedStyle, name: &str| crate::serialize::computed_value(s, name);
    assert_eq!(
        value(&p, "background-color").as_deref(),
        Some("rgb(0, 128, 0)")
    );
    assert_eq!(
        value(&p, "border-top-color").as_deref(),
        Some("color(srgb 0 0.25098 0.5)")
    );
    assert_eq!(
        value(&p, "outline-color").as_deref(),
        Some("color(srgb 0.5 0.25098 0)")
    );
    let span = style_of(html, &sheets, "span");
    assert_eq!(span.color, Color::rgb8(0, 128, 0));
    // The parent's colour is `color`'s own `currentcolor`.
    let b = style_of(html, &sheets, "b");
    assert_eq!(
        value(&b, "color").as_deref(),
        Some("color(srgb 0 0.25098 0.5)")
    );
    // A colour of another space computes as itself.
    let sheets = [sheet("p { color: oklch(60% 0.2 400deg / 50%) }")];
    let p = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(
        value(&p, "color").as_deref(),
        Some("oklch(0.6 0.2 40 / 0.5)")
    );
}

/// The styles of `html` under `css`, the user preferring `scheme`.
fn schemed(html: &str, css: &str, scheme: crate::ColorScheme) -> (Document, Styles) {
    let document = Document::from_node(&html::parse_document(html).expect("never fails"));
    let mut media = Media::screen(800.0, 600.0);
    media.preferences.color_scheme = scheme;
    let context = CascadeContext {
        media,
        ..CascadeContext::default()
    };
    let styles = cascade_document(&document, &[sheet(css)], &context);
    (document, styles)
}

#[test]
fn the_colour_scheme_decides_system_colours_light_dark_and_the_roots_colour() {
    use crate::ColorScheme::{Dark, Light};
    let value = |styles: &Styles, document: &Document, tag: &str, name: &str| {
        crate::serialize::computed_value(styles.get(first(document, tag)).expect("styled"), name)
            .unwrap()
    };
    // Gap batch E, D49: the reference browser's values.
    let css = "#d { color-scheme: dark } \
                   p { background-color: Canvas; border-top-color: light-dark(red, blue); \
                       outline-color: LinkText }";
    let html = "<div id=d><p>x</p></div><span><p>y</p></span>";
    let (document, styles) = schemed(html, css, Light);
    let p = styles.get(first(&document, "p")).unwrap();
    assert!(p.dark);
    assert_eq!(p.background_color, Color::rgb8(18, 18, 18));
    assert_eq!(p.border_color[TOP], Color::rgb8(0, 0, 255));
    assert_eq!(p.outline_color(), Color::rgb8(158, 158, 255));
    // An element's scheme leaves the colour it inherits.
    assert_eq!(p.color, Color::BLACK);
    assert_eq!(value(&styles, &document, "div", "color-scheme"), "dark");
    assert_eq!(value(&styles, &document, "span", "color-scheme"), "normal");
    // Words as written, `only` last; what is not a value is dropped.
    for (written, computed) in [
        ("light dark", "light dark"),
        ("only dark", "dark only"),
        ("dark light foo", "dark light foo"),
        ("normal", "normal"),
        ("normal dark", "normal"),
        ("only", "normal"),
        ("dark only only", "normal"),
        // A CSS-wide keyword is no scheme, and `only` is at an end.
        ("light inherit", "normal"),
        ("light revert-layer", "normal"),
        ("light only dark", "normal"),
        ("only light", "light only"),
    ] {
        let (document, styles) = schemed(
            "<div>x</div>",
            &format!("div {{ color-scheme: {written} }}"),
            Light,
        );
        assert_eq!(
            value(&styles, &document, "div", "color-scheme"),
            computed,
            "{written}"
        );
    }
    // The root's: its `color` is `CanvasText` by it.
    let (document, styles) = schemed("<p>x</p>", ":root { color-scheme: dark }", Light);
    assert_eq!(
        value(&styles, &document, "p", "color"),
        "rgb(255, 255, 255)"
    );
    // `light dark` is the user's choice.
    let css = ":root { color-scheme: light dark } p { background: light-dark(red, blue) }";
    let (document, styles) = schemed("<p>x</p>", css, Light);
    assert_eq!(
        value(&styles, &document, "p", "background-color"),
        "rgb(255, 0, 0)"
    );
    assert_eq!(value(&styles, &document, "p", "color"), "rgb(0, 0, 0)");
    let (document, styles) = schemed("<p>x</p>", css, Dark);
    assert_eq!(
        value(&styles, &document, "p", "background-color"),
        "rgb(0, 0, 255)"
    );
    assert_eq!(
        value(&styles, &document, "p", "color"),
        "rgb(255, 255, 255)"
    );
    // `normal` is the page's, its meta element's; the property wins.
    let html = "<head><meta name=color-scheme content='dark'></head><p>x</p>";
    let (document, styles) = schemed(html, "", Light);
    assert_eq!(
        value(&styles, &document, "p", "color"),
        "rgb(255, 255, 255)"
    );
    let (document, styles) = schemed(html, ":root { color-scheme: light }", Light);
    assert_eq!(value(&styles, &document, "p", "color"), "rgb(0, 0, 0)");
    let html = "<head><meta name=color-scheme content='light dark'></head><p>x</p>";
    let (document, styles) = schemed(html, "", Light);
    assert_eq!(value(&styles, &document, "p", "color"), "rgb(0, 0, 0)");
    // `color: initial` is `CanvasText` by the element's scheme.
    let (document, styles) = schemed(
        "<p>x</p>",
        "p { color-scheme: dark; color: initial }",
        Light,
    );
    assert_eq!(
        value(&styles, &document, "p", "color"),
        "rgb(255, 255, 255)"
    );
}

#[test]
fn border_radius_computes_as_the_reference_browser_writes_it() {
    // Gap batch E, D50.
    let value = |css: &str, name: &str| {
        let sheets = [sheet(&format!("div {{ {css} }}"))];
        let style = style_of("<div>x</div>", &sheets, "div");
        crate::serialize::computed_value(&style, name).unwrap()
    };
    assert_eq!(
        value("border-radius: 10px", "border-top-left-radius"),
        "10px"
    );
    let css = "border-radius: 10px 20px / 5px";
    assert_eq!(value(css, "border-top-left-radius"), "10px 5px");
    assert_eq!(value(css, "border-top-right-radius"), "20px 5px");
    assert_eq!(value(css, "border-bottom-right-radius"), "10px 5px");
    assert_eq!(value(css, "border-bottom-left-radius"), "20px 5px");
    let css = "border-radius: 1px 2px 3px";
    assert_eq!(value(css, "border-bottom-left-radius"), "2px");
    assert_eq!(value(css, "border-bottom-right-radius"), "3px");
    assert_eq!(
        value("border-top-left-radius: 10px 20%", "border-top-left-radius"),
        "10px 20%"
    );
    // A negative radius, or a third value, is no value.
    assert_eq!(
        value(
            "border-radius: 4px; border-radius: -1px",
            "border-top-left-radius"
        ),
        "4px"
    );
    assert_eq!(
        value(
            "border-radius: 4px; border-radius: 1px / 2px / 3px",
            "border-top-left-radius"
        ),
        "4px"
    );
    assert_eq!(
        value(
            "border-top-left-radius: 4px; border-top-left-radius: 1px 2px 3px",
            "border-top-left-radius"
        ),
        "4px"
    );
    // Radii set back to zero keep no copy.
    let sheets = [sheet("div { border-radius: 3px; border-radius: 0 }")];
    assert!(style_of("<div>x</div>", &sheets, "div").radii.is_none());
}

#[test]
fn filter_computes_as_the_reference_browser_writes_it() {
    // Gap batch E, D52: the reference browser's computed values.
    let value = |css: &str| {
        let sheets = [sheet(&format!("div {{ {css} }}"))];
        let style = style_of("<div>x</div>", &sheets, "div");
        crate::serialize::computed_value(&style, "filter").unwrap()
    };
    assert_eq!(
        value("filter: blur(2px) brightness(0.5)"),
        "blur(2px) brightness(0.5)"
    );
    assert_eq!(value("filter: grayscale()"), "grayscale(1)");
    assert_eq!(
        value("filter: drop-shadow(1px 2px 3px red)"),
        "drop-shadow(rgb(255, 0, 0) 1px 2px 3px)"
    );
    assert_eq!(
        value(
            "filter: hue-rotate(90deg) saturate(200%) sepia(1) invert(50%) opacity(0.5) contrast(2)"
        ),
        "hue-rotate(90deg) saturate(2) sepia(1) invert(0.5) opacity(0.5) contrast(2)"
    );
    assert_eq!(
        value("filter: drop-shadow(red 1px 2px)"),
        "drop-shadow(rgb(255, 0, 0) 1px 2px 0px)"
    );
    assert_eq!(
        value("filter: grayscale(250%) blur()"),
        "grayscale(1) blur(0px)"
    );
    assert_eq!(value("filter: hue-rotate(0.5turn)"), "hue-rotate(180deg)");
    // A calculation below the range is clamped to it.
    assert_eq!(
        value("filter: brightness(calc(-10)) contrast(calc(-10%))"),
        "brightness(0) contrast(0)"
    );
    for bad in [
        "blur(-1px)",
        "url(#f)",
        "brightness(-1)",
        "drop-shadow(1px 2px 3px 4px red)",
        "drop-shadow(inset 1px 2px)",
        "blur(1px) nope(1)",
        "blur(1px), opacity(1)",
    ] {
        assert_eq!(
            value(&format!("filter: invert(1); filter: {bad}")),
            "invert(1)",
            "{bad}"
        );
    }
    // A filter makes a stacking context and a containing block.
    let sheets = [sheet("div { filter: blur(1px) }")];
    let style = style_of("<div>x</div>", &sheets, "div");
    assert!(style.effects().is_stacking_context());
    assert!(style.effects().contains_all_of(true));
}

#[test]
fn box_shadow_computes_as_the_reference_browser_writes_it() {
    // Gap batch E, D52: the reference browser's computed values.
    let value = |css: &str| {
        let sheets = [sheet(&format!("div {{ color: rgb(0, 128, 0); {css} }}"))];
        let style = style_of("<div>x</div>", &sheets, "div");
        crate::serialize::computed_value(&style, "box-shadow").unwrap()
    };
    assert_eq!(
        value("box-shadow: 1px 2px 3px 4px red"),
        "rgb(255, 0, 0) 1px 2px 3px 4px"
    );
    assert_eq!(
        value("box-shadow: inset 0 0 5px blue, 1px 1px"),
        "rgb(0, 0, 255) 0px 0px 5px 0px inset, rgb(0, 128, 0) 1px 1px 0px 0px"
    );
    assert_eq!(
        value("box-shadow: 1px 2px red inset"),
        "rgb(255, 0, 0) 1px 2px 0px 0px inset"
    );
    assert_eq!(
        value("box-shadow: currentcolor 1px 2px"),
        "rgb(0, 128, 0) 1px 2px 0px 0px"
    );
    assert_eq!(value("box-shadow: none"), "none");
    // A calculated blur below zero is clamped to it.
    assert_eq!(
        value("box-shadow: 1px 1px calc(-1px)"),
        "rgb(0, 128, 0) 1px 1px 0px 0px"
    );
    for bad in [
        "1px 2px -3px red",
        "1px",
        "1px 2px 3px 4px 5px",
        "1px red 2px",
        "inset 1px 2px inset",
        "red 1px 2px blue",
        "1px 2px,",
    ] {
        assert_eq!(
            value(&format!("box-shadow: 4px 4px; box-shadow: {bad}")),
            "rgb(0, 128, 0) 4px 4px 0px 0px",
            "{bad}"
        );
    }
    let many = vec!["1px 1px"; MAX_SHADOWS + 1].join(", ");
    assert_eq!(value(&format!("box-shadow: {many}")), "none");
}

#[test]
fn flow_root_computes_as_the_reference_browser_writes_it() {
    // Gap batch E.
    for (written, computed) in [
        ("flow-root", "flow-root"),
        ("block flow-root", "flow-root"),
        ("inline flow-root", "inline-block"),
        ("flow-root list-item", "flow-root list-item"),
        ("flow-root; display: block", "block"),
        ("flow flow-root list-item", "block"),
    ] {
        let sheets = [sheet(&format!("div {{ display: {written} }}"))];
        let style = style_of("<div>x</div>", &sheets, "div");
        assert_eq!(
            crate::serialize::computed_value(&style, "display").as_deref(),
            Some(computed),
            "{written}"
        );
    }
    // The root's box is a formatting context root, not a flow root.
    let root = style_of("<p>x</p>", &[], "html");
    assert!(root.root && !root.flow_root);
    assert!(!style_of("<p>x</p>", &[], "p").root);
}

#[test]
fn a_change_of_the_users_scheme_is_a_change_of_media() {
    // D49: `color-scheme` reads it with no `@media` rule to.
    let document = Document::from_node(&html::parse_document("<p>x</p>").expect("parses"));
    let sheets = Stylesheets::new(vec![sheet(":root { color-scheme: light dark }")]);
    let light = Media::screen(800.0, 600.0);
    let mut dark = light;
    dark.preferences.color_scheme = crate::ColorScheme::Dark;
    let context = CascadeContext {
        media: light,
        ..CascadeContext::default()
    };
    let styles = sheets.cascade(&document, &context);
    assert!(!sheets.media_changed(&styles, &light));
    assert!(sheets.media_changed(&styles, &dark));
    // A page whose schemes the preference chooses none of is left be.
    let sheets = Stylesheets::new(vec![sheet(":root { color-scheme: dark }")]);
    let styles = sheets.cascade(&document, &context);
    assert!(!sheets.media_changed(&styles, &dark));
}

#[test]
fn dark_controls_and_links_take_the_reference_browsers_dark_colours() {
    let html = "<div style='color-scheme: dark'><input id=i><button id=b>b</button>\
                    <input id=dis disabled><button id=bd disabled>x</button><a href=x>a</a></div>\
                    <input id=li><button id=lb>b</button>";
    let (document, styles) = schemed(html, "", crate::ColorScheme::Light);
    let of = |id: &str| {
        let node = document
            .subtree(document.root())
            .find(|&n| document.attr(n, "id") == Some(id))
            .unwrap_or_else(|| panic!("#{id}"));
        let style = styles.get(node).expect("styled");
        ["color", "background-color", "border-top-color"]
            .map(|name| crate::serialize::computed_value(style, name).unwrap())
            .join("; ")
    };
    assert_eq!(
        of("i"),
        "rgb(255, 255, 255); rgb(59, 59, 59); rgb(133, 133, 133)"
    );
    assert_eq!(
        of("b"),
        "rgb(255, 255, 255); rgb(107, 107, 107); rgb(255, 255, 255)"
    );
    assert_eq!(
        of("dis"),
        "rgb(170, 170, 170); rgba(59, 59, 59, 0.3); rgba(118, 118, 118, 0.3)"
    );
    assert_eq!(
        of("bd"),
        "rgba(255, 255, 255, 0.3); rgba(19, 1, 1, 0.3); rgba(195, 195, 195, 0.3)"
    );
    // The light ones are what they were (M26.7).
    assert_eq!(
        of("li"),
        "rgb(0, 0, 0); rgb(255, 255, 255); rgb(118, 118, 118)"
    );
    assert_eq!(
        of("lb"),
        "rgb(0, 0, 0); rgb(240, 240, 240); rgb(118, 118, 118)"
    );
    let a = styles.get(first(&document, "a")).unwrap();
    assert_eq!(a.color, Color::rgb8(158, 158, 255));
}

#[test]
fn border_color_defaults_to_currentcolor() {
    let sheets = [sheet("p { color: red; border: 1px solid; }")];
    let s = style_of("<p>x</p>", &sheets, "p");
    let red = Color::CURRENT.resolve(Color::rgb8(255, 0, 0));
    assert_eq!(s.border_color, [red; 4]);
    // Per side: a side with its own color keeps it, the others follow `color`.
    let sheets = [sheet(
        "p { color: red; border: 1px solid; border-left-color: blue; }",
    )];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.border_color[LEFT], Color::rgb8(0, 0, 255));
    assert_eq!(s.border_color[TOP], red);
    let current = |s: &ComputedStyle| {
        (0..4)
            .map(|side| s.border_color_is_current(side))
            .collect::<Vec<_>>()
    };
    assert_eq!(current(&s), [true, true, true, false]);
    // The keyword itself (M33), in the shorthands and a longhand, a
    // colour set before it given up.
    for rule in [
        "border: 1px inset currentcolor",
        "border: 1px inset blue; border-color: currentColor",
        "border: 1px inset blue; border-color: currentcolor blue; \
             border-right-color: currentcolor; border-left-color: currentcolor",
        "border: 1px inset blue; border-top: 1px inset currentcolor; \
             border-right-color: currentcolor; border-bottom-color: currentcolor; \
             border-left-color: currentcolor",
    ] {
        let sheets = [sheet(&format!("p {{ color: red; {rule} }}"))];
        let s = style_of("<p>x</p>", &sheets, "p");
        assert_eq!(s.border_color, [red; 4], "{rule}");
        assert_eq!(current(&s), [true; 4], "{rule}");
        assert_eq!(s.border_style[TOP], BorderStyle::Inset, "{rule}");
    }
}

#[test]
fn borders_are_per_side_with_every_style_and_the_width_keywords() {
    let sheets = [sheet(
        "p { border-style: solid dashed double; border-color: red blue;
                 border-width: thin medium thick 7px; border-left: dotted green; }",
    )];
    let s = style_of("<p>x</p>", &sheets, "p");
    use BorderStyle::{Dashed, Dotted, Double, Solid};
    assert_eq!(s.border_style, [Solid, Dashed, Double, Dotted]);
    assert_eq!(
        s.border_color,
        [
            Color::rgb8(255, 0, 0),
            Color::rgb8(0, 0, 255),
            Color::rgb8(255, 0, 0),
            Color::rgb8(0, 128, 0),
        ]
    );
    assert_eq!(
        s.border_width,
        [1.0, 3.0, 5.0, 3.0],
        "border-left reset its width to medium"
    );
    // The ten styles parse; hidden paints nothing; a side shorthand
    // resets the parts it omits, and the longhands set one side.
    for (keyword, style) in [
        ("none", BorderStyle::None),
        ("hidden", BorderStyle::Hidden),
        ("groove", BorderStyle::Groove),
        ("ridge", BorderStyle::Ridge),
        ("inset", BorderStyle::Inset),
        ("outset", BorderStyle::Outset),
    ] {
        let sheets = [sheet(&format!("p {{ border-top-style: {keyword}; }}"))];
        assert_eq!(
            style_of("<p>x</p>", &sheets, "p").border_style[TOP],
            style,
            "{keyword}"
        );
    }
    let sheets = [sheet(
        "p { border: 4px solid red; border-top: dashed; border-right-width: 9px;
                 border-bottom-color: blue; }",
    )];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.border_width, [3.0, 9.0, 4.0, 4.0]);
    assert_eq!(s.border_style[TOP], Dashed);
    assert_eq!(
        s.border_color[TOP],
        Color::CURRENT,
        "border-top without a color: currentcolor"
    );
    assert_eq!(s.border_color[BOTTOM], Color::rgb8(0, 0, 255));
    assert_eq!(s.used_border_width(), [3.0, 9.0, 4.0, 4.0]);
    let sheets = [sheet("p { border: 4px solid; border-top-style: hidden; }")];
    assert_eq!(
        style_of("<p>x</p>", &sheets, "p").used_border_width(),
        [0.0, 4.0, 4.0, 4.0]
    );
    // The css-wide keywords reach the per-side longhands.
    let sheets = [sheet(
        "div { border-left: 2px dotted red; } p { border-left: inherit; }",
    )];
    let s = style_of("<div><p>x</p></div>", &sheets, "p");
    assert_eq!((s.border_width[LEFT], s.border_style[LEFT]), (2.0, Dotted));
    assert_eq!(s.border_color[LEFT], Color::rgb8(255, 0, 0));
}

#[test]
fn border_none_computes_to_no_visible_border_regardless_of_width() {
    // CSS2 §8.5.3: `border-style: none` means the border doesn't
    // paint even if a width was given — this engine still records
    // `border_width` faithfully; `border_style` is what callers must
    // check before treating that width as visible.
    let sheets = [sheet("p { border-width: 5px; }")];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.border_width, [5.0; 4]);
    assert_eq!(s.border_style, [BorderStyle::None; 4]);
    assert_eq!(s.used_border_width(), [0.0; 4]);
}

#[test]
fn unrecognized_properties_and_values_are_ignored_not_errors() {
    let sheets = [sheet(
        "p { filter: blur(5px); color: red; margin: banana; }",
    )];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.color, Color::rgb8(255, 0, 0)); // the recognized one still applied
    // The bad value didn't override — `<p>` keeps ua.css's margin,
    // not [0;4] (that would actually be a bug: a bad author value
    // clobbering a previously-cascaded one instead of just not
    // applying).
    assert_eq!(s.margin, px4([16.0, 0.0, 16.0, 0.0]));
}

#[test]
fn unparseable_selector_drops_its_rule_not_the_stylesheet() {
    // M4.10, exercised end to end: a bad selector's rule vanishes;
    // sibling rules in the same sheet still apply.
    let sheets = [sheet(":not() { color: red; } p { color: blue; }")];
    let s = style_of("<p>x</p>", &sheets, "p");
    assert_eq!(s.color, Color::rgb8(0, 0, 255));
}

#[test]
fn the_ua_sheet_colours_links_and_only_links() {
    // HTML's `:link` colour; an `a` without an `href` is no link.
    let html = "<p><a id=x href=y>link</a><a id=z>anchor</a><area id=w href=v></p>";
    assert_eq!(style_of(html, &[], "#x").color, Color::rgb8(0, 0, 0xEE));
    assert_eq!(
        style_of(html, &[], "#z").color,
        style_of(html, &[], "p").color
    );
    assert_eq!(style_of(html, &[], "#w").color, Color::rgb8(0, 0, 0xEE));
}

#[test]
fn the_ua_sheet_colours_marked_text_by_its_system_colours() {
    let html = "<p style='color: blue'><mark>x</mark></p>";
    let mark = style_of(html, &[], "mark");
    assert_eq!(mark.background_color, Color::rgb8(255, 255, 0));
    assert_eq!(mark.color, Color::rgb8(0, 0, 0));
}

// ---- M16: pseudo-element styles, `content` and `quotes` ---------------

#[test]
fn pseudo_element_styles_are_kept_beside_the_element() {
    let sheets = [sheet(
        "p { color: #00f } p::before { content: 'x'; color: #f00 }\
             p::first-line { color: #0f0 } p:first-letter { color: #ff0 }\
             p::marker { color: #0ff } p::selection { color: #0ff } p::-webkit-x { color: #0ff }",
    )];
    let html = "<p>text</p><div>no rule</div>";
    let of = |pseudo| pseudo_of(html, &sheets, "p", pseudo);
    assert_eq!(style_of(html, &sheets, "p").color, Color::rgb8(0, 0, 255));
    let before = of(PseudoElement::Before).expect("::before is styled");
    assert_eq!(before.color, Color::rgb8(255, 0, 0));
    assert_eq!(before.content, items(&[text("x")]));
    assert_eq!(of(PseudoElement::After), None, "no rule styles ::after");
    assert_eq!(
        of(PseudoElement::FirstLine).unwrap().color,
        Color::rgb8(0, 255, 0)
    );
    assert_eq!(
        of(PseudoElement::FirstLetter).unwrap().color,
        Color::rgb8(255, 255, 0)
    );
    // Matched and set aside.
    for pseudo in [
        PseudoElement::Marker,
        PseudoElement::Selection,
        PseudoElement::Placeholder,
        PseudoElement::WebkitPrefixed,
    ] {
        assert_eq!(of(pseudo), None);
    }
    let document = Document::from_node(&html::parse_document(html).unwrap());
    let styles = cascade_document(&document, &sheets, &CascadeContext::default());
    assert!(styles.pseudo_styles(first(&document, "div")).is_none());
    assert!(styles.pseudo_styles(first(&document, "p")).is_some());
}

#[test]
fn a_pseudo_element_inherits_from_its_element_and_cascades_on_its_own() {
    let sheets = [sheet(
        "p { color: #00f; font-size: 20px; padding: 3px }\
             p::after { content: '!'; padding-left: 1em }\
             ::after { margin-left: 7px; padding-left: 2px }\
             .a::after { margin-left: 9px }",
    )];
    let html = "<p class=a style='padding-right: 5px; color: #f00'>x</p>";
    let after = pseudo_of(html, &sheets, "p", PseudoElement::After).unwrap();
    // Inherited from the element, the inline style's colour with it.
    assert_eq!(after.color, Color::rgb8(255, 0, 0));
    assert_eq!(after.font_size_px, 20.0);
    // Its own declarations, `em` against the inherited font size,
    // more specific beating less: (0,0,2) over (0,0,1).
    assert_eq!(after.padding[LEFT], LengthPercentage::Px(20.0));
    assert_eq!(after.margin[LEFT], LengthPercentageAuto::Px(9.0));
    // Not inherited, and the inline style is the element's alone.
    assert_eq!(after.padding[TOP], LengthPercentage::Px(0.0));
    assert_eq!(after.padding[RIGHT], LengthPercentage::Px(0.0));
}

#[test]
fn a_selector_list_styles_a_pseudo_element_with_its_most_specific_branch() {
    // (1,0,1) from `#x::before`, not the first branch's (0,0,2):
    // more specific than `.y::before`'s (0,1,1).
    let sheets = [sheet(
        "p::before, #x::before { content: ''; color: #f00 } .y::before { color: #0f0 }",
    )];
    let before = pseudo_of("<p id=x class=y>x</p>", &sheets, "p", PseudoElement::Before);
    assert_eq!(before.unwrap().color, Color::rgb8(255, 0, 0));
}

#[test]
fn a_selector_list_styles_each_target_with_its_own_specificity() {
    // `#x::before` is the more specific in its list for ::before, `p`
    // the one for the element; each competes on its own.
    let sheets = [sheet(
        "p, #x::before { color: #f00 } p#x { color: #00f }\
             p::before { content: ''; color: #0f0 }",
    )];
    let html = "<p id=x>x</p>";
    assert_eq!(style_of(html, &sheets, "p").color, Color::rgb8(0, 0, 255));
    let before = pseudo_of(html, &sheets, "p", PseudoElement::Before).unwrap();
    assert_eq!(before.color, Color::rgb8(255, 0, 0));
}

#[test]
fn content_applies_to_before_and_after_only() {
    // `normal` computes to `none` on ::before and ::after.
    let sheets = [sheet(
        "p { content: 'element' } p::before { color: #f00 } p::after { content: normal }\
             p::first-line { content: 'x' }",
    )];
    let html = "<p>x</p>";
    let of = |pseudo| pseudo_of(html, &sheets, "p", pseudo).unwrap().content;
    // A `::before` nothing gives `content` is not kept, and is
    // computed on demand (2026-12-06).
    assert!(pseudo_of(html, &sheets, "p", PseudoElement::Before).is_none());
    let before = pseudo_demanded(html, &sheets, "p", PseudoElement::Before).unwrap();
    assert_eq!(
        (before.content, before.color),
        (Content::None, Color::rgb8(255, 0, 0))
    );
    assert_eq!(of(PseudoElement::After), Content::None);
    assert_eq!(of(PseudoElement::FirstLine), Content::Normal);
    assert_eq!(style_of(html, &sheets, "p").content, Content::Normal);
    // An image alone is an element's (M23.3).
    let sheets = [sheet(
        "p { content: url(a.png) / 'alt' } q { content: url(a.png) 'x' }",
    )];
    assert!(matches!(
        &style_of("<p>x</p>", &sheets, "p").content,
        Content::Items(items) if matches!(**items, [ContentItem::Image(_)])
    ));
    assert_eq!(style_of("<q>x</q>", &sheets, "q").content, Content::Normal);
    // So `inherit` takes the element's `normal`, and `initial` is
    // `normal`: both `none` here.
    assert_eq!(content("<p>x</p>", "inherit"), Content::None);
    assert_eq!(content("<p>x</p>", "initial"), Content::None);
    assert_eq!(content("<p>x</p>", "unset"), Content::None);
    assert_eq!(content("<p>x</p>", "none"), Content::None);
    assert_eq!(content("<p>x</p>", "NORMAL"), Content::None);
}

#[test]
fn content_takes_strings_attributes_urls_and_quotes() {
    let p = "<p title=T data-x='a b'>x</p>";
    let image = |url: &str| {
        ContentItem::Image(crate::computed::Image::Url {
            url: Arc::from(url),
            resolution: 1.0,
        })
    };
    assert_eq!(
        content(
            p,
            "'a' attr(title) url(x.png) url('y') OPEN-QUOTE close-quote no-open-quote no-close-quote"
        ),
        items(&[
            text("a"),
            text("T"),
            image("x.png"),
            image("y"),
            ContentItem::OpenQuote,
            ContentItem::CloseQuote,
            ContentItem::NoOpenQuote,
            ContentItem::NoCloseQuote,
        ])
    );
    // `attr()`'s name in ASCII lowercase; a missing one is empty.
    assert_eq!(
        content(p, "attr( DATA-X ) attr(nope)"),
        items(&[text("a b"), text("")])
    );
    // `attr()` substitutes (M21.5): a fallback when there is no
    // attribute; a value no `content` takes is invalid at computed-value
    // time, `content` its initial `normal`, which is `none` here.
    assert_eq!(
        content(p, "attr(x, 'fallback') attr(title, 'no')"),
        items(&[text("fallback"), text("T")])
    );
    for invalid in [
        "attr(x string)",
        "attr(title number)",
        "attr(x type(<string>))",
    ] {
        assert_eq!(content(p, invalid), Content::None, "{invalid}");
    }
    // The counter functions (M21.4), kept for the box tree to write:
    // a predefined style's name lowercased, any other kept as written.
    let counter = |name: &str, style: &str| ContentItem::Counter {
        name: Arc::from(name),
        style: Arc::from(style),
    };
    assert_eq!(
        content(
            p,
            "counter(Item) counter(x, UPPER-ROMAN) counter(x, My-Style) counter(x, none)"
        ),
        items(&[
            counter("Item", "decimal"),
            counter("x", "upper-roman"),
            counter("x", "My-Style"),
            counter("x", "none"),
        ])
    );
    assert_eq!(
        content(p, "counters( x , '.' ) counters(x, '-', lower-alpha)"),
        items(&[
            ContentItem::Counters {
                name: Arc::from("x"),
                separator: ".".into(),
                style: Arc::from("decimal"),
            },
            ContentItem::Counters {
                name: Arc::from("x"),
                separator: "-".into(),
                style: Arc::from("lower-alpha"),
            },
        ])
    );
    assert_eq!(content(p, "'a' / counter(x)"), items(&[text("a")]));
    // An image is kept (M23.3); an image-set() with no option this
    // engine shows is left out: a box with nothing in it.
    assert_eq!(content(p, "url(x.png)"), items(&[image("x.png")]));
    assert_eq!(
        content(p, "image-set('x.avif' type('image/avif'))"),
        items(&[])
    );
    assert_eq!(content(p, "url(x.png) / 'alt'"), items(&[image("x.png")]));
    // Alternative text is accepted and set aside.
    assert_eq!(content(p, "'a' / 'alt' attr(title)"), items(&[text("a")]));
    // Anything else drops the declaration: the earlier one stands.
    for bad in [
        "counter()",
        "counter(none)",
        "counter(inherit)",
        "counter('x')",
        "counter(x, 'y')",
        "counter(x,)",
        "counter(x, decimal, decimal)",
        "counter(x, symbols('*'))",
        "counters(x)",
        "counters(x, y)",
        "counters(x, '.', '-')",
        "counters(x, '.', a b)",
        "normal 'a'",
        "none none",
        "attr()",
        "attr('x')",
        "'a' /",
        "/ 'a'",
        "'a' / open-quote",
        "'a' / url(x)",
        "'a' / 'b' / 'c'",
        "'a' b",
        "1",
        "url(x y)",
        "url('x' 'y')",
        // A string a newline ends: a bad string.
        "'bad\n",
    ] {
        assert_eq!(content(p, bad), items(&[text("before")]), "{bad}");
    }
}

#[test]
fn quotes_parse_inherit_and_give_their_marks() {
    let sheets = [sheet(
        "div { quotes: '«' '»' '‹' '›' } .none { quotes: NONE } .auto { quotes: auto }\
             .odd { quotes: 'a' } .ident { quotes: a b } .mixed { quotes: 'a' b }\
             .unset { quotes: unset }",
    )];
    let html = "<div><p>x</p><p class=none>x</p><p class=auto>x</p>\
                    <p class=odd>x</p><p class=ident>x</p><p class=mixed>x</p>\
                    <p class=unset>x</p></div>";
    let pairs = Quotes::Pairs(Arc::from(vec![
        ("«".to_owned(), "»".to_owned()),
        ("‹".to_owned(), "›".to_owned()),
    ]));
    assert_eq!(style_of(html, &sheets, "p").quotes, pairs, "inherited");
    assert_eq!(style_of(html, &sheets, ".none").quotes, Quotes::None);
    assert_eq!(style_of(html, &sheets, ".auto").quotes, Quotes::Auto);
    assert_eq!(style_of(html, &sheets, ".unset").quotes, pairs, "inherited");
    for bad in [".odd", ".ident", ".mixed"] {
        assert_eq!(style_of(html, &sheets, bad).quotes, pairs, "{bad}");
    }
    assert_eq!(pairs.marks(0), Some(("«", "»")));
    assert_eq!(pairs.marks(1), Some(("‹", "›")));
    assert_eq!(
        pairs.marks(5),
        Some(("‹", "›")),
        "past the last pair, the last"
    );
    assert_eq!(Quotes::Auto.marks(0), Some(("\u{201C}", "\u{201D}")));
    assert_eq!(Quotes::Auto.marks(3), Some(("\u{2018}", "\u{2019}")));
    assert_eq!(Quotes::None.marks(0), None);
    assert_eq!(ComputedStyle::default().quotes, Quotes::Auto);
}

#[test]
fn the_ua_sheet_quotes_q() {
    let html = "<p><q>x</q></p>";
    let of = |pseudo| pseudo_of(html, &[], "q", pseudo).unwrap().content;
    assert_eq!(of(PseudoElement::Before), items(&[ContentItem::OpenQuote]));
    assert_eq!(of(PseudoElement::After), items(&[ContentItem::CloseQuote]));
    assert_eq!(pseudo_of(html, &[], "p", PseudoElement::Before), None);
}

#[test]
fn a_rule_for_a_pseudo_element_does_not_style_its_originating_element() {
    // M16: `p::before` represents the pseudo-element, not `p`; and
    // since it parses, the other selectors in its list apply where
    // they used to be dropped with it.
    let sheets = [sheet(
        "p { color: blue; } p::before, p:after { color: red; } \
             .a, p::first-line, b::-webkit-scrollbar { color: green; }",
    )];
    let html = "<p>x</p><b class=a>y</b>";
    assert_eq!(style_of(html, &sheets, "p").color, Color::rgb8(0, 0, 255));
    assert_eq!(style_of(html, &sheets, "b").color, Color::rgb8(0, 128, 0));
}

#[test]
fn display_none_is_recorded_but_children_still_get_styles() {
    let sheets = [sheet("div { display: none; } span { color: red; }")];
    let document = Document::from_node(&html::parse_document("<div><span>x</span></div>").unwrap());
    let styles = cascade_document(&document, &sheets, &CascadeContext::default());
    let style = |tag: &str| styles.get(first(&document, tag)).expect("styled");
    assert_eq!(style("div").display, Display::None);
    // Styling doesn't itself decide what's painted — that's paint's
    // job, walking `display` — so a display:none subtree's children
    // still have well-defined styles.
    assert_eq!(style("span").color, Color::rgb8(255, 0, 0));
}

#[test]
fn a_first_letter_takes_only_the_properties_that_apply_to_it() {
    // Its fonts, colour, background, spacing, margins, padding,
    // borders and `float` apply; `width`, `display`, `position`,
    // `content`, `white-space` and a table's borders do not, so the
    // inherited ones stay the element's and the others initial.
    let sheets = [sheet(
        "p { white-space: pre-wrap; border-spacing: 1px; }
             p::first-letter { color: #f00; background-color: #0f0; font-size: 30px;
                 font-family: serif; text-transform: uppercase; letter-spacing: 2px;
                 word-spacing: 3px; vertical-align: top; margin: 2px; padding-left: 3px;
                 border: 1px solid #00f; float: left; width: 100px; display: inline-block;
                 position: absolute; content: 'x'; white-space: normal; overflow: hidden;
                 border-collapse: collapse; border-spacing: 9px; }",
    )];
    let document = Document::from_node(&html::parse_document("<p>x</p>").unwrap());
    let styles = cascade_document(&document, &sheets, &CascadeContext::default());
    let s = styles
        .pseudo(first(&document, "p"), PseudoElement::FirstLetter)
        .expect("styled");
    assert_eq!(s.color, Color::rgb8(255, 0, 0));
    assert_eq!(s.background_color, Color::rgb8(0, 255, 0));
    assert_eq!((s.font_size_px, &*s.font().family), (30.0, "serif"));
    assert_eq!(s.text_transform, TextTransform::Uppercase);
    assert_eq!((s.letter_spacing, s.word_spacing), (2.0, 3.0));
    assert_eq!(s.vertical_align, VerticalAlign::Top);
    assert_eq!(s.margin[TOP], LengthPercentageAuto::Px(2.0));
    assert_eq!(s.padding[LEFT], LengthPercentage::Px(3.0));
    assert_eq!(s.border_style, [BorderStyle::Solid; 4]);
    assert_eq!(s.float, Float::Left);
    // A float's `display` is blockified from the initial `inline`.
    assert_eq!(s.display, Display::Block);
    assert_eq!(s.width, Size::Auto);
    assert_eq!(s.position, Position::Static);
    assert_eq!(s.content, Content::Normal);
    assert_eq!(s.white_space, WhiteSpace::PRE_WRAP);
    assert_eq!(s.overflow(), Overflow::Visible);
    assert_eq!(s.border_collapse, BorderCollapse::Separate);
    assert_eq!(
        (s.border_spacing.horizontal, s.border_spacing.vertical),
        (1.0, 1.0)
    );
}

#[test]
fn the_rules_that_matched_are_given_in_cascade_order_with_what_they_lost() {
    let sheets = Stylesheets::new(vec![
        sheet(
            "p { color: red; margin: 1px }                  @media screen { @layer base { p.x { color: green } } }                  #i, .never { color: blue !important; padding-top: 2px }                  div { color: gray } p::first-line { color: pink }",
        ),
        sheet("p { margin-top: 3px }"),
    ]);
    let document = Document::from_node(
        &html::parse_document("<p id=i class=x style='padding-top: 9px; color: black'>x</p>")
            .unwrap(),
    );
    let context = CascadeContext::default();
    let styles = sheets.cascade(&document, &context);
    let p = first(&document, "p");
    let rules = sheets
        .recascader(&document, &styles, &context)
        .matched_rules(p);
    let names: Vec<(RuleOrigin, &str)> = rules
        .iter()
        .map(|rule| (rule.origin, rule.selector.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            (RuleOrigin::Inline, ""),
            (RuleOrigin::Author(0), "#i, .never"),
            (RuleOrigin::Author(1), "p"),
            (RuleOrigin::Author(0), "p"),
            (RuleOrigin::Author(0), "p.x"),
            // The UA sheet's isolates (HTML section 15.3.5).
            (
                RuleOrigin::UserAgent,
                "address, blockquote, center, div, figure, figcaption, footer, form, \
                     header, hr, legend, listing, main, p, plaintext, pre, summary, xmp, \
                     article, aside, h1, h2, h3, h4, h5, h6, hgroup, nav, section, search, \
                     table, caption, colgroup, col, thead, tbody, tfoot, tr, td, th, dir, dd, \
                     dl, dt, menu, ol, ul, li, bdi, output, [dir=ltr i], [dir=rtl i], \
                     [dir=auto i]"
            ),
            (RuleOrigin::UserAgent, "p"),
        ],
        "{rules:#?}"
    );
    let decl = |rule: usize, name: &str| {
        rules[rule]
            .declarations
            .iter()
            .find(|d| d.name == name)
            .unwrap_or_else(|| panic!("{name} in {:?}", rules[rule]))
            .clone()
    };
    // The important color wins over the inline one; the inline
    // padding-top over the rule's, which is not important.
    assert!(decl(0, "color").overridden);
    assert!(!decl(1, "color").overridden && decl(1, "color").important);
    assert!(!decl(0, "padding-top").overridden);
    assert!(decl(1, "padding-top").overridden);
    assert_eq!(rules[1].specificity, (1, 0, 0));
    // The later sheet's margin-top leaves the shorthand the rest.
    assert!(!decl(2, "margin-top").overridden);
    assert!(!decl(3, "margin").overridden);
    assert_eq!(decl(3, "margin").value, "1px");
    // A layered rule loses to the unlayered ones, and says where it is.
    assert!(decl(4, "color").overridden);
    assert_eq!(rules[4].conditions, ["@media screen", "@layer base"]);
    // An image's width attribute is a hint.
    let document = Document::from_node(&html::parse_document("<img width=7>").unwrap());
    let styles = sheets.cascade(&document, &context);
    let img = first(&document, "img");
    let rules = sheets
        .recascader(&document, &styles, &context)
        .matched_rules(img);
    let hints = rules
        .iter()
        .find(|rule| rule.origin == RuleOrigin::Hints)
        .expect("hints");
    assert_eq!(hints.declarations[0].name, "width");
    assert_eq!(hints.declarations[0].value, "7px");
}

#[test]
fn a_recascade_gives_a_pseudo_elements_style_from_another_parent() {
    let sheets = Stylesheets::new(vec![sheet(
        "p { font-size: 16px; color: #00f; } p::first-letter { font-size: 2em; }",
    )]);
    let document = Document::from_node(&html::parse_document("<p>x</p><div>y</div>").unwrap());
    let context = CascadeContext::default();
    let styles = sheets.cascade(&document, &context);
    let p = first(&document, "p");
    let cascaded = styles.pseudo(p, PseudoElement::FirstLetter).unwrap();
    assert_eq!(
        (cascaded.font_size_px, cascaded.color),
        (32.0, Color::rgb8(0, 0, 255))
    );
    let recascade = sheets.recascader(&document, &styles, &context);
    let parent = ComputedStyle {
        font_size_px: 10.0,
        color: Color::rgb8(1, 2, 3),
        ..ComputedStyle::default()
    };
    // `em` and the inherited colour are the given parent's.
    let s = recascade
        .pseudo_element(p, PseudoElement::FirstLetter, &parent)
        .unwrap();
    assert_eq!((s.font_size_px, s.color), (20.0, Color::rgb8(1, 2, 3)));
    // Nothing styles the div's, nor the p's `::first-line`, and the
    // p is no list item to have a marker.
    let div = first(&document, "div");
    assert!(
        recascade
            .pseudo_element(div, PseudoElement::FirstLetter, &parent)
            .is_none()
    );
    assert!(
        recascade
            .pseudo_element(p, PseudoElement::FirstLine, &parent)
            .is_none()
    );
    assert!(
        recascade
            .pseudo_element(p, PseudoElement::Marker, &parent)
            .is_none()
    );
    // With the element's own style as parent, it is the one the
    // cascade kept, or none.
    assert_eq!(
        recascade.pseudo_element(p, PseudoElement::FirstLetter, styles.get(p).unwrap()),
        Some(cascaded.clone())
    );
    assert!(
        recascade
            .pseudo_element(div, PseudoElement::FirstLetter, styles.get(div).unwrap())
            .is_none()
    );
}

#[test]
fn a_recascade_resolves_rem_as_the_cascade_does() {
    // The root's `rem` is the initial font size, every other
    // element's the root's.
    let sheets = Stylesheets::new(vec![sheet(
        "html { font-size: 20px; } ::first-letter { font-size: 2rem; }",
    )]);
    let document = Document::from_node(&html::parse_document("<p>x</p>").unwrap());
    let context = CascadeContext::default();
    let styles = sheets.cascade(&document, &context);
    let recascade = sheets.recascader(&document, &styles, &context);
    let size = |tag: &str| {
        let element = first(&document, tag);
        // The element's style but for a colour, so that the rules are
        // matched again rather than the cascade's style taken.
        let parent = ComputedStyle {
            color: Color::rgb8(1, 2, 3),
            ..styles.get(element).expect("styled").clone()
        };
        let cascaded = styles.pseudo(element, PseudoElement::FirstLetter).unwrap();
        let recascaded = recascade
            .pseudo_element(element, PseudoElement::FirstLetter, &parent)
            .unwrap();
        (cascaded.font_size_px, recascaded.font_size_px)
    };
    assert_eq!(size("html"), (32.0, 32.0));
    assert_eq!(size("p"), (40.0, 40.0));
}

#[test]
fn a_first_line_takes_only_the_properties_that_apply_to_it() {
    // Its fonts, colour, background, spacing and `vertical-align`
    // apply; margins, padding, borders, `float`, `display` and
    // `white-space` do not.
    let sheets = [sheet(
        "p::first-line { color: #f00; background-color: #0f0; font-size: 30px;
                 font-family: serif; text-transform: uppercase; letter-spacing: 2px;
                 word-spacing: 3px; vertical-align: top; margin: 2px; padding-left: 3px;
                 border: 1px solid #00f; float: left; display: block; white-space: pre; }",
    )];
    let document = Document::from_node(&html::parse_document("<p>x</p>").unwrap());
    let styles = cascade_document(&document, &sheets, &CascadeContext::default());
    let s = styles
        .pseudo(first(&document, "p"), PseudoElement::FirstLine)
        .expect("styled");
    assert_eq!(s.color, Color::rgb8(255, 0, 0));
    assert_eq!(s.background_color, Color::rgb8(0, 255, 0));
    assert_eq!((s.font_size_px, &*s.font().family), (30.0, "serif"));
    assert_eq!(s.text_transform, TextTransform::Uppercase);
    assert_eq!((s.letter_spacing, s.word_spacing), (2.0, 3.0));
    assert_eq!(s.vertical_align, VerticalAlign::Top);
    let initial = ComputedStyle::default();
    assert_eq!(
        (&s.margin, &s.padding, &s.border_style),
        (&initial.margin, &initial.padding, &initial.border_style)
    );
    assert_eq!(
        (s.float, s.display, s.white_space),
        (Float::None, Display::Inline, WhiteSpace::NORMAL)
    );
}

#[test]
fn a_recascade_gives_an_elements_style_from_another_parent() {
    // The span's own rules, over the given parent: its `em` and what
    // it inherits are the parent's, what it sets its own.
    let sheets = Stylesheets::new(vec![sheet(
        "p { color: #00f } span { font-size: 2em; } .own { color: #0f0 }",
    )]);
    let document = Document::from_node(
        &html::parse_document(
            "<p><span>a</span><span class=own style='padding-left: 3px'>b</span></p>",
        )
        .unwrap(),
    );
    let context = CascadeContext::default();
    let styles = sheets.cascade(&document, &context);
    let recascade = sheets.recascader(&document, &styles, &context);
    let parent = ComputedStyle {
        font_size_px: 10.0,
        color: Color::rgb8(1, 2, 3),
        ..ComputedStyle::default()
    };
    let spans: Vec<NodeId> = document
        .subtree(document.root())
        .filter(|&id| document.tag(id) == Some("span"))
        .collect();
    let s = recascade.element(spans[0], &parent);
    assert_eq!((s.font_size_px, s.color), (20.0, Color::rgb8(1, 2, 3)));
    // A class rule and the `style` attribute are its rules too.
    let s = recascade.element(spans[1], &parent);
    assert_eq!(s.color, Color::rgb8(0, 255, 0));
    assert_eq!(s.padding[LEFT], LengthPercentage::Px(3.0));
    // The cascade's own, from the p's style, is the same as asked
    // for with that parent.
    let p = first(&document, "p");
    assert_eq!(
        recascade.element(spans[0], styles.get(p).unwrap()),
        *styles.get(spans[0]).unwrap()
    );
}

#[test]
fn the_root_elements_display_is_blockified() {
    let document = Document::from_node(&html::parse_document("<div><span>x</span></div>").unwrap());
    // The root's, and another element's, which is what it says.
    for (value, root, other) in [
        ("inline", Display::Block, Display::Inline),
        ("inline-block", Display::Block, Display::InlineBlock),
        ("table-cell", Display::Block, Display::TableCell),
        ("inline-table", Display::Table, Display::InlineTable),
        ("none", Display::None, Display::None),
    ] {
        let sheets = [sheet(&format!("html, span {{ display: {value}; }}"))];
        let styles = cascade_document(&document, &sheets, &CascadeContext::default());
        let style = |tag: &str| styles.get(first(&document, tag)).expect("styled");
        assert_eq!(
            (style("html").display, style("span").display),
            (root, other),
            "{value}"
        );
    }
}

#[test]
fn a_legend_is_blockified_and_a_fieldset_takes_the_ua_sheets_box() {
    let document = Document::from_node(
        &html::parse_document(
            "<fieldset><legend>x</legend></fieldset><div><legend>y</legend></div>",
        )
        .unwrap(),
    );
    let sheets = [sheet(
        "legend { display: inline-flex } div legend { display: inline }",
    )];
    let styles = cascade_document(&document, &sheets, &CascadeContext::default());
    let legends: Vec<Display> = document
        .subtree(document.root())
        .filter(|&n| document.tag(n) == Some("legend"))
        .map(|n| styles.get(n).expect("styled").display)
        .collect();
    assert_eq!(legends, [Display::Flex, Display::Block]);
    let fieldset = styles.get(first(&document, "fieldset")).expect("styled");
    assert!(fieldset.fieldset && !styles.get(first(&document, "div")).unwrap().fieldset);
    // HTML section 15.3.13's box, at 16px.
    assert_eq!(fieldset.margin[LEFT], LengthPercentageAuto::Px(2.0));
    assert_eq!(fieldset.margin[TOP], LengthPercentageAuto::Px(0.0));
    assert_eq!(fieldset.padding[TOP], LengthPercentage::Px(0.35 * 16.0));
    assert_eq!(fieldset.padding[BOTTOM], LengthPercentage::Px(10.0));
    assert_eq!(fieldset.padding[RIGHT], LengthPercentage::Px(12.0));
    assert_eq!(fieldset.border_width, [2.0; 4]);
    assert_eq!(fieldset.border_style, [BorderStyle::Groove; 4]);
    assert_eq!(fieldset.min_width, Size::MinContent);
    let legend = styles.get(first(&document, "legend")).expect("styled");
    assert_eq!(legend.padding[LEFT], LengthPercentage::Px(2.0));
}

#[test]
fn the_flow_relative_box_properties_set_their_physical_sides() {
    let document = Document::from_node(
        &html::parse_document("<p>x</p><p dir=rtl>y</p><div><span>z</span></div>").unwrap(),
    );
    let sheets = [sheet(
        "p { margin-inline: 1px 2px; margin-block-end: 3px; padding-block: 4px;
                 padding-inline-start: 5px; min-inline-size: 6px; max-block-size: 7px;
                 inline-size: 8px; block-size: 9px }
             div { margin-inline: 10px; padding-inline: 1px 2px 3px }
             span { display: block; margin-inline-start: inherit; min-block-size: min-content }",
    )];
    let styles = cascade_document(&document, &sheets, &CascadeContext::default());
    let px = LengthPercentageAuto::Px;
    let ps: Vec<NodeId> = document
        .subtree(document.root())
        .filter(|&n| document.tag(n) == Some("p"))
        .collect();
    for (p, [start, end]) in ps.into_iter().zip([[LEFT, RIGHT], [RIGHT, LEFT]]) {
        let s = styles.get(p).expect("styled");
        assert_eq!((&s.margin[start], &s.margin[end]), (&px(1.0), &px(2.0)));
        assert_eq!(s.margin[BOTTOM], px(3.0));
        assert_eq!(s.padding[TOP], LengthPercentage::Px(4.0));
        assert_eq!(s.padding[BOTTOM], LengthPercentage::Px(4.0));
        assert_eq!(s.padding[start], LengthPercentage::Px(5.0));
        assert_eq!(s.min_width, Size::Px(6.0));
        assert_eq!(s.width, Size::Px(8.0));
        assert_eq!(s.height, Size::Px(9.0));
        assert_eq!(
            crate::serialize::computed_value(s, "max-block-size").as_deref(),
            Some("7px")
        );
        assert_eq!(
            crate::serialize::computed_value(s, "margin-inline-end").as_deref(),
            Some("2px")
        );
    }
    let div = styles.get(first(&document, "div")).expect("styled");
    assert_eq!(
        (&div.margin[LEFT], &div.margin[RIGHT]),
        (&px(10.0), &px(10.0))
    );
    // Three values are not a two-sided shorthand's.
    assert_eq!(div.padding[LEFT], LengthPercentage::Px(0.0));
    let span = styles.get(first(&document, "span")).expect("styled");
    assert_eq!(span.margin[LEFT], px(10.0));
    assert_eq!(span.min_height, Size::MinContent);
    assert!(supports("padding-block", &css::tokenize("1px 2px")));
    assert!(!supports("margin-inline-start", &css::tokenize("1px 2px")));
}

#[test]
fn direction_is_a_property_the_flow_relative_ones_follow() {
    // D74: `direction` set by a rule, whatever its order with the
    // flow-relative declarations, maps them; a later physical
    // declaration wins over an earlier flow-relative one and the
    // other way round; `dir` sets it through the user agent's sheet,
    // which a rule overrides.
    let document = Document::from_node(
        &html::parse_document(
            "<p id=a>x</p><p id=b dir=rtl>y</p><div id=c dir=rtl><p id=d>z</p></div>",
        )
        .unwrap(),
    );
    let sheets = [sheet(
        "#a { inset-inline-start: 1px; border-inline-end: 2px solid; direction: rtl;
                  border-start-end-radius: 3px; margin-left: 4px; margin-inline-start: 5px }
             #b { direction: ltr; padding-inline: 1px 2px; padding-left: 3px }
             #d { float: inline-start; clear: inline-end; text-align: end }",
    )];
    let styles = cascade_document(&document, &sheets, &CascadeContext::default());
    let style = |id: &str| styles.get(by_id(&document, id)).expect("styled");
    let a = style("a");
    assert_eq!(a.direction, Direction::Rtl);
    assert_eq!(a.inset[RIGHT], LengthPercentageAuto::Px(1.0));
    assert_eq!(a.border_width[LEFT], 2.0);
    assert_eq!(a.border_style[LEFT], BorderStyle::Solid);
    assert_eq!(a.margin[RIGHT], LengthPercentageAuto::Px(5.0));
    assert_eq!(a.margin[LEFT], LengthPercentageAuto::Px(4.0));
    let value = |s: &ComputedStyle, name: &str| crate::serialize::computed_value(s, name);
    assert_eq!(value(a, "border-top-left-radius").as_deref(), Some("3px"));
    assert_eq!(
        value(a, "border-inline-end").as_deref(),
        Some("2px solid rgb(0, 0, 0)")
    );
    let b = style("b");
    assert_eq!(b.direction, Direction::Ltr, "a rule over `dir`");
    assert_eq!(b.padding[LEFT], LengthPercentage::Px(3.0));
    assert_eq!(b.padding[RIGHT], LengthPercentage::Px(2.0));
    assert_eq!(value(b, "padding-inline").as_deref(), Some("3px 2px"));
    // The flow-relative values by the parent's direction, kept as
    // written.
    let d = style("d");
    assert_eq!(d.direction, Direction::Rtl);
    assert_eq!((d.float, d.clear), (Float::Right, Clear::Left));
    assert_eq!(value(d, "float").as_deref(), Some("inline-start"));
    assert_eq!(value(d, "clear").as_deref(), Some("inline-end"));
    assert_eq!(value(d, "text-align").as_deref(), Some("end"));
    assert!(supports("resize", &css::tokenize("block")));
    assert!(supports("direction", &css::tokenize("rtl")));
    assert!(!supports("direction", &css::tokenize("auto")));
}

/// The first element whose `id` is `id`.
fn by_id(document: &Document, id: &str) -> NodeId {
    document
        .subtree(document.root())
        .find(|&n| document.attr(n, "id") == Some(id))
        .unwrap_or_else(|| panic!("#{id}"))
}

#[test]
fn container_queries_read_the_sizes_laid_out_and_the_styles() {
    // D72: a size query of a container not laid out is unknown; with
    // its size, it holds or not; a restyle with new sizes changes the
    // subtree; style queries read the container's custom properties;
    // the container units its content box, the viewport's without one.
    let mut document = Document::from_node(
        &html::parse_document(
            "<div id=c style='--theme: dark'><div><p id=p>x</p><span id=s>y</span></div></div>\
                 <i id=i>z</i>",
        )
        .unwrap(),
    );
    let sheets = Stylesheets::new(vec![sheet(
        "#c { container: card / inline-size }
             @container card (width > 100px) { #p { color: #f00 } }
             @container (height > 1px) { #p { color: #0f0 } }
             @container style(--theme: dark) { #s { color: #00f } }
             #s { width: 50cqw } #i { width: 10cqi }",
    )]);
    let context = CascadeContext {
        viewport_width: 800.0,
        viewport_height: 600.0,
        ..CascadeContext::default()
    };
    let mut styles = sheets.cascade(&document, &context);
    let (c, p, s, i) = (
        by_id(&document, "c"),
        by_id(&document, "p"),
        by_id(&document, "s"),
        by_id(&document, "i"),
    );
    let black = Color::BLACK;
    assert_eq!(styles.get(p).unwrap().color, black, "unknown, not laid out");
    assert_eq!(styles.get(s).unwrap().color, Color::rgb8(0, 0, 255));
    assert_eq!(styles.get(s).unwrap().width, Size::Px(400.0));
    assert_eq!(styles.get(i).unwrap().width, Size::Px(80.0));
    assert_eq!(styles.queried_containers().collect::<Vec<_>>(), [c]);
    let mut sizes = crate::container::ContainerSizes::new();
    sizes.insert(c, 200.0, 50.0);
    let restyle = sheets
        .restyle_containers(&document, &context, &mut styles, &sizes)
        .expect("its size changed");
    assert!(restyle.changed.contains(&p));
    assert_eq!(styles.get(p).unwrap().color, Color::rgb8(255, 0, 0));
    assert_eq!(styles.get(s).unwrap().width, Size::Px(100.0));
    // Asked again with the same sizes: nothing changed.
    assert!(
        sheets
            .restyle_containers(&document, &context, &mut styles, &sizes)
            .is_none()
    );
    // A restyle keeps the sizes it was given.
    document.set_attribute(s, "class", "x").unwrap();
    let changes = document.take_changes();
    sheets.restyle(&document, &context, &mut styles, &changes);
    assert_eq!(styles.get(p).unwrap().color, Color::rgb8(255, 0, 0));
    // A container's type changed, nothing it gives its children by
    // inheritance: its whole subtree's queries again, the paragraph's
    // under the wrapper among them.
    document
        .set_attribute(c, "style", "--theme: dark; container-type: normal")
        .unwrap();
    let changes = document.take_changes();
    sheets.restyle(&document, &context, &mut styles, &changes);
    assert_eq!(styles.get(p).unwrap().color, black);
    assert_eq!(styles.get(s).unwrap().width, Size::Px(400.0));
    // Its custom property changed: the style queries again.
    document
        .set_attribute(c, "style", "--theme: light")
        .unwrap();
    let changes = document.take_changes();
    sheets.restyle(&document, &context, &mut styles, &changes);
    assert_eq!(styles.get(s).unwrap().color, black);
}

#[test]
fn the_container_properties_parse_and_serialize() {
    let value = |css: &str, name: &str| {
        let document = Document::from_node(&html::parse_document("<p>x</p>").unwrap());
        let styles = cascade_document(&document, &[sheet(css)], &CascadeContext::default());
        crate::serialize::computed_value(styles.get(first(&document, "p")).unwrap(), name).unwrap()
    };
    assert_eq!(
        value("p { container: a b / size }", "container"),
        "a b / size"
    );
    assert_eq!(value("p { container: a / normal }", "container"), "a");
    assert_eq!(
        value("p { container-type: scroll-state size }", "container-type"),
        "size scroll-state"
    );
    assert_eq!(
        value(
            "p { container-type: Anchored scroll-state size }",
            "container-type"
        ),
        "size scroll-state anchored"
    );
    assert_eq!(
        value("p { container-name: none }", "container-name"),
        "none"
    );
    assert_eq!(
        value("p { container-name: FoO foo }", "container-name"),
        "FoO foo"
    );
    for invalid in ["none none", "and", "\"foo\"", "default"] {
        assert!(
            !supports("container-name", &css::tokenize(invalid)),
            "{invalid}"
        );
    }
    for invalid in [
        "size inline-size",
        "normal size",
        "style",
        "anchored anchored",
        "normal anchored",
    ] {
        assert!(
            !supports("container-type", &css::tokenize(invalid)),
            "{invalid}"
        );
    }
}

#[test]
fn display_parses_its_keywords_and_is_not_inherited() {
    let sheets = [sheet("div { display: inline-block; }")];
    let document = Document::from_node(&html::parse_document("<div><span>x</span></div>").unwrap());
    let styles = cascade_document(&document, &sheets, &CascadeContext::default());
    let style = |tag: &str| styles.get(first(&document, tag)).expect("styled");
    assert_eq!(style("div").display, Display::InlineBlock);
    assert_eq!(style("span").display, Display::Inline);
    let html = "<div><span>x</span></div>";
    for (value, expected) in [
        ("block", Display::Block),
        ("inline", Display::Inline),
        ("INLINE-BLOCK", Display::InlineBlock),
        ("none", Display::None),
        ("table", Display::Table),
        ("inline-table", Display::InlineTable),
        ("table-row-group", Display::TableRowGroup),
        ("table-header-group", Display::TableHeaderGroup),
        ("table-footer-group", Display::TableFooterGroup),
        ("table-row", Display::TableRow),
        ("table-column-group", Display::TableColumnGroup),
        ("table-column", Display::TableColumn),
        ("Table-Cell", Display::TableCell),
        ("table-caption", Display::TableCaption),
        ("flex", Display::Flex),
        ("inline-flex", Display::InlineFlex),
        // The Compatibility Standard's keywords (§3.4.5).
        ("-webkit-flex", Display::Flex),
        ("-WEBKIT-INLINE-FLEX", Display::InlineFlex),
        ("grid", Display::Grid),
        ("inline-grid", Display::InlineGrid),
    ] {
        let sheets = [sheet(&format!("span {{ display: {value}; }}"))];
        assert_eq!(style_of(html, &sheets, "span").display, expected, "{value}");
    }
    // An unknown keyword leaves the UA value in place, and so does
    // `-webkit-box`, whose mapping the Standard calls not web
    // compatible.
    for value in ["grid-lanes", "-webkit-box", "-webkit-inline-box"] {
        let sheets = [sheet(&format!("div {{ display: {value}; }}"))];
        assert_eq!(
            style_of(html, &sheets, "div").display,
            Display::Block,
            "{value}"
        );
    }
}

#[test]
fn the_children_of_a_flex_container_are_blockified() {
    // css-display-3 §2.7: each child's display as a flex item; a
    // grandchild keeps its own; `none` stays.
    let html = "<div><span>a<b>b</b></span><i>i</i><em>e</em><u>u</u><s>s</s>\
                    <q>q</q><small>n</small><code>c</code></div>";
    let sheets = [sheet(
        "div { display: flex; } i { display: inline-block; } em { display: inline-table; }
             u { display: inline-flex; } s { display: table-cell; } q { display: none; }
             small { float: left; } code { position: absolute; }",
    )];
    for (selector, expected) in [
        ("span", Display::Block),
        ("b", Display::Inline),
        ("i", Display::Block),
        ("em", Display::Table),
        ("u", Display::Flex),
        ("s", Display::Block),
        ("q", Display::None),
        ("small", Display::Block),
        ("code", Display::Block),
    ] {
        assert_eq!(
            style_of(html, &sheets, selector).display,
            expected,
            "{selector}"
        );
    }
    // A floated item keeps its `float`: the box tree ignores it.
    assert_eq!(style_of(html, &sheets, "small").float, Float::Left);
    // An inline flex container's children are items too.
    let sheets = [sheet("div { display: inline-flex; }")];
    assert_eq!(style_of(html, &sheets, "span").display, Display::Block);
    // The container's `::before` and `::after` are items; its
    // `::first-letter` is not one, and does not apply anyway.
    let sheets = [sheet(
        "div { display: flex; } div::before, div::after { content: 'x'; }
             div::first-letter { color: red; }",
    )];
    for pseudo in [PseudoElement::Before, PseudoElement::After] {
        assert_eq!(
            pseudo_of("<div>x</div>", &sheets, "div", pseudo).map(|s| s.display),
            Some(Display::Block),
            "{pseudo:?}"
        );
    }
    assert_eq!(
        pseudo_of("<div>x</div>", &sheets, "div", PseudoElement::FirstLetter).map(|s| s.display),
        Some(Display::Inline)
    );
}

#[test]
fn the_flex_longhands_parse_and_are_not_inherited() {
    let html = "<div><p>x</p></div>";
    let p = |css: &str| style_of(html, &[sheet(css)], "p");
    for (value, expected) in [
        ("row", FlexDirection::Row),
        ("row-reverse", FlexDirection::RowReverse),
        ("Column", FlexDirection::Column),
        ("column-reverse", FlexDirection::ColumnReverse),
    ] {
        let s = p(&format!("p {{ flex-direction: {value} }}"));
        assert_eq!(s.flex_direction, expected, "{value}");
    }
    for (value, expected) in [
        ("nowrap", FlexWrap::NoWrap),
        ("wrap", FlexWrap::Wrap),
        ("wrap-reverse", FlexWrap::WrapReverse),
    ] {
        assert_eq!(
            p(&format!("p {{ flex-wrap: {value} }}")).flex_wrap,
            expected
        );
    }
    for (value, expected) in [
        ("column", (FlexDirection::Column, FlexWrap::NoWrap)),
        ("wrap", (FlexDirection::Row, FlexWrap::Wrap)),
        (
            "wrap-reverse row-reverse",
            (FlexDirection::RowReverse, FlexWrap::WrapReverse),
        ),
        ("column wrap", (FlexDirection::Column, FlexWrap::Wrap)),
    ] {
        let s = p(&format!(
            "p {{ flex-direction: column-reverse; flex-wrap: wrap; flex-flow: {value} }}"
        ));
        assert_eq!((s.flex_direction, s.flex_wrap), expected, "{value}");
    }
    // Invalid: a part twice, an unknown part, three parts.
    for value in ["row column", "wrap nowrap", "row sideways", "row wrap row"] {
        let s = p(&format!("p {{ flex-flow: {value} }}"));
        assert_eq!(
            (s.flex_direction, s.flex_wrap),
            (FlexDirection::Row, FlexWrap::NoWrap),
            "{value}"
        );
    }
    // An empty value is no value: what was set stays.
    let s = p("p { flex-flow: column wrap; flex-flow: ; }");
    assert_eq!(
        (s.flex_direction, s.flex_wrap),
        (FlexDirection::Column, FlexWrap::Wrap)
    );
    assert_eq!(p("p { order: -3 }").order, -3);
    assert_eq!(p("p { order: 2.5 }").order, 0, "an integer only");
    assert_eq!(p("p { order: 1e10 }").order, 0, "a number, not an integer");
    assert_eq!(p("p { order: -17014118346 }").order, i32::MIN, "clamped");
    assert_eq!(p("p { order: 17014118346 }").order, i32::MAX, "clamped");
    let s = p("p { flex-grow: 2.5; flex-shrink: 0 }");
    assert_eq!((s.flex_grow, s.flex_shrink), (2.5, 0.0));
    let s = p("p { flex-grow: -1; flex-shrink: 1px }");
    assert_eq!((s.flex_grow, s.flex_shrink), (0.0, 1.0), "invalid ones");
    assert_eq!(p("p { flex-grow: 1e300 }").flex_grow, f32::MAX);
    for (value, expected) in [
        ("content", FlexBasis::Content),
        ("auto", FlexBasis::Size(Size::Auto)),
        ("10px", FlexBasis::Size(Size::Px(10.0))),
        ("50%", FlexBasis::Size(Size::Percent(50.0))),
        ("0", FlexBasis::Size(Size::Px(0.0))),
        ("max-content", FlexBasis::Size(Size::MaxContent)),
        ("-1px", FlexBasis::Size(Size::Auto)),
        ("none", FlexBasis::Size(Size::Auto)),
    ] {
        let s = p(&format!("p {{ flex-basis: {value} }}"));
        assert_eq!(s.flex_basis, expected, "{value}");
    }
    // None of them inherits from a parent that sets them all.
    let s = style_of(
        html,
        &[sheet(
            "div { flex-flow: column wrap; order: 2; flex: 2 3 4px; }",
        )],
        "p",
    );
    let initial = ComputedStyle::default();
    assert_eq!(
        (s.flex_direction, s.flex_wrap, s.order),
        (initial.flex_direction, initial.flex_wrap, initial.order)
    );
    assert_eq!(
        (s.flex_grow, s.flex_shrink, s.flex_basis),
        (initial.flex_grow, initial.flex_shrink, initial.flex_basis)
    );
}

#[test]
fn the_motion_properties_cascade_with_their_shorthands_and_aliases() {
    let motion = |css: &str| style_of("<p>x</p>", &[sheet(css)], "p").motion().clone();
    let name = |n: &str| Some(Arc::from(n));
    // The shorthand sets every longhand, those it leaves out to their
    // initial values; a longhand after it wins.
    let m = motion(
        "p { animation-delay: 9s; animation-play-state: paused; \
             animation: spin 2s linear infinite; animation-direction: reverse }",
    );
    assert_eq!(m.animation_name, vec![name("spin")]);
    assert_eq!(m.animation_duration, vec![Some(2.0)]);
    assert_eq!(m.animation_delay, vec![0.0]);
    assert_eq!(m.animation_play_state, vec![AnimationPlayState::Running]);
    assert_eq!(m.animation_iteration_count, vec![f64::INFINITY]);
    assert_eq!(m.animation_direction, vec![AnimationDirection::Reverse]);
    // The Compatibility Standard's names are the properties.
    let m = motion(
        "p { -webkit-transition: opacity 1s; -webkit-transition-delay: 2s; \
             -webkit-animation: a 3s; -webkit-animation-fill-mode: both }",
    );
    assert_eq!(
        m.transition_property,
        vec![TransitionProperty::Name(Arc::from("opacity"))]
    );
    assert_eq!(
        (m.transition_duration[0], m.transition_delay[0]),
        (1.0, 2.0)
    );
    assert_eq!(m.animation_name, vec![name("a")]);
    assert_eq!(m.animation_fill_mode, vec![AnimationFillMode::Both]);
    // An invalid value leaves what came before.
    let m = motion("p { transition: width 1s; transition: none, width 2s }");
    assert_eq!(m.transition_duration, vec![1.0]);
    // A substituted value is the shorthand's; one it does not take is
    // invalid at computed-value time, every longhand `unset`.
    let m = motion("p { --t: opacity 4s; transition: var(--t) }");
    assert_eq!(m.transition_duration, vec![4.0]);
    let m = motion("p { animation: a 1s; --t: 1px; animation: var(--t) }");
    assert_eq!(*ComputedStyle::default().motion(), m);
    // `initial`, `inherit`, `unset` (none is inherited).
    let child = |css: &str| style_of("<div><p>x</p></div>", &[sheet(css)], "p");
    let inherited = child(
        "div { animation: a 1s; transition: opacity 2s } p { animation: inherit; transition-duration: inherit }",
    );
    assert_eq!(inherited.motion().animation_name, vec![name("a")]);
    assert_eq!(inherited.motion().transition_duration, vec![2.0]);
    assert_eq!(
        inherited.motion().transition_property,
        vec![TransitionProperty::All]
    );
    let unset = child("div { animation: a 1s } p { animation: b 2s; animation-name: unset }");
    assert_eq!(unset.motion().animation_name, vec![None]);
    assert_eq!(unset.motion().animation_duration, vec![Some(2.0)]);
    assert!(
        child("div { animation: a 1s } p { color: red }")
            .motion
            .is_none()
    );
    // `@supports` knows them.
    assert!(supports(
        "animation",
        &css::tokenize("spin 1s steps(2, jump-none)")
    ));
    assert!(supports(
        "transition-behavior",
        &css::tokenize("allow-discrete")
    ));
    assert!(!supports("animation-duration", &css::tokenize("-1s")));
}

#[test]
fn a_marker_takes_the_motion_properties_and_a_first_line_does_not() {
    let sheets = [sheet(
        "li::marker { animation: m 1s; transition: color 2s } \
             p::first-line { animation: f 1s; color: red }",
    )];
    let marker =
        pseudo_of("<ol><li>a</li></ol>", &sheets, "li", PseudoElement::Marker).expect("styled");
    assert_eq!(marker.motion().animation_name, vec![Some(Arc::from("m"))]);
    assert_eq!(marker.motion().transition_duration, vec![2.0]);
    let line = pseudo_of("<p>a</p>", &sheets, "p", PseudoElement::FirstLine).expect("styled");
    assert!(line.motion.is_none());
}

#[test]
fn the_flex_shorthand_expands_as_the_tests_and_browsers_have_it() {
    let flex = |value: &str| {
        let s = style_of(
            "<p>x</p>",
            &[sheet(&format!(
                "p {{ flex-grow: 9; flex-shrink: 9; flex-basis: 9px; flex: {value} }}"
            ))],
            "p",
        );
        (s.flex_grow, s.flex_shrink, s.flex_basis)
    };
    let auto = FlexBasis::Size(Size::Auto);
    let zero_percent = FlexBasis::Size(Size::Percent(0.0));
    let px = |v| FlexBasis::Size(Size::Px(v));
    for (value, expected) in [
        ("none", (0.0, 0.0, auto.clone())),
        ("auto", (1.0, 1.0, auto.clone())),
        ("initial", (0.0, 1.0, auto.clone())),
        // The basis left out is 0% (web-platform-tests'
        // flex-computed.html), the factors 1.
        ("1", (1.0, 1.0, zero_percent.clone())),
        ("2 3", (2.0, 3.0, zero_percent.clone())),
        ("4 5 6px", (4.0, 5.0, px(6.0))),
        ("7% 8", (8.0, 1.0, FlexBasis::Size(Size::Percent(7.0)))),
        ("8 auto", (8.0, 1.0, auto.clone())),
        ("10px 1 2", (1.0, 2.0, px(10.0))),
        ("content", (1.0, 1.0, FlexBasis::Content)),
        // A unitless zero is a factor unless two came before it.
        ("0", (0.0, 1.0, zero_percent.clone())),
        ("1 0", (1.0, 0.0, zero_percent.clone())),
        ("0 0 0", (0.0, 0.0, px(0.0))),
    ] {
        assert_eq!(flex(value), expected, "{value}");
    }
    // Invalid: the declaration is dropped and the longhands stay.
    for value in [
        "1 10px 2",
        "1 2 3",
        "-1",
        "1 -1",
        "1 2 3px 4",
        "10px 20px",
        "1 none",
        "",
    ] {
        assert_eq!(flex(value), (9.0, 9.0, px(9.0)), "{value}");
    }
}

#[test]
fn the_alignment_properties_take_their_grammars() {
    use AlignPosition::*;
    let p = |css: &str| style_of("<p>x</p>", &[sheet(css)], "p");
    let pos = |p, o| ContentAlignment::Position(p, o);
    for (value, expected) in [
        ("normal", ContentAlignment::Normal),
        ("space-between", ContentAlignment::SpaceBetween),
        ("space-around", ContentAlignment::SpaceAround),
        ("space-evenly", ContentAlignment::SpaceEvenly),
        ("stretch", ContentAlignment::Stretch),
        ("center", pos(Center, OverflowAlign::Default)),
        ("flex-end", pos(FlexEnd, OverflowAlign::Default)),
        ("safe end", pos(End, OverflowAlign::Safe)),
        ("unsafe left", pos(Left, OverflowAlign::Unsafe)),
        ("Right", pos(Right, OverflowAlign::Default)),
    ] {
        let s = p(&format!("p {{ justify-content: {value} }}"));
        assert_eq!(s.justify_content, expected, "{value}");
    }
    // justify-content takes no baseline and no self position.
    for value in [
        "baseline",
        "self-start",
        "safe",
        "safe normal",
        "center center",
    ] {
        let s = p(&format!("p {{ justify-content: {value} }}"));
        assert_eq!(s.justify_content, ContentAlignment::Normal, "{value}");
    }
    for (value, expected) in [
        (
            "baseline",
            ContentAlignment::Baseline(BaselinePosition::First),
        ),
        (
            "first baseline",
            ContentAlignment::Baseline(BaselinePosition::First),
        ),
        (
            "last baseline",
            ContentAlignment::Baseline(BaselinePosition::Last),
        ),
        ("space-evenly", ContentAlignment::SpaceEvenly),
        ("safe flex-start", pos(FlexStart, OverflowAlign::Safe)),
    ] {
        let s = p(&format!("p {{ align-content: {value} }}"));
        assert_eq!(s.align_content, expected, "{value}");
    }
    for value in ["left", "baseline first", "last", "self-end"] {
        let s = p(&format!("p {{ align-content: {value} }}"));
        assert_eq!(s.align_content, ContentAlignment::Normal, "{value}");
    }
    let sp = |p, o| SelfAlignment::Position(p, o);
    for (value, expected) in [
        ("stretch", SelfAlignment::Stretch),
        ("baseline", SelfAlignment::Baseline(BaselinePosition::First)),
        (
            "last baseline",
            SelfAlignment::Baseline(BaselinePosition::Last),
        ),
        ("self-end", sp(SelfEnd, OverflowAlign::Default)),
        ("unsafe center", sp(Center, OverflowAlign::Unsafe)),
    ] {
        let s = p(&format!(
            "p {{ align-items: {value}; align-self: {value} }}"
        ));
        assert_eq!(
            (s.align_items, s.align_self),
            (expected, expected),
            "{value}"
        );
    }
    // `auto` is align-self's alone; neither takes left or right.
    let s = p("p { align-items: auto; align-self: auto }");
    assert_eq!(
        (s.align_items, s.align_self),
        (SelfAlignment::Normal, SelfAlignment::Auto)
    );
    let s = p("p { align-items: left; align-self: right }");
    assert_eq!(
        (s.align_items, s.align_self),
        (SelfAlignment::Normal, SelfAlignment::Auto)
    );
}

#[test]
fn the_place_shorthands_set_the_halves_this_engine_has() {
    use AlignPosition::*;
    let p = |css: &str| style_of("<p>x</p>", &[sheet(css)], "p");
    let pos = |p| ContentAlignment::Position(p, OverflowAlign::Default);
    let s = p("p { place-content: center space-between }");
    assert_eq!(
        (s.align_content, s.justify_content),
        (pos(Center), ContentAlignment::SpaceBetween)
    );
    // One value is both, but a baseline gives `start` to the second.
    let s = p("p { place-content: end }");
    assert_eq!((s.align_content, s.justify_content), (pos(End), pos(End)));
    let s = p("p { place-content: last baseline }");
    assert_eq!(
        (s.align_content, s.justify_content),
        (
            ContentAlignment::Baseline(BaselinePosition::Last),
            pos(Start)
        )
    );
    // Two-word halves on either side.
    let s = p("p { place-content: safe center unsafe right }");
    assert_eq!(
        (s.align_content, s.justify_content),
        (
            ContentAlignment::Position(Center, OverflowAlign::Safe),
            ContentAlignment::Position(Right, OverflowAlign::Unsafe)
        )
    );
    // `left` is no align-content: the whole declaration is invalid.
    let s = p("p { place-content: left center }");
    assert_eq!(
        (s.align_content, s.justify_content),
        (ContentAlignment::Normal, ContentAlignment::Normal)
    );
    // Without a second value, the justify half is the first (M18).
    let s = p("p { place-items: center; place-self: end }");
    assert_eq!(
        (s.align_items, s.align_self),
        (
            SelfAlignment::Position(Center, OverflowAlign::Default),
            SelfAlignment::Position(End, OverflowAlign::Default)
        )
    );
    assert_eq!(
        (s.grid().justify_items.value, s.grid().justify_self),
        (
            SelfAlignment::Position(Center, OverflowAlign::Default),
            SelfAlignment::Position(End, OverflowAlign::Default)
        )
    );
    // The justify half is its own property's: `legacy` is
    // justify-items', `auto` and `left` justify-self's.
    let s = p("p { place-items: start legacy left; place-self: stretch auto }");
    assert_eq!(
        (s.align_items, s.align_self),
        (
            SelfAlignment::Position(Start, OverflowAlign::Default),
            SelfAlignment::Stretch
        )
    );
    assert_eq!(
        s.grid().justify_items,
        JustifyItems {
            value: SelfAlignment::Position(Left, OverflowAlign::Default),
            legacy: true
        }
    );
    assert_eq!(s.grid().justify_self, SelfAlignment::Auto);
    let s = p("p { place-self: auto safe right }");
    assert_eq!(
        (s.align_self, s.grid().justify_self),
        (
            SelfAlignment::Auto,
            SelfAlignment::Position(Right, OverflowAlign::Safe)
        )
    );
    let s = p("p { place-items: start auto; place-self: stretch legacy }");
    assert_eq!(
        (s.align_items, s.align_self),
        (SelfAlignment::Normal, SelfAlignment::Auto)
    );
    assert_eq!(s.grid, None);
}

#[test]
fn gaps_are_normal_or_lengths() {
    let p = |css: &str| style_of("<p>x</p>", &[sheet(css)], "p");
    let s = p("p { row-gap: 10px; column-gap: 5% }");
    assert_eq!(
        (s.row_gap, s.column_gap),
        (
            Some(LengthPercentage::Px(10.0)),
            Some(LengthPercentage::Percent(5.0))
        )
    );
    let s = p("p { gap: 1em }");
    assert_eq!(
        (s.row_gap, s.column_gap),
        (
            Some(LengthPercentage::Px(16.0)),
            Some(LengthPercentage::Px(16.0))
        )
    );
    let s = p("p { gap: 2px normal }");
    assert_eq!(
        (s.row_gap, s.column_gap),
        (Some(LengthPercentage::Px(2.0)), None)
    );
    // Negative, three values: invalid; css-wide keywords reset both.
    for css in [
        "p { gap: 3px; gap: -1px }",
        "p { gap: 3px; gap: 1px 2px 3px }",
        "p { row-gap: 3px; column-gap: 3px; row-gap: -2px; column-gap: auto }",
    ] {
        let s = p(css);
        assert_eq!(
            (s.row_gap, s.column_gap),
            (
                Some(LengthPercentage::Px(3.0)),
                Some(LengthPercentage::Px(3.0))
            ),
            "{css}"
        );
    }
    let s = p("p { gap: 3px; gap: initial }");
    assert_eq!((s.row_gap, s.column_gap), (None, None));
}

#[test]
fn sizes_take_the_intrinsic_keywords_and_no_negative_value() {
    let p = |css: &str| style_of("<p>x</p>", &[sheet(css)], "p");
    let s = p(
        "p { width: min-content; height: MAX-CONTENT; min-width: fit-content;
                       max-width: max-content; max-height: min-content; min-height: auto }",
    );
    assert_eq!(
        (s.width, s.height, s.min_width, s.min_height),
        (
            Size::MinContent,
            Size::MaxContent,
            Size::FitContent,
            Size::Auto
        )
    );
    assert_eq!(
        (s.max_width, s.max_height),
        (MaxSize::MaxContent, MaxSize::MinContent)
    );
    // `auto` is no maximum, `none` no size; negative sizes are invalid.
    let s = p(
        "p { width: 5px; width: -5px; max-width: 5px; max-width: auto;
                       min-height: 5px; min-height: none; height: 5%; height: -5% }",
    );
    assert_eq!(
        (s.width, s.max_width, s.min_height, s.height),
        (
            Size::Px(5.0),
            MaxSize::Px(5.0),
            Size::Px(5.0),
            Size::Percent(5.0)
        )
    );
}

#[test]
fn the_webkit_aliases_are_the_properties_under_a_second_name() {
    let p = |css: &str| style_of("<p>x</p>", &[sheet(css)], "p");
    let s = p(
        "p { -webkit-flex: 2; -webkit-flex-flow: column wrap; -webkit-order: 3;
                       -webkit-justify-content: center; -webkit-align-items: end;
                       -webkit-align-self: start; -webkit-align-content: stretch;
                       -webkit-box-sizing: border-box }",
    );
    assert_eq!(
        (s.flex_grow, s.flex_shrink, s.flex_basis),
        (2.0, 1.0, FlexBasis::Size(Size::Percent(0.0)))
    );
    assert_eq!(
        (s.flex_direction, s.flex_wrap, s.order),
        (FlexDirection::Column, FlexWrap::Wrap, 3)
    );
    assert_eq!(
        s.justify_content,
        ContentAlignment::Position(AlignPosition::Center, OverflowAlign::Default)
    );
    assert_eq!(s.align_content, ContentAlignment::Stretch);
    assert_eq!(s.box_sizing, BoxSizing::BorderBox);
    let s = p(
        "p { -webkit-flex-grow: 4; -webkit-flex-shrink: 5; -webkit-flex-basis: 6px;
                       -webkit-flex-direction: row-reverse; -webkit-flex-wrap: wrap-reverse }",
    );
    assert_eq!(
        (s.flex_grow, s.flex_shrink, s.flex_basis),
        (4.0, 5.0, FlexBasis::Size(Size::Px(6.0)))
    );
    assert_eq!(
        (s.flex_direction, s.flex_wrap),
        (FlexDirection::RowReverse, FlexWrap::WrapReverse)
    );
    // An alias competes as the property: the later declaration wins,
    // whichever name it uses, and css-wide keywords work through it.
    let s = p("p { flex-grow: 1; -webkit-flex-grow: 2 }");
    assert_eq!(s.flex_grow, 2.0);
    let s = p("p { -webkit-flex-grow: 2; flex-grow: 1 }");
    assert_eq!(s.flex_grow, 1.0);
    let s = p("p { flex: 3; -webkit-flex: initial }");
    assert_eq!(s.flex_grow, 0.0);
    // Not an alias the Standard lists.
    assert_eq!(p("p { -webkit-gap: 5px }").row_gap, None);
}

#[test]
fn css_wide_keywords_reach_the_flex_shorthands() {
    let html = "<div><p>x</p></div>";
    let s = style_of(
        html,
        &[sheet(
            "div { flex: 2 3 4px; flex-flow: column wrap; gap: 5px 6px;
                       place-content: center end; place-items: end; place-self: start }
                 p { flex: inherit; flex-flow: inherit; gap: inherit;
                     place-content: inherit; place-items: inherit; place-self: inherit }",
        )],
        "p",
    );
    let parent = style_of(
        html,
        &[sheet(
            "div { flex: 2 3 4px; flex-flow: column wrap; gap: 5px 6px;
                       place-content: center end; place-items: end; place-self: start }",
        )],
        "div",
    );
    assert_eq!(
        (s.flex_grow, s.flex_shrink, s.flex_basis),
        (parent.flex_grow, parent.flex_shrink, parent.flex_basis)
    );
    assert_eq!(
        (s.flex_direction, s.flex_wrap),
        (parent.flex_direction, parent.flex_wrap)
    );
    assert_eq!(
        (s.row_gap, s.column_gap),
        (parent.row_gap, parent.column_gap)
    );
    assert_eq!(
        (
            s.align_content,
            s.justify_content,
            s.align_items,
            s.align_self
        ),
        (
            parent.align_content,
            parent.justify_content,
            parent.align_items,
            parent.align_self
        )
    );
    // `unset` on a property that is not inherited is `initial`.
    let s = style_of(
        html,
        &[sheet("div { order: 4 } p { order: 2; order: unset }")],
        "p",
    );
    assert_eq!(s.order, 0);
}

#[test]
fn outline_and_cursor_compute_as_css_ui_says() {
    use crate::computed::{Cursor, OutlineStyle};
    let html = "<div><p>x</p></div>";
    let pair = |css: &str| {
        let sheets = [sheet(css)];
        (style_of(html, &sheets, "div"), style_of(html, &sheets, "p"))
    };
    let red = Color::rgb8(255, 0, 0);
    let blue = Color::rgb8(0, 0, 255);
    // The outline is not inherited; the cursor is, and its images'
    // fallback keyword is what it is.
    let (div, p) = pair(
        "div { outline: 2px dashed red; outline-offset: -1px; \
             cursor: url(a.png) 1 2, url(b.cur), help; color: blue }",
    );
    assert_eq!(div.outline().style, OutlineStyle::Dashed);
    assert_eq!(div.outline().width, 2.0);
    assert_eq!(div.outline_color(), red);
    assert_eq!(div.outline().offset, -1.0);
    assert_eq!((div.cursor, p.cursor), (Cursor::Help, Cursor::Help));
    assert_eq!(p.outline().style, OutlineStyle::None);
    assert_eq!(p.used_outline_width(), 0.0);
    // A colour left out is `currentcolor`; a width left out medium;
    // the shorthand resets what it leaves out.
    let (div, _) = pair("div { outline-color: red; outline: solid; color: blue }");
    assert_eq!((div.outline_color(), div.used_outline_width()), (blue, 3.0));
    let (div, _) = pair("div { outline: thick solid; color: #00f }");
    assert_eq!(div.used_outline_width(), 5.0);
    let (div, _) = pair("div { outline-style: auto; outline-color: -webkit-focus-ring-color }");
    assert_eq!(div.outline().style, OutlineStyle::Auto);
    assert_eq!(div.outline_color(), Color::rgb8(16, 16, 16));
    // What does not parse is dropped.
    for bad in [
        "cursor: url(a.png)",
        "cursor: hand",
        "cursor: help, pointer",
        "outline: red blue",
        "outline-style: hidden",
        "outline-width: -1px",
    ] {
        let (div, _) = pair(&format!(
            "div {{ cursor: move; outline: 1px dotted red; {bad} }}"
        ));
        assert_eq!(div.cursor, Cursor::Move, "{bad}");
        assert_eq!(div.outline().style, OutlineStyle::Dotted, "{bad}");
        assert_eq!(div.used_outline_width(), 1.0, "{bad}");
    }
    // As a script reads them.
    let (div, _) = pair("div { outline: 2.7px groove; color: #ff0000; cursor: NOT-allowed }");
    let value = |name| crate::serialize::computed_value(&div, name);
    assert_eq!(value("outline-style").as_deref(), Some("groove"));
    assert_eq!(value("outline-width").as_deref(), Some("2px"));
    assert_eq!(value("outline-color").as_deref(), Some("rgb(255, 0, 0)"));
    assert_eq!(value("outline-offset").as_deref(), Some("0px"));
    assert_eq!(value("cursor").as_deref(), Some("not-allowed"));
}

#[test]
fn table_properties_parse_and_inherit_as_the_specification_says() {
    let html = "<div><p>x</p></div>";
    let pair = |css: &str| {
        let sheets = [sheet(css)];
        (style_of(html, &sheets, "div"), style_of(html, &sheets, "p"))
    };
    // `scroll-behavior`: not inherited, `auto` or `smooth`.
    let (div, p) = pair("div { scroll-behavior: Smooth; }");
    assert!(div.effects().scroll_behavior_smooth);
    assert!(!p.effects().scroll_behavior_smooth);
    let (div, _) = pair("div { scroll-behavior: smooth; scroll-behavior: instant; }");
    assert!(div.effects().scroll_behavior_smooth, "instant is no value");
    assert_eq!(
        crate::serialize::computed_value(&div, "scroll-behavior").as_deref(),
        Some("smooth")
    );
    // `table-layout`: not inherited.
    let (div, p) = pair("div { table-layout: FIXED; }");
    assert_eq!(div.table_layout, TableLayout::Fixed);
    assert_eq!(p.table_layout, TableLayout::Auto);
    let (div, _) = pair("div { table-layout: fixed; table-layout: auto; }");
    assert_eq!(div.table_layout, TableLayout::Auto);
    let (div, _) = pair("div { table-layout: fixed; table-layout: tight; }");
    assert_eq!(
        div.table_layout,
        TableLayout::Fixed,
        "an unknown value is ignored"
    );
    // `border-collapse`: inherited.
    let (div, p) = pair("div { border-collapse: collapse; }");
    assert_eq!(div.border_collapse, BorderCollapse::Collapse);
    assert_eq!(p.border_collapse, BorderCollapse::Collapse);
    let (_, p) = pair("div { border-collapse: collapse; } p { border-collapse: separate; }");
    assert_eq!(p.border_collapse, BorderCollapse::Separate);
    // `border-spacing`: one length for both, or horizontal then
    // vertical; `em` of the element's own font size; never negative,
    // never a percentage; inherited.
    let spacing = |h: f32, v: f32| BorderSpacing {
        horizontal: h,
        vertical: v,
    };
    let (div, p) = pair("div { border-spacing: 3px; }");
    assert_eq!(div.border_spacing, spacing(3.0, 3.0));
    assert_eq!(p.border_spacing, spacing(3.0, 3.0));
    let (div, _) = pair("div { border-spacing: 4px 0; }");
    assert_eq!(div.border_spacing, spacing(4.0, 0.0));
    let (div, _) = pair("div { font-size: 10px; border-spacing: 1em 0.5em; }");
    assert_eq!(div.border_spacing, spacing(10.0, 5.0));
    for bad in ["-1px", "2px -1px", "10%", "1px 2px 3px", "auto"] {
        let (div, _) = pair(&format!(
            "div {{ border-spacing: 3px; border-spacing: {bad}; }}"
        ));
        assert_eq!(div.border_spacing, spacing(3.0, 3.0), "{bad} is ignored");
    }
    // `caption-side`: `top` or `bottom`; inherited.
    let (div, p) = pair("div { caption-side: bottom; }");
    assert_eq!(div.caption_side, CaptionSide::Bottom);
    assert_eq!(p.caption_side, CaptionSide::Bottom);
    let (div, _) = pair("div { caption-side: bottom; caption-side: left; }");
    assert_eq!(
        div.caption_side,
        CaptionSide::Bottom,
        "CSS2's `left` is not a value"
    );
    // `empty-cells`: inherited.
    let (div, p) = pair("div { empty-cells: hide; }");
    assert_eq!(div.empty_cells, EmptyCells::Hide);
    assert_eq!(p.empty_cells, EmptyCells::Hide);
    let (_, p) = pair("div { empty-cells: hide; } p { empty-cells: show; }");
    assert_eq!(p.empty_cells, EmptyCells::Show);
    // `vertical-align`: every keyword, a length, a percentage; not
    // inherited.
    for (value, expected) in [
        ("baseline", VerticalAlign::Baseline),
        ("sub", VerticalAlign::Sub),
        ("super", VerticalAlign::Super),
        ("top", VerticalAlign::Top),
        ("text-top", VerticalAlign::TextTop),
        ("MIDDLE", VerticalAlign::Middle),
        ("bottom", VerticalAlign::Bottom),
        ("text-bottom", VerticalAlign::TextBottom),
        ("3px", VerticalAlign::Length(3.0)),
        ("-0.5em", VerticalAlign::Length(-8.0)),
        ("0", VerticalAlign::Length(0.0)),
        ("25%", VerticalAlign::Percent(25.0)),
        ("-10%", VerticalAlign::Percent(-10.0)),
    ] {
        let (div, p) = pair(&format!("div {{ vertical-align: {value}; }}"));
        assert_eq!(div.vertical_align, expected, "{value}");
        assert_eq!(
            p.vertical_align,
            VerticalAlign::Baseline,
            "not inherited ({value})"
        );
    }
    let (div, _) = pair("div { vertical-align: top; vertical-align: center; }");
    assert_eq!(
        div.vertical_align,
        VerticalAlign::Top,
        "`center` is not a value"
    );
    // The CSS-wide keywords: `unset` is `inherit` for the four
    // inherited properties and `initial` for the other two.
    let (_, p) = pair(
        "div { table-layout: fixed; border-collapse: collapse; border-spacing: 5px;
                   caption-side: bottom; empty-cells: hide; vertical-align: middle; }
             p { table-layout: unset; border-collapse: unset; border-spacing: unset;
                 caption-side: unset; empty-cells: unset; vertical-align: unset; }",
    );
    assert_eq!(p.table_layout, TableLayout::Auto);
    assert_eq!(p.border_collapse, BorderCollapse::Collapse);
    assert_eq!(p.border_spacing, spacing(5.0, 5.0));
    assert_eq!(p.caption_side, CaptionSide::Bottom);
    assert_eq!(p.empty_cells, EmptyCells::Hide);
    assert_eq!(p.vertical_align, VerticalAlign::Baseline);
    let (_, p) = pair(
        "div { table-layout: fixed; border-collapse: collapse; border-spacing: 5px;
                   caption-side: bottom; empty-cells: hide; vertical-align: middle; }
             p { table-layout: inherit; border-collapse: initial; border-spacing: initial;
                 caption-side: initial; empty-cells: initial; vertical-align: inherit; }",
    );
    assert_eq!(p.table_layout, TableLayout::Fixed);
    assert_eq!(p.border_collapse, BorderCollapse::Separate);
    assert_eq!(p.border_spacing, spacing(0.0, 0.0));
    assert_eq!(p.caption_side, CaptionSide::Top);
    assert_eq!(p.empty_cells, EmptyCells::Show);
    assert_eq!(p.vertical_align, VerticalAlign::Middle);
}

#[test]
fn the_ua_sheet_styles_tables_as_the_html_standard_does() {
    let html = "<table><caption>c</caption><colgroup><col></colgroup>\
                    <thead><tr><th>h</th></tr></thead>\
                    <tbody><tr><td>d</td></tr></tbody>\
                    <tfoot><tr><td>f</td></tr></tfoot></table>\
                    <table><tr><td>bare</td></tr></table>\
                    <div><div class=cell>css</div></div>";
    let sheets = [sheet(
        "table { border-color: red; } .cell { display: table-cell; }",
    )];
    let of = |selector: &str| style_of(html, &sheets, selector);
    for (selector, expected) in [
        ("table", Display::Table),
        ("caption", Display::TableCaption),
        ("colgroup", Display::TableColumnGroup),
        ("col", Display::TableColumn),
        ("thead", Display::TableHeaderGroup),
        ("tbody", Display::TableRowGroup),
        ("tfoot", Display::TableFooterGroup),
        ("tr", Display::TableRow),
        ("th", Display::TableCell),
        ("td", Display::TableCell),
    ] {
        assert_eq!(of(selector).display, expected, "{selector}");
    }
    let table = of("table");
    assert_eq!(table.box_sizing, BoxSizing::BorderBox);
    assert_eq!(table.border_collapse, BorderCollapse::Separate);
    assert_eq!(
        table.border_spacing,
        BorderSpacing {
            horizontal: 2.0,
            vertical: 2.0
        }
    );
    assert_eq!(table.table_layout, TableLayout::Auto);
    let td = of("tbody td");
    assert_eq!(td.padding, [const { LengthPercentage::Px(1.0) }; 4]);
    assert_eq!(td.text_align, TextAlign::Start);
    assert_eq!(of("th").text_align, TextAlign::Center);
    assert_eq!(of("th").padding, td.padding);
    assert_eq!(of("caption").text_align, TextAlign::Center);
    // An HTML cell is centred vertically: the row group says
    // `middle`, and `tr`, `td` and `th` inherit it, the `tbody` the
    // parser makes for a bare row included; a CSS table cell sits on
    // the baseline.
    for selector in [
        "thead", "tbody", "tfoot", "thead tr", "th", "tbody td", "tfoot td",
    ] {
        assert_eq!(
            of(selector).vertical_align,
            VerticalAlign::Middle,
            "{selector}"
        );
    }
    assert_eq!(of("table + table tr").vertical_align, VerticalAlign::Middle);
    assert_eq!(of("table + table td").vertical_align, VerticalAlign::Middle);
    assert_eq!(of(".cell").vertical_align, VerticalAlign::Baseline);
    assert_eq!(
        of(".cell").padding,
        [const { LengthPercentage::Px(0.0) }; 4]
    );
    // Row groups and rows take the table's border colour; a cell
    // keeps `currentcolor`.
    let red = Color::rgb8(255, 0, 0);
    assert_eq!(of("tbody").border_color, [red; 4]);
    assert_eq!(of("tbody tr").border_color, [red; 4]);
    assert_eq!(td.border_color, [Color::CURRENT; 4]);
    // The caption and the column boxes have no padding or border of
    // their own from the sheet.
    assert_eq!(
        of("caption").padding,
        [const { LengthPercentage::Px(0.0) }; 4]
    );
    assert_eq!(of("col").used_border_width(), [0.0; 4]);
}

#[test]
fn the_ua_sheet_styles_form_controls_as_boxes() {
    // M26.7: the reference browser's computed values. A text field
    // at 13.33px inside a 2px inset border, a textarea in monospace
    // and a scroll container, a select, all their sizes `auto`, their
    // own the box tree's (M26.11); options and their groups blocks
    // (which a drop-down does not lay out), a datalist and a hidden
    // input nothing, a checkbox no border, its 13px the mark's natural
    // size.
    let html = "<form><input><input type=HIDDEN><input type=checkbox>\
                    <button>Go</button><select><optgroup><option>a</option></optgroup></select>\
                    <datalist></datalist><textarea>t</textarea></form>";
    let control = |selector: &str| style_of(html, &[], selector);
    let input = control("input:first-child");
    assert_eq!(input.display, Display::InlineBlock);
    assert_eq!(input.font_size_px, 13.3333);
    assert_eq!(
        (input.width.clone(), input.height.clone()),
        (Size::Auto, Size::Auto)
    );
    assert_eq!(input.used_border_width(), [2.0; 4]);
    assert_eq!(input.border_style[TOP], BorderStyle::Inset);
    assert_eq!(input.padding[TOP], LengthPercentage::Px(1.0));
    assert_eq!(input.padding[LEFT], LengthPercentage::Px(2.0));
    assert_eq!(input.background_color, Color::rgb8(255, 255, 255));
    assert_eq!(
        control("input[type=HIDDEN]").display,
        Display::None,
        "the UA rule matches the type whatever its case"
    );
    let checkbox = control("input[type=checkbox]");
    assert_eq!(checkbox.width, Size::Auto, "the mark's natural size");
    assert_eq!(checkbox.box_sizing, BoxSizing::BorderBox);
    assert_eq!(checkbox.used_border_width(), [0.0; 4]);
    let button = control("button");
    assert_eq!(button.width, Size::Auto);
    assert_eq!(button.text_align, TextAlign::Center);
    assert_eq!(button.background_color, Color::rgb8(240, 240, 240));
    let select = control("select");
    assert_eq!(
        (select.width.clone(), select.height.clone()),
        (Size::Auto, Size::Auto)
    );
    let option = control("option");
    assert_eq!(
        option.display,
        Display::Block,
        "a block, as in the reference browser"
    );
    assert_eq!(option.padding[LEFT], LengthPercentage::Px(2.0));
    assert_eq!(control("datalist").display, Display::None);
    assert_eq!(control("optgroup").display, Display::Block);
    let textarea = control("textarea");
    assert_eq!(
        (textarea.width.clone(), textarea.height.clone()),
        (Size::Auto, Size::Auto)
    );
    assert_eq!(&*textarea.font().family, "monospace");
    assert_eq!(textarea.white_space, WhiteSpace::PRE_WRAP);
    assert_eq!(textarea.overflow(), Overflow::Auto);
}

#[test]
fn hex_colors_all_four_lengths() {
    assert_eq!(
        parse_color(&css::tokenize("#f00")),
        Some(Color::rgb8(255, 0, 0))
    );
    assert_eq!(
        parse_color(&css::tokenize("#ff0000")),
        Some(Color::rgb8(255, 0, 0))
    );
    assert_eq!(
        parse_color(&css::tokenize("#f00f")),
        Some(Color::rgba(1.0, 0.0, 0.0, 1.0))
    );
    assert_eq!(
        parse_color(&css::tokenize("#ff000080")),
        Some(Color::rgba(1.0, 0.0, 0.0, 128.0 / 255.0))
    );
    assert_eq!(parse_color(&css::tokenize("#ggg")), None);
    assert_eq!(parse_color(&css::tokenize("#ff")), None); // invalid length
}

#[test]
fn rgb_and_rgba_are_read_in_both_syntaxes() {
    let color = |text: &str| parse_color(&css::tokenize(text));
    let half = Color {
        a: 0.5,
        ..Color::rgb8(255, 0, 51)
    };
    for text in [
        "rgb(255, 0, 51)",
        "RGB(255,0,51)",
        "rgba(255, 0, 51)",
        "rgb(100%, 0%, 20%)",
        "rgb(255 0 51)",
        "rgb(100% 0 51)",
        "rgb(255 none 51)",
        "rgb(300, -5, 51)",
    ] {
        assert_eq!(color(text), Some(Color::rgb8(255, 0, 51)), "{text}");
    }
    for text in [
        "rgba(255, 0, 51, 0.5)",
        "rgb(255, 0, 51, 50%)",
        "rgb(255 0 51 / 0.5)",
        "rgba(255 0 51 / 50%)",
    ] {
        assert_eq!(color(text), Some(half), "{text}");
    }
    assert_eq!(color("rgb(0 0 0 / 2)").map(|c| c.a), Some(1.0));
    for text in [
        "rgb(255, 0%, 51)",
        "rgb(255, none, 51)",
        "rgb(255, 0, 51, none)",
        "rgb(255, 0)",
        "rgb(255 0 51 0.5)",
        "rgb(255 0 51 x 0.5)",
        "rgb(255, 0, 51, 1, 1)",
        "rgb(255 0 51 / 0.5 / 1)",
        "rgb(1px 0 0)",
        "rgb(255 0 51",
        "lab(0% 0 0 0)",
    ] {
        assert_eq!(color(text), None, "{text}");
    }
}

#[test]
fn hsl_and_hwb_are_read_as_css_color_4_converts_them() {
    let color = |text: &str| parse_color(&css::tokenize(text));
    let rgb8 =
        |text: &str| color(text).map(|c| [c.r, c.g, c.b, c.a].map(|v| (v * 255.0).round() as u8));
    for (text, want) in [
        ("hsl(120, 100%, 50%)", [0, 255, 0, 255]),
        ("hsl(120 100% 50%)", [0, 255, 0, 255]),
        ("hsla(0, 100%, 50%, 0.5)", [255, 0, 0, 128]),
        ("hsl(240deg 100 50 / 50%)", [0, 0, 255, 128]),
        ("hsl(0.5turn 100% 25%)", [0, 128, 128, 255]),
        ("hsl(200grad 100% 50%)", [0, 255, 255, 255]),
        ("hsl(-120 100% 50%)", [0, 0, 255, 255]),
        ("hsl(30 50% 60%)", [204, 153, 102, 255]),
        ("hsl(none 0% 100%)", [255, 255, 255, 255]),
        ("hwb(0 0% 0%)", [255, 0, 0, 255]),
        ("hwb(120 20% 30%)", [51, 179, 51, 255]),
        ("hwb(0 60% 60%)", [128, 128, 128, 255]),
    ] {
        assert_eq!(rgb8(text), Some(want), "{text}");
    }
    for text in [
        "hsl(120, 100, 50%)",
        "hsl(120, none, 50%)",
        "hwb(0, 0%, 0%)",
        "hsl(120 100% 50% 1)",
        "hsl(1px 100% 50%)",
        "hsl(120 100%)",
    ] {
        assert_eq!(color(text), None, "{text}");
    }
    assert_eq!(parse_color_text("hsl(120 100% 50%)"), color("#0f0"));
    // A function left open at the end is closed there.
    assert_eq!(parse_color_text("rgb(0, 255, 0"), color("#0f0"));
    assert_eq!(parse_color_text("rgba(0, 255, 0, 1"), color("#0f0"));
    assert_eq!(parse_color_text("rgb(0, 255"), None);
}

#[test]
fn named_colors_are_case_insensitive() {
    assert_eq!(
        parse_color(&css::tokenize("RED")),
        Some(Color::rgb8(255, 0, 0))
    );
    assert_eq!(
        parse_color(&css::tokenize("CornflowerBlue")),
        Some(Color::rgb8(100, 149, 237))
    );
    assert_eq!(parse_color(&css::tokenize("cornflowerblu")), None);
}

#[test]
fn the_named_colours_are_css_color_4s_whole_table() {
    // Sorted and distinct, so the binary search finds every one.
    assert!(NAMED_COLORS.windows(2).all(|w| w[0].0 < w[1].0));
    // Both spellings of every grey, and the ones M5 lacked.
    for (name, rgb) in [
        ("aliceblue", [240, 248, 255]),
        ("darkslategray", [47, 79, 79]),
        ("darkslategrey", [47, 79, 79]),
        ("lightblue", [173, 216, 230]),
        ("lightgreen", [144, 238, 144]),
        ("pink", [255, 192, 203]),
        ("rebeccapurple", [102, 51, 153]),
        ("yellowgreen", [154, 205, 50]),
        ("orange", [255, 165, 0]),
    ] {
        let [r, g, b] = rgb;
        assert_eq!(named_color(name), Some(Color::rgb8(r, g, b)), "{name}");
    }
    assert_eq!(named_color("Transparent"), Some(Color::TRANSPARENT));
    assert_eq!(named_color("currentcolor"), None);
}

#[test]
fn font_family_list_preserves_multi_word_and_quoted_names() {
    assert_eq!(
        parse_font_family(&css::tokenize("Arial, sans-serif")),
        Some("Arial, sans-serif".to_string())
    );
    assert_eq!(
        parse_font_family(&css::tokenize("\"Segoe UI\", sans-serif")),
        Some("Segoe UI, sans-serif".to_string())
    );
    assert_eq!(
        parse_font_family(&css::tokenize("Segoe UI, sans-serif")),
        Some("Segoe UI, sans-serif".to_string())
    );
}

#[test]
fn zero_length_needs_no_unit_but_nonzero_does() {
    assert_eq!(
        with_bases(|b| parse_length_px(&css::tokenize("0"), b)),
        Some(0.0)
    );
    assert_eq!(
        with_bases(|b| parse_length_px(&css::tokenize("5"), b)),
        None
    );
    assert_eq!(
        with_bases(|b| parse_length_px(&css::tokenize("5px"), b)),
        Some(5.0)
    );
}

#[test]
fn deleting_the_style_block_falls_back_to_ua_styling() {
    // The M5.9 acceptance scenario, at the unit level: no author
    // sheets at all still yields real (UA) styling, not blank defaults.
    let with_author = style_of("<h1>x</h1>", &[sheet("h1 { color: red; }")], "h1");
    let ua_only = style_of("<h1>x</h1>", &[], "h1");
    assert_eq!(with_author.font_size_px, ua_only.font_size_px); // both from ua.css
    assert_ne!(with_author.color, Color::BLACK); // author override present
    assert_eq!(ua_only.display, Display::Block); // ua.css alone still styles it
}

#[test]
fn non_rendering_elements_default_to_display_none() {
    // Without this, `<style>`'s own CSS source text (or `<title>`'s,
    // `<script>`'s, ...) would compute as ordinary visible inline
    // content — a real bug caught at the full-pipeline level (M6)
    // before being traced back to a missing UA rule here.
    for tag in ["head", "style", "script", "title", "meta", "link"] {
        let html = format!("<{tag}>x</{tag}>");
        let s = style_of(&html, &[], tag);
        assert_eq!(
            s.display,
            Display::None,
            "{tag} should default to display:none"
        );
    }
}

#[test]
fn pre_defaults_to_white_space_pre() {
    let s = style_of("<pre>x</pre>", &[], "pre");
    assert_eq!(s.white_space, WhiteSpace::PRE);
    assert_eq!(s.display, Display::Block);
}

#[test]
fn adding_a_color_rule_visibly_changes_computed_style() {
    let before = style_of("<p>x</p>", &[], "p");
    let after = style_of("<p>x</p>", &[sheet("p { color: red; }")], "p");
    assert_ne!(before.color, after.color);
}

#[test]
fn grid_and_inline_grid_make_containers_whose_children_are_blockified() {
    // css-grid-2 §5.1, §6.1 (M18).
    for (value, expected) in [
        ("grid", Display::Grid),
        ("inline-grid", Display::InlineGrid),
        ("GRID", Display::Grid),
    ] {
        let s = style_of(
            "<p>x</p>",
            &[sheet(&format!("p {{ display: {value} }}"))],
            "p",
        );
        assert_eq!(s.display, expected, "{value}");
    }
    let html = "<div><span>a</span><i>i</i><u>u</u><q>q</q></div>";
    for container in ["grid", "inline-grid"] {
        let sheets = [sheet(&format!(
            "div {{ display: {container} }} i {{ display: inline-block }}
                 u {{ display: inline-grid }} q {{ display: none }}"
        ))];
        for (selector, expected) in [
            ("span", Display::Block),
            ("i", Display::Block),
            ("u", Display::Grid),
            ("q", Display::None),
        ] {
            assert_eq!(
                style_of(html, &sheets, selector).display,
                expected,
                "{container} {selector}"
            );
        }
    }
    // §5.1: a floated or absolutely positioned inline grid is a grid.
    for extra in ["float: left", "position: absolute"] {
        let css = format!("p {{ display: inline-grid; {extra} }}");
        let s = style_of("<p>x</p>", &[sheet(&css)], "p");
        assert_eq!(s.display, Display::Grid, "{extra}");
    }
    // The container's `::before` is an item.
    let sheets = [sheet(
        "div { display: grid } div::before { content: 'x'; display: inline }",
    )];
    assert_eq!(
        pseudo_of("<div>x</div>", &sheets, "div", PseudoElement::Before).map(|s| s.display),
        Some(Display::Block)
    );
}

/// The grid properties `css` gives a `<p>`.
fn grid_of(css: &str) -> crate::computed::GridStyle {
    style_of("<p>x</p>", &[sheet(css)], "p").grid().clone()
}

#[test]
fn math_functions_compute_where_their_values_do() {
    use crate::computed::{TransformFunction, Translate};
    // M21.2: a math function is computed with the element's bases: a
    // value with no percentage left is a length, a number or an
    // integer, fitted to its property's range rather than dropped; one
    // with a percentage keeps its expression for layout.
    let of = |css: &str| {
        let sheets = [sheet(&format!(
            "div {{ font-size: 20px }} p {{ width: 7px; {css} }}"
        ))];
        style_of("<div><p>x</p></div>", &sheets, "p")
    };
    assert_eq!(of("width: calc(10px + 2em)").width, Size::Px(10.0 + 40.0));
    assert_eq!(of("width: calc(10px - 20px)").width, Size::Px(0.0));
    assert_eq!(of("width: calc(1px + 1)").width, Size::Px(7.0), "invalid");
    let Size::Calc(width) = of("width: calc(100% - 2em)").width else {
        panic!("an expression");
    };
    assert_eq!(width.resolve(200.0), 200.0 - 40.0);
    assert_eq!(width.resolve(10.0), 0.0, "never negative");
    assert_eq!(
        of("margin: calc(-10px) calc(1px + 2px)").margin,
        [
            LengthPercentageAuto::Px(-10.0),
            LengthPercentageAuto::Px(3.0),
            LengthPercentageAuto::Px(-10.0),
            LengthPercentageAuto::Px(3.0),
        ]
    );
    let s = of("padding: calc(50% * 2) calc(-10%)");
    assert_eq!(
        (&s.padding[TOP], &s.padding[RIGHT]),
        (
            &LengthPercentage::Percent(100.0),
            &LengthPercentage::Percent(0.0)
        )
    );
    assert_eq!(of("font-size: calc(50% + 2px)").font_size_px, 12.0);
    assert_eq!(of("font-size: calc(-1em)").font_size_px, 0.0);
    assert_eq!(of("z-index: calc(2.5)").z_index, Some(3));
    assert_eq!(of("z-index: calc(-2.5)").z_index, Some(-2));
    assert_eq!(of("z-index: calc(1px)").z_index, None, "invalid");
    assert_eq!(of("order: calc(infinity)").order, i32::MAX);
    assert_eq!(of("opacity: calc(100% / 4)").effects().opacity, 0.25);
    assert_eq!(of("opacity: calc(2)").effects().opacity, 1.0);
    // Percentages compared, as fractions of 1 (gap batch E).
    assert_eq!(of("opacity: min(50%, 0%)").effects().opacity, 0.0);
    assert_eq!(of("opacity: clamp(50%, 80%, 70%)").effects().opacity, 0.7);
    assert_eq!(of("opacity: calc(10% / 20%)").effects().opacity, 0.5);
    assert_eq!(of("border: calc(-1px) solid").border_width[TOP], 0.0);
    assert_eq!(of("letter-spacing: calc(1px - 3px)").letter_spacing, -2.0);
    assert_eq!(of("flex: calc(2) calc(-1) 5px").flex_shrink, 0.0);
    assert_eq!(
        of("width: calc(infinity * 1px)").width,
        Size::Px(MAX_LENGTH_PX)
    );
    assert!(matches!(
        of("vertical-align: calc(10% + 1px)").vertical_align,
        VerticalAlign::Calc(_)
    ));
    assert!(matches!(
        of("transform: translate(calc(50% - 1px))")
            .effects()
            .transform[..],
        [TransformFunction::Translate(
            LengthPercentage::Calc(_),
            _,
            _
        )]
    ));
    assert!(matches!(
        of("translate: calc(1px * 3) 2px").effects().translate,
        Some(Translate {
            x: LengthPercentage::Px(3.0),
            ..
        })
    ));
    assert_eq!(
        of("transform: rotate(calc(1turn / 4))").effects().transform,
        vec![TransformFunction::Rotate {
            x: 0.0,
            y: 0.0,
            z: 1.0,
            angle: 90.0
        }]
    );
    // A viewport unit inside one is a viewport unit used.
    let document = Document::from_node(&html::parse_document("<p>x</p>").expect("parses"));
    let sheets = [sheet("p { margin-left: calc(1px + 1vw) }")];
    let styles = cascade_document(&document, &sheets, &CascadeContext::default());
    assert!(styles.uses_viewport_units);
}

#[test]
fn track_lists_take_sizes_line_names_and_repetitions() {
    use crate::computed::{
        RepeatCount, TrackBreadth as B, TrackRepeat, TrackSection as S, TrackSize as T,
    };
    let columns = |value: &str| grid_of(&format!("p {{ grid-template-columns: {value} }}"));
    let names = |names: &[&str]| -> Vec<Arc<str>> { names.iter().map(|&n| Arc::from(n)).collect() };
    let px = |v: f32| T::Breadth(B::Fixed(LengthPercentage::Px(v)));
    assert_eq!(columns("none").template_columns, None);
    let list =
        columns("[a] 100px [b C] 1fr minmax(10%, max-content) fit-content(5em) auto min-content")
            .template_columns
            .expect("valid");
    assert_eq!(
        list.names,
        vec![
            names(&["a"]),
            names(&["b", "C"]),
            vec![],
            vec![],
            vec![],
            vec![],
            vec![]
        ]
    );
    assert_eq!(
        list.sections,
        vec![
            S::Track(px(100.0)),
            S::Track(T::Breadth(B::Flex(1.0))),
            S::Track(T::MinMax(
                B::Fixed(LengthPercentage::Percent(10.0)),
                B::MaxContent
            )),
            S::Track(T::FitContent(LengthPercentage::Px(80.0))),
            S::Track(T::AUTO),
            S::Track(T::Breadth(B::MinContent)),
        ]
    );
    // A repetition keeps its own names and count; layout repeats it.
    let list = columns("repeat(2, [x] 10px [y]) [z] 2em")
        .template_columns
        .expect("valid");
    assert_eq!(list.names, vec![vec![], names(&["z"]), vec![]]);
    assert_eq!(
        list.sections,
        vec![
            S::Repeat(TrackRepeat {
                count: RepeatCount::Count(2),
                names: vec![names(&["x"]), names(&["y"])],
                tracks: vec![px(10.0)],
            }),
            S::Track(px(32.0)),
        ]
    );
    // An automatic repetition among fixed sizes.
    let list = columns("10px repeat(auto-fill, minmax(100px, 1fr)) repeat(2, 5%)")
        .template_columns
        .expect("valid");
    assert_eq!(
        list.auto_repeat().map(|r| r.count),
        Some(RepeatCount::AutoFill)
    );
    let list = columns("repeat(auto-fit, minmax(auto, 10px))").template_columns;
    assert!(list.is_some(), "a fixed maximum makes a fixed size");
    // A count beyond a u32 is kept as the largest; layout limits it.
    let list = columns("repeat(99999999999, 1px)")
        .template_columns
        .expect("valid");
    assert!(matches!(
        &list.sections[0],
        S::Repeat(TrackRepeat {
            count: RepeatCount::Count(u32::MAX),
            ..
        })
    ));
    // Invalid: the declaration is dropped.
    for value in [
        "[a] [b] 10px",
        "[a]",
        "repeat(0, 10px)",
        "repeat(2.5, 10px)",
        "repeat(-1, 10px)",
        "repeat(2, repeat(2, 10px))",
        "repeat(2)",
        "repeat(2,)",
        "repeat(2, 10px",
        "repeat(auto-fill, 1fr)",
        "repeat(auto-fill, auto)",
        "repeat(auto-fit, minmax(min-content, 1fr))",
        "repeat(auto-fill, 10px) repeat(auto-fit, 10px)",
        "repeat(auto-fill, 10px) auto",
        "repeat(auto-fill, 10px) repeat(2, 1fr)",
        "minmax(1fr, 10px)",
        "minmax(10px)",
        "minmax(10px 20px)",
        "fit-content(auto)",
        "fit-content(1fr)",
        "-10px",
        "-1fr",
        "10px [a",
        "[span] 10px",
        "[auto] 10px",
        "[inherit] 10px",
        "[1] 10px",
        "subgrid",
        "calc(1fr)",
        "10px 'a'",
        "10 px",
        "none 10px",
    ] {
        assert_eq!(columns(value).template_columns, None, "{value}");
    }
}

#[test]
fn template_areas_are_rectangles_of_named_cells() {
    use crate::computed::NamedArea;
    let areas =
        |value: &str| grid_of(&format!("p {{ grid-template-areas: {value} }}")).template_areas;
    let area = |name: &str, rows: (u32, u32), columns: (u32, u32)| NamedArea {
        name: Arc::from(name),
        rows,
        columns,
    };
    let a = areas("\"head head\" \"nav main\" \"foot .\"").expect("valid");
    assert_eq!((a.rows, a.columns), (3, 2));
    assert_eq!(
        a.areas,
        vec![
            area("head", (0, 1), (0, 2)),
            area("nav", (1, 2), (0, 1)),
            area("main", (1, 2), (1, 2)),
            area("foot", (2, 3), (0, 1)),
        ]
    );
    // A run of dots is one null cell, and white space separates;
    // a name may start with a digit, and is kept as written.
    let a = areas("'a  ... B' '1st ...B'").expect("valid");
    assert_eq!((a.rows, a.columns), (2, 3));
    assert_eq!(
        a.areas,
        vec![
            area("a", (0, 1), (0, 1)),
            area("B", (0, 2), (2, 3)),
            area("1st", (1, 2), (0, 1)),
        ]
    );
    assert_eq!(areas("none"), None);
    for value in [
        "'a b' 'a'",
        "'a b a'",
        "'a b' 'b a'",
        "'a .' '. a'",
        "'a #'",
        "''",
        "'   '",
        "'a' none",
        "a",
        "'a' 10px",
    ] {
        assert_eq!(areas(value), None, "{value}");
    }
}

#[test]
fn grid_template_sets_the_rows_the_columns_and_the_areas() {
    use crate::computed::{TrackBreadth as B, TrackSection as S, TrackSize as T};
    let names = |names: &[&str]| -> Vec<Arc<str>> { names.iter().map(|&n| Arc::from(n)).collect() };
    let sizes = |list: &Option<crate::computed::TrackList>| -> Vec<S> {
        list.as_ref().expect("a list").sections.clone()
    };
    let fr = S::Track(T::Breadth(B::Flex(1.0)));
    let auto = S::Track(T::AUTO);
    let g = grid_of("p { grid-template: auto 1fr / auto 1fr auto }");
    assert_eq!(sizes(&g.template_rows), vec![auto.clone(), fr.clone()]);
    assert_eq!(
        sizes(&g.template_columns),
        vec![auto.clone(), fr.clone(), auto.clone()]
    );
    assert_eq!(g.template_areas, None);
    // The areas form (§7.4's example): the names after one row and
    // before the next are one line's.
    let g = grid_of(
        "p { grid-template: [header-top] 'a a a' [header-bottom]
                                 [main-top] 'b b b' 1fr [main-bottom]
                                 / auto 1fr auto }",
    );
    let rows = g.template_rows.as_ref().expect("rows");
    assert_eq!(
        rows.names,
        vec![
            names(&["header-top"]),
            names(&["header-bottom", "main-top"]),
            names(&["main-bottom"]),
        ]
    );
    assert_eq!(rows.sections, vec![auto.clone(), fr.clone()]);
    assert_eq!(sizes(&g.template_columns).len(), 3);
    let areas = g.template_areas.expect("areas");
    assert_eq!((areas.rows, areas.columns, areas.areas.len()), (2, 3, 2));
    let g = grid_of("p { grid-template: 'a' 'b' }");
    assert_eq!(sizes(&g.template_rows), vec![auto.clone(), auto.clone()]);
    assert_eq!(g.template_columns, None);
    // `none` resets all three.
    let s = style_of(
        "<p>x</p>",
        &[sheet(
            "p { grid-template-areas: 'a'; grid-template-columns: 1px; grid-template: none }",
        )],
        "p",
    );
    assert_eq!(s.grid, None);
    for value in [
        "'a' / repeat(2, 1px)",
        "1px 'a'",
        "auto 1fr",
        "'a' 'b' / 1px / 2px",
        "'a' [x] [y] [z] 'b'",
        "'a' repeat(2, 1px)",
        "'a b' 'c'",
        "/ 1px",
    ] {
        let g = grid_of(&format!("p {{ grid-template: {value} }}"));
        assert_eq!(g, crate::computed::GridStyle::default(), "{value}");
    }
}

#[test]
fn the_grid_shorthand_sets_a_template_or_a_flow() {
    use crate::computed::{GridAutoFlow, TrackBreadth as B, TrackSection as S, TrackSize as T};
    let fr = T::Breadth(B::Flex(1.0));
    let g =
        grid_of("p { grid-auto-flow: column; grid-auto-rows: 5px; grid: auto-flow 1fr / 100px }");
    assert_eq!(g.template_rows, None);
    assert_eq!(
        g.template_columns.expect("columns").sections,
        vec![S::Track(T::Breadth(B::Fixed(LengthPercentage::Px(100.0))))]
    );
    assert_eq!(g.auto_flow, GridAutoFlow::default());
    assert_eq!(
        (g.auto_rows, g.auto_columns),
        (vec![fr.clone()], vec![T::AUTO])
    );
    let g = grid_of("p { grid: none / auto-flow dense 1fr 2fr }");
    assert_eq!((&g.template_rows, &g.template_columns), (&None, &None));
    assert_eq!(
        g.auto_flow,
        GridAutoFlow {
            column: true,
            dense: true
        }
    );
    assert_eq!(g.auto_columns, vec![fr.clone(), T::Breadth(B::Flex(2.0))]);
    assert_eq!(g.auto_rows, vec![T::AUTO]);
    let g = grid_of("p { grid: dense auto-flow / 10px }");
    assert_eq!(
        g.auto_flow,
        GridAutoFlow {
            column: false,
            dense: true
        }
    );
    // A template resets the implicit properties.
    let g = grid_of("p { grid-auto-flow: column dense; grid: 'a' 10px / 20px }");
    assert_eq!(g.auto_flow, GridAutoFlow::default());
    assert!(g.template_areas.is_some());
    for value in [
        "auto-flow / auto-flow",
        "1fr auto-flow / 10px",
        "auto-flow 1fr dense / 10px",
        "auto-flow",
        "auto-flow dense dense / 1px",
        "10px / 20px / 30px",
        "auto-flow / repeat(2, 1px) auto-flow",
    ] {
        let g = grid_of(&format!("p {{ grid: {value} }}"));
        assert_eq!(g, crate::computed::GridStyle::default(), "{value}");
    }
    for (value, expected) in [
        ("row", (false, false)),
        ("column", (true, false)),
        ("dense", (false, true)),
        ("dense column", (true, true)),
    ] {
        let g = grid_of(&format!("p {{ grid-auto-flow: {value} }}"));
        assert_eq!((g.auto_flow.column, g.auto_flow.dense), expected, "{value}");
    }
    for value in ["row column", "dense dense", "auto-flow", "1px"] {
        let g = grid_of(&format!(
            "p {{ grid-auto-flow: column; grid-auto-flow: {value} }}"
        ));
        assert!(g.auto_flow.column, "{value}");
    }
    let g = grid_of("p { grid-auto-rows: 10px minmax(0, 1fr) }");
    assert_eq!(g.auto_rows.len(), 2);
    for value in ["repeat(2, 1px)", "[a] 1px", "none"] {
        let g = grid_of(&format!("p {{ grid-auto-rows: {value} }}"));
        assert_eq!(g.auto_rows, vec![T::AUTO], "{value}");
    }
}

#[test]
fn grid_lines_are_auto_names_numbers_and_spans() {
    use crate::computed::GridLine as L;
    let name = |n: &str| Some(Arc::<str>::from(n));
    let line = |value: &str| grid_of(&format!("p {{ grid-row-start: {value} }}")).row_start;
    for (value, expected) in [
        ("auto", L::Auto),
        ("foo", L::Ident(Arc::from("foo"))),
        ("Foo", L::Ident(Arc::from("Foo"))),
        ("3", L::Line(3, None)),
        ("-1", L::Line(-1, None)),
        ("2 foo", L::Line(2, name("foo"))),
        ("foo -2", L::Line(-2, name("foo"))),
        ("span 2", L::Span(2, None)),
        ("span foo", L::Span(1, name("foo"))),
        ("2 span", L::Span(2, None)),
        ("span foo 3", L::Span(3, name("foo"))),
        ("foo 3 span", L::Span(3, name("foo"))),
        ("99999999999", L::Line(i32::MAX, None)),
        // M21.2: math functions' integers, rounded.
        ("calc(1 + 1)", L::Line(2, None)),
        ("foo calc(-2.6)", L::Line(-3, name("foo"))),
        ("span calc(2.5)", L::Span(3, None)),
        ("min(4, 5) span", L::Span(4, None)),
    ] {
        assert_eq!(line(value), expected, "{value}");
    }
    for value in [
        "0",
        "0 foo",
        "span 0",
        "span -1",
        "span",
        "span span",
        "2 3",
        "foo bar",
        "2 span foo",
        "span auto",
        "auto 2",
        "1.5",
        "span 2 3",
        "inherit 2",
        "a b c d",
        "'a'",
        "calc(0.4)",
        "span calc(0)",
        "calc(1px)",
        "calc(1) calc(2)",
    ] {
        assert_eq!(line(value), L::Auto, "{value}");
    }
    let both = |css: &str| {
        let g = grid_of(css);
        (g.row_start, g.row_end, g.column_start, g.column_end)
    };
    let foo = || L::Ident(Arc::from("foo"));
    assert_eq!(
        both("p { grid-row: foo }"),
        (foo(), foo(), L::Auto, L::Auto)
    );
    assert_eq!(
        both("p { grid-row: 2 }"),
        (L::Line(2, None), L::Auto, L::Auto, L::Auto)
    );
    assert_eq!(
        both("p { grid-column: 1 / span 2 }"),
        (L::Auto, L::Auto, L::Line(1, None), L::Span(2, None))
    );
    assert_eq!(both("p { grid-area: foo }"), (foo(), foo(), foo(), foo()));
    assert_eq!(
        both("p { grid-area: 1 / 2 }"),
        (L::Line(1, None), L::Auto, L::Line(2, None), L::Auto)
    );
    let bar = || L::Ident(Arc::from("bar"));
    assert_eq!(
        both("p { grid-area: foo / bar }"),
        (foo(), foo(), bar(), bar())
    );
    assert_eq!(
        both("p { grid-area: 1 / 2 / 3 / 4 }"),
        (
            L::Line(1, None),
            L::Line(3, None),
            L::Line(2, None),
            L::Line(4, None)
        )
    );
    for css in [
        "p { grid-area: 1 / 2 / 3 / 4 / 5 }",
        "p { grid-row: 1 / }",
        "p { grid-row: / 2 }",
        "p { grid-column: 1 / 2 / 3 }",
        "p { grid-area: 0 }",
    ] {
        assert_eq!(both(css), (L::Auto, L::Auto, L::Auto, L::Auto), "{css}");
    }
}

#[test]
fn justify_items_and_justify_self_take_the_inline_axis_values() {
    use AlignPosition::*;
    let pos = |p, o| SelfAlignment::Position(p, o);
    let self_value = |value: &str| grid_of(&format!("p {{ justify-self: {value} }}")).justify_self;
    for (value, expected) in [
        ("auto", SelfAlignment::Auto),
        ("normal", SelfAlignment::Normal),
        ("stretch", SelfAlignment::Stretch),
        ("baseline", SelfAlignment::Baseline(BaselinePosition::First)),
        (
            "last baseline",
            SelfAlignment::Baseline(BaselinePosition::Last),
        ),
        ("safe left", pos(Left, OverflowAlign::Safe)),
        ("right", pos(Right, OverflowAlign::Default)),
        ("unsafe center", pos(Center, OverflowAlign::Unsafe)),
        ("self-start", pos(SelfStart, OverflowAlign::Default)),
        ("flex-end", pos(FlexEnd, OverflowAlign::Default)),
    ] {
        assert_eq!(self_value(value), expected, "{value}");
    }
    for value in [
        "legacy",
        "left right",
        "safe",
        "safe baseline",
        "space-between",
    ] {
        let g = grid_of(&format!("p {{ justify-self: end; justify-self: {value} }}"));
        assert_eq!(g.justify_self, pos(End, OverflowAlign::Default), "{value}");
    }
    let items = |value: &str| grid_of(&format!("p {{ justify-items: {value} }}")).justify_items;
    let legacy = |p| JustifyItems {
        value: pos(p, OverflowAlign::Default),
        legacy: true,
    };
    let plain = |value| JustifyItems {
        value,
        legacy: false,
    };
    for (value, expected) in [
        ("normal", JustifyItems::NORMAL),
        ("legacy", JustifyItems::NORMAL),
        ("legacy left", legacy(Left)),
        ("center legacy", legacy(Center)),
        ("right", plain(pos(Right, OverflowAlign::Default))),
        ("safe end", plain(pos(End, OverflowAlign::Safe))),
        ("stretch", plain(SelfAlignment::Stretch)),
    ] {
        assert_eq!(items(value), expected, "{value}");
    }
    for value in [
        "auto",
        "legacy auto",
        "legacy start",
        "legacy legacy",
        "legacy safe left",
    ] {
        let g = grid_of(&format!(
            "p {{ justify-items: end; justify-items: {value} }}"
        ));
        assert_eq!(
            g.justify_items,
            plain(pos(End, OverflowAlign::Default)),
            "{value}"
        );
    }
}

#[test]
fn a_legacy_justify_items_passes_to_the_children() {
    // css-align-3 §6.1: `legacy`, the initial value, is the parent's
    // value when that carries `legacy`; `normal` otherwise.
    use AlignPosition::*;
    let child = |css: &str| {
        style_of("<div><p>x</p></div>", &[sheet(css)], "p")
            .grid()
            .justify_items
    };
    let legacy = |p| JustifyItems {
        value: SelfAlignment::Position(p, OverflowAlign::Default),
        legacy: true,
    };
    assert_eq!(
        child("div { justify-items: legacy center }"),
        legacy(Center)
    );
    assert_eq!(child("div { justify-items: center }"), JustifyItems::NORMAL);
    assert_eq!(
        child("div { justify-items: legacy right } p { justify-items: legacy }"),
        legacy(Right)
    );
    assert_eq!(
        child("div { justify-items: legacy right } p { justify-items: initial }"),
        legacy(Right)
    );
    assert_eq!(
        child("div { justify-items: legacy right } p { justify-items: start }"),
        JustifyItems {
            value: SelfAlignment::Position(Start, OverflowAlign::Default),
            legacy: false
        }
    );
    assert_eq!(
        child("div { justify-items: center } p { justify-items: inherit }"),
        JustifyItems {
            value: SelfAlignment::Position(Center, OverflowAlign::Default),
            legacy: false
        }
    );
    assert_eq!(
        child("div { justify-items: legacy left } p { place-items: start legacy }"),
        legacy(Left)
    );
}

#[test]
fn the_grid_properties_take_the_css_wide_keywords_and_keep_no_initial_copy() {
    let child = |css: &str| style_of("<div><p>x</p></div>", &[sheet(css)], "p");
    let parent = "div { grid-template-columns: 10px; grid-row: 2 / 3; grid-auto-flow: dense;
                       justify-self: end }";
    let s = child(&format!(
        "{parent} p {{ grid-template-columns: inherit; grid-row: inherit;
                          grid-auto-flow: inherit; justify-self: inherit }}"
    ));
    let d = style_of("<div><p>x</p></div>", &[sheet(parent)], "div");
    assert_eq!(s.grid(), d.grid());
    // Back to initial values: no copy is kept.
    for css in [
        "p { grid-template-columns: 10px; grid-template-columns: initial }",
        "p { grid-area: 1 / 2; grid-area: unset }",
        "p { grid: 'a' / 10px; grid: initial }",
        "p { grid-row: auto; grid-column-end: auto; justify-self: auto }",
        "p { place-self: center; place-self: unset }",
        "p { grid-auto-rows: 1px; grid-auto-rows: auto }",
    ] {
        assert_eq!(child(css).grid, None, "{css}");
    }
    // `inherit` on a shorthand takes every longhand of it.
    let s = child("div { grid: 'a' 10px / 20px } p { grid-template: inherit }");
    assert!(s.grid().template_areas.is_some() && s.grid().template_columns.is_some());
}

#[test]
fn the_legacy_gap_names_are_the_gap_properties() {
    // css-align-3 §8.3 (M18).
    let p = |css: &str| style_of("<p>x</p>", &[sheet(css)], "p");
    let s = p("p { grid-gap: 1px 2px }");
    assert_eq!(
        (s.row_gap, s.column_gap),
        (
            Some(LengthPercentage::Px(1.0)),
            Some(LengthPercentage::Px(2.0))
        )
    );
    let s = p("p { grid-row-gap: 3px; grid-column-gap: 4% }");
    assert_eq!(
        (s.row_gap, s.column_gap),
        (
            Some(LengthPercentage::Px(3.0)),
            Some(LengthPercentage::Percent(4.0))
        )
    );
    // One property under two names: the later declaration wins.
    let s = p("p { grid-gap: 5px; row-gap: 6px }");
    assert_eq!(s.row_gap, Some(LengthPercentage::Px(6.0)));
}

#[test]
fn the_effects_properties_cascade_behind_one_pointer() {
    // M19: the transform, opacity and will-change properties, none
    // inherited, land in `effects`; an element that sets none has
    // no pointer at all.
    use crate::computed::{
        BackfaceVisibility, TransformBox, TransformFunction, TransformStyle, WillChange,
    };
    let html = "<div><p>x</p></div>";
    let s = style_of(
        html,
        &[sheet(
            "div { transform: translate(10px, 20%) rotate(45deg); transform-origin: left top;
                       transform-box: content-box; translate: 1px 2px 3px; rotate: y 90deg;
                       scale: 2; transform-style: preserve-3d; perspective: 800px;
                       perspective-origin: right 10px bottom 20px; backface-visibility: hidden;
                       opacity: 150%; will-change: transform, opacity, contents }",
        )],
        "div",
    );
    let e = s.effects();
    assert_eq!(
        e.transform,
        vec![
            TransformFunction::Translate(
                LengthPercentage::Px(10.0),
                LengthPercentage::Percent(20.0),
                0.0
            ),
            TransformFunction::Rotate {
                x: 0.0,
                y: 0.0,
                z: 1.0,
                angle: 45.0
            },
        ]
    );
    let zero = LengthPercentage::Percent(0.0);
    assert_eq!(
        (&e.transform_origin.x, &e.transform_origin.y),
        (&zero, &zero)
    );
    assert_eq!(e.transform_box, TransformBox::ContentBox);
    assert_eq!(
        e.translate.clone().map(|t| (t.x, t.y, t.z)),
        Some((LengthPercentage::Px(1.0), LengthPercentage::Px(2.0), 3.0))
    );
    assert_eq!(
        e.rotate.map(|r| (r.x, r.y, r.z, r.angle)),
        Some((0.0, 1.0, 0.0, 90.0))
    );
    assert_eq!(e.scale, Some([2.0, 2.0, 1.0]));
    assert_eq!(e.transform_style, TransformStyle::Preserve3d);
    assert_eq!(e.perspective, Some(800.0));
    assert_eq!(
        (
            e.perspective_origin.x.clone(),
            e.perspective_origin.y.clone()
        ),
        (
            LengthPercentage::sum(100.0, -10.0),
            LengthPercentage::sum(100.0, -20.0)
        )
    );
    assert_eq!(e.backface_visibility, BackfaceVisibility::Hidden);
    assert_eq!(e.opacity, 1.0, "clamped");
    assert_eq!(
        e.will_change,
        WillChange::TRANSFORM
            .with(WillChange::OPACITY)
            .with(WillChange::CONTENTS)
    );
    assert!(e.is_stacking_context() && e.contains_all_descendants());
    // Nothing is inherited.
    let child = style_of(
        html,
        &[sheet(
            "div { transform: scale(2); opacity: 0.5; will-change: transform }",
        )],
        "p",
    );
    assert_eq!(child.effects, None);
    assert!(!child.effects().is_stacking_context());
    // The `-webkit-` names are the properties.
    let s = style_of(
        html,
        &[sheet(
            "p { -webkit-transform: scale(2); -webkit-transform-origin: 0 0;
                     -webkit-transform-style: preserve-3d; -webkit-perspective: 1px;
                     -webkit-perspective-origin: 0 0; -webkit-backface-visibility: hidden }",
        )],
        "p",
    );
    let e = s.effects();
    assert_eq!(e.transform, vec![TransformFunction::Scale(2.0, 2.0, 1.0)]);
    // `0` is a length, where `left` was a percentage.
    assert_eq!(e.transform_origin.x, LengthPercentage::Px(0.0));
    assert_eq!(e.transform_style, TransformStyle::Preserve3d);
    assert_eq!(e.perspective, Some(1.0));
    assert_eq!(e.perspective_origin.y, LengthPercentage::Px(0.0));
    assert_eq!(e.backface_visibility, BackfaceVisibility::Hidden);
    // A later invalid declaration leaves the earlier value.
    let s = style_of(
        html,
        &[sheet(
            "p { opacity: 0.25; opacity: 1px; transform: scale(2); transform: bogus(1) }",
        )],
        "p",
    );
    assert_eq!(s.effects().opacity, 0.25);
    assert_eq!(s.effects().transform.len(), 1);
}

#[test]
fn the_effects_properties_take_the_css_wide_keywords_and_keep_no_initial_copy() {
    let child = |css: &str| style_of("<div><p>x</p></div>", &[sheet(css)], "p");
    let parent = "div { transform: rotate(10deg); transform-origin: 1px 2px; opacity: 0.5;
                       will-change: scroll-position; perspective: 100px; rotate: 30deg }";
    let s = child(&format!(
        "{parent} p {{ transform: inherit; transform-origin: inherit; opacity: inherit;
                          will-change: inherit; perspective: inherit; rotate: inherit }}"
    ));
    let d = style_of("<div><p>x</p></div>", &[sheet(parent)], "div");
    assert_eq!(s.effects(), d.effects());
    // `unset` is `initial` for every one of them.
    let s = child(&format!(
        "{parent} p {{ transform: unset; opacity: unset; will-change: unset }}"
    ));
    assert_eq!(s.effects, None);
    // Back to initial values: no copy is kept.
    for css in [
        "p { transform: scale(2); transform: initial }",
        "p { opacity: 0.5; opacity: 1 }",
        "p { will-change: transform; will-change: auto }",
        "p { translate: 1px; translate: none; perspective: 1px; perspective: none }",
        "p { transform-origin: 50% 50%; transform-box: view-box; scale: none }",
        "p { opacity: 2 }",
    ] {
        assert_eq!(child(css).effects, None, "{css}");
    }
    let s = child("p { opacity: 0.5; transform: initial }");
    assert_eq!(s.effects().opacity, 0.5);
}

/// The color of the first `p` of `html` under `media`, `sources` its
/// sheets in order.
fn color_in(html: &str, sources: &[&str], media: Media) -> Color {
    let document = Document::from_node(&html::parse_document(html).expect("never fails"));
    let sheets: Vec<css::Stylesheet> = sources.iter().map(|source| sheet(source)).collect();
    let context = CascadeContext {
        viewport_width: media.width,
        viewport_height: media.height,
        media,
        ..CascadeContext::default()
    };
    cascade_document(&document, &sheets, &context)
        .get(first(&document, "p"))
        .expect("styled")
        .color
}

fn print(width: f32, height: f32) -> Media {
    Media {
        media_type: crate::MediaType::Print,
        ..Media::screen(width, height)
    }
}

const RED: Color = Color::rgb8(255, 0, 0);
const GREEN: Color = Color::rgb8(0, 128, 0);
const BLUE: Color = Color::rgb8(0, 0, 255);

#[test]
fn media_blocks_apply_where_their_lists_hold() {
    let source = "p { color: red }
            @media (min-width: 600px) { p { color: blue } }
            @media print { p { color: green } }
            @media screen { @media (max-width: 300px) { p { color: green } } }
            @media print { @media (max-width: 300px) { p { color: black } } }";
    let at = |media| color_in("<p>x</p>", &[source], media);
    assert_eq!(at(Media::screen(800.0, 600.0)), BLUE);
    assert_eq!(at(Media::screen(500.0, 600.0)), RED);
    assert_eq!(at(print(800.0, 600.0)), GREEN);
    // Nested: every list around a rule must hold.
    assert_eq!(at(Media::screen(200.0, 600.0)), GREEN);
    assert_eq!(at(print(200.0, 600.0)), Color::rgb8(0, 0, 0));
    // A list that does not parse is `not all`; an empty one holds.
    let lists = "@media screen and { p { color: red } } @media { p { color: blue } }";
    assert_eq!(
        color_in("<p>x</p>", &[lists], Media::screen(1.0, 1.0)),
        BLUE
    );
    // A group rule nested in a style rule (CSS Nesting 1) applies its
    // declarations to the parent's elements where its list holds.
    let nested = "p { color: blue; @media all { color: red } }";
    assert_eq!(color_in("<p>x</p>", &[nested], Media::default()), RED);
    let nested = "p { color: blue; @media print { color: red } }";
    assert_eq!(color_in("<p>x</p>", &[nested], Media::default()), BLUE);
}

#[test]
fn supports_blocks_are_decided_by_what_the_cascade_takes() {
    let at = |source: &str| color_in("<p>x</p>", &[source], Media::default());
    assert_eq!(at("@supports (display: grid) { p { color: blue } }"), BLUE);
    assert_eq!(
        at("p { color: blue } @supports (display: nonsense) { p { color: red } }"),
        BLUE
    );
    assert_eq!(
        at("@supports not (display: nonsense) { p { color: blue } }"),
        BLUE
    );
    assert_eq!(
        at("@supports selector(p > a) and (color: red) { p { color: blue } }"),
        BLUE
    );
    assert_eq!(
        at("p { color: blue } @supports selector(:is(:foo)) { p { color: red } }"),
        BLUE
    );
    // A condition that does not parse drops the rule and its block.
    assert_eq!(
        at("p { color: blue } @supports (a: b) or (c: d) and (e: f) { p { color: red } }"),
        BLUE
    );
    assert_eq!(
        at("p { color: blue } @supports display: grid { p { color: red } }"),
        BLUE
    );
    // Inside `@media`, and `@media` inside it.
    assert_eq!(
        at("@media all { @supports (color: red) { @media all { p { color: blue } } } }"),
        BLUE
    );
    // `@container` and `@scope` are passed over with their rules.
    assert_eq!(
        at(
            "p { color: blue } @container (width > 0) { p { color: red } }\
                @scope (p) { p { color: red } }"
        ),
        BLUE
    );
}

#[test]
fn nested_rules_and_scopes_match_as_desugared() {
    let html = "<div class=a><p id=x class=c>x</p></div><p class=c>y</p>";
    let at = |source: &str| color_in(html, &[source], Media::default());
    // D71: `&` the parent's selectors, implicit before a relative or
    // `&`-less selector, with the parent's specificity.
    assert_eq!(at(".a { .c { color: blue } }"), BLUE);
    assert_eq!(at(".a { > .c { color: blue } }"), BLUE);
    assert_eq!(at(".c { .a > & { color: blue } }"), BLUE);
    assert_eq!(at(".z { .c { color: blue } }"), Color::BLACK);
    assert_eq!(
        at("#x { color: blue } .a { #x.c { color: red } }"),
        RED,
        "`:is(.a) #x.c` outweighs `#x`"
    );
    // Declarations after a nested rule come after it.
    assert_eq!(at(".c { & { color: red } color: blue }"), BLUE);
    // A group rule nested applies its rules where its list holds.
    assert_eq!(at(".c { @media print { color: red } }"), Color::BLACK);
    // `@scope`: within the root, not past a limit, the nearer root
    // winning at equal specificity whatever the order.
    assert_eq!(at("@scope (.a) { .c { color: blue } }"), BLUE);
    assert_eq!(
        at("@scope (.a) to (.c) { .c { color: blue } }"),
        Color::BLACK
    );
    assert_eq!(
        at("@scope (div) { .c { color: blue } } @scope (body) { .c { color: red } }"),
        BLUE
    );
    assert_eq!(
        at("@scope (body) { .c { color: red } } @scope (div) { .c { color: blue } }"),
        BLUE
    );
    assert_eq!(
        at("@scope (div) { .c { color: red } } body .c { color: blue }"),
        BLUE,
        "specificity before proximity"
    );
    // Selecting the root takes `:scope`.
    assert_eq!(at("@scope (.c) { .c { color: red } }"), Color::BLACK);
    assert_eq!(at("@scope (.c) { :scope { color: blue } }"), BLUE);
}

/// The value of the custom property `name` on the first element
/// `selector` matches in `html` styled by `source`, with `registered`
/// a script's registrations.
fn custom_value(
    html: &str,
    source: &str,
    registered: Vec<PropertyRegistration>,
    selector: &str,
    name: &str,
) -> Option<String> {
    let document = Document::from_node(&html::parse_document(html).expect("never fails"));
    let sheets = Stylesheets::new(vec![sheet(source)]).with_registered(registered);
    let styles = sheets.cascade(&document, &CascadeContext::default());
    let list = parse_selector_list(&css::tokenize(selector)).expect("valid selector");
    let element = document
        .subtree(document.root())
        .find(|&id| matches_selector(&document, id, &list.0[0]))
        .expect("matched");
    crate::serialize::computed_value(styles.get(element).expect("styled"), name)
}

#[test]
fn registered_properties_compute_by_their_syntax() {
    let length = |inherits| {
        crate::property::register_property("--l", "<length>", inherits, Some("1in")).expect("valid")
    };
    let html = "<div id=a style='font-size: 10px'><p id=b></p></div>";
    // D73: its initial value, computed, where nothing declares it.
    assert_eq!(
        custom_value(html, "", vec![length(false)], "p", "--l").as_deref(),
        Some("96px")
    );
    // Computed by its syntax against the element's font.
    assert_eq!(
        custom_value(html, "#a { --l: 3em }", vec![length(true)], "#a", "--l").as_deref(),
        Some("30px")
    );
    // Inherited as computed, or not inherited at all.
    assert_eq!(
        custom_value(html, "#a { --l: 3em }", vec![length(true)], "p", "--l").as_deref(),
        Some("30px")
    );
    assert_eq!(
        custom_value(html, "#a { --l: 3em }", vec![length(false)], "p", "--l").as_deref(),
        Some("96px")
    );
    // A value not of its syntax is invalid at computed-value time.
    assert_eq!(
        custom_value(html, "#a { --l: red }", vec![length(false)], "#a", "--l").as_deref(),
        Some("96px")
    );
    // An `@property` rule registers it too, a script's registration
    // winning over it.
    let rule = "@property --l { syntax: '<color>'; inherits: false; initial-value: red }";
    assert_eq!(
        custom_value(html, rule, Vec::new(), "p", "--l").as_deref(),
        Some("rgb(255, 0, 0)")
    );
    assert_eq!(
        custom_value(html, rule, vec![length(false)], "p", "--l").as_deref(),
        Some("96px")
    );
    // A colour's `currentcolor` is the element's colour.
    let color =
        crate::property::register_property("--c", "<color>", false, Some("red")).expect("valid");
    assert_eq!(
        custom_value(
            html,
            "#a { color: blue; --c: currentcolor }",
            vec![color],
            "#a",
            "--c"
        )
        .as_deref(),
        Some("rgb(0, 0, 255)")
    );
    // `var()` substitutes the computed value.
    assert_eq!(
        custom_value(
            html,
            "#a { --l: 2em; --u: var(--l) }",
            vec![length(false)],
            "#a",
            "--u"
        )
        .as_deref(),
        Some("20px")
    );
}

#[test]
fn revert_rolls_back_to_the_user_agents_declarations() {
    // D73: an author's `revert` takes the user agent's value, the
    // author's other declarations however strong passed over.
    let style = |source: &str, selector: &str| {
        style_of(
            "<div id=d class=c>d</div><h1 id=h>h</h1><p id=p>p</p>",
            &[sheet(source)],
            selector,
        )
    };
    let div = style("#d.c { display: revert } div { display: inline }", "div");
    assert_eq!(div.display, Display::Block);
    let div = style(
        "div { display: inline !important } #d { display: revert !important }",
        "div",
    );
    assert_eq!(div.display, Display::Block, "the important ones too");
    let div = style("#d.c { display: inline } div { display: revert }", "div");
    assert_eq!(
        div.display,
        Display::Inline,
        "a weaker keyword is no winner"
    );
    // Every longhand of a shorthand, and of `all`.
    let h1 = style("h1 { margin: 0; margin: revert }", "h1");
    assert_eq!(h1.margin, style("", "h1").margin);
    assert_ne!(
        style("", "h1").margin,
        style("h1 { margin: 0 }", "h1").margin
    );
    let h1 = style("h1 { margin: 0; display: inline; all: revert }", "h1");
    assert_eq!(
        (h1.margin.clone(), h1.display),
        (style("", "h1").margin, Display::Block)
    );
    // The font size, with its own pass, and `color`, with its own.
    let h1 = style(
        "h1 { font-size: 10px; color: red } h1 { font-size: revert; color: revert }",
        "h1",
    );
    assert_eq!(h1.font_size_px, 32.0);
    assert_eq!(h1.color, Color::BLACK);
    // In the user agent's origin, nothing is below: `unset`.
    let p = style(
        "p { color: red; text-align: right } p { text-align: revert }",
        "p",
    );
    assert_eq!(p.text_align, ComputedStyle::default().text_align);
    // A custom property rolls back too, to none declared.
    let p = style("p { --x: 1 } p { --x: revert }", "p");
    assert!(p.custom.as_ref().is_none_or(|m| m.get("--x").is_none()));
}

#[test]
fn revert_layer_rolls_back_to_the_layer_below() {
    let at = |source: &str| color_in("<p id=x class=c>x</p>", &[source], Media::default());
    // D73: to the layer before, the unlayered declarations being the
    // last layer.
    assert_eq!(
        at("@layer a, b; @layer a { p { color: blue } } @layer b { #x { color: revert-layer } }"),
        BLUE
    );
    assert_eq!(
        at("@layer a { p { color: blue } } #x.c { color: red } p { color: revert-layer }"),
        RED,
        "the unlayered declarations' own are one layer: the stronger one wins"
    );
    assert_eq!(
        at("@layer a { p { color: blue } } #x.c { color: revert-layer } p { color: red }"),
        BLUE,
        "the keyword the strongest: it rolls back past the weaker ones of its layer"
    );
    assert_eq!(
        at("@layer a { p { color: blue } } #x.c { color: revert-layer }"),
        BLUE
    );
    // `revert-rule`: to the rules below its own in the cascade's order.
    assert_eq!(
        at("p { color: blue } p { color: red; color: revert-rule }"),
        BLUE
    );
    assert_eq!(
        at("#x { color: red; color: revert-rule } .c { color: blue } p { color: red }"),
        BLUE,
        "the rule below by specificity, not by the order written"
    );
    // Past the first layer, to the user agent's.
    assert_eq!(
        at("@layer a { p { color: red; color: revert-layer } }"),
        Color::BLACK
    );
    // Among important declarations, the layer below is the next in
    // their order, the normal declarations below every one.
    assert_eq!(
        at(
            "@layer a, b; @layer a { p { color: revert-layer !important } } \
                @layer b { p { color: green !important } } p { color: blue }"
        ),
        GREEN
    );
    assert_eq!(
        at("@layer a { p { color: revert-layer !important } } p { color: blue }"),
        BLUE
    );
    // A custom property, and a value substituted to one.
    let p = style_of(
        "<p>x</p>",
        &[sheet(
            "@layer a { p { --x: 1 } } p { --x: 2; --x: revert-layer }",
        )],
        "p",
    );
    assert_eq!(
        p.custom
            .as_ref()
            .and_then(|m| m.get("--x"))
            .map(|v| v.to_vec()),
        Some(css::tokenize("1"))
    );
    assert_eq!(
        at("@layer a { p { color: blue } } p { --k: revert-layer; color: var(--k) }"),
        Color::BLACK,
        "a custom property rolled back to none: `var()` of it invalid, `color` unset"
    );
    assert_eq!(
        at("@layer a { p { color: blue } } p { color: var(--none, revert-layer) }"),
        BLUE,
        "a fallback substituted"
    );
}

#[test]
fn layers_order_normal_declarations_and_reverse_important_ones() {
    let at = |source: &str| color_in("<p id=x class=c>x</p>", &[source], Media::default());
    // Later layers win, whatever the specificity or the order.
    assert_eq!(
        at("@layer a, b; @layer b { p { color: blue } } @layer a { #x { color: red } }"),
        BLUE
    );
    // Rules in no layer win over every layer.
    assert_eq!(
        at("p { color: blue } @layer a { #x.c { color: red } }"),
        BLUE
    );
    // Among important declarations the order is reversed: the first
    // layer wins, and rules in no layer lose.
    assert_eq!(
        at("@layer a { p { color: blue !important } }\
                @layer b { #x { color: red !important } }\
                #x.c { color: red !important }"),
        BLUE
    );
    // A layer's own rules come after the layers inside it.
    assert_eq!(
        at("@layer a { p { color: blue } @layer x { #x { color: red } } }"),
        BLUE
    );
    assert_eq!(
        at("@layer a { p { color: red !important } @layer x { p { color: blue !important } } }"),
        BLUE
    );
    // A dotted name is a layer inside a layer; the order is that of
    // the first naming.
    assert_eq!(
        at("@layer a.x { #x { color: red } } @layer a { p { color: blue } }"),
        BLUE
    );
    assert_eq!(
        at("@layer a.y, a.x; @layer a.x { p { color: blue } } @layer a.y { #x { color: red } }"),
        BLUE
    );
    assert_eq!(
        at("@layer a { @layer x { p { color: red } } } @layer a.x { p { color: blue } }"),
        BLUE,
        "`a.x` names the layer `x` inside `a`"
    );
    // Anonymous layers are each their own, in order.
    assert_eq!(
        at("@layer { #x { color: red } } @layer { p { color: blue } }"),
        BLUE
    );
    // Names are case-sensitive.
    assert_eq!(
        at("@layer A, a; @layer a { p { color: blue } } @layer A { #x { color: red } }"),
        BLUE
    );
    // The inline style is above every layer, normal and important.
    let inline = color_in(
        "<p style='color: blue'>x</p>",
        &["@layer a { p { color: red } }"],
        Media::default(),
    );
    assert_eq!(inline, BLUE);
    let inline = color_in(
        "<p style='color: blue !important'>x</p>",
        &["@layer a { p { color: red !important } }"],
        Media::default(),
    );
    assert_eq!(inline, BLUE);
    // A layered author rule still beats the UA sheet.
    let link = color_in(
        "<p><a href=x>x</a></p>",
        &["@layer a { p { color: blue } }"],
        Media::default(),
    );
    assert_eq!(link, BLUE);
}

#[test]
fn a_statement_in_one_sheet_orders_the_layers_of_the_next() {
    let sheets = [
        "@layer base, theme;",
        "@layer theme { p { color: blue } } @layer base { #x { color: red } }",
    ];
    assert_eq!(color_in("<p id=x>x</p>", &sheets, Media::default()), BLUE);
    let reversed = ["@layer theme, base;", sheets[1]];
    assert_eq!(color_in("<p id=x>x</p>", &reversed, Media::default()), RED);
}

#[test]
fn a_layer_named_only_where_the_media_does_not_hold_takes_no_place() {
    // Cascade 5 §6.4.3: the statement inside `@media print` orders
    // `b` before `a` on paper alone.
    let source = "@media print { @layer b; }
            @layer a { p { color: red } } @layer b { p { color: blue } }";
    assert_eq!(color_in("<p>x</p>", &[source], Media::default()), BLUE);
    assert_eq!(color_in("<p>x</p>", &[source], print(800.0, 600.0)), RED);
    // The web-platform-tests' (layer-media-query.html, C3).
    let source = "@media (max-width: 300px) { @layer B, A; }
            @media (min-width: 500px) { @layer A, B; }
            @layer A { p { color: red } } @layer B { p { color: green } }";
    assert_eq!(
        color_in("<p>x</p>", &[source], Media::screen(300.0, 300.0)),
        RED
    );
    assert_eq!(
        color_in("<p>x</p>", &[source], Media::screen(500.0, 300.0)),
        GREEN
    );
    // Inside a false `@supports`, never.
    let source = "@supports (nonsense: 1) { @layer b; }
            @layer a { p { color: red } } @layer b { p { color: blue } }";
    assert_eq!(color_in("<p>x</p>", &[source], Media::default()), BLUE);
}

#[test]
fn an_invalid_layer_rule_is_dropped_with_its_block() {
    let at = |source: &str| color_in("<p>x</p>", &[source], Media::default());
    for bad in [
        "@layer initial { p { color: red } }",
        "@layer a.revert-layer { p { color: red } }",
        "@layer a b { p { color: red } }",
        "@layer a, b { p { color: red } }",
        "@layer a. { p { color: red } }",
        "@layer .a { p { color: red } }",
        "@layer a .b { p { color: red } }",
        "@layer 1 { p { color: red } }",
        // The web-platform-tests' (layer-rule-invalid-name.html).
        "@layer 123 { p { color: red } }",
        "@layer foo.123 { p { color: red } }",
        "@layer - { p { color: red } }",
    ] {
        assert_eq!(at(&format!("p {{ color: blue }} {bad}")), BLUE, "{bad}");
    }
    // A statement with one bad name names none of them. The draft
    // reserves the CSS-wide keywords, which the reference browser
    // takes as names.
    assert_eq!(
        at("@layer b, unset; @layer a { #x, p { color: blue } } @layer b { p { color: red } }"),
        RED,
        "`b` is not ordered first"
    );
}

#[test]
fn styles_keep_the_answers_that_chose_their_rules() {
    let document = Document::from_node(&html::parse_document("<p>x</p>").expect("never fails"));
    let sheets = Stylesheets::new(vec![sheet(
        "@media (min-width: 600px) { p { color: blue } } @media print { p { color: red } }",
    )]);
    let wide = Media::screen(800.0, 600.0);
    let context = CascadeContext {
        media: wide,
        ..CascadeContext::default()
    };
    let mut styles = sheets.cascade(&document, &context);
    assert!(!sheets.media_changed(&styles, &wide));
    assert!(!sheets.media_changed(&styles, &Media::screen(1000.0, 10.0)));
    assert!(sheets.media_changed(&styles, &Media::screen(500.0, 600.0)));
    assert!(sheets.media_changed(&styles, &print(800.0, 600.0)));
    // A restyle under other answers is a full cascade.
    let narrow = CascadeContext {
        media: Media::screen(500.0, 600.0),
        ..CascadeContext::default()
    };
    let restyle = sheets.restyle(&document, &narrow, &mut styles, &[]);
    assert!(restyle.full);
    assert!(!sheets.media_changed(&styles, &Media::screen(500.0, 600.0)));
    let p = first(&document, "p");
    assert_eq!(styles.get(p).expect("styled").color, Color::rgb8(0, 0, 0));
    let restyle = sheets.restyle(&document, &narrow, &mut styles, &[]);
    assert!(!restyle.full, "the same answers: nothing to do");
}
#[test]
fn the_break_properties_and_their_legacy_names_cascade() {
    use crate::computed::{BreakBetween, BreakInside, PrintColorAdjust};
    let sheets = [sheet(
        "div { break-before: page; break-after: avoid-page; break-inside: avoid;
                   orphans: 3; widows: 4; -webkit-print-color-adjust: exact }
             p { page-break-before: always; page-break-after: left; page-break-inside: avoid }
             span { orphans: inherit; widows: initial; print-color-adjust: unset;
                    break-before: inherit }
             b { page-break-before: recto; break-after: always; orphans: 0 }
             i { break-before: page; break-before: initial }",
    )];
    let html = "<div><p>x</p><span>s</span><b>b</b><i>i</i></div>";
    let div = style_of(html, &sheets, "div");
    let f = div.fragmentation();
    assert_eq!(f.break_before, BreakBetween::Page);
    assert_eq!(f.break_after, BreakBetween::AvoidPage);
    assert_eq!(f.break_inside, BreakInside::Avoid);
    assert_eq!((f.orphans, f.widows), (3, 4));
    assert_eq!(f.print_color_adjust, PrintColorAdjust::Exact);
    // The legacy names, `always` being `page`; the inherited ones
    // from the div.
    let p = style_of(html, &sheets, "p");
    let f = p.fragmentation();
    assert_eq!(f.break_before, BreakBetween::Page);
    assert_eq!(f.break_after, BreakBetween::Left);
    assert_eq!(f.break_inside, BreakInside::Avoid);
    assert_eq!((f.orphans, f.widows), (3, 4));
    assert_eq!(f.print_color_adjust, PrintColorAdjust::Exact);
    // `inherit` takes even a property that is not inherited; `unset`
    // of an inherited one is `inherit`.
    let span = style_of(html, &sheets, "span");
    let f = span.fragmentation();
    assert_eq!(f.break_before, BreakBetween::Page);
    assert_eq!((f.orphans, f.widows), (3, 2));
    assert_eq!(f.print_color_adjust, PrintColorAdjust::Exact);
    // Values the properties do not take are dropped.
    let b = style_of(html, &sheets, "b");
    assert_eq!(b.fragmentation().break_before, BreakBetween::Auto);
    assert_eq!(b.fragmentation().break_after, BreakBetween::Auto);
    assert_eq!(b.fragmentation().orphans, 3);
    // Set back to the initial values, the style keeps no copy of
    // them but what it inherits.
    let html = "<i>i</i>";
    assert_eq!(style_of(html, &sheets, "i").fragmentation, None);
    for (name, value) in [
        ("break-before", "region"),
        ("break-inside", "avoid-column"),
        ("page-break-after", "always"),
        ("orphans", "1"),
        ("widows", "10"),
        ("print-color-adjust", "economy"),
        ("-webkit-print-color-adjust", "exact"),
    ] {
        assert!(supports(name, &css::tokenize(value)), "{name}: {value}");
    }
    assert!(!supports("break-before", &css::tokenize("always")));
    assert!(!supports("orphans", &css::tokenize("0")));
}
#[test]
fn page_rules_cascade_for_each_page() {
    use crate::page::{Orientation, PagePosition, PageSize};
    let print = |width, height| Media {
        media_type: crate::MediaType::Print,
        ..Media::screen(width, height)
    };
    let px = LengthPercentageAuto::Px;
    let first = PagePosition {
        first: true,
        ..PagePosition::default()
    };
    let left = PagePosition {
        left: true,
        ..PagePosition::default()
    };
    let right = PagePosition::default();
    let style = |source: &str, media: Media, at: PagePosition| {
        Stylesheets::new(vec![sheet(source)]).page_style(&media, 16.0, at)
    };
    let paper = print(816.0, 1056.0);

    // Nothing said: the print's own.
    let none = style("p { color: red }", paper, first);
    assert_eq!(none.size, PageSize::Auto);
    assert_eq!(none.margin, <[Option<LengthPercentageAuto>; 4]>::default());

    let source = "@page { size: A4; margin: 1in }
            @page :left { margin-left: 2in; margin-right: 10% }
            @page :first { margin-top: 3em; size: letter landscape }
            @page :right:first { margin-bottom: auto }
            @page cover { margin: 0 }";
    let s = style(source, paper, first);
    assert_eq!(
        s.size,
        PageSize::Exact {
            width: 1056.0,
            height: 816.0
        }
    );
    assert_eq!(
        s.margin,
        [
            Some(px(48.0)),
            Some(px(96.0)),
            Some(LengthPercentageAuto::Auto),
            Some(px(96.0))
        ]
    );
    let s = style(source, paper, left);
    let (width, height) = s.size.resolve((0.0, 0.0));
    assert!(
        (width - 793.7).abs() < 0.1 && (height - 1122.5).abs() < 0.1,
        "A4"
    );
    assert_eq!(
        s.margin,
        [
            Some(px(96.0)),
            Some(LengthPercentageAuto::Percent(10.0)),
            Some(px(96.0)),
            Some(px(192.0))
        ]
    );
    assert_eq!(
        style(source, paper, right).margin,
        std::array::from_fn(|_| Some(px(96.0)))
    );

    // Specificity over order; importance over specificity; layers.
    let s = style(
        "@page :first { margin-top: 1px } @page { margin-top: 2px }",
        paper,
        first,
    );
    assert_eq!(s.margin[TOP], Some(px(1.0)));
    let s = style(
        "@page { margin-top: 2px !important } @page :first { margin-top: 1px }",
        paper,
        first,
    );
    assert_eq!(s.margin[TOP], Some(px(2.0)));
    let s = style(
        "@layer a, b; @layer b { @page { margin-top: 2px } } @layer a { @page :first { margin-top: 1px } }",
        paper,
        first,
    );
    assert_eq!(
        s.margin[TOP],
        Some(px(2.0)),
        "a later layer wins whatever the specificity"
    );
    let s = style(
        "@layer a { @page { margin-top: 1px } } @page { margin-top: 2px }",
        paper,
        first,
    );
    assert_eq!(s.margin[TOP], Some(px(2.0)));

    // Inside `@media`, by the medium.
    let source = "@page { size: portrait } @media print and (min-width: 800px) { @page { size: landscape } }";
    assert_eq!(
        style(source, paper, right).size,
        PageSize::Oriented(Orientation::Landscape)
    );
    assert_eq!(
        style(source, print(500.0, 800.0), right).size,
        PageSize::Oriented(Orientation::Portrait)
    );
    assert_eq!(
        style(source, Media::screen(1000.0, 800.0), right).size,
        PageSize::Oriented(Orientation::Portrait)
    );

    // Values the descriptors do not take are dropped; a CSS-wide
    // keyword leaves them to the print.
    for bad in [
        "10%",
        "a0",
        "a4 a4",
        "landscape portrait",
        "auto landscape",
        "-1cm",
        "1px 2px 3px",
        "10cm portrait",
    ] {
        let s = style(
            &format!("@page {{ size: 5in }} @page {{ size: {bad} }}"),
            paper,
            right,
        );
        assert_eq!(
            s.size,
            PageSize::Exact {
                width: 480.0,
                height: 480.0
            },
            "{bad}"
        );
    }
    let s = style(
        "@page { size: 4in 6in; margin: 1in } @page { size: initial; margin-left: inherit }",
        paper,
        right,
    );
    assert_eq!(s.size, PageSize::Auto);
    assert_eq!(
        s.margin,
        [Some(px(96.0)), Some(px(96.0)), Some(px(96.0)), None]
    );
    assert_eq!(
        style("@page { size: 2em 1rem }", paper, right).size,
        PageSize::Exact {
            width: 32.0,
            height: 16.0
        }
    );
    assert_eq!(
        style("@page { size: landscape JIS-B5 }", paper, right)
            .size
            .resolve((0.0, 0.0))
            .1
            .round(),
        688.0
    );
    // A rule whose selectors do not parse is dropped; the page-margin
    // boxes inside a rule are passed over.
    let s = style(
        "@page :nth(1) { margin: 0 } @page { margin: 1px; @top-left { content: 'x'; margin: 9px } }",
        paper,
        first,
    );
    assert_eq!(s.margin, std::array::from_fn(|_| Some(px(1.0))));
}

/// The style of the first `p` in `html` with `css` as its one sheet.
fn p_with(html: &str, css: &str) -> ComputedStyle {
    style_of(html, &[sheet(css)], "p")
}

#[test]
fn the_scroll_snap_properties_parse_and_serialize() {
    let value = |css: &str, name: &str| {
        let document = Document::from_node(&html::parse_document("<p>x</p>").unwrap());
        let styles = cascade_document(&document, &[sheet(css)], &CascadeContext::default());
        crate::serialize::computed_value(styles.get(first(&document, "p")).unwrap(), name).unwrap()
    };
    for (written, name, computed) in [
        ("", "scroll-snap-type", "none"),
        (
            "scroll-snap-type: Y Mandatory",
            "scroll-snap-type",
            "y mandatory",
        ),
        (
            "scroll-snap-type: both proximity",
            "scroll-snap-type",
            "both",
        ),
        ("scroll-snap-type: inline", "scroll-snap-type", "inline"),
        ("", "scroll-snap-align", "none"),
        ("scroll-snap-align: start", "scroll-snap-align", "start"),
        ("scroll-snap-align: end end", "scroll-snap-align", "end"),
        (
            "scroll-snap-align: center start",
            "scroll-snap-align",
            "center start",
        ),
        ("", "scroll-snap-stop", "normal"),
        ("scroll-snap-stop: ALWAYS", "scroll-snap-stop", "always"),
        // Scroll Snap 2's, as the reference browser takes them.
        ("scroll-snap-type: pair", "scroll-snap-type", "pair"),
        (
            "scroll-snap-type: pair mandatory",
            "scroll-snap-type",
            "pair mandatory",
        ),
        ("", "scroll-initial-target", "none"),
        (
            "scroll-initial-target: Nearest",
            "scroll-initial-target",
            "nearest",
        ),
    ] {
        assert_eq!(
            value(&format!("p {{ {written} }}"), name),
            computed,
            "{written}"
        );
    }
    for (name, invalid) in [
        ("scroll-snap-type", "mandatory"),
        ("scroll-snap-type", "none mandatory"),
        ("scroll-snap-type", "x y"),
        ("scroll-snap-align", "start start start"),
        ("scroll-snap-align", "left"),
        ("scroll-snap-stop", "none"),
        ("scroll-snap-stop", "before"),
        ("scroll-snap-type", "both pair"),
        ("scroll-snap-type", "pair x"),
        ("scroll-initial-target", "auto"),
        ("scroll-initial-target", "nearest none"),
    ] {
        assert!(
            !supports(name, &css::tokenize(invalid)),
            "{name}: {invalid}"
        );
    }
    // Not inherited.
    let document = Document::from_node(&html::parse_document("<div><p>x</p></div>").unwrap());
    let styles = cascade_document(
        &document,
        &[sheet(
            "div { scroll-snap-type: y; scroll-snap-align: start;
                       scroll-initial-target: nearest }",
        )],
        &CascadeContext::default(),
    );
    let p = styles.get(first(&document, "p")).unwrap();
    assert_eq!(p.effects().scroll_snap_type, ScrollSnapType::NONE);
    assert_eq!(p.effects().scroll_snap_align, [SnapAlign::None; 2]);
    assert!(!p.effects().scroll_initial_target);
}

#[test]
fn scroll_margin_and_scroll_padding_are_four_sides_each() {
    let p = p_with(
        "<p>x</p>",
        "p { font-size: 10px; scroll-margin: 1px 2em; scroll-padding: 5% auto 3px;              scroll-margin-left: 4px }",
    );
    assert_eq!(p.effects().scroll_margin, [1.0, 20.0, 1.0, 4.0]);
    assert_eq!(
        p.effects().scroll_padding,
        [
            LengthPercentageAuto::Percent(5.0),
            LengthPercentageAuto::Auto,
            LengthPercentageAuto::Px(3.0),
            LengthPercentageAuto::Auto
        ]
    );
    assert!(!supports("scroll-padding", &css::tokenize("-1px")));
    assert!(!supports("scroll-margin", &css::tokenize("10%")));
    let value = |name: &str| crate::serialize::computed_value(&p, name);
    assert_eq!(value("scroll-margin-right").as_deref(), Some("20px"));
    assert_eq!(value("scroll-padding-top").as_deref(), Some("5%"));
}

#[test]
fn all_sets_every_longhand_but_direction_and_unicode_bidi() {
    let p = p_with(
        "<div style='color: blue; width: 10px; font-size: 20px'><p dir=rtl>x</p></div>",
        "p { color: red; width: 5px; font-size: 8px; all: inherit; height: 3px }",
    );
    assert_eq!(p.color, Color::rgb8(0, 0, 255));
    assert_eq!(p.width, Size::Px(10.0));
    assert_eq!(p.font_size_px, 20.0);
    assert_eq!(p.height, Size::Px(3.0));
    assert_eq!(p.direction, Direction::Rtl);
    let p = p_with(
        "<p>x</p>",
        "p { all: initial; color: green; display: block }",
    );
    assert_eq!(p.color, Color::rgb8(0, 128, 0));
    assert_eq!(p.display, Display::Block);
    let p = p_with("<p>x</p>", "p { margin: 3px; all: initial }");
    assert_eq!(p.margin[LEFT], LengthPercentageAuto::Px(0.0));
    assert!(supports("all", &css::tokenize("unset")));
    assert!(!supports("all", &css::tokenize("red")));
}

#[test]
fn custom_properties_are_substituted_into_properties() {
    // M21.1: declared, inherited, substituted.
    let p = p_with(
        "<div><p>x</p></div>",
        ":root { --main: #008000; --gap: 4px } div { --pad: var(--gap) 2px } \
             p { color: var(--main); padding: var(--pad); margin-left: calc(var(--gap) * 2) }",
    );
    assert_eq!(p.color, Color::rgb8(0, 128, 0));
    assert_eq!(p.padding, [4.0, 2.0, 4.0, 2.0].map(LengthPercentage::Px));
    assert_eq!(p.margin[LEFT], LengthPercentageAuto::Px(8.0));
    assert_eq!(
        p.custom_property("--pad"),
        Some(css::tokenize("4px 2px").as_slice())
    );
    assert_eq!(p.custom_property("--nope"), None);
    // Names are case-sensitive, values kept as written.
    let p = p_with(
        "<p>x</p>",
        "p { --Color: red; --color: #00f; color: var(--color) }",
    );
    assert_eq!(p.color, Color::rgb8(0, 0, 255));
    // An inline style's custom properties, and its var().
    let p = p_with(
        "<div style='--w: 30px'><p style='width: var(--w)'>x</p></div>",
        "",
    );
    assert_eq!(p.width, Size::Px(30.0));
    // `font-size` substitutes before the lengths that read it.
    let p = p_with(
        "<div style='font-size: 10px'><p>x</p></div>",
        "p { --size: 2em; font-size: var(--size); --w: 3em; width: var(--w) }",
    );
    assert_eq!(p.font_size_px, 20.0);
    assert_eq!(p.width, Size::Px(60.0));
    // Environment variables.
    let p = p_with(
        "<p>x</p>",
        "p { width: env(safe-area-inset-left, 5px); height: env(nope, 7px) }",
    );
    assert_eq!((p.width, p.height), (Size::Px(0.0), Size::Px(7.0)));
}

#[test]
fn a_value_invalid_once_substituted_is_unset() {
    // Values 5's example: not the red the declaration beat, but the
    // initial transparent.
    let p = p_with(
        "<p>x</p>",
        ":root { --not-a-color: 20px } p { background-color: red } \
             p { background-color: var(--not-a-color) }",
    );
    assert_eq!(p.background_color, Color::TRANSPARENT);
    // An inherited property takes the parent's value.
    let p = p_with(
        "<div><p>x</p></div>",
        "div { color: #008000; font-size: 12px } \
             p { color: red; color: var(--missing); font-size: 30px; font-size: var(--missing) }",
    );
    assert_eq!(p.color, Color::rgb8(0, 128, 0));
    assert_eq!(p.font_size_px, 12.0);
    // Substitution is of tokens: `20` and `px` are two.
    let p = p_with(
        "<p>x</p>",
        "p { --gap: 20; width: 5px; width: var(--gap)px; height: calc(var(--gap) * 1px) }",
    );
    assert_eq!((p.width, p.height), (Size::Auto, Size::Px(20.0)));
    // A substitution function invalid by its grammar makes the
    // declaration invalid when it is parsed: the one before stands.
    let p = p_with(
        "<p>x</p>",
        "p { width: 5px; width: var(--a, !); height: 6px; height: var() }",
    );
    assert_eq!((p.width, p.height), (Size::Px(5.0), Size::Px(6.0)));
    // A CSS-wide keyword substituted is that keyword.
    let p = p_with(
        "<div style='color: #00f'><p>x</p></div>",
        "p { color: red; color: var(--nope, initial) }",
    );
    assert_eq!(p.color, Color::BLACK);
    let p = p_with(
        "<div style='width: 50px'><p>x</p></div>",
        "p { width: var(--nope, inherit) }",
    );
    assert_eq!(p.width, Size::Px(50.0));
    // A property the engine does not know is passed over.
    let p = p_with("<p>x</p>", "p { --c: red; bogus: var(--c) }");
    assert_eq!(p.color, Color::BLACK);
}

#[test]
fn a_shorthand_substitutes_whole_and_its_longhands_after_it_win() {
    let p = p_with(
        "<p>x</p>",
        "p { --m: 1px 2px; margin: var(--m); --b: 3px solid; border: var(--b) #00f }",
    );
    assert_eq!(p.margin, [1.0, 2.0, 1.0, 2.0].map(LengthPercentageAuto::Px));
    assert_eq!(p.border_width, [3.0; 4]);
    assert_eq!(p.border_style, [BorderStyle::Solid; 4]);
    assert_eq!(p.border_color, [Color::rgb8(0, 0, 255); 4]);
    // Invalid, it leaves every longhand unset; a longhand written
    // after it still wins.
    let p = p_with(
        "<p>x</p>",
        "p { margin: 9px; margin: var(--bad); margin-left: 5px }",
    );
    assert_eq!(p.margin, [0.0, 0.0, 0.0, 5.0].map(LengthPercentageAuto::Px));
    // Two values substituted with no white space between them are
    // two, as the reference browser has them.
    let p = p_with(
        "<p>x</p>",
        "p { --a: 1px; --b: 2px; margin: var(--a)var(--b) }",
    );
    assert_eq!(p.margin, [1.0, 2.0, 1.0, 2.0].map(LengthPercentageAuto::Px));
    // As are two values a comment parts, and a hash after a keyword.
    let p = p_with(
        "<p>x</p>",
        "p { margin: 1px/**/2px; border: 1px solid#00f }",
    );
    assert_eq!(p.margin, [1.0, 2.0, 1.0, 2.0].map(LengthPercentageAuto::Px));
    assert_eq!(p.border_color, [Color::rgb8(0, 0, 255); 4]);
    // An alias substitutes as its property.
    let p = p_with(
        "<p>x</p>",
        "p { --o: 2; -webkit-order: var(--o); --g: 1fr 2fr; display: grid; \
             grid-template-columns: var(--g) }",
    );
    assert_eq!(p.order, 2);
    assert_eq!(
        p.grid().template_columns.as_ref().map(|t| t.sections.len()),
        Some(2)
    );
}

#[test]
fn custom_properties_apply_to_every_pseudo_element() {
    // Variables 1's tests of ::first-line and ::first-letter: the
    // custom properties apply, and the properties they substitute
    // into as the pseudo-element takes them.
    let sheets = [sheet(
        "p::first-line { --c: #00f; color: var(--c); --pos: absolute; position: var(--pos) } \
             p::first-letter { --m: 7px; margin-left: var(--m) } \
             p { --t: 'hi' } p::before { content: var(--t) ' there' }",
    )];
    let html = "<p>x</p>";
    let line = pseudo_of(html, &sheets, "p", PseudoElement::FirstLine).expect("styled");
    assert_eq!(line.color, Color::rgb8(0, 0, 255));
    assert_eq!(line.position, Position::Static);
    assert_eq!(
        line.custom_property("--c"),
        Some(css::tokenize("#00f").as_slice())
    );
    let letter = pseudo_of(html, &sheets, "p", PseudoElement::FirstLetter).expect("styled");
    assert_eq!(letter.margin[LEFT], LengthPercentageAuto::Px(7.0));
    let before = pseudo_of(html, &sheets, "p", PseudoElement::Before).expect("styled");
    assert_eq!(
        before.content,
        Content::Items(Arc::from([
            ContentItem::Text("hi".into()),
            ContentItem::Text(" there".into())
        ]))
    );
}

#[test]
fn custom_properties_cascade_as_declarations_do() {
    // Importance, layers, and the last valid declaration of a name.
    let p = p_with(
        "<p id=p>x</p>",
        "@layer base { p { --c: #f00 !important } } \
             #p { --c: #0f0 } p { --c: #00f !important; --d: 1px; --d: !; color: var(--c); \
             width: var(--d) }",
    );
    assert_eq!(p.color, Color::rgb8(255, 0, 0));
    assert_eq!(p.width, Size::Px(1.0));
    // A cycle makes its properties guaranteed-invalid, a fallback in
    // it notwithstanding, and their users take their own fallbacks.
    let p = p_with(
        "<p>x</p>",
        "p { --a: var(--b, 1px); --b: var(--a, 2px); width: var(--a, 3px); \
             height: var(--b) }",
    );
    assert_eq!((p.width, p.height), (Size::Px(3.0), Size::Auto));
    // `@supports` takes custom properties.
    let p = p_with(
        "<p>x</p>",
        "@supports (--a: b) and (color: var(--x)) { p { color: #0f0 } }",
    );
    assert_eq!(p.color, Color::rgb8(0, 255, 0));
}

#[test]
fn a_set_on_every_element_is_computed_once() {
    // Declared on `*`, the same declarations are the parent's, and
    // the parent's map is shared, not computed again.
    let html = "<div><section><p>x</p></section></div>";
    let document = Document::from_node(&html::parse_document(html).expect("never fails"));
    let sheets = [sheet("* { --a: 1; --b: var(--a) var(--a) } p { --c: 2 }")];
    let styles = cascade_document(&document, &sheets, &CascadeContext::default());
    let custom = |tag| {
        styles
            .get(first(&document, tag))
            .unwrap()
            .custom
            .clone()
            .unwrap()
    };
    assert!(Arc::ptr_eq(&custom("div"), &custom("section")));
    assert!(Arc::ptr_eq(&custom("html"), &custom("div")));
    assert!(!Arc::ptr_eq(&custom("section"), &custom("p")));
    assert_eq!(custom("p").len(), 3);
    // An element that declares none shares its parent's too.
    let document =
        Document::from_node(&html::parse_document("<div><p>x</p></div>").expect("never fails"));
    let sheets = [sheet("div { --a: 1 }")];
    let styles = cascade_document(&document, &sheets, &CascadeContext::default());
    let custom = |tag| {
        styles
            .get(first(&document, tag))
            .unwrap()
            .custom
            .clone()
            .unwrap()
    };
    assert!(Arc::ptr_eq(&custom("div"), &custom("p")));
    assert_eq!(styles.get(first(&document, "html")).unwrap().custom, None);
}

#[test]
fn the_bytes_count_a_style_elements_share_once() {
    // M35.5: a hundred paragraphs of one style hold it once.
    let bytes = |count: usize| {
        let html = "<p>x</p>".repeat(count);
        let document = Document::from_node(&html::parse_document(&html).expect("never fails"));
        let sheets = [sheet("p { color: red }")];
        cascade_document(&document, &sheets, &CascadeContext::default()).heap_bytes()
    };
    let more = bytes(100) - bytes(2);
    assert!(
        more < 98 * std::mem::size_of::<ComputedStyle>() / 4,
        "{more}"
    );
}

#[test]
fn attr_substitutes_into_any_property() {
    // M21.5: by its type, ASCII case-insensitively by name.
    let p = p_with(
        "<p data-w=10 data-c=#00f data-len='calc(1px + 3px)' TITLE=x>x</p>",
        "p { width: attr(DATA-W px); color: attr(data-c type(<color>), red); \
             height: attr(data-len type(<length>)); margin-left: attr(nope px, 3px); \
             --t: attr(title) }",
    );
    assert_eq!((&p.width, &p.height), (&Size::Px(10.0), &Size::Px(4.0)));
    assert_eq!(p.color, Color::rgb8(0, 0, 255));
    assert_eq!(p.margin[LEFT], LengthPercentageAuto::Px(3.0));
    assert_eq!(
        p.custom_property("--t"),
        Some(css::tokenize("'x'").as_slice())
    );
    // A value its property does not take: invalid at computed-value
    // time. A first argument that is no name and type: invalid where
    // it is parsed, the declaration before it standing.
    let p = p_with(
        "<p data-w=abc>x</p>",
        "p { width: 5px; width: attr(data-w px); height: 6px; height: attr(data-w &, 3px) }",
    );
    assert_eq!((p.width, p.height), (Size::Auto, Size::Px(6.0)));
    // A pseudo-element reads its originating element's attributes.
    let sheets = [sheet(
        "p::first-letter { margin-left: attr(data-m px) } \
             p::before { content: attr(data-t) ' ' attr(data-m) }",
    )];
    let html = "<p data-m=7 data-t=hi>x</p>";
    let letter = pseudo_of(html, &sheets, "p", PseudoElement::FirstLetter).expect("styled");
    assert_eq!(letter.margin[LEFT], LengthPercentageAuto::Px(7.0));
    let before = pseudo_of(html, &sheets, "p", PseudoElement::Before).expect("styled");
    assert_eq!(
        before.content,
        Content::Items(Arc::from([
            ContentItem::Text("hi".into()),
            ContentItem::Text(" ".into()),
            ContentItem::Text("7".into()),
        ]))
    );
    // Through a custom property, each element its own.
    let p = p_with(
        "<div data-a=1><p data-a=2>x</p></div>",
        "* { --a: attr(data-a type(<number>), 0) } p { width: calc(var(--a) * 1px) }",
    );
    assert_eq!(p.width, Size::Px(2.0));
}

#[test]
fn the_counter_properties_parse() {
    // Lists 3 §4 (M21.4).
    use crate::computed::{CounterChange, CounterReset};
    let reset = |name: &str, reversed: bool, value: Option<i32>| CounterReset {
        name: Arc::from(name),
        reversed,
        value,
    };
    let change = |name: &str, value: i32| CounterChange {
        name: Arc::from(name),
        value,
    };
    let p = p_with(
        "<p>x</p>",
        "p { counter-reset: a b 3 reversed(c) reversed( d ) -2 a 7 E calc(2.5); \
             counter-increment: a b -1 a; counter-set: x y 99999999999 }",
    );
    let lists = p.lists();
    assert_eq!(
        lists.counter_reset,
        [
            reset("b", false, Some(3)),
            reset("c", true, None),
            reset("d", true, Some(-2)),
            reset("a", false, Some(7)),
            reset("E", false, Some(3)),
        ]
    );
    assert_eq!(
        lists.counter_increment,
        [change("a", 1), change("b", -1), change("a", 1)]
    );
    assert_eq!(lists.counter_set, [change("x", 0), change("y", i32::MAX)]);
    // `none`, and the initial values, keep no copy.
    let p = p_with(
        "<p>x</p>",
        "p { counter-reset: a } p { counter-reset: NONE; counter-increment: none }",
    );
    assert_eq!(p.lists, None);
    // Not inherited; `inherit` takes the parent's.
    let p = p_with(
        "<div><p>x</p></div>",
        "div { counter-increment: a 2 } p { counter-set: inherit }",
    );
    assert_eq!(p.lists().counter_increment, []);
    assert_eq!(p.lists().counter_set, []);
    let p = p_with(
        "<div><p>x</p></div>",
        "div { counter-increment: a 2 } p { counter-increment: inherit }",
    );
    assert_eq!(p.lists().counter_increment, [change("a", 2)]);
    // What is not a list of names and integers drops the declaration.
    for bad in [
        "none a",
        "a none",
        "1",
        "a 1 2",
        "'a'",
        "inherit a",
        "reversed(a)",
        "a 1.5",
        "a 1px",
        "default",
    ] {
        let p = p_with(
            "<p>x</p>",
            &format!("p {{ counter-increment: z 5 }} p {{ counter-increment: {bad} }}"),
        );
        assert_eq!(p.lists().counter_increment, [change("z", 5)], "{bad}");
    }
    for bad in [
        "reversed()",
        "reversed(none)",
        "reversed(a b)",
        "reversed(1)",
        "none none",
    ] {
        let p = p_with(
            "<p>x</p>",
            &format!("p {{ counter-reset: z }} p {{ counter-reset: {bad} }}"),
        );
        assert_eq!(
            p.lists().counter_reset,
            [reset("z", false, Some(0))],
            "{bad}"
        );
    }
}

#[test]
fn custom_properties_are_supported() {
    for (name, value) in [
        ("--a", ""),
        ("--a", "anything { at all }"),
        ("--a", "initial"),
        ("--a", "revert"),
        ("--a", "revert-layer"),
        ("margin", "revert"),
        ("--A", "var(--b, var(--c))"),
        ("color", "var(--a)"),
        ("margin", "var(--a) 1px"),
        ("-webkit-order", "var(--a)"),
        ("color", "env(safe-area-inset-top, red)"),
    ] {
        assert!(supports(name, &css::tokenize(value)), "{name}: {value}");
    }
    for (name, value) in [
        ("--", "a"),
        ("--a", "!"),
        ("--a", ")"),
        ("bogus", "revert"),
        ("color", "var(--a, !)"),
        ("color", "var()"),
        ("bogus", "var(--a)"),
    ] {
        assert!(!supports(name, &css::tokenize(value)), "{name}: {value}");
    }
}

#[test]
fn display_contents_and_the_elements_it_makes_none_of() {
    let sheets = [sheet(
        "html, div, img, input, svg, span { display: contents }",
    )];
    let html = "<div id=d><img><input><svg><g></g></svg><span><b>x</b></span></div>";
    let display = |selector: &str| style_of(html, &sheets, selector).display;
    assert_eq!(display("html"), Display::Block, "the root's is block");
    assert_eq!(display("#d"), Display::Contents);
    assert_eq!(display("span"), Display::Contents);
    assert_eq!(display("img"), Display::None);
    assert_eq!(display("input"), Display::None);
    assert_eq!(display("svg"), Display::None, "an outer svg");
    // Its children are a grid's items where its parent is a grid.
    let sheets = [sheet("#g { display: grid } span { display: contents }")];
    let html = "<div id=g><span><b>x</b></span></div><p><span><i>y</i></span></p>";
    assert_eq!(style_of(html, &sheets, "b").display, Display::Block);
    assert_eq!(style_of(html, &sheets, "i").display, Display::Inline);
    assert_eq!(
        style_of(html, &sheets, "#g span").display,
        Display::Contents
    );
}

#[test]
fn math_is_mathmls_and_its_elements_take_their_layouts() {
    use crate::computed::MathElement;
    let sheets = [sheet(
        "div, mrow { display: block math } p { display: math }",
    )];
    let html = "<div></div><p></p><math><mrow></mrow>\
                    <msub><mi>x</mi><mn>2</mn></msub>\
                    <mfrac linethickness=2px><mn>1</mn><mn>3</mn></mfrac>\
                    <mspace width=10px height=1em depth=2px></mspace>\
                    <semantics><mi>a</mi><annotation>b</annotation><mi>c</mi></semantics></math>";
    let of = |selector: &str| style_of(html, &sheets, selector);
    assert_eq!(of("div").display, Display::Block);
    assert_eq!(of("p").display, Display::Inline);
    assert_eq!(of("mrow").display, Display::BlockMath);
    assert_eq!(of("math").display, Display::Math);
    assert_eq!(of("msub").text().math, MathElement::Sub);
    assert_eq!(of("mrow").text().math, MathElement::Row);
    assert_eq!(of("div").text().math, MathElement::None);
    assert_eq!(
        of("mfrac").text().math,
        MathElement::Fraction {
            thickness: Some(2.0)
        }
    );
    let space = of("mspace");
    assert_eq!(
        space.text().math,
        MathElement::Space {
            height: 16.0,
            depth: 2.0
        }
    );
    assert_eq!(space.width, Size::Px(10.0));
    // A script inherits a smaller font, compact; its base does not.
    let script = of("msub > mn");
    assert!((script.font_size_px - 16.0 * 0.71).abs() < 0.01);
    assert_eq!(
        script.text().math_style,
        crate::computed::MathStyle::Compact
    );
    assert_eq!(of("msub > mi").font_size_px, 16.0);
    // In a formula set inline, a fraction's parts too.
    assert!((of("mfrac > mn").font_size_px - 16.0 * 0.71).abs() < 0.01);
    // `semantics` shows its first child alone.
    assert_eq!(of("semantics > mi").display, Display::BlockMath);
    assert_eq!(
        of("semantics > mi + annotation + mi").display,
        Display::None
    );
}

#[test]
fn ruby_takes_its_displays_and_its_properties() {
    let html = "<ruby>a<rt>b</rt><rp>(</rp></ruby>";
    let sheets = [sheet("ruby { ruby-position: under; ruby-align: start }")];
    let of = |selector: &str| style_of(html, &sheets, selector);
    assert_eq!(of("ruby").display, Display::Ruby);
    assert_eq!(of("rp").display, Display::None);
    let rt = of("rt");
    assert_eq!(rt.display, Display::RubyText);
    assert_eq!(
        rt.text().ruby_position,
        crate::computed::RubyPosition::Under
    );
    assert_eq!(rt.text().ruby_align, crate::computed::RubyAlign::Start);
    assert_eq!(rt.font_size_px, 8.0);
    let p = p_with("<p>x</p>", "p { display: ruby; float: left }");
    assert_eq!(p.display, Display::BlockRuby, "blockified");
    let p = p_with("<p>x</p>", "p { display: ruby-text; position: absolute }");
    assert_eq!(p.display, Display::Block);
    let p = p_with("<p>x</p>", "p { display: run-in }");
    assert_eq!(p.display, Display::Block, "run-in is not taken");
}

#[test]
fn list_item_takes_its_block_forms() {
    // css-display-3 §2.4, M21.6.
    for value in [
        "list-item",
        "LIST-ITEM",
        "block list-item",
        "list-item block",
        "flow list-item",
        "list-item flow block",
        "flow-root list-item",
    ] {
        let p = p_with("<p>x</p>", &format!("p {{ display: {value} }}"));
        assert_eq!(p.display, Display::ListItem, "{value}");
    }
    for value in [
        "list-item list-item",
        "block flow",
        "list-item 2",
        "list-item table",
    ] {
        let p = p_with("<p>x</p>", &format!("p {{ display: {value} }}"));
        assert_eq!(p.display, Display::Block, "{value}");
    }
    // Its inline forms (D77), a flow root among them.
    for value in ["inline list-item", "list-item flow inline"] {
        let p = p_with("<p>x</p>", &format!("p {{ display: {value} }}"));
        assert_eq!((p.display, p.flow_root), (Display::InlineListItem, false));
    }
    let p = p_with("<p>x</p>", "p { display: list-item inline flow-root }");
    assert_eq!((p.display, p.flow_root), (Display::InlineListItem, true));
    // A floated list item stays one.
    let p = p_with("<p>x</p>", "p { display: list-item; float: left }");
    assert_eq!(p.display, Display::ListItem);
}

#[test]
fn the_list_properties_parse_and_inherit() {
    use crate::computed::{ListStylePosition, ListStyleType};
    let style = |name: &str| ListStyleType::Style(Arc::from(name));
    let of = |declarations: &str| {
        let p = p_with("<div><p>x</p></div>", &format!("div {{ {declarations} }}"));
        let lists = p.lists();
        (
            lists.list_style_type.clone(),
            lists.list_style_position,
            lists.list_style_image.clone(),
        )
    };
    let url = |u: &str| {
        Some(crate::computed::Image::Url {
            url: Arc::from(u),
            resolution: 1.0,
        })
    };
    let outside = ListStylePosition::Outside;
    let inside = ListStylePosition::Inside;
    assert_eq!(of(""), (style("disc"), outside, None));
    assert_eq!(
        of("list-style-type: Upper-Roman"),
        (style("upper-roman"), outside, None)
    );
    assert_eq!(
        of("list-style-type: My-Own"),
        (style("My-Own"), outside, None)
    );
    assert_eq!(
        of("list-style-type: '-> '"),
        (ListStyleType::String(Arc::from("-> ")), outside, None)
    );
    assert_eq!(
        of("list-style-type: none; list-style-position: inside"),
        (ListStyleType::None, inside, None)
    );
    assert_eq!(
        of("list-style-image: url(a.png)"),
        (style("disc"), outside, url("a.png"))
    );
    // The shorthand, and its `none` (§3.6).
    assert_eq!(
        of("list-style: square inside"),
        (style("square"), inside, None)
    );
    assert_eq!(of("list-style: none"), (ListStyleType::None, outside, None));
    assert_eq!(
        of("list-style: none url(b)"),
        (ListStyleType::None, outside, url("b"))
    );
    assert_eq!(
        of("list-style: none decimal"),
        (style("decimal"), outside, None)
    );
    assert_eq!(
        of("list-style: none none inside"),
        (ListStyleType::None, inside, None)
    );
    assert_eq!(
        of("list-style-type: square; list-style: inside"),
        (style("disc"), inside, None)
    );
    for bad in [
        "none none none",
        "none decimal url(c)",
        "inside outside",
        "decimal square",
        "url(a) url(b)",
        "symbols(cyclic '*')",
        "1",
    ] {
        assert_eq!(
            of(&format!("list-style: circle; list-style: {bad}")),
            (style("circle"), outside, None),
            "{bad}"
        );
    }
    // Inherited, all three, and not the counter properties.
    let p = p_with(
        "<div><p>x</p></div>",
        "div { list-style: circle inside url(x); counter-reset: c }",
    );
    assert_eq!(p.lists().list_style_type, style("circle"));
    assert_eq!(p.lists().list_style_position, inside);
    assert!(p.lists().counter_reset.is_empty());
}

#[test]
fn a_list_items_marker_takes_the_properties_that_apply_to_it() {
    let sheets = [sheet(
        "li::marker { color: #f00; font-size: 20px; margin-left: 9px; content: 'x';
                 text-transform: uppercase; display: block; --m: 1; line-height: 30px;
                 word-break: break-all }
             p::marker { color: #f00 }",
    )];
    let marker = pseudo_of("<ol><li>a</li></ol>", &sheets, "li", PseudoElement::Marker)
        .expect("a list item has a marker");
    assert_eq!(marker.color, Color::rgb8(255, 0, 0));
    assert_eq!(marker.font_size_px, 20.0);
    assert_eq!(marker.content, items(&[text("x")]));
    assert_eq!(marker.text_transform, TextTransform::Uppercase);
    assert!(marker.custom_property("--m").is_some());
    assert_eq!(
        marker.font().line_height,
        crate::computed::LineHeight::Px(30.0)
    );
    assert_eq!(marker.word_break, crate::computed::WordBreak::BreakAll);
    // Not the box's properties; an outside marker is an inline block
    // whatever its rule says.
    assert_eq!(marker.margin[LEFT], LengthPercentageAuto::Px(0.0));
    assert_eq!(marker.display, Display::InlineBlock);
    // Unstyled, it inherits the list item's, with the user agent's
    // rule; its `content` stays `normal`.
    let marker = pseudo_of(
        "<ul><li style='color: #00f; text-transform: uppercase'>a</li></ul>",
        &[],
        "li",
        PseudoElement::Marker,
    )
    .expect("a list item has a marker");
    assert_eq!(marker.color, Color::rgb8(0, 0, 255));
    assert_eq!(marker.content, Content::Normal);
    assert_eq!(marker.text_transform, TextTransform::None);
    assert_eq!(marker.white_space, WhiteSpace::PRE);
    // An isolate of tabular figures, not indented nor aligned as its
    // list item's text; inline when inside.
    let marker = pseudo_of(
        "<ol style='text-indent: 5px; text-align: center'>\
             <li style='list-style-position: inside'>a</li></ol>",
        &[],
        "li",
        PseudoElement::Marker,
    )
    .expect("a list item has a marker");
    assert_eq!(
        marker.text().unicode_bidi,
        crate::computed::UnicodeBidi::Isolate
    );
    assert_eq!(marker.display, Display::Inline);
    assert_eq!(marker.text_align, TextAlign::Start);
    assert_eq!(
        marker.text().text_indent,
        crate::computed::TextIndent::default()
    );
    // What is no list item has none.
    assert_eq!(
        pseudo_of("<p>a</p>", &sheets, "p", PseudoElement::Marker),
        None
    );
}

#[test]
fn the_ua_sheet_numbers_and_bullets_lists_as_the_html_standard_does() {
    use crate::computed::ListStyleType;
    let html = "<ol id=o><li id=a>a<ul id=u><li id=b>b<ol><li>c<menu><li id=d>d\
                    <ul><li id=e>e</ul></menu></ol></ul></ol><dl><dd><dl id=dl></dl></dl>";
    let of = |selector: &str| style_of(html, &[], selector);
    let kind = |selector: &str| of(selector).lists().list_style_type.clone();
    let style = |name: &str| ListStyleType::Style(Arc::from(name));
    assert_eq!(of("#a").display, Display::ListItem);
    assert_eq!(kind("#a"), style("decimal"));
    assert_eq!(kind("#b"), style("circle"));
    assert_eq!(kind("#d"), style("square"));
    assert_eq!(kind("#e"), style("square"));
    let reset = |selector: &str| {
        of(selector)
            .lists()
            .counter_reset
            .iter()
            .map(|r| (r.name.to_string(), r.reversed, r.value))
            .collect::<Vec<_>>()
    };
    assert_eq!(reset("#o"), [("list-item".to_string(), false, Some(0))]);
    assert_eq!(reset("#u"), [("list-item".to_string(), false, Some(0))]);
    // A nested list has no margins above and below.
    assert_eq!(of("#o").margin[TOP], LengthPercentageAuto::Px(16.0));
    assert_eq!(of("#u").margin[TOP], LengthPercentageAuto::Px(0.0));
    assert_eq!(of("#dl").margin[BOTTOM], LengthPercentageAuto::Px(0.0));
}

#[test]
fn an_img_width_and_height_are_presentational_hints() {
    use crate::computed::{AspectRatio, Ratio};
    let img = |html: &str, css: &str| style_of(html, &[sheet(css)], "img");
    let s = img("<img width=300 height=150>", "");
    assert_eq!(
        (s.width.clone(), s.height.clone()),
        (Size::Px(300.0), Size::Px(150.0))
    );
    assert_eq!(
        s.image().aspect_ratio,
        AspectRatio::AutoOr(Ratio {
            width: 300.0,
            height: 150.0
        })
    );
    let s = img("<img width=50% height=20>", "");
    assert_eq!(s.width, Size::Percent(50.0));
    assert_eq!(s.image().aspect_ratio, AspectRatio::Auto);
    // An author rule overrides a hint, however unspecific, and the
    // ratio stays to size the other side by.
    let s = img("<img width=300 height=150>", "* { height: auto }");
    assert_eq!(s.height, Size::Auto);
    assert!(matches!(s.image().aspect_ratio, AspectRatio::AutoOr(_)));
    // An image button's are hints, a text field's none.
    let s = style_of("<input type=image width=30 hspace=2%>", &[], "input");
    assert_eq!(s.width, Size::Px(30.0));
    assert_eq!(s.margin[3], LengthPercentageAuto::Percent(2.0));
    let s = style_of("<input width=30>", &[], "input");
    assert_eq!(s.width, Size::Auto);
    // A video's are hints too (HTML section 15.4.3), a div's none.
    let s = style_of("<video width=300></video>", &[], "video");
    assert_eq!(s.width, Size::Px(300.0));
    let s = style_of("<div width=300></div>", &[], "div");
    assert_eq!(s.width, Size::Auto);
}

#[test]
fn a_form_in_a_tables_parts_is_hidden_in_an_html_document_alone() {
    // HTML section 15.3.8: the user agent's `!important`, over an
    // author's.
    let css = "form { display: block !important }";
    for parent in ["table", "thead", "tbody", "tfoot", "tr"] {
        let mut document = Document::from_node(&html::parse_document("").expect("never fails"));
        let body = document
            .subtree(document.root())
            .find(|&n| document.tag(n) == Some("body"))
            .expect("a body");
        let table = document.create_element(parent).expect("a valid name");
        let form = document.create_element("form").expect("a valid name");
        document.append_child(body, table).expect("appended");
        document.append_child(table, form).expect("appended");
        let styles = cascade_document(&document, &[sheet(css)], &CascadeContext::default());
        assert_eq!(
            styles.get(form).map(|s| s.display),
            Some(Display::None),
            "{parent}"
        );
    }
    let s = style_of("<div><form></form></div>", &[], "form");
    assert_eq!(s.display, Display::Block);
    let xml = html::xml::parse_xml_text(
        "<table xmlns='http://www.w3.org/1999/xhtml'><form id='f'/></table>",
    )
    .expect("well-formed");
    let styles = cascade_document(&xml, &[], &CascadeContext::default());
    let form = xml
        .subtree(xml.root())
        .find(|&n| xml.tag(n) == Some("form"))
        .expect("a form");
    assert_eq!(styles.get(form).map(|s| s.display), Some(Display::Block));
}

#[test]
fn unicode_bidi_and_appearance_compute_and_do_not_inherit() {
    use crate::computed::{Appearance, UnicodeBidi};
    // The UA sheet's isolates and overrides (HTML section 15.3.5).
    let s = style_of("<p><span>x</span></p>", &[], "p");
    assert_eq!(s.text().unicode_bidi, UnicodeBidi::Isolate);
    let s = style_of("<p><span>x</span></p>", &[], "span");
    assert_eq!(s.text().unicode_bidi, UnicodeBidi::Normal);
    let s = style_of("<bdo dir=rtl>x</bdo>", &[], "bdo");
    assert_eq!(s.text().unicode_bidi, UnicodeBidi::IsolateOverride);
    let css = "span { unicode-bidi: Bidi-Override } i { unicode-bidi: inherit }";
    let s = style_of("<span><i>x</i></span>", &[sheet(css)], "i");
    assert_eq!(s.text().unicode_bidi, UnicodeBidi::BidiOverride);
    let s = style_of("<span><b>x</b></span>", &[sheet(css)], "b");
    assert_eq!(s.text().unicode_bidi, UnicodeBidi::Normal);
    // Taking a first line's inherited properties keeps it, as it
    // keeps every property not inherited.
    let p = style_of("<p>x</p>", &[], "p");
    let line = style_of("<p style='text-indent: 3px'>x</p>", &[], "p");
    let on_line = p.with_inherited_from(&line);
    assert_eq!(on_line.text().unicode_bidi, UnicodeBidi::Isolate);
    assert_eq!(
        on_line.text().text_indent.length,
        crate::computed::LengthPercentage::Px(3.0)
    );
    // A control's native look, and its `-webkit-` alias.
    let s = style_of("<input>", &[], "input");
    assert_eq!(s.effects().appearance, Appearance::Auto);
    let s = style_of("<input type=hidden>", &[], "input");
    assert_eq!(s.effects().appearance, Appearance::None);
    let css = "button { -webkit-appearance: menulist-button }";
    let s = style_of("<button></button>", &[sheet(css)], "button");
    assert_eq!(s.effects().appearance, Appearance::MenulistButton);
    let css = "button { appearance: push-button }";
    let s = style_of("<button></button>", &[sheet(css)], "button");
    assert_eq!(s.effects().appearance, Appearance::Auto);
}

#[test]
fn the_image_properties_cascade_and_two_inherit() {
    use crate::computed::{ImageOrientation, ImageRendering, ObjectFit};
    let css = "div { object-fit: cover; object-position: right top; image-rendering: pixelated;
                   image-orientation: none; aspect-ratio: 2 }";
    let div = style_of("<div><p>x</p></div>", &[sheet(css)], "div");
    assert_eq!(div.image().object_fit, ObjectFit::Cover);
    assert_eq!(
        div.image().object_position.x,
        LengthPercentage::Percent(100.0)
    );
    assert_eq!(
        div.image().object_position.y,
        LengthPercentage::Percent(0.0)
    );
    let p = style_of("<div><p>x</p></div>", &[sheet(css)], "p");
    assert_eq!(p.image().image_rendering, ImageRendering::Pixelated);
    assert_eq!(p.image().image_orientation, ImageOrientation::None);
    assert_eq!(p.image().object_fit, ObjectFit::Fill);
    assert_eq!(p.image().aspect_ratio, crate::computed::AspectRatio::Auto);
    let css = "div { object-fit: cover; image-rendering: pixelated }
                   p { object-fit: inherit; image-rendering: initial }";
    let p = style_of("<div><p>x</p></div>", &[sheet(css)], "p");
    assert_eq!(p.image().object_fit, ObjectFit::Cover);
    assert_eq!(p.image().image_rendering, ImageRendering::Auto);
    // Nothing set, nothing allocated.
    assert!(style_of("<p>x</p>", &[], "p").image.is_none());
}

#[test]
fn svgs_properties_cascade_from_presentation_attributes_and_sheets() {
    // The reference browser's computed values (M32, the design
    // note's probes).
    use crate::computed::TransformFunction;
    use crate::serialize::computed_value;
    let html = r##"<div fill="red" id="d"></div><svg id="s" width="200" height="100">
  <rect id="r1" width="10" height="10"/>
  <rect id="r2" fill="red"/>
  <rect id="r2b" fill="red"/>
  <rect id="r3" fill="red" style="fill: blue"/>
  <rect id="r4" x="5" y="6" width="7" height="8" rx="2" fill="#00f" stroke="red"
    stroke-width="3" opacity="0.5" fill-opacity=".25" transform="translate(3 4)"/>
  <circle id="ci" cx="10" cy="10%" r="5" fill="currentColor" color="orange" x="9"/>
  <g id="gr" fill="purple" style="x: 5px"><rect id="r5"/><rect id="r9" fill="inherit"/>
    <rect id="r13" fill="blue" style="fill: unset"/></g>
  <text id="t" x="10" y="20" font-size="12" text-anchor="middle"
    dominant-baseline="central">Hi</text>
  <text id="t2" font-size="calc(2 * 6px)" paint-order="stroke">Hi</text>
  <rect id="r12" fill="black"/>
  <rect id="r6" fill="url(#nope) yellow" stroke="url(#nope)"/>
  <rect id="r7" fill="bogus" stroke="red !important" stroke-width="-1"/>
  <rect id="r8" stroke-dasharray="1, 2 3" stroke-width="2em" opacity="2"
    fill-opacity="-1" stroke-linejoin="miter-clip"/>
  <rect id="r10" fill="red;stroke:blue" transform="scale(2) foo"
    stroke-miterlimit="0.5" paint-order="markers stroke fill"/>
  <rect id="r11" fill="var(--c)" style="--c: green" width="-5" rx="auto"/>
  <stop id="st" stop-color="blue" stop-opacity="2"/>
</svg>"##;
    let css = "body { color: rgb(10, 20, 30) } #r2b { fill: green }
                   #gr { stroke-width: 4 } #r9 { stroke-width: initial }";
    let of = |id: &str| style_of(html, &[sheet(css)], &format!("#{id}"));
    let value = |id: &str, name: &str| computed_value(&of(id), name).unwrap();
    let r1 = of("r1");
    for (name, want) in [
        ("fill", "rgb(0, 0, 0)"),
        ("stroke", "none"),
        ("stroke-width", "1px"),
        ("fill-opacity", "1"),
        ("fill-rule", "nonzero"),
        ("stroke-linecap", "butt"),
        ("stroke-linejoin", "miter"),
        ("stroke-miterlimit", "4"),
        ("stroke-dasharray", "none"),
        ("stroke-dashoffset", "0px"),
        ("x", "0px"),
        ("rx", "auto"),
        ("paint-order", "normal"),
        ("width", "10px"),
    ] {
        assert_eq!(computed_value(&r1, name).unwrap(), want, "{name}");
    }
    assert!(r1.svg.is_none(), "nothing set, nothing kept");
    // The lowest of the author's: any rule wins, `style` over both.
    assert_eq!(value("r2", "fill"), "rgb(255, 0, 0)");
    assert_eq!(value("r2b", "fill"), "rgb(0, 128, 0)");
    assert_eq!(value("r3", "fill"), "rgb(0, 0, 255)");
    let r4 = of("r4");
    for (name, want) in [
        ("fill", "rgb(0, 0, 255)"),
        ("stroke", "rgb(255, 0, 0)"),
        ("stroke-width", "3px"),
        ("opacity", "0.5"),
        ("fill-opacity", "0.25"),
        ("x", "5px"),
        ("y", "6px"),
        ("width", "7px"),
        ("rx", "2px"),
        ("ry", "auto"),
    ] {
        assert_eq!(computed_value(&r4, name).unwrap(), want, "{name}");
    }
    assert_eq!(
        r4.effects().transform,
        vec![TransformFunction::Matrix([1.0, 0.0, 0.0, 1.0, 3.0, 4.0])]
    );
    // `currentcolor` is the element's colour, from its own attribute
    // too; the geometry is the element's own.
    assert_eq!(value("ci", "fill"), "rgb(255, 165, 0)");
    assert_eq!(value("ci", "cy"), "10%");
    assert_eq!(value("ci", "r"), "5px");
    assert_eq!(value("ci", "x"), "0px");
    // Inherited, `inherit` too; a CSS-wide keyword in a sheet.
    assert_eq!(value("r5", "fill"), "rgb(128, 0, 128)");
    assert_eq!(value("r5", "stroke-width"), "4px");
    assert_eq!(value("r9", "fill"), "rgb(128, 0, 128)");
    assert_eq!(value("r9", "stroke-width"), "1px");
    assert_eq!(value("r13", "fill"), "rgb(128, 0, 128)", "unset inherits");
    // What a child does not inherit is not its parent's.
    assert_eq!(value("gr", "x"), "5px");
    assert_eq!(value("r5", "x"), "0px");
    // A value at its initial value keeps nothing.
    assert!(of("r12").svg.is_none());
    let t2 = of("t2");
    assert_eq!(t2.font_size_px, 12.0, "a number in a function is no pixels");
    assert_eq!(computed_value(&t2, "paint-order").unwrap(), "stroke");
    let t = of("t");
    assert_eq!(t.font_size_px, 12.0);
    assert_eq!(computed_value(&t, "text-anchor").unwrap(), "middle");
    assert_eq!(computed_value(&t, "dominant-baseline").unwrap(), "central");
    assert_eq!(
        computed_value(&t, "x").unwrap(),
        "0px",
        "a text's x is a list"
    );
    assert_eq!(computed_value(&t, "display").unwrap(), "block");
    assert_eq!(value("r6", "fill"), "url(\"#nope\") rgb(255, 255, 0)");
    assert_eq!(value("r6", "stroke"), "url(\"#nope\")");
    // A value the property does not take is ignored.
    assert_eq!(value("r7", "fill"), "rgb(0, 0, 0)");
    assert_eq!(value("r7", "stroke"), "none");
    assert_eq!(value("r7", "stroke-width"), "1px");
    assert_eq!(value("r8", "stroke-dasharray"), "1px, 2px, 3px");
    assert_eq!(value("r8", "stroke-width"), "32px");
    assert_eq!(value("r8", "opacity"), "1");
    assert_eq!(value("r8", "fill-opacity"), "0");
    assert_eq!(value("r8", "stroke-linejoin"), "miter");
    let r10 = of("r10");
    assert_eq!(computed_value(&r10, "fill").unwrap(), "rgb(0, 0, 0)");
    assert_eq!(computed_value(&r10, "stroke").unwrap(), "none");
    assert!(r10.effects().transform.is_empty());
    assert_eq!(computed_value(&r10, "stroke-miterlimit").unwrap(), "0.5");
    assert_eq!(
        computed_value(&r10, "paint-order").unwrap(),
        "markers stroke"
    );
    let r11 = of("r11");
    assert_eq!(computed_value(&r11, "fill").unwrap(), "rgb(0, 128, 0)");
    assert_eq!(r11.width, Size::Px(0.0));
    assert_eq!(computed_value(&r11, "rx").unwrap(), "auto");
    assert_eq!(value("st", "stop-color"), "rgb(0, 0, 255)");
    assert_eq!(value("st", "stop-opacity"), "1");
    let s = of("s");
    assert_eq!(
        (s.width.clone(), s.height.clone()),
        (Size::Px(200.0), Size::Px(100.0))
    );
    // An HTML element's attribute is no hint; its properties are
    // there all the same.
    assert_eq!(value("d", "fill"), "rgb(0, 0, 0)");
    let div = style_of("<div>x</div>", &[sheet("div { fill: red }")], "div");
    assert_eq!(computed_value(&div, "fill").unwrap(), "rgb(255, 0, 0)");
}

#[test]
fn the_list_attributes_are_presentational_hints() {
    use crate::computed::ListStyleType;
    let reset = |html: &str, css: &str| {
        style_of(html, &[sheet(css)], "ol")
            .lists()
            .counter_reset
            .iter()
            .map(|r| (r.name.to_string(), r.reversed, r.value))
            .collect::<Vec<_>>()
    };
    let item = |reversed, value| vec![("list-item".to_string(), reversed, value)];
    assert_eq!(reset("<ol start=5></ol>", ""), item(false, Some(4)));
    assert_eq!(reset("<ol start=' -2x'></ol>", ""), item(false, Some(-3)));
    assert_eq!(reset("<ol start=x></ol>", ""), item(false, Some(0)));
    assert_eq!(reset("<ol reversed></ol>", ""), item(true, None));
    assert_eq!(reset("<ol reversed start=3></ol>", ""), item(true, Some(4)));
    assert_eq!(
        reset("<ol start=99999999999></ol>", ""),
        item(false, Some(i32::MAX))
    );
    // An author rule overrides a hint, however unspecific.
    assert_eq!(reset("<ol start=5></ol>", "* { counter-reset: none }"), []);
    let li = style_of("<ol><li value=7 type=a>x</ol>", &[], "li");
    assert_eq!(
        li.lists()
            .counter_set
            .iter()
            .map(|c| (c.name.to_string(), c.value))
            .collect::<Vec<_>>(),
        [("list-item".to_string(), 7)]
    );
    let kind = |html: &str, selector: &str| {
        style_of(html, &[], selector)
            .lists()
            .list_style_type
            .clone()
    };
    let style = |name: &str| ListStyleType::Style(Arc::from(name));
    assert_eq!(
        kind("<ol><li value=7 type=a>x</ol>", "li"),
        style("lower-alpha")
    );
    assert_eq!(kind("<ol type=I></ol>", "ol"), style("upper-roman"));
    assert_eq!(kind("<ol type=i></ol>", "ol"), style("lower-roman"));
    assert_eq!(kind("<ol type=SQUARE></ol>", "ol"), style("decimal"));
    assert_eq!(kind("<ul type=SQUARE></ul>", "ul"), style("square"));
    assert_eq!(kind("<ul type=none></ul>", "ul"), ListStyleType::None);
    assert_eq!(kind("<ul type=a></ul>", "ul"), style("disc"));
    assert_eq!(kind("<p type=a></p>", "p"), style("disc"));
}

#[test]
fn the_text_decoration_properties_parse() {
    // Text Decoration 3 and 4 (M21.7), and the web-platform-tests'
    // parsing cases.
    use crate::computed::{
        DecorationLine, DecorationStyle, DecorationThickness, UnderlinePosition,
    };
    let of = |declarations: &str| {
        p_with("<p>x</p>", &format!("p {{ {declarations} }}"))
            .decoration()
            .clone()
    };
    let line = |u, o, t, b| DecorationLine {
        underline: u,
        overline: o,
        line_through: t,
        blink: b,
    };
    for (value, expected) in [
        ("none", line(false, false, false, false)),
        ("underline", line(true, false, false, false)),
        ("line-through UNDERLINE", line(true, false, true, false)),
        ("blink overline underline", line(true, true, false, true)),
    ] {
        assert_eq!(
            of(&format!("text-decoration-line: {value}")).line,
            expected,
            "{value}"
        );
    }
    for bad in [
        "auto",
        "none underline",
        "underline underline",
        "underline none overline",
        "spelling-error overline",
    ] {
        assert_eq!(
            of(&format!(
                "text-decoration-line: overline; text-decoration-line: {bad}"
            ))
            .line,
            line(false, true, false, false),
            "{bad}"
        );
    }
    let d = of("text-decoration-style: wavy; text-decoration-color: #00f; \
                    text-decoration-thickness: 2em; text-underline-offset: -10%; \
                    text-underline-position: right under");
    assert_eq!(d.style, DecorationStyle::Wavy);
    assert_eq!(d.color, Some(Color::rgb8(0, 0, 255)));
    assert_eq!(
        d.thickness,
        DecorationThickness::Length(LengthPercentage::Px(32.0))
    );
    assert_eq!(d.underline_offset, Some(LengthPercentage::Percent(-10.0)));
    assert_eq!(d.underline_position, UnderlinePosition::Under);
    let d = of(
        "text-decoration-color: currentcolor; text-decoration-thickness: from-font; \
                    text-underline-offset: auto; text-underline-position: left",
    );
    assert_eq!(d.color, None);
    assert_eq!(d.thickness, DecorationThickness::FromFont);
    assert_eq!(d.underline_offset, None);
    assert_eq!(d.underline_position, UnderlinePosition::Auto);
    for bad in [
        "auto under",
        "left right",
        "under from-font",
        "right under left",
    ] {
        assert_eq!(
            of(&format!(
                "text-underline-position: under; text-underline-position: {bad}"
            ))
            .underline_position,
            UnderlinePosition::Under,
            "{bad}"
        );
    }
    for bad in ["-10", "-1px", "from font", "otto"] {
        assert_eq!(
            of(&format!("text-decoration-thickness: {bad}")).thickness,
            DecorationThickness::Auto,
            "{bad}"
        );
    }
    // The shorthand: any order, the line's keywords together, each
    // part once; what it leaves out is reset.
    let d = of("text-decoration-style: dotted; text-decoration: overline green from-font");
    assert_eq!(d.line, line(false, true, false, false));
    assert_eq!(d.style, DecorationStyle::Solid);
    assert_eq!(d.color, Some(Color::rgb8(0, 128, 0)));
    assert_eq!(d.thickness, DecorationThickness::FromFont);
    let d = of("text-decoration: double overline underline");
    assert_eq!(
        (d.line, d.style),
        (line(true, true, false, false), DecorationStyle::Double)
    );
    assert_eq!(of("text-decoration: solid").line, DecorationLine::default());
    for bad in [
        "double overline underline dotted",
        "red line-through green",
        "overline blue underline",
        "none underline",
    ] {
        assert_eq!(
            of(&format!(
                "text-decoration: underline; text-decoration: {bad}"
            ))
            .line,
            line(true, false, false, false),
            "{bad}"
        );
    }
    // The offset and the position are inherited; the rest is not.
    let p = p_with(
        "<div><p>x</p></div>",
        "div { text-decoration: underline red; text-underline-offset: 3px; \
             text-underline-position: under }",
    );
    let d = p.decoration();
    assert_eq!(d.line, DecorationLine::default());
    assert_eq!(d.color, None);
    assert_eq!(d.underline_offset, Some(LengthPercentage::Px(3.0)));
    assert_eq!(d.underline_position, UnderlinePosition::Under);
    assert_eq!(p_with("<p>x</p>", "").decoration, None);
}

#[test]
fn the_ua_sheet_decorates_links_and_edits() {
    use crate::computed::DecorationStyle;
    let html = "<a href=x>a</a><ins>i</ins><u>u</u><del>d</del><s>s</s>\
                    <strike>t</strike><abbr title=x>b</abbr><abbr>c</abbr><a>n</a>";
    let line = |selector: &str| {
        let d = style_of(html, &[], selector).decoration().clone();
        (d.line.underline, d.line.line_through, d.style)
    };
    let (under, through) = ((true, false), (false, true));
    for (selector, expected) in [
        ("a[href]", under),
        ("ins", under),
        ("u", under),
        ("del", through),
        ("s", through),
        ("strike", through),
    ] {
        let (u, t, style) = line(selector);
        assert_eq!(
            ((u, t), style),
            (expected, DecorationStyle::Solid),
            "{selector}"
        );
    }
    assert_eq!(line("abbr[title]"), (true, false, DecorationStyle::Dotted));
    assert!(!line("abbr:not([title])").0);
    assert!(!line("a:not([href])").0);
}

/// M35.2: elements made of the same declarations, with parents of the
/// same style, take the base style the first of them was given,
/// cousins too, and every element's style is the one a cascade that
/// keeps nothing gives it, an `attr()` and an inline style among them.
#[test]
fn a_style_made_once_is_kept_for_the_elements_made_of_the_same() {
    let html = format!(
        "<ul>{}</ul><table>{}</table><p>x</p><p class=a>y</p>\
             <p data-x=1>z</p><p data-x=2>w</p><p style='color: green'>v</p>             <p style='color: blue'>u</p><div class=a><b>s</b></div><div><b>t</b></div>             <span dir=rtl>r</span><span>l</span>",
        "<li>i</li>".repeat(50),
        "<tr><td>a<td>b<td>c<td>d</tr>".repeat(20)
    );
    let sheets = [sheet(
        "li { margin: 2px } td { padding: 1px } .a { color: red } \
             li:nth-child(2n) { color: blue } p[data-x] { --x: attr(data-x) }",
    )];
    let document = Document::from_node(&html::parse_document(&html).expect("never fails"));
    let afresh = || AFRESH.with(std::cell::Cell::get);
    PLAIN.with(|plain| plain.set(true));
    let reference = cascade_document(&document, &sheets, &CascadeContext::default());
    PLAIN.with(|plain| plain.set(false));
    let before = afresh();
    let kept = cascade_document(&document, &sheets, &CascadeContext::default());
    let made = afresh() - before;
    let elements = document
        .subtree(document.root())
        .filter(|&node| document.is_element(node))
        .count() as u64;
    assert!(made < 26, "{made} of {elements} styles computed");
    for node in document.subtree(document.root()) {
        assert_eq!(reference.get(node), kept.get(node), "{node:?}");
    }
    // The two paragraphs that read their attributes differ.
    let x = |n: usize| {
        let node = document
            .subtree(document.root())
            .filter(|&node| document.attr(node, "data-x").is_some())
            .nth(n)
            .expect("a paragraph");
        kept.get(node).expect("styled").clone()
    };
    assert_ne!(x(0), x(1));
}
