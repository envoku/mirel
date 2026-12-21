//! Shadow trees as scripts see them (gap batch H, D68): their objects,
//! events along the flat tree retargeted at each boundary, slots'
//! `slotchange`, focus delegated to a host's tree, and the sheets a
//! shadow root adopts.

use crate::{Engine, differential};

fn test_engine() -> Engine {
    let mut engine = Engine::with_fonts(
        text::FontCollection::from_bytes(text::TEST_FONT.to_vec(), 0)
            .expect("the bundled font parses"),
    );
    engine.set_scripting(true);
    engine
}

/// What `script` logs, run in a page of `markup`, its microtasks and
/// the tasks due after it run.
fn said(markup: &str, script: &str) -> Vec<String> {
    let mut engine = test_engine();
    engine.set_viewport(800, 600);
    engine.load_document(markup);
    engine.take_console();
    differential::run_script(&mut engine, script);
    engine.run_tasks();
    engine
        .take_console()
        .into_iter()
        .map(|entry| entry.text)
        .collect()
}

#[test]
fn a_runs_first_style_query_keeps_the_last_runs_shadow_rule_sets() {
    // The site sweep's reddit idle (2026-11-26): each timer's first
    // getComputedStyle made every shadow tree's rule sets again, the
    // run's styles gone at its start and nothing to reuse.
    let mut engine = test_engine();
    engine.load_document("<div id=a></div><div id=b></div>");
    engine
        .run_classic(
            "for (const id of ['a', 'b']) {\
               const root = document.getElementById(id).attachShadow({mode: 'open'});\
               root.innerHTML = '<style>p { color: rgb(0, 128, 0) }</style><p>x</p>';\
             }",
        )
        .expect("runs");
    engine.frame(200, 100);
    let ask = "for (const id of ['a', 'b']) {\
                 getComputedStyle(document.getElementById(id).shadowRoot.querySelector('p')).color;\
               }";
    engine.run_classic(ask).expect("runs");
    let before = engine.shown.scripts.shadow_sets_kept();
    // The document's own sheets changed: its rule sets are made again,
    // the trees' still kept.
    let changed = format!(
        "document.head.append(Object.assign(document.createElement('style'),            {{textContent: 'b {{ color: red }}'}})); {ask}"
    );
    engine.run_classic(&changed).expect("runs");
    assert_eq!(
        engine.shown.scripts.shadow_sets_kept() - before,
        2,
        "both trees' sets kept, not made again"
    );
}

#[test]
fn a_runs_first_style_query_keeps_the_last_runs_sheets_when_none_changed() {
    // The Plex title click (2026-12-07): each promise job's first
    // getComputedStyle built the page's rule sets anew from sheets no
    // script had changed.
    let mut engine = test_engine();
    engine.load_document(
        "<style>p { color: rgb(0, 128, 0) } .x p { color: rgb(0, 0, 255) }</style>         <div id=a><p>x</p></div>",
    );
    engine.frame(200, 100);
    let ask = "console.log(getComputedStyle(document.querySelector('p')).color)";
    engine.take_console();
    engine.run_classic(ask).expect("runs");
    let before = engine.shown.scripts.sheets_kept();
    engine.run_classic(ask).expect("runs");
    assert_eq!(engine.shown.scripts.sheets_kept() - before, 1, "kept whole");
    // A change of the document, not of a sheet: kept, and the styles
    // the change makes are the new ones.
    engine
        .run_classic(&format!(
            "document.getElementById('a').className = 'x'; {ask}"
        ))
        .expect("runs");
    assert_eq!(engine.shown.scripts.sheets_kept() - before, 2, "kept again");
    // A sheet changed: made anew, its rules in force.
    engine
        .run_classic(&format!(
            "document.querySelector('style').textContent += ' .x p {{ color: rgb(255, 0, 0) }}'; {ask}"
        ))
        .expect("runs");
    assert_eq!(engine.shown.scripts.sheets_kept() - before, 2, "made anew");
    let lines: Vec<String> = engine
        .take_console()
        .into_iter()
        .map(|entry| entry.text)
        .collect();
    assert_eq!(
        lines,
        [
            "rgb(0, 128, 0)",
            "rgb(0, 128, 0)",
            "rgb(0, 0, 255)",
            "rgb(255, 0, 0)"
        ]
    );
}

