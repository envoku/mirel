//! HTML parsing: source text or bytes in, DOM tree out.
//!
//! [`parse_document`] runs the [`tokenizer`] (HTML section 13.2.5's
//! state machine) into the [`tree_builder`], producing a `dom::Node`
//! tree; the builder says which state each element's content is
//! tokenized in.
//! [`parse_document_from_bytes`] first finds the bytes' character
//! encoding as HTML does ([`encoding_sniffing`]). HTML parsing
//! is defined to always recover, so the parse never panics and currently
//! never fails; the `Result` keeps the layering contract (parsers return
//! `Result`, never panic) and leaves room for strict-mode diagnostics.
//! Parsers here never perform I/O — resource loading is `net` +
//! `engine`'s job.

#![forbid(unsafe_code)]

pub mod encoding_sniffing;
mod load;
mod named_references;
pub mod preload;
mod serialize;
pub mod tokenizer;
pub mod tree_builder;
pub mod xml;

pub use encoding_sniffing::Confidence;
pub use load::{Load, Progress};
pub use serialize::{ShadowRoots, serialize_children, serialize_children_with, serialize_node};
pub use tokenizer::{Doctype, TextState, Token, Tokenizer, content_state, tokenize};
pub use tree_builder::TreeBuilder;

use dom::{Document, Namespace, Node, NodeId};
use encoding::Encoding;

/// Why [`Parser::parse`] stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The input given so far is used up; more is to come.
    Input,
    /// It processed the tokens it was allowed.
    Slice,
    /// A `script` element's end tag was processed: the caller prepares
    /// the script before it parses on (HTML section 13.2.6.4.8), and a
    /// parser-blocking one before it parses at all. `line` is the line
    /// the script's text began on.
    Script { element: NodeId, line: u32 },
    /// A start tag makes a custom element its definition constructs
    /// (D70, HTML section 13.2.6.1's "create an element for a token"):
    /// the caller runs the constructor for [`Parser::custom_element`]
    /// and gives the parser what it made ([`Parser::provide_element`])
    /// before it parses on.
    Construct,
    /// The tree builder's insertion queued custom element reactions
    /// (HTML section 13.2.6.1, "insert an element at the adjusted
    /// insertion location", steps 4 and 6): the caller runs them before
    /// it parses on.
    Reactions,
    /// The input is parsed to its end and the tree finished.
    Done,
}

/// An HTML parser (M24.8): input fed in pieces, as it is decoded, and
/// tokens processed into a [`dom::Document`] a slice at a time, the tree
/// growing as they are, the parse stopping at each script's end tag.
pub struct Parser {
    tokenizer: Tokenizer,
    builder: TreeBuilder,
    done: bool,
    /// A start tag held while its custom element is constructed, and
    /// that element's local name and `is` value.
    held: Option<(Token, String, Option<String>)>,
    /// Whether the held tag's attributes went to the element constructed
    /// for it, the reactions they queued run before it is inserted.
    held_attributes: bool,
}

impl Parser {
    /// A parser for a fresh document, with HTML's scripting flag set if
    /// `scripting` (section 13.2.4.5): then `noscript`'s content is text.
    pub fn new(scripting: bool) -> Parser {
        Parser {
            tokenizer: Tokenizer::streaming(),
            builder: TreeBuilder::new(scripting),
            done: false,
            held: None,
            held_attributes: false,
        }
    }

    /// A parser for a fragment (HTML section 13.4) in the context of an
    /// element of namespace `ns` with local name `context`, building
    /// into the children of `container` (see [`TreeBuilder::fragment`]).
    /// The tokenizer starts in the state an HTML context's content is
    /// read in; no start tag has been emitted, so no end tag ends that
    /// state (`a</textarea>b` in a `textarea` is all text). A foreign
    /// context's content is read as foreign content, CDATA and all.
    pub fn fragment(
        container: NodeId,
        context: &str,
        ns: &Namespace,
        scripting: bool,
        max_depth: usize,
    ) -> Parser {
        let mut tokenizer = Tokenizer::streaming();
        let state = if *ns != Namespace::Html {
            None
        } else if context == "noscript" && scripting {
            Some(TextState::Rawtext)
        } else {
            content_state(context)
        };
        if let Some(state) = state {
            tokenizer.set_state(state);
        }
        let builder = TreeBuilder::fragment(container, context, ns, scripting, max_depth);
        tokenizer.set_cdata_allowed(builder.cdata_allowed());
        Parser {
            tokenizer,
            builder,
            done: false,
            held: None,
            held_attributes: false,
        }
    }

