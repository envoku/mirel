//! A layout's container passes that go round (2026-12-05: Proton's logo
//! badges, measured on one pass and not the next, took every layout to
//! the bound of 64): they stop, and on the styles of the sizes that
//! measured the containers, whichever pass sees the cycle.

use crate::testing::*;

/// A container 200 pixels wide whose child is half its inline size.
const PAGE: &str = "<!doctype html><style>body { margin: 0 } \
    .c { container-type: inline-size; width: 200px } \
    .c > div { width: 50cqi; height: 10px }</style>\
    <div class=c><div id=inner></div></div>";

#[test]
fn container_passes_that_go_round_stop_on_the_sizes_that_measured() {
    let server = serve(|path| (path == "/page.html").then(|| html(PAGE)));
    let mut tab = Tab::new();
    tab.engine.set_viewport(1280, 800);
    // The passes' sizes alternate: what a layout measured, then none.
    let mut pass = 0usize;
    tab.engine.container_sizes_given = Some(Box::new(move |sizes| {
        pass += 1;
        if pass % 2 == 1 {
            sizes
        } else {
            style::container::ContainerSizes::new()
        }
    }));
    tab.load(server.url("/page.html"));
    let before = tab.engine.layout_runs();
    tab.engine.layout(1280.0);
    let runs = tab.engine.layout_runs() - before;
    assert!(runs <= 5, "{runs} passes: the cycle was not seen");
    // Laid out from the container's measured 200 pixels, not the
    // viewport's fallback.
    let inner = by_id(&tab.engine, "inner");
    let width = tab
        .engine
        .layout(1280.0)
        .iter()
        .find(|f| f.node == inner && matches!(f.kind, layout::FragmentKind::Box))
        .map(|f| f.w);
    assert_eq!(width, Some(100.0));
}

/// A container a query asked about and then taken out of the document
/// is forgotten: the next layout takes one pass, not one for each time a
/// pass found the size of a container that is gone "changed" (2026-12-05:
/// Proton's replaced logo badges took every layout to the bound).
#[test]
fn a_container_taken_out_is_not_asked_about_again() {
    let server = serve(|path| (path == "/page.html").then(|| html(PAGE)));
    let mut tab = Tab::new();
    tab.engine.set_viewport(1280, 800);
    tab.load(server.url("/page.html"));
    tab.engine.layout(1280.0);
    let inner = by_id(&tab.engine, "inner");
    let container = tab.engine.shown.document.parent(inner).unwrap();
    let styles = &tab.engine.shown.styled.as_ref().unwrap().styles;
    assert!(styles.queried_containers().any(|n| n == container));
    tab.engine.mutate(|document| {
        let parent = document.parent(container).unwrap();
        document.remove_child(parent, container).unwrap();
    });
    let before = tab.engine.layout_runs();
    tab.engine.layout(1280.0);
    assert_eq!(tab.engine.layout_runs() - before, 1);
    let styles = &tab.engine.shown.styled.as_ref().unwrap().styles;
    assert!(!styles.queried_containers().any(|n| n == container));
}
