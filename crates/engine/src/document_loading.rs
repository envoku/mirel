//! Network responses, streaming parsing, scripts and the document commit lifecycle.
use super::*;

impl Engine {
    /// Takes every fetch result that has arrived and applies it: a
    /// document is parsed, and shown once its blocking stylesheets have
    /// arrived or failed; a stylesheet takes its place among the
    /// document's, which restyles it. Says whether a frame is wanted,
    /// as [`Engine::needs_frame`] does. The shell calls it when the
    /// waker wakes it.
    pub fn poll_network(&mut self) -> bool {
        self.take_worker_messages();
        while let Some(taken) = self.network.take() {
            match taken {
                loader::Taken::Arrived(arrived) => self.arrived(arrived),
                loader::Taken::Socket(socket) => self.socket_arrived(socket),
                loader::Taken::Source(source) => self.source_arrived(source),
                loader::Taken::Head { page, response } => self.document_head(page, response),
                loader::Taken::Body { page, bytes } => self.document_body(page, &bytes),
            }
        }
        // The `<link rel=preload>`s whose fetches ended.
        for (link, loaded) in self.network.take_settled_links(self.shown.page.id()) {
            let kind = if loaded { "load" } else { "error" };
            self.shown.scripts.element_event(link, kind);
        }
        self.parse_incoming();
        self.parse_shown();
        self.run_scripts();
        self.report_violations();
        while let Some(finished) = self.decoder.take() {
            self.image_read(finished);
        }
        // The frames' (M33.2).
        self.poll_frames();
        self.needs_frame()
    }

    /// Gives a page's scripts what its WebSocket did (G74); a page gone
    /// drops it, which closes the connection.
    pub(super) fn socket_arrived(&mut self, socket: loader::SocketArrived) {
        let now = self.now();
        let loader::SocketArrived { page, id, update } = socket;
        if page == self.shown.page.id() {
            self.shown.scripts.socket_arrived(id, update, now);
        } else if let Some(Navigation {
            incoming:
                Incoming::Parsing {
                    page: incoming,
                    parsing,
                    ..
                },
            ..
        }) = &mut self.navigation
            && incoming.id() == page
        {
            parsing.scripts.socket_arrived(id, update, now);
        }
    }

    /// Gives a page's scripts what its EventSource's connection did
    /// (G74); a page gone drops it, which closes the connection.
    pub(super) fn source_arrived(&mut self, source: loader::SourceArrived) {
        let now = self.now();
        let loader::SourceArrived { page, id, update } = source;
        if page == self.shown.page.id() {
            self.shown.scripts.source_arrived(id, update, now);
        } else if let Some(Navigation {
            incoming:
                Incoming::Parsing {
                    page: incoming,
                    parsing,
                    ..
                },
            ..
        }) = &mut self.navigation
            && incoming.id() == page
        {
            parsing.scripts.source_arrived(id, update, now);
        }
    }

    /// Applies one fetch's result.
    pub(super) fn arrived(&mut self, arrived: loader::Arrived) {
        let loader::Arrived {
            id,
            page,
            target,
            result,
        } = arrived;
        match target {
            Target::Document => self.document_arrived(page, result),
            Target::Icon => self.icon_arrived(page, result),
            // A preload's waits in the network for a request (M38).
            Target::Report | Target::Preload => {}
            Target::Image { url } => self.image_arrived(page, &url, result),
            Target::Font { set, face } => self.font_arrived(page, (set, face), result),
            Target::Fetch => {
                // A task, run when tasks are (M27.1).
                let now = self.now();
                if page == self.shown.page.id() {
                    self.shown.scripts.fetch_arrived(id, result, now);
                } else if let Some(Navigation {
                    incoming:
                        Incoming::Parsing {
                            page: incoming,
                            parsing,
                            ..
                        },
                    ..
                }) = &mut self.navigation
                    && incoming.id() == page
                {
                    parsing.scripts.fetch_arrived(id, result, now);
                }
            }
            Target::Script => {
                // What is ready runs as the poll goes on.
                if page == self.shown.page.id() {
                    self.shown.scripts.arrived(id, result);
                } else if let Some(Navigation {
                    incoming:
                        Incoming::Parsing {
                            page: incoming,
                            parsing,
                            ..
                        },
                    ..
                }) = &mut self.navigation
                    && incoming.id() == page
                {
                    parsing.scripts.arrived(id, result);
                }
            }
            Target::Sheet { owner, path } => {
                if page == self.shown.page.id() {
                    // Its URL: the response's, or for a failure, a link's
                    // own (an import's failure is named by its sheet's).
                    let url = match &result {
                        Ok(response) => Some(response.url().to_string()),
                        Err(_) => self
                            .shown
                            .document
                            .attr(owner, "href")
                            .filter(|_| path.is_empty())
                            .and_then(|href| self.shown.page.resolve(&self.shown.document, href))
                            .map(|url| url.to_string()),
                    };
                    self.resource_failed(url.as_deref().unwrap_or_default(), &result);
                    let ok = result.as_ref().is_ok_and(loader::is_stylesheet);
                    let wanted = self.shown.page.awaits(owner, &path, id);
                    if self
                        .shown
                        .page
                        .sheet_arrived(owner, &path, id, result, &mut self.network)
                    {
                        self.sheets_changed();
                    }
                    // A link element hears whether its sheet came (M26).
                    if wanted && path.is_empty() && self.shown.document.tag(owner) == Some("link") {
                        let kind = if ok { "load" } else { "error" };
                        self.fire(
                            js::Target::Node(scripts::handle(owner)),
                            js::EventInit::new("Event", kind),
                        );
                    }
                    self.update_load_state();
                } else {
                    self.incoming_sheet_arrived(page, owner, &path, id, result);
                }
            }
        }
    }

