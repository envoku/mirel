//! Navigation, session history and document replacement.
use super::*;

impl Engine {
    /// Shows `shown` in place of the document shown, which it returns:
    /// the frame and the glyph cache start over, and the scroll
    /// animation's clock.
    pub(super) fn show(&mut self, shown: Shown) -> Shown {
        let left = std::mem::replace(&mut self.shown, shown);
        self.shown.scripts.ensure_lane(&self.lane);
        self.sweep_left.add(left.scripts.sweep());
        // The tab knows the frame's document's origin, and its ports are
        // the tab's (M33.2).
        let mut tree = frames::lock(&self.frame.tree);
        tree.set_document(
            self.frame.id,
            self.shown.page.origin().clone(),
            self.shown.page.sandbox(),
        );
        let router = tree.router();
        drop(tree);
        self.shown.scripts.use_router(router);
        // A document shown again from the cache has its frames already
        // (M33.2); a new one's are made after it is shown.
        if !self.shown.frames.is_empty() {
            self.sync_frame_children();
        }
        let origin = self.time_origin();
        self.shown.scripts.set_time_origin(origin);
        self.backend.clear_glyph_cache();
        self.backend.forget_frame();
        self.animation_clock = None;
        self.events.clear();
        self.changed = true;
        left
    }

    /// Leaves `left`, the document of document state `state`: its
    /// fetches are aborted, and the back-forward cache keeps it if it is
    /// salvageable — no fetch was aborted for it, now or by a stop — and
    /// an entry still has its state. Its realm goes with it, its garbage
    /// collected, unless the realm died (M24).
    pub(super) fn leave(&mut self, mut left: Shown, state: StateId) {
        let aborted = self.network.cancel(left.page.id(), None);
        let decoding = self.decoder.busy(left.page.id());
        self.decoder.forget(left.page.id());
        // A frame's history keeps no document, and a document is kept
        // with its frames only when they loaded (M33.2).
        let kept = left.salvageable
            && !aborted
            && !decoding
            && !left.initial
            && left.parsing.is_none()
            && left.scripts.keepable()
            && !self.frame.is_frame()
            && left.frames.values().all(frames::Frame::settled)
            // The browser's own pages are made again (M37): their scripts
            // run whatever the setting the page coming back has.
            && !left.page.url().is_some_and(internal::is_internal);
        self.unload(&mut left, kept);
        // A frame's document left goes: a script holding its window
        // finds the frame's next document through it (G90 phase 3).
        if !kept && self.frame.is_frame() {
            // Its initial blank's window, whose state a script set is not
            // kept for a document of its origin (HTML reuses that
            // `Window`): counted for the sweep.
            let blank = left.initial && left.page.origin() == self.shown.page.origin();
            left.scripts.navigated(blank);
            self.sweep_left.blank_window_state_lost += left.scripts.sweep().blank_window_state_lost;
        }
        if kept {
            left.scripts.collect();
            // Its decoded images go, decoded again if it is shown, and
            // what it holds then is what the cache counts (M35.5).
            left.images.let_go_of_pixels();
            let bytes = left.memory().total();
            // What the cache lets go is dropped here.
            drop(self.history.keep(state, Box::new(left), bytes));
        } else {
            self.network.set_partition(left.page.id(), None);
            self.network.set_csp(left.page.id(), None);
            self.network.set_referrer_policy(left.page.id(), None);
            self.network.set_local_network(left.page.id(), None);
        }
    }

    /// HTML's "unload a document" for `left`, a document no longer shown
    /// (M26): `pagehide`, saying whether the cache keeps it, and `unload`
    /// if not; what it writes to its console as it goes reaches the
    /// engine's.
    pub(super) fn unload(&mut self, left: &mut Shown, kept: bool) {
        // Its frames' documents first, as HTML unloads a document's
        // descendants (M33.2); they stop with it.
        for frame in left.frames.values_mut() {
            frame.engine.unload_shown(kept);
            if !kept {
                frame.engine.stop();
            }
            self.departed.extend(frame.engine.take_console());
        }
        // What the engine said to a document whose scripts do not run
        // is the tab's too (M33.2: a sandboxed one's).
        if !self.scripting || left.made || left.page.sandbox().has(sandbox::Sandbox::SCRIPTS) {
            let lines = left.scripts.take_console();
            let lines = self.frame_lines(lines, left.page.url());
            self.departed.extend(lines);
            return;
        }
        // A document being unloaded asks nothing (D43).
        let mut window = self.window_env();
        window.asker = None;
        let ready = if left.lifecycle.loaded {
            scripts::ReadyState::Complete
        } else {
            scripts::ReadyState::Interactive
        };
        left.fire(
            &mut self.network,
            window.clone(),
            ready,
            js::Target::Window,
            js::EventInit::new("PageTransitionEvent", "pagehide")
                .with("bubbles", js::Field::Bool(true))
                .with("cancelable", js::Field::Bool(true))
                .with("persisted", js::Field::Bool(kept)),
        );
        if !kept {
            left.fire(
                &mut self.network,
                window,
                ready,
                js::Target::Window,
                js::EventInit::new("Event", "unload"),
            );
        }
        left.document.take_changes();
        let lines = left.scripts.take_console();
        let lines = self.frame_lines(lines, left.page.url());
        self.departed.extend(lines);
    }

    pub(super) fn new_page_id(&mut self) -> PageId {
        let id = self.next_page;
        self.next_page += 1;
        id
    }

