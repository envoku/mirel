use super::*;
use paint::Rgba8;

/// A backend over the bundled test font: the same glyphs on every
/// machine, and a machine without fonts still runs the tests.
fn test_backend() -> SoftwareBackend {
    SoftwareBackend::with_fonts(
        FontCollection::from_bytes(text::TEST_FONT.to_vec(), 0).expect("the bundled font parses"),
    )
}

#[test]
fn rasterizes_rects() {
    let mut backend = test_backend();
    let list = DisplayList {
        items: vec![
            DisplayItem::Rect {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 10.0,
                color: Rgba8::rgb(0x11, 0x22, 0x33),
            },
            DisplayItem::Rect {
                x: 4.0,
                y: 4.0,
                w: 2.0,
                h: 2.0,
                color: Rgba8::rgb(0xff, 0xff, 0xff),
            },
        ],
    };
    let buf = backend.rasterize(&list, 10, 10);
    assert_eq!(buf.len(), 10 * 10 * 4);
    assert_eq!(&buf[0..4], &[0x11, 0x22, 0x33, 0xff]);
    // Center pixel is white.
    let center = (5 * 10 + 5) as usize * 4;
    assert_eq!(&buf[center..center + 4], &[0xff, 0xff, 0xff, 0xff]);
}

/// The pixel at `(x, y)` of a `width`-wide RGBA8 buffer.
fn px(buf: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
    let i = (y * width + x) * 4;
    [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
}

const WHITE: [u8; 4] = [0xff, 0xff, 0xff, 0xff];
const BLACK: [u8; 4] = [0, 0, 0, 0xff];

fn white_frame(w: f32, h: f32) -> DisplayItem {
    DisplayItem::Rect {
        x: 0.0,
        y: 0.0,
        w,
        h,
        color: Rgba8::rgb(0xff, 0xff, 0xff),
    }
}

/// An opaque image `width` by `height` of the colours `pixels` gives,
/// numbered `id`, as decoded: premultiplied RGBA.
pub(crate) fn picture(id: u64, width: u32, height: u32, pixels: &[[u8; 4]]) -> ImageRef {
    let bytes: Vec<u8> = pixels.iter().flatten().copied().collect();
    ImageRef {
        id,
        frame: 0,
        orientation: Orientation::Normal,
        crop: None,
        pixels: Some(Arc::new(images::Image {
            width,
            height,
            frames: vec![images::Frame {
                pixels: Arc::from(bytes),
                delay: 100,
            }],
            plays: images::Plays::Times(1),
        })),
    }
}

const RED: [u8; 4] = [0xff, 0, 0, 0xff];
const GREEN: [u8; 4] = [0, 0x80, 0, 0xff];
const BLUE: [u8; 4] = [0, 0, 0xff, 0xff];

fn image(x: f32, y: f32, w: f32, h: f32, image: ImageRef, sharp: bool) -> DisplayItem {
    DisplayItem::Image {
        x,
        y,
        w,
        h,
        image,
        sharp,
    }
}

#[test]
fn a_sharp_sample_between_two_texels_takes_the_lower() {
    let mut backend = test_backend();
    // Four texels a row, drawn two pixels wide: each pixel's centre
    // falls between two texels, and takes the first of them.
    let row = picture(1, 4, 1, &[RED, GREEN, BLUE, WHITE]);
    let mut all = vec![white_frame(8.0, 8.0)];
    all.push(image(0.0, 0.0, 2.0, 1.0, row.clone(), true));
    // Half as large again: the second and fifth pixels' centres are
    // on the edges after the first and third texels.
    all.push(image(0.0, 2.0, 6.0, 1.0, row, true));
    let buf = backend
        .rasterize(&DisplayList { items: all }, 8, 8)
        .to_vec();
    assert_eq!([px(&buf, 8, 0, 0), px(&buf, 8, 1, 0)], [RED, BLUE]);
    let line: Vec<_> = (0..6).map(|x| px(&buf, 8, x, 2)).collect();
    assert_eq!(line, [RED, RED, GREEN, BLUE, BLUE, WHITE]);
}

#[test]
fn a_cropped_image_draws_its_part_alone_repeated_or_not() {
    let mut backend = test_backend();
    // Four by one: red, green, blue, white; the middle two cut out.
    let row = picture(1, 4, 1, &[RED, GREEN, BLUE, WHITE]);
    let middle = ImageRef {
        crop: Some([0.25, 0.0, 0.75, 1.0]),
        ..row.clone()
    };
    let first = ImageRef {
        crop: Some([0.0, 0.0, 0.5, 1.0]),
        ..row.clone()
    };
    let mut all = vec![white_frame(8.0, 8.0)];
    all.push(image(0.0, 0.0, 4.0, 1.0, middle.clone(), true));
    all.push(image(4.0, 0.0, 4.0, 1.0, first, true));
    all.push(DisplayItem::Pattern {
        x: 0.0,
        y: 2.0,
        w: 8.0,
        h: 1.0,
        tile: [0.0, 2.0, 2.0, 1.0],
        gap: [0.0; 2],
        repeat: [true, false],
        image: middle,
        sharp: true,
    });
    let buf = backend
        .rasterize(&DisplayList { items: all }, 8, 8)
        .to_vec();
    let line = |y| (0..8).map(|x| px(&buf, 8, x, y)).collect::<Vec<_>>();
    assert_eq!(line(0), [GREEN, GREEN, BLUE, BLUE, RED, RED, GREEN, GREEN]);
    assert_eq!(
        line(2),
        [GREEN, BLUE, GREEN, BLUE, GREEN, BLUE, GREEN, BLUE]
    );
    // Edges on whole pixels, one at least; none for an empty crop.
    assert_eq!(crop_pixels([0.0, 0.0, 0.5, 1.0], 3, 1), Some([0, 0, 2, 1]));
    assert_eq!(crop_pixels([0.1, 0.1, 0.3, 0.3], 1, 1), Some([0, 0, 1, 1]));
    assert_eq!(crop_pixels([0.9, 0.0, 1.0, 1.0], 4, 4), Some([3, 0, 4, 4]));
    assert_eq!(crop_pixels([0.5, 0.0, 0.5, 1.0], 4, 4), None);
}

#[test]
fn an_image_is_drawn_stretched_over_its_rectangle_once_it_has_pixels() {
    let mut backend = test_backend();
    let four = picture(1, 2, 2, &[RED, GREEN, BLUE, WHITE]);
    let draw = |backend: &mut SoftwareBackend, items: Vec<DisplayItem>| {
        let mut all = vec![white_frame(8.0, 8.0)];
        all.extend(items);
        backend
            .rasterize(&DisplayList { items: all }, 8, 8)
            .to_vec()
    };
    // Each texel over two by two pixels, the nearest taken.
    let buf = draw(
        &mut backend,
        vec![image(2.0, 2.0, 4.0, 4.0, four.clone(), true)],
    );
    assert_eq!(px(&buf, 8, 2, 2), RED);
    assert_eq!(px(&buf, 8, 3, 3), RED);
    assert_eq!(px(&buf, 8, 4, 2), GREEN);
    assert_eq!(px(&buf, 8, 2, 5), BLUE);
    assert_eq!(px(&buf, 8, 5, 5), WHITE);
    assert_eq!(px(&buf, 8, 1, 1), WHITE);
    assert_eq!(px(&buf, 8, 6, 2), WHITE);
    // Texel for pixel, blended or not, each pixel is its texel.
    let buf = draw(
        &mut backend,
        vec![image(0.0, 0.0, 2.0, 2.0, four.clone(), false)],
    );
    assert_eq!(
        [px(&buf, 8, 0, 0), px(&buf, 8, 1, 0), px(&buf, 8, 0, 1)],
        [RED, GREEN, BLUE]
    );
    // Blended between texel centres when stretched.
    let buf = draw(
        &mut backend,
        vec![image(0.0, 0.0, 8.0, 2.0, four.clone(), false)],
    );
    let middle = px(&buf, 8, 3, 0);
    assert!(middle[0] > 0 && middle[1] > 0, "{middle:?}");
    // Clipped.
    let buf = draw(
        &mut backend,
        vec![
            DisplayItem::PushClip {
                x: 0.0,
                y: 0.0,
                w: 3.0,
                h: 3.0,
            },
            image(0.0, 0.0, 4.0, 4.0, four.clone(), true),
            DisplayItem::PopClip,
        ],
    );
    assert_eq!(px(&buf, 8, 2, 0), GREEN);
    assert_eq!(px(&buf, 8, 3, 0), WHITE, "clipped");
    // Turned before it is drawn: a quarter turn clockwise puts the
    // left column, bottom first, along the top.
    let mut turned = picture(2, 2, 2, &[RED, GREEN, BLUE, WHITE]);
    turned.orientation = Orientation::Rotate90;
    let buf = draw(&mut backend, vec![image(0.0, 0.0, 2.0, 2.0, turned, true)]);
    assert_eq!(
        [px(&buf, 8, 0, 0), px(&buf, 8, 1, 0), px(&buf, 8, 0, 1)],
        [BLUE, RED, WHITE]
    );
    // A pixel is the image's where its centre is inside the image.
    let buf = draw(
        &mut backend,
        vec![image(0.4, 0.0, 2.0, 2.0, four.clone(), true)],
    );
    assert_eq!([px(&buf, 8, 0, 0), px(&buf, 8, 1, 0)], [RED, GREEN]);
    assert_eq!(px(&buf, 8, 2, 0), WHITE);
    // Nothing before it is decoded.
    let mut coming = four.clone();
    coming.pixels = None;
    let buf = draw(&mut backend, vec![image(0.0, 0.0, 8.0, 8.0, coming, true)]);
    assert_eq!(px(&buf, 8, 4, 4), WHITE);
}

fn pattern(
    area: [f32; 4],
    tile: [f32; 4],
    gap: [f32; 2],
    repeat: [bool; 2],
    image: ImageRef,
) -> DisplayItem {
    DisplayItem::Pattern {
        x: area[0],
        y: area[1],
        w: area[2],
        h: area[3],
        tile,
        gap,
        repeat,
        image,
        sharp: true,
    }
}

#[test]
fn a_pattern_repeats_its_tile_over_its_area_and_no_further() {
    let mut backend = test_backend();
    let two = picture(1, 2, 1, &[RED, BLUE]);
    let draw = |backend: &mut SoftwareBackend, item: DisplayItem| {
        backend
            .rasterize(
                &DisplayList {
                    items: vec![white_frame(16.0, 8.0), item],
                },
                16,
                8,
            )
            .to_vec()
    };
    // Both ways, from a tile at (1, 1): each pixel's texel by its
    // place in the tile.
    let buf = draw(
        &mut backend,
        pattern(
            [0.0, 0.0, 16.0, 8.0],
            [1.0, 1.0, 2.0, 1.0],
            [0.0; 2],
            [true; 2],
            two.clone(),
        ),
    );
    assert_eq!(
        [px(&buf, 16, 0, 0), px(&buf, 16, 1, 0), px(&buf, 16, 2, 5)],
        [BLUE, RED, BLUE]
    );
    // Along x alone: the tile's row, cut to the area.
    let buf = draw(
        &mut backend,
        pattern(
            [4.0, 0.0, 6.0, 8.0],
            [1.0, 3.0, 2.0, 1.0],
            [0.0; 2],
            [true, false],
            two.clone(),
        ),
    );
    assert_eq!(
        [px(&buf, 16, 4, 3), px(&buf, 16, 5, 3), px(&buf, 16, 9, 3)],
        [BLUE, RED, RED]
    );
    assert_eq!(
        [px(&buf, 16, 3, 3), px(&buf, 16, 10, 3), px(&buf, 16, 5, 2)],
        [WHITE; 3]
    );
    // Spaced: a gap of two between tiles.
    let buf = draw(
        &mut backend,
        pattern(
            [0.0, 0.0, 16.0, 1.0],
            [0.0, 0.0, 2.0, 1.0],
            [2.0, 0.0],
            [true, false],
            two.clone(),
        ),
    );
    assert_eq!(
        [
            px(&buf, 16, 0, 0),
            px(&buf, 16, 1, 0),
            px(&buf, 16, 2, 0),
            px(&buf, 16, 3, 0),
            px(&buf, 16, 4, 0)
        ],
        [RED, BLUE, WHITE, WHITE, RED]
    );
    // One tile, alone.
    let buf = draw(
        &mut backend,
        pattern(
            [0.0, 0.0, 16.0, 8.0],
            [3.0, 2.0, 4.0, 2.0],
            [0.0; 2],
            [false; 2],
            two,
        ),
    );
    assert_eq!(
        [
            px(&buf, 16, 3, 2),
            px(&buf, 16, 6, 3),
            px(&buf, 16, 7, 2),
            px(&buf, 16, 3, 4)
        ],
        [RED, BLUE, WHITE, WHITE]
    );
}

#[test]
fn a_pattern_of_too_many_spaced_tiles_is_one_fill() {
    let fills = pattern_fills(
        [0.0, 0.0, 10_000.0, 10_000.0],
        [0.0, 0.0, 1.0, 1.0],
        [0.5, 0.5],
        [true; 2],
        Clip::new(0.0, 0.0, 10_000.0, 10_000.0),
        (1.0, 1.0, 0.0, 0.0),
    );
    assert_eq!(fills.len(), 1);
    assert!(fills[0].repeat);
    let fills = pattern_fills(
        [0.0, 0.0, 10.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [1.0, 0.0],
        [true, false],
        Clip::new(0.0, 0.0, 10.0, 1.0),
        (1.0, 1.0, 0.0, 0.0),
    );
    assert_eq!(fills.len(), 5);
}

#[test]
fn an_image_given_its_pixels_is_drawn_again_where_it_is() {
    let mut backend = test_backend();
    let four = picture(1, 2, 2, &[RED, GREEN, BLUE, WHITE]);
    let mut coming = four.clone();
    coming.pixels = None;
    let list = |picture: ImageRef| DisplayList {
        items: vec![
            white_frame(32.0, 32.0),
            image(4.0, 4.0, 8.0, 8.0, picture, true),
        ],
    };
    backend.rasterize(&list(coming), 32, 32);
    let buf = backend.rasterize(&list(four), 32, 32).to_vec();
    assert_eq!(px(&buf, 32, 4, 4), RED);
    assert_eq!(px(&buf, 32, 11, 11), WHITE);
    match backend.redrawn() {
        Redrawn::Rects(rects) => {
            assert!(rects.iter().all(|r| r.x0 >= 4 && r.x1 <= 12), "{rects:?}")
        }
        other => panic!("drawn again in part, not {other:?}"),
    }
}

#[test]
fn a_clip_keeps_a_rect_inside_it_and_an_unmatched_pop_is_harmless() {
    let mut backend = test_backend();
    let list = DisplayList {
        items: vec![
            white_frame(10.0, 10.0),
            DisplayItem::PopClip, // nothing to pop: ignored
            DisplayItem::PushClip {
                x: 3.0,
                y: 3.0,
                w: 4.0,
                h: 4.0,
            },
            DisplayItem::Rect {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 10.0,
                color: Rgba8::rgb(0, 0, 0),
            },
            DisplayItem::PopClip,
        ],
    };
    let buf = backend.rasterize(&list, 10, 10);
    for y in 0..10 {
        for x in 0..10 {
            let inside = (3..7).contains(&x) && (3..7).contains(&y);
            assert_eq!(
                px(buf, 10, x, y),
                if inside { BLACK } else { WHITE },
                "({x}, {y})"
            );
        }
    }
}

#[test]
fn nested_clips_intersect_and_end_with_their_pop() {
    let mut backend = test_backend();
    let black = |x: f32, y: f32, w: f32, h: f32| DisplayItem::Rect {
        x,
        y,
        w,
        h,
        color: Rgba8::rgb(0, 0, 0),
    };
    let list = DisplayList {
        items: vec![
            white_frame(10.0, 10.0),
            DisplayItem::PushClip {
                x: 0.0,
                y: 0.0,
                w: 5.0,
                h: 5.0,
            },
            DisplayItem::PushClip {
                x: 3.0,
                y: 3.0,
                w: 5.0,
                h: 5.0,
            },
            black(0.0, 0.0, 10.0, 10.0), // only 3..5 x 3..5
            DisplayItem::PopClip,
            black(0.0, 0.0, 1.0, 10.0), // the outer clip: column 0, rows 0..5
            DisplayItem::PopClip,
            black(9.0, 9.0, 1.0, 1.0), // no clip: the corner
        ],
    };
    let buf = backend.rasterize(&list, 10, 10);
    for y in 0..10 {
        for x in 0..10 {
            let expect = ((3..5).contains(&x) && (3..5).contains(&y))
                || (x == 0 && y < 5)
                || (x == 9 && y == 9);
            assert_eq!(
                px(buf, 10, x, y),
                if expect { BLACK } else { WHITE },
                "({x}, {y})"
            );
        }
    }
}

#[test]
fn a_clip_keeps_text_inside_it() {
    // A 16px "M" with its baseline at 12 covers most of a 10 x 10
    // frame; clipped to the middle 4 x 4, only those pixels change.
    let mut backend = test_backend();
    let text = DisplayItem::Text {
        text: "M".to_string(),
        x: -2.0,
        y: 12.0,
        size: 16.0,
        color: Rgba8::rgb(0, 0, 0),
        font: Default::default(),
    };
    let unclipped = backend
        .rasterize(
            &DisplayList {
                items: vec![white_frame(10.0, 10.0), text.clone()],
            },
            10,
            10,
        )
        .to_vec();
    let clipped = backend.rasterize(
        &DisplayList {
            items: vec![
                white_frame(10.0, 10.0),
                DisplayItem::PushClip {
                    x: 3.0,
                    y: 3.0,
                    w: 4.0,
                    h: 4.0,
                },
                text,
                DisplayItem::PopClip,
            ],
        },
        10,
        10,
    );
    let mut inked_inside = 0;
    let mut inked_outside_unclipped = 0;
    for y in 0..10 {
        for x in 0..10 {
            let inside = (3..7).contains(&x) && (3..7).contains(&y);
            if inside {
                assert_eq!(px(clipped, 10, x, y), px(&unclipped, 10, x, y));
                inked_inside += (px(clipped, 10, x, y) != WHITE) as u32;
            } else {
                assert_eq!(px(clipped, 10, x, y), WHITE, "({x}, {y}) outside the clip");
                inked_outside_unclipped += (px(&unclipped, 10, x, y) != WHITE) as u32;
            }
        }
    }
    assert!(inked_inside > 0, "the glyph reaches into the clip");
    assert!(
        inked_outside_unclipped > 0,
        "without the clip the glyph inks outside it"
    );
}

#[test]
fn shaped_runs_are_cached_across_frames_bounded_and_cleared() {
    let mut backend = test_backend();
    let item = |text: &str, size: f32| DisplayItem::Text {
        text: text.to_string(),
        x: 0.0,
        y: 10.0,
        size,
        color: Rgba8::rgb(0, 0, 0),
        font: Default::default(),
    };
    let list = DisplayList {
        items: vec![
            item("hello", 16.0),
            item("hello", 16.0),
            item("hello", 20.0),
        ],
    };
    let first = backend.rasterize(&list, 40, 20).to_vec();
    assert_eq!(backend.shape_cache_len(), 2, "one run per (text, size)");
    let second = backend.rasterize(&list, 40, 20);
    assert_eq!(first, second, "a cached run draws the same pixels");
    assert_eq!(backend.shape_cache_len(), 2);
    // Past the glyph budget the cache starts again.
    backend.text.cached_glyphs = SHAPE_CACHE_GLYPHS - 1;
    backend.rasterize(
        &DisplayList {
            items: vec![item("another", 16.0)],
        },
        40,
        20,
    );
    assert_eq!(backend.shape_cache_len(), 1);
    assert!(backend.text.cached_glyphs <= SHAPE_CACHE_GLYPHS);
    backend.clear_glyph_cache();
    assert_eq!(
        (backend.shape_cache_len(), backend.text.cached_glyphs),
        (0, 0)
    );
}

#[test]
fn a_filtered_group_is_drawn_through_its_operations() {
    // Gap batch E, D52.
    use paint::filter::FilterOp;
    let mut backend = test_backend();
    let filtered = |ops: Vec<FilterOp>| DisplayList {
        items: vec![
            white_frame(60.0, 60.0),
            DisplayItem::PushGroup {
                matrix: Matrix::IDENTITY,
                opacity: 1.0,
                key: group_key(),
                layer: None,
                mask: None,
                filters: Some(ops.into()),
            },
            DisplayItem::Rect {
                x: 20.0,
                y: 20.0,
                w: 20.0,
                h: 20.0,
                color: Rgba8::rgb(255, 0, 0),
            },
            DisplayItem::PopGroup,
        ],
    };
    let ops = |filters: &[style::computed::Filter]| {
        paint::filter::filter_ops(filters, |c| Rgba8 {
            r: (c.r * 255.0) as u8,
            g: (c.g * 255.0) as u8,
            b: (c.b * 255.0) as u8,
            a: (c.a * 255.0) as u8,
        })
    };
    use style::computed::Filter as F;
    // An inverted red is cyan; gray red is a gray.
    let buf = backend
        .rasterize(&filtered(ops(&[F::Invert(1.0)])), 60, 60)
        .to_vec();
    assert_eq!(px(&buf, 60, 30, 30), [0, 255, 255, 255]);
    assert_eq!(px(&buf, 60, 5, 5), WHITE, "nothing drawn stays nothing");
    let buf = backend
        .rasterize(&filtered(ops(&[F::Grayscale(1.0)])), 60, 60)
        .to_vec();
    assert_eq!(px(&buf, 60, 30, 30), [54, 54, 54, 255]);
    // A matrix takes a translucent colour unpremultiplied: half red
    // inverted is half cyan, over white.
    let half = DisplayList {
        items: vec![
            white_frame(60.0, 60.0),
            DisplayItem::PushGroup {
                matrix: Matrix::IDENTITY,
                opacity: 1.0,
                key: group_key(),
                layer: None,
                mask: None,
                filters: Some(ops(&[F::Invert(1.0)]).into()),
            },
            DisplayItem::Rect {
                x: 20.0,
                y: 20.0,
                w: 20.0,
                h: 20.0,
                color: Rgba8 {
                    r: 255,
                    g: 0,
                    b: 0,
                    a: 128,
                },
            },
            DisplayItem::PopGroup,
        ],
    };
    let buf = backend.rasterize(&half, 60, 60).to_vec();
    let p = px(&buf, 60, 30, 30);
    assert!(
        p[0] < 130 && p[0] > 124 && p[1] == 255 && p[2] == 255,
        "{p:?}"
    );
    // A blur reaches past the square, and fades its edge.
    let buf = backend
        .rasterize(&filtered(ops(&[F::Blur(8.0)])), 60, 60)
        .to_vec();
    assert_eq!(px(&buf, 60, 30, 30)[0], 255);
    assert!(px(&buf, 60, 17, 30)[1] < 255, "past the edge");
    assert_eq!(px(&buf, 60, 2, 30), WHITE, "far past it");
    // A drop shadow under it, moved by its offset.
    let shadow = F::DropShadow {
        color: style::computed::Color::rgb8(0, 0, 255),
        x: 10.0,
        y: 10.0,
        blur: 0.0,
    };
    let buf = backend
        .rasterize(&filtered(ops(&[shadow])), 60, 60)
        .to_vec();
    assert_eq!(px(&buf, 60, 30, 30), [255, 0, 0, 255], "the box over it");
    assert_eq!(px(&buf, 60, 45, 45), [0, 0, 255, 255], "the shadow");
    assert_eq!(px(&buf, 60, 15, 15), WHITE);
    // A blurred square moved: what is redrawn is what a whole frame
    // gives, the blur's reach past the square among the damage.
    let moved = |x: f32| DisplayList {
        items: vec![
            white_frame(60.0, 60.0),
            DisplayItem::PushGroup {
                matrix: Matrix::IDENTITY,
                opacity: 1.0,
                key: group_key(),
                layer: None,
                mask: None,
                filters: Some(ops(&[F::Blur(6.0)]).into()),
            },
            DisplayItem::Rect {
                x,
                y: 20.0,
                w: 10.0,
                h: 10.0,
                color: Rgba8::rgb(0, 0, 0),
            },
            DisplayItem::PopGroup,
        ],
    };
    backend.rasterize(&moved(10.0), 60, 60);
    let incremental = backend.rasterize(&moved(30.0), 60, 60).to_vec();
    let whole = test_backend().rasterize(&moved(30.0), 60, 60).to_vec();
    assert_eq!(incremental, whole);
    // A box wholly off the frame casts its shadow onto it, and a
    // box moved off it takes its shadow along.
    let off = |at: f32| DisplayList {
        items: vec![
            white_frame(60.0, 60.0),
            DisplayItem::PushGroup {
                matrix: Matrix::IDENTITY,
                opacity: 1.0,
                key: group_key(),
                layer: None,
                mask: None,
                filters: Some(ops(&[shadow]).into()),
            },
            DisplayItem::Rect {
                x: at,
                y: at,
                w: 20.0,
                h: 20.0,
                color: Rgba8::rgb(255, 0, 0),
            },
            DisplayItem::PopGroup,
        ],
    };
    let mut backend = test_backend();
    let buf = backend.rasterize(&off(-25.0), 60, 60).to_vec();
    assert_eq!(px(&buf, 60, 0, 0), [0, 0, 255, 255], "the shadow");
    assert_eq!(px(&buf, 60, 6, 6), WHITE);
    let buf = backend.rasterize(&off(-31.0), 60, 60).to_vec();
    assert_eq!(px(&buf, 60, 0, 0), WHITE, "gone with the box");
}

#[test]
fn a_wide_spread_shadow_costs_what_shows() {
    // The pipeline fuzz target's timeout input (2026-12-06): two
    // words with `box-shadow: 0 0 0 999px red`, drawn at its widths
    // and scroll offsets, each frame whole. Worked out whole, about
    // 4M pixels a shadow, it took over 30 s under the fuzzer; cut to
    // what shows, a few milliseconds. In a debug build here: 2.0 to
    // 2.4 s worked out whole, 0.03 to 0.04 s cut; the bound between,
    // over ten times the one and a quarter of the other.
    let shadow = |x: f32| DisplayItem::Shadow {
        shape: Box::new(RoundedRect {
            rect: paint::Rect {
                x: x - 999.0,
                y: 8.0 - 999.0,
                w: 9.5 + 1998.0,
                h: 18.0 + 1998.0,
            },
            radii: [(0.0, 0.0); 4],
        }),
        sigma: 0.0,
        inset: false,
        boxed: Box::new(RoundedRect {
            rect: paint::Rect {
                x,
                y: 8.0,
                w: 9.5,
                h: 18.0,
            },
            radii: [(0.0, 0.0); 4],
        }),
        color: Rgba8::rgb(255, 0, 0),
    };
    let began = std::time::Instant::now();
    let mut backend = test_backend();
    // Each frame's words a fraction of a pixel along, as each width
    // lays them out: a new shadow each, none kept from another.
    let mut along = 0.0f32;
    for width in [1u32, 97, 800] {
        for scroll in [0.0f32, 30.0, 1000.0] {
            along += 0.03125;
            let list = DisplayList {
                items: vec![
                    white_frame(width as f32, 64.0),
                    group(Matrix::translate(0.0, -scroll, 0.0), 1.0),
                    shadow(8.0 + along),
                    shadow(30.0 + along),
                    DisplayItem::PopGroup,
                ],
            };
            backend.forget_frame();
            let pixels = backend.rasterize(&list, width, 64);
            // Red where the spread reaches, over the whole frame.
            assert_eq!(&pixels[..4], &[255, 0, 0, 255]);
        }
    }
    let took = began.elapsed();
    assert!(took < std::time::Duration::from_millis(500), "{took:?}");
}

#[test]
fn a_shadow_under_a_scale_is_blurred_at_the_scale() {
    // Gap batch E, D52: a shadow drawn through a group scaling by two
    // is the shadow of twice the size and twice the blur.
    let mut backend = test_backend();
    let shadow = |at: f32, size: f32, sigma: f32| DisplayItem::Shadow {
        shape: Box::new(RoundedRect {
            rect: paint::Rect {
                x: at,
                y: at,
                w: size,
                h: size,
            },
            radii: [(0.0, 0.0); 4],
        }),
        sigma,
        inset: false,
        boxed: Box::new(RoundedRect {
            rect: paint::Rect {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            },
            radii: [(0.0, 0.0); 4],
        }),
        color: Rgba8::rgb(0, 0, 0),
    };
    let scaled = DisplayList {
        items: vec![
            white_frame(100.0, 100.0),
            group(Matrix::scale(2.0, 2.0, 1.0), 1.0),
            shadow(10.0, 20.0, 3.0),
            DisplayItem::PopGroup,
        ],
    };
    let plain = DisplayList {
        items: vec![white_frame(100.0, 100.0), shadow(20.0, 40.0, 6.0)],
    };
    let a = backend.rasterize(&scaled, 100, 100).to_vec();
    let b = backend.rasterize(&plain, 100, 100).to_vec();
    assert_eq!(a, b);
}

#[test]
fn a_masked_group_shows_inside_its_rounded_rectangle_alone() {
    // Gap batch E, D51: a red square under a mask of radius 10 at
    // (10, 10) 40 by 40, over white; scaled by two by a group around.
    let mut backend = test_backend();
    let red = Rgba8::rgb(255, 0, 0);
    let masked = |outer: Matrix| DisplayList {
        items: vec![
            white_frame(120.0, 120.0),
            group(outer, 1.0),
            DisplayItem::PushGroup {
                matrix: Matrix::IDENTITY,
                opacity: 1.0,
                key: group_key(),
                layer: None,
                mask: Some(Box::new(RoundedRect {
                    rect: paint::Rect {
                        x: 10.0,
                        y: 10.0,
                        w: 40.0,
                        h: 40.0,
                    },
                    radii: [(10.0, 10.0); 4],
                })),
                filters: None,
            },
            DisplayItem::Rect {
                x: 0.0,
                y: 0.0,
                w: 60.0,
                h: 60.0,
                color: red,
            },
            DisplayItem::PopGroup,
            DisplayItem::PopGroup,
        ],
    };
    let buf = backend
        .rasterize(&masked(Matrix::IDENTITY), 120, 120)
        .to_vec();
    assert_eq!(px(&buf, 120, 30, 30), [255, 0, 0, 0xff], "inside");
    assert_eq!(px(&buf, 120, 5, 30), WHITE, "outside the rectangle");
    assert_eq!(px(&buf, 120, 11, 11), WHITE, "outside the curve");
    assert_eq!(
        px(&buf, 120, 11, 30),
        [255, 0, 0, 0xff],
        "inside the straight edge"
    );
    let edge = px(&buf, 120, 12, 12);
    assert!(edge[1] > 0 && edge[1] < 255, "the curve blends: {edge:?}");
    // Under a scale the mask scales with the content.
    let buf = backend.rasterize(&masked(Matrix::scale(2.0, 2.0, 1.0)), 120, 120);
    assert_eq!(px(buf, 120, 24, 24), WHITE, "outside the scaled curve");
    assert_eq!(px(buf, 120, 60, 60), [255, 0, 0, 0xff]);
}

#[test]
fn a_paths_inner_contour_the_other_way_round_is_a_hole() {
    // Gap batch E, D50: a 10-pixel square band round a 4-pixel hole.
    let mut backend = test_backend();
    let black = Rgba8::rgb(0, 0, 0);
    let square = |a: f32, b: f32| vec![(a, a), (b, a), (b, b), (a, b)];
    let mut hole = square(3.0, 7.0);
    hole.reverse();
    let list = DisplayList {
        items: vec![
            white_frame(10.0, 10.0),
            DisplayItem::Path {
                contours: vec![square(0.0, 10.0), hole],
                color: black,
            },
        ],
    };
    let buf = backend.rasterize(&list, 10, 10);
    assert_eq!(px(buf, 10, 1, 1), BLACK);
    assert_eq!(px(buf, 10, 5, 5), WHITE, "the hole");
    assert_eq!(px(buf, 10, 8, 5), BLACK);
    // The same way round, the inner contour does not cut it.
    let list = DisplayList {
        items: vec![
            white_frame(10.0, 10.0),
            DisplayItem::Path {
                contours: vec![square(0.0, 10.0), square(3.0, 7.0)],
                color: black,
            },
        ],
    };
    let buf = backend.rasterize(&list, 10, 10);
    assert_eq!(px(buf, 10, 5, 5), BLACK);
}

#[test]
fn polygons_are_anti_aliased_where_quads_are_not() {
    // The same triangle, half of a 10 by 10 square along its
    // diagonal, as a quad and as a polygon: the quad's pixels are
    // all black or white, each by its centre; the polygon's along
    // the diagonal are the two blended by the exact area covered,
    // half, and its whole-pixel edges stay exact.
    let mut backend = test_backend();
    let black = Rgba8::rgb(0, 0, 0);
    let triangle = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)];
    let list = DisplayList {
        items: vec![
            white_frame(10.0, 10.0),
            DisplayItem::Quad {
                points: [triangle[0], triangle[1], triangle[2], triangle[2]],
                color: black,
            },
        ],
    };
    let buf = backend.rasterize(&list, 10, 10);
    for y in 0..10 {
        for x in 0..10 {
            let p = px(buf, 10, x, y);
            assert!(p == BLACK || p == WHITE, "({x}, {y}): {p:?}");
        }
    }
    let list = DisplayList {
        items: vec![
            white_frame(10.0, 10.0),
            DisplayItem::Polygon {
                points: triangle.to_vec(),
                color: black,
            },
        ],
    };
    let buf = backend.rasterize(&list, 10, 10);
    assert_eq!(px(buf, 10, 8, 2), BLACK, "well inside");
    assert_eq!(px(buf, 10, 2, 8), WHITE, "well outside");
    assert_eq!(
        px(buf, 10, 9, 0),
        BLACK,
        "the edge on whole pixels is exact"
    );
    for (x, y) in [(5, 5), (2, 2), (8, 8)] {
        assert_eq!(
            px(buf, 10, x, y),
            [128, 128, 128, 0xff],
            "({x}, {y}) half covered"
        );
    }
    // A pixel the edge crosses off its diagonal takes its exact
    // share: along the edge of the triangle (0, 0), (10, 0),
    // (10, 5), a slope of one half, the pixels alternate a quarter
    // and three quarters covered.
    let list = DisplayList {
        items: vec![
            white_frame(10.0, 10.0),
            DisplayItem::Polygon {
                points: vec![(0.0, 0.0), (10.0, 0.0), (10.0, 5.0)],
                color: black,
            },
        ],
    };
    let buf = backend.rasterize(&list, 10, 10);
    for (x, y, value) in [(0, 0, 191), (1, 0, 64), (2, 1, 191), (3, 1, 64), (2, 0, 0)] {
        assert_eq!(px(buf, 10, x, y), [value, value, value, 0xff], "({x}, {y})");
    }
}