    /// Takes the result of fetch `id` for a sheet of the document on its
    /// way, as [`Engine::arrived`] does the shown one's: a link element
    /// of a document being parsed hears whether its sheet came (M26), and
    /// the document is shown if it is now ready.
    fn incoming_sheet_arrived(
        &mut self,
        page: PageId,
        owner: NodeId,
        path: &[usize],
        id: loader::FetchId,
        result: Result<net::Response, LoadError>,
    ) {
        let window = self.incoming_window_env();
        let scripting = self.scripting;
        let mut asked = None;
        match &mut self.navigation {
            Some(Navigation {
                incoming: Incoming::Waiting { page: incoming, .. },
                ..
            }) if incoming.id() == page => {
                incoming.sheet_arrived(owner, path, id, result, &mut self.network);
            }
            Some(Navigation {
                incoming:
                    Incoming::Parsing {
                        page: incoming,
                        document,
                        parsing,
                    },
                ..
            }) if incoming.id() == page => {
                let ok = result.as_ref().is_ok_and(loader::is_stylesheet);
                let wanted = incoming.awaits(owner, path, id);
                incoming.sheet_arrived(owner, path, id, result, &mut self.network);
                if scripting
                    && !incoming.sandbox().has(sandbox::Sandbox::SCRIPTS)
                    && wanted
                    && path.is_empty()
                    && document.tag(owner) == Some("link")
                {
                    let loader::Parsing {
                        load,
                        scripts,
                        animations,
                        ..
                    } = &mut **parsing;
                    let mut lent = scripts::Lent {
                        document,
                        frames: None,
                        images: None,
                        animations: Some(animations),
                        styled: None,
                        page: incoming,
                        parser: Some(load),
                        network: &mut self.network,
                        ready: scripts::ReadyState::Loading,
                        window,
                    };
                    let kind = if ok { "load" } else { "error" };
                    scripts.dispatch(
                        &mut lent,
                        js::Target::Node(scripts::handle(owner)),
                        js::EventInit::new("Event", kind),
                    );
                    asked = scripts.take_navigation();
                }
            }
            _ => return,
        }
        if let Some(navigation) = asked {
            self.incoming_navigation(navigation);
            return;
        }
        self.commit_if_ready();
    }

    /// The head of the response to the navigation under way's document
    /// fetch: its body is to come (M24.8).
    pub(super) fn document_head(&mut self, page: PageId, response: net::Response) {
        // A frame's response refused to be framed goes no further (M33.2).
        let fetching = matches!(
            &self.navigation,
            Some(Navigation { incoming: Incoming::Fetching(id), .. }) if *id == page
        );
        if fetching && self.refuse_framing(page, &response) {
            return;
        }
        if let Some(navigation) = &mut self.navigation
            && matches!(navigation.incoming, Incoming::Fetching(id) if id == page)
        {
            navigation.incoming = Incoming::Receiving {
                id: page,
                head: Box::new(response),
                body: Vec::new(),
                sniffed: false,
            };
        }
    }

    /// A piece of the body of a document being fetched: of the navigation
    /// under way's, kept until it is known to be HTML and then parsed as
    /// it comes; or of the document shown, still arriving (M24.8).
    pub(super) fn document_body(&mut self, page: PageId, bytes: &[u8]) {
        if self.shown.page.id() == page
            && let Some(parsing) = &mut self.shown.parsing
        {
            parsing.load.push(bytes);
            return;
        }
        let Some(navigation) = &mut self.navigation else {
            return;
        };
        match &mut navigation.incoming {
            Incoming::Receiving {
                id, body, sniffed, ..
            } if *id == page => {
                body.extend_from_slice(bytes);
                if !*sniffed && body.len() >= loader::RESOURCE_HEADER {
                    self.sniff_incoming(false);
                }
            }
            Incoming::Parsing {
                page: incoming,
                parsing,
                ..
            } if incoming.id() == page => {
                parsing.load.push(bytes);
            }
            _ => {}
        }
    }