    /// Whether a `template` with a `shadowrootmode` attaches a shadow
    /// root (D68, [`TreeBuilder::set_declarative_shadow_roots`]).
    pub fn set_declarative_shadow_roots(&mut self, allow: bool) {
        self.builder.set_declarative_shadow_roots(allow);
    }

    /// Whether the elements a custom element definition is known for are
    /// constructed as they are made, stopping at [`Stop::Construct`] and
    /// [`Stop::Reactions`] (D70); off until asked, as a parser whose
    /// caller runs no script's has none.
    pub fn set_custom_elements(&mut self, construct: bool) {
        self.builder.set_custom_elements(construct);
    }

    /// The local name and `is` value of the custom element the parse
    /// stopped at [`Stop::Construct`] for.
    pub fn custom_element(&self) -> Option<(&str, Option<&str>)> {
        self.held
            .as_ref()
            .map(|(_, name, is)| (name.as_str(), is.as_deref()))
    }

    /// Gives the parser the element the definition's constructor made
    /// for the start tag it stopped at (or the element made in its place
    /// when that failed), which the tree builder takes as that tag's.
    pub fn provide_element(&mut self, element: NodeId) {
        self.builder.provide_element(element);
    }

    /// Appends `text` to the input.
    pub fn feed(&mut self, text: &str) {
        self.tokenizer.feed(text);
    }

    /// Marks the end of the input.
    pub fn end(&mut self) {
        self.tokenizer.end();
    }

    /// Defines the input stream's insertion point just before the next
    /// input character (M25): the caller runs a parser-inserted script
    /// where the parse stopped at its end tag, and takes it away after.
    pub fn push_insertion_point(&mut self) {
        self.tokenizer.push_insertion_point();
    }

    /// Takes the innermost insertion point away.
    pub fn pop_insertion_point(&mut self) {
        self.tokenizer.pop_insertion_point();
    }

    /// Whether an insertion point is defined: `document.write` writes
    /// there, and without one would open the document again.
    pub fn has_insertion_point(&self) -> bool {
        self.tokenizer.has_insertion_point()
    }

    /// Puts `text` into the input before the insertion point
    /// (`document.write`).
    pub fn write(&mut self, text: &str) {
        self.tokenizer.insert(text);
    }

    /// Parses what was written, up to the insertion point (HTML section
    /// 8.4.3): as [`Parser::parse`], but the input ends there for now,
    /// so it stops with [`Stop::Input`] once what was written is used
    /// up, or at a script's end tag in it.
    pub fn parse_written(&mut self, document: &mut Document, slice: usize) -> Stop {
        if !self.tokenizer.has_insertion_point() {
            return Stop::Input;
        }
        self.tokenizer.bound_at_insertion_point(true);
        let stop = self.parse(document, slice);
        self.tokenizer.bound_at_insertion_point(false);
        stop
    }

    /// The document's mode, as the doctype parsed made it (section
    /// 13.2.6.4.1): what a document of its own, one `DOMParser` made,
    /// is given.
    pub fn quirks_mode(&self) -> tree_builder::QuirksMode {
        self.builder.quirks_mode()
    }

    /// Whether the parse is done.
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// The encoding the first `<meta>` parsed declares, if any.
    pub fn encoding_declaration(&self) -> Option<Encoding> {
        self.builder.encoding_declaration()
    }