    /// Navigates to `url`, as the user asks with the address field or
    /// the command line (docs/design/navigation.md, "Navigating"): HTML's
    /// navigate, with no source document. The new entry replaces the
    /// current one when `url` is the current entry's URL, or the
    /// document shown is the initial `about:blank`; otherwise it is
    /// pushed after it. The document is fetched on a thread of its own,
    /// in place of any navigation under way, which is aborted; the page
    /// shown stays until the new document has arrived and so have the
    /// stylesheets the parser met before its `<body>`, or they have
    /// failed. [`Engine::poll_network`] takes the results, and
    /// [`Engine::load_state`] says where the navigation stands.
    pub fn navigate(&mut self, url: Url) {
        self.navigate_replacing(url, false, None);
    }

    /// [`Engine::navigate`], the new entry in the current one's place when
    /// `replace`, as `location.replace` asks (M25), started by the
    /// document `source` names, if any, rather than by the user (M27).
    pub(super) fn navigate_replacing(
        &mut self,
        url: Url,
        replace: bool,
        source: Option<NavigationSource>,
    ) {
        let current = self.history.current().url.clone();
        let handling = if replace || self.shown.initial || current.as_ref() == Some(&url) {
            Handling::Replace
        } else {
            Handling::Push
        };
        // A URL that differs from the current entry's only in having a
        // fragment is a navigation to that fragment, unless the page
        // shown is an error page, which no fragment could name a part
        // of: there the user wants the URL tried again.
        let same_document = url.fragment().is_some()
            && self.shown.failure.is_none()
            && current
                .as_ref()
                .is_some_and(|current| current.without_fragment() == url.without_fragment());
        if same_document {
            self.navigate_to_fragment(url, handling, None);
        } else {
            self.start_navigation_with(url, handling, None, source);
        }
    }

    /// The document shown, as the source of a navigation it starts (M27):
    /// by the user's activation of one of its links or controls, or not.
    pub(super) fn navigation_source(&self, activated: bool) -> NavigationSource {
        NavigationSource {
            origin: self.shown.page.origin().clone(),
            activated,
            csp: Some(self.shown.page.policies().clone()),
            form: false,
            referrer: self.shown.page.url().cloned(),
            referrer_policy: self.shown.page.referrer_policy(&self.shown.document),
        }
    }

    /// `source` as element `element`'s `referrerpolicy` and `rel` have it
    /// (M33.3): a link's own policy, and no referrer for `noreferrer`.
    fn element_referrer(&self, mut source: NavigationSource, element: NodeId) -> NavigationSource {
        let document = &self.shown.document;
        if let Some(policy) = document
            .attr(element, "referrerpolicy")
            .and_then(net::ReferrerPolicy::parse)
        {
            source.referrer_policy = policy;
        }
        if loader::has_token(document.attr(element, "rel"), "noreferrer") {
            source.referrer = None;
        }
        source
    }

    /// Whether the shown document's `form-action` lets a form be
    /// submitted to `url` (M33.1): its violations on the console.
    pub(crate) fn form_action_allows(&mut self, url: &Url) -> bool {
        let violations = self
            .shown
            .page
            .csp(&self.shown.document)
            .form_action_violations((url, url), 0);
        let allowed = net::csp::enforced(violations.clone()).is_ok();
        let Shown {
            scripts,
            page,
            document,
            ..
        } = &mut self.shown;
        scripts.report_violations(page, document, violations, (None, 0));
        allowed
    }

    /// HTML's "navigate to a fragment": a new entry for `url`, pushed or
    /// put in the current one's place, with the current entry's document
    /// state, so the document stays and only its URL changes; it scrolls
    /// to the fragment at once, as laid out now, as the reference browser
    /// does, and again at the next frame. Nothing is fetched, and a
    /// navigation under way goes on, unless it fetches the current
    /// entry's document again for a reload or a traversal, which the
    /// new entry would leave without a place.
    ///
    /// The new entry's state is null: `popstate` is fired with it, and
    /// `hashchange` is queued when the fragment changed (HTML's "update
    /// document for history step application"). A script's navigation,
    /// `scripted` with the scroll position it left, was scrolled to and
    /// told in `popstate` by its scripts' host and bindings as it
    /// happened.
    pub(super) fn navigate_to_fragment(
        &mut self,
        url: Url,
        handling: Handling,
        scripted: Option<f32>,
    ) {
        self.cancel_same_document_navigation();
        let old = self.history.current().clone();
        self.history.current_mut().scroll = scripted.unwrap_or(self.shown.scroll_target);
        if handling == Handling::Push {
            self.history.push(Some(url.clone()), old.state);
        } else {
            self.history.replace(Some(url.clone()), old.state);
        }
        self.history.current_mut().manual = old.manual;
        let fragment = url.fragment().unwrap_or_default().to_owned();
        self.shown.page.set_url(url.clone());
        if scripted.is_none() {
            // The part indicated takes the focus when it can, else the
            // viewport does; and it is the sequential focus navigation
            // starting point either way (HTML's "scroll to the fragment",
            // gap batch H).
            if let Some(Indicated::Element(node)) = indicated_part(&self.shown.document, &fragment)
            {
                self.cached_styles();
                let styles = self.shown.styled.as_ref().map(|styled| &styled.styles);
                let takes = focus::focus_area(&self.shown.document, styles, node);
                self.focus(takes.then_some(node), false, false);
                self.shown.document.set_starting_point(node);
            }
            // An element indicated in the document shown is scrolled to
            // as its containers' `scroll-behavior` says (HTML's "scroll to
            // the fragment"), its scroll ending with `scrollend`.
            match indicated_part(&self.shown.document, &fragment) {
                Some(Indicated::Element(node)) if self.shown.layout.is_some() => {
                    self.goal = None;
                    self.reveal(node, Reveal::Fragment(true));
                }
                _ => {
                    self.goal = Some(ScrollGoal::Fragment(fragment));
                    self.scroll_now();
                }
            }
        }
        self.changed = true;
        self.update_target();
        if scripted.is_none() {
            self.pop_state(None);
        }
        self.queue_hashchange(old.url.as_ref(), Some(&url));
    }

