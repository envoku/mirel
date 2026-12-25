use super::*;

/// An engine over the bundled test font: the same text metrics on
/// every machine, and a machine without fonts still runs the tests
/// rather than passing them on nothing.
fn test_engine() -> Engine {
    Engine::with_fonts(
        text::FontCollection::from_bytes(text::TEST_FONT.to_vec(), 0)
            .expect("the bundled font parses"),
    )
}

#[test]
fn a_smooth_scroll_on_its_way_is_compared_where_it_is_not_where_it_goes() {
    // CI's input fuzzing (G252's check): ArrowRight began a smooth
    // scroll across to 17px on a clock that never moved, so the
    // engine was at 5.67px on its way there; the fresh engine, given
    // the offset, rests there. A scroll not yet at rest is compared
    // by its pixels where it is, not by where it goes.
    let page = "<!DOCTYPE html><style>body { margin: 0; font-size: 10px }</style>             <form><input placeholder=find><input type=checkbox id=c><label for=c>c</label>             <input type=radio name=r><input type=radio name=r checked>             <select><option>one<option selected>two</select><button>go</button></form>             <a href=#t>t</a><p id=t>target</p>";
    let at = FrameTime::at(Duration::ZERO);
    let mut engine = test_engine();
    engine.set_clock(Arc::new(|| Duration::ZERO));
    engine.load_document(page);
    engine.frame_at(160, 120, at);
    assert!(engine.max_scroll_x() > 10.0, "{}", engine.max_scroll_x());
    let right = Key::new("ArrowRight", "ArrowRight");
    engine.key_down(&right);
    engine.key_up(&right);
    engine.frame_at(160, 120, at);
    let (x, target) = (engine.scroll_x(), engine.scroll_targets(None).0);
    assert!(x > 0.0 && x < target, "on its way: {x} to {target}");
    let mut fresh = test_engine();
    fresh.set_clock(Arc::new(|| Duration::ZERO));
    if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 160, 120) {
        panic!("{difference}");
    }
}

#[test]
fn a_page_scrolled_across_compares_with_a_fresh_engine_scrolled_as_far() {
    // The input fuzz's: ArrowRight scrolled a page a few pixels wider
    // than the viewport across, and the fresh engine was not; a
    // scroll container's offset across is given it too.
    let mut engine = test_engine();
    engine.set_preferences(REDUCED);
    engine.load_document(
        "<body style='margin: 0'><div style='width: 203px; height: 20px; \
             border-left: 2px solid #212121'></div><div id=s style='width: 40px; \
             overflow-x: scroll'><div style='width: 90px; height: 10px; \
             border-left: 30px solid #f00; background: #00f'></div></div>",
    );
    engine.frame(200, 100);
    let right = Key::new("ArrowRight", "ArrowRight");
    engine.key_down(&right);
    engine.key_up(&right);
    let s = node_by_id(&engine, "s");
    engine.scroll_element_to_x(s, 25.0, true);
    engine.frame(200, 100);
    assert_eq!((engine.scroll_x(), engine.element_scroll_x(s)), (5.0, 25.0));
    let mut fresh = test_engine();
    if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 200, 100) {
        panic!("{difference}");
    }
}

#[test]
fn a_canvas_a_script_made_compares_with_a_fresh_engine_by_its_place() {
    // The canvas's node is numbered as a script made it here and as
    // its markup is parsed in the fresh engine's snapshot: the
    // comparison names it by its place (found by dom_api at M31).
    let mut engine = test_engine();
    engine.set_scripting(true);
    engine.load_document("<p>a</p><p>b</p>");
    differential::run_script(
        &mut engine,
        "var c = document.createElement('canvas'); c.width = 8; c.height = 4;             document.body.insertBefore(c, document.body.firstChild);",
    );
    engine.frame(200, 100);
    let mut fresh = test_engine();
    fresh.set_scripting(true);
    if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 200, 100) {
        panic!("{difference}");
    }
}

#[test]
fn comments_and_a_doctype_compare_with_a_fresh_engine_left_out() {
    // The snapshot has no comments, doctypes or processing
    // instructions, so the comparison counts neither engine's (found
    // by dom_api in gap batch D).
    let mut engine = test_engine();
    engine.set_scripting(true);
    engine.load_document("<!DOCTYPE html><!-- a --><p>a<!-- b -->b</p>");
    differential::run_script(
        &mut engine,
        "document.body.appendChild(document.createComment('c')); \
             document.body.appendChild(document.createProcessingInstruction('x', 'y'));",
    );
    engine.frame(200, 100);
    let mut fresh = test_engine();
    fresh.set_scripting(true);
    if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 200, 100) {
        panic!("{difference}");
    }
}

#[test]
fn a_rule_a_script_deleted_compares_with_a_fresh_engine_gone() {
    // The markup still holds the rule; the fresh engine takes the
    // sheets as the CSSOM left them (found by dom_api in gap batch
    // D).
    let mut engine = test_engine();
    engine.set_scripting(true);
    engine.load_document("<style>.c { color: red }</style><p class=c>a</p>");
    differential::run_script(&mut engine, "document.styleSheets[0].deleteRule(0);");
    engine.frame(200, 100);
    let mut fresh = test_engine();
    fresh.set_scripting(true);
    if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 200, 100) {
        panic!("{difference}");
    }
}

#[test]
fn an_svg_a_script_made_compares_with_a_fresh_engine_by_its_place() {
    // As a canvas's: an outer svg's drawing names its element, which
    // the two engines number apart (found by dom_api at M32).
    let mut engine = test_engine();
    engine.set_scripting(true);
    engine.load_document("<p>a</p><p>b</p>");
    differential::run_script(
        &mut engine,
        "var s = document.createElementNS('http://www.w3.org/2000/svg', 'svg'); \
             document.body.insertBefore(s, document.body.firstChild);",
    );
    engine.frame(200, 100);
    let mut fresh = test_engine();
    fresh.set_scripting(true);
    if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 200, 100) {
        panic!("{difference}");
    }
}

#[test]
fn a_canvas_drawn_in_view_compares_with_a_fresh_engine_by_its_bitmap() {
    // A canvas's bitmap is no markup's: the fresh engine is given the
    // engine's (found by dom_api at M33, a canvas drawn in view).
    let mut engine = test_engine();
    engine.set_scripting(true);
    engine.load_document("<body style='margin: 0'>");
    differential::run_script(
        &mut engine,
        "var c = document.createElement('canvas'); c.width = 20; c.height = 10; \
             document.body.append(c); var x = c.getContext('2d'); \
             x.fillStyle = 'red'; x.fillRect(0, 0, 5, 5);",
    );
    engine.frame(200, 100);
    let mut fresh = test_engine();
    fresh.set_scripting(true);
    if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 200, 100) {
        panic!("{difference}");
    }
}

#[test]
fn a_canvas_a_script_resizes_is_laid_out_again() {
    // Its size is its attributes', no style's: a change of them is
    // laid out (found by dom_api at M33; so since M30).
    for (change, size) in [
        ("c.height = 150", (15.0, 150.0)),
        ("c.setAttribute('height', '150')", (15.0, 150.0)),
        ("c.removeAttribute('height')", (15.0, 150.0)),
        ("c.removeAttribute('width')", (300.0, 0.0)),
    ] {
        let mut engine = test_engine();
        engine.set_scripting(true);
        engine.load_document("<p>a</p>");
        differential::run_script(
            &mut engine,
            "var c = document.createElement('canvas'); c.width = 15; c.height = 0; \
                 document.body.append(c);",
        );
        engine.frame(64, 48);
        differential::run_script(&mut engine, change);
        engine.frame(64, 48);
        let canvas = engine
            .fragments(64.0)
            .into_iter()
            .find(|f| matches!(f.kind, layout::FragmentKind::Replaced(_)))
            .expect("the canvas");
        assert_eq!((canvas.w, canvas.h), size, "{change}");
        let mut fresh = test_engine();
        fresh.set_scripting(true);
        if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 64, 48) {
            panic!("{change}: {difference}");
        }
    }
}

#[test]
fn a_frames_document_is_loaded_in_the_fresh_engine_before_it_is_drawn() {
    // The fresh engine's frames load their documents again, at a
    // poll, before it draws (found by dom_api at M33).
    let mut engine = test_engine();
    engine.set_scripting(true);
    engine.load_document(
        "<body style='margin: 0'><iframe style='border: 0' srcdoc=\"<body style='margin: 0'>\
             <div style='width: 20px; height: 20px; background: red'></div>\"></iframe>",
    );
    while !engine.frames_settled() {
        engine.poll_network();
    }
    let shown = engine.frame(200, 100);
    assert_eq!(px(&shown, 200, 5, 5), [255, 0, 0, 255], "the frame's div");
    let mut fresh = test_engine();
    fresh.set_scripting(true);
    if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 200, 100) {
        panic!("{difference}");
    }
}

#[test]
fn a_video_a_script_made_compares_with_a_fresh_engine_by_its_place() {
    // As a frame's: a video's box names its element, which the two
    // engines number apart (found by mutation at M40).
    let mut engine = test_engine();
    engine.set_scripting(true);
    engine.load_document("<p>a</p><p>b</p>");
    differential::run_script(
        &mut engine,
        "var v = document.createElement('video');              document.body.insertBefore(v, document.body.firstChild);",
    );
    engine.frame(200, 100);
    let mut fresh = test_engine();
    fresh.set_scripting(true);
    if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 200, 100) {
        panic!("{difference}");
    }
}

#[test]
fn a_frame_a_script_made_compares_with_a_fresh_engine_by_its_place() {
    // As a canvas's: a frame's box names its element, which the two
    // engines number apart (found by dom_api at M33).
    let mut engine = test_engine();
    engine.set_scripting(true);
    engine.load_document("<p>a</p><p>b</p>");
    differential::run_script(
        &mut engine,
        "var f = document.createElement('iframe'); \
             document.body.insertBefore(f, document.body.firstChild);",
    );
    engine.frame(200, 100);
    let mut fresh = test_engine();
    fresh.set_scripting(true);
    if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 200, 100) {
        panic!("{difference}");
    }
}

#[test]
fn an_image_is_drawn_at_its_tiles_size_on_the_raster_whole_and_unturned() {
    let image = |crop, orientation| paint::ImageRef {
        id: 1,
        frame: 0,
        orientation,
        crop,
        pixels: None,
    };
    let plain = image(None, images::Orientation::Normal);
    let tile = [5.0, 5.0, 40.0, 10.0];
    let identity = style::transform::Matrix::IDENTITY;
    assert_eq!(drawn_size(&identity, tile, &plain), (40.0, 10.0));
    let doubled = style::transform::Matrix::scale(2.0, 3.0, 1.0);
    assert_eq!(drawn_size(&doubled, tile, &plain), (80.0, 30.0));
    let slice = image(Some([0.0, 0.5, 0.25, 1.0]), images::Orientation::Normal);
    assert_eq!(drawn_size(&identity, tile, &slice), (160.0, 20.0));
    let turned = image(None, images::Orientation::Rotate90);
    assert_eq!(drawn_size(&identity, tile, &turned), (10.0, 40.0));
}

#[test]
fn a_gradient_background_is_drawn_with_no_fetch() {
    let mut engine = test_engine();
    engine.load_document(
            "<body style='margin: 0'><div style='width: 100px; height: 10px;              background: linear-gradient(to right, red, blue)'></div>",
        );
    let frame = engine.frame(120, 20);
    let at = |x: usize, y: usize| {
        let i = (y * 120 + x) * 4;
        [frame[i], frame[i + 1], frame[i + 2]]
    };
    assert_eq!(at(0, 5), [254, 0, 1]);
    assert_eq!(at(99, 5), [1, 0, 254]);
    assert_eq!(at(110, 5), [255, 255, 255]);
}

/// A test engine showing the built-in page.
fn builtin_engine() -> Engine {
    let mut engine = test_engine();
    engine.load_document(pages::ABOUT_MIREL);
    engine
}

#[test]
fn a_new_engine_shows_the_initial_about_blank() {
    let engine = test_engine();
    assert_eq!(engine.url().map(Url::as_str), Some("about:blank"));
    assert_eq!(engine.document().text_content(engine.document().root()), "");
    assert_eq!(engine.load_state(), &LoadState::Loaded);
    assert!(!engine.can_go_back() && !engine.can_go_forward());
}

#[test]
fn an_svg_elements_content_is_never_laid_out_as_the_pages() {
    // M32: SVG draws its own; its `text` and `title` make no runs
    // of the page's text, MathML's content still does.
    let mut engine = test_engine();
    engine.load_document(
        "<p>a<svg><title>t</title><text>b</text><style>s</style></svg>c\
             <math><mi>x</mi></math></p>",
    );
    let runs: Vec<String> = engine
        .fragments(800.0)
        .into_iter()
        .filter_map(|f| match f.kind {
            layout::FragmentKind::Text(text) => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(runs.concat(), "acx");
}

#[test]
fn an_inline_svg_is_sized_as_the_reference_browser_sizes_it() {
    // M32, the design note's probe: in 400 wide boxes.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0; font: 16px sans-serif } .box { width: 400px }</style>\
             <div class=box><svg id=a></svg></div>\
             <div class=box><svg id=b viewBox='0 0 100 50'></svg></div>\
             <div class=box><svg id=c width=100 viewBox='0 0 100 50'></svg></div>\
             <div class=box><svg id=d height=40 viewBox='0 0 100 50'></svg></div>\
             <div class=box><svg id=e width=50% height=20></svg></div>\
             <div class=box><svg id=f width=120 height=30></svg></div>\
             <div class=box><svg id=g width=0 height=0></svg></div>\
             <div class=box><svg id=i style='width: 77px' width=10 height=10></svg></div>\
             <div class=box><svg id=j width=-5 height=abc></svg></div>\
             <div class=box><svg id=k viewBox='0 0 0 0' width=10 height=10></svg></div>\
             <div class=box><svg id=l viewBox='0 0 2 1' style='padding: 10px'></svg></div>\
             <div class=box><svg id=o viewBox='0 0 2 1' style='margin: 0 30px'></svg></div>\
             <div style='display: flex; width: 150px'>\
             <svg id=m viewBox='0 0 1 1' style='margin-right: 50px; flex: 1 0 auto'></svg></div>\
             <div style='display: flex; align-items: flex-start'>\
             <svg id=n viewBox='0 0 1 1' style='max-height: 60px'></svg></div>",
    );
    let fragments = engine.fragments(800.0);
    let mut sizes = Vec::new();
    fn find(fragments: &[layout::Fragment], out: &mut Vec<(NodeId, f32, f32)>) {
        for f in fragments {
            if let layout::FragmentKind::Replaced(layout::Replaced::Svg { node, .. }) = &f.kind {
                out.push((*node, f.w, f.h));
            }
            find(&f.children, out);
        }
    }
    find(&fragments, &mut sizes);
    let size = |id: &str| {
        let node = crate::testing::by_id(&engine, id);
        sizes
            .iter()
            .find(|(n, ..)| *n == node)
            .map(|&(_, w, h)| (w, h))
    };
    assert_eq!(size("a"), Some((300.0, 150.0)));
    assert_eq!(
        size("b"),
        Some((400.0, 200.0)),
        "a ratio takes the width it has"
    );
    assert_eq!(size("c"), Some((100.0, 50.0)));
    assert_eq!(size("d"), Some((80.0, 40.0)));
    assert_eq!(size("e"), Some((200.0, 20.0)));
    assert_eq!(size("f"), Some((120.0, 30.0)));
    assert_eq!(size("g"), Some((0.0, 0.0)));
    assert_eq!(size("i"), Some((77.0, 10.0)));
    assert_eq!(size("j"), Some((0.0, 150.0)));
    assert_eq!(size("k"), Some((10.0, 10.0)));
    assert_eq!(
        size("l"),
        Some((380.0, 190.0)),
        "its padding off the width it has"
    );
    assert_eq!(
        size("m"),
        Some((100.0, 100.0)),
        "its margins off the width it has, a flex item's base size"
    );
    assert_eq!(
        size("n"),
        Some((60.0, 60.0)),
        "its max-height through its ratio"
    );
    assert_eq!(
        size("o"),
        Some((340.0, 170.0)),
        "its margins off a block's width"
    );
}

#[test]
fn an_inline_svg_is_drawn_and_hit_at_its_shapes() {
    let mut engine = test_engine();
    engine.load_document(
        "<body style='margin: 0'><svg id=s width=40 height=20 style='display: block'>\
             <rect id=r width=20 height=20 fill=red></rect>\
             <circle id=c cx=30 cy=10 r=5 fill=blue></circle></svg>",
    );
    let frame = engine.frame(100, 40);
    let at = |x: usize, y: usize| {
        let i = (y * 100 + x) * 4;
        [frame[i], frame[i + 1], frame[i + 2]]
    };
    assert_eq!(at(10, 10), [255, 0, 0]);
    assert_eq!(at(30, 10), [0, 0, 255]);
    assert_eq!(at(38, 2), [255, 255, 255]);
    let [r, c, s] = ["r", "c", "s"].map(|name| Some(crate::testing::by_id(&engine, name)));
    assert_eq!(engine.hit_test(10.0, 10.0), r);
    assert_eq!(engine.hit_test(30.0, 10.0), c);
    assert_eq!(engine.hit_test(38.0, 2.0), s, "between the shapes, the svg");
    // Styled by a sheet of SVG's own `<style>`.
    engine.load_document(
        "<body style='margin: 0'><svg width=40 height=20 style='display: block'>\
             <style>rect { fill: blue }</style><rect width=20 height=20 fill=red></rect></svg>",
    );
    let frame = engine.frame(100, 40);
    assert_eq!(frame[(10 * 100 + 10) * 4..][..3], [0, 0, 255]);
    // Drawn again at a larger raster when scaled: a sharp edge.
    engine.load_document(
        "<body style='margin: 0'><svg width=10 height=10 viewBox='0 0 10 10' \
             style='display: block; transform: scale(4); transform-origin: 0 0'>\
             <circle cx=5 cy=5 r=4 fill=black></circle></svg>",
    );
    let frame = engine.frame(60, 60);
    let alpha_like = |x: usize, y: usize| frame[(y * 60 + x) * 4];
    // Across the circle's edge at row 20, at most one pixel between
    // black and white, as a drawing at 40 by 40 has.
    let row: Vec<u8> = (0..20).map(|x| alpha_like(x, 20)).collect();
    let between = row.iter().filter(|&&v| v > 30 && v < 225).count();
    assert!(between <= 2, "{row:?}");
}

#[test]
fn an_svgs_drawing_lands_on_whole_device_pixels() {
    // M32.4: at 1.25 an svg 10 CSS pixels in starts 12.5 device
    // pixels in; its drawing lands at 13, a pixel to a pixel, no
    // column of it half covered.
    let mut engine = test_engine();
    engine.set_scale_factor(1.25);
    engine.load_document(
        "<body style='margin: 10px'><svg width=16 height=16 style='display: block'>\
             <rect width=16 height=16 fill=blue></rect></svg>",
    );
    let frame = engine.frame(100, 100);
    let at = |x: usize, y: usize| {
        let i = (y * 100 + x) * 4;
        [frame[i], frame[i + 1], frame[i + 2]]
    };
    assert_eq!(at(12, 20), [255, 255, 255]);
    assert_eq!(at(13, 20), [0, 0, 255]);
    assert_eq!(at(32, 20), [0, 0, 255]);
    assert_eq!(at(33, 20), [255, 255, 255]);
}

#[test]
fn a_change_within_an_svg_is_drawn_and_lays_nothing_out() {
    let mut engine = test_engine();
    engine.load_document(
        "<body style='margin: 0'><svg id=s width=20 height=20 style='display: block'>\
             <rect id=r width=20 height=20 fill=red></rect>\
             <path id=p d='M0 0' fill=lime></path></svg><p>after</p>",
    );
    let frame = engine.frame(40, 40);
    assert_eq!(&frame[0..3], [255, 0, 0]);
    let (runs, kept) = (engine.layout_runs(), engine.layouts_kept());
    let [svg, rect, path] = ["s", "r", "p"].map(|id| crate::testing::by_id(&engine, id));
    engine.mutate(|d| d.set_attribute(rect, "fill", "blue").unwrap());
    let frame = engine.frame(40, 40);
    assert_eq!(&frame[0..3], [0, 0, 255]);
    // A path's data, which no style reads.
    engine.mutate(|d| d.set_attribute(path, "d", "M0 0 H5 V5 H0 Z").unwrap());
    let frame = engine.frame(40, 40);
    assert_eq!(&frame[(2 * 40 + 2) * 4..(2 * 40 + 2) * 4 + 3], [0, 255, 0]);
    // A shape put in.
    engine.mutate(|d| {
        let more = d
            .create_element_ns(
                dom::Namespace::Svg,
                "rect",
                vec![
                    ("x".into(), "10".into()),
                    ("y".into(), "10".into()),
                    ("width".into(), "10".into()),
                    ("height".into(), "10".into()),
                    ("fill".into(), "black".into()),
                ],
            )
            .unwrap();
        d.append_child(svg, more).unwrap();
    });
    let frame = engine.frame(40, 40);
    assert_eq!(
        &frame[(15 * 40 + 15) * 4..(15 * 40 + 15) * 4 + 3],
        [0, 0, 0]
    );
    assert_eq!(
        (engine.layout_runs() - runs, engine.layouts_kept() - kept),
        (0, 3),
        "the layout stood"
    );
    // Scaled, it is drawn again at its new size: sharp.
    engine.mutate(|d| {
        d.set_attribute(
            svg,
            "style",
            "display: block; transform: scale(4); transform-origin: 0 0",
        )
        .unwrap()
    });
    let frame = engine.frame(100, 100);
    // The black rect's edge at x 40 (10 scaled 4 times), whole pixels.
    let row: Vec<u8> = (36..44).map(|x| frame[(60 * 100 + x) * 4]).collect();
    assert!(row.iter().all(|&v| !(10..=245).contains(&v)), "{row:?}");
}

#[test]
fn a_nested_svg_is_content_and_a_new_size_builds_the_tree_again() {
    let mut engine = test_engine();
    engine.load_document(
        "<body style='margin: 0'><svg width=50% height=10 viewBox='0 0 10 10' \
             preserveAspectRatio=none style='display: block'>\
             <svg id=n width=10 height=10><rect width=10 height=10 fill=red></rect></svg></svg>",
    );
    let red =
        |frame: &[u8], width: usize, x: usize| frame[(5 * width + x) * 4..][..3] == [255, 0, 0];
    let frame = engine.frame(100, 20);
    assert!(red(&frame, 100, 49) && !red(&frame, 100, 51));
    let (runs, kept) = (engine.layout_runs(), engine.layouts_kept());
    let nested = crate::testing::by_id(&engine, "n");
    engine.mutate(|d| d.set_attribute(nested, "width", "5").unwrap());
    let frame = engine.frame(100, 20);
    assert!(red(&frame, 100, 20) && !red(&frame, 100, 30));
    assert_eq!(
        (engine.layout_runs() - runs, engine.layouts_kept() - kept),
        (0, 1),
        "a nested svg's change lays nothing out"
    );
    // Twice as wide a viewport: the svg twice as wide, its tree
    // built again for it.
    let frame = engine.frame(200, 20);
    assert!(red(&frame, 200, 40) && !red(&frame, 200, 60));
}

#[test]
fn an_svg_is_drawn_within_the_pixels_a_canvas_may_have() {
    let (w, h) = svg_raster_size((20_000.0, 20_000.0));
    assert!(u64::from(w) * u64::from(h) <= svg::MAX_SVG_PIXELS);
    assert_eq!(w, h, "in its ratio");
    assert_eq!(svg_raster_size((10.4, 0.0)), (11, 1));
}

#[test]
fn a_page_is_drawn_at_the_displays_scale() {
    // M32.4: laid out in CSS pixels, drawn in device pixels, its
    // SVG drawn at the pixels it lands on, its media and
    // `devicePixelRatio` saying the scale.
    let mut engine = test_engine();
    engine.set_scale_factor(2.0);
    engine.load_document(
        "<style>body { margin: 0 } div { width: 10px; height: 10px; background: red }\
             @media (min-resolution: 2dppx) { div { background: blue } }</style>\
             <div></div><svg id=s width=10 height=10 style='display: block'>\
             <rect id=r width=5 height=10 fill=lime></rect></svg>",
    );
    let frame = engine.frame(40, 60);
    let at = |x: usize, y: usize| {
        let i = (y * 40 + x) * 4;
        [frame[i], frame[i + 1], frame[i + 2]]
    };
    assert_eq!(
        at(19, 19),
        [0, 0, 255],
        "the div twice as large, its media at 2dppx"
    );
    assert_eq!(at(21, 5), [255, 255, 255]);
    assert_eq!(at(9, 21), [0, 255, 0], "the svg below it");
    assert_eq!(at(11, 21), [255, 255, 255]);
    // Positions are CSS pixels.
    let r = crate::testing::by_id(&engine, "r");
    assert_eq!(engine.hit_test(2.0, 12.0), Some(r));
    assert_eq!(engine.viewport(), (20, 30), "the viewport in CSS pixels");
    // The svg's drawing has the device's pixels; at another scale it
    // is drawn again, its styles as they were (no rule reads the
    // resolution here).
    engine.load_document(
        "<body style='margin: 0'><svg id=s width=10 height=10 style='display: block'>\
             <rect width=5 height=10 fill=lime></rect></svg>",
    );
    engine.frame(40, 60);
    let s = crate::testing::by_id(&engine, "s");
    let raster = |engine: &Engine| {
        engine
            .shown
            .svgs
            .get(&s)
            .and_then(|d| d.drawn.as_ref())
            .map(|(size, ..)| *size)
    };
    assert_eq!(raster(&engine), Some((20, 20)));
    engine.set_scale_factor(3.0);
    engine.frame(60, 90);
    assert_eq!(raster(&engine), Some((30, 30)));
    // Out of range, or no number: kept within or ignored.
    engine.set_scale_factor(f32::NAN);
    assert_eq!(engine.scale_factor(), 3.0);
    engine.set_scale_factor(100.0);
    assert_eq!(engine.scale_factor(), 8.0);
}

#[test]
fn a_root_with_no_box_leaves_the_canvas_white() {
    let mut engine = test_engine();
    engine.load_document("<html style='display: none'><p>hidden</p>");
    let frame = engine.frame(64, 32);
    assert!(frame.chunks(4).all(|p| p == [0xff, 0xff, 0xff, 0xff]));
}

#[test]
fn frame_produces_full_size_buffer() {
    let mut engine = test_engine();
    let buf = engine.frame(64, 32);
    assert_eq!(buf.len(), 64 * 32 * 4);
}

#[test]
fn builtin_document_parses_to_expected_text() {
    let engine = builtin_engine();
    assert!(
        engine
            .document()
            .text_content(engine.document().root())
            .contains("Hello from Mirel Browser")
    );
}

#[test]
fn loading_a_document_replaces_the_tree() {
    let mut engine = test_engine();
    engine.load_document("<h1>Alpha</h1>");
    assert_eq!(
        engine.document().text_content(engine.document().root()),
        "Alpha"
    );
}

#[test]
fn different_documents_render_differently() {
    let mut engine = test_engine();
    let before = engine.frame(128, 256);
    engine.load_document("<p>XX</p>");
    let after = engine.frame(128, 256);
    assert_ne!(before, after);
}

#[test]
fn builtin_style_element_parses_into_stylesheet() {
    let engine = builtin_engine();
    assert_eq!(engine.stylesheets().len(), 1);
    let rules = engine.stylesheets()[0].rules.len();
    assert!(rules >= 2, "expected at least h1 and p rules, got {rules}");
}

#[test]
fn loading_a_document_replaces_stylesheets() {
    let mut engine = builtin_engine();
    assert!(!engine.stylesheets().is_empty());
    engine.load_document("<p>no styles here</p>");
    assert!(engine.stylesheets().is_empty());
}

#[test]
fn style_elements_accumulate_into_sheets() {
    let mut engine = test_engine();
    engine.load_document("<style>p { color: red; }</style><p>x</p><style>p { margin: 0; }</style>");
    assert_eq!(engine.stylesheets().len(), 2);
}

// ---- M5 acceptance (roadmap M5.9) --------------------------------------

#[test]
fn deleting_the_style_block_still_yields_ua_styling() {
    let mut engine = test_engine();
    // No `<style>` at all: zero author stylesheets, but the cascade
    // always includes the built-in UA sheet underneath.
    engine.load_document("<html><body><h1>Title</h1><p>Body</p></body></html>");
    assert!(engine.stylesheets().is_empty());
    let h1 = first(&engine, "h1");
    let h1 = engine.styles().get(h1).expect("the h1 is styled");
    // ua.css: `h1 { display: block; font-size: 32px; ... }`.
    assert_eq!(h1.display, style::computed::Display::Block);
    assert_eq!(h1.font_size_px, 32.0);
}

#[test]
fn adding_a_color_rule_visibly_changes_rendered_pixels() {
    // The literal M5.9 acceptance scenario: a screenshot-diff v0 —
    // compare frame buffers before and after a color-changing rule.
    let mut engine = test_engine();
    engine.load_document("<p>Some text to render</p>");
    let before = engine.frame(200, 100);
    engine.load_document("<style>p { color: red; }</style><p>Some text to render</p>");
    let after = engine.frame(200, 100);
    assert_ne!(
        before, after,
        "changing `color` must change the rendered pixels"
    );
}

#[test]
fn a_lists_markers_are_drawn_as_the_reference_browser_draws_them() {
    // M21.6: a disc, a circle stroked a pixel wide along the square's
    // inscribed circle and a square, 5 pixels at 16, their left edge
    // 17 before the list item's, 7 below the line's top — rows of 30.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body, ul { margin: 0 } li { height: 30px }</style>\
             <ul><li>&nbsp;</li></ul><ul style='list-style-type: circle'><li>&nbsp;</li></ul>\
             <ul style='list-style-type: square'><li>&nbsp;</li></ul>",
    );
    let pixels = engine.frame(200, 100);
    let red = |x: usize, y: usize| pixels[(y * 200 + x) * 4];
    let (dark, white) = (100, 250);
    // The disc's middle, and nothing past its square.
    assert!(red(25, 9) < dark);
    assert!(red(22, 9) > white && red(28, 9) > white);
    // The circle's ring, open in the middle.
    assert!(red(22, 39) < 200 && red(28, 39) < 200);
    assert!(red(25, 39) > white);
    // The square, corner to corner.
    assert!(red(23, 67) < dark && red(27, 71) < dark);
    assert!(red(22, 67) > white && red(28, 71) > white);
}

#[test]
fn text_decorations_are_drawn_where_the_reference_browser_draws_them() {
    // M21.7, the rows measured in the reference browser at 16 pixels,
    // each line a pixel thick: an underline a pixel below the
    // baseline, an overline its thickness above the ascent, a
    // line-through a third of the ascent up, a double underline's
    // second line three below the first. The text is transparent;
    // the lines are black.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 } div { height: 40px; padding-left: 10px; color: transparent }\
             </style><div style='text-decoration: underline #000'>xxxxxx</div>\
             <div style='text-decoration: overline #000'>xxxxxx</div>\
             <div style='text-decoration: line-through #000'>xxxxxx</div>\
             <div style='text-decoration: underline double #000'>xxxxxx</div>",
    );
    let pixels = engine.frame(200, 160);
    let dark_rows: Vec<usize> = (0..160)
        .filter(|&y| (0..200).any(|x| pixels[(y * 200 + x) * 4] < 100))
        .collect();
    assert_eq!(dark_rows, [16, 39, 89, 136, 139]);
    // From the text's start to its end.
    let dark = |y: usize| -> Vec<usize> {
        (0..200)
            .filter(|&x| pixels[(y * 200 + x) * 4] < 100)
            .collect()
    };
    let row = dark(16);
    assert_eq!(row.first(), Some(&10));
    assert!(row.windows(2).all(|w| w[1] == w[0] + 1));
}

#[test]
fn display_none_removes_the_element_from_the_frame() {
    let mut engine = test_engine();
    engine.load_document("<p>Visible</p>");
    let with_p = engine.frame(200, 100);
    engine.load_document("<style>p { display: none; }</style><p>Visible</p>");
    let without_p = engine.frame(200, 100);
    assert_ne!(with_p, without_p);
}

// ---- M6 acceptance (roadmap M6.10) -------------------------------------