    /// Whether the navigation under way's response, received so far, or
    /// whole if `ended`, is HTML: then it is parsed from here on as it
    /// arrives, into a document that is shown once it has a body and its
    /// blocking sheets (M24.8). Otherwise it is taken whole when it ends.
    pub(super) fn sniff_incoming(&mut self, ended: bool) {
        let Some(Navigation {
            incoming:
                Incoming::Receiving {
                    id,
                    head,
                    body,
                    sniffed,
                },
            ..
        }) = &mut self.navigation
        else {
            return;
        };
        let mut response = (**head).clone();
        response.body = std::mem::take(body);
        let Some(streamed) = loader::streams(&response, ended) else {
            *body = response.body;
            *sniffed = true;
            return;
        };
        let id = *id;
        // Its flags, its frame's and its response's (M33.2): a sandboxed
        // document is parsed as with scripts off.
        let sandbox = self
            .navigation
            .as_ref()
            .map_or(sandbox::Sandbox::NONE, |navigation| navigation.sandbox)
            .with(sandbox::Sandbox::from_csp(&net::csp::Csp::from_headers(
                &response.headers,
                response.url(),
            )));
        let scripting = self.scripting && !sandbox.has(sandbox::Sandbox::SCRIPTS);
        let mut load = match streamed {
            loader::Streamed::Html(transport) => html::Load::new(transport, scripting),
            loader::Streamed::Xml(transport) => html::Load::xml(transport),
        };
        load.set_scanning(self.preload_scanner);
        load.push(&response.body);
        if ended {
            load.end();
        }
        response.body = Vec::new();
        let creator = self
            .navigation
            .as_ref()
            .and_then(|navigation| navigation.creator.clone());
        let referrer = self
            .navigation
            .as_ref()
            .map(|navigation| navigation.referrer.clone())
            .unwrap_or_default();
        let mut page = parsed_page(id, &response, &load, creator.as_ref(), sandbox)
            .with_referrer(referrer.clone());
        page = self.panel_page(page);
        // A frame's document's requests are made where it is (M33.2).
        let partition = self.partition_for(page.origin());
        self.network.set_partition(id, partition);
        self.place_local_network(&mut page);
        // The document shown is left: a client no more (M39).
        self.shown.scripts.leave_service_workers();
        let mut scripts = scripts::Scripts::with_limits(self.script_limits);
        scripts.use_lane(&self.lane);
        if page.is_panel() {
            scripts.make_panel();
        }
        // Its realm, made as it parses, is its origin's agent's (G90).
        let (agent, _) = self.agent_for(page.origin());
        scripts.join_agent(agent, self.frame.id, page.origin().serialization());
        scripts.use_router(frames::lock(&self.frame.tree).router());
        // Its id the one its navigation reserved (M39 step 6).
        if let Some(reserved) = self.network.take_reserved(id) {
            scripts.set_service_id(reserved);
        }
        // The new one is a client, its controller decided now (M39): its
        // requests go to its service worker first.
        let client = self.service_worker_client(&page, &scripts);
        self.network.set_service_client(id, client);
        let now = self.now();
        if let Some(navigation) = &mut self.navigation {
            scripts.set_time_origin(navigation.started);
            let timing = scripts.navigation_timing();
            timing.kind = match navigation.handling {
                Handling::Reload => 1,
                Handling::Traverse(_) => 2,
                Handling::Push | Handling::Replace => 0,
            };
            timing.status = response.status;
            timing.protocol = response.protocol;
            timing.response_start = Some(now);
            navigation.incoming = Incoming::Parsing {
                page: Box::new(page),
                document: Box::new(Document::new()),
                parsing: Box::new(loader::Parsing {
                    load,
                    head: response,
                    scripts,
                    creator,
                    sandbox,
                    referrer,
                    hints: loader::preload::Hints::default(),
                    animations: style::animation::Animations::new(),
                }),
            };
        }
        self.wake();
    }

    /// Parses a slice of the navigation under way's document: the sheets
    /// the parser makes are found and fetched as they come, those before
    /// `<body>` blocking, and the document is shown once it may be. A
    /// `<meta>` that changes the encoding starts it again (M24.8).
    fn parse_incoming(&mut self) {
        let media = self.media(self.viewport);
        let window = self.incoming_window_env();
        let scripting = self.scripting;
        let Some(Navigation {
            incoming:
                Incoming::Parsing {
                    page,
                    document,
                    parsing,
                },
            ..
        }) = &mut self.navigation
        else {
            return;
        };
        // What the scanner found ahead of the parser (M38), before the
        // parser waits for its pending parsing-blocking script (M24.3).
        // A realm that dies says so once its document is shown.
        preload_hints(
            &mut self.network,
            page,
            document,
            parsing,
            scripting,
            &media,
        );
        let loader::Parsing {
            load,
            scripts,
            animations,
            ..
        } = &mut **parsing;
        let mut lent = scripts::Lent {
            document,
            frames: None,
            images: None,
            animations: Some(animations),
            styled: None,
            page,
            parser: Some(load),
            network: &mut self.network,
            ready: scripts::ReadyState::Loading,
            window: window.clone(),
        };
        let go_on = scripts.run_ready(&mut lent, false);
        // A `javascript:` URL it ran made the document that replaces it.
        if let Some(html) = scripts.take_javascript_result() {
            let (url, creator) = (page.url().cloned(), page.creator(document));
            // What it wrote is the tab's, as a document's that is left.
            let lines = scripts.take_console();
            let lines = self.frame_lines(lines, url.as_ref());
            self.departed.extend(lines);
            let handling = self
                .navigation
                .as_ref()
                .map_or(Handling::Replace, |n| n.handling);
            if let Some(url) = url {
                self.javascript_document(url, creator, html, handling);
            }
            return;
        }
        if let Some(navigation) = scripts.take_navigation() {
            self.incoming_navigation(navigation);
            return;
        }
        if !go_on {
            return;
        }
        let mut asked = None;
        let before = document.changes().len();
        let progress = parsing.load.parse(document, PARSE_SLICE);
        if scripting && matches!(progress, html::Progress::Parsed(_)) {
            let elements = scripts::parsed_elements(document, changes_since(document, before));
            parsing
                .scripts
                .check_parsed_handlers(page, document, &elements);
        }
        match progress {
            html::Progress::Restarted => {
                // The sheets found so far go, the document fetch stays.
                page.rescan(&Document::new(), &mut self.network, None);
                **page = parsed_page(
                    page.id(),
                    &parsing.head,
                    &parsing.load,
                    parsing.creator.as_ref(),
                    parsing.sandbox,
                )
                .with_referrer(parsing.referrer.clone());
                **document = Document::new();
                parsing.scripts.restart();
                self.wake();
            }
            html::Progress::Parsed(stop) => {
                if let html::Stop::Script { element, line } = stop
                    && self.scripting
                    && !page.sandbox().has(sandbox::Sandbox::SCRIPTS)
                {
                    // The sheets the parser made before the script are
                    // found first: one on its way blocks it, and its
                    // `getComputedStyle` reads them (M25).
                    page.hide_nonces(document);
                    let changes = document.take_changes();
                    if changes
                        .iter()
                        .any(|change| loader::may_touch_sheets(document, change))
                    {
                        page.rescan(document, &mut self.network, Some(&media));
                    }
                    // A media element parsed, or given its `src` (M40).
                    if changes.iter().any(may_touch_images) {
                        let activated = frames::lock(&self.frame.tree).may_start_sound();
                        parsing.scripts.media_changed(
                            &changes,
                            document,
                            page,
                            &mut self.network,
                            activated,
                        );
                    }
                    let loader::Parsing {
                        load,
                        scripts,
                        animations,
                        ..
                    } = &mut **parsing;
                    let mut lent = scripts::Lent {
                        document,
                        frames: None,
                        images: None,
                        animations: Some(animations),
                        styled: None,
                        page,
                        parser: Some(load),
                        network: &mut self.network,
                        ready: scripts::ReadyState::Loading,
                        window: window.clone(),
                    };
                    scripts.prepare(&mut lent, element, line);
                    asked = scripts.take_navigation();
                }
                // A custom element to construct, or the reactions of one
                // inserted (D70).
                if matches!(stop, html::Stop::Construct | html::Stop::Reactions) {
                    let loader::Parsing {
                        load,
                        scripts,
                        animations,
                        ..
                    } = &mut **parsing;
                    let mut lent = scripts::Lent {
                        document,
                        frames: None,
                        images: None,
                        animations: Some(animations),
                        styled: None,
                        page,
                        parser: Some(load),
                        network: &mut self.network,
                        ready: scripts::ReadyState::Loading,
                        window: window.clone(),
                    };
                    scripts.custom_elements(&mut lent, stop);
                }
                page.hide_nonces(document);
                let changes = document.take_changes();
                if changes
                    .iter()
                    .any(|change| loader::may_touch_sheets(document, change))
                {
                    page.rescan(document, &mut self.network, Some(&media));
                    // A `<link rel=preload>` a script made (M38).
                    loader::preload::preload_links(document, page, &mut self.network);
                    // A `<link rel=modulepreload>` parsed (D61).
                    if self.scripting && !page.sandbox().has(sandbox::Sandbox::SCRIPTS) {
                        let loader::Parsing {
                            load,
                            scripts,
                            animations,
                            ..
                        } = &mut **parsing;
                        let mut lent = scripts::Lent {
                            document,
                            frames: None,
                            images: None,
                            animations: Some(animations),
                            styled: None,
                            page,
                            parser: Some(load),
                            network: &mut self.network,
                            ready: scripts::ReadyState::Loading,
                            window: window.clone(),
                        };
                        scripts.preload_modules(&mut lent);
                    }
                }
                if changes.iter().any(may_touch_images) {
                    let activated = frames::lock(&self.frame.tree).may_start_sound();
                    parsing.scripts.media_changed(
                        &changes,
                        document,
                        page,
                        &mut self.network,
                        activated,
                    );
                }
                if matches!(
                    stop,
                    html::Stop::Slice
                        | html::Stop::Script { .. }
                        | html::Stop::Construct
                        | html::Stop::Reactions
                ) {
                    self.wake();
                }
            }
        }
        if let Some(navigation) = asked {
            self.incoming_navigation(navigation);
            return;
        }
        self.commit_if_ready();
    }