    /// Follows `link`, a click on it having activated it (HTML's "follow
    /// the hyperlink", docs/design/navigation.md, "Links"): its `href`
    /// is parsed again as it now stands, and the page navigates to it,
    /// as [`Engine::navigate`] does, unless the link's document is no
    /// longer shown or the element has left it (HTML's "cannot
    /// navigate"), or the page may not navigate to that URL:
    ///
    /// - `http:`, `https:` and `about:blank` from any page;
    /// - `file:` only from a `file:` page;
    /// - other `about:` pages only from a page the browser made;
    /// - `data:` from no page, as the browsers refuse it;
    /// - `javascript:` runs its script in the document shown, with
    ///   scripting on (M24), and does nothing otherwise;
    /// - any other scheme would go to another program, which this
    ///   version cannot do.
    ///
    /// A refusal leaves a notice saying why, but for `javascript:`.
    pub fn follow_link(&mut self, link: &Link) {
        // A link to be saved (M37).
        if self.download_link(link.node) {
            return;
        }
        // A link clicked with Ctrl (Cmd on macOS) opens in a new tab,
        // behind this one, or shown with Shift (M37).
        if self.modifiers.ctrl || self.modifiers.meta {
            if let Some(url) = self.link_url(link) {
                let show = self.modifiers.shift;
                self.open_tab(url, show, false);
            }
            return;
        }
        let document = &self.shown.document;
        if link.page != self.shown.page.id() || !connected(document, link.node) {
            return;
        }
        let Some(href) = document.attr(link.node, "href") else {
            return;
        };
        let Some(url) = self.shown.page.resolve(document, href) else {
            return;
        };
        if url.scheme() == "javascript" {
            if self.scripts_run() {
                self.run_javascript_url(&url);
            }
            return;
        }
        let scheme = self.shown.page.url().map(Url::scheme);
        match refusal(&url, scheme, self.shown.made, self.frame.depth > 0) {
            Some(why) => self.notice = Some(why),
            None => {
                let source = self.navigation_source(true);
                let source = self.element_referrer(source, link.node);
                // Another frame named by its target (M33.2).
                let target = frames::element_target(&self.shown.document, link.node);
                match self.other_navigable(&target, &url, true) {
                    Ok(frames::Chosen::Frame(frame)) => {
                        self.navigate_other(frame, url, false, None, source.origin);
                    }
                    Ok(frames::Chosen::Here) => self.navigate_replacing(url, false, Some(source)),
                    Ok(frames::Chosen::NewTab) => self.open_tab(url, true, false),
                    Err(line) => self.shown.scripts.say(js::ConsoleLevel::Error, line),
                }
            }
        }
    }

    /// Starts the navigation the shown document's scripts asked for
    /// (`location`, M25.4), as a followed link's is, with HTML's handling:
    /// in the current entry's place for `replace`, and while the document
    /// has not loaded completely; a reload fetches it again.
    pub(super) fn script_navigation(&mut self, navigation: scripts::ScriptNavigation) {
        let Some(url) = navigation.url.filter(|_| !navigation.reload) else {
            self.reload();
            return;
        };
        if url.scheme() == "javascript" {
            self.run_javascript_url(&url);
            return;
        }
        let scheme = self.shown.page.url().map(Url::scheme);
        match refusal(&url, scheme, self.shown.made, self.frame.depth > 0) {
            Some(why) => self.notice = Some(why),
            // A followed link navigates as a click on it does (M26), and
            // a submitted form, with its body (M26.9); a script's is no
            // activation by the user (M27); its target may be another
            // frame (M33.2).
            None if navigation.form && !self.form_action_allows(&url) => {}
            None if navigation.link => {
                let mut source = NavigationSource {
                    form: navigation.form,
                    ..self.navigation_source(false)
                };
                if let Some(element) = navigation.element {
                    source = self.element_referrer(source, element);
                }
                // A link to be saved, and one a click with Ctrl activated,
                // which opens in a new tab (M37), as the engine's own
                // activation does.
                if let Some(element) = navigation.element
                    && !navigation.form
                    && self.download_link(element)
                {
                    return;
                }
                let modified = self.modifiers.ctrl || self.modifiers.meta;
                if navigation.element.is_some() && !navigation.form && modified {
                    let show = self.modifiers.shift;
                    self.open_tab(url, show, false);
                    return;
                }
                match self.other_navigable(&navigation.target, &url, false) {
                    Ok(frames::Chosen::Frame(frame)) => {
                        self.navigate_other(frame, url, false, navigation.post, source.origin);
                    }
                    Ok(frames::Chosen::Here) if navigation.form => {
                        self.submit_to(url, navigation.post, source);
                    }
                    Ok(frames::Chosen::Here) => self.navigate_with(url, navigation.post, source),
                    // A new tab by the user's activation alone (M37); a form
                    // posted to one is posted here (a gap).
                    Ok(frames::Chosen::NewTab) if navigation.post.is_some() => {
                        self.submit_to(url, navigation.post, source);
                    }
                    Ok(frames::Chosen::NewTab) => {
                        let now = self.now();
                        if frames::lock(&self.frame.tree).consume_activation(now) {
                            self.open_tab(url, true, false);
                        } else {
                            self.notice = Some(POPUP_BLOCKED.to_owned());
                        }
                    }
                    Err(line) => self.shown.scripts.say(js::ConsoleLevel::Error, line),
                }
            }
            None => {
                let replace = navigation.replace || self.load_state != LoadState::Loaded;
                let source = self.navigation_source(false);
                self.navigate_replacing(url, replace, Some(source));
            }
        }
    }