#[test]
fn quads_tile_without_seams_and_respect_the_clip() {
    // Two triangles (as degenerate quads) that share the diagonal of
    // a 10 by 10 square: every pixel is black, no seam along it.
    let mut backend = test_backend();
    let black = Rgba8::rgb(0, 0, 0);
    let list = DisplayList {
        items: vec![
            white_frame(10.0, 10.0),
            DisplayItem::Quad {
                points: [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (10.0, 10.0)],
                color: black,
            },
            DisplayItem::Quad {
                points: [(0.0, 0.0), (10.0, 10.0), (0.0, 10.0), (0.0, 10.0)],
                color: black,
            },
        ],
    };
    let buf = backend.rasterize(&list, 10, 10);
    for y in 0..10 {
        for x in 0..10 {
            assert_eq!(px(buf, 10, x, y), BLACK, "({x}, {y})");
        }
    }
    // Clipped to the middle, a quad covering everything paints only
    // there, and the polygon clipper keeps the corners right.
    let list = DisplayList {
        items: vec![
            white_frame(10.0, 10.0),
            DisplayItem::PushClip {
                x: 3.0,
                y: 3.0,
                w: 4.0,
                h: 4.0,
            },
            DisplayItem::Quad {
                points: [(-5.0, -5.0), (15.0, -5.0), (15.0, 15.0), (-5.0, 15.0)],
                color: black,
            },
            DisplayItem::PopClip,
        ],
    };
    let buf = backend.rasterize(&list, 10, 10);
    for y in 0..10 {
        for x in 0..10 {
            let inside = (3..7).contains(&x) && (3..7).contains(&y);
            assert_eq!(
                px(buf, 10, x, y),
                if inside { BLACK } else { WHITE },
                "({x}, {y})"
            );
        }
    }
    let clipped = clip_polygon(
        &[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)],
        Clip::new(2.0, 2.0, 5.0, 5.0),
    );
    let mut corners = clipped.clone();
    corners.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
    assert_eq!(
        corners,
        vec![(2.0, 2.0), (2.0, 7.0), (7.0, 2.0), (7.0, 7.0)]
    );
    assert!(
        clip_polygon(
            &[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)],
            Clip::new(5.0, 5.0, 1.0, 1.0)
        )
        .len()
            < 3
    );
}

/// A small deterministic generator: xorshift64, so that a failing
/// case names the seed that replays it.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    /// A coordinate from `lo` to `hi`: mostly anywhere between,
    /// sometimes a whole pixel or a hair off one, where rounding
    /// decides.
    fn coord(&mut self, lo: f32, hi: f32) -> f32 {
        let v = lo + (self.next() % 65536) as f32 / 65536.0 * (hi - lo);
        match self.below(6) {
            0 => v.round(),
            1 => v.round() + 1.0 / 4096.0,
            2 => v.round() - 1.0 / 4096.0,
            _ => v,
        }
    }

    fn color(&mut self) -> Rgba8 {
        let a = [255, 255, 200, 128, 30][self.below(5)];
        Rgba8 {
            r: self.next() as u8,
            g: self.next() as u8,
            b: self.next() as u8,
            a,
        }
    }
}

/// A key for a group in a test: every group the same one.
fn group_key() -> GroupKey {
    let document = dom::Document::from_node(&dom::Node::document(Vec::new()));
    GroupKey::Box((document.root(), None))
}