    /// Parses a slice of the document shown, still arriving: what the
    /// parser adds is a change like any other, restyled and laid out by
    /// the next frame, its sheets and images fetched (M24.8).
    fn parse_shown(&mut self) {
        let media = self.media(self.viewport);
        let window = self.window_env();
        let scripting = self.scripting;
        let Shown {
            document,
            frames,
            page,
            parsing: Some(parsing),
            scripts: queue,
            images,
            animations,
            styled,
            ..
        } = &mut self.shown
        else {
            return;
        };
        // What the scanner found ahead of the parser (M38); the parser
        // waits for its pending parsing-blocking script (M24.3).
        preload_hints(
            &mut self.network,
            page,
            document,
            parsing,
            scripting,
            &media,
        );
        let mut lent = scripts::Lent {
            document,
            frames: Some(frames),
            images: Some(images),
            animations: Some(animations.get_mut()),
            styled: Some(styled),
            page,
            parser: Some(&mut parsing.load),
            network: &mut self.network,
            ready: scripts::ReadyState::Loading,
            window: window.clone(),
        };
        if !queue.run_ready(&mut lent, false) {
            if let Some(html) = queue.take_javascript_result() {
                self.show_javascript_result(html);
                return;
            }
            self.scripts_ran();
            return;
        }
        let Some(parsing) = &mut self.shown.parsing else {
            return;
        };
        let before = self.shown.document.changes().len();
        let progress = {
            let _parse = phases::enter(phases::Phase::Parse);
            parsing.load.parse(&mut self.shown.document, PARSE_SLICE)
        };
        if self.scripting && matches!(progress, html::Progress::Parsed(_)) {
            let document = &self.shown.document;
            let elements = scripts::parsed_elements(document, changes_since(document, before));
            self.shown
                .scripts
                .check_parsed_handlers(&mut self.shown.page, document, &elements);
        }
        match progress {
            html::Progress::Restarted => {
                // Shown already: the document starts again in place.
                let head = parsing.head.clone();
                let page = parsed_page(
                    self.shown.page.id(),
                    &head,
                    &parsing.load,
                    parsing.creator.as_ref(),
                    parsing.sandbox,
                )
                .with_referrer(parsing.referrer.clone());
                self.shown
                    .page
                    .rescan(&Document::new(), &mut self.network, None);
                let parsing = self.shown.parsing.take();
                let mut shown = Shown::new(Document::new(), page);
                shown.parsing = parsing;
                shown.scripts = std::mem::take(&mut self.shown.scripts);
                shown.scripts.restart();
                let _ = self.show(shown);
                self.wake();
            }
            html::Progress::Parsed(stop) => {
                if matches!(stop, html::Stop::Script { .. }) && self.scripts_run() {
                    // The parser's changes are taken before the script is
                    // prepared: the sheets it made may block it, and its
                    // `getComputedStyle` reads them (M25).
                    self.scripts_ran();
                }
                if let html::Stop::Script { element, line } = stop
                    && self.scripts_run()
                    && let Shown {
                        document,
                        frames,
                        page,
                        parsing: Some(parsing),
                        scripts: queue,
                        images,
                        animations,
                        styled,
                        ..
                    } = &mut self.shown
                {
                    let mut lent = scripts::Lent {
                        document,
                        frames: Some(frames),
                        images: Some(images),
                        animations: Some(animations.get_mut()),
                        styled: Some(styled),
                        page,
                        parser: Some(&mut parsing.load),
                        network: &mut self.network,
                        ready: scripts::ReadyState::Loading,
                        window: window.clone(),
                    };
                    queue.prepare(&mut lent, element, line);
                }
                // A custom element to construct, or the reactions of one
                // inserted (D70).
                if matches!(stop, html::Stop::Construct | html::Stop::Reactions)
                    && let Shown {
                        document,
                        frames,
                        page,
                        parsing: Some(parsing),
                        scripts: queue,
                        images,
                        animations,
                        styled,
                        ..
                    } = &mut self.shown
                {
                    let mut lent = scripts::Lent {
                        document,
                        frames: Some(frames),
                        images: Some(images),
                        animations: Some(animations.get_mut()),
                        styled: Some(styled),
                        page,
                        parser: Some(&mut parsing.load),
                        network: &mut self.network,
                        ready: scripts::ReadyState::Loading,
                        window: window.clone(),
                    };
                    queue.custom_elements(&mut lent, stop);
                }
                self.scripts_ran();
                match stop {
                    html::Stop::Done => {
                        self.shown.parsing = None;
                        self.update_load_state();
                    }
                    html::Stop::Slice
                    | html::Stop::Script { .. }
                    | html::Stop::Construct
                    | html::Stop::Reactions => self.wake(),
                    html::Stop::Input => {}
                }
            }
        }
    }

