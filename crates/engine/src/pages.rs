//! The pages the browser makes (docs/design/navigation.md, "Pages the
//! browser makes"): `about:mirel` and the demonstrations it links to
//! (M37), and the pages shown in place of a
//! response there is nothing to show for — a network error, an error
//! status with an empty body, a type this version cannot show — and the
//! text documents made from text responses.
//!
//! Each is built as a tree, not as markup: text that comes from outside
//! — a URL, an error's reason, a MIME type, a server's text — goes into
//! a text node, so nothing in it can become an element.

use dom::{Document, Element, Node};
use net::{NetworkError, TlsFailure, Url};

use crate::LoadError;

/// `about:mirel`, the built-in page: the page shown with nothing to
/// load, and the engine's demonstration of what it draws. It is a file
/// of its own, which the print tests also print through the reference
/// browser.
pub(crate) const ABOUT_MIREL: &str = include_str!("about-mirel.html");

/// The style of the pages the browser makes in place of a response, in
/// light and dark after the setting (M37): `prefers-color-scheme`.
const STYLE: &str = "\
:root { --page: #f6f6f4; --heading: #202124; --text: #3c4043; --quiet: #6b6e72; \
--accent: #1a73e8; --on-accent: #ffffff; }\
@media (prefers-color-scheme: dark) { :root { --page: #202124; --heading: #e8eaed; \
--text: #bdc1c6; --quiet: #9aa0a6; --accent: #8ab4f8; --on-accent: #202124; } }\
html { background-color: var(--page); }\
body { margin: 48px; color: var(--heading); }\
h1 { font-size: 24px; color: var(--heading); }\
p { color: var(--text); }\
a { color: var(--accent); }\
.detail { color: var(--quiet); font-size: 14px; }\
.button { display: inline-block; padding: 8px 16px; background-color: var(--accent); \
color: var(--on-accent); text-decoration: none; }";

/// The address of an error page's "Try again" (M37), which the engine
/// follows only from a page it made: a reload of the page that failed.
pub(crate) const RELOAD: &str = "about:mirel-reload";

/// The engine's demonstration pages (`tests/demos/`), each shown under
/// `about:mirel/<name>` with its scripts and its images (M37): its
/// name, what `about:mirel` calls it, and its markup.
pub(crate) const DEMOS: &[(&str, &str, &str)] = &[
    (
        "canvas-chart",
        "A chart drawn on a canvas",
        include_str!("../tests/demos/canvas-chart.html"),
    ),
    (
        "svg-chart",
        "The same chart in SVG",
        include_str!("../tests/demos/svg-chart.html"),
    ),
    (
        "svg-icons",
        "Icons in SVG, inline and as images",
        include_str!("../tests/demos/svg-icons.html"),
    ),
    (
        "photo-grid",
        "A grid of photos: JPEG, PNG, WebP and GIF",
        include_str!("../tests/demos/photo-grid.html"),
    ),
    (
        "colour-fade",
        "A colour fade, a CSS animation",
        include_str!("../tests/demos/colour-fade.html"),
    ),
    (
        "spinner",
        "A spinner, a CSS transform animated",
        include_str!("../tests/demos/spinner.html"),
    ),
    (
        "particles",
        "Particles, a script drawing each frame",
        include_str!("../tests/demos/particles.html"),
    ),
    (
        "mandelbrot",
        "The Mandelbrot set, drawn by workers",
        include_str!("../tests/demos/mandelbrot.html"),
    ),
    (
        "scripts",
        "Scripts changing the page",
        include_str!("../tests/demos/scripts.html"),
    ),
];