/// A key no other group in any test has.
fn fresh_key() -> GroupKey {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    GroupKey::Document(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

/// A random item for a `w` by `h` frame, of every kind, reaching
/// past the frame's edges now and then: the groups (M19) translate,
/// scale, rotate or fade, and nest or go unmatched as the clips do.
fn random_item(rng: &mut Rng, w: f32, h: f32) -> DisplayItem {
    let (x, y) = (rng.coord(-8.0, w), rng.coord(-8.0, h));
    match rng.below(13) {
        10 => {
            let (dx, dy) = (rng.coord(-20.0, 20.0), rng.coord(-20.0, 20.0));
            let (matrix, opacity) = match rng.below(5) {
                0 => (Matrix::translate(dx, dy, 0.0), 1.0),
                1 => (
                    Matrix::translate(dx, dy, 0.0).then(&Matrix::scale(
                        rng.coord(0.5, 2.5),
                        rng.coord(0.5, 2.5),
                        1.0,
                    )),
                    1.0,
                ),
                2 => (
                    Matrix::translate(x, y, 0.0)
                        .then(&Matrix::rotate_z(rng.coord(-180.0, 180.0)))
                        .then(&Matrix::translate(-x, -y, 0.0)),
                    1.0,
                ),
                3 => (Matrix::translate(dx, dy, 0.0), rng.coord(0.2, 0.95)),
                _ => (
                    Matrix::translate(x, y, 0.0)
                        .then(&Matrix::rotate_z(rng.coord(-180.0, 180.0)))
                        .then(&Matrix::scale(rng.coord(0.5, 2.0), 1.0, 1.0))
                        .then(&Matrix::translate(-x, -y, 0.0)),
                    rng.coord(0.2, 0.95),
                ),
            };
            // A layer now and then (M19), of every reason, under a
            // key the test's lists share, so that one list's layer
            // serves the next.
            let layer = [
                None,
                None,
                Some(LayerReason::Transformed),
                Some(LayerReason::WillChange),
                Some(LayerReason::Scrolled),
            ][rng.below(5)];
            DisplayItem::PushGroup {
                matrix,
                opacity,
                key: GroupKey::Document(rng.below(6) as u32),
                layer,
                mask: None,
                filters: None,
            }
        }
        11..=12 => DisplayItem::PopGroup,
        0..=1 => DisplayItem::Rect {
            x,
            y,
            w: rng.coord(0.0, w / 3.0),
            h: rng.coord(0.0, h / 3.0),
            color: rng.color(),
        },
        2 => DisplayItem::Border {
            x,
            y,
            w: rng.coord(0.0, w / 3.0),
            h: rng.coord(0.0, h / 3.0),
            widths: [
                rng.coord(0.0, 6.0),
                rng.coord(0.0, 6.0),
                rng.coord(0.0, 6.0),
                rng.coord(0.0, 6.0),
            ],
            color: rng.color(),
        },
        3 => DisplayItem::Text {
            text: ["Ag", "hello", "M", "x y z", "\u{5d0}\u{5d1}"][rng.below(5)].to_string(),
            x,
            y: rng.coord(4.0, h + 8.0),
            size: [8.0, 12.5, 16.0, 23.0][rng.below(4)],
            color: rng.color(),
            font: Default::default(),
        },
        // A run's shadow (D56), its blur reaching past its ink.
        4 => DisplayItem::TextShadow {
            text: ["Ag", "hello", "M", "x y z"][rng.below(4)].to_string(),
            x,
            y: rng.coord(4.0, h + 8.0),
            size: [8.0, 12.5, 16.0, 23.0][rng.below(4)],
            font: Default::default(),
            sigma: [0.0, 1.0, 3.5][rng.below(3)],
            color: rng.color(),
        },
        5 => {
            let (dx, dy) = (rng.coord(1.0, 20.0), rng.coord(1.0, 12.0));
            let skew = rng.coord(-6.0, 6.0);
            DisplayItem::Quad {
                points: [
                    (x, y),
                    (x + dx, y),
                    (x + dx + skew, y + dy),
                    (x + skew, y + dy),
                ],
                color: rng.color(),
            }
        }
        6 => {
            let points = (0..3 + rng.below(3))
                .map(|k| {
                    let angle = k as f32 * 1.3;
                    let r = rng.coord(2.0, 14.0);
                    (x + r * angle.cos(), y + r * angle.sin())
                })
                .collect();
            DisplayItem::Polygon {
                points,
                color: rng.color(),
            }
        }
        7..=8 => DisplayItem::PushClip {
            x,
            y,
            w: rng.coord(0.0, w),
            h: rng.coord(0.0, h),
        },
        // An image (M23.2) now and then, turned or not, its pixels
        // there or still coming.
        _ if rng.below(2) == 0 => {
            let mut picture = picture(
                rng.below(3) as u64,
                3,
                2,
                &[RED, GREEN, BLUE, WHITE, BLACK, [0x40, 0x20, 0x10, 0x80]],
            );
            picture.orientation = [
                Orientation::Normal,
                Orientation::Rotate90,
                Orientation::FlipHorizontal,
            ][rng.below(3)];
            if rng.below(5) == 0 {
                picture.pixels = None;
            }
            if rng.below(2) == 0 {
                DisplayItem::Image {
                    x,
                    y,
                    w: rng.coord(0.0, w / 2.0),
                    h: rng.coord(0.0, h / 2.0),
                    image: picture,
                    sharp: rng.below(2) == 0,
                }
            } else {
                DisplayItem::Pattern {
                    x,
                    y,
                    w: rng.coord(0.0, w / 2.0),
                    h: rng.coord(0.0, h / 2.0),
                    tile: [
                        x + rng.coord(-6.0, 6.0),
                        y + rng.coord(-6.0, 6.0),
                        rng.coord(1.0, 9.0),
                        rng.coord(1.0, 9.0),
                    ],
                    gap: [
                        [0.0, rng.coord(0.0, 3.0)][rng.below(2)],
                        [0.0, rng.coord(0.0, 3.0)][rng.below(2)],
                    ],
                    repeat: [rng.below(3) > 0, rng.below(3) > 0],
                    image: picture,
                    sharp: rng.below(2) == 0,
                }
            }
        }
        _ => DisplayItem::PopClip,
    }
}

/// `n` random items over a background: a white frame, nothing, or
/// a translucent rectangle over part of it, so that what a raster
/// starts from shows.
fn random_list(rng: &mut Rng, n: usize, w: u32, h: u32) -> DisplayList {
    let background = match rng.below(4) {
        0 | 1 => white_frame(w as f32, h as f32),
        2 => DisplayItem::PopClip,
        _ => DisplayItem::Rect {
            x: rng.coord(0.0, w as f32 / 2.0),
            y: rng.coord(0.0, h as f32 / 2.0),
            w: w as f32 / 2.0,
            h: h as f32 / 2.0,
            color: Rgba8 {
                r: 90,
                g: 200,
                b: 20,
                a: 128,
            },
        },
    };
    let mut items = vec![background];
    items.extend((0..n).map(|_| random_item(rng, w as f32, h as f32)));
    // Now and then the last items filtered (gap batch E, D52): a
    // drop shadow moved either way, past the frame's edge too, or a
    // colour matrix; blurs are another test's, a blur's sums being
    // exact only to a level wherever its scratch starts.
    if rng.below(3) == 0 {
        use paint::filter::FilterOp;
        let from = 1 + rng.below(items.len());
        let op = if rng.below(3) == 0 {
            paint::filter::filter_ops(&[style::computed::Filter::Invert(1.0)], |_| {
                Rgba8::rgb(0, 0, 0)
            })[0]
                .clone()
        } else {
            FilterOp::DropShadow {
                x: rng.coord(-(w as f32), w as f32).round(),
                y: rng.coord(-(h as f32), h as f32).round(),
                sigma: 0.0,
                color: rng.color(),
            }
        };
        items.insert(
            from,
            DisplayItem::PushGroup {
                matrix: Matrix::IDENTITY,
                opacity: 1.0,
                key: fresh_key(),
                layer: None,
                mask: None,
                filters: Some(vec![op].into()),
            },
        );
        items.push(DisplayItem::PopGroup);
    }
    DisplayList { items }
}

#[test]
fn redrawing_a_rectangle_gives_a_whole_rasters_pixels_there_and_touches_nothing_else() {
    // Whatever the frame held, drawing a list again inside a
    // rectangle of whole pixels leaves there what a whole raster of
    // the list has, byte for byte, and every pixel outside as it
    // was (M13.3): what each damaged rectangle relies on, for every
    // kind of item across its edge or inside it.
    let (w, h) = (96u32, 64u32);
    let mut backend = test_backend();
    for seed in 1..=1500u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let n = 1 + rng.below(12);
        let list = random_list(&mut rng, n, w, h);
        let n = rng.below(8);
        let before = random_list(&mut rng, n, w, h);
        let x0 = rng.below(w as usize) as u32;
        let y0 = rng.below(h as usize) as u32;
        let rect = PixelRect {
            x0,
            y0,
            x1: x0 + 1 + rng.below((w - x0) as usize) as u32,
            y1: y0 + 1 + rng.below((h - y0) as usize) as u32,
        };
        // The layers are brought to `list` again after the raster
        // of `before`, as a raster of `list` would bring them, so
        // that the redraw composites them as the whole raster did:
        // a group held as a layer and one drawn otherwise differ
        // where the layer is resampled; and a layer drawn again
        // where its items changed must come out as one drawn anew.
        backend.forget_frame();
        let whole = backend.rasterize(&list, w, h).to_vec();
        backend.forget_last_frame();
        let old = backend.rasterize(&before, w, h).to_vec();
        let mut pixmap = tiny_skia::Pixmap::new(w, h).expect("a frame");
        pixmap.data_mut().copy_from_slice(&old);
        backend.frame += 1;
        backend.doubled = doubled_keys(&list.items);
        let base = State::new(w, h);
        let frame = backend.frame;
        backend.layers.mark(&list.items, &base, frame);
        let (mut seen, mut extra) = (HashSet::new(), Vec::new());
        backend.update_layers(&list.items, &base, &base, &mut seen, &mut extra);
        backend.redraw(&mut pixmap, &list.items, &[rect], None);
        for y in 0..h as usize {
            for x in 0..w as usize {
                let inside = (rect.x0 as usize..rect.x1 as usize).contains(&x)
                    && (rect.y0 as usize..rect.y1 as usize).contains(&y);
                let expect = if inside { &whole } else { &old };
                assert_eq!(
                    px(pixmap.data(), w as usize, x, y),
                    px(expect, w as usize, x, y),
                    "seed {seed}: ({x}, {y}), {} {rect:?}, list {:?}",
                    if inside { "inside" } else { "outside" },
                    list.items
                );
            }
        }
    }
}

/// How many seeds a random test of the damage runs: 300, or as many
/// as MIREL_RENDER_SEEDS says (a long run's, by hand).
fn seeds() -> u64 {
    std::env::var("MIREL_RENDER_SEEDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300)
}

/// Whether the random tests of the damage classify what differs
/// rather than stop at it (MIREL_RENDER_CLASSIFY, a long run's, by
/// hand): a frame a level apart at most counts as a resampling's
/// last bit (G259), anything more fails.
fn classify() -> bool {
    std::env::var_os("MIREL_RENDER_CLASSIFY").is_some()
}

/// How many pixels of two rasters differ.
fn pixels_apart(a: &[u8], b: &[u8]) -> usize {
    a.chunks(4).zip(b.chunks(4)).filter(|(x, y)| x != y).count()
}

/// The most two rasters' channels differ by.
fn most_apart(a: &[u8], b: &[u8]) -> i32 {
    a.iter()
        .zip(b)
        .map(|(x, y)| (i32::from(*x) - i32::from(*y)).abs())
        .max()
        .unwrap_or(0)
}

/// A frame drawn from `before`'s, then `after`'s, by one backend, and
/// a whole raster of `after` by another.
fn after_and_whole(
    before: &[DisplayItem],
    after: &[DisplayItem],
    w: u32,
    h: u32,
) -> (Vec<u8>, Vec<u8>) {
    let mut retained = test_backend();
    retained.rasterize(
        &DisplayList {
            items: before.to_vec(),
        },
        w,
        h,
    );
    let drawn = retained
        .rasterize(
            &DisplayList {
                items: after.to_vec(),
            },
            w,
            h,
        )
        .to_vec();
    let mut whole = test_backend();
    (
        drawn,
        whole
            .rasterize(
                &DisplayList {
                    items: after.to_vec(),
                },
                w,
                h,
            )
            .to_vec(),
    )
}

#[test]
fn a_filters_reach_under_any_matrix_holds_what_it_draws() {
    // 2026-12-09: a drop shadow of (-24, 45) in a group turned 25
    // degrees landed 51 pixels from its item, past a damage grown by
    // the shadow's reach along the group's own axes, 45. Under
    // turned, skewed and scaled matrices, shadows offset any way,
    // blurs and both chained: every pixel an item put in changes,
    // its shadow's too, lies in the damage of putting it in.
    let (w, h) = (160u32, 120u32);
    let mut changed = 0;
    for seed in 1..=400u64 {
        let mut rng = Rng(seed.wrapping_mul(0xd1b5_4a32_d192_ed03));
        let (a, b) = (rng.coord(-1.6, 1.6), rng.coord(-1.6, 1.6));
        let (c, d) = (rng.coord(-1.6, 1.6), rng.coord(-1.6, 1.6));
        if (a * d - b * c).abs() < 0.2 {
            continue;
        }
        let (cx, cy) = (rng.coord(30.0, 130.0), rng.coord(20.0, 100.0));
        let mut m = [0.0f32; 16];
        m[0] = a;
        m[1] = b;
        m[4] = c;
        m[5] = d;
        m[10] = 1.0;
        m[12] = cx;
        m[13] = cy;
        m[15] = 1.0;
        use paint::filter::FilterOp;
        let shadow = FilterOp::DropShadow {
            x: rng.coord(-40.0, 40.0).round(),
            y: rng.coord(-40.0, 40.0).round(),
            sigma: [0.0, 0.0, 1.5, 3.0][rng.below(4)],
            color: Rgba8 {
                r: 20,
                g: 40,
                b: 200,
                a: 255,
            },
        };
        let filters = match rng.below(3) {
            0 => vec![shadow],
            1 => vec![FilterOp::Blur(rng.coord(0.5, 3.0))],
            _ => vec![shadow, FilterOp::Blur(rng.coord(0.5, 2.0))],
        };
        let mut list = |with: bool| {
            let mut items = vec![
                white_frame(w as f32, h as f32),
                DisplayItem::PushGroup {
                    matrix: Matrix(m),
                    opacity: 1.0,
                    key: group_key(),
                    layer: None,
                    mask: None,
                    filters: None,
                },
                DisplayItem::PushGroup {
                    matrix: Matrix::IDENTITY,
                    opacity: 1.0,
                    key: group_key(),
                    layer: None,
                    mask: None,
                    filters: Some(filters.clone().into()),
                },
            ];
            if with {
                items.push(DisplayItem::Rect {
                    x: rng.coord(-20.0, 10.0),
                    y: rng.coord(-20.0, 10.0),
                    w: 12.0,
                    h: 9.0,
                    color: Rgba8 {
                        r: 200,
                        g: 30,
                        b: 30,
                        a: 255,
                    },
                });
            }
            items.push(DisplayItem::PopGroup);
            items.push(DisplayItem::PopGroup);
            items
        };
        let (before, after) = (list(false), list(true));
        let (mut one, mut other) = (test_backend(), test_backend());
        let was = one
            .rasterize(
                &DisplayList {
                    items: before.clone(),
                },
                w,
                h,
            )
            .to_vec();
        let now = other
            .rasterize(
                &DisplayList {
                    items: after.clone(),
                },
                w,
                h,
            )
            .to_vec();
        let damage = damaged(&mut one.text, &before, &after, w, h, None);
        for y in 0..h {
            for x in 0..w {
                let k = ((y * w + x) * 4) as usize;
                if was[k..k + 4] != now[k..k + 4] {
                    changed += 1;
                    assert!(
                        damage
                            .iter()
                            .any(|r| (r.x0..r.x1).contains(&x) && (r.y0..r.y1).contains(&y)),
                        "seed {seed}: ({x}, {y}) changed outside the damage {damage:?} under {m:?} with {filters:?}"
                    );
                }
            }
        }
    }
    assert!(changed > 10_000, "{changed} pixels changed in all");
}

#[test]
fn a_shadow_in_a_turned_group_is_drawn_whatever_else_the_group_holds() {
    // 2026-12-09 (random edits, seed 149): a turned group, drawn in
    // its own coordinates, its scratch the reach of its items, which
    // did not count what a filter inside carries them to: the drop
    // shadow of a text's shadow, 33 pixels from it, was cut at the
    // scratch's edge, unless an item far off (a quad, off the frame)
    // stretched the reach past it. Taking that quad out drew the
    // shadow anew where no damage was.
    let (w, h) = (160u32, 120u32);
    let turned = |m: [f32; 16]| DisplayItem::PushGroup {
        matrix: Matrix(m),
        opacity: 1.0,
        key: group_key(),
        layer: None,
        mask: None,
        filters: None,
    };
    let mut after = vec![
        turned([
            0.8482219, 0.529641, 0.0, 0.0, -0.529641, 0.8482219, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0,
            50.582535, -43.964653, 0.0, 1.0,
        ]),
        DisplayItem::PushGroup {
            matrix: Matrix::IDENTITY,
            opacity: 1.0,
            key: group_key(),
            layer: None,
            mask: None,
            filters: Some(
                vec![paint::filter::FilterOp::DropShadow {
                    x: -33.0,
                    y: 0.0,
                    sigma: 0.0,
                    color: Rgba8 {
                        r: 79,
                        g: 229,
                        b: 134,
                        a: 30,
                    },
                }]
                .into(),
            ),
        },
        DisplayItem::TextShadow {
            text: "Ag".into(),
            x: 111.0,
            y: 88.69562,
            size: 8.0,
            font: Default::default(),
            sigma: 1.0,
            color: Rgba8 {
                r: 141,
                g: 60,
                b: 218,
                a: 200,
            },
        },
        turned([
            -0.23124467,
            0.9728956,
            0.0,
            0.0,
            -0.9728956,
            -0.23124467,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0,
            0.0,
            38.914803,
            19.251083,
            0.0,
            1.0,
        ]),
    ];
    let mut before = after.clone();
    before.push(DisplayItem::Quad {
        points: [(108.0, 24.0), (122.0, 24.0), (122.0, 33.3), (108.0, 33.3)],
        color: Rgba8 {
            r: 230,
            g: 155,
            b: 174,
            a: 255,
        },
    });
    after.push(DisplayItem::PopGroup);
    before.push(DisplayItem::PopGroup);
    let (mut one, mut other) = (test_backend(), test_backend());
    let shown = one
        .rasterize(
            &DisplayList {
                items: before.clone(),
            },
            w,
            h,
        )
        .to_vec();
    assert!(
        shown
            == other.rasterize(
                &DisplayList {
                    items: after.clone()
                },
                w,
                h
            ),
        "the quad, off the frame, changed the pixels"
    );
    let (drawn, whole) = after_and_whole(&before, &after, w, h);
    assert!(
        drawn == whole,
        "the frame drawn from the last is not a whole raster's"
    );
}

#[test]
fn a_path_across_a_redraws_edge_in_a_filtered_group_is_drawn_as_whole() {
    // 2026-12-09 (random edits, seed 166): a rectangle moved in an
    // inverted group, the damage across a translucent quad drawn
    // after it; the group's scratch was cut to the damage, whose
    // edge cut the quad, which tiny-skia then anti-aliased as no
    // whole raster does: two pixels a whole alpha off.
    let (w, h) = (160u32, 120u32);
    let invert = paint::filter::filter_ops(&[style::computed::Filter::Invert(1.0)], |_| {
        Rgba8::rgb(0, 0, 0)
    });
    let list = |y: f32| {
        vec![
            DisplayItem::PushGroup {
                matrix: Matrix::IDENTITY,
                opacity: 1.0,
                key: group_key(),
                layer: None,
                mask: None,
                filters: Some(invert.clone().into()),
            },
            DisplayItem::Rect {
                x: 73.0,
                y,
                w: 41.999756,
                h: 9.830811,
                color: Rgba8 {
                    r: 39,
                    g: 195,
                    b: 22,
                    a: 128,
                },
            },
            DisplayItem::Quad {
                points: [
                    (82.000244, 39.999756),
                    (88.00049, 39.999756),
                    (93.00049, 48.99951),
                    (87.000244, 48.99951),
                ],
                color: Rgba8 {
                    r: 185,
                    g: 64,
                    b: 194,
                    a: 30,
                },
            },
            DisplayItem::PopGroup,
        ]
    };
    let (drawn, whole) = after_and_whole(&list(34.658203), &list(27.128906), w, h);
    assert!(
        drawn == whole,
        "the frame drawn from the last is not a whole raster's"
    );
}

fn turned_group(m: [f32; 16], opacity: f32, key: u32, layer: Option<LayerReason>) -> DisplayItem {
    DisplayItem::PushGroup {
        matrix: Matrix(m),
        opacity,
        key: GroupKey::Document(key),
        layer,
        mask: None,
        filters: None,
    }
}

#[test]
fn a_layer_made_where_a_doubled_key_was_drawn_through_damages_its_shadow_too() {
    // 2026-12-09 (random edits, seed 4289): two groups sharing a key
    // in a drop shadow's group; the second taken out, the first is a
    // layer now, laid at a fraction of a pixel where it was drawn
    // through. The damage of the change was its reach, not grown by
    // the shadow around it: the shadow's copy, 28 levels apart, was
    // left as it was.
    let (w, h) = (160u32, 120u32);
    let shadow = DisplayItem::PushGroup {
        matrix: Matrix::IDENTITY,
        opacity: 1.0,
        key: group_key(),
        layer: None,
        mask: None,
        filters: Some(
            vec![paint::filter::FilterOp::DropShadow {
                x: 19.0,
                y: -23.0,
                sigma: 0.0,
                color: Rgba8 {
                    r: 252,
                    g: 113,
                    b: 95,
                    a: 255,
                },
            }]
            .into(),
        ),
    };
    let mut moved = [0.0f32; 16];
    moved[0] = 1.0;
    moved[5] = 1.0;
    moved[10] = 1.0;
    moved[12] = 11.702881;
    moved[13] = 15.0;
    moved[15] = 1.0;
    let mut scaled = moved;
    scaled[0] = 2.0;
    scaled[5] = 1.9997559;
    scaled[12] = 9.000244;
    scaled[13] = 5.4260254;
    let start = vec![
        shadow,
        turned_group(moved, 1.0, 4, Some(LayerReason::Transformed)),
        DisplayItem::Polygon {
            points: vec![
                (21.369263, 37.0),
                (10.490348, 45.96961),
                (4.0754175, 39.361164),
                (5.655408, 34.778446),
                (9.162813, 34.807808),
            ],
            color: Rgba8 {
                r: 73,
                g: 185,
                b: 64,
                a: 255,
            },
        },
        DisplayItem::PopGroup,
    ];
    let mut before = start.clone();
    before.push(turned_group(scaled, 1.0, 4, Some(LayerReason::WillChange)));
    let mut after = start;
    after.push(DisplayItem::Quad {
        points: [
            (99.0, 14.000244),
            (108.000244, 14.000244),
            (113.0, 23.425308),
            (103.999756, 23.425308),
        ],
        color: Rgba8 {
            r: 90,
            g: 202,
            b: 83,
            a: 200,
        },
    });
    let (drawn, whole) = after_and_whole(&before, &after, w, h);
    assert!(
        drawn == whole,
        "the frame drawn from the last is not a whole raster's"
    );
}

#[test]
fn an_item_short_of_a_clips_edge_in_the_clips_pixel_is_damage() {
    // 2026-12-09 (an item put in, seed 2808): a clip whose edge is a
    // third of the way into a pixel, a translucent rectangle ending a
    // sixth of the way into it: apart, so no damage, but both cover
    // the pixel in part, and drawing it multiplies the two, seven
    // levels through an inverted group.
    let (w, h) = (160u32, 120u32);
    let invert = paint::filter::filter_ops(&[style::computed::Filter::Invert(1.0)], |_| {
        Rgba8::rgb(0, 0, 0)
    });
    let before = vec![
        DisplayItem::PushClip {
            x: 149.43848,
            y: 9.999756,
            w: 92.214355,
            h: 5.000244,
        },
        DisplayItem::PushGroup {
            matrix: Matrix::IDENTITY,
            opacity: 1.0,
            key: group_key(),
            layer: None,
            mask: None,
            filters: Some(invert.into()),
        },
    ];
    let mut after = before.clone();
    after.push(DisplayItem::Rect {
        x: 144.0,
        y: 12.999756,
        w: 5.1576996,
        h: 3.9997559,
        color: Rgba8 {
            r: 221,
            g: 240,
            b: 65,
            a: 30,
        },
    });
    let (drawn, whole) = after_and_whole(&before, &after, w, h);
    assert!(
        drawn == whole,
        "the frame drawn from the last is not a whole raster's"
    );
}

#[test]
#[should_panic(expected = "G259")]
fn g259_a_turned_scratch_samples_where_its_items_reach() {
    // G259, expected to fail until it is fixed (then this test fails
    // the other way: take the marker off). Random edits' seed 602: a
    // translucent turned group draws in its own coordinates into a
    // scratch where its items reach; a rectangle off the frame taken
    // out moves it, and the turned groups inside sample their texels
    // a last bit elsewhere: a pixel a level apart, where no damage
    // is.
    let (w, h) = (160u32, 120u32);
    let start = vec![
        turned_group(
            [
                0.5057732, 0.8626665, 0.0, 0.0, -0.8626665, 0.5057732, 0.0, 0.0, 0.0, 0.0, 1.0,
                0.0, 42.075893, -69.542786, 0.0, 1.0,
            ],
            0.7514969,
            1,
            None,
        ),
        turned_group(
            [
                -0.9975644,
                -0.069752224,
                0.0,
                0.0,
                0.069752224,
                -0.9975644,
                0.0,
                0.0,
                0.0,
                0.0,
                0.99999994,
                0.0,
                125.81979,
                5.174706,
                0.0,
                1.0,
            ],
            1.0,
            4,
            None,
        ),
        turned_group(
            [
                -0.9861018,
                0.16614228,
                0.0,
                0.0,
                -0.16614228,
                -0.9861018,
                0.0,
                0.0,
                0.0,
                0.0,
                1.0,
                0.0,
                123.066986,
                29.705635,
                0.0,
                1.0,
            ],
            1.0,
            0,
            None,
        ),
        DisplayItem::Text {
            text: "hello".into(),
            x: 133.84998,
            y: 87.000244,
            size: 16.0,
            color: Rgba8 {
                r: 84,
                g: 192,
                b: 131,
                a: 255,
            },
            font: Default::default(),
        },
        DisplayItem::PopGroup,
    ];
    let mut before = start.clone();
    before.push(DisplayItem::Rect {
        x: 94.999756,
        y: 30.0,
        w: 26.0,
        h: 9.999756,
        color: Rgba8 {
            r: 119,
            g: 133,
            b: 116,
            a: 128,
        },
    });
    let (drawn, whole) = after_and_whole(&before, &start, w, h);
    assert!(
        drawn == whole,
        "G259: the frame drawn from the last is a level apart"
    );
}

#[test]
#[should_panic(expected = "G259")]
fn g259_a_pattern_in_a_layer_made_again_keeps_its_place() {
    // G259, expected to fail until it is fixed (then take the marker
    // off). An item put in, seed 2119: a rectangle put in a layer
    // inside a turned will-change layer grows the outer one's reach;
    // made again at another origin, the pattern in it comes out
    // elsewhere, 255 levels apart, far from the rectangle. Damaged
    // whole, so nothing goes stale; but a pattern jumps when nothing
    // about it changed.
    let (w, h) = (160u32, 120u32);
    let start = vec![
        turned_group(
            [
                0.64278764,
                0.76604444,
                0.0,
                0.0,
                -0.76604444,
                0.64278764,
                0.0,
                0.0,
                0.0,
                0.0,
                1.0,
                0.0,
                85.063934,
                26.609344,
                0.0,
                1.0,
            ],
            1.0,
            2,
            Some(LayerReason::WillChange),
        ),
        DisplayItem::Pattern {
            x: 74.80542,
            y: 1.9997559,
            w: 65.0,
            h: 56.986084,
            tile: [80.805176, -3.0004883, 4.9556885, 1.2438965],
            gap: [0.0, 1.3586426],
            repeat: [false, true],
            image: picture(
                2,
                3,
                2,
                &[RED, GREEN, BLUE, WHITE, BLACK, [0x40, 0x20, 0x10, 0x80]],
            ),
            sharp: false,
        },
        turned_group(
            [
                0.94552,
                -0.32556412,
                0.0,
                0.0,
                0.32556412,
                0.94552,
                0.0,
                0.0,
                0.0,
                0.0,
                1.0,
                0.0,
                -34.968822,
                11.031326,
                0.0,
                1.0,
            ],
            1.0,
            0,
            Some(LayerReason::Scrolled),
        ),
    ];
    let mut after = start.clone();
    let put = DisplayItem::Rect {
        x: 2.0,
        y: 76.000244,
        w: 13.000244,
        h: 18.39531,
        color: Rgba8 {
            r: 22,
            g: 208,
            b: 83,
            a: 255,
        },
    };
    after.push(put);
    let (mut one, mut other) = (test_backend(), test_backend());
    let was = one
        .rasterize(
            &DisplayList {
                items: start.clone(),
            },
            w,
            h,
        )
        .to_vec();
    let now = other
        .rasterize(
            &DisplayList {
                items: after.clone(),
            },
            w,
            h,
        )
        .to_vec();
    let lists = damaged(&mut one.text, &start, &after, w, h, None);
    let jumped = (0..h).any(|y| {
        (0..w).any(|x| {
            let k = ((y * w + x) * 4) as usize;
            was[k..k + 4] != now[k..k + 4]
                && !lists
                    .iter()
                    .any(|r| (r.x0..r.x1).contains(&x) && (r.y0..r.y1).contains(&y))
        })
    });
    assert!(
        !jumped,
        "G259: the pattern moved outside what the rectangle reaches"
    );
}

#[test]
fn a_redraw_in_a_blurred_group_draws_what_reaches_its_region_alone() {
    // 2026-12-10: a redraw of part of a frame drew every item of a
    // filtered group into its scratch, laid where the whole group's
    // lies, though only the region and what the filters read from
    // around it are read after (Proton's paint, 36% more a frame).
    // A translucent rectangle of a grid of 160 recoloured, in a
    // group blurred, shadowed or both, kept, scaled or turned: the
    // frame from the last is a whole raster's, and draws at most 64
    // of the grid, under a filter reaching a few pixels, or some
    // fewer than all of it, under a shadow reaching two columns
    // (whose region, grown by its reach every way, is most of the
    // grid). The shadow of (48, 0) falls from the rectangle
    // two to the left in the group's coordinates, and under the
    // quarter turn from the one two above in the raster's: a region
    // grown across alone, by the offset as the group has it, misses
    // it.
    use paint::filter::FilterOp;
    let (w, h) = (480u32, 400u32);
    let shadow = |x: f32, y: f32, sigma: f32| FilterOp::DropShadow {
        x,
        y,
        sigma,
        color: Rgba8::rgb(0, 0, 0),
    };
    let filters = [
        (vec![FilterOp::Blur(3.0)], 64),
        (vec![shadow(7.0, -5.0, 2.5)], 64),
        (vec![FilterOp::Blur(1.5), shadow(7.0, -5.0, 2.5)], 64),
        (vec![shadow(48.0, 0.0, 0.0)], 159),
        (vec![shadow(48.0, 0.0, 1.0), FilterOp::Blur(0.5)], 159),
    ];
    let turned = |degrees: f32| {
        Matrix::translate(240.0, 200.0, 0.0)
            .then(&Matrix::rotate_z(degrees))
            .then(&Matrix::translate(-240.0, -200.0, 0.0))
    };
    let matrices = [
        Matrix::IDENTITY,
        Matrix::scale(1.5, 1.25, 1.0),
        turned(20.0),
        turned(90.0),
    ];
    let rect = |i: usize, shade: u8| DisplayItem::Rect {
        x: 48.0 + (i % 16) as f32 * 24.0,
        y: 80.0 + (i / 16) as f32 * 24.0,
        w: 14.0,
        h: 14.0,
        color: Rgba8 {
            a: 160,
            ..Rgba8::rgb(shade, (40 + i * 5 % 200) as u8, (200 - i % 160) as u8)
        },
    };
    for (filters, most) in &filters {
        for matrix in matrices {
            let mut items = vec![DisplayItem::PushGroup {
                matrix,
                opacity: 1.0,
                key: fresh_key(),
                layer: None,
                mask: None,
                filters: Some(filters.clone().into()),
            }];
            items.extend((0..160).map(|i| rect(i, 30)));
            items.push(DisplayItem::PopGroup);
            let mut list = DisplayList { items };
            let mut retained = test_backend();
            retained.rasterize(&list, w, h);
            list.items[1 + 72] = rect(72, 250);
            DRAWN.with(|d| d.set(0));
            let pixels = retained.rasterize(&list, w, h).to_vec();
            let drawn = DRAWN.with(std::cell::Cell::get);
            let mut whole = test_backend();
            let want = whole.rasterize(&list, w, h).to_vec();
            assert!(
                pixels == want,
                "{filters:?} through {matrix:?}: {} pixels apart",
                pixels_apart(&pixels, &want)
            );
            assert!(
                drawn <= *most,
                "{filters:?} through {matrix:?}: {drawn} of 160 drawn"
            );
        }
    }
}

#[test]
fn a_group_at_no_opacity_draws_nothing_and_changes_no_pixel() {
    // 2026-12-10: Proton's group the viewport's size at opacity 0.
    // A frame with it over a grid, drawn whole and from the last
    // after a rectangle under it changes, is the frame without it,
    // and nothing of it is drawn.
    let (w, h) = (160u32, 120u32);
    let rect = |i: usize, shade: u8| DisplayItem::Rect {
        x: 8.0 + (i % 8) as f32 * 18.0,
        y: 8.0 + (i / 8) as f32 * 18.0,
        w: 12.0,
        h: 12.0,
        color: Rgba8::rgb(shade, 90, 160),
    };
    let grid = |shade: u8| -> Vec<DisplayItem> {
        (0..30)
            .map(|i| rect(i, if i == 12 { shade } else { 40 }))
            .collect()
    };
    let with = |shade: u8, matrix: Matrix| {
        let mut items = grid(shade);
        items.push(DisplayItem::PushGroup {
            matrix,
            opacity: 0.0,
            key: fresh_key(),
            layer: None,
            mask: None,
            filters: None,
        });
        items.push(DisplayItem::Rect {
            x: 0.0,
            y: 0.0,
            w: w as f32,
            h: h as f32,
            color: Rgba8::rgb(250, 10, 10),
        });
        items.push(DisplayItem::PopGroup);
        DisplayList { items }
    };
    for matrix in [Matrix::IDENTITY, Matrix::rotate_z(10.0)] {
        let mut retained = test_backend();
        let mut plain = test_backend();
        assert_eq!(
            retained.rasterize(&with(40, matrix), w, h).to_vec(),
            plain
                .rasterize(&DisplayList { items: grid(40) }, w, h)
                .to_vec()
        );
        DRAWN.with(|d| d.set(0));
        let pixels = retained.rasterize(&with(220, matrix), w, h).to_vec();
        assert_eq!(DRAWN.with(std::cell::Cell::get), 1, "{matrix:?}");
        plain.forget_frame();
        let want = plain
            .rasterize(&DisplayList { items: grid(220) }, w, h)
            .to_vec();
        assert!(pixels == want, "{matrix:?}");
    }
}

#[test]
fn a_turned_group_that_cannot_land_in_a_redrawn_region_is_not_drawn() {
    // 2026-12-10, the Verge's turned and blurred image below the
    // fold: a frame from the last after a rectangle across the
    // frame from the group changes is a whole raster's, and draws
    // the frame's background and the rectangle alone.
    let (w, h) = (160u32, 120u32);
    let key = fresh_key();
    let list = |shade: u8| DisplayList {
        items: vec![
            white_frame(w as f32, h as f32),
            rect(4.0, 4.0, 10.0, 10.0, Rgba8::rgb(shade, 20, 20)),
            DisplayItem::PushGroup {
                matrix: Matrix::translate(130.0, 95.0, 0.0)
                    .then(&Matrix::rotate_z(20.0))
                    .then(&Matrix::translate(-130.0, -95.0, 0.0)),
                opacity: 1.0,
                key,
                layer: None,
                mask: None,
                filters: Some(vec![FilterOp::Blur(2.0)].into()),
            },
            rect(115.0, 87.0, 30.0, 16.0, Rgba8::rgb(20, 40, 220)),
            DisplayItem::PopGroup,
        ],
    };
    let mut retained = test_backend();
    retained.rasterize(&list(30), w, h);
    DRAWN.with(|d| d.set(0));
    let pixels = retained.rasterize(&list(220), w, h).to_vec();
    assert_eq!(DRAWN.with(std::cell::Cell::get), 2);
    let mut whole = test_backend();
    assert!(pixels == whole.rasterize(&list(220), w, h));
}

#[test]
fn a_turned_groups_fringe_is_drawn_again_wherever_a_region_meets_it() {
    // 2026-12-10: a turned group is passed over only where its
    // footprint, a texel and a pixel more all round, meets no region
    // drawn again. A pixel under it changed at every half pixel
    // across its edge, from well outside to inside, each frame drawn
    // from the last: the bilinear fringe past its edge is the group's
    // too, and each frame is a whole raster's. A quarter turn keeps
    // the footprint's bounds tight on every side, where a third of
    // one leaves them wide of the group's sides.
    let (w, h) = (160u32, 120u32);
    let key = fresh_key();
    let list = |x: f32, shade: u8, angle: f32| DisplayList {
        items: vec![
            white_frame(w as f32, h as f32),
            rect(x, 55.0, 1.0, 1.0, Rgba8::rgb(shade, 200, 40)),
            DisplayItem::PushGroup {
                matrix: Matrix::translate(80.0, 55.0, 0.0)
                    .then(&Matrix::rotate_z(angle))
                    .then(&Matrix::translate(-80.0, -55.0, 0.0)),
                opacity: 1.0,
                key,
                layer: None,
                mask: None,
                filters: None,
            },
            rect(60.0, 40.0, 40.0, 30.0, Rgba8::rgb(20, 40, 220)),
            DisplayItem::PopGroup,
        ],
    };
    let mut retained = test_backend();
    let mut whole = test_backend();
    for angle in [30.0, 90.0] {
        for step in 0..80 {
            let x = 30.0 + step as f32 * 0.5;
            retained.rasterize(&list(x, 0, angle), w, h);
            let pixels = retained.rasterize(&list(x, 250, angle), w, h).to_vec();
            whole.forget_frame();
            assert!(
                pixels == whole.rasterize(&list(x, 250, angle), w, h),
                "{angle} degrees, x {x}"
            );
        }
    }
}

#[test]
fn a_blurs_boxes_read_no_further_than_its_reach() {
    // What the cull of a scratch grows its region by, a filter's
    // reach, holds every value a blur's boxes read.
    for tenth in 0..=4000 {
        let sigma = tenth as f32 / 10.0;
        assert!(
            shadow::reads(sigma) as f32 <= shadow::reach(sigma),
            "sigma {sigma}: reads {} past a reach of {}",
            shadow::reads(sigma),
            shadow::reach(sigma)
        );
    }
}

/// A group of one of the kinds a damage is hardest across, chosen
/// rather than met by chance: turned, through a scratch or as a
/// layer; filtered by a drop shadow, an inversion or a colour
/// matrix; masked by a rounded rectangle.
fn hard_group(rng: &mut Rng, w: f32, h: f32) -> DisplayItem {
    let (x, y) = (rng.coord(0.0, w), rng.coord(0.0, h));
    let angle = rng.coord(-180.0, 180.0);
    match rng.below(3) {
        0 => DisplayItem::PushGroup {
            matrix: Matrix::translate(x, y, 0.0)
                .then(&Matrix::rotate_z(angle))
                .then(&Matrix::translate(-x, -y, 0.0)),
            opacity: if rng.below(2) == 0 {
                1.0
            } else {
                rng.coord(0.3, 0.95)
            },
            key: GroupKey::Document(rng.below(4) as u32),
            layer: [
                None,
                Some(LayerReason::Transformed),
                Some(LayerReason::WillChange),
            ][rng.below(3)],
            mask: None,
            filters: None,
        },
        1 => {
            use paint::filter::FilterOp;
            let op = match rng.below(3) {
                0 => FilterOp::DropShadow {
                    x: rng.coord(-w / 2.0, w / 2.0).round(),
                    y: rng.coord(-h / 2.0, h / 2.0).round(),
                    sigma: 0.0,
                    color: rng.color(),
                },
                1 => paint::filter::filter_ops(&[style::computed::Filter::Invert(1.0)], |_| {
                    Rgba8::rgb(0, 0, 0)
                })[0]
                    .clone(),
                _ => paint::filter::filter_ops(&[style::computed::Filter::Grayscale(1.0)], |_| {
                    Rgba8::rgb(0, 0, 0)
                })[0]
                    .clone(),
            };
            DisplayItem::PushGroup {
                matrix: Matrix::IDENTITY,
                opacity: 1.0,
                key: fresh_key(),
                layer: None,
                mask: None,
                filters: Some(vec![op].into()),
            }
        }
        _ => DisplayItem::PushGroup {
            matrix: Matrix::IDENTITY,
            opacity: 1.0,
            key: fresh_key(),
            layer: None,
            mask: Some(Box::new(RoundedRect {
                rect: paint::Rect {
                    x: rng.coord(0.0, w / 2.0),
                    y: rng.coord(0.0, h / 2.0),
                    w: rng.coord(10.0, w),
                    h: rng.coord(10.0, h),
                },
                radii: [(rng.coord(0.0, 20.0), rng.coord(0.0, 20.0)); 4],
            })),
            filters: None,
        },
    }
}

#[test]
fn a_frame_after_edits_in_filtered_turned_and_masked_groups_is_a_whole_raster() {
    // 2026-12-09: the edits of the test above, made inside groups
    // nested one to three deep of the kinds a damage is hardest
    // across, chosen rather than met by chance; each frame drawn
    // from the last and held to a whole raster of its list.
    let (w, h) = (160u32, 120u32);
    let mut retained = test_backend();
    let mut whole = test_backend();
    let (mut frames, mut level, mut other) = (0, Vec::new(), Vec::new());
    for seed in 1..=seeds() {
        let (mut rng, items, from, to) = hard_list(seed, w, h);
        let mut list = DisplayList { items };
        retained.forget_frame();
        retained.rasterize(&list, w, h);
        let mut inside = to;
        for step in 0..12 {
            // Mostly inside the groups, now and then anywhere.
            let at = if rng.below(4) > 0 && inside > from + 1 {
                from + 1 + rng.below(inside - from - 1)
            } else {
                1 + rng.below(list.items.len() - 1)
            };
            match rng.below(5) {
                0 => list.items[at] = random_item(&mut rng, w as f32, h as f32),
                1 => {
                    list.items
                        .insert(at, random_item(&mut rng, w as f32, h as f32));
                    inside += 1;
                }
                2 if list.items.len() > 2 => {
                    list.items.remove(at);
                    inside = inside.saturating_sub(1);
                }
                3 => {
                    if let DisplayItem::Rect { x, y, .. } = &mut list.items[at] {
                        *x += rng.coord(-8.0, 8.0);
                        *y += rng.coord(-8.0, 8.0);
                    } else {
                        list.items[at] = random_item(&mut rng, w as f32, h as f32);
                    }
                }
                _ => {
                    let item = list.items.remove(at);
                    let to = 1 + rng.below(list.items.len());
                    list.items.insert(to, item);
                }
            }
            let pixels = retained.rasterize(&list, w, h).to_vec();
            whole.forget_frame();
            let want = whole.rasterize(&list, w, h).to_vec();
            frames += 1;
            if classify() && pixels != want {
                let apart = most_apart(&pixels, &want);
                let n = pixels_apart(&pixels, &want);
                if apart <= 1 {
                    level.push((seed, step, apart, n));
                } else {
                    other.push((seed, step, apart, n));
                }
                // Drawn whole again, the next frame from a right one.
                retained.forget_frame();
                retained.rasterize(&list, w, h);
                continue;
            }
            assert!(
                pixels == want,
                "seed {seed}, step {step}: {:?} differs from a whole raster of {:?}",
                retained.redrawn(),
                list.items
            );
        }
    }
    if classify() {
        eprintln!(
            "CLASSIFY edits: {frames} frames; {} stale a level apart (seed, step, level, pixels) {level:?}; more {other:?}",
            level.len()
        );
        assert!(
            other.is_empty(),
            "frames more than a level apart: {other:?}"
        );
    }
}

/// A list of the structured random test's kind, for `seed`: random
/// items around one to three hard groups nested, and where the
/// groups' items begin and end.
fn hard_list(seed: u64, w: u32, h: u32) -> (Rng, Vec<DisplayItem>, usize, usize) {
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5bd1_e995);
    let mut items = vec![white_frame(w as f32, h as f32)];
    items.extend((0..rng.below(4)).map(|_| random_item(&mut rng, w as f32, h as f32)));
    let depth = 1 + rng.below(3);
    let from = items.len();
    for _ in 0..depth {
        items.push(hard_group(&mut rng, w as f32, h as f32));
        items.extend((0..1 + rng.below(4)).map(|_| random_item(&mut rng, w as f32, h as f32)));
    }
    let to = items.len();
    items.extend((0..depth).map(|_| DisplayItem::PopGroup));
    items.extend((0..rng.below(3)).map(|_| random_item(&mut rng, w as f32, h as f32)));
    (rng, items, from, to)
}

#[test]
fn a_groups_scratch_lies_where_the_group_and_its_clip_put_it() {
    // 2026-12-09: a redraw of one region and of another place each
    // group's scratch alike, and draw the same pixels where the
    // regions meet, which are a whole raster's: where a scratch
    // lies is never the region's.
    let (w, h) = (160u32, 120u32);
    let mut backend = test_backend();
    let (mut regions, mut level, mut other) = (0, Vec::new(), Vec::new());
    for seed in 1..=seeds() {
        let (mut rng, items, _, _) = hard_list(seed, w, h);
        let list = DisplayList { items };
        backend.forget_frame();
        let whole = backend.rasterize(&list, w, h).to_vec();
        let region = |rng: &mut Rng| {
            let x0 = rng.below(w as usize) as u32;
            let y0 = rng.below(h as usize) as u32;
            PixelRect {
                x0,
                y0,
                x1: x0 + 1 + rng.below((w - x0) as usize) as u32,
                y1: y0 + 1 + rng.below((h - y0) as usize) as u32,
            }
        };
        let (a, b) = (region(&mut rng), region(&mut rng));
        let mut drawn = |rect: PixelRect| {
            let mut pixmap = tiny_skia::Pixmap::new(w, h).expect("a frame");
            pixmap.data_mut().copy_from_slice(&whole);
            SCRATCHES.with(|s| s.borrow_mut().clear());
            backend.redraw(&mut pixmap, &list.items, &[rect], None);
            let placed = SCRATCHES.with(|s| std::mem::take(&mut *s.borrow_mut()));
            (pixmap.data().to_vec(), placed)
        };
        let (pa, sa) = drawn(a);
        let (pb, sb) = drawn(b);
        for (name, at) in &sa {
            for (other, there) in &sb {
                assert!(
                    name != other || at == there,
                    "seed {seed}: a group's scratch at {at:?} for {a:?}, {there:?} for {b:?}"
                );
            }
        }
        if let Some(both) = a.intersect(b) {
            regions += 1;
            let (mut apart, mut n) = (0, 0);
            for y in both.y0..both.y1 {
                for x in both.x0..both.x1 {
                    let k = ((y * w + x) * 4) as usize;
                    let off = most_apart(&pa[k..k + 4], &pb[k..k + 4])
                        .max(most_apart(&pa[k..k + 4], &whole[k..k + 4]));
                    if off > 0 {
                        n += 1;
                    }
                    apart = apart.max(off);
                }
            }
            if classify() && apart > 0 {
                if apart <= 1 {
                    level.push((seed, apart, n));
                } else {
                    other.push((seed, apart, n));
                }
            } else {
                assert!(
                    apart == 0,
                    "seed {seed}: drawn apart in {a:?} and {b:?}, by {apart}"
                );
            }
        }
    }
    if classify() {
        eprintln!(
            "CLASSIFY regions: {regions} pairs met; {} a level apart (seed, level, pixels) {level:?}; more {other:?}",
            level.len()
        );
        assert!(
            other.is_empty(),
            "regions more than a level apart: {other:?}"
        );
    }
}

#[test]
fn an_item_put_in_a_group_changes_only_what_damage_says() {
    // 2026-12-09: a rectangle put in one of the hard groups, inside
    // the clip but mostly outside what the group's items reach (seed
    // 34's case): two whole rasters, before and after, differ only
    // inside the damage a frame drawn from the last redraws, its
    // lists' and its layers' (a layer made again at another size is
    // damage whole).
    let (w, h) = (160u32, 120u32);
    let (mut one, mut other, mut retained) = (test_backend(), test_backend(), test_backend());
    let (mut puts, mut remakes, mut level, mut worse) = (0, 0, Vec::new(), Vec::new());
    for seed in 1..=seeds() {
        let (mut rng, mut items, from, to) = hard_list(seed, w, h);
        let before = items.clone();
        let at = from + 1 + rng.below(to - from);
        let x = rng.coord(0.0, w as f32 - 8.0);
        let y = rng.coord(0.0, h as f32 - 8.0);
        let put = DisplayItem::Rect {
            x,
            y,
            w: rng.coord(1.0, 20.0),
            h: rng.coord(1.0, 20.0),
            color: rng.color(),
        };
        items.insert(at, put);
        one.forget_frame();
        other.forget_frame();
        let was = one
            .rasterize(
                &DisplayList {
                    items: before.clone(),
                },
                w,
                h,
            )
            .to_vec();
        let now = other
            .rasterize(
                &DisplayList {
                    items: items.clone(),
                },
                w,
                h,
            )
            .to_vec();
        retained.forget_frame();
        retained.rasterize(
            &DisplayList {
                items: before.clone(),
            },
            w,
            h,
        );
        retained.rasterize(
            &DisplayList {
                items: items.clone(),
            },
            w,
            h,
        );
        let Redrawn::Rects(damage) = retained.redrawn().clone() else {
            continue;
        };
        let lists = damaged(&mut one.text, &before, &items, w, h, None);
        let inside = |rects: &[PixelRect], x: u32, y: u32| {
            rects
                .iter()
                .any(|r| (r.x0..r.x1).contains(&x) && (r.y0..r.y1).contains(&y))
        };
        let (mut stale, mut stale_n, mut remade) = (0, 0, false);
        for y in 0..h {
            for x in 0..w {
                let k = ((y * w + x) * 4) as usize;
                if was[k..k + 4] != now[k..k + 4] {
                    if !inside(&damage, x, y) {
                        stale = stale.max(most_apart(&was[k..k + 4], &now[k..k + 4]));
                        stale_n += 1;
                    } else if !inside(&lists, x, y) {
                        remade = true;
                    }
                }
            }
        }
        puts += 1;
        if remade {
            remakes += 1;
        }
        if classify() && stale > 0 {
            if stale <= 1 {
                level.push((seed, stale, stale_n));
            } else {
                worse.push((seed, stale, stale_n));
            }
        } else {
            assert!(
                stale == 0,
                "seed {seed}: changed outside the damage {damage:?} by {stale}, {:?} put in at {at} of {before:?}",
                items[at]
            );
        }
    }
    if classify() {
        eprintln!(
            "CLASSIFY puts: {puts} put in; {remakes} whole-layer remakes at a moved origin; {} stale a level apart (seed, level, pixels) {level:?}; more {worse:?}",
            level.len()
        );
        assert!(
            worse.is_empty(),
            "stale pixels more than a level apart: {worse:?}"
        );
    }
}

#[test]
fn a_frame_after_edits_is_a_whole_raster_and_mostly_redrawn_in_part() {
    // Random lists edited a step at a time — an item changed, put
    // in, taken out or moved, a clip among them — each frame drawn
    // from the last, and held to a whole raster of its list.
    let (w, h) = (160u32, 120u32);
    let mut retained = test_backend();
    let mut whole = test_backend();
    let (mut partial, mut none, mut whole_frames) = (0, 0, 0);
    for seed in 1..=300u64 {
        let mut rng = Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d));
        let n = 4 + rng.below(16);
        let mut list = random_list(&mut rng, n, w, h);
        retained.forget_frame();
        retained.rasterize(&list, w, h);
        for step in 0..12 {
            let at = 1 + rng.below(list.items.len());
            match rng.below(5) {
                0 if at < list.items.len() => {
                    list.items[at] = random_item(&mut rng, w as f32, h as f32);
                }
                1 => list
                    .items
                    .insert(at, random_item(&mut rng, w as f32, h as f32)),
                2 if at < list.items.len() => {
                    list.items.remove(at);
                }
                3 if at < list.items.len() => {
                    let item = list.items.remove(at);
                    let to = 1 + rng.below(list.items.len());
                    list.items.insert(to, item);
                }
                _ => {}
            }
            let pixels = retained.rasterize(&list, w, h);
            whole.forget_frame();
            assert!(
                pixels == whole.rasterize(&list, w, h),
                "seed {seed}, step {step}: {:?} differs from a whole raster of {:?}",
                retained.redrawn(),
                list.items
            );
            match retained.redrawn() {
                Redrawn::Rects(rects) if rects.is_empty() => none += 1,
                Redrawn::Rects(_) => partial += 1,
                Redrawn::Whole => whole_frames += 1,
            }
        }
    }
    // Of the frames an edit changed, most were drawn in part.
    assert!(
        partial > 2 * whole_frames && none > 0,
        "{partial} frames drawn in part, {whole_frames} whole, {none} not drawn"
    );
}