    /// Runs the shown document's scripts that are ready once its parse
    /// is over: those run as soon as possible, and the deferred ones in
    /// order (M24.3). The load is over once none is left.
    fn run_scripts(&mut self) {
        // An `import()`'s graph (D61) goes on with the load over.
        if self.shown.parsing.is_some()
            || (self.shown.scripts.settled() && !self.shown.scripts.modules_busy())
        {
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
            parser: None,
            network: &mut self.network,
            ready,
            window: window.clone(),
        };
        shown.scripts.run_ready(&mut lent, true);
        self.scripts_ran();
        // The XML parser a script blocked goes on once it has run (M35).
        if self.shown.unreached.is_some() && !self.shown.scripts.blocks_parser() {
            self.reach_scripts();
        }
        self.update_load_state();
    }

    /// After the shown document's scripts ran: their changes are taken as
    /// any change is, and a realm that died says so.
    pub(super) fn scripts_ran(&mut self) {
        // The size the window took from the document its frame is shown
        // in (the frame-size gap): the window's until the next.
        if let Some(size) = self.shown.scripts.owner_viewport.take() {
            self.viewport = size;
            self.first_size.get_or_insert(size);
        }
        // A document `document.open()` opened and its `close()` ended
        // loads again: its lifecycle's events anew, and a frame's element
        // hears `load` (HTML's "the end").
        if self.shown.scripts.take_reloaded() {
            self.shown.lifecycle = Lifecycle::default();
            self.completions += 1;
        }
        // What the parser and the scripts inserted hides its nonces.
        self.shown.page.hide_nonces(&mut self.shown.document);
        // A `<style>` its policies refused hears `error` (M33.1), as a
        // task, after what runs now.
        let now = self.now();
        for node in self.shown.page.take_refused_styles() {
            let task = js::Task::Dispatch {
                target: js::Target::Node(scripts::handle(node)),
                event: js::EventInit::new("Event", "error"),
            };
            self.shown.scripts.post(now, task);
        }
        let changes = self.shown.document.take_changes();
        if !changes.is_empty() {
            self.document_changed(changes);
        }
        // A script's focus reaches interest invokers as the user's does.
        self.interest_changed();
        // A sheet a script changed through the CSSOM (D66).
        if self.shown.page.take_cssom_edited() {
            self.sheets_changed();
        }
        // What the scripts did to the fonts, after the sheets they put
        // in are found: a face a `load()` asks for is a rule's of those.
        let fonts = std::mem::take(&mut self.shown.scripts.font_changes);
        if !fonts.is_empty() {
            self.script_fonts_changed(fonts);
        }
        // The faces of the sheets the scripts put in are made now, for
        // `document.fonts` to see without waiting for a frame.
        if self.shown.recascade || self.shown.web_fonts.is_none() {
            self.update_web_fonts();
        }
        // The faces a canvas's text asked for are fetched (D54).
        self.request_fonts();
        // A script's scroll is at once (CSSOM View's "auto" behavior),
        // or animated over the frames to come when smooth.
        let scrolls = self.shown.scripts.take_scrolls();
        // A script's scroll before the first rendering is one the first
        // frame's `scroll` and `scrollend` tell of: that frame compares
        // with the offsets it scrolled from.
        if !scrolls.is_empty() && self.shown.rendered.is_none() && !self.shown.made {
            self.shown.rendered = Some(self.shown.rendered_now(self.viewport));
        }
        for scroll in scrolls {
            let instant = !scroll.smooth;
            let before = self.scroll_targets(scroll.node);
            match scroll.node {
                None => {
                    if let Some(y) = scroll.y {
                        if instant {
                            self.set_scroll(y);
                        } else {
                            self.scroll_to(y);
                        }
                    }
                    if let Some(x) = scroll.x {
                        self.scroll_to_x(x, instant);
                    }
                }
                Some(node) => {
                    if let Some(y) = scroll.y {
                        if instant {
                            self.set_element_scroll(node, y);
                        } else {
                            self.scroll_element_to(node, y);
                        }
                    }
                    if let Some(x) = scroll.x {
                        self.scroll_element_to_x(node, x, instant);
                    }
                }
            }
            if scroll.relative {
                self.note_relative_scroll(scroll.node, before);
            }
            if !scroll.resnap {
                self.shown.moved.insert(scroll.node);
            }
        }
        // What the scripts' scrolls and reads snapped to (CSS Scroll Snap
        // 1): kept, so that the frames follow the areas they chose.
        let snapped = self.shown.scripts.take_snapped();
        self.shown.snaps.extend(snapped);
        if let Some(notice) = self.shown.scripts.take_notice() {
            self.notice = Some(notice);
        }
        // A drop-down's `showPicker()` (gap batch H): its list shown.
        if let Some(select) = self.shown.scripts.take_picker()
            && self.shown.document.contains(select)
        {
            self.open_popup(select, false);
        }
        // `document.open()` stops a navigation under way (HTML section
        // 8.4.2.1); one its scripts ask for after it goes on.
        if self.shown.scripts.take_stop_navigation() {
            self.cancel_navigation();
        }
        let history = self.shown.scripts.take_history();
        if !history.is_empty() {
            self.apply_history(history);
        }
        if let Some(navigation) = self.shown.scripts.take_navigation() {
            self.script_navigation(navigation);
        }
        if self.shown.scripts.take_just_stopped() {
            self.notice = Some(SCRIPTS_STOPPED.to_owned());
        }
    }

