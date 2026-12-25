//! Image fetching, decoding, drawable updates and media pixels.
use super::*;

impl Engine {
    /// Whether an image a frame drew is being decoded (M23.5): a frame
    /// drawn once it is shows it, as one drawn now does not. The waker
    /// wakes the caller when it is done.
    pub fn decoding(&self) -> bool {
        self.shown.images.decoding() || self.frames_busy(Engine::decoding)
    }

    /// Fetches the images the shown document's `img` elements show that
    /// are not yet wanted (M23.1). A page with no URL fetches nothing,
    /// nor does one the browser made.
    pub(super) fn request_images(&mut self) {
        if self.shown.made {
            return;
        }
        self.sync_csp();
        let Some(initiator) = self.shown.page.initiator() else {
            return;
        };
        // An `img`'s `srcset` chooses for the viewport and the display's
        // scale (G35).
        let media = self.media(self.viewport);
        let lazy = self.scripts_run();
        let shown = &mut self.shown;
        let wanted = shown.images.scan(
            &shown.document,
            &shown.page,
            &media,
            lazy,
            &mut self.next_image,
        );
        for (url, cross, referrer_policy) in wanted {
            let key = cross.key(&url);
            let mut request = net::Request::get(url, net::Destination::Image)
                .initiated_by(initiator.clone())
                .with_body_limit(images::MAX_IMAGE_BYTES);
            // Its `referrerpolicy` (M33.3), else the document's.
            request.referrer_policy = referrer_policy;
            // `crossorigin` asks in CORS mode (M30): an answer another
            // origin does not allow is a network error, a broken image.
            match cross {
                image_store::CrossOrigin::None => {}
                image_store::CrossOrigin::Anonymous => {
                    request.mode = net::Mode::Cors;
                    request.credentials = net::Credentials::SameOrigin;
                }
                image_store::CrossOrigin::UseCredentials => {
                    request.mode = net::Mode::Cors;
                    request.credentials = net::Credentials::Include;
                }
            }
            self.network
                .fetch(shown.page.id(), Target::Image { url: key }, request);
        }
        self.share_drawables();
        // An element showing an image that came before it was made is
        // told now (M26).
        for url in self.shown.images.known() {
            self.tell_images(&url);
        }
    }

    /// Fetches the images the shown document's styles name that are not
    /// yet wanted (M23.3), as [`Engine::request_images`] does its `img`s'.
    pub(super) fn request_css_images(&mut self) {
        if self.shown.made {
            return;
        }
        self.sync_csp();
        let Some(initiator) = self.shown.page.initiator() else {
            return;
        };
        let shown = &mut self.shown;
        let Some(styled) = &shown.styled else {
            return;
        };
        let wanted = shown.images.scan_styles(
            &shown.document,
            &styled.styles,
            &shown.page,
            &mut self.next_image,
        );
        for url in wanted {
            let key = url.as_str().to_owned();
            let request = net::Request::get(url, net::Destination::Image)
                .initiated_by(initiator.clone())
                .with_body_limit(images::MAX_IMAGE_BYTES);
            self.network
                .fetch(shown.page.id(), Target::Image { url: key }, request);
        }
    }

    /// Takes the response to one of the shown document's images: its
    /// header is read next, off this thread.
    pub(super) fn image_arrived(
        &mut self,
        page: PageId,
        url: &str,
        result: Result<net::Response, LoadError>,
    ) {
        if page != self.shown.page.id() {
            return;
        }
        self.resource_failed(url, &result);
        // An opaque response, another origin's without CORS, taints a
        // canvas that draws it (M30).
        let clean = result
            .as_ref()
            .is_ok_and(|response| response.response_type != net::ResponseType::Opaque);
        // An SVG image (M32): typed so, or typed nothing an image is known
        // by and beginning like one.
        let svg = result.as_ref().is_ok_and(|response| {
            let mime = response.mime_type.as_ref().map(|m| m.essence().to_owned());
            svg_images::is_svg(mime.as_deref(), &response.body)
        });
        match self
            .shown
            .images
            .fetched(url, result.ok().map(|response| response.body), clean, svg)
        {
            Some(work) => self.decoder.start(page, url.to_owned(), work),
            None => self.image_changed(url),
        }
    }

