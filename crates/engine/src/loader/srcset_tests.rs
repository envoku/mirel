//! An `img`'s `srcset` and `sizes` (G35) against Chrome's choices:
//! each case's `currentSrc` in Chrome at two widths and two scales,
//! measured 2026-12-05 on a local copy of the page below, and the images
//! fetched, the scanner's preloads among them, those chosen alone.

use std::collections::BTreeSet;

use crate::testing::*;

/// The page's `img`s, each a case.
const CASES: &str = r#"<img id="cards" src="c-1920.png" sizes="(min-width: 1201px) 17vw, (min-width: 901px) 20vw, (min-width: 601px) 25vw, 33vw"
  srcset="c-240.png 240w, c-360.png 360w, c-480.png 480w, c-720.png 720w, c-960.png 960w, c-1280.png 1280w, c-1440.png 1440w, c-1920.png 1920w">
<img id="hero" src="h-1920.png" sizes="(max-width: 900px) 100vw, 800px"
  srcset="h-720.png 720w, h-960.png 960w, h-1280.png 1280w, h-1440.png 1440w, h-1920.png 1920w">
<img id="nosizes" src="n-fallback.png" srcset="n-640.png 640w, n-1280.png 1280w, n-1600.png 1600w, n-1920.png 1920w, n-2560.png 2560w, n-3840.png 3840w">
<img id="x" src="x-fallback.png" srcset="x-1.png 1x, x-15.png 1.5x, x-2.png 2x, x-3.png 3x">
<img id="xsrc" src="xs-1.png" srcset="xs-2.png 2x">
<img id="bare" src="b-fallback.png" srcset="b-1.png, b-2.png 2x">
<img id="em" src="e-fallback.png" sizes="(min-width: 80em) 40em, calc(50vw - 20px)"
  srcset="e-300.png 300w, e-600.png 600w, e-640.png 640w, e-900.png 900w, e-1300.png 1300w">
<img id="last" src="l-fallback.png" sizes="(max-width: 100px) 10px, (min-width: 5000px) 2000px, 300px"
  srcset="l-300.png 300w, l-450.png 450w, l-600.png 600w, l-900.png 900w">
<img id="none" src="o-fallback.png" sizes="(max-width: 100px) 10px"
  srcset="o-1280.png 1280w, o-1920.png 1920w, o-2880.png 2880w">
<img id="invalid" src="i-fallback.png" sizes="(min-width: 1px) -5px, 50%, 400px"
  srcset="i-400.png 400w, i-600.png 600w, i-800.png 800w">
<img id="between" src="m-fallback.png" sizes="100px"
  srcset="m-100.png 100w, m-130.png 130w, m-200.png 200w">
<img id="between2" src="m2-fallback.png" sizes="100px"
  srcset="m2-100.png 100w, m2-140.png 140w, m2-170.png 170w, m2-300.png 300w">
<img id="small" src="s-fallback.png" sizes="1000px" srcset="s-200.png 200w, s-400.png 400w">
<img id="commas" src="k-fallback.png" srcset="k,a.png 1x, k-bad.png 2q, k,b.png 2x">
<img id="mixed" src="z-fallback.png" sizes="500px" srcset="z-500.png 500w, z-1000.png 1000w, z-x.png 1.5x">
<img id="empty" src="y-src.png" srcset="">
<img id="wide" src="w-fallback.png" srcset="w-1920.png 1920w, w-2880.png 2880w, w-3000.png 3000w">
<img id="max" src="mx-fallback.png" sizes="max(300px, 30vw)" srcset="mx-300.png 300w, mx-400.png 400w, mx-600.png 600w, mx-900.png 900w">"#;

/// Each case's file, by its `id`.
type Choices = &'static [(&'static str, &'static str)];