#[test]
fn fragments_resolve_real_box_model_geometry() {
    let mut engine = test_engine();
    engine.load_document(
        "<style>div { display: block; width: 100px; height: 50px;
                          margin: 10px; padding: 5px;
                          border-width: 2px; border-style: solid; }</style>\
             <div></div>",
    );
    let boxes = boxes_of(&engine, "div");
    let div = &boxes[0];
    // border-box: 100 + 2*5 + 2*2 = 114 wide, 50 + 2*5 + 2*2 = 64
    // tall. The implied body's 8px margin (the UA sheet) puts it at
    // x = 18; its top margin and the div's adjoin, so y is their
    // collapsed 10, not 18.
    assert_eq!((div.x, div.y, div.w, div.h), (18.0, 10.0, 114.0, 64.0));
}

/// The box fragments of every `tag` element, in tree order.
fn boxes_of(engine: &Engine, tag: &str) -> Vec<layout::Fragment> {
    let document = engine.document();
    engine
        .fragments(800.0)
        .into_iter()
        .filter(|f| {
            matches!(f.kind, layout::FragmentKind::Box) && document.tag(f.node) == Some(tag)
        })
        .collect()
}

/// The first element named `tag` in the engine's document, in tree
/// order.
fn first(engine: &Engine, tag: &str) -> NodeId {
    let document = engine.document();
    document
        .subtree(document.root())
        .find(|&node| document.tag(node) == Some(tag))
        .unwrap_or_else(|| panic!("a {tag} element"))
}

#[test]
fn adjacent_margins_collapse_through_the_real_pipeline() {
    let mut engine = test_engine();
    engine.load_document(
        "<style>p { display: block; margin: 20px 0; }</style>\
             <p>one</p><p>two</p>",
    );
    let boxes = boxes_of(&engine, "p");
    assert_eq!(boxes.len(), 2);
    // The gap between the two border-boxes is max(20, 20) = 20, not
    // the sum (40) — `boxes[0].h` is its own real content height
    // (one line of text), unrelated to the collapsing itself.
    assert_eq!(boxes[1].y, boxes[0].y + boxes[0].h + 20.0);
}

#[test]
fn builtin_document_renders_the_card_background_and_border() {
    let engine = builtin_engine();
    let fragments = engine.fragments(800.0);
    let has_card_background = fragments
        .iter()
        .any(|f| matches!(f.kind, layout::FragmentKind::Box) && f.style.background_color.a > 0.0);
    assert!(
        has_card_background,
        "the built-in demo's .card background should paint (M6.8)"
    );
}

// ---- M16 acceptance (roadmap M16.6) -------------------------------------

#[test]
fn the_builtin_page_shows_each_pseudo_element() {
    use style::selector_matching::PseudoElement::{After, Before, FirstLetter};
    let engine = builtin_engine();
    let fragments = engine.fragments(800.0);
    let text = |f: &layout::Fragment| match &f.kind {
        layout::FragmentKind::Text(t) => Some(t.clone()),
        _ => None,
    };
    let generated = |pseudo| -> Vec<String> {
        fragments
            .iter()
            .filter(|f| f.generated == Some(pseudo))
            .filter_map(text)
            .collect()
    };
    let texts: Vec<String> = fragments.iter().filter_map(text).collect();
    // A drop cap: the lead paragraph's first letter, floated.
    assert!(
        fragments
            .iter()
            .any(|f| f.generated == Some(FirstLetter)
                && f.style.float == style::computed::Float::Left)
    );
    assert_eq!(generated(FirstLetter), ["P"]);
    // Its first line in capitals, and its last in its own case.
    assert!(texts.iter().any(|t| t == "SEUDO-ELEMENTS"));
    assert!(texts.iter().any(|t| t == "citation"));
    // The cards labelled from their attributes, and closed.
    let before = generated(Before);
    for label in ["MODEL", "HIDDEN", "AUTO"] {
        assert!(before.iter().any(|t| t == label), "{label}");
    }
    let after = generated(After);
    assert!(after.iter().any(|t| t == "\u{a7}"));
    // Quotation marks, a quotation in a quotation, and French ones.
    for mark in ["\u{201c}", "\u{2018}", "\u{ab}\u{a0}"] {
        assert!(before.iter().any(|t| t == mark), "{mark}");
    }
    for mark in ["\u{2019}", "\u{201d}", "\u{a0}\u{bb}"] {
        assert!(after.iter().any(|t| t == mark), "{mark}");
    }
}

// ---- M17 acceptance (roadmap M17.10) ------------------------------------

#[test]
fn the_builtin_page_lays_its_cards_out_with_flexbox() {
    // The cards are flex items: at 800px three share the first row,
    // side by side and grown alike, and the fourth wraps onto a row
    // of its own, which it fills; at 400px each has a row.
    let engine = builtin_engine();
    let cards = |width: f32| -> Vec<(f32, f32, f32)> {
        let document = engine.document();
        engine
            .fragments(width)
            .into_iter()
            .filter(|f| {
                matches!(f.kind, layout::FragmentKind::Box)
                    && f.generated.is_none()
                    && document
                        .attr(f.node, "class")
                        .is_some_and(|c| c.split(' ').any(|c| c == "card"))
            })
            .map(|f| (f.x, f.y, f.w))
            .collect()
    };
    let wide = cards(800.0);
    assert_eq!(wide.len(), 4);
    assert!(wide[0].1 == wide[1].1 && wide[1].1 == wide[2].1, "{wide:?}");
    assert!(wide[0].0 < wide[1].0 && wide[1].0 < wide[2].0, "{wide:?}");
    assert!(wide[0].2 == wide[1].2 && wide[1].2 == wide[2].2, "{wide:?}");
    assert!(wide[3].1 > wide[0].1 && wide[3].2 > wide[0].2, "{wide:?}");
    let narrow = cards(400.0);
    assert!(
        narrow
            .windows(2)
            .all(|p| p[1].1 > p[0].1 && p[1].0 == p[0].0),
        "{narrow:?}"
    );
}

// ---- M18 acceptance (roadmap M18.7) ------------------------------------

#[test]
fn the_builtin_page_lays_its_tiles_out_with_grid() {
    // The tiles are grid items in as many 150px-or-wider columns as
    // the page has room for: five at 800px and two at 400px, the
    // first tile across them all and the wide ones over two columns
    // and the gap between. Dense packing puts a later narrow tile in
    // a hole a wide one left: at 400px, M12 beside M9.
    let engine = builtin_engine();
    let tiles = |width: f32| -> Vec<(f32, f32, f32)> {
        let document = engine.document();
        engine
            .fragments(width)
            .into_iter()
            .filter(|f| {
                matches!(f.kind, layout::FragmentKind::Box)
                    && f.generated.is_none()
                    && document
                        .attr(f.node, "class")
                        .is_some_and(|c| c.split(' ').any(|c| c == "tile"))
            })
            .map(|f| (f.x, f.y, f.w))
            .collect()
    };
    for (width, columns) in [(800.0, 5), (400.0, 2)] {
        let tiles = tiles(width);
        assert_eq!(tiles.len(), 14, "{tiles:?}");
        let (all, rest) = tiles.split_first().expect("a tile");
        let mut lefts: Vec<f32> = rest.iter().map(|t| t.0).collect();
        lefts.sort_by(f32::total_cmp);
        lefts.dedup();
        assert_eq!(lefts.len(), columns, "{width}: {tiles:?}");
        let right = rest.iter().map(|t| t.0 + t.2).fold(0.0, f32::max);
        assert!(
            all.0 == lefts[0] && all.0 + all.2 == right,
            "{width}: {tiles:?}"
        );
        assert!(rest.iter().all(|t| t.1 > all.1), "{width}: {tiles:?}");
        let narrow = rest[0].2;
        for wide in [rest[1], rest[2], rest[5], rest[11]] {
            assert!(
                (wide.2 - (2.0 * narrow + 8.0)).abs() < 0.01,
                "{width}: {tiles:?}"
            );
        }
    }
    let narrow = tiles(400.0);
    let (m9, m10, m12) = (narrow[1], narrow[2], narrow[4]);
    assert!(m12.1 == m9.1 && m12.0 > m9.0 && m10.1 > m9.1, "{narrow:?}");
}

#[test]
fn the_user_agent_sheets_margins_are_in_ems_of_the_elements_own_font() {
    // HTML's rendering section: a heading's size in ems of its
    // parent's font, and its margins and a paragraph's in ems of its
    // own, whatever font size the author gives it.
    let mut engine = test_engine();
    engine.load_document(
        "<h1>a</h1><h1 style=\"font-size: 24px\">b</h1><h3>c</h3>\
             <p style=\"font-size: 20px\">d</p><div style=\"font-size: 10px\"><h2>e</h2></div>",
    );
    let styles: Vec<(f32, f32)> = {
        let document = engine.document().clone();
        let elements: Vec<NodeId> = document
            .subtree(document.root())
            .filter(|&n| matches!(document.tag(n), Some("h1" | "h2" | "h3" | "p")))
            .collect();
        let styles = engine.styles();
        elements
            .into_iter()
            .map(|n| {
                let style = styles.get(n).expect("styled");
                let margin = match &style.margin[style::computed::TOP] {
                    style::computed::LengthPercentageAuto::Px(px) => *px,
                    other => panic!("{other:?}"),
                };
                (style.font_size_px, margin)
            })
            .collect()
    };
    let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01;
    let expected = [
        (32.0, 21.44),
        (24.0, 16.08),
        (18.72, 18.72),
        (20.0, 20.0),
        (15.0, 12.45),
    ];
    assert!(
        styles.iter().zip(expected).all(|(s, e)| near(*s, e)),
        "{styles:?}"
    );
}

// ---- M21 acceptance (roadmap M21.8) ------------------------------------

#[test]
fn the_builtin_page_takes_its_themes_colours_under_each_scheme() {
    // Its colours are custom properties declared once on :root, for a
    // light scheme and again for a dark one, which every rule reads.
    use style::computed::Color;
    let hex = |rgb: u32| Color::rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
    for (scheme, page, heading, text, surface, link) in [
        (
            ColorScheme::Light,
            0xeff1f5,
            0x4c4f69,
            0x5c5f77,
            0xccd0da,
            0x1e66f5,
        ),
        (
            ColorScheme::Dark,
            0x1e1e2e,
            0xcdd6f4,
            0xa6adc8,
            0x313244,
            0x89b4fa,
        ),
    ] {
        let mut engine = test_engine();
        engine.set_preferences(Preferences {
            color_scheme: scheme,
            ..Preferences::default()
        });
        engine.load_document(pages::ABOUT_MIREL);
        let pixels = engine.frame(800, 600);
        let document = engine.document().clone();
        let styles = engine.styles();
        let first = |tag: &str, class: Option<&str>| {
            let node = document
                .subtree(document.root())
                .find(|&n| {
                    document.tag(n) == Some(tag)
                        && class.is_none_or(|c| {
                            document
                                .attr(n, "class")
                                .is_some_and(|v| v.split(' ').any(|v| v == c))
                        })
                })
                .unwrap_or_else(|| panic!("no {tag}"));
            styles.get(node).expect("styled").clone()
        };
        let html = first("html", None);
        assert_eq!(html.background_color, hex(page), "{scheme:?}");
        // The canvas is painted in it.
        let canvas = Color::rgb8(pixels[0], pixels[1], pixels[2]);
        assert_eq!(canvas, hex(page), "{scheme:?}");
        assert_eq!(first("h1", None).color, hex(heading), "{scheme:?}");
        assert_eq!(first("h2", None).color, hex(heading), "{scheme:?}");
        assert_eq!(first("p", None).color, hex(text), "{scheme:?}");
        let card = first("div", Some("card"));
        assert_eq!(card.background_color, hex(surface), "{scheme:?}");
        assert_eq!(card.border_color[0], hex(link), "{scheme:?}");
        assert_eq!(first("a", None).color, hex(link), "{scheme:?}");
    }
}

#[test]
fn the_builtin_pages_sections_are_numbered_by_counters() {
    use style::selector_matching::PseudoElement::Before;
    let engine = builtin_engine();
    let document = engine.document().clone();
    let numbers: Vec<String> = engine
        .fragments(800.0)
        .iter()
        .filter(|f| {
            f.generated == Some(Before) && matches!(document.tag(f.node), Some("h2" | "h3"))
        })
        .filter_map(|f| match &f.kind {
            layout::FragmentKind::Text(t) => Some(t.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        numbers,
        [
            "1.", "1.1", "1.2", "1.3", "2.", "3.", "3.1", "3.2", "4.", "5."
        ]
    );
}

#[test]
fn the_builtin_page_relays_out_at_its_breakpoints() {
    // M20.5: below 600px the cards stack, from 1000px the tiles are
    // at least 200px wide; a resize across a breakpoint cascades the
    // page again, one between them does not.
    let mut engine = builtin_engine();
    let boxes = |engine: &mut Engine, width: u32, class: &str| -> Vec<(f32, f32)> {
        engine.frame(width, 600);
        let document = engine.document().clone();
        engine
            .fragments(width as f32)
            .into_iter()
            .filter(|f| {
                matches!(f.kind, layout::FragmentKind::Box)
                    && f.generated.is_none()
                    && document
                        .attr(f.node, "class")
                        .is_some_and(|c| c.split(' ').any(|c| c == class))
            })
            .map(|f| (f.x, f.w))
            .collect()
    };
    // A row at 800px: the cards start at more than one place.
    let cards = boxes(&mut engine, 800, "card");
    assert_eq!(cards.len(), 4);
    assert!(cards.iter().any(|c| c.0 != cards[0].0), "{cards:?}");
    let runs = engine.style_runs();
    boxes(&mut engine, 700, "card");
    assert_eq!(engine.style_runs(), runs, "no breakpoint between");
    // A column at 500px: each card the column's width.
    let cards = boxes(&mut engine, 500, "card");
    assert_eq!(engine.style_runs(), runs + 1);
    assert!(
        cards.iter().all(|c| *c == cards[0]) && cards[0].1 > 450.0,
        "{cards:?}"
    );
    // The tiles: at least 150px wide at 800px, 200px at 1100px.
    let narrowest = |tiles: &[(f32, f32)]| tiles.iter().map(|t| t.1).fold(f32::MAX, f32::min);
    let tiles = boxes(&mut engine, 800, "tile");
    assert!((150.0..200.0).contains(&narrowest(&tiles)), "{tiles:?}");
    let tiles = boxes(&mut engine, 1100, "tile");
    assert!(narrowest(&tiles) >= 200.0, "{tiles:?}");
}

// ---- M7 acceptance (roadmap M7.8) --------------------------------------

#[test]
fn narrow_viewport_wraps_text_onto_more_lines_than_a_wide_one() {
    let mut engine = test_engine();
    engine.load_document("<p>one two three four five six seven eight nine ten eleven twelve</p>");
    // f32 isn't `Ord` (NaN), so count distinct baselines by rounding
    // to whole pixels and deduping, rather than putting raw floats
    // in a set.
    let distinct_baselines = |viewport_width: f32| -> usize {
        let mut ys: Vec<i32> = engine
            .fragments(viewport_width)
            .iter()
            .filter_map(|f| match f.kind {
                layout::FragmentKind::Text(_) => Some(f.y.round() as i32),
                layout::FragmentKind::Box
                | layout::FragmentKind::InlineBox
                | layout::FragmentKind::Marker(_)
                | layout::FragmentKind::Replaced(_) => None,
            })
            .collect();
        ys.sort_unstable();
        ys.dedup();
        ys.len()
    };

    let wide_lines = distinct_baselines(5000.0);
    let narrow_lines = distinct_baselines(60.0);
    assert!(
        narrow_lines > wide_lines,
        "a narrow viewport ({narrow_lines} lines) should wrap onto more lines than a wide one ({wide_lines})"
    );
}

#[test]
fn text_align_center_shifts_text_right_of_a_left_aligned_equivalent() {
    let mut engine = test_engine();
    engine.load_document("<p>hi</p>");
    let left_x = engine
        .fragments(800.0)
        .into_iter()
        .find(|f| matches!(f.kind, layout::FragmentKind::Text(_)))
        .map(|f| f.x)
        .expect("a text fragment");

    engine.load_document("<style>p { text-align: center; }</style><p>hi</p>");
    let center_x = engine
        .fragments(800.0)
        .into_iter()
        .find(|f| matches!(f.kind, layout::FragmentKind::Text(_)))
        .map(|f| f.x)
        .expect("a text fragment");

    assert!(
        center_x > left_x,
        "centered text should start further right than left-aligned text"
    );
}

#[test]
fn a_frame_past_the_pixel_cap_is_empty_rather_than_gigabytes() {
    let mut engine = test_engine();
    assert!(engine.frame(100_000, 100_000).is_empty());
    assert_eq!(engine.frame(64, 32).len(), 64 * 32 * 4);
}

#[test]
fn a_hostile_font_size_renders_without_taking_the_process_down() {
    // 1e9px used to overflow the mask arithmetic (debug) or ask for
    // gigabytes (release); 1e39px is infinity in f32.
    let mut engine = test_engine();
    for size in ["1e9px", "1e39px", "50000px", "-16px"] {
        engine.load_document(&format!("<p style=\"font-size:{size};margin:0\">M</p>"));
        assert_eq!(engine.frame(200, 100).len(), 200 * 100 * 4, "{size}");
    }
}

#[test]
fn non_finite_lengths_do_not_put_text_at_the_corner() {
    // `1e39px` margins used to collapse to NaN and every fragment
    // landed at y = NaN, which the rasterizer drew at the top-left.
    let mut engine = test_engine();
    engine.load_document(
        "<div style=\"margin-top:1e39px;margin-bottom:-1e39px\"></div><p style=\"margin:0\">hi</p>",
    );
    for f in engine.fragments(800.0) {
        assert!(f.x.is_finite() && f.y.is_finite(), "{f:?}");
    }
}

// ---- M9 ---------------------------------------------------------------

/// Enough paragraphs to be far taller than a 100px viewport.
const TALL: &str = "<style>p { margin: 0; font-size: 20px; }</style>\
        <p>one</p><p>two</p><p>three</p><p>four</p><p>five</p><p>six</p>\
        <p>seven</p><p>eight</p><p>nine</p><p>ten</p><p>eleven</p><p>twelve</p>";

/// The pixel at `(x, y)` of a `width`-wide RGBA8 buffer.
fn px(buf: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
    let i = (y * width + x) * 4;
    [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
}

#[test]
fn scrolling_is_clamped_to_the_document_and_animates_to_its_target() {
    let mut engine = test_engine();
    engine.load_document(TALL);
    // Before a frame there is no viewport to scroll in.
    engine.scroll_by(100.0);
    assert_eq!(engine.scroll_target(), 0.0);
    engine.frame(200, 100);
    let max = engine.max_scroll();
    assert!(max > 100.0, "twelve 20px lines overflow a 100px viewport");
    engine.scroll_by(1e9);
    assert_eq!(engine.scroll_target(), max);
    assert_eq!(engine.scroll_y(), 0.0, "the shown offset moves per tick");
    let mut ticks = 0;
    while engine.tick() {
        ticks += 1;
        assert!(ticks < 100, "the animation settles");
    }
    assert_eq!(engine.scroll_y(), max);
    assert!(ticks >= 3, "it took more than one frame ({ticks})");
    engine.scroll_by(-1e9);
    assert_eq!(engine.scroll_target(), 0.0);
    engine.scroll_to(f32::INFINITY);
    assert_eq!(engine.scroll_target(), max);
    engine.scroll_to(f32::NAN);
    assert_eq!(engine.scroll_target(), max, "a NaN is ignored");
    engine.scroll_to(f32::NEG_INFINITY);
    assert_eq!(engine.scroll_target(), 0.0);
    engine.set_scroll(50.0);
    assert_eq!((engine.scroll_y(), engine.scroll_target()), (50.0, 50.0));
    assert!(!engine.tick());
    engine.scroll_to_fraction(1.0);
    assert_eq!(engine.scroll_y(), max);
    engine.scroll_to_fraction(0.0);
    assert_eq!(engine.scroll_y(), 0.0);
    // A new document starts at the top.
    engine.set_scroll(50.0);
    engine.load_document(TALL);
    assert_eq!(engine.scroll_y(), 0.0);
}

/// Draws `engine`'s 200 by 100 frame for `ms` milliseconds on the
/// test's clock, and returns the offset it shows.
fn frame_at_ms(engine: &mut Engine, ms: f64) -> f32 {
    let now = Duration::from_secs_f64(ms / 1000.0);
    engine.frame_at(200, 100, FrameTime::at(now));
    engine.scroll_y()
}

#[test]
fn the_scroll_animation_runs_on_time_whatever_the_frame_rate() {
    // Two engines scroll the same way, one drawing sixty frames a
    // second, the other thirty (M13.4): after the same time both
    // show the same offset, a third of the remaining distance gone
    // every sixtieth of a second.
    let (mut fast, mut slow) = (test_engine(), test_engine());
    for engine in [&mut fast, &mut slow] {
        engine.load_document(TALL);
        frame_at_ms(engine, 0.0);
        engine.scroll_by(1e9);
    }
    let max = fast.scroll_target();
    assert!(max > 100.0);
    // Ten idle seconds later, the first frame: one frame's step, a
    // third of the way, not the time since the last frame.
    let start = 10_000.0;
    let third = frame_at_ms(&mut fast, start);
    assert!((third - max / 3.0).abs() < 1e-3, "{third} of {max}");
    frame_at_ms(&mut slow, start);
    // A tenth of a second more: six frames, or three.
    for k in 1..=6 {
        frame_at_ms(&mut fast, start + k as f64 * 1000.0 / 60.0);
    }
    for k in 1..=3 {
        frame_at_ms(&mut slow, start + k as f64 * 1000.0 / 30.0);
    }
    let expected = max - max * (2.0f32 / 3.0).powi(7);
    assert!(
        (fast.scroll_y() - expected).abs() < 0.01,
        "{}",
        fast.scroll_y()
    );
    assert!((slow.scroll_y() - fast.scroll_y()).abs() < 0.01);
    assert!(fast.needs_frame(), "still on its way");
    // A frame drawn late makes up the time in one step: here, all
    // the way.
    frame_at_ms(&mut fast, start + 2100.0);
    assert_eq!(fast.scroll_y(), max);
    assert!(!fast.needs_frame());
}

#[test]
fn a_frame_records_its_stages_and_whether_it_overran() {
    let mut engine = test_engine();
    engine.load_document(TALL);
    let now = Duration::from_secs(1);
    // Due when it begins: overrun.
    engine.frame_at(200, 100, FrameTime { now, deadline: now });
    let stats = engine.frame_stats();
    assert!(stats.overran);
    assert!(stats.layout > Duration::ZERO && stats.raster > Duration::ZERO);
    assert!(stats.total >= stats.style + stats.layout + stats.paint + stats.raster);
    // An hour to spare: on time.
    let deadline = now + Duration::from_secs(3600);
    engine.frame_at(200, 100, FrameTime { now, deadline });
    assert!(!engine.frame_stats().overran);
    // Past the frame cap: nothing drawn, nothing taken.
    engine.frame_at(100_000, 100_000, FrameTime::at(now));
    assert_eq!(engine.frame_stats(), FrameStats::default());
}

#[test]
fn a_burst_of_mutations_between_frames_costs_one_pass() {
    // Changes are applied as they come and their work is left to
    // the next frame (M13.4): ten paragraphs appended one by one,
    // one layout, each paragraph restyled once.
    let mut engine = test_engine();
    engine.load_document("<p>one</p>");
    engine.frame(200, 100);
    let (layouts, restyled) = (engine.layout_runs(), engine.restyled_elements());
    let body = first(&engine, "body");
    for i in 0..10 {
        engine.mutate(|document| {
            let p = document.create_element("p").expect("an element");
            let text = document.create_text(&format!("{i}")).expect("a text node");
            document.append_child(p, text).expect("appended");
            document.append_child(body, p).expect("appended");
        });
    }
    assert_eq!(engine.layout_runs(), layouts, "nothing before the frame");
    assert!(engine.needs_frame());
    engine.frame(200, 100);
    assert_eq!(engine.layout_runs(), layouts + 1);
    assert_eq!(engine.restyled_elements(), restyled + 10);
    assert!(!engine.needs_frame());
}

#[test]
fn an_offset_set_at_once_wants_a_frame_and_the_frame_lent_is_the_frame() {
    let mut engine = test_engine();
    engine.load_document(
        "<div id=s style=\"height: 20px; overflow: auto\"><p>a</p><p>b</p><p>c</p></div>\
             <p>one</p><p>two</p><p>three</p><p>four</p><p>five</p><p>six</p>",
    );
    let owned = engine.frame(200, 100);
    assert!(!engine.needs_frame());
    let lent = engine.frame_at(200, 100, FrameTime::at(Duration::ZERO));
    assert_eq!(lent, owned.as_slice());
    engine.set_scroll(30.0);
    assert!(engine.needs_frame(), "the offset shown changed");
    engine.frame(200, 100);
    assert!(!engine.needs_frame());
    engine.set_scroll(30.0);
    assert!(!engine.needs_frame(), "the same offset changes nothing");
    let s = node_by_id(&engine, "s");
    engine.set_element_scroll(s, 5.0);
    assert!(engine.needs_frame(), "a container's offset changed");
    engine.frame(200, 100);
    assert!(!engine.needs_frame());
}

#[test]
fn a_scroll_reruns_paint_and_raster_but_not_layout() {
    let mut engine = test_engine();
    engine.load_document(TALL);
    assert_eq!(engine.layout_runs(), 0);
    engine.frame(200, 100);
    assert_eq!(engine.layout_runs(), 1);
    engine.scroll_by(40.0);
    while engine.tick() {}
    engine.frame(200, 100);
    engine.frame(200, 100);
    engine.hit_test(10.0, 10.0);
    assert_eq!(
        engine.layout_runs(),
        1,
        "scrolling and hit testing reuse the layout"
    );
    engine.frame(200, 150);
    assert_eq!(
        engine.layout_runs(),
        1,
        "a taller viewport changes nothing about layout"
    );
    engine.frame(300, 150);
    assert_eq!(engine.layout_runs(), 2, "a wider viewport does");
    engine.load_document("<p>another</p>");
    engine.frame(300, 150);
    assert_eq!(engine.layout_runs(), 3, "a new document does");
}

#[test]
fn a_scrolled_frame_shows_the_content_further_down() {
    // A 100px red box at the top of the document, text, then a tall
    // spacer so there is room to scroll. Column 70 is right of the
    // text and left of the scrollbar.
    let mut engine = test_engine();
    engine.load_document(
        "<div style=\"height: 100px; background-color: #ff0000; margin: 0\"></div>\
             <p style=\"margin:0\">below</p>\
             <div style=\"height: 1000px; margin: 0\"></div>",
    );
    let top = engine.frame(100, 100);
    assert_eq!(px(&top, 100, 70, 50), [0xff, 0, 0, 0xff]);
    engine.set_scroll(60.0);
    assert_eq!(engine.scroll_y(), 60.0);
    let scrolled = engine.frame(100, 100);
    assert_eq!(
        px(&scrolled, 100, 70, 30),
        [0xff, 0, 0, 0xff],
        "the box moved up by 60"
    );
    assert_ne!(
        px(&scrolled, 100, 70, 50),
        [0xff, 0, 0, 0xff],
        "its bottom edge is now at 40"
    );
    assert_eq!(
        px(&scrolled, 100, 70, 0),
        [0xff, 0, 0, 0xff],
        "the top row is still inside it"
    );
}

#[test]
fn a_hidden_box_is_not_hit_but_what_is_visible_in_it_is() {
    // D56.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 }</style>\
             <div class=outer style=\"width: 200px; height: 100px; visibility: hidden\">\
               <div class=inner style=\"width: 50px; height: 50px; visibility: visible\"></div>\
             </div>",
    );
    engine.frame(400, 300);
    let document = engine.document().clone();
    let class =
        |node: Option<NodeId>| node.and_then(|n| document.attr(n, "class").map(str::to_string));
    assert_eq!(
        class(engine.hit_test(10.0, 10.0)),
        Some("inner".to_string())
    );
    assert_ne!(
        class(engine.hit_test(150.0, 80.0)),
        Some("outer".to_string())
    );
}

#[test]
fn hit_test_finds_the_innermost_box_or_text_under_the_point() {
    let mut engine = test_engine();
    // outer: 0..200 x 0..100; inner: at (20, 10), 100 x 50 with text.
    // The body's UA margin is zeroed so the numbers stay these.
    engine.load_document(
            "<style>body { margin: 0 }</style>\
             <div class=outer style=\"width: 200px; height: 100px; margin: 0; padding: 10px 0 0 20px\">\
               <div class=inner style=\"width: 100px; height: 50px; margin: 0\">hi</div>\
             </div>",
        );
    engine.frame(400, 300);
    let document = engine.document().clone();
    let tag = |node: Option<NodeId>| node.and_then(|n| document.tag(n).map(str::to_string));
    let class =
        |node: Option<NodeId>| node.and_then(|n| document.attr(n, "class").map(str::to_string));
    // On the inner box's text line.
    assert_eq!(
        class(engine.hit_test(25.0, 15.0)),
        Some("inner".to_string())
    );
    // On the inner box past the text, still the inner box.
    assert_eq!(
        class(engine.hit_test(110.0, 55.0)),
        Some("inner".to_string())
    );
    // In the outer box's padding.
    assert_eq!(class(engine.hit_test(5.0, 5.0)), Some("outer".to_string()));
    // Right of both boxes: the implied body, as wide as the viewport.
    assert_eq!(tag(engine.hit_test(300.0, 50.0)).as_deref(), Some("body"));
    // Below everything, and off the viewport: nothing.
    assert_eq!(engine.hit_test(50.0, 250.0), None);
    assert_eq!(engine.hit_test(-1.0, 5.0), None);
    assert_eq!(engine.hit_test(f32::NAN, 5.0), None);
}

#[test]
fn a_rounded_box_is_hit_inside_its_curves_and_a_fieldset_over_its_legends_area() {
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 } div { width: 100px; height: 100px }</style>\
             <div id=r style='border-radius: 50px'></div>\
             <fieldset id=f style='margin: 0; width: 200px'>\
             <legend id=l style='width: 40px; height: 40px'></legend></fieldset>",
    );
    engine.frame(400, 300);
    let document = engine.document().clone();
    let id = |node: Option<NodeId>| node.and_then(|n| document.attr(n, "id").map(str::to_string));
    assert_eq!(id(engine.hit_test(50.0, 50.0)).as_deref(), Some("r"));
    assert_eq!(id(engine.hit_test(5.0, 5.0)), None, "outside the circle");
    // The fieldset is hit over its whole border box, above its
    // border's top beside the legend too, as in the reference.
    assert_eq!(id(engine.hit_test(150.0, 102.0)).as_deref(), Some("f"));
    assert_eq!(id(engine.hit_test(20.0, 110.0)).as_deref(), Some("l"));
}

#[test]
fn overlapping_flex_items_are_hit_in_the_order_they_paint() {
    // css-flexbox-1 §4.3 (M17): items paint as units in order-modified
    // document order, and hit testing reads the same steps. #b overlaps
    // #a by 30px and paints over it; given a `z-index`, #a makes a
    // stacking context though it is not positioned, and is on top.
    for (extra, expected) in [("", "b"), ("#a { z-index: 1 }", "a")] {
        let mut engine = test_engine();
        engine.load_document(&format!(
            "<style>body {{ margin: 0 }} .f {{ display: flex }}
                        .f > div {{ width: 60px; height: 50px; flex: none }}
                        #b {{ margin-left: -30px }} {extra}</style>\
                 <div class=f><div id=a></div><div id=b></div></div>"
        ));
        engine.frame(200, 100);
        let document = engine.document().clone();
        let id =
            |node: Option<NodeId>| node.and_then(|n| document.attr(n, "id").map(str::to_string));
        assert_eq!(
            id(engine.hit_test(45.0, 25.0)).as_deref(),
            Some(expected),
            "{extra}"
        );
        assert_eq!(
            id(engine.hit_test(10.0, 25.0)).as_deref(),
            Some("a"),
            "{extra}"
        );
    }
}

#[test]
fn grid_items_in_the_same_cell_are_hit_in_the_order_they_paint() {
    // css-grid-2 §6.5 (M18): items in the same cell overlap in
    // order-modified document order, and hit testing reads the same
    // steps. #b, after #a, is on top; `order` puts #a after it, and a
    // `z-index` makes #a a stacking context though it is not
    // positioned, on top of #b.
    for (extra, expected) in [
        ("", "b"),
        ("#a { order: 1 }", "a"),
        ("#a { z-index: 1 }", "a"),
    ] {
        let mut engine = test_engine();
        engine.load_document(&format!(
            "<style>body {{ margin: 0 }} .g {{ display: grid; grid-template-columns: 60px 60px }}
                        .g > div {{ grid-area: 1 / 1; height: 50px }} {extra}</style>\
                 <div class=g><div id=a></div><div id=b></div></div>"
        ));
        engine.frame(200, 100);
        let document = engine.document().clone();
        let id =
            |node: Option<NodeId>| node.and_then(|n| document.attr(n, "id").map(str::to_string));
        assert_eq!(
            id(engine.hit_test(30.0, 25.0)).as_deref(),
            Some(expected),
            "{extra}"
        );
    }
}