    /// Starts the navigation the scripts of the document on its way asked
    /// for: in place of the navigation that brought it, with its handling,
    /// so that a page that sends its reader on by script leaves one entry.
    /// Its `javascript:` URLs and reloads wait for it to be shown: they do
    /// nothing. A form it submits goes with its body, held to its
    /// `form-action`; one that would leave a secure document for `http:`
    /// is not sent, the warning page needing a document shown (M33.8).
    pub(super) fn incoming_navigation(&mut self, navigation: scripts::ScriptNavigation) {
        let Some(url) = navigation.url.filter(|_| !navigation.reload) else {
            return;
        };
        // A link or a script of the document on its way to a fragment of
        // its own URL: HTML's "navigate to a fragment" in it, not a new
        // navigation in its place (which would bring it again and again).
        // Its URL is the new one, its entry's once shown, where it is
        // scrolled to the fragment, and `hashchange` is queued at its
        // window.
        let now = self.now();
        if url.fragment().is_some()
            && navigation.post.is_none()
            && !navigation.form
            && let Some(Navigation {
                incoming: Incoming::Parsing { page, parsing, .. },
                ..
            }) = &mut self.navigation
            && let Some(old) = page.url().cloned()
            && old.without_fragment() == url.without_fragment()
        {
            page.set_url(url.clone());
            if old.fragment() != url.fragment() {
                let event = js::EventInit::new("HashChangeEvent", "hashchange")
                    .with("oldURL", js::Field::String(old.to_string()))
                    .with("newURL", js::Field::String(url.to_string()));
                parsing.scripts.post(
                    now,
                    js::Task::Dispatch {
                        target: js::Target::Window,
                        event,
                    },
                );
            }
            return;
        }
        let Some(current) = &self.navigation else {
            return;
        };
        let handling = current.handling;
        let source = current.url.scheme().to_owned();
        // The document on its way runs it, in a task of its own.
        if url.scheme() == "javascript" {
            if let Some(Navigation {
                incoming: Incoming::Parsing { parsing, .. },
                ..
            }) = &mut self.navigation
            {
                parsing.scripts.queue_javascript_url(url);
            }
            return;
        }
        let from = NavigationSource {
            origin: current.url.origin(),
            activated: false,
            csp: None,
            form: navigation.form,
            referrer: None,
            referrer_policy: net::ReferrerPolicy::default(),
        };
        if navigation.form
            && let Some(Navigation {
                incoming: Incoming::Parsing { page, document, .. },
                ..
            }) = &mut self.navigation
        {
            let refused =
                net::csp::enforced(page.csp(document).form_action_violations((&url, &url), 0))
                    .is_err();
            let mixed = page.is_secure_context() && !url.is_potentially_trustworthy();
            if refused || mixed {
                return;
            }
        }
        // A link or form of the document on its way may name another
        // frame (M33.2), chosen as that document would.
        if navigation.link
            && refusal(&url, Some(&source), false, false).is_none()
            && let Some(Navigation {
                incoming: Incoming::Parsing { page, .. },
                ..
            }) = &self.navigation
        {
            let origin = page.origin().clone();
            let at = page.url().cloned();
            match self.navigable_for(page, &navigation.target, &url, false) {
                Ok(frames::Chosen::Frame(frame)) => {
                    self.navigate_other(frame, url, false, navigation.post, origin);
                    return;
                }
                // A page on its way opens no tab: no user activated it.
                Ok(frames::Chosen::NewTab) => {
                    self.notice = Some(POPUP_BLOCKED.to_owned());
                    return;
                }
                Ok(frames::Chosen::Here) => {}
                Err(line) => {
                    let entry = ConsoleEntry::of(
                        scripts::ConsoleSource::Engine,
                        js::ConsoleLevel::Error,
                        line,
                    );
                    let lines = self.frame_lines(vec![entry], at.as_ref());
                    self.departed.extend(lines);
                    return;
                }
            }
        }
        match refusal(&url, Some(&source), false, false) {
            Some(why) => self.notice = Some(why),
            None => self.start_navigation_with(url, handling, navigation.post, Some(from)),
        }
    }

    /// Runs a `javascript:` URL in the document shown (HTML section 7.4,
    /// "evaluate a javascript: URL"): what follows the scheme,
    /// percent-decoded as UTF-8, run as a classic script with a budget of
    /// its own, its errors naming the document. A string it ends with
    /// would replace the document, which waits for M26.6.
    pub(super) fn run_javascript_url(&mut self, url: &Url) {
        // A sandboxed document runs none (M33.2).
        if self.shown.page.sandbox().has(sandbox::Sandbox::SCRIPTS) {
            return;
        }
        // By 'unsafe-inline', or its hash with 'unsafe-hashes' (M33.1).
        let violations = self.shown.page.csp(&self.shown.document).inline_violations(
            net::csp::Inline::Navigation,
            "",
            url.as_str(),
        );
        let refused = violations
            .iter()
            .any(|violation| violation.disposition == net::csp::Disposition::Enforce);
        let Shown {
            scripts,
            page,
            document,
            ..
        } = &mut self.shown;
        scripts.report_violations(page, document, violations, (None, 0));
        if refused {
            return;
        }
        let encoded = url.as_str().get("javascript:".len()..).unwrap_or_default();
        let source =
            String::from_utf8_lossy(&net::url::percent_decode(encoded.as_bytes())).into_owned();
        if let Some(js::Completion::String(html)) = self.run_classic(&source) {
            self.show_javascript_result(html);
        }
    }