    /// Takes the response to the document fetch of the navigation under
    /// way (docs/design/navigation.md, "What a response becomes"): a
    /// network error shows an error page; a document is parsed and its
    /// stylesheets fetched; an error status with nothing in it, or a type
    /// this version cannot show, shows the browser's page saying so; a
    /// download or a 204 or 205 ends the navigation with the page shown
    /// as it was.
    pub(super) fn document_arrived(
        &mut self,
        page: PageId,
        result: Result<net::Response, LoadError>,
    ) {
        // A document parsed as it arrives ends with what came, even if the
        // fetch failed after it began (M24.8).
        if self.shown.page.id() == page
            && let Some(parsing) = &mut self.shown.parsing
        {
            parsing.load.end();
            self.wake();
            return;
        }
        if let Some(Navigation {
            incoming:
                Incoming::Parsing {
                    page: incoming,
                    parsing,
                    ..
                },
            ..
        }) = &mut self.navigation
            && incoming.id() == page
        {
            parsing.load.end();
            self.wake();
            return;
        }
        // A frame's response that came whole, refused to be framed (M33.2).
        if let Ok(response) = &result
            && matches!(
                &self.navigation,
                Some(Navigation { incoming: Incoming::Fetching(id), .. }) if *id == page
            )
            && self.refuse_framing(page, response)
        {
            return;
        }
        if result.is_ok() {
            self.sniff_incoming(true);
            if matches!(
                &self.navigation,
                Some(Navigation { incoming: Incoming::Parsing { page: incoming, .. }, .. })
                    if incoming.id() == page
            ) {
                return;
            }
        }
        let Some(navigation) = self.navigation.take() else {
            return;
        };
        // A streamed response is its head as it came, with the body that
        // arrived after it in pieces.
        let result = match (result, &navigation.incoming) {
            (Ok(_), Incoming::Receiving { head, body, .. }) => {
                let mut response = (**head).clone();
                response.body = body.clone();
                Ok(response)
            }
            (result, _) => result,
        };
        if !matches!(
            navigation.incoming,
            Incoming::Fetching(id) | Incoming::Receiving { id, .. } if id == page
        ) {
            self.navigation = Some(navigation);
            return;
        }
        let Navigation {
            url,
            handling,
            started,
            creator,
            sandbox,
            referrer,
            ..
        } = navigation;
        let response = match result {
            Ok(response) => response,
            // Handed to the renderer of its site (M34.1): the page shown
            // here stays, as for a 204.
            Err(LoadError::Network(NetworkError::Moved)) => {
                self.handed_over = true;
                self.settle_load_state();
                return;
            }
            Err(error) => {
                let shown = self.made(pages::error(&url, &error), Some(error));
                self.commit(shown, Some(url), handling);
                return;
            }
        };
        let at = response.url().clone();
        let outcome = {
            let _parse = phases::enter(phases::Phase::Parse);
            loader::outcome(&response)
        };
        match outcome {
            loader::Outcome::Document(parsed) => {
                let address_space = response.address_space.unwrap_or(net::AddressSpace::Public);
                // Every kind of document has its response's policies
                // (M33.1), but one that inherits its creator's.
                let csp = net::csp::Csp::from_headers(&response.headers, &at);
                let mut incoming =
                    Page::fetched(page, at, parsed.encoding, parsed.undecodable, address_space)
                        .with_language(parsed.language)
                        .with_content_type(parsed.content_type)
                        .with_csp(csp)
                        .with_referrer_policy(net::ReferrerPolicy::from_headers(&response.headers))
                        .with_referrer(referrer.clone());
                if let Some(creator) = &creator {
                    incoming = incoming.inheriting(creator);
                }
                let csp = net::csp::Csp::from_headers(&response.headers, response.url());
                incoming = incoming.with_sandbox(sandbox.with(sandbox::Sandbox::from_csp(&csp)));
                incoming = self.panel_page(incoming);
                let partition = self.partition_for(incoming.origin());
                self.network.set_partition(page, partition);
                self.place_local_network(&mut incoming);
                let media = self.media(self.viewport);
                incoming.begin(&parsed.document, &mut self.network, &media);
                self.navigation = Some(Navigation {
                    url,
                    incoming: Incoming::Waiting {
                        page: Box::new(incoming),
                        document: Box::new(parsed.document),
                    },
                    handling,
                    started,
                    creator,
                    sandbox,
                    referrer,
                });
                self.commit_if_ready();
            }
            loader::Outcome::Status => {
                let document = pages::status(&at, response.status, &response.status_message);
                let shown = self.made(document, None);
                self.commit(shown, Some(at), handling);
            }
            loader::Outcome::Unshowable(essence) => {
                let shown = self.made(pages::unshowable(&at, &essence), None);
                self.commit(shown, Some(at), handling);
            }
            // A sandboxed frame starts none (M33.2).
            loader::Outcome::Download(_) if sandbox.has(sandbox::Sandbox::DOWNLOADS) => {
                self.shown.scripts.say(
                    js::ConsoleLevel::Error,
                    "Download is disallowed. The frame initiating or instantiating the download \
                     is sandboxed, but the flag 'allow-downloads' is not set."
                        .to_owned(),
                );
                self.settle_load_state();
            }
            // In a renderer, the browser saved it from its response (M37).
            loader::Outcome::Download(_) if self.link.is_some() => self.settle_load_state(),
            loader::Outcome::Download(essence) => {
                self.save(&at, &response, &essence);
                self.settle_load_state();
            }
            loader::Outcome::Nothing => self.settle_load_state(),
        }
    }