#[test]
fn inline_blocks_are_hit_and_painted_through_the_real_pipeline() {
    // Two 50px inline-blocks on one line of a font-less row (M10.4):
    // the pointer over the second one answers with it, over its
    // text with it too, and the row is as tall as they are.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0; font-size: 0 }
                    .ib { display: inline-block; width: 50px; height: 50px;
                          background-color: #ff0000; font-size: 16px }</style>\
             <div class=row><span class=ib id=a>a</span><span class=ib id=b>b</span></div>",
    );
    engine.frame(200, 100);
    let document = engine.document().clone();
    let id = |node: Option<NodeId>| node.and_then(|n| document.attr(n, "id").map(str::to_string));
    assert_eq!(id(engine.hit_test(25.0, 25.0)), Some("a".to_string()));
    assert_eq!(id(engine.hit_test(75.0, 45.0)), Some("b".to_string()));
    assert_eq!(
        id(engine.hit_test(52.0, 8.0)),
        Some("b".to_string()),
        "its text"
    );
    assert_eq!(id(engine.hit_test(150.0, 25.0)), None, "the row");
    let row = boxes_of(&engine, "div");
    assert_eq!((row[0].w, row[0].h), (800.0, 50.0));
    let pixels = engine.frame(200, 100);
    let px = |x: usize, y: usize| &pixels[(y * 200 + x) * 4..(y * 200 + x) * 4 + 3];
    assert_eq!(px(10, 40), [0xff, 0x00, 0x00], "the first box's background");
    assert_eq!(px(90, 40), [0xff, 0x00, 0x00], "the second's");
    assert_eq!(px(150, 40), [0xff, 0xff, 0xff], "the canvas beside them");
}

/// The element with `id`.
fn node_by_id(engine: &Engine, id: &str) -> NodeId {
    let document = engine.document();
    document
        .subtree(document.root())
        .find(|&node| document.attr(node, "id") == Some(id))
        .unwrap_or_else(|| panic!("an element with id {id}"))
}

/// The colour of the element `id`, as a word: red, green or black.
fn shade(engine: &mut Engine, id: &str) -> &'static str {
    match crate::testing::color(engine, id) {
        (r, _, _) if r > 0.5 => "red",
        (_, g, _) if g > 0.2 => "green",
        _ => "black",
    }
}

#[test]
fn the_viewport_snaps_and_its_snap_target_answers_snapped() {
    // Scroll Snap 1 and `scroll-state(snapped)` (D72): areas at 0,
    // 200 and 400. A scroll at once goes to the nearest, a relative
    // one to the next in its direction, and a layout that moves the
    // area snapped to takes the viewport with it.
    let mut engine = test_engine();
    engine.set_preferences(REDUCED);
    engine.load_document(
        "<style>:root { scroll-snap-type: y mandatory } body { margin: 0 }
                    .a { height: 100px; margin-bottom: 100px; scroll-snap-align: start;
                         container-type: scroll-state }
                    p { margin: 0 }
                    @container scroll-state(snapped: y) { p { color: #f00 } }
                    #fill { height: 2000px }</style>\
             <div class=a id=first><p id=one>1</p></div><div class=a><p id=two>2</p></div>\
             <div class=a><p id=three>3</p></div><div id=fill></div>",
    );
    engine.frame(200, 100);
    assert_eq!(engine.scroll_y(), 0.0);
    assert_eq!(
        (shade(&mut engine, "one"), shade(&mut engine, "two")),
        ("red", "black")
    );
    engine.set_scroll(290.0);
    engine.frame(200, 100);
    assert_eq!(engine.scroll_y(), 200.0);
    assert_eq!(
        (shade(&mut engine, "one"), shade(&mut engine, "two")),
        ("black", "red")
    );
    engine.scroll_by(30.0);
    engine.frame(200, 100);
    assert_eq!(engine.scroll_y(), 400.0);
    assert_eq!(shade(&mut engine, "three"), "red");
    let first = node_by_id(&engine, "first");
    engine
        .mutate(|document| document.set_attribute(first, "style", "height: 50px"))
        .expect("the attribute is set");
    engine.frame(200, 100);
    assert_eq!(engine.scroll_y(), 350.0);
    assert_eq!(shade(&mut engine, "three"), "red");
}

#[test]
fn a_proximity_snap_takes_only_a_near_area() {
    let mut engine = test_engine();
    engine.set_preferences(REDUCED);
    engine.load_document(
        "<style>body { margin: 0 } #s { overflow: auto; height: 100px;
                       scroll-snap-type: y proximity }
                    .a { height: 50px; margin-bottom: 250px; scroll-snap-align: start }
                    #fill { height: 1000px }</style>\
             <div id=s><div class=a></div><div class=a></div><div id=fill></div></div>",
    );
    engine.frame(200, 100);
    let s = node_by_id(&engine, "s");
    // 20px from the area at 300: snapped there; 150 from both: not.
    engine.set_element_scroll(s, 280.0);
    engine.frame(200, 100);
    assert_eq!(engine.element_scroll(s), 300.0);
    engine.set_element_scroll(s, 150.0);
    engine.frame(200, 100);
    assert_eq!(engine.element_scroll(s), 150.0);
}

#[test]
fn scroll_state_queries_follow_the_scrolls_stuck_boxes_and_rtl_origins() {
    // `scrolled` (the last relative scroll's direction, each axis
    // its own, an absolute scroll leaving it), `stuck` (a sticky box
    // held off its scrollport's bottom) and `scrollable` from a right
    // to left scroll container's origin at its right edge (D72).
    let mut engine = test_engine();
    engine.set_preferences(REDUCED);
    engine.load_document(
            "<style>body { margin: 0 } p { margin: 0 }
                    .s { overflow: auto; width: 100px; height: 100px; container-type: scroll-state }
                    .wide { width: 300px; height: 300px }
                    @container scroll-state(scrolled: bottom) { #down { color: #f00 } }
                    @container scroll-state(scrolled: left) { #down { color: #0f0 } }
                    #sticky { position: sticky; bottom: 0; container-type: scroll-state }
                    @container scroll-state(stuck: bottom) { #held { color: #f00 } }
                    #rtl { direction: rtl }
                    @container scroll-state(scrollable: left) { #r { color: #f00 } }
                    @container scroll-state(scrollable: right) { #r { color: #0f0 } }</style>\
             <div class=s id=one><div class=wide><p id=down>d</p></div></div>\
             <div class=s><div style='height: 300px'></div><div id=sticky><p id=held>h</p></div></div>\
             <div class=s id=rtl><div class=wide><p id=r>r</p></div></div>",
        );
    engine.frame(200, 400);
    let one = node_by_id(&engine, "one");
    assert_eq!(shade(&mut engine, "down"), "black");
    engine.scroll_element_by(one, 40.0);
    engine.frame(200, 400);
    assert_eq!(shade(&mut engine, "down"), "red");
    // An absolute scroll back leaves it; a relative one left adds
    // the other axis's.
    engine.set_element_scroll(one, 0.0);
    engine.frame(200, 400);
    assert_eq!(shade(&mut engine, "down"), "red");
    engine.scroll_element_to_x(one, 50.0, true);
    engine.scroll_element_across_by(one, -10.0);
    engine.frame(200, 400);
    assert_eq!(shade(&mut engine, "down"), "green");
    // Stuck at the bottom until scrolled to where it sits.
    assert_eq!(shade(&mut engine, "held"), "red");
    let sticky = engine
        .document()
        .parent(node_by_id(&engine, "sticky"))
        .expect("its box");
    engine.set_element_scroll(sticky, 300.0);
    engine.frame(200, 400);
    assert_eq!(shade(&mut engine, "held"), "black");
    // Right to left: at its origin, it scrolls to the left alone, and
    // its offsets across run from -200 to 0.
    let rtl = node_by_id(&engine, "rtl");
    assert_eq!(shade(&mut engine, "r"), "red");
    engine.scroll_element_to_x(rtl, -500.0, true);
    assert_eq!(engine.element_scroll_x(rtl), -200.0);
    engine.frame(200, 400);
    assert_eq!(shade(&mut engine, "r"), "green");
    engine.scroll_element_to_x(rtl, 50.0, true);
    assert_eq!(engine.element_scroll_x(rtl), 0.0);
}

#[test]
fn the_wheel_scrolls_the_container_under_the_pointer_then_its_ancestors_then_the_viewport() {
    // An outer 50px scroll container holding an inner one and a
    // 200px block, then another 200px block below: the inner
    // scrolls 150, the outer 200, the viewport 150.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 } .s { overflow: auto; height: 50px; margin: 0 }
                    .tall { height: 200px; margin: 0 }</style>\
             <div class=s id=outer><div class=s id=inner><div class=tall></div></div>\
               <div class=tall></div></div>\
             <div class=tall></div>",
    );
    engine.frame(200, 100);
    let (outer, inner) = (node_by_id(&engine, "outer"), node_by_id(&engine, "inner"));
    assert_eq!(engine.element_max_scroll(inner), 150.0);
    assert_eq!(engine.element_max_scroll(outer), 200.0);
    assert_eq!(engine.max_scroll(), 150.0);
    // Over the inner box: it takes the turn.
    engine.wheel(10.0, 5.0, 40.0);
    assert_eq!(engine.element_scroll_target(inner), 40.0);
    assert_eq!(engine.element_scroll_target(outer), 0.0);
    assert_eq!(engine.scroll_target(), 0.0);
    // Three more reach its end, the last clamped (160 to 150).
    for _ in 0..3 {
        engine.wheel(10.0, 5.0, 40.0);
    }
    assert_eq!(engine.element_scroll_target(inner), 150.0);
    // The next goes to the outer, the inner being at its end.
    engine.wheel(10.0, 5.0, 40.0);
    assert_eq!(engine.element_scroll_target(outer), 40.0);
    assert_eq!(engine.element_scroll_target(inner), 150.0);
    // With both at their ends, the viewport takes it.
    engine.scroll_element_to(outer, 1e9);
    assert_eq!(engine.element_scroll_target(outer), 200.0);
    engine.wheel(10.0, 5.0, 40.0);
    assert_eq!(engine.scroll_target(), 40.0);
    // Back up: the inner can still move that way.
    engine.wheel(10.0, 5.0, -40.0);
    assert_eq!(engine.element_scroll_target(inner), 110.0);
    assert_eq!(engine.scroll_target(), 40.0);
    // Over no scroll container: the viewport.
    engine.wheel(10.0, 90.0, 40.0);
    assert_eq!(engine.scroll_target(), 80.0);
    // A turn of nothing, or of nonsense, does nothing.
    engine.wheel(10.0, 5.0, 0.0);
    engine.wheel(10.0, 5.0, f32::NAN);
    assert_eq!(engine.element_scroll_target(inner), 110.0);
    assert_eq!(engine.scroll_target(), 80.0);
}

#[test]
fn a_scrolled_container_shows_and_hits_its_content_further_down() {
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 }
                    .s { overflow: auto; height: 50px; width: 100px; margin: 0 }
                    .r { height: 30px; margin: 0; background-color: #ff0000 }
                    .b { height: 100px; margin: 0; background-color: #0000ff }</style>\
             <div class=s id=s><p class=r id=r></p><p class=b id=b></p></div>",
    );
    let id = |engine: &Engine, node: Option<NodeId>| {
        node.and_then(|n| engine.document().attr(n, "id").map(str::to_string))
    };
    let red = [0xff, 0x00, 0x00, 0xff];
    let blue = [0x00, 0x00, 0xff, 0xff];
    let top = engine.frame(200, 100);
    let s = node_by_id(&engine, "s");
    assert_eq!(px(&top, 200, 10, 10), red);
    let hit = engine.hit_test(10.0, 10.0);
    assert_eq!(id(&engine, hit), Some("r".to_string()));
    assert_eq!(engine.element_max_scroll(s), 80.0);

    engine.set_element_scroll(s, 30.0);
    assert_eq!(engine.element_scroll(s), 30.0);
    let scrolled = engine.frame(200, 100);
    assert_eq!(
        px(&scrolled, 200, 10, 10),
        blue,
        "the blue box moved up to the top"
    );
    let hit = engine.hit_test(10.0, 10.0);
    assert_eq!(id(&engine, hit), Some("b".to_string()));
    assert_eq!(
        px(&scrolled, 200, 10, 60),
        [0xff, 0xff, 0xff, 0xff],
        "below the box the content is clipped: the canvas"
    );
    // The overlay scrollbar at the padding box's right edge: the
    // track column, and the thumb 24px tall from 9.75 down.
    assert_eq!(px(&scrolled, 200, 95, 2), [0x31, 0x32, 0x44, 0xff]);
    assert_eq!(px(&scrolled, 200, 95, 20), [0x6c, 0x70, 0x86, 0xff]);
    assert_eq!(px(&scrolled, 200, 95, 45), [0x31, 0x32, 0x44, 0xff]);

    // Animated like the viewport: the shown offset approaches the
    // target over ticks, and a tick reports it.
    engine.scroll_element_to(s, 80.0);
    assert_eq!(engine.element_scroll(s), 30.0);
    let mut ticks = 0;
    while engine.tick() {
        ticks += 1;
        assert!(ticks < 100);
    }
    assert!(ticks >= 3);
    assert_eq!(engine.element_scroll(s), 80.0);
    // Past the end: clamped; a NaN: ignored; an element that is no
    // container: nowhere.
    engine.scroll_element_by(s, 1e9);
    assert_eq!(engine.element_scroll_target(s), 80.0);
    engine.scroll_element_to(s, f32::NAN);
    assert_eq!(engine.element_scroll_target(s), 80.0);
    let r = node_by_id(&engine, "r");
    engine.scroll_element_to(r, 10.0);
    assert_eq!(
        (
            engine.element_max_scroll(r),
            engine.element_scroll_target(r)
        ),
        (0.0, 0.0)
    );
    // A new document starts every container at the top.
    engine.load_document("<p>x</p>");
    assert_eq!(engine.element_scroll(s), 0.0);
}

#[test]
fn an_offset_is_clamped_when_the_content_gets_shorter_and_hidden_scrolls_by_program_only() {
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 } .s { overflow: hidden; height: 20px; margin: 0 }
                    .c { height: 100vw; margin: 0 }</style>\
             <div class=s id=s><div class=c></div></div>\
             <div style=\"height: 500px; margin: 0\"></div>",
    );
    engine.frame(100, 100);
    let s = node_by_id(&engine, "s");
    assert_eq!(engine.element_max_scroll(s), 80.0);
    // `hidden` ignores the wheel: the viewport scrolls instead.
    engine.wheel(5.0, 5.0, 40.0);
    assert_eq!(engine.element_scroll_target(s), 0.0);
    assert_eq!(engine.scroll_target(), 40.0);
    // But scrolls by program.
    engine.set_element_scroll(s, 80.0);
    assert_eq!(engine.element_scroll(s), 80.0);
    // At a narrower viewport the content is 10px tall: nothing to
    // scroll, and the offset is clamped at the next frame.
    engine.frame(10, 100);
    assert_eq!(engine.element_max_scroll(s), 0.0);
    assert_eq!(
        (engine.element_scroll(s), engine.element_scroll_target(s)),
        (0.0, 0.0)
    );
}

#[test]
fn a_box_that_stops_scrolling_keeps_its_offset() {
    // The reference browser keeps a scroll container's offset while
    // its `overflow` is `visible`, and it scrolls from there again.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 } #s { overflow: auto; height: 20px }\
                    #s.v { overflow: visible } .c { height: 100px }</style>\
             <div id=s><div class=c></div></div>",
    );
    engine.frame(100, 100);
    let s = node_by_id(&engine, "s");
    engine.set_element_scroll(s, 30.0);
    engine.frame(100, 100);
    engine.mutate(|d| d.set_attribute(s, "class", "v").unwrap());
    engine.frame(100, 100);
    assert_eq!(engine.element_max_scroll(s), 0.0);
    assert_eq!(engine.element_scroll(s), 30.0);
    engine.mutate(|d| d.set_attribute(s, "class", "").unwrap());
    engine.frame(100, 100);
    assert_eq!(engine.element_scroll(s), 30.0);
}

#[test]
fn form_controls_lay_out_as_sized_boxes_through_the_ua_sheet() {
    // M26.7: no author CSS at all. A row of controls on one line,
    // each the reference browser's size at its default font, showing
    // its value, label or chosen option.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 }</style>\
             <form><input id=i value=hi><input id=i10 size=10><input type=hidden id=h>\
             <input type=checkbox id=c><button id=b>Go</button>\
             <select id=s><option>a</option><option selected>bee</option></select>\
             <textarea id=t>one\ntwo</textarea></form>",
    );
    engine.frame(800, 100);
    let frags = engine.fragments(800.0);
    let fragment = |id: &str| {
        let node = node_by_id(&engine, id);
        frags
            .iter()
            .find(|f| matches!(f.kind, layout::FragmentKind::Box) && f.node == node)
            .cloned()
    };
    let text = |t: &str| {
        frags
            .iter()
            .find(|f| matches!(&f.kind, layout::FragmentKind::Text(x) if x == t))
            .cloned()
    };
    let near = |a: f32, b: f32| (a - b).abs() < 0.02;
    let fonts = &engine.layout_fonts;
    let size = 13.3333;
    // A text field: 169px by 15 inside 2px and 1px of padding and a
    // 2px border; 99px wide at size 10. Its value is in it.
    let input = fragment("i").expect("the input's box");
    assert!(near(input.w, 177.0), "{}", input.w);
    assert!(near(input.h, 21.0), "{}", input.h);
    assert!(near(fragment("i10").expect("the small one").w, 107.0));
    let value = text("hi").expect("the value is shown");
    assert!(value.x >= input.x + 4.0 && value.x + value.w < input.x + input.w);
    assert!(fragment("h").is_none(), "a hidden input makes no box");
    let checkbox = fragment("c").expect("the checkbox's box");
    assert_eq!((checkbox.w, checkbox.h), (13.0, 13.0));
    // Its size is its mark's by nature, not a given one: a flex item
    // stretches (M26.11).
    let mut flex = test_engine();
    flex.load_document(
        "<div style='display: flex; width: 50px; height: 50px'>\
             <input type=checkbox style='margin: 0; width: 100%'></div>",
    );
    let stretched = flex
        .fragments(800.0)
        .into_iter()
        .find(|f| {
            matches!(f.kind, layout::FragmentKind::Box)
                && flex.document().tag(f.node) == Some("input")
        })
        .expect("the checkbox's box");
    assert_eq!((stretched.w, stretched.h), (50.0, 50.0));
    // It has no ratio, and a grid's `normal` stretches it, as the
    // reference browser's probe measured: a width alone keeps its
    // height; a radio button's height alone, its width.
    let mut sized = test_engine();
    sized.load_document(
        "<style>body { margin: 0 } input { margin: 0 }</style>\
             <input type=checkbox style='width: 30px'><input type=radio style='height: 30px'>\
             <div style='display: grid; width: 50px; height: 50px; grid-template: 50px / 50px'>\
             <input type=checkbox></div>",
    );
    let marks: Vec<(f32, f32)> = sized
        .fragments(800.0)
        .into_iter()
        .filter(|f| {
            matches!(f.kind, layout::FragmentKind::Box)
                && sized.document().tag(f.node) == Some("input")
        })
        .map(|f| (f.w, f.h))
        .collect();
    assert_eq!(marks, [(30.0, 13.0), (13.0, 30.0), (50.0, 50.0)]);
    assert!(frags.iter().any(|f| f.node == checkbox.node
        && matches!(
            f.kind,
            layout::FragmentKind::Replaced(layout::Replaced::Mark(layout::Mark::Checkbox {
                checked: false,
                ..
            }))
        )));
    // The button fits its label: 6px of padding and a 2px border
    // each side of the word, one line tall.
    let button = fragment("b").expect("the button's box");
    assert!(
        near(button.w, fonts.measure("Go", size) + 16.0),
        "{}",
        button.w
    );
    assert!(near(
        button.h,
        fonts.primary().metrics(size).line_height() + 6.0
    ));
    let label = text("Go").expect("the label is laid out");
    assert!(label.x > button.x && label.x + label.w < button.x + button.w);
    // The select is 19px tall and shows its chosen option alone, with
    // its arrow at the end.
    let select = fragment("s").expect("the select's box");
    assert!(near(select.h, 19.0), "{}", select.h);
    assert!(text("bee").is_some() && text("a").is_none());
    let arrow = frags
        .iter()
        .find(|f| {
            matches!(
                f.kind,
                layout::FragmentKind::Replaced(layout::Replaced::Mark(layout::Mark::Arrow))
            )
        })
        .expect("the arrow");
    assert!(arrow.x > text("bee").unwrap().x && arrow.x + arrow.w <= select.x + select.w);
    // The textarea is two lines tall and keeps its line break.
    let textarea = fragment("t").expect("the textarea's box");
    assert!(near(textarea.h, 36.0), "{}", textarea.h);
    // Its 20 columns of its own font's average character, a scroll
    // bar's room and its edges (gap batch H).
    assert!(near(textarea.w, 181.0), "{}", textarea.w);
    assert!(text("two").unwrap().y > text("one").unwrap().y);
    // The checkbox's bottom margin keeps it above the baseline the
    // field's text sits on.
    assert!(checkbox.y + checkbox.h < input.y + input.h);
}

#[test]
fn form_controls_have_sizes_of_their_own_and_stretch_as_items() {
    // M26.11: a text field's, a textarea's and a select's sizes are
    // their own, by their attributes and font, their CSS sizes
    // `auto`, as in the reference browser: a grid's `normal` and a
    // flex container's `stretch` stretch them, a column flex
    // container takes their own heights, and a float shrinks to them.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 } input, textarea, select { margin: 0 }</style>\
             <div style='display: grid; grid-template-columns: 300px'><input id=g></div>\
             <div style='display: flex; height: 40px'>\
             <input id=f><textarea id=ta cols=10 rows=3></textarea></div>\
             <div style='display: flex; flex-direction: column; width: 200px'>\
             <input id=c><select id=s><option>x</select></div>\
             <select id=l size=3><option>a<option>b<option>c</select>\
             <textarea id=rows cols=10 rows=3></textarea>\
             <input id=n type=number size=5><select id=m multiple><option>a</select>\
             <div style='float: left'><input id=fl size=5></div>",
    );
    engine.frame(800, 400);
    let frags = engine.fragments(800.0);
    let size = |id: &str| {
        let node = node_by_id(&engine, id);
        frags
            .iter()
            .find(|f| matches!(f.kind, layout::FragmentKind::Box) && f.node == node)
            .map(|f| (f.w, f.h))
            .expect("a box")
    };
    let near =
        |(w, h): (f32, f32), (ew, eh): (f32, f32)| (w - ew).abs() < 0.02 && (h - eh).abs() < 0.02;
    for (id, expected) in [
        ("g", (300.0, 21.0)),
        ("f", (177.0, 40.0)),
        ("ta", (101.0, 40.0)),
        ("c", (200.0, 21.0)),
        ("s", (200.0, 19.0)),
        ("l", (size("l").0, 53.0)),
        ("rows", (101.0, 51.0)),
        // `size` is a text field's alone; `multiple` shows four rows.
        ("n", (177.0, 21.0)),
        ("m", (size("m").0, 70.0)),
    ] {
        assert!(near(size(id), expected), "{id}: {:?}", size(id));
    }
    let float = engine
        .document()
        .subtree(engine.document().root())
        .find(|&n| engine.document().attr(n, "style") == Some("float: left"))
        .expect("the float");
    let float = frags
        .iter()
        .find(|f| matches!(f.kind, layout::FragmentKind::Box) && f.node == float)
        .expect("its box");
    assert!(
        (float.w - 72.0).abs() < 0.02,
        "a float around a field of 5: {}",
        float.w
    );
    // A change of `rows` lays the textarea out again: the layout
    // kept, not one made afresh.
    let rows = node_by_id(&engine, "rows");
    engine
        .mutate(|document| document.set_attribute(rows, "rows", "1"))
        .expect("an element");
    engine.frame(800, 400);
    let height = engine
        .layout(800.0)
        .iter()
        .find(|f| matches!(f.kind, layout::FragmentKind::Box) && f.node == rows)
        .map(|f| f.h)
        .expect("its box");
    assert!((height - 21.0).abs() < 0.02, "{height}");
}

#[test]
fn hit_test_follows_the_scroll_offset_and_respects_clipping() {
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 }</style>\
             <div class=spacer style=\"height: 100px; margin: 0\"></div>\
             <div class=clip style=\"height: 10px; overflow: hidden; margin: 0\">\
               <p style=\"margin: 0; font-size: 40px; width: 50px\">tall</p>\
             </div>\
             <div class=tail style=\"height: 1000px; margin: 0\"></div>",
    );
    engine.frame(200, 100);
    let document = engine.document().clone();
    let name = |node: Option<NodeId>| {
        node.map(|n| {
            document
                .attr(n, "class")
                .or(document.tag(n))
                .unwrap_or_default()
                .to_string()
        })
    };
    // The clipping box is at document y 100..110, off the unscrolled
    // viewport; after scrolling by 100 it is at viewport y 0..10,
    // and the visible top of its text is what is under the pointer.
    assert_eq!(name(engine.hit_test(5.0, 5.0)), Some("spacer".to_string()));
    engine.set_scroll(100.0);
    assert_eq!(engine.scroll_y(), 100.0);
    assert_eq!(name(engine.hit_test(5.0, 5.0)), Some("p".to_string()));
    // Right of the 50px-wide p, still inside the clipping box.
    assert_eq!(name(engine.hit_test(150.0, 5.0)), Some("clip".to_string()));
    // The 40px text line extends past the 10px box, but is clipped
    // there: viewport y 20 (document 120) is the tail, not the text.
    assert_eq!(name(engine.hit_test(5.0, 20.0)), Some("tail".to_string()));
}

#[test]
fn floats_are_laid_out_painted_and_hit_through_the_real_pipeline() {
    // A red 50px left float, then a paragraph: the paragraph's text
    // starts beside the float, the float's pixels are red, and the
    // pointer over it answers with the float — over the part the
    // paragraph's box also covers too, floats being painted over
    // in-flow boxes (CSS2 Appendix E); the page is as tall as the
    // float, more than its one line (M11).
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 }
                    .f { float: left; width: 50px; height: 50px; background-color: #ff0000 }
                    p { margin: 0 }</style>\
             <div class=f id=f></div><p id=p>beside</p>",
    );
    let pixels = engine.frame(200, 100);
    assert_eq!(px(&pixels, 200, 10, 10), [0xff, 0x00, 0x00, 0xff]);
    assert_eq!(px(&pixels, 200, 10, 45), [0xff, 0x00, 0x00, 0xff]);
    assert_eq!(px(&pixels, 200, 150, 45), [0xff, 0xff, 0xff, 0xff]);
    let f = node_by_id(&engine, "f");
    let p = node_by_id(&engine, "p");
    assert_eq!(engine.hit_test(10.0, 40.0), Some(f));
    assert_eq!(
        engine.hit_test(10.0, 5.0),
        Some(f),
        "under the paragraph's line"
    );
    assert_eq!(engine.hit_test(60.0, 5.0), Some(p));
    let text = engine
        .fragments(200.0)
        .into_iter()
        .find(|fr| matches!(&fr.kind, layout::FragmentKind::Text(t) if t == "beside"))
        .expect("the text is laid out");
    assert_eq!(text.x, 50.0);
    assert_eq!(engine.layout(200.0).height, 50.0);
}

#[test]
fn a_relatively_positioned_box_is_painted_and_hit_where_it_moved_to() {
    // A 50px red box moved 100px right and 10px down: its pixels
    // and the pointer find it there, and where it was is the body.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 }
                    .r { position: relative; left: 100px; top: 10px; width: 50px; height: 50px;
                         background-color: #ff0000 }</style>\
             <div class=r id=r></div>",
    );
    let pixels = engine.frame(200, 100);
    assert_eq!(px(&pixels, 200, 110, 20), [0xff, 0x00, 0x00, 0xff]);
    assert_eq!(px(&pixels, 200, 10, 20), [0xff, 0xff, 0xff, 0xff]);
    let r = node_by_id(&engine, "r");
    assert_eq!(engine.hit_test(110.0, 20.0), Some(r));
    assert_ne!(engine.hit_test(10.0, 20.0), Some(r));
    // The page reaches the box where it moved to (css-overflow-3
    // §2.2, as the reference browser has it: a relatively positioned
    // box counts at its offset position), not only where it is in
    // flow.
    assert_eq!(engine.layout(200.0).height, 60.0);
}

