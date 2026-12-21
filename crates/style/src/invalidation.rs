//! Style invalidation (M13.1): which elements a set of changes to a
//! document can restyle, read from the changes its journal records
//! and from what the selectors in force depend on.
//!
//! The rules (docs/design/incremental.md):
//!
//! - An attribute changed on an element E. `style` and `dir` restyle E,
//!   since the cascade reads them directly. A `class` change restyles E
//!   when a class added or removed is one some selector names, an `id`
//!   change when the old or new id is named, any other attribute when
//!   its name is (a `class` or `id` named as an attribute too). Such an
//!   E is restyled with its subtree, since descendant and child
//!   combinators make descendants depend on it, and with its following
//!   siblings' subtrees when sibling combinators are in use, or all its
//!   siblings' when `of S` is. Any other attribute changes no style.
//! - A child inserted under or removed from a parent P. An inserted
//!   element is restyled with its subtree. P is restyled when `:empty`
//!   is in use. P's element children after the change point are
//!   restyled with their subtrees when sibling combinators or
//!   pseudo-classes that count from the start are in use, those before
//!   it when ones counting from the end are, and all of them when ones
//!   looking both ways are. Text counts for `:empty` and nothing else.
//! - A text node's data changed: no selector reads it.
//!
//! Three kinds of pseudo-class read more than an element and its
//! ancestors (M16), and add rules of their own when a sheet uses them:
//!
//! - `:lang()` reads the document's `<meta http-equiv>` pragma: a
//!   change to a `meta`'s `http-equiv` or `content`, or a `meta`
//!   inserted or removed, cascades the document whole.
//! - `:disabled` and `:enabled` read which `legend` is a fieldset's
//!   first: a child inserted under or removed from a `fieldset`
//!   restyles the fieldset's subtree.
//! - `:checked` reads a select's other options and a radio button's
//!   group: a child inserted or removed in a `select`, or a change to
//!   an `option`'s or `optgroup`'s `selected` or `disabled`, restyles
//!   the select's subtree; and any element inserted or removed, or a
//!   change to an `input`'s `checked`, `name`, `type` or `form`, or to
//!   any element's `id`, restyles every radio button in the document.
//!
//! The attributes they read on the element and its ancestors (`lang`,
//! `href`, `disabled`, `checked`, `selected`, `type`, `multiple`,
//! `size`, `required`) count as named by a selector, and so do the ones
//! an `attr()` reads in any declaration (M21.5). An `attr()` whose name
//! is substituted can read any attribute: a sheet with one makes every
//! attribute count. An inline style with an `attr()` in it makes any
//! change to its element's attributes restyle the element.
//!
//! The changes are read after they were all made, so each rule looks
//! at the document as it now stands: an element no longer in the tree
//! is not restyled, an attribute is compared between the value it had
//! before the first of its changes and the value it has now, and a
//! change point whose neighbours have since moved is taken to be
//! anywhere among the parent's children. Restyling more than needed is
//! always correct; this is where precision is traded for simplicity.

use std::collections::{HashMap, HashSet};

use dom::{Change, Document, ElementState, NodeId};

use crate::folded;

use crate::selector_matching::{
    AttrNamespace, AttrOp, CaseFlag, Combinator, CompoundSelector, Matcher, PseudoArgument,
    PseudoClass, Selector, SelectorList, SimpleSelector,
};

/// What the selectors of a set of stylesheets depend on, beyond the
/// tags and the tree's shape that every restyle accounts for: the
/// class names, ids and attribute names any selector mentions, inside
/// `:not()`, `:is()`, `:where()` and `of S` included, and which kinds
/// of selector make an element's style depend on its siblings or on
/// whether it has children.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SelectorFeatures {
    classes: HashSet<String>,
    ids: HashSet<String>,
    attributes: HashSet<String>,
    /// `+` or `~`.
    sibling_combinators: bool,
    /// `:first-of-type`, `:nth-child` or `:nth-of-type`: a position
    /// counted from the start.
    counts_from_start: bool,
    /// `:last-of-type`, `:nth-last-child` or `:nth-last-of-type`: a
    /// position counted from the end.
    counts_from_end: bool,
    /// `:first-child`, `:last-child` or `:only-child`: whether an element
    /// is at an end of its siblings, which an element inserted or
    /// removed changes only for those beside where it stood (2026-12-08:
    /// Plex's, counted from an end, restyled every sibling before each
    /// script appended to its body, its app among them).
    adjacent: bool,
    /// `:only-of-type`, or `of S`: every sibling counts.
    every_sibling: bool,
    /// `:empty`.
    empty: bool,
    /// `:lang()`: the document's pragma counts.
    lang: bool,
    /// `:disabled` or `:enabled`: a fieldset's first legend counts.
    fieldsets: bool,
    /// `:checked`, `:indeterminate` or `:placeholder-shown`: a select's
    /// options and radio button groups count, and the controls' state
    /// (M26.7).
    checked: bool,
    /// `:valid` or `:invalid`, which a form and a fieldset match by their
    /// controls (M26.9b): whatever changes a control's validity counts
    /// for every form and fieldset (M26.13).
    validity: bool,
    /// An `attr()` whose name is substituted (M21.5): every attribute
    /// counts.
    any_attribute: bool,
    /// `:dir()` (D74): the text under an element whose `dir` is `auto`
    /// counts, and a text control's value.
    directionality: bool,
    /// The element state flags the state pseudo-classes read (M26.4), by
    /// where they stand: in a selector's subject compound, which a change
    /// restyles the element for; in a compound a child or descendant
    /// combinator follows, its subtree; one a sibling combinator follows,
    /// its later siblings.
    states_subject: u16,
    states_ancestor: u16,
    states_sibling: u16,
    /// The compounds those read at an ancestor's or a sibling's place
    /// stand in (2026-12-09): an element whose state changed restyles
    /// its subtree, or its later siblings, only if it can match one.
    /// Plex's hover moving within a list restyled its whole document
    /// through `html` and `body`, which no `.group:hover` compound
    /// matches.
    state_anchors: Vec<StateAnchor>,
    /// The compounds a position among siblings, or a sibling combinator,
    /// is read in where it reaches an element's descendants (`li:first-
    /// child a`, `.a + .b .c`): what an element must have to match one,
    /// its type, id, classes and attributes; an empty one, any element.
    /// An insertion's neighbour that can match one is restyled with its
    /// subtree; any other alone, its children following as its style
    /// changes (2026-12-09: Plex's scripts put in `body` and taken out
    /// restyled its whole document through the app's root beside them,
    /// for an `li:not(:only-child) x` and a `.column + .column .fill`).
    position_anchors: Vec<Vec<SimpleSelector>>,
    /// What the `:has()` in the sheets read and where they stand (D74),
    /// if any is there.
    has: Option<Box<HasFeatures>>,
    /// The parent rules' lists `&` was walked into, during one `add`.
    walked: Walked,
    /// What the compounds around a nested list being added ask of the
    /// element it matches, its type, id, classes and attributes: a
    /// `:has()` in the list's subject is anchored at that element too
    /// ([`Enclosing`]).
    enclosing: Enclosing,
}

/// The type, id, class and attribute selectors of the compounds a list
/// being added stands in, for the anchors of a `:has()` in its subjects
/// (2026-12-06: GitHub's `.x.y:not(:has(.z)) .w` anchored at every
/// element, so that each `.z` changed restyled the document). Empty
/// once a list's adding ends; no part of what the features are, so
/// equal to any other.
#[derive(Debug, Clone, Default)]
struct Enclosing(Vec<SimpleSelector>);

impl PartialEq for Enclosing {
    fn eq(&self, _: &Enclosing) -> bool {
        true
    }
}

/// Whether `simple` asks of an element what only a change of the
/// element's own alters: its type, id, a class or an attribute.
fn is_static(simple: &SimpleSelector) -> bool {
    matches!(
        simple,
        SimpleSelector::Type(_)
            | SimpleSelector::Id(_)
            | SimpleSelector::Class(_)
            | SimpleSelector::Attribute { .. }
            | SimpleSelector::Namespace(_)
    )
}

/// The static simple selectors `simple` asks of an element: itself when
/// static, or those of the one compound an `:is()` or `:where()` of a
/// single selector holds (Tailwind's `:where(.group):has(...)`, 2026-12-08:
/// Proton's every insertion restyled the document, its `:has()` taken to
/// anchor at any element).
fn statics(simple: &SimpleSelector, out: &mut Vec<SimpleSelector>) {
    if is_static(simple) {
        out.push(simple.clone());
    } else if let SimpleSelector::PseudoClass(PseudoClass::Is(list) | PseudoClass::Where(list)) =
        simple
        && let [selector] = &list.0[..]
        && let [compound] = &selector.compounds[..]
        && selector.pseudo_element.is_none()
    {
        for inner in &compound.simple {
            statics(inner, out);
        }
    }
}

/// Whether `simple`, in a compound a `:has()` searches with, asks an
/// element for something it is found by: a type, an id, a class or an
/// attribute; or an `:is()` or `:where()` each of whose selectors' own
/// compounds asks so (Tailwind's `:has(:is(input:valid))`, which asked
/// for any element: Proton, 2026-12-08). The types it asks for go into
/// `tags`.
fn asks_for(simple: &SimpleSelector, tags: &mut HashSet<String>) -> bool {
    match simple {
        SimpleSelector::Type(tag) => {
            tags.insert(tag.to_ascii_lowercase());
            true
        }
        SimpleSelector::Id(_) | SimpleSelector::Class(_) | SimpleSelector::Attribute { .. } => true,
        SimpleSelector::PseudoClass(PseudoClass::Is(list) | PseudoClass::Where(list)) => {
            !list.0.is_empty()
                && list.0.iter().all(|selector| {
                    selector.compounds.last().is_some_and(|compound| {
                        let mut asks = false;
                        for inner in &compound.simple {
                            asks |= asks_for(inner, tags);
                        }
                        asks
                    })
                })
        }
        _ => false,
    }
}

/// The lists of the nesting selector `&` walked into while one list's
/// features are added, by address and the place they stood at: each
/// once. Every selector of a nested rule holds its parent's list, whose
/// every selector holds its own parent's, so that walking each anew
/// walked a rule nested twenty deep in lists of four selectors four to
/// the twentieth times (the nightly fuzzing's timeout, 2026-11-18).
/// Emptied as each list's adding begins, while the lists it names
/// live; no part of what the features are, so equal to any other.
#[derive(Debug, Clone, Default)]
struct Walked(HashSet<(usize, At)>);

impl PartialEq for Walked {
    fn eq(&self, _: &Walked) -> bool {
        true
    }
}

/// What the `:has()` pseudo-classes of a set of sheets depend on (D74):
/// what their arguments read, as a selector's features; which way from
/// an anchor they search; and the compounds they stand in, their
/// anchors'.
#[derive(Debug, Clone, Default, PartialEq)]
struct HasFeatures {
    /// What the relative selectors read of the elements they reach.
    read: SelectorFeatures,
    /// One searches an anchor's descendants: a change can reach the
    /// anchors above it.
    below: bool,
    /// One searches an anchor's following siblings: a change can reach
    /// the anchors before it.
    beside: bool,
    /// One searches the descendants of an anchor's following siblings:
    /// a change can reach the anchors before the elements above it.
    beside_below: bool,
    /// One holds a complex selector in a logical combinator, which can
    /// read the elements above the one it matches, the anchor's
    /// ancestors among them: a change can reach the anchors below it.
    above: bool,
    /// One such complex selector crosses a sibling combinator
    /// (`:has(.e:is(.p + .c ~ .d .e))`): what it reads of the elements
    /// above the subject is their places among their siblings, so an
    /// element put in or taken out anywhere can move the answers of the
    /// anchors in its siblings' subtrees (2026-12-09, WPT's
    /// is-pseudo-containing-complex-in-has, which passed only while
    /// another rule's `~` restyled those subtrees).
    above_siblings: bool,
    /// The compounds the `:has()` stand in.
    anchors: Vec<HasAnchor>,
    /// The tag names the compounds past the anchors ask for, lowercased.
    tags: HashSet<String>,
    /// One compound past an anchor asks for no type, id, class or
    /// attribute (`*`, `:hover`, `:not(.x)`): any element can be one it
    /// finds.
    any_element: bool,
    /// `tags` and `read`'s ids, classes and attributes, hashed
    /// ([`probe`]).
    probe: Vec<u64>,
}

/// What one `:has()`'s relative selectors ask of the elements their
/// search finds (2026-12-08): an element inserted or removed changes its
/// answer only if it, or what it holds, is one of those, however many
/// other `:has()` look for others (Plex's `body:has([id=...])` was
/// restyled whole at every insertion, another `:has(:focus-visible)`
/// asking for any element).
#[derive(Debug, Clone, Default, PartialEq)]
struct HasSearch {
    read: SelectorFeatures,
    tags: HashSet<String>,
    any_element: bool,
    /// `tags` and `read`'s names, hashed ([`probe`]).
    probe: Vec<u64>,
}

impl HasSearch {
    /// Whether `child`, an element inserted or removed, can change what
    /// this search finds: see [`HasFeatures::moved_matters`].
    fn finds_in(&self, document: &Document, child: NodeId, subtrees: &mut Subtrees) -> bool {
        finds_in(
            &self.read,
            &self.probe,
            self.any_element,
            document,
            child,
            subtrees,
        )
    }
}

/// The names of the subtrees put in or taken out, each hashed once an
/// invalidation however many searches ask ([`folded::of_subtree`]).
type Subtrees = HashMap<NodeId, folded::Hashes>;

/// The names a search asks for, hashed as [`folded::of_subtree`] hashes
/// a subtree's: the tags, and the ids, classes and attributes `read`.
fn probe(read: &SelectorFeatures, tags: &HashSet<String>) -> Vec<u64> {
    let mut out: Vec<u64> = tags
        .iter()
        .map(|tag| folded::hash(folded::Kind::Tag, tag))
        .chain(read.ids.iter().map(|id| folded::hash(folded::Kind::Id, id)))
        .chain(
            read.classes
                .iter()
                .map(|class| folded::hash(folded::Kind::Class, class)),
        )
        .chain(
            read.attributes
                .iter()
                .map(|name| folded::hash(folded::Kind::Attribute, dom::local_part(name))),
        )
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Whether a search reading `read`, asking for the names `probe` hashes
/// or for `any_element`, can find something in `child`'s subtree, or
/// have its answer moved by it (2026-12-08: the subtree walked once an
/// invalidation, not once a search, and nothing allocated a node).
fn finds_in(
    read: &SelectorFeatures,
    probe: &[u64],
    any_element: bool,
    document: &Document,
    child: NodeId,
    subtrees: &mut Subtrees,
) -> bool {
    if any_element
        || read.any_attribute
        || read.sibling_combinators
        || read.counts_from_start
        || read.counts_from_end
        || read.adjacent
        || read.every_sibling
        || !document.contains(child)
    {
        return true;
    }
    if probe.is_empty() {
        return false;
    }
    let names = subtrees
        .entry(child)
        .or_insert_with(|| folded::of_subtree(document, child));
    probe.iter().any(|name| names.contains(name))
}

impl HasFeatures {
    /// Whether `child`, an element inserted or removed, can change what
    /// a `:has()` finds (2026-12-06: GitHub's every insertion restyled
    /// the document, its `:has()` anchored above everything): a search
    /// finds an element only by the compounds past the anchor, so one
    /// whose subtree holds nothing they ask for changes no answer;
    /// unless they count positions or siblings, which any element moves,
    /// or ask for nothing, or the node is gone and unknown.
    fn moved_matters(&self, document: &Document, child: NodeId, subtrees: &mut Subtrees) -> bool {
        finds_in(
            &self.read,
            &self.probe,
            self.any_element,
            document,
            child,
            subtrees,
        )
    }
}

/// A compound a `:has()` stands in: what an element must have to anchor
/// it, its type, id, classes and attributes, which no change but its
/// own alters; and how far a change of its answer restyles.
#[derive(Debug, Clone, PartialEq)]
struct HasAnchor {
    filter: Vec<SimpleSelector>,
    at: At,
    /// What its own `:has()` searches for.
    search: HasSearch,
}

/// Where in a selector a simple selector stands, for the state
/// pseudo-classes' invalidation and the anchors of `:has()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum At {
    Subject,
    Ancestor,
    Sibling,
}