#[test]
fn a_frame_after_rectangles_resized_and_blocks_put_in_is_a_whole_raster() {
    // 2026-12-09: random lists whose rectangles are resized, their
    // colour kept, and into which blocks of items are put, each
    // frame drawn from the last and held to a whole raster of its
    // list: a rectangle resized is matched as one item, its damage
    // the strips where its edges moved.
    let (w, h) = (160u32, 120u32);
    let mut retained = test_backend();
    let mut whole = test_backend();
    let mut resized_frames = 0;
    for seed in 1..=300u64 {
        let mut rng = Rng(seed.wrapping_mul(0x6c62_272e_07bb_0142));
        let n = 4 + rng.below(16);
        // Random lists, the last items of a third of them in a
        // filtered group: inside one a resized rectangle is damaged
        // whole, the filter carrying its pixels elsewhere.
        let mut list = random_list(&mut rng, n, w, h);
        retained.forget_frame();
        retained.rasterize(&list, w, h);
        for step in 0..12 {
            let at = 1 + rng.below(list.items.len());
            let rects: Vec<usize> = (0..list.items.len())
                .filter(|&i| matches!(list.items[i], DisplayItem::Rect { .. }))
                .collect();
            if rng.below(3) > 0 && !rects.is_empty() {
                let at = rects[rng.below(rects.len())];
                if let DisplayItem::Rect {
                    x, y, w: rw, h: rh, ..
                } = &mut list.items[at]
                {
                    match rng.below(4) {
                        0 => *x += rng.coord(-8.0, 8.0),
                        1 => *y += rng.coord(-8.0, 8.0),
                        2 => *rw = (*rw + rng.coord(-8.0, 8.0)).max(0.0),
                        _ => *rh = (*rh + rng.coord(-8.0, 8.0)).max(0.0),
                    }
                }
                resized_frames += 1;
            } else {
                for _ in 0..3 {
                    list.items
                        .insert(at, random_item(&mut rng, w as f32, h as f32));
                }
            }
            let pixels = retained.rasterize(&list, w, h);
            whole.forget_frame();
            assert!(
                pixels == whole.rasterize(&list, w, h),
                "seed {seed}, step {step}: {:?} differs from a whole raster of {:?}",
                retained.redrawn(),
                list.items
            );
        }
    }
    assert!(
        resized_frames > 1000,
        "{resized_frames} frames after a resize"
    );
}