/// The files the demonstrations' images are, by their paths there.
const DEMO_FILES: &[(&str, &[u8])] = &[
    (
        "photos/bands-1.gif",
        include_bytes!("../tests/demos/photos/bands-1.gif"),
    ),
    (
        "photos/bands-2.gif",
        include_bytes!("../tests/demos/photos/bands-2.gif"),
    ),
    (
        "photos/hills-1.jpg",
        include_bytes!("../tests/demos/photos/hills-1.jpg"),
    ),
    (
        "photos/hills-2.jpg",
        include_bytes!("../tests/demos/photos/hills-2.jpg"),
    ),
    (
        "photos/hills-3.jpg",
        include_bytes!("../tests/demos/photos/hills-3.jpg"),
    ),
    (
        "photos/hills-4.webp",
        include_bytes!("../tests/demos/photos/hills-4.webp"),
    ),
    (
        "photos/hills-5.webp",
        include_bytes!("../tests/demos/photos/hills-5.webp"),
    ),
    (
        "photos/hills-6.webp",
        include_bytes!("../tests/demos/photos/hills-6.webp"),
    ),
    (
        "photos/spinner.gif",
        include_bytes!("../tests/demos/photos/spinner.gif"),
    ),
    (
        "photos/valley-1.png",
        include_bytes!("../tests/demos/photos/valley-1.png"),
    ),
    (
        "photos/valley-2.png",
        include_bytes!("../tests/demos/photos/valley-2.png"),
    ),
    (
        "photos/valley-3.png",
        include_bytes!("../tests/demos/photos/valley-3.png"),
    ),
    (
        "icons/arrow-left.svg",
        include_bytes!("../tests/demos/icons/arrow-left.svg"),
    ),
    (
        "icons/arrow-right.svg",
        include_bytes!("../tests/demos/icons/arrow-right.svg"),
    ),
    (
        "icons/bell.svg",
        include_bytes!("../tests/demos/icons/bell.svg"),
    ),
    (
        "icons/bookmark.svg",
        include_bytes!("../tests/demos/icons/bookmark.svg"),
    ),
    (
        "icons/calendar.svg",
        include_bytes!("../tests/demos/icons/calendar.svg"),
    ),
    (
        "icons/chat.svg",
        include_bytes!("../tests/demos/icons/chat.svg"),
    ),
    (
        "icons/check.svg",
        include_bytes!("../tests/demos/icons/check.svg"),
    ),
    (
        "icons/clock.svg",
        include_bytes!("../tests/demos/icons/clock.svg"),
    ),
    (
        "icons/close.svg",
        include_bytes!("../tests/demos/icons/close.svg"),
    ),
    (
        "icons/cloud.svg",
        include_bytes!("../tests/demos/icons/cloud.svg"),
    ),
    (
        "icons/dot.svg",
        include_bytes!("../tests/demos/icons/dot.svg"),
    ),
    (
        "icons/download.svg",
        include_bytes!("../tests/demos/icons/download.svg"),
    ),
    (
        "icons/heart.svg",
        include_bytes!("../tests/demos/icons/heart.svg"),
    ),
    (
        "icons/home.svg",
        include_bytes!("../tests/demos/icons/home.svg"),
    ),
    (
        "icons/lock.svg",
        include_bytes!("../tests/demos/icons/lock.svg"),
    ),
    (
        "icons/mail.svg",
        include_bytes!("../tests/demos/icons/mail.svg"),
    ),
    (
        "icons/menu.svg",
        include_bytes!("../tests/demos/icons/menu.svg"),
    ),
    (
        "icons/minus.svg",
        include_bytes!("../tests/demos/icons/minus.svg"),
    ),
    (
        "icons/pause.svg",
        include_bytes!("../tests/demos/icons/pause.svg"),
    ),
    (
        "icons/pin.svg",
        include_bytes!("../tests/demos/icons/pin.svg"),
    ),
    (
        "icons/play.svg",
        include_bytes!("../tests/demos/icons/play.svg"),
    ),
    (
        "icons/plus.svg",
        include_bytes!("../tests/demos/icons/plus.svg"),
    ),
    (
        "icons/search.svg",
        include_bytes!("../tests/demos/icons/search.svg"),
    ),
    (
        "icons/settings.svg",
        include_bytes!("../tests/demos/icons/settings.svg"),
    ),
    (
        "icons/star.svg",
        include_bytes!("../tests/demos/icons/star.svg"),
    ),
    (
        "icons/stop.svg",
        include_bytes!("../tests/demos/icons/stop.svg"),
    ),
    (
        "icons/sun.svg",
        include_bytes!("../tests/demos/icons/sun.svg"),
    ),
    (
        "icons/tile.svg",
        include_bytes!("../tests/demos/icons/tile.svg"),
    ),
    (
        "icons/user.svg",
        include_bytes!("../tests/demos/icons/user.svg"),
    ),
    (
        "icons/warning.svg",
        include_bytes!("../tests/demos/icons/warning.svg"),
    ),
];

