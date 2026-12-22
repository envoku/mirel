//! The DOM's natives (M25; engine-neutral since J5.4b): the table of
//! the functions the bindings' classes call, each turning its arguments
//! into a [`Call`] of the host, and what reads those arguments. Every
//! engine's backend reads its own values through [`ArgSource`] and makes
//! the host's [`crate::Answer`] a value of its own; the table is the same
//! for all of them, so a native is written once.

use crate::{Call, CustomCall, Handle, MAX_HANDLE, WORK_PER_STEP};

/// What the natives charge the work they report to (engine-neutral
/// since J5.6b, as WebAssembly's natives charge it): the run's steps,
/// the work not yet a whole step, and the budget's end.
#[allow(dead_code)]
#[derive(Clone)]
pub(crate) struct Budget {
    pub(crate) steps: std::rc::Rc<std::cell::Cell<u32>>,
    pub(crate) work: std::rc::Rc<std::cell::Cell<u64>>,
    pub(crate) exhausted: std::rc::Rc<std::cell::Cell<bool>>,
    pub(crate) limit: u32,
}

#[allow(dead_code)]
impl Budget {
    /// Adds `units` of work, a step for each [`WORK_PER_STEP`]; past the
    /// budget the run is spent, which the interrupt handler ends at its
    /// next check, and no further native does anything meanwhile.
    pub(crate) fn charge(&self, units: u64) {
        let work = self.work.get().saturating_add(units);
        let steps = u32::try_from(work / WORK_PER_STEP).unwrap_or(u32::MAX);
        self.work.set(work % WORK_PER_STEP);
        let total = self.steps.get().saturating_add(steps);
        self.steps.set(total);
        if total > self.limit {
            self.exhausted.set(true);
        }
    }
}

/// The most bytes copies a realm holds at once (G255 step 7a): a call
/// takes at most five.
pub(crate) const MOST_HELD: usize = 16;

/// A realm's bytes its bindings copied for its natives (G255 step 7a;
/// engine-neutral since J5.4m): each copy under its token until a native
/// takes it ([`ArgSource::take_bytes`]), once.
#[derive(Default)]
pub(crate) struct BytesHeld {
    next: u32,
    held: Vec<(u32, Vec<u8>)>,
}

impl BytesHeld {
    /// Holds `bytes`, under a token no other held bytes have; `None` when
    /// the realm holds [`MOST_HELD`] already.
    pub(crate) fn put(&mut self, bytes: Vec<u8>) -> Option<u32> {
        if self.held.len() >= MOST_HELD {
            return None;
        }
        self.next = self.next.wrapping_add(1);
        while self.held.iter().any(|(token, _)| *token == self.next) {
            self.next = self.next.wrapping_add(1);
        }
        self.held.push((self.next, bytes));
        Some(self.next)
    }

    /// The bytes under `token`, which it no longer holds.
    pub(crate) fn take(&mut self, token: u32) -> Option<Vec<u8>> {
        let at = self.held.iter().position(|(held, _)| *held == token)?;
        Some(self.held.swap_remove(at).1)
    }

    /// Lets go of everything held: at a microtask checkpoint, and as the
    /// realm goes.
    pub(crate) fn clear(&mut self) {
        self.held.clear();
    }

    /// How many are held, for the tests.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.held.len()
    }
}

/// A token as a script passes it: a whole number of a `u32`.
pub(crate) fn token_of(number: f64) -> Option<u32> {
    (number.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&number))
        .then_some(number as u32)
}

/// A whole number of bytes, as `bytesStash` is given them.
pub(crate) fn count_of(number: f64) -> Option<usize> {
    (number.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&number))
        .then(|| usize::try_from(number as u64).ok())
        .flatten()
}

/// A native computed in the crate alone, never reaching the host: its
/// answer to the arguments.
pub(crate) type PureNative = fn(&Args<'_>) -> Result<crate::Answer, ArgError>;

/// The natives of UTF-8 (the Encoding Standard, section 4), which the
/// bindings' text, bodies and forms go through, computed here rather
/// than in script (the web engine's measures, 2026-12-07: a body's
/// `text()` and `TextEncoder.encode` took 0.2 s a megabyte, and grew
/// faster than the text): `utf8Encode(text)`, a well-formed string's
/// bytes; `utf8Decode(bytes, bom)`, bytes as text, each ill-formed
/// subsequence one U+FFFD (the decoder's replacement mode, as Rust's
/// lossy decoding replaces maximal subparts), a leading byte order mark
/// dropped when `bom` says so.
pub(crate) const TEXT_NATIVES: &[(&str, PureNative)] = &[
    ("utf8Encode", |a| {
        Ok(crate::Answer::Bytes(a.string(0)?.into_bytes()))
    }),
    ("utf8Decode", |a| {
        let bytes = a.bytes(0)?.unwrap_or_default();
        let text = match bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
            Some(rest) if a.bool(1) => String::from_utf8_lossy(rest),
            _ => String::from_utf8_lossy(&bytes),
        };
        Ok(crate::Answer::String(text.into_owned()))
    }),
];

/// Why a native refused its arguments: what it throws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArgError {
    /// A `TypeError` with this message.
    Type(&'static str),
    /// An internal error with this message: the bindings broke a rule
    /// of their own, never a page's doing.
    Internal(&'static str),
    /// The engine's own reading of a value threw, which the engine keeps
    /// to throw as it is.
    #[allow(dead_code)]
    Raised,
}

/// A native's arguments as an engine gives them to be read; one past the
/// last is `undefined`.
pub(crate) trait ArgSource {
    /// How many there are.
    fn count(&self) -> usize;
    fn is_undefined(&self, i: usize) -> bool;
    fn is_null(&self, i: usize) -> bool;
    fn is_array(&self, i: usize) -> bool;
    fn is_string(&self, i: usize) -> bool;
    /// A number's value; `None` for any other value.
    fn as_number(&self, i: usize) -> Option<f64>;
    /// A boolean's value; `None` for any other value.
    fn as_bool(&self, i: usize) -> Option<bool>;
    /// A string's text; `None` for any other value.
    fn as_string(&self, i: usize) -> Result<Option<String>, ArgError>;
    /// An array's elements as numbers (0 for any that is not one);
    /// `None` for any other value.
    fn array_numbers(&self, i: usize) -> Result<Option<Vec<f64>>, ArgError>;
    /// An array's elements as strings; `None` for any other value.
    fn array_strings(&self, i: usize) -> Result<Option<Vec<String>>, ArgError>;
    /// The bytes the bindings copied under the token `number` (G255 step
    /// 7a), taken once; `None` for a token the realm does not hold.
    fn take_bytes(&self, number: f64) -> Option<Vec<u8>>;
}

/// A native's arguments, read as the call it makes needs them.
pub(crate) struct Args<'a> {
    source: &'a dyn ArgSource,
}

impl<'a> Args<'a> {
    pub(crate) fn new(source: &'a dyn ArgSource) -> Self {
        Args { source }
    }

    pub(crate) fn is_undefined(&self, i: usize) -> bool {
        self.source.is_undefined(i)
    }

    pub(crate) fn is_null(&self, i: usize) -> bool {
        self.source.is_null(i)
    }

    pub(crate) fn is_array(&self, i: usize) -> bool {
        self.source.is_array(i)
    }

    pub(crate) fn is_string(&self, i: usize) -> bool {
        self.source.is_string(i)
    }