    /// Shows the incoming document once its blocking stylesheets have
    /// arrived or failed.
    fn commit_if_ready(&mut self) {
        // A document being parsed is shown once it is no longer
        // render-blocked (HTML section 3.1.6): it has a body, or is parsed
        // whole, and its blocking sheets have come.
        let parsed_ready = matches!(
            &self.navigation,
            Some(Navigation { incoming: Incoming::Parsing { page, document, parsing }, .. })
                if page.blocking_settled() && (has_body(document) || parsing.load.is_done())
        );
        if parsed_ready {
            let Some(Navigation {
                incoming:
                    Incoming::Parsing {
                        page,
                        document,
                        parsing,
                    },
                handling,
                ..
            }) = self.navigation.take()
            else {
                unreachable!("checked above");
            };
            // Its entry is at the URL it came from, before its scripts
            // pushed states.
            let url = parsing.scripts.history_base().or(page.url()).cloned();
            let mut parsing = parsing;
            let mut shown = Shown::new(*document, *page);
            shown.scripts = std::mem::take(&mut parsing.scripts);
            *shown.animations.get_mut() = std::mem::take(&mut parsing.animations);
            shown.parsing = Some(parsing);
            self.commit(shown, url, handling);
            return;
        }
        let ready = matches!(
            &self.navigation,
            Some(Navigation { incoming: Incoming::Waiting { page, .. }, .. })
                if page.blocking_settled()
        );
        if !ready {
            return;
        }
        let Some(Navigation {
            incoming: Incoming::Waiting { page, document },
            handling,
            ..
        }) = self.navigation.take()
        else {
            unreachable!("checked above");
        };
        let url = page.url().cloned();
        let mut shown = Shown::new(*document, *page);
        // An SVG document's scripts (M32), which no HTML parser met: the
        // XML parser meets them in tree order once it is shown, and its
        // parse is not over until it has.
        if self.scripting
            && !shown.page.sandbox().has(sandbox::Sandbox::SCRIPTS)
            && shown.page.content_type() == Some("image/svg+xml")
        {
            let document = &shown.document;
            shown.unreached = Some(
                document
                    .subtree(document.root())
                    .filter(|&node| scripts::is_script(document, node))
                    .collect(),
            );
        }
        self.commit(shown, url, handling);
        if self.shown.unreached.is_some() {
            self.reach_scripts();
            self.run_scripts();
            self.update_load_state();
        }
    }

    /// Prepares the scripts the XML parser has yet to reach, in tree
    /// order, as it meets them (M32: an SVG document's, parsed whole):
    /// an inline one runs at once, and at one that is then the pending
    /// parsing-blocking script, one to fetch, the parser blocks until it
    /// has come and run (M35), as XML's parser does. One a script before
    /// it took out of the document is not met. With none left and none
    /// blocking, the parse is over.
    fn reach_scripts(&mut self) {
        let window = self.window_env();
        let ready = self.ready_state();
        while !self.shown.scripts.blocks_parser() {
            let Some(element) = self.shown.unreached.as_mut().and_then(VecDeque::pop_front) else {
                self.shown.unreached = None;
                return;
            };
            if !connected(&self.shown.document, element) {
                continue;
            }
            let shown = &mut self.shown;
            let mut lent = scripts::Lent {
                document: &mut shown.document,
                frames: Some(&mut shown.frames),
                images: Some(&mut shown.images),
                animations: Some(shown.animations.get_mut()),
                styled: Some(&mut shown.styled),
                page: &mut shown.page,
                parser: None,
                network: &mut self.network,
                ready,
                window: window.clone(),
            };
            shown.scripts.prepare(&mut lent, element, 1);
            self.scripts_ran();
        }
    }