    /// Processes at most `slice` tokens into `document`, which must be
    /// the one this parser has built into from the start.
    pub fn parse(&mut self, document: &mut Document, slice: usize) -> Stop {
        if self.done {
            return Stop::Done;
        }
        // A script closed before the reactions it waited behind ran.
        if let Some((element, line)) = self.builder.take_script() {
            return Stop::Script { element, line };
        }
        for _ in 0..slice {
            let token = match self.held.take() {
                // Its element constructed, the tag's attributes go to it,
                // and the reactions they queue run before it is inserted
                // ("create an element for a token" steps 9 and 10); then
                // the held tag goes on.
                Some((token, name, is)) => {
                    if !std::mem::take(&mut self.held_attributes)
                        && self.builder.give_attributes(document, &token)
                        && document.has_reactions()
                    {
                        self.held = Some((token, name, is));
                        self.held_attributes = true;
                        return Stop::Reactions;
                    }
                    token
                }
                None => {
                    let Some(token) = self.tokenizer.next_token() else {
                        if !self.tokenizer.is_finished() {
                            return Stop::Input;
                        }
                        self.builder.finish(document);
                        self.done = true;
                        return Stop::Done;
                    };
                    if let Some((name, is)) = self.builder.custom_element_for(document, &token) {
                        self.held = Some((token, name, is));
                        return Stop::Construct;
                    }
                    token
                }
            };
            let line = self.tokenizer.line();
            if let Some(state) = self.builder.process(document, token, line) {
                self.tokenizer.set_state(state);
            }
            // CDATA sections are read in foreign content alone.
            self.tokenizer
                .set_cdata_allowed(self.builder.cdata_allowed());
            if self.builder.constructs() && document.has_reactions() {
                return Stop::Reactions;
            }
            if let Some((element, line)) = self.builder.take_script() {
                return Stop::Script { element, line };
            }
        }
        Stop::Slice
    }
}

/// Parses the whole of `input` into `document`, running no scripts.
fn parse_whole(parser: &mut Parser, document: &mut Document) {
    while parser.parse(document, usize::MAX) != Stop::Done {}
}

/// Parses `markup` as a fragment (HTML section 13.4, M25's `innerHTML`)
/// for a context element of namespace `ns` with local name `context`,
/// into the children of `container`, a detached element of `document`
/// that its caller made and moves them out of. At most `max_depth`
/// elements nest, the container counted. Its scripts are the caller's
/// to mark as already started: this runs none.
pub fn parse_fragment(
    document: &mut Document,
    container: NodeId,
    context: (&Namespace, &str),
    scripting: bool,
    max_depth: usize,
    markup: &str,
) {
    parse_fragment_with(
        document,
        container,
        context,
        (scripting, false),
        max_depth,
        markup,
    );
}

/// [`parse_fragment`] with its scripting flag and whether declarative
/// shadow roots are attached (`setHTMLUnsafe`'s, HTML section 8.5.1).
pub fn parse_fragment_with(
    document: &mut Document,
    container: NodeId,
    context: (&Namespace, &str),
    (scripting, declarative): (bool, bool),
    max_depth: usize,
    markup: &str,
) {
    let (ns, context) = context;
    let mut parser = Parser::fragment(container, context, ns, scripting, max_depth);
    parser.set_declarative_shadow_roots(declarative);
    parser.feed(markup);
    parser.end();
    parse_whole(&mut parser, document);
}

/// Errors produced by HTML parsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    /// Never produced today: HTML parsing always recovers. Reserved for
    /// future strict-mode diagnostics.
    Reserved,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::Reserved => write!(f, "reserved for future strict-mode parsing errors"),
        }
    }
}

impl std::error::Error for ParseError {}

/// Parses an HTML document into a DOM tree.
///
/// Any input yields a tree: unclosed elements close at EOF, unmatched
/// end tags are dropped, and malformed markup is recovered from as HTML
/// section 13.2 says (see the [`tokenizer`] and [`tree_builder`] docs).
pub fn parse_document(input: &str) -> Result<Node, ParseError> {
    let mut parser = Parser::new(false);
    parser.feed(input);
    parser.end();
    let mut document = Document::new();
    parse_whole(&mut parser, &mut document);
    Ok(document.to_node())
}

/// A document parsed from bytes, and the encoding it was read in.
#[derive(Debug, Clone)]
pub struct DecodedDocument {
    pub document: Document,
    /// The document's character encoding: the one its bytes were
    /// decoded with.
    pub encoding: Encoding,
    /// How sure the parser was of the encoding when it finished.
    pub confidence: Confidence,
    /// The encoding the document turned out to be in, when the
    /// `encoding` crate cannot decode it yet (a legacy CJK encoding):
    /// the bytes were decoded as UTF-8 instead, and `encoding` says so.
    pub undecodable: Option<Encoding>,
    /// The document's mode, as its doctype made it.
    pub quirks: tree_builder::QuirksMode,
}

