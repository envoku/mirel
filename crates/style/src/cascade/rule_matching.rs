//! Collects declarations in force, including scoped, shadow and container rules.
use super::*;

/// How many shadow trees deep the tree at `root` is: its encapsulation
/// context, as the cascade orders it (D69).
fn tree_depth(document: &Document, root: NodeId) -> u32 {
    dom::hook!("style::tree_depth");
    let mut depth = 0;
    let mut tree = root;
    while let Some(host) = document.shadow_host(tree) {
        depth += 1;
        tree = document.root_of(host);
    }
    depth
}

/// Every declaration that applies to `element` and to each of its
/// pseudo-elements, tagged with its cascade key — unsorted;
/// [`compute_style`] sorts before applying. Its own tree's rules apply
/// to it (a shadow tree's its own, D69); a host's shadow tree's rules by
/// `:host`; the rules of each slot's tree it is slotted into, through
/// slots slotted in turn, by `::slotted()`; and the rules of each tree
/// its part names reach, through the hosts' `exportparts`, by
/// `::part()`.
pub(super) fn declarations_for<'a>(
    document: &Document,
    (matcher, candidates): (&mut Matcher<'a>, &mut Vec<(u32, u32)>),
    element: NodeId,
    (ua, author, shadow): RulesInForce<'_, 'a>,
    (inline_styles, top_layer): (Option<&dyn InlineStyles>, Option<&dyn TopLayer>),
    frame: FrameMargins,
    containers: Option<&Containers<'_>>,
) -> Matched<'a> {
    dom::hook!("style::declarations_for");
    let mut order = 0u32;
    let mut out = Matched::default();
    let svg = document.svg_tag(element).is_some();
    let own_tree = match document.has_shadow_roots() {
        true => document.root_of(element),
        false => document.root(),
    };
    let own = tree_depth(document, own_tree);
    let own_root = Some(own_tree).filter(|&root| document.is_shadow_root(root));
    matcher.set_shadow_scope(None);
    ua.candidates(document, element, candidates);
    collect_from_sheet(
        matcher,
        (element, svg),
        (ua, candidates),
        (TierBase::UserAgent, (own, own_root)),
        &mut order,
        &mut out,
        containers,
    );
    let ua_important = order;
    for decl in ua_important_declarations(document, element) {
        out.element().push(Applied {
            tier: tier(TierBase::UserAgent, decl.important),
            layer: 0,
            specificity: Specificity::default(),
            proximity: UNSCOPED,
            order,
            rule: ua_important,
            context: own,
            decl: Decl::Own(Arc::new(decl)),
            extra: Extra::of(own_root, None, None),
        });
        order += 1;
    }
    // HTML's presentational hints (M21.6): author declarations with no
    // specificity, before every author sheet's, so that any author rule
    // overrides them; together one rule.
    let hints = order;
    for decl in hint_declarations(document, element, frame) {
        out.element().push(Applied {
            tier: tier(TierBase::AuthorSheet, false),
            layer: 0,
            specificity: Specificity::default(),
            proximity: UNSCOPED,
            order,
            rule: hints,
            context: own,
            decl: Decl::Own(Arc::new(decl)),
            extra: Extra::of(own_root, None, None),
        });
        order += 1;
    }
    // What the top layer declares of it, an important declaration of the
    // user agent's (CSS Position 4 section 3.3, D76).
    if let Some(overlay) = top_layer.and_then(|layer| layer.overlay(element)) {
        let keyword = match overlay {
            Overlay::Auto => "auto",
            Overlay::None => "none",
        };
        out.element().push(Applied {
            tier: tier(TierBase::UserAgent, true),
            layer: 0,
            specificity: Specificity::default(),
            proximity: UNSCOPED,
            order,
            rule: order,
            context: own,
            decl: Decl::Own(Arc::new(css::Declaration {
                name: "overlay".to_owned(),
                value: vec![Token::Ident(keyword.into())],
                important: true,
            })),
            extra: Extra::of(own_root, None, None),
        });
        order += 1;
    }
    // Its own tree's rules: a shadow tree's, scoped to it.
    let own_rules = match document.is_shadow_root(own_tree) {
        true => {
            matcher.set_shadow_scope(Some(own_tree));
            shadow.get(&own_tree)
        }
        false => Some(author),
    };
    if let Some(rules) = own_rules {
        rules.candidates(document, element, candidates);
        collect_from_sheet(
            matcher,
            (element, svg),
            (rules, candidates),
            (TierBase::AuthorSheet, (own, own_root)),
            &mut order,
            &mut out,
            containers,
        );
    }
    // The trees around and below it: `::part()` reaches it from the
    // document's rules though no shadow tree has a sheet of its own.
    if document.has_shadow_roots() {
        scoped_declarations(
            document,
            (matcher, candidates),
            (element, svg),
            (author, shadow),
            (&mut order, &mut out),
            containers,
            None,
        );
    }
    matcher.set_shadow_scope(None);
    // An inline `style` styles the element alone, if its document's
    // policies allow it (M33.1).
    if let Some(style_attr) = document.attr(element, "style")
        && inline_styles.is_none_or(|inline| inline.allowed(element, style_attr))
        && let Ok(decls) = css::parse_style_attribute(style_attr)
    {
        // The attribute's declarations are one rule.
        let rule = order;
        for decl in decls {
            out.element().push(Applied {
                tier: tier(TierBase::AuthorInline, decl.important),
                layer: 0,
                // Inline declarations aren't selector-matched, so there's
                // nothing to compare within this tier by specificity —
                // `order` alone (declaration order in the attribute)
                // breaks ties, matching real engines.
                specificity: Specificity::default(),
                proximity: UNSCOPED,
                order,
                rule,
                context: own,
                decl: Decl::Own(Arc::new(decl)),
                extra: Extra::of(own_root, None, None),
            });
            order += 1;
        }
    }
    out
}