impl At {
    /// Where a compound stands that stands at `inner` in a selector of a
    /// list that itself stands at `self`: the outer place for the
    /// list's subjects, else the inner place, which reaches what the
    /// outer does (a sibling's later siblings are under its ancestors,
    /// an ancestor's descendants among its later siblings' subtrees).
    fn within(self, inner: At) -> At {
        match inner {
            At::Subject => self,
            inner => inner,
        }
    }
}

/// A compound a state pseudo-class stands in at an ancestor's or a
/// sibling's place: the flags it reads there, and what an element must
/// have to match it, its type, id, classes and attributes.
#[derive(Debug, Clone, PartialEq)]
struct StateAnchor {
    flags: u16,
    at: At,
    filter: Vec<SimpleSelector>,
}

/// The compounds of `selector` whose match a sibling's place decides
/// and whose descendants it reaches: each after a sibling combinator
/// that a child or descendant combinator follows (`.b` in `.a + .b
/// .c`), by its static simple selectors ([`statics`]).
fn sibling_anchors(selector: &Selector) -> Vec<Vec<SimpleSelector>> {
    let mut out = Vec::new();
    let mut after_sibling = false;
    for (k, compound) in selector.compounds.iter().enumerate() {
        if k > 0 && is_sibling(&selector.combinators[k - 1]) {
            after_sibling = true;
        }
        let ancestor = selector.combinators.get(k).is_some_and(|c| !is_sibling(c));
        if after_sibling && ancestor {
            let mut filter = Vec::new();
            for simple in &compound.simple {
                statics(simple, &mut filter);
            }
            out.push(filter);
        }
    }
    out
}

/// Where each compound of `selector` stands in it.
fn places(selector: &Selector) -> impl Iterator<Item = At> + '_ {
    let last = selector.compounds.len().saturating_sub(1);
    (0..selector.compounds.len()).map(move |i| {
        if i == last {
            At::Subject
        } else if matches!(
            selector.combinators.get(i),
            Some(Combinator::NextSibling | Combinator::LaterSibling)
        ) {
            At::Sibling
        } else {
            At::Ancestor
        }
    })
}

/// Whether `combinator` is a sibling one.
fn is_sibling(combinator: &Combinator) -> bool {
    matches!(
        combinator,
        Combinator::NextSibling | Combinator::LaterSibling
    )
}

impl SelectorFeatures {
    /// Adds what `list`'s selectors depend on.
    pub(crate) fn add(&mut self, list: &SelectorList) {
        self.forget_walked();
        for selector in &list.0 {
            self.sibling_combinators |= selector.combinators.iter().any(is_sibling);
            for filter in sibling_anchors(selector) {
                self.add_position_anchor(filter);
            }
            for (compound, at) in selector.compounds.iter().zip(places(selector)) {
                self.add_compound(compound, at);
            }
            // The pseudo-classes after a pseudo-element read the
            // originating element's state (M26.4); `::slotted()`'s
            // compound the slotted element's, and `::part()` the `part`
            // and `exportparts` of the elements and hosts (D69).
            if let Some(ending) = &selector.pseudo_element {
                for state in &ending.states {
                    self.add_pseudo_class(state, At::Subject);
                }
                match &ending.argument {
                    PseudoArgument::Slotted(compound) => {
                        for simple in &compound.simple {
                            self.add_simple(simple, At::Subject);
                        }
                    }
                    PseudoArgument::Part(_) => self.read(&["part", "exportparts"]),
                    PseudoArgument::None | PseudoArgument::Highlight(_) => {}
                }
            }
        }
    }

    /// Adds what `list`, an `@scope` rule's root or limit selectors,
    /// depends on (Cascade 6 section 2.5): whatever it reads of an
    /// element decides the scope of its subtree, a state's subject among
    /// them, as an ancestor's compound does.
    pub(crate) fn add_scope(&mut self, list: &SelectorList) {
        self.forget_walked();
        self.add_nested(list, At::Ancestor);
    }

    /// Empties what `&` was walked into, this list's and its `:has()`
    /// arguments' ([`Walked`]).
    fn forget_walked(&mut self) {
        self.walked.0.clear();
        if let Some(has) = &mut self.has {
            has.read.forget_walked();
        }
    }

    /// Adds what `list`'s selectors depend on, the list standing at `at`
    /// in the selector around it: each compound of them where it stands
    /// in its selector, within that place ([`At::within`]), so that a
    /// state read by `:is(:hover .a)` restyles the hovered element's
    /// subtree.
    fn add_nested(&mut self, list: &SelectorList, at: At) {
        for selector in &list.0 {
            for (compound, inner) in selector.compounds.iter().zip(places(selector)) {
                // The list's subjects are the element the compounds
                // around it match; its other compounds, other elements.
                if inner == At::Subject {
                    self.add_compound(compound, at.within(inner));
                } else {
                    let around = std::mem::take(&mut self.enclosing.0);
                    self.add_compound(compound, at.within(inner));
                    self.enclosing.0 = around;
                }
            }
            self.sibling_combinators |= selector.combinators.iter().any(is_sibling);
            for filter in sibling_anchors(selector) {
                self.add_position_anchor(filter);
            }
            // In a list at an ancestor's place, any sibling combinator in
            // it reaches the descendants of what it matches: of any
            // element, as far as this says.
            if at == At::Ancestor && selector.combinators.iter().any(is_sibling) {
                self.add_position_anchor(Vec::new());
            }
        }
    }

    /// Adds what a compound standing at `at` depends on; a `:has()` in
    /// it is anchored at the elements the compound matches.
    fn add_compound(&mut self, compound: &CompoundSelector, at: At) {
        let around = self.enclosing.0.len();
        for simple in &compound.simple {
            statics(simple, &mut self.enclosing.0);
        }
        for simple in &compound.simple {
            if let SimpleSelector::PseudoClass(PseudoClass::Has(list)) = simple {
                self.add_has(list, at);
            } else {
                self.add_simple(simple, at);
            }
        }
        self.enclosing.0.truncate(around);
    }

    /// Adds a `:has()` of `list` standing in `compound` at `at` (D74):
    /// what its relative selectors read and which way they search, and
    /// the compound as an anchor's.
    fn add_has(&mut self, list: &SelectorList, at: At) {
        // What the compound it stands in, and those around a list it is
        // in, ask of the element that anchors it.
        let filter = self.enclosing.0.clone();
        let has = self.has.get_or_insert_with(Box::default);
        let mut search = HasSearch::default();
        for relative in &list.0 {
            match relative.combinators.first() {
                Some(c) if is_sibling(c) => {
                    has.beside = true;
                    has.beside_below |= relative.combinators.iter().any(|c| !is_sibling(c));
                }
                _ => has.below = true,
            }
            // Past the anchor, what each compound reads, wherever it
            // stands: a change to any element the search reaches is one
            // to the answer.
            for compound in relative.compounds.iter().skip(1) {
                let mut asks = false;
                let mut tags = HashSet::new();
                for simple in &compound.simple {
                    asks |= asks_for(simple, &mut tags);
                }
                has.tags.extend(tags.iter().cloned());
                search.tags.extend(tags);
                has.any_element |= !asks;
                search.any_element |= !asks;
                for simple in &compound.simple {
                    let inner: Option<&SelectorList> = match simple {
                        SimpleSelector::PseudoClass(
                            PseudoClass::Is(list)
                            | PseudoClass::Where(list)
                            | PseudoClass::Not(list),
                        ) => Some(list),
                        SimpleSelector::PseudoClass(PseudoClass::Nesting(list)) => Some(list),
                        SimpleSelector::PseudoClass(PseudoClass::NthChild {
                            of: Some(list),
                            ..
                        }) => Some(list),
                        _ => None,
                    };
                    if let Some(inner) = inner {
                        has.above |= inner.0.iter().any(|s| s.compounds.len() > 1);
                        has.above_siblings |= inner
                            .0
                            .iter()
                            .any(|s| s.compounds.len() > 1 && s.combinators.iter().any(is_sibling));
                    }
                    has.read.add_simple(simple, At::Subject);
                    search.read.add_simple(simple, At::Subject);
                }
            }
            let siblings = relative.combinators[1..].iter().any(is_sibling);
            has.read.sibling_combinators |= siblings;
            // `:has(+ x)` finds by adjacency: any element put in or taken
            // out beside the anchor moves its answer.
            search.read.sibling_combinators |=
                siblings || relative.combinators.first() == Some(&Combinator::NextSibling);
        }
        search.probe = probe(&search.read, &search.tags);
        has.probe = probe(&has.read, &has.tags);
        let anchor = HasAnchor { filter, at, search };
        if !has.anchors.contains(&anchor) {
            has.anchors.push(anchor);
        }
    }

    fn add_simple(&mut self, simple: &SimpleSelector, at: At) {
        match simple {
            SimpleSelector::Type(_) | SimpleSelector::Universal | SimpleSelector::Namespace(_) => {}
            SimpleSelector::Id(id) => {
                self.ids.insert(id.clone());
            }
            SimpleSelector::Class(class) => {
                self.classes.insert(class.clone());
            }
            // `[id=v]` asks for the id `v` as `#v` does, not for any
            // element with an id (Plex's `body:has([id=...])`).
            SimpleSelector::Attribute {
                name,
                op: AttrOp::Equals,
                value,
                case: CaseFlag::Unset | CaseFlag::S,
                namespace: AttrNamespace::Unwritten,
            } if name.eq_ignore_ascii_case("id") => {
                self.ids.insert(value.clone());
            }
            SimpleSelector::Attribute { name, .. } => {
                self.attributes.insert(name.to_ascii_lowercase());
                self.attributes.insert(name.clone());
            }
            SimpleSelector::PseudoClass(pc) => self.add_pseudo_class(pc, at),
        }
    }

    fn add_pseudo_class(&mut self, pc: &PseudoClass, at: At) {
        // A position among siblings read at an ancestor's place reaches
        // the descendants of the element whose position changes.
        if at == At::Ancestor
            && matches!(
                pc,
                PseudoClass::FirstChild
                    | PseudoClass::LastChild
                    | PseudoClass::OnlyChild
                    | PseudoClass::FirstOfType
                    | PseudoClass::LastOfType
                    | PseudoClass::OnlyOfType
                    | PseudoClass::NthChild { .. }
                    | PseudoClass::NthLastChild { .. }
                    | PseudoClass::NthOfType { .. }
                    | PseudoClass::NthLastOfType { .. }
            )
        {
            self.add_position_anchor(self.enclosing.0.clone());
        }
        match pc {
            PseudoClass::FirstChild | PseudoClass::LastChild | PseudoClass::OnlyChild => {
                self.adjacent = true;
            }
            PseudoClass::FirstOfType | PseudoClass::NthOfType { .. } => {
                self.counts_from_start = true;
            }
            PseudoClass::NthChild { of: None, .. } => self.counts_from_start = true,
            PseudoClass::NthChild { of: Some(list), .. } => {
                self.every_sibling = true;
                // Its list matches siblings, not the element.
                let around = std::mem::take(&mut self.enclosing.0);
                self.add_nested(list, At::Sibling);
                self.enclosing.0 = around;
            }
            PseudoClass::LastOfType
            | PseudoClass::NthLastChild { .. }
            | PseudoClass::NthLastOfType { .. } => self.counts_from_end = true,
            PseudoClass::OnlyOfType => self.every_sibling = true,
            PseudoClass::Empty => self.empty = true,
            PseudoClass::Not(list) | PseudoClass::Is(list) | PseudoClass::Where(list) => {
                self.add_nested(list, at);
            }
            // The parent rule's selectors stand where `&` does: each
            // list once at each place ([`Walked`]).
            PseudoClass::Nesting(list) => {
                if self
                    .walked
                    .0
                    .insert((std::sync::Arc::as_ptr(list) as usize, at))
                {
                    self.add_nested(list, at);
                }
            }
            // The host's own features, and for `:host-context()` its
            // ancestors', whose changes reach the host's flat subtree.
            PseudoClass::Host(compound) => {
                for simple in compound.iter().flat_map(|c| &c.simple) {
                    self.add_simple(simple, at);
                }
            }
            PseudoClass::HostContext(compound) => {
                for simple in &compound.simple {
                    self.add_simple(simple, At::Ancestor);
                }
            }
            PseudoClass::Link | PseudoClass::AnyLink => self.read(&["href", "xlink:href"]),
            PseudoClass::Lang(_) => {
                self.lang = true;
                self.read(&["lang"]);
            }
            PseudoClass::Disabled | PseudoClass::Enabled => {
                self.fieldsets = true;
                self.read(&["disabled"]);
            }
            PseudoClass::Checked => {
                self.checked = true;
                self.read(&[
                    "checked", "selected", "type", "multiple", "size", "disabled",
                ]);
            }
            PseudoClass::Indeterminate => {
                self.checked = true;
                self.read(&["checked", "type", "name", "form", "value"]);
            }
            PseudoClass::PlaceholderShown => {
                self.checked = true;
                self.read(&["placeholder", "value", "type"]);
            }
            PseudoClass::Valid
            | PseudoClass::Invalid
            | PseudoClass::UserValid
            | PseudoClass::UserInvalid
            | PseudoClass::InRange
            | PseudoClass::OutOfRange
            | PseudoClass::ReadOnly
            | PseudoClass::ReadWrite
            | PseudoClass::Default => {
                self.checked = true;
                self.fieldsets = true;
                self.validity |= matches!(pc, PseudoClass::Valid | PseudoClass::Invalid);
                self.read(VALIDITY_ATTRIBUTES);
            }
            PseudoClass::Required | PseudoClass::Optional => self.read(&["required", "type"]),
            PseudoClass::Hover => self.read_state(ElementState::HOVER, at),
            PseudoClass::Focus => self.read_state(ElementState::FOCUS, at),
            PseudoClass::FocusVisible => self.read_state(ElementState::FOCUS_VISIBLE, at),
            PseudoClass::FocusWithin => self.read_state(ElementState::FOCUS_WITHIN, at),
            PseudoClass::Active => self.read_state(ElementState::ACTIVE, at),
            PseudoClass::Target => self.read_state(ElementState::TARGET, at),
            PseudoClass::Modal => self.read_state(ElementState::MODAL, at),
            PseudoClass::PopoverOpen => self.read_state(ElementState::POPOVER_OPEN, at),
            PseudoClass::InterestSource => self.read_state(ElementState::INTEREST_SOURCE, at),
            PseudoClass::InterestTarget => self.read_state(ElementState::INTEREST_TARGET, at),
            PseudoClass::Open => {
                self.read_state(ElementState::OPEN, at);
                self.read(&["open"]);
            }
            // A custom element's state, and its custom states (D70), flip
            // a flag of the element's at each change.
            PseudoClass::Defined => self.read_state(ElementState::DEFINED_CHANGED, at),
            PseudoClass::State(_) => self.read_state(ElementState::STATES_CHANGED, at),
            // `:root` (and `:scope`, which is `:root` in a style rule)
            // depends on the parent, which an insertion restyles whole;
            // `:visited` never matches.
            PseudoClass::Root | PseudoClass::Scope | PseudoClass::Visited => {}
            // `:dir()` reads `dir` on the element and its ancestors, a
            // telephone input's type, and with `auto` the text under the
            // element (D74).
            PseudoClass::Dir(_) => {
                self.directionality = true;
                self.read(&["dir", "type"]);
            }
            // A `:has()` is added with its compound (`add_compound`); the
            // anchor of a relative selector reads nothing; no input is
            // autofilled.
            PseudoClass::Has(_) | PseudoClass::RelativeAnchor | PseudoClass::Autofill => {}
        }
    }