/// The markup of the demonstration `name`, its images' paths turned
/// into `data:` URLs: its URL, under `about:`, has an opaque path that
/// nothing resolves against.
pub(crate) fn demo(name: &str) -> Option<String> {
    let (_, _, markup) = DEMOS.iter().find(|(at, _, _)| *at == name)?;
    let mut markup = (*markup).to_owned();
    for (path, bytes) in DEMO_FILES {
        let essence = match path.rsplit('.').next() {
            Some("gif") => "image/gif",
            Some("jpg") => "image/jpeg",
            Some("png") => "image/png",
            Some("webp") => "image/webp",
            _ => "image/svg+xml",
        };
        let url = format!(
            "data:{essence};base64,{}",
            crate::network_log::base64(bytes)
        );
        for quote in ['"', '\''] {
            markup = markup.replace(
                &format!("src={quote}{path}{quote}"),
                &format!("src={quote}{url}{quote}"),
            );
        }
    }
    Some(markup)
}

/// The style HTML lets the user agent add to a text document: lines
/// wrap, so a long one can be read.
const TEXT_STYLE: &str = "pre { white-space: pre-wrap }";

/// The page shown, under `url`, when its navigation failed with `error`.
pub(crate) fn error(url: &Url, error: &LoadError) -> Document {
    let place = place(url);
    let (heading, explanation) = match error {
        LoadError::Network(error) => network_error(url, &place, error),
        LoadError::Lost => (
            format!("Can't load {place}"),
            "Something went wrong in the browser while loading this page.".to_owned(),
        ),
        LoadError::Framed => (
            "This page refused to be shown in a frame".to_owned(),
            format!("{place} does not allow this page to show it in a frame."),
        ),
    };
    let mut paragraphs = vec![
        paragraph("", explanation),
        paragraph("detail", url.as_str().to_owned()),
        paragraph("detail", format!("The error: {error}.")),
    ];
    if retries(error) {
        paragraphs.push(try_again());
    }
    page(&heading, &heading, paragraphs)
}

/// Whether trying `error`'s load again may help: a network that failed
/// on the way, not a refusal that would come again.
fn retries(error: &LoadError) -> bool {
    match error {
        LoadError::Lost => true,
        LoadError::Framed => false,
        LoadError::Network(error) => matches!(
            error,
            NetworkError::Resolve(_)
                | NetworkError::Connect(_)
                | NetworkError::Truncated
                | NetworkError::Io(_)
                | NetworkError::Timeout
                | NetworkError::Aborted
        ),
    }
}

/// The "Try again" button of an error page.
fn try_again() -> Element {
    Element::new("p").push(
        Element::new("a")
            .attr("class", "button")
            .attr("href", RELOAD)
            .text("Try again"),
    )
}