#[test]
fn a_shadow_roots_object_lives_as_long_as_its_hosts() {
    // What a script set on a shadow root stays with it while its host's
    // object lives, in the document or out of it.
    let lines = said(
        "<div id=host></div>",
        "const sheet = new CSSStyleSheet(); \
         const h = document.getElementById('host'); \
         h.attachShadow({mode: 'open'}).expando = 1; \
         h.shadowRoot.adoptedStyleSheets = [sheet]; \
         h.remove(); \
         console.log(h.shadowRoot.expando, h.shadowRoot.adoptedStyleSheets.length, \
           h.shadowRoot === h.shadowRoot, h.shadowRoot.host === h);",
    );
    assert_eq!(lines, ["1 1 true true"]);
}

#[test]
fn events_are_retargeted_at_each_boundary_and_closed_trees_hidden() {
    let lines = said(
        "<div id=host><span id=light>l</span></div>",
        "const root = host.attachShadow({mode: 'closed'}); \
         root.innerHTML = '<p><slot></slot><b id=inner>i</b></p>'; \
         const inner = root.getElementById('inner'); \
         const seen = []; \
         document.addEventListener('ping', e => seen.push('doc:' + e.target.id + ':' + \
           e.composedPath().map(n => n.id || n.nodeName || 'window').join('/'))); \
         root.addEventListener('ping', e => seen.push('root:' + e.target.id)); \
         inner.dispatchEvent(new Event('ping', {bubbles: true, composed: true})); \
         inner.dispatchEvent(new Event('ping', {bubbles: true})); \
         light.dispatchEvent(new Event('ping', {bubbles: true})); \
         console.log(seen.join(' '));",
    );
    assert_eq!(
        lines,
        [
            "root:inner doc:host:host/BODY/HTML/#document/window root:inner root:light \
             doc:light:light/host/BODY/HTML/#document/window"
        ]
    );
}

#[test]
fn slotchange_fires_once_a_microtask_for_each_slot_changed() {
    let lines = said(
        "<div id=host></div>",
        "const root = host.attachShadow({mode: 'open'}); \
         root.innerHTML = '<slot name=a></slot><slot></slot>'; \
         const [a, rest] = root.querySelectorAll('slot'); \
         for (const s of [a, rest]) s.addEventListener('slotchange', \
           () => console.log('change', s.name || 'default', s.assignedNodes().length)); \
         const x = document.createElement('i'); \
         x.slot = 'a'; \
         host.append(x, 'text', document.createElement('u')); \
         console.log('sync', x.assignedSlot === a);",
    );
    assert_eq!(lines, ["sync true", "change a 1", "change default 2"]);
}

#[test]
fn a_slot_out_of_the_document_is_held_until_its_slotchange() {
    // Nothing holds the slots once the function returns but their
    // signals, which keep their objects, and so their listeners, until
    // the events fire (DOM's signal slots).
    let lines = said(
        "<body>",
        "(function () { \
           const host = document.createElement('div'); \
           const root = host.attachShadow({mode: 'open', slotAssignment: 'manual'}); \
           const slot = document.createElement('slot'); \
           const named = document.createElement('slot'); \
           slot.addEventListener('slotchange', () => console.log('slot', slot.assignedNodes().length)); \
           named.addEventListener('slotchange', () => console.log('named')); \
           root.append(slot, named); \
           const child = document.createElement('i'); \
           host.append(child); \
           slot.assign(child); \
         })(); \
         let kept = []; \
         for (let i = 0; i < 200000; i++) kept.push({i}); \
         kept = null; \
         console.log('sync');",
    );
    assert_eq!(lines, ["sync", "slot 1"]);
}

#[test]
fn a_nodes_listeners_live_as_long_as_its_tree_out_of_the_document() {
    // Only the host is held; the slot's object, with its listener, lives
    // as long as the tree it is in, and hears a change made later.
    let mut engine = test_engine();
    engine.set_viewport(800, 600);
    engine.load_document("<body>");
    engine.take_console();
    differential::run_script(
        &mut engine,
        "window.host = document.createElement('div'); \
         (function () { \
           const slot = document.createElement('slot'); \
           slot.addEventListener('slotchange', () => console.log('heard', slot.assignedNodes().length)); \
           host.attachShadow({mode: 'open'}).append(slot); \
         })(); \
         let kept = []; \
         for (let i = 0; i < 200000; i++) kept.push({i}); \
         kept = null;",
    );
    engine.run_tasks();
    differential::run_script(&mut engine, "host.append(document.createElement('i'));");
    engine.run_tasks();
    let lines: Vec<String> = engine.take_console().into_iter().map(|e| e.text).collect();
    assert_eq!(lines, ["heard 1"]);
}