#[test]
fn a_fixed_box_stays_put_under_scroll_and_an_absolute_one_scrolls_with_the_page() {
    // A tall page with a red fixed box at the viewport's bottom
    // right and a blue absolutely positioned box 150px down: both
    // are painted and hit where they are; scrolled by 100, the
    // fixed one has not moved and the absolute one is 100px higher,
    // while the page's height counts the absolute one only.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 }
                    .tall { height: 1000px }
                    .f { position: fixed; right: 10px; bottom: 10px; width: 30px; height: 30px;
                         background-color: #ff0000 }
                    .a { position: absolute; left: 20px; top: 150px; width: 30px; height: 30px;
                         background-color: #0000ff }</style>\
             <div class=tall></div><div class=f id=f></div><div class=a id=a></div>",
    );
    let pixels = engine.frame(200, 100);
    let (f, a) = (node_by_id(&engine, "f"), node_by_id(&engine, "a"));
    assert_eq!(px(&pixels, 200, 170, 70), [0xff, 0x00, 0x00, 0xff]);
    assert_eq!(engine.hit_test(170.0, 70.0), Some(f));
    assert_ne!(
        engine.hit_test(30.0, 60.0),
        Some(a),
        "the absolute box is below the fold: the tall div is there"
    );
    engine.set_scroll(100.0);
    let pixels = engine.frame(200, 100);
    assert_eq!(
        px(&pixels, 200, 170, 70),
        [0xff, 0x00, 0x00, 0xff],
        "fixed: unmoved"
    );
    assert_eq!(engine.hit_test(170.0, 70.0), Some(f));
    assert_eq!(
        px(&pixels, 200, 30, 60),
        [0x00, 0x00, 0xff, 0xff],
        "absolute: scrolled up"
    );
    assert_eq!(engine.hit_test(30.0, 60.0), Some(a));
    assert_eq!(engine.layout(200.0).height, 1000.0);
}

#[test]
fn a_fixed_box_inside_a_transformed_box_scrolls_with_the_page() {
    // css-transforms-1 §2 (M19): a transformed box is the containing
    // block of the fixed boxes inside it, so the red box, fixed
    // inside a translated wrapper, scrolls away with the page, while
    // the blue one, fixed outside it, stays put; painting and hit
    // testing agree.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 }
                    .w { transform: translateX(0px); height: 40px }
                    .tall { height: 1000px }
                    .f { position: fixed; left: 10px; top: 10px; width: 30px; height: 30px;
                         background-color: #ff0000 }
                    .g { position: fixed; left: 100px; top: 10px; width: 30px; height: 30px;
                         background-color: #0000ff }</style>\
             <div class=w><div class=f id=f></div></div><div class=tall></div>\
             <div class=g id=g></div>",
    );
    let pixels = engine.frame(200, 100);
    let (f, g) = (node_by_id(&engine, "f"), node_by_id(&engine, "g"));
    assert_eq!(px(&pixels, 200, 20, 20), [0xff, 0x00, 0x00, 0xff]);
    assert_eq!(px(&pixels, 200, 110, 20), [0x00, 0x00, 0xff, 0xff]);
    assert_eq!(engine.hit_test(20.0, 20.0), Some(f));
    assert_eq!(engine.hit_test(110.0, 20.0), Some(g));
    engine.set_scroll(100.0);
    let pixels = engine.frame(200, 100);
    assert_ne!(
        px(&pixels, 200, 20, 20),
        [0xff, 0x00, 0x00, 0xff],
        "scrolled away with its wrapper"
    );
    assert_ne!(engine.hit_test(20.0, 20.0), Some(f));
    assert_eq!(
        px(&pixels, 200, 110, 20),
        [0x00, 0x00, 0xff, 0xff],
        "fixed to the viewport"
    );
    assert_eq!(engine.hit_test(110.0, 20.0), Some(g));
    assert_eq!(engine.layout(200.0).height, 1040.0);
}

#[test]
fn transformed_and_faded_boxes_are_drawn_where_their_matrices_put_them() {
    // M19: a translated box's pixels are where the translation puts
    // them and not where layout did; a scaled box covers its scaled
    // area; a faded box blends with what is under it; a turned box
    // keeps its centre and bares its old corner; and a changed
    // transform is drawn again in part.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 }
                    div { width: 20px; height: 20px; background-color: #ff0000 }
                    .t { transform: translate(100px, 10px) }
                    .s { transform: scale(2); transform-origin: 0 0; margin-top: 10px }
                    .o { opacity: 0.5; margin-top: 30px }
                    .r { transform: rotate(45deg); margin-top: 10px }</style>\
             <div class=t id=t></div><div class=s id=s></div><div class=o id=o></div>\
             <div class=r id=r></div>",
    );
    let pixels = engine.frame(200, 160);
    let at = |x, y| px(&pixels, 200, x, y);
    let red = [0xff, 0x00, 0x00, 0xff];
    let white = [0xff, 0xff, 0xff, 0xff];
    assert_eq!(at(110, 20), red, "translated");
    assert_eq!(at(10, 10), white, "not where layout put it");
    assert_eq!(at(30, 60), red, "scaled to 40 by 40 from (0, 30)");
    assert_eq!(at(45, 60), white);
    let faded = at(10, 90);
    assert!(
        faded[0] == 255 && (faded[1] as i32 - 128).abs() <= 1 && faded[1] == faded[2],
        "half red over white: {faded:?}"
    );
    // The turned box, 20 by 20 at (0, 110), about its centre (10,
    // 120): the centre red, the old corner bare, the point 12px
    // below the centre, inside the turned box, red.
    assert_eq!(at(10, 120), red);
    assert_eq!(at(1, 111), white);
    assert_eq!(at(10, 132), red);
    // A new transform redraws the box's old and new places, not the
    // frame.
    let t = node_by_id(&engine, "t");
    engine.mutate(|document| {
        document
            .set_attribute(t, "style", "transform: translate(50px, 10px)")
            .expect("an element");
    });
    let pixels = engine.frame(200, 160);
    let at = |x, y| px(&pixels, 200, x, y);
    assert_eq!(at(60, 20), red);
    assert_eq!(at(110, 20), white);
    match engine.redrawn() {
        render::Redrawn::Rects(rects) => {
            let covers = |x: u32, y: u32| {
                rects
                    .iter()
                    .any(|r| r.x0 <= x && x < r.x1 && r.y0 <= y && y < r.y1)
            };
            assert!(covers(60, 20) && covers(110, 20), "{rects:?}");
            assert!(!covers(10, 120), "the turned box is left alone: {rects:?}");
        }
        render::Redrawn::Whole => panic!("drawn whole"),
    }
}

#[test]
fn transformed_boxes_are_hit_where_they_are_drawn() {
    // M19: the pointer finds a box where its matrix put it, through
    // the inverse of the matrix, not where layout did; a scaled box
    // across its scaled area; a turned box inside its turned edges;
    // a box whose matrix is singular never; a clip inside a group in
    // the group's coordinates; a box translated into view from far
    // below, drawn and hit; and the wheel over a scroll container
    // moved by a transform scrolls it.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 }
                    div { width: 20px; height: 20px; background-color: #ff0000 }
                    .t { transform: translate(100px, 10px) }
                    .s { transform: scale(2); transform-origin: 0 0; margin-top: 10px }
                    .r { transform: rotate(45deg); margin-top: 10px }
                    .z { transform: scale(0); margin-top: 10px }
                    .c { transform: translate(60px, 0); overflow: hidden; margin-top: 10px }
                    .c div { width: 50px; height: 10px; background-color: #0000ff }
                    .sc { transform: translateX(100px); overflow: auto; margin-top: 10px }
                    .sc div { height: 100px }
                    .far { transform: translateY(-1000px); margin-top: 1000px }</style>\
             <div class=t id=t></div><div class=s id=s></div><div class=r id=r></div>\
             <div class=z id=z></div><div class=c id=c><div id=in></div></div>\
             <div class=sc id=sc><div></div></div><div class=far id=far></div>",
    );
    let pixels = engine.frame(200, 200);
    let node = |id: &str| node_by_id(&engine, id);
    let (t, s, r, z, c, inner, sc, far) = (
        node("t"),
        node("s"),
        node("r"),
        node("z"),
        node("c"),
        node("in"),
        node("sc"),
        node("far"),
    );
    assert_eq!(engine.hit_test(110.0, 20.0), Some(t));
    assert_ne!(engine.hit_test(10.0, 10.0), Some(t));
    assert_eq!(engine.hit_test(35.0, 65.0), Some(s), "scaled past its box");
    assert_eq!(
        engine.hit_test(10.0, 70.0),
        Some(r),
        "the centre of the turned box"
    );
    assert_ne!(
        engine.hit_test(1.0, 61.0),
        Some(r),
        "its old corner is bare"
    );
    assert_ne!(
        engine.hit_test(10.0, 100.0),
        Some(z),
        "singular: not displayed"
    );
    assert_eq!(engine.hit_test(70.0, 125.0), Some(inner));
    assert_ne!(
        engine.hit_test(85.0, 125.0),
        Some(inner),
        "clipped by its moved box"
    );
    assert_ne!(engine.hit_test(85.0, 125.0), Some(c));
    assert_eq!(px(&pixels, 200, 70, 125), [0x00, 0x00, 0xff, 0xff]);
    assert_eq!(px(&pixels, 200, 85, 125), [0xff, 0xff, 0xff, 0xff]);
    assert_eq!(
        px(&pixels, 200, 10, 180),
        [0xff, 0x00, 0x00, 0xff],
        "moved into view"
    );
    assert_eq!(engine.hit_test(10.0, 180.0), Some(far));
    // The scroll container, laid out at (0, 150) and drawn at
    // (100, 150): the wheel over it there scrolls it; over where it
    // was, the page.
    engine.wheel(110.0, 160.0, 40.0);
    assert_eq!(engine.element_scroll_target(sc), 40.0);
    assert_eq!(engine.scroll_target(), 0.0);
    engine.wheel(10.0, 160.0, 40.0);
    assert_eq!(engine.element_scroll_target(sc), 40.0);
    assert!(engine.scroll_target() > 0.0);
}

#[test]
fn a_sticky_box_keeps_its_inset_from_its_scrollport_within_its_container() {
    // A 300px container holding a red 20px sticky header with
    // `top: 0`, then a tall div. Unscrolled, the header is at the
    // top; scrolled by 100 it is held at the viewport's top;
    // scrolled by 290 the container's bottom is at 10 and holds the
    // header 10px up, half gone. Painting and hit testing agree at
    // every step.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 }
                    .c { height: 300px }
                    .s { position: sticky; top: 0; height: 20px; background-color: #ff0000 }
                    .tall { height: 1000px }</style>\
             <div class=c><div class=s id=s></div></div><div class=tall></div>",
    );
    let red = [0xff, 0x00, 0x00, 0xff];
    let white = [0xff, 0xff, 0xff, 0xff];
    let pixels = engine.frame(200, 100);
    let s = node_by_id(&engine, "s");
    assert_eq!(px(&pixels, 200, 10, 10), red);
    assert_eq!(engine.hit_test(10.0, 10.0), Some(s));
    engine.set_scroll(100.0);
    let pixels = engine.frame(200, 100);
    assert_eq!(px(&pixels, 200, 10, 10), red, "held at the top");
    assert_eq!(px(&pixels, 200, 10, 30), white);
    assert_eq!(engine.hit_test(10.0, 10.0), Some(s));
    engine.set_scroll(290.0);
    let pixels = engine.frame(200, 100);
    assert_eq!(
        px(&pixels, 200, 10, 5),
        red,
        "held by the container's bottom"
    );
    assert_eq!(px(&pixels, 200, 10, 15), white);
    assert_eq!(engine.hit_test(10.0, 5.0), Some(s));
    assert_ne!(engine.hit_test(10.0, 15.0), Some(s));
    // Inside a scroll container, the container's padding box is the
    // scrollport: the header stays at its top as its content
    // scrolls, and is hit there, being positioned and so painted
    // over the tall div that scrolled up under it (CSS2 Appendix E).
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 }
                    .o { overflow: auto; height: 60px }
                    .s { position: sticky; top: 0; height: 20px; background-color: #ff0000 }
                    .t { height: 200px }</style>\
             <div class=o id=o><div class=s id=s></div><div class=t></div></div>",
    );
    engine.frame(200, 100);
    let (o, s) = (node_by_id(&engine, "o"), node_by_id(&engine, "s"));
    engine.set_element_scroll(o, 30.0);
    let pixels = engine.frame(200, 100);
    assert_eq!(px(&pixels, 200, 10, 10), red, "held at the container's top");
    assert_eq!(engine.hit_test(10.0, 10.0), Some(s));
    assert_eq!(px(&pixels, 200, 10, 40), white);
    assert_ne!(engine.hit_test(10.0, 40.0), Some(s));
}

#[test]
fn z_index_decides_what_is_painted_and_hit_where_positioned_boxes_overlap() {
    // Three absolute boxes at the top left and an in-flow black
    // strip (CSS2 Appendix E, M11): a red 50px one with z-index 2
    // over a blue 100px one with 1, though the blue comes later in
    // tree order; a green 20px strip with -1 under the in-flow
    // content but over the canvas. Pixels and the pointer agree.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 }
                    .a, .b, .n { position: absolute; top: 0; left: 0 }
                    .a { width: 50px; height: 50px; background-color: #ff0000; z-index: 2 }
                    .b { width: 100px; height: 100px; background-color: #0000ff; z-index: 1 }
                    .n { width: 200px; height: 20px; background-color: #00ff00; z-index: -1 }
                    .t { height: 10px; background-color: #000000 }</style>\
             <div class=a id=a></div><div class=b id=b></div><div class=n id=n></div>\
             <div class=t id=t></div>",
    );
    let pixels = engine.frame(200, 100);
    let (a, b) = (node_by_id(&engine, "a"), node_by_id(&engine, "b"));
    let (n, t) = (node_by_id(&engine, "n"), node_by_id(&engine, "t"));
    assert_eq!(
        px(&pixels, 200, 10, 10),
        [0xff, 0x00, 0x00, 0xff],
        "red over blue"
    );
    assert_eq!(engine.hit_test(10.0, 10.0), Some(a));
    assert_eq!(px(&pixels, 200, 75, 75), [0x00, 0x00, 0xff, 0xff]);
    assert_eq!(engine.hit_test(75.0, 75.0), Some(b));
    assert_eq!(
        px(&pixels, 200, 150, 5),
        [0x00, 0x00, 0x00, 0xff],
        "in flow over a negative z-index"
    );
    assert_eq!(engine.hit_test(150.0, 5.0), Some(t));
    assert_eq!(px(&pixels, 200, 150, 15), [0x00, 0xff, 0x00, 0xff]);
    assert_eq!(engine.hit_test(150.0, 15.0), Some(n));
}

#[test]
fn a_table_paints_its_parts_under_its_cells_and_is_hit_through_its_grid() {
    // A fixed 100px table, 10px spacing, blue; a row group of two
    // red rows, each with two cells, the second green. The columns
    // are (100 - 3 * 10) / 2 = 35px; the rows 20px, at 10 and 40.
    // The row's red shows under its cells alone, never in the
    // spacing (CSS2 §17.6.1); the pointer finds the cell over a
    // cell, the row between two cells of it, the group between two
    // rows, and the table in its own spacing (M12).
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 }
                    table { table-layout: fixed; width: 100px; border-spacing: 10px;
                            background-color: #0000ff }
                    td { padding: 0; height: 20px }
                    tr { background-color: #ff0000 }
                    .g { background-color: #00ff00 }</style>\
             <table id=t><tbody id=b><tr id=r><td id=a></td><td class=g id=c></td></tr>\
             <tr><td></td><td class=g></td></tr></tbody></table>",
    );
    let pixels = engine.frame(200, 100);
    let id = |name: &str| node_by_id(&engine, name);
    let (t, b, r, a, c) = (id("t"), id("b"), id("r"), id("a"), id("c"));
    let blue = [0x00, 0x00, 0xff, 0xff];
    assert_eq!(
        px(&pixels, 200, 20, 20),
        [0xff, 0x00, 0x00, 0xff],
        "the row under a cell"
    );
    assert_eq!(engine.hit_test(20.0, 20.0), Some(a));
    assert_eq!(
        px(&pixels, 200, 70, 20),
        [0x00, 0xff, 0x00, 0xff],
        "the green cell"
    );
    assert_eq!(engine.hit_test(70.0, 20.0), Some(c));
    assert_eq!(
        px(&pixels, 200, 50, 20),
        blue,
        "the spacing between two cells"
    );
    assert_eq!(engine.hit_test(50.0, 20.0), Some(r));
    assert_eq!(
        px(&pixels, 200, 20, 35),
        blue,
        "the spacing between two rows"
    );
    assert_eq!(engine.hit_test(20.0, 35.0), Some(b));
    assert_eq!(px(&pixels, 200, 5, 5), blue, "the table's own spacing");
    assert_eq!(engine.hit_test(5.0, 5.0), Some(t));
    assert_eq!(engine.hit_test(95.0, 65.0), Some(t));
    assert_eq!(
        px(&pixels, 200, 20, 75),
        [0xff, 0xff, 0xff, 0xff],
        "below the table"
    );
    assert_ne!(engine.hit_test(20.0, 75.0), Some(t));
}

#[test]
fn collapsed_borders_paint_on_the_grid_lines_the_winner_on_top_at_joints() {
    // A collapsed 2-column table at (10, 10): the table's 4px blue
    // border on its outer lines, whole inside its border box, whose
    // own border is their half, 2px; the cells' 2px red one between
    // them at x = 60 (12 + 48), 59 to 61. At the joint with the top
    // line the blue border, which wins, is painted over the red; a
    // point on a line is the table's, one inside a cell the cell's.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 10px }
                    table { border-collapse: collapse; border: 4px solid #0000ff;
                            table-layout: fixed; width: 100px }
                    td { padding: 0; height: 20px; border: 2px solid #ff0000 }</style>\
             <table id=t><tr><td id=a></td><td></td></tr></table>",
    );
    let pixels = engine.frame(200, 100);
    let (t, a) = (node_by_id(&engine, "t"), node_by_id(&engine, "a"));
    let (blue, red) = ([0x00, 0x00, 0xff, 0xff], [0xff, 0x00, 0x00, 0xff]);
    let white = [0xff, 0xff, 0xff, 0xff];
    assert_eq!(px(&pixels, 200, 9, 20), white, "nothing in its margin");
    assert_eq!(
        px(&pixels, 200, 10, 20),
        blue,
        "the outer half of the left line"
    );
    assert_eq!(px(&pixels, 200, 13, 20), blue, "its inner half");
    assert_eq!(px(&pixels, 200, 14, 20), white, "the cell");
    assert_eq!(px(&pixels, 200, 59, 20), red);
    assert_eq!(px(&pixels, 200, 60, 20), red);
    assert_eq!(
        px(&pixels, 200, 60, 11),
        blue,
        "the joint, the top line over the inner one"
    );
    assert_eq!(px(&pixels, 200, 30, 20), white);
    assert_eq!(engine.hit_test(60.0, 20.0), Some(t));
    assert_eq!(engine.hit_test(30.0, 20.0), Some(a));
}

#[test]
fn a_drop_cap_in_a_link_is_the_link_to_the_pointer() {
    // The p's first letter is in the link's text: its box is the
    // link's, and a click on it follows the link.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 } p { margin: 0 }
                    p::first-letter { float: left; font-size: 60px; color: #f00 }</style>\
             <p><a href=\"https://example.test/t\" id=a>Once</a> upon a time</p>",
    );
    engine.frame(200, 100);
    let a = node_by_id(&engine, "a");
    // Low in the 60px letter, below the first 16px line.
    assert_eq!(engine.hit_test(5.0, 40.0), Some(a));
    assert_eq!(engine.link_at(5.0, 40.0).map(|link| link.node()), Some(a));
}

#[test]
fn a_generated_box_is_its_element_to_the_pointer_but_never_its_scroller() {
    // The link's `::before` is a 40px block above its text: the
    // pointer over it is over the link, and a click follows it.
    // #e's `::before` is absolutely positioned outside #e, at
    // document y 300, and clips: the wheel over it scrolls the
    // viewport, not #e, whose element it names.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 } p { margin: 0 }
                    a::before { display: block; height: 40px; content: '' }
                    #e { overflow: auto; height: 100px }
                    #e::before { position: absolute; top: 300px; left: 0; width: 100px;
                                 height: 50px; overflow: auto; content: 'x' }
                    .tall { height: 1000px }</style>\
             <p><a href=\"https://example.test/t\" id=a>b</a></p>\
             <div id=e><div class=tall></div></div><div class=tall></div>",
    );
    engine.frame(200, 100);
    let (a, e) = (node_by_id(&engine, "a"), node_by_id(&engine, "e"));
    assert_eq!(engine.hit_test(5.0, 20.0), Some(a));
    assert_eq!(engine.link_at(5.0, 20.0).map(|link| link.node()), Some(a));
    engine.set_scroll(260.0);
    // Over its text, and over the box below it.
    for y in [45.0, 80.0] {
        assert_eq!(engine.hit_test(5.0, y), Some(e));
        engine.wheel(5.0, y, 30.0);
        assert_eq!(engine.element_scroll_target(e), 0.0, "{y}");
    }
    assert_eq!(engine.scroll_target(), 320.0);
    // Over #e itself, the wheel scrolls #e.
    engine.set_scroll(0.0);
    engine.wheel(5.0, 80.0, 30.0);
    assert_eq!(engine.element_scroll_target(e), 30.0);
}

#[test]
fn an_inline_element_paints_its_background_and_is_hit_over_its_padding() {
    // <p><a href=…>b</a></p>, the link with 10px of horizontal
    // padding and a red background (M11.6): its padding is red, is
    // the link for the pointer and for a click, and ends with its
    // content area, the rest of the line below being the
    // paragraph's. The link's font is smaller than the paragraph's,
    // whose strut makes the line 19px tall, the baseline at 15: the
    // link's content area runs from 6 to 17.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 } p { margin: 0 }
                    a { padding: 0 10px; background-color: #ff0000; font-size: 10px }</style>\
             <p id=p><a href=\"https://example.test/t\" id=a>b</a></p>",
    );
    let pixels = engine.frame(200, 100);
    let (p, a) = (node_by_id(&engine, "p"), node_by_id(&engine, "a"));
    assert_eq!(px(&pixels, 200, 5, 8), [0xff, 0x00, 0x00, 0xff]);
    assert_eq!(engine.hit_test(5.0, 8.0), Some(a));
    assert_eq!(engine.link_at(5.0, 8.0).map(|link| link.node()), Some(a));
    assert_eq!(
        px(&pixels, 200, 5, 18),
        [0xff, 0xff, 0xff, 0xff],
        "below the content area"
    );
    assert_eq!(engine.hit_test(5.0, 18.0), Some(p));
    assert_eq!(engine.hit_test(12.0, 8.0), Some(a), "over its text");
}

#[test]
fn a_clipping_box_is_hit_on_its_border_but_scrolls_only_from_its_padding_box() {
    // A 100px scroll container with a 10px border and 300px of
    // content: the pointer on the border is over the box, since the
    // border is the box's own (what its step paints), but the wheel
    // there does not scroll it, the border lying outside what clips
    // and scrolls (CSS2 §11.1.1); inside the padding box, the
    // content is hit and the wheel scrolls the box.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 }
                    .s { overflow: auto; height: 100px; width: 100px; margin: 0;
                         border: 10px solid #000000 }
                    .t { height: 300px; margin: 0 }</style>\
             <div class=s id=s><p class=t id=t></p></div>",
    );
    engine.frame(200, 200);
    let s = node_by_id(&engine, "s");
    let t = node_by_id(&engine, "t");
    assert_eq!(engine.hit_test(5.0, 50.0), Some(s), "on the left border");
    assert_eq!(engine.hit_test(50.0, 5.0), Some(s), "on the top border");
    assert_eq!(engine.hit_test(50.0, 50.0), Some(t), "inside: the content");
    assert_eq!(engine.hit_test(115.0, 50.0), Some(s), "on the right border");
    engine.wheel(5.0, 50.0, 40.0);
    assert_eq!(
        engine.element_scroll_target(s),
        0.0,
        "the border scrolls nothing"
    );
    assert_eq!(
        engine.scroll_target(),
        0.0,
        "and the page has nothing to scroll"
    );
    engine.wheel(50.0, 50.0, 40.0);
    assert_eq!(engine.element_scroll_target(s), 40.0);
}

#[test]
fn link_at_walks_up_to_the_nearest_anchor() {
    let mut engine = test_engine();
    engine.load_document(
        "<p style=\"margin: 0; font-size: 20px\">\
               <a href=\"https://example.test/x\"><b>link</b></a> plain</p>",
    );
    engine.frame(400, 100);
    let frags = engine.fragments(400.0);
    let word = |w: &str| {
        frags
            .iter()
            .find(|f| matches!(&f.kind, layout::FragmentKind::Text(t) if t == w))
            .expect("the word is laid out")
            .clone()
    };
    let link = word("link");
    let plain = word("plain");
    assert_eq!(
        engine
            .link_at(link.x + 1.0, link.top() + 1.0)
            .map(|link| link.url().as_str().to_owned())
            .as_deref(),
        Some("https://example.test/x")
    );
    assert_eq!(engine.link_at(plain.x + 1.0, plain.top() + 1.0), None);
    assert_eq!(engine.link_at(1.0, 90.0), None);
}

#[test]
fn the_users_preferences_restyle_the_pages_that_ask_for_them() {
    let mut engine = test_engine();
    engine.load_document(
        "<style>@media (prefers-color-scheme: dark) { p { color: #fff } }\
             @media (prefers-reduced-motion) { p { background-color: #00f } }</style><p>x</p>",
    );
    let style = |engine: &mut Engine| {
        let p = first(engine, "p");
        let style = engine.styles().get(p).expect("styled");
        (style.color, style.background_color)
    };
    engine.frame(200, 100);
    let light = style(&mut engine);
    assert_eq!(light.0, style::computed::Color::rgb8(0, 0, 0));
    assert_eq!(engine.preferences(), Preferences::default());
    assert!(!engine.needs_frame());

    let dark = Preferences {
        color_scheme: ColorScheme::Dark,
        ..Preferences::default()
    };
    engine.set_preferences(dark);
    assert_eq!(engine.preferences(), dark);
    assert!(engine.needs_frame());
    engine.frame(200, 100);
    assert_eq!(engine.style_runs(), 2);
    assert_eq!(
        style(&mut engine).0,
        style::computed::Color::rgb8(255, 255, 255)
    );
    engine.set_preferences(dark);
    assert!(!engine.needs_frame(), "the same preferences");

    engine.set_preferences(Preferences {
        reduced_motion: true,
        ..dark
    });
    engine.frame(200, 100);
    assert_eq!(
        style(&mut engine).1,
        style::computed::Color::rgb8(0, 0, 255)
    );

    // A page that asks nothing of them is left alone.
    engine.load_document("<p>x</p>");
    engine.frame(200, 100);
    let runs = engine.style_runs();
    engine.set_preferences(Preferences::default());
    assert!(!engine.needs_frame());
    engine.frame(200, 100);
    assert_eq!(engine.style_runs(), runs);
}

#[test]
fn an_emulated_medium_restyles_the_page_for_it() {
    let mut engine = test_engine();
    engine.load_document(
        "<style>@media print { p { color: #f00 } } @media screen { p { color: #00f } }\
             </style><p>x</p>",
    );
    let color = |engine: &mut Engine| {
        let p = first(engine, "p");
        engine.styles().get(p).expect("styled").color
    };
    engine.frame(200, 100);
    assert_eq!(engine.media_type(), MediaType::Screen);
    assert_eq!(color(&mut engine), style::computed::Color::rgb8(0, 0, 255));
    engine.set_media_type(MediaType::Print);
    assert!(engine.needs_frame());
    engine.frame(200, 100);
    assert_eq!(color(&mut engine), style::computed::Color::rgb8(255, 0, 0));
    engine.set_media_type(MediaType::Print);
    assert!(!engine.needs_frame(), "the same medium");
    // Back to the screen.
    engine.set_media_type(MediaType::Screen);
    assert!(engine.needs_frame());
    engine.frame(200, 100);
    assert_eq!(color(&mut engine), style::computed::Color::rgb8(0, 0, 255));
}

#[test]
fn a_resize_across_a_breakpoint_recascades_and_one_within_does_not() {
    let mut engine = test_engine();
    engine.load_document(
        "<style>p { color: #000 } @media (min-width: 500px) { p { color: #f00 } }\
             @media (orientation: portrait) { p { background-color: #00f } }</style><p>x</p>",
    );
    let color = |engine: &mut Engine| {
        let p = first(engine, "p");
        engine.styles().get(p).expect("styled").color
    };
    engine.frame(400, 300);
    assert_eq!(color(&mut engine), style::computed::Color::rgb8(0, 0, 0));
    assert_eq!(engine.style_runs(), 1);
    engine.frame(450, 300);
    assert_eq!(engine.style_runs(), 1, "no list answers otherwise");
    engine.frame(600, 300);
    assert_eq!(engine.style_runs(), 2, "past the breakpoint");
    assert_eq!(color(&mut engine), style::computed::Color::rgb8(255, 0, 0));
    engine.frame(600, 700);
    assert_eq!(engine.style_runs(), 3, "turned to portrait");
    engine.frame(700, 900);
    assert_eq!(engine.style_runs(), 3);
    assert!(!engine.needs_frame());
}

#[test]
fn viewport_units_recascade_only_when_the_document_uses_them() {
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 }</style><div style=\"height: 50vh; width: 25vw\"></div>",
    );
    // The div's size in the engine's own cached layout at the
    // frame's width (`boxes_of` would lay out afresh at 800px).
    fn div_size(engine: &mut Engine) -> (f32, f32) {
        let div = first(engine, "div");
        let f = engine
            .layout(200.0)
            .iter()
            .find(|f| f.node == div)
            .expect("the div's fragment");
        (f.w, f.h)
    }
    engine.frame(200, 100);
    assert_eq!(div_size(&mut engine), (50.0, 50.0));
    assert_eq!(engine.style_runs(), 1);
    engine.frame(200, 200);
    assert_eq!(engine.style_runs(), 2, "the height changed and vh was used");
    assert_eq!(engine.layout_runs(), 2, "and the layout with it");
    assert_eq!(div_size(&mut engine), (50.0, 100.0));
    engine.frame(200, 200);
    assert_eq!(
        engine.style_runs(),
        2,
        "the same viewport: nothing recomputed"
    );

    engine.load_document("<style>body { margin: 0 }</style><div style=\"height: 50px\"></div>");
    engine.frame(200, 100);
    engine.frame(200, 300);
    assert_eq!(
        engine.style_runs(),
        3,
        "no viewport unit: a taller viewport recascades nothing"
    );
}

#[test]
fn a_root_percentage_height_follows_the_viewport_and_only_then_relays_out() {
    let mut engine = test_engine();
    engine.load_document("<style>html, body { height: 100%; margin: 0 }</style><p>x</p>");
    engine.frame(200, 100);
    assert_eq!(boxes_of(&engine, "html")[0].h, 100.0);
    assert_eq!(engine.layout_runs(), 1);
    engine.frame(200, 300);
    assert_eq!(
        engine.layout_runs(),
        2,
        "the height changed and the root depends on it"
    );
    assert_eq!(boxes_of(&engine, "body")[0].h, 300.0);
    engine.load_document("<style>body { margin: 0 }</style><p>x</p>");
    engine.frame(200, 100);
    engine.frame(200, 300);
    assert_eq!(
        engine.layout_runs(),
        3,
        "no percentage height: a taller viewport relays out nothing"
    );
}

#[test]
fn rem_ex_and_ch_resolve_through_the_engine_fonts() {
    let mut engine = test_engine();
    engine.load_document(
        "<style>html { font-size: 20px } body { margin: 0 } \
                    p { margin: 0; padding: 1rem 2ch 1ex 0; font-size: 16px }</style><p>x</p>",
    );
    engine.frame(400, 100);
    let p = first(&engine, "p");
    let padding = engine.styles().get(p).expect("styled").padding.clone();
    let fonts = &engine.layout_fonts;
    use style::computed::LengthPercentage::Px;
    assert_eq!(padding[0], Px(20.0), "1rem of the root's 20px");
    assert_eq!(padding[1], Px(2.0 * fonts.zero_advance(16.0)));
    assert_eq!(padding[2], Px(fonts.x_height(16.0)));
}

#[test]
fn the_scrollbar_appears_only_when_the_document_is_taller_than_the_viewport() {
    let mut engine = test_engine();
    engine.load_document("<p>short</p>");
    engine.frame(200, 100);
    assert_eq!(engine.scrollbar(), None);
    engine.load_document(TALL);
    engine.frame(200, 100);
    let bar = engine.scrollbar().expect("a scrollbar");
    assert_eq!(
        (bar.x, bar.w, bar.h),
        (200.0 - SCROLLBAR_WIDTH, SCROLLBAR_WIDTH, 100.0)
    );
    assert_eq!(bar.thumb_y, 0.0);
    assert!(bar.thumb_h >= paint::SCROLLBAR_MIN_THUMB && bar.thumb_h < 100.0);
    assert!(bar.contains(195.0, 50.0) && !bar.contains(100.0, 50.0));
    assert!(bar.thumb_contains(195.0, 1.0) && !bar.thumb_contains(195.0, 99.0));
    engine.scroll_to_fraction(1.0);
    let bar = engine.scrollbar().expect("a scrollbar");
    assert_eq!(
        bar.thumb_y + bar.thumb_h,
        100.0,
        "the thumb reaches the bottom"
    );
    // The frame draws it: the track column differs from the background.
    let frame = engine.frame(200, 100);
    assert_eq!(px(&frame, 200, 194, 50), [0x31, 0x32, 0x44, 0xff]);
}

#[test]
fn a_viewport_whose_overflow_is_hidden_has_no_scrollbar_and_takes_no_user_scroll() {
    // The root's overflow is the viewport's, or the body's when the
    // root's is `visible` (css-overflow-3 section 3.3), as a frame's
    // `html { overflow: hidden }` asks (M33.2).
    for style in [
        "html { overflow: hidden }",
        "body { overflow: hidden }",
        "html { overflow: clip }",
    ] {
        let mut engine = test_engine();
        engine.load_document(&format!("<style>{style}</style>{TALL}"));
        engine.frame(200, 100);
        assert!(engine.max_scroll() > 0.0, "{style}");
        assert_eq!(engine.scrollbar(), None, "{style}");
        engine.wheel(50.0, 50.0, 40.0);
        assert_eq!(
            engine.key_down(&Key::new("ArrowDown", "")),
            KeyOutcome::Ignored,
            "{style}"
        );
        assert_eq!(engine.scroll_target(), 0.0, "{style}");
    }
    // The root's own overflow, not `visible`, is taken over the body's.
    let mut engine = test_engine();
    engine.load_document(&format!(
        "<style>html {{ overflow: auto }} body {{ overflow: hidden }}</style>{TALL}"
    ));
    engine.frame(200, 100);
    assert!(engine.scrollbar().is_some());
    engine.wheel(50.0, 50.0, 40.0);
    assert!(engine.scroll_target() > 0.0);
}

#[test]
fn a_mutation_is_seen_by_the_next_frame_and_one_that_changes_nothing_costs_nothing() {
    let mut engine = test_engine();
    engine.load_document(
            "<style>body { margin: 0 } p { margin: 0; height: 10px; background-color: #ff0000 }</style>\
             <p id=p></p>\
             <div id=s style=\"overflow: auto; height: 20px\"><div style=\"height: 100px\"></div></div>",
        );
    assert!(engine.needs_frame(), "a new document");
    engine.frame(200, 100);
    assert!(!engine.needs_frame());
    let runs = (engine.style_runs(), engine.layout_runs());
    let p = node_by_id(&engine, "p");

    // Setting the value already there records nothing: no frame is
    // wanted and none recomputes anything.
    let same = engine.mutate(|document| document.set_attribute(p, "id", "p"));
    assert_eq!(same, Ok(()), "mutate returns what the closure does");
    assert!(!engine.needs_frame());
    engine.frame(200, 100);
    assert_eq!((engine.style_runs(), engine.layout_runs()), runs);

    // A real change is seen: the next frame restyles the one element
    // it reaches (M13.1), and, a change that only repaints, gives its
    // box the new style without laying out (M35.9), and shows it.
    let kept = engine.layouts_kept();
    engine
        .mutate(|document| document.set_attribute(p, "style", "background-color: #0000ff"))
        .expect("p is an element");
    assert!(engine.needs_frame());
    let frame = engine.frame(200, 100);
    assert!(!engine.needs_frame());
    assert_eq!((engine.style_runs(), engine.layout_runs()), runs);
    assert_eq!(engine.layouts_kept(), kept + 1);
    assert_eq!(engine.restyled_elements(), 1);
    assert_eq!(px(&frame, 200, 5, 5), [0x00, 0x00, 0xff, 0xff]);

    // A stylesheet's text changed: the stylesheets are parsed again.
    let style = first(&engine, "style");
    let text = engine
        .document()
        .first_child(style)
        .expect("the sheet's text");
    engine
        .mutate(|document| document.set_text(text, "p { height: 30px; margin: 0 }"))
        .expect("a text node");
    engine.frame(200, 100);
    assert_eq!(boxes_of(&engine, "p")[0].h, 30.0);

    // A freed scroll container's offset is dropped with it; the
    // document's own offset stays, clamped to the new layout.
    let s = node_by_id(&engine, "s");
    engine.set_element_scroll(s, 30.0);
    assert_eq!(engine.element_scroll(s), 30.0);
    engine.mutate(|document| {
        let body = document.parent(s).expect("attached");
        document.remove_child(body, s).expect("a child");
        document.free(s).expect("detached");
    });
    assert!(engine.shown.element_scroll.is_empty());
    assert_eq!(engine.element_scroll(s), 0.0);
    engine.frame(200, 100);

    // A document installed whole has its journal emptied: the engine
    // has seen nothing of it, and it all counts as new.
    let mut document = Document::from_node(&html::parse_document("<p>a</p>").expect("parses"));
    let body = document
        .document_element()
        .and_then(|html| document.last_child(html));
    let extra = document.create_element("p").expect("an element");
    document
        .append_child(body.expect("a body"), extra)
        .expect("appended");
    assert!(document.has_changes());
    engine.set_document(document);
    assert!(!engine.document().has_changes());
    assert!(engine.needs_frame());
}

#[test]
fn appending_a_paragraph_to_a_long_page_restyles_it_alone() {
    // No selector depends on siblings or children here, the UA
    // sheet's included: the new paragraph is the one element
    // restyled, and nothing is cascaded whole (M13.1).
    let mut engine = test_engine();
    let mut page = String::from("<style>p { margin: 0 } .x { color: #00f }</style>");
    for i in 0..100 {
        page.push_str(&format!("<p>{i}</p>"));
    }
    engine.load_document(&page);
    engine.frame(200, 100);
    let (runs, restyled) = (engine.style_runs(), engine.restyled_elements());
    let body = first(&engine, "body");
    engine.mutate(|document| {
        let p = document.create_element("p").expect("an element");
        let text = document.create_text("new").expect("a text node");
        document.append_child(p, text).expect("appended");
        document.append_child(body, p).expect("appended");
    });
    engine.frame(200, 100);
    assert_eq!(engine.style_runs(), runs);
    assert_eq!(engine.restyled_elements(), restyled + 1);
    // A class some selector names, on one paragraph: it alone.
    let p = first(&engine, "p");
    engine
        .mutate(|document| document.set_attribute(p, "class", "x"))
        .expect("an element");
    engine.frame(200, 100);
    assert_eq!(engine.restyled_elements(), restyled + 2);
    // A new stylesheet: the whole document, cascaded afresh.
    let style = first(&engine, "style");
    let text = engine.document().first_child(style).expect("the sheet");
    engine
        .mutate(|document| document.set_text(text, "p { margin: 1px }"))
        .expect("a text node");
    engine.frame(200, 100);
    assert_eq!(engine.style_runs(), runs + 1);
}

#[test]
fn appending_a_paragraph_to_a_long_page_lays_out_it_and_its_ancestors_alone() {
    // After the first frame, appending a paragraph lays out the new
    // paragraph and the boxes around it that changed, the body and
    // the root, and takes every other from the layout cache (M13.2).
    let mut engine = test_engine();
    let mut page = String::from("<style>p { margin: 0 }</style>");
    for i in 0..100 {
        page.push_str(&format!("<p>{i}</p>"));
    }
    engine.load_document(&page);
    engine.frame(200, 100);
    // The root, the body and the paragraphs; the head has no box.
    assert_eq!((engine.boxes_laid_out(), engine.boxes_reused()), (102, 0));
    let body = first(&engine, "body");
    engine.mutate(|document| {
        let p = document.create_element("p").expect("an element");
        let text = document.create_text("new").expect("a text node");
        document.append_child(p, text).expect("appended");
        document.append_child(body, p).expect("appended");
    });
    engine.frame(200, 100);
    assert_eq!((engine.boxes_laid_out(), engine.boxes_reused()), (105, 100));
    // A text change: its paragraph and the two above it.
    let p = first(&engine, "p");
    let text = engine.document().first_child(p).expect("a text node");
    engine
        .mutate(|document| document.set_text(text, "changed"))
        .expect("a text node");
    engine.frame(200, 100);
    assert_eq!((engine.boxes_laid_out(), engine.boxes_reused()), (108, 200));
    // A new stylesheet cascades the document whole, and lays it out
    // whole: the cache is emptied with the cascade.
    let style = first(&engine, "style");
    let sheet = engine.document().first_child(style).expect("the sheet");
    engine
        .mutate(|document| document.set_text(sheet, "p { margin: 1px }"))
        .expect("a text node");
    engine.frame(200, 100);
    assert_eq!((engine.boxes_laid_out(), engine.boxes_reused()), (211, 200));
    // A new width: every paragraph's containing block is new.
    engine.frame(300, 100);
    assert_eq!((engine.boxes_laid_out(), engine.boxes_reused()), (314, 200));
}

#[test]
fn a_frame_redraws_where_its_list_changed_and_nowhere_else() {
    // After the first frame, the raster draws again only where the
    // display list differs from the last frame's (M13.3), and the
    // frame is still what a fresh engine draws whole.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 } p { margin: 0 } .x { color: #00f }</style>\
             <p>one</p><p>two</p><p>three</p>",
    );
    engine.frame(200, 100);
    assert_eq!(engine.redrawn(), &render::Redrawn::Whole);
    engine.frame(200, 100);
    assert_eq!(engine.redrawn(), &render::Redrawn::Rects(Vec::new()));
    // The second paragraph's text in another colour: around its
    // line alone.
    let second = boxes_of(&engine, "p")[1].clone();
    engine
        .mutate(|document| document.set_attribute(second.node, "class", "x"))
        .expect("an element");
    engine.frame(200, 100);
    let render::Redrawn::Rects(rects) = engine.redrawn().clone() else {
        panic!("drawn whole: {:?}", engine.redrawn());
    };
    assert!(!rects.is_empty());
    for rect in &rects {
        assert!(
            rect.y0 as f32 >= second.y - 2.0 && rect.y1 as f32 <= second.y + second.h + 2.0,
            "{rect:?} reaches past the paragraph at {} by {}",
            second.y,
            second.h
        );
    }
    let mut fresh = test_engine();
    differential::compare_with_fresh(&mut engine, &mut fresh, 200, 100)
        .expect("the frame drawn in part is the whole raster");
    // A new size: drawn whole.
    engine.frame(200, 30);
    assert_eq!(engine.redrawn(), &render::Redrawn::Whole);
    // A scroll moves the document's group (M19.4): the last frame's
    // pixels move up with it, and what remains, the strip the move
    // uncovers and the scrollbar's thumb, is drawn again, composited
    // from the document's tiles, with nothing drawn into them.
    engine.load_document(
        "<style>body { margin: 0 } p { margin: 0 }</style>\
             <p>one</p><p>two</p><p>three</p><p>four</p><p>five</p><p>six</p><p>seven</p>",
    );
    engine.frame(200, 60);
    engine.set_scroll(10.0);
    engine.frame(200, 60);
    let render::Redrawn::Rects(rects) = engine.redrawn().clone() else {
        panic!("drawn whole: {:?}", engine.redrawn());
    };
    assert!(!rects.is_empty());
    let layered = engine.layered();
    assert_eq!(layered.moved, Some((0, -10)), "{layered:?}");
    assert!(layered.rasterized.is_empty(), "{layered:?}");
    assert!(
        layered.composited.contains(&paint::GroupKey::Document(0)),
        "{layered:?}"
    );
    let area: u64 = rects.iter().map(|r| r.area()).sum();
    assert!(area < 200 * 60 / 2, "{rects:?}");
    let mut fresh = test_engine();
    fresh.load_document(
        "<style>body { margin: 0 } p { margin: 0 }</style>\
             <p>one</p><p>two</p><p>three</p><p>four</p><p>five</p><p>six</p><p>seven</p>",
    );
    fresh.frame(200, 60);
    fresh.set_scroll(10.0);
    assert_eq!(engine.frame(200, 60), fresh.frame(200, 60));
    assert_eq!(engine.redrawn(), &render::Redrawn::Rects(Vec::new()));
}

/// A page with something of every kind the mutations reach: styled
/// blocks and inlines, a float, a positioned box, an inline-block,
/// a table and a scroll container, under selectors that make most
/// styles depend on an element's siblings, its place among them or
/// whether it has children, so that a restyle that misses any of
/// them shows.
const DIFFERENTIAL_PAGE: &str = "<style>\
          body { margin: 4px; font-size: 10px }\
          .a { color: #c00; padding: 2px; background-color: #eee }\
          .b { float: left; width: 30px; height: 10px; background-color: #0a0 }\
          .c { position: relative; top: 3px; border: 1px solid #00f }\
          * + * { margin-top: 1px }\
          .a ~ * { color: #060 }\
          :first-child { padding-left: 1px }\
          :last-child { padding-right: 2px }\
          :only-child { border: 1px solid #f0f }\
          :nth-child(2 of .a) { background-color: #ff0 }\
          #x { border: 3px solid #0ff } [title] > * { font-size: 12px }\
          li:first-child { font-size: 14px }\
          td { padding: 1px; border: 1px solid #000 }\
          :empty { min-height: 2px; background-color: #ccc }\
        </style>\
        <div class=a><p>one <b>two</b> three</p><p class=c>four</p></div>\
        <div class=b></div><ul><li>x</li><li style=\"display: inline-block; width: 20px\">y</li></ul>\
        <table><tr><td>1</td><td colspan=2>2</td></tr><tr><td>3</td></tr></table>\
        <div style=\"overflow: auto; height: 30px\"><p>scroll</p><p>more</p><p>and more</p></div>";

/// A page whose boxes the layout cache can hold (M13.2): blocks
/// nested a few deep, a table with a spanning cell, an anonymous
/// table, absolutely positioned boxes settled by a positioned
/// ancestor near and far, and its one float inside a context root
/// of its own, so that until a mutation makes another nothing in
/// the page's own context meets a float.
const NESTED_PAGE: &str = "<style>\
          body { margin: 4px; font-size: 10px }\
          .a { padding: 2px; background-color: #eee }\
          .b { float: left; width: 30px; height: 10px; background-color: #0a0 }\
          .c { position: relative; top: 3px; border: 1px solid #00f }\
          section { margin: 3px 0; border-left: 2px solid #888 }\
          .cell { display: table-cell; padding: 1px; border: 1px solid #c0c }\
          .abs { position: absolute; top: 2px; right: 3px; width: 8px; height: 8px; background-color: #f80 }\
          td { padding: 1px; border: 1px solid #000 }\
          :empty { min-height: 2px; background-color: #ccc }\
        </style>\
        <section><div class=a><p>one <b>two</b></p><div><p>deep</p><p class=c>er<span class=abs></span></p></div></div>\
        <div><span class=cell>cell</span><span class=cell>next</span></div></section>\
        <section class=c><p>held <span class=abs></span></p><div><div><p>three levels</p></div></div></section>\
        <table><tr><td>1</td><td>2</td><td>3</td></tr><tr><td colspan=2>4</td><td>5</td></tr></table>\
        <div style=\"overflow: hidden\"><span class=b></span><p>beside</p><p>below</p></div>\
        <ul><li>x</li><li>y</li></ul>";

/// A page of the selectors that read past an element (M16): the
/// language from `lang` and the pragma, links, and the form states,
/// over a fieldset with a legend, a select and radio groups.
const FORMS_PAGE: &str = "<style>\
          body { margin: 4px; font-size: 10px }\
          :lang(fr) { color: #f00 } :lang('') { padding: 1px } :lang(\\*-CH) { margin-left: 3px }\
          :checked { display: block; width: 7px; height: 3px; background-color: #0a0 }\
          :disabled { color: #0f0 } :enabled + span { padding: 2px }\
          :link { padding: 1px } :required { border: 1px solid #f00 } :optional ~ b { display: block }\
          input, select, option, optgroup, fieldset, legend, form { display: block; min-height: 2px }\
          p::before { content: attr(title) '>' } .a::after, b:after { content: open-quote; color: #00f }\
          p::first-line { color: #f0f } div::first-letter { padding: 1px }\
        </style>\
        <meta http-equiv=content-language content=fr>\
        <form id=x><fieldset disabled><legend><input type=radio name=r checked></legend>\
        <input type=checkbox checked><span>s</span></fieldset>\
        <select><option>1</option><optgroup disabled><option selected>2</option></optgroup>\
        <option>3</option></select><input type=radio name=r checked><b>b</b></form>\
        <div lang=de-CH><p>x <a href=#>link</a></p><input type=radio name=r form=x checked required></div>\
        <form id=y><input type=radio name=r><span>t</span></form>\
        <p title=t class=a>quoted <q>words</q></p>";

/// A page of generated boxes (M16) of each display, with quotes
/// whose marks depend on what comes before them, on the classes the
/// mutator sets.
const GENERATED_PAGE: &str = "<style>\
          body { margin: 4px; font-size: 10px } q { quotes: '<' '>' '{' '}' }\
          .a::before { content: open-quote 'A'; display: block; height: 3px; background-color: #f00 }\
          .b::after { content: close-quote attr(title); display: inline-block; padding: 1px }\
          .c::before { content: 'C'; float: left; width: 5px; height: 5px; background-color: #0f0 }\
          .c::after { content: 'X'; position: absolute; top: 2px; right: 3px }\
          div::after { content: ''; display: table; clear: both }\
          td::before { content: no-open-quote 'T'; display: table-cell; width: 4px }\
          p::before { content: 'O'; display: block; overflow: hidden; height: 4px }\
          .a::first-letter { font-size: 14px; color: #00f } div::first-letter { padding: 1px }\
          td::first-letter { float: left; font-size: 20px }\
          .a::first-line { font-size: 12px; background-color: #ff0 } p::first-line { color: #f0f }\
        </style>\
        <div class=a><p class=b title=t>one <q>two <q>three</q></q></p></div>\
        <p class='b c' title=u><span class=c>x</span> y</p>\
        <div><div class=c>z</div></div>\
        <table><tr><td class=a>cell <q>q</q></td></tr></table>\
        <div class=c style='position: relative'>abs <q>r</q></div>";

/// A page of transformed and translucent boxes (M19), whose classes
/// and `style` attributes the mutator changes from one transform or
/// opacity to another, which keeps the layout (M22.4): blocks, a
/// pseudo-element, a table's wrapper, an inline-block, a box near a
/// scroll container's bottom and one at the document's, and a fixed
/// box.
const TRANSFORMED_PAGE: &str = "<style>\
          body { margin: 4px; font-size: 10px }\
          div { rotate: 0deg } p { opacity: 0.9 }\
          .a { rotate: 20deg; opacity: 0.6 }\
          .b { translate: 3px 12px; scale: 1.5 }\
          .c { transform: skewX(10deg) translateY(-4px); opacity: 0.3 }\
          p.a::before { content: 'A'; display: inline-block; rotate: 45deg }\
          p.b::after { content: 'B'; display: block; translate: 0 6px; opacity: 0.5 }\
          .s { overflow: auto; height: 30px }\
          .f { position: fixed; bottom: 0; right: 0; width: 10px; height: 10px; background-color: #f80 }\
        </style>\
        <div class=a><p>one <b>two</b></p><p class=b>three</p></div>\
        <div class=s><p>scroll</p><div class=b>moved</div></div>\
        <table class=c><tr><td>1</td><td>2</td></tr></table>\
        <span class=a style='display: inline-block'>ib</span>\
        <div class='f a'></div><div class=c>last</div>";

#[test]
fn after_random_mutations_the_engine_shows_what_a_fresh_engine_shows() {
    // Seeded runs of random mutations, each compared after every
    // step with a fresh engine's full pass over the document as it
    // stands (M13's differential check): what the engine restyles
    // and lays out again, and what it keeps, must come to what a
    // full pass computes.
    let mut fresh = test_engine();
    for (name, page) in [
        ("first", DIFFERENTIAL_PAGE),
        ("nested", NESTED_PAGE),
        ("forms", FORMS_PAGE),
        ("generated", GENERATED_PAGE),
        ("transformed", TRANSFORMED_PAGE),
    ] {
        let (mut changed, mut reused, mut kept) = (0, 0, 0);
        for seed in 1..=8 {
            let run = mutate_and_compare(&mut fresh, name, page, seed);
            changed += run.0;
            reused += run.1;
            kept += run.2;
        }
        // Enough of the steps did something, over all the runs.
        assert!(
            changed >= 8 * 15,
            "{name} page: only {changed} steps changed anything"
        );
        // The layout cache was put to use, and so was a layout kept
        // through changes that reached nothing it reads (M22.4).
        assert!(reused > 0, "{name} page: no box reused");
        assert!(kept > 0, "{name} page: no layout kept");
    }
}

/// Fifty random mutations of `page` from `seed`, each followed by
/// the differential check against `fresh`; returns how many changed
/// anything, how many boxes the layouts reused and how many restyles
/// kept the layout.
fn mutate_and_compare(fresh: &mut Engine, name: &str, page: &str, seed: u64) -> (usize, u64, u64) {
    let mut engine = test_engine();
    engine.load_document(page);
    let mut mutator = differential::Mutator::new(engine.document());
    let mut rng = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let mut changed = 0;
    for step in 0..50 {
        // xorshift64: a sequence a failing seed replays.
        let script: Vec<u8> = (0..6)
            .map(|_| {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                (rng >> 32) as u8
            })
            .collect();
        engine.mutate(|document| mutator.step(document, &mut script.as_slice()));
        changed += usize::from(engine.needs_frame());
        if step % 10 == 5 {
            engine.set_scroll(step as f32 * 2.0);
        }
        if let Err(difference) = differential::compare_with_fresh(&mut engine, fresh, 160, 120) {
            panic!("{name} page, seed {seed}, step {step}: {difference}");
        }
    }
    (changed, engine.boxes_reused(), engine.layouts_kept())
}

#[test]
fn a_colour_changed_on_an_element_reaches_its_children_as_they_read_it() {
    // G254: an element's children are restyled for a change of it
    // only when they can read it, what they inherit or an explicit
    // `inherit`: each colour below set on a card after the first
    // frame, its children drawn as a fresh engine draws them; the
    // card's `color`, which they inherit, among them.
    for (property, value) in [
        ("color", "#00f"),
        ("background-color", "#0f0"),
        ("border-color", "#f0f"),
        ("outline-color", "#0ff"),
        ("text-decoration-color", "#f80"),
        ("box-shadow", "4px 4px 0 #08f"),
        ("caret-color", "#808"),
        ("fill", "#f00"),
        ("stroke", "#0a0"),
    ] {
        let page = "<style>.card { border: 4px solid #000; outline: 3px solid #000; \
                 text-decoration: underline; padding: 6px; margin: 8px; } \
                 .own { border: 3px solid; border-color: inherit }</style>\
                 <div class=card><h2>Heading</h2><p class=own>Text</p>\
                 <svg width=40 height=20><rect width=40 height=20 stroke-width=3></rect></svg>\
                 </div>";
        let mut engine = test_engine();
        let mut fresh = test_engine();
        engine.load_document(page);
        engine.frame(320, 200);
        // Its `style` attribute, which restyles the card alone, its
        // children as they read the change.
        engine.mutate(|document| {
            let root = document.root();
            let card = document
                .subtree(root)
                .find(|&node| document.attr(node, "class") == Some("card"))
                .expect("the card");
            document
                .set_attribute(card, "style", &format!("{property}: {value}"))
                .expect("set");
        });
        if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 320, 200)
        {
            panic!("{property}: {difference}");
        }
    }
}