/// Parses an HTML document from its bytes. `transport` is the encoding
/// the transport layer gives, the `Content-Type` charset, if any.
///
/// The encoding sniffing algorithm picks the encoding to start with
/// (HTML §13.2.3.2). While its confidence is tentative, the first
/// `<meta>` declaring an encoding settles it: the same encoding makes
/// the confidence certain, and another one has the bytes decoded with
/// it and parsed again from the start, certain (§13.2.3.4). So a
/// document is parsed at most twice.
pub fn parse_document_from_bytes(bytes: &[u8], transport: Option<Encoding>) -> DecodedDocument {
    decode_document(bytes, transport, true)
}

/// [`parse_document_from_bytes`] for XMLHttpRequest's document response
/// (section 4.8.4), whose document allows no declarative shadow roots.
pub fn parse_response_document(bytes: &[u8], transport: Option<Encoding>) -> DecodedDocument {
    decode_document(bytes, transport, false)
}

/// A document from its bytes, its `template`s with a `shadowrootmode`
/// attaching shadow roots when `declarative`.
fn decode_document(
    bytes: &[u8],
    transport: Option<Encoding>,
    declarative: bool,
) -> DecodedDocument {
    let mut load = Load::new(transport, false);
    load.set_declarative_shadow_roots(declarative);
    load.push(bytes);
    load.end();
    let mut document = Document::new();
    loop {
        match load.parse(&mut document, usize::MAX) {
            Progress::Parsed(Stop::Done) => break,
            Progress::Parsed(_) => {}
            Progress::Restarted => document = Document::new(),
        }
    }
    DecodedDocument {
        document,
        encoding: load.encoding().unwrap_or(encoding::UTF_8),
        confidence: load.confidence().unwrap_or(Confidence::Certain),
        undecodable: load.undecodable(),
        quirks: load
            .parser()
            .map(|parser| parser.quirks_mode())
            .unwrap_or_default(),
    }
}