    /// Shows a navigation's document, `shown`, at `url`, and puts it in
    /// the session history as `handling` says: in a new entry pushed or
    /// put in the current one's place, the document left kept or
    /// dropped; or in the entry reloaded or traversed to, at its saved
    /// scroll position.
    pub(super) fn commit(&mut self, mut shown: Shown, url: Option<Url>, handling: Handling) {
        // Its realm is made in its origin's agent (G90), when it runs a
        // script: a document that runs none has no realm, and the frames
        // and parent of its origin do not reach it until one is made as
        // it is reached (phase 3). Made for each such document at once,
        // a page of many frames paid a realm's making for each.
        if shown.scripts.agent().is_none() {
            let (agent, _) = self.agent_for(shown.page.origin());
            let origin = shown.page.origin().serialization();
            shown.scripts.join_agent(agent, self.frame.id, origin);
        }
        // The document it replaces is no more its frame's; one back from
        // the history is again (G90).
        self.shown.scripts.leave_frame();
        shown.scripts.return_to_frame();
        self.commit_shown(shown, url, handling);
    }

    /// The agent of `origin`'s documents in this renderer, made if there
    /// is none, and whether there was one (G90).
    fn agent_for(&mut self, origin: &net::Origin) -> (js::Agent<scripts::DocumentHost>, bool) {
        let key = format!("{origin:?}");
        let kept = self
            .agents
            .borrow()
            .get(&key)
            .and_then(js::WeakAgent::upgrade);
        if let Some(agent) = kept {
            return (agent, true);
        }
        let agent = js::engine()
            .agent::<scripts::DocumentHost>(self.script_limits, None)
            .expect("an agent's runtime");
        self.agents.borrow_mut().insert(key, agent.downgrade());
        (agent, false)
    }

    fn commit_shown(&mut self, shown: Shown, url: Option<Url>, handling: Handling) {
        // The inspector's nodes were the old document's (M36).
        self.selected = None;
        self.highlighted = None;
        self.picking = false;
        self.dom_told = None;
        self.history.current_mut().scroll = self.shown.scroll_target;
        let left_state = self.history.current().state;
        // A new document at a URL with a fragment is scrolled to it.
        let mut goal = url
            .as_ref()
            .and_then(Url::fragment)
            .map(|fragment| ScrollGoal::Fragment(fragment.to_owned()));
        let posted = std::mem::take(&mut self.posting);
        match handling {
            Handling::Push => {
                let state = self.history.new_state();
                self.history.push(url, state);
                self.history.current_mut().posted = posted;
            }
            Handling::Replace => {
                let state = self.history.new_state();
                self.history.replace(url, state);
                self.history.current_mut().posted = posted;
            }
            // A manual scroll restoration mode leaves the new document's
            // position its own.
            Handling::Reload => {
                let entry = self.history.current_mut();
                entry.url = url;
                entry.posted |= posted;
                if !entry.manual {
                    goal = Some(ScrollGoal::Offset(entry.scroll));
                }
            }
            Handling::Traverse(index) => {
                self.history.go_to(index);
                let entry = self.history.entry_mut(index);
                entry.url = url;
                entry.posted |= posted;
                if !entry.manual {
                    goal = Some(ScrollGoal::Offset(entry.scroll));
                }
            }
        }
        let left = self.show(shown);
        self.sync_csp();
        if !self.shown.made
            && let Some(request) = self.shown.page.icon_request(&self.shown.document)
        {
            self.network
                .fetch(self.shown.page.id(), Target::Icon, request);
        }
        self.request_images();
        self.update_frames();
        if handling == Handling::Reload {
            // The entry's state has the new document; the old one is
            // gone, not kept.
            let mut left = left;
            self.unload(&mut left, false);
            // A frame's window held finds the reloaded document through
            // the global the old one left (G90 phase 3).
            if self.frame.is_frame() {
                left.scripts.navigated(false);
            }
            self.network.cancel(left.page.id(), None);
        } else {
            self.leave(left, left_state);
        }
        self.goal = goal;
        // What its scripts did to the session history while it was on its
        // way, now that it has its entry.
        let history = self.shown.scripts.take_history();
        if !history.is_empty() {
            self.apply_history(history);
        }
        self.settle_load_state();
    }

    /// The load is done once its document is shown and parsed, every
    /// stylesheet and image it asked for has arrived or failed, and its
    /// deferred and async scripts have run, as the load event waits.
    pub(super) fn update_load_state(&mut self) {
        if self.load_state == LoadState::Loading
            && self.navigation.is_none()
            && self.shown.parsing.is_none()
            && self.shown.unreached.is_none()
            && self.shown.scripts.settled()
            && self.shown.page.settled()
            && self.shown.images.settled()
            && self.frames_settled()
        {
            // The images the styles name are waited for too (M23.3): the
            // styles are computed now, if no frame has, to find them.
            self.cached_styles();
            if self.shown.images.settled() {
                self.load_state = LoadState::Loaded;
                self.completed = Some(self.shown.page.id());
            }
        }
        self.update_target();
        self.lifecycle();
    }

    /// The load state as the document shown and the navigation under way
    /// make it, after a document is shown or a load stopped: failed while
    /// an error page is shown.
    pub(super) fn settle_load_state(&mut self) {
        self.load_state = if self.navigation.is_some()
            || self.shown.parsing.is_some()
            || self.shown.unreached.is_some()
            || !self.shown.page.settled()
            || !self.shown.images.settled()
            || !self.frames_settled()
        {
            LoadState::Loading
        } else if let Some(failure) = &self.shown.failure {
            self.completed = Some(self.shown.page.id());
            LoadState::Failed(failure.clone())
        } else {
            // Loaded once the images its styles name are in (M23.3).
            self.load_state = LoadState::Loading;
            self.update_load_state();
            return;
        };
    }
}