#[test]
fn an_animated_border_colour_restyles_the_card_alone_each_frame() {
    // G254: a border's colour no child inherits: each frame of its
    // animation restyles the card, not its two children as well.
    let page = "<style>@keyframes b { from { border-color: #f00 } to { border-color: #00f } } \
             .card { border: 4px solid; animation: b 1s linear infinite }</style>\
             <div class=card><h2>Heading</h2><p>Text</p></div>";
    let mut engine = test_engine();
    engine.load_document(page);
    let mut restyled = Vec::new();
    for frame in 0..6u64 {
        let before = engine.restyled_elements();
        engine.frame_at(320, 200, FrameTime::at(Duration::from_millis(50 * frame)));
        restyled.push(engine.restyled_elements() - before);
    }
    assert!(restyled[2..].iter().all(|&n| n == 1), "{restyled:?}");
}

#[test]
fn a_container_made_after_the_first_frame_is_measured_and_queried() {
    // G247: a page with no container measures none, until one is
    // made; then its size queries and units answer as a fresh
    // engine's, and the page's styles keep knowing it has one.
    let page = "<style>#c > p { color: #f00 }                     @container (min-width: 100px) { #c > p { color: #00f; width: 50cqw } }                    </style><div id=c><p>text</p></div>";
    let mut engine = test_engine();
    let mut fresh = test_engine();
    engine.load_document(page);
    engine.frame(320, 120);
    assert!(!engine.cached_styles().has_containers);
    engine.mutate(|document| {
        let root = document.root();
        let c = document
            .subtree(root)
            .find(|&node| document.attr(node, "id") == Some("c"))
            .expect("the container");
        document
            .set_attribute(c, "style", "container-type: inline-size")
            .expect("set");
    });
    if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 320, 120) {
        panic!("{difference}");
    }
    assert!(engine.cached_styles().has_containers);
    // The query holds of the container measured: blue.
    let document = engine.document().clone();
    let p = document
        .subtree(document.root())
        .find(|&node| document.tag(node) == Some("p"))
        .expect("the paragraph");
    let style = engine.styles().get(p).expect("styled").clone();
    assert_eq!(
        style.color,
        style::computed::Color::rgb8(0, 0, 255),
        "the query holds"
    );
}

/// A page's colours as its scripts say them: a frame, `first` run as a
/// task, a frame, then `second` run as a task of its own, each
/// logging with `say(element)`, the element's computed colour. What
/// a script's flush answers after each kind of sheet change (the
/// site sweep's flush from the frame's styles must not miss one).
fn flushed_colours(page: &str, first: &str, second: &str) -> Vec<String> {
    flushed(page, first, second).0
}

/// [`flushed_colours`] whose second run's flush starts from the
/// frame's styles, as one whose changes the journal carries does: the
/// test is of that path, not of a whole cascade.
fn flushed_from_frame(page: &str, first: &str, second: &str) -> Vec<String> {
    let (said, from_frame) = flushed(page, first, second);
    assert!(from_frame > 0, "the second run cascaded whole: {said:?}");
    said
}

/// What the two runs said, and how many of the second's flushes
/// started from the frame's styles.
fn flushed(page: &str, first: &str, second: &str) -> (Vec<String>, u64) {
    let mut engine = test_engine();
    engine.set_scripting(true);
    let say = "function say(e) { console.log(getComputedStyle(e).color); }";
    engine.load_document(page);
    engine.frame(200, 100);
    differential::run_script(&mut engine, &format!("{say} {first}"));
    engine.frame(200, 100);
    let before = engine.shown.scripts.flushes_from_frame();
    differential::run_script(&mut engine, &format!("{say} {second}"));
    let from_frame = engine.shown.scripts.flushes_from_frame() - before;
    let said = engine
        .take_console()
        .into_iter()
        .map(|entry| entry.text)
        .collect();
    (said, from_frame)
}

const RED: &str = "rgb(255, 0, 0)";
const GREEN: &str = "rgb(0, 128, 0)";
const BLUE: &str = "rgb(0, 0, 255)";

#[test]
fn a_flush_sees_a_style_put_in_or_taken_out_of_a_shadow_tree() {
    let said = flushed_colours(
        "<div id=h></div>",
        "var r = h.attachShadow({mode: 'open'}); r.innerHTML = '<p>x</p>';\
             var p = r.querySelector('p'); say(p);\
             var s = document.createElement('style'); s.textContent = 'p { color: green }';\
             r.appendChild(s); say(p);",
        "var r = h.shadowRoot, p = r.querySelector('p'); say(p);\
             r.querySelector('style').remove(); say(p);",
    );
    assert_eq!(said, ["rgb(0, 0, 0)", GREEN, GREEN, "rgb(0, 0, 0)"]);
}

#[test]
fn a_flush_resolves_shadow_tree_urls_at_the_base_url_now() {
    // One text in two shadow trees, kept parsed once; the `<base>`
    // changed, the flush is a whole cascade's. A URL computes as
    // written, as a document `<style>`'s does, and is resolved against
    // the base when the image is fetched.
    let tree = "attachShadow({mode: 'open'}).innerHTML =\
                    '<style>p { background-image: url(i.png) }</style><p>x</p>';";
    let show = "[h, k].forEach(function (e) {\
                    console.log(getComputedStyle(e.shadowRoot.querySelector('p'))\
                    .backgroundImage); });";
    let said = flushed_colours(
        "<base href='http://a.test/one/'><div id=h></div><div id=k></div>",
        &format!("h.{tree} k.{tree} {show}"),
        &format!("document.querySelector('base').href = 'http://a.test/two/'; {show}"),
    );
    let written = "url(\"i.png\")";
    assert_eq!(said, [written; 4]);
}

#[test]
fn a_flush_sees_a_shadow_trees_style_text_changed() {
    let said = flushed_colours(
        "<div id=h></div>",
        "var r = h.attachShadow({mode: 'open'});\
             r.innerHTML = '<style>p { color: red }</style><p>x</p>';\
             var p = r.querySelector('p'); say(p);\
             r.querySelector('style').textContent = 'p { color: green }'; say(p);",
        "var r = h.shadowRoot, p = r.querySelector('p');\
             r.querySelector('style').textContent = 'p { color: blue }'; say(p);",
    );
    assert_eq!(said, [RED, GREEN, BLUE]);
}

#[test]
fn a_flush_sees_a_shadow_tree_attached_to_a_host_it_answered() {
    let said = flushed_colours(
        // No document rule for the hosts: one would win over `:host`.
        "<div id=h>x</div><div id=k>y</div>",
        "say(h); var r = h.attachShadow({mode: 'open'});\
             r.innerHTML = '<style>:host { color: green }</style><slot></slot>'; say(h);",
        "say(k); var r = k.attachShadow({mode: 'open'});\
             r.innerHTML = '<style>:host { color: blue }</style>'; say(k);",
    );
    assert_eq!(said, ["rgb(0, 0, 0)", GREEN, "rgb(0, 0, 0)", BLUE]);
}

#[test]
fn a_flush_sees_sheets_adopted() {
    let said = flushed_colours(
        "<div id=h></div><p id=d>z</p>",
        "var r = h.attachShadow({mode: 'open'}); r.innerHTML = '<p>x</p>';\
             var p = r.querySelector('p'); say(p);\
             var g = new CSSStyleSheet(); g.replaceSync('p { color: green }');\
             r.adoptedStyleSheets = [g]; say(p);",
        "say(d); var b = new CSSStyleSheet(); b.replaceSync('p { color: blue }');\
             document.adoptedStyleSheets = [b]; say(d);",
    );
    assert_eq!(said, ["rgb(0, 0, 0)", GREEN, "rgb(0, 0, 0)", BLUE]);
}

#[test]
fn a_flush_sees_an_adopted_sheet_replaced_or_edited() {
    let said = flushed_colours(
        "<p id=d>z</p>",
        "var g = new CSSStyleSheet(); g.replaceSync('p { color: red }');\
             document.adoptedStyleSheets = [g]; say(d);\
             g.replaceSync('p { color: green }'); say(d);\
             window.sheet = g;",
        "say(d); sheet.insertRule('p { color: blue }', 1); say(d);",
    );
    assert_eq!(said, [RED, GREEN, GREEN, BLUE]);
}

#[test]
fn a_flush_sees_a_host_taken_out_and_put_back() {
    // No sheet changes: the host's colour is where it stands, which its
    // shadow tree's paragraph inherits; moved, a flush built on the
    // frame's styles restyles it by the journal.
    let said = flushed_from_frame(
        "<style>.in > div { color: red } #other > div { color: blue }</style>\
             <div class=in id=box></div><div id=other></div>",
        "var h = document.createElement('div'); box.appendChild(h);\
             h.attachShadow({mode: 'open'}).innerHTML = '<p>x</p>';\
             say(h.shadowRoot.querySelector('p')); window.host = h;",
        "host.remove(); other.appendChild(host);\
             say(host.shadowRoot.querySelector('p'));",
    );
    assert_eq!(said, [RED, BLUE]);
}

// The inputs of the cascade a run's flush from the frame's styles
// must see (G46's audit, `DocumentHost::styles_now`): each changed in
// the second run, after a frame, and read at its first ask. A debug
// build checks each flush against a whole cascade as well.

#[test]
fn a_flush_sees_focus_given_by_a_script() {
    let said = flushed_from_frame(
        "<style>input { color: red } input:focus { color: green }\
             form:focus-within { color: blue }</style><form id=f><input id=i></form>",
        "say(i);",
        "i.focus(); say(i); say(f);",
    );
    assert_eq!(said, [RED, GREEN, BLUE]);
}

#[test]
fn a_flush_sees_checked_and_indeterminate_set_by_property() {
    let said = flushed_from_frame(
        "<style>input { color: red } input:checked { color: green }\
             input:indeterminate { color: blue }</style>\
             <input type=checkbox id=c><input type=checkbox id=d>",
        "say(c); say(d);",
        "c.checked = true; d.indeterminate = true; say(c); say(d);",
    );
    assert_eq!(said, [RED, RED, GREEN, BLUE]);
}

#[test]
fn a_flush_sees_a_value_reach_validity_and_the_placeholder() {
    let said = flushed_from_frame(
        "<style>input { color: red } input:placeholder-shown { color: green }\
             form:invalid { color: blue }</style>\
             <form id=f><input id=i required placeholder=x></form>",
        "say(i); say(f);",
        "i.value = 'a'; say(i); say(f);",
    );
    assert_eq!(said, [GREEN, BLUE, RED, "rgb(0, 0, 0)"]);
}

#[test]
fn a_flush_sees_an_element_defined() {
    let said = flushed_from_frame(
        "<style>x-a { color: red } x-a:defined { color: green }</style><x-a id=a></x-a>",
        "say(a);",
        "customElements.define('x-a', class extends HTMLElement {}); say(a);",
    );
    assert_eq!(said, [RED, GREEN]);
}

#[test]
fn a_flush_sees_a_dialog_and_a_popover_opened() {
    let said = flushed_from_frame(
        "<style>dialog, div { color: red } dialog:modal { color: green }\
             div:popover-open { color: blue }</style>\
             <dialog id=d>x</dialog><div popover id=p>y</div>",
        "say(d); say(p);",
        "d.showModal(); p.showPopover(); say(d); say(p);",
    );
    assert_eq!(said, [RED, RED, GREEN, BLUE]);
}

#[test]
fn a_flush_sees_has_and_siblings_reach_what_changed() {
    let said = flushed_from_frame(
        "<style>div { color: red } div:has(> .on) { color: green }\
             .a + p { color: blue } p { color: red }</style>\
             <div id=d><span id=s></span></div><span id=b></span><p id=p>x</p>",
        "say(d); say(p);",
        "s.className = 'on'; b.className = 'a'; say(d); say(p);",
    );
    assert_eq!(said, [RED, RED, GREEN, BLUE]);
}

#[test]
fn a_flush_sees_a_property_registered() {
    let said = flushed_colours(
        "<style>p { color: var(--c) }</style><p id=p>x</p>",
        "say(p);",
        "CSS.registerProperty({ name: '--c', syntax: '<color>', inherits: true,\
             initialValue: 'green' }); say(p);",
    );
    assert_eq!(said, ["rgb(0, 0, 0)", GREEN]);
}