/// Chrome's `currentSrc`, by width and scale, of each case.
const CHROME: &[(u32, f32, Choices)] = &[
    (
        1280,
        1.0,
        &[
            ("cards", "c-240.png"),
            ("hero", "h-960.png"),
            ("nosizes", "n-1280.png"),
            ("x", "x-1.png"),
            ("xsrc", "xs-1.png"),
            ("bare", "b-1.png"),
            ("em", "e-640.png"),
            ("last", "l-300.png"),
            ("none", "o-1280.png"),
            ("invalid", "i-400.png"),
            ("between", "m-100.png"),
            ("between2", "m2-100.png"),
            ("small", "s-400.png"),
            ("commas", "k,a.png"),
            ("mixed", "z-500.png"),
            ("empty", "y-src.png"),
            ("wide", "w-1920.png"),
            ("max", "mx-400.png"),
        ],
    ),
    (
        1280,
        1.5,
        &[
            ("cards", "c-360.png"),
            ("hero", "h-1280.png"),
            ("nosizes", "n-1920.png"),
            ("x", "x-15.png"),
            ("xsrc", "xs-2.png"),
            ("bare", "b-2.png"),
            ("em", "e-1300.png"),
            ("last", "l-450.png"),
            ("none", "o-1920.png"),
            ("invalid", "i-600.png"),
            ("between", "m-200.png"),
            ("between2", "m2-170.png"),
            ("small", "s-400.png"),
            ("commas", "k,b.png"),
            ("mixed", "z-x.png"),
            ("empty", "y-src.png"),
            ("wide", "w-1920.png"),
            ("max", "mx-600.png"),
        ],
    ),
    (
        1920,
        1.0,
        &[
            ("cards", "c-360.png"),
            ("hero", "h-960.png"),
            ("nosizes", "n-1920.png"),
            ("x", "x-1.png"),
            ("xsrc", "xs-1.png"),
            ("bare", "b-1.png"),
            ("em", "e-640.png"),
            ("last", "l-300.png"),
            ("none", "o-1920.png"),
            ("invalid", "i-400.png"),
            ("between", "m-100.png"),
            ("between2", "m2-100.png"),
            ("small", "s-400.png"),
            ("commas", "k,a.png"),
            ("mixed", "z-500.png"),
            ("empty", "y-src.png"),
            ("wide", "w-1920.png"),
            ("max", "mx-600.png"),
        ],
    ),
    (
        1920,
        1.5,
        &[
            ("cards", "c-720.png"),
            ("hero", "h-1280.png"),
            ("nosizes", "n-3840.png"),
            ("x", "x-15.png"),
            ("xsrc", "xs-2.png"),
            ("bare", "b-2.png"),
            ("em", "e-1300.png"),
            ("last", "l-450.png"),
            ("none", "o-2880.png"),
            ("invalid", "i-600.png"),
            ("between", "m-200.png"),
            ("between2", "m2-170.png"),
            ("small", "s-400.png"),
            ("commas", "k,b.png"),
            ("mixed", "z-x.png"),
            ("empty", "y-src.png"),
            ("wide", "w-2880.png"),
            ("max", "mx-900.png"),
        ],
    ),
];

#[test]
fn an_img_fetches_and_says_the_source_chrome_chooses() {
    for &(width, scale, expected) in CHROME {
        let page = format!(
            "<!doctype html><body>{CASES}<script>for (const i of document.images) \
             console.log('chosen ' + i.id + ' ' + i.currentSrc.split('/').pop()); \
             console.log('done');</script></body>"
        );
        let server = serve(move |path| (path == "/page.html").then(|| html(&page)));
        let mut tab = Tab::new();
        tab.engine.set_scripting(true);
        tab.engine.set_scale_factor(scale);
        tab.engine.set_viewport(width, 800);
        tab.engine.navigate(server.url("/page.html"));
        let lines = tab.run_until(|lines| lines.iter().any(|l| l == "done"));
        let said: Vec<(String, String)> = lines
            .iter()
            .filter_map(|l| l.strip_prefix("chosen "))
            .map(|l| {
                let (id, file) = l.split_once(' ').unwrap_or((l, ""));
                (id.to_owned(), file.to_owned())
            })
            .collect();
        let want: Vec<(String, String)> = expected
            .iter()
            .map(|&(id, file)| (id.to_owned(), file.to_owned()))
            .collect();
        assert_eq!(said, want, "{width} at {scale}");
        // Loaded: each image fetched, or failed.
        tab.wait_until(|engine| engine.load_state() == &crate::LoadState::Loaded);
        // Fetched: the images chosen, each once, and nothing else.
        let fetched: Vec<String> = server
            .requests()
            .into_iter()
            .map(|request| request.target)
            .filter(|path| path.ends_with(".png"))
            .map(|path| path.trim_start_matches('/').replace("%2C", ","))
            .collect();
        let unique: BTreeSet<&String> = fetched.iter().collect();
        assert_eq!(unique.len(), fetched.len(), "fetched twice: {fetched:?}");
        let chosen: BTreeSet<String> = want.into_iter().map(|(_, file)| file).collect();
        let fetched: BTreeSet<String> = fetched.into_iter().collect();
        assert_eq!(fetched, chosen, "{width} at {scale}");
    }
}