#[test]
fn a_host_that_delegates_focus_gives_it_to_its_first_area() {
    let lines = said(
        "<div id=host></div><input id=after>",
        "const root = host.attachShadow({mode: 'open', delegatesFocus: true}); \
         root.innerHTML = '<span>s</span><input id=first><input id=second>'; \
         host.focus(); \
         console.log(document.activeElement.id, root.activeElement.id, \
           host.matches(':focus'), host.matches(':focus-within')); \
         after.focus(); \
         console.log(document.activeElement.id, root.activeElement, host.matches(':focus'));",
    );
    assert_eq!(lines, ["host first true true", "after null false"]);
}

#[test]
fn a_scroll_container_in_a_shadow_tree_scrolls_its_slotted_content() {
    let lines = said(
        "<style>x-box { display: block; &::part(box) { height: 100px; overflow: auto } \
           > .content { height: 500px } } .content { height: 500px }</style>\
         <x-box id=host><div class=content></div></x-box>\
         <div id=light style='overflow: auto; height: 100px'><div class=content></div></div>",
        "const root = document.getElementById('host').attachShadow({mode: 'open'}); \
         root.innerHTML = '<div part=box><slot></slot></div>'; \
         const box = root.firstChild; \
         const light = document.getElementById('light'); \
         box.scrollTop = 100; light.scrollTop = 100; \
         console.log(box.scrollTop, box.scrollHeight, light.scrollTop, light.scrollHeight);",
    );
    assert_eq!(lines, ["100 500 100 500"]);
}

#[test]
fn a_shadow_roots_markup_is_set_safely_or_not_in_its_hosts_context() {
    // HTML section 8.5.1 and the Sanitizer API: setHTML() sanitizes, a
    // script and an event handler attribute gone; setHTMLUnsafe() keeps
    // them and takes a declarative shadow root; both parse in the host's
    // context, where a `tr` makes no row.
    let lines = said(
        "<div id=host></div>",
        "const root = document.getElementById('host').attachShadow({mode: 'open'}); \
         root.setHTML('<p onclick=\"x()\">t</p><script>bad()</script>'); \
         console.log(root.innerHTML); \
         root.setHTMLUnsafe('<p onclick=\"x()\">u</p><div><template shadowrootmode=open>i\
           </template></div>'); \
         console.log(root.innerHTML, !!root.querySelector('div').shadowRoot); \
         root.setHTMLUnsafe('<tr><td>c</td></tr>'); \
         console.log(root.innerHTML); \
         try { root.setHTML(); } catch (e) { console.log(e.name); }",
    );
    assert_eq!(
        lines,
        [
            "<p>t</p>",
            "<p onclick=\"x()\">u</p><div></div> true",
            "c",
            "TypeError"
        ]
    );
}

#[test]
fn a_sheet_pushed_onto_adopted_style_sheets_is_adopted() {
    // `adoptedStyleSheets` is an ObservableArray: what `push()` and an
    // index's assignment change, the styles take.
    let lines = said(
        "<div id=h></div>",
        "const root = h.attachShadow({mode: 'open'}); \
         root.innerHTML = '<p>t</p>'; \
         const sheet = new CSSStyleSheet(); \
         sheet.replaceSync('p { color: rgb(0, 128, 0) }'); \
         root.adoptedStyleSheets.push(sheet); \
         const p = root.querySelector('p'); \
         const first = getComputedStyle(p).color; \
         root.adoptedStyleSheets.length = 0; \
         try { root.adoptedStyleSheets[0] = 1; } catch (e) { console.log(e.name); } \
         console.log(first, getComputedStyle(p).color, root.adoptedStyleSheets.length);",
    );
    assert_eq!(lines, ["TypeError", "rgb(0, 128, 0) rgb(0, 0, 0) 0"]);
}

#[test]
fn text_in_a_shadow_root_is_hit_as_its_host() {
    // A text node right in a shadow root has no element parent of its
    // own: what hit testing finds of it is the host, though the host, of
    // `display: contents`, has no box to be hit itself.
    let lines = said(
        "<style>body { margin: 0; font-size: 40px } div { display: contents }</style>\
         <div id=h></div>",
        "h.attachShadow({mode: 'closed'}).innerHTML = 'hello'; \
         console.log(document.elementFromPoint(10, 20) === h);",
    );
    assert_eq!(lines, ["true"]);
}