#[test]
fn a_frames_svgs_are_built_under_one_recascade() {
    // The site sweep's reddit: thousands of inline icons, each built
    // under a recascade of its own over the page's sheets at every
    // frame its document changed, held its renderer a second a frame.
    let mut page = String::from("<style>rect { fill: #08f } p { color: #333 }</style>");
    for n in 0..20 {
        page.push_str(&format!(
            "<svg width=10 height=10><rect width={} height=10></rect></svg>",
            n % 10 + 1
        ));
    }
    let mut engine = test_engine();
    engine.load_document(&page);
    engine.frame(300, 200);
    let before = engine.svg_recascades;
    // The root element's font size, which every tree reads (its
    // `rem`s, a change of which cascades the document whole): each
    // built again, all under one recascade.
    engine.mutate(|document| {
        let html = document
            .element_children(document.root())
            .next()
            .expect("the root element");
        document
            .set_attribute(html, "style", "font-size: 20px")
            .expect("set");
    });
    engine.frame(300, 200);
    assert_eq!(engine.svg_recascades - before, 1);
    assert_eq!(engine.shown.svgs.len(), 20);
}

#[test]
fn a_rule_a_script_inserts_reaches_an_animated_element_at_once() {
    // 2c (2026-11-26): the matches an animated element keeps are its
    // sheets', and a script's flush, under sheets a rule was added to,
    // matches it again: `getComputedStyle` reads the new rule.
    let mut engine = test_engine();
    engine.set_scripting(true);
    engine.load_document(
            "<style id=st>@keyframes turn { to { rotate: 360deg } }             #s { width: 40px; height: 40px; animation: turn 1s linear infinite;             color: rgb(0, 0, 255) }</style><div id=s></div>",
        );
    for n in 0..4 {
        frame_at_ms(&mut engine, 16.0 * f64::from(n));
    }
    engine.take_console();
    engine
            .run_classic(
                "const s = document.getElementById('s');                 getComputedStyle(s).color;                 const sheet = document.getElementById('st').sheet;                 sheet.insertRule('#s { color: rgb(255, 0, 0) }', sheet.cssRules.length);                 console.log(getComputedStyle(s).color);",
            )
            .expect("runs");
    let said: Vec<String> = engine
        .take_console()
        .into_iter()
        .map(|entry| entry.text)
        .collect();
    assert_eq!(said, ["rgb(255, 0, 0)"]);
}

#[test]
fn hovering_an_animated_spinner_changes_what_it_matches() {
    // The lead's review of 2c (2026-11-26): an element restyled for its
    // animation alone takes what it matched last, but a state reaching
    // it, `:hover` here, matches it again.
    let mut engine = test_engine();
    engine.load_document(
            "<style>@keyframes turn { to { rotate: 360deg } }             body { margin: 0 }             #s { width: 40px; height: 40px; animation: turn 1s linear infinite;             color: rgb(0, 0, 255) } #s:hover { color: rgb(255, 0, 0) }</style>             <div id=s></div>",
        );
    let s = engine
        .document()
        .subtree(engine.document().root())
        .find(|&n| engine.document().attr(n, "id") == Some("s"))
        .expect("the spinner");
    let color = |engine: &mut Engine| engine.cached_styles().get(s).expect("styled").color;
    for n in 0..4 {
        frame_at_ms(&mut engine, 16.0 * f64::from(n));
    }
    let away = color(&mut engine);
    engine.pointer_move(20.0, 20.0);
    for n in 4..8 {
        frame_at_ms(&mut engine, 16.0 * f64::from(n));
    }
    let hovered = color(&mut engine);
    assert_ne!(hovered, away, "hovered, it matches `:hover`");
    engine.pointer_move(150.0, 80.0);
    for n in 8..12 {
        frame_at_ms(&mut engine, 16.0 * f64::from(n));
    }
    assert_eq!(color(&mut engine), away, "left, it matches no more");
}

/// What an IntersectionObserver of `#t` says, the element carried up
/// into the viewport from below it by `moved`'s animated transform,
/// the page's overflow the same throughout (no layout runs again), over
/// the first 600 ms of frames.
fn intersections_as_carried_in(moved: &str) -> Vec<String> {
    let mut engine = test_engine();
    engine.set_scripting(true);
    engine.load_document(&format!(
            "<style>@keyframes in {{ to {{ transform: translateY(-100px) }} }}             body {{ margin: 0; height: 3000px }} #w {{ position: absolute; top: 150px }}             #t {{ width: 20px; height: 20px }}             {moved} {{ animation: in 1s linear forwards }}</style>             <div id=w><div id=t></div></div>"
        ));
    crate::differential::run_script(
        &mut engine,
        "new IntersectionObserver(es => { for (const e of es) console.log(String(e.isIntersecting)); })             .observe(document.getElementById('t'));",
    );
    engine.take_console();
    for n in 0..38 {
        frame_at_ms(&mut engine, 16.0 * f64::from(n));
        engine.run_tasks();
    }
    engine
        .take_console()
        .into_iter()
        .map(|entry| entry.text)
        .collect()
}

#[test]
fn an_animated_transform_carrying_a_target_across_a_threshold_reaches_its_observer() {
    // The lead's review of 2c (2026-11-26): the observers are measured
    // again when a transform patched onto a target, or onto an element
    // around it, could have carried it across a threshold.
    assert_eq!(intersections_as_carried_in("#t"), ["false", "true"]);
    assert_eq!(intersections_as_carried_in("#w"), ["false", "true"]);
}

#[test]
fn a_spinner_elsewhere_leaves_the_observers_unmeasured() {
    // 2c (2026-11-26): plex's observed placeholders were measured, a walk
    // of the whole page, at each frame of a spinner none of them is in.
    let mut engine = test_engine();
    engine.set_scripting(true);
    engine.load_document(
            "<style>@keyframes turn { to { transform: rotate(360deg) } }             body { margin: 0 } #s { width: 20px; height: 20px; animation: turn 1s linear infinite }             #o { width: 20px; height: 20px }</style>             <div id=s></div><div id=o></div>",
        );
    crate::differential::run_script(
        &mut engine,
        "window.seen = 0; new IntersectionObserver(() => { seen++; }).observe(document.getElementById('o'));             new ResizeObserver(() => { seen++; }).observe(document.getElementById('o'));             requestAnimationFrame(() => console.log('framed'));",
    );
    for n in 0..4 {
        frame_at_ms(&mut engine, 16.0 * f64::from(n));
        engine.run_tasks();
    }
    let walks = engine.walks.0;
    for n in 4..14 {
        frame_at_ms(&mut engine, 16.0 * f64::from(n));
        engine.run_tasks();
    }
    // The observers were met once, at their first frame.
    crate::differential::run_script(&mut engine, "console.log(String(seen));");
    let said: Vec<String> = engine.take_console().into_iter().map(|e| e.text).collect();
    assert_eq!(said, ["framed", "2"], "both observers delivered once");
    // The spinner's own check that it is out of view walks once a
    // frame at most; the observers no more.
    assert!(
        engine.walks.0 - walks <= 10,
        "{} walks in 10 frames",
        engine.walks.0 - walks
    );
}

#[test]
fn a_page_static_once_loaded_draws_no_frame_in_ten_seconds() {
    // 2b (2026-11-26): ddg and youtube drew 30 to 60 frames a second
    // for nothing, left alone; a page whose animations, held by its
    // scripts, have finished wants no frame at all.
    let mut engine = test_engine();
    engine.set_scripting(true);
    engine.load_document(
            "<style>@keyframes fade { to { opacity: 0.5 } } body { margin: 0 }             #c { width: 20px; height: 20px; animation: fade 100ms forwards }             #s { width: 20px; height: 20px }</style><div id=c></div><div id=s></div>",
        );
    crate::differential::run_script(
        &mut engine,
        "window.held = document.getElementById('s').animate([{ opacity: 1 }, { opacity: 0 }],             { duration: 100, fill: 'forwards' }); window.css = document.getAnimations();",
    );
    let mut ms = 0.0;
    while ms < 400.0 {
        frame_at_ms(&mut engine, ms);
        engine.run_tasks();
        ms += 16.0;
    }
    let mut frames = 0;
    while ms < 10_400.0 {
        if engine.needs_frame() {
            frame_at_ms(&mut engine, ms);
            frames += 1;
        }
        engine.run_tasks();
        ms += 16.0;
    }
    assert_eq!(frames, 0, "frames drawn for nothing");
}

#[test]
fn the_media_queries_are_asked_again_only_when_what_they_answer_from_changed() {
    // 2c (2026-11-26): an animation's frames asked every sheet's media
    // queries again, the medium, the viewport and the sheets the same.
    let mut engine = test_engine();
    engine.load_document(
            "<style>@keyframes slide { to { transform: translateX(50px) } }             @media (min-width: 250px) { p { color: green } }             div { width: 20px; height: 20px; animation: slide 1s linear infinite }</style>             <div></div><p>x</p>",
        );
    for ms in [0.0, 16.0] {
        frame_at_ms(&mut engine, ms);
    }
    let checks = engine.media_checks;
    for n in 2..10 {
        frame_at_ms(&mut engine, 16.0 * f64::from(n));
    }
    assert_eq!(engine.media_checks, checks, "asked again of the same");
    // A wider viewport is asked, and answers otherwise.
    engine.frame_at(300, 100, FrameTime::at(Duration::from_millis(200)));
    assert!(engine.media_checks > checks, "a new viewport is asked");
}

#[test]
fn an_unseen_animations_frame_measures_its_targets_once() {
    // 2c (2026-11-26): the frame before was left unpainted, its
    // targets out of view after its restyle, on this layout: they
    // were out of view before this frame's restyle too, and each
    // measure walks the page's whole paint order.
    let mut engine = test_engine();
    engine.load_document(
            "<style>@keyframes slide { to { transform: translateX(50px) } }             body { margin: 0 } div { width: 20px; height: 20px; background: blue }</style>             <div style='position: absolute; top: 2000px; animation: slide 1s linear infinite'></div>",
        );
    for ms in [0.0, 16.0] {
        frame_at_ms(&mut engine, ms);
    }
    let (walks, unpainted) = (engine.walks.0, engine.frames_unpainted);
    for n in 2..12 {
        frame_at_ms(&mut engine, 16.0 * f64::from(n));
    }
    let frames = engine.frames_unpainted - unpainted;
    assert_eq!(frames, 10, "out of view, not painted");
    assert_eq!(engine.walks.0 - walks, frames, "one walk a frame, not two");
}

#[test]
fn a_points_cursor_and_link_are_found_by_one_walk_until_the_page_moves() {
    // 2c (2026-11-26): a pointer resting over a page asked for its
    // cursor and its link, each through `frame_under` too: four walks
    // of the paint order a frame for one point.
    let mut engine = test_engine();
    engine.load_document(
            "<style>body { margin: 0 } a { display: block; height: 40px }</style>             <a href='https://example.com/one'>one</a><a href='https://example.com/two'>two</a>             <p style='height: 3000px'></p>",
        );
    engine.frame(300, 200);
    let before = engine.walks.1;
    let _ = engine.cursor_at(10.0, 10.0);
    let link = engine
        .link_at(10.0, 10.0)
        .map(|link| link.url().to_string());
    assert_eq!(link.as_deref(), Some("https://example.com/one"));
    assert_eq!(
        engine.walks.1 - before,
        1,
        "one walk for the cursor and the link"
    );
    // The page scrolled under the pointer: walked again, the link
    // under it the next one.
    engine.set_scroll(40.0);
    engine.frame(300, 200);
    let link = engine
        .link_at(10.0, 10.0)
        .map(|link| link.url().to_string());
    assert_eq!(link.as_deref(), Some("https://example.com/two"));
}

#[test]
fn a_frame_whose_animations_are_all_out_of_view_is_not_painted() {
    // The frames the animations alone want, all of whose restyles
    // reach nothing in the viewport, before and after, show the last
    // frame's pixels again: those that reach it are painted.
    let unpainted = |body: &str| {
        let mut engine = test_engine();
        engine.load_document(&format!(
                "<style>@keyframes slide {{ to {{ transform: translateX(50px) }} }}                 @keyframes rise {{ to {{ transform: translateY(-1960px) }} }}                 @keyframes turn {{ to {{ transform: rotate(360deg) }} }}                 body {{ margin: 0 }} div {{ width: 20px; height: 20px; background: blue }}</style>{body}"
            ));
        let mut frames = Vec::new();
        for ms in [0.0, 100.0, 200.0, 300.0] {
            let now = Duration::from_secs_f64(ms / 1000.0);
            frames.push(engine.frame_at(200, 100, FrameTime::at(now)).to_vec());
        }
        (engine.frames_unpainted, frames)
    };
    let far = "position: absolute; top: 2000px";
    let (skipped, frames) = unpainted(&format!(
        "<div style='{far}; animation: slide 1s linear'></div>"
    ));
    assert!(skipped > 0, "a slide far below was painted");
    assert!(frames.windows(2).all(|w| w[0] == w[1]));
    // In view, or its shadow reaching it, or moving into it: painted.
    assert_eq!(
        unpainted("<div style='animation: slide 1s linear'></div>").0,
        0
    );
    assert_eq!(
            unpainted(
                "<div style='position: absolute; top: 130px; box-shadow: 0 -60px 0 red; animation: slide 1s linear'></div>"
            )
            .0,
            0
        );
    // Rising from far below: not painted while out of view, painted
    // once it is in it (at 300 ms, 40 pixels down).
    let (skipped, frames) = unpainted(&format!(
        "<div style='{far}; animation: rise 0.3s linear forwards'></div>"
    ));
    assert_eq!(skipped, 2);
    assert_ne!(frames[3], frames[2], "the risen box was not painted");
    assert_eq!(
            unpainted("<svg width=40 height=40><rect width=20 height=20 fill=blue style='animation: turn 1s linear'></rect></svg>").0,
            0
        );
    // A box fixed to the viewport is where it is in it, however the
    // page scrolls: out of it, not painted; in it, painted. A sticky
    // one in view is painted.
    assert!(
        unpainted("<div style='position: fixed; top: 200px; animation: slide 1s linear'></div>").0
            > 0
    );
    assert_eq!(
        unpainted("<div style='position: fixed; top: 10px; animation: slide 1s linear'></div>").0,
        0
    );
    assert_eq!(
            unpainted("<div style='position: sticky; top: 0; animation: slide 1s linear'></div><p style='height: 3000px'></p>").0,
            0
        );
    // Within a scroll container in view: out of its view, not
    // painted; scrolled into it, painted at each frame after.
    let mut engine = test_engine();
    engine.load_document(
            "<style>@keyframes slide { to { transform: translateX(50px) } }             body { margin: 0 } #s { height: 80px; overflow: auto }             #a { margin-top: 500px; width: 20px; height: 20px; background: blue;             animation: slide 1s linear }</style>             <div id=s><div id=a></div><p style='height: 1000px'></p></div>",
        );
    for ms in [0.0, 100.0, 200.0] {
        frame_at_ms(&mut engine, ms);
    }
    let hidden = engine.frames_unpainted;
    assert!(
        hidden > 0,
        "the box out of its container's view was painted"
    );
    let scroller = engine
        .document()
        .subtree(engine.document().root())
        .find(|&n| engine.document().attr(n, "id") == Some("s"))
        .expect("the scroller");
    engine.set_element_scroll(scroller, 480.0);
    let mut frames = Vec::new();
    for ms in [300.0, 400.0, 500.0] {
        let now = Duration::from_secs_f64(ms / 1000.0);
        frames.push(engine.frame_at(200, 100, FrameTime::at(now)).to_vec());
    }
    assert_eq!(
        engine.frames_unpainted, hidden,
        "a box scrolled into view was not painted"
    );
    assert!(frames.windows(2).all(|w| w[0] != w[1]));
}

#[test]
fn an_svg_built_again_the_same_is_not_drawn_again() {
    // 2026-12-08, GitHub: every outer `<svg>` was built and drawn
    // again whenever anything on the page changed. One built the same
    // keeps its drawing; a change of its own, of the colour it takes
    // from its parent, or of the scale it is drawn at, draws it again.
    let mut engine = test_engine();
    engine.load_document(
            "<div id=host style='color: #f00'><svg width=40 height=40>             <circle id=c cx=20 cy=20 r=15 fill=currentColor></circle></svg></div><p id=p>x</p>",
        );
    engine.frame(200, 100);
    let drawn = engine.svg_draws;
    assert!(drawn >= 1);
    let by_id = |engine: &Engine, id: &str| {
        let document = engine.document();
        document
            .subtree(document.root())
            .find(|&node| document.attr(node, "id") == Some(id))
            .expect("the element")
    };
    // Something else changes: built again, not drawn again.
    let p = by_id(&engine, "p");
    engine.mutate(|document| {
        document.set_attribute(p, "class", "other").expect("set");
    });
    engine.frame(200, 100);
    assert_eq!(
        engine.svg_draws, drawn,
        "drawn again for a change elsewhere"
    );
    // Its own shape changes: drawn again.
    let c = by_id(&engine, "c");
    engine.mutate(|document| {
        document.set_attribute(c, "r", "10").expect("set");
    });
    engine.frame(200, 100);
    assert_eq!(engine.svg_draws, drawn + 1, "its own change");
    // The colour it takes from its parent changes: drawn again.
    let host = by_id(&engine, "host");
    engine.mutate(|document| {
        document
            .set_attribute(host, "style", "color: #00f")
            .expect("set");
    });
    engine.frame(200, 100);
    assert_eq!(engine.svg_draws, drawn + 2, "currentColor");
    // Drawn at another scale (a zoom, or the display's): again.
    engine.set_scale_factor(2.0);
    engine.frame(200, 100);
    assert_eq!(engine.svg_draws, drawn + 3, "the scale");
}