    /// Counts the state flag `flag` as read at `at`.
    fn read_state(&mut self, flag: ElementState, at: At) {
        match at {
            At::Subject => self.states_subject |= flag.0,
            At::Ancestor => self.states_ancestor |= flag.0,
            At::Sibling => self.states_sibling |= flag.0,
        }
        if at != At::Subject {
            let filter = self.enclosing.0.clone();
            match self
                .state_anchors
                .iter_mut()
                .find(|anchor| anchor.at == at && anchor.filter == filter)
            {
                Some(anchor) => anchor.flags |= flag.0,
                None => self.state_anchors.push(StateAnchor {
                    flags: flag.0,
                    at,
                    filter,
                }),
            }
        }
    }

    /// Counts a compound reading a position that reaches descendants
    /// ([`SelectorFeatures::position_anchors`]), once.
    fn add_position_anchor(&mut self, filter: Vec<SimpleSelector>) {
        if !self.position_anchors.contains(&filter) {
            self.position_anchors.push(filter);
        }
    }

    /// Whether `node` can match a compound whose position among its
    /// siblings reaches its descendants.
    fn position_reaches<'a>(&'a self, matcher: &mut Matcher<'a>, node: NodeId) -> bool {
        self.position_anchors.iter().any(|filter| {
            filter
                .iter()
                .all(|simple| matcher.matches_simple_selector(node, simple))
        })
    }

    /// Whether an element whose state flags `changed` can match a
    /// compound reading one of them at `at` ([`StateAnchor`]).
    fn state_reaches<'a>(
        &'a self,
        matcher: &mut Matcher<'a>,
        element: NodeId,
        changed: u16,
        at: At,
    ) -> bool {
        self.state_anchors.iter().any(|anchor| {
            anchor.at == at
                && anchor.flags & changed != 0
                && anchor
                    .filter
                    .iter()
                    .all(|simple| matcher.matches_simple_selector(element, simple))
        })
    }

    /// Adds what `declarations`, a style rule's, read: the attributes
    /// the `attr()`s in them name, of any property (M21.5), on the
    /// element, or the one a pseudo-element comes from.
    pub(crate) fn add_declarations(&mut self, declarations: &[css::Declaration]) {
        for declaration in declarations {
            match attributes_read(&declaration.value) {
                Some(names) => self.attributes.extend(names),
                None => self.any_attribute = true,
            }
        }
    }

    /// Adds what `other`'s selectors depend on: a shadow tree's rules
    /// (D69), which the document's changes reach as its own do.
    pub(crate) fn absorb(&mut self, other: &SelectorFeatures) {
        self.classes.extend(other.classes.iter().cloned());
        self.ids.extend(other.ids.iter().cloned());
        self.attributes.extend(other.attributes.iter().cloned());
        self.sibling_combinators |= other.sibling_combinators;
        self.counts_from_start |= other.counts_from_start;
        self.counts_from_end |= other.counts_from_end;
        self.adjacent |= other.adjacent;
        self.every_sibling |= other.every_sibling;
        self.empty |= other.empty;
        self.lang |= other.lang;
        self.fieldsets |= other.fieldsets;
        self.checked |= other.checked;
        self.validity |= other.validity;
        self.any_attribute |= other.any_attribute;
        self.states_subject |= other.states_subject;
        self.states_ancestor |= other.states_ancestor;
        self.states_sibling |= other.states_sibling;
        for anchor in &other.state_anchors {
            if !self.state_anchors.contains(anchor) {
                self.state_anchors.push(anchor.clone());
            }
        }
        for filter in &other.position_anchors {
            self.add_position_anchor(filter.clone());
        }
    }

    /// Counts the attributes `names` as named by a selector.
    fn read(&mut self, names: &[&str]) {
        for name in names {
            self.attributes.insert((*name).to_owned());
        }
    }

    /// Whether changing attribute `name` from `old` to `new` can change
    /// which selectors match its element.
    fn mentions(&self, name: &str, old: Option<&str>, new: Option<&str>) -> bool {
        // A selector of a namespace's attribute names its local name.
        let local = dom::local_part(name);
        if self.any_attribute
            || self.attributes.contains(name)
            || (name.bytes().any(|b| b.is_ascii_uppercase())
                && self.attributes.contains(&name.to_ascii_lowercase()))
            || (local != name && self.attributes.contains(local))
        {
            return true;
        }
        match name {
            "class" => {
                let old: HashSet<&str> = old.unwrap_or("").split_ascii_whitespace().collect();
                let new: HashSet<&str> = new.unwrap_or("").split_ascii_whitespace().collect();
                old.symmetric_difference(&new)
                    .any(|class| self.classes.contains(*class))
            }
            "id" => [old, new]
                .into_iter()
                .flatten()
                .any(|id| self.ids.contains(id)),
            _ => false,
        }
    }
}

/// The names of the attributes the `attr()`s in `tokens` read, ASCII
/// lowercased, `ns|name` and `|name` counted as `name`; `None` when one
/// reads a name substituted into it, which may be any.
fn attributes_read(tokens: &[css::Token]) -> Option<Vec<String>> {
    use css::Token;
    let mut names = Vec::new();
    for (at, token) in tokens.iter().enumerate() {
        let Token::Function(function) = token else {
            continue;
        };
        if !function.eq_ignore_ascii_case("attr") {
            continue;
        }
        let mut rest = tokens[at + 1..]
            .iter()
            .filter(|t| !matches!(t, Token::Whitespace | Token::OpenCurly));
        let name = match (rest.next(), rest.next(), rest.next()) {
            (Some(Token::Delim('|')), Some(Token::Ident(name)), _) => name,
            (Some(Token::Ident(_)), Some(Token::Delim('|')), Some(Token::Ident(name))) => name,
            (Some(Token::Ident(name)), _, _) => name,
            // A name substituted, or none, which no attribute's change
            // can make valid.
            (Some(Token::Function(_)), _, _) => return None,
            _ => continue,
        };
        names.push(name.to_ascii_lowercase());
    }
    Some(names)
}

/// Whether `element`'s inline style has an `attr()` in it (M21.5): then
/// a change to any of its attributes can change its style.
fn inline_reads_attributes(document: &Document, element: NodeId) -> bool {
    document.attr(element, "style").is_some_and(|style| {
        css::tokenize(style)
            .iter()
            .any(|t| matches!(t, css::Token::Function(name) if name.eq_ignore_ascii_case("attr")))
    })
}

/// How much of the tree under an element a restyle must reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Reach {
    /// The element; its children too if its style changes, since they
    /// inherit from it, and so on down.
    Element,
    /// The element and everything under it, changed or not.
    Subtree,
}

/// The elements a set of changes requires restyled.
#[derive(Debug, Default)]
pub(crate) struct Invalidation {
    /// Every change counts: cascade the document again.
    pub(crate) everything: bool,
    /// The elements to restyle, each with how far.
    pub(crate) dirty: HashMap<NodeId, Reach>,
    /// Nodes removed from the tree and not put back, whose subtrees'
    /// styles are to be forgotten.
    pub(crate) removed: Vec<NodeId>,
    /// The depths in the flat tree of the nodes met, which the restyle
    /// sorts by too: each walked to once (G253).
    pub(crate) depths: dom::FlatDepths,
}

impl Invalidation {
    fn mark(&mut self, document: &Document, node: NodeId, reach: Reach) {
        if document.is_element(node) && self.depths.in_flat_tree(document, node) {
            let entry = self.dirty.entry(node).or_insert(reach);
            *entry = (*entry).max(reach);
        }
    }
}

/// Whether `declaration` inherits a property no child otherwise
/// inherits: its value a CSS-wide keyword that takes the parent's
/// value (`inherit`) or may come to (`revert`, `revert-layer`), its
/// property one that is not inherited, a shorthand among them, or a
/// custom property, which may be registered not to be (G254).
pub(crate) fn inherits_explicitly(declaration: &css::Declaration) -> bool {
    let mut words = declaration
        .value
        .iter()
        .filter(|token| !matches!(token, css::Token::Whitespace));
    let (Some(css::Token::Ident(word)), None) = (words.next(), words.next()) else {
        return false;
    };
    let keyword = ["inherit", "revert", "revert-layer"]
        .iter()
        .any(|keyword| word.eq_ignore_ascii_case(keyword));
    keyword
        && (declaration.name.starts_with("--")
            || !crate::cascade::is_inherited(&declaration.name.to_ascii_lowercase()))
}

/// The attributes a control's validity and the form pseudo-classes read
/// (M26.9b).
const VALIDITY_ATTRIBUTES: &[&str] = &[
    "required",
    "pattern",
    "min",
    "max",
    "step",
    "minlength",
    "maxlength",
    "type",
    "multiple",
    "disabled",
    "readonly",
    "value",
    "checked",
    "selected",
    "name",
    "form",
    // A button's type with none or an invalid one (gap batch H).
    "command",
    "commandfor",
];

/// Whether `node` is in `document`'s flat tree (D68): what the cascade
/// styles.
pub(crate) fn attached(document: &Document, node: NodeId) -> bool {
    document.in_flat_tree(node)
}