    /// A `javascript:` URL's result (HTML section 7.4.2.3.2, M26.5): a
    /// string it ended with is a new document of that HTML at the same
    /// URL, in the current entry's place, as a response with that body
    /// would be, its scripts run.
    pub(super) fn show_javascript_result(&mut self, html: String) {
        let Some(url) = self.shown.page.url().cloned() else {
            return;
        };
        // It takes the document's policies (M33.1).
        let creator = self.shown.page.creator(&self.shown.document);
        self.javascript_document(url, creator, html, Handling::Replace);
    }

    /// The document a `javascript:` URL's result `html` makes at `url`,
    /// with `creator`'s policies, in place of the one that ran it: the
    /// navigation on its way, if any, cancelled.
    pub(super) fn javascript_document(
        &mut self,
        url: Url,
        creator: loader::Creator,
        html: String,
        handling: Handling,
    ) {
        self.cancel_navigation();
        let response = net::Response {
            url_list: vec![url.clone()],
            status: 200,
            status_message: b"OK".to_vec(),
            headers: net::HeaderList::default(),
            body: Vec::new(),
            mime_type: net::MimeType::parse("text/html;charset=utf-8"),
            address_space: None,
            response_type: net::ResponseType::Basic,
            cors_exposed: Vec::new(),
            protocol: None,
        };
        let id = self.new_page_id();
        self.navigation = Some(Navigation {
            url,
            incoming: Incoming::Receiving {
                id,
                head: Box::new(response),
                body: html.into_bytes(),
                sniffed: false,
            },
            handling,
            started: self.time_origin(),
            creator: Some(creator),
            sandbox: self.creation_sandbox(),
            referrer: String::new(),
        });
        self.load_state = LoadState::Loading;
        self.sniff_incoming(true);
    }

    /// Runs `source` in the document shown as a classic script with a
    /// budget of its own, its errors naming the document, and takes what
    /// it changed: what a `javascript:` URL runs, and a script
    /// [`differential::run_script`] is given.
    pub(super) fn run_classic(&mut self, source: &str) -> Option<js::Completion> {
        let document = self
            .shown
            .page
            .url()
            .map(Url::to_string)
            .unwrap_or_default();
        let script = js::Script {
            source,
            url: &document,
            line: 1,
            muted: false,
            base: "",
            options: 0,
        };
        let ready = self.ready_state();
        let window = self.window_env();
        let shown = &mut self.shown;
        let mut lent = scripts::Lent {
            document: &mut shown.document,
            frames: Some(&mut shown.frames),
            images: Some(&mut shown.images),
            animations: Some(shown.animations.get_mut()),
            styled: Some(&mut shown.styled),
            page: &mut shown.page,
            parser: shown.parsing.as_mut().map(|parsing| &mut parsing.load),
            network: &mut self.network,
            ready,
            window: window.clone(),
        };
        let completion = shown
            .scripts
            .run(&mut lent, &script, scripts::How::default());
        self.scripts_ran();
        completion
    }

    /// What the shown document's scripts did to the session history
    /// (HTML section 7.2.2), in order: a state pushed or put in the
    /// current entry's place, a fragment navigated to, the scroll
    /// restoration mode set; and the traversals they asked for, each
    /// queued as a task.
    pub(super) fn apply_history(&mut self, ops: Vec<scripts::HistoryOp>) {
        for op in ops {
            match op {
                scripts::HistoryOp::Push { url, state, scroll } => {
                    self.update_history(url, state, Some(scroll));
                }
                scripts::HistoryOp::Replace { url, state } => {
                    self.update_history(url, state, None);
                }
                scripts::HistoryOp::Fragment {
                    url,
                    replace,
                    scroll,
                } => {
                    let handling = match replace || self.shown.initial {
                        true => Handling::Replace,
                        false => Handling::Push,
                    };
                    self.navigate_to_fragment(url, handling, Some(scroll));
                }
                scripts::HistoryOp::ScrollRestoration(manual) => {
                    self.history.current_mut().manual = manual;
                }
                scripts::HistoryOp::Traverse(delta) => {
                    self.traversals.push_back(delta as isize);
                }
            }
        }
    }

    /// HTML's "URL and history update steps" for `pushState` and
    /// `replaceState`, the document already at `url`: a new entry of the
    /// current one's document state, with `state` and the current one's
    /// scroll restoration mode, pushed after it, the current one keeping
    /// the scroll position `pushed` gives, or put in its place for `None`
    /// or when the document is the initial `about:blank`. Nothing is
    /// fetched, scrolled or fired; a reload or a traversal under way,
    /// which the new entry would leave without a place, is canceled.
    fn update_history(&mut self, url: Url, state: Arc<str>, pushed: Option<f32>) {
        self.cancel_same_document_navigation();
        let current = self.history.current().clone();
        match pushed.filter(|_| !self.shown.initial) {
            None => {
                let entry = self.history.current_mut();
                entry.url = Some(url.clone());
                entry.classic = Some(state);
            }
            Some(scroll) => {
                self.history.current_mut().scroll = scroll;
                self.history.push(Some(url.clone()), current.state);
                let entry = self.history.current_mut();
                entry.classic = Some(state);
                entry.manual = current.manual;
            }
        }
        self.shown.page.set_url(url);
    }