#[test]
fn a_shadow_roots_elements_from_point_keep_the_hosts_ancestors() {
    // Text assigned to a slot is hit as its parent's, the host's; and a
    // shadow root's `elementsFromPoint()` gives what is outside its tree
    // too, retargeted, as the reference browser does.
    let lines = said(
        "<style>body { margin: 0; font-size: 40px }</style><div id=c><span id=h>text</span></div>",
        "const root = h.attachShadow({mode: 'open'}); root.innerHTML = '<slot></slot>'; \
         const all = root.elementsFromPoint(10, 20).map(e => e.id || e.localName).join(); \
         console.log(document.elementFromPoint(10, 20) === h, all);",
    );
    assert_eq!(lines, ["true h,c,body,html"]);
}

#[test]
fn an_element_in_a_shadow_tree_has_its_hosts_language() {
    // With no `lang` of its own tree's, a part's language is its host's,
    // which `::part():lang()` reads.
    let lines = said(
        "<style>#h::part(p):lang(fr) { color: rgb(0, 128, 0) }</style><div id=h lang=fr></div>",
        "const root = h.attachShadow({mode: 'open'}); root.innerHTML = '<span part=p>x</span>'; \
         const span = root.firstChild; \
         console.log(getComputedStyle(span).color, span.matches(':lang(fr)'));",
    );
    assert_eq!(lines, ["rgb(0, 128, 0) true"]);
}

#[test]
fn a_part_rules_attr_reads_its_hosts_attributes() {
    // `attr()` in a `::part()` rule reads the host the element is a part
    // of, not the part, and a change of the host's attribute restyles it.
    let lines = said(
        "<style>#h::part(p) { color: attr(data-c type(<color>)) }</style>\
         <div id=h data-c='rgb(0, 128, 0)'></div>",
        "const root = h.attachShadow({mode: 'open'}); \
         root.innerHTML = '<span part=p data-c=\"rgb(255, 0, 0)\">x</span>'; \
         console.log(getComputedStyle(root.firstChild).color); \
         h.setAttribute('data-c', 'rgb(0, 0, 255)'); \
         console.log(getComputedStyle(root.firstChild).color);",
    );
    assert_eq!(lines, ["rgb(0, 128, 0)", "rgb(0, 0, 255)"]);
}

#[test]
fn trees_adopting_one_sheet_share_its_rules_and_take_its_edits() {
    // The reddit hang (2026-11-26): each tree's adopted sheets were
    // copied, rule by rule, and compared with the styles' at every change
    // of the document, a page of components spinning a core on it.
    let mut engine = test_engine();
    engine.set_viewport(800, 600);
    let markup: String = (0..200)
        .map(|n| format!("<div class=h id=h{n}></div>"))
        .collect();
    engine.load_document(&markup);
    engine.take_console();
    differential::run_script(
        &mut engine,
        "const sheet = new CSSStyleSheet(); \
         sheet.replaceSync('p { color: rgb(0, 128, 0) }'); \
         for (const h of document.querySelectorAll('.h')) { \
           const r = h.attachShadow({mode: 'open'}); \
           r.innerHTML = '<p>t</p>'; \
           r.adoptedStyleSheets = [sheet]; \
         } \
         const p = (n) => document.getElementById('h' + n).shadowRoot.firstChild; \
         console.log(getComputedStyle(p(199)).color); \
         sheet.insertRule('p { color: rgb(0, 0, 255) }', 1); \
         console.log(getComputedStyle(p(199)).color, getComputedStyle(p(0)).color);",
    );
    engine.run_tasks();
    let lines: Vec<String> = engine
        .take_console()
        .into_iter()
        .map(|entry| entry.text)
        .collect();
    assert_eq!(lines, ["rgb(0, 128, 0)", "rgb(0, 0, 255) rgb(0, 0, 255)"]);
    let trees = engine.shown.page.shadow_sheets(&engine.shown.document);
    assert_eq!(trees.len(), 200);
    let first = &trees[0].1[0].rules;
    assert!(
        trees
            .iter()
            .all(|(_, sheets, _)| sheets.len() == 1 && sheets[0].rules.same(first)),
        "every tree's sheet is the one sheet's rules, not a copy of them"
    );
}