#[test]
fn a_page_grown_by_content_added_below_redraws_only_what_shows_of_it() {
    // 2026-12-09, the Verge's page: its background rectangle, the
    // list's first item, grew as content was added below, and the
    // 700 items added put the lists past the edit limit, so every
    // item was taken as changed and the frame drawn whole. The
    // background resized is one item matched; what changes is the
    // strip it grew into, of which the frame shows a few rows.
    let (w, h) = (160u32, 120u32);
    let row = |i: u32, y: f32| {
        rect(
            4.0 + (i % 20) as f32 * 7.0,
            y,
            5.0,
            3.0,
            Rgba8::rgb(i as u8, (i >> 8) as u8, 7),
        )
    };
    let shown: Vec<DisplayItem> = (0..600)
        .map(|i| row(i, 4.0 + (i / 20) as f32 * 3.0))
        .collect();
    let background = |h: f32| rect(0.0, 0.0, 160.0, h, Rgba8::rgb(255, 255, 255));
    let mut before = vec![background(110.0)];
    before.extend(shown.iter().cloned());
    let mut after = vec![background(400.0)];
    after.extend(shown.iter().cloned());
    after.extend((600..1300).map(|i| row(i, 130.0 + (i / 20) as f32)));
    let (before, after) = (DisplayList { items: before }, DisplayList { items: after });
    let mut retained = test_backend();
    retained.rasterize(&before, w, h);
    let pixels = retained.rasterize(&after, w, h).to_vec();
    let mut whole = test_backend();
    assert!(
        pixels == whole.rasterize(&after, w, h),
        "the frame is a whole raster's"
    );
    let Redrawn::Rects(rects) = retained.redrawn() else {
        panic!("the frame drawn whole");
    };
    let area: u64 = rects.iter().map(|r| r.area()).sum();
    assert!(
        area <= w as u64 * 13,
        "more than the rows the background grew into: {rects:?}"
    );
}

#[test]
fn a_page_past_the_edit_limit_redraws_what_changed_of_it_alone() {
    // 2026-12-10, the Verge's third frame: its background grew, the
    // block after it moved up out of sight, and 700 items were put
    // in below, past the edit limit, so that every item was taken
    // as changed and every tile drawn whole. The items each list has
    // once anchor the rest; the background is one item resized.
    let (w, h) = (160u32, 120u32);
    let row = |i: u32, y: f32| {
        rect(
            4.0 + (i % 20) as f32 * 7.0,
            y,
            5.0,
            3.0,
            Rgba8::rgb(i as u8, (i >> 8) as u8, 7),
        )
    };
    let shown: Vec<DisplayItem> = (0..600)
        .map(|i| row(i, 4.0 + (i / 20) as f32 * 3.0))
        .collect();
    let background = |h: f32| rect(0.0, 0.0, 160.0, h, Rgba8::rgb(255, 255, 255));
    let block = |y: f32| DisplayItem::PushClip {
        x: 4.0,
        y,
        w: 60.0,
        h: 20.0,
    };
    let mut before = vec![background(110.0), block(400.0)];
    before.push(rect(4.0, 0.0, 9.0, 9.0, Rgba8::rgb(1, 2, 3)));
    before.push(DisplayItem::PopClip);
    before.extend(shown.iter().cloned());
    let mut after = vec![background(400.0), block(300.0)];
    after.push(rect(4.0, 0.0, 9.0, 9.0, Rgba8::rgb(1, 2, 3)));
    after.push(DisplayItem::PopClip);
    after.extend(shown.iter().take(300).cloned());
    // One row shown recoloured: what the frame shows changed.
    after.push(row(300, 4.0 + 15.0 * 3.0));
    if let Some(DisplayItem::Rect { color, .. }) = after.last_mut() {
        *color = Rgba8::rgb(200, 0, 0);
    }
    after.extend(shown.iter().skip(301).cloned());
    after.extend((600..1300).map(|i| row(i, 130.0 + (i / 20) as f32)));
    let (before, after) = (DisplayList { items: before }, DisplayList { items: after });
    let mut retained = test_backend();
    retained.rasterize(&before, w, h);
    let pixels = retained.rasterize(&after, w, h).to_vec();
    let mut whole = test_backend();
    assert!(
        pixels == whole.rasterize(&after, w, h),
        "the frame is a whole raster's"
    );
    let Redrawn::Rects(rects) = retained.redrawn() else {
        panic!("the frame drawn whole");
    };
    let area: u64 = rects.iter().map(|r| r.area()).sum();
    assert!(
        area <= w as u64 * 16,
        "more than the rows the background grew into and the row recoloured: {rects:?}"
    );
}

#[test]
fn a_frame_past_the_edit_limit_is_a_whole_raster() {
    // 2026-12-10: long random lists, the last of them in a
    // filtered group now and then, into which more items are put
    // than the edit limit, rectangles resized and items taken out
    // too: each frame drawn from the last is a whole raster's, the
    // anchored match standing in for Myers's.
    let (w, h) = (160u32, 120u32);
    let mut retained = test_backend();
    let mut whole = test_backend();
    for seed in 1..=24u64 {
        let mut rng = Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d));
        let n = 300 + rng.below(300);
        let mut list = random_list(&mut rng, n, w, h);
        retained.forget_frame();
        retained.rasterize(&list, w, h);
        for step in 0..3 {
            for _ in 0..MAX_DIFF_EDITS + 40 {
                let at = 1 + rng.below(list.items.len());
                list.items
                    .insert(at, random_item(&mut rng, w as f32, h as f32));
            }
            for _ in 0..40 {
                let at = 1 + rng.below(list.items.len() - 1);
                match &mut list.items[at] {
                    DisplayItem::Rect { w: rw, h: rh, .. } => {
                        *rw = (*rw + rng.coord(-8.0, 8.0)).max(0.0);
                        *rh = (*rh + rng.coord(-8.0, 8.0)).max(0.0);
                    }
                    DisplayItem::PushClip { .. }
                    | DisplayItem::PopClip
                    | DisplayItem::PushGroup { .. }
                    | DisplayItem::PopGroup => {}
                    _ => {
                        list.items.remove(at);
                    }
                }
            }
            let pixels = retained.rasterize(&list, w, h);
            whole.forget_frame();
            assert!(
                pixels == whole.rasterize(&list, w, h),
                "seed {seed}, step {step}: {:?} differs from a whole raster",
                retained.redrawn()
            );
        }
    }
}

#[test]
fn an_image_still_coming_damages_nothing_until_its_pixels_come() {
    // 2026-12-10, the Verge's lead image put in before its pixels:
    // it draws nothing, so nothing is redrawn for it; once they
    // come, its area is.
    let (w, h) = (96u32, 64u32);
    let arrived = picture(1, 3, 2, &[RED, GREEN, BLUE, WHITE, BLACK, RED]);
    let mut coming = arrived.clone();
    coming.pixels = None;
    let with = |image: Option<ImageRef>| {
        let mut items = vec![
            white_frame(w as f32, h as f32),
            rect(2.0, 2.0, 4.0, 4.0, Rgba8::rgb(0, 0, 0)),
        ];
        items.extend(image.map(|image| DisplayItem::Image {
            x: 10.0,
            y: 8.0,
            w: 60.0,
            h: 40.0,
            image,
            sharp: false,
        }));
        DisplayList { items }
    };
    let mut retained = test_backend();
    let mut whole = test_backend();
    retained.rasterize(&with(None), w, h);
    for (image, most) in [(coming, 0), (arrived, 62 * 42)] {
        let list = with(Some(image));
        let pixels = retained.rasterize(&list, w, h).to_vec();
        whole.forget_frame();
        assert!(pixels == whole.rasterize(&list, w, h));
        let Redrawn::Rects(rects) = retained.redrawn() else {
            panic!("the frame drawn whole");
        };
        let area: u64 = rects.iter().map(|r| r.area()).sum();
        assert!(area <= most && area >= most / 2, "{rects:?}");
    }
}

#[test]
fn many_small_changes_apart_are_redrawn_in_no_more_than_the_cap() {
    // 2026-12-10: merge() merges where rectangles touch before it
    // caps them; 40 changes apart, in a band of the frame, are
    // still at most [`MAX_DAMAGE_RECTS`] redrawn, and the frame is a
    // whole raster's.
    let (w, h) = (160u32, 120u32);
    let list = |shade: u8| {
        let mut items = vec![white_frame(w as f32, h as f32)];
        items.extend((0..40).map(|i| {
            rect(
                2.0 + (i % 20) as f32 * 8.0,
                2.0 + (i / 20) as f32 * 8.0,
                3.0,
                3.0,
                Rgba8::rgb(shade, i as u8, 9),
            )
        }));
        DisplayList { items }
    };
    let mut retained = test_backend();
    retained.rasterize(&list(10), w, h);
    let pixels = retained.rasterize(&list(240), w, h).to_vec();
    let Redrawn::Rects(rects) = retained.redrawn() else {
        panic!("the frame drawn whole");
    };
    assert!(
        rects.len() <= MAX_DAMAGE_RECTS,
        "{} rectangles",
        rects.len()
    );
    let mut whole = test_backend();
    assert!(pixels == whole.rasterize(&list(240), w, h));
}

#[test]
fn changes_close_together_are_redrawn_as_one_rectangle() {
    // 2026-12-11, Plex's rows of cards: ten small changes a pixel
    // or two apart, under twenty items across them all, are drawn
    // again in the one rectangle around them, each item once, not
    // once in each; and the frame is a whole raster's.
    let (w, h) = (160u32, 120u32);
    let list = |shade: u8| {
        let mut items = vec![white_frame(w as f32, h as f32)];
        items.extend((0..20).map(|i| {
            rect(
                0.0,
                40.0 + i as f32 * 0.25,
                150.0,
                2.0,
                Rgba8::rgb(9, i as u8, 90),
            )
        }));
        items.extend((0..10).map(|i| {
            rect(
                10.0 + i as f32 * 5.0,
                41.0,
                3.0,
                3.0,
                Rgba8::rgb(shade, i as u8, 9),
            )
        }));
        DisplayList { items }
    };
    let mut retained = test_backend();
    retained.rasterize(&list(10), w, h);
    DRAWN.with(|d| d.set(0));
    let pixels = retained.rasterize(&list(240), w, h).to_vec();
    let drawn = DRAWN.with(std::cell::Cell::get);
    assert!(drawn <= 31, "{drawn} draws for 31 items");
    let mut whole = test_backend();
    assert!(pixels == whole.rasterize(&list(240), w, h));
}

#[test]
fn the_longest_rising_run_of_pairs_is_found() {
    assert_eq!(
        increasing(&[(0, 3), (1, 1), (2, 2), (3, 0), (4, 4)]),
        vec![(1, 1), (2, 2), (4, 4)]
    );
    assert_eq!(increasing(&[]), Vec::new());
    assert_eq!(increasing(&[(0, 5), (1, 4), (2, 3)]).len(), 1);
    let rising: Vec<(usize, usize)> = (0..50).map(|k| (k, k * 2)).collect();
    assert_eq!(increasing(&rising), rising);
}

#[test]
fn a_rectangle_clipped_to_whole_pixels_draws_the_same_pixels_inside() {
    // What a damaged rectangle's redraw relies on for a rectangle
    // across its edge (M13.3): tiny-skia supersamples each pixel
    // from the edges within it, so an edge moved to a pixel
    // boundary changes no pixel inside it. Random rectangles,
    // opaque and translucent, their edges on, near and off whole
    // pixels, under clips of their own.
    let (w, h) = (48u32, 32u32);
    let mut backend = test_backend();
    for seed in 1..=20_000u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let item = DisplayItem::Rect {
            x: rng.coord(-6.0, 50.0),
            y: rng.coord(-6.0, 34.0),
            w: rng.coord(0.0, 30.0),
            h: rng.coord(0.0, 20.0),
            color: rng.color(),
        };
        let frame = Clip::new(0.0, 0.0, w as f32, h as f32);
        let clip = match rng.below(2) {
            0 => frame,
            _ => frame.intersect(Clip::new(
                rng.coord(-2.0, 40.0),
                rng.coord(-2.0, 30.0),
                rng.coord(0.0, 48.0),
                rng.coord(0.0, 32.0),
            )),
        };
        let x0 = rng.below(w as usize) as u32;
        let y0 = rng.below(h as usize) as u32;
        let rect = PixelRect {
            x0,
            y0,
            x1: x0 + 1 + rng.below((w - x0) as usize) as u32,
            y1: y0 + 1 + rng.below((h - y0) as usize) as u32,
        };
        let mut whole = tiny_skia::Pixmap::new(w, h).expect("a frame");
        whole.fill(tiny_skia::Color::from_rgba8(40, 90, 200, 255));
        let mut clipped = whole.clone();
        backend.draw(&mut whole, &item, clip, (1.0, 1.0, 0.0, 0.0));
        backend.draw(
            &mut clipped,
            &item,
            clip.intersect(rect.clip()),
            (1.0, 1.0, 0.0, 0.0),
        );
        for y in rect.y0 as usize..rect.y1 as usize {
            for x in rect.x0 as usize..rect.x1 as usize {
                assert_eq!(
                    px(clipped.data(), w as usize, x, y),
                    px(whole.data(), w as usize, x, y),
                    "seed {seed}: ({x}, {y}) of {item:?} under {clip:?} in {rect:?}"
                );
            }
        }
    }
}

#[test]
fn a_quad_across_a_rectangles_edge_is_drawn_whole_and_copied_back() {
    // Clipped to the rectangle, this quad's slanted edges would be
    // edges from new end points, which tiny-skia snaps to its grid
    // differently: a pixel inside comes out otherwise. Drawn whole
    // on a copy, of which the inside comes back, it is a whole
    // raster's.
    let (w, h) = (48, 32);
    let points = [
        (34.000244, 18.231445),
        (48.67418, 18.231445),
        (55.940536, 29.231201),
        (41.2666, 29.231201),
    ];
    let black = Rgba8::rgb(0, 0, 0);
    let rect = PixelRect {
        x0: 35,
        y0: 11,
        x1: 46,
        y1: 25,
    };
    let frame = Clip::new(0.0, 0.0, w as f32, h as f32);
    let mut whole = tiny_skia::Pixmap::new(w, h).expect("a frame");
    fill_polygon(&mut whole, &points, &black, frame);
    let mut clipped = tiny_skia::Pixmap::new(w, h).expect("a frame");
    fill_polygon(&mut clipped, &points, &black, frame.intersect(rect.clip()));
    assert_ne!(
        px(clipped.data(), w as usize, 35, 20),
        px(whole.data(), w as usize, 35, 20),
        "clipping the quad changes a pixel inside"
    );
    let list = DisplayList {
        items: vec![DisplayItem::Quad {
            points,
            color: black,
        }],
    };
    let mut backend = test_backend();
    let mut pixmap = tiny_skia::Pixmap::new(w, h).expect("a frame");
    backend.redraw(&mut pixmap, &list.items, &[rect], None);
    for y in 0..h as usize {
        for x in 0..w as usize {
            let inside = (35..46).contains(&x) && (11..25).contains(&y);
            let expect = if inside {
                px(whole.data(), w as usize, x, y)
            } else {
                [0, 0, 0, 0]
            };
            assert_eq!(px(pixmap.data(), w as usize, x, y), expect, "({x}, {y})");
        }
    }
}