    /// Cancels a navigation under way that fetches the current entry's
    /// document again, for a reload or a traversal: a same-document
    /// change of the current entry leaves it without a place.
    fn cancel_same_document_navigation(&mut self) {
        if matches!(
            self.navigation
                .as_ref()
                .map(|navigation| navigation.handling),
            Some(Handling::Reload | Handling::Traverse(_))
        ) {
            self.cancel_navigation();
        }
    }

    /// Fires `popstate` at the shown document's window with `state`, as
    /// a traversal or a fragment navigation between its entries does
    /// (HTML's "update document for history step application"), its
    /// scripts on.
    fn pop_state(&mut self, state: Option<Arc<str>>) {
        if !self.scripts_run() || self.shown.made {
            return;
        }
        let ready = self.ready_state();
        let window = self.window_env();
        let shown = &mut self.shown;
        let mut lent = scripts::Lent {
            document: &mut shown.document,
            frames: Some(&mut shown.frames),
            images: Some(&mut shown.images),
            animations: Some(shown.animations.get_mut()),
            styled: Some(&mut shown.styled),
            page: &mut shown.page,
            parser: shown.parsing.as_mut().map(|parsing| &mut parsing.load),
            network: &mut self.network,
            ready,
            window,
        };
        let task = js::Task::PopState(state.map(|state| state.to_string()));
        shown.scripts.run_task(&mut lent, task);
        self.scripts_ran();
    }

    /// Queues `hashchange` at the shown document's window, the URL having
    /// gone from `old` to `new`, when their fragments differ (HTML's
    /// "update document for history step application", step 5.4).
    fn queue_hashchange(&mut self, old: Option<&Url>, new: Option<&Url>) {
        let (Some(old), Some(new)) = (old, new) else {
            return;
        };
        if old.fragment() == new.fragment() || !self.scripts_run() || self.shown.made {
            return;
        }
        let now = self.now();
        let event = js::EventInit::new("HashChangeEvent", "hashchange")
            .with("oldURL", js::Field::String(old.to_string()))
            .with("newURL", js::Field::String(new.to_string()));
        self.shown.scripts.post(
            now,
            js::Task::Dispatch {
                target: js::Target::Window,
                event,
            },
        );
    }

    /// Fetches `url`'s document, for `handling` once it is shown. The
    /// browser's own `about:` pages are made at once instead: HTML leaves
    /// every `about:` URL but `about:blank` to the user agent, and this
    /// one has `about:mirel`, and an error page for any other.
    fn start_navigation(&mut self, url: Url, handling: Handling) {
        self.start_navigation_with(url, handling, None, None);
    }

