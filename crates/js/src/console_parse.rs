//! ECMAScript numeric string parsers (`parseInt` / `parseFloat`).

/// ECMAScript's `StrWhiteSpaceChar`: white space and line terminators.
fn is_str_white_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// `parseInt(text, 10)` (ECMAScript section 19.2.5): the leading
/// decimal digits after white space and a sign, else `NaN`.
pub(crate) fn parse_int(text: &str) -> f64 {
    let text = text.trim_start_matches(is_str_white_space);
    let (negative, text) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return f64::NAN;
    }
    let n: f64 = text[..digits].parse().unwrap_or(f64::NAN);
    if negative { -n } else { n }
}

/// `parseFloat(text)` (ECMAScript section 19.2.4): the longest prefix
/// after white space that is a decimal literal or `Infinity`, signed,
/// else `NaN`.
pub(crate) fn parse_float(text: &str) -> f64 {
    let text = text.trim_start_matches(is_str_white_space);
    let bytes = text.as_bytes();
    let mut i = 0;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        i = 1;
    }
    if text[i..].starts_with("Infinity") {
        let infinite = f64::INFINITY;
        return if bytes[0] == b'-' {
            -infinite
        } else {
            infinite
        };
    }
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let whole = digits(i);
    let mut end = i + whole;
    if bytes.get(end) == Some(&b'.') {
        let fraction = digits(end + 1);
        if whole > 0 || fraction > 0 {
            end += 1 + fraction;
        }
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let mut at = end + 1;
        if matches!(bytes.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        let exponent = digits(at);
        if exponent > 0 {
            end = at + exponent;
        }
    }
    text[..end].parse().unwrap_or(f64::NAN)
}
