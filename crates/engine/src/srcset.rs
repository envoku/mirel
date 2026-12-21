//! An `img`'s source set (HTML section 4.8.4.3, G35): its `srcset`
//! candidates, each with a density, a `w` descriptor's measured against
//! its `sizes`; and the one chosen for the display, as Chrome chooses
//! (2026-12-05, measured against its `currentSrc` at two widths and two
//! scales): the least density at or above the display's scale, else the
//! greatest. The engine fetches that one, and `currentSrc` says it.

use style::Media;

/// A candidate's descriptor, as written.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Descriptor {
    /// None: `1x`.
    None,
    /// `<n>w`: the image's width in pixels.
    Width(u32),
    /// `<n>x`: its density.
    Density(f64),
}

/// The candidates of a `srcset` (HTML's "parse a srcset attribute"),
/// each a URL as written and its descriptor; a candidate whose
/// descriptors do not parse is left out.
fn candidates(input: &str) -> Vec<(&str, Descriptor)> {
    let mut out = Vec::new();
    let mut rest = input;
    loop {
        // The splitting loop: white space and commas skipped.
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        if rest.is_empty() {
            return out;
        }
        let end = rest
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(rest.len());
        let (url, after) = rest.split_at(end);
        rest = after;
        let mut descriptors = Vec::new();
        let url = match url.trim_end_matches(',') {
            // Trailing commas end the candidate: no descriptors.
            trimmed if trimmed.len() < url.len() => trimmed,
            _ => {
                rest = tokenize_descriptors(rest, &mut descriptors);
                url
            }
        };
        if let Some(descriptor) = descriptor(&descriptors) {
            out.push((url, descriptor));
        }
    }
}

/// The descriptor tokenizer: `descriptors` read from `input` up to the
/// comma that ends them, or its end; what follows is returned.
fn tokenize_descriptors<'a>(input: &'a str, descriptors: &mut Vec<&'a str>) -> &'a str {
    #[derive(PartialEq)]
    enum State {
        In,
        Parens,
        After,
    }
    let input = input.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let mut state = State::In;
    let mut start = 0;
    for (at, c) in input.char_indices() {
        match state {
            State::In => {
                if c.is_ascii_whitespace() {
                    if start < at {
                        descriptors.push(&input[start..at]);
                    }
                    state = State::After;
                } else if c == ',' {
                    if start < at {
                        descriptors.push(&input[start..at]);
                    }
                    return &input[at + 1..];
                } else if c == '(' {
                    state = State::Parens;
                }
            }
            State::Parens => {
                if c == ')' {
                    state = State::In;
                }
            }
            State::After => {
                if !c.is_ascii_whitespace() {
                    state = State::In;
                    start = at;
                    // Reconsumed: a comma here ends the descriptors.
                    if c == ',' {
                        return &input[at + 1..];
                    }
                    if c == '(' {
                        state = State::Parens;
                    }
                }
            }
        }
    }
    if state != State::After && start < input.len() {
        descriptors.push(&input[start..]);
    }
    ""
}

/// The descriptor parser: one candidate's descriptors, or `None` for an
/// error (two of a kind, a bad number, `h` without `w`).
fn descriptor(descriptors: &[&str]) -> Option<Descriptor> {
    let mut width = None;
    let mut density = None;
    let mut height = None;
    for &d in descriptors {
        let (number, last) = d.split_at(d.len() - d.chars().last()?.len_utf8());
        match last {
            "w" if width.is_none() && density.is_none() => {
                width = Some(non_negative_integer(number).filter(|&w| w > 0)?);
            }
            "x" if width.is_none() && density.is_none() && height.is_none() => {
                density = Some(floating_point(number).filter(|&x| x >= 0.0)?);
            }
            "h" if height.is_none() && density.is_none() => {
                height = Some(non_negative_integer(number).filter(|&h| h > 0)?);
            }
            _ => return None,
        }
    }
    if height.is_some() && width.is_none() {
        return None;
    }
    Some(match (width, density) {
        (Some(w), _) => Descriptor::Width(w),
        (None, Some(x)) => Descriptor::Density(x),
        (None, None) => Descriptor::None,
    })
}