    /// Says on the shown document's console that the image or stylesheet
    /// at `url` could not be had (M36), as the reference browser does: a
    /// network error, or an error status.
    pub(super) fn resource_failed(&mut self, url: &str, result: &Result<net::Response, LoadError>) {
        let text = match result {
            // The policy's own line says why, as in the reference browser.
            Err(LoadError::Network(NetworkError::Csp(_))) => return,
            Err(error) => format!("Failed to load resource: {url}: {error}"),
            Ok(response) if response.status >= 400 => format!(
                "Failed to load resource: the server responded with a status of {} ({url})",
                response.status
            ),
            Ok(_) => return,
        };
        let mut entry = ConsoleEntry::of(
            scripts::ConsoleSource::Network,
            js::ConsoleLevel::Error,
            text,
        );
        entry.url = url.to_owned();
        self.shown.scripts.log(entry);
    }

    /// Takes a decode thread's result for the shown document.
    pub(super) fn image_read(&mut self, finished: image_store::Finished) {
        if finished.page != self.shown.page.id() {
            return;
        }
        let image_store::Finished {
            url, done, bytes, ..
        } = finished;
        let now = self.shown.animations.borrow().time();
        if self.shown.images.done(&url, done, Some(bytes), now) {
            self.image_changed(&url);
        } else {
            // New pixels to draw; nothing to lay out.
            self.changed = true;
            self.share_drawables();
        }
    }

    /// What the shown document's `img`s give a canvas to draw (M30),
    /// shared with its scripts' host.
    fn share_drawables(&mut self) {
        let drawables = self.shown.images.drawables();
        let mut shared = self
            .shown
            .drawables
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        shared.page = Some(self.shown.page.id());
        shared.update(drawables);
    }

    /// An image's size or brokenness changed: the boxes showing it are
    /// laid out again.
    fn image_changed(&mut self, url: &str) {
        self.share_drawables();
        self.tell_images(url);
        let users = self.shown.images.users(url);
        if !users.is_empty() {
            self.shown
                .layout_cache
                .invalidate(&self.shown.document, &[], &users);
            self.shown.layout = None;
        }
        // A marker's or a `content`'s image (M23.3): which boxes show it
        // is not kept, and such an arrival is rare: all are laid out.
        if self.shown.images.lays_out(url) {
            self.shown.layout_cache.clear();
            self.shown.layout = None;
        }
        self.changed = true;
        self.update_load_state();
    }

    /// Tells the `img` elements showing `url` whether it came, once it is
    /// known (M26): `load` once its size is, `error` if it is broken;
    /// each element once for each URL.
    fn tell_images(&mut self, url: &str) {
        let Some(broken) = self.shown.images.outcome(url) else {
            return;
        };
        let kind = if broken { "error" } else { "load" };
        for node in self.shown.images.users(url) {
            if self.shown.document.tag(node) != Some("img")
                || self.shown.told.get(&node).is_some_and(|told| told == url)
            {
                continue;
            }
            self.shown.told.insert(node, url.to_owned());
            self.fire(
                js::Target::Node(scripts::handle(node)),
                js::EventInit::new("Event", kind),
            );
        }
    }

    /// The pixels of the shown document's image numbered `id`, if
    /// decoded; asked for the first time, they are decoded off this
    /// thread (M23.5), and a frame drawn once they are shows them.
    pub(super) fn image_pixels(&mut self, id: u64) -> Option<std::sync::Arc<images::Image>> {
        let url = self.shown.images.url_of(id)?.to_owned();
        let (pixels, work) = self.shown.images.pixels(&url);
        if let Some(work) = work {
            self.decoder.start(self.shown.page.id(), url, work);
        }
        pixels
    }