#[test]
fn an_svg_that_read_nothing_that_changed_is_not_built_again() {
    // 2026-12-10, GitHub: every outer `<svg>` was built again at
    // every frame that an animation in one of them changed. One is
    // built again when something it read changed: an element of its
    // own, one its references found or in one, an id it looked up
    // taken or given up, the root element's font size (its `rem`s,
    // the document cascaded whole), the colour it inherits. A tree
    // kept that read a change fails the check of kept trees too
    // (`CHECK_KEPT_SVG_TREES`).
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { font-size: 10px }</style>\
             <svg id=defs width=10 height=10><linearGradient id=g>\
             <stop id=s offset=0 stop-color=#f00></stop></linearGradient></svg>\
             <div id=host style='color: #f00'><svg id=a width=40 height=40>\
             <circle cx=20 cy=20 r=8 fill=url(#g)></circle>\
             <rect width=4 height=4 fill=url(#later)></rect>\
             <rect x=10 width=4 height=4 fill=currentColor></rect>\
             <line x2=2rem y2=2rem stroke=#000></line></svg></div><p id=p>x</p>",
    );
    engine.frame(200, 100);
    let by_id = |engine: &Engine, id: &str| {
        let document = engine.document();
        document
            .subtree(document.root())
            .find(|&node| document.attr(node, "id") == Some(id))
            .expect("the element")
    };
    let step = |engine: &mut Engine, what: &str, built: bool, change: &dyn Fn(&mut Document)| {
        let before = engine.svg_builds;
        engine.mutate(|document| change(document));
        engine.frame(200, 100);
        assert_eq!(engine.svg_builds > before, built, "{what}");
    };
    let p = by_id(&engine, "p");
    step(&mut engine, "a change elsewhere", false, &|d| {
        d.set_attribute(p, "class", "other").expect("set");
    });
    let s = by_id(&engine, "s");
    step(
        &mut engine,
        "a stop of the gradient it fills with",
        true,
        &|d| {
            d.set_attribute(s, "stop-color", "#00f").expect("set");
        },
    );
    let defs = by_id(&engine, "defs");
    step(
        &mut engine,
        "an element taking an id it looked up",
        true,
        &|d| {
            let later = d
                .create_element_ns(
                    dom::Namespace::Svg,
                    "linearGradient",
                    vec![("id".into(), "later".into())],
                )
                .expect("made");
            let stop = d
                .create_element_ns(
                    dom::Namespace::Svg,
                    "stop",
                    vec![("stop-color".into(), "#0f0".into())],
                )
                .expect("made");
            d.append_child(later, stop).expect("appended");
            d.append_child(defs, later).expect("appended");
        },
    );
    let g = by_id(&engine, "g");
    step(
        &mut engine,
        "the id its gradient had, given up",
        true,
        &|d| {
            d.set_attribute(g, "id", "gone").expect("set");
        },
    );
    let html = engine
        .document()
        .element_children(engine.document().root())
        .next()
        .expect("html");
    step(&mut engine, "the root element's font size", true, &|d| {
        d.set_attribute(html, "style", "font-size: 30px")
            .expect("set");
    });
    let host = by_id(&engine, "host");
    step(&mut engine, "the colour it inherits", true, &|d| {
        d.set_attribute(host, "style", "color: #00f").expect("set");
    });
    let later = by_id(&engine, "later");
    step(
        &mut engine,
        "an element its reference found, taken out",
        true,
        &|d| {
            d.remove_child(defs, later).expect("removed");
        },
    );
    step(&mut engine, "nothing it read, again", false, &|d| {
        d.set_attribute(p, "class", "again").expect("set");
    });
}

#[test]
fn svg_trees_kept_are_those_built_again_after_any_change() {
    // Changes picked at random from a seed, each frame checking every
    // tree kept against one built again (`CHECK_KEPT_SVG_TREES`).
    // `MIREL_SVG_SEEDS` sets how many seeds (the 2026-12-10 run:
    // 5000).
    let seeds: u64 = std::env::var("MIREL_SVG_SEEDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(24);
    for seed in 0..seeds {
        svg_trees_seeded(seed);
    }
}

fn svg_trees_seeded(seed: u64) {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut next = move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let mut engine = test_engine();
    engine.load_document(
        "<style>.big { font-size: 20px } svg.k rect { fill: #0a0 }</style>\
             <div id=h1 style='color: #f00'><svg id=a width=60 height=40>\
             <circle id=c cx=20 cy=20 r=8 fill=url(#g1)></circle>\
             <rect id=r1 width=6 height=6 fill=url(#g2)></rect>\
             <use id=u href=#sym x=30></use>\
             <line x2=2rem y2=1em stroke=currentColor></line>\
             <text y=30 font-size=8>a</text></svg></div>\
             <div id=h2><svg id=b width=30 height=30><defs>\
             <linearGradient id=g1><stop id=s1 offset=0 stop-color=#f00></stop>\
             <stop id=s2 offset=1 stop-color=#00f></stop></linearGradient>\
             <symbol id=sym><rect id=r2 width=5 height=5 fill=currentColor></rect></symbol>\
             </defs><rect width=10 height=10 fill=url(#x)></rect></svg></div>\
             <svg id=hidden width=1 height=1><radialGradient id=g2>\
             <stop offset=0 stop-color=#ff0></stop></radialGradient></svg><p id=p>x</p>",
    );
    let (mut width, mut height) = (200u32, 100u32);
    engine.frame(width, height);
    let ids = ["g1", "g2", "sym", "x", "h1"];
    let colours = ["#f00", "#00f", "#0f0", "inherit"];
    for _ in 0..12 {
        let nodes: Vec<NodeId> = {
            let document = engine.document();
            document
                .subtree(document.root())
                .filter(|&n| document.is_element(n))
                .collect()
        };
        let pick = nodes[next(nodes.len())];
        let op = next(11);
        let (a, b) = (next(ids.len()), next(colours.len()));
        let size = 8 + next(30);
        let parent_pick = nodes[next(nodes.len())];
        engine.mutate(|d| {
            let _ = match op {
                0 => d.set_attribute(pick, "style", &format!("color: {}", colours[b])),
                1 => d.set_attribute(pick, "stop-color", colours[b]),
                2 => d.set_attribute(pick, "id", ids[a]),
                3 => d.remove_attribute(pick, "id").map(|_| ()),
                4 => {
                    let made = d.create_element_ns(
                        dom::Namespace::Svg,
                        if b % 2 == 0 {
                            "linearGradient"
                        } else {
                            "symbol"
                        },
                        vec![("id".into(), ids[a].into())],
                    );
                    match made {
                        Ok(made) => {
                            if let Ok(stop) = d.create_element_ns(
                                dom::Namespace::Svg,
                                "stop",
                                vec![("stop-color".into(), colours[b].into())],
                            ) {
                                let _ = d.append_child(made, stop);
                            }
                            let first = d.first_child(parent_pick);
                            d.insert_before(parent_pick, made, first)
                        }
                        Err(e) => Err(e),
                    }
                }
                5 => match d.parent(pick) {
                    Some(parent) if d.element_children(d.root()).next() != Some(pick) => {
                        d.remove_child(parent, pick)
                    }
                    _ => Ok(()),
                },
                6 => {
                    let html = d.element_children(d.root()).next().expect("html");
                    d.set_attribute(html, "style", &format!("font-size: {size}px"))
                }
                7 => d.set_attribute(
                    pick,
                    "fill",
                    ["url(#g1)", "url(#g2)", "url(#x)", "currentColor"][b],
                ),
                8 => d.set_attribute(pick, "class", if b % 2 == 0 { "big" } else { "k" }),
                9 => d.set_attribute(pick, "width", &size.to_string()),
                _ => Ok(()),
            };
        });
        if op == 10 {
            width = 120 + 20 * next(5) as u32;
            height = 80 + 20 * next(3) as u32;
        }
        engine.frame(width, height);
    }
}

/// Whether every outer `<svg>`'s drawing is the pixels its tree
/// drawn whole gives.
fn svg_drawings_are_whole(engine: &Engine) {
    for (node, drawing) in &engine.shown.svgs {
        let Some((raster, _, pixels)) = &drawing.drawn else {
            continue;
        };
        let base = canvas::Matrix::new(
            f64::from(raster.0) / f64::from(drawing.size.0.max(f32::EPSILON)),
            0.0,
            0.0,
            f64::from(raster.1) / f64::from(drawing.size.1.max(f32::EPSILON)),
            0.0,
            0.0,
        );
        let whole = svg_drawn(&drawing.tree, &base, *raster).expect("drawn");
        assert!(
            whole == *pixels,
            "the svg {node:?} drawn is not its tree drawn whole"
        );
    }
}

#[test]
fn an_svg_whose_last_children_change_is_drawn_from_its_first() {
    // 2026-12-10, GitHub: two illustrations drawn whole at every
    // frame, a stroke of 80 ms among them, for eight squares fading
    // in their last group. The drawing as it stood before the first
    // child that changed is kept, and the next drawing whose first
    // children are the same is drawn from it, the rest alone: the
    // pixels the tree drawn whole gives. A change before it, to the
    // root, or to the raster's size draws whole.
    let mut engine = test_engine();
    engine.load_document(
            "<svg id=svg width=400 height=300>\
             <linearGradient id=g gradientUnits=userSpaceOnUse x1=0 y1=0 x2=400 y2=300>\
             <stop offset=0 stop-color=#123></stop><stop offset=1 stop-color=#9ab></stop></linearGradient>\
             <rect id=bg width=400 height=300 fill=url(#g)></rect>\
             <g id=heavy><polyline id=pl points='10,100 390,104 10,108 390,112' fill=none stroke=#f0f stroke-width=6 stroke-dasharray='3 2'></polyline></g>\
             <text x=20 y=280 font-size=20 fill=#fff>Mirel</text>\
             <g id=cells opacity=0.9><rect id=c1 x=20 y=20 width=10 height=10 fill=#23ea57></rect>\
             <rect id=c2 x=300 y=20 width=10 height=10 fill=#23ea57></rect></g></svg><p id=p>x</p>",
        );
    engine.frame(500, 400);
    let by_id = |engine: &Engine, id: &str| {
        let document = engine.document();
        document
            .subtree(document.root())
            .find(|&node| document.attr(node, "id") == Some(id))
            .expect("the element")
    };
    let svg = by_id(&engine, "svg");
    let step = |engine: &mut Engine, what: &str, from: bool, change: &dyn Fn(&mut Document)| {
        let (draws, prefixed) = (engine.svg_draws, engine.svg_prefix_draws);
        engine.mutate(|document| change(document));
        engine.frame(500, 400);
        svg_drawings_are_whole(engine);
        assert_eq!(engine.svg_draws, draws + 1, "{what}: drawn once");
        assert_eq!(
            engine.svg_prefix_draws,
            prefixed + u64::from(from),
            "{what}: from the prefix kept"
        );
    };
    let (c1, c2) = (by_id(&engine, "c1"), by_id(&engine, "c2"));
    step(
        &mut engine,
        "the cells change: drawn whole, the first three kept",
        false,
        &|d| {
            d.set_attribute(c1, "opacity", "0.5").expect("set");
        },
    );
    assert_eq!(
        engine.shown.svgs[&svg]
            .prefix
            .as_ref()
            .map(|kept| kept.prefix.count),
        Some(3)
    );
    step(
        &mut engine,
        "the cells again: from the prefix",
        true,
        &|d| {
            d.set_attribute(c2, "opacity", "0.25").expect("set");
        },
    );
    step(&mut engine, "and again", true, &|d| {
        d.set_attribute(c1, "fill", "#08872b").expect("set");
    });
    let pl = by_id(&engine, "pl");
    step(
        &mut engine,
        "within a child kept: drawn whole",
        false,
        &|d| {
            d.set_attribute(pl, "stroke", "#ff0").expect("set");
        },
    );
    step(
        &mut engine,
        "the cells after it: from the first child kept, the first three kept anew",
        true,
        &|d| {
            d.set_attribute(c1, "opacity", "0.75").expect("set");
        },
    );
    assert_eq!(
        engine.shown.svgs[&svg]
            .prefix
            .as_ref()
            .map(|kept| kept.prefix.count),
        Some(3)
    );
    step(&mut engine, "the cells: from the prefix", true, &|d| {
        d.set_attribute(c2, "opacity", "0.6").expect("set");
    });
    step(&mut engine, "the root's own: drawn whole", false, &|d| {
        d.set_attribute(svg, "viewBox", "0 0 200 150").expect("set");
    });
    // The raster resized: what was kept of it is not drawn from.
    step(&mut engine, "the cells: kept anew", false, &|d| {
        d.set_attribute(c1, "opacity", "0.4").expect("set");
    });
    engine.set_scale_factor(2.0);
    step(
        &mut engine,
        "the cells, the raster resized: drawn whole",
        false,
        &|d| {
            d.set_attribute(c2, "opacity", "0.3").expect("set");
        },
    );
    step(
        &mut engine,
        "the cells: from the prefix kept at the new size",
        true,
        &|d| {
            d.set_attribute(c1, "opacity", "0.2").expect("set");
        },
    );
    // Not drawn from for long: let go.
    let p = by_id(&engine, "p");
    for n in 0..=SVG_PREFIX_FRAMES + 1 {
        engine.mutate(|d| {
            d.set_attribute(p, "class", &format!("c{n}")).expect("set");
        });
        engine.frame(500, 400);
    }
    assert!(
        engine.shown.svgs[&svg].prefix.is_none(),
        "a prefix not drawn from for {SVG_PREFIX_FRAMES} frames is let go"
    );
}

#[test]
fn a_prefix_kept_at_another_raster_is_not_drawn_from() {
    // A drawing's raster resized to as many pixels, another shape
    // (80 by 20, then 40 by 40, its scale turned about): what was
    // kept of it at the first is not drawn from at the second.
    let mut engine = test_engine();
    engine.load_document(
        "<div id=t style='transform: scale(2, 1); transform-origin: 0 0'>\
             <svg id=svg width=40 height=20><rect width=40 height=20 fill=#00f></rect>\
             <g><rect id=c width=5 height=5 fill=#f00></rect></g></svg></div>",
    );
    engine.frame(200, 100);
    let by_id = |engine: &Engine, id: &str| {
        let document = engine.document();
        document
            .subtree(document.root())
            .find(|&node| document.attr(node, "id") == Some(id))
            .expect("the element")
    };
    let (t, c, svg) = (
        by_id(&engine, "t"),
        by_id(&engine, "c"),
        by_id(&engine, "svg"),
    );
    for opacity in ["0.5", "0.25"] {
        engine.mutate(|d| {
            d.set_attribute(c, "opacity", opacity).expect("set");
        });
        engine.frame(200, 100);
    }
    let prefixed = engine.svg_prefix_draws;
    assert!(prefixed > 0, "drawn from the prefix kept");
    let raster = |engine: &Engine| engine.shown.svgs[&svg].drawn.as_ref().map(|d| d.0);
    assert_eq!(raster(&engine), Some((80, 20)));
    engine.mutate(|d| {
        d.set_attribute(t, "style", "transform: scale(1, 2); transform-origin: 0 0")
            .expect("set");
        d.set_attribute(c, "opacity", "0.75").expect("set");
    });
    engine.frame(200, 100);
    assert_eq!(raster(&engine), Some((40, 40)));
    assert_eq!(
        engine.svg_prefix_draws, prefixed,
        "not drawn from the prefix kept at 80 by 20"
    );
    svg_drawings_are_whole(&engine);
}

#[test]
fn the_prefixes_kept_past_their_bound_are_let_go_the_oldest_first() {
    // Three drawings each with a prefix kept; a bound of two lets go
    // of the one least lately drawn from, but never the one just kept.
    let mut page = String::new();
    for n in 0..3 {
        page.push_str(&format!(
            "<svg width=50 height=50><rect width=50 height=50 fill=#00f></rect>\
                 <rect id=c{n} width=5 height=5 fill=#f00></rect></svg>"
        ));
    }
    let mut engine = test_engine();
    engine.load_document(&page);
    engine.frame(300, 100);
    let cells: Vec<NodeId> = {
        let document = engine.document();
        (0..3)
            .map(|n| {
                document
                    .subtree(document.root())
                    .find(|&node| document.attr(node, "id") == Some(&*format!("c{n}")))
                    .expect("the cell")
            })
            .collect()
    };
    for &cell in &cells {
        engine.mutate(|d| {
            d.set_attribute(cell, "opacity", "0.5").expect("set");
        });
        engine.frame(300, 100);
    }
    let kept = |engine: &Engine| -> Vec<NodeId> {
        let mut kept: Vec<NodeId> = engine
            .shown
            .svgs
            .iter()
            .filter(|(_, drawing)| drawing.prefix.is_some())
            .map(|(node, _)| *node)
            .collect();
        kept.sort();
        kept
    };
    assert_eq!(kept(&engine).len(), 3);
    let one = engine
        .shown
        .svgs
        .values()
        .find_map(|drawing| drawing.prefix.as_ref())
        .expect("kept")
        .prefix
        .len();
    let oldest = engine
        .shown
        .svgs
        .iter()
        .filter_map(|(node, drawing)| Some((*node, drawing.prefix.as_ref()?.used)))
        .min_by_key(|(_, used)| *used)
        .expect("kept")
        .0;
    let newest = engine
        .shown
        .svgs
        .iter()
        .filter_map(|(node, drawing)| Some((*node, drawing.prefix.as_ref()?.used)))
        .max_by_key(|(_, used)| *used)
        .expect("kept")
        .0;
    engine.let_go_svg_prefixes(newest, 2 * one);
    let left = kept(&engine);
    assert_eq!(left.len(), 2);
    assert!(!left.contains(&oldest), "the oldest let go");
    engine.let_go_svg_prefixes(newest, 0);
    assert_eq!(
        kept(&engine),
        vec![],
        "past a bound of none, the newest too"
    );
}

#[test]
fn svg_drawings_from_kept_prefixes_are_those_drawn_whole() {
    // Changes picked at random from a seed, each drawing checked
    // against its tree drawn whole (`CHECK_SVG_PREFIXES`, and here).
    // `MIREL_SVG_SEEDS` sets how many seeds (the 2026-12-10 run:
    // 5000).
    let seeds: u64 = std::env::var("MIREL_SVG_SEEDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(16);
    for seed in 0..seeds {
        svg_prefixes_seeded(seed);
    }
}

fn svg_prefixes_seeded(seed: u64) {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5bd1_e995 | 1;
    let mut next = move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let mut engine = test_engine();
    engine.load_document(
            "<svg id=svg width=240 height=160 viewBox='0 0 120 80'>\
             <linearGradient id=g><stop offset=0 stop-color=#f00></stop><stop offset=1 stop-color=#00f></stop></linearGradient>\
             <rect id=bg width=120 height=80 fill=#eee></rect>\
             <symbol id=s><rect id=a width=6 height=6 fill=#0a0></rect><circle id=b cx=3 cy=3 r=2 fill=url(#g)></circle></symbol>\
             <use id=u1 href=#s x=10 y=10></use><use id=u2 href=#s x=90 y=60 transform='rotate(20 90 60)'></use>\
             <g id=g1 opacity=0.7><rect id=c x=40 y=20 width=20 height=10 fill=#08f></rect>\
             <polyline id=d points='30,50 50,52 30,54' fill=none stroke=#f0f stroke-width=3></polyline></g>\
             <g id=g2 transform='translate(70 10) scale(1.5)'><path id=e d='M 0 0 L 10 4 L 0 8' stroke=#000 stroke-width=1 fill=none></path>\
             <text id=f x=0 y=20 font-size=8>ab</text></g>\
             <g id=g3><rect id=h x=100 y=5 width=8 height=8 fill=#23ea57></rect></g></svg>",
        );
    engine.frame(300, 200);
    // The last group's changes most often: a drawing changing at its
    // end, as GitHub's.
    let names = [
        "h", "h", "h", "g3", "a", "b", "c", "d", "e", "f", "bg", "g1", "g2", "u1", "u2", "svg",
    ];
    let values: [(&str, &[&str]); 12] = [
        ("opacity", &["1", "0.5", "0", "0.25"]),
        ("fill", &["#f00", "url(#g)", "none", "#123456"]),
        ("stroke", &["#000", "#0ff", "none", "url(#g)"]),
        ("stroke-width", &["1", "4", "0.5", "9"]),
        ("stroke-linejoin", &["miter", "round", "bevel", "miter"]),
        ("x", &["0", "5", "33.5", "100"]),
        ("width", &["1", "6", "20", "40"]),
        (
            "transform",
            &["", "rotate(10)", "translate(3 2)", "scale(2)"],
        ),
        (
            "vector-effect",
            &["none", "non-scaling-stroke", "none", "none"],
        ),
        ("href", &["#s", "#a", "#b", "#c"]),
        (
            "viewBox",
            &["0 0 120 80", "0 0 60 40", "10 10 100 60", "0 0 120 80"],
        ),
        ("display", &["inline", "none", "inline", "inline"]),
    ];
    for _ in 0..12 {
        let name = names[next(names.len())];
        let (attribute, options) = values[next(values.len())];
        let value = options[next(options.len())];
        let document = engine.document();
        let node = document
            .subtree(document.root())
            .find(|&n| document.attr(n, "id") == Some(name))
            .expect("the element");
        engine.mutate(|d| {
            let _ = d.set_attribute(node, attribute, value);
        });
        if next(8) == 0 {
            engine.set_scale_factor([1.0, 1.5, 2.0][next(3)]);
        }
        engine.frame(300, 200);
        svg_drawings_are_whole(&engine);
    }
}

#[test]
fn an_svg_drawn_again_the_same_is_not_drawn_again_on_the_frame() {
    // The site sweep's reddit: a spinner's circles turned at every
    // frame inside an icon that showed none of them, and the raster
    // drew most of the page again each time. A circle that shows is
    // drawn again where it is.
    let page = |stroke: &str| {
        format!(
            "<style>@keyframes spin {{ to {{ transform: rotate(360deg) }} }}                 circle {{ animation: spin 1s linear infinite; fill: none; stroke: {stroke} }}</style>                 <div style='opacity: 0.5'><p>text</p>                 <svg width=16 height=16><circle cx=8 cy=8 r=6 stroke-dasharray='4 4'></circle></svg></div>"
        )
    };
    let redrawn_at = |stroke: &str| {
        let mut engine = test_engine();
        engine.load_document(&page(stroke));
        for ms in [0.0, 100.0, 200.0] {
            frame_at_ms(&mut engine, ms);
        }
        engine.redrawn().clone()
    };
    assert_eq!(redrawn_at("none"), render::Redrawn::Rects(Vec::new()));
    assert_ne!(redrawn_at("blue"), render::Redrawn::Rects(Vec::new()));
}

#[test]
fn snapping_made_after_the_first_frame_snaps_as_a_fresh_engine_would() {
    // G247: a page where nothing snaps looks for no snap container,
    // until an element snaps or starts at a target; then its scroll
    // containers rest where a fresh engine's do, and the page's
    // styles keep knowing it.
    for (change, scrolled) in [
        // A scroll container made to snap, scrolled between two of
        // its areas: it rests on the nearer.
        ("scroll-snap-type: y mandatory", 70.0),
        // The same, snapping smoothly: a fresh engine moves only
        // where it goes at the frame it is compared at, so its pixels
        // are the engine's; where they rest is compared (G252).
        (
            "scroll-snap-type: y mandatory; scroll-behavior: smooth",
            70.0,
        ),
        // One of its boxes made the target it starts scrolled to.
        ("scroll-initial-target: nearest", 0.0),
    ] {
        let page = "<div id=s style='height: 100px; overflow: auto'>                        <div id=a style='height: 60px; scroll-snap-align: start'></div>                        <div id=b style='height: 60px; scroll-snap-align: start'></div>                        <div id=c style='height: 60px; scroll-snap-align: start; background: #00f'></div>                        <div style='height: 300px'></div></div>";
        let mut engine = test_engine();
        let mut fresh = test_engine();
        engine.load_document(page);
        engine.frame(320, 120);
        assert!(!engine.cached_styles().has_snaps, "{change}");
        let by_id = |engine: &Engine, id: &str| {
            let document = engine.document();
            document
                .subtree(document.root())
                .find(|&node| document.attr(node, "id") == Some(id))
                .expect("the element")
        };
        let s = by_id(&engine, "s");
        if scrolled > 0.0 {
            engine.set_element_scroll(s, scrolled);
            engine.frame(320, 120);
        }
        let (target, style) = if change.starts_with("scroll-snap-type") {
            (s, format!("height: 100px; overflow: auto; {change}"))
        } else {
            (
                by_id(&engine, "c"),
                format!("height: 60px; scroll-snap-align: start; background: #00f; {change}"),
            )
        };
        engine.mutate(|document| {
            document
                .set_attribute(target, "style", &style)
                .expect("set");
        });
        if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 320, 120)
        {
            panic!("{change}: {difference}");
        }
        assert!(engine.cached_styles().has_snaps, "{change}");
        // It snapped: to the second box's start, or the third's; a
        // smooth snap is on its way there.
        let want = if scrolled > 0.0 { 60.0 } else { 120.0 };
        assert_eq!(engine.element_scroll_target(s), want, "{change}");
        if !change.contains("smooth") {
            assert_eq!(engine.element_scroll(s), want, "{change}");
        }
    }
}

#[test]
fn a_turned_group_under_a_translucent_one_keeps_its_pixels_as_the_group_grows() {
    // CI's mutation fuzzing: text added to a translucent root moved
    // the scratch its turned, translucent body was resampled into,
    // and the pixels the text did not touch, kept from the frame
    // before, came a level apart from a fresh engine's.
    let page = "<html style='translate: 0 -8px; opacity: 0.2'>                    <body style='rotate: 30deg; opacity: 0.5'><fieldset></fieldset></body></html>";
    let mut engine = test_engine();
    let mut fresh = test_engine();
    engine.load_document(page);
    engine.frame(64, 48);
    engine.mutate(|document| {
        let html = document
            .children(document.root())
            .find(|&node| document.tag(node) == Some("html"))
            .expect("an html element");
        let text = document
            .create_text("div { padding: 3px }")
            .expect("a text node");
        document.append_child(html, text).expect("appended");
    });
    if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 64, 48) {
        panic!("{difference}");
    }
}

#[test]
fn the_document_is_a_layer_of_tiles_that_a_scroll_composites() {
    // M19.4: the document's content is a layer of tiles kept from
    // frame to frame; a scroll composites them, drawing nothing
    // into them while the rows it shows are held, and the frame is
    // what a fresh engine draws at that offset. The offset drawn is
    // a whole pixel: a fraction is rounded, for painting and hit
    // testing alike.
    // The paragraphs are all within the margin at the top, and the
    // tall box after them has no pixels of its own, so a scroll
    // lists the same items.
    let page = "<style>body { margin: 0 } p { margin: 0; height: 30px }
                           .r { background-color: #f00 } .tall { height: 2000px }</style>\
                    <p>one</p><p class=r id=r>two</p><p>three</p><p>four</p><p>five</p>\
                    <div class=tall></div>";
    let mut engine = test_engine();
    engine.load_document(page);
    engine.frame(200, 100);
    let layers = engine.layers();
    assert!(
        layers.iter().any(|l| l.key == paint::GroupKey::Document(0)
            && l.reason == paint::LayerReason::Scrolled
            && l.tiles >= 1),
        "{layers:?}"
    );
    assert!(
        engine
            .layered()
            .rasterized
            .iter()
            .any(|(key, _)| *key == paint::GroupKey::Document(0))
    );
    engine.set_scroll(60.0);
    let pixels = engine.frame(200, 100);
    let layered = engine.layered();
    assert!(layered.rasterized.is_empty(), "{layered:?}");
    assert!(layered.composited.contains(&paint::GroupKey::Document(0)));
    let mut fresh = test_engine();
    fresh.load_document(page);
    fresh.frame(200, 100);
    fresh.set_scroll(60.0);
    assert_eq!(pixels, fresh.frame(200, 100), "the composited scroll");
    // Scrolled far past the rows drawn ahead, the rows the viewport
    // shows are drawn now.
    engine.set_scroll(1000.0);
    engine.frame(200, 100);
    assert!(
        engine
            .layered()
            .rasterized
            .iter()
            .any(|(key, tiles)| *key == paint::GroupKey::Document(0) && *tiles >= 1),
        "{:?}",
        engine.layered()
    );
    // A fraction of a pixel is rounded: the frame at 29.6 is the
    // frame at 30, where the red box's top is the viewport's, and
    // the hit test agrees.
    engine.set_scroll(29.6);
    let rounded = engine.frame(200, 100);
    assert_eq!(engine.scroll_y(), 29.6, "the animation keeps its fraction");
    assert_eq!(px(&rounded, 200, 10, 0), [0xff, 0, 0, 0xff]);
    let r = node_by_id(&engine, "r");
    assert_eq!(
        engine.hit_test(10.0, 0.5),
        Some(r),
        "the red box's first row"
    );
    engine.set_scroll(30.0);
    assert_eq!(rounded, engine.frame(200, 100));
}

#[test]
fn will_change_makes_a_layer_that_a_new_transform_composites() {
    // M19.2: a box whose `will-change` names `transform` is a layer
    // under its own key; a new transform on it composites the layer
    // where the matrix puts it, drawing nothing into it, and the
    // frame is what a fresh engine draws. Under a budget of nothing
    // (M19.6) the box is drawn through, the same.
    let page = "<style>body { margin: 0 }
                           .w { will-change: transform; width: 20px; height: 20px;
                                background-color: #00f }</style>\
                    <div class=w id=w></div>";
    let mut engine = test_engine();
    engine.load_document(page);
    let pixels = engine.frame(100, 60);
    assert_eq!(px(&pixels, 100, 10, 10), [0, 0, 0xff, 0xff]);
    let w = node_by_id(&engine, "w");
    let key = paint::GroupKey::Box((w, None));
    let layers = engine.layers();
    assert!(
        layers
            .iter()
            .any(|l| l.key == key && l.reason == paint::LayerReason::WillChange),
        "{layers:?}"
    );
    engine.mutate(|document| {
        document
            .set_attribute(w, "style", "transform: translate(30px, 20px)")
            .expect("an element");
    });
    let pixels = engine.frame(100, 60);
    let layered = engine.layered();
    assert!(
        !layered.rasterized.iter().any(|(k, _)| *k == key),
        "{layered:?}"
    );
    assert!(layered.composited.contains(&key), "{layered:?}");
    assert_eq!(px(&pixels, 100, 40, 30), [0, 0, 0xff, 0xff]);
    assert_eq!(px(&pixels, 100, 10, 10), [0xff, 0xff, 0xff, 0xff]);
    let mut fresh = test_engine();
    fresh.load_document(page);
    fresh.mutate(|document| {
        document
            .set_attribute(w, "style", "transform: translate(30px, 20px)")
            .expect("an element");
    });
    assert_eq!(pixels, fresh.frame(100, 60));
    engine.set_layer_budget(0);
    assert_eq!(engine.frame(100, 60), pixels);
    assert!(engine.layers().is_empty());
    assert_eq!(engine.layer_bytes(), 0);
}

#[test]
fn a_3d_rendering_context_paints_and_hits_by_depth_as_the_reference_browser_does() {
    // M19.5, against the reference browser's answers for the same
    // pages: a 200px grey box with `transform-style: preserve-3d`
    // holding a red 100px box at (20, 20) and a blue one at (60,
    // 60), each positioned. The red box pushed back goes under the
    // grey plane, and the plane is hit where it covers it; brought
    // forward, it covers the blue one. With the plane transparent,
    // the red shows through from behind, but the plane's box is
    // still what is hit. A box turned away with its backface hidden
    // is neither painted nor hit; turned away with it shown, both.
    // Turned by 60 degrees about y with no perspective, the box is
    // half as wide about its centre; under a perspective of 300px
    // from the plane's centre, its near edge grows and its far edge
    // shrinks. A child with `preserve-3d` extends the context, so
    // its pushed-back box goes under the plane too, while one that
    // clips flattens it and keeps the box in its own plane, over
    // the grey.
    let page = |css: &str| {
        format!(
            "<style>body {{ margin: 0 }}
                        .ctx {{ transform-style: preserve-3d; position: absolute; left: 0; top: 0;
                                width: 200px; height: 200px; background-color: #eeeeee }}
                        .mid {{ position: absolute; left: 0; top: 0; width: 200px; height: 200px }}
                        .a {{ position: absolute; left: 20px; top: 20px; width: 100px;
                              height: 100px; background-color: #ff0000 }}
                        .b {{ position: absolute; left: 60px; top: 60px; width: 100px;
                              height: 100px; background-color: #0000ff }}
                        {css}</style>\
                 <div class=ctx id=ctx><div class=mid id=mid><div class=a id=a></div></div>\
                 <div class=b id=b></div></div>"
        )
    };
    let grey = [0xee, 0xee, 0xee, 0xff];
    let red = [0xff, 0, 0, 0xff];
    let blue = [0, 0, 0xff, 0xff];
    let white = [0xff, 0xff, 0xff, 0xff];
    // Each case: the CSS, then (x, y, the colour, the id hit).
    type Check = (usize, usize, [u8; 4], &'static str);
    let cases: [(&str, Vec<Check>); 9] = [
        (
            ".mid { transform-style: preserve-3d } .a { transform: translateZ(-10px) }",
            vec![(30, 30, grey, "mid"), (80, 80, blue, "b")],
        ),
        (
            ".mid { transform-style: preserve-3d } .a { transform: translateZ(10px) }",
            vec![(80, 80, red, "a"), (30, 30, red, "a")],
        ),
        (
            ".mid { transform-style: preserve-3d } .ctx { background-color: transparent }
                 .a { transform: translateZ(-10px) }",
            vec![(30, 30, red, "mid"), (80, 80, blue, "b")],
        ),
        (
            ".mid { transform-style: preserve-3d } .b { display: none }
                 .a { transform: rotateY(180deg); backface-visibility: hidden }",
            vec![(70, 70, grey, "mid")],
        ),
        (
            ".mid { transform-style: preserve-3d } .b { display: none }
                 .a { transform: rotateY(180deg) }",
            vec![(70, 70, red, "a")],
        ),
        (
            ".mid { transform-style: preserve-3d } .b { display: none }
                 .a { transform: rotateY(60deg) }",
            vec![
                (50, 70, red, "a"),
                (40, 70, grey, "mid"),
                (94, 70, red, "a"),
            ],
        ),
        (
            ".mid { transform-style: preserve-3d; perspective: 300px } .b { display: none }
                 .a { transform: rotateY(60deg) }",
            vec![
                (37, 70, red, "a"),
                (34, 70, grey, "mid"),
                (94, 70, red, "a"),
                (97, 70, grey, "mid"),
                (90, 40, red, "a"),
                (90, 20, grey, "mid"),
            ],
        ),
        (
            ".mid { transform-style: preserve-3d } .a { transform: translateZ(-10px) }
                 .b { display: none }",
            vec![(30, 30, grey, "mid"), (150, 150, grey, "mid")],
        ),
        (
            ".mid { overflow: hidden; transform-style: preserve-3d }
                 .a { transform: translateZ(-10px) }",
            vec![(30, 30, red, "a"), (80, 80, blue, "b")],
        ),
    ];
    for (css, checks) in cases {
        let mut engine = test_engine();
        engine.load_document(&page(css));
        let pixels = engine.frame(200, 200);
        for (x, y, colour, id) in checks {
            assert_eq!(px(&pixels, 200, x, y), colour, "{css}: ({x}, {y})");
            let hit = engine.hit_test(x as f32 + 0.5, y as f32 + 0.5);
            assert_eq!(hit, Some(node_by_id(&engine, id)), "{css}: hit ({x}, {y})");
        }
        let mut fresh = test_engine();
        fresh.load_document(&page(css));
        assert_eq!(pixels, fresh.frame(200, 200));
    }
    let _ = white;
}

#[test]
fn matrices_past_any_size_draw_and_hit_without_harm() {
    // M19: transforms whose matrices overflow, a scale of 1e30 in
    // another, a `matrix3d` of values past f32's range, a move and a
    // turn of 1e30, a perspective of 1e-30px, a scale to nothing: a
    // frame is drawn of the viewport's size, the same each time, a
    // point is hit or not, and the layers stay in their budget.
    let page = "<style>body { margin: 0 } div { width: 20px; height: 20px; \
                    background-color: #36c; margin: 4px; }</style>\
                    <div style=\"transform: scale(1e30)\">\
                      <div style=\"transform: scale(1e30); will-change: transform\"></div></div>\
                    <div style=\"transform: matrix3d(1e39, 0, 0, 0, 0, 1e39, 0, 0, 0, 0, 1, 0, \
                      1e39, 1e39, 0, 1)\"></div>\
                    <div style=\"transform: translate(1e30px, -1e30px) rotate(1e30deg)\"></div>\
                    <div style=\"perspective: 1e-30px\"><div style=\"transform: rotateY(89.9deg) \
                      translateZ(1e30px)\"></div></div>\
                    <div style=\"transform: scale(0); opacity: 0.5\"></div>\
                    <div style=\"transform: scale(-1e30, 1e-30) skew(89.99deg)\"></div>\
                    <p style=\"transform: rotate(3deg)\">text after them all</p>";
    let mut engine = test_engine();
    engine.load_document(page);
    let frame = engine.frame(200, 120);
    assert_eq!(frame.len(), 200 * 120 * 4);
    let mut fresh = test_engine();
    fresh.load_document(page);
    assert_eq!(frame, fresh.frame(200, 120));
    for (x, y) in [(0.0, 0.0), (10.0, 10.0), (100.0, 60.0), (199.0, 119.0)] {
        let _ = engine.hit_test(x, y);
    }
    engine.set_scroll(40.0);
    assert_eq!(engine.frame(200, 120).len(), 200 * 120 * 4);
    assert!(engine.layer_bytes() <= render::DEFAULT_LAYER_BUDGET);
}

#[test]
fn ten_thousand_transformed_boxes_are_drawn_in_bounded_time() {
    // M19: a page of ten thousand small boxes, each turned, moved or
    // scaled, some faded: thousands of layers, scratches and groups
    // drawn through in one frame and one scroll, held to a time in
    // the unoptimised build and to the layer budget.
    let mut page = String::from(
        "<style>body { margin: 0 } i { display: inline-block; width: 10px; \
             height: 10px; background-color: #36c }</style><body>",
    );
    for k in 0..10_000 {
        let transform = ["rotate(10deg)", "translate(1px, 1px)", "scale(0.8)"][k % 3];
        let faded = if k % 5 == 0 { "; opacity: 0.5" } else { "" };
        page.push_str(&format!("<i style=\"transform: {transform}{faded}\"></i>"));
    }
    let started = Instant::now();
    let mut engine = test_engine();
    engine.load_document(&page);
    engine.frame(1280, 800);
    engine.set_scroll(400.0);
    engine.frame(1280, 800);
    let took = started.elapsed();
    println!("ten thousand transformed boxes: {took:?}");
    assert!(took.as_secs() < TEN_THOUSAND_SECONDS, "{took:?}");
    assert!(engine.layer_bytes() <= render::DEFAULT_LAYER_BUDGET);
}

/// The time the page of ten thousand transformed boxes may take, in
/// the unoptimised build, which is what the tests run in.
const TEN_THOUSAND_SECONDS: u64 = 20;

/// The left margin of the element `id`, as the engine's styles hold
/// it.
fn margin_left_of(engine: &mut Engine, id: &str) -> f32 {
    let node = node_by_id(engine, id);
    engine.styles().get(node).expect("styled").margin[style::computed::LEFT].resolve(0.0, f32::NAN)
}

/// Draws a frame for the caller's time `ms`.
fn draw_at(engine: &mut Engine, ms: u64) {
    engine.frame_at(200, 100, FrameTime::at(Duration::from_millis(ms)));
}

const SLIDE: &str = "<style>@keyframes s { from { margin-left: 0px } \
                         to { margin-left: 100px } }</style>";

/// Sets the attribute `name` of the element `id` through the engine.
fn set(engine: &mut Engine, id: &str, name: &str, value: &str) {
    let node = node_by_id(engine, id);
    engine.mutate(|document| document.set_attribute(node, name, value).unwrap());
}

#[test]
fn a_transition_runs_on_the_frames_after_a_change_and_waits_out_its_delay() {
    let mut engine = test_engine();
    engine.load_document(
        "<style>#a { margin-left: 0px; transition: margin-left 1s linear 0.5s }
             #a.on { margin-left: 100px }</style><div id=a></div>",
    );
    draw_at(&mut engine, 1000);
    set(&mut engine, "a", "class", "on");
    assert!(engine.needs_frame());
    draw_at(&mut engine, 1100);
    assert_eq!(margin_left_of(&mut engine, "a"), 0.0);
    // In its delay: no frame wanted until it ends.
    assert!(!engine.needs_frame());
    assert_eq!(engine.next_frame_at(), Some(Duration::from_millis(1600)));
    draw_at(&mut engine, 2100);
    assert_eq!(margin_left_of(&mut engine, "a"), 50.0);
    assert!(engine.needs_frame());
    draw_at(&mut engine, 2600);
    assert_eq!(margin_left_of(&mut engine, "a"), 100.0);
    assert!(!engine.needs_frame());
    // A change of the sheets transitions as a change of the document
    // does.
    engine.mutate(|document| {
        let style = document.create_element("style").unwrap();
        let text = document
            .create_text("#a.on { margin-left: 200px }")
            .unwrap();
        document.append_child(style, text).unwrap();
        let body = document
            .subtree(document.root())
            .find(|&n| document.tag(n) == Some("body"))
            .unwrap();
        document.append_child(body, style).unwrap();
    });
    draw_at(&mut engine, 3000);
    assert_eq!(margin_left_of(&mut engine, "a"), 100.0);
    draw_at(&mut engine, 4000);
    assert_eq!(margin_left_of(&mut engine, "a"), 150.0);
}

#[test]
fn finishing_the_transitions_shows_where_they_were_going() {
    // As a script's finish() of each: the next frame ends them, the
    // element showing the value it was going to, and the
    // differential check compares a fresh engine, which has none,
    // with the engine so finished.
    let mut engine = test_engine();
    engine.load_document(
        "<style>#a { margin-left: 0px; transition: margin-left 1s linear 0.5s }
             #a.on { margin-left: 100px }
             #b { transition: margin-left 0.1s linear } #b.on { margin-left: 50px }</style>
             <div id=a></div><div id=b></div>",
    );
    draw_at(&mut engine, 0);
    set(&mut engine, "a", "class", "on");
    draw_at(&mut engine, 100);
    assert_eq!(margin_left_of(&mut engine, "a"), 0.0);
    engine.finish_transitions();
    assert!(engine.needs_frame());
    draw_at(&mut engine, 100);
    assert_eq!(margin_left_of(&mut engine, "a"), 100.0);
    assert!(engine.animations().is_empty());
    assert!(!engine.needs_frame());
    // One started again, back, and the check made in its delay.
    set(&mut engine, "a", "class", "");
    draw_at(&mut engine, 200);
    assert_eq!(engine.animations().len(), 1);
    let mut fresh = test_engine();
    if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 200, 100) {
        panic!("{difference}");
    }
    assert_eq!(margin_left_of(&mut engine, "a"), 0.0);
    // A change no frame has drawn yet, its transition started by the
    // check's first frame: finished all the same, though at 0.7s the
    // time 0.1s before rounds to less than 0.1s before.
    draw_at(&mut engine, 700);
    set(&mut engine, "b", "class", "on");
    if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 200, 100) {
        panic!("{difference}");
    }
    assert_eq!(margin_left_of(&mut engine, "b"), 50.0);
    assert!(engine.animations().is_empty());
}

#[test]
fn the_differential_check_gives_the_snapshot_what_no_markup_holds() {
    // The state M26 adds, none of it in the markup, each part of it
    // drawn: the pointer's hover, the focus and the caret, a value
    // typed, the window's focus, a checkbox's checkedness, and an
    // open list.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 } p:hover { background: #f00 }</style><p>p</p>\
             <input><input type=checkbox><select><option>one<option>two</select>",
    );
    let mut fresh = test_engine();
    let mut check = |engine: &mut Engine, what: &str| {
        if let Err(difference) = differential::compare_with_fresh(engine, &mut fresh, 200, 100) {
            panic!("{what}: {difference}");
        }
    };
    engine.frame(200, 100);
    let p = boxes_of(&engine, "p")[0].clone();
    engine.pointer_move(p.x + 1.0, p.y + 1.0);
    check(&mut engine, "hovered");
    let input = first(&engine, "input");
    engine.focus(Some(input), true, false);
    assert!(engine.insert_text("ab"));
    check(&mut engine, "typed into");
    engine.set_window_focus(false);
    check(&mut engine, "the window's focus lost");
    engine.set_window_focus(true);
    let checkbox = engine
        .document()
        .next_element_sibling(input)
        .expect("the checkbox");
    engine
        .mutate(|document| dom::forms::set_checkedness(document, checkbox, true, true))
        .expect("an input");
    check(&mut engine, "checked");
    let select = first(&engine, "select");
    engine.open_popup(select, false);
    assert_eq!(engine.popup_open(), Some(select));
    check(&mut engine, "the list open");
    // A list whose nodes are not the snapshot's at the same ids: a
    // select made in the slot a freed paragraph left, a generation
    // on.
    engine.close_popup();
    let made = engine
        .mutate(|document| {
            let body = document.parent(select).expect("the body");
            document.remove_child(body, p.node)?;
            document.free(p.node)?;
            let made = document.create_element("select")?;
            let option = document.create_element("option")?;
            let label = document.create_text("three")?;
            document.append_child(option, label)?;
            document.append_child(made, option)?;
            document.append_child(body, made)?;
            Ok::<_, dom::MutationError>(made)
        })
        .expect("a new select");
    engine.frame(200, 100);
    engine.open_popup(made, false);
    assert_eq!(engine.popup_open(), Some(made));
    check(&mut engine, "a list of new nodes open");
}

#[test]
fn an_element_transitioning_out_of_view_is_drawn_and_not_hit() {
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 } div { width: 100px; height: 50px; background: #f00 }
             #a { transition: opacity 1s linear, display 1s allow-discrete }
             #a.gone { display: none; opacity: 0 }</style><div id=a><span>x</span></div>",
    );
    draw_at(&mut engine, 0);
    let a = node_by_id(&engine, "a");
    assert_eq!(engine.hit_test(10.0, 10.0), Some(a));
    set(&mut engine, "a", "class", "gone");
    draw_at(&mut engine, 100);
    draw_at(&mut engine, 600);
    // Drawn half faded, and passed over by the pointer, its text too.
    let frame = engine.frame(200, 100);
    let pixel = px(&frame, 200, 10, 10);
    assert!(pixel[1] > 100 && pixel[1] < 160, "{pixel:?}");
    let hit = engine.hit_test(10.0, 10.0);
    assert!(
        hit.is_none_or(|node| node != a && engine.document().parent(node) != Some(a)),
        "{hit:?}"
    );
    draw_at(&mut engine, 1200);
    assert_eq!(engine.hit_test(10.0, 10.0), None);
}

#[test]
fn a_frame_gives_its_events_and_the_engine_lists_what_runs() {
    let mut engine = test_engine();
    engine.load_document(&format!(
        "{SLIDE}<style>#a {{ animation: s 1s linear }}
             #b {{ margin-left: 0px; transition: margin-left 1s linear }}
             #b.on {{ margin-left: 100px }}</style><div id=a></div><div id=b></div>"
    ));
    // An animation this frame's style made starts at the frame's
    // time, and its events come with the frame's, sampled after the
    // style (M26.11): a script hears them at the next frame's
    // rendering steps, as in the reference browser.
    draw_at(&mut engine, 0);
    let (a, b) = (node_by_id(&engine, "a"), node_by_id(&engine, "b"));
    let events: Vec<(NodeId, EventKind, &str)> = engine
        .animation_events()
        .iter()
        .map(|e| (e.node, e.kind, &*e.name))
        .collect();
    assert_eq!(events, vec![(a, EventKind::AnimationStart, "s")]);
    set(&mut engine, "b", "class", "on");
    draw_at(&mut engine, 100);
    let events: Vec<(NodeId, EventKind)> = engine
        .animation_events()
        .iter()
        .map(|e| (e.node, e.kind))
        .collect();
    // So do a transition's, which starts at the frame's time.
    assert_eq!(
        events,
        vec![
            (b, EventKind::TransitionRun),
            (b, EventKind::TransitionStart)
        ]
    );
    let running = engine.animations();
    assert_eq!(running.len(), 2);
    assert_eq!((running[0].node, &*running[0].name), (a, "s"));
    assert_eq!(running[0].phase, Some(style::animation::Phase::Active));
    assert!((running[0].current_time - 0.1).abs() < 1e-9);
    assert!(running[1].transition && running[1].current_time == 0.0);
    draw_at(&mut engine, 200);
    assert!(engine.animation_events().is_empty());
    // Each frame gives its own.
    draw_at(&mut engine, 300);
    assert!(engine.animation_events().is_empty());
    draw_at(&mut engine, 1100);
    let kinds: Vec<EventKind> = engine.animation_events().iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        vec![EventKind::AnimationEnd, EventKind::TransitionEnd]
    );
    // The transition is gone; the animation stays, finished, while
    // `animation-name` names it.
    let running = engine.animations();
    assert_eq!(running.len(), 1);
    assert_eq!(running[0].phase, Some(style::animation::Phase::After));
}

#[test]
fn an_animation_starts_at_the_first_frame_after_it_is_made_and_runs_on_its_times() {
    let mut engine = test_engine();
    engine.load_document(&format!(
        "{SLIDE}<style>#a {{ animation: s 1s linear }}</style><div id=a></div>"
    ));
    // The timeline begins at the first frame drawn for a time, and
    // the animation, made by that frame's style, starts there.
    draw_at(&mut engine, 5000);
    assert_eq!(margin_left_of(&mut engine, "a"), 0.0);
    assert!(engine.needs_frame(), "it plays");
    draw_at(&mut engine, 5250);
    assert_eq!(margin_left_of(&mut engine, "a"), 25.0);
    // However many frames share the time.
    draw_at(&mut engine, 5500);
    draw_at(&mut engine, 5500);
    assert_eq!(margin_left_of(&mut engine, "a"), 50.0);
    assert_eq!(engine.next_frame_at(), None);
    // Ended, without a fill: the underlying value, and no frame.
    draw_at(&mut engine, 6200);
    assert_eq!(margin_left_of(&mut engine, "a"), 0.0);
    assert!(!engine.needs_frame());
    assert_eq!(engine.next_frame_at(), None);
    // An animation made between frames shows its start until the
    // next frame starts it.
    engine.mutate(|document| {
        let b = document.create_element("div").unwrap();
        document.set_attribute(b, "id", "b").unwrap();
        document
            .set_attribute(b, "style", "animation: s 1s linear")
            .unwrap();
        let body = document
            .subtree(document.root())
            .find(|&n| document.tag(n) == Some("body"))
            .unwrap();
        document.append_child(body, b).unwrap();
    });
    assert_eq!(margin_left_of(&mut engine, "b"), 0.0);
    assert!(engine.needs_frame());
    draw_at(&mut engine, 7000);
    assert_eq!(margin_left_of(&mut engine, "b"), 0.0);
    draw_at(&mut engine, 7100);
    assert_eq!(margin_left_of(&mut engine, "b"), 10.0);
}

#[test]
fn a_delay_asks_for_no_frame_until_it_ends() {
    let mut engine = test_engine();
    engine.load_document(&format!(
        "{SLIDE}<style>#a {{ animation: s 1s linear 2s }}</style><div id=a></div>"
    ));
    draw_at(&mut engine, 1000);
    assert!(
        !engine.needs_frame(),
        "nothing to show before the delay ends"
    );
    assert_eq!(engine.next_frame_at(), Some(Duration::from_millis(3000)));
    draw_at(&mut engine, 2999);
    assert_eq!(margin_left_of(&mut engine, "a"), 0.0);
    draw_at(&mut engine, 3500);
    assert_eq!(margin_left_of(&mut engine, "a"), 50.0);
    assert!(engine.needs_frame());
    // A document shown again finds its timeline where the clock has
    // gone: a new one starts its own.
    engine.load_document(&format!(
        "{SLIDE}<style>#a {{ animation: s 1s linear 2s }}</style><div id=a></div>"
    ));
    draw_at(&mut engine, 9000);
    assert_eq!(engine.next_frame_at(), Some(Duration::from_millis(11000)));
}

#[test]
fn frames_without_a_time_show_each_animation_at_its_start_and_tick_moves_them_on() {
    let mut engine = test_engine();
    engine.load_document(&format!(
        "{SLIDE}<style>#a {{ animation: s 1s linear }} \
             #b {{ animation: s 1s linear -0.5s paused }}</style><div id=a></div><div id=b></div>"
    ));
    for _ in 0..3 {
        engine.frame(200, 100);
    }
    assert_eq!(margin_left_of(&mut engine, "a"), 0.0);
    assert_eq!(margin_left_of(&mut engine, "b"), 50.0);
    // Fifteen ticks are a quarter of a second.
    for _ in 0..15 {
        assert!(engine.tick(), "the animation plays");
    }
    engine.frame(200, 100);
    assert!((margin_left_of(&mut engine, "a") - 25.0).abs() < 1e-3);
    assert_eq!(margin_left_of(&mut engine, "b"), 50.0);
}

#[test]
fn a_frame_restyles_the_animated_elements_alone_and_a_moved_one_starts_again() {
    let mut engine = test_engine();
    let paragraphs = "<p>still</p>".repeat(20);
    engine.load_document(&format!(
        "{SLIDE}<style>#a {{ animation: s 1s linear }}</style>{paragraphs}\
             <div id=a></div><div id=b></div>"
    ));
    draw_at(&mut engine, 0);
    let restyled = engine.restyled_elements();
    draw_at(&mut engine, 100);
    assert_eq!(engine.restyled_elements(), restyled + 1);
    assert_eq!(margin_left_of(&mut engine, "a"), 10.0);
    // A frame at the same time restyles nothing.
    draw_at(&mut engine, 100);
    assert_eq!(engine.restyled_elements(), restyled + 1);
    // Moved, the element's animation starts again.
    engine.mutate(|document| {
        let a = document
            .subtree(document.root())
            .find(|&n| document.attr(n, "id") == Some("a"))
            .unwrap();
        let b = document
            .subtree(document.root())
            .find(|&n| document.attr(n, "id") == Some("b"))
            .unwrap();
        document.append_child(b, a).unwrap();
    });
    draw_at(&mut engine, 200);
    assert_eq!(margin_left_of(&mut engine, "a"), 0.0);
    draw_at(&mut engine, 300);
    assert_eq!(margin_left_of(&mut engine, "a"), 10.0);
    // Moved while the sheets change, the document cascaded whole: it
    // starts again all the same.
    engine.mutate(|document| {
        let find = |id: &str| {
            document
                .subtree(document.root())
                .find(|&n| document.attr(n, "id") == Some(id))
                .unwrap()
        };
        let (a, b) = (find("a"), find("b"));
        let parent = document.parent(b).unwrap();
        document.append_child(parent, a).unwrap();
        let style = document.create_element("style").unwrap();
        let text = document.create_text("p { color: #00f }").unwrap();
        document.append_child(style, text).unwrap();
        document.append_child(parent, style).unwrap();
    });
    draw_at(&mut engine, 350);
    assert_eq!(margin_left_of(&mut engine, "a"), 0.0);
    // Taken out, it runs nothing.
    engine.mutate(|document| {
        let a = document
            .subtree(document.root())
            .find(|&n| document.attr(n, "id") == Some("a"))
            .unwrap();
        let parent = document.parent(a).unwrap();
        document.remove_child(parent, a).unwrap();
    });
    draw_at(&mut engine, 400);
    assert!(!engine.needs_frame());
}

/// The changes a page's classes and `style` attributes can make
/// from one transform or opacity to another (M22.4).
const COMPOSITED_CHANGES: [(&str, &str); 10] = [
    ("class", "a"),
    ("class", "b"),
    ("class", "c"),
    ("class", "b c"),
    ("style", "rotate: 30deg; opacity: 0.5"),
    ("style", "opacity: 0.3"),
    ("style", "opacity: 0.7"),
    ("style", "transform: translate(5px, 40px) scale(2)"),
    ("style", "translate: 0 -8px; opacity: 0.2"),
    ("style", ""),
];

#[test]
fn composited_changes_keep_the_layout_and_show_what_a_fresh_engine_shows() {
    // Each element of the transformed page given each change in
    // turn, compared after each with a fresh engine's full pass (the
    // differential check): the layouts kept through the composited
    // changes, their fragments given the new effects and the
    // scrollable overflow measured again, are those a full pass
    // computes, scrolled or not.
    let mut fresh = test_engine();
    let mut engine = test_engine();
    engine.load_document(TRANSFORMED_PAGE);
    let check = |engine: &mut Engine, fresh: &mut Engine, step: &str| {
        if let Err(difference) = differential::compare_with_fresh(engine, fresh, 160, 120) {
            panic!("{step}: {difference}");
        }
    };
    check(&mut engine, &mut fresh, "loaded");
    let document = engine.document();
    let elements: Vec<NodeId> = document
        .subtree(document.root())
        .filter(|&n| {
            document.is_element(n) && !matches!(document.tag(n), Some("html" | "head" | "style"))
        })
        .collect();
    let (runs, kept) = (engine.layout_runs(), engine.layouts_kept());
    let mut steps = 0;
    for (i, &element) in elements.iter().enumerate() {
        // The changes, then the attributes put back as they were, so
        // that the next element's changes are made in the page as
        // it was loaded.
        let document = engine.document();
        let restore =
            ["class", "style"].map(|name| (name, document.attr(element, name).map(str::to_string)));
        let changes = COMPOSITED_CHANGES
            .iter()
            .map(|&(name, value)| (name, Some(value.to_string())))
            .chain(restore);
        for (name, value) in changes {
            if engine.document().attr(element, name) == value.as_deref() {
                continue; // no change
            }
            engine.mutate(|document| match &value {
                Some(value) => document.set_attribute(element, name, value).unwrap(),
                None => document.remove_attribute(element, name).unwrap(),
            });
            if steps % 7 == 3 {
                engine.set_scroll(steps as f32);
            }
            check(
                &mut engine,
                &mut fresh,
                &format!("element {i}, {name}={value:?}"),
            );
            steps += 1;
        }
    }
    let (laid, kept) = (engine.layout_runs() - runs, engine.layouts_kept() - kept);
    // A third of the changes and more kept the layout: those that
    // restyled nothing, and the composited changes but where a
    // transform moved the bottom of a scroll container's overflow or
    // the document's, which this small page's boxes are often near.
    // The others laid it out.
    assert_eq!(laid + kept, steps, "every step restyled");
    assert!(kept * 3 > steps, "{kept} of {steps} kept the layout");
    assert!(laid > 0, "no step laid out");
}

#[test]
fn changes_that_only_repaint_keep_the_layout_and_show_what_a_fresh_engine_shows() {
    // M35.9: each element given in turn a colour, a background, a
    // border colour, an outline and a cursor, then put back, compared
    // after each with a fresh engine's full pass. Those that only
    // repaint keep the layout, their boxes given the new styles; an
    // anonymous box's style made from its element's, a first line's,
    // a marker's, a table part's background, a decoration's colour,
    // a placeholder's, lay out again.
    let mut fresh = test_engine();
    let mut engine = test_engine();
    engine.load_document(
            "<style>body { margin: 4px; font-size: 10px } .b { border: 2px solid #000 }             p.l::first-line { letter-spacing: 1px } u { text-decoration: underline }             .bf::before { content: 'x' } tr { background-color: #eee }</style>             <div class=b>block <p>para <span>inline</span> <u>under</u></p></div>             <ul><li>item</li></ul><p class=bf>before</p><p class=l>first<br>line</p>             <table><tr><td>1</td><td class=b>2</td></tr></table>             <div style='display: none'><p>hidden</p></div>             <span class=b>inline box</span><input placeholder=ph>",
        );
    let check = |engine: &mut Engine, fresh: &mut Engine, step: &str| {
        if let Err(difference) = differential::compare_with_fresh(engine, fresh, 160, 120) {
            panic!("{step}: {difference}");
        }
    };
    check(&mut engine, &mut fresh, "loaded");
    let document = engine.document();
    let elements: Vec<NodeId> = document
        .subtree(document.root())
        .filter(|&n| document.is_element(n) && document.tag(n) != Some("style"))
        .collect();
    let (runs, kept) = (engine.layout_runs(), engine.layouts_kept());
    let mut steps = 0;
    for (i, &element) in elements.iter().enumerate() {
        let restore = engine.document().attr(element, "style").map(str::to_string);
        let changes = [
            "color: #123456",
            "background-color: #0000ff",
            "border-color: #00ff00",
            "outline: 1px solid #f00; cursor: pointer",
        ]
        .map(|value| Some(value.to_string()))
        .into_iter()
        .chain([restore]);
        for value in changes {
            if engine.document().attr(element, "style") == value.as_deref() {
                continue;
            }
            engine.mutate(|document| match &value {
                Some(value) => document.set_attribute(element, "style", value).unwrap(),
                None => document.remove_attribute(element, "style").unwrap(),
            });
            check(&mut engine, &mut fresh, &format!("element {i}, {value:?}"));
            steps += 1;
        }
    }
    // Each step undoes the last one's change too, a colour or a
    // cursor inherited by a marker or an anonymous box among them.
    let (laid, kept) = (engine.layout_runs() - runs, engine.layouts_kept() - kept);
    assert_eq!(laid + kept, steps, "every step restyled");
    assert!(kept * 3 > steps, "{kept} of {steps} kept the layout");
    assert!(laid > 0, "no step laid out");
}

/// Holds `engine` to what a fresh engine shows of its document.
fn as_fresh(engine: &mut Engine, fresh: &mut Engine, step: &str) {
    if let Err(difference) = differential::compare_with_fresh(engine, fresh, 160, 120) {
        panic!("{step}: {difference}");
    }
}

#[test]
fn a_style_written_without_a_layout_reaches_the_boxes_kept() {
    // M35.9, found by the mutation fuzz target: a colour's transition
    // finished was written into the layout standing, and the next
    // layout, at another width, took the paragraph's box whole, inside
    // its parent's, from the box tree kept, its old colour with it.
    let mut fresh = test_engine();
    let mut engine = test_engine();
    engine.load_document("<div><p id=p>text</p></div><div>q</div>");
    as_fresh(&mut engine, &mut fresh, "loaded");
    let p = node_by_id(&engine, "p");
    engine.mutate(|d| {
        d.set_attribute(p, "style", "transition: all 1s; color: #0a0")
            .unwrap()
    });
    let kept = engine.layouts_kept();
    as_fresh(&mut engine, &mut fresh, "the transition finished");
    assert!(engine.layouts_kept() > kept, "written without a layout");
    if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 140, 120) {
        panic!("laid out again at another width: {difference}");
    }
}

#[test]
fn a_node_moved_is_built_again_where_it_lands() {
    // M35.9, found by the mutation fuzz target: a block moved into an
    // `<s>` took its box whole from the box tree kept, built outside
    // the `<s>`, and was drawn without the line through it.
    let mut fresh = test_engine();
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0; font-size: 20px }</style>\
             <p><s id=s>struck </s></p><div id=d><span>moved</span></div>",
    );
    as_fresh(&mut engine, &mut fresh, "loaded");
    let (s, d) = (node_by_id(&engine, "s"), node_by_id(&engine, "d"));
    engine.mutate(|doc| doc.append_child(s, d).unwrap());
    as_fresh(&mut engine, &mut fresh, "moved");
}

#[test]
fn a_transform_or_opacity_animation_lays_nothing_out_and_is_drawn_and_hit_where_it_is() {
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 } div { width: 50px; height: 50px }
             @keyframes slide { from { translate: 0px } to { translate: 100px } }
             @keyframes fade { from { opacity: 1 } to { opacity: 0 } }
             #a { background: #f00; animation: slide 1s linear }
             #b { background: #00f; animation: fade 1s linear }
             #c { height: 400px }</style><div id=a></div><div id=b></div><div id=c></div>",
    );
    draw_at(&mut engine, 0);
    let a = node_by_id(&engine, "a");
    assert_ne!(engine.hit_test(60.0, 10.0), Some(a));
    let (runs, kept) = (engine.layout_runs(), engine.layouts_kept());
    let frame = engine
        .frame_at(200, 100, FrameTime::at(Duration::from_millis(500)))
        .to_vec();
    // Both changes were written into the layout standing.
    assert_eq!(engine.layout_runs(), runs);
    assert_eq!(engine.layouts_kept(), kept + 1);
    // The red box is drawn and hit 50px along, the blue one half
    // faded.
    assert_eq!(px(&frame, 200, 60, 10), [255, 0, 0, 255]);
    assert_eq!(px(&frame, 200, 40, 10), [255, 255, 255, 255]);
    assert_eq!(engine.hit_test(60.0, 10.0), Some(a));
    assert_ne!(engine.hit_test(40.0, 10.0), Some(a));
    let faded = px(&frame, 200, 10, 60);
    assert!(
        faded[0] > 100 && faded[0] < 160 && faded[2] == 255,
        "{faded:?}"
    );
    // Their boxes carry the cascade's new styles themselves, not
    // copies of their own made a frame (T4.3, M35).
    for id in ["a", "b"] {
        let node = node_by_id(&engine, id);
        let styled = engine.shown.styled.as_ref().expect("styled");
        let style = styled.styles.shared(node).expect("a style");
        let layout = &engine.shown.layout.as_ref().expect("laid out").layout;
        let carried = layout
            .iter()
            .find(|f| f.node == node && matches!(f.kind, layout::FragmentKind::Box))
            .expect("a box");
        assert!(Arc::ptr_eq(&carried.style, style), "{id}");
    }
    // Nor do the frames after.
    for ms in [600, 700, 800] {
        draw_at(&mut engine, ms);
    }
    assert_eq!(engine.layout_runs(), runs);
    assert_eq!(engine.layouts_kept(), kept + 4);
    assert_eq!(engine.hit_test(90.0, 10.0), Some(a));
}