/// The heading and the explanation for a network error.
fn network_error(url: &Url, place: &str, error: &NetworkError) -> (String, String) {
    let reach = format!("Can't reach {place}");
    match error {
        NetworkError::BadScheme(_) if url.scheme() == "about" => (
            format!("No page at {}", url.as_str()),
            "Mirel Browser has no page by that name.".to_owned(),
        ),
        NetworkError::BadScheme(scheme) => (
            format!("Can't open {scheme}: addresses"),
            format!("This version of Mirel Browser cannot open {scheme}: addresses."),
        ),
        NetworkError::BadPort(port) => (
            reach,
            format!(
                "Port {port} is one browsers never connect to, so that a web page cannot \
                 use them to reach the other services that listen there."
            ),
        ),
        NetworkError::AddressSpace { .. }
        | NetworkError::TargetAddressSpace { .. }
        | NetworkError::MixedContent => (
            reach,
            "The page that asked for this one may not reach it.".to_owned(),
        ),
        NetworkError::Resolve(_) => (
            format!("Can't find {place}"),
            format!(
                "The name {place} did not resolve to an address. Check that it is spelled right."
            ),
        ),
        NetworkError::Connect(_) => (reach, format!("No connection could be made to {place}.")),
        NetworkError::Tls(failure) => (
            format!("Can't connect securely to {place}"),
            format!(
                "{} The connection would not be private, and there is no way past this.",
                tls_failure(failure)
            ),
        ),
        NetworkError::Malformed(_) | NetworkError::UnaskedUpgrade | NetworkError::Http2(_) => (
            reach,
            format!("{place} sent a response that breaks the rules of HTTP."),
        ),
        NetworkError::Truncated | NetworkError::Io(_) => (
            reach,
            "The connection failed before the page had arrived.".to_owned(),
        ),
        NetworkError::HeadersTooLarge | NetworkError::BodyTooLarge => (
            reach,
            "The response is larger than this browser takes.".to_owned(),
        ),
        NetworkError::ContentCoding => (
            reach,
            "The page arrived compressed, and would not decompress.".to_owned(),
        ),
        NetworkError::Integrity => (
            reach,
            "What arrived is not what the page said it would be.".to_owned(),
        ),
        NetworkError::DataUrl => (
            "Can't open this data: address".to_owned(),
            "It is not a data: address that can be read.".to_owned(),
        ),
        NetworkError::BlobUrl => (
            "Can't open this blob: address".to_owned(),
            "The page that made it has let it go, or it is not this page's to open.".to_owned(),
        ),
        NetworkError::File(_) => (
            "Can't open this file".to_owned(),
            "There is no file there that can be read.".to_owned(),
        ),
        NetworkError::Timeout => (reach, format!("{place} took too long to answer.")),
        NetworkError::RedirectLimit => (reach, "The page redirected too many times.".to_owned()),
        NetworkError::BadRedirect => (
            reach,
            "The page redirected to somewhere a redirect may not go.".to_owned(),
        ),
        NetworkError::Aborted => (reach, "The load was stopped.".to_owned()),
        NetworkError::NotCached => (
            reach,
            "It was asked for from the cache alone, which does not have it.".to_owned(),
        ),
        // Never shown: the page stays (M34.1).
        NetworkError::Moved => (reach, format!("{place} is shown by another renderer.")),
        NetworkError::Csp(_) => (
            reach,
            "The page's Content-Security-Policy does not allow it.".to_owned(),
        ),
        NetworkError::Cors(_)
        | NetworkError::CrossOriginResourcePolicy
        | NetworkError::Redirected
        | NetworkError::Refused(_) => (
            reach,
            "The site does not let the page that asked for it read it.".to_owned(),
        ),
    }
}

/// What is wrong with a certificate, in a sentence.
fn tls_failure(failure: &TlsFailure) -> String {
    match failure {
        TlsFailure::Expired => "The site's certificate has expired.".to_owned(),
        TlsFailure::NotYetValid => {
            "The site's certificate is not valid yet; this computer's clock may be wrong."
                .to_owned()
        }
        TlsFailure::UnknownIssuer => {
            "The site's certificate was not issued by an authority this browser trusts.".to_owned()
        }
        TlsFailure::WrongName => "The site's certificate is for another name.".to_owned(),
        TlsFailure::Other(_) => "The secure connection could not be made.".to_owned(),
    }
}

/// The page shown, under `url`, for a response with an error status
/// and nothing in its body: the status, as Chromium shows it.
pub(crate) fn status(url: &Url, status: u16, message: &[u8]) -> Document {
    let reason = String::from_utf8_lossy(message);
    let line = match reason.trim() {
        "" => format!("HTTP {status}"),
        reason => format!("HTTP {status} {reason}"),
    };
    page(
        &format!("{} — {line}", place(url)),
        &line,
        vec![
            paragraph(
                "",
                format!(
                    "{} answered with this status, and sent nothing to show.",
                    place(url)
                ),
            ),
            paragraph("detail", url.as_str().to_owned()),
        ],
    )
}

/// The page shown, under `url`, for an XML document that is not well
/// formed (M32): the parser's first error, in the reference browser's
/// words.
pub(crate) fn xml_error(url: &Url, error: &str) -> Document {
    page(
        &place(url),
        "This page contains the following errors:",
        vec![paragraph("detail", error.to_owned())],
    )
}

/// The page shown, under `url`, for a response of a type this version
/// cannot show yet: an image, audio or video.
pub(crate) fn unshowable(url: &Url, essence: &str) -> Document {
    page(
        &format!("Can't show {}", place(url)),
        "Can't show this yet",
        vec![
            paragraph(
                "",
                format!(
                    "This is a {essence} file, which this version of Mirel Browser \
                     cannot show yet."
                ),
            ),
            paragraph("detail", url.as_str().to_owned()),
        ],
    )
}