    /// Presses the controls of the media element `target`, if it has
    /// them and the press at `(x, y)` in the viewport is on one (M40):
    /// play and pause, mute, or the timeline, which seeks where pressed.
    pub(super) fn press_media_controls(&mut self, target: NodeId, x: f32, y: f32) {
        let document = &self.shown.document;
        let audio = match document.tag(target) {
            Some("video") => false,
            Some("audio") => true,
            _ => return,
        };
        if document.attr(target, "controls").is_none() {
            return;
        }
        let (width, _) = self.viewport;
        let scroll_y = self.shown.scroll_y;
        let layout = self.layout(width as f32);
        // Its content: the replaced fragment, where paint drew them.
        let Some(placed) = layout.placed().find(|p| {
            p.fragment.node == target
                && matches!(p.fragment.kind, layout::FragmentKind::Replaced(_))
        }) else {
            return;
        };
        let content = paint::Rect {
            x: placed.x,
            y: placed.y,
            w: placed.fragment.w,
            h: placed.fragment.h,
        };
        let controls = paint::controls(content, audio);
        let y = y + scroll_y;
        let inside = |r: paint::Rect| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h;
        let action = if inside(controls.play) {
            playback::Control::Play
        } else if inside(controls.mute) {
            playback::Control::Mute
        } else if inside(controls.timeline) && controls.timeline.w > 0.0 {
            playback::Control::Seek(f64::from((x - controls.timeline.x) / controls.timeline.w))
        } else {
            return;
        };
        let shown = &mut self.shown;
        shown.scripts.media_control(
            target,
            action,
            &shown.document,
            &shown.page,
            &mut self.network,
        );
        self.changed = true;
    }

    /// What the media elements show as of this frame (M40): a box whose
    /// picture's size changed is laid out again.
    pub(super) fn sync_media(&mut self) {
        self.shown.scripts.take_media_changed();
        let states = self.shown.scripts.media_states();
        let resized = self.shown.images.set_media(states);
        if !resized.is_empty() {
            self.shown
                .layout_cache
                .invalidate(&self.shown.document, &[], &resized);
            self.shown.layout = None;
        }
    }