#[test]
fn the_same_list_redraws_nothing_and_a_new_size_redraws_everything() {
    let mut backend = test_backend();
    let list = DisplayList {
        items: vec![
            white_frame(20.0, 20.0),
            DisplayItem::Rect {
                x: 2.5,
                y: 3.25,
                w: 4.0,
                h: 4.0,
                color: Rgba8::rgb(9, 9, 9),
            },
        ],
    };
    let first = backend.rasterize(&list, 20, 20).to_vec();
    assert_eq!(backend.redrawn(), &Redrawn::Whole);
    assert_eq!(backend.rasterize(&list, 20, 20), first);
    assert_eq!(backend.redrawn(), &Redrawn::Rects(Vec::new()));
    // One rectangle moved: the pixels it left and those it reached,
    // apart enough not to be the one rectangle around them.
    let mut moved = list.clone();
    moved.items[1] = DisplayItem::Rect {
        x: 12.5,
        y: 13.25,
        w: 4.0,
        h: 4.0,
        color: Rgba8::rgb(9, 9, 9),
    };
    backend.rasterize(&moved, 20, 20);
    assert_eq!(
        backend.redrawn(),
        &Redrawn::Rects(vec![
            PixelRect {
                x0: 2,
                y0: 3,
                x1: 7,
                y1: 8
            },
            PixelRect {
                x0: 12,
                y0: 13,
                x1: 17,
                y1: 18
            },
        ])
    );
    backend.rasterize(&moved, 21, 20);
    assert_eq!(backend.redrawn(), &Redrawn::Whole);
    // Damage over half the frame: drawn whole.
    let mut wide = moved.clone();
    wide.items.push(DisplayItem::Rect {
        x: 0.0,
        y: 0.0,
        w: 21.0,
        h: 11.0,
        color: Rgba8::rgb(1, 2, 3),
    });
    backend.rasterize(&wide, 21, 20);
    assert_eq!(backend.redrawn(), &Redrawn::Whole);
}

#[test]
fn a_clip_that_changed_under_a_shared_end_damages_what_it_held() {
    // The lists differ only in a clip's extent; the rectangle after
    // it is the same item in both, drawn under either clip: the
    // damage is what it draws under each, the wider clip's 9 by 5.
    let mut backend = test_backend();
    let list = |clip_w: f32| DisplayList {
        items: vec![
            white_frame(20.0, 20.0),
            DisplayItem::PushClip {
                x: 0.0,
                y: 0.0,
                w: clip_w,
                h: 20.0,
            },
            DisplayItem::Rect {
                x: 0.0,
                y: 0.0,
                w: 20.0,
                h: 5.0,
                color: Rgba8::rgb(0, 0, 0),
            },
            DisplayItem::PopClip,
        ],
    };
    backend.rasterize(&list(4.0), 20, 20);
    let pixels = backend.rasterize(&list(9.0), 20, 20);
    let mut whole = test_backend();
    assert_eq!(pixels, whole.rasterize(&list(9.0), 20, 20));
    assert_eq!(
        backend.redrawn(),
        &Redrawn::Rects(vec![PixelRect {
            x0: 0,
            y0: 0,
            x1: 9,
            y1: 5
        }])
    );
}

#[test]
fn zero_sized_viewport_returns_empty() {
    let mut backend = test_backend();
    let buf = backend.rasterize(&DisplayList::default(), 0, 0);
    assert!(buf.is_empty());
}

#[test]
fn a_text_shadow_is_the_runs_ink_moved_and_blurred() {
    // D56: the shadow alone, in red; sharp, then blurred.
    let mut backend = test_backend();
    let shadow = |sigma: f32| DisplayList {
        items: vec![DisplayItem::TextShadow {
            text: "l".into(),
            x: 10.0,
            y: 30.0,
            size: 32.0,
            font: Font::default(),
            sigma,
            color: Rgba8::rgb(255, 0, 0),
        }],
    };
    let reds = |buf: &[u8]| -> Vec<(usize, u8)> {
        buf.chunks(4)
            .enumerate()
            .filter(|(_, p)| p[3] > 0)
            .map(|(i, p)| (i, p[3]))
            .collect()
    };
    let sharp = reds(backend.rasterize(&shadow(0.0), 40, 40));
    let text = DisplayList {
        items: vec![DisplayItem::Text {
            text: "l".into(),
            x: 10.0,
            y: 30.0,
            size: 32.0,
            color: Rgba8::rgb(255, 0, 0),
            font: Font::default(),
        }],
    };
    let drawn = reds(backend.rasterize(&text, 40, 40));
    assert_eq!(sharp, drawn, "unblurred, the run's own coverage");
    let soft = reds(backend.rasterize(&shadow(2.0), 40, 40));
    assert!(
        soft.len() > sharp.len() * 2,
        "spread: {} {}",
        soft.len(),
        sharp.len()
    );
    let peak = |v: &[(usize, u8)]| v.iter().map(|p| p.1).max().unwrap_or(0);
    assert!(peak(&soft) < peak(&sharp), "softer");
}

#[test]
fn a_made_up_bold_is_wider_and_a_made_up_slant_leans_right() {
    use ab_glyph::Font as _;
    let mut backend = test_backend();
    let id = backend.text.fonts.primary().glyph_font().glyph_id('l').0;
    let mut mask = |font: Font| {
        backend
            .text
            .mask_for(Drawn::of(font, FaceId(0)), id, 32.0)
            .clone()
    };
    let plain = mask(Font::default());
    let bold = mask(Font {
        bold: true,
        ..Font::default()
    });
    let ink = |m: &GlyphMask| m.coverage.iter().map(|c| u32::from(*c)).sum::<u32>();
    assert!(bold.width > plain.width, "{} {}", bold.width, plain.width);
    assert!(ink(&bold) > ink(&plain) * 11 / 10);
    let slanted = mask(Font {
        slanted: true,
        ..Font::default()
    });
    // The bar of an l: its top row's ink right of its bottom row's.
    let middle = |m: &GlyphMask, row: u32| {
        let cells = &m.coverage[(row * m.width) as usize..((row + 1) * m.width) as usize];
        let (sum, weight) = cells.iter().enumerate().fold((0.0, 0.0), |(s, w), (x, c)| {
            (s + x as f32 * f32::from(*c), w + f32::from(*c))
        });
        sum / weight
    };
    let (top, bottom) = (middle(&slanted, 1), middle(&slanted, slanted.height - 2));
    assert!(top > bottom + 3.0, "{top} {bottom}");
    assert!((middle(&plain, 1) - middle(&plain, plain.height - 2)).abs() < 1.0);
    assert!(fake_bold(32.0) < 32.0 / 24.0 && fake_bold(32.0) > 32.0 / 32.0);
    assert_eq!((fake_bold(6.0), fake_bold(64.0)), (6.0 / 24.0, 2.0));
}

#[test]
fn a_text_item_is_drawn_in_the_font_layout_chose() {
    // D53: the bold made up for a face that has none.
    let mut backend = test_backend();
    let item = |font: Font| DisplayList {
        items: vec![DisplayItem::Text {
            text: "lll".into(),
            x: 2.0,
            y: 30.0,
            size: 32.0,
            color: Rgba8::rgb(0, 0, 0),
            font,
        }],
    };
    let ink = |buf: &[u8]| buf.chunks(4).map(|p| u32::from(p[3])).sum::<u32>();
    let plain = ink(backend.rasterize(&item(Font::default()), 64, 40));
    let bold = Font {
        bold: true,
        ..Font::default()
    };
    let bold = ink(backend.rasterize(&item(bold), 64, 40));
    assert!(bold > plain * 11 / 10, "{bold} {plain}");
}

#[test]
fn mask_cache_does_not_collide_across_scripts() {
    // M8.1: a `glyph_id` is only meaningful relative to the font
    // that produced it, so the *same* (glyph_id, size) from two
    // different scripts — which `FontCollection::font_for` may
    // resolve to two different fonts — must not alias onto one
    // cache entry. The glyph id itself doesn't need to be real;
    // this is about the cache key, not what gets rasterized.
    let mut backend = test_backend();
    let drawn = |face| Drawn::of(Font::default(), FaceId(face));
    backend.text.mask_for(drawn(0), 1, 16.0);
    backend.text.mask_for(drawn(1), 1, 16.0);
    assert_eq!(
        backend.text.masks.len(),
        2,
        "same (glyph_id, size) from two scripts must not share a cache slot"
    );
}

#[test]
fn a_frame_past_the_pixel_cap_is_refused_not_allocated() {
    let mut backend = test_backend();
    assert!(
        backend
            .rasterize(&DisplayList::default(), 100_000, 100_000)
            .is_empty()
    );
    assert!(
        backend
            .rasterize(&DisplayList::default(), u32::MAX, 1)
            .is_empty()
    );
    assert_eq!(
        backend.rasterize(&DisplayList::default(), 8192, 8192).len(),
        8192 * 8192 * 4
    );
}

#[test]
fn the_glyph_cache_is_bounded_and_can_be_cleared() {
    let mut backend = test_backend();
    let item = |size: f32| DisplayItem::Text {
        text: "M".to_string(),
        x: 0.0,
        y: 10.0,
        size,
        color: Rgba8::rgb(0, 0, 0),
        font: Default::default(),
    };
    // Each 2000px `M` is a mask of over a megabyte; sixty of them
    // pass the budget, and the cache starts again rather than grow.
    let sizes: Vec<DisplayItem> = (0..60).map(|i| item(2000.0 + i as f32)).collect();
    backend.rasterize(&DisplayList { items: sizes }, 8, 8);
    assert!(
        backend.glyph_cache_len() < 60,
        "the cache was emptied at the budget"
    );
    assert!(backend.text.cached_bytes <= MASK_CACHE_BUDGET);
    backend.rasterize(
        &DisplayList {
            items: vec![item(16.0)],
        },
        8,
        8,
    );
    assert!(backend.glyph_cache_len() >= 1);
    backend.clear_glyph_cache();
    assert_eq!(backend.glyph_cache_len(), 0);
    assert_eq!(backend.text.cached_bytes, 0);
}

/// The pixels of `list` rasterized whole on a `w` by `h` frame.
fn raster(list: &DisplayList, w: u32, h: u32) -> Vec<u8> {
    test_backend().rasterize(list, w, h).to_vec()
}

fn rect(x: f32, y: f32, w: f32, h: f32, color: Rgba8) -> DisplayItem {
    DisplayItem::Rect { x, y, w, h, color }
}

fn group(matrix: Matrix, opacity: f32) -> DisplayItem {
    DisplayItem::PushGroup {
        matrix,
        opacity,
        key: group_key(),
        layer: None,
        mask: None,
        filters: None,
    }
}

/// The pixels where two frames differ, as `(x, y, a, b)`.
fn differing(a: &[u8], b: &[u8], w: usize, h: usize) -> Vec<(usize, usize, [u8; 4], [u8; 4])> {
    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..w {
            if px(a, w, x, y) != px(b, w, x, y) {
                out.push((x, y, px(a, w, x, y), px(b, w, x, y)));
            }
        }
    }
    out
}

#[test]
fn a_plane_turned_past_its_horizon_in_the_frame_is_drawn() {
    // A box turned about the y axis under a short perspective: the
    // plane's horizon falls inside the frame, so the frame's far
    // corners map back to no point of the plane. What of it lands
    // in the frame reaches any distance then, and the box is drawn,
    // a layer or not, rather than nothing.
    let (w, h) = (200u32, 100u32);
    let turned = Matrix::perspective_at(100.0, 0.0, 50.0)
        .then(&Matrix::translate(40.0, 50.0, 0.0))
        .then(&Matrix::rotate(0.0, 1.0, 0.0, 60.0))
        .then(&Matrix::translate(-40.0, -50.0, 0.0))
        .flattened();
    let inverse = turned.inverse().expect("invertible");
    assert!(
        inverse.bounds(0.0, 0.0, w as f32, h as f32).is_none(),
        "the horizon is in the frame"
    );
    assert!(landing_of(&inverse, 0.0, 0.0, w as f32, h as f32).is_some());
    let red = Rgba8::rgb(255, 0, 0);
    for layer in [None, Some(LayerReason::Transformed)] {
        let list = DisplayList {
            items: vec![
                DisplayItem::PushGroup {
                    matrix: turned,
                    opacity: 1.0,
                    key: fresh_key(),
                    layer,
                    mask: None,
                    filters: None,
                },
                rect(20.0, 30.0, 40.0, 40.0, red),
                DisplayItem::PopGroup,
            ],
        };
        let frame = raster(&list, w, h);
        let (cx, cy) = turned.project(40.0, 50.0).expect("the centre projects");
        assert_eq!(
            px(&frame, w as usize, cx as usize, cy as usize),
            [255, 0, 0, 255],
            "{layer:?}"
        );
    }
    // A rectangle all past the horizon lands nothing.
    let past = (0..w)
        .map(|x| x as f32)
        .find(|&x| inverse.project(x, 0.0).is_none() && inverse.project(x, h as f32).is_none());
    if let Some(x) = past {
        let beyond = w as f32 - x;
        assert!(landing_of(&inverse, x, 0.0, beyond, h as f32).is_none());
    }
}

#[test]
fn a_scaled_layer_is_drawn_at_its_scale_and_looks_as_drawn_through() {
    // A group scaled by one and a half (M19): as a layer it is
    // rasterized at that scale, its text at the size the scale
    // makes, and laid over the frame pixel for pixel, so that it
    // looks as the group drawn through does, rather than resampled
    // up from a raster at one; its pixmap is the scaled reach's.
    let (w, h) = (160u32, 100u32);
    let black = Rgba8::rgb(0, 0, 0);
    let content = |layer| DisplayList {
        items: vec![
            rect(0.0, 0.0, 160.0, 100.0, Rgba8::rgb(255, 255, 255)),
            DisplayItem::PushGroup {
                matrix: Matrix::translate(6.0, 4.0, 0.0).then(&Matrix::scale(1.5, 1.5, 1.0)),
                opacity: 1.0,
                key: group_key(),
                layer,
                mask: None,
                filters: None,
            },
            rect(0.0, 0.0, 80.0, 40.0, Rgba8::rgb(200, 220, 240)),
            DisplayItem::Border {
                x: 0.0,
                y: 0.0,
                w: 80.0,
                h: 40.0,
                widths: [2.0; 4],
                color: Rgba8::rgb(40, 60, 90),
            },
            DisplayItem::Text {
                text: "Ag scaled".to_string(),
                x: 6.0,
                y: 26.0,
                size: 14.0,
                color: black,
                font: Default::default(),
            },
            DisplayItem::PopGroup,
        ],
    };
    let through = raster(&content(None), w, h);
    let mut backend = test_backend();
    let layered = backend
        .rasterize(&content(Some(LayerReason::WillChange)), w, h)
        .to_vec();
    let layers = backend.layers();
    assert_eq!(layers.len(), 1);
    // The reach, 120 by 60 at the scale, a clear texel all round.
    assert_eq!(layers[0].bytes, 122 * 62 * 4);
    let off: Vec<_> = differing(&through, &layered, w as usize, h as usize)
        .into_iter()
        .filter(|(_, _, a, b)| a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 1))
        .collect();
    assert!(off.is_empty(), "{off:?}");
    // Moved by a whole pixel, it is composited, not drawn again.
    let mut moved = content(Some(LayerReason::WillChange));
    moved.items[1] = DisplayItem::PushGroup {
        matrix: Matrix::translate(9.0, 4.0, 0.0).then(&Matrix::scale(1.5, 1.5, 1.0)),
        opacity: 1.0,
        key: group_key(),
        layer: Some(LayerReason::WillChange),
        mask: None,
        filters: None,
    };
    backend.rasterize(&moved, w, h);
    assert!(backend.layered().rasterized.is_empty());
    assert_eq!(backend.layered().composited, vec![group_key()]);
}

#[test]
fn a_layer_is_drawn_at_the_scale_its_matrix_magnifies_the_plane_by() {
    let scaled = Matrix::translate(3.0, 4.0, 0.0).then(&Matrix::scale(1.5, 0.75, 1.0));
    assert_eq!(raster_scale(&scaled), (1.5, 0.75));
    // A rotation is drawn at one, an even scale with it at the scale.
    assert_eq!(raster_scale(&Matrix::rotate_z(30.0)), (1.0, 1.0));
    let turned = Matrix::rotate_z(30.0).then(&Matrix::scale(2.0, 2.0, 1.0));
    assert_eq!(raster_scale(&turned), (2.0, 2.0));
    // An uneven scale turned is drawn at its scales, then turned;
    // a skew lengthens an axis without magnifying the plane, and a
    // projective matrix has no one scale.
    let uneven = Matrix::rotate_z(30.0).then(&Matrix::scale(2.0, 1.0, 1.0));
    assert_eq!(raster_scale(&uneven), (2.0, 1.0));
    assert_eq!(raster_scale(&Matrix::skew(45.0, 0.0)), (1.0, 1.0));
    let projective = Matrix::perspective(Some(200.0))
        .then(&Matrix::rotate(0.0, 1.0, 0.0, 30.0))
        .flattened();
    assert_eq!(raster_scale(&projective), (1.0, 1.0));
    // A mirror scaled is drawn at the scale, then reflected; the
    // scale is rounded to a sixty-fourth.
    assert_eq!(raster_scale(&Matrix::scale(-2.0, 2.0, 1.0)), (2.0, 2.0));
    assert_eq!(
        raster_scale(&Matrix::scale(4.0 / 3.0, 1.0, 1.0)),
        (85.0 / 64.0, 1.0)
    );
    // Taken out again exactly, the layer at its scale is laid over
    // the raster by the translation alone.
    assert_eq!(
        unscaled(&scaled, (1.5, 0.75)),
        Matrix::translate(3.0, 4.0, 0.0)
    );
}

#[test]
fn the_rounding_of_a_blend_is_f32_rounds_saturated() {
    let mut v = -3.0f32;
    while v < 260.0 {
        assert_eq!(rounded(v), v.round() as u8, "{v}");
        // Each half and the floats either side of it.
        for w in [v + 0.5, (v + 0.5).next_up(), (v + 0.5).next_down()] {
            assert_eq!(rounded(w), w.round() as u8, "{w}");
        }
        v += 0.125;
    }
    for w in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e30, -0.0] {
        assert_eq!(rounded(w), w.round() as u8, "{w}");
    }
}

#[test]
fn a_scroll_moves_the_last_frames_pixels_and_draws_what_remains() {
    // M19.4: a page of two scrolled layers of tiles over a backdrop,
    // with boxes that do not scroll between and over them and a
    // scrollbar's thumb, scrolled by whole pixels a frame, its
    // content and its fixed boxes changed now and then: each frame
    // drawn from the last is a whole raster's, and a scroll moves
    // the last frame's pixels rather than drawing them all again.
    let (w, h) = (120u32, 96u32);
    let mut retained = test_backend();
    let mut whole = test_backend();
    // The frames scrolled by a few pixels, and those of them drawn
    // by moving the last one's pixels.
    let (mut moved, mut small) = (0, 0);
    for seed in 1..=60u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let content = |rng: &mut Rng| -> Vec<DisplayItem> {
            (0..6 + rng.below(10))
                .map(|_| match rng.below(4) {
                    0 => DisplayItem::Text {
                        text: ["Ag", "hello", "M w"][rng.below(3)].to_string(),
                        x: rng.coord(0.0, 100.0),
                        y: rng.coord(10.0, 400.0).round(),
                        size: [12.0, 16.0][rng.below(2)],
                        color: rng.color(),
                        font: Default::default(),
                    },
                    1 => DisplayItem::Border {
                        x: rng.coord(0.0, 90.0).round(),
                        y: rng.coord(0.0, 380.0).round(),
                        w: rng.coord(4.0, 40.0).round(),
                        h: rng.coord(4.0, 40.0).round(),
                        widths: [1.0, 2.0, 1.0, 3.0],
                        color: rng.color(),
                    },
                    _ => rect(
                        rng.coord(0.0, 100.0),
                        rng.coord(0.0, 400.0),
                        rng.coord(2.0, 50.0),
                        rng.coord(2.0, 30.0),
                        rng.color(),
                    ),
                })
                .collect()
        };
        let mut pieces = [content(&mut rng), content(&mut rng)];
        let mut fixed = rect(
            rng.coord(0.0, 80.0),
            rng.coord(0.0, 60.0),
            30.0,
            20.0,
            rng.color(),
        );
        let mut scroll = 0.0f32;
        // A backdrop on even seeds, a clear frame under the content
        // on odd ones; a fixed label, which is no rectangle, over it.
        let backdrop = seed % 2 == 0;
        let list = |pieces: &[Vec<DisplayItem>; 2], fixed: &DisplayItem, scroll: f32| {
            let mut items = Vec::new();
            if backdrop {
                items.push(rect(
                    0.0,
                    0.0,
                    w as f32,
                    h as f32,
                    Rgba8::rgb(250, 250, 240),
                ));
            }
            items.push(DisplayItem::Text {
                text: "fixed".to_string(),
                x: 4.0,
                y: 60.0,
                size: 12.0,
                color: Rgba8::rgb(30, 30, 30),
                font: Default::default(),
            });
            for (n, piece) in pieces.iter().enumerate() {
                items.push(DisplayItem::PushGroup {
                    matrix: Matrix::translate(0.0, -scroll, 0.0),
                    opacity: 1.0,
                    key: GroupKey::Document(n as u32),
                    layer: Some(LayerReason::Scrolled),
                    mask: None,
                    filters: None,
                });
                items.extend(piece.iter().cloned());
                items.push(DisplayItem::PopGroup);
                if n == 0 {
                    items.push(fixed.clone());
                }
            }
            items.push(rect(
                w as f32 - 6.0,
                scroll / 4.0,
                6.0,
                12.0,
                Rgba8::rgb(90, 90, 90),
            ));
            DisplayList { items }
        };
        retained.forget_frame();
        retained.rasterize(&list(&pieces, &fixed, scroll), w, h);
        for step in 0..14 {
            match rng.below(6) {
                0 => {
                    let piece = &mut pieces[rng.below(2)];
                    let at = rng.below(piece.len());
                    piece[at] = content(&mut rng).remove(0);
                }
                1 => {
                    fixed = rect(
                        rng.coord(0.0, 80.0),
                        rng.coord(0.0, 60.0),
                        30.0,
                        20.0,
                        rng.color(),
                    )
                }
                _ => {}
            }
            let was = scroll;
            scroll = (scroll + [-37.0, -5.0, 0.0, 3.0, 24.0, 61.0][rng.below(6)]).clamp(0.0, 300.0);
            let current = list(&pieces, &fixed, scroll);
            let pixels = retained.rasterize(&current, w, h).to_vec();
            whole.forget_frame();
            let expect = whole.rasterize(&current, w, h).to_vec();
            let diff = differing(&pixels, &expect, w as usize, h as usize);
            assert!(
                diff.is_empty(),
                "seed {seed}, step {step}: {:?} {:?} differs at {:?}",
                retained.layered().moved,
                retained.redrawn(),
                &diff[..diff.len().min(8)]
            );
            if scroll != was && (scroll - was).abs() <= 5.0 {
                small += 1;
                if retained.layered().moved.is_some() {
                    moved += 1;
                }
            }
        }
    }
    assert!(
        moved * 4 > small * 3,
        "{moved} of {small} frames scrolled by a few pixels moved the last one's pixels"
    );
}