#[test]
fn a_transform_reaching_its_scroll_containers_bottom_or_the_documents_is_laid_out() {
    // A transform is part of the scrollable overflow (M19): a box an
    // animation moves down past its scroll container's bottom, or
    // the document's, makes them taller, as in the reference
    // browser, where a 100px scroller's `scrollHeight` is 548px when
    // its 50px box is 498px down.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 } #s { overflow: auto; height: 100px }
             #a, #b { height: 50px; animation: down 1s linear }
             #b { animation-name: up }
             @keyframes down { from { translate: 0 0 } to { translate: 0 996px } }
             @keyframes up { from { translate: 0 0 } to { translate: 0 100px } }
             </style><div id=s><div id=a></div></div><div id=b></div>",
    );
    draw_at(&mut engine, 0);
    let s = node_by_id(&engine, "s");
    assert_eq!(engine.element_max_scroll(s), 0.0);
    assert_eq!(engine.max_scroll(), 50.0);
    let runs = engine.layout_runs();
    draw_at(&mut engine, 500);
    assert_eq!(engine.layout_runs(), runs + 1);
    assert_eq!(engine.element_max_scroll(s), 448.0);
    assert_eq!(engine.max_scroll(), 100.0);
}

#[test]
fn a_box_turned_through_its_style_attribute_lays_nothing_out() {
    // The card M19's acceptance turns, one of a dozen inline blocks,
    // turned two degrees more at each frame; and a change of an
    // attribute that restyles nothing.
    let mut engine = test_engine();
    let cards = "<div class=card><p>card</p></div>".repeat(11);
    engine.load_document(&format!(
        "<style>body {{ margin: 0 }} .card {{ display: inline-block; width: 60px;
             height: 40px; margin: 0 10px 10px 0; background: #0a0 }}</style>\
             <div><div class=card id=spin style='transform: rotate(0deg)'><p>card</p></div>\
             {cards}</div>"
    ));
    engine.frame(200, 100);
    let spin = node_by_id(&engine, "spin");
    let (runs, kept) = (engine.layout_runs(), engine.layouts_kept());
    for degrees in (2..=90).step_by(2) {
        set(
            &mut engine,
            "spin",
            "style",
            &format!("transform: rotate({degrees}deg)"),
        );
        engine.frame(200, 100);
    }
    assert_eq!(engine.layout_runs(), runs);
    assert_eq!(engine.layouts_kept(), kept + 45);
    // Turned a quarter about its centre (30, 20): 40px wide and 60px
    // tall, from -10px to 50px down.
    let in_spin = |engine: &mut Engine, x: f32, y: f32| {
        engine
            .hit_test(x, y)
            .is_some_and(|hit| hit == spin || engine.document().ancestors(hit).any(|n| n == spin))
    };
    assert!(in_spin(&mut engine, 25.0, 45.0));
    assert!(!in_spin(&mut engine, 5.0, 5.0));
    set(&mut engine, "spin", "data-turned", "");
    engine.frame(200, 100);
    assert_eq!(
        (engine.layout_runs(), engine.layouts_kept()),
        (runs, kept + 46)
    );
    // A change to what layout reads lays it out.
    set(
        &mut engine,
        "spin",
        "style",
        "transform: rotate(90deg); width: 80px",
    );
    engine.frame(200, 100);
    assert_eq!(engine.layout_runs(), runs + 1);
}

#[test]
fn a_restyle_to_the_same_style_leaves_the_boxes_effects_to_be_found() {
    // The element restyled for a selector's sake to the style it had:
    // the style in place stays, whose effects its boxes carry, and
    // the composited change after finds them.
    let mut engine = test_engine();
    engine.load_document(
        "<style>#t { rotate: 5deg; height: 20px } [data-on] #t { rotate: 5deg }
             #t.more { rotate: 10deg }</style><div id=d><div id=t></div></div><p>after</p>",
    );
    engine.frame(200, 100);
    let (runs, kept, restyled) = (
        engine.layout_runs(),
        engine.layouts_kept(),
        engine.restyled_elements(),
    );
    set(&mut engine, "d", "data-on", "");
    engine.frame(200, 100);
    assert!(engine.restyled_elements() > restyled, "restyled");
    set(&mut engine, "t", "class", "more");
    engine.frame(200, 100);
    assert_eq!(
        (engine.layout_runs(), engine.layouts_kept()),
        (runs, kept + 2)
    );
}

#[test]
fn a_transition_of_a_transform_lays_nothing_out_from_its_start_to_its_end() {
    // Its start changes the after-change style the cascade keeps
    // beside the element's, which the children read and layout does
    // not; its frames and its end are composited changes, its boxes
    // found by the effects of the style left in place. A width's
    // start lays nothing out either; its frames do.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 } #t { rotate: 5deg; height: 20px; transition: rotate 1s linear }
             #t.on { rotate: 45deg } #w { width: 50px; height: 20px; transition: width 1s linear }
             #w.on { width: 150px } #c { height: 400px }</style>
             <div id=t><p>inside</p></div><div id=w></div><div id=c></div>",
    );
    draw_at(&mut engine, 0);
    let (runs, kept) = (engine.layout_runs(), engine.layouts_kept());
    set(&mut engine, "t", "class", "on");
    for ms in [100, 600, 1200] {
        draw_at(&mut engine, ms);
    }
    assert_eq!(engine.layout_runs(), runs);
    assert_eq!(engine.layouts_kept(), kept + 3);
    assert!(engine.animations().is_empty());
    let mut fresh = test_engine();
    if let Err(difference) = differential::compare_with_fresh(&mut engine, &mut fresh, 200, 100) {
        panic!("{difference}");
    }
    let runs = engine.layout_runs();
    set(&mut engine, "w", "class", "on");
    draw_at(&mut engine, 1300);
    assert_eq!(engine.layout_runs(), runs);
    draw_at(&mut engine, 1800);
    assert_eq!(engine.layout_runs(), runs + 1);
}

#[test]
fn a_box_the_cache_keeps_through_a_composited_change_keeps_its_new_effects() {
    // A later change lays the document out again from the cache: the
    // turned box taken from it is turned as it was last shown.
    let mut engine = test_engine();
    engine.load_document(
        "<style>body { margin: 0 } #t { width: 100px; height: 20px; translate: 0px;
             background: #00f } section { margin: 0 }</style>\
             <section><div id=t></div><p>held</p></section><p id=text>words</p>",
    );
    engine.frame(200, 100);
    set(&mut engine, "t", "style", "translate: 50px");
    engine.frame(200, 100);
    let t = node_by_id(&engine, "t");
    let text = node_by_id(&engine, "text");
    let (runs, reused) = (engine.layout_runs(), engine.boxes_reused());
    engine.mutate(|document| {
        let word = document.first_child(text).unwrap();
        document.set_text(word, "other words").unwrap();
    });
    engine.frame(200, 100);
    assert_eq!(engine.layout_runs(), runs + 1);
    assert!(engine.boxes_reused() > reused, "the section was taken");
    assert_eq!(engine.hit_test(120.0, 10.0), Some(t));
    assert_ne!(engine.hit_test(20.0, 10.0), Some(t));
}

/// The preferences of a user who asked for reduced motion.
const REDUCED: Preferences = Preferences {
    color_scheme: ColorScheme::Light,
    reduced_motion: true,
};

/// A 50px scroll container holding a 200px block, then another
/// 200px block below: 150px of scrolling for each, the container
/// and the viewport, at 200 by 100.
const SCROLLERS: &str = "<style>body { margin: 0 } .s { overflow: auto; height: 50px }
         .tall { height: 200px }</style>\
         <div class=s id=s><div class=tall></div></div><div class=tall></div>";

#[test]
fn the_wheel_the_arrows_and_a_scrollbar_scroll_across() {
    // A turn across goes to the scroll container under the pointer
    // that can still move, then the viewport; ArrowRight and
    // ArrowLeft move the viewport; its scrollbar across is drawn at
    // the bottom and its thumb follows a drag.
    let mut engine = test_engine();
    engine.set_preferences(REDUCED);
    engine.set_scrollbar_across(true);
    engine.load_document(
        "<style>body { margin: 0 } #s { width: 100px; height: 50px; overflow: auto }\
             #s div { width: 300px; height: 10px } #w { width: 1000px; height: 10px }</style>\
             <div id=s><div></div></div><div id=w></div>",
    );
    engine.frame(200, 100);
    let s = node_by_id(&engine, "s");
    engine.wheel_across(10.0, 5.0, 150.0);
    assert_eq!(engine.element_scroll_x(s), 150.0);
    engine.wheel_across(10.0, 5.0, 150.0);
    assert_eq!(
        (engine.element_scroll_x(s), engine.scroll_x()),
        (200.0, 0.0)
    );
    engine.wheel_across(10.0, 5.0, 40.0);
    assert_eq!(engine.scroll_x(), 40.0, "the viewport takes what is left");
    engine.wheel_across(10.0, 80.0, -100.0);
    assert_eq!(engine.scroll_x(), 0.0);
    let right = Key::new("ArrowRight", "");
    assert_eq!(engine.key_down(&right), KeyOutcome::Taken);
    assert_eq!(engine.scroll_x(), SCROLL_STEP);
    assert_eq!(
        engine.key_down(&Key::new("ArrowLeft", "")),
        KeyOutcome::Taken
    );
    assert_eq!(engine.scroll_x(), 0.0);
    engine.frame(200, 100);
    let bar = engine.scrollbar_across().expect("the document is wider");
    assert_eq!(
        (bar.y, bar.h, bar.thumb_x),
        (100.0 - SCROLLBAR_WIDTH, SCROLLBAR_WIDTH, 0.0)
    );
    assert!(bar.w <= 200.0 && bar.thumb_w < bar.w);
    engine.scroll_x_to_fraction(1.0);
    assert_eq!(engine.scroll_x(), engine.max_scroll_x());
    assert!(
        engine
            .scrollbar_across()
            .is_some_and(|b| b.thumb_x + b.thumb_w >= b.w - 0.5)
    );
    // Off, as a test's capture has it: none is drawn or taken.
    engine.set_scrollbar_across(false);
    assert!(engine.scrollbar_across().is_none());
}

#[test]
fn under_reduced_motion_a_scroll_jumps_to_its_target() {
    // M22.5: the engine's own motion kept to what is essential. A
    // scroll by the keys or the wheel, the document's or a scroll
    // container's, is where it goes at once, and the frame that
    // shows it is the one wanted.
    let mut engine = test_engine();
    engine.set_preferences(REDUCED);
    engine.load_document(SCROLLERS);
    engine.frame(200, 100);
    assert!(!engine.needs_frame());
    let s = node_by_id(&engine, "s");
    engine.scroll_by(40.0);
    assert_eq!((engine.scroll_y(), engine.scroll_target()), (40.0, 40.0));
    assert!(engine.needs_frame(), "the frame that shows it");
    engine.frame(200, 100);
    assert!(!engine.needs_frame());
    assert!(!engine.tick());
    engine.scroll_to(f32::INFINITY);
    assert_eq!(engine.scroll_y(), 150.0);
    engine.scroll_to(0.0);
    engine.frame(200, 100);
    engine.wheel(10.0, 5.0, 30.0);
    assert_eq!(
        (engine.element_scroll(s), engine.element_scroll_target(s)),
        (30.0, 30.0)
    );
    assert!(engine.needs_frame());
    engine.frame(200, 100);
    assert!(!engine.needs_frame());
    assert!(!engine.tick());
}

#[test]
fn reduced_motion_asked_for_during_a_scroll_puts_it_where_it_goes() {
    let mut engine = test_engine();
    engine.load_document(SCROLLERS);
    engine.frame(200, 100);
    let s = node_by_id(&engine, "s");
    engine.scroll_by(100.0);
    engine.scroll_element_by(s, 30.0);
    assert!(engine.tick(), "on their way");
    assert!(engine.scroll_y() < 100.0 && engine.element_scroll(s) < 30.0);
    engine.set_preferences(REDUCED);
    assert_eq!((engine.scroll_y(), engine.element_scroll(s)), (100.0, 30.0));
    assert!(engine.needs_frame());
    engine.frame(200, 100);
    assert!(!engine.tick());
    // Asked no more, a scroll moves over the frames again.
    engine.set_preferences(Preferences::default());
    engine.scroll_by(-100.0);
    assert_eq!(engine.scroll_y(), 100.0);
    assert!(engine.tick());
}

#[test]
fn animations_and_transitions_stop_at_their_ends_under_reduced_motion() {
    // D76 (G30): the user's preference stops what plays at its end,
    // a fill forwards holding it; the page's own query still answers.
    let mut engine = test_engine();
    engine.set_preferences(REDUCED);
    engine.load_document(&format!(
        "{SLIDE}<style>#a {{ animation: s 1s linear forwards }}
             @media (prefers-reduced-motion: no-preference) {{ #b {{ animation: s 1s linear }} }}
             #c {{ margin-left: 0px; transition: margin-left 1s linear }}
             #c.on {{ margin-left: 100px }}
             #d {{ animation: s 1s linear infinite }}</style>\
             <div id=a></div><div id=b></div><div id=c></div><div id=d></div>"
    ));
    draw_at(&mut engine, 0);
    set(&mut engine, "c", "class", "on");
    draw_at(&mut engine, 16);
    draw_at(&mut engine, 32);
    // The animation at its end, the one the page's query leaves out
    // not made, the transition ended at its end value.
    assert_eq!(margin_left_of(&mut engine, "a"), 100.0);
    assert_eq!(margin_left_of(&mut engine, "b"), 0.0);
    assert_eq!(margin_left_of(&mut engine, "c"), 100.0);
    // One with no end plays on.
    draw_at(&mut engine, 500);
    assert_eq!(margin_left_of(&mut engine, "d"), 50.0);
}