    /// [`Engine::start_navigation`], a POST of `post` when given (M26.9),
    /// started by the document `source` names, if any (M27): its origin
    /// goes with the request, for `Origin`, `Sec-Fetch-*` and cookies.
    pub(super) fn start_navigation_with(
        &mut self,
        url: Url,
        handling: Handling,
        post: Option<submit::Post>,
        source: Option<NavigationSource>,
    ) {
        self.cancel_navigation();
        self.posting = post.is_some();
        let pending_form = self.pending_form.take();
        // The browser's own pages (M37), of a tab's top-level document.
        if internal::is_internal(&url) && !self.frame.is_frame() {
            self.show_internal(url, handling);
            return;
        }
        self.leave_internal();
        if url.scheme() == "about" && url.path_str() != "blank" {
            // A mixed form page's links, followed from that page alone
            // (M33.3): "Send anyway" sends what it held back, in its
            // entry's place; "Go back" goes back.
            if self.shown.made && source.is_some() {
                match (url.path_str().as_str(), pending_form) {
                    ("mirel-send-form", Some(form)) => {
                        self.start_navigation_with(
                            form.url,
                            Handling::Replace,
                            form.post,
                            Some(form.source),
                        );
                        return;
                    }
                    ("mirel-go-back", _) => {
                        self.go_back();
                        return;
                    }
                    // An error page's "Try again" (M37).
                    ("mirel-reload", _) => {
                        match self.retry_by_owner {
                            true => self.retry_asked = true,
                            false => self.reload(),
                        }
                        return;
                    }
                    _ => {}
                }
            }
            // A demonstration (M37): a page of an opaque origin like any
            // other, its scripts and images its own, from a response of
            // the engine's own.
            if let Some(markup) = url.path_str().strip_prefix("mirel/").and_then(pages::demo) {
                self.answer_navigation(url, &markup, None, handling);
                return;
            }
            let shown = if url.path_str() == "mirel" {
                let mut page = Page::fetched(
                    self.new_page_id(),
                    url.clone(),
                    encoding::UTF_8,
                    None,
                    net::AddressSpace::Public,
                );
                let document = parsed_or_empty(pages::ABOUT_MIREL);
                let media = self.media(self.viewport);
                page.begin(&document, &mut self.network, &media);
                let mut shown = Shown::new(document, page);
                shown.salvageable = false;
                shown.made = true;
                shown
            } else {
                let error = LoadError::Network(NetworkError::BadScheme("about".to_owned()));
                self.made(pages::error(&url, &error), Some(error))
            };
            self.commit(shown, Some(url), handling);
            return;
        }
        let id = self.new_page_id();
        // A frame's navigation is an iframe's, made from its container's
        // document for mixed content and the address spaces (M33.2).
        let destination = if self.frame.is_frame() {
            net::Destination::Iframe
        } else {
            net::Destination::Document
        };
        let request = match post {
            Some(post) => {
                net::Request::post(url.clone(), destination, post.body, &post.content_type)
            }
            None => net::Request::get(url.clone(), destination),
        };
        let (mut request, form, referrer) = match source {
            Some(source) => {
                // What its first hop sends as the referrer (M33.3).
                let referrer = source
                    .referrer
                    .as_ref()
                    .and_then(|from| {
                        net::referrer::determine(from, &source.origin, source.referrer_policy, &url)
                    })
                    .unwrap_or_default();
                let mut request = request.from_document(source.origin, source.activated);
                // Its document's policies go with it (M33.1), and its
                // referrer (M33.3).
                request.csp = source.csp;
                request.form_submission = source.form;
                request.referrer = source
                    .referrer
                    .map_or(net::Referrer::None, |url| net::Referrer::Url(Box::new(url)));
                request.referrer_policy = Some(source.referrer_policy);
                (request, source.form, referrer)
            }
            // The user's own navigation has none.
            None => {
                let mut request = request;
                request.referrer = net::Referrer::None;
                (request, false, String::new())
            }
        };
        if let Some(container) = self.frame.container.clone() {
            if request.origin.is_none() {
                request.origin = Some(container.origin.clone());
            }
            request.initiator = Some(container);
            // Its site for cookies is its ancestors' (M33.2), and its
            // container's `frame-src` decides (M33.1), but for a form's,
            // which its own `form-action` does.
            request.partition = self.frame_partition();
            if !form {
                request.csp.clone_from(&self.frame.container_csp);
            }
            // Its container's document asks for it (M33.4).
            request.local_network = self.frame_local_network(&url);
        }
        // The HTTP cache by how the navigation came (M38): a reload
        // revalidates the document, one bypassing the cache neither reads
        // it nor lets the document's subresources read it, and a
        // traversal takes what is stored, stale or not.
        request.cache = match handling {
            Handling::Reload if self.bypassing_cache => {
                self.network.bypass_cache(id);
                net::CacheMode::Reload
            }
            Handling::Reload => net::CacheMode::NoCache,
            Handling::Traverse(_) => net::CacheMode::ForceCache,
            Handling::Push | Handling::Replace => net::CacheMode::Default,
        };
        // A navigation a document started names it as its client (M39).
        if request.origin.is_some() || matches!(handling, Handling::Reload) {
            request.client = Some(self.shown.scripts.service_id());
        }
        self.network.fetch(id, Target::Document, request);
        self.navigation = Some(Navigation {
            url,
            incoming: Incoming::Fetching(id),
            handling,
            started: self.time_origin(),
            creator: None,
            sandbox: self.creation_sandbox(),
            referrer,
        });
        self.load_state = LoadState::Loading;
    }

    /// `page`, the DevTools panel's when the engine shows the panel and
    /// it is under the panel's URL (M36).
    pub(super) fn panel_page(&self, page: Page) -> Page {
        if self.panel
            && page.url().is_some_and(|url| {
                url.as_str() == devtools::PANEL_URL || internal::is_internal(url)
            })
        {
            page.into_panel()
        } else {
            page
        }
    }

    /// Shows the browser's page saying a renderer stopped (M34.4, D34),
    /// under `url`: `why` it did, and the file a dump of it was written
    /// to, if one was. The browser's own engine shows it, for a tab or a
    /// frame whose renderer is gone.
    /// With `retry`, it has a "Try again", which the owner does
    /// ([`Engine::take_retry`]).
    pub fn show_stopped(&mut self, url: Option<Url>, why: &str, dump: Option<&str>, retry: bool) {
        self.cancel_navigation();
        self.retry_by_owner = true;
        let shown = self.made(
            pages::stopped(url.as_ref(), why, dump, retry),
            Some(LoadError::Lost),
        );
        self.commit(shown, url, Handling::Replace);
    }

    /// A page the browser made, `document`, with no URL of its own so
    /// that nothing in it resolves against the URL it is shown under,
    /// and never kept by the back-forward cache; `failure` for an error
    /// page.
    pub(super) fn made(&mut self, document: Document, failure: Option<LoadError>) -> Shown {
        let mut page = Page::given(self.new_page_id());
        let media = self.media(self.viewport);
        page.begin(&document, &mut self.network, &media);
        let mut shown = Shown::new(document, page);
        shown.salvageable = false;
        shown.failure = failure;
        shown.made = true;
        shown
    }

    /// Aborts the navigation under way, if there is one.
    pub(super) fn cancel_navigation(&mut self) {
        self.handed_over = false;
        if let Some(navigation) = self.navigation.take() {
            self.network.cancel(navigation.incoming.id(), None);
        }
    }

    /// Goes back one entry in the session history, if there is one
    /// before the current one: [`Engine::traverse`] by -1.
    pub fn go_back(&mut self) {
        self.traverse(-1);
    }

    /// The URLs of the session history's entries (an entry of a document
    /// given as source as `about:blank`), and the current one's index
    /// (M34.1): what the browser keeps of a renderer's segment.
    pub(crate) fn history_urls(&self) -> (Vec<Url>, usize) {
        let blank = || Url::parse("about:blank").expect("about:blank parses");
        let urls = self
            .history
            .entries()
            .iter()
            .map(|entry| entry.url.clone().unwrap_or_else(blank))
            .collect();
        (urls, self.history.current_index())
    }

    /// Drops the entries after the current one (M34.1): the browser's
    /// history goes on in another renderer.
    pub(crate) fn drop_forward(&mut self) {
        self.history.drop_forward();
    }