    /// A node's handle: a whole number no greater than [`MAX_HANDLE`].
    pub(crate) fn handle(&self, i: usize) -> Result<Handle, ArgError> {
        handle_of(self.source.as_number(i).unwrap_or(f64::NAN))
    }

    /// A handle, or `None` for `null` or `undefined`.
    pub(crate) fn maybe_handle(&self, i: usize) -> Result<Option<Handle>, ArgError> {
        if self.is_null(i) || self.is_undefined(i) {
            return Ok(None);
        }
        self.handle(i).map(Some)
    }

    pub(crate) fn bool(&self, i: usize) -> bool {
        self.source.as_bool(i).unwrap_or(false)
    }

    /// A whole number the bootstrap has already converted as Web IDL
    /// says (a `long`, or a timer's id); anything else is 0.
    pub(crate) fn integer(&self, i: usize) -> f64 {
        let number = self.source.as_number(i).unwrap_or(0.0);
        if number.is_finite() {
            number.trunc()
        } else {
            0.0
        }
    }

    /// A number the bootstrap has already converted; anything else is 0.
    pub(crate) fn number(&self, i: usize) -> f64 {
        self.source.as_number(i).unwrap_or(0.0)
    }

    /// A number's value, or `None` for any other value.
    pub(crate) fn maybe_number(&self, i: usize) -> Option<f64> {
        self.source.as_number(i)
    }

    /// A list of numbers, as an array of them; anything else in it 0.
    pub(crate) fn numbers(&self, i: usize) -> Result<Vec<f64>, ArgError> {
        self.source
            .array_numbers(i)?
            .ok_or(ArgError::Type("not an array"))
    }

    /// A list of nodes' handles, as an array of them.
    pub(crate) fn handles(&self, i: usize) -> Result<Vec<Handle>, ArgError> {
        self.numbers(i)?.into_iter().map(handle_of).collect()
    }

    /// A list of strings, as an array of them.
    pub(crate) fn strings(&self, i: usize) -> Result<Vec<String>, ArgError> {
        self.source
            .array_strings(i)?
            .ok_or(ArgError::Type("not an array"))
    }

    /// Bytes, as the bindings pass them: a token of the bytes the
    /// binding copied (`bytesStash`, G255 step 7a), taken once, or a
    /// string of code units 0 to 255; `None` for `null`. A token the
    /// realm does not hold is an internal error, never a read.
    pub(crate) fn bytes(&self, i: usize) -> Result<Option<Vec<u8>>, ArgError> {
        if self.is_null(i) {
            return Ok(None);
        }
        if let Some(number) = self.source.as_number(i) {
            return self
                .source
                .take_bytes(number)
                .map(Some)
                .ok_or(ArgError::Internal("no such bytes"));
        }
        let text = self.string(i)?;
        text.chars()
            .map(|c| u8::try_from(c).map_err(|_| ArgError::Type("not bytes")))
            .collect::<Result<Vec<u8>, ArgError>>()
            .map(Some)
    }

    /// A canvas's call: the operation's name first, then its pixels as
    /// base64 when `bytes` holds them, then its arguments, each a number
    /// or a string (a boolean as 0 or 1).
    pub(crate) fn canvas(&self, bytes: Option<Vec<u8>>) -> Result<Call, ArgError> {
        let op = self.string(0)?;
        let mut numbers = Vec::new();
        let mut strings = Vec::new();
        let first = if bytes.is_some() { 2 } else { 1 };
        for i in first..self.source.count() {
            if let Some(number) = self.source.as_number(i) {
                numbers.push(number);
            } else if let Some(flag) = self.source.as_bool(i) {
                numbers.push(f64::from(u8::from(flag)));
            } else if let Some(text) = self.source.as_string(i)? {
                strings.push(text);
            } else {
                return Err(ArgError::Type("not a canvas argument"));
            }
        }
        Ok(Call::Canvas(Box::new(crate::dom::CanvasCall {
            op,
            numbers,
            strings,
            bytes,
        })))
    }

    /// A string, or `None` for `null` or `undefined`.
    pub(crate) fn maybe_string(&self, i: usize) -> Result<Option<String>, ArgError> {
        if self.is_null(i) || self.is_undefined(i) {
            return Ok(None);
        }
        self.string(i).map(Some)
    }

    /// A string, which the bootstrap has made well formed.
    pub(crate) fn string(&self, i: usize) -> Result<String, ArgError> {
        self.source
            .as_string(i)?
            .ok_or(ArgError::Type("not a string"))
    }
}

/// A node's handle from a number: a whole one no greater than
/// [`MAX_HANDLE`].
fn handle_of(number: f64) -> Result<Handle, ArgError> {
    if number.fract() != 0.0 || !(0.0..=MAX_HANDLE as f64).contains(&number) {
        return Err(ArgError::Type("not a node"));
    }
    Ok(Handle(number as u64))
}

