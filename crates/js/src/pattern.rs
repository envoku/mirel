//! The `pattern` attribute's regular expressions (M26.9b,
//! `docs/design/events.md`, "Constraint validation", HTML section
//! 4.10.5.3.6): an ECMAScript regular expression with the `v` flag,
//! matched by MirelJS whether the page's scripts run or not, in a small
//! agent of its own on each thread, with no DOM and bounded heap/stack.

use std::cell::RefCell;
use std::collections::HashMap;

use mireljs::agent::{Agent, AgentOptions, Outcome};

/// The heap the patterns' agent may use.
const PATTERN_HEAP: usize = 8 << 20;
/// Its stack.
const PATTERN_STACK: usize = 256 << 10;
/// The answers kept, by pattern and value, before they are forgotten.
const MAX_ANSWERS: usize = 1024;

/// Quotes `text` as a JavaScript string literal.
fn js_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if c.is_control() => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The agent and the answers so far.
struct Patterns {
    agent: Agent,
    answers: HashMap<(String, String), Option<bool>>,
}

impl Patterns {
    fn new() -> Patterns {
        let mut agent = Agent::new(AgentOptions {
            heap_limit: PATTERN_HEAP,
            ..AgentOptions::default()
        });
        agent.set_stack_limit(Some(PATTERN_STACK));
        Patterns {
            agent,
            answers: HashMap::new(),
        }
    }

    fn check(&mut self, pattern: &str, value: &str) -> Option<bool> {
        let key = (pattern.to_owned(), value.to_owned());
        if let Some(&answer) = self.answers.get(&key) {
            return answer;
        }
        let source = format!(
            "(function (p, v) {{ try {{ return new RegExp('^(?:' + p + ')$', 'v').test(v); }} catch (e) {{ return null; }} }})({}, {})",
            js_quote(pattern),
            js_quote(value)
        );
        let answer = self.agent.scope(|scope| match scope.run_script(&source) {
            Ok(Outcome::Value(value)) => scope.as_bool(value),
            _ => None,
        });
        if self.answers.len() >= MAX_ANSWERS {
            self.answers.clear();
        }
        self.answers.insert(key, answer);
        answer
    }
}

thread_local! {
    static PATTERNS: RefCell<Option<Patterns>> = const { RefCell::new(None) };
}

/// Whether `value` matches `pattern` as HTML's `pattern` attribute
/// does: the whole value against the pattern compiled as
/// `^(?:pattern)$` with the `v` flag. `None` where there is no
/// constraint: the pattern does not compile, or the match ran past its
/// budget.
pub fn pattern_matches(pattern: &str, value: &str) -> Option<bool> {
    PATTERNS.with(|cell| {
        let mut patterns = cell.borrow_mut();
        if patterns.is_none() {
            *patterns = Some(Patterns::new());
        }
        patterns.as_mut()?.check(pattern, value)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_matches_the_whole_value_with_the_v_flag() {
        assert_eq!(pattern_matches("[0-9]{3}", "123"), Some(true));
        assert_eq!(pattern_matches("[0-9]{3}", "1234"), Some(false), "anchored");
        assert_eq!(pattern_matches("a|b", "ab"), Some(false), "grouped whole");
        assert_eq!(pattern_matches("a|b", "b"), Some(true));
        // The v flag's set notation.
        assert_eq!(pattern_matches("[\\p{L}--[a-z]]+", "AB"), Some(true));
        assert_eq!(pattern_matches("[\\p{L}--[a-z]]+", "Ab"), Some(false));
        // One that does not compile is no constraint.
        assert_eq!(pattern_matches("(", "x"), None);
        // Asked again, the same answer.
        assert_eq!(pattern_matches("[0-9]{3}", "123"), Some(true));
    }
}