/// The elements `changes`, made to `document` since its styles were
/// computed, require restyled, given what the selectors in force
/// depend on.
pub(crate) fn invalidate(
    document: &Document,
    features: &SelectorFeatures,
    changes: &[Change],
) -> Invalidation {
    let mut out = Invalidation::default();
    // Each attribute's value before the first of its changes.
    let mut attributes: HashMap<(NodeId, &str), Option<&str>> = HashMap::new();
    // Each element's state before the first of its changes.
    let mut states: HashMap<NodeId, ElementState> = HashMap::new();
    // Whether every radio button is to be restyled (`:checked`).
    let mut radios = false;
    // Whether every form and fieldset is to be restyled (`:valid` and
    // `:invalid`, M26.13): a control's validity may have changed.
    let mut forms = false;
    // The controls whose state changed (M26.7).
    let mut controls: Vec<NodeId> = Vec::new();
    // Where something a `:has()` reads changed (D74).
    let mut touched: Vec<Touch> = Vec::new();
    // The names of the subtrees put in or taken out, hashed once.
    let mut subtrees = Subtrees::new();
    let has = features.has.as_deref();
    for change in changes {
        match change {
            Change::Everything => {
                out.everything = true;
                return out;
            }
            Change::Inserted { parent, child } | Change::Removed { parent, child, .. } => {
                // A freed node's kind is no longer known: it could have
                // been a `meta`, or held one.
                let holds_meta = !document.contains(*child) || holds(document, *child, "meta");
                if features.lang && holds_meta {
                    out.everything = true;
                    return out;
                }
                around_child(document, features, *parent, &mut out);
                // An element, or text where `:empty` is read, changes
                // what a search under or beside the parent finds.
                if has.is_some_and(|has| {
                    if document.is_text(*child) {
                        has.read.empty
                    } else {
                        has.moved_matters(document, *child, &mut subtrees)
                    }
                }) {
                    let element = (!document.is_text(*child)).then_some(*child);
                    touched.push(Touch::Children(*parent, element));
                }
                // A search reading the places of the elements above its
                // subject among their siblings: the parent's children
                // with their subtrees, where its anchors may be.
                if !document.is_text(*child) && has.is_some_and(|has| has.above_siblings) {
                    for sibling in document.element_children(*parent).collect::<Vec<_>>() {
                        out.mark(document, sibling, Reach::Subtree);
                    }
                }
                // Text under an element of `dir=auto` decides its
                // directionality.
                if features.directionality {
                    auto_around(document, *parent, &mut out);
                }
                radios |= features.checked && !document.is_text(*child);
                forms |= features.validity && !document.is_text(*child);
                // Which element is the root can change with the
                // document node's children, and the root's `display`
                // is blockified (M16): each of them, the root that was
                // and the root that is, is restyled.
                if *parent == document.root() {
                    for top in document.element_children(*parent) {
                        out.mark(document, top, Reach::Element);
                    }
                }
                // A MathML element's children are a script or a base, a
                // numerator or a denominator, by their place (D77): they
                // are restyled with what they hold.
                if document.namespace(*parent) == Some(&dom::Namespace::MathMl) {
                    out.mark(document, *parent, Reach::Subtree);
                }
            }
            // Its `Removed` and `Inserted` say what changed.
            Change::AttributeChanged { .. }
            | Change::TextChanged { .. }
            | Change::StateChanged { .. }
            | Change::ControlChanged { .. }
            | Change::Moved { .. }
            | Change::FlatTree { .. } => {}
        }
        match change {
            Change::Everything | Change::Moved { .. } => {}
            Change::Inserted { parent, child } => {
                let element = !document.is_text(*child);
                if document.parent(*child) == Some(*parent) {
                    if element {
                        out.mark(document, *child, Reach::Subtree);
                        let before = document.prev_sibling(*child);
                        let after = document.next_sibling(*child);
                        siblings(
                            document,
                            features,
                            *parent,
                            Some(before),
                            Some(after),
                            &mut out,
                        );
                    }
                } else if element {
                    // Moved on since: where it stood is not known.
                    siblings(document, features, *parent, None, None, &mut out);
                }
                if features.empty {
                    out.mark(document, *parent, Reach::Element);
                }
            }
            Change::Removed {
                parent,
                child,
                prev,
                next,
            } => {
                // A freed node's kind is no longer known: an element,
                // to be safe.
                if !document.is_text(*child) {
                    // A neighbour still beside the change point marks it;
                    // one moved since leaves it anywhere.
                    let anchor = |n: &Option<NodeId>| match n {
                        None => Some(None),
                        Some(n) if document.parent(*n) == Some(*parent) => Some(Some(*n)),
                        Some(_) => None,
                    };
                    siblings(
                        document,
                        features,
                        *parent,
                        anchor(prev),
                        anchor(next),
                        &mut out,
                    );
                }
                if features.empty {
                    out.mark(document, *parent, Reach::Element);
                }
                if !out.depths.in_flat_tree(document, *child) {
                    out.removed.push(*child);
                }
            }
            Change::AttributeChanged { element, name, old } => {
                attributes
                    .entry((*element, name.as_str()))
                    .or_insert(old.as_deref());
            }
            Change::TextChanged { node } => {
                if features.directionality
                    && let Some(parent) = document.parent(*node)
                {
                    auto_around(document, parent, &mut out);
                }
            }
            // A shadow root attached, or a slot's assigned nodes changed
            // (D68): what inherits from the node in the flat tree is
            // other, and so may be what matches there.
            Change::FlatTree { node } => out.mark(document, *node, Reach::Subtree),
            // The flags journaling a change of `:defined` or `:state()`
            // (D70), which no element has, are kept from every record.
            Change::StateChanged { element, old } => {
                states
                    .entry(*element)
                    .and_modify(|first| first.0 |= old.0 & ElementState::CUSTOM_CHANGES.0)
                    .or_insert(*old);
            }
            Change::ControlChanged { element } => {
                controls.push(*element);
                // A text control's value decides its auto
                // directionality.
                if features.directionality {
                    auto_around(document, *element, &mut out);
                }
            }
        }
    }
    if let Some(has) = has {
        let read = &has.read;
        let is_radio = |node: NodeId| {
            document.tag(node) == Some("input") && dom::forms::input_type(document, node) == "radio"
        };
        if read.checked {
            touched.extend(controls.iter().map(|&element| Touch::Node(element)));
            // A radio button's change is its group's.
            if controls.iter().any(|&element| is_radio(element)) {
                let root = document.root();
                touched.extend(
                    document
                        .subtree(root)
                        .filter(|&node| is_radio(node))
                        .map(Touch::Node),
                );
            }
        }
        for (&element, old) in &states {
            let changed = old.0 ^ document.state(element).0;
            if changed & (read.states_subject | read.states_ancestor | read.states_sibling) != 0 {
                touched.push(Touch::Node(element));
            }
        }
        for (&(element, name), &old) in &attributes {
            let new = document.attr(element, name);
            if new != old && read.mentions(name, old, new) {
                touched.push(Touch::Node(element));
            }
        }
        has_anchors(document, has, &touched, &mut subtrees, &mut out);
    }
    // A control's state restyles what reads it (M26.7): the element, as
    // far as an attribute's change would, and an option's select.
    if features.checked {
        for element in controls {
            // A radio button's change is its group's; a control's is
            // every form's and fieldset's (M26.9b, below).
            radios |= document.tag(element) == Some("input")
                && dom::forms::input_type(document, element) == "radio";
            forms |= features.validity;
            out.mark(document, element, Reach::Subtree);
            if document.tag(element) == Some("option")
                && let Some(select) = select_around(document, element)
            {
                out.mark(document, select, Reach::Subtree);
            }
            if let Some(parent) = document.parent(element)
                && (features.every_sibling || features.sibling_combinators)
            {
                for sibling in document.element_children(parent) {
                    out.mark(document, sibling, Reach::Subtree);
                }
            }
        }
    }
    // A state flag's change restyles as far as the selectors that read
    // it reach (M26.4): the element, its subtree, its later siblings.
    // Entering or leaving the top layer changes the element's computed
    // `position` and `display` and what its descendants inherit, and a
    // modal dialog's changes every node's inertness (gap batch H).
    let mut state_matcher = Matcher::new(document);
    for (element, old) in states {
        let changed = old.0 ^ document.state(element).0;
        if changed & ElementState::MODAL.0 != 0 {
            out.everything = true;
            return out;
        }
        if changed & ElementState::TOP_LAYER.0 != 0 {
            out.mark(document, element, Reach::Subtree);
        }
        if changed & features.states_ancestor != 0
            && features.state_reaches(&mut state_matcher, element, changed, At::Ancestor)
        {
            out.mark(document, element, Reach::Subtree);
        } else if changed & features.states_subject != 0
            // Whether a `content-visibility: auto` element skips its
            // contents is its own style's (gap batch H), which its
            // children's inherit.
            || changed & ElementState::RELEVANT.0 != 0
        {
            out.mark(document, element, Reach::Element);
        }
        if changed & features.states_sibling != 0
            && features.state_reaches(&mut state_matcher, element, changed, At::Sibling)
        {
            if let Some(parent) = document.parent(element)
                && features.every_sibling
            {
                for sibling in document.element_children(parent) {
                    out.mark(document, sibling, Reach::Subtree);
                }
            } else {
                let mut at = document.next_element_sibling(element);
                while let Some(sibling) = at {
                    out.mark(document, sibling, Reach::Subtree);
                    at = document.next_element_sibling(sibling);
                }
            }
        }
    }
    for ((element, name), old) in attributes {
        let new = document.attr(element, name);
        if new == old {
            continue;
        }
        let tag = document.tag(element);
        if features.lang && tag == Some("meta") && matches!(name, "http-equiv" | "content") {
            out.everything = true;
            return out;
        }
        if features.checked {
            if matches!(tag, Some("option" | "optgroup"))
                && matches!(name, "selected" | "disabled")
                && let Some(select) = select_around(document, element)
            {
                out.mark(document, select, Reach::Subtree);
            }
            radios |= name == "id"
                || (tag == Some("input") && matches!(name, "checked" | "name" | "type" | "form"));
        }
        forms |= features.validity && (name == "id" || VALIDITY_ATTRIBUTES.contains(&name));
        // The `inert` attribute makes the element and all it holds inert
        // (HTML section 6.3, gap batch H), whatever the sheets say of it.
        if name == "inert" {
            out.mark(document, element, Reach::Subtree);
        }
        if features.mentions(name, old, new) {
            out.mark(document, element, Reach::Subtree);
            if features.every_sibling {
                if let Some(parent) = document.parent(element) {
                    for sibling in document.element_children(parent) {
                        out.mark(document, sibling, Reach::Subtree);
                    }
                }
            } else if features.sibling_combinators {
                let mut at = document.next_element_sibling(element);
                while let Some(sibling) = at {
                    out.mark(document, sibling, Reach::Subtree);
                    at = document.next_element_sibling(sibling);
                }
            }
        } else if tag
            .is_some_and(|tag| crate::cascade::presentational_reaches_descendants(tag, name))
        {
            // A table's `border` and `cellpadding` its cells read, and
            // `body`'s `link` its links (D60).
            out.mark(document, element, Reach::Subtree);
        } else if name == "style"
            || name == "dir"
            || name == "lang"
            || tag.is_some_and(|tag| {
                crate::cascade::is_list_hint(tag, name)
                    || crate::cascade::is_img_hint(tag, name)
                    || crate::cascade::is_frame_hint(tag, name)
                    || crate::cascade::is_presentational_hint(tag, name)
            })
            || document
                .svg_tag(element)
                .is_some_and(|tag| crate::cascade::is_svg_hint(tag, name))
            || inline_reads_attributes(document, element)
        {
            out.mark(document, element, Reach::Element);
        }
    }
    if forms {
        let groups: Vec<NodeId> = document
            .subtree(document.root())
            .filter(|&node| matches!(document.tag(node), Some("form" | "fieldset")))
            .collect();
        for group in groups {
            out.mark(document, group, Reach::Element);
        }
    }
    if radios {
        let buttons: Vec<NodeId> = document
            .subtree(document.root())
            .filter(|&node| {
                document.tag(node) == Some("input")
                    && document
                        .attr(node, "type")
                        .is_some_and(|t| t.eq_ignore_ascii_case("radio"))
            })
            .collect();
        for button in buttons {
            out.mark(document, button, Reach::Element);
        }
    }
    out
}

/// Where something the arguments of a `:has()` read changed (D74).
#[derive(Debug, Clone, Copy)]
enum Touch {
    /// On this element: an attribute, a state, a control's state.
    Node(NodeId),
    /// Among this node's children: one inserted or removed, the element
    /// when one was (text has none to search).
    Children(NodeId, Option<NodeId>),
}

/// Restyles the anchors of a `:has()` whose answer the changes at
/// `touched` can have changed (D74): of the elements a search from one
/// can reach a touched place, those that have what its compound asks of
/// its type, id, classes and attributes, each as far as the selector its
/// `:has()` stands in reaches from there. A search of descendants
/// reaches a place from its ancestors; one of following siblings from
/// its preceding siblings, and one of their descendants from the
/// preceding siblings of its ancestors; a complex selector in a logical
/// combinator reads above the element it matches, which reaches a
/// place from below it. An element inserted or removed reaches its
/// parent and the parent's ancestors, and every sibling, whose places
/// among them it moved.
fn has_anchors(
    document: &Document,
    has: &HasFeatures,
    touched: &[Touch],
    subtrees: &mut Subtrees,
    out: &mut Invalidation,
) {
    dom::hook!("style::invalidation::has_anchors");
    if touched.is_empty() {
        return;
    }
    // Each touched place's reach: the elements a search from which can
    // reach it.
    let reaches: Vec<Vec<NodeId>> = touched
        .iter()
        .map(|touch| reach_of(document, has, *touch, out))
        .collect();
    let mut matcher = Matcher::new(document);
    for anchor in &has.anchors {
        let mut seen: HashSet<NodeId> = HashSet::new();
        for (touch, reach) in touched.iter().zip(&reaches) {
            // An element inserted or removed that this `:has()` cannot
            // find changes none of its answers (2026-12-08).
            if let Touch::Children(_, Some(child)) = *touch
                && !anchor.search.finds_in(document, child, subtrees)
            {
                continue;
            }
            for &candidate in reach {
                if !seen.insert(candidate)
                    || !anchor
                        .filter
                        .iter()
                        .all(|simple| matcher.matches_simple_selector(candidate, simple))
                {
                    continue;
                }
                match anchor.at {
                    At::Subject => out.mark(document, candidate, Reach::Element),
                    At::Ancestor => out.mark(document, candidate, Reach::Subtree),
                    At::Sibling => {
                        let mut at = document.next_element_sibling(candidate);
                        while let Some(sibling) = at {
                            out.mark(document, sibling, Reach::Subtree);
                            at = document.next_element_sibling(sibling);
                        }
                    }
                }
            }
        }
    }
}

/// The elements a `:has()` search from which can reach `touch`, in
/// [`has_anchors`]'s ways, each once.
fn reach_of(
    document: &Document,
    has: &HasFeatures,
    touch: Touch,
    out: &mut Invalidation,
) -> Vec<NodeId> {
    let mut candidates: Vec<NodeId> = Vec::new();
    let mut seen: HashSet<NodeId> = HashSet::new();
    let mut add = |node: NodeId, candidates: &mut Vec<NodeId>| {
        if document.is_element(node) && seen.insert(node) {
            candidates.push(node);
        }
    };
    let (node, inclusive) = match touch {
        Touch::Node(node) => (node, false),
        Touch::Children(parent, _) => (parent, true),
    };
    if !out.depths.in_flat_tree(document, node) {
        return candidates;
    }
    // The node and its ancestors, the node first when a child of it
    // changed: what a search of descendants reaches the change from.
    let up: Vec<NodeId> = std::iter::once(node)
        .filter(|_| inclusive)
        .chain(document.ancestors(node))
        .filter(|&n| document.is_element(n))
        .collect();
    if has.below {
        for &ancestor in &up {
            add(ancestor, &mut candidates);
        }
    }
    if has.beside {
        match touch {
            Touch::Node(node) => {
                let mut at = document.prev_element_sibling(node);
                while let Some(sibling) = at {
                    add(sibling, &mut candidates);
                    at = document.prev_element_sibling(sibling);
                }
            }
            Touch::Children(parent, _) => {
                for child in document.element_children(parent) {
                    add(child, &mut candidates);
                }
            }
        }
    }
    if has.beside_below {
        let from = match touch {
            Touch::Node(node) => document.ancestors(node).collect::<Vec<_>>(),
            Touch::Children(..) => up.clone(),
        };
        for ancestor in from {
            let mut at = document.prev_element_sibling(ancestor);
            while let Some(sibling) = at {
                add(sibling, &mut candidates);
                at = document.prev_element_sibling(sibling);
            }
        }
    }
    // What the complex selector reads above an element is its
    // ancestors or their preceding siblings: the touched node's
    // subtree and its later siblings'.
    if has.above
        && let Touch::Node(node) = touch
    {
        let mut at = Some(node);
        while let Some(sibling) = at {
            for below in document.subtree(sibling) {
                add(below, &mut candidates);
            }
            at = document.next_element_sibling(sibling);
        }
    }
    candidates
}

/// Restyles, with its subtree, the element whose auto directionality
/// text or a value changed at `node` can change (HTML section 3.2.6.4,
/// D74): the nearest of `node` and its ancestors that has a valid `dir`,
/// or is a `bdi` without one, when that is `auto`.
fn auto_around(document: &Document, node: NodeId, out: &mut Invalidation) {
    dom::hook!("style::invalidation::auto_around");
    let nearest = std::iter::once(node)
        .chain(document.ancestors(node))
        .filter(|&n| document.is_element(n))
        .find(|&n| {
            document.tag(n) == Some("bdi")
                || document.attr(n, "dir").is_some_and(|dir| {
                    ["ltr", "rtl", "auto"]
                        .iter()
                        .any(|valid| dir.eq_ignore_ascii_case(valid))
                })
        });
    if let Some(element) = nearest
        && document
            .attr(element, "dir")
            .is_none_or(|dir| dir.eq_ignore_ascii_case("auto"))
    {
        out.mark(document, element, Reach::Subtree);
    }
}

/// Whether `node` or a node under it is an element named `tag`.
fn holds(document: &Document, node: NodeId, tag: &str) -> bool {
    document
        .subtree(node)
        .any(|node| document.tag(node) == Some(tag))
}

/// The `select` that is `node` or its nearest ancestor that is one.
fn select_around(document: &Document, node: NodeId) -> Option<NodeId> {
    std::iter::once(node)
        .chain(document.ancestors(node))
        .find(|&node| document.tag(node) == Some("select"))
}

/// What a child inserted under or removed from `parent` restyles for
/// the pseudo-classes that read past an element (M16): the parent's
/// subtree when it is a `fieldset` and `:disabled` or `:enabled` is in
/// use, since its first legend may have changed; the subtree of the
/// `select` around it when `:checked` is, since its options may have.
fn around_child(
    document: &Document,
    features: &SelectorFeatures,
    parent: NodeId,
    out: &mut Invalidation,
) {
    if features.fieldsets && document.tag(parent) == Some("fieldset") {
        out.mark(document, parent, Reach::Subtree);
    }
    if features.checked
        && let Some(select) = select_around(document, parent)
    {
        out.mark(document, select, Reach::Subtree);
    }
}