/// The declarations other trees' rules give `element` (CSS Scoping 1,
/// CSS Shadow Parts 1, D69): its shadow tree's by `:host`, its slots'
/// trees' by `::slotted()`, and the trees its parts reach by `::part()`,
/// each in its tree's context; and its pseudo-elements' by those
/// followed by one (`::part(x)::before`). With `highlight`, those of its
/// `::highlight()` of that name alone, in the element's place.
fn scoped_declarations<'a>(
    document: &Document,
    (matcher, candidates): (&mut Matcher<'a>, &mut Vec<(u32, u32)>),
    (element, svg): (NodeId, bool),
    (author, shadow): (&InForce<'a>, &ShadowRules<'a>),
    (order, out): (&mut u32, &mut Matched<'a>),
    containers: Option<&Containers<'_>>,
    highlight: Option<HighlightName>,
) {
    dom::hook!("style::scoped_declarations");
    // A host: its shadow tree's rules, which match it featureless, by
    // `:host` alone, and its pseudo-elements by `:host::before`.
    if let Some(root) = document.shadow_root(element)
        && let Some(rules) = shadow.get(&root)
    {
        matcher.set_shadow_scope(Some(root));
        rules.candidates(document, element, candidates);
        collect_from_sheet_for(
            matcher,
            (element, svg),
            (rules, candidates),
            (
                TierBase::AuthorSheet,
                (tree_depth(document, root), Some(root)),
            ),
            (order, out),
            containers,
            highlight,
        );
    }
    // Slotted: the rules of each slot's tree, the slot itself slotted
    // in turn into the next, by `::slotted()` of the slot.
    let mut slot = document.assigned_slot(element);
    let mut steps = 0;
    while let Some(at) = slot {
        let root = document.root_of(at);
        if let Some(rules) = shadow.get(&root) {
            matcher.set_shadow_scope(Some(root));
            rules.candidates(document, at, candidates);
            collect_scoped(
                (rules, candidates),
                (
                    TierBase::AuthorSheet,
                    (tree_depth(document, root), Some(root)),
                ),
                (element, containers, None),
                order,
                out,
                (document, highlight),
                |selector| matcher.matches_slotted(element, at, selector),
            );
        }
        steps += 1;
        slot = document
            .assigned_slot(at)
            .filter(|_| steps < dom::MAX_DEPTH);
    }
    // Parts: the names `part` gives, as each host's tree sees them
    // through its `exportparts`, matched by `::part()` of the host.
    let mut names: Vec<String> = document
        .attr(element, "part")
        .map(|value| value.split_ascii_whitespace().map(str::to_owned).collect())
        .unwrap_or_default();
    let own = document.root_of(element);
    // Its own tree's rules reach it through its host, `:host::part()`
    // (CSS Shadow Parts 1 section 4.2), by the names it gives itself.
    if let Some(at) = document.shadow_host(own).filter(|_| !names.is_empty())
        && let Some(rules) = shadow.get(&own)
    {
        matcher.set_shadow_scope(Some(own));
        let seen: Vec<&str> = names.iter().map(String::as_str).collect();
        rules.candidates(document, at, candidates);
        collect_scoped(
            (rules, candidates),
            (
                TierBase::AuthorSheet,
                (tree_depth(document, own), Some(own)),
            ),
            (element, containers, Some(at)),
            order,
            out,
            (document, highlight),
            |selector| matcher.matches_part(element, at, &seen, selector),
        );
    }
    let mut host = document.shadow_host(own);
    while let Some(at) = host.filter(|_| !names.is_empty()) {
        let tree = document.root_of(at);
        let rules = match document.is_shadow_root(tree) {
            true => {
                matcher.set_shadow_scope(Some(tree));
                shadow.get(&tree)
            }
            false => {
                matcher.set_shadow_scope(None);
                Some(author)
            }
        };
        if let Some(rules) = rules {
            let seen: Vec<&str> = names.iter().map(String::as_str).collect();
            rules.candidates(document, at, candidates);
            collect_scoped(
                (rules, candidates),
                (
                    TierBase::AuthorSheet,
                    (
                        tree_depth(document, tree),
                        Some(tree).filter(|&tree| document.is_shadow_root(tree)),
                    ),
                ),
                (element, containers, Some(at)),
                order,
                out,
                (document, highlight),
                |selector| matcher.matches_part(element, at, &seen, selector),
            );
        }
        names = exported_parts(document.attr(at, "exportparts"), &names);
        host = document.shadow_host(tree);
    }
}

/// The part names a host's `exportparts` (CSS Shadow Parts 1 section
/// 4.1) makes of `names`, those of an element of its shadow tree: each
/// entry `inner` or `inner: outer` whose inner name is among them gives
/// its outer one.
fn exported_parts(exportparts: Option<&str>, names: &[String]) -> Vec<String> {
    dom::hook!("style::exported_parts");
    let Some(value) = exportparts else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in value.split(',') {
        let (inner, outer) = match entry.split_once(':') {
            Some((inner, outer)) => (inner.trim(), outer.trim()),
            None => (entry.trim(), entry.trim()),
        };
        let valid = |name: &str| !name.is_empty() && !name.contains(char::is_whitespace);
        if valid(inner) && valid(outer) && names.iter().any(|name| name == inner) {
            out.push(outer.to_owned());
        }
    }
    out
}

/// Pushes the declarations of `sheet`'s rules one of whose `candidates`
/// ending in `::slotted()` or `::part()` `matches`, for the element, or
/// for its pseudo-element the selector names after them
/// (`::part(x)::before`), with the highest specificity among those of a
/// rule that match for each, `base`'s tier and the context given; for
/// `::part()`, the host `originating` it is a part of. With
/// `highlight`, those followed by its `::highlight()` of that name
/// alone, in the element's place.
fn collect_scoped<'a>(
    (sheet, candidates): (&InForce<'a>, &[(u32, u32)]),
    (base, (context, tree)): (TierBase, (u32, Option<NodeId>)),
    (element, containers, originating): (NodeId, Option<&Containers<'_>>, Option<NodeId>),
    order: &mut u32,
    out: &mut Matched<'a>,
    (document, highlight): (&Document, Option<HighlightName>),
    mut matches: impl FnMut(&'a Selector) -> bool,
) {
    dom::hook!("style::collect_scoped");
    let parent = containers.and_then(|containers| containers.document.flat_parent_element(element));
    let details = document.tag(element) == Some("details");
    let mut next = 0;
    while next < candidates.len() {
        let place = candidates[next].0;
        let start = next;
        while next < candidates.len() && candidates[next].0 == place {
            next += 1;
        }
        let rule = &sheet[place as usize];
        let list: &'a SelectorList = rule.list;
        let mut best: [Option<Specificity>; Target::ALL.len()] = [None; Target::ALL.len()];
        let mut hit = 0u16;
        for &(_, index) in &candidates[start..next] {
            let selector = &list.0[index as usize];
            let Some(ending) = selector.pseudo_element.as_ref().filter(|ending| {
                matches!(ending.element, PseudoElement::Slotted | PseudoElement::Part)
            }) else {
                continue;
            };
            let target = match (ending.then.as_deref(), highlight) {
                (None, None) => Target::Element,
                (Some(then), None) if then.then.is_none() => {
                    let of_details = matches!(
                        then.element,
                        PseudoElement::DetailsContent
                            | PseudoElement::DetailsContentBefore
                            | PseudoElement::DetailsContentAfter
                    );
                    match Target::of(then.element) {
                        Some(target) if details || !of_details => target,
                        // One matched and set aside: nothing draws it yet.
                        _ => continue,
                    }
                }
                // The highlight asked for, in the element's place.
                (Some(then), Some(name))
                    if then.then.is_none() && then.argument == PseudoArgument::Highlight(name) =>
                {
                    Target::Element
                }
                _ => continue,
            };
            if matches(selector) {
                let at = target as usize;
                hit |= 1 << at;
                best[at] = best[at].max(Some(selector.specificity));
            }
        }
        if hit == 0 {
            continue;
        }
        for target in Target::ALL {
            if hit & 1 << target as u16 == 0 {
                continue;
            }
            let Some(specificity) = best[target as usize] else {
                continue;
            };
            // In a `@container` block, the element's query containers
            // are its flat tree ancestors'; a pseudo-element's block is
            // weighed once the element's style is known
            // ([`Matched::of_pseudo`]), its own and theirs (D72).
            let mut container = None;
            if let Some(block) = rule.container {
                if target == Target::Element {
                    let holds = containers.is_some_and(|containers| {
                        container_holds(sheet.containers, block, parent, containers)
                    });
                    if !holds {
                        continue;
                    }
                } else {
                    container = Some((sheet.containers, block));
                }
            }
            let extra = Extra::of(tree, originating, container);
            for (offset, decl) in rule.declarations.iter().enumerate() {
                out.targets[target as usize].push(Applied {
                    tier: tier(base, decl.important),
                    layer: if decl.important {
                        rule.important_layer
                    } else {
                        rule.layer
                    },
                    specificity,
                    proximity: UNSCOPED,
                    order: *order + offset as u32,
                    rule: *order,
                    context,
                    decl: Decl::Sheet(decl),
                    extra: extra.clone(),
                });
            }
        }
        *order += rule.declarations.len() as u32;
    }
}

/// The declarations of the rules that style `element`'s `::highlight()`
/// of the name `name` (gap batch H), in the element's place of the
/// [`Matched`] made: a sheet's rules alone, no presentational hint nor
/// inline style styling a pseudo-element.
pub(super) fn highlight_declarations<'a>(
    document: &Document,
    (matcher, candidates): (&mut Matcher<'a>, &mut Vec<(u32, u32)>),
    element: NodeId,
    (ua, author, shadow): RulesInForce<'_, 'a>,
    name: HighlightName,
    containers: Option<&Containers<'_>>,
) -> Matched<'a> {
    dom::hook!("style::highlight_declarations");
    let mut order = 0u32;
    let mut out = Matched::default();
    let svg = document.svg_tag(element).is_some();
    // The user agent's rules, then its own tree's, a shadow tree's scoped
    // to it, as `declarations_for` takes them.
    let own_tree = match document.has_shadow_roots() {
        true => document.root_of(element),
        false => document.root(),
    };
    let own = tree_depth(document, own_tree);
    let own_root = Some(own_tree).filter(|&root| document.is_shadow_root(root));
    matcher.set_shadow_scope(None);
    ua.candidates(document, element, candidates);
    collect_from_sheet_for(
        matcher,
        (element, svg),
        (ua, candidates),
        (TierBase::UserAgent, (own, own_root)),
        (&mut order, &mut out),
        containers,
        Some(name),
    );
    let own_rules = match document.is_shadow_root(own_tree) {
        true => {
            matcher.set_shadow_scope(Some(own_tree));
            shadow.get(&own_tree)
        }
        false => Some(author),
    };
    if let Some(rules) = own_rules {
        rules.candidates(document, element, candidates);
        collect_from_sheet_for(
            matcher,
            (element, svg),
            (rules, candidates),
            (TierBase::AuthorSheet, (own, own_root)),
            (&mut order, &mut out),
            containers,
            Some(name),
        );
    }
    // The trees around and below it, by `::part()::highlight()` and
    // `::slotted()::highlight()` (gap batch H).
    if document.has_shadow_roots() {
        scoped_declarations(
            document,
            (matcher, candidates),
            (element, svg),
            (author, shadow),
            (&mut order, &mut out),
            containers,
            Some(name),
        );
    }
    matcher.set_shadow_scope(None);
    out
}

/// `element`'s presentational hints (M21.6) and, for an SVG element,
/// its presentation attributes (M32), built as declarations, never as
/// text a value could add another to.
pub(super) fn hint_declarations(
    document: &Document,
    element: NodeId,
    frame: FrameMargins,
) -> Vec<css::Declaration> {
    let hints = document.tag(element).map_or_else(String::new, |tag| {
        let attr = |name: &str| document.attr(element, name).map(str::to_string);
        lists::list_hints(tag, attr)
            + &images::img_hints(tag, attr)
            + &images::frame_hints(tag, attr)
            + &presentational::hints(document, element, tag, frame)
    });
    let svg_hints = match (document.svg_tag(element), document.attrs(element)) {
        (Some(tag), Some(attrs)) => svg::svg_hints(tag, attrs),
        _ => Vec::new(),
    };
    let mut declarations = if hints.is_empty() {
        Vec::new()
    } else {
        css::parse_style_attribute(&hints).unwrap_or_default()
    };
    declarations.extend(svg_hints);
    declarations
}

/// The user agent's `!important` declarations for `element` that no
/// selector can say, as the reference browser's sheet says them for an
/// HTML document alone: a `form` the HTML parser left a child of a
/// table, a row group or a row is not shown (HTML section 15.3.8), and
/// one in an XML document is.
pub(super) fn ua_important_declarations(
    document: &Document,
    element: NodeId,
) -> Vec<css::Declaration> {
    dom::hook!("style::ua_important_declarations");
    let in_table = document.tag(element) == Some("form")
        && document
            .parent(element)
            .and_then(|p| document.tag(p))
            .is_some_and(|p| matches!(p, "table" | "thead" | "tbody" | "tfoot" | "tr"))
        && !document.is_xml_node(element);
    if !in_table {
        return Vec::new();
    }
    css::parse_style_attribute("display: none !important").unwrap_or_default()
}

/// Matches `sheet`'s rules against `element` and its pseudo-elements,
/// pushing one [`Applied`] per declaration of every rule that matches,
/// for each target it matches. Only `candidates` are tried, the
/// selectors the rule index gives for the element (M35.2), by their
/// rules' places and their own, in order: a selector of no candidate
/// cannot match the element.
fn collect_from_sheet<'a>(
    matcher: &mut Matcher<'a>,
    (element, svg): (NodeId, bool),
    (sheet, candidates): (&InForce<'a>, &[(u32, u32)]),
    (base, (context, tree)): (TierBase, (u32, Option<NodeId>)),
    order: &mut u32,
    out: &mut Matched<'a>,
    containers: Option<&Containers<'_>>,
) {
    dom::hook!("style::collect_from_sheet");
    collect_from_sheet_for(
        matcher,
        (element, svg),
        (sheet, candidates),
        (base, (context, tree)),
        (order, out),
        containers,
        None,
    );
}

/// [`collect_from_sheet`], or with `highlight` the rules for the
/// element's `::highlight()` of that name alone, their declarations in
/// the element's place.
fn collect_from_sheet_for<'a>(
    matcher: &mut Matcher<'a>,
    (element, svg): (NodeId, bool),
    (sheet, candidates): (&InForce<'a>, &[(u32, u32)]),
    (base, (context, tree)): (TierBase, (u32, Option<NodeId>)),
    (order, out): (&mut u32, &mut Matched<'a>),
    containers: Option<&Containers<'_>>,
    highlight: Option<HighlightName>,
) {
    dom::hook!("style::collect_from_sheet_for");
    // The scoping roots of each scope met, for `element`.
    let mut roots: HashMap<u32, Vec<(NodeId, u32)>> = HashMap::new();
    // Whether each `@container` block met holds for the element, whose
    // query containers are its ancestors (D72).
    let mut held: HashMap<u32, bool> = HashMap::new();
    let parent = matcher.document().flat_parent_element(element);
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
        let scoped = rule.scope.map(|scope| {
            roots
                .entry(scope)
                .or_insert_with(|| scoping_roots(matcher, sheet, scope, element))
                .as_slice()
        });
        if scoped.is_some_and(<[_]>::is_empty) {
            continue;
        }
        // A comma-separated list is cascade-equivalent to separate rules
        // sharing one declaration block — each matching branch
        // contributes independently, so the specificity that matters is
        // the highest among the branches that actually matched here,
        // for the element and for each of its pseudo-elements, and of
        // those the nearest scoping root (Cascade 6 section 6.5).
        let list: &'a SelectorList = rule.list;
        let mut best: [Option<(Specificity, Reverse<u32>)>; 10] = [None; 10];
        // The targets matched, a bit each (G247): most rules match none,
        // and the rest one.
        let mut hit = 0u16;
        for &(_, index) in &candidates[start..next] {
            let selector = &list.0[index as usize];
            let target = match (&selector.pseudo_element, highlight) {
                (None, None) => Target::Element,
                // One matched and set aside: nothing draws it yet.
                (Some(ending), None) => match Target::of(ending.element) {
                    Some(target) => target,
                    None => continue,
                },
                // The highlight asked for, in the element's place.
                (Some(ending), Some(name))
                    if ending.argument == PseudoArgument::Highlight(name) =>
                {
                    Target::Element
                }
                (_, Some(_)) => continue,
            };
            let matches = |matcher: &mut Matcher<'a>| match &selector.pseudo_element {
                None => matcher.matches_element(element, selector),
                Some(ending) => matcher.matches_pseudo_element(element, selector, ending.element),
            };
            let proximity = match scoped {
                None => matches(matcher).then_some(UNSCOPED),
                Some(roots) => {
                    let nearest = roots.iter().find(|&&(root, _)| {
                        matcher.set_rule_scope(Some(root));
                        matches(matcher)
                    });
                    matcher.set_rule_scope(None);
                    nearest.map(|&(_, proximity)| proximity)
                }
            };
            if let Some(proximity) = proximity {
                hit |= 1 << target as u16;
                let best = &mut best[target as usize];
                *best = (*best).max(Some((selector.specificity, Reverse(proximity))));
            }
        }
        if hit == 0 {
            continue;
        }
        for target in Target::ALL {
            if hit & 1 << target as u16 == 0 {
                continue;
            }
            let Some((specificity, Reverse(proximity))) = best[target as usize] else {
                continue;
            };
            // A pseudo-element's block is weighed once the element's
            // style is known ([`Matched::of_pseudo`]).
            let pseudo = target != Target::Element;
            if let Some(block) = rule.container
                && !pseudo
            {
                let holds = *held.entry(block).or_insert_with(|| {
                    containers.is_some_and(|containers| {
                        container_holds(sheet.containers, block, parent, containers)
                    })
                });
                if !holds {
                    continue;
                }
            }
            let container = rule
                .container
                .filter(|_| pseudo)
                .map(|block| (sheet.containers, block));
            // The same order for each target: within one, it is the
            // declarations' order in the sheets.
            let extra = Extra::of(tree, None, container);
            for (offset, decl) in rule.declarations.iter().enumerate() {
                out.targets[target as usize].push(Applied {
                    tier: tier(base, decl.important),
                    layer: if decl.important {
                        rule.important_layer
                    } else {
                        rule.layer
                    },
                    specificity,
                    proximity,
                    order: *order + offset as u32,
                    rule: *order,
                    context,
                    decl: Decl::Sheet(decl),
                    extra: extra.clone(),
                });
            }
        }
        *order += rule.declarations.len() as u32;
    }
}

/// Whether `block`, one of `blocks`, holds for an element whose query
/// containers are `from` and its ancestors: its queries and those of
/// every block around it (D72).
pub(super) fn container_holds(
    blocks: &[crate::rule_set::ContainerBlock],
    block: u32,
    from: Option<NodeId>,
    containers: &Containers<'_>,
) -> bool {
    dom::hook!("style::container_holds");
    let mut at = Some(block);
    while let Some(index) = at {
        let block = &blocks[index as usize];
        if !block.rule.holds(from, containers) {
            return false;
        }
        at = block.parent;
    }
    true
}

/// The scope proximity of a declaration of no `@scope` rule: farther
/// than any (Cascade 6 section 6.5).
const UNSCOPED: u32 = u32::MAX;

/// The scoping roots of `scope`, one of `sheet`'s `@scope` rules, that
/// `element` is in the scope of, nearest first, each with how many
/// generations up from `element` it is (Cascade 6 section 2.5): its
/// inclusive ancestors that match the rule's root selectors, `:scope` in
/// them a root of the scope around it that they are in the scope of,
/// with no limit between them and `element`, `element` itself included.
/// An implicit root is its sheet's, the parent element of the node that
/// owns it, or the root element for a sheet with none.
pub(super) fn scoping_roots<'a>(
    matcher: &mut Matcher<'a>,
    sheet: &InForce<'a>,
    scope: u32,
    element: NodeId,
) -> Vec<(NodeId, u32)> {
    dom::hook!("style::scoping_roots");
    let document = matcher.document();
    let rule = &sheet.scopes[scope as usize];
    let outer = rule
        .parent
        .map(|parent| scoping_roots(matcher, sheet, parent, element));
    // A shadow tree's sheet with no element around its owner, or one it
    // adopted, scopes to its host (D69).
    let host = matcher.scoped_host();
    let implicit = || {
        sheet
            .roots
            .get(rule.sheet as usize)
            .copied()
            .flatten()
            .or(host)
            .or_else(|| document.document_element())
    };
    let implicit = if rule.start.is_none() {
        implicit()
    } else {
        None
    };
    let mut roots = Vec::new();
    let mut at = Some(element);
    let mut generations = 0u32;
    while let Some(node) = at {
        let is_root = match (&rule.start, &outer) {
            (None, _) => implicit == Some(node),
            (Some(start), None) => {
                matcher.set_rule_scope(None);
                matcher.matches_list(node, start)
            }
            // The root of an inner scope is in the scope of an outer root,
            // which `:scope` in its selectors is.
            (Some(start), Some(outer)) => outer.iter().any(|&(root, up)| {
                up >= generations && {
                    matcher.set_rule_scope(Some(root));
                    let found = matcher.matches_list(node, start);
                    matcher.set_rule_scope(None);
                    found
                }
            }),
        };
        let inside_outer = outer
            .as_ref()
            .is_none_or(|outer| outer.iter().any(|&(_, up)| up >= generations));
        if is_root && inside_outer && !limited(matcher, rule.end.as_ref(), node, element) {
            roots.push((node, generations));
        }
        // A shadow tree's rules reach up to its host, and no further.
        if Some(node) == host {
            break;
        }
        at = document.parent_element(node).or_else(|| {
            document
                .parent(node)
                .filter(|&parent| document.is_shadow_root(parent))
                .and(host)
        });
        generations += 1;
    }
    matcher.set_rule_scope(None);
    roots
}

/// Whether a limit of the scope of `root` stands between it and
/// `element`: an element from `element` up to the root, the root too,
/// that the limit selectors `end` match, `:scope` in them the root. A
/// limit selector that names no `:scope` is relative to it, and so never
/// the root; one that does, `to (:scope)`, may leave nothing in scope.
fn limited<'a>(
    matcher: &mut Matcher<'a>,
    end: Option<&'a SelectorList>,
    root: NodeId,
    element: NodeId,
) -> bool {
    dom::hook!("style::limited");
    let Some(end) = end else {
        return false;
    };
    let document = matcher.document();
    matcher.set_rule_scope(Some(root));
    let mut at = Some(element);
    let mut found = false;
    while let Some(node) = at {
        if matcher.matches_list(node, end) {
            found = true;
            break;
        }
        if node == root {
            break;
        }
        at = document.parent_element(node);
    }
    matcher.set_rule_scope(None);
    found
}