/// Parses `input` as a document of its own, scripting off, as HTML's
/// `DOMParser.parseFromString` and `Document.parseHTMLUnsafe` do (section
/// 8.5.1): its tree, its scripts never run and its `noscript` content
/// markup, and the mode its doctype gave it. Its `template`s with a
/// `shadowrootmode` attach shadow roots when `declarative`, as
/// `parseHTMLUnsafe`'s do and `DOMParser`'s do not.
pub fn parse_detached(input: &str, declarative: bool) -> (Document, tree_builder::QuirksMode) {
    let mut parser = Parser::new(false);
    parser.set_declarative_shadow_roots(declarative);
    parser.feed(input);
    parser.end();
    let mut document = Document::new();
    parse_whole(&mut parser, &mut document);
    (document, parser.quirks_mode())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `markup` parsed as a fragment for `context`: the container's
    /// markup.
    fn fragment(context: &str, markup: &str) -> String {
        let mut document = Document::new();
        let container = document.create_element("html").unwrap();
        parse_fragment(
            &mut document,
            container,
            (&Namespace::Html, context),
            true,
            dom::MAX_DEPTH,
            markup,
        );
        document.validate().unwrap();
        serialize_children(&document, container, true)
    }

    /// The body's markup.
    fn body_markup(document: &Document) -> String {
        let body = document
            .subtree(document.root())
            .find(|&n| document.tag(n) == Some("body"))
            .expect("a body");
        serialize_children(document, body, true)
    }

    /// Parses until the parser stops at a script's end tag.
    fn to_script(parser: &mut Parser, document: &mut Document) -> NodeId {
        loop {
            match parser.parse(document, usize::MAX) {
                Stop::Script { element, .. } => return element,
                Stop::Done => panic!("no script"),
                _ => {}
            }
        }
    }

    #[test]
    fn writes_go_in_at_the_insertion_point_and_nest_with_scripts() {
        let mut parser = Parser::new(true);
        parser.feed("<p>a</p><script>x</script><p>b</p>");
        parser.end();
        let mut document = Document::new();
        to_script(&mut parser, &mut document);
        // A write with no insertion point goes nowhere.
        parser.write("<b>lost</b>");
        assert_eq!(parser.parse_written(&mut document, usize::MAX), Stop::Input);
        // The script at its end tag writes, twice, each after the last.
        parser.push_insertion_point();
        parser.write("<i>w</i>");
        assert_eq!(parser.parse_written(&mut document, usize::MAX), Stop::Input);
        parser.write("<script>y</script><u>");
        let Stop::Script { element, .. } = parser.parse_written(&mut document, usize::MAX) else {
            panic!("the written script's end tag");
        };
        assert_eq!(document.text_content(element), "y");
        // The written script writes just after its own end tag, before
        // the rest of what was written with it.
        parser.push_insertion_point();
        parser.write("<em>n</em>");
        assert_eq!(parser.parse_written(&mut document, usize::MAX), Stop::Input);
        parser.pop_insertion_point();
        assert_eq!(parser.parse_written(&mut document, usize::MAX), Stop::Input);
        parser.pop_insertion_point();
        assert!(!parser.has_insertion_point());
        while parser.parse(&mut document, usize::MAX) != Stop::Done {}
        assert_eq!(
            body_markup(&document),
            "<p>a</p><script>x</script><i>w</i><script>y</script><em>n</em><u><p>b</p></u>"
        );
        document.validate().unwrap();
    }

    #[test]
    fn a_document_parsed_alone_has_scripting_off_and_its_doctypes_mode() {
        // D67, `DOMParser`'s: `noscript` holds markup, and the mode is
        // the doctype's.
        let (document, quirks) = parse_detached("<noscript><p>a</p></noscript>", false);
        assert_eq!(quirks, tree_builder::QuirksMode::Quirks);
        assert!(
            document
                .subtree(document.root())
                .any(|n| document.tag(n) == Some("p"))
        );
        let (_, quirks) = parse_detached("<!DOCTYPE html><p>a", false);
        assert_eq!(quirks, tree_builder::QuirksMode::NoQuirks);
        let decoded = parse_document_from_bytes(b"<!DOCTYPE html><p>a", None);
        assert_eq!(decoded.quirks, tree_builder::QuirksMode::NoQuirks);
        let decoded = parse_document_from_bytes(b"<p>a", None);
        assert_eq!(decoded.quirks, tree_builder::QuirksMode::Quirks);
    }

    #[test]
    fn a_token_may_span_writes_and_the_rest_of_the_input() {
        let mut parser = Parser::new(true);
        parser.feed("<script>x</script>");
        let mut document = Document::new();
        to_script(&mut parser, &mut document);
        parser.push_insertion_point();
        parser.write("<di");
        assert_eq!(parser.parse_written(&mut document, usize::MAX), Stop::Input);
        parser.write("v class=");
        assert_eq!(parser.parse_written(&mut document, usize::MAX), Stop::Input);
        parser.write("a>x\r\ny&am");
        assert_eq!(parser.parse_written(&mut document, usize::MAX), Stop::Input);
        parser.pop_insertion_point();
        // The rest of the reference comes from the network.
        parser.feed("p;z</div>");
        parser.end();
        while parser.parse(&mut document, usize::MAX) != Stop::Done {}
        // (The script is in the head.)
        assert_eq!(body_markup(&document), "<div class=\"a\">x\ny&amp;z</div>");
    }

    #[test]
    fn a_fragment_parses_as_the_reference_browser_parses_it() {
        assert_eq!(
            fragment("div", "<p>a<p>b</p><b>c"),
            "<p>a</p><p>b</p><b>c</b>"
        );
        // The context's content state, ended by no end tag.
        assert_eq!(
            fragment("textarea", "a</textarea>b<i>"),
            "a&lt;/textarea&gt;b&lt;i&gt;"
        );
        assert_eq!(
            fragment("title", "<b>&amp;</b>"),
            "&lt;b&gt;&amp;&lt;/b&gt;"
        );
        assert_eq!(
            fragment("noscript", "<b>&amp;</b>"),
            "&lt;b&gt;&amp;amp;&lt;/b&gt;"
        );
        // The skeleton's tags are dropped in a body context and made for
        // an `html` one.
        assert_eq!(
            fragment(
                "div",
                "<title>t</title><meta charset=x><body class=q><p>x</p></body><html lang=en>"
            ),
            "<title>t</title><meta charset=\"x\"><p>x</p>"
        );
        assert_eq!(
            fragment("html", "<p>x"),
            "<head></head><body><p>x</p></body>"
        );
        // Scripts are parsed, and not run.
        assert_eq!(
            fragment("div", "<script>x()</script><i>y"),
            "<script>x()</script><i>y</i>"
        );
        // The context sets the insertion mode: a table's rows go in a
        // `tbody`, a row's cells are cells.
        assert_eq!(
            fragment("table", "<tr><td>x"),
            "<tbody><tr><td>x</td></tr></tbody>"
        );
        assert_eq!(fragment("tr", "<td>a<td>b"), "<td>a</td><td>b</td>");
        assert_eq!(fragment("div", "<td>a<tr>b"), "ab");
        // A form context is the form element pointer: a form inside it
        // is ignored, and so is the end tag of the one outside.
        assert_eq!(
            fragment("div", "<form><div>x</form>y"),
            "<form><div>xy</div></form>"
        );
        assert_eq!(fragment("form", "<form><div>x</form>y"), "<div>xy</div>");
    }

    #[test]
    fn a_fragment_nests_no_deeper_than_it_is_let() {
        let mut document = Document::new();
        let container = document.create_element("html").unwrap();
        parse_fragment(
            &mut document,
            container,
            (&Namespace::Html, "div"),
            false,
            4,
            &"<b>".repeat(10),
        );
        let depth = document
            .subtree(container)
            .map(|n| document.ancestors(n).count())
            .max()
            .unwrap();
        assert_eq!(depth, 3, "the container and three elements down");
        // Even a budget of one keeps the container open.
        let container = document.create_element("html").unwrap();
        parse_fragment(
            &mut document,
            container,
            (&Namespace::Html, "div"),
            false,
            1,
            "<b><i>x",
        );
        assert_eq!(document.children(container).count(), 2);
        assert!(
            document
                .children(container)
                .all(|c| document.parent(c) == Some(container))
        );
        document.validate().unwrap();
    }

    #[test]
    fn parses_a_small_document() {
        let doc = parse_document(
            "<html><body><h1>Hello from Mirel Browser</h1><p>A hobby browser engine in Rust.</p></body></html>",
        )
        .expect("parsing never fails");
        assert_eq!(
            doc.text_content(),
            "Hello from Mirel BrowserA hobby browser engine in Rust."
        );
    }

    #[test]
    fn empty_input_yields_an_empty_document() {
        let doc = parse_document("").expect("parsing never fails");
        assert_eq!(doc.text_content(), "");
    }

    #[test]
    fn formatting_whitespace_survives_as_text() {
        let doc = parse_document("<p>a</p>\n<p>b</p>").expect("parsing never fails");
        assert_eq!(doc.text_content(), "a\nb");
    }

    use encoding::{GBK, KOI8_R, UTF_8, WINDOWS_1252};

    /// `head`, then more than the prescan reads, then `tail`: a
    /// declaration in `tail` is one only the parser sees.
    fn past_the_prescan(head: &[u8], tail: &[u8]) -> Vec<u8> {
        let mut bytes = head.to_vec();
        bytes.extend_from_slice(b"<!--");
        bytes.extend(std::iter::repeat_n(b'-', encoding_sniffing::PRESCAN_LENGTH));
        bytes.extend_from_slice(b"-->");
        bytes.extend_from_slice(tail);
        bytes
    }

    fn summary(decoded: &DecodedDocument) -> (String, Encoding, Confidence, Option<Encoding>) {
        (
            decoded.document.text_content(decoded.document.root()),
            decoded.encoding,
            decoded.confidence,
            decoded.undecodable,
        )
    }

    #[test]
    fn a_meta_the_prescan_found_is_confirmed_by_the_parser() {
        let decoded = parse_document_from_bytes(b"<meta charset=windows-1252><p>caf\xE9", None);
        let expected = ("café".to_owned(), WINDOWS_1252, Confidence::Certain, None);
        assert_eq!(summary(&decoded), expected);
    }

    #[test]
    fn a_late_meta_has_the_bytes_parsed_again() {
        let bytes = past_the_prescan(
            b"<title>caf\xE9</title>",
            b"<meta charset=windows-1252><p>na\xEFve",
        );
        let decoded = parse_document_from_bytes(&bytes, None);
        let expected = (
            "cafénaïve".to_owned(),
            WINDOWS_1252,
            Confidence::Certain,
            None,
        );
        assert_eq!(summary(&decoded), expected);
        // The pragma form, and a <meta> in the body, count the same.
        let bytes = past_the_prescan(
            b"<p>caf\xE9",
            b"<meta http-equiv=content-type content='text/html; charset=latin1'>",
        );
        let decoded = parse_document_from_bytes(&bytes, None);
        assert_eq!(
            summary(&decoded),
            ("café".to_owned(), WINDOWS_1252, Confidence::Certain, None)
        );
    }

    #[test]
    fn only_the_first_declaration_counts() {
        let bytes = past_the_prescan(b"", b"<meta charset=utf-8><meta charset=koi8-r>\xC3\xA9");
        let decoded = parse_document_from_bytes(&bytes, None);
        assert_eq!(
            summary(&decoded),
            ("é".to_owned(), UTF_8, Confidence::Certain, None)
        );
        // A <meta> declaring nothing it can name is passed over.
        let bytes = past_the_prescan(b"", b"<meta charset=bogus><meta charset=koi8-r>\xC1");
        let decoded = parse_document_from_bytes(&bytes, None);
        assert_eq!(
            summary(&decoded),
            ("а".to_owned(), KOI8_R, Confidence::Certain, None)
        );
    }

    #[test]
    fn a_certain_encoding_ignores_meta() {
        let bytes = b"<meta charset=koi8-r>caf\xE9";
        let decoded = parse_document_from_bytes(bytes, Some(WINDOWS_1252));
        assert_eq!(
            summary(&decoded),
            ("café".to_owned(), WINDOWS_1252, Confidence::Certain, None)
        );
        let bytes = b"\xEF\xBB\xBF<meta charset=koi8-r>caf\xC3\xA9";
        let decoded = parse_document_from_bytes(bytes, Some(WINDOWS_1252));
        assert_eq!(
            summary(&decoded),
            ("café".to_owned(), UTF_8, Confidence::Certain, None)
        );
    }

    #[test]
    fn without_a_declaration_utf8_stays_tentative() {
        let decoded = parse_document_from_bytes(b"<p>caf\xC3\xA9 caf\xE9", None);
        let expected = (
            "café caf\u{FFFD}".to_owned(),
            UTF_8,
            Confidence::Tentative,
            None,
        );
        assert_eq!(summary(&decoded), expected);
    }

    #[test]
    fn a_utf16_declaration_in_ascii_bytes_means_utf8() {
        let bytes = past_the_prescan(b"", b"<meta charset=utf-16le>\xC3\xA9");
        let decoded = parse_document_from_bytes(&bytes, None);
        assert_eq!(
            summary(&decoded),
            ("é".to_owned(), UTF_8, Confidence::Certain, None)
        );
    }

    #[test]
    fn an_encoding_not_decoded_yet_is_reported() {
        let bytes = b"<p>a\xC4\xE3b";
        let decoded = parse_document_from_bytes(bytes, Some(GBK));
        let expected = (
            "a\u{FFFD}\u{FFFD}b".to_owned(),
            UTF_8,
            Confidence::Certain,
            Some(GBK),
        );
        assert_eq!(summary(&decoded), expected);
        let bytes = past_the_prescan(b"<p>a\xC4\xE3b", b"<meta charset=gbk>");
        let decoded = parse_document_from_bytes(&bytes, None);
        assert_eq!(summary(&decoded), expected);
    }

    /// The tags of `document`'s elements in tree order.
    fn tags_of(document: &Document) -> Vec<String> {
        document
            .subtree(document.root())
            .filter_map(|n| document.tag(n).map(str::to_owned))
            .collect()
    }

    #[test]
    fn the_parser_stops_after_each_script_with_the_tree_as_it_stands() {
        let mut parser = Parser::new(false);
        parser.feed("<p>a</p>\n<script>\nx()\n</script><p>b</p><script></script>");
        parser.end();
        let mut document = Document::new();
        let Stop::Script { element, line } = parser.parse(&mut document, usize::MAX) else {
            panic!("a script's end tag");
        };
        assert_eq!(document.tag(element), Some("script"));
        assert_eq!(line, 2, "its text starts on the second line");
        assert_eq!(document.text_content(element), "\nx()\n");
        // The tree as it stands: the script in the body, nothing after it.
        assert_eq!(tags_of(&document), ["html", "head", "body", "p", "script"]);
        let body = document.parent(element).unwrap();
        assert_eq!(document.tag(body), Some("body"));
        let Stop::Script {
            element: second, ..
        } = parser.parse(&mut document, usize::MAX)
        else {
            panic!("the second script");
        };
        assert_ne!(second, element);
        assert_eq!(parser.parse(&mut document, usize::MAX), Stop::Done);
        assert!(parser.is_done());
        assert_eq!(
            tags_of(&document),
            ["html", "head", "body", "p", "script", "p", "script"]
        );
        assert_eq!(parser.parse(&mut document, 5), Stop::Done);
    }

    #[test]
    fn a_script_the_input_ends_in_is_no_stop_and_an_svg_script_is_one() {
        let mut parser = Parser::new(false);
        parser.feed("<script>never closed");
        parser.end();
        let mut document = Document::new();
        assert_eq!(parser.parse(&mut document, usize::MAX), Stop::Done);
        // An SVG `script`'s end tag is processed as HTML's is (section
        // 13.2.6.5), and so is a self-closing one.
        for source in [
            "<svg><script>x</script></svg>",
            "<svg><script href=a.js /></svg>",
        ] {
            let mut parser = Parser::new(false);
            parser.feed(source);
            parser.end();
            let mut document = Document::new();
            let Stop::Script { element, .. } = parser.parse(&mut document, usize::MAX) else {
                panic!("{source} stops at its script");
            };
            assert_eq!(document.svg_tag(element), Some("script"), "{source}");
            assert_eq!(parser.parse(&mut document, usize::MAX), Stop::Done);
        }
    }

    #[test]
    fn the_parser_takes_its_input_in_pieces_and_a_slice_at_a_time() {
        let source = "<!DOCTYPE html><title>t &amp; u</title><p class=a>one<b>two</b>three\
                      <noscript><i>n</i></noscript><textarea>\nx</textarea>";
        let whole = parse_document(source).unwrap();
        let mut parser = Parser::new(false);
        parser.feed(source);
        let mut document = Document::new();
        assert_eq!(parser.parse(&mut document, 1), Stop::Slice);
        assert!(tags_of(&document).is_empty(), "the doctype alone");
        assert_eq!(parser.parse(&mut document, 1), Stop::Slice);
        assert_eq!(tags_of(&document), ["html", "head", "title"]);
        for size in [1, 3, 8] {
            let mut parser = Parser::new(false);
            let mut document = Document::new();
            let chars: Vec<char> = source.chars().collect();
            for piece in chars.chunks(size) {
                parser.feed(&piece.iter().collect::<String>());
                assert_eq!(parser.parse(&mut document, usize::MAX), Stop::Input);
            }
            parser.end();
            // One token a call.
            let mut slices = 0;
            while parser.parse(&mut document, 1) == Stop::Slice {
                slices += 1;
            }
            assert!(slices <= 2, "{slices}");
            assert_eq!(document.to_node(), whole, "pieces of {size}");
        }
    }

    #[test]
    fn with_scripting_noscript_holds_text() {
        let source = "<noscript><p>shown without scripts</p></noscript>";
        let without = parse_document(source).unwrap();
        assert!(format!("{without:?}").contains("tag: \"p\""));
        let mut parser = Parser::new(true);
        parser.feed(source);
        parser.end();
        let mut document = Document::new();
        assert_eq!(parser.parse(&mut document, usize::MAX), Stop::Done);
        let noscript = document
            .subtree(document.root())
            .find(|&n| document.tag(n) == Some("noscript"))
            .unwrap();
        let children: Vec<_> = document.children(noscript).collect();
        assert_eq!(children.len(), 1);
        assert_eq!(
            document.text(children[0]),
            Some("<p>shown without scripts</p>")
        );
    }
}