/// The page shown, under `url`, in place of a document a form's POST
/// made, on a reload or a return to it (M26.9, G57): the reference
/// browser asks before it sends the form again; this says why it was not.
pub(crate) fn resubmission(url: &Url) -> Document {
    page(
        "Confirm Form Resubmission",
        "Confirm Form Resubmission",
        vec![
            paragraph(
                "",
                "This page was made from information sent in a form. Sending it again \
                 could repeat what it did, such as a purchase, so it was not sent again."
                    .to_owned(),
            ),
            paragraph("detail", url.as_str().to_owned()),
        ],
    )
}

/// The page shown, by the browser, in place of one whose renderer
/// stopped (M34.4, D34), under `url` when it had one: `why` it stopped,
/// and the file a dump of it was written to, if one was, for the user to
/// share if they choose. A reload brings the page back in a new
/// renderer, as does its "Try again" when it has one (M37).
pub(crate) fn stopped(url: Option<&Url>, why: &str, dump: Option<&str>, retry: bool) -> Document {
    let mut paragraphs = vec![paragraph(
        "",
        "The process that showed this page stopped.".to_owned(),
    )];
    if let Some(url) = url {
        paragraphs.push(paragraph("detail", url.as_str().to_owned()));
    }
    paragraphs.push(paragraph("detail", format!("Why: {why}.")));
    if let Some(dump) = dump {
        paragraphs.push(paragraph(
            "detail",
            format!("A record of what it was doing is in {dump}. Nothing was sent anywhere."),
        ));
    }
    if retry {
        paragraphs.push(try_again());
    }
    page("Page stopped", "This page stopped", paragraphs)
}

/// The address of a mixed form page's "Send anyway" (M33.3), which the
/// engine follows only from that page.
pub(crate) const SEND_FORM: &str = "about:mirel-send-form";

/// And of its "Go back".
pub(crate) const GO_BACK: &str = "about:mirel-go-back";

/// The page shown, under `url`, in place of a form's submission from a
/// secure document to `url`, which is not (M33.3): the reference
/// browser's warning, with its "Send anyway" and its "Go back".
pub(crate) fn mixed_form(url: &Url) -> Document {
    page(
        "Form Not Secure",
        "This form is not secure",
        vec![
            paragraph(
                "",
                "What this form holds would be sent over a connection that is not \
                 encrypted, where others could read or change it. It was not sent."
                    .to_owned(),
            ),
            paragraph("detail", url.as_str().to_owned()),
            Element::new("p")
                .push(
                    Element::new("a")
                        .attr("href", SEND_FORM)
                        .text("Send anyway"),
                )
                .text(" ")
                .push(Element::new("a").attr("href", GO_BACK).text("Go back")),
        ],
    )
}

/// A text document, as HTML's "load a text document" makes one: one
/// `<pre>` holding `text`, with the style HTML lets the user agent add.
/// The text is what an HTML parser in its PLAINTEXT state would put in
/// the `<pre>`: each line break as a line feed, each NUL replaced.
pub(crate) fn text(text: &str) -> Document {
    let text = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\0', "\u{FFFD}");
    let html = Element::new("html")
        .push(Element::new("head").push(Element::new("style").text(TEXT_STYLE)))
        .push(Element::new("body").push(Element::new("pre").text(text)));
    Document::from_node(&Node::document(vec![html.into()]))
}

/// Where a URL leads, for a sentence: its host, or else its scheme.
fn place(url: &Url) -> String {
    match url.host() {
        Some(host) if !host.to_string().is_empty() => host.to_string(),
        _ => match url.scheme() {
            "file" => "this file".to_owned(),
            scheme => format!("this {scheme}: address"),
        },
    }
}

/// A paragraph of `class` (none when empty) holding `text`.
fn paragraph(class: &str, text: String) -> Element {
    let p = Element::new("p");
    let p = if class.is_empty() {
        p
    } else {
        p.attr("class", class)
    };
    p.text(text)
}

/// A page of the browser's own: `title`, a heading, and paragraphs.
fn page(title: &str, heading: &str, paragraphs: Vec<Element>) -> Document {
    let head = Element::new("head")
        .push(Element::new("title").text(title))
        .push(Element::new("style").text(STYLE));
    let body = Element::new("body")
        .push(Element::new("h1").text(heading))
        .push_children(paragraphs.into_iter().map(Node::from));
    let html = Element::new("html").push(head).push(body);
    Document::from_node(&Node::document(vec![html.into()]))
}