/// A valid non-negative integer (HTML 2.3.4.1): ASCII digits alone.
fn non_negative_integer(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(
        text.parse::<u64>()
            .map_or(u32::MAX, |n| n.min(u32::MAX as u64) as u32),
    )
}

/// A valid floating-point number (HTML 2.3.4.3): `-`? then digits with
/// a fraction, or a fraction alone, then an exponent, all optional but
/// a digit.
fn floating_point(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();
    let mut at = usize::from(bytes.first() == Some(&b'-'));
    let digits = |at: &mut usize| {
        let from = *at;
        while bytes.get(*at).is_some_and(u8::is_ascii_digit) {
            *at += 1;
        }
        *at > from
    };
    let whole = digits(&mut at);
    let mut fraction = false;
    if bytes.get(at) == Some(&b'.') {
        at += 1;
        fraction = digits(&mut at);
        if !fraction {
            return None;
        }
    }
    if !whole && !fraction {
        return None;
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(bytes.get(at), Some(b'-' | b'+')) {
            at += 1;
        }
        if !digits(&mut at) {
            return None;
        }
    }
    (at == bytes.len())
        .then(|| text.parse().ok())
        .flatten()
        .filter(|x: &f64| x.is_finite())
}

/// The URL, as written, of the image an `img` with these attributes
/// shows on `media` (HTML's "select an image source"): its `srcset`'s
/// candidate for the display's scale, `src` among them as `1x` where
/// none is; `src` alone where `srcset` has no candidate. `None` for
/// none, or an empty one.
pub(crate) fn chosen<'a>(
    src: Option<&'a str>,
    srcset: Option<&'a str>,
    sizes: Option<&str>,
    media: &Media,
) -> Option<&'a str> {
    let src = src.filter(|src| !src.is_empty());
    let written = srcset.map(candidates).unwrap_or_default();
    if written.is_empty() {
        return src;
    }
    // `src` is `1x` where no candidate is and none has a width.
    let mut set: Vec<(&str, Descriptor)> = written;
    let one_x = set
        .iter()
        .any(|(_, d)| matches!(d, Descriptor::None) || *d == Descriptor::Density(1.0));
    let widths = set.iter().any(|(_, d)| matches!(d, Descriptor::Width(_)));
    if let Some(src) = src
        && !one_x
        && !widths
    {
        set.push((src, Descriptor::None));
    }
    let size = widths.then(|| f64::from(style::source_size(sizes.unwrap_or(""), media)));
    let mut densities: Vec<(&str, f64)> = Vec::new();
    for (url, d) in set {
        let density = match d {
            Descriptor::None => 1.0,
            Descriptor::Density(x) => x,
            Descriptor::Width(w) => match size {
                Some(size) if size > 0.0 => f64::from(w) / size,
                _ => f64::INFINITY,
            },
        };
        // A later candidate of a density already given is dropped.
        if !densities.iter().any(|&(_, seen)| seen == density) {
            densities.push((url, density));
        }
    }
    let scale = f64::from(media.resolution);
    let above = densities
        .iter()
        .filter(|&&(_, d)| d >= scale)
        .min_by(|a, b| a.1.total_cmp(&b.1));
    let best = above.or_else(|| densities.iter().max_by(|a, b| a.1.total_cmp(&b.1)));
    best.map(|&(url, _)| url).filter(|url| !url.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(width: f32, scale: f32) -> Media {
        Media {
            resolution: scale,
            ..Media::screen(width, 800.0)
        }
    }

    /// HTML's "parse a srcset attribute": URLs to the white space,
    /// trailing commas ending a candidate, descriptors to a comma not in
    /// parentheses; a candidate whose descriptors do not parse is left
    /// out.
    #[test]
    fn a_srcset_is_parsed_as_html_has_it() {
        assert_eq!(
            candidates(" a.png 1x,b.png 2x , c,d.png 3x,, e.png,f.png"),
            [
                ("a.png", Descriptor::Density(1.0)),
                ("b.png", Descriptor::Density(2.0)),
                ("c,d.png", Descriptor::Density(3.0)),
                // A comma inside a URL is the URL's.
                ("e.png,f.png", Descriptor::None),
            ]
        );
        assert_eq!(
            candidates("a.png 100w 50h, b.png 2x 3x, c.png 0w, d.png 1.5x, e.png 1e1x"),
            [
                ("a.png", Descriptor::Width(100)),
                ("d.png", Descriptor::Density(1.5)),
                ("e.png", Descriptor::Density(10.0)),
            ]
        );
        // Left out: a sign, a fraction or a bad unit on a width; a bare
        // dot or a trailing one on a density; a height alone; a width
        // and a density together.
        for bad in ["+1w", "1.5w", "1q", ".x", "1.x", "5h", "10w 2x", "-1x"] {
            assert_eq!(candidates(&format!("a.png {bad}")), [], "{bad}");
        }
        // Parentheses keep a comma in a descriptor (future ones), which
        // fails it.
        assert_eq!(
            candidates("a.png x(1,2), b.png"),
            [("b.png", Descriptor::None)]
        );
        assert_eq!(candidates(""), []);
        assert_eq!(candidates(" , ,"), []);
    }

    /// The choice: the least density at or above the display's scale,
    /// else the greatest; `src` a `1x` candidate where none is and no
    /// candidate has a width; a density given twice kept once, the
    /// first.
    #[test]
    fn the_least_density_at_or_above_the_scale_is_chosen() {
        let set = Some("a.png 1x, b.png 1.5x, c.png 2x");
        assert_eq!(chosen(None, set, None, &at(1280.0, 1.0)), Some("a.png"));
        assert_eq!(chosen(None, set, None, &at(1280.0, 1.25)), Some("b.png"));
        assert_eq!(chosen(None, set, None, &at(1280.0, 1.5)), Some("b.png"));
        assert_eq!(chosen(None, set, None, &at(1280.0, 3.0)), Some("c.png"));
        // `src` as `1x`.
        let two = Some("hi.png 2x");
        assert_eq!(
            chosen(Some("lo.png"), two, None, &at(1280.0, 1.0)),
            Some("lo.png")
        );
        assert_eq!(
            chosen(Some("lo.png"), two, None, &at(1280.0, 2.0)),
            Some("hi.png")
        );
        // Not where a candidate has a width.
        let wide = Some("w.png 640w");
        assert_eq!(
            chosen(Some("src.png"), wide, Some("1280px"), &at(1280.0, 1.0)),
            Some("w.png")
        );
        // The first of a density.
        let twice = Some("one.png, again.png 1x, two.png 2x");
        assert_eq!(
            chosen(Some("src.png"), twice, None, &at(1280.0, 1.0)),
            Some("one.png")
        );
        // Widths against `sizes`, or the viewport.
        let ws = Some("s.png 300w, m.png 600w, l.png 1200w");
        assert_eq!(
            chosen(None, ws, Some("300px"), &at(1280.0, 1.0)),
            Some("s.png")
        );
        assert_eq!(
            chosen(None, ws, Some("300px"), &at(1280.0, 1.5)),
            Some("m.png")
        );
        assert_eq!(chosen(None, ws, None, &at(600.0, 1.0)), Some("m.png"));
        assert_eq!(chosen(None, ws, None, &at(1280.0, 1.0)), Some("l.png"));
        // No candidate: `src`, or none.
        assert_eq!(
            chosen(Some("src.png"), Some(""), None, &at(1280.0, 1.0)),
            Some("src.png")
        );
        assert_eq!(
            chosen(Some(""), Some("a.png 0w"), None, &at(1280.0, 1.0)),
            None
        );
        assert_eq!(chosen(None, None, None, &at(1280.0, 1.0)), None);
    }
}