#[test]
fn a_border_is_one_band_whose_corners_are_covered_once() {
    // A border moved half a pixel each way: its edges fall between
    // pixels, and the pixel at its corner is a quarter covered, as
    // the band covers it, not the 7/16 two strips over each other
    // would give; the pixels along its edge are half covered, those
    // inside the band whole, and the padding box not at all.
    let red = Rgba8::rgb(255, 0, 0);
    let list = DisplayList {
        items: vec![
            group(Matrix::translate(0.5, 0.5, 0.0), 1.0),
            DisplayItem::Border {
                x: 0.0,
                y: 0.0,
                w: 12.0,
                h: 12.0,
                widths: [3.0; 4],
                color: red,
            },
            DisplayItem::PopGroup,
        ],
    };
    let frame = raster(&list, 16, 16);
    let alpha = |x: usize, y: usize| px(&frame, 16, x, y)[3] as i32;
    assert!((alpha(0, 0) - 64).abs() <= 8, "corner {}", alpha(0, 0));
    assert!((alpha(12, 12) - 64).abs() <= 8, "corner {}", alpha(12, 12));
    assert!((alpha(6, 0) - 128).abs() <= 8, "edge {}", alpha(6, 0));
    assert!((alpha(0, 6) - 128).abs() <= 8, "edge {}", alpha(0, 6));
    assert_eq!((alpha(6, 1), alpha(1, 6), alpha(2, 2)), (255, 255, 255));
    assert!((alpha(3, 6) - 128).abs() <= 8, "inner edge {}", alpha(3, 6));
    assert_eq!(alpha(6, 6), 0);
    // On whole pixels it is the four strips it was, pixel for pixel.
    let band = DisplayList {
        items: vec![DisplayItem::Border {
            x: 2.0,
            y: 1.0,
            w: 10.0,
            h: 9.0,
            widths: [1.0, 2.0, 3.0, 4.0],
            color: red,
        }],
    };
    let strips = DisplayList {
        items: vec![
            rect(2.0, 1.0, 10.0, 1.0, red),
            rect(2.0, 7.0, 10.0, 3.0, red),
            rect(2.0, 1.0, 4.0, 9.0, red),
            rect(10.0, 1.0, 2.0, 9.0, red),
        ],
    };
    assert_eq!(raster(&band, 16, 16), raster(&strips, 16, 16));
}

#[test]
fn a_group_drawn_through_gives_the_pixels_of_a_raster_of_its_items_there() {
    // M19: a group that only translates and scales is drawn into the
    // frame, its items mapped, so that a box moved or scaled matches
    // a box laid out there, byte for byte.
    let (w, h) = (64u32, 48u32);
    let red = Rgba8::rgb(255, 0, 0);
    let list = |items: Vec<DisplayItem>| {
        let mut all = vec![white_frame(w as f32, h as f32)];
        all.extend(items);
        DisplayList { items: all }
    };
    // Moved by (10, 6), fractional edge and all.
    let moved = list(vec![
        group(Matrix::translate(10.0, 6.0, 0.0), 1.0),
        rect(5.5, 4.0, 20.0, 10.0, red),
        DisplayItem::PopGroup,
    ]);
    let direct = list(vec![rect(15.5, 10.0, 20.0, 10.0, red)]);
    assert_eq!(raster(&moved, w, h), raster(&direct, w, h));
    // Scaled by 2 about the origin.
    let scaled = list(vec![
        group(Matrix::scale(2.0, 2.0, 1.0), 1.0),
        rect(5.0, 4.0, 10.0, 5.0, red),
        DisplayItem::PopGroup,
    ]);
    let direct = list(vec![rect(10.0, 8.0, 20.0, 10.0, red)]);
    assert_eq!(raster(&scaled, w, h), raster(&direct, w, h));
    // A clip inside the group is mapped with it.
    let clipped = list(vec![
        group(Matrix::scale(2.0, 2.0, 1.0), 1.0),
        DisplayItem::PushClip {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 5.0,
        },
        rect(0.0, 0.0, 30.0, 30.0, red),
        DisplayItem::PopClip,
        DisplayItem::PopGroup,
    ]);
    let direct = list(vec![rect(0.0, 0.0, 20.0, 10.0, red)]);
    assert_eq!(raster(&clipped, w, h), raster(&direct, w, h));
    // Groups nest, the matrices composing from the inside out.
    let nested = list(vec![
        group(Matrix::translate(10.0, 0.0, 0.0), 1.0),
        group(Matrix::scale(2.0, 2.0, 1.0), 1.0),
        rect(1.0, 1.0, 4.0, 4.0, red),
        DisplayItem::PopGroup,
        DisplayItem::PopGroup,
    ]);
    let direct = list(vec![rect(12.0, 2.0, 8.0, 8.0, red)]);
    assert_eq!(raster(&nested, w, h), raster(&direct, w, h));
    // Text in a group scaled by 2 is rasterized at twice its size:
    // the glyph of 32px text, placed from the mapped origin.
    let text = |x: f32, y: f32, size: f32| DisplayItem::Text {
        text: "M".to_string(),
        x,
        y,
        size,
        color: Rgba8::rgb(0, 0, 0),
        font: Default::default(),
    };
    let scaled = list(vec![
        group(Matrix::scale(2.0, 2.0, 1.0), 1.0),
        text(4.0, 20.0, 16.0),
        DisplayItem::PopGroup,
    ]);
    let direct = list(vec![text(8.0, 40.0, 32.0)]);
    let (a, b) = (raster(&scaled, w, h), raster(&direct, w, h));
    assert_eq!(differing(&a, &b, w as usize, h as usize), []);
    assert_ne!(a, raster(&list(vec![]), w, h), "the glyph is drawn");
}

#[test]
fn an_opacity_group_is_composited_as_one() {
    // css-color-4 §3.2 (M19): the group's items do not show through
    // one another; the whole is blended at the opacity.
    let (w, h) = (48u32, 32u32);
    let list = DisplayList {
        items: vec![
            white_frame(w as f32, h as f32),
            group(Matrix::IDENTITY, 0.5),
            rect(10.0, 10.0, 20.0, 15.0, Rgba8::rgb(255, 0, 0)),
            rect(20.0, 10.0, 20.0, 15.0, Rgba8::rgb(0, 0, 255)),
            DisplayItem::PopGroup,
        ],
    };
    let pixels = raster(&list, w, h);
    let near = |got: [u8; 4], want: [u8; 4]| {
        got.iter()
            .zip(want.iter())
            .all(|(g, w)| (*g as i32 - *w as i32).abs() <= 1)
    };
    let at = |x, y| px(&pixels, w as usize, x, y);
    assert!(near(at(15, 15), [255, 128, 128, 255]), "{:?}", at(15, 15));
    assert!(
        near(at(25, 15), [128, 128, 255, 255]),
        "where the two overlap, the later one alone at half: {:?}",
        at(25, 15)
    );
    assert_eq!(at(5, 5), [255, 255, 255, 255]);
}

#[test]
fn a_rotated_group_is_composited_from_a_scratch_and_a_right_angle_is_exact() {
    // M19: a 20 by 10 box at (20, 10) turned a quarter about its
    // centre (30, 15) is the 10 by 20 box at (25, 5), pixel for
    // pixel, the resampling landing on whole pixels.
    let (w, h) = (64u32, 48u32);
    let red = Rgba8::rgb(255, 0, 0);
    let about = Matrix::translate(30.0, 15.0, 0.0)
        .then(&Matrix::rotate_z(90.0))
        .then(&Matrix::translate(-30.0, -15.0, 0.0));
    let rotated = DisplayList {
        items: vec![
            white_frame(w as f32, h as f32),
            group(about, 1.0),
            rect(20.0, 10.0, 20.0, 10.0, red),
            DisplayItem::PopGroup,
        ],
    };
    let direct = DisplayList {
        items: vec![
            white_frame(w as f32, h as f32),
            rect(25.0, 5.0, 10.0, 20.0, red),
        ],
    };
    let (a, b) = (raster(&rotated, w, h), raster(&direct, w, h));
    assert_eq!(differing(&a, &b, w as usize, h as usize), []);
    // Turned by 45 degrees, the box's corners are where the matrix
    // puts them: its centre stays red, the old corners are white.
    let about = Matrix::translate(30.0, 15.0, 0.0)
        .then(&Matrix::rotate_z(45.0))
        .then(&Matrix::translate(-30.0, -15.0, 0.0));
    let turned = DisplayList {
        items: vec![
            white_frame(w as f32, h as f32),
            group(about, 1.0),
            rect(20.0, 10.0, 20.0, 10.0, red),
            DisplayItem::PopGroup,
        ],
    };
    let pixels = raster(&turned, w, h);
    assert_eq!(px(&pixels, w as usize, 30, 15), [255, 0, 0, 255]);
    assert_eq!(px(&pixels, w as usize, 30, 20), [255, 0, 0, 255]);
    assert_eq!(px(&pixels, w as usize, 38, 11), [255, 255, 255, 255]);
    assert_eq!(px(&pixels, w as usize, 22, 19), [255, 255, 255, 255]);
}

/// A reference for a group composited from a scratch: `items`
/// rasterized in their own coordinates on a clear pixmap at
/// `(ox, oy)`, then each pixel of a `w` by `h` frame over `under`
/// taken from the point `matrix` maps to its centre, sampled
/// bilinearly between texel centres, clamped to the scratch, and
/// blended over at `opacity`; `None` where the frame is left alone.
fn reference_composite(
    items: &[DisplayItem],
    (ox, oy, sw, sh): (f32, f32, u32, u32),
    matrix: Matrix,
    opacity: f32,
    under: &[u8],
    w: u32,
    h: u32,
) -> Vec<u8> {
    let mut backend = test_backend();
    let mut scratch = tiny_skia::Pixmap::new(sw, sh).unwrap();
    let base = Matrix::translate(-ox, -oy, 0.0);
    backend.draw_items(&mut scratch, items, State::based(sw, sh, base));
    let inverse = matrix.inverse().unwrap();
    let texel = |x: i64, y: i64| -> [f32; 4] {
        let x = x.clamp(0, sw as i64 - 1) as usize;
        let y = y.clamp(0, sh as i64 - 1) as usize;
        let p = px(scratch.data(), sw as usize, x, y);
        p.map(|c| c as f32 / 255.0)
    };
    let mut out = under.to_vec();
    for y in 0..h as usize {
        for x in 0..w as usize {
            let (gx, gy) = inverse.project(x as f32 + 0.5, y as f32 + 0.5).unwrap();
            // Inside the scratch's rectangle, as the fill of it is.
            let (lx, ly) = (gx - ox, gy - oy);
            if lx < 0.0 || ly < 0.0 || lx >= sw as f32 || ly >= sh as f32 {
                continue;
            }
            let (sx, sy) = (lx - 0.5, ly - 0.5);
            let (x0, y0) = (sx.floor(), sy.floor());
            let (fx, fy) = (sx - x0, sy - y0);
            let (x0, y0) = (x0 as i64, y0 as i64);
            let mut c = [0.0f32; 4];
            for (dx, dy, wgt) in [
                (0, 0, (1.0 - fx) * (1.0 - fy)),
                (1, 0, fx * (1.0 - fy)),
                (0, 1, (1.0 - fx) * fy),
                (1, 1, fx * fy),
            ] {
                let t = texel(x0 + dx, y0 + dy);
                for k in 0..4 {
                    c[k] += t[k] * wgt;
                }
            }
            let i = (y * w as usize + x) * 4;
            for k in 0..4 {
                let src = c[k] * opacity;
                let dst = out[i + k] as f32 / 255.0;
                out[i + k] = ((src + dst * (1.0 - c[3] * opacity)) * 255.0).round() as u8;
            }
        }
    }
    out
}

#[test]
fn a_scratch_composite_samples_as_the_reference_does() {
    // The backend's composite of a turned group against a reference
    // written out in full: where they differ says how tiny-skia
    // samples. A translucent box with fractional edges, turned by
    // 30 degrees, over a white frame.
    let (w, h) = (64u32, 48u32);
    let color = Rgba8 {
        r: 122,
        g: 238,
        b: 153,
        a: 200,
    };
    let about = Matrix::translate(30.0, 20.0, 0.0)
        .then(&Matrix::rotate_z(30.0))
        .then(&Matrix::translate(-30.0, -20.0, 0.0));
    let items = vec![rect(21.4, 14.8, 18.6, 11.2, color)];
    let list = DisplayList {
        items: vec![
            white_frame(w as f32, h as f32),
            group(about, 1.0),
            items[0].clone(),
            DisplayItem::PopGroup,
        ],
    };
    let got = raster(&list, w, h);
    let white = raster(
        &DisplayList {
            items: vec![white_frame(w as f32, h as f32)],
        },
        w,
        h,
    );
    let want = reference_composite(&items, (20.0, 13.0, 22, 15), about, 1.0, &white, w, h);
    let diff = differing(&got, &want, w as usize, h as usize);
    let big: Vec<&(usize, usize, [u8; 4], [u8; 4])> = diff
        .iter()
        .filter(|(_, _, a, b)| {
            a.iter()
                .zip(b)
                .any(|(x, y)| (*x as i32 - *y as i32).abs() > 2)
        })
        .collect();
    assert!(
        big.is_empty(),
        "{big:?}; {} pixels differ in all",
        diff.len()
    );
}

#[test]
fn a_layer_is_drawn_once_and_composited_after_wherever_its_matrix_puts_it() {
    // M19: a group that is a layer is rasterized into its layer the
    // first time and composited from it after; a new matrix or
    // opacity draws nothing into it, and the frame is a fresh
    // raster's, whether the matrix moves it by whole pixels, by a
    // fraction, or turns it.
    let (w, h) = (48u32, 40u32);
    let mut backend = test_backend();
    let key = fresh_key();
    let list = |matrix: Matrix, opacity: f32| DisplayList {
        items: vec![
            white_frame(w as f32, h as f32),
            DisplayItem::PushGroup {
                matrix,
                opacity,
                key,
                layer: Some(LayerReason::WillChange),
                mask: None,
                filters: None,
            },
            rect(4.0, 4.0, 10.0, 10.0, Rgba8::rgb(0, 0, 255)),
            DisplayItem::Text {
                text: "Ag".to_string(),
                x: 4.0,
                y: 30.0,
                size: 12.0,
                color: Rgba8::rgb(0, 0, 0),
                font: Default::default(),
            },
            DisplayItem::PopGroup,
        ],
    };
    let first = list(Matrix::translate(10.0, 10.0, 0.0), 1.0);
    let pixels = backend.rasterize(&first, w, h).to_vec();
    assert_eq!(backend.layered().rasterized, vec![(key, 1)]);
    assert_eq!(backend.layered().composited, vec![key]);
    assert_eq!(px(&pixels, w as usize, 15, 15), [0, 0, 255, 255]);
    let layers = backend.layers();
    assert_eq!(layers.len(), 1);
    assert_eq!(
        (layers[0].key, layers[0].reason),
        (key, LayerReason::WillChange)
    );
    assert_eq!(layers[0].tiles, 0);
    assert!(layers[0].bytes > 0 && backend.layer_bytes() == layers[0].bytes);
    for (matrix, opacity) in [
        (Matrix::translate(20.0, 12.0, 0.0), 1.0),
        (Matrix::translate(20.5, 12.25, 0.0), 1.0),
        (Matrix::translate(20.0, 12.0, 0.0), 0.5),
        (
            Matrix::translate(24.0, 20.0, 0.0)
                .then(&Matrix::rotate_z(30.0))
                .then(&Matrix::translate(-9.0, -9.0, 0.0)),
            0.8,
        ),
        (Matrix::scale(1.5, 1.5, 1.0), 1.0),
        (
            Matrix::translate(3.0, 1.0, 0.0).then(&Matrix::scale(1.5, 1.5, 1.0)),
            1.0,
        ),
    ] {
        let moved = list(matrix, opacity);
        let pixels = backend.rasterize(&moved, w, h).to_vec();
        let layered = backend.layered();
        // A new scale draws the layer again at it, once.
        let scaled = matrix.at(0, 0) == 1.5 && matrix.at(0, 3) == 0.0;
        assert_eq!(layered.rasterized.is_empty(), !scaled, "{layered:?}");
        assert_eq!(layered.composited, vec![key]);
        let mut fresh = test_backend();
        assert_eq!(
            pixels,
            fresh.rasterize(&moved, w, h).to_vec(),
            "{matrix:?} {opacity}"
        );
    }
}

#[test]
fn a_group_whose_opacity_alone_changed_is_drawn_again() {
    // What an animation of an opacity changes at each frame (M22.4):
    // the group's opacity, its matrix and its items as they were.
    // The items draw otherwise under it, a layer or not, and the
    // frame is a fresh raster's.
    let (w, h) = (48u32, 40u32);
    for layer in [None, Some(LayerReason::WillChange)] {
        let mut backend = test_backend();
        let key = fresh_key();
        let list = |opacity: f32| DisplayList {
            items: vec![
                white_frame(w as f32, h as f32),
                DisplayItem::PushGroup {
                    matrix: Matrix::translate(10.0, 10.0, 0.0),
                    opacity,
                    key,
                    layer,
                    mask: None,
                    filters: None,
                },
                rect(4.0, 4.0, 10.0, 10.0, Rgba8::rgb(0, 0, 255)),
                DisplayItem::PopGroup,
            ],
        };
        backend.rasterize(&list(1.0), w, h);
        for opacity in [0.5, 0.2, 1.0, 0.0] {
            let pixels = backend.rasterize(&list(opacity), w, h).to_vec();
            assert!(
                matches!(backend.redrawn(), Redrawn::Rects(rects) if !rects.is_empty()),
                "{layer:?} {opacity}: {:?}",
                backend.redrawn()
            );
            assert_eq!(
                pixels,
                test_backend().rasterize(&list(opacity), w, h).to_vec(),
                "{layer:?} {opacity}"
            );
        }
    }
}

#[test]
fn a_group_drawn_into_another_layer_than_the_last_frames_is_drawn_again() {
    // A fixed box among the document's content cuts it into scrolled
    // groups (M19); one held from a frame that had it comes back with
    // a box that the last frame drew into the first group's layer.
    // The box's items and the groups' states are what they were but
    // for the layer they are drawn into, whose tiles start elsewhere:
    // the box's own layer is resampled into them otherwise, and the
    // frame must be a fresh raster's.
    let (w, h) = (160u32, 120u32);
    let (first, second) = (fresh_key(), fresh_key());
    let (turned, skewed) = (fresh_key(), fresh_key());
    let scrolled = |key: GroupKey, dy: f32| DisplayItem::PushGroup {
        matrix: Matrix::translate(0.0, dy, 0.0),
        opacity: 1.0,
        key,
        layer: Some(LayerReason::Scrolled),
        mask: None,
        filters: None,
    };
    let layer = |key: GroupKey, m: [f32; 16], opacity: f32, text: &str, y: f32| {
        [
            DisplayItem::PushGroup {
                matrix: Matrix(m),
                opacity,
                key,
                layer: Some(LayerReason::Transformed),
                mask: None,
                filters: None,
            },
            DisplayItem::Text {
                text: text.to_string(),
                x: 4.0,
                y,
                size: 10.0,
                color: Rgba8::rgb(0, 0, 0),
                font: Default::default(),
            },
            DisplayItem::PopGroup,
        ]
    };
    let ib = layer(
        turned,
        [
            0.9396926,
            0.34202015,
            0.0,
            0.0,
            -0.34202015,
            0.9396926,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0,
            0.0,
            40.015938,
            4.0583344,
            0.0,
            1.0,
        ],
        0.6,
        "ib",
        119.0,
    );
    let last = layer(
        skewed,
        [
            1.0, 0.0, 0.0, 0.0, 0.17632698, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -23.010666, -4.0,
            0.0, 1.0,
        ],
        0.3,
        "last",
        130.0,
    );
    let background = white_frame(w as f32, h as f32);
    let held = DisplayList {
        items: vec![scrolled(second, 0.0), DisplayItem::PopGroup],
    };
    let mut items = vec![background.clone(), scrolled(first, -16.0)];
    items.extend(ib.clone());
    items.extend(last.clone());
    items.push(DisplayItem::PopGroup);
    let one = DisplayList { items };
    let mut items = vec![background, scrolled(first, -16.0)];
    items.extend(ib);
    items.extend([DisplayItem::PopGroup, scrolled(second, -16.0)]);
    items.extend(last);
    items.push(DisplayItem::PopGroup);
    let cut = DisplayList { items };
    let mut backend = test_backend();
    for (step, list) in [&held, &one, &cut].into_iter().enumerate() {
        let pixels = backend.rasterize(list, w, h).to_vec();
        assert!(
            pixels == test_backend().rasterize(list, w, h),
            "step {step}: {:?}",
            backend.redrawn()
        );
    }
}

