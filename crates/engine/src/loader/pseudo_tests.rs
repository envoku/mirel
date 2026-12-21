//! Pseudo-elements that cannot show are not cascaded (2026-12-05: a
//! universal `*::before, *::after` reset made every element cascade
//! three styles where one was drawn): a `::before` or `::after` with no
//! declaration of `content`, `all` or an animation is computed on demand
//! alone, as `getComputedStyle` asks, with what the cascade would give.

use crate::LoadState;
use crate::testing::*;

const PAGE: &str = "<!doctype html><style>
    *, *::before, *::after { box-sizing: border-box; margin: 0 }
    .gen::after { content: 'a' }
    .all::before { all: inherit }
    @keyframes k { to { opacity: 0.5 } }
    .anim::before { animation: k 1s }
    </style>
    <div id=plain></div><div id=gen class=gen></div>
    <div id=all class=all></div><div id=anim class=anim></div>
    <script>
    for (const id of ['plain', 'gen', 'all', 'anim']) {
      const el = document.getElementById(id);
      const b = getComputedStyle(el, '::before'), a = getComputedStyle(el, '::after');
      console.log(id + ' ' + b.boxSizing + ' ' + b.content + ' ' + a.boxSizing + ' ' + a.content);
    }
    console.log('done');
    </script>";

#[test]
fn a_pseudo_element_that_cannot_show_is_computed_on_demand_alone() {
    let server = serve(|path| (path == "/page.html").then(|| html(PAGE)));
    let mut tab = Tab::new();
    tab.engine.set_scripting(true);
    tab.engine.navigate(server.url("/page.html"));
    let lines = tab.run_until(|lines| lines.iter().any(|l| l == "done"));
    // getComputedStyle answers the reset's box-sizing, kept or not;
    // `all: inherit` gives `normal`, which on ::before computes to none.
    assert_eq!(
        lines,
        [
            "plain border-box none border-box none",
            "gen border-box none border-box \"a\"",
            "all border-box none border-box none",
            "anim border-box none border-box none",
            "done",
        ]
    );
    tab.wait_until(|engine| engine.load_state() == &LoadState::Loaded);
    let styles = tab.engine.styles().clone();
    let kept = |id: &str, pseudo| styles.pseudo(by_id(&tab.engine, id), pseudo).is_some();
    use style::selector_matching::PseudoElement::{After, Before};
    // Kept: those with content, `all` or an animation; not the rest.
    assert!(!kept("plain", Before) && !kept("plain", After));
    assert!(kept("gen", After) && !kept("gen", Before));
    assert!(kept("all", Before));
    assert!(kept("anim", Before));
}