/// A native that makes `call` of the host from its arguments.
pub(crate) type Decode = fn(&Args<'_>) -> Result<Call, ArgError>;

/// A WebSocket's call (G74) as the host is asked it.
fn socket(call: crate::dom::SocketCall) -> Call {
    Call::Socket(Box::new(call))
}

/// An EventSource's call (G74) as the host is asked it.
fn source(call: crate::dom::SourceCall) -> Call {
    Call::Source(Box::new(call))
}

/// A custom element call (D70) as the host is asked it.
fn custom(call: CustomCall) -> Call {
    Call::Custom(Box::new(call))
}

/// The natives whose calls may make scripts ready to run at once: those
/// that insert nodes (a script made by a script runs when it is
/// connected, or given children) or set attributes (or a `src`), and
/// `document.write`.
pub(crate) const RUN_SCRIPTS: &[&str] = &[
    "insert",
    "replace",
    "replaceAll",
    "setTextContent",
    "setAttribute",
    "setAttributeNS",
    "setInnerHTML",
    "setOuterHTML",
    "insertAdjacentHTML",
    "write",
];

/// The natives, by the name the bootstrap calls them by.
pub(crate) const NATIVES: &[(&str, Decode)] = &[
    ("document", |_| Ok(Call::Document)),
    ("wrap", |a| Ok(Call::Wrap(a.handle(0)?))),
    ("takePins", |_| Ok(Call::TakePins)),
    ("kind", |a| Ok(Call::Kind(a.handle(0)?))),
    ("tag", |a| Ok(Call::Tag(a.handle(0)?))),
    ("parent", |a| Ok(Call::Parent(a.handle(0)?))),
    ("firstChild", |a| Ok(Call::FirstChild(a.handle(0)?))),
    ("lastChild", |a| Ok(Call::LastChild(a.handle(0)?))),
    ("previousSibling", |a| {
        Ok(Call::PreviousSibling(a.handle(0)?))
    }),
    ("nextSibling", |a| Ok(Call::NextSibling(a.handle(0)?))),
    ("children", |a| Ok(Call::Children(a.handle(0)?))),
    ("elementChildren", |a| {
        Ok(Call::ElementChildren(a.handle(0)?))
    }),
    ("version", |_| Ok(Call::Version)),
    ("connected", |a| Ok(Call::Connected(a.handle(0)?))),
    ("contains", |a| {
        Ok(Call::Contains {
            node: a.handle(0)?,
            other: a.handle(1)?,
        })
    }),
    ("data", |a| Ok(Call::Data(a.handle(0)?))),
    ("setData", |a| Ok(Call::SetData(a.handle(0)?, a.string(1)?))),
    ("textContent", |a| Ok(Call::TextContent(a.handle(0)?))),
    ("setTextContent", |a| {
        Ok(Call::SetTextContent(a.handle(0)?, a.string(1)?))
    }),
    ("attribute", |a| {
        Ok(Call::Attribute(a.handle(0)?, a.string(1)?))
    }),
    ("setAttribute", |a| {
        Ok(Call::SetAttribute(a.handle(0)?, a.string(1)?, a.string(2)?))
    }),
    ("removeAttribute", |a| {
        Ok(Call::RemoveAttribute(a.handle(0)?, a.string(1)?))
    }),
    ("attributeNames", |a| Ok(Call::AttributeNames(a.handle(0)?))),
    ("createElement", |a| {
        Ok(Call::CreateElement(a.string(0)?, a.maybe_handle(1)?))
    }),
    ("createElementNS", |a| {
        let ns = a.string(0)?;
        Ok(Call::CreateElementNs(
            (!ns.is_empty()).then_some(ns),
            a.string(1)?,
            a.maybe_handle(2)?,
        ))
    }),
    ("byTagNS", |a| {
        let ns = a.string(1)?;
        Ok(Call::ElementsByTagNameNs(
            a.handle(0)?,
            (!ns.is_empty()).then_some(ns),
            a.string(2)?,
        ))
    }),
    ("createText", |a| {
        Ok(Call::CreateText(a.string(0)?, a.maybe_handle(1)?))
    }),
    ("createComment", |a| {
        Ok(Call::CreateComment(a.string(0)?, a.maybe_handle(1)?))
    }),
    ("createCDATASection", |a| {
        Ok(Call::CreateCdata(a.string(0)?, a.maybe_handle(1)?))
    }),
    ("createProcessingInstruction", |a| {
        Ok(Call::CreateProcessingInstruction(
            a.string(0)?,
            a.string(1)?,
            a.maybe_handle(2)?,
        ))
    }),
    ("createFragment", |a| {
        Ok(Call::CreateFragment(a.maybe_handle(0)?))
    }),
    ("createDoctype", |a| {
        Ok(Call::CreateDoctype(
            a.string(0)?,
            a.string(1)?,
            a.string(2)?,
            a.maybe_handle(3)?,
        ))
    }),
    ("doctypeIds", |a| Ok(Call::DoctypeIds(a.handle(0)?))),
    ("templateContent", |a| {
        Ok(Call::TemplateContent(a.handle(0)?))
    }),
    ("attachShadow", |a| {
        Ok(Call::AttachShadow {
            host: a.handle(0)?,
            mode: a.string(1)?,
            delegates_focus: a.bool(2),
            slot_assignment: a.string(3)?,
            clonable: a.bool(4),
            serializable: a.bool(5),
            reference_target: a.maybe_string(6)?,
        })
    }),
    ("setReferenceTarget", |a| {
        Ok(Call::SetReferenceTarget(a.handle(0)?, a.maybe_string(1)?))
    }),
    ("shadowRoot", |a| Ok(Call::ShadowRoot(a.handle(0)?))),
    ("shadowInfo", |a| Ok(Call::ShadowInfo(a.handle(0)?))),
    ("shadowHost", |a| Ok(Call::ShadowHost(a.handle(0)?))),
    ("rootNode", |a| Ok(Call::RootNode(a.handle(0)?, a.bool(1)))),
    ("assignedSlot", |a| Ok(Call::AssignedSlot(a.handle(0)?))),
    ("assignedNodes", |a| {
        Ok(Call::AssignedNodes(a.handle(0)?, a.bool(1)))
    }),
    ("assignSlot", |a| {
        Ok(Call::AssignSlot(a.handle(0)?, a.handles(1)?))
    }),
    ("takeSlotChanges", |_| Ok(Call::TakeSlotChanges)),
    ("takeDetailsToggles", |_| Ok(Call::TakeDetailsToggles)),
    ("eventPath", |a| {
        Ok(Call::EventPath {
            target: a.handle(0)?,
            related: a.maybe_handle(1)?,
            composed: a.bool(2),
        })
    }),
    ("retarget", |a| {
        Ok(Call::Retarget(a.handle(0)?, a.handle(1)?))
    }),
    ("focusDelegate", |a| Ok(Call::FocusDelegate(a.handle(0)?))),
    ("getHTML", |a| {
        Ok(Call::GetHtml {
            node: a.handle(0)?,
            serializable: a.bool(1),
            roots: a.handles(2)?,
        })
    }),
    ("doctype", |a| Ok(Call::Doctype(a.maybe_handle(0)?))),
    ("ownerDocument", |a| Ok(Call::OwnerDocument(a.handle(0)?))),
    ("createDocument", |a| {
        Ok(Call::CreateDocument {
            kind: a.string(0)?,
            content_type: a.string(1)?,
        })
    }),
    ("parseDocument", |a| {
        Ok(Call::ParseDocument {
            markup: a.string(0)?,
            mime: a.string(1)?,
            declarative: a.bool(2),
        })
    }),
    ("parseResponse", |a| {
        Ok(Call::ParseResponse {
            body: a.bytes(0)?.unwrap_or_default(),
            html: a.bool(1),
            content_type: a.string(2)?,
            charset: a.maybe_string(3)?,
            url: a.string(4)?,
        })
    }),
    ("serializeXml", |a| Ok(Call::SerializeXml(a.handle(0)?))),
    ("serializeDocument", |a| {
        Ok(Call::SerializeDocument(a.handle(0)?))
    }),
    ("adopt", |a| {
        Ok(Call::Adopt {
            node: a.handle(0)?,
            document: a.handle(1)?,
        })
    }),
    ("inHtmlDocument", |a| Ok(Call::InHtmlDocument(a.handle(0)?))),
    ("attributeNS", |a| {
        Ok(Call::AttributeNs(
            a.handle(0)?,
            a.maybe_string(1)?,
            a.string(2)?,
        ))
    }),
    ("setAttributeNS", |a| {
        Ok(Call::SetAttributeNs(
            a.handle(0)?,
            a.maybe_string(1)?,
            a.string(2)?,
            a.string(3)?,
        ))
    }),
    ("removeAttributeNS", |a| {
        Ok(Call::RemoveAttributeNs(
            a.handle(0)?,
            a.maybe_string(1)?,
            a.string(2)?,
        ))
    }),
    ("attributeNamespaces", |a| {
        Ok(Call::AttributeNamespaces(a.handle(0)?))
    }),
    ("documentTitle", |a| {
        Ok(Call::DocumentTitle(a.maybe_handle(0)?))
    }),
    ("setDocumentTitle", |a| {
        Ok(Call::SetDocumentTitle(a.handle(0)?, a.string(1)?))
    }),
    ("moveBefore", |a| {
        Ok(Call::MoveBefore {
            parent: a.handle(0)?,
            node: a.handle(1)?,
            before: a.maybe_handle(2)?,
        })
    }),
    ("documentOpen", |_| Ok(Call::DocumentOpen)),
    ("geometry", |a| {
        Ok(Call::Geometry {
            node: a.handle(0)?,
            scrolled: a.bool(1),
        })
    }),
    ("offsetParent", |a| Ok(Call::OffsetParent(a.handle(0)?))),
    ("scrollOffset", |a| {
        Ok(Call::ScrollOffset(a.maybe_handle(0)?))
    }),
    ("scrollTo", |a| {
        Ok(Call::ScrollTo(
            a.maybe_handle(0)?,
            a.number(1),
            a.number(2),
            a.bool(3),
            a.bool(4),
        ))
    }),
    ("scrollIntoView", |a| {
        Ok(Call::ScrollIntoView(
            a.handle(0)?,
            a.string(1)?,
            a.string(2)?,
            a.string(3)?,
        ))
    }),
    ("elementsFromPoint", |a| {
        Ok(Call::ElementsFromPoint {
            x: a.number(0),
            y: a.number(1),
            all: a.bool(2),
        })
    }),
    ("caretFromPoint", |a| {
        Ok(Call::CaretFromPoint {
            x: a.number(0),
            y: a.number(1),
        })
    }),
    ("controlCaret", |a| {
        Ok(Call::ControlCaret(a.handle(0)?, a.integer(1) as u32))
    }),
    ("controlRects", |a| {
        Ok(Call::ControlRects(
            a.handle(0)?,
            a.integer(1) as u32,
            a.integer(2) as u32,
        ))
    }),
    ("checkVisibility", |a| {
        Ok(Call::CheckVisibility(a.handle(0)?, a.integer(1) as u32))
    }),
    ("setHighlights", |a| {
        Ok(Call::SetHighlights {
            names: a.strings(0)?,
            numbers: a.numbers(1)?,
        })
    }),
    ("selectionChanged", |a| {
        Ok(Call::SelectionChanged(a.number(0)))
    }),
    ("innerText", |a| Ok(Call::InnerText(a.handle(0)?))),
    ("selectedText", |a| {
        Ok(Call::SelectedText(
            a.handle(0)?,
            a.integer(1) as u32,
            a.handle(2)?,
            a.integer(3) as u32,
        ))
    }),
    ("rangeRects", |a| {
        Ok(Call::RangeRects(
            a.handle(0)?,
            a.integer(1) as u32,
            a.handle(2)?,
            a.integer(3) as u32,
        ))
    }),
    ("cssom", |a| {
        Ok(Call::Cssom {
            op: a.string(0)?,
            owner: a.maybe_handle(1)?,
            path: a.numbers(2)?,
            text: a.string(3)?,
            index: a.number(4),
        })
    }),
    ("documentClose", |_| Ok(Call::DocumentClose)),
    ("comparePosition", |a| {
        Ok(Call::ComparePosition(a.handle(0)?, a.handle(1)?))
    }),
    ("isEqualNode", |a| {
        Ok(Call::IsEqualNode(a.handle(0)?, a.handle(1)?))
    }),
    ("normalize", |a| Ok(Call::Normalize(a.handle(0)?))),
    ("replaceData", |a| {
        Ok(Call::ReplaceData(
            a.handle(0)?,
            a.integer(1) as u32,
            a.integer(2) as u32,
            a.string(3)?,
        ))
    }),
    ("splitText", |a| {
        Ok(Call::SplitText(a.handle(0)?, a.integer(1) as u32))
    }),
    ("nodeLength", |a| Ok(Call::NodeLength(a.handle(0)?))),
    ("indexOf", |a| Ok(Call::IndexOf(a.handle(0)?))),
    ("createRange", |a| Ok(Call::CreateRange(a.handle(0)?))),
    ("dropRange", |a| Ok(Call::DropRange(a.integer(0) as u32))),
    ("rangeOf", |a| Ok(Call::RangeOf(a.integer(0) as u32))),
    ("setRange", |a| {
        Ok(Call::SetRange(
            a.integer(0) as u32,
            a.handle(1)?,
            a.integer(2) as u32,
            a.handle(3)?,
            a.integer(4) as u32,
        ))
    }),
    ("compareBoundaries", |a| {
        Ok(Call::CompareBoundaries(
            a.handle(0)?,
            a.integer(1) as u32,
            a.handle(2)?,
            a.integer(3) as u32,
        ))
    }),
    ("createIterator", |a| Ok(Call::CreateIterator(a.handle(0)?))),
    ("dropIterator", |a| {
        Ok(Call::DropIterator(a.integer(0) as u32))
    }),
    ("iteratorOf", |a| Ok(Call::IteratorOf(a.integer(0) as u32))),
    ("setIterator", |a| {
        Ok(Call::SetIterator(
            a.integer(0) as u32,
            a.handle(1)?,
            a.bool(2),
        ))
    }),
    ("insert", |a| {
        Ok(Call::Insert {
            parent: a.handle(0)?,
            node: a.handle(1)?,
            before: a.maybe_handle(2)?,
        })
    }),
    ("remove", |a| {
        Ok(Call::Remove {
            parent: a.handle(0)?,
            node: a.handle(1)?,
        })
    }),
    ("replace", |a| {
        Ok(Call::Replace {
            parent: a.handle(0)?,
            node: a.handle(1)?,
            child: a.handle(2)?,
        })
    }),
    ("replaceAll", |a| {
        Ok(Call::ReplaceAll {
            parent: a.handle(0)?,
            node: a.maybe_handle(1)?,
        })
    }),
    ("clone", |a| {
        Ok(Call::Clone {
            node: a.handle(0)?,
            deep: a.bool(1),
            into: match a.is_null(2) || a.is_undefined(2) {
                true => None,
                false => Some(a.handle(2)?),
            },
            fallback: match a.is_null(3) || a.is_undefined(3) {
                true => None,
                false => Some(a.integer(3) as u32),
            },
        })
    }),
    ("elementReference", |a| {
        Ok(Call::ElementReference {
            op: a.string(0)?,
            element: a.handle(1)?,
            attribute: a.string(2)?,
            elements: if a.is_undefined(3) {
                Vec::new()
            } else {
                a.handles(3)?
            },
        })
    }),
    ("topLayer", |a| {
        Ok(Call::TopLayer {
            op: a.string(0)?,
            nodes: [
                a.maybe_handle(1)?,
                a.maybe_handle(2)?,
                a.maybe_handle(3)?,
                a.maybe_handle(4)?,
            ],
            word: a.maybe_string(5)?.unwrap_or_default(),
        })
    }),
    ("elementById", |a| {
        Ok(Call::ElementById(a.handle(0)?, a.string(1)?))
    }),
    ("query", |a| {
        Ok(Call::Query {
            root: a.handle(0)?,
            selectors: a.string(1)?,
            all: a.bool(2),
        })
    }),
    ("matches", |a| Ok(Call::Matches(a.handle(0)?, a.string(1)?))),
    ("closest", |a| Ok(Call::Closest(a.handle(0)?, a.string(1)?))),
    ("byTag", |a| {
        Ok(Call::ElementsByTagName(a.handle(0)?, a.string(1)?))
    }),
    ("byClass", |a| {
        Ok(Call::ElementsByClassName(a.handle(0)?, a.string(1)?))
    }),
    ("innerHTML", |a| Ok(Call::InnerHtml(a.handle(0)?))),
    ("outerHTML", |a| Ok(Call::OuterHtml(a.handle(0)?))),
    ("setInnerHTML", |a| {
        Ok(Call::SetInnerHtml(a.handle(0)?, a.string(1)?))
    }),
    ("setOuterHTML", |a| {
        Ok(Call::SetOuterHtml(a.handle(0)?, a.string(1)?))
    }),
    ("contextualFragment", |a| {
        Ok(Call::ContextualFragment(a.handle(0)?, a.string(1)?))
    }),
    ("parseHtmlFragment", |a| {
        Ok(Call::ParseHtmlFragment(a.handle(0)?, a.string(1)?))
    }),
    ("insertAdjacentHTML", |a| {
        Ok(Call::InsertAdjacentHtml {
            node: a.handle(0)?,
            position: a.string(1)?,
            markup: a.string(2)?,
        })
    }),
    ("write", |a| Ok(Call::Write(a.string(0)?))),
    ("currentScript", |_| Ok(Call::CurrentScript)),
    ("readyState", |_| Ok(Call::ReadyState)),
    ("childText", |a| Ok(Call::ChildText(a.handle(0)?))),
    ("forceAsync", |a| Ok(Call::ForceAsync(a.handle(0)?))),
    ("setForceAsync", |a| {
        Ok(Call::SetForceAsync(a.handle(0)?, a.bool(1)))
    }),
    ("parseDeclarations", |a| {
        Ok(Call::ParseDeclarations(a.string(0)?))
    }),
    ("parsePageDescriptors", |a| {
        Ok(Call::ParsePageDescriptors(a.string(0)?))
    }),
    ("cssCanonical", |a| Ok(Call::CssCanonical(a.string(0)?))),
    ("cssValid", |a| {
        Ok(Call::CssValid(a.string(0)?, a.string(1)?))
    }),
    ("cssShorthand", |a| {
        Ok(Call::CssShorthand(a.string(0)?, a.strings(1)?))
    }),
    ("cssLonghands", |a| Ok(Call::CssLonghands(a.string(0)?))),
    ("cssBlockText", |a| Ok(Call::CssBlockText(a.strings(0)?))),
    ("resolveUrl", |a| Ok(Call::ResolveUrl(a.string(0)?))),
    ("resolveUrlUtf8", |a| Ok(Call::ResolveUrlUtf8(a.string(0)?))),
    ("resolveUrlFromDocument", |a| {
        Ok(Call::ResolveUrlFromDocument(a.string(0)?))
    }),
    ("documentUrl", |_| Ok(Call::DocumentUrl)),
    ("location", |_| Ok(Call::Location)),
    ("origin", |_| Ok(Call::Origin)),
    ("secureContext", |_| Ok(Call::SecureContext)),
    ("fetch", |a| {
        Ok(Call::Fetch(Box::new(crate::dom::FetchCall {
            id: a.integer(0) as u32,
            method: a.string(1)?,
            url: a.string(2)?,
            headers: a.strings(3)?,
            body: a.bytes(4)?,
            mode: a.string(5)?,
            credentials: a.string(6)?,
            redirect: a.string(7)?,
            preflight: a.bool(8),
            cache: a.string(9)?,
            referrer: a.string(10)?,
            referrer_policy: a.string(11)?,
            target_address_space: a.string(12)?,
            // Absent from an XHR's call and a script's fetch(): none.
            // (A string's error, dropped, would leave its exception for
            // whatever ran next to throw.)
            integrity: a.maybe_string(13)?.unwrap_or_default(),
            destination: a.maybe_string(14)?.unwrap_or_default(),
        })))
    }),
    ("fetchNow", |a| {
        Ok(Call::FetchNow(Box::new(crate::dom::FetchCall {
            id: 0,
            method: a.string(0)?,
            url: a.string(1)?,
            headers: a.strings(2)?,
            body: a.bytes(3)?,
            mode: a.string(4)?,
            credentials: a.string(5)?,
            redirect: a.string(6)?,
            preflight: a.bool(7),
            cache: "default".to_owned(),
            referrer: "about:client".to_owned(),
            referrer_policy: String::new(),
            target_address_space: String::new(),
            integrity: String::new(),
            destination: String::new(),
        })))
    }),
    ("decode", |a| {
        Ok(Call::Decode(a.bytes(0)?.unwrap_or_default(), a.string(1)?))
    }),
    ("abortFetch", |a| Ok(Call::AbortFetch(a.integer(0) as u32))),
    ("textDecoderName", |a| {
        Ok(Call::TextDecoderName(a.string(0)?))
    }),
    ("textDecode", |a| {
        Ok(Call::TextDecode {
            id: a.integer(0) as u32,
            encoding: a.string(1)?,
            bytes: a.bytes(2)?.unwrap_or_default(),
            fatal: a.bool(3),
            stream: a.bool(4),
        })
    }),
    ("mimeCharset", |a| Ok(Call::MimeCharset(a.string(0)?))),
    ("mutationObserve", |a| {
        let filter = match a.is_array(3) {
            true => Some(a.strings(3)?),
            false => None,
        };
        Ok(Call::MutationObserve {
            observer: a.integer(0) as u32,
            node: a.handle(1)?,
            flags: a.integer(2) as u32,
            filter,
        })
    }),
    ("mutationDisconnect", |a| {
        Ok(Call::MutationDisconnect(a.integer(0) as u32))
    }),
    ("mutationTake", |a| {
        Ok(Call::MutationTake(a.integer(0) as u32))
    }),
    ("mutationScope", |a| Ok(Call::MutationScope(a.bool(0)))),
    ("mutationNotify", |_| Ok(Call::MutationNotify)),
    ("namedItems", |a| Ok(Call::NamedItems(a.string(0)?))),
    ("baseUrl", |_| Ok(Call::BaseUrl)),
    ("broadcastId", |_| Ok(Call::BroadcastId)),
    ("broadcastPost", |a| {
        Ok(Call::BroadcastPost {
            name: a.string(0)?,
            data: a.string(1)?,
            sender: a.number(2) as u64,
        })
    }),
    ("resizeObserve", |a| {
        Ok(Call::ResizeObserve {
            observer: a.integer(0) as u32,
            node: a.handle(1)?,
            observed: a.integer(2) as u32,
        })
    }),
    ("resizeUnobserve", |a| {
        Ok(Call::ResizeUnobserve {
            observer: a.integer(0) as u32,
            node: a.maybe_handle(1)?,
        })
    }),
    ("intersectionObserve", |a| {
        Ok(Call::IntersectionObserve {
            observer: a.integer(0) as u32,
            node: a.handle(1)?,
            root: a.maybe_handle(2)?,
            margin: a.numbers(3)?,
            thresholds: a.numbers(4)?,
        })
    }),
    ("intersectionUnobserve", |a| {
        Ok(Call::IntersectionUnobserve {
            observer: a.integer(0) as u32,
            node: a.maybe_handle(1)?,
        })
    }),
    ("matchMedia", |a| Ok(Call::MatchMedia(a.string(0)?))),
    ("mediaMatches", |a| {
        Ok(Call::MediaMatches(a.integer(0) as u32))
    }),
    ("mediaForget", |a| {
        Ok(Call::MediaForget(a.integer(0) as u32))
    }),
    ("idleDeadline", |_| Ok(Call::IdleDeadline)),
    ("cssSupports", |a| {
        // A value only when one is given, as a string.
        let value = match a.is_string(1) {
            true => Some(a.string(1)?),
            false => None,
        };
        Ok(Call::CssSupports(a.string(0)?, value))
    }),
    ("blobUrlCreate", |a| {
        Ok(Call::BlobUrlCreate(
            a.bytes(0)?.unwrap_or_default(),
            a.string(1)?,
        ))
    }),
    ("blobUrlRevoke", |a| Ok(Call::BlobUrlRevoke(a.string(0)?))),
    ("urlParse", |a| {
        // A base only when one is given, as a string.
        let base = match a.is_string(1) {
            true => Some(a.string(1)?),
            false => None,
        };
        Ok(Call::UrlParse(a.string(0)?, base))
    }),
    ("urlSet", |a| {
        Ok(Call::UrlSet {
            href: a.string(0)?,
            part: a.string(1)?,
            value: a.string(2)?,
        })
    }),
    ("urlHasCredentials", |a| {
        Ok(Call::UrlHasCredentials(a.string(0)?))
    }),
    ("sameOriginUrl", |a| Ok(Call::SameOriginUrl(a.string(0)?))),
    ("targetOrigin", |a| Ok(Call::TargetOrigin(a.string(0)?))),
    ("frameSelf", |_| Ok(Call::FrameSelf)),
    ("frameParent", |a| {
        Ok(Call::FrameParent(a.integer(0) as u32))
    }),
    ("frameTop", |a| Ok(Call::FrameTop(a.integer(0) as u32))),
    ("frameLength", |a| {
        Ok(Call::FrameLength(a.integer(0) as u32))
    }),
    ("frameChild", |a| {
        Ok(Call::FrameChild(a.integer(0) as u32, a.integer(1) as u32))
    }),
    ("frameNamed", |a| {
        Ok(Call::FrameNamed(a.integer(0) as u32, a.string(1)?))
    }),
    ("frameClosed", |a| {
        Ok(Call::FrameClosed(a.integer(0) as u32))
    }),
    ("frameOf", |a| Ok(Call::FrameOf(a.handle(0)?))),
    ("frameElement", |a| {
        Ok(Call::FrameElement(a.integer(0) as u32))
    }),
    ("frameSweep", |a| {
        Ok(Call::FrameSweep(a.integer(0) as u32, a.integer(1) as u32))
    }),
    ("framePost", |a| {
        Ok(Call::FramePost {
            frame: a.integer(0) as u32,
            target_origin: a.string(1)?,
            data: a.string(2)?,
        })
    }),
    ("frameNavigate", |a| {
        Ok(Call::FrameNavigate {
            frame: a.integer(0) as u32,
            url: a.string(1)?,
            replace: a.bool(2),
        })
    }),
    ("windowName", |_| Ok(Call::WindowName)),
    ("setWindowName", |a| Ok(Call::SetWindowName(a.string(0)?))),
    ("workerStart", |a| {
        Ok(Call::WorkerStart {
            url: a.string(0)?,
            name: a.string(1)?,
            module: a.bool(2),
            credentials: a.string(3)?,
        })
    }),
    ("workerPost", |a| {
        Ok(Call::WorkerPost {
            worker: a.integer(0) as u32,
            data: a.string(1)?,
        })
    }),
    ("workerTerminate", |a| {
        Ok(Call::WorkerTerminate(a.integer(0) as u32))
    }),
    ("postToOwner", |a| Ok(Call::PostToOwner(a.string(0)?))),
    ("closeWorker", |_| Ok(Call::CloseWorker)),
    ("portChannel", |_| Ok(Call::PortChannel)),
    ("portPost", |a| {
        Ok(Call::PortPost {
            port: a.integer(0) as u32,
            data: a.string(1)?,
        })
    }),
    ("portStart", |a| Ok(Call::PortStart(a.integer(0) as u32))),
    ("portClose", |a| Ok(Call::PortClose(a.integer(0) as u32))),
    ("portAway", |a| Ok(Call::PortAway(a.integer(0) as u32))),
    ("portAdopt", |a| Ok(Call::PortAdopt(a.integer(0) as u32))),
    ("importScript", |a| Ok(Call::ImportScript(a.string(0)?))),
    ("postMessage", |a| {
        Ok(Call::PostMessage {
            target_origin: a.string(0)?,
            data: a.string(1)?,
        })
    }),
    ("formEntries", |a| {
        Ok(Call::FormEntries {
            form: a.handle(0)?,
            submitter: a.maybe_handle(1)?,
        })
    }),
    ("platformNewline", |_| Ok(Call::PlatformNewline)),
    ("nodeAcross", |a| Ok(Call::NodeAcross(a.string(0)?))),
    ("cookie", |_| Ok(Call::Cookie)),
    ("setCookie", |a| Ok(Call::SetCookie(a.string(0)?))),
    ("documentDomain", |_| Ok(Call::DocumentDomain)),
    ("setDocumentDomain", |a| {
        Ok(Call::SetDocumentDomain(a.string(0)?))
    }),
    ("storageOpen", |a| Ok(Call::StorageOpen(a.bool(0)))),
    ("storageLength", |a| Ok(Call::StorageLength(a.bool(0)))),
    ("storageKey", |a| {
        Ok(Call::StorageKey(a.bool(0), a.integer(1) as u32))
    }),
    ("storageKeys", |a| Ok(Call::StorageKeys(a.bool(0)))),
    ("storageGet", |a| {
        Ok(Call::StorageGet(a.bool(0), a.string(1)?))
    }),
    ("storageSet", |a| {
        Ok(Call::StorageSet(a.bool(0), a.string(1)?, a.string(2)?))
    }),
    ("storageRemove", |a| {
        Ok(Call::StorageRemove(a.bool(0), a.string(1)?))
    }),
    ("storageClear", |a| Ok(Call::StorageClear(a.bool(0)))),
    ("devtoolsSend", |a| Ok(Call::DevToolsSend(a.string(0)?))),
    ("devtoolsAnswer", |a| Ok(Call::DevToolsAnswer(a.string(0)?))),
    ("idb", |a| Ok(Call::Idb(a.string(0)?))),
    ("serviceWorker", |a| Ok(Call::ServiceWorker(a.string(0)?))),
    ("serviceWorkerRespond", |a| {
        Ok(Call::ServiceWorkerRespond(
            a.string(0)?,
            a.bytes(1)?.unwrap_or_default(),
        ))
    }),
    ("caches", |a| {
        Ok(Call::Caches(a.string(0)?, a.bytes(1)?.unwrap_or_default()))
    }),
    ("idbWake", |_| Ok(Call::IdbWake)),
    ("media", |a| Ok(Call::Media(a.string(0)?))),
    ("animation", |a| Ok(Call::Animation(a.string(0)?))),
    ("audio", |a| {
        Ok(Call::Audio(a.string(0)?, a.bytes(1)?.unwrap_or_default()))
    }),
    // A WebSocket's calls (G74): its number first but for `socketOpen`.
    ("socketOpen", |a| {
        Ok(socket(crate::dom::SocketCall::Open {
            url: a.string(0)?,
            protocols: a.strings(1)?,
        }))
    }),
    ("socketSend", |a| {
        let binary = a.bool(1);
        let data = match binary {
            true => a.bytes(2)?.unwrap_or_default(),
            false => a.string(2)?.into_bytes(),
        };
        Ok(socket(crate::dom::SocketCall::Send {
            id: a.integer(0) as u32,
            binary,
            data,
        }))
    }),
    ("socketClose", |a| {
        Ok(socket(crate::dom::SocketCall::Close {
            id: a.integer(0) as u32,
            code: a.bool(1).then(|| a.number(2)),
            reason: a.maybe_string(3)?,
        }))
    }),
    ("socketGet", |a| {
        Ok(socket(crate::dom::SocketCall::Get {
            id: a.integer(0) as u32,
            name: a.string(1)?,
        }))
    }),
    ("socketSetBinaryType", |a| {
        Ok(socket(crate::dom::SocketCall::SetBinaryType {
            id: a.integer(0) as u32,
            value: a.string(1)?,
        }))
    }),
    // An EventSource's calls (G74): its number first but for
    // `sourceOpen`.
    ("sourceOpen", |a| {
        Ok(source(crate::dom::SourceCall::Open {
            url: a.string(0)?,
            with_credentials: a.bool(1),
        }))
    }),
    ("sourceClose", |a| {
        Ok(source(crate::dom::SourceCall::Close {
            id: a.integer(0) as u32,
        }))
    }),
    // Web Crypto's calls (G255).
    ("cryptoMembers", |a| {
        Ok(Call::Crypto(Box::new(crate::dom::CryptoCall::Members {
            op: a.string(0)?,
            name: a.string(1)?,
        })))
    }),
    ("cryptoSerialize", |a| {
        Ok(Call::Crypto(Box::new(crate::dom::CryptoCall::Serialize {
            id: a.integer(0) as u32,
        })))
    }),
    ("cryptoDeserialize", |a| {
        Ok(Call::Crypto(Box::new(
            crate::dom::CryptoCall::Deserialize {
                record: a.bytes(0)?.unwrap_or_default(),
            },
        )))
    }),
    ("cryptoSupports", |a| {
        let mut buffers = Vec::new();
        // Up to four buffers follow; the first missing ends them.
        for i in 1..5 {
            if a.is_undefined(i) {
                break;
            }
            match a.bytes(i)? {
                Some(bytes) => buffers.push(bytes),
                None => break,
            }
        }
        Ok(Call::Crypto(Box::new(crate::dom::CryptoCall::Supports {
            json: a.string(0)?,
            buffers,
        })))
    }),
    ("cryptoCall", |a| {
        let mut buffers = Vec::new();
        // Up to four buffers follow; the first missing ends them.
        for i in 2..6 {
            if a.is_undefined(i) {
                break;
            }
            match a.bytes(i)? {
                Some(bytes) => buffers.push(bytes),
                None => break,
            }
        }
        Ok(Call::Crypto(Box::new(crate::dom::CryptoCall::Run {
            id: a.integer(0) as u32,
            json: a.string(1)?,
            buffers,
        })))
    }),
    ("sourceSettle", |a| {
        Ok(source(crate::dom::SourceCall::Settle {
            id: a.integer(0) as u32,
            state: a.integer(1) as u8,
        }))
    }),
    ("sourceReconnect", |a| {
        Ok(source(crate::dom::SourceCall::Reconnect {
            id: a.integer(0) as u32,
        }))
    }),
    ("sourceGet", |a| {
        Ok(source(crate::dom::SourceCall::Get {
            id: a.integer(0) as u32,
            name: a.string(1)?,
        }))
    }),
    ("gpu", |a| {
        Ok(Call::Gpu(a.string(0)?, a.bytes(1)?.unwrap_or_default()))
    }),
    // WebGL's calls: the operation, then numbers and strings; the data
    // variant's bytes, a binary string, second.
    ("webgl", |a| match a.canvas(None)? {
        Call::Canvas(call) => Ok(Call::WebGl(call)),
        other => Ok(other),
    }),
    ("webglData", |a| {
        let bytes = a.bytes(1)?.unwrap_or_default();
        match a.canvas(Some(bytes))? {
            Call::Canvas(call) => Ok(Call::WebGl(call)),
            other => Ok(other),
        }
    }),
    ("storageUsage", |_| Ok(Call::StorageUsage)),
    ("navigate", |a| {
        Ok(Call::Navigate {
            url: a.string(0)?,
            replace: a.bool(1),
        })
    }),
    ("reload", |_| Ok(Call::Reload)),
    ("historyLength", |_| Ok(Call::HistoryLength)),
    ("historyState", |_| Ok(Call::HistoryState)),
    ("historyScroll", |a| {
        Ok(Call::HistoryScroll((!a.is_undefined(0)).then(|| a.bool(0))))
    }),
    ("historyPush", |a| {
        Ok(Call::HistoryPush {
            state: a.string(0)?,
            url: a.maybe_string(1)?,
            replace: a.bool(2),
        })
    }),
    ("historyGo", |a| Ok(Call::HistoryGo(a.integer(0) as i32))),
    ("openWindow", |a| {
        Ok(Call::OpenWindow {
            url: a.string(0)?,
            target: a.string(1)?,
        })
    }),
    ("closeWindow", |_| Ok(Call::CloseWindow)),
    ("navigator", |_| Ok(Call::NavigatorInfo)),
    ("userAgentData", |_| Ok(Call::UserAgentData)),
    ("connection", |_| Ok(Call::Connection)),
    ("userActivation", |_| Ok(Call::UserActivation)),
    ("deviceMemory", |_| Ok(Call::DeviceMemory)),
    ("viewport", |_| Ok(Call::Viewport)),
    ("documentInfo", |a| {
        Ok(Call::DocumentInfo(a.maybe_handle(0)?))
    }),
    ("computedValue", |a| {
        Ok(Call::ComputedValue {
            node: a.handle(0)?,
            pseudo: a.string(1)?,
            property: a.string(2)?,
        })
    }),
    ("computedProperties", |_| Ok(Call::ComputedProperties)),
    ("svgQuery", |a| {
        Ok(Call::SvgQuery {
            node: a.handle(0)?,
            query: a.string(1)?,
            args: vec![a.number(2), a.number(3)],
        })
    }),
    ("released", |a| Ok(Call::Released(a.handle(0)?))),
    ("setTimer", |a| {
        Ok(Call::SetTimer {
            id: a.integer(0) as u32,
            delay: a.integer(1) as i32,
        })
    }),
    ("clearTimer", |a| Ok(Call::ClearTimer(a.integer(0) as u32))),
    ("now", |_| Ok(Call::Now)),
    ("timeOrigin", |_| Ok(Call::TimeOrigin)),
    ("navigationTiming", |_| Ok(Call::NavigationTiming)),
    ("randomBytes", |a| {
        Ok(Call::RandomBytes(a.integer(0).clamp(0.0, 65_536.0) as u32))
    }),
    ("ancestors", |a| Ok(Call::Ancestors(a.handle(0)?))),
    ("activator", |a| Ok(Call::Activator(a.handle(0)?))),
    ("activate", |a| Ok(Call::Activate(a.handle(0)?))),
    ("disabled", |a| Ok(Call::Disabled(a.handle(0)?))),
    ("formOwner", |a| Ok(Call::FormOwner(a.handle(0)?))),
    ("wantFrame", |_| Ok(Call::WantFrame)),
    ("focusable", |a| Ok(Call::Focusable(a.handle(0)?))),
    ("tabbable", |a| Ok(Call::Tabbable(a.handle(0)?))),
    ("focused", |_| Ok(Call::Focused)),
    ("setFocus", |a| {
        Ok(Call::SetFocus {
            node: a.maybe_handle(0)?,
            prevent_scroll: a.bool(1),
            visible: match a.integer(2) as i32 {
                1 => Some(true),
                2 => Some(false),
                _ => None,
            },
        })
    }),
    ("blurToward", |a| Ok(Call::BlurToward(a.handle(0)?))),
    ("hasFocus", |_| Ok(Call::HasFocus)),
    ("controlValue", |a| Ok(Call::ControlValue(a.handle(0)?))),
    ("valueMode", |a| Ok(Call::ValueMode(a.handle(0)?))),
    ("setControlValue", |a| {
        Ok(Call::SetControlValue {
            node: a.handle(0)?,
            value: a.string(1)?,
        })
    }),
    ("inputType", |a| Ok(Call::InputType(a.handle(0)?))),
    ("checkedness", |a| Ok(Call::Checkedness(a.handle(0)?))),
    ("setCheckedness", |a| {
        Ok(Call::SetCheckedness {
            node: a.handle(0)?,
            checked: a.bool(1),
        })
    }),
    ("indeterminate", |a| Ok(Call::Indeterminate(a.handle(0)?))),
    ("setIndeterminate", |a| {
        Ok(Call::SetIndeterminate {
            node: a.handle(0)?,
            indeterminate: a.bool(1),
        })
    }),
    ("selectedness", |a| Ok(Call::Selectedness(a.handle(0)?))),
    ("setSelectedness", |a| {
        Ok(Call::SetSelectedness {
            node: a.handle(0)?,
            selected: a.bool(1),
        })
    }),
    ("options", |a| Ok(Call::Options(a.handle(0)?))),
    ("ownerSelect", |a| Ok(Call::OwnerSelect(a.handle(0)?))),
    ("selectedIndex", |a| Ok(Call::SelectedIndex(a.handle(0)?))),
    ("optionText", |a| Ok(Call::OptionText(a.handle(0)?))),
    ("textSelection", |a| Ok(Call::TextSelection(a.handle(0)?))),
    ("setTextSelection", |a| {
        let unit = |n: f64| n.clamp(0.0, f64::from(u32::MAX)) as u32;
        Ok(Call::SetTextSelection {
            node: a.handle(0)?,
            start: unit(a.integer(1)),
            end: unit(a.integer(2)),
            direction: a.integer(3).clamp(0.0, 2.0) as u8,
        })
    }),
    ("formControls", |a| Ok(Call::FormControls(a.handle(0)?))),
    ("labeledControl", |a| Ok(Call::LabeledControl(a.handle(0)?))),
    ("labels", |a| Ok(Call::Labels(a.handle(0)?))),
    ("commitEdit", |a| Ok(Call::CommitEdit(a.handle(0)?))),
    ("radioGroup", |a| Ok(Call::RadioGroup(a.handle(0)?))),
    ("submitForm", |a| {
        Ok(Call::SubmitForm {
            form: a.handle(0)?,
            submitter: a.maybe_handle(1)?,
        })
    }),
    ("resetForm", |a| Ok(Call::ResetForm(a.handle(0)?))),
    ("validity", |a| Ok(Call::Validity(a.handle(0)?))),
    ("willValidate", |a| Ok(Call::WillValidate(a.handle(0)?))),
    ("validationMessage", |a| {
        Ok(Call::ValidationMessage(a.handle(0)?))
    }),
    ("setCustomValidity", |a| {
        Ok(Call::SetCustomValidity {
            node: a.handle(0)?,
            message: a.string(1)?,
        })
    }),
    ("invalidControls", |a| {
        Ok(Call::InvalidControls(a.handle(0)?))
    }),
    ("markSubmitted", |a| Ok(Call::MarkSubmitted(a.handle(0)?))),
    ("setUserValidity", |a| {
        Ok(Call::SetUserValidity(a.handle(0)?))
    }),
    ("reportInvalid", |a| Ok(Call::ReportInvalid(a.handle(0)?))),
    ("hidden", |_| Ok(Call::Hidden)),
    ("fonts", |a| {
        Ok(Call::Fonts(a.string(0)?, a.bytes(1)?.unwrap_or_default()))
    }),
    ("canvas", |a| a.canvas(None)),
    // `putImageData`'s pixels, as base64 (`toBase64` makes it at the
    // speed of C; QuickJS-ng's backend lends no buffer's bytes safely).
    ("canvasData", |a| {
        let bytes = crate::wasm::from_base64(&a.string(1)?).ok_or(ArgError::Type("not base64"))?;
        a.canvas(Some(bytes))
    }),
    ("dialog", |a| {
        Ok(Call::Dialog {
            kind: a.string(0)?,
            message: a.string(1)?,
            default: a.string(2)?,
        })
    }),
    ("codeAllowed", |a| {
        let element = match a.integer(2) {
            n if n >= 0.0 => Some(a.handle(2)?),
            _ => None,
        };
        let at = |i: usize| a.integer(i).clamp(0.0, f64::from(u32::MAX)) as u32;
        Ok(Call::CodeAllowed {
            kind: a.string(0)?,
            source: a.string(1)?,
            element,
            position: (at(3), at(4)),
        })
    }),
    ("nonce", |a| Ok(Call::Nonce(a.handle(0)?))),
    // Custom elements (D70).
    ("ceDefine", |a| {
        Ok(custom(CustomCall::Define {
            registry: a.integer(0) as u32,
            name: a.string(1)?,
            local_name: a.string(2)?,
            observed: a.strings(3)?,
            callbacks: a.integer(4) as u8,
            form_associated: a.bool(5),
            disable_shadow: a.bool(6),
        }))
    }),
    ("ceCandidates", |a| {
        Ok(custom(CustomCall::Candidates(a.integer(0) as u32)))
    }),
    ("ceState", |a| Ok(custom(CustomCall::State(a.handle(0)?)))),
    ("ceSetState", |a| {
        Ok(custom(CustomCall::SetState {
            element: a.handle(0)?,
            state: a.integer(1) as u8,
            definition: a.integer(2) as u32,
        }))
    }),
    ("ceSetIs", |a| {
        Ok(custom(CustomCall::SetIs(a.handle(0)?, a.maybe_string(1)?)))
    }),
    ("ceReactions", |_| Ok(custom(CustomCall::TakeReactions))),
    ("ceRegistry", |a| {
        Ok(custom(CustomCall::Registry(a.handle(0)?)))
    }),
    ("ceSetRegistry", |a| {
        let registry = match a.is_null(1) {
            true => None,
            false => Some(a.integer(1) as u32),
        };
        Ok(custom(CustomCall::SetRegistry(a.handle(0)?, registry)))
    }),
    ("ceCustomState", |a| {
        Ok(custom(CustomCall::SetCustomState {
            element: a.handle(0)?,
            name: a.string(1)?,
            on: a.bool(2),
        }))
    }),
    ("parserElement", |a| {
        Ok(custom(CustomCall::ParserElement(a.handle(0)?)))
    }),
    ("ceIs", |a| Ok(custom(CustomCall::Is(a.handle(0)?)))),
    ("ceUpgradable", |a| {
        Ok(custom(CustomCall::Upgradable(
            a.handle(0)?,
            a.integer(1) as u32,
        )))
    }),
    ("ceKept", |a| Ok(custom(CustomCall::Kept(a.handles(0)?)))),
    ("ceSetPrefix", |a| {
        Ok(custom(CustomCall::SetPrefix(a.handle(0)?, a.string(1)?)))
    }),
    ("ceFormValue", |a| {
        Ok(custom(CustomCall::SetFormValue {
            element: a.handle(0)?,
            kind: a.integer(1) as u8,
            strings: a.strings(2)?,
            files: a.numbers(3)?.into_iter().map(|n| n != 0.0).collect(),
        }))
    }),
    ("ceInitialize", |a| {
        Ok(custom(CustomCall::Initialize {
            root: a.handle(0)?,
            registry: a.integer(1) as u32,
        }))
    }),
    ("ceFormValidity", |a| {
        Ok(custom(CustomCall::SetFormValidity {
            element: a.handle(0)?,
            flags: a.integer(1) as u32,
            message: a.string(2)?,
        }))
    }),
    ("cssomStyled", |a| Ok(Call::CssomStyled(a.handle(0)?))),
    ("styleAllowed", |a| Ok(Call::StyleAllowed(a.handle(0)?))),
    ("setNonce", |a| {
        Ok(Call::SetNonce(a.handle(0)?, a.string(1)?))
    }),
];