/// Marks the element children of `parent` that a child inserted or
/// removed at a point among them can restyle, with their subtrees:
/// those after the point when sibling combinators or positions counted
/// from the start are in use, those before it when positions counted
/// from the end are, all of them when every sibling counts. `before`
/// and `after` are the point's neighbours, `Some(None)` at an end and
/// `None` when not known — every child on that side then.
fn siblings(
    document: &Document,
    features: &SelectorFeatures,
    parent: NodeId,
    before: Option<Option<NodeId>>,
    after: Option<Option<NodeId>>,
    out: &mut Invalidation,
) {
    // Each with its subtree if it can match a compound whose position
    // reaches descendants; else alone, its children following as its
    // style changes.
    let mut matcher = Matcher::new(document);
    let mut mark = |node: NodeId, out: &mut Invalidation| {
        let reach = if features.position_reaches(&mut matcher, node) {
            Reach::Subtree
        } else {
            Reach::Element
        };
        out.mark(document, node, reach);
    };
    let all = features.every_sibling
        || (before.is_none() && (features.counts_from_end || features.adjacent))
        || (after.is_none()
            && (features.sibling_combinators || features.counts_from_start || features.adjacent));
    if all {
        let children: Vec<NodeId> = document.element_children(parent).collect();
        for child in children {
            mark(child, out);
        }
        return;
    }
    if features.sibling_combinators || features.counts_from_start {
        let mut at = after.flatten();
        while let Some(node) = at {
            mark(node, out);
            at = document.next_sibling(node);
        }
    }
    if features.counts_from_end {
        let mut at = before.flatten();
        while let Some(node) = at {
            mark(node, out);
            at = document.prev_sibling(node);
        }
    }
    // The elements now beside the place, the first, last or only one
    // that it may have become or stopped being.
    if features.adjacent {
        let mut at = before.flatten();
        while let Some(node) = at {
            if document.is_element(node) {
                mark(node, out);
                break;
            }
            at = document.prev_sibling(node);
        }
        let mut at = after.flatten();
        while let Some(node) = at {
            if document.is_element(node) {
                mark(node, out);
                break;
            }
            at = document.next_sibling(node);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::computed::{Color, Direction, Display};
    use crate::selector_matching::PseudoElement;
    use crate::{CascadeContext, Restyle, Styles, Stylesheets};

    /// The document `html` parses to, `css` prepared as its one sheet,
    /// and its styles.
    fn setup(html: &str, css: &str) -> (Document, Stylesheets, Styles) {
        let node = html::parse_document(html).expect("never fails");
        let document = Document::from_node(&node);
        let sheets = Stylesheets::new(vec![css::parse_stylesheet(css).expect("valid")]);
        let styles = sheets.cascade(&document, &CascadeContext::default());
        (document, sheets, styles)
    }

    /// Applies `f` to the document, restyles by the changes it made, and
    /// checks the result against a full cascade: every element in the
    /// tree styled alike, nothing outside it styled. Returns what the
    /// restyle did.
    fn change(
        document: &mut Document,
        sheets: &Stylesheets,
        styles: &mut Styles,
        f: impl FnOnce(&mut Document),
    ) -> Restyle {
        f(document);
        let changes = document.take_changes();
        let context = CascadeContext::default();
        let restyle = sheets.restyle(document, &context, styles, &changes);
        let full = sheets.cascade(document, &context);
        for node in document.subtree(document.root()) {
            assert_eq!(styles.get(node), full.get(node), "{:?}", document.tag(node));
            assert_eq!(
                styles.pseudo_styles(node),
                full.pseudo_styles(node),
                "{:?}'s pseudo-elements",
                document.tag(node)
            );
        }
        assert_eq!(styles.uses_viewport_units, full.uses_viewport_units);
        restyle
    }

    fn by_id(document: &Document, id: &str) -> NodeId {
        document
            .subtree(document.root())
            .find(|&n| document.attr(n, "id") == Some(id))
            .unwrap_or_else(|| panic!("#{id}"))
    }

    #[test]
    fn a_change_of_a_transform_or_an_opacity_alone_is_composited() {
        // M22.4: the restyle sorts the changes it makes. One of the
        // composited properties alone, which leaves the box what it was
        // to layout, is listed with the effects it replaces and its new
        // ones, an element's or a pseudo-element's, and the element is
        // not listed as changed; any other is a change.
        let (mut document, sheets, mut styles) = setup(
            "<div id=d><p id=p>text</p></div><span id=e></span><section id=f></section>\
             <section id=g></section><div id=h></div>",
            "div { rotate: 0deg; opacity: 0.9 } .turned { rotate: 30deg } .faded { opacity: 0.5 } \
             .wide { width: 10px } .flat { rotate: none } .origin { transform-origin: 0 0 } \
             div::after { content: 'z' } #e, #h { opacity: 1; rotate: 0deg } \
             #e.faded, #h.faded { opacity: 0.5 } \
             #f { transform-style: preserve-3d; will-change: opacity } #f.faded { opacity: 0.5 } \
             #g { will-change: transform } #g.turned { rotate: 30deg } \
             p::before { content: 'x'; translate: 0 0 } .turned p::before { translate: 0 5px }",
        );
        let [d, p, e, f, g, h] = ["d", "p", "e", "f", "g", "h"].map(|id| by_id(&document, id));
        let effects = |styles: &Styles| styles.get(d).unwrap().effects.clone().unwrap();
        let old = effects(&styles);
        let restyle = change(&mut document, &sheets, &mut styles, |doc| {
            doc.set_attribute(d, "class", "turned").unwrap();
        });
        assert!(restyle.changed.is_empty(), "{restyle:?}");
        let sorted: Vec<_> = restyle
            .composited
            .iter()
            .map(|c| (c.node, c.pseudo, c.transformed))
            .collect();
        assert_eq!(
            sorted,
            vec![(d, None, true), (p, Some(PseudoElement::Before), true)]
        );
        assert!(Arc::ptr_eq(&restyle.composited[0].old, &old));
        assert!(Arc::ptr_eq(&restyle.composited[0].new, &effects(&styles)));
        // An opacity's change changes no transform.
        let restyle = change(&mut document, &sheets, &mut styles, |doc| {
            doc.set_attribute(d, "class", "turned faded").unwrap();
        });
        let sorted: Vec<_> = restyle
            .composited
            .iter()
            .map(|c| (c.node, c.transformed))
            .collect();
        assert_eq!((restyle.changed, sorted), (Vec::new(), vec![(d, false)]));
        // A width is read by layout; a transform's origin, outside the
        // composited properties, is not composited; with no transform
        // the box is no longer a containing block.
        for class in ["turned origin", "turned faded wide", "turned", "flat"] {
            let restyle = change(&mut document, &sheets, &mut styles, |doc| {
                doc.set_attribute(d, "class", class).unwrap();
            });
            assert_eq!(restyle.changed, vec![d], "{class}");
            assert!(restyle.composited.iter().all(|c| c.node != d), "{class}");
        }
        // An opacity from 1 makes a stacking context of a box no
        // transform applies to, an inline box's, which the cascade
        // cannot tell from an inline replaced element's; it flattens a
        // box's 3D content; and a transform makes a containing block,
        // whatever `will-change` makes the box already.
        for (element, class) in [(e, "faded"), (f, "faded"), (g, "turned")] {
            let restyle = change(&mut document, &sheets, &mut styles, |doc| {
                doc.set_attribute(element, "class", class).unwrap();
            });
            assert_eq!(restyle.changed, vec![element], "{class}");
        }
        // A block's, which its transform makes a stacking context
        // already, is composited.
        let restyle = change(&mut document, &sheets, &mut styles, |doc| {
            doc.set_attribute(h, "class", "faded").unwrap();
        });
        assert!(restyle.changed.is_empty(), "{restyle:?}");
        assert_eq!(restyle.composited.len(), 1);
    }

    #[test]
    fn an_element_becoming_the_root_is_restyled_as_the_root() {
        // Two top-level elements: the span is inline until the div
        // before it goes, and the root's `display` is blockified.
        let mut document = Document::from_node(&dom::Node::document(vec![
            dom::Element::new("div").into(),
            dom::Element::new("span").into(),
        ]));
        let sheets = Stylesheets::new(vec![css::parse_stylesheet("span { color: #f00 }").unwrap()]);
        let mut styles = sheets.cascade(&document, &CascadeContext::default());
        let root = document.root();
        let (div, span) = (
            document.first_child(root).unwrap(),
            document.last_child(root).unwrap(),
        );
        assert_eq!(styles.get(span).unwrap().display, Display::Inline);
        let restyle = change(&mut document, &sheets, &mut styles, |d| {
            d.remove_child(root, div).unwrap();
        });
        assert!(!restyle.full);
        assert_eq!(styles.get(span).unwrap().display, Display::Block);
        // The DOM takes no second element back (D58).
        change(&mut document, &sheets, &mut styles, |d| {
            assert!(d.insert_before(root, div, Some(span)).is_err());
        });
        assert_eq!(styles.get(span).unwrap().display, Display::Block);
    }

    /// A rule nested deep in lists of several selectors has its parent
    /// rules' lists walked once each, not once for each way down to them:
    /// fourteen deep in lists of four took 4^14 walks, the nightly
    /// fuzzing's timeout (a sheet of twenty, 2026-11-18). Still every
    /// class of every level counts.
    #[test]
    fn a_rule_nested_deep_in_lists_has_its_features_gathered_at_once() {
        let depth = 14;
        let mut source = String::new();
        for level in 0..depth {
            source.push_str(&format!(".a{level}, .b{level}, h1, h2 {{ margin: 0; "));
        }
        let sheet = css::parse_stylesheet(&source).unwrap();
        let began = std::time::Instant::now();
        let sheets = Stylesheets::new(vec![sheet]);
        let took = began.elapsed();
        assert!(took < std::time::Duration::from_secs(6), "{took:?}");
        let f = sheets.features();
        for level in 0..depth {
            assert!(f.classes.contains(&format!("a{level}")), "a{level}");
            assert!(f.classes.contains(&format!("b{level}")), "b{level}");
        }
    }

    #[test]
    fn the_features_are_gathered_from_every_selector_nested_ones_included() {
        let sheets = Stylesheets::new(vec![
            css::parse_stylesheet(
                ".a #b [c] { x: y } :not(.d) :is(#e) :where([f]) { x: y }
                 :nth-child(2 of .g) { x: y } p ~ q { x: y } :empty { x: y }
                 .h::before:not(:hover), [i] .j:after { x: y }",
            )
            .unwrap(),
        ]);
        let f = sheets.features();
        // A pseudo-element's originating element is matched as any
        // element is, so its selector's features count.
        for class in ["a", "d", "g", "h", "j"] {
            assert!(f.classes.contains(class), "{class}");
        }
        assert!(f.ids.contains("b") && f.ids.contains("e"));
        assert!(["c", "f", "i"].iter().all(|a| f.attributes.contains(*a)));
        // The UA sheet's own: `input[type=hidden i]` and the like.
        assert!(f.attributes.contains("type"));
        assert!(f.sibling_combinators && f.every_sibling && f.empty);
        assert!(!f.counts_from_start && !f.counts_from_end);
        let plain = Stylesheets::new(vec![css::parse_stylesheet("p { x: y }").unwrap()]);
        assert!(!plain.features().sibling_combinators && !plain.features().empty);
    }

    #[test]
    fn an_attribute_no_selector_names_restyles_nothing() {
        let (mut d, sheets, mut styles) =
            setup("<div id=x class=a><p>one</p></div>", ".b { color: #f00 }");
        let x = by_id(&d, "x");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "class", "c").unwrap();
            // Not `title`, which the user agent sheet's `abbr[title]`
            // names (M21.7).
            d.set_attribute(x, "data-t", "t").unwrap();
        });
        assert_eq!((r.full, r.computed), (false, 0));
        // Changed and changed back: nothing either.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "class", "b").unwrap();
            d.set_attribute(x, "class", "c").unwrap();
        });
        assert_eq!(r.computed, 0);
    }

    #[test]
    fn a_state_restyles_as_far_as_the_selectors_that_read_it_reach() {
        let (mut d, sheets, mut styles) = setup(
            "<div id=a><p id=b>x</p><p id=c>y</p></div>\
             <div id=d><span id=e>z</span></div><p id=f>w</p>",
            "#b:hover { color: #f00 } :is(#d:hover) span { color: #00f } \
             #b:focus + p { color: #0f0 } p::before:focus-within { content: 'x' }              #c:target { color: #0ff }",
        );
        let set = |d: &mut Document, id: &str, state: ElementState| {
            let node = by_id(d, id);
            d.set_state(node, state).unwrap();
        };
        // In the subject: the element alone, and its children only when
        // its style changes, which #a's does not.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            set(d, "a", ElementState::TARGET)
        });
        assert_eq!((r.computed, r.changed.len()), (1, 0));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            set(d, "b", ElementState::HOVER)
        });
        assert_eq!((r.computed, r.changed.len()), (1, 1));
        // Before a descendant combinator: the subtree.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            set(d, "d", ElementState::HOVER)
        });
        assert_eq!((r.computed, r.changed.len()), (2, 1));
        // Before a sibling combinator: the later siblings, the element
        // itself not, since no subject reads that flag.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            set(d, "b", ElementState::HOVER.with(ElementState::FOCUS, true))
        });
        assert_eq!((r.computed, r.changed.len()), (1, 1));
        // After a pseudo-element: its element.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            set(d, "f", ElementState::FOCUS_WITHIN)
        });
        assert_eq!(r.computed, 1);
        // A flag no selector reads restyles nothing.
        let (mut d, sheets, mut styles) = setup("<div id=a><p>x</p></div>", "p { color: #f00 }");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            set(d, "a", ElementState::HOVER.with(ElementState::TARGET, true))
        });
        assert_eq!(r.computed, 0);
    }

    #[test]
    fn a_state_read_at_an_ancestor_restyles_the_subtrees_of_what_can_match_alone() {
        // 2026-12-09, Plex: a hover moving within a list set the flag on
        // every ancestor up to `html`, and a `.group:hover .x` rule made
        // each restyle its subtree, the whole document.
        let (mut d, sheets, mut styles) = setup(
            "<div id=page><div id=g class=group><p id=x class=x>a</p></div>             <ul id=list><li id=i><span>b</span><span>c</span></li></ul></div>",
            ".group:hover .x { color: #f00 }",
        );
        let set = |d: &mut Document, ids: &[&str], state: ElementState| {
            for id in ids {
                let node = by_id(d, id);
                d.set_state(node, state).unwrap();
            }
        };
        // Hovered, none of them a group: nothing restyled.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            set(d, &["i", "list", "page"], ElementState::HOVER)
        });
        assert_eq!(r.computed, 0, "{:?}", r.changed);
        // The group hovered: its subtree.
        let x = by_id(&d, "x");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            set(d, &["g"], ElementState::HOVER)
        });
        assert!(r.changed.contains(&x), "{:?}", r.changed);
        assert_eq!(r.computed, 2);
    }

    #[test]
    fn a_position_read_in_the_subject_restyles_an_insertions_neighbour_alone() {
        // 2026-12-09, Plex: a script put in `body` and taken out restyled
        // the app's root beside it with its whole subtree, for rules
        // reading `:first-child` and `:last-child` in their subjects only.
        let (mut d, sheets, mut styles) = setup(
            "<ul id=u><li id=a><span>1</span><span>2</span><span>3</span></li></ul>",
            "li:first-child { border-top: 1px solid } li:last-child { border-bottom: 1px solid }",
        );
        let (u, a) = (by_id(&d, "u"), by_id(&d, "a"));
        let li = d.create_element("li").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.insert_before(u, li, Some(a)).unwrap();
        });
        // The new item and its neighbour; the neighbour's spans not,
        // nothing they inherit having changed.
        assert_eq!(r.computed, 2, "{:?}", r.changed);
        assert!(r.changed.contains(&a));
        // Read at an ancestor's place, the neighbour's subtree.
        let (mut d, sheets, mut styles) = setup(
            "<ul id=u><li id=a><span id=s>1</span><span>2</span></li></ul>",
            "li:first-child span { color: #f00 }",
        );
        let (u, a, s) = (by_id(&d, "u"), by_id(&d, "a"), by_id(&d, "s"));
        let li = d.create_element("li").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.insert_before(u, li, Some(a)).unwrap();
        });
        assert!(r.changed.contains(&s), "{:?}", r.changed);
        // Plex's: a rule reading a position at an ancestor's place, but
        // of an `li`, and a script put in `body` beside the app's root,
        // which no such compound matches: the root alone.
        let (mut d, sheets, mut styles) = setup(
            "<div id=app class=app><p>1</p><p>2</p><p>3</p></div>",
            "li:not(:only-child) span { color: #f00 } .app:last-child { border-top: 1px solid }",
        );
        let app = by_id(&d, "app");
        let body = d.parent(app).expect("body");
        let script = d.create_element("script").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(body, script).unwrap();
        });
        assert!(r.changed.contains(&app), "{:?}", r.changed);
        assert_eq!(r.computed, 2, "the script and the root: {:?}", r.changed);
    }

    #[test]
    fn a_has_reading_siblings_is_moved_by_an_insertion_beside_its_subjects_ancestors() {
        // WPT's is-pseudo-containing-complex-in-has: an element put in
        // before `#pp` breaks `.p + .c` for `#parent`'s descendant, and
        // `.green:has(...)` inside `#parent` answers otherwise. No other
        // rule here reads siblings: the `:has()` alone restyles the
        // parent's children whole (2026-12-09).
        let (mut d, sheets, mut styles) = setup(
            "<div id=outer><div class=p></div><div id=pp class=c></div>             <div id=parent class=d><div id=scope class=green>             <div id=child class=d><div id=e class=e></div></div></div></div></div>",
            "div { color: #808080 } .green:has(#e:is(.p + .c ~ .d .e)) { color: #008000 }",
        );
        let (outer, pp, scope) = (by_id(&d, "outer"), by_id(&d, "pp"), by_id(&d, "scope"));
        let x = d.create_element("div").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.insert_before(outer, x, Some(pp)).unwrap();
        });
        assert!(r.changed.contains(&scope), "{:?}", r.changed);
    }

    #[test]
    fn a_sibling_combinator_restyles_subtrees_only_where_it_reaches_down() {
        // `.a + .b`: the element after the place alone; `.a + .b span`:
        // with its subtree.
        let page = "<div id=p><i id=x class=a></i><p id=b class=b><span id=s>1</span><span>2</span></p></div>";
        let (mut d, sheets, mut styles) = setup(page, ".a + .b { border-top: 1px solid }");
        let (p, x) = (by_id(&d, "p"), by_id(&d, "x"));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.remove_child(p, x).unwrap();
        });
        assert_eq!(r.computed, 1, "{:?}", r.changed);
        let (mut d, sheets, mut styles) = setup(page, ".a + .b span { color: #f00 }");
        let (p, x, s) = (by_id(&d, "p"), by_id(&d, "x"), by_id(&d, "s"));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.remove_child(p, x).unwrap();
        });
        assert!(r.changed.contains(&s), "{:?}", r.changed);
    }

    #[test]
    fn a_named_class_restyles_the_element_and_its_subtree() {
        let (mut d, sheets, mut styles) = setup(
            "<div id=x><p>one</p><p>two</p></div><div id=y></div>",
            ".b p { color: #f00 }",
        );
        let x = by_id(&d, "x");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "class", "b").unwrap();
        });
        assert_eq!(r.computed, 3, "the div and its two paragraphs");
        assert_eq!(r.changed.len(), 2, "the paragraphs turned red");
    }

    #[test]
    fn a_style_attribute_restyles_the_element_and_what_inherits_its_change() {
        let (mut d, sheets, mut styles) =
            setup("<div id=x><p>one</p><p>two</p></div>", "p { margin: 0 }");
        let x = by_id(&d, "x");
        // A property the children inherit reaches them.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "style", "color: #00f").unwrap();
        });
        assert_eq!((r.computed, r.changed.len()), (3, 3));
        // One they do not inherit leaves them as they were, and they are
        // not restyled: none of them takes a property it does not inherit
        // by `inherit` (G254).
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "style", "color: #00f; padding: 4px")
                .unwrap();
        });
        assert_eq!((r.computed, r.changed.len()), (1, 1));
        // A style attribute set to what it was restyles nothing.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "style", "color: #00f").unwrap();
            d.set_attribute(x, "style", "color: #00f; padding: 4px")
                .unwrap();
        });
        assert_eq!(r.computed, 0);
    }

    #[test]
    fn a_child_that_inherits_a_property_explicitly_is_restyled_for_it() {
        // G254: a child that takes its parent's border colour by
        // `inherit` is restyled for a change of it; its sibling, which
        // takes nothing it does not inherit, is not.
        let (mut d, sheets, mut styles) = setup(
            "<div id=x><p id=y>one</p><p>two</p></div>",
            "#y { border: 1px solid; border-color: inherit }",
        );
        let x = by_id(&d, "x");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "style", "border-color: #00f").unwrap();
        });
        assert_eq!((r.computed, r.changed.len()), (2, 2));
    }

    #[test]
    fn a_list_attribute_restyles_its_element() {
        // HTML's list hints (M21.6): `start` on an `ol` resets
        // `list-item`, and `type` on an `li` gives its style, which its
        // marker inherits.
        let (mut d, sheets, mut styles) = setup("<ol id=x><li id=y>a</li></ol><p id=z>b</p>", "");
        let (x, y, z) = (by_id(&d, "x"), by_id(&d, "y"), by_id(&d, "z"));
        // The `ol`'s `counter-reset`, which its `li` does not inherit (the
        // box tree counts the items again): the `ol` alone (G254).
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "start", "4").unwrap();
        });
        assert_eq!((r.computed, r.changed.len()), (1, 1));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(y, "type", "I").unwrap();
        });
        assert_eq!((r.computed, r.changed.len()), (1, 1));
        // On another element it is no hint.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(z, "start", "4").unwrap();
        });
        assert_eq!(r.computed, 0);
    }

    #[test]
    fn a_presentational_attribute_restyles_its_element_or_what_reads_it() {
        // D60: `bgcolor` on a cell restyles the cell; `cellpadding` on a
        // table its cells too; `hidden` the element.
        let (mut d, sheets, mut styles) = setup(
            "<table id=t><tr><td id=c>a</td><td>b</td></tr></table><p id=p>p</p>",
            "",
        );
        let (t, c, p) = (by_id(&d, "t"), by_id(&d, "c"), by_id(&d, "p"));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(c, "bgcolor", "red").unwrap();
        });
        assert_eq!(r.changed.len(), 1);
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(t, "cellpadding", "4").unwrap();
        });
        assert_eq!(r.changed.len(), 2, "both cells");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(p, "hidden", "").unwrap();
        });
        assert_eq!(r.changed.len(), 1);
    }

    #[test]
    fn an_img_dimension_attribute_restyles_its_element() {
        // HTML's dimension hints (M23.2): `width` and `height` on an
        // `img` are its `width`, `height` and `aspect-ratio`.
        let (mut d, sheets, mut styles) = setup("<img id=x><p id=z>b</p>", "");
        let (x, z) = (by_id(&d, "x"), by_id(&d, "z"));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "width", "40").unwrap();
        });
        assert_eq!((r.computed, r.changed.len()), (1, 1));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "alt", "a").unwrap();
        });
        assert_eq!(r.computed, 0);
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(z, "height", "4").unwrap();
        });
        assert_eq!(r.computed, 0);
    }

    #[test]
    fn an_svg_presentation_attribute_restyles_its_element() {
        // SVG's presentation attributes (M32): any SVG element's, the
        // geometry's on the elements that have it; an inherited value
        // changed restyles the children too.
        let (mut d, sheets, mut styles) =
            setup("<svg><g id=x><rect id=y></rect></g></svg><p id=z>b</p>", "");
        let (x, y, z) = (by_id(&d, "x"), by_id(&d, "y"), by_id(&d, "z"));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "fill", "red").unwrap();
        });
        assert_eq!((r.computed, r.changed.len()), (2, 2));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(y, "rx", "4").unwrap();
        });
        assert_eq!((r.computed, r.changed.len()), (1, 1));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "rx", "4").unwrap();
        });
        assert_eq!(r.computed, 0);
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(z, "fill", "red").unwrap();
        });
        assert_eq!(r.computed, 0);
    }

    #[test]
    fn an_insertion_into_a_mathml_element_restyles_its_children() {
        // D77: a script is one by its place, which the insertion moves.
        let (mut d, sheets, mut styles) = setup(
            "<math><msub id=x><mi id=b>x</mi><mn id=s>2</mn></msub></math>",
            "",
        );
        let (x, b, s) = (by_id(&d, "x"), by_id(&d, "b"), by_id(&d, "s"));
        let size = |styles: &crate::Styles, n| styles.get(n).map(|s| s.font_size_px);
        assert_eq!(size(&styles, b), Some(16.0));
        change(&mut d, &sheets, &mut styles, |d| {
            let first = d.create_element("mi").unwrap();
            let at = d.first_child(x);
            d.insert_before(x, first, at).unwrap();
        });
        assert!(size(&styles, b).is_some_and(|f| f < 16.0), "now a script");
        assert!(size(&styles, s).is_some_and(|f| f < 16.0));
    }

    #[test]
    fn an_insertion_restyles_the_new_subtree_and_the_siblings_selectors_reach() {
        // No sibling or structural selector: the new element alone.
        let (mut d, sheets, mut styles) = setup(
            "<div id=x><p>1</p><p>2</p><p>3</p></div>",
            "p { margin: 0 }",
        );
        let x = by_id(&d, "x");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            let p = d.create_element("p").unwrap();
            let first = d.first_child(x);
            d.insert_before(x, p, first).unwrap();
        });
        assert_eq!(r.computed, 1);
        // `p + p`: those after the new one too.
        let (mut d, sheets, mut styles) = setup(
            "<div id=x><p>1</p><p>2</p><p>3</p></div>",
            "p + p { color: #f00 }",
        );
        let x = by_id(&d, "x");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            let p = d.create_element("p").unwrap();
            let first = d.first_child(x);
            d.insert_before(x, p, first).unwrap();
        });
        assert_eq!(r.computed, 4, "the new p and the three after it");
        // `:last-child`: the one an append ends after, not those before
        // it (2026-12-08).
        let (mut d, sheets, mut styles) = setup(
            "<div id=x><p>1</p><p>2</p><p>3</p></div>",
            "p:last-child { color: #f00 }",
        );
        let x = by_id(&d, "x");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            let p = d.create_element("p").unwrap();
            d.append_child(x, p).unwrap();
        });
        assert_eq!(r.computed, 2, "the new p and the old last");
        // `:nth-last-child()` counts: those before an append.
        let (mut d, sheets, mut styles) = setup(
            "<div id=x><p>1</p><p>2</p><p>3</p></div>",
            "p:nth-last-child(2) { color: #f00 }",
        );
        let x = by_id(&d, "x");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            let p = d.create_element("p").unwrap();
            d.append_child(x, p).unwrap();
        });
        assert_eq!(r.computed, 4, "the new p and the three before it");
        // `:empty`: the parent, whatever the child.
        let (mut d, sheets, mut styles) =
            setup("<div id=x></div>", ":empty { background-color: #0f0 }");
        let x = by_id(&d, "x");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            let text = d.create_text("t").unwrap();
            d.append_child(x, text).unwrap();
        });
        assert_eq!((r.computed, r.changed.len()), (1, 1));
    }

    #[test]
    fn a_removal_forgets_the_subtree_and_restyles_what_it_stood_beside() {
        let (mut d, sheets, mut styles) = setup(
            "<div id=x><p>1</p><p id=two><b>b</b></p><p>3</p></div>",
            "p + p { color: #f00 }",
        );
        let (x, two) = (by_id(&d, "x"), by_id(&d, "two"));
        let b = d.first_child(two).unwrap();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.remove_child(x, two).unwrap();
        });
        assert_eq!(r.computed, 1, "the p after it");
        assert_eq!((styles.get(two), styles.get(b)), (None, None));
        // Put back elsewhere: restyled there.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(x, two).unwrap();
        });
        assert_eq!(r.computed, 2, "the p and its b");
    }

    #[test]
    fn a_change_to_the_root_font_size_cascades_the_whole_document() {
        let (mut d, sheets, mut styles) =
            setup("<p id=x style=\"width: 2rem\">a</p>", "p { margin: 0 }");
        let html = d.document_element().unwrap();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(html, "style", "font-size: 20px").unwrap();
        });
        assert!(r.full, "rem changed for every element");
    }

    #[test]
    fn a_new_viewport_unit_is_recorded() {
        let (mut d, sheets, mut styles) = setup("<p id=x>a</p>", "p { margin: 0 }");
        assert!(!styles.uses_viewport_units);
        let x = by_id(&d, "x");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "style", "width: 10vw").unwrap();
        });
        assert!(!r.full);
        assert!(styles.uses_viewport_units);
    }
    // ---- M16: the pseudo-classes that read past an element ---------------

    /// The nodes, in no order: elements one depth apart are restyled in
    /// no order.
    fn set(nodes: &[NodeId]) -> HashSet<NodeId> {
        nodes.iter().copied().collect()
    }

    #[test]
    fn a_change_to_an_attribute_of_a_namespace_is_read_by_its_local_name() {
        // D67: `[x|k]` names the local name; the journal the qualified one.
        let sheets = Stylesheets::new(vec![
            css::parse_stylesheet("@namespace x url(urn:x); [x|k] {}").unwrap(),
        ]);
        let f = sheets.features();
        assert!(f.mentions("p:k", None, Some("v")));
        assert!(f.mentions("k", None, Some("v")));
        assert!(!f.mentions("p:other", None, Some("v")));
    }

    #[test]
    fn the_new_pseudo_classes_count_what_they_read() {
        let sheets = Stylesheets::new(vec![
            css::parse_stylesheet(":lang(en) {} :any-link {} :enabled {} :checked {} :optional {}")
                .unwrap(),
        ]);
        let f = sheets.features();
        assert!(f.lang && f.fieldsets && f.checked);
        for name in [
            "lang", "href", "disabled", "checked", "selected", "type", "multiple", "size",
            "required",
        ] {
            assert!(f.attributes.contains(name), "{name}");
        }
        // The UA sheet's `:link` reads `href`, and its form controls'
        // `:disabled` and a list box's `:checked` theirs (M26.7), without
        // the rest.
        let plain = Stylesheets::new(Vec::new());
        let f = plain.features();
        assert!(f.attributes.contains("href"));
        assert!(f.fieldsets && f.checked);
        assert!(!f.lang);
    }

    #[test]
    fn a_lang_change_restyles_the_subtree_and_a_pragma_change_the_document() {
        let (mut d, sheets, mut styles) = setup(
            "<meta id=m http-equiv=content-language content=fr>\
             <div id=x><p>one</p></div><p id=y>two</p>",
            ":lang(de) { color: #f00 } :lang(fr) { margin: 0 }",
        );
        let x = by_id(&d, "x");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "lang", "de").unwrap();
        });
        assert!(!r.full);
        assert_eq!(r.computed, 2, "the div and its paragraph");
        let m = by_id(&d, "m");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(m, "content", "de").unwrap();
        });
        assert!(r.full, "the pragma's content");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(m, "http-equiv", "refresh").unwrap();
        });
        assert!(r.full, "the pragma's name");
        let head = d.parent(m).unwrap();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.remove_child(head, m).unwrap()
        });
        assert!(r.full, "a meta removed");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(head, m).unwrap()
        });
        assert!(r.full, "a meta inserted");
        // Anything else inserted, a meta's other attributes and a meta
        // without `:lang()` in use cascade nothing whole.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            let p = d.create_element("p").unwrap();
            d.append_child(x, p).unwrap();
            d.set_attribute(m, "name", "x").unwrap();
        });
        assert!(!r.full);
        let (mut d, sheets, mut styles) =
            setup("<meta id=m http-equiv=content-language content=fr>", "p {}");
        let m = by_id(&d, "m");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(m, "content", "de").unwrap();
        });
        assert!(!r.full);
    }

    #[test]
    fn a_colour_scheme_meta_changed_cascades_the_document_whole() {
        // Gap batch E, D49: what `color-scheme: normal` is everywhere.
        let (mut d, sheets, mut styles) = setup(
            "<meta id=m name=color-scheme content=light><p id=p>x</p>",
            "",
        );
        let m = by_id(&d, "m");
        let p = by_id(&d, "p");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(m, "content", "dark").unwrap();
        });
        assert!(r.full, "the meta's content");
        assert_eq!(styles.get(p).unwrap().color, Color::rgb8(255, 255, 255));
        let head = d.parent(m).unwrap();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.remove_child(head, m).unwrap()
        });
        assert!(r.full, "the meta removed");
        assert_eq!(styles.get(p).unwrap().color, Color::BLACK);
        // Another meta's attribute leaves it be.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(p, "title", "t").unwrap();
        });
        assert!(!r.full);
    }

    #[test]
    fn a_freed_node_may_have_held_a_meta() {
        let (mut d, sheets, mut styles) = setup(
            "<div id=x><p id=y>one</p></div>",
            ":lang(de) { color: #f00 }",
        );
        let (x, y) = (by_id(&d, "x"), by_id(&d, "y"));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.remove_child(x, y).unwrap();
            d.free(y).unwrap();
        });
        assert!(r.full);
    }

    #[test]
    fn a_child_of_a_fieldset_inserted_or_removed_restyles_the_fieldset() {
        let (mut d, sheets, mut styles) = setup(
            "<fieldset id=f disabled><legend id=l><input id=a></legend><input id=b></fieldset>\
             <div id=d><input></div>",
            "input:disabled { color: #f00 }",
        );
        let (f, l, a) = (by_id(&d, "f"), by_id(&d, "l"), by_id(&d, "a"));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            let legend = d.create_element("legend").unwrap();
            d.insert_before(f, legend, Some(l)).unwrap();
        });
        assert!(!r.full);
        assert!(r.changed.contains(&a), "a is no longer in the first legend");
        let first = d.first_child(f).unwrap();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.remove_child(f, first).unwrap()
        });
        assert!(r.changed.contains(&a), "a is in the first legend again");
        // Under anything but a fieldset, nothing more than before.
        let div = by_id(&d, "d");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            let legend = d.create_element("legend").unwrap();
            d.append_child(div, legend).unwrap();
        });
        assert_eq!(r.computed, 1, "the legend alone");
    }

    #[test]
    fn an_option_changed_or_moved_restyles_its_select() {
        let (mut d, sheets, mut styles) = setup(
            "<select id=s><optgroup id=g><option id=a>1</option></optgroup>\
             <option id=b>2</option></select><p>x</p>",
            "option:checked { color: #f00 }",
        );
        let (a, b, g) = (by_id(&d, "a"), by_id(&d, "b"), by_id(&d, "g"));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(b, "selected", "").unwrap();
        });
        assert_eq!(set(&r.changed), set(&[a, b]), "a unselected, b selected");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.remove_attribute(b, "selected").unwrap();
        });
        assert_eq!(set(&r.changed), set(&[a, b]), "a the first option again");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(g, "disabled", "").unwrap();
        });
        assert_eq!(set(&r.changed), set(&[a, b]), "b the first not disabled");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.remove_attribute(g, "disabled").unwrap();
            d.set_attribute(a, "disabled", "").unwrap();
        });
        assert!(r.changed.is_empty(), "a's disabled, b stays the first");
        let s = by_id(&d, "s");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            let option = d.create_element("option").unwrap();
            d.insert_before(s, option, Some(g)).unwrap();
        });
        assert!(r.changed.contains(&b), "the new first option takes it");
        assert!(!r.full);
    }

    #[test]
    fn a_radio_buttons_group_is_restyled_with_it() {
        let (mut d, sheets, mut styles) = setup(
            "<form id=f><input id=a type=radio name=r checked><p><input id=b type=radio name=r></p>\
             </form><input id=c type=radio name=r checked form=g><p>x</p>",
            ":checked { color: #f00 }",
        );
        let (a, b, c, f) = (
            by_id(&d, "a"),
            by_id(&d, "b"),
            by_id(&d, "c"),
            by_id(&d, "f"),
        );
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(b, "checked", "").unwrap();
        });
        assert_eq!(set(&r.changed), set(&[a, b]), "b checked, a unchecked");
        // HTML's checkedness (M26.7): b's checking unchecked a, and b
        // leaving the group gives a nothing back.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(b, "name", "other").unwrap();
        });
        assert!(r.changed.is_empty(), "a stays unchecked");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(b, "name", "r").unwrap();
            d.remove_attribute(b, "checked").unwrap();
            // Added again: a has had it all along.
            d.remove_attribute(a, "checked").unwrap();
            d.set_attribute(a, "checked", "").unwrap();
        });
        assert_eq!(set(&r.changed), set(&[a, b]), "a checked again, b not");
        // `c` names form `g`, which is none: alone, and checked. The form
        // taking that ID takes `c` into `a`'s group, after it.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(f, "id", "g").unwrap();
        });
        assert_eq!(r.changed, [a]);
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(c, "type", "checkbox").unwrap();
        });
        assert!(r.changed.contains(&a));
        // An element inserted anywhere may change a group: made aside
        // first, so that its insertion is the one change.
        let mut input = None;
        change(&mut d, &sheets, &mut styles, |d| {
            let made = d.create_element("input").unwrap();
            for (name, value) in [
                ("type", "radio"),
                ("name", "r"),
                ("checked", ""),
                ("form", "g"),
            ] {
                d.set_attribute(made, name, value).unwrap();
            }
            input = Some(made);
        });
        let body = d.parent(c).unwrap();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(body, input.unwrap()).unwrap();
        });
        assert!(r.changed.contains(&a), "a unchecked by the button after it");
        assert!(!r.full);
    }
    // ---- M16: pseudo-element styles ------------------------------------------

    #[test]
    fn attr_names_count_as_read() {
        // Of any property since M21.5, in any form of the name.
        let sheets = Stylesheets::new(vec![
            css::parse_stylesheet(
                "p::before { content: 'a' attr( Data-X ) attr(title) } \
                 p { color: attr(colour type(<color>)); width: attr({w} px, 0) } \
                 .a { content: attr(other); --c: attr(|plain) attr(svg|ns) }",
            )
            .unwrap(),
        ]);
        let f = sheets.features();
        for name in ["data-x", "title", "colour", "w", "other", "plain", "ns"] {
            assert!(f.attributes.contains(name), "{name}");
        }
        assert!(!f.any_attribute);
        // A substituted name may be any.
        let sheets = Stylesheets::new(vec![
            css::parse_stylesheet("p { --n: data-x; width: attr(var(--n) px) }").unwrap(),
        ]);
        assert!(sheets.features().any_attribute);
    }

    #[test]
    fn a_change_to_a_pseudo_elements_style_is_one_to_its_element() {
        let (mut d, sheets, mut styles) = setup(
            "<p id=x>one</p><p>two</p>",
            ".b::before { content: '!' } p::after { content: attr(title) }",
        );
        let x = by_id(&d, "x");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "class", "b").unwrap();
        });
        assert_eq!(r.changed, [x], "its ::before, not its own style");
        assert!(
            styles
                .pseudo(x, crate::selector_matching::PseudoElement::Before)
                .is_some()
        );
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "title", "t").unwrap();
        });
        assert_eq!(r.changed, [x], "its ::after's content");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "data-q", "fr").unwrap();
        });
        assert!(r.changed.is_empty(), "nothing reads `data-q`");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "lang", "fr").unwrap();
        });
        assert_eq!(r.changed, [x], "its content language");
        assert_eq!(styles.get(x).unwrap().text().lang.as_deref(), Some("fr"));
    }
    #[test]
    fn selectors_inside_media_supports_and_layers_are_read_whatever_the_media() {
        // `@media print` does not hold on the default screen, but its
        // selectors count: a resize or a print can bring them in force.
        let (mut d, sheets, mut styles) = setup(
            "<div id=x><p>one</p></div>",
            "@media all { @layer a { [data-on] p { color: #f00 } } }\
             @supports (color: red) { .lit p { color: #0f0 } }\
             @media print { [data-print] p { color: #00f } }\
             @media all { p::before { content: attr(data-note) } }",
        );
        let x = by_id(&d, "x");
        let p = d.subtree(x).nth(1).expect("the p");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "data-on", "").unwrap();
        });
        assert_eq!(r.changed, [p]);
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "class", "lit").unwrap();
        });
        assert_eq!(r.changed, [p]);
        assert!(sheets.features().attributes.contains("data-print"));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(p, "data-note", "!").unwrap();
        });
        assert_eq!(r.changed, [p], "its ::before's content");
    }

    #[test]
    fn a_custom_property_changed_restyles_what_inherits_it() {
        // M21.1: a custom property is inherited; a change to one reaches
        // the descendants whose styles it reaches, and restyles them as a
        // full cascade would style them.
        let (mut d, sheets, mut styles) = setup(
            "<div id=x><section><p>one</p></section><p>two</p></div>",
            ".dark { --fg: #fff } p { color: var(--fg, #000) } \
             section { --pad: 1px } p { padding: var(--pad, 0) }",
        );
        let x = by_id(&d, "x");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "class", "dark").unwrap();
        });
        assert_eq!(
            r.changed.len(),
            4,
            "the div, the section and the paragraphs"
        );
        let p = d
            .subtree(x)
            .find(|&n| d.tag(n) == Some("p"))
            .expect("a paragraph");
        assert_eq!(
            styles.get(p).unwrap().color,
            crate::computed::Color::rgb8(255, 255, 255)
        );
        // Through an inline style, and back.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "style", "--fg: #0f0").unwrap();
        });
        assert_eq!(r.changed.len(), 4);
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.remove_attribute(x, "style").unwrap();
            d.remove_attribute(x, "class").unwrap();
        });
        assert_eq!(r.changed.len(), 4);
    }

    #[test]
    fn an_attribute_an_attr_reads_restyles_its_element() {
        // M21.5: in any property, a custom one's included, whose users
        // are restyled through it.
        let (mut d, sheets, mut styles) = setup(
            "<div id=x data-w=10><p>one</p></div>",
            "div { width: attr(data-w px); --c: attr(data-c type(<color>), red) } \
             p { color: var(--c) }",
        );
        let x = by_id(&d, "x");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "data-w", "20").unwrap();
        });
        assert_eq!(r.changed, [x]);
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(x, "data-c", "blue").unwrap();
        });
        assert_eq!(r.changed.len(), 2, "the div and its paragraph");
        // An inline style's `attr()`.
        let (mut d, sheets, mut styles) =
            setup("<p id=y style='width: attr(data-w px)' data-w=5>x</p>", "");
        let y = by_id(&d, "y");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(y, "data-w", "6").unwrap();
        });
        assert_eq!(r.changed, [y]);
        // A name substituted: any attribute.
        let (mut d, sheets, mut styles) = setup(
            "<p id=z data-n=data-w data-w=5>x</p>",
            "p { --n: attr(data-n type(<custom-ident>)); width: attr(var(--n) px) }",
        );
        let z = by_id(&d, "z");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(z, "data-w", "7").unwrap();
        });
        assert_eq!(r.changed, [z]);
    }

    #[test]
    fn a_change_below_an_anchor_restyles_it_and_only_what_it_must() {
        // D74: a class a `:has()` reads changed on a descendant restyles
        // the ancestors whose compound could anchor it, not the change's
        // own subtree, nor the elements that cannot anchor it.
        let (mut d, sheets, mut styles) = setup(
            "<div id=a class=card><section id=s><p id=p>x</p></section></div>\
             <div id=o><p id=q>y</p></div>",
            ".card:has(.hot) { color: #f00 } .card:has(> section .warm) p { color: #00f }",
        );
        let (a, s, p, q) = (
            by_id(&d, "a"),
            by_id(&d, "s"),
            by_id(&d, "p"),
            by_id(&d, "q"),
        );
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(p, "class", "hot").unwrap();
        });
        // The anchor: its style changed, and with it what inherits.
        assert_eq!(r.changed, [a, s, p]);
        // An element beside no anchor: nothing.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(q, "class", "hot").unwrap();
        });
        assert_eq!(r.computed, 0);
        // An anchor in a compound before a descendant combinator: its
        // subtree, the paragraph under it blue.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(p, "class", "warm").unwrap();
        });
        assert!(r.changed.contains(&p), "{:?}", r.changed);
        // An element inserted below no anchor, then below one.
        let hot = d.create_element("b").unwrap();
        d.set_attribute(hot, "class", "hot").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(q, hot).unwrap();
        });
        assert_eq!(r.changed, [hot], "no card around #q");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.remove_child(q, hot).unwrap();
            d.append_child(p, hot).unwrap();
        });
        assert!(r.changed.contains(&a), "{:?}", r.changed);
    }

    #[test]
    fn a_has_in_not_is_anchored_by_the_compound_around_it() {
        // 2026-12-06: GitHub's `.x.y:not(:has(.z)) .w` anchored its
        // `:has()` at every element, the `:not()` holding nothing else:
        // each `.z` changed restyled the document. Its anchors are the
        // elements `.x.y` matches; an element under none restyles none.
        let (mut d, sheets, mut styles) = setup(
            "<div id=o><p id=q>y</p></div>\
             <div id=a class=card><section id=s><p id=p>x</p></section></div>",
            ".card:not(:has(.hot)) p { color: #f00 } \
             .card :is(section:has(.warm)) p { color: #00f }",
        );
        let (a, p, q) = (by_id(&d, "a"), by_id(&d, "p"), by_id(&d, "q"));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(q, "class", "hot").unwrap();
        });
        assert_eq!(r.computed, 0, "under no card: {:?}", r.changed);
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(p, "class", "hot").unwrap();
        });
        assert!(
            r.changed.contains(&p),
            "the card's paragraph: {:?}",
            r.changed
        );
        assert!(!r.changed.contains(&a) || r.computed < 6, "{}", r.computed);
        // In `:is()`, anchored at the `section` the subject asks for.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(q, "class", "warm").unwrap();
        });
        assert_eq!(r.computed, 0, "no section above: {:?}", r.changed);
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(p, "class", "warm").unwrap();
        });
        assert!(r.changed.contains(&p), "{:?}", r.changed);
    }

    #[test]
    fn an_end_of_the_siblings_is_restyled_beside_an_insertion_alone() {
        // 2026-12-08: Plex's `:last-child` and the like restyled every
        // sibling before each script its body appended, its app among
        // them. A child inserted or removed moves only the elements
        // beside it to or from an end.
        let (mut d, sheets, mut styles) = setup(
            "<ul id=l><li id=a><b>a</b></li><li id=b><b>b</b></li><li id=c><b>c</b></li></ul>             <div id=o><p id=only>x</p></div>",
            "li:first-child { color: #f00 } li:last-child b { color: #00f } p:only-child { color: #0f0 }",
        );
        let (l, a, c, o, only) = (
            by_id(&d, "l"),
            by_id(&d, "a"),
            by_id(&d, "c"),
            by_id(&d, "o"),
            by_id(&d, "only"),
        );
        // Appended: the new last and the one it ends after.
        let end = d.create_element("li").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(l, end).unwrap();
        });
        assert!(
            r.computed <= 4,
            "the new li and the old last's subtree: {}",
            r.computed
        );
        assert!(
            r.changed.iter().any(|&n| d.parent(n) == Some(c)),
            "{:?}",
            r.changed
        );
        // Put first: the old first.
        let start = d.create_element("li").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.insert_before(l, start, Some(a)).unwrap();
        });
        assert!(r.changed.contains(&a), "{:?}", r.changed);
        assert!(r.computed <= 4, "{}", r.computed);
        // Removed again: back.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.remove_child(l, start).unwrap();
        });
        assert!(r.changed.contains(&a), "{:?}", r.changed);
        // An only child gets a sibling, then loses it.
        let second = d.create_element("p").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(o, second).unwrap();
        });
        assert!(r.changed.contains(&only), "{:?}", r.changed);
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.remove_child(o, second).unwrap();
        });
        assert!(r.changed.contains(&only), "{:?}", r.changed);
    }

    #[test]
    fn each_has_is_moved_only_by_what_its_own_search_finds() {
        // 2026-12-08: Plex's `body:has([id=...]) .x` restyled the document
        // at every insertion, another `:has(:focus-visible)` asking for
        // any element, and `[id=...]` taken for any element with an id.
        let (mut d, sheets, mut styles) = setup(
            "<div id=app><section id=s><p id=p class=x>x</p></section></div>",
            "body:has([id=slot]) .x { color: #f00 } .card:has(:focus-visible) { color: #00f }",
        );
        let (app, p) = (by_id(&d, "app"), by_id(&d, "p"));
        let other = d.create_element("div").unwrap();
        d.set_attribute(other, "id", "other").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(app, other).unwrap();
        });
        assert_eq!(
            r.computed, 1,
            "the new element alone, not the body's subtree"
        );
        // The id it asks for: the body's `.x` restyle.
        let slot = d.create_element("div").unwrap();
        d.set_attribute(slot, "id", "slot").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(app, slot).unwrap();
        });
        assert!(r.changed.contains(&p), "{:?}", r.changed);
        // Gone again: back.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.remove_child(app, slot).unwrap();
        });
        assert!(r.changed.contains(&p), "{:?}", r.changed);
        // An id set on an element in place is an attribute's change,
        // which still reaches the anchor.
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(other, "id", "slot").unwrap();
        });
        assert!(r.changed.contains(&p), "{:?}", r.changed);
    }

    #[test]
    fn a_has_in_a_where_anchors_at_its_compound_and_searches_inside_an_is() {
        // 2026-12-08: Proton's Tailwind `group-has-*` rules,
        // `:is(:where(.group):has(:is(input:valid)) *)`, restyled the
        // document at every insertion: the `:where(.group)` taken to ask
        // nothing of an anchor, and `:is(input:valid)` for any element.
        let (mut d, sheets, mut styles) = setup(
            "<div id=page><ul id=list><li>a</li></ul>             <form id=f class=group><p id=p>x</p></form></div>",
            ":is(:where(.group):has(:is(input:valid)) *) { color: #f00 }",
        );
        let (list, f, p) = (by_id(&d, "list"), by_id(&d, "f"), by_id(&d, "p"));
        let li = d.create_element("li").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(list, li).unwrap();
        });
        assert_eq!(r.computed, 1, "the new item alone, not the document");
        // In the group, an element the search does not ask for moves no
        // answer: the group's subtree is not restyled.
        let span = d.create_element("span").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(f, span).unwrap();
        });
        assert_eq!(r.computed, 1, "the span alone: {:?}", r.changed);
        // An input where it is searched for: the group's subtree.
        let input = d.create_element("input").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(f, input).unwrap();
        });
        assert!(r.changed.contains(&p), "{:?}", r.changed);
        // Even outside any group, an input may be under one: its
        // ancestors are looked at, none a group, and nothing else.
        let other = d.create_element("input").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(list, other).unwrap();
        });
        assert_eq!(r.computed, 1, "{:?}", r.changed);
    }

    #[test]
    fn a_control_in_a_group_turning_valid_restyles_the_group_in_place() {
        // No insertion: an input already in the `.group` changes its
        // validity by its value, and the group's `:has()` answer with it.
        let (mut d, sheets, mut styles) = setup(
            "<div id=page><form id=f class=group><input id=i required>             <p id=p>x</p></form><p id=q>y</p></div>",
            ":is(:where(.group):has(:is(input:valid)) *) { color: #f00 }",
        );
        let (input, p, q) = (by_id(&d, "i"), by_id(&d, "p"), by_id(&d, "q"));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            dom::forms::set_value(d, input, "now valid").unwrap();
        });
        assert!(r.changed.contains(&p), "{:?}", r.changed);
        assert!(!r.changed.contains(&q), "{:?}", r.changed);
        let r = change(&mut d, &sheets, &mut styles, |d| {
            dom::forms::set_value(d, input, "").unwrap();
        });
        assert!(r.changed.contains(&p), "invalid again: {:?}", r.changed);
    }

    #[test]
    fn a_has_nested_deeper_in_is_and_where_is_narrowed_too() {
        // `:is(:where(.group))` anchors at the group still, and
        // `:where(:is(input:valid), select)` searches for those two tags.
        let (mut d, sheets, mut styles) = setup(
            "<div id=page><ul id=list><li>a</li></ul>             <form id=f class=group><p id=p>x</p></form></div>",
            ":is(:is(:where(.group)):has(:where(:is(input:valid), select)) *) { color: #f00 }",
        );
        let (list, f, p) = (by_id(&d, "list"), by_id(&d, "f"), by_id(&d, "p"));
        let li = d.create_element("li").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(list, li).unwrap();
        });
        assert_eq!(r.computed, 1, "the new item alone");
        let select = d.create_element("select").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(f, select).unwrap();
        });
        assert!(r.changed.contains(&p), "{:?}", r.changed);
    }

    #[test]
    fn a_has_whose_anchor_or_search_cannot_be_narrowed_restyles_broadly() {
        // The fallback: `:where(.group, .card)` is no one compound, and
        // `:where(input:valid, :focus)` asks some element for nothing, so
        // an insertion anywhere reaches its ancestors' subtrees as before.
        let (mut d, sheets, mut styles) = setup(
            "<div id=page><ul id=list><li>a</li></ul>             <form id=f class=group><p id=p>x</p></form></div>",
            ":is(:where(.group, .card):has(:where(input:valid, :focus)) *) { color: #f00 }",
        );
        let list = by_id(&d, "list");
        let li = d.create_element("li").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(list, li).unwrap();
        });
        assert!(r.computed > 1, "broad, as before: {}", r.computed);
    }

    /// Moves `#moved` into `#card` and says whether `#p` was restyled
    /// (each restyle checked against a full cascade by [`change`]).
    fn moved_in_restyles_p(d: &mut Document, sheets: &Stylesheets, styles: &mut Styles) -> bool {
        let (moved, card, p) = (by_id(d, "moved"), by_id(d, "card"), by_id(d, "p"));
        let from = d.parent(moved).expect("a parent");
        d.take_changes();
        let r = change(d, sheets, styles, |d| {
            d.remove_child(from, moved).unwrap();
            d.append_child(card, moved).unwrap();
        });
        r.changed.contains(&p)
    }

    #[test]
    fn an_html_element_is_found_by_a_type_in_any_case() {
        // An HTML document matches an HTML element's type in any case.
        let (mut d, sheets, mut styles) = setup(
            "<div><span id=moved>x</span></div><div id=card class=card><p id=p>y</p></div>",
            ".card:has(SPAN) p { color: #f00 }",
        );
        assert!(moved_in_restyles_p(&mut d, &sheets, &mut styles));
    }

    #[test]
    fn svg_names_in_their_own_case_are_found() {
        // `foreignObject` and `viewBox` keep their case in an SVG
        // element: the search's names are found folded, the match left
        // to the selectors.
        let (mut d, sheets, mut styles) = setup(
            "<div><svg id=moved><foreignObject></foreignObject></svg></div>             <div id=card class=card><p id=p>y</p></div>",
            ".card:has(foreignObject) p { color: #f00 }",
        );
        assert!(moved_in_restyles_p(&mut d, &sheets, &mut styles));
        let (mut d, sheets, mut styles) = setup(
            "<div><svg id=moved viewBox='0 0 1 1'></svg></div>             <div id=card class=card><p id=p>y</p></div>",
            ".card:has([viewBox]) p { color: #f00 }",
        );
        assert!(moved_in_restyles_p(&mut d, &sheets, &mut styles));
    }

    #[test]
    fn an_xml_document_finds_a_type_in_its_own_case_alone() {
        // An XML document matches a type in its own case: `<foo>` moved
        // in leaves the answer as it was, as the full cascade says;
        // `<Foo>` changes it.
        let xml = |moved: &str| {
            let d = html::xml::parse_xml_text(&format!(
                "<root><src>{moved}</src><card id='card' class='card'><p id='p'/></card></root>"
            ))
            .expect("well-formed");
            assert!(d.is_xml_document());
            let sheets = Stylesheets::new(vec![
                css::parse_stylesheet(".card:has(Foo) p { color: #f00 }").unwrap(),
            ]);
            let styles = sheets.cascade(&d, &CascadeContext::default());
            (d, sheets, styles)
        };
        let (mut d, sheets, mut styles) = xml("<foo id='moved'/>");
        moved_in_restyles_p(&mut d, &sheets, &mut styles);
        let p = by_id(&d, "p");
        assert_ne!(
            styles.get(p).map(|s| s.color),
            Some(Color::rgb8(255, 0, 0)),
            "foo is not Foo"
        );
        let (mut d, sheets, mut styles) = xml("<Foo id='moved'/>");
        assert!(moved_in_restyles_p(&mut d, &sheets, &mut styles));
    }

    #[test]
    fn an_insertion_the_has_arguments_cannot_find_restyles_no_anchor() {
        // 2026-12-06: GitHub's `:has()` anchored above everything made
        // each insertion restyle the document. An element that holds
        // nothing a `:has()` asks for, inserted or removed, restyles its
        // own subtree alone; one holding what it asks for, the anchors.
        let (mut d, sheets, mut styles) = setup(
            "<div id=a class=card><section id=s><p id=p>x</p></section></div>",
            ".card:has(.hot) p { color: #f00 } :has(> svg) span { color: #00f }",
        );
        let (a, p) = (by_id(&d, "a"), by_id(&d, "p"));
        let plain = d.create_element("i").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(p, plain).unwrap();
        });
        assert_eq!(r.computed, 1, "the new element alone");
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.remove_child(p, plain).unwrap();
        });
        assert_eq!(r.computed, 0, "nothing");
        // Holding a `.hot`, or an `svg`, it can: the anchors restyle.
        let wrap = d.create_element("i").unwrap();
        let hot = d.create_element("b").unwrap();
        d.set_attribute(hot, "class", "hot").unwrap();
        d.append_child(wrap, hot).unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(p, wrap).unwrap();
        });
        assert!(r.changed.contains(&p), "{:?}", r.changed);
        assert!(r.computed > 2, "the card's subtree: {}", r.computed);
        let svg = d.create_element("svg").unwrap();
        d.take_changes();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.append_child(a, svg).unwrap();
        });
        assert!(
            r.computed > 1,
            "the anchors of `:has(> svg)`: {}",
            r.computed
        );
    }

    /// A `:has()` that counts positions, or finds any element, is
    /// changed by any insertion: its anchors restyle.
    #[test]
    fn an_insertion_restyles_the_anchors_of_a_has_finding_any_element() {
        for rule in [
            ".card:has(> :first-child.x) p { color: #f00 }",
            ".card:has(> *) p { color: #f00 }",
            ".card:has(:not(.x)) p { color: #f00 }",
        ] {
            let (mut d, sheets, mut styles) = setup(
                "<div id=a class=card><section id=s><p id=p>x</p></section></div>",
                rule,
            );
            let a = by_id(&d, "a");
            let plain = d.create_element("i").unwrap();
            d.take_changes();
            let r = change(&mut d, &sheets, &mut styles, |d| {
                d.append_child(a, plain).unwrap();
            });
            assert!(r.computed > 1, "{rule}: {}", r.computed);
        }
    }

    #[test]
    fn a_change_beside_an_anchor_restyles_the_anchors_before_it() {
        // D74: a search of following siblings is reached from the
        // siblings before the change, one of their descendants from the
        // siblings before the change's ancestors.
        let (mut d, sheets, mut styles) = setup(
            "<ul><li id=a>a</li><li id=b>b</li><li id=c><i id=i>i</i></li></ul>",
            "li:has(+ .next) { color: #f00 } li:has(~ li .deep) { background-color: #0f0 }",
        );
        let (a, b, c, i) = (
            by_id(&d, "a"),
            by_id(&d, "b"),
            by_id(&d, "c"),
            by_id(&d, "i"),
        );
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(b, "class", "next").unwrap();
        });
        assert_eq!(r.changed, [a]);
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(i, "class", "deep").unwrap();
        });
        assert_eq!(set(&r.changed), set(&[a, b]));
        // Inserted: every sibling, whose places it moved.
        let new = d.create_element("li").unwrap();
        d.set_attribute(new, "class", "next").unwrap();
        d.take_changes();
        let list = d.parent(c).unwrap();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.insert_before(list, new, Some(c)).unwrap();
        });
        assert!(r.changed.contains(&b), "{:?}", r.changed);
    }

    #[test]
    fn a_complex_selector_in_has_reaches_the_anchors_below_the_change() {
        // D74: `:is(.x .y)` in `:has()` reads above the element it
        // matches, past the anchor: a change above an anchor reaches it.
        let (mut d, sheets, mut styles) = setup(
            "<div id=top><div id=anchor class=a><p id=y class=y>y</p></div></div>",
            ".a:has(:is(.x .y)) { color: #f00 }",
        );
        let (top, anchor) = (by_id(&d, "top"), by_id(&d, "anchor"));
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_attribute(top, "class", "x").unwrap();
        });
        assert!(r.changed.contains(&anchor), "{:?}", r.changed);
    }

    #[test]
    fn dir_auto_follows_the_text_under_it() {
        // D74: `:dir()` of an element of `dir=auto` reads its text, and a
        // change to it restyles the element's subtree.
        let (mut d, sheets, mut styles) = setup(
            "<p id=p dir=auto><span id=s>abc</span></p>",
            ":dir(rtl) { color: #f00 }",
        );
        let s = by_id(&d, "s");
        let text = d.children(s).next().unwrap();
        let r = change(&mut d, &sheets, &mut styles, |d| {
            d.set_text(text, "\u{5d0}").unwrap();
        });
        assert_eq!(r.changed.len(), 2, "the paragraph and its span");
        assert_eq!(styles.get(s).unwrap().direction, Direction::Rtl);
    }
}
