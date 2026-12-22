//! Stack trace frame parsing for script errors.

use crate::{MAX_STACK_FRAMES, MODULE_MARK, StackFrame};

const PRELUDE_NAME: &str = "bootstrap-prelude";

fn is_bindings(url: &str) -> bool {
    url == PRELUDE_NAME || crate::bindings::is_bindings(url)
}

fn page_url(url: &str) -> &str {
    url.split(MODULE_MARK).next().unwrap_or(url)
}

fn frame_of(line: &str) -> Option<(&str, &str)> {
    let frame = line.trim().strip_prefix("at ")?;
    let (function, place) = match frame.strip_suffix(')') {
        Some(called) => {
            let at = called.find(" (")?;
            (&called[..at], &called[at + 2..])
        }
        None => ("", frame),
    };
    let place = match place.strip_prefix("eval at ") {
        Some(origin) => &origin[origin.rfind(", ")? + 2..],
        None => place,
    };
    Some((function, place))
}

pub(crate) fn parse_stack(stack: &str) -> Vec<StackFrame> {
    let mut frames = Vec::new();
    for line in stack.lines() {
        if frames.len() == MAX_STACK_FRAMES {
            break;
        }
        let Some((function, place)) = frame_of(line) else {
            continue;
        };
        let mut parts = place.rsplitn(3, ':');
        let (Some(column), Some(line), Some(url)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let (Ok(line), Ok(column)) = (line.parse(), column.parse()) else {
            continue;
        };
        if is_bindings(url) || url.starts_with(MODULE_MARK) {
            continue;
        }
        frames.push(StackFrame {
            function: function.to_owned(),
            url: page_url(url).to_owned(),
            line,
            column,
        });
    }
    frames
}