    /// Makes the session history `urls`, the current entry the one at
    /// `index`, which is loaded (M34.1): a segment restored in a new
    /// renderer.
    pub(crate) fn restore_history(&mut self, urls: Vec<Url>, index: usize) {
        if urls.is_empty() {
            return;
        }
        let index = index.min(urls.len() - 1);
        let url = urls[index].clone();
        self.history
            .restore(urls.into_iter().map(Some).collect(), index);
        self.start_navigation(url, Handling::Traverse(index));
    }

    /// Goes forward one entry, if there is one after the current one.
    pub fn go_forward(&mut self) {
        self.traverse(1);
    }

    /// Whether there is an entry before the current one.
    pub fn can_go_back(&self) -> bool {
        self.history.can_go_back()
    }

    /// Whether there is an entry after the current one.
    pub fn can_go_forward(&self) -> bool {
        self.history.can_go_forward()
    }

    /// Makes the entry `delta` away from the current one current, as
    /// HTML's "traverse the history by a delta" does; a delta past
    /// either end does nothing, and 0 reloads. A navigation under way is
    /// aborted, and the current entry's scroll position saved. An entry
    /// of the same document state shows the same document, at the
    /// entry's URL; another shows the document the back-forward cache
    /// kept for it, whole, or, when it kept none, its URL is fetched
    /// again for it. Either way the entry's scroll position is restored.
    pub fn traverse(&mut self, delta: isize) {
        if delta == 0 {
            self.reload();
            return;
        }
        let Some((index, entry)) = self.history.by_delta(delta) else {
            return;
        };
        let (state, url, scroll) = (entry.state, entry.url.clone(), entry.scroll);
        if !url.as_ref().is_some_and(internal::is_internal) {
            self.leave_internal();
        }
        self.cancel_navigation();
        self.history.current_mut().scroll = self.shown.scroll_target;
        let left_state = self.history.current().state;
        let left_url = self.history.current().url.clone();
        if state == left_state {
            self.history.go_to(index);
            let (classic, manual) = {
                let entry = self.history.current();
                (entry.classic.clone(), entry.manual)
            };
            if let Some(url) = &url {
                self.shown.page.set_url(url.clone());
            }
            // An entry whose scroll restoration mode is manual leaves the
            // scroll position where it is.
            if !manual {
                self.goal = Some(ScrollGoal::Offset(scroll));
                self.scroll_now();
            }
            self.changed = true;
            self.settle_load_state();
            self.update_target();
            // Another entry of the document's (HTML's "update document
            // for history step application"): its state is the
            // document's, fired in `popstate`, and a changed fragment is
            // told in `hashchange` after.
            self.pop_state(classic);
            self.queue_hashchange(left_url.as_ref(), url.as_ref());
        } else if let Some(kept) = self.history.take_kept(state) {
            self.history.go_to(index);
            let left = self.show(*kept);
            self.leave(left, left_state);
            if !self.history.current().manual {
                self.goal = Some(ScrollGoal::Offset(scroll));
            }
            self.settle_load_state();
            // Shown again from the cache (M26).
            self.fire(
                js::Target::Window,
                js::EventInit::new("PageTransitionEvent", "pageshow")
                    .with("bubbles", js::Field::Bool(true))
                    .with("cancelable", js::Field::Bool(true))
                    .with("persisted", js::Field::Bool(true)),
            );
        } else if let Some(url) = url {
            if self.history.entry_mut(index).posted {
                self.resubmission(url, Handling::Traverse(index));
            } else {
                self.start_navigation(url, Handling::Traverse(index));
            }
        }
    }

    /// The page shown in place of a document a form's POST made, which
    /// would be sent again (M26.9, G57): the reference browser asks first,
    /// and with no dialog to ask in, this says why nothing was sent.
    pub(super) fn resubmission(&mut self, url: Url, handling: Handling) {
        let shown = self.made(pages::resubmission(&url), None);
        self.commit(shown, Some(url), handling);
    }

    /// Fetches the current entry's URL again and shows the new document
    /// in the same entry, at its scroll position, as HTML's reload does.
    /// A document given to the engine has no URL, and is not reloaded.
    /// [`Engine::reload`], bypassing the HTTP cache (M38): the document
    /// and its subresources fetched from the network whatever is stored,
    /// as the reference browser's Ctrl+Shift+R does.
    pub fn reload_bypassing_cache(&mut self) {
        self.bypassing_cache = true;
        self.reload();
        self.bypassing_cache = false;
    }

    pub fn reload(&mut self) {
        if let Some(url) = self.history.current().url.clone() {
            // A form's POST is not sent again by itself (M26.9).
            if self.history.current().posted {
                self.resubmission(url, Handling::Reload);
                return;
            }
            self.start_navigation(url, Handling::Reload);
        }
    }

    /// HTML's "stop loading": the navigation under way is aborted, and so
    /// are the shown document's own fetches. Its stylesheets aborted
    /// that way count as failed, and the load is over. A document whose
    /// fetches were aborted is not kept by the back-forward cache.
    pub fn stop(&mut self) {
        self.cancel_navigation();
        self.for_each_frame(&mut |frame| frame.stop());
        if let Some(parsing) = &mut self.shown.parsing {
            parsing.load.end();
            self.wake();
        }
        self.shown.scripts.abort();
        self.shown.unreached = None;
        if self.shown.page.abort(&mut self.network) {
            self.shown.salvageable = false;
            self.sheets_changed();
        }
        self.settle_load_state();
    }
}