    /// Gives each image `items` draw its pixels where they are decoded,
    /// and has the others decoded (M23.2); and an animation the frame its
    /// timeline is at (M23.1). Notes when the next frame comes of those
    /// in the viewport, `width` by `height`, through their groups'
    /// matrices, or whose place cannot be told; one elsewhere moves on
    /// unseen.
    pub(super) fn show_pixels(&mut self, items: &mut [DisplayItem], width: f32, height: f32) {
        dom::hook!("engine::show_pixels");
        let now = self.shown.animations.borrow().time();
        let frame = self.shown.images.next_frame();
        // First the size each image is drawn at and whether in view, so
        // that a decode asked for knows how large (M23.5).
        let mut seen = Vec::new();
        // Each image's drawn size, for an `<svg>`'s drawing (M32).
        let mut sizes = Vec::new();
        // The outer `<svg>`s shown, their drawings landed on whole device
        // pixels on the way (M32.4).
        let mut svgs = Vec::new();
        let mut groups = vec![style::transform::Matrix::IDENTITY];
        for item in items.iter_mut() {
            let (image, rect, tile) = match item {
                DisplayItem::PushGroup { matrix, .. } => {
                    let outer = groups.last().expect("the viewport's");
                    groups.push(outer.then(matrix));
                    continue;
                }
                DisplayItem::PopGroup => {
                    if groups.len() > 1 {
                        groups.pop();
                    }
                    continue;
                }
                DisplayItem::Image {
                    x, y, w, h, image, ..
                } => {
                    if let Some(node) = paint::svg_node(image.id) {
                        snap_svg(groups.last().expect("the viewport's"), [x, y, w, h]);
                        svgs.push(node);
                    }
                    // A frame's drawing lands on whole pixels too (M33.2).
                    if paint::frame_node(image.id).is_some() {
                        snap_svg(groups.last().expect("the viewport's"), [x, y, w, h]);
                    }
                    (&*image, [*x, *y, *w, *h], [*x, *y, *w, *h])
                }
                DisplayItem::Pattern {
                    x,
                    y,
                    w,
                    h,
                    tile,
                    image,
                    ..
                } => (&*image, [*x, *y, *w, *h], *tile),
                _ => continue,
            };
            let matrix = groups.last().expect("the viewport's");
            seen.push(
                matrix
                    .bounds(rect[0], rect[1], rect[2], rect[3])
                    .is_none_or(|(l, t, r, b)| l < width && r > 0.0 && t < height && b > 0.0),
            );
            let size = drawn_size(matrix, tile, image);
            sizes.push(size);
            if paint::canvas_node(image.id).is_none()
                && paint::svg_node(image.id).is_none()
                && paint::frame_node(image.id).is_none()
                && paint::video_node(image.id).is_none()
            {
                self.shown.images.drew(image.id, frame, size);
            }
        }
        // The drawings of outer `<svg>`s no longer shown are let go, and
        // the prefixes kept of those that stopped changing.
        if !self.shown.svgs.is_empty() {
            self.shown.svgs.retain(|node, _| svgs.contains(node));
            self.shown.svgs_painted += 1;
            let painted = self.shown.svgs_painted;
            for drawing in self.shown.svgs.values_mut() {
                if drawing
                    .prefix
                    .as_ref()
                    .is_some_and(|kept| kept.used + SVG_PREFIX_FRAMES < painted)
                {
                    drawing.prefix = None;
                }
            }
        }
        // The outer `<svg>`s' trees that changed, built under one
        // recascade before they are drawn.
        let svg_wanted: Vec<(NodeId, (f32, f32))> = items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Image { image, w, h, .. }
                | DisplayItem::Pattern { image, w, h, .. } => {
                    paint::svg_node(image.id).map(|node| (node, (*w, *h)))
                }
                _ => None,
            })
            .collect();
        if !svg_wanted.is_empty() {
            self.svg_trees(&svg_wanted);
        }
        // Which frames the page shows is found again: one whose `iframe`
        // is not rendered has no item, and is out of view.
        for frame in self.shown.frames.values_mut() {
            frame.in_view = false;
        }
        let mut next: Option<f64> = None;
        let mut seen = seen.into_iter();
        let mut sizes = sizes.into_iter();
        for item in items {
            let (image, place) = match item {
                DisplayItem::Image { image, w, h, .. } => (image, (*w, *h)),
                DisplayItem::Pattern { image, w, h, .. } => (image, (*w, *h)),
                _ => continue,
            };
            let seen = seen.next().unwrap_or(true);
            let size = sizes.next().unwrap_or(place);
            // An outer `<svg>`'s drawing (M32), at the size it lands on.
            if let Some(node) = paint::svg_node(image.id) {
                if let Some((frame, pixels)) = self.svg_pixels(node, place, size) {
                    image.pixels = Some(pixels);
                    image.frame = frame;
                }
                continue;
            }
            // A frame's document (M33.2), drawn at the size it lands on,
            // when any of it shows: one out of view keeps its last drawing.
            if let Some(node) = paint::frame_node(image.id) {
                if let Some(frame) = self.shown.frames.get_mut(&node) {
                    frame.in_view |= seen;
                }
                if !seen {
                    if let Some((frame, pixels)) = self.frame_drawn(node) {
                        image.pixels = Some(pixels);
                        image.frame = frame;
                    }
                    continue;
                }
                let time = self.drawing_at;
                if let Some((frame, pixels)) = self.frame_pixels(node, place, size, time) {
                    image.pixels = Some(pixels);
                    image.frame = frame;
                }
                continue;
            }
            // A video's picture now (M40), its number as the frame.
            if let Some(node) = paint::video_node(image.id) {
                if let Some((number, pixels)) = self.shown.scripts.video_pixels(node) {
                    image.pixels = Some(pixels);
                    image.frame = number;
                }
                continue;
            }
            // A canvas's bitmap (M30.3), its generation as the frame.
            if let Some(node) = paint::canvas_node(image.id) {
                if let Some((generation, pixels)) = self.shown.scripts.canvas_pixels(node) {
                    image.pixels = Some(pixels);
                    image.frame = generation as u32;
                }
                continue;
            }
            if image.pixels.is_none() {
                image.pixels = self.image_pixels(image.id);
            }
            let Some(pixels) = image.pixels.as_deref().filter(|p| p.is_animated()) else {
                continue;
            };
            let Some(started) = self.shown.images.started(image.id) else {
                continue;
            };
            let (shown, change) = images::frame_at(pixels, (now - started) * 1000.0);
            image.frame = shown as u32;
            if let Some(change) = change.filter(|_| seen) {
                let at = started + change / 1000.0;
                next = Some(next.map_or(at, |n| n.min(at)));
            }
        }
        self.shown.next_image_frame = next;
        self.shown.images.keep_within_budget(frame);
    }
}