#[test]
fn a_list_given_draws_what_a_list_lent_does() {
    // The engine gives each frame's list to the backend, which keeps
    // it as the last frame's without a copy: the frames, drawn in
    // part from the one before as lists given and lent alternate,
    // are a fresh raster's.
    let (w, h) = (60u32, 40u32);
    let list = |step: u8| DisplayList {
        items: vec![
            white_frame(w as f32, h as f32),
            rect(
                4.0 + step as f32 * 3.0,
                6.0,
                10.0,
                12.0,
                Rgba8::rgb(200, step * 20, 40),
            ),
            rect(30.0, 20.0, 8.0, 8.0, Rgba8::rgb(0, 0, 255)),
        ],
    };
    let mut backend = test_backend();
    for step in 0..8 {
        let pixels = if step % 2 == 0 {
            backend.rasterize_owned(list(step), w, h).to_vec()
        } else {
            backend.rasterize(&list(step), w, h).to_vec()
        };
        if step > 0 {
            assert!(
                matches!(backend.redrawn(), Redrawn::Rects(_)),
                "{step}: {:?}",
                backend.redrawn()
            );
        }
        assert_eq!(
            pixels,
            test_backend().rasterize(&list(step), w, h),
            "{step}"
        );
    }
    assert!(backend.rasterize_owned(list(0), 10_000, 10_000).is_empty());
}

#[test]
fn a_scrolled_layer_is_tiles_that_a_scroll_composites_and_time_draws_ahead() {
    // M19.4: a scrolled group is kept as tiles of the rows the
    // raster shows, with the rows a viewport's height either side
    // drawn after the frame while there is time; a scroll by whole
    // pixels composites the tiles, drawing into none while the
    // rows it shows are held, and the frame is a fresh raster's.
    let (w, h) = (40u32, 64u32);
    let mut backend = test_backend();
    let key = fresh_key();
    let list = |scroll: f32| {
        let mut items = vec![
            white_frame(w as f32, h as f32),
            DisplayItem::PushGroup {
                matrix: Matrix::translate(0.0, -scroll, 0.0),
                opacity: 1.0,
                key,
                layer: Some(LayerReason::Scrolled),
                mask: None,
                filters: None,
            },
        ];
        for i in 0..40 {
            let y = i as f32 * 50.0;
            items.push(rect(
                4.0,
                y + 2.0,
                20.0,
                30.0,
                Rgba8::rgb(i * 6, 0, 255 - i * 6),
            ));
        }
        items.push(DisplayItem::PopGroup);
        DisplayList { items }
    };
    backend.rasterize(&list(0.0), w, h);
    let layers = backend.layers();
    assert_eq!(layers.len(), 1);
    assert_eq!(layers[0].reason, LayerReason::Scrolled);
    assert_eq!(layers[0].tiles, 1, "the row the frame shows alone");
    assert_eq!(backend.layered().rasterized, vec![(key, 1)]);
    assert_eq!(backend.layered().prepainted, 0);
    // With no time, nothing is drawn ahead, and the margin's rows
    // wait; with time after the frame, they are drawn.
    assert_eq!(backend.draw_ahead(Instant::now()), 0);
    assert_eq!(backend.layers()[0].tiles, 1);
    let far = Instant::now() + std::time::Duration::from_secs(5);
    let ahead = backend.draw_ahead(far);
    assert!(ahead >= 1);
    assert_eq!(backend.layered().prepainted, ahead);
    assert_eq!(
        backend.layers()[0].tiles,
        1 + ahead,
        "{:?}",
        backend.layers()
    );
    assert_eq!(backend.draw_ahead(far), 0, "the margin is drawn");
    backend.rasterize(&list(0.0), w, h);
    assert!(backend.layered().rasterized.is_empty());
    // A scroll within the rows held, each frame followed by the
    // rows the margin reaches next drawn ahead: composited, nothing
    // drawn into the rows shown.
    let mut prepainted = 0;
    for scroll in [30.0, 100.0, 140.0, 250.0, 300.0] {
        let pixels = backend.rasterize(&list(scroll), w, h).to_vec();
        let layered = backend.layered();
        assert!(layered.rasterized.is_empty(), "{scroll}: {layered:?}");
        assert_eq!(layered.composited, vec![key]);
        prepainted += backend.draw_ahead(far);
        let mut fresh = test_backend();
        assert_eq!(
            pixels,
            fresh.rasterize(&list(scroll), w, h).to_vec(),
            "{scroll}"
        );
    }
    assert!(prepainted >= 1);
    // A scroll far off: the rows it shows, two across a tile's
    // edge, are drawn now, and the rows far behind let go.
    let pixels = backend.rasterize(&list(1500.0), w, h).to_vec();
    assert_eq!(backend.layered().rasterized, vec![(key, 2)]);
    let mut fresh = test_backend();
    assert_eq!(pixels, fresh.rasterize(&list(1500.0), w, h).to_vec());
    assert!(backend.layers()[0].tiles <= 3, "{:?}", backend.layers());
    // A change in the content draws again in the tiles it reaches,
    // and nowhere else: one rectangle's colour, in the row shown.
    let mut changed = list(1500.0);
    changed.items[2 + 30] = rect(4.0, 1502.0, 20.0, 30.0, Rgba8::rgb(0, 255, 0));
    let pixels = backend.rasterize(&changed, w, h).to_vec();
    assert_eq!(backend.layered().rasterized, vec![(key, 1)]);
    assert_eq!(px(&pixels, w as usize, 10, 10), [0, 255, 0, 255]);
    let mut fresh = test_backend();
    assert_eq!(pixels, fresh.rasterize(&changed, w, h).to_vec());
}

#[test]
fn a_scrolled_layers_tiles_drawn_again_from_the_last_are_a_whole_raster() {
    // 2026-12-10: a tile's damaged rectangles are drawn again one by
    // one, not as their union. Random items in a scrolled layer, a
    // few changed, put in or resized a frame, scrolled now and then:
    // each frame is a fresh raster's.
    let (w, h) = (96u32, 80u32);
    let key = fresh_key();
    let list = |content: &[DisplayItem], scroll: f32| {
        let mut items = vec![
            white_frame(w as f32, h as f32),
            DisplayItem::PushGroup {
                matrix: Matrix::translate(0.0, -scroll, 0.0),
                opacity: 1.0,
                key,
                layer: Some(LayerReason::Scrolled),
                mask: None,
                filters: None,
            },
        ];
        items.extend(content.iter().cloned());
        items.push(DisplayItem::PopGroup);
        DisplayList { items }
    };
    for seed in 1..=60u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x51);
        let mut content: Vec<DisplayItem> = (0..60)
            .map(|_| random_item(&mut rng, w as f32, 400.0))
            .collect();
        let mut scroll = rng.coord(0.0, 300.0).round();
        let mut backend = test_backend();
        backend.rasterize(&list(&content, scroll), w, h);
        for step in 0..8 {
            for _ in 0..1 + rng.below(4) {
                let at = rng.below(content.len());
                match rng.below(3) {
                    0 => content[at] = random_item(&mut rng, w as f32, 400.0),
                    1 => {
                        if let DisplayItem::Rect { w: rw, h: rh, .. } = &mut content[at] {
                            *rw = (*rw + rng.coord(-8.0, 8.0)).max(0.0);
                            *rh = (*rh + rng.coord(-8.0, 8.0)).max(0.0);
                        }
                    }
                    _ => content.insert(at, random_item(&mut rng, w as f32, 400.0)),
                }
            }
            if rng.below(3) == 0 {
                scroll = rng.coord(0.0, 300.0).round();
            }
            let pixels = backend.rasterize(&list(&content, scroll), w, h).to_vec();
            let mut fresh = test_backend();
            assert!(
                pixels == fresh.rasterize(&list(&content, scroll), w, h).to_vec(),
                "seed {seed}, step {step}: {:?}",
                backend.layered()
            );
        }
    }
}

#[test]
fn the_budget_caps_the_layers_and_a_frame_without_room_draws_through() {
    // M19.6: a thousand groups that are layers hold no more than
    // the budget allows, the frame is a fresh raster's all the
    // same, and a budget of nothing keeps no layer at all.
    let (w, h) = (64u32, 64u32);
    let mut items = vec![white_frame(w as f32, h as f32)];
    for i in 0..1000u32 {
        items.push(DisplayItem::PushGroup {
            matrix: Matrix::translate((i % 50) as f32, (i / 50) as f32 * 3.0, 0.0),
            opacity: 1.0,
            key: GroupKey::Document(i),
            layer: Some(LayerReason::WillChange),
            mask: None,
            filters: None,
        });
        items.push(rect(
            0.0,
            0.0,
            6.0,
            6.0,
            Rgba8::rgb((i * 7) as u8, (i * 3) as u8, 9),
        ));
        items.push(DisplayItem::PopGroup);
    }
    let list = DisplayList { items };
    let mut unbounded = test_backend();
    let want = unbounded.rasterize(&list, w, h).to_vec();
    assert_eq!(unbounded.layers().len(), 1000);
    let mut capped = test_backend();
    capped.set_layer_budget(20_000);
    assert_eq!(capped.rasterize(&list, w, h), &want[..]);
    assert!(capped.layer_bytes() <= 20_000, "{}", capped.layer_bytes());
    let held = capped.layers().len();
    assert!(held > 0 && held < 1000, "{held}");
    // The same list again: the same layers held, none let go for
    // another, and the frame the same.
    assert_eq!(capped.rasterize(&list, w, h), &want[..]);
    assert_eq!(capped.layers().len(), held);
    let mut none = test_backend();
    none.set_layer_budget(0);
    assert_eq!(none.rasterize(&list, w, h), &want[..]);
    assert!(none.layers().is_empty());
    assert_eq!(none.layer_bytes(), 0);
}

#[test]
fn the_layer_let_go_is_the_one_used_longest_ago_ties_by_key() {
    // M35.5: by the frame each was last used, before the frame
    // given; ties by the key, not by its name.
    struct Held;
    impl Pixels for Held {
        fn bytes(&self) -> usize {
            10
        }
        fn size(&self) -> (u32, u32) {
            (1, 1)
        }
    }
    let mut layers = Layers::<Held>::new();
    for (key, used) in [(3, 5), (1, 7), (2, 5), (0, 9)] {
        let layer = Layer {
            reason: LayerReason::WillChange,
            items: Vec::new(),
            store: Store::Whole {
                pixels: Held,
                origin: (0.0, 0.0),
                scale: (1.0, 1.0),
            },
            used,
        };
        layers.insert(GroupKey::Document(key), layer);
    }
    let held = |layers: &Layers<Held>| {
        let mut keys: Vec<GroupKey> = layers.held.keys().copied().collect();
        keys.sort();
        keys
    };
    let mut gone = Vec::new();
    loop {
        let before = held(&layers);
        if !layers.evict_oldest(9) {
            break;
        }
        let after = held(&layers);
        gone.extend(before.into_iter().filter(|key| !after.contains(key)));
    }
    let document = GroupKey::Document;
    assert_eq!(gone, [document(2), document(3), document(1)]);
    assert_eq!(held(&layers), [document(0)], "used in the frame");
    assert_eq!(layers.bytes(), 10);
}

#[test]
fn eviction_takes_the_least_recently_used_and_never_a_tile_the_frame_shows() {
    // M19.6: under a budget of two tiles, a scrolled layer keeps
    // the row the frame shows and one more, the one used last; a
    // whole layer used by this frame is never let go for a tile.
    let (w, h) = (16u32, 32u32);
    let key = fresh_key();
    let other = fresh_key();
    let list = |scroll: f32| {
        let mut items = vec![
            white_frame(w as f32, h as f32),
            DisplayItem::PushGroup {
                matrix: Matrix::translate(0.0, -scroll, 0.0),
                opacity: 1.0,
                key,
                layer: Some(LayerReason::Scrolled),
                mask: None,
                filters: None,
            },
        ];
        for i in 0..20 {
            items.push(rect(
                2.0,
                i as f32 * 100.0,
                8.0,
                8.0,
                Rgba8::rgb(i * 10, 0, 0),
            ));
        }
        items.push(DisplayItem::PopGroup);
        items.push(DisplayItem::PushGroup {
            matrix: Matrix::translate(8.0, 8.0, 0.0),
            opacity: 1.0,
            key: other,
            layer: Some(LayerReason::WillChange),
            mask: None,
            filters: None,
        });
        items.push(rect(0.0, 0.0, 4.0, 4.0, Rgba8::rgb(0, 0, 255)));
        items.push(DisplayItem::PopGroup);
        DisplayList { items }
    };
    let tile = w as usize * TILE_HEIGHT as usize * 4;
    let mut backend = test_backend();
    backend.set_layer_budget(2 * tile + 1024);
    let far = Instant::now() + std::time::Duration::from_secs(5);
    backend.rasterize(&list(0.0), w, h);
    backend.draw_ahead(far);
    let tiles = |backend: &SoftwareBackend| {
        backend
            .layers()
            .iter()
            .find(|l| l.key == key)
            .map_or(0, |l| l.tiles)
    };
    assert!(tiles(&backend) <= 2, "{:?}", backend.layers());
    assert!(backend.layers().iter().any(|l| l.key == other));
    // Row by row down the content: the budget holds, the frame is
    // right, and the whole layer stays.
    for scroll in [300.0, 600.0, 900.0, 300.0] {
        let pixels = backend.rasterize(&list(scroll), w, h).to_vec();
        backend.draw_ahead(far);
        assert!(backend.layer_bytes() <= 2 * tile + 1024);
        assert!(
            tiles(&backend) >= 1 && tiles(&backend) <= 2,
            "{:?}",
            backend.layers()
        );
        assert!(backend.layers().iter().any(|l| l.key == other));
        let mut fresh = test_backend();
        assert_eq!(
            pixels,
            fresh.rasterize(&list(scroll), w, h).to_vec(),
            "{scroll}"
        );
    }
    // Under a budget below one tile, the scrolled group is drawn
    // through, and the frame is still right.
    backend.set_layer_budget(tile / 2);
    let pixels = backend.rasterize(&list(300.0), w, h).to_vec();
    backend.draw_ahead(far);
    assert_eq!(tiles(&backend), 0);
    let mut fresh = test_backend();
    assert_eq!(pixels, fresh.rasterize(&list(300.0), w, h).to_vec());
}

#[test]
fn a_key_two_groups_share_names_no_layer_and_a_layer_that_comes_or_goes_is_damage() {
    // Two groups under one key are drawn as groups that are no
    // layers, since a layer holds one; and a group that becomes a
    // layer, or stops being one, with a matrix that resamples, is
    // drawn again where it is, as a fresh raster has it.
    let (w, h) = (40u32, 30u32);
    let key = fresh_key();
    let twice = DisplayList {
        items: vec![
            white_frame(w as f32, h as f32),
            DisplayItem::PushGroup {
                matrix: Matrix::translate(2.0, 2.0, 0.0),
                opacity: 1.0,
                key,
                layer: Some(LayerReason::WillChange),
                mask: None,
                filters: None,
            },
            rect(0.0, 0.0, 8.0, 8.0, Rgba8::rgb(255, 0, 0)),
            DisplayItem::PopGroup,
            DisplayItem::PushGroup {
                matrix: Matrix::translate(20.0, 2.0, 0.0),
                opacity: 1.0,
                key,
                layer: Some(LayerReason::WillChange),
                mask: None,
                filters: None,
            },
            rect(0.0, 0.0, 8.0, 8.0, Rgba8::rgb(0, 255, 0)),
            DisplayItem::PopGroup,
        ],
    };
    let mut backend = test_backend();
    let pixels = backend.rasterize(&twice, w, h).to_vec();
    assert_eq!(px(&pixels, w as usize, 5, 5), [255, 0, 0, 255]);
    assert_eq!(px(&pixels, w as usize, 23, 5), [0, 255, 0, 255]);
    assert!(backend.layered().composited.is_empty());
    let fractional = |layer: Option<LayerReason>| DisplayList {
        items: vec![
            white_frame(w as f32, h as f32),
            DisplayItem::PushGroup {
                matrix: Matrix::translate(2.5, 2.5, 0.0),
                opacity: 1.0,
                key,
                layer,
                mask: None,
                filters: None,
            },
            rect(0.0, 0.0, 8.0, 8.0, Rgba8::rgb(255, 0, 0)),
            DisplayItem::PopGroup,
        ],
    };
    let mut backend = test_backend();
    backend.rasterize(&fractional(None), w, h);
    let pixels = backend
        .rasterize(&fractional(Some(LayerReason::WillChange)), w, h)
        .to_vec();
    let mut fresh = test_backend();
    assert_eq!(
        pixels,
        fresh.rasterize(&fractional(Some(LayerReason::WillChange)), w, h)
    );
    let pixels = backend.rasterize(&fractional(None), w, h).to_vec();
    let mut fresh = test_backend();
    assert_eq!(pixels, fresh.rasterize(&fractional(None), w, h));
}

#[test]
fn alignment_matches_the_most_items_in_order_and_tile_rows_hold_the_texels() {
    let items: Vec<DisplayItem> = (0..8)
        .map(|i| rect(i as f32, 0.0, 1.0, 1.0, Rgba8::rgb(i, 0, 0)))
        .collect();
    // Two taken from the start, two added at the end: the six in
    // the middle match.
    let a: Vec<DisplayItem> = items[..6].to_vec();
    let b: Vec<DisplayItem> = items[2..8].to_vec();
    assert_eq!(
        align(&a, &b),
        (2..6).map(|i| (i, i - 2)).collect::<Vec<_>>()
    );
    // One moved from the start to the end: the rest match.
    let mut moved = a.clone();
    let first = moved.remove(0);
    moved.push(first);
    assert_eq!(
        align(&a, &moved),
        (1..6).map(|i| (i, i - 1)).collect::<Vec<_>>()
    );
    assert_eq!(align(&a, &a), (0..6).map(|i| (i, i)).collect::<Vec<_>>());
    assert_eq!(align(&a, &[]), Vec::new());
    // Past the edit limit, the shared start and end, and of the
    // items between, each in both once, a run in order in both: of
    // a list reversed, one or two. (Colours all different:
    // rectangles of one colour are one item resized.)
    let many: Vec<DisplayItem> = (0..MAX_DIFF_EDITS as u32 + 4)
        .map(|i| {
            rect(
                0.0,
                i as f32,
                1.0,
                1.0,
                Rgba8::rgb(i as u8, (i >> 8) as u8, 1),
            )
        })
        .collect();
    let mut other = many.clone();
    other.reverse();
    other[0] = many[0].clone();
    let pairs = align(&many, &other);
    assert_eq!(pairs[0], (0, 0));
    assert!(pairs.len() <= 3, "{pairs:?}");
    assert!(pairs.windows(2).all(|p| p[0].0 < p[1].0 && p[0].1 < p[1].1));
    assert!(pairs.iter().all(|&(i, j)| many[i] == other[j]));
    // A grid of one colour: one rectangle recoloured, the last item
    // changed. Every other rectangle is matched with itself, none
    // slid one along onto its neighbour as one resized.
    let cell = |i: usize| rect(i as f32 * 4.0, 0.0, 2.0, 2.0, Rgba8::rgb(0, 0, 0));
    let mut a: Vec<DisplayItem> = (0..8).map(cell).collect();
    a.push(rect(0.0, 9.0, 1.0, 1.0, Rgba8::rgb(1, 2, 3)));
    let mut b = a.clone();
    b[3] = rect(12.0, 0.0, 2.0, 2.0, Rgba8::rgb(9, 9, 9));
    b[8] = rect(0.0, 9.0, 1.0, 1.0, Rgba8::rgb(3, 2, 1));
    let others = |out: &[usize]| {
        (0..9)
            .filter(|k| !out.contains(k))
            .map(|k| (k, k))
            .collect::<Vec<_>>()
    };
    assert_eq!(align(&a, &b), others(&[3, 8]));
    // A rectangle of it resized: matched in the shared start, the
    // pair after it equal, and between two pairs matched.
    let mut grown = a.clone();
    grown[5] = rect(20.0, 0.0, 3.0, 2.5, Rgba8::rgb(0, 0, 0));
    assert_eq!(align(&a, &grown), others(&[]));
    grown[1] = rect(4.0, 0.0, 2.0, 2.0, Rgba8::rgb(9, 9, 9));
    grown[8] = rect(0.0, 9.0, 1.0, 1.0, Rgba8::rgb(3, 2, 1));
    assert_eq!(align(&a, &grown), others(&[1, 8]));
    assert_eq!(tile_rows(0.0, 256.0), 0..=0);
    assert_eq!(tile_rows(0.0, 256.5), 0..=1);
    assert_eq!(tile_rows(-0.5, 10.0), -1..=0);
    assert!(tile_rows(300.0, 300.0).is_empty());
    assert!(tile_rows(10.0, f32::NAN).is_empty());
    assert_eq!(tile_rows(1000.0, 1001.0), 3..=3);
}
